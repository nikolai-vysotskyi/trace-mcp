import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import { createServer, request } from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';

const rust = path.resolve(process.env.TRACE_TEST_RUST_BIN ?? 'rust/target/debug/trace');
const nodeDist = path.resolve(process.env.TRACE_TEST_NODE_DIST ?? 'dist');
const loopback = '127.0.0.1';

async function listen(server) {
  server.listen(0, loopback);
  await once(server, 'listening');
  const { port } = server.address();
  assert.notEqual(port, 3741, 'the test requires an isolated port');
  return port;
}

async function unusedPort() {
  const server = createServer();
  const port = await listen(server);
  await new Promise((resolve) => server.close(resolve));
  return port;
}

function observeDaemon(port, requests) {
  return createServer(async (incoming, outgoing) => {
    const chunks = [];
    for await (const chunk of incoming) chunks.push(chunk);
    const body = Buffer.concat(chunks);
    const isMcp = incoming.url.split('?')[0] === '/mcp';
    const method = isMcp && incoming.method === 'POST' ? JSON.parse(body).method : incoming.method;
    const upstream = request(
      {
        host: loopback,
        port,
        path: incoming.url,
        method: incoming.method,
        headers: { ...incoming.headers, host: `${loopback}:${port}` },
        agent: false,
      },
      (response) => {
        if (isMcp) requests.push({ method, status: response.statusCode });
        if (incoming.headers.connection === 'close') response.headers.connection = 'close';
        outgoing.writeHead(response.statusCode, response.headers);
        response.pipe(outgoing);
      },
    );
    upstream.on('error', () => {
      outgoing.writeHead(502).end();
    });
    outgoing.on('close', () => upstream.destroy());
    upstream.end(body);
  });
}

async function waitForHealth(port, child, signal) {
  for (let attempt = 0; attempt < 200; attempt++) {
    assert.equal(child.exitCode, null, 'daemon exited before becoming healthy');
    try {
      const response = await fetch(`http://${loopback}:${port}/health`, { signal });
      await response.body?.cancel();
      if (response.ok) return;
    } catch {
      // The socket can refuse connections until startup finishes.
    }
    await delay(100, undefined, { signal });
  }
  assert.fail('daemon did not become healthy');
}

