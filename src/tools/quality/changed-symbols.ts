/**
 * Changed Symbols — maps git diff to affected symbols.
 * Parses `git diff` unified output, maps changed line ranges to indexed symbols.
 *
 * Performance: Single `git diff` call, single batch SQL for symbol lookup per file.
 */
import { execFileSync } from 'node:child_process';
import type { Store } from '../../db/store.js';
import type { SymbolRow } from '../../db/types.js';
import { err, ok, type TraceMcpResult } from '../../errors.js';
import { contentHash, initContentHasher } from '../../util/hash.js';
import { findUnsafeRef, isSafeGitRef, safeGitEnv } from '../../utils/git-env.js';

export type ChangeKind = 'added' | 'modified' | 'removed' | 'renamed';

export interface ChangedSymbolEntry {
  symbolId: string;
  name: string;
  kind: string;
  fqn: string | null;
  file: string;
  changeKind: ChangeKind;
  linesChanged: number;
  blastRadius?: number;
}

export interface ChangedSymbolsResult {
  since: string;
  until: string;
  changedFiles: number;
  changedSymbols: ChangedSymbolEntry[];
  summary: { added: number; modified: number; removed: number; renamed: number };
  /**
   * Files whose indexed content_hash no longer matches the git blob at the
   * ref we joined against — the index was built on a different tree, so
   * their symbols were excluded rather than joined against stale spans.
   * Reindex these files and retry for full coverage.
   */
  staleFiles: string[];
}

interface ChangedSymbolsOptions {
  since?: string;
  until?: string;
  includeBlastRadius?: boolean;
  maxBlastDepth?: number;
  defaultBaseBranch?: string;
}

interface DiffHunk {
  file: string;
  newStart: number;
  newCount: number;
  filter: string; // A, M, D, R
}

/**
 * Read the remote's default branch via the local `refs/remotes/origin/HEAD`
 * symref (set by `git clone` / `git remote set-head origin -a`). Returns
 * e.g. "origin/main". Undefined if unset or no `origin` remote.
 */
function detectOriginHeadBranch(rootPath: string): string | undefined {
  try {
    // rootPath is ctx.projectRoot, the server's own trusted indexing root
    // set at startup — never a per-request value — same pattern already
    // used unflagged as `cwd` throughout this file (see compareBranches).
    const gitOpts = {
      cwd: rootPath, // codeql[js/path-injection]: see trust note above
      encoding: 'utf-8' as const,
      timeout: 5_000,
      env: safeGitEnv(),
      stdio: 'pipe' as const,
    };
    const ref = execFileSync(
      'git',
      ['symbolic-ref', '--quiet', '--short', 'refs/remotes/origin/HEAD'],
      gitOpts,
    ).trim();
    return ref || undefined;
  } catch {
    return undefined;
  }
}

/**
 * Read the current branch's configured upstream (e.g. "origin/develop").
 * Undefined if HEAD is detached or has no upstream configured.
 */
function detectUpstreamBranch(rootPath: string): string | undefined {
  try {
    // rootPath is ctx.projectRoot, the server's own trusted indexing root
    // set at startup — never a per-request value — same pattern already
    // used unflagged as `cwd` throughout this file (see compareBranches).
    const gitOpts = {
      cwd: rootPath, // codeql[js/path-injection]: see trust note above
      encoding: 'utf-8' as const,
      timeout: 5_000,
      env: safeGitEnv(),
      stdio: 'pipe' as const,
    };
    const ref = execFileSync(
      'git',
      ['rev-parse', '--abbrev-ref', '--symbolic-full-name', '@{upstream}'],
      gitOpts,
    ).trim();
    return ref || undefined;
  } catch {
    return undefined;
  }
}

/**
 * Auto-detect the base branch and return merge-base with the target ref.
 * Priority: configured defaultBaseBranch (exclusive, no further fallback)
 * → origin/HEAD symref → current branch's upstream → "main" → "master" → err.
 * The origin/HEAD and upstream probes cover repos whose default branch is
 * neither "main" nor "master" (e.g. "develop", "trunk").
 */
