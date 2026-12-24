/**
 * What a session actually pays for `tools/list`, per preset (TRA-402).
 *
 * tool-schema-budget.test.ts measures the *whole* registered surface, which is
 * what a `full` session pays. Progressive disclosure only makes sense if the
 * small presets are meaningfully cheaper than that, and stay cheaper — a preset
 * that quietly grows back toward `full` gives up the win without anything
 * failing. So this reconstructs the serialized `tools/list` payload for each
 * preset and caps it.
 *
 * The reconstruction is the wire shape (`name` + `description` + JSON-Schema
 * `inputSchema`) rather than a diff of zod objects, for the reason TRA-186
 * settled: structural JSON Schema, not the prose, is most of the cost.
 */
import { describe, expect, it } from 'vitest';
import { z } from 'zod';
import { UNGATED_META_TOOLS } from '../../../server/tool-filter.js';
import { TOOL_PRESETS } from '../../project/presets.js';
import { captureAllTools } from './_capture-tools.js';

const ALL_TOOLS = captureAllTools();

/** Serialized size of the `tools` array a client receives for `preset`. */
function presetPayloadChars(preset: string): { chars: number; tools: number } {
  const members = TOOL_PRESETS[preset];
  const allowed =
    members === 'all' ? null : new Set([...(members as string[]), ...UNGATED_META_TOOLS]);
  const payload = ALL_TOOLS.filter((t) => !allowed || allowed.has(t.name)).map((t) => ({
    name: t.name,
    description: t.description,
    inputSchema: z.toJSONSchema(z.object(t.schemaShape)),
  }));
  return { chars: JSON.stringify(payload).length, tools: payload.length };
}

/**
 * Measured 2026-12-24 against this reconstruction after tightening the default
 * surface to 10 preset members (10 ungated meta tools) and rewriting the
 * default-surface descriptions. Token column is gpt-tokenizer (o200k) over
 * the same serialized payload:
 *
 *   router        10 tools /   5,508 chars /  1,259 tok  (-96.6% vs full)
 *   state         20 tools /  14,132 chars /  3,241 tok  (-91.2%)
 *   minimal       19 tools /  18,438 chars /  4,286 tok  (-88.8%, shipped default)
 *   design        21 tools /  19,584 chars /  4,527 tok  (-87.8%)
 *   perf          35 tools /  33,130 chars /  7,743 tok  (-79.4%)
 *   review        33 tools /  35,162 chars /  8,180 tok  (-78.1%)
 *   security      36 tools /  39,424 chars /  9,146 tok  (-75.5%)
 *   architecture  42 tools /  41,581 chars /  9,625 tok  (-74.1%)
 *   dev           44 tools /  50,791 chars / 11,806 tok  (-68.4%)
 *   standard      56 tools /  61,284 chars / 14,204 tok  (-61.9%, previous default)
 *   full         163 tools / 160,793 chars / 37,021 tok
 *
 * Prior reading (2026-09-03): minimal 28 tools / 34,257 chars / 7,857 tok;
 * standard 55 / 64,814 / 14,953; full 158 / 161,702 / 37,164. Dropping the
 * decision-memory quartet, diagnostics, call graphs, feature/context bundles
 * and query suggestions from `minimal` plus trimming the default descriptions
 * cut the shipped default payload by 47% (TRA-402 token economy pass).
 *
 * Counts exclude framework-gated tools, which `captureAllTools` does not
 * register — `design` and `standard` each name five framework-gated tools, so
 * a project with the matching framework detected pays more than the row above.
 *
 * These sit below the TRA-250 live-daemon measurement (minimal 32,914 /
 * standard 68,818 / full 187,790 chars) because that path serialized through a
 * daemon with framework-gated tools active; the ratios, which is what these
 * ceilings guard, match. Headroom is ~10-15%: enough for a tool or two, not
 * enough to hide a preset drifting back toward the full surface.
 */
