import { createRequire } from 'node:module';
import { describe, expect, it } from 'vitest';
import {
  estimateJsonTokens,
  estimateTokens,
  estimateTokensAccurate,
  estimateTokensCalibrated,
  estimateTokensUpperBound,
} from '../token-counter.js';

const require = createRequire(import.meta.url);
const { encode: encodeCl } = require('gpt-tokenizer/encoding/cl100k_base') as {
  encode: (text: string) => number[];
};
const { encode: encodeO } = require('gpt-tokenizer/encoding/o200k_base') as {
  encode: (text: string) => number[];
};

const FIXTURES: Array<{ tag: string; text: string }> = [
  {
    tag: 'search-json',
    text: JSON.stringify({
      items: Array.from({ length: 8 }, (_, i) => ({
        symbol_id: `src/server/mod${i}.ts::Handler${i}_handle#method`,
        name: `handleRequest_${i}`,
        kind: 'function',
        fqn: `Server.Handlers.Handler${i}.handleRequest_${i}`,
        file: `src/server/handlers/sub${i % 3}/file_name_${i}.ts`,
        line: 10 + i * 37,
        score: 0.92345,
        signature: `export async function handleRequest_${i}(req: Request): Promise<Response>`,
      })),
      total: 8,
    }),
  },
  {
    tag: 'markdown',
    text: '## Token economy\n\nThe budget trims the largest result arrays first and keeps the head of every list stable across calls. '.repeat(
      4,
    ),
  },
  {
    tag: 'source',
    text: 'export function estimateTokens(text: string): number {\n  return Math.ceil((text.length / 4) * 1.15);\n}\n'.repeat(
      4,
    ),
  },
  {
    tag: 'minified',
    text: 'const a=1,b=2;function f(x){return x.map(y=>y*2).filter(z=>z>10).reduce((p,c)=>p+c,0)}'.repeat(
      6,
    ),
  },
  {
    tag: 'package-json',
    text: '{\n  "name": "trace-mcp",\n  "version": "3.48.1",\n  "description": "Framework-aware code intelligence MCP server",\n  "license": "MIT"\n}\n'.repeat(
      2,
    ),
  },
  {
    tag: 'sql',
    text: "SELECT s.id, s.name, f.path FROM symbols s JOIN files f ON f.id = s.file_id WHERE s.kind IN ('function', 'method') ORDER BY s.id LIMIT 50;\n".repeat(
      3,
    ),
  },
  {
    tag: 'diff',
    text: '- export function foo(a: number): number { return a + 1; }\n+ export async function foo(a: number, b = 2): Promise<number> { return a + b; }\n@@ -10,7 +10,9 @@\n'.repeat(
      4,
    ),
  },
  {
    tag: 'indent',
    text:
      'function outer() {\n' +
      '  if (a) {\n    return {\n      value: 1,\n    };\n  }\n'.repeat(6) +
      '}\n',
  },
  {
    tag: 'paths',
    text: 'src/server/handlers/navigation/search-tools.ts:1234 -> src/tools/analysis/graph-query.ts:567\n'.repeat(
      5,
    ),
  },
  {
    tag: 'base64',
    text: 'aGVsbG8gd29ybGQgdGhpcyBpcyBhIGJhc2U2NCBzdHJpbmcgd2l0aCBubyBzcGFjZXMgMTIzNDU2Nzg5MA=='.repeat(
      3,
    ),
  },
  {
    tag: 'sha256',
    text: 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 '.repeat(4),
  },
  {
    tag: 'chinese',
    text: '我们需要在不影响关键证据的前提下减少工具响应的令牌消耗。截断结果时必须提供明确的继续调用提示和分页参数。'.repeat(
      2,
    ),
  },
  {
    tag: 'japanese',
    text: 'トークン予算を超えた場合は、重要な証拠を保持したまま結果を切り詰め、次の呼び出し方法を明示する必要があります。'.repeat(
      2,
    ),
  },
  {
    tag: 'korean',
    text: '토큰 예산을 초과하면 핵심 증거를 유지하면서 결과를 자르고 다음 호출 방법을 안내해야 합니다. '.repeat(
      2,
    ),
  },
  {
    tag: 'russian',
    text: 'Экономия токенов позволяет уменьшить размер контекста без потери критически важных доказательств. '.repeat(
      3,
    ),
  },
  {
    tag: 'arabic',
    text: 'يساعد تقليل استهلاك الرموز في توفير سياق أكبر مع الحفاظ على الأدلة المهمة. '.repeat(3),
  },
  {
    tag: 'accents',
    text: 'Résumé naïve façade café über straße größenänderung Zürich Überprüfung niño corazón. '.repeat(
      3,
    ),
  },
  {
    tag: 'emoji',
    text: '🚀 🔥 ✨ 🎯 📊 🧠 💡 🔧 🐛 ✅ ❌ ⚠️ 📦 🧪 🔍 '.repeat(4),
  },
  {
    tag: 'digits',
    text: '{"line_start":1234,"line_end":5678,"score":0.91234,"count":4200,"id":9001}'.repeat(4),
  },
  {
    tag: 'box-drawing',
    text: `${'─'.repeat(80)}\n| column one | column two |\n${'─'.repeat(80)}\n`.repeat(2),
  },
];

