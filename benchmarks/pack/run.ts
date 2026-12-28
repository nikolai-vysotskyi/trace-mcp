#!/usr/bin/env tsx
/**
 * Offline deterministic pack / tool token benchmark (no LLM, no network).
 *
 * Spawns the built TypeScript MCP server over stdio on isolated copies of the
 * committed fixtures, then measures:
 *   - get_task_context(mode:"pack") for 15 frozen tasks (EN/RU, hinted/natural,
 *     edit/bugfix/understand/create, default and tight budgets) with exact
 *     o200k token decomposition (raw content, JSON escaping, per-file
 *     metadata, envelope, allowedPaths duplicate), budget utilisation,
 *     truncation share, evidence recall (incl. evidence inside truncated
 *     files), rank-vs-emitted order and determinism/packId stability;
 *   - the same tasks under mode:"context" and output_format:"markdown";
 *   - a pack output_format:"markdown" arm (detected as supported or
 *     unsupported so it works before and after the model-facing text view);
 *   - a per-tool coverage matrix (verify_patch pass/fail, find_usages detail
 *     levels, get_symbol sizes, get_change_impact compact, search
 *     minimal/TOON, get_task_context pack/context/markdown) with measured
 *     raw-read break-even and content/overhead split;
 *   - response-budget auto on/off on heavy tools (separate server arm).
 *
 * Commands:
 *   run                     measure and print the markdown tables
 *   run --out results.json  also write the JSON result
 *   run --update            re-measure and rewrite results.json (re-baseline)
 *   run --check             re-measure and fail on drift or invariant/threshold
 *                           regression vs results.json + thresholds.json
 *   run --json              print JSON to stdout
 *
 * Requires `pnpm run build` (dist/cli.js). Never touches ~/.trace or a live
 * daemon: each arm has an isolated HOME/data dir and blocks the daemon port.
 */
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import os from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { buildArmEnv, createArm, REPO_ROOT, RUST_BINARY } from '../token-economy/lib/fixture.js';
import { McpSession } from '../token-economy/lib/mcp.js';
import { extractSymbolId } from '../token-economy/lib/queries.js';
import { countTokens } from '../token-economy/lib/tokenize.js';
import {
  collectReferencedFiles,
  collectSourceFiles,
  computeBreakEven,
  computeBudgetMetrics,
  computeOverheadSharePct,
  decomposePack,
  measureRawFiles,
  normalizePackDeep,
  normalizeResponseText,
  PACK_ID_PLACEHOLDER,
  packGoldenHash,
  PACK_SCHEMA,
  renderMarkdown,
  round2,
  round4,
  scoreTask,
  summarize,
  summarizePackFiles,
  validateInvariants,
  validateThresholds,
  walkRelative,
  type ArmMeasurement,
  type PackBenchResult,
  type PackObject,
  type PackThresholds,
  type PackTaskResult,
  type RawReadComparison,
  type ToolArmResult,
} from './lib.js';
import { stringifyBenchmarkJson } from '../json-output.js';
import { FIXTURES, PACK_TASKS, type FixtureSpec, type PackTaskSpec } from './tasks.js';

const HERE = dirname(fileURLToPath(import.meta.url));
const DEFAULT_RESULTS = join(HERE, 'results.json');
const THRESHOLDS_PATH = join(HERE, 'thresholds.json');
const CLI_ENTRY = join(REPO_ROOT, 'dist/cli.js');
const LOCAL_ONLY_BLOCKER = join(REPO_ROOT, 'scripts/bench-local-only.mjs');
const LOG_LEVEL = 'debug';
const CANONICAL_TASK = 'change token signing behavior';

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
      this.stderr = `${this.stderr}${chunk.toString('utf8')}`.slice(-40_000);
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
      }, 60_000);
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

function countAllFiles(dir: string): number {
  let count = 0;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) count += countAllFiles(join(dir, entry.name));
    else count += 1;
  }
  return count;
}

interface IsolatedServer {
  root: string;
  client: StdioClient;
  cleanup(): Promise<void>;
}

