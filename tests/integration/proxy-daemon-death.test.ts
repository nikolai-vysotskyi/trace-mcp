/**
 * TRA-1112: the daemon dies mid-session and the client keeps its tools —
 * asserted against the *built* dist/proxy.js, not the source modules.
 *
 * tests/daemon/session-proxy-send-failure.test.ts already covers the routing
 * decision (promote on a failed send, replay the frame locally), but it mocks
 * `LocalBackend` away. That mock is exactly the part the shipped artifact has
 * to get right on its own: proxy.js reaches local mode through a *dynamic*
 * import of a separate bundle chunk (dist/local-backend.js), which is the one
 * code path in this file's module graph that pulls in better-sqlite3 and
 * web-tree-sitter. A chunk that fails to load there — a bundler change that
 * drops it, a native binding the runtime node cannot open — turns every
 * request after the daemon's death into `-32603 Backend send failed`, with the
 * mocked unit test still green. Observed while writing this: under a runtime
 * node that could not open one napi binding, the rescue threw and all three
 * follow-up calls came back as transport errors.
 *
 * Skips when dist/proxy.js is absent (pre-build CI steps), like the eval CLI
 * smoke test next door.
 */

import { type ChildProcess, spawn } from 'node:child_process';
import http from 'node:http';
import { once } from 'node:events';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

const REPO_ROOT = join(import.meta.dirname, '..', '..');
const PROXY = join(REPO_ROOT, 'dist', 'proxy.js');
const describeIfBuilt = existsSync(PROXY) ? describe : describe.skip;

/** Answers /health and /mcp with canned frames, until `kill()`. */
async function startFakeDaemon(
  dataDir: string,
): Promise<{ port: number; kill: () => Promise<void> }> {
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => {
      body += c;
    });
    req.on('end', () => {
      if (!req.url?.startsWith('/mcp')) {
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: true, status: 'healthy', dataDir }));
        return;
      }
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
    kill: () =>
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

/** Line-delimited JSON-RPC over the child's stdio, keyed by request id. */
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

