import { execFile } from 'node:child_process';
import fs from 'node:fs';
import https from 'node:https';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { ensureGlobalDirs, TRACE_MCP_HOME } from './global.js';
import { logger } from './logger.js';
import { atomicWriteJson } from './utils/atomic-write.js';
import { acquireLock, releaseLock, LockError, type LockHandle } from './utils/pid-lock.js';

/**
 * Run a child process without blocking the event loop.
 *
 * TRA-703: this used to be `spawnSync`. On the MCP stdio path that froze the
 * whole process — including the JSON-RPC stream — for as long as `npm install`
 * took, so `initialize` never got answered and the client marked the server
 * failed for the entire session.
 */
function run(
  cmd: string,
  args: string[],
  timeoutMs: number,
): Promise<{ status: number; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    execFile(
      cmd,
      args,
      { encoding: 'utf-8', timeout: timeoutMs, maxBuffer: 8 * 1024 * 1024 },
      (err, stdout, stderr) => {
        const code = (err as (Error & { code?: number | string }) | null)?.code;
        resolve({
          status: err ? (typeof code === 'number' ? code : 1) : 0,
          stdout: stdout ?? '',
          stderr: stderr ?? '',
        });
      },
    );
  });
}

declare const PKG_VERSION_INJECTED: string;
const CURRENT_VERSION =
  typeof PKG_VERSION_INJECTED !== 'undefined' ? PKG_VERSION_INJECTED : '0.0.0-dev';

/**
 * Detect a local dev install that must never be overwritten by a registry
 * release. Two independent signals:
 *   1. Package directory is a symlink — `npm link` places such a symlink at
 *      `<global>/lib/node_modules/trace-mcp` pointing into the source checkout.
 *      This covers the case where the CLI was spawned via the npm-global bin.
 *   2. A `.git` directory sits next to package.json — i.e. we are running
 *      straight out of a source checkout (what the launcher's TRACE_MCP_CLI
 *      points at when `npm link` is used). `npm install`-ed trees never have
 *      this since npm strips the repo metadata on publish.
 */
function isDevCheckout(): boolean {
  // Test-only escape hatch: lets the rollback suite exercise the install path
  // even though `.git` sits next to the source tree the tests run from.
  if (process.env.TRACE_MCP_FORCE_NOT_DEV_CHECKOUT === '1') return false;
  try {
    // dist/cli.js or dist/index.js → the dist dir → its parent is the pkg root.
    const self = fileURLToPath(import.meta.url);
    const pkgRoot = path.resolve(path.dirname(self), '..');
    if (fs.lstatSync(pkgRoot).isSymbolicLink()) return true;
    if (fs.existsSync(path.join(pkgRoot, '.git'))) return true;
    return false;
  } catch {
    return false;
  }
}

/**
 * Is this copy the one the desktop app ships inside its own bundle?
 *
 * `packages/app/scripts/stage-server.mjs` drops a marker next to package.json
 * when it stages the payload. A marker rather than a path shape because the
 * path differs per platform (`Contents/Resources/server` on macOS,
 * `resources\server` on Windows) and would silently stop matching the first
 * time either changed.
 */
export function isAppBundled(): boolean {
  try {
    const self = fileURLToPath(import.meta.url);
    const pkgRoot = path.resolve(path.dirname(self), '..');
    return fs.existsSync(path.join(pkgRoot, 'bundled-in-app'));
  } catch {
    return false;
  }
}

const UPDATE_CACHE_PATH = path.join(TRACE_MCP_HOME, 'update-check.json');

interface UpdateCache {
  lastChecked: number;
  latestVersion: string;
  /** The version that was last running — used to detect post-update restarts. */
  installedVersion?: string;
  /** Timestamp of the last failed npm install, to avoid retry storms. */
  lastFailedInstall?: number;
  /** Version that last failed to install — back off only for the same target. */
  lastFailedVersion?: string;
  /** Consecutive failed installs for `lastFailedVersion` (reset on success). */
  consecutiveFailedInstalls?: number;
}

/** Back-off window after a failed auto-update install. */
const FAILED_INSTALL_RETRY_MS = 60 * 60 * 1000; // 1 hour

/** Extended back-off after repeated failures for the same target version. */
const FAILED_INSTALL_LONG_RETRY_MS = 7 * 24 * 60 * 60 * 1000; // 7 days

/** Switch to the long back-off after this many consecutive failures. */
const FAILED_INSTALL_LONG_RETRY_THRESHOLD = 3;

/** Prefix for atomic-rename backup directories. Deliberately does NOT start
 *  with `.trace-mcp-` so cleanStaleScratchDirs doesn't wipe our own backups. */
const BACKUP_DIR_PREFIX = 'trace-mcp.tmcp-bak-';

