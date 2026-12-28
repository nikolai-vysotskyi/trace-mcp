import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Store } from '../../src/db/store.js';
import { getTaskPack, type TaskPackOutput } from '../../src/tools/navigation/task-pack.js';
import { sha256Hex } from '../../src/tools/verification/patch-plan.js';
import { estimateTokensCalibrated } from '../../src/utils/token-counter.js';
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

function indexTsFile(store: Store, relPath: string, content: string): number {
  return store.insertFile(relPath, 'typescript', `hash-${relPath}`, content.length);
}

describe('task pack structural summaries', () => {
  it('replaces raw prefixes with outline, imports, routes and comment-stripped code', async () => {
    const lines = [
      "import { Service } from './service';",
      "import type { User } from './user';",
      '',
      ...Array.from(
        { length: 220 },
        (_, i) => `// filler comment ${i}: do not keep this padding in summaries`,
      ),
      'export class ThingService {',
      '  loadThing(id: string): Thing {',
      '    const thing = this.repo.find(id);',
      '    return thing ?? throwMissing(id);',
      '  }',
      '  saveThing(thing: Thing): void {',
      '    this.repo.save(thing);',
      '  }',
      '}',
    ];
    const source = `${lines.join('\n')}\n`;
    const lineIndex = (needle: string): number => lines.findIndex((l) => l.includes(needle)) + 1;
    const root = tmpFixture({ 'src/thing.service.ts': source });
    const store = createTestStore();
    const fileId = indexTsFile(store, 'src/thing.service.ts', source);
    const classSymbolId = store.insertSymbol(fileId, {
      symbolId: 'src/thing.service.ts::ThingService#class',
      name: 'ThingService',
      kind: 'class',
      fqn: 'ThingService',
      byteStart: 0,
      byteEnd: source.length,
      lineStart: lineIndex('export class ThingService'),
      lineEnd: lines.length,
      signature: 'export class ThingService',
    });
    store.insertSymbol(fileId, {
      symbolId: 'src/thing.service.ts::ThingService::loadThing#method',
      name: 'loadThing',
      kind: 'method',
      fqn: 'ThingService.loadThing',
      byteStart: 0,
      byteEnd: source.length,
      lineStart: lineIndex('loadThing(id: string)'),
      lineEnd: lineIndex('loadThing(id: string)') + 3,
      signature: 'loadThing(id: string): Thing',
    });
    store.insertSymbol(fileId, {
      symbolId: 'src/thing.service.ts::ThingService::saveThing#method',
      name: 'saveThing',
      kind: 'method',
      fqn: 'ThingService.saveThing',
      byteStart: 0,
      byteEnd: source.length,
      lineStart: lineIndex('saveThing(thing: Thing)'),
      lineEnd: lineIndex('saveThing(thing: Thing)') + 2,
      signature: 'saveThing(thing: Thing): void',
    });
    store.insertRoute(
      {
        uri: '/things/:id',
        method: 'GET',
        controllerSymbolId: 'ThingController@show',
      },
      fileId,
    );
    // DB rows store controller_symbol_id as an integer symbol id; the summary
    // must still produce a label instead of dropping it.
    store.insertRoute(
      {
        uri: '/things/numeric',
        method: 'POST',
        controllerSymbolId: String(classSymbolId),
      },
      fileId,
    );

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in src/thing.service.ts where loadThing fails',
      tokenBudget: 900,
      forPatch: true, // the wide one-shot pack; an agent gets the named symbol only
    });
    const file = pack.files.find((f) => f.path === 'src/thing.service.ts')!;
    expect(file.status).toBe('existing');
    expect(file.truncated).toBe(true);
    expect(file.sha256).toBe(sha256Hex(source));
    expect(file.content.length).toBeLessThan(source.length);
    expect(file.content.length).toBeGreaterThan(0);
    expect(file.content).not.toContain('filler comment');
    // Outline: total size, imports, signatures with line ranges, routes.
    expect(file.content).toContain('[file 232 lines,');
    expect(file.content).toContain("import { Service } from './service';");
    expect(file.content).toContain('export class ThingService (L224-232)');
    expect(file.content).toContain('loadThing(id: string): Thing (L225-228)');
    expect(file.content).toContain('saveThing(thing: Thing): void (L229-231)');
    expect(file.content).toContain('GET /things/:id -> ThingController@show');
    expect(file.content).toContain(`POST /things/numeric -> ${classSymbolId}`);
    // Compacted code keeps code lines verbatim (comments dropped).
    expect(file.content).toContain('const thing = this.repo.find(id);');
    expect(file.content).toContain('this.repo.save(thing);');
    expect(estimateTokensCalibrated(JSON.stringify(pack), 'conservative')).toBe(
      pack.estimatedTokens,
    );
    expect(pack.estimatedTokens).toBeLessThanOrEqual(900);
  });

  it('reports calibrated conservative estimates close to the accurate count', async () => {
    const source = Array.from(
      { length: 80 },
      (_, i) => `export function fn${i}(value: number): number {\n  return value + ${i};\n}`,
    ).join('\n');
    const root = tmpFixture({ 'src/math.ts': source });
    const store = createTestStore();
    indexTsFile(store, 'src/math.ts', source);

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in src/math.ts in fn10',
      tokenBudget: 1200,
    });
    const json = JSON.stringify(pack);
    const accurate = estimateTokensCalibrated(json, 'accurate');
    const conservative = estimateTokensCalibrated(json, 'conservative');
    expect(pack.estimatedTokens).toBeLessThanOrEqual(1200);
    expect(pack.estimatedTokens).toBeGreaterThanOrEqual(accurate);
    // The old chars/4*1.15 heuristic overestimated JSON by 20%+; calibrated
    // conservative stays within a tight band of the accurate estimate.
    expect(conservative / accurate).toBeLessThanOrEqual(1.25);
    expect(pack.estimatedTokens).toBe(conservative);
  });
});

