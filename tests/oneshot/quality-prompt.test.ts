import { describe, expect, it } from 'vitest';
import {
  DEFAULT_ONESHOT_EFFORT,
  DEFAULT_ONESHOT_TIMEOUT_MS,
  ONESHOT_QUALITY_BAR,
  ONESHOT_RESEARCH_FIRST,
  ONESHOT_SYSTEM_PROMPT,
  buildOneshotSystemPrompt,
  resolveOneshotEffort,
  resolveOneshotTimeoutMs,
  shouldIncludeQualityBar,
} from '../../src/oneshot/index.js';

function pack(mode: 'create' | 'edit' | 'understand', paths: string[]) {
  return { mode, files: paths.map((path) => ({ path })) };
}

describe('oneshot quality bar gating', () => {
  it('appends the generic quality bar only for create-mode packs with an HTML file', () => {
    expect(shouldIncludeQualityBar(pack('create', ['index.html', 'style.css', 'app.js']))).toBe(
      true,
    );
    expect(shouldIncludeQualityBar(pack('create', ['PAGE.HTM']))).toBe(true);

    const prompt = buildOneshotSystemPrompt(pack('create', ['index.html']));
    expect(prompt.startsWith(ONESHOT_SYSTEM_PROMPT)).toBe(true);
    expect(prompt).toContain(ONESHOT_QUALITY_BAR);
    expect(prompt).toContain(ONESHOT_RESEARCH_FIRST);
    expect(prompt.indexOf(ONESHOT_RESEARCH_FIRST)).toBeLessThan(
      prompt.indexOf(ONESHOT_QUALITY_BAR),
    );
    expect(prompt.endsWith('Keep the JSON reply format unchanged.')).toBe(true);
  });

  it('keeps edit, understand, and non-HTML packs on the unchanged base prompt', () => {
    const unchanged = [
      pack('edit', ['index.html']),
      pack('understand', ['index.html']),
      pack('create', ['app.js', 'style.css']),
      pack('edit', ['app.js']),
    ];
    for (const p of unchanged) {
      expect(shouldIncludeQualityBar(p)).toBe(false);
      expect(buildOneshotSystemPrompt(p)).toBe(ONESHOT_SYSTEM_PROMPT);
      expect(buildOneshotSystemPrompt(p)).not.toContain('Quality bar');
      expect(buildOneshotSystemPrompt(p)).not.toContain('Research-first');
    }
  });

  it('keeps the research-first discipline compact, generic, and complete', () => {
    const words = ONESHOT_RESEARCH_FIRST.trim().split(/\s+/).length;
    expect(words).toBeGreaterThanOrEqual(60);
    expect(words).toBeLessThanOrEqual(110);
    expect(ONESHOT_RESEARCH_FIRST).not.toMatch(/nokia|sms|ringtone|snake|game/i);
    for (const phrase of [
      'Research-first',
      'before coding',
      'real-world object',
      'do not invent it',
      'You have no tools',
      'established conventions',
      'UI/UX',
      'accessibility',
      'keyboard control',
      'aria-labels',
      'responsive',
      'SEO',
      'never ask the user questions you can answer yourself',
      're-read every requirement',
      'self-check',
      'fix any gap',
    ]) {
      expect(ONESHOT_RESEARCH_FIRST).toContain(phrase);
    }
    expect(ONESHOT_RESEARCH_FIRST).not.toMatch(/\buse (?:any|a) .*tool|look (?:it )?up/i);
    const addedWords = `${ONESHOT_QUALITY_BAR} ${ONESHOT_RESEARCH_FIRST}`
      .trim()
      .split(/\s+/).length;
    expect(addedWords).toBeLessThanOrEqual(395);
  });

  it('keeps the quality bar compact, generic, and complete', () => {
    const words = ONESHOT_QUALITY_BAR.trim().split(/\s+/).length;
    expect(words).toBeGreaterThanOrEqual(100);
    expect(words).toBeLessThanOrEqual(310);
    expect(ONESHOT_QUALITY_BAR).not.toMatch(/nokia|sms|ringtone|snake|game/i);
    for (const phrase of [
      'looks designed, not a wireframe',
      'is the hero',
      'add none the original lacks',
      'Page chrome is secondary',
      'control hints',
      'exactly two colours',
      'language of the request',
      '1280x720',
      '390 px',
      'nothing wider than the screen',
      'leave Enter and Space to a focused button',
      'only the visible screen',
      '<button>',
      'aria-labels',
      'keyboard control',
      'start/stop',
      'pause/restart',
      'clear/delete',
      'confirmation',
      'score or status',
      'external assets',
      'CDN links',
      'TODO',
      'check every item above',
      'Keep the JSON reply format unchanged',
    ]) {
      expect(ONESHOT_QUALITY_BAR).toContain(phrase);
    }
  });
});

