#!/usr/bin/env tsx
/**
 * Offline deterministic one-shot runner benchmark (no LLM, no network).
 *
 * Runs the real `runOneshot` (`get_task_context(mode:"pack")` -> one mocked
 * chat completion -> `verify_patch`) against an in-process mock
 * OpenAI-compatible server and temporary git fixtures. Seven golden scenarios
 * cover create-complete, edit-success, truncated-file rewrite repair, verify
 * retry, JSON parse repair, missing-new-file retry and answer mode.
 *
 * Recorded per scenario: normalized prompt hash (system+user), exact o200k
 * prompt tokens, fake provider usage (`tokens` from the runner must equal the
 * usage sum), modelCalls, attempts, verify outcome and changed files.
 *
 * Commands:
 *   run [--out results-offline.json] [--json]   measure + print markdown
 *   run --update                                re-baseline results-offline.json
 *   run --check                                 fresh behavior must match; prompt
 *                                               hash/token drift is reported as
 *                                               tolerated unless --strict-prompt
 *   run --check --strict-prompt                 prompt drift fails too
 *
 * Isolated: temp HOME + TRACE_MCP_DATA_DIR, no daemon, never reads ~/.trace.
 */
import { execFileSync } from 'node:child_process';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  aggregatePromptHash,
  checkScenarioExpectation,
  diffOfflineResults,
  measureRequest,
  OFFLINE_SCHEMA,
  OFFLINE_THRESHOLDS_SCHEMA,
  renderOfflineMarkdown,
  sumUsage,
  summarizeOffline,
  validateOfflineInvariants,
  validateOfflineThresholds,
  type GoldenReply,
  type OfflineBenchResult,
  type OfflineScenario,
  type OfflineScenarioResult,
  type OfflineThresholds,
  type ScenarioRequestMetric,
  type ScenarioResult,
} from './offline-lib.js';
import { OFFLINE_SCENARIOS } from './offline-scenarios.js';
import { stringifyBenchmarkJson } from '../json-output.js';

const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_RESULTS = join(HERE, 'results-offline.json');
const THRESHOLDS_PATH = join(HERE, 'offline-thresholds.json');

// Fixed identity + dates keep every fixture's git commit SHA (and therefore
// the pack's `base` field and prompt hash) identical across runs/machines.
const GIT_ENV = {
  GIT_AUTHOR_NAME: 'Trace Oneshot Bench',
  GIT_AUTHOR_EMAIL: 'trace-oneshot-bench@example.com',
  GIT_AUTHOR_DATE: '2026-01-01T00:00:00 +0000',
  GIT_COMMITTER_NAME: 'Trace Oneshot Bench',
  GIT_COMMITTER_EMAIL: 'trace-oneshot-bench@example.com',
  GIT_COMMITTER_DATE: '2026-01-01T00:00:00 +0000',
};

interface MockRequestRecord {
  messages: Array<{ role: string; content: string }>;
}

interface MockOpenAiServer {
  url: string;
  requests: MockRequestRecord[];
  close(): Promise<void>;
}

function startMockOpenAi(replies: GoldenReply[]): Promise<MockOpenAiServer> {
  const requests: MockRequestRecord[] = [];
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on('data', (chunk: Buffer) => chunks.push(chunk));
    req.on('end', () => {
      const raw = Buffer.concat(chunks).toString('utf8');
      let body: Record<string, unknown> = {};
      try {
        body = JSON.parse(raw) as Record<string, unknown>;
      } catch {
        body = {};
      }
      const messagesRaw = Array.isArray(body.messages) ? body.messages : [];
      const messages = messagesRaw
        .map((m) => m as { role?: unknown; content?: unknown })
        .map((m) => ({
          role: typeof m.role === 'string' ? m.role : '',
          content: typeof m.content === 'string' ? m.content : '',
        }));
      const index = requests.length;
      requests.push({ messages });
      const reply = replies[index];
      if (!reply) {
        res.writeHead(500, { 'Content-Type': 'application/json' });
        res.end(
          JSON.stringify({
            error: { message: `mock server received unexpected extra model call #${index + 1}` },
          }),
        );
        return;
      }
      const payload = {
        id: `mock-${index}`,
        object: 'chat.completion',
        choices: [
          {
            index: 0,
            message: { role: 'assistant', content: reply.content },
            finish_reason: 'stop',
          },
        ],
        usage: reply.usage,
      };
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(payload));
    });
  });
  return new Promise<MockOpenAiServer>((resolvePromise, rejectPromise) => {
    server.once('error', rejectPromise);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      const port = typeof address === 'object' && address ? address.port : 0;
      resolvePromise({
        url: `http://127.0.0.1:${port}/v1`,
        requests,
        close: () =>
          new Promise<void>((resolveClose) => {
            server.closeAllConnections?.();
            server.close(() => resolveClose());
          }),
      });
    });
  });
}

