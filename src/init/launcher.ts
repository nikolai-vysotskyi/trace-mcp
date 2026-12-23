/**
 * Stable launcher shim that MCP clients invoke instead of the version-specific
 * `trace-mcp` binary path. The shim resolves node + dist/cli.js at runtime
 * from a config file written here, with a probe fallback — so node upgrades
 * (nvm/Herd/Volta/fnm) don't break MCP registration.
 *
 * Layout under $TRACE_MCP_HOME (default ~/.trace):
 *   bin/trace         — bash shim, copied from hooks/trace-mcp-launcher.sh
 *   launcher.env      — KV config (TRACE_MCP_NODE, TRACE_MCP_CLI, TRACE_MCP_VERSION)
 *   launcher.log      — rolling resolution diagnostics written by the shim
 *
 * A pre-TRA-611 install also gets `~/.trace-mcp/bin/trace-mcp` preserved as a
 * symlink to the above — see installLegacyBinCompat().
 */

import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { withPs1Bom } from './ps1-bom.js';
import { atomicWriteString } from '../utils/atomic-write.js';
import { isSymlink } from '../utils/path-migration.js';
import { readIfExists } from '../utils/safe-fs.js';
import {
  LEGACY_MIGRATION_MARKER,
  TRACE_MCP_HOME,
  isEphemeralInstallPath,
  isEphemeralProjectRoot,
} from '../global.js';
import { getHomeDir } from './home.js';
import type { InitStepResult } from './types.js';
import { LAUNCHER_VERSION, NATIVE_LAUNCHER_VERSION } from './types.js';
import { semverGt } from '../updater.js';

const IS_WINDOWS = process.platform === 'win32';

/** Upper bound on remembered package roots — keeps the shim's probe O(small). */
const MAX_PKG_ROOTS = 10;

// Artifacts shipped from hooks/ and installed under $TRACE_MCP_HOME/bin/.
// On Unix a single shim file carries the resolution logic; on Windows a
// .cmd shim is what MCP clients spawn, but the actual logic lives in a
// sibling .ps1 so we can parse JSON/config without bat-script pain.
interface LauncherArtifact {
  src: string; // basename inside hooks/
  dest: string; // basename inside $TRACE_MCP_HOME/bin/
  mode: number;
  isPrimaryShim: boolean; // the file MCP clients invoke
}

const ARTIFACTS: LauncherArtifact[] = IS_WINDOWS
  ? [
      { src: 'trace-mcp-launcher.cmd', dest: 'trace.cmd', mode: 0o755, isPrimaryShim: true },
      {
        src: 'trace-mcp-launcher.ps1',
        dest: 'trace-mcp-launcher.ps1',
        mode: 0o755,
        isPrimaryShim: false,
      },
    ]
  : [{ src: 'trace-mcp-launcher.sh', dest: 'trace', mode: 0o755, isPrimaryShim: true }];

// Legacy (pre-TRA-611) destination basenames, kept only to install the
// `~/.trace-mcp/bin/`-legacy compat symlinks — see installLegacyBinCompat().
const LEGACY_PRIMARY_DEST = IS_WINDOWS ? 'trace-mcp.cmd' : 'trace-mcp';

export function getLauncherDir(): string {
  // Distinct from TRACE_MCP_DATA_DIR (src/global.ts) — the Electron main
  // process resolves the same directory via this env var; keep it as-is.
  const envDir = process.env.TRACE_MCP_HOME?.trim();
  if (envDir) return envDir;
  return path.join(getHomeDir(), '.trace');
}

export function getLauncherPath(): string {
  const primary = ARTIFACTS.find((a) => a.isPrimaryShim);
  if (!primary) throw new Error('No primary launcher artifact defined');
  return path.join(getLauncherDir(), 'bin', primary.dest);
}

export function getLauncherConfigPath(): string {
  return path.join(getLauncherDir(), 'launcher.env');
}

/** Native launcher binary name shipped in the platform package / payload. */
const NATIVE_BINARY_NAME = IS_WINDOWS ? 'trace-mcp-launcher.exe' : 'trace-mcp-launcher';

/**
 * Ownership sidecar written beside the canonical launcher path when the
 * native `trace-mcp-launcher` binary is installed. Its sha256 is what makes
 * the binary provably ours (a native build has no shell header comment).
 */
export function getLauncherSidecarPath(): string {
  return path.join(getLauncherDir(), 'bin', '.trace-mcp-launcher.json');
}

export interface LauncherOwnership {
  schema: 1;
  kind: 'trace-mcp-launcher';
  version: string;
  target: string;
  sha256: string;
  installedAt: string;
}

