import { afterEach, describe, expect, it } from 'vitest';
import { buildWorkPacket } from '../../src/workflow/packing.js';
import { prepareWorkPacket } from '../../src/workflow/prepare.js';
import {
  BRIEF_PREVIEW_LIMITS,
  buildBriefSummary,
  formatBriefSummary,
  formatBriefSummaryLines,
  normalizeUsage,
  previewText,
  shortKey,
  WORK_BRIEF_VERSION,
  type WorkOutcomeInput,
  type WorkUsageInput,
} from '../../src/workflow/summary.js';
import {
  createRepo,
  DEFAULT_PROFILE_PATH,
  removeRepo,
  SHOP_FILES,
  SHOP_GOAL,
  shopProfile,
  writeProfile,
} from './helpers.js';

const cleanups: string[] = [];

function setup() {
  const root = createRepo(SHOP_FILES);
  cleanups.push(root);
  writeProfile(root, shopProfile());
  return prepareWorkPacket({ root, profilePath: DEFAULT_PROFILE_PATH, goal: SHOP_GOAL });
}

afterEach(() => {
  while (cleanups.length > 0) {
    const dir = cleanups.pop();
    if (dir) removeRepo(dir);
  }
});

describe('previewText', () => {
  it('collapses whitespace and control characters to a single line', () => {
    expect(previewText('  fix\n\tprice   totals  ', 80)).toBe('fix price totals');
    expect(previewText('a\u0000b\u0007c', 80)).toBe('a b c');
    expect(previewText('a\u0085b\u2028c\u2029d', 80)).toBe('a b c d');
  });

  it('truncates with an ellipsis at the exact limit', () => {
    const text = previewText('a'.repeat(200), 80);
    expect(text).toHaveLength(80);
    expect(text.endsWith('…')).toBe(true);
    expect(previewText('short', 80)).toBe('short');
    expect(previewText('abcdef', 1)).toBe('a');
    expect(previewText('abc', 0)).toBe('');
  });
});

describe('normalizeUsage', () => {
  it('returns null for missing usage', () => {
    expect(normalizeUsage(null)).toBeNull();
    expect(normalizeUsage(undefined)).toBeNull();
  });

  it('projects non-negative integer token counts and sums input+output', () => {
    expect(normalizeUsage({ inputTokens: 7771, outputTokens: 343, cachedInputTokens: 0 })).toEqual({
      inputTokens: 7771,
      outputTokens: 343,
      cachedInputTokens: 0,
      totalTokens: 8114,
    });
    expect(normalizeUsage({ inputTokens: 10 })).toEqual({
      inputTokens: 10,
      outputTokens: null,
      cachedInputTokens: null,
      totalTokens: 10,
    });
    expect(normalizeUsage({ outputTokens: 0 })).toEqual({
      inputTokens: null,
      outputTokens: 0,
      cachedInputTokens: null,
      totalTokens: 0,
    });
  });

  it('turns negative, fractional, NaN, and non-number values into null', () => {
    const bad = {
      inputTokens: -5,
      outputTokens: 3.5,
      cachedInputTokens: Number.NaN,
    } as WorkUsageInput;
    expect(normalizeUsage(bad)).toEqual({
      inputTokens: null,
      outputTokens: null,
      cachedInputTokens: null,
      totalTokens: null,
    });
    const strings = { inputTokens: '10', outputTokens: null } as unknown as WorkUsageInput;
    expect(normalizeUsage(strings)).toEqual({
      inputTokens: null,
      outputTokens: null,
      cachedInputTokens: null,
      totalTokens: null,
    });
  });
});

