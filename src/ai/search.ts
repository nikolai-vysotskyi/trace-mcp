/**
 * Hybrid search: combines FTS5 + vector search using Reciprocal Rank Fusion (RRF).
 * Falls back to FTS5-only when AI is unavailable.
 */
import type Database from 'better-sqlite3';
import { type FtsResult } from '../db/fts.js';
import { searchFtsExpanded } from '../retrieval/expanded-fts.js';
import type { EmbeddingService, RerankerService, VectorStore } from './interfaces.js';
import { buildRerankDocumentText } from './reranker.js';

interface HybridSearchResult {
  symbolId: number;
  name: string;
  fqn: string | null;
  kind: string;
  fileId: number;
  symbolIdStr: string;
  score: number;
}

export interface HybridSearchOptions {
  /**
   * Weight of the semantic (vector) component in [0, 1].
   * - 0   → FTS5 only (lexical / BM25). Equivalent to passing a null vectorStore.
   * - 0.5 → Balanced RRF fusion (default).
   * - 1   → Vector only (pure semantic).
   * Intermediate values linearly interpolate the two RRF contributions.
   */
  semanticWeight?: number;
}

const RRF_K = 60;

/**
 * Combine FTS5 + vector search using RRF (Reciprocal Rank Fusion).
 *
 * When vectorStore/embeddingService are null, falls back to FTS5-only.
 * The relative contribution of each ranker is controlled by `options.semanticWeight`
 * (default 0.5 — balanced).
 */
export async function hybridSearch(
  db: Database.Database,
  query: string,
  vectorStore: VectorStore | null,
  embeddingService: EmbeddingService | null,
  limit: number,
  reranker?: RerankerService | null,
  options?: HybridSearchOptions,
): Promise<HybridSearchResult[]> {
  // Clamp the weight; 0.5 = balanced (the historical default RRF behavior).
  const semanticWeight = Math.min(1, Math.max(0, options?.semanticWeight ?? 0.5));
  const lexicalWeight = 1 - semanticWeight;
  // semantic_only: skip FTS entirely when weight is 1
  const skipFts = semanticWeight >= 0.999;
  // lexical_only: skip vector entirely when weight is 0
  const skipVector = semanticWeight <= 0.001;
  // 1. FTS5 search (skipped in pure-semantic mode)
  // Same default exclusion as the lexical path: synthetic module-body
  // pseudo-symbols are not search answers, and spending candidate slots on rows
  // the caller will never see starves the real ones (TRA-985).
  const ftsResults = skipFts
    ? []
    : searchFtsExpanded(db, query, limit * 3, 0, { excludeModuleBodies: true });

  // Build FTS rank map: symbolId -> rank position (0-based)
  const ftsRanked = new Map<number, { rank: number; result: FtsResult }>();
  for (let i = 0; i < ftsResults.length; i++) {
    ftsRanked.set(ftsResults[i].symbolId, { rank: i, result: ftsResults[i] });
  }

  // 2. Vector search (if available, and not running in pure-lexical mode)
  const vectorRanked = new Map<number, number>();

  if (!skipVector && vectorStore && embeddingService) {
    try {
      const queryEmbedding = await embeddingService.embed(query, 'query');
      if (queryEmbedding.length > 0) {
        const vectorResults = vectorStore.search(queryEmbedding, limit * 3);
        for (let i = 0; i < vectorResults.length; i++) {
          vectorRanked.set(vectorResults[i].id, i);
        }
      }
    } catch {
      // Vector search failed, continue with FTS-only
    }
  }

  // 3. Weighted RRF fusion. Each ranker contributes (weight × 1 / (k + rank)).
  // weight=0.5 for both reproduces the historical balanced fusion exactly (up to a constant).
  const allIds = new Set([...ftsRanked.keys(), ...vectorRanked.keys()]);

  // Symbols that only the vector channel returned need their metadata. Fetch
  // them in chunked IN queries instead of one SELECT per candidate (the
  // previous N+1 query scaled with result count on every hybrid search).
  const vectorOnlyIds = [...allIds].filter((id) => !ftsRanked.has(id));
  const vectorOnlyRows = fetchSymbolRows(db, vectorOnlyIds);

  const fused: HybridSearchResult[] = [];

  for (const id of allIds) {
    let score = 0;

    const ftsEntry = ftsRanked.get(id);
    if (ftsEntry !== undefined) {
      score += lexicalWeight * (1 / (RRF_K + ftsEntry.rank));
    }

    const vecRank = vectorRanked.get(id);
    if (vecRank !== undefined) {
      score += semanticWeight * (1 / (RRF_K + vecRank));
    }

    // We need name/fqn/kind/fileId — get from FTS if available, else look up
    if (ftsEntry) {
      fused.push({
        symbolId: id,
        name: ftsEntry.result.name,
        fqn: ftsEntry.result.fqn,
        kind: ftsEntry.result.kind,
        fileId: ftsEntry.result.fileId,
        symbolIdStr: ftsEntry.result.symbolIdStr,
        score,
      });
    } else {
      // Symbol only in vector results — look up from the batch map
      const row = vectorOnlyRows.get(id);
      if (row) {
        fused.push({
          symbolId: id,
          name: row.name,
          fqn: row.fqn,
          kind: row.kind,
          fileId: row.file_id,
          symbolIdStr: row.symbol_id,
          score,
        });
      }
    }
  }

  // 4. Sort by RRF score descending
  fused.sort((a, b) => b.score - a.score);

  // 5. Optional reranking
  if (reranker && fused.length > 1) {
    try {
      const candidates = fused.slice(0, limit * 2);
      // Evidence for the reranker: signature + summary let the model tell
      // overloads apart and see return types; bounded to RERANK_DOCUMENT_MAX_CHARS.
      const evidence = fetchRerankEvidence(
        db,
        candidates.map((c) => c.symbolId),
      );
      const docs = candidates.map((c) => {
        const ev = evidence.get(c.symbolId);
        return {
          id: c.symbolId,
          text: buildRerankDocumentText({
            kind: c.kind,
            name: c.name,
            fqn: c.fqn,
            signature: ev?.signature ?? null,
            summary: ev?.summary ?? null,
          }),
        };
      });
      const reranked = await reranker.rerank(query, docs, limit);
      const candidateById = new Map(candidates.map((c) => [c.symbolId, c]));
      const result: HybridSearchResult[] = [];
      for (const r of reranked) {
        const original = candidateById.get(r.id);
        if (original) {
          result.push({ ...original, score: r.score });
        }
      }
      return result;
    } catch {
      // Reranker failed, fall through to RRF-only results
    }
  }

  return fused.slice(0, limit);
}

