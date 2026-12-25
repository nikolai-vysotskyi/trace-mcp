/**
 * Uniform retrieval verdict for the four retrieval tools (`search`,
 * `find_usages`, `get_symbol`, `get_outline`).
 *
 * An empty or short response alone cannot say whether the index is healthy,
 * partial, stale, or simply does not cover the queried file/language. Every
 * retrieval response therefore carries the same additive `_meta` fields:
 *
 *   _meta.verdict   'found' | 'absent' | 'partial' | 'degraded'
 *   _meta.reasons   [{ code, ... }] — machine-readable codes from VERDICT_REASONS
 *   _meta.coverage  { indexed_files, indexed_symbols, stale?, partial_files?,
 *                     error_files?, index_truncated?, fallback_scan? }
 *
 * The verdict is a direct function of the signals below; the Rust server
 * mirrors this derivation in `rust/crates/trace-mcp/src/tools/verdict.rs`.
 * Changing the enum or the precedence rules requires updating both.
 *
 * `detail_level: "minimal"` responses keep `{ verdict, reasons }` only (the
 * coverage object is dropped); TOON/JSON responses carry the full `_meta`.
 */
import fs from 'node:fs';
import path from 'node:path';
import type { Store } from '../../db/store.js';
import { computeFileFreshness } from '../../scoring/freshness.js';

export type RetrievalVerdict = 'found' | 'absent' | 'partial' | 'degraded';

/**
 * Closed reason-code enum. Only codes that a real code path can emit are
 * listed; every code here is emitted by at least one of the four tools in both
 * engines (except `not_indexed`/`unsupported_language` which only the lookup
 * tools can observe).
 */
export const VERDICT_REASONS = [
  /** Zero hits on a healthy, complete index. */
  'no_match',
  /** The index has 0 files (zero-index fallback or miss). */
  'index_empty',
  /** Partial index: files with partial/error status or security.max_files cap. */
  'index_partial',
  /** Staleness signal: file edited after indexing / repo HEAD moved. */
  'index_stale',
  /** The queried file exists on disk but is not in the index. */
  'not_indexed',
  /** Indexed file whose language has no parse/outline support. */
  'unsupported_language',
  /** More than one symbol matches the deterministic lookup input. */
  'symbol_ambiguous',
  /** No call edges for the target language (empty_result_note cause). */
  'no_call_edges',
  /** Fewer than 20 call edges for the target language (too few to measure). */
  'sparse_call_edges',
  /** <50% of the target language's call edges resolved. */
  'low_edge_resolution',
  /** Symbol indexed but textual occurrences suggest missed resolver edges. */
  'resolver_gap_suspected',
  /** A fallback scan (zero-index ripgrep/regex or text fallback) ran. */
  'fallback_scan',
  /** Response/result was capped by a limit or max_lines. */
  'results_truncated',
] as const;

export type VerdictReason = (typeof VERDICT_REASONS)[number];

export interface VerdictCoverage {
  indexed_files: number;
  indexed_symbols: number;
  stale?: boolean;
  partial_files?: number;
  error_files?: number;
  index_truncated?: { found: number; limit: number };
  fallback_scan?: boolean;
}

export interface VerdictSignals {
  /** Items returned by this response (after projection/filtering). */
  matchCount: number;
  indexedFiles: number;
  indexedSymbols: number;
  partialFiles?: number;
  errorFiles?: number;
  /** Present when the last full index hit `security.max_files`. */
  indexTruncated?: { found: number; limit: number } | null;
  /** true = stale, false = fresh, undefined/null = unknown (omitted). */
  stale?: boolean | null;
  /** True when results were capped (limit/offset remainder or max_lines). */
  truncated?: boolean;
  /** True when a zero-index or text fallback scan produced this response. */
  fallbackScan?: boolean;
  /** True when the queried file exists on disk but is not indexed. */
  notIndexed?: boolean;
  /** True when the indexed file's language has no parse/outline support. */
  unsupportedLanguage?: boolean;
  /** True when the symbol lookup input matched multiple symbols. */
  ambiguous?: boolean;
  /** True when `find_usages` evidence is `resolver_gap_suspected`. */
  resolverGap?: boolean;
  /** Empty-result-note coverage caveat, when one explains a zero. */
  edgeCaveat?: 'no_call_edges' | 'sparse_call_edges' | 'low_edge_resolution' | null;
}

