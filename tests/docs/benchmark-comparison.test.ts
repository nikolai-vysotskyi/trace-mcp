import { existsSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { JSDOM } from 'jsdom';
import { describe, expect, it } from 'vitest';

/**
 * Head-to-head benchmark comparison block.
 *
 * The old block was two plain pill links ("Play the demo: without trace-mcp →"
 * / "Play the demo: with trace-mcp →") with one sentence under them — the
 * comparison was invisible until a reader clicked through. The redesign is a
 * real left/right comparison on the homepage and the benchmarks page, driven by
 * docs/_includes/bench-compare.html so both pages stay in step.
 *
 * These tests pin the things the redesign was asked for and the things that
 * silently rot: both pages include the shared block, the old pills are gone,
 * every example has WITHOUT/WITH labels, the model is named, the playable
 * Nokia links resolve to published demos, screenshots exist with alt text, and
 * the responsive CSS in both stylesheets stacks the cards on narrow screens.
 */

const ROOT = join(import.meta.dirname, '..', '..');
const DOCS = join(ROOT, 'docs');
const INCLUDE = join(DOCS, '_includes', 'bench-compare.html');

const read = (path: string) => readFileSync(join(ROOT, path), 'utf-8');

function documentOf(html: string): Document {
  return new JSDOM(html).window.document;
}

describe('head-to-head benchmark comparison', () => {
  const html = readFileSync(INCLUDE, 'utf-8');
  const doc = documentOf(html);

  it('is shared by the homepage and the benchmarks page', () => {
    expect(read('docs/index.html')).toContain('{% include bench-compare.html %}');
    expect(read('docs/benchmarks.md')).toContain('{% include bench-compare.html %}');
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

  it('shows the model for every arm', () => {
    expect(html).toContain('deepseek-v4.1-flash');
    expect(html).toContain('low effort');
    expect(html).toContain('opencode-go/deepseek-v4.1-flash#low');
    expect(html).toMatch(/Model &middot; every arm|Model · every arm/);
  });

  it('labels both sides with big WITHOUT / WITH trace-mcp names', () => {
    const flags = [...doc.querySelectorAll('.bench-side-flag')].map((n) => n.textContent?.trim());
    const names = [...doc.querySelectorAll('.bench-side-name')].map((n) => n.textContent?.trim());
    expect(flags.filter((f) => f === 'WITHOUT').length).toBeGreaterThanOrEqual(3);
    expect(flags.filter((f) => f === 'WITH').length).toBeGreaterThanOrEqual(3);
    expect(names.every((n) => n === 'trace-mcp')).toBe(true);
    // Enlarged display heading, not body-size copy (matches the CSS).
    expect(read('docs/index.html')).toMatch(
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
    expect(saveBadges.join(' ')).toContain('96.23%');
    expect(saveBadges.join(' ')).toContain('86.46%');
    expect(saveBadges.join(' ')).toContain('91.07%');
    expect(saveBadges.join(' ')).toContain('59.68%');
    expect(saveBadges.join(' ')).toContain('57.43%');
  });

  it('keeps the fresh rerun numbers honest and in one place', () => {
    for (const value of [
      '1,972,823',
      '74,306.33',
      '75,314',
      '96.23%',
      '98,110',
      '13,281.67',
      '166,515',
      '14,872.33',
      '30,436',
      '12,271.67',
      '30,133',
      '12,827.67',
    ]) {
      expect(html, `bench-compare.html is missing ${value}`).toContain(value);
    }
    // The headline percentage is the mean saving; the median run is named too.
    expect(html).toContain('96.18%');
    expect(html).toContain('r6');
    expect(html).toContain('f3dc3e38f');
    expect(html).toContain('post-#2193');
  });

  it('keeps the old rc.10 headline off current surfaces and labels it where kept', () => {
    for (const file of ['docs/_includes/bench-compare.html', 'docs/index.html', 'README.md']) {
      const source = read(file);
      for (const old of ['96.77%', '86.30%', '90.70%', '13,441.67', '15,487.67']) {
        expect(source, `${file} still carries the rc.10 headline ${old}`).not.toContain(old);
      }
    }
    // benchmarks.md keeps the earlier run, clearly labelled as reference.
    const benchmarks = read('docs/benchmarks.md');
    expect(benchmarks).toContain('rc.10 reference');
    expect(benchmarks).toContain('Earlier rc.10 runs');
    expect(benchmarks).toContain('pre-fix');
  });

  it('labels the agentic WITH-MCP rc.6 rows pre-fix and never invents a post-fix number', () => {
    for (const file of [
      'docs/_includes/bench-compare.html',
      'docs/index.html',
      'docs/benchmarks.md',
      'README.md',
    ]) {
      expect(read(file), `${file} must label agentic rc.6 pre-fix`).toContain('pre-fix');
    }
    const combined = ['docs/index.html', 'docs/benchmarks.md', 'README.md'].map(read).join('\n');
    expect(combined).toContain('measured separately');
  });

  it('links the Nokia sides to real published demo directories', () => {
    const links = [...doc.querySelectorAll('a.bench-side')].map((a) => a.getAttribute('href'));
    expect(links).toEqual(['/demos/nokia/without-trace-mcp/', '/demos/nokia/with-trace-mcp-r6/']);
    for (const href of links) {
      const dir = join(DOCS, href!.replace(/^\//, ''));
      expect(existsSync(join(dir, 'index.html')), `${href} has no index.html`).toBe(true);
    }
    // The alternate r4 demo the benchmarks page links is published too.
    expect(existsSync(join(DOCS, 'demos/nokia/with-trace-mcp-r4/index.html'))).toBe(true);
    for (const file of ['index.html', 'style.css', 'app.js']) {
      expect(existsSync(join(DOCS, 'demos/nokia/with-trace-mcp-r6', file))).toBe(true);
      expect(existsSync(join(DOCS, 'demos/nokia/with-trace-mcp-r4', file))).toBe(true);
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

  it('carries matching responsive styles in the landing page and docs stylesheet', () => {
    for (const file of ['docs/index.html', 'docs/assets/css/docs.css']) {
      const css = read(file);
      expect(css, `${file} lacks .bench-showcase`).toContain('.bench-showcase');
      expect(css, `${file} lacks .bench-duel-grid`).toContain('.bench-duel-grid');
      expect(css, `${file} lacks .bench-side-shot`).toContain('.bench-side-shot');
      expect(css, `${file} lacks a 760px narrow-screen breakpoint`).toContain(
        '@media (max-width: 760px)',
      );
      expect(css, `${file} does not stack the duel on narrow screens`).toMatch(
        /@media \(max-width: 760px\)\s*\{[^}]*\.bench-duel-grid\s*\{\s*grid-template-columns:\s*1fr/,
      );
    }
  });

  it('shows the same comparison in the README with working image paths', () => {
    const readme = read('README.md');
    expect(readme).toContain('docs/images/bench-nokia-without.webp');
    expect(readme).toContain('docs/images/bench-nokia-with.webp');
    expect(readme).toContain('https://trace-mcp.com/demos/nokia/without-trace-mcp/');
    expect(readme).toContain('https://trace-mcp.com/demos/nokia/with-trace-mcp-r6/');
    expect(readme).toContain('WITHOUT trace-mcp');
    expect(readme).toContain('WITH trace-mcp');
    expect(existsSync(join(ROOT, 'docs/images/bench-nokia-without.webp'))).toBe(true);
    expect(existsSync(join(ROOT, 'docs/images/bench-nokia-with.webp'))).toBe(true);
  });

  it('keeps the headline numbers in step across index, benchmarks page, README and charts', () => {
    for (const file of ['docs/index.html', 'docs/benchmarks.md', 'README.md']) {
      const source = read(file);
      for (const value of [
        '96.23%',
        '74,306.33',
        '13,281.67',
        '14,872.33',
        '59.68%',
        '57.43%',
        'f3dc3e38f',
      ]) {
        expect(source, `${file} drifted from the fresh rerun: missing ${value}`).toContain(value);
      }
    }
    for (const file of [
      'docs/images/benchmark-oneshot-tokens.svg',
      'docs/images/benchmark-oneshot-tokens-dark.svg',
      'docs/images/benchmark-existing-app.svg',
      'docs/images/benchmark-existing-app-dark.svg',
      'docs/images/benchmark-savings.svg',
      'docs/images/benchmark-savings-dark.svg',
    ]) {
      const svg = read(file);
      expect(svg, `${file} still shows rc.10 headline numbers`).not.toContain('63,790.67');
      expect(svg, `${file} still shows rc.10 headline numbers`).not.toContain('96.77');
      expect(svg).toContain('f3dc3e38f');
    }
    const tokensSvg = read('docs/images/benchmark-oneshot-tokens.svg');
    expect(tokensSvg).toContain('74,306.33');
    const appSvg = read('docs/images/benchmark-existing-app.svg');
    expect(appSvg).toContain('13,281.67');
    expect(appSvg).toContain('19,826.67');
    const savingsSvg = read('docs/images/benchmark-savings.svg');
    expect(savingsSvg).toContain('96.23%');
    expect(savingsSvg).toContain('86.46%');
    expect(savingsSvg).toContain('pre-fix');
  });
});
