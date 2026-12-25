import { describe, expect, it } from 'vitest';
import {
  baseSignals,
  buildVerdictMeta,
  deriveVerdict,
  mergeVerdictMeta,
  VERDICT_REASONS,
  type VerdictSignals,
} from '../result-verdict.js';

function signals(partial: Partial<VerdictSignals> = {}): VerdictSignals {
  return {
    matchCount: 0,
    indexedFiles: 10,
    indexedSymbols: 20,
    partialFiles: 0,
    errorFiles: 0,
    ...partial,
  };
}

describe('retrieval verdict derivation (P0.4)', () => {
  it('reports found for results on a healthy index', () => {
    expect(deriveVerdict(signals({ matchCount: 2 }))).toEqual({ verdict: 'found', reasons: [] });
  });

  it('reports confident absent with no_match for zero results on a healthy index', () => {
    expect(deriveVerdict(signals())).toEqual({ verdict: 'absent', reasons: ['no_match'] });
  });

  it('degrades an empty index even when a fallback scan found matches', () => {
    const result = deriveVerdict(signals({ indexedFiles: 0, matchCount: 1, fallbackScan: true }));
    expect(result.verdict).toBe('degraded');
    expect(result.reasons).toEqual(['index_empty', 'fallback_scan']);
  });

  it('degrades an unindexed file', () => {
    const result = deriveVerdict(signals({ notIndexed: true }));
    expect(result).toEqual({ verdict: 'degraded', reasons: ['not_indexed'] });
  });

  it('degrades an unsupported language', () => {
    const result = deriveVerdict(signals({ unsupportedLanguage: true }));
    expect(result).toEqual({ verdict: 'degraded', reasons: ['unsupported_language'] });
  });

  it('degrades an ambiguous symbol lookup', () => {
    const result = deriveVerdict(signals({ ambiguous: true }));
    expect(result).toEqual({ verdict: 'degraded', reasons: ['symbol_ambiguous'] });
  });

  it('degrades zero results on a partial or truncated index', () => {
    expect(deriveVerdict(signals({ partialFiles: 1 }))).toEqual({
      verdict: 'degraded',
      reasons: ['index_partial'],
    });
    expect(deriveVerdict(signals({ indexTruncated: { found: 100, limit: 10 } }))).toEqual({
      verdict: 'degraded',
      reasons: ['index_partial'],
    });
  });

  it('degrades zero results on a stale index but keeps found with an index_stale reason when results exist', () => {
    expect(deriveVerdict(signals({ stale: true }))).toEqual({
      verdict: 'degraded',
      reasons: ['index_stale'],
    });
    expect(deriveVerdict(signals({ stale: true, matchCount: 1 }))).toEqual({
      verdict: 'found',
      reasons: ['index_stale'],
    });
  });

  it('reports partial with results_truncated when the response was capped', () => {
    expect(deriveVerdict(signals({ matchCount: 2, truncated: true }))).toEqual({
      verdict: 'partial',
      reasons: ['results_truncated'],
    });
  });

  it('degrades zero results from a capped scan rather than claiming absence', () => {
    expect(deriveVerdict(signals({ truncated: true }))).toEqual({
      verdict: 'degraded',
      reasons: ['results_truncated'],
    });
  });

  it('degrades resolver coverage caveats even when a result is present', () => {
    const result = deriveVerdict(
      signals({ matchCount: 1, edgeCaveat: 'low_edge_resolution', fallbackScan: true }),
    );
    expect(result.verdict).toBe('degraded');
    expect(result.reasons).toEqual(['low_edge_resolution', 'fallback_scan']);
  });

  it('emits the full documented reason enum in canonical order', () => {
    expect(VERDICT_REASONS).toEqual([
      'no_match',
      'index_empty',
      'index_partial',
      'index_stale',
      'not_indexed',
      'unsupported_language',
      'symbol_ambiguous',
      'no_call_edges',
      'sparse_call_edges',
      'low_edge_resolution',
      'resolver_gap_suspected',
      'fallback_scan',
      'results_truncated',
    ]);
  });

  it('includes coverage metadata by default and drops it under minimal', () => {
    const s = baseSignals(
      {
        indexedFiles: 12,
        indexedSymbols: 34,
        partialFiles: 2,
        errorFiles: 1,
        indexTruncated: null,
      },
      { matchCount: 1, stale: false },
    );
    const full = buildVerdictMeta(s);
    expect(full).toEqual({
      verdict: 'found',
      reasons: ['index_partial'],
      coverage: {
        indexed_files: 12,
        indexed_symbols: 34,
        stale: false,
        partial_files: 2,
        error_files: 1,
      },
    });
    expect(buildVerdictMeta(s, { minimal: true })).toEqual({
      verdict: 'found',
      reasons: ['index_partial'],
    });
  });

  it('mergeVerdictMeta preserves existing _meta keys', () => {
    const merged = mergeVerdictMeta(
      { freshness: { fresh: 1 }, confidence: 0.9 },
      signals({ matchCount: 1 }),
    );
    expect(merged).toMatchObject({
      freshness: { fresh: 1 },
      confidence: 0.9,
      verdict: 'found',
      reasons: [],
    });
    expect(merged.coverage).toBeDefined();
  });
});
