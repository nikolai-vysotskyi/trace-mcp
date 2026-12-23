/**
 * Unit tests for the token-economy benchmark harness internals.
 *
 * These never spawn a server: they pin tokenizer behavior, volatile-field
 * normalization, the TOON round-trip accounting, compare/check failure modes,
 * and the committed fixture size so `pnpm test` stays fast while still proving
 * the harness catches regressions and inflated claims.
 */
import { readFileSync } from 'node:fs';
import { encode as toonEncode } from '@toon-format/toon';
import { describe, expect, it } from 'vitest';
import {
  compareArtifacts,
  evaluateChecks,
  flattenMetrics,
} from '../benchmarks/token-economy/lib/compare.js';
import { countFixtureFiles } from '../benchmarks/token-economy/lib/fixture.js';
import {
  normalizeResponse,
  roundFloats,
  responsesEquivalent,
} from '../benchmarks/token-economy/lib/normalize.js';
import {
  extractSymbolId,
  resolveArgs,
  toolAdvertisesToon,
} from '../benchmarks/token-economy/lib/queries.js';
import {
  countTokens,
  measureText,
  percentDelta,
} from '../benchmarks/token-economy/lib/tokenize.js';
import { analyzeToonRoundtrip } from '../benchmarks/token-economy/lib/toon-compare.js';
import type { FormatRow, RunArtifact, Thresholds } from '../benchmarks/token-economy/lib/types.js';

const baseline = JSON.parse(
  readFileSync(new URL('../benchmarks/token-economy/baseline.json', import.meta.url), 'utf8'),
) as RunArtifact;
const thresholds = JSON.parse(
  readFileSync(new URL('../benchmarks/token-economy/thresholds.json', import.meta.url), 'utf8'),
) as Thresholds;

function cloneBaseline(): RunArtifact {
  return structuredClone(baseline);
}

function findRow<T extends { label?: string; tool?: string }>(rows: T[], key: string): T {
  const row = rows.find((entry) => entry.label === key || entry.tool === key);
  if (!row) throw new Error(`row not found: ${key}`);
  return row;
}

function findToonRow(artifact: RunArtifact, engine: 'ts' | 'rust', tool: string): FormatRow {
  const row = artifact.engines[engine].formats.toon.rows.find((entry) => entry.tool === tool);
  if (!row) throw new Error(`toon row not found: ${engine}/${tool}`);
  return row;
}

describe('tokenize', () => {
  it('measures chars, bytes and o200k tokens without estimating from chars/4', () => {
    expect(countTokens('')).toBe(0);
    const measured = measureText('export function signToken(userId: string): string');
    expect(measured.chars).toBeGreaterThan(0);
    expect(measured.bytes).toBeGreaterThan(0);
    // Bytes differ from chars for non-ASCII, so byte-aware measurement matters.
    const unicode = measureText('héllo → 世界');
    expect(unicode.bytes).toBeGreaterThan(unicode.chars);
    expect(unicode.tokens).toBeGreaterThan(0);
  });

  it('computes percent deltas with a defined zero baseline', () => {
    expect(percentDelta(200, 150)).toBe(-25);
    expect(percentDelta(100, 110)).toBe(10);
    expect(percentDelta(0, 0)).toBe(0);
    expect(percentDelta(0, 5)).toBe(100);
  });
});

describe('normalize', () => {
  it('ignores ISO timestamps, epoch-ms timestamp keys and timing fields', () => {
    expect(
      responsesEquivalent(
        '{"created_at":"2026-01-01T00:00:00.000Z","updated_at":1798030889000,"elapsedMs":12,"v":1}',
        '{"created_at":"2026-02-02T03:04:05Z","updated_at":1798030891000,"elapsedMs":99,"v":1}',
        '',
      ),
    ).toBe(true);
    expect(
      responsesEquivalent(
        '{"progress":{"startedAt":1798030889553,"completedAt":1798030889737,"phase":"completed"}}',
        '{"progress":{"startedAt":1798030890241,"completedAt":1798030890433,"phase":"completed"}}',
        '',
      ),
    ).toBe(true);
  });

  it('rounds float ranking noise but keeps real numeric changes', () => {
    expect(roundFloats({ score: 0.694786054 })).toEqual({ score: 0.6948 });
    expect(responsesEquivalent('{"score":0.694786054}', '{"score":0.694786114}', '')).toBe(true);
    expect(responsesEquivalent('{"score":0.6947}', '{"score":0.6951}', '')).toBe(false);
  });

  it('replaces the per-arm fixture root and temp prefixes', () => {
    const a = normalizeResponse(
      '{"root":"/private/var/folders/x/repo/src/a.ts"}',
      '/private/var/folders/x/repo',
    );
    const b = normalizeResponse(
      '{"root":"/private/var/folders/y/repo/src/a.ts"}',
      '/private/var/folders/y/repo',
    );
    expect(a).toBe('{"root":"<ROOT>/src/a.ts"}');
    expect(a).toBe(b);
  });

  it('still detects payload changes', () => {
    expect(responsesEquivalent('{"total":1}', '{"total":2}', '')).toBe(false);
  });
});