for (const [proxyEngine, daemonEngine] of [
  ['rust', 'node'],
  ['node', 'rust'],
  ['rust', 'rust'],
  ['node', 'node'],
]) {
  test(`${proxyEngine} stdio proxy with ${daemonEngine} HTTP daemon`, {
    timeout: 45_000,
  }, async (t) => {
    const temp = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'trace-proxy-parity-')));
    const root = path.join(temp, 'project');
    const dataDir = path.join(temp, 'data');
    await fs.mkdir(root);
    await fs.mkdir(dataDir);
    const env = {
      ...process.env,
      HOME: temp,
      USERPROFILE: temp,
      TRACE_MCP_HOME: dataDir,
      TRACE_MCP_DATA_DIR: dataDir,
      TRACE_MCP_ALLOW_TEST_ROOTS: '1',
      TRACE_MCP_ALLOW_EPHEMERAL_DAEMON: '1',
      TRACE_MCP_TELEMETRY: 'off',
      TRACE_MCP_NO_AUTO_UPDATE: '1',
      TRACE_MCP_PROXY_INITIALIZE_TIMEOUT: '10000',
      TRACE_MCP_REPO_ROOT: root,
    };
    delete env.TRACE_MCP_NO_DAEMON;
    delete env.TRACE_MCP_CLIENT_PROFILE;
    delete env.TRACE_MCP_PRESET;
    if (process.platform === 'darwin') {
      // Daemon startup normally queries the desktop launchd job for diagnostics.
      await fs.writeFile(path.join(temp, 'launchctl'), '#!/bin/sh\nexit 1\n', { mode: 0o755 });
      env.PATH = `${temp}${path.delimiter}${env.PATH ?? ''}`;
    }
    const children = [];
    const logs = [];
    let relay;
    function launch(engine, entry, args, port) {
      const executable = engine === 'rust' ? rust : process.execPath;
      const command = engine === 'rust' ? args : [path.join(nodeDist, entry), ...args];
      const child = spawn(executable, command, {
        cwd: root,
        env: { ...env, TRACE_MCP_DAEMON_PORT: String(port) },
        stdio: ['pipe', 'pipe', 'pipe'],
        signal: t.signal,
      });
      children.push(child);
      child.on('error', (error) => logs.push(String(error)));
      child.stderr.on('data', (chunk) => logs.push(chunk.toString()));
      return child;
    }

    try {
      execFileSync('git', ['init', '-q'], { cwd: root, env });
      await fs.writeFile(
        path.join(root, 'hello.ts'),
        'export function hello() { return "hello"; }\n',
      );

      const daemonPort = await unusedPort();
      const daemon = launch(
        daemonEngine,
        'cli.js',
        ['serve-http', '--host', loopback, '--port', String(daemonPort)],
        daemonPort,
      );
      daemon.stdout.resume();
      await waitForHealth(daemonPort, daemon, t.signal);

      // Observe the HTTP statuses from the real daemon. The stdio client can
      // return a successful initialize from its local fallback after a 406.
      const requests = [];
      relay = observeDaemon(daemonPort, requests);
      const proxyPort = await listen(relay);
      const proxy = launch(
        proxyEngine,
        'proxy.js',
        proxyEngine === 'rust' ? ['serve', '--stdio', '--root', root] : [],
        proxyPort,
      );
      const lines = createInterface({ input: proxy.stdout, signal: t.signal });
      const replies = lines[Symbol.asyncIterator]();
      function send(method, id, params) {
        proxy.stdin.write(`${JSON.stringify({ jsonrpc: '2.0', id, method, params })}\n`);
      }
      async function reply(id, method) {
        for (;;) {
          const line = await replies.next();
          assert.ok(!line.done, `stdout closed before reply to ${method}`);
          if (!line.value.trim()) continue;
          const message = JSON.parse(line.value);
          if (message.id !== id) continue;
          assert.ok(
            requests.some((r) => r.method === method && r.status === 200),
            JSON.stringify(requests),
          );
          assert.ok(message.result, JSON.stringify(message));
          return message.result;
        }
      }

      send('initialize', 1, {
        protocolVersion: '2025-03-26',
        capabilities: {},
        clientInfo: { name: 'trace-proxy-parity', version: '1' },
      });
      await reply(1, 'initialize');
      send('notifications/initialized');
      send('tools/list', 2);
      assert.ok(
        (await reply(2, 'tools/list')).tools.some((tool) => tool.name === 'get_project_map'),
      );
      send('tools/call', 3, { name: 'get_project_map', arguments: { summary_only: true } });
      const result = await reply(3, 'tools/call');
      assert.ok(!result.isError, JSON.stringify(result));
      assert.ok(requests.some((r) => r.method === 'notifications/initialized' && r.status === 202));
      const exited = once(proxy, 'exit');
      proxy.stdin.end();
      assert.equal((await exited)[0], 0);
      if (proxyEngine === 'rust') {
        assert.ok(
          requests.some((r) => r.method === 'DELETE' && r.status < 300),
          JSON.stringify(requests),
        );
      }
    } catch (error) {
      t.diagnostic(logs.join(''));
      throw error;
    } finally {
      relay?.closeAllConnections();
      relay?.close();
      await Promise.all(
        children.map(async (child) => {
          if (child.exitCode != null || child.signalCode != null || !child.pid) return;
          const closed = once(child, 'close');
          child.kill('SIGKILL');
          await closed;
        }),
      );
      await fs.rm(temp, { recursive: true, force: true });
    }
  });
}
