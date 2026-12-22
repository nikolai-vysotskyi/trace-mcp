#!/usr/bin/env tsx
/**
 * TRA-534 — how many input tokens does trace-mcp context save on a real code
 * review, versus the naive "diff + every file it touches" an agent without an
 * index has to load?
 *
 * Two arms over the same pinned set of merged PRs, same tokenizer, same
 * assembled-prompt shape:
 *
 *   baseline  = review instructions + unified diff + full text of every source
 *               file the diff touches (at the PR head).
 *   trace-mcp = review instructions + unified diff + for each changed symbol,
 *               its source and imports (get_context_bundle) plus its dependents
 *               (get_change_impact).
 *
 * Usage:
 *   tsx scripts/bench-pr-context.ts --mine     # rebuild the pinned PR set via gh
 *   tsx scripts/bench-pr-context.ts            # run the benchmark
 *   tsx scripts/bench-pr-context.ts --limit 10 # smoke run on the first 10 PRs
 *   tsx scripts/bench-pr-context.ts --dump-prompts <dir>
 *   tsx scripts/bench-pr-context.ts --only axios/axios#11073,psf/requests#6806
 *   tsx scripts/bench-pr-context.ts --symbol-detail benchmarks/pr-context/symbol-detail.json
 *   tsx scripts/bench-pr-context.ts --bundle-budget 64000 --symbol-detail /tmp/big.json
 *                                              # also write each arm's assembled
 *                                              # prompt, for bench-pr-quality.ts
 *
 * Inputs:  benchmarks/pr-context/dataset.json   — pinned repo + PR + base/head SHA
 * Outputs: benchmarks/pr-context/results.json   — per-PR rows + aggregates
 *          node_modules/.cache/pr-context/<repo> — upstream clones, reused
 *
 * The token numbers are exact (gpt-tokenizer over the assembled prompt), not
 * estimated. The quality columns are structural coverage, not an LLM judgement
 * — see docs/pr-context-benchmark.md for what that does and does not prove.
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { encode } from 'gpt-tokenizer';
import { loadConfig } from '../src/config.js';
import { initializeDatabase } from '../src/db/schema.js';
import { Store } from '../src/db/store.js';
import { IndexingPipeline } from '../src/indexer/pipeline.js';
import { PluginRegistry } from '../src/plugin-api/registry.js';
import { measuredBuild } from './measured-build.js';
import { getChangeImpact } from '../src/tools/analysis/impact.js';
import { getContextBundle } from '../src/tools/navigation/context-bundle.js';
import { getChangedSymbols } from '../src/tools/quality/changed-symbols.js';

const ROOT = process.cwd();
const BENCH_DIR = path.join(ROOT, 'benchmarks/pr-context');
const DATASET_PATH = path.join(BENCH_DIR, 'dataset.json');
const RESULTS_PATH = path.join(BENCH_DIR, 'results.json');
// Clones live under node_modules/.cache so vitest, biome and trace-mcp's own
// indexer never walk them — an upstream repo's test suite is not ours to run.
const CACHE_DIR = path.join(ROOT, 'node_modules/.cache/pr-context');
const DOCS_DATA_PATH = path.join(ROOT, 'docs/_data/pr_context_bench.json');

/** Repos to mine from. Moderate size, actively maintained, languages we index. */
const MINE_REPOS = [
  'honojs/hono',
  'axios/axios',
  'expressjs/express',
  'psf/requests',
  'pallets/flask',
  'sindresorhus/got',
];
const MINE_PER_REPO = 12;

/**
 * Pricing for the cost column. One named model, stated in the docs page so the
 * number is auditable. Claude Sonnet 4.5 input, USD per million tokens.
 * ponytail: a constant, not a config — the docs page names it explicitly.
 */
const MODEL_NAME = 'claude-sonnet-4-5';
const INPUT_USD_PER_MTOK = 3.0;

/** Context windows we report overflow against. */
const CONTEXT_WINDOW = 200_000;

/**
 * Budget handed to the trace-mcp arm's context bundle, per PR. The published
 * run always uses 8000 — the default the product ships. `--bundle-budget N`
 * exists so "is the budget what drops these bodies?" can be answered by
 * measurement instead of argument; a run with a non-default budget writes no
 * artifacts (see `run()`).
 */
const DEFAULT_BUNDLE_TOKEN_BUDGET = 8000;
let BUNDLE_TOKEN_BUDGET = DEFAULT_BUNDLE_TOKEN_BUDGET;

interface PrEntry {
  repo: string;
  number: number;
  title: string;
  base_sha: string;
  head_sha: string;
  changed_files: number;
  url: string;
}

