/**
 * Round-trip analysis for TOON vs JSON responses.
 *
 * TOON output is not merely a re-encoding of the JSON bytes: the encoder
 * reshapes a payload before writing it. Three behaviors were observed on the
 * fixture and matter when judging a "TOON saves X%" claim:
 *
 *   1. Top-level keys can be dropped: `search` omits `_hints`, and `get_coupling`
 *      / `get_pagerank` / `get_refactor_candidates` encode the `data` array
 *      without its `{data: ...}` wrapper. Comparing against the full JSON then
 *      credits TOON with tokens it never carried.
 *   2. Optional columns are materialized as explicit `null` values
 *      (`fqn`, `summary` in `search` / `get_outline` rows).
 *   3. Values inside rows survive: after stripping the added nulls and removed
 *      wrapper, the decoded payload equals the JSON payload.
 *
 * `analyzeToonRoundtrip` measures all of that. Raw tokens are still the honest
 * answer to "what does a host pay when it asks for TOON?", while
 * `comparableBaseTokens` is the fair baseline (JSON with the dropped keys
 * removed) that exposes a reduction which exists only because keys vanished.
 */
import { decode as toonDecode } from '@toon-format/toon';
import { normalizeResponse, roundFloats } from './normalize.js';
import { countTokens, percentDelta } from './tokenize.js';

export type NetClassification = 'reduced' | 'worse' | 'no_effect';

export interface ToonComparison {
  /** TOON decoded without throwing. */
  decodeOk: boolean;
  decodeError?: string;
  /** Decoded payload equals the JSON response exactly (after normalization). */
  exactMatch: boolean;
  /** Values match once added nulls and the dropped wrapper are accounted for. */
  valuesPreserved: boolean;
  /** Decoded payload contains `null` columns that the JSON response omitted. */
  addedNullColumns: boolean;
  /** Top-level keys present in the JSON response but absent from the decoded TOON. */
  droppedKeys: string[];
  /** JSON token count with dropped keys/wrapper removed — the fair baseline. */
  comparableBaseTokens: number;
  comparableDeltaPct: number;
  /** Classification against `comparableBaseTokens` rather than raw tokens. */
  netClassification: NetClassification;
  /** Raw tokens fell, but only because payload keys were dropped. */
  inflationAdjusted: boolean;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

/** Remove object entries whose value is `null`; arrays keep their items. */
export function stripAddedNulls(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(stripAddedNulls);
  if (isPlainObject(value)) {
    const out: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value)) {
      if (item === null) continue;
      out[key] = stripAddedNulls(item);
    }
    return out;
  }
  return value;
}

/** True when `decoded` has a `null` where `base` had no key (or a non-null value). */
export function findAddedNullColumns(base: unknown, decoded: unknown): boolean {
  if (decoded === null && base === undefined) return true;
  if (Array.isArray(decoded) && Array.isArray(base)) {
    const length = Math.min(decoded.length, base.length);
    for (let index = 0; index < length; index += 1) {
      if (findAddedNullColumns(base[index], decoded[index])) return true;
    }
    return false;
  }
  if (isPlainObject(decoded) && isPlainObject(base)) {
    for (const key of Object.keys(decoded)) {
      if (findAddedNullColumns(base[key], decoded[key])) return true;
    }
  }
  return false;
}

export function analyzeToonRoundtrip(
  baseText: string,
  toonText: string,
  baseTokens: number,
  altTokens: number,
  root = '',
): ToonComparison {
  let decoded: unknown;
  try {
    decoded = toonDecode(toonText);
  } catch (error) {
    return {
      decodeOk: false,
      decodeError: error instanceof Error ? error.message.slice(0, 200) : String(error),
      exactMatch: false,
      valuesPreserved: false,
      addedNullColumns: false,
      droppedKeys: [],
      comparableBaseTokens: baseTokens,
      comparableDeltaPct: 0,
      netClassification:
        altTokens < baseTokens ? 'reduced' : altTokens > baseTokens ? 'worse' : 'no_effect',
      inflationAdjusted: false,
    };
  }

  let baseParsed: unknown;
  let parsedBase = true;
  try {
    baseParsed = JSON.parse(baseText);
  } catch {
    parsedBase = false;
  }

  let exactMatch = false;
  try {
    exactMatch =
      normalizeResponse(JSON.stringify(decoded), root) === normalizeResponse(baseText, root);
  } catch {
    exactMatch = false;
  }

  if (!parsedBase) {
    return {
      decodeOk: true,
      exactMatch,
      valuesPreserved: exactMatch,
      addedNullColumns: false,
      droppedKeys: [],
      comparableBaseTokens: baseTokens,
      comparableDeltaPct: percentDelta(baseTokens, altTokens),
      netClassification:
        altTokens < baseTokens ? 'reduced' : altTokens > baseTokens ? 'worse' : 'no_effect',
      inflationAdjusted: false,
    };
  }

  let comparableBase: unknown = baseParsed;
  let droppedKeys: string[] = [];
  if (isPlainObject(baseParsed) && Array.isArray(decoded)) {
    const baseKeys = Object.keys(baseParsed);
    // A bare array in TOON stands for a single-key `{key: [...]}` envelope.
    if (baseKeys.length === 1 && Array.isArray(baseParsed[baseKeys[0]])) {
      droppedKeys = [baseKeys[0]];
      comparableBase = baseParsed[baseKeys[0]];
    }
  }
  if (droppedKeys.length === 0 && isPlainObject(baseParsed) && isPlainObject(decoded)) {
    droppedKeys = Object.keys(baseParsed).filter((key) => !(key in decoded));
    comparableBase = { ...baseParsed };
    for (const key of droppedKeys) delete (comparableBase as Record<string, unknown>)[key];
  }

  const canonical = (value: unknown): string =>
    JSON.stringify(roundFloats(stripAddedNulls(value), 4));
  const valuesPreserved = canonical(comparableBase) === canonical(decoded);
  const addedNullColumns = findAddedNullColumns(comparableBase, decoded);
  const comparableBaseTokens = droppedKeys.length
    ? countTokens(JSON.stringify(comparableBase))
    : baseTokens;
  const netClassification: NetClassification =
    altTokens < comparableBaseTokens
      ? 'reduced'
      : altTokens > comparableBaseTokens
        ? 'worse'
        : 'no_effect';
  return {
    decodeOk: true,
    exactMatch,
    valuesPreserved,
    addedNullColumns,
    droppedKeys,
    comparableBaseTokens,
    comparableDeltaPct: percentDelta(comparableBaseTokens, altTokens),
    netClassification,
    inflationAdjusted:
      droppedKeys.length > 0 && altTokens < baseTokens && altTokens >= comparableBaseTokens,
  };
}
