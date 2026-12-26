import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Store } from '../../src/db/store.js';
import { getTaskContext } from '../../src/tools/navigation/task-context.js';
import { getTaskPack } from '../../src/tools/navigation/task-pack.js';
import { createTestStore, createTmpFixture, removeTmpDir } from '../test-utils.js';

vi.mock('../../src/tools/navigation/task-context.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/tools/navigation/task-context.js')>()),
  getTaskContext: vi.fn(),
}));

const dirs: string[] = [];

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

function fixture(files: Record<string, string>): string {
  const dir = createTmpFixture(files);
  dirs.push(dir);
  return dir;
}

function index(store: Store, relPath: string): void {
  store.insertFile(relPath, 'typescript', `hash-${relPath}`, 1);
}

describe('task pack recall', () => {
  it('reads an unindexed file only when it is tracked source code', async () => {
    const root = fixture({
      'src/indexed.ts': 'export const a = 1;\n',
      'src/tracked.ts': 'export const b = 2;\n',
      'src/untracked.ts': 'export const c = 3;\n',
      'settings.json': '{}\n',
    });
    const outside = fixture({ 'outside.ts': 'export const d = 4;\n' });
    fs.symlinkSync(path.join(outside, 'outside.ts'), path.join(root, 'src/link.ts'));
    const git = (...args: string[]) => execFileSync('git', args, { cwd: root, stdio: 'ignore' });
    git('init');
    git('add', 'src/tracked.ts', 'src/link.ts', 'settings.json');
    const store = createTestStore();
    index(store, 'src/indexed.ts');

    const pack = await getTaskPack(store, root, {
      task: 'fix the bug',
      files: [
        'src/indexed.ts',
        'src/tracked.ts',
        'src/untracked.ts',
        'settings.json',
        'src/link.ts',
        // A pathspec pattern must not count as a tracked file.
        'src/*.ts',
      ],
    });

    const existing = pack.files.filter((f) => f.status === 'existing').map((f) => f.path);
    expect(existing.sort()).toEqual(['src/indexed.ts', 'src/tracked.ts']);
    expect(pack.files.map((f) => f.path)).not.toContain('src/untracked.ts');
  });

  it('limits unrelated files to four when the task has a target', async () => {
    const extras = Array.from({ length: 9 }, (_, i) => `src/extra${i}.ts`);
    const all = ['src/target.ts', ...extras];
    const root = fixture(
      Object.fromEntries(all.map((p, i) => [p, `export const v${i} = ${i};\n`])),
    );
    const store = createTestStore();
    for (const p of all) index(store, p);
    vi.mocked(getTaskContext).mockResolvedValue({
      seedCount: 1,
      graphNodesExplored: 10,
      sections: {
        primary: extras.map((filePath) => ({ filePath, score: 0.9 })),
        dependencies: [],
        callers: [],
        tests: [],
        types: [],
      },
    } as unknown as Awaited<ReturnType<typeof getTaskContext>>);

    const pack = await getTaskPack(store, root, { task: 'fix the bug in src/target.ts' });

    const paths = pack.files.map((f) => f.path);
    expect(paths).toContain('src/target.ts');
    expect(paths.filter((p) => p !== 'src/target.ts')).toHaveLength(4);
  });
});