function detectBaseBranch(
  rootPath: string,
  until: string,
  defaultBaseBranch?: string,
): TraceMcpResult<{ base: string; mergeBase: string }> {
  // `until` is already validated by the caller; defend against accidental
  // misuse if a future caller wires it up wrong.
  if (!isSafeGitRef(until)) {
    return err({
      code: 'VALIDATION_ERROR',
      message: `Invalid "until" ref: ${JSON.stringify(until)}.`,
    });
  }

  const candidates: string[] = [];
  if (defaultBaseBranch) {
    candidates.push(defaultBaseBranch);
  } else {
    const originHead = detectOriginHeadBranch(rootPath);
    if (originHead) candidates.push(originHead);
    const upstream = detectUpstreamBranch(rootPath);
    if (upstream) candidates.push(upstream);
    candidates.push('main', 'master');
  }

  const tried: string[] = [];
  for (const candidate of candidates) {
    if (!isSafeGitRef(candidate) || tried.includes(candidate)) continue;
    tried.push(candidate);
    try {
      const mergeBase = execFileSync('git', ['merge-base', candidate, until], {
        cwd: rootPath,
        encoding: 'utf-8',
        timeout: 10_000,
        env: safeGitEnv(),
        stdio: 'pipe',
      }).trim();
      return ok({ base: candidate, mergeBase });
    } catch {
      // try next candidate
    }
  }

  const triedStr = tried.map((c) => `"${c}"`).join(', ') || 'none';
  return err({
    code: 'VALIDATION_ERROR',
    message: `Cannot auto-detect base branch (tried ${triedStr}). Please provide an explicit "since" ref or set git.defaultBaseBranch in config.`,
  });
}

/**
 * Fetch a file's raw bytes as they existed in a specific git tree. Returns
 * null if the ref/path pair doesn't resolve (e.g. the path never existed at
 * that ref).
 */
function getBlobBytes(rootPath: string, ref: string, filePath: string): Buffer | null {
  try {
    return execFileSync('git', ['show', `${ref}:${filePath}`], {
      cwd: rootPath,
      maxBuffer: 20 * 1024 * 1024,
      timeout: 15_000,
      env: safeGitEnv(),
      stdio: 'pipe',
    });
  } catch {
    return null;
  }
}

/**
 * True when the indexed row's content_hash still matches the blob at `ref`.
 * This is the guard against joining diff hunks onto spans from a stale
 * index: without it, an edit that shifts line numbers (e.g. inserting lines
 * above a function) silently resolves to whatever symbol used to occupy
 * that span. A row with no recorded content_hash (legacy index, predates
 * the hashing column) can't be verified either way — treated as fresh so
 * old indexes don't regress into blanket staleness.
 */
function isFileFresh(
  rootPath: string,
  ref: string,
  filePath: string,
  storedHash: string | null,
): boolean {
  if (!storedHash) return true;
  const blob = getBlobBytes(rootPath, ref, filePath);
  if (!blob) return false;
  return contentHash(blob) === storedHash;
}

/**
 * Parse git diff to find changed symbols.
 * Single git diff call → parse hunks → batch SQL per file.
 */
