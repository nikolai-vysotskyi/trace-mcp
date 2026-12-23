/**
 * Tests for src/api/quality-routes.ts (GET /api/projects/quality).
 *
 * Covers HTTP validation (direct handler + delegation through
 * handleProjectStatsRequest), empty/unindexed degradation, routing /
 * recent-run / evidence aggregation, DB quality metrics, freshness seams,
 * budget alerts, savings mapping and window clamping.
 */

import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

import { initializeDatabase } from '../../src/db/schema.js';
import { REGISTRY_PATH } from '../../src/global.js';
import {
  buildProjectQuality,
  handleProjectQualityRequest,
  PROJECT_QUALITY_ROUTE_PATH,
  STALE_AFTER_MS,
  type ProjectQualityContext,
  type ProjectQualityPayload,
} from '../../src/api/quality-routes.js';
import { handleProjectStatsRequest } from '../../src/api/project-stats-routes.js';
import type { JournalEntryForStats } from '../../src/api/journal-stats-routes.js';

const NOW = 1_900_000_000_000;

type Db = ReturnType<typeof initializeDatabase>;
type Savings = NonNullable<ProjectQualityPayload['savings']>;

// ────────────────────────────────────────────────────────────────────────
// Seeding helpers (registry at REGISTRY_PATH, restored on cleanup)
// ────────────────────────────────────────────────────────────────────────

interface SeededProject {
  projectRoot: string;
  dbPath: string;
  cleanup: () => void;
}

interface SeedOpts {
  withDb?: boolean;
  lastIndexed?: string | null;
  seedDb?: (db: Db) => void;
  register?: boolean;
}

function seedProject(opts: SeedOpts = {}): SeededProject {
  const projectName = `proj-${Math.random().toString(36).slice(2, 10)}`;
  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), `trace-mcp-quality-${projectName}-`));
  const projectRoot = path.join(tmpRoot, 'project');
  fs.mkdirSync(projectRoot, { recursive: true });

  const indexDir = path.join(tmpRoot, 'index');
  fs.mkdirSync(indexDir, { recursive: true });
  const dbPath = path.join(indexDir, `${projectName}.db`);

  if (opts.withDb) {
    const db = initializeDatabase(dbPath);
    try {
      db.pragma('foreign_keys = OFF');
      opts.seedDb?.(db);
    } finally {
      db.close();
    }
  }

  const register = opts.register !== false;
  let prior: string | null = null;
  if (register) {
    fs.mkdirSync(path.dirname(REGISTRY_PATH), { recursive: true });
    if (fs.existsSync(REGISTRY_PATH)) {
      prior = fs.readFileSync(REGISTRY_PATH, 'utf-8');
    }
    let registry: { version: 1; projects: Record<string, unknown> };
    try {
      registry = prior ? (JSON.parse(prior) as typeof registry) : { version: 1, projects: {} };
      if (registry.version !== 1) registry = { version: 1, projects: {} };
      if (!registry.projects || typeof registry.projects !== 'object') {
        registry.projects = {};
      }
    } catch {
      registry = { version: 1, projects: {} };
    }
    registry.projects[projectRoot] = {
      name: projectName,
      root: projectRoot,
      dbPath,
      lastIndexed: 'lastIndexed' in opts ? (opts.lastIndexed ?? null) : new Date().toISOString(),
      addedAt: new Date().toISOString(),
    };
    fs.writeFileSync(REGISTRY_PATH, JSON.stringify(registry, null, 2));
  }

  const cleanup = () => {
    try {
      if (register) {
        if (prior !== null) {
          fs.writeFileSync(REGISTRY_PATH, prior);
        } else if (fs.existsSync(REGISTRY_PATH)) {
          try {
            const live = JSON.parse(fs.readFileSync(REGISTRY_PATH, 'utf-8')) as typeof registry;
            if (live?.projects) delete live.projects[projectRoot];
            fs.writeFileSync(REGISTRY_PATH, JSON.stringify(live, null, 2));
          } catch {
            /* best-effort */
          }
        }
      }
    } catch {
      /* best-effort */
    }
    try {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    } catch {
      /* best-effort */
    }
  };

  return { projectRoot, dbPath, cleanup };
}

function seedMinimalDb(db: Db, indexedAt = '2026-01-01 00:00:00'): void {
  db.pragma('foreign_keys = OFF');
  db.prepare(
    `INSERT INTO files (path, language, status, indexed_at, byte_length)
     VALUES (?, 'typescript', 'ok', ?, 100)`,
  ).run('src/a.ts', indexedAt);
}

