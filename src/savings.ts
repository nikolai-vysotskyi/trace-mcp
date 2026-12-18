/**
 * Token savings tracker — session + persistent cumulative stats.
 *
 * Session stats track per-tool call counts and estimated token savings.
 * Persistent stats accumulate across sessions in ~/.trace-mcp/savings.json.
 *
 * Token estimation: we estimate how many tokens a raw Read/Grep would cost
 * vs the compact response trace-mcp returns. The ratio depends on the tool.
 */

import fs from 'node:fs';
import path from 'node:path';
import { ensureGlobalDirs, TRACE_MCP_HOME } from './global.js';
import { logger } from './logger.js';
import { atomicWriteJson } from './utils/atomic-write.js';

export const SAVINGS_PATH = path.join(TRACE_MCP_HOME, 'savings.json');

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
 * The raw baseline a call is scored against: what the same question would have
 * cost without trace-mcp. Zero when there was no such question.
 */
export function rawCostFor(toolName: string): number {
  if (NO_BASELINE_TOOLS.has(toolName)) return 0;
  return RAW_COST_ESTIMATES[toolName] ?? DEFAULT_RAW_COST;
}

/** Estimated compression ratio (trace-mcp response tokens / raw tokens) */
const COMPRESSION_RATIO = 0.15;

export interface ToolCallRecord {
  calls: number;
  tokens_saved: number;
  raw_tokens: number;
}

/**
 * Latency stats for a tool, computed on demand from a bounded ring buffer of
 * recent durations. Bounded so a long-running session doesn't grow without limit.
 */
export interface ToolLatencyStats {
  p50: number;
  p95: number;
  max: number;
  count: number;
  errors: number;
  error_rate: number;
  /** Window size — number of most-recent calls actually retained. */
  window: number;
}

/** Max retained durations per tool. p95 stays meaningful at this size. */
const LATENCY_WINDOW = 200;

export interface ToolLatencyState {
  /** Bounded ring of recent durations in ms. */
  durations: number[];
  /** Total calls (incl. those rolled out of the ring). */
  totalCalls: number;
  /** Total errors (incl. those rolled out of the ring). */
  totalErrors: number;
}

/**
 * The subset of activity scored against a real response-token count.
 *
 * {@link SavingsTracker.recordCall} has to run before the tool does, so it books
 * `rawCost x COMPRESSION_RATIO` — the `calls x constant` arithmetic TRA-880
 * disproved. Only {@link SavingsTracker.recordActualTokens} /
 * {@link SavingsTracker.recordFailedCall} replace that guess with a measurement.
 * This block counts only what went through them, so a number shown to a user
 * can be sourced to measurement and never to the guess or to any total carried
 * over from a store written before the correction landed.
 */
export interface MeasuredSavings {
  calls: number;
  tokens_saved: number;
  raw_tokens: number;
  actual_tokens: number;
}

export function emptyMeasured(): MeasuredSavings {
  return { calls: 0, tokens_saved: 0, raw_tokens: 0, actual_tokens: 0 };
}

/**
 * Per-day measured slices, keyed by UTC date (`YYYY-MM-DD`) — the time series
 * behind the Usage Savings periods (last 7/30/90 days) and its chart.
 *
 * The aggregate {@link MeasuredSavings} block stays authoritative for the
 * all-time figure: stores written before daily tracking have no buckets, and
 * their aggregate is never redistributed across days it may not belong to.
 * Buckets are written only from measured corrections
 * ({@link SavingsTracker.recordActualTokens} / `recordFailedCall`), so a day
 * here is measured exactly like the aggregate is.
 */
export type MeasuredDaily = Record<string, MeasuredSavings>;

/** How far back daily buckets are kept. ~13 months covers a 90-day window with room to spare. */
export const MEASURED_DAILY_RETENTION_DAYS = 400;

/** UTC day key for a date — the bucket key shape in {@link MeasuredDaily}. */
export function measuredDayKey(date: Date = new Date()): string {
  return date.toISOString().slice(0, 10);
}