function git(cwd: string, args: string[]): void {
  execFileSync('git', args, {
    cwd,
    env: { ...process.env, ...GIT_ENV, NODE_OPTIONS: '' },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

function languageFor(path: string): string {
  if (path.endsWith('.ts') || path.endsWith('.tsx')) return 'typescript';
  if (path.endsWith('.js') || path.endsWith('.mjs') || path.endsWith('.cjs')) return 'javascript';
  return 'javascript';
}

type OneshotModule = typeof import('../../src/oneshot/index.js');
type GlobalModule = typeof import('../../src/global.js');
type SchemaModule = typeof import('../../src/db/schema.js');
type StoreModule = typeof import('../../src/db/store.js');

interface RunnerDeps {
  oneshot: OneshotModule;
  globalMod: GlobalModule;
  schemaMod: SchemaModule;
  storeMod: StoreModule;
}

function seedIndex(deps: RunnerDeps, root: string, files: Record<string, string>): void {
  const dbPath = deps.globalMod.getDbPath(root);
  mkdirSync(dirname(dbPath), { recursive: true });
  const db = deps.schemaMod.initializeDatabase(dbPath);
  const store = new deps.storeMod.Store(db);
  for (const [rel, content] of Object.entries(files)) {
    store.insertFile(rel, languageFor(rel), null, content.length);
  }
  db.close();
}

async function runScenario(
  deps: RunnerDeps,
  scenario: OfflineScenario,
): Promise<OfflineScenarioResult> {
  const repoRoot = realpathSync(mkdtempSync(join(os.tmpdir(), 'trace-oneshot-bench-fixture-')));
  for (const [rel, content] of Object.entries(scenario.fixture.files)) {
    const abs = join(repoRoot, ...rel.split('/'));
    mkdirSync(dirname(abs), { recursive: true });
    writeFileSync(abs, content, 'utf8');
  }
  git(repoRoot, ['init', '-q']);
  git(repoRoot, ['add', '-A']);
  git(repoRoot, ['commit', '--allow-empty', '-q', '-m', 'init']);
  seedIndex(deps, repoRoot, scenario.fixture.files);

  const server = await startMockOpenAi(scenario.replies);
  try {
    const runnerResult = await deps.oneshot.runOneshot({
      task: scenario.task,
      mode: scenario.mode,
      root: repoRoot,
      ...(scenario.tokenBudget !== undefined ? { tokenBudget: scenario.tokenBudget } : {}),
      ...(scenario.maxAttempts !== undefined ? { maxAttempts: scenario.maxAttempts } : {}),
      model: 'mock-model',
      baseUrl: server.url,
      effort: 'low',
      env: { TRACE_MCP_ONESHOT_API_KEY: 'bench-key' },
      sessionId: 'oneshot-offline-bench',
    });
    const requests: ScenarioRequestMetric[] = server.requests.map((request, index) =>
      measureRequest(index, request.messages, repoRoot),
    );
    const result: ScenarioResult = {
      ok: runnerResult.ok,
      modelCalls: runnerResult.modelCalls,
      attempts: runnerResult.attempts,
      tokens: { ...runnerResult.tokens },
      verify: runnerResult.verify
        ? {
            ok: runnerResult.verify.ok,
            applied: runnerResult.verify.applied,
            changedFiles: [...runnerResult.verify.changedFiles].sort(),
            next: runnerResult.verify.next,
            ...(runnerResult.verify.error ? { error: runnerResult.verify.error } : {}),
          }
        : null,
      ...(runnerResult.answer !== undefined ? { answer: runnerResult.answer } : {}),
      ...(runnerResult.error ? { error: runnerResult.error } : {}),
    };
    const errors = checkScenarioExpectation(scenario, result, requests);
    if (errors.length > 0) throw new Error(errors.join('; '));
    return {
      id: scenario.id,
      description: scenario.description,
      task: scenario.task,
      mode: scenario.mode,
      tokenBudget: scenario.tokenBudget ?? null,
      scenario: {
        replies: scenario.replies.length,
        fakeUsage: sumUsage(scenario.replies),
      },
      expected: scenario.expected,
      result,
      requests,
      promptHash: aggregatePromptHash(requests),
      promptTokensO200k: requests.reduce((sum, r) => sum + r.promptTokensO200k, 0),
      fixtureFiles: Object.keys(scenario.fixture.files).sort(),
    };
  } finally {
    await server.close();
    rmSync(repoRoot, { recursive: true, force: true, maxRetries: 3 });
  }
}

async function loadRunnerDeps(): Promise<RunnerDeps> {
  const oneshot = (await import('../../src/oneshot/index.js')) as OneshotModule;
  const globalMod = (await import('../../src/global.js')) as GlobalModule;
  const schemaMod = (await import('../../src/db/schema.js')) as SchemaModule;
  const storeMod = (await import('../../src/db/store.js')) as StoreModule;
  return { oneshot, globalMod, schemaMod, storeMod };
}

async function measureAll(): Promise<OfflineBenchResult> {
  const deps = await loadRunnerDeps();
  const scenarios: OfflineScenarioResult[] = [];
  for (const scenario of OFFLINE_SCENARIOS) {
    scenarios.push(await runScenario(deps, scenario));
  }
  return {
    schema: OFFLINE_SCHEMA,
    measuredAt: '2026-12-25',
    runner: 'trace-mcp oneshot (src/oneshot, mode:pack -> mock chat completion -> verify_patch)',
    model: 'mock-model (local OpenAI-compatible mock server; no provider call)',
    tokenizer: 'gpt-tokenizer/o200k_base',
    normalization:
      'prompt text normalized: temp fixture root -> <ROOT>, 16-hex packId -> 0000000000000000, verify logRef -> <LOG_REF>; prompt tokens are exact o200k on normalized system+user messages; provider usage numbers are scenario fake usage and must equal runner tokens exactly',
    scenarios,
    summary: summarizeOffline(scenarios),
  };
}

function readThresholds(): OfflineThresholds {
  if (!existsSync(THRESHOLDS_PATH)) {
    return {
      schema: OFFLINE_THRESHOLDS_SCHEMA,
      maxPromptTokenGrowthPct: 25,
      strictPrompt: false,
    };
  }
  return JSON.parse(readFileSync(THRESHOLDS_PATH, 'utf8')) as OfflineThresholds;
}

function parseArgs(argv: string[]): {
  mode: 'run' | 'check' | 'update';
  json: boolean;
  strictPrompt: boolean;
  out?: string;
  results: string;
} {
  const options = {
    mode: 'run' as 'run' | 'check' | 'update',
    json: false,
    strictPrompt: false,
    out: undefined as string | undefined,
    results: DEFAULT_RESULTS,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--check') options.mode = 'check';
    else if (arg === '--update') options.mode = 'update';
    else if (arg === '--json') options.json = true;
    else if (arg === '--strict-prompt') options.strictPrompt = true;
    else if (arg === '--out') options.out = argv[++i];
    else if (arg === '--results') options.results = argv[++i];
    else if (arg === '--help' || arg === '-h') {
      process.stdout.write(
        'Usage: tsx benchmarks/oneshot/run-offline.ts [--check|--update] [--strict-prompt] [--out results-offline.json] [--json]\n',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

const baseDir = realpathSync(mkdtempSync(join(os.tmpdir(), 'trace-oneshot-bench-')));
const homeDir = join(baseDir, 'home');
const dataDir = join(baseDir, '.trace');
mkdirSync(homeDir, { recursive: true });
mkdirSync(dataDir, { recursive: true });
// Must be set before importing src modules: src/global.ts resolves
// TRACE_MCP_HOME at import time and would otherwise touch the real ~/.trace.
process.env.HOME = homeDir;
process.env.TRACE_MCP_DATA_DIR = dataDir;
process.env.TRACE_MCP_HOME = dataDir;
process.env.TRACE_HOME = dataDir;
process.env.TRACE_MCP_NO_DAEMON = '1';
process.env.TRACE_MCP_DAEMON_PORT = '39999';
process.env.TRACE_MCP_BENCH_BLOCK_PORT = '39999';
process.env.TRACE_MCP_ALLOW_TEST_ROOTS = '1';
process.env.TRACE_MCP_LOG_LEVEL = 'silent';
process.env.TRACE_MCP_TELEMETRY = 'off';

async function main(): Promise<void> {
  const options = parseArgs(process.argv.slice(2));
  const fresh = await measureAll();
  const invariantErrors = validateOfflineInvariants(fresh);
  if (invariantErrors.length > 0) {
    process.stderr.write(
      `[oneshot-offline] invariant failures:\n- ${invariantErrors.join('\n- ')}\n`,
    );
    process.exitCode = 1;
    return;
  }
  const thresholds = readThresholds();
  if (options.strictPrompt) thresholds.strictPrompt = true;

  if (options.mode === 'update') {
    writeFileSync(options.results, stringifyBenchmarkJson(fresh));
    process.stdout.write(`[oneshot-offline] updated ${resolve(options.results)}\n`);
  }

  if (options.mode === 'check') {
    let committed: OfflineBenchResult | null = null;
    if (existsSync(options.results)) {
      try {
        committed = JSON.parse(readFileSync(options.results, 'utf8')) as OfflineBenchResult;
      } catch {
        committed = null;
      }
    }
    if (!committed) {
      process.stderr.write(
        `[oneshot-offline] no committed results at ${options.results}; run --update first\n`,
      );
      process.exitCode = 1;
      return;
    }
    const committedInvariantErrors = validateOfflineInvariants(committed);
    if (committedInvariantErrors.length > 0) {
      process.stderr.write(
        `[oneshot-offline] committed results violate invariants:\n- ${committedInvariantErrors.join('\n- ')}\n`,
      );
      process.exitCode = 1;
      return;
    }
    // The prompt-growth limit gates --check only; --update is the explicit
    // re-baseline path for an intended prompt change of any size.
    const thresholdErrors = validateOfflineThresholds(fresh, committed, thresholds);
    if (thresholdErrors.length > 0) {
      process.stderr.write(
        `[oneshot-offline] threshold failures:\n- ${thresholdErrors.join('\n- ')}\n`,
      );
      process.exitCode = 1;
      return;
    }
    const diff = diffOfflineResults(committed, fresh);
    if (diff.behaviorDiffs.length > 0) {
      process.stderr.write(
        `[oneshot-offline] behavior drift vs ${options.results}:\n- ${diff.behaviorDiffs.join('\n- ')}\n`,
      );
      process.exitCode = 1;
      return;
    }
    if (diff.promptDiffs.length > 0) {
      process.stdout.write(
        `[oneshot-offline] prompt envelope changed (tolerated; re-baseline with --update):\n- ${diff.promptDiffs.join('\n- ')}\n`,
      );
      if (thresholds.strictPrompt) {
        process.stderr.write('[oneshot-offline] --strict-prompt: prompt drift is an error\n');
        process.exitCode = 1;
        return;
      }
    }
    process.stdout.write(`[oneshot-offline] OK: behavior matches ${options.results}\n`);
    process.stdout.write(`${renderOfflineMarkdown(fresh)}\n`);
    return;
  }

  if (options.out) {
    writeFileSync(resolve(options.out), stringifyBenchmarkJson(fresh));
    process.stdout.write(`[oneshot-offline] wrote ${resolve(options.out)}\n`);
  }
  if (options.json) process.stdout.write(`${JSON.stringify(fresh, null, 2)}\n`);
  else process.stdout.write(`${renderOfflineMarkdown(fresh)}\n`);
}

main()
  .catch((error) => {
    process.stderr.write(`[oneshot-offline] ${(error as Error).stack ?? String(error)}\n`);
    process.exitCode = 1;
  })
  .finally(() => {
    try {
      rmSync(baseDir, { recursive: true, force: true, maxRetries: 3 });
    } catch {
      // best effort
    }
  });
