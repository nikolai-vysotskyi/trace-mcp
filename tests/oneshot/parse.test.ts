import { describe, expect, it } from 'vitest';
import {
  MAX_RESPONSE_CHARS,
  accumulateUsage,
  buildUserMessage,
  canonicalPatchHash,
  compactVerifyFeedback,
  createOneshotTokens,
  extractJsonObject,
  findTruncatedFileRewrites,
  formatPackForModel,
  parsePatchResponse,
  validatePatchShape,
} from '../../src/oneshot/index.js';
import type { TaskPackOutput } from '../../src/tools/navigation/task-pack.js';
import { ONESHOT_SYSTEM_PROMPT, MAX_FEEDBACK_CHARS } from '../../src/oneshot/prompt.js';
import { estimateTokens } from '../../src/utils/token-counter.js';

describe('oneshot tolerant JSON parsing', () => {
  const patch = { files: { 'app.js': 'console.log(1);\n' } };

  it('takes files that were written beside "files"', () => {
    const reply = '{"design":"v1.0 plan","files":{"index.html":"h"},"app.js":"a","edits":[]}';
    expect(parsePatchResponse(reply)).toEqual({
      ok: true,
      patch: { files: { 'index.html': 'h', 'app.js': 'a' }, edits: [] },
    });
  });

  it('drops an empty file entry without a name, but keeps unnamed content an error', () => {
    const parsed = parsePatchResponse('{"design":"plan","files":{"a.js":"x","":""}}');
    expect(parsed).toEqual({ ok: true, patch: { files: { 'a.js': 'x' } } });
    const unnamed = parsePatchResponse('{"files":{"a.js":"x","":"lost"}}');
    expect(unnamed).toEqual({ ok: true, patch: { files: { 'a.js': 'x', '': 'lost' } } });
  });

  it('extracts a plain JSON object', () => {
    const result = parsePatchResponse(JSON.stringify(patch));
    expect(result).toEqual({ ok: true, patch });
  });

  it('strips ```json fences and surrounding prose', () => {
    const text = `Here you go:\n\n\`\`\`json\n${JSON.stringify(patch, null, 2)}\n\`\`\`\nDone.`;
    const result = parsePatchResponse(text);
    expect(result).toEqual({ ok: true, patch });
  });

  it('preserves triple backticks inside JSON string values', () => {
    const md = '```js\nconst x = 1;\n```\n';
    const result = parsePatchResponse(
      `\`\`\`json\n${JSON.stringify({ files: { 'README.md': md } })}\n\`\`\``,
    );
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.patch.files?.['README.md']).toBe(md);
    }
  });

  it('handles nested braces in strings and stray braces in prose before the real object', () => {
    const value = { files: { 'a.js': 'export const obj = { nested: { ok: true } }; // }\n' } };
    const text = `note {not valid json} and then ${JSON.stringify(value)} trailing`;
    expect(extractJsonObject(text)).toEqual({ ok: true, value });
    expect(validatePatchShape(value)).toEqual({ ok: true, patch: value });
  });

  it('stays linear on many unmatched braces and recovers objects after prose quirks', () => {
    const started = Date.now();
    const failed = parsePatchResponse('{'.repeat(80_000));
    expect(failed.ok).toBe(false);
    if (!failed.ok) expect(failed.error).toContain('no JSON object');
    expect(Date.now() - started).toBeLessThan(500);

    const unmatchedPrefix = parsePatchResponse(
      `${'{'.repeat(5_000)} prose then ${JSON.stringify(patch)}`,
    );
    expect(unmatchedPrefix).toEqual({ ok: true, patch });

    const strayQuote = parsePatchResponse(`He said "oops and then ${JSON.stringify(patch)}`);
    expect(strayQuote).toEqual({ ok: true, patch });
  });

  it('rejects responses above the parser size cap before scanning', () => {
    const result = parsePatchResponse('x'.repeat(MAX_RESPONSE_CHARS + 1));
    expect(result.ok).toBe(false);
    if (!result.ok) expect(result.error).toContain('response too large to parse');
  });

  it('reports empty / non-object / invalid JSON responses', () => {
    const empty = parsePatchResponse('   ');
    expect(empty.ok).toBe(false);
    if (!empty.ok) expect(empty.error).toContain('empty');

    const prose = parsePatchResponse('no json here at all');
    expect(prose.ok).toBe(false);
    if (!prose.ok) expect(prose.error).toContain('no JSON object');

    const malformed = parsePatchResponse('{ "files": }');
    expect(malformed.ok).toBe(false);
    if (!malformed.ok) expect(malformed.error).toContain('JSON');
  });

  it('tries later balanced objects when an earlier one parses but fails patch shape validation', () => {
    const patch = { files: { 'app.js': 'console.log(1);\n' } };
    const shapeInvalidFirst = `{"note":"metadata"} prose ${JSON.stringify(patch)}`;
    expect(parsePatchResponse(shapeInvalidFirst)).toEqual({ ok: true, patch });

    const invalidShapeThenValid = `{"files":{"app.js":42}} then ${JSON.stringify(patch)}`;
    expect(parsePatchResponse(invalidShapeThenValid)).toEqual({ ok: true, patch });
  });
});

