/**
 * Picks the project's own tests that can judge a change: the changed test files,
 * the tests that name a changed module, and the suite when it is small. One check
 * per file, so a test that is already broken does not void the others.
 */
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { ResolvedCheck } from './checks.js';
import { COPY_EXCLUDED_DIRS } from './isolated-copy.js';

/** Tests get the longest time a check may have: a killed run judges nothing. */
const TEST_TIMEOUT_MS = 180_000;
const MAX_RELATED_TESTS = 5;
/** shortcut: larger suites run only the related tests; raise it if suites that size stay fast. */
export const MAX_SUITE_TEST_FILES = 200;
const TEST_CHECK_PREFIX = 'test:';

const TEST_FILE_RE: Record<string, RegExp> = {
  '.py': /(?:^|\/)(?:test_[^/]*|[^/]*_test)\.py$/,
  '.php': /Test\.php$/,
  '.go': /_test\.go$/,
};

/** Checks that show a change works, as opposed to that it parses, compiles or is tidy. */
export function isProvingCheck(name: string): boolean {
  return !/^(?:(?:node-check|php-lint|python-compile|gofmt)-|(?:pnpm|yarn|bun|npm)-(?:lint|typecheck|build|check)$)/.test(
    name,
  );
}

const TEST_LIKE_CHECK_NAME =
  /(?:^|[\s:._/-])(?:tests?|pytest|phpunit|pest|jest|vitest|mocha|ava|tap)(?:$|[\s:._/-])/i;

/** A check whose name says it runs tests (auto `test:` checks or a configured test runner). */
export function isTestLikeCheckName(name: string): boolean {
  if (typeof name !== 'string') return false;
  if (name.startsWith(TEST_CHECK_PREFIX)) return true;
  return TEST_LIKE_CHECK_NAME.test(name);
}