describe('analyzeToonRoundtrip', () => {
  it('recognizes an exact lossless re-encoding', () => {
    const base = { items: [{ symbol_id: 'a', score: 0.5 }], total: 1 };
    const baseText = JSON.stringify(base);
    const toonText = toonEncode(base);
    const comparison = analyzeToonRoundtrip(
      baseText,
      toonText,
      countTokens(baseText),
      countTokens(toonText),
    );
    expect(comparison).toMatchObject({
      decodeOk: true,
      exactMatch: true,
      valuesPreserved: true,
      addedNullColumns: false,
      droppedKeys: [],
      inflationAdjusted: false,
    });
  });

  it('treats added null columns as structurally different but value-preserving', () => {
    const baseText = JSON.stringify({ items: [{ symbol_id: 'a' }], total: 1 });
    const toonText = toonEncode({ items: [{ symbol_id: 'a', fqn: null }], total: 1 });
    const comparison = analyzeToonRoundtrip(
      baseText,
      toonText,
      countTokens(baseText),
      countTokens(toonText),
    );
    expect(comparison).toMatchObject({
      decodeOk: true,
      exactMatch: false,
      addedNullColumns: true,
      valuesPreserved: true,
      droppedKeys: [],
    });
  });

  it('flags a raw saving that exists only because TOON dropped _hints', () => {
    const base = {
      items: [{ symbol_id: 'a' }],
      _hints: Array.from({ length: 12 }, (_, index) => ({ tool: 'get_symbol', index })),
    };
    const baseText = JSON.stringify(base);
    const toonText = toonEncode({ items: base.items });
    const withoutHints = JSON.stringify({ items: base.items });
    const comparison = analyzeToonRoundtrip(
      baseText,
      toonText,
      countTokens(baseText),
      countTokens(toonText),
    );
    expect(countTokens(toonText)).toBeLessThan(countTokens(baseText));
    expect(comparison.droppedKeys).toEqual(['_hints']);
    expect(comparison.comparableBaseTokens).toBe(countTokens(withoutHints));
    expect(comparison.comparableDeltaPct).toBeGreaterThanOrEqual(0);
    expect(comparison.netClassification).not.toBe('reduced');
    expect(comparison.inflationAdjusted).toBe(true);
    expect(comparison.valuesPreserved).toBe(true);
  });

  it('unwraps a bare-array TOON payload and records the dropped envelope key', () => {
    const rows = [{ file: 'a.ts', ca: 0, ce: 5 }];
    const baseText = JSON.stringify({ data: rows });
    const toonText = toonEncode(rows);
    const comparison = analyzeToonRoundtrip(
      baseText,
      toonText,
      countTokens(baseText),
      countTokens(toonText),
    );
    expect(comparison.droppedKeys).toEqual(['data']);
    expect(comparison.comparableBaseTokens).toBe(countTokens(JSON.stringify(rows)));
    expect(comparison.valuesPreserved).toBe(true);
    expect(comparison.exactMatch).toBe(false);
  });

  it('detects value changes and undecodable output', () => {
    const baseText = JSON.stringify({ items: [{ a: 1 }], total: 1 });
    const changed = analyzeToonRoundtrip(
      baseText,
      toonEncode({ items: [{ a: 2 }], total: 1 }),
      countTokens(baseText),
      10,
    );
    expect(changed.decodeOk).toBe(true);
    expect(changed.valuesPreserved).toBe(false);

    const broken = analyzeToonRoundtrip(baseText, '{"level":"unreached","untested":[]}', 20, 20);
    expect(broken.decodeOk).toBe(false);
    expect(broken.valuesPreserved).toBe(false);
    expect(broken.decodeError).toBeTruthy();
  });
});

