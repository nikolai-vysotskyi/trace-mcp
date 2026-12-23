/**
 * Query intent analysis + expansion for lexical fallback retrieval.
 *
 * ## Why this exists
 *
 * `searchFts` builds an implicit-AND FTS5 query from every whitespace token:
 * `where does auth fail` becomes `"where" "does" "auth" "fail"`, which can
 * never match a row that does not literally contain all four words. FTS5's
 * default `unicode61` tokenizer also keeps camelCase identifiers (`AuthService`)
 * as one token while splitting snake_case (`auth_service`) into `auth` +
 * `service`.
 *
 * That combination makes two common query shapes return zero rows:
 *   - natural-language phrases ("where does auth fail")
 *   - partial camelCase identifiers ("auth service" against `AuthService`)
 *
 * This module turns a raw query into content terms and FTS5 prefix-match
 * expressions so a retriever can *fall back* to recall-oriented per-term
 * probes when the exact phrase query finds nothing. It is pure string logic
 * — no DB, no AI, no global state — so every retriever can use it and tests
 * stay deterministic.
 *
 * The exact-phrase path in `searchFts` is never changed: fallback queries are
 * only consulted on a zero-row primary result, keeping existing rankings and
 * negative-evidence behaviour byte-identical.
 */

/** Common English/filler words that carry no symbol-search signal. */
const STOPWORDS = new Set([
  'a',
  'an',
  'and',
  'are',
  'as',
  'at',
  'be',
  'been',
  'being',
  'but',
  'by',
  'can',
  'could',
  'did',
  'do',
  'does',
  'doing',
  'for',
  'from',
  'had',
  'has',
  'have',
  'having',
  'he',
  'her',
  'here',
  'him',
  'his',
  'how',
  'i',
  'if',
  'in',
  'into',
  'is',
  'it',
  'its',
  'just',
  'me',
  'might',
  'must',
  'my',
  'no',
  'not',
  'of',
  'on',
  'only',
  'or',
  'our',
  'out',
  'over',
  'shall',
  'she',
  'should',
  'so',
  'some',
  'than',
  'that',
  'the',
  'their',
  'them',
  'then',
  'there',
  'these',
  'they',
  'this',
  'those',
  'to',
  'too',
  'up',
  'very',
  'was',
  'we',
  'were',
  'what',
  'when',
  'where',
  'which',
  'while',
  'who',
  'whom',
  'whose',
  'why',
  'will',
  'with',
  'would',
  'you',
  'your',
]);

/**
 * Query-shaping words that are dropped only when a more specific content term
 * remains. Kept separately from STOPWORDS so a bare query like `function` or
 * `class` still searches for that token.
 */
const FILLER_TERMS = new Set([
  'please',
  'find',
  'show',
  'locate',
  'code',
  'source',
  'file',
  'files',
  'symbol',
  'symbols',
  'class',
  'classes',
  'function',
  'functions',
  'method',
  'methods',
  'implementation',
  'implementations',
]);

/**
 * Conservative abbreviation/short-form expansions. Prefix matching already
 * covers most truncations (`config` → `configuration`); this map only handles
 * stems that are not prefixes of each other (`db` → `database`).
 */
const TERM_SYNONYMS: Record<string, string[]> = {
  db: ['database'],
  dbms: ['database'],
  cfg: ['config'],
  env: ['environment'],
  err: ['error'],
  fn: ['function'],
  func: ['function'],
  impl: ['implementation'],
  msg: ['message'],
  pkg: ['package'],
  repo: ['repository'],
  req: ['request'],
  res: ['response'],
  svc: ['service'],
  ctrl: ['controller'],
  util: ['utility'],
  utils: ['utility'],
  ctx: ['context'],
  deps: ['dependencies'],
  props: ['properties'],
  attrs: ['attributes'],
  params: ['parameters'],
  args: ['arguments'],
  doc: ['documentation'],
  docs: ['documentation'],
  authn: ['authentication'],
  authz: ['authorization'],
  init: ['initialize'],
  del: ['delete'],
  rm: ['remove'],
};

export type QueryShape = 'empty' | 'identifier' | 'path' | 'phrase';

