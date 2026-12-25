import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * The JSON-LD on every page has to be parseable JSON (TRA-419).
 *
 * The blocks used to be hand-written constants, so a typo was visible. They now
 * render front matter through Liquid (`{{ page.title | jsonify }}`), and a
 * broken block does not fail the Jekyll build — it ships as structured data
 * Google silently drops. This test resolves the tags the way Jekyll will and
 * parses the result.
 *
 * The per-page blocks no longer sit in the Markdown body: GitHub renders a
 * `<script type="application/ld+json">` there as visible text and every docs
 * page opened with a wall of raw JSON. They live in `_includes/schema/`, are
 * selected by the `schema:` front-matter key, and the layout emits them in
 * `<head>`. The Markdown sources stay clean on GitHub and the published pages
 * keep the same structured data.
 */

const REPO_ROOT = join(import.meta.dirname, '..', '..');
const DOCS = join(REPO_ROOT, 'docs');
const SCHEMA_DIR = join(DOCS, '_includes', 'schema');

const LD_BLOCK = /<script type="application\/ld\+json">([\s\S]*?)<\/script>/g;

/** Front-matter value, unquoted. Enough for the keys the JSON-LD renders. */
function frontMatter(raw: string, key: string): string {
  const fm = raw.match(/^---\n([\s\S]*?)\n---\n/)?.[1] ?? '';
  const value = fm.match(new RegExp(`^${key}:\\s*(.*)$`, 'm'))?.[1]?.trim() ?? '';
  return value.replace(/^"(.*)"$/, '$1');
}

/**
 * Resolve the Liquid the JSON-LD blocks actually use. `| jsonify` emits a
 * quoted JSON string, everything else is interpolated bare — the same
 * distinction the pages rely on.
 */
function render(block: string, raw: string): string {
  return block
    .replace(/\{\{\s*page\.(\w+)\s*\|\s*jsonify\s*\}\}/g, (_m, key: string) =>
      JSON.stringify(frontMatter(raw, key)),
    )
    .replace(/\{\{\s*site\.\w+\s*\|\s*jsonify\s*\}\}/g, '"site value"')
    .replace(
      /\{\{\s*page\.url\s*\|\s*absolute_url\s*\|\s*jsonify\s*\}\}/g,
      '"https://example.test/"',
    )
    .replace(/\{\{\s*page\.url\s*\|\s*absolute_url\s*\}\}/g, 'https://example.test/')
    .replace(/\{\{[^}]*\}\}/g, '42');
}

/** `{% if %} … {% else %} … {% endif %}` — both branches have to parse. */
function branches(block: string): string[] {
  if (!block.includes('{%')) return [block];
  const taken = block
    .replace(/\{%\s*if[^%]*%\}/g, '')
    .replace(/\{%\s*else\s*%\}[\s\S]*?\{%\s*endif\s*%\}/g, '')
    .replace(/\{%\s*endif\s*%\}/g, '');
  const skipped = block
    .replace(/\{%\s*if[^%]*%\}[\s\S]*?\{%\s*else\s*%\}/g, '')
    .replace(/\{%\s*endif\s*%\}/g, '');
  return [taken, skipped];
}

function pages(): string[] {
  const found: string[] = [];
  const walk = (dir: string): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.name.startsWith('_') || entry.name.startsWith('.')) continue;
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (/\.(md|html)$/.test(entry.name)) found.push(full);
    }
  };
  walk(DOCS);
  return found;
}

function schemaIncludes(): string[] {
  const found: string[] = [];
  const walk = (dir: string): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else if (entry.name.endsWith('.html')) found.push(full);
    }
  };
  walk(SCHEMA_DIR);
  return found;
}

function markdownPages(): string[] {
  return pages().filter((p) => p.endsWith('.md'));
}

describe('JSON-LD blocks', () => {
  const targets = [
    ...pages(),
    join(DOCS, '_layouts', 'default.html'),
    join(DOCS, '_includes', 'page-schema.html'),
    ...schemaIncludes(),
  ];

  it.each(targets.map((p) => [p.slice(REPO_ROOT.length + 1), p]))('%s parses', (_label, path) => {
    const raw = readFileSync(path, 'utf-8');
    for (const [, block] of raw.matchAll(LD_BLOCK)) {
      for (const variant of branches(block)) {
        expect(() => JSON.parse(render(variant, raw))).not.toThrow();
      }
    }
  });

  it('no Markdown source renders JSON-LD as visible text on GitHub', () => {
    const offenders = markdownPages().filter((p) =>
      readFileSync(p, 'utf-8').includes('application/ld+json'),
    );
    expect(
      offenders.map((p) => p.slice(REPO_ROOT.length + 1)),
      'move the JSON-LD block to docs/_includes/schema/ and set `schema:` in front matter — raw <script> in a Markdown body shows as text on GitHub',
    ).toEqual([]);
  });

  it('every sitemap page selects an existing schema include', async () => {
    const { sourceFor } = await import('../../scripts/gen-sitemap.mjs');
    const xml = readFileSync(join(DOCS, 'sitemap.xml'), 'utf-8');
    const paths = [...xml.matchAll(/<loc>https:\/\/trace-mcp\.com([^<]*)<\/loc>/g)]
      .map((m) => m[1])
      .filter((p) => p !== '/');
    const problems: string[] = [];
    for (const path of paths) {
      const source = sourceFor(path);
      const raw = readFileSync(join(DOCS, source), 'utf-8');
      const schema = frontMatter(raw, 'schema');
      if (!schema) {
        problems.push(`${source}: no \`schema:\` front-matter key`);
        continue;
      }
      const include = join(SCHEMA_DIR, `${schema}.html`);
      if (!existsSync(include)) {
        problems.push(`${source}: schema "${schema}" has no _includes/schema/${schema}.html`);
        continue;
      }
      if (!readFileSync(include, 'utf-8').includes('<script type="application/ld+json">')) {
        problems.push(`${source}: _includes/schema/${schema}.html has no JSON-LD block`);
      }
    }
    expect(problems).toEqual([]);
  });

  it('the page-schema include maps every schema key and the layout emits it in head', () => {
    const layout = readFileSync(join(DOCS, '_layouts', 'default.html'), 'utf-8');
    expect(layout).toContain('include page-schema.html');
    expect(layout.indexOf('include page-schema.html')).toBeLessThan(layout.indexOf('</head>'));

    const dispatcher = readFileSync(join(DOCS, '_includes', 'page-schema.html'), 'utf-8');
    // Logical include keys are POSIX-style (`perf/response-tokens`), while
    // filesystem paths use the host separator — normalize before comparing.
    const keys = schemaIncludes().map((p) =>
      relative(SCHEMA_DIR, p)
        .split(sep)
        .join('/')
        .replace(/\.html$/, ''),
    );
    const missing = keys.filter(
      (key) =>
        !dispatcher.includes(`when '${key}'`) || !dispatcher.includes(`include schema/${key}.html`),
    );
    expect(missing, 'schema includes not reachable from page-schema.html').toEqual([]);
  });

  it('the entity anchor is declared once, with a stable @id', () => {
    // Every page used to declare its own author node with no @id and no
    // sameAs, so nothing tied the site to one publisher.
    for (const path of [join(DOCS, '_layouts', 'default.html'), join(DOCS, 'index.html')]) {
      const raw = readFileSync(path, 'utf-8');
      expect(raw, `${path} lost its Organization node`).toContain(
        '"@id": "https://trace-mcp.com/#organization"',
      );
      expect(raw, `${path} lost its WebSite node`).toContain(
        '"@id": "https://trace-mcp.com/#website"',
      );
    }
  });
});
