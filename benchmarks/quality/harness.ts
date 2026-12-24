/**
 * Quality benchmark harness.
 *
 * Drives the TypeScript and Rust engines over identical MCP stdio sessions
 * against the same repository snapshot:
 *   1. index the snapshot with each engine's own indexer into isolated data dirs
 *   2. start each MCP server, detect its advertised tools
 *   3. optionally seed decision memory through `remember_decision`
 *   4. run every dataset task once and score the response deterministically
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { McpStdioClient, type McpToolInfo } from './mcp-client.js';
import {
  evaluateTask,
  extractSearchSymbolIds,
  parseJsonObject,
  summarizeEngine,
  type EngineName,
  type EngineSummary,
  type QualityDataset,
  type QualityTask,
  type SeedDecision,
  type TaskResult,
} from './scoring.js';

const BENCH_REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');

export interface RunHarnessOptions {
  /** Repository or snapshot directory to index and serve. */
  targetRoot: string;
  dataset: QualityDataset;
  /** Working directory owned by the benchmark (ts-data/, rust-data/). */
  workDir: string;
  engines?: EngineName[];
  /** Optional task-id filter. */
  only?: string[];
  tsEntry?: string;
  rustBin?: string;
  /** Run one throwaway search before measured tasks (default true). */
  warmup?: boolean;
  /** Metadata label for the target (e.g. "trace-mcp@24d9dab5 (snapshot)"). */
  targetLabel?: string;
  targetCommit?: string | null;
  snapshot?: boolean;
  onProgress?: (message: string) => void;
}

export interface EngineIndexMeta {
  /**
   * Index build time: CLI index wall time for Rust; for the TypeScript engine
   * the time from server connect until the background full index answered a
   * search (the server indexes from scratch, since a pre-built shared index
   * puts its stdio session into read-only fallback).
   */
  duration_ms: number;
  files_indexed?: number;
  symbols_indexed?: number;
  edges_inserted?: number;
}

export interface SeedOutcome {
  key: string;
  title: string;
  id: number | string | null;
  review_status: string | null;
  confidence: number | null;
  deduplicated?: boolean;
  error?: string;
}

export interface EngineMeta {
  engine: EngineName;
  binary: string;
  version: string | null;
  tool_count: number;
  missing_tools: string[];
  index: EngineIndexMeta;
  decisions_seeded: SeedOutcome[];
  warmup: boolean;
}

export interface QualityReport {
  meta: {
    generated_at: string;
    dataset_id: string;
    tokenizer: string;
    task_count: number;
    target: { label: string | null; commit: string | null; snapshot: boolean };
    platform: string;
    node: string;
    latency_note: string;
    engines: Partial<Record<EngineName, EngineMeta>>;
  };
  results: TaskResult[];
  summary: Partial<Record<EngineName, EngineSummary>>;
}

const LATENCY_NOTE =
  'Single-process local MCP stdio sessions over one warm index; latencies are single-run wall-clock observations, not a benchmark of cold starts or remote transports.';

export function benchRepoRoot(): string {
  return BENCH_REPO_ROOT;
}

function resolveTsEntry(explicit?: string): string {
  const entry = explicit ?? path.join(BENCH_REPO_ROOT, 'dist', 'cli.js');
  if (!fs.existsSync(entry)) {
    throw new Error(
      `TypeScript entry not found at ${entry}. Build it first with \`pnpm run build\`.`,
    );
  }
  return entry;
}

function resolveRustBin(explicit?: string): string {
  if (explicit) {
    if (!fs.existsSync(explicit)) throw new Error(`Rust binary not found at ${explicit}`);
    return explicit;
  }
  if (process.env.TRACE_BIN) {
    if (!fs.existsSync(process.env.TRACE_BIN)) {
      throw new Error(`TRACE_BIN points to a missing file: ${process.env.TRACE_BIN}`);
    }
    return process.env.TRACE_BIN;
  }
  const candidates = [
    path.join(BENCH_REPO_ROOT, 'rust', 'target', 'release', 'trace'),
    path.join(BENCH_REPO_ROOT, 'rust', 'target', 'debug', 'trace'),
  ];
  const found = candidates.find((candidate) => fs.existsSync(candidate));
  if (!found) {
    throw new Error(
      'Rust binary not found (looked for rust/target/{release,debug}/trace). ' +
        'Build with `cargo build --manifest-path rust/Cargo.toml --release -p trace-cli` ' +
        'or pass --rust-bin <path>.',
    );
  }
  return found;
}

