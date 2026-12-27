#!/usr/bin/env node

/**
 * postinstall hook for `npm install -g trace-mcp`.
 *
 * Self-heals the control plane so users don't have to run `trace init`
 * manually after each install or upgrade. Specifically:
 *
 *   1. Migrates a pre-TRA-611 ~/.trace-mcp/ to ~/.trace/, if present.
 *   2. Writes ~/.trace/launcher.env with absolute Node + dist/cli.js paths.
 *   3. Installs the launcher shim at ~/.trace/bin/trace (POSIX) or
 *      ~/.trace/bin/trace.cmd (Windows) by copying from hooks/, and preserves
 *      repoints ~/.trace-mcp/bin/trace-mcp at it as a compat symlink whenever a
 *      client may still be registered there, so an upgrade reaches that path too.
 *   4. On macOS: installs/refreshes ~/Library/LaunchAgents/com.trace-mcp.server.plist
 *      and bootstraps it with launchd. Kickstarts the service if it was
 *      already loaded so the new binary is picked up.
 *
 * Hardening:
 *   - TRACE_MCP_NO_POSTINSTALL=1 skips entirely.
 *   - Dev checkouts (.git next to package.json) and `npm link` symlinks are skipped.
 *   - TRACE_MCP_MANAGED_BY=launchd: skip (we're being run by launchd, don't recurse).
 *   - CI=true: skip launchd bootstrap (don't pollute CI machines).
 *   - Ephemeral install (agent-run sandbox under /tmp, /private/tmp,
 *     multica-task dirs, workdir checkouts, transient npx `/_npx/` caches):
 *     refuse to touch launcher.env, the shim, or launchd at all (TRA-1807,
 *     TRA-1963).
 *   - Downgrade guard (TRA-1963): a candidate older than the version backing
 *     the live daemon (per launcher.env) never adopts it — launcher.env, the
 *     shim and launchd are left untouched and the refusal is logged.
 *   - All errors swallowed and logged to ~/.trace/postinstall.log.
 *   - Daemon is NOT auto-started; only kickstarted if it was already loaded.
 *
 * Runs after preflight-native.mjs and postinstall-app.mjs in the postinstall
 * chain defined in package.json. Always exits 0.
 */

import { execFileSync, spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { logDaemonStopAttribution } from './daemon-attribution.mjs';

// MUST match src/daemon/lifecycle.ts::PLIST_VERSION — keep in sync.
// Bump there → also bump here. Tested by tests/scripts/postinstall-plist-version.test.ts.
// v3: forces regeneration of v2 plists that embedded a concrete cli.js path
// (drift between src/daemon/lifecycle.ts and this script). v3 uses the launcher
// shim everywhere so node-version swaps don't pin the daemon to a stale binary.
// v4: adds ExitTimeOut — launchd's 5s default SIGKILLed the daemon mid-cleanup
// (TRA-421), losing both the shutdown log line and the graceful DB close.
// v5 (TRA-938): adds SoftResourceLimits/NumberOfFiles — launchd's 256-fd
// default left no headroom for a daemon with several registered projects,
// so accept() started failing with EMFILE.
const PLIST_VERSION = 5;
/** Seconds launchd waits after SIGTERM before SIGKILL. Mirrors PLIST_EXIT_TIMEOUT_SEC. */
const PLIST_EXIT_TIMEOUT_SEC = 30;
/** Open-file ceiling for the daemon process. Mirrors PLIST_MAX_FILES in src/daemon/lifecycle.ts. */
const PLIST_MAX_FILES = 4096;
const PLIST_LABEL = 'com.trace-mcp.server';
const PLIST_MARKER = `trace-mcp plist v${PLIST_VERSION}`;
const DEFAULT_DAEMON_PORT = 3741;

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

// scripts/postinstall-control-plane.mjs → package root is two levels up.
const PKG_ROOT = path.resolve(__dirname, '..');

// Mirrors src/global.ts::LEGACY_MIGRATION_MARKER — MUST match (TRA-611).
const LEGACY_MIGRATION_MARKER = '.migrated-from-trace-mcp';

// Mirrors src/global.ts::migrateLegacyHomeDir — MUST match (TRA-611). A
// same-volume rename is atomic and, unlike a copy, leaves nothing stale
// behind. This script runs before the CLI itself does (postinstall fires
// immediately after `npm install`), so it has to perform the same rename
// rather than relying on src/global.ts's own migration to have happened yet.
function isSymlink(targetPath) {
  try {
    return fs.lstatSync(targetPath).isSymbolicLink();
  } catch {
    return false;
  }
}

function migrateLegacyHomeDir(target, legacy) {
  try {
    if (fs.existsSync(target)) return false;
    // A dangling symlink at `target` fails existsSync (it follows the link,
    // finds nothing) but must still block the rename — isSymlink uses lstat,
    // which doesn't follow it.
    if (isSymlink(target) || isSymlink(legacy)) return false;
    if (!fs.statSync(legacy).isDirectory()) return false;
    fs.renameSync(legacy, target);
    try {
      fs.writeFileSync(path.join(target, LEGACY_MIGRATION_MARKER), '');
    } catch {
      /* best-effort — worst case a later run just doesn't retry the symlink */
    }
    return true;
  } catch {
    return false;
  }
}

// MUST match src/global.ts::isEphemeralInstallPath (TRA-1807). Mirrored here
// as plain regexes because postinstall runs unbundled with no access to src/.
// TRA-1963 added the transient npx cache (`~/.npm/_npx/<hash>/...`): a stale
// cached extract downgraded the live daemon 3.33.0 → 3.31.5.
// TRA-2743 adds pnpm dlx: its disposable cache was observed in launcher.env.
const EPHEMERAL_INSTALL_PATTERNS = [
  /[/\\]multica_workspaces[^/\\]*[/\\][^/\\]+[/\\][^/\\]+[/\\]workdir([/\\]|$)/i,
  /[/\\]multica-task-\d+[/\\]/i,
  /[/\\]claude-\d+[/\\][^/\\]+[/\\][^/\\]+[/\\]scratchpad([/\\]|$)/i,
  /[/\\]_npx[/\\]/i,
  /[/\\]pnpm[/\\]dlx[/\\]/i,
];

/**
 * True when this postinstall itself runs from a one-shot agent-run sandbox
 * or a shared tmp root. Such an install must never adopt the live daemon:
 * overwriting launcher.env + the shim + kickstarting launchd would pin
 * :3741 to a directory that vanishes with the run (TRA-1807).
 */
function isEphemeralInstallPath(installPath) {
  const abs = path.resolve(installPath);
  if (EPHEMERAL_INSTALL_PATTERNS.some((re) => re.test(abs))) return true;
  // POSIX tmp roots on every OS (TRA-1810): on Windows path.resolve('/tmp/…')
  // yields `C:\tmp\…`, so compare on forward slashes with drive stripped.
  const normalized = abs.replace(/\\/g, '/').replace(/^[A-Za-z]:/, '');
  for (const tmpRoot of ['/tmp', '/private/tmp']) {
    if (normalized === tmpRoot || normalized.startsWith(`${tmpRoot}/`)) {
      return true;
    }
  }
  return false;
}

/**
 * TRA-2687: resolve canonical user home directory.
 * When postinstall runs inside an agent subshell or sandbox, process.env.HOME
 * (and thus os.homedir()) may point to an ephemeral agent path (e.g. .agy/3).
 * A global install must still write launcher.env and the LaunchAgent plist
 * to the real user's home directory so launchd and normal client shells use it.
 */
function resolveUserHome() {
  try {
    const userDbHome = os.userInfo().homedir;
    if (userDbHome && fs.existsSync(userDbHome)) {
      const homedir = os.homedir();
      if (homedir !== userDbHome && /[/\\]\.agy([/\\]|$)/i.test(homedir)) {
        return userDbHome;
      }
    }
  } catch {
    /* fallback to os.homedir() */
  }
  return os.homedir();
}

const TRACE_MCP_HOME = (() => {
  const override =
    process.env.TRACE_MCP_DATA_DIR || process.env.TRACE_MCP_HOME || process.env.TRACE_HOME;
  if (override && override.length > 0) {
    const expanded = override.startsWith('~')
      ? path.join(os.homedir(), override.slice(1))
      : override;
    return path.resolve(expanded);
  }
  const homedir = resolveUserHome();
  const target = path.join(homedir, '.trace');
  const legacy = path.join(homedir, '.trace-mcp');
  migrateLegacyHomeDir(target, legacy);
  return target;
})();

const LOG_PATH = path.join(TRACE_MCP_HOME, 'postinstall.log');
const LAUNCHER_DIR = path.join(TRACE_MCP_HOME, 'bin');
const LAUNCHER_ENV_PATH = path.join(TRACE_MCP_HOME, 'launcher.env');
/** Native launcher version (ownership sidecar `version`). Mirrors src/init/types.ts. */
const NATIVE_LAUNCHER_VERSION = '0.7.1';
const PKG_ROOTS_PATH = path.join(TRACE_MCP_HOME, 'pkg-roots');
/** Keep in sync with src/init/launcher.ts::MAX_PKG_ROOTS. */
const MAX_PKG_ROOTS = 10;
const DAEMON_LOG_PATH = path.join(TRACE_MCP_HOME, 'daemon.log');
// Opt-out sentinel (#202) — keep in sync with src/global.ts::DAEMON_DISABLED_PATH.
const DAEMON_DISABLED_PATH = path.join(TRACE_MCP_HOME, 'daemon.disabled');
const LAUNCHD_PLIST_PATH = path.join(
  resolveUserHome(),
  'Library',
  'LaunchAgents',
  'com.trace-mcp.server.plist',
);

const IS_WINDOWS = process.platform === 'win32';
const IS_MAC = process.platform === 'darwin';

function ensureDir(dir) {
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });
}

