import path from 'node:path';
import Database from 'better-sqlite3';
import { ensureGlobalDirs, projectHash, TRACE_MCP_HOME } from '../global.js';
import { normalizeClient, type QualityClient } from '../session/client-attribution.js';
import { restrictDbPerms } from '../shared/db-perms.js';
import {
  aggregateQualityEvents,
  QUALITY_LEDGER_RETENTION_DAYS,
  type ConfidenceCounts,
  type EvidenceCounts,
  type FreshnessCounts,
  type QualityLedgerEntry,
} from './quality-ledger.js';
import { parsedSessionToQualityEvents } from './quality-ingest.js';
import { isTraceToolServer, TRACE_TOOL_SERVERS } from './quality-baseline.js';
import type { ParsedSession, ToolCallEvent } from './log-parser.js';
import {
  type CacheHitRateBreakdown,
  classifyCacheProviderFamily,
  computeCacheHitRate,
} from './cache-hit-rate.js';

export { TRACE_TOOL_SERVERS, isTraceToolServer };

const ANALYTICS_DB_PATH = path.join(TRACE_MCP_HOME, 'analytics.db');

/**
 * Build the `input_snippet` column value for a tool call, used by the
 * optimization-rule engine (src/analytics/rules.ts) for pattern detection.
 *  - Bash commands: first 500 chars of the shell command (pre-existing).
 *  - `search` tool calls: bounded JSON of {query, semantic} so rules can
 *    detect semantic-search usage and near-duplicate query phrasing
 *    without re-parsing full session logs.
 *  - Everything else: null (unchanged from before this was extracted).
 */
function buildInputSnippet(tc: ToolCallEvent): string | null {
  if (tc.toolShortName === 'Bash' || tc.toolShortName === 'bash') {
    return typeof tc.inputParams.command === 'string'
      ? (tc.inputParams.command as string).slice(0, 500)
      : null;
  }
  if (tc.toolShortName === 'search') {
    const query = typeof tc.inputParams.query === 'string' ? tc.inputParams.query : null;
    const semantic = typeof tc.inputParams.semantic === 'string' ? tc.inputParams.semantic : null;
    if (query === null && semantic === null) return null;
    return JSON.stringify({ query, semantic }).slice(0, 500);
  }
  return null;
}

/**
 * All known `tool_server` spellings that identify a call as trace-mcp's own
 * MCP tool are shared with the quality ledger via `quality-baseline.ts` and
 * re-exported above so existing analytics imports stay unchanged (TRA-641).
 */

export interface ToolCallRow {
  tool_name: string;
  tool_server: string;
  tool_short_name: string;
  output_size_chars: number;
  output_tokens_estimate: number;
  target_file: string | null;
  is_error: number;
  session_id: string;
  input_snippet: string | null;
  /**
   * 1 when this call's result carried the `search` tool's silent semantic-
   * degradation warning (semantic="on"/"only" requested, no AI provider
   * configured, fell back to lexical FTS5). 0 otherwise. See
   * ToolResultEvent.semanticDegraded in log-parser.ts.
   */
  semantic_degraded: number;
}

