#!/usr/bin/env tsx
/**
 * Golden-retrieval replay gate (Phase 5).
 *
 * Runs pinned query fixtures against the `search` tool, scores each ranked
 * list (nDCG@10 / MRR / Recall@10), aggregates the per-query metrics, and
 * compares them with `benchmarks/replay/baseline.json`. Exits 1 when any
 * aggregate metric drops more than 2% relative to the committed baseline.
 *
 * Determinism and isolation:
 *   - Every run creates its own temporary TRACE_MCP_HOME, so it never reads
 *     or writes the developer's real index, registry, or daemon state.
 *   - The repository is indexed directly (no daemon) into that temp home,
 *     using the project config plus the multi-language fixture globs below.
 *   - Search runs with `semantic: "off"` and no AI/embedding service, so
 *     there are no model calls and no network access.
 *   - The temp home and index DB are removed before exit.
 *
 * Usage:
 *   pnpm replay:check               # check vs baseline
 *   pnpm replay:update-baseline     # rewrite baseline.json from this run
 *   pnpm exec tsx scripts/replay-eval.ts --update-baseline
 *
 * Inputs:
 *   benchmarks/replay/queries.jsonc      — golden queries
 *   benchmarks/replay/baseline.json      — last known good metrics
 */
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { type ParseError, parse as parseJsonc } from 'jsonc-parser';
import {
  averageMetrics,
  evaluateRanking,
  type MetricsResult,
} from '../src/scoring/retrieval-metrics.js';

export interface QueryFixture {
  query: string;
  expected_match_substrings: string[];
}

export interface Baseline extends MetricsResult {
  generated_at: string;
  query_count?: number;
  commit?: string;
  version?: string;
}

export interface QueryRun {
  fixture: QueryFixture;
  metrics: MetricsResult;
  top?: string[];
}

export interface MetricCheck {
  key: 'ndcg_at_k' | 'mrr' | 'recall_at_k';
  label: string;
  current: number;
  baseline: number;
  drop: number;
  dropPct: number;
  regressed: boolean;
}

export interface CompareResult {
  checks: MetricCheck[];
  failed: boolean;
}

export interface ReplayRunOptions {
  root: string;
  fixturePath?: string;
  baselinePath?: string;
  updateBaseline?: boolean;
  threshold?: number;
  log?: (line: string) => void;
  errorLog?: (line: string) => void;
  /** Test seam: replaces the isolated indexing + search pipeline. */
  runQueries?: (root: string, fixtures: QueryFixture[]) => Promise<QueryRun[]>;
}

export const K = 10;
/** Relative drop on any aggregate metric that fails the gate. */
export const REGRESSION_THRESHOLD = 0.02;
export const REPLAY_EXTRA_INCLUDES = ['tests/fixtures/**/*', 'rust/fixtures/languages/**/*'];
export const DEFAULT_FIXTURE_PATH = 'benchmarks/replay/queries.jsonc';
export const DEFAULT_BASELINE_PATH = 'benchmarks/replay/baseline.json';

export const METRIC_LABELS = {
  ndcg_at_k: 'nDCG@10',
  mrr: 'MRR',
  recall_at_k: 'Recall@10',
} as const;

const METRIC_KEYS = ['ndcg_at_k', 'mrr', 'recall_at_k'] as const;

/** Parse `queries.jsonc` (comments and trailing commas allowed). */
export function parseQueriesJsonc(raw: string): QueryFixture[] {
  const errors: ParseError[] = [];
  const parsed = parseJsonc(raw, errors, { allowTrailingComma: true }) as unknown;
  if (errors.length > 0) {
    const detail = errors.map((e) => `error ${e.error} at offset ${e.offset}`).join('; ');
    throw new Error(`Invalid JSONC in replay fixtures: ${detail}`);
  }
  if (!Array.isArray(parsed)) {
    throw new Error('Replay fixtures must be a JSON array of query objects');
  }
  return parsed as QueryFixture[];
}

export function loadFixtures(fixturePath: string): QueryFixture[] {
  return parseQueriesJsonc(fs.readFileSync(fixturePath, 'utf-8'));
}