export async function getChangedSymbols(
  store: Store,
  rootPath: string,
  opts: ChangedSymbolsOptions,
): Promise<TraceMcpResult<ChangedSymbolsResult>> {
  const until = opts.until ?? 'HEAD';

  // Reject hostile ref strings before they hit any subprocess. The previous
  // implementation interpolated `since`/`until` into a shell command via
  // execSync, so `; rm -rf /;` was a real vector. We now use execFileSync
  // and require refs to match a strict whitelist.
  const unsafe = findUnsafeRef({
    since: opts.since,
    until,
    defaultBaseBranch: opts.defaultBaseBranch,
  });
  if (unsafe) {
    return err({
      code: 'VALIDATION_ERROR',
      message: `Invalid git ref for "${unsafe.name}": ${JSON.stringify(unsafe.value)}.`,
    });
  }

  // Auto-detect base branch when `since` is omitted
  let since: string;
  if (opts.since) {
    since = opts.since;
  } else {
    const detected = detectBaseBranch(rootPath, until, opts.defaultBaseBranch);
    if (detected.isErr()) return detected as never;
    since = detected.value.mergeBase;
  }

  const range = `${since}..${until}`;

  // Get list of changed files with their status
  let diffNameStatus: string;
  try {
    diffNameStatus = execFileSync('git', ['diff', '--name-status', '--diff-filter=AMRD', range], {
      cwd: rootPath,
      encoding: 'utf-8',
      maxBuffer: 10 * 1024 * 1024,
      timeout: 15_000,
      env: safeGitEnv(),
      stdio: 'pipe',
    }).trim();
  } catch (e) {
    return err({
      code: 'VALIDATION_ERROR',
      message: `git diff failed: ${e instanceof Error ? e.message : String(e)}`,
    });
  }

  if (!diffNameStatus) {
    return ok({
      since,
      until,
      changedFiles: 0,
      changedSymbols: [],
      summary: { added: 0, modified: 0, removed: 0, renamed: 0 },
      staleFiles: [],
    });
  }

  // Parse name-status output: "M\tfile.ts" or "R100\told.ts\tnew.ts"
  const fileStatuses = new Map<string, string>();
  for (const line of diffNameStatus.split('\n')) {
    if (!line.trim()) continue;
    const parts = line.split('\t');
    const status = parts[0].charAt(0); // A, M, D, R
    const filePath = status === 'R' ? parts[2] : parts[1]; // renamed: use new name
    fileStatuses.set(filePath, status);
  }

  // Get unified diff with line numbers for modified files
  let diffUnified = '';
  try {
    diffUnified = execFileSync('git', ['diff', '--unified=0', range], {
      cwd: rootPath,
      encoding: 'utf-8',
      maxBuffer: 50 * 1024 * 1024,
      timeout: 30_000,
      env: safeGitEnv(),
      stdio: 'pipe',
    });
  } catch {
    // Non-fatal — we can still report file-level changes
  }

  // Parse hunks from unified diff
  const hunks: DiffHunk[] = [];
  let currentFile = '';
  for (const line of diffUnified.split('\n')) {
    if (line.startsWith('+++ b/')) {
      currentFile = line.slice(6);
    } else if (line.startsWith('@@ ') && currentFile) {
      // Parse @@ -old,count +new,count @@
      const match = line.match(/@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@/);
      if (match) {
        hunks.push({
          file: currentFile,
          newStart: parseInt(match[1], 10),
          newCount: parseInt(match[2] ?? '1', 10),
          filter: fileStatuses.get(currentFile) ?? 'M',
        });
      }
    }
  }

  // Map hunks to symbols — batch per file (no N+1)
  const changedSymbols: ChangedSymbolEntry[] = [];
  const seenSymbols = new Set<string>();
  const staleFiles = new Set<string>();

  // Group hunks by file
  const hunksByFile = new Map<string, DiffHunk[]>();
  for (const hunk of hunks) {
    const arr = hunksByFile.get(hunk.file) ?? [];
    arr.push(hunk);
    hunksByFile.set(hunk.file, arr);
  }

  await initContentHasher();

  // Process each file — single SQL per file for symbols in range
  for (const [filePath, fileHunks] of hunksByFile) {
    const file = store.getFile(filePath);
    if (!file) continue;

    if (!isFileFresh(rootPath, until, filePath, file.content_hash)) {
      staleFiles.add(filePath);
      continue;
    }

    // Batch-fetch all symbols for this file
    const symbols = store.getSymbolsByFile(file.id);
    if (symbols.length === 0) continue;

    for (const hunk of fileHunks) {
      const hunkEnd = hunk.newStart + hunk.newCount;
      const changeKind = statusToChangeKind(hunk.filter);

      // Find the most specific symbols whose line range overlaps the hunk.
      // A file's synthetic module node spans the whole file and a class spans
      // its methods, so "every overlapping symbol" reported the same edit 2-4
      // times and made the bundle ship whole files/classes for a one-line
      // method change. Keep only symbols that do not enclose another overlapping
      // symbol (equal-span ties prefer the non-wrapper over `__module__`/docs).
      const overlapping = symbols.filter((sym) => {
        const symStart = sym.line_start ?? 0;
        const symEnd = sym.line_end ?? symStart;
        return symStart <= hunkEnd && symEnd >= hunk.newStart;
      });
      const specific = mostSpecificSymbols(overlapping);
      for (const sym of specific) {
        if (seenSymbols.has(sym.symbol_id)) continue;
        seenSymbols.add(sym.symbol_id);
        changedSymbols.push({
          symbolId: sym.symbol_id,
          name: sym.name,
          kind: sym.kind,
          fqn: sym.fqn,
          file: filePath,
          changeKind,
          linesChanged: hunk.newCount,
        });
      }
    }
  }

  // Handle added/deleted files — all their symbols are added/removed
  for (const [filePath, status] of fileStatuses) {
    if (status === 'A' || status === 'D') {
      const file = store.getFile(filePath);
      if (!file) continue;
      // Added files must match the blob at `until`; deleted files no longer
      // exist there, so verify against the tree they were last seen in.
      const ref = status === 'A' ? until : since;
      if (!isFileFresh(rootPath, ref, filePath, file.content_hash)) {
        staleFiles.add(filePath);
        continue;
      }
      const symbols = store.getSymbolsByFile(file.id);
      const changeKind = status === 'A' ? 'added' : 'removed';
      for (const sym of withoutSyntheticWrappers(symbols)) {
        if (seenSymbols.has(sym.symbol_id)) continue;
        seenSymbols.add(sym.symbol_id);
        changedSymbols.push({
          symbolId: sym.symbol_id,
          name: sym.name,
          kind: sym.kind,
          fqn: sym.fqn,
          file: filePath,
          changeKind,
          linesChanged: (sym.line_end ?? 0) - (sym.line_start ?? 0),
        });
      }
    }
  }

  // Optional: compute blast radius for each changed symbol
  if (opts.includeBlastRadius) {
    const depth = opts.maxBlastDepth ?? 3;
    for (const cs of changedSymbols) {
      const sym = store.getSymbolBySymbolId(cs.symbolId);
      if (!sym) continue;
      const nodeId = store.getNodeId('symbol', sym.id);
      if (!nodeId) continue;
      const edges = store.traverseEdges(nodeId, 'incoming', depth);
      cs.blastRadius = edges.length;
    }
  }

  const summary = {
    added: changedSymbols.filter((s) => s.changeKind === 'added').length,
    modified: changedSymbols.filter((s) => s.changeKind === 'modified').length,
    removed: changedSymbols.filter((s) => s.changeKind === 'removed').length,
    renamed: changedSymbols.filter((s) => s.changeKind === 'renamed').length,
  };

  return ok({
    since,
    until,
    changedFiles: fileStatuses.size,
    changedSymbols,
    summary,
    staleFiles: [...staleFiles],
  });
}

