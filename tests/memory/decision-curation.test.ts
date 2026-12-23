/**
 * Wave 5 decision-memory curation tests + fixture measurements.
 *
 * Locks in:
 *   - near-duplicate grouping (canonical selection, numeric safety, never
 *     merging contradictions)
 *   - deterministic contradiction detection (precision/recall 1.0 on the
 *     labelled 9-pair fixture) and staleness reasons
 *   - curated precision: 9/21 raw clean rows → 9/9 clean survivors
 *   - query relevance ranking: legacy MRR .314 / P@1 .111 → 1.0 / 1.0
 *   - context-token reduction: 3722 raw JSON tokens → 397 curated tokens
 *     (-89.3%) on the 21-row fixture; compact lines -77.4% vs clean JSON
 */
import { encode } from 'gpt-tokenizer';
import { describe, expect, it } from 'vitest';
import {
  assessDecisionStaleness,
  buildDecisionPromptContext,
  chooseCanonicalDecision,
  curateDecisionRows,
  decisionPairSimilarity,
  detectContradiction,
  estimateDecisionTokens,
  findContradictionPairs,
  findNearDuplicateGroups,
  formatDecisionLine,
  lexicalRelevance,
  mergeDecisionContents,
  mergeDecisionTags,
  parseChoiceClaim,
  rankDecisions,
  stemDecisionToken,
  summarizeDecisionContent,
} from '../../src/memory/decision-curation.js';
import type { DecisionRow } from '../../src/memory/decision-types.js';
import {
  QUALITY_CLEAN_IDS,
  QUALITY_CONTRADICTION_LOSER_IDS,
  QUALITY_CONTRADICTION_PAIRS,
  QUALITY_CORPUS,
  QUALITY_DUPLICATE_IDS,
  QUALITY_NOW,
  QUALITY_PROJECT_ROOT,
  QUALITY_RELEVANCE_QUERIES,
  QUALITY_STALE_IDS,
} from './fixtures/decision-quality-corpus.js';

function fixture(id: number): DecisionRow {
  const row = QUALITY_CORPUS.find((r) => r.id === id);
  if (!row) throw new Error(`missing fixture row ${id}`);
  return row;
}

describe('choice claims + contradiction detection', () => {
  it('parses explicit chosen/rejected technology and context', () => {
    const claim = parseChoiceClaim('Use PostgreSQL over MySQL for JSONB support');
    expect(claim.is_claim).toBe(true);
    expect(claim.chosen).toEqual([stemDecisionToken('postgresql')]);
    expect(claim.rejected).toEqual([stemDecisionToken('mysql')]);
    expect(claim.context).toEqual([stemDecisionToken('jsonb')]);
    expect(claim.negated).toBe(false);
  });

  it('parses switch/from/to and in-favour-of phrasings', () => {
    const switched = parseChoiceClaim('Switch from REST to GraphQL');
    expect(switched.chosen).toEqual([stemDecisionToken('graphql')]);
    expect(switched.rejected).toEqual([stemDecisionToken('rest')]);

    const favour = parseChoiceClaim('Drop the GraphQL gateway in favour of REST');
    expect(favour.chosen).toEqual([stemDecisionToken('rest')]);
    expect(favour.rejected).toContain(stemDecisionToken('graphql'));
  });

  it('detects negation polarity and normalizes negated targets into rejected', () => {
    const adopt = parseChoiceClaim('Adopt structured JSON logging');
    const avoid = parseChoiceClaim('Avoid structured JSON logging');
    expect(adopt.is_claim).toBe(true);
    expect(avoid.is_claim).toBe(true);
    expect(adopt.negated).toBe(false);
    expect(avoid.negated).toBe(true);
    // "Avoid X" states a rejection of X, not a choice of X.
    expect(avoid.chosen).toEqual([]);
    expect(avoid.rejected).toEqual(adopt.chosen);
  });

  it('does not flag a negated claim that agrees with a positive choice', () => {
    // "Use PostgreSQL over MySQL" and "Avoid MySQL" are consistent.
    const prefer = { ...fixture(8), id: 900, title: 'Use PostgreSQL over MySQL for JSONB support' };
    const avoidMysql = { ...fixture(8), id: 901, title: 'Avoid MySQL for JSONB support' };
    expect(detectContradiction(prefer, avoidMysql)).toBeNull();

    const usePostgres = { ...fixture(8), id: 902, title: 'Use PostgreSQL for JSONB support' };
    expect(detectContradiction(usePostgres, avoidMysql)).toBeNull();

    // But "Avoid MySQL" vs "Use MySQL" is a real negation conflict.
    const useMysql = { ...fixture(8), id: 903, title: 'Use MySQL for JSONB support' };
    expect(detectContradiction(useMysql, avoidMysql)?.reason).toBe('negation');
  });

  it('flags a fixture contradiction as opposite choice, negation, or context conflict', () => {
    expect(detectContradiction(fixture(1), fixture(4))?.reason).toBe('choice_conflict');
    expect(detectContradiction(fixture(8), fixture(9))?.reason).toBe('choice_conflict');
    expect(detectContradiction(fixture(10), fixture(9))?.reason).toBe('opposing_choice');
    expect(detectContradiction(fixture(13), fixture(14))?.reason).toBe('negation');
  });

  it('does not invent conflicts across different subjects or same-direction choices', () => {
    // Same chosen tech with different context is not a contradiction.
    expect(detectContradiction(fixture(1), fixture(2))).toBeNull();
    // Shared generic word "service" / different context must not conflict.
    const other: DecisionRow = {
      ...fixture(18),
      id: 900,
      title: 'Use Redis for billing service',
    };
    expect(detectContradiction(fixture(8), other)).toBeNull();
  });

  it('matches the labelled contradiction fixture at precision/recall 1.0', () => {
    const found = findContradictionPairs(QUALITY_CORPUS, { now: QUALITY_NOW });
    const foundKeys = new Set(
      found.map((p) => `${Math.min(p.a_id, p.b_id)}-${Math.max(p.a_id, p.b_id)}`),
    );
    const expectedKeys = new Set(
      QUALITY_CONTRADICTION_PAIRS.map(([a, b]) => `${Math.min(a, b)}-${Math.max(a, b)}`),
    );
    expect(foundKeys.size).toBe(expectedKeys.size);
    for (const key of expectedKeys) expect(foundKeys.has(key)).toBe(true);
    // Losers are the lower-quality rows (manual canonical wins).
    const losers = found.map((p) => p.loser_id);
    expect(new Set(losers)).toEqual(new Set(QUALITY_CONTRADICTION_LOSER_IDS));
  });
});