function binaryLabel(entryOrBin: string, fallbackLabel: string): string {
  const rel = path.relative(BENCH_REPO_ROOT, entryOrBin);
  return rel && !rel.startsWith('..') && !path.isAbsolute(rel)
    ? rel.split(path.sep).join('/')
    : fallbackLabel;
}

/** Walk the snapshot and return every file path relative to its root. */
export function collectRepoFiles(root: string): Set<string> {
  const files = new Set<string>();
  const skipDirs = new Set(['.git', 'node_modules']);
  const walk = (dir: string, prefix: string): void => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (entry.isDirectory()) {
        if (skipDirs.has(entry.name)) continue;
        const next = prefix ? `${prefix}/${entry.name}` : entry.name;
        walk(path.join(dir, entry.name), next);
      } else if (entry.isFile()) {
        files.add(prefix ? `${prefix}/${entry.name}` : entry.name);
      }
    }
  };
  walk(root, '');
  return files;
}

/**
 * Reserve a currently unused localhost port for `TRACE_MCP_DAEMON_PORT`.
 *
 * The TypeScript stdio session probes the configured daemon port before
 * falling back to an in-process backend; on a developer machine a real
 * trace-mcp daemon may already be listening on the default port and would
 * serve its own projects instead of this benchmark's isolated data dir.
 * Combined with `TRACE_MCP_NO_DAEMON=1`, an unused port guarantees local-only
 * execution with no cross-talk.
 */
function findUnusedPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      const port = typeof address === 'object' && address ? address.port : 0;
      server.close(() => resolve(port));
    });
  });
}

function baseEnv(daemonPort: number): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env };
  // Never let an ambient override redirect server root/db/daemon discovery.
  delete env.TRACE_MCP_REPO_ROOT;
  delete env.TRACE_MCP_DB_PATH;
  delete env.TRACE_MCP_PRESET;
  env.TRACE_MCP_TELEMETRY = 'off';
  env.TRACE_MCP_NO_AUTO_UPDATE = '1';
  env.TRACE_MCP_NO_DAEMON = '1';
  env.TRACE_MCP_DAEMON_PORT = String(daemonPort);
  // Readiness is detected from the indexer's info-level completion log; an
  // ambient warn/error level would hide it and stall the run until timeout.
  env.TRACE_MCP_LOG_LEVEL = 'info';
  return env;
}

function prepareRustIndex(
  targetRoot: string,
  workDir: string,
  rustBin: string,
  daemonPort: number,
): { meta: EngineIndexMeta; dbPath: string } {
  const dataDir = path.join(workDir, 'rust-data');
  const dbPath = path.join(dataDir, 'index.repo.db');
  fs.rmSync(dataDir, { recursive: true, force: true });
  fs.mkdirSync(dataDir, { recursive: true });
  const started = performance.now();
  const stdout = execFileSync(rustBin, ['index', targetRoot, '--db', dbPath, '--json'], {
    cwd: targetRoot,
    env: { ...baseEnv(daemonPort), TRACE_MCP_DATA_DIR: dataDir },
    encoding: 'utf8',
    timeout: 900_000,
    maxBuffer: 32 * 1024 * 1024,
  });
  const elapsed = Math.round(performance.now() - started);
  let parsed: Record<string, unknown> | null = null;
  const firstBrace = stdout.indexOf('{');
  const lastBrace = stdout.lastIndexOf('}');
  if (firstBrace >= 0 && lastBrace > firstBrace) {
    parsed = parseJsonObject(stdout.slice(firstBrace, lastBrace + 1));
  }
  const asNumber = (value: unknown): number | undefined =>
    typeof value === 'number' ? value : undefined;
  return {
    meta: {
      duration_ms: elapsed,
      files_indexed: asNumber(parsed?.files_indexed),
      symbols_indexed: asNumber(parsed?.symbols_indexed),
      edges_inserted: asNumber(parsed?.edges_inserted),
    },
    dbPath,
  };
}

