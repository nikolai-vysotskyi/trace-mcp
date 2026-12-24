import http from 'node:http';
import { PassThrough } from 'node:stream';
import { afterEach, describe, expect, it, vi } from 'vitest';

/**
 * Slow-vs-dead discrimination on the proxy send path (TRA-1997).
 *
 * Night QA showed `proxy-send-failed` as a flat ~5/min shelf with the daemon
 * healthy all along: every transient send failure (bulk-index event-loop
 * stalls, TRA-1828) permanently promoted a thin proxy session to a full
 * local backend. The rescue path (TRA-1080) was built for a *dead* daemon —
 * a merely starved one must not trigger it.
 *
 * `rescueFailedProxySend` now probes /health (the same slow-vs-dead signal
 * the handshake path uses) before promoting: a reachable daemon records
 * `proxy-send-transient` with attribution and stays proxy — only that one
 * request fails — while a silent daemon keeps the old promote-to-local
 * rescue with the same attribution attached.
 */

const { recorded } = vi.hoisted(() => ({
  recorded: [] as Array<{ reason: string; details?: unknown }>,
}));

vi.mock('../../src/logger.js', () => ({
  logger: {
    info: vi.fn(),
    warn: vi.fn(),
    error: vi.fn(),
    debug: vi.fn(),
    fatal: vi.fn(),
    trace: vi.fn(),
  },
}));

vi.mock('../../src/daemon/lifecycle.js', () => ({
  tryAutoSpawnDaemon: () => new Promise(() => {}),
}));

vi.mock('../../src/daemon/router/fallback-stats.js', () => ({
  PROXY_SEND_TRANSIENT_REASON: 'proxy-send-transient',
  recordSessionFallback: (reason: string, _file?: string, details?: unknown) => {
    recorded.push({ reason, details });
  },
}));

vi.mock('../../src/daemon/router/local-backend.js', () => ({
  LocalBackend: class FakeLocalBackend {
    readonly kind = 'local' as const;
    onmessage?: (msg: unknown) => void;
    onerror?: (err: Error) => void;
    async start(): Promise<void> {}
    async stop(): Promise<void> {}
    async send(msg: unknown): Promise<void> {
      const id = (msg as { id?: string | number }).id;
      this.onmessage?.({ jsonrpc: '2.0', id, result: { servedBy: 'fake-local' } });
    }
  },
}));

const { TraceMcpConfigSchema } = await import('../../src/config.js');
const { TRACE_MCP_HOME } = await import('../../src/global.js');
const { StdioSession } = await import('../../src/daemon/router/session.js');

