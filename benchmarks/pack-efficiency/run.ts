#!/usr/bin/env tsx
/**
 * Deterministic pack-vs-raw-reads token benchmark (no LLM).
 *
 * Starts the built TypeScript MCP server over stdio on an isolated copy of the
 * committed token-economy fixture, asks `get_task_context(mode:"pack")` for a
 * representative task, and compares the tokens of the returned pack against
 * reading the fixture's source files raw. Both token counts come from the
 * repo's own estimators in `src/utils/token-counter.ts`.
 *
 * Commands:
 *   run   [--out results.json] [--json]   measure and print a markdown table
 *   --check [--results results.json]       re-measure and fail on any drift or
 *                                          methodology invariant violation
 *
 * Requires `pnpm run build` (dist/cli.js). Runs in ~2-3 s on the 46-file fixture.
 */
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { estimateTokens, estimateTokensAccurate } from '../../src/utils/token-counter.js';
import { createArm, REPO_ROOT } from '../token-economy/lib/fixture.js';
import {
  collectSourceFiles,
  computeRatio,
  FIXTURE_REL,
  measureFileSet,
  normalizePackText,
  PACK_REQUIRED_FILES,
  PACK_TOKEN_BUDGET,
  type PackEfficiencyResult,
  RAW_TASK_FILES,
  renderMarkdown,
  TASK,
  validateInvariants,
} from './lib.js';

const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_RESULTS = join(HERE, 'results.json');
const CLI_ENTRY = join(REPO_ROOT, 'dist/cli.js');
const LOCAL_ONLY_BLOCKER = join(REPO_ROOT, 'scripts/bench-local-only.mjs');

interface JsonRpcResponse {
  id?: number;
  result?: { content?: Array<{ type?: string; text?: string }>; isError?: boolean };
  error?: { code?: number; message?: string };
}

class StdioClient {
  private buffer = '';
  private stderr = '';
  private nextId = 0;
  private readonly pending = new Map<
    number,
    { resolve: (value: unknown) => void; reject: (error: Error) => void; timer: NodeJS.Timeout }
  >();

  constructor(private readonly child: ChildProcessWithoutNullStreams) {
    child.stderr.on('data', (chunk: Buffer) => {
      this.stderr = `${this.stderr}${chunk.toString('utf8')}`.slice(-8000);
    });
    child.stdout.on('data', (chunk: Buffer) => {
      this.buffer += chunk.toString('utf8');
      let newline = this.buffer.indexOf('\n');
      while (newline >= 0) {
        const line = this.buffer.slice(0, newline).trim();
        this.buffer = this.buffer.slice(newline + 1);
        newline = this.buffer.indexOf('\n');
        if (!line) continue;
        let message: JsonRpcResponse;
        try {
          message = JSON.parse(line) as JsonRpcResponse;
        } catch {
          continue;
        }
        if (typeof message.id !== 'number') continue;
        const entry = this.pending.get(message.id);
        if (!entry) continue;
        this.pending.delete(message.id);
        clearTimeout(entry.timer);
        if (message.error) {
          entry.reject(new Error(`JSON-RPC error: ${JSON.stringify(message.error)}`));
        } else {
          entry.resolve(message.result);
        }
      }
    });
    child.on('error', (error) => this.failAll(error));
    child.on('exit', (code, signal) => {
      this.failAll(
        new Error(`server exited (code=${code}, signal=${signal}): ${this.stderr.slice(-500)}`),
      );
    });
  }

  get stderrText(): string {
    return this.stderr;
  }

  private failAll(error: Error): void {
    for (const entry of this.pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(error);
    }
    this.pending.clear();
  }

  request(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
    const id = ++this.nextId;
    return new Promise<unknown>((resolvePromise, rejectPromise) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        rejectPromise(new Error(`timeout waiting for ${method}: ${this.stderr.slice(-300)}`));
      }, 15_000);
      this.pending.set(id, { resolve: resolvePromise, reject: rejectPromise, timer });
      this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
    });
  }

  notify(method: string, params: Record<string, unknown> = {}): void {
    this.child.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', method, params })}\n`);
  }

  async callTool(
    name: string,
    args: Record<string, unknown>,
  ): Promise<{ text: string; isError: boolean }> {
    const result = (await this.request('tools/call', { name, arguments: args })) as {
      content?: Array<{ type?: string; text?: string }>;
      isError?: boolean;
    } | null;
    return {
      text: (result?.content ?? [])
        .map((item) => (typeof item?.text === 'string' ? item.text : ''))
        .join(''),
      isError: result?.isError === true,
    };
  }

  async close(): Promise<void> {
    this.failAll(new Error('client closed'));
    await new Promise<void>((resolvePromise) => {
      if (this.child.exitCode !== null || this.child.signalCode !== null) {
        resolvePromise();
        return;
      }
      const timer = setTimeout(() => {
        try {
          this.child.kill('SIGKILL');
        } catch {
          // already exited
        }
        resolvePromise();
      }, 1500);
      this.child.once('exit', () => {
        clearTimeout(timer);
        resolvePromise();
      });
      try {
        this.child.stdin.end();
        this.child.kill('SIGTERM');
      } catch {
        clearTimeout(timer);
        resolvePromise();
      }
    });
  }
}

