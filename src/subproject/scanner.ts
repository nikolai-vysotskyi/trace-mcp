/**
 * Subproject Client Scanner — discovers HTTP/gRPC/GraphQL client calls in source code.
 * Scans for fetch(), axios, HttpClient, gRPC stubs, GraphQL queries, etc.
 * Returns raw call sites that can be matched to known API endpoints.
 */

import fs from 'node:fs';
import path from 'node:path';
import { logger } from '../logger.js';

// ════════════════════════════════════════════════════════════════════════
// TYPES
// ════════════════════════════════════════════════════════════════════════

export interface ScannedClientCall {
  filePath: string;
  line: number;
  /**
   * Line of the match's last character — the URL literal always sits within
   * [line, endLine]. Lets the endpoint-literal pass skip literals that are
   * part of an inline call it would otherwise re-add as a second entry for
   * the same call site (GH#2210).
   */
  endLine?: number;
  callType: string;
  method: string | null;
  urlPattern: string;
  confidence: number;
}

// ════════════════════════════════════════════════════════════════════════
// PATTERNS
// ════════════════════════════════════════════════════════════════════════

interface CallPattern {
  name: string;
  regex: RegExp;
  /**
   * Extract the HTTP method. `content` + `matchEnd` (index right after the
   * match) allow options-object inspection — `fetch('/x', { method: 'POST' })`
   * carries the verb in its second argument, not in the call shape. Patterns
   * that don't need them ignore the extra arguments.
   */
  extractMethod: (match: RegExpMatchArray, content: string, matchEnd: number) => string | null;
  extractUrl: (match: RegExpMatchArray) => string | null;
  confidence: number;
}

const HTTP_METHODS = new Set(['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS']);

