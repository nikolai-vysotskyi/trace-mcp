/** Grammars bundled into dist/grammars (LANG_GRAMMARS + lazy sql). */
export const TREE_SITTER_GRAMMARS: readonly string[];

export function copyTreeSitterGrammars(opts: {
  sourceOutDir: string;
  destGrammarsDir: string;
  grammars?: readonly string[];
}): { copied: string[]; destGrammarsDir: string };

/** Source for the virtual runtime shim resolving ./grammars relative to the bundle. */
export function bundledTreeSitterShimSource(): string;