describe('near-duplicate detection + canonical selection', () => {
  it('groups fixture near-duplicates without merging contradictions', () => {
    const groups = findNearDuplicateGroups(QUALITY_CORPUS, { minSimilarity: 0.8 });
    expect(groups.map((g) => g.keepId)).toEqual([1, 8]);
    expect(groups[0].duplicateIds).toEqual([2, 3]);
    expect(groups[1].duplicateIds).toEqual([10]);
    for (const g of groups) {
      for (const dup of g.duplicates) {
        // A duplicate group must never contain a contradictory pair.
        expect(detectContradiction(g.keep, dup)).toBeNull();
      }
    }
  });

  it('keeps genuinely different numeric variants apart', () => {
    const a = { ...fixture(17), id: 100, title: 'Pin Node.js to the 20 LTS line' };
    const b = { ...fixture(17), id: 101, title: 'Pin Node.js to the 22 LTS line' };
    expect(decisionPairSimilarity(a, b).score).toBe(0);

    const d0 = {
      ...fixture(6),
      id: 102,
      title: 'Decision 0',
      content: 'A complete content sentence here.',
    };
    const d1 = {
      ...fixture(6),
      id: 103,
      title: 'Decision 1',
      content: 'A complete content sentence here.',
    };
    expect(decisionPairSimilarity(d0, d1).score).toBe(0);
  });

  it('prefers manual > approved > auto > mined, then confidence/content/hits', () => {
    const canonical = fixture(1);
    const duplicate = fixture(2);
    expect(chooseCanonicalDecision([duplicate, canonical]).id).toBe(1);

    const base = { ...fixture(8), id: 200, title: 'Shared title' };
    const approved = {
      ...base,
      id: 201,
      source: 'mined' as const,
      review_status: 'approved' as const,
    };
    const mined = { ...base, id: 202, source: 'mined' as const, confidence: 0.9 };
    expect(chooseCanonicalDecision([mined, approved]).id).toBe(201);
  });

  it('merges content without duplicating repeated sentences and unions tags', () => {
    const a = 'We use Redis for session storage because TTL expiry is reliable. Shared sentence.';
    const b =
      'Shared sentence. We use Redis for session storage because TTL expiry is reliable. Extra note about eviction.';
    const merged = mergeDecisionContents(a, b);
    expect(merged).toContain('Extra note about eviction.');
    expect(merged.match(/Shared sentence/g)).toHaveLength(1);
    expect(merged.match(/TTL expiry is reliable/g)).toHaveLength(1);
    expect(mergeDecisionTags(['caching', 'sessions'], ['Caching', 'ttl'])).toEqual([
      'caching',
      'sessions',
      'ttl',
    ]);
  });
});

