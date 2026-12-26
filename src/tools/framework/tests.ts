import fs from 'node:fs';
import path from 'node:path';
import { err, ok } from 'neverthrow';
import type { Store } from '../../db/store.js';
import type { SymbolRow } from '../../db/types.js';
import { notFound, validationError, type TraceMcpResult } from '../../errors.js';
import { resolveSymbolInput } from '../shared/resolve.js';

export type TestsForConfidence = 'text_match' | 'import_and_call' | 'direct_invocation';

interface TestReference {
  test_file: string;
  /** Symbol ID of the enclosing test function (e.g. it/test/describe block), if resolved. */
  symbol_id?: string;
  test_name?: string;
  /** Line number of the matched test (1-based) when resolvable. */
  line?: number;
  /** How the test was matched: explicit edge, heuristic path, or content scan. */
  edge_type: string;
  /**
   * Strength of the symbol-level association. Absent in pure file-level mode
   * (no symbol_id provided) or when matched via graph `test_covers` edge.
   */
  confidence?: TestsForConfidence;
}

interface GetTestsForResult {
  target: { symbol_id?: string; file?: string };
  tests: TestReference[];
  total: number;
  /** Set when symbol_id was provided and per-symbol narrowing was applied. */
  symbol_filtered?: boolean;
  /** True when no per-symbol hits existed and the file-level fallback fired. */
  fell_back_to_file_level?: boolean;
}

const CONFIDENCE_RANK: Record<TestsForConfidence, number> = {
  text_match: 0,
  import_and_call: 1,
  direct_invocation: 2,
};

/**
 * Find test files/symbols that cover a given symbol or file.
 *
 * Two modes:
 *
 * 1. **file-level** (when only `filePath` is provided, or `symbol_id` resolves
 *    to nothing more specific): walks incoming `test_covers` edges + heuristic
 *    path matching. Same behaviour as before.
 *
 * 2. **symbol-level** (when `symbolId`/`fqn` is provided): same candidate
 *    discovery, then narrowed to test files that actually exercise the symbol.
 *    Each candidate is classified:
 *      - `direct_invocation`: the graph has a `calls`/`references` edge from a
 *        symbol inside the test file to the target symbol. Strongest signal.
 *      - `import_and_call`: the test file imports the source file (or the
 *        symbol is referenced via any non-text edge) AND the symbol name
 *        appears (word-boundary) in the file body.
 *      - `text_match`: only the symbol name appears in the file (could be a
 *        string literal or a doc comment).
 *
 *    Default threshold is `import_and_call`. If symbol-level narrowing yields
 *    zero hits the tool falls back to the file-level result so callers don't
 *    lose signal entirely — this is flagged via `fell_back_to_file_level`.
 */
export function getTestsFor(
  store: Store,
  opts: {
    symbolId?: string;
    fqn?: string;
    filePath?: string;
    projectRoot?: string;
    minConfidence?: TestsForConfidence;
  },
): TraceMcpResult<GetTestsForResult> {
  let targetFile: string | undefined;
  let targetSymbolId: string | undefined;
  let targetSymbol: SymbolRow | undefined;
  let symbolNodeId: number | undefined;
  let fileNodeId: number | undefined;

  if (opts.symbolId || opts.fqn) {
    const resolved = resolveSymbolInput(store, opts);
    if (!resolved) return err(notFound(opts.symbolId ?? opts.fqn ?? 'unknown'));
    targetSymbol = resolved.symbol;
    targetSymbolId = targetSymbol.symbol_id;
    targetFile = resolved.file.path;
    symbolNodeId = store.getNodeId('symbol', targetSymbol.id);
    fileNodeId = store.getNodeId('file', resolved.file.id);
  } else if (opts.filePath) {
    const f = store.getFile(opts.filePath);
    if (!f) return err(notFound(opts.filePath));
    targetFile = f.path;
    fileNodeId = store.getNodeId('file', f.id);
  } else {
    // Same echo-trap guard as find_usages (TRA-1633): missing target is a
    // caller bug, so VALIDATION_ERROR with no quotable pseudo-value.
    return err(
      validationError(
        'get_tests_for needs a target: pass one of symbol_id, fqn, or file_path. Use search() to locate the symbol first.',
      ),
    );
  }

  const fileLevelTests = collectFileLevelCandidates(store, {
    targetFile,
    symbolNodeId,
    fileNodeId,
    targetSymbol,
    projectRoot: opts.projectRoot,
  });

  // No symbol_id → pure file-level result, identical to legacy behaviour.
  if (!targetSymbol) {
    return ok({
      target: { symbol_id: targetSymbolId, file: targetFile },
      tests: fileLevelTests,
      total: fileLevelTests.length,
    });
  }

  // Symbol-level narrowing.
  const minConfidence: TestsForConfidence = opts.minConfidence ?? 'import_and_call';
  const minRank = CONFIDENCE_RANK[minConfidence];

  const symbolHits = narrowToSymbol(store, {
    candidates: fileLevelTests,
    targetSymbol,
    symbolNodeId,
    fileNodeId,
    projectRoot: opts.projectRoot,
  });

  const filtered = symbolHits.filter(
    (t) => t.confidence !== undefined && CONFIDENCE_RANK[t.confidence] >= minRank,
  );

  if (filtered.length === 0) {
    // Fall back to file-level so callers still get *some* signal.
    return ok({
      target: { symbol_id: targetSymbolId, file: targetFile },
      tests: fileLevelTests,
      total: fileLevelTests.length,
      symbol_filtered: true,
      fell_back_to_file_level: true,
    });
  }

  return ok({
    target: { symbol_id: targetSymbolId, file: targetFile },
    tests: filtered,
    total: filtered.length,
    symbol_filtered: true,
  });
}

