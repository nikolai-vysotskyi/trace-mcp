/**
 * Payload-budget and natural-language recall regressions on the 8-file
 * reference app (Nokia 3310 Lite: index.html, style.css, six src/*.js files).
 *
 * The fixture is copied to a temp directory and indexed into an in-memory
 * store, mirroring the benchmark's isolated run. The 5-call batch set in the
 * benchmark had a production baseline of 39,391 chars; the compact batch
 * projection must keep navigation batches well below it while preserving the
 * fields needed to edit a symbol (identity, name, outline signature, line
 * range, source).
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { CssLanguagePlugin } from '../../src/indexer/plugins/language/css/index.js';
import { HtmlLanguagePlugin } from '../../src/indexer/plugins/language/html/index.js';
import { JsonLanguagePlugin } from '../../src/indexer/plugins/language/json-lang/index.js';
import { MarkdownLanguagePlugin } from '../../src/indexer/plugins/language/markdown/index.js';
import { TypeScriptLanguagePlugin } from '../../src/indexer/plugins/language/typescript/index.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import type { MetaContext, ServerContext } from '../../src/server/types.js';
import type { Store } from '../../src/db/store.js';
import { registerNavigationTools } from '../../src/tools/register/navigation.js';
import { registerSessionTools } from '../../src/tools/register/session.js';
import { metaCtx } from '../../src/tools/register/__tests__/_capture-tools.js';
import { createTestStore } from '../test-utils.js';

const FIXTURE_DIR = path.resolve(__dirname, '../../rust/fixtures/reference-app');

interface HandlerResponse {
  content?: Array<{ type: string; text: string }>;
  isError?: boolean;
}
type ToolHandler = (args: Record<string, unknown>) => Promise<HandlerResponse>;

describe('reference-app payload budgets and search recall', () => {
  let tmpProject: string;
  let store: Store;
  let navTools: Record<string, { handler: ToolHandler }>;
  let batchHandler: ToolHandler;

  const callNav = async (tool: string, args: Record<string, unknown>) => {
    const response = await navTools[tool]!.handler(args);
    const text = response.content?.[0]?.text ?? '';
    return { response, text, payload: JSON.parse(text) as Record<string, unknown> };
  };

  const runBatch = async (calls: Array<{ tool: string; args: Record<string, unknown> }>) => {
    const response = await batchHandler({ calls });
    const text = response.content?.[0]?.text ?? '';
    return { text, payload: JSON.parse(text) as Record<string, unknown> };
  };

  beforeAll(async () => {
    tmpProject = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-mcp-refapp-'));
    fs.cpSync(FIXTURE_DIR, tmpProject, { recursive: true });

    store = createTestStore();
    const registry = new PluginRegistry();
    for (const Plugin of [
      TypeScriptLanguagePlugin,
      HtmlLanguagePlugin,
      CssLanguagePlugin,
      MarkdownLanguagePlugin,
      JsonLanguagePlugin,
    ]) {
      registry.registerLanguagePlugin(new Plugin());
    }
    const config = {
      root: tmpProject,
      include: ['src/**/*.js', '*.html', '*.css', '*.md', '*.json'],
      exclude: ['node_modules/**', '.trace-mcp/**'],
      plugins: [],
    } as never;
    const pipeline = new IndexingPipeline(store, registry, config, tmpProject);
    const result = await pipeline.indexAll();
    expect(result.errors).toBe(0);

    // Mirror the server's JSON helpers, which strip null/undefined fields.
    const stripNulls = (_key: string, value: unknown) =>
      value === null || value === undefined ? undefined : value;
    const ctx = metaCtx({
      store,
      projectRoot: tmpProject,
      config: {},
      j: (value: unknown) => JSON.stringify(value, stripNulls),
      jh: (_tool: string, value: unknown) => JSON.stringify(value, stripNulls),
      savings: {
        getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }),
        recordCall: () => undefined,
        recordActualTokens: () => undefined,
        recordFailedCall: () => undefined,
      },
    }) as unknown as Record<string, unknown>;

    const navServer = new McpServer({ name: 'nav-test', version: '0.0.0' });
    registerNavigationTools(navServer, ctx as unknown as ServerContext);
    navTools = (
      navServer as unknown as {
        _registeredTools: Record<string, { handler: ToolHandler }>;
      }
    )._registeredTools;

    let capturedBatch: ToolHandler | undefined;
    ctx._originalTool = (
      name: string,
      _description: string,
      _schema: unknown,
      handler: ToolHandler,
    ) => {
      if (name === 'batch') capturedBatch = handler;
    };
    ctx.toolHandlers = new Map<string, unknown>([
      [
        'get_outline',
        async (args: Record<string, unknown>) => navTools['get_outline']!.handler(args),
      ],
      [
        'get_symbol',
        async (args: Record<string, unknown>) => navTools['get_symbol']!.handler(args),
      ],
    ]);
    const sessionServer = {
      tool: () => undefined,
      resource: () => undefined,
      prompt: () => undefined,
    };
    registerSessionTools(sessionServer as never, ctx as unknown as MetaContext);
    if (!capturedBatch) throw new Error('batch tool was not registered');
    batchHandler = capturedBatch;
  });

  afterAll(() => {
    fs.rmSync(tmpProject, { recursive: true, force: true });
  });

  describe('natural-language search recall', () => {
    it('relaxes a multi-term query that exact AND FTS cannot satisfy', async () => {
      const { payload } = await callNav('search', {
        query: 'snake ringtone sound',
        limit: 40,
      });
      expect(payload.search_mode).toBe('fts_relaxed');
      const items = payload.items as Array<Record<string, unknown>>;
      expect(items.length).toBeGreaterThanOrEqual(3);
      const names = items.map((item) => item.name);
      expect(names).toEqual(expect.arrayContaining(['SnakeGame', 'RingtonePlayer', 'RINGTONES']));
      const meta = payload._meta as Record<string, unknown>;
      expect(meta.relaxed).toEqual({
        strategy: 'or_prefix',
        query: '"snake"* OR "ringtone"* OR "sound"*',
      });
    });

    it('keeps exact single-term queries on the precise fts path', async () => {
      const { payload } = await callNav('search', { query: 'SnakeGame' });
      expect(payload.search_mode).toBe('fts');
      const meta = payload._meta as Record<string, unknown>;
      expect(meta.relaxed).toBeUndefined();
      const items = payload.items as Array<Record<string, unknown>>;
      expect(items[0]?.name).toBe('SnakeGame');
    });

    it('returns structured evidence with relaxed-pass guidance on a true miss', async () => {
      const { payload } = await callNav('search', { query: 'zzz_nonexistent_zzz' });
      expect(payload.items).toEqual([]);
      const evidence = payload.evidence as Record<string, unknown>;
      expect(evidence.verdict).toBe('not_found');
      expect(evidence.suggestion).toContain('relaxed OR/prefix');
      expect(evidence.suggestion).toContain('fuzzy=true');
      expect(evidence.suggestion).toContain('search_text');
    });
  });

  describe('task context pack (get_task_context)', () => {
    const prompt = 'add difficulty levels to Snake game and save high score in localStorage';

    it('assembles a non-empty budgeted pack for a natural-language prompt', async () => {
      const { payload, text } = await callNav('get_task_context', {
        task: prompt,
        token_budget: 8000,
      });
      expect(payload.intent).toBe('new_feature');
      expect(payload.truncated).toBe(false);
      expect(payload.totalTokens as number).toBeGreaterThan(0);
      expect(payload.totalTokens as number).toBeLessThanOrEqual(8000);
      const sections = payload.sections as Record<string, Array<Record<string, unknown>>>;
      const primary = sections.primary ?? [];
      expect(primary.length).toBeGreaterThanOrEqual(2);
      expect(primary.map((item) => item.name)).toContain('SnakeGame');
      const allItems = Object.values(sections).flat();
      for (const item of allItems) {
        expect(typeof item.content).toBe('string');
        expect((item.content as string).length).toBeGreaterThan(0);
        expect(typeof item.filePath).toBe('string');
        expect(item.tokens as number).toBeGreaterThan(0);
      }
      const sectionTokens = allItems.reduce((sum, item) => sum + (item.tokens as number), 0);
      expect(payload.totalTokens).toBe(sectionTokens);
      expect(text.length).toBeLessThanOrEqual(16_000);
    });

    it('renders the assembled pack as markdown instead of an empty header stub', async () => {
      const { payload, text } = await callNav('get_task_context', {
        task: prompt,
        output_format: 'markdown',
        token_budget: 8000,
      });
      expect(payload.format).toBe('markdown');
      const content = payload.content as string;
      expect(content.startsWith(`# Task context: ${prompt}`)).toBe(true);
      expect(content).toContain('_Detected task type: new_feature_');
      expect(content).toContain('## Primary Symbols');
      expect(content).toContain('`SnakeGame`');
      expect(content).toContain('```javascript');
      expect(content.length).toBeGreaterThan(2_000);
      expect(text.length).toBeLessThanOrEqual(16_000);
    });

    it('falls back to a top-level overview for Russian task text', async () => {
      const { payload } = await callNav('get_task_context', {
        task: 'Добавь уровни сложности в Змейку и сохрани рекорд в localStorage',
        token_budget: 4000,
      });
      expect(payload.totalTokens as number).toBeGreaterThan(0);
      expect(payload.totalTokens as number).toBeLessThanOrEqual(4000);
      const primary =
        (payload.sections as Record<string, Array<Record<string, unknown>>>).primary ?? [];
      expect(primary.length).toBeGreaterThan(0);
      expect(primary.map((item) => item.name)).toContain('SnakeGame');
      expect(primary.every((item) => (item.filePath as string).length > 0)).toBe(true);
    });

    it('matches camelCase and snake_case symbol tokens via prefix FTS', async () => {
      const { payload } = await callNav('get_task_context', {
        task: 'SnakeGame handle_key save_score',
        token_budget: 4000,
      });
      const sections = payload.sections as Record<string, Array<Record<string, unknown>>>;
      const names = Object.values(sections)
        .flat()
        .map((item) => String(item.name));
      expect(names).toContain('SnakeGame');
      expect(names.some((name) => /^handle/i.test(name))).toBe(true);
      expect(payload.totalTokens as number).toBeGreaterThan(0);
    });
  });

  describe('batch output shaping', () => {
    const outlineBatch = {
      calls: ['src/main.js', 'src/audio.js', 'src/lcd.js', 'src/input.js', 'src/sms.js'].map(
        (file) => ({ tool: 'get_outline', args: { path: file } }),
      ),
    };
    const symbolBatch = (fqns: string[]) => ({
      calls: fqns.map((fqn) => ({ tool: 'get_symbol', args: { fqn } })),
    });
    const symbolBatches = [
      symbolBatch([
        'drawSnake',
        'drawSms',
        'drawRingtone',
        'renderPanel',
        'setMode',
        'handleAction',
        'handleKey',
        'frame',
        'ensureSnakeLoop',
        'stopSnakeLoop',
      ]),
      symbolBatch([
        'src/audio.js::RINGTONES#variable',
        'src/audio.js::RingtonePlayer::constructor#method',
        'src/audio.js::RingtonePlayer::play#method',
        'src/audio.js::RingtonePlayer::stop#method',
        'src/audio.js::RingtonePlayer::#tone#method',
        'src/audio.js::RingtonePlayer::#finish#method',
        'describeRingtone',
        'src/audio.js::RingtonePlayer::getRingtones#method',
      ]),
      symbolBatch(['normalizeKey', 'bindInput']),
    ];

    it('keeps outline batches compact while preserving signatures, names, and line ranges', async () => {
      const { text, payload } = await runBatch(outlineBatch.calls);
      // Signatures are retained (not derivable from symbolId; outline is
      // "signatures only, no bodies"), which puts this batch at ~6.9k chars.
      expect(text.length).toBeLessThanOrEqual(7_200);
      const results = payload.batch_results as Array<Record<string, unknown>>;
      expect(results).toHaveLength(5);
      for (const entry of results) {
        const result = entry.result as Record<string, unknown>;
        expect(result._meta).toBeUndefined();
        expect(result._freshness).toBeUndefined();
        expect(result._hints).toBeUndefined();
        expect(typeof result.path).toBe('string');
        for (const row of result.symbols as Array<Record<string, unknown>>) {
          if (typeof row.symbolId !== 'string') continue; // minimal rows pass through
          expect(typeof row.name).toBe('string');
          expect(typeof row.lineStart).toBe('number');
          expect(typeof row.lineEnd).toBe('number');
          expect(row.lineEnd as number).toBeGreaterThanOrEqual(row.lineStart as number);
          expect(row.fqn).toBeUndefined();
          expect(row.kind).toBeUndefined();
          // Signature is not encoded in symbolId and is what an outline is for.
          expect(typeof row.signature).toBe('string');
          expect((row.signature as string).length).toBeGreaterThan(0);
        }
      }
    });

    it('keeps symbol batches edit-sufficient and drops advisory metadata', async () => {
      let total = 0;
      for (const batch of symbolBatches) {
        const { text, payload } = await runBatch(batch.calls);
        total += text.length;
        const results = payload.batch_results as Array<Record<string, unknown>>;
        expect(results).toHaveLength(batch.calls.length);
        for (const entry of results) {
          expect(entry.error, JSON.stringify(entry)).toBeUndefined();
          const result = entry.result as Record<string, unknown>;
          expect(typeof result.symbol_id).toBe('string');
          expect(typeof result.name).toBe('string');
          expect((result.name as string).length).toBeGreaterThan(0);
          // `file` is the prefix of `symbol_id`, so the batch row omits it.
          expect(result.file).toBeUndefined();
          expect(typeof result.line_start).toBe('number');
          expect(typeof result.line_end).toBe('number');
          expect(typeof result.source).toBe('string');
          expect((result.source as string).length).toBeGreaterThan(0);
          expect(result._meta).toBeUndefined();
          expect(result._freshness).toBeUndefined();
          expect(result._hints).toBeUndefined();
          expect(result.fqn).toBeUndefined();
          expect(result.signature).toBeUndefined();
          expect(Object.keys(result).sort()).toEqual(
            expect.arrayContaining(['line_end', 'line_start', 'name', 'source', 'symbol_id']),
          );
        }
      }
      expect(total).toBeLessThanOrEqual(12_800);
    });

    it('single get_symbol and get_outline drop advisory metadata', async () => {
      const symbol = await callNav('get_symbol', { fqn: 'Lcd' });
      expect(symbol.payload._meta).toMatchObject({ verdict: 'found', reasons: [] });
      expect(typeof symbol.payload._meta.coverage).toBe('object');
      expect(symbol.payload._hints).toBeUndefined();
      expect(symbol.payload._freshness).toBe('fresh');
      expect(typeof symbol.payload.source).toBe('string');
      expect(symbol.text.length).toBeLessThanOrEqual(1_600);

      const outline = await callNav('get_outline', { path: 'src/main.js' });
      expect(outline.payload._meta).toMatchObject({ verdict: 'found', reasons: [] });
      expect(outline.payload._freshness).toBe('fresh');
      for (const row of outline.payload.symbols as Array<Record<string, unknown>>) {
        expect(row.symbolId).toBeDefined();
        expect(row.signature).toBeDefined();
        expect(row.fqn).toBeUndefined();
      }
      expect(outline.text.length).toBeLessThanOrEqual(2_200);
    });
  });
});