/** Reasoning code ordering — stable across TS and Rust. */
const REASON_ORDER: readonly VerdictReason[] = VERDICT_REASONS;

export interface VerdictResult {
  verdict: RetrievalVerdict;
  reasons: VerdictReason[];
}

/**
 * Derive the verdict + reasons from the observed signals.
 *
 * Precedence: degraded > partial > found / absent.
 * - Hard degradation conditions always yield `degraded` (even with results):
 *   empty index, unindexed target, unsupported language, ambiguous symbol,
 *   resolver gap, call-edge coverage caveat, fallback scan.
 * - `index_partial` and `index_stale` are caveats: with results the verdict is
 *   still `found`/`partial` and the code is listed in `reasons`; with zero
 *   results they degrade the absence claim (`degraded`, no `no_match`).
 * - `results_truncated` yields `partial` unless already degraded.
 * - Otherwise: results → `found`, zero results → `absent` + `no_match`.
 */
export function deriveVerdict(signals: VerdictSignals): VerdictResult {
  const hard: VerdictReason[] = [];
  if (signals.indexedFiles === 0) hard.push('index_empty');
  if (signals.notIndexed) hard.push('not_indexed');
  if (signals.unsupportedLanguage) hard.push('unsupported_language');
  if (signals.ambiguous) hard.push('symbol_ambiguous');
  if (signals.edgeCaveat) hard.push(signals.edgeCaveat);
  if (signals.resolverGap) hard.push('resolver_gap_suspected');
  if (signals.fallbackScan) hard.push('fallback_scan');

  const caveats: VerdictReason[] = [];
  const partialIndex =
    (signals.partialFiles ?? 0) > 0 ||
    (signals.errorFiles ?? 0) > 0 ||
    signals.indexTruncated != null;
  if (partialIndex) caveats.push('index_partial');
  if (signals.stale === true) caveats.push('index_stale');

  const zero = signals.matchCount === 0;
  const reasons: VerdictReason[] = [];

  if (hard.length > 0) {
    reasons.push(...hard, ...caveats);
    if (signals.truncated) reasons.push('results_truncated');
    return { verdict: 'degraded', reasons: sortReasons(reasons) };
  }

  if (zero && caveats.length > 0) {
    return { verdict: 'degraded', reasons: sortReasons(caveats) };
  }

  // Zero results from a capped scan are not evidence of absence.
  if (zero && signals.truncated) {
    reasons.push('results_truncated', ...caveats);
    return { verdict: 'degraded', reasons: sortReasons(reasons) };
  }

  if (signals.truncated) {
    reasons.push(...caveats, 'results_truncated');
    return { verdict: 'partial', reasons: sortReasons(reasons) };
  }

  if (!zero) {
    return { verdict: 'found', reasons: sortReasons(caveats) };
  }

  return { verdict: 'absent', reasons: ['no_match'] };
}

/** Dedupe and order reasons by the canonical enum order. */
function sortReasons(reasons: VerdictReason[]): VerdictReason[] {
  const unique = new Set(reasons);
  return REASON_ORDER.filter((r) => unique.has(r));
}

/** Build the additive `_meta` fields (`verdict`, `reasons`, optional `coverage`). */
export function buildVerdictMeta(
  signals: VerdictSignals,
  options?: { minimal?: boolean },
): Record<string, unknown> {
  const { verdict, reasons } = deriveVerdict(signals);
  const meta: Record<string, unknown> = { verdict, reasons };
  if (options?.minimal) return meta;

  const coverage: VerdictCoverage = {
    indexed_files: signals.indexedFiles,
    indexed_symbols: signals.indexedSymbols,
  };
  if (signals.stale === true || signals.stale === false) coverage.stale = signals.stale;
  if ((signals.partialFiles ?? 0) > 0) coverage.partial_files = signals.partialFiles;
  if ((signals.errorFiles ?? 0) > 0) coverage.error_files = signals.errorFiles;
  if (signals.indexTruncated) coverage.index_truncated = signals.indexTruncated;
  if (signals.fallbackScan) coverage.fallback_scan = true;
  meta.coverage = coverage;
  return meta;
}

/**
 * Merge the verdict fields into an existing `_meta` object (used by `search`
 * and `find_usages`, which already publish freshness/confidence metadata).
 */
export function mergeVerdictMeta(
  existing: unknown,
  signals: VerdictSignals,
  options?: { minimal?: boolean },
): Record<string, unknown> {
  const base =
    existing !== null && typeof existing === 'object' && !Array.isArray(existing)
      ? (existing as Record<string, unknown>)
      : {};
  return { ...base, ...buildVerdictMeta(signals, options) };
}

