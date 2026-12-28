/**
 * MCP-facing result caps (token-audit ablation A4).
 *
 * These caps apply only to the serialized tool response — never to the
 * underlying index/store queries — so ordinary semantics are preserved while
 * oversized payloads do not dominate a session's context window:
 *
 *   - `get_outline`: 2,500-char default (small files are returned in full;
 *     opt out with `detail_level: "full"`).
 *   - `get_symbol`: 4,000-char default for `source` (opt out with `full: true`).
 *   - `search` / `search_text`: default result limit 5 (callers can still pass
 *     an explicit higher `limit` / `max_results`).
 *   - `get_task_context`: 15,000-char cap for comprehension (non-edit) packs.
 *   - `verify_patch`: failure payload carries only failing checks/diagnostic.
 *
 * Every capped response keeps its identity fields and carries
 * `truncated: true`, a structured `_truncated` descriptor, and an `_hint`
 * naming the cheapest way to get the rest.
 */

import { VERDICT_REASONS } from './result-verdict.js';

export const OUTLINE_CAP_CHARS = 2_500;
export const SYMBOL_CAP_CHARS = 4_000;
export const SEARCH_DEFAULT_LIMIT = 5;
export const SEARCH_TEXT_DEFAULT_LIMIT = 5;
export const COMPREHENSION_PACK_CAP_CHARS = 15_000;
export const MAX_VERIFY_ERROR_CHARS = 300;
export const MAX_VERIFY_FAILURE_CHARS = 240;

/** Shared phrasing for every truncation notice (kept literal for agents/tests). */
export const NARROW_REQUEST_HINT = 'Narrow your request (range/symbol/file/limit)';

/** Serialized JSON length using the server's null/undefined stripping. */
export function jsonLength(value: unknown): number {
  try {
    return (
      JSON.stringify(value, (_key, v) => (v === null || v === undefined ? undefined : v))?.length ??
      0
    );
  } catch {
    return 0;
  }
}

function withHint(payload: Record<string, unknown>, hint: string): string {
  const prior = typeof payload._hint === 'string' && payload._hint.length > 0 ? payload._hint : '';
  return prior ? `${prior} ${hint}` : hint;
}

/**
 * Add `results_truncated` to an existing `_meta` verdict when a cap trims a
 * payload that predates the caller's own meta rebuild (zero-index/fallback
 * outline paths). Mirrors result-verdict's rules: `found`/`absent` become
 * `partial`; `degraded` stays `degraded` with the reason appended.
 */
function withTruncatedMeta(existing: unknown): Record<string, unknown> | undefined {
  if (existing === null || typeof existing !== 'object' || Array.isArray(existing)) {
    return undefined;
  }
  const meta = { ...(existing as Record<string, unknown>) };
  const reasons = Array.isArray(meta.reasons) ? (meta.reasons as string[]) : [];
  const merged = reasons.includes('results_truncated')
    ? reasons
    : [...reasons, 'results_truncated'];
  meta.reasons = VERDICT_REASONS.filter((reason) => merged.includes(reason));
  if (meta.verdict === 'found' || meta.verdict === 'absent') meta.verdict = 'partial';
  return meta;
}

export function outlineCapHint(
  kept: number,
  total: number,
  maxChars: number,
  signatureTruncated = false,
): string {
  const clipped = signatureTruncated ? ' (largest signature clipped)' : '';
  return `Outline truncated: showing ${kept}/${total} symbols${clipped} (cap ${maxChars} chars). ${NARROW_REQUEST_HINT}: fetch a symbol by name with get_symbol, use detail_level: "minimal", or pass detail_level: "full" to expand.`;
}

export function symbolCapHint(keptChars: number, totalChars: number, maxChars: number): string {
  return `Source truncated: showing ${keptChars}/${totalChars} chars (cap ${maxChars} chars). ${NARROW_REQUEST_HINT}: fetch remaining symbols by name with get_symbol(fqn=...), raise max_lines, or pass full: true to expand.`;
}

export const COMPREHENSION_PACK_CAP_HINT = `Comprehension pack truncated at ${COMPREHENSION_PACK_CAP_CHARS}-char cap. ${NARROW_REQUEST_HINT}: name a file/route/symbol in the task, use focus: "minimal", or lower the scope (tests/types are trimmed first).`;

export interface OutlineCapOptions {
  maxChars?: number;
  /** Explicit opt-out (`detail_level: "full"`). */
  full?: boolean;
  /** Recompute `_meta` after trimming so its verdict reflects the cap. */
  rebuildMeta?: (kept: number, total: number) => Record<string, unknown>;
}

/**
 * Cap a `get_outline` payload to `maxChars` serialized chars by trimming the
 * tail of `symbols` (prefix-preserving, so the top of the file survives).
 * Small outlines are returned byte-identical.
 */