function seedQualityDb(db: Db): void {
  db.pragma('foreign_keys = OFF');
  const insertFile = db.prepare(
    `INSERT INTO files (path, language, status, indexed_at, byte_length)
     VALUES (?, 'typescript', ?, ?, 100)`,
  );
  const fileA = insertFile.run('src/a.ts', 'ok', '2026-06-01 12:34:56').lastInsertRowid as number;
  const fileB = insertFile.run('src/b.ts', 'ok', '2026-05-01 00:00:00').lastInsertRowid as number;
  insertFile.run('src/gone.ts', 'stale', '2026-04-01 00:00:00');

  const insertSymbol = db.prepare(
    `INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end, line_start, cyclomatic)
     VALUES (?, ?, ?, 'function', 0, 10, 1, ?)`,
  );
  insertSymbol.run(fileA, 'sym-alpha', 'alpha', 15);
  insertSymbol.run(fileA, 'sym-beta', 'beta', 10);
  insertSymbol.run(fileB, 'sym-gamma', 'gamma', 3);
  insertSymbol.run(fileB, 'sym-delta', 'delta', null);

  const insertNode = db.prepare(
    `INSERT INTO nodes (id, node_type, ref_id) VALUES (?, 'symbol', ?)`,
  );
  for (let i = 1; i <= 5; i++) insertNode.run(i, 1000 + i);

  db.prepare(
    `INSERT OR IGNORE INTO edge_types (id, name, category) VALUES (999, 'calls', 'code')`,
  ).run();
  const insertEdge = db.prepare(
    `INSERT INTO edges (source_node_id, target_node_id, edge_type_id, resolution_tier, confidence)
     VALUES (?, ?, 999, ?, ?)`,
  );
  insertEdge.run(1, 2, 'ast_resolved', 0.9);
  insertEdge.run(2, 3, 'ast_resolved', 0.8);
  insertEdge.run(3, 4, 'text_matched', 0.6);
  insertEdge.run(4, 5, 'lsp_resolved', 1.0);

  const insertMeta = db.prepare('INSERT INTO repo_metadata (key, value) VALUES (?, ?)');
  insertMeta.run('index_head_sha', 'a'.repeat(40));
  insertMeta.run('index_truncated', '1');
  insertMeta.run('index_truncated_found', '120');
  insertMeta.run('index_truncated_limit', '100');
}

// ────────────────────────────────────────────────────────────────────────
// Journal ctx + entry helpers
// ────────────────────────────────────────────────────────────────────────

interface CtxRecorder {
  ctx: ProjectQualityContext;
  calls: Array<{ projectRoot: string; since?: number; until?: number }>;
}

function makeCtx(entries: JournalEntryForStats[] = [], recordingSince?: number): CtxRecorder {
  const calls: CtxRecorder['calls'] = [];
  const ctx: ProjectQualityContext = {
    journalStats: {
      listEntriesForProject: (projectRoot, since, until) => {
        calls.push({ projectRoot, since, until });
        return [...entries];
      },
      recordingSince: () => recordingSince,
    },
  };
  return { ctx, calls };
}

function entry(partial: Partial<JournalEntryForStats> & { tool: string }): JournalEntryForStats {
  return {
    ts: NOW - 1000,
    session_id: 's1',
    params_summary: '',
    result_count: 1,
    is_error: false,
    ...partial,
  };
}

function goodSavings(overrides: Partial<Savings> = {}): Savings {
  return {
    available: true,
    enough_data: true,
    calls: 100,
    tokens_saved: 50_000,
    reduction_pct: 62.5,
    usd_saved: 0.2,
    price_model: 'claude-opus-5-5',
    price_per_mtok_usd: 4,
    model_source: 'reference',
    redirect_active: true,
    min_measured_calls: 25,
    since: '2026-01-01',
    ...overrides,
  };
}

function budgetEntries(count: number): JournalEntryForStats[] {
  return Array.from({ length: count }, (_, i) =>
    entry({
      tool: 'get_task_context',
      ts: NOW - 10_000 + i * 100,
      session_id: 'budget-session',
      params_summary: `q${i}`,
    }),
  );
}

// ────────────────────────────────────────────────────────────────────────
// HTTP invoke helper (no socket)
// ────────────────────────────────────────────────────────────────────────

type QualityHandler = (
  req: http.IncomingMessage,
  res: http.ServerResponse,
  url: URL,
  ctx: ProjectQualityContext,
) => boolean;

