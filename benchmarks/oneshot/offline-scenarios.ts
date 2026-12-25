/**
 * Golden scenarios for the offline deterministic one-shot runner benchmark.
 *
 * Each scenario points the real `runOneshot` at a temp fixture repo and a
 * mock OpenAI-compatible server that replays these fixed assistant replies.
 * Usage numbers are fake (provider-reported stand-ins) and must equal the
 * runner's accumulated `tokens` exactly.
 */
import type { FakeUsage, GoldenReply, OfflineScenario } from './offline-lib.js';

function usage(prompt: number, completion: number, reasoning: number): FakeUsage {
  return {
    prompt_tokens: prompt,
    completion_tokens: completion,
    total_tokens: prompt + completion,
    completion_tokens_details: { reasoning_tokens: reasoning },
  };
}

function reply(
  content: string,
  prompt: number,
  completion: number,
  reasoning: number,
): GoldenReply {
  return { content, usage: usage(prompt, completion, reasoning) };
}

const CREATE_FILES = {
  'index.html': '<!doctype html>\n<html><body><h1>Bench todo</h1></body></html>\n',
  'style.css': 'body { margin: 0; font-family: sans-serif; }\n',
  'app.js': "console.log('bench todo');\n",
};

const VALID_CREATE_PATCH = JSON.stringify({ files: CREATE_FILES });

const APP_JS = 'const answer = 41;\nconsole.log(answer);\n';

const BIG_LINES = Array.from({ length: 500 }, (_, i) => `const value${i} = ${i}; // filler line`);
const BIG_SOURCE = `${BIG_LINES.join('\n')}\n`;

export const OFFLINE_SCENARIOS: OfflineScenario[] = [
  {
    id: 'create-complete',
    description: 'create mode: one call emits all three new files, node --check passes, applied',
    task: 'create a landing page for a todo app',
    mode: 'patch',
    fixture: { files: {} },
    replies: [reply(VALID_CREATE_PATCH, 1000, 400, 120)],
    expected: {
      ok: true,
      modelCalls: 1,
      attempts: 1,
      verify: { ok: true, applied: true, changedFiles: ['app.js', 'index.html', 'style.css'] },
    },
  },
  {
    id: 'edit-success',
    description: 'edit mode: smallest edits patch on an existing .js file verifies and applies',
    task: 'fix the bug in src/app.js where the answer is wrong',
    mode: 'patch',
    fixture: { files: { 'src/app.js': APP_JS } },
    replies: [
      reply(
        JSON.stringify({
          edits: [{ file: 'src/app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
        }),
        600,
        150,
        40,
      ),
    ],
    expected: {
      ok: true,
      modelCalls: 1,
      attempts: 1,
      verify: { ok: true, applied: true, changedFiles: ['src/app.js'] },
    },
  },
  {
    id: 'truncated-rewrite-repair',
    description:
      'truncated pack file: files rewrite is rejected, one repair call uses edits, applied',
    task: 'fix the bug in big.js',
    mode: 'patch',
    tokenBudget: 400,
    fixture: { files: { 'big.js': BIG_SOURCE } },
    replies: [
      reply(JSON.stringify({ files: { 'big.js': 'const value0 = 42;\n' } }), 500, 100, 20),
      reply(
        JSON.stringify({
          edits: [{ file: 'big.js', old: 'const value0 = 0;', new: 'const value0 = 42;' }],
        }),
        520,
        120,
        30,
      ),
    ],
    expected: {
      ok: true,
      modelCalls: 2,
      attempts: 1,
      verify: { ok: true, applied: true, changedFiles: ['big.js'] },
    },
    expectRepairOnRetry: true,
  },
  {
    id: 'verify-retry',
    description: 'first create patch fails node --check; compact verify feedback; second passes',
    task: 'create a landing page for a todo app',
    mode: 'patch',
    fixture: { files: {} },
    replies: [
      reply(
        JSON.stringify({
          files: { ...CREATE_FILES, 'app.js': 'const broken = ;\n' },
        }),
        300,
        80,
        10,
      ),
      reply(VALID_CREATE_PATCH, 320, 90, 12),
    ],
    expected: {
      ok: true,
      modelCalls: 2,
      attempts: 2,
      verify: { ok: true, applied: true, changedFiles: ['app.js', 'index.html', 'style.css'] },
    },
    expectFeedbackOnRetry: true,
  },
  {
    id: 'parse-repair',
    description: 'first reply is not JSON; one repair call with the parse error succeeds',
    task: 'create a landing page for a todo app',
    mode: 'patch',
    fixture: { files: {} },
    replies: [
      reply('not json at all', 200, 15, 0),
      reply(`\`\`\`json\n${VALID_CREATE_PATCH}\n\`\`\``, 210, 60, 5),
    ],
    expected: {
      ok: true,
      modelCalls: 2,
      attempts: 1,
      verify: { ok: true, applied: true, changedFiles: ['app.js', 'index.html', 'style.css'] },
    },
    expectRepairOnRetry: true,
  },
  {
    id: 'missing-new-file-retry',
    description: 'create patch omits a new file (style.css); verify feedback; second completes it',
    task: 'create a landing page for a todo app',
    mode: 'patch',
    fixture: { files: {} },
    replies: [
      reply(
        JSON.stringify({
          files: { 'index.html': CREATE_FILES['index.html'], 'app.js': CREATE_FILES['app.js'] },
        }),
        400,
        110,
        15,
      ),
      reply(VALID_CREATE_PATCH, 420, 120, 18),
    ],
    expected: {
      ok: true,
      modelCalls: 2,
      attempts: 2,
      verify: { ok: true, applied: true, changedFiles: ['app.js', 'index.html', 'style.css'] },
    },
    expectFeedbackOnRetry: true,
  },
  {
    id: 'answer-mode',
    description: 'answer mode: one plain-text reply, no verify, attempts stays 0',
    task: 'explain the bug in src/app.js',
    mode: 'answer',
    fixture: { files: { 'src/app.js': APP_JS } },
    replies: [reply('The bug is in src/app.js: answer should be 42 instead of 41.', 700, 60, 0)],
    expected: {
      ok: true,
      modelCalls: 1,
      attempts: 0,
      verify: null,
      answerContains: 'answer should be 42',
    },
  },
];