interface ArmResult {
  tokens: number;
  /** Fraction of changed symbols whose full body is readable in the context. */
  changed_symbol_readable: number | null;
  /** Fraction of dependent symbols whose body is readable in the context. */
  dependent_readable: number | null;
  /** Fraction of dependent symbols at least named with a location. */
  dependent_pointed: number | null;
}

interface PrResult {
  repo: string;
  number: number;
  url: string;
  changed_files: number;
  changed_symbols: number;
  /** Whole-file wrapper nodes (`__module__`/`<module>`/document root), excluded from body coverage. */
  whole_file_wrappers: number;
  dependents: number;
  baseline: ArmResult;
  trace: ArmResult;
  savings_pct: number;
  index_ms: number;
}

export interface BenchCliOptions {
  mine: boolean;
  only?: Set<string>;
  limit?: number;
  bundleBudget?: number;
  symbolDetail?: string;
  dumpPrompts?: string;
}

/**
 * Parse the benchmark CLI into structured options. Exported so the parsing
 * rules (optional value flags, defaults, comma-separated `--only`) are tested
 * without launching a run.
 */
export function parseCliArgs(argv: string[], root = ROOT): BenchCliOptions {
  const flagValue = (flag: string): string | undefined => {
    const at = argv.indexOf(flag);
    if (at < 0) return undefined;
    const next = argv[at + 1];
    return next && !next.startsWith('-') ? next : undefined;
  };

  const onlyValue = flagValue('--only');
  const only = onlyValue
    ? new Set(
        onlyValue
          .split(',')
          .map((x) => x.trim())
          .filter(Boolean),
      )
    : undefined;
  const limitValue =
    argv.indexOf('--limit') >= 0 ? Number(argv[argv.indexOf('--limit') + 1]) : undefined;
  const bundleBudgetValue = flagValue('--bundle-budget');
  const symbolDetailValue = flagValue('--symbol-detail');
  const dumpPromptsValue = flagValue('--dump-prompts');

  return {
    mine: argv.includes('--mine'),
    only,
    limit: limitValue,
    bundleBudget: bundleBudgetValue !== undefined ? Number(bundleBudgetValue) : undefined,
    symbolDetail:
      symbolDetailValue !== undefined
        ? path.resolve(symbolDetailValue)
        : argv.includes('--symbol-detail')
          ? path.join(root, 'benchmarks/pr-context/symbol-detail.json')
          : undefined,
    dumpPrompts:
      dumpPromptsValue !== undefined
        ? path.resolve(dumpPromptsValue)
        : argv.includes('--dump-prompts')
          ? path.join(root, 'benchmarks/pr-context/prompts')
          : undefined,
  };
}

/** Set by --dump-prompts; where runOne writes each arm's assembled prompt. */
let DUMP_DIR: string | undefined;

/**
 * Set by --symbol-detail. TRA-1090 published "a third of changed symbols arrive
 * without their bodies" with the cause unmeasured: a module-level pseudo-symbol
 * whose body is a whole file is a different finding from a real function the
 * budget dropped. This records, per changed symbol, whether the bundle carried
 * its body and what kind of symbol it was, so the split is counted rather than
 * argued about.
 */
let SYMBOL_DETAIL_PATH: string | undefined;
const SYMBOL_DETAIL_ROWS: SymbolDetailRow[] = [];

interface SymbolDetailRow {
  repo: string;
  number: number;
  symbol_id: string;
  kind: string;
  /** 'full' | 'no_source' | 'signature_only', or 'dropped' when assembly kept nothing. */
  detail: string;
  /** A node whose "body" is the whole file — module node or document node. */
  module_level: boolean;
}

const REVIEW_PREAMBLE = `You are reviewing a pull request. Identify correctness bugs,
edge cases the change misses, and call sites the change breaks. Report findings
with file and line. Below is the change under review, followed by the context
you have been given.

`;

function tokens(text: string): number {
  return encode(text).length;
}

function git(cwd: string, args: string[], maxBuffer = 64 * 1024 * 1024): string {
  return execFileSync('git', args, { cwd, encoding: 'utf-8', maxBuffer, timeout: 300_000 });
}

/**
 * Network calls to github.com flake often enough over a 70-PR run to drop
 * several rows from the artifact. Retry so a re-run reproduces the same row
 * count rather than a random subset.
 */
function gitRetry(cwd: string, args: string[], attempts = 3): string {
  let lastErr: unknown;
  for (let i = 0; i < attempts; i++) {
    try {
      return git(cwd, args);
    } catch (e) {
      lastErr = e;
      execFileSync('sleep', [String(2 * (i + 1))]);
    }
  }
  throw lastErr;
}

// ---------------------------------------------------------------- mining