const SCHEMA_SQL = `
CREATE TABLE IF NOT EXISTS sessions (
  id TEXT PRIMARY KEY,
  project_path TEXT NOT NULL,
  started_at TEXT NOT NULL,
  ended_at TEXT,
  model TEXT,
  input_tokens INTEGER DEFAULT 0,
  output_tokens INTEGER DEFAULT 0,
  cache_read_tokens INTEGER DEFAULT 0,
  cache_create_tokens INTEGER DEFAULT 0,
  tool_call_count INTEGER DEFAULT 0,
  parsed_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tool_calls (
  id TEXT NOT NULL,
  session_id TEXT NOT NULL REFERENCES sessions(id),
  timestamp TEXT NOT NULL,
  tool_name TEXT NOT NULL,
  tool_server TEXT NOT NULL,
  tool_short_name TEXT NOT NULL,
  input_size_chars INTEGER DEFAULT 0,
  output_size_chars INTEGER DEFAULT 0,
  output_tokens_estimate INTEGER DEFAULT 0,
  is_error INTEGER DEFAULT 0,
  target_file TEXT,
  model TEXT,
  input_snippet TEXT,
  semantic_degraded INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_tc_session ON tool_calls(session_id);
CREATE INDEX IF NOT EXISTS idx_tc_server ON tool_calls(tool_server);
CREATE INDEX IF NOT EXISTS idx_tc_name ON tool_calls(tool_name);
CREATE INDEX IF NOT EXISTS idx_tc_file ON tool_calls(target_file);

CREATE TABLE IF NOT EXISTS sync_state (
  file_path TEXT PRIMARY KEY,
  mtime_ms REAL NOT NULL,
  parsed_at TEXT NOT NULL
);

-- Per-session / per-tool quality-economy ledger (Wave 5). Additive table:
-- CREATE IF NOT EXISTS is migration-safe against existing analytics.db files
-- and leaves the sessions/tool_calls schema and user_version untouched.
-- Privacy: hashed project id, opaque session id, normalized client, tool and
-- model names, aggregate counts/token estimates/categorical outcomes only.
CREATE TABLE IF NOT EXISTS quality_ledger (
  session_id TEXT NOT NULL,
  project_id TEXT NOT NULL,
  client TEXT NOT NULL DEFAULT 'unknown',
  tool TEXT NOT NULL,
  model TEXT,
  started_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  calls INTEGER NOT NULL DEFAULT 0,
  failures INTEGER NOT NULL DEFAULT 0,
  retries INTEGER NOT NULL DEFAULT 0,
  tokens_served INTEGER NOT NULL DEFAULT 0,
  baseline_tokens INTEGER NOT NULL DEFAULT 0,
  tokens_saved INTEGER NOT NULL DEFAULT 0,
  evidence_strong INTEGER NOT NULL DEFAULT 0,
  evidence_weak INTEGER NOT NULL DEFAULT 0,
  evidence_empty INTEGER NOT NULL DEFAULT 0,
  evidence_none INTEGER NOT NULL DEFAULT 0,
  confidence_high INTEGER NOT NULL DEFAULT 0,
  confidence_medium INTEGER NOT NULL DEFAULT 0,
  confidence_low INTEGER NOT NULL DEFAULT 0,
  confidence_unknown INTEGER NOT NULL DEFAULT 0,
  freshness_fresh INTEGER NOT NULL DEFAULT 0,
  freshness_stale INTEGER NOT NULL DEFAULT 0,
  freshness_unknown INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (session_id, tool)
);

CREATE INDEX IF NOT EXISTS idx_ql_client ON quality_ledger(client);
CREATE INDEX IF NOT EXISTS idx_ql_project ON quality_ledger(project_id);
CREATE INDEX IF NOT EXISTS idx_ql_updated ON quality_ledger(updated_at);
CREATE INDEX IF NOT EXISTS idx_ql_started ON quality_ledger(started_at);
`;

export interface QualityLedgerQuery {
  sessionId?: string;
  client?: string;
  projectId?: string;
  /** Inclusive lower bound on `updated_at` (ISO-8601). */
  since?: string;
  /** Inclusive upper bound on `updated_at` (ISO-8601). */
  until?: string;
  /** Default 10 000; clamped to [1, 100 000]. */
  limit?: number;
}

interface QualityLedgerRow {
  session_id: string;
  project_id: string;
  client: string;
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
  evidence_strong: number;
  evidence_weak: number;
  evidence_empty: number;
  evidence_none: number;
  confidence_high: number;
  confidence_medium: number;
  confidence_low: number;
  confidence_unknown: number;
  freshness_fresh: number;
  freshness_stale: number;
  freshness_unknown: number;
}

const QUALITY_INSERT_SQL = `
  INSERT OR REPLACE INTO quality_ledger (
    session_id, project_id, client, tool, model, started_at, updated_at,
    calls, failures, retries, tokens_served, baseline_tokens, tokens_saved,
    evidence_strong, evidence_weak, evidence_empty, evidence_none,
    confidence_high, confidence_medium, confidence_low, confidence_unknown,
    freshness_fresh, freshness_stale, freshness_unknown
  ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
`;

const QUALITY_SELECT_COLUMNS = `
  session_id, project_id, client, tool, model, started_at, updated_at,
  calls, failures, retries, tokens_served, baseline_tokens, tokens_saved,
  evidence_strong, evidence_weak, evidence_empty, evidence_none,
  confidence_high, confidence_medium, confidence_low, confidence_unknown,
  freshness_fresh, freshness_stale, freshness_unknown
`;

function qualityCount(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? Math.floor(value) : 0;
}

function qualityLabel(value: unknown, max: number, fallback: string): string {
  if (typeof value !== 'string') return fallback;
  const trimmed = value.trim();
  return trimmed ? trimmed.slice(0, max) : fallback;
}

/**
 * Never write a raw filesystem path as the project key. Callers should pass a
 * `projectHash()` already; if a path slips through, hash it here.
 */
function privacySafeProjectId(value: unknown): string {
  const label = qualityLabel(value, 128, 'unknown');
  if (label === 'unknown') return label;
  if (/[/\\~]/.test(label)) {
    try {
      return projectHash(path.resolve(label));
    } catch {
      return 'unknown';
    }
  }
  return label.slice(0, 64);
}

