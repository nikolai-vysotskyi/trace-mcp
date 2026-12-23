import { describe, expect, it } from 'vitest';
import { canonicalJson, sortKeysDeep } from '../canonical-json.js';

describe('canonicalJson', () => {
  it('sorts object keys recursively while preserving array order', () => {
    const value = {
      z: 1,
      a: { d: 4, b: { y: 2, x: 1 } },
      list: [
        { b: 2, a: 1 },
        { d: 4, c: 3 },
      ],
    };
    expect(canonicalJson(value)).toBe(
      '{"a":{"b":{"x":1,"y":2},"d":4},"list":[{"a":1,"b":2},{"c":3,"d":4}],"z":1}',
    );
  });

  it('produces identical output regardless of insertion order', () => {
    const a = { beta: 1, alpha: { gamma: [3, 2, 1], delta: 'x' } };
    const b = { alpha: { delta: 'x', gamma: [3, 2, 1] }, beta: 1 };
    expect(canonicalJson(a)).toBe(canonicalJson(b));
  });

  it('keeps the same prefix for same-shaped items built in different key orders', () => {
    const outA = canonicalJson({
      items: [{ symbol_id: 'a', name: 'A', file: 'a.ts', line: 1 }],
    });
    const outB = canonicalJson({
      items: [{ line: 1, name: 'A', file: 'a.ts', symbol_id: 'a' }],
    });
    expect(outA).toBe(outB);
    expect(outA).toBe('{"items":[{"file":"a.ts","line":1,"name":"A","symbol_id":"a"}]}');
    // Same-shaped items with different values still share key layout/prefix.
    const listA = canonicalJson({ items: [{ symbol_id: 'a', name: 'A', file: 'a.ts' }] });
    const listB = canonicalJson({ items: [{ file: 'b.ts', name: 'B', symbol_id: 'b' }] });
    expect(listA.indexOf('"name"')).toBe(listB.indexOf('"name"'));
    expect(listA.indexOf('"symbol_id"')).toBe(listB.indexOf('"symbol_id"'));
  });

  it('mirrors JSON.stringify semantics for primitives and special values', () => {
    expect(canonicalJson(null)).toBe('null');
    expect(canonicalJson(true)).toBe('true');
    expect(canonicalJson('hi')).toBe('"hi"');
    expect(canonicalJson(3.5)).toBe('3.5');
    expect(canonicalJson(-0)).toBe('0');
    expect(canonicalJson(Number.NaN)).toBe('null');
    expect(canonicalJson(Number.POSITIVE_INFINITY)).toBe('null');
    expect(canonicalJson([1, undefined, Number.NaN])).toBe('[1,null,null]');
    expect(canonicalJson({ a: 1, b: undefined })).toBe('{"a":1}');
    expect(canonicalJson({ toJSON: () => ({ b: 1, a: 2 }) })).toBe('{"a":2,"b":1}');
  });

  it('escapes non-ASCII and control characters like JSON.stringify', () => {
    expect(canonicalJson({ b: 'a\n"b', a: '你好' })).toBe('{"a":"你好","b":"a\\n\\"b"}');
  });

  it('throws on circular structures and BigInt like JSON.stringify', () => {
    const cyclic: Record<string, unknown> = {};
    cyclic.self = cyclic;
    expect(() => canonicalJson(cyclic)).toThrow(/circular/i);
    expect(() => canonicalJson({ n: 1n })).toThrow(/BigInt/);
  });

  it('returns undefined for top-level undefined like JSON.stringify', () => {
    expect(canonicalJson(undefined)).toBeUndefined();
  });

  it('is deterministic across repeated calls and matches compactness (no whitespace)', () => {
    const payload = { z: [{ b: 1, a: 2 }], a: 'text' };
    const out = canonicalJson(payload);
    expect(out).toBe(canonicalJson(payload));
    expect(out).not.toContain(' ');
    expect(JSON.parse(out)).toEqual(payload);
  });
});

describe('sortKeysDeep', () => {
  it('sorts nested plain objects and array items without mutating the input', () => {
    const input = { b: { d: 1, c: 2 }, a: [{ y: 1, x: 2 }] };
    const out = sortKeysDeep(input);
    expect(Object.keys(out)).toEqual(['a', 'b']);
    expect(Object.keys(out.b)).toEqual(['c', 'd']);
    expect(Object.keys(out.a[0])).toEqual(['x', 'y']);
    expect(Object.keys(input)).toEqual(['b', 'a']);
    expect(input.b).toEqual({ d: 1, c: 2 });
  });

  it('preserves non-plain values like Date', () => {
    const d = new Date('2026-01-01T00:00:00.000Z');
    const out = sortKeysDeep({ b: d, a: 1 });
    expect(out.b).toBe(d);
  });

  it('handles cycles defensively without infinite recursion', () => {
    const cyclic: Record<string, unknown> = { b: 1 };
    cyclic.self = cyclic;
    const out = sortKeysDeep(cyclic);
    expect(out.self).toBe(cyclic);
    expect(Object.keys(out)).toEqual(['b', 'self']);
  });
});
