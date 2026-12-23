/**
 * Invariants for the committed token-economy baseline, thresholds, and the
 * findings documented in docs/quality/token-economy-benchmark.md.
 *
 * These assertions are deliberately specific: if a future run changes a finding
 * (e.g. Rust starts encoding TOON for get_coupling, or search stops dropping
 * `_hints`), the baseline must be re-recorded and the doc updated in the same
 * change. That is the intended friction against silently inflated claims.
 */
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { evaluateChecks, flattenMetrics } from '../benchmarks/token-economy/lib/compare.js';
import { BASKET_CASES, PRESETS } from '../benchmarks/token-economy/lib/queries.js';
import type {
  BasketRow,
  FormatRow,
  RunArtifact,
  SurfaceRow,
  Thresholds,
} from '../benchmarks/token-economy/lib/types.js';
import { renderMarkdown } from '../benchmarks/token-economy/run.js';

const baselineRaw = readFileSync(
  new URL('../benchmarks/token-economy/baseline.json', import.meta.url),
  'utf8',
);
const thresholdsRaw = readFileSync(
  new URL('../benchmarks/token-economy/thresholds.json', import.meta.url),
  'utf8',
);
const baseline = JSON.parse(baselineRaw) as RunArtifact;
const thresholds = JSON.parse(thresholdsRaw) as Thresholds;

function surface(
  engine: 'ts' | 'rust',
  preset: string,
  profile: string,
  compactSchemas = false,
): SurfaceRow {
  const row = baseline.engines[engine].surfaces.find(
    (entry) =>
      entry.preset === preset &&
      entry.profile === profile &&
      entry.compactSchemas === compactSchemas,
  );
  if (!row) throw new Error(`surface not found: ${engine}/${preset}/${profile}/${compactSchemas}`);
  return row;
}

function basket(engine: 'ts' | 'rust', label: string): BasketRow {
  const row = baseline.engines[engine].basket.find((entry) => entry.label === label);
  if (!row) throw new Error(`basket row not found: ${engine}/${label}`);
  return row;
}

function toon(engine: 'ts' | 'rust', tool: string): FormatRow {
  const row = baseline.engines[engine].formats.toon.rows.find((entry) => entry.tool === tool);
  if (!row) throw new Error(`toon row not found: ${engine}/${tool}`);
  return row;
}

describe('baseline artifact hygiene', () => {
  it('is a v1 artifact measured on the frozen fixture with o200k', () => {
    expect(baseline.schema).toBe('token-economy-bench/v1');
    expect(baseline.build.fixtureFiles).toBe(46);
    expect(baseline.build.tokenizer).toBe('gpt-tokenizer/o200k_base');
    expect(baseline.commit).toMatch(/^[0-9a-f]{7,}$/);
    expect(baseline.generatedAt).toMatch(/^\d{4}-\d{2}-\d{2}T/);
  });

  it('contains no absolute temp paths or machine-specific roots', () => {
    expect(baselineRaw).not.toMatch(
      /\/private\/var\/folders\/|\/var\/folders\/|trace-token-economy-/,
    );
  });
});

