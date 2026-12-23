/**
 * Regression tests for retrieval-quality improvements:
 *   - lexical expansion fallback and explicit limit > 20
 *   - hybrid / summary / feeling-lucky honoring the caller's limit
 *   - summary evidence snippets (summary → signature fallback)
 *   - graph completion edge weighting, hop decay, limit, signature evidence
 *     and seed-diversity ordering
 *   - reranker evidence documents and hybridSearch forwarding them
 *   - embedding text de-duplication before provider calls
 */
import { describe, expect, it } from 'vitest';
import { EmbeddingPipeline } from '../../ai/embedding-pipeline.js';
import type { EmbeddingService, InferenceService } from '../../ai/interfaces.js';
import { buildRerankDocumentText, RERANK_DOCUMENT_MAX_CHARS } from '../../ai/reranker.js';
import { hybridSearch } from '../../ai/search.js';
import { BlobVectorStore } from '../../ai/vector-store.js';
import { initializeDatabase } from '../../db/schema.js';
import { Store } from '../../db/store.js';
import { diversifyRanked } from '../../scoring/diversity.js';
import { runRetriever, type BaseRetriever, type RetrieverContext } from '../types.js';
import { createFeelingLuckyRetriever } from '../retrievers/feeling-lucky-retriever.js';
import {
  GraphCompletionRetriever,
  type GraphCompletionResult,
} from '../retrievers/graph-completion-retriever.js';
import type { HybridQuery, HybridResult } from '../retrievers/hybrid-retriever.js';
import { HybridRetriever } from '../retrievers/hybrid-retriever.js';
import type { LexicalQuery, LexicalResult } from '../retrievers/lexical-retriever.js';
import { LexicalRetriever } from '../retrievers/lexical-retriever.js';
import { SummaryRetriever } from '../retrievers/summary-retriever.js';
import type { SemanticQuery, SemanticResult } from '../retrievers/semantic-retriever.js';

function makeStore(): Store {
  return new Store(initializeDatabase(':memory:'));
}

function lexHit(id: string, score = 1): LexicalResult {
  return {
    id,
    score,
    source: 'fts',
    payload: {
      symbolId: 0,
      rank: -score,
      name: id,
      fqn: null,
      kind: 'function',
      fileId: 1,
      symbolIdStr: id,
    },
  };
}

function hybHit(id: string): HybridResult {
  return {
    id,
    score: 1,
    source: 'hybrid',
    payload: { id, rrfScore: 1, channels: { lexical: 1 } },
  };
}

function stubLexical(
  rowsFor: (text: string) => LexicalResult[],
): BaseRetriever<LexicalQuery, LexicalResult> {
  return {
    name: 'lexical',
    async getContext(query: LexicalQuery) {
      return { query, data: query };
    },
    async getCompletion() {
      return rowsFor('');
    },
    async getAnswer(results: LexicalResult[]) {
      return results;
    },
  };
}

function stubHybrid(rows: HybridResult[]): BaseRetriever<HybridQuery, HybridResult> {
  return {
    name: 'hybrid',
    async getContext(query: HybridQuery) {
      return { query, data: query };
    },
    async getCompletion() {
      return rows;
    },
    async getAnswer(results: HybridResult[]) {
      return results;
    },
  };
}

// ── Lexical expansion + limit ─────────────────────────────────────────────

describe('LexicalRetriever — fallback expansion and limit', () => {
  function seedAuth(): Store {
    const store = makeStore();
    const file = store.insertFile('src/auth.ts', 'typescript', 'h1', 200);
    store.insertSymbol(file, {
      symbolId: 'ts::AuthService',
      name: 'AuthService',
      kind: 'class',
      fqn: 'mod::AuthService',
      byteStart: 0,
      byteEnd: 40,
      signature: 'class AuthService',
    });
    store.insertSymbol(file, {
      symbolId: 'ts::failed_login',
      name: 'failed_login',
      kind: 'function',
      fqn: 'src/auth.ts::failed_login',
      byteStart: 50,
      byteEnd: 90,
      signature: 'function failed_login(token: string): boolean',
    });
    return store;
  }

  it('recovers natural-language queries that exact FTS misses', async () => {
    const store = seedAuth();
    const retriever = new LexicalRetriever(store);
    const hits = await runRetriever(retriever, { text: 'where does auth fail', limit: 10 });
    expect(hits.map((h) => h.id)).toContain('ts::AuthService');
    expect(hits.map((h) => h.id)).toContain('ts::failed_login');
  });

  it('expand:false preserves exact-only behavior', async () => {
    const store = seedAuth();
    const retriever = new LexicalRetriever(store);
    const hits = await runRetriever(retriever, { text: 'where does auth fail', expand: false });
    expect(hits).toEqual([]);
  });

  it('honors limits above the old hard-coded 20 cap', async () => {
    const store = makeStore();
    const file = store.insertFile('src/items.ts', 'typescript', 'h2', 200);
    for (let i = 0; i < 25; i++) {
      store.insertSymbol(file, {
        symbolId: `ts::item_${i}`,
        name: `item_${i}`,
        kind: 'function',
        fqn: `src/items.ts::item_${i}`,
        byteStart: i * 10,
        byteEnd: i * 10 + 8,
        signature: `function item_${i}(): void`,
      });
    }
    const retriever = new LexicalRetriever(store);
    const hits = await runRetriever(retriever, { text: 'item', limit: 25 });
    expect(hits.length).toBe(25);
  });
});

