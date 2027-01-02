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
    expect(benchmarks).toContain('All 18 runs finished without hitting the 180-minute cap');
    expect(benchmarks).toContain('trace-mcp` 4.6.0');
    expect(benchmarks).toContain('visual scores were recorded in this cohort');
    expect(benchmarks).toContain(
      'have unknown usage because one mid-run model call lost its usage to a transport',
    );
    expect(benchmarks).toContain('passed the page check but had their');
    expect(benchmarks).toContain('screenshot uses `low_without_r1`, which has no such defect');
    expect(benchmarks).toContain('195,613 + 55,813 + 68,584 output tokens');
    expect(benchmarks).toContain('trace-mcp` 4.3.0 single-call run failed 0/3');
    expect(benchmarks).toContain('median 251,934 output tokens, $0.1527');
  });

  it('backs every homepage cell with the published 2027-01-01 cohort manifest', () => {
    const root = join(import.meta.dirname, '..', '..');
    const manifest = JSON.parse(
      readFileSync(
        join(root, 'benchmarks', 'nokia-deepseek', '2027-01-01', 'manifest.json'),
        'utf8',
      ),
    ) as {
      measurement: { oneshot_args?: string; trace_mcp: string; timeout_min: string };
      config: { cohort: string };
      excluded: Array<{ id: string; reason: string }>;
      runs: Array<{
        id: string;
        effort: string;
        arm: string;
        passed: boolean;
        usage_known: boolean;
        output_tokens: number | null;
        input_tokens: number | null;
        cost_usd: number | null;
        timed_out: boolean;
      }>;
    };
    const data = JSON.parse(
      readFileSync(join(root, 'docs', '_data', 'nokia_deepseek_effort.json'), 'utf8'),
    ) as { runs: Array<Record<string, unknown>> };

    expect(manifest.measurement.trace_mcp).toBe('4.6.0');
    expect(manifest.measurement.timeout_min).toBe('180');
    expect(manifest.measurement.oneshot_args).toBeUndefined();
    // The suite file still carries the old cohort label; the folder/data cohort is 2027-01-01.
    expect(manifest.config.cohort).toBe('nokia-deepseek-2026-12-28');
    expect(manifest.runs).toHaveLength(18);
    expect(manifest.excluded.map((entry) => entry.id)).toEqual([
      'nokia_deepseek-v4.1-flash_max_with_r3',
      'nokia_deepseek-v4.1-flash_max_without_r3',
    ]);
    expect(data.runs).toHaveLength(6);

    const median = (values: number[]) => {
      const sorted = [...values].sort((a, b) => a - b);
      const mid = Math.floor(sorted.length / 2);
      return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
    };

    for (const effort of ['low', 'high', 'max']) {
      for (const arm of ['without', 'with']) {
        const cell = manifest.runs.filter((run) => run.effort === effort && run.arm === arm);
        expect(cell, `${effort}/${arm}`).toHaveLength(3);
        expect(cell.every((run) => run.timed_out === false)).toBe(true);
        const known = cell.filter((run) => run.usage_known);
        const row = data.runs.find((run) => run.effort === effort && run.arm === arm)!;
        expect(row.cohort).toBe('2027-01-01');
        expect(row.status).toBe('ok');
        expect(row.total).toBe(3);
        expect(row.passed).toBe(cell.filter((run) => run.passed).length);
        expect(row.known).toBe(known.length);
        expect(row.output_tokens).toBe(median(known.map((run) => run.output_tokens!)));
        expect(row.prefill_tokens).toBe(median(known.map((run) => run.input_tokens!)));
        expect(row.cost_usd).toBeCloseTo(median(known.map((run) => run.cost_usd!)), 10);
        expect(row.image).toBe(`/images/nokia-deepseek/deepseek-v4.1-flash_${effort}_${arm}.webp`);
        expect(typeof row.screenshot_run).toBe('string');
        expect(cell.some((run) => run.id === row.screenshot_run)).toBe(true);
        if (known.length < 3) {
          expect(typeof row.known_note).toBe('string');
        }
      }
    }
    expect(
      data.runs.find((run) => run.effort === 'low' && run.arm === 'without')?.screenshot_run,
    ).toBe('nokia_deepseek-v4.1-flash_low_without_r1');
    expect(
      data.runs.find((run) => run.effort === 'low' && run.arm === 'without')?.known_note,
    ).toContain("lost a mid-run model call's usage to a transport error");
    for (const effort of ['high', 'max']) {
      const row = data.runs.find((run) => run.effort === effort && run.arm === 'without');
      expect(row?.known_note).toContain('module script was blocked under file://');
    }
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
      'DeepSeek V4.1 Flash: three runs per cell with trace-mcp 4.6.0 via OpenCode Go',
      'default oneshot, 180-minute cap, 1–2 Jan 2027 cohort',
      'cells show pass counts and medians over the runs with known values',
    ]) {
      expect(details, phrase).toContain(phrase);
    }
  });
});