async function startServer(
  fixture: FixtureSpec,
  probeQuery: string,
  extraEnv: Record<string, string> = {},
): Promise<IsolatedServer> {
  if (!existsSync(CLI_ENTRY)) {
    throw new Error(`Missing ${CLI_ENTRY}. Run: pnpm run build`);
  }
  // The server fits the pack with its real root path; the measured text replaces
  // it with `<ROOT>`. A long random temp path made that difference look like up
  // to 4.4% unused budget, and changed where a tight pack is cut on every run.
  const tmpBase = process.platform === 'win32' ? os.tmpdir() : '/tmp';
  const armDir = join(realpathSync(tmpBase), `pack-bench-${fixture.id}`);
  rmSync(armDir, { recursive: true, force: true });
  mkdirSync(armDir, { recursive: true });
  const root = join(armDir, 'repo');
  const home = join(armDir, 'home');
  cpSync(join(REPO_ROOT, fixture.relDir), root, { recursive: true });
  const env = buildArmEnv(home, {
    TRACE_MCP_LOG_LEVEL: LOG_LEVEL,
    TRACE_MCP_PRESET: 'full',
    TRACE_MCP_ALLOW_TEST_ROOTS: '1',
    TRACE_MCP_TELEMETRY: 'off',
    TRACE_MCP_NO_AUTO_UPDATE: '1',
    TRACE_MCP_DAEMON_PORT: '39999',
    TRACE_MCP_BENCH_BLOCK_PORT: '39999',
    ...extraEnv,
  });
  const child = spawn(process.execPath, ['--import', LOCAL_ONLY_BLOCKER, CLI_ENTRY, 'serve'], {
    cwd: root,
    env,
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  const client = new StdioClient(child);
  const cleanup = async (): Promise<void> => {
    await client.close();
    try {
      rmSync(armDir, { recursive: true, force: true, maxRetries: 3 });
    } catch {
      // leftover temp dir is not worth failing a completed measurement
    }
  };
  try {
    await client.request('initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'pack-bench', version: '1' },
    });
    client.notify('notifications/initialized');
    // Kick the background index like a first real call would.
    await client.callTool('search', { query: probeQuery, limit: 5 });
    const deadline = Date.now() + 45_000;
    while (
      !(
        client.stderrText.includes('"msg":"Indexing pipeline completed"') &&
        client.stderrText.includes('"incremental":false')
      )
    ) {
      if (Date.now() > deadline) {
        throw new Error(`index did not complete in 45s: ${client.stderrText.slice(-800)}`);
      }
      await sleep(50);
    }
    let searchText = '';
    let queryable = false;
    for (let attempt = 0; attempt < 80; attempt += 1) {
      const result = await client.callTool('search', { query: probeQuery, limit: 5 });
      searchText = result.text;
      try {
        const parsed = JSON.parse(result.text) as { items?: unknown[] };
        if (!result.isError && Array.isArray(parsed.items) && parsed.items.length > 0) {
          queryable = true;
          break;
        }
      } catch {
        // keep polling
      }
      await sleep(50);
    }
    if (!queryable) {
      throw new Error(`index never became queryable: ${searchText.slice(0, 300)}`);
    }
    return { root, client, cleanup };
  } catch (error) {
    await cleanup();
    throw error;
  }
}

function parsePack(text: string): PackObject {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error(`pack response is not JSON: ${text.slice(0, 200)}`);
  }
  if (!parsed || typeof parsed !== 'object' || !Array.isArray((parsed as PackObject).files)) {
    throw new Error(`pack response has no files array: ${text.slice(0, 200)}`);
  }
  return parsed as PackObject;
}

