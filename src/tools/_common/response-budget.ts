/**
 * Response token budgets, truncation continuation hints, and budget enforcement
 * for the TypeScript fallback MCP surface.
 *
 * Three layers live here so they can be unit-tested without an MCP server:
 *
 *   1. Budget resolution — `TRACE_MCP_RESPONSE_TOKEN_BUDGET` (global) and
 *      `TRACE_MCP_RESPONSE_TOKEN_BUDGET_<TOOL>` (per-tool) select a budget in
 *      tokens. Unset = no enforcement (the default; behavior is unchanged).
 *      `auto` uses `DEFAULT_RESPONSE_TOKEN_BUDGETS` (conservative default
 *      budgets for list-heavy tools), a positive integer sets it explicitly,
 *      `off`/`0` disables.
 *
 *   2. Continuation hints — responses that ALREADY carry an explicit
 *      truncation marker (`truncated`, `truncated_by_*`, `_budget_exceeded`,
 *      `has_more`, `eof: false`, `next_offset`) get a top-level `continuation`
 *      object explaining the next call. Hints only mention parameters declared
 *      by the tool even under `compact_schemas` (see `CONTINUATION_RECIPES`),
 *      and never promise list paging that the tool does not implement. In
 *      particular `search` does not recommend `offset`: search re-fetches and
 *      re-ranks a larger candidate pool per offset, so page 2 can overlap
 *      page 1.
 *
 *   3. Budget enforcement — when a budget is active, `enforceResponseBudget`
 *      trims result arrays from their tail (prefix-preserving) and, as a last
 *      resort, truncates oversized source/content strings, then attaches
 *      `truncated` + `continuation`. Required identity fields of kept items
 *      are untouched; `_`-prefixed metadata keys are never trimmed.
 */
import { estimateJsonTokens, estimateTokensUpperBound } from '../../utils/token-counter.js';

export const RESPONSE_TOKEN_BUDGET_ENV = 'TRACE_MCP_RESPONSE_TOKEN_BUDGET';

/** Conservative default budgets used when the env var is set to `auto`. */
export const DEFAULT_RESPONSE_TOKEN_BUDGETS: Readonly<Record<string, number>> = {
  get_task_context: 5000,
  get_feature_context: 3000,
  get_context_bundle: 6000,
  get_symbol: 4000,
  search: 2500,
  search_text: 2500,
  find_usages: 2500,
  get_outline: 2500,
  get_call_graph: 2500,
  graph_query: 3000,
  traverse_graph: 2500,
  get_changed_symbols: 2500,
  get_coupling: 2000,
  get_pagerank: 1500,
  scan_code_smells: 2500,
  get_dead_code: 2500,
  get_untested_symbols: 2000,
  query_decisions: 2500,
  get_git_churn: 2000,
  get_component_tree: 3000,
  get_tests_for: 2000,
  get_project_map: 2000,
  get_change_impact: 3000,
};

/** Fallback for tools without a per-tool default when `auto` is active. */
export const DEFAULT_RESPONSE_TOKEN_BUDGET_FALLBACK = 4000;

export interface ContinuationRecipe {
  /** Human-readable next-step advice. */
  hint: string;
  /** Parameters that stay accepted even when `compact_schemas` is enabled. */
  params: string[];
}

/**
 * Safe continuation recipes. Every `params` entry is a declared parameter of
 * that tool that also survives `compact_schemas` (i.e. is listed in
 * `COMPACT_CORE_PARAMS`), or the tool is absent from that table so nothing is
 * stripped. Hints never suggest an `offset` page for tools that do not truly
 * paginate.
 */