export function capOutlinePayload<T extends Record<string, unknown>>(
  payload: T,
  opts: OutlineCapOptions = {},
): T {
  const maxChars = opts.maxChars ?? OUTLINE_CAP_CHARS;
  if (opts.full || maxChars <= 0) return payload;
  const symbols = payload.symbols;
  if (!Array.isArray(symbols)) return payload;
  if (jsonLength(payload) <= maxChars) return payload;

  const total = symbols.length;
  const build = (rows: unknown[], signatureTruncated = false): T => {
    const kept = rows.length;
    const meta = opts.rebuildMeta
      ? opts.rebuildMeta(kept, total)
      : withTruncatedMeta(payload._meta);
    const next: Record<string, unknown> = {
      ...payload,
      ...(meta ? { _meta: meta } : {}),
      symbols: rows,
      truncated: true,
      _truncated: {
        kind: 'outline',
        kept,
        total,
        omitted: total - kept,
        max_chars: maxChars,
        ...(signatureTruncated ? { signature_truncated: true } : {}),
      },
    };
    next._hint = withHint(payload, outlineCapHint(kept, total, maxChars, signatureTruncated));
    return next as T;
  };

  let lo = 0;
  let hi = total;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (jsonLength(build(symbols.slice(0, mid))) <= maxChars) lo = mid;
    else hi = mid - 1;
  }
  if (lo > 0) return build(symbols.slice(0, lo));

  // Not even one whole row fits: keep the first symbol's identity/line range
  // and clip its signature rather than returning an empty symbol list.
  const first = symbols[0];
  if (!first || typeof first !== 'object') return build([]);
  const row = first as Record<string, unknown>;
  const sig = typeof row.signature === 'string' ? row.signature : undefined;
  if (sig === undefined) {
    const single = build([row]);
    return jsonLength(single) <= maxChars ? single : build([]);
  }
  const withSig = (len: number): T =>
    build([{ ...row, signature: sig.slice(0, len) }], len < sig.length);
  let slo = 0;
  let shi = sig.length;
  while (slo < shi) {
    const mid = Math.ceil((slo + shi) / 2);
    if (jsonLength(withSig(mid)) <= maxChars) slo = mid;
    else shi = mid - 1;
  }
  const clipped = withSig(slo);
  if (slo === 0 && jsonLength(clipped) > maxChars) return build([]);
  return clipped;
}

export interface SymbolCapOptions {
  maxChars?: number;
  /** Explicit opt-out (`full: true`). */
  full?: boolean;
  /** Recompute `_meta` after trimming so its verdict reflects the cap. */
  rebuildMeta?: () => Record<string, unknown>;
}

/**
 * Cap a `get_symbol` payload to `maxChars` serialized chars by truncating the
 * `source` body at a line boundary where practical. Identity fields
 * (`symbol_id`, `name`, `file`, line range, signature, metadata) are never
 * trimmed.
 */
export function capSymbolPayload<T extends Record<string, unknown>>(
  payload: T,
  opts: SymbolCapOptions = {},
): T {
  const maxChars = opts.maxChars ?? SYMBOL_CAP_CHARS;
  if (opts.full || maxChars <= 0) return payload;
  const source = payload.source;
  if (typeof source !== 'string') return payload;
  if (jsonLength(payload) <= maxChars) return payload;

  const total = source.length;
  const marker =
    '\n// ... truncated by trace-mcp response cap (pass full: true or raise max_lines)';
  const build = (keptChars: number): T => {
    const meta = opts.rebuildMeta ? opts.rebuildMeta() : withTruncatedMeta(payload._meta);
    const next: Record<string, unknown> = {
      ...payload,
      ...(meta ? { _meta: meta } : {}),
      source: keptChars >= total ? source : `${source.slice(0, keptChars)}${marker}`,
      truncated: true,
      _truncated: {
        kind: 'source',
        kept_chars: keptChars,
        total_chars: total,
        omitted_chars: total - keptChars,
        max_chars: maxChars,
      },
    };
    next._hint = withHint(payload, symbolCapHint(keptChars, total, maxChars));
    return next as T;
  };

  let lo = 0;
  let hi = total;
  while (lo < hi) {
    const mid = Math.ceil((lo + hi) / 2);
    if (jsonLength(build(mid)) <= maxChars) lo = mid;
    else hi = mid - 1;
  }
  if (lo <= 0) return build(0);
  // Prefer a whole-line prefix when doing so keeps at least half the budget.
  const lastNewline = source.lastIndexOf('\n', lo);
  const cut = lastNewline > lo * 0.5 ? lastNewline : lo;
  return build(cut);
}

