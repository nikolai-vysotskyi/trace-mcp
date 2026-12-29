import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { afterEach, describe, expect, it } from 'vitest';
import { TASK_PACKS_DIR, VERIFY_LOGS_DIR } from '../../src/tools/verification/pack-store.js';
import { sseData, sseDelta, startMockChatServer, type MockChatServer } from './mock-server.js';
import { cleanupDir, cleanupPacks, makeRepo, seedIndex } from './helpers.js';

const REPO_ROOT = path.resolve(__dirname, '../..');
const CLI_SRC = path.join(REPO_ROOT, 'src', 'cli.ts');

const dirs: string[] = [];
const packIds: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  for (const server of servers.splice(0)) await server.close();
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

interface CliRun {
  status: number | null;
  stdout: string;
  stderr: string;
}

function cleanEnv(extra: Record<string, string>): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = { ...process.env };
  delete env.TRACE_MCP_ONESHOT_API_KEY;
  delete env.OPENCODE_API_KEY;
  delete env.TRACE_MCP_ONESHOT_MODEL;
  delete env.TRACE_MCP_ONESHOT_BASE_URL;
  delete env.TRACE_MCP_ONESHOT_TIMEOUT_MS;
  delete env.TRACE_MCP_ONESHOT_SESSION_ID;
  delete env.TRACE_MCP_ONESHOT_HEARTBEAT_MS;
  delete env.TRACE_MCP_AI_CONSENT;
  return {
    ...env,
    TRACE_MCP_NO_DAEMON: '1',
    TRACE_MCP_TELEMETRY: 'off',
    NODE_OPTIONS: '',
    ...extra,
  };
}

function runCli(args: string[], env: NodeJS.ProcessEnv): Promise<CliRun> {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, ['--import', 'tsx', CLI_SRC, ...args], {
      cwd: REPO_ROOT,
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk: string) => {
      stdout += chunk;
    });
    child.stderr.on('data', (chunk: string) => {
      stderr += chunk;
    });
    child.on('error', reject);
    child.on('close', (status) => resolve({ status, stdout, stderr }));
  });
}

const VALID_CREATE_PATCH = {
  files: {
    'index.html':
      '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Todos</title></head><body><main><h1>Todos</h1><p>Keep track of the tasks you need to get done today.</p><button type="button" aria-label="Add a task">Add</button></main><script src="app.js"></script></body></html>\n',
    'style.css': 'body { margin: 0; }\n',
    'app.js': "console.log('todo app');\n",
  },
};

function repo(files: Record<string, string> = {}): string {
  const root = makeRepo(files);
  dirs.push(root);
  return root;
}