describe('fixed surface baseline', () => {
  it('pins TS and Rust minimal/full costs', () => {
    const tsMin = surface('ts', 'minimal', 'generic');
    expect(tsMin).toMatchObject({
      tools: 29,
      schemaTokens: 8389,
      instructionsTokens: 678,
      totalTokens: 9067,
    });
    const tsFull = surface('ts', 'full', 'generic');
    expect(tsFull).toMatchObject({
      tools: 163,
      schemaTokens: 38705,
      instructionsTokens: 899,
      totalTokens: 39604,
    });
    const rustMin = surface('rust', 'minimal', 'generic');
    expect(rustMin).toMatchObject({ tools: 27, totalTokens: 8588 });
    const rustFull = surface('rust', 'full', 'generic');
    expect(rustFull).toMatchObject({ tools: 193, schemaTokens: 43728, totalTokens: 44627 });
    // `router` is the tiny surface: 10 tools and identical cost on both engines.
    expect(surface('ts', 'router', 'generic')).toMatchObject({ tools: 10, totalTokens: 1958 });
    expect(surface('rust', 'router', 'generic')).toMatchObject({ tools: 10, totalTokens: 1958 });
  });

  it('pins compact_schemas savings and host-profile deltas', () => {
    const tsMinimal = surface('ts', 'minimal', 'generic');
    const tsMinimalCompact = surface('ts', 'minimal', 'generic', true);
    expect(tsMinimalCompact.tools).toBe(tsMinimal.tools);
    expect(tsMinimalCompact.schemaTokens).toBe(6431);
    expect(tsMinimalCompact.totalTokens).toBe(7109);
    expect(tsMinimalCompact.totalTokens).toBeLessThan(tsMinimal.totalTokens);
    expect(surface('ts', 'full', 'generic', true).totalTokens).toBe(31678);

    for (const profile of ['claude-code', 'codex', 'cursor']) {
      const tsProfile = surface('ts', 'minimal', profile);
      expect(tsProfile.tools).toBe(28); // one tool suppressed for host-native hosts
      expect(tsProfile.totalTokens).toBeLessThan(tsMinimal.totalTokens);
      const rustProfile = surface('rust', 'minimal', profile);
      expect(rustProfile.tools).toBe(26);
      expect(rustProfile.totalTokens).toBeLessThan(
        surface('rust', 'minimal', 'generic').totalTokens,
      );
    }
    expect(surface('ts', 'minimal', 'claude-code').instructionsTokens).toBe(738);
    expect(surface('ts', 'minimal', 'codex').instructionsTokens).toBe(748);
    expect(surface('ts', 'minimal', 'cursor').instructionsTokens).toBe(740);
    // Rust has no compact_schemas surface rows.
    expect(baseline.engines.rust.surfaces.some((row) => row.compactSchemas)).toBe(false);
  });

  it('covers every preset on both engines', () => {
    for (const engine of ['ts', 'rust'] as const) {
      const presets = new Set(
        baseline.engines[engine].surfaces
          .filter((row) => row.profile === 'generic' && !row.compactSchemas)
          .map((row) => row.preset),
      );
      for (const preset of PRESETS) expect(presets.has(preset)).toBe(true);
    }
  });
});

describe('response basket baseline', () => {
  it('records every case on both engines with expected gaps only', () => {
    for (const engine of ['ts', 'rust'] as const) {
      expect(baseline.engines[engine].basket).toHaveLength(BASKET_CASES.length);
      expect(baseline.engines[engine].basketTotals.totalRows).toBe(BASKET_CASES.length);
    }
    expect(baseline.engines.ts.basketTotals).toMatchObject({ okRows: 28, totalRows: 28 });
    expect(baseline.engines.rust.basketTotals).toMatchObject({ okRows: 26, totalRows: 28 });
    expect(basket('rust', 'context:get_feature_context').status).toBe('missing');
    expect(basket('rust', 'context:get_feature_context').tool).toBe('get_feature_context');
    expect(basket('rust', 'session:get_preset_info').status).toBe('unsupported');
    expect(basket('ts', 'context:get_feature_context').status).toBe('ok');
    expect(basket('ts', 'session:get_preset_info').status).toBe('ok');
    // Non-gap rows are all ok on both engines.
    for (const basketCase of BASKET_CASES) {
      if (basketCase.expect?.rust) continue;
      expect(basket('ts', basketCase.id).status).toBe('ok');
      expect(basket('rust', basketCase.id).status).toBe('ok');
    }
  });

  it('pins the full-preset basket totals', () => {
    expect(baseline.engines.ts.basketTotals).toMatchObject({ tokens: 30861 });
    expect(baseline.engines.rust.basketTotals).toMatchObject({ tokens: 26343 });
  });
});

