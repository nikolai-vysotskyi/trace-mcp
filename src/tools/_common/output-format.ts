/**
 * Shared `output_format` encoder for MCP tool responses.
 *
 * Supports four formats:
 *   - "json"     — default, compact `JSON.stringify`
 *   - "markdown" — tool-specific; tools build markdown themselves before
 *                  reaching this helper. Passing "markdown" here is a
 *                  programming error.
 *   - "toon"     — Token-Oriented Object Notation (@toon-format/toon).
 *                  Lossless drop-in JSON replacement, 30-60% cheaper in
 *                  LLM tokens on tabular data.
 *   - "auto"     — emit TOON only when the encoded TOON text is at most 85%
 *                  of the compact JSON text's UTF-8 byte length (i.e. saves
 *                  ≥15%), otherwise JSON. The comparison always covers the
 *                  WHOLE payload — `_meta`, `error`, and envelope fields are
 *                  never stripped to win the size test.
 */
import { z } from 'zod';
import { encode as toonEncode } from '@toon-format/toon';
import { canonicalJson, sortKeysDeep } from './canonical-json.js';

export type OutputFormat = 'json' | 'markdown' | 'toon' | 'auto';

/** Maximum TOON/JSON byte ratio for "auto" to choose TOON (0.85 = ≥15% saved). */
export const AUTO_TOON_MAX_RATIO = 0.85;

/** The same cutoff as an integer percentage, so the comparison stays exact. */
const AUTO_TOON_MAX_PERCENT = Math.round(AUTO_TOON_MAX_RATIO * 100);

export const OutputFormatSchema = z
  .enum(['json', 'markdown', 'toon', 'auto'])
  .optional()
  .describe(
    'json (default), markdown (tool-specific), toon (tabular), auto (TOON when ≥15% smaller).',
  );

export function isToonRequested(format: unknown): format is 'toon' {
  return format === 'toon';
}

/**
 * Formats whose response is produced by the TOON encoder — "toon" always,
 * "auto" after the size check. Navigation tools that branch on the format use
 * this so "auto" reaches the shared encoder instead of the JSON helper.
 */
export function usesToonEncoding(format: unknown): format is 'toon' | 'auto' {
  return format === 'toon' || format === 'auto';
}

/**
 * Decide the output format for "auto" from the two already-encoded strings.
 * Uses UTF-8 byte length and an integer comparison so the exact 85% boundary
 * is deterministic (no floating-point rounding surprises).
 */
export function selectAutoOutputFormat(jsonText: string, toonText: string): 'json' | 'toon' {
  const jsonBytes = Buffer.byteLength(jsonText, 'utf8');
  const toonBytes = Buffer.byteLength(toonText, 'utf8');
  if (jsonBytes === 0) return 'json';
  return toonBytes * 100 <= jsonBytes * AUTO_TOON_MAX_PERCENT ? 'toon' : 'json';
}

export interface EncodedResponse {
  text: string;
  /** Format actually emitted. "auto" resolves to either "json" or "toon". */
  format: 'json' | 'toon';
}

function jsonStringify(payload: unknown, deterministic: boolean): string {
  // Deterministic mode only changes key order; default (2-arg) output stays
  // byte-identical to JSON.stringify.
  return deterministic ? canonicalJson(payload) : JSON.stringify(payload);
}

/**
 * Encode `payload` to TOON, returning null when the input is not an object or
 * the encoder throws. Errors are logged and callers fall back to JSON exactly
 * like the pre-existing "toon" path.
 */
function tryToonEncode(payload: unknown, deterministic: boolean): string | null {
  if (payload === null || payload === undefined || typeof payload !== 'object') return null;
  try {
    const toEncode = deterministic ? sortKeysDeep(payload) : payload;
    return toonEncode(toEncode as Parameters<typeof toonEncode>[0]);
  } catch (err) {
    process.stderr.write(
      `[output-format] TOON encode failed, falling back to JSON: ${
        err instanceof Error ? err.message : String(err)
      }\n`,
    );
    return null;
  }
}

/**
 * Encode a tool payload, also reporting which format was emitted. `auto`
 * encodes the full payload both ways and emits TOON only when it is ≤85% of
 * the JSON byte length; encode failures fall back to JSON.
 */
export function encodeResponseWithFormat(
  payload: unknown,
  format: OutputFormat | undefined,
  options?: { deterministic?: boolean },
): EncodedResponse {
  if (format === 'markdown') {
    throw new Error(
      'encodeResponse: markdown is tool-specific; callers must build markdown themselves before reaching this helper',
    );
  }

  const deterministic = options?.deterministic === true;

  if (format === 'toon') {
    if (payload === null || payload === undefined || typeof payload !== 'object') {
      return { text: JSON.stringify(payload), format: 'json' };
    }
    const encoded = tryToonEncode(payload, deterministic);
    if (encoded !== null) return { text: encoded, format: 'toon' };
    return { text: jsonStringify(payload, deterministic), format: 'json' };
  }

  if (format === 'auto') {
    // Always encode the entire payload — envelope keys like `_meta`, `error`
    // and `data` are part of both candidates and are never dropped.
    const jsonText = jsonStringify(payload, deterministic);
    const toonText = tryToonEncode(payload, deterministic);
    if (toonText !== null && selectAutoOutputFormat(jsonText, toonText) === 'toon') {
      return { text: toonText, format: 'toon' };
    }
    return { text: jsonText, format: 'json' };
  }

  return { text: jsonStringify(payload, deterministic), format: 'json' };
}

export function encodeResponse(
  payload: unknown,
  format: OutputFormat | undefined,
  options?: { deterministic?: boolean },
): string {
  return encodeResponseWithFormat(payload, format, options).text;
}

/**
 * Route a tool payload through `format`, using `encodeJson` for the JSON
 * output path. Tools whose JSON response is built by the server's `jh`
 * (sanitizeValue, `_hints`, budget notices, null stripping) must use this
 * instead of `encodeResponse`: with plain `JSON.stringify`, an "auto" or
 * encode-error fallback would silently drop everything `jh` adds.
 *
 * - `"toon"` → the shared TOON encoder (same bytes as `encodeResponse(..., "toon")`);
 *   if TOON encoding fails, falls back to `encodeJson()` — the same JSON path
 *   `"json"` uses, never raw `JSON.stringify`.
 * - `"auto"` → TOON only when it is ≤85% of the bytes of the JSON this call
 *   would emit (`encodeJson()`); otherwise the exact `encodeJson()` text. The
 *   answered text is therefore byte-for-byte one of the two explicit outputs,
 *   and an "auto" call that does not pick TOON is identical to `"json"`.
 * - anything else (json / markdown-as-json / undefined) → `encodeJson()`.
 *
 * `encodeJson` runs at most once. TOON is encoded from `payload` before
 * `encodeJson` is called so a JSON path that attaches fields to the payload
 * object cannot leak them into the TOON candidate.
 */
export function encodeToolResponse(
  payload: unknown,
  format: OutputFormat | undefined,
  encodeJson: () => string,
  options?: { deterministic?: boolean },
): string {
  if (format === 'toon') {
    const toonText = tryToonEncode(payload, options?.deterministic === true);
    return toonText ?? encodeJson();
  }
  if (format !== 'auto') {
    return encodeJson();
  }
  const toonText = tryToonEncode(payload, options?.deterministic === true);
  const jsonText = encodeJson();
  if (toonText !== null && selectAutoOutputFormat(jsonText, toonText) === 'toon') {
    return toonText;
  }
  return jsonText;
}