const sleep = (ms: number) => new Promise((resolvePromise) => setTimeout(resolvePromise, ms));

async function measurePack(): Promise<PackEfficiencyResult> {
  if (!existsSync(CLI_ENTRY)) {
    throw new Error(`Missing ${CLI_ENTRY}. Run: pnpm run build`);
  }
  const arm = createArm({
    engine: 'ts',
    env: {
      TRACE_MCP_LOG_LEVEL: 'info',
      TRACE_MCP_PRESET: 'full',
      TRACE_MCP_ALLOW_TEST_ROOTS: '1',
      TRACE_MCP_TELEMETRY: 'off',
      TRACE_MCP_NO_AUTO_UPDATE: '1',
      TRACE_MCP_DAEMON_PORT: '39999',
      TRACE_MCP_BENCH_BLOCK_PORT: '39999',
    },
  });
  const child = spawn(process.execPath, ['--import', LOCAL_ONLY_BLOCKER, CLI_ENTRY, 'serve'], {
    cwd: arm.root,
    env: arm.env,
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const client = new StdioClient(child);
  try {
    await client.request('initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'pack-efficiency-bench', version: '1' },
    });
    client.notify('notifications/initialized');

    // The TS server indexes the fixture in the background on first use.
    await client.callTool('search', { query: 'signToken', limit: 5 });
    const deadline = Date.now() + 20_000;
    while (
      !(
        client.stderrText.includes('"msg":"Indexing pipeline completed"') &&
        client.stderrText.includes('"incremental":false')
      )
    ) {
      if (Date.now() > deadline) {
        throw new Error(`index did not complete in 20s: ${client.stderrText.slice(-500)}`);
      }
      await sleep(50);
    }
    let searchText = '';
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const result = await client.callTool('search', { query: 'signToken', limit: 5 });
      searchText = result.text;
      const parsed = JSON.parse(result.text) as { items?: unknown[] };
      if (!result.isError && Array.isArray(parsed.items) && parsed.items.length > 0) break;
      await sleep(50);
    }
    const parsedSearch = JSON.parse(searchText) as { items?: unknown[] };
    if (!Array.isArray(parsedSearch.items) || parsedSearch.items.length === 0) {
      throw new Error(`index never became queryable: ${searchText.slice(0, 300)}`);
    }

    const response = await client.callTool('get_task_context', {
      task: TASK,
      mode: 'pack',
      token_budget: PACK_TOKEN_BUDGET,
    });
    if (response.isError)
      throw new Error(`get_task_context failed: ${response.text.slice(0, 300)}`);
    const pack = JSON.parse(response.text) as {
      mode: string;
      tokenBudget: number;
      estimatedTokens: number;
      checks: unknown[];
      files: Array<{ path: string; status: string; content: string; truncated?: boolean }>;
    };
    const normalized = normalizePackText(response.text, arm.root);
    const rawTask = measureFileSet(arm.root, RAW_TASK_FILES);
    const rawSourceFiles = collectSourceFiles(arm.root);
    const rawSource = measureFileSet(arm.root, rawSourceFiles);

    const packFiles = pack.files.map((file) => ({
      path: file.path.replaceAll('\\', '/'),
      status: file.status,
      truncated: file.truncated === true,
      contentChars: file.content.length,
    }));
    const packMeasurement = {
      fileCount: packFiles.length,
      fullFileCount: packFiles.filter((file) => !file.truncated).length,
      truncatedFileCount: packFiles.filter((file) => file.truncated).length,
      files: packFiles,
      responseChars: normalized.length,
      responseBytes: Buffer.byteLength(normalized, 'utf8'),
      estimateTokens: estimateTokens(normalized),
      estimateTokensAccurate: estimateTokensAccurate(normalized),
      reportedEstimatedTokens: pack.estimatedTokens,
      tokenBudget: pack.tokenBudget,
      mode: pack.mode,
      checkCount: pack.checks.length,
    };
    const required = new Set(PACK_REQUIRED_FILES);
    const hasRequired = [...required].every((path) => packFiles.some((file) => file.path === path));
    const result: PackEfficiencyResult = {
      schema: 'pack-efficiency-bench/v1',
      measuredAt: '2026-12-25',
      fixture: FIXTURE_REL,
      fixtureSourceFiles: rawSource.fileCount,
      task: TASK,
      tool: 'get_task_context',
      mode: 'pack',
      tokenBudget: PACK_TOKEN_BUDGET,
      estimator: {
        source: 'src/utils/token-counter.ts',
        primary: 'estimateTokens',
        secondary: 'estimateTokensAccurate',
      },
      normalization:
        'pack response root replaced with <ROOT>; packId replaced with 0000000000000000 (same lengths class as the wire values); raw reads have no paths normalized',
      pack: packMeasurement,
      rawTaskReads: rawTask,
      rawSourceReads: rawSource,
      ratios: {
        estimateTokens: {
          packVsRawSource: computeRatio(rawSource.estimateTokens, packMeasurement.estimateTokens),
          packVsRawTask: computeRatio(rawTask.estimateTokens, packMeasurement.estimateTokens),
        },
        estimateTokensAccurate: {
          packVsRawSource: computeRatio(
            rawSource.estimateTokensAccurate,
            packMeasurement.estimateTokensAccurate,
          ),
          packVsRawTask: computeRatio(
            rawTask.estimateTokensAccurate,
            packMeasurement.estimateTokensAccurate,
          ),
        },
      },
      checks: {
        packWithinBudget: packMeasurement.reportedEstimatedTokens <= PACK_TOKEN_BUDGET,
        packContainsRequiredFiles: hasRequired,
        packIsUnderstandMode: packMeasurement.mode === 'understand',
        packSmallerThanRawSource: packMeasurement.estimateTokens < rawSource.estimateTokens,
      },
    };
    const errors = validateInvariants(result);
    if (errors.length > 0) throw new Error(`invariant failed: ${errors.join('; ')}`);
    return result;
  } finally {
    await client.close();
    arm.cleanup();
  }
}

