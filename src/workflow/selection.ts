/**
 * Task-scoped minimal file/context selection.
 *
 * Given a validated work profile and a goal, pick the smallest set of exact
 * file regions that can answer the task:
 *
 *  1. Prefer the existing trace-mcp index when a `Store` is supplied:
 *     `searchFts` over `symbols_fts` (one query per goal term, deterministic
 *     order) narrowed to profile-allowlisted files, mapped through
 *     `Store.getSymbolById` to line ranges.
 *  2. Otherwise (or when the index yields nothing in scope) run a
 *     deterministic lexical scan over the profile's tracked files: goal terms
 *     are matched against path segments and file lines, and matching lines
 *     produce context windows that are merged.
 *  3. When no region can be localised with confidence, fall back explicitly
 *     to whole files (`fallback: { mode: 'whole-file', reason }`) so callers
 *     can report the reason; never silently include a file outside the
 *     profile's allowlist or outside the worktree.
 *
 * Everything is deterministic: same profile + goal + index + filesystem
 * content => byte-identical selection. No model calls, no writes, no clocks.
 */
import fs from 'node:fs';
import path from 'node:path';
import { searchFts } from '../db/fts.js';
import type { Store } from '../db/store.js';
import { estimateTokensAccurate } from '../utils/token-counter.js';
import {
  countLines,
  findSymlinkInPath,
  isRealPathInside,
  lineNumberAtOffset,
  sha256Hex,
  sliceExactLines,
} from './files.js';
import type { ValidatedWorkProfile } from './profile-validator.js';

export type SelectionStrategy =
  | 'index+goal'
  | 'goal-scan'
  | 'whole-file-fallback'
  | 'whole-profile'
  | 'empty';

export type SelectionFallbackReason =
  | 'no-relevant-spans'
  | 'low-confidence'
  | 'budget'
  | 'missing-files'
  | 'no-spans';

export type ChunkReason = 'index-symbol' | 'goal-match' | 'whole-file';
export type OmittedReason =
  | 'not-relevant'
  | 'max-files'
  | 'budget'
  | 'missing'
  | 'empty'
  | 'unsafe';

export interface SelectedChunk {
  path: string;
  /** 1-based inclusive line range of the exact slice. */
  startLine: number;
  endLine: number;
  /** Exact text of the range (original line endings, no modifications). */
  content: string;
  /** SHA-256 of the full file (the chunk itself is bounded by start/end). */
  sha256: string;
  bytes: number;
  tokens: number;
  why: string;
  symbolIds: string[];
  reason: ChunkReason;
}

export interface SelectedFile {
  path: string;
  /** SHA-256 of the full file text. */
  sha256: string;
  /** Full file size / line count (for before/after accounting). */
  bytes: number;
  lines: number;
  /** Deterministic relevance score; higher is better. */
  score: number;
  selection: 'spans' | 'whole-file';
  /** Set when this file could not be localised and was sent whole. */
  fallbackReason?: SelectionFallbackReason;
  chunks: SelectedChunk[];
  selectedBytes: number;
  selectedTokens: number;
}

export interface OmittedFile {
  path: string;
  reason: OmittedReason;
}

export interface ContextSelection {
  goal: string;
  goalHash: string;
  strategy: SelectionStrategy;
  /** Goal terms actually used for matching, in deterministic order. */
  terms: string[];
  /** Whether index symbol hits contributed to the selection. */
  indexUsed: boolean;
  files: SelectedFile[];
  omitted: OmittedFile[];
  /**
   * Present when the selection could not stay span-focused:
   *  - `whole-file`: every loaded profile file was sent whole (no localisable
   *    spans, low confidence);
   *  - `empty`: nothing could be sent (all files missing/empty, or the byte
   *    budget accepted no candidate).
   */
  fallback: { mode: 'whole-file' | 'empty'; reason: SelectionFallbackReason } | null;
  bytesBefore: number;
  tokensBefore: number;
  bytesSelected: number;
  tokensSelected: number;
}