function sanitizeQualityEntry(entry: QualityLedgerEntry): QualityLedgerEntry {
  return {
    session_id: qualityLabel(entry.session_id, 128, 'unknown'),
    project_id: privacySafeProjectId(entry.project_id),
    client: normalizeClient(entry.client),
    tool: qualityLabel(entry.tool, 80, 'unknown'),
    model:
      typeof entry.model === 'string' && entry.model.trim()
        ? entry.model.trim().slice(0, 80)
        : null,
    started_at: qualityLabel(entry.started_at, 64, ''),
    updated_at: qualityLabel(entry.updated_at, 64, ''),
    calls: qualityCount(entry.calls),
    failures: qualityCount(entry.failures),
    retries: qualityCount(entry.retries),
    tokens_served: qualityCount(entry.tokens_served),
    baseline_tokens: qualityCount(entry.baseline_tokens),
    tokens_saved: qualityCount(entry.tokens_saved),
    evidence: {
      strong: qualityCount(entry.evidence?.strong),
      weak: qualityCount(entry.evidence?.weak),
      empty: qualityCount(entry.evidence?.empty),
      none: qualityCount(entry.evidence?.none),
    },
    confidence: {
      high: qualityCount(entry.confidence?.high),
      medium: qualityCount(entry.confidence?.medium),
      low: qualityCount(entry.confidence?.low),
      unknown: qualityCount(entry.confidence?.unknown),
    },
    freshness: {
      fresh: qualityCount(entry.freshness?.fresh),
      stale: qualityCount(entry.freshness?.stale),
      unknown: qualityCount(entry.freshness?.unknown),
    },
  };
}

function qualityEntryValues(entry: QualityLedgerEntry): Array<string | number | null> {
  return [
    entry.session_id,
    entry.project_id,
    entry.client,
    entry.tool,
    entry.model ?? null,
    entry.started_at,
    entry.updated_at,
    entry.calls,
    entry.failures,
    entry.retries,
    entry.tokens_served,
    entry.baseline_tokens,
    entry.tokens_saved,
    entry.evidence.strong,
    entry.evidence.weak,
    entry.evidence.empty,
    entry.evidence.none,
    entry.confidence.high,
    entry.confidence.medium,
    entry.confidence.low,
    entry.confidence.unknown,
    entry.freshness.fresh,
    entry.freshness.stale,
    entry.freshness.unknown,
  ];
}

function qualityRowToEntry(row: QualityLedgerRow): QualityLedgerEntry {
  const evidence: EvidenceCounts = {
    strong: qualityCount(row.evidence_strong),
    weak: qualityCount(row.evidence_weak),
    empty: qualityCount(row.evidence_empty),
    none: qualityCount(row.evidence_none),
  };
  const confidence: ConfidenceCounts = {
    high: qualityCount(row.confidence_high),
    medium: qualityCount(row.confidence_medium),
    low: qualityCount(row.confidence_low),
    unknown: qualityCount(row.confidence_unknown),
  };
  const freshness: FreshnessCounts = {
    fresh: qualityCount(row.freshness_fresh),
    stale: qualityCount(row.freshness_stale),
    unknown: qualityCount(row.freshness_unknown),
  };
  return {
    session_id: row.session_id,
    project_id: row.project_id,
    client: normalizeClient(row.client) as QualityClient,
    tool: row.tool,
    model: row.model ?? null,
    started_at: row.started_at,
    updated_at: row.updated_at,
    calls: qualityCount(row.calls),
    failures: qualityCount(row.failures),
    retries: qualityCount(row.retries),
    tokens_served: qualityCount(row.tokens_served),
    baseline_tokens: qualityCount(row.baseline_tokens),
    tokens_saved: qualityCount(row.tokens_saved),
    evidence,
    confidence,
    freshness,
  };
}

export class AnalyticsStore {
  private db: Database.Database;

  constructor(dbPath?: string) {
    ensureGlobalDirs();
    const p = dbPath ?? ANALYTICS_DB_PATH;
    this.db = new Database(p);
    restrictDbPerms(p);
    this.db.pragma('journal_mode = WAL');
    // Concurrent syncs are now routine (the Stop hook fires one per turn), so
    // wait out a writer instead of failing the read with SQLITE_BUSY.
    this.db.pragma('busy_timeout = 5000');

    this.db.pragma(`journal_size_limit = ${100 * 1024 * 1024}`);
    this.db.pragma('foreign_keys = OFF'); // for performance during bulk inserts
    this.db.exec(SCHEMA_SQL);
    this.preMigrate();
  }

