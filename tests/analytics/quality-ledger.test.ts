import { describe, expect, it } from 'vitest';
import {
  QUALITY_BASELINE_NOTE,
  QUALITY_LEDGER_RETENTION_DAYS,
  QUALITY_LEDGER_SCHEMA_VERSION,
  QUALITY_PRIVACY_NOTE,
  QUALITY_RECEIPT_MAX_TOOLS,
  QUALITY_SESSION_MAX_TOP_TOOLS,
  aggregateQualityEvents,
  analyzeResultOutcome,
  buildQualityLedgerReport,
  buildQualityReceipt,
  estimateQualityJsonTokens,
  formatQualityReceiptText,
  makeQualityCallEvent,
  type QualityCallEvent,
  type QualityCallEventInput,
  type QualityLedgerEntry,
  type QualityReceipt,
} from '../../src/analytics/quality-ledger.js';
import { rawCostFor } from '../../src/analytics/quality-baseline.js';

const TS = '2026-01-01T00:00:00.000Z';

function event(overrides: Partial<QualityCallEventInput> = {}): QualityCallEvent {
  return makeQualityCallEvent({
    tool: 'search',
    session_id: 'sess-1',
    project_id: 'proj-1',
    timestamp: TS,
    served_tokens: 100,
    ...overrides,
  });
}

describe('analyzeResultOutcome', () => {
  it('classifies a normal non-empty JSON result as strong evidence with unknown confidence/freshness', () => {
    const text = JSON.stringify({ symbols: [{ name: 'foo', kind: 'function' }], count: 1 });
    expect(analyzeResultOutcome({ text })).toEqual({
      evidence: 'strong',
      confidence: 'unknown',
      freshness: 'unknown',
    });
  });

  it('marks semantic degradation as weak evidence and low confidence when content is present', () => {
    expect(analyzeResultOutcome({ text: '{"results":[1,2,3]}', semanticDegraded: true })).toEqual({
      evidence: 'weak',
      confidence: 'low',
      freshness: 'unknown',
    });
  });

  it('marks errors as evidence none and confidence low', () => {
    expect(
      analyzeResultOutcome({
        text: 'Error: failed to read file',
        outputSizeChars: 28,
        isError: true,
      }),
    ).toEqual({
      evidence: 'none',
      confidence: 'low',
      freshness: 'unknown',
    });
  });

  it('marks outputSizeChars 0 as evidence empty', () => {
    expect(analyzeResultOutcome({ text: 'some content', outputSizeChars: 0 })).toEqual({
      evidence: 'empty',
      confidence: 'low',
      freshness: 'unknown',
    });
  });

  it('marks whitespace-only text with positive size as evidence empty', () => {
    expect(analyzeResultOutcome({ text: '   \n\t  ' })).toEqual({
      evidence: 'empty',
      confidence: 'low',
      freshness: 'unknown',
    });
    expect(analyzeResultOutcome({ text: ' \n ', outputSizeChars: 50 })).toEqual({
      evidence: 'empty',
      confidence: 'low',
      freshness: 'unknown',
    });
  });

  describe('stale and fresh markers', () => {
    const staleTexts = [
      '{"_freshness":"edited_uncommitted","items":[]}',
      '{"_freshness":"stale_index","items":[]}',
      '{"repo_is_stale":true,"items":[]}',
      '_freshness: edited_uncommitted',
      '_freshness: stale_index',
      'repo_is_stale: true',
    ];
    for (const text of staleTexts) {
      it(`detects stale freshness and weak evidence: ${text}`, () => {
        expect(analyzeResultOutcome({ text })).toEqual({
          evidence: 'weak',
          confidence: 'unknown',
          freshness: 'stale',
        });
      });
    }

    const freshTexts = [
      '{"_freshness":"fresh","items":[]}',
      '{"repo_is_stale":false,"items":[]}',
      '{"fresh":1,"items":[]}',
      '_freshness: fresh',
      'repo_is_stale: false',
    ];
    for (const text of freshTexts) {
      it(`detects fresh freshness and strong evidence: ${text}`, () => {
        expect(analyzeResultOutcome({ text })).toEqual({
          evidence: 'strong',
          confidence: 'unknown',
          freshness: 'fresh',
        });
      });
    }
  });

  describe('explicit confidence markers', () => {
    it('maps "confidence":"multi_signal" to high', () => {
      expect(analyzeResultOutcome({ text: '{"result":true,"confidence":"multi_signal"}' })).toEqual(
        {
          evidence: 'strong',
          confidence: 'high',
          freshness: 'unknown',
        },
      );
    });

    it('maps "confidence_level": "low" to low', () => {
      expect(analyzeResultOutcome({ text: '{"result":true,"confidence_level": "low"}' })).toEqual({
        evidence: 'strong',
        confidence: 'low',
        freshness: 'unknown',
      });
    });

    it('supports TOON-ish confidence: high', () => {
      expect(analyzeResultOutcome({ text: 'confidence: high\nresult: ok' })).toEqual({
        evidence: 'strong',
        confidence: 'high',
        freshness: 'unknown',
      });
    });

    it('maps medium confidence', () => {
      expect(analyzeResultOutcome({ text: '{"confidence":"medium"}' })).toEqual({
        evidence: 'strong',
        confidence: 'medium',
        freshness: 'unknown',
      });
    });

    it('keeps explicit confidence high even when semantics are degraded', () => {
      expect(
        analyzeResultOutcome({
          text: '{"confidence":"high","items":[]}',
          semanticDegraded: true,
        }),
      ).toEqual({
        evidence: 'weak',
        confidence: 'high',
        freshness: 'unknown',
      });
    });
  });

  describe('truncation markers', () => {
    it('marks "_truncated":{...} as weak evidence', () => {
      expect(
        analyzeResultOutcome({ text: '{"_truncated":{"kept":1,"total":2},"items":[1]}' }),
      ).toEqual({
        evidence: 'weak',
        confidence: 'unknown',
        freshness: 'unknown',
      });
    });

    it('marks "truncated":true as weak evidence', () => {
      expect(analyzeResultOutcome({ text: '{"truncated":true,"items":[]}' })).toEqual({
        evidence: 'weak',
        confidence: 'unknown',
        freshness: 'unknown',
      });
    });

    it('marks TOON-ish truncated: true as weak evidence', () => {
      expect(analyzeResultOutcome({ text: 'truncated: true\nitems: []' })).toEqual({
        evidence: 'weak',
        confidence: 'unknown',
        freshness: 'unknown',
      });
    });
  });

  it('prefers stale freshness when both stale and fresh markers appear', () => {
    expect(analyzeResultOutcome({ text: '{"repo_is_stale":true,"_freshness":"fresh"}' })).toEqual({
      evidence: 'weak',
      confidence: 'unknown',
      freshness: 'stale',
    });
  });
});