/** Collect candidate test files via test_covers edges + heuristic path match. */
function collectFileLevelCandidates(
  store: Store,
  opts: {
    targetFile?: string;
    symbolNodeId?: number;
    fileNodeId?: number;
    targetSymbol?: SymbolRow;
    projectRoot?: string;
  },
): TestReference[] {
  const tests: TestReference[] = [];
  const seen = new Set<string>();

  // Strategy 1: explicit test_covers edges
  const nodeIdsToCheck = new Set<number>();
  if (opts.symbolNodeId !== undefined) nodeIdsToCheck.add(opts.symbolNodeId);
  if (opts.fileNodeId !== undefined) nodeIdsToCheck.add(opts.fileNodeId);

  for (const nid of nodeIdsToCheck) {
    const incoming = store.getIncomingEdges(nid);
    for (const edge of incoming) {
      if (edge.edge_type_name !== 'test_covers') continue;
      const ref = store.getNodeRef(edge.source_node_id);
      if (!ref) continue;

      if (ref.nodeType === 'file') {
        const f = store.getFileById(ref.refId);
        if (!f || seen.has(f.path)) continue;
        seen.add(f.path);
        tests.push({ test_file: f.path, edge_type: 'test_covers' });
      } else if (ref.nodeType === 'symbol') {
        const s = store.getSymbolById(ref.refId);
        const f = s ? store.getFileById(s.file_id) : undefined;
        if (!s || !f || seen.has(f.path)) continue;
        seen.add(f.path);
        tests.push({
          test_file: f.path,
          symbol_id: s.symbol_id,
          test_name: s.name,
          line: s.line_start ?? undefined,
          edge_type: 'test_covers',
        });
      }
    }
  }

  // Strategy 2: heuristic path-based matching
  if (opts.targetFile) {
    const baseName = path.basename(opts.targetFile, path.extname(opts.targetFile));
    const normalized = baseName
      .replace(/([A-Z])/g, (m) => `-${m.toLowerCase()}`)
      .replace(/^-/, '')
      .toLowerCase();
    const variants = [baseName.toLowerCase(), normalized];

    const allFiles = store.getAllFiles();
    for (const f of allFiles) {
      if (seen.has(f.path)) continue;
      if (!isTestFile(f.path)) continue;

      const testBase = path.basename(f.path).toLowerCase();
      if (variants.some((v) => testBase.includes(v))) {
        seen.add(f.path);
        tests.push({ test_file: f.path, edge_type: 'heuristic_path' });
      }
    }
  }

  // Strategy 3: route-based content match. Framework feature tests (Laravel
  // PHPUnit, Rails request specs, …) exercise controllers over HTTP and never
  // import them, so the graph has no edge. Resolve the target to the routes it
  // handles, then look for those URI literals inside test files.
  if (opts.projectRoot) {
    const uris = routeUrisForTarget(store, {
      targetFile: opts.targetFile,
      targetSymbol: opts.targetSymbol,
    });
    if (uris.length > 0) {
      const patterns = uris
        .map(uriPattern)
        .filter((p): p is { source: string; regex: RegExp } => p !== null);
      if (patterns.length > 0) {
        for (const f of store.getAllFiles()) {
          if (seen.has(f.path) || !isTestFile(f.path)) continue;
          const abs = path.isAbsolute(f.path) ? f.path : path.join(opts.projectRoot, f.path);
          const lines = readCachedFileLines(abs);
          if (!lines) continue;
          let hitLine: number | undefined;
          for (const p of patterns) {
            const idx = lines.findIndex((l) => p.regex.test(l));
            if (idx !== -1 && (hitLine === undefined || idx < hitLine)) hitLine = idx;
          }
          if (hitLine !== undefined) {
            seen.add(f.path);
            tests.push({
              test_file: f.path,
              edge_type: 'route_match',
              line: hitLine + 1,
              confidence: 'import_and_call',
            });
          }
        }
      }
    }
  }

  // Strategy 4: last-resort text scan. When the graph and routes found nothing,
  // scan test files for the target's name (word-boundary, long enough to avoid
  // noise). Symbol-level callers still filter by confidence tier.
  if (tests.length === 0 && opts.projectRoot) {
    const names = new Set<string>();
    if (opts.targetSymbol && opts.targetSymbol.name.length >= 4) {
      names.add(opts.targetSymbol.name);
    } else if (opts.targetFile) {
      const base = path.basename(opts.targetFile, path.extname(opts.targetFile));
      if (base.length >= 5) names.add(base);
      const f = store.getFile(opts.targetFile);
      if (f) {
        for (const s of store.getSymbolsByFile(f.id)) {
          if ((s.kind === 'class' || s.kind === 'interface') && s.name.length >= 5) {
            names.add(s.name);
          }
        }
      }
    }
    if (names.size > 0) {
      const patterns = [...names].map((n) => buildWordBoundaryRegex(n));
      for (const f of store.getAllFiles()) {
        if (seen.has(f.path) || !isTestFile(f.path)) continue;
        const abs = path.isAbsolute(f.path) ? f.path : path.join(opts.projectRoot, f.path);
        const lines = readCachedFileLines(abs);
        if (!lines) continue;
        const idx = lines.findIndex((l) => patterns.some((p) => p.test(l)));
        if (idx !== -1) {
          seen.add(f.path);
          tests.push({
            test_file: f.path,
            edge_type: 'text_scan',
            line: idx + 1,
            confidence: 'text_match',
          });
        }
      }
    }
  }

  return tests;
}

