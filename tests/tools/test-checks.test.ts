import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { createTmpFixture, removeTmpDir } from '../test-utils.js';
import { resolveChecks, runCheck } from '../../src/tools/verification/checks.js';
import { writePack } from '../../src/tools/verification/pack-store.js';
import { sha256Hex } from '../../src/tools/verification/patch-plan.js';
import {
  detectTestChecks,
  isProvingCheck,
  isTestLikeCheckName,
  testChecksByName,
  zeroTestsFailure,
  type TestCheckOptions,
} from '../../src/tools/verification/test-checks.js';
import type { TaskPack } from '../../src/tools/verification/types.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';

const dirs: string[] = [];

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

function fixture(files: Record<string, string>): string {
  const dir = createTmpFixture(files);
  dirs.push(dir);
  return dir;
}

const optsFor = (projectRoot: string, php = 'php'): TestCheckOptions => ({
  projectRoot,
  phpInterpreter: () => php,
});

const IS_WIN = process.platform === 'win32';
/** A venv puts Python in Scripts/ and packages in Lib/ on Windows, bin/ and lib/ elsewhere. */
const VENV_PYTHON_REL = IS_WIN ? 'Scripts/python.exe' : 'bin/python';
const VENV_SITE_PACKAGES_REL = IS_WIN ? 'Lib/site-packages' : 'lib/python3.13/site-packages';
const venvPython = (root: string) => path.join(root, '.venv', ...VENV_PYTHON_REL.split('/'));

const PYTHON_FILES = {
  'src/calc.py': 'def add(a, b):\n    return a + b\n',
  'tests/test_calc.py': 'from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n',
  'tests/test_other.py': 'def test_other():\n    pass\n',
  [`.venv/${VENV_PYTHON_REL}`]: '',
  [`.venv/${VENV_SITE_PACKAGES_REL}/pytest/__init__.py`]: '',
};

describe('isProvingCheck', () => {
  it('counts tests and configured checks but not syntax, lint or build steps', () => {
    for (const name of [
      'test:tests/test_calc.py',
      'test:suite',
      'php-artisan-test',
      'pnpm-test',
      'project-check',
      'web-load',
      'web-layout',
    ]) {
      expect(isProvingCheck(name)).toBe(true);
    }
    for (const name of [
      'node-check-app.js',
      'php-lint-app/Foo.php',
      'python-compile-src/calc.py',
      'gofmt-main.go',
      'pnpm-lint',
      'pnpm-typecheck',
      'pnpm-build',
      'pnpm-check',
      'npm-check',
      'yarn-check',
      'bun-check',
    ]) {
      expect(isProvingCheck(name)).toBe(false);
    }
  });
});