// ── Limit handling in composition retrievers ──────────────────────────────

describe('named retrievers honor caller limit', () => {
  const thirtyLex = (): LexicalResult[] =>
    Array.from({ length: 30 }, (_, i) => lexHit(`sym-${i}`, 30 - i));

  it('HybridRetriever caps at the requested limit (including > 20)', async () => {
    const retriever = new HybridRetriever(stubLexical(thirtyLex), null);
    expect((await runRetriever(retriever, { text: 'q', limit: 25 })).length).toBe(25);
    expect((await runRetriever(retriever, { text: 'q' })).length).toBe(20);
  });

  it('SummaryRetriever caps at the requested limit', async () => {
    const store = makeStore();
    const retriever = new SummaryRetriever(stubLexical(thirtyLex), store);
    expect((await runRetriever(retriever, { text: 'q', limit: 25 })).length).toBe(25);
  });

  it('FeelingLuckyRetriever caps at the requested limit', async () => {
    const retriever = createFeelingLuckyRetriever(
      stubLexical(thirtyLex),
      stubHybrid(Array.from({ length: 30 }, (_, i) => hybHit(`h-${i}`))),
    );
    expect((await runRetriever(retriever, { text: 'AuthService', limit: 25 })).length).toBe(25);
  });
});

// ── Summary evidence snippet ──────────────────────────────────────────────

describe('SummaryRetriever evidence snippet', () => {
  function seed(): Store {
    const store = makeStore();
    const file = store.insertFile('src/sum.ts', 'typescript', 'h1', 100);
    const ids = store.insertSymbols(file, [
      {
        symbolId: 'sym:documented',
        name: 'documented',
        kind: 'function',
        fqn: 'src/sum.ts::documented',
        byteStart: 0,
        byteEnd: 20,
        signature: 'function documented(): void',
      },
      {
        symbolId: 'sym:bare',
        name: 'bare',
        kind: 'function',
        fqn: 'src/sum.ts::bare',
        byteStart: 30,
        byteEnd: 50,
        signature: 'function bare(input: string): number',
      },
    ]);
    store.updateSymbolSummary(ids[0]!, 'Documented summary text.');
    return store;
  }

  it('prefers the stored summary and falls back to the signature as snippet', async () => {
    const store = seed();
    const lexical = stubLexical(() => [lexHit('sym:documented'), lexHit('sym:bare')]);
    const retriever = new SummaryRetriever(lexical, store);
    const out = await runRetriever(retriever, { text: 'whatever' });
    const documented = out.find((r) => r.id === 'sym:documented')!;
    const bare = out.find((r) => r.id === 'sym:bare')!;
    expect(documented.payload.summary).toBe('Documented summary text.');
    expect(documented.payload.snippet).toBe('Documented summary text.');
    expect(bare.payload.summary).toBeNull();
    expect(bare.payload.snippet).toBe('function bare(input: string): number');
  });
});

// ── Graph completion ──────────────────────────────────────────────────────

function graphFixture(): { store: Store; ids: Record<string, string> } {
  const store = makeStore();
  const file = store.insertFile('src/graph.ts', 'typescript', 'h1', 400);
  const ids: Record<string, string> = {
    seed: 'src/graph.ts::entryPoint#function',
    called: 'src/graph.ts::calledHelper#function',
    imported: 'src/graph.ts::importedHelper#function',
    mid: 'src/graph.ts::midHelper#function',
    deep: 'src/graph.ts::deepHelper#function',
  };
  const defs: Array<[string, string, string]> = [
    ['seed', 'entryPoint', 'function entryPoint(): void'],
    ['called', 'calledHelper', 'function calledHelper(): void'],
    ['imported', 'importedHelper', 'function importedHelper(): void'],
    ['mid', 'midHelper', 'function midHelper(): void'],
    ['deep', 'deepHelper', 'function deepHelper(): void'],
  ];
  defs.forEach(([key, name, signature], i) => {
    store.insertSymbol(file, {
      symbolId: ids[key]!,
      name,
      kind: 'function',
      fqn: ids[key]!,
      byteStart: i * 50,
      byteEnd: i * 50 + 40,
      signature,
    });
  });
  store.ensureEdgeType('calls', 'core', 'Call edge');
  store.ensureEdgeType('imports', 'core', 'Import edge');
  const nodeOf = (key: string) =>
    store.getNodeId('symbol', store.getSymbolBySymbolId(ids[key]!)!.id)!;
  store.insertEdge(nodeOf('seed'), nodeOf('called'), 'calls');
  store.insertEdge(nodeOf('seed'), nodeOf('imported'), 'imports');
  store.insertEdge(nodeOf('seed'), nodeOf('mid'), 'calls');
  store.insertEdge(nodeOf('mid'), nodeOf('deep'), 'calls');
  return { store, ids };
}

