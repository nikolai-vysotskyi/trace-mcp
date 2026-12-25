/**
 * Where the CLI keeps its runtime state, and what its binary is called.
 *
 * TRA-610 renames both: `~/.trace-mcp` → `~/.trace`, `trace-mcp` → `trace`,
 * `TRACE_MCP_*` → `TRACE_*`. The rename ships from the CLI side (TRA-611) and
 * the app is installed and upgraded independently of it, so at any moment a
 * machine can be on either name — or, mid-migration, on both.
 *
 * The rule every resolver here follows: **prefer the new name only when it is
 * actually on disk, otherwise stay on the old one.** An app that guessed `.trace`
 * on a machine whose CLI still writes `.trace-mcp` would install its daemon into
 * a directory nothing else reads, and report a healthy daemon the CLI cannot see.
 * Guessing wrong costs a split brain; waiting for the directory to exist costs
 * nothing, because the CLI creates it before anything needs to be found in it.
 *
 * These replace the copies daemon-lifecycle.ts and daemon-install.ts each
 * carried, whose own comments asked to be kept in sync and had already drifted.
 * `resolveCliCommand` stays in daemon-install.ts and reads its shim from here.
 */
import { randomBytes } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const IS_WINDOWS = process.platform === 'win32';

/** Filename of the per-install daemon bearer token under the state home. */
export const DAEMON_TOKEN_FILENAME = 'daemon-token';

/**
 * Resolve the CLI's state home the same way `src/global.ts` does:
 * `TRACE_MCP_DATA_DIR` → `TRACE_MCP_HOME` → `TRACE_HOME` → `~/.trace`
 * (falling back to `~/.trace-mcp` on a machine whose CLI has not migrated
 * yet, so the app and daemon always agree on where the token lives).
 */
export function getTraceDataDir(): string {
  const envDir =
    process.env.TRACE_MCP_DATA_DIR?.trim() ||
    process.env.TRACE_MCP_HOME?.trim() ||
    process.env.TRACE_HOME?.trim();
  if (envDir) {
    return envDir.startsWith('~') ? path.join(os.homedir(), envDir.slice(1)) : envDir;
  }
  const current = path.join(os.homedir(), '.trace');
  return fs.existsSync(current) ? current : path.join(os.homedir(), '.trace-mcp');
}

/** Path to the daemon's per-install bearer token. */
export function daemonTokenPath(dataDir: string = getTraceDataDir()): string {
  return path.join(dataDir, DAEMON_TOKEN_FILENAME);
}

function readTokenFile(file: string): string | null {
  try {
    const raw = fs.readFileSync(file, 'utf-8').trim();
    return raw.length >= 32 ? raw : null;
  } catch {
    return null;
  }
}

/** Read the daemon token if it already exists; never creates the file. */
export function readDaemonToken(dataDir: string = getTraceDataDir()): string | null {
  return readTokenFile(daemonTokenPath(dataDir));
}

/**
 * Return the daemon token, creating it with mode 0600 on first use. Mirrors
 * `src/daemon/daemon-token.ts`; `wx` makes exactly one concurrent process win.
 */
export function ensureDaemonToken(dataDir: string = getTraceDataDir()): string {
  fs.mkdirSync(dataDir, { recursive: true });
  const file = daemonTokenPath(dataDir);
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      const token = randomBytes(32).toString('base64url');
      fs.writeFileSync(file, `${token}\n`, { flag: 'wx', mode: 0o600 });
      if (!IS_WINDOWS) {
        try {
          fs.chmodSync(file, 0o600);
        } catch {
          /* best-effort; mode on create is already 0600 */
        }
      }
      return token;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== 'EEXIST') throw err;
      const existing = readTokenFile(file);
      if (existing) return existing;
      try {
        fs.unlinkSync(file);
      } catch {
        /* raced with another process */
      }
    }
  }
  throw new Error(`could not create daemon token at ${file}`);
}

/** Mirrors src/init/launcher.ts::getLauncherDir. */
export function getLauncherDir(): string {
  const envDir = process.env.TRACE_HOME?.trim() || process.env.TRACE_MCP_HOME?.trim();
  if (envDir) return envDir;
  const current = path.join(os.homedir(), '.trace');
  return fs.existsSync(current) ? current : path.join(os.homedir(), '.trace-mcp');
}

/** Shim basenames, current name first. */
export const SHIM_NAMES = IS_WINDOWS
  ? (['trace.cmd', 'trace-mcp.cmd'] as const)
  : (['trace', 'trace-mcp'] as const);

/**
 * The launcher shim `init` installed, or — when neither name is there yet —
 * the path the CLI is expected to write, so callers have something to name in
 * an error message.
 */
export function getLauncherShimPath(dir = getLauncherDir()): string {
  const candidates = SHIM_NAMES.map((n) => path.join(dir, 'bin', n));
  return candidates.find((p) => fs.existsSync(p)) ?? candidates[candidates.length - 1];
}
