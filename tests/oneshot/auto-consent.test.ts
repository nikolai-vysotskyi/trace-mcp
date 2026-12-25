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

// Redirect simulated remote hosts to the local mock server while maintaining
// the request URL (and therefore consent/header scope) unchanged.
const redirect = vi.hoisted(() => ({ origin: '' }));
const mockGuard = vi.hoisted(() => ({
  blockedHosts: new Set<string>(),
  dnsFailureHosts: new Set<string>(),
}));

vi.mock('../../src/utils/ssrf-guard.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../src/utils/ssrf-guard.js')>();
  return {
    ...actual,
    checkOutboundUrl: async (
      url: string,
      guardOpts?: Parameters<typeof actual.checkOutboundUrl>[1],
    ) => {
      try {
        const host = new URL(url).hostname;
        if (mockGuard.dnsFailureHosts.has(host)) {
          return {
            ok: false,
            reason: `DNS lookup failed for ${host}: getaddrinfo ENOTFOUND ${host}`,
          };
        }
        if (mockGuard.blockedHosts.has(host)) {
          return {
            ok: false,
            reason: `Host ${host} resolves to private IPv4 169.254.169.254`,
          };
        }
        if (host.startsWith('oneshot-consent-') && host.endsWith('.example')) {
          return { ok: true, resolvedIp: '93.184.216.34' };
        }
      } catch {
        /* fall through to the real guard */
      }
      return actual.checkOutboundUrl(url, guardOpts);
    },
  };
});

vi.mock('../../src/oneshot/transport.js', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../src/oneshot/transport.js')>();
  return {
    ...actual,
    httpPost: async (req: Parameters<typeof actual.httpPost>[0]) => {
      const parsed = new URL(req.url);
      if (parsed.hostname.startsWith('oneshot-consent-') && parsed.hostname.endsWith('.example')) {
        if (!redirect.origin) throw new Error('remote redirect origin not configured');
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
const providersToRevoke: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  redirect.origin = '';
  mockGuard.blockedHosts.clear();
  mockGuard.dnsFailureHosts.clear();
  for (const provider of providersToRevoke.splice(0)) revokeConsent(provider);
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

  it('writes no consent grant or notice when project/pack validation fails before the model call', async () => {
    // Unindexed project fails before getTaskPack/model call.
    const unindexed = trackProvider('oneshot-consent-unindexed.example');
    const unindexedRoot = repo({ 'app.js': 'console.log(1);\n' });
    const server = await mockServer();
    const before = JSON.stringify(loadConsentFile());
    const notices: string[] = [];

    const unindexedResult = await runOneshot({
      task: 'create a landing page for a todo app',
      root: unindexedRoot,
      model: 'mock-model',
      baseUrl: `https://${unindexed}/v1`,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      onConsentNotice: (notice) => notices.push(notice),
    });

    expect(unindexedResult.ok).toBe(false);
    expect(unindexedResult.error).toContain('not indexed');
    expect(unindexedResult.modelCalls).toBe(0);
    expect(server.requests).toHaveLength(0);
    expect(notices).toHaveLength(0);
    expect(loadConsentFile().providers[unindexed]).toBeUndefined();
    expect(JSON.stringify(loadConsentFile())).toBe(before);

    // Indexed project with an invalid pack file entry also fails locally.
    const badPack = trackProvider('oneshot-consent-badpack.example');
    const indexedRoot = repo();
    seedIndex(indexedRoot, []);
    const packNotices: string[] = [];
    const packResult = await runOneshot({
      task: 'create a landing page for a todo app',
      root: indexedRoot,
      files: ['../outside.js'],
      model: 'mock-model',
      baseUrl: `https://${badPack}/v1`,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      onConsentNotice: (notice) => packNotices.push(notice),
    });

    expect(packResult.ok).toBe(false);
    expect(packResult.error).toContain('invalid files entry');
    expect(packResult.modelCalls).toBe(0);
    expect(server.requests).toHaveLength(0);
    expect(packNotices).toHaveLength(0);
    expect(loadConsentFile().providers[badPack]).toBeUndefined();
    expect(JSON.stringify(loadConsentFile())).toBe(before);
  });

  it('still refuses a metadata IP endpoint through the SSRF guard with explicit consent', async () => {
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
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key', TRACE_MCP_AI_CONSENT: '1' },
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

  it('does not persist consent or fetch for a metadata IP without explicit consent', async () => {
    const provider = trackProvider('169.254.169.254');
    const root = repo();
    seedIndex(root, []);
    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    const before = JSON.stringify(loadConsentFile());
    const notices: string[] = [];
    try {
      const result = await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: 'http://169.254.169.254/v1',
        timeoutMs: 1000,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
        onConsentNotice: (notice) => notices.push(notice),
      });
      if (result.packId) packIds.push(result.packId);

      expect(result.ok).toBe(false);
      expect(result.error).toContain('requires consent');
      expect(result.error).toContain('169.254.169.254');
      expect(result.modelCalls).toBe(1);
      expect(fetchSpy).not.toHaveBeenCalled();
      expect(notices).toHaveLength(0);
      expect(loadConsentFile().providers[provider]).toBeUndefined();
      expect(JSON.stringify(loadConsentFile())).toBe(before);
    } finally {
      fetchSpy.mockRestore();
    }
  });

  it('does not persist consent when a hostname resolves to a blocked private address', async () => {
    const provider = trackProvider('oneshot-consent-private.example');
    mockGuard.blockedHosts.add(provider);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();
    const before = JSON.stringify(loadConsentFile());
    const notices: string[] = [];

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: `https://${provider}/v1`,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      onConsentNotice: (notice) => notices.push(notice),
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.error).toContain('requires consent');
    expect(server.requests).toHaveLength(0);
    expect(notices).toHaveLength(0);
    expect(loadConsentFile().providers[provider]).toBeUndefined();
    expect(JSON.stringify(loadConsentFile())).toBe(before);
  });

  it('fails closed without persisting consent when DNS lookup fails transiently', async () => {
    const provider = trackProvider('oneshot-consent-dns-fail.example');
    mockGuard.dnsFailureHosts.add(provider);
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer();
    const before = JSON.stringify(loadConsentFile());
    const notices: string[] = [];

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: `https://${provider}/v1`,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      onConsentNotice: (notice) => notices.push(notice),
    });
    if (result.packId) packIds.push(result.packId);

    // Deliberate conservative behavior: a transient DNS failure is treated
    // like a blocked address (no grant / no notice) and the shared consent
    // gate returns its consent instruction before any HTTP.
    expect(result.ok).toBe(false);
    expect(result.error).toContain('requires consent');
    expect(result.error).toContain(provider);
    expect(result.modelCalls).toBe(1);
    expect(server.requests).toHaveLength(0);
    expect(notices).toHaveLength(0);
    expect(loadConsentFile().providers[provider]).toBeUndefined();
    expect(JSON.stringify(loadConsentFile())).toBe(before);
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
