import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import type { TraceMcpConfig } from '../../src/config.js';
import type { Store } from '../../src/db/store.js';
import type { ServerContext } from '../../src/server/types.js';
import { getTaskPack, normalizePackRelPath } from '../../src/tools/navigation/task-pack.js';
import { registerTaskContextTools } from '../../src/tools/register/navigation/task-context-tools.js';
import { TASK_PACKS_DIR, readPack } from '../../src/tools/verification/pack-store.js';
import { sha256Hex } from '../../src/tools/verification/patch-plan.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import {
  createTestStore,
  createTmpFixture,
  removeTmpDir,
  writeFixtureFile,
} from '../test-utils.js';

const dirs: string[] = [];

function tmpFixture(files: Record<string, string>): string {
  const dir = createTmpFixture(files);
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

function indexFile(store: Store, relPath: string, content: string): number {
  return store.insertFile(relPath, 'javascript', `hash-${relPath}`, content.length);
}

function indexJsSymbol(
  store: Store,
  fileId: number,
  relPath: string,
  content: string,
  needle: string,
): void {
  const start = content.indexOf(needle);
  store.insertSymbol(fileId, {
    symbolId: `${relPath}::${needle.split(' ')[0]}#function`,
    name: needle.split(' ')[0]!,
    kind: 'function',
    fqn: needle.split(' ')[0]!,
    byteStart: start,
    byteEnd: content.length,
    lineStart: 1,
    lineEnd: content.split('\n').length,
    signature: needle,
  });
}

describe('get_task_context(mode: "pack") — pack producer', () => {
  it('produces a deterministic pack with hashes, checks and persisted copy', async () => {
    const appSource = 'const answer = 41;\nconsole.log(answer);\n';
    const root = tmpFixture({
      'app.js': appSource,
      'src/util.js': 'export const add = (a, b) => a + b;\n',
    });
    const store = createTestStore();
    indexFile(store, 'app.js', appSource);
    indexFile(store, 'src/util.js', 'export const add = (a, b) => a + b;\n');

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in app.js where the answer is wrong',
    });

    expect(pack.packId).toMatch(/^[0-9a-f]{16}$/);
    expect(pack.task).toBe('fix the bug in app.js where the answer is wrong');
    expect(pack.mode).toBe('edit');
    expect(pack.root).toBe(path.resolve(root));
    expect(pack.base === null || /^[0-9a-f]{40}$/.test(pack.base)).toBe(true);
    expect(pack.maxAttempts).toBe(3);
    expect(pack.patchContract).toEqual({
      files: 'map path -> full new content (new file or full rewrite)',
      edits: 'array of {file, old, new} exact unique string replacements',
    });
    expect(pack.tokenBudget).toBe(3000);
    expect(pack.estimatedTokens).toBeGreaterThan(0);
    expect(pack.attempts).toBe(0);

    // Files sorted ascending by path.
    const paths = pack.files.map((f) => f.path);
    expect(paths).toEqual([...paths].sort());
    expect(pack.allowedPaths).toEqual(paths);

    const app = pack.files.find((f) => f.path === 'app.js')!;
    expect(app.status).toBe('existing');
    expect(app.sha256).toBe(sha256Hex(appSource));
    expect(app.content).toBe(appSource);
    expect(app.truncated).toBeUndefined();

    // Computed checks include the JS syntax check, sorted by name.
    expect(pack.checks).toEqual([
      { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 60000 },
    ]);

    // Persisted under task_packs/<packId>.json and readable back identically.
    const packFile = path.join(TASK_PACKS_DIR, `${pack.packId}.json`);
    expect(fs.existsSync(packFile)).toBe(true);
    expect(JSON.parse(fs.readFileSync(packFile, 'utf8'))).toEqual(pack);
    expect(readPack(pack.packId)).toEqual(pack);

    // Determinism: same inputs → identical pack (including packId).
    const again = await getTaskPack(store, root, {
      task: 'fix the bug in app.js where the answer is wrong',
    });
    expect(again).toEqual(pack);

    // Different task → different packId.
    const other = await getTaskPack(store, root, { task: 'fix the bug in src/util.js' });
    expect(other.packId).not.toBe(pack.packId);
    expect(other.files.map((f) => f.path)).toContain('src/util.js');
  });

  it('truncates file content to fit a small token budget and reports estimatedTokens', async () => {
    const bigLines = Array.from(
      { length: 500 },
      (_, i) => `const value${i} = ${i}; // filler line`,
    );
    const bigSource = `${bigLines.join('\n')}\n`;
    const root = tmpFixture({ 'big.js': bigSource });
    const store = createTestStore();
    indexFile(store, 'big.js', bigSource);

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in big.js',
      tokenBudget: 400,
    });
    expect(pack.tokenBudget).toBe(400);
    expect(pack.estimatedTokens).toBeLessThanOrEqual(400);
    const big = pack.files.find((f) => f.path === 'big.js')!;
    expect(big.status).toBe('existing');
    expect(big.sha256).toBe(sha256Hex(bigSource));
    expect(big.truncated).toBe(true);
    expect(big.content.length).toBeGreaterThan(0);
    expect(big.content.length).toBeLessThan(bigSource.length);
    // Line-aligned prefix.
    expect(bigSource.startsWith(big.content)).toBe(true);

    // Out-of-range budgets are clamped to [100, 30000]; default is 3000.
    const clampedHigh = await getTaskPack(store, root, {
      task: 'fix the bug in big.js',
      tokenBudget: 999_999,
    });
    expect(clampedHigh.tokenBudget).toBe(30_000);
    const clampedLow = await getTaskPack(store, root, {
      task: 'fix the bug in big.js',
      tokenBudget: 1,
    });
    expect(clampedLow.tokenBudget).toBe(100);
    // The fixed envelope alone exceeds a 100-token budget; content is dropped
    // to the smallest truncated snippet and the estimate still reflects it.
    const lowFile = clampedLow.files.find((f) => f.path === 'big.js')!;
    expect(lowFile.truncated).toBe(true);
    expect(lowFile.content.length).toBeLessThan(bigSource.length);
  });

  it('uses greenfield defaults for a create task on an empty repo', async () => {
    const root = tmpFixture({});
    const store = createTestStore();

    const pack = await getTaskPack(store, root, {
      task: 'create a landing page for a todo app',
    });

    expect(pack.mode).toBe('create');
    expect(pack.base).toBeNull();
    expect(pack.files).toEqual([
      { path: 'app.js', status: 'new', content: '' },
      { path: 'index.html', status: 'new', content: '' },
      { path: 'style.css', status: 'new', content: '' },
    ]);
    expect(pack.allowedPaths).toEqual(['app.js', 'index.html', 'style.css']);
    expect(pack.checks).toEqual([
      { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 60000 },
    ]);
    expect(pack.estimatedTokens).toBeGreaterThan(0);
    expect(readPack(pack.packId)).toEqual(pack);
  });

  it('derives new filenames from the task, and explicit files override everything', async () => {
    const root = tmpFixture({});
    const store = createTestStore();

    const mentioned = await getTaskPack(store, root, {
      task: 'create a greenfield page about.html that loads script.js',
    });
    expect(mentioned.mode).toBe('create');
    expect(mentioned.files.map((f) => f.path)).toEqual(['about.html', 'script.js']);
    expect(mentioned.files.every((f) => f.status === 'new' && f.content === '')).toBe(true);
    expect(mentioned.checks).toEqual([
      { name: 'node-check-script.js', command: ['node', '--check', 'script.js'], timeoutMs: 60000 },
    ]);

    const explicit = await getTaskPack(store, root, {
      task: 'create a greenfield page about.html',
      files: ['lib/main.js'],
    });
    expect(explicit.files).toEqual([{ path: 'lib/main.js', status: 'new', content: '' }]);
    expect(explicit.allowedPaths).toEqual(['lib/main.js']);
    expect(explicit.checks).toEqual([
      {
        name: 'node-check-lib/main.js',
        command: ['node', '--check', 'lib/main.js'],
        timeoutMs: 60000,
      },
    ]);
  });

  it('returns relevant snippets and no checks in understand mode', async () => {
    const source = `export class PaymentService {\n  charge(amount: number): Promise<Receipt> {\n    return processCharge(amount);\n  }\n}\n`;
    const root = tmpFixture({ 'src/payment.service.ts': source });
    const store = createTestStore();
    const fileId = store.insertFile('src/payment.service.ts', 'typescript', 'h-pay', source.length);
    store.insertSymbol(fileId, {
      symbolId: 'src/payment.service.ts::PaymentService#class',
      name: 'PaymentService',
      kind: 'class',
      fqn: 'PaymentService',
      byteStart: 0,
      byteEnd: source.length,
      lineStart: 1,
      lineEnd: 5,
      signature: 'class PaymentService',
    });

    const pack = await getTaskPack(store, root, {
      task: 'how does the PaymentService charge flow work',
      verifyConfig: { checks: [{ name: 'tests', command: 'npm test' }] },
    });

    expect(pack.mode).toBe('understand');
    expect(pack.checks).toEqual([]);
    const file = pack.files.find((f) => f.path === 'src/payment.service.ts')!;
    expect(file.status).toBe('existing');
    expect(file.sha256).toBe(sha256Hex(source));
    expect(file.content).toContain('PaymentService');
    expect(file.content.length).toBeGreaterThan(0);
  });

  it('merges configured checks with conservative auto-detection and respects config', async () => {
    const appSource = 'console.log(1);\n';
    const root = tmpFixture({ 'app.js': appSource });
    fs.mkdirSync(path.join(root, 'node_modules'), { recursive: true });
    fs.writeFileSync(path.join(root, 'pnpm-lock.yaml'), 'lockfileVersion: 9\n');
    fs.writeFileSync(
      path.join(root, 'package.json'),
      JSON.stringify({ scripts: { test: 'node --test', lint: 'eslint .' } }),
    );
    const store = createTestStore();
    indexFile(store, 'app.js', appSource);

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in app.js',
      verifyConfig: {
        timeout_ms: 120_000,
        checks: [
          { name: 'unit tests', command: 'npm test', timeout_ms: 30_000 },
          { name: 'node-check-app.js', command: 'custom-check' },
        ],
      } as Partial<TraceMcpConfig['verify']> as TraceMcpConfig['verify'],
    });

    expect(pack.checks).toEqual([
      { name: 'node-check-app.js', command: 'custom-check', timeoutMs: 120_000 },
      { name: 'pnpm-lint', command: 'pnpm run lint', timeoutMs: 120_000 },
      { name: 'pnpm-test', command: 'pnpm run test', timeoutMs: 120_000 },
      { name: 'unit tests', command: 'npm test', timeoutMs: 30_000 },
    ]);

    const noDetected = await getTaskPack(store, root, {
      task: 'fix the bug in app.js',
      verifyConfig: {
        run_detected: false,
        checks: [{ name: 'unit tests', command: 'npm test' }],
      } as Partial<TraceMcpConfig['verify']> as TraceMcpConfig['verify'],
    });
    expect(noDetected.checks).toEqual([
      { name: 'unit tests', command: 'npm test', timeoutMs: 60_000 },
    ]);

    const disabled = await getTaskPack(store, root, {
      task: 'fix the bug in app.js',
      verifyConfig: {
        enabled: false,
        checks: [{ name: 'unit tests', command: 'npm test' }],
      } as Partial<TraceMcpConfig['verify']> as TraceMcpConfig['verify'],
    });
    expect(disabled.checks).toEqual([]);
  });

  it('rejects unsafe explicit files entries', async () => {
    const root = tmpFixture({});
    const store = createTestStore();
    await expect(
      getTaskPack(store, root, { task: 'create a page', files: ['../evil.js'] }),
    ).rejects.toThrow(/invalid files entry/);
    expect(normalizePackRelPath('../evil.js')).toBeNull();
    expect(normalizePackRelPath('./src//a.js')).toBe('src/a.js');
  });

  it('round-trips with verify_patch: patch applies after checks pass', async () => {
    const appSource = 'const answer = 41;\nconsole.log(answer);\n';
    const root = tmpFixture({ 'app.js': appSource });
    const store = createTestStore();
    indexFile(store, 'app.js', appSource);

    const pack = await getTaskPack(store, root, { task: 'fix the bug in app.js' });
    expect(pack.mode).toBe('edit');
    expect(pack.checks.length).toBeGreaterThan(0);

    const result = await verifyPatch(
      {
        packId: pack.packId,
        patch: {
          edits: [{ file: 'app.js', old: 'const answer = 41;', new: 'const answer = 42;' }],
        },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: {} } as never },
    );
    expect(result.ok).toBe(true);
    expect(result.applied).toBe(true);
    expect(result.next).toBe('done');
    expect(result.attempt).toBe(1);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe(
      'const answer = 42;\nconsole.log(answer);\n',
    );
    // Persisted attempt counter moves off zero.
    expect(readPack(pack.packId)?.attempts).toBe(1);
  });

  it('never exposes sensitive, env, gitignored, untracked or escaping symlink files in the pack', async () => {
    const outside = createTmpFixture({ 'outside.js': 'export const leaked = "outside-secret";\n' });
    dirs.push(outside);
    const appSource = 'console.log(1);\n';
    const root = tmpFixture({
      '.env': 'API_TOKEN=super-secret-env\n',
      'app.js': appSource,
    });
    fs.writeFileSync(path.join(root, 'credentials.json'), '{"password":"super-secret-cred"}\n');
    fs.mkdirSync(path.join(root, 'secrets'), { recursive: true });
    fs.writeFileSync(path.join(root, 'secrets/db.yaml'), 'password: super-secret-yaml\n');
    fs.writeFileSync(path.join(root, 'ignored.js'), 'const ignored = "secret-ignored";\n');
    fs.writeFileSync(path.join(root, 'untracked.js'), 'const untracked = "secret-untracked";\n');
    fs.symlinkSync(path.join(outside, 'outside.js'), path.join(root, 'link.js'));

    const store = createTestStore();
    indexFile(store, 'app.js', appSource);
    store.insertFile('.env', 'env', 'hash-env', 27);
    const ignoredId = indexFile(store, 'ignored.js', 'const ignored = "secret-ignored";\n');
    store.updateFileGitignored(ignoredId, true);
    // Even if a stale row exists for a symlink, it must not be read.
    indexFile(store, 'link.js', 'export const leaked = "outside-secret";\n');

    const task =
      'fix the bug in app.js and update .env credentials.json secrets/db.yaml ignored.js untracked.js link.js';
    const explicit = await getTaskPack(store, root, {
      task,
      files: [
        '.env',
        'credentials.json',
        'secrets/db.yaml',
        'ignored.js',
        'untracked.js',
        'link.js',
        'app.js',
      ],
    });
    expect(explicit.files.map((f) => f.path)).toEqual(['app.js']);
    expect(explicit.allowedPaths).toEqual(['app.js']);
    expect(explicit.checks).toEqual([
      { name: 'node-check-app.js', command: ['node', '--check', 'app.js'], timeoutMs: 60000 },
    ]);
    const rendered = JSON.stringify(explicit);
    for (const secret of [
      'super-secret-env',
      'super-secret-cred',
      'super-secret-yaml',
      'secret-ignored',
      'secret-untracked',
      'outside-secret',
    ]) {
      expect(rendered).not.toContain(secret);
    }

    // Task-hint-only ranking must apply the same guard (no explicit files).
    const hinted = await getTaskPack(store, root, { task });
    expect(hinted.files.map((f) => f.path)).toEqual(['app.js']);
    expect(JSON.stringify(hinted)).not.toContain('super-secret');
  });

  it('never labels an existing path as new in create mode and rejects gitignored indexed files', async () => {
    const serverSource = 'function route() { return 1; }\n';
    const htmlSource = '<!doctype html>\n';
    const root = tmpFixture({ 'src/server.js': serverSource, 'index.html': htmlSource });
    fs.writeFileSync(path.join(root, 'untracked.js'), 'console.log("untracked");\n');
    fs.writeFileSync(path.join(root, 'ignored.js'), 'console.log("ignored");\n');
    const store = createTestStore();
    indexFile(store, 'src/server.js', serverSource);
    indexFile(store, 'index.html', htmlSource);
    const ignoredId = indexFile(store, 'ignored.js', 'console.log("ignored");\n');
    store.updateFileGitignored(ignoredId, true);

    const pack = await getTaskPack(store, root, {
      task: 'create a new route in src/server.js',
      files: ['src/server.js', 'index.html', 'app.js', 'untracked.js', 'ignored.js'],
    });
    expect(pack.mode).toBe('create');
    expect(pack.allowedPaths).toEqual(['app.js', 'index.html', 'src/server.js']);
    const byPath = new Map(pack.files.map((f) => [f.path, f]));
    expect(byPath.get('src/server.js')).toEqual({
      path: 'src/server.js',
      status: 'existing',
      sha256: sha256Hex(serverSource),
      content: serverSource,
    });
    expect(byPath.get('index.html')).toEqual({
      path: 'index.html',
      status: 'existing',
      sha256: sha256Hex(htmlSource),
      content: htmlSource,
    });
    expect(byPath.get('app.js')).toEqual({ path: 'app.js', status: 'new', content: '' });
    expect(byPath.has('untracked.js')).toBe(false);
    expect(byPath.has('ignored.js')).toBe(false);

    // Greenfield defaults colliding with existing files become `existing`.
    const green = await getTaskPack(store, root, { task: 'create a landing page' });
    expect(green.mode).toBe('create');
    expect(green.files.map((f) => f.path)).toEqual(['app.js', 'index.html', 'style.css']);
    const greenHtml = green.files.find((f) => f.path === 'index.html')!;
    expect(greenHtml.status).toBe('existing');
    expect(greenHtml.sha256).toBe(sha256Hex(htmlSource));
    expect(green.files.find((f) => f.path === 'app.js')?.status).toBe('new');

    // The pack is not stale: verify_patch applies a new-file write on pass.
    const result = await verifyPatch(
      {
        packId: pack.packId,
        patch: { files: { 'app.js': 'console.log(2);\n' } },
        applyOnPass: true,
      },
      { projectRoot: root, config: { verify: {} } as never },
    );
    expect(result.ok).toBe(true);
    expect(result.applied).toBe(true);
    expect(fs.readFileSync(path.join(root, 'app.js'), 'utf8')).toBe('console.log(2);\n');
  });

  it('exposes mode/files on the registered get_task_context tool and returns pack JSON', async () => {
    const root = tmpFixture({});
    const store = createTestStore();
    let handler:
      | ((args: Record<string, unknown>) => Promise<{ content: Array<{ text: string }> }>)
      | null = null;
    let description = '';
    let schemaKeys: string[] = [];
    const fakeServer = {
      tool: (_name: string, desc: string, schema: Record<string, unknown>, h: never) => {
        description = desc;
        schemaKeys = Object.keys(schema);
        handler = h;
      },
    };
    const ctx = {
      store,
      projectRoot: root,
      config: { verify: {} },
      jh: (_tool: string, value: unknown) => JSON.stringify(value),
      savings: { getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }) },
      vectorStore: null,
      embeddingService: null,
    } as unknown as ServerContext;
    registerTaskContextTools(fakeServer as unknown as McpServer, ctx);
    expect(schemaKeys).toContain('mode');
    expect(schemaKeys).toContain('files');
    expect(description).toContain('mode:"pack"');

    writeFixtureFile(root, 'keep.txt', 'x');
    const response = await handler!({
      task: 'create a greenfield landing page',
      mode: 'pack',
      token_budget: 500,
    });
    const pack = JSON.parse(response.content[0]!.text) as Record<string, unknown>;
    expect(pack.mode).toBe('create');
    expect(pack.tokenBudget).toBe(500);
    expect(pack.packId).toMatch(/^[0-9a-f]{16}$/);
    expect(Object.keys(pack)).toContain('base');
    expect(pack._hints).toBeUndefined();
  });
});