function log(step, result) {
  try {
    ensureDir(TRACE_MCP_HOME);
    const ts = new Date().toISOString();
    fs.appendFileSync(LOG_PATH, `[${ts}] ${step}: ${result}\n`);
    truncateLog();
  } catch {
    /* logging must never throw */
  }
}

function truncateLog() {
  // Keep last 200 lines so the log doesn't grow unbounded across many installs.
  try {
    const content = fs.readFileSync(LOG_PATH, 'utf-8');
    const lines = content.split('\n');
    if (lines.length <= 220) return;
    const trimmed = lines.slice(-200).join('\n');
    fs.writeFileSync(LOG_PATH, trimmed);
  } catch {
    /* ignore */
  }
}

function atomicWrite(filePath, content, mode) {
  ensureDir(path.dirname(filePath));
  const rand = randomBytes(6).toString('hex');
  const tmp = `${filePath}.tmp.${process.pid}.${rand}`;
  fs.writeFileSync(tmp, content, { mode });
  fs.renameSync(tmp, filePath);
}

// Mirror src/updater.ts::isDevCheckout — skip when running from a working tree
// (.git next to package.json) or when the package dir is a symlink (`npm link`).
function isDevCheckout() {
  try {
    if (fs.lstatSync(PKG_ROOT).isSymbolicLink()) return true;
    if (fs.existsSync(path.join(PKG_ROOT, '.git'))) return true;
    return false;
  } catch {
    return false;
  }
}

// Mirror src/init/launcher.ts::quoteEnvValue. The shim strips one pair of
// surrounding double-quotes and performs no expansion.
function quoteEnvValue(v) {
  if (v.includes('"')) {
    throw new Error(`launcher config value contains unsupported character ": ${v}`);
  }
  return `"${v}"`;
}

function readPackageVersion() {
  try {
    const pkg = JSON.parse(fs.readFileSync(path.join(PKG_ROOT, 'package.json'), 'utf-8'));
    return pkg.version || '0.0.0';
  } catch {
    return '0.0.0';
  }
}

// Mirror src/updater.ts::semverGt — numeric major.minor.patch, leading `v`
// and prerelease/build suffixes ignored.
function parseSemver(v) {
  return String(v)
    .replace(/[^\d.]/g, '')
    .split('.')
    .map((x) => parseInt(x, 10));
}

function semverGt(a, b) {
  const [aMaj = 0, aMin = 0, aPat = 0] = parseSemver(a);
  const [bMaj = 0, bMin = 0, bPat = 0] = parseSemver(b);
  if (aMaj !== bMaj) return aMaj > bMaj;
  if (aMin !== bMin) return aMin > bMin;
  return aPat > bPat;
}

/**
 * The version backing the live daemon right now (TRA-1963), read from the
 * launcher.env the shim resolves — i.e. the binary :3741 actually runs.
 * Falls back to that tree's package.json when the version line is missing.
 * Null on a fresh install (no launcher.env yet), where any candidate may
 * adopt the daemon.
 */
function readCurrentVersion() {
  try {
    const content = fs.readFileSync(LAUNCHER_ENV_PATH, 'utf-8');
    const m = content.match(/^TRACE_MCP_VERSION="([^"]*)"/m);
    const v = (m && m[1].trim()) || '';
    if (v) return { version: v, source: 'launcher.env' };
    const cliMatch = content.match(/^TRACE_MCP_CLI="([^"]*)"/m);
    const cliPath = cliMatch && cliMatch[1].trim();
    if (cliPath) {
      const pkgPath = path.join(path.dirname(cliPath), '..', 'package.json');
      const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf-8'));
      if (pkg.version) return { version: String(pkg.version), source: 'launcher.env cli tree' };
    }
  } catch {
    /* fresh install — no current version to protect */
  }
  return null;
}