  /**
   * Idempotent ALTER TABLE guards for columns added after the initial
   * CREATE TABLE IF NOT EXISTS. SQLite has no "ADD COLUMN IF NOT EXISTS",
   * so probe via PRAGMA table_info first — mirrors the pattern in
   * src/memory/decision-store.ts.
   */
  private preMigrate(): void {
    const cols = (this.db.pragma('table_info(tool_calls)') as Array<{ name: string }>).map(
      (c) => c.name,
    );
    if (!cols.includes('semantic_degraded')) {
      this.db.exec(
        'ALTER TABLE tool_calls ADD COLUMN semantic_degraded INTEGER NOT NULL DEFAULT 0',
      );
    }
    // Clean up historical poisoned target_file entries recorded before TRA-1188
    // where bash arguments, heredocs, numbers, or shell operators were mistaken for files.
    // Gated via PRAGMA user_version so it runs only once per database instead of on every instantiation.
    const userVersion = (this.db.pragma('user_version', { simple: true }) as number) ?? 0;
    if (userVersion < 1) {
      this.db.exec(`
        UPDATE tool_calls
        SET target_file = NULL
        WHERE target_file IN ('&&', '||', ';', '|', 'echo', 'git', '<<', '>>')
           OR (target_file GLOB '[0-9]*' AND target_file NOT GLOB '*[^0-9]*')
           OR (target_file GLOB '-*' AND target_file NOT GLOB '*.*')
      `);
      this.db.pragma('user_version = 1');
    }
  }

  /** Check if a session file needs re-parsing (by mtime) */
  needsSync(filePath: string, mtime: number): boolean {
    const row = this.db
      .prepare('SELECT mtime_ms FROM sync_state WHERE file_path = ?')
      .get(filePath) as { mtime_ms: number } | undefined;
    if (!row) return true;
    return mtime > row.mtime_ms;
  }

  /** Store a parsed session (upsert) */
  storeSession(parsed: ParsedSession): void {
    const tx = this.db.transaction(() => {
      const now = new Date().toISOString();
      const s = parsed.summary;

      // Upsert session
      this.db
        .prepare(`
        INSERT OR REPLACE INTO sessions (id, project_path, started_at, ended_at, model, input_tokens, output_tokens, cache_read_tokens, cache_create_tokens, tool_call_count, parsed_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      `)
        .run(
          s.sessionId,
          s.projectPath,
          s.startedAt,
          s.endedAt,
          s.model,
          s.usage.inputTokens,
          s.usage.outputTokens,
          s.usage.cacheReadTokens,
          s.usage.cacheCreateTokens,
          s.toolCallCount,
          now,
        );

      // Delete old tool calls for this session
      this.db.prepare('DELETE FROM tool_calls WHERE session_id = ?').run(s.sessionId);

      // Insert tool calls
      const insertTC = this.db.prepare(`
        INSERT INTO tool_calls (id, session_id, timestamp, tool_name, tool_server, tool_short_name, input_size_chars, output_size_chars, output_tokens_estimate, is_error, target_file, model, input_snippet, semantic_degraded)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      `);

      for (const tc of parsed.toolCalls) {
        const result = parsed.toolResults.get(tc.toolId);
        const outputChars = result?.outputSizeChars ?? 0;
        const outputTokensEst = Math.ceil(outputChars / 3.5); // rough estimate
        const snippet = buildInputSnippet(tc);
        insertTC.run(
          tc.toolId,
          tc.sessionId,
          tc.timestamp,
          tc.toolName,
          tc.toolServer,
          tc.toolShortName,
          tc.inputSizeChars,
          outputChars,
          outputTokensEst,
          result?.isError ? 1 : 0,
          tc.targetFile ?? null,
          tc.model,
          snippet,
          result?.semanticDegraded ? 1 : 0,
        );
      }

      // Quality-economy ledger rows for this session: derive from the parsed
      // calls, hash the project id, and replace idempotently alongside the
      // session upsert so re-syncing a log cannot double-count.
      this.deleteQualityRows(s.sessionId);
      this.insertQualityRows(aggregateQualityEvents(parsedSessionToQualityEvents(parsed)));
    });
    tx();
  }

  /** Mark a file as synced */
  markSynced(filePath: string, mtime: number): void {
    this.db
      .prepare(`
      INSERT OR REPLACE INTO sync_state (file_path, mtime_ms, parsed_at)
      VALUES (?, ?, ?)
    `)
      .run(filePath, mtime, new Date().toISOString());
  }

  // --- Quality-economy ledger ---

  /** Delete every quality row for one session (caller wraps in a transaction when atomicity is needed). */
  private deleteQualityRows(sessionId: string): void {
    this.db.prepare('DELETE FROM quality_ledger WHERE session_id = ?').run(sessionId);
  }

