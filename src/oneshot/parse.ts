/**
 * Tolerant parser + shape validator for model-proposed patches.
 *
 * The model must reply with one JSON object matching the pack's patchContract:
 *   { "files": { path: fullContent }, "edits": [{ "file", "old", "new" }] }
 * It may wrap that object in markdown fences or surround it with prose; this
 * module strips fences, extracts the first balanced JSON object that parses,
 * and rejects structurally invalid patches with a compact repair hint.
 */
import { createHash } from 'node:crypto';
import { normalizeRelPath } from '../tools/verification/patch-plan.js';
import type { PatchEdit, PatchSpec } from '../tools/verification/types.js';

export type ParsePatchResult = { ok: true; patch: PatchSpec } | { ok: false; error: string };

/** Upper bound on model response text fed to the tolerant parser (bounds parse work). */
export const MAX_RESPONSE_CHARS = 2_000_000;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** Remove markdown code-fence markers while leaving the JSON text intact. */
export function stripCodeFences(text: string): string {
  return text.replace(/```[a-zA-Z0-9_-]*\s*/g, '').replace(/```/g, '');
}

interface BalancedObject {
  start: number;
  end: number;
  text: string;
}

/**
 * Find balanced `{...}` spans at any depth, respecting JSON string literals and
 * backslash escapes. Spans are returned in the order their opening brace occurs.
 *
 * Single pass with a stack of open-brace positions (plus an O(k log k) sort of
 * the matched pairs), so a runaway response with tens of thousands of unmatched
 * `{` cannot block the event loop. Quote state only applies inside a candidate
 * object: prose before it cannot hide a later JSON object behind a stray `"`.
 */
function findBalancedObjects(text: string): BalancedObject[] {
  const stack: number[] = [];
  const pairs: Array<{ start: number; end: number }> = [];
  let inString = false;
  let escaped = false;

  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (stack.length === 0) {
      // Outside any candidate object: ignore prose (and its quotes) until `{`.
      if (ch === '{') {
        stack.push(i);
        inString = false;
        escaped = false;
      }
      continue;
    }
    if (inString) {
      if (escaped) {
        escaped = false;
      } else if (ch === '\\') {
        escaped = true;
      } else if (ch === '"') {
        inString = false;
      }
      continue;
    }
    if (ch === '"') {
      inString = true;
    } else if (ch === '{') {
      stack.push(i);
    } else if (ch === '}') {
      const start = stack.pop() as number;
      pairs.push({ start, end: i + 1 });
      if (stack.length === 0) {
        inString = false;
        escaped = false;
      }
    }
  }

  if (pairs.length === 0) return [];
  // Outermost non-overlapping pairs in opening-brace order. A matched pair that
  // started inside an unmatched `{` earlier in the text is still emitted.
  pairs.sort((a, b) => a.start - b.start || b.end - a.end);
  const out: BalancedObject[] = [];
  let lastEnd = -1;
  for (const pair of pairs) {
    if (pair.start < lastEnd) continue;
    out.push({ start: pair.start, end: pair.end, text: text.slice(pair.start, pair.end) });
    lastEnd = pair.end;
  }
  return out;
}

function extractFromText(
  text: string,
): { ok: true; value: Record<string, unknown> } | { ok: false; error: string } {
  const spans = findBalancedObjects(text);
  if (spans.length === 0) {
    return { ok: false, error: 'no JSON object found in response' };
  }
  let firstParseError: string | undefined;
  for (const span of spans) {
    try {
      const parsed: unknown = JSON.parse(span.text);
      if (isPlainObject(parsed)) return { ok: true, value: parsed };
      firstParseError ??= 'top-level JSON value is not an object';
    } catch (err) {
      firstParseError ??= err instanceof Error ? err.message : String(err);
    }
  }
  return {
    ok: false,
    error: `invalid JSON object: ${firstParseError ?? 'could not parse patch shape'}`,
  };
}

/**
 * Extract the first balanced JSON object from arbitrary model text. Raw text
 * is scanned first (so JSON strings containing triple backticks survive); if
 * that fails, markdown code fences are stripped and scanning is retried.
 */
export function extractJsonObject(
  raw: string,
): { ok: true; value: Record<string, unknown> } | { ok: false; error: string } {
  if (typeof raw !== 'string' || raw.trim().length === 0) {
    return { ok: false, error: 'response was empty (expected a JSON object)' };
  }
  if (raw.length > MAX_RESPONSE_CHARS) {
    return {
      ok: false,
      error: `response too large to parse (${raw.length} chars; limit ${MAX_RESPONSE_CHARS})`,
    };
  }
  const text = raw.replace(/^\uFEFF/, '');
  const direct = extractFromText(text);
  if (direct.ok) return direct;
  const stripped = stripCodeFences(text);
  if (stripped !== text) {
    const viaFences = extractFromText(stripped);
    if (viaFences.ok) return viaFences;
  }
  return direct;
}

