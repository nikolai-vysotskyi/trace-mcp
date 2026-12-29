import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { grantConsent, revokeConsent } from '../../src/ai/consent.js';
import {
  ONESHOT_QUALITY_BAR,
  checkOneshotOutboundConsent,
  formatOneshotHuman,
  requestChatCompletion,
  runOneshot,
} from '../../src/oneshot/index.js';
import { initializeDatabase } from '../../src/db/schema.js';
import { Store } from '../../src/db/store.js';
import { getDbPath } from '../../src/global.js';
import { getTaskPack } from '../../src/tools/navigation/task-pack.js';
import {
  TASK_PACKS_DIR,
  VERIFY_LOGS_DIR,
  readPack,
  verifyLogPath,
} from '../../src/tools/verification/pack-store.js';
import { startMockChatServer, type MockReply, type MockChatServer } from './mock-server.js';
import {
  assertUnderIsolatedDataDir,
  cleanupDir,
  cleanupPacks,
  makeRepo,
  seedIndex,
} from './helpers.js';

const dirs: string[] = [];
const packIds: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  for (const server of servers.splice(0)) {
    await server.close();
  }
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

const IS_WIN = process.platform === 'win32';

function repo(files: Record<string, string> = {}): string {
  const root = makeRepo(files);
  dirs.push(root);
  return root;
}

/**
 * Fills the fixture's venv so `detectTestChecks` finds pytest and the check
 * command `python -m pytest ... <target>` fails only for test_calc_failing.py.
 *
 * POSIX: `.venv/bin/python` is a `#!/bin/sh` script.
 * Windows: CreateProcess cannot launch a `#!/bin/sh` file, and Node refuses to
 * spawn a `.cmd` wrapper without a shell (CVE-2024-27980). A venv interpreter
 * there is a real PE (`.venv/Scripts/python.exe`), so build a throwaway venv
 * with the installed Python and put the fake behavior in its pytest package.
 * Returns false when no Python is available to build that venv.
 */
function writeFakeVenv(root: string): boolean {
  if (!IS_WIN) {
    const python = path.join(root, '.venv', 'bin', 'python');
    fs.mkdirSync(path.dirname(python), { recursive: true });
    fs.writeFileSync(
      python,
      '#!/bin/sh\nfor arg in "$@"; do case "$arg" in *test_calc_failing.py) exit 1;; esac; done\nexit 0\n',
    );
    fs.chmodSync(python, 0o755);
    return true;
  }

  const systemPython = ['python', 'python3'].find((bin) => {
    const probe = spawnSync(bin, ['-c', 'import sys'], {
      stdio: 'ignore',
      timeout: 10_000,
      windowsHide: true,
    });
    return !probe.error && probe.status === 0;
  });
  if (!systemPython) return false;
  const venv = path.join(root, '.venv');
  const created = spawnSync(systemPython, ['-m', 'venv', '--without-pip', venv], {
    cwd: root,
    encoding: 'utf8',
    timeout: 60_000,
    windowsHide: true,
  });
  if (created.error || created.status !== 0) {
    const reason = created.error?.message || created.stderr || `exit ${created.status}`;
    throw new Error(`python -m venv failed: ${reason}`);
  }
  const pytest = path.join(venv, 'Lib', 'site-packages', 'pytest');
  fs.mkdirSync(pytest, { recursive: true });
  fs.writeFileSync(path.join(pytest, '__init__.py'), '');
  fs.writeFileSync(
    path.join(pytest, '__main__.py'),
    'import sys\nif any("test_calc_failing.py" in arg for arg in sys.argv):\n    sys.exit(1)\nsys.exit(0)\n',
  );
  return true;
}

