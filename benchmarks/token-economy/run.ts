#!/usr/bin/env tsx
/**
 * Token-economy benchmark and regression harness.
 *
 * Measures, through the real stdio MCP servers on an isolated copy of the
 * committed fixture:
 *   - fixed surface (tools/list + initialize instructions) per preset, host
 *     profile, compact_schemas arm, for TS and Rust;
 *   - per-tool response tokens/chars/bytes for navigation, search, context,
 *     quality, memory and analysis queries;
 *   - compact / TOON wire-format savings vs JSON;
 *   - determinism and cache-prefix stability across fresh sessions;
 *   - response-budget and truncation-marker compliance.
 *
 * Commands:
 *   run     [--out baseline.json] [--markdown tables.md] [--engines ts,rust]
 *   check   [--artifact run.json] [--baseline baseline.json] [--thresholds thresholds.json]
 *   compare --before before.json --after after.json [--thresholds thresholds.json] [--json]
 *   table   --artifact baseline.json
 *
 * Run via `pnpm exec tsx benchmarks/token-economy/run.ts <command>`.
 */
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  compareArtifacts,
  DEFAULT_REGRESSION,
  evaluateChecks,
  flattenMetrics,
  formatCompareMarkdown,
} from './lib/compare.js';
import { countFixtureFiles, createArm, REPO_ROOT } from './lib/fixture.js';
import { GENERIC_CLIENT_NAME, McpSession } from './lib/mcp.js';
import { normalizeResponse } from './lib/normalize.js';
import {
  BASKET_CASES,
  COMPACT_CASES,
  ENV_BUDGET_CASES,
  ENV_BUDGET_TOKENS,
  extractSymbolId,
  MINIMAL_PROFILES,
  PRESETS,
  PROFILES,
  resolveArgs,
  TOON_CASES,
  TRUNCATION_CASES,
  toolAdvertisesToon,
} from './lib/queries.js';
import { countTokens, measureText, percentDelta, TOKENIZER_ID } from './lib/tokenize.js';
import { analyzeToonRoundtrip } from './lib/toon-compare.js';
import type {
  BasketRow,
  BasketTotals,
  BudgetResult,
  CachePrefixResult,
  CompactResult,
  DeterminismResult,
  DeterminismRow,
  Engine,
  EngineResults,
  EnvBudgetResult,
  EnvBudgetRow,
  FormatClassification,
  FormatRow,
  RunArtifact,
  SurfaceDeterminismRow,
  SurfaceRow,
  Thresholds,
  ToonResult,
  TruncationCaseResult,
} from './lib/types.js';

const BASELINE_PATH = join(REPO_ROOT, 'benchmarks/token-economy/baseline.json');
const THRESHOLDS_PATH = join(REPO_ROOT, 'benchmarks/token-economy/thresholds.json');
const GENERIC_PROFILE = PROFILES[0];
const COMPACT_SURFACE_PRESETS = ['minimal', 'full'];
const DETERMINISM_SURFACE_PRESETS = ['minimal', 'full'];
const COMPACT_WIRE_PREFIX = '{"__wire":"compact-v1"';

function log(message: string): void {
  process.stderr.write(`[token-economy] ${message}\n`);
}

function safeSnippet(text: string, root: string, max = 140): string {
  return text.split(root).join('<ROOT>').replace(/\s+/g, ' ').slice(0, max);
}

function makeJsonConfig(compactSchemas?: boolean, defaultFormat?: string): Record<string, unknown> {
  const tools: Record<string, unknown> = {};
  if (compactSchemas) tools.compact_schemas = true;
  if (defaultFormat) tools.default_format = defaultFormat;
  return Object.keys(tools).length ? { tools } : {};
}

interface SurfaceMeasurement {
  row: SurfaceRow;
  toolNames: string[];
  schemaText: string;
  instructions: string;
}

async function measureSurface(
  engine: Engine,
  preset: string,
  profile: (typeof PROFILES)[number],
  compactSchemas = false,
): Promise<SurfaceMeasurement> {
  const arm = createArm({
    engine,
    config: compactSchemas ? makeJsonConfig(true) : undefined,
  });
  const session = McpSession.start({
    engine,
    arm,
    preset,
    clientName: profile.clientName,
  });
  try {
    const init = await session.initialize(profile.clientName);
    const tools = await session.listTools();
    const schemaText = JSON.stringify(tools);
    const instructions = init.instructions ?? '';
    const schema = measureText(schemaText);
    const instruct = measureText(instructions);
    return {
      row: {
        engine,
        preset,
        profile: profile.id,
        compactSchemas,
        tools: tools.length,
        schemaChars: schema.chars,
        schemaTokens: schema.tokens,
        instructionsChars: instruct.chars,
        instructionsTokens: instruct.tokens,
        totalChars: schema.chars + instruct.chars,
        totalTokens: schema.tokens + instruct.tokens,
      },
      toolNames: tools.map((tool) => tool.name),
      schemaText,
      instructions,
    };
  } finally {
    await session.close();
    arm.cleanup();
  }
}

async function collectSurfaces(
  engine: Engine,
): Promise<{ rows: SurfaceRow[]; namesByPreset: Map<string, string[]> }> {
  const rows: SurfaceRow[] = [];
  const namesByPreset = new Map<string, string[]>();
  for (const preset of PRESETS) {
    const measured = await measureSurface(engine, preset, GENERIC_PROFILE);
    rows.push(measured.row);
    namesByPreset.set(preset, measured.toolNames);
  }
  for (const profile of MINIMAL_PROFILES) {
    if (profile.id === GENERIC_PROFILE.id) continue;
    const measured = await measureSurface(engine, 'minimal', profile);
    rows.push(measured.row);
  }
  if (engine === 'ts') {
    for (const preset of COMPACT_SURFACE_PRESETS) {
      const measured = await measureSurface(engine, preset, GENERIC_PROFILE, true);
      rows.push(measured.row);
    }
  }
  return { rows, namesByPreset };
}

