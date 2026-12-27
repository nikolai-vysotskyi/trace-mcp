/**
 * Isolated temporary copy of a project's working tree for `verify_patch`.
 *
 * Checks run here, never in the real workspace. VCS/extension/cache trees are
 * excluded (`.git` — directory or, in linked worktrees, pointer file — plus
 * `.next` and `PROJECT_LOCAL_DIRNAME`). Top-level dependency/build dirs checks
 * use (`node_modules`, `vendor`, `target`, `dist`) are copied into the scratch
 * tree — preferring copy-on-write file clones (`COPYFILE_FICLONE`: APFS
 * clonefile / Linux reflink, falling back to a real copy) — and never
 * symlinked back to the live workspace, so a build or test that writes into
 * them cannot mutate the real tree.
 *
 * Symlinks are re-created only when they resolve inside the project root,
 * always as relative links pointing at the copy's equivalent path (so they
 * resolve inside the copied tree, not the live workspace). Symlinks whose
 * target leaves the project root are skipped.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PROJECT_LOCAL_DIRNAME } from '../../shared/paths.js';

export const COPY_EXCLUDED_DIRS: ReadonlySet<string> = new Set([
  '.git',
  'node_modules',
  'vendor',
  'target',
  'dist',
  '.next',
  PROJECT_LOCAL_DIRNAME,
]);

/**
 * Top-level excluded dirs that are copied (CoW when supported) into the
 * scratch tree, never symlinked to the live workspace.
 */
const TOP_LEVEL_COPY_DIRS: ReadonlySet<string> = new Set([
  'node_modules',
  'vendor',
  'target',
  'dist',
]);

const MAX_COPY_DEPTH = 64;

/** `COPYFILE_FICLONE` when the platform exposes it, otherwise a normal copy. */
const COW_COPY_MODE =
  typeof fs.constants?.COPYFILE_FICLONE === 'number' ? fs.constants.COPYFILE_FICLONE : 0;

export interface IsolatedCopy {
  /** Absolute path of the copied working tree. */
  dir: string;
  /** Remove the whole temp tree (idempotent). */
  cleanup: () => void;
}

export interface IsolatedCopyOptions {
  /** Base temp dir (tests may redirect it). Defaults to `os.tmpdir()`. */
  tmpDir?: string;
}

function isInsideRoot(root: string, candidate: string): boolean {
  const rel = path.relative(root, candidate);
  return rel === '' || (!rel.startsWith('..') && !path.isAbsolute(rel));
}

function copyFileCow(srcPath: string, dstPath: string): void {
  try {
    fs.copyFileSync(srcPath, dstPath, COW_COPY_MODE);
  } catch {
    /* unreadable file — leave it out of the copy */
  }
}

/**
 * Recreate a symlink inside the copy only if its target resolves inside the
 * project root, as a RELATIVE link to the copy's equivalent path so it cannot
 * resolve to the live workspace (or outside the copy). External/dangling links
 * are skipped.
 */
function rewriteSymlinkInsideTree(
  srcPath: string,
  dstPath: string,
  sourceRoot: string,
  destRoot: string,
): void {
  let linkTarget: string;
  try {
    linkTarget = fs.readlinkSync(srcPath);
  } catch {
    return;
  }
  const resolvedSrc = path.resolve(path.dirname(srcPath), linkTarget);
  if (!isInsideRoot(sourceRoot, resolvedSrc)) return;
  const mapped = path.join(destRoot, path.relative(sourceRoot, resolvedSrc));
  const relTarget = path.relative(path.dirname(dstPath), mapped) || '.';
  try {
    // Decide the link type from the SOURCE target: on Windows the destination
    // target may not have been copied yet (NTFS readdir order can visit
    // `node_modules` before `packages`), and a file-type symlink to a directory
    // makes later stat/realpath fail with EPERM. Fall back to the copy when the
    // source is dangling, then to `file`.
    let linkType: 'dir' | 'file' = 'file';
    for (const candidate of [resolvedSrc, mapped]) {
      try {
        if (fs.statSync(candidate).isDirectory()) linkType = 'dir';
        break;
      } catch {
        /* try the next candidate */
      }
    }
    fs.symlinkSync(relTarget, dstPath, process.platform === 'win32' ? linkType : undefined);
  } catch {
    /* best-effort: a platform without symlink permission just skips the link */
  }
}

/**
 * Copy a directory tree into the isolated copy with copy-on-write file copies
 * where the filesystem supports them. `.git` is excluded at every depth
 * regardless of type; symlinks are rewritten inside the copy or skipped.
 */