describe('oneshot patch shape validation', () => {
  it('accepts files and edits, stripping unknown top-level keys', () => {
    const valid = {
      files: { 'new.js': 'export const x = 1;\n' },
      edits: [{ file: 'app.js', old: 'one', new: 'two', extra: 'ignored' }],
      note: 'ignored',
    };
    const result = validatePatchShape(valid);
    expect(result).toEqual({
      ok: true,
      patch: {
        files: { 'new.js': 'export const x = 1;\n' },
        edits: [{ file: 'app.js', old: 'one', new: 'two' }],
      },
    });
  });

  it('rejects malformed files/edits shapes', () => {
    expect(validatePatchShape(null).ok).toBe(false);
    expect(validatePatchShape([]).ok).toBe(false);
    expect(validatePatchShape({}).ok).toBe(false);
    expect(validatePatchShape({ files: [] }).ok).toBe(false);
    expect(validatePatchShape({ files: { 'app.js': 42 } }).ok).toBe(false);
    expect(validatePatchShape({ edits: {} }).ok).toBe(false);
    expect(validatePatchShape({ edits: [null] }).ok).toBe(false);
    expect(validatePatchShape({ edits: [{ file: 'app.js', old: 'a' }] }).ok).toBe(false);
    expect(validatePatchShape({ edits: [{ file: 'app.js', old: '', new: 'b' }] }).ok).toBe(true);
    const wrongType = validatePatchShape({
      edits: [{ file: 'app.js', old: 'a', new: 2 }],
    });
    expect(wrongType.ok).toBe(false);
    if (!wrongType.ok) expect(wrongType.error).toContain('new must be a string');
  });

  it('flags files rewrites that target truncated pack entries', () => {
    const truncated = new Set(['big.js']);
    const rewrite = validatePatchShape({
      files: { 'big.js': 'const x = 1;\n', 'new.js': 'export const y = 2;\n' },
    });
    expect(rewrite.ok).toBe(true);
    if (rewrite.ok) {
      expect(findTruncatedFileRewrites(rewrite.patch, truncated)).toEqual(['big.js']);
      expect(
        findTruncatedFileRewrites({ edits: [{ file: 'big.js', old: 'a', new: 'b' }] }, truncated),
      ).toEqual([]);
      // Same normalizeRelPath aliases verify_patch accepts: raw key kept for the error.
      expect(
        findTruncatedFileRewrites(
          { files: { './big.js': 'a', './/big.js': 'b', 'big.js/': 'c', 'other.js': 'd' } },
          truncated,
        ),
      ).toEqual(['./big.js', './/big.js', 'big.js/']);
      expect(
        findTruncatedFileRewrites({ files: { 'src\\big.js': 'a' } }, new Set(['src/big.js'])),
      ).toEqual(['src\\big.js']);
    }
  });
});

