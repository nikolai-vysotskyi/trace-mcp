/**
 * Deterministic, prefix-friendly JSON serialization.
 *
 * `JSON.stringify` orders object keys by insertion order. Two responses that
 * carry the same data built by different code paths (or a cached object vs a
 * freshly constructed one) can therefore serialize differently, which breaks
 * byte-level caching and prompt-prefix reuse: the shared prefix ends at the
 * first reordered key.
 *
 * `canonicalJson` sorts object keys recursively (UTF-16 code-unit order, the
 * default `Array.prototype.sort`) while preserving array order and standard
 * `JSON.stringify` semantics for primitives, `toJSON`, omitted `undefined`
 * properties and `null` for non-finite numbers. Array order is never changed:
 * it is data, not presentation.
 *
 * `sortKeysDeep` performs the same key ordering on a value (returning a new
 * value for plain objects/arrays) so encoders that walk the object themselves
 * — e.g. TOON — can share the deterministic layout.
 */

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (value === null || typeof value !== 'object') return false;
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

function stringifyCanonical(
  value: unknown,
  inArray: boolean,
  stack: Set<object>,
): string | undefined {
  if (value === null) return 'null';

  const type = typeof value;
  if (type === 'string') return JSON.stringify(value);
  if (type === 'number') return Number.isFinite(value as number) ? JSON.stringify(value) : 'null';
  if (type === 'boolean') return value ? 'true' : 'false';
  if (type === 'bigint') {
    throw new TypeError('Do not know how to serialize a BigInt');
  }
  if (type === 'undefined' || type === 'function' || type === 'symbol') {
    return inArray ? 'null' : undefined;
  }

  const obj = value as Record<string, unknown> & { toJSON?: () => unknown };
  if (typeof obj.toJSON === 'function') {
    return stringifyCanonical(obj.toJSON(), inArray, stack);
  }

  if (stack.has(obj)) {
    throw new TypeError('Converting circular structure to JSON');
  }
  stack.add(obj);
  try {
    if (Array.isArray(obj)) {
      const parts: string[] = [];
      for (let i = 0; i < obj.length; i++) {
        parts.push(stringifyCanonical(obj[i], true, stack) ?? 'null');
      }
      return `[${parts.join(',')}]`;
    }
    if (!isPlainObject(obj)) {
      // Boxed primitives / exotic objects: defer to JSON.stringify for their
      // standard representation (Date is already handled by toJSON above).
      const native = JSON.stringify(obj);
      return native === undefined ? undefined : native;
    }
    const keys = Object.keys(obj).sort();
    const parts: string[] = [];
    for (const key of keys) {
      const serialized = stringifyCanonical(obj[key], false, stack);
      if (serialized === undefined) continue;
      parts.push(`${JSON.stringify(key)}:${serialized}`);
    }
    return `{${parts.join(',')}}`;
  } finally {
    stack.delete(obj);
  }
}

/**
 * Canonical compact JSON: object keys sorted recursively, arrays in original
 * order, no insignificant whitespace. Mirrors `JSON.stringify` for `toJSON`,
 * `undefined` (omitted in objects, `null` in arrays), non-finite numbers and
 * circular-structure errors.
 */
export function canonicalJson(value: unknown): string {
  const result = stringifyCanonical(value, false, new Set<object>());
  return result as string;
}

/**
 * Recursively sort keys of plain objects (arrays keep their order and have
 * their items sorted too). Non-plain values — Date, Map, class instances —
 * are returned unchanged so their semantics and prototypes are preserved.
 */
export function sortKeysDeep<T>(value: T): T {
  return sortKeysDeepInner(value, new WeakSet<object>()) as T;
}

function sortKeysDeepInner(value: unknown, seen: WeakSet<object>): unknown {
  if (value === null || typeof value !== 'object') return value;
  if (seen.has(value as object)) return value;
  if (Array.isArray(value)) {
    seen.add(value);
    const out = value.map((item) => sortKeysDeepInner(item, seen));
    seen.delete(value);
    return out;
  }
  if (!isPlainObject(value)) return value;
  seen.add(value);
  const sorted: Record<string, unknown> = {};
  for (const key of Object.keys(value).sort()) {
    sorted[key] = sortKeysDeepInner(value[key], seen);
  }
  seen.delete(value as object);
  return sorted;
}