function copyDirIsolated(
  srcDir: string,
  dstDir: string,
  sourceRoot: string,
  destRoot: string,
  depth = 0,
): void {
  if (depth > MAX_COPY_DEPTH) return;
  let entries: fs.Dirent[];
  try {
    entries = fs.readdirSync(srcDir, { withFileTypes: true });
  } catch {
    return;
  }
  try {
    fs.mkdirSync(dstDir, { recursive: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    // `.git` is skipped whatever its type: in a linked git worktree it is a
    // regular pointer file, not a directory.
    if (entry.name === '.git') continue;
    const srcPath = path.join(srcDir, entry.name);
    const dstPath = path.join(dstDir, entry.name);
    if (entry.isSymbolicLink()) {
      rewriteSymlinkInsideTree(srcPath, dstPath, sourceRoot, destRoot);
      continue;
    }
    if (entry.isDirectory()) {
      copyDirIsolated(srcPath, dstPath, sourceRoot, destRoot, depth + 1);
      continue;
    }
    if (entry.isFile()) copyFileCow(srcPath, dstPath);
  }
}

function copyTree(
  srcDir: string,
  dstDir: string,
  isTopLevel: boolean,
  sourceRoot: string,
  destRoot: string,
  depth = 0,
): void {
  if (depth > MAX_COPY_DEPTH) return;
  let entries: fs.Dirent[];
  try {
    entries = fs.readdirSync(srcDir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    const srcPath = path.join(srcDir, entry.name);
    const dstPath = path.join(dstDir, entry.name);

    if (COPY_EXCLUDED_DIRS.has(entry.name)) {
      if (isTopLevel && TOP_LEVEL_COPY_DIRS.has(entry.name)) {
        // Dependency/build dirs are copied, never symlinked. Resolve the real
        // source dir first and only copy it when it stays inside the project
        // root (a dependency dir symlinked outside is skipped entirely).
        try {
          const realSrc = fs.realpathSync(srcPath);
          if (isInsideRoot(sourceRoot, realSrc) && fs.statSync(realSrc).isDirectory()) {
            copyDirIsolated(realSrc, dstPath, sourceRoot, destRoot);
          }
        } catch {
          /* absent or unreadable */
        }
      }
      continue;
    }

    if (entry.isSymbolicLink()) {
      // Preserve in-project symlinks as relative links inside the copy; skip
      // links that resolve outside the project root (never copy the live
      // workspace through them, never leave a link pointing outside).
      rewriteSymlinkInsideTree(srcPath, dstPath, sourceRoot, destRoot);
      continue;
    }

    if (entry.isDirectory()) {
      try {
        fs.mkdirSync(dstPath, { recursive: true });
      } catch {
        continue;
      }
      copyTree(srcPath, dstPath, false, sourceRoot, destRoot, depth + 1);
      continue;
    }

    if (entry.isFile()) copyFileCow(srcPath, dstPath);
  }
}

/** Create an isolated copy of `root` and return it with a cleanup handle. */
export function createIsolatedCopy(root: string, opts: IsolatedCopyOptions = {}): IsolatedCopy {
  const copy = makeEmptyCopy(opts);
  // Canonical (realpath) project root so containment checks compare like with
  // like even when the workspace path itself traverses a system symlink
  // (e.g. macOS `/var` -> `/private/var`).
  let sourceRoot: string;
  try {
    sourceRoot = fs.realpathSync(root);
  } catch {
    sourceRoot = path.resolve(root);
  }
  copyTree(sourceRoot, copy.dir, true, sourceRoot, copy.dir);
  return copy;
}

// Project paths a `php` version-manager shim or repo-local wrapper may read.
const PHP_TOOLCHAIN_PATHS = ['.config', '.hermit', '.mise', 'bin/php'];

/**
 * Sandbox for a plan that only runs `php -l`: the root-level files (PHP version
 * selection reads composer.json and dotfiles there) plus `files`. Returns null
 * whenever that could differ from a full copy (symlinks, excluded dirs, a
 * project-local toolchain); the caller must then use `createIsolatedCopy`.
 */
export function createPhpLintCopy(
  root: string,
  files: string[],
  opts: IsolatedCopyOptions = {},
): IsolatedCopy | null {
  if (PHP_TOOLCHAIN_PATHS.some((rel) => fs.existsSync(path.join(root, rel)))) return null;
  const copy = makeEmptyCopy(opts);
  try {
    const wanted = new Set<string>();
    for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
      if (COPY_EXCLUDED_DIRS.has(entry.name)) continue;
      if (entry.isSymbolicLink()) throw new Error('symlink');
      if (entry.isFile()) wanted.add(entry.name);
    }
    for (const rel of files) {
      let prefix = '';
      for (const segment of path.normalize(rel).split(path.sep)) {
        if (COPY_EXCLUDED_DIRS.has(segment.toLowerCase())) throw new Error('excluded');
        prefix = path.join(prefix, segment);
        const stat = fs.lstatSync(path.join(root, prefix), { throwIfNoEntry: false });
        if (!stat) break;
        if (stat.isSymbolicLink()) throw new Error('symlink');
        if (prefix !== path.normalize(rel)) continue;
        if (!stat.isFile()) throw new Error('not a file');
        wanted.add(prefix);
      }
    }
    for (const rel of wanted) {
      const target = path.join(copy.dir, rel);
      fs.mkdirSync(path.dirname(target), { recursive: true });
      copyFileCow(path.join(root, rel), target);
    }
    return copy;
  } catch {
    copy.cleanup();
    return null;
  }
}

function makeEmptyCopy(opts: IsolatedCopyOptions): IsolatedCopy {
  const base = fs.mkdtempSync(path.join(opts.tmpDir ?? os.tmpdir(), 'trace-verify-'));
  const dir = path.join(base, 'work');
  fs.mkdirSync(dir, { recursive: true });
  let cleaned = false;
  return {
    dir,
    cleanup: () => {
      if (cleaned) return;
      cleaned = true;
      try {
        fs.rmSync(base, { recursive: true, force: true });
      } catch {
        /* best-effort temp cleanup */
      }
    },
  };
}