function statusToChangeKind(status: string): ChangeKind {
  switch (status) {
    case 'A':
      return 'added';
    case 'D':
      return 'removed';
    case 'R':
      return 'renamed';
    default:
      return 'modified';
  }
}

function isSyntheticWrapper(sym: SymbolRow): boolean {
  if (sym.symbol_id.includes('::__module__#') || sym.symbol_id.includes('::<module>#')) {
    return true;
  }
  try {
    return (JSON.parse(sym.metadata ?? '{}') as { synthetic?: boolean }).synthetic === true;
  } catch {
    return false;
  }
}

/**
 * Drop symbols that enclose another overlapping symbol. A hunk inside a method
 * overlaps the method, its class and the file's module wrapper; only the method
 * actually changed. Equal spans keep the non-wrapper (one-function files emit a
 * module node covering the same lines as the function), then input order.
 */
function mostSpecificSymbols(symbols: SymbolRow[]): SymbolRow[] {
  return symbols.filter((sym, idx) => {
    const start = sym.line_start ?? 0;
    const end = sym.line_end ?? start;
    return !symbols.some((other, oi) => {
      if (oi === idx) return false;
      const oStart = other.line_start ?? 0;
      const oEnd = other.line_end ?? oStart;
      if (!(start <= oStart && end >= oEnd)) return false;
      if (start < oStart || end > oEnd) return true;
      // Equal spans: prefer the non-wrapper; otherwise the earlier row.
      const symWrapper = isSyntheticWrapper(sym);
      const otherWrapper = isSyntheticWrapper(other);
      if (otherWrapper !== symWrapper) return !otherWrapper;
      return oi < idx;
    });
  });
}

/**
 * Added/deleted files changed in full, so an enclosing class or outer function
 * with changed logic outside its nested members must stay reported. Only the
 * synthetic whole-file wrapper duplicates the whole file; drop that and let
 * bundle container handling decide how much of the real container to ship.
 */
function withoutSyntheticWrappers(symbols: SymbolRow[]): SymbolRow[] {
  const real = symbols.filter((sym) => !isSyntheticWrapper(sym));
  return real.length > 0 ? real : symbols;
}

