import path from 'node:path';
import { describe, expect, it } from 'vitest';
import { projectHash } from '../../src/global.js';
import {
  MAX_QUALITY_EVENTS,
  SavingsTracker,
  type QualityLedgerEntry,
  type SavingsQualityDefaults,
} from '../../src/savings.js';

const PROJECT_ROOT = '/tmp/privacy-test-project';
const EXPECTED_HASH = projectHash(path.resolve(PROJECT_ROOT));

function makeTracker(quality: SavingsQualityDefaults = {}): SavingsTracker {
  return new SavingsTracker(PROJECT_ROOT, null, {
    sessionId: 'sess-1',
    client: 'claude-code',
    env: {},
    model: 'test-model',
    ...quality,
  });
}

function entryFor(tracker: SavingsTracker, tool: string): QualityLedgerEntry {
  const entry = tracker.getQualityLedgerEntries().find((e) => e.tool === tool);
  expect(entry, `quality entry for ${tool}`).toBeDefined();
  return entry!;
}

describe('SavingsTracker quality ledger — existing stats unchanged', () => {
  it('keeps session/full stats identical when meta is omitted', () => {
    const tracker = makeTracker();
    tracker.recordCall('search');
    tracker.recordActualTokens('search', 400); // raw 600 -> saved 200
    tracker.recordCall('get_symbol', 50); // raw 800 -> saved 750

    const stats = tracker.getSessionStats();
    expect(stats.total_calls).toBe(2);
    expect(stats.total_raw_tokens).toBe(1400);
    expect(stats.total_actual_tokens).toBe(450);
    expect(stats.total_tokens_saved).toBe(950);
    expect(stats.per_tool.search).toEqual({ calls: 1, tokens_saved: 200, raw_tokens: 600 });
    expect(stats.measured).toEqual({
      calls: 1,
      tokens_saved: 200,
      raw_tokens: 600,
      actual_tokens: 400,
    });
    // No quality fields leak into the existing output shapes.
    expect(Object.keys(stats).sort()).toEqual([
      'latency_per_tool',
      'measured',
      'measured_daily',
      'per_tool',
      'reduction_pct',
      'started_at',
      'total_actual_tokens',
      'total_calls',
      'total_raw_tokens',
      'total_tokens_saved',
    ]);
    expect(Object.keys(tracker.getFullStats()).sort()).toEqual(['cumulative', 'session']);
  });

  it('keeps session stats identical when meta is supplied', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', undefined, { client: 'codex', fingerprint: 'fp-stats' });
    tracker.recordActualTokens('search', 400, { evidence: 'weak' });
    tracker.recordCall('get_symbol', 50, { retry: true });

    const stats = tracker.getSessionStats();
    expect(stats.total_calls).toBe(2);
    expect(stats.total_raw_tokens).toBe(1400);
    expect(stats.total_actual_tokens).toBe(450);
    expect(stats.total_tokens_saved).toBe(950);
  });
});

