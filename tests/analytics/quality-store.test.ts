import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { AnalyticsStore } from '../../src/analytics/analytics-store.js';
import type { ParsedSession } from '../../src/analytics/log-parser.js';
import type { QualityLedgerEntry } from '../../src/analytics/quality-ledger.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

function makeParsed(overrides: Partial<ParsedSession['summary']> = {}): ParsedSession {
  const sessionId = overrides.sessionId ?? 'sess-1';
  return {
    summary: {
      sessionId,
      projectPath: '/Users/alice/secret-repo',
      startedAt: '2026-04-01T10:00:00.000Z',
      endedAt: '2026-04-01T10:30:00.000Z',
      model: 'claude-sonnet-4-6',
      usage: { inputTokens: 1000, outputTokens: 200, cacheReadTokens: 0, cacheCreateTokens: 0 },
      toolCallCount: 3,
      client: 'claude-code',
      ...overrides,
    },
    toolCalls: [
      {
        toolId: 'tc-1',
        sessionId,
        timestamp: '2026-04-01T10:05:00.000Z',
        model: 'claude-sonnet-4-6',
        toolName: 'mcp__trace-mcp__search',
        toolServer: 'trace-mcp',
        toolShortName: 'search',
        inputParams: { query: 'secret-query' },
        inputSizeChars: 25,
      },
      {
        toolId: 'tc-2',
        sessionId,
        timestamp: '2026-04-01T10:10:00.000Z',
        model: 'claude-sonnet-4-6',
        toolName: 'mcp__trace-mcp__get_symbol',
        toolServer: 'trace-mcp',
        toolShortName: 'get_symbol',
        inputParams: { symbol_id: 'src/secret.ts::foo#function' },
        inputSizeChars: 40,
      },
      {
        toolId: 'tc-3',
        sessionId,
        timestamp: '2026-04-01T10:15:00.000Z',
        model: 'claude-sonnet-4-6',
        toolName: 'Read',
        toolServer: 'builtin',
        toolShortName: 'Read',
        inputParams: { file_path: 'src/secret.ts' },
        inputSizeChars: 30,
      },
    ],
    toolResults: new Map([
      [
        'tc-1',
        {
          toolId: 'tc-1',
          outputSizeChars: 700,
          isError: false,
          semanticDegraded: false,
          evidence: 'strong',
          confidence: 'unknown',
          freshness: 'fresh',
        },
      ],
      [
        'tc-2',
        {
          toolId: 'tc-2',
          outputSizeChars: 0,
          isError: true,
          semanticDegraded: false,
          evidence: 'none',
          confidence: 'low',
          freshness: 'unknown',
        },
      ],
      [
        'tc-3',
        {
          toolId: 'tc-3',
          outputSizeChars: 5000,
          isError: false,
          semanticDegraded: false,
        },
      ],
    ]),
  };
}

function entry(overrides: Partial<QualityLedgerEntry> = {}): QualityLedgerEntry {
  return {
    session_id: 'manual-session',
    project_id: 'proj-a',
    client: 'claude-code',
    tool: 'search',
    model: 'claude-sonnet-4-6',
    started_at: '2026-04-01T10:00:00.000Z',
    updated_at: '2026-04-01T10:00:00.000Z',
    calls: 1,
    failures: 0,
    retries: 0,
    tokens_served: 100,
    baseline_tokens: 600,
    tokens_saved: 500,
    evidence: { strong: 1, weak: 0, empty: 0, none: 0 },
    confidence: { high: 0, medium: 0, low: 0, unknown: 1 },
    freshness: { fresh: 0, stale: 0, unknown: 1 },
    ...overrides,
  };
}

