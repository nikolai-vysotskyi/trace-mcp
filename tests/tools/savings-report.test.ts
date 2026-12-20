/**
 * TRA-1091. `trace savings`, `trace doctor`, `GET /api/savings` and the desktop
 * app all print `buildSavingsReport()`. These are the properties that make that
 * figure showable to a user, and each one is a way the previous figure was
 * wrong: it came from `calls x constant`, it carried a store written before the
 * correction, and it would have shown a confident zero on an install with four
 * calls in it.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  buildSavingsReport,
  detectActiveModel,
  formatSavingsReport,
  MIN_MEASURED_CALLS,
  OPUS_PRICE_MODEL,
  OPUS_PRICE_PER_MTOK_USD,
  resolveModelInputPrice,
} from '../../src/savings-report.js';
import { emptyMeasured, type MeasuredDaily, type PersistentSavings } from '../../src/savings.js';

function store(over: Partial<PersistentSavings> = {}): PersistentSavings {
  return {
    version: 1,
    total_tokens_saved: 0,
    total_raw_tokens: 0,
    total_calls: 0,
    sessions: 1,
    first_session: '2026-07-01T00:00:00.000Z',
    last_session: '2026-09-07T00:00:00.000Z',
    per_project: {},
    per_tool: {},
    ...over,
  };
}

describe('buildSavingsReport', () => {
  it('reads the measured block, never the totals', () => {
    // A store whose totals are large and whose measured block is small: the
    // pre-TRA-880 shape, where `total_tokens_saved` was calls x constant.
    const r = buildSavingsReport(
      store({
        total_calls: 10_000,
        total_tokens_saved: 25_000_000,
        total_raw_tokens: 30_000_000,
        measured: { calls: 100, tokens_saved: 40_000, raw_tokens: 100_000, actual_tokens: 60_000 },
      }),
    );
    expect(r.enough_data).toBe(true);
    expect(r.tokens_saved).toBe(40_000);
    expect(r.baseline_tokens).toBe(100_000);
    expect(r.response_tokens).toBe(60_000);
    expect(r.reduction_pct).toBe(40);
    expect(r.calls).toBe(100);
    expect(r.unmeasured_calls).toBe(9_900);
  });

  it('states "not enough data" instead of a number below the threshold', () => {
    const r = buildSavingsReport(
      store({
        total_calls: 5,
        measured: { calls: 5, tokens_saved: 4_000, raw_tokens: 10_000, actual_tokens: 6_000 },
      }),
    );
    expect(r.enough_data).toBe(false);
    expect(r.reason).toContain(String(MIN_MEASURED_CALLS));
    expect(formatSavingsReport(r)).not.toContain('4,000');
  });

  it('treats a store with no measured block as unmeasured, not as zero savings', () => {
    // Every store written before TRA-1091 looks like this. Crediting its
    // totals would republish exactly the arithmetic TRA-880 disproved.
    const r = buildSavingsReport(store({ total_calls: 20_000, total_tokens_saved: 50_000_000 }));
    expect(r.enough_data).toBe(false);
    expect(r.tokens_saved).toBe(0);
    expect(r.unmeasured_calls).toBe(20_000);
    expect(r.reason).toContain('20000 earlier calls'); // the sentence names what it excluded
    expect(formatSavingsReport(r)).toContain('not enough data');
  });

  it('handles an empty store', () => {
    const r = buildSavingsReport(null);
    expect(r.enough_data).toBe(false);
    expect(r.calls).toBe(0);
    expect(r.since).toBeNull();
    expect(() => formatSavingsReport(r)).not.toThrow();
  });

  it('prices dollars at the Opus reference rate, not the Haiku floor', () => {
    const r = buildSavingsReport(
      store({
        total_calls: 1_000,
        measured: {
          ...emptyMeasured(),
          calls: 1_000,
          tokens_saved: 2_000_000,
          raw_tokens: 4_000_000,
          actual_tokens: 2_000_000,
        },
      }),
    );
    // 2M tokens at the Opus reference rate ($4/Mtok) — the Haiku floor would print $1.
    expect(r.usd_saved).toBe(8);
    expect(r.usd_saved_floor).toBe(8); // back-compat alias tracks the same figure
    expect(r.price_model).toBe(OPUS_PRICE_MODEL);
    expect(r.price_per_mtok_usd).toBe(OPUS_PRICE_PER_MTOK_USD);
    expect(r.model_source).toBe('reference');
  });

  it('prints the method link and the "at least" framing whenever it prints a number', () => {
    const text = formatSavingsReport(
      buildSavingsReport(
        store({
          total_calls: 100,
          measured: {
            ...emptyMeasured(),
            calls: 100,
            tokens_saved: 50_000,
            raw_tokens: 80_000,
            actual_tokens: 30_000,
          },
        }),
      ),
    );
    expect(text).toContain('at least');
    expect(text).toContain('response-tokens');
    expect(text).toContain('estimate');
    expect(text).toContain('chars/4');
    expect(text).toContain('0.220–0.368');
  });

  // TRA-1698: the figure counts only voluntary calls while the PreToolUse
  // redirect is off — the report must say it is a floor, not the loop's result.
  it('marks the figure as a floor when the redirect hook is off', () => {
    const r = buildSavingsReport(
      store({
        total_calls: 100,
        measured: {
          ...emptyMeasured(),
          calls: 100,
          tokens_saved: 50_000,
          raw_tokens: 80_000,
          actual_tokens: 30_000,
        },
      }),
      { redirectActive: false },
    );
    expect(r.enough_data).toBe(true);
    expect(r.redirect_active).toBe(false);
    expect(formatSavingsReport(r)).toContain('setup-hooks --global');
  });

  it('says nothing about the redirect when the hook is active', () => {
    const r = buildSavingsReport(
      store({
        total_calls: 100,
        measured: {
          ...emptyMeasured(),
          calls: 100,
          tokens_saved: 50_000,
          raw_tokens: 80_000,
          actual_tokens: 30_000,
        },
      }),
      { redirectActive: true },
    );
    expect(r.redirect_active).toBe(true);
    expect(formatSavingsReport(r)).not.toContain('redirect hook');
  });
});

/**
 * A daemon session can run for days. Before TRA-1091 `flush()` was one-shot and
 * only ran at shutdown, so the store every one of these surfaces reads ignored
 * everything the user had just done. Flushing repeatedly is now the normal
 * case — which only works if a second flush writes the delta and not the total.
 */
