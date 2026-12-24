/**
 * Isolated temporary copy of a project's working tree for `verify_patch`.
 *
 * Checks run here, never in the real workspace. VCS/build-output trees are
 * excluded (`.git`, `target`, `dist`, `.next`, `PROJECT_LOCAL_DIRNAME`).
 * Dependency trees checks need to resolve (`node_modules`, `vendor`) are
 * copied — preferring copy-on-write clones (`COPYFILE_FICLONE`: APFS clonefile
 * / Linux reflink, falling back to a real copy) — and never symlinked back to
 * the real workspace, so a build or test that writes caches/output under them
 * cannot mutate the real tree.
 *
 * Symlinks are never copied as links to their original absolute location:
 * links whose target stays inside the project root are re-pointed at the
 * corresponding path inside the copy; links that resolve outside the project
 * root are skipped, so nothing inside the copy can reach the workspace or
 * anything outside it.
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
 * Top-level excluded dirs that checks need to resolve dependencies from.
 * They are copied (CoW when supported), never symlinked.
 */
const TOP_LEVEL_DEPENDENCY_DIRS: ReadonlySet<string> = new Set(['node_modules', 'vendor']);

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
 * Recreate a symlink inside the copy only if its target lies inside the
 * project root; re-point it at the copy's equivalent path so it can never
 * reference the real workspace or an external location.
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
    fs.symlinkSync(relTarget, dstPath, process.platform === 'win32' ? 'junction' : 'dir');
  } catch {
    /* best-effort: a platform without symlink permission just skips the link */
  }
}

/**
 * Copy a directory tree into the isolated copy with copy-on-write file copies
 * where the filesystem supports them. Symlinks are rewritten inside the copy
 * or skipped (see {@link rewriteSymlinkInsideTree}).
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
      if (isTopLevel && TOP_LEVEL_DEPENDENCY_DIRS.has(entry.name)) {
        // Dependency dirs are copied, never symlinked. Resolve the real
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
      // Copy the content of file symlinks that point inside the project root;
      // skip directory symlinks and escaping links so the copy cannot pull in
      // the original tree (or anything outside it).
      try {
        const real = fs.realpathSync(srcPath);
        if (isInsideRoot(sourceRoot, real) && fs.statSync(real).isFile()) {
          copyFileCow(real, dstPath);
        }
      } catch {
        /* dangling symlink */
      }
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
  const base = fs.mkdtempSync(path.join(opts.tmpDir ?? os.tmpdir(), 'trace-verify-'));
  const dir = path.join(base, 'work');
  fs.mkdirSync(dir, { recursive: true });
  // Canonical (realpath) project root so containment checks compare like with
  // like even when the workspace path itself traverses a system symlink
  // (e.g. macOS `/var` -> `/private/var`).
  let sourceRoot: string;
  try {
    sourceRoot = fs.realpathSync(root);
  } catch {
    sourceRoot = path.resolve(root);
  }
  copyTree(path.resolve(root), dir, true, sourceRoot, dir);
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