describe('detectTestChecks — Python', () => {
  it('picks the tests that name a changed module, plus a small suite', () => {
    const root = fixture(PYTHON_FILES);
    const checks = detectTestChecks(['src/calc.py'], root, optsFor(root));
    expect(checks.map((c) => c.name)).toEqual(['test:tests/test_calc.py', 'test:suite']);
    const related = checks[0]!;
    expect(related.command).toEqual([
      venvPython(root),
      '-m',
      'pytest',
      '-q',
      '--tb=short',
      '--maxfail=3',
      '-p',
      'no:cacheprovider',
      'tests/test_calc.py',
    ]);
    expect(related.timeoutMs).toBe(180_000);
    expect(related.env?.PYTHONDONTWRITEBYTECODE).toBe('1');
    const pathEntries = (related.env?.PYTHONPATH ?? '').split(path.delimiter);
    expect(pathEntries.slice(0, 2)).toEqual([path.join(root, 'src'), root]);
  });

  it('uses the real project virtualenv when checks run in a copy', () => {
    const root = fixture(PYTHON_FILES);
    const copy = fixture({
      'src/calc.py': 'def add(a, b):\n    return a + b\n',
      'tests/test_calc.py': 'from calc import add\n',
    });
    const checks = detectTestChecks(['src/calc.py'], copy, optsFor(root));
    expect(checks[0]?.command[0]).toBe(venvPython(root));
    expect(String(checks[0]?.env?.PYTHONPATH)).toContain(copy);
  });

  it('detects a Windows-layout virtualenv when running on win32', () => {
    const root = fixture({
      'src/calc.py': 'def add(a, b):\n    return a + b\n',
      'tests/test_calc.py': 'from calc import add\n\ndef test_add():\n    assert add(1, 2) == 3\n',
      '.venv/Scripts/python.exe': '',
      '.venv/Lib/site-packages/pytest/__init__.py': '',
    });
    const original = process.platform;
    Object.defineProperty(process, 'platform', { value: 'win32', configurable: true });
    try {
      const checks = detectTestChecks(['src/calc.py'], root, optsFor(root));
      expect(checks.map((c) => c.name)).toEqual(['test:tests/test_calc.py', 'test:suite']);
      expect(checks[0]?.command[0]).toBe(path.join(root, '.venv', 'Scripts', 'python.exe'));
    } finally {
      Object.defineProperty(process, 'platform', { value: original, configurable: true });
    }
  });

  it('requires pytest: a python without pytest is not a python test check', () => {
    const root = fixture({
      'src/calc.py': 'def add(a, b):\n    return a + b\n',
      'tests/test_calc.py': 'from calc import add\n',
    });
    // No system python on PATH either: the probe must come back empty.
    const oldPath = process.env.PATH;
    process.env.PATH = fixture({});
    try {
      expect(detectTestChecks(['src/calc.py'], root, optsFor(root))).toEqual([]);
    } finally {
      process.env.PATH = oldPath;
    }
  });

  it('runs the changed test file first', () => {
    const root = fixture(PYTHON_FILES);
    const checks = detectTestChecks(['tests/test_other.py'], root, optsFor(root));
    expect(checks.map((c) => c.name)).toEqual(['test:tests/test_other.py', 'test:suite']);
  });

  it('skips the whole suite when more than 200 test files would run', () => {
    const files: Record<string, string> = {
      'src/calc.py': 'def add(a, b):\n    return a + b\n',
      [`.venv/${VENV_PYTHON_REL}`]: '',
      [`.venv/${VENV_SITE_PACKAGES_REL}/pytest/__init__.py`]: '',
    };
    for (let i = 0; i < 201; i++) files[`tests/test_case_${i}.py`] = 'def test_case():\n    pass\n';
    const root = fixture(files);
    const checks = detectTestChecks(['src/calc.py'], root, optsFor(root));
    expect(checks.map((c) => c.name)).toEqual([]);
  });
});

describe('detectTestChecks — Go', () => {
  it('tests the package of each changed Go file only when it has tests', () => {
    const root = fixture({
      'go.mod': 'module example.com/m\n\ngo 1.22\n',
      'main.go': 'package main\nfunc main() {}\n',
      'main_test.go': 'package main\nimport "testing"\nfunc TestMain(t *testing.T) {}\n',
      'pkg/has/impl.go': 'package has\nfunc Do() {}\n',
      'pkg/has/impl_test.go': 'package has\nimport "testing"\nfunc TestDo(t *testing.T) {}\n',
      'pkg/plain/impl.go': 'package plain\nfunc Do() {}\n',
    });
    expect(
      detectTestChecks(['main.go', 'pkg/has/impl.go', 'pkg/plain/impl.go'], root, optsFor(root)),
    ).toEqual([
      { name: 'test:.', command: ['go', 'test', '.'], timeoutMs: 180_000 },
      { name: 'test:./pkg/has', command: ['go', 'test', './pkg/has'], timeoutMs: 180_000 },
    ]);
  });
});

describe('detectTestChecks — PHP', () => {
  const phpFiles = {
    'vendor/autoload.php': '<?php\n',
    artisan: '<?php\n',
    'tests/Unit/FooTest.php': '<?php\n// tests Foo\n',
    'tests/Unit/OtherTest.php': '<?php\n// tests Other\n',
    'app/Foo.php': '<?php\nclass Foo {}\n',
  };

  it('runs the related PHP test file through artisan', () => {
    const root = fixture(phpFiles);
    const checks = detectTestChecks(['app/Foo.php'], root, optsFor(root, 'php'));
    expect(checks).toEqual([
      {
        name: 'test:tests/Unit/FooTest.php',
        command: ['php', 'artisan', 'test', 'tests/Unit/FooTest.php'],
        timeoutMs: 180_000,
      },
    ]);
  });

  it('skips PHP tests without an installed runner, and prefers phpunit when no artisan', () => {
    const noVendor = fixture({
      'app/Foo.php': '<?php\nclass Foo {}\n',
      'tests/Unit/FooTest.php': '<?php\n// Foo\n',
    });
    expect(detectTestChecks(['app/Foo.php'], noVendor, optsFor(noVendor))).toEqual([]);

    const phpunit = fixture({
      'vendor/autoload.php': '<?php\n',
      'vendor/bin/phpunit': '#!/usr/bin/env php\n',
      'tests/Unit/FooTest.php': '<?php\n// Foo\n',
      'app/Foo.php': '<?php\nclass Foo {}\n',
    });
    const checks = detectTestChecks(['app/Foo.php'], phpunit, optsFor(phpunit, 'php'));
    expect(checks.map((c) => [c.name, c.command])).toEqual([
      ['test:tests/Unit/FooTest.php', ['php', 'vendor/bin/phpunit', 'tests/Unit/FooTest.php']],
    ]);
  });
});

