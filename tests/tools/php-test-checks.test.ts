import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { createTmpDir, removeTmpDir } from '../test-utils.js';
import {
  detectPhpTestChecks,
  resolveChecks,
  resolvePhpInterpreter,
} from '../../src/tools/verification/checks.js';
import type { TaskPack } from '../../src/tools/verification/types.js';

const dirs: string[] = [];

function tmp(prefix = 'trace-php-checks-'): string {
  const dir = createTmpDir(prefix);
  dirs.push(dir);
  return dir;
}

function writeFile(root: string, rel: string, content = ''): void {
  const abs = path.join(root, rel);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content, 'utf8');
}

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

describe('detectPhpTestChecks', () => {
  it('returns nothing without vendor, tests or a real runner', () => {
    const root = tmp();
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([]);

    writeFile(root, 'vendor/autoload.php', '<?php\n');
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([]);

    writeFile(root, 'tests/Unit/FooTest.php', '<?php\n');
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([]);

    writeFile(root, 'vendor/bin/editors', '');
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([]);
  });

  it('prefers artisan, then Pest, then PHPUnit', () => {
    const root = tmp();
    writeFile(root, 'tests/Unit/FooTest.php', '<?php\n');
    writeFile(root, 'vendor/bin/phpunit', '');
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([
      { name: 'php-phpunit', command: ['php', 'vendor/bin/phpunit'], timeoutMs: 5000 },
    ]);

    writeFile(root, 'vendor/bin/pest', '');
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([
      { name: 'php-pest', command: ['php', 'vendor/bin/pest'], timeoutMs: 5000 },
    ]);

    writeFile(root, 'artisan', '');
    expect(detectPhpTestChecks(root, 5000, 'php')).toEqual([
      { name: 'php-artisan-test', command: ['php', 'artisan', 'test'], timeoutMs: 5000 },
    ]);
  });

  it('chooses a repo-local interpreter without executing it until verification', () => {
    if (process.platform === 'win32') return;
    const liveRoot = tmp('trace-php-live-probe-');
    writeFile(liveRoot, 'tests/Unit/FooTest.php', '<?php\n');
    writeFile(liveRoot, 'vendor/bin/phpunit', '');
    writeFile(liveRoot, 'bin/php', '#!/bin/sh\n: > "$(dirname "$0")/probed"\necho 99.0.0\n');
    fs.chmodSync(path.join(liveRoot, 'bin', 'php'), 0o755);

    const generated = detectPhpTestChecks(liveRoot, 5000, undefined, { probe: false });
    expect(generated).toEqual([
      { name: 'php-phpunit', command: ['php', 'vendor/bin/phpunit'], timeoutMs: 5000 },
    ]);
    expect(fs.existsSync(path.join(liveRoot, 'bin', 'probed'))).toBe(false);

    const copyRoot = tmp('trace-php-copy-probe-');
    writeFile(copyRoot, 'app/Foo.php', '<?php\n');
    writeFile(copyRoot, 'composer.json', JSON.stringify({ require: { php: '^8.0' } }));
    writeFile(copyRoot, 'tests/Unit/FooTest.php', '<?php\n');
    writeFile(copyRoot, 'vendor/bin/phpunit', '');
    writeFile(copyRoot, 'bin/php', '#!/bin/sh\n: > "$(dirname "$0")/probed"\necho 99.0.0\n');
    fs.chmodSync(path.join(copyRoot, 'bin', 'php'), 0o755);
    const pack: TaskPack = {
      packId: 'test-php-pack',
      mode: 'edit',
      files: [{ path: 'app/Foo.php', status: 'existing' }],
      checks: [{ name: 'php-phpunit', command: ['php', 'vendor/bin/phpunit'], timeoutMs: 5000 }],
      maxAttempts: 3,
    };
    const resolved = resolveChecks(pack, { checks: [] }, ['app/Foo.php'], copyRoot);
    const phpunit = resolved.find((c) => c.name === 'php-phpunit');
    expect(phpunit?.command).toEqual([path.resolve(copyRoot, 'bin', 'php'), 'vendor/bin/phpunit']);
    expect(fs.existsSync(path.join(copyRoot, 'bin', 'probed'))).toBe(true);
  });

  it('stores repo-local interpreters relative and resolves them inside the isolated copy', () => {
    const liveRoot = tmp('trace-php-live-');
    writeFile(liveRoot, 'tests/Unit/FooTest.php', '<?php\n');
    writeFile(liveRoot, 'vendor/bin/phpunit', '');
    writeFile(liveRoot, 'bin/php', '#!/bin/sh\n');
    const localPhp = path.join(liveRoot, 'bin', 'php');

    expect(detectPhpTestChecks(liveRoot, 5000, localPhp)).toEqual([
      { name: 'php-phpunit', command: ['bin/php', 'vendor/bin/phpunit'], timeoutMs: 5000 },
    ]);
    // Host interpreters outside the workspace stay absolute.
    expect(detectPhpTestChecks(liveRoot, 5000, '/opt/host/bin/php')).toEqual([
      {
        name: 'php-phpunit',
        command: ['/opt/host/bin/php', 'vendor/bin/phpunit'],
        timeoutMs: 5000,
      },
    ]);

    const copyRoot = tmp('trace-php-copy-');
    writeFile(copyRoot, 'app/Foo.php', '<?php\n');
    writeFile(copyRoot, 'composer.json', JSON.stringify({ require: { php: '^8.0' } }));
    writeFile(copyRoot, 'bin/php', '#!/bin/sh\necho 99.0.0\n');
    fs.chmodSync(path.join(copyRoot, 'bin', 'php'), 0o755);
    writeFile(copyRoot, 'tests/Unit/FooTest.php', '<?php\n');
    writeFile(copyRoot, 'vendor/bin/phpunit', '');
    const pack: TaskPack = {
      packId: 'test-php-pack',
      mode: 'edit',
      files: [{ path: 'app/Foo.php', status: 'existing' }],
      checks: [
        {
          name: 'php-phpunit',
          command: ['bin/php', 'vendor/bin/phpunit'],
          timeoutMs: 5000,
        },
      ],
      maxAttempts: 3,
    };
    const resolved = resolveChecks(pack, { checks: [] }, ['app/Foo.php'], copyRoot);
    const phpunit = resolved.find((c) => c.name === 'php-phpunit');
    // Windows cannot spawn a `#!/bin/sh` wrapper via CreateProcess, so the
    // probe rejects the repo-local shim and resolution falls back to the PATH
    // interpreter, exactly like a stale wrapper.
    const expectedPhp = process.platform === 'win32' ? 'php' : path.resolve(copyRoot, 'bin', 'php');
    expect(phpunit?.command).toEqual([expectedPhp, 'vendor/bin/phpunit']);
  });

  it('falls back to host php when a repo-local wrapper is stale or exits non-zero', () => {
    if (process.platform === 'win32') return;
    for (const script of ['#!/bin/sh\necho 7.4.0\n', '#!/bin/sh\nexit 1\n']) {
      const copyRoot = tmp('trace-php-copy-fallback-');
      writeFile(copyRoot, 'app/Foo.php', '<?php\n');
      writeFile(copyRoot, 'composer.json', JSON.stringify({ require: { php: '^8.2' } }));
      writeFile(copyRoot, 'tests/Unit/FooTest.php', '<?php\n');
      writeFile(copyRoot, 'vendor/bin/phpunit', '');
      writeFile(copyRoot, 'bin/php', script);
      fs.chmodSync(path.join(copyRoot, 'bin', 'php'), 0o755);
      const pack: TaskPack = {
        packId: 'test-php-pack-fallback',
        mode: 'edit',
        files: [{ path: 'app/Foo.php', status: 'existing' }],
        checks: [
          {
            name: 'php-phpunit',
            command: ['bin/php', 'vendor/bin/phpunit'],
            timeoutMs: 5000,
          },
        ],
        maxAttempts: 3,
      };
      const resolved = resolveChecks(pack, { checks: [] }, ['app/Foo.php'], copyRoot);
      expect(resolved.find((c) => c.name === 'php-phpunit')?.command).toEqual([
        'php',
        'vendor/bin/phpunit',
      ]);
    }
  });

  it('probes repo-local PHP wrappers inside the target tree, not the server cwd', () => {
    if (process.platform === 'win32') return;
    const marker = `trace-php-probe-${process.pid}-${Date.now()}`;
    const root = tmp('trace-php-probe-cwd-');
    writeFile(root, 'composer.json', JSON.stringify({ require: { php: '^8.0' } }));
    writeFile(root, 'bin/php', `#!/bin/sh\n: > "${marker}"\necho 99.0.0\n`);
    fs.chmodSync(path.join(root, 'bin', 'php'), 0o755);
    const cwdMarker = path.join(process.cwd(), marker);
    try {
      expect(resolvePhpInterpreter(root)).toBe(path.join(root, 'bin', 'php'));
      expect(fs.existsSync(path.join(root, marker))).toBe(true);
      expect(fs.existsSync(cwdMarker)).toBe(false);
    } finally {
      fs.rmSync(path.join(root, marker), { force: true });
      fs.rmSync(cwdMarker, { force: true });
    }
  });

  it('is auto-detected by resolveChecks when a pack carries no checks', () => {
    const root = tmp();
    writeFile(root, 'app/Foo.php', '<?php\n');
    writeFile(root, 'tests/Unit/FooTest.php', '<?php\n');
    writeFile(root, 'vendor/bin/phpunit', '');

    const pack: TaskPack = {
      packId: 'test-php-pack',
      mode: 'edit',
      files: [{ path: 'app/Foo.php', status: 'existing' }],
      checks: [],
      maxAttempts: 3,
    };
    const names = resolveChecks(pack, { checks: [] }, ['app/Foo.php'], root).map((c) => c.name);
    expect(names).toContain('php-phpunit');

    const disabled = resolveChecks(
      pack,
      { run_detected: false, checks: [] },
      ['app/Foo.php'],
      root,
    ).map((c) => c.name);
    expect(disabled).not.toContain('php-phpunit');
  });
});