function isSubsequence(sub: string[], full: string[]): boolean {
  let cursor = 0;
  for (const name of full) {
    if (cursor < sub.length && name === sub[cursor]) cursor += 1;
  }
  return cursor === sub.length;
}

async function measureDeterminismSurfaces(
  engine: Engine,
  namesByPreset: Map<string, string[]>,
): Promise<{ rows: SurfaceDeterminismRow[]; cachePrefix: CachePrefixResult }> {
  const rows: SurfaceDeterminismRow[] = [];
  let orderStable = true;
  for (const preset of DETERMINISM_SURFACE_PRESETS) {
    const a = await measureSurface(engine, preset, GENERIC_PROFILE);
    const b = await measureSurface(engine, preset, GENERIC_PROFILE);
    const orderEqual = a.toolNames.join('\u0000') === b.toolNames.join('\u0000');
    orderStable = orderStable && orderEqual;
    rows.push({
      engine,
      preset,
      profile: GENERIC_PROFILE.id,
      toolsListIdentical: a.schemaText === b.schemaText,
      instructionsIdentical: a.instructions === b.instructions,
      tools: a.toolNames.length,
    });
  }
  const fullNames = namesByPreset.get('full') ?? [];
  const presetToolOrder: Record<string, { tools: number; subsequenceOfFull: boolean }> = {};
  for (const preset of PRESETS) {
    const names = namesByPreset.get(preset) ?? [];
    presetToolOrder[preset] = {
      tools: names.length,
      subsequenceOfFull: isSubsequence(names, fullNames),
    };
  }
  const cachePrefix: CachePrefixResult = {
    engine,
    sessions: 2,
    toolsListIdentical: rows.every((row) => row.toolsListIdentical),
    instructionsIdentical: rows.every((row) => row.instructionsIdentical),
    toolOrderStable: orderStable && rows.every((row) => row.toolsListIdentical),
    presetToolOrder,
  };
  return { rows, cachePrefix };
}

interface BasketRun {
  rows: BasketRow[];
  totals: BasketTotals;
  texts: Map<string, string>;
  root: string;
}

async function runBasket(engine: Engine): Promise<BasketRun> {
  const arm = createArm({ engine });
  const root = arm.root;
  const session = McpSession.start({ engine, arm, preset: 'full' });
  const rows: BasketRow[] = [];
  const texts = new Map<string, string>();
  try {
    await session.initialize(GENERIC_CLIENT_NAME);
    if (engine === 'ts') {
      const warmup = await session.callTool('reindex', {});
      if (warmup.isError)
        throw new Error(`reindex warmup failed: ${safeSnippet(warmup.text, arm.root)}`);
    }
    const advertised = new Set((await session.listTools()).map((tool) => tool.name));
    let symbolId = '';
    for (const basketCase of BASKET_CASES) {
      const expected = basketCase.expect?.[engine] ?? 'ok';
      if (!advertised.has(basketCase.tool)) {
        rows.push({
          engine,
          category: basketCase.category,
          label: basketCase.id,
          tool: basketCase.tool,
          status: 'missing',
          chars: 0,
          bytes: 0,
          tokens: 0,
          note: 'tool not advertised by this engine',
        });
        texts.set(basketCase.id, '');
        continue;
      }
      const needsSymbol = Object.values(basketCase.args).includes('$SIGN');
      if (needsSymbol && !symbolId) {
        throw new Error(`${engine} basket could not resolve $SIGN before ${basketCase.id}`);
      }
      const args = resolveArgs(basketCase.args, symbolId);
      let text = '';
      let isError = false;
      let status: BasketRow['status'] = 'ok';
      let note: string | undefined;
      try {
        const result = await session.callTool(basketCase.tool, args);
        text = result.text;
        isError = result.isError;
      } catch (error) {
        isError = true;
        note = error instanceof Error ? error.message : String(error);
        text = note;
      }
      if (basketCase.tool === 'search' && !symbolId) {
        const resolved = extractSymbolId(text);
        if (resolved) symbolId = resolved;
      }
      if (isError) {
        status = expected === 'unsupported' ? 'unsupported' : 'error';
        note = note ?? safeSnippet(text, arm.root);
      }
      const measurement = measureText(text);
      rows.push({
        engine,
        category: basketCase.category,
        label: basketCase.id,
        tool: basketCase.tool,
        status,
        chars: measurement.chars,
        bytes: measurement.bytes,
        tokens: measurement.tokens,
        ...(note ? { note } : {}),
      });
      texts.set(basketCase.id, text);
    }
  } finally {
    await session.close();
    arm.cleanup();
  }
  const okRows = rows.filter((row) => row.status === 'ok');
  return {
    rows,
    totals: {
      tokens: okRows.reduce((sum, row) => sum + row.tokens, 0),
      chars: okRows.reduce((sum, row) => sum + row.chars, 0),
      okRows: okRows.length,
      totalRows: rows.length,
    },
    texts,
    root,
  };
}