/** `: 'POST'` / : "post" — the value position of a `method:` key. */
const METHOD_VALUE_RE = /^\s*:\s*(['"`])([A-Za-z]+)\1/;

/**
 * Find the HTTP method in an object literal: a `method: 'POST'` key at the
 * object's top level whose value is a valid HTTP verb (bare or quoted key).
 * `openBrace` is the index of the object's `{` in `content`. The scan tracks
 * brace/bracket/paren nesting and string literals, so a `method:` key inside
 * a nested object (e.g. a JSON request body) cannot hijack the result.
 * Returns null when no statically known method is present.
 */
function findMethodInObject(content: string, openBrace: number): string | null {
  let i = openBrace + 1;
  let depth = 1;

  while (i < content.length && depth > 0) {
    const ch = content[i];

    // String literal — either a quoted key ("method": ...) or a value.
    if (ch === '"' || ch === "'" || ch === '`') {
      let k = i + 1;
      while (k < content.length) {
        if (content[k] === '\\') k += 2;
        else if (content[k] === ch) break;
        else k++;
      }
      if (depth === 1 && content.slice(i + 1, k) === 'method') {
        const m = METHOD_VALUE_RE.exec(content.slice(k + 1, k + 65));
        if (m) {
          const candidate = m[2].toUpperCase();
          if (HTTP_METHODS.has(candidate)) return candidate;
        }
      }
      i = k + 1;
      continue;
    }

    if (ch === '{' || ch === '[' || ch === '(') {
      depth++;
      i++;
      continue;
    }
    if (ch === '}' || ch === ']' || ch === ')') {
      depth--;
      if (depth === 0) break;
      i++;
      continue;
    }

    // Bare identifier at the object's top level: `method: 'POST'`.
    if (depth === 1 && /[A-Za-z_$]/.test(ch)) {
      let j = i;
      while (j < content.length && /[\w$]/.test(content[j])) j++;
      const word = content.slice(i, j);
      const m = METHOD_VALUE_RE.exec(content.slice(j, j + 65));
      if (word === 'method' && m) {
        const candidate = m[2].toUpperCase();
        if (HTTP_METHODS.has(candidate)) return candidate;
      }
      i = j;
      continue;
    }

    i++;
  }
  return null;
}

/**
 * Extract the HTTP method from a call's options object — the second argument
 * immediately after the URL literal: `fetch('/x', { method: 'POST' })`.
 * `afterUrl` is the index right after the URL's closing quote. Returns null
 * when the call carries no statically known method (no options object, or a
 * non-literal / non-HTTP method value).
 */
function extractOptionsMethod(content: string, afterUrl: number): string | null {
  const head = content.slice(afterUrl, afterUrl + 64);
  const objStart = /^\s*,\s*\{/.exec(head);
  if (!objStart) return null;
  // objStart[0] ends on the `{` — its absolute index is the match end minus one.
  const openBrace = afterUrl + objStart.index + objStart[0].length - 1;
  return findMethodInObject(content, openBrace);
}

const CALL_PATTERNS: CallPattern[] = [
  // fetch('url') / fetch(`url`) — also matches $fetch('url') (Nuxt) since regex isn't anchored.
  // The verb lives in the options object when present: fetch('/x', { method: 'POST' }).
  {
    name: 'fetch',
    regex: /fetch\s*\(\s*['"`]([^'"`\s]+)['"`]/g,
    extractMethod: (_m, content, matchEnd) => extractOptionsMethod(content, matchEnd),
    extractUrl: (m) => m[1],
    confidence: 0.8,
  },
  // Nuxt composables: useFetch / useLazyFetch / useAsyncData / useLazyAsyncData / useApiFetch(Mounted)
  // Also catches project-specific wrappers that match `use*Fetch*` / `use*Api*`.
  // URL char class allows `${...}` so template-literal paths
  // (`useApiFetch(`/api/items/${id}`)`) are captured, then normalized downstream.
  // The verb may sit in the options object: useFetch('/x', { method: 'POST' }).
  {
    name: 'nuxt-composable',
    regex:
      /\buse(?:Lazy)?(?:Async)?(?:[A-Z]\w*)?(?:Fetch|Api)(?:Mounted)?\s*(?:<[^>]*>)?\s*\(\s*['"`]([^'"`\s]+)['"`]/g,
    extractMethod: (_m, content, matchEnd) => extractOptionsMethod(content, matchEnd),
    extractUrl: (m) => m[1],
    confidence: 0.7,
  },
  // Nuxt $fetch.create plugin clients and other injected HTTP helpers:
  //   $api('/login'), $api.get('/users'), $apiFetch('/x'), $http.post('/y'), $axios.get('/z')
  // The leading `$` + an api/http/axios/client-flavoured name disambiguates from
  // i18n/event helpers ($t, $emit). `$fetch` is already covered by the fetch
  // pattern above. Optional `.method` is captured for precision; without one,
  // the options object is inspected: $api('/login', { method: 'POST' }).
  {
    name: 'nuxt-plugin-client',
    regex:
      /\$(?:api|http|axios|client|backend|apiFetch|httpClient)\w*\s*(?:\.\s*(get|post|put|patch|delete|head|options))?\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m, content, matchEnd) =>
      m[1] ? m[1].toUpperCase() : extractOptionsMethod(content, matchEnd),
    extractUrl: (m) => m[2],
    confidence: 0.75,
  },
  // Next.js Route Handlers / server actions — fetch is covered above. Also `NextResponse.rewrite('/url')`.
  {
    name: 'nextjs-rewrite',
    regex: /NextResponse\.(?:rewrite|redirect)\s*\(\s*['"`]([^'"`\s]+)['"`]/g,
    extractMethod: () => null,
    extractUrl: (m) => m[1],
    confidence: 0.7,
  },
  // axios.get/post/put/patch/delete('url')
  {
    name: 'axios',
    regex: /axios\.(get|post|put|patch|delete|head|options)\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m) => m[1].toUpperCase(),
    extractUrl: (m) => m[2],
    confidence: 0.85,
  },
  // axios({ url: 'url', method: 'GET' }) — the verb sits in the same config
  // object as the URL, before or after it.
  {
    name: 'axios-config',
    regex: /axios\s*\(\s*\{[^}]*url\s*:\s*['"`]([^'"`\s]+)['"`]/g,
    extractMethod: (m, content) => {
      // The regex anchors on `axios(` + `{`, so the first `{` after the match
      // start is the config object's opening brace.
      const open = content.indexOf('{', m.index);
      return open === -1 ? null : findMethodInObject(content, open);
    },
    extractUrl: (m) => m[1],
    confidence: 0.7,
  },
  // Http::get/post/put/patch/delete('url') (Laravel)
  {
    name: 'laravel-http',
    regex: /Http\s*::\s*(get|post|put|patch|delete|head)\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m) => m[1].toUpperCase(),
    extractUrl: (m) => m[2],
    confidence: 0.85,
  },
  // $http->get/post('url') or $client->request('GET', 'url')
  {
    name: 'php-http-client',
    regex: /(?:\$\w+)\s*->\s*(get|post|put|patch|delete|request)\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m) => (m[1].toUpperCase() === 'REQUEST' ? null : m[1].toUpperCase()),
    extractUrl: (m) => m[2],
    confidence: 0.6,
  },
  // requests.get/post('url') (Python) — also matches requests.Session().get(...) via the suffix.
  {
    name: 'python-requests',
    regex: /requests\.(get|post|put|patch|delete|head)\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m) => m[1].toUpperCase(),
    extractUrl: (m) => m[2],
    confidence: 0.85,
  },
  // httpx.get/post (Python sync) and httpx.AsyncClient().get/post (async)
  {
    name: 'python-httpx',
    regex:
      /httpx\.(?:Async)?(?:Client\s*\([^)]*\)\.)?(get|post|put|patch|delete|head)\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m) => m[1].toUpperCase(),
    extractUrl: (m) => m[2],
    confidence: 0.8,
  },
  // aiohttp: session.get/post, ClientSession().get/post (Python async)
  {
    name: 'python-aiohttp',
    regex:
      /\b(?:aiohttp\.ClientSession\s*\([^)]*\)\.|session\.)(get|post|put|patch|delete|head)\s*\(\s*['"`]([^'"`\s]+)['"`]/gi,
    extractMethod: (m) => m[1].toUpperCase(),
    extractUrl: (m) => m[2],
    confidence: 0.6,
  },
  // urllib: urllib.request.urlopen('url') / urllib.request.Request('url')
  {
    name: 'python-urllib',
    regex: /urllib\.request\.(?:urlopen|Request)\s*\(\s*['"`]([^'"`\s]+)['"`]/g,
    extractMethod: () => null,
    extractUrl: (m) => m[1],
    confidence: 0.7,
  },
  // http.Get/Post/Do (Go)
  {
    name: 'go-http',
    regex: /http\.(Get|Post|Head)\s*\(\s*"([^"\s]+)"/g,
    extractMethod: (m) => m[1].toUpperCase(),
    extractUrl: (m) => m[2],
    confidence: 0.8,
  },
  // HttpClient / RestTemplate (Java/Kotlin)
  {
    name: 'java-rest',
    regex: /\.(getForObject|getForEntity|postForObject|exchange)\s*\(\s*"([^"\s]+)"/g,
    extractMethod: (m) =>
      m[1].startsWith('get') ? 'GET' : m[1].startsWith('post') ? 'POST' : null,
    extractUrl: (m) => m[2],
    confidence: 0.75,
  },
  // gRPC client stubs: client.MethodName(
  {
    name: 'grpc-call',
    regex: /(?:client|stub)\s*\.\s*(\w+)\s*\(/g,
    extractMethod: () => 'gRPC',
    extractUrl: (m) => m[1],
    confidence: 0.4,
  },
  // GraphQL: query GetUser { ... } or mutation CreatePost { ... }
  // Require PascalCase name + opening brace to avoid matching PHP $query->method()
  {
    name: 'graphql-operation',
    regex: /(?:query|mutation|subscription)\s+([A-Z]\w+)\s*[({]/g,
    extractMethod: (m) => 'GraphQL',
    extractUrl: (m) => m[1],
    confidence: 0.5,
  },
];

const EXCLUDE_DIRS = new Set([
  'node_modules',
  'vendor',
  '.git',
  'dist',
  'build',
  '__pycache__',
  '.next',
  '.nuxt',
  '.output',
  'coverage',
  '.cache',
  'tmp',
  // Python virtualenvs — contain thousands of stdlib/package files, never project source
  '.venv',
  'venv',
  'env',
  '.env',
  'site-packages',
  // Exclude test directories — test HTTP calls are not production API dependencies
  'tests',
  'test',
  'spec',
  '__tests__',
  // Exclude Laravel storage
  'storage',
]);

// Files to skip entirely (generated stubs, IDE helpers, etc.)
const EXCLUDE_FILES = new Set(['_ide_helper.php', '_ide_helper_models.php', '.phpstorm.meta.php']);

const CODE_EXTENSIONS = new Set([
  '.ts',
  '.tsx',
  '.js',
  '.jsx',
  '.mjs',
  '.cjs',
  '.php',
  '.py',
  '.go',
  '.java',
  '.kt',
  '.kts',
  '.rb',
  '.rs',
  '.cs',
  '.swift',
  '.dart',
  '.vue',
  '.svelte',
]);

// ════════════════════════════════════════════════════════════════════════
// SCANNER
// ════════════════════════════════════════════════════════════════════════

/**
 * Scan a repository for HTTP/gRPC/GraphQL client calls.
 */
export async function scanClientCalls(repoRoot: string): Promise<ScannedClientCall[]> {
  const results: ScannedClientCall[] = [];
  await walkRepo(repoRoot, (relPath, content) => scanFileContent(relPath, content, results));
  logger.debug({ repoRoot, calls: results.length }, 'Client call scan completed');
  return results;
}

/**
 * Scan a repository for URL-like string literals that match known endpoint paths.
 * Used as a post-step to capture calls made through factory helpers / composables
 * where the URL string sits in a lookup table rather than inline with the fetcher.
 *
 * @param repoRoot         Repo to scan.
 * @param knownEndpoints   Endpoints to match against (pre-filter to cross-service
 *                         endpoints in the same project_group for best results).
 * @param inlineCalls      Client calls already found by the inline call-pattern
 *                         scan (scanClientCalls) for this same repo. A literal
 *                         sitting inside one of those matches is part of that
 *                         call — re-adding it would duplicate the call site as a
 *                         second `literal-match` entry (GH#2210).
 */
export async function scanEndpointLiterals(
  repoRoot: string,
  knownEndpoints: Array<{ method: string | null; path: string }>,
  inlineCalls: ScannedClientCall[] = [],
): Promise<ScannedClientCall[]> {
  if (knownEndpoints.length === 0) return [];

  // Normalize endpoint path: strip params, collapse trailing slashes. Matches the
  // normalization used by findBestEndpointMatch() so hits line up downstream.
  const normalize = (p: string): string =>
    p
      .replace(/\{[^}]+\}/g, '{*}')
      .replace(/:\w+/g, '{*}')
      .replace(/\[[^\]]+\]/g, '{*}')
      .replace(/\/+$/, '');

  const endpointSet = new Set<string>();
  for (const ep of knownEndpoints) {
    const norm = normalize(ep.path);
    if (norm && norm !== '/' && norm.length > 1) endpointSet.add(norm);
  }
  if (endpointSet.size === 0) return [];

  // Lines already covered by an inline call-pattern match in the same file:
  // the URL literal of `fetch('/x')` (or a multi-line call whose URL sits on a
  // later line) is inside the match's [line, endLine] span.
  const coveredLines = new Map<string, Set<number>>();
  for (const call of inlineCalls) {
    let lines = coveredLines.get(call.filePath);
    if (!lines) {
      lines = new Set<number>();
      coveredLines.set(call.filePath, lines);
    }
    for (let l = call.line; l <= (call.endLine ?? call.line); l++) lines.add(l);
  }

  // Literal URL regex: '/path', "/path", `/path` — must start with `/` and contain
  // characters typical for URL paths (not arbitrary text).
  const urlLiteralRegex = /['"`](\/[a-zA-Z0-9_\-./{}:$[\]]+)['"`]/g;

  const results: ScannedClientCall[] = [];
  const seen = new Set<string>();
  await walkRepo(repoRoot, (relPath, content) => {
    urlLiteralRegex.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = urlLiteralRegex.exec(content)) !== null) {
      const literal = match[1];
      const norm = normalize(literal);
      if (!endpointSet.has(norm)) continue;

      const line = lineNumberAt(content, match.index);
      if (coveredLines.get(relPath)?.has(line)) continue;

      // Same literal twice on one line (e.g. a route table repeating a path)
      // is one call site, not two.
      const key = `${relPath}:${line}:${norm}`;
      if (seen.has(key)) continue;
      seen.add(key);

      results.push({
        filePath: relPath,
        line,
        endLine: line,
        callType: 'literal-match',
        method: null,
        urlPattern: literal,
        confidence: 0.5,
      });
    }
  });

  logger.debug({ repoRoot, calls: results.length }, 'Endpoint literal scan completed');
  return results;
}

/**
 * Server-side declaration/view/admin files whose path-literals are route
 * DEFINITIONS (or rendered views / admin-panel internals), never cross-service
 * API client calls. Excluded so a backend's own `routes/api.php`, Blade views,
 * or Nova components don't masquerade as clients of another service.
 */
function isCrossServiceNoiseFile(relPath: string): boolean {
  const p = relPath.replace(/\\/g, '/');
  if (/\.blade\.php$/.test(p)) return true;
  if (/(^|\/)routes\/[^/]+\.php$/.test(p)) return true;
  if (/(^|\/)nova-components\//.test(p)) return true;
  if (/(^|\/)database\/(migrations|seeders|factories)\//.test(p)) return true;
  return false;
}

/**
 * Yield control back to the event loop after this many files. Keeps the daemon's
 * main thread responsive while scanning a large repo: synchronous fs + regex over
 * the whole tree used to block every concurrent MCP request until the scan
 * finished. See issue #198.
 */
const YIELD_EVERY_N_FILES = 200;

async function walkRepo(
  repoRoot: string,
  onFile: (relPath: string, content: string) => void,
): Promise<void> {
  await walkAndInvoke(repoRoot, repoRoot, onFile, 0, { filesProcessed: 0 });
}

async function walkAndInvoke(
  dir: string,
  repoRoot: string,
  onFile: (relPath: string, content: string) => void,
  depth: number,
  state: { filesProcessed: number },
): Promise<void> {
  if (depth > 10) return;

  let entries: fs.Dirent[];
  try {
    entries = await fs.promises.readdir(dir, { withFileTypes: true });
  } catch {
    return;
  }

  for (const entry of entries) {
    if (EXCLUDE_DIRS.has(entry.name)) continue;

    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      await walkAndInvoke(fullPath, repoRoot, onFile, depth + 1, state);
    } else if (isScannableCodeFile(entry)) {
      const relPath = path.relative(repoRoot, fullPath);
      // Skip server-side declaration/view/admin files: their path literals are
      // route DEFINITIONS (or Blade views / Nova admin), not cross-service API
      // CALLS. Scanning them produced spurious backwards edges (a Laravel
      // backend "calling" a frontend's page routes).
      if (isCrossServiceNoiseFile(relPath)) continue;
      try {
        const content = await fs.promises.readFile(fullPath, 'utf-8');
        onFile(relPath, content);
      } catch {
        // skip unreadable files
      }
      // Cooperative yield so a large tree never blocks the event loop (#198).
      if (++state.filesProcessed % YIELD_EVERY_N_FILES === 0) {
        await new Promise<void>((resolve) => setImmediate(resolve));
      }
    }
  }
}

/** Whether a directory entry is a source file eligible for client-call scanning. */
function isScannableCodeFile(entry: fs.Dirent): boolean {
  return (
    entry.isFile() &&
    CODE_EXTENSIONS.has(path.extname(entry.name).toLowerCase()) &&
    !EXCLUDE_FILES.has(entry.name)
  );
}

/**
 * Normalize a captured client URL into a route-matchable pattern.
 * - Template interpolation `${expr}` → `{*}` (`/api/items/${id}` → `/api/items/{*}`).
 * - String concatenation (`'/api/items/' + id`) → the literal ends at the quote and
 *   the next non-space source char is `+`; the dynamic tail is represented as `{*}`.
 * This lets dynamic frontend calls match parameterized backend routes
 * (`/api/items/{id}`) instead of being dropped or mismatched.
 */
function normalizeClientUrl(url: string, concatenated: boolean): string {
  let s = url.replace(/\$\{[^}]*\}/g, '{*}');
  if (concatenated) {
    s = s.endsWith('/') ? `${s}{*}` : `${s}/{*}`;
  }
  return s;
}

/**
 * Count newlines in `content` up to `index` to turn a regex match offset into
 * a 1-based line number. Shared by both scan passes (inline call patterns and
 * endpoint-literal matching) — previously duplicated inline in each.
 */
function lineNumberAt(content: string, index: number): number {
  let lineNum = 1;
  for (let i = 0; i < index && i < content.length; i++) {
    if (content[i] === '\n') lineNum++;
  }
  return lineNum;
}

/**
 * Turn a pattern's raw extracted URL into the final normalized `urlPattern`,
 * or null if the match should be discarded (relative import, non-URL-looking
 * string, or overly generic root path). Isolated from scanFileContent's match
 * loop because it's a pure decision given (pattern, rawUrl, tail-of-match) —
 * the loop itself only needs to iterate matches and push results.
 */
function resolveMatchedUrl(pattern: CallPattern, rawUrl: string, tail: string): string | null {
  const isStructuralCall = pattern.name === 'grpc-call' || pattern.name === 'graphql-operation';

  // Detect `'/literal/' + expr` concatenation: peek at the source right after
  // the matched literal for a `+` operator.
  const concatenated = /^\s*\+/.test(tail) && !isStructuralCall;
  const url = isStructuralCall ? rawUrl : normalizeClientUrl(rawUrl, concatenated);
  if (!url) return null;

  // Skip obviously internal paths and relative imports
  if (url.startsWith('./') || url.startsWith('../') || url.startsWith('#')) return null;
  // Must look like an API path or URL. For gRPC/GraphQL, bare method names are OK.
  if (!url.startsWith('/') && !url.startsWith('http') && !url.includes('.') && !isStructuralCall) {
    return null;
  }
  // Skip overly generic URLs — root path '/' matches every project
  if (url === '/' || url === '') return null;

  return url;
}

function scanFileContent(filePath: string, content: string, results: ScannedClientCall[]): void {
  for (const pattern of CALL_PATTERNS) {
    // Reset regex state
    pattern.regex.lastIndex = 0;
    let match: RegExpExecArray | null;

    while ((match = pattern.regex.exec(content)) !== null) {
      const rawUrl = pattern.extractUrl(match);
      if (!rawUrl) continue;

      const matchEnd = match.index + match[0].length;
      const tail = content.slice(matchEnd, matchEnd + 4);
      const url = resolveMatchedUrl(pattern, rawUrl, tail);
      if (!url) continue;

      results.push({
        filePath,
        line: lineNumberAt(content, match.index),
        endLine: lineNumberAt(content, matchEnd - 1),
        callType: pattern.name,
        method: pattern.extractMethod(match, content, matchEnd),
        urlPattern: url,
        confidence: pattern.confidence,
      });
    }
  }
}