/** Validate fixture shape. Returns human-readable errors, empty when valid. */
export function validateFixtures(fixtures: QueryFixture[]): string[] {
  const errors: string[] = [];
  if (!Array.isArray(fixtures) || fixtures.length === 0) {
    return ['replay fixtures must contain at least one query'];
  }

  const seen = new Map<string, number>();
  fixtures.forEach((fixture, index) => {
    const label = `query[${index}]`;
    const query = typeof fixture?.query === 'string' ? fixture.query.trim() : '';
    if (!query) {
      errors.push(`${label}: "query" must be a non-empty string`);
    } else {
      const key = query.toLowerCase();
      const firstIndex = seen.get(key);
      if (firstIndex !== undefined) {
        errors.push(`${label}: duplicate query "${query}" (first at query[${firstIndex}])`);
      } else {
        seen.set(key, index);
      }
    }

    const subs = fixture?.expected_match_substrings;
    if (!Array.isArray(subs) || subs.length === 0) {
      errors.push(
        `${label} (${query || '?'}): "expected_match_substrings" must be a non-empty array`,
      );
      return;
    }
    subs.forEach((sub, subIndex) => {
      if (typeof sub !== 'string' || sub.trim().length === 0) {
        errors.push(
          `${label} (${query || '?'}): expected_match_substrings[${subIndex}] must be a non-empty string`,
        );
      }
    });
  });

  return errors;
}

export function loadBaseline(baselinePath: string): Baseline | null {
  if (!fs.existsSync(baselinePath)) return null;
  const data = JSON.parse(fs.readFileSync(baselinePath, 'utf-8')) as Baseline;
  if (data === null || typeof data !== 'object') {
    throw new Error('baseline must be a JSON object');
  }
  for (const key of METRIC_KEYS) {
    if (typeof data[key] !== 'number' || !Number.isFinite(data[key])) {
      throw new Error(`baseline "${key}" must be a finite number`);
    }
  }
  if (typeof data.generated_at !== 'string') {
    throw new Error('baseline "generated_at" must be a string');
  }
  return data;
}

/**
 * Compare aggregate metrics with the baseline. `failed` is true when any
 * metric drops by strictly more than `threshold` (relative to baseline).
 */
export function compareToBaseline(
  current: MetricsResult,
  baseline: Baseline,
  threshold = REGRESSION_THRESHOLD,
): CompareResult {
  const checks = METRIC_KEYS.map((key): MetricCheck => {
    const cur = current[key];
    const base = baseline[key];
    const drop = base - cur;
    const dropPct = base > 0 ? drop / base : cur < base ? 1 : 0;
    return {
      key,
      label: METRIC_LABELS[key],
      current: cur,
      baseline: base,
      drop,
      dropPct,
      // Epsilon keeps an exact-threshold drop (e.g. 1.0 → 0.98) from failing
      // because of IEEE-754 subtraction noise while any real excess fails.
      regressed: dropPct > threshold + 1e-9,
    };
  });
  return { checks, failed: checks.some((check) => check.regressed) };
}

/**
 * Score one ranked result list against a fixture's expected substrings.
 * Relevance is substring-based over returned symbol_ids (which include the
 * file path and symbol name), keeping fixtures stable across refactors.
 */
export function scoreQueryResult(
  fixture: QueryFixture,
  ranked: string[],
  k: number = K,
): MetricsResult {
  const substrings = fixture.expected_match_substrings.map((sub) => sub.toLowerCase());
  const relevant = new Set<string>();
  for (const id of ranked) {
    const lower = id.toLowerCase();
    if (substrings.some((sub) => lower.includes(sub))) relevant.add(id);
  }
  if (relevant.size === 0) {
    return { ndcg_at_k: 0, mrr: 0, recall_at_k: 0, k };
  }
  return evaluateRanking(ranked, relevant, k);
}

export function readPackageVersion(root: string): string | undefined {
  try {
    const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf-8')) as {
      version?: unknown;
    };
    return typeof pkg.version === 'string' ? pkg.version : undefined;
  } catch {
    return undefined;
  }
}

export function readGitHead(root: string): string | undefined {
  try {
    const sha = execFileSync('git', ['rev-parse', 'HEAD'], {
      cwd: root,
      encoding: 'utf-8',
      stdio: ['ignore', 'pipe', 'ignore'],
    }).trim();
    return /^[0-9a-f]{40}$/.test(sha) ? sha : undefined;
  } catch {
    return undefined;
  }
}

function restoreEnv(name: string, previous: string | undefined): void {
  if (previous === undefined) delete process.env[name];
  else process.env[name] = previous;
}

/**
 * Index the repository into a fresh temporary trace-mcp home and run every
 * query with lexical-only search. No daemon, no embeddings, no network.
 */