async function runToon(engine: Engine): Promise<ToonResult> {
  const arm = createArm({ engine });
  const session = McpSession.start({ engine, arm, preset: 'full' });
  const rows: FormatRow[] = [];
  try {
    await session.initialize(GENERIC_CLIENT_NAME);
    if (engine === 'ts') {
      const warmup = await session.callTool('reindex', {});
      if (warmup.isError) throw new Error('reindex warmup failed');
    }
    const tools = await session.listTools();
    const advertised = new Map(tools.map((tool) => [tool.name, tool]));
    let symbolId = '';
    for (const formatCase of TOON_CASES) {
      const descriptor = advertised.get(formatCase.tool);
      if (!descriptor) {
        rows.push({
          tool: formatCase.tool,
          label: formatCase.id,
          baseTokens: 0,
          altTokens: 0,
          baseChars: 0,
          altChars: 0,
          deltaPct: 0,
          classification: 'missing_tool',
          comparableBaseTokens: 0,
          comparableDeltaPct: 0,
          netClassification: 'no_effect',
          droppedKeys: [],
        });
        continue;
      }
      if (!toolAdvertisesToon(descriptor)) {
        rows.push({
          tool: formatCase.tool,
          label: formatCase.id,
          baseTokens: 0,
          altTokens: 0,
          baseChars: 0,
          altChars: 0,
          deltaPct: 0,
          classification: 'schema_no_toon',
          comparableBaseTokens: 0,
          comparableDeltaPct: 0,
          netClassification: 'no_effect',
          droppedKeys: [],
          error: 'tool schema output_format enum does not include toon',
        });
        continue;
      }
      const needsSymbol = Object.values(formatCase.args).includes('$SIGN');
      if (needsSymbol && !symbolId) {
        const probe = await session.callTool('search', { query: 'signToken', limit: 1 });
        symbolId = extractSymbolId(probe.text) ?? '';
      }
      const args = resolveArgs(formatCase.args, symbolId);
      let baseText = '';
      let altText = '';
      let baseError = false;
      let altError = false;
      try {
        const base = await session.callTool(formatCase.tool, args);
        baseText = base.text;
        baseError = base.isError;
        if (formatCase.tool === 'search' && !symbolId) {
          symbolId = extractSymbolId(baseText) ?? '';
        }
        const alt = await session.callTool(formatCase.tool, { ...args, output_format: 'toon' });
        altText = alt.text;
        altError = alt.isError;
      } catch (error) {
        altError = true;
        altText = error instanceof Error ? error.message : String(error);
      }
      const baseMeasure = measureText(baseText);
      const altMeasure = measureText(altText);
      if (baseError || altError) {
        rows.push({
          tool: formatCase.tool,
          label: formatCase.id,
          baseTokens: baseMeasure.tokens,
          altTokens: altMeasure.tokens,
          baseChars: baseMeasure.chars,
          altChars: altMeasure.chars,
          deltaPct: percentDelta(baseMeasure.tokens, altMeasure.tokens),
          classification: 'error',
          comparableBaseTokens: baseMeasure.tokens,
          comparableDeltaPct: 0,
          netClassification: 'no_effect',
          droppedKeys: [],
          sameText: altText === baseText,
          error: safeSnippet(baseError ? baseText : altText, arm.root),
        });
        continue;
      }
      let classification: FormatClassification;
      if (altText === baseText) {
        classification = 'no_effect';
      } else if (altMeasure.tokens < baseMeasure.tokens) {
        classification = 'reduced';
      } else if (altMeasure.tokens > baseMeasure.tokens) {
        classification = 'worse';
      } else {
        classification = 'no_effect';
      }
      const comparison =
        altText === baseText
          ? undefined
          : analyzeToonRoundtrip(
              baseText,
              altText,
              baseMeasure.tokens,
              altMeasure.tokens,
              arm.root,
            );
      rows.push({
        tool: formatCase.tool,
        label: formatCase.id,
        baseTokens: baseMeasure.tokens,
        altTokens: altMeasure.tokens,
        baseChars: baseMeasure.chars,
        altChars: altMeasure.chars,
        deltaPct: percentDelta(baseMeasure.tokens, altMeasure.tokens),
        classification,
        comparableBaseTokens: comparison?.comparableBaseTokens ?? baseMeasure.tokens,
        comparableDeltaPct: comparison?.comparableDeltaPct ?? 0,
        netClassification: comparison?.netClassification ?? 'no_effect',
        droppedKeys: comparison?.droppedKeys ?? [],
        ...(comparison
          ? {
              addedNullColumns: comparison.addedNullColumns,
              decodeOk: comparison.decodeOk,
              exactMatch: comparison.exactMatch,
              valuesPreserved: comparison.valuesPreserved,
              inflationAdjusted: comparison.inflationAdjusted,
            }
          : {}),
        sameText: altText === baseText,
      });
    }
  } finally {
    await session.close();
    arm.cleanup();
  }
  const comparable = rows.filter(
    (row) =>
      row.classification === 'reduced' ||
      row.classification === 'worse' ||
      row.classification === 'no_effect',
  );
  const jsonTotalTokens = comparable.reduce((sum, row) => sum + row.baseTokens, 0);
  const toonTotalTokens = comparable.reduce((sum, row) => sum + row.altTokens, 0);
  const comparableJsonTotalTokens = comparable.reduce(
    (sum, row) => sum + row.comparableBaseTokens,
    0,
  );
  const analyzed = comparable.filter((row) => row.decodeOk !== undefined);
  return {
    rows,
    jsonTotalTokens,
    toonTotalTokens,
    deltaPct: percentDelta(jsonTotalTokens, toonTotalTokens),
    comparableJsonTotalTokens,
    netDeltaPct: percentDelta(comparableJsonTotalTokens, toonTotalTokens),
    reducedCount: rows.filter((row) => row.classification === 'reduced').length,
    worseCount: rows.filter((row) => row.classification === 'worse').length,
    errorCount: rows.filter((row) => row.classification === 'error').length,
    noEffectCount: rows.filter((row) => row.classification === 'no_effect').length,
    netReducedCount: comparable.filter((row) => row.netClassification === 'reduced').length,
    netWorseCount: comparable.filter((row) => row.netClassification === 'worse').length,
    inflationAdjustedCount: comparable.filter((row) => row.inflationAdjusted === true).length,
    valuesPreservedCount: analyzed.filter((row) => row.valuesPreserved === true).length,
    decodeFailureCount: analyzed.filter((row) => row.decodeOk === false).length,
    analyzedCount: analyzed.length,
    schemaNoToonCount: rows.filter((row) => row.classification === 'schema_no_toon').length,
    missingToolCount: rows.filter((row) => row.classification === 'missing_tool').length,
  };
}

