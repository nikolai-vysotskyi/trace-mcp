import fs from 'node:fs';
import crypto from 'node:crypto';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { createTmpDir, removeTmpDir } from '../test-utils.js';
import {
  TASK_PACKS_DIR,
  VERIFY_LOGS_DIR,
  readPack,
  verifyLogPath,
  writePack,
} from '../../src/tools/verification/pack-store.js';
import { clampTimeoutMs, compactFailure, runCheck } from '../../src/tools/verification/checks.js';
import { createIsolatedCopy } from '../../src/tools/verification/isolated-copy.js';
import {
  normalizeRelPath,
  planPatch,
  sha256Hex,
  validatePatch,
} from '../../src/tools/verification/patch-plan.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import { captureAllTools } from '../../src/tools/register/__tests__/_capture-tools.js';
import { TOOL_PRESETS } from '../../src/tools/project/presets.js';
import { getToolAnnotations } from '../../src/server/tool-annotations.js';

const dirs: string[] = [];

function tmp(prefix = 'trace-verify-'): string {
  const dir = createTmpDir(prefix);
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  for (const d of dirs.splice(0)) removeTmpDir(d);
});

function writeFile(root: string, rel: string, content: string): string {
  const abs = path.join(root, rel);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content, 'utf8');
  return abs;
}

function newPackId(): string {
  return `test-${crypto.randomBytes(6).toString('hex')}`;
}

interface PackOptions {
  files: Array<{ path: string; status?: string; content?: string }>;
  checks?: Array<{ name: string; command: string[]; timeoutMs?: number }>;
  maxAttempts?: number;
  attempts?: number;
  failedAttempts?: number;
}

function writeTestPack(opts: PackOptions, packId = newPackId()): string {
  const root = dirs[dirs.length - 1];
  const files = opts.files.map((f) => {
    const status = f.status ?? 'existing';
    if (status === 'new') {
      return { path: f.path, status, content: '' };
    }
    const content = f.content ?? fs.readFileSync(path.join(root, f.path), 'utf8');
    return { path: f.path, status, sha256: sha256Hex(content), content };
  });
  writePack(packId, {
    packId,
    task: 'test task',
    mode: 'edit',
    root,
    base: null,
    files,
    checks: opts.checks ?? [],
    maxAttempts: opts.maxAttempts ?? 3,
    attempts: opts.attempts ?? 0,
    failedAttempts: opts.failedAttempts ?? 0,
    patchContract: {
      files: 'map path -> full new content',
      edits: 'array of {file, old, new}',
    },
    tokenBudget: 3000,
    estimatedTokens: 100,
  });
  return packId;
}

const APP_SOURCE = 'const answer = 41;\nconsole.log(answer);\n';

function editAppPatch(oldText = 'const answer = 41;', newText = 'const answer = 42;') {
  return { edits: [{ file: 'app.js', old: oldText, new: newText }] };
}

describe('verify_patch — patch planning & path validation', () => {
  const root = '/tmp/fake-root';
  const allowed = new Set(['app.js', 'src/new.js']);

  it('normalizes relative paths and rejects unsafe ones', () => {
    expect(normalizeRelPath('src/app.js')).toBe('src/app.js');
    expect(normalizeRelPath('./src//app.js'.replace('//', '/'))).toBe('src/app.js');
    expect(normalizeRelPath('src\\app.js')).toBe('src/app.js');
    expect(normalizeRelPath('../evil.js')).toBeNull();
    expect(normalizeRelPath('src/../../evil.js')).toBeNull();
    expect(normalizeRelPath('/etc/passwd')).toBeNull();
    expect(normalizeRelPath('C:\\Windows\\system32')).toBeNull();
    expect(normalizeRelPath('')).toBeNull();
    expect(normalizeRelPath('a\0b')).toBeNull();
  });

  it('rejects paths outside the pack allowlist and traversal', () => {
    const outside = validatePatch({ files: { 'secret.txt': 'x' } }, { root, allowed });
    expect(outside.ok).toBe(false);
    if (!outside.ok) expect(outside.error).toContain('path not allowed: secret.txt');

    const traversal = validatePatch(
      { edits: [{ file: '../evil.js', old: 'a', new: 'b' }] },
      { root, allowed },
    );
    expect(traversal.ok).toBe(false);
    if (!traversal.ok) expect(traversal.error).toContain('invalid path');

    const absolute = validatePatch({ files: { '/etc/passwd': 'x' } }, { root, allowed });
    expect(absolute.ok).toBe(false);
    if (!absolute.ok) expect(absolute.error).toContain('invalid path');
  });

  it('requires edits to match exactly once, and validates the whole patch before writing', () => {
    const pre = new Map<string, string | null>([['app.js', 'const a = 1;\nconst a = 2;\n']]);
    const ambiguous = planPatch(
      pre,
      { edits: [{ file: 'app.js', old: 'const a', new: 'let a' }] },
      { root, allowed },
    );
    expect(ambiguous.ok).toBe(false);
    if (!ambiguous.ok) expect(ambiguous.error).toContain('occurs 2 times');

    const missing = planPatch(
      new Map([['app.js', APP_SOURCE]]),
      editAppPatch('no such line', 'x'),
      { root, allowed },
    );
    expect(missing.ok).toBe(false);
    if (!missing.ok) expect(missing.error).toContain('old string not found');

    // Files and edits in one patch: edits see the file written by `files`.
    const combined = planPatch(
      new Map([['app.js', 'old']]),
      {
        files: { 'src/new.js': 'let v = 1;\n' },
        edits: [{ file: 'src/new.js', old: 'let v = 1;', new: 'let v = 2;' }],
      },
      { root, allowed },
    );
    expect(combined.ok).toBe(true);
    if (combined.ok) {
      expect(combined.plan.changedFiles).toEqual(['src/new.js']);
      expect(combined.plan.writes.get('src/new.js')).toBe('let v = 2;\n');
    }
  });
});

