import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  type Baseline,
  compareToBaseline,
  DEFAULT_BASELINE_PATH,
  DEFAULT_FIXTURE_PATH,
  loadBaseline,
  loadFixtures,
  parseQueriesJsonc,
  type QueryFixture,
  type QueryRun,
  REGRESSION_THRESHOLD,
  runReplay,
  scoreQueryResult,
  validateFixtures,
} from '../../scripts/replay-eval.js';

const ROOT = path.resolve(import.meta.dirname, '../..');
const tmpDirs: string[] = [];

afterEach(() => {
  for (const dir of tmpDirs.splice(0)) {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

function makeRoot(fixtures: QueryFixture[], baseline?: Partial<Baseline>): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'replay-eval-test-'));
  tmpDirs.push(root);
  fs.mkdirSync(path.join(root, 'benchmarks/replay'), { recursive: true });
  fs.writeFileSync(
    path.join(root, 'package.json'),
    JSON.stringify({ name: 'replay-test-fixture', version: '9.9.9' }),
  );
  fs.writeFileSync(path.join(root, DEFAULT_FIXTURE_PATH), JSON.stringify(fixtures));
  if (baseline) {
    const base: Baseline = {
      ndcg_at_k: 1,
      mrr: 1,
      recall_at_k: 1,
      k: 10,
      generated_at: '2026-01-01T00:00:00.000Z',
      ...baseline,
    };
    fs.writeFileSync(path.join(root, DEFAULT_BASELINE_PATH), JSON.stringify(base));
  }
  return root;
}

function fakeRuns(fixtures: QueryFixture[], metrics: Partial<QueryRun['metrics']>[]): QueryRun[] {
  return fixtures.map((fixture, index) => ({
    fixture,
    metrics: {
      ndcg_at_k: 1,
      mrr: 1,
      recall_at_k: 1,
      k: 10,
      ...(metrics[index] ?? {}),
    },
  }));
}

describe('replay harness fixtures', () => {
  it('parses JSONC with comments and trailing commas', () => {
    const parsed = parseQueriesJsonc(`// comment
      [
        { "query": "Alpha", "expected_match_substrings": ["Alpha#class", "alpha.ts",], },
      ]`);
    expect(parsed).toEqual([
      { query: 'Alpha', expected_match_substrings: ['Alpha#class', 'alpha.ts'] },
    ]);
  });

  it('rejects malformed JSONC and non-array fixture files', () => {
    expect(() => parseQueriesJsonc('[{ "query": "A" ')).toThrow(/Invalid JSONC/);
    expect(() => parseQueriesJsonc('{ "query": "A" }')).toThrow(/must be a JSON array/);
  });

  it('validates the committed fixture file: unique queries, non-empty substrings, multi-language coverage', () => {
    const fixtures = loadFixtures(path.join(ROOT, DEFAULT_FIXTURE_PATH));
    expect(fixtures.length).toBeGreaterThanOrEqual(40);
    expect(validateFixtures(fixtures)).toEqual([]);
    for (const fixture of fixtures) {
      expect(fixture.expected_match_substrings.length).toBeGreaterThan(0);
      expect(fixture.expected_match_substrings.every((sub) => sub.trim().length > 0)).toBe(true);
    }
    const substrings = fixtures.flatMap((fixture) => fixture.expected_match_substrings);
    expect(substrings.some((sub) => sub.includes('src/'))).toBe(true);
    expect(substrings.some((sub) => sub.includes('tests/fixtures/'))).toBe(true);
    expect(substrings.some((sub) => sub.includes('rust/fixtures/languages/'))).toBe(true);
  });

  it('keeps the committed baseline metadata in sync with the fixture set', () => {
    const fixtures = loadFixtures(path.join(ROOT, DEFAULT_FIXTURE_PATH));
    const baseline = loadBaseline(path.join(ROOT, DEFAULT_BASELINE_PATH));
    expect(baseline).not.toBeNull();
    expect(baseline?.query_count).toBe(fixtures.length);
    expect(baseline?.k).toBe(10);
    for (const key of ['ndcg_at_k', 'mrr', 'recall_at_k'] as const) {
      expect(baseline?.[key]).toBeGreaterThanOrEqual(0);
      expect(baseline?.[key]).toBeLessThanOrEqual(1);
    }
  });

  it('reports missing queries, empty substrings and duplicates', () => {
    const errors = validateFixtures([
      { query: 'Foo', expected_match_substrings: ['Foo#class'] },
      { query: 'foo', expected_match_substrings: [] },
      { query: '   ', expected_match_substrings: [''] },
    ]);
    expect(errors.some((e) => e.includes('duplicate query "foo"'))).toBe(true);
    expect(
      errors.some((e) => e.includes('expected_match_substrings') && e.includes('non-empty array')),
    ).toBe(true);
    expect(errors.some((e) => e.includes('"query" must be a non-empty string'))).toBe(true);
    expect(errors.some((e) => e.includes('non-empty string'))).toBe(true);
  });

  it('rejects an empty fixture list', () => {
    expect(validateFixtures([])).toEqual(['replay fixtures must contain at least one query']);
  });
});

