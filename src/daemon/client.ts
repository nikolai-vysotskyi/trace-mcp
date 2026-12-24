import fs from 'node:fs';
import path from 'node:path';
import { DEFAULT_DAEMON_PORT, TRACE_MCP_HOME } from '../global.js';

export interface DaemonHealthResponse {
  /**
   * `"starting"` means the daemon has bound its listener and is answering
   * /health but is still running startup indexing (#237). It is ALIVE — a
   * "starting" response must never be interpreted as a dead daemon.
   */
  status: 'ok' | 'starting';
  transport: 'http';
  /** Daemon version (PKG_VERSION of the running serve-http process). */
  version?: string;
  /**
   * Absolute data dir (`TRACE_MCP_HOME` / `TRACE_MCP_DATA_DIR`) of the daemon.
   * Sessions use it to refuse a daemon belonging to another state home.
   */
  dataDir?: string;
  /** OS process id of the running daemon. */
  pid?: number;
  uptime?: number;
  projects?: { root: string; status: string }[];
  /** Present only while `status === "starting"`. */
  phase?: 'startup_index';
  /** Present only while `status === "starting"`: cheap per-project progress. */
  progress?: { projectsReady: number; projectsTotal: number };
}

/**
 * A daemon that responds to /health at all is alive — whether it reports "ok"
 * or "starting". Every "is the daemon dead → respawn" decision must go through
 * this so a live-but-indexing daemon is never respawned (#237 restart war).
 */
export function isDaemonAlive(health: DaemonHealthResponse | null): boolean {
  return health !== null;
}

/**
 * Check if the daemon is running by pinging its health endpoint.
 * Returns the health response if reachable, null otherwise.
 */
export async function getDaemonHealth(
  port = DEFAULT_DAEMON_PORT,
): Promise<DaemonHealthResponse | null> {
  try {
    const res = await fetch(`http://127.0.0.1:${port}/health`, {
      signal: AbortSignal.timeout(500),
    });
    if (!res.ok) return null;
    return (await res.json()) as DaemonHealthResponse;
  } catch {
    return null;
  }
}

/** Resolve a state home for comparison (symlinks collapsed when it exists). */
function canonicalDataDir(dir: string): string {
  const resolved = path.resolve(dir);
  try {
    return fs.realpathSync(resolved);
  } catch {
    return resolved;
  }
}

/**
 * True when `health` belongs to the daemon instance owning `expectedDataDir`.
 *
 * Prefers the `dataDir` field on /health. Daemons predating that field fall
 * back to the daemon.pid recorded in `expectedDataDir`: the advertised pid
 * must match it, so a live daemon from another state home on the same port
 * cannot be mistaken for this one.
 */
export function daemonHealthOwnsDataDir(
  health: DaemonHealthResponse,
  expectedDataDir: string = TRACE_MCP_HOME,
): boolean {
  const advertised = typeof health.dataDir === 'string' ? health.dataDir.trim() : '';
  if (advertised.length > 0) {
    return canonicalDataDir(advertised) === canonicalDataDir(expectedDataDir);
  }
  if (typeof health.pid !== 'number' || !Number.isFinite(health.pid)) return false;
  try {
    const raw = fs.readFileSync(path.join(canonicalDataDir(expectedDataDir), 'daemon.pid'), 'utf8');
    const pid = parseInt((raw.split(/\r?\n/)[0] ?? '').trim(), 10);
    return Number.isFinite(pid) && pid === health.pid;
  } catch {
    return false;
  }
}

/**
 * Returns true if the daemon is reachable on the given port.
 *
 * When `expectedDataDir` is given, a daemon belonging to a different state
 * home counts as absent (see {@link daemonHealthOwnsDataDir}).
 */
export async function isDaemonRunning(
  port = DEFAULT_DAEMON_PORT,
  opts?: { expectedDataDir?: string },
): Promise<boolean> {
  const health = await getDaemonHealth(port);
  if (health === null) return false;
  if (opts?.expectedDataDir === undefined) return true;
  return daemonHealthOwnsDataDir(health, opts.expectedDataDir);
}
