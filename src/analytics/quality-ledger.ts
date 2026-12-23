/**
 * Per-session / per-client / per-tool quality-economy ledger — pure core.
 *
 * This module answers "what did trace-mcp return, what did it save against a
 * naive file-read baseline, and how trustworthy was each answer?" without any
 * I/O. Storage lives in `analytics.db` (`quality_ledger`) and the live
 * `SavingsTracker`; both feed the same event shape defined here.
 *
 * Three outcome axes are recorded per call:
 *   - evidence:  strong | weak | empty | none
 *   - confidence: high | medium | low | unknown
 *   - freshness: fresh | stale | unknown
 *
 * The report/receipt API is intentionally compact and privacy-safe: only
 * aggregate counts, token estimates and categorical labels. No file paths,
 * queries, params, prompts or response bodies are represented in this model.
 */

import type { QualityClient } from '../session/client-attribution.js';
import { normalizeClient } from '../session/client-attribution.js';
import { rawCostFor } from './quality-baseline.js';

export const QUALITY_LEDGER_SCHEMA_VERSION = 1 as const;
/** Rows older than this are pruned from the durable ledger. */
export const QUALITY_LEDGER_RETENTION_DAYS = 90;
/** Max tools named in a compact receipt. */
export const QUALITY_RECEIPT_MAX_TOOLS = 3;
/** Max tools listed per session in the detailed report. */
export const QUALITY_SESSION_MAX_TOP_TOOLS = 5;

export const QUALITY_BASELINE_NOTE =
  'baseline = RAW_COST_ESTIMATES per tool (hand-written, TRA-880); ' +
  'no-baseline tools credit zero; saved = max(0, baseline - served) per call, 0 on failure';

export const QUALITY_PRIVACY_NOTE =
  'aggregate counts only: hashed project id, opaque session id, normalized client, tool name, ' +
  'model name, token estimates and categorical outcomes; no file paths, queries, params, ' +
  'prompts or response bodies';

export type EvidenceOutcome = 'strong' | 'weak' | 'empty' | 'none';
export type ConfidenceOutcome = 'high' | 'medium' | 'low' | 'unknown';
export type FreshnessOutcome = 'fresh' | 'stale' | 'unknown';

export const EVIDENCE_OUTCOMES: readonly EvidenceOutcome[] = ['strong', 'weak', 'empty', 'none'];
export const CONFIDENCE_OUTCOMES: readonly ConfidenceOutcome[] = [
  'high',
  'medium',
  'low',
  'unknown',
];
export const FRESHNESS_OUTCOMES: readonly FreshnessOutcome[] = ['fresh', 'stale', 'unknown'];

export interface QualityOutcomeSignals {
  evidence: EvidenceOutcome;
  confidence: ConfidenceOutcome;
  freshness: FreshnessOutcome;
}

// Markers emitted by the navigation/context tools in JSON or TOON form. Kept
// deliberately narrow: these are the only result-text shapes we trust to
// classify an outcome without storing the body.
const STALE_RE =
  /(?:_freshness["']?\s*[:=]\s*["']?(?:edited_uncommitted|stale_index)|repo_is_stale["']?\s*[:=]\s*true)/i;
