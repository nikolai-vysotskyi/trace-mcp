import { describe, expect, it } from 'vitest';
import { computeRetrievalConfidence } from '../retrieval-confidence.js';

const fresh = { fresh: 3, edited_uncommitted: 0, stale_index: 0, repo_is_stale: false };

describe('confidence calibration — identifier identity', () => {
  it('treats snake_case/camelCase variants as exact identity', () => {
    const snake = computeRetrievalConfidence({
      scores: [10, 2, 1],
      topName: 'AuthService',
      query: 'auth_service',
      freshnessSummary: fresh,
    })!;
    const unrelated = computeRetrievalConfidence({
      scores: [10, 2, 1],
      topName: 'SomethingElse',
      query: 'auth_service',
      freshnessSummary: fresh,
    })!;
    expect(snake.signals.identity_match).toBe(1);
    expect(unrelated.signals.identity_match).toBe(0);
    expect(snake.confidence).toBeGreaterThan(unrelated.confidence);
    expect(snake.level).toBe('high');
  });

  it('credits natural-language queries that mention the top symbol', () => {
    const phrase = computeRetrievalConfidence({
      scores: [10, 2, 1],
      topName: 'getUserProfile',
      query: 'how does getUserProfile work',
      freshnessSummary: fresh,
    })!;
    expect(phrase.signals.identity_match).toBe(0.85);
    expect(phrase.confidence).toBeGreaterThan(0.85);

    // Split words also count via adjacent-token joining.
    const split = computeRetrievalConfidence({
      scores: [10, 2, 1],
      topName: 'getUserProfile',
      query: 'how does get user profile work',
      freshnessSummary: fresh,
    })!;
    expect(split.signals.identity_match).toBe(0.85);
  });

  it('does not credit mentions when the symbol is not in the query', () => {
    const r = computeRetrievalConfidence({
      scores: [10, 2, 1],
      topName: 'getUserProfile',
      query: 'how does authentication work',
      freshnessSummary: fresh,
    })!;
    expect(r.signals.identity_match).toBe(0);
  });

  it('still gives trailing-FQN matches 0.7 (existing contract)', () => {
    const r = computeRetrievalConfidence({
      scores: [10, 2],
      topName: null,
      topFqn: 'pkg.sub.Foo',
      query: 'Foo',
      freshnessSummary: fresh,
    })!;
    expect(r.signals.identity_match).toBe(0.7);
  });
});

describe('confidence calibration — competitive ties', () => {
  it('damps confidence when several ranked results tie for the top score', () => {
    const uniqueTop = computeRetrievalConfidence({
      scores: [5, 4, 3],
      query: 'missing',
      freshnessSummary: fresh,
    })!;
    const fourWayTie = computeRetrievalConfidence({
      scores: [5, 5, 5, 5, 3],
      query: 'missing',
      freshnessSummary: fresh,
    })!;
    expect(fourWayTie.confidence).toBeLessThan(uniqueTop.confidence);
    // Moderate pile-up stays in the medium bucket.
    expect(fourWayTie.level).toBe('medium');
  });

  it('pushes a large ranked tie pile-up into the low bucket', () => {
    const r = computeRetrievalConfidence({
      scores: [...Array.from({ length: 10 }, () => 5), 3],
      query: 'missing',
      freshnessSummary: fresh,
    })!;
    expect(r.confidence).toBeLessThan(0.4);
    expect(r.level).toBe('low');
  });

  it('does not penalise uniform synthetic score lists by length', () => {
    const shortList = computeRetrievalConfidence({
      scores: Array.from({ length: 2 }, () => 1),
      freshnessSummary: fresh,
    })!;
    const longList = computeRetrievalConfidence({
      scores: Array.from({ length: 10 }, () => 1),
      freshnessSummary: fresh,
    })!;
    expect(longList.confidence).toBe(shortList.confidence);
    expect(longList.confidence).toBe(0.55);
    expect(longList.level).toBe('medium');
  });
});
