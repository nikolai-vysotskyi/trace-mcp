import { afterEach, describe, expect, it } from 'vitest';
import { buildClampWarnings } from '../../src/server/budget-defaults.js';
import { COMPACT_CORE_PARAMS } from '../../src/server/compact-params.js';
import {
  CONTINUATION_RECIPES,
  DEFAULT_RESPONSE_TOKEN_BUDGETS,
  DEFAULT_RESPONSE_TOKEN_BUDGET_FALLBACK,
  RESPONSE_TOKEN_BUDGET_ENV,
  attachMarkerContinuation,
  buildContinuationInfo,
  defaultResponseTokenBudget,
  detectTruncationMarker,
  enforceResponseBudget,
  resolveResponseTokenBudget,
  responseBudgetEnvKey,
} from '../../src/tools/_common/response-budget.js';
import { estimateJsonTokens } from '../../src/utils/token-counter.js';

const ENV_KEYS_USED = [
  RESPONSE_TOKEN_BUDGET_ENV,
  responseBudgetEnvKey('search'),
  responseBudgetEnvKey('get_task_context'),
  responseBudgetEnvKey('unknown_tool'),
];

afterEach(() => {
  for (const key of ENV_KEYS_USED) delete process.env[key];
});

function makeItems(count: number, prefix = 'item') {
  return Array.from({ length: count }, (_, i) => ({
    symbol_id: `src/server/mod${i % 7}.ts::Class${i}_method#method`,
    name: `${prefix}_handleRequest_${i}`,
    kind: 'function',
    file: `src/server/handlers/sub${i % 5}/file_name_${i}.ts`,
    line: 10 + i * 37,
  }));
}

describe('resolveResponseTokenBudget', () => {
  it('is disabled (null) when no env var is set', () => {
    expect(resolveResponseTokenBudget('search', {})).toBeNull();
    expect(resolveResponseTokenBudget('search', { [RESPONSE_TOKEN_BUDGET_ENV]: '' })).toBeNull();
    expect(resolveResponseTokenBudget('search', { [RESPONSE_TOKEN_BUDGET_ENV]: 'off' })).toBeNull();
    expect(resolveResponseTokenBudget('search', { [RESPONSE_TOKEN_BUDGET_ENV]: '0' })).toBeNull();
    expect(
      resolveResponseTokenBudget('search', { [RESPONSE_TOKEN_BUDGET_ENV]: 'nope' }),
    ).toBeNull();
  });

  it('accepts an explicit global numeric budget', () => {
    expect(resolveResponseTokenBudget('search', { [RESPONSE_TOKEN_BUDGET_ENV]: '1200' })).toBe(
      1200,
    );
  });

  it('auto uses the per-tool default table, with a shared fallback', () => {
    const env = { [RESPONSE_TOKEN_BUDGET_ENV]: 'auto' };
    expect(resolveResponseTokenBudget('search', env)).toBe(DEFAULT_RESPONSE_TOKEN_BUDGETS.search);
    expect(resolveResponseTokenBudget('not_a_tool', env)).toBe(
      DEFAULT_RESPONSE_TOKEN_BUDGET_FALLBACK,
    );
    expect(defaultResponseTokenBudget('search')).toBe(2500);
  });

  it('per-tool override wins over the global value and auto', () => {
    const env = {
      [RESPONSE_TOKEN_BUDGET_ENV]: '900',
      [responseBudgetEnvKey('get_task_context')]: '700',
    };
    expect(resolveResponseTokenBudget('get_task_context', env)).toBe(700);
    expect(resolveResponseTokenBudget('search', env)).toBe(900);
  });

  it('per-tool off disables even when the global budget is set', () => {
    const env = {
      [RESPONSE_TOKEN_BUDGET_ENV]: '900',
      [responseBudgetEnvKey('search')]: 'off',
    };
    expect(resolveResponseTokenBudget('search', env)).toBeNull();
    expect(resolveResponseTokenBudget('get_task_context', env)).toBe(900);
  });

  it('per-tool auto resolves to the default even when global is numeric', () => {
    const env = {
      [RESPONSE_TOKEN_BUDGET_ENV]: '900',
      [responseBudgetEnvKey('search')]: 'auto',
    };
    expect(resolveResponseTokenBudget('search', env)).toBe(DEFAULT_RESPONSE_TOKEN_BUDGETS.search);
  });

  it('builds upper-snake-case per-tool env keys', () => {
    expect(responseBudgetEnvKey('get_task_context')).toBe(
      'TRACE_MCP_RESPONSE_TOKEN_BUDGET_GET_TASK_CONTEXT',
    );
  });
});

