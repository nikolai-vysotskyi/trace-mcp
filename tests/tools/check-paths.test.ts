import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { createTmpDir, removeTmpDir } from '../test-utils.js';
import {
  isProtectedCheckPath,
  matchesVerifiedProtectedPath,
  protectedCheckKind,
  protectedCheckPaths,
  protectedFilesToHash,
} from '../../src/tools/verification/check-paths.js';

const dirs: string[] = [];

function tmp(): string {
  const dir = createTmpDir('trace-check-paths-');
  dirs.push(dir);
  return dir;
}

afterEach(() => {
  for (const dir of dirs.splice(0)) removeTmpDir(dir);
});

describe('check path protection', () => {
  it('protects tests, test dirs, manifests and check configs', () => {
    for (const rel of [
      'tests/foo.test.ts',
      'src/app.spec.js',
      'src/util_test.py',
      'test_helper.rb',
      'e2e/login.ts',
      'cypress/e2e/app.cy.ts',
      '__tests__/run.ts',
      'package.json',
      'packages/app/package.json',
      'pnpm-lock.yaml',
      'yarn.lock',
      'package-lock.json',
      'tsconfig.json',
      'tsconfig.build.json',
      'pytest.ini',
      'conftest.py',
      'build.rs',
      'vitest.config.ts',
      'vite.config.js',
      'webpack.config.cjs',
      '.trace-mcp.json',
      '.trace.json',
      'Makefile',
    ]) {
      expect(isProtectedCheckPath(rel), rel).toBe(true);
    }
    for (const rel of ['app.js', 'src/server.ts', 'lib/main.js', 'README.md', 'docs/about.md']) {
      expect(isProtectedCheckPath(rel), rel).toBe(false);
    }
    expect(protectedCheckKind('package.json')).toBe('manifest');
    expect(protectedCheckKind('tests/foo.test.ts')).toBe('check');
  });

  it('extracts helper paths from check commands without locking plain targets', () => {
    const packPaths = ['app.js', 'lib/main.js', 'src/server.ts', 'tools/verify.js', 'a.txt'];
    // Plain source targets named by a check are the files the task edits.
    expect(
      protectedCheckPaths({
        checks: [
          { command: ['node', '--check', 'app.js'] },
          { command: 'node lib/main.js' },
          { command: ['grep', '-q', 'one', 'a.txt'] },
        ],
        packPaths,
      }),
    ).toEqual(new Set());

    // Helper scripts, directories and configs stay protected.
    const protectedSet = protectedCheckPaths({
      checks: [
        { command: ['node', 'tools/verify.js'] },
        { command: 'pytest tests/' },
        { command: 'node scripts/check.mjs --config=configs/ci.json' },
        { command: ['node', 'sub/probe.js'] },
      ],
      packPaths,
    });
    for (const rel of [
      'tools/verify.js',
      'tests',
      'scripts/check.mjs',
      'configs/ci.json',
      'sub/probe.js',
    ]) {
      expect(protectedSet.has(rel), rel).toBe(true);
    }
  });

  it('handles nested quoted shell commands and attached shell punctuation', () => {
    const packPaths = ['app.js', 'tools/verify.js'];
    const set = protectedCheckPaths({
      checks: [
        { command: "sh -c 'node tools/verify.js'" },
        { command: 'sh -c "node tools/verify.js"' },
        { command: '(node tools/verify.js);' },
        { command: 'node tools/verify.js,' },
      ],
      packPaths,
    });
    expect(set.has('tools/verify.js')).toBe(true);
  });

  it('follows package.json scripts invoked by npm/pnpm/yarn/bun checks', () => {
    const root = tmp();
    fs.mkdirSync(path.join(root, 'tools'), { recursive: true });
    fs.writeFileSync(
      path.join(root, 'package.json'),
      JSON.stringify({
        scripts: {
          pretest: 'node tools/setup.js',
          test: 'node tools/verify.js',
          check: 'node tools/ci.js --config tools/ci.json',
          start: 'node app.js',
        },
      }),
    );
    const set = protectedCheckPaths({
      root,
      checks: [{ command: 'npm test' }, { command: ['pnpm', 'run', 'check'] }],
      packPaths: ['app.js', 'tools/verify.js', 'tools/setup.js'],
    });
    for (const rel of ['tools/verify.js', 'tools/setup.js', 'tools/ci.js', 'tools/ci.json']) {
      expect(set.has(rel), rel).toBe(true);
    }
    expect(set.has('app.js')).toBe(false);
  });

  it('matches verify.protected_paths prefixes and globs', () => {
    expect(matchesVerifiedProtectedPath('tools/verify.js', ['tools/'])).toBe(true);
    expect(matchesVerifiedProtectedPath('tools/fixtures/a.json', ['tools'])).toBe(true);
    expect(matchesVerifiedProtectedPath('src/a.fixture.ts', ['**/*.fixture.ts'])).toBe(true);
    expect(matchesVerifiedProtectedPath('src/a.ts', ['**/*.fixture.ts'])).toBe(false);
    expect(isProtectedCheckPath('tools/verify.js', ['tools/'])).toBe(true);

    const set = protectedCheckPaths({
      checks: [],
      protectedPaths: ['fixtures/', '**/*.golden'],
    });
    expect(isProtectedCheckPath('fixtures/input.json', set)).toBe(true);
    expect(isProtectedCheckPath('src/tree.golden', set)).toBe(true);
    expect(isProtectedCheckPath('src/app.ts', set)).toBe(false);
  });

  it('lists existing protected files to hash into the pack', () => {
    const set = protectedCheckPaths({
      checks: [{ command: 'node tools/verify.js' }],
      packPaths: ['app.js', 'tools/verify.js'],
      protectedPaths: ['fixtures/'],
    });
    const files = protectedFilesToHash(
      ['package.json', 'tsconfig.json'],
      [{ path: 'app.js' }, { path: 'tools/verify.js' }, { path: 'package.json' }],
      set,
    );
    expect(files).toEqual(
      expect.arrayContaining(['package.json', 'tsconfig.json', 'tools/verify.js']),
    );
    expect(files).not.toContain('app.js');
  });
});
