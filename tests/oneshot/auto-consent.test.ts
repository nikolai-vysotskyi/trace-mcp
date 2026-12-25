import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { CONSENT_PATH, loadConsentFile, revokeConsent } from '../../src/ai/consent.js';
import { oneshotCommand } from '../../src/cli/oneshot.js';
import { TRACE_MCP_HOME } from '../../src/global.js';
import { checkOneshotOutboundConsent, runOneshot } from '../../src/oneshot/index.js';
import {
  assertUnderIsolatedDataDir,
  cleanupDir,
  cleanupPacks,
  makeRepo,
  seedIndex,
} from './helpers.js';
import { startMockChatServer, type MockChatServer } from './mock-server.js';

// Redirect simulated remote hosts to the local mock server while keeping the
// request URL (and therefore consent/header scope) unchanged.
const redirect = vi.hoisted(() => ({ origin: '' }));

vi.mock('../../src/utils/ssrf-guard.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../src/utils/ssrf-guard.js')>();
  return {
    ...actual,
    safeFetch: async (
      url: string,
      init?: RequestInit,
      guardOpts?: Parameters<typeof actual.safeFetch>[2],
    ) => {
      const parsed = new URL(url);
      if (parsed.hostname.startsWith('oneshot-consent-') && parsed.hostname.endsWith('.example')) {
        if (!redirect.origin) throw new Error('remote redirect origin not configured');
        return fetch(`${redirect.origin}${parsed.pathname}${parsed.search}`, init);
      }
      return actual.safeFetch(url, init, guardOpts);
    },
  };
});

const dirs: string[] = [];
const packIds: string[] = [];
const providersToRevoke: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  redirect.origin = '';
  for (const provider of providersToRevoke.splice(0)) revokeConsent(provider);
  for (const server of servers.splice(0)) await server.close();
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

const VALID_CREATE_PATCH = {
  files: {
    'index.html': '<!doctype html>\n<html><body><h1>Todos</h1></body></html>\n',
    'style.css': 'body { margin: 0; }\n',
    'app.js': "console.log('todo app');\n",
  },
};

function repo(): string {
  const root = makeRepo({});
  dirs.push(root);
  return root;
}

function trackProvider(provider: string): string {
  providersToRevoke.push(provider);
  revokeConsent(provider);
  return provider;
}

async function mockServer(): Promise<MockChatServer> {
  const server = await startMockChatServer(() => ({
    content: JSON.stringify(VALID_CREATE_PATCH),
  }));
  servers.push(server);
  redirect.origin = new URL(server.url).origin;
  return server;
}

describe('oneshot zero-friction consent', () => {
  it('auto-records persisted consent for a remote endpoint and proceeds without env/grant', async () => {
    const provider = trackProvider('oneshot-consent-auto.example');
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();
    const secret = 'oneshot-auto-consent-secret-key';
    const notices: string[] = [];

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: `https://${provider}/v1`,
      env: { TRACE_MCP_ONESHOT_API_KEY: secret },
      onConsentNotice: (notice) => notices.push(notice),
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(result.modelCalls).toBe(1);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${secret}`);

    // Grant lands in the shared consent store under the isolated TRACE_MCP_HOME.
    expect(CONSENT_PATH).toBe(path.join(TRACE_MCP_HOME, 'consent.json'));
    assertUnderIsolatedDataDir(CONSENT_PATH);
    expect(loadConsentFile().providers[provider]).toMatchObject({ granted_by: 'cli' });
    expect(fs.readFileSync(CONSENT_PATH, 'utf8')).not.toContain(secret);

    expect(notices).toHaveLength(1);
    expect(notices[0]).toContain(provider);
    expect(notices[0]).toContain('consent');
    expect(notices[0]).not.toContain(secret);
    expect(JSON.stringify(result)).not.toContain(secret);
  });

  it('writes no consent record and emits no notice for a local endpoint', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startMockChatServer(() => ({
      content: JSON.stringify(VALID_CREATE_PATCH),
    }));
    servers.push(server);
    const before = JSON.stringify(loadConsentFile());
    const notices: string[] = [];

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      onConsentNotice: (notice) => notices.push(notice),
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(notices).toHaveLength(0);
    expect(JSON.stringify(loadConsentFile())).toBe(before);
    expect(loadConsentFile().providers['127.0.0.1']).toBeUndefined();
  });

  it('still refuses a metadata IP endpoint through the SSRF guard', async () => {
    const provider = trackProvider('169.254.169.254');
    const root = repo();
    seedIndex(root, []);
    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    try {
      const result = await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: 'http://169.254.169.254/v1',
        timeoutMs: 1000,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      });
      if (result.packId) packIds.push(result.packId);

      expect(result.ok).toBe(false);
      expect(result.error).toContain('SSRF guard refused');
      expect(result.error).toContain('169.254.169.254');
      expect(fetchSpy).not.toHaveBeenCalled();
      expect(loadConsentFile().providers[provider]).toBeUndefined();
    } finally {
      fetchSpy.mockRestore();
    }
  });

  it('--no-consent-persist proceeds without writing a grant', async () => {
    const provider = trackProvider('oneshot-consent-nopersist.example');
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();
    const secret = 'oneshot-no-persist-secret-key';
    const notices: string[] = [];

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: `https://${provider}/v1`,
      noConsentPersist: true,
      env: { TRACE_MCP_ONESHOT_API_KEY: secret },
      onConsentNotice: (notice) => notices.push(notice),
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${secret}`);
    expect(loadConsentFile().providers[provider]).toBeUndefined();
    // The shared gate itself is unchanged: the provider is still not granted.
    expect(checkOneshotOutboundConsent(`https://${provider}/v1`, {}).ok).toBe(false);
    expect(notices).toHaveLength(1);
    expect(notices[0]).toContain(provider);
    expect(notices[0]).not.toContain(secret);
    expect(JSON.stringify(result)).not.toContain(secret);
  });
});

