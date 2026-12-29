/**
 * Check resolution and execution for `verify_patch`.
 *
 * Checks run inside the isolated copy only. Each is capped at 180s (default
 * from config `verify.timeout_ms`, 60s) and captured output is capped at 8 KiB
 * per stream for the log; the compact result only carries the first <=240
 * chars of failing output. Never installs dependencies and never touches the
 * network on its own.
 */
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { isSensitiveEnvName, redactSecrets } from '../../utils/secret-scanner.js';
import { normalizeRelPath } from './patch-plan.js';
import { detectTestChecks, zeroTestsFailure } from './test-checks.js';
import type { CheckResult, PackCheck, TaskPack, VerifyConfig } from './types.js';
import { detectWebQualityChecks } from './web-checks.js';
import { NOT_JUDGED_PREFIX } from './web-load-check.js';

export const DEFAULT_CHECK_TIMEOUT_MS = 60_000;
export const MAX_CHECK_TIMEOUT_MS = 180_000;
export const MIN_CHECK_TIMEOUT_MS = 1_000;
export const MAX_CAPTURE_BYTES = 8 * 1024;
export const MAX_FAILURE_CHARS = 240;

export interface ResolvedCheck {
  name: string;
  command: string | string[];
  timeoutMs: number;
  /**
   * Extra environment for this check, merged over the filtered process
   * environment. Explicit config values win even for secret-looking names.
   */
  env?: Record<string, string>;
}

/**
 * Environment for a spawned check: the process environment minus variables
 * whose names look like credentials (TOKEN|SECRET|PASSWORD|API_KEY|CREDENTIAL),
 * with explicit per-check extraEnv merged on top. PATH, platform and locale
 * variables remain available.
 */
export function buildCheckEnv(
  extraEnv?: Record<string, string>,
  baseEnv: NodeJS.ProcessEnv = process.env,
): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [name, value] of Object.entries(baseEnv)) {
    if (value === undefined) continue;
    if (isSensitiveEnvName(name)) continue;
    env[name] = value;
  }
  if (extraEnv) {
    for (const [name, value] of Object.entries(extraEnv)) {
      if (value === undefined) continue;
      env[name] = value;
    }
  }
  return env;
}

export interface ResolveChecksOptions {
  /** The real project root, for locating a virtualenv a throwaway copy cannot use. */
  projectRoot?: string;
}

export interface ExecutedCheck extends CheckResult {
  stdout: string;
  stderr: string;
  timedOut: boolean;
  spawnError?: string;
  durationMs: number;
  commandLabel: string;
}

type PartialVerifyConfig = Partial<VerifyConfig> | undefined | null;

export function clampTimeoutMs(value: unknown): number {
  const n = typeof value === 'number' && Number.isFinite(value) ? value : DEFAULT_CHECK_TIMEOUT_MS;
  if (n < MIN_CHECK_TIMEOUT_MS) return MIN_CHECK_TIMEOUT_MS;
  if (n > MAX_CHECK_TIMEOUT_MS) return MAX_CHECK_TIMEOUT_MS;
  return Math.round(n);
}

const SYNTAX_CHECKS: Array<{
  extensions: string[];
  namePrefix: string;
  argv: (file: string) => string[];
}> = [
  {
    extensions: ['.js', '.cjs', '.mjs'],
    namePrefix: 'node-check',
    argv: (file) => ['node', '--check', file],
  },
  { extensions: ['.php'], namePrefix: 'php-lint', argv: (file) => ['php', '-l', file] },
  {
    extensions: ['.py'],
    namePrefix: 'python-compile',
    argv: (file) => ['python3', '-m', 'py_compile', file],
  },
  // Exits 2 on a syntax error; `-l` keeps it from printing the whole file.
  { extensions: ['.go'], namePrefix: 'gofmt', argv: (file) => ['gofmt', '-e', '-l', file] },
];

type PhpVersion = [number, number, number];

function parsePhpVersion(text: string): PhpVersion | null {
  const match = /(\d+)\.(\d+)(?:\.(\d+))?/.exec(text);
  if (!match) return null;
  return [Number(match[1]), Number(match[2]), Number(match[3] ?? 0)];
}

function comparePhpVersions(a: PhpVersion, b: PhpVersion): number {
  for (let i = 0; i < 3; i++) {
    if (a[i] !== b[i]) return a[i]! - b[i]!;
  }
  return 0;
}