describe('query helpers', () => {
  it('resolves only exact $SIGN placeholders', () => {
    expect(resolveArgs({ symbol_id: '$SIGN', other: 'x$SIGN' }, 'sym')).toEqual({
      symbol_id: 'sym',
      other: 'x$SIGN',
    });
  });

  it('extracts symbol ids from search items, matches and compact text', () => {
    expect(extractSymbolId('{"items":[{"symbol_id":"a"}]}')).toBe('a');
    expect(extractSymbolId('{"matches":[{"symbol_id":"b"}]}')).toBe('b');
    expect(extractSymbolId('{"__wire":"compact-v1","body":{"items":[{"symbol_id":"c"}]}}')).toBe(
      'c',
    );
    expect(extractSymbolId('no ids here')).toBeNull();
  });

  it('reads the advertised output_format enum', () => {
    const schema = (enumValues: string[]) => ({
      inputSchema: { properties: { output_format: { enum: enumValues } } },
    });
    expect(toolAdvertisesToon(schema(['json', 'markdown', 'toon']))).toBe(true);
    expect(toolAdvertisesToon(schema(['json', 'sarif']))).toBe(false);
    expect(toolAdvertisesToon(undefined)).toBe(false);
  });
});

describe('fixture', () => {
  it('has the frozen 46-file fixture', () => {
    expect(countFixtureFiles()).toBe(46);
  });
});

describe('compareArtifacts', () => {
  it('reports zero deltas for an identical artifact', () => {
    const result = compareArtifacts(baseline, cloneBaseline(), thresholds.regression);
    expect(result.regressions).toEqual([]);
    expect(result.improvements).toEqual([]);
    expect(result.unchanged).toBeGreaterThan(100);
  });

  it('names a basket regression that exceeds the allowed percentage', () => {
    const after = cloneBaseline();
    const row = findRow(after.engines.ts.basket, 'nav:find_usages');
    row.tokens = Math.round(row.tokens * 1.1);
    const result = compareArtifacts(baseline, after, thresholds.regression);
    const regression = result.regressions.find(
      (entry) => entry.key === 'basket:ts:nav:find_usages:tokens',
    );
    expect(regression).toBeDefined();
    expect(regression?.allowedPct).toBe(5);
    expect(regression?.deltaPct).toBeGreaterThan(5);
  });

  it('allows a small drift within tolerance and flags surface +3%', () => {
    const within = cloneBaseline();
    const row = findRow(within.engines.ts.basket, 'nav:find_usages');
    row.tokens = Math.round(row.tokens * 1.04);
    expect(compareArtifacts(baseline, within, thresholds.regression).regressions).toEqual([]);

    const surfaceDrift = cloneBaseline();
    const surface = surfaceDrift.engines.ts.surfaces.find(
      (entry) =>
        entry.engine === 'ts' &&
        entry.preset === 'minimal' &&
        entry.profile === 'generic' &&
        !entry.compactSchemas,
    );
    expect(surface).toBeDefined();
    if (!surface) return;
    surface.totalTokens = Math.round(surface.totalTokens * 1.03);
    const result = compareArtifacts(baseline, surfaceDrift, thresholds.regression);
    expect(result.regressions.some((entry) => entry.key.includes('surface:ts:minimal'))).toBe(true);
  });

  it('records improvements and missing metrics', () => {
    const improved = cloneBaseline();
    const row = findRow(improved.engines.ts.basket, 'quality:get_untested_symbols');
    row.tokens = Math.round(row.tokens * 0.9);
    const improvement = compareArtifacts(
      baseline,
      improved,
      thresholds.regression,
    ).improvements.find((entry) => entry.key === 'basket:ts:quality:get_untested_symbols:tokens');
    expect(improvement?.deltaPct).toBeLessThan(0);

    const removed = cloneBaseline();
    removed.engines.ts.basket = removed.engines.ts.basket.filter(
      (entry) => entry.label !== 'nav:find_usages',
    );
    const result = compareArtifacts(baseline, removed, thresholds.regression);
    expect(
      result.regressions.some(
        (entry) => entry.key === 'basket:ts:nav:find_usages:tokens' && entry.after === -1,
      ),
    ).toBe(true);
  });

  it('exposes flat metrics keyed the same way thresholds use', () => {
    const metrics = flattenMetrics(baseline);
    expect(metrics.get('surface:ts:minimal:generic:totalTokens')).toBe(9067);
    expect(metrics.get('surface:ts:minimal:generic:compact:totalTokens')).toBe(7109);
    expect(metrics.get('format:ts:toon:search:toonTokens')).toBe(153);
    expect(metrics.get('format:ts:compact_total:autoTokens')).toBeLessThan(
      metrics.get('format:ts:compact_total:compactTokens') ?? 0,
    );
  });
});