describe('staleness assessment', () => {
  it('flags expired, low-confidence, and low-quality mined fixture rows', () => {
    const staleIds: number[] = [];
    for (const row of QUALITY_CORPUS) {
      const a = assessDecisionStaleness(row, {
        now: QUALITY_NOW,
        projectRoot: QUALITY_PROJECT_ROOT,
        checkLinks: true,
      });
      if (a.stale) staleIds.push(row.id);
    }
    expect(staleIds.sort((a, b) => a - b)).toEqual([...QUALITY_STALE_IDS]);

    const lowConf = assessDecisionStaleness(fixture(5), { now: QUALITY_NOW });
    expect(lowConf.reasons).toContain('low_confidence');
    const noisy = assessDecisionStaleness(fixture(6), { now: QUALITY_NOW });
    expect(noisy.reasons).toContain('low_quality');
    const expired = assessDecisionStaleness(fixture(7), { now: QUALITY_NOW });
    expect(expired.reasons).toContain('expired');
    expect(expired.reasons).toContain('aged');
    expect(expired.stale).toBe(true);
    // Clean canonical rows are not stale.
    expect(assessDecisionStaleness(fixture(1), { now: QUALITY_NOW }).stale).toBe(false);
  });

  it('treats age alone as soft (aged, not hard stale)', () => {
    const oldLost = {
      ...fixture(17),
      id: 500,
      title: 'Pin Node.js to the 20 LTS line',
      content: 'We pin Node.js to the 20 LTS line for deterministic builds across environments.',
      created_at: '2023-01-01T00:00:00.000Z',
      valid_from: '2023-01-01T00:00:00.000Z',
    };
    const a = assessDecisionStaleness(oldLost, { now: QUALITY_NOW });
    expect(a.aged).toBe(true);
    expect(a.stale).toBe(false);
    expect(a.reasons).toEqual(['aged']);
  });
});

