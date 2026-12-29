import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM } from 'jsdom';
import { describe, expect, it } from 'vitest';

const html = readFileSync(join(import.meta.dirname, '..', '..', 'docs', 'index.html'), 'utf8');
const document = new JSDOM(html).window.document;
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, ' ').trim();

describe('homepage DeepSeek benchmark placement and documentation', () => {
  it('removes the standalone DeepSeek reasoning-effort block and its CSS', () => {
    expect(document.querySelector('#deepseek-benchmark')).toBeNull();
    expect(document.querySelector('#deepseek-effort-title')).toBeNull();
    expect(html).not.toContain('deepseek-benchmark');
    expect(html).not.toMatch(/\.ds-(delta|step)/);
    expect(html).not.toContain('DeepSeek V4.1 Flash by reasoning effort');
  });

  it('leaves the homepage stat block at Up to 99.7% prefill savings and makes no competing headline', () => {
    const nokia = JSON.parse(
      readFileSync(
        join(import.meta.dirname, '..', '..', 'docs', '_data', 'nokia_homepage_benchmark.json'),
        'utf8',
      ),
    ) as { prefill_up_to_pct: number };
    expect(nokia.prefill_up_to_pct).toBe(99.7);
    expect(html).toContain(
      '<span class="metrics-strip-value"><span class="metrics-strip-up">Up to</span> {{ nokia.prefill_up_to_pct }}%</span>',
    );
    expect(html).toContain('<p class="metrics-strip-label">prefill savings</p>');
    const labels = [...document.querySelectorAll('.metrics-strip-label')]
      .map((node) => text(node) ?? '')
      .filter((label) => /prefill savings/i.test(label));
    expect(labels).toEqual(['prefill savings']);
    const headings = [...document.querySelectorAll('h1, h2, h3, h4')]
      .map((node) => text(node) ?? '')
      .filter((heading) => /prefill savings/i.test(heading));
    expect(headings).toEqual([]);
  });

  it('documents the separate cohort in benchmarks.md without pooling it', () => {
    const benchmarks = readFileSync(
      join(import.meta.dirname, '..', '..', 'docs', 'benchmarks.md'),
      'utf8',
    );
    expect(benchmarks).toContain(
      '## DeepSeek V4.1 Flash by reasoning effort {#deepseek-reasoning-effort}',
    );
    expect(benchmarks).toContain('not pooled');
    expect(benchmarks).toContain('Seven of 18 runs hit the 45-minute cap');
    expect(benchmarks).toContain('trace-mcp` 4.3.0');
  });

  it('backs the homepage max/with cell with the committed split-files manifest', () => {
    const root = join(import.meta.dirname, '..', '..');
    const manifest = JSON.parse(
      readFileSync(
        join(root, 'benchmarks', 'nokia-deepseek', '2026-12-29-max-split', 'manifest.json'),
        'utf8',
      ),
    ) as {
      measurement: { oneshot_args: string; trace_mcp: string };
      runs: Array<Record<string, unknown>>;
    };
    const data = JSON.parse(
      readFileSync(join(root, 'docs', '_data', 'nokia_deepseek_effort.json'), 'utf8'),
    ) as { runs: Array<Record<string, unknown>> };
    const runs = manifest.runs;
    expect(manifest.measurement.oneshot_args).toBe('--split-files');
    expect(manifest.measurement.trace_mcp).toBe('4.5.0');
    expect(runs).toHaveLength(3);
    expect(
      runs.every(
        (run) =>
          run.effort === 'max' &&
          run.arm === 'with' &&
          run.passed === true &&
          run.usage_known === true &&
          run.priced === true &&
          run.timed_out === false,
      ),
    ).toBe(true);
    const median = (values: number[]) =>
      values.sort((a, b) => a - b)[Math.floor(values.length / 2)];
    const row = data.runs.find((run) => run.effort === 'max' && run.arm === 'with')!;
    expect(row.status).toBe('ok');
    expect(row.passed).toBe(runs.filter((run) => run.passed === true).length);
    expect(row.known).toBe(runs.filter((run) => run.usage_known === true).length);
    expect(row.output_tokens).toBe(median(runs.map((run) => run.output_tokens as number)));
    expect(row.prefill_tokens).toBe(median(runs.map((run) => run.input_tokens as number)));
    expect(row.cost_usd).toBeCloseTo(median(runs.map((run) => run.cost_usd as number)), 10);
  });

  it('scopes the section footer to the 27 Dec matrix and documents the DeepSeek cohorts', () => {
    const note = document.querySelector('#benchmarks .bench-note');
    expect(note).not.toBeNull();
    expect(note?.querySelector(':scope > span')?.textContent).toBe(
      '27 Dec matrix: one run per cell · DeepSeek: three runs per cell',
    );
    const details = text(note?.querySelector('details'));
    for (const phrase of [
      '27 Dec 2026 matrix for the seven single-run models',
      'trace-mcp 4.1.0 oneshot',
      'DeepSeek V4.1 Flash: three runs per cell with trace-mcp 4.3.0 via OpenCode Go',
      'except max with trace-mcp, a 29 Dec 2026 rerun on trace-mcp 4.5.0 + PR #2268 in --split-files mode',
      'Low is from the 28 Dec 2026 cohort (45-minute cap)',
      'high and max are from the 29 Dec 2026 cohort (180-minute cap)',
    ]) {
      expect(details, phrase).toContain(phrase);
    }
  });
});