/** Fake daemon: /health answers, /mcp POSTs die mid-flight (starved loop). */
async function startStarvedDaemon(): Promise<{
  port: number;
  killMcp: () => void;
  /** Answer the next POST /mcp once with a valid SSE result (streak reset). */
  answerOnce: () => void;
  /** Daemon recovers (optionally as a new process): every POST /mcp answered. */
  restart: (pid?: number) => void;
  close: () => Promise<void>;
}> {
  let mcpAlive = true;
  let answerNext = false;
  let healthy = false;
  let pid = 1000;
  const server = http.createServer((req, res) => {
    if (req.url?.startsWith('/mcp') && req.method === 'POST' && (answerNext || healthy)) {
      answerNext = false;
      const chunks: Buffer[] = [];
      req.on('data', (c: Buffer) => chunks.push(c));
      req.on('end', () => {
        let id: unknown = null;
        try {
          id = (JSON.parse(Buffer.concat(chunks).toString('utf8')) as { id?: unknown }).id;
        } catch {
          /* malformed — answer with null id */
        }
        res.writeHead(200, { 'Content-Type': 'text/event-stream', Connection: 'close' });
        res.end(
          `data: ${JSON.stringify({ jsonrpc: '2.0', id, result: { tools: [], servedBy: `daemon-${pid}` } })}\n\n`,
        );
      });
      return;
    }
    req.resume();
    if (req.url === '/health' || req.url?.startsWith('/health')) {
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ status: 'ok', pid, dataDir: TRACE_MCP_HOME }));
      return;
    }
    if (req.url?.startsWith('/mcp')) {
      if (req.method === 'GET') {
        // No SSE stream — the SDK treats 405 as "POST-only, fine".
        res.writeHead(405, { 'Content-Type': 'text/plain' });
        res.end('no sse');
        return;
      }
      if (!mcpAlive) {
        res.destroy();
        return;
      }
      // Starved event loop: accept the socket, never answer.
      return;
    }
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end('{}');
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as { port: number }).port;
  return {
    port,
    killMcp: () => {
      mcpAlive = false;
    },
    answerOnce: () => {
      answerNext = true;
    },
    restart: (newPid?: number) => {
      if (newPid !== undefined) pid = newPid;
      healthy = true;
    },
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

function makeSession(
  port: number,
  stdin: PassThrough,
  stdout: PassThrough,
  extra: { disabledDaemonRecheckMs?: number } = {},
) {
  return new StdioSession({
    projectRoot: process.cwd(),
    indexRoot: process.cwd(),
    config: TraceMcpConfigSchema.parse({}),
    sharedDbPath: '/nonexistent/shared.db',
    daemonPort: port,
    idleTimeoutMs: 0,
    daemonStabilityMs: 60_000,
    autoSpawnDaemon: false,
    autoSpawnTimeoutMs: 20_000,
    handshakeTimeoutMs: 0,
    stdin,
    stdout,
    ...extra,
  });
}

async function waitFor(
  frames: unknown[],
  pred: (f: unknown) => boolean,
  timeoutMs = 15_000,
): Promise<unknown> {
  const start = Date.now();
  for (;;) {
    const hit = frames.find(pred);
    if (hit !== undefined) return hit;
    if (Date.now() - start > timeoutMs) throw new Error('timed out waiting for frame');
    await new Promise<void>((r) => setTimeout(r, 50));
  }
}

const isAnswer = (id: number) => (f: unknown) => {
  const m = f as Record<string, unknown>;
  return m.id === id && (Object.hasOwn(m, 'result') || Object.hasOwn(m, 'error'));
};

describe('rescueFailedProxySend slow-vs-dead gate (TRA-1997)', () => {
  let cleanup: (() => Promise<void>) | null = null;
  afterEach(async () => {
    recorded.length = 0;
    await cleanup?.();
    cleanup = null;
  });

  it('answers a pre-initialize server/discover probe locally and then accepts initialize', async () => {
    let mcpPosts = 0;
    const server = http.createServer((req, res) => {
      req.resume();
      if (req.url?.startsWith('/health')) {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ status: 'ok', dataDir: TRACE_MCP_HOME }));
        return;
      }
      if (req.url?.startsWith('/mcp') && req.method === 'POST') mcpPosts++;
      res.writeHead(404);
      res.end('Session expired, reinitialize required');
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = (server.address() as { port: number }).port;
    const stdin = new PassThrough();
    const stdout = new PassThrough();
    const session = makeSession(port, stdin, stdout);
    cleanup = async () => {
      await session.shutdown('test');
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    };
    const frames: unknown[] = [];
    stdout.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split('\n')) {
        if (line.trim()) frames.push(JSON.parse(line));
      }
    });

    await session.bootstrap();
    stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'server/discover' })}\n`);
    const probe = (await waitFor(frames, isAnswer(1), 2_000)) as {
      error?: { code: number };
    };
    expect(probe.error?.code).toBe(-32601);
    expect(mcpPosts).toBe(0);
    expect(recorded).toEqual([]);

    stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'initialize', params: {} })}\n`);
    const initialized = (await waitFor(frames, isAnswer(2), 4_000)) as Record<string, unknown>;
    expect(initialized).toHaveProperty('result');
    expect(mcpPosts).toBeGreaterThan(0);
  }, 10_000);

  it('stays proxy when /health answers: transient is recorded with attribution, one request fails', async () => {
    const daemon = await startStarvedDaemon();
    const stdin = new PassThrough();
    const stdout = new PassThrough();
    const session = makeSession(daemon.port, stdin, stdout);
    cleanup = async () => {
      await session.shutdown('test');
      await daemon.close();
    };

    const frames: unknown[] = [];
    stdout.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split('\n')) {
        if (line.trim()) frames.push(JSON.parse(line));
      }
    });

    await session.bootstrap();
    // Hangs on the daemon side: withRetry burns its 3 attempts, then the
    // rescue probes /health (alive) and stays proxy. Fail the POST fast so
    // the test does not wait out the daemon's never-answer.
    daemon.killMcp();
    stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 7, method: 'tools/list', params: {} })}\n`);

    const answer = (await waitFor(frames, isAnswer(7))) as Record<string, unknown>;
    expect(answer).toHaveProperty('error');
    expect((answer.error as { code: number }).code).toBe(-32603);

    // No promotion: only the transient marker, with which frame failed and why.
    expect(recorded.map((r) => r.reason)).toEqual(['proxy-send-transient']);
    const details = recorded[0].details as Record<string, unknown>;
    expect(details.tool).toBe('tools/list');
    expect(details.reqId).toBe(7);
    expect(String(details.err ?? '')).not.toHaveLength(0);
  }, 30_000);

  it('promotes to local when the daemon is silent, replaying through the new backend', async () => {
    const daemon = await startStarvedDaemon();
    const stdin = new PassThrough();
    const stdout = new PassThrough();
    const session = makeSession(daemon.port, stdin, stdout);
    cleanup = async () => {
      await session.shutdown('test');
      await daemon.close();
    };

    const frames: unknown[] = [];
    stdout.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split('\n')) {
        if (line.trim()) frames.push(JSON.parse(line));
      }
    });

    await session.bootstrap();
    // Dead daemon: every socket dies AND /health is gone.
    await daemon.close();
    stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 9, method: 'tools/list', params: {} })}\n`);

    // The frame is replayed through the local backend, not failed.
    const answer = (await waitFor(frames, isAnswer(9))) as Record<string, unknown>;
    expect(answer).toHaveProperty('result');

    expect(recorded.map((r) => r.reason)).toEqual(['proxy-send-failed']);
    const details = recorded[0].details as Record<string, unknown>;
    expect(details.tool).toBe('tools/list');
    expect(details.reqId).toBe(9);
    expect(String(details.err ?? '')).not.toHaveLength(0);
  }, 30_000);

  it('a streak of live-/health failures promotes and pins proxy off (wedged handler)', async () => {
    const daemon = await startStarvedDaemon();
    const stdin = new PassThrough();
    const stdout = new PassThrough();
    const session = makeSession(daemon.port, stdin, stdout);
    cleanup = async () => {
      await session.shutdown('test');
      await daemon.close();
    };

    const frames: unknown[] = [];
    stdout.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split('\n')) {
        if (line.trim()) frames.push(JSON.parse(line));
      }
    });

    await session.bootstrap();
    // /health answers, every POST /mcp dies: the wedged-handler case.
    daemon.killMcp();
    const sendList = (id: number) =>
      stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/list', params: {} })}\n`);

    // First two fail on the proxy; the third consecutive failure promotes.
    sendList(31);
    const first = (await waitFor(frames, isAnswer(31))) as Record<string, unknown>;
    expect(first).toHaveProperty('error');
    sendList(32);
    const second = (await waitFor(frames, isAnswer(32))) as Record<string, unknown>;
    expect(second).toHaveProperty('error');
    sendList(33);
    const third = (await waitFor(frames, isAnswer(33))) as Record<string, unknown>;
    expect(third).toHaveProperty('result');

    expect(recorded.map((r) => r.reason)).toEqual([
      'proxy-send-transient',
      'proxy-send-transient',
      'proxy-send-failed',
    ]);

    // Promoted and pinned: the next frame is served locally, nothing re-adopts.
    sendList(34);
    const fourth = (await waitFor(frames, isAnswer(34))) as Record<string, unknown>;
    expect(fourth).toHaveProperty('result');
    expect(recorded).toHaveLength(3);
  }, 60_000);

  it('one answered frame resets the streak — spread-out blips never promote', async () => {
    const daemon = await startStarvedDaemon();
    const stdin = new PassThrough();
    const stdout = new PassThrough();
    const session = makeSession(daemon.port, stdin, stdout);
    cleanup = async () => {
      await session.shutdown('test');
      await daemon.close();
    };

    const frames: unknown[] = [];
    stdout.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split('\n')) {
        if (line.trim()) frames.push(JSON.parse(line));
      }
    });

    await session.bootstrap();
    daemon.killMcp();
    const sendList = (id: number) =>
      stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/list', params: {} })}\n`);

    sendList(41);
    const first = (await waitFor(frames, isAnswer(41))) as Record<string, unknown>;
    expect(first).toHaveProperty('error');

    // One success between failures: the streak restarts at zero.
    daemon.answerOnce();
    sendList(42);
    const ok = (await waitFor(frames, isAnswer(42))) as Record<string, unknown>;
    expect(ok).toHaveProperty('result');

    sendList(43);
    const third = (await waitFor(frames, isAnswer(43))) as Record<string, unknown>;
    expect(third).toHaveProperty('error');
    sendList(44);
    const fourth = (await waitFor(frames, isAnswer(44))) as Record<string, unknown>;
    expect(fourth).toHaveProperty('error');

    // Two consecutive at most — still proxy, never promoted.
    expect(recorded.map((r) => r.reason)).toEqual([
      'proxy-send-transient',
      'proxy-send-transient',
      'proxy-send-transient',
    ]);
  }, 60_000);
  it.each([
    ['a restarted daemon (new pid)', 2000, 'daemon-2000'],
    ['the same daemon once its MCP handler answers again', undefined, 'daemon-1000'],
  ])(
    'a session pinned off a wedged daemon re-adopts %s',
    async (_label, newPid, servedByDaemon) => {
      const daemon = await startStarvedDaemon();
      const stdin = new PassThrough();
      const stdout = new PassThrough();
      const session = makeSession(daemon.port, stdin, stdout, { disabledDaemonRecheckMs: 100 });
      cleanup = async () => {
        await session.shutdown('test');
        await daemon.close();
      };
      const frames: unknown[] = [];
      stdout.on('data', (chunk: Buffer) => {
        for (const line of chunk.toString('utf8').split('\n')) {
          if (line.trim()) frames.push(JSON.parse(line));
        }
      });
      await session.bootstrap();
      daemon.killMcp();
      const sendList = (id: number) =>
        stdin.write(
          `${JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/list', params: {} })}\n`,
        );
      for (const id of [41, 42, 43]) {
        sendList(id);
        await waitFor(frames, isAnswer(id));
      }
      expect(recorded.at(-1)?.reason).toBe('proxy-send-failed');

      // Same daemon still wedged: several rechecks later the session stays local.
      await new Promise((r) => setTimeout(r, 400));
      sendList(44);
      const local = (await waitFor(frames, isAnswer(44))) as { result?: { servedBy?: string } };
      expect(local.result?.servedBy).toBe('fake-local');

      daemon.restart(newPid);
      const start = Date.now();
      let served: string | undefined;
      for (let id = 45; Date.now() - start < 10_000; id++) {
        sendList(id);
        const f = (await waitFor(frames, isAnswer(id))) as { result?: { servedBy?: string } };
        served = f.result?.servedBy;
        if (served === servedByDaemon) break;
        await new Promise((r) => setTimeout(r, 100));
      }
      expect(served).toBe(servedByDaemon);
    },
    60_000,
  );
  it('a failed re-adoption swap keeps serving locally and retries on the next check', async () => {
    const daemon = await startStarvedDaemon();
    const stdin = new PassThrough();
    const stdout = new PassThrough();
    const session = makeSession(daemon.port, stdin, stdout, { disabledDaemonRecheckMs: 100 });
    cleanup = async () => {
      await session.shutdown('test');
      await daemon.close();
    };
    const frames: unknown[] = [];
    stdout.on('data', (chunk: Buffer) => {
      for (const line of chunk.toString('utf8').split('\n')) {
        if (line.trim()) frames.push(JSON.parse(line));
      }
    });
    await session.bootstrap();
    daemon.killMcp();
    const sendList = (id: number) =>
      stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method: 'tools/list', params: {} })}\n`);
    for (const id of [61, 62, 63]) {
      sendList(id);
      await waitFor(frames, isAnswer(id));
    }

    // The daemon vanishes between the probe and the proxy backend's start.
    let failedStarts = 0;
    const internals = session as unknown as { buildProxyBackend: () => unknown };
    const realBuild = internals.buildProxyBackend.bind(session);
    internals.buildProxyBackend = () => {
      if (failedStarts > 0) return realBuild();
      failedStarts++;
      return {
        kind: 'proxy',
        async start() {
          throw new Error('daemon gone');
        },
        async stop() {},
        async send() {},
      };
    };
    daemon.restart(3000);

    // Still served (locally) right after the failed swap...
    await new Promise((r) => setTimeout(r, 250));
    expect(failedStarts).toBe(1);
    // ...and a later check re-adopts.
    const start = Date.now();
    let served: string | undefined;
    for (let id = 64; Date.now() - start < 10_000; id++) {
      sendList(id);
      const f = (await waitFor(frames, isAnswer(id))) as { result?: { servedBy?: string } };
      served = f.result?.servedBy;
      expect(served).toBeDefined();
      if (served === 'daemon-3000') break;
      await new Promise((r) => setTimeout(r, 100));
    }
    expect(served).toBe('daemon-3000');
  }, 60_000);
});
