/**
 * The Usage savings screen's pure shaping logic: which period to open on,
 * how a windowed period is zero-filled for the chart, and how a long
 * all-time history is grouped by week. The savings figures themselves are
 * the daemon's (`src/savings-report.ts`, tested there); these helpers only
 * turn the daily series into chart points and must never change a total.
 */
import { describe, expect, it } from 'vitest';
import {
  bucketizeDaily,
  chartPointsFor,
  defaultPeriodId,
  heroCopyKey,
  partialSince,
  periodsOf,
  windowedPoints,
} from '../Savings';

function day(date: string, tokens_saved: number) {
  return {
    date,
    calls: 10,
    baseline_tokens: tokens_saved * 2,
    response_tokens: tokens_saved,
    tokens_saved,
    reduction_pct: 50,
  };
}

describe('defaultPeriodId', () => {
  const base = {
    id: 'all' as const,
    days: null,
    enough_data: true,
    tracked: true,
    calls: 100,
    baseline_tokens: 0,
    response_tokens: 0,
    tokens_saved: 0,
    reduction_pct: 0,
    usd_saved: 0,
  };
  const win = (id: '7d' | '30d' | '90d', over: Partial<typeof base> = {}) => ({
    ...base,
    id,
    days: 7,
    ...over,
  });

  it('opens on the shortest window that has enough measured calls', () => {
    expect(defaultPeriodId([win('7d'), win('30d'), base])).toBe('7d');
    expect(defaultPeriodId([win('7d', { enough_data: false }), win('30d'), base])).toBe('30d');
  });

  it('skips untracked windows (a store from before daily tracking)', () => {
    expect(
      defaultPeriodId([win('7d', { tracked: false, enough_data: false }), win('30d', {
        tracked: false,
        enough_data: false,
      }), base]),
    ).toBe('all');
  });
});

describe('partialSince', () => {
  const base = {
    id: '90d' as const,
    days: 90,
    enough_data: false,
    tracked: true,
    calls: 16,
    baseline_tokens: 0,
    response_tokens: 0,
    tokens_saved: 0,
    reduction_pct: 0,
    usd_saved: 0,
  };

  it('names the day daily tracking began inside the window', () => {
    expect(partialSince({ ...base, partial: true, tracked_from: '2026-12-19' })).toBe('2026-12-19');
  });

  it('is null for covered windows and daemons predating the flag', () => {
    expect(partialSince(base)).toBeNull();
    expect(partialSince({ ...base, partial: false, tracked_from: '2026-05-01' })).toBeNull();
    expect(partialSince({ ...base, tracked: false, partial: true, tracked_from: null })).toBeNull();
  });
});

describe('windowedPoints', () => {
  it('zero-fills every day of the window ending today', () => {
    const points = windowedPoints(
      [day('2026-09-07', 600), day('2026-09-05', 100), day('2026-08-01', 999)],
      7,
      '2026-09-07',
    );
    expect(points).toEqual([
      { date: '2026-09-01', tokens_saved: 0 },
      { date: '2026-09-02', tokens_saved: 0 },
      { date: '2026-09-03', tokens_saved: 0 },
      { date: '2026-09-04', tokens_saved: 0 },
      { date: '2026-09-05', tokens_saved: 100 },
      { date: '2026-09-06', tokens_saved: 0 },
      { date: '2026-09-07', tokens_saved: 600 },
    ]);
  });
});

