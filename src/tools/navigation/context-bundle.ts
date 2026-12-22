/**
 * get_context_bundle — symbol source + import dependencies + optional callers,
 * packed within a token budget. Deduplicates shared imports for batch queries.
 */
import fs from 'node:fs';
import path from 'node:path';
import { err, ok } from 'neverthrow';
import type { FileRow, Store, SymbolRow } from '../../db/store.js';
import { notFound, type TraceMcpResult } from '../../errors.js';
import type { AssembledItem, ContextItem, DetailLevel } from '../../scoring/assembly.js';
import {
  assembleStructuredContext,
  renderStructuredContext,
} from '../../scoring/structured-assembly.js';
import { readByteRange } from '../../utils/source-reader.js';
import { estimateTokens } from '../../utils/token-counter.js';
import { resolveSymbolFlexible } from '../shared/resolve.js';

/** Import-category edge types to follow for dependency resolution */
const IMPORT_EDGES = new Set(['esm_imports', 'imports', 'py_imports', 'py_reexports']);

/**
 * A whole-file wrapper (`__module__`, `<module>`, markdown note) is a pointer
 * to the file, not a symbol body worth shipping in a review bundle. Above this
 * size it yields to a signature pointer — otherwise an import-line change in a
 * 6k-token test file ships the entire test file (hono#5288: 1.4k → 7k tokens).
 */
const WRAPPER_FULL_SOURCE_MAX_TOKENS = 500;

/** Call/reference edge types for caller resolution */
const CALL_EDGES = new Set([
  'calls',
  'references',
  'dispatches',
  'routes_to',
  'validates_with',
  'nest_injects',
  'graphql_resolves',
]);

interface BundleSymbolItem {
  symbol_id: string;
  name: string;
  kind: string;
  file: string;
  line: number | null;
  /**
   * Whether the assembled context actually carries this symbol's body
   * ('full'), a signature-only fallback, or neither. TRA-1100: before this
   * field existed, a consumer could only tell that a symbol was *listed*,
   * not whether its body survived assembly — which is exactly how the
   * TRA-1090 bare-`require` regression measured 100% "readable" on bundles
   * that carried no source at all.
   *
   * Measured cost (o200k, code review 2026-09-07): +4 tokens per item for
   * 'full', +5 for 'no_source' or 'signature_only' — negligible next to the
   * body text this field describes.
   */
  detail: DetailLevel;
}

/**
 * Tells a caller what did not fit instead of leaving it to infer from
 * `detail` and missing entries. Requested changed symbols get an explicit
 * per-symbol entry when they arrive without a full body; the dependency and
 * caller groups get counts so a large neighbor set does not bloat the payload.
 */
interface BundleOmittedItem {
  symbol_id: string;
  name: string;
  kind: string;
  file: string;
  line: number | null;
  detail: DetailLevel | 'dropped';
  reason: 'budget' | 'include_bodies_disabled' | 'missing_source' | 'container_elided';
  /** Estimated tokens the full body would have cost, when the source exists. */
  body_tokens?: number;
}

interface BundleGroupCoverage {
  requested: number;
  full: number;
  degraded: number;
  dropped: number;
}

interface BundleCoverage {
  primary: BundleGroupCoverage & { omitted: BundleOmittedItem[] };
  dependencies: BundleGroupCoverage;
  callers: BundleGroupCoverage;
}

/** Budget packing policy for `getContextBundle`. */
export type BundleFocus = 'symbols' | 'balanced';

interface ContextBundleResult {
  primary: BundleSymbolItem[];
  dependencies: BundleSymbolItem[];
  callers: BundleSymbolItem[];
  totalTokens: number;
  truncated: boolean;
  coverage: BundleCoverage;
  content?: string; // markdown output when output_format = 'markdown'
}

/** Cache for batched file reads — avoids re-opening the same file for each symbol */
class FileReadCache {
  private cache = new Map<number, string | null>();

  constructor(private rootPath: string) {}