export interface SelectFocusedContextOptions {
  profile: ValidatedWorkProfile;
  goal: string;
  /**
   * Optional existing trace-mcp index for the project. When present and its
   * `symbols_fts` table answers, symbol hits seed the selection; any index
   * error falls back to the deterministic lexical scan.
   */
  store?: Store;
  maxFiles?: number;
  maxSpansPerFile?: number;
  contextLines?: number;
  maxSelectedBytes?: number;
  maxFileScanBytes?: number;
  minScore?: number;
}

export const SELECTION_DEFAULTS = {
  maxFiles: 6,
  maxSpansPerFile: 4,
  contextLines: 2,
  maxSelectedBytes: 65_536,
  maxFileScanBytes: 2_097_152,
  minScore: 1,
} as const;

const MAX_SCAN_MATCHES_PER_TERM = 60;
const MAX_GOAL_TERMS = 12;

/**
 * Stopwords dropped from goal terms. They are instruction glue ("fix the",
 * "add a", "in file") rather than identifiers, and matching them picks up
 * noise in every file.
 */
const GOAL_STOPWORDS = new Set([
  'the',
  'and',
  'for',
  'with',
  'from',
  'into',
  'onto',
  'that',
  'this',
  'these',
  'those',
  'are',
  'was',
  'were',
  'has',
  'have',
  'had',
  'not',
  'but',
  'its',
  'our',
  'your',
  'please',
  'should',
  'would',
  'could',
  'must',
  'can',
  'when',
  'then',
  'than',
  'also',
  'only',
  'just',
  'make',
  'makes',
  'made',
  'using',
  'use',
  'used',
  'new',
  'add',
  'adds',
  'added',
  'fix',
  'fixes',
  'fixed',
  'update',
  'updates',
  'updated',
  'change',
  'changes',
  'changed',
  'ensure',
  'keep',
  'keeps',
  'need',
  'needs',
  'file',
  'files',
  'line',
  'lines',
  'code',
  'bug',
  'feature',
  'refactor',
  'implement',
  'implementation',
  'support',
  'in',
  'on',
  'of',
  'to',
  'a',
  'an',
  'is',
  'be',
  'by',
  'at',
  'as',
  'or',
  'if',
  'it',
  'we',
  'you',
  'all',
  'any',
  'within',
  'without',
  'about',
  'across',
  'per',
  'via',
  'include',
  'including',
]);

const CJK_RE = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/u;

function splitIdentifierWords(text: string): string[] {
  return (
    text
      .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
      .replace(/([A-Z]+)([A-Z][a-z])/g, '$1 $2')
      .toLowerCase()
      .match(/[\p{L}\p{N}]+/gu) ?? []
  );
}

/**
 * Extract deterministic goal terms: camelCase/snake_case split, lowercased,
 * stopwords and single ASCII characters dropped, unique in first-seen order,
 * capped at 12. Non-Latin scripts keep single-character terms.
 */
export function goalTerms(goal: string): string[] {
  const parts = splitIdentifierWords(goal);
  const out: string[] = [];
  const seen = new Set<string>();
  for (const part of parts) {
    for (const piece of part.split('_')) {
      if (piece.length === 0) continue;
      if (piece.length < 2 && !CJK_RE.test(piece)) continue;
      if (GOAL_STOPWORDS.has(piece)) continue;
      if (seen.has(piece)) continue;
      seen.add(piece);
      out.push(piece);
      if (out.length >= MAX_GOAL_TERMS) return out;
    }
  }
  return out;
}

interface LoadedFile {
  path: string;
  content: string;
  bytes: number;
  lines: number;
  sha256: string;
}

interface LoadResult {
  file: LoadedFile | null;
  omittedReason?: 'missing' | 'empty' | 'unsafe';
}

function loadProfileFile(root: string, relPath: string): LoadResult {
  const abs = path.join(root, relPath);
  if (findSymlinkInPath(root, relPath, { includeFinal: true }) !== null) {
    return { file: null, omittedReason: 'unsafe' };
  }
  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(abs);
  } catch {
    return { file: null, omittedReason: 'missing' };
  }
  if (stat.isSymbolicLink()) return { file: null, omittedReason: 'unsafe' };
  if (!stat.isFile()) return { file: null, omittedReason: 'missing' };
  if (!isRealPathInside(root, abs)) {
    return { file: null, omittedReason: 'unsafe' };
  }
  let content: string;
  try {
    content = fs.readFileSync(abs, 'utf8');
  } catch {
    return { file: null, omittedReason: 'missing' };
  }
  const bytes = Buffer.byteLength(content, 'utf8');
  if (content.length === 0) return { file: null, omittedReason: 'empty' };
  return {
    file: {
      path: relPath,
      content,
      bytes,
      lines: countLines(content),
      sha256: sha256Hex(content),
    },
  };
}