function mine(): void {
  const entries: PrEntry[] = [];
  for (const repo of MINE_REPOS) {
    const raw = execFileSync(
      'gh',
      [
        'pr',
        'list',
        '--repo',
        repo,
        '--state',
        'merged',
        '--search',
        'fix in:title',
        '--limit',
        String(MINE_PER_REPO * 3),
        '--json',
        'number,title,baseRefOid,headRefOid,changedFiles,url',
      ],
      { encoding: 'utf-8', maxBuffer: 16 * 1024 * 1024 },
    );
    const prs = JSON.parse(raw) as Array<{
      number: number;
      title: string;
      baseRefOid: string;
      headRefOid: string;
      changedFiles: number;
      url: string;
    }>;
    // 1..20 files: below 1 there is nothing to review, above 20 the naive arm
    // is not something an agent would even attempt and the pair stops being
    // comparable.
    const usable = prs
      .filter((p) => p.changedFiles >= 1 && p.changedFiles <= 20 && p.baseRefOid && p.headRefOid)
      .slice(0, MINE_PER_REPO);
    for (const p of usable) {
      entries.push({
        repo,
        number: p.number,
        title: p.title,
        base_sha: p.baseRefOid,
        head_sha: p.headRefOid,
        changed_files: p.changedFiles,
        url: p.url,
      });
    }
    console.log(`${repo}: ${usable.length} PRs`);
  }
  fs.mkdirSync(BENCH_DIR, { recursive: true });
  fs.writeFileSync(DATASET_PATH, `${JSON.stringify(entries, null, 2)}\n`);
  console.log(`Wrote ${entries.length} PRs → ${DATASET_PATH}`);
}

// ---------------------------------------------------------------- checkout

function repoDir(repo: string): string {
  return path.join(CACHE_DIR, repo.replace('/', '__'));
}

/** Clone once per repo, then fetch the exact PR head and detach onto it. */
function checkout(entry: PrEntry): { dir: string; head: string } {
  const dir = repoDir(entry.repo);
  if (!fs.existsSync(path.join(dir, '.git'))) {
    fs.mkdirSync(path.dirname(dir), { recursive: true });
    // A full clone on purpose: with --filter=blob:none every `git diff` in the
    // run lazily fetches blobs over the network, which turned a third of the
    // rows into transient failures. Disk is cheaper than a non-reproducible
    // row count.
    gitRetry(CACHE_DIR, ['clone', `https://github.com/${entry.repo}.git`, dir]);
  }
  gitRetry(dir, ['fetch', '--quiet', 'origin', `+refs/pull/${entry.number}/head:refs/bench/pr`]);
  gitRetry(dir, ['fetch', '--quiet', 'origin', entry.base_sha]);
  // Check out refs/pull/N/head rather than the dataset's head_sha: once a PR's
  // branch is deleted its OID stops being fetchable, while the pull ref is
  // immutable for a merged PR. That ref, not the branch tip, is the real pin —
  // head_sha stays in the dataset as a record of what the branch pointed at.
  const head = git(dir, ['rev-parse', 'refs/bench/pr']).trim();
  gitRetry(dir, ['checkout', '--quiet', '--force', head]);
  git(dir, ['clean', '-qfdx', '-e', '.trace-mcp']);
  return { dir, head };
}

// ---------------------------------------------------------------- arms

/**
 * Line spans a context makes visible, per file. Both coverage metrics are
 * "is this (file, line) inside something the reviewer can actually read".
 */
type Spans = Map<string, Array<[number, number]>>;

function addSpan(spans: Spans, file: string, start: number, end: number): void {
  const key = file.replace(/\\/g, '/');
  const list = spans.get(key) ?? [];
  list.push([start, end]);
  spans.set(key, list);
}

function covers(spans: Spans, file: string, line: number): boolean {
  const list = spans.get(file.replace(/\\/g, '/'));
  if (!list) return false;
  return list.some(([s, e]) => line >= s && line <= e);
}

function readFileSafe(dir: string, rel: string): string | undefined {
  const abs = path.join(dir, rel);
  if (!abs.startsWith(path.resolve(dir) + path.sep) && abs !== path.resolve(dir)) return undefined;
  try {
    const stat = fs.statSync(abs);
    if (!stat.isFile() || stat.size > 2 * 1024 * 1024) return undefined;
    return fs.readFileSync(abs, 'utf-8');
  } catch {
    return undefined;
  }
}

/** Baseline: the diff plus every file it touches, whole. */
function buildBaseline(dir: string, diff: string, files: string[]): { text: string; spans: Spans } {
  const spans: Spans = new Map();
  const parts = [REVIEW_PREAMBLE, '## Diff\n\n```diff\n', diff, '\n```\n\n## Files touched\n\n'];
  for (const rel of files) {
    const content = readFileSafe(dir, rel);
    if (content === undefined) continue;
    parts.push(`### ${rel}\n\n\`\`\`\n${content}\n\`\`\`\n\n`);
    addSpan(spans, rel, 1, content.split('\n').length);
  }
  return { text: parts.join(''), spans };
}

