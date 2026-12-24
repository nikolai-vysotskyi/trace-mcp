/**
 * Behavioral tests for src/cli/guide.ts — the read-only `trace guide` fallback.
 *
 * Uses a real temp SQLite index created with the shared v38 schema plus a
 * DecisionStore fixture, then asserts payload fields, suggestions, markdown,
 * compact JSON, token bounds, and CLI flags.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type Database from 'better-sqlite3';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { initializeDatabase } from '../../db/schema.js';
import { DecisionStore } from '../../memory/decision-store.js';
import {
  buildProjectGuide,
  guideCommand,
  isTestPath,
  renderGuide,
  testMatchesSource,
  type GuidePayload,
} from '../guide.js';

const FIXED_NOW = Date.parse('2026-12-23T00:00:00.000Z');

let tmpRoot: string;
let projectRoot: string;
let dbPath: string;
let decisionsDb: string;

function writeRel(rel: string, contents: string): void {
  const target = path.join(projectRoot, rel);
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.writeFileSync(target, contents);
}

function seedIndex(databasePath: string): void {
  const db = initializeDatabase(databasePath);
  try {
    db.exec(`
      INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES
        (1, 'src/guide.ts', 'typescript', '2026-12-20T00:00:00.000Z', 1797940800000),
        (2, 'src/guide.test.ts', 'typescript', '2026-12-20T00:00:00.000Z', 1797926400000),
        (3, 'src/other.ts', 'typescript', '2026-01-01T00:00:00.000Z', 1797588000000);
      INSERT INTO symbols (id, file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) VALUES
        (1, 1, 'function:src/guide.ts:hello', 'hello', 'function', 0, 10, 1, 1),
        (2, 2, 'function:src/guide.test.ts:test', 'test', 'function', 0, 10, 1, 1),
        (3, 3, 'variable:src/other.ts:answer', 'answer', 'variable', 0, 10, 1, 1);
      INSERT INTO nodes (id, node_type, ref_id) VALUES
        (1, 'file', 1), (2, 'file', 2), (3, 'symbol', 1);
      INSERT INTO components (file_id, name, kind, framework) VALUES
        (1, 'HelloCard', 'component', 'vue');
      INSERT INTO orm_models (file_id, name, orm) VALUES
        (3, 'Answer', 'mongoose');
      UPDATE indexing_progress SET phase='completed', processed=3, total=3 WHERE pipeline='indexing';
    `);
    const edgeType = db.prepare("SELECT id FROM edge_types WHERE name = 'test_covers'").get() as {
      id: number;
    };
    const insertEdge = db.prepare(
      'INSERT INTO edges (source_node_id, target_node_id, edge_type_id, resolved) VALUES (?, ?, ?, 1)',
    );
    insertEdge.run(2, 1, edgeType.id);
    insertEdge.run(2, 3, edgeType.id);
  } finally {
    db.close();
  }
}

function seedDecision(): void {
  const store = new DecisionStore(decisionsDb);
  try {
    store.addDecision({
      title: 'Guide decisions are read-only',
      content: 'The guide must never mutate index or decision memory.',
      type: 'architecture_decision',
      project_root: projectRoot,
      file_path: 'src/guide.ts',
      symbol_id: 'function:src/guide.ts:hello',
      valid_from: '2026-12-21T00:00:00.000Z',
    });
  } finally {
    store.close();
  }
}

beforeEach(() => {
  tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'trace-guide-'));
  projectRoot = path.join(tmpRoot, 'repo');
  fs.mkdirSync(projectRoot, { recursive: true });
  writeRel(
    'package.json',
    JSON.stringify({
      dependencies: { vue: '^3', express: '^4' },
      devDependencies: { vitest: '^1' },
    }),
  );
  writeRel('tsconfig.json', '{}');
  writeRel('src/guide.ts', 'export function hello(name: string) { return `hi ${name}`; }\n');
  writeRel('src/guide.test.ts', "import { hello } from './guide';\nhello('x');\n");
  writeRel('src/other.ts', 'export const answer = 42;\n');
  dbPath = path.join(tmpRoot, 'guide-test.db');
  seedIndex(dbPath);
  decisionsDb = path.join(tmpRoot, 'decisions.db');
  seedDecision();
});

afterEach(() => {
  vi.restoreAllMocks();
  fs.rmSync(tmpRoot, { recursive: true, force: true });
});

async function buildFixtureGuide(): Promise<GuidePayload> {
  return buildProjectGuide({
    root: projectRoot,
    db: dbPath,
    decisionsDb,
    now: FIXED_NOW,
  });
}

describe('trace guide payload', () => {
  it('reports index health, languages, frameworks, recent edits/decisions, and suggestions', async () => {
    const guide = await buildFixtureGuide();

    expect(guide.schemaVersion).toBe(1);
    expect(guide.generatedAt).toBe('2026-12-23T00:00:00.000Z');
    expect(guide.project.indexed).toBe(true);
    expect(guide.health.status).toBe('ready');
    expect(guide.health.files).toBe(3);
    expect(guide.health.symbols).toBe(3);
    expect(guide.health.testFiles).toBe(1);
    expect(guide.health.schemaVersion).toBe(38);
    expect(guide.health.lastIndexedAt).toBe('2026-12-20T00:00:00.000Z');
    expect(guide.languages[0]).toEqual({ name: 'typescript', files: 3 });

    const frameworkNames = guide.frameworks.map((f) => f.name);
    for (const expected of ['Vue', 'Express', 'Vitest', 'Mongoose']) {
      expect(frameworkNames).toContain(expected);
    }
    expect(frameworkNames.filter((name) => name === 'Vue')).toHaveLength(1);

    expect(guide.recent.edits[0]?.path).toBe('src/guide.ts');
    expect(guide.recent.decisions[0]?.title).toBe('Guide decisions are read-only');

    expect(guide.suggest.task?.files).toEqual(['src/guide.ts']);
    expect(guide.suggest.task?.title).toContain('src/guide.ts');
    expect(guide.suggest.task?.tests).toContain('src/guide.test.ts');
    expect(guide.suggest.files[0]?.path).toBe('src/guide.ts');
    expect(guide.suggest.tests[0]?.path).toBe('src/guide.test.ts');
    expect(guide.next.length).toBeGreaterThan(0);
    expect(guide.next.join(' ')).toContain('src/guide.ts');
    expect(guide.receipts).toMatchObject({
      indexDb: dbPath,
      decisionsDb,
      readOnly: true,
      testsRun: false,
      modelsRun: false,
    });
    expect(guide.receipts.manifests[0]).toBe('package.json');
  });

  it('keeps missing-index guides explicit and still detects manifests', async () => {
    const missingDb = path.join(tmpRoot, 'missing.db');
    const guide = await buildProjectGuide({
      root: projectRoot,
      db: missingDb,
      decisionsDb: path.join(tmpRoot, 'none', 'decisions.db'),
      now: FIXED_NOW,
    });

    expect(guide.health.status).toBe('missing');
    expect(guide.health.files).toBe(0);
    expect(guide.project.indexed).toBe(false);
    expect(guide.suggest.task).toBeNull();
    expect(guide.receipts.indexDb).toBeNull();
    expect(guide.languages[0]).toMatchObject({ name: 'typescript', inferred: true });
    expect(guide.frameworks.map((f) => f.name)).toContain('Vue');
    expect(guide.next.join(' ')).toContain('trace index');
  });

  it('renders compact markdown with every section', async () => {
    const guide = await buildFixtureGuide();
    const markdown = renderGuide(guide, false, false);

    for (const needle of [
      '# Project guide —',
      'Root:',
      'Index: ready',
      'Languages: typescript 3',
      'Frameworks:',
      'Recent edits:',
      '- src/guide.ts',
      'Recent decisions:',
      'Guide decisions are read-only',
      'Suggested task:',
      'Next steps:',
      'Read-only guide',
    ]) {
      expect(markdown).toContain(needle);
    }
  });

  it('minifies compact JSON and stays within the measured token budget', async () => {
    const guide = await buildFixtureGuide();
    const pretty = renderGuide(guide, true, false);
    const compact = renderGuide(guide, true, true);
    const markdown = renderGuide(guide, false, false);

    expect(compact.length).toBeLessThan(pretty.length);
    expect(compact).not.toContain('\n');
    expect(JSON.parse(compact).health.status).toBe('ready');

    const compactTokens = Math.ceil(compact.length / 4);
    const markdownTokens = Math.ceil(markdown.length / 4);
    expect(compactTokens).toBeLessThanOrEqual(800);
    expect(markdownTokens).toBeLessThanOrEqual(400);
    // Recorded for the quality doc / PR: keep the fixture's real measurements visible.
    expect(compactTokens).toBeGreaterThan(0);
    expect(markdownTokens).toBeGreaterThan(0);
  });
});

describe('trace guide review regressions', () => {
  function seedSource(db: Database.Database): void {
    db.exec(`
      INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES
        (1, 'src/core.ts', 'typescript', '2026-01-01T00:00:00.000Z', 1000);
      INSERT INTO symbols (id, file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) VALUES
        (1, 1, 'function:src/core.ts:core', 'core', 'function', 0, 10, 1, 1);
    `);
  }

  it('filters test and excluded files before the 120-row candidate cap', async () => {
    const crowdedDb = path.join(tmpRoot, 'crowded.db');
    const db = initializeDatabase(crowdedDb);
    try {
      seedSource(db);
      const insertFile = db.prepare(
        'INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES (?, ?, ?, ?, ?)',
      );
      const insertSymbol = db.prepare(
        "INSERT INTO symbols (id, file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) VALUES (?, ?, ?, ?, 'function', 0, 10, 1, 1)",
      );
      db.transaction(() => {
        for (let i = 0; i < 130; i++) {
          const id = i + 2;
          const filePath = i % 3 === 0 ? `node_modules/pkg${i}/index.ts` : `src/recent${i}.test.ts`;
          insertFile.run(id, filePath, 'typescript', '2026-12-20T00:00:00.000Z', 100000 + i);
          insertSymbol.run(id, id, `function:${filePath}:run`, 'run');
        }
      })();
    } finally {
      db.close();
    }

    const guide = await buildProjectGuide({
      root: projectRoot,
      db: crowdedDb,
      decisionsDb: path.join(tmpRoot, 'none.db'),
      now: FIXED_NOW,
    });
    expect(guide.suggest.task).not.toBeNull();
    expect(guide.suggest.task?.files).toEqual(['src/core.ts']);
  });

  it('caps suggested tests at 5 for direct test_covers edges', async () => {
    const capDb = path.join(tmpRoot, 'cap-edges.db');
    const db = initializeDatabase(capDb);
    try {
      seedSource(db);
      db.exec("INSERT INTO nodes (id, node_type, ref_id) VALUES (1, 'symbol', 1)");
      const et = db.prepare("SELECT id FROM edge_types WHERE name = 'test_covers'").get() as {
        id: number;
      };
      const insertFile = db.prepare(
        'INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES (?, ?, ?, ?, ?)',
      );
      const insertNode = db.prepare(
        "INSERT INTO nodes (id, node_type, ref_id) VALUES (?, 'file', ?)",
      );
      const insertEdge = db.prepare(
        'INSERT INTO edges (source_node_id, target_node_id, edge_type_id, resolved) VALUES (?, ?, ?, 1)',
      );
      db.transaction(() => {
        for (let i = 0; i < 10; i++) {
          const fileId = i + 2;
          insertFile.run(
            fileId,
            `tests/edge_${i}.test.ts`,
            'typescript',
            '2026-12-20T00:00:00.000Z',
            200000 - i,
          );
          insertNode.run(fileId, fileId);
          insertEdge.run(fileId, 1, et.id);
        }
      })();
    } finally {
      db.close();
    }

    const guide = await buildProjectGuide({
      root: projectRoot,
      db: capDb,
      decisionsDb: path.join(tmpRoot, 'none.db'),
      now: FIXED_NOW,
    });
    expect(guide.suggest.task?.tests).toHaveLength(5);
    expect(guide.suggest.files[0]?.tests).toBe(5);
    expect(guide.suggest.tests.length).toBeLessThanOrEqual(5);
  });

  it('caps filename-matched suggested tests at 5', async () => {
    const capDb = path.join(tmpRoot, 'cap-names.db');
    const db = initializeDatabase(capDb);
    try {
      seedSource(db);
      const insertFile = db.prepare(
        'INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES (?, ?, ?, ?, ?)',
      );
      db.transaction(() => {
        for (let i = 0; i < 7; i++) {
          insertFile.run(
            i + 2,
            `src/core.${i}.test.ts`,
            'typescript',
            '2026-12-20T00:00:00.000Z',
            5000 - i,
          );
        }
      })();
    } finally {
      db.close();
    }

    const guide = await buildProjectGuide({
      root: projectRoot,
      db: capDb,
      decisionsDb: path.join(tmpRoot, 'none.db'),
      now: FIXED_NOW,
    });
    expect(guide.suggest.task?.tests).toHaveLength(5);
    expect(guide.suggest.files[0]?.tests).toBe(5);
  });
});

describe('trace guide command flags', () => {
  it('honors --root/--db/--compact and --compact-json', async () => {
    const writes: string[] = [];
    vi.spyOn(process.stdout, 'write').mockImplementation(((chunk: string | Uint8Array) => {
      writes.push(typeof chunk === 'string' ? chunk : Buffer.from(chunk).toString('utf8'));
      return true;
    }) as typeof process.stdout.write);

    await guideCommand.parseAsync(['--root', projectRoot, '--db', dbPath, '--compact'], {
      from: 'user',
    });
    await guideCommand.parseAsync(['--root', projectRoot, '--db', dbPath, '--compact-json'], {
      from: 'user',
    });

    expect(writes).toHaveLength(2);
    for (const out of writes) {
      const text = out.trim();
      expect(text.split('\n')).toHaveLength(1);
      const parsed = JSON.parse(text) as GuidePayload;
      expect(parsed.project.root).toBe(projectRoot);
      expect(parsed.health.status).toBe('ready');
      expect(parsed.receipts.readOnly).toBe(true);
    }
  });
});

describe('trace guide path helpers', () => {
  it('matches common test-file conventions', () => {
    expect(isTestPath('src/foo.test.ts')).toBe(true);
    expect(isTestPath('src/foo.spec.ts')).toBe(true);
    expect(isTestPath('src/__tests__/foo.ts')).toBe(true);
    expect(isTestPath('tests/cli/foo.ts')).toBe(true);
    expect(isTestPath('pkg/test_app.py')).toBe(true);
    expect(isTestPath('pkg/app_test.py')).toBe(true);
    expect(isTestPath('src/guide.ts')).toBe(false);
    expect(isTestPath('src/contest/foo.ts')).toBe(false);

    expect(testMatchesSource('src/guide.ts', 'src/guide.test.ts')).toBe(true);
    expect(testMatchesSource('src/cli/guide.ts', 'tests/cli/guide.test.ts')).toBe(true);
    expect(testMatchesSource('pkg/app.py', 'pkg/test_app.py')).toBe(true);
    expect(testMatchesSource('src/user.service.ts', 'src/user.service.test.ts')).toBe(true);
    expect(testMatchesSource('src/guide.ts', 'src/unrelated.test.ts')).toBe(false);
  });
});
