import path from 'node:path';
import { performance } from 'node:perf_hooks';
import { describe, expect, it } from 'vitest';
import { AnalyticsStore } from '../../src/analytics/analytics-store.js';
import type { ParsedSession } from '../../src/analytics/log-parser.js';
import { parsedSessionToQualityEvents } from '../../src/analytics/quality-ingest.js';
import { SavingsTracker } from '../../src/savings.js';
import {
  aggregateQualityEvents,
  buildQualityLedgerReport,
  buildQualityReceipt,
  estimateQualityJsonTokens,
  makeQualityCallEvent,
  type QualityCallEvent,
} from '../../src/analytics/quality-ledger.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

const CLIENTS = ['claude-code', 'codex', 'opencode', 'orchestrator', 'cursor'] as const;
const TOOLS = ['search', 'get_symbol', 'get_outline', 'find_usages', 'get_feature_context'];
const SESSIONS_PER_CLIENT = 8;
const TOOLS_PER_SESSION = 5;
const CALLS_PER_TOOL = 10;
const TOTAL_EVENTS = CLIENTS.length * SESSIONS_PER_CLIENT * TOOLS_PER_SESSION * CALLS_PER_TOOL;
const BASE_MS = Date.UTC(2026, 0, 1, 0, 0, 0);
const NOW = new Date('2026-06-01T00:00:00.000Z');

function buildDataset(): QualityCallEvent[] {
  const events: QualityCallEvent[] = [];
  let seq = 0;
  for (const client of CLIENTS) {
    for (let s = 0; s < SESSIONS_PER_CLIENT; s++) {
      const sessionId = `session-${client}-${s}`;
      for (const tool of TOOLS) {
        for (let c = 0; c < CALLS_PER_TOOL; c++) {
          const failed = seq % 20 === 0;
          const retry = seq % 13 === 0;
          const served = failed ? 20 : 80 + ((seq * 37) % 700);
          events.push(
            makeQualityCallEvent({
              tool,
              session_id: sessionId,
              project_id: `proj-${client}-${s % 3}`,
              client,
              timestamp: new Date(BASE_MS + seq * 1000).toISOString(),
              model: 'claude-sonnet-4-6',
              served_tokens: served,
              baseline_tokens: undefined,
              failed,
              retry,
              evidence: failed ? 'none' : seq % 17 === 0 ? 'weak' : 'strong',
              confidence: failed ? 'low' : seq % 11 === 0 ? 'high' : 'unknown',
              freshness: seq % 19 === 0 ? 'stale' : seq % 7 === 0 ? 'fresh' : 'unknown',
            }),
          );
          seq++;
        }
      }
    }
  }
  return events;
}

