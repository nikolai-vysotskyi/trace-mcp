/**
 * Graph-completion retriever — cognee's signature retrieval pattern.
 *
 * ## What this is
 *
 * Vertical slice of plan-cognee-P12: given a natural-language query, find
 * top-K seed symbols via the existing lexical (BM25/FTS) path, then expand
 * each seed by 1 hop through the dependency graph to surface high-value
 * neighbours (callees / callers / imports / implementors / etc.).
 *
 * This retriever is a **pure adapter** — it composes two existing pieces:
 *   - `LexicalRetriever` (P01) for seed discovery
 *   - `traverseGraph` (`src/tools/analysis/traverse-graph.ts:167`) for the
 *     1-hop neighbourhood walk
 *
 * No new graph algorithm, no new SQL beyond what the helper already exposes.
 *
 * ## Output shape
 *
 * Each `GraphCompletionResult.payload` carries:
 *   - `symbol_id`     — stable graph id (mirrors `RetrievedItem.id`)
 *   - `name`          — display name
 *   - `file`          — repo-relative path (best-effort; '' for file nodes)
 *   - `line`          — first line of the symbol (null when unavailable)
 *   - `provenance`    — 'seed' (came from lexical hit) | 'expanded' (1-hop)
 *   - `seed_id`       — for expanded items, which seed they were reached from
 *
 * ## Score-blend math
 *
 * For each seed we keep `score_seed = lexical.score` (BM25 sign-flipped to
 * "higher is better", as set up by P01's LexicalRetriever).
 *
 * For each 1-hop neighbour we compute:
 *
 *     score_expanded = score_seed * EXPANSION_PENALTY
 *
 * with `EXPANSION_PENALTY = 0.5`. This is the simplest defensible blend:
 *   - neighbours always rank below their seed,
 *   - hub neighbours reached from multiple seeds get the **highest** seed's
 *     blended score (see dedup below),
 *   - the constant 0.5 is borrowed from cognee's `triplet_distance_penalty`
 *     family (see plan P12 §Design) collapsed for 1-hop; richer
 *     `exp(-distance / penalty)` is deferred until we measure utility past
 *     1 hop (see "Out of scope" in the IMPL report).
 *
 * ## Dedup strategy
 *
 * The output may contain the same symbol once as a seed and again as an
 * expanded neighbour, or as expanded from two different seeds. We dedupe
 * by `symbol_id`, **keeping the best score**:
 *   1. Seed-with-seed: collapse (shouldn't happen — LexicalRetriever
 *      already returns unique symbol_ids — but defensive).
 *   2. Seed-then-expanded: keep the seed (provenance wins over score
 *      since `score_seed > score_seed * 0.5`).
 *   3. Expanded-then-expanded: keep the highest blended score; record
 *      which seed produced it.
 *
 * ## Out of scope for this slice
 *
 * - Registering as an MCP tool (P03 owns the mode registry wire-in).
 * - `hop_limit > 1` — we stop at 1 hop until we measure value past that.
 * - LLM completion step from cognee — that's a follow-up; for now the
 *   retriever surfaces a ranked symbol list, not a prose answer.
 * - Cross-language graph walks — we use whatever the existing helper
 *   already supports (it's edge-type agnostic).
 */
import type { Store } from '../../db/store.js';
import type { SymbolRow } from '../../db/types.js';
import { diversifyRanked } from '../../scoring/diversity.js';
import type { TraverseNode } from '../../tools/analysis/traverse-graph.js';
import { traverseGraph } from '../../tools/analysis/traverse-graph.js';
import { LexicalRetriever } from './lexical-retriever.js';
import type { BaseRetriever, RetrievedItem, RetrieverContext } from '../types.js';
import { runRetriever } from '../types.js';

/** Knobs accepted at the query boundary. */
export interface GraphCompletionQuery {
  /** Raw user query — forwarded to the lexical seed retriever. */
  query: string;
  /** How many seed symbols to fetch via lexical search. Default 5. */
  seed_k?: number;
  /**
   * Graph traversal depth. Default 1.
   *
   * `hop_limit === 0` is a degenerate mode that skips expansion entirely
   * and behaves as a thin proxy for `LexicalRetriever`. Useful for
   * eval/CI to A/B the expansion contribution.
   *
   * Values greater than 1 are accepted by the underlying walker but the
   * blend math only models a single hop (P12 follow-up territory).
   */
  hop_limit?: number;
  /**
   * Cap on neighbours kept per seed after walking. Default 5.
   *
   * The traversal helper itself has a `max_nodes` budget; this cap is
   * applied to the post-traversal neighbour list to keep the response
   * shape predictable when a single seed has many outgoing edges.
   */
  expand_per_seed?: number;
  /** Top-K cap applied by `getAnswer`. Default 20. */
  limit?: number;
}