describe('TOON findings', () => {
  it('pins TS TOON raw vs comparable totals and lossless decode', () => {
    const ts = baseline.engines.ts.formats.toon;
    expect(ts).toMatchObject({
      jsonTotalTokens: 9437,
      toonTotalTokens: 7111,
      comparableJsonTotalTokens: 9359,
      reducedCount: 9,
      worseCount: 2,
      netReducedCount: 7,
      netWorseCount: 4,
      inflationAdjustedCount: 2,
      noEffectCount: 0,
      errorCount: 0,
      schemaNoToonCount: 0,
      missingToolCount: 0,
      analyzedCount: 11,
      valuesPreservedCount: 11,
      decodeFailureCount: 0,
    });
    expect(ts.deltaPct).toBeLessThan(0);
    expect(ts.netDeltaPct).toBeGreaterThan(ts.deltaPct); // fairer baseline narrows the claim
    expect(ts.netDeltaPct).toBeLessThan(0);
  });

  it('exposes the search and get_refactor_candidates inflated savings', () => {
    const search = toon('ts', 'search');
    expect(search.classification).toBe('reduced');
    expect(search.droppedKeys).toEqual(['_hints']);
    expect(search.netClassification).toBe('worse');
    expect(search.deltaPct).toBeLessThan(0);
    expect(search.comparableBaseTokens).toBeLessThan(search.baseTokens);
    expect(search.comparableDeltaPct).toBeGreaterThan(0);
    expect(search.inflationAdjusted).toBe(true);
    expect(search.valuesPreserved).toBe(true);
    expect(search.decodeOk).toBe(true);

    const refactor = toon('ts', 'get_refactor_candidates');
    expect(refactor.classification).toBe('reduced');
    expect(refactor.droppedKeys).toEqual(['data']);
    expect(refactor.baseTokens).toBe(53);
    expect(refactor.comparableBaseTokens).toBe(50);
    expect(refactor.altTokens).toBe(51);
    expect(refactor.netClassification).toBe('worse');
    expect(refactor.inflationAdjusted).toBe(true);
  });

  it('records the real TS TOON reductions and structural reshaping', () => {
    for (const tool of [
      'get_outline',
      'get_feature_context',
      'get_untested_symbols',
      'get_coupling',
      'get_pagerank',
      'get_complexity_report',
      'get_risk_hotspots',
    ]) {
      const row = toon('ts', tool);
      expect(row.netClassification).toBe('reduced');
      expect(row.inflationAdjusted).toBe(false);
      expect(row.decodeOk).toBe(true);
      expect(row.valuesPreserved).toBe(true);
    }
    expect(toon('ts', 'get_coupling').deltaPct).toBeLessThan(-30);
    expect(toon('ts', 'get_pagerank').deltaPct).toBeLessThan(-30);
    expect(toon('ts', 'get_coupling').droppedKeys).toEqual(['data']);
    expect(toon('ts', 'get_pagerank').droppedKeys).toEqual(['data']);
    expect(toon('ts', 'get_outline')).toMatchObject({
      exactMatch: false,
      addedNullColumns: true,
      droppedKeys: [],
      valuesPreserved: true,
    });
    expect(toon('ts', 'get_untested_symbols')).toMatchObject({
      exactMatch: true,
      addedNullColumns: false,
      droppedKeys: [],
    });
    // Tiny payloads pay TOON's envelope overhead.
    expect(toon('ts', 'query_decisions')).toMatchObject({
      classification: 'worse',
      droppedKeys: [],
    });
    expect(toon('ts', 'get_git_churn')).toMatchObject({ classification: 'worse', droppedKeys: [] });
  });

  it('exposes Rust schema inflation: only 2 tools encode TOON, 8 are unchanged', () => {
    const rust = baseline.engines.rust.formats.toon;
    expect(rust).toMatchObject({
      jsonTotalTokens: 7664,
      toonTotalTokens: 7405,
      comparableJsonTotalTokens: 7584,
      reducedCount: 2,
      worseCount: 0,
      noEffectCount: 8,
      errorCount: 0,
      schemaNoToonCount: 0,
      missingToolCount: 1,
      netReducedCount: 1,
      netWorseCount: 1,
      inflationAdjustedCount: 1,
      analyzedCount: 2,
      valuesPreservedCount: 2,
      decodeFailureCount: 0,
    });
    expect(toon('rust', 'get_feature_context').classification).toBe('missing_tool');
    const noEffect = rust.rows
      .filter((row) => row.classification === 'no_effect')
      .map((row) => row.tool)
      .sort();
    expect(noEffect).toEqual([
      'get_complexity_report',
      'get_coupling',
      'get_git_churn',
      'get_pagerank',
      'get_refactor_candidates',
      'get_risk_hotspots',
      'get_untested_symbols',
      'query_decisions',
    ]);
    for (const tool of noEffect) {
      expect(toon('rust', tool).droppedKeys).toEqual([]);
      expect(toon('rust', tool).deltaPct).toBe(0);
    }

    const search = toon('rust', 'search');
    expect(search.classification).toBe('reduced');
    expect(search.droppedKeys).toEqual(['_hints']);
    expect(search.netClassification).toBe('worse');
    expect(search.inflationAdjusted).toBe(true);
    expect(search.comparableBaseTokens).toBe(139);
    expect(search.altTokens).toBe(150);

    const outline = toon('rust', 'get_outline');
    expect(outline.netClassification).toBe('reduced');
    expect(outline.deltaPct).toBeLessThan(-20);
    expect(outline.exactMatch).toBe(true);
  });
});