describe('oneshot prompt + feedback limits', () => {
  it('keeps the system prompt under ~500 tokens and states the completeness/edit rules', () => {
    expect(estimateTokens(ONESHOT_SYSTEM_PROMPT)).toBeLessThanOrEqual(500);
    expect(ONESHOT_SYSTEM_PROMPT).toContain('"truncated": true');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('"edits"');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('status:"new"');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('complete content');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('missing required new file fails verification');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('create packs you may create new files');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('smallest unique');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('1-5 lines');
    expect(ONESHOT_SYSTEM_PROMPT).toContain('do not touch unrelated lines');
  });

  it('builds compact failure feedback with only error + failing checks', () => {
    const feedback = compactVerifyFeedback({
      ok: false,
      next: 'fix',
      error: 'stale',
      checks: [
        { name: 'ok-check', ok: true, exitCode: 0 },
        {
          name: 'node-check-app.js',
          ok: false,
          exitCode: 1,
          failure: 'SyntaxError: Unexpected token\nsecond line',
        },
      ],
    });
    expect(feedback).toContain('error: stale');
    expect(feedback).toContain('node-check-app.js');
    expect(feedback).toContain('(exit 1)');
    expect(feedback).toContain('SyntaxError: Unexpected token\nsecond line');
    expect(feedback).not.toContain('ok-check');
    expect(feedback.split('\n')).toHaveLength(4);

    const long = compactVerifyFeedback({
      ok: false,
      next: 'fix',
      checks: Array.from({ length: 40 }, (_, i) => ({
        name: `check-${i}`,
        ok: false,
        exitCode: 1,
        failure: 'SyntaxError: ' + 'x'.repeat(200),
      })),
    });
    expect(long.length).toBeLessThanOrEqual(MAX_FEEDBACK_CHARS);
  });

  it('hashes a patch canonically regardless of object key and edit-field order', () => {
    const a = canonicalPatchHash({
      files: { 'b.js': 'B\n', 'a.js': 'A\n' },
      edits: [{ file: 'a.js', old: 'x', new: 'y' }],
    });
    const b = canonicalPatchHash({
      edits: [{ new: 'y', old: 'x', file: 'a.js' }],
      files: { 'a.js': 'A\n', 'b.js': 'B\n' },
    });
    expect(a).toBe(b);
    expect(canonicalPatchHash({ files: { 'a.js': 'changed\n' } })).not.toBe(
      canonicalPatchHash({ files: { 'a.js': 'A\n' } }),
    );
    expect(canonicalPatchHash({ files: {}, edits: [] })).toBe(canonicalPatchHash({}));
  });

  it('does not present a not-judged check as a patch failure', () => {
    const feedback = compactVerifyFeedback({
      ok: false,
      next: 'agent',
      error: 'check slow timed out after 1000ms; the patch was not judged',
      checks: [
        {
          name: 'slow',
          ok: false,
          exitCode: null,
          timedOut: true,
          failure: 'timed out after 1000ms',
        },
      ],
    });
    expect(feedback).toContain('Verification did not judge the patch:');
    expect(feedback).toContain('check not judged: slow: timed out after 1000ms');
    expect(feedback).not.toContain('check failed');
  });

  it('includes attempt k/max and preserves diagnostic line numbers/newlines', () => {
    const feedback = compactVerifyFeedback(
      {
        ok: false,
        next: 'fix',
        checks: [
          {
            name: 'tsc',
            ok: false,
            exitCode: 2,
            failure: 'app.ts:12:5  error TS2322: bad type\n  const x: number = "a";',
          },
        ],
      },
      { attempt: 2, maxAttempts: 5 },
    );
    expect(feedback).toContain('Previous attempt failed (attempt 2/5):');
    expect(feedback).toContain('check failed: tsc (exit 2): app.ts:12:5 error TS2322: bad type');
    expect(feedback).toContain('\nconst x: number = "a";');
  });

  it('formats packs as raw text without JSON escaping or verifier-only fields', () => {
    const pack = {
      packId: 'abc123',
      task: 'fix the quoted string',
      mode: 'edit',
      root: '/repo',
      base: 'deadbeef',
      files: [
        {
          path: 'app.js',
          status: 'existing',
          sha256: 'sha-should-not-leak',
          content: 'const s = "quoted";\nconst fence = ```;\n',
          truncated: false,
        },
        {
          path: 'secret-field.js',
          status: 'existing',
          sha256: 'another-sha',
          content: 'const truncated = true;',
          truncated: true,
        },
        { path: 'new.js', status: 'new', content: '' },
      ],
      checks: [{ name: 'node-check', command: 'node --check app.js', timeoutMs: 1000 }],
      maxAttempts: 3,
      patchContract: { files: 'files contract', edits: 'edits contract' },
      tokenBudget: 5000,
      estimatedTokens: 123,
      allowedPaths: ['app.js', 'secret-field.js', 'new.js'],
      attempts: 1,
    } as unknown as TaskPackOutput;

    const view = formatPackForModel(pack);
    expect(view).toContain('Allowed paths (only these):\n- app.js\n- secret-field.js\n- new.js');
    expect(view).toContain('File: app.js | status: existing | truncated: false | lines: 1-2');
    expect(view).toContain('const s = "quoted";\nconst fence = ```;\n');
    expect(view).toContain('````\nconst s = "quoted";');
    expect(view).not.toContain('\\n');
    expect(view).toContain(
      'File: secret-field.js | status: existing | truncated: true | lines: 1-1',
    );
    expect(view).toContain('File: new.js | status: new | truncated: false | lines: 0');
    for (const omitted of [
      'sha-should-not-leak',
      'another-sha',
      'node-check',
      'files contract',
      'edits contract',
      'tokenBudget',
      'estimatedTokens',
      'packId',
      'abc123',
      '/repo',
      'deadbeef',
      'allowedPaths',
    ]) {
      expect(view).not.toContain(omitted);
    }

    const user = buildUserMessage({ task: 'fix the quoted string', pack });
    expect(user).toContain('Task:\nfix the quoted string');
    expect(user.split('fix the quoted string')).toHaveLength(2);
    expect(user).toContain('Allowed paths (only these):');

    const answerUser = buildUserMessage({ task: 'what does app.js do?', pack, answer: true });
    expect(answerUser).not.toContain('Allowed paths');
    expect(answerUser).not.toContain('status:');
    expect(answerUser).not.toContain('node-check');
    expect(answerUser).not.toContain('sha-should-not-leak');
    expect(answerUser).not.toContain('files contract');
    expect(answerUser).toContain('File: app.js | truncated: false | lines: 1-2');
    expect(answerUser).toContain('File: secret-field.js | truncated: true | lines: 1-1');
    expect(answerUser).toContain('File: new.js | truncated: false | lines: 0');
    expect(answerUser).toContain('const s = "quoted";');
  });
});

describe('oneshot usage accounting', () => {
  it('accumulates prompt/completion/reasoning/total across calls', () => {
    const tokens = createOneshotTokens();
    accumulateUsage(tokens, {
      prompt_tokens: 100,
      completion_tokens: 50,
      total_tokens: 150,
      completion_tokens_details: { reasoning_tokens: 20 },
    });
    accumulateUsage(tokens, {
      prompt_tokens: 10,
      completion_tokens: 5,
      total_tokens: 15,
      completion_tokens_details: { reasoning_tokens: 4 },
    });
    accumulateUsage(tokens, null);
    accumulateUsage(tokens, { prompt_tokens: 'bad', completion_tokens: -5 });
    expect(tokens).toEqual({
      prompt: 110,
      completion: 55,
      reasoning: 24,
      total: 165,
    });
  });

  it('falls back to prompt + completion when total_tokens is absent', () => {
    const tokens = createOneshotTokens();
    accumulateUsage(tokens, { prompt_tokens: 7, completion_tokens: 3 });
    expect(tokens.total).toBe(10);
  });
});