async function measureTask(
  client: StdioClient,
  root: string,
  task: PackTaskSpec,
): Promise<PackTaskResult> {
  const args: Record<string, unknown> = {
    task: task.task,
    mode: 'pack',
    token_budget: task.tokenBudget,
    ...(task.files ? { files: task.files } : {}),
  };
  const first = await client.callTool('get_task_context', args);
  if (first.isError) throw new Error(`${task.id}: pack failed: ${first.text.slice(0, 300)}`);
  const pack = parsePack(first.text);
  const normalized = normalizePackDeep(pack, root);
  const decomposition = decomposePack(normalized);
  const firstPackId = pack.packId;

  // Second identical call: same packId + same normalized content hash.
  const second = await client.callTool('get_task_context', args);
  if (second.isError)
    throw new Error(`${task.id}: repeat pack failed: ${second.text.slice(0, 300)}`);
  const pack2 = parsePack(second.text);
  const secondNormalized = normalizePackDeep(pack2, root);
  const secondGoldenHash = packGoldenHash(secondNormalized);

  const files = summarizePackFiles(pack);
  const budget = computeBudgetMetrics(pack, task.tokenBudget, decomposition.totalTokens);
  const metrics = scoreTask(pack, task, normalized, secondGoldenHash, firstPackId);

  // Context and markdown arms for the same task.
  const contextResult = await client.callTool('get_task_context', {
    task: task.task,
    mode: 'context',
    token_budget: 8000,
  });
  const contextText = normalizeResponseText(contextResult.text, root);
  const context: ArmMeasurement = {
    kind: 'context',
    tokens: countTokens(contextText),
    chars: contextText.length,
    bytes: Buffer.byteLength(contextText, 'utf8'),
    ok: !contextResult.isError,
    format: 'json',
    supported: true,
  };

  const contextMdResult = await client.callTool('get_task_context', {
    task: task.task,
    mode: 'context',
    token_budget: 8000,
    output_format: 'markdown',
  });
  const contextMdText = normalizeResponseText(contextMdResult.text, root);
  const contextMarkdown: ArmMeasurement = {
    kind: 'context-markdown',
    tokens: countTokens(contextMdText),
    chars: contextMdText.length,
    bytes: Buffer.byteLength(contextMdText, 'utf8'),
    ok: !contextMdResult.isError,
    format: 'json-markdown-wrapper',
    supported: true,
  };

  const packMdResult = await client.callTool('get_task_context', {
    ...args,
    output_format: 'markdown',
  });
  const packMdText = normalizeResponseText(packMdResult.text, root);
  let packMdSupported = false;
  let packMdFormat = 'text';
  let note: string | undefined;
  try {
    const parsed = JSON.parse(packMdText) as Record<string, unknown>;
    if (parsed && typeof parsed === 'object' && Array.isArray(parsed.files) && 'packId' in parsed) {
      packMdSupported = false;
      packMdFormat = 'json-pack';
      note = 'old shape: output_format ignored for pack (JSON pack returned)';
    } else {
      packMdSupported = true;
      packMdFormat = typeof parsed.format === 'string' ? `json:${parsed.format}` : 'json';
    }
  } catch {
    packMdSupported = true;
    packMdFormat = 'markdown/text';
  }
  const packMarkdown: ArmMeasurement = {
    kind: 'pack-markdown',
    tokens: countTokens(packMdText),
    chars: packMdText.length,
    bytes: Buffer.byteLength(packMdText, 'utf8'),
    ok: !packMdResult.isError,
    format: packMdFormat,
    supported: packMdSupported,
    ...(note ? { note } : {}),
  };

  return {
    id: task.id,
    fixture: task.fixture,
    task: task.task,
    category: task.category,
    language: task.language,
    hint: task.hint,
    tokenBudget: task.tokenBudget,
    budgetBound: task.budgetBound,
    expectedPackMode: task.expectedPackMode,
    actualMode: pack.mode,
    packEstimatedTokens: pack.estimatedTokens,
    responseChars: first.text.length,
    responseBytes: Buffer.byteLength(first.text, 'utf8'),
    files,
    decomposition,
    budget,
    metrics,
    schemaVariant: metrics.schemaVariant,
    arms: { context, contextMarkdown, packMarkdown },
  } as PackTaskResult;
}

// ── per-tool coverage ──────────────────────────────────────────────────────

interface ToolArmSpec {
  id: string;
  tool: string;
  args: Record<string, unknown>;
  /** Embedded source field extractor for content/overhead share. */
  content?: (parsed: unknown) => number | null;
  rawMode: 'referenced' | 'all-source' | 'none' | string[];
  /** Mark unsupported when the response is still a JSON pack (pre text view). */
  requiresTextPack?: boolean;
  /** When set, the response JSON must have `ok === expectOk` or the arm errors. */
  expectOk?: boolean;
  note?: string;
}

function sumPackContent(parsed: unknown): number | null {
  if (!parsed || typeof parsed !== 'object') return null;
  const files = (parsed as { files?: Array<{ content?: unknown }> }).files;
  if (!Array.isArray(files)) return null;
  return files.reduce(
    (sum, file) => sum + (typeof file.content === 'string' ? countTokens(file.content) : 0),
    0,
  );
}

function contentField(field: string): (parsed: unknown) => number | null {
  return (parsed) => {
    if (!parsed || typeof parsed !== 'object') return null;
    const value = (parsed as Record<string, unknown>)[field];
    return typeof value === 'string' ? countTokens(value) : null;
  };
}

function detectTrimmed(parsed: unknown): boolean {
  if (!parsed || typeof parsed !== 'object') return false;
  const obj = parsed as Record<string, unknown>;
  if (obj.truncated_by_budget === true) return true;
  const warnings = obj._warnings;
  if (Array.isArray(warnings)) {
    return warnings.some((w) => typeof w === 'string' && /budget|trimmed|truncat/i.test(w));
  }
  return false;
}