/** Controller ref of a route row (`metadata.controllerRef`, set by route extraction). */
function routeControllerRef(route: { middleware: string | null }): string | null {
  if (!route.middleware) return null;
  try {
    const parsed = JSON.parse(route.middleware) as { controllerRef?: unknown };
    if (typeof parsed.controllerRef === 'string' && parsed.controllerRef.trim()) {
      return parsed.controllerRef.trim();
    }
  } catch {
    /* malformed metadata */
  }
  return null;
}

/** Route URIs handled by the target symbol (or any symbol in the target file). */
function routeUrisForTarget(
  store: Store,
  opts: { targetFile?: string; targetSymbol?: SymbolRow },
): string[] {
  const targetFqns = new Set<string>();
  const norm = (s: string) => s.replace(/@/g, '::').toLowerCase();
  if (opts.targetSymbol) {
    if (opts.targetSymbol.fqn) targetFqns.add(norm(opts.targetSymbol.fqn));
  } else if (opts.targetFile) {
    const f = store.getFile(opts.targetFile);
    if (f) {
      for (const s of store.getSymbolsByFile(f.id)) {
        if (s.fqn) targetFqns.add(norm(s.fqn));
      }
    }
  }
  if (targetFqns.size === 0) return [];
  const uris: string[] = [];
  for (const route of store.getAllRoutes()) {
    const ref = routeControllerRef(route);
    if (!ref) continue;
    const nr = norm(ref);
    if (targetFqns.has(nr)) uris.push(route.uri);
  }
  return [...new Set(uris)];
}

/**
 * Build a content matcher for a route URI. `{param}` segments become a
 * single-segment wildcard; trailing slashes and the host's `/api` prefix are
 * tolerated because tests usually call the served URL.
 */