describe('continuation recipes are schema-safe', () => {
  it('only lists params that survive compact_schemas (or tools absent from the table)', () => {
    for (const [tool, recipe] of Object.entries(CONTINUATION_RECIPES)) {
      const core = COMPACT_CORE_PARAMS[tool];
      if (!core) continue;
      for (const param of recipe.params) {
        expect(core, `${tool}.${param} must survive compact_schemas`).toContain(param);
      }
    }
  });

  it('never recommends offset paging (search explicitly warns against offset)', () => {
    for (const recipe of Object.values(CONTINUATION_RECIPES)) {
      expect(recipe.hint).not.toMatch(/\bpass offset\b/i);
      expect(recipe.hint).not.toMatch(/\bset offset\b/i);
      expect(recipe.params).not.toContain('offset');
    }
    expect(CONTINUATION_RECIPES.search.hint).toContain('Do not page with offset');
  });

  it('has a recipe for every tool expected to truncate in the audited surface', () => {
    for (const tool of [
      'search',
      'find_usages',
      'get_task_context',
      'get_feature_context',
      'get_context_bundle',
      'traverse_graph',
      'graph_query',
      'scan_code_smells',
      'get_dead_code',
      'get_untested_symbols',
      'query_decisions',
      'search_text',
      'get_git_churn',
      'get_component_tree',
      'get_tests_for',
    ]) {
      expect(CONTINUATION_RECIPES[tool], `${tool} needs a continuation recipe`).toBeDefined();
    }
  });
});

