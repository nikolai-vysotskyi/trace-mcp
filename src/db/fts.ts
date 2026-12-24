import type Database from 'better-sqlite3';

export interface FtsResult {
  symbolId: number;
  rank: number;
  name: string;
  fqn: string | null;
  kind: string;
  fileId: number;
  symbolIdStr: string;
}

export interface FtsFilters {
  kind?: string;
  language?: string;
  filePattern?: string;
  /**
   * If true (and `kind` is not one of the markdown-specific kinds, and
   * `language !== 'markdown'`), exclude markdown headings/tags from the FTS
   * result. Markdown sections otherwise dominate generic queries like
   * "configuration" / "search" because heading names overlap with TS class
   * names. Default: false (no exclusion) — callers opt in explicitly.
   */
  excludeMarkdown?: boolean;
  /**
   * If true, exclude the synthetic `__module__` pseudo-symbols the language
   * plugins emit so the call graph can attribute module-body call sites
   * (`metadata.synthetic = true`). They carry no source an agent can read —
   * their signature is `(module body) <path>`, which the `file` field already
   * says — but their name embeds the file's basename at FTS weight 10, so they
   * outrank real symbols on any filename-shaped query. Bypassed when the query
   * itself names `__module__`. Default: false — callers opt in explicitly.
   */
  excludeModuleBodies?: boolean;
}

/** Kinds emitted by the markdown plugin. Kept in one place so the FTS-level
 *  default-exclusion guard stays in sync with the plugin. */
export const MARKDOWN_SYMBOL_KINDS: ReadonlySet<string> = new Set(['heading', 'tag']);

/**
 * Synthetic module-body pseudo-symbols are named `__module__…` by every plugin
 * that emits them. The SQL guard below covers the lexical path; the vector and
 * fusion paths produce candidates that never touch this query, so they filter
 * with this predicate after merging. One definition, so the two cannot drift.
 */
export function isModuleBodyName(name: string): boolean {
  return name.startsWith('__module__');
}

/** True when the caller asked for module bodies by name, which bypasses the guard. */
export function queryWantsModuleBodies(query: string): boolean {
  return query.includes('__module__');
}

export interface FtsSearchOutcome {
  results: FtsResult[];
  /** True when the exact AND query matched nothing and a relaxed OR/prefix query produced the hits. */
  relaxed: boolean;
  /** The relaxed FTS expression actually sent to MATCH, when `relaxed` is true. */
  relaxedQuery?: string;
}

// Short natural-language glue words that would otherwise flood an OR fallback
// with every symbol in the index. Only applied to the relaxed query — the
// exact query path stays byte-identical to prior behaviour.
const RELAXED_STOPWORDS = new Set([
  'a',
  'an',
  'and',
  'are',
  'be',
  'do',
  'does',
  'for',
  'how',
  'in',
  'is',
  'it',
  'of',
  'on',
  'or',
  'that',
  'the',
  'this',
  'to',
  'what',
  'when',
  'where',
  'why',
  'with',
]);

function ftsQueryTerms(query: string): string[] {
  const cleaned = query
    .replace(/['"(){}[\]*:^~!@#$%&]/g, ' ')
    .replace(/\b(OR|AND|NOT)\b/gi, ' ')
    .trim();
  if (!cleaned) return [];
  return cleaned.split(/\s+/).filter(Boolean);
}

/**
 * Relaxed recall query used only when the exact AND query matched nothing:
 * prefix-match each meaningful term and OR them so natural-language queries
 * ("snake ringtone sound") still find symbols that match any one term.
 */
export function relaxedFtsQuery(query: string): string {
  const terms = ftsQueryTerms(query);
  if (terms.length === 0) return '';
  const meaningful = terms.filter(
    (t) => !(terms.length > 1 && (t.length < 2 || RELAXED_STOPWORDS.has(t.toLowerCase()))),
  );
  const selected = meaningful.length > 0 ? meaningful : terms;
  return selected.map((t) => `"${t}"*`).join(' OR ');
}

/** Exact FTS search (implicit AND, byte-compatible with prior behaviour). */
export function searchFts(
  db: Database.Database,
  query: string,
  limit = 20,
  offset = 0,
  filters?: FtsFilters,
): FtsResult[] {
  const escaped = escapeFtsQuery(query);
  if (!escaped) return [];
  return runFtsMatch(db, escaped, limit, offset, filters, query);
}

/**
 * Exact AND FTS5 search; when it matches zero rows at offset 0, retry with the
 * relaxed OR/prefix expression from `relaxedFtsQuery`. Exact-hit queries and
 * their ordering are untouched.
 */
export function searchFtsWithFallback(
  db: Database.Database,
  query: string,
  limit = 20,
  offset = 0,
  filters?: FtsFilters,
): FtsSearchOutcome {
  const escaped = escapeFtsQuery(query);
  if (!escaped) return { results: [], relaxed: false };

  const exact = runFtsMatch(db, escaped, limit, offset, filters, query);
  if (exact.length > 0 || offset > 0) return { results: exact, relaxed: false };

  const relaxedQuery = relaxedFtsQuery(query);
  if (!relaxedQuery || relaxedQuery === escaped) return { results: [], relaxed: false };
  const relaxed = runFtsMatch(db, relaxedQuery, limit, 0, filters, query);
  return relaxed.length > 0
    ? { results: relaxed, relaxed: true, relaxedQuery }
    : { results: [], relaxed: false };
}

function runFtsMatch(
  db: Database.Database,
  matchExpr: string,
  limit: number,
  offset: number,
  filters: FtsFilters | undefined,
  query: string,
): FtsResult[] {
  const conditions: string[] = ['symbols_fts MATCH ?'];
  const params: unknown[] = [matchExpr];

  // Push filters into SQL to avoid fetching excess rows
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

  // Default-exclusion guard: drop markdown headings/tags from generic
  // code-symbol searches. Bypass when the caller explicitly asked for a
  // markdown kind, language='markdown', or a markdown-restricted file_pattern.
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

  // Same shape as the markdown guard above: a default exclusion the caller can
  // bypass by asking for the thing by name.
  if (filters?.excludeModuleBodies && !queryWantsModuleBodies(query)) {
    conditions.push("s.name NOT GLOB '__module__*'");
  }

  const needsFileJoin = filters?.language || filters?.filePattern;
  const fileJoin = needsFileJoin ? 'JOIN files f ON f.id = s.file_id' : '';

  // FTS5 columns: name, fqn, signature, summary
  // Weights: name 10x, fqn 5x, signature 3x, summary 1x
  // bm25() returns negative scores (lower = better match)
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
    LIMIT ? OFFSET ?
  `;

  params.push(limit, offset);
  return db.prepare(sql).all(...params) as FtsResult[];
}

/**
 * Convert a `file_pattern` filter into a SQL LIKE pattern. Glob wildcards
 * (`*`, `?`) map to their LIKE equivalents (`%`, `_`); a pattern with no
 * wildcards keeps the pre-existing substring-match behavior so plain
 * filenames like `tool-filter.ts` still match anywhere in the path.
 */
export function filePatternToLike(pattern: string): string {
  if (!/[*?]/.test(pattern)) return `%${pattern}%`;
  return pattern.replace(/\*/g, '%').replace(/\?/g, '_');
}

export function escapeFtsQuery(query: string): string {
  // Remove special FTS5 characters, then strip boolean keywords that survive as whole words
  const terms = ftsQueryTerms(query);
  if (terms.length === 0) return '';

  // Wrap each term in quotes for exact phrase matching (implicit AND)
  return terms.map((t) => `"${t}"`).join(' ');
}
