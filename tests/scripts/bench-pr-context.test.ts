import path from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  addSpan,
  covers,
  lossReason,
  median,
  parseCliArgs,
  percentile,
  type Spans,
} from '../../scripts/bench-pr-context.js';

describe('bench-pr-context scoring helpers', () => {
  it('covers only lines inside a recorded span', () => {
    const spans: Spans = new Map();
    addSpan(spans, 'src/a.ts', 10, 20);
    expect(covers(spans, 'src/a.ts', 10)).toBe(true);
    expect(covers(spans, 'src/a.ts', 20)).toBe(true);
    expect(covers(spans, 'src/a.ts', 9)).toBe(false);
    expect(covers(spans, 'src/a.ts', 21)).toBe(false);
    expect(covers(spans, 'src/b.ts', 15)).toBe(false);
  });

  it('normalises path separators so Windows-style paths still match', () => {
    const spans: Spans = new Map();
    addSpan(spans, 'src\\a.ts', 1, 5);
    expect(covers(spans, 'src/a.ts', 3)).toBe(true);
  });

  it('unions multiple spans in the same file', () => {
    const spans: Spans = new Map();
    addSpan(spans, 'src/a.ts', 1, 5);
    addSpan(spans, 'src/a.ts', 30, 40);
    expect(covers(spans, 'src/a.ts', 3)).toBe(true);
    expect(covers(spans, 'src/a.ts', 35)).toBe(true);
    expect(covers(spans, 'src/a.ts', 12)).toBe(false);
  });

  it('computes median for odd and even lengths', () => {
    expect(median([3, 1, 2])).toBe(2);
    expect(median([4, 1, 2, 3])).toBe(2.5);
    expect(median([])).toBe(0);
  });

  it('computes p90 as a real order statistic', () => {
    const xs = Array.from({ length: 10 }, (_, i) => i + 1); // 1..10
    expect(percentile(xs, 90)).toBe(9);
    expect(percentile(xs, 100)).toBe(10);
    expect(percentile([], 90)).toBe(0);
  });
});

describe('bench-pr-context CLI parsing', () => {
  it('parses no flags as a default full run', () => {
    expect(parseCliArgs([])).toEqual({
      mine: false,
      only: undefined,
      limit: undefined,
      bundleBudget: undefined,
      symbolDetail: undefined,
      dumpPrompts: undefined,
    });
  });

  it('parses --mine and comma-separated --only with trimmed entries', () => {
    const cli = parseCliArgs(['--mine', '--only', 'axios/axios#11073, psf/requests#6806']);
    expect(cli.mine).toBe(true);
    expect([...cli.only!]).toEqual(['axios/axios#11073', 'psf/requests#6806']);
  });

  it('parses numeric diagnostics and resolves value paths', () => {
    const cli = parseCliArgs(
      [
        '--limit',
        '10',
        '--bundle-budget',
        '64000',
        '--symbol-detail',
        '/tmp/detail.json',
        '--dump-prompts',
        '/tmp/prompts',
      ],
      '/repo',
    );
    expect(cli.limit).toBe(10);
    expect(cli.bundleBudget).toBe(64000);
    expect(cli.symbolDetail).toBe(path.resolve('/tmp/detail.json'));
    expect(cli.dumpPrompts).toBe(path.resolve('/tmp/prompts'));
  });

  it('does not consume the next flag as a value and defaults valueless flags', () => {
    const cli = parseCliArgs(
      ['--dump-prompts', '--limit', '10', '--only', '--limit', '5'],
      '/repo',
    );
    expect(cli.dumpPrompts).toBe(path.join('/repo', 'benchmarks/pr-context/prompts'));
    expect(cli.limit).toBe(10);
    expect(cli.only).toBeUndefined();

    const symbolDetail = parseCliArgs(['--symbol-detail'], '/repo');
    expect(symbolDetail.symbolDetail).toBe(
      path.join('/repo', 'benchmarks/pr-context/symbol-detail.json'),
    );
  });
});

describe('bench-pr-context loss classification', () => {
  const arm = (tokens: number, readable: number | null = 1) => ({
    tokens,
    changed_symbol_readable: readable,
    dependent_readable: readable,
    dependent_pointed: readable,
  });

  it('classifies coverage loss as truncated before comparing cost', () => {
    expect(
      lossReason({
        baseline: arm(1000, 1),
        trace: arm(2000, 0.8),
        savings_pct: -100,
      }),
    ).toBe('truncated');
  });

  it('classifies equal-or-higher trace cost as costlier, otherwise under-50% saving as marginal', () => {
    expect(
      lossReason({
        baseline: arm(1000),
        trace: arm(1000),
        savings_pct: 0,
      }),
    ).toBe('costlier');
    expect(
      lossReason({
        baseline: arm(1000),
        trace: arm(600),
        savings_pct: 40,
      }),
    ).toBe('marginal');
    expect(
      lossReason({
        baseline: arm(1000),
        trace: arm(400),
        savings_pct: 60,
      }),
    ).toBeNull();
  });
});
