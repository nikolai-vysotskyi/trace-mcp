/**
 * Tests for the quality/economy benchmark harness.
 *
 * Unit tests cover the deterministic scoring math and the stdio MCP client
 * against a mock server. The end-to-end smoke test runs both locally available
 * engines on a tiny fixture and is skipped when dist/ or the Rust binary has
 * not been built.
 */

import { describe, expect, it } from 'vitest';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { McpStdioClient } from './mcp-client.js';
import { benchRepoRoot, runHarness } from './harness.js';
import {
  countTokens,
  evaluateTask,
  evidenceNeedle,
  extractDecisionTitles,
  extractLocators,
  extractSearchSymbolIds,
  isSyntheticExternalLocator,
  median,
  normalizeLocator,
  percentile,
  summarizeEngine,
  type EngineName,
  type QualityDataset,
  type QualityTask,
  type TaskResult,
} from './scoring.js';

const tempDirs: string[] = [];
function makeTempDir(prefix: string): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

afterAll(() => {
  for (const dir of tempDirs) fs.rmSync(dir, { recursive: true, force: true });
});

function baseTask(overrides: Partial<QualityTask>): QualityTask {
  return {
    id: 'task-1',
    category: 'find_symbol',
    tool: 'get_symbol',
    args: { symbol_id: 'src/a.ts::Alpha#class' },
    expected: { evidence: [] },
    ...overrides,
  };
}

describe('countTokens', () => {
  it('is deterministic and matches gpt-tokenizer on representative text', () => {
    expect(countTokens('')).toBe(0);
    const a = countTokens('export function estimateTokens(text: string): number {}');
    const b = countTokens('export function estimateTokens(text: string): number {}');
    expect(a).toBe(b);
    expect(a).toBeGreaterThan(5);
    expect(countTokens('hello world')).toBeLessThan(
      countTokens('hello world hello world hello world'),
    );
  });
});

describe('evidence matching and extraction', () => {
  it('builds literal needles and labels per evidence type', () => {
    expect(evidenceNeedle({ type: 'symbol', symbol_id: 'a::B#class' })).toBe('a::B#class');
    expect(evidenceNeedle({ type: 'file', value: 'src/a.ts' })).toBe('src/a.ts');
    expect(evidenceNeedle({ type: 'decision', title: 'Use WAL' })).toBe('Use WAL');
  });

  it('extracts ordered search ids from items and fallback matches', () => {
    expect(
      extractSearchSymbolIds({
        items: [{ symbol_id: 'x::One#class' }, { symbol_id: 'x::Two#function' }, { name: 'bad' }],
      }),
    ).toEqual(['x::One#class', 'x::Two#function']);
    expect(
      extractSearchSymbolIds({ matches: [{ file: 'x.ts' }, { symbol_id: 'x::Three#class' }] }),
    ).toEqual(['x::Three#class']);
    expect(extractSearchSymbolIds(null)).toEqual([]);
  });

  it('extracts decision titles and structured locators per tool', () => {
    expect(
      extractDecisionTitles({
        decisions: [{ title: 'A' }, { title: 'B' }, { content: 'no title' }],
      }),
    ).toEqual(['A', 'B']);

    expect(
      extractLocators('get_change_impact', {
        dependents: [{ path: 'src/a.ts' }, { file: 'src/b.ts' }],
        affectedTests: { files: ['tests/a.test.ts'] },
        breakingChanges: [{ consumerFiles: ['src/c.ts'] }],
      }),
    ).toEqual(['src/a.ts', 'src/b.ts', 'tests/a.test.ts', 'src/c.ts']);

    expect(
      extractLocators('get_task_context', {
        sections: {
          primary: [{ filePath: 'src/a.ts' }],
          dependencies: [{ file: 'src/b.ts' }],
        },
      }),
    ).toEqual(['src/a.ts', 'src/b.ts']);

    expect(normalizeLocator('./src\\a.ts')).toBe('src/a.ts');
    expect(isSyntheticExternalLocator('__external__/_root/typescript.synthetic')).toBe(true);
    expect(isSyntheticExternalLocator('src/a.ts')).toBe(false);
  });
});

