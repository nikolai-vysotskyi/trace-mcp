/**
 * Guards the install-time tree-sitter-wasm grammar prune:
 *  - its allowlist matches every grammar trace-mcp can ask for (LANG_GRAMMARS
 *    plus the lazily loaded `sql` parser), so the npm install never deletes a
 *    parse table a runtime path needs;
 *  - it only removes unused grammar directories (never files/symlinks) and
 *    honours the postinstall opt-out env flags.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import {
  KEPT_GRAMMARS,
  pruneTreeSitterWasm,
  resolveTreeSitterWasmRoot,
} from '../../scripts/prune-tree-sitter-wasm.mjs';

const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

let tmp: string;

beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'prune-grammars-'));
});

afterEach(() => {
  fs.rmSync(tmp, { recursive: true, force: true });
});

describe('KEPT_GRAMMARS', () => {
  it('covers every grammar in LANG_GRAMMARS plus the lazy sql parser', () => {
    const src = fs.readFileSync(path.join(REPO_ROOT, 'src/parser/tree-sitter.ts'), 'utf8');
    const block =
      src.match(/LANG_GRAMMARS: Record<string, SupportedLanguage> = \{([\s\S]*?)\n\};/)?.[1] ?? '';
    const grammars = [...block.matchAll(/:\s*'([^']+)',/g)].map((m) => m[1]);
    expect(grammars.length).toBeGreaterThan(0);
    expect(new Set(KEPT_GRAMMARS)).toEqual(new Set([...grammars, 'sql']));
  });
});

describe('pruneTreeSitterWasm', () => {
  function fakeOut(grammars: string[]) {
    const outDir = path.join(tmp, 'out');
    fs.mkdirSync(outDir, { recursive: true });
    for (const g of grammars) {
      fs.mkdirSync(path.join(outDir, g));
      fs.writeFileSync(path.join(outDir, g, `tree-sitter-${g}.wasm`), 'wasm');
    }
    return outDir;
  }

  it('removes unused grammar directories and keeps the allowlist', () => {
    const outDir = fakeOut(['typescript', 'sql', 'systemverilog', 'ada']);
    const result = pruneTreeSitterWasm({ outDir, grammars: ['typescript', 'sql'], env: {} });
    expect(result.skipped).toBe(false);
    expect(result.removed).toEqual(['ada', 'systemverilog']);
    expect(result.kept).toEqual(['sql', 'typescript']);
    expect(fs.readdirSync(outDir).sort()).toEqual(['sql', 'typescript']);
  });

  it('ignores files and symlinks in out/', () => {
    const outDir = fakeOut(['typescript']);
    fs.writeFileSync(path.join(outDir, 'manifest.json'), '{}');
    const target = path.join(tmp, 'linked-grammar');
    fs.mkdirSync(target);
    fs.symlinkSync(target, path.join(outDir, 'linked'));
    const result = pruneTreeSitterWasm({ outDir, grammars: ['typescript'], env: {} });
    expect(result.removed).toEqual([]);
    expect(fs.existsSync(path.join(outDir, 'manifest.json'))).toBe(true);
    expect(fs.existsSync(target)).toBe(true);
  });

  it('honours TRACE_MCP_NO_POSTINSTALL and TRACE_MCP_SKIP_GRAMMAR_PRUNE', () => {
    const outDir = fakeOut(['typescript', 'ada']);
    const a = pruneTreeSitterWasm({
      outDir,
      grammars: ['typescript'],
      env: { TRACE_MCP_NO_POSTINSTALL: '1' },
    });
    expect(a.skipped).toBe(true);
    const b = pruneTreeSitterWasm({
      outDir,
      grammars: ['typescript'],
      env: { TRACE_MCP_SKIP_GRAMMAR_PRUNE: '1' },
    });
    expect(b.skipped).toBe(true);
    expect(fs.existsSync(path.join(outDir, 'ada'))).toBe(true);
  });

  it('resolves the installed tree-sitter-wasm package', () => {
    const root = resolveTreeSitterWasmRoot(REPO_ROOT);
    expect(root).toBeTruthy();
    const manifest = JSON.parse(fs.readFileSync(path.join(root!, 'package.json'), 'utf8'));
    expect(manifest.name).toBe('tree-sitter-wasm');
  });
});