  /** Insert/replace already-sanitized quality rows. */
  private insertQualityRows(entries: readonly QualityLedgerEntry[]): void {
    if (entries.length === 0) return;
    const stmt = this.db.prepare(QUALITY_INSERT_SQL);
    for (const entry of entries) {
      stmt.run(...qualityEntryValues(sanitizeQualityEntry(entry)));
    }
  }

  /**
   * Replace the quality rows for one session atomically. Entries are sanitized
   * on write: raw project paths are hashed, client names normalized, counts
   * clamped to non-negative integers.
   */
  replaceQualityLedgerForSession(sessionId: string, entries: readonly QualityLedgerEntry[]): void {
    const tx = this.db.transaction(() => {
      this.deleteQualityRows(qualityLabel(sessionId, 128, 'unknown'));
      this.insertQualityRows(entries.map((e) => ({ ...e, session_id: sessionId })));
    });
    tx();
  }

  /**
   * Insert or replace complete (session, tool) quality rows. Callers pass
   * aggregate rows; an existing row for the same key is replaced, not summed.
   */
  recordQualityLedger(entries: readonly QualityLedgerEntry[]): void {
    if (entries.length === 0) return;
    const tx = this.db.transaction(() => this.insertQualityRows(entries));
    tx();
  }

  /** Query quality-ledger rows, newest-updated first. Read-only. */
  getQualityLedger(opts: QualityLedgerQuery = {}): QualityLedgerEntry[] {
    const clauses: string[] = [];
    const params: Array<string | number> = [];
    if (opts.sessionId) {
      clauses.push('session_id = ?');
      params.push(qualityLabel(opts.sessionId, 128, 'unknown'));
    }
    if (opts.client) {
      clauses.push('client = ?');
      params.push(normalizeClient(opts.client));
    }
    if (opts.projectId) {
      clauses.push('project_id = ?');
      params.push(privacySafeProjectId(opts.projectId));
    }
    if (opts.since) {
      clauses.push('updated_at >= ?');
      params.push(opts.since);
    }
    if (opts.until) {
      clauses.push('updated_at <= ?');
      params.push(opts.until);
    }
    const where = clauses.length > 0 ? `WHERE ${clauses.join(' AND ')}` : '';
    const rawLimit = opts.limit;
    const limit =
      typeof rawLimit === 'number' && Number.isFinite(rawLimit) && rawLimit > 0
        ? Math.min(Math.floor(rawLimit), 100_000)
        : 10_000;
    const rows = this.db
      .prepare(
        `SELECT ${QUALITY_SELECT_COLUMNS} FROM quality_ledger ${where}
         ORDER BY updated_at DESC, session_id ASC, tool ASC LIMIT ?`,
      )
      .all(...params, limit) as QualityLedgerRow[];
    return rows.map(qualityRowToEntry);
  }

  /**
   * Delete quality rows whose `updated_at` predates the retention horizon.
   * Defaults to {@link QUALITY_LEDGER_RETENTION_DAYS}. Returns rows removed.
   */
  pruneQualityLedger(opts: { now?: Date; retentionDays?: number } = {}): number {
    const now = opts.now ?? new Date();
    const days =
      typeof opts.retentionDays === 'number' && Number.isFinite(opts.retentionDays)
        ? Math.max(0, opts.retentionDays)
        : QUALITY_LEDGER_RETENTION_DAYS;
    const cutoff = new Date(now.getTime() - days * 86_400_000).toISOString();
    const info = this.db.prepare('DELETE FROM quality_ledger WHERE updated_at < ?').run(cutoff);
    return Number(info.changes ?? 0);
  }

  // --- Query methods ---