export const CONTINUATION_RECIPES: Readonly<Record<string, ContinuationRecipe>> = {
  search: {
    hint: 'Raise limit (max 500) and dedupe by symbol_id, or narrow query/kind/file_pattern. Do not page with offset: search re-ranks a larger candidate pool per offset, so page 2 can overlap page 1.',
    params: ['query', 'kind', 'file_pattern', 'limit'],
  },
  find_usages: {
    hint: 'Narrow file_path/symbol_id/fqn; where limit is available raise it (max 1000) and dedupe by symbol_id + file + line.',
    params: ['symbol_id', 'fqn', 'file_path'],
  },
  get_outline: {
    hint: 'Pass detail_level: "minimal", narrow path, or request one symbol with get_symbol.',
    params: ['path', 'detail_level', 'nested'],
  },
  get_symbol: {
    hint: 'Request a smaller target (get_outline first) or use a higher response token budget; max_lines may be unavailable under compact_schemas.',
    params: ['symbol_id', 'fqn'],
  },
  get_task_context: {
    hint: 'Raise token_budget, set focus: "minimal", or narrow the task description.',
    params: ['task', 'focus', 'token_budget'],
  },
  get_feature_context: {
    hint: 'Raise token_budget or narrow the description.',
    params: ['description', 'token_budget'],
  },
  get_context_bundle: {
    hint: 'Raise token_budget or pass fewer symbol_ids.',
    params: ['symbol_id', 'symbol_ids', 'fqn', 'token_budget'],
  },
  get_call_graph: {
    hint: 'Lower depth or target a more specific symbol_id/fqn.',
    params: ['symbol_id', 'fqn', 'depth'],
  },
  traverse_graph: {
    hint: 'Raise max_depth or narrow direction; dedupe returned nodes by id.',
    params: ['start_symbol_id', 'start_file_path', 'direction', 'max_depth'],
  },
  graph_query: {
    hint: 'Narrow query/depth; where max_nodes is available raise it (max 200) and dedupe nodes by symbol_id.',
    params: ['query', 'depth'],
  },
  scan_code_smells: {
    hint: 'Raise limit (max 1000) and dedupe by file + line + category, or narrow scope/category.',
    params: ['scope', 'category', 'limit'],
  },
  get_dead_code: {
    hint: 'Narrow file_pattern; where limit is available raise it (max 500) and dedupe by symbol_id.',
    params: ['file_pattern'],
  },
  get_untested_symbols: {
    hint: 'Raise max_results (max 500) or narrow file_pattern/scope/level.',
    params: ['file_pattern', 'scope', 'level', 'max_results'],
  },
  query_decisions: {
    hint: 'Raise limit (max 100) and dedupe by id, or narrow search/type/symbol_id/file_path.',
    params: ['search', 'type', 'symbol_id', 'file_path', 'limit'],
  },
  search_text: {
    hint: 'Narrow query/file_pattern or switch grouping; where available lower context_lines or raise max_results (max 200).',
    params: ['query', 'file_pattern', 'is_regex', 'grouping'],
  },
  get_git_churn: {
    hint: 'Raise limit (max 500) and dedupe by file, or narrow file_pattern/since_days.',
    params: ['file_pattern', 'since_days', 'limit'],
  },
  get_coupling: {
    hint: 'Pass limit to keep the highest-instability rows first, or narrow the request.',
    params: ['limit'],
  },
  get_pagerank: {
    hint: 'Pass limit to keep the highest-ranked files first, or narrow the request.',
    params: ['limit'],
  },
  get_changed_symbols: {
    hint: 'Narrow the git range via since/until.',
    params: ['since', 'until'],
  },
  get_tests_for: {
    hint: 'Target a specific symbol_id/fqn; where available raise min_confidence for stricter symbol-level matches.',
    params: ['symbol_id', 'fqn', 'file_path'],
  },
  get_component_tree: {
    hint: 'Recurse from a cut child via component_path, or lower depth.',
    params: ['component_path', 'depth'],
  },
  get_change_impact: {
    hint: 'Narrow file_path/symbol_id/symbol_ids or lower depth; where available use compact + bundle for lossless paging.',
    params: ['file_path', 'symbol_id', 'symbol_ids', 'depth'],
  },
  get_project_map: {
    hint: 'Use summary_only: true for the compact project overview.',
    params: ['summary_only'],
  },
};

export const GENERIC_CONTINUATION_HINT =
  'Result was truncated. Narrow the request or raise the size/budget parameter this tool declares before re-calling.';

