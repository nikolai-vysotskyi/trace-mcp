import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const html = readFileSync(join(__dirname, '../../docs/index.html'), 'utf-8');

const ENTITIES: Record<string, string> = {
  '&rsquo;': '’',
  '&mdash;': '—',
  '&ndash;': '–',
  '&amp;': '&',
};

const plain = (s: string) =>
  s
    .replace(/<[^>]+>/g, '')
    .replace(/&\w+;/g, (e) => ENTITIES[e] ?? e)
    .replace(/\s+/g, ' ')
    .trim();

describe('homepage FAQ structured data', () => {
  it('declares exactly the questions and answers visible on the page', () => {
    const block = [...html.matchAll(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/g)]
      .map((m) => m[1])
      .find((s) => s.includes('"FAQPage"'));
    const declared = JSON.parse(block ?? '{}').mainEntity.map(
      (q: { name: string; acceptedAnswer: { text: string } }) => [q.name, q.acceptedAnswer.text],
    );
    const visible = [
      ...html.matchAll(
        /<details class="faq">[\s\S]*?<h3>([\s\S]*?)<\/h3>[\s\S]*?<div class="answer">([\s\S]*?)<\/div>/g,
      ),
    ].map((m) => [plain(m[1]), plain(m[2])]);

    expect(visible.length).toBeGreaterThan(0);
    expect(declared).toEqual(visible);
  });
});