describe('task pack selection, low-value filtering and dedup', () => {
  it('drops off-target tests, migrations/configs and exact duplicates unless named', async () => {
    const files: Record<string, string> = {
      'src/feature.ts': 'export function charge() {\n  return subscription;\n}\n',
      'tests/feature.test.ts':
        'export function testSubscriptionCharge() {\n  return subscription;\n}\n',
      'tests/unrelated.test.ts':
        'export function testSubscriptionUnrelated() {\n  return subscription;\n}\n',
      'database/migrations/2026_01_01_add_subscription.ts':
        'export const migration = "subscription";\n',
      'config/subscription.ts': 'export const subscription = true;\n',
      'src/dup-a.ts':
        'export const duplicateSubscription = true;\nexport function handleSubscription() {\n  return duplicateSubscription;\n}\n',
      'src/dup-b.ts':
        'export const duplicateSubscription = true;\nexport function handleSubscription() {\n  return duplicateSubscription;\n}\n',
    };
    const root = tmpFixture(files);
    const store = createTestStore();
    for (const [rel, content] of Object.entries(files)) indexTsFile(store, rel, content);

    const pack: TaskPackOutput = await getTaskPack(store, root, {
      task: 'fix the bug in src/feature.ts so subscription handling works and update tests/feature.test.ts',
      tokenBudget: 4000,
    });
    const paths = pack.files.map((f) => f.path);
    expect(paths).toContain('src/feature.ts');
    expect(paths).toContain('tests/feature.test.ts');
    expect(paths).toContain('src/dup-a.ts');
    expect(paths).not.toContain('src/dup-b.ts');
    expect(paths).not.toContain('tests/unrelated.test.ts');
    expect(paths).not.toContain('database/migrations/2026_01_01_add_subscription.ts');
    expect(paths).not.toContain('config/subscription.ts');

    // Naming a migration/config file in the task keeps it (explicit intent).
    const named = await getTaskPack(store, root, {
      task: 'fix the bug in database/migrations/2026_01_01_add_subscription.ts and config/subscription.ts',
      tokenBudget: 4000,
    });
    const namedPaths = named.files.map((f) => f.path);
    expect(namedPaths).toContain('database/migrations/2026_01_01_add_subscription.ts');
    expect(namedPaths).toContain('config/subscription.ts');
    expect(namedPaths).not.toContain('tests/unrelated.test.ts');
  });

  it('keeps the highest-ranked copy when duplicate content is only lexical noise', async () => {
    const root = tmpFixture({
      'src/a.ts': 'export const subscriptionThing = 1;\n',
      'src/copy-b.ts': 'export const subscriptionThing = 1;\n',
      'src/real.ts': 'export function realSubscriptionHandler() { return 1; }\n',
    });
    const store = createTestStore();
    indexTsFile(store, 'src/a.ts', 'export const subscriptionThing = 1;\n');
    indexTsFile(store, 'src/copy-b.ts', 'export const subscriptionThing = 1;\n');
    indexTsFile(store, 'src/real.ts', 'export function realSubscriptionHandler() { return 1; }\n');

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in src/real.ts for subscription',
    });
    const paths = pack.files.map((f) => f.path);
    expect(paths).toContain('src/real.ts');
    expect(paths.filter((p) => p === 'src/a.ts' || p === 'src/copy-b.ts')).toHaveLength(1);
    expect(paths).toContain('src/a.ts');
  });
});

