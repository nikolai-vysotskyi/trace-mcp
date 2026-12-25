/**
 * Persisted quarantine for project roots the daemon must not auto-load.
 *
 * `<data_dir>/quarantine.json` records two classes of roots (same file format
 * and semantics as the Rust daemon's `quarantine.rs`, so a data directory
 * stays readable if either daemon is used):
 *
 * - `oversized`: a root whose bounded preflight walk exceeded a hard cap:
 *   an explicit `security.max_files` / `security.max_total_bytes` override
 *   (0 disables) or, when unset, the hard ceiling (1,000,000 files / 64 GiB).
 *   It stays quarantined until an explicit `POST /api/projects`,
 *   `POST /api/projects/reindex`, `POST /api/projects/raise-limit`, explicit
 *   CLI `add`/`init`, or removal clears it.
 * - `heap_pressure`: roots that were resident/indexing when the daemon shut
 *   down under heap pressure. The next startup excludes them from eager load
 *   so a memory-heavy project cannot drive a restart loop. A normal
 *   (non-pressure) shutdown clears these entries, matching "normal restarts
 *   reset cooldown".
 *
 * Writes are atomic (temp file + rename via `atomicWriteJson`) so a crash
 * mid-write never leaves a corrupt quarantine that would let an offender load
 * again.
 */
import fs from 'node:fs';
import path from 'node:path';
import { TRACE_MCP_HOME } from '../global.js';
import { logger } from '../logger.js';
import { atomicWriteJson } from '../utils/atomic-write.js';

export const QUARANTINE_FILENAME = 'quarantine.json';
export const QUARANTINE_VERSION = 1;

export type QuarantineReason = 'oversized' | 'heap_pressure';

export interface QuarantineEntry {
  root: string;
  reason: QuarantineReason;
  message: string;
  quarantinedAt: string;
}

interface QuarantineFile {
  version: number;
  entries: Record<string, QuarantineEntry>;
}

/**
 * Path-alias comparison for `/private` prefixes (macOS `/tmp` -> `/private/tmp`,
 * `/var` -> `/private/var`) and Windows case-insensitivity. Mirrors the Rust
 * quarantine's `same_path` matching so an entry written under one spelling is
 * found under the other.
 */
function samePath(a: string, b: string): boolean {
  const normA = path.resolve(a);
  const normB = path.resolve(b);
  const check = (x: string, y: string): boolean =>
    process.platform === 'win32' ? x.toLowerCase() === y.toLowerCase() : x === y;
  if (check(normA, normB)) return true;
  const unprivA = normA.startsWith('/private/') ? normA.slice('/private'.length) : null;
  const unprivB = normB.startsWith('/private/') ? normB.slice('/private'.length) : null;
  if (unprivA && check(unprivA, normB)) return true;
  if (unprivB && check(normA, unprivB)) return true;
  if (unprivA && unprivB && check(unprivA, unprivB)) return true;
  return false;
}

function isValidEntry(value: unknown): value is QuarantineEntry {
  if (!value || typeof value !== 'object') return false;
  const entry = value as Record<string, unknown>;
  return (
    typeof entry.root === 'string' &&
    (entry.reason === 'oversized' || entry.reason === 'heap_pressure') &&
    typeof entry.message === 'string' &&
    typeof entry.quarantinedAt === 'string'
  );
}

function readEntries(filePath: string): Map<string, QuarantineEntry> {
  const entries = new Map<string, QuarantineEntry>();
  let raw: string;
  try {
    raw = fs.readFileSync(filePath, 'utf-8');
  } catch {
    return entries; // missing or unreadable — start empty
  }
  try {
    const parsed = JSON.parse(raw) as Partial<QuarantineFile>;
    if (!parsed || parsed.version !== QUARANTINE_VERSION) {
      logger.warn(
        { path: filePath, version: parsed?.version },
        'Ignoring quarantine file with unknown version',
      );
      return entries;
    }
    const rawEntries = parsed.entries;
    if (!rawEntries || typeof rawEntries !== 'object' || Array.isArray(rawEntries)) {
      logger.warn({ path: filePath }, 'Ignoring corrupt quarantine file (entries not an object)');
      return entries;
    }
    for (const [key, value] of Object.entries(rawEntries)) {
      if (!isValidEntry(value)) {
        logger.warn({ path: filePath, key }, 'Ignoring corrupt quarantine file (invalid entry)');
        return new Map();
      }
      entries.set(path.resolve(key), value);
    }
    return entries;
  } catch (err) {
    logger.warn({ path: filePath, err: String(err) }, 'Ignoring corrupt quarantine file');
    return new Map();
  }
}

/**
 * In-process handle for `<data_dir>/quarantine.json`.
 *
 * Mirrors the Rust `QuarantineStore`: `get` matches exact or `/private`-alias
 * spellings, writes roll back in memory when persistence fails, and `clear`
 * removes one root while `clearReason` resets a whole cooldown class.
 */
export class QuarantineStore {
  private readonly entries: Map<string, QuarantineEntry>;

  constructor(private readonly filePath: string) {
    this.entries = readEntries(filePath);
  }