function measuredDailyEqual(a: MeasuredDaily, b: MeasuredDaily): boolean {
  const aKeys = Object.keys(a);
  if (aKeys.length !== Object.keys(b).length) return false;
  for (const day of aKeys) {
    const x = a[day];
    const y = b[day];
    if (!y) return false;
    if (
      x.calls !== y.calls ||
      x.tokens_saved !== y.tokens_saved ||
      x.raw_tokens !== y.raw_tokens ||
      x.actual_tokens !== y.actual_tokens
    ) {
      return false;
    }
  }
  return true;
}

function cloneMeasuredDaily(daily: MeasuredDaily): MeasuredDaily {
  const out: MeasuredDaily = {};
  for (const [day, rec] of Object.entries(daily)) out[day] = { ...rec };
  return out;
}

export interface SessionStats {
  started_at: string;
  total_calls: number;
  total_tokens_saved: number;
  total_raw_tokens: number;
  total_actual_tokens: number;
  /** Measured-only slice of the above — the only half fit to show a user. */
  measured: MeasuredSavings;
  /** The measured slice split by UTC day — feeds the Usage Savings periods/chart. */
  measured_daily: MeasuredDaily;
  per_tool: Record<string, ToolCallRecord>;
}

export interface PersistentSavings {
  version: 1;
  total_tokens_saved: number;
  total_raw_tokens: number;
  total_calls: number;
  sessions: number;
  first_session: string;
  last_session: string;
  /**
   * Absent in stores written before TRA-1091. Absent means "none of these
   * totals were measured", not zero savings — user-facing surfaces say so
   * rather than printing a 0.
   */
  measured?: MeasuredSavings;
  /**
   * Measured slice per UTC day, absent in stores written before daily
   * tracking started. Absent means "periods before this update are unknown",
   * not zero — the all-time aggregate above still stands.
   */
  measured_daily?: MeasuredDaily;
  per_project: Record<
    string,
    {
      tokens_saved: number;
      calls: number;
      last_used: string;
    }
  >;
  per_tool: Record<
    string,
    {
      calls: number;
      tokens_saved: number;
    }
  >;
}

/** Minimal sink interface — kept anemic so {@link SavingsTracker} doesn't pull in better-sqlite3
 *  for tests and callers that don't enable telemetry persistence. */
export interface LatencySink {
  recordCall(toolName: string, durationMs: number, isError: boolean, ts?: number): void;
}

export class SavingsTracker {
  private session: SessionStats;
  private projectRoot: string;
  /**
   * What {@link flush} has already written. Flushing is a delta, not a
   * one-shot: a daemon session can run for days, and a savings figure that
   * only reaches disk at shutdown is a figure `trace savings` and the desktop
   * app read stale (TRA-1091). Repeated flushes are safe and idempotent when
   * nothing changed.
   */
  private flushed = {
    calls: 0,
    tokens_saved: 0,
    raw_tokens: 0,
    measured: emptyMeasured(),
    measuredDaily: {} as MeasuredDaily,
    sessionCounted: false,
  };
  /** Per-tool latency state. Kept separate from per_tool savings so tokens-related logic
   *  doesn't have to deal with timing concerns. */
  private latency: Record<string, ToolLatencyState> = {};
  /** Optional persistent sink for cross-session analysis. Only attached when telemetry is on. */
  private sink: LatencySink | null = null;
  /** Per-tool counterpart of {@link flushed}. */
  private flushedPerTool: Record<string, { calls: number; tokens_saved: number }> = {};

  constructor(projectRoot: string, sink: LatencySink | null = null) {
    this.projectRoot = projectRoot;
    this.sink = sink;
    this.session = {
      started_at: new Date().toISOString(),
      total_calls: 0,
      total_tokens_saved: 0,
      total_raw_tokens: 0,
      total_actual_tokens: 0,
      measured: emptyMeasured(),
      measured_daily: {},
      per_tool: {},
    };
  }