describe('oneshot effort defaults', () => {
  it('defaults create+HTML patch asks to high and edit, non-HTML, and answer tasks to low', () => {
    expect(DEFAULT_ONESHOT_EFFORT).toBe('low');
    expect(resolveOneshotEffort(undefined, pack('create', ['index.html', 'app.js']))).toBe('high');
    expect(resolveOneshotEffort(undefined, pack('create', ['PAGE.HTM']))).toBe('high');
    expect(resolveOneshotEffort(undefined, pack('edit', ['index.html']))).toBe('low');
    expect(resolveOneshotEffort(undefined, pack('create', ['app.js', 'style.css']))).toBe('low');
    expect(resolveOneshotEffort(undefined, pack('understand', ['index.html']))).toBe('low');
    // Answer mode is never a greenfield create ask, even if the task/pack says create.
    expect(resolveOneshotEffort(undefined, pack('create', ['index.html']), 'answer')).toBe('low');
  });

  it('lets an explicit effort override the per-pack default, including low and medium', () => {
    expect(resolveOneshotEffort('low', pack('create', ['index.html']))).toBe('low');
    expect(resolveOneshotEffort('medium', pack('create', ['index.html']))).toBe('medium');
    expect(resolveOneshotEffort('max', pack('edit', ['app.js']))).toBe('max');
  });
});

describe('oneshot timeout defaults and env parsing', () => {
  it('defaults to 600 s and uses the env override when no explicit option is given', () => {
    expect(DEFAULT_ONESHOT_TIMEOUT_MS).toBe(600_000);
    expect(resolveOneshotTimeoutMs(undefined, {})).toBe(600_000);
    expect(resolveOneshotTimeoutMs(undefined, { TRACE_MCP_ONESHOT_TIMEOUT_MS: '45000' })).toBe(
      45_000,
    );
    expect(resolveOneshotTimeoutMs(undefined, { TRACE_MCP_ONESHOT_TIMEOUT_MS: ' 45000 ' })).toBe(
      45_000,
    );
  });

  it('prefers an explicit positive option over the env override', () => {
    expect(resolveOneshotTimeoutMs(12_345, { TRACE_MCP_ONESHOT_TIMEOUT_MS: '45000' })).toBe(12_345);
    expect(resolveOneshotTimeoutMs('90000', { TRACE_MCP_ONESHOT_TIMEOUT_MS: '45000' })).toBe(
      90_000,
    );
    expect(resolveOneshotTimeoutMs(1000.9, { TRACE_MCP_ONESHOT_TIMEOUT_MS: '45000' })).toBe(1000);
  });

  it('falls back to the default for invalid, zero, or negative values', () => {
    for (const bad of [undefined, null, 0, -1, Number.NaN, '', '0', '-5', 'abc', '1.5', {}]) {
      expect(resolveOneshotTimeoutMs(bad, {})).toBe(600_000);
    }
    for (const bad of ['', '0', '-5', 'abc', '12.5']) {
      expect(resolveOneshotTimeoutMs(undefined, { TRACE_MCP_ONESHOT_TIMEOUT_MS: bad })).toBe(
        600_000,
      );
    }
  });
});
