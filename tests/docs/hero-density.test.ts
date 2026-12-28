import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM } from 'jsdom';
import { describe, expect, it } from 'vitest';

const html = readFileSync(join(import.meta.dirname, '..', '..', 'docs', 'index.html'), 'utf8');
const document = new JSDOM(html).window.document;

describe('landing page benchmark placement', () => {
  it('places scoped, sourced savings immediately after the hero', () => {
    const hero = document.querySelector('.hero');
    const savings = document.querySelector('#savings');
    const metrics = savings?.querySelectorAll('.metrics-strip-item');
    const proof = document.querySelector('#benchmarks .metrics-strip-proof');

    expect(hero?.nextElementSibling).toBe(savings);
    const engine = hero?.querySelector('.hero-copy > .hero-engine');
    expect(engine?.firstElementChild?.textContent).toBe('MIT · Open source');
    expect(engine?.lastElementChild?.textContent).toBe(
      'Now on Rust: 29× lower peak RAM, 20× faster indexing',
    );
    expect(
      engine?.querySelector('a[href="/benchmarks.html#rust-engine-performance"]')?.textContent,
    ).toBe('29× lower peak RAM, 20× faster indexing');
    expect(hero?.textContent).not.toMatch(/Node\.js|daily ping/);
    expect(document.querySelector('#security a[href="/privacy.html"]')).not.toBeNull();
    expect(hero?.querySelector('.hero-cta [data-dmg]')).not.toBeNull();
    expect(hero?.querySelector('.hero-cta .hero-install')).not.toBeNull();
    expect(metrics).toHaveLength(3);
    for (const metric of metrics ?? []) {
      expect(metric.querySelector('.metrics-method a[href]')).not.toBeNull();
    }
    expect(metrics?.[2]?.querySelector('.metrics-method a')?.getAttribute('href')).toContain(
      "'/privacy.html#the-daily-ping'",
    );
    expect(metrics?.[0]?.querySelector('.metrics-strip-up')?.textContent).toBe('Up to');
    expect(metrics?.[0]?.querySelector('.metrics-strip-value')?.textContent).toContain(
      '{{ nokia.prefill_up_to_pct }}%',
    );
    expect(metrics?.[0]?.querySelector('.metrics-strip-label')?.textContent).toBe(
      'prefill savings',
    );
    expect(metrics?.[1]?.textContent).toContain('Lower cost');
    expect(metrics?.[2]?.textContent).toContain('Tokens saved (estimate)');
    expect(savings?.querySelector('details')).toBeNull();
    expect(savings?.textContent).not.toContain('12% more tokens');
    expect(proof?.querySelector('a[href*="pr-context-benchmark.html"]')).not.toBeNull();
    expect(proof?.querySelector('a[href*="what-trace-init-installs.html"]')).not.toBeNull();
    expect(proof?.querySelector('a[href="/privacy.html#the-daily-ping"]')?.textContent).toBe(
      'How the daily ping works',
    );
  });

  it('derives the homepage benchmark from the latest paired-run data', () => {
    const measured = JSON.parse(
      readFileSync(
        join(import.meta.dirname, '..', '..', 'docs', '_data', 'nokia_homepage_benchmark.json'),
        'utf8',
      ),
    ) as {
      prefill_pairs: number;
      prefill_median_pct: number;
      prefill_total_pct: number;
      prefill_up_to_pct: number;
      cost_pairs: number;
      cost_total_pct: number;
      pairs: { model: string; without: Arm; with: Arm }[];
    };
    type Arm = { passed: boolean; prefill: number; usd: number | null };
    const passed = measured.pairs.filter((pair) => pair.without.passed && pair.with.passed);
    const priced = passed.filter((pair) => pair.without.usd !== null && pair.with.usd !== null);
    const reduction = (before: number, after: number) => 100 * (1 - after / before);
    const prefillSavings = passed.map((pair) => reduction(pair.without.prefill, pair.with.prefill));
    prefillSavings.sort((a, b) => a - b);
    const middle = Math.floor(prefillSavings.length / 2);
    const median =
      (prefillSavings[middle] + prefillSavings[Math.ceil(prefillSavings.length / 2) - 1]) / 2;
    const prefillBefore = passed.reduce((sum, pair) => sum + pair.without.prefill, 0);
    const prefillAfter = passed.reduce((sum, pair) => sum + pair.with.prefill, 0);
    const costBefore = priced.reduce((sum, pair) => sum + Number(pair.without.usd), 0);
    const costAfter = priced.reduce((sum, pair) => sum + Number(pair.with.usd), 0);
    const pricedByModel = new Map<string, (typeof priced)[number][]>();
    for (const pair of priced) {
      const group = pricedByModel.get(pair.model) ?? [];
      group.push(pair);
      pricedByModel.set(pair.model, group);
    }
    const bestPricedModel = Math.max(
      ...[...pricedByModel.values()].map((group) =>
        reduction(
          group.reduce((sum, pair) => sum + pair.without.prefill, 0),
          group.reduce((sum, pair) => sum + pair.with.prefill, 0),
        ),
      ),
    );

    expect(passed).toHaveLength(measured.prefill_pairs);
    expect(priced).toHaveLength(measured.cost_pairs);
    expect(median).toBeCloseTo(measured.prefill_median_pct, 2);
    expect(reduction(prefillBefore, prefillAfter)).toBeCloseTo(measured.prefill_total_pct, 2);
    expect(reduction(costBefore, costAfter)).toBeCloseTo(measured.cost_total_pct, 2);
    expect(Math.round(bestPricedModel * 10) / 10).toBeCloseTo(measured.prefill_up_to_pct, 5);
    expect(measured.prefill_up_to_pct).toBe(99.7);
    expect(measured.prefill_up_to_pct).toBeLessThanOrEqual(Math.max(...prefillSavings));
  });
});