describe('isolated copy', () => {
  it('copies sources while excluding heavy dirs and symlinking top-level dependency dirs', () => {
    const root = tmp();
    writeFile(root, 'src/main.js', 'console.log(1);\n');
    writeFile(root, '.git/HEAD', 'ref: refs/heads/main\n');
    writeFile(root, 'node_modules/dep/index.js', 'module.exports = 1;\n');
    writeFile(root, 'vendor/lib.php', '<?php\n');
    writeFile(root, 'target/debug.txt', 'x\n');
    writeFile(root, 'dist/bundle.js', 'x\n');
    writeFile(root, '.next/build.json', '{}');
    writeFile(root, '.trace-mcp/cache.json', '{}');
    writeFile(root, 'src/node_modules/inner.js', 'x\n');

    const copy = createIsolatedCopy(root);
    try {
      expect(fs.readFileSync(path.join(copy.dir, 'src/main.js'), 'utf8')).toBe('console.log(1);\n');
      for (const excluded of ['.git', '.trace-mcp', '.next']) {
        expect(fs.existsSync(path.join(copy.dir, excluded))).toBe(false);
      }
      expect(fs.existsSync(path.join(copy.dir, 'src/node_modules'))).toBe(false);
      // Top-level node_modules/vendor are symlinked, not copied.
      const nm = path.join(copy.dir, 'node_modules');
      expect(fs.lstatSync(nm).isSymbolicLink()).toBe(true);
      expect(fs.readFileSync(path.join(nm, 'dep/index.js'), 'utf8')).toBe('module.exports = 1;\n');
      expect(fs.lstatSync(path.join(copy.dir, 'vendor')).isSymbolicLink()).toBe(true);
      expect(fs.lstatSync(path.join(copy.dir, 'target')).isSymbolicLink()).toBe(true);
      expect(fs.lstatSync(path.join(copy.dir, 'dist')).isSymbolicLink()).toBe(true);
    } finally {
      copy.cleanup();
    }
    expect(fs.existsSync(copy.dir)).toBe(false);
  });
});

