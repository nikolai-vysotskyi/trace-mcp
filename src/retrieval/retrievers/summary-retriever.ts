/**
 * Summary retriever — composes `LexicalRetriever` and augments each hit
 * with the symbol's stored summary text (column `symbols.summary`).
 *
 * Goal: cheaper context than fetching full source, denser than just a
 * name + signature. Useful as the second stage in many "scan then read"
 * workflows.
 *
 * No new search algorithm — pure adapter over the existing lexical path
 * and the existing `Store.getSymbolBySymbolId` lookup.
 *
 * Step mapping:
 *   - getContext   → forward to lexical
 *   - getCompletion→ lexical search, then summary lookup per hit
 *   - getAnswer    → trim to top-K
 */
import type { Store } from '../../db/store.js';
import type { BaseRetriever, RetrievedItem, RetrieverContext } from '../types.js';
import { runRetriever } from '../types.js';
import type { LexicalQuery, LexicalResult } from './lexical-retriever.js';

export interface SummaryQuery {
  /** Raw user query — passed straight to the lexical retriever. */
  text: string;
  /** Top-K cap applied by `getAnswer`. Default 20. */
  limit?: number;
}

export interface SummaryHit {
  /** Symbol id (string form). */
  id: string;
  /** Display name. */
  name: string;
  /** Symbol kind (function/class/method/…). */
  kind: string;
  /** FQN if known. */
  fqn: string | null;
  /** The summary text from the symbols table, `null` if not yet computed. */
  summary: string | null;
  /**
   * Compact evidence snippet for display: the stored summary when present,
   * otherwise the symbol signature clipped to 160 chars. `null` when neither
   * exists. Kept separate from `summary` so existing consumers can still tell
   * "no summary stored".
   */
  snippet?: string | null;
  /** Original lexical score (BM25-derived, higher is better). */
  lexicalScore: number;
}

export type SummaryResult = RetrievedItem<SummaryHit>;

interface SummaryCtx {
  text: string;
  limit: number;
}

const DEFAULT_LIMIT = 20;
const MAX_SNIPPET_CHARS = 160;

function buildEvidenceSnippet(
  summary: string | null | undefined,
  signature: string | null | undefined,
): string | null {
  const source = summary && summary.trim().length > 0 ? summary : signature;
  if (!source) return null;
  const singleLine = source.replace(/\s+/g, ' ').trim();
  if (!singleLine) return null;
  return singleLine.length > MAX_SNIPPET_CHARS
    ? `${singleLine.slice(0, MAX_SNIPPET_CHARS - 1)}…`
    : singleLine;
}

export class SummaryRetriever implements BaseRetriever<SummaryQuery, SummaryResult> {
  readonly name = 'summary';
  private lastLimit = DEFAULT_LIMIT;

  constructor(
    private readonly lexical: BaseRetriever<LexicalQuery, LexicalResult>,
    private readonly store: Store,
  ) {}

  async getContext(query: SummaryQuery): Promise<RetrieverContext<SummaryCtx>> {
    const text = (query.text ?? '').trim();
    const limit =
      typeof query.limit === 'number' && Number.isFinite(query.limit) && query.limit > 0
        ? Math.floor(query.limit)
        : DEFAULT_LIMIT;
    this.lastLimit = limit;
    return {
      query,
      data: {
        text,
        limit,
      },
    };
  }

  async getCompletion(context: RetrieverContext<unknown>): Promise<SummaryResult[]> {
    const ctx = context.data as SummaryCtx;
    if (!ctx.text) return [];

    const lexicalResults = await runRetriever(this.lexical, {
      text: ctx.text,
      limit: ctx.limit,
    });

    return lexicalResults.map((hit) => {
      const row = this.store.getSymbolBySymbolId(hit.id);
      const summary = row?.summary ?? null;
      return {
        id: hit.id,
        score: hit.score,
        source: 'summary',
        payload: {
          id: hit.id,
          name: hit.payload.name,
          kind: hit.payload.kind,
          fqn: hit.payload.fqn,
          summary,
          snippet: buildEvidenceSnippet(summary, row?.signature),
          lexicalScore: hit.score,
        },
      };
    });
  }

  async getAnswer(results: SummaryResult[]): Promise<SummaryResult[]> {
    return results.slice(0, this.lastLimit);
  }
}

/** Factory — keeps `register()` call sites short. */
export function createSummaryRetriever(
  lexical: BaseRetriever<LexicalQuery, LexicalResult>,
  store: Store,
): SummaryRetriever {
  return new SummaryRetriever(lexical, store);
}
