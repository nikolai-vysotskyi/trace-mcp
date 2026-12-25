import fg from 'fast-glob';
import picomatch from 'picomatch';
import type { TraceMcpConfig } from '../config.js';
import { logger } from '../logger.js';
import { descendantExcludeGlobs } from '../registry.js';
import { isSqliteSidecarPath } from '../utils/db-family.js';
import { isHotChurnPath } from '../utils/hot-churn.js';
import type { GitignoreMatcher } from '../utils/gitignore.js';
import type { TraceignoreMatcher } from '../utils/traceignore.js';
import type { WorkspaceInfo } from './monorepo.js';
import { getWorktreePlan, type WorktreePlan } from './worktree-dedup.js';
import { yieldToEventLoopFair } from '../utils/event-loop.js';

/** Inputs `collectFiles` needs, extracted out of `IndexingPipeline` so the
 *  glob+filter logic can be unit tested and read without the surrounding
 *  class's other lifecycle state. */
export interface FileCollectorParams {
  config: TraceMcpConfig;
  rootPath: string;
  workspaces: WorkspaceInfo[];
  traceignore: TraceignoreMatcher | undefined;
  /**
   * Root `.gitignore` matcher, or undefined when `ignore.gitignore` is off.
   * The watcher has always dropped git-ignored events; the full walk did not,
   * so vendored/generated trees landed in the index and in search results
   * (TRA-468). Same matcher, same stack, one behavior.
   */
  gitignore?: GitignoreMatcher | undefined;
  // Overridable for tests; defaults to the unlimited default (0 = no cap).
  maxFiles: number;
  /**
   * Whether to log a warning when `maxFiles` is exceeded.
   * Defaults to true. Background coverage reconcile probes set this to false
   * to avoid log spam during routine drift checks (TRA-2639).
   */
  warnOnTruncate?: boolean;
}

/**
 * What `collectFiles` resolved: the indexable paths plus whether the walk hit
 * `security.max_files` and was cut short (TRA-1664). Callers must treat a
 * truncated walk as partial — "not in scope" only means "past the cap" — and
 * surface it (IndexingResult → stats → UI) instead of reporting a whole index.
 */
export interface CollectFilesResult {
  /** Repo-relative file paths to index (at most `limit` entries). */
  files: string[];
  /** True when matches exceeded `maxFiles` and the list was cut to the cap. */
  truncated: boolean;
  /** Total matches before the cap (=== files.length when not truncated). */
  found: number;
  /** The `maxFiles` cap that was applied. */
  limit: number;
}

/**
 * Resolves the set of repo-relative file paths to index for a run, given the
 * project's include/exclude globs, workspace layout, and .traceignore rules.
 *
 * Moved out of `IndexingPipeline.collectFiles` verbatim (2026-07 complexity
 * reduction pass) — behavior must stay byte-identical to the original
 * private method; only `this.*` field reads became explicit parameters.
 */