  /** Load the persisted quarantine for `dataDir`. Missing/corrupt reads empty. */
  static load(dataDir: string): QuarantineStore {
    return new QuarantineStore(path.join(path.resolve(dataDir), QUARANTINE_FILENAME));
  }

  get path(): string {
    return this.filePath;
  }

  /** Entry for `root` (exact or `/private` alias match). */
  get(root: string): QuarantineEntry | undefined {
    const key = path.resolve(root);
    const exact = this.entries.get(key);
    if (exact) return { ...exact };
    for (const entry of this.entries.values()) {
      if (samePath(entry.root, key)) return { ...entry };
    }
    return undefined;
  }

  contains(root: string): boolean {
    return this.get(root) !== undefined;
  }

  list(): QuarantineEntry[] {
    return [...this.entries.values()].map((entry) => ({ ...entry }));
  }

  roots(): string[] {
    return [...this.entries.values()].map((entry) => entry.root);
  }

  /**
   * Record `root` as quarantined and persist. Overwrites an existing entry for
   * the same root (e.g. a heap-pressure cooldown that later hit a limit).
   */
  quarantine(root: string, reason: QuarantineReason, message: string): QuarantineEntry {
    const key = path.resolve(root);
    const entry: QuarantineEntry = {
      root: key,
      reason,
      message,
      quarantinedAt: new Date().toISOString(),
    };
    const previous = this.entries.get(key);
    this.entries.set(key, entry);
    if (!this.persist()) {
      if (previous) this.entries.set(key, previous);
      else this.entries.delete(key);
      logger.error(
        { projectRoot: entry.root, path: this.filePath },
        'Failed to persist quarantine entry',
      );
    }
    return { ...entry };
  }

  /**
   * Clear quarantine for one root (explicit reindex/add or removal).
   * Returns true when an entry was removed.
   */
  clear(root: string): boolean {
    const key = path.resolve(root);
    let lookup: string | undefined;
    if (this.entries.has(key)) {
      lookup = key;
    } else {
      for (const [entryKey, entry] of this.entries) {
        if (samePath(entry.root, key)) {
          lookup = entryKey;
          break;
        }
      }
    }
    if (lookup === undefined) return false;
    const previous = this.entries.get(lookup);
    if (!previous) return false;
    this.entries.delete(lookup);
    if (!this.persist()) {
      this.entries.set(lookup, previous);
      logger.error({ projectRoot: key, path: this.filePath }, 'Failed to persist quarantine clear');
      return false;
    }
    return true;
  }

  /** Clear every entry with `reason`. Returns how many were removed. */
  clearReason(reason: QuarantineReason): number {
    const removed: Array<[string, QuarantineEntry]> = [];
    for (const [key, entry] of [...this.entries]) {
      if (entry.reason === reason) {
        this.entries.delete(key);
        removed.push([key, entry]);
      }
    }
    if (removed.length === 0) return 0;
    if (!this.persist()) {
      for (const [key, entry] of removed) this.entries.set(key, entry);
      logger.error({ reason, path: this.filePath }, 'Failed to persist quarantine reset');
      return 0;
    }
    return removed.length;
  }

  private persist(): boolean {
    try {
      fs.mkdirSync(path.dirname(this.filePath), { recursive: true });
      const sorted = Object.fromEntries(
        [...this.entries.entries()].sort(([a], [b]) => a.localeCompare(b)),
      );
      atomicWriteJson(this.filePath, {
        version: QUARANTINE_VERSION,
        entries: sorted,
      } satisfies QuarantineFile);
      return true;
    } catch {
      return false;
    }
  }
}

/** Thrown when an automatic/lazy load targets a quarantined root. */
export class ProjectQuarantinedError extends Error {
  readonly code = 'PROJECT_QUARANTINED';
  constructor(
    readonly root: string,
    readonly entry: QuarantineEntry,
  ) {
    super(`Project is quarantined (${entry.reason}): ${entry.message}`);
    this.name = 'ProjectQuarantinedError';
  }
}

export const HEAP_PRESSURE_QUARANTINE_MESSAGE =
  'resident at heap-pressure restart; excluded from eager load until explicit reindex/add or a normal restart';

/** Mark every resident root as a `heap_pressure` cooldown entry. Returns count. */
export function quarantineHeapPressureRoots(
  store: QuarantineStore,
  roots: readonly string[],
): number {
  for (const root of roots) {
    store.quarantine(root, 'heap_pressure', HEAP_PRESSURE_QUARANTINE_MESSAGE);
  }
  return roots.length;
}

/** Clear every `heap_pressure` cooldown entry (normal shutdown resets them). */
export function resetHeapPressureQuarantine(store: QuarantineStore): number {
  return store.clearReason('heap_pressure');
}

let cached: { dataDir: string; store: QuarantineStore } | null = null;

/** Shared store for the current process's data dir (`TRACE_MCP_HOME`). */
export function getQuarantineStore(): QuarantineStore {
  if (!cached || cached.dataDir !== TRACE_MCP_HOME) {
    cached = { dataDir: TRACE_MCP_HOME, store: QuarantineStore.load(TRACE_MCP_HOME) };
  }
  return cached.store;
}

/** Test helper: drop the cached store so the next call re-reads from disk. */
export function resetQuarantineStoreCache(): void {
  cached = null;
}
