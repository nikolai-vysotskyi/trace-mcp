/**
 * Pure invariants for the committed one-shot runner results and renderer.
 * No model, network, or built server is used.
 */
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const HERE = import.meta.dirname;
const results = JSON.parse(readFileSync(join(HERE, 'results-rc8.json'), 'utf8')) as {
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

const scenarioC = results.suites['scenario-c'];
const nokia = results.suites.nokia;

describe('oneshot results invariants', () => {
  it('keeps the documented schema and token identities on every record', () => {
    expect(results.schema).toBe('oneshot-runner-bench/v1');
    for (const suite of [scenarioC, nokia]) {
      for (const record of [...suite.baselines, ...suite.runs]) {
        const t = record.tokens;
        expect(t.prompt).toBe(t.inputFresh + t.cacheRead + t.cacheWrite);
        expect(t.completion).toBe(t.output + t.reasoning);
        expect(t.total).toBe(t.prompt + t.completion);
      }
    }
  });

  it('resolves every comparison baseline id to a record', () => {
    const cIds = new Set([...scenarioC.baselines].map((r) => r.id));
    for (const id of Object.values(results.comparisons.scenarioC.baselineByTask)) {
      expect(cIds.has(id), `missing Scenario C baseline ${id}`).toBe(true);
    }
    const nIds = new Set([...nokia.baselines].map((r) => r.id));
    for (const id of Object.values(results.comparisons.nokia.freshBaselineByVariant)) {
      expect(nIds.has(id), `missing Nokia fresh baseline ${id}`).toBe(true);
    }
    expect(nIds.has(results.comparisons.nokia.archivedBaseline)).toBe(true);
  });

  it('renders the rc.8 tables with the expected headline savings', () => {
    const run = spawnSync(process.execPath, [join(HERE, 'summarize.mjs'), '--measurement', 'rc8'], {
      encoding: 'utf8',
    });
    expect(run.status).toBe(0);
    const out = run.stdout;
    // Scenario C default-budget mean: 18,742 vs 132,312.5 -> 85.84% saved.
    expect(out).toContain('18,742');
    expect(out).toContain('85.84%');
    // Nokia all n=5 mean 40,910.6 -> 97.93% vs fresh plain, 98.54% vs archived.
    expect(out).toContain('40,910.6');
    expect(out).toContain('97.93%');
    expect(out).toContain('98.54%');
    // External reference must be labelled, never pooled.
    expect(out).toContain('not apples-to-apples');
    expect(out).toContain('-91.6%');
  });

  it('is deterministic across repeated renders', () => {
    const args = [join(HERE, 'summarize.mjs'), '--measurement', 'rc8'];
    const a = spawnSync(process.execPath, args, { encoding: 'utf8' });
    const b = spawnSync(process.execPath, args, { encoding: 'utf8' });
    expect(a.status).toBe(0);
    expect(b.status).toBe(0);
    expect(a.stdout).toBe(b.stdout);
  });
});
