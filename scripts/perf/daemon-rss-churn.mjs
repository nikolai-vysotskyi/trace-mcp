import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { daemonAuthHeaders } from '../daemon-token.mjs';

// Scratch-only RSS/footprint attribution for project churn (TRA-3300).
// Run after `pnpm build`: node scripts/perf/daemon-rss-churn.mjs > profile.jsonl
const arg = (name, fallback) => {
  const index = process.argv.indexOf(`--${name}`);
  return index < 0 ? fallback : Number(process.argv[index + 1]);
};
const projectCount = arg('projects', 10);
const fileCount = arg('files', 600);
const cycleCount = arg('cycles', 3);
const idleMs = arg('idle-ms', 30_000);
if (![projectCount, fileCount, cycleCount, idleMs].every((n) => Number.isInteger(n) && n > 0)) {
  throw Error('Expected positive integer --projects, --files, --cycles and --idle-ms');
}
const port = arg('port', 37433);
if (!Number.isInteger(port) || port < 1024 || port > 65535 || port === 3741) {
  throw Error('Choose an unused non-default --port between 1024 and 65535');
}
// Resolve the Multica daemon PID before creating the scratch process. If this
// fails, no child exists to leak. Keep the PID for cleanup if a later status
// query fails transiently.
const multicaDaemonPid = process.env.MULTICA_CLI_PATH
  ? JSON.parse(
      execFileSync(process.env.MULTICA_CLI_PATH, ['daemon', 'status', '--output', 'json'], {
        encoding: 'utf8',
        timeout: 5_000,
      }),
    ).pid
  : null;
if (process.env.MULTICA_CLI_PATH && !Number.isInteger(multicaDaemonPid)) {
  throw Error('Multica daemon status did not report a PID');
}
const repo = join(import.meta.dirname, '..', '..');
const root = mkdtempSync(join(tmpdir(), 'tra3300-'));
const base = `http://127.0.0.1:${port}`;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const env = {
  ...process.env,
  TRACE_MCP_DATA_DIR: join(root, 'data'),
  TRACE_MCP_HOME: join(root, 'data'),
  TRACE_MCP_AUTO_UPDATE: '0',
  TRACE_MCP_NO_UPDATE_CHECK: '1',
  TRACE_MCP_ALLOW_EPHEMERAL_DAEMON: '1',
};
mkdirSync(env.TRACE_MCP_DATA_DIR);
const gcHook = join(root, 'gc-hook.cjs');
writeFileSync(gcHook, "process.on('SIGUSR2', () => global.gc());\n");
const daemon = spawn(
  process.execPath,
  [
    '--expose-gc',
    '--require',
    gcHook,
    join(repo, 'dist/cli.js'),
    'serve-http',
    '--port',
    String(port),
  ],
  { cwd: root, env, stdio: 'ignore' },
);
const projects = Array.from({ length: projectCount }, (_, i) => join(root, `project-${i}`));

