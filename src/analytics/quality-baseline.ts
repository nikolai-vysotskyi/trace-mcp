/**
 * Baseline cost table shared by the savings tracker and the quality ledger.
 *
 * Every savings figure is "what a naive file read / grep would have cost minus
 * what trace-mcp returned". This module owns that left-hand side so the live
 * `SavingsTracker` and the analytics quality ledger cannot drift apart.
 *
 * The table is still hand-written and unvalidated (TRA-880); the quality ledger
 * names it as the baseline in its reports rather than hiding it.
 */

/**
 * Estimated raw-token cost for common operations (what you'd pay without trace-mcp).
 *
 * Exported because it is the *baseline* half of every savings figure we publish:
 * `scripts/gen-response-tokens-data.ts` weights it by real call volume to
 * generate `docs/_data/response_tokens.json`. It is still hand-written and
 * unvalidated (TRA-880), which is exactly why the published figure has to name
 * it rather than hide it.
 */
export const RAW_COST_ESTIMATES: Record<string, number> = {
  get_symbol: 800,
  search: 600,
  search_text: 3000,
  get_outline: 1200,
  get_change_impact: 2000,
  get_feature_context: 4000,
  get_task_context: 8000,
  get_context_bundle: 6000,
  get_call_graph: 1500,
  find_usages: 1000,
  get_tests_for: 800,
  get_request_flow: 1200,
  get_component_tree: 2000,
  get_model_context: 1000,
  get_event_graph: 800,
  get_project_map: 1500,
  suggest_queries: 400,
  get_related_symbols: 600,
  get_dead_code: 1200,
  get_complexity_report: 800,
  get_coupling: 600,
  get_circular_imports: 500,
  graph_query: 2000,
  predict_bugs: 1000,
  get_tech_debt: 1200,
  assess_change_risk: 800,
  get_project_health: 3000,
  self_audit: 2000,
};

/** Default raw cost for tools not in the map */
export const DEFAULT_RAW_COST = 500;

/**
 * Tools with no counterfactual: nothing an agent could have run instead.
 *
 * Every savings figure is "what a Read/Grep would have cost minus what we
 * returned". For a mutation or a notification that subtraction has no left-hand
 * side — there is no Read that reindexes a file, records a decision or renames a
 * symbol — so {@link DEFAULT_RAW_COST} was crediting a baseline that never
 * existed. On the measurement machine that was 1 734 calls (`register_edit`
 * alone is the 4th busiest tool there) booking ~736k invented tokens (TRA-945).
 *
 * These still cost the agent real response tokens; they are counted on the
 * spend side and credited zero on the savings side.
 */
export const NO_BASELINE_TOOLS: ReadonlySet<string> = new Set([
  // Index and cache mutations
  'register_edit',
  'reindex',
  'embed_repo',
  'repair_index',
  'refresh_co_changes',
  'index_sessions',
  'mine_sessions',
  'build_corpus',
  'delete_corpus',
  'build_decision_clusters',
  'snapshot_graph',
  'detect_communities',
  'subproject_add_repo',
  'subproject_sync',
  // Source mutations
  'apply_move',
  'apply_rename',
  'apply_codemod',
  'change_signature',
  'remove_dead_code',
  'extract_function',
  'generate_docs',
  // Decision-store and ranking writes
  'add_decision',
  'remember_decision',
  'invalidate_decision',
  'consolidate_decisions',
  'tune_decision_weights',
  'tune_weights',
  'approve_decision',
  'reject_decision',
  'pin',
  'unpin',
  // Session-state writes
  'trace_state_init',
  'trace_state_patch',
  'trace_state_add_dead_end',
  'trace_state_checkpoint',
  'trace_state_rollback',
  // Startup-audit writes: disable MCP servers, move skill directories, restore
  // backups. Nothing a Read could have done.
  'apply_startup_recommendations',
  'rollback_startup_recommendations',
  // Session meta-tools (TRA-1162). They report on the session itself or change
  // its tool surface; there is no file an agent could have read instead, so the
  // subtraction has no left-hand side — same reasoning as the mutations above.
  // They started being counted when the gate stopped skipping them, and without
  // this each one would have booked DEFAULT_RAW_COST per call on first sight.
  // `batch` is deliberately absent: it is never scored as itself, only through
  // the sub-calls it dispatches.
  'load_tools',
  'plan_turn',
  'get_preset_info',
  'get_session_stats',
  'get_session_analytics',
  'get_optimization_report',
  'get_coverage_report',
  'get_real_savings',
  'get_usage_trends',
]);

/**
 * All known `tool_server` spellings that identify a call as trace-mcp's own
 * MCP tool, keyed from `mcp__<server>__<tool>` (see parseToolName in
 * log-parser.ts). `trace` is the current key after the trace-mcp -> trace
 * rename (TRA-611); `trace-mcp` / `trace_mcp` are the pre-rename legacy
 * keys. Historical session logs recorded before the rename -- and clients
 * that haven't migrated yet -- still carry the legacy spellings, so all
 * three must keep resolving to "ours" for analytics (get_optimization_report,
 * get_real_savings, quality ledger) to stay correct across the migration.
 */
export const TRACE_TOOL_SERVERS: ReadonlySet<string> = new Set(['trace', 'trace-mcp', 'trace_mcp']);

/** True when `server` (a ToolCallRow.tool_server value) identifies a trace-mcp tool call. */
export function isTraceToolServer(server: string): boolean {
  return TRACE_TOOL_SERVERS.has(server);
}

/**
 * The raw baseline a call is scored against: what the same question would have
 * cost without trace-mcp. Zero when there was no such question.
 */
export function rawCostFor(toolName: string): number {
  if (NO_BASELINE_TOOLS.has(toolName)) return 0;
  return RAW_COST_ESTIMATES[toolName] ?? DEFAULT_RAW_COST;
}
