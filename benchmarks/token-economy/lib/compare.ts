/**
 * Before/after comparison and threshold enforcement for token-economy runs.
 *
 * `compareArtifacts` is deliberately metric-level: every surface row, basket
 * tool, format row, and total becomes a flat `key -> tokens|chars` reading, so
 * a regression report names the exact tool and number that grew. Actual-before
 * onto `baseline`: an unchanged build produces zero deltas, an optimization PR
 * produces negative deltas, and a regression over the allowed percentage fails
 * the check.
 */
import { BASKET_CASES, PRESETS, TRUNCATION_CASES } from './queries.js';
import type {
  CheckReport,
  CompareResult,
  Engine,
  MetricDelta,
  RunArtifact,
  Thresholds,
} from './types.js';

export const DEFAULT_REGRESSION = { surfacePct: 2, basketPct: 5, formatPct: 5 };

export function flattenMetrics(artifact: RunArtifact): Map<string, number> {
  const metrics = new Map<string, number>();
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const results = artifact.engines?.[engine];
    if (!results) continue;
    for (const surface of results.surfaces) {
      const suffix = surface.compactSchemas ? ':compact' : '';
      const base = `surface:${surface.engine}:${surface.preset}:${surface.profile}${suffix}`;
      metrics.set(`${base}:totalTokens`, surface.totalTokens);
      metrics.set(`${base}:schemaTokens`, surface.schemaTokens);
      metrics.set(`${base}:instructionsTokens`, surface.instructionsTokens);
    }
    for (const row of results.basket) {
      metrics.set(`basket:${row.engine}:${row.label}:tokens`, row.tokens);
    }
    metrics.set(`basket_total:${engine}:tokens`, results.basketTotals.tokens);
    metrics.set(`basket_total:${engine}:chars`, results.basketTotals.chars);
    for (const row of results.formats.toon.rows) {
      metrics.set(`format:${engine}:toon:${row.label}:jsonTokens`, row.baseTokens);
      metrics.set(`format:${engine}:toon:${row.label}:toonTokens`, row.altTokens);
    }
    if (results.formats.compact.supported) {
      for (const row of results.formats.compact.rows) {
        metrics.set(`format:${engine}:compact:${row.label}:jsonTokens`, row.jsonTokens);
        metrics.set(`format:${engine}:compact:${row.label}:compactTokens`, row.compactTokens);
        metrics.set(`format:${engine}:compact:${row.label}:autoTokens`, row.autoTokens);
      }
      metrics.set(
        `format:${engine}:compact_total:compactTokens`,
        results.formats.compact.compactTotalTokens,
      );
      metrics.set(
        `format:${engine}:compact_total:autoTokens`,
        results.formats.compact.autoTotalTokens,
      );
    }
  }
  return metrics;
}

function allowedPctForKey(key: string, regression: Thresholds['regression']): number {
  if (key.startsWith('surface:')) return regression.surfacePct;
  if (key.startsWith('basket')) return regression.basketPct;
  if (key.startsWith('format:')) return regression.formatPct;
  return regression.basketPct;
}

export function compareArtifacts(
  before: RunArtifact,
  after: RunArtifact,
  regression: Thresholds['regression'] = DEFAULT_REGRESSION,
): CompareResult {
  const beforeMetrics = flattenMetrics(before);
  const afterMetrics = flattenMetrics(after);
  const keys = new Set([...beforeMetrics.keys(), ...afterMetrics.keys()]);
  const rows: MetricDelta[] = [];
  const regressions: MetricDelta[] = [];
  const improvements: MetricDelta[] = [];
  let unchanged = 0;
  const missing: MetricDelta[] = [];

  for (const key of keys) {
    const b = beforeMetrics.get(key);
    const a = afterMetrics.get(key);
    const allowedPct = allowedPctForKey(key, regression);
    if (b === undefined || a === undefined) {
      // A metric present on only one side is reported with the missing side as
      // -1 so compare never silently drops a tool.
      const beforeValue = b ?? -1;
      const afterValue = a ?? -1;
      const delta = afterValue - beforeValue;
      const deltaPct = b === undefined || b === 0 ? (a === undefined ? 0 : 100) : 0;
      const row: MetricDelta = {
        key,
        before: beforeValue,
        after: afterValue,
        delta,
        deltaPct,
        allowedPct,
      };
      rows.push(row);
      missing.push(row);
      if (a === undefined) regressions.push(row);
      continue;
    }
    const delta = a - b;
    const deltaPct = b === 0 ? (a === 0 ? 0 : 100) : Number(((delta / b) * 100).toFixed(2));
    const row: MetricDelta = { key, before: b, after: a, delta, deltaPct, allowedPct };
    rows.push(row);
    if (delta === 0) {
      unchanged += 1;
      continue;
    }
    if (delta > 0 && deltaPct > allowedPct + 1e-9) regressions.push(row);
    if (delta < 0) improvements.push(row);
  }

  // Missing-on-one-side rows are always failures in a regression check; keep
  // them sorted alongside real regressions.
  for (const row of missing) {
    if (!regressions.includes(row)) regressions.push(row);
  }
  improvements.sort((x, y) => x.deltaPct - y.deltaPct);
  regressions.sort((x, y) => y.deltaPct - x.deltaPct);
  return { rows, regressions, improvements, unchanged };
}