/** Validate the model patch shape and return a clean `{files?, edits?}` patch. */
export function validatePatchShape(value: unknown): ParsePatchResult {
  if (!isPlainObject(value)) {
    return { ok: false, error: 'patch must be a JSON object with files and/or edits' };
  }
  const hasFiles = Object.prototype.hasOwnProperty.call(value, 'files');
  const hasEdits = Object.prototype.hasOwnProperty.call(value, 'edits');
  if (!hasFiles && !hasEdits) {
    return { ok: false, error: 'patch must contain files and/or edits' };
  }

  const patch: PatchSpec = {};
  if (hasFiles) {
    const rawFiles = value.files;
    if (!isPlainObject(rawFiles)) {
      return { ok: false, error: 'patch.files must be an object mapping paths to content' };
    }
    const files: Record<string, string> = {};
    for (const [path, content] of Object.entries(rawFiles)) {
      if (typeof content !== 'string') {
        return { ok: false, error: `patch.files["${path}"] must be a string` };
      }
      // A stray empty entry holds nothing: not worth another model call.
      if (path.trim() === '' && content.trim() === '') continue;
      files[path] = content;
    }
    // A brace closed too early leaves later files beside "files" instead of in it.
    for (const [key, content] of Object.entries(value)) {
      if (typeof content === 'string' && /^[\w./-]+\.[a-z]\w{0,5}$/i.test(key))
        files[key] ??= content;
    }
    patch.files = files;
  }

  if (hasEdits) {
    const rawEdits = value.edits;
    if (!Array.isArray(rawEdits)) {
      return { ok: false, error: 'patch.edits must be an array of {file, old, new}' };
    }
    const edits: PatchEdit[] = [];
    for (let i = 0; i < rawEdits.length; i++) {
      const item = rawEdits[i];
      if (!isPlainObject(item)) {
        return { ok: false, error: `patch.edits[${i}] must be an object with file, old, new` };
      }
      if (typeof item.file !== 'string') {
        return { ok: false, error: `patch.edits[${i}].file must be a string` };
      }
      if (typeof item.old !== 'string') {
        return { ok: false, error: `patch.edits[${i}].old must be a string` };
      }
      if (typeof item.new !== 'string') {
        return { ok: false, error: `patch.edits[${i}].new must be a string` };
      }
      edits.push({ file: item.file, old: item.old, new: item.new });
    }
    patch.edits = edits;
  }

  const hasAnyFile = patch.files !== undefined && Object.keys(patch.files).length > 0;
  const hasAnyEdit = patch.edits !== undefined && patch.edits.length > 0;
  if (!hasAnyFile && !hasAnyEdit) {
    return { ok: false, error: 'patch must contain at least one file or edit' };
  }
  return { ok: true, patch };
}

/**
 * Find the first balanced object that parses into a structurally valid patch.
 * An earlier balanced object may parse as JSON but fail patch-shape validation
 * (e.g. a note/metadata object in prose); later objects are still tried before
 * asking the model for a repair.
 */
function extractPatchFromText(text: string): ParsePatchResult {
  const spans = findBalancedObjects(text);
  if (spans.length === 0) {
    return { ok: false, error: 'no JSON object found in response' };
  }
  let firstParseError: string | undefined;
  let firstShapeError: string | undefined;
  for (const span of spans) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(span.text);
    } catch (err) {
      firstParseError ??= err instanceof Error ? err.message : String(err);
      continue;
    }
    if (!isPlainObject(parsed)) {
      firstParseError ??= 'top-level JSON value is not an object';
      continue;
    }
    const shape = validatePatchShape(parsed);
    if (shape.ok) return shape;
    firstShapeError ??= shape.error;
  }
  if (firstShapeError) return { ok: false, error: firstShapeError };
  return {
    ok: false,
    error: `invalid JSON object: ${firstParseError ?? 'could not parse patch shape'}`,
  };
}

function sortKeys(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (isPlainObject(value)) {
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(value).sort()) out[key] = sortKeys(value[key]);
    return out;
  }
  return value;
}

/**
 * Stable sha256 over a patch, independent of JSON key order. edit order and
 * array order are preserved because they may change which patch is applied.
 */
export function canonicalPatchHash(patch: PatchSpec): string {
  const canonical: Record<string, unknown> = {};
  if (patch.files && Object.keys(patch.files).length > 0) canonical.files = patch.files;
  if (patch.edits && patch.edits.length > 0) {
    canonical.edits = patch.edits.map(({ file, old, new: next }) => ({ file, old, new: next }));
  }
  return createHash('sha256')
    .update(JSON.stringify(sortKeys(canonical)))
    .digest('hex');
}

/** Extract + validate one assistant response into a patch. */
export function parsePatchResponse(content: string): ParsePatchResult {
  if (typeof content !== 'string' || content.trim().length === 0) {
    return { ok: false, error: 'response was empty (expected a JSON object)' };
  }
  if (content.length > MAX_RESPONSE_CHARS) {
    return {
      ok: false,
      error: `response too large to parse (${content.length} chars; limit ${MAX_RESPONSE_CHARS})`,
    };
  }
  const text = content.replace(/^\uFEFF/, '');
  const direct = extractPatchFromText(text);
  if (direct.ok) return direct;
  const stripped = stripCodeFences(text);
  if (stripped !== text) {
    const viaFences = extractPatchFromText(stripped);
    if (viaFences.ok) return viaFences;
  }
  return direct;
}

/**
 * Names in `patch.files` that would fully rewrite a pack entry whose content was
 * clipped (`truncated: true`). The model only ever saw the prefix, so applying
 * such a rewrite would silently delete everything past the truncation point.
 *
 * Keys are normalized with the same `normalizeRelPath` logic verify_patch uses
 * (so `./big.js`, `big.js/`, or backslash aliases cannot bypass the check); the
 * returned list keeps the raw model-supplied key for the error message.
 */
export function findTruncatedFileRewrites(
  patch: PatchSpec,
  truncatedPaths: ReadonlySet<string>,
): string[] {
  if (!patch.files || truncatedPaths.size === 0) return [];
  const hits: string[] = [];
  for (const rawKey of Object.keys(patch.files)) {
    const normalized = normalizeRelPath(rawKey);
    if (normalized !== null && truncatedPaths.has(normalized)) hits.push(rawKey);
  }
  return hits;
}