async function runCompact(engine: Engine): Promise<CompactResult> {
  if (engine !== 'ts') {
    return {
      supported: false,
      rows: [],
      jsonTotalTokens: 0,
      compactTotalTokens: 0,
      autoTotalTokens: 0,
      compactDeltaPct: 0,
      autoDeltaPct: 0,
      note: 'Rust server has no tools.default_format / compact wire format; only per-tool output_format=toon is measured.',
    };
  }
  const formats = ['json', 'compact', 'auto'] as const;
  type Sample = { tokens: number; chars: number; isError: boolean; wrapped: boolean };
  const perFormat: Record<string, Map<string, Sample>> = {};
  for (const format of formats) {
    const arm = createArm({
      engine,
      config: makeJsonConfig(false, format),
    });
    const session = McpSession.start({ engine, arm, preset: 'full' });
    const samples = new Map<string, Sample>();
    try {
      await session.initialize(GENERIC_CLIENT_NAME);
      const warmup = await session.callTool('reindex', {});
      if (warmup.isError) throw new Error(`reindex warmup failed (${format} arm)`);
      await session.listTools();
      let symbolId = '';
      for (const formatCase of COMPACT_CASES) {
        const needsSymbol = Object.values(formatCase.args).includes('$SIGN');
        if (needsSymbol && !symbolId) {
          const probe = await session.callTool('search', { query: 'signToken', limit: 1 });
          symbolId = extractSymbolId(probe.text) ?? '';
        }
        const args = resolveArgs(formatCase.args, symbolId);
        const result = await session.callTool(formatCase.tool, args);
        if (formatCase.tool === 'search' && !symbolId) {
          symbolId = extractSymbolId(result.text) ?? '';
        }
        const measurement = measureText(result.text);
        samples.set(formatCase.id, {
          tokens: measurement.tokens,
          chars: measurement.chars,
          isError: result.isError,
          wrapped: result.text.startsWith(COMPACT_WIRE_PREFIX),
        });
      }
    } finally {
      await session.close();
      arm.cleanup();
    }
    if (format === 'json' && [...samples.values()].some((sample) => sample.wrapped)) {
      throw new Error('default_format json arm unexpectedly used the compact-v1 envelope');
    }
    perFormat[format] = samples;
  }
  const rows = COMPACT_CASES.map((formatCase) => {
    const json = perFormat.json.get(formatCase.id) ?? {
      tokens: 0,
      chars: 0,
      isError: true,
      wrapped: false,
    };
    const compact = perFormat.compact.get(formatCase.id) ?? {
      tokens: 0,
      chars: 0,
      isError: true,
      wrapped: false,
    };
    const auto = perFormat.auto.get(formatCase.id) ?? {
      tokens: 0,
      chars: 0,
      isError: true,
      wrapped: false,
    };
    for (const [name, sample] of [
      ['json', json],
      ['compact', compact],
      ['auto', auto],
    ] as const) {
      if (sample.isError) {
        throw new Error(`compact arm "${name}" errored on ${formatCase.id}`);
      }
    }
    return {
      tool: formatCase.tool,
      label: formatCase.id,
      jsonTokens: json.tokens,
      compactTokens: compact.tokens,
      autoTokens: auto.tokens,
      compactDeltaPct: percentDelta(json.tokens, compact.tokens),
      autoDeltaPct: percentDelta(json.tokens, auto.tokens),
      compactWrapped: compact.wrapped,
      autoWrapped: auto.wrapped,
    };
  });
  const jsonTotalTokens = rows.reduce((sum, row) => sum + row.jsonTokens, 0);
  const compactTotalTokens = rows.reduce((sum, row) => sum + row.compactTokens, 0);
  const autoTotalTokens = rows.reduce((sum, row) => sum + row.autoTokens, 0);
  return {
    supported: true,
    rows,
    jsonTotalTokens,
    compactTotalTokens,
    autoTotalTokens,
    compactDeltaPct: percentDelta(jsonTotalTokens, compactTotalTokens),
    autoDeltaPct: percentDelta(jsonTotalTokens, autoTotalTokens),
  };
}

async function resolveSymbol(session: McpSession): Promise<string> {
  const probe = await session.callTool('search', { query: 'signToken', limit: 1 });
  if (probe.isError) throw new Error(`search probe failed: ${probe.text.slice(0, 200)}`);
  const symbolId = extractSymbolId(probe.text);
  if (!symbolId)
    throw new Error(`could not resolve signToken symbol_id from: ${probe.text.slice(0, 200)}`);
  return symbolId;
}

