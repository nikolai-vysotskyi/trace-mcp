import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import Database from 'better-sqlite3';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { oneshotCommand } from '../../src/cli/oneshot.js';
import { discoverOpencodeApiKey, runOneshot } from '../../src/oneshot/index.js';
import { cleanupDir, cleanupPacks, makeRepo, seedIndex } from './helpers.js';
import { startMockChatServer, type MockChatServer } from './mock-server.js';

// Redirect simulated opencode.ai requests to the local mock server while
// keeping the request URL (and therefore discovery scope) unchanged.
const redirect = vi.hoisted(() => ({ origin: '' }));

vi.mock('../../src/oneshot/transport.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../src/oneshot/transport.js')>();
  return {
    ...actual,
    httpPost: async (req: Parameters<typeof actual.httpPost>[0]) => {
      const parsed = new URL(req.url);
      if (parsed.hostname === 'opencode.ai' || parsed.hostname.endsWith('.opencode.ai')) {
        if (!redirect.origin) throw new Error('opencode redirect origin not configured');
        return actual.httpPost({
          ...req,
          url: `${redirect.origin}${parsed.pathname}${parsed.search}`,
          guard: { ...(req.guard ?? {}), allowPrivateNetworks: true },
        });
      }
      return actual.httpPost(req);
    },
  };
});

const dirs: string[] = [];
const packIds: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  redirect.origin = '';
  for (const server of servers.splice(0)) await server.close();
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

const VALID_CREATE_PATCH = {
  files: {
    'index.html':
      '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Todos</title></head><body><main><h1>Todos</h1><p>Keep track of the tasks you need to get done today.</p><button type="button" aria-label="Add a task">Add</button></main><script src="app.js"></script></body></html>\n',
    'style.css': 'body { margin: 0; }\n',
    'app.js': "console.log('todo app');\n",
  },
};

function repo(): string {
  const root = makeRepo({});
  dirs.push(root);
  return root;
}

function tempHome(): { home: string; xdg: string } {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-oneshot-creds-'));
  dirs.push(home);
  return { home, xdg: path.join(home, 'xdg') };
}

function envFor(home: string, xdg: string): NodeJS.ProcessEnv {
  // Explicit TRACE_MCP_AI_CONSENT isolates credential discovery from the
  // auto-consent path exercised in auto-consent.test.ts.
  return { TRACE_MCP_AI_CONSENT: '1', HOME: home, USERPROFILE: home, XDG_DATA_HOME: xdg };
}

function xdgDbPath(xdg: string): string {
  return path.join(xdg, 'opencode', 'opencode.db');
}

function homeDbPath(home: string, variant: 'default' | 'v2' = 'default'): string {
  const folder = variant === 'v2' ? 'opencode-v2-home' : 'opencode';
  return path.join(home, '.local', 'share', folder, 'opencode', 'opencode.db');
}

interface CredentialRow {
  integration_id?: string;
  active?: number;
  value: string;
}

function writeCredentialDb(dbPath: string, rows: CredentialRow[]): void {
  fs.mkdirSync(path.dirname(dbPath), { recursive: true });
  const db = new Database(dbPath);
  try {
    db.exec(`CREATE TABLE credential (
      id INTEGER PRIMARY KEY AUTOINCREMENT,
      integration_id TEXT NOT NULL,
      active INTEGER NOT NULL,
      value TEXT
    )`);
    const insert = db.prepare(
      'INSERT INTO credential (integration_id, active, value) VALUES (?, ?, ?)',
    );
    for (const row of rows) {
      insert.run(row.integration_id ?? 'opencode', row.active ?? 1, row.value);
    }
  } finally {
    db.close();
  }
}

async function mockServer(): Promise<MockChatServer> {
  const server = await startMockChatServer(() => ({
    content: JSON.stringify(VALID_CREATE_PATCH),
  }));
  servers.push(server);
  redirect.origin = new URL(server.url).origin;
  return server;
}

