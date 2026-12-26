import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, beforeAll, describe, expect, it } from 'vitest';
import type { TraceMcpConfig } from '../../src/config.js';
import type { Store } from '../../src/db/store.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { PhpLanguagePlugin } from '../../src/indexer/plugins/language/php/index.js';
import { TypeScriptLanguagePlugin } from '../../src/indexer/plugins/language/typescript/index.js';
import { VueLanguagePlugin } from '../../src/indexer/plugins/language/vue/index.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import type { ServerContext } from '../../src/server/types.js';
import { registerFrameworkTools } from '../../src/tools/register/framework.js';
import { registerLookupTools } from '../../src/tools/register/navigation/lookup-tools.js';
import { registerSearchTools } from '../../src/tools/register/navigation/search-tools.js';
import { createTestStore, createTmpDir, removeTmpDir } from '../test-utils.js';

type Handler = (
  args: Record<string, unknown>,
  extra?: unknown,
) => Promise<{ content: Array<{ type: string; text: string }>; isError?: boolean }>;

function captureServer(): { server: unknown; tools: Map<string, Handler> } {
  const tools = new Map<string, Handler>();
  const server = {
    tool: (name: string, _description: string, _shape: unknown, handler: Handler) => {
      tools.set(name, handler);
    },
  };
  return { server, tools };
}

function baseCtx(
  store: Store,
  projectRoot: string,
  overrides: Record<string, unknown> = {},
): ServerContext {
  return {
    store,
    projectRoot,
    guardPath: () => null,
    j: (v: unknown) => JSON.stringify(v),
    jh: (_tool: string, v: unknown) => JSON.stringify(v),
    markExplored: () => {},
    markToolConsultation: () => {},
    decisionStore: null,
    embeddingService: null,
    vectorStore: null,
    reranker: null,
    topoStore: null,
    rankingLedger: null,
    has: () => false,
    config: { include: ['**/*'], exclude: ['node_modules/**', '.git/**'] },
    registry: { getLanguagePluginForFile: () => ({}) },
    ...overrides,
  } as unknown as ServerContext;
}

function parse(result: {
  content: Array<{ type: string; text: string }>;
}): Record<string, unknown> {
  return JSON.parse(result.content[0].text) as Record<string, unknown>;
}

function meta(payload: Record<string, unknown>): Record<string, unknown> {
  return payload._meta as Record<string, unknown>;
}

function writeDiskFile(root: string, rel: string, content: string): string {
  const abs = path.join(root, rel);
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, content, 'utf-8');
  return abs;
}

function addFreshFile(
  store: Store,
  root: string,
  rel: string,
  language: string | null,
  content: string,
): number {
  const abs = writeDiskFile(root, rel, content);
  return store.insertFile(rel, language, null, null, null, Math.floor(fs.statSync(abs).mtimeMs));
}

function addSymbol(
  store: Store,
  root: string,
  rel: string,
  language: string,
  name: string,
  content?: string,
): { nodeId: number; symbolId: string } {
  const body = content ?? `// ${name}\nexport function ${name}() {}\n`;
  const existing = store.getFile(rel);
  const fileId = existing?.id ?? addFreshFile(store, root, rel, language, body);
  const symbolId = `${rel}::${name}#function`;
  const dbId = store.insertSymbol(fileId, {
    symbolId,
    name,
    kind: 'function' as never,
    fqn: `${rel}::${name}`,
    byteStart: 0,
    byteEnd: body.length,
    lineStart: 1,
    lineEnd: 2,
  });
  return { nodeId: store.getNodeId('symbol', dbId)!, symbolId };
}

function addCallEdges(
  store: Store,
  root: string,
  language: string,
  ext: string,
  count: number,
  resolvedCount: number,
): void {
  const sink = addSymbol(store, root, `src/sink${ext}`, language, 'sink');
  for (let i = 0; i < count; i++) {
    const src = addSymbol(store, root, `src/caller${i}${ext}`, language, `caller${i}`);
    store.insertEdge(
      src.nodeId,
      sink.nodeId,
      'calls',
      true,
      undefined,
      false,
      i < resolvedCount ? 'ast_resolved' : 'text_matched',
    );
  }
}