export interface ComprehensionCapOptions {
  maxChars?: number;
  /** Task intent from `getTaskContext` (`understand` = comprehension). */
  intent?: string;
  /** Apply the cap regardless of intent. */
  force?: boolean;
}

interface SectionedPayload extends Record<string, unknown> {
  sections?: Record<string, unknown[]>;
  totalTokens?: number;
}

const COMPREHENSION_DROP_ORDER = ['tests', 'types', 'callers', 'dependencies', 'primary'] as const;

/**
 * Cap a comprehension `get_task_context` payload to `maxChars` serialized
 * chars. Edit-intent packs are left untouched (they feed `verify_patch` work
 * and have their own token budget). Items are trimmed from the tail of the
 * lowest-value section first; `totalTokens` stays the sum of what remains.
 */
export function capComprehensionPack<T extends Record<string, unknown>>(
  payload: T,
  opts: ComprehensionCapOptions = {},
): T {
  const maxChars = opts.maxChars ?? COMPREHENSION_PACK_CAP_CHARS;
  if (maxChars <= 0) return payload;
  const intent = opts.intent ?? (typeof payload.intent === 'string' ? payload.intent : undefined);
  if (opts.force !== true && intent !== 'understand') return payload;
  if (jsonLength(payload) <= maxChars) return payload;
  const src = payload as SectionedPayload;
  if (!src.sections || typeof src.sections !== 'object') return payload;

  const sections: Record<string, unknown[]> = {};
  for (const [key, items] of Object.entries(src.sections)) {
    sections[key] = Array.isArray(items) ? [...items] : [];
  }
  let omitted = 0;
  const out: Record<string, unknown> = {
    ...src,
    sections,
    truncated: true,
  };

  const measure = (): number =>
    jsonLength({
      ...out,
      _hint: withHint(src, COMPREHENSION_PACK_CAP_HINT),
      _truncated: { kind: 'comprehension_pack', omitted, max_chars: maxChars },
    });

  if (measure() <= maxChars) return payload;

  while (measure() > maxChars) {
    let dropped = false;
    for (const section of COMPREHENSION_DROP_ORDER) {
      const items = sections[section];
      if (!Array.isArray(items) || items.length === 0) continue;
      const removed = items.pop();
      if (removed && typeof removed === 'object') {
        const tokens = (removed as { tokens?: unknown }).tokens;
        if (typeof tokens === 'number' && typeof out.totalTokens === 'number') {
          out.totalTokens = Math.max(0, out.totalTokens - tokens);
        }
      }
      omitted += 1;
      dropped = true;
      break;
    }
    if (!dropped) break;
  }
  out._hint = withHint(src, COMPREHENSION_PACK_CAP_HINT);
  out._truncated = { kind: 'comprehension_pack', omitted, max_chars: maxChars };
  return out as T;
}

function clip(text: string, maxChars: number): string {
  return text.length > maxChars ? `${text.slice(0, maxChars)}…` : text;
}

/**
 * Trim a failed `verify_patch` result to its failing anchor/diagnostic only.
 * Passing checks, `changedFiles` and other success-only fields are dropped;
 * the failing check(s) keep name/exit code and a <=240-char diagnostic, and
 * `error` is clipped so a malformed path cannot bloat the response. A passing
 * result is returned unchanged.
 */
export function compactVerifyPatchResponse<T extends Record<string, unknown>>(payload: T): T {
  if (payload.ok === true) return payload;
  const out: Record<string, unknown> = {};
  for (const key of [
    'ok',
    'packId',
    'attempt',
    'maxAttempts',
    'exhausted',
    'next',
    'applied',
    'missingFiles',
    'skippedChecks',
    'logRef',
  ]) {
    if (payload[key] !== undefined) out[key] = payload[key];
  }
  if (typeof payload.error === 'string' && payload.error.length > 0) {
    out.error = clip(payload.error, MAX_VERIFY_ERROR_CHARS);
  }
  const checks = Array.isArray(payload.checks) ? payload.checks : [];
  const reported = checks
    .filter(
      (c): c is Record<string, unknown> =>
        !!c &&
        typeof c === 'object' &&
        ((c as { ok?: unknown }).ok !== true || typeof (c as { note?: unknown }).note === 'string'),
    )
    .map((check) => {
      const compact: Record<string, unknown> = { name: check.name, ok: check.ok === true };
      if (typeof check.exitCode === 'number') compact.exitCode = check.exitCode;
      if (typeof check.failure === 'string' && check.failure.length > 0) {
        compact.failure = clip(check.failure, MAX_VERIFY_FAILURE_CHARS);
      }
      if (typeof check.note === 'string') compact.note = clip(check.note, MAX_VERIFY_FAILURE_CHARS);
      return compact;
    });
  if (reported.length > 0) out.checks = reported;
  return out as T;
}