function uriPattern(uri: string): { source: string; regex: RegExp } | null {
  const trimmed = uri.trim().replace(/^\/+|\/+$/g, '');
  if (!trimmed) return null;
  const segments = trimmed.split('/').map((seg) => {
    if (/^\{[^}]+\}$/.test(seg) || seg.startsWith(':')) return `[^/'"\\s]+`;
    return seg.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  });
  const body = segments.join('\\/');
  let regex: RegExp;
  try {
    regex = new RegExp(`(?:^|[^A-Za-z0-9_-])${body}(?=$|['"\\s?])`);
  } catch {
    return null;
  }
  return { source: body, regex };
}

/**
 * Score each candidate test file against the target symbol. Returns one entry
 * per candidate that has at least a `text_match`; entries without any signal
 * are dropped.
 *
 * Uses three signals, strongest wins:
 *
 *  - graph: any non-test, non-text edge (`calls`, `references`, `renders`, …)
 *    from a symbol inside the test file to the target symbol → direct_invocation.
 *  - graph + text: the test file imports the source file (file-level `imports`
 *    edge) AND the symbol name appears in the test body → import_and_call.
 *  - text only: the symbol name appears with a word boundary → text_match.
 *
 * Tests already attributed via `test_covers` edges keep their high signal.
 */
function narrowToSymbol(
  store: Store,
  opts: {
    candidates: TestReference[];
    targetSymbol: SymbolRow;
    symbolNodeId?: number;
    fileNodeId?: number;
    projectRoot?: string;
  },
): TestReference[] {
  const { candidates, targetSymbol, symbolNodeId, fileNodeId, projectRoot } = opts;
  if (candidates.length === 0) return [];

  // Build the set of test-file IDs that have a direct edge into the target
  // symbol (any non-test_covers, non-text_matched edge counts as a real call).
  const directFileIds = new Set<number>();
  if (symbolNodeId !== undefined) {
    const incoming = store.getIncomingEdges(symbolNodeId);
    for (const edge of incoming) {
      if (edge.edge_type_name === 'test_covers') continue;
      if (edge.resolution_tier === 'text_matched') continue;
      const ref = store.getNodeRef(edge.source_node_id);
      if (!ref) continue;
      if (ref.nodeType === 'symbol') {
        const s = store.getSymbolById(ref.refId);
        if (s) directFileIds.add(s.file_id);
      } else if (ref.nodeType === 'file') {
        directFileIds.add(ref.refId);
      }
    }
  }

  // Test files that import the source file (file-level edge).
  const importerFileIds = new Set<number>();
  if (fileNodeId !== undefined) {
    const incoming = store.getIncomingEdges(fileNodeId);
    for (const edge of incoming) {
      const ref = store.getNodeRef(edge.source_node_id);
      if (!ref || ref.nodeType !== 'file') continue;
      importerFileIds.add(ref.refId);
    }
  }

  const namePattern = buildWordBoundaryRegex(targetSymbol.name);
  const out: TestReference[] = [];

  for (const cand of candidates) {
    // Tests promoted via graph `test_covers` edges are already authoritative —
    // keep them as direct_invocation.
    if (cand.edge_type === 'test_covers') {
      out.push({ ...cand, confidence: 'direct_invocation' });
      continue;
    }
    // Tests matched by a route URIs are authoritative too — the test calls the
    // endpoint this symbol handles even though there is no import edge.
    if (cand.edge_type === 'route_match') {
      out.push({ ...cand, confidence: cand.confidence ?? 'import_and_call' });
      continue;
    }

    const file = store.getFile(cand.test_file);
    if (!file) continue;

    let confidence: TestsForConfidence | undefined;
    let line: number | undefined;
    let enclosing: { symbolId: string; name: string; line: number } | undefined;

    if (directFileIds.has(file.id)) {
      confidence = 'direct_invocation';
    }

    // Look for textual mention on disk. This is the symbol-level filter that
    // distinguishes "test file imports the source" from "test file actually
    // exercises this symbol".
    const lineHit = projectRoot
      ? findFirstMatchingLine(projectRoot, cand.test_file, namePattern)
      : undefined;
    if (lineHit !== undefined) {
      line = lineHit;
      enclosing = findEnclosingTestBlock(store, file.id, lineHit);
      if (confidence === undefined) {
        confidence = importerFileIds.has(file.id) ? 'import_and_call' : 'text_match';
      }
    } else if (confidence === 'direct_invocation') {
      // Direct graph edge but no text hit (e.g. minified or transpiled) —
      // still high-confidence.
    } else if (importerFileIds.has(file.id)) {
      // Importer but no name in body and no graph edge — most likely a
      // tangential import; do not include in default output.
      continue;
    } else {
      // No signal at all.
      continue;
    }

    out.push({
      test_file: cand.test_file,
      symbol_id: enclosing?.symbolId ?? cand.symbol_id,
      test_name: enclosing?.name ?? cand.test_name,
      line: enclosing?.line ?? line ?? cand.line,
      edge_type: cand.edge_type,
      confidence,
    });
  }

  return out;
}

