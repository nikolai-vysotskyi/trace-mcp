/**
 * Focused before/after quality evaluation for the TypeScript retrieval stack.
 *
 * Each block compares a legacy baseline replica (the pre-PR algorithm) against
 * the improved in-scope implementation on a deterministic in-memory fixture:
 *
 *   1. lexical fallback recall/precision — exact searchFts vs searchFtsExpanded
 *   2. query routing accuracy — old extension regex vs known-extensions path check
 *   3. confidence calibration — legacy formula vs computeRetrievalConfidence
 *   4. rerank evidence — old `[kind, fqn, name]` docs vs buildRerankDocumentText
 *   5. cache key normalization — raw JSON vs normalized whitespace/case key
 *   6. embedding dedupe — per-symbol vs per-unique-text provider requests/tokens
 *   7. graph completion — flat 0.5/uncapped vs edge-weighted/limited output
 *
 * The test logs a JSON report and asserts each improvement holds. Thresholds
 * are set well below the measured numbers so fixture tweaks don't flake.
 */
import { describe, expect, it } from 'vitest';
import { buildRerankDocumentText } from '../../ai/reranker.js';
import { EmbeddingPipeline } from '../../ai/embedding-pipeline.js';
import type { EmbeddingService } from '../../ai/interfaces.js';
import { isPathShapedQuery } from '../../ai/retrieval-modes.js';
import { BlobVectorStore } from '../../ai/vector-store.js';
import { searchFts } from '../../db/fts.js';
import { initializeDatabase } from '../../db/schema.js';
import { Store } from '../../db/store.js';
import { analyzeQueryIntent } from '../../intent/query-expansion.js';
import {
  computeRetrievalConfidence,
  type ConfidenceInput,
} from '../../scoring/retrieval-confidence.js';
import { meanReciprocalRank, ndcgAtK, recallAtK } from '../../scoring/retrieval-metrics.js';
import { buildSearchCacheKey } from '../../scoring/search-cache.js';
import { estimateTokens } from '../../utils/token-counter.js';
import { searchFtsExpanded } from '../expanded-fts.js';
import { GraphCompletionRetriever } from '../retrievers/graph-completion-retriever.js';

function makeStore(): Store {
  return new Store(initializeDatabase(':memory:'));
}

function seedLexicalFixture(): Store {
  const store = makeStore();
  const file = store.insertFile('src/fixture.ts', 'typescript', 'h1', 1000);
  const defs: Array<{
    id: string;
    name: string;
    kind: 'function' | 'class';
    fqn: string;
    signature: string;
  }> = [
    {
      id: 'f::auth_service',
      name: 'auth_service',
      kind: 'function',
      fqn: 'src/auth/auth_service.py::auth_service',
      signature: 'def auth_service(token):',
    },
    {
      id: 'f::AuthService',
      name: 'AuthService',
      kind: 'class',
      fqn: 'auth::AuthService',
      signature: 'class AuthService',
    },
    {
      id: 'f::auth_failure',
      name: 'auth_failure',
      kind: 'function',
      fqn: 'src/auth/auth_failure.py::auth_failure',
      signature: 'def auth_failure():',
    },
    {
      id: 'f::configuration_loader',
      name: 'configuration_loader',
      kind: 'function',
      fqn: 'src/config/configuration_loader.py::configuration_loader',
      signature: 'def configuration_loader():',
    },
    {
      id: 'f::processPayment',
      name: 'processPayment',
      kind: 'function',
      fqn: 'mod::processPayment',
      signature: 'function processPayment(amount: number): void',
    },
    {
      id: 'f::process_payment',
      name: 'process_payment',
      kind: 'function',
      fqn: 'src/payments/process_payment.py::process_payment',
      signature: 'def process_payment(amount):',
    },
    {
      id: 'f::loginUser',
      name: 'loginUser',
      kind: 'function',
      fqn: 'mod::loginUser',
      signature: 'function loginUser(user: string): boolean',
    },
    {
      id: 'f::user_login',
      name: 'user_login',
      kind: 'function',
      fqn: 'src/auth/user_login.py::user_login',
      signature: 'def user_login():',
    },
    {
      id: 'f::UserController',
      name: 'UserController',
      kind: 'class',
      fqn: 'mod::UserController',
      signature: 'class UserController',
    },
  ];
  defs.forEach((d, i) => {
    store.insertSymbol(file, {
      symbolId: d.id,
      name: d.name,
      kind: d.kind,
      fqn: d.fqn,
      byteStart: i * 60,
      byteEnd: i * 60 + 50,
      signature: d.signature,
    });
  });
  return store;
}