/** Resolve a symbol_id to its file and line span, via the index. */
function siteOf(store: Store, symbolId: string): SymbolSite | undefined {
  const sym = store.getSymbolBySymbolId(symbolId);
  if (!sym) return undefined;
  const file = store.getFileById(sym.file_id);
  if (!file) return undefined;
  return { file: file.path, line_start: sym.line_start, line_end: sym.line_end };
}

/** trace-mcp: the diff plus changed-symbol bodies, their imports, and dependents. */
/** Files whose only node is the document itself — no code symbols to pick from. */
const DOCUMENT_EXTENSIONS = ['.md', '.mdx', '.rst', '.txt', '.toml', '.yaml', '.yml', '.json'];

/**
 * A whole-file node: one whose "body" is the entire file, so the bundle
 * declining to carry it is the index working as intended rather than a symbol
 * being lost. Three forms occur in this corpus:
 *
 * - `foo.ts::__module__#namespace` — the TS/JS module node.
 * - `foo.py::<module>#function` — the Python one. Note the tail is `#function`,
 *   not `<module>`: an `endsWith('<module>')` test misses every Python module
 *   node, which is how the first version of this undercounted them (found in
 *   review of PR #1117).
 * - `README.md::README#namespace` — a document node on a non-code file.
 *
 * Deliberately *not* `kind === 'namespace'` on its own: at least fifteen
 * language plugins use that label for real, bounded constructs — Rust `mod`,
 * Erlang `-module()`, Perl `package`, Tcl namespaces — none of which have a
 * whole-file body, so a bare kind check would over-match on any corpus wider
 * than this one.
 */
function isWholeFileNode(symbolId: string, kind: string): boolean {
  if (symbolId.includes('::__module__#') || symbolId.includes('::<module>#')) return true;
  const filePath = symbolId.split('::')[0] ?? '';
  return kind === 'namespace' && DOCUMENT_EXTENSIONS.some((e) => filePath.endsWith(e));
}

function buildTrace(
  store: Store,
  dir: string,
  diff: string,
  symbolIds: string[],
  entry?: PrEntry,
): { text: string; readable: Spans; pointed: Spans } {
  // `readable` = code the reviewer can actually read. `pointed` = readable plus
  // anything named with a location, which is all the impact list gives.
  const readable: Spans = new Map();
  const pointed: Spans = new Map();
  const parts = [REVIEW_PREAMBLE, '## Diff\n\n```diff\n', diff, '\n```\n\n'];

  const bundle = getContextBundle(store, dir, {
    symbolIds,
    includeCallers: true,
    tokenBudget: BUNDLE_TOKEN_BUDGET,
    outputFormat: 'markdown',
  });
  if (bundle.isOk()) {
    parts.push(bundle.value.content ?? '');
    for (const group of [bundle.value.primary, bundle.value.dependencies, bundle.value.callers]) {
      for (const item of group ?? []) {
        const site = siteOf(store, item.symbol_id);
        if (!site) continue;
        // TRA-1100: being listed in the bundle is not being readable — the
        // TRA-1090 regression proved a symbol can appear here with no body at
        // all. `detail === 'full'` is the only field that says the body
        // actually made it into `content`; a signature-only or no-source item
        // still counts as `pointed` (it was named with a location) but not
        // `readable`.
        if (item.detail === 'full') {
          addSpan(readable, site.file, site.line_start, site.line_end);
        }
        addSpan(pointed, site.file, site.line_start, site.line_end);
      }
    }

    if (SYMBOL_DETAIL_PATH && entry) {
      const byId = new Map((bundle.value.primary ?? []).map((i) => [i.symbol_id, i] as const));
      for (const id of symbolIds) {
        const item = byId.get(id);
        const sym = store.getSymbolBySymbolId(id);
        const kind = item?.kind ?? sym?.kind ?? 'unknown';
        SYMBOL_DETAIL_ROWS.push({
          repo: entry.repo,
          number: entry.number,
          symbol_id: id,
          kind,
          // Absent from the assembled primary group means assembly kept nothing
          // for it at all — a different failure from keeping a bodyless stub.
          detail: item ? (item.detail ?? 'unknown') : 'dropped',
          module_level: isWholeFileNode(id, kind),
        });
      }
    }
  }

  parts.push('\n## Impact — call sites this change can break\n\n');
  const listed = new Set<string>();
  for (const id of symbolIds) {
    // TRA-1728: depth/maxDependents are positional params of getChangeImpact,
    // not opts fields — passing them inside opts silently used the defaults
    // (depth 3 instead of the intended 2 here).
    const impact = getChangeImpact(store, { symbolId: id }, 2, 50);
    if (impact.isErr()) continue;
    for (const dep of impact.value.dependents ?? []) {
      for (const s of dep.symbols ?? []) {
        if (listed.has(s.symbolId)) continue;
        listed.add(s.symbolId);
        const site = siteOf(store, s.symbolId);
        parts.push(
          `- ${dep.path}:${site?.line_start ?? '?'} ${s.symbolName} (${s.symbolKind}, depth ${dep.depth})\n`,
        );
        if (site) addSpan(pointed, site.file, site.line_start, site.line_end);
      }
    }
  }

  return { text: parts.join(''), readable, pointed };
}