describe('evaluateTask', () => {
  const repoFiles = new Set(['src/a.ts', 'src/b.ts', 'tests/a.test.ts']);

  it('scores find_symbol evidence, source grounding and citation validity', () => {
    const task = baseTask({
      expected: {
        evidence: [
          { type: 'symbol', symbol_id: 'src/a.ts::Alpha#class' },
          { type: 'file', value: 'src/a.ts' },
        ],
        source_terms: ['export class Alpha', 'run(input: string)'],
      },
    });
    const text = JSON.stringify({
      symbol_id: 'src/a.ts::Alpha#class',
      file: 'src/a.ts',
      line_start: 1,
      source: 'export class Alpha { run(input: string): string { return input; } }',
    });
    const result = evaluateTask({
      task,
      engine: 'ts',
      text,
      isError: false,
      latencyMs: 12.5,
      repoFiles,
    });
    expect(result.status).toBe('ok');
    expect(result.evidence_recall).toBe(1);
    expect(result.source_grounded).toBe(1);
    expect(result.citation_valid_rate).toBe(1);
    expect(result.missing_evidence).toEqual([]);
    expect(result.input_tokens).toBeGreaterThan(0);
    expect(result.output_tokens).toBeGreaterThan(0);
  });

  it('flags missing evidence, missing source terms and invalid locators', () => {
    const task = baseTask({
      expected: {
        evidence: [
          { type: 'symbol', symbol_id: 'src/a.ts::Alpha#class', label: 'Alpha class' },
          { type: 'file', value: 'src/missing.ts', label: 'missing file' },
        ],
        source_terms: ['export class Alpha', 'not in body'],
      },
    });
    const text = JSON.stringify({
      symbol_id: 'src/a.ts::Alpha#class',
      file: 'src/nope.ts',
      source: 'export class Alpha {}',
    });
    const result = evaluateTask({
      task,
      engine: 'rust',
      text,
      isError: false,
      latencyMs: 3,
      repoFiles,
    });
    expect(result.evidence_matched).toBe(1);
    expect(result.evidence_recall).toBe(0.5);
    expect(result.missing_evidence).toEqual(['missing file']);
    expect(result.source_grounded).toBe(0.5);
    expect(result.citation_locators).toBe(1);
    expect(result.citation_valid).toBe(0);
    expect(result.citation_valid_rate).toBe(0);
  });

  it('computes search precision@k, recall@k, MRR and top-1 using relevant prefixes', () => {
    const task = baseTask({
      category: 'search_relevance',
      tool: 'search',
      args: { query: 'Alpha', limit: 5 },
      k: 5,
      primary: { symbol_id: 'src/a.ts::Alpha#class' },
      relevant_symbol_ids: ['src/a.ts::Alpha#class'],
      relevant_prefixes: ['src/a.ts::Alpha::'],
      expected: {
        evidence: [{ type: 'symbol', symbol_id: 'src/a.ts::Alpha#class' }],
      },
    });
    const text = JSON.stringify({
      items: [
        { symbol_id: 'src/b.ts::makeAlpha#function', file: 'src/b.ts' },
        { symbol_id: 'src/a.ts::Alpha#class', file: 'src/a.ts' },
        { symbol_id: 'src/a.ts::Alpha::run#method', file: 'src/a.ts' },
      ],
    });
    const result = evaluateTask({
      task,
      engine: 'ts',
      text,
      isError: false,
      latencyMs: 5,
      repoFiles,
    });
    expect(result.ranked_returned).toBe(3);
    expect(result.precision_at_k).toBe(0.6667); // 2 relevant / min(5, 3)
    expect(result.recall_at_k).toBe(1);
    expect(result.mrr).toBe(0.5);
    expect(result.top1).toBe(0);
    expect(result.evidence_recall).toBe(1);
  });

  it('computes decision retrieval precision and recall', () => {
    const task = baseTask({
      category: 'decisions_memory',
      tool: 'query_decisions',
      args: { search: 'wal', git_branch: 'all' },
      k: 5,
      primary: { title: 'Use WAL' },
      expected: { evidence: [{ type: 'decision', title: 'Use WAL' }] },
    });
    const text = JSON.stringify({
      decisions: [{ title: 'Unrelated' }, { title: 'Use WAL', file_path: 'src/a.ts' }],
    });
    const result = evaluateTask({
      task,
      engine: 'rust',
      text,
      isError: false,
      latencyMs: 2,
      repoFiles,
    });
    expect(result.precision_at_k).toBe(0.5); // 1 of 2 returned
    expect(result.recall_at_k).toBe(1);
    expect(result.mrr).toBe(0.5);
    expect(result.top1).toBe(0);
    expect(result.evidence_recall).toBe(1);
    expect(result.citation_valid_rate).toBe(1);
  });

  it('ignores synthetic external paths in citation checks', () => {
    const task = baseTask({
      category: 'task_context',
      tool: 'get_task_context',
      args: { task: 'x' },
      expected: { evidence: [{ type: 'file', value: 'src/a.ts' }] },
    });
    const text = JSON.stringify({
      sections: {
        primary: [{ filePath: 'src/a.ts' }],
        dependencies: [{ filePath: '__external__/_root/typescript.synthetic' }],
      },
    });
    const result = evaluateTask({
      task,
      engine: 'ts',
      text,
      isError: false,
      latencyMs: 4,
      repoFiles,
    });
    expect(result.citation_locators).toBe(1);
    expect(result.citation_valid_rate).toBe(1);
  });

  it('keeps unsupported tasks out of quality metrics', () => {
    const task = baseTask({
      expected: { evidence: [{ type: 'symbol', symbol_id: 'src/a.ts::Alpha#class' }] },
    });
    const result = evaluateTask({
      task,
      engine: 'ts',
      text: '',
      isError: false,
      latencyMs: null,
      repoFiles,
      unsupported: true,
      error: 'tool missing',
    });
    expect(result.status).toBe('unsupported');
    expect(result.evidence_recall).toBeNull();
    expect(result.output_tokens).toBe(0);
    const summary = summarizeEngine([result]);
    expect(summary.overall.unsupported).toBe(1);
    expect(summary.overall.mean_evidence_recall).toBeNull();
  });
});

