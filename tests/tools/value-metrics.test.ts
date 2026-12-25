import { afterEach, describe, expect, it } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';
import { buildSavingsReport } from '../../src/savings-report.js';
import { type PersistentSavings } from '../../src/savings.js';
import { buildValueMetrics } from '../../src/value-metrics.js';
import { createTmpDir, removeTmpDir } from '../test-utils.js';

function store(over: Partial<PersistentSavings> = {}): PersistentSavings {
  return {
    version: 1,
    total_tokens_saved: 0,
    total_raw_tokens: 0,
    total_calls: 0,
    sessions: 1,
    first_session: '2026-09-01T00:00:00.000Z',
    last_session: '2026-09-07T00:00:00.000Z',
    per_project: {},
    per_tool: {},
    ...over,
  };
}

const tmp: string[] = [];
function tmpDir(): string {
  const dir = createTmpDir('trace-mcp-value-');
  tmp.push(dir);
  return dir;
}

afterEach(() => {
  while (tmp.length > 0) removeTmpDir(tmp.pop() as string);
});

describe('buildValueMetrics', () => {
  it('reads zeros and empty lists from an empty install', () => {
    const value = buildValueMetrics(null, { packsDir: path.join(tmpDir(), 'missing') });
    expect(value).toEqual({
      measured_tokens_saved: 0,
      estimated_tokens_saved: 0,
      measured_calls: 0,
      packs_used: 0,
      packs_verified: 0,
      verify_passed: 0,
      verify_failed: 0,
      verify_attempts: 0,
      per_tool: [],
    });
  });

  it('separates measured from estimated tokens and reports measured calls', () => {
    const value = buildValueMetrics(
      store({
        total_tokens_saved: 900_000,
        total_calls: 1200,
        measured: {
          calls: 80,
          tokens_saved: 400_000,
          raw_tokens: 500_000,
          actual_tokens: 100_000,
        },
      }),
      { packsDir: path.join(tmpDir(), 'missing') },
    );
    expect(value.measured_tokens_saved).toBe(400_000);
    expect(value.estimated_tokens_saved).toBe(900_000);
    expect(value.measured_calls).toBe(80);
  });

  it('ranks per-tool savings and shares them against the tracked total', () => {
    const value = buildValueMetrics(
      store({
        per_tool: {
          search: { calls: 40, tokens_saved: 300_000 },
          get_symbol: { calls: 20, tokens_saved: 100_000 },
          unused: { calls: 0, tokens_saved: 0 },
        },
      } as Partial<PersistentSavings>),
      { packsDir: path.join(tmpDir(), 'missing') },
    );
    expect(value.per_tool).toEqual([
      { tool: 'search', calls: 40, tokens_saved: 300_000, share_pct: 75 },
      { tool: 'get_symbol', calls: 20, tokens_saved: 100_000, share_pct: 25 },
    ]);
  });

  it('aggregates task packs and verify_patch outcomes from task_packs/*.json', () => {
    const dir = tmpDir();
    fs.writeFileSync(
      path.join(dir, 'passed.json'),
      JSON.stringify({ attempts: 1, lastResult: { ok: true } }),
    );
    fs.writeFileSync(
      path.join(dir, 'failed.json'),
      JSON.stringify({ attempts: 3, lastResult: { ok: false } }),
    );
    fs.writeFileSync(path.join(dir, 'built.json'), JSON.stringify({ mode: 'create' }));
    fs.writeFileSync(path.join(dir, 'broken.json'), '{not json');
    fs.writeFileSync(path.join(dir, 'ignored.txt'), 'not a pack');

    const value = buildValueMetrics(store(), { packsDir: dir });
    expect(value.packs_used).toBe(3);
    expect(value.packs_verified).toBe(2);
    expect(value.verify_passed).toBe(1);
    expect(value.verify_failed).toBe(1);
    expect(value.verify_attempts).toBe(4);
  });

  it('is attached to the savings report only when includeValue is requested', () => {
    const base = store({
      total_tokens_saved: 50_000,
      measured: {
        calls: 30,
        tokens_saved: 20_000,
        raw_tokens: 30_000,
        actual_tokens: 10_000,
      },
      per_tool: { search: { calls: 30, tokens_saved: 20_000 } },
    });
    const plain = buildSavingsReport(base);
    expect(plain.value).toBeUndefined();

    const withValue = buildSavingsReport(base, {
      includeValue: true,
      packsDir: path.join(tmpDir(), 'missing'),
      now: new Date('2026-09-07T12:00:00.000Z'),
      redirectActive: true,
    });
    expect(withValue.value).toMatchObject({
      measured_tokens_saved: 20_000,
      estimated_tokens_saved: 50_000,
      measured_calls: 30,
      per_tool: [{ tool: 'search', calls: 30, tokens_saved: 20_000, share_pct: 100 }],
    });
  });

  it('memoizes unchanged packs and rereads one that was rewritten', () => {
    const dir = tmpDir();
    const file = path.join(dir, 'pack.json');
    fs.writeFileSync(file, JSON.stringify({ attempts: 1, lastResult: { ok: true } }));
    expect(buildValueMetrics(store(), { packsDir: dir }).verify_attempts).toBe(1);

    fs.writeFileSync(file, JSON.stringify({ attempts: 2, lastResult: { ok: false } }));
    const later = new Date(Date.now() + 2000);
    fs.utimesSync(file, later, later);
    const updated = buildValueMetrics(store(), { packsDir: dir });
    expect(updated.verify_attempts).toBe(2);
    expect(updated.verify_passed).toBe(0);
    expect(updated.verify_failed).toBe(1);
  });
});