// ---------------------------------------------------------------- run

interface SymbolSite {
  file: string;
  line_start: number;
  line_end: number;
}

function median(xs: number[]): number {
  if (xs.length === 0) return 0;
  const s = [...xs].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2;
}

function percentile(xs: number[], p: number): number {
  if (xs.length === 0) return 0;
  const s = [...xs].sort((a, b) => a - b);
  const i = Math.min(s.length - 1, Math.ceil((p / 100) * s.length) - 1);
  return s[Math.max(0, i)];
}

async function runOne(entry: PrEntry): Promise<PrResult | null> {
  const { dir, head } = checkout(entry);

  const diff = git(dir, ['diff', '--unified=3', `${entry.base_sha}..${head}`]);
  if (!diff.trim()) return null;

  const files = git(dir, ['diff', '--name-only', '--diff-filter=AMR', `${entry.base_sha}..${head}`])
    .split('\n')
    .map((s) => s.trim())
    .filter(Boolean);
  if (files.length === 0) return null;

  // Index the PR head — the state a review agent would have in front of it.
  // A fresh database per PR: reusing one across checkouts let incremental
  // indexing leave some files with the previous PR's content hash, and the
  // freshness gate then silently excluded real code PRs as "no indexed symbol
  // changed" (4 of 60 on a fresh clone before this was fixed).
  const t0 = Date.now();
  const configResult = await loadConfig(dir);
  if (configResult.isErr()) return null;
  const dbPath = path.join(
    dir,
    '.trace-mcp',
    `bench-${entry.number}-${process.pid}-${Date.now()}.db`,
  );
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  const db = initializeDatabase(dbPath);
  const store = new Store(db);
  const registry = PluginRegistry.createWithDefaults();
  const pipeline = new IndexingPipeline(store, registry, configResult.value, dir);
  await pipeline.indexAll(false);
  const indexMs = Date.now() - t0;

  try {
    const changed = await getChangedSymbols(store, dir, {
      since: entry.base_sha,
      until: head,
    });
    if (changed.isErr()) throw new Error(`getChangedSymbols: ${JSON.stringify(changed.error)}`);
    const symbolIds = [...new Set(changed.value.changedSymbols.map((s) => s.symbolId))].filter(
      Boolean,
    );
    // No indexed symbol touched — a docs/config/lockfile PR. There is no
    // symbol-level context to build, so the pair is not comparable; excluding
    // these keeps the headline number from being inflated by PRs where the
    // trace-mcp arm would be nothing but the diff.
    if (symbolIds.length === 0) return null;

    // Ground truth, computed from the graph and independent of either arm:
    // where each changed symbol lives, and every call site into it.
    // Whole-file wrapper nodes (`__module__`, `<module>`, document root) are
    // file-level pointers, not symbol bodies — the preregistration already
    // called declining them the index working as intended. They stay in
    // `symbolIds` for the bundle (as a real caller would pass them) but do not
    // count against body coverage: scoring them made every import-line edit in
    // a test file read as a missing symbol body, and `truncated` losses were
    // mostly that artifact.
    const coverageIds = [
      ...new Set(
        changed.value.changedSymbols
          .filter((s) => !isWholeFileNode(s.symbolId, s.kind))
          .map((s) => s.symbolId),
      ),
    ].filter(Boolean);
    const changedSites = coverageIds
      .map((id) => siteOf(store, id))
      .filter((s): s is SymbolSite => Boolean(s));

    const dependentIds = new Set<string>();
    for (const id of symbolIds) {
      // TRA-1728: same positional-args fix — ground truth is depth-1
      // dependents, not the depth-3 default the opts form silently used.
      const impact = getChangeImpact(store, { symbolId: id }, 1, 200);
      if (impact.isErr()) continue;
      for (const dep of impact.value.dependents ?? []) {
        for (const s of dep.symbols ?? []) dependentIds.add(s.symbolId);
      }
    }
    const dependentSites = [...dependentIds]
      .filter((id) => !symbolIds.includes(id))
      .map((id) => siteOf(store, id))
      .filter((s): s is SymbolSite => Boolean(s));

    const baseline = buildBaseline(dir, diff, files);
    const trace = buildTrace(store, dir, diff, symbolIds, entry);

    // TRA-568: the quality arm re-uses these exact texts, so it scores the same
    // prompts this script counted tokens for rather than rebuilding them.
    if (DUMP_DIR) {
      const slug = `${entry.repo.replace('/', '__')}__${entry.number}`;
      const d = path.join(DUMP_DIR, slug);
      fs.mkdirSync(d, { recursive: true });
      fs.writeFileSync(path.join(d, 'baseline.txt'), baseline.text);
      fs.writeFileSync(path.join(d, 'trace.txt'), trace.text);
      fs.writeFileSync(
        path.join(d, 'meta.json'),
        `${JSON.stringify({ repo: entry.repo, number: entry.number, url: entry.url, title: entry.title, diff }, null, 2)}\n`,
      );
    }

    /** null when there is nothing to score — never a vacuous 1.0. */
    const score = (spans: Spans, sites: SymbolSite[]): number | null => {
      if (sites.length === 0) return null;
      const hit = sites.filter(
        (s) => covers(spans, s.file, s.line_start) && covers(spans, s.file, s.line_end),
      ).length;
      return hit / sites.length;
    };

    const baseTokens = tokens(baseline.text);
    const traceTokens = tokens(trace.text);

    return {
      repo: entry.repo,
      number: entry.number,
      url: entry.url,
      changed_files: files.length,
      changed_symbols: symbolIds.length,
      whole_file_wrappers: symbolIds.length - coverageIds.length,
      dependents: dependentSites.length,
      baseline: {
        tokens: baseTokens,
        changed_symbol_readable: score(baseline.spans, changedSites),
        dependent_readable: score(baseline.spans, dependentSites),
        dependent_pointed: score(baseline.spans, dependentSites),
      },
      trace: {
        tokens: traceTokens,
        changed_symbol_readable: score(trace.readable, changedSites),
        dependent_readable: score(trace.readable, dependentSites),
        dependent_pointed: score(trace.pointed, dependentSites),
      },
      savings_pct: baseTokens > 0 ? ((baseTokens - traceTokens) / baseTokens) * 100 : 0,
      index_ms: indexMs,
    };
  } finally {
    await pipeline.dispose();
    db.close();
    for (const suffix of ['', '-wal', '-shm']) {
      fs.rmSync(`${dbPath}${suffix}`, { force: true });
    }
  }
}

