import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM } from 'jsdom';
import { describe, expect, it } from 'vitest';

const html = readFileSync(join(import.meta.dirname, '..', '..', 'docs', 'index.html'), 'utf8');
const document = new JSDOM(html).window.document;
const section = document.querySelector('#deepseek-benchmark');
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, ' ').trim();

const HEADERS = ['Effort', 'Passed', 'Median cost', 'Median time', 'Visual score (0–10)'];

const ROWS = [
  ['Low', '2/3 → 3/3 +1', '$0.213 → $0.060 −72%', '1,849 s → 531 s 3.5× faster', '5 → 10 +5'],
  [
    'High',
    '2/3 → 2/3 1 timeout each',
    '$0.235 → $0.048 −80% · n=2',
    '2,009 s → 1,411 s −30%',
    '5 → 10 +5 · with n=2',
  ],
  [
    'Max',
    '1/3 → 0/3 3 timeouts',
    '$0.330 (n=1) → — unpriced',
    '2,700 s → 2,700 s 45-min cap',
    '8 → — 0 pages',
  ],
];

describe('homepage DeepSeek reasoning-effort benchmark block', () => {
  it('sits between the Nokia matrix and the Laravel block', () => {
    expect(section).not.toBeNull();
    expect(document.querySelector('#benchmarks')?.nextElementSibling).toBe(section);
    expect(section?.nextElementSibling?.id).toBe('laravel-benchmark');
    expect(text(section?.querySelector('h2'))).toBe('DeepSeek V4.1 Flash by reasoning effort');
  });

  it('describes the separate Nokia rerun at three efforts and the 45-minute cap', () => {
    expect(text(section?.querySelector('.koel-brief p'))).toBe(
      'Same Nokia 3310 prompt, run again at low, high and max reasoning effort: 3 runs per cell and a 45-minute cap per run, with trace-mcp 4.3.0 through OpenCode Go.',
    );
    expect(text(section?.querySelector('.koel-brief .bench-caption'))).toBe(
      'DeepSeek V4.1 Flash via OpenCode Go. Each cell reads stock OpenCode → trace-mcp oneshot; medians or counts cover the runs with known values. Failed and timed-out runs stay in the table.',
    );
  });

  it('pins passes, median cost, median time and visual score without → with', () => {
    expect([...(section?.querySelectorAll('thead th') ?? [])].map((cell) => text(cell))).toEqual(
      HEADERS,
    );
    const rows = [...(section?.querySelectorAll('tbody tr') ?? [])].map((row) => [
      text(row.querySelector('th')),
      ...[...row.querySelectorAll('td')].map((cell) =>
        text(cell.querySelector('.koel-cell-value')),
      ),
    ]);
    expect(rows).toEqual(ROWS);
    expect(
      [...(section?.querySelectorAll('tbody tr:first-child .koel-cell-label') ?? [])].map((label) =>
        text(label),
      ),
    ).toEqual([
      'Passed (without → with)',
      'Median cost (without → with)',
      'Median time (without → with)',
      'Visual score (without → with)',
    ]);
    for (const cell of section?.querySelectorAll('tbody tr:last-child .ds-delta-cap') ?? []) {
      expect(text(cell)).toBeTruthy();
    }
  });

  it('lists low, high and max step by step, including the timeout outcome', () => {
    const steps = [...(section?.querySelectorAll('.ds-step') ?? [])].map((step) => ({
      heading: text(step.querySelector('h3')),
      items: [...step.querySelectorAll('li')].map((item) => text(item)),
    }));
    expect(steps).toEqual([
      {
        heading: 'Low 3/3 · complete',
        items: [
          '+1 pass: 2/3 → 3/3.',
          '−72% median cost: $0.213 → $0.060, n=3 each.',
          '3.5× faster: 1,849 s → 531 s.',
          'Visual 5 → 10: fixed rubric, 3 scored pages each.',
          'Median input tokens: 17,913,055 → 987, cached input included.',
        ],
      },
      {
        heading: 'High 2/3 · 1 timeout each',
        items: [
          'Same pass count: 2/3 → 2/3, with one 45-minute timeout in each arm.',
          '−80% median cost: $0.235 → $0.048, known n=2 each.',
          '−30% median time: 2,009 s → 1,411 s.',
          'Visual 5 → 10: oneshot n=2; baseline n=3.',
          'Median input tokens: 25,886,580 → 987, cached input included.',
        ],
      },
      {
        heading: 'Max 45-minute cap',
        items: [
          'Baseline 1/3: one completed run, $0.330 (n=1), visual median 8.',
          'Oneshot 0/3: all three hit the 45-minute cap with zero completed model calls.',
          'No result to compare: no usage, cost, page or confirmed setting for max oneshot; this is a time-cap outcome, not a quality measurement.',
          'Median input tokens: 28,951,444 → — (max baseline, cached input included).',
        ],
      },
    ]);
  });

  it('keeps the honest caveats: timeouts, lower bounds, small n, visual rubric, effort check and list cost', () => {
    const notes = text(section?.querySelector('.koel-notes'));
    for (const caveat of [
      '18 in total: 10 passed, 7 of 18 hit the 45-minute cap',
      'low r3) failed because its page did not load (Vite dev entry)',
      'All four oneshot timeouts (high r1, max r1–r3) completed zero model calls',
      'their usage is a lower bound and final cost is unknown and not estimated',
      'no statistical claim is made',
      'OpenCode Go gateway list cost from recorded usage',
      '$1.6853 measured across 11 priced runs',
      'High cost medians use n=2 in each arm; the max baseline cost is n=1',
      'max oneshot has no priced run',
      'Low cost per pass was $0.315 → $0.054 (−83%)',
      'one fixed-rubric 0–10 pass',
      'fresh-load 1280×960 screenshot',
      'high oneshot is n=2 and max oneshot has none',
      'Median input tokens include cached input',
      'confirmed on provider-bound requests in 14 of 18 runs',
      'not pooled with the earlier paired savings',
    ]) {
      expect(notes, caveat).toContain(caveat);
    }
    const links = [...(section?.querySelectorAll('.koel-notes a') ?? [])].map((link) => [
      text(link),
      link.getAttribute('href'),
    ]);
    expect(links).toEqual([['paired savings', '/benchmarks.html#nokia-build-savings']]);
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
    expect(text(section)).not.toMatch(/prefill savings/i);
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
});
