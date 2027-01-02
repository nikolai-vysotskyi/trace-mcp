import { existsSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM } from 'jsdom';
import { describe, expect, it } from 'vitest';

// The homepage uses single runs by effort. The benchmarks page keeps the repeated runs.
const ROOT = join(import.meta.dirname, '..', '..');
const DOCS = join(ROOT, 'docs');
const INCLUDE = join(DOCS, '_includes', 'bench-compare.html');

const read = (path: string) => readFileSync(join(ROOT, path), 'utf-8');

type PublishedPair = {
  name: string;
  saving: string;
  apiPricePerMillion?: { uncachedInput: number; cachedInput: number; output: number };
  arms: Record<
    'without' | 'with',
    {
      href: string;
      image: string;
      tokens: string;
      time: string;
      cost: string;
      observation: string;
      generationTokens: number;
      prefillTokens: number;
      cachedInputTokens?: number;
    }
  >;
};
const pairs: Record<string, PublishedPair> = JSON.parse(read('docs/_data/nokia_model_pairs.json'));

function documentOf(html: string): Document {
  return new JSDOM(html).window.document;
}

describe('head-to-head benchmark comparison', () => {
  const html = readFileSync(INCLUDE, 'utf-8');
  const doc = documentOf(html);

  it('compares the seven single-run models and DeepSeek on the homepage and keeps repeated runs separate', () => {
    const home = read('docs/index.html');
    expect(home).not.toContain('{% include bench-compare.html %}');
    expect(home).not.toContain('{% include bench-matrix.html %}');
    expect(home).toContain('href="/effort.html"');
    expect(read('docs/benchmarks.md')).toContain('{% include bench-compare.html %}');
    const data = JSON.parse(read('docs/_data/nokia_effort_matrix.json'));
    const deepseek = JSON.parse(read('docs/_data/nokia_deepseek_effort.json'));
    const { window } = new JSDOM(
      home
        .replace('{{ site.data.nokia_effort_matrix.runs | jsonify }}', JSON.stringify(data.runs))
        .replace('{{ site.data.nokia_deepseek_effort | jsonify }}', JSON.stringify(deepseek)),
      { runScripts: 'outside-only' },
    );
    window.eval(read('docs/assets/js/home-effort.js'));
    const root = window.document;
    const select = root.querySelector<HTMLSelectElement>('#bench-nokia-model')!;
    expect(select.value).toBe('claude-sonnet-5-6');
    expect(select.options.length).toBe(8);
    expect(root.querySelector('#bench-nokia-title')).toBeNull();
    expect(root.querySelector('#bench-nokia-order')).toBeNull();
    expect(root.querySelector('.bench-sort')).toBeNull();
    expect(root.querySelector('.bench-quality-note')).toBeNull();
    expect([...select.options].map((option) => option.textContent)).toContain(
      'DeepSeek V4.1 Flash',
    );
    const lowCost = root.querySelector('[data-effort="low"] tbody tr:last-child')!;
    expect(
      [...lowCost.querySelectorAll('td[title]')].map((cell) => cell.getAttribute('title')),
    ).toEqual(['0.263878', '0.304743']);
    expect(lowCost.querySelector('.bench-up')!.textContent).toBe('+15%');
    for (const option of [...select.options].filter(
      (entry) => entry.value !== 'deepseek-v4.1-flash',
    )) {
      select.value = option.value;
      select.dispatchEvent(new window.Event('change'));
      const buttons = root.querySelectorAll<HTMLButtonElement>('.bench-efforts button');
      expect([...buttons].map((b) => b.value)).toEqual(
        option.value === 'qwen4' ? ['low', 'high', 'xhigh'] : ['low', 'medium', 'high'],
      );
      for (const button of buttons) {
        button.click();
        expect(button.getAttribute('aria-pressed')).toBe('true');
        const active = root.querySelector('.bench-pair.active')!;
        expect(active.getAttribute('data-effort')).toBe(button.value);
        const runs = data.runs.filter(
          (r: { model: string; effort: string }) =>
            r.model === option.value && r.effort === button.value,
        );
        const links = [...active.querySelectorAll('a')].map((a) => a.getAttribute('href'));
        expect(links).toEqual(runs.map((r: { demo: string }) => r.demo).filter(Boolean));
        expect(active.querySelectorAll('td span').length).toBe(
          links.length < 2 ? 0 : option.value === 'qwen4' ? 2 : 3,
        );
        const metrics = ['output_tokens', 'prefill_tokens', 'cost_usd'];
        for (const [index, row] of [
          ...active.querySelectorAll<HTMLTableRowElement>('tbody tr'),
        ].entries()) {
          const key = metrics[index];
          const values = runs.map((r: Record<string, number | null>) => r[key]);
          for (const arm of [0, 1]) {
            const cell = row.cells[arm + 1];
            if (values[arm] == null) expect(cell.textContent).toBe('local');
            else expect(cell.title).toBe(String(values[arm]));
          }
          if (links.length === 2 && values[0] != null) {
            expect(row.cells[3].textContent).toMatch(values[1] < values[0] ? /^−/ : /^\+/);
          }
        }
      }
    }
    window.close();
  });

  it('renders DeepSeek V4.1 Flash from its own multi-run data with effort tabs and pass fractions', () => {
    const home = read('docs/index.html');
    const data = JSON.parse(read('docs/_data/nokia_effort_matrix.json'));
    const deepseek = JSON.parse(read('docs/_data/nokia_deepseek_effort.json'));
    const { window } = new JSDOM(
      home
        .replace('{{ site.data.nokia_effort_matrix.runs | jsonify }}', JSON.stringify(data.runs))
        .replace('{{ site.data.nokia_deepseek_effort | jsonify }}', JSON.stringify(deepseek)),
      { runScripts: 'outside-only' },
    );
    window.eval(read('docs/assets/js/home-effort.js'));
    const root = window.document;
    const select = root.querySelector<HTMLSelectElement>('#bench-nokia-model')!;
    expect(select.value).toBe('claude-sonnet-5-6');
    const option = [...select.options].find((entry) => entry.value === 'deepseek-v4.1-flash');
    expect(option?.textContent).toBe('DeepSeek V4.1 Flash');

    const runs = deepseek.runs as Array<{
      effort: string;
      arm: string;
      status: string;
      passed: number;
      total: number;
      known: number;
      output_tokens: number | null;
      prefill_tokens: number | null;
      cost_usd: number | null;
      image: string | null;
    }>;
    const byKey = Object.fromEntries(runs.map((run) => [`${run.effort}_${run.arm}`, run]));
    expect(runs.map((run) => run.known)).toEqual([1, 3, 1, 3, 1, 3]);
    expect(byKey.low_without).toMatchObject({
      passed: 3,
      total: 3,
      known: 1,
      output_tokens: 145651,
      prefill_tokens: 10040291,
    });
    expect(byKey.low_without.cost_usd).toBeCloseTo(0.14366145, 7);
    expect(byKey.low_with).toMatchObject({
      passed: 3,
      total: 3,
      output_tokens: 96678,
      prefill_tokens: 987,
    });
    expect(byKey.low_with.cost_usd).toBeCloseTo(0.0595964, 7);
    expect(byKey.high_without).toMatchObject({
      passed: 1,
      known: 1,
      output_tokens: 251391,
      prefill_tokens: 21796618,
    });
    expect(byKey.high_without.cost_usd).toBeCloseTo(0.26127146, 7);
    expect(byKey.high_with).toMatchObject({
      passed: 3,
      known: 3,
      output_tokens: 136030,
      prefill_tokens: 987,
    });
    expect(byKey.high_with.cost_usd).toBeCloseTo(0.08349105, 7);
    expect(byKey.max_without).toMatchObject({
      passed: 1,
      known: 1,
      output_tokens: 272202,
      prefill_tokens: 42500421,
    });
    expect(byKey.max_without.cost_usd).toBeCloseTo(0.33520075, 7);
    expect(byKey.max_with).toMatchObject({
      status: 'ok',
      passed: 3,
      total: 3,
      known: 3,
      output_tokens: 200456,
      prefill_tokens: 987,
      image: '/images/nokia-deepseek/deepseek-v4.1-flash_max_with.webp',
    });
    expect(byKey.max_with.cost_usd).toBeCloseTo(0.12042165, 7);
    for (const run of runs) {
      if (!run.image) continue;
      expect(existsSync(join(DOCS, run.image)), `${run.image} is missing`).toBe(true);
    }

    select.value = 'deepseek-v4.1-flash';
    select.dispatchEvent(new window.Event('change'));
    const buttons = root.querySelectorAll<HTMLButtonElement>('.bench-efforts button');
    expect([...buttons].map((button) => button.value)).toEqual(['low', 'high', 'max']);
    const expected = {
      low: {
        summary: 'Validation: Tie (3/3 → 3/3)',
        changes: ['−34%', '−100.0%', '−59%'],
        known: 'n=1 without, n=3 with',
        cohort: 'Cohort: 1 Jan 2027.',
        images: 2,
      },
      high: {
        summary: 'Validation: Gain (1/3 → 3/3)',
        changes: ['−46%', '−100.0%', '−68%'],
        known: 'n=1 without, n=3 with',
        cohort: 'Cohort: 1 Jan 2027.',
        images: 2,
      },
      max: {
        summary: 'Validation: Gain (1/3 → 3/3)',
        changes: ['−26%', '−100.0%', '−64%'],
        known: 'n=1 without, n=3 with',
        cohort: 'Cohort: 1 Jan 2027.',
        images: 2,
      },
    } as const;
    const metrics = ['output_tokens', 'prefill_tokens', 'cost_usd'] as const;
    for (const button of buttons) {
      const effort = button.value as keyof typeof expected;
      button.click();
      expect(button.getAttribute('aria-pressed')).toBe('true');
      const active = root.querySelector('.bench-pair.active')!;
      expect(active.getAttribute('data-effort')).toBe(effort);
      expect(active.querySelector('.bench-quality summary')?.textContent).toBe(
        expected[effort].summary,
      );
      expect(
        [...active.querySelectorAll('.bench-shots strong')].map((node) => node.textContent),
      ).toEqual(['Without', 'With trace-mcp']);
      expect(active.querySelectorAll('.bench-shots a').length).toBe(0);
      expect(active.querySelectorAll('.bench-shots img').length).toBe(expected[effort].images);
      const knownNote = active.querySelector('.bench-known')?.textContent ?? '';
      expect(knownNote).toContain(expected[effort].known);
      expect(knownNote).toContain(expected[effort].cohort);
      const rows = [...active.querySelectorAll<HTMLTableRowElement>('tbody tr')];
      expect(rows.map((row) => row.querySelector('th')?.textContent)).toEqual([
        'Generation',
        'Prefill',
        'Cost',
      ]);
      for (const [index, row] of rows.entries()) {
        const key = metrics[index];
        const without = byKey[`${effort}_without`];
        const withTrace = byKey[`${effort}_with`];
        for (const [arm, run] of [
          [1, without],
          [2, withTrace],
        ] as const) {
          const cell = row.cells[arm];
          if (run[key] == null) {
            expect(cell.textContent).toBe('—');
            expect(cell.title).toBe('');
          } else {
            expect(cell.title).toBe(String(run[key]));
          }
        }
        if (effort === 'low' && key === 'cost_usd') {
          expect(row.cells[1].textContent).toBe('$0.144');
          expect(row.cells[2].textContent).toBe('$0.060');
        }
        expect(row.cells[3].textContent).toBe(expected[effort].changes[index]);
      }
      if (effort === 'low') {
        expect(active.querySelector('.bench-known')?.textContent).toContain(
          "2 of 3 baseline runs lost a mid-run model call's usage to a transport error (ECONNRESET, ETIMEDOUT)",
        );
      }
      if (effort === 'high' || effort === 'max') {
        expect(active.querySelector('.bench-known')?.textContent).toContain(
          "the single known-value run failed its page check; 2 of 3 baseline runs lost a mid-run model call's usage to a transport error (ECONNRESET, ETIMEDOUT); the baseline screenshot passed the page check but its module script was blocked under file://, so it is not the working page",
        );
      }
      for (const arm of ['without', 'with'] as const) {
        const card = [...active.querySelectorAll('.bench-shots > div')].find(
          (node) =>
            node.querySelector('strong')?.textContent ===
            (arm === 'without' ? 'Without' : 'With trace-mcp'),
        )!;
        const run = byKey[`${effort}_${arm}`];
        expect(card.getAttribute('title')).toBe(
          run.known == null ? null : `Known values: n=${run.known} of ${run.total} runs`,
        );
        if (run.image) {
          expect(card.querySelector('img')?.getAttribute('src')).toBe(run.image);
        } else {
          expect(card.querySelector('.bench-failed')?.textContent).toBe('Failed · no demo');
        }
      }
    }
    window.close();
  });

  it('replaces the old plain "Play the demo" pill links everywhere', () => {
    for (const file of ['docs/index.html', 'docs/benchmarks.md', 'README.md']) {
      const source = read(file);
      expect(source, `${file} still carries the old pill copy`).not.toContain(
        'Play the demo: without trace-mcp',
      );
      expect(source, `${file} still carries the old pill copy`).not.toContain(
        'Play the demo: with trace-mcp',
      );
    }
    const index = read('docs/index.html');
    expect(index).not.toContain('bench-demo-link');
    expect(index).not.toContain('bench-demos');
  });

  it('labels the Nokia model selector and shows DeepSeek by default', () => {
    expect(html).toContain('deepseek-v4.1-flash');
    expect(html).toContain('low effort');
    expect(html).toContain('opencode-go/deepseek-v4.1-flash#low');
    const select = doc.querySelector<HTMLSelectElement>('#bench-nokia-model')!;
    expect(select.labels?.[0].textContent).toBe('Model · Nokia 3310');
    expect(select.getAttribute('aria-controls')).toBe('bench-nokia');
    expect(select.value).toBe('deepseek');
  });

  it('updates both cards with each published pair and restores the original comparison', () => {
    const data = read('docs/_data/nokia_model_pairs.json');
    expect(Object.keys(pairs)).toEqual(['haiku', 'sonnet', 'opus', 'luna', 'sol', 'astra']);
    const { window } = new JSDOM(html, { runScripts: 'outside-only' });
    const { document } = window;
    const select = document.querySelector<HTMLSelectElement>('#bench-nokia-model')!;
    const defaultDuel = document.getElementById('bench-nokia')!.outerHTML;
    const laravel = document.querySelector('.bench-more')!.outerHTML;

    // Supply the data and options that Jekyll generates from the shared JSON.
    document.getElementById('bench-nokia-pairs')!.textContent = data;
    select.options[1].remove();
    for (const [key, model] of Object.entries(pairs)) {
      select.add(new window.Option(model.name, key));
    }
    window.eval(read('docs/assets/js/bench-compare.js'));
    expect(select.hidden).toBe(false);
    select.focus();

    for (const [key, model] of Object.entries(pairs)) {
      select.value = key;
      select.dispatchEvent(new window.Event('change'));
      expect(document.activeElement).toBe(select);
      expect(document.querySelector('.bench-save strong')!.textContent).toBe(model.saving);
      expect(document.querySelector('.bench-duel-task')!.textContent).toContain(
        'loaded in headless Chrome without JavaScript errors',
      );

      for (const [arm, selector] of [
        ['without', '.bench-side-against'],
        ['with', '.bench-side-with'],
      ] as const) {
        const demo = model.arms[arm];
        const card = document.querySelector(selector)!;
        const img = card.querySelector('img')!;
        expect(card.getAttribute('href')).toBe(demo.href);
        expect(img.getAttribute('src')).toBe(demo.image);
        expect(img.alt).toContain(model.name);
        expect(img.alt).toContain(demo.observation);
        expect(document.querySelector('.bench-duel-task')!.textContent).toContain(demo.observation);
        expect(existsSync(join(DOCS, demo.href, 'index.html'))).toBe(true);
        expect(existsSync(join(DOCS, demo.image))).toBe(true);
        expect(
          [...card.querySelectorAll('.bench-stat strong')].map((node) => node.textContent),
        ).toEqual([demo.tokens, demo.time, demo.cost]);
        expect(card.querySelector('.bench-stat:last-child small')!.textContent).toBe(
          model.apiPricePerMillion ? 'estimated API cost' : 'reported cost',
        );
      }
    }

    select.value = 'deepseek';
    select.dispatchEvent(new window.Event('change'));
    expect(document.getElementById('bench-nokia')!.outerHTML).toBe(defaultDuel);
    expect(document.querySelector('.bench-more')!.outerHTML).toBe(laravel);
    window.close();
  });

  it('labels both sides with big WITHOUT / WITH trace-mcp names', () => {
    const flags = [...doc.querySelectorAll('.bench-side-flag')].map((n) => n.textContent?.trim());
    const names = [...doc.querySelectorAll('.bench-side-name')].map((n) => n.textContent?.trim());
    expect(flags.filter((f) => f === 'WITHOUT').length).toBeGreaterThanOrEqual(3);
    expect(flags.filter((f) => f === 'WITH').length).toBeGreaterThanOrEqual(3);
    expect(names.every((n) => n === 'trace-mcp')).toBe(true);
    // Enlarged display heading, not body-size copy (matches the CSS).
    expect(read('docs/assets/css/docs.css')).toMatch(
      /\.bench-side-flag\s*\{[^}]*text-transform:\s*uppercase/,
    );
  });

  it('covers at least the Nokia, Laravel understand and Laravel edit examples', () => {
    const titles = [...doc.querySelectorAll('h3')].map((h) => h.textContent?.trim());
    expect(titles.length).toBeGreaterThanOrEqual(3);
    expect(html).toContain('Nokia 3310');
    expect(html).toContain('Understand the code');
    expect(html).toContain('Edit + verify');
    const saveBadges = [...doc.querySelectorAll('.bench-save strong, .bench-mini-save')].map((n) =>
      n.textContent?.trim(),
    );
    expect(saveBadges.join(' ')).toContain('96.77%');
    expect(saveBadges.join(' ')).toContain('86.30%');
    expect(saveBadges.join(' ')).toContain('90.70%');
  });

  it('keeps the published numbers honest and in one place', () => {
    for (const value of [
      '1,972,823',
      '63,790.67',
      '51,311',
      '96.77%',
      '98,110',
      '13,441.67',
      '166,515',
      '15,487.67',
    ]) {
      expect(html, `bench-compare.html is missing ${value}`).toContain(value);
    }
    // The headline percentage is the mean saving; the median run is named too.
    expect(html).toContain('97.40%');
    expect(html).toContain('r2');
  });

  it('links the Nokia sides to real published demo directories', () => {
    const links = [...doc.querySelectorAll('a.bench-side')].map((a) => a.getAttribute('href'));
    expect(links).toEqual(['/demos/nokia/without-trace-mcp/', '/demos/nokia/with-trace-mcp-r2/']);
    for (const href of links) {
      const dir = join(DOCS, href!.replace(/^\//, ''));
      expect(existsSync(join(dir, 'index.html')), `${href} has no index.html`).toBe(true);
    }
  });

  it('gives every playable card an accessible name and its screenshot alt text', () => {
    const cards = [...doc.querySelectorAll('a.bench-side')];
    expect(cards.length).toBe(2);
    for (const card of cards) {
      expect(card.textContent?.trim().length).toBeGreaterThan(20);
      const img = card.querySelector('img');
      expect(img, 'a playable side is missing its screenshot').not.toBeNull();
      expect(img!.getAttribute('alt')?.trim().length).toBeGreaterThan(20);
      expect(img!.getAttribute('width')).toBe('960');
      expect(img!.getAttribute('height')).toBe('720');
      expect(img!.getAttribute('src')).toMatch(/^images\/bench-nokia-(without|with)\.webp$/);
    }
  });

  it('ships the real screenshots as optimised webp assets', () => {
    const srcs = [...doc.querySelectorAll('img')].map((img) => img.getAttribute('src'));
    expect(srcs.sort()).toEqual([
      'images/bench-nokia-with.webp',
      'images/bench-nokia-without.webp',
    ]);
    for (const src of srcs) {
      const file = join(DOCS, src!);
      expect(existsSync(file), `${src} is missing`).toBe(true);
      const bytes = readFileSync(file);
      // RIFF....WEBP container and a usable size (the 960px captures are ~20–36 KB).
      expect(bytes.subarray(0, 4).toString(), `${src} is not RIFF`).toBe('RIFF');
      expect(bytes.subarray(8, 12).toString(), `${src} is not WEBP`).toBe('WEBP');
      const size = statSync(file).size;
      expect(size, `${src} looks wrong-sized`).toBeGreaterThan(10_000);
      expect(size, `${src} should be an optimised webp`).toBeLessThan(200_000);
    }
  });

  it('stacks repeated runs and switches single runs on narrow screens', () => {
    expect(read('docs/index.html')).toContain('.bench-pair:not(.active)');
    const css = read('docs/assets/css/docs.css');
    expect(css).toContain('.bench-showcase');
    expect(css).toContain('.bench-side-shot');
    expect(css).toMatch(
      /@media \(max-width: 760px\)\s*\{[^}]*\.bench-duel-grid\s*\{\s*grid-template-columns:\s*1fr/,
    );
  });

  it('links the published Sonnet demos from the README', () => {
    const readme = read('README.md');
    for (const arm of Object.values(pairs.sonnet.arms)) {
      expect(readme).toContain(`https://trace-mcp.com${arm.href}`);
      expect(readme).toContain(arm.tokens);
      expect(readme).toContain(arm.cost);
    }
  });

  it('publishes the same 4.1.0 token and cost breakdown in both tables', () => {
    for (const file of ['README.md', 'docs/benchmarks.md']) {
      const page = read(file);
      for (const model of Object.values(pairs)) {
        const { without, with: oneshot } = model.arms;
        const generation = `${without.generationTokens.toLocaleString('en-US')} → ${oneshot.generationTokens.toLocaleString('en-US')}`;
        const prefill = `${without.prefillTokens.toLocaleString('en-US')} → ${oneshot.prefillTokens.toLocaleString('en-US')}`;
        expect(page).toContain(
          `| ${model.name} | ${generation} | ${prefill} | ${without.cost} → ${oneshot.cost} |`,
        );
      }
    }
  });

  it('prices Codex cached input separately at the published rates', () => {
    for (const model of Object.values(pairs)) {
      const rates = model.apiPricePerMillion;
      if (!rates) continue;
      for (const arm of Object.values(model.arms)) {
        expect(arm.cachedInputTokens).toBeGreaterThanOrEqual(0);
        expect(arm.cachedInputTokens).toBeLessThanOrEqual(arm.prefillTokens);
        const cached = arm.cachedInputTokens!;
        const estimate =
          ((arm.prefillTokens - cached) * rates.uncachedInput +
            cached * rates.cachedInput +
            arm.generationTokens * rates.output) /
          1_000_000;
        expect(arm.cost).toBe(`$${estimate.toFixed(4)}`);
      }
    }
  });
});
