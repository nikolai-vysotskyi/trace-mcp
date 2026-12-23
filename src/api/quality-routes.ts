/**
 * Project quality & context route — aggregated visibility metrics for the
 * app Quality & Context panel.
 *
 * Endpoint: GET /api/projects/quality?project=<root>&window=<ms>
 *
 * Read-only and additive: recent task/context runs, tool routing, evidence
 * signals, index freshness/budget alerts and install savings. Each data
 * source degrades independently (journal failure -> empty entries, savings
 * failure -> null, missing/unopenable DB -> quality null) so one broken
 * section never fails the whole response.
 *
 * Wire-up: `handleProjectStatsRequest` delegates to
 * `handleProjectQualityRequest` for this path (see project-stats-routes.ts);
 * cli.ts already calls it with `{ journalStats }`.
 */

import fs from 'node:fs';
import http from 'node:http';
import Database from 'better-sqlite3';
import { REGISTRY_PATH } from '../global.js';
import type { Store } from '../db/store.js';
import { buildSavingsReport } from '../savings-report.js';
import { rawCostFor } from '../savings.js';
import { computeRepoFreshness } from '../scoring/freshness.js';
import { sqliteUtcToIso } from '../utils/sqlite-time.js';
import type { JournalEntryForStats, JournalStatsContext } from './journal-stats-routes.js';

// ---------------------------------------------------------------------------
// Constants + types
// ---------------------------------------------------------------------------

export const PROJECT_QUALITY_ROUTE_PATH = '/api/projects/quality';
export const QUALITY_DEFAULT_WINDOW_MS = 86_400_000; // 24h
export const QUALITY_MAX_WINDOW_MS = 604_800_000; // 7d
export const STALE_AFTER_MS = 86_400_000; // 24h

/** Raw-token budget thresholds per session (see budget alerts). */
export const BUDGET_PRESSURE_TOKENS = 50_000;
export const BUDGET_HIGH_TOKENS = 100_000;
export const BUDGET_CRITICAL_TOKENS = 200_000;

export type ToolFamily = 'task' | 'context' | 'retrieval' | 'other';
export type QualityAlertSeverity = 'info' | 'warning' | 'critical';

export interface QualityAlert {
  code:
    | 'index_missing'
    | 'index_old'
    | 'index_git_stale'
    | 'index_truncated'
    | 'budget_pressure'
    | 'budget_high'
    | 'budget_critical'
    | 'context_errors'
    | 'low_evidence'
    | 'no_context_runs'
    | 'redirect_inactive'
    | 'savings_insufficient'
    | 'no_activity';
  severity: QualityAlertSeverity;
  /** numeric value (ms, tokens, counts, percent). */
  value?: number;
  /** secondary numeric value (runs limit, found count, etc). */
  value2?: number;
  /** numeric threshold when relevant. */
  threshold?: number;
}

export interface QualityRecentRun {
  ts: number;
  session_id: string;
  tool: string;
  family: ToolFamily;
  params_summary: string;
  result_count: number;
  result_tokens?: number;
  latency_ms?: number;
  is_error: boolean;
  /** !is_error && result_count > 0 */
  has_evidence: boolean;
}

export interface QualityRoutingEntry {
  tool: string;
  family: ToolFamily;
  calls: number;
  share_pct: number; // 0..100, 1 decimal
  avg_latency_ms: number;
  error_count: number;
}