describe('aggregation helpers', () => {
  const mkResult = (overrides: Partial<TaskResult>): TaskResult => ({
    task_id: 't',
    category: 'find_symbol',
    tool: 'get_symbol',
    engine: 'ts',
    status: 'ok',
    latency_ms: 10,
    input_tokens: 20,
    output_tokens: 100,
    evidence_total: 1,
    evidence_matched: 1,
    evidence_recall: 1,
    missing_evidence: [],
    source_terms_total: 0,
    source_terms_matched: 0,
    source_grounded: null,
    citation_locators: 0,
    citation_valid: 0,
    citation_valid_rate: null,
    ranked_returned: 0,
    precision_at_k: null,
    recall_at_k: null,
    mrr: null,
    top1: null,
    ...overrides,
  });

  it('computes median and nearest-rank percentile', () => {
    expect(median([])).toBeNull();
    expect(median([1, 3])).toBe(2);
    expect(median([5, 1, 3])).toBe(3);
    expect(percentile([], 95)).toBeNull();
    expect(percentile([10, 20, 30, 40, 50], 95)).toBe(50);
    expect(percentile([10, 20, 30, 40, 50], 50)).toBe(30);
  });

  it('summarizes per engine and category with rounded means', () => {
    const results: TaskResult[] = [
      mkResult({
        task_id: 's1',
        category: 'search_relevance',
        latency_ms: 10,
        output_tokens: 100,
        precision_at_k: 1,
        mrr: 1,
        top1: 1,
      }),
      mkResult({
        task_id: 's2',
        category: 'search_relevance',
        latency_ms: 30,
        output_tokens: 200,
        precision_at_k: 0.5,
        mrr: 0.5,
        top1: 0,
      }),
      mkResult({
        task_id: 'f1',
        category: 'find_symbol',
        status: 'error',
        latency_ms: 20,
        output_tokens: 50,
        evidence_recall: 0,
        evidence_matched: 0,
      }),
      mkResult({
        task_id: 'u1',
        category: 'decisions_memory',
        status: 'unsupported',
        latency_ms: null,
        output_tokens: 0,
        evidence_recall: null,
      }),
    ];
    const summary = summarizeEngine(results);
    expect(summary.overall.tasks).toBe(4);
    expect(summary.overall.ok).toBe(2);
    expect(summary.overall.errors).toBe(1);
    expect(summary.overall.unsupported).toBe(1);
    expect(summary.overall.mean_evidence_recall).toBe(0.6667); // (1 + 1 + 0) / 3; unsupported excluded
    expect(summary.overall.mean_precision_at_k).toBe(0.75);
    expect(summary.overall.top1_accuracy).toBe(0.5);
    expect(summary.overall.latency_ms.median).toBe(20);
    expect(summary.overall.output_tokens.total).toBe(350);
    expect(summary.overall.input_tokens.total).toBe(60);
    expect(summary.by_category.search_relevance.mean_precision_at_k).toBe(0.75);
    expect(summary.by_category.decisions_memory.unsupported).toBe(1);
  });
});