export function formatCompareMarkdown(result: CompareResult, maxRows = 200): string {
  const changed = result.rows.filter((row) => row.delta !== 0);
  const lines: string[] = [];
  lines.push('| metric | before | after | delta | delta % | allowed % | verdict |');
  lines.push('| --- | ---: | ---: | ---: | ---: | ---: | --- |');
  for (const row of changed.slice(0, maxRows)) {
    let verdict = 'improved';
    if (row.before === -1) verdict = 'added';
    else if (row.after === -1) verdict = 'removed';
    else if (row.delta > 0 && row.deltaPct > row.allowedPct + 1e-9) verdict = 'REGRESSION';
    else if (row.delta > 0) verdict = 'within tolerance';
    lines.push(
      `| ${row.key} | ${row.before} | ${row.after} | ${row.delta > 0 ? '+' : ''}${row.delta} | ${row.deltaPct > 0 ? '+' : ''}${row.deltaPct}% | ${row.allowedPct}% | ${verdict} |`,
    );
  }
  if (changed.length > maxRows) {
    lines.push(`| … ${changed.length - maxRows} more changed metrics | | | | | | |`);
  }
  lines.push('');
  lines.push(
    `Changed metrics: ${changed.length} · improved: ${result.improvements.length} · regressions: ${result.regressions.length} · unchanged: ${result.unchanged}`,
  );
  return lines.join('\n');
}

/**
 * Validate a freshly measured artifact against the committed baseline and the
 * structural assertions in `thresholds`. Every failure explains what grew and
 * by how much, so a CI log points at the offending tool or preset directly.
 */
