import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { AnalyticsStore } from '../../src/analytics/analytics-store.js';
import type { ParsedSession } from '../../src/analytics/log-parser.js';
import {
  estimateQualityJsonTokens,
  type QualityLedgerEntry,
} from '../../src/analytics/quality-ledger.js';
import {
  readQualityLedger,
  readQualityLedgerReport,
  readQualityReceipt,
} from '../../src/analytics/quality-report.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

interface SeedCall {
  short: string;
  outChars: number;
  error?: boolean;
  semanticDegraded?: boolean;
  evidence?: 'strong' | 'weak' | 'empty' | 'none';
  confidence?: 'high' | 'medium' | 'low' | 'unknown';
  freshness?: 'fresh' | 'stale' | 'unknown';
}

function makeSession(
  id: string,
  projectPath: string,
  client: string | undefined,
  at: string,
  calls: SeedCall[],
): ParsedSession {
  const toolCalls = calls.map((c, i) => ({
    toolId: `${id}-tc-${i}`,
    sessionId: id,
    timestamp: at,
    model: 'claude-sonnet-4-6',
    toolName: `mcp__trace__${c.short}`,
    toolServer: 'trace',
    toolShortName: c.short,
    inputParams: { query: `${id}-${i}` },
    inputSizeChars: 20,
  }));
  const toolResults = new Map(
    calls.map((c, i) => [
      `${id}-tc-${i}`,
      {
        toolId: `${id}-tc-${i}`,
        outputSizeChars: c.outChars,
        isError: !!c.error,
        semanticDegraded: !!c.semanticDegraded,
        ...(c.evidence ? { evidence: c.evidence } : {}),
        ...(c.confidence ? { confidence: c.confidence } : {}),
        ...(c.freshness ? { freshness: c.freshness } : {}),
      },
    ]),
  );
  return {
    summary: {
      sessionId: id,
      projectPath,
      startedAt: at,
      endedAt: at,
      model: 'claude-sonnet-4-6',
      usage: { inputTokens: 100, outputTokens: 10, cacheReadTokens: 0, cacheCreateTokens: 0 },
      toolCallCount: calls.length,
      ...(client !== undefined ? { client } : {}),
    },
    toolCalls,
    toolResults,
  };
}

const NOW = new Date('2026-06-15T12:00:00.000Z');