describe('detectTruncationMarker / continuation hints', () => {
  it('returns null for ordinary complete responses', () => {
    expect(detectTruncationMarker('search', { items: makeItems(2), total: 2 })).toBeNull();
    expect(buildContinuationInfo('search', { items: makeItems(2), total: 2 })).toBeNull();
  });

  it('maps truncated:true to the tool recipe with safe params', () => {
    const info = buildContinuationInfo('get_feature_context', { truncated: true });
    expect(info).toMatchObject({
      reason: 'truncated',
      hint: CONTINUATION_RECIPES.get_feature_context.hint,
      params: ['description', 'token_budget'],
    });
  });

  it('extracts omitted/total from truncated {returned, of}', () => {
    const info = buildContinuationInfo('find_usages', {
      truncated: { returned: 10, of: 50 },
      references: makeItems(10),
    });
    expect(info).toMatchObject({ reason: 'truncated', omitted: 40, total: 50 });
  });

  it('extracts omitted/total from truncated {found, limit}', () => {
    const info = buildContinuationInfo('get_project_map', {
      truncated: { found: 100, limit: 20 },
      locations: [],
    });
    expect(info).toMatchObject({ reason: 'truncated', omitted: 80, total: 100 });
  });

  it('derives omitted from total_dead vs returned dead_symbols when truncated:true', () => {
    const info = buildContinuationInfo('get_dead_code', {
      truncated: true,
      dead_symbols: makeItems(2),
      total_dead: 10,
    });
    expect(info).toMatchObject({ reason: 'truncated', omitted: 8, total: 10 });
  });

  it('maps _budget_exceeded to compute_budget_exceeded', () => {
    const info = buildContinuationInfo('get_call_graph', {
      root: { symbol_id: 'a', name: 'a' },
      _budget_exceeded: { reason: 'iterations', limit: 2_000_000 },
    });
    expect(info?.reason).toBe('compute_budget_exceeded');
    expect(info?.hint).toContain('Lower depth');
  });

  it('maps has_more and observation-pack paging to more_pages', () => {
    expect(buildContinuationInfo('search', { items: makeItems(2), has_more: true })?.reason).toBe(
      'more_pages',
    );
    const pack = buildContinuationInfo('get_change_impact', {
      dependents: makeItems(5),
      total_dependents: 30,
      eof: false,
    });
    expect(pack).toMatchObject({ reason: 'more_pages', omitted: 25, total: 30 });
    expect(buildContinuationInfo('get_change_impact', { eof: true })?.reason).toBeUndefined();
  });

  it('maps next_offset to more_pages only while paging is not at eof', () => {
    expect(buildContinuationInfo('get_change_impact', { next_offset: 25 })?.reason).toBe(
      'more_pages',
    );
    // Final page of an observation-pack recall: eof true + numeric next_offset
    // is the end of a complete recall, not a promise of more pages.
    expect(
      buildContinuationInfo('get_change_impact', {
        dependents: makeItems(5),
        total_dependents: 5,
        next_offset: 5,
        eof: true,
      }),
    ).toBeNull();
    const finalPage: Record<string, unknown> = {
      dependents: makeItems(5),
      total_dependents: 30,
      next_offset: 25,
      eof: true,
    };
    expect(attachMarkerContinuation('get_change_impact', finalPage)).toBe(false);
    expect(finalPage.continuation).toBeUndefined();
  });

  it('maps traverse_graph truncated_by_* flags to truncated with safe params', () => {
    const info = buildContinuationInfo('traverse_graph', {
      nodes: [{ id: 'a', kind: 'symbol', name: 'a', depth: 0 }],
      truncated_by_depth: true,
      truncated_by_nodes: false,
      truncated_by_budget: false,
    });
    expect(info?.reason).toBe('truncated');
    expect(info?.hint).toContain('max_depth');
    expect(info?.params).not.toContain('max_nodes');
    expect(info?.params).not.toContain('token_budget');
  });

  it('falls back to a generic hint for tools without a recipe', () => {
    const info = buildContinuationInfo('some_new_tool', { truncated: true });
    expect(info?.reason).toBe('truncated');
    expect(info?.hint).toMatch(/Narrow the request/);
    expect(info?.params).toBeUndefined();
  });

  it('attachMarkerContinuation adds the field once and never overwrites an existing one', () => {
    const obj: Record<string, unknown> = { truncated: true, items: [] };
    expect(attachMarkerContinuation('search', obj)).toBe(true);
    expect((obj.continuation as { reason: string }).reason).toBe('truncated');
    const existing = { reason: 'custom' };
    const withExisting: Record<string, unknown> = { truncated: true, continuation: existing };
    expect(attachMarkerContinuation('search', withExisting)).toBe(false);
    expect(withExisting.continuation).toBe(existing);
  });
});

