/**
 * Cross-tool `detail_level` knob.
 *
 * Borrowed wholesale from CRG v2.2.1 — adding `detail_level="minimal"` to the
 * 8 most-used tools cut their default output by 40-60% in real workflows.
 * The full payload is rarely what an agent needs; most calls are followed
 * immediately by `get_symbol`, so the first hop only needs enough to pick a
 * candidate.
 *
 * "minimal" — bare-essential fields, no scores/signatures/freshness metadata.
 *             Pick a target by name + file:line, then escalate to a deeper
 *             call if needed.
 * "default" — current behaviour. Project-friendly fields, no DB internals.
 * "full"    — everything we expose at runtime, including hints/scores.
 *             Reserved for tools that want to differentiate; for most tools
 *             "default" already means "full".
 *
 * Tools that opt in:
 *   1. Add `detail_level: DetailLevelSchema` to their Zod schema.
 *   2. Pull `detail_level` out of args.
 *   3. Run their projected response through `compactSearchItems` /
 *      `compactOutlineSymbols` / etc. — the `compact*` helpers in this file.
 *
 * Each helper is type-narrowed and field-explicit on purpose: a generic
 * "drop these keys" helper makes minimal-mode behaviour invisible at the
 * call site. Inline projections keep the contract obvious in code review.
 */
import { z } from 'zod';

export type DetailLevel = 'minimal' | 'default' | 'full';

export const DetailLevelSchema = z
  .enum(['minimal', 'default', 'full'])
  .optional()
  .describe(
    'Output verbosity. "minimal" saves ~40-60% tokens (drops scores, fqn, signatures, summaries). Use to pick a candidate before get_symbol. Default: "default".',
  );

export function isMinimal(level: DetailLevel | undefined): boolean {
  return level === 'minimal';
}

// ─── Search results ───────────────────────────────────────────────────────

export interface SearchItemFull {
  symbol_id: string;
  name: string;
  kind: string;
  fqn?: string;
  signature?: string;
  summary?: string;
  file: string;
  line: number | null | undefined;
  score?: number;
  decorators?: string[];
  [key: string]: unknown;
}

export interface SearchItemMinimal {
  name: string;
  kind: string;
  file: string;
  line: number | null | undefined;
}

export function compactSearchItems(items: SearchItemFull[]): SearchItemMinimal[] {
  return items.map((it) => ({
    name: it.name,
    kind: it.kind,
    file: it.file,
    line: it.line,
  }));
}

// ─── Outline symbols ──────────────────────────────────────────────────────

export interface OutlineSymbolFull {
  symbolId: string;
  name: string;
  kind: string;
  signature?: string | null;
  lineStart?: number | null;
  lineEnd?: number | null;
  [key: string]: unknown;
}

export interface OutlineSymbolMinimal {
  name: string;
  kind: string;
  line: number | null | undefined;
}

// Accept any row carrying the fields we actually read, so both OutlineSymbolFull
// (index-signature shape) and FileOutlineSymbol (the get_outline result row) pass
// without an unsafe cast.
export function compactOutlineSymbols(
  symbols: ReadonlyArray<{ name: string; kind: string; lineStart?: number | null }>,
): OutlineSymbolMinimal[] {
  return symbols.map((s) => ({
    name: s.name,
    kind: s.kind,
    line: s.lineStart ?? null,
  }));
}

// ─── Find-usages references ───────────────────────────────────────────────

export interface UsageRefFull {
  edge_type?: string;
  resolution_tier?: string;
  symbol?: {
    name?: string;
    kind?: string;
    signature?: string;
    line_start?: number | null;
    symbol_id?: string;
  };
  file: string;
  [key: string]: unknown;
}

export interface UsageRefMinimal {
  file: string;
  line: number | null | undefined;
  name: string | undefined;
}

export function compactUsageRefs(refs: UsageRefFull[]): UsageRefMinimal[] {
  return refs.map((r) => ({
    file: r.file,
    line: r.symbol?.line_start ?? null,
    name: r.symbol?.name,
  }));
}