function normalizeIndexPath(indexedPath: string | undefined): string | null {
  if (!indexedPath) return null;
  let normalized = indexedPath.replace(/\\/g, '/');
  while (normalized.startsWith('./')) normalized = normalized.slice(2);
  normalized = normalized.replace(/^\/+/, '');
  return normalized.length > 0 ? normalized : null;
}

function pathScoreFor(relPath: string, terms: readonly string[]): number {
  if (terms.length === 0) return 0;
  const lowerPath = relPath.toLowerCase();
  const tokens = new Set(splitIdentifierWords(relPath));
  let score = 0;
  for (const term of terms) {
    if (tokens.has(term)) score += 4;
    else if (lowerPath.includes(term)) score += 2;
  }
  return score;
}

interface Window {
  startLine: number;
  endLine: number;
  score: number;
  reason: ChunkReason;
  why: string[];
  symbolIds: string[];
}

function mergeWindows(windows: Window[], maxSpans: number): Window[] {
  if (windows.length === 0) return [];
  const sorted = [...windows].sort((a, b) => a.startLine - b.startLine || a.endLine - b.endLine);
  const merged: Window[] = [];
  for (const next of sorted) {
    const last = merged[merged.length - 1];
    if (last && next.startLine <= last.endLine + 1) {
      last.endLine = Math.max(last.endLine, next.endLine);
      last.score += next.score;
      for (const why of next.why) {
        if (!last.why.includes(why)) last.why.push(why);
      }
      for (const id of next.symbolIds) {
        if (!last.symbolIds.includes(id)) last.symbolIds.push(id);
      }
      if (next.reason === 'index-symbol') last.reason = 'index-symbol';
    } else {
      merged.push({
        startLine: next.startLine,
        endLine: next.endLine,
        score: next.score,
        reason: next.reason,
        why: [...next.why],
        symbolIds: [...next.symbolIds],
      });
    }
  }
  if (merged.length <= maxSpans) return merged;
  return merged
    .map((window, index) => ({ window, index }))
    .sort(
      (a, b) =>
        b.window.score - a.window.score ||
        a.window.startLine - b.window.startLine ||
        a.index - b.index,
    )
    .slice(0, maxSpans)
    .map((entry) => entry.window)
    .sort((a, b) => a.startLine - b.startLine);
}

interface IndexFileResult {
  windows: Window[];
  score: number;
}