/**
 * Return a copy of `payload` with the verdict fields merged into its `_meta`.
 * Existing top-level keys and existing `_meta` keys are preserved.
 */
export function applyVerdict<T extends Record<string, unknown>>(
  payload: T,
  signals: VerdictSignals,
  options?: { minimal?: boolean },
): T {
  return {
    ...payload,
    _meta: mergeVerdictMeta(payload._meta, signals, options),
  };
}

/** Index coverage shared by every retrieval response, read once from the store. */
export interface StoreCoverage {
  indexedFiles: number;
  indexedSymbols: number;
  partialFiles: number;
  errorFiles: number;
  indexTruncated: { found: number; limit: number } | null;
}

/** Read `security.max_files` truncation metadata (mirrors `readIndexTruncation`). */
export function readIndexTruncationForVerdict(
  store: Store,
): { found: number; limit: number } | null {
  try {
    const flag = store.getRepoMetadata('index_truncated');
    const found = Number.parseInt(store.getRepoMetadata('index_truncated_found') ?? '', 10);
    const limit = Number.parseInt(store.getRepoMetadata('index_truncated_limit') ?? '', 10);
    const proven = Number.isFinite(found) && Number.isFinite(limit) && limit > 0 && found > limit;
    if (!proven) return null;
    if (flag !== '1' && flag !== '0') return null;
    return { found, limit };
  } catch {
    return null;
  }
}

/** Snapshot the store-wide coverage counters once per response. */
export function readStoreCoverage(store: Store): StoreCoverage {
  return coverageFromStats(store, store.getStats());
}

/** Coverage from an already-fetched `store.getStats()` (avoids a second query). */
export function coverageFromStats(
  store: Store,
  stats: { totalFiles: number; totalSymbols: number; partialFiles: number; errorFiles: number },
): StoreCoverage {
  return {
    indexedFiles: stats.totalFiles,
    indexedSymbols: stats.totalSymbols,
    partialFiles: stats.partialFiles,
    errorFiles: stats.errorFiles,
    indexTruncated: readIndexTruncationForVerdict(store),
  };
}

/** Base signals carrying store-wide coverage; callers add per-response facts. */
export function baseSignals(
  coverage: StoreCoverage,
  partial?: Partial<VerdictSignals>,
): VerdictSignals {
  return {
    matchCount: 0,
    indexedFiles: coverage.indexedFiles,
    indexedSymbols: coverage.indexedSymbols,
    partialFiles: coverage.partialFiles,
    errorFiles: coverage.errorFiles,
    indexTruncated: coverage.indexTruncated,
    ...partial,
  };
}

/**
 * Signals for a lookup that did not resolve (NOT_FOUND error payload). An
 * unindexed-but-present file degrades the answer; an ambiguous lookup degrades
 * it with `symbol_ambiguous`; a healthy index yields confident `absent`.
 */
export function lookupErrorSignals(
  store: Store,
  projectRoot: string,
  opts: {
    ambiguous?: boolean;
    rawFile?: string | null;
    coverage?: StoreCoverage;
    stale?: boolean | null;
  } = {},
): VerdictSignals {
  const coverage = opts.coverage ?? readStoreCoverage(store);
  let notIndexed = false;
  let stale: boolean | null = opts.stale ?? null;
  if (opts.rawFile) {
    const candidate = path.isAbsolute(opts.rawFile)
      ? path.relative(projectRoot, opts.rawFile)
      : path.posix.normalize(opts.rawFile.replace(/\\/g, '/'));
    const indexed =
      store.resolveFile(candidate) ??
      (candidate !== opts.rawFile ? store.resolveFile(opts.rawFile) : undefined);
    if (!indexed) {
      const abs = path.isAbsolute(opts.rawFile)
        ? opts.rawFile
        : path.resolve(projectRoot, opts.rawFile);
      try {
        if (fs.statSync(abs).isFile()) notIndexed = true;
      } catch {
        /* file does not exist on disk */
      }
    } else if (stale === null) {
      stale = computeFileFreshness(projectRoot, indexed) !== 'fresh';
    }
  }
  return baseSignals(coverage, {
    matchCount: 0,
    ambiguous: opts.ambiguous === true,
    notIndexed,
    stale,
  });
}