export interface ProjectQualityPayload {
  project: string;
  generated_at: string; // ISO
  window_ms: number;
  window_end: number;
  recording_since: number | null;
  activity: {
    total_calls: number;
    task_runs: number;
    context_runs: number; // task + context families combined
    error_calls: number;
    error_rate: number; // 0..1 rounded 4 decimals
    context_share_pct: number | null; // context_runs/total_calls*100, 1 decimal, null when total_calls===0
  };
  recent_runs: QualityRecentRun[]; // max 12, newest first (ts desc)
  routing: QualityRoutingEntry[]; // max 15, calls desc then tool asc
  families: Array<{ family: ToolFamily; calls: number; share_pct: number | null }>; // all 4 families, fixed order task/context/retrieval/other
  savings: null | {
    available: true;
    enough_data: boolean;
    calls: number;
    tokens_saved: number;
    reduction_pct: number;
    usd_saved: number;
    price_model: string;
    price_per_mtok_usd: number;
    model_source: string;
    redirect_active: boolean | null;
    min_measured_calls: number;
    since: string | null;
  };
  evidence: {
    evidence_runs: number; // context/task runs with has_evidence
    evidence_rate: number | null; // evidence_runs/context_runs rounded 3; null when context_runs===0
    zero_result_runs: number; // context/task runs !is_error && result_count===0
    error_runs: number; // context/task runs is_error
    avg_sources_per_run: number | null; // mean result_count over context/task runs, 1 decimal, null if 0 runs
    avg_result_tokens: number | null; // mean result_tokens over context/task runs that have a numeric result_tokens, rounded int, null if none
    context_success_rate: number | null; // (context_runs - error_runs)/context_runs rounded 3, null if 0 runs
  };
  quality: null | {
    files: number; // files where status='ok' (if query fails fall back count all)
    symbols: number;
    edges: number;
    last_indexed: string | null; // ISO UTC (sqliteUtcToIso)
    edge_confidence: number | null; // AVG(edges.confidence) 0..1 rounded 3; null if no edges/column missing
    resolution_tiers: Array<{ tier: string; edges: number; share_pct: number }>; // edges desc, share 1 decimal
    complexity_hotspots: number; // COUNT(*) symbols WHERE cyclomatic >= 10
    truncated: null | { found: number; limit: number }; // same proof rule as readIndexTruncation in src/indexer/pipeline.ts: found>limit && limit>0 && index_truncated is '0' or '1'
  };
  freshness: {
    last_indexed: string | null;
    age_ms: number | null;
    stale_after_ms: number;
    index_age_stale: boolean; // age_ms !== null && age_ms > STALE_AFTER_MS
    index_head_sha: string | null;
    current_head_sha: string | null;
    repo_is_stale: boolean | null; // null when unavailable; otherwise index_head_sha !== current_head_sha
  };
  alerts: QualityAlert[];
}

export interface ProjectQualityContext {
  journalStats: JournalStatsContext;
}

export interface BuildProjectQualityOptions {
  now?: number;
  windowMs?: number;
  /** When the property is present (including null) it replaces the git probe. */
  currentHeadSha?: string | null;
  /** When the property is present it replaces buildSavingsReport. */
  savings?: ProjectQualityPayload['savings'];
}

// ---------------------------------------------------------------------------
// Tool families
// ---------------------------------------------------------------------------

const TASK_TOOLS = new Set(['get_task_context', 'plan_turn']);
const CONTEXT_TOOLS = new Set([
  'get_feature_context',
  'get_context_bundle',
  'pack_context',
  'get_startup_context_audit',
]);
const RETRIEVAL_TOOLS = new Set([
  'search',
  'search_text',
  'get_symbol',
  'get_outline',
  'get_change_impact',
  'find_usages',
  'get_call_graph',
  'get_related_symbols',
  'get_tests_for',
  'query_by_intent',
  'lookup_symbol',
  'get_file',
  'get_files',
  'read_file',
  'get_project_map',
  'get_request_flow',
  'get_model_context',
  'get_component_tree',
  'get_symbols_overview',
  'suggest_queries',
]);

const FAMILY_ORDER: ToolFamily[] = ['task', 'context', 'retrieval', 'other'];

export function toolFamily(tool: string): ToolFamily {
  if (TASK_TOOLS.has(tool)) return 'task';
  if (CONTEXT_TOOLS.has(tool)) return 'context';
  if (RETRIEVAL_TOOLS.has(tool)) return 'retrieval';
  return 'other';
}

// ---------------------------------------------------------------------------
// Rounding helpers
// ---------------------------------------------------------------------------

function round1(n: number): number {
  return Math.round(n * 10) / 10;
}

function round3(n: number): number {
  return Math.round(n * 1000) / 1000;
}

function round4(n: number): number {
  return Math.round(n * 10000) / 10000;
}

function clampWindow(windowMs: number): number {
  if (!Number.isFinite(windowMs)) return QUALITY_DEFAULT_WINDOW_MS;
  return Math.min(QUALITY_MAX_WINDOW_MS, Math.max(1, windowMs));
}