describe('compact / auto wire-format baseline', () => {
  it('pins TS compact and auto totals', () => {
    const compact = baseline.engines.ts.formats.compact;
    expect(compact.supported).toBe(true);
    expect(compact.rows).toHaveLength(15);
    expect(compact).toMatchObject({
      jsonTotalTokens: 20628,
      compactTotalTokens: 17258,
      autoTotalTokens: 17220,
    });
    expect(compact.compactDeltaPct).toBeLessThan(0);
    expect(compact.autoDeltaPct).toBeLessThan(compact.compactDeltaPct);
    for (const row of compact.rows) {
      if (row.compactTokens < row.jsonTokens) expect(row.compactWrapped).toBe(true);
      if (row.autoWrapped) expect(row.autoTokens).toBe(row.compactTokens);
    }
    const worse = compact.rows
      .filter((row) => row.compactTokens > row.jsonTokens)
      .map((row) => row.label)
      .sort();
    expect(worse).toEqual([
      'check_quality_gates',
      'detect_antipatterns',
      'get_context_bundle',
      'get_feature_context',
      'get_symbol',
      'search',
    ]);
    for (const label of worse) {
      const row = compact.rows.find((entry) => entry.label === label);
      expect(row?.autoWrapped).toBe(false);
    }
  });

  it('records that Rust has no compact wire format', () => {
    expect(baseline.engines.rust.formats.compact.supported).toBe(false);
    expect(baseline.engines.rust.formats.compact.rows).toEqual([]);
    expect(baseline.engines.rust.formats.compact.note).toMatch(/no tools\.default_format/);
  });
});

