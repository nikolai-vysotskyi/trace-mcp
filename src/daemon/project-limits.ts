/**
 * Bounded preflight walk for project roots.
 *
 * Mirrors the Rust daemon's `trace-index::check_repo_limits`: before a project
 * is registered, its DB opened or a watcher started, count regular non-hidden
 * files and the bytes the indexer would read, stopping as soon as a limit is
 * tripped. Oversized roots are quarantined deterministically instead of being
 * half-indexed and retried on every boot.
 *
 * The walk mirrors the indexer's skip rules: hidden entries, symlinks,
 * default/config ignored directories, and files larger than
 * `security.max_file_size_bytes` (counted toward `max_files` but not toward
 * the total-bytes cap because the indexer skips them).
 */
import fs from 'node:fs';
import path from 'node:path';
import type { TraceMcpConfig } from '../config.js';
import { PROJECT_LOCAL_DIRNAME } from '../shared/paths.js';
import { yieldToEventLoopFair } from '../utils/event-loop.js';
import { DEFAULT_MAX_FILE_SIZE } from '../utils/security.js';

export const DEFAULT_MAX_FILES = 10_000;
/** Default total-bytes cap accepted for one root (same as Rust `DEFAULT_MAX_TOTAL_BYTES`). */
export const DEFAULT_MAX_TOTAL_BYTES = 1024 * 1024 * 1024;

/**
 * Directories skipped by default, aligned with the Rust walker's
 * `DEFAULT_IGNORED_DIRS` plus the TS traceignore defaults. Hidden entries are
 * skipped by the walk anyway; the non-dot names are the ones that matter.
 */
export const DEFAULT_IGNORED_DIRS: readonly string[] = [
  '.git',
  '.hg',
  '.svn',
  'node_modules',
  'target',
  'dist',
  'build',
  'out',
  '.next',
  '.nuxt',
  '.output',
  '.svelte-kit',
  '.turbo',
  '.cache',
  '.parcel-cache',
  '.venv',
  'venv',
  '__pycache__',
  'vendor',
  'coverage',
  PROJECT_LOCAL_DIRNAME,
  '.trace',
];

export type LimitKind = 'files' | 'total_bytes';

export interface RepoLimits {
  /** Maximum number of non-hidden regular files (0 disables the check). */
  maxFiles: number;
  /** Maximum sum of bytes for files within maxFileBytes (0 disables). */
  maxTotalBytes: number;
}

export interface LimitBreach {
  kind: LimitKind;
  /** Lower-bound count observed when the walk stopped (exceeds `limit`). */
  found: number;
  limit: number;
  /** Human-readable reason stored on the quarantined project. */
  message: string;
}

export interface RepoLimitCheck {
  files: number;
  totalBytes: number;
  oversizedFiles: number;
  breach: LimitBreach | null;
  /** False when a directory/entry could not be inspected. */
  complete: boolean;
}

export interface ProjectLimitConfig {
  ignoredDirs: string[];
  maxFileBytes: number;
  limits: RepoLimits;
}

export interface CheckRepoLimitsOptions extends ProjectLimitConfig {
  /** Yield to the event loop every N directory entries (default 256). */
  yieldEvery?: number;
}

function limitBreachMessage(kind: LimitKind, found: number, limit: number): string {
  return kind === 'files'
    ? `file count exceeds security.max_files limit (at least ${found} found, limit ${limit})`
    : `repository size exceeds the total-bytes cap (at least ${found} bytes, limit ${limit})`;
}

function breach(kind: LimitKind, found: number, limit: number): LimitBreach {
  return { kind, found, limit, message: limitBreachMessage(kind, found, limit) };
}

function positiveOr(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : fallback;
}

/**
 * Resolve the effective preflight limits and directory skip list for a
 * project config. Mirrors Rust's `ignored_directory_names()` (plain directory
 * segments from `ignore.directories` and the `**\/<seg>/**` shape of
 * `exclude` patterns, appended to the built-in skip list). `security.max_files`
 * and `security.max_total_bytes` both accept per-project overrides.
 */