export interface ContinuationInfo {
  reason: 'truncated' | 'compute_budget_exceeded' | 'more_pages' | 'response_token_budget';
  hint: string;
  /** Items known to have been omitted, when the tool reports a total. */
  omitted?: number;
  /** Total known item count, when the tool reports one. */
  total?: number;
  /** Safe next-call parameters (survive compact_schemas). */
  params?: string[];
  /** Budget in tokens when `reason === 'response_token_budget'`. */
  token_budget?: number;
  /** Estimated tokens remaining in the response after budget trimming. */
  estimated_tokens?: number;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function parseBudgetValue(raw: string | undefined): number | 'auto' | 'off' | null {
  if (raw === undefined) return null;
  const trimmed = raw.trim().toLowerCase();
  if (trimmed === '' || trimmed === 'off' || trimmed === 'no' || trimmed === 'false') return 'off';
  if (trimmed === 'auto' || trimmed === 'default') return 'auto';
  const n = Number(trimmed);
  if (Number.isFinite(n) && n > 0) return Math.floor(n);
  return null;
}

/** Env var name for a tool-specific budget override. */
export function responseBudgetEnvKey(toolName: string): string {
  return `${RESPONSE_TOKEN_BUDGET_ENV}_${toolName.replace(/[^a-zA-Z0-9]+/g, '_').toUpperCase()}`;
}

/** Default budget for `auto` mode. */
export function defaultResponseTokenBudget(toolName: string): number {
  return DEFAULT_RESPONSE_TOKEN_BUDGETS[toolName] ?? DEFAULT_RESPONSE_TOKEN_BUDGET_FALLBACK;
}

/**
 * Resolve the active per-response token budget for `toolName`, or `null` when
 * enforcement is off. Per-tool env wins over the global env; an explicit
 * numeric value wins over `auto`; `off` disables even if the global var is set.
 */
export function resolveResponseTokenBudget(
  toolName: string,
  env: Record<string, string | undefined> = process.env as Record<string, string | undefined>,
): number | null {
  const perTool = parseBudgetValue(env[responseBudgetEnvKey(toolName)]);
  if (perTool === 'off') return null;
  if (typeof perTool === 'number') return perTool;
  if (perTool === 'auto') return defaultResponseTokenBudget(toolName);

  const global = parseBudgetValue(env[RESPONSE_TOKEN_BUDGET_ENV]);
  if (global === null || global === 'off') return null;
  if (typeof global === 'number') return global;
  return defaultResponseTokenBudget(toolName);
}

// ─── Marker detection & continuation ─────────────────────────────────────

interface TruncationMarker {
  reason: ContinuationInfo['reason'];
  omitted?: number;
  total?: number;
}

const ITEM_ARRAY_KEYS = [
  'items',
  'symbols',
  'references',
  'nodes',
  'findings',
  'dead_symbols',
  'dead_exports',
  'untested',
  'decisions',
  'changedSymbols',
  'results',
  'tests',
  'matches',
  'files',
] as const;

const TOTAL_KEYS = [
  'total',
  'total_dead',
  'total_untested',
  'total_matches',
  'total_results',
  'total_visited',
  'total_components',
  'total_dependents',
] as const;

function detectOmittedFromCounts(obj: Record<string, unknown>): {
  omitted?: number;
  total?: number;
} {
  for (const key of ITEM_ARRAY_KEYS) {
    const arr = obj[key];
    if (!Array.isArray(arr)) continue;
    for (const totalKey of TOTAL_KEYS) {
      const total = obj[totalKey];
      if (typeof total === 'number' && total > arr.length) {
        return { omitted: total - arr.length, total };
      }
    }
  }
  return {};
}

/**
 * Detect explicit truncation markers in a parsed response. Returns `null` for
 * ordinary complete responses — callers must not guess truncation from array
 * lengths, because several tools report `total` as the returned count.
 */
export function detectTruncationMarker(
  _toolName: string,
  obj: Record<string, unknown>,
): TruncationMarker | null {
  if (!isPlainObject(obj)) return null;

  if (obj._budget_exceeded !== undefined && obj._budget_exceeded !== null) {
    const computed = detectOmittedFromCounts(obj);
    return { reason: 'compute_budget_exceeded', ...computed };
  }

  const byFlags =
    obj.truncated_by_depth === true ||
    obj.truncated_by_nodes === true ||
    obj.truncated_by_budget === true;
  if (byFlags) {
    return { reason: 'truncated', ...detectOmittedFromCounts(obj) };
  }

  if (obj.truncated === true) {
    const computed = detectOmittedFromCounts(obj);
    return { reason: 'truncated', ...computed };
  }
  if (isPlainObject(obj.truncated)) {
    const t = obj.truncated;
    if (typeof t.returned === 'number' && typeof t.of === 'number' && t.of > t.returned) {
      return { reason: 'truncated', omitted: t.of - t.returned, total: t.of };
    }
    if (typeof t.found === 'number' && typeof t.limit === 'number' && t.found > t.limit) {
      return { reason: 'truncated', omitted: t.found - t.limit, total: t.found };
    }
    return { reason: 'truncated', ...detectOmittedFromCounts(obj) };
  }

  if (obj.has_more === true) {
    const computed = detectOmittedFromCounts(obj);
    return { reason: 'more_pages', ...computed };
  }

  if (obj.eof === false || (obj.eof === undefined && typeof obj.next_offset === 'number')) {
    // `get_change_impact` observation packs: `dependents` page + `total_dependents`.
    const deps = obj.dependents;
    let omitted: number | undefined;
    const total = obj.total_dependents;
    if (Array.isArray(deps) && typeof total === 'number' && total > deps.length) {
      omitted = total - deps.length;
    }
    return {
      reason: 'more_pages',
      ...(omitted !== undefined ? { omitted } : {}),
      ...(typeof total === 'number' ? { total } : {}),
    };
  }

  return null;
}

/** Build the continuation object for a response carrying an explicit marker. */
export function buildContinuationInfo(
  toolName: string,
  obj: Record<string, unknown>,
): ContinuationInfo | null {
  const marker = detectTruncationMarker(toolName, obj);
  if (!marker) return null;
  const recipe = CONTINUATION_RECIPES[toolName];
  const info: ContinuationInfo = {
    reason: marker.reason,
    hint: recipe?.hint ?? GENERIC_CONTINUATION_HINT,
  };
  if (marker.omitted !== undefined) info.omitted = marker.omitted;
  if (marker.total !== undefined) info.total = marker.total;
  if (recipe) info.params = [...recipe.params];
  return info;
}

/**
 * Attach `continuation` to an explicitly-truncated response in place. Never
 * overwrites an existing `continuation` (an upstream handler or a budget trim
 * may already have written one). Returns true when a field was added.
 */
export function attachMarkerContinuation(toolName: string, obj: Record<string, unknown>): boolean {
  if (!isPlainObject(obj)) return false;
  if (obj.continuation !== undefined) return false;
  const info = buildContinuationInfo(toolName, obj);
  if (!info) return false;
  obj.continuation = info;
  return true;
}

// ─── Budget enforcement ──────────────────────────────────────────────────

interface ArrayTarget {
  path: string;
  container: Record<string, unknown>;
  key: string;
  get: () => unknown[];
}

function isObjectItemArray(value: unknown): value is unknown[] {
  if (!Array.isArray(value) || value.length === 0) return false;
  // Exclude string/number arrays (anchors, edge_types_used, tags) and arrays of
  // arrays (graph_query `paths` steps). Keep arrays of records.
  return value.every((item) => item !== null && typeof item === 'object' && !Array.isArray(item));
}

function collectArrayTargets(obj: Record<string, unknown>): ArrayTarget[] {
  const targets: ArrayTarget[] = [];

  for (const key of Object.keys(obj).sort()) {
    if (key.startsWith('_')) continue;
    const value = obj[key];
    if (isObjectItemArray(value)) {
      targets.push({ path: key, container: obj, key, get: () => obj[key] as unknown[] });
    }
  }

  // get_task_context nests result arrays under `sections`.
  if (isPlainObject(obj.sections)) {
    const sections = obj.sections;
    for (const key of Object.keys(sections).sort()) {
      if (key.startsWith('_')) continue;
      const value = sections[key];
      if (isObjectItemArray(value)) {
        targets.push({
          path: `sections.${key}`,
          container: sections,
          key,
          get: () => sections[key] as unknown[],
        });
      }
    }
  }

  // Recursive tree payloads: get_component_tree (`root.children`),
  // get_call_graph (`root.calls` / `root.called_by`).
  if (isPlainObject(obj.root)) {
    const root = obj.root;
    const walk = (node: Record<string, unknown>, prefix: string, depth: number): void => {
      if (depth > 12) return;
      for (const key of ['children', 'calls', 'called_by']) {
        const value = node[key];
        if (!Array.isArray(value) || value.length === 0) continue;
        targets.push({
          path: `${prefix}.${key}`,
          container: node,
          key,
          get: () => node[key] as unknown[],
        });
        for (let i = 0; i < value.length; i++) {
          const child = value[i];
          if (isPlainObject(child)) walk(child, `${prefix}.${key}[${i}]`, depth + 1);
        }
      }
    };
    walk(root, 'root', 0);
  }

  return targets;
}

interface StringTarget {
  path: string;
  container: Record<string, unknown>;
  key: string;
  get: () => string;
  set: (next: string) => void;
}

const STRING_BUDGET_KEYS = new Set([
  'source',
  'content',
  'snippet',
  'body',
  'text',
  'message',
  'mermaid',
  'markdown',
]);

function collectStringTargets(obj: Record<string, unknown>): StringTarget[] {
  const targets: StringTarget[] = [];
  const minLen = 160;

  for (const key of Object.keys(obj).sort()) {
    if (key.startsWith('_')) continue;
    if (!STRING_BUDGET_KEYS.has(key)) continue;
    const value = obj[key];
    if (typeof value === 'string' && value.length >= minLen) {
      targets.push({
        path: key,
        container: obj,
        key,
        get: () => obj[key] as string,
        set: (next) => {
          obj[key] = next;
        },
      });
    }
  }

  for (const arrayKey of Object.keys(obj).sort()) {
    if (arrayKey.startsWith('_')) continue;
    const arr = obj[arrayKey];
    if (!isObjectItemArray(arr)) continue;
    for (const key of STRING_BUDGET_KEYS) {
      for (let i = 0; i < arr.length; i++) {
        const item = arr[i];
        if (!isPlainObject(item)) continue;
        if (typeof item[key] === 'string' && (item[key] as string).length >= minLen) {
          const container = item;
          targets.push({
            path: `${arrayKey}[${i}].${key}`,
            container,
            key,
            get: () => container[key] as string,
            set: (next) => {
              container[key] = next;
            },
          });
        }
      }
    }
  }

  return targets;
}

function estimateArrayTokens(arr: unknown[]): number {
  let total = 0;
  for (const item of arr) {
    try {
      total += estimateTokensUpperBound(JSON.stringify(item) ?? '');
    } catch {
      total += 1;
    }
  }
  return total;
}

/** Largest prefix length `k` of `str` whose upper-bound estimate is ≤ `target`. */
function longestPrefixWithinTokens(str: string, target: number): number {
  if (target <= 0) return 0;
  if (estimateTokensUpperBound(str) <= target) return str.length;
  let lo = 0;
  let hi = str.length;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (estimateTokensUpperBound(str.slice(0, mid)) <= target) lo = mid;
    else hi = mid - 1;
  }
  // Never split a surrogate pair.
  if (lo > 0 && lo < str.length) {
    const code = str.charCodeAt(lo - 1);
    if (code >= 0xd800 && code <= 0xdbff) lo -= 1;
  }
  return lo;
}

