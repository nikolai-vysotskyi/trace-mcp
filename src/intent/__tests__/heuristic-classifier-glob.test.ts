import { describe, expect, it } from 'vitest';
import { classifyBatch } from '../heuristic-classifier.js';

describe('heuristic classifier — custom glob hints', () => {
  const symbol = (filePath: string) => ({
    id: 1,
    name: 'createOrder',
    kind: 'function',
    fqn: null,
    filePath,
  });

  it('handles ** recursive globs without Regex SyntaxError', () => {
    const out = classifyBatch([symbol('src/orders/create.ts')], {
      orders: ['src/orders/**'],
    });
    expect(out.get(1)?.domainPath).toEqual(['orders']);
    expect(out.get(1)?.confidence).toBe(0.9);
  });

  it('supports **/ matching zero directories and * staying within a segment', () => {
    const zero = classifyBatch([symbol('src/create.ts')], { orders: ['src/**/*.ts'] });
    expect(zero.get(1)?.domainPath).toEqual(['orders']);

    const deep = classifyBatch([symbol('src/a/b/create.ts')], { orders: ['src/**/*.ts'] });
    expect(deep.get(1)?.domainPath).toEqual(['orders']);

    const single = classifyBatch([symbol('src/create.ts')], { orders: ['src/*.ts'] });
    expect(single.get(1)?.domainPath).toEqual(['orders']);

    const tooDeep = classifyBatch([symbol('src/a/create.ts')], { orders: ['src/*.ts'] });
    expect(tooDeep.get(1)?.domainPath).not.toEqual(['orders']);
  });

  it('ignores regex metacharacters in patterns rather than throwing', () => {
    const out = classifyBatch([symbol('src/orders/(v2)/create.ts')], {
      orders: ['src/orders/(v2)/*.ts'],
    });
    expect(out.get(1)?.domainPath).toEqual(['orders']);
  });
});
