import fs from 'node:fs';
import crypto from 'node:crypto';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createTmpDir, removeTmpDir } from '../test-utils.js';
import {
  TASK_PACKS_DIR,
  VERIFY_LOGS_DIR,
  readPack,
  verifyLogPath,
  writePack,
} from '../../src/tools/verification/pack-store.js';
import {
  clampTimeoutMs,
  compactFailure,
  detectSyntaxChecks,
  resolvePhpInterpreter,
  runCheck,
} from '../../src/tools/verification/checks.js';
import { createIsolatedCopy } from '../../src/tools/verification/isolated-copy.js';
import {
  normalizeRelPath,
  planPatch,
  resolveContainedPath,
  sha256Hex,
  validatePatch,
  validateWriteTarget,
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
  files: Array<{ path: string; status?: string; content?: string; optional?: boolean }>;
  checks?: Array<{ name: string; command: string | string[]; timeoutMs?: number }>;
  maxAttempts?: number;
  attempts?: number;
  failedAttempts?: number;
  mode?: string;
  allowedPaths?: string[];
  checkSources?: Record<string, string>;
  root?: string;
}

function writeTestPack(opts: PackOptions, packId = newPackId()): string {
  const root = opts.root ?? dirs[dirs.length - 1];
  const files = opts.files.map((f) => {
    const status = f.status ?? 'existing';
    if (status === 'new') {
      return { path: f.path, status, content: '', optional: f.optional };
    }
    const content = f.content ?? fs.readFileSync(path.join(root, f.path), 'utf8');
    return { path: f.path, status, sha256: sha256Hex(content), content };
  });
  writePack(packId, {
    packId,
    task: 'test task',
    mode: opts.mode ?? 'edit',
    root,
    base: null,
    files,
    checks: opts.checks ?? [],
    maxAttempts: opts.maxAttempts ?? 3,
    attempts: opts.attempts ?? 0,
    failedAttempts: opts.failedAttempts ?? 0,
    ...(opts.allowedPaths ? { allowedPaths: opts.allowedPaths } : {}),
    ...(opts.checkSources ? { checkSources: opts.checkSources } : {}),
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

  it('rejects realpath escapes through symlinks and refuses write targets behind symlinks', () => {
    const workspace = tmp();
    const outside = tmp();
    writeFile(workspace, 'app.js', APP_SOURCE);
    writeFile(outside, 'app.js', APP_SOURCE);
    // Create the symlink target first so Windows can resolve it right away.
    fs.mkdirSync(path.join(workspace, 'src'), { recursive: true });
    try {
      fs.symlinkSync(outside, path.join(workspace, 'linked'), 'dir');
      fs.symlinkSync(path.join(workspace, 'app.js'), path.join(workspace, 'alias.js'), 'file');
      // A symlink to a directory inside the workspace stays contained. The
      // explicit `dir` type matters on Windows: a file-type symlink to a
      // directory fails stat/realpath with EPERM.
      fs.symlinkSync(path.join(workspace, 'src'), path.join(workspace, 'inner'), 'dir');
    } catch {
      return; // platform without symlink permission
    }

    const escaping = resolveContainedPath(workspace, 'linked/app.js');
    expect(escaping.ok).toBe(false);
    if (!escaping.ok) expect(escaping.error).toContain('path escapes project root');

    // Symlink components are never written through, even when contained.
    const viaSymlink = validateWriteTarget(workspace, 'alias.js');
    expect(viaSymlink.ok).toBe(false);
    if (!viaSymlink.ok) expect(viaSymlink.error).toContain('refusing to write through symlink');

    const inner = resolveContainedPath(workspace, 'inner/new.js');
    expect(inner.ok).toBe(true);

    const normal = validateWriteTarget(workspace, 'src/new.js');
    expect(normal.ok).toBe(true);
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

    const crlf = planPatch(
      new Map([['app.js', 'let a = 1;\r\nlet b = 2;\r\n']]),
      editAppPatch('let a = 1;\nlet b = 2;', 'let a = 1;\nlet b = 3;'),
      { root, allowed },
    );
    expect(crlf.ok && crlf.plan.writes.get('app.js')).toBe('let a = 1;\r\nlet b = 3;\r\n');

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
  it('copies sources and top-level dep/build dirs as real isolated copies, never symlinks to the workspace', () => {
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
      // Top-level node_modules/vendor/target/dist are real copies (CoW when
      // supported), never symlinks pointing back into the live workspace.
      for (const dep of ['node_modules', 'vendor', 'target', 'dist']) {
        const st = fs.lstatSync(path.join(copy.dir, dep));
        expect(st.isSymbolicLink()).toBe(false);
        expect(st.isDirectory()).toBe(true);
      }
      expect(fs.readFileSync(path.join(copy.dir, 'node_modules/dep/index.js'), 'utf8')).toBe(
        'module.exports = 1;\n',
      );
      expect(fs.readFileSync(path.join(copy.dir, 'vendor/lib.php'), 'utf8')).toBe('<?php\n');
      expect(fs.readFileSync(path.join(copy.dir, 'target/debug.txt'), 'utf8')).toBe('x\n');
      expect(fs.readFileSync(path.join(copy.dir, 'dist/bundle.js'), 'utf8')).toBe('x\n');
    } finally {
      copy.cleanup();
    }
    expect(fs.existsSync(copy.dir)).toBe(false);
  });

  it('excludes a .git pointer file (linked worktree) and nested .git files regardless of type', () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(root, '.git', 'gitdir: /somewhere/.git/worktrees/x\n');
    writeFile(root, 'node_modules/dep/.git', 'gitdir: elsewhere\n');
    writeFile(root, 'node_modules/dep/index.js', 'module.exports = 1;\n');

    const copy = createIsolatedCopy(root);
    try {
      expect(fs.existsSync(path.join(copy.dir, '.git'))).toBe(false);
      expect(fs.existsSync(path.join(copy.dir, 'node_modules/dep/.git'))).toBe(false);
      expect(fs.existsSync(path.join(copy.dir, 'node_modules/dep/index.js'))).toBe(true);
    } finally {
      copy.cleanup();
    }
  });

  it('preserves in-project symlinks as relative links inside the copy and skips escaping ones', () => {
    const root = tmp();
    const outside = tmp();
    writeFile(root, 'packages/lib/index.js', 'module.exports = 2;\n');
    writeFile(root, 'src/main.js', 'console.log(1);\n');
    writeFile(root, 'node_modules/.keep', '');
    writeFile(outside, 'secret.txt', 'secret\n');
    const localLink = path.join(root, 'node_modules/local-link');
    const escapeLink = path.join(root, 'node_modules/escape.txt');
    const srcLink = path.join(root, 'src/link.js');
    const srcEscapeLink = path.join(root, 'src/escape.js');
    try {
      fs.symlinkSync(path.join('..', 'packages', 'lib'), localLink, 'dir');
      fs.symlinkSync(path.join(outside, 'secret.txt'), escapeLink, 'file');
      fs.symlinkSync(path.join('main.js'), srcLink, 'file');
      fs.symlinkSync(path.join(outside, 'secret.txt'), srcEscapeLink, 'file');
    } catch {
      return; // platform without symlink permission
    }

    const copy = createIsolatedCopy(root);
    try {
      const copiedLink = path.join(copy.dir, 'node_modules/local-link');
      expect(fs.lstatSync(copiedLink).isSymbolicLink()).toBe(true);
      // Links stay relative and resolve inside the copied tree, not the live workspace.
      expect(path.isAbsolute(fs.readlinkSync(copiedLink))).toBe(false);
      expect(fs.realpathSync(copiedLink)).toBe(
        fs.realpathSync(path.join(copy.dir, 'packages/lib')),
      );

      const copiedSrcLink = path.join(copy.dir, 'src/link.js');
      expect(fs.lstatSync(copiedSrcLink).isSymbolicLink()).toBe(true);
      expect(path.isAbsolute(fs.readlinkSync(copiedSrcLink))).toBe(false);
      expect(fs.realpathSync(copiedSrcLink)).toBe(
        fs.realpathSync(path.join(copy.dir, 'src/main.js')),
      );
      expect(fs.readFileSync(copiedSrcLink, 'utf8')).toBe('console.log(1);\n');

      // Escaping symlinks are dropped, not recreated pointing outside the copy.
      expect(fs.existsSync(path.join(copy.dir, 'node_modules/escape.txt'))).toBe(false);
      expect(fs.existsSync(path.join(copy.dir, 'src/escape.js'))).toBe(false);
    } finally {
      copy.cleanup();
    }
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
      checks: [
        {
          name: 'node-check-created.js',
          command: ['node', '--check', 'created.js'],
          timeoutMs: 30000,
        },
      ],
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

  it('rejects a patch path through a symlinked parent that escapes the workspace', async () => {
    const outside = tmp();
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(outside, 'app.js', APP_SOURCE);
    const linkPath = path.join(root, 'linked');
    try {
      fs.symlinkSync(outside, linkPath, 'dir');
    } catch {
      return; // platform without symlink permission
    }
    const packId = writeTestPack({
      files: [{ path: 'linked/app.js' }, { path: 'app.js' }],
      checks: [{ name: 'ok', command: ['node', '-e', 'process.exit(0)'], timeoutMs: 10000 }],
    });

    const result = await verifyPatch(
      {
        packId,
        patch: { files: { 'linked/app.js': '// mutated through symlink\n' } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(false);
    expect(result.applied).toBe(false);
    expect(result.next).toBe('fix');
    expect(result.error).toContain('path escapes project root: linked/app.js');
    expect(fs.readFileSync(path.join(outside, 'app.js'), 'utf8')).toBe(APP_SOURCE);
  });

  it('rejects a symlinked target file whose realpath escapes the workspace', async () => {
    const outside = tmp();
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(outside, 'real.js', APP_SOURCE);
    const linkPath = path.join(root, 'linked.js');
    try {
      fs.symlinkSync(path.join(outside, 'real.js'), linkPath, 'file');
    } catch {
      return; // platform without symlink permission
    }
    const packId = writeTestPack({
      files: [{ path: 'linked.js' }, { path: 'app.js' }],
      checks: [{ name: 'ok', command: ['node', '-e', 'process.exit(0)'], timeoutMs: 10000 }],
    });

    const result = await verifyPatch(
      {
        packId,
        patch: { files: { 'linked.js': '// mutated through symlink\n' } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(false);
    expect(result.applied).toBe(false);
    expect(result.error).toContain('path escapes project root: linked.js');
    expect(fs.readFileSync(path.join(outside, 'real.js'), 'utf8')).toBe(APP_SOURCE);
  });

  it('requires all new files in a create-mode patch before checks and attempts', async () => {
    const root = tmp();
    const packId = writeTestPack({
      mode: 'create',
      files: [
        { path: 'app.js', status: 'new' },
        { path: 'index.html', status: 'new' },
        { path: 'style.css', status: 'new' },
      ],
      checks: [
        {
          name: 'node-check-app.js',
          command: ['node', '--check', 'app.js'],
          timeoutMs: 30000,
        },
      ],
    });
    const deps = { projectRoot: root, config: { verify: { checks: [] } } };

    const partial = await verifyPatch(
      { packId, patch: { files: { 'index.html': '<!doctype html>\n<html></html>\n' } } },
      deps,
    );
    expect(partial.ok).toBe(false);
    expect(partial.applied).toBe(false);
    expect(partial.next).toBe('fix');
    expect(partial.error).toBe('missing new files: app.js, style.css');
    expect(partial.missingFiles).toEqual(['app.js', 'style.css']);
    expect(partial.attempt).toBe(0);
    expect(partial.checks).toBeUndefined();
    expect(fs.existsSync(verifyLogPath(packId, 1))).toBe(false);
    expect(fs.existsSync(path.join(root, 'index.html'))).toBe(false);
    expect((readPack(packId) as Record<string, unknown>).attempts).toBe(0);

    const full = await verifyPatch(
      {
        packId,
        patch: {
          files: {
            'app.js': 'console.log(1);\n',
            'index.html':
              '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Demo</title></head><body><main><h1>Demo</h1><p>A small page used by the verification test.</p></main></body></html>\n',
            'style.css': 'body { margin: 0; }\n',
          },
        },
        applyOnPass: true,
      },
      deps,
    );
    expect(full.ok).toBe(true);
    expect(full.applied).toBe(true);
    expect(full.next).toBe('done');
    expect(full.attempt).toBe(1);
    expect(full.changedFiles).toEqual(['app.js', 'index.html', 'style.css']);
    expect(full.checks?.map((c) => c.name)).toEqual([
      'node-check-app.js',
      'web-quality',
      'web-load',
      'web-layout',
    ]);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe('console.log(1);\n');
    expect(fs.readFileSync(path.join(root, 'style.css'), 'utf8')).toBe('body { margin: 0; }\n');
  });

  it('requires explicitly listed new files even with a create-mode wildcard', async () => {
    const root = tmp();
    const packId = writeTestPack({
      mode: 'create',
      files: [{ path: 'lib/main.js', status: 'new' }],
      allowedPaths: ['*', 'lib/main.js'],
    });
    const result = await verifyPatch(
      { packId, patch: { files: { 'other.js': 'console.log(1);' } }, applyOnPass: true },
      { projectRoot: root },
    );
    expect(result).toMatchObject({ ok: false, attempt: 0, missingFiles: ['lib/main.js'] });
    expect(fs.existsSync(path.join(root, 'other.js'))).toBe(false);
  });

  it('preserves a wildcard destination created while checks are running', async () => {
    const root = tmp();
    const destination = path.join(root, 'new.js');
    const packId = writeTestPack({
      mode: 'create',
      allowedPaths: ['*'],
      files: [],
      checks: [
        {
          name: 'Concurrent workspace write',
          command: [
            'node',
            '-e',
            'require("node:fs").writeFileSync(process.argv[1], "keep\\n")',
            destination,
          ],
        },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: { files: { 'new.js': 'console.log(1);' } }, applyOnPass: true },
      { projectRoot: root },
    );
    expect(result).toMatchObject({
      ok: false,
      applied: false,
      error: 'stale',
    });
    expect(result.checks).toContainEqual(
      expect.objectContaining({ name: 'Concurrent workspace write', ok: true }),
    );
    expect(fs.readFileSync(destination, 'utf8')).toBe('keep\n');
  });

  it('restores earlier writes when a later exclusive publish fails', async () => {
    const root = tmp();
    const realRoot = fs.realpathSync(root);
    const race = path.join(realRoot, 'late.js');
    writeFile(root, 'existing.js', 'console.log("original");');
    const packId = writeTestPack({
      mode: 'create',
      allowedPaths: ['*'],
      files: [{ path: 'existing.js' }],
    });
    const linkSync = fs.linkSync;
    const publish = vi.spyOn(fs, 'linkSync').mockImplementation((source, destination) => {
      if (
        path.basename(String(destination)) === 'late.js' &&
        fs.realpathSync(path.dirname(String(destination))) === realRoot
      ) {
        fs.writeFileSync(race, 'concurrent content', { flag: 'wx' });
      }
      linkSync(source, destination);
    });

    try {
      const result = await verifyPatch(
        {
          packId,
          applyOnPass: true,
          patch: {
            files: {
              'new.js': 'console.log(1);',
              'existing.js': 'console.log(2);',
              'late.js': 'console.log(3);',
            },
          },
        },
        { projectRoot: root },
      );
      expect(result).toMatchObject({ ok: false, applied: false, error: 'stale' });
      expect(fs.existsSync(path.join(root, 'new.js'))).toBe(false);
      expect(fs.readFileSync(path.join(root, 'existing.js'), 'utf8')).toBe(
        'console.log("original");',
      );
      expect(fs.readFileSync(race, 'utf8')).toBe('concurrent content');
    } finally {
      publish.mockRestore();
    }
  });

  it('rejects case aliases before checks on a case-insensitive scratch filesystem', async () => {
    const root = tmp();
    const scratch = createIsolatedCopy(root);
    let caseInsensitive: boolean;
    try {
      writeFile(scratch.dir, 'CaseProbe', '');
      caseInsensitive = fs.existsSync(path.join(scratch.dir, 'caseprobe'));
    } finally {
      scratch.cleanup();
    }
    if (!caseInsensitive) return;

    const packId = writeTestPack({ mode: 'create', allowedPaths: ['*'], files: [] });
    const result = await verifyPatch(
      {
        packId,
        applyOnPass: true,
        patch: { files: { 'App.js': 'console.log(1);', 'app.js': 'console.log(2);' } },
      },
      { projectRoot: root },
    );
    expect(result).toMatchObject({ ok: false, applied: false, attempt: 0 });
    expect(fs.existsSync(path.join(root, 'App.js'))).toBe(false);
  });

  it('accepts safe new files under a create-mode wildcard but rejects unlisted existing files', async () => {
    const root = tmp();
    writeFile(root, '.git/HEAD', 'ref: refs/heads/main\n');
    writeFile(root, 'existing.txt', 'keep\n');
    writeFile(root, 'secret.txt', 'private\n');
    const packId = writeTestPack({
      mode: 'create',
      allowedPaths: ['*', 'app.js'],
      files: [{ path: 'existing.txt' }, { path: 'app.js', status: 'new', optional: true }],
      checks: [],
    });
    const deps = { projectRoot: root, config: { verify: { checks: [] } } };

    const newFile = await verifyPatch(
      {
        packId,
        patch: { files: { 'src/index.js': 'console.log("ok");\n' } },
        applyOnPass: true,
      },
      deps,
    );
    expect(newFile.ok).toBe(true);
    expect(newFile.applied).toBe(true);
    expect(newFile.changedFiles).toEqual(['src/index.js']);
    expect(fs.readFileSync(path.join(root, 'src/index.js'), 'utf8')).toBe('console.log("ok");\n');

    const unlistedExisting = await verifyPatch(
      { packId, patch: { files: { 'secret.txt': 'overwrite\n' } } },
      deps,
    );
    expect(unlistedExisting.ok).toBe(false);
    expect(unlistedExisting.error).toContain('path not allowed: secret.txt');
    expect(fs.readFileSync(path.join(root, 'secret.txt'), 'utf8')).toBe('private\n');

    for (const restricted of [
      'config/.env.local',
      'credentials.json',
      'secrets/config.yaml',
      '.git/blocked.txt',
      'nested/.GIT/blocked.txt',
    ]) {
      const blocked = await verifyPatch(
        {
          packId,
          patch: { files: { [restricted]: 'placeholder', 'other.js': 'console.log(1);' } },
          applyOnPass: true,
        },
        deps,
      );
      expect(blocked.error).toContain(`path not allowed: ${restricted}`);
      expect(fs.existsSync(path.join(root, restricted))).toBe(false);
      expect(fs.existsSync(path.join(root, 'other.js'))).toBe(false);
    }

    const escaping = await verifyPatch(
      { packId, patch: { files: { '../escape.js': 'nope\n' } } },
      deps,
    );
    expect(escaping.ok).toBe(false);
    expect(escaping.error).toContain('invalid path');
  });

  it('filters php-lint checks to changed files and keeps configured checks', async () => {
    if (process.platform === 'win32') return;
    const root = tmp();
    const phpFiles = Array.from({ length: 12 }, (_, i) => `lint${i + 1}.php`);
    for (const file of phpFiles) writeFile(root, file, '<?php echo 1;\n');

    const binDir = tmp('trace-fake-php-bin-');
    const logPath = path.join(binDir, 'php.log');
    const fakePhp = path.join(binDir, 'php');
    fs.writeFileSync(
      fakePhp,
      `#!/bin/sh\nprintf '%s\\n' "$*" >> "${logPath}"\nif [ "$1" = "-l" ]; then exit 0; fi\nexit 0\n`,
      'utf8',
    );
    fs.chmodSync(fakePhp, 0o755);

    const packId = writeTestPack({
      root,
      files: phpFiles.map((path) => ({ path })),
      checks: [
        ...phpFiles.map((file) => ({
          name: `php-lint-${file}`,
          command: ['php', '-l', file],
          timeoutMs: 10000,
        })),
        { name: 'configured-check', command: 'true', timeoutMs: 10000 },
      ],
    });

    const oldPath = process.env.PATH;
    const oldLog = process.env.TRACE_FAKE_PHP_LOG;
    process.env.PATH = `${binDir}${path.delimiter}${oldPath ?? ''}`;
    process.env.TRACE_FAKE_PHP_LOG = logPath;
    try {
      const result = await verifyPatch(
        {
          packId,
          patch: {
            files: {
              'lint1.php': '<?php echo 2;\n',
              'lint2.php': '<?php echo 3;\n',
            },
          },
          applyOnPass: false,
        },
        { projectRoot: root, config: { verify: { checks: [] } } },
      );
      expect(result.ok).toBe(true);
      expect(result.checks?.map((c) => c.name)).toEqual([
        'php-lint-lint1.php',
        'php-lint-lint2.php',
        'configured-check',
      ]);
      expect(result.attempt).toBe(1);
      const invocations = fs
        .readFileSync(logPath, 'utf8')
        .trim()
        .split('\n')
        .filter((line) => line.startsWith('-l '));
      expect(invocations).toEqual(['-l lint1.php', '-l lint2.php']);
    } finally {
      if (oldPath === undefined) delete process.env.PATH;
      else process.env.PATH = oldPath;
      if (oldLog === undefined) delete process.env.TRACE_FAKE_PHP_LOG;
      else process.env.TRACE_FAKE_PHP_LOG = oldLog;
    }
  });

  it('probes the PHP runtime once for multiple changed PHP auto checks', async () => {
    if (process.platform === 'win32') return;
    const root = tmp();
    writeFile(root, 'composer.json', JSON.stringify({ require: { php: '^8.0' } }));
    writeFile(root, 'one.php', '<?php echo 1;\n');
    writeFile(root, 'two.php', '<?php echo 1;\n');
    const fakeHome = tmp('trace-fake-php-home-');
    const binDir = tmp('trace-fake-php-cache-');
    const logPath = path.join(binDir, 'php.log');
    const fakePhp = path.join(binDir, 'php');
    fs.writeFileSync(
      fakePhp,
      `#!/bin/sh\nprintf '%s\\n' "$*" >> "${logPath}"\nif [ "$1" = "-r" ]; then printf '8.2.0'; exit 0; fi\nexit 0\n`,
      'utf8',
    );
    fs.chmodSync(fakePhp, 0o755);
    const packId = writeTestPack({
      root,
      files: [{ path: 'one.php' }, { path: 'two.php' }],
      checks: [
        { name: 'php-lint-one.php', command: ['php', '-l', 'one.php'], timeoutMs: 10000 },
        { name: 'php-lint-two.php', command: ['php', '-l', 'two.php'], timeoutMs: 10000 },
      ],
    });

    const oldPath = process.env.PATH;
    const oldHome = process.env.HOME;
    process.env.PATH = `${binDir}${path.delimiter}${oldPath ?? ''}`;
    process.env.HOME = fakeHome;
    try {
      const result = await verifyPatch(
        {
          packId,
          patch: {
            files: {
              'one.php': '<?php echo 2;\n',
              'two.php': '<?php echo 3;\n',
            },
          },
          applyOnPass: false,
        },
        { projectRoot: root, config: { verify: { checks: [] } } },
      );
      expect(result.ok).toBe(true);
      expect(result.checks?.map((c) => c.name)).toEqual(['php-lint-one.php', 'php-lint-two.php']);
      const lines = fs.readFileSync(logPath, 'utf8').trim().split('\n');
      expect(lines.filter((line) => line.startsWith('-r '))).toEqual(['-r echo PHP_VERSION;']);
      expect(lines.filter((line) => line.startsWith('-l '))).toEqual(['-l one.php', '-l two.php']);
    } finally {
      if (oldPath === undefined) delete process.env.PATH;
      else process.env.PATH = oldPath;
      if (oldHome === undefined) delete process.env.HOME;
      else process.env.HOME = oldHome;
    }
  });

  it('adds changed-file syntax checks alongside non-empty pack checks', async () => {
    if (process.platform === 'win32') return;
    const root = tmp();
    writeFile(root, 'composer.json', JSON.stringify({ require: { php: '^8.0' } }));
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(root, 'one.php', '<?php echo 1;\n');
    const fakeHome = tmp('trace-fake-php-home-');
    const binDir = tmp('trace-fake-php-pack-');
    const fakePhp = path.join(binDir, 'php');
    fs.writeFileSync(
      fakePhp,
      `#!/bin/sh\nif [ "$1" = "-r" ]; then printf '8.2.0'; exit 0; fi\nexit 0\n`,
      'utf8',
    );
    fs.chmodSync(fakePhp, 0o755);
    const packId = writeTestPack({
      root,
      files: [{ path: 'app.js' }, { path: 'one.php' }],
      checks: [{ name: 'configured-check', command: 'true', timeoutMs: 10000 }],
    });

    const oldPath = process.env.PATH;
    const oldHome = process.env.HOME;
    process.env.PATH = `${binDir}${path.delimiter}${oldPath ?? ''}`;
    process.env.HOME = fakeHome;
    try {
      const result = await verifyPatch(
        {
          packId,
          patch: {
            files: {
              'app.js': 'console.log(2);\n',
              'one.php': '<?php echo 2;\n',
            },
          },
          applyOnPass: false,
        },
        { projectRoot: root, config: { verify: { checks: [] } } },
      );
      expect(result.ok).toBe(true);
      expect(result.checks?.map((c) => c.name)).toEqual([
        'configured-check',
        'node-check-app.js',
        'php-lint-one.php',
      ]);
    } finally {
      if (oldPath === undefined) delete process.env.PATH;
      else process.env.PATH = oldPath;
      if (oldHome === undefined) delete process.env.HOME;
      else process.env.HOME = oldHome;
    }
  });

  it('resolves a newer Herd php for PHP projects and falls back to PATH php', () => {
    if (process.platform === 'win32') return;
    const root = tmp();
    writeFile(root, 'composer.json', JSON.stringify({ require: { php: '^8.0' } }));
    const fakeHome = tmp('trace-fake-home-');
    const herdPhp = path.join(fakeHome, 'Library', 'Application Support', 'Herd', 'bin', 'php');
    const binDir = tmp('trace-fake-php-path-');
    const pathPhp = path.join(binDir, 'php');
    const writeFake = (file: string, version: string): void => {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(
        file,
        `#!/bin/sh\nif [ "$1" = "-r" ]; then printf '%s' '${version}'; exit 0; fi\nif [ "$1" = "-v" ]; then echo 'PHP ${version}'; exit 0; fi\nexit 0\n`,
        'utf8',
      );
      fs.chmodSync(file, 0o755);
    };
    writeFake(herdPhp, '8.2.15');
    writeFake(pathPhp, '7.4.33');

    const oldPath = process.env.PATH;
    const oldHome = process.env.HOME;
    process.env.PATH = `${binDir}${path.delimiter}${oldPath ?? ''}`;
    process.env.HOME = fakeHome;
    try {
      expect(resolvePhpInterpreter(root)).toBe(herdPhp);
      expect(detectSyntaxChecks(['lint1.php'], root)[0]?.command).toEqual([
        herdPhp,
        '-l',
        'lint1.php',
      ]);

      // A newer PATH php wins over the older Herd runtime.
      writeFake(pathPhp, '8.4.0');
      expect(resolvePhpInterpreter(root)).toBe('php');

      // Non-PHP projects always use PATH php (deterministic fake php tests).
      const plain = tmp();
      expect(resolvePhpInterpreter(plain)).toBe('php');
    } finally {
      if (oldPath === undefined) delete process.env.PATH;
      else process.env.PATH = oldPath;
      if (oldHome === undefined) delete process.env.HOME;
      else process.env.HOME = oldHome;
    }
  });

  it('keeps configured/custom checks (even auto-like names) when filtering syntax checks', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(root, 'style.css', 'body {}\n');
    const packId = writeTestPack({
      files: [{ path: 'app.js' }, { path: 'style.css' }],
      checks: [
        { name: 'node-check-app.js', command: 'node -e "process.exit(0)"', timeoutMs: 10000 },
        { name: 'custom-check', command: 'true', timeoutMs: 10000 },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: { files: { 'style.css': 'body { margin: 0; }\n' } } },
      { projectRoot: root, config: { verify: { checks: [] } } },
    );
    expect(result.ok).toBe(true);
    expect(result.changedFiles).toEqual(['style.css']);
    expect(result.checks?.map((c) => c.name)).toEqual(['node-check-app.js', 'custom-check']);
  });

  it('drops auto syntax checks for files the patch did not change', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(root, 'tool.py', 'value = 1\n');
    writeFile(root, 'style.css', 'body {}\n');
    const packId = writeTestPack({
      root,
      files: [{ path: 'app.js' }, { path: 'tool.py' }, { path: 'style.css' }],
      checks: [
        { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 10000 },
        {
          name: 'python-compile-tool.py',
          command: ['python3', '-m', 'py_compile', 'tool.py'],
          timeoutMs: 10000,
        },
        { name: 'auto-argv-check', command: ['node', '--check', '--', 'app.js'], timeoutMs: 10000 },
        { name: 'configured-check', command: 'true', timeoutMs: 10000 },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: { files: { 'style.css': 'body { margin: 0; }\n' } } },
      { projectRoot: root, config: { verify: { checks: [] } } },
    );
    expect(result.ok).toBe(true);
    expect(result.changedFiles).toEqual(['style.css']);
    expect(result.checks?.map((c) => c.name)).toEqual(['configured-check']);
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

  it('lets an agent edit project files outside the pack, but not one-shot', async () => {
    const root = tmp();
    writeFile(root, 'a.js', 'const a = 1;\n');
    writeFile(root, 'other.js', 'const b = 1;\n');
    writeFile(root, '.env', 'KEY=1\n');
    writeFile(root, '.trace-mcp/guard-mode', 'strict\n');
    for (const f of ['.claude/settings.json', 'package.json']) writeFile(root, f, '{}\n');
    writeFile(root, '.husky/hook.js', 'x\n');
    const run = (patch: unknown, anyProjectFile: boolean) =>
      verifyPatch(
        {
          packId: writeTestPack({ files: [{ path: 'a.js' }], checks: [], root }),
          patch,
          applyOnPass: true,
        },
        {
          projectRoot: root,
          config: { verify: { run_detected: true, timeout_ms: 10000, checks: [] } },
          anyProjectFile,
        },
      );
    const edit = (file: string, old: string, next: string) => ({
      edits: [{ file, old, new: next }],
    });
    const outside = edit('other.js', 'b = 1', 'b = 2');
    expect(await run(outside, false)).toMatchObject({ applied: false });
    expect((await run(outside, false)).error).toContain('path not allowed');
    expect(await run(outside, true)).toMatchObject({ ok: true, applied: true });
    expect(await run({ files: { 'new.js': 'const c = 1;\n' } }, true)).toMatchObject({ ok: true });
    // Replacing an unseen file whole, secrets, guard state and paths outside stay refused.
    for (const patch of [
      { files: { 'other.js': '' } },
      edit('.env', 'KEY=1', 'KEY=2'),
      edit('.trace-mcp/guard-mode', 'strict', 'off'),
      // These can run code, so the host's own edit prompt must see them.
      edit('.claude/settings.json', '{}', '{"hooks":{}}'),
      edit('.husky/hook.js', 'x', 'y'),
      edit('package.json', '{}', '{"scripts":{}}'),
      { files: { '.mcp.json': '{}' } },
      { files: { '.github/workflows/x.yml': 'on: push' } },
      edit('../a.js', '1', '2'),
    ]) {
      expect(await run(patch, true), JSON.stringify(patch)).toMatchObject({ applied: false });
    }
    expect(fs.readFileSync(path.join(root, 'other.js'), 'utf8')).toBe('const b = 2;\n');
    expect(fs.readFileSync(path.join(root, '.env'), 'utf8')).toBe('KEY=1\n');
  });

  it('keeps the create-mode wildcard for an agent: any safe new file, no overwrite', async () => {
    const root = tmp();
    writeFile(root, 'README.md', 'mine\n');
    const run = (files: Record<string, string>) =>
      verifyPatch(
        {
          packId: writeTestPack({
            files: [{ path: 'app.js', status: 'new', optional: true }],
            checks: [],
            mode: 'create',
            allowedPaths: ['*', 'app.js', '.claude/settings.json'],
            root,
          }),
          patch: { files },
          applyOnPass: true,
        },
        {
          projectRoot: root,
          config: { verify: { run_detected: true, timeout_ms: 10000, checks: [] } },
          anyProjectFile: true,
        },
      );
    const app = { 'app.js': 'const a = 1;\n' };
    expect(await run({ ...app, 'README.md': 'yours\n' })).toMatchObject({ applied: false });
    expect(await run({ ...app, '.env': 'KEY=1\n' })).toMatchObject({ applied: false });
    for (const file of [
      '.claude/settings.json',
      '.mcp.json',
      'packages/a/.mcp.json',
      '.github/workflows/ci.yml',
      '.husky/pre-commit',
      '.vscode/tasks.json',
      '.devcontainer/devcontainer.json',
      '.eslintrc.js',
    ]) {
      expect(await run({ ...app, [file]: '{}\n' }), file).toMatchObject({ applied: false });
      expect(fs.existsSync(path.join(root, file)), file).toBe(false);
    }
    const added = {
      '.gitignore': 'dist\n',
      'package.json': '{}\n',
      'styles/theme.css': 'a{}\n',
      'docs/about.md': 'x\n',
    };
    expect(await run({ ...app, ...added })).toMatchObject({ ok: true, applied: true });
    expect(fs.readFileSync(path.join(root, 'styles/theme.css'), 'utf8')).toBe('a{}\n');
    expect(fs.readFileSync(path.join(root, 'README.md'), 'utf8')).toBe('mine\n');
  });

  it('keeps check/test/config files read-only even when the pack lists them', async () => {
    const root = tmp();
    writeFile(root, 'app.js', 'const a = 1;\n');
    writeFile(root, 'tools/verify.js', 'process.exit(0);\n');
    writeFile(root, 'tests/foo.test.ts', 'test("x", () => {});\n');
    writeFile(root, 'package.json', JSON.stringify({ scripts: { test: 'node tools/verify.js' } }));
    const packId = writeTestPack({
      files: [
        { path: 'tests/foo.test.ts' },
        { path: 'tools/verify.js' },
        { path: 'package.json' },
        { path: 'app.js' },
      ],
      checks: [{ name: 'npm test', command: 'npm test', timeoutMs: 10000 }],
      root,
    });
    const deps = {
      projectRoot: root,
      config: { verify: { run_detected: true, timeout_ms: 10000, checks: [] } },
      anyProjectFile: true,
    };
    const runVerify = (projectRoot: string, id: string, patch: unknown, verifyDeps: typeof deps) =>
      verifyPatch({ packId: id, patch, applyOnPass: true }, { ...verifyDeps, projectRoot });
    const edit = (file: string, old: string, next: string) => ({
      edits: [{ file, old, new: next }],
    });
    for (const patch of [
      edit('tests/foo.test.ts', 'test(', 'xit('),
      edit('tools/verify.js', 'exit(0)', 'exit(1)'),
      edit('package.json', 'node tools/verify.js', 'node -e "process.exit(1)"'),
      { files: { 'tests/foo.test.ts': 'test("x", () => {});\n' } },
      { files: { 'tools/verify.js': 'process.exit(0);\n' } },
      { files: { 'package.json': '{"scripts":{"test":"true"}}\n' } },
    ]) {
      const result = await runVerify(root, packId, patch, deps);
      expect(result, JSON.stringify(patch)).toMatchObject({ ok: false, applied: false });
      expect(result.error, JSON.stringify(patch)).toMatch(/defines the/);
    }
    // The ordinary source file the task edits still passes.
    const ok = await runVerify(root, packId, edit('app.js', 'a = 1', 'a = 2'), deps);
    expect(ok).toMatchObject({ ok: true, applied: true });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe('const a = 2;\n');
  });

  it('refuses a patch when a check-defining file changed after the pack was built', async () => {
    const root = tmp();
    writeFile(root, 'app.js', 'const a = 1;\n');
    writeFile(root, 'tools/verify.js', 'process.exit(0);\n');
    writeFile(root, 'package.json', JSON.stringify({ scripts: { test: 'node tools/verify.js' } }));
    const packId = writeTestPack({
      files: [{ path: 'app.js' }, { path: 'package.json' }],
      checks: [{ name: 'npm test', command: 'npm test', timeoutMs: 10000 }],
      checkSources: {
        'package.json': sha256Hex(fs.readFileSync(path.join(root, 'package.json'), 'utf8')),
        'tools/verify.js': sha256Hex('process.exit(0);\n'),
      },
    });
    // A manifest/helper edit between pack build and verify must not redefine checks.
    writeFile(
      root,
      'package.json',
      JSON.stringify({ scripts: { test: 'node -e "process.exit(0)"' } }),
    );
    const result = await verifyPatch(
      {
        packId,
        patch: { edits: [{ file: 'app.js', old: 'a = 1', new: 'a = 2' }] },
        applyOnPass: true,
      },
      {
        projectRoot: root,
        config: { verify: { run_detected: false, timeout_ms: 10000, checks: [] } },
      },
    );
    expect(result).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(result.error).toContain('check source changed since pack was built: package.json');
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe('const a = 1;\n');
  });

  it('honors verify.protected_paths for helpers not named by a check command', async () => {
    const root = tmp();
    writeFile(root, 'app.js', 'const a = 1;\n');
    writeFile(root, 'fixtures/input.txt', 'x\n');
    const packId = writeTestPack({
      files: [{ path: 'app.js' }, { path: 'fixtures/input.txt' }],
      checks: [{ name: 'ok', command: ['node', '-e', 'process.exit(0)'] }],
    });
    const run = (patch: unknown) =>
      verifyPatch(
        { packId, patch, applyOnPass: true },
        {
          projectRoot: root,
          config: {
            verify: {
              run_detected: false,
              timeout_ms: 10000,
              checks: [],
              protected_paths: ['fixtures/'],
            },
          },
        },
      );
    const blocked = await run({ files: { 'fixtures/input.txt': 'y\n' } });
    expect(blocked).toMatchObject({ ok: false, applied: false });
    expect(blocked.error).toContain('defines the checks and is read-only');
    const ok = await run({ edits: [{ file: 'app.js', old: 'a = 1', new: 'a = 2' }] });
    expect(ok).toMatchObject({ ok: true, applied: true });
  });

  it('blocks dot-paths in create mode even without anyProjectFile', async () => {
    const root = tmp();
    writeFile(root, 'README.md', 'mine\n');
    const run = (files: Record<string, string>) =>
      verifyPatch(
        {
          packId: writeTestPack({
            files: [{ path: 'app.js', status: 'new' }],
            checks: [],
            mode: 'create',
            root,
          }),
          patch: { files },
          applyOnPass: true,
        },
        {
          projectRoot: root,
          config: { verify: { run_detected: true, timeout_ms: 10000, checks: [] } },
        },
      );
    const app = { 'app.js': 'const a = 1;\n' };
    for (const file of [
      '.claude/settings.json',
      '.github/workflows/x.yml',
      '.husky/pre-commit',
      '.mcp.json',
      '.vscode/tasks.json',
    ]) {
      const result = await run({ ...app, [file]: '{}\n' });
      expect(result, file).toMatchObject({ ok: false, applied: false });
      expect(result.error, file).toContain('automation dot-path');
      expect(fs.existsSync(path.join(root, file)), file).toBe(false);
    }
    // A new manifest scaffold is still allowed on first creation.
    const created = await run({ ...app, 'package.json': '{"scripts":{}}\n' });
    expect(created).toMatchObject({ ok: true, applied: true });
    expect(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).toBe('{"scripts":{}}\n');
  });

  it('checks Go syntax with gofmt, which ships with Go', () => {
    expect(detectSyntaxChecks(['pkg/a.go'], undefined, 'php')).toMatchObject([
      { name: 'gofmt-pkg/a.go', command: ['gofmt', '-e', '-l', 'pkg/a.go'] },
    ]);
  });

  it('fails verification when no checks resolve instead of passing vacuously', async () => {
    const root = tmp();
    writeFile(root, 'app.ts', 'export const value = 1;\n');
    const packId = writeTestPack({ files: [{ path: 'app.ts' }], checks: [] });

    const result = await verifyPatch(
      {
        packId,
        patch: { files: { 'app.ts': 'export const value = 2;\n' } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: { run_detected: true, checks: [] } } },
    );

    expect(result.ok).toBe(false);
    expect(result.applied).toBe(false);
    expect(result.next).toBe('fix');
    expect(result.error).toBe('no_checks');
    // Never applied, even though the patch was valid and apply_on_pass was true.
    expect(fs.readFileSync(path.join(root, 'app.ts'), 'utf8')).toBe('export const value = 1;\n');
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(0);
    expect(fs.existsSync(verifyLogPath(packId, 1))).toBe(false);
  });

  it.skipIf(process.platform === 'win32')(
    'does not judge a patch by checks that already fail without it',
    async () => {
      const root = tmp();
      writeFile(root, 'a.txt', 'one\n');
      const red = { name: 'red', command: 'exit 1' };
      const green = { name: 'green', command: 'grep -q two a.txt' };
      const run = (checks: PackOptions['checks'], next = 'two') => {
        const packId = writeTestPack({ files: [{ path: 'a.txt' }], checks, root });
        return verifyPatch(
          {
            packId,
            patch: { edits: [{ file: 'a.txt', old: 'one', new: next }] },
            applyOnPass: true,
          },
          {
            projectRoot: root,
            config: { verify: { run_detected: false, checks: [] } },
            skipFailingBaseline: true,
          },
        );
      };
      const read = () => fs.readFileSync(path.join(root, 'a.txt'), 'utf8');

      // Nothing left to judge it: never applied, and the caller learns why.
      expect(await run([red])).toMatchObject({
        ok: false,
        applied: false,
        error: 'no_checks',
        skippedChecks: ['red'],
      });
      expect(read()).toBe('one\n');
      // A check the patch breaks still fails it (`keep` passes on the original).
      const keep = { name: 'keep', command: 'grep -q one a.txt' };
      const broken = await run([red, keep]);
      expect(broken).toMatchObject({ ok: false, applied: false, next: 'fix' });
      expect(broken.checks?.map((c) => c.name)).toEqual(['keep']);
      expect(read()).toBe('one\n');
      // The healthy check decides.
      expect(await run([red, green])).toMatchObject({
        ok: true,
        applied: true,
        skippedChecks: ['red'],
      });
      expect(read()).toBe('two\n');
    },
  );

  it.skipIf(process.platform === 'win32')(
    'reports no_checks when no check could start, and does not retry a missing tool',
    async () => {
      const root = tmp();
      writeFile(root, 'a.txt', 'one\n');
      const missing = { name: 'missing', command: 'trace-mcp-no-such-tool' };
      const run = (checks: PackOptions['checks']) => {
        const packId = writeTestPack({ files: [{ path: 'a.txt' }], checks, root });
        return verifyPatch(
          {
            packId,
            patch: { edits: [{ file: 'a.txt', old: 'one', new: 'two' }] },
            applyOnPass: true,
          },
          { projectRoot: root, config: { verify: { run_detected: false, checks: [] } } },
        );
      };
      expect(await run([missing])).toMatchObject({
        ok: false,
        error: 'no_checks',
        applied: false,
        next: 'agent',
      });
      const mixed = await run([missing, { name: 'ok', command: 'exit 0' }]);
      expect(mixed).toMatchObject({ ok: false, next: 'agent', applied: false });
      expect(mixed.error).toContain('check missing could not start');
      expect(mixed.error).toContain('the patch was not judged');
      expect(fs.readFileSync(path.join(root, 'a.txt'), 'utf8')).toBe('one\n');
    },
  );

  it('does not count a timed-out check as a failed patch attempt', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [
        {
          name: 'slow',
          command: ['node', '-e', 'setTimeout(() => {}, 5000)'],
          timeoutMs: 1000,
        },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: true },
      { projectRoot: root, config: { verify: { run_detected: false, checks: [] } } },
    );
    expect(result).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(result.error).toBe('check slow timed out after 1000ms; the patch was not judged');
    expect(result.checks?.[0]).toMatchObject({
      name: 'slow',
      ok: false,
      timedOut: true,
    });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(1);
    expect(persisted.failedAttempts).toBe(0);
  }, 15_000);

  it('still returns next fix when a genuine failure accompanies a timeout', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [
        { name: 'slow', command: ['node', '-e', 'setTimeout(() => {}, 5000)'], timeoutMs: 1000 },
        { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 10_000 },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: { files: { 'app.js': 'function broken( {\n' } }, applyOnPass: true },
      { projectRoot: root, config: { verify: { run_detected: false, checks: [] } } },
    );
    expect(result).toMatchObject({ ok: false, applied: false, next: 'fix' });
    expect(result.checks?.map((c) => c.ok)).toEqual([false, false]);
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.failedAttempts).toBe(1);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
  }, 15_000);

  it.skipIf(process.platform === 'win32')(
    'does not count a spawn error as a failed patch attempt',
    async () => {
      const root = tmp();
      writeFile(root, 'app.js', APP_SOURCE);
      const packId = writeTestPack({
        files: [{ path: 'app.js' }],
        checks: [
          {
            name: 'missing-binary',
            command: ['trace-mcp-no-such-binary-xyz'],
            timeoutMs: 10_000,
          },
        ],
      });
      const result = await verifyPatch(
        { packId, patch: editAppPatch(), applyOnPass: true },
        { projectRoot: root, config: { verify: { run_detected: false, checks: [] } } },
      );
      expect(result).toMatchObject({ ok: false, applied: false, next: 'agent' });
      expect(result.error).toBe('no_checks');
      expect(result.checks?.[0]).toMatchObject({
        name: 'missing-binary',
        ok: false,
        exitCode: 127,
      });
      const persisted = readPack(packId) as Record<string, unknown>;
      expect(persisted.failedAttempts).toBe(0);
    },
  );

  it('does not exhaust a pack when infra failures leave failedAttempts at zero', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [{ name: 'ok', command: 'exit 0', timeoutMs: 10_000 }],
      maxAttempts: 1,
      attempts: 1,
      failedAttempts: 0,
    });
    const pack = readPack(packId);
    expect(pack).not.toBeNull();
    pack!.lastResult = {
      ok: false,
      next: 'agent',
      applied: false,
      error: 'check slow timed out after 1000ms; the patch was not judged',
    };
    writePack(packId, pack!);

    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: false },
      { projectRoot: root, config: { verify: { run_detected: false, checks: [] } } },
    );
    expect(result).toMatchObject({ ok: true, next: 'apply' });
    expect(result.exhausted).toBeUndefined();
  });

  it('fails a test-like check that exits 0 without running tests', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [
        {
          name: 'test:suite',
          command: ['node', '-e', "console.log('# tests 0')"],
          timeoutMs: 10_000,
        },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: true },
      { projectRoot: root, config: { verify: { run_detected: false, checks: [] } } },
    );
    expect(result).toMatchObject({ ok: false, applied: false, next: 'fix' });
    expect(result.checks?.[0]).toMatchObject({
      name: 'test:suite',
      ok: false,
      exitCode: 0,
      zeroTests: true,
      failure: 'ran 0 tests',
    });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.attempts).toBe(1);
    expect(persisted.failedAttempts).toBe(1);
  });

  it('does not baseline-skip a zero-test failure and lets another check pass it', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [
        {
          name: 'test:suite',
          command: ['node', '-e', "console.log('# tests 0')"],
          timeoutMs: 10_000,
        },
        { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 10_000 },
      ],
    });
    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: true },
      {
        projectRoot: root,
        config: { verify: { run_detected: false, checks: [] } },
        skipFailingBaseline: true,
      },
    );
    expect(result).toMatchObject({ ok: false, applied: false, next: 'fix' });
    expect(result.skippedChecks).toBeUndefined();
    expect(result.checks?.find((c) => c.name === 'test:suite')).toMatchObject({
      ok: false,
      zeroTests: true,
      failure: 'ran 0 tests',
    });
    expect(result.checks?.find((c) => c.name === 'node-check-app.js')).toMatchObject({
      ok: true,
    });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
    const persisted = readPack(packId) as Record<string, unknown>;
    expect(persisted.skippedChecks).toBeUndefined();
  });

  it('keeps check writes into dependency dirs inside the copy and away from the workspace', async () => {
    const root = tmp();
    writeFile(root, 'app.js', APP_SOURCE);
    writeFile(root, 'node_modules/dep/index.js', 'module.exports = 1;\n');
    const packId = writeTestPack({
      files: [{ path: 'app.js' }],
      checks: [
        {
          name: 'mutate-deps',
          command: [
            'node',
            '-e',
            "const fs=require('fs');fs.writeFileSync('node_modules/dep/index.js','mutated');fs.mkdirSync('node_modules/.cache',{recursive:true});fs.writeFileSync('node_modules/.cache/out.txt','x');fs.writeFileSync('dist-output.txt','x');",
          ],
          timeoutMs: 30000,
        },
      ],
    });

    const result = await verifyPatch(
      { packId, patch: editAppPatch(), applyOnPass: false },
      { projectRoot: root, config: { verify: {} } },
    );

    expect(result.ok).toBe(true);
    expect(result.applied).toBe(false);
    // Nothing the check wrote under the copied node_modules (or the tree) leaked back.
    expect(fs.readFileSync(path.join(root, 'node_modules/dep/index.js'), 'utf8')).toBe(
      'module.exports = 1;\n',
    );
    expect(fs.existsSync(path.join(root, 'node_modules/.cache'))).toBe(false);
    expect(fs.existsSync(path.join(root, 'dist-output.txt'))).toBe(false);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
  });

  // Executable permission bits are a POSIX concept: on Windows chmod only
  // toggles the read-only flag (stat reports 0o666) and `test -x` is emulated
  // by a POSIX shell, so the mode-preservation assertion cannot apply there.
  it.skipIf(process.platform === 'win32')(
    'preserves executable permissions in the copy and when applying to the workspace',
    async () => {
      const root = tmp();
      const script = writeFile(root, 'app.sh', '#!/bin/sh\necho one\n');
      fs.chmodSync(script, 0o755);
      const packId = writeTestPack({
        files: [{ path: 'app.sh' }],
        checks: [
          { name: 'script-executable', command: ['sh', '-c', 'test -x app.sh'], timeoutMs: 30000 },
        ],
      });

      const result = await verifyPatch(
        {
          packId,
          patch: { files: { 'app.sh': '#!/bin/sh\necho two\n' } },
          applyOnPass: true,
        },
        { projectRoot: root, config: { verify: {} } },
      );

      expect(result.ok).toBe(true);
      expect(result.applied).toBe(true);
      expect(result.checks).toEqual([{ name: 'script-executable', ok: true, exitCode: 0 }]);
      expect(fs.statSync(script).mode & 0o777).toBe(0o755);
      expect(fs.readFileSync(script, 'utf8')).toBe('#!/bin/sh\necho two\n');
    },
  );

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
