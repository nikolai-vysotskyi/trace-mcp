import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import {
  OneshotModelError,
  buildSplitFileUserMessage,
  generateSplitFiles,
  isMultiFileCreatePack,
  isTimeoutOrGatewayError,
  parseSplitPlan,
  resolveOneshotFileConcurrency,
  runOneshot,
  type OneshotResult,
  type SplitPlan,
} from '../../src/oneshot/index.js';
import type { TaskPackOutput } from '../../src/tools/navigation/task-pack.js';
import { cleanupDir, cleanupPacks, makeRepo, seedIndex } from './helpers.js';
import {
  startMockChatServer,
  type MockChatRequest,
  type MockChatServer,
  type MockReply,
} from './mock-server.js';

const dirs: string[] = [];
const packIds: string[] = [];
const servers: MockChatServer[] = [];

afterEach(async () => {
  for (const server of servers.splice(0)) await server.close();
  cleanupPacks(packIds);
  for (const dir of dirs.splice(0)) cleanupDir(dir);
});

function repo(files: Record<string, string> = {}): string {
  const root = makeRepo(files);
  dirs.push(root);
  return root;
}

const PLAN: SplitPlan = {
  files: [
    { path: 'index.html', role: 'Markup shell with #app and #status', maxChars: 4000 },
    { path: 'style.css', role: 'Page styles for #app', maxChars: 3000 },
    { path: 'app.js', role: 'Behaviour with window.AppState', maxChars: 5000 },
  ],
  contract:
    'Contract: main#app and p#status exist; window.AppState = { ready: boolean }; ' +
    'no external assets; each file keeps to its own role.',
};

const FILES: Record<string, string> = {
  'index.html':
    '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Todos</title></head>' +
    '<body><main id="app"><h1>Todos</h1>' +
    '<p id="status">Keep track of the tasks you need to get done today.</p>' +
    '<button type="button" aria-label="Add a task">Add</button></main>' +
    '<script src="app.js"></script></body></html>\n',
  'style.css': '#app { margin: 0; font-family: sans-serif; }\n',
  'app.js': "window.AppState = { ready: true };\nconsole.log('split app');\n",
};

function systemOf(request: MockChatRequest): string {
  const messages = (request.body.messages ?? []) as Array<{ role: string; content: string }>;
  return messages.find((message) => message.role === 'system')?.content ?? '';
}

function userOf(request: MockChatRequest): string {
  const messages = (request.body.messages ?? []) as Array<{ role: string; content: string }>;
  return messages.find((message) => message.role === 'user')?.content ?? '';
}

function isPlannerRequest(request: MockChatRequest): boolean {
  return systemOf(request).includes('Plan a small multi-file implementation');
}

function fileFromUser(user: string): string | undefined {
  const match = /Your file: ([^\n]+)\n/.exec(user);
  return match?.[1]?.trim();
}

function isFileRequest(request: MockChatRequest): boolean {
  return fileFromUser(userOf(request)) !== undefined;
}

function filePatch(file: string, content: string): MockReply {
  return {
    content: JSON.stringify({ files: { [file]: content }, edits: [] }),
    usage: { prompt_tokens: 10, completion_tokens: 20, total_tokens: 30 },
  };
}

function planReply(plan: SplitPlan = PLAN): MockReply {
  return {
    content: JSON.stringify(plan),
    usage: { prompt_tokens: 5, completion_tokens: 5, total_tokens: 10 },
  };
}

function splitResponder(overrides?: {
  onSingle?: (request: MockChatRequest) => MockReply | undefined;
  onFile?: (request: MockChatRequest, file: string) => MockReply | undefined;
}): (request: MockChatRequest, index: number) => MockReply {
  return (request: MockChatRequest) => {
    if (isPlannerRequest(request)) return planReply();
    if (isFileRequest(request)) {
      const file = fileFromUser(userOf(request)) as string;
      const override = overrides?.onFile?.(request, file);
      if (override) return override;
      return filePatch(file, FILES[file] ?? `// ${file}\n`);
    }
    return (
      overrides?.onSingle?.(request) ?? {
        content: JSON.stringify({ files: FILES, edits: [] }),
      }
    );
  };
}