describe('SavingsTracker quality ledger — events', () => {
  it('records baseline/served/saved per call with tracker attribution', () => {
    const tracker = makeTracker();
    tracker.recordCall('search');
    tracker.recordActualTokens('search', 100);

    const entry = entryFor(tracker, 'search');
    expect(entry).toMatchObject({
      session_id: 'sess-1',
      project_id: EXPECTED_HASH,
      client: 'claude-code',
      model: 'test-model',
      calls: 1,
      failures: 0,
      retries: 0,
      tokens_served: 100,
      baseline_tokens: 600,
      tokens_saved: 500,
    });
    expect(entry.evidence).toEqual({ strong: 1, weak: 0, empty: 0, none: 0 });
    expect(entry.confidence).toEqual({ high: 0, medium: 0, low: 0, unknown: 1 });
    expect(entry.freshness).toEqual({ fresh: 0, stale: 0, unknown: 1 });
  });

  it('finalizes a call given an actual count at recordCall time', () => {
    const tracker = makeTracker();
    tracker.recordCall('get_symbol', 300);

    expect(entryFor(tracker, 'get_symbol')).toMatchObject({
      calls: 1,
      tokens_served: 300,
      baseline_tokens: 800,
      tokens_saved: 500,
    });
    expect(tracker.getQualityLedgerEntries({ includePending: false })).toHaveLength(1);
  });

  it('books a failed call as saved 0 with evidence none and confidence low', () => {
    const tracker = makeTracker();
    tracker.recordCall('get_task_context');
    tracker.recordFailedCall('get_task_context', 4);

    const entry = entryFor(tracker, 'get_task_context');
    expect(entry).toMatchObject({
      calls: 1,
      failures: 1,
      tokens_served: 4,
      baseline_tokens: 8000,
      tokens_saved: 0,
    });
    expect(entry.evidence).toEqual({ strong: 0, weak: 0, empty: 0, none: 1 });
    expect(entry.confidence).toEqual({ high: 0, medium: 0, low: 1, unknown: 0 });
  });

  it('books an empty success as evidence empty and confidence low', () => {
    const tracker = makeTracker();
    tracker.recordCall('get_outline');
    tracker.recordActualTokens('get_outline', 0);

    const entry = entryFor(tracker, 'get_outline');
    expect(entry).toMatchObject({
      calls: 1,
      failures: 0,
      tokens_served: 0,
      baseline_tokens: 1200,
      tokens_saved: 1200,
    });
    expect(entry.evidence).toEqual({ strong: 0, weak: 0, empty: 1, none: 0 });
    expect(entry.confidence).toEqual({ high: 0, medium: 0, low: 1, unknown: 0 });
  });
});

describe('SavingsTracker quality ledger — attribution defaults', () => {
  it('normalizes an explicit constructor client', () => {
    const tracker = makeTracker({ client: 'OpenCode' });
    tracker.recordCall('search', 10);
    expect(entryFor(tracker, 'search').client).toBe('opencode');
  });

  it('detects the client from env, with Orchestrator markers winning', () => {
    const orchestrator = new SavingsTracker(PROJECT_ROOT, null, {
      sessionId: 'sess-env',
      env: { AO_SESSION_ID: 'ao-1', OPENCODE: '1', CLAUDECODE: '1' },
    });
    orchestrator.recordCall('search', 10);
    expect(entryFor(orchestrator, 'search').client).toBe('orchestrator');

    const claude = new SavingsTracker(PROJECT_ROOT, null, {
      sessionId: 'sess-env',
      env: { CLAUDECODE: '1' },
    });
    claude.recordCall('search', 10);
    expect(entryFor(claude, 'search').client).toBe('claude-code');

    const anonymous = new SavingsTracker(PROJECT_ROOT, null, {
      sessionId: 'sess-env',
      env: {},
    });
    anonymous.recordCall('search', 10);
    expect(entryFor(anonymous, 'search').client).toBe('unknown');
  });

  it('derives default sessionId and projectId from the hashed project root', () => {
    const tracker = new SavingsTracker(PROJECT_ROOT, null, {
      client: 'claude-code',
      env: {},
    });
    tracker.recordCall('search', 10);

    const entry = entryFor(tracker, 'search');
    expect(entry.project_id).toBe(EXPECTED_HASH);
    expect(entry.session_id).toBe(tracker.sessionId);
    expect(entry.session_id.startsWith(`live-${EXPECTED_HASH}-`)).toBe(true);
    expect(entry.model).toBeNull();
  });

  it('honours an explicit constructor projectId', () => {
    const tracker = makeTracker({ projectId: 'proj-explicit' });
    tracker.recordCall('search', 10);
    expect(entryFor(tracker, 'search').project_id).toBe('proj-explicit');
  });

  it('lets per-call meta override session/project/client/model attribution', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', 10, {
      sessionId: 'sess-other',
      projectId: 'proj-other',
      client: 'codex',
      model: 'model-2',
    });

    const entry = entryFor(tracker, 'search');
    expect(entry).toMatchObject({
      session_id: 'sess-other',
      project_id: 'proj-other',
      client: 'codex',
      model: 'model-2',
    });
  });
});

