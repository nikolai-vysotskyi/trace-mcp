#!/usr/bin/env node

/**
 * Trim the installed `tree-sitter-wasm` package to the grammar set trace-mcp
 * can actually load.
 *
 * `tree-sitter-wasm` ships ~105 grammar directories (121 MB unpacked here;
 * 112 / 133 MB in the audit) because it bundles every grammar it knows. The
 * parser only ever asks `getWasmPath` for the 32 values of `LANG_GRAMMARS`
 * (`src/parser/tree-sitter.ts`) plus the lazily loaded `sql` grammar used by
 * the SQL parser (`src/indexer/plugins/language/sql/sql-parser.ts`). The rest
 * — ~72 MB of dead parse tables — is never opened at runtime.
 *
 * Runs as a best-effort step in the root postinstall chain after npm has
 * unpacked dependencies. Like the other postinstall helpers:
 *   - never fails the install (all errors swallowed, always exits 0);
 *   - runs in both dev checkouts and global installs — local installs benefit
 *     too, and the kept list covers every runtime/test grammar;
 *   - opt out with TRACE_MCP_SKIP_GRAMMAR_PRUNE=1 or TRACE_MCP_NO_POSTINSTALL=1;
 *   - only removes direct child directories of `tree-sitter-wasm/out`, never
 *     follows symlinks, and verifies the package name before touching it.
 *
 * Shared-hoisting caveat: if another package in the same node_modules also
 * resolves `tree-sitter-wasm` and needs a grammar outside this list, pruning the
 * hoisted copy would remove it. trace-mcp is the only consumer in the shipped
 * npm graph, and the opt-out env vars cover unusual workspace layouts.
 */

import fs from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const PKG_ROOT = path.resolve(__dirname, '..');

/**
 * Must stay in sync with `LANG_GRAMMARS` in `src/parser/tree-sitter.ts`, plus
 * `sql` (lazy parser not yet registered in LANG_GRAMMARS).
 * `tests/scripts/prune-tree-sitter-wasm.test.ts` fails if they drift.
 */
export const KEPT_GRAMMARS = [
  'bash',
  'c',
  'c_sharp',
  'cpp',
  'css',
  'dart',
  'elisp',
  'elixir',
  'elm',
  'embedded_template',
  'go',
  'html',
  'java',
  'javascript',
  'json',
  'kotlin',
  'lua',
  'objc',
  'ocaml',
  'php',
  'python',
  'ruby',
  'rust',
  'scala',
  'solidity',
  'sql',
  'swift',
  'toml',
  'tsx',
  'typescript',
  'vue',
  'yaml',
  'zig',
];

/** Locate the installed tree-sitter-wasm package from our package root. */
export function resolveTreeSitterWasmRoot(pkgRoot = PKG_ROOT) {
  try {
    const requireFromPkg = createRequire(path.join(pkgRoot, 'package.json'));
    const entry = requireFromPkg.resolve('tree-sitter-wasm');
    return path.dirname(entry);
  } catch {
    /* fall through to manual node_modules walk */
  }
  let dir = path.resolve(pkgRoot);
  for (;;) {
    const candidate = path.join(dir, 'node_modules', 'tree-sitter-wasm');
    if (fs.existsSync(path.join(candidate, 'package.json'))) return candidate;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

/**
 * Remove grammar directories outside `grammars` from a tree-sitter-wasm
 * install. Returns a summary; never throws for missing files.
 *
 * @param {{ pkgRoot?: string, outDir?: string, grammars?: readonly string[], env?: NodeJS.ProcessEnv }} [opts]
 */
export function pruneTreeSitterWasm(opts = {}) {
  const env = opts.env ?? process.env;
  if (env.TRACE_MCP_SKIP_GRAMMAR_PRUNE === '1' || env.TRACE_MCP_NO_POSTINSTALL === '1') {
    return { skipped: true, reason: 'env opt-out', outDir: null, removed: [], kept: [] };
  }

  let outDir = opts.outDir;
  if (!outDir) {
    const wasmRoot = resolveTreeSitterWasmRoot(opts.pkgRoot ?? PKG_ROOT);
    if (!wasmRoot) {
      return {
        skipped: true,
        reason: 'tree-sitter-wasm not installed',
        outDir: null,
        removed: [],
        kept: [],
      };
    }
    try {
      const manifest = JSON.parse(fs.readFileSync(path.join(wasmRoot, 'package.json'), 'utf8'));
      if (manifest?.name !== 'tree-sitter-wasm') {
        return {
          skipped: true,
          reason: `unexpected package ${manifest?.name}`,
          outDir: null,
          removed: [],
          kept: [],
        };
      }
    } catch {
      return {
        skipped: true,
        reason: 'unreadable package.json',
        outDir: null,
        removed: [],
        kept: [],
      };
    }
    outDir = path.join(wasmRoot, 'out');
  }

  if (!fs.existsSync(outDir)) {
    return { skipped: true, reason: 'out/ missing', outDir, removed: [], kept: [] };
  }

  const allowed = new Set(opts.grammars ?? KEPT_GRAMMARS);
  const entries = fs.readdirSync(outDir, { withFileTypes: true });
  const removed = [];
  const kept = [];
  for (const entry of entries) {
    if (!entry.isDirectory()) continue;
    if (allowed.has(entry.name)) {
      kept.push(entry.name);
      continue;
    }
    try {
      fs.rmSync(path.join(outDir, entry.name), { recursive: true, force: true });
      removed.push(entry.name);
    } catch {
      /* best-effort — a read-only install must not fail postinstall */
    }
  }
  kept.sort();
  removed.sort();
  return { skipped: false, outDir, removed, kept };
}

function main() {
  try {
    const result = pruneTreeSitterWasm();
    if (process.env.TRACE_MCP_PRUNE_VERBOSE === '1') {
      if (result.skipped) {
        console.log(`[prune-tree-sitter-wasm] skipped (${result.reason})`);
      } else {
        console.log(
          `[prune-tree-sitter-wasm] kept ${result.kept.length} grammars, removed ${result.removed.length}`,
        );
      }
    }
  } catch (err) {
    if (process.env.TRACE_MCP_PRUNE_VERBOSE === '1') {
      console.error(`[prune-tree-sitter-wasm] ignored error: ${err?.message ?? err}`);
    }
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