describe('AnalyticsStore quality ledger', () => {
  let tmpDir: string;
  let dbPath: string;
  let store: AnalyticsStore;

  beforeEach(() => {
    tmpDir = createTmpDir('quality-store-');
    dbPath = path.join(tmpDir, 'analytics.db');
    store = new AnalyticsStore(dbPath);
  });

  afterEach(() => {
    try {
      store.close();
    } catch {
      /* already closed */
    }
    removeTmpDir(tmpDir);
  });

  it('writes per-session/per-tool quality rows on storeSession', () => {
    store.storeSession(makeParsed());
    const rows = store.getQualityLedger({ sessionId: 'sess-1' });
    expect(rows).toHaveLength(2); // trace calls only; native Read excluded
    const search = rows.find((r) => r.tool === 'search')!;
    expect(search.calls).toBe(1);
    expect(search.failures).toBe(0);
    expect(search.tokens_served).toBe(200); // ceil(700 / 3.5)
    expect(search.baseline_tokens).toBe(600);
    expect(search.tokens_saved).toBe(400);
    expect(search.client).toBe('claude-code');
    expect(search.model).toBe('claude-sonnet-4-6');
    expect(search.evidence).toEqual({ strong: 1, weak: 0, empty: 0, none: 0 });
    expect(search.freshness.fresh).toBe(1);

    const symbol = rows.find((r) => r.tool === 'get_symbol')!;
    expect(symbol.calls).toBe(1);
    expect(symbol.failures).toBe(1);
    expect(symbol.tokens_saved).toBe(0);
    expect(symbol.evidence.none).toBe(1);
    expect(symbol.confidence.low).toBe(1);
  });

  it('persists a hashed project id and never stores raw paths, queries or params', () => {
    store.storeSession(makeParsed());
    const rows = store.getQualityLedger({ sessionId: 'sess-1' });
    expect(rows[0]!.project_id).toMatch(/^[0-9a-f]{12}$/);
    const raw = (
      store as unknown as { db: { prepare: (sql: string) => { all: () => unknown[] } } }
    ).db
      .prepare('SELECT * FROM quality_ledger')
      .all();
    const serialized = JSON.stringify(raw);
    expect(serialized).not.toContain('/Users/alice');
    expect(serialized).not.toContain('secret-repo');
    expect(serialized).not.toContain('secret-query');
    expect(serialized).not.toContain('src/secret.ts');
    expect(serialized).toContain('claude-code');
    expect(serialized).toContain('search');
  });

  it('replaces rows idempotently when a session is re-stored', () => {
    store.storeSession(makeParsed());
    store.storeSession(makeParsed());
    const rows = store.getQualityLedger({ sessionId: 'sess-1' });
    expect(rows).toHaveLength(2);
    expect(rows.find((r) => r.tool === 'search')!.calls).toBe(1);

    // A changed session (one fewer trace call) replaces the old tool rows too.
    const changed = makeParsed();
    changed.toolCalls = changed.toolCalls.filter((tc) => tc.toolId !== 'tc-2');
    store.storeSession(changed);
    const after = store.getQualityLedger({ sessionId: 'sess-1' });
    expect(after.map((r) => r.tool)).toEqual(['search']);
  });

  it('filters by session, normalized client, hashed project path, time and limit', () => {
    store.storeSession(makeParsed({ sessionId: 's1', client: 'claude-code' }));
    store.storeSession(
      makeParsed({
        sessionId: 's2',
        client: 'Codex CLI',
        projectPath: '/Users/bob/other-repo',
      }),
    );
    store.recordQualityLedger([
      entry({
        session_id: 's3',
        client: 'orchestrator',
        project_id: 'proj-a',
        updated_at: '2026-05-02T00:00:00.000Z',
      }),
    ]);

    expect(store.getQualityLedger({ client: 'codex' }).every((r) => r.client === 'codex')).toBe(
      true,
    );
    expect(store.getQualityLedger({ client: 'Codex CLI' }).length).toBe(2);
    expect(store.getQualityLedger({ projectId: '/Users/bob/other-repo' }).length).toBe(2);
    expect(store.getQualityLedger({ sessionId: 's2' }).length).toBe(2);
    expect(
      store.getQualityLedger({ since: '2026-05-01T00:00:00.000Z' }).map((r) => r.session_id),
    ).toEqual(['s3']);
    expect(
      store
        .getQualityLedger({ until: '2026-04-30T23:59:59.999Z' })
        .every((r) => r.session_id !== 's3'),
    ).toBe(true);
    expect(store.getQualityLedger({ limit: 1 })).toHaveLength(1);
    expect(store.getQualityLedger({ client: 'nonsense-client' })).toHaveLength(0);
  });

  it('sanitizes manually recorded rows: hashes raw project paths, normalizes clients and clamps counts', () => {
    store.recordQualityLedger([
      entry({
        session_id: 'x'.repeat(200),
        project_id: '/Users/alice/secret-repo',
        client: 'Codex CLI' as never,
        tool: 't'.repeat(200),
        model: 'm'.repeat(200),
        calls: -5,
        failures: Number.NaN as never,
        tokens_served: 12.9,
        evidence: { strong: -1, weak: 2.7, empty: 0, none: 0 },
      }),
    ]);
    const [row] = store.getQualityLedger();
    expect(row!.session_id).toHaveLength(128);
    expect(row!.project_id).toMatch(/^[0-9a-f]{12}$/);
    expect(row!.client).toBe('codex');
    expect(row!.tool).toHaveLength(80);
    expect(row!.model).toHaveLength(80);
    expect(row!.calls).toBe(0);
    expect(row!.failures).toBe(0);
    expect(row!.tokens_served).toBe(12);
    expect(row!.evidence.strong).toBe(0);
    expect(row!.evidence.weak).toBe(2);
  });

  it('replaceQualityLedgerForSession replaces just that session atomically', () => {
    store.recordQualityLedger([
      entry({ session_id: 'keep', tool: 'search' }),
      entry({ session_id: 'swap', tool: 'search' }),
      entry({ session_id: 'swap', tool: 'get_symbol' }),
    ]);
    store.replaceQualityLedgerForSession('swap', [
      entry({ session_id: 'swap', tool: 'search', calls: 9 }),
    ]);
    expect(store.getQualityLedger({ sessionId: 'keep' })).toHaveLength(1);
    const swapped = store.getQualityLedger({ sessionId: 'swap' });
    expect(swapped).toHaveLength(1);
    expect(swapped[0]!.calls).toBe(9);
  });

  it('prunes quality rows past the retention horizon and keeps fresh rows', () => {
    const now = new Date('2026-06-01T00:00:00.000Z');
    const old = new Date(now.getTime() - 91 * 86_400_000).toISOString();
    const fresh = new Date(now.getTime() - 89 * 86_400_000).toISOString();
    store.recordQualityLedger([
      entry({ session_id: 'old-session', updated_at: old }),
      entry({ session_id: 'fresh-session', updated_at: fresh }),
    ]);
    expect(store.pruneQualityLedger({ now })).toBe(1);
    expect(store.getQualityLedger().map((r) => r.session_id)).toEqual(['fresh-session']);

    // Custom horizon: 100-day-old row goes, 89-day-old fresh row stays.
    store.recordQualityLedger([
      entry({
        session_id: 'aged',
        updated_at: new Date(now.getTime() - 100 * 86_400_000).toISOString(),
      }),
    ]);
    expect(store.pruneQualityLedger({ now, retentionDays: 95 })).toBe(1);
    expect(store.getQualityLedger().map((r) => r.session_id)).toEqual(['fresh-session']);
  });

  it('migrates a legacy analytics.db without the quality table and preserves existing data', () => {
    const legacyPath = path.join(tmpDir, 'legacy.db');
    const Database = (store as unknown as { db: { constructor: new (p: string) => any } }).db
      .constructor;
    const raw = new Database(legacyPath);
    raw.exec(`
      CREATE TABLE sessions (
        id TEXT PRIMARY KEY, project_path TEXT NOT NULL, started_at TEXT NOT NULL, ended_at TEXT,
        model TEXT, input_tokens INTEGER DEFAULT 0, output_tokens INTEGER DEFAULT 0,
        cache_read_tokens INTEGER DEFAULT 0, cache_create_tokens INTEGER DEFAULT 0,
        tool_call_count INTEGER DEFAULT 0, parsed_at TEXT NOT NULL
      );
      CREATE TABLE tool_calls (
        id TEXT NOT NULL, session_id TEXT NOT NULL REFERENCES sessions(id), timestamp TEXT NOT NULL,
        tool_name TEXT NOT NULL, tool_server TEXT NOT NULL, tool_short_name TEXT NOT NULL,
        input_size_chars INTEGER DEFAULT 0, output_size_chars INTEGER DEFAULT 0,
        output_tokens_estimate INTEGER DEFAULT 0, is_error INTEGER DEFAULT 0,
        target_file TEXT, model TEXT, input_snippet TEXT, semantic_degraded INTEGER NOT NULL DEFAULT 0
      );
      CREATE TABLE sync_state (file_path TEXT PRIMARY KEY, mtime_ms REAL NOT NULL, parsed_at TEXT NOT NULL);
      INSERT INTO sessions (id, project_path, started_at, parsed_at)
        VALUES ('legacy-1', '/legacy/project', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
    `);
    raw.pragma('user_version = 1');
    raw.close();

    const migrated = new AnalyticsStore(legacyPath);
    try {
      const db = (migrated as unknown as { db: any }).db;
      // Additive table exists and version is untouched (existing analytics schema path).
      expect(
        db
          .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name='quality_ledger'")
          .get(),
      ).toBeTruthy();
      expect(db.pragma('user_version', { simple: true })).toBe(1);
      expect(migrated.getSyncStats().sessions).toBe(1);
      expect(migrated.getQualityLedger()).toEqual([]);
      expect(migrated.getSessionAnalytics({ period: 'all' }).sessions_count).toBe(1);

      migrated.storeSession(makeParsed({ sessionId: 'new-sess' }));
      expect(migrated.getQualityLedger({ sessionId: 'new-sess' })).toHaveLength(2);
    } finally {
      migrated.close();
    }

    // Reopen: rows survive and opening is idempotent.
    const reopened = new AnalyticsStore(legacyPath);
    try {
      expect(reopened.getQualityLedger({ sessionId: 'new-sess' })).toHaveLength(2);
      expect(reopened.getSyncStats().sessions).toBe(2);
    } finally {
      reopened.close();
    }
  });
});