describe('budget and truncation baseline', () => {
  it('pins TS env budget enforcement and the detect_antipatterns outlier', () => {
    const budget = baseline.engines.ts.budgets.envBudget;
    expect(budget).toMatchObject({
      supported: true,
      budget: 900,
      trimmableRows: 4,
      trimmableUnderBudget: 4,
      overBudgetWithWarning: ['detect_antipatterns'],
    });
    for (const row of budget.rows.filter((entry) => entry.trimmable)) {
      expect(row.underBudget).toBe(true);
      expect(row.hasTruncated).toBe(true);
      expect(row.hasContinuation).toBe(true);
      expect(row.budgetWarningCount).toBeGreaterThan(0);
    }
    const outlier = budget.rows.find((entry) => entry.label === 'detect_antipatterns');
    expect(outlier).toMatchObject({
      tokens: 976,
      underBudget: false,
      overByPct: 8.44,
      hasTruncated: false,
      hasContinuation: false,
      budgetWarningCount: 1,
    });
    expect(outlier?.budgetWarningCount).toBeGreaterThan(0);
  });

  it('pins Rust env budget being ignored despite the env var', () => {
    const budget = baseline.engines.rust.budgets.envBudget;
    expect(budget).toMatchObject({
      supported: false,
      budget: 900,
      trimmableRows: 3,
      trimmableUnderBudget: 0,
      overBudgetWithWarning: [],
    });
    for (const label of ['get_untested_symbols', 'find_usages', 'get_dead_code']) {
      const row = budget.rows.find((entry) => entry.label === label);
      expect(row).toBeDefined();
      expect(row?.underBudget).toBe(false);
      expect(row?.hasTruncated).toBe(false);
      expect(row?.hasContinuation).toBe(false);
      expect(row?.budgetWarningCount).toBe(0);
      expect(row?.overByPct).toBeGreaterThan(200);
    }
    // Content warnings are not budget notices.
    const dead = budget.rows.find((entry) => entry.label === 'get_dead_code');
    expect(dead?.warningCount).toBe(4);
    expect(dead?.budgetWarningCount).toBe(0);
    expect(budget.rows.find((entry) => entry.label === 'detect_antipatterns')?.underBudget).toBe(
      true,
    );
  });

  it('passes every explicit truncation case on both engines', () => {
    for (const engine of ['ts', 'rust'] as const) {
      const truncation = baseline.engines[engine].budgets.truncation;
      expect(truncation).toHaveLength(6);
      expect(baseline.engines[engine].budgets.truncationAllPassed).toBe(true);
      const byCase = new Map(truncation.map((row) => [row.case, row]));
      expect(byCase.get('find_usages_limit')?.details).toBe(
        engine === 'ts' ? 'truncated={"returned":5,"of":34}' : 'truncated={"returned":5,"of":33}',
      );
      expect(byCase.get('change_impact_cap')?.details).toContain('truncated=true dependents=25');
      expect(byCase.get('traverse_budget')?.details).toContain('truncated_by_budget=true');
      expect(byCase.get('traverse_nodes')?.details).toContain('truncated_by_nodes=true');
      expect(byCase.get('get_task_context_budget')?.details).toContain(
        engine === 'ts' ? 'truncated=true' : 'truncated=false',
      );
      expect(byCase.get('get_context_bundle_budget')?.details).toContain('truncated=false');
    }
  });
});

describe('determinism and cache-prefix baseline', () => {
  it('records volatile fields but stable normalized output', () => {
    const det = baseline.determinism;
    expect(det.totalRows).toBe(56);
    expect(det.exactEqualRows).toBe(49);
    expect(det.allNormalizedEqual).toBe(true);
    expect(det.allNormalizedTokenCountsIdentical).toBe(true);
    expect(det.exactDiffTools).toEqual([
      'get_feature_context',
      'get_index_health',
      'get_task_context',
      'query_decisions',
    ]);
    for (const tool of det.rawVolatileTools) {
      expect(thresholds.assertions.volatileTools).toContain(tool);
    }
    expect(det.maxRawTokenDelta).toBeLessThanOrEqual(thresholds.assertions.maxRawTokenDelta);
    for (const row of det.basket) {
      expect(row.normalizedEqual).toBe(true);
      expect(row.tokenDelta).toBe(row.tokensB - row.tokensA);
      if (row.rawTokensVolatile) {
        expect(thresholds.assertions.volatileTools).toContain(row.tool);
      }
    }
  });

  it('keeps tools/list, instructions and preset ordering stable across sessions', () => {
    expect(baseline.determinism.surfaces).toHaveLength(4);
    for (const row of baseline.determinism.surfaces) {
      expect(row).toMatchObject({ toolsListIdentical: true, instructionsIdentical: true });
    }
    for (const engine of ['ts', 'rust'] as const) {
      const cache = baseline.determinism.cachePrefix[engine];
      expect(cache).toBeDefined();
      if (!cache) continue;
      expect(cache.toolsListIdentical).toBe(true);
      expect(cache.instructionsIdentical).toBe(true);
      expect(cache.toolOrderStable).toBe(true);
      expect(Object.keys(cache.presetToolOrder).sort()).toEqual([...PRESETS].sort());
      for (const entry of Object.values(cache.presetToolOrder)) {
        expect(entry.tools).toBeGreaterThan(0);
        expect(entry.subsequenceOfFull).toBe(true);
      }
    }
  });
});