describe('makeQualityCallEvent', () => {
  it('applies baseline defaults from rawCostFor (search -> 600) and computes tokens saved', () => {
    expect(rawCostFor('search')).toBe(600);
    expect(
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-1',
        project_id: 'proj-1',
        timestamp: TS,
        served_tokens: 100,
      }),
    ).toEqual({
      tool: 'search',
      session_id: 'sess-1',
      project_id: 'proj-1',
      client: 'unknown',
      timestamp: TS,
      model: null,
      served_tokens: 100,
      baseline_tokens: 600,
      tokens_saved: 500,
      failed: false,
      retry: false,
      evidence: 'strong',
      confidence: 'unknown',
      freshness: 'unknown',
    });
  });

  it('credits zero baseline and zero savings for no-baseline tools such as register_edit', () => {
    expect(rawCostFor('register_edit')).toBe(0);
    const ev = event({ tool: 'register_edit', served_tokens: 120 });
    expect(ev.baseline_tokens).toBe(0);
    expect(ev.tokens_saved).toBe(0);
    expect(ev.evidence).toBe('strong');
    expect(ev.confidence).toBe('unknown');
  });

  it('uses an explicit baseline when provided instead of rawCostFor', () => {
    const ev = event({ tool: 'search', baseline_tokens: 1000, served_tokens: 250 });
    expect(ev.baseline_tokens).toBe(1000);
    expect(ev.tokens_saved).toBe(750);
  });

  it('honors an explicit positive tokens_saved value', () => {
    const ev = event({ tool: 'search', served_tokens: 100, tokens_saved: 42 });
    expect(ev.tokens_saved).toBe(42);
  });

  it('defaults evidence to empty when served_tokens is 0 and not failed', () => {
    const ev = event({ tool: 'search', served_tokens: 0 });
    expect(ev.evidence).toBe('empty');
    expect(ev.confidence).toBe('low');
    expect(ev.tokens_saved).toBe(600);
  });

  it('gives failed calls saved 0 and defaults evidence none / confidence low', () => {
    const ev = makeQualityCallEvent({
      tool: 'search',
      session_id: 'sess-1',
      project_id: 'proj-1',
      timestamp: TS,
      served_tokens: 200,
      failed: true,
    });
    expect(ev.failed).toBe(true);
    expect(ev.served_tokens).toBe(200);
    expect(ev.baseline_tokens).toBe(600);
    expect(ev.tokens_saved).toBe(0);
    expect(ev.evidence).toBe('none');
    expect(ev.confidence).toBe('low');
    expect(ev.freshness).toBe('unknown');
  });

  it('forces tokens_saved to 0 on failure even when explicitly provided', () => {
    const ev = event({ tool: 'search', served_tokens: 200, failed: true, tokens_saved: 999 });
    expect(ev.tokens_saved).toBe(0);
  });

  it('preserves explicit outcome labels and retry flag', () => {
    const ev = event({
      retry: true,
      evidence: 'weak',
      confidence: 'medium',
      freshness: 'stale',
      failed: true,
    });
    expect(ev.retry).toBe(true);
    expect(ev.failed).toBe(true);
    expect(ev.evidence).toBe('weak');
    expect(ev.confidence).toBe('medium');
    expect(ev.freshness).toBe('stale');
    // Failed calls still never credit savings.
    expect(ev.tokens_saved).toBe(0);
  });

  it('sanitizes overly long tool/session/project/model labels by trimming and slicing', () => {
    const ev = event({
      tool: `  ${'t'.repeat(120)}  `,
      session_id: 's'.repeat(200),
      project_id: 'p'.repeat(120),
      model: `  ${'m'.repeat(120)}  `,
    });
    expect(ev.tool).toBe('t'.repeat(80));
    expect(ev.session_id).toBe('s'.repeat(128));
    expect(ev.project_id).toBe('p'.repeat(64));
    expect(ev.model).toBe('m'.repeat(80));
  });

  it('falls back to unknown labels for blank tool/session/project and null model', () => {
    const ev = makeQualityCallEvent({
      tool: '   ',
      session_id: '   ',
      project_id: '\t\n',
      model: '   ',
      timestamp: TS,
      served_tokens: 100,
    });
    expect(ev.tool).toBe('unknown');
    expect(ev.session_id).toBe('unknown');
    expect(ev.project_id).toBe('unknown');
    expect(ev.model).toBeNull();
  });

  it('trims normal labels and keeps the model when present', () => {
    const ev = event({
      tool: '  search  ',
      session_id: ' sess-9 ',
      project_id: ' proj-9 ',
      model: '  sonnet  ',
    });
    expect(ev.tool).toBe('search');
    expect(ev.session_id).toBe('sess-9');
    expect(ev.project_id).toBe('proj-9');
    expect(ev.model).toBe('sonnet');
  });

  it('coerces negative, NaN and non-finite token values to 0', () => {
    const negative = event({
      tool: 'search',
      served_tokens: -50,
      baseline_tokens: -10,
      tokens_saved: -5,
    });
    expect(negative.served_tokens).toBe(0);
    expect(negative.baseline_tokens).toBe(0);
    expect(negative.tokens_saved).toBe(0);

    const nan = event({
      tool: 'search',
      served_tokens: Number.NaN,
      baseline_tokens: Number.NaN,
      tokens_saved: Number.NaN,
    });
    expect(nan.served_tokens).toBe(0);
    expect(nan.baseline_tokens).toBe(0);
    expect(nan.tokens_saved).toBe(0);

    const infinite = event({
      tool: 'search',
      served_tokens: Number.POSITIVE_INFINITY,
      baseline_tokens: Number.POSITIVE_INFINITY,
      tokens_saved: Number.POSITIVE_INFINITY,
    });
    expect(infinite.served_tokens).toBe(0);
    expect(infinite.baseline_tokens).toBe(0);
    expect(infinite.tokens_saved).toBe(0);
  });

  it('rounds fractional token values to the nearest integer', () => {
    const ev = event({
      tool: 'search',
      served_tokens: 10.6,
      baseline_tokens: 100.4,
      tokens_saved: 50.5,
    });
    expect(ev.served_tokens).toBe(11);
    expect(ev.baseline_tokens).toBe(100);
    expect(ev.tokens_saved).toBe(51);
  });

  it('normalizes client labels', () => {
    expect(event({ client: 'Claude Code' }).client).toBe('claude-code');
    expect(event({ client: 'open-code' }).client).toBe('opencode');
    expect(event({ client: 'Visual Studio Code' }).client).toBe('vscode');
    expect(event({ client: 'Codex CLI' }).client).toBe('codex');
    expect(event({ client: 'ao' }).client).toBe('orchestrator');
    expect(event({ client: 'orchestrator' }).client).toBe('orchestrator');
    expect(event({ client: 'nonsense-value' }).client).toBe('unknown');
  });

  it('maps missing or null client to unknown', () => {
    expect(event({ client: undefined }).client).toBe('unknown');
    expect(event({ client: null }).client).toBe('unknown');
    expect(event({ client: '' }).client).toBe('unknown');
  });

  it('defaults timestamp to a current ISO string when omitted', () => {
    const ev = makeQualityCallEvent({
      tool: 'search',
      session_id: 'sess-1',
      project_id: 'proj-1',
      served_tokens: 100,
    });
    expect(ev.timestamp).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/);
  });
});