function actualTokens(text: string): { cl: number; o: number; mean: number } {
  const cl = encodeCl(text).length;
  const o = encodeO(text).length;
  return { cl, o, mean: 0.5 * (cl + o) };
}

describe('token-counter — legacy estimateTokens stays frozen', () => {
  it('matches the original chars/4 × 1.15 formula exactly', () => {
    expect(estimateTokens('')).toBe(0);
    expect(estimateTokens('abcd')).toBe(Math.ceil((4 / 4) * 1.15));
    expect(estimateTokens('a'.repeat(100))).toBe(Math.ceil((100 / 4) * 1.15));
    expect(estimateTokens('你好世界')).toBe(Math.ceil((4 / 4) * 1.15));
    expect(estimateTokens('x'.repeat(1000))).toBe(Math.ceil((1000 / 4) * 1.15));
  });
});

describe('calibrated token estimator', () => {
  it('returns 0 for the empty string in every mode', () => {
    expect(estimateTokensAccurate('')).toBe(0);
    expect(estimateTokensUpperBound('')).toBe(0);
    expect(estimateTokensCalibrated('', 'accurate')).toBe(0);
    expect(estimateTokensCalibrated('', 'conservative')).toBe(0);
  });

  it('defaults to accurate mode', () => {
    const text = FIXTURES[0].text;
    expect(estimateTokensCalibrated(text)).toBe(estimateTokensAccurate(text));
  });

  it('is monotonic: a longer text never estimates fewer tokens', () => {
    const base = 'export async function handler(req: Request): Promise<Response> { return ok; }\n';
    let prev = 0;
    for (let i = 1; i <= 12; i++) {
      const next = estimateTokensAccurate(base.repeat(i));
      expect(next).toBeGreaterThanOrEqual(prev);
      prev = next;
    }
  });

  it('beats the legacy heuristic in MAPE across code, JSON, and prose fixtures', () => {
    let accurateErr = 0;
    let legacyErr = 0;
    for (const f of FIXTURES) {
      const actual = actualTokens(f.text).mean;
      accurateErr += Math.abs(estimateTokensAccurate(f.text) - actual) / actual;
      legacyErr += Math.abs(estimateTokens(f.text) - actual) / actual;
    }
    const accurateMape = accurateErr / FIXTURES.length;
    const legacyMape = legacyErr / FIXTURES.length;
    expect(accurateMape).toBeLessThan(0.18);
    expect(accurateMape).toBeLessThan(legacyMape / 1.5);
  });

  it('handles CJK much better than the legacy heuristic', () => {
    const cjk = FIXTURES.filter((f) => ['chinese', 'japanese', 'korean'].includes(f.tag));
    let accErr = 0;
    let legErr = 0;
    for (const f of cjk) {
      const actual = encodeCl(f.text).length;
      accErr += Math.abs(estimateTokensAccurate(f.text) - actual) / actual;
      legErr += Math.abs(estimateTokens(f.text) - actual) / actual;
    }
    const accMape = accErr / cjk.length;
    const legMape = legErr / cjk.length;
    expect(accMape).toBeLessThan(0.2);
    expect(legMape).toBeGreaterThan(0.4);
  });

  it('handles emoji much better than the legacy heuristic', () => {
    const emoji = FIXTURES.find((f) => f.tag === 'emoji')!;
    const actual = encodeCl(emoji.text).length;
    const accErr = Math.abs(estimateTokensAccurate(emoji.text) - actual) / actual;
    const legErr = Math.abs(estimateTokens(emoji.text) - actual) / actual;
    expect(accErr).toBeLessThan(0.2);
    expect(legErr).toBeGreaterThan(0.4);
  });

  it('conservative mode is never below accurate mode', () => {
    for (const f of FIXTURES) {
      expect(estimateTokensUpperBound(f.text)).toBeGreaterThanOrEqual(
        estimateTokensAccurate(f.text),
      );
    }
  });

  it('conservative mode rarely underestimates real tokens by >10%', () => {
    let underCl = 0;
    let underO = 0;
    for (const f of FIXTURES) {
      const { cl, o } = actualTokens(f.text);
      const up = estimateTokensUpperBound(f.text);
      if (up < cl * 0.9) underCl++;
      if (up < o * 0.9) underO++;
    }
    // Measured on a 280-sample corpus: 1.1% (cl100k) / 1.4% (o200k).
    expect(underCl).toBeLessThanOrEqual(2);
    expect(underO).toBeLessThanOrEqual(2);
  });

  it('never throws on lone surrogates, control chars, or huge repetitions', () => {
    expect(() => estimateTokensAccurate('\ud83d')).not.toThrow();
    expect(() => estimateTokensAccurate('\udc00\ud83d')).not.toThrow();
    expect(estimateTokensAccurate('\u0000\u0001\u0002')).toBeGreaterThan(0);
    expect(estimateTokensAccurate('word '.repeat(10_000))).toBeGreaterThan(10_000);
    expect(estimateTokensUpperBound('你好'.repeat(5_000))).toBeGreaterThan(5_000);
  });

  it('prices indentation runs and box drawing far below the legacy ratio', () => {
    const indent = FIXTURES.find((f) => f.tag === 'indent')!.text;
    const actual = actualTokens(indent).mean;
    const est = estimateTokensAccurate(indent);
    expect(Math.abs(est - actual) / actual).toBeLessThan(0.2);
    const box = FIXTURES.find((f) => f.tag === 'box-drawing')!.text;
    const boxActual = actualTokens(box).mean;
    const boxEst = estimateTokensAccurate(box);
    expect(boxEst).toBeLessThan(boxActual * 1.8);
  });
});

describe('estimateJsonTokens', () => {
  it('matches estimating the compact JSON string in the requested mode', () => {
    const payload = { items: [{ symbol_id: 'a::b#c', name: 'b', line: 12 }], total: 1 };
    const text = JSON.stringify(payload);
    expect(estimateJsonTokens(payload)).toBe(estimateTokensUpperBound(text));
    expect(estimateJsonTokens(payload, 'accurate')).toBe(estimateTokensAccurate(text));
    expect(estimateJsonTokens(payload, 'conservative')).toBe(estimateTokensUpperBound(text));
  });

  it('handles primitive and unserializable values without throwing', () => {
    expect(estimateJsonTokens(null)).toBe(estimateTokensUpperBound('null'));
    expect(estimateJsonTokens(42)).toBe(estimateTokensUpperBound('42'));
    const cyclic: Record<string, unknown> = {};
    cyclic.self = cyclic;
    expect(estimateJsonTokens(cyclic)).toBe(0);
  });
});
