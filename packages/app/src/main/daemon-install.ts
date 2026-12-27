/**
 * The app installs and repairs its own daemon (TRA-438).
 *
 * Until now the whole control plane — `~/.trace-mcp/launcher.env`, the
 * launcher shim, the LaunchAgent — was written by the npm package's
 * postinstall (`scripts/postinstall-control-plane.mjs`). Someone who installs
 * the DMG never runs npm, so they got none of it and met an empty dashboard
 * with a Start button that could not work: there was nothing to start.
 *
 * The app ships the server (`packages/app/scripts/stage-server.mjs` stages it
 * into `Contents/Resources/server`) and runs it through its own binary with
 * `ELECTRON_RUN_AS_NODE=1`, so a machine with no Node on it still gets a
 * daemon. This module is what puts it in place, on first launch and after
 * every version change.
 *
 * Two rules shape everything here:
 *
 *  - **Idempotent.** Running it twice changes nothing the second time. Every
 *    write is guarded by a read of what is already there.
 *  - **Adopt, never duplicate.** An npm-installed machine already has a
 *    working control plane. We reuse the same paths and the same LaunchAgent
 *    label, so there is only ever one agent, and we leave a current npm
 *    install pointing at itself — see `decideTakeover`.
 */

import {
  execFile,
  execFileSync,
  type ExecFileException,
  type ExecFileOptions,
} from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import {
  DEFAULT_DAEMON_PORT,
  generatePlist,
  PLIST_LABEL,
  PLIST_MARKER,
} from './daemon-plist';

export { generatePlist, PLIST_LABEL, PLIST_MARKER, PLIST_VERSION } from './daemon-plist';

const IS_WINDOWS = process.platform === 'win32';
const IS_MAC = process.platform === 'darwin';

import { getLauncherDir, getLauncherShimPath, getTraceDataDir, SHIM_NAMES } from './trace-home';

export { getLauncherDir };


/** The wrapper that turns our own binary back into a Node runtime. */
const RUNTIME_SHIM_NAME = IS_WINDOWS ? 'node-runtime.cmd' : 'node-runtime';

/** Native launcher version recorded in the ownership sidecar. Mirrors src/init/types.ts. */
const NATIVE_LAUNCHER_VERSION = '0.7.1';
/** Native launcher binary name staged under `server/bin/`. */
const NATIVE_LAUNCHER_NAME = IS_WINDOWS ? 'trace-mcp-launcher.exe' : 'trace-mcp-launcher';

// ── pure decision layer ──────────────────────────────────────────────

