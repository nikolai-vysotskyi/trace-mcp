import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import type { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { loadConfig, type TraceMcpConfig } from '../../src/config.js';
import type { Store } from '../../src/db/store.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { LaravelPlugin } from '../../src/indexer/plugins/integration/framework/laravel/index.js';
import { PhpLanguagePlugin } from '../../src/indexer/plugins/language/php/index.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import type { ServerContext } from '../../src/server/types.js';
import { getTaskPack, normalizePackRelPath } from '../../src/tools/navigation/task-pack.js';
import { registerTaskContextTools } from '../../src/tools/register/navigation/task-context-tools.js';
import { TASK_PACKS_DIR, readPack } from '../../src/tools/verification/pack-store.js';
import { sha256Hex } from '../../src/tools/verification/patch-plan.js';
import { verifyPatch } from '../../src/tools/verification/verify-patch.js';
import {
  createTestStore,
  createTmpDir,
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
    expect(pack.tokenBudget).toBe(16_000);
    expect(pack.estimatedTokens).toBeGreaterThan(0);
    expect(pack.attempts).toBe(0);

    // Files are emitted in rank order (task-named file first), not alphabetically.
    const paths = pack.files.map((f) => f.path);
    expect(paths[0]).toBe('app.js');
    expect(pack.allowedPaths).toEqual(paths);

    const app = pack.files.find((f) => f.path === 'app.js')!;
    expect(app.status).toBe('existing');
    expect(app.sha256).toBe(sha256Hex(appSource));
    expect(app.content).toBe(appSource);
    expect(app.truncated).toBeUndefined();

    // Per-file syntax checks are NOT baked into the pack: verify_patch
    // auto-detects them for changed files only.
    expect(pack.checks).toEqual([]);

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
    // Truncated content is a structural summary, not a raw file prefix:
    // outline metadata plus comment-stripped code that keeps source lines.
    expect(big.content.startsWith('[file 500 lines,')).toBe(true);
    expect(big.content).toContain('const value0 = 0;');

    // Out-of-range budgets are clamped to [100, 30000].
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
    // The fixed envelope alone exceeds a 100-token budget; a truncated file
    // still gets a minimal non-empty head snippet and the estimate reflects it.
    const lowFile = clampedLow.files.find((f) => f.path === 'big.js')!;
    expect(lowFile.truncated).toBe(true);
    expect(lowFile.content.length).toBeGreaterThan(0);
    expect(lowFile.content.length).toBeLessThan(bigSource.length);
  });

  it('uses greenfield defaults for a create task on an empty repo', async () => {
    const root = tmpFixture({});
    const store = createTestStore();

    const pack = await getTaskPack(store, root, {
      task: 'create a landing page for a todo app',
    });

    expect(pack.mode).toBe('create');
    expect(pack.tokenBudget).toBe(3000);
    expect(pack.base).toBeNull();
    expect(pack.files).toEqual([
      { path: 'app.js', status: 'new', content: '', optional: true },
      { path: 'index.html', status: 'new', content: '', optional: true },
      { path: 'style.css', status: 'new', content: '', optional: true },
    ]);
    expect(pack.allowedPaths).toEqual(['*', 'app.js', 'index.html', 'style.css']);
    // Greenfield stays on the small default and defers syntax checks to
    // verify_patch (new files still get node --check for changed files).
    expect(pack.checks).toEqual([]);
    expect(pack.estimatedTokens).toBeGreaterThan(0);
    expect(readPack(pack.packId)).toEqual(pack);
  });

  it('distinguishes new builds from docs explanations and existing-app builds', async () => {
    const docsRoot = tmpFixture({
      'AGENTS.md': '# instructions\n',
      'CLAUDE.md': '# agent rules\n',
      'README.md': '# project\n',
      LICENSE: 'MIT\n',
      '.gitignore': 'node_modules\n',
      'docs/notes.txt': 'scratch notes\n',
    });
    const docsStore = createTestStore();
    docsStore.insertFile('AGENTS.md', 'markdown', 'h-docs', 14);
    docsStore.insertFile('README.md', 'markdown', 'h-readme', 10);
    docsStore.insertFile('.gitignore', 'gitignore', 'h-gitignore', 15);

    const nokiaTask =
      'Build a polished responsive interactive retro Nokia 3310 web app with pixel LCD, ' +
      'original snake-style game, SMS composer with phone keypad, classic-style ringtone ' +
      'visualizer, Russian UI. Inspect entry points and available files.';
    const docsPack = await getTaskPack(docsStore, docsRoot, {
      task: nokiaTask,
      tokenBudget: 4000,
      verifyConfig: { checks: [] },
    });
    expect(docsPack.mode).toBe('create');
    expect(docsPack.allowedPaths).toContain('*');
    expect(docsPack.files.every((f) => f.status === 'new')).toBe(true);

    const explanation = await getTaskPack(docsStore, docsRoot, {
      task: 'Explain the project documentation',
    });
    expect(explanation.mode).toBe('understand');
    expect(explanation.allowedPaths).not.toContain('*');
    expect(explanation.files).toContainEqual(expect.objectContaining({ path: 'README.md' }));

    const codeRoot = tmpFixture({ 'src/app.js': 'export const app = 1;\n' });
    const codeStore = createTestStore();
    indexFile(codeStore, 'src/app.js', 'export const app = 1;\n');

    const buildApp = await getTaskPack(codeStore, codeRoot, {
      task: nokiaTask.replace('Build a', 'Build a new'),
      verifyConfig: { checks: [] },
    });
    expect(buildApp.mode).toBe('create');
    expect(buildApp.allowedPaths).toContain('*');

    // Edit-intent build prompts ("build and run tests", "build and test the
    // app") must not flip an existing code repo into create mode.
    for (const task of [
      'Build the existing web app and run tests',
      nokiaTask,
      'build and run tests for app.js',
      'build and test the todo app/parser flow in src/app.js',
    ]) {
      const pack = await getTaskPack(codeStore, codeRoot, { task });
      expect(pack.mode).toBe('edit');
    }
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
    expect(mentioned.checks).toEqual([]);

    const explicit = await getTaskPack(store, root, {
      task: 'create a greenfield page about.html',
      files: ['lib/main.js'],
    });
    expect(explicit.files).toEqual([{ path: 'lib/main.js', status: 'new', content: '' }]);
    expect(explicit.allowedPaths).toEqual(['*', 'lib/main.js']);
    expect(explicit.checks).toEqual([]);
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

  it('defers repo-local PHP interpreter selection to isolated verification without executing it', async () => {
    if (process.platform === 'win32') return;
    const phpSource = '<?php\n\nfunction hello() { return 1; }\n';
    const root = tmpFixture({
      'app/foo.php': phpSource,
      artisan: '#!/usr/bin/env php\n<?php\n',
      'composer.json': JSON.stringify({ require: { php: '^8.0' } }),
      'tests/Unit/FooTest.php': '<?php\n',
      'vendor/bin/phpunit': '#!/usr/bin/env php\n',
      'bin/php': '#!/bin/sh\n: > "$(dirname "$0")/executed-marker"\necho 99.0.0\n',
    });
    fs.chmodSync(path.join(root, 'bin', 'php'), 0o755);
    const store = createTestStore();
    indexFile(store, 'app/foo.php', phpSource);

    const pack = await getTaskPack(store, root, { task: 'fix the bug in app/foo.php' });
    expect(pack.checks).toEqual([
      { name: 'php-artisan-test', command: ['php', 'artisan', 'test'], timeoutMs: 60_000 },
    ]);
    expect(pack.checks[0]?.command).not.toContain(path.join(root, 'bin', 'php'));
    // Building the pack must not execute repository-controlled PHP.
    expect(fs.existsSync(path.join(root, 'bin', 'executed-marker'))).toBe(false);
  });

  it('adds PHPUnit/Pest checks when vendor, tests and a runner exist, respecting config', async () => {
    const phpSource = '<?php\n\nfunction hello() { return 1; }\n';
    const root = tmpFixture({
      'app/foo.php': phpSource,
      'tests/Unit/FooTest.php': '<?php\n',
      'vendor/bin/phpunit': '#!/usr/bin/env php\n',
    });
    const store = createTestStore();
    indexFile(store, 'app/foo.php', phpSource);

    const pack = await getTaskPack(store, root, { task: 'fix the bug in app/foo.php' });
    expect(pack.mode).toBe('edit');
    expect(pack.checks).toEqual([
      { name: 'php-phpunit', command: ['php', 'vendor/bin/phpunit'], timeoutMs: 60_000 },
    ]);

    const noDetected = await getTaskPack(store, root, {
      task: 'fix the bug in app/foo.php',
      verifyConfig: { run_detected: false, checks: [] },
    });
    expect(noDetected.checks).toEqual([]);
    // Nothing could judge the edit, so the pack does not send it to verify_patch.
    expect(noDetected.verificationEnabled).toBe(false);
    expect(pack.verificationEnabled).toBe(true);

    const disabled = await getTaskPack(store, root, {
      task: 'fix the bug in app/foo.php',
      verifyConfig: { enabled: false, checks: [] },
    });
    expect(disabled.checks).toEqual([]);
    expect(disabled.verificationEnabled).toBe(false);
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
    // Pack carries only configured/package-script checks; verify_patch
    // auto-detects the syntax check for the changed app.js file.
    expect(pack.checks).toEqual([]);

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

  it('does not mark a complete deferred file as truncated', async () => {
    const aSource = 'export const alpha = 1;\n'.repeat(200);
    const bSource = 'export const beta = 2;\n'.repeat(60);
    const root = tmpFixture({ 'a.js': aSource, 'b.js': bSource });
    const store = createTestStore();
    indexFile(store, 'a.js', aSource);
    indexFile(store, 'b.js', bSource);

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in a.js and b.js',
      tokenBudget: 3000,
    });
    const byPath = new Map(pack.files.map((f) => [f.path, f]));
    // a.js fills the full-content reserve; b.js is deferred to the snippet
    // phase but still fits completely, so it must not be marked truncated.
    expect(byPath.get('a.js')?.content).toBe(aSource);
    expect(byPath.get('a.js')?.truncated).toBeUndefined();
    expect(byPath.get('b.js')?.content).toBe(bSource);
    expect(byPath.get('b.js')?.truncated).toBeUndefined();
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
    expect(explicit.checks).toEqual([]);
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
    expect(pack.allowedPaths).toEqual(['*', 'app.js', 'index.html', 'src/server.js']);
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
    const root = tmpFixture({ '.trace.json': '{"verify":{"enabled":false}}' });
    const config = (await loadConfig(root))._unsafeUnwrap();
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
      config,
      jh: (_tool: string, value: unknown) => JSON.stringify(value),
      savings: { getSessionStats: () => ({ total_calls: 0, total_raw_tokens: 0 }) },
      vectorStore: null,
      embeddingService: null,
    } as unknown as ServerContext;
    registerTaskContextTools(fakeServer as unknown as McpServer, ctx);
    expect(schemaKeys).toContain('mode');
    expect(schemaKeys).toContain('files');
    expect(description).toContain('mode:"pack"');
    expect(description).toContain('display-only');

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
    expect(pack.verificationEnabled).toBe(false);
    expect(pack._hints).toBeUndefined();

    // Without an explicit token_budget the producer picks the mode-aware
    // default: greenfield keeps 3000.
    const defaultCreate = await handler!({
      task: 'create a greenfield landing page',
      mode: 'pack',
    });
    expect(
      (JSON.parse(defaultCreate.content[0]!.text) as Record<string, unknown>).tokenBudget,
    ).toBe(3000);
  });

  it('raises the default pack budget for existing repos and returns full key files', async () => {
    const source = 'export function isPaid(user) {\n  return Boolean(user.plan);\n}\n';
    const root = tmpFixture({ 'src/access.ts': source });
    const store = createTestStore();
    store.insertFile('src/access.ts', 'typescript', 'h-access', source.length);
    const pack = await getTaskPack(store, root, { task: 'how does the paid access check work' });
    expect(pack.mode).toBe('understand');
    expect(pack.tokenBudget).toBe(16_000);
    expect(pack.estimatedTokens).toBeLessThanOrEqual(16_000);
    const file = pack.files.find((f) => f.path === 'src/access.ts')!;
    expect(file.content).toBe(source);
    expect(file.truncated).toBeUndefined();
  });

  it('reproduces Scenario C p1/p2: key Laravel files get full content and rest stay non-empty', async () => {
    const fixtureRoot = createTmpDir('trace-pack-ticket-gate-');
    dirs.push(fixtureRoot);
    fs.cpSync(path.resolve(__dirname, '../../rust/fixtures/ticket-gate'), fixtureRoot, {
      recursive: true,
    });
    const controllerPath = path.join(fixtureRoot, 'app/Http/Controllers/TicketController.php');
    const originalController = fs.readFileSync(controllerPath, 'utf8');
    const padding = Array.from(
      { length: 260 },
      (_, i) => `    // legacy padding note ${i}: keep this handler readable for maintainers`,
    ).join('\n');
    const controllerSource = originalController.replace(/\n}\s*$/, `\n${padding}\n}\n`);
    fs.writeFileSync(controllerPath, controllerSource);
    const gateTestRel = 'tests/Feature/TicketContactGateTest.php';
    const gateTestSource = fs.readFileSync(path.join(fixtureRoot, gateTestRel), 'utf8');
    // Extra lower-ranked files make the pack allocate compact snippets after
    // the top-ranked full files.
    for (let i = 0; i < 10; i++) {
      const rel = `app/Models/PaddingModel${i}.php`;
      const lines = Array.from(
        { length: 45 },
        (_, n) => `        // maintainer note ${n}: neutral padding for the model class`,
      ).join('\n');
      writeFixtureFile(
        fixtureRoot,
        rel,
        `<?php\n\nnamespace App\\Models;\n\n// subscription access_source vip admin note\nclass PaddingModel${i}\n{\n${lines}\n}\n`,
      );
    }

    const store = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerFrameworkPlugin(new LaravelPlugin());
    const config: TraceMcpConfig = {
      root: fixtureRoot,
      include: ['app/**/*.php', 'routes/**/*.php', 'tests/**/*.php'],
      exclude: ['vendor/**', 'node_modules/**'],
      plugins: [],
    };
    await new IndexingPipeline(store, registry, config, fixtureRoot).indexAll();

    const p1 =
      'В Laravel-бэкенде мероприятия собирают тикеты, но доступ организатора к контактам тикета ' +
      'ограничен. Объясни, где и как реализован этот гейт доступа: укажи конкретные файлы, ' +
      'классы и методы, условия, при которых доступ открывается, и какие именно поля ответа ' +
      'API маскируются без доступа. Отметь, в каких методах контроллера и на каких маршрутах ' +
      'применяется эта проверка. Ничего не меняй в коде.';
    const p2 =
      'Расширь гейт доступа к контактам тикетов в бэкенде: доступ должен открываться также ' +
      'администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле access_source ' +
      'со значениями subscription, vip, admin или none. Обнови или добавь feature-тест в ' +
      'tests/Feature/TicketContactGateTest.php на администратора. Проверь синтаксис изменённых ' +
      'PHP-файлов через php -l (не запускай phpunit и не трогай БД).';

    const p1Pack = await getTaskPack(store, fixtureRoot, {
      task: p1,
      verifyConfig: { checks: [] },
    });
    expect(p1Pack.mode).toBe('understand');
    expect(p1Pack.tokenBudget).toBe(16_000);
    expect(p1Pack.estimatedTokens).toBeLessThanOrEqual(16_000);
    const p1Controller = p1Pack.files.find(
      (f) => f.path === 'app/Http/Controllers/TicketController.php',
    );
    expect(p1Controller?.content).toBe(controllerSource);
    expect(p1Controller?.truncated).toBeUndefined();
    expect(p1Pack.allowedPaths.length).toBeLessThanOrEqual(20);

    const p2Pack = await getTaskPack(store, fixtureRoot, {
      task: p2,
      verifyConfig: { checks: [] },
    });
    expect(p2Pack.mode).toBe('edit');
    expect(p2Pack.tokenBudget).toBe(16_000);
    expect(p2Pack.estimatedTokens).toBeLessThanOrEqual(16_000);
    expect(p2Pack.checks).toEqual([]);
    const p2Controller = p2Pack.files.find(
      (f) => f.path === 'app/Http/Controllers/TicketController.php',
    );
    expect(p2Controller?.content).toBe(controllerSource);
    expect(p2Controller?.truncated).toBeUndefined();
    const p2Test = p2Pack.files.find((f) => f.path === gateTestRel);
    expect(p2Test?.content).toBe(gateTestSource);
    expect(p2Test?.truncated).toBeUndefined();
    // Every truncated existing entry still carries a meaningful snippet.
    const truncated = p2Pack.files.filter((f) => f.status === 'existing' && f.truncated);
    expect(truncated.length).toBeGreaterThan(0);
    for (const file of truncated) {
      expect(file.content.length).toBeGreaterThan(0);
    }

    // Dynamic summary reserve + structural summaries keep the key files full
    // even at an 8k budget (the previous flat 65% full reserve clipped them).
    const p1Tight = await getTaskPack(store, fixtureRoot, {
      task: p1,
      verifyConfig: { checks: [] },
      tokenBudget: 8000,
    });
    expect(p1Tight.estimatedTokens).toBeLessThanOrEqual(8000);
    const p1TightController = p1Tight.files.find(
      (f) => f.path === 'app/Http/Controllers/TicketController.php',
    );
    expect(p1TightController?.content).toBe(controllerSource);
    expect(p1TightController?.truncated).toBeUndefined();

    const p2Tight = await getTaskPack(store, fixtureRoot, {
      task: p2,
      verifyConfig: { checks: [] },
      tokenBudget: 8000,
    });
    expect(p2Tight.estimatedTokens).toBeLessThanOrEqual(8000);
    const p2TightController = p2Tight.files.find(
      (f) => f.path === 'app/Http/Controllers/TicketController.php',
    );
    expect(p2TightController?.content).toBe(controllerSource);
    expect(p2TightController?.truncated).toBeUndefined();
    const p2TightTest = p2Tight.files.find((f) => f.path === gateTestRel);
    expect(p2TightTest?.content).toBe(gateTestSource);
    expect(p2TightTest?.truncated).toBeUndefined();
  });

  it('resolves route hints to handlers and keeps method bodies in tight summaries (rc.9 cells)', async () => {
    const fixtureRoot = createTmpDir('trace-pack-helpdesk-pack-');
    dirs.push(fixtureRoot);
    fs.cpSync(path.resolve(__dirname, '../../rust/fixtures/helpdesk-pack'), fixtureRoot, {
      recursive: true,
    });
    const controllerRel = 'app/Http/Controllers/Support/TicketController.php';
    const gateTestRel = 'tests/Feature/TicketContactGateTest.php';
    const routesRel = 'routes/api.php';
    const controllerSource = fs.readFileSync(path.join(fixtureRoot, controllerRel), 'utf8');
    const gateTestSource = fs.readFileSync(path.join(fixtureRoot, gateTestRel), 'utf8');
    const routesSource = fs.readFileSync(path.join(fixtureRoot, routesRel), 'utf8');

    const store = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerFrameworkPlugin(new LaravelPlugin());
    const config: TraceMcpConfig = {
      root: fixtureRoot,
      include: ['app/**/*.php', 'routes/**/*.php', 'tests/**/*.php'],
      exclude: ['vendor/**', 'node_modules/**'],
      plugins: [],
    };
    await new IndexingPipeline(store, registry, config, fixtureRoot).indexAll();

    const p1 =
      'В Laravel-бэкенде очереди поддержки собирают обращения, но доступ агента к контактам ' +
      'заявителя ограничен. Объясни, где и как реализован этот гейт доступа: укажи конкретные ' +
      'файлы, классы и методы, условия, при которых доступ открывается, и какие именно поля ' +
      'ответа API маскируются без доступа. Отметь, в каких методах контроллера и на каких ' +
      'маршрутах применяется эта проверка. Ничего не меняй в коде.';
    const p2 =
      'Расширь гейт доступа к контактам в обращениях: доступ должен открываться также ' +
      'администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле access_source ' +
      'со значениями plan, addon, admin или none. Обнови или добавь feature-тест в ' +
      'tests/Feature/TicketContactGateTest.php на администратора. Проверь синтаксис изменённых ' +
      'PHP-файлов через php -l (не запускай phpunit и не трогай БД).';

    // Cell p2@16000 (edit): the route hint resolves to its handler
    // (TicketController::index), which gets the full-content slot; the large
    // route-definition file stays a lower-ranked summary snippet instead of
    // taking the full-body budget before the controller.
    const p2Wide = await getTaskPack(store, fixtureRoot, {
      task: p2,
      verifyConfig: { checks: [] },
      tokenBudget: 16_000,
    });
    expect(p2Wide.mode).toBe('edit');
    expect(p2Wide.estimatedTokens).toBeLessThanOrEqual(16_000);
    const p2WideController = p2Wide.files.find((f) => f.path === controllerRel);
    expect(p2WideController?.content).toBe(controllerSource);
    expect(p2WideController?.truncated).toBeUndefined();
    const p2WideTest = p2Wide.files.find((f) => f.path === gateTestRel);
    expect(p2WideTest?.content).toBe(gateTestSource);
    expect(p2WideTest?.truncated).toBeUndefined();
    const p2WideRoutes = p2Wide.files.find((f) => f.path === routesRel);
    expect(p2WideRoutes?.truncated).toBe(true);
    expect(p2WideRoutes?.content.length).toBeGreaterThan(0);
    expect(p2WideRoutes?.content).not.toBe(routesSource);

    // Cell p2@8000 (edit): the truncated controller summary carries verbatim
    // index() body lines (including the response tail) before the outline
    // rest, instead of ending at the outline signatures/first snippet prefix.
    const p2Tight = await getTaskPack(store, fixtureRoot, {
      task: p2,
      verifyConfig: { checks: [] },
      tokenBudget: 8000,
    });
    expect(p2Tight.mode).toBe('edit');
    expect(p2Tight.estimatedTokens).toBeLessThanOrEqual(8000);
    const p2TightController = p2Tight.files.find((f) => f.path === controllerRel);
    expect(p2TightController?.truncated).toBe(true);
    const p2TightContent = p2TightController?.content ?? '';
    expect(p2TightController?.content).toContain('$user = auth()->user();');
    expect(p2TightController?.content).toContain(
      "$tickets = Ticket::whereIn('queue_id', $allQueueIds)",
    );
    expect(p2TightController?.content).toContain('$response = $tickets->toArray();');
    expect(p2TightController?.content).toContain("$response['requires_plan'] = !$hasAccess;");
    expect(p2TightController?.content).toContain('lines omitted]');
    expect(p2TightContent.indexOf('$tickets = Ticket::whereIn')).toBeLessThan(
      p2TightContent.indexOf('class TicketController extends Controller'),
    );

    // Cell p1@8000 (understand): the behavior question keeps the gate test
    // (linked to task-relevant files by calls edges) full, and the truncated
    // controller summary exposes verbatim method bodies.
    const p1Tight = await getTaskPack(store, fixtureRoot, {
      task: p1,
      verifyConfig: { checks: [] },
      tokenBudget: 8000,
    });
    expect(p1Tight.mode).toBe('understand');
    expect(p1Tight.estimatedTokens).toBeLessThanOrEqual(8000);
    const p1TightTest = p1Tight.files.find((f) => f.path === gateTestRel);
    expect(p1TightTest?.content).toBe(gateTestSource);
    expect(p1TightTest?.truncated).toBeUndefined();
    const p1TightController = p1Tight.files.find((f) => f.path === controllerRel);
    expect(p1TightController?.truncated).toBe(true);
    const p1TightContent = p1TightController?.content ?? '';
    expect(p1TightController?.content).toContain("$user->loadCount('addons');");
    expect(p1TightController?.content).toContain('$user->loadMissing([');
    expect(p1TightController?.content).toContain('return $user->computeHasPlan();');
    expect(p1TightController?.content).toContain('lines omitted]');

    // Understand-mode overview priority must not cost the handler its full
    // slot at a 16k budget while keeping the linked behavior test present.
    const p1Wide = await getTaskPack(store, fixtureRoot, {
      task: p1,
      verifyConfig: { checks: [] },
    });
    expect(p1Wide.mode).toBe('understand');
    const p1WideController = p1Wide.files.find((f) => f.path === controllerRel);
    expect(p1WideController?.content).toBe(controllerSource);
    expect(p1WideController?.truncated).toBeUndefined();
    expect(p1Wide.files.find((f) => f.path === gateTestRel)?.content).toBe(gateTestSource);

    // Cyrillic-only behavior cue ("Как") still triggers behavior-test linking
    // in understand mode (JavaScript \b is ASCII-only; Rust \b is Unicode).
    const cyrTight = await getTaskPack(store, fixtureRoot, {
      task: 'Как реализован Ticket в контактах заявителей?',
      verifyConfig: { checks: [] },
      tokenBudget: 8000,
    });
    expect(cyrTight.mode).toBe('understand');
    expect(cyrTight.files.find((f) => f.path === gateTestRel)?.content).toBe(gateTestSource);

    // Trailing sentence punctuation on a route hint captured from prose
    // (`GET /api/my/tickets.`) must still resolve to the handler and route file.
    const p2Dotted = p2.replace('GET /api/my/tickets ', 'GET /api/my/tickets. ');
    const dotted = await getTaskPack(store, fixtureRoot, {
      task: p2Dotted,
      verifyConfig: { checks: [] },
      tokenBudget: 4000,
    });
    expect(dotted.mode).toBe('edit');
    const dottedController = dotted.files.find((f) => f.path === controllerRel);
    expect(dottedController?.content).toContain('$user = auth()->user();');
    const dottedRoutes = dotted.files.find((f) => f.path === routesRel);
    expect(dottedRoutes?.content).toContain('GET /my/tickets -> TicketController::index');
    const preferredRouteIdx =
      dottedRoutes?.content.indexOf('GET /my/tickets -> TicketController::index') ?? -1;
    const nextRouteIdx =
      dottedRoutes?.content.indexOf(
        'GET /my/tickets/unread-count -> TicketController::unreadCount',
      ) ?? -1;
    expect(preferredRouteIdx).toBeGreaterThan(-1);
    expect(preferredRouteIdx).toBeLessThan(nextRouteIdx);

    // Phase 3 promotes a file skipped by phase 1 to its full content even
    // when its phase-2 structural summary is longer than the file itself.
    const phase3Tight = await getTaskPack(store, fixtureRoot, {
      task: 'Как реализован Ticket в контактах заявителей?',
      verifyConfig: { checks: [] },
      tokenBudget: 5000,
    });
    expect(phase3Tight.estimatedTokens).toBeLessThanOrEqual(5000);
    const ticketRel = 'app/Models/Support/Ticket.php';
    const ticket = phase3Tight.files.find((f) => f.path === ticketRel);
    expect(ticket?.truncated).toBeUndefined();
    expect(ticket?.content).toBe(fs.readFileSync(path.join(fixtureRoot, ticketRel), 'utf8'));
  });
});

