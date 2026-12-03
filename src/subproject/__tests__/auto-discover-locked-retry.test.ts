/**
 * TRA-3319: topology.db is shared by every project (TRA-527). Six SQLITE_BUSY
 * ("database is locked") warnings surfaced from upsertSubproject /
 * deleteClientCallsByRepo on a live daemon when concurrent projects auto-synced
 * at the same time. autoDiscoverSubprojects used to run its several writes
 * un-transacted with no retry, so a lock held by a concurrent writer left the
 * subproject row stale (or missing) until some unrelated future event
 * re-triggered a sync for that root.
 *
 * Verifies that a transient SQLITE_BUSY from a concurrent writer is retried
 * with bounded backoff and that the subproject ends up fully, not partially,
 * synced once the lock clears.
 */
import Database from 'better-sqlite3';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { logger } from '../../logger.js';
import { TopologyStore } from '../../topology/topology-db.js';
import { SubprojectManager } from '../manager.js';

let tmp: string;
let store: TopologyStore;

/** A directory with a service marker, so detectServices() has something to find. */
function makeService(root: string): string {
  fs.mkdirSync(root, { recursive: true });
  fs.writeFileSync(path.join(root, 'package.json'), JSON.stringify({ name: 'svc', main: 'i.js' }));
  fs.writeFileSync(path.join(root, 'i.js'), 'export const x = 1;\n');
  return root;
}

beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-autodiscover-locked-'));
  store = new TopologyStore(path.join(tmp, 'topology.db'));
  // Shorten busy_timeout so a held lock trips SQLITE_BUSY quickly instead of
  // blocking inside SQLite's own busy handler for the full 5s default.
  store.db.pragma('busy_timeout = 25');
});

afterEach(() => {
  store.close();
  fs.rmSync(tmp, { recursive: true, force: true });
});

describe('autoDiscoverSubprojects retries SQLITE_BUSY (TRA-3319)', () => {
  it('retries and fully syncs once a concurrent writer releases the lock', async () => {
    const root = makeService(path.join(tmp, 'real-project'));

    const peer = new Database(path.join(tmp, 'topology.db'));
    peer.pragma('busy_timeout = 25');

    let lockReleased = false;
    const timer = setTimeout(() => {
      lockReleased = true;
      peer.prepare('COMMIT').run();
    }, 80);
    peer.prepare('BEGIN IMMEDIATE').run();

    const warnSpy = vi.spyOn(logger, 'warn');

    try {
      const { services } = await new SubprojectManager(store).autoDiscoverSubprojects(root);

      expect(lockReleased).toBe(true);
      expect(services).toHaveLength(1);

      // Not just "didn't throw" — the subproject must actually be registered.
      const subprojects = store.getAllSubprojects();
      expect(subprojects).toHaveLength(1);
      expect(subprojects[0].repo_root).toBe(root);

      const busyRetryLog = warnSpy.mock.calls.find(
        (call) =>
          call[1] ===
          'Subproject auto-sync hit database lock (SQLITE_BUSY) — retrying with backoff',
      );
      expect(busyRetryLog).toBeDefined();
    } finally {
      clearTimeout(timer);
      warnSpy.mockRestore();
      peer.close();
    }
  });
});
