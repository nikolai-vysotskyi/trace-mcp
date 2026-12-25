/**
 * Bounded preflight walk for project roots.
 *
 * Mirrors the Rust daemon's `trace-index::check_repo_limits`: before a project
 * is registered, its DB opened or a watcher started, count the files the
 * indexer would read and their bytes, stopping as soon as a hard limit is
 * tripped. Roots are judged against their effective caps — an explicit
 * `security.max_files` / `security.max_total_bytes` override (including 0,
 * which disables that check), or otherwise a hard ceiling well above the
 * advisory defaults. A root between the default and the hard ceiling is
 * allowed to index and carries a warning instead of being quarantined;
 * a root beyond the hard ceiling (or an explicit override) is quarantined
 * deterministically instead of being half-indexed and retried on every boot.
 *
 * The walk mirrors the indexer's skip rules: hidden entries, symlinks,
 * default/config ignored directories, the project include/exclude globs,
 * root `.traceignore`/`ignore.patterns` and root `.gitignore`, and files
 * larger than `security.max_file_size_bytes` (counted toward `max_files`
 * but not toward the total-bytes cap because the indexer skips them).
 */
import fs from 'node:fs';
import path from 'node:path';
import picomatch from 'picomatch';
import type { TraceMcpConfig } from '../config.js';
import {
  DEFAULT_MAX_FILES,
  DEFAULT_MAX_TOTAL_BYTES,
  HARD_MAX_FILES,
  HARD_MAX_TOTAL_BYTES,
  type RepoLimitValues,
  resolveLimitPolicy,
} from '../shared/limits.js';
import { PROJECT_LOCAL_DIRNAME } from '../shared/paths.js';
import { yieldToEventLoopFair } from '../utils/event-loop.js';
import { GitignoreMatcher } from '../utils/gitignore.js';
import { DEFAULT_MAX_FILE_SIZE } from '../utils/security.js';
import { TraceignoreMatcher } from '../utils/traceignore.js';

export { DEFAULT_MAX_FILES, DEFAULT_MAX_TOTAL_BYTES, HARD_MAX_FILES, HARD_MAX_TOTAL_BYTES };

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
  '.claude',
  '.cursor',
  '.windsurf',
  '.codeium',
  '.aider',
  '.copilot',
  '.amp',
  '.factory',
  '.junie',
  '.codex',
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
  /** Human-readable, actionable reason stored on the quarantined project. */
  message: string;
}

export interface LimitWarning {
  kind: LimitKind;
  /** Total count observed by the completed walk. */
  found: number;
  /** Advisory default threshold that was exceeded. */
  limit: number;
  message: string;
}

export interface RepoLimitCheck {
  files: number;
  totalBytes: number;
  oversizedFiles: number;
  breach: LimitBreach | null;
  /** Set when the root exceeds an advisory default but fits the hard cap. */
  warning: LimitWarning | null;
  /** False when a directory/entry could not be inspected. */
  complete: boolean;
}

export interface ProjectLimitConfig {
  ignoredDirs: string[];
  maxFileBytes: number;
  limits: RepoLimits;
  /** Advisory thresholds when a limit came from the default (0 = none). */
  advisory?: RepoLimits;
  /** Project include globs; undefined/empty indexes every eligible file. */
  include?: string[];
  exclude?: string[];
  ignoreDirectories?: string[];
  ignorePatterns?: string[];
  ignoreGitignore?: boolean;
  /** Declared multi-root children used to anchor rooted include patterns. */
  children?: string[];
}

export interface CheckRepoLimitsOptions extends ProjectLimitConfig {
  /** Yield to the event loop every N directory entries (default 256). */
  yieldEvery?: number;
}

function formatGiB(bytes: number): string {
  const gib = bytes / (1024 * 1024 * 1024);
  return Number.isInteger(gib) ? `${gib} GiB` : `${gib.toFixed(1)} GiB`;
}

function limitBreachMessage(kind: LimitKind, found: number, limit: number): string {
  return kind === 'files'
    ? `file count exceeds security.max_files limit (at least ${found} found, limit ${limit}). ` +
        'Raise security.max_files for this project in config (or set it to 0 to disable the check) and reindex.'
    : `repository size exceeds the total-bytes cap (at least ${found} bytes, limit ${limit} = ${formatGiB(limit)}). ` +
        'Raise security.max_total_bytes for this project in config (or set it to 0 to disable the check) and reindex.';
}

function breach(kind: LimitKind, found: number, limit: number): LimitBreach {
  return { kind, found, limit, message: limitBreachMessage(kind, found, limit) };
}