async function runEnvBudget(engine: Engine): Promise<EnvBudgetResult> {
  const arm = createArm({
    engine,
    env: { TRACE_MCP_RESPONSE_TOKEN_BUDGET: String(ENV_BUDGET_TOKENS) },
  });
  const session = McpSession.start({ engine, arm, preset: 'full' });
  const rows: EnvBudgetRow[] = [];
  try {
    await session.initialize(GENERIC_CLIENT_NAME);
    if (engine === 'ts') {
      const warmup = await session.callTool('reindex', {});
      if (warmup.isError) throw new Error('reindex warmup failed (budget arm)');
    }
    const advertised = new Set((await session.listTools()).map((tool) => tool.name));
    const symbolId = await resolveSymbol(session);
    for (const budgetCase of ENV_BUDGET_CASES) {
      if (!advertised.has(budgetCase.tool)) {
        rows.push({
          tool: budgetCase.tool,
          label: budgetCase.id,
          trimmable: budgetCase.trimmable,
          tokens: 0,
          chars: 0,
          underBudget: false,
          overByPct: 0,
          hasTruncated: false,
          hasContinuation: false,
          warningCount: 0,
          budgetWarningCount: 0,
          status: 'missing',
        });
        continue;
      }
      const result = await session.callTool(
        budgetCase.tool,
        resolveArgs(budgetCase.args, symbolId),
      );
      const measurement = measureText(result.text);
      let json: Record<string, unknown> | null = null;
      try {
        json = JSON.parse(result.text) as Record<string, unknown>;
      } catch {
        json = null;
      }
      if (result.isError) {
        rows.push({
          tool: budgetCase.tool,
          label: budgetCase.id,
          trimmable: budgetCase.trimmable,
          tokens: measurement.tokens,
          chars: measurement.chars,
          underBudget: false,
          overByPct: 0,
          hasTruncated: false,
          hasContinuation: false,
          warningCount: 0,
          budgetWarningCount: 0,
          status: 'error',
          error: safeSnippet(result.text, arm.root),
        });
        continue;
      }
      const underBudget = measurement.tokens <= ENV_BUDGET_TOKENS;
      const overByPct =
        measurement.tokens > ENV_BUDGET_TOKENS
          ? Number(
              (((measurement.tokens - ENV_BUDGET_TOKENS) / ENV_BUDGET_TOKENS) * 100).toFixed(2),
            )
          : 0;
      const truncated = json?.truncated;
      const hasTruncated = truncated !== undefined && truncated !== null && truncated !== false;
      const hasContinuation = json?.continuation !== undefined && json?.continuation !== null;
      const warnings = json?._warnings;
      const warningList = Array.isArray(warnings)
        ? warnings.map((warning) => String(warning))
        : warnings
          ? [String(warnings)]
          : [];
      const warningCount = warningList.length;
      const budgetWarningCount = warningList.filter((warning) => /budget/i.test(warning)).length;
      rows.push({
        tool: budgetCase.tool,
        label: budgetCase.id,
        trimmable: budgetCase.trimmable,
        tokens: measurement.tokens,
        chars: measurement.chars,
        underBudget,
        overByPct,
        hasTruncated,
        hasContinuation,
        warningCount,
        budgetWarningCount,
        status: 'ok',
      });
    }
  } finally {
    await session.close();
    arm.cleanup();
  }
  const okRows = rows.filter((row) => row.status === 'ok');
  const trimmableOk = okRows.filter((row) => row.trimmable);
  const trimmableUnderBudget = trimmableOk.filter((row) => row.underBudget).length;
  // The env knob is only treated as enforced when every trimmable response that
  // would otherwise exceed the budget is trimmed under it. Non-trimmable
  // responses (detect_antipatterns) can only warn, and ordinary content warnings
  // on other tools must not be mistaken for budget enforcement.
  const supported = trimmableOk.length > 0 && trimmableUnderBudget === trimmableOk.length;
  const overBudgetWithWarning = okRows
    .filter((row) => !row.underBudget && row.budgetWarningCount > 0)
    .map((row) => row.label);
  const compliantRows = okRows.filter(
    (row) => row.underBudget || (row.budgetWarningCount > 0 && row.overByPct <= 10),
  ).length;
  return {
    supported,
    budget: ENV_BUDGET_TOKENS,
    note: supported
      ? `TRACE_MCP_RESPONSE_TOKEN_BUDGET=${ENV_BUDGET_TOKENS} enforced: ${trimmableUnderBudget}/${trimmableOk.length} trimmable responses <= budget`
      : `TRACE_MCP_RESPONSE_TOKEN_BUDGET=${ENV_BUDGET_TOKENS} ignored: ${trimmableUnderBudget}/${trimmableOk.length} trimmable responses <= budget`,
    rows,
    allUnderBudget: okRows.length > 0 && okRows.every((row) => row.underBudget),
    trimmableRows: trimmableOk.length,
    trimmableUnderBudget,
    overBudgetWithWarning,
    compliantRows,
    totalRows: rows.length,
  };
}

function describeTruncation(
  id: string,
  json: Record<string, unknown> | null,
  tokens: number,
): string {
  switch (id) {
    case 'find_usages_limit':
      return `truncated=${JSON.stringify(json?.truncated)}`;
    case 'change_impact_cap': {
      const dependents = json?.dependents;
      return `truncated=${String(json?.truncated)} dependents=${Array.isArray(dependents) ? dependents.length : 'n/a'}`;
    }
    case 'traverse_budget':
    case 'traverse_nodes':
      return [
        `truncated_by_budget=${String(json?.truncated_by_budget)}`,
        `truncated_by_nodes=${String(json?.truncated_by_nodes)}`,
        `truncated_by_depth=${String(json?.truncated_by_depth)}`,
      ].join(' ');
    default:
      return `tokens=${tokens} truncated=${JSON.stringify(json?.truncated)}`;
  }
}

async function runTruncation(engine: Engine): Promise<TruncationCaseResult[]> {
  const arm = createArm({ engine });
  const session = McpSession.start({ engine, arm, preset: 'full' });
  const rows: TruncationCaseResult[] = [];
  try {
    await session.initialize(GENERIC_CLIENT_NAME);
    if (engine === 'ts') {
      const warmup = await session.callTool('reindex', {});
      if (warmup.isError) throw new Error('reindex warmup failed (truncation arm)');
    }
    const advertised = new Set((await session.listTools()).map((tool) => tool.name));
    const symbolId = await resolveSymbol(session);
    for (const truncationCase of TRUNCATION_CASES) {
      if (!advertised.has(truncationCase.tool)) {
        rows.push({
          case: truncationCase.id,
          tool: truncationCase.tool,
          tokens: 0,
          chars: 0,
          status: 'missing',
          passed: false,
          details: 'tool not advertised',
        });
        continue;
      }
      const result = await session.callTool(
        truncationCase.tool,
        resolveArgs(truncationCase.args, symbolId),
      );
      const measurement = measureText(result.text);
      if (result.isError) {
        rows.push({
          case: truncationCase.id,
          tool: truncationCase.tool,
          tokens: measurement.tokens,
          chars: measurement.chars,
          status: 'error',
          passed: false,
          details: safeSnippet(result.text, arm.root, 160),
        });
        continue;
      }
      let json: Record<string, unknown> | null = null;
      try {
        json = JSON.parse(result.text) as Record<string, unknown>;
      } catch {
        json = null;
      }
      let passed = false;
      try {
        passed = truncationCase.check(json);
      } catch {
        passed = false;
      }
      rows.push({
        case: truncationCase.id,
        tool: truncationCase.tool,
        tokens: measurement.tokens,
        chars: measurement.chars,
        status: 'ok',
        passed,
        details: describeTruncation(truncationCase.id, json, measurement.tokens),
      });
    }
  } finally {
    await session.close();
    arm.cleanup();
  }
  return rows;
}

export interface RunOptions {
  engines?: Engine[];
  onProgress?: (message: string) => void;
}