const cleanup: Array<{ store: Store; root?: string }> = [];

function tracked(store: Store, root?: string): { store: Store; root: string } {
  const actualRoot = root ?? createTmpDir('trace-mcp-verdict-');
  cleanup.push({ store, root: actualRoot });
  return { store, root: actualRoot };
}

afterEach(() => {
  for (const entry of cleanup.splice(0)) {
    try {
      entry.store.db.close();
    } catch {
      /* already closed */
    }
    if (entry.root) removeTmpDir(entry.root);
  }
});

// ── search ─────────────────────────────────────────────────────────────────

describe('search — _meta.verdict', () => {
  const FIXTURE_DIR = path.resolve(__dirname, '../fixtures/no-framework');
  let store: Store;
  let tools: Map<string, Handler>;

  beforeAll(async () => {
    store = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerLanguagePlugin(new TypeScriptLanguagePlugin());
    registry.registerLanguagePlugin(new VueLanguagePlugin());
    const config = {
      root: FIXTURE_DIR,
      include: ['app/**/*.php', 'src/**/*.ts', 'components/**/*.vue'],
      exclude: ['vendor/**', 'node_modules/**'],
      plugins: [],
    } as TraceMcpConfig;
    await new IndexingPipeline(store, registry, config, FIXTURE_DIR).indexAll();
    const captured = captureServer();
    registerSearchTools(captured.server as never, baseCtx(store, FIXTURE_DIR, { registry }));
    tools = captured.tools;
  });

  function call(args: Record<string, unknown>) {
    return tools.get('search')!(args);
  }

  it('found', async () => {
    // Explicit higher limit: the default result cap (5) would make the
    // fixture's User matches report `partial` / results_truncated.
    const payload = parse(await call({ query: 'User', limit: 50 }));
    expect(meta(payload).verdict).toBe('found');
    expect(meta(payload).reasons).toEqual([]);
    expect((meta(payload).coverage as Record<string, unknown>).indexed_files).toBeGreaterThan(0);
  });

  it('confident absent', async () => {
    const payload = parse(await call({ query: 'zzzxyznonexistent999' }));
    expect(meta(payload).verdict).toBe('absent');
    expect(meta(payload).reasons).toEqual(['no_match']);
  });

  it('partial when the limit caps the result set', async () => {
    const payload = parse(await call({ query: 'User', limit: 1 }));
    expect((payload.items as unknown[]).length).toBe(1);
    expect(meta(payload).verdict).toBe('partial');
    expect(meta(payload).reasons).toEqual(['results_truncated']);
  });

  it('partial when a named retriever is limit-capped', async () => {
    const payload = parse(await call({ query: 'User', retriever: 'lexical', limit: 1 }));
    expect(payload.retriever).toBe('lexical');
    expect((payload.items as unknown[]).length).toBe(1);
    expect(meta(payload).verdict).toBe('partial');
    expect(meta(payload).reasons).toEqual(['results_truncated']);
  });

  it('minimal detail keeps verdict+reasons and drops coverage', async () => {
    const payload = parse(await call({ query: 'User', limit: 50, detail_level: 'minimal' }));
    expect(meta(payload).verdict).toBe('found');
    expect(meta(payload).reasons).toEqual([]);
    expect(meta(payload).coverage).toBeUndefined();
  });

  it('toon output still carries the verdict fields', async () => {
    const result = await call({ query: 'User', output_format: 'toon' });
    expect(result.content[0].text).toContain('verdict');
  });

  it('degraded on an empty index via the zero-index fallback', async () => {
    const { store: emptyStore, root } = tracked(createTestStore());
    writeDiskFile(root, 'src/needle.ts', 'export const needleToken = 1;\n');
    const captured = captureServer();
    registerSearchTools(captured.server as never, baseCtx(emptyStore, root));
    const payload = parse(await captured.tools.get('search')!({ query: 'needleToken' }));
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['index_empty', 'fallback_scan']);
    expect(meta(payload).coverage).toMatchObject({
      indexed_files: 0,
      fallback_scan: true,
    });
  });

  it('degraded on a partial index (failed file)', async () => {
    const { store: partialStore, root } = tracked(createTestStore());
    const fileId = addFreshFile(
      partialStore,
      root,
      'src/broken.ts',
      'typescript',
      'export const x = 1;\n',
    );
    partialStore.db.prepare("UPDATE files SET status = 'error' WHERE id = ?").run(fileId);
    const captured = captureServer();
    registerSearchTools(captured.server as never, baseCtx(partialStore, root));
    const payload = parse(await captured.tools.get('search')!({ query: 'nothingMatchesThis' }));
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['index_partial']);
    expect(meta(payload).coverage).toMatchObject({ error_files: 1 });
  });
});

