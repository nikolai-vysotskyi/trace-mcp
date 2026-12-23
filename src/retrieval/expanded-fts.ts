/**
 * Recall-oriented fallback around `searchFts`.
 *
 * `searchFts` (src/db/fts.ts) wraps every whitespace token in a quoted phrase
 * with FTS5's implicit AND. That is the right default — precise, explainable
 * rankings for exact lookups — but it returns zero rows for two common shapes:
 *
 *   1. natural-language phrases: `"where" "does" "auth" "fail"` needs every
 *      word in one row;
 *   2. partial camelCase identifiers: `auth` does not match the single FTS5
 *      token `authservice` produced by `AuthService`.
 *
 * `searchFtsExpanded` preserves the exact primary query verbatim and only when
 * it yields no rows (and no pagination offset was requested) runs a small,
 * capped set of per-term prefix probes and fuses them with weighted reciprocal
 * rank fusion. Prefix matching is what bridges the camelCase gap
 * (`"auth"*` matches `authservice`) and abbreviation gap
 * (`"config"*` matches `configuration`).
 *
 * The primary path is byte-identical to calling `searchFts` directly — see
 * `__tests__/expanded-fts.test.ts` and the golden `lexical-retriever.test.ts`.
 */
import type Database from 'better-sqlite3';
import {
  type FtsFilters,
  type FtsResult,
  MARKDOWN_SYMBOL_KINDS,
  filePatternToLike,
  queryWantsModuleBodies,
  searchFts,
} from '../db/fts.js';
import {
  MAX_EXPANSION_TERMS,
  planExpansionQueries,
  prefixMatchExpression,
} from '../intent/query-expansion.js';

/** RRF smoothing constant — matches the fusion default used elsewhere. */
const FALLBACK_RRF_K = 60;

/**
 * Run one FTS5 MATCH expression with the same filters and bm25 weights as
 * `searchFts`. Kept local because `searchFts` always escapes its input (and
 * strips `*`), so prefix expressions must bypass the query escaper.
 */
export function searchFtsExpression(
  db: Database.Database,
  expression: string,
  limit: number,
  filters?: FtsFilters,
  originalQuery: string = expression,
): FtsResult[] {
  if (!expression || limit <= 0) return [];

  const conditions: string[] = ['symbols_fts MATCH ?'];
  const params: unknown[] = [expression];

  if (filters?.kind) {
    conditions.push('s.kind = ?');
    params.push(filters.kind);
  }
  if (filters?.language) {
    conditions.push('f.language = ?');
    params.push(filters.language);
  }
  if (filters?.filePattern) {
    conditions.push('f.path LIKE ?');
    params.push(filePatternToLike(filters.filePattern));
  }

  // Mirror searchFts's markdown guard byte-for-byte.
  const askingForMarkdownKind = filters?.kind && MARKDOWN_SYMBOL_KINDS.has(filters.kind);
  const askingForMarkdownLanguage = filters?.language === 'markdown';
  const askingForMarkdownFiles =
    filters?.filePattern != null && /\.(md|mdx|markdown|qmd)\b/i.test(filters.filePattern);
  if (
    filters?.excludeMarkdown &&
    !askingForMarkdownKind &&
    !askingForMarkdownLanguage &&
    !askingForMarkdownFiles
  ) {
    conditions.push(`s.kind NOT IN (${[...MARKDOWN_SYMBOL_KINDS].map(() => '?').join(',')})`);
    for (const k of MARKDOWN_SYMBOL_KINDS) params.push(k);
  }

  if (filters?.excludeModuleBodies && !queryWantsModuleBodies(originalQuery)) {
    conditions.push("s.name NOT GLOB '__module__*'");
  }

  const needsFileJoin = filters?.language || filters?.filePattern;
  const fileJoin = needsFileJoin ? 'JOIN files f ON f.id = s.file_id' : '';

  const sql = `
    SELECT
      s.id as symbolId,
      bm25(symbols_fts, 10.0, 5.0, 3.0, 1.0) as rank,
      s.name,
      s.fqn,
      s.kind,
      s.file_id as fileId,
      s.symbol_id as symbolIdStr
    FROM symbols_fts fts
    JOIN symbols s ON s.id = fts.rowid
    ${fileJoin}
    WHERE ${conditions.join(' AND ')}
    ORDER BY bm25(symbols_fts, 10.0, 5.0, 3.0, 1.0)
    LIMIT ?
  `;
  params.push(limit);
  return db.prepare(sql).all(...params) as FtsResult[];
}

export interface ExpandedFtsOptions {
  /** Disable fallback probes (exact searchFts behaviour only). */
  expand?: boolean;
  /** Max fallback probes. Defaults to `MAX_EXPANSION_TERMS` (6). */
  maxExpansionTerms?: number;
}

/**
 * Exact FTS search first; if it finds nothing at offset 0, probe per-term
 * prefix expressions and weighted-RRF fuse the hits.
 *
 * Returned rows keep the `FtsResult` shape. Fallback rows carry
 * `rank = -fusedScore` (negative, lower = better, mirroring the bm25 sign
 * convention) so callers that flip the sign still see "higher is better".
 */
export function searchFtsExpanded(
  db: Database.Database,
  query: string,
  limit = 20,
  offset = 0,
  filters?: FtsFilters,
  options?: ExpandedFtsOptions,
): FtsResult[] {
  if (!query || query.trim().length === 0 || limit <= 0) return [];

  const primary = searchFts(db, query, limit, offset, filters);
  if (primary.length > 0) return primary;

  // Never synthesize a fallback page for an offset beyond the exact result
  // set — pagination off the end of a result list should stay empty.
  if (offset > 0) return [];
  if (options?.expand === false) return [];

  const plan = planExpansionQueries(
    query,
    Math.min(options?.maxExpansionTerms ?? MAX_EXPANSION_TERMS, MAX_EXPANSION_TERMS),
  );
  if (plan.length === 0) return [];

  const probeLimit = Math.max(limit * 2, 20);
  const accum = new Map<number, { row: FtsResult; score: number }>();

  for (const { term, weight } of plan) {
    const expression = prefixMatchExpression(term);
    if (!expression) continue;
    let rows: FtsResult[];
    try {
      rows = searchFtsExpression(db, expression, probeLimit, filters, query);
    } catch {
      // A malformed expression must never turn a zero-hit search into an error.
      continue;
    }
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i]!;
      const contribution = weight / (FALLBACK_RRF_K + i + 1);
      const prev = accum.get(row.symbolId);
      if (prev) {
        prev.score += contribution;
        // Keep the best raw bm25 row for payload fidelity (lower rank = better).
        if (row.rank < prev.row.rank) prev.row = row;
      } else {
        accum.set(row.symbolId, { row, score: contribution });
      }
    }
  }

  if (accum.size === 0) return [];

  return [...accum.values()]
    .sort((a, b) => b.score - a.score || a.row.rank - b.row.rank)
    .slice(0, limit)
    .map(({ row, score }) => ({ ...row, rank: -score }));
}