describe('aggregateQualityEvents', () => {
  it('rolls multiple events per (session, tool) into one row and sums counts/tokens/outcomes', () => {
    const entries = aggregateQualityEvents([
      event({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-01T00:00:00.000Z',
        served_tokens: 100,
        baseline_tokens: 600,
        tokens_saved: 500,
        model: null,
        evidence: 'strong',
        confidence: 'unknown',
        freshness: 'unknown',
      }),
      event({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T00:00:00.000Z',
        served_tokens: 200,
        baseline_tokens: 600,
        tokens_saved: 400,
        model: 'sonnet',
        failed: false,
        retry: true,
        evidence: 'weak',
        confidence: 'low',
        freshness: 'stale',
      }),
      event({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-01T12:00:00.000Z',
        served_tokens: 50,
        baseline_tokens: 600,
        model: 'opus',
        failed: true,
        retry: false,
        evidence: 'none',
        confidence: 'low',
        freshness: 'unknown',
      }),
    ]);

    expect(entries).toHaveLength(1);
    expect(entries[0]).toEqual({
      session_id: 'sess-a',
      project_id: 'proj-a',
      client: 'claude-code',
      tool: 'search',
      model: 'sonnet',
      started_at: '2026-01-01T00:00:00.000Z',
      updated_at: '2026-01-02T00:00:00.000Z',
      calls: 3,
      failures: 1,
      retries: 1,
      tokens_served: 350,
      baseline_tokens: 1800,
      tokens_saved: 900,
      evidence: { strong: 1, weak: 1, empty: 0, none: 1 },
      confidence: { high: 0, medium: 0, low: 2, unknown: 1 },
      freshness: { fresh: 0, stale: 1, unknown: 2 },
    });
  });

  it('keeps the first non-null model within a row', () => {
    const entries = aggregateQualityEvents([
      event({
        tool: 'search',
        session_id: 'sess-a',
        model: null,
        timestamp: '2026-01-01T00:00:00.000Z',
      }),
      event({
        tool: 'search',
        session_id: 'sess-a',
        model: 'first',
        timestamp: '2026-01-01T01:00:00.000Z',
      }),
      event({
        tool: 'search',
        session_id: 'sess-a',
        model: 'second',
        timestamp: '2026-01-01T02:00:00.000Z',
      }),
    ]);
    expect(entries[0].model).toBe('first');
  });

  it('produces separate rows for different tools in the same session and sorts deterministically', () => {
    const input = [
      event({ tool: 'search', session_id: 'sess-a', timestamp: '2026-01-01T00:00:00.000Z' }),
      event({ tool: 'get_symbol', session_id: 'sess-a', timestamp: '2026-01-01T00:00:00.000Z' }),
      event({ tool: 'search', session_id: 'sess-b', timestamp: '2026-01-01T00:00:00.000Z' }),
      event({ tool: 'get_symbol', session_id: 'sess-b', timestamp: '2026-01-01T00:00:00.000Z' }),
    ];
    const entries = aggregateQualityEvents(input);
    expect(entries.map((e) => `${e.session_id}:${e.tool}`)).toEqual([
      'sess-a:get_symbol',
      'sess-a:search',
      'sess-b:get_symbol',
      'sess-b:search',
    ]);
    // Input order does not change the result (for rows whose model/project/client agree).
    expect(aggregateQualityEvents([...input].reverse())).toEqual(entries);
  });

  it('produces separate rows for the same tool across different sessions', () => {
    const entries = aggregateQualityEvents([
      event({ tool: 'search', session_id: 'sess-b', timestamp: '2026-01-01T00:00:00.000Z' }),
      event({ tool: 'search', session_id: 'sess-a', timestamp: '2026-01-01T00:00:00.000Z' }),
      event({ tool: 'search', session_id: 'sess-a', timestamp: '2026-01-01T01:00:00.000Z' }),
    ]);
    expect(entries.map((e) => [e.session_id, e.tool, e.calls])).toEqual([
      ['sess-a', 'search', 2],
      ['sess-b', 'search', 1],
    ]);
  });

  it('returns an empty array for no events', () => {
    expect(aggregateQualityEvents([])).toEqual([]);
  });
});