const OTHER_ZERO_TEST_MARKERS: RegExp[] = [
  // phpunit / pest exit 0 with these messages when no test is collected
  /No tests executed!/,
  /\bNo tests found\b/,
  // node --test TAP (and spec reporter) summary
  /^\s*(?:#|ℹ)\s*tests\s+0\s*$/m,
];

/**
 * Cargo prints a section summary for every test binary and the Doc-tests
 * section, so a healthy crate can include `running 0 tests` / `0 passed` for
 * doc-tests while its unit tests passed. Zero tests only when every summary in
 * the run has zero passed (or, without summaries, every section ran 0 tests).
 */
function cargoZeroTests(output: string): boolean {
  const passed: number[] = [];
  for (const match of output.matchAll(/test result: ok\. (\d+) passed/g)) {
    passed.push(Number(match[1]));
  }
  if (passed.length > 0) return passed.every((count) => count === 0);
  const running: number[] = [];
  for (const match of output.matchAll(/^\s*running (\d+) tests?\s*$/gm)) {
    running.push(Number(match[1]));
  }
  return running.length > 0 && running.every((count) => count === 0);
}

/**
 * Known test runners exit 0 when they collect zero tests. Treat that as a
 * failed check instead of proof of the patch. Only narrow runner markers on
 * test-like check names count; arbitrary output mentioning "0 tests" does not.
 */
export function zeroTestsFailure(name: string, stdout: string, stderr = ''): string | null {
  if (!isTestLikeCheckName(name)) return null;
  const output = `${stdout}\n${stderr}`.replace(/\u001b\[[0-9;]*m/g, '');
  if (!output.trim()) return null;
  if (cargoZeroTests(output) || OTHER_ZERO_TEST_MARKERS.some((marker) => marker.test(output))) {
    return 'ran 0 tests';
  }
  return null;
}

function listTestFiles(treeDir: string, pattern: RegExp): string[] {
  const out: string[] = [];
  const walk = (rel: string): void => {
    let entries: fs.Dirent[];
    try {
      entries = fs.readdirSync(path.join(treeDir, rel), { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const child = rel ? `${rel}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        if (!entry.name.startsWith('.') && !COPY_EXCLUDED_DIRS.has(entry.name)) walk(child);
      } else if (entry.isFile() && pattern.test(child)) out.push(child);
    }
  };
  walk('');
  return out.sort();
}

export function countPhpTestFiles(treeDir: string): number {
  return listTestFiles(treeDir, TEST_FILE_RE['.php']!).length;
}

function readText(abs: string): string {
  try {
    return fs.readFileSync(abs, 'utf8');
  } catch {
    return '';
  }
}

/** The name other code uses for a file: its stem, or the folder for a package file. */
function moduleName(file: string): string {
  const stem = path.posix.basename(file).replace(/\.[^.]+$/, '');
  return /^__\w+__$/.test(stem) ? path.posix.basename(path.posix.dirname(file)) : stem;
}

/** Changed tests first, then the tests that name a changed module most often. */
function relatedTests(treeDir: string, changed: readonly string[], tests: string[]): string[] {
  const names = changed.filter((f) => !tests.includes(f)).map(moduleName);
  const score = new Map<string, number>();
  for (const test of tests) {
    if (changed.includes(test)) {
      score.set(test, Number.POSITIVE_INFINITY);
      continue;
    }
    const content = names.length > 0 ? readText(path.join(treeDir, test)) : '';
    const own = moduleName(test)
      .replace(/^test_|_test$|Test$/g, '')
      .replace(/^_+/, '');
    let points = 0;
    for (const name of names) {
      if (own === name.replace(/^_+/, '')) points += 1000;
      points +=
        content.match(new RegExp(`(?<![\\w])${name.replace(/\W/g, '\\$&')}(?!\\w)`, 'g'))?.length ??
        0;
    }
    if (points > 0) score.set(test, points);
  }
  return [...score]
    .sort((a, b) => (a[1] === b[1] ? 0 : b[1] > a[1] ? 1 : -1))
    .slice(0, MAX_RELATED_TESTS)
    .map(([test]) => test);
}

const systemPytest = new Map<string, boolean>();

/** A Python that has pytest: the project's environment, else the one on PATH. */
function pytestInterpreter(projectRoot: string): string | null {
  const bin = process.platform === 'win32' ? 'Scripts/python.exe' : 'bin/python';
  for (const env of ['.venv', 'venv']) {
    const python = path.join(projectRoot, env, bin);
    if (!fs.existsSync(python)) continue;
    const libs = [path.join(projectRoot, env, 'Lib')];
    try {
      const lib = path.join(projectRoot, env, 'lib');
      libs.push(...fs.readdirSync(lib).map((dir) => path.join(lib, dir)));
    } catch {
      /* Windows layout */
    }
    if (libs.some((lib) => fs.existsSync(path.join(lib, 'site-packages', 'pytest')))) return python;
  }
  const python = process.platform === 'win32' ? 'python' : 'python3';
  const key = `${python}\0${process.env.PATH ?? ''}`;
  if (!systemPytest.has(key)) {
    // Not from the project folder: `-c` would import a pytest.py lying there.
    const probe = spawnSync(python, ['-c', 'import pytest'], {
      cwd: os.tmpdir(),
      stdio: 'ignore',
      timeout: 10_000,
      windowsHide: true,
    });
    systemPytest.set(key, probe.status === 0);
  }
  return systemPytest.get(key) ? python : null;
}

export interface TestCheckOptions {
  /** The real project: its virtual environment is not usable from a copy. */
  projectRoot?: string;
  phpInterpreter: () => string;
}

function phpRunner(treeDir: string): string[] | null {
  if (!fs.existsSync(path.join(treeDir, 'vendor', 'autoload.php'))) return null;
  if (fs.existsSync(path.join(treeDir, 'artisan'))) return ['artisan', 'test'];
  for (const bin of ['pest', 'phpunit']) {
    if (fs.existsSync(path.join(treeDir, 'vendor', 'bin', bin))) return [`vendor/bin/${bin}`];
  }
  return null;
}

/** Can the related PHP tests run in this tree at all? */
export function hasPhpTestRunner(treeDir: string): boolean {
  return phpRunner(treeDir) !== null;
}

/**
 * Builds the check for one target: a test file, `<ext>` + `/` for the whole suite, or a
 * Go package folder. Null when the toolchain is missing.
 */
function testCheck(
  ext: string,
  target: string,
  treeDir: string,
  opts: TestCheckOptions,
): ResolvedCheck | null {
  const check = (command: string[], env?: Record<string, string>): ResolvedCheck => ({
    name: `${TEST_CHECK_PREFIX}${target || 'suite'}`,
    command,
    timeoutMs: TEST_TIMEOUT_MS,
    ...(env ? { env } : {}),
  });
  if (ext === '.go') return check(['go', 'test', target]);
  if (ext === '.php') {
    const runner = phpRunner(treeDir);
    return runner && check([opts.phpInterpreter(), ...runner, target]);
  }
  const python = pytestInterpreter(opts.projectRoot ?? treeDir);
  if (!python) return null;
  const args = ['-m', 'pytest', '-q', '--tb=short', '--maxfail=3', '-p', 'no:cacheprovider'];
  // First on the path, so an editable install cannot test the original instead of the copy.
  const paths = [path.join(treeDir, 'src'), treeDir, process.env.PYTHONPATH ?? ''];
  return check([python, ...args, ...(target ? [target] : [])], {
    PYTHONPATH: paths.filter(Boolean).join(path.delimiter),
    PYTHONDONTWRITEBYTECODE: '1',
  });
}

export function detectTestChecks(
  changedFiles: readonly string[],
  treeDir: string,
  opts: TestCheckOptions,
): ResolvedCheck[] {
  const out: Array<ResolvedCheck | null> = [];
  const byExt = (ext: string): string[] => changedFiles.filter((f) => f.endsWith(ext));

  const goDirs = new Set(byExt('.go').map((f) => path.posix.dirname(f)));
  if (goDirs.size > 0 && fs.existsSync(path.join(treeDir, 'go.mod'))) {
    for (const dir of [...goDirs].sort()) {
      let names: string[] = [];
      try {
        names = fs.readdirSync(path.join(treeDir, dir));
      } catch {
        /* the patch deleted or invented it */
      }
      // `go test` passes on a package without tests.
      if (!names.some((name) => TEST_FILE_RE['.go']!.test(name))) continue;
      out.push(testCheck('.go', dir === '.' ? '.' : `./${dir}`, treeDir, opts));
    }
  }

  for (const ext of ['.py', '.php']) {
    const changed = byExt(ext);
    if (changed.length === 0) continue;
    if (ext === '.php' && !hasPhpTestRunner(treeDir)) continue;
    const tests = listTestFiles(treeDir, TEST_FILE_RE[ext]!);
    if (tests.length === 0) continue;
    for (const test of relatedTests(treeDir, changed, tests)) {
      out.push(testCheck(ext, test, treeDir, opts));
    }
    // PHP suites are detected with the pack.
    if (ext === '.py' && tests.length <= MAX_SUITE_TEST_FILES) {
      out.push(testCheck(ext, '', treeDir, opts));
    }
  }
  return out.filter((c): c is ResolvedCheck => c !== null);
}

/** The same checks in a tree without the patch; tests the patch adds do not exist there. */
export function testChecksByName(
  names: Iterable<string>,
  treeDir: string,
  opts: TestCheckOptions,
): ResolvedCheck[] {
  const out: Array<ResolvedCheck | null> = [];
  for (const name of names) {
    if (!name.startsWith(TEST_CHECK_PREFIX)) continue;
    const target = name.slice(TEST_CHECK_PREFIX.length);
    if (target === 'suite') out.push(testCheck('.py', '', treeDir, opts));
    else if (fs.existsSync(path.join(treeDir, target))) {
      const ext = path.posix.extname(target);
      out.push(testCheck(ext === '.py' || ext === '.php' ? ext : '.go', target, treeDir, opts));
    }
  }
  return out.filter((c): c is ResolvedCheck => c !== null);
}
