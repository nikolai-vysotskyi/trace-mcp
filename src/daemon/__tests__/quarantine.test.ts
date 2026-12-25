/**
 * Persisted quarantine store: `<data_dir>/quarantine.json` — same format and
 * semantics as the Rust daemon's `quarantine.rs`, so a data directory stays
 * readable by either daemon.
 */
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { removeTmpDir, tmpRootOutsideTaskDir } from '../../../tests/test-utils.js';
import {
  HEAP_PRESSURE_QUARANTINE_MESSAGE,
  QUARANTINE_FILENAME,
  QUARANTINE_VERSION,
  QuarantineStore,
  quarantineHeapPressureRoots,
  resetHeapPressureQuarantine,
} from '../quarantine.js';

const dirs: string[] = [];
function tmpDir(prefix: string): string {
  const dir = tmpRootOutsideTaskDir(prefix);
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  while (dirs.length > 0) {
    const dir = dirs.pop();
    if (dir) removeTmpDir(dir);
  }
});

describe('QuarantineStore', () => {
  it('persists entries in the shared Rust-compatible file format and reloads them', () => {
    const dir = tmpDir('quarantine-store-');
    const store = QuarantineStore.load(dir);
    // The store normalizes roots with path.resolve(); on Windows
    // path.resolve('/work/app') becomes e.g. 'D:\\work\\app'.
    const inputRoot = '/work/app';
    const expectedRoot = path.resolve(inputRoot);
    const entry = store.quarantine(inputRoot, 'oversized', 'too many files');

    expect(entry.reason).toBe('oversized');
    expect(entry.root).toBe(expectedRoot);
    expect(entry.quarantinedAt).toMatch(/^\d{4}-\d{2}-\d{2}T/);

    const raw = JSON.parse(fs.readFileSync(path.join(dir, QUARANTINE_FILENAME), 'utf-8')) as {
      version: number;
      entries: Record<string, unknown>;
    };
    expect(raw.version).toBe(QUARANTINE_VERSION);
    expect(raw.entries[expectedRoot]).toMatchObject({
      root: expectedRoot,
      reason: 'oversized',
      message: 'too many files',
    });

    const reloaded = QuarantineStore.load(dir);
    expect(reloaded.contains(inputRoot)).toBe(true);
    expect(reloaded.get(inputRoot)?.message).toBe('too many files');
    expect(reloaded.roots()).toEqual([expectedRoot]);
  });

  // The `/private` alias handling in samePath() is lexical: on POSIX
  // path.resolve('/private/tmp/...') stays `/private/tmp/...`, so lookups via
  // `/tmp/...` match. Only Windows rewrites it to `D:\private\tmp\...` and
  // cannot exercise the alias, so keep this running on Linux and macOS.
  it.skipIf(process.platform === 'win32')(
    'matches /private path aliases for lookups and clears',
    () => {
      const dir = tmpDir('quarantine-alias-');
      const store = QuarantineStore.load(dir);
      store.quarantine('/private/tmp/quarantine-alias-app', 'oversized', 'large');
      expect(store.get('/tmp/quarantine-alias-app')?.message).toBe('large');
      expect(store.clear('/tmp/quarantine-alias-app')).toBe(true);
      expect(store.list()).toEqual([]);
    },
  );

  it('clears one root and resets all entries of one reason', () => {
    const dir = tmpDir('quarantine-clear-');
    const store = QuarantineStore.load(dir);
    store.quarantine('/work/a', 'oversized', 'a');
    store.quarantine('/work/b', 'heap_pressure', 'b');
    store.quarantine('/work/c', 'heap_pressure', 'c');

    expect(store.clear('/work/a')).toBe(true);
    expect(store.clear('/work/a')).toBe(false);
    expect(store.get('/work/a')).toBeUndefined();

    expect(store.clearReason('heap_pressure')).toBe(2);
    expect(store.get('/work/b')).toBeUndefined();
    expect(store.get('/work/c')).toBeUndefined();
    // Persisted: reload after reset does not resurrect entries.
    expect(QuarantineStore.load(dir).list()).toEqual([]);
  });

  it('reads empty (instead of aborting boot) on corrupt or unknown-version files', () => {
    const corruptDir = tmpDir('quarantine-corrupt-');
    fs.writeFileSync(path.join(corruptDir, QUARANTINE_FILENAME), '{ not json');
    expect(QuarantineStore.load(corruptDir).list()).toEqual([]);

    const versionDir = tmpDir('quarantine-version-');
    fs.writeFileSync(
      path.join(versionDir, QUARANTINE_FILENAME),
      JSON.stringify({ version: 2, entries: { '/work/a': { root: '/work/a' } } }),
    );
    expect(QuarantineStore.load(versionDir).list()).toEqual([]);

    const invalidDir = tmpDir('quarantine-invalid-');
    fs.writeFileSync(
      path.join(invalidDir, QUARANTINE_FILENAME),
      JSON.stringify({
        version: QUARANTINE_VERSION,
        entries: { '/work/a': { root: '/work/a', reason: 'bogus' } },
      }),
    );
    expect(QuarantineStore.load(invalidDir).list()).toEqual([]);
  });

  it('rolls back the in-memory entry when persistence fails', () => {
    const dir = tmpDir('quarantine-rollback-');
    // A directory where the quarantine file should be makes the atomic rename fail.
    const filePath = path.join(dir, QUARANTINE_FILENAME);
    fs.mkdirSync(filePath);
    const store = new QuarantineStore(filePath);
    store.quarantine('/work/offender', 'oversized', 'too many files');
    expect(store.get('/work/offender')).toBeUndefined();
    expect(store.list()).toEqual([]);
  });
});

describe('heap-pressure quarantine helpers', () => {
  it('snapshots resident roots with heap_pressure and resets only that reason', () => {
    const dir = tmpDir('quarantine-heap-');
    const store = QuarantineStore.load(dir);
    store.quarantine('/work/oversized', 'oversized', 'too large');

    expect(quarantineHeapPressureRoots(store, ['/work/a', '/work/b'])).toBe(2);
    expect(store.get('/work/a')?.reason).toBe('heap_pressure');
    expect(store.get('/work/a')?.message).toBe(HEAP_PRESSURE_QUARANTINE_MESSAGE);
    expect(store.get('/work/b')?.reason).toBe('heap_pressure');

    expect(resetHeapPressureQuarantine(store)).toBe(2);
    expect(store.get('/work/a')).toBeUndefined();
    expect(store.get('/work/b')).toBeUndefined();
    // Oversized quarantine survives a normal-shutdown cooldown reset.
    expect(store.get('/work/oversized')?.reason).toBe('oversized');
  });
});