describe('enforceResponseBudget', () => {
  it('leaves an under-budget response untouched', () => {
    const obj = { items: makeItems(2), total: 2 };
    const snapshot = JSON.stringify(obj);
    const result = enforceResponseBudget(obj, { tool: 'search', budget: 100_000 });
    expect(result.trimmed).toBe(false);
    expect(result.before_tokens).toBe(result.after_tokens);
    expect(result.warning).toBeNull();
    expect(JSON.stringify(obj)).toBe(snapshot);
  });

  it('trims the tail of the largest array, preserving the prefix and identity fields', () => {
    const obj: Record<string, unknown> = { items: makeItems(60), total: 60 };
    const before = estimateJsonTokens(obj, 'conservative');
    const result = enforceResponseBudget(obj, { tool: 'search', budget: 900 });
    expect(before).toBeGreaterThan(900);
    expect(result.trimmed).toBe(true);
    const kept = obj.items as Array<Record<string, unknown>>;
    expect(kept.length).toBeGreaterThan(0);
    expect(kept.length).toBeLessThan(60);
    expect(kept[0]).toEqual(makeItems(60)[0]);
    expect(result.omitted_items).toBe(60 - kept.length);
    expect(result.returned_items).toBe(kept.length);
    expect(obj.total).toBe(60);
    expect(obj.truncated).toBe(true);
    expect(obj.continuation).toMatchObject({
      reason: 'response_token_budget',
      token_budget: 900,
      omitted: 60 - kept.length,
      params: ['query', 'kind', 'file_pattern', 'limit'],
    });
    expect(result.warning).toContain('TRACE_MCP_RESPONSE_TOKEN_BUDGET=900');
    expect(result.warning).toContain('omitted');
    // Metadata reserve keeps the final payload within budget.
    expect(estimateJsonTokens(obj, 'conservative')).toBeLessThanOrEqual(900);
  });

  it('never trims _-prefixed metadata or arrays of primitives', () => {
    const obj: Record<string, unknown> = {
      anchors: ['sym_a', 'sym_b', 'sym_c'],
      edge_types_used: ['calls', 'imports'],
      nodes: makeItems(40),
      edges: Array.from({ length: 40 }, (_, i) => ({
        source: `src/a${i}.ts::fn#method`,
        target: `src/b${i}.ts::fn#method`,
        edge_type: 'calls',
      })),
      _meta: { keep: 'metadata' },
      _warnings: ['existing warning'],
      _hints: [{ tool: 'get_symbol', why: 'keep me' }],
    };
    const result = enforceResponseBudget(obj, { tool: 'graph_query', budget: 900 });
    expect(result.trimmed).toBe(true);
    expect(obj.anchors).toEqual(['sym_a', 'sym_b', 'sym_c']);
    expect(obj.edge_types_used).toEqual(['calls', 'imports']);
    expect(obj._meta).toEqual({ keep: 'metadata' });
    expect(obj._warnings).toEqual(['existing warning']);
    expect(obj._hints).toHaveLength(1);
    const keptPaths = result.arrays.map((a) => a.path).sort();
    expect(keptPaths.length).toBeGreaterThan(0);
  });

  it('handles the {data:[...]} gate wrapper shape', () => {
    const obj: Record<string, unknown> = { data: makeItems(50) };
    const result = enforceResponseBudget(obj, { tool: 'get_pagerank', budget: 800 });
    expect(result.trimmed).toBe(true);
    expect(result.arrays[0].path).toBe('data');
    expect((obj.data as unknown[]).length).toBeLessThan(50);
    expect(obj.truncated).toBe(true);
  });

  it('trims nested sections arrays for get_task_context', () => {
    const obj: Record<string, unknown> = {
      task: 'understand auth',
      sections: {
        primary: makeItems(30),
        dependencies: makeItems(30),
        callers: makeItems(30),
        tests: makeItems(30),
      },
      totalTokens: 12_345,
    };
    const result = enforceResponseBudget(obj, {
      tool: 'get_task_context',
      budget: 1000,
    });
    expect(result.trimmed).toBe(true);
    const sections = obj.sections as Record<string, unknown[]>;
    const totalKept =
      sections.primary.length +
      sections.dependencies.length +
      sections.callers.length +
      sections.tests.length;
    expect(totalKept).toBeLessThan(120);
    expect(obj.totalTokens).toBe(12_345);
    expect(estimateJsonTokens(obj, 'conservative')).toBeLessThanOrEqual(1000);
  });

  it('prunes recursive tree children while keeping the root identity', () => {
    const makeTree = (depth: number, breadth: number): Record<string, unknown> => ({
      name: `Node${depth}`,
      path: `src/comp${depth}.vue`,
      ...(depth > 0
        ? {
            children: Array.from({ length: breadth }, (_, i) => makeTree(depth - 1, breadth)),
          }
        : {}),
    });
    const obj: Record<string, unknown> = {
      root: makeTree(3, 5),
      totalComponents: 156,
      truncated: false,
    };
    const result = enforceResponseBudget(obj, {
      tool: 'get_component_tree',
      budget: 1200,
    });
    expect(result.trimmed).toBe(true);
    const root = obj.root as Record<string, unknown>;
    expect(root.name).toBe('Node3');
    expect(root.path).toBe('src/comp3.vue');
    expect(result.arrays.some((a) => a.path.startsWith('root.children'))).toBe(true);
    expect(estimateJsonTokens(obj, 'conservative')).toBeLessThanOrEqual(1200);
  });

  it('refreshes the returned count of an existing truncated object and merges continuation', () => {
    const obj: Record<string, unknown> = {
      references: makeItems(60),
      truncated: { returned: 60, of: 100 },
      continuation: { reason: 'truncated', hint: 'captured hint' },
    };
    const result = enforceResponseBudget(obj, { tool: 'find_usages', budget: 900 });
    expect(result.trimmed).toBe(true);
    const kept = obj.references as unknown[];
    expect((obj.truncated as { returned: number; of: number }).returned).toBe(kept.length);
    expect((obj.truncated as { returned: number; of: number }).of).toBe(100);
    expect(obj.continuation).toMatchObject({
      reason: 'truncated',
      hint: 'captured hint',
      token_budget: 900,
    });
  });

  it('sets truncated: true when budget trimming a complete payload that reported false', () => {
    const obj: Record<string, unknown> = {
      items: makeItems(60),
      totalTokens: 12_000,
      truncated: false,
    };
    const result = enforceResponseBudget(obj, { tool: 'get_feature_context', budget: 900 });
    expect(result.trimmed).toBe(true);
    expect(obj.truncated).toBe(true);
    expect((obj.items as unknown[]).length).toBeLessThan(60);
    expect(obj.continuation).toMatchObject({
      reason: 'response_token_budget',
      token_budget: 900,
      omitted: 60 - (obj.items as unknown[]).length,
    });
  });

  it('falls back to truncating an oversized source string when no arrays exist', () => {
    const source = Array.from({ length: 400 }, (_, i) => `const value_${i} = ${i};`).join('\n');
    const obj: Record<string, unknown> = {
      symbol_id: 'src/foo.ts::big#function',
      name: 'big',
      kind: 'function',
      file: 'src/foo.ts',
      line_start: 1,
      line_end: 400,
      source,
    };
    const result = enforceResponseBudget(obj, { tool: 'get_symbol', budget: 700 });
    expect(result.trimmed).toBe(true);
    expect(result.strings).toHaveLength(1);
    expect(result.strings[0].path).toBe('source');
    expect(obj.symbol_id).toBe('src/foo.ts::big#function');
    expect(obj.name).toBe('big');
    expect(obj.truncated).toBe(true);
    expect(obj.source as string).toContain('truncated (response token budget)');
    expect((obj.source as string).length).toBeLessThan(source.length);
    expect(estimateJsonTokens(obj, 'conservative')).toBeLessThanOrEqual(700);
  });

  it('reports no trim and a warning when the payload has nothing trimmable', () => {
    const obj: Record<string, unknown> = { ok: true, note: 'small' };
    // Tiny budget below the metadata reserve — not trimmable at all.
    const result = enforceResponseBudget(obj, { tool: 'unknown_tool', budget: 5 });
    expect(result.trimmed).toBe(false);
    expect(result.continuation).toBeNull();
    expect(result.warning).toContain('no trimmable list or oversized text field');
    expect(obj).toEqual({ ok: true, note: 'small' });
  });

  it('is deterministic for repeated identical inputs', () => {
    const a: Record<string, unknown> = { items: makeItems(80), total: 80 };
    const b: Record<string, unknown> = { items: makeItems(80), total: 80 };
    const ra = enforceResponseBudget(a, { tool: 'search', budget: 1000 });
    const rb = enforceResponseBudget(b, { tool: 'search', budget: 1000 });
    expect(JSON.stringify(a)).toBe(JSON.stringify(b));
    expect(ra.omitted_items).toBe(rb.omitted_items);
  });

  it('handles a huge output within the test timeout', () => {
    const obj: Record<string, unknown> = { items: makeItems(5000), total: 5000 };
    const started = Date.now();
    const result = enforceResponseBudget(obj, { tool: 'search', budget: 2000 });
    const elapsed = Date.now() - started;
    expect(result.trimmed).toBe(true);
    expect((obj.items as unknown[]).length).toBeGreaterThan(0);
    expect(estimateJsonTokens(obj, 'conservative')).toBeLessThanOrEqual(2000);
    expect(elapsed).toBeLessThan(5000);
  });
});