describe('bucketizeDaily', () => {
  it('passes a short history through day by day', () => {
    expect(bucketizeDaily([day('2026-09-06', 5), day('2026-09-07', 7)])).toEqual([
      { date: '2026-09-06', tokens_saved: 5 },
      { date: '2026-09-07', tokens_saved: 7 },
    ]);
  });

  it('groups a long history by UTC calendar week, labelled by Monday, preserving the sum', () => {
    const daily = Array.from({ length: 200 }, (_, i) =>
      day(new Date(Date.UTC(2026, 0, 1 + i)).toISOString().slice(0, 10), 10),
    );
    const points = bucketizeDaily(daily);
    expect(points.reduce((s, p) => s + p.tokens_saved, 0)).toBe(2000);
    // 2026-01-01 is a Thursday: the first bar is its Monday week (from 2025-12-29).
    expect(points[0]?.date).toBe('2025-12-29');
    for (const p of points) {
      expect(new Date(`${p.date}T00:00:00Z`).getUTCDay()).toBe(1); // Monday
    }
  });

  it('sums sparse days into their calendar week instead of chunking consecutive entries', () => {
    const points = bucketizeDaily(
      [
        day('2026-01-05', 10), // Monday
        day('2026-01-07', 5), // same week
        day('2026-01-12', 7), // next Monday
        day('2026-02-02', 3), // a Monday three weeks later — gaps do not merge weeks
      ],
      2,
    );
    expect(points).toEqual([
      { date: '2026-01-05', tokens_saved: 15 },
      { date: '2026-01-12', tokens_saved: 7 },
      { date: '2026-02-02', tokens_saved: 3 },
    ]);
  });
});

describe('chartPointsFor', () => {
  it('ends a windowed chart on the report as_of date, not the renderer date', () => {
    const period = {
      id: '7d' as const,
      days: 7,
      enough_data: true,
      tracked: true,
      calls: 50,
      baseline_tokens: 0,
      response_tokens: 0,
      tokens_saved: 0,
      reduction_pct: 0,
      usd_saved: 0,
    };
    const points = chartPointsFor(period, [day('2026-09-01', 5), day('2026-09-07', 7)], '2026-09-07');
    expect(points).toHaveLength(7);
    expect(points[0]?.date).toBe('2026-09-01');
    expect(points[points.length - 1]).toEqual({ date: '2026-09-07', tokens_saved: 7 });
  });

  it('clips a partial window at the first tracked day instead of zero-filling untracked days', () => {
    const period = {
      id: '7d' as const,
      days: 7,
      enough_data: true,
      tracked: true,
      partial: true,
      tracked_from: '2026-09-05',
      calls: 50,
      baseline_tokens: 0,
      response_tokens: 0,
      tokens_saved: 0,
      reduction_pct: 0,
      usd_saved: 0,
    };
    const points = chartPointsFor(period, [day('2026-09-07', 7)], '2026-09-07');
    // 2026-09-01..04 were never tracked (recording began 09-05): they are
    // absent, not zero bars. Tracked-but-quiet days (09-05, 09-06) stay.
    expect(points).toEqual([
      { date: '2026-09-05', tokens_saved: 0 },
      { date: '2026-09-06', tokens_saved: 0 },
      { date: '2026-09-07', tokens_saved: 7 },
    ]);
  });
});

describe('heroCopyKey', () => {
  it('names the Opus reference rate only for a reference-priced report', () => {
    expect(heroCopyKey('reference')).toBe('heroUsd');
    expect(heroCopyKey('detected')).toBe('heroUsdDetected');
    // An older daemon's Haiku floor must never be labelled as the Opus rate.
    expect(heroCopyKey('fallback')).toBe('heroUsdLegacy');
    expect(heroCopyKey(undefined)).toBe('heroUsdLegacy');
  });
});

describe('periodsOf', () => {
  it('synthesizes the all-time slice from top-level fields for an older daemon', () => {
    const periods = periodsOf({
      enough_data: true,
      calls: 10,
      unmeasured_calls: 0,
      baseline_tokens: 1000,
      response_tokens: 400,
      tokens_saved: 600,
      reduction_pct: 60,
      usd_saved_floor: 3,
      price_model: 'claude-opus-4-6',
      price_per_mtok_usd: 5,
      since: null,
      methodology_url: '',
    });
    expect(periods).toHaveLength(1);
    expect(periods[0]).toMatchObject({ id: 'all', tokens_saved: 600, usd_saved: 3 });
  });
});