// ── get_symbol ──────────────────────────────────────────────────────────────

describe('get_symbol — _meta.verdict', () => {
  function setup() {
    const store = createTestStore();
    const root = createTmpDir('trace-mcp-verdict-symbol-');
    cleanup.push({ store, root });
    const content = 'function compute(a) {\n  return a + 1;\n}\nfunction other() {}\n';
    const fileId = addFreshFile(store, root, 'src/math.ts', 'typescript', content);
    store.insertSymbol(fileId, {
      symbolId: 'src/math.ts::compute#function',
      name: 'compute',
      kind: 'function' as never,
      fqn: 'compute',
      byteStart: 0,
      byteEnd: content.indexOf('function other'),
      lineStart: 1,
      lineEnd: 3,
    });
    const captured = captureServer();
    registerLookupTools(
      captured.server as never,
      baseCtx(store, root, {
        registry: {
          getLanguagePluginForFile: () => ({ extractSymbols: () => ({ isOk: () => true }) }),
        },
      }),
    );
    return { store, root, content, tools: captured.tools, fileId };
  }

  function call(tools: Map<string, Handler>, args: Record<string, unknown>) {
    return tools.get('get_symbol')!(args);
  }

  it('found', async () => {
    const { tools } = setup();
    const payload = parse(await call(tools, { symbol_id: 'src/math.ts::compute#function' }));
    expect(meta(payload).verdict).toBe('found');
    expect(meta(payload).reasons).toEqual([]);
    expect((meta(payload).coverage as Record<string, unknown>).indexed_files).toBe(1);
  });

  it('partial when max_lines truncates the source', async () => {
    const { tools } = setup();
    const payload = parse(
      await call(tools, { symbol_id: 'src/math.ts::compute#function', max_lines: 1 }),
    );
    expect(payload.truncated).toBe(true);
    expect(meta(payload).verdict).toBe('partial');
    expect(meta(payload).reasons).toEqual(['results_truncated']);
  });

  it('confident absent for a missing symbol on a healthy index', async () => {
    const { tools } = setup();
    const result = await call(tools, { symbol_id: 'src/math.ts::missing#function' });
    expect(result.isError).toBe(true);
    const payload = parse(result);
    expect(meta(payload).verdict).toBe('absent');
    expect(meta(payload).reasons).toEqual(['no_match']);
  });

  it('degraded with symbol_ambiguous when the input matches multiple symbols', async () => {
    const store = createTestStore();
    const root = createTmpDir('trace-mcp-verdict-ambiguous-');
    cleanup.push({ store, root });
    addSymbol(store, root, 'src/a.ts', 'typescript', 'dupe');
    addSymbol(store, root, 'src/b.ts', 'typescript', 'dupe');
    const captured = captureServer();
    registerLookupTools(captured.server as never, baseCtx(store, root));
    const result = await captured.tools.get('get_symbol')!({ fqn: 'dupe' });
    expect(result.isError).toBe(true);
    const payload = parse(result);
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['symbol_ambiguous']);
    expect(Array.isArray((payload.error as Record<string, unknown>).suggestions)).toBe(true);
  });

  it('degraded on an empty index', async () => {
    const { store, root } = tracked(createTestStore());
    const captured = captureServer();
    registerLookupTools(captured.server as never, baseCtx(store, root));
    const result = await captured.tools.get('get_symbol')!({ symbol_id: 'Foo' });
    expect(result.isError).toBe(true);
    expect(meta(parse(result))).toMatchObject({
      verdict: 'degraded',
      reasons: ['index_empty'],
    });
  });

  it('degraded when the file exists on disk but is not indexed', async () => {
    const store = createTestStore();
    const root = createTmpDir('trace-mcp-verdict-not-indexed-');
    cleanup.push({ store, root });
    addSymbol(store, root, 'src/known.ts', 'typescript', 'known');
    writeDiskFile(root, 'src/new.ts', 'export class Thing {}\n');
    const captured = captureServer();
    registerLookupTools(captured.server as never, baseCtx(store, root));
    const result = await captured.tools.get('get_symbol')!({
      symbol_id: 'src/new.ts::Thing#class',
    });
    expect(result.isError).toBe(true);
    const payload = parse(result);
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['not_indexed']);
  });
});