function normalizeRecordedArgs(args: Record<string, unknown>): Record<string, unknown> {
  const normalize = (value: unknown): unknown => {
    if (typeof value === 'string') {
      return /^[0-9a-f]{16}$/.test(value) ? PACK_ID_PLACEHOLDER : value;
    }
    if (Array.isArray(value)) return value.map(normalize);
    if (value && typeof value === 'object') {
      return Object.fromEntries(
        Object.entries(value as Record<string, unknown>).map(([key, child]) => [
          key,
          normalize(child),
        ]),
      );
    }
    return value;
  };
  return normalize(args) as Record<string, unknown>;
}

function looksLikeJsonPack(text: string): boolean {
  try {
    const parsed = JSON.parse(text) as Record<string, unknown>;
    return (
      !!parsed &&
      typeof parsed === 'object' &&
      Array.isArray(parsed.files) &&
      typeof parsed.packId === 'string'
    );
  } catch {
    return false;
  }
}

async function callArm(
  client: StdioClient,
  root: string,
  knownFiles: Set<string>,
  allSource: string[],
  spec: ToolArmSpec,
): Promise<ToolArmResult> {
  const result = await client.callTool(spec.tool, spec.args);
  const text = normalizeResponseText(result.text, root);
  let parsed: unknown = null;
  try {
    parsed = JSON.parse(text);
  } catch {
    parsed = null;
  }
  let status: ToolArmResult['status'] = result.isError ? 'error' : 'ok';
  let note = spec.note;
  if (spec.requiresTextPack && looksLikeJsonPack(text)) {
    status = 'unsupported';
    note = note ?? 'old shape: output_format ignored for pack (JSON pack returned)';
  }
  if (
    spec.expectOk !== undefined &&
    parsed &&
    typeof parsed === 'object' &&
    (parsed as Record<string, unknown>).ok !== spec.expectOk
  ) {
    status = 'error';
    note = `expected verify ok=${spec.expectOk}, got ${String((parsed as Record<string, unknown>).ok)}`;
  }
  const tokens = countTokens(text);
  const contentTokens = spec.content ? spec.content(parsed) : null;
  let rawFiles: string[] = [];
  if (Array.isArray(spec.rawMode)) rawFiles = spec.rawMode;
  else if (spec.rawMode === 'all-source') rawFiles = allSource;
  else if (spec.rawMode === 'referenced') {
    rawFiles = parsed
      ? collectReferencedFiles(parsed, knownFiles)
      : [...knownFiles].filter((file) => text.includes(file)).sort();
  }
  const rawBaseline =
    rawFiles.length > 0
      ? (() => {
          const measured = measureRawFiles(root, rawFiles);
          return { files: measured.files, tokens: measured.tokens };
        })()
      : null;
  const tool: ToolArmResult = {
    id: spec.id,
    tool: spec.tool,
    label: spec.id,
    args: normalizeRecordedArgs(spec.args),
    status,
    tokens,
    chars: text.length,
    bytes: Buffer.byteLength(text, 'utf8'),
    contentTokens,
    overheadSharePct:
      contentTokens === null ? null : computeOverheadSharePct(tokens, contentTokens),
    rawBaseline,
    breakEven: rawBaseline ? computeBreakEven(tokens, rawBaseline.tokens) : null,
    trimmed: detectTrimmed(parsed),
  };
  if (note) tool.note = note;
  if (status === 'error') tool.note = `${note ?? ''} ${text.slice(0, 160)}`.trim();
  return tool;
}

