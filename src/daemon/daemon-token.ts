/**
 * Per-install bearer token for the daemon's authenticated channel.
 *
 * Browser pages cannot talk to the daemon at all (the Host/Origin boundary
 * rejects them), but the desktop app still needs to call state-changing REST
 * endpoints from its renderer, and the CLI / stdio proxy need to reach the same
 * endpoints from Node. A random secret in the state directory, mode 0600,
 * gives those callers a credential that arbitrary web content cannot know.
 *
 * The file lives beside `.config.json` so every process already resolves the
 * same data dir; the app installs and upgrades independently of the CLI, so
 * both sides use the same create-or-read rule here (and the equivalent helper
 * in packages/app/src/main/trace-home.ts). There is no prompt: the first
 * daemon start generates it automatically.
 */
import fs from 'node:fs';
import path from 'node:path';
import { randomBytes } from 'node:crypto';
import { TRACE_MCP_HOME } from '../global.js';

export const DAEMON_TOKEN_FILENAME = 'daemon-token';
export const DAEMON_TOKEN_HEADER = 'x-trace-token';

export function daemonTokenPath(dataDir: string = TRACE_MCP_HOME): string {
  return path.join(dataDir, DAEMON_TOKEN_FILENAME);
}

interface ErrnoLike {
  code?: string;
}

function writeNewToken(file: string): string {
  const token = randomBytes(32).toString('base64url');
  fs.writeFileSync(file, `${token}\n`, { flag: 'wx', mode: 0o600 });
  if (process.platform !== 'win32') {
    try {
      fs.chmodSync(file, 0o600);
    } catch {
      /* best-effort; mode on create is already 0600 */
    }
  }
  return token;
}

function readTokenFile(file: string): string | null {
  try {
    const raw = fs.readFileSync(file, 'utf-8').trim();
    // 32 random bytes base64url encode to 43 chars; refuse empty/truncated
    // files so a half-written token cannot silently become the shared secret.
    return raw.length >= 32 ? raw : null;
  } catch {
    return null;
  }
}

/** Read the token if it exists; never creates or modifies the file. */
export function readDaemonToken(dataDir: string = TRACE_MCP_HOME): string | null {
  return readTokenFile(daemonTokenPath(dataDir));
}

/** Node-side callers (stdio proxy, index-file relay) attach this header. */
export function daemonAuthHeaders(dataDir: string = TRACE_MCP_HOME): Record<string, string> {
  const token = readDaemonToken(dataDir);
  return token ? { 'X-Trace-Token': token } : {};
}

/**
 * Return the daemon token, creating it on first use with mode 0600. Safe to
 * call from concurrent processes: `wx` makes exactly one writer win.
 */
export function ensureDaemonToken(dataDir: string = TRACE_MCP_HOME): string {
  fs.mkdirSync(dataDir, { recursive: true });
  const file = daemonTokenPath(dataDir);
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      return writeNewToken(file);
    } catch (err) {
      if ((err as ErrnoLike).code !== 'EEXIST') throw err;
      const existing = readTokenFile(file);
      if (existing) return existing;
      // Empty/corrupt leftover from an interrupted first write: drop it and
      // retry once so the daemon can still start.
      try {
        fs.unlinkSync(file);
      } catch {
        /* raced with another process */
      }
    }
  }
  throw new Error(`could not create daemon token at ${file}`);
}