describe('task pack rank order and budget allocation', () => {
  it('emits files in rank order (not alphabetical) and keeps allowedPaths in sync', async () => {
    const root = tmpFixture({
      'src/a-noise.ts': 'export const noise = 1;\n',
      'src/z-target.ts': 'export function target() { return 1; }\n',
    });
    const store = createTestStore();
    indexTsFile(store, 'src/a-noise.ts', 'export const noise = 1;\n');
    indexTsFile(store, 'src/z-target.ts', 'export function target() { return 1; }\n');

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in src/z-target.ts where target returns the wrong value',
    });
    expect(pack.files[0]?.path).toBe('src/z-target.ts');
    expect(pack.files[0]?.path).not.toBe(pack.files[1]?.path);
    expect(pack.allowedPaths).toEqual(pack.files.map((f) => f.path));
    // Deterministic: same inputs give identical output.
    const again = await getTaskPack(store, root, {
      task: 'fix the bug in src/z-target.ts where target returns the wrong value',
    });
    expect(again).toEqual(pack);
  });

  it('spends remaining budget on the highest-ranked large file instead of idling', async () => {
    const keyLines: string[] = ["import { x } from './x';", 'export class KeyService {'];
    for (let i = 0; i < 400; i++) {
      keyLines.push(`  method${i}(value: number): number {`);
      keyLines.push(`    return value + ${i};`);
      keyLines.push('  }');
    }
    keyLines.push('  criticalFix(): number {', '    return 42;', '  }', '}');
    const keySource = `${keyLines.join('\n')}\n`;
    const helperSource = 'export const wrong = 1;\n';
    const root = tmpFixture({ 'z-key.ts': keySource, 'a-helper.ts': helperSource });
    const store = createTestStore();
    const keyId = store.insertFile('z-key.ts', 'typescript', 'h-key', keySource.length);
    store.insertSymbol(keyId, {
      symbolId: 'z-key.ts::KeyService#class',
      name: 'KeyService',
      kind: 'class',
      fqn: 'KeyService',
      byteStart: 0,
      byteEnd: keySource.length,
      lineStart: 2,
      lineEnd: keyLines.length,
      signature: 'export class KeyService',
    });
    store.insertSymbol(keyId, {
      symbolId: 'z-key.ts::KeyService::criticalFix#method',
      name: 'criticalFix',
      kind: 'method',
      fqn: 'KeyService.criticalFix',
      byteStart: 0,
      byteEnd: keySource.length,
      lineStart: keyLines.length - 3,
      lineEnd: keyLines.length - 1,
      signature: 'criticalFix(): number',
    });
    indexTsFile(store, 'a-helper.ts', helperSource);

    const task =
      'fix the bug in z-key.ts where criticalFix returns the wrong value; z-key.ts needs care';
    const pack = await getTaskPack(store, root, { task, tokenBudget: 700, forPatch: true });
    const paths = pack.files.map((f) => f.path);
    expect(paths[0]).toBe('z-key.ts');
    expect(paths).toContain('a-helper.ts');
    expect(pack.allowedPaths).toEqual(paths);
    const key = pack.files.find((f) => f.path === 'z-key.ts')!;
    expect(key.truncated).toBe(true);
    expect(key.content.length).toBeGreaterThan(0);
    // Structural summary: outline metadata + signatures, not a raw file head.
    expect(key.content.startsWith('[file ')).toBe(true);
    expect(key.content).toContain('export class KeyService (L2-');
    expect(key.content).toContain('criticalFix(): number');
    expect(pack.estimatedTokens).toBeLessThanOrEqual(700);
    // Top-up uses the remaining budget on the highest-ranked incomplete file.
    expect(pack.estimatedTokens).toBeGreaterThanOrEqual(Math.floor(700 * 0.8));
    const helper = pack.files.find((f) => f.path === 'a-helper.ts')!;
    expect(key.content.length).toBeGreaterThan(helper.content.length);
  });
});