describe('oneshot OpenCode credential discovery', () => {
  it('uses the active oauth access token as the Bearer token', async () => {
    const { home, xdg } = tempHome();
    const token = 'opencode-oauth-access-token';
    writeCredentialDb(xdgDbPath(xdg), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'oauth', access: token }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://opencode.ai/inference/go/openai/v1',
      env: envFor(home, xdg),
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${token}`);
    expect(JSON.stringify(result)).not.toContain(token);
  });

  it('uses an active API-key credential and falls back to the v2 home DB path', async () => {
    const { home, xdg } = tempHome();
    const token = 'opencode-api-key-token';
    writeCredentialDb(homeDbPath(home, 'v2'), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'key', key: token }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://api.opencode.ai/v1',
      env: envFor(home, xdg),
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${token}`);
    expect(JSON.stringify(result)).not.toContain(token);
  });

  it('falls through to the clear missing-key error when the DB is missing, empty, or inactive', async () => {
    const cases: Array<(home: string, xdg: string) => void> = [
      () => {},
      (_home, xdg) => {
        fs.mkdirSync(path.dirname(xdgDbPath(xdg)), { recursive: true });
        fs.writeFileSync(xdgDbPath(xdg), '');
      },
      (home, xdg) => {
        writeCredentialDb(xdgDbPath(xdg), [
          {
            integration_id: 'opencode',
            active: 0,
            value: JSON.stringify({ type: 'key', key: 'inactive-token' }),
          },
          {
            integration_id: 'other',
            active: 1,
            value: JSON.stringify({ type: 'key', key: 'other-integration-token' }),
          },
        ]);
      },
      (home) => {
        fs.mkdirSync(path.dirname(homeDbPath(home)), { recursive: true });
        fs.writeFileSync(homeDbPath(home), 'not a sqlite database');
      },
    ];

    for (const setup of cases) {
      const { home, xdg } = tempHome();
      setup(home, xdg);
      const root = repo();
      seedIndex(root, []);
      const server = await mockServer();

      const result = await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: 'https://opencode.ai/inference/go/openai/v1',
        env: envFor(home, xdg),
      });
      if (result.packId) packIds.push(result.packId);

      expect(result.ok).toBe(false);
      expect(result.modelCalls).toBe(0);
      expect(result.attempts).toBe(0);
      expect(result.error).toContain('Missing API key');
      expect(result.error).toContain('TRACE_MCP_ONESHOT_API_KEY');
      expect(result.error).toContain('OPENCODE_API_KEY');
      expect(server.requests).toHaveLength(0);
    }
  });

  it('never reads the credential DB for non-opencode hosts', async () => {
    const { home, xdg } = tempHome();
    const token = 'must-not-be-read';
    writeCredentialDb(xdgDbPath(xdg), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'key', key: token }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    const server = await startMockChatServer(() => ({
      content: JSON.stringify(VALID_CREATE_PATCH),
    }));
    servers.push(server);

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: envFor(home, xdg),
    });

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(result.error).toContain('Missing API key');
    expect(server.requests).toHaveLength(0);
  });

  it('--no-auto-key skips local credential discovery', async () => {
    const { home, xdg } = tempHome();
    writeCredentialDb(xdgDbPath(xdg), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'key', key: 'skipped-token' }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://opencode.ai/inference/go/openai/v1',
      noAutoKey: true,
      env: envFor(home, xdg),
    });

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(result.error).toContain('Missing API key');
    expect(server.requests).toHaveLength(0);
  });

  it('prefers explicit env keys and --api-key-env over the local DB', async () => {
    const { home, xdg } = tempHome();
    writeCredentialDb(xdgDbPath(xdg), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'key', key: 'db-token' }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();

    const fromEnv = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://opencode.ai/inference/go/openai/v1',
      noApply: true,
      env: { ...envFor(home, xdg), TRACE_MCP_ONESHOT_API_KEY: 'env-key-token' },
    });
    if (fromEnv.packId) packIds.push(fromEnv.packId);
    expect(fromEnv.ok, fromEnv.error).toBe(true);
    expect(server.requests[0]?.headers.authorization).toBe('Bearer env-key-token');

    const fromCustomEnv = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://opencode.ai/inference/go/openai/v1',
      noApply: true,
      apiKeyEnv: 'CUSTOM_ONESHOT_KEY',
      env: { ...envFor(home, xdg), CUSTOM_ONESHOT_KEY: 'custom-env-token' },
    });
    if (fromCustomEnv.packId) packIds.push(fromCustomEnv.packId);
    expect(fromCustomEnv.ok, fromCustomEnv.error).toBe(true);
    expect(server.requests[1]?.headers.authorization).toBe('Bearer custom-env-token');

    expect(discoverOpencodeApiKey(envFor(home, xdg))).toBe('db-token');
    expect(JSON.stringify(fromEnv)).not.toContain('env-key-token');
    expect(JSON.stringify(fromCustomEnv)).not.toContain('custom-env-token');
  });
});

