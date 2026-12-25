import { describe, expect, it } from 'vitest';
import { decode as toonDecode } from '@toon-format/toon';
import {
  AUTO_TOON_MAX_RATIO,
  OutputFormatSchema,
  encodeResponse,
  encodeResponseWithFormat,
  isToonRequested,
  selectAutoOutputFormat,
  usesToonEncoding,
} from '../output-format.js';

describe('output-format', () => {
  describe('OutputFormatSchema', () => {
    it('accepts json, markdown, toon, auto and undefined', () => {
      expect(OutputFormatSchema.parse('json')).toBe('json');
      expect(OutputFormatSchema.parse('markdown')).toBe('markdown');
      expect(OutputFormatSchema.parse('toon')).toBe('toon');
      expect(OutputFormatSchema.parse('auto')).toBe('auto');
      expect(OutputFormatSchema.parse(undefined)).toBeUndefined();
    });

    it('rejects unknown formats', () => {
      expect(() => OutputFormatSchema.parse('xml')).toThrow();
    });
  });

  describe('encodeResponse — default and json', () => {
    it('returns valid JSON parseable back to input when format is undefined', () => {
      const payload = { hello: 'world', n: 42, list: [1, 2, 3] };
      const out = encodeResponse(payload, undefined);
      expect(JSON.parse(out)).toEqual(payload);
    });

    it('returns valid JSON parseable back to input when format is "json"', () => {
      const payload = { hello: 'world', n: 42, list: [1, 2, 3] };
      const out = encodeResponse(payload, 'json');
      expect(JSON.parse(out)).toEqual(payload);
    });

    it('produces compact (non-pretty) JSON', () => {
      const payload = { a: 1, b: 2 };
      const out = encodeResponse(payload, 'json');
      expect(out).not.toContain('\n');
      expect(out).not.toContain('  ');
    });
  });

  describe('encodeResponse — toon', () => {
    it('encodes a tabular array and round-trips via decode()', () => {
      const payload = [
        { a: 1, b: 'x' },
        { a: 2, b: 'y' },
      ];
      const out = encodeResponse(payload, 'toon');
      expect(out).toBeTruthy();
      expect(out.length).toBeGreaterThan(0);
      expect(out).toContain('a');
      expect(out).toContain('b');
      const decoded = toonDecode(out);
      expect(decoded).toEqual(payload);
    });

    it('encodes nested objects losslessly', () => {
      const payload = {
        items: [
          { id: 1, name: 'foo' },
          { id: 2, name: 'bar' },
        ],
        total: 2,
      };
      const out = encodeResponse(payload, 'toon');
      const decoded = toonDecode(out);
      expect(decoded).toEqual(payload);
    });

    it('falls back to JSON.stringify for a primitive string', () => {
      const out = encodeResponse('plain string', 'toon');
      expect(out).toBe(JSON.stringify('plain string'));
    });

    it('falls back to JSON.stringify for a primitive number', () => {
      const out = encodeResponse(42, 'toon');
      expect(out).toBe(JSON.stringify(42));
    });

    it('falls back to JSON.stringify for null', () => {
      const out = encodeResponse(null, 'toon');
      expect(out).toBe(JSON.stringify(null));
    });

    it('falls back to JSON.stringify for undefined', () => {
      const out = encodeResponse(undefined, 'toon');
      expect(out).toBe(JSON.stringify(undefined));
    });
  });

  describe('encodeResponse — auto', () => {
    const tabularPayload = {
      items: Array.from({ length: 20 }, (_, i) => ({
        file: `src/services/module${i}.ts`,
        line: i + 1,
        name: `symbol_${i}`,
      })),
      total: 20,
      _meta: { freshness: 'fresh', confidence: 0.9 },
    };

    it('emits TOON when the TOON encoding is ≤85% of the JSON bytes', () => {
      const json = encodeResponse(tabularPayload, 'json');
      const toon = encodeResponse(tabularPayload, 'toon');
      expect(Buffer.byteLength(toon, 'utf8') * 100).toBeLessThanOrEqual(
        Buffer.byteLength(json, 'utf8') * 85,
      );
      const result = encodeResponseWithFormat(tabularPayload, 'auto');
      expect(result.format).toBe('toon');
      expect(result.text).toBe(toon);
      // Full payload survives — `_meta` and envelope fields are never dropped.
      expect(toonDecode(result.text)).toEqual(tabularPayload);
    });

    it('returns JSON when the TOON encoding is larger than JSON', () => {
      const nestedPayload = {
        error: 'degraded',
        detail: { a: { b: { c: { d: { e: { f: { g: 1 } } } } } } },
        _meta: { freshness: 'stale', confidence: 0.2 },
      };
      const json = encodeResponse(nestedPayload, 'json');
      const toon = encodeResponse(nestedPayload, 'toon');
      expect(Buffer.byteLength(toon, 'utf8')).toBeGreaterThan(Buffer.byteLength(json, 'utf8'));
      const result = encodeResponseWithFormat(nestedPayload, 'auto');
      expect(result.format).toBe('json');
      expect(result.text).toBe(json);
      const parsed = JSON.parse(result.text);
      expect(parsed.error).toBe('degraded');
      expect(parsed._meta).toEqual({ freshness: 'stale', confidence: 0.2 });
    });

    it('returns JSON when TOON saves less than 15% (above the 85% ratio)', () => {
      const payload = {
        error: 'degraded',
        item: { symbol_id: 'a', nested: { foo: { bar: 1 } } },
        _meta: { x: 1 },
      };
      const json = encodeResponse(payload, 'json');
      const toon = encodeResponse(payload, 'toon');
      expect(Buffer.byteLength(toon, 'utf8') * 100).toBeGreaterThan(
        Buffer.byteLength(json, 'utf8') * 85,
      );
      const result = encodeResponseWithFormat(payload, 'auto');
      expect(result.format).toBe('json');
      expect(result.text).toBe(json);
    });

    it('never drops `_meta`, `error`, or envelope fields when TOON wins', () => {
      const payload = {
        error: 'partial',
        code: 'E_PARTIAL',
        items: tabularPayload.items,
        total: 20,
        _meta: { freshness: 'fresh', warnings: ['x'] },
      };
      const result = encodeResponseWithFormat(payload, 'auto');
      expect(result.format).toBe('toon');
      const decoded = toonDecode(result.text) as Record<string, unknown>;
      expect(decoded.error).toBe('partial');
      expect(decoded.code).toBe('E_PARTIAL');
      expect(decoded._meta).toEqual({ freshness: 'fresh', warnings: ['x'] });
      expect(decoded.items).toEqual(payload.items);
    });

    it('falls back to JSON for primitives', () => {
      for (const value of ['text', 42, null, undefined]) {
        const result = encodeResponseWithFormat(value, 'auto');
        expect(result.format).toBe('json');
        expect(result.text).toBe(JSON.stringify(value));
      }
    });

    it('is deterministic across repeated calls', () => {
      const a = encodeResponse(tabularPayload, 'auto', { deterministic: true });
      const b = encodeResponse(tabularPayload, 'auto', { deterministic: true });
      expect(a).toBe(b);
    });
  });

  describe('selectAutoOutputFormat — 85% threshold boundary', () => {
    it('exposes the 85% ratio', () => {
      expect(AUTO_TOON_MAX_RATIO).toBe(0.85);
    });

    it('chooses TOON at exactly 85% of JSON length', () => {
      const json = 'x'.repeat(100);
      const toon = 'y'.repeat(85);
      expect(selectAutoOutputFormat(json, toon)).toBe('toon');
    });

    it('chooses JSON one byte above 85%', () => {
      const json = 'x'.repeat(100);
      const toon = 'y'.repeat(86);
      expect(selectAutoOutputFormat(json, toon)).toBe('json');
    });

    it('chooses TOON below 85%', () => {
      const json = 'x'.repeat(100);
      const toon = 'y'.repeat(84);
      expect(selectAutoOutputFormat(json, toon)).toBe('toon');
    });

    it('compares UTF-8 bytes, not JS string length', () => {
      // `é` is 2 UTF-8 bytes: 50 chars = 100 bytes; 85 ASCII bytes = 85%.
      const json = 'é'.repeat(50);
      const toon = 'y'.repeat(85);
      expect(selectAutoOutputFormat(json, toon)).toBe('toon');
      // 86 bytes is above the threshold even though 50 < 86 as code units.
      expect(selectAutoOutputFormat(json, 'y'.repeat(86))).toBe('json');
    });

    it('chooses JSON when the JSON text is empty', () => {
      expect(selectAutoOutputFormat('', '')).toBe('json');
    });
  });

  describe('usesToonEncoding', () => {
    it('accepts toon and auto only', () => {
      expect(usesToonEncoding('toon')).toBe(true);
      expect(usesToonEncoding('auto')).toBe(true);
      expect(usesToonEncoding('json')).toBe(false);
      expect(usesToonEncoding('markdown')).toBe(false);
      expect(usesToonEncoding(undefined)).toBe(false);
    });
  });

  describe('encodeResponse — markdown', () => {
    it('throws because markdown is tool-specific', () => {
      expect(() => encodeResponse({ a: 1 }, 'markdown')).toThrow(/markdown is tool-specific/);
    });
  });

  describe('isToonRequested', () => {
    it('narrows correctly for "toon"', () => {
      const v: unknown = 'toon';
      expect(isToonRequested(v)).toBe(true);
      if (isToonRequested(v)) {
        const t: 'toon' = v;
        expect(t).toBe('toon');
      }
    });

    it('returns false for other formats', () => {
      expect(isToonRequested('json')).toBe(false);
      expect(isToonRequested('markdown')).toBe(false);
      expect(isToonRequested(undefined)).toBe(false);
      expect(isToonRequested(null)).toBe(false);
      expect(isToonRequested(42)).toBe(false);
      expect(isToonRequested({})).toBe(false);
    });
  });
});
