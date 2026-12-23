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
import {
  DEFAULT_RAW_COST,
  NO_BASELINE_TOOLS,
  RAW_COST_ESTIMATES,
  rawCostFor,
} from './analytics/quality-baseline.js';
import {
  CONFIDENCE_OUTCOMES,
  EVIDENCE_OUTCOMES,
  FRESHNESS_OUTCOMES,
  aggregateQualityEvents,
  buildQualityLedgerReport,
  buildQualityReceipt,
  makeQualityCallEvent,
  type ConfidenceOutcome,
  type EvidenceOutcome,
  type FreshnessOutcome,
  type QualityCallEvent,
  type QualityLedgerEntry,
  type QualityLedgerReport,
  type QualityReceipt,
  type QualityReceiptOptions,
  type QualityReportOptions,
} from './analytics/quality-ledger.js';
import { ensureGlobalDirs, TRACE_MCP_HOME, projectHash } from './global.js';
import { logger } from './logger.js';
import { resolveClientAttribution, type QualityClient } from './session/client-attribution.js';
import { atomicWriteJson } from './utils/atomic-write.js';

export { DEFAULT_RAW_COST, NO_BASELINE_TOOLS, RAW_COST_ESTIMATES, rawCostFor };
export type {
  ConfidenceOutcome,
  EvidenceOutcome,
  FreshnessOutcome,
  QualityCallEvent,
  QualityLedgerEntry,
  QualityLedgerReport,
  QualityReceipt,
  QualityReceiptOptions,
  QualityReportOptions,
} from './analytics/quality-ledger.js';
export type { QualityClient } from './session/client-attribution.js';

export const SAVINGS_PATH = path.join(TRACE_MCP_HOME, 'savings.json');

/** Estimated compression ratio (trace-mcp response tokens / raw tokens) */
const COMPRESSION_RATIO = 0.15;

/** Max retained finalized quality events per tracker; oldest are dropped. */
export const MAX_QUALITY_EVENTS = 5000;

/** Per-tool cap on retained pending (not yet corrected) quality calls. */
const MAX_PENDING_PER_TOOL = 5000;

/** Cap on remembered call fingerprints used only for retry detection. */
const MAX_FINGERPRINTS = 5000;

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

/**
 * Optional per-call quality metadata. Every field is optional and additive:
 * omitting `meta` entirely keeps the pre-ledger behaviour and stats intact.
 *
 * `fingerprint` must be an opaque hash of the call parameters if supplied at
 * all — raw params are never accepted or stored. It is used only to detect a
 * repeated call (a retry) and is not carried into ledger entries, reports or
 * receipts.
 */
export interface SavingsQualityMeta {
  sessionId?: string;
  projectId?: string;
  client?: string;
  model?: string;
  /** Opaque hash only, never raw params. */
  fingerprint?: string;
  evidence?: EvidenceOutcome;
  confidence?: ConfidenceOutcome;
  freshness?: FreshnessOutcome;
  retry?: boolean;
}

/** Tracker-level quality defaults, supplied as the third constructor argument. */
export interface SavingsQualityDefaults {
  client?: string;
  sessionId?: string;
  model?: string;
  projectId?: string;
  /** Defaults to `process.env`; pass `{}` to disable env-based attribution. */
  env?: NodeJS.ProcessEnv;
}

export type SavingsQualityOptions = SavingsQualityDefaults;
export type SavingsTrackerQualityOptions = SavingsQualityDefaults;

/** A `recordCall` whose actual token count has not been corrected yet. */
interface PendingQualityCall {
  /** Tool name as passed to `recordCall`. */
  tool: string;
  /** ISO timestamp captured at `recordCall` time. */
  timestamp: string;
  /** Sanitized meta captured at `recordCall` time. */
  meta: SavingsQualityMeta;
  /**
   * Retry inferred at record time (explicit flag, repeated fingerprint, or
   * the last finalized call for the tool failed), snapshotted before this
   * call's own fingerprint was remembered.
   */
  retryHint: boolean;
}

/** Tool label as the ledger core cleans it — used to key per-tool quality state. */
function cleanQualityTool(toolName: string): string {
  const trimmed = typeof toolName === 'string' ? toolName.trim().slice(0, 80) : '';
  return trimmed || 'unknown';
}