describe('quality ledger overhead and compact output size', () => {
  it('measures aggregation, report/receipt build and storage overhead at 2k events', () => {
    const events = buildDataset();
    expect(events).toHaveLength(TOTAL_EVENTS);

    const tAgg = performance.now();
    const entries = aggregateQualityEvents(events);
    const aggregateMs = performance.now() - tAgg;
    expect(entries.length).toBe(CLIENTS.length * SESSIONS_PER_CLIENT * TOOLS_PER_SESSION);

    const tReport = performance.now();
    const report = buildQualityLedgerReport(entries, { now: NOW, sessionLimit: 100 });
    const reportMs = performance.now() - tReport;
    expect(report.totals.calls).toBe(TOTAL_EVENTS);
    expect(report.totals.sessions).toBe(CLIENTS.length * SESSIONS_PER_CLIENT);

    const sessionId = 'session-claude-code-0';
    const tReceipt = performance.now();
    const sessionReceipt = buildQualityReceipt(entries, { now: NOW, sessionId });
    const allReceipt = buildQualityReceipt(entries, { now: NOW });
    const receiptMs = performance.now() - tReceipt;
    expect(sessionReceipt.calls).toBe(TOOLS_PER_SESSION * CALLS_PER_TOOL);
    expect(allReceipt.calls).toBe(TOTAL_EVENTS);

    const sessionChars = JSON.stringify(sessionReceipt).length;
    const allChars = JSON.stringify(allReceipt).length;
    const reportChars = JSON.stringify(report).length;
    const sessionTokens = estimateQualityJsonTokens(sessionReceipt);
    const allTokens = estimateQualityJsonTokens(allReceipt);
    const reportTokens = estimateQualityJsonTokens(report);

    const tmpDir = createTmpDir('quality-overhead-');
    let storeInsertMs = 0;
    let storeQueryMs = 0;
    try {
      const store = new AnalyticsStore(path.join(tmpDir, 'analytics.db'));
      try {
        const tStore = performance.now();
        store.recordQualityLedger(entries);
        storeInsertMs = performance.now() - tStore;

        const tQuery = performance.now();
        const rows = store.getQualityLedger({ limit: 10_000 });
        storeQueryMs = performance.now() - tQuery;
        expect(rows.length).toBe(entries.length);
      } finally {
        store.close();
      }
    } finally {
      removeTmpDir(tmpDir);
    }

    // Generous regression ceilings (this is a 2k-event batch; individual live
    // calls only touch O(1) work plus this aggregation on read).
    expect(aggregateMs).toBeLessThan(500);
    expect(reportMs).toBeLessThan(250);
    expect(receiptMs).toBeLessThan(100);
    expect(storeInsertMs).toBeLessThan(500);
    expect(storeQueryMs).toBeLessThan(500);

    // Compact receipt budget: bounded regardless of total call/session volume.
    expect(sessionChars).toBeLessThanOrEqual(480);
    expect(allChars).toBeLessThanOrEqual(480);
    expect(sessionTokens).toBeLessThanOrEqual(120);
    expect(allTokens).toBeLessThanOrEqual(120);
    expect(reportChars).toBeGreaterThan(allChars * 5);
    expect(reportTokens).toBeGreaterThan(allTokens * 5);

    // Emit measurements for PR/docs evidence (test output only).
    console.log(
      `QUALITY_MEASURE events=${TOTAL_EVENTS} entries=${entries.length} ` +
        `aggregate_ms=${aggregateMs.toFixed(2)} per_event_us=${((aggregateMs * 1000) / TOTAL_EVENTS).toFixed(2)} ` +
        `report_ms=${reportMs.toFixed(2)} receipt_ms=${receiptMs.toFixed(2)} ` +
        `store_insert_ms=${storeInsertMs.toFixed(2)} store_query_ms=${storeQueryMs.toFixed(2)}`,
    );
    console.log(
      `QUALITY_MEASURE receipt_session_chars=${sessionChars} receipt_session_tokens=${sessionTokens} ` +
        `receipt_all_chars=${allChars} receipt_all_tokens=${allTokens} ` +
        `report_chars=${reportChars} report_tokens=${reportTokens} ` +
        `report_vs_receipt_chars=${(reportChars / allChars).toFixed(1)}x`,
    );
  });

  it('measures live SavingsTracker hot-path recording and compact receipt', () => {
    const tracker = new SavingsTracker('/tmp/overhead-project', null, {
      client: 'claude-code',
      sessionId: 'live-overhead-session',
      env: {},
    });
    const tRecord = performance.now();
    for (let i = 0; i < 5000; i++) {
      const tool = TOOLS[i % TOOLS.length]!;
      tracker.recordCall(tool);
      tracker.recordActualTokens(tool, 80 + (i % 200));
    }
    const recordMs = performance.now() - tRecord;

    const tReceipt = performance.now();
    const receipt = tracker.getQualityReceipt({ now: NOW });
    const receiptMs = performance.now() - tReceipt;
    const chars = JSON.stringify(receipt).length;
    const tokens = estimateQualityJsonTokens(receipt);
    expect(receipt.calls).toBe(5000);
    expect(chars).toBeLessThanOrEqual(480);
    expect(tokens).toBeLessThanOrEqual(120);
    expect(recordMs).toBeLessThan(1500);
    expect(receiptMs).toBeLessThan(500);

    console.log(
      `QUALITY_MEASURE live_calls=5000 live_record_ms=${recordMs.toFixed(2)} ` +
        `live_per_call_us=${((recordMs * 1000) / 5000).toFixed(2)} ` +
        `live_receipt_ms=${receiptMs.toFixed(2)} live_receipt_chars=${chars} live_receipt_tokens=${tokens}`,
    );
  });

  it('measures log-ingestion derivation for 2k calls', () => {
    const calls = Array.from({ length: 2000 }, (_, i) => ({
      toolId: `t-${i}`,
      sessionId: 'sess-ingest',
      timestamp: new Date(BASE_MS + i * 1000).toISOString(),
      model: 'claude-sonnet-4-6',
      toolName: `mcp__trace__${TOOLS[i % TOOLS.length]}`,
      toolServer: 'trace',
      toolShortName: TOOLS[i % TOOLS.length]!,
      inputParams: { query: `q-${i}` },
      inputSizeChars: 20,
    }));
    const results = new Map(
      calls.map((c) => [
        c.toolId,
        {
          toolId: c.toolId,
          outputSizeChars: 500,
          isError: false,
          semanticDegraded: false,
        },
      ]),
    );
    const parsed: ParsedSession = {
      summary: {
        sessionId: 'sess-ingest',
        projectPath: '/tmp/ingest-project',
        startedAt: new Date(BASE_MS).toISOString(),
        endedAt: new Date(BASE_MS + 2000 * 1000).toISOString(),
        model: 'claude-sonnet-4-6',
        usage: { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreateTokens: 0 },
        toolCallCount: calls.length,
        client: 'claude-code',
      },
      toolCalls: calls,
      toolResults: results,
    };
    const t0 = performance.now();
    const events = parsedSessionToQualityEvents(parsed);
    const ms = performance.now() - t0;
    expect(events).toHaveLength(2000);
    expect(ms).toBeLessThan(500);
    console.log(
      `QUALITY_MEASURE ingest_calls=2000 ingest_ms=${ms.toFixed(2)} ` +
        `ingest_per_call_us=${((ms * 1000) / 2000).toFixed(2)}`,
    );
  });
});