// ── get_outline ─────────────────────────────────────────────────────────────

describe('get_outline — _meta.verdict', () => {
  function setup() {
    const store = createTestStore();
    const root = createTmpDir('trace-mcp-verdict-outline-');
    cleanup.push({ store, root });
    const content = 'export function alpha() { return 1; }\n';
    const fileId = addFreshFile(store, root, 'src/alpha.ts', 'typescript', content);
    store.insertSymbol(fileId, {
      symbolId: 'src/alpha.ts::alpha#function',
      name: 'alpha',
      kind: 'function' as never,
      fqn: 'alpha',
      byteStart: 0,
      byteEnd: content.length,
      lineStart: 1,
      lineEnd: 1,
    });
    const captured = captureServer();
    const registry = {
      getLanguagePluginForFile: (filePath: string) =>
        filePath.endsWith('.xyz') ? undefined : { extractSymbols: () => ({ isOk: () => true }) },
    };
    registerLookupTools(captured.server as never, baseCtx(store, root, { registry }));
    return { store, root, tools: captured.tools, registry };
  }

  function call(tools: Map<string, Handler>, args: Record<string, unknown>) {
    return tools.get('get_outline')!(args);
  }

  it('found', async () => {
    const { tools } = setup();
    const payload = parse(await call(tools, { path: 'src/alpha.ts' }));
    expect(meta(payload).verdict).toBe('found');
    expect(meta(payload).reasons).toEqual([]);
    expect((meta(payload).coverage as Record<string, unknown>).indexed_files).toBe(1);
  });

  it('confident absent for an indexed file with no symbols', async () => {
    const { store, root, tools } = setup();
    addFreshFile(store, root, 'src/empty.ts', 'typescript', '// no declarations\n');
    const payload = parse(await call(tools, { path: 'src/empty.ts' }));
    expect(meta(payload).verdict).toBe('absent');
    expect(meta(payload).reasons).toEqual(['no_match']);
  });

  it('minimal detail keeps only verdict+reasons', async () => {
    const { tools } = setup();
    const payload = parse(await call(tools, { path: 'src/alpha.ts', detail_level: 'minimal' }));
    expect(meta(payload)).toEqual({ verdict: 'found', reasons: [] });
  });

  it('degraded with unsupported_language for a file with no parser support', async () => {
    const { store, root, tools } = setup();
    addFreshFile(store, root, 'src/blob.xyz', 'unknown', 'opaque\n');
    const payload = parse(await call(tools, { path: 'src/blob.xyz' }));
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['unsupported_language']);
  });

  it('degraded on an empty index via fallback extraction', async () => {
    const { store, root } = tracked(createTestStore());
    writeDiskFile(root, 'src/fixture.ts', 'export function fixture() { return 1; }\n');
    const captured = captureServer();
    registerLookupTools(captured.server as never, baseCtx(store, root));
    const payload = parse(await captured.tools.get('get_outline')!({ path: 'src/fixture.ts' }));
    expect(payload.fallback).toBe(true);
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['index_empty', 'fallback_scan']);
  });

  it('degraded when the file exists on disk but is not indexed', async () => {
    const store = createTestStore();
    const root = createTmpDir('trace-mcp-verdict-outline-miss-');
    cleanup.push({ store, root });
    addFreshFile(store, root, 'src/known.ts', 'typescript', 'export const k = 1;\n');
    writeDiskFile(root, 'src/other.ts', 'export function other() { return 2; }\n');
    const captured = captureServer();
    registerLookupTools(captured.server as never, baseCtx(store, root));
    const payload = parse(await captured.tools.get('get_outline')!({ path: 'src/other.ts' }));
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['not_indexed', 'fallback_scan']);
  });

  it('degraded on a partial index for an empty file', async () => {
    const { store, root, tools, fileIdHolder } = { ...setup(), fileIdHolder: null };
    const fileId = addFreshFile(store, root, 'src/broken.ts', 'typescript', '// broken\n');
    store.db.prepare("UPDATE files SET status = 'error' WHERE id = ?").run(fileId);
    const payload = parse(await call(tools, { path: 'src/broken.ts' }));
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['index_partial']);
    expect(fileIdHolder).toBeNull();
  });
});

