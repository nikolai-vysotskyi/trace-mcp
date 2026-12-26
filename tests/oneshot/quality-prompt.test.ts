import { describe, expect, it } from 'vitest';
import {
  DEFAULT_ONESHOT_TIMEOUT_MS,
  ONESHOT_QUALITY_BAR,
  ONESHOT_RESEARCH_FIRST,
  ONESHOT_SYSTEM_PROMPT,
  buildOneshotSystemPrompt,
  resolveOneshotTimeoutMs,
  shouldIncludeQualityBar,
} from '../../src/oneshot/index.js';

function pack(
  mode: 'create' | 'edit' | 'understand',
  paths: string[],
  task = 'create a landing page for a todo app',
) {
  return { mode, task, files: paths.map((path) => ({ path })) };
}

describe('oneshot quality bar gating', () => {
  it('appends the generic quality bar only for create-mode packs with an HTML file', () => {
    expect(shouldIncludeQualityBar(pack('create', ['index.html', 'style.css', 'app.js']))).toBe(
      true,
    );
    expect(shouldIncludeQualityBar(pack('create', ['PAGE.HTM']))).toBe(true);

    const prompt = buildOneshotSystemPrompt(pack('create', ['index.html']));
    expect(prompt.startsWith(ONESHOT_SYSTEM_PROMPT)).toBe(true);
    expect(prompt).toContain('Quality bar (definition of done)');
    expect(prompt).toContain(ONESHOT_RESEARCH_FIRST);
    expect(prompt.indexOf(ONESHOT_RESEARCH_FIRST)).toBeLessThan(
      prompt.indexOf('Quality bar (definition of done)'),
    );
    expect(prompt.endsWith('the patch parser ignores unknown fields.')).toBe(true);
    expect(prompt).not.toContain(ONESHOT_QUALITY_BAR);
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
      expect(buildOneshotSystemPrompt(p)).not.toContain('selfScore');
    }
  });

  it('keeps the research-first discipline compact, generic, and complete', () => {
    const words = ONESHOT_RESEARCH_FIRST.trim().split(/\s+/).length;
    expect(words).toBeGreaterThanOrEqual(85);
    expect(words).toBeLessThanOrEqual(110);
    expect(ONESHOT_RESEARCH_FIRST).not.toMatch(/nokia|sms|ringtone|snake|game/i);
    for (const phrase of [
      'Research-first',
      'before coding',
      'real product',
      'real-world knowledge',
      'authentic identity',
      'default screen state',
      'generic lookalike',
      'established convention or closest real reference',
      'UI/UX',
      'accessibility',
      'keyboard control',
      'aria-labels',
      'visible focus',
      'responsive',
      'SEO',
      'never ask the user questions you can answer yourself',
      're-read every requirement',
      'self-check',
      'fix any gap',
    ]) {
      expect(ONESHOT_RESEARCH_FIRST).toContain(phrase);
    }
    const addedWords = `${ONESHOT_QUALITY_BAR} ${ONESHOT_RESEARCH_FIRST}`
      .trim()
      .split(/\s+/).length;
    expect(addedWords).toBeLessThanOrEqual(480);
  });

  it('appends the self-critique scoring clause after the measured quality bar', () => {
    expect(ONESHOT_QUALITY_BAR).toContain(
      'Self-check: before finishing, score the page honestly 1-10 on each area — ' +
        'composition, hierarchy, legend as separate cards, reference fidelity including the default ' +
        'home/menu screen, craft, and fit at 1280/1440 and 390 wide — fix anything below 9, then ' +
        'finish.',
    );
    expect(ONESHOT_QUALITY_BAR).toContain('top-level "selfScore" field');
    expect(ONESHOT_QUALITY_BAR).toContain('the patch parser ignores unknown fields');
    expect(ONESHOT_QUALITY_BAR.indexOf('Self-check: before finishing')).toBeGreaterThan(
      ONESHOT_QUALITY_BAR.indexOf('Keep the JSON reply format unchanged.'),
    );

    const gated = buildOneshotSystemPrompt(pack('create', ['index.html']));
    expect(gated).toContain('score the page honestly 1-10');
    expect(gated).toContain('fix anything below 9');
    expect(gated).toContain('reference fidelity, craft');
    expect(gated).not.toContain('home/menu screen');
  });

  it('scopes simulated-screen and default home/menu clauses to device or pixel-art tasks', () => {
    const deviceTasks = [
      'Создайте Nokia 3310 с пиксельным экраном, игрой Змейка, составлением SMS и визуализатором классического рингтона.',
      'Build a retro handheld console page with pixel art',
      'Create a simulated screen for a smartwatch',
    ];
    for (const task of deviceTasks) {
      const prompt = buildOneshotSystemPrompt(pack('create', ['index.html'], task));
      expect(prompt).toContain(ONESHOT_QUALITY_BAR);
      expect(prompt).toContain('Simulated screens and pixel art');
      expect(prompt).toContain('own home or menu screen');
      expect(prompt).toContain('reference fidelity including the default home/menu screen');
    }

    for (const task of [
      'create a landing page for a todo app',
      'build a static documentation page for this library',
    ]) {
      const prompt = buildOneshotSystemPrompt(pack('create', ['index.html'], task));
      expect(prompt).toContain('Quality bar (definition of done)');
      expect(prompt).toContain('two-column hero');
      expect(prompt).toContain('separate rows or cards');
      expect(prompt).not.toContain('Simulated screens and pixel art');
      expect(prompt).not.toContain('own home or menu screen');
      expect(prompt).not.toContain('proportions, casing silhouette');
      expect(prompt).not.toContain('reference fidelity including the default home/menu screen');
      expect(prompt).not.toContain(ONESHOT_QUALITY_BAR);
    }

    for (const task of [
      'create a responsive landing page that fits every device',
      'build a landing page for a device management platform',
      'write a docs page for the browser console library',
      'create a phone number validation form',
      'add a pagination pager page',
      'build a mortgage calculator page',
      'create a landing page for an android app',
      'создайте страницу с описанием экрана приложения',
      'подготовьте инструкцию по устройству и настройке',
    ]) {
      const prompt = buildOneshotSystemPrompt(pack('create', ['index.html'], task));
      expect(prompt).not.toContain('Simulated screens and pixel art');
      expect(prompt).not.toContain('own home or menu screen');
      expect(prompt).not.toContain(ONESHOT_QUALITY_BAR);
    }
  });

  it('keeps the quality bar compact, generic, and complete', () => {
    const words = ONESHOT_QUALITY_BAR.trim().split(/\s+/).length;
    expect(words).toBeGreaterThanOrEqual(350);
    expect(words).toBeLessThanOrEqual(400);
    expect(ONESHOT_QUALITY_BAR).not.toMatch(/nokia|sms|ringtone|snake|game/i);
    for (const phrase of [
      'Quality bar (definition of done)',
      'eyebrow',
      'display headline',
      'short lead',
      'controls legend',
      'two-column hero',
      'focal object',
      'about half the viewport height or taller',
      'fixed-width text column',
      'centred horizontally and vertically',
      '1280x720, 1440x900 and 2560x1440',
      'never top-anchored',
      'empty band',
      '55-75 characters per line',
      'separate rows or cards',
      'one paragraph',
      'one neutral background family',
      'one accent',
      'pixel grid',
      'integer bitmap font',
      'integer upscaling',
      'own home or menu screen',
      'titled list of all its modes or features',
      'one row highlighted',
      'soft-key labels',
      'not a clock, blank or single-mode screen',
      'proportions, casing silhouette, control layout and labels',
      'generic lookalike',
      '<button>',
      'aria-labels',
      'keyboard control',
      'visible focus',
      'start/stop',
      'pause/restart',
      'clear/delete',
      'confirmation',
      'score or status',
      'external assets',
      'CDN links',
      'TODO',
      'review the page as a screenshot',
      'Keep the JSON reply format unchanged',
    ]) {
      expect(ONESHOT_QUALITY_BAR).toContain(phrase);
    }
  });

  it('injects the measured default-screen, layout and research clauses only into gated packs', () => {
    const deviceTask = 'Build a simulated pocket device with a pixel art screen';
    const gated = buildOneshotSystemPrompt(
      pack('create', ['index.html', 'style.css', 'app.js'], deviceTask),
    );
    for (const clause of [
      'Research-first',
      'Simulated screens and pixel art',
      'own home or menu screen',
      'a titled list of all its modes or features',
      'one row highlighted',
      'soft-key labels',
      'separate rows or cards',
      'focal object at generous scale',
      'about half the viewport height or taller',
      'centred horizontally and vertically',
      '1280x720, 1440x900 and 2560x1440',
      '55-75 characters per line',
      'generic lookalike',
    ]) {
      expect(gated).toContain(clause);
    }
    expect(gated.startsWith(ONESHOT_SYSTEM_PROMPT)).toBe(true);
    expect(gated.indexOf('Research-first')).toBeLessThan(
      gated.indexOf('Quality bar (definition of done)'),
    );

    for (const p of [
      pack('edit', ['index.html'], deviceTask),
      pack('understand', ['index.html'], deviceTask),
      pack('create', ['app.js', 'style.css'], deviceTask),
    ]) {
      const prompt = buildOneshotSystemPrompt(p);
      expect(prompt).not.toContain('Research-first');
      expect(prompt).not.toContain('Simulated screens and pixel art');
      expect(prompt).not.toContain('own home or menu screen');
      expect(prompt).not.toContain('focal object at generous scale');
    }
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