function collectIndexWindows(
  store: Store,
  terms: readonly string[],
  allowed: ReadonlySet<string>,
  loaded: ReadonlyMap<string, LoadedFile>,
  maxSpansPerFile: number,
  contextLines: number,
): { byFile: Map<string, IndexFileResult>; used: boolean } {
  const empty = { byFile: new Map<string, IndexFileResult>(), used: false };
  if (terms.length === 0) return empty;

  interface SymbolHit {
    filePath: string;
    symbolIdStr: string;
    name: string;
    score: number;
    terms: Set<string>;
    startLine: number;
    endLine: number;
  }

  const bySymbol = new Map<string, SymbolHit>();
  try {
    for (let ti = 0; ti < terms.length; ti++) {
      const term = terms[ti] as string;
      const rows = searchFts(store.db, term, 20);
      for (let ri = 0; ri < rows.length; ri++) {
        const row = rows[ri] as (typeof rows)[number];
        const fileRow = store.getFileById(row.fileId);
        const filePath = normalizeIndexPath(fileRow?.path);
        if (!filePath || !allowed.has(filePath)) continue;
        const file = loaded.get(filePath);
        if (!file) continue;
        const symbol = store.getSymbolById(row.symbolId);
        if (!symbol) continue;
        const startRaw = symbol.line_start ?? lineNumberAtOffset(file.content, symbol.byte_start);
        const endRaw = symbol.line_end ?? lineNumberAtOffset(file.content, symbol.byte_end);
        const startLine = Math.max(1, Math.min(file.lines, startRaw));
        const endLine = Math.max(startLine, Math.min(file.lines, endRaw));
        const key = `${filePath}\0${row.symbolIdStr}`;
        const weight = (terms.length - ti) * 6 + Math.max(1, 10 - ri);
        const existing = bySymbol.get(key);
        if (existing) {
          existing.score += weight;
          existing.terms.add(term);
          existing.startLine = Math.min(existing.startLine, startLine);
          existing.endLine = Math.max(existing.endLine, endLine);
        } else {
          bySymbol.set(key, {
            filePath,
            symbolIdStr: row.symbolIdStr,
            name: row.name,
            score: weight,
            terms: new Set([term]),
            startLine,
            endLine,
          });
        }
      }
    }
  } catch {
    // Missing table, closed DB, corrupt FTS index: fall back to lexical scan.
    return empty;
  }

  const grouped = new Map<string, SymbolHit[]>();
  for (const hit of bySymbol.values()) {
    const list = grouped.get(hit.filePath);
    if (list) list.push(hit);
    else grouped.set(hit.filePath, [hit]);
  }

  const byFile = new Map<string, IndexFileResult>();
  for (const [filePath, hits] of grouped) {
    const file = loaded.get(filePath);
    if (!file) continue;
    hits.sort(
      (a, b) =>
        b.score - a.score ||
        a.startLine - b.startLine ||
        a.symbolIdStr.localeCompare(b.symbolIdStr),
    );
    const top = hits.slice(0, maxSpansPerFile);
    const windows: Window[] = top.map((hit) => ({
      startLine: Math.max(1, hit.startLine - contextLines),
      endLine: Math.min(file.lines, hit.endLine + contextLines),
      score: hit.score,
      reason: 'index-symbol' as const,
      why: [`symbol ${hit.name} matched goal terms: ${[...hit.terms].sort().join(', ')}`],
      symbolIds: [hit.symbolIdStr],
    }));
    const score = top.reduce((sum, hit) => sum + hit.score, 0);
    byFile.set(filePath, { windows: mergeWindows(windows, maxSpansPerFile), score });
  }
  return { byFile, used: byFile.size > 0 };
}

interface LexicalResult {
  score: number;
  windows: Window[];
}

function lexicalMatch(
  file: LoadedFile,
  terms: readonly string[],
  maxSpansPerFile: number,
  contextLines: number,
  maxFileScanBytes: number,
): LexicalResult {
  if (terms.length === 0) return { score: 0, windows: [] };
  const pScore = pathScoreFor(file.path, terms);
  const scanText =
    file.content.length > maxFileScanBytes ? file.content.slice(0, maxFileScanBytes) : file.content;
  const lines = scanText.split('\n');
  const lowerLines = lines.map((line) => line.toLowerCase());

  const lineHits = new Map<number, { score: number; terms: Set<string> }>();
  for (let ti = 0; ti < terms.length; ti++) {
    const term = terms[ti] as string;
    const weight = terms.length - ti;
    let matches = 0;
    for (let li = 0; li < lowerLines.length; li++) {
      if (!(lowerLines[li] as string).includes(term)) continue;
      const lineNo = li + 1;
      const entry = lineHits.get(lineNo);
      if (entry) {
        if (!entry.terms.has(term)) {
          entry.score += weight;
          entry.terms.add(term);
        }
      } else {
        lineHits.set(lineNo, { score: weight, terms: new Set([term]) });
      }
      matches++;
      if (matches >= MAX_SCAN_MATCHES_PER_TERM) break;
    }
  }

  if (lineHits.size === 0) {
    return { score: pScore * 2, windows: [] };
  }

  const rankedLines = [...lineHits.entries()].sort(
    (a, b) => b[1].score - a[1].score || a[0] - b[0],
  );
  const contentScore = Math.min(
    60,
    rankedLines.reduce((sum, [, hit]) => sum + hit.score, 0),
  );
  const topLines = rankedLines.slice(0, maxSpansPerFile);
  const windows: Window[] = topLines.map(([lineNo, hit]) => ({
    startLine: Math.max(1, lineNo - contextLines),
    endLine: Math.min(file.lines, lineNo + contextLines),
    score: hit.score,
    reason: 'goal-match' as const,
    why: [`goal terms matched lines: ${[...hit.terms].sort().join(', ')}`],
    symbolIds: [],
  }));
  return {
    score: pScore * 2 + contentScore,
    windows: mergeWindows(windows, maxSpansPerFile),
  };
}