describe('SavingsTracker.flush is a repeatable delta', () => {
  let home: string;
  let prev: string | undefined;

  beforeEach(() => {
    home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-savings-flush-'));
    prev = process.env.TRACE_MCP_DATA_DIR;
    process.env.TRACE_MCP_DATA_DIR = home;
    vi.resetModules();
  });

  afterEach(() => {
    if (prev === undefined) delete process.env.TRACE_MCP_DATA_DIR;
    else process.env.TRACE_MCP_DATA_DIR = prev;
    fs.rmSync(home, { recursive: true, force: true });
    vi.resetModules();
  });

  it('does not double-count what an earlier flush already wrote', async () => {
    const mod = await import('../../src/savings.js');
    const tracker = new mod.SavingsTracker('/test/project');

    tracker.recordCall('search');
    tracker.recordActualTokens('search', 100); // raw 600 -> saved 500
    tracker.flush();

    const first = mod.loadPersistentSavings();
    expect(first?.total_calls).toBe(1);
    expect(first?.measured?.calls).toBe(1);
    expect(first?.measured?.tokens_saved).toBe(500);

    tracker.flush(); // nothing new happened
    expect(mod.loadPersistentSavings()).toEqual(first);

    tracker.recordCall('get_symbol');
    tracker.recordActualTokens('get_symbol', 300); // raw 800 -> saved 500
    tracker.flush();

    const second = mod.loadPersistentSavings();
    expect(second?.total_calls).toBe(2);
    expect(second?.measured?.calls).toBe(2);
    expect(second?.measured?.tokens_saved).toBe(1000);
    expect(second?.per_tool.search?.calls).toBe(1);
    expect(second?.sessions).toBe(1); // one session, three flushes
  });

  /* The early-return guard used to test only calls and saved tokens. For a
     NO_BASELINE tool both are zero by construction, so a correction arriving
     in a later flush window than its recordCall was dropped and never reached
     disk — under-reporting exactly the measured count the report gates on. */
  it('writes a correction whose only effect is on the measured block', async () => {
    const mod = await import('../../src/savings.js');
    const tracker = new mod.SavingsTracker('/test/project');

    tracker.recordCall('register_edit'); // NO_BASELINE: rawCost 0, saved 0
    tracker.flush();
    expect(mod.loadPersistentSavings()?.measured?.calls).toBe(0);

    tracker.recordActualTokens('register_edit', 120);
    tracker.flush();

    const after = mod.loadPersistentSavings();
    expect(after?.measured?.calls).toBe(1);
    expect(after?.measured?.actual_tokens).toBe(120);
    expect(after?.measured?.tokens_saved).toBe(0); // no baseline to save against
    expect(after?.total_calls).toBe(1); // and the call is still counted once
  });

  it('counts only calls whose response was actually measured', async () => {
    const mod = await import('../../src/savings.js');
    const tracker = new mod.SavingsTracker('/test/project');
    tracker.recordCall('search'); // never corrected: the response was never counted
    tracker.recordCall('get_symbol');
    tracker.recordActualTokens('get_symbol', 300);
    tracker.flush();

    const saved = mod.loadPersistentSavings();
    expect(saved?.total_calls).toBe(2);
    expect(saved?.measured?.calls).toBe(1);
    expect(saved?.measured?.tokens_saved).toBe(500);
  });

  it('writes measured corrections into the daily bucket for their UTC day, once', async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date('2026-09-07T12:00:00.000Z'));
    try {
      const mod = await import('../../src/savings.js');
      const tracker = new mod.SavingsTracker('/test/project');
      tracker.recordCall('search');
      tracker.recordActualTokens('search', 100); // raw 600 -> saved 500
      tracker.flush();
      tracker.flush(); // delta discipline: the day must not double-count

      const saved = mod.loadPersistentSavings();
      expect(saved?.measured_daily?.['2026-09-07']).toEqual({
        calls: 1,
        tokens_saved: 500,
        raw_tokens: 600,
        actual_tokens: 100,
      });
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('model pricing and detection', () => {
  it('resolves prices for standard Claude and LLM models', () => {
    expect(resolveModelInputPrice('claude-opus-5-5')).toBe(4.0);
    expect(resolveModelInputPrice('claude-opus-5')).toBe(5.0);
    expect(resolveModelInputPrice('claude-opus-4-6')).toBe(5.0);
    expect(resolveModelInputPrice('claude-sonnet-5-5')).toBe(2.0);
    expect(resolveModelInputPrice('claude-sonnet-5')).toBe(2.0);
    expect(resolveModelInputPrice('claude-sonnet-4-6')).toBe(3.0);
    expect(resolveModelInputPrice('claude-fable-5-2')).toBe(8.0);
    expect(resolveModelInputPrice('claude-fable-5')).toBe(10.0);
    expect(resolveModelInputPrice('claude-haiku-5-5')).toBe(0.5);
    expect(resolveModelInputPrice('claude-haiku-4-5')).toBe(1.0);
    expect(resolveModelInputPrice('gpt-4o')).toBe(2.5);
    expect(resolveModelInputPrice('gpt-4o-mini')).toBe(0.15);
    expect(resolveModelInputPrice('o3-mini')).toBe(1.1);
    expect(resolveModelInputPrice('o1')).toBe(15.0);
    expect(resolveModelInputPrice('deepseek-chat')).toBe(0.27);
    expect(resolveModelInputPrice('deepseek-r1')).toBe(0.55);
    expect(resolveModelInputPrice('unknown-custom-model')).toBeNull();
  });

  it('detects model from env override', () => {
    const detected = detectActiveModel({ envModel: 'claude-opus-5' });
    expect(detected.model).toBe('claude-opus-5');
    expect(detected.price_per_mtok_usd).toBe(5.0);
    expect(detected.source).toBe('detected');
  });

  it('attributes the Opus rate to Opus when the override model cannot be priced', () => {
    const detected = detectActiveModel({ envModel: 'unknown-custom-model' });
    expect(detected).toEqual({
      model: OPUS_PRICE_MODEL,
      price_per_mtok_usd: OPUS_PRICE_PER_MTOK_USD,
      source: 'reference',
    });
  });

  it('defaults to the Opus reference rate when no override is set', () => {
    const detected = detectActiveModel({ envModel: '' });
    expect(detected.model).toBe(OPUS_PRICE_MODEL);
    expect(detected.model).toBe('claude-opus-5-5');
    expect(detected.price_per_mtok_usd).toBe(4.0);
    expect(detected.source).toBe('reference');
  });

  it('buildSavingsReport computes dollars based on detected model', () => {
    const r = buildSavingsReport(
      store({
        total_calls: 100,
        measured: {
          ...emptyMeasured(),
          calls: 100,
          tokens_saved: 1_000_000,
          raw_tokens: 2_000_000,
          actual_tokens: 1_000_000,
        },
      }),
      {
        modelInfo: {
          model: 'claude-opus-5',
          price_per_mtok_usd: 5.0,
          source: 'detected',
        },
      },
    );
    expect(r.enough_data).toBe(true);
    expect(r.price_model).toBe('claude-opus-5');
    expect(r.price_per_mtok_usd).toBe(5.0);
    expect(r.model_source).toBe('detected');
    // 1M tokens saved at $5.00/Mtok = $5.00
    expect(r.usd_saved_floor).toBe(5.0);

    const text = formatSavingsReport(r);
    expect(text).toContain('claude-opus-5');
    expect(text).toContain('$5.00/Mtok input');
  });
});

describe('periods and daily series', () => {
  const now = new Date('2026-09-07T12:00:00.000Z');

  function dailyStore(): PersistentSavings {
    const daily: MeasuredDaily = {
      '2026-09-07': { calls: 30, tokens_saved: 6_000, raw_tokens: 10_000, actual_tokens: 4_000 },
      '2026-09-01': { calls: 20, tokens_saved: 5_000, raw_tokens: 10_000, actual_tokens: 5_000 },
      '2026-08-31': { calls: 10, tokens_saved: 2_000, raw_tokens: 4_000, actual_tokens: 2_000 },
      '2026-07-01': { calls: 10, tokens_saved: 2_500, raw_tokens: 5_000, actual_tokens: 2_500 },
      '2026-05-01': { calls: 40, tokens_saved: 10_000, raw_tokens: 20_000, actual_tokens: 10_000 },
    };
    return store({
      total_calls: 110,
      measured: {
        calls: 110,
        tokens_saved: 25_500,
        raw_tokens: 49_000,
        actual_tokens: 23_500,
      },
      measured_daily: daily,
    });
  }

  it('sums windowed periods from daily buckets at the Opus rate', () => {
    const r = buildSavingsReport(dailyStore(), { now, redirectActive: true });
    // The app ends its chart window on this date, so it must be the UTC day
    // the windows were aggregated as of.
    expect(r.as_of).toBe('2026-09-07');
    const byId = Object.fromEntries(r.periods.map((p) => [p.id, p]));

    // 7d window is 2026-09-01..2026-09-07 inclusive: today + the 09-01 bucket.
    expect(byId['7d']).toMatchObject({
      tracked: true,
      enough_data: true,
      calls: 50,
      tokens_saved: 11_000,
      baseline_tokens: 20_000,
      reduction_pct: 55,
    });
    // 30d adds 08-31; 90d adds 07-01; all mirrors the aggregate.
    expect(byId['30d']).toMatchObject({ calls: 60, tokens_saved: 13_000, tracked: true });
    expect(byId['90d']).toMatchObject({ calls: 70, tokens_saved: 15_500, tracked: true });
    expect(byId['all']).toMatchObject({
      days: null,
      calls: 110,
      tokens_saved: 25_500,
      tracked: true,
      enough_data: true,
    });
    // Dollars follow the same Opus reference rate in every period.
    expect(byId['all']?.usd_saved).toBeCloseTo(0.1, 2); // 25,500 tokens at $4.00/Mtok
  });

  it('exposes the daily series ascending with a daily_since when includeDaily is set', () => {
    const r = buildSavingsReport(dailyStore(), { now, redirectActive: true, includeDaily: true });
    expect(r.daily.map((d) => d.date)).toEqual([
      '2026-05-01',
      '2026-07-01',
      '2026-08-31',
      '2026-09-01',
      '2026-09-07',
    ]);
    expect(r.daily_since).toBe('2026-05-01');
    expect(r.daily[4]).toMatchObject({ tokens_saved: 6_000, reduction_pct: 60 });
  });

  it('reports windowed periods as untracked on a legacy store without daily buckets', () => {
    const r = buildSavingsReport(
      store({
        total_calls: 1_000,
        measured: {
          calls: 1_000,
          tokens_saved: 500_000,
          raw_tokens: 1_000_000,
          actual_tokens: 500_000,
        },
      }),
      { now, redirectActive: true },
    );
    const byId = Object.fromEntries(r.periods.map((p) => [p.id, p]));
    expect(byId['7d']).toMatchObject({ tracked: false, enough_data: false, calls: 0 });
    expect(byId['all']).toMatchObject({ tracked: true, enough_data: true, calls: 1_000 });
    expect(r.daily).toEqual([]);
    expect(r.daily_since).toBeNull();
  });

  it('marks windows partial when daily tracking began inside them', () => {
    // The shape that reached a real install the week daily buckets shipped:
    // 26,184 measured calls all-time, but the buckets only exist for the
    // last two days (16 calls). Before this flag every windowed period
    // showed a bare "16 of 25" that read as near-zero usage.
    const r = buildSavingsReport(
      store({
        total_calls: 52_121,
        measured: {
          calls: 26_184,
          tokens_saved: 16_644_649,
          raw_tokens: 29_604_100,
          actual_tokens: 21_377_680,
        },
        measured_daily: {
          '2026-12-19': {
            calls: 15,
            tokens_saved: 11_547,
            raw_tokens: 16_600,
            actual_tokens: 6_077,
          },
          '2026-12-20': { calls: 1, tokens_saved: 890, raw_tokens: 1_500, actual_tokens: 610 },
        },
      }),
      { now: new Date('2026-12-20T12:00:00.000Z'), redirectActive: true },
    );
    const byId = Object.fromEntries(r.periods.map((p) => [p.id, p]));
    expect(byId['7d']).toMatchObject({
      tracked: true,
      partial: true,
      tracked_from: '2026-12-19',
      enough_data: false,
      calls: 16,
    });
    expect(byId['90d']).toMatchObject({ partial: true, tracked_from: '2026-12-19', calls: 16 });
    expect(byId['all']).toMatchObject({ partial: false, enough_data: true, calls: 26_184 });

    const text = formatSavingsReport(r);
    expect(text).toContain('daily tracking began 2026-12-19');
    expect(text).toContain('earlier calls are in the all-time figure');
  });

  it('omits the daily series by default while period sums still track', () => {
    // The MCP get_session_stats payload carries this report: a year of daily
    // buckets must not ride along by default. /api/savings opts in explicitly.
    const r = buildSavingsReport(dailyStore(), { now, redirectActive: true });
    expect(r.daily).toEqual([]);
    expect(r.daily_since).toBeNull();
    expect(r.periods.find((p) => p.id === '7d')).toMatchObject({ tracked: true, calls: 50 });
  });

  it('prints the percent first and the windowed lines in the CLI block', () => {
    const r = buildSavingsReport(dailyStore(), { now, redirectActive: true });
    const text = formatSavingsReport(r);
    expect(text).toContain('52% fewer input tokens'); // 25500/49000 = 52.0%
    expect(text).toContain('Last 7 days: 55% fewer input tokens');
    expect(text).toContain('Opus reference rate claude-opus-5-5 ($4.00/Mtok input)');
    // The fixture's daily tracking (2026-05-01) covers every window, so no
    // window is partial and the CLI says nothing about partial coverage.
    const byId = Object.fromEntries(r.periods.map((p) => [p.id, p]));
    expect(byId['7d']).toMatchObject({ partial: false, tracked_from: '2026-05-01' });
    expect(byId['all']).toMatchObject({ partial: false });
  });
});
