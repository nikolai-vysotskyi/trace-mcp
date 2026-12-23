/**
 * Normalization for cross-session determinism comparisons.
 *
 * Two fresh sessions on the same fixture return byte-identical text for almost
 * every tool. The exceptions are fields that cannot be stable by construction:
 *
 *   - absolute paths of the throwaway fixture copy / data directory;
 *   - timestamps (decision `valid_from`, index timestamps);
 *   - ranking scores that differ in the 7th decimal from floating-point
 *     accumulation order (`0.694786054` vs `0.694786114`).
 *
 * Normalization removes exactly those classes and nothing else, so a real
 * content change still fails the comparison.
 */

const ISO_DATETIME = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-]\d{2}:?\d{2})?/g;

/** Keys whose numeric value is timing noise, not payload identity. */
const VOLATILE_NUMERIC_KEYS =
  /^(durationMs|duration_ms|elapsedMs|elapsed_ms|tookMs|took_ms|latencyMs|latency_ms|ms)$/;

/**
 * Keys whose numeric value is an epoch-millisecond timestamp. `query_decisions`
 * emits `updated_at: 1798030889000` and `get_index_health` emits `startedAt` /
 * `completedAt`; both move between sessions and tokenize to different lengths
 * depending on the digits, so they are replaced before comparison.
 */
const VOLATILE_TIMESTAMP_KEYS = /(?:^|_)(?:at|from)$|(?:At|Timestamp)$|^timestamp$/;

/** Round non-integer floats so accumulation-order noise collapses. */
export function roundFloats(value: unknown, decimals = 4): unknown {
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) return String(value);
    if (Number.isInteger(value)) return value;
    const factor = 10 ** decimals;
    return Math.round(value * factor) / factor;
  }
  if (Array.isArray(value)) return value.map((v) => roundFloats(v, decimals));
  if (value && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (VOLATILE_NUMERIC_KEYS.test(k) && typeof v === 'number') {
        out[k] = '<TIMING>';
        continue;
      }
      if (VOLATILE_TIMESTAMP_KEYS.test(k) && typeof v === 'number') {
        out[k] = '<TIMESTAMP>';
        continue;
      }
      out[k] = roundFloats(v, decimals);
    }
    return out;
  }
  return value;
}

function normalizeString(text: string, root: string): string {
  let out = text;
  if (root) out = out.split(root).join('<ROOT>');
  // Some payloads report the realpath of the temp dir; a copied arm and the
  // canonical one differ only by that prefix.
  out = out.replace(/\/private\/var\/folders\/[^"\s]+/g, '<ROOT>');
  out = out.replace(/\/var\/folders\/[^"\s]+/g, '<ROOT>');
  return out.replace(ISO_DATETIME, '<TIMESTAMP>');
}

/**
 * Normalize a tool response text. JSON payloads are parsed, rounded and
 * re-serialized so key order stays as emitted; non-JSON text is string-cleaned
 * only.
 */
export function normalizeResponse(text: string, root: string): string {
  if (!text) return text;
  try {
    const parsed = JSON.parse(text);
    return JSON.stringify(roundFloats(parsed), (_key, value) => {
      if (typeof value === 'string') return normalizeString(value, root);
      return value;
    });
  } catch {
    // TOON / markdown / error strings.
    return normalizeString(text, root);
  }
}

/** Stable comparison helper used by tests and the determinism runner. */
export function responsesEquivalent(a: string, b: string, root: string): boolean {
  return normalizeResponse(a, root) === normalizeResponse(b, root);
}