/**
 * Resolve the global npm root (`npm root -g`). Used to locate `.trace-mcp-*`
 * scratch directories that npm leaves behind when an install is interrupted.
 *
 * Goes through a login shell so the GUI-launched daemon picks up the same
 * PATH (nvm/volta/homebrew) the user has in the terminal.
 */
async function resolveNpmRoot(): Promise<string | null> {
  const shell = process.env.SHELL;
  const cmd = shell ? shell : 'npm';
  const args = shell ? ['-lc', 'npm root -g'] : ['root', '-g'];
  try {
    const result = await run(cmd, args, 30_000);
    if (result.status !== 0) return null;
    const line = result.stdout.trim().split('\n').pop()?.trim() ?? '';
    return line || null;
  } catch {
    return null;
  }
}

/**
 * Remove `.trace-mcp-<rand>` scratch directories left behind by a previous
 * interrupted `npm install -g trace-mcp`. npm performs the module swap via
 * rename-to-scratch-then-rename-back; if the process died mid-swap the scratch
 * dir lingers and the next install fails with ENOTEMPTY.
 */
function cleanStaleScratchDirs(npmRoot: string): void {
  try {
    const list = fs.readdirSync(npmRoot);
    if (!Array.isArray(list)) return;
    for (const entry of list) {
      if (entry.startsWith('.trace-mcp-')) {
        try {
          fs.rmSync(path.join(npmRoot, entry), { recursive: true, force: true });
        } catch {}
      }
    }
  } catch {}
}

/** Check if a PID is still alive. Signal 0 is the standard liveness probe. */
function isPidAlive(pid: number): boolean {
  if (!Number.isFinite(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    // ESRCH = no such process; EPERM = process exists but we can't signal it.
    const code = (err as NodeJS.ErrnoException).code;
    return code === 'EPERM';
  }
}

/** Parse PID out of `trace-mcp.tmcp-bak-<pid>`. Returns NaN for malformed names. */
function backupPid(entry: string): number {
  if (!entry.startsWith(BACKUP_DIR_PREFIX)) return NaN;
  return parseInt(entry.slice(BACKUP_DIR_PREFIX.length), 10);
}

/**
 * Reconcile any leftover `trace-mcp.tmcp-bak-*` backups from previous crashed
 * updater runs. Two scenarios:
 *
 *   - Main package dir MISSING + backup from dead PID exists → restore it.
 *     A previous run renamed-out, then died before renaming-in. We must
 *     un-brick the install before doing anything else.
 *   - Main package dir PRESENT + backup from dead PID exists → just delete it.
 *     Leftover garbage from a successful retry that never got to clean up.
 *
 * Backups from a still-running PID are left untouched — another updater
 * process owns them.
 */
function reconcileStaleBackups(npmRoot: string): void {
  const mainDir = path.join(npmRoot, 'trace-mcp');
  let entries: string[];
  try {
    entries = fs.readdirSync(npmRoot);
    if (!Array.isArray(entries)) return;
  } catch {
    return;
  }

  let mainExists = fs.existsSync(mainDir);

  // Newest first. The suffix is the crashed updater's PID, so readdir order
  // says nothing about which backup is more recent — restoring the first one
  // found could permanently reinstate a build many versions old (TRA-881).
  // Backups from a still-running PID are left alone: another updater owns them.
  const candidates = entries
    .filter((e) => Number.isFinite(backupPid(e)) && !isPidAlive(backupPid(e)))
    .map((e) => {
      const full = path.join(npmRoot, e);
      let mtimeMs = 0;
      try {
        mtimeMs = fs.statSync(full).mtimeMs;
      } catch {
        // Unstatable — sorts last; the restore/delete below still handles it.
      }
      return { full, mtimeMs };
    })
    .sort((a, b) => b.mtimeMs - a.mtimeMs);

  for (const { full } of candidates) {
    if (!mainExists) {
      // Restore the newest dead-PID backup, then keep going so the remaining
      // ones are deleted in this same pass — there can be only one canonical
      // main dir, and a leftover backup is exactly what the launcher's
      // swap-window fallback would serve a client next (TRA-881).
      try {
        fs.renameSync(full, mainDir);
        logger.warn(
          { backup: full, restored: mainDir },
          'Auto-update: restored package dir from stale backup of dead updater process',
        );
        mainExists = true;
        continue;
      } catch (err) {
        logger.warn(
          { backup: full, error: err },
          'Auto-update: failed to restore stale backup, leaving in place',
        );
      }
    } else {
      try {
        fs.rmSync(full, { recursive: true, force: true });
        logger.debug({ backup: full }, 'Auto-update: removed stale leftover backup');
      } catch {}
    }
  }
}

function readCache(): UpdateCache | null {
  try {
    if (!fs.existsSync(UPDATE_CACHE_PATH)) return null;
    return JSON.parse(fs.readFileSync(UPDATE_CACHE_PATH, 'utf-8')) as UpdateCache;
  } catch {
    return null;
  }
}

function writeCache(cache: UpdateCache): void {
  try {
    atomicWriteJson(UPDATE_CACHE_PATH, cache, { indent: 0, trailingNewline: false });
  } catch {}
}

export function semverGt(a: string, b: string): boolean {
  const parse = (v: string) =>
    v
      .replace(/[^\d.]/g, '')
      .split('.')
      .map((x) => parseInt(x, 10));
  const [aMaj = 0, aMin = 0, aPat = 0] = parse(a);
  const [bMaj = 0, bMin = 0, bPat = 0] = parse(b);
  if (aMaj !== bMaj) return aMaj > bMaj;
  if (aMin !== bMin) return aMin > bMin;
  return aPat > bPat;
}

/**
 * Read the version of the trace-mcp package installed on disk.
 *
 * Checks:
 *   1. The given npmRoot (e.g. `<npmRoot>/trace-mcp/package.json`)
 *   2. The package recorded in launcher.env (TRACE_MCP_CLI parent package.json)
 *   3. Sibling package.json of this module (fallback)
 */
export function readInstalledPackageVersion(npmRoot?: string | null): string | null {
  try {
    if (npmRoot) {
      const globalPkgPath = path.join(npmRoot, 'trace-mcp', 'package.json');
      if (fs.existsSync(globalPkgPath)) {
        const pkg = JSON.parse(fs.readFileSync(globalPkgPath, 'utf-8')) as { version?: string };
        if (pkg.version) return pkg.version;
      }
    }
  } catch {
    /* ignore read/parse errors */
  }

  try {
    const launcherEnv = path.join(TRACE_MCP_HOME, 'launcher.env');
    if (fs.existsSync(launcherEnv)) {
      const content = fs.readFileSync(launcherEnv, 'utf-8');
      const m = content.match(/^TRACE_MCP_CLI="?([^"\r\n]+)"?/m);
      if (m && m[1].trim()) {
        const pkgPath = path.resolve(path.dirname(m[1].trim()), '..', 'package.json');
        if (fs.existsSync(pkgPath)) {
          const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf-8')) as { version?: string };
          if (pkg.version) return pkg.version;
        }
      }
    }
  } catch {
    /* ignore */
  }

  return null;
}