async function measureTools(
  client: StdioClient,
  root: string,
  fixture: FixtureSpec,
): Promise<ToolArmResult[]> {
  const knownFiles = new Set(walkRelative(root));
  const allSource = collectSourceFiles(root, fixture.sourceExtensions);
  const rows: ToolArmResult[] = [];

  // Resolve symbol ids via probes (not recorded).
  const signText = (await client.callTool('search', { query: 'signToken', limit: 5 })).text;
  const signId = extractSymbolId(signText);
  if (!signId) throw new Error('could not resolve signToken symbol id');
  const formatText = (await client.callTool('search', { query: 'formatEmail', limit: 5 })).text;
  const formatId = extractSymbolId(formatText);
  if (!formatId) throw new Error('could not resolve formatEmail symbol id');
  const authText = (await client.callTool('search', { query: 'AuthService', limit: 5 })).text;
  const authId = extractSymbolId(authText);
  if (!authId) throw new Error('could not resolve AuthService symbol id');

  const specs: ToolArmSpec[] = [
    {
      id: 'get_task_context:pack',
      tool: 'get_task_context',
      args: { task: 'change token signing behavior', mode: 'pack', token_budget: 16000 },
      content: sumPackContent,
      rawMode: 'all-source',
    },
    {
      id: 'get_task_context:create',
      tool: 'get_task_context',
      args: {
        task: 'create a landing page for a todo app',
        mode: 'pack',
        token_budget: 3000,
        files: ['index.html', 'style.css', 'app.js'],
      },
      content: sumPackContent,
      rawMode: 'none',
      note: 'create pack (new files, no raw-read baseline)',
    },
    {
      id: 'get_task_context:context',
      tool: 'get_task_context',
      args: { task: 'change token signing behavior', mode: 'context', token_budget: 8000 },
      rawMode: 'all-source',
    },
    {
      id: 'get_task_context:context-markdown',
      tool: 'get_task_context',
      args: {
        task: 'change token signing behavior',
        mode: 'context',
        token_budget: 8000,
        output_format: 'markdown',
      },
      rawMode: 'all-source',
    },
    {
      id: 'get_task_context:pack-markdown',
      tool: 'get_task_context',
      args: {
        task: 'change token signing behavior',
        mode: 'pack',
        token_budget: 16000,
        output_format: 'markdown',
      },
      content: sumPackContent,
      rawMode: 'all-source',
      requiresTextPack: true,
    },
  ];

  // verify_patch pass/fail needs a persisted pack id from an edit-mode pack.
  // Use a .js file so the auto `node --check` syntax check runs (a .ts edit has
  // no built-in syntax check and verify_patch returns `no_checks`).
  const verifyPackResp = await client.callTool('get_task_context', {
    task: 'fix the bug in src/utils/math.js',
    mode: 'pack',
    token_budget: 16000,
  });
  if (verifyPackResp.isError) throw new Error('verify_patch pack creation failed');
  const verifyPackId = parsePack(verifyPackResp.text).packId;
  specs.push(
    {
      id: 'verify_patch:pass',
      tool: 'verify_patch',
      args: {
        pack_id: verifyPackId,
        apply_on_pass: false,
        patch: {
          edits: [
            {
              file: 'src/utils/math.js',
              old: 'export function add(a, b) {\n  return a + b;',
              new: 'export function add(a, b) {\n  // verified\n  return a + b;',
            },
          ],
        },
      },
      rawMode: ['src/utils/math.js'],
      expectOk: true,
    },
    {
      id: 'verify_patch:fail',
      tool: 'verify_patch',
      args: {
        pack_id: verifyPackId,
        apply_on_pass: false,
        patch: { edits: [{ file: 'src/utils/math.js', old: 'NOT_PRESENT_IN_FILE', new: 'x' }] },
      },
      rawMode: ['src/utils/math.js'],
      expectOk: false,
    },
  );

  for (const detail of [undefined, 'minimal', 'full'] as const) {
    specs.push({
      id: `find_usages:${detail ?? 'default'}`,
      tool: 'find_usages',
      args: { symbol_id: signId, ...(detail ? { detail_level: detail } : {}) },
      rawMode: 'referenced',
    });
  }
  specs.push(
    {
      id: 'get_symbol:small',
      tool: 'get_symbol',
      args: { symbol_id: formatId },
      content: (parsed) => contentField('source')(parsed),
      rawMode: [formatId.split('::')[0] ?? 'src/utils/format.ts'],
    },
    {
      id: 'get_symbol:large',
      tool: 'get_symbol',
      args: { symbol_id: authId },
      content: (parsed) => contentField('source')(parsed),
      rawMode: [authId.split('::')[0] ?? 'src/auth.ts'],
    },
    {
      id: 'get_outline:auth',
      tool: 'get_outline',
      args: { path: 'src/auth.ts' },
      rawMode: ['src/auth.ts'],
    },
    {
      id: 'get_change_impact:default',
      tool: 'get_change_impact',
      args: { file_path: 'src/token.ts' },
      rawMode: 'referenced',
    },
    {
      id: 'get_change_impact:compact',
      tool: 'get_change_impact',
      args: { file_path: 'src/token.ts', compact: true },
      rawMode: 'referenced',
    },
    {
      id: 'search:default',
      tool: 'search',
      args: { query: 'signToken' },
      rawMode: 'referenced',
    },
    {
      id: 'search:minimal',
      tool: 'search',
      args: { query: 'signToken', detail_level: 'minimal' },
      rawMode: 'referenced',
    },
    {
      id: 'search:toon',
      tool: 'search',
      args: { query: 'signToken', output_format: 'toon' },
      rawMode: 'referenced',
    },
    {
      id: 'get_untested_symbols',
      tool: 'get_untested_symbols',
      args: {},
      rawMode: 'referenced',
    },
    {
      id: 'get_dead_code',
      tool: 'get_dead_code',
      args: {},
      rawMode: 'referenced',
    },
  );

  for (const spec of specs) {
    rows.push(await callArm(client, root, knownFiles, allSource, spec));
  }
  return rows;
}