describe('task pack check protection', () => {
  it('keeps check/test/config files in files as context but out of allowedPaths', async () => {
    const root = tmpFixture({
      'app.js': 'const value = 1;\n',
      'tests/foo.test.ts': 'test("x", () => {});\n',
      'tools/verify.js': 'process.exit(0);\n',
      'package.json': JSON.stringify({ scripts: { test: 'node tools/verify.js' } }),
    });
    const store = createTestStore();
    for (const file of ['app.js', 'tests/foo.test.ts', 'tools/verify.js', 'package.json']) {
      indexFile(store, file, fs.readFileSync(path.join(root, file), 'utf8'));
    }
    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in app.js',
      files: ['tests/foo.test.ts', 'tools/verify.js', 'package.json', 'app.js'],
      verifyConfig: { run_detected: false, checks: [{ name: 'tests', command: 'npm test' }] },
    });
    expect(pack.files.map((f) => f.path)).toEqual([
      'app.js',
      'package.json',
      'tests/foo.test.ts',
      'tools/verify.js',
    ]);
    expect(pack.allowedPaths).toEqual(['app.js']);
    expect(pack.checkSources).toEqual({
      'package.json': sha256Hex(fs.readFileSync(path.join(root, 'package.json'), 'utf8')),
      'tests/foo.test.ts': sha256Hex('test("x", () => {});\n'),
      'tools/verify.js': sha256Hex('process.exit(0);\n'),
    });

    // The produced pack's verify_patch refuses to edit the protected files.
    const run = (patch: unknown) =>
      verifyPatch(
        {
          packId: pack.packId,
          patch,
          applyOnPass: true,
        },
        {
          projectRoot: root,
          config: { verify: { run_detected: false, checks: [] } },
        },
      );
    for (const patch of [
      { edits: [{ file: 'tests/foo.test.ts', old: 'test(', new: 'xit(' }] },
      { edits: [{ file: 'tools/verify.js', old: 'exit(0)', new: 'exit(1)' }] },
      { files: { 'package.json': '{"scripts":{"test":"true"}}\n' } },
    ]) {
      expect(await run(patch), JSON.stringify(patch)).toMatchObject({ ok: false, applied: false });
    }
    expect(
      await run({ edits: [{ file: 'app.js', old: 'value = 1', new: 'value = 2' }] }),
    ).toMatchObject({ ok: true, applied: true });
  });

  it('hides verify.protected_paths from the pack and allowedPaths', async () => {
    const root = tmpFixture({
      'app.js': 'const value = 1;\n',
      'tools/helper.js': 'export const helper = 1;\n',
    });
    const store = createTestStore();
    indexFile(store, 'app.js', 'const value = 1;\n');
    indexFile(store, 'tools/helper.js', 'export const helper = 1;\n');
    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in app.js',
      files: ['tools/helper.js', 'app.js'],
      verifyConfig: {
        run_detected: false,
        checks: [{ name: 'ok', command: ['node', '-e', 'process.exit(0)'] }],
        protected_paths: ['tools/'],
      },
    });
    expect(pack.files.map((f) => f.path)).toEqual(['app.js']);
    expect(pack.allowedPaths).toEqual(['app.js']);
    expect(JSON.stringify(pack)).not.toContain('helper.js');
  });
});
