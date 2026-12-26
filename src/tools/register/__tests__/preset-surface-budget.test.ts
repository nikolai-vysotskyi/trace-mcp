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
import type { TraceMcpConfig } from '../../../config.js';
import {
  ALWAYS_ADVERTISED_META_TOOLS,
  createToolFilter,
  DEFERRED_META_TOOLS,
} from '../../../server/tool-filter.js';
import { TOOL_PRESETS } from '../../project/presets.js';
import { captureAllTools } from './_capture-tools.js';

const ALL_TOOLS = captureAllTools();

/** Serialized size of the `tools` array a client receives for `preset`. */
function presetPayloadChars(preset: string): { chars: number; tools: number; names: string[] } {
  const filter = createToolFilter({ tools: { preset } } as unknown as TraceMcpConfig);
  const payload = ALL_TOOLS.filter((t) => filter(t.name)).map((t) => ({
    name: t.name,
    description: t.description,
    inputSchema: z.toJSONSchema(z.object(t.schemaShape)),
  }));
  return {
    chars: JSON.stringify(payload).length,
    tools: payload.length,
    names: payload.map((t) => t.name),
  };
}

/**
 * Measured 2026-12-26 against this reconstruction after ablation A1 deferred
 * the eight on-demand meta-tools from the shipped `minimal` default (11 tools
 * left: 10 preset members + `load_tools`; `batch` is already a member). Token
 * column is gpt-tokenizer (o200k) over the same serialized payload:
 *
 *   router        10 tools /   5,508 chars /  1,259 tok  (-96.6% vs full)
 *   state         20 tools /  14,263 chars /  3,280 tok  (-91.2%)
 *   minimal       11 tools /  15,255 chars /  3,582 tok  (-90.6%, shipped default)
 *   design        21 tools /  19,816 chars /  4,596 tok  (-87.8%)
 *   perf          35 tools /  33,773 chars /  7,911 tok  (-79.0%)
 *   review        33 tools /  35,805 chars /  8,348 tok  (-77.8%)
 *   security      36 tools /  40,087 chars /  9,320 tok  (-75.1%)
 *   architecture  42 tools /  41,709 chars /  9,665 tok  (-74.1%)
 *   dev           44 tools /  51,438 chars / 11,973 tok  (-68.1%)
 *   standard      57 tools /  62,881 chars / 14,584 tok  (-61.1%)
 *   full         164 tools / 162,270 chars / 37,365 tok
 *
 * Prior reading (2026-12-24): minimal 19 tools / 18,438 chars / 4,286 tok —
 * the A1 deferral removes the eight unused meta-tools (~3.3k chars) from the
 * default wire payload. Dropping the decision-memory quartet, diagnostics, call
 * graphs, feature/context bundles and query suggestions from `minimal` plus
 * trimming the default descriptions cut the shipped default payload by 47%
 * (TRA-402 token economy pass).
 *
 * Counts exclude framework-gated tools, which `captureAllTools` does not
 * register — `design` and `standard` each name five framework-gated tools, so
 * a project with the matching framework detected pays more than the row above.
 *
 * These sit below the TRA-250 live-daemon measurement because that path
 * serialized through a daemon with framework-gated tools active; the ratios,
 * which is what these ceilings guard, match. Headroom is ~10-15%: enough for a
 * tool or two, not enough to hide a preset drifting back toward the full surface.
 */
const PRESET_CHAR_CEILINGS: Record<string, number> = {
  // TRA-675. Membership is empty, so this is exactly UNGATED_META_TOOLS:
  // 10 tools / 5,508 chars / 1,259 tok against this reconstruction — 96.6%
  // below `full` (162,270 / 37,365) and 63.9% below the `minimal` default
  // (15,255 / 3,582). The ceiling leaves room for a meta-tool or two and none
  // for the preset quietly acquiring members.
  router: 6_500,
  // TRA-596 shipped this preset without a ceiling and nothing failed, because
  // the loop below used to iterate this map instead of TOOL_PRESETS — so the
  // preset went unguarded from #715 until now. 14,263 chars / 3,280 tok today.
  state: 16_000,
  // 11 tools / 15,255 chars / 3,582 tok today. The explicit default-surface
  // regression test below caps this one more tightly than the ceiling; this
  // entry keeps the loop covering every preset uniformly.
  minimal: 17_000,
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
    // gets its own hard regression cap: 10 preset members + `load_tools`,
    // under 17k chars of `tools/list` with full descriptions (15,255 chars /
    // 3,582 o200k tok measured 2026-12-26).
    const members = TOOL_PRESETS.minimal;
    expect(Array.isArray(members)).toBe(true);
    const { chars, tools } = presetPayloadChars('minimal');
    expect(members as string[]).toHaveLength(10);
    expect(tools).toBeLessThanOrEqual(12);
    expect(chars).toBeLessThanOrEqual(17_000);
  });

  it('defers the eight on-demand meta-tools from the shipped default (ablation A1)', () => {
    const { names } = presetPayloadChars('minimal');
    expect(DEFERRED_META_TOOLS.size).toBe(8);
    for (const name of DEFERRED_META_TOOLS) {
      expect(names, `${name} must be deferred from the default surface`).not.toContain(name);
    }
    for (const name of ALWAYS_ADVERTISED_META_TOOLS) {
      expect(names, `${name} must stay advertised`).toContain(name);
    }
    // `batch` is both a preset member and an always-advertised meta-tool; the
    // union is 10 preset members + `load_tools` = 11 tools.
    expect(names).toHaveLength(11);
  });

  it('keeps the full preset advertising the deferred meta-tools', () => {
    const { names } = presetPayloadChars('full');
    for (const name of DEFERRED_META_TOOLS) expect(names).toContain(name);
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
      const { names } = presetPayloadChars(preset);
      expect(names, `"${preset}" preset hides load_tools`).toContain('load_tools');
      expect(names, `"${preset}" preset hides batch`).toContain('batch');
    }
  });
});