export interface QueryIntent {
  /** Original query, trimmed. */
  raw: string;
  /** Lowercased, whitespace-collapsed form. */
  normalized: string;
  /** Coarse surface shape used for routing/telemetry. */
  shape: QueryShape;
  /** Whitespace tokens after stripping surrounding punctuation. */
  rawTerms: string[];
  /** Content terms after stopword/filler removal (or rawTerms if all were filler/stopwords). */
  terms: string[];
  /** Terms removed as stopwords/fillers. */
  removed: string[];
  /** Terms that look like code identifiers (camel/snake/kebab/dotted/path). */
  identifiers: string[];
  /** True when the query reads like a phrase/question rather than a lookup. */
  isNaturalLanguage: boolean;
  /** True when the query is a single identifier/path-shaped lookup. */
  isSymbolLookup: boolean;
}

export type ExpansionTermKind = 'identifier' | 'term' | 'segment' | 'synonym';

export interface ExpansionQuery {
  /** Term to run a prefix probe for. */
  term: string;
  /** Relative weight in [0,1] used when fusing per-term result lists. */
  weight: number;
  kind: ExpansionTermKind;
}

/** Hard cap on fallback probes per query so a miss costs a bounded number of FTS calls. */
export const MAX_EXPANSION_TERMS = 6;