describeIfBuilt('built proxy.js survives the daemon dying mid-session (TRA-1112)', () => {
  let cleanup: (() => Promise<void>) | null = null;

  afterEach(async () => {
    await cleanup?.();
    cleanup = null;
  });

  it('answers tools/list from local mode after the daemon goes away', async () => {
    const sandbox = mkdtempSync(join(tmpdir(), 'trace-proxy-death-'));
    const project = join(sandbox, 'proj');
    const home = join(sandbox, 'home');
    mkdirSync(project);
    mkdirSync(home);
    writeFileSync(join(project, 'a.ts'), 'export function alpha() {\n  return 1;\n}\n');

    // Suppress auto-spawn only (not proxying): local mode must come from the
    // rescue path when this fixture daemon dies, not from a daemon the test
    // then races with.
    writeFileSync(join(home, 'daemon.disabled'), '{}');
    const daemon = await startFakeDaemon(home);
    const child = spawn(process.execPath, [PROXY, 'serve'], {
      cwd: project,
      env: {
        ...process.env,
        TRACE_MCP_HOME: home,
        TRACE_MCP_DATA_DIR: home,
        TRACE_MCP_DAEMON_PORT: String(daemon.port),
      },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    cleanup = async () => {
      // Wait for the child to actually be gone before removing the sandbox.
      // `kill()` only posts the request — the process is still alive when it
      // returns — and this child's cwd IS `sandbox/proj`, which Windows locks
      // for as long as it lives. So teardown raced the exit and threw
      // `EBUSY: rmdir`, failing a test whose assertions had already passed.
      //
      // Retrying the rmSync does not fix it: the lock is held by a process,
      // not by a lingering handle, so the retries just burn their budget while
      // it is still running. Waiting is both the correct fix and the cheaper
      // one — on a healthy run the exit has usually already happened.
      const exited = once(child, 'exit');
      child.kill('SIGKILL');
      await exited;
      await daemon.kill().catch(() => {});
      rmSync(sandbox, { recursive: true, force: true });
    };

    const client = attachClient(child);
    const init = await client.request(1, 'initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'daemon-death-test', version: '0' },
    });
    expect(init.error).toBeUndefined();
    client.notify('notifications/initialized');

    // Proxy mode: the fake daemon is the one answering.
    const served = await client.request(2, 'tools/list');
    expect(served.result?.servedBy).toBe('daemon');

    await daemon.kill();

    // The frame that discovers the dead daemon must still come back as a real
    // answer, not as a transport error the agent reads as "server is gone".
    const afterDeath = await client.request(3, 'tools/list');
    expect(afterDeath.error).toBeUndefined();
    expect(afterDeath.result?.tools?.length ?? 0).toBeGreaterThan(0);

    // And the session stays usable, rather than degrading for one lucky call.
    const next = await client.request(4, 'tools/list');
    expect(next.error).toBeUndefined();
    expect(next.result?.tools?.length ?? 0).toBeGreaterThan(0);
  }, 120_000);

  it('keeps the session when an update temporarily removes the lazy local bundle', async () => {
    const sandbox = mkdtempSync(join(tmpdir(), 'trace-proxy-update-'));
    const project = join(sandbox, 'proj');
    const home = join(sandbox, 'home');
    const install = join(sandbox, 'install');
    const dist = join(install, 'dist');
    mkdirSync(project);
    mkdirSync(home);
    mkdirSync(dist, { recursive: true });
    writeFileSync(join(project, 'a.ts'), 'export const alpha = 1;\n');
    copyFileSync(PROXY, join(dist, 'proxy.js'));
    copyFileSync(join(REPO_ROOT, 'dist', 'local-backend.js'), join(dist, 'local-backend.js'));
    writeFileSync(join(install, 'package.json'), '{"type":"module"}\n');
    symlinkSync(join(REPO_ROOT, 'node_modules'), join(install, 'node_modules'), 'dir');

    // Suppress auto-spawn only (not proxying): local mode must come from the
    // rescue path when this fixture daemon dies, not from a daemon the test
    // then races with.
    writeFileSync(join(home, 'daemon.disabled'), '{}');
    const daemon = await startFakeDaemon(home);
    const child = spawn(process.execPath, [join(dist, 'proxy.js'), 'serve'], {
      cwd: project,
      env: {
        ...process.env,
        TRACE_MCP_HOME: home,
        TRACE_MCP_DATA_DIR: home,
        TRACE_MCP_DAEMON_PORT: String(daemon.port),
      },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    cleanup = async () => {
      if (child.exitCode === null) {
        const exited = once(child, 'exit');
        child.kill('SIGKILL');
        await exited;
      }
      await daemon.kill().catch(() => {});
      rmSync(sandbox, { recursive: true, force: true });
    };

    const client = attachClient(child);
    const init = await client.request(1, 'initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'update-test', version: '0' },
    });
    expect(init.error).toBeUndefined();
    client.notify('notifications/initialized');
    expect((await client.request(2, 'tools/list')).result?.servedBy).toBe('daemon');

    const bundle = join(dist, 'local-backend.js');
    const backup = join(sandbox, 'local-backend.js');
    renameSync(bundle, backup);
    await daemon.kill();
    const restore = setTimeout(() => renameSync(backup, bundle), 1_500);
    try {
      const response = await client.request(3, 'tools/list');
      expect(response.error).toBeUndefined();
      expect(response.result?.tools?.length ?? 0).toBeGreaterThan(0);
    } finally {
      clearTimeout(restore);
      if (existsSync(backup)) renameSync(backup, bundle);
    }
  }, 120_000);

  it('keeps an open session when the whole package directory is swapped during daemon loss', async () => {
    const sandbox = mkdtempSync(join(tmpdir(), 'trace-proxy-package-swap-'));
    const project = join(sandbox, 'proj');
    const home = join(sandbox, 'home');
    const install = join(sandbox, 'trace-mcp');
    const backup = join(sandbox, 'trace-mcp.tmcp-bak-123');
    const dist = join(install, 'dist');
    mkdirSync(project);
    mkdirSync(home);
    mkdirSync(dist, { recursive: true });
    writeFileSync(join(project, 'a.ts'), 'export const alpha = 1;\n');
    copyFileSync(PROXY, join(dist, 'proxy.js'));
    copyFileSync(join(REPO_ROOT, 'dist', 'local-backend.js'), join(dist, 'local-backend.js'));
    writeFileSync(join(install, 'package.json'), '{"type":"module"}\n');
    symlinkSync(join(REPO_ROOT, 'node_modules'), join(install, 'node_modules'), 'dir');

    // Suppress auto-spawn only (not proxying): local mode must come from the
    // rescue path when this fixture daemon dies, not from a daemon the test
    // then races with.
    writeFileSync(join(home, 'daemon.disabled'), '{}');
    const daemon = await startFakeDaemon(home);
    const child = spawn(process.execPath, [join(dist, 'proxy.js'), 'serve'], {
      cwd: project,
      env: {
        ...process.env,
        TRACE_MCP_HOME: home,
        TRACE_MCP_DATA_DIR: home,
        TRACE_MCP_DAEMON_PORT: String(daemon.port),
      },
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    cleanup = async () => {
      if (child.exitCode === null) {
        const exited = once(child, 'exit');
        child.kill('SIGKILL');
        await exited;
      }
      await daemon.kill().catch(() => {});
      rmSync(sandbox, { recursive: true, force: true });
    };

    const client = attachClient(child);
    const init = await client.request(1, 'initialize', {
      protocolVersion: '2024-11-05',
      capabilities: {},
      clientInfo: { name: 'package-swap-test', version: '0' },
    });
    expect(init.error).toBeUndefined();
    client.notify('notifications/initialized');
    expect((await client.request(2, 'tools/list')).result?.servedBy).toBe('daemon');

    renameSync(install, backup);
    await daemon.kill();
    const restore = setTimeout(() => renameSync(backup, install), 1_500);
    try {
      const response = await client.request(3, 'tools/list');
      expect(response.error).toBeUndefined();
      expect(response.result?.tools?.length ?? 0).toBeGreaterThan(0);
      expect((await client.request(4, 'tools/list')).error).toBeUndefined();
    } finally {
      clearTimeout(restore);
      if (existsSync(backup)) renameSync(backup, install);
    }
  }, 120_000);
});
