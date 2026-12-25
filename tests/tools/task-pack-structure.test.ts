import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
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
    store.insertSymbol(fileId, {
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

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug in src/thing.service.ts where loadThing fails',
      tokenBudget: 900,
    });
    const file = pack.files.find((f) => f.path === 'src/thing.service.ts')!;
    expect(file.status).toBe('existing');
    expect(file.truncated).toBe(true);
    expect(file.sha256).toBe(sha256Hex(source));
    expect(file.content.length).toBeLessThan(source.length);
    expect(file.content.length).toBeGreaterThan(0);
    expect(file.content).not.toContain('filler comment');
    // Outline: imports, signatures with line ranges, routes.
    expect(file.content).toContain("import { Service } from './service';");
    expect(file.content).toContain('export class ThingService (L224-232)');
    expect(file.content).toContain('loadThing(id: string): Thing (L225-228)');
    expect(file.content).toContain('saveThing(thing: Thing): void (L229-231)');
    expect(file.content).toContain('GET /things/:id -> ThingController@show');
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