  /** Get session analytics for a period */
  getSessionAnalytics(opts: {
    projectPath?: string;
    period?: 'today' | 'week' | 'month' | 'all';
    sessionId?: string;
  }): {
    sessions_count: number;
    totals: {
      input_tokens: number;
      output_tokens: number;
      cache_read_tokens: number;
      cache_create_tokens: number;
      tool_calls: number;
      estimated_cost_usd: number;
    };
    by_tool_server: Record<string, { calls: number; output_tokens_est: number; pct: number }>;
    top_tools: { name: string; calls: number; output_tokens_est: number }[];
    top_files: { path: string; reads: number; tokens_est: number }[];
    models_used: Record<string, { sessions: number; tokens: number }>;
    cache_hit_rate: CacheHitRateBreakdown;
  } {
    let dateFilter = '';
    if (opts.sessionId) {
      dateFilter = `AND s.id = '${opts.sessionId}'`;
    } else if (opts.period && opts.period !== 'all') {
      const now = new Date();
      let since: Date;
      if (opts.period === 'today') {
        since = new Date(now.getFullYear(), now.getMonth(), now.getDate());
      } else if (opts.period === 'week') {
        since = new Date(now.getTime() - 7 * 86400000);
      } else {
        since = new Date(now.getTime() - 30 * 86400000);
      }
      dateFilter = `AND s.started_at >= '${since.toISOString()}'`;
    }

    const projectFilter = opts.projectPath ? `AND s.project_path = '${opts.projectPath}'` : '';
    const where = `WHERE 1=1 ${dateFilter} ${projectFilter}`;
    // Same filter, expressed as a `tool_calls.session_id IN (SELECT id FROM
    // sessions ...)` subquery instead of `JOIN sessions`. Measured on this
    // project's own analytics DB (955 sessions / 75505 tool_calls): the plain
    // JOIN makes SQLite `SCAN tc` (all 75505 rows) with one indexed
    // point-lookup into `sessions` per row (~16-18ms/call). The `IN`
    // subquery form lets SQLite filter the small `sessions` table first and
    // then `SEARCH tc USING INDEX idx_tc_session (session_id=?)` — only
    // touching matching rows (~0.9-3ms/call, 5-20x faster depending on query
    // shape). Both forms are semantically identical (inner join on an FK
    // relationship); no `sessions` table columns are projected in these
    // three tool_calls-scoped queries, so the rewrite is a pure perf win.
    const sessionIdSubquery = `tc.session_id IN (SELECT s.id FROM sessions s ${where})`;

    // Sessions summary
    const summary = this.db
      .prepare(`
      SELECT COUNT(*) as cnt,
        COALESCE(SUM(input_tokens),0) as input_tokens,
        COALESCE(SUM(output_tokens),0) as output_tokens,
        COALESCE(SUM(cache_read_tokens),0) as cache_read_tokens,
        COALESCE(SUM(cache_create_tokens),0) as cache_create_tokens,
        COALESCE(SUM(tool_call_count),0) as tool_calls
      FROM sessions s ${where}
    `)
      .get() as {
      cnt: number;
      input_tokens: number;
      output_tokens: number;
      cache_read_tokens: number;
      cache_create_tokens: number;
      tool_calls: number;
    };

    const inputCost =
      (summary.input_tokens * 3 +
        summary.cache_read_tokens * 0.3 +
        summary.cache_create_tokens * 3.75) /
      1_000_000;
    const outputCost = (summary.output_tokens * 15) / 1_000_000;
    const estimatedCost = Math.round((inputCost + outputCost) * 100) / 100;

    // By tool server
    const serverRows = this.db
      .prepare(`
      SELECT tc.tool_server, COUNT(*) as calls, COALESCE(SUM(tc.output_tokens_estimate),0) as output_tokens_est
      FROM tool_calls tc WHERE ${sessionIdSubquery}
      GROUP BY tc.tool_server ORDER BY calls DESC
    `)
      .all() as { tool_server: string; calls: number; output_tokens_est: number }[];

    const totalCalls = serverRows.reduce((s: number, r) => s + r.calls, 0);
    const byServer: Record<string, { calls: number; output_tokens_est: number; pct: number }> = {};
    for (const r of serverRows) {
      byServer[r.tool_server] = {
        calls: r.calls,
        output_tokens_est: r.output_tokens_est,
        pct: totalCalls > 0 ? Math.round((r.calls / totalCalls) * 100) : 0,
      };
    }

    // Top tools
    const topTools = this.db
      .prepare(`
      SELECT tc.tool_name as name, COUNT(*) as calls, COALESCE(SUM(tc.output_tokens_estimate),0) as output_tokens_est
      FROM tool_calls tc WHERE ${sessionIdSubquery}
      GROUP BY tc.tool_name ORDER BY output_tokens_est DESC LIMIT 15
    `)
      .all() as { name: string; calls: number; output_tokens_est: number }[];

    // Top files
    const topFiles = this.db
      .prepare(`
      SELECT tc.target_file as path, COUNT(*) as reads, COALESCE(SUM(tc.output_tokens_estimate),0) as tokens_est
      FROM tool_calls tc WHERE ${sessionIdSubquery}
      AND tc.target_file IS NOT NULL
      GROUP BY tc.target_file ORDER BY tokens_est DESC LIMIT 15
    `)
      .all() as { path: string; reads: number; tokens_est: number }[];

    // Models used & cache hit rate per model / provider
    const modelRows = this.db
      .prepare(`
      SELECT
        model,
        COUNT(DISTINCT id) as sessions,
        COALESCE(SUM(input_tokens + output_tokens),0) as tokens,
        COALESCE(SUM(input_tokens),0) as input_tokens,
        COALESCE(SUM(cache_read_tokens),0) as cache_read_tokens,
        COALESCE(SUM(cache_create_tokens),0) as cache_create_tokens
      FROM sessions s ${where} AND model IS NOT NULL AND model != ''
      GROUP BY model
    `)
      .all() as {
      model: string;
      sessions: number;
      tokens: number;
      input_tokens: number;
      cache_read_tokens: number;
      cache_create_tokens: number;
    }[];

    const modelsUsed: Record<string, { sessions: number; tokens: number }> = {};
    const byModelHitRate: Record<string, number> = {};
    const providerTotals: Record<string, { input: number; read: number; create: number }> = {};

    for (const r of modelRows) {
      modelsUsed[r.model] = { sessions: r.sessions, tokens: r.tokens };
      byModelHitRate[r.model] = computeCacheHitRate({
        inputTokens: r.input_tokens,
        cacheReadTokens: r.cache_read_tokens,
        cacheCreateTokens: r.cache_create_tokens,
      });

      const family = classifyCacheProviderFamily(r.model);
      if (!providerTotals[family]) {
        providerTotals[family] = { input: 0, read: 0, create: 0 };
      }
      providerTotals[family].input += r.input_tokens;
      providerTotals[family].read += r.cache_read_tokens;
      providerTotals[family].create += r.cache_create_tokens;
    }

    const byProviderHitRate: Record<string, number> = {};
    for (const [family, tot] of Object.entries(providerTotals)) {
      byProviderHitRate[family] = computeCacheHitRate({
        inputTokens: tot.input,
        cacheReadTokens: tot.read,
        cacheCreateTokens: tot.create,
      });
    }

    const blendedHitRate = computeCacheHitRate({
      inputTokens: summary.input_tokens,
      cacheReadTokens: summary.cache_read_tokens,
      cacheCreateTokens: summary.cache_create_tokens,
    });

    return {
      sessions_count: summary.cnt,
      totals: {
        input_tokens: summary.input_tokens,
        output_tokens: summary.output_tokens,
        cache_read_tokens: summary.cache_read_tokens,
        cache_create_tokens: summary.cache_create_tokens,
        tool_calls: summary.tool_calls,
        estimated_cost_usd: estimatedCost,
      },
      cache_hit_rate: {
        blended: blendedHitRate,
        by_model: byModelHitRate,
        by_provider: byProviderHitRate,
      },
      by_tool_server: byServer,
      top_tools: topTools,
      top_files: topFiles,
      models_used: modelsUsed,
    };
  }