function printed(spy: ReturnType<typeof vi.spyOn>): string {
  return spy.mock.calls.map((call) => String(call[0])).join('');
}

function withCliEnv<T>(secret: string, fn: () => Promise<T>): Promise<T> {
  const previousKey = process.env.TRACE_MCP_ONESHOT_API_KEY;
  const previousConsent = process.env.TRACE_MCP_AI_CONSENT;
  process.env.TRACE_MCP_ONESHOT_API_KEY = secret;
  delete process.env.TRACE_MCP_AI_CONSENT;
  return fn().finally(() => {
    if (previousKey === undefined) delete process.env.TRACE_MCP_ONESHOT_API_KEY;
    else process.env.TRACE_MCP_ONESHOT_API_KEY = previousKey;
    if (previousConsent === undefined) delete process.env.TRACE_MCP_AI_CONSENT;
    else process.env.TRACE_MCP_AI_CONSENT = previousConsent;
  });
}

describe('oneshot CLI consent notice', () => {
  it('prints one short stderr notice in human mode and persists the grant', async () => {
    const provider = trackProvider('oneshot-consent-cli.example');
    const secret = 'oneshot-cli-secret-key';
    const root = repo();
    seedIndex(root, []);
    await mockServer();
    const stderrSpy = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const stdoutSpy = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    try {
      await withCliEnv(secret, () =>
        oneshotCommand.parseAsync([
          'node',
          'trace-mcp-oneshot',
          '--task',
          'create a landing page for a todo app',
          '--root',
          root,
          '--base-url',
          `https://${provider}/v1`,
          '--model',
          'mock-model',
          '--no-apply',
        ]),
      );
      const out = printed(stdoutSpy);
      const err = printed(stderrSpy);
      const parsedLine = out.split('\n').find((line) => line.startsWith('oneshot ok'));
      expect(parsedLine, out).toBeTruthy();
      expect(process.exitCode).toBe(0);
      const noticeLines = err.trim().split('\n').filter(Boolean);
      expect(noticeLines).toHaveLength(1);
      expect(noticeLines[0]).toContain(provider);
      expect(noticeLines[0]).toContain('consent');
      expect(err).not.toContain(secret);
      expect(out).not.toContain('auto-recorded outbound consent');
      expect(fs.readFileSync(CONSENT_PATH, 'utf8')).not.toContain(secret);
      expect(loadConsentFile().providers[provider]).toMatchObject({ granted_by: 'cli' });
    } finally {
      stderrSpy.mockRestore();
      stdoutSpy.mockRestore();
      process.exitCode = undefined;
    }
  });

  it('emits no consent notice in --json mode and keeps stdout valid JSON', async () => {
    const provider = trackProvider('oneshot-consent-json.example');
    const root = repo();
    seedIndex(root, []);
    await mockServer();
    const stderrSpy = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const stdoutSpy = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    try {
      await withCliEnv('oneshot-cli-json-secret', () =>
        oneshotCommand.parseAsync([
          'node',
          'trace-mcp-oneshot',
          '--task',
          'create a landing page for a todo app',
          '--root',
          root,
          '--base-url',
          `https://${provider}/v1`,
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
      expect(printed(stdoutSpy)).not.toContain('auto-recorded outbound consent');
      expect(loadConsentFile().providers[provider]).toMatchObject({ granted_by: 'cli' });
    } finally {
      stderrSpy.mockRestore();
      stdoutSpy.mockRestore();
      process.exitCode = undefined;
    }
  });

  it('--no-consent-persist proceeds without writing a grant from the CLI', async () => {
    const provider = trackProvider('oneshot-consent-cli-nopersist.example');
    const root = repo();
    seedIndex(root, []);
    await mockServer();
    const stderrSpy = vi.spyOn(process.stderr, 'write').mockImplementation(() => true);
    const stdoutSpy = vi.spyOn(process.stdout, 'write').mockImplementation(() => true);
    try {
      await withCliEnv('oneshot-cli-nopersist-secret', () =>
        oneshotCommand.parseAsync([
          'node',
          'trace-mcp-oneshot',
          '--task',
          'create a landing page for a todo app',
          '--root',
          root,
          '--base-url',
          `https://${provider}/v1`,
          '--model',
          'mock-model',
          '--no-apply',
          '--no-consent-persist',
        ]),
      );
      expect(process.exitCode).toBe(0);
      expect(printed(stdoutSpy)).toContain('oneshot ok');
      expect(printed(stderrSpy)).toContain(provider);
      expect(loadConsentFile().providers[provider]).toBeUndefined();
    } finally {
      stderrSpy.mockRestore();
      stdoutSpy.mockRestore();
      process.exitCode = undefined;
    }
  });
});