function buildChunksFromWindows(file: LoadedFile, windows: readonly Window[]): SelectedChunk[] {
  return windows.map((window) => {
    const startLine = Math.max(1, Math.min(file.lines, window.startLine));
    const endLine = Math.max(startLine, Math.min(file.lines, window.endLine));
    const content = sliceExactLines(file.content, startLine, endLine);
    return {
      path: file.path,
      startLine,
      endLine,
      content,
      sha256: file.sha256,
      bytes: Buffer.byteLength(content, 'utf8'),
      tokens: estimateTokensAccurate(content),
      why: window.why.join('; '),
      symbolIds: [...window.symbolIds],
      reason: window.reason,
    };
  });
}

function buildWholeFileChunk(file: LoadedFile, why: string): SelectedChunk {
  return {
    path: file.path,
    startLine: 1,
    endLine: file.lines,
    content: file.content,
    sha256: file.sha256,
    bytes: file.bytes,
    tokens: estimateTokensAccurate(file.content),
    why,
    symbolIds: [],
    reason: 'whole-file',
  };
}

function finalizeSelectedFile(
  file: LoadedFile,
  opts: {
    score: number;
    selection: 'spans' | 'whole-file';
    fallbackReason?: SelectionFallbackReason;
    chunks: SelectedChunk[];
  },
): SelectedFile {
  const selectedBytes = opts.chunks.reduce((sum, chunk) => sum + chunk.bytes, 0);
  const selectedTokens = opts.chunks.reduce((sum, chunk) => sum + chunk.tokens, 0);
  const result: SelectedFile = {
    path: file.path,
    sha256: file.sha256,
    bytes: file.bytes,
    lines: file.lines,
    score: opts.score,
    selection: opts.selection,
    chunks: opts.chunks,
    selectedBytes,
    selectedTokens,
  };
  if (opts.fallbackReason !== undefined) result.fallbackReason = opts.fallbackReason;
  return result;
}

function sortOmitted(omitted: OmittedFile[]): OmittedFile[] {
  return [...omitted].sort(
    (a, b) => a.path.localeCompare(b.path) || a.reason.localeCompare(b.reason),
  );
}

function finalizeSelection(args: {
  goal: string;
  terms: string[];
  strategy: SelectionStrategy;
  indexUsed: boolean;
  files: SelectedFile[];
  omitted: OmittedFile[];
  fallback: ContextSelection['fallback'];
  loaded: ReadonlyMap<string, LoadedFile>;
}): ContextSelection {
  let bytesBefore = 0;
  let tokensBefore = 0;
  for (const file of args.loaded.values()) {
    bytesBefore += file.bytes;
    tokensBefore += estimateTokensAccurate(file.content);
  }
  const bytesSelected = args.files.reduce((sum, file) => sum + file.selectedBytes, 0);
  const tokensSelected = args.files.reduce((sum, file) => sum + file.selectedTokens, 0);
  return {
    goal: args.goal,
    goalHash: sha256Hex(args.goal),
    strategy: args.strategy,
    terms: args.terms,
    indexUsed: args.indexUsed,
    files: args.files,
    omitted: sortOmitted(args.omitted),
    fallback: args.fallback,
    bytesBefore,
    tokensBefore,
    bytesSelected,
    tokensSelected,
  };
}

