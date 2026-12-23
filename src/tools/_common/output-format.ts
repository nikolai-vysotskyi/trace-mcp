/**
 * Shared `output_format` encoder for MCP tool responses.
 *
 * Supports three formats:
 *   - "json"     — default, compact `JSON.stringify`
 *   - "markdown" — tool-specific; tools build markdown themselves before
 *                  reaching this helper. Passing "markdown" here is a
 *                  programming error.
 *   - "toon"     — Token-Oriented Object Notation (@toon-format/toon).
 *                  Lossless drop-in JSON replacement, 30-60% cheaper in
 *                  LLM tokens on tabular data.
 */
import { z } from 'zod';
import { encode as toonEncode } from '@toon-format/toon';
import { canonicalJson, sortKeysDeep } from './canonical-json.js';

export type OutputFormat = 'json' | 'markdown' | 'toon';

export const OutputFormatSchema = z
  .enum(['json', 'markdown', 'toon'])
  .optional()
  .describe(
    'Output format: "json" (default), "markdown" (tool-specific), or "toon" (30-60% fewer tokens on tabular data).',
  );

export function isToonRequested(format: unknown): format is 'toon' {
  return format === 'toon';
}

export function encodeResponse(
  payload: unknown,
  format: OutputFormat | undefined,
  options?: { deterministic?: boolean },
): string {
  if (format === 'markdown') {
    throw new Error(
      'encodeResponse: markdown is tool-specific; callers must build markdown themselves before reaching this helper',
    );
  }

  const deterministic = options?.deterministic === true;

  if (format === 'toon') {
    if (payload === null || payload === undefined || typeof payload !== 'object') {
      return JSON.stringify(payload);
    }
    try {
      const toEncode = deterministic ? sortKeysDeep(payload) : payload;
      return toonEncode(toEncode as Parameters<typeof toonEncode>[0]);
    } catch (err) {
      process.stderr.write(
        `[output-format] TOON encode failed, falling back to JSON: ${
          err instanceof Error ? err.message : String(err)
        }\n`,
      );
      return deterministic ? canonicalJson(payload) : JSON.stringify(payload);
    }
  }

  // Deterministic mode only changes key order; default (2-arg) output stays
  // byte-identical to JSON.stringify.
  return deterministic ? canonicalJson(payload) : JSON.stringify(payload);
}
