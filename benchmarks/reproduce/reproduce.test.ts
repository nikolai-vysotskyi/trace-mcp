import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
// @ts-expect-error plain JS module without types
import * as lib from './lib.mjs';
// @ts-expect-error plain JS module without types
import { requestChatCompletion } from '../../src/oneshot/client.js';
import { record, startProxy } from './local-proxy.mjs';

const lines = (...events: object[]) => events.map((e) => JSON.stringify(e)).join('\n');
const run = (over: object) => ({
  task: 't',
  model: 'm',
  effort: 'low',
  arm: 'without',
  passed: true,
  priced: true,
  usage_known: true,
  cost_usd: 1,
  input_tokens: 10,
  output_tokens: 1,
  seconds: 5,
  ...over,
});

describe('reproducible benchmark accounting', () => {
  it('counts Claude subagents, cache tokens and the applied effort', () => {
    const usage = {
      inputTokens: 1,
      cacheReadInputTokens: 20,
      cacheCreationInputTokens: 300,
      outputTokens: 7,
    };
    const out = lines({
      type: 'result',
      is_error: false,
      total_cost_usd: 0.5,
      modelUsage: { 'claude-a': usage, 'claude-b': usage },
    });
    const call = lib.parseClaude(`${out}\n{"half`, lines({ effort: { level: 'low' } }));
    expect(call).toMatchObject({
      input_tokens: 642,
      cached_input_tokens: 40,
      cache_write_tokens: 600,
      output_tokens: 14,
      cost_usd: 0.5,
      effort_seen: ['low'],
      error: null,
    });
    expect(lib.sumCalls([call, call], 'low')).toMatchObject({
      output_tokens: 28,
      cost_usd: 1,
      effort_verified: true,
    });
    expect(lib.sumCalls([call], 'high').effort_verified).toBe(false);
    expect(lib.sumCalls([], 'low').effort_verified).toBe(false);
  });

  it('prices Codex tokens with the cached share at the cached rate', () => {
    const usage = { input_tokens: 1_000_000, cached_input_tokens: 400_000, output_tokens: 100_000 };
    const call = lib.parseCodex(
      lines({ type: 'turn.completed', usage }),
      'x model=gpt-6.2-sol codex.turn.reasoning_effort=high}',
      { input: 2, cached: 0.1, output: 10 },
    );
    expect(call.cost_usd).toBeCloseTo(0.6 * 2 + 0.4 * 0.1 + 0.1 * 10);
    expect(call.effort_seen).toEqual(['high']);
    const failed = lib.parseCodex(
      lines({ type: 'turn.failed', error: { message: 'usage limit' } }),
      '',
      null,
    );
    expect(failed.cost_usd).toBeNull();
    expect(lib.limitReached([failed], 0.9)).toBe('usage limit');
  });

  it('stops near a subscription limit and never goes into paid overage', () => {
    const at = (limit: object) => lib.limitReached([{ error: null, limit }], 0.93);
    expect(at({ unifiedWindows: { five_hour: { utilization: 0.5 } } })).toBeNull();
    expect(at({ unifiedWindows: { five_hour: { utilization: 0.95 } } })).toEqual({
      near: 'five_hour window at 95%',
    });
    expect(at({ isUsingOverage: true })).toMatch(/limit/);
  });

  it('reads streamed usage of a local server and ignores the effort of the session-title call', () => {
    const sse =
      'data: {"choices":[]}\n\ndata: {"usage":{"prompt_tokens":5,"completion_tokens":2}}\n\ndata: [DONE]';
    const main = record(
      { model: 'q', stream: true, tools: [{}], reasoning_effort: 'xhigh' },
      200,
      sse,
    );
    const title = record({ model: 'q', stream: true, reasoning_effort: 'low' }, 200, sse);
    expect(lib.sumCalls([title, main], 'xhigh')).toMatchObject({
      input_tokens: 10,
      output_tokens: 4,
      effort_verified: true,
    });
  });

  it.each([true, false])(
    'verifies the effort and usage of a streamed oneshot call once (upstream stays open: %s)',
    async (staysOpen) => {
      const upstream = http.createServer((_req, res) => {
        res.writeHead(200, { 'content-type': 'text/event-stream' });
        res.write(
          'data: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}\n\n' +
            'data: {"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":2}}\n\n' +
            'data: [DONE]\n\n',
        );
        if (!staysOpen) res.end();
      });
      await new Promise<void>((resolve) => upstream.listen(0, '127.0.0.1', resolve));
      try {
        const { port } = upstream.address() as AddressInfo;
        const proxy = await startProxy(`http://127.0.0.1:${port}/v1`, 'xhigh');
        const reply = await requestChatCompletion({
          baseUrl: proxy.url,
          apiKey: 'k',
          model: 'q',
          messages: [
            { role: 'system', content: 's' },
            { role: 'user', content: 'u' },
          ],
          reasoningEffort: 'max',
          timeoutMs: 5000,
        });
        expect(reply.content).toBe('ok');
        expect(lib.sumCalls(await proxy.stop(), 'xhigh')).toMatchObject({
          model_processes: 1,
          input_tokens: 5,
          output_tokens: 2,
          usage_known: true,
          effort_verified: true,
        });
      } finally {
        upstream.closeAllConnections();
        await new Promise((resolve) => upstream.close(resolve));
      }
    },
  );

  it('charges failed runs to the cell and quotes no number below three runs', () => {
    const base = [1, 1, 1].map((cost_usd) => run({ cost_usd }));
    const arm = [
      run({ arm: 'with', cost_usd: 0.5 }),
      run({ arm: 'with', cost_usd: 0.5 }),
      run({ arm: 'with', cost_usd: 0.5, passed: false }),
    ];
    const [b, a] = lib.aggregate([...base, ...arm]);
    expect(a).toMatchObject({ n: 3, passed: 2, cost_per_pass: 0.75 });
    expect(lib.compare(b, a)).toBe('-25%');
    expect(lib.compare(...lib.aggregate([...base, ...arm.slice(0, 2)]))).toBe('unconfirmed, n<3');
    const none = lib.aggregate([...base, ...arm.map((r) => ({ ...r, passed: false }))]);
    expect(lib.compare(...none)).toBe('no passing run');
    expect(lib.markdownTable([...base, ...arm])).toContain('| 2/3 | $0.75 | -25% |');
  });

  it('reports the usage of a killed run as unknown instead of zero or local', () => {
    const killed = lib.sumCalls([lib.parseClaude(lines({ type: 'assistant' }), '')], 'low');
    expect(killed.usage_known).toBe(false);
    expect(lib.sumCalls([lib.parseCodex('', '', null)], 'low').usage_known).toBe(false);
    const lost = run({
      passed: false,
      usage_known: false,
      cost_usd: null,
      input_tokens: null,
      output_tokens: null,
    });
    const base = [run({}), run({}), lost];
    const arm = [1, 1, 1].map(() => run({ arm: 'with' }));
    const [b, a] = lib.aggregate([...base, ...arm]);
    expect(b).toMatchObject({
      n: 3,
      passed: 2,
      unknown: 1,
      cost_per_pass: 1,
      total_tokens: { median: 11 },
    });
    expect(lib.compare(b, a)).toBe('not comparable, unknown cost');
    const table = lib.markdownTable([...base, ...arm]);
    expect(table).toContain('$1.00 or more (cost of 1 of 3 runs unknown)');
    expect(table).not.toContain('local');
    expect(lib.markdownTable([lost])).toContain('| none passed |  | unknown |');
    expect(lib.markdownTable([run({ priced: false, cost_usd: null })])).toContain(
      '| local |  | local |',
    );
  });

  // The hook is a shell script for a POSIX-only harness.
  it.skipIf(process.platform === 'win32')(
    'writes the effort hook to a path with spaces and quotes',
    () => {
      const file = path.join(mkdtempSync(path.join(tmpdir(), "bench it's ")), 'hook');
      const { hooks } = JSON.parse(lib.claudeEffortFlags('low', file).at(-1));
      execFileSync('/bin/sh', ['-c', hooks.Stop[0].hooks[0].command], {
        input: '{"effort":{"level":"low"}}',
      });
      expect(lib.parseClaude('', readFileSync(file, 'utf8')).effort_seen).toEqual(['low']);
    },
  );

  it('names what changed between two starts in one directory', () => {
    const before = { trace_mcp: '4.3.0', harness_sha256: 'a' };
    expect(lib.changedParts(before, { ...before })).toEqual([]);
    expect(lib.changedParts(before, { trace_mcp: '4.4.0', harness_sha256: 'a' })).toEqual([
      'trace_mcp',
    ]);
    expect(lib.changedParts({}, before)).toEqual(['trace_mcp', 'harness_sha256']);
  });

  it('counts the tools an agent used, so an unused MCP server is visible', () => {
    const claude = {
      type: 'assistant',
      message: { content: [{ type: 'tool_use', name: 'mcp__trace__search' }] },
    };
    const codex = {
      type: 'item.completed',
      item: { type: 'mcp_tool_call', server: 'trace', tool: 'search' },
    };
    const text = { type: 'item.completed', item: { type: 'agent_message' } };
    expect(lib.toolCounts([claude, claude, codex, text])).toEqual({
      mcp__trace__search: 2,
      'mcp_tool_call:trace:search': 1,
    });
  });

  it('drops API keys and private variables from the environment', () => {
    const env = { PATH: '/bin', ANTHROPIC_API_KEY: 'k', OPENAI_API_KEY: 'k', MY_TOKEN: 'k' };
    expect(lib.cleanEnv(env)).toEqual({ PATH: '/bin' });
    expect(lib.cleanEnv(env, true)).not.toHaveProperty('MY_TOKEN');
    expect(lib.scrub({ e: 'at /Users/someone/x' }, [['/Users/someone', '~']])).toEqual({
      e: 'at ~/x',
    });
  });

  it('plans every published cell with the arm order flipped between rounds', () => {
    const plan = (table: string) =>
      execFileSync(
        'node',
        [path.join(import.meta.dirname, 'run.mjs'), table, '--dry-run', '--runs', '2'],
        { encoding: 'utf8' },
      ).split('\n');
    const nokia = plan('nokia');
    expect(nokia.at(-2)).toBe('72 runs');
    expect(nokia[0]).toBe('nokia_claude-haiku-5-5_low_without_r1');
    expect(nokia[36]).toBe('nokia_claude-haiku-5-5_low_with_r2');
    expect(plan('nokia-local').at(-2)).toBe('12 runs');
    expect(plan('repos').at(-2)).toBe('48 runs');
  });
});