describe('SavingsTracker quality ledger — retries', () => {
  it('marks a repeated fingerprint as a retry (first occurrence is not)', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', undefined, { fingerprint: 'fp-repeat' });
    tracker.recordActualTokens('search', 100);
    tracker.recordCall('search', undefined, { fingerprint: 'fp-repeat' });
    tracker.recordActualTokens('search', 100);

    const entry = entryFor(tracker, 'search');
    expect(entry.calls).toBe(2);
    expect(entry.retries).toBe(1);
    // The fingerprint is detection input only — never stored on the entry.
    expect(JSON.stringify(entry)).not.toContain('fp-repeat');
  });

  it('marks the second of two pending calls with the same fingerprint as a retry', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', undefined, { fingerprint: 'fp-pending' });
    tracker.recordCall('search', undefined, { fingerprint: 'fp-pending' });
    tracker.recordActualTokens('search', 100);
    tracker.recordActualTokens('search', 100);

    const entry = entryFor(tracker, 'search');
    expect(entry.calls).toBe(2);
    expect(entry.retries).toBe(1);
  });

  it('marks the call after a failure for the same tool as a retry', () => {
    const tracker = makeTracker();
    tracker.recordCall('get_symbol');
    tracker.recordFailedCall('get_symbol', 3);
    tracker.recordCall('get_symbol');
    tracker.recordActualTokens('get_symbol', 100);

    const entry = entryFor(tracker, 'get_symbol');
    expect(entry).toMatchObject({ calls: 2, failures: 1, retries: 1 });
  });

  it('honours an explicit retry flag at recordCall and at correction', () => {
    const tracker = makeTracker();
    tracker.recordCall('find_usages', 100, { retry: true });
    tracker.recordCall('get_coupling');
    tracker.recordActualTokens('get_coupling', 10, { retry: true });

    expect(entryFor(tracker, 'find_usages').retries).toBe(1);
    expect(entryFor(tracker, 'get_coupling').retries).toBe(1);
  });
});

describe('SavingsTracker quality ledger — outcome overrides', () => {
  it('lets immediate-call meta override the inferred outcomes', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', 100, {
      evidence: 'weak',
      confidence: 'high',
      freshness: 'fresh',
    });

    const entry = entryFor(tracker, 'search');
    expect(entry.evidence).toEqual({ strong: 0, weak: 1, empty: 0, none: 0 });
    expect(entry.confidence).toEqual({ high: 1, medium: 0, low: 0, unknown: 0 });
    expect(entry.freshness).toEqual({ fresh: 1, stale: 0, unknown: 0 });
  });

  it('lets correction meta win over pending meta, keeping the rest merged', () => {
    const tracker = makeTracker();
    tracker.recordCall('get_outline', undefined, {
      evidence: 'strong',
      confidence: 'low',
      freshness: 'fresh',
      client: 'codex',
      model: 'model-pending',
    });
    tracker.recordActualTokens('get_outline', 100, {
      evidence: 'weak',
      confidence: 'medium',
      freshness: 'stale',
    });

    const entry = entryFor(tracker, 'get_outline');
    expect(entry.evidence).toEqual({ strong: 0, weak: 1, empty: 0, none: 0 });
    expect(entry.confidence).toEqual({ high: 0, medium: 1, low: 0, unknown: 0 });
    expect(entry.freshness).toEqual({ fresh: 0, stale: 1, unknown: 0 });
    // Fields the correction did not mention survive from the pending call.
    expect(entry).toMatchObject({ client: 'codex', model: 'model-pending' });
  });

  it('lets meta override a failed call outcomes but never its zero savings', () => {
    const tracker = makeTracker();
    tracker.recordCall('get_task_context');
    tracker.recordFailedCall('get_task_context', 7, {
      evidence: 'weak',
      confidence: 'high',
    });

    const entry = entryFor(tracker, 'get_task_context');
    expect(entry.tokens_saved).toBe(0);
    expect(entry.evidence).toEqual({ strong: 0, weak: 1, empty: 0, none: 0 });
    expect(entry.confidence).toEqual({ high: 1, medium: 0, low: 0, unknown: 0 });
  });
});