describe('replay scoring', () => {
  const fixture: QueryFixture = {
    query: 'Alpha',
    expected_match_substrings: ['pkg/alpha.ts::Alpha#class'],
  };

  it('scores a top-1 hit perfectly', () => {
    const metrics = scoreQueryResult(fixture, [
      'pkg/alpha.ts::Alpha#class',
      'other.ts::Beta#function',
    ]);
    expect(metrics).toEqual({ ndcg_at_k: 1, mrr: 1, recall_at_k: 1, k: 10 });
  });

  it('penalizes a relevant hit below rank 1', () => {
    const metrics = scoreQueryResult(fixture, [
      'other.ts::Beta#function',
      'pkg/alpha.ts::Alpha#class',
    ]);
    expect(metrics.ndcg_at_k).toBeCloseTo(1 / Math.log2(3), 6);
    expect(metrics.mrr).toBe(0.5);
    expect(metrics.recall_at_k).toBe(1);
  });

  it('returns zeros when no expected substring matches (a true miss)', () => {
    expect(scoreQueryResult(fixture, ['other.ts::Beta#function'])).toEqual({
      ndcg_at_k: 0,
      mrr: 0,
      recall_at_k: 0,
      k: 10,
    });
  });
});

describe('replay regression threshold', () => {
  const baseline: Baseline = {
    ndcg_at_k: 1,
    mrr: 1,
    recall_at_k: 1,
    k: 10,
    generated_at: '2026-01-01T00:00:00.000Z',
  };

  it('passes when metrics are unchanged', () => {
    const result = compareToBaseline(baseline, baseline);
    expect(result.failed).toBe(false);
    expect(result.checks.every((check) => !check.regressed)).toBe(true);
  });

  it('allows a drop of exactly 2% relative to baseline', () => {
    const result = compareToBaseline({ ndcg_at_k: 0.98, mrr: 1, recall_at_k: 1, k: 10 }, baseline);
    expect(result.failed).toBe(false);
  });

  it('fails when any aggregate metric drops more than 2% relative', () => {
    const result = compareToBaseline({ ndcg_at_k: 1, mrr: 0.97, recall_at_k: 1, k: 10 }, baseline);
    expect(result.failed).toBe(true);
    expect(result.checks.find((check) => check.key === 'mrr')?.regressed).toBe(true);
  });

  it('honors a custom threshold and handles a zero baseline', () => {
    const custom = compareToBaseline(
      { ndcg_at_k: 0.97, mrr: 1, recall_at_k: 1, k: 10 },
      baseline,
      0.05,
    );
    expect(custom.failed).toBe(false);

    const zeroBase = compareToBaseline(
      { ndcg_at_k: 0, mrr: 0, recall_at_k: 0, k: 10 },
      { ...baseline, ndcg_at_k: 0, mrr: 0, recall_at_k: 0 },
    );
    expect(zeroBase.failed).toBe(false);
  });

  it('loads and validates baseline JSON', () => {
    const root = makeRoot([{ query: 'Alpha', expected_match_substrings: ['Alpha'] }], {
      ndcg_at_k: 0.9,
      query_count: 1,
    });
    const loaded = loadBaseline(path.join(root, DEFAULT_BASELINE_PATH));
    expect(loaded?.ndcg_at_k).toBe(0.9);
    expect(loadBaseline(path.join(root, 'missing.json'))).toBeNull();

    const badPath = path.join(root, 'bad-baseline.json');
    fs.writeFileSync(badPath, JSON.stringify({ ndcg_at_k: 'not-a-number' }));
    expect(() => loadBaseline(badPath)).toThrow(/finite number/);
  });
});