export async function runBenchmark(options: RunOptions = {}): Promise<RunArtifact> {
  const enginesToRun = options.engines ?? ['ts', 'rust'];
  const progress = options.onProgress ?? log;
  const engineResults = {} as Record<Engine, EngineResults>;
  const determinism: DeterminismResult = {
    surfaces: [],
    basket: [],
    totalRows: 0,
    exactEqualRows: 0,
    allNormalizedTokenCountsIdentical: true,
    allNormalizedEqual: true,
    exactDiffTools: [],
    rawVolatileTools: [],
    maxRawTokenDelta: 0,
    cachePrefix: {},
  };
  const exactDiffTools = new Set<string>();
  const rawVolatileTools = new Set<string>();
  let maxRawTokenDelta = 0;

  for (const engine of enginesToRun) {
    progress(`${engine}: measuring fixed surfaces (presets + profiles)`);
    const { rows: surfaces, namesByPreset } = await collectSurfaces(engine);

    progress(`${engine}: running response basket twice (fresh sessions)`);
    const basketA = await runBasket(engine);
    const basketB = await runBasket(engine);
    const basketRowsByLabel = new Map(basketA.rows.map((row) => [row.label, row]));
    const basketBRowsByLabel = new Map(basketB.rows.map((row) => [row.label, row]));
    for (const basketCase of BASKET_CASES) {
      const rowA = basketRowsByLabel.get(basketCase.id);
      const rowB = basketBRowsByLabel.get(basketCase.id);
      if (!rowA || !rowB) continue;
      const textA = basketA.texts.get(basketCase.id) ?? '';
      const textB = basketB.texts.get(basketCase.id) ?? '';
      const normalizedA = normalizeResponse(textA, basketA.root);
      const normalizedB = normalizeResponse(textB, basketB.root);
      const normalizedEqual = normalizedA === normalizedB;
      const normalizedTokensA = countTokens(normalizedA);
      const normalizedTokensB = countTokens(normalizedB);
      if (normalizedTokensA !== normalizedTokensB) {
        determinism.allNormalizedTokenCountsIdentical = false;
      }
      if (!normalizedEqual) determinism.allNormalizedEqual = false;
      const exactEqual = textA === textB;
      const tokenDelta = rowB.tokens - rowA.tokens;
      const rawTokensVolatile = tokenDelta !== 0;
      if (rawTokensVolatile) {
        rawVolatileTools.add(basketCase.tool);
        maxRawTokenDelta = Math.max(maxRawTokenDelta, Math.abs(tokenDelta));
      }
      if (!exactEqual) exactDiffTools.add(basketCase.tool);
      determinism.totalRows += 1;
      if (exactEqual) determinism.exactEqualRows += 1;
      const row: DeterminismRow = {
        engine,
        label: basketCase.id,
        tool: basketCase.tool,
        tokensA: rowA.tokens,
        tokensB: rowB.tokens,
        normalizedTokensA,
        normalizedTokensB,
        charsA: rowA.chars,
        charsB: rowB.chars,
        exactEqual,
        normalizedEqual,
        tokenDelta,
        rawTokensVolatile,
      };
      determinism.basket.push(row);
    }

    progress(`${engine}: determinism + cache-prefix sessions`);
    const surfaceDet = await measureDeterminismSurfaces(engine, namesByPreset);
    determinism.surfaces.push(...surfaceDet.rows);
    determinism.cachePrefix[engine] = surfaceDet.cachePrefix;

    progress(`${engine}: TOON vs JSON`);
    const toon = await runToon(engine);
    progress(`${engine}: compact / auto wire format`);
    const compact = await runCompact(engine);
    progress(`${engine}: response-budget env=${ENV_BUDGET_TOKENS}`);
    const envBudget = await runEnvBudget(engine);
    progress(`${engine}: truncation markers`);
    const truncation = await runTruncation(engine);
    const budgets: BudgetResult = {
      envBudget,
      truncation,
      truncationAllPassed: truncation.every((row) => row.passed),
    };
    engineResults[engine] = {
      surfaces,
      basket: basketA.rows,
      basketTotals: basketA.totals,
      formats: { toon, compact },
      budgets,
    };
  }

  determinism.exactDiffTools = [...exactDiffTools].sort();
  determinism.rawVolatileTools = [...rawVolatileTools].sort();
  determinism.maxRawTokenDelta = maxRawTokenDelta;

  let commit: string | undefined;
  try {
    commit = execFileSync('git', ['rev-parse', '--short', 'HEAD'], {
      cwd: REPO_ROOT,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
  } catch {
    commit = undefined;
  }

  return {
    schema: 'token-economy-bench/v1',
    generatedAt: new Date().toISOString(),
    ...(commit ? { commit } : {}),
    build: {
      node: process.version,
      tokenizer: TOKENIZER_ID,
      fixtureFiles: countFixtureFiles(),
    },
    engines: engineResults,
    determinism,
  };
}

export function renderMarkdown(artifact: RunArtifact): string {
  const lines: string[] = [];
  lines.push(`# Token-economy measurements (${artifact.schema})`);
  lines.push('');
  lines.push(
    `Commit: \`${artifact.commit ?? 'unknown'}\` · node ${artifact.build.node} · tokenizer \`${artifact.build.tokenizer}\` · fixture files: ${artifact.build.fixtureFiles}`,
  );
  lines.push('');

  lines.push('## Fixed surface (tools/list + initialize instructions)');
  lines.push('');
  lines.push(
    '| engine | preset | profile | compact_schemas | tools | schema tokens | instructions tokens | total tokens | total chars |',
  );
  lines.push('| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: |');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    for (const row of artifact.engines[engine]?.surfaces ?? []) {
      lines.push(
        `| ${row.engine} | ${row.preset} | ${row.profile} | ${row.compactSchemas ? 'yes' : 'no'} | ${row.tools} | ${row.schemaTokens} | ${row.instructionsTokens} | ${row.totalTokens} | ${row.totalChars} |`,
      );
    }
  }
  lines.push('');

  lines.push('## Response basket (full preset, o200k tokens)');
  lines.push('');
  lines.push('| engine | category | case | tool | status | tokens | chars | bytes |');
  lines.push('| --- | --- | --- | --- | --- | ---: | ---: | ---: |');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    for (const row of artifact.engines[engine]?.basket ?? []) {
      lines.push(
        `| ${row.engine} | ${row.category} | ${row.label} | ${row.tool} | ${row.status} | ${row.tokens} | ${row.chars} | ${row.bytes} |`,
      );
    }
    const totals = artifact.engines[engine]?.basketTotals;
    if (totals) {
      lines.push(
        `| ${engine} | total | ok=${totals.okRows}/${totals.totalRows} | | | ${totals.tokens} | ${totals.chars} | |`,
      );
    }
  }
  lines.push('');

  lines.push('## TOON vs JSON');
  lines.push('');
  lines.push(
    '| engine | tool | json tokens | toon tokens | raw delta % | raw class | comparable json | comparable delta % | comparable class | dropped keys | decode | values preserved | extra nulls |',
  );
  lines.push(
    '| --- | --- | ---: | ---: | ---: | --- | ---: | ---: | --- | --- | --- | --- | --- |',
  );
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const toon = artifact.engines[engine]?.formats.toon;
    if (!toon) continue;
    for (const row of toon.rows) {
      lines.push(
        `| ${engine} | ${row.tool} | ${row.baseTokens} | ${row.altTokens} | ${row.deltaPct} | ${row.classification} | ${row.comparableBaseTokens} | ${row.comparableDeltaPct} | ${row.netClassification} | ${row.droppedKeys.join(',') || '-'} | ${row.decodeOk === undefined ? '-' : row.decodeOk} | ${row.valuesPreserved === undefined ? '-' : row.valuesPreserved} | ${row.addedNullColumns === undefined ? '-' : row.addedNullColumns} |`,
      );
    }
  }
  lines.push('');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const toon = artifact.engines[engine]?.formats.toon;
    if (!toon) continue;
    lines.push(
      `- ${engine}: raw ${toon.jsonTotalTokens} → ${toon.toonTotalTokens} (${toon.deltaPct}%); comparable ${toon.comparableJsonTotalTokens} → ${toon.toonTotalTokens} (${toon.netDeltaPct}%); reduced=${toon.reducedCount}, netReduced=${toon.netReducedCount}, worse=${toon.worseCount}, netWorse=${toon.netWorseCount}, inflationAdjusted=${toon.inflationAdjustedCount}, noEffect=${toon.noEffectCount}, error=${toon.errorCount}, missing=${toon.missingToolCount}; decode ok=${toon.analyzedCount - toon.decodeFailureCount}/${toon.analyzedCount}, values preserved=${toon.valuesPreservedCount}/${toon.analyzedCount}`,
    );
  }
  lines.push('');

  lines.push('## Compact wire format vs JSON (TS only)');
  lines.push('');
  lines.push(
    '| engine | tool | json tokens | compact tokens | compact delta % | compact wire | auto tokens | auto delta % | auto wire |',
  );
  lines.push('| --- | --- | ---: | ---: | ---: | --- | ---: | ---: | --- |');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const compact = artifact.engines[engine]?.formats.compact;
    if (!compact?.supported) continue;
    for (const row of compact.rows) {
      lines.push(
        `| ${engine} | ${row.tool} | ${row.jsonTokens} | ${row.compactTokens} | ${row.compactDeltaPct} | ${row.compactWrapped ? 'wrapped' : 'json'} | ${row.autoTokens} | ${row.autoDeltaPct} | ${row.autoWrapped ? 'wrapped' : 'json'} |`,
      );
    }
    lines.push(
      `- ${engine}: json ${compact.jsonTotalTokens} → compact ${compact.compactTotalTokens} (${compact.compactDeltaPct}%); auto ${compact.autoTotalTokens} (${compact.autoDeltaPct}%)`,
    );
  }
  lines.push('');

  lines.push('## Determinism and cache prefix');
  lines.push('');
  lines.push(
    `- basket rows compared across fresh sessions: ${artifact.determinism.totalRows}; exact text equal: ${artifact.determinism.exactEqualRows}; normalized token counts identical: ${artifact.determinism.allNormalizedTokenCountsIdentical}; normalized equal: ${artifact.determinism.allNormalizedEqual}`,
  );
  lines.push(
    `- raw-text volatile tools (normalization expected): ${artifact.determinism.exactDiffTools.join(', ') || 'none'}`,
  );
  lines.push(
    `- raw token drift: volatile tools ${artifact.determinism.rawVolatileTools.join(', ') || 'none'}; max raw token delta ${artifact.determinism.maxRawTokenDelta}`,
  );
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const cache = artifact.determinism.cachePrefix[engine];
    if (!cache) continue;
    const nonSubsequence = Object.entries(cache.presetToolOrder)
      .filter(([, entry]) => !entry.subsequenceOfFull)
      .map(([preset]) => preset);
    lines.push(
      `- ${engine}: tools/list identical=${cache.toolsListIdentical}; instructions identical=${cache.instructionsIdentical}; tool order stable=${cache.toolOrderStable}; presets out of full order: ${nonSubsequence.join(', ') || 'none'}`,
    );
  }
  lines.push('');

  lines.push(`## Response budgets (env=${ENV_BUDGET_TOKENS}) and truncation markers`);
  lines.push('');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const budget = artifact.engines[engine]?.budgets;
    if (!budget) continue;
    lines.push(
      `- ${engine}: env budget enforced=${budget.envBudget.supported}; trimmable under budget=${budget.envBudget.trimmableUnderBudget}/${budget.envBudget.trimmableRows}; over-budget-with-warning: ${budget.envBudget.overBudgetWithWarning.join(', ') || 'none'}`,
    );
  }
  lines.push('');
  lines.push(
    '| engine | tool | status | tokens | under budget | over % | truncated | continuation | warnings | budget warnings |',
  );
  lines.push('| --- | --- | --- | ---: | --- | ---: | --- | --- | ---: | ---: |');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const budget = artifact.engines[engine]?.budgets;
    if (!budget) continue;
    for (const row of budget.envBudget.rows) {
      lines.push(
        `| ${engine} | ${row.tool} | ${row.status} | ${row.tokens} | ${row.underBudget} | ${row.overByPct} | ${row.hasTruncated} | ${row.hasContinuation} | ${row.warningCount} | ${row.budgetWarningCount} |`,
      );
    }
  }
  lines.push('');
  lines.push('| engine | case | tool | tokens | passed | details |');
  lines.push('| --- | --- | --- | ---: | --- | --- |');
  for (const engine of ['ts', 'rust'] as Engine[]) {
    const budget = artifact.engines[engine]?.budgets;
    if (!budget) continue;
    for (const row of budget.truncation) {
      lines.push(
        `| ${engine} | ${row.case} | ${row.tool} | ${row.tokens} | ${row.passed} | ${row.details} |`,
      );
    }
  }
  lines.push('');
  return lines.join('\n');
}

