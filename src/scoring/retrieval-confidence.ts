/**
 * Calibrated retrieval confidence (0–1) for ranked-list responses.
 *
 * Signals fused (in order of weight):
 *   - top1_strength    (40%)  How high the top result's score is, normalized to [0,1].
 *   - top_gap          (25%)  Gap between top1 and top2 — large gap = unambiguous match.
 *   - identity_match   (20%)  Top result name/fqn exactly equals the query (case-insensitive).
 *   - freshness        (15%)  Share of results in 'fresh' state.
 *
 * The output is intentionally a single number so an agent can gate follow-up reads
 * on `_meta.confidence > 0.6` without parsing structure.
 *
 * Calibration is heuristic for v1 — Phase 4 will tune per-repo from a ranking ledger.
 */

import type { FreshnessLevel, FreshnessSummary } from './freshness.js';
import { minMax } from '../util/minmax.js';

export interface ConfidenceWeights {
  top1_strength: number;
  top_gap: number;
  identity_match: number;
  freshness: number;
}

const DEFAULT_WEIGHTS: ConfidenceWeights = {
  top1_strength: 0.4,
  top_gap: 0.25,
  identity_match: 0.2,
  freshness: 0.15,
};

export interface ConfidenceInput {
  /** Result scores in descending order. Empty / single-element arrays are handled. */
  scores: number[];
  /** Optional name/fqn of the top result — checked against `query` for identity match. */
  topName?: string | null;
  topFqn?: string | null;
  /** Optional original query — only used for identity match. */
  query?: string;
  /** Per-result freshness levels in the same order as `scores`. */
  freshness?: FreshnessLevel[];
  /** Pre-aggregated freshness summary (alternative to passing per-entry levels). */
  freshnessSummary?: FreshnessSummary;
  weights?: Partial<ConfidenceWeights>;
}

export interface ConfidenceBreakdown {
  /** Calibrated confidence in [0, 1]. */
  confidence: number;
  /** Categorical bucket — handy for hint messages and logs. */
  level: 'low' | 'medium' | 'high';
  /** Per-channel contributions in [0, 1] for transparency. */
  signals: {
    top1_strength: number;
    top_gap: number;
    identity_match: number;
    freshness: number;
  };
}

/**
 * Compute a calibrated confidence breakdown for a ranked retrieval response.
 * Returns `null` when the input has no scores — callers should attach `_meta.confidence`
 * only when this returns a value.
 */
export function computeRetrievalConfidence(input: ConfidenceInput): ConfidenceBreakdown | null {
  if (!input.scores || input.scores.length === 0) return null;

  const weights = { ...DEFAULT_WEIGHTS, ...(input.weights ?? {}) };
  const sum = weights.top1_strength + weights.top_gap + weights.identity_match + weights.freshness;
  // Normalize so partial weight overrides still produce [0,1].
  const norm = sum > 0 ? sum : 1;
  const w = {
    top1_strength: weights.top1_strength / norm,
    top_gap: weights.top_gap / norm,
    identity_match: weights.identity_match / norm,
    freshness: weights.freshness / norm,
  };

  const top1 = input.scores[0] ?? 0;
  const top2 = input.scores[1] ?? 0;
  const maxScore = minMax(input.scores).max;

  const top1Strength = clamp01(maxScore > 0 ? top1 / maxScore : 0);
  const topGap = clamp01(maxScore > 0 ? Math.max(0, top1 - top2) / maxScore : 0);

  const identityMatch = input.query
    ? identityScore(input.query, input.topName ?? null, input.topFqn ?? null)
    : 0;

  const freshnessScore = freshnessSignal(
    input.freshness,
    input.freshnessSummary,
    input.scores.length,
  );

  // Competitive-tie damping: a pile-up at the top score is evidence that the
  // ranker is not discriminating between candidates. Scale gently (max 0.2)
  // so a 4-way tie still lands in the medium bucket rather than flipping to
  // low, while a large tie pile-up does fall below the 0.4 gate.
  //
  // Only damp when scores actually vary. Non-ranked callers (find_usages,
  // get_context_bundle, get_task_context) pass a synthetic constant 1 for
  // every item; damping those would make confidence shrink purely as the
  // list grows even though there is no ranker to be non-discriminating.
  let tieCount = 1;
  for (let i = 1; i < input.scores.length; i++) {
    const s = input.scores[i];
    if (typeof s === 'number' && Number.isFinite(s) && Math.abs(s - top1) <= 1e-9) {
      tieCount += 1;
    } else {
      break;
    }
  }
  const hasScoreVariation = input.scores.some(
    (s) => typeof s === 'number' && Number.isFinite(s) && Math.abs(s - top1) > 1e-9,
  );
  const tiePenalty = hasScoreVariation ? Math.min(0.2, 0.025 * (tieCount - 1)) : 0;

  const confidence = clamp01(
    w.top1_strength * top1Strength +
      w.top_gap * topGap +
      w.identity_match * identityMatch +
      w.freshness * freshnessScore -
      tiePenalty,
  );

  return {
    confidence: round3(confidence),
    level: confidence >= 0.7 ? 'high' : confidence >= 0.4 ? 'medium' : 'low',
    signals: {
      top1_strength: round3(top1Strength),
      top_gap: round3(topGap),
      identity_match: round3(identityMatch),
      freshness: round3(freshnessScore),
    },
  };
}