// ─── Feature/task context items (source-bearing) ──────────────────────────
// get_feature_context and get_task_context share the same item shape
// (symbolId, name, kind, fqn, filePath, score, detail, content, tokens).
// Minimal drops the ranking/type metadata but keeps the source snippet —
// that's the whole point of these two tools.

export interface ContextItemFull {
  name: string;
  filePath?: string;
  file?: string;
  content?: string;
  tokens?: number;
  [key: string]: unknown;
}

export interface ContextItemMinimal {
  name: string;
  file: string;
  content: string;
  tokens: number | undefined;
}

export function compactContextItems(items: ReadonlyArray<ContextItemFull>): ContextItemMinimal[] {
  return items.map((it) => ({
    name: it.name,
    file: it.filePath ?? it.file ?? '',
    content: it.content ?? '',
    tokens: it.tokens,
  }));
}

// ─── Brief shapes (identity-preserving) ───────────────────────────────────
// The `minimal` projections above are the legacy contract and deliberately
// drop symbol identifiers. That makes the first hop cheap but forces an extra
// search to recover the id when the agent wants to escalate. The `brief`
// helpers keep the identifier (`symbol_id` / `symbolId`) while still dropping
// heavy fields (fqn/signature/summary/score/content), so follow-up calls like
// `get_symbol(symbol_id)` work directly without a second lookup.

export interface BriefSearchItem {
  symbol_id: string;
  name: string;
  kind: string;
  file: string;
  line: number | null | undefined;
}

export function toBriefSearchItems(items: ReadonlyArray<SearchItemFull>): BriefSearchItem[] {
  return items.map((it) => ({
    symbol_id: it.symbol_id,
    name: it.name,
    kind: it.kind,
    file: it.file,
    line: it.line,
  }));
}

export interface BriefOutlineSymbol {
  symbolId: string;
  name: string;
  kind: string;
  lineStart: number | null | undefined;
}

export function toBriefOutlineSymbols(
  symbols: ReadonlyArray<{
    symbolId?: string;
    name: string;
    kind: string;
    lineStart?: number | null;
  }>,
): BriefOutlineSymbol[] {
  return symbols.map((s) => ({
    symbolId: s.symbolId ?? '',
    name: s.name,
    kind: s.kind,
    lineStart: s.lineStart ?? null,
  }));
}

export interface BriefUsageRef {
  file: string;
  line: number | null | undefined;
  name: string | undefined;
  symbol_id: string | undefined;
}

export function toBriefUsageRefs(refs: ReadonlyArray<UsageRefFull>): BriefUsageRef[] {
  return refs.map((r) => ({
    file: r.file,
    line: r.symbol?.line_start ?? null,
    name: r.symbol?.name,
    symbol_id: r.symbol?.symbol_id,
  }));
}

// ─── Batch sub-result compaction ───────────────────────────────────────────
// A batch of get_outline/get_symbol calls repeats per-call metadata on every
// entry (`_freshness`, `_meta`, `_hints`, confidence signals) and echoes fields
// already encoded in `symbolId`/`symbol_id` (file path, kind, fqn). The batch
// projection keeps everything needed to pick and edit a symbol — identity,
// name, signature (outline), line range, and source — and drops the duplicated
// advisory fields. Single-call responses keep their richer shape.

export interface CompactOutlineRow {
  symbolId: string;
  name: string;
  signature?: string;
  lineStart: number | null | undefined;
  lineEnd: number | null | undefined;
  parentId?: string;
  depth?: number;
  decorators?: string[];
}

