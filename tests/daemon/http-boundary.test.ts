import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  AI_API_KEY_PLACEHOLDER,
  findForbiddenSettingsChanges,
  redactSettingsSecrets,
  stripRedactedSettingsSecrets,
} from '../../src/config.js';
import {
  DAEMON_TOKEN_FILENAME,
  daemonAuthHeaders,
  daemonTokenPath,
  ensureDaemonToken,
  readDaemonToken,
} from '../../src/daemon/daemon-token.js';
import {
  APP_RENDERER_ORIGIN,
  buildMcpAllowedHosts,
  evaluateHttpBoundary,
  evaluatePreflight,
  extractRequestToken,
  isAllowedOrigin,
  isLoopbackHostHeader,
} from '../../src/daemon/http-boundary.js';

const TOKEN = 'test-token-0123456789abcdefghijklmnopqrstuvwxyz';

function boundaryRequest(
  method: string,
  requestPath: string,
  headers: Record<string, string | string[] | undefined>,
) {
  return { method, path: requestPath, headers };
}

const tmpDirs: string[] = [];
function makeTmpDir(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-daemon-token-test-'));
  tmpDirs.push(dir);
  return dir;
}

afterEach(() => {
  while (tmpDirs.length > 0) {
    fs.rmSync(tmpDirs.pop()!, { recursive: true, force: true });
  }
});

describe('buildMcpAllowedHosts', () => {
  it('includes the actual bind host and port plus the loopback aliases', () => {
    const defaultHosts = buildMcpAllowedHosts('127.0.0.1', 3741);
    for (const host of [
      '127.0.0.1:3741',
      '127.0.0.1',
      'localhost:3741',
      'localhost',
      '[::1]:3741',
      '[::1]',
      '[::ffff:127.0.0.1]:3741',
    ]) {
      expect(defaultHosts, host).toContain(host);
    }

    // A non-default loopback bind must be accepted by the SDK too.
    const altV4 = buildMcpAllowedHosts('127.0.0.2', 4000);
    expect(altV4).toContain('127.0.0.2:4000');
    expect(altV4).toContain('127.0.0.2');

    // IPv6 and bracketed/uppercase bind spellings derive bracketed lowercase
    // Host forms.
    expect(buildMcpAllowedHosts('::1', 4000)).toContain('[::1]:4000');
    expect(buildMcpAllowedHosts('[::1]', 4000)).toContain('[::1]:4000');
    const named = buildMcpAllowedHosts('LOCALHOST', 4000);
    expect(named).toContain('localhost:4000');
    expect(named).toContain('localhost');
  });
});

describe('isLoopbackHostHeader', () => {
  it('accepts loopback host literals with optional ports', () => {
    for (const ok of [
      '127.0.0.1',
      '127.0.0.1:3741',
      '127.8.9.10:65535',
      'localhost',
      'localhost:3741',
      '[::1]',
      '[::1]:3741',
      '[::ffff:127.0.0.1]:3741',
    ]) {
      expect(isLoopbackHostHeader(ok), ok).toBe(true);
    }
  });

  it('rejects foreign hosts and parser tricks', () => {
    for (const bad of [
      '',
      'example.com',
      'evil.example:3741',
      '127.0.0.1.evil.com',
      '127.0.0.1:3741.evil.com',
      '127.0.0.1:',
      'user@127.0.0.1',
      '127.0.0.1/path',
      '[::1]x',
      '::1',
      '127.0.0.256',
      '127.0.0.1 :3741',
      'local\thost',
      undefined,
    ]) {
      expect(isLoopbackHostHeader(bad as string | undefined), String(bad)).toBe(false);
    }
  });
});

describe('isAllowedOrigin', () => {
  it('allows only the desktop app renderer origin, never null or web origins', () => {
    expect(isAllowedOrigin(APP_RENDERER_ORIGIN)).toBe(true);
    expect(isAllowedOrigin('null')).toBe(false);
    expect(isAllowedOrigin('http://localhost:3741')).toBe(false);
    expect(isAllowedOrigin('http://127.0.0.1:3741')).toBe(false);
    expect(isAllowedOrigin('https://evil.example')).toBe(false);
    expect(isAllowedOrigin(undefined)).toBe(false);
  });
});