/** Lowercase alphanumeric-only form used for identifier comparison. */
function normalizeIdentifier(value: string): string {
  return value.toLowerCase().replace(/[^a-z0-9]/g, '');
}

/** Query tokens normalized for natural-language symbol mention detection. */
function normalizedQueryTokens(query: string): string[] {
  return query
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((t) => t.length > 0);
}

/**
 * True when a normalized symbol name appears as one query token or as the
 * concatenation of 2-3 adjacent query tokens (e.g. "get user profile" →
 * `getuserprofile` matching `getUserProfile`).
 */
function queryMentionsName(query: string, normalizedName: string): boolean {
  if (normalizedName.length < 3) return false;
  const tokens = normalizedQueryTokens(query);
  if (tokens.length === 0) return false;
  for (let i = 0; i < tokens.length; i++) {
    let joined = '';
    for (let j = i; j < tokens.length && j < i + 3; j++) {
      joined += tokens[j];
      if (joined.length > normalizedName.length) break;
      if (joined === normalizedName) return true;
    }
  }
  return false;
}

function identityScore(query: string, name: string | null, fqn: string | null): number {
  const q = query.trim().toLowerCase();
  if (q.length === 0) return 0;
  const n = (name ?? '').trim().toLowerCase();
  const f = (fqn ?? '').trim().toLowerCase();
  if (n === q || f === q) return 1;

  // Separator-insensitive exact match: `auth_service` vs `AuthService`
  // (camelCase vs snake_case) is an exact identity signal even though raw
  // string equality misses it.
  const qNorm = normalizeIdentifier(q);
  const nNorm = normalizeIdentifier(n);
  const fNorm = normalizeIdentifier(f);
  if (qNorm.length > 0 && (qNorm === nNorm || qNorm === fNorm)) return 1;

  // Partial credit when the query exactly matches the trailing FQN segment
  // (e.g. "Foo" vs "pkg.sub.Foo"). Kept at 0.7 — pinned by tests and the
  // recorded wire fixtures.
  if (f.endsWith(`.${q}`) || f.endsWith(`/${q}`) || f.endsWith(`::${q}`)) return 0.7;
  if (f.length > 0 && qNorm.length > 0) {
    const lastSegment = f
      .split(/(?:::|[#./\\])+/)
      .filter(Boolean)
      .pop();
    if (lastSegment && normalizeIdentifier(lastSegment) === qNorm) return 0.7;
  }

  // Natural-language query that names the symbol ("how does getUserProfile
  // work" or "how does get user profile work") — still strong evidence,
  // slightly below an exact lookup.
  if (nNorm.length > 0 && queryMentionsName(query, nNorm)) return 0.85;
  return 0;
}

function freshnessSignal(
  levels: FreshnessLevel[] | undefined,
  summary: FreshnessSummary | undefined,
  totalResults: number,
): number {
  if (summary) {
    const total = summary.fresh + summary.edited_uncommitted + summary.stale_index;
    return total > 0 ? summary.fresh / total : 1;
  }
  if (levels && levels.length > 0) {
    let fresh = 0;
    for (const l of levels) {
      if (l === 'fresh') fresh += 1;
    }
    return fresh / levels.length;
  }
  // No freshness signal available → treat as fully fresh; the freshness channel
  // shouldn't penalize tools that don't yet emit per-entry freshness.
  return totalResults > 0 ? 1 : 0;
}

function clamp01(n: number): number {
  if (Number.isNaN(n)) return 0;
  if (n < 0) return 0;
  if (n > 1) return 1;
  return n;
}

function round3(n: number): number {
  return Math.round(n * 1000) / 1000;
}