// --- Branch Comparison (sugar over getChangedSymbols) ---

interface BranchComparisonOptions {
  branch: string;
  base?: string;
  includeBlastRadius?: boolean;
  maxBlastDepth?: number;
  groupBy?: 'file' | 'category' | 'risk';
  defaultBaseBranch?: string;
}

interface BranchComparisonResult extends ChangedSymbolsResult {
  branch: string;
  base: string;
  mergeBase: string;
  commitCount: number;
  grouped: Record<string, ChangedSymbolEntry[]>;
  riskAssessment: { level: string; symbol: string; dependents: number }[];
}

/**
 * Compare two branches at the symbol level.
 * Resolves merge-base automatically, then delegates to getChangedSymbols.
 */
export async function compareBranches(
  store: Store,
  rootPath: string,
  opts: BranchComparisonOptions,
): Promise<TraceMcpResult<BranchComparisonResult>> {
  const branch = opts.branch;

  const unsafe = findUnsafeRef({
    branch,
    base: opts.base,
    defaultBaseBranch: opts.defaultBaseBranch,
  });
  if (unsafe) {
    return err({
      code: 'VALIDATION_ERROR',
      message: `Invalid git ref for "${unsafe.name}": ${JSON.stringify(unsafe.value)}.`,
    });
  }

  // Resolve base branch: explicit > config > auto-detect main/master
  let base: string;
  let mergeBase: string;
  if (opts.base) {
    base = opts.base;
    try {
      mergeBase = execFileSync('git', ['merge-base', base, branch], {
        cwd: rootPath,
        encoding: 'utf-8',
        timeout: 10_000,
        env: safeGitEnv(),
        stdio: 'pipe',
      }).trim();
    } catch (e) {
      return err({
        code: 'VALIDATION_ERROR',
        message: `Cannot find merge base between ${base} and ${branch}: ${e instanceof Error ? e.message : String(e)}`,
      });
    }
  } else {
    const detected = detectBaseBranch(rootPath, branch, opts.defaultBaseBranch);
    if (detected.isErr()) return detected as never;
    mergeBase = detected.value.mergeBase;
    base = detected.value.base;
  }

  // Count commits in range
  let commitCount = 0;
  try {
    const countOutput = execFileSync('git', ['rev-list', '--count', `${mergeBase}..${branch}`], {
      cwd: rootPath,
      encoding: 'utf-8',
      timeout: 10_000,
      env: safeGitEnv(),
      stdio: 'pipe',
    }).trim();
    commitCount = parseInt(countOutput, 10) || 0;
  } catch {
    // Non-fatal
  }

  // Delegate to getChangedSymbols
  const result = await getChangedSymbols(store, rootPath, {
    since: mergeBase,
    until: branch,
    includeBlastRadius: opts.includeBlastRadius ?? true,
    maxBlastDepth: opts.maxBlastDepth ?? 3,
  });

  if (result.isErr()) return result as never;

  const data = result.value;
  const groupBy = opts.groupBy ?? 'category';

  // Group symbols
  const grouped: Record<string, ChangedSymbolEntry[]> = {};
  for (const sym of data.changedSymbols) {
    let key: string;
    switch (groupBy) {
      case 'file':
        key = sym.file;
        break;
      case 'risk': {
        const br = sym.blastRadius ?? 0;
        key = br >= 10 ? 'high' : br >= 3 ? 'medium' : 'low';
        break;
      }
      default:
        key = sym.changeKind;
        break;
    }
    (grouped[key] ??= []).push(sym);
  }

  // Build risk assessment — symbols sorted by blast radius
  const riskAssessment = data.changedSymbols
    .filter((s) => s.blastRadius != null && s.blastRadius > 0)
    .sort((a, b) => (b.blastRadius ?? 0) - (a.blastRadius ?? 0))
    .slice(0, 20)
    .map((s) => ({
      level: (s.blastRadius ?? 0) >= 10 ? 'high' : (s.blastRadius ?? 0) >= 3 ? 'medium' : 'low',
      symbol: `${s.name} (${s.kind})`,
      dependents: s.blastRadius ?? 0,
    }));

  return ok({
    ...data,
    branch,
    base,
    mergeBase,
    commitCount,
    grouped,
    riskAssessment,
  });
}