describe('task pack ranking with indexed structure and Russian stopwords', () => {
  it('ranks files from symbol names/signatures and route URIs even without content matches', async () => {
    const root = tmpFixture({
      'src/target.ts': 'export const x = 1;\n',
      'src/plain.ts': 'export const plain = 1;\n',
      'routes/web.ts': 'export const routes = [];\n',
    });
    const store = createTestStore();
    const targetId = indexTsFile(store, 'src/target.ts', 'export const x = 1;\n');
    indexTsFile(store, 'src/plain.ts', 'export const plain = 1;\n');
    const routesId = indexTsFile(store, 'routes/web.ts', 'export const routes = [];\n');
    store.insertSymbol(targetId, {
      symbolId: 'src/target.ts::calculateSubscriptionTax#function',
      name: 'calculateSubscriptionTax',
      kind: 'function',
      fqn: 'calculateSubscriptionTax',
      byteStart: 0,
      byteEnd: 18,
      lineStart: 1,
      lineEnd: 1,
      signature: 'function calculateSubscriptionTax(amount: number): number',
    });
    store.insertRoute(
      { uri: '/api/subscription-tax', method: 'GET', controllerSymbolId: 'TaxController@show' },
      routesId,
    );

    // Symbol name/signature signal: target content has no task terms.
    const symbolPack = await getTaskPack(store, root, {
      task: 'fix calculateSubscriptionTax rounding',
    });
    expect(symbolPack.files[0]?.path).toBe('src/target.ts');

    // Route URI signal: routes/web.ts content has no task terms.
    const routePack = await getTaskPack(store, root, {
      task: 'explain how subscription-tax is handled',
    });
    expect(routePack.files.map((f) => f.path)).toContain('routes/web.ts');

    // Deterministic across repeated calls.
    const again = await getTaskPack(store, root, {
      task: 'fix calculateSubscriptionTax rounding',
    });
    expect(again).toEqual(symbolPack);
  });

  it('keeps Russian domain words sharing a prefix with prompt stopwords', async () => {
    const root = tmpFixture({
      'a-noise.ts': 'export const n = 1;\n',
      'b-noise.ts': 'export const n = 2;\n',
      'c-noise.ts': 'export const n = 3;\n',
      'z-file-shaped.ts': "export const note = 'файловый';\n",
      'z-classification.ts': "export const note = 'классификация';\n",
    });
    const store = createTestStore();
    for (const rel of [
      'a-noise.ts',
      'b-noise.ts',
      'c-noise.ts',
      'z-file-shaped.ts',
      'z-classification.ts',
    ]) {
      indexTsFile(store, rel, fs.readFileSync(path.join(root, rel), 'utf8'));
    }

    // 'файловый' starts with 'файл' and 'классификация' starts with 'класс';
    // both must still be treated as domain terms (old broad roots dropped them).
    const filePack = await getTaskPack(store, root, { task: 'Опиши файловый гейт' });
    expect(filePack.files.map((f) => f.path)).toContain('z-file-shaped.ts');
    const classPack = await getTaskPack(store, root, { task: 'Опиши классификацию' });
    expect(classPack.files.map((f) => f.path)).toContain('z-classification.ts');
  });
});