/** Payload describing a single graph-completion hit. */
export interface GraphCompletionPayload {
  symbol_id: string;
  name: string;
  file: string;
  line: number | null;
  provenance: 'seed' | 'expanded';
  /** Set on expanded items — which seed produced the hop. */
  seed_id?: string;
  /** Signature snippet — compact evidence so callers can judge a hit without a follow-up read. */
  signature?: string | null;
}

export type GraphCompletionResult = RetrievedItem<GraphCompletionPayload>;

/** Internal context: what `getCompletion` needs. */
interface GraphCompletionCtx {
  query: string;
  seed_k: number;
  hop_limit: number;
  expand_per_seed: number;
  limit: number;
}

/** Per-hop score multiplier — see "Score-blend math" in the file header. */
const EXPANSION_PENALTY = 0.5;
/** Default seed count if the caller doesn't specify. */
const DEFAULT_SEED_K = 5;
/** Default expansion fan-out per seed. */
const DEFAULT_EXPAND_PER_SEED = 5;
/** Default hop limit — 1 hop in the dependency graph. */
const DEFAULT_HOP_LIMIT = 1;
/** Default total result cap (consistent with the other named retrievers). */
const DEFAULT_LIMIT = 20;

/**
 * Edge-type relevance multiplier applied on top of the generic 0.5 hop
 * penalty. A `calls`/`extends` neighbour is a stronger completion of a seed
 * than a generic `imports` neighbour. Values only alter multi-edge-type
 * graphs: the historical calls-only 0.5 blend is preserved exactly (weight 1).
 */
const EDGE_TYPE_WEIGHTS: Record<string, number> = {
  calls: 1.0,
  called_by: 1.0,
  invokes: 1.0,
  instantiates: 1.0,
  overrides: 0.95,
  overridden_by: 0.95,
  extends: 0.9,
  implements: 0.9,
  ts_extends: 0.9,
  inherits: 0.9,
  uses_trait: 0.85,
  mixins: 0.85,
  belongs_to: 0.85,
  has_many: 0.8,
  has_one: 0.8,
  routes_to: 0.9,
  api_calls: 0.9,
  dispatches: 0.85,
  listens_to: 0.85,
  middleware_guards: 0.85,
  validates_with: 0.8,
  references: 0.8,
  accesses_property: 0.75,
  reads: 0.75,
  writes: 0.75,
  uses: 0.8,
  imports: 0.7,
  esm_imports: 0.7,
  nuxt_auto_imports: 0.75,
  requires: 0.7,
  includes: 0.7,
  exports: 0.6,
  test_covers: 0.6,
  tests: 0.6,
};
const DEFAULT_EDGE_WEIGHT = 0.75;

/**
 * Per-hop decay beyond the first hop: depth 1 keeps the historical 0.5
 * penalty, depth 2 multiplies by 0.6, depth 3 by 0.36, etc.
 */
const DEPTH_DECAY_PER_HOP = 0.6;

/** Max signature characters surfaced as evidence on each graph hit. */
const MAX_SIGNATURE_CHARS = 160;

function edgeWeight(edgeType: string | null): number {
  if (!edgeType) return DEFAULT_EDGE_WEIGHT;
  return EDGE_TYPE_WEIGHTS[edgeType] ?? DEFAULT_EDGE_WEIGHT;
}

function compactSignature(signature: string | null | undefined): string | null {
  if (!signature) return null;
  const singleLine = signature.replace(/\s+/g, ' ').trim();
  if (!singleLine) return null;
  return singleLine.length > MAX_SIGNATURE_CHARS
    ? `${singleLine.slice(0, MAX_SIGNATURE_CHARS - 1)}…`
    : singleLine;
}