describe('buildClampWarnings integration', () => {
  it('keeps default-mode warnings unchanged and adds continuation only for markers', () => {
    const plain: Record<string, unknown> = { items: makeItems(20), total: 20 };
    const plainWarnings = buildClampWarnings('search', {}, [], plain);
    expect(plainWarnings).toEqual([]);
    expect(plain.continuation).toBeUndefined();

    const truncated: Record<string, unknown> = {
      items: makeItems(20),
      total: 120,
      truncated: true,
    };
    const truncatedWarnings = buildClampWarnings('search', {}, [], truncated);
    // No new warning text by default — grouping happens in `continuation`.
    expect(truncatedWarnings).toEqual([]);
    expect(truncated.continuation).toMatchObject({
      reason: 'truncated',
      omitted: 100,
      total: 120,
      params: ['query', 'kind', 'file_pattern', 'limit'],
    });
  });

  it('is a no-op on the response when the env budget is unset', () => {
    const obj: Record<string, unknown> = {
      nodes: makeItems(200),
      total_visited: 200,
      truncated_by_depth: false,
      truncated_by_nodes: true,
      truncated_by_budget: false,
    };
    const before = JSON.stringify(obj);
    const warnings = buildClampWarnings('traverse_graph', { max_depth: 3 }, [], obj);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain('truncated at 100 nodes');
    // Only the additive continuation object is new; arrays/flags are untouched.
    expect(obj.nodes).toHaveLength(200);
    expect(obj.continuation).toMatchObject({ reason: 'truncated' });
    expect(JSON.stringify({ ...obj, continuation: undefined })).toBe(before);
  });

  it('enforces the env budget through buildClampWarnings and appends a warning', () => {
    process.env[RESPONSE_TOKEN_BUDGET_ENV] = '900';
    const obj: Record<string, unknown> = { items: makeItems(80), total: 80 };
    const warnings = buildClampWarnings('search', { query: 'handler' }, [], obj);
    expect(warnings).toHaveLength(1);
    expect(warnings[0]).toContain('TRACE_MCP_RESPONSE_TOKEN_BUDGET=900');
    expect(obj.truncated).toBe(true);
    expect((obj.items as unknown[]).length).toBeLessThan(80);
    expect(obj.continuation).toMatchObject({
      reason: 'response_token_budget',
      token_budget: 900,
    });
  });

  it('preserves traverse clamp warnings alongside budget enforcement', () => {
    process.env[RESPONSE_TOKEN_BUDGET_ENV] = '700';
    const original: Record<string, unknown> = { max_depth: 5 };
    const params: Record<string, unknown> = { ...original };
    // Simulate a clamp entry as applyBudgetDefaults would return it.
    const applied = [
      {
        param: 'max_depth',
        forced_value: 3,
        reason: 'Budget warning: forced max_depth=3 to reduce response size',
      },
    ];
    const obj: Record<string, unknown> = {
      nodes: makeItems(120),
      total_visited: 120,
      truncated_by_depth: true,
      truncated_by_nodes: false,
      truncated_by_budget: false,
    };
    const warnings = buildClampWarnings('traverse_graph', original, applied, obj);
    expect(warnings.some((w) => w.includes('max_depth clamped from 5 to 3'))).toBe(true);
    expect(warnings.some((w) => w.includes('TRACE_MCP_RESPONSE_TOKEN_BUDGET=700'))).toBe(true);
    expect((obj.nodes as unknown[]).length).toBeLessThan(120);
    expect(obj.continuation).toMatchObject({ reason: 'response_token_budget' });
    void params;
  });
});