function wholeFileFallback(args: {
  goal: string;
  terms: string[];
  reason: SelectionFallbackReason;
  loaded: ReadonlyMap<string, LoadedFile>;
  omitted: OmittedFile[];
  maxFiles: number;
  maxSelectedBytes: number;
}): ContextSelection {
  const sorted = [...args.loaded.values()].sort((a, b) => a.path.localeCompare(b.path));
  const baseOmitted = args.omitted.filter((entry) => !args.loaded.has(entry.path));
  const totalBytes = sorted.reduce((sum, file) => sum + file.bytes, 0);
  if (totalBytes > args.maxSelectedBytes) {
    // The whole-file fallback would exceed the caller's byte cap. Return an
    // explicit empty selection instead of silently bypassing the budget.
    return emptyFallback({
      goal: args.goal,
      terms: args.terms,
      reason: 'budget',
      loaded: args.loaded,
      omitted: [
        ...baseOmitted,
        ...sorted.map((file) => ({ path: file.path, reason: 'budget' as const })),
      ],
    });
  }
  const files: SelectedFile[] = [];
  for (const file of sorted.slice(0, args.maxFiles)) {
    const chunk = buildWholeFileChunk(file, `whole-file fallback: ${args.reason}`);
    files.push(
      finalizeSelectedFile(file, {
        score: 0,
        selection: 'whole-file',
        fallbackReason: args.reason,
        chunks: [chunk],
      }),
    );
  }
  // Loaded files beyond `maxFiles` are dropped, and files that could not be
  // loaded at all (missing/empty/symlink) stay in `omitted`.
  const omitted: OmittedFile[] = [
    ...baseOmitted,
    ...sorted
      .slice(args.maxFiles)
      .map((file) => ({ path: file.path, reason: 'max-files' as const })),
  ];
  return finalizeSelection({
    goal: args.goal,
    terms: args.terms,
    strategy: 'whole-file-fallback',
    indexUsed: false,
    files,
    omitted,
    fallback: { mode: 'whole-file', reason: args.reason },
    loaded: args.loaded,
  });
}

/**
 * Nothing can be sent: all profile files are missing/empty or the byte
 * budget accepted no candidate. Keeping this distinct from whole-file
 * fallback prevents a tiny budget from silently sending the whole profile.
 */
function emptyFallback(args: {
  goal: string;
  terms: string[];
  reason: SelectionFallbackReason;
  loaded: ReadonlyMap<string, LoadedFile>;
  omitted: OmittedFile[];
}): ContextSelection {
  return finalizeSelection({
    goal: args.goal,
    terms: args.terms,
    strategy: 'empty',
    indexUsed: false,
    files: [],
    omitted: args.omitted,
    fallback: { mode: 'empty', reason: args.reason },
    loaded: args.loaded,
  });
}

/**
 * Select focused regions for `goal` within the profile's allowlist.
 * Deterministic; the profile must already be validated against `profile.root`.
 */
