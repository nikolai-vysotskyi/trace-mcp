import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { type TraceMcpConfig, TraceMcpConfigSchema } from '../../src/config.js';
import { initializeDatabase } from '../../src/db/schema.js';
import { Store } from '../../src/db/store.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { generateConfig } from '../../src/init/config-generator.js';
import { detectProject } from '../../src/init/detector.js';
import type { DetectionResult } from '../../src/init/types.js';
import { logger } from '../../src/logger.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';

/**
 * A framework named in a manifest used to replace the default include globs with
 * a few conventional directories, so an Express app outside src/, routes/ and
 * middleware/ indexed 0 files. Detection may only ever widen the defaults.
 */
const FRAMEWORKS =
  'laravel django fastapi flask express nestjs fastify hono nextjs nuxt rails spring prisma typeorm drizzle sequelize mongoose sqlalchemy vue react react-native inertia blade graphql trpc drf socketio celery n8n'.split(
    ' ',
  );
const LANGUAGES = ['TypeScript', 'JavaScript', 'PHP', 'Python', 'Go', 'Rust', 'Ruby', 'Java'];

let root: string;

beforeEach(() => {
  root = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-generated-config-'));
});

afterEach(() => {
  vi.restoreAllMocks();
  fs.rmSync(root, { recursive: true, force: true });
});

function write(rel: string, content: string): void {
  fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true });
  fs.writeFileSync(path.join(root, rel), content);
}

async function indexedFiles(config: TraceMcpConfig): Promise<string[]> {
  const db = initializeDatabase(':memory:');
  const store = new Store(db);
  const pipeline = new IndexingPipeline(store, PluginRegistry.createWithDefaults(), config, root);
  try {
    await pipeline.indexAll(true);
    return store
      .getAllFiles()
      .map((f) => f.path)
      .sort();
  } finally {
    await pipeline.dispose();
    db.close();
  }
}

describe('generated config never hides source files', () => {
  const defaults = TraceMcpConfigSchema.parse({ root: '.' });

  it.each([
    ...FRAMEWORKS.map((name) => ({ frameworks: [{ name, category: 'framework' }] })),
    ...LANGUAGES.map((language) => ({ languages: [language] })),
  ] as Partial<DetectionResult>[])('%j keeps the default coverage', (detected) => {
    const config = generateConfig({
      frameworks: [],
      languages: [],
      ...detected,
    } as DetectionResult);
    expect(config.include).toEqual(expect.arrayContaining(defaults.include));
    expect(config.exclude).toEqual(defaults.exclude);
  });

  it('indexes an Express app that keeps its code outside src/', async () => {
    write('package.json', '{"name":"app","dependencies":{"express":"^5.0.0"}}');
    write('server.js', 'function start() {}\n');
    write('controllers/a.js', 'function a() {}\n');
    write('lib/b.js', 'function b() {}\n');

    const detection = detectProject(root);
    expect(detection.frameworks.map((f) => f.name)).toContain('express');
    expect(await indexedFiles(generateConfig(detection))).toEqual([
      'controllers/a.js',
      'lib/b.js',
      'server.js',
    ]);
  });
});

describe('an index that ends with 0 files', () => {
  it('warns when no file matches, and stays quiet otherwise', async () => {
    const warn = vi.spyOn(logger, 'warn');
    const zeroFileWarnings = () =>
      warn.mock.calls.filter((call) => String(call[1]).startsWith('Indexed 0 files'));
    write('server.js', 'function start() {}\n');

    await indexedFiles(TraceMcpConfigSchema.parse({}));
    expect(zeroFileWarnings()).toHaveLength(0);

    expect(await indexedFiles(TraceMcpConfigSchema.parse({ include: ['src/**/*.js'] }))).toEqual(
      [],
    );
    expect(zeroFileWarnings()).toHaveLength(1);
  });
});
