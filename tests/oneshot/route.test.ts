import { afterEach, describe, expect, it } from 'vitest';
import { taskTextBlocker } from '../../src/oneshot/route.js';
import { routeOneshotTask } from '../../src/oneshot/runner.js';
import { cleanupDir, makeRepo, seedIndex } from './helpers.js';

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

describe('one-shot routing: task text', () => {
  it.each([
    'Fix the clamp bug in DiscountHelper: a discount above 100% must not make the price negative.',
    'Can you fix the typo in getSourceLabel?',
    'parseBudget accepts "-5". It should reject negative numbers.',
    'When --budget is empty parseBudget crashes. It must return the default.',
    'Fix parseBudget: "-5" must be rejected. Run the tests.',
    'Исправь расчёт в DiscountHelper: скидка должна ограничиваться диапазоном 0-100%.',
    'The commit hash in formatVersion is cut to 6 characters, it should be 7.',
  ])('may go to one-shot: %s', (task) => {
    expect(taskTextBlocker(task)).toBeNull();
  });

  it.each([
    ['How does the parser handle errors?', 'question'],
    ['Should parseBudget reject negative numbers?', 'question'],
    ['Почему падает парсер?', 'question'],
    ['Investigate why the daemon hangs and fix it', 'investigation'],
    ['Разберись, почему висит демон, и исправь', 'investigation'],
    ['Review my changes in src/cli/oneshot.ts and fix what is wrong', 'review'],
    ['Pruning got slow. Measure scanIndexDir first, then make it faster', 'measure'],
    ['No, change it back in parseBudget', 'conversation'],
    ['Fix the header, then open the app and take a screenshot', 'running app'],
    ['Fix the typo in README.md and push', 'git'],
    ['Do the same thing for the other handler, add a guard', 'conversation'],
    ['Rename userId to accountId everywhere', 'too much code'],
    ['Add a note about parseBudget, but do not change the code', 'no code change'],
    ['Fix these:\n- a\n- b\n- c\n- d', 'several parts'],
    ['parseBudget is in cli/oneshot.ts', 'does not ask'],
  ])('stays with the agent: %s', (task, reason) => {
    expect(taskTextBlocker(task)).toContain(reason);
  });
});

describe('one-shot routing: project', () => {
  it('needs named code that is in the index and a check that can verify it', async () => {
    const root = makeRepo({ 'app.js': 'const a = 1;\n', 'main.rs': 'fn main() {}\n' });
    dirs.push(root);
    expect((await routeOneshotTask('fix app.js', root)).reason).toContain('not indexed');
    seedIndex(root, [{ path: 'app.js' }, { path: 'main.rs', language: 'rust' }]);

    // A syntax check cannot judge a change, so it does not make the task
    // one-shot material.
    expect((await routeOneshotTask('fix the crash in app.js', root)).reason).toContain('no check');
    expect((await routeOneshotTask('fix the crash on startup', root)).reason).toContain('names no');
    expect((await routeOneshotTask('fix the crash in main.rs', root)).reason).toContain('no check');
  });

  it('routes a bounded edit to one-shot when a configured check can verify it', async () => {
    const root = makeRepo({
      'app.js': 'const a = 1;\n',
      '.trace-mcp.json': JSON.stringify({
        verify: { checks: [{ name: 'project-check', command: 'node app.js' }] },
      }),
    });
    dirs.push(root);
    seedIndex(root, [{ path: 'app.js' }]);
    expect(await routeOneshotTask('fix the crash in app.js', root)).toEqual({
      route: 'oneshot',
      reason: 'bounded edit in app.js',
    });
  });
});
