/**
 * Pure invariants for the committed one-shot runner results and renderer.
 * No model, network, or built server is used.
 */
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const HERE = import.meta.dirname;

type MutableRun = {
  id: string;
  task?: string;
  budgetEffective?: number;
  rc?: number;
  note?: string;
  verify?: unknown;
  eval?: { pass?: boolean; score?: string; missed?: string[] };
  tokens?: Record<string, number>;
  modelCalls?: number;
  attempts?: number;
};

type MutableResults = {
  suites: {
    'scenario-c': { runs: MutableRun[] };
  };
};

type Results = {
  schema: string;
  suites: Record<
    string,
    {
      baselines: Array<{ id: string; tokens: Record<string, number> }>;
      runs: Array<{ id: string; measurement: string; tokens: Record<string, number> }>;
    }
  >;
  comparisons: {
    scenarioC: { baselineByTask: Record<string, string> };
    nokia: { freshBaselineByVariant: Record<string, string>; archivedBaseline: string };
  };
};

function loadResults(file: string): Results {
  return JSON.parse(readFileSync(join(HERE, file), 'utf8')) as Results;
}

const results = loadResults('results-rc10.json');

describe('oneshot results invariants', () => {
  it('keeps the documented schema and token identities on every record', () => {
    for (const file of ['results-rc10.json', 'results-rc8.json']) {
      const data = loadResults(file);
      expect(data.schema).toBe('oneshot-runner-bench/v1');
      for (const suiteName of ['scenario-c', 'nokia']) {
        const suite = data.suites[suiteName];
        for (const record of [...suite.baselines, ...suite.runs]) {
          const t = record.tokens;
          expect(t.prompt).toBe(t.inputFresh + t.cacheRead + t.cacheWrite);
          expect(t.completion).toBe(t.output + t.reasoning);
          expect(t.total).toBe(t.prompt + t.completion);
        }
      }
    }
  });

  it('resolves every comparison baseline id to a record', () => {
    for (const suiteName of ['scenario-c', 'nokia']) {
      const suite = results.suites[suiteName];
      const ids = new Set([...suite.baselines, ...suite.runs].map((r) => r.id));
      if (suiteName === 'scenario-c') {
        for (const id of Object.values(results.comparisons.scenarioC.baselineByTask)) {
          expect(ids.has(id), `missing Scenario C baseline ${id}`).toBe(true);
        }
      } else {
        for (const id of Object.values(results.comparisons.nokia.freshBaselineByVariant)) {
          expect(ids.has(id), `missing Nokia fresh baseline ${id}`).toBe(true);
        }
        expect(ids.has(results.comparisons.nokia.archivedBaseline)).toBe(true);
      }
    }
  });

  it('renders the rc.10 tables with the expected headline savings', () => {
    const run = spawnSync(process.execPath, [join(HERE, 'summarize.mjs')], {
      encoding: 'utf8',
    });
    expect(run.status).toBe(0);
    const out = run.stdout;
    // Scenario C default-budget mean: 14,464.67 vs 132,312.5 -> 89.07% saved.
    expect(out).toContain('14,464.67');
    expect(out).toContain('89.07%');
    // Scenario C 8k mean: 13,072.33 -> 90.12% saved.
    expect(out).toContain('13,072.33');
    expect(out).toContain('90.12%');
    // Nokia plain n=3 mean 63,790.67 -> 96.77% vs fresh plain, 97.73% vs archived.
    expect(out).toContain('63,790.67');
    expect(out).toContain('96.77%');
    expect(out).toContain('97.73%');
    // Failed Nokia zodchi runs are excluded and never given a savings figure.
    expect(out).toContain('not reported (upstream model timeouts)');
    // External reference must be labelled, never pooled.
    expect(out).toContain('not apples-to-apples');
    expect(out).toContain('-91.6%');
  });

  it('renders the labelled rc.8 prior view from its own results file', () => {
    const run = spawnSync(
      process.execPath,
      [join(HERE, 'summarize.mjs'), '--results', 'results-rc8.json', '--measurement', 'rc8'],
      { encoding: 'utf8' },
    );
    expect(run.status).toBe(0);
    const out = run.stdout;
    // Scenario C default-budget mean: 18,742 vs 132,312.5 -> 85.84% saved.
    expect(out).toContain('18,742');
    expect(out).toContain('85.84%');
    // Nokia all n=5 mean 40,910.6 -> 97.93% vs fresh plain, 98.54% vs archived.
    expect(out).toContain('40,910.6');
    expect(out).toContain('97.93%');
    expect(out).toContain('98.54%');
  });

  it('reports a zero-success Scenario C cell as not reported without corrupting the combined mean', () => {
    const data = JSON.parse(
      readFileSync(join(HERE, 'results-rc10.json'), 'utf8'),
    ) as MutableResults;
    const scenarioC = data.suites['scenario-c'];
    const markFailed = (run: MutableRun) => {
      run.rc = 1;
      run.verify = null;
      run.note = 'failed after retry: model request timeout after 300000ms';
      run.eval = { pass: false, score: '0/11', missed: [] };
      run.tokens = {
        prompt: 0,
        inputFresh: 0,
        cacheRead: 0,
        cacheWrite: 0,
        output: 0,
        reasoning: 0,
        completion: 0,
        total: 0,
      };
      run.modelCalls = 1;
      run.attempts = 0;
    };
    const defaultRuns = (task: string) =>
      scenarioC.runs.filter(
        (run) => run.task === task && run.budgetEffective === 16000 && run.rc === 0,
      );
    const p1Default = defaultRuns('p1');
    expect(p1Default.length).toBe(3);
    for (const run of p1Default) markFailed(run);

    const dir = mkdtempSync(join(tmpdir(), 'oneshot-summarize-'));
    try {
      const fixture = join(dir, 'zero-p1-default.json');
      writeFileSync(fixture, JSON.stringify(data));
      const run = spawnSync(
        process.execPath,
        [join(HERE, 'summarize.mjs'), '--results', fixture, '--measurement', 'rc10'],
        { encoding: 'utf8' },
      );
      expect(run.status).toBe(0);
      const out = run.stdout;
      // Failed rows stay in the per-run table with a timeout label and a failed-runs note.
      for (const entry of p1Default) expect(out).toContain(`\`${entry.id}\``);
      expect(out).toContain('failed (300 s model timeout) | 0/11 (failed) | — |');
      expect(out).toContain(
        'Failed runs (`C_p1_fixed_with_r56`, `C_p1_fixed_with_r57`, `C_p1_fixed_with_r58`)',
      );
      // The zero-success cell renders honestly and the combined mean uses only p2's cell.
      expect(out).toContain('| p1 | 98,110 | not reported (0 ok) | — | 7,458 | 92.40% |');
      expect(out).toContain(
        '| mean (p1+p2, default budget) | 132,312.5 | 15,487.67 | 88.29% | — | — |',
      );
      expect(out).not.toContain('| p1 | 98,110 | 0 | 100.00% |');
      expect(out).not.toContain('7,743');
      expect(out).toContain('Combined means average only cells with successful runs');

      // If every cell in a budget has zero successes, the combined mean is not reported either.
      for (const entry of defaultRuns('p2')) markFailed(entry);
      const allFailedFixture = join(dir, 'zero-default-budget.json');
      writeFileSync(allFailedFixture, JSON.stringify(data));
      const allFailed = spawnSync(
        process.execPath,
        [join(HERE, 'summarize.mjs'), '--results', allFailedFixture, '--measurement', 'rc10'],
        { encoding: 'utf8' },
      );
      expect(allFailed.status).toBe(0);
      expect(allFailed.stdout).toContain(
        '| mean (p1+p2, default budget) | 132,312.5 | not reported | — | — | — |',
      );
      expect(allFailed.stdout).not.toContain('| 0 | 100.00% |');
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it('is deterministic across repeated renders', () => {
    const args = [join(HERE, 'summarize.mjs')];
    const a = spawnSync(process.execPath, args, { encoding: 'utf8' });
    const b = spawnSync(process.execPath, args, { encoding: 'utf8' });
    expect(a.status).toBe(0);
    expect(b.status).toBe(0);
    expect(a.stdout).toBe(b.stdout);
  });
});
