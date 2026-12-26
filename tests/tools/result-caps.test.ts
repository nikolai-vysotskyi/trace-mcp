/**
 * MCP-facing result caps (token-audit ablation A4).
 *
 * Pure-function coverage for the cap helpers plus handler-level coverage on a
 * synthetic indexed project for every capped tool:
 *   - get_outline 2,500-char default (full for small files, opt out with
 *     detail_level:"full")
 *   - get_symbol 4,000-char source cap (opt out with full:true)
 *   - search / search_text default result limit 5
 *   - batch compact wrapper (no repeated per-call headers, all entries kept)
 *   - get_task_context comprehension cap (~15k chars)
 *   - verify_patch failure payload trimmed to failing anchor/diagnostic
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { z } from 'zod';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { TypeScriptLanguagePlugin } from '../../src/indexer/plugins/language/typescript/index.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import type { ServerContext } from '../../src/server/types.js';
import { SessionJournal } from '../../src/session/journal.js';
import {
  COMPREHENSION_PACK_CAP_CHARS,
  OUTLINE_CAP_CHARS,
  SEARCH_DEFAULT_LIMIT,
  SEARCH_TEXT_DEFAULT_LIMIT,
  SYMBOL_CAP_CHARS,
  capComprehensionPack,
  capOutlinePayload,
  capSymbolPayload,
  compactVerifyPatchResponse,
} from '../../src/tools/_common/result-caps.js';
import { registerNavigationTools } from '../../src/tools/register/navigation.js';
import { registerSessionTools } from '../../src/tools/register/session.js';
import { registerAdvancedTools } from '../../src/tools/register/advanced.js';
import { createTestStore } from '../test-utils.js';

interface ToolResponse {
  content: Array<{ type: string; text: string }>;
  isError?: boolean;
}
type Handler = (args: Record<string, unknown>) => Promise<ToolResponse>;

describe('result-caps constants', () => {
  it('matches the documented caps', () => {
    expect(OUTLINE_CAP_CHARS).toBe(2_500);
    expect(SYMBOL_CAP_CHARS).toBe(4_000);
    expect(SEARCH_DEFAULT_LIMIT).toBe(5);
    expect(SEARCH_TEXT_DEFAULT_LIMIT).toBe(5);
    expect(COMPREHENSION_PACK_CAP_CHARS).toBe(15_000);
  });
});

describe('capOutlinePayload — unit', () => {
  const small = {
    path: 'src/small.ts',
    language: 'typescript',
    symbols: [{ symbolId: 'src/small.ts::a#function', name: 'a', lineStart: 1, lineEnd: 2 }],
  };

  it('leaves small outlines byte-identical', () => {
    expect(capOutlinePayload(small)).toBe(small);
  });

  it('caps oversized outlines, trims the tail, and adds the notice', () => {
    const symbols = Array.from({ length: 60 }, (_, i) => ({
      symbolId: `src/big.ts::outlineItem${String(i).padStart(2, '0')}#function`,
      name: `outlineItem${String(i).padStart(2, '0')}`,
      signature: `function outlineItem${String(i).padStart(2, '0')}(value: string): string`,
      lineStart: i * 10 + 1,
      lineEnd: i * 10 + 8,
    }));
    const payload = { path: 'src/big.ts', language: 'typescript', symbols };
    const capped = capOutlinePayload(payload) as Record<string, unknown>;
    expect(JSON.stringify(capped).length).toBeLessThanOrEqual(OUTLINE_CAP_CHARS);
    expect(capped.truncated).toBe(true);
    const meta = capped._truncated as Record<string, unknown>;
    expect(meta.kind).toBe('outline');
    expect(meta.total).toBe(60);
    expect(Number(meta.kept)).toBeGreaterThan(0);
    expect(Number(meta.kept)).toBeLessThan(60);
    expect((capped.symbols as unknown[]).length).toBe(meta.kept);
    // Prefix-preserving: the first row survives.
    expect((capped.symbols as Array<Record<string, unknown>>)[0]?.name).toBe('outlineItem00');
    const hint = String(capped._hint);
    expect(hint).toContain('Outline truncated: showing');
    expect(hint).toContain('Narrow your request');
    expect(hint).toContain('detail_level: "full"');
  });

  it('full:true opts out', () => {
    const symbols = Array.from({ length: 60 }, (_, i) => ({
      symbolId: `src/big.ts::outlineItem${i}#function`,
      name: `outlineItem${i}`,
      lineStart: i,
      lineEnd: i,
    }));
    const payload = { path: 'src/big.ts', language: 'typescript', symbols };
    expect(capOutlinePayload(payload, { full: true })).toBe(payload);
  });

  it('keeps the first symbol and clips its signature when a single row exceeds the cap', () => {
    const payload = {
      path: 'src/long.ts',
      language: 'typescript',
      symbols: [
        {
          symbolId: 'src/long.ts::longFn#function',
          name: 'longFn',
          lineStart: 1,
          lineEnd: 80,
          signature: `function longFn(${'x'.repeat(5000)}): void`,
        },
      ],
    };
    const capped = capOutlinePayload(payload) as Record<string, unknown>;
    expect(JSON.stringify(capped).length).toBeLessThanOrEqual(OUTLINE_CAP_CHARS);
    const rows = capped.symbols as Array<Record<string, unknown>>;
    expect(rows).toHaveLength(1);
    expect(rows[0]?.name).toBe('longFn');
    expect(String(rows[0]?.signature).length).toBeLessThan(5000);
    expect((capped._truncated as Record<string, unknown>).signature_truncated).toBe(true);
    expect(String(capped._hint)).toContain('largest signature clipped');
  });

  it('rebuildMeta receives the kept count', () => {
    const payload = {
      path: 'src/big.ts',
      language: 'typescript',
      symbols: Array.from({ length: 40 }, (_, i) => ({
        symbolId: `src/big.ts::sym${i}#function`,
        name: `sym${i}`,
        lineStart: i,
        lineEnd: i,
      })),
    };
    const seen: number[] = [];
    capOutlinePayload(payload, {
      rebuildMeta: (kept) => {
        seen.push(kept);
        return { verdict: 'partial', reasons: ['results_truncated'], kept };
      },
    });
    expect(seen.length).toBeGreaterThan(0);
    expect(new Set(seen).size).toBeGreaterThan(0);
  });

  it('adds results_truncated to existing _meta when no rebuildMeta is supplied', () => {
    const symbols = Array.from({ length: 40 }, (_, i) => ({
      symbolId: `src/fallback.ts::sym${i}#function`,
      name: `sym${i}`,
      lineStart: i,
      lineEnd: i,
    }));
    const foundPayload = {
      path: 'src/fallback.ts',
      language: 'typescript',
      symbols,
      _meta: { verdict: 'found', reasons: [] },
    };
    const capped = capOutlinePayload(foundPayload) as Record<string, unknown>;
    expect((capped._meta as Record<string, unknown>).verdict).toBe('partial');
    expect((capped._meta as Record<string, unknown>).reasons).toEqual(['results_truncated']);

    const degradedPayload = {
      ...foundPayload,
      _meta: { verdict: 'degraded', reasons: ['fallback_scan'] },
    };
    const cappedDegraded = capOutlinePayload(degradedPayload) as Record<string, unknown>;
    expect((cappedDegraded._meta as Record<string, unknown>).verdict).toBe('degraded');
    expect((cappedDegraded._meta as Record<string, unknown>).reasons).toEqual([
      'fallback_scan',
      'results_truncated',
    ]);
  });
});

describe('capSymbolPayload — unit', () => {
  const source = Array.from({ length: 200 }, (_, i) => `  const line${i} = "payload";`).join('\n');
  const base = {
    symbol_id: 'src/big.ts::bigSymbol#function',
    name: 'bigSymbol',
    kind: 'function',
    fqn: 'bigSymbol',
    signature: 'function bigSymbol(): void',
    file: 'src/big.ts',
    line_start: 1,
    line_end: 201,
    source,
    _freshness: 'fresh',
    _meta: { verdict: 'found', reasons: [] },
  };

  it('leaves small symbols untouched', () => {
    const small = { ...base, source: 'const a = 1;' };
    expect(capSymbolPayload(small)).toBe(small);
  });

  it('caps source length, preserves identity fields, and adds the notice', () => {
    const capped = capSymbolPayload(base) as Record<string, unknown>;
    expect(JSON.stringify(capped).length).toBeLessThanOrEqual(SYMBOL_CAP_CHARS);
    expect(capped.truncated).toBe(true);
    expect(capped.symbol_id).toBe(base.symbol_id);
    expect(capped.name).toBe('bigSymbol');
    expect(capped.file).toBe('src/big.ts');
    expect(capped.line_start).toBe(1);
    expect(capped.line_end).toBe(201);
    expect(String(capped.source)).toContain('truncated by trace-mcp response cap');
    const meta = capped._truncated as Record<string, unknown>;
    expect(meta.kind).toBe('source');
    expect(meta.total_chars).toBe(source.length);
    expect(Number(meta.kept_chars)).toBeLessThan(source.length);
    expect(Number(meta.omitted_chars)).toBeGreaterThan(0);
    const hint = String(capped._hint);
    expect(hint).toContain('Source truncated: showing');
    expect(hint).toContain('Narrow your request');
    expect(hint).toContain('fetch remaining symbols by name');
    expect(hint).toContain('full: true');
  });

  it('full:true opts out', () => {
    expect(capSymbolPayload(base, { full: true })).toBe(base);
  });

  it('rebuildMeta marks the verdict truncated', () => {
    const capped = capSymbolPayload(base, {
      rebuildMeta: () => ({ verdict: 'partial', reasons: ['results_truncated'] }),
    }) as Record<string, unknown>;
    expect((capped._meta as Record<string, unknown>).verdict).toBe('partial');
    expect((capped._meta as Record<string, unknown>).reasons).toEqual(['results_truncated']);
  });
});

describe('capComprehensionPack — unit', () => {
  function bigPack(itemCount = 100) {
    const item = (section: string, i: number) => ({
      symbolId: `src/x.ts::${section}${i}#function`,
      name: `${section}${i}`,
      kind: 'function',
      filePath: 'src/x.ts',
      content: `${section} body ${i} `.repeat(40),
      tokens: 100,
    });
    return {
      task: 'explain how this works',
      intent: 'understand',
      sections: {
        primary: Array.from({ length: 20 }, (_, i) => item('primary', i)),
        dependencies: Array.from({ length: 20 }, (_, i) => item('dependency', i)),
        callers: Array.from({ length: 5 }, (_, i) => item('caller', i)),
        tests: Array.from({ length: 5 }, (_, i) => item('test', i)),
        types: Array.from({ length: 5 }, (_, i) => item('type', i)),
      },
      totalTokens: itemCount * 100 - (itemCount - 55) * 100,
      truncated: false,
    };
  }

  it('caps comprehension packs at the default 15k chars and trims tests/types first', () => {
    const pack = bigPack();
    const capped = capComprehensionPack(pack) as Record<string, unknown>;
    expect(JSON.stringify(capped).length).toBeLessThanOrEqual(COMPREHENSION_PACK_CAP_CHARS);
    expect(capped.truncated).toBe(true);
    const sections = capped.sections as Record<string, unknown[]>;
    // Tests/types/callers are the first sections dropped.
    expect(sections.tests!.length).toBe(0);
    expect(sections.types!.length).toBe(0);
    const totalRemaining = Object.values(sections).reduce((n, arr) => n + arr.length, 0);
    expect(totalRemaining).toBeGreaterThan(0);
    expect(totalRemaining).toBeLessThan(55);
    const meta = capped._truncated as Record<string, unknown>;
    expect(meta.kind).toBe('comprehension_pack');
    expect(Number(meta.omitted)).toBe(55 - totalRemaining);
    // totalTokens stays the sum of the remaining items.
    const tokenSum = Object.values(sections)
      .flat()
      .reduce((sum, it) => sum + Number((it as { tokens?: number }).tokens ?? 0), 0);
    expect(capped.totalTokens).toBe(tokenSum);
    expect(String(capped._hint)).toContain('Comprehension pack truncated');
    expect(String(capped._hint)).toContain('Narrow your request');
  });

  it('leaves edit-intent packs untouched', () => {
    const pack = { ...bigPack(), intent: 'refactor' };
    expect(capComprehensionPack(pack)).toBe(pack);
  });

  it('force:true applies the cap regardless of intent', () => {
    const pack = { ...bigPack(), intent: 'refactor' };
    const capped = capComprehensionPack(pack, { force: true }) as Record<string, unknown>;
    expect(capped.truncated).toBe(true);
  });

  it('leaves small comprehension packs untouched', () => {
    const pack = {
      intent: 'understand',
      sections: { primary: [{ name: 'a', tokens: 5, content: 'x' }], tests: [] },
      totalTokens: 5,
      truncated: false,
    };
    expect(capComprehensionPack(pack)).toBe(pack);
  });
});

describe('compactVerifyPatchResponse — unit', () => {
  it('returns passing results unchanged', () => {
    const ok = {
      ok: true,
      packId: 'p',
      attempt: 1,
      maxAttempts: 3,
      checks: [{ name: 'lint', ok: true, exitCode: 0 }],
      changedFiles: ['a.ts'],
      applied: false,
      next: 'apply',
    };
    expect(compactVerifyPatchResponse(ok)).toBe(ok);
  });

  it('keeps only failing checks and diagnostic fields on failure', () => {
    const failed = {
      ok: false,
      packId: 'p',
      attempt: 1,
      maxAttempts: 3,
      checks: [
        { name: 'passing', ok: true, exitCode: 0 },
        {
          name: 'failing',
          ok: false,
          exitCode: 1,
          failure: `SyntaxError: ${'x'.repeat(500)}`,
          stdout: 'should never leak',
        },
      ],
      changedFiles: ['a.ts', 'b.ts'],
      logRef: '/logs/verify-p.log',
      applied: false,
      next: 'fix',
    };
    const shaped = compactVerifyPatchResponse(failed) as Record<string, unknown>;
    expect(shaped.ok).toBe(false);
    expect(shaped.packId).toBe('p');
    expect(shaped.attempt).toBe(1);
    expect(shaped.maxAttempts).toBe(3);
    expect(shaped.next).toBe('fix');
    expect(shaped.applied).toBe(false);
    expect(shaped.logRef).toBe('/logs/verify-p.log');
    expect(shaped.changedFiles).toBeUndefined();
    const checks = shaped.checks as Array<Record<string, unknown>>;
    expect(checks).toHaveLength(1);
    expect(checks[0]).toMatchObject({ name: 'failing', ok: false, exitCode: 1 });
    expect(String(checks[0]!.failure).length).toBeLessThanOrEqual(241);
    expect(checks[0]!.stdout).toBeUndefined();
  });

  it('clips an oversized validation error', () => {
    const failed = {
      ok: false,
      packId: 'p',
      attempt: 0,
      maxAttempts: 3,
      error: `invalid path: ${'x'.repeat(1000)}`,
      applied: false,
      next: 'fix',
    };
    const shaped = compactVerifyPatchResponse(failed) as Record<string, unknown>;
    expect(String(shaped.error).length).toBeLessThanOrEqual(301);
    expect(shaped.checks).toBeUndefined();
  });

  it('trims an exhausted replay result too', () => {
    const replay = {
      ok: false,
      packId: 'p',
      attempt: 3,
      maxAttempts: 3,
      checks: [
        { name: 'ok-check', ok: true, exitCode: 0 },
        { name: 'bad-check', ok: false, exitCode: 2, failure: 'boom' },
      ],
      changedFiles: ['a.ts'],
      exhausted: true,
      applied: false,
      next: 'exhausted',
    };
    const shaped = compactVerifyPatchResponse(replay) as Record<string, unknown>;
    expect(shaped.exhausted).toBe(true);
    expect(shaped.changedFiles).toBeUndefined();
    expect((shaped.checks as Array<Record<string, unknown>>).map((c) => c.name)).toEqual([
      'bad-check',
    ]);
  });
});

describe('dedup stub wording', () => {
  it('reports repeated content-heavy reads as unchanged since last call', () => {
    const journal = new SessionJournal();
    const params = { symbol_id: 'src/a.ts::Foo#class' };
    journal.record('get_symbol', params, 1, {
      compactResult: { symbol_id: params.symbol_id, name: 'Foo', _result_count: 1 },
      resultTokens: 900,
    });
    const dup = journal.checkDuplicate('get_symbol', params);
    expect(dup?.action).toBe('dedup');
    expect(dup?.message).toContain('unchanged since last call, see earlier result');
    expect(dup?.message).toContain('may be capped');
    expect(dup?.message).toContain('Deduplicated');
    expect(dup?.compact_result?.name).toBe('Foo');
    expect(dup?.saved_tokens).toBe(900);
  });
});

// ─── Handler-level integration on a synthetic indexed project ──────────────

interface SyntheticHarness {
  tmp: string;
  tools: Record<string, { handler: Handler }>;
  batch: Handler;
  searchText: Handler;
  cleanup: () => void;
}

async function buildHarness(): Promise<SyntheticHarness> {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-result-caps-'));
  const src = path.join(tmp, 'src');
  fs.mkdirSync(src, { recursive: true });

  // 60 small functions → outline well above 2.5k chars.
  const manyLines: string[] = [];
  for (let i = 0; i < 60; i++) {
    const id = `outlineItem${String(i).padStart(2, '0')}`;
    manyLines.push(`export function ${id}(value: string): string { return value + "${i}"; }`);
  }
  fs.writeFileSync(path.join(src, 'many.ts'), `${manyLines.join('\n')}\n`, 'utf8');

  // One large symbol (~6k chars) → get_symbol cap.
  const bigLines = ['export function bigSymbol(): string {', '  const chunks: string[] = [];'];
  for (let i = 0; i < 120; i++) {
    bigLines.push(
      `  chunks.push("big-symbol-payload-${String(i).padStart(3, '0')}-${'z'.repeat(20)}");`,
    );
  }
  bigLines.push('  return chunks.join("");', '}', '');
  fs.writeFileSync(path.join(src, 'big-symbol.ts'), bigLines.join('\n'), 'utf8');

  // Eight symbols sharing one exact name across files → search default limit 5.
  for (let i = 0; i < 8; i++) {
    fs.writeFileSync(
      path.join(src, `match-${i}.ts`),
      `export function handleItem(): number { return ${i}; }\n`,
      'utf8',
    );
  }

  // Twelve textual matches → search_text default limit 5.
  const needleLines = ['export const needles = [];'];
  for (let i = 0; i < 12; i++) {
    needleLines.push(`// NEEDLE_MARKER occurrence ${i}`);
  }
  fs.writeFileSync(path.join(src, 'needles.ts'), `${needleLines.join('\n')}\n`, 'utf8');

  // Ten large widget functions → get_task_context comprehension pack >15k.
  const widgetNames = [
    'WidgetAlpha',
    'WidgetBeta',
    'WidgetGamma',
    'WidgetDelta',
    'WidgetEpsilon',
    'WidgetZeta',
    'WidgetEta',
    'WidgetTheta',
    'WidgetIota',
    'WidgetKappa',
    'WidgetLambda',
    'WidgetMu',
    'WidgetNu',
    'WidgetXi',
    'WidgetOmicron',
    'WidgetPi',
    'WidgetRho',
    'WidgetSigma',
    'WidgetTau',
    'WidgetUpsilon',
  ];
  for (const name of widgetNames) {
    const lines = [`export function ${name}(): string {`, '  const parts: string[] = [];'];
    for (let i = 0; i < 60; i++) {
      lines.push(
        `  parts.push("${name}-segment-${String(i).padStart(2, '0')}-${'q'.repeat(24)}");`,
      );
    }
    lines.push('  return parts.join("");', '}', '');
    fs.writeFileSync(path.join(src, `${name}.ts`), lines.join('\n'), 'utf8');
  }

  const store = createTestStore();
  const registry = new PluginRegistry();
  registry.registerLanguagePlugin(new TypeScriptLanguagePlugin());
  const config = { root: tmp, include: ['src/**/*.ts'], exclude: [], plugins: [] } as never;
  const pipeline = new IndexingPipeline(store, registry, config, tmp);
  const indexed = await pipeline.indexAll();
  if (indexed.errors > 0) throw new Error(`indexing errors: ${indexed.errors}`);

  const stripNulls = (_key: string, value: unknown) =>
    value === null || value === undefined ? undefined : value;
  const j = (v: unknown) => JSON.stringify(v, stripNulls);
  const baseCtx = {
    store,
    projectRoot: tmp,
    config: {},
    registry,
    embeddingService: null,
    vectorStore: null,
    reranker: null,
    rankingLedger: null,
    decisionStore: null,
    stateEngine: null,
    telemetrySink: null,
    topoStore: null,
    progress: null,
    aiProvider: null,
    journal: null,
    savings: {
      getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }),
      recordCall: () => undefined,
      recordActualTokens: () => undefined,
      recordFailedCall: () => undefined,
      getLatencyPerTool: () => ({}),
    },
    has: () => false,
    guardPath: () => null,
    j,
    jh: (_tool: string, v: unknown) => j(v),
    markExplored: () => undefined,
    onPipelineEvent: () => undefined,
  };

  const navServer = new McpServer({ name: 'nav-test', version: '0.0.0' });
  registerNavigationTools(navServer, baseCtx as unknown as ServerContext);
  const tools = (navServer as unknown as { _registeredTools: Record<string, { handler: Handler }> })
    ._registeredTools;

  // Capture batch + search_text via stub servers.
  let batch: Handler | undefined;
  const batchCtx: Record<string, unknown> = {
    ...baseCtx,
    toolHandlers: new Map<string, unknown>([
      ['get_outline', (a: Record<string, unknown>) => tools['get_outline']!.handler(a)],
      ['get_symbol', (a: Record<string, unknown>) => tools['get_symbol']!.handler(a)],
      ['search', (a: Record<string, unknown>) => tools['search']!.handler(a)],
    ]),
    deferredTools: new Map<string, unknown>(),
    _originalTool: (name: string, _description: string, _schema: unknown, handler: Handler) => {
      if (name === 'batch') batch = handler;
    },
  };
  const sessionServer = {
    tool: () => undefined,
    resource: () => undefined,
    prompt: () => undefined,
  };
  registerSessionTools(sessionServer as never, batchCtx as never);
  if (!batch) throw new Error('batch handler was not captured');

  const advancedTools: Array<{
    name: string;
    schemaShape: Record<string, z.ZodTypeAny>;
    handler: Handler;
  }> = [];
  const advancedServer = {
    tool: (
      name: string,
      _description: string,
      schemaShape: Record<string, z.ZodTypeAny>,
      handler: Handler,
    ) => {
      advancedTools.push({ name, schemaShape, handler });
    },
  } as unknown as Parameters<typeof registerAdvancedTools>[0];
  registerAdvancedTools(advancedServer, baseCtx as unknown as ServerContext);
  const searchTextTool = advancedTools.find((t) => t.name === 'search_text');
  if (!searchTextTool) throw new Error('search_text handler was not captured');

  return {
    tmp,
    tools,
    batch,
    searchText: searchTextTool.handler,
    cleanup: () => fs.rmSync(tmp, { recursive: true, force: true }),
  };
}