describe('task pack route method hints', () => {
  it('scopes a method-qualified route hint to the matching handler when routes share a URI', async () => {
    const files: Record<string, string> = {
      'src/post-controller.ts': 'export class PostController {\n  store(): void {}\n}\n',
      'src/get-controller.ts': 'export class GetController {\n  index(): void {}\n}\n',
      'src/routes.ts': 'export const routes: unknown[] = [];\n',
    };
    const root = tmpFixture(files);
    const store = createTestStore();
    const postFileId = indexTsFile(
      store,
      'src/post-controller.ts',
      files['src/post-controller.ts']!,
    );
    store.insertSymbol(postFileId, {
      symbolId: 'src/post-controller.ts::PostController#class',
      name: 'PostController',
      kind: 'class',
      fqn: 'PostController',
      byteStart: 0,
      byteEnd: files['src/post-controller.ts']!.length,
      lineStart: 1,
      lineEnd: 3,
      signature: 'export class PostController',
    });
    store.insertSymbol(postFileId, {
      symbolId: 'src/post-controller.ts::PostController.store#method',
      name: 'store',
      kind: 'method',
      fqn: 'PostController::store',
      byteStart: 0,
      byteEnd: files['src/post-controller.ts']!.length,
      lineStart: 2,
      lineEnd: 2,
      signature: 'store(): void',
    });
    const getFileId = indexTsFile(store, 'src/get-controller.ts', files['src/get-controller.ts']!);
    store.insertSymbol(getFileId, {
      symbolId: 'src/get-controller.ts::GetController#class',
      name: 'GetController',
      kind: 'class',
      fqn: 'GetController',
      byteStart: 0,
      byteEnd: files['src/get-controller.ts']!.length,
      lineStart: 1,
      lineEnd: 3,
      signature: 'export class GetController',
    });
    store.insertSymbol(getFileId, {
      symbolId: 'src/get-controller.ts::GetController.index#method',
      name: 'index',
      kind: 'method',
      fqn: 'GetController::index',
      byteStart: 0,
      byteEnd: files['src/get-controller.ts']!.length,
      lineStart: 2,
      lineEnd: 2,
      signature: 'index(): void',
    });
    const routesId = indexTsFile(store, 'src/routes.ts', files['src/routes.ts']!);
    store.insertRoute(
      { uri: '/api/foo', method: 'GET', controllerSymbolId: 'GetController@index' },
      routesId,
    );
    store.insertRoute(
      { uri: '/api/foo', method: 'POST', controllerSymbolId: 'PostController@store' },
      routesId,
    );

    const pack = await getTaskPack(store, root, { task: 'POST /api/foo', tokenBudget: 2000 });
    const paths = pack.files.map((f) => f.path);
    expect(paths).toContain('src/post-controller.ts');
    // The unmatched GET handler may still surface through context scoring,
    // but it must not receive the route-handler boost: the route-definition
    // file (route-definition score) outranks it.
    if (paths.includes('src/get-controller.ts')) {
      expect(paths.indexOf('src/routes.ts')).toBeLessThan(paths.indexOf('src/get-controller.ts'));
    }
  });
});

describe('task pack route table access', () => {
  it('fetches the route table once per pack instead of per summarized file', async () => {
    const files: Record<string, string> = {
      'src/a.ts': 'export const a = 1;\n',
      'src/b.ts': 'export const b = 2;\n',
      'src/c.ts': 'export const c = 3;\n',
    };
    const root = tmpFixture(files);
    const store = createTestStore();
    for (const [rel, content] of Object.entries(files)) indexTsFile(store, rel, content);
    const original = store.getAllRoutes.bind(store);
    let calls = 0;
    const spy = vi.spyOn(store, 'getAllRoutes').mockImplementation(() => {
      calls += 1;
      return original();
    });
    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in src/a.ts, src/b.ts and src/c.ts',
      files: ['src/a.ts', 'src/b.ts', 'src/c.ts'],
      tokenBudget: 2000,
    });
    spy.mockRestore();
    expect(pack.files).toHaveLength(3);
    expect(calls).toBe(1);
  });
});
