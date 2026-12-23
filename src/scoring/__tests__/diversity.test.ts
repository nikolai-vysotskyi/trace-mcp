import { describe, expect, it } from 'vitest';
import { diversifyRanked } from '../diversity.js';

interface Row {
  id: string;
  group: string;
  score: number;
}

const rows: Row[] = [
  { id: 'a1', group: 'a', score: 0.9 },
  { id: 'a2', group: 'a', score: 0.8 },
  { id: 'a3', group: 'a', score: 0.7 },
  { id: 'b1', group: 'b', score: 0.75 },
  { id: 'c1', group: 'c', score: 0.6 },
];

const opts = {
  groupOf: (r: Row) => r.group,
  scoreOf: (r: Row) => r.score,
  penalty: 0.15,
};

describe('diversifyRanked', () => {
  it('keeps pure score order when every item is in its own group', () => {
    const unique = rows.map((r) => ({ ...r, group: r.id }));
    const out = diversifyRanked(unique, opts);
    // Raw scores: a1 0.9, a2 0.8, b1 0.75, a3 0.7, c1 0.6 — no group repeats.
    expect(out.map((r) => r.id)).toEqual(['a1', 'a2', 'b1', 'a3', 'c1']);
  });

  it('surfaces another group before an over-represented group repeats', () => {
    const out = diversifyRanked(rows, opts);
    // a1 (0.9) picked; a2 effective 0.8 - 0.15*0.9 = 0.665 < b1 0.75 → b1 second.
    expect(out.slice(0, 3).map((r) => r.id)).toEqual(['a1', 'b1', 'a2']);
    // All items preserved; scores never mutated.
    expect(out).toHaveLength(rows.length);
    expect(out.find((r) => r.id === 'a2')?.score).toBe(0.8);
  });

  it('honors limit and maxPerGroup', () => {
    expect(diversifyRanked(rows, { ...opts, limit: 2 }).map((r) => r.id)).toEqual(['a1', 'b1']);
    const capped = diversifyRanked(rows, { ...opts, maxPerGroup: 1 });
    expect(capped.map((r) => r.group).sort()).toEqual(['a', 'b', 'c']);
  });

  it('is deterministic and handles empty/single input', () => {
    expect(diversifyRanked([], opts)).toEqual([]);
    expect(diversifyRanked([rows[0]!], opts)).toEqual([rows[0]]);
    expect(diversifyRanked(rows, opts).map((r) => r.id)).toEqual(
      diversifyRanked(rows, opts).map((r) => r.id),
    );
  });
});
