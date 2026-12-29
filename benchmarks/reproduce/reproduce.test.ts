import { execFileSync, spawnSync } from 'node:child_process';
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from 'node:fs';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { hostname, tmpdir } from 'node:os';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
// @ts-expect-error plain JS module without types
import * as lib from './lib.mjs';
// @ts-expect-error plain JS module without types
import { requestChatCompletion } from '../../src/oneshot/client.js';
// @ts-expect-error plain JS module without types
import { recordGateway, startGatewayProxy } from './gateway-proxy.mjs';
// @ts-expect-error plain JS module without types
import { acquireRunnerLock, releaseRunnerLock } from './runner-lock.mjs';
// @ts-expect-error plain JS module without types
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

  it.each([true, false])(
    'records a streamed oneshot call through the gateway proxy as complete when the client hangs up on [DONE] (upstream stays open: %s)',
    async (staysOpen) => {
      const upstream = http.createServer((_req, res) => {
        res.writeHead(200, { 'content-type': 'text/event-stream' });
        res.write(
          'data: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}\n\n' +
            'data: {"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":2,"opencode":{"billing_source":"go","list_cost":0.00012}}}\n\n' +
            'data: [DONE]\n\n',
        );
        if (!staysOpen) res.end();
      });
      await new Promise<void>((resolve) => upstream.listen(0, '127.0.0.1', resolve));
      try {
        const { port } = upstream.address() as AddressInfo;
        const proxy = await startGatewayProxy(`http://127.0.0.1:${port}/v1`);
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
        const calls = await proxy.stop();
        expect(calls).toHaveLength(1);
        expect(calls[0]).toMatchObject({
          usage_known: true,
          input_tokens: 5,
          output_tokens: 2,
          cost_usd: 0.00012,
          effort_seen: ['max'],
          attempts: 1,
        });
        expect(calls[0].aborted).toBeUndefined();
      } finally {
        upstream.closeAllConnections();
        await new Promise((resolve) => upstream.close(resolve));
      }
    },
  );

  it('finishes a streamed Responses API call on response.completed before the client hangs up', async () => {
    const upstream = http.createServer((_req, res) => {
      res.writeHead(200, { 'content-type': 'text/event-stream' });
      res.write(
        'event: response.created\ndata: {"type":"response.created"}\n\n' +
          'event: response.completed\ndata: {"type":"response.completed","response":{"model":"deepseek-v4.1-flash","usage":{"input_tokens":40,"output_tokens":13,"input_tokens_details":{"cached_tokens":0},"opencode":{"billing_source":"go","list_cost":0.00002}}}}\n\n',
      );
    });
    await new Promise<void>((resolve) => upstream.listen(0, '127.0.0.1', resolve));
    try {
      const { port } = upstream.address() as AddressInfo;
      const proxy = await startGatewayProxy(`http://127.0.0.1:${port}/v1`);
      await new Promise<void>((resolve) => {
        const req = http.request(`${proxy.url}/responses`, {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
        });
        let seen = '';
        req.on('response', (res) => {
          res.setEncoding('utf8');
          res.on('data', (d) => {
            seen += d;
            if (seen.includes('response.completed')) {
              req.destroy();
              resolve();
            }
          });
        });
        req.on('error', () => {});
        req.end(
          JSON.stringify({
            model: 'deepseek-v4.1-flash',
            stream: true,
            reasoning: { effort: 'high' },
            input: [{ role: 'user', content: 'hi' }],
          }),
        );
      });
      const calls = await proxy.stop();
      expect(calls).toHaveLength(1);
      expect(calls[0]).toMatchObject({
        api: 'responses',
        usage_known: true,
        input_tokens: 40,
        output_tokens: 13,
        cost_usd: 0.00002,
        effort_seen: ['high'],
        attempts: 1,
      });
      expect(calls[0].aborted).toBeUndefined();
    } finally {
      upstream.closeAllConnections();
      await new Promise((resolve) => upstream.close(resolve));
    }
  });

  it('records effort and provider cost on both gateway wire formats', () => {
    const chat = JSON.stringify({
      model: 'deepseek-v4.1-flash',
      usage: {
        prompt_tokens: 40,
        completion_tokens: 13,
        prompt_tokens_details: { cached_tokens: 0 },
        completion_tokens_details: { reasoning_tokens: 11 },
        opencode: { billing_source: 'go', list_cost: 1.38e-5 },
      },
    });
    const call = recordGateway(
      { model: 'deepseek-v4.1-flash', messages: [], reasoning_effort: 'high' },
      200,
      chat,
    );
    expect(call).toMatchObject({
      input_tokens: 40,
      output_tokens: 13,
      reasoning_tokens: 11,
      cost_usd: 1.38e-5,
      effort_seen: ['high'],
      usage_known: true,
    });
    const done = JSON.stringify({
      type: 'response.completed',
      response: {
        model: 'deepseek-v4.1-flash',
        usage: {
          input_tokens: 475,
          input_tokens_details: { cached_tokens: 256 },
          output_tokens: 84,
          output_tokens_details: { reasoning_tokens: 79 },
          opencode: { billing_source: 'go', list_cost: 8.402e-5 },
        },
      },
    });
    const sse = `event: response.completed\ndata: ${done}\n\ndata: [DONE]`;
    const title = recordGateway(
      {
        model: 'deepseek-v4.1-flash',
        stream: true,
        reasoning: { effort: 'low' },
        input: [
          { role: 'developer', content: 'You name conversations so the user can find them later.' },
        ],
      },
      200,
      sse,
    );
    const main = recordGateway(
      {
        model: 'deepseek-v4.1-flash',
        stream: true,
        reasoning: { effort: 'max' },
        tools: [{}],
        input: [{ role: 'user', content: 'hi' }],
      },
      200,
      sse,
    );
    expect(lib.sumCalls([title, main], 'max')).toMatchObject({
      input_tokens: 950,
      cached_input_tokens: 512,
      output_tokens: 168,
      effort_verified: true,
    });
    expect(lib.sumCalls([title, main], 'max').cost_usd).toBeCloseTo(0.00025206);
  });

  it('records an in-flight request on disconnect as aborted with no usage, and keeps tables from counting it', async () => {
    let reached;
    const arrived = new Promise((resolve) => {
      reached = resolve;
    });
    const hang = http.createServer((req) => {
      req.resume();
      reached();
    });
    await new Promise((resolve) => hang.listen(0, '127.0.0.1', resolve));
    const proxy = await startGatewayProxy(`http://127.0.0.1:${hang.address().port}/v1`);
    const client = http.request(`${proxy.url}/chat/completions`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
    });
    client.on('error', () => {});
    client.end(
      JSON.stringify({ model: 'deepseek-v4.1-flash', messages: [], reasoning_effort: 'high' }),
    );
    await arrived;
    client.destroy();
    const calls = await proxy.stop();
    hang.closeAllConnections();
    hang.close();
    expect(calls).toHaveLength(1);
    const [aborted] = calls;
    expect(aborted).toMatchObject({
      aborted: true,
      started_at: expect.any(String),
      elapsed: expect.any(Number),
      usage_known: false,
      input_tokens: null,
      cached_input_tokens: null,
      output_tokens: null,
      reasoning_tokens: null,
      cost_usd: null,
      provider_list_cost_usd: null,
      effort_seen: ['high'],
      models_seen: ['deepseek-v4.1-flash'],
      response_models: [],
      api: 'chat-completions',
      attempts: 1,
    });
    expect(aborted.elapsed).toBeGreaterThanOrEqual(0);
    expect(Date.parse(aborted.started_at)).toBeGreaterThan(0);
    const summed = lib.sumCalls(calls, 'high');
    expect(summed).toMatchObject({
      usage_known: false,
      cost_usd: null,
      input_tokens: 0,
      output_tokens: 0,
      model_processes: 1,
      aborted_calls: 1,
    });
    const [cell] = lib.aggregate([
      {
        task: 't',
        model: 'm',
        effort: 'high',
        arm: 'with',
        passed: false,
        priced: true,
        seconds: 2700,
        ...summed,
      },
    ]);
    expect(cell).toMatchObject({ passed: 0, unknown: 1, cost: null });
    const completed = recordGateway(
      { model: 'deepseek-v4.1-flash', messages: [], reasoning_effort: 'high' },
      200,
      JSON.stringify({
        model: 'deepseek-v4.1-flash',
        usage: { prompt_tokens: 40, completion_tokens: 13 },
      }),
    );
    expect(lib.sumCalls([completed, aborted], 'high')).toMatchObject({
      usage_known: false,
      cost_usd: null,
      input_tokens: 40,
      output_tokens: 13,
      aborted_calls: 1,
    });
  });

  it('records an in-flight request on disconnect for the local proxy too', async () => {
    let reached;
    const arrived = new Promise((resolve) => {
      reached = resolve;
    });
    const hang = http.createServer((req) => {
      req.resume();
      reached();
    });
    await new Promise((resolve) => hang.listen(0, '127.0.0.1', resolve));
    const proxy = await startProxy(`http://127.0.0.1:${hang.address().port}/v1`, 'high');
    const client = http.request(`${proxy.url}/chat/completions`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
    });
    client.on('error', () => {});
    client.end(JSON.stringify({ model: 'q', messages: [], reasoning_effort: 'max' }));
    await arrived;
    client.destroy();
    const calls = await proxy.stop();
    hang.closeAllConnections();
    hang.close();
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({
      aborted: true,
      usage_known: false,
      input_tokens: null,
      output_tokens: null,
      cost_usd: null,
      effort_seen: ['high'],
      models_seen: ['q'],
      started_at: expect.any(String),
      elapsed: expect.any(Number),
    });
    expect(lib.sumCalls(calls, 'high')).toMatchObject({
      usage_known: false,
      cost_usd: null,
      aborted_calls: 1,
    });
  });

  it('allows one live runner per output directory, clears stale locks and refuses a second runner', () => {
    const dir = mkdtempSync(path.join(tmpdir(), 'bench-lock-'));
    const file = path.join(dir, 'runner.lock');
    const lock = acquireRunnerLock(dir);
    expect(JSON.parse(readFileSync(file, 'utf8'))).toEqual({
      pid: process.pid,
      host: hostname(),
      started_at: lock.started_at,
    });
    expect(() => acquireRunnerLock(dir)).toThrow(/live runner/);
    releaseRunnerLock(lock);
    expect(existsSync(file)).toBe(false);

    // A lock from a dead process on this host is stale and gets cleared.
    const dead = spawnSync(process.execPath, ['-e', 'process.exit(0)']).pid;
    writeFileSync(
      file,
      JSON.stringify({ pid: dead, host: hostname(), started_at: '2026-01-01T00:00:00.000Z' }),
    );
    const again = acquireRunnerLock(dir);
    expect(again.pid).toBe(process.pid);
    // Releasing does not remove a lock that now belongs to someone else.
    writeFileSync(
      file,
      JSON.stringify({ pid: again.pid + 1, host: again.host, started_at: again.started_at }),
    );
    releaseRunnerLock(again);
    expect(existsSync(file)).toBe(true);
    // A lock from another host cannot be probed and is refused, not cleared.
    writeFileSync(
      file,
      JSON.stringify({
        pid: process.pid,
        host: 'another-host',
        started_at: '2026-01-01T00:00:00.000Z',
      }),
    );
    expect(() => acquireRunnerLock(dir)).toThrow(/live runner/);

    // run.mjs refuses a second runner for the same --out before doing any work.
    const r = spawnSync(
      process.execPath,
      [
        path.join(import.meta.dirname, 'run.mjs'),
        'nokia-deepseek',
        '--trace',
        '4.3.0',
        '--out',
        dir,
        '--timeout-min',
        '180',
      ],
      { encoding: 'utf8' },
    );
    expect(r.status).toBe(2);
    expect(r.stderr).toMatch(/live runner/);
    expect(existsSync(path.join(dir, 'manifest.json'))).toBe(false);
  });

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
    const deepseek = plan('nokia-deepseek');
    expect(deepseek.at(-2)).toBe('12 runs');
    expect(deepseek[0]).toBe('nokia_deepseek-v4.1-flash_low_without_r1');
    expect(plan('repos').at(-2)).toBe('48 runs');
  });

  it.skipIf(process.platform === 'win32')(
    'passes claude auth status through the recorder without recording a model call',
    () => {
      const tmp = mkdtempSync(path.join(tmpdir(), 'record-cli-'));
      const calls = path.join(tmp, 'calls');
      mkdirSync(calls);
      const claude = path.join(tmp, 'claude');
      writeFileSync(claude, '#!/bin/sh\nprintf \'{"loggedIn":true}\'\n', { mode: 0o755 });
      const result = spawnSync(
        process.execPath,
        [path.join(import.meta.dirname, 'record-cli.mjs'), 'auth', 'status', '--json'],
        {
          encoding: 'utf8',
          env: {
            ...process.env,
            PATH: `${tmp}${path.delimiter}${process.env.PATH ?? ''}`,
            BENCH_CLI: 'claude',
            BENCH_CALLS: calls,
          },
        },
      );
      expect(result.status).toBe(0);
      expect(result.stdout).toContain('{"loggedIn":true}');
      expect(readdirSync(calls)).toEqual([]);
    },
  );

  it('appends BENCH_ONESHOT_ARGS to oneshot and records them only when set', () => {
    const base = ['node', 'cli.js', 'oneshot', '--json'];
    expect(lib.withOneshotArgs(base, {})).toEqual(base);
    expect(lib.withOneshotArgs(base, { BENCH_ONESHOT_ARGS: '   ' })).toEqual(base);
    expect(
      lib.withOneshotArgs(base, { BENCH_ONESHOT_ARGS: ' --split-files  --file-concurrency 2 ' }),
    ).toEqual([...base, '--split-files', '--file-concurrency', '2']);
    // A manifest recorded before this option existed still matches when the variable is unset.
    const before = { trace_mcp: '4.3.0', timeout_min: '180' };
    expect(lib.changedParts(before, { ...before })).toEqual([]);
    const extra = { ...before, oneshot_args: '--split-files' };
    expect(lib.changedParts(before, extra)).toEqual(['oneshot_args']);
    expect(lib.changedParts(extra, before)).toEqual(['oneshot_args']);
  });
});
