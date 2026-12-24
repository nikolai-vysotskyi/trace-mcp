/**
 * get_task_context — Graph-Aware Context Engine.
 *
 * Given a natural language task description + token budget, returns the optimal
 * subgraph of code context. Adapts strategy based on intent (bugfix, new feature,
 * refactor, understand) and traces execution paths through the dependency graph.
 *
 * Pipeline: Intent Classify → Dual Seeding (FTS+Vector) → Multi-Hop Graph Walk
 *           → Test Coverage → Scoring → Structured Assembly
 */
import path from 'node:path';
import type { EmbeddingService, VectorStore } from '../../ai/interfaces.js';
import { hybridSearch } from '../../ai/search.js';
import type { FileRow, Store, SymbolRow } from '../../db/store.js';
import type { ContextItem } from '../../scoring/assembly.js';
import { computeRecency, getTypeBonus, hybridScore } from '../../scoring/hybrid.js';
import { computePageRank } from '../../scoring/pagerank.js';
import { assembleStructuredContext } from '../../scoring/structured-assembly.js';
import { readByteRange } from '../../utils/source-reader.js';
import { estimateTokens } from '../../utils/token-counter.js';
import { tokenizeDescription } from './context.js';

// ═══════════════════════════════════════════════════════════════════
// TYPES
// ═══════════════════════════════════════════════════════════════════

type TaskIntent = 'bugfix' | 'new_feature' | 'refactor' | 'understand';
type FocusMode = 'minimal' | 'broad' | 'deep';

interface TaskContextOptions {
  task: string;
  tokenBudget?: number;
  focus?: FocusMode;
  includeTests?: boolean;
}

interface TaskContextResult {
  task: string;
  intent: TaskIntent;
  sections: {
    primary: TaskContextItem[];
    dependencies: TaskContextItem[];
    callers: TaskContextItem[];
    tests: TaskContextItem[];
    types: TaskContextItem[];
  };
  totalTokens: number;
  truncated: boolean;
  seedCount: number;
  graphNodesExplored: number;
}

interface TaskContextItem {
  symbolId: string;
  name: string;
  kind: string;
  fqn: string | null;
  filePath: string;
  score: number;
  detail: 'full' | 'no_source' | 'signature_only';
  content: string;
  tokens: number;
}

interface SeedEntry {
  symbolId: number;
  symbolIdStr: string;
  name: string;
  kind: string;
  fqn: string | null;
  fileId: number;
  score: number;
}

/** Minimum seed count before the top-level overview supplement kicks in. */
const OVERVIEW_MIN_SEEDS = 5;
/** Relevance for overview seeds; kept below normalized FTS scores. */
const OVERVIEW_SEED_SCORE = 0.35;
/**
 * Per-item body ceiling. A task-context pack is a starting map, not a
 * full-file dump: one central model (`User` on the Laravel benchmark repo is
 * ~3,000 tokens) otherwise eats the whole budget and turns an 8k-token request
 * into a ~27 KB payload. Longer bodies keep a line-aligned prefix and say how
 * much was cut, so the caller knows to `get_symbol` for the rest.
 */
const MAX_ITEM_BODY_TOKENS = 400;

/**
 * Truncate a symbol body to `maxTokens`, keeping whole lines where possible.
 * Bodies under the ceiling are returned unchanged.
 */
function capBodyTokens(source: string, maxTokens: number): string {
  const totalTokens = estimateTokens(source);
  if (totalTokens <= maxTokens) return source;
  const marker = `\n[body truncated — ${totalTokens} tokens total; use get_symbol for the full body]`;
  const markerTokens = estimateTokens(marker);
  let cut = Math.max(0, Math.floor(((maxTokens - markerTokens) / 1.15) * 4));
  const lastNewline = source.lastIndexOf('\n', cut);
  if (lastNewline > cut / 2) cut = lastNewline;
  while (cut > 0 && estimateTokens(source.slice(0, cut)) + markerTokens > maxTokens) cut -= 8;
  return `${source.slice(0, cut)}${marker}`;
}
/**
 * Natural-language query tokens too generic to identify a symbol on their own
 * (HTTP verbs, framework/language names, generic code nouns). Matching `api`
 * or `laravel` against a Laravel repo returns `__external__` framework
 * classes and random `*Api*` properties instead of anything task-related.
 */
const WEAK_QUERY_TOKENS = new Set([
  'api',
  'app',
  'application',
  'backend',
  'check',
  'class',
  'classes',
  'client',
  'code',
  'codebase',
  'create',
  'css',
  'data',
  'database',
  'db',
  'delete',
  'endpoint',
  'endpoints',
  'field',
  'fields',
  'file',
  'files',
  'fix',
  'frontend',
  'function',
  'functions',
  'get',
  'head',
  'html',
  'http',
  'https',
  'item',
  'items',
  'javascript',
  'json',
  'laravel',
  'list',
  'method',
  'methods',
  'module',
  'modules',
  'node',
  'options',
  'patch',
  'php',
  'post',
  'project',
  'put',
  'react',
  'repo',
  'repository',
  'request',
  'response',
  'server',
  'spec',
  'specs',
  'sql',
  'support',
  'symfony',
  'test',
  'tests',
  'type',
  'types',
  'typescript',
  'unit',
  'update',
  'url',
  'uri',
  'value',
  'values',
  'vue',
  'xml',
  'yaml',
]);
const OVERVIEW_SKIPPED_LANGUAGES = new Set([
  'markdown',
  'json',
  'yaml',
  'toml',
  'xml',
  'html',
  'css',
  'csv',
  'text',
  'ini',
]);

/** Seed relevance for entities the task explicitly names (above FTS/overview). */
const HINT_ROUTE_SCORE = 1.0;
const HINT_ROUTE_CLASS_SCORE = 0.85;
const HINT_FILE_SCORE = 0.95;
const HINT_IDENTIFIER_SCORE = 0.9;
/** Normalized FTS seed range; keeps fuzzy matches below explicit entities. */
const FTS_SEED_MIN_SCORE = 0.4;
const FTS_SEED_MAX_SCORE = 0.75;
const FTS_CANDIDATE_MULTIPLIER = 12;
const FTS_DF_CAP = 500;
const TEST_DIR_SEGMENTS = new Set(['test', 'tests', '__tests__', 'spec', 'specs', 'testing']);