function positiveOr(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : fallback;
}

/** Convert a root/child pair to a forward-slash root-relative directory. */
function relativeChild(root: string, child: string): string | null {
  const absChild = path.isAbsolute(child) ? path.resolve(child) : path.resolve(root, child);
  const rel = path.relative(path.resolve(root), absChild);
  if (!rel || rel.startsWith('..') || path.isAbsolute(rel)) return null;
  return rel.split(path.sep).join('/');
}

/**
 * Resolve the effective preflight limits, advisory floors and directory skip
 * list for a project config. Mirrors Rust's `ignored_directory_names()`
 * (plain directory segments from `ignore.directories` and the
 * `**\/<seg>/**` shape of `exclude` patterns, appended to the built-in skip
 * list). `security.max_files` and `security.max_total_bytes` both accept
 * per-project overrides; `0` disables that check.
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
      if (pattern.startsWith('!')) continue;
      if (pattern.startsWith('**/')) pattern = pattern.slice(3);
      else if (pattern.startsWith('*/')) pattern = pattern.slice(2);
      if (pattern.endsWith('/**')) pattern = pattern.slice(0, -3);
      else if (pattern.endsWith('/*')) pattern = pattern.slice(0, -2);
      const last = pattern.split('/').pop() ?? pattern;
      if (last && last !== '.' && !/[*?]/.test(last)) ignored.add(last);
    }
  }
  const policy = resolveLimitPolicy(config?.security);
  return {
    ignoredDirs: [...ignored],
    maxFileBytes: positiveOr(config?.security?.max_file_size_bytes, DEFAULT_MAX_FILE_SIZE),
    limits: policy.limits,
    advisory: policy.advisory,
    include: config?.include,
    exclude: config?.exclude,
    ignoreDirectories: config?.ignore?.directories,
    ignorePatterns: config?.ignore?.patterns,
    ignoreGitignore: config?.ignore?.gitignore !== false,
    children: config?.children,
  };
}

type Matcher = (input: string) => boolean;

const EMPTY_MATCHER: Matcher = () => false;

function compile(patterns: string[]): Matcher {
  if (patterns.length === 0) return EMPTY_MATCHER;
  return picomatch(patterns, { dot: false });
}

function isNegativePattern(pattern: string): boolean {
  return pattern.startsWith('!') && !pattern.startsWith('!(');
}

function matchesDirOrSelf(matcher: Matcher, rel: string): boolean {
  if (matcher(rel)) return true;
  let index = rel.indexOf('/');
  while (index !== -1) {
    if (matcher(rel.slice(0, index))) return true;
    index = rel.indexOf('/', index + 1);
  }
  return false;
}

interface PreflightFilter {
  includeUnrestricted: boolean;
  includePositives: Matcher;
  includeNegatives: Matcher;
  includeRooted: Matcher;
  includeWorkspace: Matcher;
  includeDeep: Matcher;
  hasRooted: boolean;
  excludePositives: Matcher;
  excludeNegatives: Matcher;
  traceignore?: TraceignoreMatcher;
  gitignore?: GitignoreMatcher;
}