describe('testChecksByName', () => {
  it('rebuilds only the test checks named, skipping missing test files', () => {
    const root = fixture(PYTHON_FILES);
    const names = [
      'test:tests/test_calc.py',
      'test:suite',
      'test:tests/test_missing.py',
      'node-check-app.js',
    ];
    const checks = testChecksByName(names, root, optsFor(root));
    expect(checks.map((c) => c.name)).toEqual(['test:tests/test_calc.py', 'test:suite']);
  });

  it('rebuilds a Go package check by name', () => {
    const root = fixture({
      'go.mod': 'module example.com/m\n\ngo 1.22\n',
      'pkg/has/impl.go': 'package has\nfunc Do() {}\n',
      'pkg/has/impl_test.go': 'package has\nfunc TestDo(t *testing.T) {}\n',
    });
    const checks = testChecksByName(['test:./pkg/has'], root, optsFor(root));
    expect(checks.map((c) => c.command)).toEqual([['go', 'test', './pkg/has']]);
  });
});

describe('resolveChecks — detected project tests', () => {
  it('adds test checks alongside syntax checks and honours run_detected: false', () => {
    const root = fixture(PYTHON_FILES);
    const pack = { checks: [] } as unknown as TaskPack;
    const names = resolveChecks(pack, {}, ['src/calc.py'], root, { projectRoot: root }).map(
      (c) => c.name,
    );
    expect(names).toContain('python-compile-src/calc.py');
    expect(names).toContain('test:tests/test_calc.py');
    expect(names).toContain('test:suite');

    const disabled = resolveChecks(pack, { run_detected: false }, ['src/calc.py'], root, {
      projectRoot: root,
    });
    expect(disabled).toEqual([]);
  });

  it('replaces the whole-suite PHP check with the related test file', () => {
    const root = fixture({
      'vendor/autoload.php': '<?php\n',
      artisan: '<?php\n',
      'tests/Unit/FooTest.php': '<?php\n// tests Foo\n',
      'app/Foo.php': '<?php\nclass Foo {}\n',
    });
    const pack = {
      checks: [{ name: 'php-artisan-test', command: ['php', 'artisan', 'test'] }],
    } as unknown as TaskPack;
    const names = resolveChecks(pack, {}, ['app/Foo.php'], root, { projectRoot: root }).map(
      (c) => c.name,
    );
    expect(names).toContain('test:tests/Unit/FooTest.php');
    expect(names).not.toContain('php-artisan-test');

    // With no related test file, the detected suite still runs.
    const unrelated = resolveChecks(
      { checks: [] } as unknown as TaskPack,
      {},
      ['app/Unrelated.php'],
      root,
      { projectRoot: root },
    ).map((c) => c.name);
    expect(unrelated).toContain('php-artisan-test');
  });
});