const FRESH_RE =
  /(?:_freshness["']?\s*[:=]\s*["']?fresh\b|repo_is_stale["']?\s*[:=]\s*false\b|["']fresh["']\s*:\s*[1-9])/i;
const CONFIDENCE_RE =
  /(?:"|')?confidence(?:_level)?(?:"|')?\s*[:=]\s*(?:"|')?(high|medium|low|multi_signal)(?:"|')?/i;
const TRUNCATED_RE = /(?:_truncated["']?\s*[:=]\s*\{|["']?truncated["']?\s*[:=]\s*true)/i;

function mapConfidence(raw: string): ConfidenceOutcome {
  const v = raw.toLowerCase();
  if (v === 'multi_signal' || v === 'high') return 'high';
  if (v === 'medium') return 'medium';
  return 'low';
}

/**
 * Classify the evidence / confidence / freshness outcome of a tool result
 * from its text and a few structural flags. Never returns or retains the text.
 */
export function analyzeResultOutcome(input: {
  text?: string | null;
  outputSizeChars?: number;
  isError?: boolean;
  semanticDegraded?: boolean;
}): QualityOutcomeSignals {
  const text = typeof input.text === 'string' ? input.text : '';
  const size = input.outputSizeChars ?? text.length;
  const isError = !!input.isError;
  const degraded = !!input.semanticDegraded;

  let freshness: FreshnessOutcome = 'unknown';
  if (STALE_RE.test(text)) freshness = 'stale';
  else if (FRESH_RE.test(text)) freshness = 'fresh';

  let confidence: ConfidenceOutcome = 'unknown';
  const explicit = text.match(CONFIDENCE_RE);
  if (explicit?.[1]) confidence = mapConfidence(explicit[1]);
  else if (degraded || isError) confidence = 'low';

  let evidence: EvidenceOutcome;
  if (isError) evidence = 'none';
  else if (size <= 0 || (text.length > 0 && text.trim().length === 0)) evidence = 'empty';
  else if (degraded || freshness === 'stale' || TRUNCATED_RE.test(text)) evidence = 'weak';
  else evidence = 'strong';

  if (confidence === 'unknown' && (degraded || isError || evidence === 'empty')) {
    confidence = 'low';
  }

  return { evidence, confidence, freshness };
}

export interface QualityCallEventInput {
  tool: string;
  session_id: string;
  /** Hashed project key (never a raw filesystem path in persisted rows). */
  project_id: string;
  client?: QualityClient | string | null;
  timestamp?: string;
  model?: string | null;
  served_tokens?: number;
  baseline_tokens?: number;
  tokens_saved?: number;
  failed?: boolean;
  retry?: boolean;
  evidence?: EvidenceOutcome;
  confidence?: ConfidenceOutcome;
  freshness?: FreshnessOutcome;
}

export interface QualityCallEvent {
  tool: string;
  session_id: string;
  project_id: string;
  client: QualityClient;
  timestamp: string;
  model: string | null;
  served_tokens: number;
  baseline_tokens: number;
  tokens_saved: number;
  failed: boolean;
  retry: boolean;
  evidence: EvidenceOutcome;
  confidence: ConfidenceOutcome;
  freshness: FreshnessOutcome;
}

function nonNegInt(value: number | undefined, fallback = 0): number {
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0) return fallback;
  return Math.round(value);
}

function cleanLabel(value: unknown, max = 80, fallback = 'unknown'): string {
  if (typeof value !== 'string') return fallback;
  const trimmed = value.trim();
  if (!trimmed) return fallback;
  return trimmed.slice(0, max);
}

/** Build a sanitized event, applying baseline + outcome defaults. */
export function makeQualityCallEvent(input: QualityCallEventInput): QualityCallEvent {
  const tool = cleanLabel(input.tool, 80, 'unknown');
  const failed = !!input.failed;
  const served = nonNegInt(input.served_tokens, 0);
  const baseline =
    input.baseline_tokens === undefined ? rawCostFor(tool) : nonNegInt(input.baseline_tokens, 0);
  const saved = failed
    ? 0
    : input.tokens_saved === undefined
      ? Math.max(0, baseline - served)
      : nonNegInt(input.tokens_saved, 0);
  const evidence = input.evidence ?? (failed ? 'none' : served <= 0 ? 'empty' : 'strong');
  const confidence = input.confidence ?? (failed || evidence === 'empty' ? 'low' : 'unknown');
  return {
    tool,
    session_id: cleanLabel(input.session_id, 128, 'unknown'),
    project_id: cleanLabel(input.project_id, 64, 'unknown'),
    client: normalizeClient(input.client),
    timestamp: input.timestamp ?? new Date().toISOString(),
    model: input.model ? cleanLabel(input.model, 80, '') || null : null,
    served_tokens: served,
    baseline_tokens: baseline,
    tokens_saved: saved,
    failed,
    retry: !!input.retry,
    evidence,
    confidence,
    freshness: input.freshness ?? 'unknown',
  };
}

export type EvidenceCounts = Record<EvidenceOutcome, number>;
export type ConfidenceCounts = Record<ConfidenceOutcome, number>;
export type FreshnessCounts = Record<FreshnessOutcome, number>;

export function emptyEvidenceCounts(): EvidenceCounts {
  return { strong: 0, weak: 0, empty: 0, none: 0 };
}
export function emptyConfidenceCounts(): ConfidenceCounts {
  return { high: 0, medium: 0, low: 0, unknown: 0 };
}
export function emptyFreshnessCounts(): FreshnessCounts {
  return { fresh: 0, stale: 0, unknown: 0 };
}

/** One persisted row: a (session, tool) aggregate. */
export interface QualityLedgerEntry {
  session_id: string;
  project_id: string;
  client: QualityClient;
  tool: string;
  model: string | null;
  started_at: string;
  updated_at: string;
  calls: number;
  failures: number;
  retries: number;
  tokens_served: number;
  baseline_tokens: number;
  tokens_saved: number;
  evidence: EvidenceCounts;
  confidence: ConfidenceCounts;
  freshness: FreshnessCounts;
}

function earlierIso(a: string, b: string): string {
  return !a || (b && b < a) ? b : a;
}
function laterIso(a: string, b: string): string {
  return !a || (b && b > a) ? b : a;
}

/** Roll ordered call events up into (session, tool) ledger rows. */
export function aggregateQualityEvents(events: readonly QualityCallEvent[]): QualityLedgerEntry[] {
  const byKey = new Map<string, QualityLedgerEntry>();
  for (const raw of events) {
    const e = makeQualityCallEvent(raw);
    const key = `${e.session_id}\u0000${e.tool}`;
    let row = byKey.get(key);
    if (!row) {
      row = {
        session_id: e.session_id,
        project_id: e.project_id,
        client: e.client,
        tool: e.tool,
        model: e.model,
        started_at: e.timestamp,
        updated_at: e.timestamp,
        calls: 0,
        failures: 0,
        retries: 0,
        tokens_served: 0,
        baseline_tokens: 0,
        tokens_saved: 0,
        evidence: emptyEvidenceCounts(),
        confidence: emptyConfidenceCounts(),
        freshness: emptyFreshnessCounts(),
      };
      byKey.set(key, row);
    }
    row.started_at = earlierIso(row.started_at, e.timestamp);
    row.updated_at = laterIso(row.updated_at, e.timestamp);
    if (!row.model && e.model) row.model = e.model;
    row.calls += 1;
    if (e.failed) row.failures += 1;
    if (e.retry) row.retries += 1;
    row.tokens_served += e.served_tokens;
    row.baseline_tokens += e.baseline_tokens;
    row.tokens_saved += e.tokens_saved;
    row.evidence[e.evidence] += 1;
    row.confidence[e.confidence] += 1;
    row.freshness[e.freshness] += 1;
  }
  return [...byKey.values()].sort((a, b) =>
    a.session_id === b.session_id
      ? a.tool.localeCompare(b.tool)
      : a.session_id.localeCompare(b.session_id),
  );
}

export interface QualityTotals {
  sessions: number;
  calls: number;
  failures: number;
  retries: number;
  failure_rate: number;
  retry_rate: number;
  tokens_served: number;
  baseline_tokens: number;
  tokens_saved: number;
  reduction_pct: number;
  evidence: EvidenceCounts;
  confidence: ConfidenceCounts;
  freshness: FreshnessCounts;
}

export interface QualityClientSummary extends QualityTotals {
  client: QualityClient;
  tools: string[];
}

export interface QualityToolSummary extends QualityTotals {
  tool: string;
  clients: QualityClient[];
}

export interface QualitySessionToolSummary {
  tool: string;
  calls: number;
  tokens_saved: number;
}

export interface QualitySessionSummary {
  session_id: string;
  project_id: string;
  client: QualityClient;
  model: string | null;
  started_at: string;
  updated_at: string;
  calls: number;
  failures: number;
  retries: number;
  tokens_served: number;
  baseline_tokens: number;
  tokens_saved: number;
  reduction_pct: number;
  evidence: EvidenceCounts;
  confidence: ConfidenceCounts;
  freshness: FreshnessCounts;
  top_tools: QualitySessionToolSummary[];
}

export interface QualityLedgerReport {
  schema_version: typeof QUALITY_LEDGER_SCHEMA_VERSION;
  generated_at: string;
  as_of: string;
  window_days: number | null;
  retention_days: number;
  baseline_note: string;
  privacy: string;
  totals: QualityTotals;
  by_client: Record<string, QualityClientSummary>;
  by_tool: Record<string, QualityToolSummary>;
  by_session: QualitySessionSummary[];
  sessions_truncated: boolean;
}

export interface QualityReportOptions {
  now?: Date;
  /** Restrict to rows updated within this many days. Null/undefined = all rows. */
  windowDays?: number | null;
  retentionDays?: number;
  includeSessions?: boolean;
  sessionLimit?: number;
}

function utcDay(date: Date): string {
  return date.toISOString().slice(0, 10);
}

function pct(saved: number, baseline: number): number {
  return baseline > 0 ? Math.round((saved / baseline) * 1000) / 10 : 0;
}

function rate(n: number, total: number): number {
  return total > 0 ? Math.round((n / total) * 1000) / 1000 : 0;
}

interface MutableTotals {
  sessions: Set<string>;
  calls: number;
  failures: number;
  retries: number;
  tokens_served: number;
  baseline_tokens: number;
  tokens_saved: number;
  evidence: EvidenceCounts;
  confidence: ConfidenceCounts;
  freshness: FreshnessCounts;
}

function newTotals(): MutableTotals {
  return {
    sessions: new Set<string>(),
    calls: 0,
    failures: 0,
    retries: 0,
    tokens_served: 0,
    baseline_tokens: 0,
    tokens_saved: 0,
    evidence: emptyEvidenceCounts(),
    confidence: emptyConfidenceCounts(),
    freshness: emptyFreshnessCounts(),
  };
}

function addEntry(t: MutableTotals, row: QualityLedgerEntry): void {
  t.sessions.add(row.session_id);
  t.calls += row.calls;
  t.failures += row.failures;
  t.retries += row.retries;
  t.tokens_served += row.tokens_served;
  t.baseline_tokens += row.baseline_tokens;
  t.tokens_saved += row.tokens_saved;
  for (const k of EVIDENCE_OUTCOMES) t.evidence[k] += row.evidence[k];
  for (const k of CONFIDENCE_OUTCOMES) t.confidence[k] += row.confidence[k];
  for (const k of FRESHNESS_OUTCOMES) t.freshness[k] += row.freshness[k];
}

function finishTotals(t: MutableTotals): QualityTotals {
  return {
    sessions: t.sessions.size,
    calls: t.calls,
    failures: t.failures,
    retries: t.retries,
    failure_rate: rate(t.failures, t.calls),
    retry_rate: rate(t.retries, t.calls),
    tokens_served: t.tokens_served,
    baseline_tokens: t.baseline_tokens,
    tokens_saved: t.tokens_saved,
    reduction_pct: pct(t.tokens_saved, t.baseline_tokens),
    evidence: t.evidence,
    confidence: t.confidence,
    freshness: t.freshness,
  };
}

function sortKeysBySaved<T extends { tokens_saved: number; calls: number }>(
  entries: Array<[string, T]>,
): Array<[string, T]> {
  return entries.sort(
    (a, b) =>
      b[1].tokens_saved - a[1].tokens_saved || b[1].calls - a[1].calls || a[0].localeCompare(b[0]),
  );
}

/**
 * Build the app-facing report from ledger rows. Pure and deterministic for a
 * fixed `now`; never reads disk.
 */
export function buildQualityLedgerReport(
  entries: readonly QualityLedgerEntry[],
  opts: QualityReportOptions = {},
): QualityLedgerReport {
  const now = opts.now ?? new Date();
  const windowDays = opts.windowDays ?? null;
  const cutoff =
    windowDays === null ? null : new Date(now.getTime() - windowDays * 86_400_000).toISOString();
  const visible = cutoff ? entries.filter((e) => e.updated_at >= cutoff) : entries;

  const totals = newTotals();
  const clientTotals = new Map<string, MutableTotals>();
  const clientTools = new Map<string, Set<string>>();
  const toolTotals = new Map<string, MutableTotals>();
  const toolClients = new Map<string, Set<QualityClient>>();
  const sessions = new Map<string, QualitySessionSummary>();

  for (const row of visible) {
    addEntry(totals, row);

    let ct = clientTotals.get(row.client);
    if (!ct) clientTotals.set(row.client, (ct = newTotals()));
    addEntry(ct, row);
    if (!clientTools.has(row.client)) clientTools.set(row.client, new Set());
    clientTools.get(row.client)!.add(row.tool);

    let tt = toolTotals.get(row.tool);
    if (!tt) toolTotals.set(row.tool, (tt = newTotals()));
    addEntry(tt, row);
    if (!toolClients.has(row.tool)) toolClients.set(row.tool, new Set());
    toolClients.get(row.tool)!.add(row.client);

    let s = sessions.get(row.session_id);
    if (!s) {
      s = {
        session_id: row.session_id,
        project_id: row.project_id,
        client: row.client,
        model: row.model,
        started_at: row.started_at,
        updated_at: row.updated_at,
        calls: 0,
        failures: 0,
        retries: 0,
        tokens_served: 0,
        baseline_tokens: 0,
        tokens_saved: 0,
        reduction_pct: 0,
        evidence: emptyEvidenceCounts(),
        confidence: emptyConfidenceCounts(),
        freshness: emptyFreshnessCounts(),
        top_tools: [],
      };
      sessions.set(row.session_id, s);
    }
    s.started_at = earlierIso(s.started_at, row.started_at);
    s.updated_at = laterIso(s.updated_at, row.updated_at);
    if (!s.model && row.model) s.model = row.model;
    s.calls += row.calls;
    s.failures += row.failures;
    s.retries += row.retries;
    s.tokens_served += row.tokens_served;
    s.baseline_tokens += row.baseline_tokens;
    s.tokens_saved += row.tokens_saved;
    for (const k of EVIDENCE_OUTCOMES) s.evidence[k] += row.evidence[k];
    for (const k of CONFIDENCE_OUTCOMES) s.confidence[k] += row.confidence[k];
    for (const k of FRESHNESS_OUTCOMES) s.freshness[k] += row.freshness[k];
    s.top_tools.push({ tool: row.tool, calls: row.calls, tokens_saved: row.tokens_saved });
  }

  const by_client = Object.fromEntries(
    sortKeysBySaved(
      [...clientTotals.entries()].map(([client, t]) => [
        client,
        {
          client: client as QualityClient,
          ...finishTotals(t),
          tools: [...(clientTools.get(client) ?? [])].sort(),
        } satisfies QualityClientSummary,
      ]),
    ),
  );

  const by_tool = Object.fromEntries(
    sortKeysBySaved(
      [...toolTotals.entries()].map(([tool, t]) => [
        tool,
        {
          tool,
          ...finishTotals(t),
          clients: [...(toolClients.get(tool) ?? [])].sort(),
        } satisfies QualityToolSummary,
      ]),
    ),
  );

  let by_session: QualitySessionSummary[] = [];
  let sessions_truncated = false;
  if (opts.includeSessions !== false) {
    const limit = opts.sessionLimit ?? 100;
    by_session = [...sessions.values()].sort((a, b) =>
      a.updated_at === b.updated_at
        ? a.session_id.localeCompare(b.session_id)
        : b.updated_at.localeCompare(a.updated_at),
    );
    sessions_truncated = by_session.length > limit;
    by_session = by_session.slice(0, limit).map((s) => {
      const sorted = [...s.top_tools].sort(
        (a, b) =>
          b.tokens_saved - a.tokens_saved || b.calls - a.calls || a.tool.localeCompare(b.tool),
      );
      return {
        ...s,
        reduction_pct: pct(s.tokens_saved, s.baseline_tokens),
        top_tools: sorted.slice(0, QUALITY_SESSION_MAX_TOP_TOOLS),
      };
    });
  }

  return {
    schema_version: QUALITY_LEDGER_SCHEMA_VERSION,
    generated_at: now.toISOString(),
    as_of: utcDay(now),
    window_days: windowDays,
    retention_days: opts.retentionDays ?? QUALITY_LEDGER_RETENTION_DAYS,
    baseline_note: QUALITY_BASELINE_NOTE,
    privacy: QUALITY_PRIVACY_NOTE,
    totals: finishTotals(totals),
    by_client,
    by_tool,
    by_session,
    sessions_truncated,
  };
}

export type QualityReceiptScope = 'session' | 'client' | 'all';

export interface QualityReceipt {
  v: typeof QUALITY_LEDGER_SCHEMA_VERSION;
  at: string;
  scope: QualityReceiptScope;
  session?: string;
  client?: QualityClient;
  calls: number;
  fail: number;
  retry: number;
  served: number;
  base: number;
  saved: number;
  pct: number;
  /** evidence counts in order: strong, weak, empty, none */
  ev: [number, number, number, number];
  /** confidence counts in order: high, medium, low, unknown */
  cf: [number, number, number, number];
  /** freshness counts in order: fresh, stale, unknown */
  fr: [number, number, number];
  /** top tools: [tool, calls, tokens_saved] */
  top?: Array<[string, number, number]>;
}

export interface QualityReceiptOptions {
  now?: Date;
  sessionId?: string;
  client?: QualityClient | string;
  scope?: QualityReceiptScope;
  includeTools?: boolean;
  windowDays?: number | null;
}

/**
 * Build the compact receipt the app can render or store per session/client.
 * Bounded to {@link QUALITY_RECEIPT_MAX_TOOLS} tool entries so it stays a
 * handful of tokens regardless of session length.
 */
export function buildQualityReceipt(
  entries: readonly QualityLedgerEntry[],
  opts: QualityReceiptOptions = {},
): QualityReceipt {
  const now = opts.now ?? new Date();
  const cutoff =
    opts.windowDays == null
      ? null
      : new Date(now.getTime() - opts.windowDays * 86_400_000).toISOString();
  const clientFilter =
    opts.client !== undefined && opts.client !== null && opts.client !== ''
      ? normalizeClient(opts.client)
      : undefined;
  const sessionFilter = opts.sessionId;
  const visible = entries.filter(
    (e) =>
      (!cutoff || e.updated_at >= cutoff) &&
      (!sessionFilter || e.session_id === sessionFilter) &&
      (!clientFilter || e.client === clientFilter),
  );

  const scope: QualityReceiptScope =
    opts.scope ?? (sessionFilter ? 'session' : clientFilter ? 'client' : 'all');

  let calls = 0;
  let fail = 0;
  let retry = 0;
  let served = 0;
  let base = 0;
  let saved = 0;
  const ev: [number, number, number, number] = [0, 0, 0, 0];
  const cf: [number, number, number, number] = [0, 0, 0, 0];
  const fr: [number, number, number] = [0, 0, 0];
  const toolAgg = new Map<string, { calls: number; saved: number }>();

  for (const e of visible) {
    calls += e.calls;
    fail += e.failures;
    retry += e.retries;
    served += e.tokens_served;
    base += e.baseline_tokens;
    saved += e.tokens_saved;
    ev[0] += e.evidence.strong;
    ev[1] += e.evidence.weak;
    ev[2] += e.evidence.empty;
    ev[3] += e.evidence.none;
    cf[0] += e.confidence.high;
    cf[1] += e.confidence.medium;
    cf[2] += e.confidence.low;
    cf[3] += e.confidence.unknown;
    fr[0] += e.freshness.fresh;
    fr[1] += e.freshness.stale;
    fr[2] += e.freshness.unknown;
    const t = toolAgg.get(e.tool) ?? { calls: 0, saved: 0 };
    t.calls += e.calls;
    t.saved += e.tokens_saved;
    toolAgg.set(e.tool, t);
  }

  const receipt: QualityReceipt = {
    v: QUALITY_LEDGER_SCHEMA_VERSION,
    at: utcDay(now),
    scope,
    ...(sessionFilter ? { session: sessionFilter.slice(0, 64) } : {}),
    ...(clientFilter ? { client: clientFilter } : {}),
    calls,
    fail,
    retry,
    served,
    base,
    saved,
    pct: pct(saved, base),
    ev,
    cf,
    fr,
  };

  if (opts.includeTools !== false && toolAgg.size > 0) {
    receipt.top = [...toolAgg.entries()]
      .sort(
        (a, b) => b[1].saved - a[1].saved || b[1].calls - a[1].calls || a[0].localeCompare(b[0]),
      )
      .slice(0, QUALITY_RECEIPT_MAX_TOOLS)
      .map(([tool, v]) => [tool, v.calls, v.saved]);
  }

  return receipt;
}

/** Chars/4 estimate of a receipt's or report's JSON token footprint. */
export function estimateQualityJsonTokens(value: unknown): number {
  try {
    return Math.ceil(JSON.stringify(value).length / 4);
  } catch {
    return 0;
  }
}

/** One-line human-readable rendering of a receipt (useful for CLI/UI). */
export function formatQualityReceiptText(r: QualityReceipt): string {
  const scope = [r.scope, r.client, r.session].filter(Boolean).join('/');
  const tools = r.top?.length
    ? ` | top ${r.top.map(([t, c, s]) => `${t}:${c}/${s}`).join(', ')}`
    : '';
  return (
    `quality receipt ${scope} @${r.at}: ${r.calls} calls (${r.fail} fail, ${r.retry} retry), ` +
    `${r.served} served / ${r.base} baseline (${r.pct}% saved) | ` +
    `ev s/w/e/n=${r.ev.join('/')} cf h/m/l/u=${r.cf.join('/')} fr f/s/u=${r.fr.join('/')}` +
    tools
  );
}