function printed(spy: ReturnType<typeof vi.spyOn>): string {
  return spy.mock.calls.map((call) => String(call[0])).join('');
}

function withProcessEnv<T>(
  overrides: Record<string, string | undefined>,
  fn: () => Promise<T>,
): Promise<T> {
  const previous: Record<string, string | undefined> = {};
  for (const [key, value] of Object.entries(overrides)) {
    previous[key] = process.env[key];
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  return fn().finally(() => {
    for (const [key, value] of Object.entries(previous)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  });
}

describe('oneshot CLI OpenCode key discovery', () => {
  it('discovers the local credential for the default opencode.ai endpoint', async () => {
    const { home, xdg } = tempHome();
    const token = 'cli-discovered-token';
    writeCredentialDb(xdgDbPath(xdg), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'key', key: token }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();
    const stderrSpy = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const stdoutSpy = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    try {
      await withProcessEnv(
        {
          HOME: home,
          USERPROFILE: home,
          XDG_DATA_HOME: xdg,
          // Bypass auto-consent (and its DNS-aware guard check) so this CLI
          // test never performs a real lookup for opencode.ai.
          TRACE_MCP_AI_CONSENT: '1',
          TRACE_MCP_ONESHOT_API_KEY: undefined,
          OPENCODE_API_KEY: undefined,
        },
        () =>
          oneshotCommand.parseAsync([
            'node',
            'trace-mcp-oneshot',
            '--task',
            'create a landing page for a todo app',
            '--root',
            root,
            '--base-url',
            'https://opencode.ai/inference/go/openai/v1',
            '--model',
            'mock-model',
            '--no-apply',
            '--json',
          ]),
      );
      const parsed = JSON.parse(printed(stdoutSpy)) as Record<string, unknown>;
      if (typeof parsed.packId === 'string') packIds.push(parsed.packId);
      expect(parsed).toMatchObject({ ok: true, modelCalls: 1, attempts: 1 });
      expect(process.exitCode).toBe(0);
      expect(printed(stderrSpy)).toBe('');
      expect(server.requests).toHaveLength(1);
      expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${token}`);
      expect(printed(stdoutSpy)).not.toContain(token);
    } finally {
      stderrSpy.mockRestore();
      stdoutSpy.mockRestore();
      process.exitCode = undefined;
    }
  }, 30_000);

  it('--no-auto-key skips discovery from the CLI', async () => {
    const { home, xdg } = tempHome();
    writeCredentialDb(xdgDbPath(xdg), [
      {
        integration_id: 'opencode',
        active: 1,
        value: JSON.stringify({ type: 'key', key: 'cli-skipped-token' }),
      },
    ]);
    const root = repo();
    seedIndex(root, []);
    // No mock server origin configured: if discovery were read, the mocked
    // httpPost transport for opencode.ai would throw before any real network call.
    redirect.origin = '';
    const stderrSpy = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const stdoutSpy = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    try {
      await withProcessEnv(
        {
          HOME: home,
          USERPROFILE: home,
          XDG_DATA_HOME: xdg,
          TRACE_MCP_ONESHOT_API_KEY: undefined,
          OPENCODE_API_KEY: undefined,
        },
        () =>
          oneshotCommand.parseAsync([
            'node',
            'trace-mcp-oneshot',
            '--task',
            'create a landing page for a todo app',
            '--root',
            root,
            '--base-url',
            'https://opencode.ai/inference/go/openai/v1',
            '--model',
            'mock-model',
            '--no-apply',
            '--no-auto-key',
            '--json',
          ]),
      );
      const parsed = JSON.parse(printed(stdoutSpy)) as Record<string, unknown>;
      expect(parsed).toMatchObject({ ok: false, modelCalls: 0, attempts: 0 });
      expect(String(parsed.error)).toContain('Missing API key');
      expect(process.exitCode).toBe(1);
    } finally {
      stderrSpy.mockRestore();
      stdoutSpy.mockRestore();
      process.exitCode = undefined;
    }
  }, 30_000);
});
