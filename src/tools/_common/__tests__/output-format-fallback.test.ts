/**
 * Encode-error fallback for the shared output-format encoder. A separate file
 * because it replaces `@toon-format/toon`'s `encode` with a throwing stub
 * (vi.mock is module-scoped and hoisted per test file).
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { encodeMock } = vi.hoisted(() => ({ encodeMock: vi.fn() }));

vi.mock('@toon-format/toon', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@toon-format/toon')>();
  return {
    ...actual,
    encode: (...args: Parameters<typeof actual.encode>) => encodeMock(...args),
  };
});

import { encodeResponse, encodeResponseWithFormat, encodeToolResponse } from '../output-format.js';

describe('output-format — TOON encode error fallback', () => {
  let stderrSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    encodeMock.mockReset();
    encodeMock.mockImplementation(() => {
      throw new Error('toon encoder exploded');
    });
    stderrSpy = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
  });

  afterEach(() => {
    stderrSpy.mockRestore();
  });

  it('auto falls back to JSON and reports format=json when TOON encoding throws', () => {
    const payload = {
      items: Array.from({ length: 20 }, (_, i) => ({ id: i, name: `sym${i}` })),
      total: 20,
      _meta: { freshness: 'fresh' },
    };
    const result = encodeResponseWithFormat(payload, 'auto');
    expect(result.format).toBe('json');
    expect(JSON.parse(result.text)).toEqual(payload);
    expect(encodeMock).toHaveBeenCalledTimes(1);
    expect(stderrSpy).toHaveBeenCalledWith(
      expect.stringContaining('[output-format] TOON encode failed, falling back to JSON'),
    );
  });

  it('explicit toon keeps its existing JSON fallback', () => {
    const payload = { items: [{ a: 1 }, { a: 2 }] };
    const text = encodeResponse(payload, 'toon');
    expect(JSON.parse(text)).toEqual(payload);
  });

  it('falls back to canonical JSON when deterministic=true', () => {
    const payload = { b: 1, a: 2 };
    const result = encodeResponseWithFormat(payload, 'auto', { deterministic: true });
    expect(result.format).toBe('json');
    expect(result.text).toBe('{"a":2,"b":1}');
  });

  it('encodeToolResponse auto falls back to the custom JSON path when TOON throws', () => {
    const payload = { items: [{ id: 1 }], _meta: { freshness: 'fresh' } };
    const jhOutput = '{"items":[{"id":1}],"_hints":[{"tool":"get_symbol"}]}';
    const encodeJson = vi.fn(() => jhOutput);
    const text = encodeToolResponse(payload, 'auto', encodeJson);
    expect(text).toBe(jhOutput);
    expect(encodeJson).toHaveBeenCalledTimes(1);
    expect(JSON.parse(text)._hints).toHaveLength(1);
  });

  it('encodeToolResponse explicit toon falls back to the custom JSON path when TOON throws', () => {
    const payload = { items: [{ id: 1 }] };
    const jhOutput = '{"items":[{"id":1}],"_budget_level":"info"}';
    const encodeJson = vi.fn(() => jhOutput);
    expect(encodeToolResponse(payload, 'toon', encodeJson)).toBe(jhOutput);
    expect(encodeJson).toHaveBeenCalledTimes(1);
  });
});