/**
 * Read the version recorded in ~/.trace/launcher.env.
 */
export function readLauncherEnvVersion(): string | null {
  try {
    const launcherEnv = path.join(TRACE_MCP_HOME, 'launcher.env');
    if (fs.existsSync(launcherEnv)) {
      const content = fs.readFileSync(launcherEnv, 'utf-8');
      const m = content.match(/^TRACE_MCP_VERSION="?([^"\r\n]+)"?/m);
      if (m && m[1].trim()) return m[1].trim();
    }
  } catch {
    /* ignore */
  }
  return null;
}

function fetchLatestVersion(timeoutMs = 5000): Promise<string> {
  return new Promise((resolve, reject) => {
    const req = https.get(
      'https://registry.npmjs.org/trace-mcp/latest',
      {
        timeout: timeoutMs,
        headers: {
          'User-Agent': `trace-mcp/${CURRENT_VERSION}`,
          'Cache-Control': 'no-cache',
          Pragma: 'no-cache',
        },
      },
      (res) => {
        let body = '';
        res.on('data', (chunk: string) => {
          body += chunk;
        });
        res.on('end', () => {
          try {
            const pkg = JSON.parse(body) as { version?: string };
            if (pkg.version) resolve(pkg.version);
            else reject(new Error('No version field in npm response'));
          } catch (e) {
            reject(e);
          }
        });
      },
    );
    req.on('error', reject);
    req.on('timeout', () => {
      req.destroy();
      reject(new Error('Registry request timed out'));
    });
  });
}

export interface AutoUpdateOptions {
  /** How often to check npm registry. Default: 12 hours. */
  checkIntervalHours?: number;
}

/**
 * Check if a newer trace-mcp version is available and install it globally.
 *
 * Returns true if a new version was successfully installed — the caller should
 * then `process.exit(0)` so the MCP client restarts with the updated binary.
 */
