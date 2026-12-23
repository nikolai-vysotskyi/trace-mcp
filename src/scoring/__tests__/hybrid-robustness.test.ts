import { describe, expect, it } from 'vitest';
import { computeRecency, getTypeBonus } from '../hybrid.js';

describe('computeRecency robustness', () => {
  it('returns 0 for malformed timestamps instead of propagating NaN', () => {
    expect(computeRecency('not-a-date')).toBe(0);
    expect(computeRecency('')).toBe(0);
    const score = computeRecency('not-a-date');
    expect(Number.isNaN(score)).toBe(false);
  });

  it('clamps future timestamps to 1 (clock skew cannot exceed max recency)', () => {
    const now = new Date('2026-04-01T00:00:00Z');
    const future = new Date('2026-05-01T00:00:00Z');
    expect(computeRecency(future.toISOString(), now)).toBe(1);
  });

  it('handles a zero/negative maxAgeDays window without NaN', () => {
    const now = new Date('2026-04-01T00:00:00Z');
    expect(computeRecency(now.toISOString(), now, 0)).toBe(0);
  });
});

describe('getTypeBonus — remaining indexed kinds', () => {
  it('scores module/decorator kinds above the markdown floor', () => {
    expect(getTypeBonus('module')).toBeGreaterThan(0.1);
    expect(getTypeBonus('decorator')).toBeGreaterThan(0.1);
    expect(getTypeBonus('heading')).toBe(0.05);
    expect(getTypeBonus('tag')).toBe(0.05);
  });
});