describe('zero tests gate', () => {
  it('recognizes test-like check names and ignores unrelated ones', () => {
    for (const name of [
      'test:suite',
      'test:tests/test_calc.py',
      'php-artisan-test',
      'pnpm-test',
      'cargo test',
      'cargo-test',
      'pytest',
      'phpunit',
      'node --test',
      'unit-tests',
    ]) {
      expect(isTestLikeCheckName(name)).toBe(true);
    }
    for (const name of ['node-check-app.js', 'pnpm-lint', 'project-check', 'latest-check']) {
      expect(isTestLikeCheckName(name)).toBe(false);
    }
  });

  it('detects zero-test output from known runners on exit 0', () => {
    expect(
      zeroTestsFailure('test:cargo', 'running 0 tests\n\ntest result: ok. 0 passed; 0 failed'),
    ).toBe('ran 0 tests');
    expect(zeroTestsFailure('cargo-test', 'test result: ok. 0 passed; 0 failed; 0 ignored')).toBe(
      'ran 0 tests',
    );
    expect(
      zeroTestsFailure(
        'cargo-test',
        'running 0 tests\n\ntest result: ok. 0 passed; 0 failed\n\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed',
      ),
    ).toBe('ran 0 tests');
    expect(zeroTestsFailure('test:phpunit', 'PHPUnit 11\nNo tests executed!\n')).toBe(
      'ran 0 tests',
    );
    expect(zeroTestsFailure('test:pest', 'No tests found.\n')).toBe('ran 0 tests');
    expect(zeroTestsFailure('test:node', '# tests 0\n# pass 0\n# fail 0\n')).toBe('ran 0 tests');
  });

  it('does not flag a healthy cargo run whose Doc-tests section ran zero tests', () => {
    const healthyCargo = [
      '     Running unittests src/lib.rs (target/debug/deps/demo-abc)',
      '',
      'running 2 tests',
      'test tests::a ... ok',
      'test tests::b ... ok',
      '',
      'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s',
      '',
      '   Doc-tests demo',
      '',
      'running 0 tests',
      '',
      'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s',
    ].join('\n');
    expect(zeroTestsFailure('cargo-test', healthyCargo)).toBeNull();
    expect(zeroTestsFailure('test:rust', healthyCargo)).toBeNull();
  });

  it('ignores ordinary messages that merely mention zero tests', () => {
    expect(zeroTestsFailure('test:suite', 'running 3 tests\nall 0 tests failed\n')).toBeNull();
    expect(zeroTestsFailure('test:suite', '0 tests skipped, 12 passed')).toBeNull();
    expect(zeroTestsFailure('project-check', 'running 0 tests\n')).toBeNull();
    expect(zeroTestsFailure('test:suite', '')).toBeNull();
  });

  it('turns a test-like check that ran zero tests into ok:false', async () => {
    const root = fixture({});
    const result = await runCheck(
      {
        name: 'test:suite',
        command: ['node', '-e', "console.log('# tests 0')"],
        timeoutMs: 10_000,
      },
      root,
    );
    expect(result.ok).toBe(false);
    expect(result.zeroTests).toBe(true);
    expect(result.exitCode).toBe(0);
    expect(result.failure).toBe('ran 0 tests');

    const nonTest = await runCheck(
      {
        name: 'lint',
        command: ['node', '-e', "console.log('# tests 0')"],
        timeoutMs: 10_000,
      },
      root,
    );
    expect(nonTest.ok).toBe(true);
  });
});

describe('runCheck — per-check environment', () => {
  it('merges the check env over the process environment', async () => {
    const root = fixture({});
    const script = "process.exit(process.env.TRACE_TEST_CHECK_ENV==='yes'?0:1)";
    const withEnv = await runCheck(
      {
        name: 'env-check',
        command: ['node', '-e', script],
        timeoutMs: 10_000,
        env: { TRACE_TEST_CHECK_ENV: 'yes' },
      },
      root,
    );
    expect(withEnv.ok).toBe(true);
    const without = await runCheck(
      { name: 'env-check', command: ['node', '-e', script], timeoutMs: 10_000 },
      root,
    );
    expect(without.ok).toBe(false);
  });
});

describe('verify_patch — requireProvingCheck', () => {
  function packFor(root: string, source: string): string {
    const packId = `test-${crypto.randomBytes(6).toString('hex')}`;
    writePack(packId, {
      packId,
      task: 'fix the answer in app.js',
      mode: 'edit',
      root,
      files: [
        {
          path: 'app.js',
          status: 'existing',
          sha256: sha256Hex(source),
          content: source,
        },
      ],
      checks: [],
      maxAttempts: 3,
    });
    return packId;
  }

  it('reports syntax-only verification as unverified and does not apply the patch', async () => {
    const source = 'const answer = 41;\n';
    const root = fixture({ 'app.js': source });
    const patch = {
      edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
    };
    const result = await verifyPatch(
      { packId: packFor(root, source), patch, applyOnPass: true },
      { projectRoot: root, requireProvingCheck: true },
    );
    expect(result).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(result.error).toContain('unverified');
    expect(result.checks?.map((c) => c.name)).toEqual(['node-check-app.js']);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(source);
  });

  it('passes when a configured check is present, and keeps the old contract without the flag', async () => {
    const source = 'const answer = 41;\n';
    const root = fixture({ 'app.js': source });
    const patch = {
      edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
    };
    const config = {
      verify: { checks: [{ name: 'project-check', command: 'node app.js' }] },
    };
    const passed = await verifyPatch(
      { packId: packFor(root, source), patch, applyOnPass: false },
      { projectRoot: root, config, requireProvingCheck: true },
    );
    expect(passed).toMatchObject({ ok: true, next: 'apply' });

    // The agent-facing default still accepts syntax checks only.
    const syntaxOnly = await verifyPatch(
      { packId: packFor(root, source), patch, applyOnPass: false },
      { projectRoot: root },
    );
    expect(syntaxOnly).toMatchObject({ ok: true, next: 'apply' });
  });
});