const PRESET_CHAR_CEILINGS: Record<string, number> = {
  // TRA-675. Membership is empty, so this is exactly UNGATED_META_TOOLS:
  // 10 tools / 5,508 chars / 1,259 tok against this reconstruction — 96.6%
  // below `full` (160,793 / 37,021) and 69.5% below the `minimal` default
  // (18,438 / 4,286). The ceiling leaves room for a meta-tool or two and none
  // for the preset quietly acquiring members.
  router: 6_500,
  // TRA-596 shipped this preset without a ceiling and nothing failed, because
  // the loop below used to iterate this map instead of TOOL_PRESETS — so the
  // preset went unguarded from #715 until now. 14,132 chars / 3,241 tok today.
  state: 16_000,
  // 19 tools / 18,438 chars / 4,286 tok today. The explicit default-surface
  // regression test below caps this one more tightly than the ceiling; this
  // entry keeps the loop covering every preset uniformly.
  minimal: 20_500,
  review: 40_000,
  dev: 58_000,
  security: 45_500,
  design: 23_000,
  perf: 38_000,
  architecture: 47_500,
  standard: 69_500,
};

describe('per-preset tools/list budget (TRA-402)', () => {
  const full = presetPayloadChars('full');

  it('measures a full surface consistent with the always-on schema budget', () => {
    expect(full.tools).toBeGreaterThan(140);
  });

  // Iterate the presets, not the ceilings: a preset added without a ceiling is
  // exactly the case this file exists to catch, and iterating the ceilings made
  // it invisible (TRA-596's `state` preset shipped unguarded that way).
  for (const preset of Object.keys(TOOL_PRESETS)) {
    if (preset === 'full') continue;
    const ceiling = PRESET_CHAR_CEILINGS[preset];
    it(`keeps the "${preset}" tools/list payload under ${ceiling ?? '<no ceiling>'} chars`, () => {
      const { chars, tools } = presetPayloadChars(preset);
      expect(
        ceiling,
        `The "${preset}" preset has no entry in PRESET_CHAR_CEILINGS, so nothing stops it drifting ` +
          `back toward the full surface. It is ${chars} chars across ${tools} tools today — add a ` +
          'ceiling with ~10-15% headroom over that.',
      ).toBeDefined();
      expect(
        chars,
        `The "${preset}" surface is ${chars} chars across ${tools} tools, past the ${ceiling} ceiling. ` +
          'Every session on this preset pays it before asking a question — move the new tool out of the ' +
          'preset and let load_tools pull it in instead of raising the ceiling.',
      ).toBeLessThanOrEqual(ceiling);
    });
  }

  it('caps the shipped default (minimal) surface explicitly', () => {
    // The loop above already enforces minimal's ceiling, but the default
    // surface is the one every new session pays before asking anything, so it
    // gets its own hard regression cap: at most 20 advertised tools, under
    // 20k chars (~4.3k tokens) of tools/list. Measured 19 tools / 18,438
    // chars / 4,286 tok (gpt-tokenizer) on 2026-12-24.
    const members = TOOL_PRESETS.minimal;
    expect(Array.isArray(members)).toBe(true);
    const { chars, tools } = presetPayloadChars('minimal');
    expect(members as string[]).toHaveLength(10);
    expect(tools).toBeLessThanOrEqual(20);
    expect(chars).toBeLessThanOrEqual(20_000);
  });

  it('makes the minimal preset a real saving over the full surface', () => {
    const minimal = presetPayloadChars('minimal');
    const cut = (full.chars - minimal.chars) / full.chars;
    expect(
      cut,
      `minimal cuts only ${(cut * 100).toFixed(1)}% of the full tools/list payload ` +
        `(${full.chars} → ${minimal.chars}). Below 75% the deferral is not worth the escalation round-trip.`,
    ).toBeGreaterThanOrEqual(0.75);
  });

  it('carries the escalation path in every preset, so no tool is unreachable', () => {
    // The whole design rests on this: a preset that hides `load_tools` makes its
    // own deferred half permanently unreachable, which is the trade progressive
    // disclosure exists to avoid.
    for (const preset of Object.keys(TOOL_PRESETS)) {
      const members = TOOL_PRESETS[preset];
      const allowed =
        members === 'all' ? null : new Set([...(members as string[]), ...UNGATED_META_TOOLS]);
      expect(!allowed || allowed.has('load_tools'), `"${preset}" preset hides load_tools`).toBe(
        true,
      );
    }
  });
});