async function startServer(
  responder: (request: MockChatRequest, index: number) => MockReply,
): Promise<MockChatServer> {
  const server = await startMockChatServer(responder);
  servers.push(server);
  return server;
}

function trackResult(result: OneshotResult): OneshotResult {
  if (result.packId) packIds.push(result.packId);
  return result;
}

describe('oneshot split mode — contract + parallel files', () => {
  it('plans a contract, writes each file in its own call, and applies them', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startServer(splitResponder());

    const result = trackResult(
      await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        splitFiles: true,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result).toMatchObject({
      ok: true,
      modelCalls: 4,
      attempts: 1,
      split: { mode: 'initial', files: ['app.js', 'index.html', 'style.css'] },
    });
    expect(result.verify).toMatchObject({ ok: true, applied: true, next: 'done' });
    expect(result.verify?.changedFiles).toEqual(['app.js', 'index.html', 'style.css']);
    for (const [rel, content] of Object.entries(FILES)) {
      expect(fs.readFileSync(path.join(root, rel), 'utf8')).toBe(content);
    }

    expect(server.requests).toHaveLength(4);
    expect(isPlannerRequest(server.requests[0] as MockChatRequest)).toBe(true);
    const fileRequests = server.requests.filter(isFileRequest);
    expect(fileRequests).toHaveLength(3);
    for (const request of fileRequests) {
      const user = userOf(request);
      const file = fileFromUser(user) as string;
      expect(user).toContain(PLAN.contract);
      expect(user).toContain(`Your file: ${file}`);
      expect(user).toContain(PLAN.files.find((entry) => entry.path === file)?.role as string);
      expect(user).toContain(`Write ONLY the file \`${file}\``);
      expect(systemOf(request)).toContain('ONE file of a multi-file task');
      // Default streaming is preserved for split calls too.
      expect(request.body.stream).toBe(true);
      expect(request.body.stream_options).toEqual({ include_usage: true });
    }
  });

  it('respects --no-stream on every split call', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startServer(splitResponder());

    const result = trackResult(
      await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        splitFiles: true,
        noStream: true,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result.ok).toBe(true);
    expect(server.requests).toHaveLength(4);
    for (const request of server.requests) {
      expect('stream' in request.body).toBe(false);
      expect('stream_options' in request.body).toBe(false);
    }
  });

  it('bounds per-file concurrency and clamps the option to 2-4', async () => {
    const files = ['a.js', 'b.js', 'c.js', 'd.js', 'e.js'];
    const plan: SplitPlan = {
      files: files.map((file) => ({ path: file, role: `role of ${file}`, maxChars: 1000 })),
      contract: 'Shared contract: window.App = {}; every file exports one helper.',
    };
    const pack = {
      mode: 'create',
      files: files.map((file) => ({ path: file, status: 'new', content: '' })),
      allowedPaths: ['*', ...files],
    } as unknown as TaskPackOutput;

    let active = 0;
    let maxActive = 0;
    const result = await generateSplitFiles({
      task: 'create a small app with five modules',
      pack,
      concurrency: 10,
      callModel: async (system, user) => {
        if (system.includes('Plan a small multi-file implementation')) {
          return { content: JSON.stringify(plan), usage: undefined, truncated: false };
        }
        active += 1;
        maxActive = Math.max(maxActive, active);
        await new Promise((resolve) => setTimeout(resolve, 25));
        active -= 1;
        const file = fileFromUser(user) as string;
        return {
          content: JSON.stringify({ files: { [file]: `// ${file}\n` }, edits: [] }),
          usage: undefined,
          truncated: false,
        };
      },
    });

    expect(result.ok).toBe(true);
    expect(maxActive).toBe(4);
    expect(result.files.size).toBe(5);
    expect(resolveOneshotFileConcurrency(undefined)).toBe(3);
    expect(resolveOneshotFileConcurrency(1)).toBe(2);
    expect(resolveOneshotFileConcurrency(9)).toBe(4);
    expect(resolveOneshotFileConcurrency('3')).toBe(3);
    expect(resolveOneshotFileConcurrency('nope')).toBe(3);
  });

  it('returns a clear error for split mode on an edit pack', async () => {
    const source = 'const value = 1;\n';
    const root = repo({ 'app.js': source });
    seedIndex(root, [{ path: 'app.js', content: source }]);
    const server = await startServer(() => ({ content: JSON.stringify({ files: FILES }) }));

    const result = trackResult(
      await runOneshot({
        task: 'fix the value in app.js',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        splitFiles: true,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result.ok).toBe(false);
    expect(result.error).toContain('--split-files requires a create-mode patch pack');
    expect(result.modelCalls).toBe(0);
    expect(server.requests).toHaveLength(0);
  });
});