async function measureAutoBudgetTools(
  client: StdioClient,
  root: string,
  fixture: FixtureSpec,
): Promise<ToolArmResult[]> {
  const knownFiles = new Set(walkRelative(root));
  const allSource = collectSourceFiles(root, fixture.sourceExtensions);
  const signText = (await client.callTool('search', { query: 'signToken', limit: 5 })).text;
  const signId = extractSymbolId(signText);
  if (!signId) throw new Error('could not resolve signToken symbol id');
  const specs: ToolArmSpec[] = [
    {
      id: 'budget-auto:get_untested_symbols',
      tool: 'get_untested_symbols',
      args: {},
      rawMode: 'referenced',
    },
    {
      id: 'budget-auto:get_dead_code',
      tool: 'get_dead_code',
      args: {},
      rawMode: 'referenced',
    },
    {
      id: 'budget-auto:get_change_impact',
      tool: 'get_change_impact',
      args: { file_path: 'src/token.ts' },
      rawMode: 'referenced',
    },
    {
      id: 'budget-auto:find_usages',
      tool: 'find_usages',
      args: { symbol_id: signId },
      rawMode: 'referenced',
    },
  ];
  const rows: ToolArmResult[] = [];
  for (const spec of specs) rows.push(await callArm(client, root, knownFiles, allSource, spec));
  return rows;
}

// ── orchestration ──────────────────────────────────────────────────────────

const RAW_TASK_FILES = [
  'src/api/routes.ts',
  'src/auth.ts',
  'src/token.ts',
  'src/utils/format.ts',
  'tests/auth.test.ts',
];

async function measureRustParity(
  tsHash: string | null,
  canonicalTask: string,
): Promise<PackBenchResult['rustParity']> {
  if (!tsHash) {
    return {
      available: false,
      match: null,
      tsHash: null,
      rustHash: null,
      note: 'TS canonical pack hash was not measured',
    };
  }
  if (!existsSync(RUST_BINARY)) {
    return {
      available: false,
      match: null,
      tsHash,
      rustHash: null,
      note: 'Rust binary not built (rust/target/debug/trace); build with: cd rust && cargo build -p trace-cli',
    };
  }
  const arm = createArm({ engine: 'rust' });
  let session: McpSession | null = null;
  try {
    session = McpSession.start({ engine: 'rust', arm, preset: 'full', clientName: 'pack-bench' });
    await session.initialize('pack-bench');
    const response = await session.callTool('get_task_context', {
      task: canonicalTask,
      mode: 'pack',
      token_budget: 16000,
    });
    if (response.isError) throw new Error(response.text.slice(0, 200));
    const pack = parsePack(response.text);
    const normalized = normalizePackDeep(pack, arm.root);
    const rustHash = packGoldenHash(normalized);
    return {
      available: true,
      match: rustHash === tsHash,
      tsHash,
      rustHash,
      note:
        rustHash === tsHash
          ? 'Rust and TS servers return the same normalized pack JSON for the canonical task'
          : 'Rust and TS packs differ for the canonical task; see hashes',
    };
  } catch (error) {
    return {
      available: true,
      match: false,
      tsHash,
      rustHash: null,
      note: `Rust parity run failed: ${(error as Error).message}`,
    };
  } finally {
    if (session) await session.close();
    arm.cleanup();
  }
}

function buildRawReads(root: string, sourceFiles: string[], packTokens: number): RawReadComparison {
  const rawTask = measureRawFiles(root, RAW_TASK_FILES);
  const rawAll = measureRawFiles(root, sourceFiles);
  return {
    task: 'change token signing behavior',
    budget: 16000,
    packTokens,
    rawTaskFiles: { files: rawTask.files, tokens: rawTask.tokens },
    rawAllSource: { files: rawAll.files.length, tokens: rawAll.tokens },
    savedVsTaskPct:
      rawTask.tokens === 0 ? null : round2(((rawTask.tokens - packTokens) / rawTask.tokens) * 100),
    savedVsAllSourcePct:
      rawAll.tokens === 0 ? null : round2(((rawAll.tokens - packTokens) / rawAll.tokens) * 100),
  };
}