function sha256FileHex(file: string): string {
  return createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

/** Header line every shim (and native Windows delegator) we ship carries. */
const LAUNCHER_HEADER_RE = /trace-mcp-launcher v[0-9]+\.[0-9]+\.[0-9]+/;

/** Bounded read of the first 256 bytes for our launcher header marker. */
function hasLauncherHeader(file: string): boolean {
  try {
    const fd = fs.openSync(file, 'r');
    try {
      const buf = Buffer.alloc(256);
      fs.readSync(fd, buf, 0, 256, 0);
      return LAUNCHER_HEADER_RE.test(buf.toString('utf-8'));
    } finally {
      fs.closeSync(fd);
    }
  } catch {
    return false;
  }
}

/** Normalized path compare, case-insensitive on Windows. */
function samePath(a: string, b: string): boolean {
  const na = path.resolve(a);
  const nb = path.resolve(b);
  return IS_WINDOWS ? na.toLowerCase() === nb.toLowerCase() : na === nb;
}

export function readLauncherOwnership(): LauncherOwnership | null {
  try {
    const parsed = JSON.parse(fs.readFileSync(getLauncherSidecarPath(), 'utf-8'));
    if (
      parsed?.schema !== 1 ||
      parsed?.kind !== 'trace-mcp-launcher' ||
      typeof parsed.sha256 !== 'string' ||
      typeof parsed.version !== 'string'
    ) {
      return null;
    }
    return parsed as LauncherOwnership;
  } catch {
    return null;
  }
}

/** `os-arch` label recorded in the sidecar (matches Rust `target_label`). */
export function nativeTargetLabel(): string {
  const arch = process.arch === 'arm64' ? 'arm64' : process.arch === 'x64' ? 'x64' : 'unknown';
  const os =
    process.platform === 'darwin'
      ? 'darwin'
      : process.platform === 'win32'
        ? 'win32'
        : process.platform === 'linux'
          ? 'linux'
          : 'other';
  return `${os}-${arch}`;
}

/**
 * True when `file` is the native launcher binary (or, on Windows, the
 * `trace.cmd` delegator beside `trace-mcp-launcher.exe`) whose bytes match
 * our ownership sidecar.
 */
export function isNativeLauncherFile(file: string): boolean {
  const sidecar = readLauncherOwnership();
  if (!sidecar) return false;
  try {
    if (sha256FileHex(file) === sidecar.sha256) return true;
  } catch {
    /* unreadable/missing — not the native binary */
  }
  if (IS_WINDOWS) {
    // The sidecar hashes `trace-mcp-launcher.exe`; only the canonical
    // `trace.cmd` delegator beside it may borrow that hash. A foreign file
    // elsewhere (including a legacy path) is not native-owned.
    const canonical = getLauncherPath();
    if (!samePath(file, canonical)) return false;
    if (!hasLauncherHeader(file)) return false;
    try {
      const exe = path.join(path.dirname(canonical), 'trace-mcp-launcher.exe');
      return sha256FileHex(exe) === sidecar.sha256;
    } catch {
      return false;
    }
  }
  return false;
}

function isUsableNativeSource(file: string): boolean {
  try {
    const stat = fs.statSync(file);
    if (!stat.isFile() || stat.size === 0) return false;
    if (!IS_WINDOWS) fs.accessSync(file, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/** Platform package label including libc (npm optional dependency name). */
function optionalPackageLabel(): string | null {
  const arch = process.arch === 'arm64' ? 'arm64' : process.arch === 'x64' ? 'x64' : null;
  if (!arch) return null;
  if (process.platform === 'darwin') return `darwin-${arch}`;
  if (process.platform === 'win32') return arch === 'x64' ? 'win32-x64' : null;
  if (process.platform !== 'linux') return null;
  let libc = 'gnu';
  try {
    const report =
      typeof process.report?.getReport === 'function'
        ? (process.report.getReport() as { header?: { glibcVersionRuntime?: string } })
        : null;
    if (report?.header?.glibcVersionRuntime) libc = 'gnu';
    else if (fs.existsSync('/etc/alpine-release')) libc = 'musl';
    else if (
      fs.existsSync('/lib') &&
      fs.readdirSync('/lib').some((name) => String(name).startsWith('ld-musl'))
    ) {
      libc = 'musl';
    }
  } catch {
    libc = 'gnu';
  }
  return `linux-${arch}-${libc}`;
}

/**
 * Locate the native `trace-mcp-launcher` binary shipped beside this CLI:
 * `TRACE_MCP_LAUNCHER_BIN`, `<pkg>/bin/` (bundled payload), the sibling
 * optional package `<...>/@trace-mcp/cli-<target>/bin/`, or a nested copy of
 * that package under `<pkg>/node_modules`. Returns null when unavailable so
 * the caller keeps the shell shim fallback.
 */
export function findNativeLauncherSource(cliHint?: string): string | null {
  const override = process.env.TRACE_MCP_LAUNCHER_BIN?.trim();
  if (override && isUsableNativeSource(override)) return override;
  const cliCandidates: string[] = [];
  if (cliHint) cliCandidates.push(cliHint);
  const configured = readLauncherConfig().cli;
  if (configured) cliCandidates.push(configured);
  try {
    cliCandidates.push(resolveCurrentCliPath());
  } catch {
    /* process.argv[1] absent (embedded runtime) — env override still works */
  }
  const label = optionalPackageLabel();
  const seen = new Set<string>();
  for (const cliPath of cliCandidates) {
    if (!cliPath || !path.isAbsolute(cliPath) || seen.has(cliPath)) continue;
    seen.add(cliPath);
    const pkgRoot = path.resolve(path.dirname(cliPath), '..');
    const dirs = [path.join(pkgRoot, 'bin')];
    if (label) {
      dirs.push(path.join(pkgRoot, 'node_modules', '@trace-mcp', `cli-${label}`, 'bin'));
      dirs.push(path.join(path.dirname(pkgRoot), '@trace-mcp', `cli-${label}`, 'bin'));
    }
    for (const dir of dirs) {
      const candidate = path.join(dir, NATIVE_BINARY_NAME);
      if (isUsableNativeSource(candidate)) return candidate;
    }
  }
  return null;
}

/** Windows delegator written at `bin/trace.cmd` for a native install. */
export function nativeCompatCmdBody(exePath: string): string {
  return [
    '@echo off',
    `REM trace-mcp-launcher v${NATIVE_LAUNCHER_VERSION} compatibility shim — do not edit by hand.`,
    'REM Delegates to the native trace-mcp-launcher.exe beside this file.',
    `"${exePath}" %*`,
    '',
  ].join('\r\n');
}

/** Write the ownership sidecar for the installed native binary (0600). */
function writeLauncherOwnership(binaryPath: string): void {
  const sidecar: LauncherOwnership = {
    schema: 1,
    kind: 'trace-mcp-launcher',
    version: NATIVE_LAUNCHER_VERSION,
    target: nativeTargetLabel(),
    sha256: sha256FileHex(binaryPath),
    installedAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
  };
  atomicWriteString(getLauncherSidecarPath(), `${JSON.stringify(sidecar, null, 2)}\n`, {
    mode: 0o600,
    rejectSymlinks: true,
  });
}

function findLauncherSource(basename: string): string {
  const base = import.meta.dirname ?? '.';
  const candidates = [
    path.resolve(base, '..', '..', 'hooks', basename), // dev: src/init → ../../hooks
    path.resolve(base, '..', 'hooks', basename), // bundled: dist/ → ../hooks
    path.resolve(process.cwd(), 'hooks', basename),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  throw new Error(`Could not find hooks/${basename} — trace-mcp installation may be corrupted.`);
}

/**
 * Read the version from the installed launcher's header comment.
 * Scans all installed artifacts; returns the lowest version found so an
 * out-of-sync helper (e.g. .ps1 newer than .cmd) still triggers reinstall.
 * Returns null if no artifact is installed or none carries a version marker.
 */
export function readInstalledLauncherVersion(): string | null {
  const primary = getLauncherPath();
  if (isNativeLauncherFile(primary)) {
    const sidecar = readLauncherOwnership();
    if (sidecar?.version) return sidecar.version;
  }
  const dir = path.join(getLauncherDir(), 'bin');
  const versions: string[] = [];
  for (const a of ARTIFACTS) {
    const p = path.join(dir, a.dest);
    if (!fs.existsSync(p)) return null; // any missing artifact = "not installed"
    try {
      const fd = fs.openSync(p, 'r');
      try {
        const buf = Buffer.alloc(256);
        fs.readSync(fd, buf, 0, 256, 0);
        const head = buf.toString('utf-8');
        const match = head.match(/trace-mcp-launcher v([0-9]+\.[0-9]+\.[0-9]+)/);
        if (match) versions.push(match[1]);
      } finally {
        fs.closeSync(fd);
      }
    } catch {
      return null;
    }
  }
  if (versions.length === 0) return null;
  // If any helper lacks a version marker, treat the install as outdated.
  if (versions.length < ARTIFACTS.length) return null;
  // Return the minimum by semver-lexical sort — safe since versions share format.
  return versions.sort()[0];
}

function ensureDir(dir: string): void {
  if (!fs.existsSync(dir)) {
    fs.mkdirSync(dir, { recursive: true });
    if (!IS_WINDOWS) {
      try {
        fs.chmodSync(dir, 0o700);
      } catch {
        /* best-effort */
      }
    }
  }
}

/**
 * Escape a path for embedding in the launcher.env KV file. The shim strips
 * exactly one pair of surrounding double-quotes and performs no expansion,
 * so we double-quote and reject values containing literal double-quotes
 * (which would break parsing). Paths on real systems never contain `"`.
 */
function quoteEnvValue(v: string): string {
  if (v.includes('"')) {
    throw new Error(`launcher config value contains unsupported character ": ${v}`);
  }
  return `"${v}"`;
}

export interface LauncherConfig {
  node: string;
  cli: string;
  version: string;
  /** Additive engine keys written by postinstall/app/native installs. */
  engine?: string;
  rustCli?: string;
  rustVersion?: string;
  launcherVersion?: string;
}

/**
 * Overwrite launcher.env atomically. Safe to call concurrently with the
 * shim reading it — the shim either sees the old file or the new one.
 */
export function writeLauncherConfig(cfg: LauncherConfig): void {
  const lines = [
    '# Managed by `trace-mcp init` — do not edit by hand.',
    '# Regenerated each time init runs; only whitelisted keys are honored.',
    `TRACE_MCP_NODE=${quoteEnvValue(cfg.node)}`,
    `TRACE_MCP_CLI=${quoteEnvValue(cfg.cli)}`,
    `TRACE_MCP_VERSION=${quoteEnvValue(cfg.version)}`,
  ];
  if (cfg.engine) lines.push(`TRACE_MCP_ENGINE=${quoteEnvValue(cfg.engine)}`);
  if (cfg.rustCli) lines.push(`TRACE_MCP_RUST_CLI=${quoteEnvValue(cfg.rustCli)}`);
  if (cfg.rustVersion) lines.push(`TRACE_MCP_RUST_VERSION=${quoteEnvValue(cfg.rustVersion)}`);
  if (cfg.launcherVersion) {
    lines.push(`TRACE_MCP_LAUNCHER_VERSION=${quoteEnvValue(cfg.launcherVersion)}`);
  }
  lines.push('');
  atomicWriteString(getLauncherConfigPath(), lines.join('\n'), {
    mode: 0o600,
    rejectSymlinks: true,
  });
}

/**
 * Parse the installed launcher.env using the same rules the shim does
 * (whitelist keys, strip one layer of quotes, ignore comments and blanks).
 * Both `TRACE_MCP_*` and short `TRACE_*` spellings are accepted, preferring
 * the canonical `TRACE_MCP_*` key when both are present.
 */
export function readLauncherConfig(): Partial<LauncherConfig> {
  const p = getLauncherConfigPath();
  const content = readIfExists(p);
  if (content === null) return {};
  const canonical: Record<string, keyof LauncherConfig> = {
    NODE: 'node',
    CLI: 'cli',
    VERSION: 'version',
    ENGINE: 'engine',
    RUST_CLI: 'rustCli',
    RUST_VERSION: 'rustVersion',
    LAUNCHER_VERSION: 'launcherVersion',
  };
  const mcp = new Map<string, string>();
  const short = new Map<string, string>();
  for (const raw of content.split(/\r?\n/)) {
    const line = raw.trimStart();
    if (!line || line.startsWith('#')) continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    const key = line.slice(0, eq).trim();
    let value = line.slice(eq + 1).trim();
    if (value.startsWith('"') && value.endsWith('"') && value.length >= 2) {
      value = value.slice(1, -1);
    }
    if (key.startsWith('TRACE_MCP_')) {
      const field = canonical[key.slice('TRACE_MCP_'.length)];
      if (field) mcp.set(field, value);
    } else if (key.startsWith('TRACE_')) {
      const field = canonical[key.slice('TRACE_'.length)];
      if (field) short.set(field, value);
    }
  }
  const result: Partial<LauncherConfig> = {};
  for (const field of Object.values(canonical)) {
    const value = mcp.get(field) ?? short.get(field);
    if (value !== undefined) (result as Record<string, string>)[field] = value;
  }
  return result;
}

export function getPkgRootsPath(): string {
  return path.join(getLauncherDir(), 'pkg-roots');
}

/**
 * Record the global `node_modules` root this build was installed into, so the
 * shim can find `dist/cli.js` there later even when launcher.env has gone
 * stale. Prefixes we cannot enumerate — bundled runtimes, corporate
 * `npm config set prefix` — only become findable this way, and the shim is not
 * allowed to ask npm at runtime (it inherits the MCP client's PATH, which in a
 * project directory can carry a repo-controlled `node_modules/.bin`).
 *
 * Append-only, deduplicated, capped: an entry costs one `-d` test per start.
 */
export function recordPkgRoot(cliPath: string): void {
  const file = getPkgRootsPath();
  try {
    const existing = (readIfExists(file) ?? '')
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith('#'));
    // Drop entries whose directories no longer exist, so a root deleted
    // out from under us (an abandoned task dir recorded before this guard)
    // stops occupying a capped slot on the next init run. Runs on every
    // call — including ones whose input is skipped below — so a smoke-test
    // install still cleans up after its predecessors instead of adding to
    // the pile.
    const live = existing.filter((l) => {
      try {
        return fs.existsSync(l);
      } catch {
        return false;
      }
    });
    const flush = (roots: string[]): void => {
      ensureDir(path.dirname(file));
      atomicWriteString(file, `${roots.join('\n')}\n`, { mode: 0o600, rejectSymlinks: true });
    };
    // <root>/trace-mcp/dist/cli.js → <root>
    const root = path.resolve(path.dirname(cliPath), '..', '..');
    if (path.basename(root) !== 'node_modules') {
      if (live.length !== existing.length) flush(live);
      return;
    }
    // One-shot agent-run checkouts (Multica task dirs, Claude scratchpads)
    // and anything under the OS temp dir are gone within the hour, but this
    // file is capped at MAX_PKG_ROOTS: recording them evicts durable roots
    // the shim's probe actually needs (TRA-1811 — three dead /private/tmp
    // entries found live, wasting nearly a third of the list).
    const tmpDir = path.resolve(os.tmpdir());
    if (
      isEphemeralInstallPath(cliPath) ||
      isEphemeralProjectRoot(root) ||
      isEphemeralProjectRoot(cliPath) ||
      root === tmpDir ||
      root.startsWith(`${tmpDir}${path.sep}`)
    ) {
      if (live.length !== existing.length) flush(live);
      return;
    }
    if (live.includes(root)) {
      if (live.length !== existing.length) flush(live);
      return;
    }
    flush([...live, root].slice(-MAX_PKG_ROOTS));
  } catch {
    /* best-effort — a missed record only costs the shim a probe */
  }
}

export type LauncherPathStatus =
  | 'ok'
  | 'missing'
  | 'dangling_symlink'
  | 'not_a_file'
  | 'not_executable'
  | 'broken_interpreter'
  | 'broken_delegate'
  | 'unmanaged_binary'
  | 'foreign'
  | 'unchecked';

export interface LauncherPathCheck {
  path: string;
  status: LauncherPathStatus;
  detail: string;
}

/**
 * Everything a client needs to be true of the file it spawns, in the order the
 * OS would hit it: the path exists, resolves, is a regular file, and is
 * executable. `foreign` is last and is not a breakage — a hand-rolled wrapper
 * still runs; it just is not a file we may repair.
 */
export function checkLauncherFile(file: string): LauncherPathCheck {
  // A bare command name ("npx", "trace") is resolved by the client through
  // PATH, which we cannot reproduce faithfully — say so instead of guessing.
  if (!path.isAbsolute(file)) {
    return { path: file, status: 'unchecked', detail: 'not an absolute path — resolved via PATH' };
  }
  let link: fs.Stats;
  try {
    link = fs.lstatSync(file);
  } catch {
    return { path: file, status: 'missing', detail: 'no such file' };
  }
  let target = file;
  if (link.isSymbolicLink()) {
    try {
      target = fs.realpathSync(file);
    } catch {
      const dest = (() => {
        try {
          return fs.readlinkSync(file);
        } catch {
          return '?';
        }
      })();
      return { path: file, status: 'dangling_symlink', detail: `symlink target missing: ${dest}` };
    }
  }
  const stat = fs.statSync(target);
  if (!stat.isFile()) {
    return {
      path: file,
      status: 'not_a_file',
      detail: stat.isDirectory() ? 'is a directory' : 'not a regular file',
    };
  }
  // Windows has no execute bit — the extension decides, and the client spawns
  // it either way, so there is nothing here to check.
  if (!IS_WINDOWS) {
    try {
      fs.accessSync(target, fs.constants.X_OK);
    } catch {
      return {
        path: file,
        status: 'not_executable',
        detail: `mode ${(stat.mode & 0o777).toString(8)} — missing execute bit`,
      };
    }
  }
  if (!isOwnedShim(target)) {
    if (isDirectTraceMcpBinary(file, target)) {
      return {
        path: file,
        status: 'unmanaged_binary',
        detail: 'direct trace-mcp binary (bypasses launcher shim) — run: trace clients update',
      };
    }
    return { path: file, status: 'foreign', detail: 'not a trace-mcp launcher — left alone' };
  }
  // Mode bits are not the last gate: the kernel still has to find the shim's
  // interpreter, and the Windows compat shim still has to find the launcher it
  // execs. Both fail with the shim never running a line, so neither reaches
  // launcher.log — the exact class of failure this check exists for.
  const interpreter = missingInterpreter(target);
  if (interpreter) {
    return {
      path: file,
      status: 'broken_interpreter',
      detail: `interpreter missing: ${interpreter}`,
    };
  }
  const delegate = missingDelegate(target);
  if (delegate) {
    return {
      path: file,
      status: 'broken_delegate',
      detail: `delegates to a missing launcher: ${delegate}`,
    };
  }
  return { path: file, status: 'ok', detail: 'executable trace-mcp launcher' };
}

/** First line of a file, or '' when it cannot be read. */
function firstLines(file: string, count: number): string[] {
  try {
    return fs.readFileSync(file, 'utf-8').split(/\r?\n/, count);
  } catch {
    return [];
  }
}

/** Is `name` an executable file on PATH? */
function onPath(name: string): boolean {
  const dirs = (process.env.PATH ?? '').split(path.delimiter).filter(Boolean);
  return dirs.some((d) => {
    try {
      fs.accessSync(path.join(d, name), fs.constants.X_OK);
      return true;
    } catch {
      return false;
    }
  });
}

/**
 * The interpreter a `#!` line names, when that interpreter is not there.
 * `exec` fails with ENOENT pointing at the *shim*, so the user sees a file that
 * plainly exists refusing to run — worth naming explicitly. Returns null when
 * the line is absent (a Windows `.cmd` has none) or the interpreter resolves.
 */
function missingInterpreter(file: string): string | null {
  const [first] = firstLines(file, 1);
  if (!first?.startsWith('#!')) return null;
  const parts = first.slice(2).trim().split(/\s+/).filter(Boolean);
  const [interp, arg] = parts;
  if (!interp) return null;
  if (!fs.existsSync(interp)) return interp;
  // `#!/usr/bin/env bash` fails just as hard when `bash` is not on PATH.
  if (path.basename(interp) === 'env' && arg && !arg.startsWith('-') && !onPath(arg)) {
    return arg;
  }
  return null;
}

/** Path a compat shim execs, when that path is gone. See legacyCompatCmdBody(). */
function missingDelegate(file: string): string | null {
  for (const line of firstLines(file, 8)) {
    const m = line.match(/^"([^"]+)"\s+%\*\s*$/);
    if (m?.[1] && !fs.existsSync(m[1])) return m[1];
  }
  return null;
}

/** Statuses that mean the client gets `Failed to connect` with an empty log. */
export function isBroken(status: LauncherPathStatus): boolean {
  return status !== 'ok' && status !== 'foreign' && status !== 'unchecked';
}

export interface InstallLauncherOpts {
  dryRun?: boolean;
  force?: boolean;
}

/** True only for a shim this project wrote, so we never clobber a user's file. */
export function isOwnedShim(file: string): boolean {
  return isNativeLauncherFile(file) || hasLauncherHeader(file);
}

/**
 * Detect whether a file or its symlink target is a direct npm binary or cli.js of trace-mcp,
 * rather than the canonical launcher shim. Direct binaries bypass launcher.env and daemon proxy,
 * and break when the host Node environment changes (TRA-1266).
 */
export function isDirectTraceMcpBinary(file: string, target: string): boolean {
  if (/[/\\]trace-mcp[/\\]dist[/\\]cli\.[cm]?js$/.test(target)) return true;
  const base = path.basename(file).toLowerCase();
  if (
    base === 'trace' ||
    base === 'trace-mcp' ||
    base === 'trace.cmd' ||
    base === 'trace-mcp.cmd' ||
    base === 'trace.ps1' ||
    base === 'trace-mcp.ps1'
  ) {
    if (/[/\\]dist[/\\]cli\.[cm]?js$/.test(target)) {
      const parentPkg = path.resolve(path.dirname(target), '..', 'package.json');
      try {
        if (fs.existsSync(parentPkg)) {
          const pkg = JSON.parse(fs.readFileSync(parentPkg, 'utf-8'));
          if (pkg.name === 'trace-mcp') return true;
        }
      } catch {
        /* ignore */
      }
    }
  }
  return false;
}

/**
 * Body of the Windows compat shim. Windows symlinks need privileges the
 * installer usually lacks, so the legacy `.cmd` delegates by exec instead —
 * which tracks launcher upgrades just as a symlink would, since it resolves
 * the current shim at run time rather than copying it.
 */
export function legacyCompatCmdBody(currentLauncher: string): string {
  return [
    '@echo off',
    `REM trace-mcp-launcher v${LAUNCHER_VERSION} compat shim — do not edit by hand.`,
    'REM Delegates to the current launcher so this path tracks every upgrade.',
    `"${currentLauncher}" %*`,
    '',
  ].join('\r\n');
}

/**
 * Point `legacyPath` at `current` without ever leaving the legacy path missing.
 *
 * The old path is what a registered MCP client spawns, so it must survive a
 * failed replacement: unlinking first and then failing to create the
 * replacement would take the client's launcher away entirely — worse than the
 * stale shim we set out to fix. Both branches build the new entry beside the
 * old one and swap it in with a single rename.
 */
function writeLegacyCompat(legacyPath: string, current: string): void {
  // `.tmp.<pid>.<12 hex>`: the shape sweepOrphanTmpFiles collects
  // (src/utils/atomic-write.ts), and `bin` is one of the dirs it sweeps. A
  // process killed between the symlink and the rename leaks this file, and
  // without the hex suffix the pattern never matched it — so it sat next to the
  // launcher forever (TRA-982).
  const tmp = `${legacyPath}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
  try {
    if (IS_WINDOWS) {
      fs.writeFileSync(tmp, legacyCompatCmdBody(current), { mode: 0o755 });
    } else {
      fs.symlinkSync(current, tmp);
    }
    fs.renameSync(tmp, legacyPath);
  } catch (err) {
    try {
      fs.unlinkSync(tmp);
    } catch {
      /* nothing to clean up */
    }
    throw err;
  }
}

/**
 * Keep `~/.trace-mcp/bin/trace-mcp` (`trace-mcp.cmd` on Windows) pointing at the
 * current `~/.trace/bin/trace` shim, so a client still registered at the
 * pre-TRA-611 absolute path keeps working after the rename.
 *
 * The legacy path must *delegate*, not be a copy. A pre-rename install left a
 * real shim file there, and `installLauncher` only ever writes into the current
 * launcher dir — so a client spawning the legacy path stayed frozen on whatever
 * launcher version happened to be on disk at migration time, and no later
 * launcher fix could reach it (TRA-716). Replacing that stale file with a
 * symlink (or a delegating `.cmd` on Windows) is what makes the legacy path
 * track every future upgrade.
 *
 * Acts when either signal says a legacy path may still be registered:
 * LEGACY_MIGRATION_MARKER (a durable file left in the new home the moment the
 * rename succeeds — durable rather than the one-shot TRACE_MCP_HOME_MIGRATED
 * flag, so a failure here gets retried by every later `trace init`), or a
 * surviving `~/.trace-mcp/bin` directory, which only a pre-rename install has.
 * Without either we create nothing: a fresh install has no legacy path to
 * preserve, and inventing one would just be litter.
 */
function installLegacyBinCompat(): void {
  const legacyDir = path.join(getHomeDir(), '.trace-mcp', 'bin');
  const legacyPath = path.join(legacyDir, LEGACY_PRIMARY_DEST);
  const current = getLauncherPath();
  // When the legacy home *is* the launcher home, the real shim already lives at
  // this path; delegating it would point it at itself.
  if (path.resolve(legacyPath) === path.resolve(current)) return;
  // The legacy path lives in the real home no matter where the launcher home
  // points, so a run aimed at some other home would reach out and repoint it at
  // a directory the real machine does not use. When that home is a throwaway one
  // — our own test suite's mkdtemp, a sandboxed install probe — the symlink
  // dangles the moment it is cleaned up, and every MCP client registered at the
  // legacy path gets ENOENT with nothing in launcher.log to explain it: the shim
  // never runs, so it never logs (TRA-910). A custom TRACE_MCP_HOME means "use
  // this home"; writing into a different one is never what it asked for.
  if (path.resolve(getLauncherDir()) !== path.resolve(getHomeDir(), '.trace')) return;
  try {
    // existsSync follows the link: a symlink pointing at a target that is gone
    // is the one state that actually breaks clients, so it must not be mistaken
    // for a healthy delegation and skipped (TRA-910).
    if (isSymlink(legacyPath) && fs.existsSync(legacyPath)) {
      // "Healthy" is not "delegating": a relative link left by the pre-TRA-611
      // layout (`trace-mcp -> trace`, resolving to the legacy copy next to it)
      // is healthy but freezes legacy-path clients on whatever shim version the
      // legacy dir holds — every later launcher fix misses them (TRA-1964,
      // observed live). Only a link that resolves to the current launcher
      // counts as already delegating; anything else falls through to the
      // ownership check and repair below.
      try {
        if (fs.realpathSync(legacyPath) === fs.realpathSync(current)) return;
      } catch {
        /* unresolvable mid-race — fall through and repair below */
      }
    }
    const exists = fs.existsSync(legacyPath);
    if (
      !exists &&
      !fs.existsSync(legacyDir) &&
      !fs.existsSync(path.join(TRACE_MCP_HOME, LEGACY_MIGRATION_MARKER))
    ) {
      return;
    }
    // Anything we did not write is the user's own wrapper — leave it alone.
    // A dangling symlink has no content to sniff, so it cannot be checked for
    // ownership and is always repaired. That is the intended trade: a broken
    // link at this exact path spawns nothing for anyone, so there is no working
    // setup left to protect.
    if (exists && !isOwnedShim(legacyPath)) return;
    ensureDir(legacyDir);
    writeLegacyCompat(legacyPath, current);
  } catch {
    /* best-effort — the durable signals mean the next `trace init` retries,
       and the legacy path is left exactly as it was found */
  }
}

/**
 * Install the shim script at $TRACE_MCP_HOME/bin/trace-mcp, skipping if the
 * installed version matches the shipped one (unless force=true).
 * Does NOT write launcher.env — call writeLauncherConfig() separately with
 * the current process's node + cli paths.
 */
/**
 * Install the native `trace-mcp-launcher` binary at the canonical path and
 * record its ownership sidecar. Upgrades over any launcher we own (including
 * the v0.6.16 shell shim) and refuses to replace a user's foreign file.
 */
function installNativeLauncher(src: string, opts: InstallLauncherOpts): InitStepResult {
  const dest = getLauncherPath();
  const dryRun = !!opts.dryRun;
  const binDir = path.dirname(dest);
  const binaryDest = IS_WINDOWS ? path.join(binDir, 'trace-mcp-launcher.exe') : dest;

  const current =
    readLauncherOwnership()?.version === NATIVE_LAUNCHER_VERSION &&
    isNativeLauncherFile(dest) &&
    !isBroken(checkLauncherFile(dest).status);
  if (current && !opts.force) {
    if (!dryRun) installLegacyBinCompat();
    return {
      target: dest,
      action: 'already_configured',
      detail: `launcher v${NATIVE_LAUNCHER_VERSION} (native)`,
    };
  }

  if (fs.existsSync(dest) && !isOwnedShim(dest)) {
    return {
      target: dest,
      action: 'skipped',
      detail: `Refusing to replace unowned launcher at ${dest}`,
    };
  }

  const installedVersion = readInstalledLauncherVersion();
  if (dryRun) {
    return {
      target: dest,
      action: installedVersion ? 'updated' : 'created',
      detail: installedVersion
        ? `Would upgrade launcher v${installedVersion} → v${NATIVE_LAUNCHER_VERSION} (native)`
        : `Would install native launcher v${NATIVE_LAUNCHER_VERSION}`,
    };
  }

  ensureDir(binDir);
  const tmp = `${binaryDest}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
  try {
    fs.copyFileSync(src, tmp);
    if (!IS_WINDOWS) fs.chmodSync(tmp, 0o755);
    fs.renameSync(tmp, binaryDest);
    if (IS_WINDOWS) {
      atomicWriteString(dest, nativeCompatCmdBody(binaryDest), {
        mode: 0o755,
        rejectSymlinks: true,
      });
    }
    writeLauncherOwnership(binaryDest);
    installLegacyBinCompat();
  } catch (err) {
    try {
      fs.unlinkSync(tmp);
    } catch {
      /* nothing to clean up */
    }
    throw err;
  }

  return {
    target: dest,
    action: installedVersion ? 'updated' : 'created',
    detail: installedVersion
      ? `Upgraded launcher v${installedVersion} → v${NATIVE_LAUNCHER_VERSION} (native)`
      : `Installed native launcher v${NATIVE_LAUNCHER_VERSION}`,
  };
}

function installShimLauncher(opts: InstallLauncherOpts): InitStepResult {
  const dest = getLauncherPath();
  const dryRun = !!opts.dryRun;

  const installedVersion = readInstalledLauncherVersion();
  // A shim whose header reads current can still be unspawnable — most often it
  // lost its execute bit — and version alone would skip right past it, leaving
  // every client failing with a launcher.log that never got written (TRA-913).
  const isCurrent =
    installedVersion === LAUNCHER_VERSION && !isBroken(checkLauncherFile(dest).status);

  if (isCurrent && !opts.force) {
    // The shim in the current home is up to date, but the legacy compat path is
    // a separate file that may still hold a stale pre-rename shim — and this is
    // the branch an ordinary `trace upgrade` takes, so skipping the repair here
    // would leave every affected client unfixed (TRA-716).
    if (!dryRun) installLegacyBinCompat();
    return {
      target: dest,
      action: 'already_configured',
      detail: `launcher v${LAUNCHER_VERSION}`,
    };
  }

  if (dryRun) {
    return {
      target: dest,
      action: installedVersion ? 'updated' : 'created',
      detail: installedVersion
        ? `Would upgrade launcher v${installedVersion} → v${LAUNCHER_VERSION}`
        : `Would install launcher v${LAUNCHER_VERSION}`,
    };
  }

  const binDir = path.dirname(dest);
  ensureDir(binDir);
  // Install every artifact (on Windows: .cmd shim + .ps1 helper) atomically.
  for (const a of ARTIFACTS) {
    const src = findLauncherSource(a.src);
    const artifactDest = path.join(binDir, a.dest);
    // Prepend a UTF-8 BOM for .ps1 artifacts so Windows PowerShell 5.1 decodes
    // them as UTF-8 regardless of the machine's system codepage (cp1251 etc.).
    const content = withPs1Bom(artifactDest, fs.readFileSync(src));
    atomicWriteString(artifactDest, content.toString('utf-8'), {
      mode: a.mode,
      rejectSymlinks: true,
      trailingNewline: false,
    });
    if (!IS_WINDOWS) {
      try {
        fs.chmodSync(artifactDest, a.mode);
      } catch {
        /* best-effort */
      }
    }
  }

  installLegacyBinCompat();

  return {
    target: dest,
    action: installedVersion ? 'updated' : 'created',
    detail: installedVersion
      ? `Upgraded launcher v${installedVersion} → v${LAUNCHER_VERSION}`
      : `Installed launcher v${LAUNCHER_VERSION}`,
  };
}

/**
 * Resolve the absolute path to the dist/cli.js currently running (the one
 * the user invoked via `trace-mcp init`). Used to write launcher.env.
 */
export function resolveCurrentCliPath(): string {
  // process.argv[1] is the script being executed. npm's bin symlink resolves
  // to the real dist/cli.js target under normal installs. For `npm link` in
  // dev, it's the repo's dist/cli.js. Either way, it's an absolute file path.
  const argv1 = process.argv[1];
  if (!argv1 || !path.isAbsolute(argv1)) {
    throw new Error('Cannot determine trace-mcp CLI path from process.argv[1]');
  }
  // Resolve symlink to the concrete file so upgrades don't leave dangling config.
  try {
    return fs.realpathSync(argv1);
  } catch {
    return argv1;
  }
}

/**
 * Install the stable launcher at the canonical path. Uses the native
 * `trace-mcp-launcher` when it ships beside this CLI / under
 * `TRACE_MCP_LAUNCHER_BIN`; otherwise installs the shell/PowerShell shim.
 */
export function installLauncher(opts: InstallLauncherOpts): InitStepResult {
  const nativeSrc = findNativeLauncherSource();
  if (nativeSrc) return installNativeLauncher(nativeSrc, opts);
  return installShimLauncher(opts);
}

/**
 * Convenience: install launcher + write config in one call. Used by `trace-mcp init`.
 */
export function setupLauncher(
  opts: InstallLauncherOpts & { pkgVersion: string },
): InitStepResult[] {
  if (!opts.dryRun && isEphemeralInstallPath(resolveCurrentCliPath())) {
    const existing = readLauncherConfig();
    if (!existing.cli || isEphemeralInstallPath(existing.cli)) {
      throw new Error(
        'Cannot configure MCP clients from an ephemeral package cache; run npm install -g trace-mcp, then trace init',
      );
    }
  }
  const steps: InitStepResult[] = [];
  steps.push(installLauncher(opts));

  if (opts.dryRun) {
    steps.push({
      target: getLauncherConfigPath(),
      action: 'skipped',
      detail: 'Would write launcher.env with current node + cli paths',
    });
    return steps;
  }

  try {
    const cfg: LauncherConfig = {
      node: process.execPath,
      cli: resolveCurrentCliPath(),
      version: opts.pkgVersion,
    };
    // Preserve the engine selection / Rust keys written by the engine-aware
    // postinstall or desktop app. `trace init` owns the node + cli pointer,
    // not the engine preference.
    const preserved = readLauncherConfig();
    if (preserved.engine) cfg.engine = preserved.engine;
    if (preserved.rustCli) cfg.rustCli = preserved.rustCli;
    if (preserved.rustVersion) cfg.rustVersion = preserved.rustVersion;
    const nativeInstalled =
      readLauncherOwnership()?.version === NATIVE_LAUNCHER_VERSION &&
      isNativeLauncherFile(getLauncherPath());
    if (nativeInstalled) cfg.launcherVersion = NATIVE_LAUNCHER_VERSION;
    else if (preserved.launcherVersion) cfg.launcherVersion = preserved.launcherVersion;
    // `init` can be invoked from pnpm dlx or npx even though postinstall
    // refuses to adopt those caches. Never replace a durable launcher pair
    // with a one-shot extract that a cache cleanup may remove.
    if (isEphemeralInstallPath(cfg.cli)) {
      steps.push({
        target: getLauncherConfigPath(),
        action: 'skipped',
        detail: 'Cannot pin launcher.env to an ephemeral package cache',
      });
      return steps;
    }
    recordPkgRoot(cfg.cli);
    const existing = preserved;
    // TRA-3165: `trace-mcp init`/`trace-mcp upgrade` can run from any binary
    // on PATH — an old global install under a different Node version manager,
    // a leftover npx/pnpm-dlx-resolved copy, or the desktop app's bundled CLI —
    // not necessarily the one that last configured the control plane. Unlike
    // the npm postinstall hook (TRA-1963) and the auto-updater (TRA-2903),
    // this path had no guard at all: it would silently repoint launcher.env at
    // an older CLI/version, downgrading the shim every MCP client and the
    // daemon's own plist resolve through. `0.0.0-dev` is exempt — a developer
    // deliberately pointing the shim at their own checkout is not a downgrade.
    if (
      existing.version &&
      cfg.version !== '0.0.0-dev' &&
      semverGt(existing.version, cfg.version)
    ) {
      steps.push({
        target: getLauncherConfigPath(),
        action: 'skipped',
        detail: `Refusing to downgrade launcher.env ${existing.version} -> ${cfg.version} (TRA-3165)`,
      });
      return steps;
    }
    const unchanged =
      existing.node === cfg.node &&
      existing.cli === cfg.cli &&
      existing.version === cfg.version &&
      existing.engine === cfg.engine &&
      existing.rustCli === cfg.rustCli &&
      existing.rustVersion === cfg.rustVersion &&
      existing.launcherVersion === cfg.launcherVersion;
    if (unchanged && !opts.force) {
      steps.push({
        target: getLauncherConfigPath(),
        action: 'already_configured',
        detail: `node=${cfg.node}`,
      });
    } else {
      writeLauncherConfig(cfg);
      steps.push({
        target: getLauncherConfigPath(),
        action: existing.node ? 'updated' : 'created',
        detail: `node=${cfg.node}`,
      });
    }
  } catch (err) {
    steps.push({
      target: getLauncherConfigPath(),
      action: 'skipped',
      detail: `Failed to write launcher.env: ${(err as Error).message}`,
    });
  }

  return steps;
}