/** A project-configured check, so a one-shot patch has a real check to pass. */
function checkConfig(command: string): string {
  return JSON.stringify({ verify: { checks: [{ name: 'project-check', command }] } });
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

const VALID_CREATE_PATCH = {
  files: {
    'index.html':
      '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Todos</title></head><body><main><h1>Todos</h1><p>Keep track of the tasks you need to get done today.</p><button type="button" aria-label="Add a task">Add</button></main><script src="app.js"></script></body></html>\n',
    'style.css': 'body { margin: 0; font-family: sans-serif; }\n',
    'app.js': "console.log('todo app');\n",
  },
};

function chatContent(value: unknown): string {
  return JSON.stringify(value);
}

function requestUser(server: MockChatServer, index: number): string {
  const messages = (server.requests[index]?.body.messages ?? []) as Array<{
    role: string;
    content: string;
  }>;
  return messages.find((m) => m.role === 'user')?.content ?? '';
}

function sentPackText(server: MockChatServer, index = 0): string {
  const user = requestUser(server, index);
  const marker = 'Task:\n';
  const start = user.indexOf(marker);
  expect(start).toBeGreaterThanOrEqual(0);
  const rest = user.slice(start + marker.length);
  const cuts = [
    rest.indexOf('\n\nYour previous files, not saved yet.'),
    rest.indexOf('\n\nPrevious attempt failed'),
    rest.indexOf('\n\nYour previous response was not a valid patch JSON:'),
  ].filter((cut) => cut >= 0);
  const end = cuts.length > 0 ? Math.min(...cuts) : -1;
  return end === -1 ? rest : rest.slice(0, end);
}

describe('oneshot runner — checks that fail without the patch', () => {
  const source = 'const value = 1;\n';
  const fix = { edits: [{ file: 'app.js', old: 'value = 1', new: 'value = 2' }] };

  async function run(checks: Array<{ name: string; command: string }>, ...patches: unknown[]) {
    const root = repo({
      'app.js': source,
      '.trace-mcp.json': JSON.stringify({ verify: { run_detected: false, checks } }),
    });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer(...patches.map((p) => ({ content: chatContent(p) })));
    const result = await runOneshot({
      task: 'fix the wrong value in app.js, it should be 2',
      root,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    return { result, app: fs.readFileSync(path.join(root, 'app.js'), 'utf8') };
  }

  it('judges the patch by the other checks and reports the skipped one', async () => {
    const { result, app } = await run(
      [
        { name: 'red', command: 'exit 1' },
        { name: 'green', command: 'node app.js' },
      ],
      fix,
    );
    expect(result).toMatchObject({ ok: true, modelCalls: 1, skippedChecks: ['red'] });
    expect(result.verify?.checks.map((c) => c.name)).toEqual(['green']);
    expect(app).toBe('const value = 2;\n');
  });

  it('builds an edit pack for a bug report that never says "fix"', async () => {
    const root = repo({ 'app.js': source, '.trace-mcp.json': checkConfig('node app.js') });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer({ content: chatContent(fix) });
    const result = await runOneshot({
      task: 'значение в app.js должно быть 2, а сейчас 1',
      root,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    expect(result.ok).toBe(true);
    expect(readPack(result.packId as string)?.mode).toBe('edit');
  });

  it('packs the one file that defines a symbol the task names', async () => {
    const decoys = Object.fromEntries(
      Array.from({ length: 30 }, (_, i) => [
        `src/area${i}/marker.js`,
        `// area ${i}: registered project marker in an ancestor directory\n`.repeat(20),
      ]),
    );
    const files = { ...decoys, 'lib/x.js': 'export function findRoot() {}\n' };
    const root = repo(files);
    const db = initializeDatabase(seedIndex(root, []));
    const store = new Store(db);
    for (const [file, content] of Object.entries(files)) {
      const id = store.insertFile(file, 'javascript', null, content.length);
      if (file !== 'lib/x.js') continue;
      store.insertSymbol(id, {
        symbolId: 'lib/x.js::findRoot#function',
        name: 'findRoot',
        kind: 'function',
        byteStart: 0,
        byteEnd: 29,
      });
    }
    const task = 'findRoot ignores a registered project with no marker in an ancestor directory';
    const pack = await getTaskPack(store, root, { task, forPatch: true });
    db.close();
    packIds.push(pack.packId);
    expect(pack.files[0]?.path).toBe('lib/x.js');
  });

  it('gives up after one model call, changing nothing, when no check is left', async () => {
    const { result, app } = await run([{ name: 'red', command: 'exit 1' }], fix);
    expect(result).toMatchObject({ ok: false, modelCalls: 1, skippedChecks: ['red'] });
    expect(result.error).toContain('already fails without the patch: red');
    expect(app).toBe(source);
  });

  it('still retries when the patch itself breaks a healthy check', async () => {
    const broken = { edits: [{ file: 'app.js', old: 'value = 1', new: 'value = ' }] };
    const { result } = await run([{ name: 'green', command: 'node app.js' }], broken, fix);
    expect(result).toMatchObject({ ok: true, modelCalls: 2, attempts: 2 });
    expect(result.skippedChecks).toBeUndefined();
  });

  it('does not retry the model when a check times out; the patch was not judged', async () => {
    const root = repo({
      'app.js': source,
      '.trace-mcp.json': JSON.stringify({
        verify: {
          run_detected: false,
          checks: [
            {
              name: 'slow',
              command: 'node -e "setTimeout(() => {}, 5000)"',
              timeout_ms: 1000,
            },
          ],
        },
      }),
    });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer({ content: chatContent(fix) });
    const result = await runOneshot({
      task: 'fix the wrong value in app.js, it should be 2',
      root,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    expect(result).toMatchObject({ ok: false, modelCalls: 1, attempts: 1 });
    expect(result.error).toContain('timed out after 1000ms');
    expect(result.error).toContain('the patch was not judged');
    expect(result.verify).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(server.requests).toHaveLength(1);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(source);
  }, 15_000);

  it('keeps retrying a zero-test check instead of skipping it on the baseline', async () => {
    const root = repo({
      'app.js': source,
      '.trace-mcp.json': JSON.stringify({
        verify: {
          run_detected: false,
          checks: [
            {
              name: 'test:suite',
              command: `node -e "console.log('# tests 0')"`,
            },
          ],
        },
      }),
    });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer(
      { content: chatContent({ edits: [{ file: 'app.js', old: 'value = 1', new: 'value = 2' }] }) },
      { content: chatContent({ edits: [{ file: 'app.js', old: 'value = 1', new: 'value = 3' }] }) },
    );
    const result = await runOneshot({
      task: 'fix the wrong value in app.js, it should be 2',
      root,
      maxAttempts: 2,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    expect(result).toMatchObject({ ok: false, modelCalls: 2, attempts: 2 });
    expect(result.skippedChecks).toBeUndefined();
    expect(result.error ?? '').not.toContain('already fails without the patch');
    expect(result.verify).toMatchObject({ ok: false, next: 'exhausted' });
    const check = result.verify?.checks?.find((c) => c.name === 'test:suite');
    expect(check).toMatchObject({ ok: false, zeroTests: true, failure: 'ran 0 tests' });
    expect(readPack(result.packId as string)?.skippedChecks).toBeUndefined();
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(source);
  });

  it('stops when the model repeats the same patch after the same failure', async () => {
    const root = repo({
      'app.js': source,
      '.trace-mcp.json': JSON.stringify({
        verify: { run_detected: false, checks: [{ name: 'green', command: 'node app.js' }] },
      }),
    });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const broken = { edits: [{ file: 'app.js', old: 'value = 1', new: 'value = ;' }] };
    const server = await mockServer(
      { content: chatContent(broken) },
      { content: chatContent(broken) },
      { content: chatContent(fix) },
    );
    const result = await runOneshot({
      task: 'fix the wrong value in app.js, it should be 2',
      root,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    expect(result).toMatchObject({ ok: false, modelCalls: 2, attempts: 1 });
    expect(result.error).toContain('the same patch again');
    expect(result.verify).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(server.requests).toHaveLength(2);
    expect(fs.existsSync(verifyLogPath(result.packId as string, 1))).toBe(true);
    expect(fs.existsSync(verifyLogPath(result.packId as string, 2))).toBe(false);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(source);
  });

  it('skips a pre-existing failing detected test but keeps the other detected tests', async (ctx) => {
    const source = 'def add(a, b):\n    return a + b\n';
    const root = repo({
      'src/calc.py': source,
      'tests/test_calc_failing.py': '# calc\ndef test_old(): pass\n',
      'tests/test_calc_good.py': '# calc\ndef test_add(): pass\n',
      ...(IS_WIN ? {} : { '.venv/lib/python3.13/site-packages/pytest/__init__.py': '' }),
    });
    if (!writeFakeVenv(root)) return ctx.skip();
    seedIndex(root, [{ path: 'src/calc.py', content: source }]);
    const server = await mockServer({
      content: chatContent({
        edits: [{ file: 'src/calc.py', old: 'return a + b', new: 'return a + 2 * b' }],
      }),
    });
    const result = await runOneshot({
      task: 'Change src/calc.py so add doubles the second argument',
      root,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    expect(result).toMatchObject({
      ok: true,
      modelCalls: 1,
      skippedChecks: ['test:tests/test_calc_failing.py'],
    });
    expect(result.verify?.checks.map((c) => c.name)).toEqual(
      expect.arrayContaining(['test:tests/test_calc_good.py']),
    );
    expect(fs.readFileSync(path.join(root, 'src/calc.py'), 'utf8')).toContain('2 * b');
  });
});

describe('oneshot runner — unverified edits', () => {
  it('reports ok:false without retrying when only syntax checks ran', async () => {
    const source = 'const answer = 41;\n';
    const root = repo({ 'app.js': source });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer({
      content: chatContent({
        edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
      }),
    });

    const result = await runOneshot({
      task: 'fix the wrong value in app.js, it should be 42',
      root,
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(1);
    expect(result.attempts).toBe(1);
    expect(result.error).toContain('unverified');
    expect(result.verify).toMatchObject({ ok: false, applied: false, next: 'agent' });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(source);
  });
});

describe('oneshot runner — create mode', () => {
  it('packs -> one model call -> verify_patch -> applies all 3 new files', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: chatContent(VALID_CREATE_PATCH),
      usage: {
        prompt_tokens: 120,
        completion_tokens: 80,
        total_tokens: 200,
        completion_tokens_details: { reasoning_tokens: 30 },
      },
    });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      tokenBudget: 5000,
      model: 'mock-model',
      baseUrl: server.url,
      env: {
        TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key',
        OPENCODE_API_KEY: 'other-key',
      },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result).toMatchObject({
      ok: true,
      modelCalls: 1,
      attempts: 1,
      tokens: { prompt: 120, completion: 80, reasoning: 30, total: 200 },
    });
    expect(result.packId).toMatch(/^[0-9a-f]{16}$/);
    expect(result.verify).toMatchObject({
      ok: true,
      applied: true,
      next: 'done',
    });
    expect(result.verify?.changedFiles).toEqual(['app.js', 'index.html', 'style.css']);
    expect(result.verify?.checks?.some((c) => c.name === 'node-check-app.js' && c.ok)).toBe(true);

    // All three files were applied to the real workspace by verify_patch.
    for (const [rel, content] of Object.entries(VALID_CREATE_PATCH.files)) {
      expect(fs.readFileSync(path.join(root, rel), 'utf8')).toBe(content);
    }

    // Pack + verify log live under the isolated TRACE_MCP_DATA_DIR.
    const dataDir = process.env.TRACE_MCP_DATA_DIR as string;
    assertUnderIsolatedDataDir(TASK_PACKS_DIR, VERIFY_LOGS_DIR, result.packPath as string);
    expect(TASK_PACKS_DIR.startsWith(path.resolve(dataDir))).toBe(true);
    expect(VERIFY_LOGS_DIR.startsWith(path.resolve(dataDir))).toBe(true);
    expect(result.packPath).toBe(path.join(TASK_PACKS_DIR, `${result.packId}.json`));
    expect(fs.existsSync(result.packPath as string)).toBe(true);
    expect(fs.existsSync(verifyLogPath(result.packId as string, 1))).toBe(true);
    expect(readPack(result.packId as string)?.attempts).toBe(1);

    // Request shape: one POST, [system, user], no tools/tool_choice.
    expect(server.requests).toHaveLength(1);
    const request = server.requests[0]!;
    expect(request.method).toBe('POST');
    expect(request.url).toBe('/v1/chat/completions');
    expect(request.headers.authorization).toBe('Bearer test-secret-key');
    expect(request.body.model).toBe('mock-model');
    // Greenfield create+HTML default effort is high (explicit --effort would override).
    expect(request.body.reasoning_effort).toBe('high');
    expect('tools' in request.body).toBe(false);
    expect('tool_choice' in request.body).toBe(false);
    const messages = request.body.messages as Array<{ role: string; content: string }>;
    expect(messages).toHaveLength(2);
    expect(messages.map((m) => m.role)).toEqual(['system', 'user']);
    expect(messages[0]!.content).toContain('ONLY one JSON object');
    // Greenfield page pack: the generic quality bar is appended to the system prompt.
    expect(messages[0]!.content).toContain(ONESHOT_QUALITY_BAR);

    // User message carries the task once + the raw-text pack view (no JSON escaping or verifier fields).
    expect(messages[1]!.content).toContain('Task:\ncreate a landing page for a todo app');
    expect(messages[1]!.content.split('create a landing page for a todo app')).toHaveLength(2);
    const packText = sentPackText(server);
    expect(packText).toContain('Allowed paths: create new files under the project root');
    expect(packText).toContain('- app.js');
    expect(packText).toContain('- index.html');
    expect(packText).toContain('- style.css');
    expect(packText).toContain('File: app.js | status: new | truncated: false | lines: 0');
    expect(packText).toContain('File: index.html | status: new | truncated: false | lines: 0');
    expect(packText).toContain('File: style.css | status: new | truncated: false | lines: 0');
    for (const omitted of [
      '"packId"',
      '"task"',
      '"root"',
      '"base"',
      '"sha256"',
      '"checks"',
      '"maxAttempts"',
      '"patchContract"',
      '"tokenBudget"',
      '"estimatedTokens"',
      '"allowedPaths"',
      '"attempts"',
    ]) {
      expect(messages[1]!.content).not.toContain(omitted);
    }

    // Stored pack JSON is unchanged by the model-facing text view.
    const stored = readPack(result.packId as string);
    expect(stored?.mode).toBe('create');
    expect(stored?.tokenBudget).toBe(5000);
    expect(stored?.files).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ path: 'app.js', status: 'new' }),
        expect.objectContaining({ path: 'index.html', status: 'new' }),
        expect.objectContaining({ path: 'style.css', status: 'new' }),
      ]),
    );
  });

  it('retries failed verification with the previous files and a compact failure block', async () => {
    const root = repo();
    seedIndex(root, []);
    const brokenMarker = 'BROKEN_FIRST_PATCH_MARKER_XYZ';
    const firstPatch = {
      files: {
        ...VALID_CREATE_PATCH.files,
        'app.js': `const ${brokenMarker} = ;\n`,
      },
    };
    const server = await mockServer(
      {
        content: chatContent(firstPatch),
        usage: {
          prompt_tokens: 10,
          completion_tokens: 20,
          total_tokens: 30,
          completion_tokens_details: { reasoning_tokens: 5 },
        },
      },
      {
        content: chatContent(VALID_CREATE_PATCH),
        usage: {
          prompt_tokens: 15,
          completion_tokens: 25,
          total_tokens: 40,
          completion_tokens_details: { reasoning_tokens: 7 },
        },
      },
    );

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(2);
    expect(result.tokens).toEqual({ prompt: 25, completion: 45, reasoning: 12, total: 70 });
    expect(result.verify).toMatchObject({ ok: true, applied: true, next: 'done' });
    expect(result.verify?.changedFiles).toEqual(['app.js', 'index.html', 'style.css']);
    expect(server.requests).toHaveLength(2);

    // Second request: same 2-message shape + the first files + compact failure.
    const second = server.requests[1]!;
    const secondMessages = second.body.messages as Array<{ role: string; content: string }>;
    expect(secondMessages).toHaveLength(2);
    expect(secondMessages.map((m) => m.role)).toEqual(['system', 'user']);
    const secondUser = secondMessages[1]!.content;
    expect(secondUser).toContain('Previous attempt failed (attempt 1/3):');
    expect(secondUser).toContain('node-check-app.js');
    expect(secondUser).toContain('SyntaxError');
    expect(secondUser).toContain(`Previous file: app.js\n\`\`\`\nconst ${brokenMarker} = ;`);
    // Pack is repeated unchanged; the files and feedback are appended.
    expect(secondUser).toContain('create a landing page for a todo app');
    expect(sentPackText(server, 1)).toBe(sentPackText(server, 0));

    expect(fs.existsSync(verifyLogPath(result.packId as string, 1))).toBe(true);
    expect(fs.existsSync(verifyLogPath(result.packId as string, 2))).toBe(true);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(
      VALID_CREATE_PATCH.files['app.js'],
    );
  });

  it('repairs a failed greenfield web-quality check with concrete failure output', async () => {
    const root = repo();
    seedIndex(root, []);
    const badHtml = '<!doctype html>\n<html><body><p>Hi</p></body></html>\n';
    const firstPatch = {
      files: { ...VALID_CREATE_PATCH.files, 'index.html': badHtml },
    };
    const server = await mockServer(
      {
        content: chatContent(firstPatch),
        usage: { prompt_tokens: 10, completion_tokens: 20, total_tokens: 30 },
      },
      {
        content: chatContent(VALID_CREATE_PATCH),
        usage: { prompt_tokens: 15, completion_tokens: 25, total_tokens: 40 },
      },
    );

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(2);
    expect(result.verify).toMatchObject({ ok: true, applied: true, next: 'done' });
    const secondUser = requestUser(server, 1);
    expect(secondUser).toContain('Previous attempt failed (attempt 1/3):');
    expect(secondUser).toContain('check failed: web-quality');
    expect(secondUser).toContain('missing non-empty <title>');
    expect(secondUser).toContain('missing page heading');
    expect(secondUser).toContain(badHtml);
    expect(sentPackText(server, 1)).toBe(sentPackText(server, 0));
    expect(fs.readFileSync(path.join(root, 'index.html'), 'utf8')).toBe(
      VALID_CREATE_PATCH.files['index.html'],
    );
  });

  async function createPage(
    replies: unknown[],
    maxAttempts = 3,
    existing: Record<string, string> = {},
  ) {
    const root = repo(existing);
    seedIndex(root, []);
    const server = await mockServer(...replies.map((r) => ({ content: chatContent(r) })));
    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      maxAttempts,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    const read = (rel: string) => fs.readFileSync(path.join(root, rel), 'utf8');
    return { root, server, result, read };
  }
  const BROKEN = { files: { ...VALID_CREATE_PATCH.files, 'app.js': "console.log('todo app';\n" } };

  it('applies a retry that only edits the previous files', async () => {
    const { result, read } = await createPage([
      BROKEN,
      { edits: [{ file: 'app.js', old: "app';", new: "app');" }] },
    ]);
    expect(result).toMatchObject({ ok: true, modelCalls: 2, attempts: 2 });
    for (const [rel, content] of Object.entries(VALID_CREATE_PATCH.files)) {
      expect(read(rel)).toBe(content);
    }
  });

  it('completes an app whose first reply had only app.js', async () => {
    const { 'app.js': app, ...rest } = VALID_CREATE_PATCH.files;
    const { result, server, read } = await createPage([
      { files: { 'app.js': `${app}document.title = 'Todos';\n` } },
      { files: rest },
    ]);
    expect(requestUser(server, 1)).toContain('index.html: missing');
    expect(result).toMatchObject({ ok: true, modelCalls: 2 });
    expect(read('app.js')).toContain('document.title');
    expect(read('index.html')).toBe(rest['index.html']);
  });

  it('does not carry a forbidden file into the retry', async () => {
    const readme = { 'README.md': 'Existing notes\n' };
    const extra = { files: { ...VALID_CREATE_PATCH.files, 'README.md': 'Overwritten\n' } };
    const { result, server, read } = await createPage([extra, VALID_CREATE_PATCH], 3, readme);
    expect(requestUser(server, 1)).toContain('path not allowed: README.md');
    expect(requestUser(server, 1)).not.toContain('Previous file: README.md');
    expect(requestUser(server, 1)).toContain('Previous file: index.html');
    expect(result).toMatchObject({ ok: true, modelCalls: 2, attempts: 2 });
    expect(read('README.md')).toBe(readme['README.md']);
  });

  it('starts afresh when the model cannot edit its previous files', async () => {
    const wrong = { edits: [{ file: 'app.js', old: 'no such text', new: 'x' }] };
    const { result, server } = await createPage([BROKEN, wrong, wrong, VALID_CREATE_PATCH]);
    expect(requestUser(server, 2)).toContain('old string not found');
    expect(requestUser(server, 3)).not.toContain('Previous file:');
    expect(result).toMatchObject({ ok: true, modelCalls: 4, attempts: 3 });

    const spent = await createPage([BROKEN, wrong], 2);
    expect(spent.result).toMatchObject({ ok: false, modelCalls: 3, attempts: 2 });
    expect(spent.result.error).toContain('old string not found');
  });

  it('stops after maxAttempts failed verifications with ok:false and leaves the project unchanged', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer(
      {
        content: chatContent({
          files: { ...VALID_CREATE_PATCH.files, 'app.js': 'const broken = ;\n' },
        }),
        usage: { prompt_tokens: 5, completion_tokens: 5, total_tokens: 10 },
      },
      {
        content: chatContent({
          files: { ...VALID_CREATE_PATCH.files, 'app.js': 'const stillBroken = ;\n' },
        }),
        usage: { prompt_tokens: 5, completion_tokens: 5, total_tokens: 10 },
      },
    );

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      maxAttempts: 2,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(2);
    expect(result.verify).toMatchObject({
      ok: false,
      applied: false,
      next: 'exhausted',
    });
    expect(result.verify?.changedFiles).toEqual(['app.js', 'index.html', 'style.css']);
    expect(result.verify?.checks?.some((c) => !c.ok)).toBe(true);
    expect(result.tokens).toEqual({ prompt: 10, completion: 10, reasoning: 0, total: 20 });
    expect(server.requests).toHaveLength(2);
    expect(requestUser(server, 1)).toContain('Previous attempt failed (attempt 1/2):');

    // Project untouched: none of the new files were applied.
    for (const rel of Object.keys(VALID_CREATE_PATCH.files)) {
      expect(fs.existsSync(path.join(root, rel))).toBe(false);
    }
    const persisted = readPack(result.packId as string);
    expect(persisted?.attempts).toBe(2);
    expect(persisted?.failedAttempts).toBe(2);
    expect(persisted?.exhausted).toBe(true);
    expect(persisted?.maxAttempts).toBe(2);
  });

  it('honors --no-apply: verifies ok:true with applied:false and leaves files absent', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({ content: chatContent(VALID_CREATE_PATCH) });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      noApply: true,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.modelCalls).toBe(1);
    expect(result.attempts).toBe(1);
    expect(result.verify).toMatchObject({ ok: true, applied: false, next: 'apply' });
    expect(result.verify?.changedFiles).toEqual(['app.js', 'index.html', 'style.css']);
    for (const rel of Object.keys(VALID_CREATE_PATCH.files)) {
      expect(fs.existsSync(path.join(root, rel))).toBe(false);
    }
  });

  it('honors files override, effort, and TRACE_MCP_ONESHOT_MODEL/BASE_URL defaults', async () => {
    const root = repo({ '.trace-mcp.json': checkConfig('node lib/main.js') });
    seedIndex(root, []);
    const patch = { files: { 'lib/main.js': 'console.log(1);\n' } };
    const server = await mockServer({ content: chatContent(patch) });

    const result = await runOneshot({
      task: 'create a small library entry',
      root,
      files: ['lib/main.js'],
      effort: 'high',
      env: {
        TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key',
        TRACE_MCP_ONESHOT_MODEL: 'env-model',
        TRACE_MCP_ONESHOT_BASE_URL: server.url,
      },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.verify).toMatchObject({ ok: true, applied: true, changedFiles: ['lib/main.js'] });
    const pack = readPack(result.packId as string);
    expect(pack?.allowedPaths).toEqual(['*', 'lib/main.js']);
    expect(pack?.files?.map((f) => f.path)).toEqual(['lib/main.js']);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.body.model).toBe('env-model');
    expect(server.requests[0]?.body.reasoning_effort).toBe('high');
    expect(fs.readFileSync(path.join(root, 'lib/main.js'), 'utf8')).toBe('console.log(1);\n');
  });

  it('keeps an explicit low effort override on create+HTML packs', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({ content: chatContent(VALID_CREATE_PATCH) });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      effort: 'low',
      noApply: true,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.body.reasoning_effort).toBe('low');
  });

  it('accepts medium effort and maps it to reasoning_effort', async () => {
    const source = 'const answer = 41;\n';
    const root = repo({ 'app.js': source, '.trace-mcp.json': checkConfig('node app.js') });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer({
      content: chatContent({
        edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
      }),
    });

    const result = await runOneshot({
      task: 'fix the bug in app.js where the answer is wrong',
      root,
      effort: 'medium',
      noApply: true,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(server.requests).toHaveLength(1);
    expect(server.requests[0]?.body.reasoning_effort).toBe('medium');
  });

  it('rejects an unknown effort before any model call', async () => {
    const root = repo();
    seedIndex(root, []);

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      effort: 'turbo',
      model: 'mock-model',
      baseUrl: 'http://127.0.0.1:1/v1',
      env: {},
    });

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(result.error).toContain('Invalid effort "turbo"');
    expect(result.error).toContain('expected low, medium, high, or max');
  });
});

describe('oneshot runner — invalid JSON repair', () => {
  it('repairs one invalid response with the parse error (counts as a model call, not an attempt)', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer(
      { content: 'not json at all' },
      {
        content: `\`\`\`json\n${chatContent(VALID_CREATE_PATCH)}\n\`\`\``,
        usage: {
          prompt_tokens: 9,
          completion_tokens: 11,
          total_tokens: 20,
          completion_tokens_details: { reasoning_tokens: 2 },
        },
      },
    );

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(1);
    expect(result.verify?.applied).toBe(true);
    expect(result.tokens).toEqual({ prompt: 10, completion: 12, reasoning: 2, total: 22 });
    expect(server.requests).toHaveLength(2);

    const repairUser = requestUser(server, 1);
    expect(repairUser).toContain('not a valid patch JSON');
    expect(repairUser).toContain('no JSON object found');
    expect(repairUser).not.toContain('not json at all');
    expect(repairUser).toContain('create a landing page for a todo app');
    expect(sentPackText(server, 1)).toBe(sentPackText(server, 0));
  });

  it('uses a later valid patch object in the same response without a repair call', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: `metadata {"note":"not a patch"} then ${chatContent(VALID_CREATE_PATCH)}`,
    });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok, result.error).toBe(true);
    expect(result.modelCalls).toBe(1);
    expect(result.attempts).toBe(1);
    expect(server.requests).toHaveLength(1);
  });

  it('fails after one invalid repair when the response is still not a valid patch', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: chatContent({ files: { 'app.js': 42 } }),
    });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(0);
    expect(result.verify).toBeUndefined();
    expect(result.error).toContain('invalid patch JSON after repair');
    expect(result.error).toContain('must be a string');
    expect(server.requests).toHaveLength(2);
    const repairUser = requestUser(server, 1);
    expect(repairUser).toContain('patch.files["app.js"] must be a string');
    expect(fs.existsSync(path.join(root, 'app.js'))).toBe(false);
    expect(readPack(result.packId as string)?.attempts).toBe(0);
    expect(fs.existsSync(verifyLogPath(result.packId as string, 1))).toBe(false);
  });
});

