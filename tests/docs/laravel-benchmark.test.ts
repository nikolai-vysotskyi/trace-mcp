import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM } from 'jsdom';
import { describe, expect, it } from 'vitest';

const html = readFileSync(join(import.meta.dirname, '..', '..', 'docs', 'index.html'), 'utf8');
const document = new JSDOM(html).window.document;
const section = document.querySelector('#laravel-benchmark');
const text = (node: Element | null | undefined) => node?.textContent?.replace(/\s+/g, ' ').trim();

const HEADERS = [
  'Task',
  'Baseline',
  'Agent with trace MCP available',
  'CLI oneshot',
  'MCP agent + oneshot delegation',
];

const ROWS = [
  ['Lyrics order', '3/3 · 17,703', '3/3 · 20,638', '3/3 · 13,714', '3/3 · 27,357'],
  ['Listening quarter', '3/3 · 96,792', '3/3 · 97,054', '3/3 · 18,256', '3/3 · 126,079 †'],
];

describe('homepage Laravel benchmark block', () => {
  it('sits immediately after the DeepSeek effort benchmark section', () => {
    expect(section).not.toBeNull();
    expect(document.querySelector('#benchmarks')?.nextElementSibling?.id).toBe(
      'deepseek-benchmark',
    );
    expect(document.querySelector('#deepseek-benchmark')?.nextElementSibling).toBe(section);
    expect(text(section?.querySelector('h2'))).toBe('Editing an existing Laravel app');
  });

  it('describes the pinned Koel checkout and the two scored changes', () => {
    expect(text(section?.querySelector('.koel-brief p'))).toBe(
      'Koel is a public Laravel music server. On a pinned checkout we tried two benchmark-designed changes. One sorts embedded lyric timestamps. The other adds a 90-day listening period across the backend. Each attempt was scored with the same executable checks.',
    );
    expect(text(section?.querySelector('.koel-brief .bench-caption'))).toBe(
      'DeepSeek V4.1 Flash at low effort, via OpenCode Go. Each cell shows successful runs and median prefill tokens across attempts. Prefill includes cached input.',
    );
  });

  it('pins the confirmed runs and median prefill tokens', () => {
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
    expect(text(section?.querySelector('tbody tr:last-child td:last-child .koel-dagger'))).toBe(
      '†',
    );
    expect(
      [...(section?.querySelectorAll('tbody tr:first-child .koel-cell-label') ?? [])].map((label) =>
        text(label),
      ),
    ).toEqual(HEADERS.slice(1));
  });

  it('credits the fixed build to PR #2260, not a release', () => {
    const notes = [...(section?.querySelectorAll('.koel-notes p') ?? [])].map((p) => text(p));
    expect(notes).toEqual([
      'The CLI oneshot column uses the fixed pack and verification build (PR #2260); the other cells are from the earlier run. The delegation column is a benchmark workflow. The agent calls trace MCP, delegates a patch to the released oneshot CLI, then can continue editing. Two tasks on one repository give task-level evidence. † Prefill uses fewer runs where provider usage was unavailable.',
      'In the separate Claude Code comparison, oneshot after the same fix passed both tasks 3/3 with Haiku 5.5 and Sonnet 5.6 (median prefill: Lyrics order 21,511 / 21,492; Listening quarter 14,345 / 14,325). Claude Code alone passed both tasks 3/3 with both models. Claude Code comparison and methodology',
    ]);
    expect(section?.textContent).not.toContain('4.4.1');
    expect(
      [...(section?.querySelectorAll('.koel-notes a') ?? [])].map((link) => [
        text(link),
        link.getAttribute('href'),
      ]),
    ).toEqual([
      ['PR #2260', 'https://github.com/nikolai-vysotskyi/trace-mcp/pull/2260'],
      [
        'Claude Code comparison and methodology',
        'https://github.com/nikolai-vysotskyi/trace-mcp/pull/2257',
      ],
    ]);
  });
});