  /**
   * Correct a just-recorded call with the actual token cost of its response.
   *
   * {@link recordCall} has to run before the tool does — budget clamping and
   * dedup both read the session totals first — so it scores the call against
   * {@link COMPRESSION_RATIO}, a guess. This replaces that guess with the
   * measured response size once it exists. Without it every "tokens saved"
   * number is `calls x constant` and carries no measurement (TRA-880: the guess
   * is 2.5-10x off on the tools that dominate real call volume, and four of the
   * twelve busiest return MORE tokens than their assumed raw baseline).
   */
  recordActualTokens(toolName: string, actualTokens: number): void {
    this.correctCall(toolName, actualTokens, false);
  }

  /**
   * Correct a just-recorded call that failed. A call that returned an error
   * delivered no context, so it saved nothing — whatever its error text cost.
   * Without this an error response is scored against the length of its own
   * message and books near-100% savings, which is more than a successful call
   * gets.
   */
  recordFailedCall(toolName: string, actualTokens = 0): void {
    this.correctCall(toolName, actualTokens, true);
  }

  private correctCall(toolName: string, actualTokens: number, failed: boolean): void {
    const rec = this.session.per_tool[toolName];
    if (!rec || !Number.isFinite(actualTokens) || actualTokens < 0) return;
    const rawCost = rawCostFor(toolName);
    const assumed = Math.round(rawCost * COMPRESSION_RATIO);
    const saved = failed ? 0 : Math.max(0, rawCost - actualTokens);
    const deltaSaved = saved - Math.max(0, rawCost - assumed);
    this.session.total_actual_tokens += actualTokens - assumed;
    this.session.total_tokens_saved += deltaSaved;
    rec.tokens_saved += deltaSaved;

    const m = this.session.measured;
    m.calls += 1;
    m.raw_tokens += rawCost;
    m.tokens_saved += saved;
    m.actual_tokens += actualTokens;

    const day = (this.session.measured_daily[measuredDayKey()] ??= emptyMeasured());
    day.calls += 1;
    day.raw_tokens += rawCost;
    day.tokens_saved += saved;
    day.actual_tokens += actualTokens;
  }

  /** Record a tool call with an optional actual response token count */
  recordCall(toolName: string, actualTokens?: number): void {
    const rawCost = rawCostFor(toolName);
    const actual = actualTokens ?? Math.round(rawCost * COMPRESSION_RATIO);
    const saved = Math.max(0, rawCost - actual);

    this.session.total_calls++;
    this.session.total_raw_tokens += rawCost;
    this.session.total_actual_tokens += actual;
    this.session.total_tokens_saved += saved;

    const rec = (this.session.per_tool[toolName] ??= { calls: 0, tokens_saved: 0, raw_tokens: 0 });
    rec.calls++;
    rec.tokens_saved += saved;
    rec.raw_tokens += rawCost;
  }

  /**
   * Record the latency (wall-clock ms) and outcome of a tool call.
   * Independent from {@link recordCall} so callers can record one without the other
   * (e.g. an early validation failure doesn't have a meaningful token cost).
   */
  recordLatency(toolName: string, durationMs: number, isError = false): void {
    const state = (this.latency[toolName] ??= { durations: [], totalCalls: 0, totalErrors: 0 });
    state.totalCalls += 1;
    if (isError) state.totalErrors += 1;
    if (Number.isFinite(durationMs) && durationMs >= 0) {
      state.durations.push(durationMs);
      if (state.durations.length > LATENCY_WINDOW) {
        state.durations.shift();
      }
    }
    if (this.sink) {
      this.sink.recordCall(toolName, durationMs, isError);
    }
  }

  /** Get latency stats for a single tool, or null if no calls have been recorded. */
  getLatencyStats(toolName: string): ToolLatencyStats | null {
    const state = this.latency[toolName];
    if (!state || state.totalCalls === 0) return null;
    return computeLatencyStats(state);
  }

  /** Get latency stats for every tool with at least one recorded call. */
  getLatencyPerTool(): Record<string, ToolLatencyStats> {
    const out: Record<string, ToolLatencyStats> = {};
    for (const [tool, state] of Object.entries(this.latency)) {
      if (state.totalCalls > 0) out[tool] = computeLatencyStats(state);
    }
    return out;
  }

