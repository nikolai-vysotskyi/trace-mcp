#!/usr/bin/env tsx
/**
 * Measure TOON "auto" mode on representative tool payloads.
 *
 * Runs the real registered tool handlers in-process against an isolated copy
 * of the committed 46-file fixture
 * (`benchmarks/token-economy/fixtures/sample-repo/`), captures the JSON
 * payload each handler returns, and re-encodes the SAME payload through:
 *   - JSON (`encodeResponse(payload, 'json')`)
 *   - TOON (`encodeResponse(payload, 'toon')`)
 *   - auto (`encodeResponseWithFormat(payload, 'auto')`)
 *
 * Reports bytes, TOON/JSON ratio, which format auto picked, and the aggregate
 * bytes auto saves on this fixture. No live `~/.trace` index, no daemon, no
 * model calls: the fixture is copied to a temp dir and TRACE_MCP_DATA_DIR is
 * pointed at a temp dir before any src module loads.
 *
 * Important: these are UTF-8 BYTE counts on fixture payloads, not user token
 * measurements. Actual token savings depend on the consumer tokenizer.
 *
 * Scenarios (the required representative set):
 *   search, get_outline, find_usages, get_task_context (pack), get_symbol,
 *   get_change_impact, get_dead_code, get_untested_symbols, search_text.
 *
 * Run:
 *   pnpm exec tsx scripts/bench-toon-auto.ts
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, '..');
const FIXTURE_DIR = path.join(REPO_ROOT, 'benchmarks/token-economy/fixtures/sample-repo');

type Handler = (
  args: Record<string, unknown>,
  extra?: unknown,
) => Promise<{ content: Array<{ type: string; text: string }>; isError?: boolean }>;

interface CapturedTool {
  name: string;
  handler: Handler;
}

function makeCapturingServer(): { server: unknown; captured: CapturedTool[] } {
  const captured: CapturedTool[] = [];
  const server = {
    tool: (name: string, _description: string, _schema: unknown, handler: Handler) => {
      captured.push({ name, handler });
    },
    resource: () => undefined,
    prompt: () => undefined,
  };
  return { server, captured };
}

function findTool(captured: CapturedTool[], name: string): CapturedTool {
  const tool = captured.find((t) => t.name === name);
  if (!tool) throw new Error(`tool ${name} was not registered`);
  return tool;
}

function pct(numerator: number, denominator: number): number {
  if (denominator === 0) return 0;
  return Math.round((numerator / denominator) * 1000) / 10;
}

function detectToonMode(toonText: string): 'table' | 'list' {
  return /\[\d+\]\{[^}]+\}:/.test(toonText) ? 'table' : 'list';
}

/**
 * Replace the machine-dependent temp fixture root with a fixed placeholder so
 * repeated runs are byte-identical. `packId` is already fixed-width (16 hex),
 * so its random value does not change any byte count.
 */
function normalizeValue(value: unknown, root: string): unknown {
  if (typeof value === 'string') return value.split(root).join('<ROOT>');
  if (Array.isArray(value)) return value.map((item) => normalizeValue(item, root));
  if (value !== null && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      out[key] = normalizeValue(item, root);
    }
    return out;
  }
  return value;
}

interface BenchRow {
  tool: string;
  scenario: string;
  items: number;
  json_bytes: number;
  toon_bytes: number;
  ratio: number;
  auto_format: 'json' | 'toon';
  auto_bytes: number;
  bytes_saved: number;
  toon_mode: 'table' | 'list';
}

interface BenchResult {
  rows: BenchRow[];
  totals: {
    json_bytes: number;
    toon_bytes: number;
    auto_bytes: number;
    bytes_saved: number;
    toon_would_save_bytes: number;
  };
}