function buildPreflightFilter(root: string, options: CheckRepoLimitsOptions): PreflightFilter {
  const include = options.include ?? [];
  const exclude = options.exclude ?? [];
  const includePos: string[] = [];
  const includeNeg: string[] = [];
  for (const pattern of include) {
    if (isNegativePattern(pattern)) includeNeg.push(pattern.slice(1));
    else includePos.push(pattern);
  }
  const excludePos: string[] = [];
  const excludeNeg: string[] = [];
  for (const pattern of exclude) {
    if (pattern.startsWith('!')) excludeNeg.push(pattern.slice(1));
    else excludePos.push(pattern);
  }
  const rooted: string[] = [];
  const deep: string[] = [];
  for (const pattern of includePos) {
    if (pattern.startsWith('**/')) continue;
    const clean = pattern.replace(/^\.\//, '').replace(/^\//, '');
    if (!clean) continue;
    rooted.push(clean);
    deep.push(`**/${clean}`);
  }
  const workspaces: string[] = [];
  for (const child of options.children ?? []) {
    const rel = relativeChild(root, child);
    if (rel && !workspaces.includes(rel)) workspaces.push(rel);
  }
  const workspaceAnchored = workspaces.flatMap((ws) => rooted.map((p) => `${ws}/${p}`));
  const ignoreConfig: { directories?: string[]; patterns?: string[] } = {};
  if (options.ignoreDirectories) ignoreConfig.directories = options.ignoreDirectories;
  if (options.ignorePatterns) ignoreConfig.patterns = options.ignorePatterns;
  return {
    includeUnrestricted: includePos.length === 0 && includeNeg.length === 0,
    includePositives: compile(includePos),
    includeNegatives: compile(includeNeg),
    includeRooted: compile(rooted),
    includeWorkspace: compile(workspaceAnchored),
    includeDeep: compile(deep),
    hasRooted: rooted.length > 0,
    excludePositives: compile(excludePos),
    excludeNegatives: compile(excludeNeg),
    traceignore: new TraceignoreMatcher(root, {
      directories: ignoreConfig.directories,
      patterns: ignoreConfig.patterns,
    }),
    gitignore: options.ignoreGitignore === false ? undefined : new GitignoreMatcher(root),
  };
}

/** Bounded preflight walk with indexer-equivalent eligibility filtering. */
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
  const filter = buildPreflightFilter(root, options);
  const advisory: RepoLimits = options.advisory ?? { maxFiles: 0, maxTotalBytes: 0 };
  let visited = 0;

  const measurePass = async (
    includeDeep: boolean,
  ): Promise<{
    check: RepoLimitCheck;
    rootedSeen: boolean;
  }> => {
    const check: RepoLimitCheck = {
      files: 0,
      totalBytes: 0,
      oversizedFiles: 0,
      breach: null,
      warning: null,
      complete: true,
    };
    let rootedSeen = false;

    const excluded = (rel: string): boolean => {
      if (filter.excludeNegatives(rel)) return false;
      return matchesDirOrSelf(filter.excludePositives, rel);
    };

    const includeMatches = (rel: string): boolean => {
      if (filter.includeUnrestricted) return true;
      if (filter.includeNegatives(rel)) return false;
      if (filter.includePositives(rel)) return true;
      if (filter.includeWorkspace(rel)) return true;
      if (includeDeep && filter.includeDeep(rel) && rel.split('/').filter(Boolean).length <= 5) {
        return true;
      }
      return false;
    };

    const measureDir = async (dir: string, relDir: string, isRoot: boolean): Promise<void> => {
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
        const rel = relDir ? `${relDir}/${name}` : name;
        if (entry.isDirectory()) {
          if (ignored.has(name)) continue;
          if (excluded(rel)) continue;
          await measureDir(full, rel, false);
          continue;
        }
        if (!entry.isFile()) continue;
        // Post-filter eligibility: exclude globs, .traceignore/ignore.patterns
        // and root .gitignore apply to files exactly as in collectFiles().
        if (excluded(rel)) continue;
        if (
          filter.hasRooted &&
          !filter.includeNegatives(rel) &&
          (filter.includeRooted(rel) || filter.includeWorkspace(rel))
        ) {
          rootedSeen = true;
        }
        if (!includeMatches(rel)) continue;
        if (filter.traceignore?.isIgnored(rel)) continue;
        if (filter.gitignore?.isIgnored(rel)) continue;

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

    await measureDir(root, '', true);
    return { check, rootedSeen };
  };

  let { check, rootedSeen } = await measurePass(false);
  if (!check.breach && filter.hasRooted && !rootedSeen) {
    ({ check } = await measurePass(true));
  }
  if (!check.breach) {
    if (advisory.maxFiles > 0 && check.files > advisory.maxFiles) {
      check.warning = {
        kind: 'files',
        found: check.files,
        limit: advisory.maxFiles,
        message:
          `repository has ${check.files} files, above the default security.max_files (${advisory.maxFiles}); ` +
          `indexing continues under the ${options.limits.maxFiles}-file hard ceiling. ` +
          'Set security.max_files for this project in config to tune the cap (0 disables it).',
      };
    } else if (advisory.maxTotalBytes > 0 && check.totalBytes > advisory.maxTotalBytes) {
      check.warning = {
        kind: 'total_bytes',
        found: check.totalBytes,
        limit: advisory.maxTotalBytes,
        message:
          `repository has ${formatGiB(check.totalBytes)} of indexable files, above the default security.max_total_bytes ` +
          `(${formatGiB(advisory.maxTotalBytes)}); indexing continues under the ${formatGiB(options.limits.maxTotalBytes)} hard ceiling. ` +
          'Set security.max_total_bytes for this project in config to tune the cap (0 disables it).',
      };
    }
  }
  return check;
}

/** Convenience wrapper resolving limits and filters from a project config. */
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

export type { RepoLimitValues };