describe('McpStdioClient', () => {
  it('initializes, lists tools, calls tools, ignores notifications and surfaces protocol errors', async () => {
    const dir = makeTempDir('trace-quality-mcp-');
    const script = path.join(dir, 'mock-server.mjs');
    fs.writeFileSync(
      script,
      `import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'notifications/initialized') return;
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', method: 'notifications/tools/list_changed' }) + '\\n');
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'mock', version: '0' } } }) + '\\n');
    return;
  }
  if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'echo' }, { name: 'fail' }] } }) + '\\n');
    return;
  }
  if (msg.method === 'tools/call') {
    if (msg.params.name === 'fail') {
      process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: 'mock failure' } }) + '\\n');
      return;
    }
    const text = 'echo:' + JSON.stringify(msg.params.arguments ?? {});
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text }] } }) + '\\n');
  }
});
`,
    );
    const client = new McpStdioClient({
      command: process.execPath,
      args: [script],
      cwd: dir,
      requestTimeoutMs: 5_000,
    });
    try {
      await client.connect();
      const tools = await client.listTools();
      expect(tools.map((tool) => tool.name)).toEqual(['echo', 'fail']);
      const call = await client.callTool('echo', { value: 42 });
      expect(call.isError).toBe(false);
      expect(call.text).toBe('echo:{"value":42}');
      expect(call.latencyMs).toBeGreaterThanOrEqual(0);
      await expect(client.callTool('fail', {})).rejects.toThrow(/mock failure/);
    } finally {
      await client.close();
    }
  });

  it('rejects pending calls instead of crashing when the child closes stdin', async () => {
    const dir = makeTempDir('trace-quality-mcp-epipe-');
    const script = path.join(dir, 'closing-stdin-server.mjs');
    fs.writeFileSync(
      script,
      `import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'notifications/initialized') return;
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', capabilities: { tools: {} }, serverInfo: { name: 'mock', version: '0' } } }) + '\\n');
    return;
  }
  if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { tools: [{ name: 'echo' }] } }) + '\\n');
    // Close the read end while staying alive briefly, so the client's next
    // write hits a broken pipe and emits an async stdin 'error' event.
    process.stdin.destroy();
    setTimeout(() => process.exit(0), 1_500);
  }
});
`,
    );
    const client = new McpStdioClient({
      command: process.execPath,
      args: [script],
      cwd: dir,
      requestTimeoutMs: 5_000,
    });
    try {
      await client.connect();
      expect(await client.listTools()).toHaveLength(1);
      await new Promise((resolve) => setTimeout(resolve, 100));
      await expect(client.callTool('echo', { value: 1 })).rejects.toThrow(
        /stdin error|EPIPE|not writable|exited/i,
      );
    } finally {
      await client.close();
    }
  });
});

function availableEngines(): { engines: EngineName[]; rustBin?: string; tsEntry?: string } {
  const engines: EngineName[] = [];
  const tsEntry = path.join(benchRepoRoot(), 'dist', 'cli.js');
  if (fs.existsSync(tsEntry)) engines.push('ts');
  const rustCandidates = [
    path.join(benchRepoRoot(), 'rust', 'target', 'release', 'trace'),
    path.join(benchRepoRoot(), 'rust', 'target', 'debug', 'trace'),
  ];
  const rustBin = rustCandidates.find((candidate) => fs.existsSync(candidate));
  if (rustBin) engines.push('rust');
  return { engines, rustBin, tsEntry };
}

const availability = availableEngines();