async function run(limit?: number, only?: Set<string>): Promise<void> {
  const dataset = JSON.parse(fs.readFileSync(DATASET_PATH, 'utf-8')) as PrEntry[];
  // `--only` runs a named subset (TRA-1090 dumps prompts for the 13 PRs the
  // trace arm lost). A subset must never overwrite the artifacts, so the two
  // writes below are skipped when it is set.
  const selected = only ? dataset.filter((e) => only.has(`${e.repo}#${e.number}`)) : dataset;
  const entries = limit ? selected.slice(0, limit) : selected;
  fs.mkdirSync(CACHE_DIR, { recursive: true });

  const rows: PrResult[] = [];
  const skipped: Array<{ repo: string; number: number; reason: string }> = [];
  for (const [i, entry] of entries.entries()) {
    process.stderr.write(`[${i + 1}/${entries.length}] ${entry.repo}#${entry.number} … `);
    try {
      const r = await runOne(entry);
      if (!r) {
        skipped.push({
          repo: entry.repo,
          number: entry.number,
          reason: 'no indexed symbol changed (docs/config/lockfile-only diff)',
        });
        process.stderr.write('skipped\n');
        continue;
      }
      rows.push(r);
      process.stderr.write(
        `${r.baseline.tokens} → ${r.trace.tokens} (${r.savings_pct.toFixed(0)}%)\n`,
      );
    } catch (e) {
      skipped.push({
        repo: entry.repo,
        number: entry.number,
        reason: e instanceof Error ? e.message.slice(0, 200) : String(e),
      });
      process.stderr.write('failed\n');
    }
  }

  const b = rows.map((r) => r.baseline.tokens);
  const t = rows.map((r) => r.trace.tokens);
  const cost = (tok: number) => (tok / 1_000_000) * INPUT_USD_PER_MTOK;

  /** Median over the PRs where the metric was scoreable at all. */
  const medianOf = (pick: (r: PrResult) => number | null): number | null => {
    const xs = rows.map(pick).filter((x): x is number => x !== null);
    return xs.length === 0 ? null : median(xs);
  };

  // Where trace-mcp did not pay off. Three distinct failure modes, reported
  // separately so the docs page cannot quietly merge them:
  //   truncated  — the budget dropped a changed symbol the baseline would show
  //   costlier   — the minimal context cost more than loading the files outright
  //   marginal   — under 50% saved, so the index barely earned its keep
  const losses = rows
    .map((r) => ({ r, reason: lossReason(r) }))
    .filter((x): x is { r: PrResult; reason: string } => x.reason !== null)
    .map(({ r, reason }) => ({
      reason,
      url: r.url,
      changed_files: r.changed_files,
      changed_symbols: r.changed_symbols,
      baseline_tokens: r.baseline.tokens,
      trace_tokens: r.trace.tokens,
      savings_pct: r.savings_pct,
      baseline_changed_symbol_readable: r.baseline.changed_symbol_readable,
      trace_changed_symbol_readable: r.trace.changed_symbol_readable,
    }))
    .sort((a, b) => a.savings_pct - b.savings_pct);

  const lossReasons = {
    truncated: losses.filter((l) => l.reason === 'truncated').length,
    costlier: losses.filter((l) => l.reason === 'costlier').length,
    marginal: losses.filter((l) => l.reason === 'marginal').length,
  };

  const results = {
    generated_at: new Date().toISOString(),
    // TRA-920: the build this ran at travels with the number to every surface.
    measured_build: measuredBuild(),
    model_for_pricing: MODEL_NAME,
    input_usd_per_mtok: INPUT_USD_PER_MTOK,
    context_window: CONTEXT_WINDOW,
    node: process.version,
    platform: `${os.platform()}-${os.arch()}`,
    pr_count: rows.length,
    skipped,
    aggregates: {
      baseline_tokens: { median: median(b), p90: percentile(b, 90), max: Math.max(0, ...b) },
      trace_tokens: { median: median(t), p90: percentile(t, 90), max: Math.max(0, ...t) },
      median_savings_pct: median(rows.map((r) => r.savings_pct)),
      baseline_cost_usd: { median: cost(median(b)), p90: cost(percentile(b, 90)) },
      trace_cost_usd: { median: cost(median(t)), p90: cost(percentile(t, 90)) },
      baseline_overflow_rate:
        rows.filter((r) => r.baseline.tokens > CONTEXT_WINDOW).length / Math.max(1, rows.length),
      trace_overflow_rate:
        rows.filter((r) => r.trace.tokens > CONTEXT_WINDOW).length / Math.max(1, rows.length),
      baseline_changed_symbol_readable: medianOf((r) => r.baseline.changed_symbol_readable),
      trace_changed_symbol_readable: medianOf((r) => r.trace.changed_symbol_readable),
      baseline_dependent_readable: medianOf((r) => r.baseline.dependent_readable),
      trace_dependent_readable: medianOf((r) => r.trace.dependent_readable),
      baseline_dependent_pointed: medianOf((r) => r.baseline.dependent_pointed),
      trace_dependent_pointed: medianOf((r) => r.trace.dependent_pointed),
      median_index_ms: median(rows.map((r) => r.index_ms)),
      loss_reasons: lossReasons,
    },
    losses,
    rows,
  };

  const nonDefaultBudget = BUNDLE_TOKEN_BUDGET !== DEFAULT_BUNDLE_TOKEN_BUDGET;

  if (SYMBOL_DETAIL_PATH) {
    const counts: Record<string, number> = {};
    for (const r of SYMBOL_DETAIL_ROWS) {
      const bucket = `${r.module_level ? 'module' : 'symbol'}:${r.detail}`;
      counts[bucket] = (counts[bucket] ?? 0) + 1;
    }
    fs.writeFileSync(
      SYMBOL_DETAIL_PATH,
      `${JSON.stringify({ generated_at: new Date().toISOString(), measured_build: measuredBuild(), total: SYMBOL_DETAIL_ROWS.length, counts, rows: SYMBOL_DETAIL_ROWS }, null, 2)}\n`,
    );
    console.log(`symbol detail → ${SYMBOL_DETAIL_PATH}`);
    console.log(JSON.stringify(counts, null, 2));
  }

  if (only || nonDefaultBudget) {
    const why = only ? `--only, ${only.size} selected` : `--bundle-budget ${BUNDLE_TOKEN_BUDGET}`;
    // A diagnostic still has to report its headline, or the only way to read a
    // budget sweep is to let it overwrite the artifacts — which is the mistake
    // this guard exists to prevent.
    console.log(
      `\n${rows.length} PRs run; artifacts not written (${why}); ` +
        `median ${results.aggregates.baseline_tokens.median} → ${results.aggregates.trace_tokens.median} tokens ` +
        `(${results.aggregates.median_savings_pct.toFixed(1)}% saved)`,
    );
    return;
  }

  fs.writeFileSync(RESULTS_PATH, `${JSON.stringify(results, null, 2)}\n`);

  // Same discipline as docs/_data/counts.yml: the docs page renders these and
  // never hand-types a number. Preformatted so Liquid does no arithmetic.
  const symbolSummary = SYMBOL_DETAIL_ROWS.length
    ? (() => {
        const total = SYMBOL_DETAIL_ROWS.length;
        const full = SYMBOL_DETAIL_ROWS.filter((r) => r.detail === 'full').length;
        const nonModule = SYMBOL_DETAIL_ROWS.filter((r) => !r.module_level);
        const nonModuleFull = nonModule.filter((r) => r.detail === 'full').length;
        return {
          total,
          full,
          missing: total - full,
          non_module_total: nonModule.length,
          non_module_full: nonModuleFull,
          non_module_missing: nonModule.length - nonModuleFull,
        };
      })()
    : undefined;

  const pct = (x: number | null) => (x === null ? 'n/a' : `${(x * 100).toFixed(0)}%`);
  fs.writeFileSync(
    DOCS_DATA_PATH,
    `${JSON.stringify(
      {
        generated_at: results.generated_at,
        measured_build: results.measured_build,
        pr_count: results.pr_count,
        repo_count: new Set(rows.map((r) => r.repo)).size,
        skipped_count: skipped.length,
        model: MODEL_NAME,
        input_usd_per_mtok: INPUT_USD_PER_MTOK,
        baseline_median_tokens: Math.round(results.aggregates.baseline_tokens.median),
        baseline_p90_tokens: Math.round(results.aggregates.baseline_tokens.p90),
        baseline_max_tokens: results.aggregates.baseline_tokens.max,
        trace_median_tokens: Math.round(results.aggregates.trace_tokens.median),
        trace_p90_tokens: Math.round(results.aggregates.trace_tokens.p90),
        trace_max_tokens: results.aggregates.trace_tokens.max,
        median_savings_pct: results.aggregates.median_savings_pct.toFixed(1),
        baseline_median_cost: results.aggregates.baseline_cost_usd.median.toFixed(4),
        baseline_p90_cost: results.aggregates.baseline_cost_usd.p90.toFixed(4),
        trace_median_cost: results.aggregates.trace_cost_usd.median.toFixed(4),
        trace_p90_cost: results.aggregates.trace_cost_usd.p90.toFixed(4),
        baseline_dependent_readable: pct(results.aggregates.baseline_dependent_readable),
        trace_dependent_readable: pct(results.aggregates.trace_dependent_readable),
        baseline_dependent_pointed: pct(results.aggregates.baseline_dependent_pointed),
        trace_dependent_pointed: pct(results.aggregates.trace_dependent_pointed),
        baseline_changed_symbol_readable: pct(results.aggregates.baseline_changed_symbol_readable),
        trace_changed_symbol_readable: pct(results.aggregates.trace_changed_symbol_readable),
        median_index_ms: Math.round(results.aggregates.median_index_ms),
        loss_count: losses.length,
        loss_reasons: lossReasons,
        ...(symbolSummary ? { symbol_coverage: symbolSummary } : {}),
        losses: losses.map((l) => ({
          ...l,
          savings_pct: l.savings_pct.toFixed(1),
        })),
      },
      null,
      2,
    )}\n`,
  );
  console.log(`\n${rows.length} PRs measured, ${skipped.length} skipped → ${RESULTS_PATH}`);
  console.log(
    `median ${results.aggregates.baseline_tokens.median} → ${results.aggregates.trace_tokens.median} tokens ` +
      `(${results.aggregates.median_savings_pct.toFixed(1)}% saved), ${losses.length} PRs where trace-mcp did not pay off`,
  );
}

// Exported for tests — the scoring helpers are the only non-trivial logic here.
export function lossReason(r: {
  trace: ArmResult;
  baseline: ArmResult;
  savings_pct: number;
}): 'truncated' | 'costlier' | 'marginal' | null {
  if ((r.trace.changed_symbol_readable ?? 1) < (r.baseline.changed_symbol_readable ?? 1)) {
    return 'truncated';
  }
  if (r.trace.tokens >= r.baseline.tokens) return 'costlier';
  if (r.savings_pct < 50) return 'marginal';
  return null;
}

export { addSpan, covers, median, percentile, type Spans };

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const cli = parseCliArgs(process.argv.slice(2));
  if (cli.mine) {
    mine();
  } else {
    const only = cli.only;
    const limit = cli.limit;
    if (cli.bundleBudget !== undefined) BUNDLE_TOKEN_BUDGET = cli.bundleBudget;
    if (cli.symbolDetail !== undefined) SYMBOL_DETAIL_PATH = cli.symbolDetail;
    if (cli.dumpPrompts !== undefined) {
      DUMP_DIR = cli.dumpPrompts;
      fs.mkdirSync(DUMP_DIR, { recursive: true });
    }
    await run(limit, only);
  }
}