export function buildContextSelection(opts: SelectFocusedContextOptions): ContextSelection {
  const { profile, goal } = opts;
  const maxFiles = opts.maxFiles ?? SELECTION_DEFAULTS.maxFiles;
  const maxSpansPerFile = opts.maxSpansPerFile ?? SELECTION_DEFAULTS.maxSpansPerFile;
  const contextLines = opts.contextLines ?? SELECTION_DEFAULTS.contextLines;
  const maxSelectedBytes = opts.maxSelectedBytes ?? SELECTION_DEFAULTS.maxSelectedBytes;
  const maxFileScanBytes = opts.maxFileScanBytes ?? SELECTION_DEFAULTS.maxFileScanBytes;
  const minScore = opts.minScore ?? SELECTION_DEFAULTS.minScore;
  const terms = goalTerms(goal);

  const allowed = new Set(profile.files.map((file) => file.path));
  const loaded = new Map<string, LoadedFile>();
  const omitted: OmittedFile[] = [];
  for (const fileInfo of profile.files) {
    const result = loadProfileFile(profile.root, fileInfo.path);
    if (result.file) loaded.set(result.file.path, result.file);
    else omitted.push({ path: fileInfo.path, reason: result.omittedReason ?? 'missing' });
  }

  if (loaded.size === 0) {
    return emptyFallback({
      goal,
      terms,
      reason: 'missing-files',
      loaded,
      omitted,
    });
  }

  const index = opts.store
    ? collectIndexWindows(opts.store, terms, allowed, loaded, maxSpansPerFile, contextLines)
    : { byFile: new Map<string, IndexFileResult>(), used: false };

  interface Candidate {
    file: LoadedFile;
    score: number;
    windows: Window[];
    fromIndex: boolean;
  }
  const candidates: Candidate[] = [];
  for (const file of loaded.values()) {
    const indexResult = index.byFile.get(file.path);
    if (indexResult && indexResult.windows.length > 0) {
      const score = indexResult.score + pathScoreFor(file.path, terms) * 2;
      candidates.push({ file, score, windows: indexResult.windows, fromIndex: true });
      continue;
    }
    const lexical = lexicalMatch(file, terms, maxSpansPerFile, contextLines, maxFileScanBytes);
    if (lexical.score > 0) {
      candidates.push({
        file,
        score: lexical.score,
        windows: lexical.windows,
        fromIndex: false,
      });
    } else {
      omitted.push({ path: file.path, reason: 'not-relevant' });
    }
  }
  candidates.sort((a, b) => b.score - a.score || a.file.path.localeCompare(b.file.path));

  if (candidates.length === 0) {
    return wholeFileFallback({
      goal,
      terms,
      reason: 'no-relevant-spans',
      loaded,
      omitted,
      maxFiles,
      maxSelectedBytes,
    });
  }
  if ((candidates[0] as Candidate).score < minScore) {
    return wholeFileFallback({
      goal,
      terms,
      reason: 'low-confidence',
      loaded,
      omitted,
      maxFiles,
      maxSelectedBytes,
    });
  }

  const selected: SelectedFile[] = [];
  let selectedBytes = 0;
  for (let i = 0; i < candidates.length; i++) {
    const candidate = candidates[i] as Candidate;
    if (i >= maxFiles) {
      omitted.push({ path: candidate.file.path, reason: 'max-files' });
      continue;
    }
    let chunks: SelectedChunk[];
    let selection: 'spans' | 'whole-file';
    let fallbackReason: SelectionFallbackReason | undefined;
    if (candidate.windows.length > 0) {
      chunks = buildChunksFromWindows(candidate.file, candidate.windows);
      selection = 'spans';
    } else {
      chunks = [buildWholeFileChunk(candidate.file, 'whole-file fallback: no-spans')];
      selection = 'whole-file';
      fallbackReason = 'no-spans';
    }
    const fileBytes = chunks.reduce((sum, chunk) => sum + chunk.bytes, 0);
    if (selectedBytes + fileBytes > maxSelectedBytes) {
      omitted.push({ path: candidate.file.path, reason: 'budget' });
      continue;
    }
    selectedBytes += fileBytes;
    selected.push(
      finalizeSelectedFile(candidate.file, {
        score: candidate.score,
        selection,
        fallbackReason,
        chunks,
      }),
    );
  }

  if (selected.length === 0) {
    return emptyFallback({
      goal,
      terms,
      reason: 'budget',
      loaded,
      omitted,
    });
  }

  return finalizeSelection({
    goal,
    terms,
    strategy: index.used ? 'index+goal' : 'goal-scan',
    indexUsed: index.used,
    files: selected,
    omitted,
    fallback: null,
    loaded,
  });
}

/**
 * Whole-profile baseline: every allowed file, whole, sorted by path. Used to
 * measure the focused selection's savings with the exact same packet template.
 */
export function buildWholeProfileSelection(
  profile: ValidatedWorkProfile,
  goal = '',
): ContextSelection {
  const terms = goalTerms(goal);
  const loaded = new Map<string, LoadedFile>();
  const omitted: OmittedFile[] = [];
  for (const fileInfo of profile.files) {
    const result = loadProfileFile(profile.root, fileInfo.path);
    if (result.file) loaded.set(result.file.path, result.file);
    else omitted.push({ path: fileInfo.path, reason: result.omittedReason ?? 'missing' });
  }
  const files: SelectedFile[] = [];
  for (const file of [...loaded.values()].sort((a, b) => a.path.localeCompare(b.path))) {
    const chunk = buildWholeFileChunk(file, 'whole profile baseline');
    files.push(
      finalizeSelectedFile(file, {
        score: 0,
        selection: 'whole-file',
        chunks: [chunk],
      }),
    );
  }
  return finalizeSelection({
    goal,
    terms,
    strategy: 'whole-profile',
    indexUsed: false,
    files,
    omitted,
    fallback: null,
    loaded,
  });
}