describe('buildBriefSummary', () => {
  it('projects a pending packet into a compact deterministic summary with reusable keys', () => {
    const { packet } = setup();
    const summary = buildBriefSummary(packet);

    expect(summary.version).toBe(WORK_BRIEF_VERSION);
    expect(summary.profile).toBe('shop');
    expect(summary.goal).toBe(SHOP_GOAL);
    expect(summary.result).toBe('pending');
    expect(summary.failure).toBeNull();
    expect(summary.strategy).toBe(packet.selection.strategy);
    expect(summary.files).toEqual({ selected: 2, total: 3, omitted: 1 });
    expect(summary.lines).toEqual({
      selected: packet.stats.linesSelected,
      total: packet.stats.linesTotal,
    });
    expect(summary.tokens).toEqual({
      prompt: packet.stats.promptTokens,
      baseline: packet.stats.baselinePromptTokens,
      saved: packet.stats.savedTokens,
      savedPercent: packet.stats.savedPercent,
    });
    expect(summary.checks).toEqual([]);
    expect(summary.usage).toBeNull();
    expect(summary.keys).toEqual(packet.keys);
    expect(summary.keys).not.toBe(packet.keys); // copied, not aliased
  });

  it('reports ok outcomes with check statuses and normalized usage', () => {
    const { packet } = setup();
    const outcome: WorkOutcomeInput = {
      ok: true,
      checks: [
        { name: 'units', slot: 'test', ok: true, code: 0, ms: 41 },
        { name: 'lint', code: 0 },
      ],
      usage: { inputTokens: 7771, outputTokens: 343, cachedInputTokens: 0 },
      failure: 'ignored when ok',
    };
    const summary = buildBriefSummary(packet, outcome);
    expect(summary.result).toBe('ok');
    expect(summary.failure).toBeNull();
    expect(summary.checks).toEqual([
      { name: 'units', slot: 'test', status: 'ok', code: 0, ms: 41 },
      { name: 'lint', slot: null, status: 'ok', code: 0, ms: null },
    ]);
    expect(summary.usage).toEqual({
      inputTokens: 7771,
      outputTokens: 343,
      cachedInputTokens: 0,
      totalTokens: 8114,
    });
  });

  it('reports failed outcomes with one sanitized failure line and failing check codes', () => {
    const { packet } = setup();
    const summary = buildBriefSummary(packet, {
      ok: false,
      checks: [
        { name: 'units', ok: false, code: 1, ms: 12 },
        { name: 'weird\u0000name', code: 2 },
        { name: 'mystery' },
      ],
      failure: 'units failed (exit 1)\nsecond line\twith tab',
    });
    expect(summary.result).toBe('failed');
    expect(summary.failure).toBe('units failed (exit 1) second line with tab');
    expect(summary.checks.map((check) => check.status)).toEqual(['fail', 'fail', 'unknown']);
    expect(summary.checks[0]?.code).toBe(1);
    expect(summary.checks[1]?.name).toBe('weird name');

    const lines = formatBriefSummaryLines(summary);
    expect(lines[0]).toBe('work-profile shop — failed: units failed (exit 1) second line with tab');
    expect(lines.join('\n')).toContain(
      'checks: 2 failed, 1 unknown — units:fail(exit 1), weird name:fail(exit 2), mystery:?',
    );
  });

  it('derives check status from the exit code when ok is omitted', () => {
    const { packet } = setup();
    const summary = buildBriefSummary(packet, {
      ok: true,
      checks: [
        { name: 'zero', code: 0 },
        { name: 'nonzero', code: 1 },
        { name: 'none', code: null },
      ],
    });
    expect(summary.checks.map((check) => check.status)).toEqual(['ok', 'fail', 'unknown']);
  });

  it('previews long goals and failures to bounded lengths', () => {
    const { profile } = setup();
    const longGoal = `Fix ${'very long goal text '.repeat(20)}end`;
    const packet = buildWorkPacket({ profile, goal: longGoal });
    const summary = buildBriefSummary(packet, {
      ok: false,
      failure: 'x'.repeat(300),
    });
    expect(summary.goal).toHaveLength(BRIEF_PREVIEW_LIMITS.goal);
    expect(summary.goal.endsWith('…')).toBe(true);
    expect(summary.failure).toHaveLength(BRIEF_PREVIEW_LIMITS.failure);
    expect(summary.failure?.endsWith('…')).toBe(true);

    const shortGoal = buildBriefSummary(packet, null, { goalPreviewLength: 10 });
    expect(shortGoal.goal).toHaveLength(10);
    expect(shortGoal.goal.endsWith('…')).toBe(true);
  });

  it('never carries source text or raw filler in the summary', () => {
    const { packet } = setup();
    const summary = buildBriefSummary(packet);
    const serialized = JSON.stringify(summary);
    expect(serialized).not.toContain('calculateTotal adds item prices');
    expect(serialized).not.toContain('calculateTotal(items');
    expect(serialized).not.toContain('otherFiller1');
    expect(serialized).not.toContain('pf60');
    expect(serialized.length).toBeLessThan(2000);
  });
});

describe('formatBriefSummary', () => {
  it('renders a compact multi-line report and a single-line variant', () => {
    const { packet } = setup();
    const summary = buildBriefSummary(packet, {
      ok: true,
      checks: [{ name: 'units', ok: true, code: 0, ms: 41 }],
      usage: { inputTokens: 431, outputTokens: 72, cachedInputTokens: 0 },
    });
    const lines = formatBriefSummaryLines(summary);
    expect(lines).toEqual([
      'work-profile shop — ok',
      `goal: ${SHOP_GOAL}`,
      `context: goal-scan, 2/3 files (1 omitted), ${summary.lines.selected}/${summary.lines.total} lines, ` +
        `~${summary.tokens.prompt} tokens vs ~${summary.tokens.baseline} whole-profile ` +
        `(${summary.tokens.savedPercent}% saved)`,
      'checks: 1 ok — units:ok',
      'usage: in 431, out 72, total 503',
      `keys: packet=${shortKey(summary.keys.packet)} reuse=${shortKey(summary.keys.reuse)} resume=${shortKey(summary.keys.resume)}`,
    ]);
    const oneLine = formatBriefSummary(summary);
    expect(oneLine).toBe(lines.join(' · '));
    expect(oneLine).not.toContain('\n');
    expect(oneLine).toContain('work-profile shop — ok');
    expect(oneLine).toContain('goal: Fix calculateTotal rounding in the price module');
    expect(oneLine).toContain('keys: packet=');
  });

  it('shows cached tokens only when positive and uses unknown markers for null usage fields', () => {
    const { packet } = setup();
    const cached = buildBriefSummary(packet, {
      ok: true,
      usage: { inputTokens: 100, outputTokens: 10, cachedInputTokens: 40 },
    });
    expect(formatBriefSummary(cached)).toContain('usage: in 100, out 10, cached 40, total 110');

    const unknown = buildBriefSummary(packet, {
      ok: true,
      usage: { inputTokens: null, outputTokens: null, cachedInputTokens: null },
    });
    expect(formatBriefSummary(unknown)).toContain('usage: in ?, out ?, total ?');
  });

  it('omits the checks and usage lines when absent', () => {
    const { packet } = setup();
    const lines = formatBriefSummaryLines(buildBriefSummary(packet));
    expect(lines).toHaveLength(4);
    expect(lines.join('\n')).not.toContain('checks:');
    expect(lines.join('\n')).not.toContain('usage:');
  });

  it('shortKey abbreviates long keys but leaves short strings intact', () => {
    expect(shortKey('abcdef0123456789')).toBe('abcdef012345');
    expect(shortKey('short')).toBe('short');
  });
});