export async function collectFiles(params: FileCollectorParams): Promise<CollectFilesResult> {
  const { config, rootPath, workspaces, traceignore, gitignore, maxFiles } = params;
  const traceignoreIgnore = traceignore?.toFastGlobIgnore() ?? [];
  // Most-specific registered project owns a path: skip files that live under a
  // registered descendant so an umbrella root doesn't index its child repos
  // into a second DB (the double-index churn behind #209).
  const ignore = [...config.exclude, ...traceignoreIgnore, ...descendantExcludeGlobs(rootPath)];
  // Nested linked worktrees: walk none of their copies, add back only the
  // files no indexed twin covers (see worktree-dedup.ts). Background coverage
  // probes (warnOnTruncate: false) may reuse a plan up to a minute old.
  const worktreePlan = await getWorktreePlan(rootPath, params.warnOnTruncate !== false);
  for (const [w, keep] of worktreePlan) if (keep) ignore.push(`${w.rel}/**`);

  // suppressErrors: a path component that matches a directory-shaped glob
  // but is actually a file (e.g. a stray `<ws>/test` FILE meeting the
  // `test/**` include) made fast-glob throw ENOTDIR and abort the whole
  // initial index, bricking the project in 'error' state. Traversal errors
  // (ENOTDIR/EACCES/ELOOP) must skip the entry, not kill indexing.
  // followSymbolicLinks: directory symlinks are not followed by default
  // (config.follow_symlinks) — cycle safety (issue #218, Ansible Molecule's
  // self-referential `roles/<role> -> ../../../` layout), consistent with
  // FileExtractor already skipping symlinked files.
  // TRA-3312: a plain `await fg(...)` buffers the entire walk before
  // resolving, so a large tree (a container root overlapping many
  // registered subprojects, or several projects force-reindexed at once
  // after a version bump) can run thousands of fast-glob readdir/match
  // continuations back-to-back without a single macrotask turn — long
  // enough to starve StallWatchdog's beat and trigger its 180s SIGKILL mid-walk,
  // with nothing logged because this walk runs before the first pipeline log
  // line. Stream and yield every 256 entries, same cadence already used by
  // the deep-glob fallback below.
  let entries: string[] = [];
  let primaryFound = 0;
  const primaryStream = fg.stream(config.include, {
    cwd: rootPath,
    ignore,
    dot: false,
    absolute: false,
    onlyFiles: true,
    suppressErrors: true,
    followSymbolicLinks: config.follow_symlinks,
  });
  for await (const entry of primaryStream) {
    entries.push(entry as string);
    primaryFound++;
    if (primaryFound % 256 === 0) await yieldToEventLoopFair();
  }

  const rootedPatterns = config.include.filter((p) => !p.startsWith('**/'));

  let wsMatched = false;
  // Monorepo / folder-of-projects: the directory-rooted include globs
  // (src/**, app/**, routes/**, ...) only match at the container root, so
  // nested subprojects are missed (e.g. `the/15carats/15carats-laravel/routes`).
  // When workspaces are detected, also discover files with those patterns
  // anchored to each workspace. Global `**/...` patterns already span the whole
  // tree, so only re-anchor the directory-rooted ones.
  if (workspaces.length > 0 && rootedPatterns.length > 0) {
    const wsPatterns = workspaces.flatMap((ws) => rootedPatterns.map((p) => `${ws.path}/${p}`));
    // TRA-2524: On 100+ workspaces, thousands of glob patterns in a single batch
    // hold the event loop for seconds. Chunk patterns into slices of 128 with fair yields.
    const CHUNK_PATTERNS = 128;
    const wsEntries: string[] = [];
    for (let i = 0; i < wsPatterns.length; i += CHUNK_PATTERNS) {
      if (i > 0) await yieldToEventLoopFair();
      const chunk = wsPatterns.slice(i, i + CHUNK_PATTERNS);
      const batch = await fg(chunk, {
        cwd: rootPath,
        ignore,
        dot: false,
        absolute: false,
        onlyFiles: true,
        suppressErrors: true,
        followSymbolicLinks: config.follow_symlinks,
      });
      wsEntries.push(...batch);
    }
    if (wsEntries.length > 0) {
      wsMatched = true;
      const merged = new Set(entries);
      for (const e of wsEntries) merged.add(e);
      entries = [...merged];
    }
  }

  // Workspace/monorepo fallback: the rooted patterns found nothing at the
  // project root, so all code is nested deeper (e.g. root/project/service/src/**,
  // or a repo checked out into a subdirectory of the registered project root).
  // Re-try those patterns with a `**/` prefix. Gated on the ROOTED patterns
  // having zero matches specifically — not on `entries.length === 0` overall,
  // which an unrelated GLOBAL pattern (e.g. `**/*.md` catching a stray
  // top-level README) can make non-zero even while every rooted pattern
  // missed completely, silently skipping this fallback and leaving the index
  // stuck at whatever the global patterns happened to touch.
  let deepTruncated = false;
  let deepFound = 0;

  if (rootedPatterns.length > 0) {
    const isRootedMatch = picomatch(rootedPatterns, { dot: true });
    // TRA-2639: wsEntries already matched rooted patterns inside detected workspaces.
    const rootedMatched = wsMatched || entries.some((e) => isRootedMatch(e));
    if (!rootedMatched) {
      const deepPatterns = rootedPatterns.map((p) => `**/${p}`);
      // TRA-2380: Bounded traversal for deep monorepo / subproject fallback.
      // Unbounded fg() walks deep node_modules, build caches, and nested trees,
      // collecting >120k files and holding the CPU for 6+ seconds.
      // 1. Pass deep: 5 — subprojects in umbrella checkouts rarely live deeper than 5 directory levels.
      // 2. Stream and break once entries reach maxFiles so fast-glob does not waste CPU.
      const deepEntries: string[] = [];
      const deepStream = fg.stream(deepPatterns, {
        cwd: rootPath,
        ignore,
        dot: false,
        absolute: false,
        onlyFiles: true,
        suppressErrors: true,
        followSymbolicLinks: config.follow_symlinks,
        deep: 5,
      });

      for await (const entry of deepStream) {
        deepFound++;
        if (deepFound % 256 === 0) await yieldToEventLoopFair();
        if (maxFiles <= 0 || deepEntries.length < maxFiles) {
          deepEntries.push(entry as string);
        } else {
          deepTruncated = true;
          (deepStream as NodeJS.EventEmitter & { destroy?: () => void }).destroy?.();
          break;
        }
      }

      if (deepEntries.length > 0) {
        logger.info(
          { count: deepEntries.length, root: rootPath },
          'Rooted include patterns found nothing at project root — using deep glob patterns',
        );
        const merged = new Set(entries);
        for (const e of deepEntries) merged.add(e);
        entries = [...merged];
      }
    }
  }

  entries = addWorktreePlanFiles(entries, worktreePlan, config);

  if (traceignore) {
    entries = entries.filter((e) => !traceignore.isIgnored(e));
  }

  // Applied after the deep/workspace fallbacks so those can't smuggle a
  // git-ignored tree back in. ponytail: root .gitignore only — nested
  // .gitignore files are not read, matching GitignoreMatcher's existing
  // contract and the watcher's. Upgrade both together if it ever matters.
  if (gitignore) {
    entries = entries.filter((e) => !gitignore.isIgnored(e));
  }

  // TRA-1943: SQLite sidecars (`*-wal`/`*-shm`/`*-journal`) are engine
  // scratch on a live DB, never source — and they blink in and out as the
  // engine checkpoints, so the full walk keeps handing the extractor paths
  // that die ENOENT on open. Drop them from the walk itself.
  entries = entries.filter((e) => !isSqliteSidecarPath(e));

  // TRA-2021: hot-churn runtime state (`gateway.heartbeat`, `cron/ticker_*`,
  // `cron/.tick.lock`) — rewritten every ~30 s, never source. Drop from the
  // walk itself so full reindexes never persist rows the watcher then
  // pointlessly refreshes on every tick.
  entries = entries.filter((e) => !isHotChurnPath(e));

  // TRA-2639: Sort entries deterministically before truncating to maxFiles.
  // Without sorting, filesystem traversal yields files in arbitrary order, causing
  // different slices to be chosen across runs, ballooning the index and triggering
  // coverage reconcile drift loops.
  entries.sort((a, b) => a.localeCompare(b));

  if ((maxFiles > 0 && entries.length > maxFiles) || deepTruncated) {
    const limit = maxFiles > 0 ? maxFiles : entries.length;
    if (params.warnOnTruncate !== false) {
      logger.warn(
        {
          projectRoot: rootPath,
          found: deepTruncated ? deepFound : entries.length,
          limit,
        },
        'File count exceeds limit — truncating. Increase security.max_files to index more.',
      );
    }
    return {
      files: maxFiles > 0 ? entries.slice(0, maxFiles) : entries,
      truncated: true,
      found: deepTruncated ? deepFound : entries.length,
      limit,
    };
  }

  return { files: entries, truncated: false, found: entries.length, limit: maxFiles };
}

/**
 * Append each planned worktree's files that the project's include /
 * exclude globs accept. A worktree is a checkout of its own repo, so the globs
 * are tried both against the worktree-relative path (`app/**` style rooted
 * patterns) and the root-relative one.
 */
function addWorktreePlanFiles(
  entries: string[],
  plan: WorktreePlan,
  config: TraceMcpConfig,
): string[] {
  if (plan.size === 0) return entries;
  const negatives = config.include.filter((p) => p.startsWith('!') && !p.startsWith('!('));
  const isIncluded = picomatch(
    config.include.filter((p) => !negatives.includes(p)),
    { dot: false },
  );
  const excludeGlobs = [...config.exclude, ...negatives.map((p) => p.slice(1))];
  const isExcluded = excludeGlobs.length ? picomatch(excludeGlobs, { dot: true }) : () => false;
  const merged = new Set(entries);
  for (const [w, keep] of plan) {
    if (!keep) continue;
    for (const sub of keep) {
      const full = `${w.rel}/${sub}`;
      if (!(isIncluded(sub) || isIncluded(full))) continue;
      if (isExcluded(sub) || isExcluded(full)) continue;
      merged.add(full);
    }
  }
  return [...merged];
}