export async function checkAndInstallUpdate(opts: AutoUpdateOptions = {}): Promise<boolean> {
  if (CURRENT_VERSION === '0.0.0-dev') return false;

  // Explicit opt-out for users who manage their own versioning (CI, distros,
  // vendored installs) — also used by our own tests / dev loops.
  if (process.env.TRACE_MCP_NO_AUTO_UPDATE === '1') {
    logger.debug('Auto-update: disabled via TRACE_MCP_NO_AUTO_UPDATE=1');
    return false;
  }

  // Dev checkout (symlinked npm-link OR `.git` next to package.json):
  // never overwrite a source tree with a registry release. The two signals
  // cover both invocation styles — via the npm-global bin (symlink) and via
  // the direct source path the launcher stores in launcher.env.
  if (isDevCheckout()) {
    logger.debug('Auto-update: skipped — running from dev checkout');
    return false;
  }

  // Shipped inside the desktop app (TRA-438). `npm install -g trace-mcp`
  // cannot reach this copy — the app's own updater replaces the whole bundle —
  // so an auto-update here can only fail, once per daemon start, forever.
  if (isAppBundled()) {
    logger.debug('Auto-update: skipped — this copy ships inside the desktop app');
    return false;
  }

  const intervalMs = (opts.checkIntervalHours ?? 12) * 3_600_000;
  const now = Date.now();
  const cache = readCache();

  let latestVersion: string;

  if (cache && now - cache.lastChecked < intervalMs) {
    latestVersion = cache.latestVersion;
    logger.debug(
      { current: CURRENT_VERSION, latest: latestVersion },
      'Auto-update: using cached version info',
    );
  } else {
    try {
      latestVersion = await fetchLatestVersion();
      writeCache({ lastChecked: now, latestVersion });
      logger.debug(
        { current: CURRENT_VERSION, latest: latestVersion },
        'Auto-update: fetched latest version from registry',
      );
    } catch (e) {
      logger.debug({ error: e }, 'Auto-update: registry check skipped (unreachable)');
      return false;
    }
  }

  // Downgrade protection & redundant install prevention (TRA-2903):
  // Check what is currently installed globally or recorded in launcher.env before
  // deciding to invoke `npm install -g`. An MCP client running an older binary
  // (e.g. bundled or older session) must not downgrade a newer global install.
  const initialDiskVer = readInstalledPackageVersion();
  const initialLauncherVer = readLauncherEnvVersion();
  const effectiveCurrent = [
    CURRENT_VERSION,
    initialDiskVer,
    initialLauncherVer,
    cache?.installedVersion,
  ]
    .filter((v): v is string => Boolean(v && v !== '0.0.0-dev'))
    .reduce((highest, v) => (semverGt(v, highest) ? v : highest), CURRENT_VERSION);

  // TRA-3165: the daemon can keep running a version it already loaded into
  // memory after the package directory it loaded from is downgraded out of
  // band (a manual `npm install -g trace-mcp@<old>`, or a registry mirror that
  // resolved "latest" to a stale release while something else reinstalled).
  // `effectiveCurrent` folds in CURRENT_VERSION, so "latest > effectiveCurrent"
  // is never true again once disk falls behind what is already running — the
  // daemon's own staleness watchdog (cli.ts) only refuses the mismatched
  // restart, it never repairs disk. Detect that gap independently so a
  // same-version reinstall can still happen with no newer release in play.
  const diskNeedsRepair = initialDiskVer != null && semverGt(CURRENT_VERSION, initialDiskVer);

  if (!semverGt(latestVersion, effectiveCurrent) && !diskNeedsRepair) {
    logger.debug(
      {
        current: CURRENT_VERSION,
        latest: latestVersion,
        diskVersion: initialDiskVer,
        launcherVersion: initialLauncherVer,
        effective: effectiveCurrent,
      },
      'Auto-update: installed version or launcher is already at or newer than target version',
    );
    if (cache && (!cache.installedVersion || semverGt(effectiveCurrent, cache.installedVersion))) {
      writeCache({ ...cache, installedVersion: effectiveCurrent });
    }
    return false;
  }

  // What to actually (re)install: the latest release if it beats what we're
  // running, otherwise our own version — a same-version reinstall that
  // repairs a downgraded disk copy without needing a new release to exist.
  const targetVersion = semverGt(latestVersion, effectiveCurrent) ? latestVersion : CURRENT_VERSION;

  if (diskNeedsRepair) {
    logger.warn(
      { current: CURRENT_VERSION, disk: initialDiskVer, target: targetVersion },
      'Auto-update: package on disk is older than the running daemon — repairing',
    );
  }

  // Back off on repeated failures for the same target version so a broken
  // install doesn't trigger a `npm install` storm on every MCP client respawn.
  // After FAILED_INSTALL_LONG_RETRY_THRESHOLD consecutive failures for the
  // same target, switch to a 7-day window so an offline / fundamentally broken
  // target version doesn't keep retrying every hour.
  if (cache?.lastFailedVersion === targetVersion && cache.lastFailedInstall) {
    const consecutive = cache.consecutiveFailedInstalls ?? 1;
    const window =
      consecutive >= FAILED_INSTALL_LONG_RETRY_THRESHOLD
        ? FAILED_INSTALL_LONG_RETRY_MS
        : FAILED_INSTALL_RETRY_MS;
    if (now - cache.lastFailedInstall < window) {
      logger.debug(
        {
          version: targetVersion,
          failedAgo: now - cache.lastFailedInstall,
          consecutiveFailedInstalls: consecutive,
          windowMs: window,
        },
        'Auto-update: skipping retry, previous install failed recently',
      );
      return false;
    }
  }

  logger.info(
    { current: CURRENT_VERSION, target: targetVersion },
    diskNeedsRepair
      ? 'Auto-update: repairing downgraded disk copy...'
      : 'Auto-update: newer version found, installing...',
  );

  // Cross-process lock: prevents concurrent MCP client sessions (e.g. Claude Code
  // and Cursor starting at the same time) from racing on `npm install -g`, corrupting
  // each other's scratch dirs or swap windows (TRA-1259).
  const lockDir = path.join(TRACE_MCP_HOME, 'locks');
  let lockHandle: LockHandle | null = null;
  try {
    lockHandle = acquireLock({
      lockDir,
      name: 'auto-update',
      op: `npm-install-${targetVersion}`,
    });
  } catch (err) {
    if (err instanceof LockError) {
      logger.debug(
        { holder: err.holder },
        'Auto-update: another update is already in progress, skipping concurrent run',
      );
      return false;
    }
    logger.debug({ error: err }, 'Auto-update: lock acquisition failed (non-fatal)');
  }

  try {
    // If another process held the lock and finished installing ahead of us, re-check cache
    const recheckCache = readCache();
    if (recheckCache?.installedVersion && !semverGt(targetVersion, recheckCache.installedVersion)) {
      logger.debug(
        { target: targetVersion, installed: recheckCache.installedVersion },
        'Auto-update: target version was already installed by a peer process',
      );
      return true;
    }

    // Pre-flight: wipe any `.trace-mcp-<rand>` scratch dirs from prior interrupted
    // installs. `--force` swaps the package dir wholesale instead of relying on
    // npm's rename dance, which is the fragile step that fails with ENOTEMPTY.
    const npmRoot = await resolveNpmRoot();
    if (npmRoot) {
      cleanStaleScratchDirs(npmRoot);
      reconcileStaleBackups(npmRoot);
    }

    // TRA-2903: Re-verify under lock after resolving npmRoot that the installed
    // package has not already been upgraded by a concurrent process, and refuse
    // any install that would downgrade what is already on disk.
    const lockedDiskVer = readInstalledPackageVersion(npmRoot);
    const lockedLauncherVer = readLauncherEnvVersion();
    const lockedEffective = [
      CURRENT_VERSION,
      lockedDiskVer,
      lockedLauncherVer,
      recheckCache?.installedVersion,
    ]
      .filter((v): v is string => Boolean(v && v !== '0.0.0-dev'))
      .reduce((highest, v) => (semverGt(v, highest) ? v : highest), CURRENT_VERSION);
    // Re-derive under lock: a peer may have already repaired the disk copy
    // between our initial check and acquiring the lock.
    const lockedDiskNeedsRepair = lockedDiskVer != null && semverGt(CURRENT_VERSION, lockedDiskVer);

    if (!semverGt(targetVersion, lockedEffective) && !lockedDiskNeedsRepair) {
      logger.info(
        {
          target: targetVersion,
          diskVersion: lockedDiskVer,
          launcherVersion: lockedLauncherVer,
          effective: lockedEffective,
        },
        'Auto-update: package on disk is already at or newer than target release, refusing downgrade/reinstall',
      );
      writeCache({
        lastChecked: now,
        latestVersion,
        installedVersion: lockedEffective,
      });
      return false;
    }

    const runInstall = () =>
      run('npm', ['install', '-g', `trace-mcp@${targetVersion}`, '--force'], 120_000);

    // TRA-2687: create a proactive runtime swap backup before invoking npm install,
    // so running daemons and launcher shims can continue serving requests/spawning
    // workers from the backup during npm's unpack window.
    let proactiveBackupDir: string | null = null;
    const mainDir = npmRoot ? path.join(npmRoot, 'trace-mcp') : '';
    if (npmRoot && fs.existsSync(path.join(mainDir, 'dist', 'cli.js'))) {
      const candidateBackup = path.join(npmRoot, `${BACKUP_DIR_PREFIX}${process.pid}`);
      try {
        fs.mkdirSync(candidateBackup, { recursive: true });
        const srcDist = path.join(mainDir, 'dist');
        const destDist = path.join(candidateBackup, 'dist');
        fs.cpSync(srcDist, destDist, { recursive: true });
        const srcPkg = path.join(mainDir, 'package.json');
        if (fs.existsSync(srcPkg)) {
          fs.copyFileSync(srcPkg, path.join(candidateBackup, 'package.json'));
        }
        proactiveBackupDir = candidateBackup;
      } catch (err) {
        logger.debug({ error: err }, 'Auto-update: proactive runtime backup skipped');
        if (candidateBackup && fs.existsSync(candidateBackup)) {
          try {
            fs.rmSync(candidateBackup, { recursive: true, force: true });
          } catch {
            /* ignore */
          }
        }
      }
    }

    let result: { status: number; stdout: string; stderr: string };
    try {
      result = await runInstall();
    } finally {
      if (proactiveBackupDir && fs.existsSync(proactiveBackupDir)) {
        try {
          fs.rmSync(proactiveBackupDir, { recursive: true, force: true });
        } catch {
          /* best-effort */
        }
      }
    }

    // ENOTEMPTY even after --force means the main `trace-mcp` dir itself is in a
    // corrupt half-extracted state. Atomic-rename it aside, retry once, and
    // rollback the rename if the retry also fails. NEVER destroy the package dir
    // outright — a second install failure (network blip, ENOSPC, registry hiccup)
    // would leave the user with no trace-mcp at all.
    if (result.status !== 0 && /ENOTEMPTY/.test(result.stderr) && npmRoot) {
      logger.warn('Auto-update: ENOTEMPTY detected, backing up corrupt install dir and retrying');
      cleanStaleScratchDirs(npmRoot);

      const mainDir = path.join(npmRoot, 'trace-mcp');
      const backupDir = path.join(npmRoot, `${BACKUP_DIR_PREFIX}${process.pid}`);

      // Atomic rename within the same filesystem — see rename(2). If mainDir
      // doesn't exist (already wiped by a previous failed run) we just proceed
      // to install fresh; there's nothing to back up or restore.
      let backedUp = false;
      try {
        fs.renameSync(mainDir, backupDir);
        backedUp = true;
      } catch (err) {
        const code = (err as NodeJS.ErrnoException).code;
        if (code !== 'ENOENT') {
          logger.warn(
            { error: err, mainDir },
            'Auto-update: failed to back up corrupt install dir before retry',
          );
        }
      }

      result = await runInstall();

      if (result.status === 0) {
        // Install succeeded — drop the backup.
        if (backedUp) {
          try {
            fs.rmSync(backupDir, { recursive: true, force: true });
            logger.debug({ backupDir }, 'Auto-update: removed backup after successful retry');
          } catch (err) {
            logger.debug(
              { error: err, backupDir },
              'Auto-update: backup cleanup failed (non-fatal)',
            );
          }
        }
      } else if (backedUp) {
        // Install failed — rollback. If npm partially extracted a new mainDir,
        // wipe it before renaming the backup back into place.
        if (fs.existsSync(mainDir)) {
          try {
            fs.rmSync(mainDir, { recursive: true, force: true });
          } catch (err) {
            logger.warn(
              { error: err, mainDir },
              'Auto-update: failed to remove partial install before rollback',
            );
          }
        }
        try {
          fs.renameSync(backupDir, mainDir);
          logger.warn(
            { version: targetVersion },
            'Auto-update: install retry failed, previous install restored from backup',
          );
        } catch (restoreErr) {
          // CATASTROPHIC: rollback itself failed. The user must know the package
          // is in a broken state and where their backup lives.
          logger.error(
            {
              error: restoreErr,
              backupDir,
              mainDir,
              recovery: `mv ${backupDir} ${mainDir}`,
            },
            'Auto-update: FATAL — backup restore failed, manual recovery required',
          );
        }
      }
    }

    if (result.status !== 0) {
      logger.warn(
        { stderr: result.stderr.slice(-500), status: result.status },
        'Auto-update: npm install failed',
      );
      // Increment the consecutive-failure counter for this exact target.
      const sameTarget = cache?.lastFailedVersion === targetVersion;
      const consecutive = sameTarget ? (cache?.consecutiveFailedInstalls ?? 0) + 1 : 1;
      if (consecutive >= FAILED_INSTALL_LONG_RETRY_THRESHOLD) {
        logger.warn(
          {
            version: targetVersion,
            consecutiveFailedInstalls: consecutive,
            retryAfterDays: FAILED_INSTALL_LONG_RETRY_MS / (24 * 60 * 60 * 1000),
          },
          `Auto-update: disabled for v${targetVersion} until manual intervention (too many failures)`,
        );
      }
      writeCache({
        lastChecked: now,
        latestVersion,
        installedVersion: cache?.installedVersion,
        lastFailedInstall: now,
        lastFailedVersion: targetVersion,
        consecutiveFailedInstalls: consecutive,
      });
      return false;
    }

    // Record the version we just installed so the restarted process can detect
    // the upgrade and run post-update migrations. Clear any prior failure stamp
    // (including the consecutive-failure counter — success resets the streak).
    writeCache({ lastChecked: now, latestVersion, installedVersion: targetVersion });

    logger.info(
      { version: targetVersion },
      'Auto-update: installed successfully — takes effect on the next start',
    );
    return true;
  } finally {
    if (lockHandle) {
      releaseLock(lockHandle);
    }
  }
}

