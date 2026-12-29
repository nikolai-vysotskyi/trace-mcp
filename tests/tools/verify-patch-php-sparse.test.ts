import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { sha256Hex } from '../../src/tools/verification/patch-plan.js';
import { writePack } from '../../src/tools/verification/pack-store.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

const dirs: string[] = [];
afterEach(() => {
  vi.unstubAllEnvs();
  for (const d of dirs.splice(0)) removeTmpDir(d);
});

function tmp(): string {
  const dir = createTmpDir('trace-sparse-');
  dirs.push(dir);
  return dir;
}

function write(root: string, rel: string, content: string): void {
  fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
  fs.writeFileSync(path.join(root, rel), content);
}

function project(extra: Record<string, string> = {}): string {
  const root = tmp();
  write(root, 'composer.lock', '{}');
  write(root, 'src/a.php', '<?php\n$a = 1;\n');
  write(root, 'src/other.php', '<?php\n$b = 2;\n');
  for (const [rel, content] of Object.entries(extra)) write(root, rel, content);
  return root;
}

function pack(
  root: string,
  checks: Array<{ name: string; command: string[] | string }> = [],
  checkSources?: Record<string, string>,
): string {
  const packId = `test-${crypto.randomBytes(6).toString('hex')}`;
  const content = fs.readFileSync(path.join(root, 'src/a.php'), 'utf8');
  writePack(packId, {
    packId,
    task: 't',
    mode: 'edit',
    root,
    base: null,
    files: [{ path: 'src/a.php', status: 'existing', sha256: sha256Hex(content), content }],
    checks,
    maxAttempts: 3,
    attempts: 0,
    failedAttempts: 0,
    patchContract: { files: '', edits: '' },
    tokenBudget: 3000,
    estimatedTokens: 100,
    ...(checkSources ? { checkSources } : {}),
  });
  return packId;
}

/** A `php` on PATH that reports which project files exist in its cwd. */
function fakePhp(script = 'find . -type f | sort | tr "\\n" " " >&2\nexit 1'): void {
  const bin = tmp();
  write(bin, 'php', `#!/bin/sh\n${script}\n`);
  fs.chmodSync(path.join(bin, 'php'), 0o755);
  vi.stubEnv('PATH', `${bin}${path.delimiter}${process.env.PATH}`);
}

const PATCH = { edits: [{ file: 'src/a.php', old: '$a = 1;', new: '$a = 2;' }] };

async function seenFiles(
  root: string,
  config: Record<string, unknown> = {},
  checks: Array<{ name: string; command: string[] | string }> = [],
): Promise<string> {
  const result = await verifyPatch(
    { packId: pack(root, checks), patch: PATCH },
    { projectRoot: root, config },
  );
  return JSON.stringify(result.checks);
}

describe.skipIf(process.platform === 'win32')('verify_patch PHP-lint-only sandbox', () => {
  it('materializes only edited and root-level files', async () => {
    fakePhp();
    const seen = await seenFiles(project());
    expect(seen).toContain('./src/a.php');
    expect(seen).toContain('./composer.lock');
    expect(seen).not.toContain('other.php');
  });

  it('stays sparse when the pack checks are PHP lint only', async () => {
    fakePhp();
    const seen = await seenFiles(project(), {}, [
      { name: 'php-lint-src/a.php', command: ['php', '-l', 'src/a.php'] },
    ]);
    expect(seen).not.toContain('other.php');
  });

  it.each([
    ['a custom pack check', {}, {}, [{ name: 'custom', command: 'true' }]],
    ['a configured check', {}, { verify: { checks: [{ name: 'c', command: 'true' }] } }, []],
    [
      'a package script',
      { 'package.json': '{"scripts":{"test":"true"}}', 'node_modules/.keep': '' },
      {},
      [],
    ],
    ['a directory the PHP toolchain may read', { '.config/x': '' }, {}, []],
  ] as const)('keeps full isolation with %s', async (_label, extra, config, checks) => {
    fakePhp();
    const seen = await seenFiles(project(extra), config, [...checks]);
    expect(seen).toContain('./src/other.php');
  });

  it('keeps full isolation when a root entry is a symlink', async () => {
    fakePhp();
    const root = project();
    fs.symlinkSync('composer.lock', path.join(root, 'linked'));
    expect(await seenFiles(root)).toContain('./src/other.php');
  });

  it('compares checkSources against the workspace, not the sparse copy', async () => {
    fakePhp('exit 0');
    const root = project({ 'tests/Feature/FooTest.php': '<?php\n' });
    const checkSources = {
      'tests/Feature/FooTest.php': sha256Hex('<?php\n'),
    };
    const packId = pack(root, [], checkSources);
    const ok = await verifyPatch(
      { packId, patch: PATCH, applyOnPass: true },
      { projectRoot: root, config: {} },
    );
    expect(ok).toMatchObject({ ok: true, applied: true });
    write(root, 'src/a.php', '<?php\n$a = 1;\n');

    // A real change to the protected file is still caught.
    write(root, 'tests/Feature/FooTest.php', '<?php\n// changed\n');
    const changed = await verifyPatch(
      { packId: pack(root, [], checkSources), patch: PATCH },
      { projectRoot: root, config: {} },
    );
    expect(changed).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(changed.error).toContain(
      'check source changed since pack was built: tests/Feature/FooTest.php',
    );
  });

  it('still rejects disallowed paths and stale workspaces', async () => {
    const root = project();
    const deps = { projectRoot: root, config: {} };
    const escaped = await verifyPatch(
      { packId: pack(root), patch: { files: { 'src/other.php': '<?php\n' } } },
      deps,
    );
    expect(escaped.ok).toBe(false);

    fakePhp('exit 0');
    const packId = pack(root);
    write(root, 'src/a.php', '<?php\n$a = 1;\n// drift\n');
    const stale = await verifyPatch({ packId, patch: PATCH, applyOnPass: true }, deps);
    expect(stale).toMatchObject({ ok: false, applied: false, error: 'stale' });
  });
});

const hasPhp = (() => {
  try {
    execFileSync('php', ['-v'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
})();

describe.skipIf(!hasPhp)('verify_patch PHP lint diagnostics parity', () => {
  it.each([
    ['valid', '$a = 2;'],
    ['parse error', '$a = ;'],
    ['fatal compile error', 'function f() {} function f() {}'],
  ])('sparse and full sandboxes report the same result: %s', async (_label, next) => {
    const run = async (extra: Record<string, string>) => {
      const root = project(extra);
      const result = await verifyPatch(
        {
          packId: pack(root),
          patch: { edits: [{ file: 'src/a.php', old: '$a = 1;', new: next }] },
        },
        { projectRoot: root, config: {} },
      );
      const checks = result.checks?.map(({ durationMs: _ms, ...rest }: any) => rest);
      const log = fs.readFileSync(result.logRef!, 'utf8');
      return {
        ok: result.ok,
        checks,
        log: log.replace(result.packId, '').replace(/durationMs: \d+/g, ''),
      };
    };
    // A root `.config` directory is what forces the full copy here.
    expect(await run({})).toEqual(await run({ '.config/x': '' }));
  });
});