const FILE_PATH_HINT_RE =
  /[A-Za-z0-9_.\\/-]+\.(?:php|phtml|tsx|ts|jsx|js|mjs|cjs|py|rb|go|rs|java|kt|kts|swift|cs|vue|svelte|markdown|md|json|ya?ml|sql|sh|html|css)\b/gi;
const ROUTE_METHOD_HINT_RE =
  /\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\s+(\/[A-Za-z0-9_\-/{}.:]+)/gi;
const ROUTE_PATH_HINT_RE = /(?:^|[\s(«"'`,;:=])(\/[A-Za-z0-9_-]+(?:\/[A-Za-z0-9_{}:.\-]+)+)/g;
const IDENTIFIER_HINT_RE =
  /\b(?:[A-Za-z_][A-Za-z0-9_]*::[A-Za-z_][A-Za-z0-9_]*|[a-z][a-z0-9]*(?:_[a-z0-9]+)+|[a-z][a-z0-9]*[A-Z][A-Za-z0-9]*|(?:[A-Z][a-z0-9]+){2,})\b/g;

function isExternalPath(filePath: string): boolean {
  return filePath.startsWith('__external__/') || filePath.includes('/__external__/');
}

function isSyntheticModuleWrapperName(name: string): boolean {
  return name.startsWith('__module__') || name === '<module>';
}

export function isTestFilePath(filePath: string): boolean {
  const segments = filePath.toLowerCase().split('/');
  const base = segments[segments.length - 1] ?? '';
  if (segments.slice(0, -1).some((segment) => TEST_DIR_SEGMENTS.has(segment))) return true;
  return (
    base.includes('.test.') ||
    base.includes('.spec.') ||
    base.includes('_test.') ||
    base.startsWith('test_')
  );
}

function compareStrings(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function roundTo(value: number, factor: number): number {
  return Math.round(value * factor) / factor;
}

function searchTokens(text: string): string[] {
  return text
    .toLowerCase()
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean);
}

function normalizeFileHint(raw: string): string {
  return raw.replace(/\\/g, '/').replace(/^\.?\//, '');
}

function normalizeRoutePath(raw: string): string {
  let out = raw.trim();
  const query = out.indexOf('?');
  if (query >= 0) out = out.slice(0, query);
  const hash = out.indexOf('#');
  if (hash >= 0) out = out.slice(0, hash);
  out = out.replace(/\\/g, '/').replace(/\/+/g, '/');
  if (!out.startsWith('/')) out = `/${out}`;
  if (out.length > 1) out = out.replace(/\/+$/, '');
  return out.toLowerCase();
}

export interface RouteHint {
  method: string | null;
  path: string;
}

export interface ExtractedHints {
  filePaths: string[];
  routes: RouteHint[];
  identifiers: Array<{ text: string; tokens: string[] }>;
  spanTokens: Set<string>;
}

export function extractTaskHints(task: string): ExtractedHints {
  const filePaths: string[] = [];
  const routes: RouteHint[] = [];
  const identifiers: Array<{ text: string; tokens: string[] }> = [];
  const spanTokens = new Set<string>();
  const addTokens = (text: string): void => {
    for (const token of tokenizeDescription(text)) spanTokens.add(token);
  };

  let masked = task;
  masked = masked.replace(FILE_PATH_HINT_RE, (match: string) => {
    const normalized = normalizeFileHint(match);
    if (!filePaths.includes(normalized)) filePaths.push(normalized);
    addTokens(match);
    return ' '.repeat(match.length);
  });
  masked = masked.replace(ROUTE_METHOD_HINT_RE, (match: string, routePath: string) => {
    const method = match.trim().split(/\s+/)[0]?.toUpperCase() ?? null;
    const normalized = normalizeRoutePath(routePath);
    if (!routes.some((r) => r.method === method && r.path === normalized)) {
      routes.push({ method, path: normalized });
    }
    addTokens(match);
    return ' '.repeat(match.length);
  });
  masked = masked.replace(ROUTE_PATH_HINT_RE, (match: string, routePath: string) => {
    const normalized = normalizeRoutePath(routePath);
    if (!routes.some((r) => r.method === null && r.path === normalized)) {
      routes.push({ method: null, path: normalized });
    }
    addTokens(routePath);
    return ' '.repeat(match.length);
  });
  masked = masked.replace(IDENTIFIER_HINT_RE, (match: string) => {
    if (!identifiers.some((i) => i.text === match)) {
      identifiers.push({ text: match, tokens: tokenizeDescription(match) });
    }
    return ' '.repeat(match.length);
  });

  return { filePaths, routes, identifiers, spanTokens };
}

function overviewKindPriority(kind: string): number {
  switch (kind) {
    case 'class':
      return 0;
    case 'interface':
    case 'trait':
      return 1;
    case 'enum':
      return 2;
    case 'function':
      return 3;
    case 'type':
      return 4;
    case 'constant':
      return 5;
    case 'variable':
      return 6;
    default:
      return 7;
  }
}

/**
 * Top-level definitions (classes, functions, constants) from code files as a
 * repo-overview fallback when a task matches few or no symbols in FTS —
 * e.g. non-English task text or concepts that are not named verbatim in code.
 */
function overviewSeeds(store: Store, limit: number): SeedEntry[] {
  if (limit <= 0) return [];
  const rows = store.db
    .prepare(`
      SELECT s.id AS symbolId, s.symbol_id AS symbolIdStr, s.name, s.kind, s.fqn,
             s.file_id AS fileId, f.path AS filePath, COALESCE(f.language, '') AS language,
             COALESCE(f.gitignored, 0) AS gitignored, COALESCE(s.line_start, 0) AS lineStart,
             (SELECT COUNT(*)
                FROM edges e
                JOIN nodes n2 ON n2.id = e.target_node_id
               WHERE n2.node_type = 'symbol' AND n2.ref_id = s.id) AS indeg
      FROM symbols s
      JOIN files f ON f.id = s.file_id
      JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id
      WHERE s.parent_id IS NULL AND s.symbol_id NOT LIKE '%::%::%'
      ORDER BY f.path, s.line_start, s.id
    `)
    .all() as Array<{
    symbolId: number;
    symbolIdStr: string;
    name: string;
    kind: string;
    fqn: string | null;
    fileId: number;
    filePath: string;
    language: string;
    gitignored: number;
    lineStart: number;
    indeg: number;
  }>;
  // Rank by graph centrality (incoming edges) rather than alphabetically: on a
  // real repo the first alphabetical classes are console commands nobody
  // looks for, while the most-referenced models/controllers make a useful
  // overview for tasks that match no symbol (e.g. non-English task text).
  const candidates = rows
    .filter(
      (r) =>
        r.gitignored === 0 &&
        !isSyntheticModuleWrapperName(r.name) &&
        !isExternalPath(r.filePath) &&
        !isTestFilePath(r.filePath) &&
        !OVERVIEW_SKIPPED_LANGUAGES.has(r.language.toLowerCase()),
    )
    .sort(
      (a, b) =>
        b.indeg - a.indeg ||
        overviewKindPriority(a.kind) - overviewKindPriority(b.kind) ||
        compareStrings(a.filePath, b.filePath) ||
        a.lineStart - b.lineStart ||
        a.symbolId - b.symbolId,
    );
  return candidates.slice(0, limit).map((r, index) => ({
    symbolId: r.symbolId,
    symbolIdStr: r.symbolIdStr,
    name: r.name,
    kind: r.kind,
    fqn: r.fqn,
    fileId: r.fileId,
    score: roundTo(OVERVIEW_SEED_SCORE * (1 - 0.08 * index), 10000),
  }));
}

// ═══════════════════════════════════════════════════════════════════
// ENTITY HINTS — user-named files, routes and identifiers
// ═══════════════════════════════════════════════════════════════════

interface HintResolution {
  seeds: SeedEntry[];
  removedTokens: Set<string>;
}

function routePathVariants(raw: string): string[] {
  const base = normalizeRoutePath(raw);
  const variants = new Set<string>([base]);
  if (base.startsWith('/api/')) variants.add(base.slice(4));
  return [...variants];
}

function routePathMatches(routePath: string, candidate: string): boolean {
  if (routePath === candidate) return true;
  const a = routePath.split('/').filter(Boolean);
  const b = candidate.split('/').filter(Boolean);
  if (a.length !== b.length) return false;
  return a.every(
    (segment, index) =>
      segment.startsWith('{') || segment.startsWith(':') || segment === '*' || segment === b[index],
  );
}

function resolveTaskHints(store: Store, task: string, hints: ExtractedHints): HintResolution {
  const scores = new Map<number, number>();
  const add = (id: number, score: number): void => {
    if (score > (scores.get(id) ?? -1)) scores.set(id, score);
  };
  const removedTokens = new Set<string>(hints.spanTokens);
  const routes = store.getAllRoutes();

  const addControllerSymbol = (id: number, score: number): void => {
    const row = store.db
      .prepare(`
        SELECT s.id AS id, s.parent_id AS parentId
        FROM symbols s JOIN files f ON f.id = s.file_id
        WHERE s.id = ? AND instr(f.path, '__external__') = 0
        LIMIT 1
      `)
      .get(id) as { id: number; parentId: number | null } | undefined;
    if (!row) return;
    add(row.id, score);
    if (row.parentId != null) add(row.parentId, HINT_ROUTE_CLASS_SCORE);
  };

  const resolveControllerRef = (ref: string): void => {
    const trimmed = ref.trim();
    if (!trimmed) return;
    const sep = trimmed.indexOf('::');
    const classRef = sep >= 0 ? trimmed.slice(0, sep) : trimmed;
    const methodName = sep >= 0 ? trimmed.slice(sep + 2) : '';
    const fullFqn = methodName ? `${classRef}::${methodName}` : classRef;
    const fullRow = store.db
      .prepare(`
        SELECT s.id AS id, s.parent_id AS parentId
        FROM symbols s JOIN files f ON f.id = s.file_id
        WHERE lower(s.fqn) = lower(?) AND instr(f.path, '__external__') = 0
        ORDER BY s.id LIMIT 1
      `)
      .get(fullFqn) as { id: number; parentId: number | null } | undefined;
    if (fullRow) {
      add(fullRow.id, HINT_ROUTE_SCORE);
      if (fullRow.parentId != null) add(fullRow.parentId, HINT_ROUTE_CLASS_SCORE);
      return;
    }
    const shortName = classRef.split(/[\\/]/).filter(Boolean).pop() ?? classRef;
    const classRow = store.db
      .prepare(`
        SELECT s.id AS id
        FROM symbols s JOIN files f ON f.id = s.file_id
        WHERE (lower(s.fqn) = lower(?) OR lower(s.name) = lower(?))
          AND s.kind IN ('class', 'interface', 'trait', 'enum')
          AND instr(f.path, '__external__') = 0
        ORDER BY s.id LIMIT 1
      `)
      .get(classRef, shortName) as { id: number } | undefined;
    if (!classRow) return;
    add(classRow.id, methodName ? HINT_ROUTE_CLASS_SCORE : HINT_ROUTE_SCORE);
    if (methodName) {
      const methodRow = store.db
        .prepare(`
          SELECT s.id AS id FROM symbols s
          WHERE s.parent_id = ? AND lower(s.name) = lower(?)
          ORDER BY s.id LIMIT 1
        `)
        .get(classRow.id, methodName) as { id: number } | undefined;
      if (methodRow) add(methodRow.id, HINT_ROUTE_SCORE);
    }
  };

  // 1. Named source/test files → their top-level definitions.
  for (const hint of hints.filePaths) {
    const rows = store.db
      .prepare(`
        SELECT s.id AS id
        FROM symbols s JOIN files f ON f.id = s.file_id
        WHERE (lower(f.path) = lower(?) OR lower(f.path) LIKE '%/' || lower(?))
          AND instr(f.path, '__external__') = 0
          AND s.name NOT LIKE '__module__%'
          AND s.kind IN ('class', 'interface', 'trait', 'enum', 'function', 'constant', 'type')
        ORDER BY COALESCE(s.line_start, 0), s.id
        LIMIT 3
      `)
      .all(hint, hint) as Array<{ id: number }>;
    for (const row of rows) add(row.id, HINT_FILE_SCORE);
  }

  // 2. HTTP routes → controller via routes table (controller_symbol_id or the
  // framework `controllerRef` stored in middleware JSON).
  for (const hint of hints.routes) {
    const variants = routePathVariants(hint.path);
    const matched = routes.filter((route) => {
      const routePath = normalizeRoutePath(route.uri);
      return variants.some((candidate) => routePathMatches(routePath, candidate));
    });
    let chosen = matched;
    if (hint.method) {
      const byMethod = matched.filter(
        (route) =>
          route.method.toUpperCase() === hint.method!.toUpperCase() ||
          route.method.toUpperCase() === 'ANY',
      );
      if (byMethod.length > 0) chosen = byMethod;
    }
    for (const route of chosen) {
      const rawController = (route as unknown as { controller_symbol_id: unknown })
        .controller_symbol_id;
      let ref: string | null = null;
      if (rawController !== null && rawController !== undefined) {
        const text = String(rawController).trim();
        if (/^\d+$/.test(text)) {
          addControllerSymbol(Number(text), HINT_ROUTE_SCORE);
          continue;
        }
        if (text) ref = text;
      }
      if (!ref && typeof route.middleware === 'string' && route.middleware.length > 0) {
        try {
          const parsed: unknown = JSON.parse(route.middleware);
          if (
            parsed !== null &&
            typeof parsed === 'object' &&
            !Array.isArray(parsed) &&
            typeof (parsed as { controllerRef?: unknown }).controllerRef === 'string'
          ) {
            ref = (parsed as { controllerRef: string }).controllerRef;
          }
        } catch {
          /* ignore malformed middleware JSON */
        }
      }
      if (ref) resolveControllerRef(ref);
    }
  }

  // 3. Code identifiers named in the task.
  for (const ident of hints.identifiers) {
    let resolved = false;
    if (ident.text.includes('::')) {
      const row = store.db
        .prepare(`
          SELECT s.id AS id
          FROM symbols s JOIN files f ON f.id = s.file_id
          WHERE lower(s.fqn) = lower(?) AND instr(f.path, '__external__') = 0
          ORDER BY s.id LIMIT 1
        `)
        .get(ident.text) as { id: number } | undefined;
      if (row) {
        add(row.id, HINT_IDENTIFIER_SCORE);
        resolved = true;
      }
    } else {
      const rows = store.db
        .prepare(`
          SELECT s.id AS id
          FROM symbols s JOIN files f ON f.id = s.file_id
          WHERE lower(s.name) = lower(?)
            AND instr(f.path, '__external__') = 0
            AND s.name NOT LIKE '__module__%'
          ORDER BY CASE s.kind
                     WHEN 'class' THEN 0 WHEN 'interface' THEN 1 WHEN 'trait' THEN 2
                     WHEN 'enum' THEN 3 WHEN 'function' THEN 4 WHEN 'method' THEN 5
                     ELSE 6 END, s.id
          LIMIT 3
        `)
        .all(ident.text) as Array<{ id: number }>;
      for (const row of rows) {
        add(row.id, HINT_IDENTIFIER_SCORE);
        resolved = true;
      }
    }
    if (resolved) {
      for (const token of ident.tokens) removedTokens.add(token);
    }
  }

  const dropWrappers = !task.includes('__module__') && !task.includes('<module>');
  const sorted = [...scores.entries()].sort((a, b) => b[1] - a[1] || a[0] - b[0]);
  const symbols = store.getSymbolsByIds(sorted.map(([id]) => id));
  const seeds: SeedEntry[] = [];
  for (const [id, score] of sorted) {
    const sym = symbols.get(id);
    if (!sym) continue;
    if (dropWrappers && isSyntheticModuleWrapperName(sym.name)) continue;
    seeds.push({
      symbolId: sym.id,
      symbolIdStr: sym.symbol_id,
      name: sym.name,
      kind: sym.kind,
      fqn: sym.fqn,
      fileId: sym.file_id,
      score,
    });
  }
  return { seeds, removedTokens };
}

// ═══════════════════════════════════════════════════════════════════
// FTS SEEDING — IDF-weighted prefix matches, external/test filtered
// ═══════════════════════════════════════════════════════════════════

interface FtsSeedCandidate {
  symbolId: number;
  symbolIdStr: string;
  name: string;
  kind: string;
  fqn: string | null;
  fileId: number;
  rawScore: number;
  matchCount: number;
}

function ftsSeeds(
  store: Store,
  tokens: string[],
  hintFileIds: Set<number>,
  hasHints: boolean,
  seedLimit: number,
  dropModuleWrappers: boolean,
): SeedEntry[] {
  if (tokens.length === 0 || seedLimit <= 0) return [];
  const escapeToken = (token: string): string => token.replace(/"/g, '""');
  const totalSymbols = (
    store.db.prepare('SELECT COUNT(*) AS c FROM symbols').get() as { c: number }
  ).c;
  const weighted: Array<{ token: string; idf: number }> = [];
  const dfStatement = store.db.prepare(
    'SELECT COUNT(*) AS c FROM (SELECT 1 FROM symbols_fts WHERE symbols_fts MATCH ? LIMIT ?)',
  );
  for (const token of tokens) {
    const query = `"${escapeToken(token)}"*`;
    const row = dfStatement.get(query, FTS_DF_CAP) as { c: number } | undefined;
    const df = row?.c ?? 0;
    if (df <= 0) continue;
    const idf = roundTo(Math.log(1 + totalSymbols / (1 + df)), 10000);
    weighted.push({ token, idf });
  }
  if (weighted.length === 0) return [];
  const ftsQuery = weighted.map((w) => `"${escapeToken(w.token)}"*`).join(' OR ');
  const rows = store.db
    .prepare(`
      SELECT s.id AS symbolId, s.symbol_id AS symbolIdStr, s.name AS name, s.kind AS kind,
             s.fqn AS fqn, s.file_id AS fileId, COALESCE(s.signature, '') AS signature,
             COALESCE(s.summary, '') AS summary, f.path AS filePath,
             COALESCE(f.language, '') AS language, COALESCE(f.gitignored, 0) AS gitignored
      FROM symbols_fts fts
      JOIN symbols s ON s.id = fts.rowid
      JOIN files f ON f.id = s.file_id
      WHERE symbols_fts MATCH ?
      ORDER BY rank
      LIMIT ?
    `)
    .all(ftsQuery, seedLimit * FTS_CANDIDATE_MULTIPLIER) as Array<{
    symbolId: number;
    symbolIdStr: string;
    name: string;
    kind: string;
    fqn: string | null;
    fileId: number;
    signature: string;
    summary: string;
    filePath: string;
    language: string;
    gitignored: number;
  }>;
  const nonTest: FtsSeedCandidate[] = [];
  const testCandidates: FtsSeedCandidate[] = [];
  for (const row of rows) {
    if (dropModuleWrappers && isSyntheticModuleWrapperName(row.name)) continue;
    if (row.gitignored !== 0) continue;
    if (isExternalPath(row.filePath)) continue;
    if (OVERVIEW_SKIPPED_LANGUAGES.has(row.language.toLowerCase())) continue;
    const hay = searchTokens(`${row.name} ${row.fqn ?? ''} ${row.signature} ${row.summary}`);
    let rawScore = 0;
    let matchCount = 0;
    for (const w of weighted) {
      if (hay.some((candidate) => candidate.startsWith(w.token))) {
        rawScore += w.idf;
        matchCount++;
      }
    }
    if (matchCount === 0) continue;
    const candidate: FtsSeedCandidate = {
      symbolId: row.symbolId,
      symbolIdStr: row.symbolIdStr,
      name: row.name,
      kind: row.kind,
      fqn: row.fqn,
      fileId: row.fileId,
      rawScore: roundTo(rawScore, 1e6),
      matchCount,
    };
    if (isTestFilePath(row.filePath)) testCandidates.push(candidate);
    else nonTest.push(candidate);
  }

  let pool = nonTest;
  if (hasHints) {
    // With resolved entities in the task, a single fuzzy token is usually a
    // role value or an enum member ("admin", "subscription") that pulls in
    // unrelated services. Accept a lone token only inside a hinted file (e.g.
    // the method named next to its class); otherwise require 2+ distinct terms.
    pool = nonTest.filter((c) => c.matchCount >= 2 || hintFileIds.has(c.fileId));
  } else if (pool.length === 0 && testCandidates.length > 0) {
    // Test-only repos: keep recall by falling back to test symbols, down-ranked.
    pool = testCandidates.map((c) => ({ ...c, rawScore: roundTo(c.rawScore * 0.5, 1e6) }));
  }
  if (pool.length === 0) return [];
  const sorted = [...pool].sort((a, b) => b.rawScore - a.rawScore || a.symbolId - b.symbolId);
  const maxScore = sorted[0]!.rawScore || 1;
  return sorted.slice(0, seedLimit).map((c) => ({
    symbolId: c.symbolId,
    symbolIdStr: c.symbolIdStr,
    name: c.name,
    kind: c.kind,
    fqn: c.fqn,
    fileId: c.fileId,
    score: roundTo(
      FTS_SEED_MIN_SCORE + (FTS_SEED_MAX_SCORE - FTS_SEED_MIN_SCORE) * (c.rawScore / maxScore),
      10000,
    ),
  }));
}

// ═══════════════════════════════════════════════════════════════════
// INTENT CLASSIFICATION (heuristic, no LLM)
// ═══════════════════════════════════════════════════════════════════

const INTENT_PATTERNS: [RegExp, TaskIntent][] = [
  [
    /\b(fix|bug|error|crash(?:es|ed|ing)?|broken|issue|fail(?:ing|s|ed)?|wrong|regression|debug|patch|hotfix)\b/i,
    'bugfix',
  ],
  [
    /\b(add|create|new|implement|build|introduce|feature|setup|integrate|wire|connect)\b/i,
    'new_feature',
  ],
  [
    /\b(refactor|extract|move|rename|split|merge|clean|simplify|reorganize|decouple|inline|consolidate)\b/i,
    'refactor',
  ],
];

export function classifyIntent(task: string): TaskIntent {
  for (const [pattern, intent] of INTENT_PATTERNS) {
    if (pattern.test(task)) return intent;
  }
  return 'understand';
}

// ═══════════════════════════════════════════════════════════════════
// INTENT CONFIGS
// ═══════════════════════════════════════════════════════════════════

interface IntentConfig {
  graphDepth: number;
  seedCount: Record<FocusMode, number>;
  budgetWeights: { primary: number; dependencies: number; callers: number; typeContext: number };
  /** Edge types to prioritize (if empty, all are followed) */
  priorityEdges: Set<string>;
}

const IMPORT_EDGES = [
  'esm_imports',
  'imports',
  'py_imports',
  'py_reexports',
  'go_imports',
  'java_imports',
  'ruby_requires',
];
const CALL_EDGES = ['calls', 'references', 'dispatches', 'renders', 'uses'];
const TEST_EDGES = ['test_covers'];
const TYPE_EDGES = ['extends', 'implements', 'type_references'];
const TYPE_EDGE_SET = new Set(TYPE_EDGES);

const INTENT_CONFIGS: Record<TaskIntent, IntentConfig> = {
  bugfix: {
    graphDepth: 3,
    seedCount: { minimal: 5, broad: 10, deep: 15 },
    budgetWeights: { primary: 0.25, dependencies: 0.2, callers: 0.25, typeContext: 0.1 },
    // remaining 0.20 for tests (handled separately)
    priorityEdges: new Set([...CALL_EDGES, ...IMPORT_EDGES, ...TEST_EDGES, ...TYPE_EDGES]),
  },
  new_feature: {
    graphDepth: 2,
    seedCount: { minimal: 5, broad: 15, deep: 20 },
    budgetWeights: { primary: 0.35, dependencies: 0.3, callers: 0.1, typeContext: 0.1 },
    priorityEdges: new Set([
      ...IMPORT_EDGES,
      ...TYPE_EDGES,
      ...CALL_EDGES,
      'routes_to',
      'middleware_applied',
    ]),
  },
  refactor: {
    graphDepth: 2,
    seedCount: { minimal: 5, broad: 10, deep: 15 },
    budgetWeights: { primary: 0.3, dependencies: 0.25, callers: 0.25, typeContext: 0.1 },
    priorityEdges: new Set([...IMPORT_EDGES, ...CALL_EDGES, ...TYPE_EDGES]),
  },
  understand: {
    graphDepth: 1,
    seedCount: { minimal: 5, broad: 15, deep: 20 },
    budgetWeights: { primary: 0.4, dependencies: 0.25, callers: 0.15, typeContext: 0.1 },
    priorityEdges: new Set([...IMPORT_EDGES, ...CALL_EDGES, ...TYPE_EDGES]),
  },
};

// Test budget is the remainder after other weights (always sums to ~0.20 for bugfix, ~0.15 for others)
function getTestBudgetRatio(cfg: IntentConfig): number {
  return Math.max(
    0,
    1 -
      cfg.budgetWeights.primary -
      cfg.budgetWeights.dependencies -
      cfg.budgetWeights.callers -
      cfg.budgetWeights.typeContext,
  );
}

// ═══════════════════════════════════════════════════════════════════
// MULTI-HOP GRAPH WALKER
// ═══════════════════════════════════════════════════════════════════

interface WalkedNode {
  depth: number;
  edgeType: string;
  direction: 'outgoing' | 'incoming';
}

function walkGraph(
  store: Store,
  seedNodeIds: number[],
  maxDepth: number,
  priorityEdges: Set<string>,
): Map<number, WalkedNode> {
  const visited = new Map<number, WalkedNode>();

  // Seeds are depth 0
  for (const id of seedNodeIds) {
    visited.set(id, { depth: 0, edgeType: 'seed', direction: 'outgoing' });
  }

  let frontier = new Set(seedNodeIds);

  for (let depth = 1; depth <= maxDepth; depth++) {
    if (frontier.size === 0) break;

    const frontierArr = [...frontier];
    const edges = store.getEdgesForNodesBatch(frontierArr);
    const nextFrontier = new Set<number>();

    for (const edge of edges) {
      // Filter by priority edges if specified
      if (priorityEdges.size > 0 && !priorityEdges.has(edge.edge_type_name)) continue;

      const pivotId = edge.pivot_node_id;
      const otherId = pivotId === edge.source_node_id ? edge.target_node_id : edge.source_node_id;
      const direction: 'outgoing' | 'incoming' =
        pivotId === edge.source_node_id ? 'outgoing' : 'incoming';

      // Type edges are directional: follow a class to its base/implemented
      // types, but do not fan out to every subclass/sibling when a shared base
      // (`Controller`, `TestCase`) is reached — on a large repo that pulls in
      // every controller and test class into the `types` section.
      if (direction === 'incoming' && TYPE_EDGE_SET.has(edge.edge_type_name)) continue;

      if (visited.has(otherId)) continue;

      visited.set(otherId, { depth, edgeType: edge.edge_type_name, direction });
      nextFrontier.add(otherId);
    }

    frontier = nextFrontier;
  }

  return visited;
}

// ═══════════════════════════════════════════════════════════════════
// MAIN PIPELINE
// ═══════════════════════════════════════════════════════════════════

export async function getTaskContext(
  store: Store,
  rootPath: string,
  opts: TaskContextOptions,
  ai?: { vectorStore: VectorStore | null; embeddingService: EmbeddingService | null } | null,
): Promise<TaskContextResult> {
  const task = opts.task;
  const tokenBudget = opts.tokenBudget ?? 8000;
  const focus: FocusMode = opts.focus ?? 'broad';
  const includeTests = opts.includeTests ?? true;

  const intent = classifyIntent(task);
  const cfg = INTENT_CONFIGS[intent];
  const seedLimit = cfg.seedCount[focus];

  // ─── Step 1: Seeding — named entities first, then IDF-weighted FTS, then
  // a centrality-ranked top-level overview fallback ───

  const dropModuleWrappers = !task.includes('__module__') && !task.includes('<module>');
  const hints = extractTaskHints(task);
  const hintResolution = resolveTaskHints(store, task, hints);
  const hintSeeds = hintResolution.seeds;
  const hintFileIds = new Set(hintSeeds.map((s) => s.fileId));
  const tokens = tokenizeDescription(task);

  if (hintSeeds.length === 0 && tokens.length === 0) {
    return emptyResult(task, intent);
  }

  const hasAI = !!(ai?.vectorStore && ai?.embeddingService);
  let ftsSeeded: SeedEntry[] = [];

  if (hasAI) {
    const results = await hybridSearch(
      store.db,
      task,
      ai!.vectorStore,
      ai!.embeddingService,
      seedLimit,
    );
    ftsSeeded = results
      .filter((r) => !(dropModuleWrappers && isSyntheticModuleWrapperName(r.name)))
      .map((r) => ({
        symbolId: r.symbolId,
        symbolIdStr: r.symbolIdStr,
        name: r.name,
        kind: r.kind,
        fqn: r.fqn,
        fileId: r.fileId,
        score: Math.min(r.score, FTS_SEED_MAX_SCORE),
      }));
  } else {
    // Prefix-match each remaining token and OR the terms: the default FTS
    // tokenizer keeps camelCase / snake_case symbols as single tokens
    // (`SnakeGame`), so exact quoted natural-language words like `snake`,
    // `game` or `handleKey` match nothing. Tokens that came from an explicit
    // file path / route / resolved identifier are dropped (the entity hint
    // already pins those), and generic words (`api`, `laravel`, `get`, `test`)
    // are dropped so they stop seeding unrelated symbols.
    const effectiveTokens = tokens.filter(
      (token) => !hintResolution.removedTokens.has(token) && !WEAK_QUERY_TOKENS.has(token),
    );
    ftsSeeded = ftsSeeds(
      store,
      effectiveTokens,
      hintFileIds,
      hintSeeds.length > 0,
      seedLimit,
      dropModuleWrappers,
    );
  }

  const existingSeedIds = new Set(hintSeeds.map((s) => s.symbolId));
  const seeds: SeedEntry[] = [...hintSeeds];
  for (const seed of ftsSeeded) {
    if (existingSeedIds.has(seed.symbolId)) continue;
    existingSeedIds.add(seed.symbolId);
    seeds.push(seed);
  }

  // Sparse-hit / zero-hit fallback for tasks without named entities: add the
  // repo's most central top-level definitions so natural-language tasks
  // (multi-word, Russian/English, or naming concepts instead of symbols)
  // still return a useful overview instead of an empty stub. When the task
  // already named entities, the graph walk from those seeds is the pack.
  const overviewFallback = hintSeeds.length === 0 && ftsSeeded.length === 0;
  const supplementTarget = Math.min(seedLimit, OVERVIEW_MIN_SEEDS);
  if (hintSeeds.length === 0 && seeds.length < supplementTarget) {
    for (const seed of overviewSeeds(store, seedLimit)) {
      if (seeds.length >= supplementTarget) break;
      if (existingSeedIds.has(seed.symbolId)) continue;
      existingSeedIds.add(seed.symbolId);
      seeds.push(seed);
    }
  }
  seeds.sort((a, b) => b.score - a.score || a.symbolId - b.symbolId);

  if (seeds.length === 0) {
    return emptyResult(task, intent);
  }

  // ─── Step 2: Resolve node IDs for seeds ───

  const seedSymIds = seeds.map((s) => s.symbolId);
  const seedNodeMap = store.getNodeIdsBatch('symbol', seedSymIds);
  const seedNodeIds = seeds
    .map((s) => seedNodeMap.get(s.symbolId))
    .filter((id): id is number => id != null);

  // ─── Step 3: Multi-hop graph walk ───

  // A fallback overview is the answer itself: walking one hop out of a
  // hub model like `User` reaches hundreds of unrelated policy/sitemap
  // callers and turns a 2.5k-token overview into a 27 KB payload. Report the
  // central definitions only; a task that matched something real still walks.
  const walkedNodes = walkGraph(
    store,
    seedNodeIds,
    overviewFallback ? 0 : cfg.graphDepth,
    cfg.priorityEdges,
  );

  // ─── Step 4: Resolve all discovered nodes to symbols + files ───

  const allNodeIds = [...walkedNodes.keys()];
  const nodeRefs = store.getNodeRefsBatch(allNodeIds);

  // Collect symbol ref IDs
  const symbolRefIds: number[] = [];
  for (const [, ref] of nodeRefs) {
    if (ref.nodeType === 'symbol') symbolRefIds.push(ref.refId);
  }

  const symbolMap = store.getSymbolsByIds(symbolRefIds);
  const fileIds = [...new Set([...symbolMap.values()].map((s) => s.file_id))];
  const fileMap = store.getFilesByIds(fileIds);

  // ─── Step 5: PageRank ───

  const pagerankMap = computePageRank(store.db);
  let maxPr = 0.001;
  for (const v of pagerankMap.values()) {
    if (v > maxPr) maxPr = v;
  }
  const now = new Date();

  // ─── Step 6: Classify and score into sections ───

  const _seedNodeIdSet = new Set(seedNodeIds);
  const testEdgeSet = new Set(TEST_EDGES);
  const typeEdgeSet = new Set(TYPE_EDGES);

  interface ScoredEntry {
    symbol: SymbolRow;
    file: FileRow;
    score: number;
    section: 'primary' | 'dependencies' | 'callers' | 'tests' | 'types';
  }

  const entries: ScoredEntry[] = [];
  const seenSymIds = new Set<number>();

  for (const [nodeId, walkInfo] of walkedNodes) {
    const ref = nodeRefs.get(nodeId);
    if (!ref || ref.nodeType !== 'symbol') continue;

    const sym = symbolMap.get(ref.refId);
    if (!sym || seenSymIds.has(sym.id)) continue;
    seenSymIds.add(sym.id);

    const file = fileMap.get(sym.file_id);
    if (!file) continue;
    // Synthetic framework stubs (`__external__/...`) and whole-file module
    // wrappers are not editable project code; never spend context budget on
    // them, even when graph edges point at them.
    if (isExternalPath(file.path)) continue;
    if (dropModuleWrappers && isSyntheticModuleWrapperName(sym.name)) continue;

    // Determine section
    let section: ScoredEntry['section'];
    if (walkInfo.depth === 0) {
      section = 'primary';
    } else if (testEdgeSet.has(walkInfo.edgeType)) {
      section = 'tests';
    } else if (typeEdgeSet.has(walkInfo.edgeType)) {
      section = 'types';
    } else if (walkInfo.direction === 'outgoing') {
      section = 'dependencies';
    } else {
      section = 'callers';
    }

    // Score
    const seedEntry = seeds.find((s) => s.symbolId === sym.id);
    const relevance = seedEntry ? seedEntry.score : 0.3;
    const pr = (pagerankMap.get(nodeId) ?? 0) / maxPr;
    const recency = computeRecency(file.indexed_at, now);
    const typeBonus = getTypeBonus(sym.kind);

    let score = hybridScore({ relevance, pagerank: pr, recency, typeBonus });

    // Penalize non-code files (docs, config, yaml, markdown) — they waste tokens
    const NON_CODE_LANGUAGES = new Set([
      'markdown',
      'yaml',
      'json',
      'toml',
      'xml',
      'html',
      'csv',
      'text',
      'ini',
    ]);
    if (file.language && NON_CODE_LANGUAGES.has(file.language.toLowerCase())) {
      score *= 0.2;
    }

    // Depth decay for graph-expanded items
    if (walkInfo.depth > 0) {
      score *= 1 / (1 + 0.3 * walkInfo.depth);
    }

    entries.push({ symbol: sym, file, score, section });
  }

  // ─── Step 7: Test coverage discovery ───

  if (includeTests) {
    // Find test_covers edges for primary + dependency symbols.
    // Resolve node IDs in a single batch: seeds are already in seedNodeMap;
    // any primary/dependency symbols not covered there (e.g. graph-expanded
    // dependencies) are collected and looked up in ONE getNodeIdsBatch call
    // instead of a single-element batch query per entry.
    const primaryAndDepEntries = entries.filter(
      (e) => e.section === 'primary' || e.section === 'dependencies',
    );
    const unresolvedSymIds = primaryAndDepEntries
      .filter((e) => seedNodeMap.get(e.symbol.id) == null)
      .map((e) => e.symbol.id);
    const extraNodeMap =
      unresolvedSymIds.length > 0
        ? store.getNodeIdsBatch('symbol', unresolvedSymIds)
        : new Map<number, number>();
    const primaryAndDepNodeIds = primaryAndDepEntries
      .map((e) => seedNodeMap.get(e.symbol.id) ?? extraNodeMap.get(e.symbol.id))
      .filter((id): id is number => id != null);

    if (primaryAndDepNodeIds.length > 0) {
      const testEdges = store.getEdgesForNodesBatch(primaryAndDepNodeIds);
      const testNodeIds: number[] = [];
      for (const edge of testEdges) {
        if (edge.edge_type_name !== 'test_covers') continue;
        // test_covers: test → source, so the source_node_id is the test
        const testNodeId = edge.source_node_id;
        if (!seenSymIds.has(testNodeId)) testNodeIds.push(testNodeId);
      }

      if (testNodeIds.length > 0) {
        const testRefs = store.getNodeRefsBatch(testNodeIds);
        const testSymIds = [...testRefs.values()]
          .filter((r) => r.nodeType === 'symbol')
          .map((r) => r.refId);
        const testSyms = store.getSymbolsByIds(testSymIds);
        const testFileIds = [...new Set([...testSyms.values()].map((s) => s.file_id))];
        const testFiles = store.getFilesByIds(testFileIds);

        for (const [, sym] of testSyms) {
          if (seenSymIds.has(sym.id)) continue;
          seenSymIds.add(sym.id);
          const file = testFiles.get(sym.file_id);
          if (!file) continue;

          const pr = 0;
          const recency = computeRecency(file.indexed_at, now);
          const score =
            hybridScore({ relevance: 0.2, pagerank: pr, recency, typeBonus: 0.5 }) * 0.8;

          entries.push({ symbol: sym, file, score, section: 'tests' });
        }
      }
    }
  }

  // ─── Step 8: Build context items per section ───

  const sectionItems: Record<ScoredEntry['section'], ContextItem[]> = {
    primary: [],
    dependencies: [],
    callers: [],
    tests: [],
    types: [],
  };

  for (const entry of entries) {
    const meta = `[${entry.symbol.kind}] ${entry.symbol.fqn ?? entry.symbol.name} (${entry.file.path})`;

    let source: string | undefined;
    try {
      const absPath = path.resolve(rootPath, entry.file.path);
      source = readByteRange(
        absPath,
        entry.symbol.byte_start,
        entry.symbol.byte_end,
        !!entry.file.gitignored,
      );
    } catch {
      /* source unavailable */
    }

    sectionItems[entry.section].push({
      id: entry.symbol.symbol_id,
      score: entry.score,
      source: source === undefined ? undefined : capBodyTokens(source, MAX_ITEM_BODY_TOKENS),
      signature: entry.symbol.signature ?? undefined,
      metadata: meta,
    });
  }

  // ─── Step 9: Structured assembly with intent-specific budget weights ───

  // Split budget: tests get their own allocation
  const testBudgetRatio = includeTests ? getTestBudgetRatio(cfg) : 0;
  const mainBudget = Math.floor(tokenBudget * (1 - testBudgetRatio));
  const testBudget = tokenBudget - mainBudget;

  const assembled = assembleStructuredContext({
    primary: sectionItems.primary,
    dependencies: sectionItems.dependencies,
    callers: sectionItems.callers,
    typeContext: sectionItems.types,
    totalBudget: mainBudget,
    budgetWeights: cfg.budgetWeights,
  });

  // Assemble tests separately with their own budget
  const testAssembled = assembleStructuredContext({
    primary: sectionItems.tests,
    dependencies: [],
    callers: [],
    typeContext: [],
    totalBudget: testBudget,
    budgetWeights: { primary: 1, dependencies: 0, callers: 0, typeContext: 0 },
  });

  // ─── Step 10: Build result ───

  // Index entries by symbol_id once so mapItems is O(1) per item instead of a
  // linear entries.find() scan for every assembled item across all 5 sections.
  // Entries are deduplicated by symbol id upstream (seenSymIds), so each
  // symbol_id maps to exactly one entry — identical to what find() returned.
  const entryBySymbolId = new Map<string, ScoredEntry>();
  for (const e of entries) {
    if (!entryBySymbolId.has(e.symbol.symbol_id)) entryBySymbolId.set(e.symbol.symbol_id, e);
  }

  function mapItems(
    items: Array<{ id: string; score: number; detail: string; content: string; tokens: number }>,
  ): TaskContextItem[] {
    return items.map((ai) => {
      const entry = entryBySymbolId.get(ai.id);
      return {
        symbolId: ai.id,
        name: entry?.symbol.name ?? ai.id,
        kind: entry?.symbol.kind ?? 'unknown',
        fqn: entry?.symbol.fqn ?? null,
        filePath: entry?.file.path ?? '',
        score: ai.score,
        detail: ai.detail as TaskContextItem['detail'],
        content: ai.content,
        tokens: ai.tokens,
      };
    });
  }

  const result: TaskContextResult = {
    task,
    intent,
    sections: {
      primary: mapItems(assembled.primary),
      dependencies: mapItems(assembled.dependencies),
      callers: mapItems(assembled.callers),
      tests: mapItems(testAssembled.primary),
      types: mapItems(assembled.typeContext),
    },
    totalTokens: assembled.totalTokens + testAssembled.totalTokens,
    truncated: assembled.truncated || testAssembled.truncated,
    seedCount: seeds.length,
    graphNodesExplored: walkedNodes.size,
  };
  return enforcePayloadBudget(result, tokenBudget);
}

/**
 * The token budget so far accounted for symbol content only; the serialized
 * JSON envelope (keys, escaping, per-item metadata) adds ~40% more tokens, so
 * a 8k-token request could return 30k+ characters. Trim the tail of the
 * lowest-value sections first (the arrays are already score-sorted) until the
 * estimated serialized payload — same estimator as search/token counters —
 * fits the requested budget. `totalTokens` is kept equal to the sum of the
 * remaining item tokens.
 */
function enforcePayloadBudget(result: TaskContextResult, tokenBudget: number): TaskContextResult {
  const estimate = (): number => Math.ceil((JSON.stringify(result).length / 4) * 1.15);
  let estimated = estimate();
  if (estimated <= tokenBudget) return result;
  const dropOrder: Array<keyof TaskContextResult['sections']> = [
    'tests',
    'types',
    'callers',
    'dependencies',
    'primary',
  ];
  while (estimated > tokenBudget) {
    let dropped = false;
    for (const section of dropOrder) {
      const items = result.sections[section];
      if (items.length === 0) continue;
      const removed = items.pop();
      if (removed) result.totalTokens = Math.max(0, result.totalTokens - removed.tokens);
      result.truncated = true;
      dropped = true;
      break;
    }
    if (!dropped) break;
    estimated = estimate();
  }
  return result;
}

function emptyResult(task: string, intent: TaskIntent): TaskContextResult {
  return {
    task,
    intent,
    sections: { primary: [], dependencies: [], callers: [], tests: [], types: [] },
    totalTokens: 0,
    truncated: false,
    seedCount: 0,
    graphNodesExplored: 0,
  };
}