export async function evaluateQueriesWithIsolatedHome(
  root: string,
  fixtures: QueryFixture[],
  log?: (line: string) => void,
): Promise<QueryRun[]> {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-replay-'));
  const envNames = [
    'TRACE_MCP_HOME',
    'TRACE_MCP_DATA_DIR',
    'TRACE_MCP_NO_DAEMON',
    'TRACE_MCP_TELEMETRY',
    'TRACE_MCP_AUTO_REGISTER_MODE',
  ] as const;
  const previousEnv = Object.fromEntries(
    envNames.map((name) => [name, process.env[name]]),
  ) as Record<(typeof envNames)[number], string | undefined>;

  // TRACE_MCP_HOME is resolved at import time in src/global.ts, so these must
  // be set before the dynamic imports below.
  process.env.TRACE_MCP_HOME = home;
  process.env.TRACE_MCP_DATA_DIR = home;
  process.env.TRACE_MCP_NO_DAEMON = '1';
  process.env.TRACE_MCP_TELEMETRY = 'off';
  process.env.TRACE_MCP_AUTO_REGISTER_MODE = 'never';

  let database: { close(): void } | undefined;
  let pipeline: { dispose(): Promise<void> } | undefined;
  try {
    const [
      { initializeDatabase },
      { Store },
      { loadConfig },
      { ensureGlobalDirs, getDbPath },
      { IndexingPipeline },
      { PluginRegistry },
      { search },
    ] = await Promise.all([
      import('../src/db/schema.js'),
      import('../src/db/store.js'),
      import('../src/config.js'),
      import('../src/global.js'),
      import('../src/indexer/pipeline.js'),
      import('../src/plugin-api/registry.js'),
      import('../src/tools/navigation/navigation.js'),
    ]);

    ensureGlobalDirs();
    const cfgRes = await loadConfig(root);
    if (cfgRes.isErr()) {
      throw new Error(`Could not load trace-mcp config: ${JSON.stringify(cfgRes.error)}`);
    }
    const baseConfig = cfgRes.value;
    const config = {
      ...baseConfig,
      // .trace-mcp.json indexes only TS sources; the golden fixtures also
      // cover tests/fixtures and rust/fixtures/languages (27 languages).
      include: [...new Set([...baseConfig.include, ...REPLAY_EXTRA_INCLUDES])],
      // Never let a developer's AI config turn indexing into an embedding
      // job or network call.
      ai: { ...baseConfig.ai, enabled: false },
    };

    const dbPath = getDbPath(root);
    const db = initializeDatabase(dbPath);
    database = db;
    const store = new Store(db);
    const registry = PluginRegistry.createWithDefaults();
    const indexingPipeline = new IndexingPipeline(store, registry, config, root);
    pipeline = indexingPipeline;

    const startedAt = Date.now();
    await indexingPipeline.indexAll(true);
    const stats = store.getStats();
    log?.(
      `Indexed ${stats.totalFiles} files / ${stats.totalSymbols} symbols in isolated home (${Date.now() - startedAt} ms)`,
    );
    if (stats.totalFiles === 0 || stats.totalSymbols === 0) {
      throw new Error(`Replay index is empty — check include globs for ${root}`);
    }

    const runs: QueryRun[] = [];
    for (const fixture of fixtures) {
      const result = await search(store, fixture.query, undefined, K, 0, undefined, undefined, {
        semantic: 'off',
      });
      const ranked = result.items.map(
        (item) => item.symbol.symbol_id ?? item.symbol.fqn ?? item.symbol.name ?? '',
      );
      runs.push({
        fixture,
        metrics: scoreQueryResult(fixture, ranked, K),
        top: ranked.slice(0, 3),
      });
    }
    return runs;
  } finally {
    try {
      await pipeline?.dispose();
    } catch {
      /* best-effort teardown */
    }
    try {
      database?.close();
    } catch {
      /* best-effort teardown */
    }
    for (const name of envNames) restoreEnv(name, previousEnv[name]);
    try {
      fs.rmSync(home, { recursive: true, force: true });
    } catch {
      /* temp dir is under os.tmpdir(); OS reaps eventual leftovers */
    }
  }
}

function formatQueryLine(fixture: QueryFixture, metrics: MetricsResult, width: number): string {
  const flag = metrics.mrr < 1 ? '  (rank > 1)' : '';
  return `  ${fixture.query.padEnd(width)} | nDCG=${metrics.ndcg_at_k.toFixed(3)}  MRR=${metrics.mrr.toFixed(3)}  Recall=${metrics.recall_at_k.toFixed(3)}${flag}`;
}

function formatPercent(value: number): string {
  return Number((value * 100).toFixed(1)).toString();
}

