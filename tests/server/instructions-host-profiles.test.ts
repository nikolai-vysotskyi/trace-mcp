import { encode } from 'gpt-tokenizer';
import { describe, expect, it } from 'vitest';
import {
  CLIENT_PROFILE_NAMES,
  type ClientProfile,
  getClientProfile,
  retargetInstructions,
} from '../../src/server/client-profile.js';
import {
  HOST_TOOLS_GENERIC,
  buildInstructions,
  hostToolLines,
} from '../../src/server/instructions.js';
import { UNGATED_META_TOOLS } from '../../src/server/tool-filter.js';
import { resolvePreset } from '../../src/tools/project/presets.js';

/**
 * Instruction text is the one prompt every session pays for before its first
 * tool call. These tests pin what the compaction promised: per-host retargeting
 * reaches every generated block, the compact block stays within its measured
 * gpt-tokenizer budget, and verbosity levels remain ordered.
 */

const tokens = (text: string) => encode(text).length;

const surfaceFor = (preset: string) => {
  const resolved = resolvePreset(preset);
  if (!resolved) throw new Error(`unknown preset: ${preset}`);
  return (name: string) =>
    resolved === 'all' || (resolved as Set<string>).has(name) || UNGATED_META_TOOLS.has(name);
};

const genericFull = buildInstructions('none', 'full', 'off', () => true);
const genericMinimal = buildInstructions('none', 'minimal', 'off', () => true);

function profile(name: (typeof CLIENT_PROFILE_NAMES)[number]): ClientProfile {
  const p = getClientProfile(name);
  if (!p) throw new Error(`unknown profile: ${name}`);
  return p;
}

describe('host-aware instructions — retargeting', () => {
  const nonGeneric = CLIENT_PROFILE_NAMES.filter((name) => name !== 'generic');

  for (const name of nonGeneric) {
    it(`replaces generic host vocabulary for ${name}`, () => {
      const p = profile(name);
      const out = retargetInstructions(genericFull, p);

      expect(out).not.toContain('host tool names vary');
      expect(out).not.toContain('`content-match`');
      expect(out).not.toContain('Full-file `read` for discovery');
      expect(out).not.toContain('instead of `read`/`content-match`/`glob`');

      expect(out).toContain(p.hostTools.rubric);
      expect(out).toContain(`Full-file ${p.hostTools.read} for discovery: not the move`);
      expect(out).toContain(`${p.hostTools.grep} or ${p.hostTools.glob} over source: not the move`);
      expect(out).toContain(`After every ${p.hostTools.edit} → \`register_edit\``);
    });

    it(`retargets the minimal verbosity line for ${name}`, () => {
      const p = profile(name);
      const min = retargetInstructions(genericMinimal, p);
      expect(min).toContain(
        `instead of ${p.hostTools.read}/${p.hostTools.grep}/${p.hostTools.glob}`,
      );
      expect(min).not.toContain('`content-match`');
    });

    it(`retargets the minimal preset block for ${name}`, () => {
      const p = profile(name);
      const preset = buildInstructions('none', 'full', 'off', surfaceFor('minimal'));
      const out = retargetInstructions(preset, p);
      expect(out).not.toContain('host tool names vary');
      expect(out).toContain(p.hostTools.rubric);
      // minimal traded register_edit for verify_patch (Rust/TS parity), so the
      // surface-gated editing hint is absent there; standard still carries it.
      expect(out).not.toContain(`After every ${p.hostTools.edit} → \`register_edit\``);
      const standard = retargetInstructions(
        buildInstructions('none', 'full', 'off', surfaceFor('standard')),
        p,
      );
      expect(standard).toContain(`After every ${p.hostTools.edit} → \`register_edit\``);
    });

    it(`retargeting ${name} is idempotent`, () => {
      const p = profile(name);
      const once = retargetInstructions(genericFull, p);
      expect(retargetInstructions(once, p)).toBe(once);
    });
  }

  it('keeps generic output identical to the un-retargeted build', () => {
    const p = profile('generic');
    expect(p.hostTools).toEqual(HOST_TOOLS_GENERIC);
    expect(retargetInstructions(genericFull, p)).toBe(genericFull);
    expect(retargetInstructions(genericMinimal, p)).toBe(genericMinimal);
    expect(retargetInstructions('', p)).toBe('');
  });

  it('loses no line in retargeting (same line count, only names swapped)', () => {
    for (const name of CLIENT_PROFILE_NAMES) {
      const p = profile(name);
      const out = retargetInstructions(genericFull, p);
      expect(out.split('\n').length).toBe(genericFull.split('\n').length);
      expect(hostToolLines(p.hostTools).length).toBe(hostToolLines(HOST_TOOLS_GENERIC).length);
    }
  });
});