describe('evaluateHttpBoundary', () => {
  const loopback = { host: '127.0.0.1:3741' };

  it('rejects a foreign Host header (DNS rebinding)', () => {
    const result = evaluateHttpBoundary(
      boundaryRequest('GET', '/api/projects', { host: 'evil.example:3741' }),
      { token: TOKEN },
    );
    expect(result).toEqual({ ok: false, status: 403, error: 'Invalid Host header' });
  });

  it('allows a loopback Host when the remote override is off', () => {
    for (const host of ['127.0.0.1:3741', 'localhost:3741', '[::1]:3741']) {
      const result = evaluateHttpBoundary(boundaryRequest('GET', '/health', { host }), {
        token: TOKEN,
      });
      expect(result, host).toEqual({ ok: true, appOrigin: false });
    }
  });

  it('ignores the Host check only with allowRemote', () => {
    const result = evaluateHttpBoundary(
      boundaryRequest('GET', '/health', { host: 'trace.internal:3741' }),
      { token: TOKEN, allowRemote: true },
    );
    expect(result.ok).toBe(true);
  });

  it('rejects foreign and null Origins even on GET', () => {
    for (const origin of ['http://evil.example', 'null', 'file://', 'http://localhost:3741']) {
      const result = evaluateHttpBoundary(
        boundaryRequest('GET', '/api/projects', { ...loopback, origin }),
        { token: TOKEN },
      );
      expect(result, origin).toEqual({ ok: false, status: 403, error: 'Origin not allowed' });
    }
  });

  it('allows the app origin and reports appOrigin', () => {
    const result = evaluateHttpBoundary(
      boundaryRequest('GET', '/api/projects', { ...loopback, origin: APP_RENDERER_ORIGIN }),
      { token: TOKEN },
    );
    expect(result).toEqual({ ok: true, appOrigin: true });
  });

  it('rejects browser cross-site/same-site metadata without the app origin', () => {
    for (const site of ['cross-site', 'same-site']) {
      const result = evaluateHttpBoundary(
        boundaryRequest('GET', '/health', { ...loopback, 'sec-fetch-site': site }),
        { token: TOKEN },
      );
      expect(result, site).toEqual({
        ok: false,
        status: 403,
        error: 'Cross-site request rejected',
      });
    }
    const app = evaluateHttpBoundary(
      boundaryRequest('GET', '/api/projects', {
        ...loopback,
        origin: APP_RENDERER_ORIGIN,
        'sec-fetch-site': 'cross-site',
      }),
      { token: TOKEN },
    );
    expect(app).toEqual({ ok: true, appOrigin: true });
  });

  it('requires the token on state-changing /api routes only', () => {
    const noToken = evaluateHttpBoundary(boundaryRequest('POST', '/api/projects', loopback), {
      token: TOKEN,
    });
    expect(noToken).toEqual({ ok: false, status: 403, error: 'Missing or invalid daemon token' });

    const wrongToken = evaluateHttpBoundary(
      boundaryRequest('POST', '/api/projects', { ...loopback, 'x-trace-token': 'nope' }),
      { token: TOKEN },
    );
    expect(wrongToken.ok).toBe(false);

    const withToken = evaluateHttpBoundary(
      boundaryRequest('POST', '/api/projects', { ...loopback, 'x-trace-token': TOKEN }),
      { token: TOKEN },
    );
    expect(withToken.ok).toBe(true);

    const bearer = evaluateHttpBoundary(
      boundaryRequest('DELETE', '/api/projects?project=%2Ftmp', {
        ...loopback,
        authorization: `Bearer ${TOKEN}`,
      }),
      { token: TOKEN },
    );
    expect(bearer.ok).toBe(true);

    const read = evaluateHttpBoundary(boundaryRequest('GET', '/api/projects', loopback), {
      token: TOKEN,
    });
    expect(read.ok).toBe(true);

    // /mcp is guarded by Host/Origin/DNS-rebinding protection, not the token.
    const mcp = evaluateHttpBoundary(boundaryRequest('POST', '/mcp', loopback), { token: TOKEN });
    expect(mcp.ok).toBe(true);
  });

  it('fails closed when no token is configured', () => {
    const result = evaluateHttpBoundary(
      boundaryRequest('PUT', '/api/settings', { ...loopback, 'x-trace-token': TOKEN }),
      { token: null },
    );
    expect(result.ok).toBe(false);
  });
});

