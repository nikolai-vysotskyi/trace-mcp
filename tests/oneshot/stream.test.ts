import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  OneshotModelError,
  requestChatCompletion,
  type ChatCompletionRequest,
  type ModelProgress,
} from '../../src/oneshot/client.js';
import { resolveOneshotHeartbeatMs, runOneshot } from '../../src/oneshot/runner.js';
import { cleanupDir, cleanupPacks, makeRepo, seedIndex } from './helpers.js';
import {
  sseData,
  sseDelta,
  startMockChatServer,
  type MockChatServer,
  type MockReply,
} from './mock-server.js';

const servers: MockChatServer[] = [];
const dirs: string[] = [];
const packIds: string[] = [];

afterEach(async () => {
  for (const server of servers.splice(0)) await server.close();
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

const USAGE = {
  prompt_tokens: 7,
  completion_tokens: 5,
  total_tokens: 12,
  completion_tokens_details: { reasoning_tokens: 2 },
};

async function serve(reply: MockReply): Promise<MockChatServer> {
  const server = await startMockChatServer(() => reply);
  servers.push(server);
  return server;
}

async function complete(reply: MockReply, extra: Partial<ChatCompletionRequest> = {}) {
  const server = await serve(reply);
  return requestChatCompletion({
    baseUrl: server.url,
    apiKey: 'k',
    model: 'm',
    messages: [
      { role: 'system', content: 's' },
      { role: 'user', content: 'u' },
    ],
    timeoutMs: 5000,
    ...extra,
  });
}

describe('streamed chat completions', () => {
  it('assembles deltas split at arbitrary byte boundaries, with usage and finish reason', async () => {
    const wire = Buffer.from(
      ': keep-alive\r\n\r\n' +
        sseDelta({ role: 'assistant', content: null, reasoning_content: 'thinking' }) +
        sseDelta({ content: 'héllo ' }) +
        sseDelta({ content: '🌍' }) +
        sseDelta({}, 'stop') +
        sseData({ choices: [], usage: USAGE }) +
        sseData('[DONE]'),
    );
    // Seven-byte pieces cut through lines, JSON and multi-byte characters.
    const sse: Buffer[] = [];
    for (let i = 0; i < wire.length; i += 7) sse.push(wire.subarray(i, i + 7));
    let progress: ModelProgress | undefined;

    const response = await complete(
      { sse, sseGapMs: 1 },
      {
        onProgress: (p) => {
          progress = p;
        },
      },
    );

    expect(response).toEqual({
      content: 'héllo 🌍',
      usage: USAGE,
      finishReason: 'stop',
      truncated: false,
    });
    expect(progress).toMatchObject({ reasoningChars: 8, contentChars: 8 });
    expect(progress?.bytes).toBeGreaterThan(100);
  });

  it('marks finish_reason length as truncated', async () => {
    const response = await complete({
      sse: [sseDelta({ content: 'cut' }, 'length'), sseData('[DONE]')],
    });
    expect(response).toMatchObject({ content: 'cut', finishReason: 'length', truncated: true });
  });

  it('finishes on [DONE] even when the server keeps the connection open', async () => {
    const response = await complete({
      sse: [sseDelta({ content: 'ok' }, 'stop'), sseData('[DONE]')],
      sseEnd: 'hang',
    });
    expect(response.content).toBe('ok');
  });

  it('accepts a clean end after finish_reason without [DONE]', async () => {
    const response = await complete({ sse: [sseDelta({ content: 'ok' }, 'stop')] });
    expect(response.content).toBe('ok');
  });

  it.each<[string, MockReply, RegExp]>([
    [
      'HTTP error',
      { status: 429, sse: [sseData({ error: { message: 'slow down' } })] },
      /^model HTTP 429: data: .*slow down/,
    ],
    [
      'malformed chunk',
      { sse: [sseDelta({ content: 'a' }), 'data: {"choices": [\n\n'], sseEnd: 'hang' },
      /^model stream sent a malformed chunk: \{"choices": \[$/,
    ],
    [
      'error event',
      { sse: [sseData({ error: { message: 'overloaded' } })], sseEnd: 'hang' },
      /^model stream error: overloaded$/,
    ],
    [
      'clean early close',
      { sse: [sseDelta({ content: 'a' })] },
      /^model stream ended before the response was complete$/,
    ],
    [
      'dropped connection',
      { sse: [sseDelta({ content: 'a' })], sseEnd: 'destroy' },
      /^model request failed: response ended prematurely/,
    ],
  ])('reports %s as a OneshotModelError without retrying', async (_name, reply, message) => {
    const error: unknown = await complete(reply).catch((err: unknown) => err);
    expect(error).toBeInstanceOf(OneshotModelError);
    expect((error as Error).message).toMatch(message);
    expect(servers[0]?.requests).toHaveLength(1);
  });

  it('enforces the total timeout while chunks keep arriving', async () => {
    const sse = Array.from({ length: 200 }, () => sseDelta({ reasoning_content: 'x' }));
    await expect(complete({ sse, sseGapMs: 20 }, { timeoutMs: 150 })).rejects.toThrow(
      'model request timed out after 150ms',
    );
    expect(servers[0]?.requests).toHaveLength(1);
  });

  it('asks for a stream with usage and still accepts a plain JSON reply', async () => {
    const response = await complete({ content: 'plain', usage: USAGE });
    expect(response).toMatchObject({ content: 'plain', usage: USAGE, finishReason: 'stop' });
    expect(servers[0]?.requests[0]?.body).toMatchObject({
      stream: true,
      stream_options: { include_usage: true },
    });
  });

  it('omits the streaming fields with stream: false', async () => {
    const response = await complete({ content: 'plain' }, { stream: false });
    expect(response.content).toBe('plain');
    const body = servers[0]?.requests[0]?.body ?? {};
    expect('stream' in body || 'stream_options' in body).toBe(false);
  });
});

describe('oneshot heartbeat', () => {
  async function run(reply: MockReply, env: Record<string, string>, timeoutMs = 5000) {
    const source = 'const port = 3000;\n';
    const root = makeRepo({ 'app.js': source });
    dirs.push(root);
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await serve(reply);
    const lines: string[] = [];
    const result = await runOneshot({
      task: 'what port does app.js use?',
      mode: 'answer',
      root,
      baseUrl: server.url,
      model: 'm',
      timeoutMs,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'k', ...env },
      onHeartbeat: (line) => lines.push(line),
    });
    if (result.packId) packIds.push(result.packId);
    return { result, lines };
  }

  it('beats before the first byte, then with progress, and counts streamed usage', async () => {
    const { result, lines } = await run(
      {
        delayMs: 150,
        sseGapMs: 150,
        sse: [
          sseDelta({ reasoning_content: 'hmm' }),
          sseDelta({ content: 'port 3000' }, 'stop'),
          sseData({ choices: [], usage: USAGE }) + sseData('[DONE]'),
        ],
      },
      { TRACE_MCP_ONESHOT_HEARTBEAT_MS: '30' },
    );
    expect(result).toMatchObject({
      ok: true,
      answer: 'port 3000',
      tokens: { prompt: 7, completion: 5, reasoning: 2, total: 12 },
    });
    expect(lines[0]).toBe('oneshot: waiting 0s...');
    expect(lines.some((l) => /bytes, reasoning 3 chars, content 0 chars$/.test(l))).toBe(true);
    expect(lines.at(-1)).toMatch(/reasoning 3 chars, content 9 chars$/);
  });

  it('stops after success and after a timeout', async () => {
    const clear = vi.spyOn(globalThis, 'clearInterval');
    const env = { TRACE_MCP_ONESHOT_HEARTBEAT_MS: '20' };
    try {
      const ok = await run({ content: 'port 3000', delayMs: 100 }, env);
      const late = await run({ content: 'late', delayMs: 2000 }, env, 100);
      expect(ok.result.ok).toBe(true);
      expect(late.result.error).toBe('model request timed out after 100ms');
      const counts = [ok.lines.length, late.lines.length];
      expect(Math.min(...counts)).toBeGreaterThan(0);
      await new Promise((resolve) => setTimeout(resolve, 100));
      expect([ok.lines.length, late.lines.length]).toEqual(counts);
      expect(clear).toHaveBeenCalled();
    } finally {
      clear.mockRestore();
    }
  });

  it('is off with TRACE_MCP_ONESHOT_HEARTBEAT_MS=0', async () => {
    const { result, lines } = await run(
      { content: 'port 3000', delayMs: 60 },
      { TRACE_MCP_ONESHOT_HEARTBEAT_MS: '0' },
    );
    expect(result.ok).toBe(true);
    expect(lines).toEqual([]);
  });

  it('resolves the interval from the environment', () => {
    const at = (value?: string) =>
      resolveOneshotHeartbeatMs({ TRACE_MCP_ONESHOT_HEARTBEAT_MS: value });
    expect([at(), at(''), at('soon'), at('-5')]).toEqual([15_000, 15_000, 15_000, 15_000]);
    expect([at('0'), at(' 5000 ')]).toEqual([0, 5000]);
    expect(at('99999999999')).toBe(2 ** 31 - 1);
  });
});