describe('buildQualityLedgerReport', () => {
  const NOW = new Date('2026-01-12T00:00:00.000Z');

  function baseEntries(): QualityLedgerEntry[] {
    return aggregateQualityEvents([
      // sess-a / search: strong, then weak+medium+fresh+retry; model appears on the second call.
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-01T10:00:00.000Z',
        served_tokens: 100,
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T10:00:00.000Z',
        served_tokens: 150,
        model: 'sonnet',
        retry: true,
        evidence: 'weak',
        confidence: 'medium',
        freshness: 'fresh',
      }),
      // sess-a / get_symbol: no model on this row, default strong/unknown/unknown.
      makeQualityCallEvent({
        tool: 'get_symbol',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T12:00:00.000Z',
        served_tokens: 100,
      }),
      // sess-b / search: successful explicit-saved call (stale + high) then a failed call.
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-b',
        project_id: 'proj-b',
        client: 'codex',
        timestamp: '2026-01-03T09:00:00.000Z',
        served_tokens: 200,
        model: 'gpt-5',
        retry: true,
        tokens_saved: 300,
        confidence: 'high',
        freshness: 'stale',
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-b',
        project_id: 'proj-b',
        client: 'codex',
        timestamp: '2026-01-03T11:00:00.000Z',
        served_tokens: 120,
        model: 'gpt-5',
        failed: true,
      }),
      // sess-c: opencode, default savings.
      makeQualityCallEvent({
        tool: 'get_outline',
        session_id: 'sess-c',
        project_id: 'proj-c',
        client: 'opencode',
        timestamp: '2026-01-10T08:00:00.000Z',
        served_tokens: 300,
        model: 'qwen',
      }),
      // sess-d: second claude-code session, newest row.
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-d',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-10T09:00:00.000Z',
        served_tokens: 50,
        model: 'sonnet',
      }),
    ]);
  }

  it('lists totals, metadata and deterministic schema fields for a fixed now', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW });
    expect(report.schema_version).toBe(QUALITY_LEDGER_SCHEMA_VERSION);
    expect(report.generated_at).toBe('2026-01-12T00:00:00.000Z');
    expect(report.as_of).toBe('2026-01-12');
    expect(report.window_days).toBeNull();
    expect(report.retention_days).toBe(QUALITY_LEDGER_RETENTION_DAYS);
    expect(report.retention_days).toBe(90);
    expect(report.baseline_note).toBe(QUALITY_BASELINE_NOTE);
    expect(report.privacy).toBe(QUALITY_PRIVACY_NOTE);
    expect(report.baseline_note.length).toBeGreaterThan(0);
    expect(report.privacy.length).toBeGreaterThan(0);
    expect(report.totals).toEqual({
      sessions: 4,
      calls: 7,
      failures: 1,
      retries: 2,
      failure_rate: 0.143,
      retry_rate: 0.286,
      tokens_served: 1020,
      baseline_tokens: 5000,
      tokens_saved: 3400,
      reduction_pct: 68,
      evidence: { strong: 5, weak: 1, empty: 0, none: 1 },
      confidence: { high: 1, medium: 1, low: 1, unknown: 4 },
      freshness: { fresh: 1, stale: 1, unknown: 5 },
    });
    expect(report.sessions_truncated).toBe(false);
  });

  it('aggregates per client, sorted by tokens saved desc', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW });
    expect(Object.keys(report.by_client)).toEqual(['claude-code', 'opencode', 'codex']);
    expect(report.by_client['claude-code']).toMatchObject({
      client: 'claude-code',
      sessions: 2,
      calls: 4,
      failures: 0,
      retries: 1,
      failure_rate: 0,
      retry_rate: 0.25,
      tokens_served: 400,
      baseline_tokens: 2600,
      tokens_saved: 2200,
      reduction_pct: 84.6,
      tools: ['get_symbol', 'search'],
      evidence: { strong: 3, weak: 1, empty: 0, none: 0 },
      confidence: { high: 0, medium: 1, low: 0, unknown: 3 },
      freshness: { fresh: 1, stale: 0, unknown: 3 },
    });
    expect(report.by_client['opencode']).toMatchObject({
      client: 'opencode',
      sessions: 1,
      calls: 1,
      failures: 0,
      retries: 0,
      failure_rate: 0,
      retry_rate: 0,
      tokens_served: 300,
      baseline_tokens: 1200,
      tokens_saved: 900,
      reduction_pct: 75,
      tools: ['get_outline'],
      evidence: { strong: 1, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 1 },
      freshness: { fresh: 0, stale: 0, unknown: 1 },
    });
    expect(report.by_client['codex']).toMatchObject({
      client: 'codex',
      sessions: 1,
      calls: 2,
      failures: 1,
      retries: 1,
      failure_rate: 0.5,
      retry_rate: 0.5,
      tokens_served: 320,
      baseline_tokens: 1200,
      tokens_saved: 300,
      reduction_pct: 25,
      tools: ['search'],
      evidence: { strong: 1, weak: 0, empty: 0, none: 1 },
      confidence: { high: 1, medium: 0, low: 1, unknown: 0 },
      freshness: { fresh: 0, stale: 1, unknown: 1 },
    });
  });

  it('aggregates per tool, sorted by tokens saved desc, with sorted client lists', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW });
    expect(Object.keys(report.by_tool)).toEqual(['search', 'get_outline', 'get_symbol']);
    expect(report.by_tool['search']).toMatchObject({
      tool: 'search',
      sessions: 3,
      calls: 5,
      failures: 1,
      retries: 2,
      failure_rate: 0.2,
      retry_rate: 0.4,
      tokens_served: 620,
      baseline_tokens: 3000,
      tokens_saved: 1800,
      reduction_pct: 60,
      clients: ['claude-code', 'codex'],
      evidence: { strong: 3, weak: 1, empty: 0, none: 1 },
      confidence: { high: 1, medium: 1, low: 1, unknown: 2 },
      freshness: { fresh: 1, stale: 1, unknown: 3 },
    });
    expect(report.by_tool['get_outline']).toMatchObject({
      tool: 'get_outline',
      sessions: 1,
      calls: 1,
      failures: 0,
      retries: 0,
      failure_rate: 0,
      retry_rate: 0,
      tokens_served: 300,
      baseline_tokens: 1200,
      tokens_saved: 900,
      reduction_pct: 75,
      clients: ['opencode'],
      evidence: { strong: 1, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 1 },
      freshness: { fresh: 0, stale: 0, unknown: 1 },
    });
    expect(report.by_tool['get_symbol']).toMatchObject({
      tool: 'get_symbol',
      sessions: 1,
      calls: 1,
      failures: 0,
      retries: 0,
      failure_rate: 0,
      retry_rate: 0,
      tokens_served: 100,
      baseline_tokens: 800,
      tokens_saved: 700,
      reduction_pct: 87.5,
      clients: ['claude-code'],
      evidence: { strong: 1, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 1 },
      freshness: { fresh: 0, stale: 0, unknown: 1 },
    });
  });

  it('builds per-session summaries sorted newest first, with first non-null model and top tools', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW });
    expect(report.by_session.map((s) => s.session_id)).toEqual([
      'sess-d',
      'sess-c',
      'sess-b',
      'sess-a',
    ]);
    expect(report.by_session[0]).toEqual({
      session_id: 'sess-d',
      project_id: 'proj-a',
      client: 'claude-code',
      model: 'sonnet',
      started_at: '2026-01-10T09:00:00.000Z',
      updated_at: '2026-01-10T09:00:00.000Z',
      calls: 1,
      failures: 0,
      retries: 0,
      tokens_served: 50,
      baseline_tokens: 600,
      tokens_saved: 550,
      reduction_pct: 91.7,
      evidence: { strong: 1, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 1 },
      freshness: { fresh: 0, stale: 0, unknown: 1 },
      top_tools: [{ tool: 'search', calls: 1, tokens_saved: 550 }],
    });
    expect(report.by_session[1]).toEqual({
      session_id: 'sess-c',
      project_id: 'proj-c',
      client: 'opencode',
      model: 'qwen',
      started_at: '2026-01-10T08:00:00.000Z',
      updated_at: '2026-01-10T08:00:00.000Z',
      calls: 1,
      failures: 0,
      retries: 0,
      tokens_served: 300,
      baseline_tokens: 1200,
      tokens_saved: 900,
      reduction_pct: 75,
      evidence: { strong: 1, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 1 },
      freshness: { fresh: 0, stale: 0, unknown: 1 },
      top_tools: [{ tool: 'get_outline', calls: 1, tokens_saved: 900 }],
    });
    expect(report.by_session[2]).toEqual({
      session_id: 'sess-b',
      project_id: 'proj-b',
      client: 'codex',
      model: 'gpt-5',
      started_at: '2026-01-03T09:00:00.000Z',
      updated_at: '2026-01-03T11:00:00.000Z',
      calls: 2,
      failures: 1,
      retries: 1,
      tokens_served: 320,
      baseline_tokens: 1200,
      tokens_saved: 300,
      reduction_pct: 25,
      evidence: { strong: 1, weak: 0, empty: 0, none: 1 },
      confidence: { high: 1, medium: 0, low: 1, unknown: 0 },
      freshness: { fresh: 0, stale: 1, unknown: 1 },
      top_tools: [{ tool: 'search', calls: 2, tokens_saved: 300 }],
    });
    expect(report.by_session[3]).toEqual({
      session_id: 'sess-a',
      project_id: 'proj-a',
      client: 'claude-code',
      model: 'sonnet',
      started_at: '2026-01-01T10:00:00.000Z',
      updated_at: '2026-01-02T12:00:00.000Z',
      calls: 3,
      failures: 0,
      retries: 1,
      tokens_served: 350,
      baseline_tokens: 2000,
      tokens_saved: 1650,
      reduction_pct: 82.5,
      evidence: { strong: 2, weak: 1, empty: 0, none: 0 },
      confidence: { high: 0, medium: 1, low: 0, unknown: 2 },
      freshness: { fresh: 1, stale: 0, unknown: 2 },
      top_tools: [
        { tool: 'search', calls: 2, tokens_saved: 950 },
        { tool: 'get_symbol', calls: 1, tokens_saved: 700 },
      ],
    });
  });

  it('breaks updated_at ties in by_session by session_id ascending', () => {
    const entries = aggregateQualityEvents([
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-b',
        project_id: 'proj-a',
        client: 'codex',
        timestamp: '2026-01-05T10:00:00.000Z',
        served_tokens: 100,
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'codex',
        timestamp: '2026-01-05T10:00:00.000Z',
        served_tokens: 100,
      }),
    ]);
    const report = buildQualityLedgerReport(entries, { now: NOW });
    expect(report.by_session.map((s) => s.session_id)).toEqual(['sess-a', 'sess-b']);
  });

  it('caps top_tools per session at QUALITY_SESSION_MAX_TOP_TOOLS, sorted by saved then calls then tool', () => {
    expect(QUALITY_SESSION_MAX_TOP_TOOLS).toBe(5);
    const mk = (tool: string, tokensSaved: number, ts = TS) =>
      event({
        tool,
        session_id: 'sess-top',
        baseline_tokens: 600,
        tokens_saved: tokensSaved,
        timestamp: ts,
      });
    const entries = aggregateQualityEvents([
      mk('t1', 50),
      mk('t2', 300),
      mk('t3', 300),
      mk('t4', 150, '2026-01-01T00:00:00.000Z'),
      mk('t4', 150, '2026-01-01T01:00:00.000Z'),
      mk('t5', 500),
      mk('t6', 400),
      mk('t7', 10),
    ]);
    const report = buildQualityLedgerReport(entries, { now: NOW, windowDays: null });
    expect(report.by_session).toHaveLength(1);
    expect(report.by_session[0].top_tools).toEqual([
      { tool: 't5', calls: 1, tokens_saved: 500 },
      { tool: 't6', calls: 1, tokens_saved: 400 },
      { tool: 't4', calls: 2, tokens_saved: 300 },
      { tool: 't2', calls: 1, tokens_saved: 300 },
      { tool: 't3', calls: 1, tokens_saved: 300 },
    ]);
  });

  it('filters rows by updated_at within windowDays relative to now', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW, windowDays: 5 });
    expect(report.window_days).toBe(5);
    expect(report.totals).toEqual({
      sessions: 2,
      calls: 2,
      failures: 0,
      retries: 0,
      failure_rate: 0,
      retry_rate: 0,
      tokens_served: 350,
      baseline_tokens: 1800,
      tokens_saved: 1450,
      reduction_pct: 80.6,
      evidence: { strong: 2, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 2 },
      freshness: { fresh: 0, stale: 0, unknown: 2 },
    });
    expect(report.by_session.map((s) => s.session_id)).toEqual(['sess-d', 'sess-c']);
    expect(Object.keys(report.by_client)).toEqual(['opencode', 'claude-code']);
    expect(Object.keys(report.by_tool)).toEqual(['get_outline', 'search']);
  });

  it('includes a row whose updated_at is exactly at the window cutoff and excludes it one ms later', () => {
    const entries = aggregateQualityEvents([
      event({
        tool: 'search',
        session_id: 'sess-edge',
        timestamp: '2026-01-02T10:00:00.000Z',
      }),
    ]);
    const atCutoff = buildQualityLedgerReport(entries, {
      now: new Date('2026-01-03T10:00:00.000Z'),
      windowDays: 1,
    });
    expect(atCutoff.totals.calls).toBe(1);
    expect(atCutoff.by_session).toHaveLength(1);

    const pastCutoff = buildQualityLedgerReport(entries, {
      now: new Date('2026-01-03T10:00:00.001Z'),
      windowDays: 1,
    });
    expect(pastCutoff.totals.calls).toBe(0);
    expect(pastCutoff.totals.sessions).toBe(0);
    expect(pastCutoff.by_session).toEqual([]);
  });

  it('treats windowDays null/undefined as all rows', () => {
    const entries = baseEntries();
    const implicit = buildQualityLedgerReport(entries, { now: NOW });
    const explicit = buildQualityLedgerReport(entries, { now: NOW, windowDays: null });
    expect(implicit.totals.calls).toBe(7);
    expect(explicit.totals.calls).toBe(7);
    expect(implicit.window_days).toBeNull();
    expect(explicit.window_days).toBeNull();
  });

  it('truncates by_session at sessionLimit and reports sessions_truncated, leaving totals intact', () => {
    const entries = baseEntries();
    const limited = buildQualityLedgerReport(entries, { now: NOW, sessionLimit: 2 });
    expect(limited.by_session.map((s) => s.session_id)).toEqual(['sess-d', 'sess-c']);
    expect(limited.sessions_truncated).toBe(true);
    expect(limited.totals.calls).toBe(7);
    expect(limited.totals.sessions).toBe(4);

    const exact = buildQualityLedgerReport(entries, { now: NOW, sessionLimit: 4 });
    expect(exact.by_session).toHaveLength(4);
    expect(exact.sessions_truncated).toBe(false);

    const one = buildQualityLedgerReport(entries, { now: NOW, sessionLimit: 1 });
    expect(one.by_session.map((s) => s.session_id)).toEqual(['sess-d']);
    expect(one.sessions_truncated).toBe(true);
  });

  it('leaves by_session empty with includeSessions:false while totals still count sessions', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW, includeSessions: false });
    expect(report.by_session).toEqual([]);
    expect(report.sessions_truncated).toBe(false);
    expect(report.totals.sessions).toBe(4);
    expect(report.totals.calls).toBe(7);
    expect(Object.keys(report.by_client)).toEqual(['claude-code', 'opencode', 'codex']);
  });

  it('honors retentionDays override', () => {
    const report = buildQualityLedgerReport(baseEntries(), { now: NOW, retentionDays: 30 });
    expect(report.retention_days).toBe(30);
  });

  it('is deterministic for a fixed now', () => {
    const entries = baseEntries();
    const a = buildQualityLedgerReport(entries, { now: NOW });
    const b = buildQualityLedgerReport(entries, { now: NOW });
    expect(a).toEqual(b);
    expect(JSON.stringify(a)).toBe(JSON.stringify(b));
  });

  it('returns zeroed totals and empty breakdowns for no entries', () => {
    const report = buildQualityLedgerReport([], { now: NOW });
    expect(report.totals).toEqual({
      sessions: 0,
      calls: 0,
      failures: 0,
      retries: 0,
      failure_rate: 0,
      retry_rate: 0,
      tokens_served: 0,
      baseline_tokens: 0,
      tokens_saved: 0,
      reduction_pct: 0,
      evidence: { strong: 0, weak: 0, empty: 0, none: 0 },
      confidence: { high: 0, medium: 0, low: 0, unknown: 0 },
      freshness: { fresh: 0, stale: 0, unknown: 0 },
    });
    expect(report.by_client).toEqual({});
    expect(report.by_tool).toEqual({});
    expect(report.by_session).toEqual([]);
    expect(report.sessions_truncated).toBe(false);
  });
});