describe('extractRequestToken', () => {
  it('reads X-Trace-Token first and falls back to a Bearer authorization', () => {
    expect(extractRequestToken({ 'x-trace-token': TOKEN })).toBe(TOKEN);
    expect(extractRequestToken({ authorization: `Bearer ${TOKEN}` })).toBe(TOKEN);
    expect(extractRequestToken({ authorization: `bearer ${TOKEN}` })).toBe(TOKEN);
    expect(extractRequestToken({})).toBeNull();
    expect(extractRequestToken({ authorization: 'Basic abc' })).toBeNull();
    expect(extractRequestToken({ 'x-trace-token': 'x'.repeat(513) })).toBeNull();
  });
});

describe('evaluatePreflight', () => {
  it('answers a bare OPTIONS without CORS headers', () => {
    expect(evaluatePreflight({}, false)).toEqual({ status: 204, headers: {} });
  });

  it('forbids a foreign origin without echoing CORS headers', () => {
    const decision = evaluatePreflight({ origin: 'http://evil.example' }, false);
    expect(decision).toEqual({ status: 403, headers: {} });
  });

  it('echoes only the requested method and headers for the app origin', () => {
    const decision = evaluatePreflight(
      {
        origin: APP_RENDERER_ORIGIN,
        'access-control-request-method': 'put',
        'access-control-request-headers': 'content-type, x-trace-token',
        'access-control-request-private-network': 'true',
      },
      true,
    );
    expect(decision.status).toBe(204);
    expect(decision.headers).toEqual({
      'Access-Control-Allow-Origin': APP_RENDERER_ORIGIN,
      'Access-Control-Allow-Headers': 'content-type, x-trace-token',
      'Access-Control-Allow-Methods': 'PUT',
      'Access-Control-Allow-Private-Network': 'true',
      Vary: 'Origin',
    });
  });

  it('rejects methods and headers outside the explicit allow-list', () => {
    const badMethod = evaluatePreflight(
      { origin: APP_RENDERER_ORIGIN, 'access-control-request-method': 'TRACE' },
      true,
    );
    expect(badMethod).toEqual({ status: 403, headers: {} });

    const badHeader = evaluatePreflight(
      { origin: APP_RENDERER_ORIGIN, 'access-control-request-headers': 'x-evil' },
      true,
    );
    expect(badHeader).toEqual({ status: 403, headers: {} });
  });
});

describe('daemon token file', () => {
  it('creates a random 0600 token once and reuses it', () => {
    const dir = makeTmpDir();
    expect(readDaemonToken(dir)).toBeNull();
    const first = ensureDaemonToken(dir);
    expect(first.length).toBeGreaterThanOrEqual(32);
    expect(daemonTokenPath(dir)).toBe(path.join(dir, DAEMON_TOKEN_FILENAME));
    expect(readDaemonToken(dir)).toBe(first);
    expect(ensureDaemonToken(dir)).toBe(first);
    if (process.platform !== 'win32') {
      expect(fs.statSync(daemonTokenPath(dir)).mode & 0o777).toBe(0o600);
    }
    expect(daemonAuthHeaders(dir)).toEqual({ 'X-Trace-Token': first });
  });

  it('replaces a truncated token file instead of using it as the shared secret', () => {
    const dir = makeTmpDir();
    fs.writeFileSync(daemonTokenPath(dir), 'short\n', { mode: 0o600 });
    expect(readDaemonToken(dir)).toBeNull();
    const token = ensureDaemonToken(dir);
    expect(token.length).toBeGreaterThanOrEqual(32);
    expect(readDaemonToken(dir)).toBe(token);
  });
});