describe('result caps — MCP handler integration', () => {
  let h: SyntheticHarness;

  beforeAll(async () => {
    h = await buildHarness();
  });

  afterAll(() => {
    h.cleanup();
  });

  const callTool = async (name: string, args: Record<string, unknown>) => {
    const res = await h.tools[name]!.handler(args);
    const text = res.content?.[0]?.text ?? '';
    return { res, text, payload: JSON.parse(text) as Record<string, unknown> };
  };

  it('get_outline caps at 2.5k chars by default and opts out with detail_level:"full"', async () => {
    const capped = await callTool('get_outline', { path: 'src/many.ts' });
    expect(capped.text.length).toBeLessThanOrEqual(OUTLINE_CAP_CHARS);
    expect(capped.payload.truncated).toBe(true);
    expect((capped.payload.symbols as unknown[]).length).toBeLessThan(60);
    expect(Number((capped.payload._truncated as Record<string, unknown>).total)).toBe(60);
    expect(String(capped.payload._hint)).toContain('Outline truncated');
    expect((capped.payload._meta as Record<string, unknown>).verdict).toBe('partial');
    expect((capped.payload._meta as Record<string, unknown>).reasons).toContain(
      'results_truncated',
    );

    const full = await callTool('get_outline', { path: 'src/many.ts', detail_level: 'full' });
    expect(full.text.length).toBeGreaterThan(OUTLINE_CAP_CHARS);
    expect(full.payload.truncated).toBeUndefined();
    expect((full.payload.symbols as unknown[]).length).toBe(60);
  });

  it('get_outline leaves small files untouched', async () => {
    const small = await callTool('get_outline', { path: 'src/match-0.ts' });
    expect(small.payload.truncated).toBeUndefined();
    expect(small.text.length).toBeLessThan(OUTLINE_CAP_CHARS);
  });

  it('get_symbol caps source at 4k chars, keeps identity, and opts out with full:true', async () => {
    const capped = await callTool('get_symbol', { fqn: 'bigSymbol' });
    expect(capped.text.length).toBeLessThanOrEqual(SYMBOL_CAP_CHARS);
    expect(capped.payload.truncated).toBe(true);
    expect(capped.payload.symbol_id).toBe('src/big-symbol.ts::bigSymbol#function');
    expect(capped.payload.name).toBe('bigSymbol');
    expect(typeof capped.payload.line_start).toBe('number');
    expect(typeof capped.payload.line_end).toBe('number');
    expect(String(capped.payload.source)).toContain('truncated by trace-mcp response cap');
    expect(String(capped.payload._hint)).toContain('Source truncated');
    expect(String(capped.payload._hint)).toContain('full: true');
    expect((capped.payload._meta as Record<string, unknown>).verdict).toBe('partial');
    expect((capped.payload._meta as Record<string, unknown>).reasons).toContain(
      'results_truncated',
    );

    const full = await callTool('get_symbol', { fqn: 'bigSymbol', full: true });
    expect(full.text.length).toBeGreaterThan(SYMBOL_CAP_CHARS);
    expect(full.payload.truncated).toBeUndefined();
    expect(String(full.payload.source).length).toBeGreaterThan(SYMBOL_CAP_CHARS);
  });

  it('search defaults to 5 results and honors an explicit higher limit', async () => {
    const def = await callTool('search', { query: 'handleItem' });
    const items = def.payload.items as unknown[];
    expect(items.length).toBe(SEARCH_DEFAULT_LIMIT);
    expect(Number(def.payload.total)).toBeGreaterThanOrEqual(8);

    const wider = await callTool('search', { query: 'handleItem', limit: 20 });
    expect((wider.payload.items as unknown[]).length).toBe(8);
  });

  it('search_text defaults to 5 matches and honors max_results', async () => {
    const res = await h.searchText({
      query: 'NEEDLE_MARKER',
      grouping: 'flat',
      context_lines: 0,
    });
    const payload = JSON.parse(res.content[0]!.text) as {
      matches?: unknown[];
      total_matches?: number;
    };
    expect(payload.matches?.length).toBe(SEARCH_TEXT_DEFAULT_LIMIT);
    expect(payload.total_matches).toBe(SEARCH_TEXT_DEFAULT_LIMIT);

    const wider = await h.searchText({
      query: 'NEEDLE_MARKER',
      grouping: 'flat',
      context_lines: 0,
      max_results: 20,
    });
    const widerPayload = JSON.parse(wider.content[0]!.text) as { matches?: unknown[] };
    expect(widerPayload.matches?.length).toBe(12);
  });

  it('get_task_context caps comprehension packs at ~15k chars', async () => {
    const task =
      'explain how WidgetAlpha WidgetBeta WidgetGamma WidgetDelta WidgetEpsilon WidgetZeta WidgetEta WidgetTheta WidgetIota WidgetKappa WidgetLambda WidgetMu WidgetNu WidgetXi WidgetOmicron WidgetPi WidgetRho WidgetSigma WidgetTau WidgetUpsilon work together';
    const res = await h.tools['get_task_context']!.handler({
      task,
      token_budget: 100000,
      focus: 'deep',
      output_format: 'json',
    });
    const text = res.content[0]!.text;
    const payload = JSON.parse(text) as Record<string, unknown>;
    expect(payload.intent).toBe('understand');
    expect(payload.truncated, `pack length=${text.length}`).toBe(true);
    expect(text.length).toBeLessThanOrEqual(COMPREHENSION_PACK_CAP_CHARS);
    expect(String(payload._hint)).toContain('Comprehension pack truncated');
    expect(Object.prototype.hasOwnProperty.call(payload, '_truncated')).toBe(true);
  });

  it('get_task_context markdown carries the cap notice and metadata', async () => {
    const task =
      'explain how WidgetAlpha WidgetBeta WidgetGamma WidgetDelta WidgetEpsilon WidgetZeta WidgetEta WidgetTheta WidgetIota WidgetKappa WidgetLambda WidgetMu WidgetNu WidgetXi WidgetOmicron WidgetPi WidgetRho WidgetSigma WidgetTau WidgetUpsilon work together';
    const res = await h.tools['get_task_context']!.handler({
      task,
      token_budget: 100000,
      focus: 'deep',
      output_format: 'markdown',
    });
    const payload = JSON.parse(res.content[0]!.text) as Record<string, unknown>;
    expect(payload.format).toBe('markdown');
    expect(payload.truncated).toBe(true);
    expect((payload._truncated as Record<string, unknown>).kind).toBe('comprehension_pack');
    expect(String(payload._hint)).toContain('Comprehension pack truncated');
    const content = String(payload.content);
    expect(content).toContain('Context capped at ~');
    expect(content).toContain('output_format: \"json\"');
  });

  it('zero-index get_outline fallback reports results_truncated in _meta', async () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-zero-index-'));
    try {
      fs.mkdirSync(path.join(root, 'src'), { recursive: true });
      const lines = Array.from(
        { length: 50 },
        (_, i) =>
          `export function fallbackFn${String(i).padStart(2, '0')}(value: string): string { return value + "${i}"; }`,
      );
      fs.writeFileSync(path.join(root, 'src', 'fallback.ts'), `${lines.join('\n')}\n`);

      const store = createTestStore();
      const stripNulls = (_key: string, value: unknown) =>
        value === null || value === undefined ? undefined : value;
      const j = (v: unknown) => JSON.stringify(v, stripNulls);
      const server = new McpServer({ name: 'zero-index-test', version: '0.0.0' });
      registerNavigationTools(server, {
        store,
        projectRoot: root,
        config: {},
        registry: undefined,
        embeddingService: null,
        vectorStore: null,
        reranker: null,
        rankingLedger: null,
        decisionStore: null,
        topoStore: null,
        has: () => false,
        guardPath: () => null,
        j,
        jh: (_tool: string, v: unknown) => j(v),
        markExplored: () => undefined,
        markToolConsultation: () => undefined,
        onPipelineEvent: () => undefined,
        savings: { getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }) },
      } as unknown as ServerContext);
      const tools = (
        server as unknown as { _registeredTools: Record<string, { handler: Handler }> }
      )._registeredTools;
      const res = await tools['get_outline']!.handler({ path: 'src/fallback.ts' });
      const payload = JSON.parse(res.content[0]!.text) as Record<string, unknown>;
      expect(payload.truncated).toBe(true);
      expect((payload._truncated as Record<string, unknown>).kind).toBe('outline');
      expect(payload._meta).toMatchObject({ verdict: 'degraded' });
      const reasons = (payload._meta as Record<string, unknown>).reasons as string[];
      expect(reasons).toContain('results_truncated');
      expect(reasons).toContain('fallback_scan');
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('batch compacts repeated headers, keeps every entry, and preserves cap notices', async () => {
    const res = await h.batch({
      calls: [
        { tool: 'get_outline', args: { path: 'src/many.ts' } },
        { tool: 'get_outline', args: { path: 'src/match-0.ts' } },
        { tool: 'get_symbol', args: { fqn: 'bigSymbol' } },
        { tool: 'search', args: { query: 'handleItem' } },
      ],
    });
    const text = res.content[0]!.text;
    const payload = JSON.parse(text) as {
      batch_results: Array<{ tool: string; result: Record<string, unknown> }>;
    };
    expect(payload.batch_results).toHaveLength(4);
    expect(payload.batch_results.map((e) => e.tool)).toEqual([
      'get_outline',
      'get_outline',
      'get_symbol',
      'search',
    ]);

    for (const entry of payload.batch_results) {
      expect(entry.result._meta).toBeUndefined();
      expect(entry.result._freshness).toBeUndefined();
      expect(entry.result._hints).toBeUndefined();
    }
    // Capped outline/symbol keep their notices in batch form.
    const cappedOutline = payload.batch_results[0]!.result;
    expect(cappedOutline.truncated).toBe(true);
    expect(cappedOutline._truncated).toBeDefined();
    expect(String(cappedOutline._hint)).toContain('Outline truncated');

    const cappedSymbol = payload.batch_results[2]!.result;
    expect(cappedSymbol.truncated).toBe(true);
    expect(String(cappedSymbol._hint)).toContain('Source truncated');

    // Search keeps all items returned by its own call, minus repeated headers.
    const searchResult = payload.batch_results[3]!.result;
    expect((searchResult.items as unknown[]).length).toBe(SEARCH_DEFAULT_LIMIT);
    expect(searchResult.total).toBeGreaterThanOrEqual(8);
  });
});