// ── Engine-aware launcher.env / native launcher preservation (WP-K) ──────
//
// Mirrors the packaging spec §4.2/§4.5 and extends it for safe rollout:
//   - precedence stays TRACE_MCP_NO_RUST → env → persisted launcher.env →
//     default;
//   - the default is `rust`: select Rust when a usable platform binary exists
//     (optional @trace-mcp/cli-<target>, a binary staged under the package's
//     node_modules, or a bundled bin/trace-mcp), otherwise fall back to the
//     exact legacy `ts` launcher.env shape;
//   - `auto` is accepted as a compatibility alias for `rust` (same resolution)
//     and is rewritten as the canonical `rust`, so existing installs converge
//     to rust on their next install/update while explicit persisted `ts`
//     opt-outs are preserved and never auto-migrated;
//   - `auto`/`rust` append TRACE_MCP_ENGINE plus TRACE_MCP_RUST_CLI/VERSION
//     when the binary resolves, including a persisted desktop binary when
//     npm has none; missing/invalid binaries fall back to `ts`;
//   - default-rust detection also requires the executable bit on POSIX so an
//     unextracted/corrupt optional package cannot silently arm the engine;
//   - a verified native launcher (sha256 matching the ownership sidecar) is
//     preserved while an engine is active; explicit `ts` (or a ts fallback)
//     restores the shell shim.

const VALID_ENGINES = new Set(['ts', 'rust', 'auto']);
const DEFAULT_ENGINE = 'rust';

function readLauncherEnvRaw() {
  try {
    return fs.readFileSync(LAUNCHER_ENV_PATH, 'utf-8');
  } catch {
    return '';
  }
}

function engineFromRaw(raw) {
  if (!raw) return { present: false, value: null };
  const mcp = raw.match(/^TRACE_MCP_ENGINE="([^"]*)"/m);
  const short = raw.match(/^TRACE_ENGINE="([^"]*)"/m);
  const value = ((mcp && mcp[1]) || (short && short[1]) || '').trim();
  if (!value) return { present: false, value: null };
  // Present-but-invalid values keep the documented ts fallback instead of
  // falling through to the rust default (corrupt/hand-edited launcher.env).
  return { present: true, value: VALID_ENGINES.has(value) ? value : 'ts' };
}

function resolveConfiguredEngine(raw = readLauncherEnvRaw()) {
  if (process.env.TRACE_MCP_NO_RUST === '1') {
    return { engine: 'ts', source: 'TRACE_MCP_NO_RUST' };
  }
  const envValue = (process.env.TRACE_MCP_ENGINE || process.env.TRACE_ENGINE || '').trim();
  if (envValue) {
    return { engine: VALID_ENGINES.has(envValue) ? envValue : 'ts', source: 'env' };
  }
  const persisted = engineFromRaw(raw);
  if (persisted.present) return { engine: persisted.value, source: 'launcher.env' };
  return { engine: DEFAULT_ENGINE, source: 'default' };
}