describe('oneshot split mode — automatic fallback after timeout/504', () => {
  it('switches a 504 single call to contract + parallel files without retrying it', async () => {
    const root = repo();
    seedIndex(root, []);
    let singleCalls = 0;
    const server = await startServer(
      splitResponder({
        onSingle: () => {
          singleCalls += 1;
          return {
            status: 504,
            rawBody: 'Upstream request failed: Endpoint timed out',
          };
        },
      }),
    );

    const result = trackResult(
      await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result).toMatchObject({
      ok: true,
      modelCalls: 5,
      attempts: 1,
      split: { mode: 'fallback', files: ['app.js', 'index.html', 'style.css'] },
    });
    expect(singleCalls).toBe(1);
    expect(server.requests).toHaveLength(5);
    expect(isPlannerRequest(server.requests[0] as MockChatRequest)).toBe(false);
    expect(isPlannerRequest(server.requests[1] as MockChatRequest)).toBe(true);
    expect(server.requests.filter(isFileRequest)).toHaveLength(3);
    for (const [rel, content] of Object.entries(FILES)) {
      expect(fs.readFileSync(path.join(root, rel), 'utf8')).toBe(content);
    }
  });

  it('switches a local timeout to the split path, keeping the single call one try', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startServer(
      splitResponder({
        onSingle: () => ({
          delayMs: 200,
          content: JSON.stringify({ files: FILES, edits: [] }),
        }),
      }),
    );

    const started = Date.now();
    const result = trackResult(
      await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        timeoutMs: 60,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result).toMatchObject({ ok: true, split: { mode: 'fallback' } });
    expect(result.modelCalls).toBe(5);
    expect(Date.now() - started).toBeLessThan(3000);
    expect(
      server.requests.filter((request) => !isPlannerRequest(request) && !isFileRequest(request)),
    ).toHaveLength(1);
  });

  it('can disable the automatic fallback with splitFallback: false', async () => {
    const root = repo();
    seedIndex(root, []);
    const server = await startServer(
      splitResponder({
        onSingle: () => ({
          status: 504,
          rawBody: 'Upstream request failed: Endpoint timed out',
        }),
      }),
    );

    const result = trackResult(
      await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        splitFallback: false,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result.ok).toBe(false);
    expect(result.modelCalls).toBe(1);
    expect(server.requests).toHaveLength(1);
    expect(result.error).toContain('HTTP 504');
    expect(result.split).toBeUndefined();
  });
});