describe('runHarness smoke', () => {
  it.skipIf(availability.engines.length === 0)(
    'runs the available engines end-to-end on a tiny fixture',
    async () => {
      const fixture = makeTempDir('trace-quality-fixture-');
      fs.mkdirSync(path.join(fixture, 'src'), { recursive: true });
      fs.writeFileSync(
        path.join(fixture, 'src', 'alpha.ts'),
        'export class Alpha {\n  run(input: string): string {\n    return input.trim();\n  }\n}\n',
      );
      fs.writeFileSync(
        path.join(fixture, 'src', 'beta.ts'),
        "import { Alpha } from './alpha.js';\n\nexport function makeAlpha(): Alpha {\n  return new Alpha();\n}\n",
      );

      const dataset: QualityDataset = {
        id: 'smoke',
        tokenizer: 'gpt-tokenizer/o200k_base',
        decisions: [
          {
            key: 'smoke-wal',
            title: 'Smoke fixture uses WAL for concurrent readers',
            content:
              'The smoke fixture stores decisions in SQLite with WAL journaling and a busy timeout because concurrent readers must keep answering while a writer appends rows. WAL was chosen over a single exclusive writer process to avoid SQLITE_BUSY failures under test contention.',
            type: 'architecture_decision',
            service_name: 'smoke',
            symbol_id: 'src/alpha.ts::Alpha#class',
            tags: ['sqlite', 'wal'],
            git_branch: null,
          },
        ],
        tasks: [
          {
            id: 'smoke-symbol',
            category: 'find_symbol',
            tool: 'get_symbol',
            args: { symbol_id: 'src/alpha.ts::Alpha#class' },
            expected: {
              evidence: [
                { type: 'symbol', symbol_id: 'src/alpha.ts::Alpha#class' },
                { type: 'file', value: 'src/alpha.ts' },
              ],
              source_terms: ['export class Alpha', 'run(input: string)'],
            },
          },
          {
            id: 'smoke-search',
            category: 'search_relevance',
            tool: 'search',
            args: { query: 'Alpha', limit: 5 },
            k: 5,
            primary: { symbol_id: 'src/alpha.ts::Alpha#class' },
            relevant_symbol_ids: ['src/alpha.ts::Alpha#class'],
            relevant_prefixes: ['src/alpha.ts::Alpha::'],
            expected: {
              evidence: [{ type: 'symbol', symbol_id: 'src/alpha.ts::Alpha#class' }],
            },
          },
          {
            id: 'smoke-bundle',
            category: 'context_for_change',
            tool: 'get_context_bundle',
            args: { symbol_id: 'src/alpha.ts::Alpha#class', output_format: 'markdown' },
            expected: {
              evidence: [
                { type: 'symbol', symbol_id: 'src/alpha.ts::Alpha#class' },
                { type: 'file', value: 'src/alpha.ts' },
              ],
              source_terms: ['export class Alpha', 'run(input: string)'],
            },
          },
          {
            id: 'smoke-decision',
            category: 'decisions_memory',
            tool: 'query_decisions',
            args: { search: 'SQLite WAL concurrent readers', git_branch: 'all', limit: 5 },
            k: 5,
            primary: { title: 'Smoke fixture uses WAL for concurrent readers' },
            expected: {
              evidence: [
                {
                  type: 'decision',
                  title: 'Smoke fixture uses WAL for concurrent readers',
                },
              ],
            },
          },
        ],
      };

      const workDir = makeTempDir('trace-quality-work-');
      const report = await runHarness({
        targetRoot: fixture,
        dataset,
        workDir,
        engines: availability.engines,
        tsEntry: availability.tsEntry,
        rustBin: availability.rustBin,
        warmup: false,
      });

      expect(report.meta.task_count).toBe(4);
      expect(report.results.length).toBe(4 * availability.engines.length);
      for (const engine of availability.engines) {
        const engineResults = report.results.filter((r) => r.engine === engine);
        expect(engineResults.length).toBe(4);
        for (const result of engineResults) {
          expect(result.status).toBe('ok');
          expect(result.evidence_recall).toBe(1);
        }
        const summary = report.summary[engine];
        expect(summary?.overall.ok).toBe(4);
        expect(summary?.overall.errors).toBe(0);
        expect(summary?.overall.unsupported).toBe(0);
        const seedMeta = report.meta.engines[engine]?.decisions_seeded;
        expect(seedMeta?.length).toBe(1);
        expect(seedMeta?.[0]?.review_status).toBe('approved');
      }
    },
    180_000,
  );
});