async function measureAll(): Promise<PackBenchResult> {
  const fixturesSummary: PackBenchResult['fixtures'] = [];
  const tasks: PackTaskResult[] = [];
  const tools: ToolArmResult[] = [];
  let rawReads: RawReadComparison | null = null;
  let tsCanonicalHash: string | null = null;

  for (const fixture of FIXTURES) {
    const probeQuery = fixture.id === 'sample-repo' ? 'signToken' : 'TicketController';
    const server = await startServer(fixture, probeQuery);
    try {
      const fixtureTasks = PACK_TASKS.filter((task) => task.fixture === fixture.id);
      for (const task of fixtureTasks) {
        tasks.push(await measureTask(server.client, server.root, task));
      }
      const sourceFiles = collectSourceFiles(server.root, fixture.sourceExtensions);
      const rawAll = measureRawFiles(server.root, sourceFiles);
      fixturesSummary.push({
        id: fixture.id,
        relDir: fixture.relDir,
        files: countAllFiles(server.root),
        sourceFiles: sourceFiles.length,
        sourceTokens: rawAll.tokens,
      });
      if (fixture.id === 'sample-repo') {
        const toolRows = await measureTools(server.client, server.root, fixture);
        tools.push(...toolRows);
        const packArm = toolRows.find((row) => row.id === 'get_task_context:pack');
        rawReads = buildRawReads(server.root, sourceFiles, packArm?.tokens ?? 0);
        const canonical = await server.client.callTool('get_task_context', {
          task: CANONICAL_TASK,
          mode: 'pack',
          token_budget: 16000,
        });
        if (!canonical.isError) {
          const canonicalPack = parsePack(canonical.text);
          tsCanonicalHash = packGoldenHash(normalizePackDeep(canonicalPack, server.root));
        }
      }
    } finally {
      await server.cleanup();
    }
  }

  // Response-budget auto arm on a fresh server with the env var set.
  const sampleFixture = FIXTURES.find((fixture) => fixture.id === 'sample-repo');
  if (!sampleFixture) throw new Error('sample-repo fixture missing');
  const autoServer = await startServer(sampleFixture, 'signToken', {
    TRACE_MCP_RESPONSE_TOKEN_BUDGET: 'auto',
  });
  try {
    tools.push(
      ...(await measureAutoBudgetTools(autoServer.client, autoServer.root, sampleFixture)),
    );
  } finally {
    await autoServer.cleanup();
  }

  if (!rawReads) throw new Error('raw-read comparison was not measured');
  const rustParity = await measureRustParity(tsCanonicalHash, CANONICAL_TASK);
  const result: PackBenchResult = {
    schema: PACK_SCHEMA,
    measuredAt: '2026-12-25',
    tokenizer: 'gpt-tokenizer/o200k_base',
    normalization:
      'temp fixture root replaced with <ROOT>; packId replaced with 0000000000000000; all token counts are exact o200k on normalized text',
    fixtures: fixturesSummary,
    rustParity,
    tasks,
    tools,
    rawReads,
    summary: {
      taskCount: 0,
      fixtureCount: 0,
      budgetBoundTasks: 0,
      maxBudgetBoundUnusedPct: 0,
      maxExactOverBudgetTokens: 0,
      maxExactOverBudgetPct: 0,
      truncatedTaskCount: 0,
      truncatedFileCount: 0,
      evidenceTotal: 0,
      evidenceFound: 0,
      evidenceRecall: null,
      truncatedEvidenceTotal: 0,
      truncatedEvidenceFound: 0,
      truncatedEvidenceRecall: null,
      rankOrderSupported: false,
      schemaVariants: [],
      packMarkdownSupported: false,
    },
  };
  result.summary = summarize(result);
  return result;
}