describe('buildQualityReceipt', () => {
  const NOW = new Date('2026-01-12T00:00:00.000Z');

  function baseEntries(): QualityLedgerEntry[] {
    return aggregateQualityEvents([
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-01T10:00:00.000Z',
        served_tokens: 100,
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T10:00:00.000Z',
        served_tokens: 150,
        model: 'sonnet',
        retry: true,
        evidence: 'weak',
        confidence: 'medium',
        freshness: 'fresh',
      }),
      makeQualityCallEvent({
        tool: 'get_symbol',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T12:00:00.000Z',
        served_tokens: 100,
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-b',
        project_id: 'proj-b',
        client: 'codex',
        timestamp: '2026-01-03T09:00:00.000Z',
        served_tokens: 200,
        model: 'gpt-5',
        retry: true,
        tokens_saved: 300,
        confidence: 'high',
        freshness: 'stale',
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-b',
        project_id: 'proj-b',
        client: 'codex',
        timestamp: '2026-01-03T11:00:00.000Z',
        served_tokens: 120,
        model: 'gpt-5',
        failed: true,
      }),
      makeQualityCallEvent({
        tool: 'get_outline',
        session_id: 'sess-c',
        project_id: 'proj-c',
        client: 'opencode',
        timestamp: '2026-01-10T08:00:00.000Z',
        served_tokens: 300,
        model: 'qwen',
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-d',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-10T09:00:00.000Z',
        served_tokens: 50,
        model: 'sonnet',
      }),
    ]);
  }

  it('builds a session-scoped compact receipt by default when sessionId is given', () => {
    const receipt = buildQualityReceipt(baseEntries(), { now: NOW, sessionId: 'sess-a' });
    expect(receipt).toEqual({
      v: QUALITY_LEDGER_SCHEMA_VERSION,
      at: '2026-01-12',
      scope: 'session',
      session: 'sess-a',
      calls: 3,
      fail: 0,
      retry: 1,
      served: 350,
      base: 2000,
      saved: 1650,
      pct: 82.5,
      ev: [2, 1, 0, 0],
      cf: [0, 1, 0, 2],
      fr: [1, 0, 2],
      top: [
        ['search', 2, 950],
        ['get_symbol', 1, 700],
      ],
    });
    expect(Object.keys(receipt)).toEqual([
      'v',
      'at',
      'scope',
      'session',
      'calls',
      'fail',
      'retry',
      'served',
      'base',
      'saved',
      'pct',
      'ev',
      'cf',
      'fr',
      'top',
    ]);
  });

  it('normalizes the client filter and defaults scope to client when only client is given', () => {
    const receipt = buildQualityReceipt(baseEntries(), { now: NOW, client: 'Claude Code' });
    expect(receipt).toEqual({
      v: QUALITY_LEDGER_SCHEMA_VERSION,
      at: '2026-01-12',
      scope: 'client',
      client: 'claude-code',
      calls: 4,
      fail: 0,
      retry: 1,
      served: 400,
      base: 2600,
      saved: 2200,
      pct: 84.6,
      ev: [3, 1, 0, 0],
      cf: [0, 1, 0, 3],
      fr: [1, 0, 3],
      top: [
        ['search', 3, 1500],
        ['get_symbol', 1, 700],
      ],
    });
  });

  it('defaults scope to all when neither session nor client filter is given', () => {
    const receipt = buildQualityReceipt(baseEntries(), { now: NOW });
    expect(receipt).toEqual({
      v: QUALITY_LEDGER_SCHEMA_VERSION,
      at: '2026-01-12',
      scope: 'all',
      calls: 7,
      fail: 1,
      retry: 2,
      served: 1020,
      base: 5000,
      saved: 3400,
      pct: 68,
      ev: [5, 1, 0, 1],
      cf: [1, 1, 1, 4],
      fr: [1, 1, 5],
      top: [
        ['search', 5, 1800],
        ['get_outline', 1, 900],
        ['get_symbol', 1, 700],
      ],
    });
    expect(Object.keys(receipt)).toEqual([
      'v',
      'at',
      'scope',
      'calls',
      'fail',
      'retry',
      'served',
      'base',
      'saved',
      'pct',
      'ev',
      'cf',
      'fr',
      'top',
    ]);
  });

  it('filters by session and client together (AND) and defaults scope to session over client', () => {
    const receipt = buildQualityReceipt(baseEntries(), {
      now: NOW,
      sessionId: 'sess-a',
      client: 'codex',
    });
    expect(receipt).toEqual({
      v: QUALITY_LEDGER_SCHEMA_VERSION,
      at: '2026-01-12',
      scope: 'session',
      session: 'sess-a',
      client: 'codex',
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
    expect(receipt).not.toHaveProperty('top');
  });

  it('honors an explicit scope override while still applying the filters', () => {
    const allScoped = buildQualityReceipt(baseEntries(), {
      now: NOW,
      sessionId: 'sess-a',
      client: 'claude-code',
      scope: 'all',
    });
    expect(allScoped.scope).toBe('all');
    expect(allScoped.session).toBe('sess-a');
    expect(allScoped.client).toBe('claude-code');
    expect(allScoped.calls).toBe(3);
    expect(allScoped.saved).toBe(1650);

    const clientScoped = buildQualityReceipt(baseEntries(), {
      now: NOW,
      sessionId: 'sess-a',
      client: 'Claude Code',
      scope: 'client',
    });
    expect(clientScoped.scope).toBe('client');
    expect(clientScoped.session).toBe('sess-a');
    expect(clientScoped.client).toBe('claude-code');
    expect(clientScoped.calls).toBe(3);
  });

  it('omits top tools when includeTools is false', () => {
    const receipt = buildQualityReceipt(baseEntries(), {
      now: NOW,
      sessionId: 'sess-a',
      includeTools: false,
    });
    expect(receipt).not.toHaveProperty('top');
    expect(Object.keys(receipt)).toEqual([
      'v',
      'at',
      'scope',
      'session',
      'calls',
      'fail',
      'retry',
      'served',
      'base',
      'saved',
      'pct',
      'ev',
      'cf',
      'fr',
    ]);
    expect(JSON.stringify(receipt)).not.toContain('"top"');
    expect(receipt.calls).toBe(3);
  });

  it('caps top tools at QUALITY_RECEIPT_MAX_TOOLS, sorted by saved desc then calls desc then tool asc', () => {
    expect(QUALITY_RECEIPT_MAX_TOOLS).toBe(3);
    const mk = (tool: string, tokensSaved: number, ts = TS) =>
      event({ tool, session_id: 'sess-top', tokens_saved: tokensSaved, timestamp: ts });
    const entries = aggregateQualityEvents([
      mk('search', 100, '2026-01-01T00:00:00.000Z'),
      mk('search', 100, '2026-01-01T01:00:00.000Z'), // calls 2, saved 200
      mk('find_usages', 200), // calls 1, saved 200
      mk('get_symbol', 300),
      mk('get_outline', 500),
      mk('get_tests_for', 50),
    ]);
    const receipt = buildQualityReceipt(entries, {
      now: NOW,
      sessionId: 'sess-top',
      includeTools: true,
    });
    expect(receipt.top).toEqual([
      ['get_outline', 1, 500],
      ['get_symbol', 1, 300],
      ['search', 2, 200],
    ]);
  });

  it('breaks equal saved/calls ties in receipt top tools by tool name ascending', () => {
    const entries = aggregateQualityEvents([
      event({ tool: 'zeta_tool', session_id: 'sess-tie', tokens_saved: 200 }),
      event({ tool: 'alpha_tool', session_id: 'sess-tie', tokens_saved: 200 }),
    ]);
    const receipt = buildQualityReceipt(entries, { now: NOW, sessionId: 'sess-tie' });
    expect(receipt.top).toEqual([
      ['alpha_tool', 1, 200],
      ['zeta_tool', 1, 200],
    ]);
  });

  it('applies windowDays filtering against updated_at relative to now', () => {
    const receipt = buildQualityReceipt(baseEntries(), { now: NOW, windowDays: 5 });
    expect(receipt).toEqual({
      v: QUALITY_LEDGER_SCHEMA_VERSION,
      at: '2026-01-12',
      scope: 'all',
      calls: 2,
      fail: 0,
      retry: 0,
      served: 350,
      base: 1800,
      saved: 1450,
      pct: 80.6,
      ev: [2, 0, 0, 0],
      cf: [0, 0, 0, 2],
      fr: [0, 0, 2],
      top: [
        ['get_outline', 1, 900],
        ['search', 1, 550],
      ],
    });
  });

  it('treats windowDays null/undefined as all rows', () => {
    const entries = baseEntries();
    expect(buildQualityReceipt(entries, { now: NOW, windowDays: null }).calls).toBe(7);
    expect(buildQualityReceipt(entries, { now: NOW, windowDays: undefined }).calls).toBe(7);
  });

  it('returns a zeroed receipt for empty entries', () => {
    const empty = buildQualityReceipt([], { now: NOW });
    expect(empty).toEqual({
      v: QUALITY_LEDGER_SCHEMA_VERSION,
      at: '2026-01-12',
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
    expect(empty).not.toHaveProperty('top');

    const scopedEmpty = buildQualityReceipt([], { now: NOW, sessionId: 'sess-x' });
    expect(scopedEmpty.scope).toBe('session');
    expect(scopedEmpty.session).toBe('sess-x');
    expect(scopedEmpty.calls).toBe(0);
    expect(scopedEmpty.ev).toEqual([0, 0, 0, 0]);
    expect(scopedEmpty).not.toHaveProperty('top');
  });

  it('truncates receipt session labels to 64 chars', () => {
    const longSession = `sess-${'x'.repeat(100)}`;
    const entries = aggregateQualityEvents([
      event({ tool: 'search', session_id: longSession, timestamp: TS }),
    ]);
    const receipt = buildQualityReceipt(entries, { now: NOW, sessionId: longSession });
    expect(receipt.session).toBe(longSession.slice(0, 64));
    expect(receipt.session).toHaveLength(64);
    expect(receipt.scope).toBe('session');
    expect(receipt.calls).toBe(1);
  });

  it('contains only the compact receipt model and leaks no raw event fields', () => {
    const entries = baseEntries();
    const receipt = buildQualityReceipt(entries, { now: NOW });
    const json = JSON.stringify(receipt);
    for (const rawKey of [
      'project_id',
      'model',
      'evidence',
      'confidence',
      'freshness',
      'started_at',
      'updated_at',
      'session_id',
      'tool',
    ]) {
      expect(json).not.toContain(`"${rawKey}"`);
    }
    for (const sensitive of ['proj-a', 'proj-b', 'proj-c', 'sonnet', 'gpt-5', 'qwen', 'sess-a']) {
      expect(json).not.toContain(sensitive);
    }
    expect(JSON.parse(json)).toEqual(receipt);
  });
});

describe('estimateQualityJsonTokens', () => {
  it('matches ceil of JSON string length / 4', () => {
    const receipt = buildQualityReceipt(
      aggregateQualityEvents([
        event({ tool: 'search', session_id: 'sess-a', timestamp: '2026-01-01T10:00:00.000Z' }),
      ]),
      { now: new Date('2026-01-12T00:00:00.000Z'), sessionId: 'sess-a' },
    );
    const json = JSON.stringify(receipt);
    expect(estimateQualityJsonTokens(receipt)).toBe(Math.ceil(json.length / 4));
    expect(estimateQualityJsonTokens({ a: 1 })).toBe(2);
  });

  it('returns 0 when the value cannot be serialized', () => {
    const circular: Record<string, unknown> = {};
    circular.self = circular;
    expect(estimateQualityJsonTokens(circular)).toBe(0);
    expect(estimateQualityJsonTokens(undefined)).toBe(0);
  });
});

describe('formatQualityReceiptText', () => {
  const NOW = new Date('2026-01-12T00:00:00.000Z');

  function baseEntries(): QualityLedgerEntry[] {
    return aggregateQualityEvents([
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-01T10:00:00.000Z',
        served_tokens: 100,
      }),
      makeQualityCallEvent({
        tool: 'search',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T10:00:00.000Z',
        served_tokens: 150,
        model: 'sonnet',
        retry: true,
        evidence: 'weak',
        confidence: 'medium',
        freshness: 'fresh',
      }),
      makeQualityCallEvent({
        tool: 'get_symbol',
        session_id: 'sess-a',
        project_id: 'proj-a',
        client: 'claude-code',
        timestamp: '2026-01-02T12:00:00.000Z',
        served_tokens: 100,
      }),
    ]);
  }

  it('renders scope, counts, outcome labels and top tools in a single line', () => {
    const receipt = buildQualityReceipt(baseEntries(), { now: NOW, sessionId: 'sess-a' });
    expect(formatQualityReceiptText(receipt)).toBe(
      'quality receipt session/sess-a @2026-01-12: 3 calls (0 fail, 1 retry), ' +
        '350 served / 2000 baseline (82.5% saved) | ' +
        'ev s/w/e/n=2/1/0/0 cf h/m/l/u=0/1/0/2 fr f/s/u=1/0/2 | ' +
        'top search:2/950, get_symbol:1/700',
    );
  });

  it('renders zeroed receipts without a top section', () => {
    const receipt = buildQualityReceipt([], { now: NOW });
    expect(formatQualityReceiptText(receipt)).toBe(
      'quality receipt all @2026-01-12: 0 calls (0 fail, 0 retry), ' +
        '0 served / 0 baseline (0% saved) | ' +
        'ev s/w/e/n=0/0/0/0 cf h/m/l/u=0/0/0/0 fr f/s/u=0/0/0',
    );
  });

  it('joins scope, client and session labels with slashes', () => {
    const receipt = buildQualityReceipt(baseEntries(), {
      now: NOW,
      sessionId: 'sess-a',
      client: 'Claude Code',
      scope: 'all',
    });
    const text = formatQualityReceiptText(receipt);
    expect(text.startsWith('quality receipt all/claude-code/sess-a @2026-01-12: ')).toBe(true);
    expect(text).toContain('ev s/w/e/n=');
    expect(text).toContain('cf h/m/l/u=');
    expect(text).toContain('fr f/s/u=');
    expect(text).toContain('| top ');
  });

  it('omits the top section when includeTools is false', () => {
    const receipt: QualityReceipt = buildQualityReceipt(baseEntries(), {
      now: NOW,
      sessionId: 'sess-a',
      includeTools: false,
    });
    expect(formatQualityReceiptText(receipt)).not.toContain('| top ');
  });
});