const IDENTIFIER_RE = /^[A-Za-z_$][\w$.:/#\\-]*$/;
const CAMEL_OR_SEPARATED_RE = /[a-z][A-Z]|[_\-./:#\\$]/;

/** Tokens that are just punctuation around a word (quotes, brackets, commas). */
function stripEdgePunctuation(token: string): string {
  return token.replace(/^[^\p{L}\p{N}_$]+/u, '').replace(/[^\p{L}\p{N}_$]+$/u, '');
}

/** Split a query into whitespace-delimited tokens, trimming surrounding punctuation. */
export function tokenizeQuery(text: string): string[] {
  if (!text) return [];
  return text
    .trim()
    .split(/\s+/)
    .map(stripEdgePunctuation)
    .filter((t) => t.length > 0);
}

function isIdentifierToken(token: string): boolean {
  if (!IDENTIFIER_RE.test(token)) return false;
  if (CAMEL_OR_SEPARATED_RE.test(token)) return true;
  // Plain single words still count as identifier-shaped when they are not
  // stopwords and are not all-lowercase English filler.
  return /^[A-Z]/.test(token) || /^[a-z][a-zA-Z0-9]*$/.test(token);
}

function looksLikePath(token: string): boolean {
  if (!token || /\s/.test(token)) return false;
  if (token.includes('/') || token.includes('\\')) return true;
  if (token.includes('::') && token.split(':').length >= 3) return true;
  // Known source/doc extension check is intentionally local and conservative:
  // dotted identifiers like `User.profile` are NOT paths.
  return /\.(?:ts|tsx|js|jsx|mjs|cjs|py|php|rb|go|rs|java|kt|kts|cs|c|cc|cpp|h|hpp|vue|svelte|astro|json|jsonc|ya?ml|toml|md|mdx|sql|html|css|scss|sh|bash|zsh|lua|dart|swift|scala|ex|exs|erl|hs|tf|proto|graphql|gql|xml|ini|cfg|env|lock)$/i.test(
    token,
  );
}

function splitIdentifierParts(token: string): string[] {
  return token
    .replace(/([a-z0-9])([A-Z])/g, '$1 $2')
    .split(/[^\p{L}\p{N}]+/u)
    .filter((part) => part.length >= 2);
}

/**
 * Analyze a raw query's surface intent. Deterministic and cheap — safe to call
 * on every retrieval hit path.
 */
export function analyzeQueryIntent(query: string): QueryIntent {
  const raw = (query ?? '').trim();
  const normalized = raw.replace(/\s+/g, ' ').toLowerCase();
  if (!raw) {
    return {
      raw: '',
      normalized: '',
      shape: 'empty',
      rawTerms: [],
      terms: [],
      removed: [],
      identifiers: [],
      isNaturalLanguage: false,
      isSymbolLookup: false,
    };
  }

  const rawTerms = tokenizeQuery(raw);
  const identifiers = rawTerms.filter(isIdentifierToken);
  const removed: string[] = [];
  const content: string[] = [];
  for (const token of rawTerms) {
    const lower = token.toLowerCase();
    if (STOPWORDS.has(lower)) {
      removed.push(token);
      continue;
    }
    if (FILLER_TERMS.has(lower)) {
      removed.push(token);
      continue;
    }
    content.push(token);
  }
  // A query made only of stopwords/fillers (e.g. "function") keeps its raw
  // tokens as content so it still searches for something.
  const terms = content.length > 0 ? content : rawTerms;

  const isSingleToken = rawTerms.length === 1;
  let shape: QueryShape;
  if (looksLikePath(raw) && isSingleToken) {
    shape = 'path';
  } else if (isSingleToken && identifiers.length === 1 && !/\s/.test(raw)) {
    shape = 'identifier';
  } else {
    shape = 'phrase';
  }

  return {
    raw,
    normalized,
    shape,
    rawTerms,
    terms,
    removed,
    identifiers,
    isNaturalLanguage: shape === 'phrase',
    isSymbolLookup: shape === 'identifier' || shape === 'path',
  };
}

function termWeight(term: string, kind: ExpansionTermKind): number {
  if (kind === 'synonym') return 0.5;
  if (kind === 'segment') return 0.65;
  if (CAMEL_OR_SEPARATED_RE.test(term) && term.length >= 4) return 1.0;
  if (STOPWORDS.has(term.toLowerCase())) return 0.15;
  if (term.length >= 5) return 0.85;
  if (term.length >= 3) return 0.7;
  return 0.45;
}

/**
 * Plan recall-oriented fallback probes for a query that returned zero exact
 * hits. Returns ordered, de-duplicated terms (content identifiers first, then
 * plain terms, then split segments and synonyms), capped at `maxTerms`.
 */
export function planExpansionQueries(
  query: string,
  maxTerms: number = MAX_EXPANSION_TERMS,
): ExpansionQuery[] {
  const intent = analyzeQueryIntent(query);
  if (intent.shape === 'empty' || maxTerms <= 0) return [];

  const planned: ExpansionQuery[] = [];
  const seen = new Set<string>();
  const add = (rawTerm: string, kind: ExpansionTermKind, weight?: number): void => {
    const cleaned = stripEdgePunctuation(rawTerm);
    if (!cleaned) return;
    const lower = cleaned.toLowerCase();
    if (seen.has(lower)) return;
    // Single-character probes are too noisy in FTS prefix matching.
    if (cleaned.length < 2) return;
    seen.add(lower);
    planned.push({ term: cleaned, kind, weight: weight ?? termWeight(cleaned, kind) });
  };

  // 1. Whole content terms — identifiers and longer words carry the most signal.
  for (const term of intent.terms) {
    if (STOPWORDS.has(term.toLowerCase())) continue;
    add(term, isIdentifierToken(term) ? 'identifier' : 'term');
  }

  // 2. Delimiter-separated fragments (paths, FQNs, snake/kebab identifiers).
  //    CamelCase stays whole because prefix matching already bridges its
  //    partial forms; splitting it would only spend probe budget on generic
  //    words like `get`.
  for (const term of intent.terms) {
    if (!/[_\-./:#\\$]/.test(term)) continue;
    for (const part of splitIdentifierParts(term)) {
      if (STOPWORDS.has(part.toLowerCase()) || FILLER_TERMS.has(part.toLowerCase())) continue;
      add(part, 'segment');
    }
  }

  // 3. Conservative synonym expansion for short forms.
  for (const term of intent.terms) {
    const lower = term.toLowerCase();
    const synonyms = TERM_SYNONYMS[lower];
    if (!synonyms) continue;
    for (const synonym of synonyms) add(synonym, 'synonym');
  }

  return planned.sort((a, b) => b.weight - a.weight).slice(0, maxTerms);
}

/**
 * Build a safe FTS5 prefix-match expression for one expansion term.
 *
 * `AuthService` → `"AuthService"*`; `get_user_id` → `"get"* "user"* "id"*`
 * (each segment prefix-matched, joined by FTS5's implicit AND). Only letters,
 * digits and quotes reach the expression, so untrusted query text cannot
 * inject FTS syntax.
 */
export function prefixMatchExpression(term: string): string | null {
  const segments = term.split(/[^\p{L}\p{N}]+/u).filter((segment) => segment.length > 0);
  if (segments.length === 0) return null;
  return segments.map((segment) => `"${segment.replace(/"/g, '""')}"*`).join(' ');
}
