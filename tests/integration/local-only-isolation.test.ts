/**
 * Daemon isolation through the built proxy entry: `TRACE_MCP_NO_DAEMON=1` must
 * run local-only without probing/proxying an otherwise healthy daemon, and a
 * session whose state home differs from the daemon's must not proxy to it.
 *
 * Skips when dist/proxy.js is absent (pre-build CI steps), like the
 * proxy-daemon-death test next door.
 */

import { type ChildProcess, spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

const REPO_ROOT = join(import.meta.dirname, '..', '..');
const PROXY = join(REPO_ROOT, 'dist', 'proxy.js');
const describeIfBuilt = existsSync(PROXY) ? describe : describe.skip;

interface FakeDaemon {
  port: number;
  healthHits: () => number;
  mcpHits: () => number;
  stop: () => Promise<void>;
}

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
        res.end(JSON.stringify({ status: 'ok', transport: 'http', pid: process.pid, dataDir }));
        return;
      }
      mcpHits += 1;
      let msg: { id?: unknown; method?: string } = {};
      try {
        msg = JSON.parse(body);
      } catch {
        /* notification or garbage */
      }
      if (msg.id === undefined || msg.id === null) {
        res.writeHead(202).end();
        return;
      }
      const result =
        msg.method === 'initialize'
          ? {
              protocolVersion: '2024-11-05',
              capabilities: { tools: {} },
              serverInfo: { name: 'fake-daemon', version: '0' },
            }
          : { servedBy: 'daemon', tools: [] };
      res.writeHead(200, { 'Content-Type': 'text/event-stream' });
      res.write(`data: ${JSON.stringify({ jsonrpc: '2.0', id: msg.id, result })}\n\n`);
      res.end();
    });
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    port: (server.address() as AddressInfo).port,
    healthHits: () => healthHits,
    mcpHits: () => mcpHits,
    stop: () =>
      new Promise<void>((resolve) => {
        server.closeAllConnections();
        server.close(() => resolve());
      }),
  };
}

interface RpcResponse {
  id: number;
  result?: { tools?: unknown[]; servedBy?: string };
  error?: { code: number; message: string };
}

function attachClient(child: ChildProcess) {
  const pending = new Map<number, (m: RpcResponse) => void>();
  let buf = '';
  child.stdout?.on('data', (d: Buffer) => {
    buf += d.toString('utf8');
    let i: number;
    while ((i = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, i);
      buf = buf.slice(i + 1);
      if (!line.trim()) continue;
      let m: RpcResponse;
      try {
        m = JSON.parse(line);
      } catch {
        continue;
      }
      pending.get(m.id)?.(m);
      pending.delete(m.id);
    }
  });
  return {
    request(id: number, method: string, params: unknown = {}): Promise<RpcResponse> {
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`timeout: ${method}`)), 60_000);
        pending.set(id, (m) => {
          clearTimeout(timer);
          resolve(m);
        });
        child.stdin?.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
      });
    },
    notify(method: string) {
      child.stdin?.write(`${JSON.stringify({ jsonrpc: '2.0', method })}\n`);
    },
  };
}

async function runProxySession(opts: {
  daemon: FakeDaemon;
  home: string;
  env?: Record<string, string>;
}): Promise<{ init: RpcResponse; list: RpcResponse; stderr: string }> {
  const sandbox = mkdtempSync(join(tmpdir(), 'trace-local-only-'));
  const project = join(sandbox, 'proj');
  mkdirSync(project);
  writeFileSync(join(project, 'a.ts'), 'export function alpha() {\n  return 1;\n}\n');
  const child = spawn(process.execPath, [PROXY, 'serve'], {
    cwd: project,
    env: {
      ...process.env,
      TRACE_MCP_HOME: opts.home,
      TRACE_MCP_DATA_DIR: opts.home,
      TRACE_MCP_DAEMON_PORT: String(opts.daemon.port),
      ...opts.env,
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  });
  let stderr = '';
  child.stderr?.on('data', (d: Buffer) => {
    stderr += d.toString('utf8');
  });
  const cleanup = async () => {
    const exited = once(child, 'exit');
    child.kill('SIGKILL');
    await exited;
    rmSync(sandbox, { recursive: true, force: true });
  };
  try {
    const client = attachClient(child);
    const init = await client.request(1, 'initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'local-only-test', version: '0' },
    });
    client.notify('notifications/initialized');
    const list = await client.request(2, 'tools/list');
    return { init, list, stderr };
  } finally {
    await cleanup();
  }
}

describeIfBuilt('built proxy.js daemon isolation', () => {
  const cleanups: Array<() => Promise<void>> = [];
  afterEach(async () => {
    while (cleanups.length > 0) {
      try {
        await cleanups.pop()?.();
      } catch {
        /* best-effort */
      }
    }
  });

  it('TRACE_MCP_NO_DAEMON=1 never probes or proxies a live daemon', async () => {
    const home = mkdtempSync(join(tmpdir(), 'trace-local-only-home-'));
    cleanups.push(async () => rmSync(home, { recursive: true, force: true }));
    const daemon = await startFakeDaemon(home);
    cleanups.push(daemon.stop);

    const { init, list, stderr } = await runProxySession({
      daemon,
      home,
      env: { TRACE_MCP_NO_DAEMON: '1' },
    });

    expect(init.error).toBeUndefined();
    expect(list.error).toBeUndefined();
    expect(list.result?.servedBy).toBeUndefined();
    expect(list.result?.tools?.length ?? 0).toBeGreaterThan(0);
    expect(stderr).toContain('"mode":"local"');
    expect(daemon.healthHits()).toBe(0);
    expect(daemon.mcpHits()).toBe(0);
  }, 120_000);

  it('does not proxy to a daemon advertising another dataDir', async () => {
    const home = mkdtempSync(join(tmpdir(), 'trace-local-only-home-'));
    cleanups.push(async () => rmSync(home, { recursive: true, force: true }));
    const daemon = await startFakeDaemon(join(home, 'other-home'));
    cleanups.push(daemon.stop);

    const { init, list } = await runProxySession({ daemon, home });

    expect(init.error).toBeUndefined();
    expect(list.error).toBeUndefined();
    expect(list.result?.servedBy).toBeUndefined();
    expect(list.result?.tools?.length ?? 0).toBeGreaterThan(0);
    expect(daemon.mcpHits()).toBe(0);
  }, 120_000);
});