function invoke(
  handler: QualityHandler,
  method: string,
  urlStr: string,
  ctx: ProjectQualityContext,
): { handled: boolean; status: number; headers: Record<string, string>; body: string } {
  let status = 0;
  let headers: Record<string, string> = {};
  let body = '';
  const res = {
    writeHead(code: number, hdrs?: Record<string, string>) {
      status = code;
      headers = hdrs ?? {};
    },
    end(chunk?: string) {
      body = chunk ?? '';
    },
  };
  const handled = handler(
    { method, url: urlStr, headers: {} } as never,
    res as never,
    new URL(urlStr, 'http://localhost'),
    ctx,
  );
  return { handled, status, headers, body };
}

let seeded: SeededProject | null = null;

afterEach(() => {
  if (seeded) seeded.cleanup();
  seeded = null;
});

// ────────────────────────────────────────────────────────────────────────
// 1. HTTP validation — direct handler and stats delegation
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — HTTP validation', () => {
  it('exports the route path constant', () => {
    expect(PROJECT_QUALITY_ROUTE_PATH).toBe('/api/projects/quality');
    expect(STALE_AFTER_MS).toBe(86_400_000);
  });

  it('returns false for unrelated paths (direct handler)', () => {
    const { ctx } = makeCtx();
    const r = invoke(handleProjectQualityRequest, 'GET', '/nope?project=/x', ctx);
    expect(r.handled).toBe(false);
  });

  it('400 missing project, 400 invalid window, 405 POST — direct handler', () => {
    const { ctx } = makeCtx();

    const missing = invoke(handleProjectQualityRequest, 'GET', PROJECT_QUALITY_ROUTE_PATH, ctx);
    expect(missing.handled).toBe(true);
    expect(missing.status).toBe(400);
    expect(JSON.parse(missing.body)).toEqual({ error: 'project query param is required' });

    const badWindow = invoke(
      handleProjectQualityRequest,
      'GET',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/x&window=24h`,
      ctx,
    );
    expect(badWindow.status).toBe(400);
    expect(JSON.parse(badWindow.body)).toEqual({
      error: 'window must be a positive integer number of milliseconds',
      got: '24h',
    });

    const post = invoke(
      handleProjectQualityRequest,
      'POST',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/x`,
      ctx,
    );
    expect(post.handled).toBe(true);
    expect(post.status).toBe(405);
    expect(JSON.parse(post.body)).toEqual({ error: 'Method not allowed' });
  });

  it('same validation through handleProjectStatsRequest delegation', () => {
    const { ctx } = makeCtx();

    const missing = invoke(handleProjectStatsRequest, 'GET', PROJECT_QUALITY_ROUTE_PATH, ctx);
    expect(missing.handled).toBe(true);
    expect(missing.status).toBe(400);
    expect(JSON.parse(missing.body)).toEqual({ error: 'project query param is required' });

    const badWindow = invoke(
      handleProjectStatsRequest,
      'GET',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/x&window=soon`,
      ctx,
    );
    expect(badWindow.status).toBe(400);
    expect(JSON.parse(badWindow.body)).toEqual({
      error: 'window must be a positive integer number of milliseconds',
      got: 'soon',
    });

    const post = invoke(
      handleProjectStatsRequest,
      'POST',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/x`,
      ctx,
    );
    expect(post.handled).toBe(true);
    expect(post.status).toBe(405);
    expect(JSON.parse(post.body)).toEqual({ error: 'Method not allowed' });
  });

  it('delegation GET succeeds on the quality path and full-stats still works', () => {
    seeded = seedProject({ withDb: true, seedDb: seedMinimalDb });
    const { ctx } = makeCtx();

    const quality = invoke(
      handleProjectStatsRequest,
      'GET',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=${encodeURIComponent(seeded.projectRoot)}`,
      ctx,
    );
    expect(quality.status).toBe(200);
    const payload = JSON.parse(quality.body) as ProjectQualityPayload;
    expect(payload.project).toBe(seeded.projectRoot);
    expect(payload.quality).not.toBeNull();

    const stats = invoke(
      handleProjectStatsRequest,
      'GET',
      `/api/projects/full-stats?project=${encodeURIComponent(seeded.projectRoot)}`,
      ctx,
    );
    expect(stats.status).toBe(200);
    const statsPayload = JSON.parse(stats.body) as { project: string; index: unknown };
    expect(statsPayload.project).toBe(seeded.projectRoot);
    expect(statsPayload.index).not.toBeNull();
  });
});

// ────────────────────────────────────────────────────────────────────────
// 2. Empty / unindexed project
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — empty/unindexed project', () => {
  it('registry entry with nonexistent db -> quality null + index_missing + no_activity', () => {
    seeded = seedProject({ withDb: false, lastIndexed: null });
    const payload = buildProjectQuality(seeded.projectRoot, makeCtx([], 12345).ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });

    expect(payload.quality).toBeNull();
    expect(payload.recording_since).toBe(12345);
    expect(payload.window_ms).toBe(86_400_000);
    expect(payload.window_end).toBe(NOW);
    expect(payload.activity).toEqual({
      total_calls: 0,
      task_runs: 0,
      context_runs: 0,
      error_calls: 0,
      error_rate: 0,
      context_share_pct: null,
    });
    expect(payload.recent_runs).toEqual([]);
    expect(payload.routing).toEqual([]);
    expect(payload.families).toEqual([
      { family: 'task', calls: 0, share_pct: null },
      { family: 'context', calls: 0, share_pct: null },
      { family: 'retrieval', calls: 0, share_pct: null },
      { family: 'other', calls: 0, share_pct: null },
    ]);
    expect(payload.evidence).toEqual({
      evidence_runs: 0,
      evidence_rate: null,
      zero_result_runs: 0,
      error_runs: 0,
      avg_sources_per_run: null,
      avg_result_tokens: null,
      context_success_rate: null,
    });
    expect(payload.freshness).toEqual({
      last_indexed: null,
      age_ms: null,
      stale_after_ms: STALE_AFTER_MS,
      index_age_stale: false,
      index_head_sha: null,
      current_head_sha: null,
      repo_is_stale: null,
    });
    expect(payload.alerts).toEqual([
      { code: 'index_missing', severity: 'warning' },
      { code: 'no_activity', severity: 'info' },
    ]);
  });

  it('unregistered project is also index_missing; recording_since defaults to null', () => {
    const payload = buildProjectQuality('/definitely/not/registered-quality-x', makeCtx().ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(payload.quality).toBeNull();
    expect(payload.recording_since).toBeNull();
    expect(payload.alerts.some((a) => a.code === 'index_missing')).toBe(true);
  });

  it('throwing journal context degrades to empty entries', () => {
    const throwing: ProjectQualityContext = {
      journalStats: {
        listEntriesForProject: () => {
          throw new Error('boom');
        },
      },
    };
    const payload = buildProjectQuality('/tmp/whatever-quality', throwing, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(payload.activity.total_calls).toBe(0);
    expect(payload.alerts.some((a) => a.code === 'no_activity')).toBe(true);
  });
});

// ────────────────────────────────────────────────────────────────────────
// 3. Routing / recent runs / evidence aggregation
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — aggregation', () => {
  it('routing, families, recent_runs and evidence metrics', () => {
    const entries: JournalEntryForStats[] = [
      entry({
        tool: 'get_task_context',
        ts: NOW - 8000,
        result_count: 3,
        result_tokens: 100,
        latency_ms: 100,
      }),
      entry({
        tool: 'get_task_context',
        ts: NOW - 7000,
        result_count: 2,
        result_tokens: 300,
        latency_ms: 300,
      }),
      entry({
        tool: 'get_feature_context',
        ts: NOW - 6000,
        result_count: 0,
        result_tokens: 50,
        latency_ms: 50,
      }),
      entry({
        tool: 'pack_context',
        ts: NOW - 5000,
        result_count: 5,
        result_tokens: 500,
        latency_ms: 200,
        is_error: true,
      }),
      entry({ tool: 'search', ts: NOW - 4000, result_count: 10, latency_ms: 10 }),
      entry({ tool: 'search', ts: NOW - 3000, result_count: 10, latency_ms: 20, is_error: true }),
      entry({ tool: 'search', ts: NOW - 2000, result_count: 10, latency_ms: 30 }),
      entry({ tool: 'some_unknown_tool', ts: NOW - 1000, result_count: 0 }),
    ];
    const payload = buildProjectQuality('/tmp/unindexed-agg', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });

    expect(payload.activity).toEqual({
      total_calls: 8,
      task_runs: 2,
      context_runs: 4,
      error_calls: 2,
      error_rate: 0.25,
      context_share_pct: 50,
    });
    expect(payload.families).toEqual([
      { family: 'task', calls: 2, share_pct: 25 },
      { family: 'context', calls: 2, share_pct: 25 },
      { family: 'retrieval', calls: 3, share_pct: 37.5 },
      { family: 'other', calls: 1, share_pct: 12.5 },
    ]);

    // Routing: calls desc, then tool asc; avg latency over finite >=0 samples.
    expect(payload.routing.map((r) => r.tool)).toEqual([
      'search',
      'get_task_context',
      'get_feature_context',
      'pack_context',
      'some_unknown_tool',
    ]);
    const byTool = new Map(payload.routing.map((r) => [r.tool, r]));
    expect(byTool.get('search')).toMatchObject({
      family: 'retrieval',
      calls: 3,
      share_pct: 37.5,
      avg_latency_ms: 20,
      error_count: 1,
    });
    expect(byTool.get('get_task_context')).toMatchObject({
      family: 'task',
      calls: 2,
      share_pct: 25,
      avg_latency_ms: 200,
      error_count: 0,
    });
    expect(byTool.get('some_unknown_tool')).toMatchObject({
      family: 'other',
      calls: 1,
      share_pct: 12.5,
      avg_latency_ms: 0,
      error_count: 0,
    });

    // Recent runs: only task/context families, newest first.
    expect(payload.recent_runs.map((r) => r.tool)).toEqual([
      'pack_context',
      'get_feature_context',
      'get_task_context',
      'get_task_context',
    ]);
    expect(payload.recent_runs.map((r) => r.has_evidence)).toEqual([false, false, true, true]);
    expect(payload.recent_runs[0]).toMatchObject({
      family: 'context',
      session_id: 's1',
      result_count: 5,
      result_tokens: 500,
      latency_ms: 200,
      is_error: true,
    });

    expect(payload.evidence).toEqual({
      evidence_runs: 2,
      evidence_rate: 0.5,
      zero_result_runs: 1,
      error_runs: 1,
      avg_sources_per_run: 2.5,
      avg_result_tokens: 238,
      context_success_rate: 0.75,
    });
  });

  it('recent_runs capped at 12 newest; routing capped at 15', () => {
    const contextRunEntries = Array.from({ length: 15 }, (_, i) =>
      entry({
        tool: 'get_task_context',
        ts: NOW - 20_000 + i * 1000,
        params_summary: `run-${i}`,
      }),
    );
    const recentPayload = buildProjectQuality(
      '/tmp/unindexed-cap',
      makeCtx(contextRunEntries).ctx,
      {
        now: NOW,
        savings: goodSavings(),
        currentHeadSha: null,
      },
    );
    expect(recentPayload.recent_runs).toHaveLength(12);
    expect(recentPayload.recent_runs[0]?.params_summary).toBe('run-14');
    expect(recentPayload.recent_runs[11]?.params_summary).toBe('run-3');

    const otherEntries = Array.from({ length: 17 }, (_, i) =>
      entry({
        tool: `other_tool_${String(i).padStart(2, '0')}`,
        ts: NOW - 20_000 + i * 1000,
      }),
    );
    const routingPayload = buildProjectQuality('/tmp/unindexed-cap2', makeCtx(otherEntries).ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(routingPayload.routing).toHaveLength(15);
    expect(routingPayload.routing[0]?.tool).toBe('other_tool_00');
    expect(routingPayload.routing[14]?.tool).toBe('other_tool_14');
    expect(routingPayload.routing.every((r) => r.family === 'other')).toBe(true);
  });
});

// ────────────────────────────────────────────────────────────────────────
// 4. Quality DB metrics
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — quality metrics', () => {
  it('files/symbols/edges/confidence/tiers/hotspots/truncated + SQL last_indexed wins over registry', () => {
    seeded = seedProject({
      withDb: true,
      lastIndexed: '2026-07-01T00:00:00.000Z',
      seedDb: seedQualityDb,
    });
    const nowQ = Date.parse('2026-06-01T13:34:56.000Z');
    const payload = buildProjectQuality(seeded.projectRoot, makeCtx().ctx, {
      now: nowQ,
      savings: goodSavings(),
      currentHeadSha: null,
    });

    expect(payload.quality).not.toBeNull();
    expect(payload.quality?.files).toBe(2); // status='ok' only (2 of 3 rows)
    expect(payload.quality?.symbols).toBe(4);
    expect(payload.quality?.edges).toBe(4);
    expect(payload.quality?.last_indexed).toBe('2026-06-01T12:34:56.000Z');
    expect(payload.quality?.edge_confidence).toBe(0.825);
    expect(payload.quality?.resolution_tiers).toEqual([
      { tier: 'ast_resolved', edges: 2, share_pct: 50 },
      { tier: 'lsp_resolved', edges: 1, share_pct: 25 },
      { tier: 'text_matched', edges: 1, share_pct: 25 },
    ]);
    expect(payload.quality?.complexity_hotspots).toBe(2); // cyclomatic 15 and 10
    expect(payload.quality?.truncated).toEqual({ found: 120, limit: 100 });
    expect(payload.freshness.last_indexed).toBe('2026-06-01T12:34:56.000Z');
    expect(payload.freshness.age_ms).toBe(3_600_000);
    expect(payload.freshness.index_head_sha).toBe('a'.repeat(40));

    const truncatedAlert = payload.alerts.find((a) => a.code === 'index_truncated');
    expect(truncatedAlert).toMatchObject({
      severity: 'warning',
      value: 120,
      value2: 100,
    });
  });

  it('truncated proof rule: needs found>limit>0 and flag 0/1', () => {
    const cases: Array<{
      meta: Array<[string, string]>;
      expected: { found: number; limit: number } | null;
    }> = [
      {
        meta: [
          ['index_truncated', '1'],
          ['index_truncated_found', '50'],
          ['index_truncated_limit', '100'],
        ],
        expected: null,
      },
      {
        meta: [
          ['index_truncated_found', '120'],
          ['index_truncated_limit', '100'],
        ],
        expected: null,
      },
      {
        meta: [
          ['index_truncated', '0'],
          ['index_truncated_found', '120'],
          ['index_truncated_limit', '100'],
        ],
        expected: { found: 120, limit: 100 },
      },
    ];

    for (const c of cases) {
      seeded?.cleanup();
      seeded = seedProject({
        withDb: true,
        lastIndexed: null,
        seedDb: (db) => {
          seedMinimalDb(db);
          const insertMeta = db.prepare('INSERT INTO repo_metadata (key, value) VALUES (?, ?)');
          for (const [k, v] of c.meta) insertMeta.run(k, v);
        },
      });
      const payload = buildProjectQuality(seeded.projectRoot, makeCtx().ctx, {
        now: NOW,
        savings: goodSavings(),
        currentHeadSha: null,
      });
      expect(payload.quality?.truncated).toEqual(c.expected);
    }
  });
});

// ────────────────────────────────────────────────────────────────────────
// 5. Freshness
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — freshness', () => {
  it('index_old when SQL MAX(indexed_at) is older than STALE_AFTER_MS even if registry is fresh', () => {
    const oldIso = '2025-01-01T00:00:00.000Z';
    const nowF = Date.parse(oldIso) + 2 * STALE_AFTER_MS;
    // Registry was stamped recently, but incremental indexing only touched
    // files.indexed_at — SQL must win and still flag the index as old.
    seeded = seedProject({
      withDb: true,
      lastIndexed: new Date(nowF - 1000).toISOString(),
      seedDb: (db) => seedMinimalDb(db, '2025-01-01 00:00:00'),
    });
    const payload = buildProjectQuality(seeded.projectRoot, makeCtx().ctx, {
      now: nowF,
      savings: goodSavings(),
      currentHeadSha: null,
    });

    expect(payload.quality?.last_indexed).toBe(oldIso);
    expect(payload.freshness.last_indexed).toBe(oldIso);
    expect(payload.freshness.age_ms).toBe(2 * STALE_AFTER_MS);
    expect(payload.freshness.index_age_stale).toBe(true);
    expect(payload.alerts.find((a) => a.code === 'index_old')).toMatchObject({
      severity: 'warning',
      value: 2 * STALE_AFTER_MS,
      threshold: STALE_AFTER_MS,
    });
  });

  it('falls back to registry last_indexed when SQL MAX(indexed_at) is null', () => {
    const oldIso = '2025-01-01T00:00:00.000Z';
    const nowF = Date.parse(oldIso) + 2 * STALE_AFTER_MS;
    seeded = seedProject({ withDb: true, lastIndexed: oldIso });
    const payload = buildProjectQuality(seeded.projectRoot, makeCtx().ctx, {
      now: nowF,
      savings: goodSavings(),
      currentHeadSha: null,
    });

    expect(payload.freshness.last_indexed).toBe(oldIso);
    expect(payload.freshness.age_ms).toBe(2 * STALE_AFTER_MS);
    expect(payload.freshness.index_age_stale).toBe(true);
    expect(payload.alerts.find((a) => a.code === 'index_old')).toMatchObject({
      severity: 'warning',
      value: 2 * STALE_AFTER_MS,
      threshold: STALE_AFTER_MS,
    });
  });

  it('git staleness via currentHeadSha seam: differs / equal / null', () => {
    const indexSha = 'a'.repeat(40);
    const otherSha = 'b'.repeat(40);
    const cases: Array<{
      current: string | null;
      repoIsStale: boolean | null;
      hasAlert: boolean;
    }> = [
      { current: otherSha, repoIsStale: true, hasAlert: true },
      { current: indexSha, repoIsStale: false, hasAlert: false },
      { current: null, repoIsStale: null, hasAlert: false },
    ];

    for (const c of cases) {
      seeded?.cleanup();
      seeded = seedProject({
        withDb: true,
        lastIndexed: new Date(NOW - 1000).toISOString(),
        seedDb: (db) => {
          seedMinimalDb(db);
          db.prepare('INSERT INTO repo_metadata (key, value) VALUES (?, ?)').run(
            'index_head_sha',
            indexSha,
          );
        },
      });
      const payload = buildProjectQuality(seeded.projectRoot, makeCtx().ctx, {
        now: NOW,
        savings: goodSavings(),
        currentHeadSha: c.current,
      });
      expect(payload.freshness.index_head_sha).toBe(indexSha);
      expect(payload.freshness.current_head_sha).toBe(c.current);
      expect(payload.freshness.repo_is_stale).toBe(c.repoIsStale);
      expect(payload.alerts.some((a) => a.code === 'index_git_stale')).toBe(c.hasAlert);
    }
  });
});

// ────────────────────────────────────────────────────────────────────────
// 6. Budget alerts
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — budget alerts', () => {
  // get_task_context raw cost is 8000 tokens (src/savings.ts RAW_COST_ESTIMATES).
  // Alert `threshold` is the next tier floor (pressure->100k, high->200k,
  // critical->200k); `value` is the observed max raw tokens per session.
  const cases = [
    { count: 7, code: 'budget_pressure', severity: 'info', value: 56_000, threshold: 100_000 },
    { count: 13, code: 'budget_high', severity: 'warning', value: 104_000, threshold: 200_000 },
    {
      count: 25,
      code: 'budget_critical',
      severity: 'critical',
      value: 200_000,
      threshold: 200_000,
    },
  ] as const;

  for (const c of cases) {
    it(`${c.count} get_task_context calls in one session -> ${c.code}`, () => {
      const payload = buildProjectQuality(
        '/tmp/unindexed-budget',
        makeCtx(budgetEntries(c.count)).ctx,
        { now: NOW, savings: goodSavings(), currentHeadSha: null },
      );
      const budgetAlerts = payload.alerts.filter((a) => a.code.startsWith('budget_'));
      expect(budgetAlerts).toHaveLength(1);
      expect(budgetAlerts[0]).toMatchObject({
        code: c.code,
        severity: c.severity,
        value: c.value,
        threshold: c.threshold,
      });
    });
  }
});

// ────────────────────────────────────────────────────────────────────────
// 7. Other alerts + ordering
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — other alerts', () => {
  it('context_errors when >=10% of context runs error', () => {
    const entries = [
      entry({ tool: 'get_feature_context', ts: NOW - 4000 }),
      entry({ tool: 'get_feature_context', ts: NOW - 3000 }),
      entry({ tool: 'get_feature_context', ts: NOW - 2000 }),
      entry({ tool: 'get_feature_context', ts: NOW - 1000, is_error: true, result_count: 0 }),
    ];
    const payload = buildProjectQuality('/tmp/unindexed-err', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(payload.alerts.find((a) => a.code === 'context_errors')).toMatchObject({
      severity: 'warning',
      value: 1,
      value2: 4,
    });
    expect(payload.alerts.some((a) => a.code === 'low_evidence')).toBe(false);
  });

  it('low_evidence when >=3 context runs and evidence_rate < 0.5', () => {
    const entries = Array.from({ length: 4 }, (_, i) =>
      entry({ tool: 'get_feature_context', ts: NOW - 4000 + i * 1000, result_count: 0 }),
    );
    const payload = buildProjectQuality('/tmp/unindexed-low', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(payload.evidence.evidence_rate).toBe(0);
    expect(payload.alerts.find((a) => a.code === 'low_evidence')).toMatchObject({
      severity: 'warning',
      value: 0,
      value2: 4,
    });
  });

  it('no_context_runs when there are calls but none are task/context', () => {
    const entries = [
      entry({ tool: 'search', ts: NOW - 2000 }),
      entry({ tool: 'search', ts: NOW - 1000 }),
    ];
    const payload = buildProjectQuality('/tmp/unindexed-nctx', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(payload.alerts.find((a) => a.code === 'no_context_runs')).toMatchObject({
      severity: 'info',
      value: 2,
    });
  });

  it('redirect_inactive and savings_insufficient from injected savings', () => {
    const entries = [entry({ tool: 'search', ts: NOW - 1000 })];

    const redirectPayload = buildProjectQuality('/tmp/unindexed-redir', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings({ redirect_active: false }),
      currentHeadSha: null,
    });
    expect(redirectPayload.alerts.find((a) => a.code === 'redirect_inactive')).toMatchObject({
      severity: 'info',
    });

    const insufficientPayload = buildProjectQuality('/tmp/unindexed-insuf', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings({ enough_data: false, calls: 7, min_measured_calls: 25 }),
      currentHeadSha: null,
    });
    expect(insufficientPayload.alerts.find((a) => a.code === 'savings_insufficient')).toMatchObject(
      {
        severity: 'info',
        value: 7,
        threshold: 25,
      },
    );
  });

  it('alert ordering: critical, then warnings (fixed rule order), then info', () => {
    const entries = budgetEntries(25).map((e, i) =>
      i < 3 ? { ...e, is_error: true, result_count: 0 } : e,
    );
    const payload = buildProjectQuality('/tmp/unindexed-order', makeCtx(entries).ctx, {
      now: NOW,
      savings: goodSavings({ enough_data: false, calls: 3, min_measured_calls: 25 }),
      currentHeadSha: null,
    });
    expect(payload.alerts.map((a) => a.code)).toEqual([
      'budget_critical',
      'index_missing',
      'context_errors',
      'savings_insufficient',
    ]);
    expect(payload.alerts.map((a) => a.severity)).toEqual([
      'critical',
      'warning',
      'warning',
      'info',
    ]);
  });
});

// ────────────────────────────────────────────────────────────────────────
// 8. Savings mapping
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — savings', () => {
  it('injected savings object is copied field-for-field', () => {
    const injected: Savings = {
      available: true,
      enough_data: true,
      calls: 4321,
      tokens_saved: 987_654,
      reduction_pct: 71.3,
      usd_saved: 3.95,
      price_model: 'claude-sonnet-5',
      price_per_mtok_usd: 2,
      model_source: 'detected',
      redirect_active: false,
      min_measured_calls: 25,
      since: '2025-12-24',
    };
    const payload = buildProjectQuality('/tmp/unindexed-savings', makeCtx().ctx, {
      now: NOW,
      savings: injected,
      currentHeadSha: null,
    });
    expect(payload.savings).toEqual(injected);
  });

  it('default buildSavingsReport path does not crash (object or null)', () => {
    const payload = buildProjectQuality('/tmp/unindexed-savings-default', makeCtx().ctx, {
      now: NOW,
      currentHeadSha: null,
    });
    expect(payload.savings === null || payload.savings.available === true).toBe(true);
    if (payload.savings !== null) {
      expect(typeof payload.savings.calls).toBe('number');
      expect(typeof payload.savings.price_model).toBe('string');
    }
  });
});

// ────────────────────────────────────────────────────────────────────────
// 9. Window handling
// ────────────────────────────────────────────────────────────────────────

describe('quality-routes — window handling', () => {
  it('handler accepts digit window, clamps to 7d, passes since/until bounds', () => {
    const recorder = makeCtx();
    const clamped = invoke(
      handleProjectQualityRequest,
      'GET',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/win&window=9999999999`,
      recorder.ctx,
    );
    expect(clamped.status).toBe(200);
    const clampedPayload = JSON.parse(clamped.body) as ProjectQualityPayload;
    expect(clampedPayload.window_ms).toBe(604_800_000);
    expect(recorder.calls[0]?.projectRoot).toBe('/tmp/win');
    expect((recorder.calls[0]?.until ?? 0) - (recorder.calls[0]?.since ?? 0)).toBe(604_800_000);

    const exact = invoke(
      handleProjectQualityRequest,
      'GET',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/win&window=3600000`,
      recorder.ctx,
    );
    const exactPayload = JSON.parse(exact.body) as ProjectQualityPayload;
    expect(exactPayload.window_ms).toBe(3_600_000);
    expect((recorder.calls[1]?.until ?? 0) - (recorder.calls[1]?.since ?? 0)).toBe(3_600_000);

    const zero = invoke(
      handleProjectQualityRequest,
      'GET',
      `${PROJECT_QUALITY_ROUTE_PATH}?project=/tmp/win&window=0`,
      recorder.ctx,
    );
    const zeroPayload = JSON.parse(zero.body) as ProjectQualityPayload;
    expect(zeroPayload.window_ms).toBe(1); // clamped to [1, max]
  });

  it('builder clamps windowMs and passes exact since/until for opts.now', () => {
    const recorder = makeCtx();
    const payload = buildProjectQuality('/tmp/win-builder', recorder.ctx, {
      now: NOW,
      windowMs: 999_999_999,
      savings: goodSavings(),
      currentHeadSha: null,
    });
    expect(payload.window_ms).toBe(604_800_000);
    expect(payload.window_end).toBe(NOW);
    expect(recorder.calls[0]).toEqual({
      projectRoot: '/tmp/win-builder',
      since: NOW - 604_800_000,
      until: NOW,
    });
  });
});