export class GraphCompletionRetriever
  implements BaseRetriever<GraphCompletionQuery, GraphCompletionResult>
{
  readonly name = 'graph_completion';

  private readonly lexical: LexicalRetriever;
  private lastLimit = DEFAULT_LIMIT;

  constructor(private readonly store: Store) {
    this.lexical = new LexicalRetriever(store);
  }

  async getContext(query: GraphCompletionQuery): Promise<RetrieverContext<GraphCompletionCtx>> {
    const text = (query.query ?? '').trim();
    const limit =
      typeof query.limit === 'number' && Number.isFinite(query.limit) && query.limit > 0
        ? Math.floor(query.limit)
        : DEFAULT_LIMIT;
    this.lastLimit = limit;
    return {
      query,
      data: {
        query: text,
        seed_k: query.seed_k ?? DEFAULT_SEED_K,
        hop_limit: query.hop_limit ?? DEFAULT_HOP_LIMIT,
        expand_per_seed: query.expand_per_seed ?? DEFAULT_EXPAND_PER_SEED,
        limit,
      },
    };
  }

  async getCompletion(context: RetrieverContext<unknown>): Promise<GraphCompletionResult[]> {
    const ctx = context.data as GraphCompletionCtx;
    if (!ctx.query) return [];

    // Step A — Seed discovery via the existing lexical adapter (which now
    // includes recall fallback for natural-language / partial-identifier
    // queries that exact FTS misses).
    const seedItems = await runRetriever(this.lexical, {
      text: ctx.query,
      limit: ctx.seed_k,
    });
    if (seedItems.length === 0) return [];

    // Local symbol cache: a shared neighbour reached from several seeds is
    // resolved once instead of re-queried per hop.
    const symbolCache = new Map<string, SymbolRow | null>();
    const lookupSymbol = (symbolId: string): SymbolRow | null => {
      if (symbolCache.has(symbolId)) return symbolCache.get(symbolId) ?? null;
      const row = this.store.getSymbolBySymbolId(symbolId) ?? null;
      symbolCache.set(symbolId, row);
      return row;
    };
    const filePathCache = new Map<number, string>();
    const lookupFilePath = (fileId: number): string => {
      const cached = filePathCache.get(fileId);
      if (cached !== undefined) return cached;
      const path = this.store.getFileById(fileId)?.path ?? '';
      filePathCache.set(fileId, path);
      return path;
    };
    const symbolFile = (symbolId: string, fallbackFileId?: number): string => {
      const sym = lookupSymbol(symbolId);
      if (sym) return lookupFilePath(sym.file_id);
      return fallbackFileId != null ? lookupFilePath(fallbackFileId) : '';
    };

    // Build the seed payload up front so we can look up enrichment data
    // (file path, line number, signature evidence) without re-querying.
    const seedResults: GraphCompletionResult[] = seedItems.map((item) => {
      const sym = lookupSymbol(item.id);
      return {
        id: item.id,
        score: item.score,
        source: 'graph_completion:seed',
        payload: {
          symbol_id: item.id,
          name: item.payload.name,
          file: symbolFile(item.id, item.payload.fileId),
          line: sym?.line_start ?? null,
          provenance: 'seed',
          signature: compactSignature(sym?.signature),
        },
      };
    });

    // Hop-limit zero — degenerate to LexicalRetriever output.
    if (ctx.hop_limit <= 0) return seedResults;

    // Step B — For each seed, walk outgoing in the dependency graph and
    // collect up to `expand_per_seed` neighbours. Higher-value edge types are
    // preferred when a node has more neighbours than the cap.
    const expansions: GraphCompletionResult[] = [];
    for (const seed of seedResults) {
      const walk = traverseGraph(this.store, {
        start_symbol_id: seed.payload.symbol_id,
        direction: 'outgoing',
        max_depth: ctx.hop_limit,
        // Allow a little headroom over the cap so we have something to
        // trim by score; the +1 accounts for the seed itself which the
        // walker always emits at depth 0.
        max_nodes: ctx.expand_per_seed + 1,
      });
      if (!walk) continue;

      const neighbours = walk.nodes
        .filter((n: TraverseNode) => n.depth > 0 && n.kind === 'symbol')
        .sort((a, b) => edgeWeight(b.edge_type) - edgeWeight(a.edge_type))
        .slice(0, ctx.expand_per_seed);

      for (const n of neighbours) {
        const sym = lookupSymbol(n.id);
        const depthFactor = Math.pow(DEPTH_DECAY_PER_HOP, Math.max(0, n.depth - 1));
        expansions.push({
          id: n.id,
          score: seed.score * EXPANSION_PENALTY * edgeWeight(n.edge_type) * depthFactor,
          source: 'graph_completion:expanded',
          payload: {
            symbol_id: n.id,
            name: n.name,
            file: sym ? lookupFilePath(sym.file_id) : '',
            line: sym?.line_start ?? null,
            provenance: 'expanded',
            seed_id: seed.payload.symbol_id,
            signature: compactSignature(sym?.signature),
          },
        });
      }
    }

    return [...seedResults, ...expansions];
  }

  async getAnswer(results: GraphCompletionResult[]): Promise<GraphCompletionResult[]> {
    // Dedupe by symbol_id, keeping the best score. Seeds win ties over
    // expansions because seeds always have the higher pre-blend score.
    const best = new Map<string, GraphCompletionResult>();
    for (const r of results) {
      const prev = best.get(r.id);
      if (!prev || r.score > prev.score) {
        best.set(r.id, r);
      }
    }
    const sorted = [...best.values()].sort((a, b) => b.score - a.score || a.id.localeCompare(b.id));
    // Spread expansions across seeds: once a seed has contributed a hit, its
    // next neighbour is discounted so other seeds surface earlier. Scores are
    // not mutated — only ordering and the final top-K cut are affected.
    return diversifyRanked(sorted, {
      groupOf: (r) =>
        r.payload.provenance === 'expanded'
          ? `expanded:${r.payload.seed_id ?? 'unknown'}`
          : `seed:${r.id}`,
      scoreOf: (r) => r.score,
      limit: this.lastLimit,
    });
  }
}

/** Factory — keeps `register()` call sites short. */
export function createGraphCompletionRetriever(store: Store): GraphCompletionRetriever {
  return new GraphCompletionRetriever(store);
}
