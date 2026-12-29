import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { runOneshot } from '../../src/oneshot/index.js';
import { verifyLogPath } from '../../src/tools/verification/pack-store.js';
import { startMockChatServer, type MockChatServer, type MockReply } from './mock-server.js';
import { cleanupDir, cleanupPacks, makeRepo, seedIndex } from './helpers.js';

const dirs: string[] = [];
const packIds: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  for (const server of servers.splice(0)) await server.close();
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

const SECRET_KEY = 'sk-ant-1234567890abcdefghijkl';
const SECRET_ENTRY = `const key = '${SECRET_KEY}';\n`;
const APP_SOURCE = `${SECRET_ENTRY}module.exports = { answer: 1 };\n`;
const FIX = {
  edits: [{ file: 'app.js', old: 'answer: 1', new: 'answer: 2' }],
};

function repo(files: Record<string, string>): string {
  const root = makeRepo(files);
  dirs.push(root);
  return root;
}

async function mockServer(...replies: MockReply[]): Promise<MockChatServer> {
  let call = 0;
  const server = await startMockChatServer(() => {
    const reply = replies[Math.min(call, replies.length - 1)];
    call += 1;
    return reply ?? { content: '' };
  });
  servers.push(server);
  return server;
}

async function run(opts: { allowSecrets?: boolean; secretAllowlist?: string[] }) {
  const root = repo({
    'app.js': APP_SOURCE,
    '.trace-mcp.json': JSON.stringify({
      verify: { run_detected: false, checks: [{ name: 'run-app', command: 'node app.js' }] },
    }),
  });
  seedIndex(root, [{ path: 'app.js', content: APP_SOURCE }]);
  const server = await mockServer({ content: JSON.stringify(FIX) });
  const result = await runOneshot({
    task: 'change the answer in app.js to 2',
    root,
    baseUrl: server.url,
    allowSecrets: opts.allowSecrets,
    secretAllowlist: opts.secretAllowlist,
    env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
  });
  if (result.packId) packIds.push(result.packId);
  return { result, server, root };
}

describe('oneshot — pre-send secret gate', () => {
  it('blocks the run before any HTTP call when a pack file holds a secret', async () => {
    const { result, server, root } = await run({});

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(server.requests).toHaveLength(0);
    expect(result.error).toContain('app.js:1 (anthropic-key)');
    expect(result.error).not.toContain(SECRET_KEY);
    expect(result.error).not.toContain('1234567890abcdefghijkl');
    expect(result.error).toContain('--allow-secret');
    expect(result.error).toContain('--secret-allowlist');
    // No model call -> no verification log for this pack.
    if (result.packId) {
      expect(fs.existsSync(verifyLogPath(result.packId, 1))).toBe(false);
    }
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(APP_SOURCE);
  });

  it('allows the run with allowSecrets', async () => {
    const { result, server, root } = await run({ allowSecrets: true });
    expect(result).toMatchObject({ ok: true, modelCalls: 1, attempts: 1 });
    expect(server.requests).toHaveLength(1);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toContain('answer: 2');
  });

  it('allows an explicit path:line or kind allowlist entry only', async () => {
    const byLocation = await run({ secretAllowlist: ['app.js:1'] });
    expect(byLocation.result).toMatchObject({ ok: true, modelCalls: 1 });
    expect(byLocation.server.requests).toHaveLength(1);

    const byKind = await run({ secretAllowlist: ['anthropic-key'] });
    expect(byKind.result).toMatchObject({ ok: true, modelCalls: 1 });
    expect(byKind.server.requests).toHaveLength(1);

    const unrelated = await run({ secretAllowlist: ['other.js:1'] });
    expect(unrelated.result.ok).toBe(false);
    expect(unrelated.result.modelCalls).toBe(0);
    expect(unrelated.server.requests).toHaveLength(0);
  });
});
