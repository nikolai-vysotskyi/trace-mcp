/**
 * OpenAI-compatible usage accounting for the one-shot runner.
 *
 * Accumulates prompt_tokens, completion_tokens, optional
 * completion_tokens_details.reasoning_tokens, and total_tokens across every
 * model request (including JSON repair and verification retries).
 */
import type { OneshotTokens } from './types.js';

export function createOneshotTokens(): OneshotTokens {
  return { prompt: 0, completion: 0, reasoning: 0, total: 0 };
}

function nonNegNumber(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0;
}

/** Add one API response's `usage` object into the running totals. */
export function accumulateUsage(tokens: OneshotTokens, usage: unknown): void {
  if (!usage || typeof usage !== 'object' || Array.isArray(usage)) return;
  const u = usage as Record<string, unknown>;
  const prompt = nonNegNumber(u.prompt_tokens);
  const completion = nonNegNumber(u.completion_tokens);
  const details = u.completion_tokens_details;
  const reasoning =
    details && typeof details === 'object' && !Array.isArray(details)
      ? nonNegNumber((details as Record<string, unknown>).reasoning_tokens)
      : 0;
  const rawTotal = u.total_tokens;
  const total =
    typeof rawTotal === 'number' && Number.isFinite(rawTotal) && rawTotal >= 0
      ? rawTotal
      : prompt + completion;

  tokens.prompt += prompt;
  tokens.completion += completion;
  tokens.reasoning += reasoning;
  tokens.total += total;
}
