import http from 'node:http';
import { afterEach, describe, expect, it } from 'vitest';
import { DaemonClient } from '../api-client';

const servers: http.Server[] = [];

function startServer(
  handler: (req: http.IncomingMessage, res: http.ServerResponse) => void,
): Promise<string> {
  return new Promise((resolve) => {
    const server = http.createServer(handler);
    servers.push(server);
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      if (!address || typeof address === 'string') throw new Error('no port');
      resolve(`http://127.0.0.1:${address.port}`);
    });
  });
}

afterEach(async () => {
  for (const server of servers.splice(0)) {
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});

describe('DaemonClient.getSavingsReport', () => {
  it('reads GET /api/savings and returns the value block', async () => {
    let seen: { method?: string; url?: string } = {};
    const base = await startServer((req, res) => {
      seen = { method: req.method, url: req.url };
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(
        JSON.stringify({
          enough_data: true,
          calls: 42,
          tokens_saved: 12_345,
          reduction_pct: 61.5,
          price_model: 'claude-opus-5-5',
          price_per_mtok_usd: 4,
          value: {
            measured_tokens_saved: 12_345,
            estimated_tokens_saved: 20_000,
            calls_saved: 42,
            packs_used: 2,
            packs_verified: 1,
            verify_passed: 1,
            verify_failed: 0,
            verify_attempts: 1,
            per_tool: [{ tool: 'search', calls: 20, tokens_saved: 9000, share_pct: 72.9 }],
          },
        }),
      );
    });

    const report = await new DaemonClient(base).getSavingsReport();
    expect(seen).toEqual({ method: 'GET', url: '/api/savings' });
    expect(report.value?.packs_used).toBe(2);
    expect(report.value?.per_tool[0]?.tool).toBe('search');
  });

  it('rejects a daemon error instead of returning an empty value block', async () => {
    const base = await startServer((_req, res) => {
      res.writeHead(500, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ error: 'boom' }));
    });
    await expect(new DaemonClient(base).getSavingsReport()).rejects.toThrow(/HTTP 500/);
  });
});