describe('SavingsTracker quality ledger — pending calls', () => {
  it('folds pending calls into entries/receipt/report, then finalizes them once (FIFO)', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', undefined, { client: 'codex', model: 'model-a' });
    tracker.recordCall('search', undefined, { client: 'cursor', model: 'model-b' });

    // Assumed actual = round(600 * 0.15) = 90 per pending call.
    const pending = entryFor(tracker, 'search');
    expect(pending).toMatchObject({
      calls: 2,
      tokens_served: 180,
      baseline_tokens: 1200,
      tokens_saved: 1020,
    });
    expect(tracker.getQualityLedgerEntries({ includePending: false })).toEqual([]);
    expect(tracker.getQualityReceipt()).toMatchObject({ calls: 2, served: 180, saved: 1020 });
    expect(tracker.getQualityReport().totals.calls).toBe(2);

    // First correction finalizes the oldest pending call (codex/model-a).
    tracker.recordActualTokens('search', 200);
    const finalizedOnly = tracker
      .getQualityLedgerEntries({ includePending: false })
      .find((e) => e.tool === 'search');
    expect(finalizedOnly).toMatchObject({
      calls: 1,
      client: 'codex',
      model: 'model-a',
      tokens_served: 200,
      tokens_saved: 400,
    });
    expect(entryFor(tracker, 'search')).toMatchObject({
      calls: 2,
      tokens_served: 290,
      tokens_saved: 910,
    });

    // Second correction finalizes the remaining pending call — no double count.
    tracker.recordActualTokens('search', 300);
    expect(entryFor(tracker, 'search')).toMatchObject({
      calls: 2,
      tokens_served: 500,
      baseline_tokens: 1200,
      tokens_saved: 700,
    });
    const finalized = tracker
      .getQualityLedgerEntries({ includePending: false })
      .find((e) => e.tool === 'search');
    expect(finalized).toMatchObject({ calls: 2, tokens_served: 500, tokens_saved: 700 });
    expect(tracker.getSessionStats()).toMatchObject({
      total_calls: 2,
      total_actual_tokens: 500,
      total_tokens_saved: 700,
    });
  });

  it('ignores an orphan correction with no recorded call and invents no event', () => {
    const tracker = makeTracker();
    tracker.recordActualTokens('search', 100);
    tracker.recordFailedCall('search', 100);

    expect(tracker.getSessionStats().total_calls).toBe(0);
    expect(tracker.getQualityLedgerEntries()).toEqual([]);
    expect(tracker.getQualityReceipt()).toMatchObject({ calls: 0, fail: 0 });
  });

  it('does not crash or double-count when a correction has no pending call', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', 100); // finalized immediately

    expect(() => tracker.recordActualTokens('search', 50)).not.toThrow();
    // Existing stats semantics for the duplicate correction are unchanged…
    expect(tracker.getSessionStats()).toMatchObject({
      total_calls: 1,
      total_actual_tokens: 60,
      total_tokens_saved: 540,
    });
    // …but the quality ledger still counts the one call exactly once.
    expect(entryFor(tracker, 'search')).toMatchObject({
      calls: 1,
      tokens_served: 100,
      tokens_saved: 500,
    });
  });

  it('keeps the pending call when a correction is invalid', () => {
    const tracker = makeTracker();
    tracker.recordCall('search');
    tracker.recordActualTokens('search', -1);

    expect(entryFor(tracker, 'search')).toMatchObject({ calls: 1, tokens_served: 90 });
    tracker.recordActualTokens('search', 100);
    expect(entryFor(tracker, 'search')).toMatchObject({
      calls: 1,
      tokens_served: 100,
      tokens_saved: 500,
    });
  });
});

