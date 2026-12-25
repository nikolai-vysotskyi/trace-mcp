import { afterEach, describe, expect, it, vi } from 'vitest';
import { isOpencodeBaseUrl, runOneshot } from '../../src/oneshot/index.js';
import { startMockChatServer, type MockChatServer } from './mock-server.js';
import { cleanupDir, cleanupPacks, makeRepo, seedIndex } from './helpers.js';

// Redirect simulated opencode.ai requests to the local mock server while
// keeping the request URL (and therefore the client's header scope) unchanged.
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

function repo(): string {
  const root = makeRepo({});
  dirs.push(root);
  return root;
}

const VALID_CREATE_PATCH = {
  files: {
    'index.html':
      '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Todos</title></head><body><main><h1>Todos</h1><p>Keep track of the tasks you need to get done today.</p><button type="button" aria-label="Add a task">Add</button></main><script src="app.js"></script></body></html>\n',
    'style.css': 'body { margin: 0; }\n',
    'app.js': "console.log('todo app');\n",
  },
};

describe('oneshot outbound request headers', () => {
  it('sends a stable x-opencode-session and trace-mcp User-Agent for OpenCode Go across repair', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startMockChatServer((_request, index) =>
      index === 0
        ? { content: 'not json at all' }
        : { content: JSON.stringify(VALID_CREATE_PATCH) },
    );
    servers.push(server);
    redirect.origin = new URL(server.url).origin;

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://opencode.ai/inference/go/openai/v1',
      env: {
        TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key',
        TRACE_MCP_AI_CONSENT: '1',
      },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(result.modelCalls).toBe(2);
    expect(server.requests).toHaveLength(2);

    const firstSession = server.requests[0]?.headers['x-opencode-session'];
    expect(firstSession).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i);
    expect(server.requests[1]?.headers['x-opencode-session']).toBe(firstSession);
    for (const request of server.requests) {
      expect(request.headers['user-agent']).toMatch(/^trace-mcp\//);
      expect(request.headers.authorization).toBe('Bearer test-secret-key');
    }
  });

  it('uses TRACE_MCP_ONESHOT_SESSION_ID when set on opencode.ai subdomains', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startMockChatServer(() => ({
      content: JSON.stringify(VALID_CREATE_PATCH),
    }));
    servers.push(server);
    redirect.origin = new URL(server.url).origin;

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: 'https://api.opencode.ai/v1',
      env: {
        TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key',
        TRACE_MCP_AI_CONSENT: '1',
        TRACE_MCP_ONESHOT_SESSION_ID: 'fixed-session-id-for-tests',
      },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers['x-opencode-session']).toBe('fixed-session-id-for-tests');
  });

  it('omits x-opencode-session for non-OpenCode base URLs but keeps the trace-mcp User-Agent', async () => {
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
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.headers['x-opencode-session']).toBeUndefined();
    expect(server.requests[0]?.headers['user-agent']).toMatch(/^trace-mcp\//);
  });

  it('scopes the session header strictly to opencode.ai hosts', () => {
    expect(isOpencodeBaseUrl('https://opencode.ai/inference/go/openai/v1')).toBe(true);
    expect(isOpencodeBaseUrl('https://API.OPENCODE.AI/v1')).toBe(true);
    expect(isOpencodeBaseUrl('https://notopencode.ai/v1')).toBe(false);
    expect(isOpencodeBaseUrl('https://opencode.ai.evil.example/v1')).toBe(false);
    expect(isOpencodeBaseUrl('not a url')).toBe(false);
  });
});
