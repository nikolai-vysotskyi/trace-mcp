import { afterEach, describe, expect, it } from 'vitest';
import { OneshotHttpTimeoutError, httpPost } from '../../src/oneshot/transport.js';
import { startMockChatServer, type MockChatServer } from './mock-server.js';

const servers: MockChatServer[] = [];

afterEach(async () => {
  for (const server of servers.splice(0)) await server.close();
});

const HEADERS = { 'Content-Type': 'application/json' };

describe('oneshot HTTP transport (node:http, no undici 300 s ceiling)', () => {
  it('waits for a slow JSON response within timeoutMs', async () => {
    const server = await startMockChatServer(() => ({ content: 'ok', delayMs: 120 }));
    servers.push(server);

    const started = Date.now();
    const res = await httpPost({
      url: `${server.url}/chat/completions`,
      headers: HEADERS,
      body: '{}',
      timeoutMs: 2000,
      guard: { allowPrivateNetworks: true },
    });
    expect(res.status).toBe(200);
    expect(JSON.parse(res.body).choices[0].message.content).toBe('ok');
    expect(Date.now() - started).toBeGreaterThanOrEqual(100);
  });

  it('rejects with OneshotHttpTimeoutError at the caller timeout and aborts the request', async () => {
    const server = await startMockChatServer(() => ({ content: 'late', delayMs: 500 }));
    servers.push(server);

    const started = Date.now();
    await expect(
      httpPost({
        url: `${server.url}/chat/completions`,
        headers: HEADERS,
        body: '{}',
        timeoutMs: 40,
        guard: { allowPrivateNetworks: true },
      }),
    ).rejects.toBeInstanceOf(OneshotHttpTimeoutError);
    expect(Date.now() - started).toBeLessThan(400);
  });

  it('passes non-2xx status and body through for the client to clip', async () => {
    const server = await startMockChatServer(() => ({ status: 429, rawBody: 'slow down' }));
    servers.push(server);

    const res = await httpPost({
      url: `${server.url}/chat/completions`,
      headers: HEADERS,
      body: '{}',
      timeoutMs: 2000,
      guard: { allowPrivateNetworks: true },
    });
    expect(res.status).toBe(429);
    expect(res.body).toBe('slow down');
  });

  it('refuses metadata/private targets through the SSRF guard before connecting', async () => {
    await expect(
      httpPost({
        url: 'http://169.254.169.254/v1/chat/completions',
        headers: HEADERS,
        body: '{}',
        timeoutMs: 500,
      }),
    ).rejects.toThrow(/SSRF guard refused/);
  });
});