// ---------------------------------------------------------------------------
// Registry (same shape as project-stats-routes.ts)
// ---------------------------------------------------------------------------

interface RegistryEntry {
  name: string;
  root: string;
  dbPath: string;
  lastIndexed: string | null;
  addedAt: string;
}

interface Registry {
  version: 1;
  projects: Record<string, RegistryEntry>;
}

function readRegistry(): Registry {
  if (!fs.existsSync(REGISTRY_PATH)) return { version: 1, projects: {} };
  try {
    const raw = JSON.parse(fs.readFileSync(REGISTRY_PATH, 'utf-8')) as unknown;
    if (
      raw &&
      typeof raw === 'object' &&
      'version' in raw &&
      (raw as { version: unknown }).version === 1 &&
      'projects' in raw
    ) {
      return raw as Registry;
    }
  } catch {
    /* fall through */
  }
  return { version: 1, projects: {} };
}

function findRegistryEntry(projectRoot: string): RegistryEntry | null {
  const reg = readRegistry();
  for (const entry of Object.values(reg.projects)) {
    if (entry.root === projectRoot) return entry;
  }
  return null;
}

// ---------------------------------------------------------------------------
// Savings
// ---------------------------------------------------------------------------

function buildSavingsSection(): ProjectQualityPayload['savings'] {
  try {
    const report = buildSavingsReport(undefined, { includeDaily: false });
    return {
      available: true,
      enough_data: report.enough_data,
      calls: report.calls,
      tokens_saved: report.tokens_saved,
      reduction_pct: report.reduction_pct,
      usd_saved: report.usd_saved,
      price_model: report.price_model,
      price_per_mtok_usd: report.price_per_mtok_usd,
      model_source: report.model_source,
      redirect_active: report.redirect_active,
      min_measured_calls: report.min_measured_calls,
      since: report.since,
    };
  } catch {
    return null;
  }
}

// ---------------------------------------------------------------------------
// Builder
// ---------------------------------------------------------------------------

interface QualityDbSection {
  quality: ProjectQualityPayload['quality'];
  indexHeadSha: string | null;
  currentHeadSha: string | null;
  repoIsStale: boolean | null;
  lastIndexed: string | null;
  ageMs: number | null;
}

function safeCount(db: Database.Database, sql: string): number {
  try {
    const row = db.prepare(sql).get() as { c: number } | undefined;
    return row?.c ?? 0;
  } catch {
    return 0;
  }
}

