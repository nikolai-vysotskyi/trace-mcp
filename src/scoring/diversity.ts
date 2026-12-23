/**
 * Deterministic diversity re-ranking for candidate lists.
 *
 * Retrievers that expand from seeds (graph completion) or fuse multiple
 * channels can crowd the head with near-identical results from one group —
 * e.g. five neighbours of the same seed, or many symbols from one file. A
 * full MMR embedding pass is overkill for symbol lists; this greedy
 * "marginal utility" pass subtracts a small penalty per already-picked item
 * from the same group, so other groups surface earlier while every original
 * item is preserved.
 *
 * Pure and stable: ties resolve by higher raw score, then original order.
 * The `score` carried on items is never mutated — only ordering changes.
 */
export interface DiversifyOptions<T> {
  /** Key identifying a redundancy group (seed id, file path, …). */
  groupOf: (item: T) => string;
  /** Base score used for ranking (higher is better). */
  scoreOf: (item: T) => number;
  /** Optional cap on returned items. Defaults to unlimited. */
  limit?: number;
  /**
   * Penalty per previously selected item from the same group, expressed as a
   * fraction of the highest raw score. Default 0.15.
   */
  penalty?: number;
  /** Optional hard cap of items per group. Unlimited by default. */
  maxPerGroup?: number;
}

export function diversifyRanked<T>(items: readonly T[], options: DiversifyOptions<T>): T[] {
  if (items.length <= 1) {
    return options.limit != null ? items.slice(0, Math.max(0, options.limit)) : [...items];
  }

  const target = Math.max(0, options.limit ?? items.length);
  const penalty = options.penalty ?? 0.15;
  let topScore = 0;
  for (const item of items) {
    const s = options.scoreOf(item);
    if (Number.isFinite(s) && s > topScore) topScore = s;
  }
  if (topScore <= 0) topScore = 1;

  const remaining = [...items];
  const picked: T[] = [];
  const groupCounts = new Map<string, number>();

  while (remaining.length > 0 && picked.length < target) {
    let bestIdx = -1;
    let bestEffective = Number.NEGATIVE_INFINITY;
    let bestRaw = Number.NEGATIVE_INFINITY;

    for (let i = 0; i < remaining.length; i++) {
      const item = remaining[i]!;
      const group = options.groupOf(item);
      const count = groupCounts.get(group) ?? 0;
      if (options.maxPerGroup != null && count >= options.maxPerGroup) continue;
      const raw = options.scoreOf(item);
      const effective = raw - penalty * topScore * count;
      const strictlyBetter =
        effective > bestEffective + 1e-12 ||
        (Math.abs(effective - bestEffective) <= 1e-12 && raw > bestRaw);
      if (bestIdx < 0 || strictlyBetter) {
        bestIdx = i;
        bestEffective = effective;
        bestRaw = raw;
      }
    }

    if (bestIdx < 0) break;
    const [chosen] = remaining.splice(bestIdx, 1);
    if (chosen === undefined) break;
    picked.push(chosen);
    const group = options.groupOf(chosen);
    groupCounts.set(group, (groupCounts.get(group) ?? 0) + 1);
  }

  return picked;
}