function parseComposerPhpVersions(constraint: string): PhpVersion[] {
  const versions: PhpVersion[] = [];
  const pattern = /(\d+)(?:\.(\d+))?(?:\.(\d+))?/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(constraint)) !== null) {
    versions.push([Number(match[1]), Number(match[2] ?? 0), Number(match[3] ?? 0)]);
  }
  return versions;
}

function composerPhpMinimum(treeDir: string | undefined): PhpVersion | null {
  if (!treeDir) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(fs.readFileSync(path.join(treeDir, 'composer.json'), 'utf8'));
  } catch {
    return null;
  }
  const require = (parsed as { require?: Record<string, unknown> } | null)?.require;
  const raw = require && typeof require === 'object' ? require.php : undefined;
  if (typeof raw !== 'string') return null;
  const versions = parseComposerPhpVersions(raw);
  if (versions.length === 0) return null;
  versions.sort(comparePhpVersions);
  return versions[0]!;
}

interface PhpProbe {
  exists: boolean;
  version: PhpVersion | null;
}

function probePhp(bin: string, cwd?: string): PhpProbe {
  const cwdOpt = cwd ? { cwd } : {};
  try {
    const result = spawnSync(bin, ['-r', 'echo PHP_VERSION;'], {
      encoding: 'utf8',
      timeout: 3000,
      stdio: ['ignore', 'pipe', 'pipe'],
      ...cwdOpt,
    });
    if (result.error) {
      const code = (result.error as NodeJS.ErrnoException).code;
      return { exists: code !== 'ENOENT' && code !== 'EACCES', version: null };
    }
    const version = parsePhpVersion(String(result.stdout ?? ''));
    if (result.status === 0 && version) return { exists: true, version };
    const fallback = spawnSync(bin, ['-v'], {
      encoding: 'utf8',
      timeout: 3000,
      stdio: ['ignore', 'pipe', 'pipe'],
      ...cwdOpt,
    });
    if (fallback.error) return { exists: true, version };
    return { exists: true, version: version ?? parsePhpVersion(String(fallback.stdout ?? '')) };
  } catch {
    return { exists: false, version: null };
  }
}