describe('GraphCompletionRetriever — quality weighting', () => {
  it('weights calls above imports and preserves the 0.5 calls blend', async () => {
    const { store, ids } = graphFixture();
    const retriever = new GraphCompletionRetriever(store);
    const results = await runRetriever(retriever, {
      query: 'entryPoint',
      seed_k: 1,
      expand_per_seed: 5,
    });
    const seed = results.find((r) => r.id === ids.seed)!;
    const called = results.find((r) => r.id === ids.called)!;
    const imported = results.find((r) => r.id === ids.imported)!;
    expect(called.score).toBeCloseTo(seed.score * 0.5, 10);
    expect(imported.score).toBeCloseTo(seed.score * 0.5 * 0.7, 10);
    expect(called.score).toBeGreaterThan(imported.score);
    // Signature evidence is attached to both seeds and expansions.
    expect(seed.payload.signature).toBe('function entryPoint(): void');
    expect(called.payload.signature).toBe('function calledHelper(): void');
  });

  it('decays score for hops beyond the first', async () => {
    const { store, ids } = graphFixture();
    const retriever = new GraphCompletionRetriever(store);
    const results = await runRetriever(retriever, {
      query: 'entryPoint',
      seed_k: 1,
      hop_limit: 2,
      expand_per_seed: 5,
    });
    const mid = results.find((r) => r.id === ids.mid)!;
    const deep = results.find((r) => r.id === ids.deep)!;
    expect(mid).toBeDefined();
    expect(deep).toBeDefined();
    expect(deep.score).toBeCloseTo(mid.score * 0.6, 10);
  });

  it('honors the limit cap', async () => {
    const { store } = graphFixture();
    const retriever = new GraphCompletionRetriever(store);
    const results = await runRetriever(retriever, {
      query: 'entryPoint',
      seed_k: 1,
      expand_per_seed: 5,
      limit: 2,
    });
    expect(results).toHaveLength(2);
  });

  it('spreads expansions across seeds via diversity ordering', async () => {
    const { store } = graphFixture();
    const retriever = new GraphCompletionRetriever(store);
    const mk = (
      id: string,
      score: number,
      provenance: 'seed' | 'expanded',
      seedId?: string,
    ): GraphCompletionResult => ({
      id,
      score,
      source: `graph_completion:${provenance}`,
      payload: {
        symbol_id: id,
        name: id,
        file: 'f.ts',
        line: 1,
        provenance,
        ...(seedId ? { seed_id: seedId } : {}),
      },
    });
    const out = await retriever.getAnswer([
      mk('seedA', 1.0, 'seed'),
      mk('expA1', 0.5, 'expanded', 'seedA'),
      mk('expA2', 0.49, 'expanded', 'seedA'),
      mk('seedB', 0.98, 'seed'),
      mk('expB1', 0.49, 'expanded', 'seedB'),
    ]);
    // seedB surfaces before the second expansion from seedA, and expB1 before
    // the discounted repeat expA2.
    const order = out.map((r) => r.id);
    expect(order.indexOf('seedB')).toBeLessThan(order.indexOf('expA1'));
    expect(order.indexOf('expB1')).toBeLessThan(order.indexOf('expA2'));
  });

  it('diversifyRanked keeps every item when no cap is applied', () => {
    const items = Array.from({ length: 10 }, (_, i) => ({
      id: `i${i}`,
      group: i < 8 ? 'g1' : 'g2',
      score: 1 - i * 0.01,
    }));
    const out = diversifyRanked(items, {
      groupOf: (x) => x.group,
      scoreOf: (x) => x.score,
    });
    expect(out).toHaveLength(10);
  });
});

// ── Reranker evidence + hybridSearch forwarding ───────────────────────────