function parseArgs(argv: string[]): {
  mode: 'run' | 'check' | 'update';
  json: boolean;
  out?: string;
  results: string;
} {
  const options = {
    mode: 'run' as 'run' | 'check' | 'update',
    json: false,
    out: undefined as string | undefined,
    results: DEFAULT_RESULTS,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--check') options.mode = 'check';
    else if (arg === '--update') options.mode = 'update';
    else if (arg === '--json') options.json = true;
    else if (arg === '--out') options.out = argv[++i];
    else if (arg === '--results') options.results = argv[++i];
    else if (arg === '--help' || arg === '-h') {
      process.stdout.write(
        'Usage: tsx benchmarks/pack/run.ts [--check|--update] [--out results.json] [--json]\n',
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

function diffResults(committed: PackBenchResult, fresh: PackBenchResult): string[] {
  const diffs: string[] = [];
  const compare = (label: string, a: unknown, b: unknown, limit = 12): void => {
    const left = JSON.stringify(a);
    const right = JSON.stringify(b);
    if (left !== right) {
      diffs.push(
        `${label}: committed ${String(left).slice(0, 160)}${String(left).length > 160 ? '…' : ''} vs fresh ${String(right).slice(0, 160)}${String(right).length > 160 ? '…' : ''}`,
      );
      void limit;
    }
  };
  compare('tasks.length', committed.tasks.length, fresh.tasks.length);
  for (const freshTask of fresh.tasks) {
    const old = committed.tasks.find((task) => task.id === freshTask.id);
    if (!old) {
      diffs.push(`task ${freshTask.id}: missing in committed results`);
      continue;
    }
    compare(`${freshTask.id}.goldenHash`, old.metrics.goldenHash, freshTask.metrics.goldenHash);
    compare(`${freshTask.id}.budget`, old.budget, freshTask.budget);
    compare(`${freshTask.id}.decomposition`, old.decomposition, freshTask.decomposition);
    compare(`${freshTask.id}.metrics`, old.metrics, freshTask.metrics);
    compare(`${freshTask.id}.arms`, old.arms, freshTask.arms);
    compare(`${freshTask.id}.files`, old.files, freshTask.files);
  }
  compare('tools', committed.tools, fresh.tools);
  compare('rawReads', committed.rawReads, fresh.rawReads);
  compare('summary', committed.summary, fresh.summary);
  return diffs;
}

function readThresholds(): PackThresholds {
  return JSON.parse(readFileSync(THRESHOLDS_PATH, 'utf8')) as PackThresholds;
}

async function main(): Promise<void> {
  const options = parseArgs(process.argv.slice(2));
  const fresh = await measureAll();
  const invariantErrors = validateInvariants(fresh);
  if (invariantErrors.length > 0) {
    process.stderr.write(`[pack-bench] invariant failures:\n- ${invariantErrors.join('\n- ')}\n`);
    process.exit(1);
  }
  const thresholds = readThresholds();
  const thresholdErrors = validateThresholds(fresh, thresholds);
  if (thresholdErrors.length > 0) {
    process.stderr.write(`[pack-bench] threshold failures:\n- ${thresholdErrors.join('\n- ')}\n`);
    process.exit(1);
  }

  if (options.mode === 'update') {
    const serialized = stringifyBenchmarkJson(fresh);
    writeFileSync(options.results, serialized);
    process.stdout.write(`[pack-bench] updated ${resolve(options.results)}\n`);
  }

  if (options.mode === 'check') {
    const committed = JSON.parse(readFileSync(options.results, 'utf8')) as PackBenchResult;
    const committedInvariants = validateInvariants(committed);
    if (committedInvariants.length > 0) {
      process.stderr.write(
        `[pack-bench] committed results violate invariants:\n- ${committedInvariants.join('\n- ')}\n`,
      );
      process.exit(1);
    }
    const committedThresholdErrors = validateThresholds(committed, thresholds);
    if (committedThresholdErrors.length > 0) {
      process.stderr.write(
        `[pack-bench] committed results violate thresholds:\n- ${committedThresholdErrors.join('\n- ')}\n`,
      );
      process.exit(1);
    }
    const diffs = diffResults(committed, fresh);
    if (diffs.length > 0) {
      process.stderr.write(
        `[pack-bench] fresh measurement drifted from ${options.results}:\n- ${diffs.join('\n- ')}\n` +
          '\nIf this is an intended shape/prompt change, re-baseline with: pnpm exec tsx benchmarks/pack/run.ts --update\n',
      );
      process.exit(1);
    }
    process.stdout.write(`[pack-bench] OK: fresh measurement matches ${options.results}\n`);
    process.stdout.write(`${renderMarkdown(fresh)}\n`);
    return;
  }

  if (options.out) {
    writeFileSync(resolve(options.out), stringifyBenchmarkJson(fresh));
    process.stdout.write(`[pack-bench] wrote ${resolve(options.out)}\n`);
  }
  if (options.json) process.stdout.write(`${JSON.stringify(fresh, null, 2)}\n`);
  else process.stdout.write(`${renderMarkdown(fresh)}\n`);
}

main().catch((error) => {
  process.stderr.write(`[pack-bench] ${(error as Error).stack ?? String(error)}\n`);
  process.exit(1);
});