describe('runReplay exit behavior', () => {
  const fixtures: QueryFixture[] = [
    { query: 'Alpha', expected_match_substrings: ['Alpha#class'] },
    { query: 'Beta', expected_match_substrings: ['Beta#function'] },
  ];

  it('returns 0 and averages per-query metrics when within tolerance', async () => {
    const root = makeRoot(fixtures, {
      ndcg_at_k: 0.75,
      mrr: 0.75,
      recall_at_k: 1,
      query_count: 2,
    });
    const lines: string[] = [];
    const runs: QueryRun[] = fakeRuns(fixtures, [{}, { ndcg_at_k: 0.5, mrr: 0.5 }]);
    const code = await runReplay({
      root,
      runQueries: async () => runs,
      log: (line) => lines.push(line),
    });
    expect(code).toBe(0);
    expect(lines.join('\n')).toContain('nDCG@10    = 0.7500');
    expect(lines.join('\n')).toContain('MRR        = 0.7500');
    expect(lines.join('\n')).toContain('All metrics within tolerance');
  });

  it('returns non-zero when any aggregate metric regresses beyond the threshold', async () => {
    const root = makeRoot(fixtures, {
      ndcg_at_k: 1,
      mrr: 1,
      recall_at_k: 1,
      query_count: 2,
    });
    const lines: string[] = [];
    const errors: string[] = [];
    const code = await runReplay({
      root,
      runQueries: async () => fakeRuns(fixtures, [{}, { ndcg_at_k: 0.9, mrr: 0.9 }]),
      log: (line) => lines.push(line),
      errorLog: (line) => errors.push(line),
    });
    expect(code).toBe(1);
    expect(lines.join('\n')).toContain('REGRESSION');
    expect(errors.join('\n')).toContain(`${(REGRESSION_THRESHOLD * 100).toFixed(0)}%`);
  });

  it('returns non-zero when no baseline exists', async () => {
    const root = makeRoot(fixtures);
    const errors: string[] = [];
    const code = await runReplay({
      root,
      runQueries: async () => fakeRuns(fixtures, [{}, {}]),
      errorLog: (line) => errors.push(line),
    });
    expect(code).toBe(1);
    expect(errors.join('\n')).toContain('No baseline found');
  });

  it('returns non-zero for invalid fixtures before running queries', async () => {
    const root = makeRoot([{ query: 'Alpha', expected_match_substrings: [] }]);
    let called = false;
    const errors: string[] = [];
    const code = await runReplay({
      root,
      runQueries: async () => {
        called = true;
        return [];
      },
      errorLog: (line) => errors.push(line),
    });
    expect(code).toBe(1);
    expect(called).toBe(false);
    expect(errors.join('\n')).toContain('Invalid replay fixtures');
  });

  it('writes baseline metadata on --update-baseline', async () => {
    const root = makeRoot(fixtures);
    const lines: string[] = [];
    const code = await runReplay({
      root,
      updateBaseline: true,
      runQueries: async () =>
        fakeRuns(fixtures, [
          { ndcg_at_k: 0.9, mrr: 0.8 },
          { ndcg_at_k: 0.7, mrr: 0.6 },
        ]),
      log: (line) => lines.push(line),
    });
    expect(code).toBe(0);
    expect(lines.join('\n')).toContain('Wrote baseline');

    const written = JSON.parse(
      fs.readFileSync(path.join(root, DEFAULT_BASELINE_PATH), 'utf-8'),
    ) as Baseline;
    expect(written.ndcg_at_k).toBeCloseTo(0.8, 6);
    expect(written.mrr).toBeCloseTo(0.7, 6);
    expect(written.recall_at_k).toBe(1);
    expect(written.k).toBe(10);
    expect(written.query_count).toBe(2);
    expect(written.version).toBe('9.9.9');
    expect(Number.isNaN(Date.parse(written.generated_at))).toBe(false);
  });
});