export interface TruncatedArrayReport {
  path: string;
  before: number;
  after: number;
}

export interface TruncatedStringReport {
  path: string;
  before_chars: number;
  after_chars: number;
}

export interface BudgetEnforcementResult {
  trimmed: boolean;
  before_tokens: number;
  after_tokens: number;
  budget: number;
  omitted_items: number;
  returned_items: number;
  arrays: TruncatedArrayReport[];
  strings: TruncatedStringReport[];
  continuation: ContinuationInfo | null;
  warning: string | null;
}

const TRUNCATION_SUFFIX = '\n// ... truncated (response token budget)';
const MAX_TRIM_PASSES = 64;

/**
 * Enforce a token budget on a parsed JSON response in place.
 *
 * The budget is measured with the conservative calibrated estimator. Items are
 * removed from the tail of the largest result arrays first (so the front of
 * every list — the most relevant entries — is kept, preserving prefix
 * stability), then oversized source/content strings are shortened if the
 * payload is still over. `_`-prefixed metadata keys, identity fields of kept
 * items, and arrays of strings/numbers are never touched.
 */
export function enforceResponseBudget(
  obj: Record<string, unknown>,
  options: { tool: string; budget: number; originalParams?: Record<string, unknown> },
): BudgetEnforcementResult {
  const { tool, budget } = options;
  const before = estimateJsonTokens(obj, 'conservative');
  const emptyResult: BudgetEnforcementResult = {
    trimmed: false,
    before_tokens: before,
    after_tokens: before,
    budget,
    omitted_items: 0,
    returned_items: 0,
    arrays: [],
    strings: [],
    continuation: null,
    warning: null,
  };
  if (!isPlainObject(obj) || before <= budget) return emptyResult;

  // Reserve room for the metadata we are about to attach (truncated +
  // continuation object + the `_warnings` string appended by the gate).
  const reserve = Math.min(320, Math.max(140, Math.round(budget * 0.2)));
  const targetBudget = Math.max(1, budget - reserve);

  const arrays = collectArrayTargets(obj);
  const originalTotals = arrays.map((t) => t.get().length);
  const arraysReport: TruncatedArrayReport[] = [];
  const stringsReport: TruncatedStringReport[] = [];

  for (let pass = 0; pass < MAX_TRIM_PASSES; pass++) {
    const current = estimateJsonTokens(obj, 'conservative');
    if (current <= targetBudget) break;

    // Pick the array contributing the most tokens that still has items.
    let bestIndex = -1;
    let bestTokens = 0;
    for (let i = 0; i < arrays.length; i++) {
      const arr = arrays[i].get();
      if (arr.length === 0) continue;
      const tokens = estimateArrayTokens(arr);
      if (tokens > bestTokens || bestIndex === -1) {
        bestTokens = tokens;
        bestIndex = i;
      }
    }

    if (bestIndex >= 0) {
      const target = arrays[bestIndex];
      const arr = target.get();
      const overage = current - targetBudget;
      // Cheap tail-drop estimate: sum serialized item token costs from the end.
      const itemTokens = arr.map((item) => {
        try {
          return estimateTokensUpperBound(JSON.stringify(item) ?? '') + 1;
        } catch {
          return 1;
        }
      });
      let removedTokens = 0;
      let keep = arr.length;
      while (keep > 0 && removedTokens < overage) {
        keep--;
        removedTokens += itemTokens[keep];
      }
      if (keep === arr.length) keep = arr.length - 1; // guarantee progress
      const kept = arr.slice(0, keep);
      target.container[target.key] = kept;
      const existing = arraysReport.find((r) => r.path === target.path);
      const originalLength = originalTotals[bestIndex];
      const reportEntry = existing ?? { path: target.path, before: originalLength, after: keep };
      if (!existing) arraysReport.push(reportEntry);
      // If the per-item token estimate was too optimistic, drop further until
      // the real serialized estimate fits (or the array is empty).
      let nextKeep = keep;
      while (nextKeep > 0 && estimateJsonTokens(obj, 'conservative') > targetBudget) {
        nextKeep = Math.max(0, nextKeep - Math.max(1, Math.ceil(nextKeep * 0.2)));
        target.container[target.key] = arr.slice(0, nextKeep);
      }
      reportEntry.after = nextKeep;
      continue;
    }

    // No trimmable array left (or none existed): shorten the largest oversized
    // source/content string as a last resort.
    const stringTargets = collectStringTargets(obj);
    if (stringTargets.length === 0) break;
    let chosen: StringTarget | null = null;
    let chosenTokens = 0;
    for (const s of stringTargets) {
      const tokens = estimateTokensUpperBound(s.get());
      if (tokens > chosenTokens) {
        chosen = s;
        chosenTokens = tokens;
      }
    }
    if (!chosen) break;
    const str = chosen.get();
    const overage = current - targetBudget;
    const suffixTokens = estimateTokensUpperBound(TRUNCATION_SUFFIX);
    const targetStrTokens = Math.max(0, chosenTokens - overage - suffixTokens);
    let k = longestPrefixWithinTokens(str, targetStrTokens);
    if (k >= str.length) k = Math.max(0, str.length - 1);
    const next = k > 0 ? str.slice(0, k) + TRUNCATION_SUFFIX : TRUNCATION_SUFFIX.trimStart();
    chosen.set(next);
    const existingString = stringsReport.find((r) => r.path === chosen.path);
    if (existingString) {
      existingString.after_chars = next.length;
    } else {
      stringsReport.push({ path: chosen.path, before_chars: str.length, after_chars: next.length });
    }
  }

  const after = estimateJsonTokens(obj, 'conservative');
  const trimmed = arraysReport.length > 0 || stringsReport.length > 0;
  const omittedItems = arraysReport.reduce((sum, r) => sum + (r.before - r.after), 0);
  const returnedItems = arraysReport.reduce((sum, r) => sum + r.after, 0);

  const recipe = CONTINUATION_RECIPES[tool];
  const hint = recipe?.hint ?? GENERIC_CONTINUATION_HINT;
  const continuation: ContinuationInfo = {
    reason: 'response_token_budget',
    token_budget: budget,
    estimated_tokens: after,
    hint,
    ...(recipe ? { params: [...recipe.params] } : {}),
    ...(omittedItems > 0 ? { omitted: omittedItems } : {}),
  };

  if (trimmed) {
    // A complete payload has `truncated: false` (get_feature_context,
    // get_task_context, get_context_bundle, ...); budget trimming makes it
    // true. Object-form markers like find_usages' `{ returned, of }` stay
    // objects, but a stale `returned` count must reflect the trimmed array.
    if (obj.truncated === undefined || obj.truncated === false) {
      obj.truncated = true;
    } else if (isPlainObject(obj.truncated) && typeof obj.truncated.returned === 'number') {
      const references = obj.references;
      obj.truncated.returned = Array.isArray(references)
        ? references.length
        : Math.max(0, obj.truncated.returned - omittedItems);
    }
    const existing = obj.continuation;
    if (existing === undefined) {
      obj.continuation = continuation;
    } else if (isPlainObject(existing)) {
      existing.reason ??= continuation.reason;
      existing.token_budget ??= continuation.token_budget;
      existing.estimated_tokens ??= continuation.estimated_tokens;
      existing.hint ??= continuation.hint;
      if (continuation.params && existing.params === undefined)
        existing.params = continuation.params;
      if (continuation.omitted !== undefined) {
        existing.omitted = Math.max(
          typeof existing.omitted === 'number' ? existing.omitted : 0,
          continuation.omitted,
        );
      }
    }
  }

  const warning = trimmed
    ? `Response trimmed to fit TRACE_MCP_RESPONSE_TOKEN_BUDGET=${budget} (est. ${before} → ${after} tokens${
        omittedItems > 0 ? `, omitted ${omittedItems} item(s)` : ''
      }). ${hint}`
    : `Response is est. ${before} tokens, over TRACE_MCP_RESPONSE_TOKEN_BUDGET=${budget}, but has no trimmable list or oversized text field. ${hint}`;

  return {
    trimmed,
    before_tokens: before,
    after_tokens: after,
    budget,
    omitted_items: omittedItems,
    returned_items: returnedItems,
    arrays: arraysReport,
    strings: stringsReport,
    continuation: trimmed ? continuation : null,
    warning,
  };
}