describe('verify_patch — isolated verification and apply_on_pass', () => {
  it('applies edits in the isolated copy and leaves the workspace untouched unless apply_on_pass is true', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [{ name: 'node-check', command: ['node', '--check', 'app.js'], timeoutMs: 30000 }],
    });

    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: false },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(true);
    expect(result.applied).toBe(false);
    expect(result.next).toBe('apply');
    expect(result.packId).toBe(packId);
    expect(result.attempt).toBe(1);
    expect(result.maxAttempts).toBe(3);
    expect(result.changedFiles).toEqual(['app.js']);
    expect(result.checks).toEqual([{ name: 'node-check', ok: true, exitCode: 0 }]);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);

    expect(result.logRef).toBe(verifyLogPath(packId, 1));
    expect(result.logRef?.startsWith(VERIFY_LOGS_DIR)).toBe(true);
    const log = fs.readFileSync(result.logRef as string, 'utf8');
    expect(log).toContain('=== node-check ===');
    expect(log).toContain('command: node --check app.js');
    expect(log).toContain('ok: true');

    // The persisted pack recorded the attempt.
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(1);
    expect(persisted.failedAttempts).toBe(0);
    expect(persisted.exhausted).toBe(false);
  });

  it('writes new files and edits on apply_on_pass (workspace applied only after checks pass)', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }, { path: 'lib/extra.js', status: 'new' }],
      checks: [
        { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 30000 },
        {
          name: 'node-check-lib/extra.js',
          command: ['node', '--check', 'lib/extra.js'],
          timeoutMs: 30000,
        },
      ],
    });

    const patch = {
      files: { 'lib/extra.js': 'exports.extra = 1;\n' },
      edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
    };
    const result = await verifyPatch(
      { packId, patch, applyOnPass: true },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(true);
    expect(result.applied).toBe(true);
    expect(result.next).toBe('done');
    expect(result.changedFiles).toEqual(['app.js', 'lib/extra.js']);
    expect(result.checks?.every((c) => c.ok)).toBe(true);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(
      'const answer = 42;\nconsole.log(answer);\n',
    );
    expect(fs.readFileSync(path.join(root, 'lib/extra.js'), 'utf8')).toBe('exports.extra = 1;\n');
  });

  it('returns compact failure feedback and never writes to the workspace on a failing check', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [{ name: 'node-check', command: ['node', '--check', 'app.js'], timeoutMs: 30000 }],
    });

    const broken = 'function broken( {\n';
    const result = await verifyPatch(
      {
        packId,
        patch: { files: { 'app.js': broken } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(false);
    expect(result.applied).toBe(false);
    expect(result.next).toBe('fix');
    expect(result.attempt).toBe(1);
    expect(result.exhausted).toBeUndefined();
    expect(result.checks).toHaveLength(1);
    const check = result.checks?.[0];
    expect(check?.ok).toBe(false);
    expect(check?.exitCode).not.toBe(0);
    expect(check?.failure).toBeTruthy();
    expect(check?.failure?.length).toBeLessThanOrEqual(240);
    expect(check?.failure).toContain('SyntaxError');
    // Workspace untouched despite apply_on_pass.
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);

    // Full output persisted in the log.
    const log = fs.readFileSync(verifyLogPath(packId, 1), 'utf8');
    expect(log).toContain('ok: false');
    expect(log).toContain('--- stderr ---');
    expect(log).toContain('SyntaxError');
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(1);
    expect(persisted.failedAttempts).toBe(1);
  });

  it('counts failed attempts per pack and stops at maxAttempts', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [{ name: 'node-check', command: ['node', '--check', 'app.js'], timeoutMs: 30000 }],
      maxAttempts: 3,
    });
    const failing = { files: { 'app.js': 'function broken( {\n' } };
    const deps = { projectRoot: root, config: { verify: {} } };

    const first = await verifyPatch({ packId, patch: failing, applyOnPass: true }, deps);
    expect(first.attempt).toBe(1);
    expect(first.next).toBe('fix');
    expect(first.exhausted).toBeUndefined();

    const second = await verifyPatch({ packId, patch: failing, applyOnPass: true }, deps);
    expect(second.attempt).toBe(2);
    expect(second.next).toBe('fix');

    const third = await verifyPatch({ packId, patch: failing, applyOnPass: true }, deps);
    expect(third.ok).toBe(false);
    expect(third.attempt).toBe(3);
    expect(third.next).toBe('exhausted');
    expect(third.exhausted).toBe(true);
    expect(fs.existsSync(verifyLogPath(packId, 3))).toBe(true);

    // After exhaustion: returns the last compact summary, runs nothing.
    const fourth = await verifyPatch({ packId, patch: failing, applyOnPass: true }, deps);
    expect(fourth.ok).toBe(false);
    expect(fourth.attempt).toBe(3);
    expect(fourth.next).toBe('exhausted');
    expect(fourth.exhausted).toBe(true);
    expect(fourth.checks?.length).toBe(1);
    expect(fs.existsSync(verifyLogPath(packId, 4))).toBe(false);
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(3);
    expect(persisted.failedAttempts).toBe(3);
    expect(persisted.exhausted).toBe(true);
  });

  it('rejects a stale pre-image at apply time and leaves the workspace alone', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [{ name: 'node-check', command: ['node', '--check', 'app.js'], timeoutMs: 30000 }],
    });

    // The workspace drifts after the pack was built.
    const drifted = `${APP_SOURCE}// edited outside the pack\n`;
    writeFile(root, 'app.js', drifted);

    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: true },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(false);
    expect(result.applied).toBe(false);
    expect(result.error).toBe('stale');
    expect(result.next).toBe('fix');
    // The patch was verified in the copy but never applied to the drifted file.
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(drifted);
  });

  it('rejects a new-file patch when the target already exists at apply time', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }, { path: 'created.js', status: 'new' }],
      checks: [],
    });
    writeFile(root, 'created.js', '// pre-existing now\n');

    const result = await verifyPatch(
      { packId, patch: { files: { 'created.js': '// patch content\n' } }, applyOnPass: true },
      { projectRoot: root, config: { verify: {} } },
    );
    expect(result.ok).toBe(false);
    expect(result.error).toBe('stale');
    expect(result.applied).toBe(false);
    expect(fs.readFileSync(path.join(root, 'created.js'), 'utf8')).toBe('// pre-existing now\n');
  });

  it('returns validation errors with next:"fix" without consuming an attempt', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [{ name: 'node-check', command: ['node', '--check', 'app.js'], timeoutMs: 30000 }],
    });
    const deps = { projectRoot: root, config: { verify: {} } };

    const unknown = await verifyPatch(
      { packId: 'does-not-exist', patch: editAppPatch(), applyOnPass: true },
      deps,
    );
    expect(unknown.ok).toBe(false);
    expect(unknown.next).toBe('fix');
    expect(unknown.error).toContain('unknown pack');

    const notAllowed = await verifyPatch(
      { packId, patch: { files: { 'secret.txt': 'x' } }, applyOnPass: true },
      deps,
    );
    expect(notAllowed.ok).toBe(false);
    expect(notAllowed.next).toBe('fix');
    expect(notAllowed.error).toContain('path not allowed: secret.txt');

    const traversal = await verifyPatch(
      { packId, patch: { files: { '../escape.js': 'x' } }, applyOnPass: true },
      deps,
    );
    expect(traversal.ok).toBe(false);
    expect(traversal.next).toBe('fix');
    expect(traversal.error).toContain('invalid path');

    const ambiguous = await verifyPatch(
      {
        packId,
        patch: { edits: [{ file: 'app.js', old: 'answer', new: 'result' }] },
        applyOnPass: true,
      },
      deps,
    );
    expect(ambiguous.ok).toBe(false);
    expect(ambiguous.next).toBe('fix');
    expect(ambiguous.error).toContain('occurs 2 times');

    const missing = await verifyPatch(
      {
        packId,
        patch: { edits: [{ file: 'app.js', old: 'not there', new: 'x' }] },
        applyOnPass: true,
      },
      deps,
    );
    expect(missing.ok).toBe(false);
    expect(missing.next).toBe('fix');
    expect(missing.error).toContain('old string not found');

    // None of those counted as an attempt or wrote a log or file.
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(0);
    expect(fs.existsSync(verifyLogPath(packId, 1))).toBe(false);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
  });

  it('detects package.json script checks when node_modules exists and a pack has no checks', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(
      root,
      'package.json',
      JSON.stringify({ scripts: { check: 'node -e "process.exit(0)"', test: '' } }),
    );
    fs.mkdirSync(path.join(root, 'node_modules'), { recursive: true });
    const packId = writeTestPack({ files: [{ path: 'app.js' }], checks: [] });

    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: false },
      {
        projectRoot: root,
        config: { verify: { run_detected: true, timeout_ms: 10000, checks: [] } },
      },
    );
    expect(result.ok).toBe(true);
    expect(result.checks?.map((c) => c.name)).toEqual(['node-check-app.js', 'npm-check']);
  });

  it('runs configured shell checks with timeout and detected syntax checks when a pack has none', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({ files: [{ path: 'app.js' }], checks: [] });

    const config = {
      verify: {
        max_attempts: 3,
        run_detected: true,
        timeout_ms: 10000,
        checks: [
          {
            name: 'custom-exists',
            command: "node -e \"process.exit(require('fs').existsSync('app.js') ? 0 : 1)\"",
            timeout_ms: 10000,
          },
        ],
      },
    };

    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: false },
      { projectRoot: root, config },
    );
    expect(result.ok).toBe(true);
    expect(result.checks?.map((c) => c.name)).toEqual(['custom-exists', 'node-check-app.js']);

    // run_detected:false leaves only the configured check.
    const packId2 = writeTestPack({ files: [{ path: 'app.js' }], checks: [] });
    const result2 = await verifyPatch(
      { packId: packId2, patch: editAppPatch(), applyOnPass: false },
      { projectRoot: root, config: { verify: { ...config.verify, run_detected: false } } },
    );
    expect(result2.ok).toBe(true);
    expect(result2.checks?.map((c) => c.name)).toEqual(['custom-exists']);

    // A failing configured check returns compact failure feedback.
    const packId3 = writeTestPack({ files: [{ path: 'app.js' }], checks: [] });
    const result3 = await verifyPatch(
      { packId: packId3, patch: editAppPatch(), applyOnPass: true },
      {
        projectRoot: root,
        config: {
          verify: {
            ...config.verify,
            run_detected: false,
            checks: [{ name: 'always-fails', command: 'node -e "process.exit(1)"' }],
          },
        },
      },
    );
    expect(result3.ok).toBe(false);
    expect(result3.next).toBe('fix');
    expect(result3.checks?.[0]).toMatchObject({
      name: 'always-fails',
      ok: false,
      failure: 'check exited non-zero',
    });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
  });
});