function isExecutableFile(absPath: string): boolean {
  try {
    if (!fs.statSync(absPath).isFile()) return false;
    fs.accessSync(absPath, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

function isPhpProject(treeDir: string | undefined): boolean {
  if (!treeDir) return false;
  return (
    fs.existsSync(path.join(treeDir, 'artisan')) ||
    fs.existsSync(path.join(treeDir, 'composer.json'))
  );
}

/**
 * Choose the PHP interpreter for auto-detected `php -l` checks.
 *
 * For a PHP project (artisan/composer.json), a newer/suitable project runtime
 * (Herd's bundled PHP, or a repo-local `bin/php` Hermit shim) is preferred over
 * an older PATH `php`; otherwise PATH `php` is used. A PATH binary whose
 * version cannot be probed is respected as-is (deterministic fake-php tests).
 */
export function resolvePhpInterpreter(treeDir?: string): string {
  if (!isPhpProject(treeDir)) return 'php';
  const pathProbe = probePhp('php', treeDir);
  if (pathProbe.exists && pathProbe.version === null) return 'php';

  const requirement = composerPhpMinimum(treeDir);
  const satisfies = (version: PhpVersion): boolean =>
    requirement === null || comparePhpVersions(version, requirement) >= 0;

  const home = process.env.HOME || os.homedir();
  const candidates: string[] = [];
  if (home) {
    candidates.push(path.join(home, 'Library', 'Application Support', 'Herd', 'bin', 'php'));
  }
  if (treeDir) {
    candidates.push(path.join(treeDir, 'bin', 'php'));
    candidates.push(path.join(treeDir, '.hermit', 'bin', 'php'));
  }

  for (const candidate of candidates) {
    if (!isExecutableFile(candidate)) continue;
    // Probe repo-local wrappers inside the target tree, never the server cwd.
    const probe = probePhp(candidate, treeDir);
    if (!probe.exists || !probe.version) continue;
    if (!satisfies(probe.version)) continue;
    if (!pathProbe.exists) return candidate;
    if (!pathProbe.version) return 'php';
    if (!satisfies(pathProbe.version)) return candidate;
    if (comparePhpVersions(probe.version, pathProbe.version) > 0) return candidate;
  }
  return 'php';
}

/** Conservative syntax checks for changed files (only when requested). */
export function detectSyntaxChecks(
  changedFiles: string[],
  treeDir?: string,
  phpBin?: string,
): ResolvedCheck[] {
  const out: ResolvedCheck[] = [];
  let resolvedPhp = phpBin;
  for (const file of changedFiles) {
    const lower = file.toLowerCase();
    for (const spec of SYNTAX_CHECKS) {
      if (spec.extensions.some((ext) => lower.endsWith(ext))) {
        let argv: string[];
        if (spec.namePrefix === 'php-lint') {
          resolvedPhp ??= resolvePhpInterpreter(treeDir);
          argv = [resolvedPhp, '-l', file];
        } else {
          argv = spec.argv(file);
        }
        out.push({
          name: `${spec.namePrefix}-${file}`,
          command: argv,
          timeoutMs: DEFAULT_CHECK_TIMEOUT_MS,
        });
        break;
      }
    }
  }
  return out;
}

/** package.json scripts considered by conservative detection (Rust parity). */
const DETECTED_PACKAGE_SCRIPTS = ['test', 'lint', 'typecheck', 'build', 'check'] as const;

function detectPackageManager(treeDir: string): 'pnpm' | 'yarn' | 'bun' | 'npm' {
  if (fs.existsSync(path.join(treeDir, 'pnpm-lock.yaml'))) return 'pnpm';
  if (fs.existsSync(path.join(treeDir, 'yarn.lock'))) return 'yarn';
  if (
    fs.existsSync(path.join(treeDir, 'bun.lock')) ||
    fs.existsSync(path.join(treeDir, 'bun.lockb'))
  ) {
    return 'bun';
  }
  return 'npm';
}

/**
 * Conservative package.json script checks: only when `node_modules` exists in
 * the tree (so verification never triggers an install) and only for scripts
 * the project actually defines. Matches the Rust implementation.
 */
export function detectPackageScriptChecks(
  treeDir: string,
  defaultTimeout: number,
): ResolvedCheck[] {
  if (!fs.existsSync(path.join(treeDir, 'node_modules'))) return [];
  let pkg: unknown;
  try {
    pkg = JSON.parse(fs.readFileSync(path.join(treeDir, 'package.json'), 'utf8'));
  } catch {
    return [];
  }
  const scripts = (pkg as { scripts?: unknown } | null)?.scripts;
  if (!scripts || typeof scripts !== 'object' || Array.isArray(scripts)) return [];
  const pm = detectPackageManager(treeDir);
  const out: ResolvedCheck[] = [];
  for (const script of DETECTED_PACKAGE_SCRIPTS) {
    const value = (scripts as Record<string, unknown>)[script];
    if (typeof value !== 'string' || value.trim().length === 0) continue;
    out.push({
      name: `${pm}-${script}`,
      command: `${pm} run ${script}`,
      timeoutMs: defaultTimeout,
    });
  }
  return out;
}

/**
 * Keep a PHP interpreter path portable for pack persistence: repo-local
 * interpreters (`bin/php`, `.hermit/bin/php`, ...) are stored relative to the
 * project so `verify_patch` resolves them inside the isolated copy; host
 * interpreters such as Herd and bare `php` stay as-is.
 */
function phpInterpreterForPack(treeDir: string, interpreter: string): string {
  if (!path.isAbsolute(interpreter)) return interpreter;
  const root = path.resolve(treeDir);
  const abs = path.resolve(interpreter);
  const rel = path.relative(root, abs);
  if (rel.length === 0 || rel.startsWith('..') || path.isAbsolute(rel)) return interpreter;
  return rel.split(path.sep).join('/');
}

const PHP_TEST_RUNNER_ARGS: ReadonlyArray<readonly string[]> = [
  ['artisan', 'test'],
  ['vendor/bin/pest'],
  ['vendor/bin/phpunit'],
];

/**
 * During pack generation do not execute repository-controlled binaries and do
 * not blindly prefer an executable wrapper over a compatible host runtime.
 * Store plain `php`; `verify_patch` runs `resolvePhpInterpreter` inside the
 * isolated copy (suitability + fallback) at verification time.
 */
function selectPhpInterpreterWithoutProbe(): string {
  return 'php';
}

/** Resolve a pack-persisted interpreter against the isolated verify tree. */
function resolvePhpTestInterpreter(
  command: string | string[],
  treeDir: string | undefined,
): string | string[] {
  if (!treeDir || !Array.isArray(command) || command.length < 2) return command;
  const rest = command.slice(1);
  const shapeMatches = PHP_TEST_RUNNER_ARGS.some(
    (shape) => shape.length === rest.length && shape.every((arg, i) => rest[i] === arg),
  );
  if (!shapeMatches) return command;
  const bin = command[0];
  if (typeof bin !== 'string' || bin.length === 0 || path.isAbsolute(bin)) return command;
  // Only bare `php` and repo-relative candidates are eligible for the
  // isolated-copy selection; resolvePhpInterpreter validates suitability and
  // falls back to PATH/Herd when a wrapper is stale or exits non-zero.
  if (bin !== 'php' && !/[\\/]/.test(bin)) return command;
  const resolved = resolvePhpInterpreter(treeDir);
  if (bin === 'php' && resolved === 'php') return command;
  return [resolved, ...rest];
}

export interface DetectPhpTestChecksOptions {
  /** Allow probing the project interpreter with spawnSync (verify-time only). */
  probe?: boolean;
}

/**
 * Conservative PHP test-runner checks: only when dependencies are installed
 * (`vendor/`), a `tests/` directory exists and a runner is present — Laravel
 * `artisan` (preferred), Pest or PHPUnit. Never installs dependencies and
 * never runs when `verify.run_detected` is off.
 *
 * Pack generation passes `{ probe: false }` so selecting the interpreter never
 * executes repository-controlled binaries from the live workspace; the
 * interpreter is probed/resolved inside the isolated copy by `resolveChecks`.
 */
export function detectPhpTestChecks(
  treeDir: string,
  defaultTimeout: number,
  phpBin?: string,
  opts?: DetectPhpTestChecksOptions,
): ResolvedCheck[] {
  const hasDir = (p: string): boolean => {
    try {
      return fs.statSync(p).isDirectory();
    } catch {
      return false;
    }
  };
  const hasFile = (p: string): boolean => {
    try {
      const stat = fs.statSync(p);
      return stat.isFile() || stat.isSymbolicLink();
    } catch {
      return false;
    }
  };
  const vendor = path.join(treeDir, 'vendor');
  if (!hasDir(vendor) || !hasDir(path.join(treeDir, 'tests'))) return [];
  const hasArtisan = hasFile(path.join(treeDir, 'artisan'));
  const hasPest = hasFile(path.join(vendor, 'bin', 'pest'));
  const hasPhpunit = hasFile(path.join(vendor, 'bin', 'phpunit'));
  if (!hasArtisan && !hasPest && !hasPhpunit) return [];
  const selected =
    phpBin ??
    (opts?.probe === false ? selectPhpInterpreterWithoutProbe() : resolvePhpInterpreter(treeDir));
  const php = phpInterpreterForPack(treeDir, selected);
  if (hasArtisan) {
    return [
      {
        name: 'php-artisan-test',
        command: [php, 'artisan', 'test'],
        timeoutMs: defaultTimeout,
      },
    ];
  }
  if (hasPest) {
    return [
      {
        name: 'php-pest',
        command: [php, 'vendor/bin/pest'],
        timeoutMs: defaultTimeout,
      },
    ];
  }
  return [
    {
      name: 'php-phpunit',
      command: [php, 'vendor/bin/phpunit'],
      timeoutMs: defaultTimeout,
    },
  ];
}

function normalizeCommand(command: unknown): string | string[] | null {
  if (typeof command === 'string') {
    const trimmed = command.trim();
    return trimmed.length > 0 ? trimmed : null;
  }
  if (Array.isArray(command) && command.length > 0 && command.every((c) => typeof c === 'string')) {
    return command as string[];
  }
  return null;
}

function normalizePackCheck(
  check: PackCheck,
  index: number,
  defaultTimeout: number,
): ResolvedCheck | null {
  const command = normalizeCommand(check?.command);
  if (!command) return null;
  const name =
    typeof check.name === 'string' && check.name.trim().length > 0
      ? check.name.trim()
      : `check-${index + 1}`;
  return {
    name,
    command,
    timeoutMs: clampTimeoutMs(check.timeoutMs ?? check.timeout_ms ?? defaultTimeout),
  };
}

interface AutoSyntaxInfo {
  kind: 'node' | 'php' | 'python';
  target: string;
}

function normalizeCheckTarget(raw: string): string {
  return normalizeRelPath(raw) ?? raw;
}

function nameAutoSyntaxInfo(name: string): AutoSyntaxInfo | null {
  const match = /^(node-check|php-lint|python-compile)-(.+)$/.exec(name);
  if (!match) return null;
  const kind = match[1] === 'php-lint' ? 'php' : match[1] === 'node-check' ? 'node' : 'python';
  return { kind, target: normalizeCheckTarget(match[2]!) };
}

/**
 * Recognize a pack's auto-detected syntax check (names `node-check-<path>`,
 * `php-lint-<path>`, `python-compile-<path>` or an argv syntax pattern).
 * Configured checks use shell command strings, so they are never classified
 * here and always run.
 */
function autoSyntaxInfo(check: ResolvedCheck): AutoSyntaxInfo | null {
  const command = check.command;
  if (!Array.isArray(command) || command.length === 0) return null;
  const exe = path.basename(command[0]!).toLowerCase();
  if (exe === 'node' || exe === 'nodejs') {
    const index = command.indexOf('--check');
    if (index >= 1) {
      let targetIndex = index + 1;
      if (command[targetIndex] === '--') targetIndex += 1;
      const target = command[targetIndex];
      if (target) return { kind: 'node', target: normalizeCheckTarget(target) };
    }
  }
  if (exe === 'php' || (exe.startsWith('php') && /^[\d.]+$/.test(exe.slice(3)))) {
    const index = command.indexOf('-l');
    if (index >= 1) {
      let targetIndex = index + 1;
      if (command[targetIndex] === '--') targetIndex += 1;
      const target = command[targetIndex];
      if (target) return { kind: 'php', target: normalizeCheckTarget(target) };
    }
  }
  if (exe.startsWith('python')) {
    const index = command.indexOf('-m');
    if (index >= 1 && command[index + 1] === 'py_compile') {
      const target = command[index + 2];
      if (target) return { kind: 'python', target: normalizeCheckTarget(target) };
    }
  }
  // Array-form auto checks may carry a custom name; a shell string command
  // (configured/custom check) is never filtered by name.
  return nameAutoSyntaxInfo(check.name);
}

function packFilePaths(pack: TaskPack): string[] {
  return Array.isArray(pack.files) ? pack.files.map((file) => String(file?.path ?? '')) : [];
}

/**
 * True when `resolveChecks` can only yield the built-in `php -l` for this plan.
 * `php -l` reads nothing but the linted file, so the caller may skip copying
 * the rest of the project.
 */
export function isPhpLintOnlyPlan(
  pack: TaskPack,
  verifyConfig: PartialVerifyConfig,
  files: string[],
  root: string,
): boolean {
  if (!files.every((file) => file.toLowerCase().endsWith('.php'))) return false;
  if (String(pack.mode ?? '').toLowerCase() === 'create') return false;
  const cfg = verifyConfig ?? {};
  const packChecks = Array.isArray(pack.checks) ? pack.checks : [];
  if (packChecks.length > 0) {
    return packChecks.every((check, i) => {
      const resolved = normalizePackCheck(check, i, DEFAULT_CHECK_TIMEOUT_MS);
      // `resolveChecks` rewrites every PHP auto check to `php -l <target>`.
      return resolved === null || autoSyntaxInfo(resolved)?.kind === 'php';
    });
  }
  if (Array.isArray(cfg.checks) && cfg.checks.length > 0) return false;
  if (cfg.run_detected === false) return true;
  return (
    detectPackageScriptChecks(root, DEFAULT_CHECK_TIMEOUT_MS).length === 0 &&
    detectPhpTestChecks(root, DEFAULT_CHECK_TIMEOUT_MS, undefined, { probe: false }).length === 0
  );
}

const PHP_SUITE_CHECK_NAMES = new Set(['php-artisan-test', 'php-pest', 'php-phpunit']);

/**
 * A targeted related test judges the change, and unlike the whole-suite PHP
 * run (hundreds of files on a large app) it finishes inside the check timeout.
 */
function dropPhpSuiteWhenTargeted(out: ResolvedCheck[]): ResolvedCheck[] {
  const hasTargeted = out.some(
    (check) => check.name.startsWith('test:') && check.name.endsWith('.php'),
  );
  return hasTargeted ? out.filter((check) => !PHP_SUITE_CHECK_NAMES.has(check.name)) : out;
}

/**
 * Resolve the checks to run for this patch:
 *  1. the pack's own checks when it carries any: configured/custom checks
 *     always run; auto-detected syntax checks are filtered to the files this
 *     patch changed (never linting untouched files) and PHP lint uses the
 *     project-compatible interpreter; syntax checks for changed files are
 *     rebuilt via {@link detectSyntaxChecks};
 *  2. otherwise config `verify.checks`, plus auto-detected syntax checks for
 *     the changed files when `verify.run_detected` is on.
 */
export function resolveChecks(
  pack: TaskPack,
  verifyConfig: PartialVerifyConfig,
  changedFiles: string[],
  treeDir?: string,
  options?: ResolveChecksOptions,
): ResolvedCheck[] {
  const cfg = verifyConfig ?? {};
  const defaultTimeout = clampTimeoutMs(cfg.timeout_ms ?? DEFAULT_CHECK_TIMEOUT_MS);
  const packChecks = Array.isArray(pack.checks) ? pack.checks : [];
  const changed = changedFiles.map((file) => normalizeCheckTarget(file));
  const changedSet = new Set(changed);
  // The project's own tests for what this patch changes. They are resolved
  // here, not stored in the pack, because the changed files are only known at
  // verification time.
  const addTestChecks = (out: ResolvedCheck[], seen: Set<string>): void => {
    if (!treeDir) return;
    const detected = detectTestChecks(changedFiles, treeDir, {
      projectRoot: options?.projectRoot ?? treeDir,
      phpInterpreter: () => resolvePhpInterpreter(treeDir),
    });
    for (const check of detected) {
      if (seen.has(check.name)) continue;
      seen.add(check.name);
      out.push(check);
    }
  };
  if (packChecks.length > 0) {
    const resolvedPack = packChecks
      .map((c, i) => normalizePackCheck(c, i, defaultTimeout))
      .filter((c): c is ResolvedCheck => c !== null);
    const out: ResolvedCheck[] = [];
    const seen = new Set<string>();
    const coveredTargets = new Set<string>();
    let phpBin: string | undefined;
    for (const check of resolvedPack) {
      let resolved = check;
      if (Array.isArray(resolved.command)) {
        const resolvedCommand = resolvePhpTestInterpreter(resolved.command, treeDir);
        if (resolvedCommand !== resolved.command) {
          resolved = { ...resolved, command: resolvedCommand };
        }
      }
      const auto = autoSyntaxInfo(resolved);
      if (auto) {
        // Checks must only apply to files changed by the current patch.
        if (!changedSet.has(auto.target)) continue;
        if (auto.kind === 'php') {
          phpBin ??= resolvePhpInterpreter(treeDir);
          resolved = {
            ...resolved,
            command: [phpBin, '-l', auto.target],
          };
        }
        if (seen.has(resolved.name)) continue;
        seen.add(resolved.name);
        coveredTargets.add(`${auto.kind}:${auto.target}`);
        out.push(resolved);
        continue;
      }
      if (seen.has(resolved.name)) continue;
      seen.add(resolved.name);
      out.push(resolved);
    }
    if (cfg.run_detected !== false) {
      for (const detected of detectSyntaxChecks(changedFiles, treeDir, phpBin)) {
        if (seen.has(detected.name)) continue;
        const info = autoSyntaxInfo(detected);
        if (info && coveredTargets.has(`${info.kind}:${info.target}`)) continue;
        seen.add(detected.name);
        out.push({ ...detected, timeoutMs: defaultTimeout });
      }
      // Greenfield web quality gate: static/structural HTML checks (inline
      // script syntax, heading/title/text, labelled controls, no external
      // assets/placeholders) plus a sandboxed page load. Not a behaviour test.
      if (String(pack.mode ?? '').toLowerCase() === 'create') {
        for (const detected of detectWebQualityChecks(
          changedFiles,
          defaultTimeout,
          packFilePaths(pack),
          pack.task,
        )) {
          if (seen.has(detected.name)) continue;
          seen.add(detected.name);
          out.push(detected);
        }
      }
      addTestChecks(out, seen);
    }
    return dropPhpSuiteWhenTargeted(out);
  }

  const out: ResolvedCheck[] = [];
  const seen = new Set<string>();
  const configChecks = Array.isArray(cfg.checks) ? cfg.checks : [];
  for (let i = 0; i < configChecks.length; i++) {
    const c = configChecks[i] as Partial<PackCheck> | undefined;
    const resolved = normalizePackCheck(
      {
        name: c?.name,
        command: c?.command as string | string[],
        timeout_ms: c?.timeout_ms,
      },
      i,
      defaultTimeout,
    );
    if (resolved && !seen.has(resolved.name)) {
      seen.add(resolved.name);
      out.push(resolved);
    }
  }

  if (cfg.run_detected !== false) {
    const detectedRaw = [
      ...detectSyntaxChecks(changedFiles, treeDir).map((c) => ({
        ...c,
        timeoutMs: defaultTimeout,
      })),
      ...(treeDir ? detectPackageScriptChecks(treeDir, defaultTimeout) : []),
      ...(treeDir ? detectPhpTestChecks(treeDir, defaultTimeout, undefined, { probe: false }) : []),
      ...(String(pack.mode ?? '').toLowerCase() === 'create'
        ? detectWebQualityChecks(changedFiles, defaultTimeout, packFilePaths(pack), pack.task)
        : []),
    ];
    for (const detected of detectedRaw) {
      const resolved: ResolvedCheck = Array.isArray(detected.command)
        ? (() => {
            const command = resolvePhpTestInterpreter(detected.command, treeDir);
            return command === detected.command ? detected : { ...detected, command };
          })()
        : detected;
      if (seen.has(resolved.name)) continue;
      seen.add(resolved.name);
      out.push(resolved);
    }
    addTestChecks(out, seen);
  }
  return dropPhpSuiteWhenTargeted(out);
}

const FAILURE_HINT =
  /error|fail|exception|cannot|could not|not found|missing|syntax|unexpected|expected|assert|refused|invalid|timed out|label|external|placeholder|inline|heading|title|too little|stale|drift/i;

/** First <=240 chars of the failing output. */
export function compactFailure(exec: {
  timedOut: boolean;
  timeoutMs: number;
  stdout: string;
  stderr: string;
  spawnError?: string;
}): string {
  const clip = (text: string): string => {
    const redacted = redactSecrets(text);
    return redacted.length > MAX_FAILURE_CHARS ? redacted.slice(0, MAX_FAILURE_CHARS) : redacted;
  };
  if (exec.spawnError) return clip(`spawn error: ${exec.spawnError}`);

  const source = redactSecrets(exec.stderr.trim() ? exec.stderr : exec.stdout);
  const lines = source
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
  const hinted = lines.filter((l) => FAILURE_HINT.test(l));
  const chosen = hinted.length > 0 ? hinted : lines;
  const body = chosen.slice(0, 8).join('\n');
  if (exec.timedOut) {
    const prefix = `timed out after ${exec.timeoutMs}ms`;
    return clip(body ? `${prefix}: ${body}` : prefix);
  }
  return clip(body || 'check exited non-zero');
}

function appendCapped(state: { text: string; bytes: number }, chunk: Buffer): void {
  if (state.bytes >= MAX_CAPTURE_BYTES) return;
  const remaining = MAX_CAPTURE_BYTES - state.bytes;
  const slice = chunk.length > remaining ? chunk.subarray(0, remaining) : chunk;
  state.text += slice.toString('utf8');
  state.bytes += slice.length;
}

function killProcessTree(child: ChildProcess): void {
  if (child.pid === undefined) return;
  try {
    if (process.platform !== 'win32') {
      // Detached child leads its own process group; kill the group so shell
      // grandchildren die with it.
      process.kill(-child.pid, 'SIGKILL');
      return;
    }
  } catch {
    /* fall through to child.kill */
  }
  try {
    child.kill('SIGKILL');
  } catch {
    /* already gone */
  }
}

function commandLabel(command: string | string[]): string {
  return Array.isArray(command) ? command.join(' ') : command;
}

/** Run one check to completion, capped by timeout and captured output. */
export function runCheck(check: ResolvedCheck, cwd: string): Promise<ExecutedCheck> {
  // Read the fields once up front; property reads on the first parameter
  // next to the timer below make Semgrep's njsscan `eval_node` rule mistake
  // it for a request object feeding `setTimeout` (false positive).
  const { name, command, timeoutMs: configuredTimeoutMs, env: extraEnv } = check;
  return new Promise<ExecutedCheck>((resolve) => {
    const started = Date.now();
    const stdout = { text: '', bytes: 0 };
    const stderr = { text: '', bytes: 0 };
    const timeoutMs = clampTimeoutMs(configuredTimeoutMs);
    let timedOut = false;
    let settled = false;
    let spawnError: string | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const finish = (exitCode: number | null): void => {
      if (settled) return;
      settled = true;
      if (timer !== undefined) clearTimeout(timer);
      const result: ExecutedCheck = {
        name,
        ok: !timedOut && !spawnError && exitCode === 0,
        exitCode: timedOut || spawnError ? (spawnError ? 127 : null) : exitCode,
        stdout: stdout.text,
        stderr: stderr.text,
        timedOut,
        ...(spawnError ? { spawnError } : {}),
        durationMs: Date.now() - started,
        commandLabel: commandLabel(command),
      };
      if (result.ok) {
        const zeroTests = zeroTestsFailure(name, stdout.text, stderr.text);
        if (zeroTests) {
          result.ok = false;
          result.zeroTests = true;
          result.failure = zeroTests;
        }
      } else {
        result.failure = compactFailure({
          timedOut,
          timeoutMs,
          stdout: stdout.text,
          stderr: stderr.text,
          spawnError,
        });
      }
      resolve(result);
    };

    let child: ChildProcess;
    try {
      const spawnOpts = {
        cwd,
        env: buildCheckEnv(extraEnv),
        stdio: ['ignore', 'pipe', 'pipe'] as Array<'ignore' | 'pipe'>,
        detached: process.platform !== 'win32',
        windowsHide: true,
      };
      if (typeof command === 'string') {
        if (process.platform === 'win32') {
          // `windowsVerbatimArguments` matters: Node would otherwise wrap the
          // whole command in quotes and backslash-escape its inner quotes,
          // which cmd.exe does not understand. A configured check such as
          // `node -e "process.exit(0)"` then fails on Windows. Passed verbatim,
          // cmd.exe receives `/d /s /c node -e "process.exit(0)"` and forwards
          // the quotes to the child intact.
          child = spawn(process.env.ComSpec ?? 'cmd.exe', ['/d', '/s', '/c', command], {
            ...spawnOpts,
            windowsVerbatimArguments: true,
          });
        } else {
          child = spawn('/bin/sh', ['-c', command], spawnOpts);
        }
      } else {
        const [bin, ...args] = command;
        child = spawn(bin, args, spawnOpts);
      }
    } catch (err) {
      spawnError = err instanceof Error ? err.message : String(err);
      finish(null);
      return;
    }

    timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(child);
      // Grandchildren can hold the pipes open after the child is killed; never
      // let a check outlive its timeout waiting for `close`.
      const fallback = setTimeout(() => finish(null), 100);
      fallback.unref?.();
    }, timeoutMs);

    child.stdout?.on('data', (chunk: Buffer | string) => {
      appendCapped(stdout, Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk)));
    });
    child.stderr?.on('data', (chunk: Buffer | string) => {
      appendCapped(stderr, Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk)));
    });
    child.on('error', (err) => {
      spawnError = err.message;
      finish(null);
    });
    child.on('close', (code) => {
      finish(typeof code === 'number' ? code : null);
    });
  });
}

