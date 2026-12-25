/**
 * Read-only discovery of the locally active OpenCode credential for the
 * default OpenCode Go endpoint (`opencode.ai` / `*.opencode.ai`).
 *
 * OpenCode stores its credentials in a SQLite database (`credential` table,
 * `integration_id = 'opencode'` and `active = 1`). The `value` column is JSON:
 *   { "type": "key",   "key": "..." }
 *   { "type": "oauth", "access": "..." }
 * We use `key` or `access` as the Bearer token.
 *
 * Lookup order: `$XDG_DATA_HOME/opencode/opencode.db`, then
 * `~/.local/share/opencode/opencode.db`, then
 * `~/.local/share/opencode-v2-home/opencode/opencode.db`.
 *
 * Strictly read-only: never creates a database, never writes, never logs the
 * token. Missing/unreadable/incompatible stores silently return `undefined` so
 * the caller falls through to the existing missing-key error.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import Database from 'better-sqlite3';

const SQLITE_HEADER = 'SQLite format 3\0';

function homeDir(env: NodeJS.ProcessEnv): string {
  const home = env.HOME?.trim() || env.USERPROFILE?.trim() || '';
  return home || os.homedir();
}

function expandTilde(value: string, home: string): string {
  if (value === '~') return home;
  if (value.startsWith('~/') || value.startsWith('~\\')) {
    return path.join(home, value.slice(2));
  }
  return value;
}

/** Candidate OpenCode credential DB paths in lookup order (deduplicated). */
export function opencodeCredentialDbCandidates(env: NodeJS.ProcessEnv = process.env): string[] {
  const home = homeDir(env);
  const candidates: string[] = [];
  const xdg = env.XDG_DATA_HOME?.trim();
  if (xdg) {
    candidates.push(path.join(expandTilde(xdg, home), 'opencode', 'opencode.db'));
  }
  candidates.push(path.join(home, '.local', 'share', 'opencode', 'opencode.db'));
  candidates.push(
    path.join(home, '.local', 'share', 'opencode-v2-home', 'opencode', 'opencode.db'),
  );
  return [...new Set(candidates.map((candidate) => path.resolve(candidate)))];
}

function tokenFromCredentialValue(raw: unknown): string | undefined {
  let text: string;
  if (typeof raw === 'string') {
    text = raw;
  } else if (Buffer.isBuffer(raw)) {
    text = raw.toString('utf8');
  } else {
    return undefined;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return undefined;
  const record = parsed as Record<string, unknown>;
  const field = record.type === 'key' ? 'key' : record.type === 'oauth' ? 'access' : undefined;
  if (!field) return undefined;
  const value = record[field];
  if (typeof value !== 'string') return undefined;
  const token = value.trim();
  return token.length > 0 ? token : undefined;
}

function readCredentialFromDb(dbPath: string): string | undefined {
  let stat: fs.Stats;
  try {
    stat = fs.statSync(dbPath);
  } catch {
    return undefined;
  }
  if (!stat.isFile() || stat.size < SQLITE_HEADER.length) return undefined;

  let db: Database.Database | undefined;
  try {
    db = new Database(dbPath, { readonly: true, fileMustExist: true });
    try {
      db.pragma('busy_timeout = 5000');
    } catch {
      /* best-effort on read-only handles */
    }
    const rows = db
      .prepare("SELECT value FROM credential WHERE integration_id = 'opencode' AND active = 1")
      .all() as Array<{ value?: unknown }>;
    for (const row of rows) {
      const token = tokenFromCredentialValue(row?.value);
      if (token) return token;
    }
    return undefined;
  } catch {
    return undefined;
  } finally {
    try {
      db?.close();
    } catch {
      /* already closed */
    }
  }
}

/**
 * Return the active local OpenCode credential token, or `undefined` when no
 * readable credential store has a usable key/oauth access token.
 */
export function discoverOpencodeApiKey(env: NodeJS.ProcessEnv = process.env): string | undefined {
  for (const dbPath of opencodeCredentialDbCandidates(env)) {
    const token = readCredentialFromDb(dbPath);
    if (token) return token;
  }
  return undefined;
}
