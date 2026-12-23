/**
 * Token counting for the token-economy benchmark.
 *
 * One tokenizer for every number: `gpt-tokenizer`'s o200k_base, the same
 * tokenizer `scripts/bench-response-tokens.ts` and the calibrated estimator
 * tests use. Counts are exact encodes of the wire text — never a chars/4
 * estimate.
 */
import { encode } from 'gpt-tokenizer/encoding/o200k_base';

export const TOKENIZER_ID = 'gpt-tokenizer/o200k_base';

export interface TextMeasurement {
  chars: number;
  bytes: number;
  tokens: number;
}

export function countTokens(text: string): number {
  if (!text) return 0;
  return encode(text).length;
}

export function measureText(text: string): TextMeasurement {
  return {
    chars: text.length,
    bytes: Buffer.byteLength(text, 'utf8'),
    tokens: countTokens(text),
  };
}

/** Percent change from `base` to `alt`; 0 when both are zero. */
export function percentDelta(base: number, alt: number): number {
  if (base === 0) return alt === 0 ? 0 : 100;
  return Number((((alt - base) / base) * 100).toFixed(2));
}