  readSymbolSource(sym: SymbolRow, file: FileRow): string | undefined {
    let buf = this.cache.get(file.id);
    if (buf === undefined) {
      try {
        // TRA-1090: this was a bare `require('node:fs')`. It worked in the
        // shipped build (createRequire banner) and under vitest (which defines
        // `require` in every module it transforms), but any real-ESM consumer —
        // the benchmarks under tsx, `pnpm serve` — threw ReferenceError into
        // the catch below and got a bundle with no source at all, silently.
        const absPath = path.resolve(this.rootPath, file.path);
        buf = fs.readFileSync(absPath, 'utf8');
      } catch {
        buf = null;
      }
      this.cache.set(file.id, buf);
    }
    if (!buf || sym.byte_start == null || sym.byte_end == null) return undefined;
    if (file.gitignored) return '[gitignored]';
    return buf.slice(sym.byte_start, sym.byte_end);
  }
}

function readSource(sym: SymbolRow, file: FileRow, rootPath: string): string | undefined {
  try {
    const absPath = path.resolve(rootPath, file.path);
    return readByteRange(absPath, sym.byte_start, sym.byte_end, !!file.gitignored) ?? undefined;
  } catch {
    return undefined;
  }
}

function _toContextItem(
  sym: SymbolRow,
  file: FileRow,
  rootPath: string,
  score: number,
): ContextItem {
  return {
    id: sym.symbol_id,
    score,
    source: readSource(sym, file, rootPath),
    signature: sym.signature ?? undefined,
    metadata: `[${sym.kind}] ${sym.fqn ?? sym.name} — ${file.path}`,
  };
}

function toContextItemCached(
  sym: SymbolRow,
  file: FileRow,
  cache: FileReadCache,
  score: number,
  signatureOnly: boolean,
): ContextItem {
  return {
    id: sym.symbol_id,
    score,
    source: signatureOnly ? undefined : cache.readSymbolSource(sym, file),
    signature: sym.signature ?? undefined,
    metadata: `[${sym.kind}] ${sym.fqn ?? sym.name} — ${file.path}`,
  };
}

/**
 * TRA-1141: is this symbol's source already inside another one we are emitting?
 *
 * `__module__:foo` spans the whole file and `note:Readme` spans the whole
 * document, so asking for one of those together with the functions or headings
 * inside it shipped the same bytes twice. Changed-symbol callers (review
 * bundles, `bench-pr-context`) hit this on every commit that touches top-level
 * code. The container is kept — its text is a superset — and the contained
 * entry stays in the reported symbol list, just without a second copy of the
 * source. Equal spans keep the earlier entry.
 */
function containerIndexOf(
  entries: Array<{ sym: SymbolRow }>,
  i: number,
  skip?: (j: number) => boolean,
): number {
  const e = entries[i].sym;
  if (e.byte_start == null || e.byte_end == null) return -1;
  // The *tightest* container, not the first one found: with class ⊇ method ⊇
  // helper all requested, naming the class as the helper's container would hide
  // the method from the chain, and the restore pass below would put helper and
  // method back in the same round — shipping the helper twice.
  let best = -1;
  let bestSpan = Number.POSITIVE_INFINITY;
  entries.forEach(({ sym: o }, j) => {
    if (j === i || o.file_id !== e.file_id) return;
    if (skip?.(j)) return;
    if (o.byte_start == null || o.byte_end == null) return;
    if (o.byte_start > e.byte_start || o.byte_end < e.byte_end) return;
    const sameSpan = o.byte_start === e.byte_start && o.byte_end === e.byte_end;
    if (sameSpan && j > i) return;
    const span = o.byte_end - o.byte_start;
    if (span < bestSpan) {
      best = j;
      bestSpan = span;
    }
  });
  return best;
}

/**
 * A synthetic whole-file wrapper (`__module__`, `<module>`, a markdown note
 * node) spans the entire file. When such a wrapper is requested *together with*
 * a smaller symbol inside it — the changed-symbol review bundle's normal shape
 * — emitting the wrapper means shipping the whole file for one changed
 * function. With the priority budget that turns a small PR into a costlier one
 * than reading every touched file (hono test files alone went from 1.4k to
 * 7k tokens). The wrapper stays listed as a signature pointer; the contained
 * changed symbols carry the actual bytes.
 */
function isWholeFileWrapper(sym: SymbolRow, file: FileRow): boolean {
  if (isWholeFileContainer(sym)) return true;
  if (sym.byte_start !== 0) return false;
  if (file.byte_length == null || (sym.byte_end ?? 0) < file.byte_length) return false;
  return (
    sym.symbol_id.includes('::__module__#') ||
    sym.symbol_id.includes('::<module>#') ||
    file.language === 'markdown'
  );
}

