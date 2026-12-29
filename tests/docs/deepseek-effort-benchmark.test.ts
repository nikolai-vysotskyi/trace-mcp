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