function buildWordBoundaryRegex(name: string): RegExp {
  const escaped = name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  return new RegExp(`\\b${escaped}\\b`);
}

/* ── Lazy, cached test-file reader ────────────────────────────────────
 * Strategies 3/4 and the symbol-level line lookup used to read every test
 * file from disk on every get_tests_for call. Lines are now read lazily per
 * file and cached by (mtimeMs, size), so repeated calls (and the line lookup
 * after a route/text hit) reuse the same content and any edited file is
 * re-read. The cache is bounded (FIFO eviction) and holds lines only, never
 * the whole file string twice.
 */
interface CachedTestFileLines {
  mtimeMs: number;
  size: number;
  lines: string[];
}
const TEST_FILE_CACHE_MAX = 512;
const testFileLinesCache = new Map<string, CachedTestFileLines>();

function readCachedFileLines(abs: string): string[] | null {
  let stat: fs.Stats;
  try {
    stat = fs.statSync(abs);
  } catch {
    testFileLinesCache.delete(abs);
    return null;
  }
  const cached = testFileLinesCache.get(abs);
  if (cached && cached.mtimeMs === stat.mtimeMs && cached.size === stat.size) {
    return cached.lines;
  }
  let content: string;
  try {
    content = fs.readFileSync(abs, 'utf8');
  } catch {
    testFileLinesCache.delete(abs);
    return null;
  }
  const lines = content.split(/\r?\n/);
  if (testFileLinesCache.size >= TEST_FILE_CACHE_MAX) {
    const oldest = testFileLinesCache.keys().next().value;
    if (oldest !== undefined) testFileLinesCache.delete(oldest);
  }
  testFileLinesCache.set(abs, { mtimeMs: stat.mtimeMs, size: stat.size, lines });
  return lines;
}

/**
 * Stream the file on disk looking for the first line that matches `pattern`.
 * Returns the 1-based line number, or undefined if no match / file missing.
 */
function findFirstMatchingLine(
  projectRoot: string,
  relPath: string,
  pattern: RegExp,
): number | undefined {
  const abs = path.isAbsolute(relPath) ? relPath : path.join(projectRoot, relPath);
  const lines = readCachedFileLines(abs);
  if (!lines) return undefined;
  for (let i = 0; i < lines.length; i++) {
    if (pattern.test(lines[i])) return i + 1;
  }
  return undefined;
}

/**
 * Map a 1-based line number inside a test file to the enclosing
 * describe/it/test block by walking indexed symbols in that file.
 * Returns the innermost (smallest) symbol that contains the line.
 */
function findEnclosingTestBlock(
  store: Store,
  fileId: number,
  line: number,
): { symbolId: string; name: string; line: number } | undefined {
  const symbols = store.getSymbolsByFile(fileId);
  let best: SymbolRow | undefined;
  let bestSpan = Number.POSITIVE_INFINITY;

  for (const s of symbols) {
    const start = s.line_start;
    const end = s.line_end;
    if (start == null || end == null) continue;
    if (line < start || line > end) continue;
    const span = end - start;
    if (span < bestSpan) {
      bestSpan = span;
      best = s;
    }
  }

  if (!best) return undefined;
  return { symbolId: best.symbol_id, name: best.name, line: best.line_start ?? line };
}

const TEST_PATTERNS = [
  /\.test\.[jt]sx?$/,
  /\.spec\.[jt]sx?$/,
  /_test\.py$/,
  /test_\w+\.py$/,
  /Test\.php$/,
  /tests?\//,
  /__tests__\//,
];

function isTestFile(filePath: string): boolean {
  return TEST_PATTERNS.some((re) => re.test(filePath));
}