function argValue(args: string[], name: string): string | undefined {
  const withEquals = args.find((arg) => arg.startsWith(`--${name}=`));
  if (withEquals) return withEquals.slice(name.length + 3);
  const index = args.indexOf(`--${name}`);
  if (index >= 0) {
    const value = args[index + 1];
    if (value && !value.startsWith('--')) return value;
  }
  return undefined;
}

function readJson<T>(path: string, label: string): T {
  if (!existsSync(path)) throw new Error(`${label} not found: ${path}`);
  return JSON.parse(readFileSync(path, 'utf8')) as T;
}

async function main(): Promise<void> {
  const argv = process.argv.slice(2);
  const command = argv[0] && !argv[0].startsWith('--') ? argv[0] : 'run';
  const flags = command === 'run' && argv[0] && !argv[0].startsWith('--') ? argv.slice(1) : argv;

  if (command === 'run') {
    const enginesArg = argValue(flags, 'engines');
    const engines = enginesArg
      ? (enginesArg.split(',').map((part) => part.trim()) as Engine[])
      : (['ts', 'rust'] as Engine[]);
    for (const engine of engines) {
      if (engine !== 'ts' && engine !== 'rust') throw new Error(`unknown engine: ${engine}`);
    }
    const artifact = await runBenchmark({ engines });
    const out = argValue(flags, 'out');
    const markdownPath = argValue(flags, 'markdown');
    if (out) {
      writeFileSync(out, `${JSON.stringify(artifact, null, 2)}\n`);
      log(`wrote ${out}`);
    }
    if (markdownPath) {
      writeFileSync(markdownPath, renderMarkdown(artifact));
      log(`wrote ${markdownPath}`);
    }
    if (!out && !markdownPath) {
      process.stdout.write(`${JSON.stringify(artifact, null, 2)}\n`);
    } else {
      process.stdout.write(
        `total tokens: ts=${artifact.engines.ts?.basketTotals.tokens ?? '-'} rust=${artifact.engines.rust?.basketTotals.tokens ?? '-'}; determinism normalized tokens identical=${artifact.determinism.allNormalizedTokenCountsIdentical}, normalized=${artifact.determinism.allNormalizedEqual}, raw volatile tools=${artifact.determinism.rawVolatileTools.join(',') || 'none'}, max raw drift=${artifact.determinism.maxRawTokenDelta}\n`,
      );
    }
    return;
  }

  if (command === 'table') {
    const artifactPath = argValue(flags, 'artifact') ?? BASELINE_PATH;
    const artifact = readJson<RunArtifact>(artifactPath, 'artifact');
    process.stdout.write(renderMarkdown(artifact));
    return;
  }

  if (command === 'compare') {
    const beforePath = argValue(flags, 'before');
    const afterPath = argValue(flags, 'after');
    if (!beforePath || !afterPath) {
      throw new Error('compare requires --before <file> and --after <file>');
    }
    const before = readJson<RunArtifact>(beforePath, 'before artifact');
    const after = readJson<RunArtifact>(afterPath, 'after artifact');
    const thresholdsPath = argValue(flags, 'thresholds');
    const regression = thresholdsPath
      ? readJson<Thresholds>(thresholdsPath, 'thresholds').regression
      : DEFAULT_REGRESSION;
    const result = compareArtifacts(before, after, regression);
    if (flags.includes('--json')) {
      process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
    } else {
      process.stdout.write(`${formatCompareMarkdown(result)}\n`);
    }
    if (result.regressions.length > 0) {
      process.stderr.write(`compare: ${result.regressions.length} regression(s) over threshold\n`);
      process.exitCode = 1;
    }
    return;
  }

  if (command === 'check') {
    const thresholdsPath = argValue(flags, 'thresholds') ?? THRESHOLDS_PATH;
    const baselinePath = argValue(flags, 'baseline') ?? BASELINE_PATH;
    const artifactPath = argValue(flags, 'artifact');
    const thresholds = readJson<Thresholds>(thresholdsPath, 'thresholds');
    const baseline = readJson<RunArtifact>(baselinePath, 'baseline');
    let artifact: RunArtifact;
    if (artifactPath) {
      artifact = readJson<RunArtifact>(artifactPath, 'artifact');
    } else {
      artifact = await runBenchmark();
    }
    const report = evaluateChecks(artifact, baseline, thresholds);
    if (report.ok) {
      process.stdout.write(`check: OK (${report.checks} checks passed)\n`);
    } else {
      process.stdout.write(`check: FAILED (${report.failures.length}/${report.checks} checks)\n`);
      for (const failure of report.failures) process.stdout.write(`  - ${failure}\n`);
      process.exitCode = 1;
    }
    return;
  }

  throw new Error(`unknown command "${command}" (expected run | check | compare | table)`);
}

const invokedDirectly =
  process.argv[1] !== undefined &&
  (process.argv[1].endsWith('/run.ts') || process.argv[1].endsWith('\\run.ts'));

if (invokedDirectly) {
  main().catch((error) => {
    process.stderr.write(
      `token-economy: ${error instanceof Error ? error.stack : String(error)}\n`,
    );
    process.exitCode = 1;
  });
}

// Re-exported helpers used by tests without spawning servers.
export { flattenMetrics };