describe('evaluateChecks', () => {
  it('passes the committed baseline against its thresholds', () => {
    const report = evaluateChecks(baseline, baseline, thresholds);
    expect(report.failures).toEqual([]);
    expect(report.ok).toBe(true);
    expect(report.checks).toBeGreaterThan(250);
  });

  it('fails a regression and names the metric', () => {
    const after = cloneBaseline();
    const row = findRow(after.engines.ts.basket, 'nav:find_usages');
    row.tokens = Math.round(row.tokens * 1.1);
    const report = evaluateChecks(after, baseline, thresholds);
    expect(report.ok).toBe(false);
    expect(
      report.failures.some((failure) => failure.includes('basket:ts:nav:find_usages:tokens')),
    ).toBe(true);
  });

  it('fails a cross-session determinism break', () => {
    const after = cloneBaseline();
    after.determinism.allNormalizedEqual = false;
    const report = evaluateChecks(after, baseline, thresholds);
    expect(
      report.failures.some((failure) => failure.includes('normalized responses differed')),
    ).toBe(true);

    const volatile = cloneBaseline();
    volatile.determinism.rawVolatileTools = [...volatile.determinism.rawVolatileTools, 'search'];
    const volatileReport = evaluateChecks(volatile, baseline, thresholds);
    expect(
      volatileReport.failures.some((failure) =>
        failure.includes('raw token count of "search" drifted'),
      ),
    ).toBe(true);
  });

  it('fails when TOON drops an unexpected key or loses values', () => {
    const dropped = cloneBaseline();
    findToonRow(dropped, 'ts', 'search').droppedKeys = ['_hints', '_meta'];
    const droppedReport = evaluateChecks(dropped, baseline, thresholds);
    expect(
      droppedReport.failures.some((failure) => failure.includes('dropped unexpected key "_meta"')),
    ).toBe(true);

    const lossy = cloneBaseline();
    findToonRow(lossy, 'ts', 'get_coupling').valuesPreserved = false;
    const lossyReport = evaluateChecks(lossy, baseline, thresholds);
    expect(
      lossyReport.failures.some((failure) => failure.includes('decoded TOON values differ')),
    ).toBe(true);
  });

  it('fails when auto wraps a response that compact made larger', () => {
    const after = cloneBaseline();
    const row = after.engines.ts.formats.compact.rows.find(
      (entry) => entry.label === 'check_quality_gates',
    );
    expect(row).toBeDefined();
    if (!row) return;
    expect(row.compactTokens).toBeGreaterThan(row.jsonTokens);
    row.autoWrapped = true;
    row.autoTokens = row.compactTokens;
    const report = evaluateChecks(after, baseline, thresholds);
    expect(
      report.failures.some((failure) =>
        failure.includes('auto selected the compact envelope for "check_quality_gates"'),
      ),
    ).toBe(true);
  });

  it('fails if Rust starts enforcing the env response budget', () => {
    const after = cloneBaseline();
    after.engines.rust.budgets.envBudget.supported = true;
    const report = evaluateChecks(after, baseline, thresholds);
    expect(
      report.failures.some((failure) =>
        failure.includes('Rust env budget unexpectedly reported as supported'),
      ),
    ).toBe(true);
  });

  it('fails when a basket tool status changes from its expected value', () => {
    const after = cloneBaseline();
    findRow(after.engines.rust.basket, 'context:get_feature_context').status = 'ok';
    const report = evaluateChecks(after, baseline, thresholds);
    expect(
      report.failures.some((failure) =>
        failure.includes('rust basket "context:get_feature_context" status ok, expected missing'),
      ),
    ).toBe(true);
  });
});
