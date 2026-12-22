/**
 * The tree-sitter grammar set trace-mcp bundles into its own dist/grammars/.
 *
 * Kept in a small side-effect-free module so tsup.config.ts can copy the
 * grammars at build time and tests can verify the list stays in sync with
 * `LANG_GRAMMARS` (src/parser/tree-sitter.ts) plus the lazily loaded `sql`
 * parser (`src/indexer/plugins/language/sql/sql-parser.ts`).
 *
 * Why own the copy instead of loading grammars from node_modules at runtime:
 * npm/pnpm can hoist `tree-sitter-wasm` to a host project's root node_modules
 * or share a pnpm virtual-store entry with other packages. Mutating that copy
 * to drop unused grammars would break those neighbours, so we never touch it:
 * the build copies only the needed grammars into trace-mcp's own dist/, and
 * the bundle resolves them relative to itself.
 */

import { cpSync, existsSync, mkdirSync, rmSync } from 'node:fs';
import path from 'node:path';

export const TREE_SITTER_GRAMMARS = [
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

/**
 * Copy the bundled grammar directories from `sourceOutDir` (tree-sitter-wasm's
 * `out/`) into `destGrammarsDir` (trace-mcp's owned `dist/grammars/`).
 *
 * The source install is read-only from our perspective: nothing outside
 * `destGrammarsDir` is mutated, so a hoisted/shared tree-sitter-wasm copy stays
 * intact for every other consumer. Refuses to write into or over the source
 * tree.
 */
export function copyTreeSitterGrammars({
  sourceOutDir,
  destGrammarsDir,
  grammars = TREE_SITTER_GRAMMARS,
}) {
  const src = path.resolve(sourceOutDir);
  const dest = path.resolve(destGrammarsDir);
  const rel = path.relative(src, dest);
  if (rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel))) {
    throw new Error(
      `Refusing to write bundled grammars inside tree-sitter-wasm source tree: ${dest}`,
    );
  }
  const missing = grammars.filter(
    (grammar) => !existsSync(path.join(src, grammar, `tree-sitter-${grammar}.wasm`)),
  );
  if (missing.length > 0) {
    throw new Error(`tree-sitter-wasm is missing required grammars: ${missing.join(', ')}`);
  }
  rmSync(dest, { recursive: true, force: true });
  mkdirSync(dest, { recursive: true });
  for (const grammar of grammars) {
    cpSync(path.join(src, grammar), path.join(dest, grammar), { recursive: true });
  }
  return { copied: [...grammars], destGrammarsDir: dest };
}

/**
 * Runtime shim replacing `tree-sitter-wasm`'s `getWasmPath`/query helpers in
 * the tsup bundle. It resolves paths under the bundle's own `./grammars/`
 * directory, so built output works without tree-sitter-wasm installed at all
 * (and without resolving a shared host copy).
 */
export function bundledTreeSitterShimSource() {
  return `import { fileURLToPath } from 'node:url';
const GRAMMARS_ROOT = new URL('./grammars/', import.meta.url);
const GRAMMAR_NAME = /^[A-Za-z0-9_]+$/;
const QUERY_NAME = /^[A-Za-z0-9_-]+$/;
function assertName(value, pattern, kind) {
  if (typeof value !== 'string' || !pattern.test(value)) {
    throw new Error('Invalid tree-sitter ' + kind + ': ' + String(value));
  }
  return value;
}
export function getWasmPath(lang) {
  const grammar = assertName(lang, GRAMMAR_NAME, 'grammar');
  return fileURLToPath(new URL(grammar + '/tree-sitter-' + grammar + '.wasm', GRAMMARS_ROOT));
}
export function getQueryPath(lang, query) {
  const grammar = assertName(lang, GRAMMAR_NAME, 'grammar');
  const queryName = assertName(query, QUERY_NAME, 'query');
  return fileURLToPath(new URL(grammar + '/' + queryName + '.scm', GRAMMARS_ROOT));
}
export function getAvailableQueries(lang) {
  assertName(lang, GRAMMAR_NAME, 'grammar');
  return {};
}
`;
}
