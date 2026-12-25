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
    const load = () =>
      JSON.parse(readFileSync(join(HERE, 'results-rc10.json'), 'utf8')) as MutableResults;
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
    const defaultRuns = (data: MutableResults, task: string) =>
      data.suites['scenario-c'].runs.filter(
        (run) => run.task === task && run.budgetEffective === 16000 && run.rc === 0,
      );
    const render = (dir: string, name: string, data: MutableResults) => {
      const file = join(dir, name);
      writeFileSync(file, JSON.stringify(data));
      const run = spawnSync(
        process.execPath,
        [join(HERE, 'summarize.mjs'), '--results', file, '--measurement', 'rc10'],
        { encoding: 'utf8' },
      );
      expect(run.status).toBe(0);
      return run.stdout;
    };

    const dir = mkdtempSync(join(tmpdir(), 'oneshot-summarize-'));
    try {
      // p1 default cell has zero successes: keep failed rows, report the cell honestly,
      // and leave p2's own savings against its own baseline intact.
      const p1FailedData = load();
      const p1Default = defaultRuns(p1FailedData, 'p1');
      expect(p1Default.length).toBe(3);
      for (const run of p1Default) markFailed(run);
      const out = render(dir, 'zero-p1-default.json', p1FailedData);
      // Failed rows stay in the per-run table with a timeout label and a failed-runs note.
      for (const entry of p1Default) expect(out).toContain(`\`${entry.id}\``);
      expect(out).toContain('failed (300 s model timeout) | 0/11 (failed) | — |');
      expect(out).toContain(
        'Failed runs (`C_p1_fixed_with_r56`, `C_p1_fixed_with_r57`, `C_p1_fixed_with_r58`)',
      );
      expect(out).toContain('| p1 | 98,110 | not reported (0 ok) | — | 7,458 | 92.40% |');
      expect(out).toContain('| p2 | 166,515 | 15,487.67 | 90.70% | 18,686.67 | 88.78% |');
      // The combined mean row must not mix p2's cell mean with the both-prompt baseline mean.
      expect(out).toContain(
        '| mean (p1+p2, default budget) | 132,312.5 | not reported | — | — | — |',
      );
      expect(out).not.toContain('88.29%');
      expect(out).not.toContain('| p1 | 98,110 | 0 | 100.00% |');
      expect(out).not.toContain('7,743');
      expect(out).toContain(
        'Combined means are reported only when both cells have successful runs',
      );

      // p2 default cell has zero successes instead: p1's own savings stay 86.30%, not 89.84%.
      const p2FailedData = load();
      for (const run of defaultRuns(p2FailedData, 'p2')) markFailed(run);
      const p2Out = render(dir, 'zero-p2-default.json', p2FailedData);
      expect(p2Out).toContain('| p1 | 98,110 | 13,441.67 | 86.30% | 7,458 | 92.40% |');
      expect(p2Out).toContain('| p2 | 166,515 | not reported (0 ok) | — | 18,686.67 | 88.78% |');
      expect(p2Out).toContain(
        '| mean (p1+p2, default budget) | 132,312.5 | not reported | — | — | — |',
      );
      expect(p2Out).not.toContain('89.84%');

      // Every default-budget cell has zero successes: the combined mean is not reported either.
      for (const run of defaultRuns(p1FailedData, 'p2')) markFailed(run);
      const allFailed = render(dir, 'zero-default-budget.json', p1FailedData);
      expect(allFailed).toContain(
        '| mean (p1+p2, default budget) | 132,312.5 | not reported | — | — | — |',
      );
      expect(allFailed).not.toContain('| 0 | 100.00% |');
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