interface SymbolLookupRow {
  id: number;
  name: string;
  fqn: string | null;
  kind: string;
  file_id: number;
  symbol_id: string;
}

/** Batch symbol lookup by numeric id, chunked to SQLite's variable limit. */
function fetchSymbolRows(
  db: Database.Database,
  ids: readonly number[],
): Map<number, SymbolLookupRow> {
  const out = new Map<number, SymbolLookupRow>();
  const CHUNK = 900;
  for (let i = 0; i < ids.length; i += CHUNK) {
    const chunk = ids.slice(i, i + CHUNK);
    if (chunk.length === 0) continue;
    const placeholders = chunk.map(() => '?').join(',');
    const rows = db
      .prepare(
        `SELECT id, name, fqn, kind, file_id, symbol_id FROM symbols WHERE id IN (${placeholders})`,
      )
      .all(...chunk) as SymbolLookupRow[];
    for (const row of rows) out.set(row.id, row);
  }
  return out;
}

/** Fetch signature/summary evidence for reranker candidates in one batched query. */
function fetchRerankEvidence(
  db: Database.Database,
  ids: readonly number[],
): Map<number, { signature: string | null; summary: string | null }> {
  const out = new Map<number, { signature: string | null; summary: string | null }>();
  const CHUNK = 900;
  for (let i = 0; i < ids.length; i += CHUNK) {
    const chunk = ids.slice(i, i + CHUNK);
    if (chunk.length === 0) continue;
    const placeholders = chunk.map(() => '?').join(',');
    try {
      const rows = db
        .prepare(`SELECT id, signature, summary FROM symbols WHERE id IN (${placeholders})`)
        .all(...chunk) as Array<{
        id: number;
        signature: string | null;
        summary: string | null;
      }>;
      for (const row of rows) {
        out.set(row.id, { signature: row.signature, summary: row.summary });
      }
    } catch {
      // Evidence enrichment is best-effort — reranking still runs on base fields.
    }
  }
  return out;
}