interface QualityQuery {
  query: string;
  relevant: string[];
}

interface RankMetrics {
  recall: number;
  precision: number;
  ndcg: number;
  mrr: number;
}

function averageRankMetrics(
  queries: QualityQuery[],
  retrieve: (chain: QualityQuery) => string[],
  k = 5,
): RankMetrics {
  let recall = 0;
  let precision = 0;
  let ndcg = 0;
  let mrr = 0;
  for (const q of queries) {
    const ranked = retrieve(q).slice(0, k);
    const relevant = new Set(q.relevant);
    recall += recallAtK(ranked, relevant, k);
    const hits = ranked.filter((id) => relevant.has(id)).length;
    precision += hits / k;
    ndcg += ndcgAtK(ranked, relevant, k);
    mrr += meanReciprocalRank(ranked, relevant);
  }
  const n = Math.max(1, queries.length);
  return {
    recall: recall / n,
    precision: precision / n,
    ndcg: ndcg / n,
    mrr: mrr / n,
  };
}

// ── legacy replicas (pre-PR behavior) ─────────────────────────────────────

function legacyPathShapedQuery(query: string): boolean {
  const trimmed = query.trim();
  if (!trimmed) return false;
  if (/\s/.test(trimmed)) return false;
  if (trimmed.includes(':') && trimmed.split(':').length >= 3) return true;
  if (trimmed.includes('/')) return true;
  if (/\.[a-zA-Z][a-zA-Z0-9]{0,5}$/.test(trimmed) && !trimmed.endsWith('.')) return true;
  return false;
}

function legacyIdentityScore(query: string, name: string | null, fqn: string | null): number {
  const q = query.trim().toLowerCase();
  if (!q.length) return 0;
  const n = (name ?? '').trim().toLowerCase();
  const f = (fqn ?? '').trim().toLowerCase();
  if (n === q || f === q) return 1;
  if (f.endsWith(`.${q}`) || f.endsWith(`/${q}`) || f.endsWith(`::${q}`)) return 0.7;
  return 0;
}

function legacyConfidence(input: ConfidenceInput): number {
  const scores = input.scores;
  if (scores.length === 0) return 0;
  const top1 = scores[0] ?? 0;
  const top2 = scores[1] ?? 0;
  const maxScore = Math.max(...scores);
  const clamp = (n: number) => Math.min(1, Math.max(0, n));
  const top1Strength = clamp(maxScore > 0 ? top1 / maxScore : 0);
  const topGap = clamp(maxScore > 0 ? Math.max(0, top1 - top2) / maxScore : 0);
  const identity = input.query
    ? legacyIdentityScore(input.query, input.topName ?? null, input.topFqn ?? null)
    : 0;
  const fresh =
    input.freshnessSummary &&
    input.freshnessSummary.fresh +
      input.freshnessSummary.edited_uncommitted +
      input.freshnessSummary.stale_index >
      0
      ? input.freshnessSummary.fresh /
        (input.freshnessSummary.fresh +
          input.freshnessSummary.edited_uncommitted +
          input.freshnessSummary.stale_index)
      : 1;
  return clamp(0.4 * top1Strength + 0.25 * topGap + 0.2 * identity + 0.15 * fresh);
}

const ALL_FRESH = {
  fresh: 8,
  edited_uncommitted: 0,
  stale_index: 0,
  repo_is_stale: false,
};

function brierAndAccuracy(
  cases: Array<{ input: ConfidenceInput; label: 0 | 1; legacy: number; improved: number }>,
): { legacyBrier: number; improvedBrier: number; legacyAcc: number; improvedAcc: number } {
  const brier = (key: 'legacy' | 'improved') =>
    cases.reduce((sum, c) => sum + (c[key] - c.label) ** 2, 0) / cases.length;
  const acc = (key: 'legacy' | 'improved') =>
    cases.filter((c) => c[key] >= 0.7 === (c.label === 1)).length / cases.length;
  return {
    legacyBrier: Number(brier('legacy').toFixed(3)),
    improvedBrier: Number(brier('improved').toFixed(3)),
    legacyAcc: Number(acc('legacy').toFixed(3)),
    improvedAcc: Number(acc('improved').toFixed(3)),
  };
}

