import { describe, expect, it } from 'vitest';
import { canonicalJson } from '../canonical-json.js';
import {
  compactContextItems,
  compactOutlineSymbols,
  compactSearchItems,
  compactUsageRefs,
  toBriefContextItems,
  toBriefOutlineSymbols,
  toBriefSearchItems,
  toBriefUsageRefs,
} from '../detail-level.js';
import { encodeResponse } from '../output-format.js';

describe('encodeResponse — deterministic option', () => {
  const payload = { z: 1, items: [{ b: 2, a: 1 }], a: 'x' };

  it('keeps the 2-arg JSON path byte-identical to JSON.stringify', () => {
    expect(encodeResponse(payload, undefined)).toBe(JSON.stringify(payload));
    expect(encodeResponse(payload, 'json')).toBe(JSON.stringify(payload));
    expect(encodeResponse(payload, undefined, {})).toBe(JSON.stringify(payload));
    expect(encodeResponse(payload, undefined, { deterministic: false })).toBe(
      JSON.stringify(payload),
    );
  });

  it('sorts keys when deterministic is requested', () => {
    const out = encodeResponse(payload, 'json', { deterministic: true });
    expect(out).toBe(canonicalJson(payload));
    expect(out).not.toBe(JSON.stringify(payload));
    expect(out?.indexOf('"a"')).toBeLessThan(out.indexOf('"z"'));
    expect(JSON.parse(out!)).toEqual(payload);
  });

  it('applies deterministic ordering to TOON output and preserves semantics', () => {
    const rows = {
      total: 2,
      items: [
        { symbol_id: 'a', name: 'Alpha', line: 1 },
        { symbol_id: 'b', name: 'Beta', line: 2 },
      ],
    };
    const plain = encodeResponse(rows, 'toon');
    const det = encodeResponse(rows, 'toon', { deterministic: true });
    const reordered = {
      items: [
        { line: 1, name: 'Alpha', symbol_id: 'a' },
        { name: 'Beta', line: 2, symbol_id: 'b' },
      ],
      total: 2,
    };
    const detReordered = encodeResponse(reordered, 'toon', { deterministic: true });
    expect(det).toBe(detReordered);
    expect(det).not.toBe(plain);
    // TOON stays tabular and lossless.
    expect(det).toContain('items');
  });

  it('returns primitives unchanged in both modes', () => {
    expect(encodeResponse(null, 'toon', { deterministic: true })).toBe('null');
    expect(encodeResponse('hi', 'toon', { deterministic: true })).toBe('"hi"');
    expect(encodeResponse(42, 'toon', { deterministic: true })).toBe('42');
  });

  it('still rejects markdown in both modes', () => {
    expect(() => encodeResponse(payload, 'markdown')).toThrow(/markdown is tool-specific/);
    expect(() => encodeResponse(payload, 'markdown', { deterministic: true })).toThrow(
      /markdown is tool-specific/,
    );
  });
});

describe('brief projections preserve identifiers', () => {
  const searchItems = [
    {
      symbol_id: 'src/a.ts::Service#method',
      name: 'handle',
      kind: 'method',
      fqn: 'Service.handle',
      signature: 'async handle(req: Request): Promise<Response>',
      summary: 'Long prose summary that is expensive to carry on every hop',
      file: 'src/a.ts',
      line: 42,
      score: 0.93,
      decorators: ['@example'],
    },
  ];

  it('search: brief keeps symbol_id, drops heavy ranking/signature fields', () => {
    const minimal = compactSearchItems(searchItems)[0];
    expect(minimal).not.toHaveProperty('symbol_id');
    const brief = toBriefSearchItems(searchItems)[0];
    expect(brief).toEqual({
      symbol_id: 'src/a.ts::Service#method',
      name: 'handle',
      kind: 'method',
      file: 'src/a.ts',
      line: 42,
    });
    expect(JSON.stringify([brief]).length).toBeLessThan(JSON.stringify(searchItems).length / 2);
  });

  it('outline: brief keeps symbolId and lineStart', () => {
    const symbols = [
      {
        symbolId: 'src/a.ts::Service#method',
        name: 'handle',
        kind: 'method',
        signature: 'async handle(req: Request): Promise<Response>',
        lineStart: 42,
        lineEnd: 60,
      },
    ];
    expect(compactOutlineSymbols(symbols)[0]).toEqual({ name: 'handle', kind: 'method', line: 42 });
    expect(toBriefOutlineSymbols(symbols)[0]).toEqual({
      symbolId: 'src/a.ts::Service#method',
      name: 'handle',
      kind: 'method',
      lineStart: 42,
    });
    expect(toBriefOutlineSymbols([{ name: 'x', kind: 'function' }])[0]).toEqual({
      symbolId: '',
      name: 'x',
      kind: 'function',
      lineStart: null,
    });
  });

  it('usages: brief keeps nested symbol_id alongside name/line', () => {
    const refs = [
      {
        edge_type: 'calls',
        resolution_tier: 'semantic',
        file: 'src/b.ts',
        symbol: {
          symbol_id: 'src/a.ts::Service#method',
          name: 'handle',
          kind: 'method',
          signature: 'async handle(req: Request): Promise<Response>',
          line_start: 42,
        },
      },
    ];
    expect(compactUsageRefs(refs)[0]).toEqual({ file: 'src/b.ts', line: 42, name: 'handle' });
    expect(toBriefUsageRefs(refs)[0]).toEqual({
      file: 'src/b.ts',
      line: 42,
      name: 'handle',
      symbol_id: 'src/a.ts::Service#method',
    });
  });

  it('context: brief keeps symbolId but drops source content', () => {
    const items = [
      {
        symbolId: 'src/a.ts::Service#method',
        name: 'handle',
        kind: 'method',
        filePath: 'src/a.ts',
        content: 'x'.repeat(800),
        tokens: 200,
        score: 0.9,
      },
      {
        symbol_id: 'src/c.ts::fn#function',
        name: 'other',
        file: 'src/c.ts',
        tokens: 10,
      },
    ];
    const minimal = compactContextItems(items)[0];
    expect(minimal).not.toHaveProperty('symbolId');
    const brief = toBriefContextItems(items);
    expect(brief[0]).toEqual({
      symbolId: 'src/a.ts::Service#method',
      name: 'handle',
      file: 'src/a.ts',
      tokens: 200,
    });
    expect(brief[0]).not.toHaveProperty('content');
    expect(brief[1]).toEqual({
      symbolId: 'src/c.ts::fn#function',
      name: 'other',
      file: 'src/c.ts',
      tokens: 10,
    });
  });
});
