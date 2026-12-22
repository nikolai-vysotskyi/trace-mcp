/**
 * Guards the owned grammar bundle:
 *  - the build copies only the grammars trace-mcp can load (LANG_GRAMMARS plus
 *    the lazy sql parser) into dist/grammars, leaving any hoisted/shared
 *    tree-sitter-wasm install completely untouched;
 *  - the bundled runtime shim resolves wasm paths relative to its own bundle so
 *    it works without a runtime tree-sitter-wasm dependency;
 *  - built output contains the kept grammar set and no runtime require of
 *    tree-sitter-wasm.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import {
  TREE_SITTER_GRAMMARS,
  bundledTreeSitterShimSource,
  copyTreeSitterGrammars,
} from '../../scripts/tree-sitter-grammars.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

let tmp: string;

beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'tree-sitter-grammars-'));
});

afterEach(() => {
  fs.rmSync(tmp, { recursive: true, force: true });
});

describe('TREE_SITTER_GRAMMARS', () => {
  it('covers every grammar in LANG_GRAMMARS plus the lazy sql parser', () => {
    const src = fs.readFileSync(path.join(REPO_ROOT, 'src/parser/tree-sitter.ts'), 'utf8');
    const block =
      src.match(/LANG_GRAMMARS: Record<string, SupportedLanguage> = \{([\s\S]*?)\n\};/)?.[1] ?? '';
    const grammars = [...block.matchAll(/:\s*'([^']+)',/g)].map((m) => m[1]);
    expect(grammars.length).toBeGreaterThan(0);
    expect(new Set(TREE_SITTER_GRAMMARS)).toEqual(new Set([...grammars, 'sql']));
  });
});

describe('copyTreeSitterGrammars', () => {
  function fakeSource(grammars: string[]) {
    const sourceOutDir = path.join(tmp, 'host', 'node_modules', 'tree-sitter-wasm', 'out');
    for (const grammar of grammars) {
      const dir = path.join(sourceOutDir, grammar);
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, `tree-sitter-${grammar}.wasm`), 'wasm');
      fs.writeFileSync(path.join(dir, 'highlights.scm'), 'query');
    }
    return sourceOutDir;
  }

  it('copies only kept grammars into owned storage and leaves the shared source untouched', () => {
    const sourceOutDir = fakeSource(['typescript', 'sql', 'markdown', 'graphql']);
    const destGrammarsDir = path.join(tmp, 'trace-mcp', 'dist', 'grammars');
    const result = copyTreeSitterGrammars({
      sourceOutDir,
      destGrammarsDir,
      grammars: ['typescript', 'sql'],
    });
    expect(result.copied).toEqual(['typescript', 'sql']);
    expect(fs.readdirSync(destGrammarsDir).sort()).toEqual(['sql', 'typescript']);
    expect(
      fs.existsSync(path.join(destGrammarsDir, 'typescript', 'tree-sitter-typescript.wasm')),
    ).toBe(true);
    // The hoisted/shared package must still have every grammar it shipped with.
    expect(fs.readdirSync(sourceOutDir).sort()).toEqual([
      'graphql',
      'markdown',
      'sql',
      'typescript',
    ]);
    expect(fs.existsSync(path.join(sourceOutDir, 'markdown', 'tree-sitter-markdown.wasm'))).toBe(
      true,
    );
  });

  it('fails when a needed grammar is missing instead of shipping a hole', () => {
    const sourceOutDir = fakeSource(['typescript']);
    expect(() =>
      copyTreeSitterGrammars({
        sourceOutDir,
        destGrammarsDir: path.join(tmp, 'dist', 'grammars'),
        grammars: ['typescript', 'sql'],
      }),
    ).toThrow(/missing required grammars: sql/);
  });

  it('refuses to write inside the tree-sitter-wasm source tree', () => {
    const sourceOutDir = fakeSource(['typescript']);
    expect(() =>
      copyTreeSitterGrammars({
        sourceOutDir,
        destGrammarsDir: path.join(sourceOutDir, 'owned'),
        grammars: ['typescript'],
      }),
    ).toThrow(/Refusing to write bundled grammars inside/);
  });
});

describe('bundledTreeSitterShimSource', () => {
  it('resolves wasm paths from the bundle-owned dist/grammars directory', async () => {
    const distDir = path.join(tmp, 'package', 'dist');
    const grammarDir = path.join(distDir, 'grammars', 'typescript');
    fs.mkdirSync(grammarDir, { recursive: true });
    const wasmPath = path.join(grammarDir, 'tree-sitter-typescript.wasm');
    fs.writeFileSync(wasmPath, 'wasm');
    const shimPath = path.join(distDir, 'shim.mjs');
    fs.writeFileSync(shimPath, bundledTreeSitterShimSource());
    const shim = await import(pathToFileURL(shimPath).href);
    expect(shim.getWasmPath('typescript')).toBe(wasmPath);
    expect(shim.getWasmPath('sql')).toBe(
      path.join(distDir, 'grammars', 'sql', 'tree-sitter-sql.wasm'),
    );
    expect(shim.getQueryPath('typescript', 'highlights')).toBe(
      path.join(grammarDir, 'highlights.scm'),
    );
    expect(() => shim.getWasmPath('../escape')).toThrow(/Invalid tree-sitter grammar/);
  });
});

describe('built dist', () => {
  const distGrammars = path.join(REPO_ROOT, 'dist', 'grammars');
  it.runIf(fs.existsSync(distGrammars))(
    'ships the exact owned grammar set without a runtime tree-sitter-wasm require',
    () => {
      expect(fs.readdirSync(distGrammars).sort()).toEqual([...TREE_SITTER_GRAMMARS].sort());
      for (const grammar of TREE_SITTER_GRAMMARS) {
        expect(fs.existsSync(path.join(distGrammars, grammar, `tree-sitter-${grammar}.wasm`))).toBe(
          true,
        );
      }
      const distDir = path.join(REPO_ROOT, 'dist');
      for (const name of fs.readdirSync(distDir).filter((f) => f.endsWith('.js'))) {
        const src = fs.readFileSync(path.join(distDir, name), 'utf8');
        expect(src, `${name} must not require tree-sitter-wasm`).not.toMatch(
          /require\w*\(\s*["']tree-sitter-wasm["']\s*\)/,
        );
      }
    },
  );
});