function readPackageVersion(): string | null {
  try {
    const pkg = JSON.parse(fs.readFileSync(path.join(BENCH_REPO_ROOT, 'package.json'), 'utf8')) as {
      version?: string;
    };
    return pkg.version ?? null;
  } catch {
    return null;
  }
}

function readRustVersion(rustBin: string): string | null {
  try {
    return execFileSync(rustBin, ['--version'], { encoding: 'utf8', timeout: 10_000 }).trim();
  } catch {
    return null;
  }
}

function seedDecisionArgs(seed: SeedDecision): Record<string, unknown> {
  const args: Record<string, unknown> = {
    title: seed.title,
    content: seed.content,
    type: seed.type,
    git_branch: seed.git_branch === undefined ? null : seed.git_branch,
    session_id: 'quality-benchmark',
  };
  if (seed.service_name) args.service_name = seed.service_name;
  if (seed.symbol_id) args.symbol_id = seed.symbol_id;
  if (seed.file_path) args.file_path = seed.file_path;
  if (seed.tags && seed.tags.length > 0) args.tags = seed.tags;
  return args;
}

function parseSeedResponse(text: string): Record<string, unknown> | null {
  return parseJsonObject(text);
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/** Transient write refusals seen before the writable backend is fully live. */
function isRetryableWrite(
  response: { text: string; isError: boolean },
  parsed: Record<string, unknown> | null,
): boolean {
  if (parsed?.status === 'busy' || parsed?.error === 'snapshot_readonly') return true;
  return /snapshot_readonly|readonly database|SQLITE_BUSY|database is locked/i.test(response.text);
}

/**
 * Seed the dataset's decision memory through `remember_decision`.
 *
 * A stdio session can briefly answer mutating calls from a read-only bootstrap
 * backend (`snapshot_readonly` busy payload, or SQLite's "attempt to write a
 * readonly database" until the typed backend is fully live), so retry those
 * transient refusals until the seed is accepted or the deadline expires.
 */
async function seedDecisions(
  client: McpStdioClient,
  engine: EngineName,
  seeds: SeedDecision[],
  log: (message: string) => void,
): Promise<SeedOutcome[]> {
  const outcomes: SeedOutcome[] = [];
  for (const seed of seeds) {
    const deadline = Date.now() + 30_000;
    let lastDetail = '';
    let recorded = false;
    while (Date.now() < deadline && !recorded) {
      try {
        const response = await client.callTool('remember_decision', seedDecisionArgs(seed));
        const parsed = parseSeedResponse(response.text);
        const status = typeof parsed?.review_status === 'string' ? parsed.review_status : null;
        const parsedError = typeof parsed?.error === 'string' ? parsed.error : null;
        if (status !== null) {
          const idValue = parsed?.id;
          const outcome: SeedOutcome = {
            key: seed.key,
            title: seed.title,
            id: typeof idValue === 'number' || typeof idValue === 'string' ? idValue : null,
            review_status: status,
            confidence: typeof parsed?.confidence === 'number' ? parsed.confidence : null,
          };
          if (parsed?.deduplicated === true) outcome.deduplicated = true;
          if (response.isError) outcome.error = response.text.slice(0, 200);
          outcomes.push(outcome);
          recorded = true;
          break;
        }
        lastDetail = response.text.slice(0, 200);
        if (isRetryableWrite(response, parsed)) {
          await sleep(50);
          continue;
        }
        // Non-retryable error or unexpected shape: record once and move on.
        const outcome: SeedOutcome = {
          key: seed.key,
          title: seed.title,
          id: null,
          review_status: null,
          confidence: null,
          error: parsedError ?? (lastDetail || 'unexpected remember_decision response'),
        };
        outcomes.push(outcome);
        recorded = true;
      } catch (error) {
        lastDetail = (error as Error).message;
        await sleep(50);
      }
    }
    if (!recorded) {
      outcomes.push({
        key: seed.key,
        title: seed.title,
        id: null,
        review_status: null,
        confidence: null,
        error: `timed out waiting for writable backend: ${lastDetail}`,
      });
    }
  }
  log(
    `[${engine}] seeded ${outcomes.filter((outcome) => !outcome.error).length}/${seeds.length} decision(s): ` +
      outcomes
        .map((outcome) => `${outcome.key}=${outcome.review_status ?? outcome.error ?? 'unknown'}`)
        .join(', '),
  );
  return outcomes;
}

/** Pick a query used only to detect that the in-process index is queryable. */
function indexProbeQuery(tasks: QualityTask[]): string {
  for (const task of tasks) {
    if (
      task.tool === 'search' &&
      typeof task.args.query === 'string' &&
      task.args.query.length > 0
    ) {
      return task.args.query;
    }
  }
  for (const task of tasks) {
    for (const item of task.expected.evidence ?? []) {
      if (item.type === 'symbol' && item.symbol_id) {
        const match = item.symbol_id.match(/::([^#]+)/);
        if (match?.[1]) return match[1];
      }
    }
  }
  return 'function';
}

/**
 * Wait until the TypeScript server's background full index has finished.
 *
 * `serve` indexes the tree from scratch in the background (the harness keeps
 * its data dir clean on purpose: a pre-built shared index makes the stdio
 * session seed from it and drop into read-only fallback, refusing decision
 * writes). Search starts returning hits while the indexer is still writing
 * graph edges, so a non-empty search is NOT completion. The indexer logs
 * `Indexing pipeline completed` with `incremental:false` once the full pass
 * (files + postprocess edges) drains; wait for that, then confirm `search`
 * answers so the first measured task is warm.
 */
async function waitForTsIndexReady(
  client: McpStdioClient,
  engine: EngineName,
  toolNames: ReadonlySet<string>,
  query: string,
  log: (message: string) => void,
  since = performance.now(),
): Promise<number> {
  const deadline = Date.now() + 600_000;
  let polls = 0;
  let lastDetail = 'indexing still running';
  let completionSeen = false;
  while (Date.now() < deadline) {
    polls++;
    const stderr = client.stderr;
    const completionLine = stderr
      .split('\n')
      .some(
        (line) =>
          line.includes('"msg":"Indexing pipeline completed"') &&
          line.includes('"incremental":false'),
      );
    if (completionLine || stderr.includes('full index complete')) completionSeen = true;
    if (completionSeen) {
      if (!toolNames.has('search')) {
        const elapsed = Math.round(performance.now() - since);
        log(`[${engine}] index ready after ${elapsed}ms (completion log, ${polls} poll(s))`);
        return elapsed;
      }
      try {
        const response = await client.callTool('search', { query, limit: 5 });
        const parsed = parseJsonObject(response.text);
        if (!response.isError && extractSearchSymbolIds(parsed).length > 0) {
          const elapsed = Math.round(performance.now() - since);
          log(`[${engine}] index ready after ${elapsed}ms (${polls} poll(s))`);
          return elapsed;
        }
        lastDetail = response.text.slice(0, 160);
      } catch (error) {
        lastDetail = (error as Error).message;
      }
    }
    await sleep(150);
  }
  throw new Error(
    `[${engine}] index did not complete within 600s (completionSeen=${completionSeen}, last: ${lastDetail})`,
  );
}

interface EngineServerOptions {
  engine: EngineName;
  binary: string;
  targetRoot: string;
  workDir: string;
  daemonPort: number;
  tsEntry?: string;
  rustBin?: string;
  rustDbPath?: string;
}

function createClient(options: EngineServerOptions): McpStdioClient {
  // The quality benchmark scores every tool in the registry, not the default
  // preset's surface; pin `full` so tasks that are deferred by default (decision
  // memory, context bundles) stay measurable without a load_tools round-trip.
  const env = { ...baseEnv(options.daemonPort), TRACE_MCP_PRESET: 'full' };
  if (options.engine === 'ts') {
    return new McpStdioClient({
      command: process.execPath,
      args: [options.tsEntry ?? options.binary, 'serve'],
      cwd: options.targetRoot,
      env: { ...env, TRACE_MCP_DATA_DIR: path.join(options.workDir, 'ts-data') },
    });
  }
  return new McpStdioClient({
    command: options.rustBin ?? options.binary,
    args: [
      'serve',
      '--stdio',
      '--root',
      options.targetRoot,
      '--db',
      options.rustDbPath ?? path.join(options.workDir, 'rust-data', 'index.repo.db'),
    ],
    cwd: options.targetRoot,
    env: { ...env, TRACE_MCP_DATA_DIR: path.join(options.workDir, 'rust-data') },
  });
}

interface EngineRunOutcome {
  results: TaskResult[];
  meta: EngineMeta;
}

async function runEngineTasks(
  engine: EngineName,
  dataset: QualityDataset,
  tasks: QualityTask[],
  options: {
    binary: string;
    targetRoot: string;
    workDir: string;
    tsEntry?: string;
    rustBin?: string;
    rustDbPath?: string;
    daemonPort: number;
    repoFiles: ReadonlySet<string>;
    indexMeta: EngineIndexMeta;
    probeQuery: string;
    warmup: boolean;
    log: (message: string) => void;
  },
): Promise<EngineRunOutcome> {
  const client = createClient({
    engine,
    binary: options.binary,
    targetRoot: options.targetRoot,
    workDir: options.workDir,
    daemonPort: options.daemonPort,
    tsEntry: options.tsEntry,
    rustBin: options.rustBin,
    rustDbPath: options.rustDbPath,
  });
  const results: TaskResult[] = [];
  const missingTools = new Set<string>();
  let tools: McpToolInfo[] = [];
  let seeded: SeedOutcome[] = [];
  let indexMeta = options.indexMeta;
  const connectStarted = performance.now();

  await client.connect();
  try {
    tools = await client.listTools();
    const toolNames = new Set(tools.map((tool) => tool.name));

    // TypeScript `serve` builds its index in the background; wait until it is
    // queryable before seeding or any measured task. Rust's index was built
    // synchronously by `trace index` before the server started. Seeding must
    // follow readiness: `remember_decision` retries against a backend that is
    // not yet writable, and its short retry budget can expire while an index
    // is still building.
    if (engine === 'ts') {
      const indexWaitMs = await waitForTsIndexReady(
        client,
        engine,
        toolNames,
        options.probeQuery,
        options.log,
        connectStarted,
      );
      indexMeta = { duration_ms: indexWaitMs };
    }

    const needsDecisions = tasks.some((task) => task.category === 'decisions_memory');
    if (needsDecisions) {
      const seeds = dataset.decisions ?? [];
      if (!toolNames.has('remember_decision')) {
        missingTools.add('remember_decision');
        options.log(`[${engine}] remember_decision not available; decisions not seeded`);
      } else {
        seeded = await seedDecisions(client, engine, seeds, options.log);
      }
    }

    if (options.warmup && toolNames.has('search')) {
      options.log(`[${engine}] warmup search`);
      try {
        await client.callTool('search', { query: 'benchmark', limit: 1 });
      } catch {
        // Warmup is best-effort and never scored.
      }
    }

    for (const task of tasks) {
      if (!toolNames.has(task.tool)) {
        missingTools.add(task.tool);
        results.push(
          evaluateTask({
            task,
            engine,
            text: '',
            isError: false,
            latencyMs: null,
            repoFiles: options.repoFiles,
            unsupported: true,
            error: `tool "${task.tool}" is not exposed by this server`,
          }),
        );
        options.log(`[${engine}] ${task.id}: unsupported (tool ${task.tool})`);
        continue;
      }
      try {
        options.log(`[${engine}] ${task.id} (${task.tool})`);
        const call = await client.callTool(task.tool, task.args);
        results.push(
          evaluateTask({
            task,
            engine,
            text: call.text,
            isError: call.isError,
            latencyMs: Math.round(call.latencyMs * 100) / 100,
            repoFiles: options.repoFiles,
            ...(call.isError ? { error: call.text.slice(0, 500) } : {}),
          }),
        );
      } catch (error) {
        results.push(
          evaluateTask({
            task,
            engine,
            text: '',
            isError: true,
            latencyMs: null,
            repoFiles: options.repoFiles,
            error: (error as Error).message,
          }),
        );
      }
    }
  } finally {
    await client.close();
  }

  return {
    results,
    meta: {
      engine,
      binary: options.binary,
      version:
        engine === 'ts' ? readPackageVersion() : readRustVersion(options.rustBin ?? options.binary),
      tool_count: tools.length,
      missing_tools: [...missingTools].sort(),
      index: indexMeta,
      decisions_seeded: seeded,
      warmup: options.warmup,
    },
  };
}

function selectTasks(dataset: QualityDataset, only?: string[]): QualityTask[] {
  if (!only || only.length === 0) return dataset.tasks;
  const wanted = new Set(only);
  const selected = dataset.tasks.filter((task) => wanted.has(task.id));
  const missing = only.filter((id) => !dataset.tasks.some((task) => task.id === id));
  if (missing.length > 0) throw new Error(`Unknown task id(s): ${missing.join(', ')}`);
  return selected;
}

export async function runHarness(options: RunHarnessOptions): Promise<QualityReport> {
  const log = options.onProgress ?? (() => {});
  const targetRoot = fs.realpathSync(options.targetRoot);
  const dataset = options.dataset;
  const tasks = selectTasks(dataset, options.only);
  if (tasks.length === 0) throw new Error('No tasks selected');

  const engines: EngineName[] =
    options.engines && options.engines.length > 0 ? options.engines : ['ts', 'rust'];
  const warmup = options.warmup !== false;
  fs.mkdirSync(options.workDir, { recursive: true });
  const daemonPort = await findUnusedPort();

  const repoFiles = collectRepoFiles(targetRoot);
  const probeQuery = indexProbeQuery(tasks);
  const results: TaskResult[] = [];
  const summary: Partial<Record<EngineName, EngineSummary>> = {};
  const engineMeta: Partial<Record<EngineName, EngineMeta>> = {};

  for (const engine of engines) {
    if (engine === 'ts') {
      const tsEntry = resolveTsEntry(options.tsEntry);
      // Always start from a clean data dir: a previously published shared
      // index makes `serve` seed from it and stay read-only, which blocks
      // decision writes. The server rebuilds in the background (~12s here).
      fs.rmSync(path.join(options.workDir, 'ts-data'), { recursive: true, force: true });
      log(`[ts] starting serve in ${options.workDir} (clean data dir, background index)`);
      const outcome = await runEngineTasks(engine, dataset, tasks, {
        binary: binaryLabel(tsEntry, 'dist/cli.js'),
        tsEntry,
        targetRoot,
        workDir: options.workDir,
        daemonPort,
        repoFiles,
        indexMeta: { duration_ms: 0 },
        probeQuery,
        warmup,
        log,
      });
      results.push(...outcome.results);
      summary.ts = summarizeEngine(outcome.results);
      engineMeta.ts = outcome.meta;
    } else {
      const rustBin = resolveRustBin(options.rustBin);
      log(`[rust] preparing index in ${options.workDir}`);
      const prepared = prepareRustIndex(targetRoot, options.workDir, rustBin, daemonPort);
      log(`[rust] index ready (${prepared.meta.duration_ms}ms)`);
      const outcome = await runEngineTasks(engine, dataset, tasks, {
        binary: binaryLabel(rustBin, path.basename(rustBin)),
        rustBin,
        rustDbPath: prepared.dbPath,
        targetRoot,
        workDir: options.workDir,
        daemonPort,
        repoFiles,
        indexMeta: prepared.meta,
        probeQuery,
        warmup,
        log,
      });
      results.push(...outcome.results);
      summary.rust = summarizeEngine(outcome.results);
      engineMeta.rust = outcome.meta;
    }
  }

  return {
    meta: {
      generated_at: new Date().toISOString(),
      dataset_id: dataset.id,
      tokenizer: dataset.tokenizer ?? 'gpt-tokenizer/o200k_base',
      task_count: tasks.length,
      target: {
        label: options.targetLabel ?? null,
        commit: options.targetCommit ?? null,
        snapshot: options.snapshot === true,
      },
      platform: `${process.platform}-${process.arch}`,
      node: process.version,
      latency_note: LATENCY_NOTE,
      engines: engineMeta,
    },
    results,
    summary,
  };
}
