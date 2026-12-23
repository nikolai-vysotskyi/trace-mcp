/**
 * Frozen measurement surface for the token-economy benchmark.
 *
 * Presets come from the product's `TOOL_PRESETS` so a new preset is measured
 * without editing the harness. Everything else here is a committed constant:
 * changing a query or a tool row is a visible diff in its own commit, not a
 * silent re-framing hidden inside a runner.
 */
import { TOOL_PRESETS } from '../../../src/tools/project/presets.js';
import type { BasketCategory, Engine } from './types.js';
import { GENERIC_CLIENT_NAME } from './mcp.js';

export const PRESETS: string[] = Object.keys(TOOL_PRESETS);

export interface ProfileDefinition {
  id: string;
  /** `clientInfo.name` sent by the harness in `initialize`. */
  clientName: string;
}

export const PROFILES: ProfileDefinition[] = [
  { id: 'generic', clientName: GENERIC_CLIENT_NAME },
  { id: 'claude-code', clientName: 'claude-code' },
  { id: 'codex', clientName: 'codex' },
  { id: 'cursor', clientName: 'cursor' },
];

/** Profiles measured against the shipped default preset. */
export const MINIMAL_PROFILES: ProfileDefinition[] = PROFILES;

export type ExpectedStatus = 'ok' | 'missing' | 'unsupported';

export interface BasketCase {
  /** Stable label used as the metric key and in determinism diffs. */
  id: string;
  category: BasketCategory;
  tool: string;
  args: Record<string, unknown>;
  /** Per-engine expected outcome; defaults to `ok` on both engines. */
  expect?: Partial<Record<Engine, ExpectedStatus>>;
}

/**
 * `$SIGN` is replaced with the symbol id resolved by the leading
 * `search:signToken` call, so symbol-scoped tools measure a real symbol on
 * both engines instead of a hard-coded id a fixture edit could invalidate.
 */
export const BASKET_CASES: BasketCase[] = [
  // Search first: also resolves $SIGN.
  { id: 'search:signToken', category: 'search', tool: 'search', args: { query: 'signToken' } },
  { id: 'search:AuthService', category: 'search', tool: 'search', args: { query: 'AuthService' } },
  {
    id: 'search:search_text',
    category: 'search',
    tool: 'search_text',
    args: { query: 'signToken' },
  },

  {
    id: 'nav:get_outline',
    category: 'navigation',
    tool: 'get_outline',
    args: { path: 'src/auth.ts' },
  },
  {
    id: 'nav:get_symbol',
    category: 'navigation',
    tool: 'get_symbol',
    args: { symbol_id: '$SIGN' },
  },
  { id: 'nav:get_project_map', category: 'navigation', tool: 'get_project_map', args: {} },
  {
    id: 'nav:find_usages',
    category: 'navigation',
    tool: 'find_usages',
    args: { symbol_id: '$SIGN' },
  },
  {
    id: 'nav:get_call_graph',
    category: 'navigation',
    tool: 'get_call_graph',
    args: { symbol_id: '$SIGN', depth: 2 },
  },
  {
    id: 'nav:get_change_impact',
    category: 'navigation',
    tool: 'get_change_impact',
    args: { file_path: 'src/token.ts' },
  },
  {
    id: 'nav:get_tests_for',
    category: 'navigation',
    tool: 'get_tests_for',
    args: { symbol_id: '$SIGN' },
  },

  {
    id: 'context:get_feature_context',
    category: 'context',
    tool: 'get_feature_context',
    args: { description: 'token signing and verification' },
    // Rust has no get_feature_context handler (it is only hinted in routing).
    expect: { rust: 'missing' },
  },
  {
    id: 'context:get_task_context',
    category: 'context',
    tool: 'get_task_context',
    args: { task: 'change token signing behavior' },
  },
  {
    id: 'context:get_context_bundle',
    category: 'context',
    tool: 'get_context_bundle',
    args: { symbol_id: '$SIGN' },
  },
  {
    id: 'context:traverse_graph',
    category: 'context',
    tool: 'traverse_graph',
    args: { start_symbol_id: '$SIGN', token_budget: 200 },
  },

  { id: 'quality:check_quality_gates', category: 'quality', tool: 'check_quality_gates', args: {} },
  { id: 'quality:detect_antipatterns', category: 'quality', tool: 'detect_antipatterns', args: {} },
  { id: 'quality:get_dead_code', category: 'quality', tool: 'get_dead_code', args: {} },
  {
    id: 'quality:get_untested_symbols',
    category: 'quality',
    tool: 'get_untested_symbols',
    args: {},
  },
  { id: 'quality:self_audit', category: 'quality', tool: 'self_audit', args: {} },
  { id: 'quality:get_project_health', category: 'quality', tool: 'get_project_health', args: {} },
  {
    id: 'quality:get_circular_imports',
    category: 'quality',
    tool: 'get_circular_imports',
    args: {},
  },

  {
    id: 'analysis:get_complexity_report',
    category: 'analysis',
    tool: 'get_complexity_report',
    args: {},
  },
  { id: 'analysis:get_coupling', category: 'analysis', tool: 'get_coupling', args: {} },
  { id: 'analysis:get_pagerank', category: 'analysis', tool: 'get_pagerank', args: {} },

  {
    id: 'memory:remember_decision',
    category: 'memory',
    tool: 'remember_decision',
    args: {
      title: 'Token signing boundary',
      content: 'signToken is the single signing boundary for auth tokens.',
      type: 'architecture_decision',
      tags: ['token-economy', 'auth'],
    },
  },
  {
    id: 'memory:query_decisions',
    category: 'memory',
    tool: 'query_decisions',
    args: { include_pending: true },
  },

  // Rust advertises get_preset_info but the handler returns `unsupported`.
  {
    id: 'session:get_preset_info',
    category: 'session',
    tool: 'get_preset_info',
    args: {},
    expect: { rust: 'unsupported' },
  },
  { id: 'session:get_index_health', category: 'session', tool: 'get_index_health', args: {} },
];

