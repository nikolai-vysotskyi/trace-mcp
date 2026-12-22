import { describe, expect, it } from 'vitest';
import { assembleContext, type ContextItem } from '../../src/scoring/assembly.js';
import { assembleStructuredContext } from '../../src/scoring/structured-assembly.js';

function item(id: string, sourceChars: number, score = 1): ContextItem {
  return {
    id,
    score,
    source: 'x'.repeat(sourceChars),
    signature: `${id}()`,
    metadata: `// ${id}`,
  };
}

describe('assembleContext — fullFirst', () => {
  it('fits a later small body before spending tokens on an earlier omission notice', () => {
    const items = [item('big', 2000, 2), item('small', 80, 1)];

    // 30 estimated tokens: big's body cannot fit, small's can. The greedy path
    // spends tokens on big's no_source marker first and misses small's body.
    const greedy = assembleContext(items, 30);
    expect(greedy.items.find((i) => i.id === 'small')?.detail).not.toBe('full');

    const fullFirst = assembleContext(items, 30, { fullFirst: true });
    expect(fullFirst.items.find((i) => i.id === 'small')?.detail).toBe('full');
    expect(fullFirst.items.find((i) => i.id === 'big')?.detail).not.toBe('full');
    expect(fullFirst.totalTokens).toBeLessThanOrEqual(30);
  });

  it('preserves score ordering in the assembled result', () => {
    const items = [item('low', 10, 1), item('high', 10, 2), item('mid', 10, 1.5)];
    const result = assembleContext(items, 100_000, { fullFirst: true });
    expect(result.items.map((i) => i.id)).toEqual(['high', 'mid', 'low']);
  });
});

describe('assembleStructuredContext — allocation', () => {
  it('priority gives requested symbol bodies first call on the whole budget', () => {
    const request = {
      primary: [item('primary', 2000)],
      dependencies: [item('dep', 1000)],
      callers: [item('caller', 1000)],
      typeContext: [],
      totalBudget: 800,
    };

    // Legacy weighted split gives primary only 40% (=320 tokens), so its
    // ~578-token body is degraded even though the category leaves budget unused.
    const weighted = assembleStructuredContext(request);
    expect(weighted.primary[0]?.detail).not.toBe('full');

    const priority = assembleStructuredContext({ ...request, allocation: 'priority' });
    expect(priority.primary[0]?.detail).toBe('full');
    // Dependencies only get what remains after the requested bodies.
    expect(priority.totalTokens).toBeLessThanOrEqual(800);
    expect(priority.dependencies[0]?.detail).not.toBe('full');
  });

  it('priority skips low-value dependents when the primary bodies consume the budget', () => {
    const result = assembleStructuredContext({
      primary: [item('primary', 4000)],
      dependencies: [item('dep', 1000), item('dep2', 1000)],
      callers: [item('caller', 1000)],
      typeContext: [],
      totalBudget: 1200,
      allocation: 'priority',
    });
    expect(result.primary[0]?.detail).toBe('full');
    expect(result.dependencies.every((i) => i.detail !== 'full')).toBe(true);
    expect(result.totalTokens).toBeLessThanOrEqual(1200);
  });
});