async function request(method, path, body) {
  const response = await fetch(base + path, {
    method,
    headers: {
      ...(body ? { 'content-type': 'application/json' } : {}),
      ...daemonAuthHeaders(env.TRACE_MCP_DATA_DIR),
    },
    body: body ? JSON.stringify(body) : undefined,
    signal: AbortSignal.timeout(30_000),
  });
  if (!response.ok) throw Error(`${method} ${path}: ${response.status}`);
  return response.json().catch(() => ({}));
}
async function ready(path) {
  for (let i = 0; i < 120; i++) {
    const list = await request('GET', '/api/projects');
    const state = list.projects?.find((x) => x.root === path);
    if (state?.status === 'ready') return;
    if (state?.error) throw Error(state.error);
    await sleep(1000);
  }
  throw Error(`timeout ${path}`);
}
function command(cmd, args) {
  try {
    return execFileSync(cmd, args, { encoding: 'utf8', timeout: 15000 });
  } catch {
    return '';
  }
}
async function sample(phase) {
  await sleep(3000);
  const memory = await request('GET', '/debug/memory');
  const registered = (await request('GET', '/api/projects')).projects ?? [];
  const vm = command('vmmap', ['-summary', String(daemon.pid)]);
  const foot = command('footprint', ['-p', String(daemon.pid)]);
  const ps = command('ps', ['-o', 'rss=,%cpu=', '-p', String(daemon.pid)]).trim();
  const lines = vm
    .split('\n')
    .filter((x) => /App-Specific Tag 16|Malloc Small|mapped file|TOTAL|DefaultMallocZone/.test(x));
  console.log(
    JSON.stringify({
      phase,
      at: new Date().toISOString(),
      pid: daemon.pid,
      process: memory.process,
      project_count: registered.length,
      ps,
      vmmap: lines.slice(-12),
      footprint: foot
        .split('\n')
        .filter((x) => /Physical footprint|Total footprint|phys_footprint/.test(x))
        .slice(-4),
    }),
  );
}
try {
  let connectedToChild = false;
  for (let i = 0; i < 60; i++) {
    try {
      const health = await request('GET', '/health');
      if (health.pid !== daemon.pid) {
        throw Error(
          `Port ${port} belongs to PID ${health.pid}, expected scratch PID ${daemon.pid}`,
        );
      }
      connectedToChild = true;
      break;
    } catch (error) {
      if (error.message?.startsWith(`Port ${port} belongs to PID`)) throw error;
      await sleep(500);
    }
  }
  if (!connectedToChild) throw Error(`Scratch daemon did not start on port ${port}`);
  await sample('baseline');
  for (let cycle = 0; cycle < cycleCount; cycle++) {
    for (const [index, path] of projects.entries()) {
      mkdirSync(path, { recursive: true });
      writeFileSync(
        join(path, 'package.json'),
        JSON.stringify({ name: `tra3300-${index}`, version: '1.0.0' }),
      );
      for (let n = 0; n < fileCount; n++)
        writeFileSync(join(path, `file-${n}.ts`), `export const value${n} = ${cycle + n};\n`);
      await request('POST', '/api/projects', { root: path });
      await ready(path);
    }
    await sample(`cycle-${cycle}-ready`);
    for (const [index, path] of projects.entries()) {
      for (let n = 0; n < fileCount; n++)
        writeFileSync(
          join(path, `file-${n}.ts`),
          `export const value${n} = ${cycle + index + n};\n`,
        );
    }
    await sleep(15000);
    await sample(`cycle-${cycle}-after-watchers`);
    for (const path of projects) {
      const result = await request('DELETE', `/api/projects?project=${encodeURIComponent(path)}`);
      if (result.watcherUnsubscribed === false)
        throw Error(`Watcher did not unsubscribe for ${path}`);
    }
    const registered = (await request('GET', '/api/projects')).projects ?? [];
    if (registered.some((project) => projects.includes(project.root))) {
      throw Error('Scratch registry still contains a deleted project');
    }
    await sample(`cycle-${cycle}-after-delete`);
    await sleep(idleMs);
    await sample(`cycle-${cycle}-after-idle`);
    daemon.kill('SIGUSR2');
    await sample(`cycle-${cycle}-after-gc`);
  }
} finally {
  let currentMulticaDaemonPid = multicaDaemonPid;
  if (process.env.MULTICA_CLI_PATH) {
    try {
      currentMulticaDaemonPid = JSON.parse(
        execFileSync(process.env.MULTICA_CLI_PATH, ['daemon', 'status', '--output', 'json'], {
          encoding: 'utf8',
          timeout: 5_000,
        }),
      ).pid;
    } catch {
      // The preflight PID above still distinguishes our own child.
    }
  }
  if (daemon.pid === multicaDaemonPid || daemon.pid === currentMulticaDaemonPid) {
    throw Error('Refusing to stop Multica daemon');
  }
  daemon.kill('SIGTERM');
  await Promise.race([new Promise((r) => daemon.once('exit', r)), sleep(10000)]);
  if (daemon.exitCode === null) daemon.kill('SIGKILL');
  rmSync(root, { recursive: true, force: true });
}