export async function runReplay(options: ReplayRunOptions): Promise<number> {
  const root = path.resolve(options.root);
  const fixturePath = options.fixturePath ?? path.join(root, DEFAULT_FIXTURE_PATH);
  const baselinePath = options.baselinePath ?? path.join(root, DEFAULT_BASELINE_PATH);
  const threshold = options.threshold ?? REGRESSION_THRESHOLD;
  const log = options.log ?? ((line: string) => console.log(line));
  const errorLog = options.errorLog ?? ((line: string) => console.error(line));

  let fixtures: QueryFixture[];
  try {
    fixtures = loadFixtures(fixturePath);
  } catch (err) {
    errorLog(
      `Failed to load fixtures from ${fixturePath}: ${err instanceof Error ? err.message : String(err)}`,
    );
    return 1;
  }
  const fixtureErrors = validateFixtures(fixtures);
  if (fixtureErrors.length > 0) {
    errorLog(`Invalid replay fixtures in ${fixturePath}:`);
    for (const message of fixtureErrors) errorLog(`  - ${message}`);
    return 1;
  }

  log(`Running ${fixtures.length} replay queries...`);
  let runs: QueryRun[];
  try {
    runs = options.runQueries
      ? await options.runQueries(root, fixtures)
      : await evaluateQueriesWithIsolatedHome(root, fixtures, log);
  } catch (err) {
    errorLog(
      `Replay evaluation failed: ${err instanceof Error ? (err.stack ?? err.message) : String(err)}`,
    );
    return 1;
  }
  if (runs.length !== fixtures.length) {
    errorLog(`Expected ${fixtures.length} query results, got ${runs.length}`);
    return 1;
  }

  log('');
  const queryWidth = Math.min(42, Math.max(20, ...fixtures.map((fixture) => fixture.query.length)));
  for (const run of runs) {
    log(formatQueryLine(run.fixture, run.metrics, queryWidth));
  }

  const aggregate = averageMetrics(runs.map((run) => run.metrics));
  log('\n--- Aggregate ---');
  log(`  nDCG@10    = ${aggregate.ndcg_at_k.toFixed(4)}`);
  log(`  MRR        = ${aggregate.mrr.toFixed(4)}`);
  log(`  Recall@10  = ${aggregate.recall_at_k.toFixed(4)}`);

  if (options.updateBaseline) {
    const commit = readGitHead(root);
    const version = readPackageVersion(root);
    const data: Baseline = {
      ndcg_at_k: aggregate.ndcg_at_k,
      mrr: aggregate.mrr,
      recall_at_k: aggregate.recall_at_k,
      k: aggregate.k,
      query_count: fixtures.length,
      ...(commit ? { commit } : {}),
      ...(version ? { version } : {}),
      generated_at: new Date().toISOString(),
    };
    fs.writeFileSync(baselinePath, `${JSON.stringify(data, null, 2)}\n`);
    log(`Wrote baseline → ${baselinePath}`);
    return 0;
  }

  let baseline: Baseline | null;
  try {
    baseline = loadBaseline(baselinePath);
  } catch (err) {
    errorLog(
      `Invalid baseline at ${baselinePath}: ${err instanceof Error ? err.message : String(err)}`,
    );
    return 1;
  }
  if (!baseline) {
    errorLog(
      `No baseline found at ${baselinePath}. Run with --update-baseline once retrieval quality is acceptable.`,
    );
    return 1;
  }
  if (typeof baseline.k === 'number' && baseline.k !== aggregate.k) {
    errorLog(
      `Baseline k=${baseline.k} does not match harness k=${aggregate.k}; re-run --update-baseline.`,
    );
    return 1;
  }

  const { checks, failed } = compareToBaseline(aggregate, baseline, threshold);
  log('\n--- vs Baseline ---');
  const meta = [
    `baseline generated_at=${baseline.generated_at}`,
    baseline.commit ? `commit=${baseline.commit.slice(0, 12)}` : null,
    baseline.version ? `version=${baseline.version}` : null,
    baseline.query_count !== undefined ? `queries=${baseline.query_count}` : null,
  ].filter(Boolean);
  log(`  ${meta.join('  ')}`);
  if (baseline.query_count !== undefined && baseline.query_count !== fixtures.length) {
    log(
      `  note: fixture file has ${fixtures.length} queries (baseline recorded ${baseline.query_count})`,
    );
  }
  for (const check of checks) {
    const changePct = -check.dropPct;
    const sign = changePct >= 0 ? '+' : '';
    const verdict = check.regressed ? '❌ REGRESSION' : '✅ OK';
    log(
      `  ${check.label.padEnd(9)}: cur=${check.current.toFixed(4)}  base=${check.baseline.toFixed(4)}  Δ=${sign}${(changePct * 100).toFixed(2)}%  ${verdict}`,
    );
  }

  if (failed) {
    errorLog(
      `\nRetrieval quality regressed by more than ${formatPercent(threshold)}% relative to baseline. Investigate before merging.`,
    );
    return 1;
  }
  log('\n✅ All metrics within tolerance.');
  return 0;
}

export async function main(argv: string[] = process.argv.slice(2)): Promise<number> {
  return runReplay({
    root: process.cwd(),
    updateBaseline: argv.includes('--update-baseline'),
  });
}

function isExecutedDirectly(): boolean {
  const entry = process.argv[1];
  if (!entry) return false;
  try {
    return fs.realpathSync(path.resolve(entry)) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
}

if (isExecutedDirectly()) {
  main()
    .then((code) => process.exit(code))
    .catch((err) => {
      console.error('Replay harness failed:', err);
      process.exit(2);
    });
}