/** How long to wait after startup before touching the registry (TRA-703). */
export const BACKGROUND_UPDATE_DELAY_MS = 10_000;

/**
 * Kick off the update check + post-update migrations *off* the startup path.
 *
 * TRA-703: `serve` used to `await checkAndInstallUpdate()` before wiring the
 * stdio transport, so the first session after any release spent its whole
 * startup inside `npm install` and never answered `initialize` — the client
 * marked the server failed for the entire session. Nothing here is awaited,
 * and a successful install no longer exits the process: the new version is on
 * disk and takes effect the next time the client starts the server, so a live
 * session is never restarted underneath its client.
 *
 * Both are best-effort: a process that exits inside the delay window simply
 * skips this round. Only the two long-lived serve paths call this, and the
 * cache state they act on persists, so the next start picks the work back up.
 *
 * ponytail: no cross-process lock — concurrent sessions can race on the same
 * `npm install -g`, exactly as they did before this change. Add a lockfile in
 * TRACE_MCP_HOME if that race is ever observed to matter.
 */
export function scheduleBackgroundUpdate(
  opts: AutoUpdateOptions & { delayMs?: number; install?: boolean } = {},
): void {
  const timer = setTimeout(() => {
    void (async () => {
      try {
        // Migrations first: they compare the cache stamp against the version we
        // are actually running, and the install below rewrites that stamp.
        await runPostUpdateMigrations();
        if (opts.install !== false) {
          await checkAndInstallUpdate({ checkIntervalHours: opts.checkIntervalHours });
        }
      } catch (e) {
        logger.debug({ error: e }, 'Auto-update: background update failed (non-fatal)');
      }
    })();
  }, opts.delayMs ?? BACKGROUND_UPDATE_DELAY_MS);
  // Never hold the process open just to run an update.
  timer.unref();
}