function detectRustTargetLabel() {
  const arch = process.arch === 'arm64' ? 'arm64' : process.arch === 'x64' ? 'x64' : null;
  if (!arch) return null;
  if (process.platform === 'darwin') return `darwin-${arch}`;
  if (process.platform === 'win32') return arch === 'x64' ? 'win32-x64' : null;
  if (process.platform !== 'linux') return null;
  let libc = 'gnu';
  try {
    const report =
      typeof process.report?.getReport === 'function' ? process.report.getReport() : null;
    if (report?.header?.glibcVersionRuntime) {
      libc = 'gnu';
    } else if (fs.existsSync('/etc/alpine-release')) {
      libc = 'musl';
    } else if (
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

function usableRustBinary(binPath, requireExecutable) {
  try {
    const linkStat = fs.lstatSync(binPath);
    let stat = linkStat;
    if (linkStat.isSymbolicLink()) {
      // App payloads dedupe the WP-K package layout as a relative symlink to
      // the one staged binary (`server/bin/trace-mcp`); follow it, but only a
      // target that is a real non-empty file can arm the engine.
      try {
        stat = fs.statSync(binPath);
      } catch {
        return false;
      }
    }
    if (!stat.isFile() || stat.size === 0) return false;
    if (requireExecutable && !IS_WINDOWS && (stat.mode & 0o111) === 0) return false;
    return true;
  } catch {
    return false;
  }
}

function readRustPackageVersion(pkgDir, fallbackVersion) {
  try {
    const pkg = JSON.parse(fs.readFileSync(path.join(pkgDir, 'package.json'), 'utf-8'));
    if (typeof pkg.version === 'string' && pkg.version.trim()) return pkg.version.trim();
  } catch {
    /* optional package manifest missing — fall back to root version */
  }
  return fallbackVersion;
}

function resolveOptionalRustBinary(fallbackVersion, opts = {}) {
  const requireExecutable = opts.requireExecutable === true;
  const label = detectRustTargetLabel();
  if (!label) return null;
  const binName = IS_WINDOWS ? 'trace-mcp.exe' : 'trace-mcp';
  const pkgRel = path.join('@trace-mcp', `cli-${label}`);
  // 1. npm optional-dependency sibling (node_modules/@trace-mcp/cli-<label>).
  // 2. Bundled server payload: same optional-package layout inside the package.
  const packageDirs = [
    path.join(path.dirname(PKG_ROOT), pkgRel),
    path.join(PKG_ROOT, 'node_modules', pkgRel),
  ];
  for (const pkgDir of packageDirs) {
    const binPath = path.join(pkgDir, 'bin', binName);
    if (!usableRustBinary(binPath, requireExecutable)) continue;
    return {
      cliPath: binPath,
      version: readRustPackageVersion(pkgDir, fallbackVersion),
    };
  }
  // 3. Direct embedded path used by the desktop app payload (server-payload/bin).
  const directBin = path.join(PKG_ROOT, 'bin', binName);
  if (usableRustBinary(directBin, requireExecutable)) {
    return { cliPath: directBin, version: fallbackVersion };
  }
  return null;
}

function resolvePersistedRustBinary(raw) {
  const cliPath = raw.match(/^TRACE_MCP_RUST_CLI="([^"\r\n]+)"\r?$/m)?.[1];
  if (!cliPath || !path.isAbsolute(cliPath) || !usableRustBinary(cliPath, true)) return null;
  const version = raw.match(/^TRACE_MCP_RUST_VERSION="([^"\r\n]+)"\r?$/m)?.[1];
  return { cliPath, version };
}

function resolveOptionalLauncherBinary(opts = {}) {
  const requireExecutable = opts.requireExecutable === true;
  const override = (process.env.TRACE_MCP_LAUNCHER_BIN || '').trim();
  if (override && usableRustBinary(override, requireExecutable)) return override;
  const label = detectRustTargetLabel();
  if (!label) return null;
  const name = IS_WINDOWS ? 'trace-mcp-launcher.exe' : 'trace-mcp-launcher';
  const candidates = [
    path.join(path.dirname(PKG_ROOT), '@trace-mcp', `cli-${label}`, 'bin', name),
    path.join(PKG_ROOT, 'node_modules', '@trace-mcp', `cli-${label}`, 'bin', name),
    path.join(PKG_ROOT, 'bin', name),
  ];
  for (const candidate of candidates) {
    if (usableRustBinary(candidate, requireExecutable)) return candidate;
  }
  return null;
}

/** `os-arch` label matching Rust `target_label` (no libc suffix). */
function nativeTargetLabel() {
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

function resolveEngineSelection(raw = readLauncherEnvRaw(), version = readPackageVersion()) {
  const configured = resolveConfiguredEngine(raw);
  if (configured.engine === 'ts') {
    return {
      configured: 'ts',
      engine: 'ts',
      source: configured.source,
      rust: null,
      launcher: null,
      fallback: false,
    };
  }
  // Any automatic selection (`rust`, `auto`, default or persisted) is
  // conservative:
  // on POSIX it requires the executable bit so a corrupt/unextracted package
  // cannot arm an engine that then fails to exec. Persisted `rust`/`auto` are
  // held to the same rule; only an explicit env TRACE_MCP_ENGINE=rust keeps the
  // legacy WP-K "present and non-empty" contract (the launcher still validates
  // health).
  const requireExecutable = configured.engine === 'auto' || configured.source !== 'env';
  const rust =
    resolveOptionalRustBinary(version, { requireExecutable }) ??
    (configured.source === 'launcher.env' ? resolvePersistedRustBinary(raw) : null);
  if (!rust) {
    return {
      configured: configured.engine,
      engine: 'ts',
      source: configured.source,
      rust: null,
      launcher: null,
      fallback: true,
    };
  }
  const launcher = resolveOptionalLauncherBinary({ requireExecutable });
  // Write the canonical `rust` (never the legacy `auto` alias) so an install
  // that persisted `auto` before Rust became the default converges on update.
  const engine = configured.engine === 'auto' ? 'rust' : configured.engine;
  return {
    configured: configured.engine,
    engine,
    source: configured.source,
    rust,
    launcher,
    fallback: false,
  };
}

/** Header line every shim we ship carries. Mirrors src/init/launcher.ts. */
const LAUNCHER_HEADER_RE = /trace-mcp-launcher v[0-9]+\.[0-9]+\.[0-9]+/;

/** Bounded read of the first 256 bytes for our launcher header marker. */
function hasLauncherHeader(file) {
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
function samePath(a, b) {
  const na = path.resolve(a);
  const nb = path.resolve(b);
  return IS_WINDOWS ? na.toLowerCase() === nb.toLowerCase() : na === nb;
}

function isNativeOwnedLauncher(destPath) {
  try {
    const dir = path.dirname(destPath);
    const sidecarPath = path.join(dir, '.trace-mcp-launcher.json');
    const sidecar = JSON.parse(fs.readFileSync(sidecarPath, 'utf-8'));
    if (sidecar?.kind !== 'trace-mcp-launcher' || typeof sidecar.sha256 !== 'string') return false;
    const matches = (candidate) => {
      try {
        return (
          createHash('sha256').update(fs.readFileSync(candidate)).digest('hex') === sidecar.sha256
        );
      } catch {
        return false;
      }
    };
    if (matches(destPath)) return true;
    if (IS_WINDOWS) {
      // The sidecar hashes `trace-mcp-launcher.exe`; only the canonical
      // `trace.cmd` delegator beside it may borrow that hash. A foreign file
      // elsewhere (including a legacy path) is not native-owned.
      const canonical = path.join(LAUNCHER_DIR, 'trace.cmd');
      if (!samePath(destPath, canonical) || !hasLauncherHeader(destPath)) return false;
      return matches(path.join(dir, 'trace-mcp-launcher.exe'));
    }
    return false;
  } catch {
    return false;
  }
}

function writeLauncherEnv(nodePath, cliPath, version, selection) {
  // Forward slashes in launcher.env: node accepts them everywhere, and it keeps
  // the file portable instead of baking in Windows backslashes the shim then
  // has to re-escape. cliPath is passed to node as a script arg, so '/' is safe.
  const cliPathPortable = cliPath.replaceAll('\\', '/');
  const existingRaw = readLauncherEnvRaw();
  const resolved = selection ?? resolveEngineSelection(existingRaw, version);
  const lines = [
    '# Managed by trace-mcp postinstall — do not edit by hand.',
    '# Regenerated each time npm install -g trace-mcp runs.',
    `TRACE_MCP_NODE=${quoteEnvValue(nodePath)}`,
    `TRACE_MCP_CLI=${quoteEnvValue(cliPathPortable)}`,
    `TRACE_MCP_VERSION=${quoteEnvValue(version)}`,
  ];
  if (resolved.engine !== 'ts' && resolved.rust) {
    const rustPath = resolved.rust.cliPath.replaceAll('\\', '/');
    lines.push(`TRACE_MCP_ENGINE=${quoteEnvValue(resolved.engine)}`);
    lines.push(`TRACE_MCP_RUST_CLI=${quoteEnvValue(rustPath)}`);
    if (resolved.rust.version) {
      lines.push(`TRACE_MCP_RUST_VERSION=${quoteEnvValue(resolved.rust.version)}`);
    }
    if (resolved.launcher) {
      // A foreign file at the canonical path blocks the native install; don't
      // claim the launcher version for a binary this run refused to install.
      const dest = path.join(LAUNCHER_DIR, IS_WINDOWS ? 'trace.cmd' : 'trace');
      if (!(fs.existsSync(dest) && !isOwnedShim(dest))) {
        lines.push(`TRACE_MCP_LAUNCHER_VERSION=${quoteEnvValue(NATIVE_LAUNCHER_VERSION)}`);
      }
    }
    log(
      'engine',
      `${resolved.engine} selected (source=${resolved.source}) rust_cli=${rustPath} version=${resolved.rust.version ?? 'unknown'}`,
    );
  } else if (resolved.configured === 'ts' && resolved.source === 'launcher.env') {
    // A persisted ts opt-out must survive the rewrite. Dropping the key made
    // installLauncherShim re-resolve the default rust against the file we just
    // wrote (preserving a native launcher) and let the next install flip to
    // rust. Explicit env ts / NO_RUST still writes the legacy key-free shape.
    lines.push(`TRACE_MCP_ENGINE=${quoteEnvValue('ts')}`);
    log('engine', 'ts selected (source=launcher.env)');
  } else if (resolved.fallback) {
    log(
      'engine',
      `${resolved.configured} requested (source=${resolved.source}) but no usable Rust binary — falling back to ts`,
    );
  } else {
    log('engine', `ts selected (source=${resolved.source})`);
  }
  lines.push('');
  atomicWrite(LAUNCHER_ENV_PATH, lines.join('\n'), 0o600);
  recordPkgRoot(cliPath);
}

// Mirror src/init/launcher.ts::recordPkgRoot. Remembers the global
// node_modules root this install landed in, so the shim can still find
// dist/cli.js there once launcher.env goes stale. Prefixes we cannot
// enumerate — bundled runtimes, `npm config set prefix` — only become
// findable this way; the shim is not allowed to ask npm at runtime.
function recordPkgRoot(cliPath) {
  const root = path.resolve(path.dirname(cliPath), '..', '..');
  if (path.basename(root) !== 'node_modules') return;
  try {
    const existing = (fs.existsSync(PKG_ROOTS_PATH) ? fs.readFileSync(PKG_ROOTS_PATH, 'utf-8') : '')
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith('#'));
    if (existing.includes(root)) return;
    atomicWrite(PKG_ROOTS_PATH, `${[...existing, root].slice(-MAX_PKG_ROOTS).join('\n')}\n`, 0o600);
  } catch {
    /* best-effort — a missed record only costs the shim a probe */
  }
}

// Legacy (pre-TRA-611) primary shim basename — used only to install the
// `~/.trace-mcp/bin/`-legacy compat symlink, mirrors src/init/launcher.ts.
const LEGACY_PRIMARY_DEST = IS_WINDOWS ? 'trace-mcp.cmd' : 'trace-mcp';

function sha256HexFile(file) {
  return createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function atomicCopyExecutable(src, dest) {
  const rand = randomBytes(6).toString('hex');
  const tmp = `${dest}.tmp.${process.pid}.${rand}`;
  try {
    fs.copyFileSync(src, tmp);
    if (!IS_WINDOWS) fs.chmodSync(tmp, 0o755);
    fs.renameSync(tmp, dest);
  } catch (err) {
    try {
      fs.unlinkSync(tmp);
    } catch {
      /* nothing to clean up */
    }
    throw err;
  }
}

function writeLauncherSidecar(binaryPath) {
  const sidecar = {
    schema: 1,
    kind: 'trace-mcp-launcher',
    version: NATIVE_LAUNCHER_VERSION,
    target: nativeTargetLabel(),
    sha256: sha256HexFile(binaryPath),
    installedAt: new Date().toISOString().replace(/\.\d{3}Z$/, 'Z'),
  };
  const sidecarPath = path.join(LAUNCHER_DIR, '.trace-mcp-launcher.json');
  const rand = randomBytes(6).toString('hex');
  const tmp = `${sidecarPath}.tmp.${process.pid}.${rand}`;
  try {
    fs.writeFileSync(tmp, `${JSON.stringify(sidecar, null, 2)}\n`, { mode: 0o600 });
    fs.renameSync(tmp, sidecarPath);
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
 * Install the native `trace-mcp-launcher` binary at the canonical path and
 * record its ownership sidecar. Upgrades over any launcher we own (shell
 * shim or older native build); refuses to clobber a foreign file.
 */
function installNativeLauncher(src, destPath) {
  const binaryDest = IS_WINDOWS ? path.join(LAUNCHER_DIR, 'trace-mcp-launcher.exe') : destPath;
  if (fs.existsSync(destPath) && !isOwnedShim(destPath)) {
    log('shim', `refusing to replace unowned launcher at ${destPath}`);
    return false;
  }
  ensureDir(LAUNCHER_DIR);
  atomicCopyExecutable(src, binaryDest);
  if (IS_WINDOWS) {
    const body = [
      '@echo off',
      `REM trace-mcp-launcher v${NATIVE_LAUNCHER_VERSION} compatibility shim — do not edit by hand.`,
      'REM Delegates to the native trace-mcp-launcher.exe beside this file.',
      `"${binaryDest}" %*`,
      '',
    ].join('\r\n');
    const rand = randomBytes(6).toString('hex');
    const tmp = `${destPath}.tmp.${process.pid}.${rand}`;
    try {
      fs.writeFileSync(tmp, body, { mode: 0o755 });
      fs.renameSync(tmp, destPath);
    } catch (err) {
      try {
        fs.unlinkSync(tmp);
      } catch {
        /* nothing to clean up */
      }
      throw err;
    }
  }
  writeLauncherSidecar(binaryDest);
  log('shim', `installed native launcher v${NATIVE_LAUNCHER_VERSION} at ${destPath}`);
  return true;
}

function installLauncherShim(selection = resolveEngineSelection(readLauncherEnvRaw())) {
  // Windows ships .cmd + .ps1; POSIX a single bash script.
  const artifacts = IS_WINDOWS
    ? [
        { src: 'trace-mcp-launcher.cmd', dest: 'trace.cmd' },
        { src: 'trace-mcp-launcher.ps1', dest: 'trace-mcp-launcher.ps1' },
      ]
    : [{ src: 'trace-mcp-launcher.sh', dest: 'trace' }];

  ensureDir(LAUNCHER_DIR);
  const primaryDest = path.join(LAUNCHER_DIR, IS_WINDOWS ? 'trace.cmd' : 'trace');
  if (selection.engine !== 'ts' && selection.rust) {
    if (selection.launcher) {
      // Whether it installed or refused a foreign file, never fall through to
      // the shell-shim artifact loop — that would clobber the user's file.
      // The boolean tells main whether a launcher we own is in place.
      return installNativeLauncher(selection.launcher, primaryDest);
    } else if (isNativeOwnedLauncher(primaryDest)) {
      // No native binary in this package (e.g. an older platform package):
      // keep the verified native launcher already installed while active.
      log('shim', `preserving native launcher at ${primaryDest}`);
      return true;
    }
  }
  for (const a of artifacts) {
    const srcPath = path.join(PKG_ROOT, 'hooks', a.src);
    if (!fs.existsSync(srcPath)) {
      throw new Error(`missing launcher source: ${srcPath}`);
    }
    const destPath = path.join(LAUNCHER_DIR, a.dest);
    // Never clobber a verified native launcher while an engine is active;
    // `ts` (including a no-binary fallback) restores the shell shim.
    if (selection.engine !== 'ts' && selection.rust && isNativeOwnedLauncher(destPath)) {
      log('shim', `preserving native launcher at ${destPath}`);
      continue;
    }
    const content = fs.readFileSync(srcPath);
    const rand = randomBytes(6).toString('hex');
    const tmp = `${destPath}.tmp.${process.pid}.${rand}`;
    fs.writeFileSync(tmp, content, { mode: 0o755 });
    fs.renameSync(tmp, destPath);
    if (!IS_WINDOWS) fs.chmodSync(destPath, 0o755);
  }
  return true;
}

/**
 * True only for a shim this project wrote, so we never clobber a user's file.
 * Bounded read, like the original in src/init/launcher.ts: whatever sits at
 * this path is not ours to load into memory whole.
 */
function isOwnedShim(file) {
  return isNativeOwnedLauncher(file) || hasLauncherHeader(file);
}

/**
 * Preserve `~/.trace-mcp/bin/trace-mcp` as a symlink to the new
 * `~/.trace/bin/trace` shim, mirroring src/init/launcher.ts's
 * installLegacyBinCompat(). Gated on LEGACY_MIGRATION_MARKER (durable) rather
 * than TRACE_MCP_HOME_MIGRATED (true only for the one process that performed
 * the rename) so a failed symlink attempt gets retried on the next install.
 *
 * The legacy path must *delegate*, not be a copy — and this is the only
 * installer an upgrade actually runs, since `npm i -g trace-mcp` never reaches
 * `trace init` (TRA-1156). Returning early on "already present in any shape"
 * was the bug: an MCP client registered at the legacy absolute path kept
 * spawning whatever shim happened to be there — the pre-rename copy, or the one
 * the desktop app writes from its own bundled payload — and no launcher fix
 * shipped through npm could ever reach it. That is the frozen-copy outage
 * TRA-716 closed on the `trace init` path and this one still had.
 *
 * Three states are repaired: nothing there, a stale regular file we recognise
 * as ours, and a symlink whose target is gone (TRA-910 — the one state that
 * really does spawn nothing). Anything else at that path is a user's own
 * wrapper and is left alone.
 */
function installLegacyBinCompat(shimPath) {
  const legacyDir = path.join(os.homedir(), '.trace-mcp', 'bin');
  const legacyPath = path.join(legacyDir, LEGACY_PRIMARY_DEST);
  // Either durable signal that a legacy path may still be registered. The bin
  // directory matters on its own: a machine that migrated by symlinking its
  // home has no marker, yet its clients still spawn the legacy name.
  if (
    !fs.existsSync(path.join(TRACE_MCP_HOME, LEGACY_MIGRATION_MARKER)) &&
    !fs.existsSync(legacyDir)
  ) {
    return;
  }
  // No self-reference guard here, unlike the twin in src/init/launcher.ts: that
  // one compares two paths that can share a basename, this one cannot. shimPath
  // is always `trace`/`trace.cmd` and legacyPath always `trace-mcp`, so their
  // real paths coincide only once legacyPath is already a symlink to it — which
  // the healthy-symlink check below returns on anyway.
  let existing = null;
  try {
    existing = fs.lstatSync(legacyPath);
  } catch {
    /* ENOENT — proceed to create it */
  }
  if (existing) {
    // A symlink that still resolves is already delegating; a dangling one is
    // repaired. existsSync follows the link, lstat above did not.
    if (existing.isSymbolicLink() && fs.existsSync(legacyPath)) return;
    if (!existing.isSymbolicLink() && !isOwnedShim(legacyPath)) return;
  }
  try {
    ensureDir(legacyDir);
    // Build beside the old entry and swap with one rename: unlinking first and
    // then failing would take the client's launcher away entirely, which is
    // worse than the stale shim we came to replace. `.tmp.<pid>.<12 hex>` is
    // the shape the server's orphan sweeper collects (TRA-982).
    // ponytail: symlink only. Windows needs a delegating `.cmd` instead, and
    // writing one means carrying the version marker isOwnedShim looks for —
    // `trace init` already does that (src/init/launcher.ts::writeLegacyCompat),
    // so a Windows machine keeps recovering there rather than here.
    const tmp = `${legacyPath}.tmp.${process.pid}.${randomBytes(6).toString('hex')}`;
    try {
      fs.symlinkSync(shimPath, tmp);
      fs.renameSync(tmp, legacyPath);
    } catch (err) {
      try {
        fs.unlinkSync(tmp);
      } catch {
        /* nothing to clean up */
      }
      throw err;
    }
  } catch {
    /* best-effort — a legacy script can still recover via `trace init` */
  }
}

// ── macOS launchd helpers ─────────────────────────────────────────────

function runQuiet(file, args) {
  try {
    const stdout = execFileSync(file, args, { stdio: ['ignore', 'pipe', 'pipe'] });
    return { ok: true, stdout: (stdout && stdout.toString && stdout.toString()) || '', stderr: '' };
  } catch (err) {
    const out = (v) => (v && v.toString && v.toString()) || '';
    return {
      ok: false,
      stdout: out(err && err.stdout),
      stderr: out(err && err.stderr),
      // launchctl frequently fails with empty stdout AND stderr (the
      // `kickstart: failed ()` of TRA-1963) — the Error message at least
      // carries the command and exit status, so keep it as a last resort.
      message: (err && err.message) || '',
      status: (err && typeof err.status === 'number' && err.status) || null,
    };
  }
}

/**
 * One-line reason for a failed launchctl call that is never empty (TRA-1963).
 * Prefers stderr, then stdout, then the spawn error message, then the exit
 * status — so the install log always says *why* instead of `failed ()`.
 */
function describeLaunchctlFailure(result) {
  const text = ((result && result.stderr) || '').trim() || ((result && result.stdout) || '').trim();
  if (text) return text.split('\n').pop().trim();
  if (result && result.message) {
    const first = String(result.message).split('\n')[0].trim();
    if (first) return first;
  }
  if (result && typeof result.status === 'number') return `exit ${result.status}`;
  return 'unknown error';
}

function getLaunchdDomain() {
  // gui/<uid> is the correct per-user agent domain for bootstrap/kickstart.
  // Postinstall runs as the invoking user, so process.getuid() is correct.
  if (typeof process.getuid !== 'function') return null;
  return `gui/${process.getuid()}`;
}

function resolvePathEnv() {
  // launchd doesn't inherit a shell PATH, so embed it explicitly.
  // Match src/daemon/lifecycle.ts::resolvePathEnv.
  const nodeDir = path.dirname(process.execPath);
  const fallback = '/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin';
  return `${nodeDir}:${fallback}`;
}

function generatePlist(binaryPath, port) {
  // MUST mirror src/daemon/lifecycle.ts::generatePlist. The shim path is used
  // as ProgramArguments[0] so MCP clients and the menu bar app converge on
  // the same stable launcher.
  const envPath = resolvePathEnv();
  return `<?xml version="1.0" encoding="UTF-8"?>
<!-- ${PLIST_MARKER} -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>${PLIST_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${binaryPath}</string>
    <string>serve-http</string>
    <string>--port</string>
    <string>${port}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>${envPath}</string>
    <key>TRACE_MCP_MANAGED_BY</key>
    <string>launchd</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ThrottleInterval</key>
  <integer>5</integer>
  <key>ExitTimeOut</key>
  <integer>${PLIST_EXIT_TIMEOUT_SEC}</integer>
  <key>SoftResourceLimits</key>
  <dict>
    <key>NumberOfFiles</key>
    <integer>${PLIST_MAX_FILES}</integer>
  </dict>
  <key>HardResourceLimits</key>
  <dict>
    <key>NumberOfFiles</key>
    <integer>${PLIST_MAX_FILES}</integer>
  </dict>
  <key>StandardOutPath</key>
  <string>${DAEMON_LOG_PATH}</string>
  <key>StandardErrorPath</key>
  <string>${DAEMON_LOG_PATH}</string>
  <key>WorkingDirectory</key>
  <string>${TRACE_MCP_HOME}</string>
</dict>
</plist>
`;
}

function isPlistCurrent() {
  try {
    const contents = fs.readFileSync(LAUNCHD_PLIST_PATH, 'utf-8');
    return contents.includes(PLIST_MARKER);
  } catch {
    return false;
  }
}

function isPlistLoaded() {
  // `launchctl list <label>` exits 0 when loaded, non-zero otherwise.
  const result = runQuiet('/bin/launchctl', ['list', PLIST_LABEL]);
  return result.ok;
}

function bootoutPlist(domain, attribution) {
  logDaemonStopAttribution(
    DAEMON_LOG_PATH,
    'bootout',
    'postinstall-control-plane: plist refresh',
    attribution,
  );
  // Modern replacement for `launchctl unload`. Errors ignored — plist may not
  // currently be bootstrapped, which is fine.
  runQuiet('/bin/launchctl', ['bootout', domain, LAUNCHD_PLIST_PATH]);
  runQuiet('/bin/launchctl', ['unload', LAUNCHD_PLIST_PATH]);
}

function enablePlist(domain) {
  // Clear any persistent disabled state from a prior `launchctl unload -w` or
  // `launchctl disable`. Without this, bootstrap fails with "I/O error: 5".
  // Idempotent — succeeds even if the service was already enabled.
  runQuiet('/bin/launchctl', ['enable', `${domain}/${PLIST_LABEL}`]);
}

function bootstrapPlist(domain) {
  // Always enable first — a stale `disabled` entry from a prior unload -w is
  // the most common reason bootstrap fails on a clean-looking system.
  enablePlist(domain);
  const result = runQuiet('/bin/launchctl', ['bootstrap', domain, LAUNCHD_PLIST_PATH]);
  if (result.ok) return { ok: true };
  // bootstrap fails if the service is already loaded (exit 37 / "Service
  // already loaded"). That's success from our perspective.
  if (
    result.stderr.includes('already loaded') ||
    result.stderr.includes('17: File exists') ||
    result.stderr.includes('Service already loaded')
  ) {
    return { ok: true };
  }
  // Fall back to legacy `load -w` for old macOS without bootstrap.
  const legacy = runQuiet('/bin/launchctl', ['load', '-w', LAUNCHD_PLIST_PATH]);
  if (legacy.ok) return { ok: true };
  return { ok: false, error: describeLaunchctlFailure(result) };
}

function kickstartPlist(domain, attribution) {
  logDaemonStopAttribution(
    DAEMON_LOG_PATH,
    'kickstart',
    'postinstall-control-plane: pick up new binary',
    attribution,
  );
  // -k kills the running instance first and resets the throttle so the new
  // binary is picked up.
  return runQuiet('/bin/launchctl', ['kickstart', '-k', `${domain}/${PLIST_LABEL}`]);
}

/**
 * `launchctl kickstart` returns ok the moment launchd accepts the request — it
 * doesn't wait for the daemon to actually start serving. A daemon that crashes
 * on every boot (stale cli.js path, missing native binding) will still report
 * `kickstart: ok` here even as launchd burns through KeepAlive respawns. Poll
 * /health for a few seconds; if it never answers, log a clear warning so the
 * user has a breadcrumb instead of a silently-broken install.
 */
function healthCheckAfterKickstart(port) {
  const url = `http://127.0.0.1:${port}/health`;
  const deadline = Date.now() + 6000;
  while (Date.now() < deadline) {
    const result = spawnSync(
      '/usr/bin/curl',
      ['-s', '-o', '/dev/null', '-w', '%{http_code}', '--max-time', '2', url],
      { stdio: ['ignore', 'pipe', 'pipe'], encoding: 'utf-8', timeout: 3000 },
    );
    if (result.status === 0 && result.stdout && result.stdout.trim() === '200') {
      return { ok: true };
    }
    // Brief pause between probes — small loop, blocking is fine.
    spawnSync('/bin/sleep', ['0.5'], { stdio: 'ignore' });
  }
  return { ok: false };
}

function refreshLaunchAgent(launcherShimPath, attribution) {
  if (!IS_MAC) return;
  // The label belongs to the login user, even when HOME points elsewhere.
  // Check the scope before querying or changing that job or writing its plist.
  const loginHome = os.userInfo().homedir;
  if (
    !loginHome ||
    !samePath(resolveUserHome(), loginHome) ||
    !samePath(TRACE_MCP_HOME, path.join(loginHome, '.trace')) ||
    Number(process.env.TRACE_MCP_DAEMON_PORT || DEFAULT_DAEMON_PORT) !== DEFAULT_DAEMON_PORT ||
    process.env.TRACE_MCP_NO_DAEMON === '1'
  ) {
    log('launchd', 'skip (isolated daemon scope)');
    return;
  }
  if (process.env.TRACE_MCP_MANAGED_BY === 'launchd') {
    log('launchd', 'skip (running under launchd, would recurse)');
    return;
  }
  if (process.env.CI === 'true' || process.env.CI === '1') {
    log('launchd', 'skip (CI=true)');
    return;
  }
  const domain = getLaunchdDomain();
  if (!domain) {
    log('launchd', 'skip (process.getuid unavailable)');
    return;
  }

  const wasLoaded = isPlistLoaded();
  const plistExists = fs.existsSync(LAUNCHD_PLIST_PATH);
  const currentMarker = plistExists && isPlistCurrent();

  if (currentMarker && wasLoaded) {
    log('launchd', `plist v${PLIST_VERSION} already current and loaded`);
    // Even if current, kickstart so the freshly-installed binary swaps in.
    const kick = kickstartPlist(domain, attribution);
    log(
      'launchd',
      kick.ok
        ? `kickstart: ok (${attribution.currentVersion} → ${attribution.candidateVersion})`
        : `kickstart: failed (${describeLaunchctlFailure(kick)})`,
    );
    if (kick.ok) {
      const health = healthCheckAfterKickstart(DEFAULT_DAEMON_PORT);
      log(
        'launchd',
        health.ok
          ? '/health: responding'
          : `/health: unreachable after 6s — daemon may be crash-looping (check ${path.join(TRACE_MCP_HOME, 'daemon.log')})`,
      );
    }
    return;
  }

  // Need to write/refresh the plist.
  if (plistExists) bootoutPlist(domain, attribution);

  const plistContent = generatePlist(launcherShimPath, DEFAULT_DAEMON_PORT);
  try {
    ensureDir(path.dirname(LAUNCHD_PLIST_PATH));
    atomicWrite(LAUNCHD_PLIST_PATH, plistContent, 0o644);
    log('launchd', `wrote plist v${PLIST_VERSION} at ${LAUNCHD_PLIST_PATH}`);
  } catch (err) {
    log('launchd', `plist write failed: ${err.message || err}`);
    return;
  }

  // Always bootstrap. First-install case: the daemon starts immediately via
  // RunAtLoad=true (idle-monitor will self-exit in 15 min if unused). Earlier
  // we deliberately skipped bootstrap on first install, but that created an
  // UX dead end — the Electron app's restart button relies on launchd already
  // knowing the service, and users without the GUI app couldn't start the
  // daemon at all without manual `launchctl bootstrap`. See 1.38 incident.
  const boot = bootstrapPlist(domain);
  log('launchd', `bootstrap: ${boot.ok ? 'ok' : `failed (${(boot.error || '').trim()})`}`);
  // Kickstart only if the daemon was already loaded — picks up the new
  // binary. On first install bootstrap itself starts the daemon, so a
  // kickstart would be a redundant restart.
  if (boot.ok && wasLoaded) {
    const kick = kickstartPlist(domain, attribution);
    log(
      'launchd',
      kick.ok
        ? `kickstart: ok (${attribution.currentVersion} → ${attribution.candidateVersion})`
        : `kickstart: failed (${describeLaunchctlFailure(kick)})`,
    );
  }
  // Verify daemon actually came up (either via bootstrap's RunAtLoad or via
  // kickstart). `bootstrap ok` / `kickstart ok` only mean launchd accepted
  // the command; the daemon itself may crash-loop. /health probe surfaces
  // that to the install log.
  if (boot.ok) {
    const health = healthCheckAfterKickstart(DEFAULT_DAEMON_PORT);
    log(
      'launchd',
      health.ok
        ? '/health: responding'
        : `/health: unreachable after 6s — daemon may be crash-looping (check ${path.join(TRACE_MCP_HOME, 'daemon.log')})`,
    );
  }
}

// ── Main ─────────────────────────────────────────────────────────────

function main() {
  if (process.env.TRACE_MCP_NO_POSTINSTALL === '1') {
    log('start', 'skip (TRACE_MCP_NO_POSTINSTALL=1)');
    return;
  }

  if (isDevCheckout()) {
    log('start', `skip (dev checkout at ${PKG_ROOT})`);
    return;
  }

  log('start', `pkg=${PKG_ROOT} platform=${process.platform} node=${process.execPath}`);

  const nodePath = process.execPath;
  const cliPath = path.join(PKG_ROOT, 'dist', 'cli.js');
  if (!fs.existsSync(cliPath)) {
    log('paths', `dist/cli.js missing at ${cliPath} — aborting (likely npm install before build)`);
    return;
  }
  // TRA-1807: a postinstall running from an agent-run sandbox must not adopt
  // the live daemon. Rewriting launcher.env + the shim and kickstarting
  // launchd from here pins :3741 to a directory that dies with the run,
  // leaving parsing + the extract pool permanently broken. Refuse loudly
  // (into postinstall.log) and leave the current daemon untouched.
  if (isEphemeralInstallPath(PKG_ROOT)) {
    log(
      'ephemeral',
      `refusing to adopt live daemon from ephemeral install at ${PKG_ROOT} — launcher.env, shim and launchd left untouched (TRA-1807)`,
    );
    return;
  }
  const version = readPackageVersion();
  log('paths', `node=${nodePath} cli=${cliPath} version=${version}`);

  // TRA-1963: never adopt a binary older than the one backing the live
  // daemon. A stale self-install (npx cache, an older global) used to
  // overwrite launcher.env + the shim and kickstart launchd, downgrading
  // :3741 and re-stamping every project's pendingReindexForVersion backwards.
  // The check runs BEFORE anything is rewritten or stopped. Equal versions
  // still proceed — reinstalling the same release is harmless.
  const current = readCurrentVersion();
  if (current && current.version && semverGt(current.version, version)) {
    log(
      'downgrade-refused',
      `candidate ${version} from ${PKG_ROOT} is older than live ${current.version} (${current.source}) — launcher.env, shim and launchd left untouched (TRA-1963)`,
    );
    log('done', 'ok (downgrade refused)');
    return;
  }

  // Attribution for any stop/kickstart below (TRA-1954 blind stops): who
  // asked, with which argv, and which versions were in play — recorded both
  // in daemon.log (via logDaemonStopAttribution) and postinstall.log.
  const attribution = {
    requesterArgs: process.argv.slice(2, 6),
    candidateVersion: version,
    currentVersion: (current && current.version) || 'unknown',
    pkgRoot: PKG_ROOT,
  };

  // Resolve once so writing launcher.env cannot change the shim decision when
  // installLauncherShim runs next (persisted ts vs default rust).
  let engineSelection;
  try {
    engineSelection = resolveEngineSelection(readLauncherEnvRaw(), version);
    writeLauncherEnv(nodePath, cliPath, version, engineSelection);
    log('launcher.env', `wrote ${LAUNCHER_ENV_PATH}`);
  } catch (err) {
    log('launcher.env', `failed: ${err.message || err}`);
  }

  let shimPath = '';
  try {
    if (installLauncherShim(engineSelection)) {
      shimPath = path.join(LAUNCHER_DIR, IS_WINDOWS ? 'trace.cmd' : 'trace');
      log('shim', `installed ${shimPath}`);
      installLegacyBinCompat(shimPath);
    } else {
      // A foreign file sits at the canonical path and was left untouched:
      // don't point the legacy delegator or launchd at it.
      log('shim', 'left foreign launcher untouched; skipping legacy/launchd setup');
    }
  } catch (err) {
    log('shim', `failed: ${err.message || err}`);
  }

  if (IS_MAC && shimPath) {
    // Respect an explicit daemon opt-out (#202). A user who removed the daemon
    // via `trace-mcp daemon stop` should not have it silently reinstalled on the
    // next `npm install -g` / upgrade. The launcher.env + shim above are still
    // refreshed (harmless, needed if they later re-enable), only the launchd
    // bootstrap is skipped.
    if (fs.existsSync(DAEMON_DISABLED_PATH)) {
      log('launchd', `skip (daemon opt-out present at ${DAEMON_DISABLED_PATH})`);
    } else {
      try {
        refreshLaunchAgent(shimPath, attribution);
      } catch (err) {
        log('launchd', `failed: ${err.message || err}`);
      }
    }
  }

  log('done', 'ok');
}

try {
  main();
} catch (err) {
  try {
    log('fatal', String((err && err.stack) || err));
  } catch {
    /* swallow */
  }
}

// Always exit 0 — postinstall must never fail npm install.
process.exit(0);