  /** Get all tool calls for optimization analysis */
  getToolCallsForOptimization(opts: {
    projectPath?: string;
    period?: 'today' | 'week' | 'month' | 'all';
    sessionId?: string;
  }): ToolCallRow[] {
    let dateFilter = '';
    if (opts.sessionId) {
      dateFilter = `AND s.id = '${opts.sessionId}'`;
    } else if (opts.period && opts.period !== 'all') {
      const now = new Date();
      let since: Date;
      if (opts.period === 'today')
        since = new Date(now.getFullYear(), now.getMonth(), now.getDate());
      else if (opts.period === 'week') since = new Date(now.getTime() - 7 * 86400000);
      else since = new Date(now.getTime() - 30 * 86400000);
      dateFilter = `AND s.started_at >= '${since.toISOString()}'`;
    }
    const projectFilter = opts.projectPath ? `AND s.project_path = '${opts.projectPath}'` : '';

    // See the comment on `sessionIdSubquery` in getSessionAnalytics — same
    // IN-subquery rewrite (measured ~5x faster than JOIN sessions on this
    // project's own analytics DB: ~15.8ms/call -> ~3.1ms/call).
    return this.db
      .prepare(`
      SELECT tc.tool_name, tc.tool_server, tc.tool_short_name, tc.target_file,
        tc.output_size_chars, tc.output_tokens_estimate, tc.session_id, tc.is_error,
        tc.input_snippet, tc.semantic_degraded
      FROM tool_calls tc
      WHERE tc.session_id IN (SELECT s.id FROM sessions s WHERE 1=1 ${dateFilter} ${projectFilter})
      ORDER BY tc.timestamp
    `)
      .all() as ToolCallRow[];
  }