/**
 * Detect whether we're running for the first time after an auto-update and,
 * if so, perform post-update migrations:
 *
 *  1. Migrate global config (add new keys, remove stale ones)
 *  2. Re-install hooks (guard, reindex, precompact, worktree) — picks up new
 *     script versions shipped with the update
 *  3. Update global CLAUDE.md block
 *  4. Force-reindex every registered project so index schema changes and new
 *     parser/plugin improvements take effect
 *
 * Safe to call on every startup — it's a no-op when no version change is detected.
 */
export async function runPostUpdateMigrations(): Promise<void> {
  if (CURRENT_VERSION === '0.0.0-dev') return;

  const cache = readCache();
  if (!cache) return;

  // Compare what we recorded as the last-running version with what we are now.
  // On a fresh install `installedVersion` won't exist yet — stamp it and exit.
  if (!cache.installedVersion) {
    writeCache({ ...cache, installedVersion: CURRENT_VERSION });
    return;
  }

  if (cache.installedVersion === CURRENT_VERSION) return;

  // --- Version changed — run migrations ---
  const previousVersion = cache.installedVersion;
  logger.info(
    { from: previousVersion, to: CURRENT_VERSION },
    'Post-update: version change detected, running migrations...',
  );

  // Stamp the new version FIRST, before doing any work. If the daemon is
  // killed mid-migration (e.g. by the desktop app's /health watchdog when
  // event loop is busy), the next startup must not re-run the migration
  // and re-enter the loop. We accept that an aborted migration may leave
  // hooks/CLAUDE.md/reindex partially applied — a partial migration is
  // far better than an infinite restart loop. See tray.js shouldAttemptRestart.
  writeCache({ ...cache, installedVersion: CURRENT_VERSION });

  // Dynamic imports — only needed during post-update, avoid loading at every startup
  const [
    { migrateGlobalConfig },
    { detectGuardHook },
    {
      installGuardHook,
      installMirrorHook,
      installPackLatchHook,
      installReindexHook,
      installPrecompactHook,
      installWorktreeHook,
      isMirrorHookInstalled,
      migrateLegacyToolPrefix,
    },
    { updateClaudeMd },
    { listProjects, markAllProjectsPendingReindex },
    { refreshStampAfterHookRefresh },
  ] = await Promise.all([
    import('./config-jsonc.js'),
    import('./init/detector.js'),
    import('./init/hooks.js'),
    import('./init/claude-md.js'),
    import('./registry.js'),
    import('./init/version-stamp.js'),
  ]);

  // 1. Migrate global config
  ensureGlobalDirs();
  const migration = migrateGlobalConfig();
  if (migration.changed) {
    logger.info({ added: migration.added }, 'Post-update: global config migrated');
  }

  // 2. Re-install hooks (idempotent — overwrites scripts + patches settings.json)
  let hookRefreshFailed = false;
  const { hasGuardHook } = detectGuardHook();
  if (hasGuardHook) {
    try {
      installGuardHook({ global: true });
      installPackLatchHook({ global: true });
      installReindexHook({ global: true });
      installPrecompactHook({ global: true });
      installWorktreeHook({ global: true });
      logger.info('Post-update: hooks upgraded');
    } catch (err) {
      hookRefreshFailed = true;
      logger.warn({ error: err }, 'Post-update: hook upgrade failed (non-fatal)');
    }
  }

  // 2b. Refresh an opted-in mirror hook. Deliberately NOT gated on
  // hasGuardHook: `init --mirror` can be taken together with --skip-hooks, so
  // a mirror install can exist with no guard hook at all, and a shipped fix to
  // the mirror script must still reach it. Never installs one that is absent —
  // `--mirror` stays the only path that opts in.
  if (isMirrorHookInstalled()) {
    try {
      installMirrorHook({ global: true });
      logger.info('Post-update: mirror hook upgraded');
    } catch (err) {
      hookRefreshFailed = true;
      logger.warn({ error: err }, 'Post-update: mirror hook upgrade failed (non-fatal)');
    }
  }

  // 3. Update global CLAUDE.md block
  try {
    updateClaudeMd(process.cwd(), { scope: 'global' });
    logger.info('Post-update: CLAUDE.md updated');
  } catch (err) {
    logger.warn({ error: err }, 'Post-update: CLAUDE.md update failed (non-fatal)');
  }

  // 3b. Migrate the legacy `mcp__trace-mcp__` tool-name prefix in Claude-
  // family permission allowlists and hook matchers (TRA-650). Deliberately
  // unconditional (unlike the hook re-install above, which is gated on
  // `hasGuardHook`): a permission allowlist entry can exist from a user
  // manually approving a tool call, with no guard hook installed at all —
  // gating this on `hasGuardHook` would silently miss that case.
  try {
    const migrated = migrateLegacyToolPrefix();
    if (migrated.length > 0) {
      logger.info(
        { files: migrated.map((m) => m.target) },
        `Post-update: rewrote legacy tool-name prefix in ${migrated.length} file(s)`,
      );
    }
  } catch (err) {
    logger.warn({ error: err }, 'Post-update: tool-prefix migration failed (non-fatal)');
  }

  // 4. Mark every project as needing a reindex at the new version. The
  //    actual reindex is deferred until the daemon's ProjectManager.addProject()
  //    opens each project (lazy, per-project, in the background) — see
  //    clearPendingReindex. Doing it inline here used to take seconds against
  //    a stuffed registry (31 projects in the wild), blocking the event loop
  //    long enough that the desktop app's 5s /health watchdog flagged the
  //    daemon as unreachable and shot it with `daemon restart`, restarting
  //    the migration from scratch — an infinite loop. Deferring breaks it.
  const projects = listProjects();
  if (projects.length > 0) {
    const marked = markAllProjectsPendingReindex(CURRENT_VERSION);
    logger.info(
      { count: projects.length, marked, version: CURRENT_VERSION },
      'Post-update: marked projects for lazy reindex (deferred to ProjectManager.addProject)',
    );
  }

  // 5. Refresh version stamp so subsequent sessions don't report false drift,
  // but ONLY if hook upgrade succeeded — if hooks failed to install, preserve
  // the drift warning so the user is alerted to the stale scripts.
  try {
    const refreshed = refreshStampAfterHookRefresh(CURRENT_VERSION, {
      skipHooks: hookRefreshFailed,
    });
    if (refreshed) {
      logger.info({ version: CURRENT_VERSION }, 'Post-update: version stamp refreshed');
    } else if (hookRefreshFailed) {
      logger.warn(
        { version: CURRENT_VERSION },
        'Post-update: version stamp refresh skipped because hook upgrade failed',
      );
    }
  } catch (err) {
    logger.warn({ error: err }, 'Post-update: version stamp refresh failed (non-fatal)');
  }

  logger.info({ version: CURRENT_VERSION }, 'Post-update: migrations complete');
}