function nonBlank(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

/**
 * Copy only the known meta fields, dropping anything else. Meta is untrusted
 * input at this boundary: unknown keys (which could carry raw params) are
 * never retained, and outcome labels are validated against the ledger vocab.
 */
function sanitizeQualityMeta(meta?: SavingsQualityMeta | null): SavingsQualityMeta {
  if (!meta || typeof meta !== 'object') return {};
  const out: SavingsQualityMeta = {};
  if (nonBlank(meta.sessionId)) out.sessionId = meta.sessionId;
  if (nonBlank(meta.projectId)) out.projectId = meta.projectId;
  if (nonBlank(meta.client)) out.client = meta.client;
  if (nonBlank(meta.model)) out.model = meta.model;
  if (nonBlank(meta.fingerprint)) out.fingerprint = meta.fingerprint;
  if (meta.evidence && (EVIDENCE_OUTCOMES as readonly string[]).includes(meta.evidence)) {
    out.evidence = meta.evidence;
  }
  if (meta.confidence && (CONFIDENCE_OUTCOMES as readonly string[]).includes(meta.confidence)) {
    out.confidence = meta.confidence;
  }
  if (meta.freshness && (FRESHNESS_OUTCOMES as readonly string[]).includes(meta.freshness)) {
    out.freshness = meta.freshness;
  }
  if (typeof meta.retry === 'boolean') out.retry = meta.retry;
  return out;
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

  /** Quality-ledger session id for this tracker: supplied, or `live-<projectHash>-<time>`. */
  readonly sessionId: string;
  /** Hashed project id (never the raw path) stamped on quality events. */
  readonly projectId: string;
  /** Normalized client attribution for quality events. */
  readonly client: QualityClient;
  /** Default model stamped on quality events, or null when unknown. */
  readonly model: string | null;

  /** Finalized quality events, oldest first, capped at {@link MAX_QUALITY_EVENTS}. */
  private qualityEvents: QualityCallEvent[] = [];
  /** Per-tool FIFO queues of calls recorded before their actual tokens are known. */
  private pendingQualityCalls = new Map<string, PendingQualityCall[]>();
  /** Fingerprints remembered for retry detection. Opaque hashes only. */
  private seenFingerprints = new Set<string>();
  /** Whether the last finalized call for a tool failed — the next call is a retry. */
  private lastFinalizedFailedByTool = new Map<string, boolean>();
  /** Finalized quality events per tool, ever (including ones later dropped by the cap). */
  private finalizedQualityCountByTool = new Map<string, number>();

  constructor(
    projectRoot: string,
    sink: LatencySink | null = null,
    quality?: SavingsQualityDefaults,
  ) {
    this.projectRoot = projectRoot;
    this.sink = sink;
    const resolvedRoot = path.resolve(projectRoot);
    const hash = projectHash(resolvedRoot);
    this.sessionId = quality?.sessionId ?? `live-${hash}-${Date.now().toString(36)}`;
    this.projectId = quality?.projectId ?? hash;
    this.client = resolveClientAttribution({
      clientName: quality?.client,
      projectPath: projectRoot,
      env: quality?.env,
    });
    this.model = quality?.model ?? null;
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
  recordActualTokens(toolName: string, actualTokens: number, meta?: SavingsQualityMeta): void {
    this.correctCall(toolName, actualTokens, false, meta);
  }

  /**
   * Correct a just-recorded call that failed. A call that returned an error
   * delivered no context, so it saved nothing — whatever its error text cost.
   * Without this an error response is scored against the length of its own
   * message and books near-100% savings, which is more than a successful call
   * gets.
   */
  recordFailedCall(toolName: string, actualTokens = 0, meta?: SavingsQualityMeta): void {
    this.correctCall(toolName, actualTokens, true, meta);
  }

  private correctCall(
    toolName: string,
    actualTokens: number,
    failed: boolean,
    meta?: SavingsQualityMeta,
  ): void {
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

    this.finalizeCorrectedQualityCall(toolName, actualTokens, failed, meta);
  }

  /** Record a tool call with an optional actual response token count */
  recordCall(toolName: string, actualTokens?: number, meta?: SavingsQualityMeta): void {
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

    this.recordQualityCall(toolName, actualTokens, meta);
  }

  /**
   * Remember a call fingerprint for retry detection. Returns whether it had
   * been seen before. Bounded FIFO: the oldest fingerprints are forgotten
   * once the cap is passed.
   */
  private noteFingerprint(fingerprint?: string): boolean {
    if (!fingerprint) return false;
    if (this.seenFingerprints.has(fingerprint)) return true;
    this.seenFingerprints.add(fingerprint);
    while (this.seenFingerprints.size > MAX_FINGERPRINTS) {
      const oldest = this.seenFingerprints.values().next().value;
      if (oldest === undefined) break;
      this.seenFingerprints.delete(oldest);
    }
    return false;
  }

  /**
   * Build one sanitized quality event. Meta fields win over the tracker
   * defaults; outcome labels fall back to the inferred defaults (failed →
   * none/low, empty success → empty/low, otherwise strong/unknown).
   */
  private buildQualityEvent(input: {
    tool: string;
    servedTokens: number;
    failed: boolean;
    timestamp: string;
    meta: SavingsQualityMeta;
    retry: boolean;
  }): QualityCallEvent {
    const rawCost = rawCostFor(input.tool);
    const served =
      Number.isFinite(input.servedTokens) && input.servedTokens > 0
        ? Math.round(input.servedTokens)
        : 0;
    return makeQualityCallEvent({
      tool: input.tool,
      session_id: input.meta.sessionId ?? this.sessionId,
      project_id: input.meta.projectId ?? this.projectId,
      client: input.meta.client ?? this.client,
      timestamp: input.timestamp,
      model: input.meta.model ?? this.model,
      served_tokens: served,
      baseline_tokens: rawCost,
      tokens_saved: input.failed ? 0 : Math.max(0, rawCost - served),
      failed: input.failed,
      retry: input.retry,
      evidence: input.meta.evidence ?? (input.failed ? 'none' : served <= 0 ? 'empty' : 'strong'),
      confidence: input.meta.confidence ?? (input.failed || served <= 0 ? 'low' : 'unknown'),
      freshness: input.meta.freshness ?? 'unknown',
    });
  }

  private pushFinalizedQualityEvent(event: QualityCallEvent): void {
    this.qualityEvents.push(event);
    while (this.qualityEvents.length > MAX_QUALITY_EVENTS) {
      this.qualityEvents.shift();
    }
    this.lastFinalizedFailedByTool.set(event.tool, event.failed);
    this.finalizedQualityCountByTool.set(
      event.tool,
      (this.finalizedQualityCountByTool.get(event.tool) ?? 0) + 1,
    );
  }

  /**
   * Quality side of `recordCall`: a call without an actual token count waits
   * in the per-tool FIFO as pending; a call with one finalizes immediately.
   */
  private recordQualityCall(
    toolName: string,
    actualTokens: number | undefined,
    meta?: SavingsQualityMeta,
  ): void {
    const cleanMeta = sanitizeQualityMeta(meta);
    const key = cleanQualityTool(toolName);
    const fingerprintSeen = this.noteFingerprint(cleanMeta.fingerprint);
    const lastFailed = this.lastFinalizedFailedByTool.get(key) ?? false;
    const retry = cleanMeta.retry === true || fingerprintSeen || lastFailed;

    if (actualTokens === undefined) {
      const queue = this.pendingQualityCalls.get(key) ?? [];
      queue.push({
        tool: toolName,
        timestamp: new Date().toISOString(),
        meta: cleanMeta,
        retryHint: retry,
      });
      while (queue.length > MAX_PENDING_PER_TOOL) queue.shift();
      this.pendingQualityCalls.set(key, queue);
      return;
    }

    this.pushFinalizedQualityEvent(
      this.buildQualityEvent({
        tool: toolName,
        servedTokens: actualTokens,
        failed: false,
        timestamp: new Date().toISOString(),
        meta: cleanMeta,
        retry,
      }),
    );
  }

  /**
   * Finalize the oldest pending call for a tool from a correction. The
   * correction's meta wins over the pending call's meta. With no pending
   * call, an event is synthesized only when a recorded call for the tool has
   * no finalized quality event yet — a duplicate correction for an already
   * finalized call invents nothing, so quality calls never double-count the
   * session's calls. (No recorded call at all never reaches here: the stats
   * guard in `correctCall` already returned.)
   */
  private finalizeCorrectedQualityCall(
    toolName: string,
    actualTokens: number,
    failed: boolean,
    meta?: SavingsQualityMeta,
  ): void {
    const cleanMeta = sanitizeQualityMeta(meta);
    const key = cleanQualityTool(toolName);
    const queue = this.pendingQualityCalls.get(key);
    const pending = queue && queue.length > 0 ? queue.shift() : undefined;
    if (queue && queue.length === 0) this.pendingQualityCalls.delete(key);
    const lastFailed = this.lastFinalizedFailedByTool.get(key) ?? false;

    if (pending) {
      // A correction fingerprint equal to the pending call's own was already
      // noted at record time (and counted then only if seen even earlier),
      // so only a *different* fingerprint can make this correction a retry.
      let correctionFingerprintSeen = false;
      if (cleanMeta.fingerprint && cleanMeta.fingerprint !== pending.meta.fingerprint) {
        correctionFingerprintSeen = this.noteFingerprint(cleanMeta.fingerprint);
      }
      const merged: SavingsQualityMeta = { ...pending.meta, ...cleanMeta };
      this.pushFinalizedQualityEvent(
        this.buildQualityEvent({
          tool: pending.tool,
          servedTokens: actualTokens,
          failed,
          timestamp: pending.timestamp,
          meta: merged,
          retry:
            pending.retryHint ||
            cleanMeta.retry === true ||
            correctionFingerprintSeen ||
            lastFailed,
        }),
      );
      return;
    }

    const finalizedCount = this.finalizedQualityCountByTool.get(key) ?? 0;
    const recordedCalls = this.session.per_tool[toolName]?.calls ?? 0;
    if (finalizedCount >= recordedCalls) {
      if (cleanMeta.fingerprint) this.noteFingerprint(cleanMeta.fingerprint);
      return;
    }

    const fingerprintSeen = this.noteFingerprint(cleanMeta.fingerprint);
    this.pushFinalizedQualityEvent(
      this.buildQualityEvent({
        tool: toolName,
        servedTokens: actualTokens,
        failed,
        timestamp: new Date().toISOString(),
        meta: cleanMeta,
        retry: cleanMeta.retry === true || fingerprintSeen || lastFailed,
      }),
    );
  }

  /**
   * Provisional event for a pending call that was never corrected: scored
   * with the same assumed actual tokens the session stats booked for it.
   */
  private materializePendingQualityCall(pending: PendingQualityCall): QualityCallEvent {
    const assumed = Math.round(rawCostFor(pending.tool) * COMPRESSION_RATIO);
    return this.buildQualityEvent({
      tool: pending.tool,
      servedTokens: assumed,
      failed: false,
      timestamp: pending.timestamp,
      meta: pending.meta,
      retry: pending.retryHint,
    });
  }

  /** Finalized events plus, unless excluded, provisional pending events. */
  private materializedQualityEvents(includePending: boolean): QualityCallEvent[] {
    const events = [...this.qualityEvents];
    if (includePending) {
      for (const queue of this.pendingQualityCalls.values()) {
        for (const pending of queue) {
          events.push(this.materializePendingQualityCall(pending));
        }
      }
    }
    // Chronological order, so the aggregated row for a (session, tool) pair
    // takes its client/project/model from the earliest call. ISO timestamps
    // sort lexicographically; the sort is stable for equal timestamps.
    events.sort((a, b) => (a.timestamp < b.timestamp ? -1 : a.timestamp > b.timestamp ? 1 : 0));
    return events;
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
   * Aggregate the live quality events into (session, tool) ledger entries.
   * Pending calls are folded in as provisional events by default, scored
   * with the same assumed tokens the session stats booked for them; pass
   * `{ includePending: false }` for finalized calls only. In-memory only —
   * `flush()` and the `savings.json` schema are unchanged.
   */
  getQualityLedgerEntries(opts?: { includePending?: boolean }): QualityLedgerEntry[] {
    return aggregateQualityEvents(this.materializedQualityEvents(opts?.includePending !== false));
  }

  /** Quality-economy report over the live entries (pending folded in). */
  getQualityReport(opts?: QualityReportOptions): QualityLedgerReport {
    return buildQualityLedgerReport(this.getQualityLedgerEntries(), {
      includeSessions: true,
      ...opts,
    });
  }

  /**
   * Compact receipt for this tracker. Defaults to this tracker's session;
   * pass `sessionId`/`client`/`scope` to widen or re-scope it.
   */
  getQualityReceipt(opts?: QualityReceiptOptions): QualityReceipt {
    return buildQualityReceipt(this.getQualityLedgerEntries(), {
      ...opts,
      sessionId: opts?.sessionId ?? this.sessionId,
    });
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
