/**
 * Shared fixtures for one-shot runner tests: temp git repos, isolated index
 * DBs in the suite's temp TRACE_MCP_DATA_DIR, and cleanup helpers.
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { initializeDatabase } from '../../src/db/schema.js';
import { Store } from '../../src/db/store.js';
import { getDbPath } from '../../src/global.js';
import { TASK_PACKS_DIR, VERIFY_LOGS_DIR } from '../../src/tools/verification/pack-store.js';

const GIT_ENV = {
  GIT_AUTHOR_NAME: 'Trace Oneshot Test',
  GIT_AUTHOR_EMAIL: 'trace-oneshot-test@example.com',
  GIT_COMMITTER_NAME: 'Trace Oneshot Test',
  GIT_COMMITTER_EMAIL: 'trace-oneshot-test@example.com',
};

export function git(cwd: string, args: string[]): string {
  return execFileSync('git', args, {
    cwd,
    encoding: 'utf8',
    env: { ...process.env, ...GIT_ENV, NODE_OPTIONS: '' },
    stdio: ['ignore', 'pipe', 'pipe'],
  }).trim();
}

export function makeRepo(
  files: Record<string, string>,
  opts?: { gitInit?: boolean; commit?: boolean },
): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-oneshot-'));
  for (const [rel, content] of Object.entries(files)) {
    const abs = path.join(root, rel);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, content, 'utf8');
  }
  if (opts?.gitInit !== false) {
    git(root, ['init', '-q']);
  }
  if (opts?.commit !== false) {
    git(root, ['add', '-A']);
    git(root, ['commit', '--allow-empty', '-q', '-m', 'init']);
  }
  return root;
}

export function seedIndex(
  root: string,
  files: Array<{ path: string; content?: string; language?: string }>,
): string {
  const dbPath = getDbPath(root);
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  const db = initializeDatabase(dbPath);
  const store = new Store(db);
  for (const file of files) {
    store.insertFile(file.path, file.language ?? 'javascript', null, file.content?.length ?? 0);
  }
  db.close();
  return dbPath;
}

export function cleanupPacks(packIds: string[]): void {
  for (const packId of packIds.splice(0)) {
    try {
      fs.rmSync(path.join(TASK_PACKS_DIR, `${packId}.json`), { force: true });
    } catch {
      /* best-effort */
    }
    try {
      fs.rmSync(path.join(VERIFY_LOGS_DIR, packId), { recursive: true, force: true });
    } catch {
      /* best-effort */
    }
  }
}

export function cleanupDir(dir: string): void {
  fs.rmSync(dir, { recursive: true, force: true });
}

export function assertUnderIsolatedDataDir(...paths: string[]): void {
  const dataDir = process.env.TRACE_MCP_DATA_DIR;
  if (!dataDir) throw new Error('TRACE_MCP_DATA_DIR must be set by the test setup file');
  const root = path.resolve(dataDir);
  for (const p of paths) {
    const resolved = path.resolve(p);
    if (resolved !== root && !resolved.startsWith(`${root}${path.sep}`)) {
      throw new Error(`${resolved} is outside isolated TRACE_MCP_DATA_DIR ${root}`);
    }
  }
}
