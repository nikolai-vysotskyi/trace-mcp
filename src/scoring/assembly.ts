import { estimateTokens } from '../utils/token-counter.js';

export interface ContextItem {
  id: string;
  score: number;
  /** Full source code of the symbol */
  source?: string;
  /** Just the signature */
  signature?: string;
  /** Metadata line (kind, fqn, file, etc.) */
  metadata: string;
}

export type DetailLevel = 'full' | 'no_source' | 'signature_only';

export interface AssembledItem {
  id: string;
  score: number;
  detail: DetailLevel;
  content: string;
  tokens: number;
}

interface AssembledContext {
  items: AssembledItem[];
  totalTokens: number;
  truncated: boolean;
}

export interface AssembleOptions {
  /**
   * Fill the budget with as many complete bodies as fit *before* spending any
   * tokens on signature/omission fallbacks. The default greedy order gives the
   * first oversized item its degraded stub immediately, which can consume the
   * last few tokens a later, small body needed. Used by the review-oriented
   * priority allocation in `assembleStructuredContext`.
   */
  fullFirst?: boolean;
}

/**
 * Greedy context assembly within a token budget.
 *
 * Items are sorted by score descending. For each item, we try:
 *   1. full (source + metadata)
 *   2. no_source (signature + metadata)
 *   3. signature_only (just signature)
 * We pick the highest detail level that fits the remaining budget.
 */
export function assembleContext(
  items: ContextItem[],
  tokenBudget: number,
  opts: AssembleOptions = {},
): AssembledContext {
  const sorted = [...items].sort((a, b) => b.score - a.score);
  return opts.fullFirst
    ? assembleFullFirst(sorted, tokenBudget)
    : assembleGreedy(sorted, tokenBudget);
}

function assembleGreedy(sorted: ContextItem[], tokenBudget: number): AssembledContext {
  const result: AssembledItem[] = [];
  let totalTokens = 0;
  let truncated = false;

  for (const item of sorted) {
    const remaining = tokenBudget - totalTokens;
    if (remaining <= 0) {
      truncated = true;
      break;
    }

    const assembled = tryAssemble(item, remaining);
    if (assembled) {
      result.push(assembled);
      totalTokens += assembled.tokens;
    } else {
      truncated = true;
    }
  }

  return { items: result, totalTokens, truncated };
}

/**
 * Two-pass packing: complete bodies first, then signature / omission markers
 * for whatever is left. Preserves the score order of the input in the result.
 */
function assembleFullFirst(sorted: ContextItem[], tokenBudget: number): AssembledContext {
  const chosen: Array<AssembledItem | undefined> = new Array(sorted.length);
  let totalTokens = 0;
  let truncated = false;

  // Pass 1 — full bodies only, best score first.
  for (let i = 0; i < sorted.length; i++) {
    const full = tryFull(sorted[i]);
    if (full && totalTokens + full.tokens <= tokenBudget) {
      chosen[i] = full;
      totalTokens += full.tokens;
    }
  }

  // Pass 2 — degraded entries for the items whose body did not fit (or that
  // were signature-only from the start), in the same score order.
  for (let i = 0; i < sorted.length; i++) {
    if (chosen[i]) continue;
    const remaining = tokenBudget - totalTokens;
    const degraded = remaining > 0 ? tryDegraded(sorted[i], remaining) : null;
    if (degraded) {
      chosen[i] = degraded;
      totalTokens += degraded.tokens;
    } else {
      truncated = true;
    }
  }

  return {
    items: chosen.filter((item): item is AssembledItem => item !== undefined),
    totalTokens,
    truncated,
  };
}

function tryFull(item: ContextItem): AssembledItem | null {
  if (!item.source) return null;
  const content = `${item.metadata}\n${item.source}`;
  const tokens = estimateTokens(content);
  return { id: item.id, score: item.score, detail: 'full', content, tokens };
}

function tryDegraded(item: ContextItem, remainingTokens: number): AssembledItem | null {
  // Try no_source (signature + metadata)
  if (item.signature) {
    // TRA-1144: when a body existed and the budget refused it, say so. A bare
    // signature reads like the whole answer — `module tests/test_requests.py`
    // was the entire context served for a 30,000-token file — and nothing in
    // the payload distinguished that from a symbol which genuinely has no body.
    const omitted = item.source
      ? `\n[body omitted — ${estimateTokens(item.source)} tokens, over this section's budget]`
      : '';
    const content = `${item.metadata}\n${item.signature}${omitted}`;
    const tokens = estimateTokens(content);
    if (tokens <= remainingTokens) {
      return { id: item.id, score: item.score, detail: 'no_source', content, tokens };
    }
  }

  // Try signature_only
  if (item.signature) {
    const tokens = estimateTokens(item.signature);
    if (tokens <= remainingTokens) {
      return {
        id: item.id,
        score: item.score,
        detail: 'signature_only',
        content: item.signature,
        tokens,
      };
    }
  }

  return null;
}

function tryAssemble(item: ContextItem, remainingTokens: number): AssembledItem | null {
  // Try full
  const full = tryFull(item);
  if (full && full.tokens <= remainingTokens) return full;
  return tryDegraded(item, remainingTokens);
}
