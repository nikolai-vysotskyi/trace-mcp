/**
 * Read the daemon's per-install bearer token from the same state home the CLI
 * and daemon use. Local harnesses that POST/DELETE directly against the
 * daemon must attach it, or the HTTP boundary refuses the mutation with 403.
 *
 * State home precedence matches src/global.ts and the shell hooks:
 * TRACE_MCP_DATA_DIR -> TRACE_MCP_HOME -> TRACE_HOME -> ~/.trace.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const DAEMON_TOKEN_FILENAME = 'daemon-token';

/** @param {NodeJS.ProcessEnv} [env] @param {string} [home] */
export function resolveTraceStateHome(env = process.env, home = os.homedir()) {
  const raw = (env.TRACE_MCP_DATA_DIR || env.TRACE_MCP_HOME || env.TRACE_HOME || '').trim();
  if (!raw) return path.join(home, '.trace');
  if (raw === '~') return home;
  if (raw.startsWith('~/')) return path.join(home, raw.slice(2));
  return raw;
}

/** Read the token if present; null when absent or truncated. */
export function readDaemonToken(dataDir = resolveTraceStateHome()) {
  try {
    const raw = fs.readFileSync(path.join(dataDir, DAEMON_TOKEN_FILENAME), 'utf-8').trim();
    return raw.length >= 32 ? raw : null;
  } catch {
    return null;
  }
}

/** Extra request headers for a mutating daemon call (empty when no token yet). */
export function daemonAuthHeaders(dataDir = resolveTraceStateHome()) {
  const token = readDaemonToken(dataDir);
  return token ? { 'X-Trace-Token': token } : {};
}