/** Numeric-dotted compare; prerelease suffixes are ignored, not ordered. */
export function compareVersions(a: string, b: string): number {
  const parse = (v: string) =>
    v
      .replace(/^v/, '')
      .split('-')[0]
      .split('.')
      .map((n) => Number.parseInt(n, 10) || 0);
  const [x, y] = [parse(a), parse(b)];
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const d = (x[i] ?? 0) - (y[i] ?? 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  return 0;
}

export interface ControlPlaneState {
  /** Path to the server the app ships, or null when this is a dev run. */
  bundledCli: string | null;
  /** Version of the shipped server (the app's own version). */
  bundledVersion: string;
  /** TRACE_MCP_VERSION from the installed launcher.env, if any. */
  installedVersion?: string;
  /** The installed launcher.env resolves to a runtime and a cli.js that exist. */
  installedRunnable: boolean;
  /** `~/.trace-mcp/daemon.disabled` — the user's own opt-out (#202). */
  daemonDisabled?: boolean;
}

export interface TakeoverDecision {
  takeover: boolean;
  reason: string;
}

/**
 * Should the app repoint the control plane at its own bundled server?
 *
 * The one case that must answer "no" is a healthy npm install at or beyond the
 * app's version: it already works, and rewriting `launcher.env` under it would
 * be the app fighting the postinstall for the same file on every launch.
 * Everything else — nothing installed, a broken pointer, an older daemon than
 * the app (the `daemon=3.2.0 app=3.3.0` case) — is ours to repair.
 */
export function decideTakeover(s: ControlPlaneState): TakeoverDecision {
  if (!s.bundledCli) {
    return { takeover: false, reason: 'no bundled server — dev build' };
  }
  if (s.daemonDisabled) {
    return { takeover: false, reason: 'daemon disabled by opt-out' };
  }
  if (!s.installedRunnable) {
    return { takeover: true, reason: 'no working daemon installed' };
  }
  if (!s.installedVersion) {
    return { takeover: true, reason: 'installed daemon version unknown' };
  }
  if (compareVersions(s.installedVersion, s.bundledVersion) < 0) {
    return {
      takeover: true,
      reason: `installed daemon ${s.installedVersion} is older than the app ${s.bundledVersion}`,
    };
  }
  return { takeover: false, reason: `installed daemon ${s.installedVersion} is current` };
}

/** Which user-visible setup failure `message` describes, with its interpolations. */
export type DaemonSetupErrorKind = 'installFailed' | 'launchAgentFailed' | 'unresponsive' | 'notListening';

/**
 * What the renderer is told while this runs.
 *
 * `message` is the English source text (also what the log line carries);
 * `kind`/`params` let the main-process boundary in index.ts localize it for
 * the renderer. This module must NOT import `./i18n`: the root contract test
 * (src/daemon/__tests__/app-restart-policy.test.ts) imports daemon-lifecycle,
 * which imports resolveCliInvocation from here, and root typecheck/test run
 * without the app's node_modules — an `i18next` import breaks both.
 */
export type DaemonSetupState =
  | { phase: 'idle' }
  | { phase: 'installing' }
  | { phase: 'ready' }
  /* The daemon exists, holds the port and did not answer in time — busy, not
     missing (TRA-939). A different cause and a different cure from `failed`:
     nothing here needs reinstalling, so this state offers no repair button. */
  | {
      phase: 'unresponsive';
      message: string;
      kind?: DaemonSetupErrorKind;
      params?: Record<string, unknown>;
    }
  | {
      phase: 'failed';
      message: string;
      kind?: DaemonSetupErrorKind;
      params?: Record<string, unknown>;
    };

// ── filesystem layer ─────────────────────────────────────────────────

function ensureDir(dir: string): void {
  fs.mkdirSync(dir, { recursive: true });
}

/** Write only when the content differs — that is what makes this idempotent. */
function writeIfChanged(filePath: string, content: string, mode: number): boolean {
  try {
    if (fs.readFileSync(filePath, 'utf-8') === content) {
      if (!IS_WINDOWS) fs.chmodSync(filePath, mode);
      return false;
    }
  } catch {
    /* missing or unreadable — write it */
  }
  ensureDir(path.dirname(filePath));
  // `.tmp.<pid>.<12 hex>`, not an epoch: that is the shape the server's orphan
  // sweeper matches, and it sweeps both the state home and its `bin` dir. An
  // app killed between the write and the rename used to leak a file here that
  // nothing would ever collect (TRA-982).
  const tmp = `${filePath}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
  fs.writeFileSync(tmp, content, { mode });
  fs.renameSync(tmp, filePath);
  if (!IS_WINDOWS) fs.chmodSync(filePath, mode);
  return true;
}

/**
 * Point an already-registered legacy shim path at the current one, so it tracks
 * every later upgrade instead of freezing at whatever copy is on disk (TRA-1156,
 * same reasoning as src/init/launcher.ts::installLegacyBinCompat).
 *
 * Only ever *repairs* — never creates. A machine with no `bin/trace-mcp` has no
 * client registered there, and inventing one would just be litter. Windows gets
 * no symlink (it needs a privileged mode this app does not ask for); the CLI's
 * `trace init` writes a delegating `.cmd` there instead.
 */
function delegateLegacyShim(binDir: string): boolean {
  if (IS_WINDOWS) return false;
  const [current, legacy] = SHIM_NAMES;
  const legacyPath = path.join(binDir, legacy);
  let st: fs.Stats;
  try {
    st = fs.lstatSync(legacyPath);
  } catch {
    return false; // nothing registered there
  }
  // A symlink that still resolves is already delegating. A dangling one is the
  // single state that spawns nothing at all, so it is repaired.
  if (st.isSymbolicLink() && fs.existsSync(legacyPath)) return false;
  if (!st.isSymbolicLink() && !isOwnedShim(legacyPath)) return false; // user's own wrapper
  const tmp = `${legacyPath}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
  try {
    fs.symlinkSync(current, tmp);
    fs.renameSync(tmp, legacyPath);
    return true;
  } catch {
    try {
      fs.unlinkSync(tmp);
    } catch {
      /* nothing to clean up */
    }
    return false;
  }
}

/** Header line every shim we ship carries. Mirrors src/init/launcher.ts. */
const LAUNCHER_HEADER_RE = /trace-mcp-launcher v[0-9]+\.[0-9]+\.[0-9]+/;

/** `os-arch` label recorded in the sidecar (matches Rust `target_label`). */
function nativeTargetLabel(): string {
  const arch = process.arch === 'arm64' ? 'arm64' : process.arch === 'x64' ? 'x64' : 'unknown';
  const os = IS_WINDOWS ? 'win32' : IS_MAC ? 'darwin' : process.platform === 'linux' ? 'linux' : 'other';
  return `${os}-${arch}`;
}

function sha256HexFile(file: string): string {
  return createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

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

/**
 * True when `file` is the native launcher binary, or (on Windows) the
 * canonical `trace.cmd` delegator beside a `trace-mcp-launcher.exe` matching
 * the ownership sidecar. Other files never borrow the exe's hash.
 */
function isNativeLauncherFile(file: string): boolean {
  try {
    const dir = path.dirname(file);
    const sidecar = JSON.parse(
      fs.readFileSync(path.join(dir, '.trace-mcp-launcher.json'), 'utf-8'),
    );
    if (sidecar?.kind !== 'trace-mcp-launcher' || typeof sidecar.sha256 !== 'string') {
      return false;
    }
    try {
      if (sha256HexFile(file) === sidecar.sha256) return true;
    } catch {
      /* unreadable/missing — not the native binary */
    }
    if (IS_WINDOWS) {
      const canonical = path.join(getLauncherDir(), 'bin', SHIM_NAMES[0]);
      if (!samePath(file, canonical) || !hasLauncherHeader(file)) return false;
      return sha256HexFile(path.join(dir, 'trace-mcp-launcher.exe')) === sidecar.sha256;
    }
    return false;
  } catch {
    return false;
  }
}

function writeIfChangedBinary(dest: string, src: string, mode: number): boolean {
  const next = fs.readFileSync(src);
  try {
    if (fs.readFileSync(dest).equals(next)) {
      if (!IS_WINDOWS) fs.chmodSync(dest, mode);
      return false;
    }
  } catch {
    /* missing or unreadable — write it */
  }
  ensureDir(path.dirname(dest));
  const tmp = `${dest}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
  fs.writeFileSync(tmp, next);
  if (!IS_WINDOWS) fs.chmodSync(tmp, mode);
  fs.renameSync(tmp, dest);
  return true;
}

/**
 * Install the native `trace-mcp-launcher` from the app payload at the
 * canonical path, plus its ownership sidecar. Returns `'refused'` when a
 * foreign (unowned) file already sits at the canonical path.
 */
function installNativePayloadLauncher(
  src: string,
  binDir: string,
): 'installed' | 'current' | 'refused' {
  const dest = path.join(binDir, SHIM_NAMES[0]);
  const binaryDest = IS_WINDOWS ? path.join(binDir, 'trace-mcp-launcher.exe') : dest;
  if (fs.existsSync(dest) && !isOwnedShim(dest)) {
    return 'refused';
  }
  let changed = writeIfChangedBinary(binaryDest, src, 0o755);
  if (IS_WINDOWS) {
    const body = [
      '@echo off',
      `REM trace-mcp-launcher v${NATIVE_LAUNCHER_VERSION} compatibility shim — do not edit by hand.`,
      'REM Delegates to the native trace-mcp-launcher.exe beside this file.',
      `"${binaryDest}" %*`,
      '',
    ].join('\r\n');
    changed = writeIfChanged(dest, body, 0o755) || changed;
  }
  const digest = sha256HexFile(binaryDest);
  const sidecarPath = path.join(binDir, '.trace-mcp-launcher.json');
  let currentSidecar: { sha256?: string; version?: string; target?: string } | null = null;
  try {
    currentSidecar = JSON.parse(fs.readFileSync(sidecarPath, 'utf-8'));
  } catch {
    /* missing or malformed — rewrite */
  }
  if (
    currentSidecar?.sha256 !== digest ||
    currentSidecar?.version !== NATIVE_LAUNCHER_VERSION ||
    currentSidecar?.target !== nativeTargetLabel()
  ) {
    const sidecar = {
      schema: 1,
      kind: 'trace-mcp-launcher',
      version: NATIVE_LAUNCHER_VERSION,
      target: nativeTargetLabel(),
      sha256: digest,
      installedAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
    };
    ensureDir(binDir);
    const tmp = `${sidecarPath}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
    fs.writeFileSync(tmp, `${JSON.stringify(sidecar, null, 2)}\n`, { mode: 0o600 });
    fs.renameSync(tmp, sidecarPath);
    changed = true;
  }
  return changed ? 'installed' : 'current';
}

/**
 * Bounded read, like the original in src/init/launcher.ts. `ensureDaemonInstalled`
 * runs on every app launch, so whatever a user has parked at this path must not
 * be loaded whole to answer a question about its first line.
 */
function isOwnedShim(file: string): boolean {
  if (isNativeLauncherFile(file)) return true;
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

function isExecutable(p: string | undefined): boolean {
  if (!p) return false;
  try {
    const st = fs.statSync(p);
    return st.isFile() && (IS_WINDOWS || (st.mode & 0o111) !== 0);
  } catch {
    return false;
  }
}

function isFile(p: string | undefined): boolean {
  if (!p) return false;
  try {
    return fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

/** Parse launcher.env with the same rules the shim uses. */
export function readLauncherEnv(dir = getLauncherDir()): {
  node?: string;
  cli?: string;
  version?: string;
  /** Persisted engine value (TRACE_MCP_ENGINE, then TRACE_ENGINE), if any. */
  engine?: string;
} {
  const out: { node?: string; cli?: string; version?: string; engine?: string } = {};
  let content: string;
  try {
    content = fs.readFileSync(path.join(dir, 'launcher.env'), 'utf-8');
  } catch {
    return out;
  }
  let engineMcp: string | undefined;
  let engineShort: string | undefined;
  for (const raw of content.split('\n')) {
    const line = raw.trimStart();
    if (!line || line.startsWith('#')) continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    const key = line.slice(0, eq).trim();
    let value = line.slice(eq + 1).trim();
    if (value.startsWith('"') && value.endsWith('"') && value.length >= 2) {
      value = value.slice(1, -1);
    }
    // Both spellings: a launcher.env written by a CLI that has taken the
    // TRACE_* rename (TRA-610) has to stay readable by an app that predates it,
    // and vice versa. Reading is where tolerance is free; writing still emits
    // the legacy keys, below, because the installed shim reads those.
    if (key === 'TRACE_NODE' || key === 'TRACE_MCP_NODE') out.node = value;
    else if (key === 'TRACE_CLI' || key === 'TRACE_MCP_CLI') out.cli = value;
    else if (key === 'TRACE_VERSION' || key === 'TRACE_MCP_VERSION') out.version = value;
    else if (key === 'TRACE_MCP_ENGINE') engineMcp = value.trim();
    else if (key === 'TRACE_ENGINE') engineShort = value.trim();
  }
  const engine = engineMcp || engineShort;
  if (engine) out.engine = engine;
  return out;
}

/**
 * The command the app should shell out to. A machine that only ever installed
 * the DMG has nothing on PATH — the shim this module wrote is the only one
 * there is — so a bare bin name fails with ENOENT and every client the setup
 * wizard tries to connect silently does nothing.
 *
 * The shim's own name is whichever one is installed (`trace` after TRA-610,
 * `trace-mcp` before it); the PATH fallback stays on the legacy name, which the
 * package ships as an alias and which therefore resolves on both sides of the
 * rename. An explicit TRACE_BIN / TRACE_MCP_BIN wins over both.
 */
export function resolveCliCommand(dir = getLauncherDir()): string {
  const override = process.env.TRACE_BIN?.trim() || process.env.TRACE_MCP_BIN?.trim();
  if (override && isExecutable(override)) return override;
  const shim = getLauncherShimPath(dir);
  return isExecutable(shim) ? shim : SHIM_NAMES[SHIM_NAMES.length - 1];
}

/** How to spawn the CLI with no shell: `execFile(file, [...prefixArgs, ...argv])`. */
export interface CliInvocation {
  file: string;
  prefixArgs: string[];
  /** Environment the runner needs, merged over `process.env` by `execCli`. */
  env?: Record<string, string>;
}

/**
 * The shim `resolveCliCommand` returns is a `.cmd` on Windows, and Node cannot
 * launch a `.bat`/`.cmd` at all without a shell — see
 * https://nodejs.org/api/child_process.html#spawning-bat-and-cmd-files-on-windows.
 * Every no-shell `execFile` against it therefore failed, which is why the MCP
 * clients screen could not read a status, Connect or Update on Windows
 * (TRA-638). The PATH fallback does not rescue it either: there is no
 * extensionless `trace-mcp` on Windows.
 *
 * `shell: true` is not the fix. The argv these callers pass carries project
 * paths; it is passed as argv precisely so that spaces and `&` in them are
 * never interpreted, and turning on a shell would reopen that.
 *
 * So run the CLI the way the shim itself runs it: a real executable with
 * `cli.js` as its first argument. `launcher.env` already records that cli.js,
 * and our own binary is a Node runtime under `ELECTRON_RUN_AS_NODE` — which is
 * the whole job of `bin/node-runtime.cmd`. The caller's argv stays argv.
 */
export function resolveCliInvocation(
  opts: { dir?: string; execPath?: string; isWindows?: boolean } = {},
): CliInvocation {
  const dir = opts.dir ?? getLauncherDir();
  const viaShim: CliInvocation = { file: resolveCliCommand(dir), prefixArgs: [] };
  if (!(opts.isWindows ?? IS_WINDOWS)) return viaShim;

  // Nothing installed to point at: fall through and let the spawn fail with
  // the same ENOENT it would have anyway, rather than inventing a path.
  const { cli } = readLauncherEnv(dir);
  if (!cli || !isFile(cli)) return viaShim;

  return {
    file: opts.execPath ?? process.execPath,
    prefixArgs: [cli],
    env: { ELECTRON_RUN_AS_NODE: '1' },
  };
}

/**
 * `execFile` against the CLI, with the Windows launcher problem solved once.
 * Callers go through here rather than `resolveCliCommand` so a fourth IPC
 * cannot quietly reintroduce the spawn that does not work.
 */
export function execCli(
  args: string[],
  options: Omit<ExecFileOptions, 'encoding'>,
  callback: (error: ExecFileException | null, stdout: string, stderr: string) => void,
): void {
  const { file, prefixArgs, env } = resolveCliInvocation();
  execFile(
    file,
    [...prefixArgs, ...args],
    {
      windowsHide: true,
      ...options,
      encoding: 'utf-8',
      env: { ...process.env, ...options.env, ...env },
    },
    callback,
  );
}

/**
 * Where the staged server lives inside the packaged app, or null when running
 * from a checkout (`pnpm dev:electron`), where the developer's own npm install
 * owns the control plane and this module must keep its hands off.
 */
export function bundledServerDir(
  // `process.resourcesPath` is Electron's, and since daemon-lifecycle.ts reaches
  // this module for `resolveCliInvocation`, the root tsconfig compiles this file
  // too (src/daemon/__tests__ imports daemon-lifecycle) — with plain Node types.
  resourcesPath = (process as NodeJS.Process & { resourcesPath?: string }).resourcesPath,
): string | null {
  if (!resourcesPath) return null;
  const dir = path.join(resourcesPath, 'server');
  return isFile(path.join(dir, 'dist', 'cli.js')) ? dir : null;
}

/**
 * A one-line runtime wrapper, because the launcher shim execs
 * `$TRACE_MCP_NODE "$TRACE_MCP_CLI"` with no environment of its own and
 * Electron only behaves as Node when `ELECTRON_RUN_AS_NODE` is set. Writing
 * the wrapper here rather than teaching the shim about Electron keeps the shim
 * (which MCP clients also invoke) free of app-specific knowledge.
 */
export function runtimeShimContent(execPath: string): string {
  if (IS_WINDOWS) {
    return [
      '@echo off',
      'rem Managed by the trace-mcp app (TRA-438) — do not edit by hand.',
      'set ELECTRON_RUN_AS_NODE=1',
      `"${execPath}" %*`,
      '',
    ].join('\r\n');
  }
  return [
    '#!/bin/bash',
    '# Managed by the trace-mcp app (TRA-438) — do not edit by hand.',
    '# Runs the app binary as a plain Node runtime so the daemon needs no',
    '# Node installed on the machine.',
    'export ELECTRON_RUN_AS_NODE=1',
    `exec "${execPath}" "$@"`,
    '',
  ].join('\n');
}

export interface LauncherEnvExtras {
  engine?: string;
  rustCli?: string;
  rustVersion?: string;
  launcherVersion?: string;
}

export function launcherEnvContent(
  nodePath: string,
  cliPath: string,
  version: string,
  extras: LauncherEnvExtras = {},
): string {
  const quote = (v: string) => {
    if (v.includes('"')) throw new Error(`launcher config value contains a double quote: ${v}`);
    return `"${v}"`;
  };
  const cli = cliPath.replaceAll('\\', '/');
  const lines = [
    '# Managed by the trace-mcp app — do not edit by hand.',
    '# Rewritten whenever the app installs or repairs its bundled daemon.',
    '#',
    // Both key families, because this file and the shim that reads it are
    // versioned independently: the app takes over an existing install and
    // rewrites launcher.env wholesale, while `init` owns the shim. Once
    // TRA-610 renames the shim to read TRACE_*, an app that still wrote only
    // TRACE_MCP_* would erase the keys the newly-selected `trace` shim needs —
    // launchd would then start a shim with no Node and no CLI to exec. A shim
    // ignores keys it does not know, so writing both costs three lines and
    // removes the ordering dependency between the two releases entirely.
    `TRACE_NODE=${quote(nodePath)}`,
    `TRACE_CLI=${quote(cli)}`,
    `TRACE_VERSION=${quote(version)}`,
    `TRACE_MCP_NODE=${quote(nodePath)}`,
    `TRACE_MCP_CLI=${quote(cli)}`,
    `TRACE_MCP_VERSION=${quote(version)}`,
  ];
  // Additive engine keys are written only when the payload actually shipped
  // the native launcher (and its Rust engine); a payload without them keeps
  // the legacy TS-only file byte-for-byte.
  if (extras.engine) lines.push(`TRACE_MCP_ENGINE=${quote(extras.engine)}`);
  if (extras.rustCli) lines.push(`TRACE_MCP_RUST_CLI=${quote(extras.rustCli.replaceAll('\\', '/'))}`);
  if (extras.rustVersion) lines.push(`TRACE_MCP_RUST_VERSION=${quote(extras.rustVersion)}`);
  if (extras.launcherVersion) {
    lines.push(`TRACE_MCP_LAUNCHER_VERSION=${quote(extras.launcherVersion)}`);
  }
  lines.push('');
  return lines.join('\n');
}

// ── cross-surface spawn lock (TRA-1607) ──────────────────────────────

/**
 * The same lock `src/daemon/lifecycle.ts::acquireSpawnLock` holds, reimplemented
 * here because the Electron main bundle compiles standalone and cannot import
 * from src/. Same file (`<home>/daemon-spawn.lock`), same format
 * (`<pid>\n[<token>\n]` — the CLI writes a start-token second line; this side
 * writes pid-only, which the CLI accepts as liveness-only), same stale rule
 * (holder dead, or file older than 30 s). Keep all three in sync.
 */
export const SPAWN_LOCK_NAME = 'daemon-spawn.lock';
export const SPAWN_LOCK_STALE_MS = 30_000;

function spawnLockPath(home: string): string {
  return path.join(home, SPAWN_LOCK_NAME);
}

function spawnLockHolderPid(home: string): number | null {
  try {
    const first = fs
      .readFileSync(spawnLockPath(home), 'utf-8')
      .split(/\r?\n/)[0]
      ?.trim();
    const pid = first ? parseInt(first, 10) : NaN;
    return Number.isInteger(pid) && pid > 0 ? pid : null;
  } catch {
    return null;
  }
}

function isPidAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/**
 * Take the spawn lock. True when acquired (or when a stale lock was
 * reclaimed); false when another live process is currently installing.
 * Caller MUST call releaseSpawnLock() when done. Never throws.
 */
export function acquireSpawnLock(home: string = getLauncherDir()): boolean {
  try {
    if (!fs.existsSync(home)) fs.mkdirSync(home, { recursive: true });
  } catch {
    return false;
  }
  const lockFile = spawnLockPath(home);
  try {
    const fd = fs.openSync(lockFile, 'wx');
    fs.writeSync(fd, `${process.pid}\n`);
    fs.closeSync(fd);
    return true;
  } catch {
    /* held — examine below */
  }
  try {
    const stat = fs.statSync(lockFile);
    const holder = spawnLockHolderPid(home);
    const stale = Date.now() - stat.mtimeMs > SPAWN_LOCK_STALE_MS;
    const dead = holder === null || !isPidAlive(holder);
    if (!stale && !dead) return false;
    // Atomic takeover: drop the dead file, retry the O_EXCL create. A racing
    // installer that recreates it between our unlink and create wins — our
    // create then fails and we report "held".
    try {
      fs.unlinkSync(lockFile);
    } catch {
      /* already gone — fall through to the create */
    }
    try {
      const fd = fs.openSync(lockFile, 'wx');
      fs.writeSync(fd, `${process.pid}\n`);
      fs.closeSync(fd);
      return true;
    } catch {
      return false;
    }
  } catch {
    return false;
  }
}

/** Release the spawn lock, but only when it still names us. Never throws. */
export function releaseSpawnLock(home: string = getLauncherDir()): void {
  try {
    if (spawnLockHolderPid(home) === process.pid) fs.unlinkSync(spawnLockPath(home));
  } catch {
    /* noop */
  }
}

// ── launchd layer ────────────────────────────────────────────────────

function launchctl(args: string[]): { ok: boolean; stderr: string } {
  try {
    execFileSync('/bin/launchctl', args, { stdio: ['ignore', 'pipe', 'pipe'] });
    return { ok: true, stderr: '' };
  } catch (err) {
    const e = err as { stderr?: Buffer };
    return { ok: false, stderr: e.stderr?.toString() ?? '' };
  }
}

function plistPath(): string {
  return path.join(os.homedir(), 'Library', 'LaunchAgents', `${PLIST_LABEL}.plist`);
}

function canManageLaunchAgent(home: string, port: number): boolean {
  try {
    const loginHome = os.userInfo().homedir;
    if (!loginHome || path.resolve(os.homedir()) !== path.resolve(loginHome)) return false;
    const current = path.join(loginHome, '.trace');
    const defaultHome = fs.existsSync(current) ? current : path.join(loginHome, '.trace-mcp');
    return (
      port === DEFAULT_DAEMON_PORT &&
      Number(process.env.TRACE_MCP_DAEMON_PORT || DEFAULT_DAEMON_PORT) === DEFAULT_DAEMON_PORT &&
      process.env.TRACE_MCP_NO_DAEMON !== '1' &&
      path.resolve(home) === defaultHome &&
      path.resolve(getTraceDataDir()) === defaultHome
    );
  } catch {
    return false;
  }
}

/**
 * Is something already listening on this port?
 *
 * Asked by binding, not by connecting: a wedged daemon's accept queue is full,
 * so a connect attempt sits in SYN_SENT and answers nothing — which is exactly
 * the state we are trying to name. A bind that fails with EADDRINUSE proves a
 * LISTEN socket is held without adding one more connection to the queue.
 *
 * ponytail: this holds the port for the ~1 ms of a successful bind, so a daemon
 * binding in exactly that window would see EADDRINUSE and be restarted by
 * launchd. Called twice per launch at most; if that ever shows up in the logs,
 * the upgrade path is reading the LISTEN table (`lsof`/`netstat`) instead.
 */
export function isPortHeld(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const probe = net.createServer();
    probe.once('error', (err: NodeJS.ErrnoException) => {
      // Only EADDRINUSE proves a listener. Any other bind failure (EACCES on a
      // locked-down machine) is not evidence of one, and answering "held" on it
      // would call a machine with no daemon busy.
      resolve(err.code === 'EADDRINUSE');
    });
    probe.listen({ port, host: '127.0.0.1', exclusive: true }, () => {
      probe.close(() => resolve(false));
    });
  });
}

/**
 * Poll /health until it answers or the budget runs out.
 *
 * The wait between attempts doubles (TRA-939). A fixed 500 ms poll spent the
 * whole 30 s budget opening 60 connections into an accept queue that was
 * already full — the client's retries were part of what kept it full. Backing
 * off costs nothing when the daemon is coming up in a second or two, and stops
 * the app from making a busy daemon busier.
 */
async function waitForHealth(port: number, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  let wait = 250;
  while (Date.now() < deadline) {
    const ok = await new Promise<boolean>((resolve) => {
      const req = http.get(
        // Bounded by whatever is left of the budget as well as by its own
        // ceiling: a 2 s poll started at 4.9 s of a 5 s budget otherwise runs
        // the wait 35% past the number the caller asked for.
        { host: '127.0.0.1', port, path: '/health', timeout: Math.min(2000, Math.max(1, deadline - Date.now())) },
        (res) => {
          res.resume();
          resolve(res.statusCode === 200);
        },
      );
      req.on('error', () => resolve(false));
      req.on('timeout', () => {
        req.destroy();
        resolve(false);
      });
    });
    if (ok) return true;
    await new Promise((r) => setTimeout(r, Math.min(wait, Math.max(0, deadline - Date.now()))));
    wait = Math.min(wait * 2, 4000);
  }
  return false;
}

// ── orchestration ────────────────────────────────────────────────────

export interface EnsureOptions {
  appVersion: string;
  /** The app's own binary — used as the Node runtime for the daemon. */
  execPath?: string;
  resourcesPath?: string;
  port?: number;
  /** How long to wait for /health before calling the install failed. */
  healthTimeoutMs?: number;
  /** How long to wait when the port is already held — a daemon that exists is
      not being waited for, it is being given a moment. */
  busyTimeoutMs?: number;
  log?: (message: string) => void;
  /* Seams, so the idempotence and file-layout tests can run without touching
     the machine's real LaunchAgents directory or its launchd domain. */
  launchAgentPath?: string;
  runLaunchctl?: (args: string[]) => { ok: boolean; stderr: string };
  probeHealth?: (port: number, timeoutMs: number) => Promise<boolean>;
}

export interface EnsureResult {
  state: DaemonSetupState;
  /** Whether anything on disk actually changed — false on a repeat run. */
  changed: boolean;
  reason: string;
}

/**
 * Record in daemon.log that the app is about to stop the running daemon (TRA-850).
 *
 * `bootout` on a loaded job and `kickstart -k` both SIGTERM the daemon, and the
 * app's own `log()` goes to the Electron console — from daemon.log's side the
 * stop showed up as a bare `reason: SIGTERM` with no initiator. Writes the same
 * pino-shaped NDJSON record `src/daemon/lifecycle.ts` and the postinstall
 * scripts write, so the lines read alike whoever produced them. The three
 * copies of this shape exist because the daemon, the install scripts and the
 * Electron main process share no runtime.
 *
 * Best-effort: a failed append must never break the install.
 */
function logDaemonStopAttribution(home: string, action: 'bootout' | 'kickstart', via: string): void {
  try {
    fs.appendFileSync(
      path.join(home, 'daemon.log'),
      `${JSON.stringify({
        level: 30,
        time: Date.now(),
        pid: process.pid,
        name: 'trace-mcp',
        action,
        via,
        requesterPid: process.pid,
        requesterPpid: process.ppid,
        managedBy: 'desktop-app',
        msg: `Daemon ${action} requested`,
      })}\n`,
    );
  } catch {
    /* attribution is best-effort */
  }
}

/**
 * Install or repair the daemon. Safe to call on every launch; on a machine
 * that is already set up it reads four files, writes none, and returns.
 */
export async function ensureDaemonInstalled(opts: EnsureOptions): Promise<EnsureResult> {
  const log = opts.log ?? ((m: string) => console.log(`[trace-mcp] ${m}`));
  const port = opts.port ?? DEFAULT_DAEMON_PORT;
  const execPath = opts.execPath ?? process.execPath;
  const home = getLauncherDir();
  const binDir = path.join(home, 'bin');

  // A fixture may supply its own plist and launchctl implementation.
  const simulatedLaunchAgent = opts.launchAgentPath && opts.runLaunchctl;
  if (IS_MAC && !simulatedLaunchAgent && !canManageLaunchAgent(home, port)) {
    log('daemon install: skipping launchd in an isolated daemon scope');
    return { state: { phase: 'idle' }, changed: false, reason: 'isolated daemon scope' };
  }

  const serverDir = bundledServerDir(opts.resourcesPath);
  const env = readLauncherEnv(home);
  const daemonDisabled = fs.existsSync(path.join(home, 'daemon.disabled'));
  const decision = decideTakeover({
    bundledCli: serverDir ? path.join(serverDir, 'dist', 'cli.js') : null,
    bundledVersion: opts.appVersion,
    installedVersion: env.version,
    installedRunnable: isExecutable(env.node) && isFile(env.cli),
    daemonDisabled,
  });
  log(`daemon install: ${decision.reason}`);

  // The opt-out means "do not run a daemon on this machine". Honour it before
  // touching launchd — the app is not allowed to undo it (#202).
  if (daemonDisabled) {
    return { state: { phase: 'idle' }, changed: false, reason: decision.reason };
  }

  // A dev run has no payload to install and no business rewriting the
  // developer's own npm-managed control plane.
  if (!serverDir) {
    return { state: { phase: 'idle' }, changed: false, reason: decision.reason };
  }

  let changed = false;

  if (decision.takeover && serverDir) {
    try {
      ensureDir(binDir);
      const runtimeShim = path.join(binDir, RUNTIME_SHIM_NAME);
      changed = writeIfChanged(runtimeShim, runtimeShimContent(execPath), 0o755) || changed;

      // Prefer the native launcher staged in the payload's bin/; the shell
      // shim is only the fallback when this build did not ship one. The
      // canonical name stays SHIM_NAMES[0] in both cases so npm, `init` and
      // the app all feed one file instead of two that drift apart (TRA-1156).
      const payloadLauncher = path.join(serverDir, 'bin', NATIVE_LAUNCHER_NAME);
      const payloadRustBin = path.join(serverDir, 'bin', IS_WINDOWS ? 'trace-mcp.exe' : 'trace-mcp');
      const hasPayloadLauncher =
        isFile(payloadLauncher) && fs.statSync(payloadLauncher).size > 0;
      let nativeResult: 'installed' | 'current' | 'refused' | null = null;
      if (hasPayloadLauncher) {
        nativeResult = installNativePayloadLauncher(payloadLauncher, binDir);
        if (nativeResult === 'installed') changed = true;
        if (nativeResult === 'refused') {
          log(`launcher: refusing to replace unowned launcher at ${path.join(binDir, SHIM_NAMES[0])}`);
        }
      }
      if (nativeResult === null) {
        const shimSources = IS_WINDOWS
          ? [
              ['trace-mcp-launcher.cmd', SHIM_NAMES[0]],
              ['trace-mcp-launcher.ps1', 'trace-mcp-launcher.ps1'],
            ]
          : [['trace-mcp-launcher.sh', SHIM_NAMES[0]]];
        for (const [src, dest] of shimSources) {
          const from = path.join(serverDir, 'hooks', src);
          changed = writeIfChanged(path.join(binDir, dest), fs.readFileSync(from, 'utf-8'), 0o755) || changed;
        }
      }
      // Never repoint the legacy path at a canonical launcher we refused to
      // replace; the user's foreign file must stay untouched end to end.
      if (nativeResult !== 'refused') {
        changed = delegateLegacyShim(binDir) || changed;
      }

      // Engine migration on update: a persisted explicit `ts` (user opt-out,
      // including the Settings toggle) is preserved and never auto-migrated.
      // A present-but-invalid persisted value is the documented safe ts
      // fallback too. Otherwise an older install's `auto` — or a TS-era file
      // with no engine key — converges to the canonical `rust` once the
      // payload carries a usable Rust binary. A missing binary writes no
      // engine key, so the launcher's rust default falls back to the TS
      // runtime.
      const hasPayloadRust = isFile(payloadRustBin) && fs.statSync(payloadRustBin).size > 0;
      const persisted = env.engine?.trim();
      const persistedTs =
        persisted === 'ts' ||
        (persisted !== undefined &&
          persisted !== 'rust' &&
          persisted !== 'auto');
      const extras: LauncherEnvExtras = {};
      if (persistedTs) {
        extras.engine = 'ts';
      } else if (hasPayloadRust && nativeResult !== 'refused') {
        extras.engine = 'rust';
        extras.rustCli = payloadRustBin;
        extras.rustVersion = opts.appVersion;
      }
      if (nativeResult === 'installed' || nativeResult === 'current') {
        extras.launcherVersion = NATIVE_LAUNCHER_VERSION;
      }
      changed =
        writeIfChanged(
          path.join(home, 'launcher.env'),
          launcherEnvContent(
            runtimeShim,
            path.join(serverDir, 'dist', 'cli.js'),
            opts.appVersion,
            extras,
          ),
          0o600,
        ) || changed;
    } catch (err) {
      const error = (err as Error).message;
      const message = `could not install the bundled daemon: ${error}`;
      log(message);
      return {
        state: { phase: 'failed', message, kind: 'installFailed', params: { error } },
        changed,
        reason: decision.reason,
      };
    }
  }

  if (!IS_MAC) {
    // No launchd anywhere else; `trace-mcp daemon start` owns spawning there,
    // and it now has a runtime and a cli.js to spawn.
    return { state: { phase: 'ready' }, changed, reason: decision.reason };
  }

  const uid = typeof process.getuid === 'function' ? process.getuid() : null;
  if (uid === null) return { state: { phase: 'ready' }, changed, reason: decision.reason };
  const domain = `gui/${uid}`;
  const plist = opts.launchAgentPath ?? plistPath();
  const runLaunchctl = opts.runLaunchctl ?? launchctl;
  // Whichever shim name is actually on disk: the LaunchAgent must exec a file
  // that exists, and after the TRA-610 rename that is `trace` on a machine the
  // CLI has migrated and `trace-mcp` on one it has not.
  const shimPath = getLauncherShimPath(home);
  // A refusal — or any other foreign/unowned file where the shim belongs —
  // means we have nothing of ours to supervise. Never point launchd at a
  // user's file (or bootstrap/kickstart it as `serve-http`).
  if (!isOwnedShim(shimPath)) {
    log(`daemon install: ${shimPath} is not our launcher — skipping launchd setup`);
    return { state: { phase: 'ready' }, changed, reason: decision.reason };
  }

  /* Was a daemon already answering for this port before we touched launchd?
     Asked here, not after the restart: a daemon we just kickstarted binds its
     socket in milliseconds and only becomes healthy once it has loaded its
     index, so "port held" after the restart says nothing about whether the
     wait is a cold start or a wedge. Before the restart it says exactly that. */
  const heldOnEntry = await isPortHeld(port);

  let plistCurrent = false;
  try {
    plistCurrent = fs.readFileSync(plist, 'utf-8').includes(PLIST_MARKER);
  } catch {
    /* absent */
  }

  // Single-instance with the CLI (TRA-1607): the same daemon-spawn.lock the
  // stdio auto-spawn and `daemon start`/`restart` hold. Without this, app
  // launch racing either of them restarts a daemon the other side just
  // started. launchd dedupes the supervised job itself, but the decision to
  // kickstart into another installer's window still double-restarts. When the
  // lock is held we install nothing and fall through to the health wait
  // below, which reports on the winner's daemon.
  const haveSpawnLock = acquireSpawnLock(home);
  if (!haveSpawnLock) {
    log('daemon install: spawn lock held by another process — skipping install, waiting for its daemon');
  }
  // Re-read after the guarded section: when we skipped the install above,
  // `loaded` still describes the job the winner is (re)starting.
  let loaded = false;
  try {
    if (!plistCurrent && haveSpawnLock) {
      // Boot out whatever is there before replacing the file — launchd keeps
      // serving the loaded copy otherwise.
      if (fs.existsSync(plist)) {
        logDaemonStopAttribution(home, 'bootout', 'desktop-app: plist refresh');
        runLaunchctl(['bootout', domain, plist]);
        runLaunchctl(['unload', plist]);
      }
      try {
        writeIfChanged(plist, generatePlist(shimPath, home), 0o644);
        changed = true;
      } catch (err) {
        const error = (err as Error).message;
        const message = `could not write the LaunchAgent at ${plist}: ${error}`;
        log(message);
        return {
          state: {
            phase: 'failed',
            message,
            kind: 'launchAgentFailed',
            params: { path: plist, error },
          },
          changed,
          reason: decision.reason,
        };
      }
    }

    const jobLoaded = runLaunchctl(['list', PLIST_LABEL]).ok;
    loaded = jobLoaded;
    if (!jobLoaded && haveSpawnLock) {
      runLaunchctl(['enable', `${domain}/${PLIST_LABEL}`]);
      const boot = runLaunchctl(['bootstrap', domain, plist]);
      if (!boot.ok && !/already loaded|File exists/i.test(boot.stderr)) {
        runLaunchctl(['load', '-w', plist]);
      }
    } else if (changed && haveSpawnLock) {
      // Same label, new binary underneath: restart so the running daemon is the
      // one we just installed. `-k` also resets launchd's throttle.
      logDaemonStopAttribution(home, 'kickstart', 'desktop-app: bundled daemon upgrade');
      runLaunchctl(['kickstart', '-k', `${domain}/${PLIST_LABEL}`]);
    }
  } finally {
    if (haveSpawnLock) releaseSpawnLock(home);
  }

  if (!changed && loaded) {
    return { state: { phase: 'ready' }, changed, reason: decision.reason };
  }

  /* A daemon that was already listening before we started is not being waited
     *for* — it is there, and busy. Give it a short grace period rather than the
     full cold-start budget: 30 s of "Setting up trace-mcp" on a screen whose
     data has been on disk the whole time is the defect, and the surfaces
     revalidate on their own once it answers (TRA-939). One we just started gets
     the whole 30 s, because loading an index legitimately takes that long. */
  const busy = heldOnEntry && !changed;
  const budget = busy ? (opts.busyTimeoutMs ?? 5_000) : (opts.healthTimeoutMs ?? 30_000);
  const healthy = await (opts.probeHealth ?? waitForHealth)(port, budget);
  if (healthy) {
    log('daemon install: /health responding');
    return { state: { phase: 'ready' }, changed, reason: decision.reason };
  }
  /* Ask again, always: the answer that matters is whether a daemon is holding
     the port *now*. One that came up during the wait is busy, and one that died
     during it is missing — neither is knowable from the state on entry. */
  if (await isPortHeld(port)) {
    const seconds = Math.round(budget / 1000);
    const logPath = path.join(home, 'daemon.log');
    const message = `The daemon is running and holding port ${port}, but it has not answered /health for ${seconds}s — most likely busy indexing. Nothing needs reinstalling. See ${logPath}.`;
    log(`daemon install: ${message}`);
    return {
      state: {
        phase: 'unresponsive',
        message,
        kind: 'unresponsive',
        params: { port, seconds, logPath },
      },
      changed,
      reason: decision.reason,
    };
  }
  const logPath = path.join(home, 'daemon.log');
  const message = `The daemon was installed but nothing is listening on port ${port}. See ${logPath}.`;
  log(`daemon install: ${message}`);
  return {
    state: { phase: 'failed', message, kind: 'notListening', params: { port, logPath } },
    changed,
    reason: decision.reason,
  };
}