export const BASKET_CATEGORIES: BasketCategory[] = [
  'search',
  'navigation',
  'context',
  'quality',
  'memory',
  'analysis',
  'session',
];

export interface FormatCase {
  id: string;
  tool: string;
  args: Record<string, unknown>;
  /** Engines that do not advertise this tool at all. */
  expectMissing?: Engine[];
}

/**
 * Tools whose advertised schema lists `output_format: ... toon` and that can
 * answer meaningfully on the fixtured repo. Both engines advertise the same 13
 * TOON-capable tools; two are deliberately not measured here:
 *   - `analyze_perf` reports the session's own latencies, so its token count is
 *     not repeatable across runs;
 *   - `get_changed_symbols` needs a git base branch, and the fixture copy has
 *     no git history.
 * `runToon` additionally verifies every measured tool's schema really contains
 * the `toon` enum, so adding a non-TOON tool here fails the check instead of
 * silently producing an error row.
 */
export const TOON_CASES: FormatCase[] = [
  { id: 'search', tool: 'search', args: { query: 'signToken' } },
  { id: 'get_outline', tool: 'get_outline', args: { path: 'src/auth.ts' } },
  {
    id: 'get_feature_context',
    tool: 'get_feature_context',
    args: { description: 'token signing and verification' },
    expectMissing: ['rust'],
  },
  { id: 'get_untested_symbols', tool: 'get_untested_symbols', args: {} },
  { id: 'get_coupling', tool: 'get_coupling', args: {} },
  { id: 'get_pagerank', tool: 'get_pagerank', args: {} },
  { id: 'get_complexity_report', tool: 'get_complexity_report', args: {} },
  { id: 'query_decisions', tool: 'query_decisions', args: { include_pending: true } },
  { id: 'get_refactor_candidates', tool: 'get_refactor_candidates', args: {} },
  { id: 'get_git_churn', tool: 'get_git_churn', args: {} },
  { id: 'get_risk_hotspots', tool: 'get_risk_hotspots', args: {} },
];

/** Breadth of wire-format measurement for the TS compact / auto arms. */
export const COMPACT_CASES: FormatCase[] = [
  { id: 'search', tool: 'search', args: { query: 'signToken' } },
  { id: 'get_outline', tool: 'get_outline', args: { path: 'src/auth.ts' } },
  { id: 'get_symbol', tool: 'get_symbol', args: { symbol_id: '$SIGN' } },
  { id: 'find_usages', tool: 'find_usages', args: { symbol_id: '$SIGN' } },
  {
    id: 'get_feature_context',
    tool: 'get_feature_context',
    args: { description: 'token signing and verification' },
  },
  {
    id: 'get_task_context',
    tool: 'get_task_context',
    args: { task: 'change token signing behavior' },
  },
  { id: 'get_context_bundle', tool: 'get_context_bundle', args: { symbol_id: '$SIGN' } },
  { id: 'get_coupling', tool: 'get_coupling', args: {} },
  { id: 'get_pagerank', tool: 'get_pagerank', args: {} },
  { id: 'get_untested_symbols', tool: 'get_untested_symbols', args: {} },
  { id: 'get_dead_code', tool: 'get_dead_code', args: {} },
  { id: 'detect_antipatterns', tool: 'detect_antipatterns', args: {} },
  { id: 'get_project_health', tool: 'get_project_health', args: {} },
  { id: 'self_audit', tool: 'self_audit', args: {} },
  { id: 'check_quality_gates', tool: 'check_quality_gates', args: {} },
];

export const ENV_BUDGET_TOKENS = 900;