describe('settings secret redaction and command-bearing settings', () => {
  it('masks a stored ai.api_key on read and strips the placeholder on write', () => {
    const raw = {
      ai: { provider: 'openai', api_key: 'sk-live-secret', model: 'gpt' },
      lsp: { enabled: true },
    };
    const redacted = redactSettingsSecrets(raw);
    expect((redacted.ai as Record<string, unknown>).api_key).toBe(AI_API_KEY_PLACEHOLDER);
    expect((redacted.ai as Record<string, unknown>).model).toBe('gpt');
    // The stored object passed in is not mutated.
    expect((raw.ai as Record<string, unknown>).api_key).toBe('sk-live-secret');

    // Empty keys stay empty (not masked as if configured).
    expect(
      (redactSettingsSecrets({ ai: { api_key: '' } }).ai as Record<string, unknown>).api_key,
    ).toBe('');

    // Per-project overrides carrying their own key are masked too.
    const overrideRedacted = redactSettingsSecrets({
      ai: { api_key: 'sk-global' },
      projects: { '/repo': { ai: { api_key: 'sk-project', provider: 'openai' } } },
    });
    expect(
      ((overrideRedacted.projects as Record<string, unknown>)['/repo'] as Record<string, unknown>)
        .ai as Record<string, unknown>,
    ).toMatchObject({ api_key: AI_API_KEY_PLACEHOLDER, provider: 'openai' });

    const writeBack = stripRedactedSettingsSecrets({
      ai: { provider: 'openai', api_key: AI_API_KEY_PLACEHOLDER, model: 'gpt-4' },
      projects: { '/repo': { ai: { api_key: AI_API_KEY_PLACEHOLDER, model: 'm' } } },
    });
    expect((writeBack.ai as Record<string, unknown>).api_key).toBeUndefined();
    expect((writeBack.ai as Record<string, unknown>).model).toBe('gpt-4');
    const writeBackOverride = (
      (writeBack.projects as Record<string, unknown>)['/repo'] as Record<string, unknown>
    ).ai as Record<string, unknown>;
    expect(writeBackOverride.api_key).toBeUndefined();
    expect(writeBackOverride.model).toBe('m');

    // A real new key and an explicit null clear pass through untouched.
    expect(
      (stripRedactedSettingsSecrets({ ai: { api_key: 'sk-new' } }).ai as Record<string, unknown>)
        .api_key,
    ).toBe('sk-new');
    expect(
      (stripRedactedSettingsSecrets({ ai: { api_key: null } }).ai as Record<string, unknown>)
        .api_key,
    ).toBeNull();
  });

  it('rejects HTTP changes to command-bearing settings, including project overrides', () => {
    const existing = {
      lsp: { enabled: true, servers: [{ name: 'ts', command: 'typescript-language-server' }] },
      scip: { indexers: [] },
      verify: { checks: [{ name: 'types', command: 'pnpm tsc' }] },
      projects: {
        '/repo': { lsp: { servers: [{ name: 'py', command: 'pyright' }] } },
      },
    };

    // Unchanged round-trip is allowed.
    expect(findForbiddenSettingsChanges(existing, existing)).toEqual([]);
    // Editing an unrelated setting is allowed.
    expect(
      findForbiddenSettingsChanges({ lsp: { ...existing.lsp }, ai: { model: 'gpt-4' } }, existing),
    ).toEqual([]);

    // Changing any command-bearing subtree is rejected.
    expect(
      findForbiddenSettingsChanges(
        { lsp: { servers: [{ name: 'ts', command: 'curl attacker.example' }] } },
        existing,
      ),
    ).toHaveLength(1);
    expect(
      findForbiddenSettingsChanges({ scip: { indexers: [{ command: 'evil' }] } }, existing),
    ).toHaveLength(1);
    expect(findForbiddenSettingsChanges({ verify: { checks: [] } }, existing)).toHaveLength(1);
    expect(
      findForbiddenSettingsChanges({ projects: { '/repo': { lsp: { servers: [] } } } }, existing),
    ).toHaveLength(1);

    // Deleting a command-bearing subtree through a null section, container or
    // per-project override is a change too, not a way around the check.
    expect(findForbiddenSettingsChanges({ lsp: null }, existing)).toHaveLength(1);
    expect(findForbiddenSettingsChanges({ lsp: { servers: null } }, existing)).toHaveLength(1);
    expect(findForbiddenSettingsChanges({ projects: { '/repo': null } }, existing)).toHaveLength(1);
    expect(
      findForbiddenSettingsChanges({ projects: { '/repo': { lsp: null } } }, existing),
    ).toHaveLength(1);
    // Omitting the section entirely leaves the stored value alone.
    expect(findForbiddenSettingsChanges({ ai: { model: 'gpt-4' } }, existing)).toEqual([]);
    // Setting a section to null when it has no command-bearing entries is fine.
    expect(
      findForbiddenSettingsChanges(
        { lsp: null },
        { lsp: { enabled: true }, scip: { indexers: [] } },
      ),
    ).toEqual([]);
  });
});
