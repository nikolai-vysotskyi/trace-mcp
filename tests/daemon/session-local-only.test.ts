import http from 'node:http';
import { PassThrough } from 'node:stream';
import type { JSONRPCMessage } from '@modelcontextprotocol/sdk/types.js';
import { afterEach, describe, expect, it, vi } from 'vitest';

/**
 * Daemon isolation: a session that runs local-only or whose state home does
 * not match the listening daemon must never probe or proxy to that daemon.
 */

vi.mock('../../src/daemon/lifecycle.js', () => ({
  tryAutoSpawnDaemon: () => new Promise(() => {}),
}));

vi.mock('../../src/daemon/router/local-backend.js', () => ({
  LocalBackend: class {
    readonly kind = 'local' as const;
    onmessage?: (msg: JSONRPCMessage) => void;
    async start(): Promise<void> {}
    async stop(): Promise<void> {}
    async send(msg: JSONRPCMessage): Promise<void> {
      const id = (msg as { id?: string | number }).id;
      if (id === undefined) return;
      this.onmessage?.({
        jsonrpc: '2.0',
        id,
        result: { servedBy: 'local' },
      } as unknown as JSONRPCMessage);
    }
  },
}));

const { TraceMcpConfigSchema } = await import('../../src/config.js');
const { TRACE_MCP_HOME } = await import('../../src/global.js');
const { StdioSession } = await import('../../src/daemon/router/session.js');

interface FakeDaemon {
  port: number;
  healthHits: () => number;
  mcpHits: () => number;
  close: () => Promise<void>;
}

/** Fake daemon advertising `dataDir` on /health and answering /mcp. */
async function startFakeDaemon(dataDir: string): Promise<FakeDaemon> {
  let healthHits = 0;
  let mcpHits = 0;
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => {
      body += c;
    });
    req.on('end', () => {
      if (!req.url?.startsWith('/mcp')) {
        healthHits += 1;
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: true, status: 'ok', pid: process.pid, dataDir }));
        return;
      }
      mcpHits += 1;
      let id: unknown;
      try {
        id = JSON.parse(body).id;
      } catch {
        /* notification or garbage */
      }
      if (id === undefined || id === null) {
        res.writeHead(202).end();
        return;
      }
      res.writeHead(200, { 'Content-Type': 'text/event-stream' });
      res.write(
        `data: ${JSON.stringify({
          jsonrpc: '2.0',
          id,
          result: { servedBy: 'proxy', serverInfo: { name: 'd' } },
        })}\n\n`,
      );
      res.end();
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = (server.address() as { port: number }).port;
  return {
    port,
    healthHits: () => healthHits,
    mcpHits: () => mcpHits,
    close: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

async function waitForId(frames: unknown[], id: number, ms: number): Promise<unknown> {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    const hit = frames.find((f) => {
      const m = f as Record<string, unknown>;
      return m.id === id && (Object.hasOwn(m, 'result') || Object.hasOwn(m, 'error'));
    });
    if (hit) return hit;
    await new Promise<void>((resolve) => {
      const t = setTimeout(resolve, 25);
      t.unref?.();
    });
  }
  return undefined;
}

/** Boot a session against `daemon`, send initialize + tools/list. */
async function askSession(
  daemon: FakeDaemon,
  opts: { localOnly?: boolean; dataDir?: string },
): Promise<{
  initialize: unknown;
  toolsList: unknown;
  session: InstanceType<typeof StdioSession>;
}> {
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const frames: unknown[] = [];
  stdout.on('data', (chunk: Buffer) => {
    for (const line of chunk.toString('utf8').split('\n')) {
      if (line.trim()) frames.push(JSON.parse(line));
    }
  });
  const session = new StdioSession({
    projectRoot: process.cwd(),
    indexRoot: process.cwd(),
    config: TraceMcpConfigSchema.parse({}),
    sharedDbPath: '/nonexistent/shared.db',
    daemonPort: daemon.port,
    idleTimeoutMs: 0,
    // Far longer than the test: the watcher must not decide anything here.
    daemonStabilityMs: 600_000,
    autoSpawnDaemon: false,
    localOnly: opts.localOnly,
    dataDir: opts.dataDir,
    handshakeTimeoutMs: 0,
    stdin,
    stdout,
  });
  await session.bootstrap();
  stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: {} })}\n`);
  const initialize = await waitForId(frames, 1, 3_000);
  stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: {} })}\n`);
  const toolsList = await waitForId(frames, 2, 3_000);
  return { initialize, toolsList, session };
}

describe('StdioSession daemon isolation', () => {
  const cleanups: Array<() => Promise<void>> = [];

  afterEach(async () => {
    while (cleanups.length > 0) {
      try {
        await cleanups.pop()?.();
      } catch {
        /* best-effort */
      }
    }
    vi.clearAllMocks();
  });

  it('localOnly never probes or proxies to a matching live daemon', async () => {
    const daemon = await startFakeDaemon(TRACE_MCP_HOME);
    const { initialize, session } = await askSession(daemon, { localOnly: true });
    cleanups.push(async () => {
      await session.shutdown('test');
      await daemon.close();
    });

    expect(initialize).toMatchObject({ id: 1, result: { servedBy: 'local' } });
    expect(daemon.healthHits()).toBe(0);
    expect(daemon.mcpHits()).toBe(0);
  });

  it('does not proxy to a daemon advertising a different dataDir', async () => {
    const daemon = await startFakeDaemon('/some/other/trace-home');
    const { initialize, toolsList, session } = await askSession(daemon, {
      dataDir: TRACE_MCP_HOME,
    });
    cleanups.push(async () => {
      await session.shutdown('test');
      await daemon.close();
    });

    expect(initialize).toMatchObject({ id: 1, result: { servedBy: 'local' } });
    expect(toolsList).toMatchObject({ id: 2, result: { servedBy: 'local' } });
    expect(daemon.mcpHits()).toBe(0);
  });

  it('still proxies when the daemon dataDir matches the session state home', async () => {
    const daemon = await startFakeDaemon(TRACE_MCP_HOME);
    const { initialize, session } = await askSession(daemon, { dataDir: TRACE_MCP_HOME });
    cleanups.push(async () => {
      await session.shutdown('test');
      await daemon.close();
    });

    expect(initialize).toMatchObject({ id: 1, result: { servedBy: 'proxy' } });
    expect(daemon.mcpHits()).toBeGreaterThan(0);
  });
});