  /** Get current session stats */
  getSessionStats(): SessionStats & {
    reduction_pct: number;
    latency_per_tool: Record<string, ToolLatencyStats>;
  } {
    const reduction =
      this.session.total_raw_tokens > 0
        ? Math.round((this.session.total_tokens_saved / this.session.total_raw_tokens) * 100)
        : 0;
    return {
      ...this.session,
      reduction_pct: reduction,
      latency_per_tool: this.getLatencyPerTool(),
    };
  }

  /**
   * Get combined session + cumulative stats.
   *
   * The per-day chart history (`measured_daily` on both halves) is stripped:
   * this envelope is serialized into MCP tool responses, and up to ~400 days
   * of buckets would spend agent context on a chart nobody asked for. The
   * app's Usage Savings chart reads the series from `GET /api/savings`
   * (`buildSavingsReport` with `includeDaily`) instead.
   */
  getFullStats(): {
    session: Omit<SessionStats, 'measured_daily'> & { reduction_pct: number };
    cumulative: Omit<PersistentSavings, 'measured_daily'> | null;
  } {
    const { measured_daily: _sessionDaily, ...session } = this.getSessionStats();
    void _sessionDaily;
    const loaded = loadPersistentSavings();
    const cumulative = loaded
      ? (({ measured_daily: _cumulativeDaily, ...rest }) => {
          void _cumulativeDaily;
          return rest;
        })(loaded)
      : null;
    return { session, cumulative };
  }

  /**
   * Write everything recorded since the last flush to the persistent file.
   * Safe to call repeatedly (periodically and again on shutdown) — each call
   * writes only the delta, and the session counter increments once.
   */
  flush(): void {
    const f = this.flushed;
    const deltaCalls = this.session.total_calls - f.calls;
    // The measured block has to be part of this test, not just calls and saved
    // tokens: for a NO_BASELINE tool `correctCall` moves neither of those (both
    // sides of `deltaSaved` are zero when rawCost is), so a correction landing
    // in a later window than its `recordCall` would be dropped by an early
    // return and never reach disk.
    if (
      deltaCalls === 0 &&
      this.session.total_tokens_saved === f.tokens_saved &&
      this.session.measured.calls === f.measured.calls &&
      this.session.measured.actual_tokens === f.measured.actual_tokens &&
      measuredDailyEqual(this.session.measured_daily, f.measuredDaily)
    ) {
      return;
    }

    try {
      ensureGlobalDirs();
      const existing = loadPersistentSavings();
      const now = new Date().toISOString();

      const merged: PersistentSavings = existing ?? {
        version: 1,
        total_tokens_saved: 0,
        total_raw_tokens: 0,
        total_calls: 0,
        sessions: 0,
        first_session: now,
        last_session: now,
        per_project: {},
        per_tool: {},
      };

      merged.total_tokens_saved += this.session.total_tokens_saved - f.tokens_saved;
      merged.total_raw_tokens += this.session.total_raw_tokens - f.raw_tokens;
      merged.total_calls += deltaCalls;
      if (!f.sessionCounted) merged.sessions++;
      merged.last_session = now;

      const mm = (merged.measured ??= emptyMeasured());
      mm.calls += this.session.measured.calls - f.measured.calls;
      mm.raw_tokens += this.session.measured.raw_tokens - f.measured.raw_tokens;
      mm.tokens_saved += this.session.measured.tokens_saved - f.measured.tokens_saved;
      mm.actual_tokens += this.session.measured.actual_tokens - f.measured.actual_tokens;

      // Per-day measured buckets: same delta discipline as the aggregate,
      // pruned to the retention window so savings.json stays bounded.
      const md = (merged.measured_daily ??= {});
      for (const [day, rec] of Object.entries(this.session.measured_daily)) {
        const prev = f.measuredDaily[day] ?? emptyMeasured();
        const cur = (md[day] ??= emptyMeasured());
        cur.calls += rec.calls - prev.calls;
        cur.raw_tokens += rec.raw_tokens - prev.raw_tokens;
        cur.tokens_saved += rec.tokens_saved - prev.tokens_saved;
        cur.actual_tokens += rec.actual_tokens - prev.actual_tokens;
      }
      const cutoff = measuredDayKey(
        new Date(Date.now() - MEASURED_DAILY_RETENTION_DAYS * 86_400_000),
      );
      for (const day of Object.keys(md)) {
        if (day < cutoff) delete md[day];
      }

      // Per-project
      const projKey = this.projectRoot;
      const proj = (merged.per_project[projKey] ??= { tokens_saved: 0, calls: 0, last_used: now });
      proj.tokens_saved += this.session.total_tokens_saved - f.tokens_saved;
      proj.calls += deltaCalls;
      proj.last_used = now;

      // Per-tool: same delta discipline, tracked in `flushedPerTool`.
      for (const [tool, rec] of Object.entries(this.session.per_tool)) {
        const prev = this.flushedPerTool[tool] ?? { calls: 0, tokens_saved: 0 };
        const t = (merged.per_tool[tool] ??= { calls: 0, tokens_saved: 0 });
        t.calls += rec.calls - prev.calls;
        t.tokens_saved += rec.tokens_saved - prev.tokens_saved;
        this.flushedPerTool[tool] = { calls: rec.calls, tokens_saved: rec.tokens_saved };
      }

      // Read-merge-write against a file other trace-mcp processes also write.
      // Flushing every 60s instead of once at shutdown widens the window in
      // which two stdio servers can lose each other's update. Left as is: the
      // cost of a lost window is a slightly low figure on a screen, and the
      // alternative is a lock file on the hot path of every session.
      savePersistentSavings(merged);
      this.flushed = {
        calls: this.session.total_calls,
        tokens_saved: this.session.total_tokens_saved,
        raw_tokens: this.session.total_raw_tokens,
        measured: { ...this.session.measured },
        measuredDaily: cloneMeasuredDaily(this.session.measured_daily),
        sessionCounted: true,
      };
      logger.debug(
        { calls: this.session.total_calls, saved: this.session.total_tokens_saved },
        'Session savings flushed',
      );
    } catch (e) {
      logger.warn({ error: e }, 'Failed to flush savings to disk');
    }
  }
}