describe('oneshot split mode — part splitting keeps other files', () => {
  it('splits only the failed file into parts and keeps files already received', async () => {
    const root = repo();
    seedIndex(root, []);
    const calls = { index: 0, style: 0, appWhole: 0, appPart1: 0, appPart2: 0 };
    let appPartsUser = '';
    const server = await startServer(
      splitResponder({
        onFile: (request, file) => {
          const user = userOf(request);
          if (file === 'index.html') {
            calls.index += 1;
            return filePatch(file, FILES[file] as string);
          }
          if (file === 'style.css') {
            calls.style += 1;
            return filePatch(file, FILES[file] as string);
          }
          if (file === 'app.js') {
            if (user.includes('Write ONLY part 1 of 2')) {
              calls.appPart1 += 1;
              return filePatch(file, 'window.AppState = {\n');
            }
            if (user.includes('Write ONLY part 2 of 2')) {
              calls.appPart2 += 1;
              appPartsUser = user;
              return filePatch(file, '  ready: true\n};\n');
            }
            calls.appWhole += 1;
            return { status: 504, rawBody: 'Upstream request failed: Endpoint timed out' };
          }
          return undefined;
        },
      }),
    );

    const result = trackResult(
      await runOneshot({
        task: 'create a landing page for a todo app',
        root,
        model: 'mock-model',
        baseUrl: server.url,
        splitFiles: true,
        env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
      }),
    );

    expect(result.ok).toBe(true);
    expect(result.split).toEqual({
      mode: 'initial',
      files: ['app.js', 'index.html', 'style.css'],
      parts: { 'app.js': 2 },
    });
    expect(calls).toEqual({ index: 1, style: 1, appWhole: 1, appPart1: 1, appPart2: 1 });
    expect(server.requests).toHaveLength(6);
    const app = fs.readFileSync(path.join(root, 'app.js'), 'utf8');
    expect(app).toBe('window.AppState = {\n  ready: true\n};\n');
    expect(appPartsUser).toContain('The previous part ended with');
    expect(appPartsUser).toContain('window.AppState = {');
  });

  it('doubles the part count when a part also times out, then stops at the max', async () => {
    const pack = {
      mode: 'create',
      files: [],
      allowedPaths: ['*', 'app.js'],
    } as unknown as TaskPackOutput;
    const plan: SplitPlan = {
      files: [{ path: 'app.js', role: 'the whole app', maxChars: 2000 }],
      contract: 'Contract: window.App = {};',
    };
    const partPrompts: string[] = [];
    const result = await generateSplitFiles({
      task: 'create app.js',
      pack,
      callModel: async (system, user) => {
        if (system.includes('Plan a small multi-file implementation')) {
          return { content: JSON.stringify(plan), usage: undefined, truncated: false };
        }
        const match = /Write ONLY part (\d+) of (\d+)/.exec(user);
        if (match) partPrompts.push(match[0]);
        if (!match) {
          throw new OneshotModelError('model HTTP 504: Endpoint timed out');
        }
        if (Number(match[2]) === 2 && Number(match[1]) === 2) {
          throw new OneshotModelError('model HTTP 504: Endpoint timed out');
        }
        return {
          content: JSON.stringify({
            files: { 'app.js': `// piece ${match[1]} of ${match[2]}\n` },
            edits: [],
          }),
          usage: undefined,
          truncated: false,
        };
      },
    });

    expect(result.ok).toBe(true);
    expect(result.parts).toEqual({ 'app.js': 4 });
    expect(result.files.get('app.js')).toBe(
      '// piece 1 of 4\n// piece 2 of 4\n// piece 3 of 4\n// piece 4 of 4\n',
    );
    expect(partPrompts).toEqual([
      'Write ONLY part 1 of 2',
      'Write ONLY part 2 of 2',
      'Write ONLY part 1 of 4',
      'Write ONLY part 2 of 4',
      'Write ONLY part 3 of 4',
      'Write ONLY part 4 of 4',
    ]);
  });

  it('stops splitting a file at 4 parts and reports which files were kept', async () => {
    const pack = {
      mode: 'create',
      files: [],
      allowedPaths: ['*', 'index.html', 'app.js'],
    } as unknown as TaskPackOutput;
    const plan: SplitPlan = {
      files: [
        { path: 'index.html', role: 'markup', maxChars: 1000 },
        { path: 'app.js', role: 'the whole app', maxChars: 1000 },
      ],
      contract: 'Contract: main#app; window.App = {};',
    };
    const result = await generateSplitFiles({
      task: 'create index.html and app.js',
      pack,
      callModel: async (system, user) => {
        if (system.includes('Plan a small multi-file implementation')) {
          return { content: JSON.stringify(plan), usage: undefined, truncated: false };
        }
        const file = fileFromUser(user) as string;
        if (file === 'index.html') {
          return {
            content: JSON.stringify({ files: { 'index.html': '<main id="app"></main>\n' } }),
            usage: undefined,
            truncated: false,
          };
        }
        throw new OneshotModelError('model HTTP 504: Endpoint timed out');
      },
    });

    expect(result.ok).toBe(false);
    expect(result.error).toContain('app.js');
    expect(result.error).toContain('still failing at 4 parts');
    expect(result.error).toContain('kept already received: index.html');
    expect(result.files.get('index.html')).toBe('<main id="app"></main>\n');
  });
});