describe('thresholds contract', () => {
  it('passes the committed baseline against itself', () => {
    const report = evaluateChecks(baseline, baseline, thresholds);
    expect(report.failures).toEqual([]);
    expect(report.ok).toBe(true);
    expect(report.checks).toBeGreaterThan(300);
  });

  it('keys every hard cap against a metric that exists', () => {
    const metrics = flattenMetrics(baseline);
    expect(Object.keys(thresholds.hardCaps.surfaces)).toHaveLength(30);
    for (const [key, cap] of Object.entries(thresholds.hardCaps.surfaces)) {
      expect(metrics.get(key)).toBeDefined();
      expect(cap).toBeGreaterThanOrEqual(metrics.get(key) ?? 0);
    }
    for (const [engine, cap] of Object.entries(thresholds.hardCaps.basketTotals)) {
      const value = metrics.get(`basket_total:${engine}:tokens`);
      expect(value).toBeDefined();
      expect(cap).toBeGreaterThanOrEqual(value ?? 0);
    }
    for (const [key, cap] of Object.entries(thresholds.hardCaps.keyBasketTools)) {
      expect(metrics.get(key)).toBeDefined();
      expect(cap).toBeGreaterThanOrEqual(metrics.get(key) ?? 0);
    }
  });

  it('pins the documented assertion rules', () => {
    expect(thresholds.schema).toBe('token-economy-thresholds/v1');
    expect(thresholds.regression).toEqual({ surfacePct: 2, basketPct: 5, formatPct: 5 });
    expect(thresholds.assertions.volatileTools).toEqual([
      'get_feature_context',
      'get_index_health',
      'get_task_context',
      'query_decisions',
    ]);
    expect(thresholds.assertions.allowedDroppedKeys).toEqual(['_hints', 'data']);
    expect(thresholds.assertions.toon.ts).toMatchObject({
      minReducedTools: 9,
      maxInflationAdjusted: 2,
      minNetReducedTools: 7,
    });
    expect(thresholds.assertions.toon.rust).toMatchObject({
      minReducedTools: 2,
      maxNoEffectTools: 8,
      maxInflationAdjusted: 1,
    });
    expect(thresholds.assertions.budget).toMatchObject({
      envBudget: 900,
      maxOverPctWithWarning: 10,
      requireRustEnvBudgetUnsupported: true,
      requireTruncationCases: true,
    });
  });
});

describe('generated markdown', () => {
  it('renders every section and the key findings from the baseline', () => {
    const markdown = renderMarkdown(baseline);
    expect(markdown).toContain('## Fixed surface (tools/list + initialize instructions)');
    expect(markdown).toContain('## Response basket (full preset, o200k tokens)');
    expect(markdown).toContain('## TOON vs JSON');
    expect(markdown).toContain('## Compact wire format vs JSON (TS only)');
    expect(markdown).toContain('## Determinism and cache prefix');
    expect(markdown).toContain('## Response budgets (env=900) and truncation markers');
    expect(markdown).toContain('inflationAdjusted=2');
    expect(markdown).toContain('raw 9437 → 7111');
    expect(markdown).toContain('values preserved=11/11');
    expect(markdown).toContain('env budget enforced=true; trimmable under budget=4/4');
    expect(markdown).toContain('env budget enforced=false; trimmable under budget=0/3');
    expect(markdown).toContain(
      '| ts | search | 204 | 153 | -25 | reduced | 134 | 14.18 | worse | _hints |',
    );
  });
});