describe('curation fixture metrics', () => {
  const curated = curateDecisionRows(QUALITY_CORPUS, {
    now: QUALITY_NOW,
    projectRoot: QUALITY_PROJECT_ROOT,
    maxItems: 8,
    useHeat: true,
    checkLinks: true,
  });

  it('drops duplicates, stale rows, and contradiction losers, then caps the context', () => {
    expect(curated.total_candidates).toBe(QUALITY_CORPUS.length);
    expect(curated.dropped).toEqual({
      duplicates: 3,
      stale: 3,
      contradicted: 6,
      overflow: 1,
    });
    expect(curated.included).toBe(8);
    expect(curated.removed_ids.duplicates.sort((a, b) => a - b)).toEqual([
      ...QUALITY_DUPLICATE_IDS,
    ]);
    expect(curated.removed_ids.stale.sort((a, b) => a - b)).toEqual([...QUALITY_STALE_IDS]);
    expect(curated.removed_ids.contradicted.sort((a, b) => a - b)).toEqual([
      ...QUALITY_CONTRADICTION_LOSER_IDS,
    ]);
    const clean = new Set<number>(QUALITY_CLEAN_IDS);
    expect(curated.rows.every((r) => clean.has(r.id))).toBe(true);
  });

  it('improves candidate precision from 9/21 (.429) to 9/9 (1.0) with zero duplicates', () => {
    const clean = new Set<number>(QUALITY_CLEAN_IDS);
    const rawPrecision =
      QUALITY_CORPUS.filter((r) => clean.has(r.id)).length / QUALITY_CORPUS.length;
    const rawDupeRate = QUALITY_DUPLICATE_IDS.length / QUALITY_CORPUS.length;
    const survivors = curateDecisionRows(QUALITY_CORPUS, {
      now: QUALITY_NOW,
      projectRoot: QUALITY_PROJECT_ROOT,
      maxItems: 99,
      checkLinks: true,
    });
    const curatedPrecision =
      survivors.rows.filter((r) => clean.has(r.id)).length / survivors.rows.length;
    expect(rawPrecision).toBeCloseTo(9 / 21, 3);
    expect(rawDupeRate).toBeGreaterThan(0);
    expect(survivors.rows).toHaveLength(9);
    expect(curatedPrecision).toBe(1);
    expect(survivors.removed_ids.duplicates).toHaveLength(3);
  });

  it('ranks query-relevant decisions top-1 (legacy MRR .314 / P@1 .111 → 1.0 / 1.0)', () => {
    const survivors = curateDecisionRows(QUALITY_CORPUS, {
      now: QUALITY_NOW,
      projectRoot: QUALITY_PROJECT_ROOT,
      maxItems: 99,
      checkLinks: true,
    }).rows;
    const legacyOrder = [...survivors]
      .sort((a, b) => {
        const pa = a.source === 'manual' || a.review_status === 'approved' ? 0 : 1;
        const pb = b.source === 'manual' || b.review_status === 'approved' ? 0 : 1;
        if (pa !== pb) return pa - pb;
        return a.valid_from < b.valid_from ? 1 : a.valid_from > b.valid_from ? -1 : 0;
      })
      .map((r) => r.id);

    let legacyRR = 0;
    let legacyTop1 = 0;
    let curatedRR = 0;
    let curatedTop1 = 0;
    for (const q of QUALITY_RELEVANCE_QUERIES) {
      const legacyRank = legacyOrder.indexOf(q.relevant) + 1;
      if (legacyRank > 0) legacyRR += 1 / legacyRank;
      if (legacyRank === 1) legacyTop1++;

      const ranked = rankDecisions(survivors, {
        now: QUALITY_NOW,
        projectRoot: QUALITY_PROJECT_ROOT,
        queryText: q.query,
        useHeat: false,
        checkLinks: true,
      });
      const curatedRank = ranked.findIndex((r) => r.id === q.relevant) + 1;
      if (curatedRank > 0) curatedRR += 1 / curatedRank;
      if (curatedRank === 1) curatedTop1++;
    }
    const n = QUALITY_RELEVANCE_QUERIES.length;
    expect(legacyRR / n).toBeCloseTo(0.314, 3);
    expect(legacyTop1 / n).toBeCloseTo(1 / 9, 3);
    expect(curatedRR / n).toBe(1);
    expect(curatedTop1 / n).toBe(1);
  });

  it('reduces prompt context tokens by ~89% vs raw JSON and ~77% vs clean JSON', () => {
    const rawTokens = encode(JSON.stringify(QUALITY_CORPUS)).length;
    const ctx = buildDecisionPromptContext(QUALITY_CORPUS, {
      now: QUALITY_NOW,
      projectRoot: QUALITY_PROJECT_ROOT,
      maxItems: 8,
      useHeat: true,
      checkLinks: true,
    });
    const ctxTokens = encode(ctx.text).length;
    expect(rawTokens).toBeGreaterThan(3000);
    expect(ctxTokens).toBeLessThan(500);
    expect(1 - ctxTokens / rawTokens).toBeGreaterThan(0.85);
    expect(ctx.estimated_tokens).toBeLessThan(rawTokens);
    expect(ctx.estimated_tokens).toBe(Math.ceil(ctx.text.length / 4));
    expect(ctx.included).toBe(8);
    // Compact context contains only curated survivor text.
    expect(ctx.text).not.toContain('Use Memcached');
    expect(ctx.text).not.toContain('Use MySQL');
    expect(ctx.text).not.toContain('investigation');
    expect(ctx.text).not.toContain('session cache layer');
    expect(ctx.text).not.toContain('Adopt Redis');
    expect(ctx.text.split('\n')).toHaveLength(9); // header + 8 lines

    const survivors = curateDecisionRows(QUALITY_CORPUS, {
      now: QUALITY_NOW,
      projectRoot: QUALITY_PROJECT_ROOT,
      maxItems: 99,
      checkLinks: true,
    }).rows;
    const cleanJsonTokens = encode(JSON.stringify(survivors)).length;
    const compactLines = survivors
      .map((r) => formatDecisionLine(r, { includeMetadata: false }))
      .join('\n');
    const compactTokens = encode(compactLines).length;
    expect(1 - compactTokens / cleanJsonTokens).toBeGreaterThan(0.7);
  });

  it('scores lexical relevance and formats concise prompt-friendly lines', () => {
    expect(lexicalRelevance(fixture(1), 'redis session cache')).toBeGreaterThan(0.8);
    expect(lexicalRelevance(fixture(1), 'graphql rest api')).toBeLessThan(0.2);
    const line = formatDecisionLine(fixture(1));
    expect(line).toMatch(/^#1 \[tech_choice\] Use Redis for session cache — /);
    expect(line).toContain('#1');
    expect(line).toContain('Use Redis for session cache');
    const compact = formatDecisionLine(fixture(1), { includeMetadata: false });
    expect(compact).not.toContain('2026-');
    expect(estimateDecisionTokens(line)).toBe(Math.ceil(line.length / 4));
    const summary = summarizeDecisionContent(
      'A deliberately long decision sentence with many words that should be cut at a word boundary cleanly',
      40,
    );
    expect(summary.length).toBeLessThanOrEqual(40);
    expect(summary.endsWith('…')).toBe(true);
    // Cut lands on a word boundary: the text before the ellipsis is a full
    // word from the source, not a chopped fragment like "senten…".
    const head = summary.slice(0, -1).trimEnd();
    const lastWord = head.split(/\s+/).pop() ?? '';
    expect(lastWord).toBe('sentence');
  });
});