describe('host-aware instructions — verbosity ordering', () => {
  it('orders none < minimal < full for every profile', () => {
    const none = buildInstructions('none', 'none', 'off', () => true);
    expect(none).toBe('');
    for (const name of CLIENT_PROFILE_NAMES) {
      const p = profile(name);
      const min = retargetInstructions(genericMinimal, p);
      const full = retargetInstructions(genericFull, p);
      expect(tokens(min)).toBeGreaterThan(0);
      expect(tokens(min)).toBeLessThan(tokens(full));
      expect(tokens(full) - tokens(min)).toBeGreaterThan(400);
    }
  });

  it('orders none < minimal < full for every preset', () => {
    for (const preset of ['standard', 'minimal', 'router']) {
      const surface = surfaceFor(preset);
      const min = buildInstructions('none', 'minimal', 'off', surface);
      const full = buildInstructions('none', 'full', 'off', surface);
      expect(tokens(min)).toBeLessThan(tokens(full));
    }
  });

  it('appends the behavior block without reordering the routing text', () => {
    const off = buildInstructions('none', 'full', 'off', () => true);
    const strict = buildInstructions('none', 'full', 'strict', () => true);
    expect(strict.startsWith(off)).toBe(true);
    expect(tokens(strict)).toBeGreaterThan(tokens(off));
  });
});

describe('host-aware instructions — token budgets', () => {
  // Baseline before the compaction (gpt-tokenizer, frameworks: 'none'):
  // all-surface full 899, strict 1204, standard 845, minimal preset 678,
  // router 248, minimal 109. Budgets are measured values plus headroom.
  // Re-measured 2026-12-24 after slimming the default surface: minimal preset
  // 559, standard 749, router 217 (all-surface values unchanged).
  it('all-surface full stays under 830 tokens (was 899)', () => {
    expect(tokens(genericFull)).toBeLessThanOrEqual(830);
  });

  it('all-surface full + strict stays under 1140 tokens (was 1204)', () => {
    const strict = buildInstructions('none', 'full', 'strict', () => true);
    expect(tokens(strict)).toBeLessThanOrEqual(1140);
  });

  it('minimal preset stays under 590 tokens (was 678)', () => {
    const out = buildInstructions('none', 'full', 'off', surfaceFor('minimal'));
    expect(tokens(out)).toBeLessThanOrEqual(590);
  });

  it('standard preset stays under 775 tokens (was 845)', () => {
    const out = buildInstructions('none', 'full', 'off', surfaceFor('standard'));
    expect(tokens(out)).toBeLessThanOrEqual(775);
  });

  it('router preset stays under 230 tokens (was 248)', () => {
    const out = buildInstructions('none', 'full', 'off', surfaceFor('router'));
    expect(tokens(out)).toBeLessThanOrEqual(230);
  });

  it('minimal verbosity stays under 125 tokens for every profile (was 109 generic)', () => {
    for (const name of CLIENT_PROFILE_NAMES) {
      const out = retargetInstructions(genericMinimal, profile(name));
      expect(tokens(out)).toBeLessThanOrEqual(125);
    }
  });

  it('every profile full block stays under 830 tokens', () => {
    for (const name of CLIENT_PROFILE_NAMES) {
      const out = retargetInstructions(genericFull, profile(name));
      expect(tokens(out)).toBeLessThanOrEqual(830);
    }
  });
});