function isContainedInAnother(entries: Array<{ sym: SymbolRow }>, i: number): boolean {
  return containerIndexOf(entries, i) >= 0;
}

/**
 * The mirror of the rule above, for the direction it does not cover: a class
 * that surfaces as a *dependency* of its own method, while that method is the
 * primary, contains the primary rather than being contained by it — so nothing
 * above catches it and both bodies ship. Found in review of this change.
 *
 * The primary wins, always: it is what the caller asked for and it is assembled
 * at the highest priority, so downgrading it on the strength of a lower-priority
 * entry that the budget may yet truncate would risk losing it outright.
 */
function containsAny(sym: SymbolRow, others: Array<{ sym: SymbolRow }>): boolean {
  if (sym.byte_start == null || sym.byte_end == null) return false;
  return others.some(({ sym: o }) => {
    if (o.file_id !== sym.file_id || o.symbol_id === sym.symbol_id) return false;
    if (o.byte_start == null || o.byte_end == null) return false;
    return sym.byte_start <= o.byte_start && sym.byte_end >= o.byte_end;
  });
}

/**
 * A `__module__:foo` namespace spans its whole file. As a *primary* that is
 * what the caller asked for, but as a dependency or a caller it means "this
 * file mentions your symbol somewhere" — and inlining a whole test file to say
 * so cost more than the review's entire baseline (axios#11039). It stays listed.
 *
 * Spanning the file is not enough on its own: a one-function file's function
 * spans it too, and its body is exactly what the caller wants. What marks a
 * wrapper is that the indexer synthesised it to stand for the file, which the
 * four plugins that create one all record as `metadata.synthetic`
 * (TypeScript/Vue/Astro's `__module__:x`, Python's `x.<module>`). Markdown
 * documents are wrappers too but never reach here — the language check above
 * has already caught them.
 *
 * Suggested in review, replacing a match on those symbols' names: the flag is
 * already in the row, and no real symbol can collide with it.
 */
function isWholeFileContainer(sym: SymbolRow): boolean {
  if (sym.byte_start !== 0) return false;
  try {
    return (JSON.parse(sym.metadata ?? '{}') as { synthetic?: boolean }).synthetic === true;
  } catch {
    return false;
  }
}

function toBundleItem(sym: SymbolRow, file: FileRow, detail: DetailLevel): BundleSymbolItem {
  return {
    symbol_id: sym.symbol_id,
    name: sym.name,
    kind: sym.kind,
    file: file.path,
    line: sym.line_start,
    detail,
  };
}