describe('oneshot split mode — truncated pack safety', () => {
  it('never generates a complete-file rewrite for a truncated pack path', async () => {
    const pack = {
      mode: 'create',
      files: [
        { path: 'index.html', status: 'existing', content: '<old tail clipped', truncated: true },
        { path: 'app.js', status: 'new', content: '' },
      ],
      allowedPaths: ['*', 'index.html', 'app.js'],
    } as unknown as TaskPackOutput;
    const plan: SplitPlan = {
      files: [
        { path: 'index.html', role: 'page markup', maxChars: 1000 },
        { path: 'app.js', role: 'page logic', maxChars: 1000 },
      ],
      contract: 'Contract: main#app; app.js loads.',
    };
    const prompts: string[] = [];
    const result = await generateSplitFiles({
      task: 'create a page',
      pack,
      callModel: async (system, user) => {
        if (system.includes('Plan a small multi-file implementation')) {
          return { content: JSON.stringify(plan), usage: undefined, truncated: false };
        }
        prompts.push(user);
        const file = fileFromUser(user) as string;
        return {
          content: JSON.stringify({ files: { [file]: `// new ${file}\n` }, edits: [] }),
          usage: undefined,
          truncated: false,
        };
      },
    });

    expect(result.ok).toBe(true);
    expect(result.files.has('index.html')).toBe(false);
    expect(result.files.get('app.js')).toBe('// new app.js\n');
    expect(result.plan?.files.map((file) => file.path)).toEqual(['app.js']);
    expect(prompts).toHaveLength(1);
    expect(prompts[0]).not.toContain('Your file: index.html');
  });

  it.each(['initial', 'fallback'] as const)(
    'keeps an existing truncated pack file untouched in the %s split branch',
    async (mode) => {
      const existingIndex =
        '<!doctype html>\n<html lang="en"><head><meta charset="utf-8"><title>Todos</title></head>' +
        '<body><main id="app"><h1>Todos</h1>' +
        '<p>Keep track of the tasks you need to get done today.</p>' +
        `<p>${'existing page text '.repeat(120)}</p>` +
        '<button type="button" aria-label="Add a task">Add</button></main>' +
        '<script src="app.js"></script></body></html>\n';
      const root = repo({ 'index.html': existingIndex });
      seedIndex(root, [{ path: 'index.html', content: existingIndex, language: 'html' }]);
      let indexRequested = 0;
      const server = await startServer(
        splitResponder({
          onSingle: () => ({
            status: 504,
            rawBody: 'Upstream request failed: Endpoint timed out',
          }),
          onFile: (_request, file) => {
            if (file === 'index.html') {
              indexRequested += 1;
              return filePatch(file, '<p>invented replacement</p>\n');
            }
            return filePatch(file, FILES[file] as string);
          },
        }),
      );

      const result = trackResult(
        await runOneshot({
          task: 'create a landing page for a todo app',
          root,
          model: 'mock-model',
          baseUrl: server.url,
          tokenBudget: 100,
          splitFiles: mode === 'initial',
          env: { TRACE_MCP_ONESHOT_API_KEY: 'test-secret-key' },
        }),
      );

      expect(result.ok).toBe(true);
      expect(indexRequested).toBe(0);
      expect(result.split?.files).toEqual(['app.js', 'style.css']);
      expect(fs.readFileSync(path.join(root, 'index.html'), 'utf8')).toBe(existingIndex);
    },
  );
});