describe('check runner limits', () => {
  it('clamps check timeouts to 1s..180s', () => {
    expect(clampTimeoutMs(50)).toBe(1000);
    expect(clampTimeoutMs(60_000)).toBe(60_000);
    expect(clampTimeoutMs(600_000)).toBe(180_000);
    expect(clampTimeoutMs(undefined)).toBe(60_000);
  });

  it('caps captured output and keeps the compact failure under 240 chars', async () => {
    const cwd = tmp();
    const res = await runCheck(
      {
        name: 'noisy',
        command: ['node', '-e', "console.log('x'.repeat(20000)); process.exit(1)"],
        timeoutMs: 30_000,
      },
      cwd,
    );
    expect(res.ok).toBe(false);
    expect(res.stdout.length).toBe(8 * 1024);
    expect(res.failure?.length).toBeLessThanOrEqual(240);
    expect(res.failure).toBe('x'.repeat(240));
  });

  it('kills a check that exceeds its timeout and reports it', async () => {
    const cwd = tmp();
    const res = await runCheck(
      {
        name: 'slow',
        command: ['node', '-e', 'setTimeout(() => {}, 10000)'],
        timeoutMs: 1000,
      },
      cwd,
    );
    expect(res.ok).toBe(false);
    expect(res.timedOut).toBe(true);
    expect(res.failure).toContain('timed out after 1000ms');
  }, 15_000);

  it('builds compact failures from error-bearing lines', () => {
    expect(
      compactFailure({
        timedOut: false,
        timeoutMs: 1000,
        stdout: '',
        stderr: 'line one\nSyntaxError: boom\nmore text\n',
      }),
    ).toBe('SyntaxError: boom');
    expect(
      compactFailure({
        timedOut: true,
        timeoutMs: 500,
        stdout: '',
        stderr: '',
      }),
    ).toBe('timed out after 500ms');
  });
});