function readQualityDb(
  projectRoot: string,
  entry: RegistryEntry | null,
  opts: BuildProjectQualityOptions,
  now: number,
): QualityDbSection {
  let quality: NonNullable<ProjectQualityPayload['quality']> | null = null;
  let indexHeadSha: string | null = null;
  let lastIndexed: string | null = null;
  let db: Database.Database | null = null;
  let readRepoMeta: ((key: string) => string | null) | null = null;

  if (entry && entry.dbPath && fs.existsSync(entry.dbPath)) {
    try {
      db = new Database(entry.dbPath, { readonly: true, fileMustExist: true });
    } catch {
      db = null;
    }
  }

  if (db) {
    const database = db;
    readRepoMeta = (key: string): string | null => {
      try {
        const row = database.prepare('SELECT value FROM repo_metadata WHERE key = ?').get(key) as
          | { value: string }
          | undefined;
        const value = row?.value;
        return typeof value === 'string' && value.length > 0 ? value : null;
      } catch {
        return null;
      }
    };

    // last_indexed: SQL MAX(indexed_at) wins — incremental indexFiles() paths
    // (watcher, reindex-file) stamp files.indexed_at without updating the
    // registry. Registry lastIndexed is only a fallback when SQL is null.
    let sqlLastIndexed: string | null = null;
    try {
      const row = database.prepare('SELECT MAX(indexed_at) AS t FROM files').get() as
        | { t: string | null }
        | undefined;
      sqlLastIndexed = sqliteUtcToIso(row?.t);
    } catch {
      sqlLastIndexed = null;
    }
    const registryLastIndexed = entry?.lastIndexed;
    const registryIso =
      typeof registryLastIndexed === 'string' && registryLastIndexed.trim().length > 0
        ? (sqliteUtcToIso(registryLastIndexed) ?? registryLastIndexed)
        : null;
    lastIndexed = sqlLastIndexed ?? registryIso;

    // files: status='ok' first, fall back to counting all rows.
    let files = 0;
    try {
      const row = database.prepare("SELECT COUNT(*) AS c FROM files WHERE status = 'ok'").get() as
        | { c: number }
        | undefined;
      files = row?.c ?? 0;
    } catch {
      files = safeCount(database, 'SELECT COUNT(*) AS c FROM files');
    }

    const symbols = safeCount(database, 'SELECT COUNT(*) AS c FROM symbols');
    const edges = safeCount(database, 'SELECT COUNT(*) AS c FROM edges');

    let edgeConfidence: number | null = null;
    try {
      const row = database
        .prepare('SELECT AVG(confidence) AS c FROM edges WHERE confidence IS NOT NULL')
        .get() as { c: number | null } | undefined;
      if (row && typeof row.c === 'number' && Number.isFinite(row.c)) {
        edgeConfidence = round3(Math.min(1, Math.max(0, row.c)));
      }
    } catch {
      edgeConfidence = null;
    }

    let resolutionTiers: NonNullable<ProjectQualityPayload['quality']>['resolution_tiers'] = [];
    try {
      const rows = database
        .prepare(
          'SELECT resolution_tier AS tier, COUNT(*) AS c FROM edges GROUP BY resolution_tier ORDER BY c DESC, tier ASC',
        )
        .all() as Array<{ tier: string; c: number }>;
      resolutionTiers = rows.map((r) => ({
        tier: r.tier,
        edges: r.c,
        share_pct: edges > 0 ? round1((r.c / edges) * 100) : 0,
      }));
    } catch {
      resolutionTiers = [];
    }

    const complexityHotspots = safeCount(
      database,
      'SELECT COUNT(*) AS c FROM symbols WHERE cyclomatic >= 10',
    );

    // Truncated: same proof rule as readIndexTruncation in pipeline.ts.
    let truncated: NonNullable<ProjectQualityPayload['quality']>['truncated'] = null;
    try {
      const flag = readRepoMeta('index_truncated');
      const found = Number.parseInt(readRepoMeta('index_truncated_found') ?? '', 10);
      const limit = Number.parseInt(readRepoMeta('index_truncated_limit') ?? '', 10);
      const proven = Number.isFinite(found) && Number.isFinite(limit) && limit > 0 && found > limit;
      if (proven && (flag === '1' || flag === '0')) {
        truncated = { found, limit };
      }
    } catch {
      truncated = null;
    }

    indexHeadSha = readRepoMeta('index_head_sha');

    quality = {
      files,
      symbols,
      edges,
      last_indexed: lastIndexed,
      edge_confidence: edgeConfidence,
      resolution_tiers: resolutionTiers,
      complexity_hotspots: complexityHotspots,
      truncated,
    };
  }

  // Freshness: current HEAD. The opts.currentHeadSha seam (property present,
  // even when null) skips the git probe entirely — tests rely on that.
  let currentHeadSha: string | null = null;
  const hasCurrentHeadOpt = opts !== undefined && opts !== null && 'currentHeadSha' in opts;
  if (hasCurrentHeadOpt) {
    currentHeadSha = opts.currentHeadSha ?? null;
  } else if (db) {
    const meta = readRepoMeta;
    try {
      const store = {
        getRepoMetadata: (key: string): string | null => (meta ? meta(key) : null),
      } as Pick<Store, 'getRepoMetadata'>;
      const result = computeRepoFreshness(projectRoot, store);
      if (result) {
        currentHeadSha = result.current_head_sha;
        indexHeadSha = result.index_head_sha || indexHeadSha;
      }
    } catch {
      currentHeadSha = null;
    }
  }

  const repoIsStale = indexHeadSha && currentHeadSha ? indexHeadSha !== currentHeadSha : null;

  const lastIndexedMs = lastIndexed ? Date.parse(lastIndexed) : NaN;
  const ageMs = Number.isFinite(lastIndexedMs) ? now - lastIndexedMs : null;

  if (db) {
    try {
      db.close();
    } catch {
      /* ignore */
    }
  }

  return {
    quality,
    indexHeadSha,
    currentHeadSha,
    repoIsStale,
    lastIndexed,
    ageMs,
  };
}