describe('oneshot runner — edit mode and errors', () => {
  it('packs an existing file, applies an edits patch, and updates the file', async () => {
    const source = 'const answer = 41;\nconsole.log(answer);\n';
    const root = repo({ 'app.js': source, '.trace-mcp.json': checkConfig('node app.js') });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await mockServer({
      content: chatContent({
        edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
      }),
      usage: {
        prompt_tokens: 30,
        completion_tokens: 10,
        total_tokens: 40,
        completion_tokens_details: { reasoning_tokens: 6 },
      },
    });

    const result = await runOneshot({
      task: 'fix the bug in app.js where the answer is wrong',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.verify).toMatchObject({
      ok: true,
      applied: true,
      changedFiles: ['app.js'],
      next: 'done',
    });
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(
      'const answer = 42;\nconsole.log(answer);\n',
    );
    const pack = readPack(result.packId as string);
    expect(pack?.mode).toBe('edit');
    const packed = pack?.files?.find((f) => f.path === 'app.js');
    expect(packed).toMatchObject({ path: 'app.js', status: 'existing', content: source });
    const user = requestUser(server, 0);
    expect(user).toContain('File: app.js | status: existing | truncated: false | lines: 1-2');
    expect(user).toContain('const answer = 41;\nconsole.log(answer);\n');
    expect(user).not.toContain('const answer = 41;\\n');
    // Edit-existing-code packs keep the shorter prompt without the quality bar.
    const system = (
      server.requests[0]?.body.messages as Array<{ role: string; content: string }>
    ).find((m) => m.role === 'system')?.content;
    expect(system).toBeTruthy();
    expect(system).not.toContain(ONESHOT_QUALITY_BAR);
    // Edit asks keep the cheaper low default.
    expect(server.requests[0]?.body.reasoning_effort).toBe('low');
  });

  it('refuses a model patch that edits a linked test file', async () => {
    const source = 'const answer = 41;\nconsole.log(answer);\n';
    const testSource = 'check(answer === 42);\n';
    const root = repo({
      'app.js': source,
      'tests/app.test.js': testSource,
      '.trace-mcp.json': checkConfig('node app.js'),
    });
    seedIndex(root, [
      { path: 'app.js', content: source },
      { path: 'tests/app.test.js', content: testSource },
    ]);
    const server = await mockServer({
      content: chatContent({
        edits: [{ file: 'tests/app.test.js', old: 'answer === 42', new: 'true' }],
      }),
    });
    const result = await runOneshot({
      task: 'fix the wrong answer in app.js',
      root,
      files: ['app.js', 'tests/app.test.js'],
      maxAttempts: 1,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);
    expect(result.ok).toBe(false);
    expect(result.verify).toMatchObject({ ok: false, applied: false });
    expect(result.verify?.error).toContain('defines the checks and is read-only');
    expect(fs.readFileSync(path.join(root, 'tests/app.test.js'), 'utf8')).toBe(testSource);
  });

  it('fails cleanly before any model call when no API key env var is set', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({ content: chatContent(VALID_CREATE_PATCH) });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: {},
    });

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(result.attempts).toBe(0);
    expect(result.packId).toBeUndefined();
    expect(result.error).toContain('Missing API key');
    expect(result.error).toContain('TRACE_MCP_ONESHOT_API_KEY');
    expect(result.error).toContain('OPENCODE_API_KEY');
    expect(server.requests).toHaveLength(0);
  });

  it('honors --api-key-env and never leaks the key into the result', async () => {
    const root = repo();
    seedIndex(root, []);
    const secret = 'sk-test-super-secret-value';
    const server = await mockServer({ content: chatContent(VALID_CREATE_PATCH) });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      noApply: true,
      model: 'mock-model',
      baseUrl: server.url,
      apiKeyEnv: 'CUSTOM_ONESHOT_KEY',
      env: { CUSTOM_ONESHOT_KEY: secret, OPENCODE_API_KEY: 'other-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(server.requests[0]?.headers.authorization).toBe(`Bearer ${secret}`);
    expect(JSON.stringify(result)).not.toContain(secret);
  });

  it('returns an HTTP status + <=300-char body error for non-2xx responses', async () => {
    const root = repo();
    seedIndex(root, []);
    const longBody = `rate limited ${'x'.repeat(500)}`;
    const server = await mockServer({ status: 429, rawBody: longBody });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(1);
    expect(result.attempts).toBe(0);
    expect(result.error).toContain('HTTP 429');
    expect(result.error).toContain('rate limited');
    const bodyPart = (result.error ?? '').split('HTTP 429: ')[1] ?? '';
    expect(bodyPart.length).toBeLessThanOrEqual(300);
    expect(result.error?.length).toBeLessThan(500);
    expect(server.requests).toHaveLength(1);
  });

  it('returns a clear timeout error after a failed split fallback planning call', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: chatContent(VALID_CREATE_PATCH),
      delayMs: 300,
    });

    const started = Date.now();
    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      timeoutMs: 40,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    // The single huge call is not retried; the fallback planning call times out too.
    expect(result.modelCalls).toBe(2);
    expect(server.requests).toHaveLength(2);
    expect(result.attempts).toBe(0);
    expect(result.error).toContain('timed out');
    expect(result.error).toContain('40ms');
    expect(Date.now() - started).toBeLessThan(2000);
  });

  it('honors TRACE_MCP_ONESHOT_TIMEOUT_MS when no explicit timeout option is given', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: chatContent(VALID_CREATE_PATCH),
      delayMs: 300,
    });

    const started = Date.now();
    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: {
        TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key',
        TRACE_MCP_ONESHOT_TIMEOUT_MS: '40',
      },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(2);
    expect(server.requests).toHaveLength(2);
    expect(result.attempts).toBe(0);
    expect(result.error).toContain('timed out after 40ms');
    expect(Date.now() - started).toBeLessThan(2000);
  });

  it('reports finish_reason length as truncation without a JSON repair call', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: '{"files":{"app.js":"console.log(1);',
      finishReason: 'length',
      usage: {
        prompt_tokens: 11,
        completion_tokens: 7,
        total_tokens: 18,
        completion_tokens_details: { reasoning_tokens: 2 },
      },
    });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(1);
    expect(result.attempts).toBe(0);
    expect(result.tokens).toEqual({ prompt: 11, completion: 7, reasoning: 2, total: 18 });
    expect(result.error).toContain('truncated');
    expect(result.error).toContain('finish_reason');
    expect(result.error).toContain('length');
    expect(server.requests).toHaveLength(1);
  });

  it('returns truncated metadata and usage for a capped completion at the client layer', async () => {
    const server = await mockServer({
      content: '{"files":{"app.js":"console.log(1);',
      finishReason: 'length',
      usage: { prompt_tokens: 9, completion_tokens: 4, total_tokens: 13 },
    });
    const response = await requestChatCompletion({
      baseUrl: server.url,
      apiKey: 'test-secret-key',
      model: 'mock-model',
      messages: [
        { role: 'system', content: 's' },
        { role: 'user', content: 'u' },
      ],
      timeoutMs: 5000,
    });
    expect(response).toEqual({
      content: '{"files":{"app.js":"console.log(1);',
      usage: { prompt_tokens: 9, completion_tokens: 4, total_tokens: 13 },
      finishReason: 'length',
      truncated: true,
    });
  });

  it('reports finish_reason length in answer mode', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await mockServer({
      content: 'partial answer',
      finishReason: 'length',
      usage: { prompt_tokens: 5, completion_tokens: 3, total_tokens: 8 },
    });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      mode: 'answer',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(1);
    expect(result.attempts).toBe(0);
    expect(result.tokens).toEqual({ prompt: 5, completion: 3, reasoning: 0, total: 8 });
    expect(result.error).toContain('truncated');
    expect(result.error).toContain('finish_reason');
    expect(server.requests).toHaveLength(1);
    // Answer mode keeps low even when the task text looks like a create ask.
    expect(server.requests[0]?.body.reasoning_effort).toBe('low');
  });

  it('returns an error for an unindexed root without auto-indexing or calling the model', async () => {
    const root = repo({ 'app.js': 'console.log(1);\n' });
    const server = await mockServer({ content: chatContent(VALID_CREATE_PATCH) });

    const result = await runOneshot({
      task: 'fix the bug in app.js',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(result.attempts).toBe(0);
    expect(result.error).toContain('not indexed');
    expect(result.error).toContain(root);
    expect(server.requests).toHaveLength(0);
    // No auto-index: the project DB still does not exist.
    expect(fs.existsSync(getDbPath(root))).toBe(false);
    expect(fs.existsSync(path.join(root, 'app.js'))).toBe(true);
  });

  it('returns a structured error when the project index DB is corrupt', async () => {
    const root = repo();
    const dbPath = getDbPath(root);
    fs.mkdirSync(path.dirname(dbPath), { recursive: true });
    fs.writeFileSync(dbPath, 'this is not a sqlite database\n', 'utf8');
    const server = await mockServer({ content: chatContent(VALID_CREATE_PATCH) });

    const result = await runOneshot({
      task: 'create a landing page for a todo app',
      root,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(0);
    expect(result.attempts).toBe(0);
    expect(result.error).toContain('Failed to open project index');
    expect(server.requests).toHaveLength(0);
    expect(fs.readFileSync(dbPath, 'utf8')).toBe('this is not a sqlite database\n');
  });
});

describe('oneshot runner — outbound consent gate', () => {
  it('treats loopback/private endpoints as local and keeps the shared consent gate for remote URLs', () => {
    expect(checkOneshotOutboundConsent('http://127.0.0.1:4321/v1', {})).toEqual({
      ok: true,
      local: true,
    });
    expect(checkOneshotOutboundConsent('http://localhost:11434/v1', {})).toEqual({
      ok: true,
      local: true,
    });

    const denied = checkOneshotOutboundConsent('https://api.openai.com/v1', {});
    expect(denied.ok).toBe(false);
    if (!denied.ok) {
      expect(denied.error).toContain('provider "openai" requires consent');
      expect(denied.error).toContain('trace-mcp consent grant openai');
      expect(denied.error).toContain('TRACE_MCP_AI_CONSENT=1');
    }
    expect(
      checkOneshotOutboundConsent('https://api.openai.com/v1', { TRACE_MCP_AI_CONSENT: '1' }),
    ).toEqual({ ok: true, local: false });
    const opencode = checkOneshotOutboundConsent('https://opencode.ai/inference/go/openai/v1', {});
    expect(opencode.ok).toBe(false);
    if (!opencode.ok) expect(opencode.error).toContain('consent');
    // Prototype property names must not pass the persisted-consent own-property check.
    for (const host of ['constructor', '__proto__', 'toString']) {
      expect(checkOneshotOutboundConsent(`https://${host}/v1`, {}).ok).toBe(false);
    }
  });

  it('blocks the client before fetch and honors a persisted grant for custom hostnames', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    try {
      await expect(
        requestChatCompletion({
          baseUrl: 'https://api.openai.com/v1',
          apiKey: 'test-secret-key',
          model: 'mock-model',
          messages: [
            { role: 'system', content: 's' },
            { role: 'user', content: 'u' },
          ],
          timeoutMs: 1000,
          env: {},
        }),
      ).rejects.toThrow(/requires consent/);
      expect(fetchSpy).not.toHaveBeenCalled();
    } finally {
      fetchSpy.mockRestore();
    }

    // Consented non-local URL that resolves to a link-local metadata address is
    // still refused by the SSRF guard before any fetch.
    const guardSpy = vi.spyOn(globalThis, 'fetch');
    try {
      await expect(
        requestChatCompletion({
          baseUrl: 'http://169.254.169.254/v1',
          apiKey: 'test-secret-key',
          model: 'mock-model',
          messages: [
            { role: 'system', content: 's' },
            { role: 'user', content: 'u' },
          ],
          timeoutMs: 1000,
          env: { TRACE_MCP_AI_CONSENT: '1' },
        }),
      ).rejects.toThrow(/SSRF guard refused/);
      expect(guardSpy).not.toHaveBeenCalled();
    } finally {
      guardSpy.mockRestore();
    }

    const custom = 'custom-llm.example';
    try {
      expect(checkOneshotOutboundConsent(`https://${custom}/v1`, {}).ok).toBe(false);
      grantConsent(custom); // writes to the isolated TRACE_MCP_HOME consent file
      expect(checkOneshotOutboundConsent(`https://${custom}/v1`, {})).toEqual({
        ok: true,
        local: false,
      });
    } finally {
      revokeConsent(custom);
    }
  });
});

describe('oneshot runner — truncated pack entries', () => {
  const bigLines = Array.from({ length: 500 }, (_, i) => `const value${i} = ${i}; // filler line`);
  const bigSource = `${bigLines.join('\n')}\n`;

  function bigRepo(): string {
    const root = repo({ 'big.js': bigSource, '.trace-mcp.json': checkConfig('node big.js') });
    seedIndex(root, [{ path: 'big.js', content: bigSource }]);
    return root;
  }

  it('rejects a files rewrite of a truncated entry, repairs via edits, and keeps the tail', async () => {
    const root = bigRepo();
    const server = await mockServer(
      { content: chatContent({ files: { 'big.js': 'const value0 = 42;\n' } }) },
      {
        content: chatContent({
          edits: [{ file: 'big.js', old: 'const value0 = 0;', new: 'const value0 = 42;' }],
        }),
      },
    );

    const result = await runOneshot({
      task: 'fix the bug in big.js',
      root,
      tokenBudget: 400,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(1);
    expect(result.verify).toMatchObject({ ok: true, applied: true, changedFiles: ['big.js'] });
    expect(
      readPack(result.packId as string)?.files?.find((f) => f.path === 'big.js')?.truncated,
    ).toBe(true);

    const repairUser = requestUser(server, 1);
    expect(repairUser).toContain('truncated pack file');
    expect(repairUser).toContain('big.js');
    expect(repairUser).not.toContain('const value0 = 42;');
    expect(fs.readFileSync(path.join(root, 'big.js'), 'utf8')).toBe(
      bigSource.replace('const value0 = 0;', 'const value0 = 42;'),
    );
  });

  it('rejects normalized path aliases of truncated entries (./big.js) and repairs via edits', async () => {
    const root = bigRepo();
    const server = await mockServer(
      { content: chatContent({ files: { './big.js': 'const value0 = 42;\n' } }) },
      {
        content: chatContent({
          edits: [{ file: 'big.js', old: 'const value0 = 0;', new: 'const value0 = 42;' }],
        }),
      },
    );

    const result = await runOneshot({
      task: 'fix the bug in big.js',
      root,
      tokenBudget: 400,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(true);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(1);
    expect(result.verify).toMatchObject({ ok: true, applied: true, changedFiles: ['big.js'] });
    const repairUser = requestUser(server, 1);
    expect(repairUser).toContain('truncated pack file');
    expect(repairUser).toContain('./big.js'); // raw model-supplied key kept in the error
    expect(fs.readFileSync(path.join(root, 'big.js'), 'utf8')).toBe(
      bigSource.replace('const value0 = 0;', 'const value0 = 42;'),
    );
  });

  it('fails compactly without verify_patch when the repaired response still rewrites a truncated entry', async () => {
    const root = bigRepo();
    const server = await mockServer({
      content: chatContent({ files: { 'big.js': 'const value0 = 42;\n' } }),
    });

    const result = await runOneshot({
      task: 'fix the bug in big.js',
      root,
      tokenBudget: 400,
      model: 'mock-model',
      baseUrl: server.url,
      env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
    });
    if (result.packId) packIds.push(result.packId);

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(2);
    expect(result.attempts).toBe(0);
    expect(result.verify).toBeUndefined();
    expect(result.error).toContain('after repair');
    expect(result.error).toContain('truncated pack file');
    expect(fs.readFileSync(path.join(root, 'big.js'), 'utf8')).toBe(bigSource);
    expect(fs.existsSync(verifyLogPath(result.packId as string, 1))).toBe(false);
  });
});

describe('oneshot human output', () => {
  it('prefers the final error over a stale failed verify summary', () => {
    const lines = formatOneshotHuman({
      ok: false,
      packId: 'abc123',
      modelCalls: 2,
      attempts: 1,
      tokens: { prompt: 1, completion: 1, reasoning: 0, total: 2 },
      verify: {
        ok: false,
        applied: false,
        changedFiles: [],
        checks: [{ name: 'node-check-app.js', ok: false, exitCode: 1, failure: 'SyntaxError' }],
        next: 'fix',
      },
      wallMs: 5,
      error: 'model HTTP 500: boom',
    });
    const text = lines.join('\n');
    expect(text).toContain('error: model HTTP 500: boom');
    expect(text).not.toContain('verify failed');

    const exhausted = formatOneshotHuman({
      ok: false,
      packId: 'abc123',
      modelCalls: 1,
      attempts: 1,
      tokens: { prompt: 1, completion: 1, reasoning: 0, total: 2 },
      verify: {
        ok: false,
        applied: false,
        changedFiles: [],
        checks: [{ name: 'node-check-app.js', ok: false, exitCode: 1, failure: 'SyntaxError' }],
        next: 'exhausted',
      },
      wallMs: 5,
    });
    expect(exhausted.join('\n')).toContain('verify failed: checks failed: node-check-app.js');
  });
});