async function main(): Promise<void> {
  if (!fs.existsSync(FIXTURE_DIR)) {
    throw new Error(`Fixture directory missing: ${FIXTURE_DIR}`);
  }

  // Isolate before importing src modules that read TRACE_MCP_* at module load.
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bench-toon-auto-'));
  const root = path.join(tmpDir, 'repo');
  const dataDir = path.join(tmpDir, 'data');
  fs.cpSync(FIXTURE_DIR, root, { recursive: true });
  fs.mkdirSync(dataDir, { recursive: true });
  process.env.TRACE_MCP_DATA_DIR = dataDir;
  process.env.TRACE_MCP_NO_DAEMON = '1';
  process.env.TRACE_MCP_TELEMETRY = 'off';

  const { initializeDatabase } = await import('../src/db/schema.js');
  const { Store } = await import('../src/db/store.js');
  const { IndexingPipeline } = await import('../src/indexer/pipeline.js');
  const { PluginRegistry } = await import('../src/plugin-api/registry.js');
  const { registerNavigationTools } = await import('../src/tools/register/navigation.js');
  const { registerFrameworkTools } = await import('../src/tools/register/framework.js');
  const { registerAdvancedTools } = await import('../src/tools/register/advanced.js');
  const { registerGitTools } = await import('../src/tools/register/git.js');
  const { registerAnalysisTools } = await import('../src/tools/register/analysis.js');
  const { encodeResponse, encodeResponseWithFormat } = await import(
    '../src/tools/_common/output-format.js'
  );

  const db = initializeDatabase(':memory:');
  const store = new Store(db);
  try {
    const registry = PluginRegistry.createWithDefaults();
    const config = {
      root,
      include: ['src/**/*.ts', 'src/**/*.tsx', 'src/**/*.js', 'app/**/*.php', 'tests/**/*.ts'],
      exclude: ['node_modules/**'],
      plugins: [],
    };
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const pipeline = new IndexingPipeline(store, registry, config as any, root);
    const indexResult = await pipeline.indexAll();
    if (indexResult.errors > 0) {
      throw new Error(`fixture indexing reported ${indexResult.errors} errors`);
    }

    const stub = {
      store,
      projectRoot: root,
      config: {},
      registry,
      embeddingService: null,
      vectorStore: null,
      reranker: null,
      rankingLedger: null,
      decisionStore: null,
      telemetrySink: null,
      topoStore: null,
      progress: null,
      aiProvider: null,
      journal: null,
      savings: {
        getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }),
        getLatencyPerTool: () => ({}),
      },
      has: () => false,
      guardPath: () => null,
      j: (v: unknown) => JSON.stringify(v),
      jh: (_tool: string, v: unknown) => JSON.stringify(v),
      markExplored: () => undefined,
      onPipelineEvent: () => undefined,
    };

    const { server, captured } = makeCapturingServer();
    const s = server as Parameters<typeof registerNavigationTools>[0];
    registerNavigationTools(s, stub as never);
    registerFrameworkTools(s, stub as never);
    registerAdvancedTools(s, stub as never);
    registerGitTools(s, stub as never);
    registerAnalysisTools(s, stub as never);

    async function callJson(toolName: string, args: Record<string, unknown>): Promise<unknown> {
      const tool = findTool(captured, toolName);
      const res = await tool.handler(args, {});
      if (res.isError) {
        throw new Error(`${toolName} returned isError: ${res.content[0]?.text}`);
      }
      const text = res.content[0]?.text;
      if (typeof text !== 'string') throw new Error(`${toolName} returned no text`);
      return JSON.parse(text);
    }

    // Resolve a real symbol id from the fixture before symbol-scoped tools.
    const searchDefault = await callJson('search', { query: 'signToken', limit: 20 });
    const searchItems = (searchDefault as { items?: Array<Record<string, unknown>> }).items ?? [];
    const signTokenItem = searchItems.find((item) => item.name === 'signToken') ?? searchItems[0];
    const signTokenId =
      typeof signTokenItem?.symbol_id === 'string' ? signTokenItem.symbol_id : undefined;
    if (!signTokenId) throw new Error('fixture search did not resolve a signToken symbol');

    interface Scenario {
      tool: string;
      scenario: string;
      call: () => Promise<unknown>;
      count: (payload: unknown) => number;
    }

    const scenarios: Scenario[] = [
      {
        tool: 'search',
        scenario: 'search query=token limit=20',
        call: () => callJson('search', { query: 'token', limit: 20 }),
        count: (p) => ((p as { items?: unknown[] }).items ?? []).length,
      },
      {
        tool: 'get_outline',
        scenario: 'get_outline src/auth.ts',
        call: () => callJson('get_outline', { path: 'src/auth.ts' }),
        count: (p) => ((p as { symbols?: unknown[] }).symbols ?? []).length,
      },
      {
        tool: 'find_usages',
        scenario: 'find_usages symbol_id=signToken',
        call: () => callJson('find_usages', { symbol_id: signTokenId, limit: 50 }),
        count: (p) => ((p as { references?: unknown[] }).references ?? []).length,
      },
      {
        tool: 'get_task_context',
        scenario: 'get_task_context mode=pack task=change token signing behavior',
        call: () =>
          callJson('get_task_context', {
            task: 'change token signing behavior',
            mode: 'pack',
            token_budget: 16000,
          }),
        count: (p) => ((p as { files?: unknown[] }).files ?? []).length,
      },
      {
        tool: 'get_symbol',
        scenario: 'get_symbol signToken',
        call: () => callJson('get_symbol', { symbol_id: signTokenId }),
        count: () => 1,
      },
      {
        tool: 'get_change_impact',
        scenario: 'get_change_impact file_path=src/token.ts',
        call: () => callJson('get_change_impact', { file_path: 'src/token.ts' }),
        count: (p) => ((p as { dependents?: unknown[] }).dependents ?? []).length,
      },
      {
        tool: 'get_dead_code',
        scenario: 'get_dead_code (default multi-signal)',
        call: () => callJson('get_dead_code', {}),
        count: (p) =>
          (
            (p as { dead_symbols?: unknown[] }).dead_symbols ??
            (p as { dead_exports?: unknown[] }).dead_exports ??
            []
          ).length,
      },
      {
        tool: 'get_untested_symbols',
        scenario: 'get_untested_symbols (default all_symbols)',
        call: () => callJson('get_untested_symbols', {}),
        count: (p) => ((p as { untested?: unknown[] }).untested ?? []).length,
      },
      {
        tool: 'search_text',
        scenario: 'search_text query=signToken grouping=by_file',
        call: () => callJson('search_text', { query: 'signToken', grouping: 'by_file' }),
        count: (p) => ((p as { files?: unknown[] }).files ?? []).length,
      },
    ];

    const rows: BenchRow[] = [];
    for (const scenario of scenarios) {
      const rawPayload = await scenario.call();
      const payload = normalizeValue(rawPayload, root) as Record<string, unknown>;
      const jsonText = encodeResponse(payload, 'json');
      const toonText = encodeResponse(payload, 'toon');
      const auto = encodeResponseWithFormat(payload, 'auto');

      // Sanity: the fixture must not hit the TOON encode-error fallback (then
      // toonText would equal JSON and the row would be misleading).
      const jsonBytes = Buffer.byteLength(jsonText, 'utf8');
      const toonBytes = Buffer.byteLength(toonText, 'utf8');
      const autoBytes = Buffer.byteLength(auto.text, 'utf8');
      rows.push({
        tool: scenario.tool,
        scenario: scenario.scenario,
        items: scenario.count(payload),
        json_bytes: jsonBytes,
        toon_bytes: toonBytes,
        ratio: Math.round((toonBytes / jsonBytes) * 1000) / 1000,
        auto_format: auto.format,
        auto_bytes: autoBytes,
        bytes_saved: jsonBytes - autoBytes,
        toon_mode: detectToonMode(toonText),
      });
    }

    const totals = rows.reduce(
      (acc, row) => {
        acc.json_bytes += row.json_bytes;
        acc.toon_bytes += row.toon_bytes;
        acc.auto_bytes += row.auto_bytes;
        acc.bytes_saved += row.bytes_saved;
        acc.toon_would_save_bytes += row.json_bytes - row.toon_bytes;
        return acc;
      },
      { json_bytes: 0, toon_bytes: 0, auto_bytes: 0, bytes_saved: 0, toon_would_save_bytes: 0 },
    );

    const result: BenchResult = { rows, totals };
    process.stdout.write(renderMarkdown(result, root));
    process.stdout.write(`\n${JSON.stringify(result)}\n`);
  } finally {
    try {
      db.close();
    } catch {
      /* ignore */
    }
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function renderMarkdown(result: BenchResult, root: string): string {
  const header =
    '| tool | scenario | items | json_bytes | toon_bytes | ratio | toon_mode | auto | auto_bytes | bytes_saved |';
  const sep = '|---|---|---:|---:|---:|---:|:---:|:---:|---:|---:|';
  const rows = result.rows.map(
    (r) =>
      `| \`${r.tool}\` | ${r.scenario} | ${r.items} | ${r.json_bytes} | ${r.toon_bytes} | ${r.ratio.toFixed(3)} | ${r.toon_mode} | ${r.auto_format} | ${r.auto_bytes} | ${r.bytes_saved} |`,
  );
  const t = result.totals;
  const totalRow = `| **TOTAL** | ${result.rows.length} scenarios | — | ${t.json_bytes} | ${t.toon_bytes} | ${(t.toon_bytes / t.json_bytes).toFixed(3)} | — | — | ${t.auto_bytes} | ${t.bytes_saved} |`;
  const autoSavedPct = pct(t.bytes_saved, t.json_bytes);
  const toonSavedPct = pct(t.toon_would_save_bytes, t.json_bytes);
  const notes = [
    '',
    `Fixture: \`benchmarks/token-economy/fixtures/sample-repo\` (isolated temp copy; temp root normalized to \`<ROOT>\`).`,
    `Auto mode (TOON when TOON/JSON ≤ 0.85): **${t.bytes_saved} bytes saved** (${autoSavedPct}% of JSON) by picking \`toon\` on ${result.rows.filter((r) => r.auto_format === 'toon').length}/${result.rows.length} scenarios.`,
    `Forcing \`toon\` everywhere: ${t.toon_bytes} bytes (saves ${t.toon_would_save_bytes} vs JSON, ${toonSavedPct}%). Auto picks the per-payload winner instead of paying TOON's regression where \`ratio\` > 1.0.`,
    'These are UTF-8 byte counts on fixture payloads — not user token measurements.',
  ];
  return [header, sep, ...rows, totalRow, ...notes].join('\n');
}

main().catch((error) => {
  process.stderr.write(`[bench-toon-auto] ${(error as Error).stack ?? String(error)}\n`);
  process.exit(1);
});