describe('trace-mcp oneshot CLI', () => {
  it('emits JSON, exits 0 with --no-apply, and stores pack/logs under TRACE_MCP_DATA_DIR', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startMockChatServer(() => ({
      content: JSON.stringify(VALID_CREATE_PATCH),
      usage: { prompt_tokens: 4, completion_tokens: 6, total_tokens: 10 },
    }));
    servers.push(server);

    const run = await runCli(
      [
        'oneshot',
        '--task',
        'create a landing page for a todo app',
        '--root',
        root,
        '--base-url',
        server.url,
        '--model',
        'mock-model',
        '--no-apply',
        '--json',
      ],
      cleanEnv({
        TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string,
        TRACE_MCP_ONESHOT_API_KEY: 'cli-test-key',
      }),
    );

    expect(run.status, `stderr: ${run.stderr}`).toBe(0);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
    expect(parsed).toMatchObject({
      ok: true,
      modelCalls: 1,
      attempts: 1,
      tokens: { prompt: 4, completion: 6, reasoning: 0, total: 10 },
      verify: { ok: true, applied: false, next: 'apply' },
    });
    const dataDir = path.resolve(process.env.TRACE_MCP_DATA_DIR as string);
    const packPath = parsed.packPath as string;
    expect(packPath.startsWith(TASK_PACKS_DIR)).toBe(true);
    expect(TASK_PACKS_DIR.startsWith(dataDir)).toBe(true);
    expect(VERIFY_LOGS_DIR.startsWith(dataDir)).toBe(true);
    expect(fs.existsSync(packPath)).toBe(true);
    for (const rel of Object.keys(VALID_CREATE_PATCH.files)) {
      expect(fs.existsSync(path.join(root, rel))).toBe(false);
    }
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers.authorization).toBe('Bearer cli-test-key');
    // Greenfield create+HTML default effort is high.
    expect(server.requests[0]?.body.reasoning_effort).toBe('high');
  }, 30_000);

  it('exits non-zero when attempts are exhausted and leaves the project unchanged', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startMockChatServer(() => ({
      content: JSON.stringify({
        files: { ...VALID_CREATE_PATCH.files, 'app.js': 'const broken = ;\n' },
      }),
    }));
    servers.push(server);

    const run = await runCli(
      [
        'oneshot',
        '--task',
        'create a landing page for a todo app',
        '--root',
        root,
        '--base-url',
        server.url,
        '--model',
        'mock-model',
        '--max-attempts',
        '1',
        '--json',
      ],
      cleanEnv({
        TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string,
        TRACE_MCP_ONESHOT_API_KEY: 'cli-test-key',
      }),
    );

    expect(run.status).toBe(1);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
    expect(parsed).toMatchObject({
      ok: false,
      modelCalls: 1,
      attempts: 1,
      verify: { ok: false, applied: false, next: 'exhausted' },
    });
    expect(server.requests).toHaveLength(1);
    for (const rel of Object.keys(VALID_CREATE_PATCH.files)) {
      expect(fs.existsSync(path.join(root, rel))).toBe(false);
    }
  }, 30_000);

  it('fails before any model call when the key env var is missing', async () => {
    const root = repo();
    const run = await runCli(
      [
        'oneshot',
        '--task',
        'create a landing page',
        '--root',
        root,
        '--api-key-env',
        'MISSING_ONESHOT_KEY',
        '--json',
      ],
      cleanEnv({ TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string }),
    );

    expect(run.status).toBe(1);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    expect(parsed).toMatchObject({ ok: false, modelCalls: 0, attempts: 0 });
    expect(String(parsed.error)).toContain('MISSING_ONESHOT_KEY');
  }, 30_000);

  it('documents the zero-config consent and auto-key flags in --help', async () => {
    const run = await runCli(['oneshot', '--help'], cleanEnv({}));
    expect(run.status).toBe(0);
    expect(run.stdout).toContain('--no-consent-persist');
    expect(run.stdout).toContain('--no-auto-key');
    expect(run.stdout).toContain('--no-stream');
    expect(run.stdout).toContain('--split-files');
    expect(run.stdout).toContain('--no-split-fallback');
    expect(run.stdout).toContain('--file-concurrency');
    expect(run.stdout).toContain('low | medium | high | max');
    expect(run.stdout).toContain('create+HTML');
  }, 30_000);

  it('rejects an invalid --file-concurrency before any model call', async () => {
    const run = await runCli(
      ['oneshot', '--task', 'create a landing page', '--file-concurrency', 'two', '--json'],
      cleanEnv({}),
    );
    expect(run.status).toBe(1);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    expect(parsed).toMatchObject({ ok: false, modelCalls: 0, attempts: 0 });
    expect(String(parsed.error)).toContain('Invalid --file-concurrency');
  }, 30_000);

  it('runs --split-files (contract + parallel files) and emits one JSON result', async () => {
    const root = repo();
    seedIndex(root, []);
    const plan = {
      files: [
        { path: 'index.html', role: 'markup', maxChars: 4000 },
        { path: 'style.css', role: 'styles', maxChars: 2000 },
        { path: 'app.js', role: 'behaviour', maxChars: 2000 },
      ],
      contract: 'Shared contract: main#app, button labelled Add, script app.js.',
    };
    const server = await startMockChatServer((request) => {
      const messages = (request.body.messages ?? []) as Array<{
        role: string;
        content: string;
      }>;
      const system = messages.find((m) => m.role === 'system')?.content ?? '';
      const user = messages.find((m) => m.role === 'user')?.content ?? '';
      if (system.includes('Plan a small multi-file implementation')) {
        return { content: JSON.stringify(plan) };
      }
      const file = /Your file: ([^\n]+)\n/.exec(user)?.[1] ?? '';
      const content = (VALID_CREATE_PATCH.files as Record<string, string>)[file] ?? '';
      return { content: JSON.stringify({ files: { [file]: content }, edits: [] }) };
    });
    servers.push(server);

    const run = await runCli(
      [
        'oneshot',
        '--task',
        'create a landing page for a todo app',
        '--root',
        root,
        '--base-url',
        server.url,
        '--model',
        'mock-model',
        '--split-files',
        '--file-concurrency',
        '2',
        '--no-apply',
        '--json',
      ],
      cleanEnv({
        TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string,
        TRACE_MCP_ONESHOT_API_KEY: 'cli-test-key',
      }),
    );

    expect(run.status, `stderr: ${run.stderr}`).toBe(0);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
    expect(parsed).toMatchObject({
      ok: true,
      modelCalls: 4,
      attempts: 1,
      split: { mode: 'initial', files: ['app.js', 'index.html', 'style.css'] },
    });
    expect(server.requests).toHaveLength(4);
  }, 30_000);

  it('rejects an invalid --effort before any model call', async () => {
    const run = await runCli(
      ['oneshot', '--task', 'create a landing page', '--effort', 'turbo', '--json'],
      cleanEnv({}),
    );
    expect(run.status).toBe(1);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    expect(parsed).toMatchObject({ ok: false, modelCalls: 0, attempts: 0 });
    expect(String(parsed.error)).toContain('Invalid --effort "turbo"');
    expect(String(parsed.error)).toContain('expected low, medium, high, or max');
  }, 30_000);

  it('accepts --effort medium and sends it as reasoning_effort', async () => {
    const source = 'const answer = 41;\n';
    const root = repo({
      'app.js': source,
      '.trace-mcp.json': JSON.stringify({
        verify: { checks: [{ name: 'project-check', command: 'node app.js' }] },
      }),
    });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await startMockChatServer(() => ({
      content: JSON.stringify({
        edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
      }),
      usage: { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5 },
    }));
    servers.push(server);

    const run = await runCli(
      [
        'oneshot',
        '--task',
        'fix the bug in app.js',
        '--root',
        root,
        '--base-url',
        server.url,
        '--model',
        'mock-model',
        '--effort',
        'medium',
        '--no-apply',
        '--json',
      ],
      cleanEnv({
        TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string,
        TRACE_MCP_ONESHOT_API_KEY: 'cli-test-key',
      }),
    );

    expect(run.status, `stderr: ${run.stderr}`).toBe(0);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
    expect(parsed).toMatchObject({ ok: true });
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.body.reasoning_effort).toBe('medium');
  }, 30_000);

  it.each([
    { args: [] as string[], streamed: true },
    { args: ['--no-stream'], streamed: false },
  ])(
    'keeps --json stdout clean while heartbeats go to stderr $args',
    async ({ args, streamed }) => {
      const source = 'const port = 3000;\n';
      const root = repo({ 'app.js': source });
      seedIndex(root, [{ path: 'app.js', content: source }]);
      const usage = { prompt_tokens: 3, completion_tokens: 2, total_tokens: 5 };
      const server = await startMockChatServer(() =>
        streamed
          ? {
              delayMs: 200,
              sseGapMs: 200,
              sse: [
                sseDelta({ reasoning_content: 'hmm' }),
                sseDelta({ content: 'port 3000' }, 'stop'),
                sseData({ choices: [], usage }) + sseData('[DONE]'),
              ],
            }
          : { delayMs: 200, content: 'port 3000', usage },
      );
      servers.push(server);

      const run = await runCli(
        ['oneshot', '--mode', 'answer', '--task', 'what port does app.js use?', '--root', root]
          .concat(['--base-url', server.url, '--model', 'mock-model', '--json'])
          .concat(args),
        cleanEnv({
          TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string,
          TRACE_MCP_ONESHOT_API_KEY: 'cli-test-key',
          TRACE_MCP_ONESHOT_HEARTBEAT_MS: '50',
        }),
      );

      expect(run.status, `stderr: ${run.stderr}`).toBe(0);
      const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
      if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
      expect(parsed).toMatchObject({ ok: true, answer: 'port 3000', tokens: { total: 5 } });
      expect(run.stderr).toContain('oneshot: waiting 0s...');
      if (streamed) expect(run.stderr).toMatch(/receiving 0s: \d+ bytes, reasoning 3 chars/);
      expect(server.requests[0]?.body.stream).toBe(streamed ? true : undefined);
    },
    30_000,
  );

  it('--mode answer returns one plain-text answer from the pack with no verify or file writes', async () => {
    const source = 'const port = 3000;\n';
    const root = repo({ 'app.js': source });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const answer = '# Answer\n\nThe app listens on port **3000**.';
    const server = await startMockChatServer(() => ({
      content: answer,
      usage: {
        prompt_tokens: 7,
        completion_tokens: 5,
        total_tokens: 12,
        completion_tokens_details: { reasoning_tokens: 2 },
      },
    }));
    servers.push(server);

    const run = await runCli(
      [
        'oneshot',
        '--mode',
        'answer',
        '--task',
        'what port does app.js use?',
        '--root',
        root,
        '--base-url',
        server.url,
        '--model',
        'mock-model',
        '--json',
      ],
      cleanEnv({
        TRACE_MCP_DATA_DIR: process.env.TRACE_MCP_DATA_DIR as string,
        TRACE_MCP_ONESHOT_API_KEY: 'cli-test-key',
      }),
    );

    expect(run.status, `stderr: ${run.stderr}`).toBe(0);
    const parsed = JSON.parse(run.stdout) as Record<string, unknown>;
    if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
    expect(parsed).toMatchObject({
      ok: true,
      answer,
      modelCalls: 1,
      attempts: 0,
      tokens: { prompt: 7, completion: 5, reasoning: 2, total: 12 },
    });
    expect(typeof parsed.packId).toBe('string');
    expect(typeof parsed.packPath).toBe('string');
    expect(typeof parsed.wallMs).toBe('number');
    expect('verify' in parsed).toBe(false);
    expect(fs.existsSync(parsed.packPath as string)).toBe(true);

    // One [system, user] call with the answer prompt; the project is untouched.
    expect(server.requests).toHaveLength(1);
    const request = server.requests[0]!;
    expect(request.body.reasoning_effort).toBe('low');
    expect('tools' in request.body).toBe(false);
    const messages = request.body.messages as Array<{ role: string; content: string }>;
    expect(messages.map((m) => m.role)).toEqual(['system', 'user']);
    expect(messages[0]!.content).toContain('ONLY the provided task pack');
    expect(messages[0]!.content).toContain('no JSON');
    expect(messages[1]!.content).toContain('what port does app.js use?');
    expect(messages[1]!.content).toContain(source.trim());
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(source);
  }, 30_000);
});