describe('SavingsTracker quality ledger — receipt', () => {
  function multiToolTracker(): SavingsTracker {
    const tracker = makeTracker();
    tracker.recordCall('search', 100);
    tracker.recordCall('get_symbol', 100);
    tracker.recordCall('get_outline', 100);
    tracker.recordCall('find_usages', 100);
    return tracker;
  }

  it('is compact, per-session by default, and caps top tools at 3', () => {
    const receipt = multiToolTracker().getQualityReceipt();

    expect(receipt).toMatchObject({
      scope: 'session',
      session: 'sess-1',
      calls: 4,
      fail: 0,
      retry: 0,
      served: 400,
      base: 3600,
      saved: 3200,
    });
    expect(receipt.top).toHaveLength(3);
    expect(receipt.top?.[0]).toEqual(['get_outline', 1, 1100]);
    expect(JSON.stringify(receipt).length).toBeLessThanOrEqual(480);
  });

  it('supports client and scope overrides', () => {
    const tracker = multiToolTracker();

    const byClient = tracker.getQualityReceipt({ client: 'Claude Code' });
    expect(byClient).toMatchObject({
      scope: 'session',
      session: 'sess-1',
      client: 'claude-code',
      calls: 4,
    });

    const clientScope = tracker.getQualityReceipt({ scope: 'client', client: 'codex' });
    expect(clientScope).toMatchObject({ scope: 'client', client: 'codex', calls: 0 });

    const allScope = tracker.getQualityReceipt({ sessionId: 'nope', scope: 'all' });
    expect(allScope).toMatchObject({ scope: 'all', session: 'nope', calls: 0 });
  });
});

describe('SavingsTracker quality ledger — report and privacy', () => {
  it('groups by client and tool, and includes sessions by default', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', 100, { client: 'codex' });
    tracker.recordCall('get_symbol', 100);
    tracker.recordCall('get_outline');
    tracker.recordActualTokens('get_outline', 100);

    const report = tracker.getQualityReport();
    expect(report.totals).toMatchObject({
      sessions: 1,
      calls: 3,
      tokens_served: 300,
      baseline_tokens: 2600,
      tokens_saved: 2300,
    });
    expect(Object.keys(report.by_client).sort()).toEqual(['claude-code', 'codex']);
    expect(report.by_client['codex']).toMatchObject({ calls: 1, tools: ['search'] });
    expect(report.by_client['claude-code']).toMatchObject({
      calls: 2,
      tools: ['get_outline', 'get_symbol'],
    });
    expect(report.by_tool['search']).toMatchObject({
      calls: 1,
      tokens_saved: 500,
      clients: ['codex'],
    });
    expect(report.by_tool['get_symbol'].clients).toEqual(['claude-code']);
    expect(report.by_session).toHaveLength(1);
    expect(report.by_session[0]).toMatchObject({ session_id: 'sess-1', calls: 3 });

    expect(tracker.getQualityReport({ includeSessions: false }).by_session).toEqual([]);
  });

  it('never leaks the raw project path into entries, report or receipt', () => {
    const tracker = makeTracker();
    tracker.recordCall('search', 100, { client: 'codex' });
    tracker.recordCall('get_symbol');

    const entries = tracker.getQualityLedgerEntries();
    const report = tracker.getQualityReport();
    const receipt = tracker.getQualityReceipt({ client: 'codex' });

    for (const value of [entries, report, receipt]) {
      const json = JSON.stringify(value);
      expect(json).not.toContain(PROJECT_ROOT);
      expect(json).not.toContain('privacy-test-project');
    }
    for (const entry of entries) {
      expect(entry.project_id).toBe(EXPECTED_HASH);
    }
  });
});

describe('SavingsTracker quality ledger — bounded retention', () => {
  it('caps retained finalized events, dropping the oldest', () => {
    const tracker = makeTracker();
    for (let i = 0; i < MAX_QUALITY_EVENTS + 10; i += 1) {
      tracker.recordCall('search', 10);
    }

    expect(tracker.getSessionStats().total_calls).toBe(MAX_QUALITY_EVENTS + 10);
    expect(entryFor(tracker, 'search').calls).toBe(MAX_QUALITY_EVENTS);
    expect(tracker.getQualityReceipt().calls).toBe(MAX_QUALITY_EVENTS);
  });
});