describe('verify_patch — registration, annotations, presets', () => {
  it('registers verify_patch with the contract schema shape', () => {
    const tools = captureAllTools();
    const tool = tools.find((t) => t.name === 'verify_patch');
    expect(tool).toBeDefined();
    expect(Object.keys(tool?.schemaShape ?? {}).sort()).toEqual([
      'apply_on_pass',
      'pack_id',
      'patch',
    ]);
    expect(tool?.description).toContain('isolated copy');

    const disabled = captureAllTools({ config: { verify: { enabled: false } } });
    expect(disabled.find((t) => t.name === 'verify_patch')).toBeUndefined();
  });

  it('marks verify_patch as a writing tool, not read-only (Rust FileWriting parity)', () => {
    const ann = getToolAnnotations('verify_patch');
    expect(ann.readOnlyHint).toBe(false);
    expect(ann.destructiveHint).toBe(false);
  });

  it('ships verify_patch in minimal and standard; minimal matches Rust presets parity', () => {
    // Rust PR #2151 drops register_edit from the 10-slot minimal surface for
    // verify_patch and keeps get_change_impact; standard/full still carry all.
    expect(TOOL_PRESETS.minimal as string[]).toHaveLength(10);
    expect(TOOL_PRESETS.minimal as string[]).toContain('verify_patch');
    expect(TOOL_PRESETS.minimal as string[]).toContain('get_change_impact');
    expect(TOOL_PRESETS.minimal as string[]).not.toContain('register_edit');
    expect(TOOL_PRESETS.standard as string[]).toContain('verify_patch');
    expect(TOOL_PRESETS.standard as string[]).toContain('get_change_impact');
    expect(TOOL_PRESETS.standard as string[]).toContain('register_edit');
    expect(TOOL_PRESETS.minimal as string[]).toContain('get_task_context');
    expect(TOOL_PRESETS.minimal as string[]).toContain('get_project_map');
  });

  it('writes packs and logs through the trace data dir', () => {
    expect(TASK_PACKS_DIR.endsWith(`${path.sep}task_packs`)).toBe(true);
    expect(VERIFY_LOGS_DIR.endsWith(`${path.sep}verify_logs`)).toBe(true);
  });
});