export function compactOutlineRow(row: {
  symbolId?: unknown;
  name?: unknown;
  signature?: unknown;
  lineStart?: unknown;
  lineEnd?: unknown;
  parentId?: unknown;
  depth?: unknown;
  decorators?: unknown;
}): unknown {
  // `detail_level: "minimal"` rows are `{ name, kind, line }` and already
  // compact — pass them through untouched.
  if (typeof row.symbolId !== 'string') return row;
  const out: CompactOutlineRow = {
    symbolId: row.symbolId,
    name: typeof row.name === 'string' ? row.name : '',
    lineStart: row.lineStart as number | null | undefined,
    lineEnd: row.lineEnd as number | null | undefined,
  };
  // `signature` is not encoded in `symbolId` and is the whole point of an
  // outline ("signatures only, no bodies"), so keep it on batch rows too.
  if (typeof row.signature === 'string' && row.signature.length > 0) {
    out.signature = row.signature;
  }
  if (typeof row.parentId === 'string') out.parentId = row.parentId;
  if (typeof row.depth === 'number') out.depth = row.depth;
  if (Array.isArray(row.decorators) && row.decorators.length > 0) {
    out.decorators = row.decorators as string[];
  }
  return out;
}

export function compactBatchResult(tool: string, payload: unknown): unknown {
  if (payload === null || typeof payload !== 'object' || Array.isArray(payload)) return payload;
  const r = payload as Record<string, unknown>;
  if (tool === 'get_outline' && Array.isArray(r.symbols)) {
    const out: Record<string, unknown> = {
      path: r.path,
      language: r.language,
      symbols: r.symbols.map((s) =>
        s && typeof s === 'object' ? compactOutlineRow(s as Record<string, unknown>) : s,
      ),
    };
    if (r.detail_level !== undefined) out.detail_level = r.detail_level;
    if (r._auto_indexed !== undefined) out._auto_indexed = r._auto_indexed;
    if (r._warnings !== undefined) out._warnings = r._warnings;
    if (r.stale_on_branch !== undefined) out.stale_on_branch = r.stale_on_branch;
    // Keep response-cap notices so a batched caller still knows the outline
    // was trimmed and how to get the rest.
    for (const key of ['truncated', '_truncated', '_hint']) {
      if (r[key] !== undefined) out[key] = r[key];
    }
    return out;
  }
  if (tool === 'get_symbol' && typeof r.symbol_id === 'string') {
    const out: Record<string, unknown> = {};
    // `file` is the prefix of `symbol_id` before `::`, so it is omitted like
    // `kind`/`fqn`/`signature`; `name` stays for readability when scanning rows.
    for (const key of [
      'symbol_id',
      'name',
      'line_start',
      'line_end',
      'source',
      'truncated',
      '_truncated',
      '_hint',
      'git_mismatch',
      '_warnings',
      'stale_on_branch',
    ]) {
      if (r[key] !== undefined) out[key] = r[key];
    }
    return out;
  }
  // Repeated per-call envelope headers add nothing when many results sit in
  // one batch response (and pull in per-call verdict/coverage/freshness noise).
  // Drop them for every other tool, keeping the payload itself intact —
  // including cap notices (`truncated`, `_truncated`, `_hint`) and every
  // result entry.
  return stripBatchHeaders(r);
}

const BATCH_REPEATED_HEADERS = [
  '_meta',
  '_freshness',
  '_hints',
  '_optimization_hint',
  '_budget_warning',
  '_budget_level',
] as const;

function stripBatchHeaders(payload: Record<string, unknown>): Record<string, unknown> {
  let out: Record<string, unknown> | undefined;
  for (const key of BATCH_REPEATED_HEADERS) {
    if (key in payload) {
      if (!out) out = { ...payload };
      delete out[key];
    }
  }
  return out ?? payload;
}

export interface BriefContextItem {
  symbolId: string | undefined;
  name: string;
  file: string;
  tokens: number | undefined;
}

export function toBriefContextItems(
  items: ReadonlyArray<ContextItemFull & { symbolId?: string; symbol_id?: string }>,
): BriefContextItem[] {
  return items.map((it) => ({
    symbolId: it.symbolId ?? it.symbol_id,
    name: it.name,
    file: it.filePath ?? it.file ?? '',
    tokens: it.tokens,
  }));
}