describe('reranker evidence documents', () => {
  it('composes kind, fqn, signature and summary within the char budget', () => {
    const text = buildRerankDocumentText({
      kind: 'function',
      name: 'loginUser',
      fqn: 'src/auth.ts::loginUser',
      signature: 'function loginUser(token: string): boolean',
      summary: 'Validates a login token.',
    });
    expect(text).toContain('function');
    expect(text).toContain('src/auth.ts::loginUser');
    expect(text).toContain('loginUser(token: string): boolean');
    expect(text).toContain('Validates a login token.');
    expect(text.length).toBeLessThanOrEqual(RERANK_DOCUMENT_MAX_CHARS);

    const long = buildRerankDocumentText({
      kind: 'function',
      name: 'x',
      signature: 'function x(' + 'a: string, '.repeat(50) + '): void',
    });
    expect(long.length).toBeLessThanOrEqual(RERANK_DOCUMENT_MAX_CHARS);
  });

  it('does not repeat a short name already present in the FQN', () => {
    const text = buildRerankDocumentText({ kind: 'function', name: 'foo', fqn: 'mod::foo' });
    expect(text).toBe('function mod::foo');
    expect(buildRerankDocumentText({ kind: 'function', name: 'foo', fqn: null })).toBe(
      'function foo',
    );
  });

  it('hybridSearch forwards signature + summary evidence to the reranker', async () => {
    const store = makeStore();
    const file = store.insertFile('src/auth.ts', 'typescript', 'h1', 200);
    store.insertSymbols(file, [
      {
        symbolId: 'ts::login_user',
        name: 'login_user',
        kind: 'function',
        fqn: 'src/auth.ts::login_user',
        byteStart: 0,
        byteEnd: 40,
        signature: 'function login_user(token: string): boolean',
      },
      {
        symbolId: 'ts::login_admin',
        name: 'login_admin',
        kind: 'function',
        fqn: 'src/auth.ts::login_admin',
        byteStart: 50,
        byteEnd: 90,
        signature: 'function login_admin(token: string): boolean',
      },
    ]);
    // Attach summaries directly (insertSymbols doesn't take summary on all paths).
    store.db
      .prepare('UPDATE symbols SET summary = ? WHERE symbol_id = ?')
      .run('Validates a login token.', 'ts::login_user');
    store.db
      .prepare('UPDATE symbols SET summary = ? WHERE symbol_id = ?')
      .run('Checks admin login token.', 'ts::login_admin');

    const captured: Array<Array<{ id: number; text: string }>> = [];
    const reranker = {
      async rerank(_query: string, docs: Array<{ id: number; text: string }>, topK: number) {
        captured.push(docs);
        return docs.slice(0, topK).map((d, i) => ({ id: d.id, score: docs.length - i }));
      },
    };
    const results = await hybridSearch(
      store.db,
      'login',
      null,
      null,
      5,
      reranker as unknown as import('../../ai/interfaces.js').RerankerService,
    );
    expect(captured).toHaveLength(1);
    const docs = captured[0]!;
    expect(docs.length).toBe(2);
    expect(docs.every((d) => d.text.includes('function login_'))).toBe(true);
    expect(docs.some((d) => d.text.includes('Validates a login token.'))).toBe(true);
    expect(docs.every((d) => d.text.length <= RERANK_DOCUMENT_MAX_CHARS)).toBe(true);
    expect(results.length).toBeGreaterThan(0);
  });
});

// ── Embedding pipeline: dedupe identical texts ────────────────────────────

describe('EmbeddingPipeline — identical-text dedupe', () => {
  it('embeds duplicate texts once per batch and stores a vector for every symbol', async () => {
    const store = makeStore();
    const file = store.insertFile('src/dup.ts', 'typescript', 'h1', 200);
    // Two symbols with byte-identical embedding text (same kind/name/signature).
    store.insertSymbols(file, [
      {
        symbolId: 'ts::dupA',
        name: 'dup',
        kind: 'function',
        byteStart: 0,
        byteEnd: 20,
        signature: 'function dup(): void',
      },
      {
        symbolId: 'ts::dupB',
        name: 'dup',
        kind: 'function',
        byteStart: 30,
        byteEnd: 50,
        signature: 'function dup(): void',
      },
      {
        symbolId: 'ts::uniqueC',
        name: 'uniqueC',
        kind: 'function',
        fqn: 'mod::uniqueC',
        byteStart: 60,
        byteEnd: 80,
        signature: 'function uniqueC(x: number): number',
      },
    ]);

    const sent: string[][] = [];
    const embedding: EmbeddingService = {
      async embed(text: string) {
        return [text.length, 1, 0];
      },
      async embedBatch(texts: string[]) {
        sent.push([...texts]);
        return texts.map((t) => [t.length, 1, 0]);
      },
      dimensions() {
        return 3;
      },
      modelName() {
        return 'mock';
      },
    };
    const vectorStore = new BlobVectorStore(store.db);
    const pipeline = new EmbeddingPipeline(store, embedding, vectorStore);
    const count = await pipeline.indexUnembedded();
    expect(count).toBe(3);
    expect(vectorStore.count()).toBe(3);
    // 3 symbols but only 2 unique texts were sent to the provider.
    expect(sent.flat()).toHaveLength(2);
  });
});