/**
 * Assemble a ProjectQualityPayload. Exported for tests; the HTTP handler
 * simply wraps this. `opts.currentHeadSha` (when the property is present,
 * including null) and `opts.savings` (when present) are test seams that
 * skip the git probe and the savings-store read respectively.
 */
export function buildProjectQuality(
  projectRoot: string,
  ctx: ProjectQualityContext,
  opts: BuildProjectQualityOptions = {},
): ProjectQualityPayload {
  const now = opts.now ?? Date.now();
  const windowMs = clampWindow(opts.windowMs ?? QUALITY_DEFAULT_WINDOW_MS);
  const windowEnd = now;

  let entries: JournalEntryForStats[] = [];
  try {
    entries =
      ctx.journalStats.listEntriesForProject(projectRoot, windowEnd - windowMs, windowEnd) ?? [];
  } catch {
    entries = [];
  }

  let recordingSince: number | null = null;
  try {
    const since = ctx.journalStats.recordingSince?.();
    recordingSince = typeof since === 'number' && Number.isFinite(since) ? since : null;
  } catch {
    recordingSince = null;
  }

  const totalCalls = entries.length;
  let taskRuns = 0;
  let errorCalls = 0;
  const familyCalls = new Map<ToolFamily, number>(FAMILY_ORDER.map((f) => [f, 0]));

  for (const e of entries) {
    const family = toolFamily(e.tool);
    familyCalls.set(family, (familyCalls.get(family) ?? 0) + 1);
    if (family === 'task') taskRuns++;
    if (e.is_error) errorCalls++;
  }
  const combinedContextRuns = (familyCalls.get('task') ?? 0) + (familyCalls.get('context') ?? 0);

  const contextEntries = entries.filter((e) => {
    const f = toolFamily(e.tool);
    return f === 'task' || f === 'context';
  });

  let evidenceRuns = 0;
  let zeroResultRuns = 0;
  let errorRuns = 0;
  let sourcesSum = 0;
  let tokensSum = 0;
  let tokensCount = 0;
  for (const e of contextEntries) {
    const hasEvidence = !e.is_error && e.result_count > 0;
    if (hasEvidence) evidenceRuns++;
    if (!e.is_error && e.result_count === 0) zeroResultRuns++;
    if (e.is_error) errorRuns++;
    sourcesSum += e.result_count;
    if (typeof e.result_tokens === 'number' && Number.isFinite(e.result_tokens)) {
      tokensSum += e.result_tokens;
      tokensCount++;
    }
  }

  const evidence = {
    evidence_runs: evidenceRuns,
    evidence_rate: combinedContextRuns > 0 ? round3(evidenceRuns / combinedContextRuns) : null,
    zero_result_runs: zeroResultRuns,
    error_runs: errorRuns,
    avg_sources_per_run: combinedContextRuns > 0 ? round1(sourcesSum / combinedContextRuns) : null,
    avg_result_tokens: tokensCount > 0 ? Math.round(tokensSum / tokensCount) : null,
    context_success_rate:
      combinedContextRuns > 0
        ? round3((combinedContextRuns - errorRuns) / combinedContextRuns)
        : null,
  };

  const recentRuns: QualityRecentRun[] = [...contextEntries]
    .sort((a, b) => b.ts - a.ts)
    .slice(0, 12)
    .map((e) => ({
      ts: e.ts,
      session_id: e.session_id,
      tool: e.tool,
      family: toolFamily(e.tool),
      params_summary: e.params_summary,
      result_count: e.result_count,
      result_tokens: e.result_tokens,
      latency_ms: e.latency_ms,
      is_error: e.is_error,
      has_evidence: !e.is_error && e.result_count > 0,
    }));

  const routingMap = new Map<
    string,
    { calls: number; latencySum: number; latencyCount: number; errorCount: number }
  >();
  for (const e of entries) {
    const s = routingMap.get(e.tool) ?? {
      calls: 0,
      latencySum: 0,
      latencyCount: 0,
      errorCount: 0,
    };
    s.calls++;
    if (typeof e.latency_ms === 'number' && Number.isFinite(e.latency_ms) && e.latency_ms >= 0) {
      s.latencySum += e.latency_ms;
      s.latencyCount++;
    }
    if (e.is_error) s.errorCount++;
    routingMap.set(e.tool, s);
  }
  const routing: QualityRoutingEntry[] = [...routingMap.entries()]
    .map(([tool, s]) => ({
      tool,
      family: toolFamily(tool),
      calls: s.calls,
      share_pct: totalCalls > 0 ? round1((s.calls / totalCalls) * 100) : 0,
      avg_latency_ms: s.latencyCount > 0 ? Math.round(s.latencySum / s.latencyCount) : 0,
      error_count: s.errorCount,
    }))
    .sort((a, b) => b.calls - a.calls || (a.tool < b.tool ? -1 : a.tool > b.tool ? 1 : 0))
    .slice(0, 15);

  const families = FAMILY_ORDER.map((family) => {
    const calls = familyCalls.get(family) ?? 0;
    return {
      family,
      calls,
      share_pct: totalCalls > 0 ? round1((calls / totalCalls) * 100) : null,
    };
  });

  const savings: ProjectQualityPayload['savings'] =
    opts !== undefined && opts !== null && 'savings' in opts
      ? (opts.savings ?? null)
      : buildSavingsSection();

  // DB-backed quality + freshness. Missing DB / failed open -> quality null.
  const entry = findRegistryEntry(projectRoot);
  const section = readQualityDb(projectRoot, entry, opts, now);
  const quality = section.quality;
  const lastIndexed = section.lastIndexed;
  const ageMs = section.ageMs;
  const indexHeadSha = section.indexHeadSha;
  const currentHeadSha = section.currentHeadSha;
  const repoIsStale = section.repoIsStale;

  const indexAgeStale = ageMs !== null && ageMs > STALE_AFTER_MS;

  // Budget: max raw tokens per session over windowed entries.
  const perSessionRaw = new Map<string, number>();
  for (const e of entries) {
    perSessionRaw.set(e.session_id, (perSessionRaw.get(e.session_id) ?? 0) + rawCostFor(e.tool));
  }
  let maxRaw = 0;
  for (const raw of perSessionRaw.values()) {
    if (raw > maxRaw) maxRaw = raw;
  }

  // Alerts — collected in fixed rule order, then stable-sorted by severity.
  // Budget threshold semantics: `threshold` is the *next* tier's floor the
  // session is heading towards (pressure -> 100k, high -> 200k), except
  // critical where it repeats its own 200k floor. `value` is always the
  // observed max raw tokens, which is what the UI prints.
  const alerts: QualityAlert[] = [];

  if (quality === null) {
    alerts.push({ code: 'index_missing', severity: 'warning' });
  }
  if (quality !== null && indexAgeStale) {
    alerts.push({
      code: 'index_old',
      severity: 'warning',
      value: ageMs ?? undefined,
      threshold: STALE_AFTER_MS,
    });
  }
  if (repoIsStale === true) {
    alerts.push({ code: 'index_git_stale', severity: 'warning' });
  }
  if (quality?.truncated) {
    alerts.push({
      code: 'index_truncated',
      severity: 'warning',
      value: quality.truncated.found,
      value2: quality.truncated.limit,
    });
  }
  if (maxRaw >= BUDGET_CRITICAL_TOKENS) {
    alerts.push({
      code: 'budget_critical',
      severity: 'critical',
      value: maxRaw,
      threshold: BUDGET_CRITICAL_TOKENS,
    });
  } else if (maxRaw >= BUDGET_HIGH_TOKENS) {
    alerts.push({
      code: 'budget_high',
      severity: 'warning',
      value: maxRaw,
      threshold: BUDGET_CRITICAL_TOKENS,
    });
  } else if (maxRaw >= BUDGET_PRESSURE_TOKENS) {
    alerts.push({
      code: 'budget_pressure',
      severity: 'info',
      value: maxRaw,
      threshold: BUDGET_HIGH_TOKENS,
    });
  }
  if (combinedContextRuns > 0 && errorRuns / combinedContextRuns >= 0.1) {
    alerts.push({
      code: 'context_errors',
      severity: 'warning',
      value: errorRuns,
      value2: combinedContextRuns,
    });
  }
  if (combinedContextRuns >= 3 && evidence.evidence_rate !== null && evidence.evidence_rate < 0.5) {
    alerts.push({
      code: 'low_evidence',
      severity: 'warning',
      value: Math.round(evidence.evidence_rate * 100),
      value2: combinedContextRuns,
    });
  }
  if (totalCalls > 0 && combinedContextRuns === 0) {
    alerts.push({ code: 'no_context_runs', severity: 'info', value: totalCalls });
  }
  if (savings?.redirect_active === false) {
    alerts.push({ code: 'redirect_inactive', severity: 'info' });
  }
  if (savings && !savings.enough_data) {
    alerts.push({
      code: 'savings_insufficient',
      severity: 'info',
      value: savings.calls,
      threshold: savings.min_measured_calls,
    });
  }
  if (totalCalls === 0) {
    alerts.push({ code: 'no_activity' as const, severity: 'info' });
  }

  const severityRank: Record<QualityAlertSeverity, number> = {
    critical: 0,
    warning: 1,
    info: 2,
  };
  alerts.sort((a, b) => severityRank[a.severity] - severityRank[b.severity]);

  return {
    project: projectRoot,
    generated_at: new Date(now).toISOString(),
    window_ms: windowMs,
    window_end: windowEnd,
    recording_since: recordingSince,
    activity: {
      total_calls: totalCalls,
      task_runs: taskRuns,
      context_runs: combinedContextRuns,
      error_calls: errorCalls,
      error_rate: totalCalls > 0 ? round4(errorCalls / totalCalls) : 0,
      context_share_pct: totalCalls > 0 ? round1((combinedContextRuns / totalCalls) * 100) : null,
    },
    recent_runs: recentRuns,
    routing,
    families,
    savings,
    evidence,
    quality,
    freshness: {
      last_indexed: lastIndexed,
      age_ms: ageMs,
      stale_after_ms: STALE_AFTER_MS,
      index_age_stale: indexAgeStale,
      index_head_sha: indexHeadSha,
      current_head_sha: currentHeadSha,
      repo_is_stale: repoIsStale,
    },
    alerts,
  };
}