describe('quality eval — before/after deltas', () => {
  it('runs the focused evaluation and asserts measured improvements', async () => {
    // ── 1. Lexical fallback recall/precision ─────────────────────────────
    const lexicalStore = seedLexicalFixture();
    const lexicalQueries: QualityQuery[] = [
      {
        query: 'where does auth fail',
        relevant: ['auth_service', 'auth_failure', 'AuthService'],
      },
      { query: 'auth service overview', relevant: ['auth_service', 'AuthService'] },
      { query: 'cfg values', relevant: ['configuration_loader'] },
      { query: 'process payment flow', relevant: ['processPayment', 'process_payment'] },
      { query: 'user login handler', relevant: ['loginUser', 'user_login', 'UserController'] },
      { query: 'AuthService', relevant: ['AuthService'] },
    ];
    const lexicalBaseline = averageRankMetrics(lexicalQueries, (q) =>
      searchFts(lexicalStore.db, q.query, 5).map((r) => r.name),
    );
    const lexicalImproved = averageRankMetrics(lexicalQueries, (q) =>
      searchFtsExpanded(lexicalStore.db, q.query, 5).map((r) => r.name),
    );

    // ── 2. Routing accuracy ──────────────────────────────────────────────
    const routeCases: Array<{ query: string; pathShaped: boolean }> = [
      { query: 'src/db/store.ts', pathShaped: true },
      { query: 'store.ts', pathShaped: true },
      { query: 'app/Http/Controllers/UserController.php', pathShaped: true },
      { query: 'ts:src/foo.ts:10:0:bar', pathShaped: true },
      { query: 'src/foo', pathShaped: true },
      { query: 'User.profile', pathShaped: false },
      { query: 'App.Models.User', pathShaped: false },
      { query: 'auth.service', pathShaped: false },
      { query: 'com.example.UserService', pathShaped: false },
      { query: 'how does auth work', pathShaped: false },
    ];
    const routeAccuracy = (fn: (q: string) => boolean) =>
      routeCases.filter((c) => fn(c.query) === c.pathShaped).length / routeCases.length;
    const routingBaseline = routeAccuracy(legacyPathShapedQuery);
    const routingImproved = routeAccuracy(isPathShapedQuery);

    // ── 3. Confidence calibration (Brier + high/low accuracy) ────────────
    const confInput = (
      scores: number[],
      query: string,
      topName: string | null,
      topFqn: string | null = null,
    ): ConfidenceInput => ({
      scores,
      query,
      topName,
      topFqn,
      freshnessSummary: ALL_FRESH,
    });
    const confDefs: Array<{ input: ConfidenceInput; label: 0 | 1 }> = [
      { input: confInput([10, 1, 1], 'getUser', 'getUser'), label: 1 },
      { input: confInput([8, 7], 'auth_service', 'AuthService', 'auth::AuthService'), label: 1 },
      { input: confInput([6, 5], 'how does getUserProfile work', 'getUserProfile'), label: 1 },
      { input: confInput([6, 5], 'how does get user profile work', 'getUserProfile'), label: 1 },
      { input: confInput([5, 5, 5, 5], 'missing', 'other'), label: 0 },
      { input: confInput([3, 2, 1], 'missing', 'other'), label: 0 },
      { input: confInput([5, 5], 'missing', 'other'), label: 0 },
      { input: confInput([5, 5, 5, 5, 5, 5, 5, 5, 5, 5], 'missing', 'other'), label: 0 },
    ];
    const confCases = confDefs.map((c) => ({
      ...c,
      legacy: legacyConfidence(c.input),
      improved: computeRetrievalConfidence(c.input)?.confidence ?? 0,
    }));
    const confidenceEval = brierAndAccuracy(confCases);

    // ── 4. Rerank evidence documents (mock overlap reranker) ─────────────
    const rerankQuery = 'validate session token';
    const queryTerms = analyzeQueryIntent(rerankQuery)
      .terms.map((t) => t.toLowerCase())
      .filter((t) => t.length > 0);
    interface Cand {
      name: string;
      kind: string;
      fqn: string;
      signature: string;
      summary: string;
      relevant: boolean;
    }
    const candidates: Cand[] = [
      {
        name: 'guardB',
        kind: 'function',
        fqn: 'security::guardB',
        signature: 'function guardB(cookie: string): void',
        summary: 'Parses cookies',
        relevant: false,
      },
      {
        name: 'guardE',
        kind: 'function',
        fqn: 'security::guardE',
        signature: 'function guardE(id: string): void',
        summary: 'No-op guard',
        relevant: false,
      },
      {
        name: 'guardA',
        kind: 'function',
        fqn: 'security::guardA',
        signature: 'function guardA(sessionToken: string): boolean',
        summary: 'Validates the session token before routing',
        relevant: true,
      },
      {
        name: 'guardD',
        kind: 'function',
        fqn: 'security::guardD',
        signature: 'function guardD(session: Session): boolean',
        summary: 'Checks session expiry',
        relevant: true,
      },
      {
        name: 'guardC',
        kind: 'function',
        fqn: 'security::guardC',
        signature: 'function guardC(token: string): boolean',
        summary: 'Validates token signature',
        relevant: true,
      },
    ];
    const overlapScore = (text: string): number => {
      const tokens = text
        .toLowerCase()
        .split(/[^a-z0-9]+/)
        .filter(Boolean);
      let score = 0;
      for (const term of queryTerms) {
        if (tokens.some((tok) => tok.startsWith(term))) score += 1;
      }
      return score;
    };
    const mockRerank = (docs: Array<{ id: string; text: string }>): string[] =>
      docs
        .map((d, i) => ({ id: d.id, score: overlapScore(d.text), i }))
        .sort((a, b) => b.score - a.score || a.i - b.i)
        .map((d) => d.id);
    const baselineDocs = candidates.map((c) => ({
      id: c.name,
      text: [c.kind, c.fqn ?? c.name, c.name].join(' '),
    }));
    const improvedDocs = candidates.map((c) => ({
      id: c.name,
      text: buildRerankDocumentText({
        kind: c.kind,
        name: c.name,
        fqn: c.fqn,
        signature: c.signature,
        summary: c.summary,
      }),
    }));
    const relevantNames = new Set(candidates.filter((c) => c.relevant).map((c) => c.name));
    const baselineRanked = mockRerank(baselineDocs);
    const improvedRanked = mockRerank(improvedDocs);
    const rerankEval = {
      baselineNdcg: Number(ndcgAtK(baselineRanked, relevantNames, 5).toFixed(3)),
      improvedNdcg: Number(ndcgAtK(improvedRanked, relevantNames, 5).toFixed(3)),
      baselineMrr: Number(meanReciprocalRank(baselineRanked, relevantNames).toFixed(3)),
      improvedMrr: Number(meanReciprocalRank(improvedRanked, relevantNames).toFixed(3)),
    };

    // ── 5. Cache key normalization ───────────────────────────────────────
    const cacheQueries = [
      'User Controller',
      ' user  controller ',
      'USER CONTROLLER',
      'auth service',
      'Auth  Service',
      'auth service ',
    ];
    const legacyCacheKeys = new Set(
      cacheQueries.map((q) => JSON.stringify({ q, f: {}, l: 10, o: 0, m: 'fts' })),
    );
    const improvedCacheKeys = new Set(
      cacheQueries.map((q) =>
        buildSearchCacheKey({ query: q, filters: {}, limit: 10, offset: 0, mode: 'fts' }),
      ),
    );
    const cacheEval = {
      baselineEntries: legacyCacheKeys.size,
      improvedEntries: improvedCacheKeys.size,
      baselineHits: cacheQueries.length - legacyCacheKeys.size,
      improvedHits: cacheQueries.length - improvedCacheKeys.size,
    };

    // ── 6. Embedding text dedupe (requests + estimated tokens) ───────────
    const embedStore = makeStore();
    const embedFile = embedStore.insertFile('src/embed.ts', 'typescript', 'h1', 800);
    const embedDefs: Array<{
      id: string;
      name: string;
      kind: 'function';
      fqn?: string;
      signature: string;
    }> = [];
    for (let i = 0; i < 8; i++) {
      embedDefs.push({
        id: `e::dup_${i}`,
        name: 'duplicate',
        kind: 'function',
        signature: 'function duplicate(): void',
      });
    }
    for (let i = 0; i < 4; i++) {
      embedDefs.push({
        id: `e::unique_${i}`,
        name: `unique_${i}`,
        kind: 'function',
        fqn: `mod::unique_${i}`,
        signature: `function unique_${i}(value: number): void`,
      });
    }
    embedDefs.forEach((d, i) => {
      embedStore.insertSymbol(embedFile, {
        symbolId: d.id,
        name: d.name,
        kind: d.kind,
        fqn: d.fqn,
        byteStart: i * 20,
        byteEnd: i * 20 + 15,
        signature: d.signature,
      });
    });
    const baselineEmbeddingTexts = embedDefs.map((d) =>
      [d.kind, d.fqn ?? d.name, d.signature].join(' '),
    );
    const baselineEmbedTokens = baselineEmbeddingTexts.reduce(
      (sum, t) => sum + estimateTokens(t),
      0,
    );
    const sentTexts: string[] = [];
    const mockEmbedding: EmbeddingService = {
      async embed() {
        return [1, 0, 0];
      },
      async embedBatch(texts: string[]) {
        sentTexts.push(...texts);
        return texts.map(() => [1, 0, 0]);
      },
      dimensions() {
        return 3;
      },
      modelName() {
        return 'eval-mock';
      },
    };
    const vectorStore = new BlobVectorStore(embedStore.db);
    const pipeline = new EmbeddingPipeline(embedStore, mockEmbedding, vectorStore);
    const embedded = await pipeline.indexUnembedded(50);
    const improvedEmbedTokens = sentTexts.reduce((sum, t) => sum + estimateTokens(t), 0);
    const embeddingEval = {
      embeddedSymbols: embedded,
      baselineRequests: baselineEmbeddingTexts.length,
      improvedRequests: sentTexts.length,
      baselineTokens: baselineEmbedTokens,
      improvedTokens: improvedEmbedTokens,
    };

    // ── 7. Graph completion: edge weighting + limit cap ──────────────────
    const graphStore = makeStore();
    const graphFile = graphStore.insertFile('src/graph.ts', 'typescript', 'h1', 1200);
    graphStore.ensureEdgeType('calls', 'core', 'Call edge');
    graphStore.ensureEdgeType('imports', 'core', 'Import edge');
    const insertGraphSymbol = (id: string, name: string, i: number) => {
      graphStore.insertSymbol(graphFile, {
        symbolId: id,
        name,
        kind: 'function',
        fqn: id,
        byteStart: i * 20,
        byteEnd: i * 20 + 16,
        signature: `function ${name}(): void`,
      });
      return graphStore.getNodeId('symbol', graphStore.getSymbolBySymbolId(id)!.id)!;
    };
    const edgeSeedNode = insertGraphSymbol('g::entryPoint', 'entryPoint', 0);
    const importNode = insertGraphSymbol('g::aaaImported', 'aaaImported', 1);
    const callNode = insertGraphSymbol('g::zzzCalled', 'zzzCalled', 2);
    graphStore.insertEdge(edgeSeedNode, importNode, 'imports');
    graphStore.insertEdge(edgeSeedNode, callNode, 'calls');
    const edgeRetriever = new GraphCompletionRetriever(graphStore);
    const edgeResults = await (async () => {
      const ctx = await edgeRetriever.getContext({
        query: 'entryPoint',
        seed_k: 1,
        expand_per_seed: 5,
        limit: 20,
      });
      const completion = await edgeRetriever.getCompletion(ctx);
      return edgeRetriever.getAnswer(completion);
    })();
    const expansions = edgeResults.filter((r) => r.payload.provenance === 'expanded');
    const edgeSeedScore = edgeResults.find((r) => r.payload.provenance === 'seed')?.score ?? 0;
    // Legacy graph completion scored every 1-hop neighbour at seed*0.5 (no
    // edge-type weighting); ties kept insertion/id order.
    const baselineExpansionOrder = expansions
      .map((r) => ({ id: r.id, score: edgeSeedScore * 0.5 }))
      .sort((a, b) => b.score - a.score || a.id.localeCompare(b.id));
    const edgeRelevant = new Set(['g::zzzCalled']);
    const graphEdgeEval = {
      baselineMrr: Number(
        meanReciprocalRank(
          baselineExpansionOrder.map((r) => r.id),
          edgeRelevant,
        ).toFixed(3),
      ),
      improvedMrr: Number(
        meanReciprocalRank(
          expansions.map((r) => r.id),
          edgeRelevant,
        ).toFixed(3),
      ),
    };

    // Limit cap: 1 seed + 25 called neighbours; baseline answered all 26.
    const capStore = makeStore();
    const capFile = capStore.insertFile('src/cap.ts', 'typescript', 'h1', 1200);
    capStore.ensureEdgeType('calls', 'core', 'Call edge');
    const capInsert = (id: string, name: string, i: number) => {
      capStore.insertSymbol(capFile, {
        symbolId: id,
        name,
        kind: 'function',
        fqn: id,
        byteStart: i * 20,
        byteEnd: i * 20 + 16,
        signature: `function ${name}(): void`,
      });
      return capStore.getNodeId('symbol', capStore.getSymbolBySymbolId(id)!.id)!;
    };
    const capSeedNode = capInsert('c::entryPoint', 'entryPoint', 0);
    for (let i = 0; i < 25; i++) {
      const n = capInsert(
        `c::helper_${String(i).padStart(2, '0')}`,
        `helper_${String(i).padStart(2, '0')}`,
        i + 1,
      );
      capStore.insertEdge(capSeedNode, n, 'calls');
    }
    const capRetriever = new GraphCompletionRetriever(capStore);
    const capCtx = await capRetriever.getContext({
      query: 'entryPoint',
      seed_k: 1,
      expand_per_seed: 25,
      limit: 10,
    });
    const capCompletion = await capRetriever.getCompletion(capCtx);
    const capAnswer = await capRetriever.getAnswer(capCompletion);
    const baselineAnswer = [...capCompletion].sort(
      (a, b) => b.score - a.score || a.id.localeCompare(b.id),
    );
    const graphLimitEval = {
      baselineItems: baselineAnswer.length,
      improvedItems: capAnswer.length,
      baselineTokens: estimateTokens(JSON.stringify(baselineAnswer)),
      improvedTokens: estimateTokens(JSON.stringify(capAnswer)),
    };

    const report = {
      lexical: { baseline: lexicalBaseline, improved: lexicalImproved },
      routing: { baselineAccuracy: routingBaseline, improvedAccuracy: routingImproved },
      confidence: confidenceEval,
      rerankEvidence: rerankEval,
      cache: cacheEval,
      embeddingDedupe: embeddingEval,
      graphEdgeWeighting: graphEdgeEval,
      graphLimit: graphLimitEval,
    };
    process.stdout.write(`\nquality-eval ${JSON.stringify(report, null, 2)}\n`);

    // Assertions — measured deltas with safety margin.
    expect(lexicalImproved.recall).toBeGreaterThan(lexicalBaseline.recall + 0.4);
    expect(lexicalImproved.mrr).toBeGreaterThan(lexicalBaseline.mrr + 0.4);
    expect(lexicalImproved.recall).toBeGreaterThanOrEqual(0.95);

    expect(routingImproved).toBe(1);
    expect(routingImproved).toBeGreaterThan(routingBaseline);

    expect(confidenceEval.improvedBrier).toBeLessThan(confidenceEval.legacyBrier - 0.03);
    expect(confidenceEval.improvedAcc).toBeGreaterThan(confidenceEval.legacyAcc);

    expect(rerankEval.improvedNdcg).toBeGreaterThan(rerankEval.baselineNdcg);
    expect(rerankEval.improvedMrr).toBeGreaterThan(rerankEval.baselineMrr);

    expect(cacheEval.improvedEntries).toBeLessThan(cacheEval.baselineEntries);
    expect(cacheEval.improvedHits).toBeGreaterThan(cacheEval.baselineHits);

    expect(embeddingEval.embeddedSymbols).toBe(12);
    expect(embeddingEval.improvedRequests).toBeLessThan(embeddingEval.baselineRequests);
    expect(embeddingEval.improvedTokens).toBeLessThan(embeddingEval.baselineTokens);

    expect(graphEdgeEval.improvedMrr).toBeGreaterThan(graphEdgeEval.baselineMrr);
    expect(graphLimitEval.improvedItems).toBe(10);
    expect(graphLimitEval.improvedTokens).toBeLessThan(graphLimitEval.baselineTokens);
  });
});
