import { describe, expect, it, vi } from 'vitest';
import { z } from 'zod';
import { COMPACT_CORE_PARAMS } from '../../src/server/compact-params.js';
import { LOAD_TOOLS_HINT, expandLoadRequest, planToolLoad } from '../../src/server/tool-surface.js';
import { runLoadTools, toJsonSchemaOrUndefined } from '../../src/server/tool-load.js';

describe('toJsonSchemaOrUndefined — schema determinism and weight', () => {
  it('returns undefined for missing schemas and unconvertible values', () => {
    expect(toJsonSchemaOrUndefined(undefined)).toBeUndefined();
    expect(toJsonSchemaOrUndefined(null)).toBeUndefined();
    expect(toJsonSchemaOrUndefined(false)).toBeUndefined();
    expect(toJsonSchemaOrUndefined({ not: 'a zod schema' })).toBeUndefined();
  });

  it('strips the informational $schema field but keeps the schema body', () => {
    const schema = z.object({ q: z.string().describe('query'), limit: z.number().optional() });
    const raw = z.toJSONSchema(schema) as Record<string, unknown>;
    expect(raw.$schema).toBeDefined();
    const stripped = toJsonSchemaOrUndefined(schema) as Record<string, unknown>;
    expect(stripped.$schema).toBeUndefined();
    expect(stripped.type).toBe('object');
    expect(stripped.properties).toEqual(raw.properties);
    expect(JSON.stringify(stripped).length).toBeLessThan(JSON.stringify(raw).length);
  });

  it('does not mutate the object returned by Zod', () => {
    const schema = z.object({ a: z.string() });
    const raw = z.toJSONSchema(schema) as Record<string, unknown>;
    const copy = { ...raw };
    const stripped = toJsonSchemaOrUndefined(schema) as Record<string, unknown>;
    expect(stripped).not.toBe(raw);
    expect(raw).toEqual(copy);
  });
});

describe('load_tools determinism', () => {
  it('expandLoadRequest returns the same sorted list regardless of request order', () => {
    const deferred = ['z_tool', 'a_tool', 'm_tool'];
    const a = expandLoadRequest({ tools: ['z_tool', 'a_tool'] }, deferred);
    const b = expandLoadRequest({ tools: ['a_tool', 'z_tool'] }, deferred);
    expect(a).toEqual(['a_tool', 'z_tool']);
    expect(a).toEqual(b);
    expect(expandLoadRequest({ preset: 'full' }, deferred)).toEqual(['a_tool', 'm_tool', 'z_tool']);
  });

  it('planToolLoad sorts every bucket regardless of requested order', () => {
    const known = {
      isLoaded: (n: string) => n === 'b_loaded' || n === 'a_loaded',
      isDeferred: (n: string) => n.startsWith('d_') || n === 'b_def' || n === 'a_def',
      isExcluded: (n: string) => n === 'b_blocked' || n === 'a_blocked',
    };
    const requested = [
      'b_unknown',
      'b_loaded',
      'b_def',
      'b_blocked',
      'a_unknown',
      'a_loaded',
      'a_def',
      'a_blocked',
    ];
    const plan = planToolLoad(requested, known);
    expect(plan).toEqual({
      load: ['a_def', 'b_def'],
      alreadyLoaded: ['a_loaded', 'b_loaded'],
      unknown: ['a_unknown', 'b_unknown'],
      blocked: ['a_blocked', 'b_blocked'],
    });
    expect(planToolLoad([...requested].reverse(), known)).toEqual(plan);
  });

  it('runLoadTools discovery keeps the deferred registration order untouched', () => {
    const notifyListChanged = vi.fn();
    const result = runLoadTools(
      {
        deferredTools: new Map([
          ['z_tool', { registered: { enabled: false }, handler: () => undefined }],
          ['a_tool', { registered: { enabled: false }, handler: () => undefined }],
        ]),
        toolHandlers: new Map(),
        registeredToolNames: [],
        isExcluded: () => false,
        notifyListChanged,
      },
      {},
    );
    expect(result.deferred_tools).toEqual(['z_tool', 'a_tool']);
    expect(notifyListChanged).not.toHaveBeenCalled();
    expect(LOAD_TOOLS_HINT).toContain('Tools loaded.');
  });

  it('runLoadTools emits schemas without $schema', () => {
    const result = runLoadTools(
      {
        deferredTools: new Map([
          [
            'scan_security',
            {
              registered: {
                enabled: false,
                description: 'Scan.',
                inputSchema: z.object({ scope: z.string().optional() }),
              },
              handler: () => undefined,
            },
          ],
        ]),
        toolHandlers: new Map(),
        registeredToolNames: [],
        isExcluded: () => false,
        notifyListChanged: () => {},
      },
      { tools: ['scan_security'] },
    );
    const tools = result.tools as Array<{ input_schema?: Record<string, unknown> }>;
    expect(tools).toHaveLength(1);
    expect(tools[0].input_schema?.$schema).toBeUndefined();
    expect(tools[0].input_schema?.properties).toHaveProperty('scope');
  });
});

describe('compact_schemas exposes budget knobs instead of stripping them', () => {
  const expected: Record<string, string[]> = {
    search: ['limit', 'detail_level'],
    get_task_context: ['token_budget', 'detail_level'],
    get_feature_context: ['token_budget', 'detail_level'],
    get_context_bundle: ['token_budget', 'max_tokens'],
    get_change_impact: ['depth', 'compact', 'bundle'],
    find_usages: ['limit', 'detail_level'],
    traverse_graph: ['max_depth', 'max_nodes', 'token_budget'],
    graph_query: ['depth', 'max_nodes'],
    get_dead_code: ['limit'],
    get_untested_symbols: ['max_results'],
    query_decisions: ['limit', 'index_only'],
    search_text: ['max_results'],
    get_component_tree: ['token_budget'],
    get_symbol: ['max_lines'],
  };

  for (const [tool, params] of Object.entries(expected)) {
    it(`${tool} keeps ${params.join(', ')}`, () => {
      expect(COMPACT_CORE_PARAMS[tool]).toEqual(expect.arrayContaining(params));
    });
  }
});