export function evaluateChecks(
  artifact: RunArtifact,
  baseline: RunArtifact,
  thresholds: Thresholds,
): CheckReport {
  const failures: string[] = [];
  let checks = 0;
  const expect = (condition: boolean, message: string): void => {
    checks += 1;
    if (!condition) failures.push(message);
  };

  expect(
    artifact.schema === 'token-economy-bench/v1',
    'artifact schema is not token-economy-bench/v1',
  );
  expect(
    thresholds.schema === 'token-economy-thresholds/v1',
    'thresholds schema is not token-economy-thresholds/v1',
  );

  // ── Regression vs baseline ────────────────────────────────────────────────
  const comparison = compareArtifacts(baseline, artifact, thresholds.regression);
  for (const row of comparison.regressions) {
    failures.push(
      row.after === -1
        ? `missing metric "${row.key}" present in baseline (${row.before})`
        : row.before === -1
          ? `new metric "${row.key}" = ${row.after} has no baseline (update baseline deliberately or remove it)`
          : `regression "${row.key}": ${row.before} → ${row.after} (+${row.deltaPct}%, allowed +${row.allowedPct}%)`,
    );
  }
  checks += 1;

  const metrics = flattenMetrics(artifact);

  // ── Absolute hard caps ────────────────────────────────────────────────────
  for (const [key, cap] of Object.entries(thresholds.hardCaps.surfaces)) {
    const value = metrics.get(key);
    expect(
      value !== undefined,
      `hard cap ${key} (<= ${cap}) has no matching surface metric — threshold key drifted from the artifact`,
    );
    if (value !== undefined) {
      expect(value <= cap, `hard cap ${key}: ${value} > ${cap} tokens`);
    }
  }
  for (const [engine, cap] of Object.entries(thresholds.hardCaps.basketTotals)) {
    const key = `basket_total:${engine}:tokens`;
    const value = metrics.get(key);
    expect(value !== undefined, `hard cap ${key} has no matching metric`);
    if (value !== undefined) expect(value <= cap, `hard cap ${key}: ${value} > ${cap} tokens`);
  }
  for (const [key, cap] of Object.entries(thresholds.hardCaps.keyBasketTools)) {
    const value = metrics.get(key);
    expect(value !== undefined, `hard cap ${key} has no matching metric`);
    if (value !== undefined) expect(value <= cap, `hard cap ${key}: ${value} > ${cap} tokens`);
  }

  // ── Basket structure + expected statuses ──────────────────────────────────
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const rows = artifact.engines?.[engine]?.basket ?? [];
    expect(
      rows.length === BASKET_CASES.length,
      `${engine} basket has ${rows.length} rows, expected ${BASKET_CASES.length}`,
    );
    const byLabel = new Map(rows.map((row) => [row.label, row]));
    for (const basketCase of BASKET_CASES) {
      const row = byLabel.get(basketCase.id);
      if (!row) {
        expect(false, `${engine} basket missing row "${basketCase.id}"`);
        continue;
      }
      const expected = basketCase.expect?.[engine] ?? 'ok';
      expect(
        row.status === expected,
        `${engine} basket "${basketCase.id}" status ${row.status}, expected ${expected}${row.note ? ` (${row.note})` : ''}`,
      );
    }
    const totals = artifact.engines?.[engine]?.basketTotals;
    expect(
      totals !== undefined && totals.totalRows === BASKET_CASES.length,
      `${engine} basket totals do not cover every case`,
    );
  }

  // ── Determinism + cache-prefix stability ──────────────────────────────────
  const det = artifact.determinism;
  if (thresholds.assertions.determinism) {
    expect(det.totalRows > 0, 'determinism basket comparison has no rows');
    expect(
      det.allNormalizedTokenCountsIdentical,
      'determinism: normalized token counts differed between fresh sessions',
    );
    expect(
      det.allNormalizedEqual,
      'determinism: normalized responses differed between fresh sessions',
    );
    const allowedVolatile = new Set(thresholds.assertions.volatileTools);
    for (const tool of det.exactDiffTools) {
      expect(
        allowedVolatile.has(tool),
        `determinism: raw text of "${tool}" changed across fresh sessions and is not in allowed volatileTools`,
      );
    }
    for (const tool of det.rawVolatileTools) {
      expect(
        allowedVolatile.has(tool),
        `determinism: raw token count of "${tool}" drifted across fresh sessions and is not in allowed volatileTools`,
      );
    }
    expect(
      det.maxRawTokenDelta <= thresholds.assertions.maxRawTokenDelta,
      `determinism: raw token drift ${det.maxRawTokenDelta} exceeds allowed ${thresholds.assertions.maxRawTokenDelta}`,
    );
    expect(det.surfaces.length >= 4, 'determinism: expected surface repeat rows for ts and rust');
    for (const row of det.surfaces) {
      expect(
        row.toolsListIdentical,
        `determinism: ${row.engine}/${row.preset} tools/list differed across fresh sessions`,
      );
      expect(
        row.instructionsIdentical,
        `determinism: ${row.engine}/${row.preset} instructions differed across fresh sessions`,
      );
    }
    for (const engine of ['ts', 'rust'] as Engine[]) {
      const prefix = det.cachePrefix?.[engine];
      expect(prefix !== undefined, `cache-prefix: missing result for ${engine}`);
      if (!prefix) continue;
      expect(
        prefix.toolsListIdentical,
        `cache-prefix: ${engine} tools/list not stable across sessions`,
      );
      expect(
        prefix.instructionsIdentical,
        `cache-prefix: ${engine} instructions not stable across sessions`,
      );
      expect(
        prefix.toolOrderStable,
        `cache-prefix: ${engine} tool order not stable across sessions`,
      );
      const covered = Object.keys(prefix.presetToolOrder).length;
      expect(
        covered === PRESETS.length,
        `cache-prefix: ${engine} covered ${covered}/${PRESETS.length} presets`,
      );
      for (const [preset, entry] of Object.entries(prefix.presetToolOrder)) {
        expect(
          entry.subsequenceOfFull,
          `cache-prefix: ${engine} "${preset}" tool order is not a subsequence of "full"`,
        );
      }
    }
  }

  // ── TOON assertions ───────────────────────────────────────────────────────
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const toon = artifact.engines?.[engine]?.formats.toon;
    const rules = thresholds.assertions.toon[engine];
    expect(toon !== undefined, `toon: missing formats result for ${engine}`);
    if (!toon || !rules) continue;
    expect(toon.rows.length > 0, `toon: ${engine} has no measured tools`);
    expect(
      toon.reducedCount >= rules.minReducedTools,
      `toon: ${engine} reduced ${toon.reducedCount} tools, expected >= ${rules.minReducedTools}`,
    );
    expect(
      toon.worseCount <= rules.maxWorseTools,
      `toon: ${engine} made ${toon.worseCount} tools larger, allowed <= ${rules.maxWorseTools}`,
    );
    expect(
      toon.errorCount <= rules.maxErrorTools,
      `toon: ${engine} errored on ${toon.errorCount} tools, allowed <= ${rules.maxErrorTools}`,
    );
    expect(
      toon.noEffectCount <= rules.maxNoEffectTools,
      `toon: ${engine} left ${toon.noEffectCount} tools unchanged, allowed <= ${rules.maxNoEffectTools}`,
    );
    expect(
      toon.schemaNoToonCount <= rules.maxSchemaNoToon,
      `toon: ${engine} has ${toon.schemaNoToonCount} case(s) whose schema does not advertise toon (allowed ${rules.maxSchemaNoToon})`,
    );
    expect(
      toon.missingToolCount <= rules.maxMissingTools,
      `toon: ${engine} has ${toon.missingToolCount} missing tool case(s) (allowed ${rules.maxMissingTools})`,
    );
    expect(
      toon.netReducedCount >= rules.minNetReducedTools,
      `toon: ${engine} only ${toon.netReducedCount} tools reduced on the comparable baseline, expected >= ${rules.minNetReducedTools}`,
    );
    expect(
      toon.inflationAdjustedCount <= rules.maxInflationAdjusted,
      `toon: ${engine} has ${toon.inflationAdjustedCount} tool(s) whose raw saving disappears once dropped keys are restored (allowed <= ${rules.maxInflationAdjusted})`,
    );
    const allowedDropped = new Set(thresholds.assertions.allowedDroppedKeys);
    for (const row of toon.rows) {
      if (row.classification === 'missing_tool' || row.classification === 'schema_no_toon')
        continue;
      for (const key of row.droppedKeys) {
        expect(
          allowedDropped.has(key),
          `toon: ${engine} "${row.label}" dropped unexpected key "${key}" (allowed: ${thresholds.assertions.allowedDroppedKeys.join(', ')})`,
        );
      }
      if (row.decodeOk !== undefined) {
        expect(
          row.decodeOk,
          `toon: ${engine} "${row.label}" TOON output failed to decode${row.error ? ` (${row.error})` : ''}`,
        );
        expect(
          row.valuesPreserved === true,
          `toon: ${engine} "${row.label}" decoded TOON values differ from the JSON payload`,
        );
      }
    }
    if (toon.reducedCount > 0) {
      expect(
        toon.toonTotalTokens < toon.jsonTotalTokens,
        `toon: ${engine} total ${toon.toonTotalTokens} not below JSON ${toon.jsonTotalTokens}`,
      );
    }
  }

  // ── Compact wire format assertions (TS only) ─────────────────────────────
  const compactRules = thresholds.assertions.compact;
  const tsCompact = artifact.engines?.ts?.formats.compact;
  expect(tsCompact !== undefined, 'compact: missing TS formats result');
  if (tsCompact) {
    if (compactRules.requireSupported) {
      expect(tsCompact.supported, 'compact: TS default_format/compact arm did not run');
    }
    if (tsCompact.supported) {
      expect(tsCompact.rows.length > 0, 'compact: TS arm measured no tools');
      const worse = tsCompact.rows.filter((row) => row.compactTokens > row.jsonTokens).length;
      expect(
        worse <= compactRules.maxWorseTools,
        `compact: ${worse} tools grew under compact, allowed <= ${compactRules.maxWorseTools}`,
      );
      expect(
        tsCompact.compactTotalTokens <= tsCompact.jsonTotalTokens,
        `compact: total ${tsCompact.compactTotalTokens} not below JSON ${tsCompact.jsonTotalTokens}`,
      );
      for (const row of tsCompact.rows) {
        if (row.compactTokens < row.jsonTokens) {
          expect(
            row.compactWrapped,
            `compact: "${row.label}" measured fewer tokens but response lacks the compact-v1 envelope`,
          );
        }
        if (row.compactTokens > row.jsonTokens) {
          expect(
            !row.autoWrapped,
            `compact: auto selected the compact envelope for "${row.label}" even though compact grew it (${row.jsonTokens} → ${row.compactTokens})`,
          );
        }
        if (row.autoWrapped) {
          expect(
            row.autoTokens <= row.compactTokens,
            `compact: auto wrapped "${row.label}" but ${row.autoTokens} tokens > compact arm ${row.compactTokens}`,
          );
        }
      }
      if (compactRules.requireAutoNotWorse) {
        expect(
          tsCompact.autoTotalTokens <= tsCompact.jsonTotalTokens,
          `compact: auto total ${tsCompact.autoTotalTokens} not below JSON ${tsCompact.jsonTotalTokens}`,
        );
      }
    }
  }

  // ── Budget + truncation assertions ────────────────────────────────────────
  const budgetRules = thresholds.assertions.budget;
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const budget = artifact.engines?.[engine]?.budgets;
    expect(budget !== undefined, `budget: missing budget result for ${engine}`);
    if (!budget) continue;
    expect(
      budget.envBudget.budget === budgetRules.envBudget,
      `budget: ${engine} env budget measured at ${budget.envBudget.budget}, expected ${budgetRules.envBudget}`,
    );
    if (engine === 'ts') {
      expect(budget.envBudget.supported, 'budget: TS response-budget env did not take effect');
      expect(
        budget.envBudget.trimmableRows > 0 &&
          budget.envBudget.trimmableUnderBudget === budget.envBudget.trimmableRows,
        `budget: TS ${budget.envBudget.trimmableUnderBudget}/${budget.envBudget.trimmableRows} trimmable responses <= budget`,
      );
      for (const row of budget.envBudget.rows) {
        expect(
          row.status === 'ok',
          `budget: TS ${row.label} status ${row.status}${row.error ? ` (${row.error})` : ''}`,
        );
        if (row.status !== 'ok') continue;
        if (row.trimmable) {
          expect(
            row.underBudget,
            `budget: TS trimmable ${row.label} over budget (${row.tokens} > ${budgetRules.envBudget}, +${row.overByPct}%)`,
          );
        }
        const excusableOver =
          !row.underBudget &&
          row.budgetWarningCount > 0 &&
          row.overByPct <= budgetRules.maxOverPctWithWarning;
        expect(
          row.underBudget || excusableOver,
          `budget: TS ${row.label} over budget (${row.tokens} tok, +${row.overByPct}%) without an acceptable budget warning`,
        );
      }
    } else if (budgetRules.requireRustEnvBudgetUnsupported) {
      expect(
        budget.envBudget.supported === false,
        'budget: Rust env budget unexpectedly reported as supported — update thresholds + docs',
      );
      expect(
        budget.envBudget.trimmableUnderBudget < budget.envBudget.trimmableRows,
        `budget: Rust trimmable responses all fit (${budget.envBudget.trimmableUnderBudget}/${budget.envBudget.trimmableRows}) — env budget may now be enforced; update thresholds + docs`,
      );
    }
    if (budgetRules.requireTruncationCases) {
      expect(budget.truncationAllPassed, `truncation: ${engine} has failing truncation cases`);
      const byCase = new Map(budget.truncation.map((row) => [row.case, row]));
      for (const truncationCase of TRUNCATION_CASES) {
        const row = byCase.get(truncationCase.id);
        expect(row !== undefined, `truncation: ${engine} missing case "${truncationCase.id}"`);
        if (row) {
          expect(
            row.passed,
            `truncation: ${engine} "${truncationCase.id}" failed (${row.details}; expected ${truncationCase.assertion})`,
          );
        }
      }
    }
  }

  // ── Baseline hygiene ──────────────────────────────────────────────────────
  const baselineJson = JSON.stringify(baseline);
  expect(
    !/\/private\/var\/folders\/|\/var\/folders\/|trace-token-economy-/.test(baselineJson),
    'baseline contains absolute temp paths — determinism normalization leaked into the artifact',
  );

  return { ok: failures.length === 0, failures, checks };
}