export interface EnvBudgetCase {
  id: string;
  tool: string;
  args: Record<string, unknown>;
  /** True when the payload carries a trimmable result array. */
  trimmable: boolean;
}

export const ENV_BUDGET_CASES: EnvBudgetCase[] = [
  { id: 'get_untested_symbols', tool: 'get_untested_symbols', args: {}, trimmable: true },
  { id: 'find_usages', tool: 'find_usages', args: { symbol_id: '$SIGN' }, trimmable: true },
  {
    id: 'get_feature_context',
    tool: 'get_feature_context',
    args: { description: 'token signing and verification' },
    trimmable: true,
  },
  { id: 'get_dead_code', tool: 'get_dead_code', args: {}, trimmable: true },
  { id: 'detect_antipatterns', tool: 'detect_antipatterns', args: {}, trimmable: false },
];

export interface TruncationCase {
  id: string;
  tool: string;
  args: Record<string, unknown>;
  /** Human description of the marker the response must carry. */
  assertion: string;
  check: (json: Record<string, unknown> | null) => boolean;
}

export const TRUNCATION_CASES: TruncationCase[] = [
  {
    id: 'find_usages_limit',
    tool: 'find_usages',
    args: { symbol_id: '$SIGN', limit: 5 },
    assertion: 'truncated.returned === 5 and truncated.of > 5',
    check: (json) => {
      const truncated = json?.truncated as { returned?: number; of?: number } | undefined;
      return truncated?.returned === 5 && typeof truncated.of === 'number' && truncated.of > 5;
    },
  },
  {
    id: 'change_impact_cap',
    tool: 'get_change_impact',
    args: { file_path: 'src/token.ts' },
    assertion: 'truncated === true and dependents.length <= 25',
    check: (json) => {
      const dependents = json?.dependents as unknown[] | undefined;
      return json?.truncated === true && Array.isArray(dependents) && dependents.length <= 25;
    },
  },
  {
    id: 'traverse_budget',
    tool: 'traverse_graph',
    args: {
      start_symbol_id: '$SIGN',
      direction: 'incoming',
      max_nodes: 200,
      token_budget: 200,
    },
    assertion: 'truncated_by_budget === true',
    check: (json) => json?.truncated_by_budget === true,
  },
  {
    id: 'traverse_nodes',
    tool: 'traverse_graph',
    args: {
      start_file_path: 'src/auth.ts',
      direction: 'both',
      max_nodes: 5,
      token_budget: 20000,
    },
    assertion: 'truncated_by_nodes === true',
    check: (json) => json?.truncated_by_nodes === true,
  },
  {
    id: 'get_task_context_budget',
    tool: 'get_task_context',
    args: { task: 'change token signing behavior', token_budget: 400 },
    // Cross-engine flag differs today (TS sets `truncated`, Rust does not); the
    // case verifies the budget argument is accepted and records the marker.
    assertion: 'call succeeds with explicit token_budget',
    check: (json) => json !== null,
  },
  {
    id: 'get_context_bundle_budget',
    tool: 'get_context_bundle',
    args: { symbol_id: '$SIGN', token_budget: 400 },
    assertion: 'call succeeds with explicit token_budget',
    check: (json) => json !== null,
  },
];

/** Replace `$SIGN` placeholders in a case's arguments. */
export function resolveArgs(
  args: Record<string, unknown>,
  symbolId: string,
): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(args)) {
    out[key] = value === '$SIGN' ? symbolId : value;
  }
  return out;
}

/** Extract the first `symbol_id` from a search response body. */
export function extractSymbolId(text: string): string | null {
  try {
    const parsed = JSON.parse(text) as {
      items?: Array<{ symbol_id?: string }>;
      matches?: Array<{ symbol_id?: string }>;
    };
    const fromItems = parsed.items?.find((item) => typeof item.symbol_id === 'string');
    if (fromItems?.symbol_id) return fromItems.symbol_id;
    const fromMatches = parsed.matches?.find((item) => typeof item.symbol_id === 'string');
    if (fromMatches?.symbol_id) return fromMatches.symbol_id;
  } catch {
    // Compact wire or non-JSON body: fall through to the textual scan.
  }
  return /"symbol_id"\s*:\s*"([^"]+)"/.exec(text)?.[1] ?? null;
}

/**
 * True when a tool's advertised `inputSchema` declares `output_format` with a
 * `toon` enum value. Used to verify the TOON case list stays aligned with the
 * schema contract instead of trusting a source-side list.
 */
export function toolAdvertisesToon(
  tool: { inputSchema?: Record<string, unknown> } | undefined,
): boolean {
  const properties = tool?.inputSchema?.properties as Record<string, unknown> | undefined;
  const outputFormat = properties?.output_format as { enum?: unknown[] } | undefined;
  return Array.isArray(outputFormat?.enum) && outputFormat.enum.includes('toon');
}