/** Load persistent savings from disk. Returns null if none. */
export function loadPersistentSavings(): PersistentSavings | null {
  try {
    if (!fs.existsSync(SAVINGS_PATH)) return null;
    const raw = JSON.parse(fs.readFileSync(SAVINGS_PATH, 'utf-8'));
    if (raw.version !== 1) return null;
    return raw as PersistentSavings;
  } catch {
    return null;
  }
}

function savePersistentSavings(data: PersistentSavings): void {
  atomicWriteJson(SAVINGS_PATH, data);
}

/**
 * Compute p50/p95/max from a duration ring. Sorts a copy so the live ring isn't
 * disturbed; ring is bounded so the sort is cheap.
 */
function computeLatencyStats(state: ToolLatencyState): ToolLatencyStats {
  const durations = state.durations;
  if (durations.length === 0) {
    return {
      p50: 0,
      p95: 0,
      max: 0,
      count: state.totalCalls,
      errors: state.totalErrors,
      error_rate: state.totalCalls > 0 ? state.totalErrors / state.totalCalls : 0,
      window: 0,
    };
  }
  const sorted = [...durations].sort((a, b) => a - b);
  return {
    p50: percentile(sorted, 0.5),
    p95: percentile(sorted, 0.95),
    max: sorted[sorted.length - 1] ?? 0,
    count: state.totalCalls,
    errors: state.totalErrors,
    error_rate: state.totalCalls > 0 ? state.totalErrors / state.totalCalls : 0,
    window: durations.length,
  };
}

/** Linear-interp percentile; expects `sorted` ascending and non-empty. */
function percentile(sorted: number[], q: number): number {
  if (sorted.length === 1) return sorted[0] ?? 0;
  const idx = q * (sorted.length - 1);
  const lo = Math.floor(idx);
  const hi = Math.ceil(idx);
  if (lo === hi) return sorted[lo] ?? 0;
  const frac = idx - lo;
  return (sorted[lo] ?? 0) * (1 - frac) + (sorted[hi] ?? 0) * frac;
}