// ---------------------------------------------------------------------------
// HTTP route handler
// ---------------------------------------------------------------------------

export function handleProjectQualityRequest(
  req: http.IncomingMessage,
  res: http.ServerResponse,
  url: URL,
  ctx: ProjectQualityContext,
): boolean {
  if (url.pathname !== PROJECT_QUALITY_ROUTE_PATH) {
    return false;
  }

  if (req.method !== 'GET') {
    res.writeHead(405, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: 'Method not allowed' }));
    return true;
  }

  const projectRoot = url.searchParams.get('project');
  if (!projectRoot) {
    res.writeHead(400, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: 'project query param is required' }));
    return true;
  }

  const rawWindow = url.searchParams.get('window');
  if (rawWindow !== null && !/^\d+$/.test(rawWindow.trim())) {
    res.writeHead(400, { 'Content-Type': 'application/json' });
    res.end(
      JSON.stringify({
        error: 'window must be a positive integer number of milliseconds',
        got: rawWindow,
      }),
    );
    return true;
  }
  let windowMs = QUALITY_DEFAULT_WINDOW_MS;
  if (rawWindow !== null) {
    const parsed = Number.parseInt(rawWindow.trim(), 10);
    windowMs = Number.isFinite(parsed)
      ? Math.min(QUALITY_MAX_WINDOW_MS, Math.max(1, parsed))
      : QUALITY_DEFAULT_WINDOW_MS;
  }

  try {
    const payload = buildProjectQuality(projectRoot, ctx, {
      now: Date.now(),
      windowMs,
    });
    res.writeHead(200, {
      'Content-Type': 'application/json',
      'Cache-Control': 'no-store',
    });
    res.end(JSON.stringify(payload));
  } catch (e) {
    res.writeHead(500, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: (e as Error)?.message ?? 'Failed to build project quality' }));
  }
  return true;
}