// ── find_usages ─────────────────────────────────────────────────────────────

describe('find_usages — _meta.verdict', () => {
  function setup(seed?: (store: Store, root: string) => void) {
    const store = createTestStore();
    const root = createTmpDir('trace-mcp-verdict-usages-');
    cleanup.push({ store, root });
    store.ensureEdgeType('calls', 'code', 'Function calls');
    store.ensureEdgeType('references', 'code', 'Symbol references');
    if (seed) {
      seed(store, root);
    } else {
      const target = addSymbol(store, root, 'src/math.ts', 'typescript', 'compute');
      const caller = addSymbol(store, root, 'src/caller.ts', 'typescript', 'runJob');
      store.insertEdge(
        caller.nodeId,
        target.nodeId,
        'calls',
        true,
        undefined,
        false,
        'ast_resolved',
      );
    }
    const captured = captureServer();
    registerFrameworkTools(captured.server as never, baseCtx(store, root));
    return { store, root, tools: captured.tools };
  }

  function call(tools: Map<string, Handler>, args: Record<string, unknown>) {
    return tools.get('find_usages')!(args);
  }

  it('found', async () => {
    const { tools } = setup();
    const payload = parse(await call(tools, { symbol_id: 'src/math.ts::compute#function' }));
    expect(meta(payload).verdict).toBe('found');
    expect(meta(payload).reasons).toEqual([]);
  });

  it('reports index_stale when repo HEAD moved even with references', async () => {
    const { store, root, tools } = setup();
    execFileSync('git', ['init', '-q'], { cwd: root });
    execFileSync(
      'git',
      [
        '-c',
        'user.name=Test',
        '-c',
        'user.email=test@example.com',
        'commit',
        '--allow-empty',
        '-q',
        '-m',
        'init',
      ],
      { cwd: root },
    );
    store.setRepoMetadata('index_head_sha', '0'.repeat(40));

    const payload = parse(await call(tools, { symbol_id: 'src/math.ts::compute#function' }));
    expect(meta(payload).verdict).toBe('found');
    expect(meta(payload).reasons).toEqual(['index_stale']);
    expect((meta(payload).coverage as Record<string, unknown>).stale).toBe(true);
    expect((meta(payload).freshness as Record<string, unknown>).repo_is_stale).toBe(true);

    const minimal = parse(
      await call(tools, { symbol_id: 'src/math.ts::compute#function', detail_level: 'minimal' }),
    );
    expect(meta(minimal)).toEqual({ verdict: 'found', reasons: ['index_stale'] });
  });

  it('partial when the reference limit caps the answer', async () => {
    const { store, root, tools } = setup((s, r) => {
      const target = addSymbol(s, r, 'src/math.ts', 'typescript', 'compute');
      for (let i = 0; i < 3; i++) {
        const caller = addSymbol(s, r, `src/caller${i}.ts`, 'typescript', `runJob${i}`);
        s.insertEdge(caller.nodeId, target.nodeId, 'calls', true, undefined, false, 'ast_resolved');
      }
    });
    const payload = parse(
      await call(tools, { symbol_id: 'src/math.ts::compute#function', limit: 1 }),
    );
    expect(payload.total).toBe(3);
    expect((payload.references as unknown[]).length).toBe(1);
    expect(meta(payload).verdict).toBe('partial');
    expect(meta(payload).reasons).toEqual(['results_truncated']);
    expect(store.getStats().totalFiles).toBe(4);
    expect(root).toBeTruthy();
  });

  it('confident absent for an isolated symbol on a well-covered index', async () => {
    const { tools } = setup((s, r) => {
      addCallEdges(s, r, 'typescript', '.ts', 40, 40);
      addSymbol(
        s,
        r,
        'src/lonely.ts',
        'typescript',
        'lonely',
        '// lonely\nexport function lonely() {}\n',
      );
    });
    const result = await call(tools, { symbol_id: 'src/lonely.ts::lonely#function' });
    const payload = parse(result);
    expect(payload.total).toBe(0);
    expect(meta(payload).verdict).toBe('absent');
    expect(meta(payload).reasons).toEqual(['no_match']);
  });

  it('degraded with no_call_edges when the language has no call edges', async () => {
    const { tools } = setup((s, r) => {
      addSymbol(s, r, 'src/lonely.ts', 'typescript', 'lonely');
    });
    const payload = parse(await call(tools, { symbol_id: 'src/lonely.ts::lonely#function' }));
    expect(payload.empty_result_note).toBeDefined();
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['no_call_edges']);
  });

  it('degraded with resolver_gap_suspected when text occurrences suggest missed edges', async () => {
    const { tools } = setup((s, r) => {
      addCallEdges(s, r, 'typescript', '.ts', 40, 40);
      addSymbol(
        s,
        r,
        'src/orphan.ts',
        'typescript',
        'orphanFn',
        '// orphanFn called dynamically here\n// orphanFn again\n// and orphanFn once more\nexport function orphanFn() {}\n',
      );
    });
    const payload = parse(await call(tools, { symbol_id: 'src/orphan.ts::orphanFn#function' }));
    expect((payload.evidence as Record<string, unknown>).verdict).toBe('resolver_gap_suspected');
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['resolver_gap_suspected']);
  });

  it('confident absent on the NOT_FOUND error path', async () => {
    const { tools } = setup();
    const result = await call(tools, { symbol_id: 'src/math.ts::missing#function' });
    expect(result.isError).toBe(true);
    const payload = parse(result);
    expect(meta(payload).verdict).toBe('absent');
    expect(meta(payload).reasons).toEqual(['no_match']);
  });

  it('degraded when a file_path target exists on disk but is not indexed', async () => {
    const { store, root, tools } = setup((s, r) => {
      addSymbol(s, r, 'src/known.ts', 'typescript', 'known');
    });
    writeDiskFile(root, 'src/ghost.ts', 'export function ghost() {}\n');
    expect(store.getFile('src/ghost.ts')).toBeUndefined();
    const result = await call(tools, { file_path: 'src/ghost.ts' });
    expect(result.isError).toBe(true);
    const payload = parse(result);
    expect(meta(payload).verdict).toBe('degraded');
    expect(meta(payload).reasons).toEqual(['not_indexed']);
  });
});