export function getContextBundle(
  store: Store,
  rootPath: string,
  opts: {
    symbolIds: string[];
    fqn?: string;
    includeCallers?: boolean;
    tokenBudget?: number;
    /** Alias for `tokenBudget` (the MCP tool exposes `max_tokens`). */
    maxTokens?: number;
    /** Include full source bodies (default true). False returns signatures/metadata only. */
    includeBodies?: boolean;
    /**
     * Budget packing policy. `'symbols'` (default) spends the budget on the
     * requested symbol bodies first and gives dependencies/callers only what
     * is left; `'balanced'` keeps the legacy weighted split.
     */
    focus?: BundleFocus;
    outputFormat?: 'json' | 'markdown';
  },
): TraceMcpResult<ContextBundleResult> {
  const budget = opts.tokenBudget ?? opts.maxTokens ?? 8000;
  const includeCallers = opts.includeCallers ?? false;
  const includeBodies = opts.includeBodies ?? true;
  const focus = opts.focus ?? 'symbols';
  const allocation = focus === 'balanced' ? 'weighted' : 'priority';
  const fullFirst = focus !== 'balanced';

  // Resolve primary symbols
  const ids = opts.symbolIds.length > 0 ? opts.symbolIds : [];
  if (ids.length === 0 && opts.fqn) {
    const sym = store.getSymbolByFqn(opts.fqn);
    if (sym) ids.push(sym.symbol_id);
  }

  if (ids.length === 0) {
    return err({
      code: 'VALIDATION_ERROR' as const,
      message: 'Provide symbol_id, symbol_ids, or fqn',
    });
  }

  const primarySymbols: Array<{ sym: SymbolRow; file: FileRow }> = [];
  for (const id of ids) {
    // TRA-1660: same natural-input tolerance as get_symbol — absolute file
    // parts fold to relative, kind-less `file::Name` resolves when unique.
    const resolved = resolveSymbolFlexible(store, rootPath, id);
    if (resolved.status === 'ambiguous') {
      return err(notFound(id, resolved.candidates, 'unknown_symbol'));
    }
    if (resolved.status === 'miss') {
      return err(notFound(id, undefined, 'unknown_symbol'));
    }
    primarySymbols.push({ sym: resolved.symbol, file: resolved.file });
  }

  // Get node IDs for primaries
  const primaryInternalIds = primarySymbols.map((p) => p.sym.id);
  const primaryNodeMap = store.getNodeIdsBatch('symbol', primaryInternalIds);
  const primaryNodeIds = primaryInternalIds
    .map((id) => primaryNodeMap.get(id))
    .filter((n): n is number => n != null);

  // Collect import dependencies (deduplicated across all primaries)
  const seenDepIds = new Set(primaryInternalIds);
  const depNodeIds: number[] = [];

  for (const nodeId of primaryNodeIds) {
    const edges = store.getOutgoingEdges(nodeId);
    for (const edge of edges) {
      if (!IMPORT_EDGES.has(edge.edge_type_name)) continue;
      depNodeIds.push(edge.target_node_id);
    }
  }

  // Resolve dep nodes to symbols
  const depSymbols: Array<{ sym: SymbolRow; file: FileRow }> = [];
  if (depNodeIds.length > 0) {
    const uniqueDepNodeIds = [...new Set(depNodeIds)];
    const nodeRefs = store.getNodeRefsBatch(uniqueDepNodeIds);
    const symbolRefIds: number[] = [];
    const fileRefIds: number[] = [];

    for (const [, ref] of nodeRefs) {
      if (ref.nodeType === 'symbol') symbolRefIds.push(ref.refId);
      else if (ref.nodeType === 'file') fileRefIds.push(ref.refId);
    }

    // Resolve symbol-type deps
    if (symbolRefIds.length > 0) {
      const symMap = store.getSymbolsByIds(symbolRefIds);
      const fIds = [...new Set([...symMap.values()].map((s) => s.file_id))];
      const fMap = store.getFilesByIds(fIds);

      for (const [, sym] of symMap) {
        if (seenDepIds.has(sym.id)) continue;
        seenDepIds.add(sym.id);
        const file = fMap.get(sym.file_id);
        if (file) depSymbols.push({ sym, file });
      }
    }

    // For file-type deps, grab their top-level exported symbols (batched)
    if (fileRefIds.length > 0) {
      const depFileMap = store.getFilesByIds(fileRefIds);
      // TRA-1005: chunk — one `IN (?,...)` over the full array tops
      // SQLITE_MAX_VARIABLE_NUMBER (32766), and the spread trips V8's
      // argument ceiling (~65k).
      const allFileSyms: SymbolRow[] = [];
      const CHUNK = 900;
      for (let i = 0; i < fileRefIds.length; i += CHUNK) {
        const chunk = fileRefIds.slice(i, i + CHUNK);
        const placeholders = chunk.map(() => '?').join(',');
        const rows = store.db
          .prepare(`SELECT * FROM symbols WHERE file_id IN (${placeholders}) AND parent_id IS NULL`)
          .all(...chunk) as SymbolRow[];
        for (const row of rows) allFileSyms.push(row);
      }
      for (const sym of allFileSyms) {
        if (seenDepIds.has(sym.id)) continue;
        seenDepIds.add(sym.id);
        const file = depFileMap.get(sym.file_id);
        if (file) depSymbols.push({ sym, file });
      }
    }
  }

  // Optionally collect callers
  const callerSymbols: Array<{ sym: SymbolRow; file: FileRow }> = [];
  if (includeCallers) {
    const callerNodeIds: number[] = [];
    for (const nodeId of primaryNodeIds) {
      const edges = store.getIncomingEdges(nodeId);
      for (const edge of edges) {
        if (!CALL_EDGES.has(edge.edge_type_name)) continue;
        callerNodeIds.push(edge.source_node_id);
      }
    }

    if (callerNodeIds.length > 0) {
      const uniqueCallerNodeIds = [...new Set(callerNodeIds)];
      const nodeRefs = store.getNodeRefsBatch(uniqueCallerNodeIds);
      const symbolRefIds = [...nodeRefs.values()]
        .filter((r) => r.nodeType === 'symbol')
        .map((r) => r.refId);

      if (symbolRefIds.length > 0) {
        const symMap = store.getSymbolsByIds(symbolRefIds);
        const fIds = [...new Set([...symMap.values()].map((s) => s.file_id))];
        const fMap = store.getFilesByIds(fIds);

        for (const [, sym] of symMap) {
          if (seenDepIds.has(sym.id)) continue;
          seenDepIds.add(sym.id);
          const file = fMap.get(sym.file_id);
          if (file) callerSymbols.push({ sym, file });
        }
      }
    }
  }

  // Assemble within token budget using structured assembly
  // Use file read cache to avoid re-reading the same file for multiple symbols
  const fileCache = new FileReadCache(rootPath);

  // Primary symbols get full source, unless an enclosing primary already
  // carries their bytes (TRA-1141) — then the container alone is emitted.
  // Whole-file wrappers inside a set that already names a contained symbol are
  // the inverse: keep the wrapped changed symbols, demote the wrapper.
  const primaryWholeFile = primarySymbols.map((p) => isWholeFileWrapper(p.sym, p.file));
  const spanBytes = (sym: SymbolRow): number =>
    sym.byte_start != null && sym.byte_end != null ? sym.byte_end - sym.byte_start : 0;
  const elidedContainers = new Set<number>();
  primarySymbols.forEach((p, i) => {
    if (!primaryWholeFile[i] || spanBytes(p.sym) === 0) return;
    const contained = primarySymbols.filter(
      (o, j) =>
        j !== i &&
        o.sym.file_id === p.sym.file_id &&
        o.sym.byte_start != null &&
        o.sym.byte_end != null &&
        o.sym.byte_start >= p.sym.byte_start! &&
        o.sym.byte_end <= p.sym.byte_end! &&
        (o.sym.byte_start > p.sym.byte_start! || o.sym.byte_end < p.sym.byte_end!),
    );
    // Keep a small wrapper when it is essentially the same bytes as the
    // contained changed symbols (e.g. a one-function file): the wrapper body
    // gives both symbols their bytes in one copy. A wrapper far larger than the
    // changed members — or any whole-file wrapper larger than a small file —
    // is a whole-file dump: demote it, keep the members.
    const containedBytes = contained.reduce((sum, o) => sum + spanBytes(o.sym), 0);
    const wrapperSource = fileCache.readSymbolSource(p.sym, p.file);
    const wrapperTokens = wrapperSource ? estimateTokens(wrapperSource) : 0;
    const largerThanMembers = contained.length > 0 && spanBytes(p.sym) > containedBytes * 2;
    if (largerThanMembers || wrapperTokens > WRAPPER_FULL_SOURCE_MAX_TOKENS) {
      elidedContainers.add(i);
    }
  });
  const primaryContainer = primarySymbols.map((_, i) =>
    containerIndexOf(primarySymbols, i, (j) => elidedContainers.has(j)),
  );
  const buildPrimaryItems = (dropped: Set<number>): ContextItem[] =>
    primarySymbols
      .map((p, i) =>
        dropped.has(i)
          ? null
          : toContextItemCached(
              p.sym,
              p.file,
              fileCache,
              1.0 - i * 0.01,
              !includeBodies || elidedContainers.has(i),
            ),
      )
      .filter((x): x is ContextItem => x !== null);
  // Dependencies: top N get full source, rest get signature-only (lazy loading)
  // This avoids reading source for deps that will be truncated by the assembler anyway
  const MAX_FULL_SOURCE_DEPS = 10;
  // A dep/caller inside a primary's span is downgraded to signature-only rather
  // than dropped: the pointer is still worth having, the duplicated body is not.
  // Same for prose: a markdown document that mentions the symbol is a wikilink
  // edge, not code that can break, and inlining the whole document was 32% of
  // the worst prompt in the PR benchmark (got#2379). It stays in the list.
  // Containment is checked against everything the bundle emits, not just the
  // primaries: a class and its own method both landing in `callers` shipped the
  // method's body twice as well.
  const emitted = [...primarySymbols, ...depSymbols, ...callerSymbols];
  const signatureOnly = (
    e: { sym: SymbolRow; file: FileRow },
    i: number,
    unionOffset: number,
  ): boolean =>
    !includeBodies ||
    i >= MAX_FULL_SOURCE_DEPS ||
    e.file.language === 'markdown' ||
    isWholeFileContainer(e.sym) ||
    isContainedInAnother(emitted, unionOffset + i) ||
    containsAny(e.sym, primarySymbols);
  const depSignatureOnly = depSymbols.map((d, i) => signatureOnly(d, i, primarySymbols.length));
  const callerSignatureOnly = callerSymbols.map((c, i) =>
    signatureOnly(c, i, primarySymbols.length + depSymbols.length),
  );
  const depItems: ContextItem[] = depSymbols.map((d, i) =>
    toContextItemCached(d.sym, d.file, fileCache, 0.8 - i * 0.005, depSignatureOnly[i]),
  );
  const callerItems: ContextItem[] = callerSymbols.map((c, i) =>
    toContextItemCached(c.sym, c.file, fileCache, 0.6 - i * 0.005, callerSignatureOnly[i]),
  );

  let dropped = new Set(primarySymbols.map((_, i) => i).filter((i) => primaryContainer[i] >= 0));
  let assembled = assembleStructuredContext({
    primary: buildPrimaryItems(dropped),
    dependencies: depItems,
    callers: callerItems,
    typeContext: [],
    totalBudget: budget,
    allocation,
    fullFirst,
  });

  // Dropping a member in favour of its container is only free while the
  // container's body actually survives assembly. When the budget reduces the
  // container to a signature, the member is the one thing that could still have
  // fitted — so it goes back in and the bundle is assembled again. Without
  // this, deduplication costs changed-symbol coverage on exactly the PRs where
  // a small changed function lives in a file too large to ship whole.
  //
  // One level at a time, outermost first: restoring a whole chain at once would
  // put a member back alongside an ancestor that then ships in full, which is
  // the duplication this change exists to remove. Found in review.
  const shipped = (items: AssembledItem[]): Set<string> =>
    new Set(items.filter((item) => item.detail === 'full').map((item) => item.id));
  const ancestorsOf = (i: number): number[] => {
    const chain: number[] = [];
    let at = i;
    while (primaryContainer[at] >= 0 && chain.length <= primarySymbols.length) {
      at = primaryContainer[at];
      chain.push(at);
    }
    return chain;
  };
  for (let pass = 0; pass < primarySymbols.length; pass++) {
    const full = shipped(assembled.primary);
    const uncovered = [...dropped].filter(
      (i) =>
        !ancestorsOf(i).some((a) => !dropped.has(a) && full.has(primarySymbols[a].sym.symbol_id)),
    );
    if (uncovered.length === 0) break;
    const stillDropped = new Set(uncovered);
    const outermostUncovered = uncovered.filter(
      (i) => !ancestorsOf(i).some((a) => stillDropped.has(a)),
    );
    if (outermostUncovered.length === 0) break;
    dropped = new Set([...dropped].filter((i) => !outermostUncovered.includes(i)));
    assembled = assembleStructuredContext({
      primary: buildPrimaryItems(dropped),
      dependencies: depItems,
      callers: callerItems,
      typeContext: [],
      totalBudget: budget,
      allocation,
      fullFirst,
    });
  }

  // Assembly can drop an item entirely under budget pressure (tryAssemble
  // returns null when even signature_only doesn't fit). The returned groups
  // must reflect exactly what assembly produced — a count-based slice of the
  // pre-assembly list silently disagrees with `content` whenever a middle
  // item is dropped while a later one survives.
  const primaryById = new Map(primarySymbols.map((p) => [p.sym.symbol_id, p] as const));
  const depById = new Map(depSymbols.map((d) => [d.sym.symbol_id, d] as const));
  const callerById = new Map(callerSymbols.map((c) => [c.sym.symbol_id, c] as const));

  const fromAssembled = (
    items: AssembledItem[],
    byId: Map<string, { sym: SymbolRow; file: FileRow }>,
  ): BundleSymbolItem[] => {
    const out: BundleSymbolItem[] = [];
    for (const item of items) {
      const entry = byId.get(item.id);
      if (entry) out.push(toBundleItem(entry.sym, entry.file, item.detail));
    }
    return out;
  };

  // A primary dropped as contained (TRA-1141) is not in `assembled.primary` at
  // all, but its bytes did ship — inside the ancestor that replaced it, whose
  // `detail` is therefore its own. That is the *nearest emitted* ancestor, not
  // the topmost one: after the restore loop above converges, an inner symbol
  // can be covered by a middle ancestor while the outermost was reduced to a
  // signature, and reporting the outermost's detail would under-claim a body
  // that is in `content`. `ancestorsOf` is ordered nearest-first. Found in
  // review, in the opposite direction to the first delivery-honesty bug.
  const primaryDetailById = new Map(assembled.primary.map((item) => [item.id, item.detail]));
  const containedPrimaries: BundleSymbolItem[] = [];
  primarySymbols.forEach((p, i) => {
    if (!dropped.has(i)) return;
    const carrier = ancestorsOf(i).find((a) => !dropped.has(a));
    if (carrier === undefined) return;
    const detail = primaryDetailById.get(primarySymbols[carrier].sym.symbol_id);
    if (detail) containedPrimaries.push(toBundleItem(p.sym, p.file, detail));
  });

  const primaryResult = [...fromAssembled(assembled.primary, primaryById), ...containedPrimaries];
  const dependenciesResult = fromAssembled(assembled.dependencies, depById);
  const callersResult = fromAssembled(assembled.callers, callerById);

  const groupCoverage = (requested: number, delivered: BundleSymbolItem[]): BundleGroupCoverage => {
    const full = delivered.filter((item) => item.detail === 'full').length;
    return {
      requested,
      full,
      degraded: delivered.length - full,
      dropped: Math.max(0, requested - delivered.length),
    };
  };

  // Per requested symbol: did its body ship, and if not, why? Dropped
  // container members inherit the carrier's detail just like the returned
  // primary list does, so the coverage record cannot disagree with `primary`.
  const primaryOmitted: BundleOmittedItem[] = [];
  primarySymbols.forEach((p, i) => {
    let detail: DetailLevel | 'dropped';
    if (dropped.has(i)) {
      const carrier = ancestorsOf(i).find((a) => !dropped.has(a));
      detail =
        (carrier !== undefined
          ? primaryDetailById.get(primarySymbols[carrier].sym.symbol_id)
          : undefined) ?? 'dropped';
    } else {
      detail = primaryDetailById.get(p.sym.symbol_id) ?? 'dropped';
    }
    if (detail === 'full') return;
    const source = includeBodies ? fileCache.readSymbolSource(p.sym, p.file) : undefined;
    const reason: BundleOmittedItem['reason'] = elidedContainers.has(i)
      ? 'container_elided'
      : !includeBodies
        ? 'include_bodies_disabled'
        : source !== undefined
          ? 'budget'
          : 'missing_source';
    primaryOmitted.push({
      symbol_id: p.sym.symbol_id,
      name: p.sym.name,
      kind: p.sym.kind,
      file: p.file.path,
      line: p.sym.line_start,
      detail,
      reason,
      ...(source !== undefined ? { body_tokens: estimateTokens(source) } : {}),
    });
  });

  const coverage: BundleCoverage = {
    primary: {
      ...groupCoverage(primarySymbols.length, primaryResult),
      omitted: primaryOmitted,
    },
    dependencies: groupCoverage(depSymbols.length, dependenciesResult),
    callers: groupCoverage(callerSymbols.length, callersResult),
  };

  const result: ContextBundleResult = {
    primary: primaryResult,
    dependencies: dependenciesResult,
    callers: callersResult,
    totalTokens: assembled.totalTokens,
    truncated: assembled.truncated || primaryOmitted.some((o) => o.reason === 'budget'),
    coverage,
  };

  if (opts.outputFormat === 'markdown') {
    result.content = renderStructuredContext(assembled);
  }

  return ok(result);
}