/** Run checks sequentially in the isolated copy. */
export async function runChecks(checks: ResolvedCheck[], cwd: string): Promise<ExecutedCheck[]> {
  const out: ExecutedCheck[] = [];
  for (const check of checks) {
    out.push(await runCheck(check, cwd));
  }
  return out;
}

/** Full readable log body for one attempt (persisted under verify_logs). */
export function formatAttemptLog(
  packId: string,
  attempt: number,
  results: ExecutedCheck[],
): string {
  const lines: string[] = [`pack: ${packId}`, `attempt: ${attempt}`, ''];
  if (results.length === 0) lines.push('(no checks configured)');
  for (const r of results) {
    lines.push(`=== ${r.name} ===`);
    lines.push(`command: ${r.commandLabel}`);
    lines.push(`ok: ${r.ok}`);
    lines.push(`exitCode: ${r.exitCode === null ? 'null' : r.exitCode}`);
    lines.push(`timedOut: ${r.timedOut}`);
    lines.push(`durationMs: ${r.durationMs}`);
    if (r.failure) lines.push(`failure: ${r.failure}`);
    lines.push('--- stdout ---');
    lines.push(r.stdout);
    lines.push('--- stderr ---');
    lines.push(r.stderr);
    lines.push('');
  }
  return redactSecrets(`${lines.join('\n')}\n`);
}

/** Compact per-check result for the tool response. */
export function toCompactCheck(r: ExecutedCheck): CheckResult {
  const out: CheckResult = { name: r.name, ok: r.ok, exitCode: r.exitCode };
  if (!r.ok && r.failure) out.failure = r.failure;
  if (r.timedOut) out.timedOut = true;
  if (r.zeroTests) out.zeroTests = true;
  if (r.ok && r.stdout.startsWith(NOT_JUDGED_PREFIX)) {
    out.note = r.stdout.trim().slice(0, MAX_FAILURE_CHARS);
  }
  return out;
}
