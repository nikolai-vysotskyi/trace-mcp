/**
 * Check resolution and execution for `verify_patch`.
 *
 * Checks run inside the isolated copy only. Each is capped at 180s (default
 * from config `verify.timeout_ms`, 60s) and captured output is capped at 8 KiB
 * per stream for the log; the compact result only carries the first <=240
 * chars of failing output. Never installs dependencies and never touches the
 * network on its own.
 */
import { spawn, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import type { CheckResult, PackCheck, TaskPack, VerifyConfig } from './types.js';

export const DEFAULT_CHECK_TIMEOUT_MS = 60_000;
export const MAX_CHECK_TIMEOUT_MS = 180_000;
export const MIN_CHECK_TIMEOUT_MS = 1_000;
export const MAX_CAPTURE_BYTES = 8 * 1024;
export const MAX_FAILURE_CHARS = 240;

export interface ResolvedCheck {
  name: string;
  command: string | string[];
  timeoutMs: number;
}

export interface ExecutedCheck extends CheckResult {
  stdout: string;
  stderr: string;
  timedOut: boolean;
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
];

/** Conservative syntax checks for changed files (only when requested). */
export function detectSyntaxChecks(changedFiles: string[]): ResolvedCheck[] {
  const out: ResolvedCheck[] = [];
  for (const file of changedFiles) {
    const lower = file.toLowerCase();
    for (const spec of SYNTAX_CHECKS) {
      if (spec.extensions.some((ext) => lower.endsWith(ext))) {
        out.push({
          name: `${spec.namePrefix}-${file}`,
          command: spec.argv(file),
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

/**
 * Resolve the checks to run for this patch:
 *  1. the pack's own checks when it carries any (already includes config +
 *     auto-detected checks from the pack builder);
 *  2. otherwise config `verify.checks`, plus auto-detected syntax checks for
 *     the changed files when `verify.run_detected` is on.
 */
export function resolveChecks(
  pack: TaskPack,
  verifyConfig: PartialVerifyConfig,
  changedFiles: string[],
  treeDir?: string,
): ResolvedCheck[] {
  const cfg = verifyConfig ?? {};
  const defaultTimeout = clampTimeoutMs(cfg.timeout_ms ?? DEFAULT_CHECK_TIMEOUT_MS);
  const packChecks = Array.isArray(pack.checks) ? pack.checks : [];
  if (packChecks.length > 0) {
    return packChecks
      .map((c, i) => normalizePackCheck(c, i, defaultTimeout))
      .filter((c): c is ResolvedCheck => c !== null);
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
    const detected = [
      ...detectSyntaxChecks(changedFiles).map((c) => ({ ...c, timeoutMs: defaultTimeout })),
      ...(treeDir ? detectPackageScriptChecks(treeDir, defaultTimeout) : []),
    ];
    for (const c of detected) {
      if (seen.has(c.name)) continue;
      seen.add(c.name);
      out.push(c);
    }
  }
  return out;
}

const FAILURE_HINT =
  /error|fail|exception|cannot|could not|not found|syntax|unexpected|expected|assert|refused|invalid|timed out/i;

/** First <=240 chars of the failing output. */
export function compactFailure(exec: {
  timedOut: boolean;
  timeoutMs: number;
  stdout: string;
  stderr: string;
  spawnError?: string;
}): string {
  const clip = (text: string): string =>
    text.length > MAX_FAILURE_CHARS ? text.slice(0, MAX_FAILURE_CHARS) : text;
  if (exec.spawnError) return clip(`spawn error: ${exec.spawnError}`);

  const source = exec.stderr.trim() ? exec.stderr : exec.stdout;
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
  const { name, command, timeoutMs: configuredTimeoutMs } = check;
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
        durationMs: Date.now() - started,
        commandLabel: commandLabel(command),
      };
      if (!result.ok) {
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
        env: { ...process.env },
        stdio: ['ignore', 'pipe', 'pipe'] as Array<'ignore' | 'pipe'>,
        detached: process.platform !== 'win32',
        windowsHide: true,
      };
      if (typeof command === 'string') {
        if (process.platform === 'win32') {
          child = spawn(process.env.ComSpec ?? 'cmd.exe', ['/d', '/s', '/c', command], spawnOpts);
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
  return `${lines.join('\n')}\n`;
}

/** Compact per-check result for the tool response. */
export function toCompactCheck(r: ExecutedCheck): CheckResult {
  const out: CheckResult = { name: r.name, ok: r.ok, exitCode: r.exitCode };
  if (!r.ok && r.failure) out.failure = r.failure;
  return out;
}