export function projectLimitConfig(config: TraceMcpConfig | null | undefined): ProjectLimitConfig {
  const ignored = new Set<string>(DEFAULT_IGNORED_DIRS);
  if (config) {
    for (const raw of config.ignore?.directories ?? []) {
      const name = raw.trim().replace(/^[/\\]+|[/\\]+$/g, '');
      if (name && !/[*?/\\]/.test(name)) ignored.add(name);
    }
    for (const raw of config.exclude ?? []) {
      let pattern = raw.trim();
      if (pattern.startsWith('**/')) pattern = pattern.slice(3);
      else if (pattern.startsWith('*/')) pattern = pattern.slice(2);
      if (pattern.endsWith('/**')) pattern = pattern.slice(0, -3);
      else if (pattern.endsWith('/*')) pattern = pattern.slice(0, -2);
      const last = pattern.split('/').pop() ?? pattern;
      if (last && last !== '.' && !/[*?]/.test(last)) ignored.add(last);
    }
  }
  return {
    ignoredDirs: [...ignored],
    maxFileBytes: positiveOr(config?.security?.max_file_size_bytes, DEFAULT_MAX_FILE_SIZE),
    limits: {
      maxFiles: positiveOr(config?.security?.max_files, DEFAULT_MAX_FILES),
      maxTotalBytes: positiveOr(config?.security?.max_total_bytes, DEFAULT_MAX_TOTAL_BYTES),
    },
  };
}

/**
 * Bounded preflight walk: count regular non-hidden, non-ignored files and the
 * bytes the indexer would read, stopping as soon as `limits` is exceeded.
 */
export async function checkRepoLimits(
  root: string,
  options: CheckRepoLimitsOptions,
): Promise<RepoLimitCheck> {
  let rootStat: fs.Stats;
  try {
    rootStat = await fs.promises.stat(root);
  } catch {
    throw new Error(`Project root does not exist: ${root}`);
  }
  if (!rootStat.isDirectory()) {
    throw new Error(`Project root is not a directory: ${root}`);
  }
  const ignored = new Set(options.ignoredDirs);
  const yieldEvery = options.yieldEvery ?? 256;
  const check: RepoLimitCheck = {
    files: 0,
    totalBytes: 0,
    oversizedFiles: 0,
    breach: null,
    complete: true,
  };
  let visited = 0;

  const measureDir = async (dir: string, isRoot: boolean): Promise<void> => {
    if (check.breach) return;
    let entries: fs.Dirent[];
    try {
      entries = await fs.promises.readdir(dir, { withFileTypes: true });
    } catch (err) {
      if (isRoot) throw err;
      check.complete = false;
      return;
    }
    // Sorted deterministic order: the breach's `found` count must be stable
    // across runs for the same tree (same as the Rust walker).
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      if (check.breach) break;
      visited++;
      if (yieldEvery > 0 && visited % yieldEvery === 0) {
        await yieldToEventLoopFair();
      }
      const name = entry.name;
      if (name.startsWith('.')) continue;
      if (entry.isSymbolicLink()) continue;
      const full = path.join(dir, name);
      if (entry.isDirectory()) {
        if (ignored.has(name)) continue;
        await measureDir(full, false);
        continue;
      }
      if (!entry.isFile()) continue;
      check.files++;
      if (options.limits.maxFiles > 0 && check.files > options.limits.maxFiles) {
        check.breach = breach('files', check.files, options.limits.maxFiles);
        break;
      }
      let size: number;
      try {
        size = (await fs.promises.lstat(full)).size;
      } catch {
        check.complete = false;
        continue;
      }
      if (size > options.maxFileBytes) {
        check.oversizedFiles++;
        continue;
      }
      check.totalBytes += size;
      if (options.limits.maxTotalBytes > 0 && check.totalBytes > options.limits.maxTotalBytes) {
        check.breach = breach('total_bytes', check.totalBytes, options.limits.maxTotalBytes);
        break;
      }
    }
  };

  await measureDir(root, true);
  return check;
}

/** Convenience wrapper resolving limits from a project config. */
export async function checkProjectLimits(
  root: string,
  config: TraceMcpConfig | null | undefined,
): Promise<RepoLimitCheck> {
  return checkRepoLimits(root, projectLimitConfig(config));
}

/** Thrown by project loading when the preflight breached a root limit. */
export class ProjectLimitExceededError extends Error {
  readonly code = 'PROJECT_LIMIT_EXCEEDED';
  constructor(
    readonly root: string,
    readonly breach: LimitBreach,
  ) {
    super(breach.message);
    this.name = 'ProjectLimitExceededError';
  }
}