function parseArgs(argv: string[]): {
  check: boolean;
  json: boolean;
  out?: string;
  results: string;
} {
  const options = {
    check: false,
    json: false,
    out: undefined as string | undefined,
    results: DEFAULT_RESULTS,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--check') options.check = true;
    else if (arg === '--json') options.json = true;
    else if (arg === '--out') options.out = argv[++i];
    else if (arg === '--results') options.results = argv[++i];
    else if (arg === '--help' || arg === '-h') {
      process.stdout.write(
        'Usage: tsx benchmarks/pack-efficiency/run.ts [--check] [--out results.json] [--json]\n',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

async function main(): Promise<void> {
  const options = parseArgs(process.argv.slice(2));
  const fresh = await measurePack();
  if (options.check) {
    const committed = JSON.parse(readFileSync(options.results, 'utf8')) as PackEfficiencyResult;
    const freshText = JSON.stringify(fresh);
    const committedText = JSON.stringify(committed);
    if (freshText !== committedText) {
      process.stderr.write(`[pack-efficiency] results drift detected vs ${options.results}\n`);
      process.stderr.write(
        `fresh:     ${freshText.slice(0, 400)}\ncommitted: ${committedText.slice(0, 400)}\n`,
      );
      process.exit(1);
    }
    const errors = validateInvariants(committed);
    if (errors.length > 0) {
      process.stderr.write(`[pack-efficiency] invariant failures: ${errors.join('; ')}\n`);
      process.exit(1);
    }
    process.stdout.write(`[pack-efficiency] OK: fresh measurement matches ${options.results}\n`);
    process.stdout.write(`${renderMarkdown(fresh)}\n`);
    return;
  }
  if (options.out) {
    writeFileSync(resolve(options.out), `${JSON.stringify(fresh, null, 2)}\n`);
    process.stdout.write(`[pack-efficiency] wrote ${resolve(options.out)}\n`);
  }
  if (options.json) process.stdout.write(`${JSON.stringify(fresh, null, 2)}\n`);
  else process.stdout.write(`${renderMarkdown(fresh)}\n`);
}

main().catch((error) => {
  process.stderr.write(`[pack-efficiency] ${(error as Error).stack ?? String(error)}\n`);
  process.exit(1);
});