describe('quality-report helpers', () => {
  let tmpDir: string;
  let store: AnalyticsStore;

  beforeEach(() => {
    tmpDir = createTmpDir('quality-report-');
    store = new AnalyticsStore(path.join(tmpDir, 'analytics.db'));
    store.storeSession(
      makeSession('s1', '/proj/a', 'claude-code', '2026-04-01T10:00:00.000Z', [
        {
          short: 'search',
          outChars: 700,
          evidence: 'strong',
          confidence: 'unknown',
          freshness: 'fresh',
        },
        { short: 'get_symbol', outChars: 350, evidence: 'strong', confidence: 'high' },
      ]),
    );
    store.storeSession(
      makeSession('s2', '/proj/b', 'Codex CLI', '2026-05-01T10:00:00.000Z', [
        { short: 'search', outChars: 70, error: true, evidence: 'none', confidence: 'low' },
        { short: 'register_edit', outChars: 350, evidence: 'strong' },
      ]),
    );
    store.storeSession(
      makeSession('s3', '/Users/x/.ao/data/worktrees/p/s', undefined, '2026-06-01T10:00:00.000Z', [
        {
          short: 'search',
          outChars: 350,
          semanticDegraded: true,
          evidence: 'weak',
          confidence: 'low',
        },
      ]),
    );
  });

  afterEach(() => {
    store.close();
    removeTmpDir(tmpDir);
  });

  it('readQualityLedger returns all rows newest-updated first', () => {
    const rows = readQualityLedger(store);
    expect(rows).toHaveLength(5);
    expect(rows[0]!.session_id).toBe('s3'); // newest updated_at
  });

  it('readQualityLedgerReport aggregates per client, tool and session', () => {
    const report = readQualityLedgerReport(store, { now: NOW, includeSessions: true });
    expect(report.totals.sessions).toBe(3);
    expect(report.totals.calls).toBe(5);
    expect(report.totals.failures).toBe(1);
    expect(Object.keys(report.by_client).sort()).toEqual(['claude-code', 'codex', 'orchestrator']);
    expect(report.by_client['claude-code'].calls).toBe(2);
    expect(report.by_client.codex.calls).toBe(2);
    expect(report.by_client.orchestrator.calls).toBe(1);
    expect(Object.keys(report.by_tool).sort()).toEqual(['get_symbol', 'register_edit', 'search']);
    expect(report.by_tool.search.calls).toBe(3);
    expect(report.by_tool.search.failures).toBe(1);
    expect(report.by_tool.register_edit.tokens_saved).toBe(0); // no baseline
    expect(report.by_tool.register_edit.tokens_served).toBe(100);
    expect(report.by_session.map((s) => s.session_id)).toEqual(['s3', 's2', 's1']);
    expect(report.as_of).toBe('2026-06-15');
    expect(report.generated_at).toBe(NOW.toISOString());
    expect(report.schema_version).toBe(1);
    // privacy: hashed project ids, never raw paths
    const json = JSON.stringify(report);
    expect(json).not.toContain('/proj/a');
    expect(json).not.toContain('/Users/x');
    expect(json).not.toContain('s1-0');
  });

  it('forwards session, client, project, time, limit and window filters', () => {
    const bySession = readQualityLedgerReport(store, { now: NOW, sessionId: 's1' });
    expect(bySession.totals.sessions).toBe(1);
    expect(bySession.totals.calls).toBe(2);
    expect(Object.keys(bySession.by_client)).toEqual(['claude-code']);

    const byClient = readQualityLedgerReport(store, { now: NOW, client: 'Codex CLI' });
    expect(byClient.totals.sessions).toBe(1);
    expect(Object.keys(byClient.by_client)).toEqual(['codex']);

    const byProject = readQualityLedgerReport(store, { now: NOW, projectId: '/proj/a' });
    expect(byProject.totals.sessions).toBe(1);
    expect(byProject.totals.calls).toBe(2);

    const recent = readQualityLedgerReport(store, {
      now: NOW,
      since: '2026-05-01T00:00:00.000Z',
    });
    expect(recent.totals.sessions).toBe(2);
    expect(recent.totals.calls).toBe(3);

    const bounded = readQualityLedgerReport(store, {
      now: NOW,
      until: '2026-05-31T23:59:59.999Z',
    });
    expect(bounded.totals.sessions).toBe(2);
    expect(bounded.totals.calls).toBe(4);

    const limited = readQualityLedgerReport(store, { now: NOW, limit: 1 });
    expect(limited.totals.sessions).toBe(1);
    expect(limited.totals.calls).toBe(1);

    const windowed = readQualityLedgerReport(store, { now: NOW, windowDays: 30 });
    expect(windowed.totals.sessions).toBe(1);
    expect(windowed.totals.calls).toBe(1);
    expect(windowed.window_days).toBe(30);

    const noSessions = readQualityLedgerReport(store, {
      now: NOW,
      includeSessions: false,
    });
    expect(noSessions.by_session).toEqual([]);
    expect(noSessions.totals.calls).toBe(5);
  });

  it('readQualityReceipt builds compact session/client/all receipts', () => {
    const all = readQualityReceipt(store, { now: NOW });
    expect(all.scope).toBe('all');
    expect(all.calls).toBe(5);
    expect(all.fail).toBe(1);
    expect(all.ev).toEqual([3, 1, 0, 1]);
    expect(all.top).toHaveLength(3);
    expect(JSON.stringify(all).length).toBeLessThan(480);
    expect(estimateQualityJsonTokens(all)).toBeLessThan(120);

    const session = readQualityReceipt(store, { now: NOW, sessionId: 's1' });
    expect(session.scope).toBe('session');
    expect(session.session).toBe('s1');
    expect(session.calls).toBe(2);
    expect(session.top?.map((t) => t[0])).toEqual(['get_symbol', 'search']);
    expect(estimateQualityJsonTokens(session)).toBeLessThan(120);

    const client = readQualityReceipt(store, { now: NOW, client: 'Codex CLI' });
    expect(client.scope).toBe('client');
    expect(client.client).toBe('codex');
    expect(client.calls).toBe(2);
    expect(client.fail).toBe(1);

    const explicitScope = readQualityReceipt(store, {
      now: NOW,
      sessionId: 's1',
      scope: 'all',
    });
    expect(explicitScope.scope).toBe('all');
    expect(explicitScope.calls).toBe(2);

    const count = readQualityReceipt(store, { now: NOW, limit: 1 });
    expect(count.calls).toBe(1);

    const json = JSON.stringify(all);
    expect(json).not.toContain('/proj/a');
    expect(json).not.toContain('/Users/x');
    expect(json).not.toContain('s1-0');
  });

  it('forwards only ledger query fields to the source', () => {
    const captured: unknown[] = [];
    const source = {
      getQualityLedger(q?: Parameters<AnalyticsStore['getQualityLedger']>[0]) {
        captured.push(q);
        return store.getQualityLedger(q);
      },
    };
    const report = readQualityLedgerReport(source, {
      now: NOW,
      sessionId: 's1',
      client: 'claude-code',
      projectId: '/proj/a',
      since: '2026-01-01T00:00:00.000Z',
      until: '2026-12-31T00:00:00.000Z',
      limit: 5,
      windowDays: 90,
      includeSessions: false,
    });
    expect(report.totals.calls).toBe(2);
    expect(captured[0]).toEqual({
      sessionId: 's1',
      client: 'claude-code',
      projectId: '/proj/a',
      since: '2026-01-01T00:00:00.000Z',
      until: '2026-12-31T00:00:00.000Z',
      limit: 5,
    });

    readQualityReceipt(source, {
      now: NOW,
      sessionId: 's1',
      client: 'claude-code',
      projectId: '/proj/a',
      since: '2026-01-01T00:00:00.000Z',
      until: '2026-12-31T00:00:00.000Z',
      limit: 5,
      scope: 'session',
      includeTools: false,
    });
    expect(captured[1]).toEqual({
      sessionId: 's1',
      client: 'claude-code',
      projectId: '/proj/a',
      since: '2026-01-01T00:00:00.000Z',
      until: '2026-12-31T00:00:00.000Z',
      limit: 5,
    });
  });

  it('handles an empty store without throwing', () => {
    const empty = new AnalyticsStore(path.join(tmpDir, 'empty.db'));
    try {
      const report = readQualityLedgerReport(empty, { now: NOW });
      expect(report.totals).toMatchObject({
        sessions: 0,
        calls: 0,
        failures: 0,
        tokens_served: 0,
        baseline_tokens: 0,
        tokens_saved: 0,
      });
      expect(report.by_client).toEqual({});
      expect(report.by_tool).toEqual({});
      expect(report.by_session).toEqual([]);

      const receipt = readQualityReceipt(empty, { now: NOW });
      expect(receipt).toMatchObject({
        v: 1,
        at: '2026-06-15',
        scope: 'all',
        calls: 0,
        fail: 0,
        retry: 0,
        served: 0,
        base: 0,
        saved: 0,
        pct: 0,
        ev: [0, 0, 0, 0],
        cf: [0, 0, 0, 0],
        fr: [0, 0, 0],
      });
      expect(receipt.top).toBeUndefined();
    } finally {
      empty.close();
    }
  });
});

// Compile-time guard that the public ledger row type is the shape callers get.
const _entryTypeCheck: QualityLedgerEntry | null = null;
void _entryTypeCheck;