describe('oneshot split plan parsing and helpers', () => {
  it('parses fenced and object-map plan shapes, defaults role and size limit', () => {
    const fenced = parseSplitPlan(
      '```json\n' +
        JSON.stringify({
          files: [{ path: './a.js', role: 'a', maxChars: 5000 }, { path: 'b.css' }],
          contract: 'shared ids',
        }) +
        '\n```',
    );
    expect(fenced).toMatchObject({
      ok: true,
      plan: {
        contract: 'shared ids',
        files: [
          { path: 'a.js', role: 'a', maxChars: 5000 },
          { path: 'b.css', role: 'Implement b.css as required by the task and contract.' },
        ],
      },
    });
    const mapped = parseSplitPlan(
      JSON.stringify({
        files: { 'index.html': 'markup', 'app.js': { role: 'logic', maxChars: '9000' } },
        contract: { ids: ['app'] },
      }),
    );
    expect(mapped.ok).toBe(true);
    if (mapped.ok) {
      expect(mapped.plan.files).toEqual([
        { path: 'index.html', role: 'markup' },
        { path: 'app.js', role: 'logic', maxChars: 9000 },
      ]);
      expect(mapped.plan.contract).toBe('{"ids":["app"]}');
    }
  });

  it('rejects plans with no files, duplicate paths, unsafe paths, or no contract', () => {
    const bad = (value: unknown) => parseSplitPlan(JSON.stringify(value));
    expect(bad({ files: [], contract: 'x' })).toMatchObject({ ok: false });
    expect(
      bad({
        files: [
          { path: 'a.js', role: 'a' },
          { path: './a.js', role: 'again' },
        ],
        contract: 'x',
      }),
    ).toMatchObject({ ok: false, error: expect.stringContaining('duplicate') });
    expect(bad({ files: [{ path: '../a.js', role: 'a' }], contract: 'x' })).toMatchObject({
      ok: false,
      error: expect.stringContaining('safe relative path'),
    });
    expect(bad({ files: [{ path: 'a.js', role: 'a' }] })).toMatchObject({
      ok: false,
      error: expect.stringContaining('contract'),
    });
    expect(parseSplitPlan('not json')).toMatchObject({ ok: false });
  });

  it('detects timeout/gateway errors and multi-file create packs', () => {
    expect(
      isTimeoutOrGatewayError(new OneshotModelError('model request timed out after 40ms')),
    ).toBe(true);
    expect(
      isTimeoutOrGatewayError(
        new OneshotModelError('model HTTP 504: Upstream request failed: Endpoint timed out'),
      ),
    ).toBe(true);
    expect(isTimeoutOrGatewayError(new OneshotModelError('model HTTP 429: rate limited'))).toBe(
      false,
    );
    expect(
      isMultiFileCreatePack({
        mode: 'create',
        files: [{ path: 'index.html' }, { path: 'app.js' }] as never,
        allowedPaths: ['*', 'index.html', 'app.js'],
      }),
    ).toBe(true);
    expect(
      isMultiFileCreatePack({
        mode: 'create',
        files: [{ path: 'app.js' }] as never,
        allowedPaths: ['*', 'app.js'],
      }),
    ).toBe(false);
    expect(
      isMultiFileCreatePack({
        mode: 'edit',
        files: [{ path: 'index.html' }, { path: 'app.js' }] as never,
        allowedPaths: ['index.html', 'app.js'],
      }),
    ).toBe(false);
  });

  it('puts the contract, peer roles and own role in every file prompt', () => {
    const pack = {
      mode: 'create',
      files: [{ path: 'index.html', status: 'new', content: '' }],
      allowedPaths: ['*', 'index.html', 'app.js'],
    } as unknown as TaskPackOutput;
    const plan: SplitPlan = {
      files: [
        { path: 'index.html', role: 'markup', maxChars: 2000 },
        { path: 'app.js', role: 'logic', maxChars: 3000 },
      ],
      contract: 'Shared #app and window.App',
    };
    const prompt = buildSplitFileUserMessage({
      task: 'make app',
      pack,
      plan,
      file: plan.files[0] as (typeof plan.files)[number],
    });
    expect(prompt).toContain('Task:\nmake app');
    expect(prompt).toContain('Shared #app and window.App');
    expect(prompt).toContain('- app.js: logic (<= 3000 chars)');
    expect(prompt).toContain('Your file: index.html');
    expect(prompt).toContain('keep the complete file under 2000 characters');
    expect(prompt).toContain('{"files":{"index.html":"complete content of index.html"}');
  });
});