  /** Get usage trends (daily aggregation) */
  getUsageTrends(days: number = 30): {
    date: string;
    sessions: number;
    tokens: number;
    cost_usd: number;
    tool_calls: number;
    cache_hit_rate: number;
    cache_hit_rate_by_provider: Record<string, number>;
  }[] {
    const since = new Date(Date.now() - days * 86400000).toISOString();
    const rows = this.db
      .prepare(`
      SELECT DATE(started_at) as date,
        model,
        COUNT(*) as sessions,
        COALESCE(SUM(input_tokens + output_tokens),0) as tokens,
        COALESCE(SUM(input_tokens),0) as input_tokens,
        COALESCE(SUM(output_tokens),0) as output_tokens,
        COALESCE(SUM(cache_read_tokens),0) as cache_read_tokens,
        COALESCE(SUM(cache_create_tokens),0) as cache_create_tokens,
        COALESCE(SUM(tool_call_count),0) as tool_calls
      FROM sessions WHERE started_at >= ?
      GROUP BY DATE(started_at), model ORDER BY date
    `)
      .all(since) as {
      date: string;
      model: string | null;
      sessions: number;
      tokens: number;
      input_tokens: number;
      output_tokens: number;
      cache_read_tokens: number;
      cache_create_tokens: number;
      tool_calls: number;
    }[];

    const daysMap = new Map<
      string,
      {
        date: string;
        sessions: number;
        tokens: number;
        input_tokens: number;
        output_tokens: number;
        cache_read_tokens: number;
        cache_create_tokens: number;
        tool_calls: number;
        providerTotals: Record<string, { input: number; read: number; create: number }>;
      }
    >();

    for (const r of rows) {
      let d = daysMap.get(r.date);
      if (!d) {
        d = {
          date: r.date,
          sessions: 0,
          tokens: 0,
          input_tokens: 0,
          output_tokens: 0,
          cache_read_tokens: 0,
          cache_create_tokens: 0,
          tool_calls: 0,
          providerTotals: {},
        };
        daysMap.set(r.date, d);
      }
      d.sessions += r.sessions;
      d.tokens += r.tokens ?? 0;
      d.input_tokens += r.input_tokens ?? 0;
      d.output_tokens += r.output_tokens ?? 0;
      d.cache_read_tokens += r.cache_read_tokens ?? 0;
      d.cache_create_tokens += r.cache_create_tokens ?? 0;
      d.tool_calls += r.tool_calls ?? 0;

      const family = classifyCacheProviderFamily(r.model);
      if (!d.providerTotals[family]) {
        d.providerTotals[family] = { input: 0, read: 0, create: 0 };
      }
      d.providerTotals[family].input += r.input_tokens ?? 0;
      d.providerTotals[family].read += r.cache_read_tokens ?? 0;
      d.providerTotals[family].create += r.cache_create_tokens ?? 0;
    }

    const result: {
      date: string;
      sessions: number;
      tokens: number;
      cost_usd: number;
      tool_calls: number;
      cache_hit_rate: number;
      cache_hit_rate_by_provider: Record<string, number>;
    }[] = [];

    for (const d of daysMap.values()) {
      const cost_usd =
        Math.round(
          ((d.input_tokens * 3.0 +
            d.cache_read_tokens * 0.3 +
            d.cache_create_tokens * 3.75 +
            d.output_tokens * 15.0) /
            1000000.0) *
            100,
        ) / 100;

      const cache_hit_rate = computeCacheHitRate({
        inputTokens: d.input_tokens,
        cacheReadTokens: d.cache_read_tokens,
        cacheCreateTokens: d.cache_create_tokens,
      });

      const cache_hit_rate_by_provider: Record<string, number> = {};
      for (const [family, tot] of Object.entries(d.providerTotals)) {
        cache_hit_rate_by_provider[family] = computeCacheHitRate({
          inputTokens: tot.input,
          cacheReadTokens: tot.read,
          cacheCreateTokens: tot.create,
        });
      }

      result.push({
        date: d.date,
        sessions: d.sessions,
        tokens: d.tokens,
        cost_usd,
        tool_calls: d.tool_calls,
        cache_hit_rate,
        cache_hit_rate_by_provider,
      });
    }

    return result;
  }

  /** Get synced session count */
  getSyncStats(): { sessions: number; tool_calls: number; files_synced: number } {
    const cnt = (stmt: string) =>
      (this.db.prepare(stmt).get() as { cnt: number } | undefined)?.cnt ?? 0;
    return {
      sessions: cnt('SELECT COUNT(*) as cnt FROM sessions'),
      tool_calls: cnt('SELECT COUNT(*) as cnt FROM tool_calls'),
      files_synced: cnt('SELECT COUNT(*) as cnt FROM sync_state'),
    };
  }

  /**
   * Ingestion watermark: when the most recently parsed session log was
   * absorbed, and how many log files are tracked. Consumers compare
   * `parsed_at` against the newest session log mtime on disk to tell a
   * current reading from a stale one — see TRA-695.
   */
  getIngestionWatermark(): { parsed_at: string | null; files_tracked: number } {
    const row = this.db
      .prepare('SELECT MAX(parsed_at) as parsed_at, COUNT(*) as cnt FROM sync_state')
      .get() as { parsed_at: string | null; cnt: number } | undefined;
    return { parsed_at: row?.parsed_at ?? null, files_tracked: row?.cnt ?? 0 };
  }

  close(): void {
    this.db.close();
  }
}
