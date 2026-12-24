/**
 * Isolated temporary copy of a project's working tree for `verify_patch`.
 *
 * Checks run here, never in the real workspace. Heavy/build/vendored trees are
 * excluded (`.git`, `node_modules`, `vendor`, `target`, `dist`, `.next`, and
 * `PROJECT_LOCAL_DIRNAME`); top-level `node_modules` / `vendor` / `target` / `dist` are
 * symlinked from the original when present so project scripts can resolve
 * dependencies without copying them (and without running installs or touching
 * the network).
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

/** Only these top-level excluded dirs are symlinked into the copy. */
const TOP_LEVEL_SYMLINK_DIRS: ReadonlySet<string> = new Set([
  'node_modules',
  'vendor',
  'target',
  'dist',
]);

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

function safeSymlinkDir(target: string, linkPath: string): void {
  try {
    fs.symlinkSync(target, linkPath, process.platform === 'win32' ? 'junction' : 'dir');
  } catch {
    // Best-effort: a platform without symlink permission still gets a copy
    // without the dependency tree; checks relying on it will report the
    // missing module in their output.
  }
}

function copyTree(srcDir: string, dstDir: string, isTopLevel: boolean): void {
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
      if (isTopLevel && TOP_LEVEL_SYMLINK_DIRS.has(entry.name)) {
        // Only link when the entry actually exists; a dangling excluded name
        // should not create a broken link in the copy.
        try {
          fs.lstatSync(srcPath);
          safeSymlinkDir(path.resolve(srcPath), dstPath);
        } catch {
          /* absent */
        }
      }
      continue;
    }

    if (entry.isSymbolicLink()) {
      // Copy the content of file symlinks; skip directory symlinks so a cycle
      // cannot pull the original tree (or anything outside it) into the copy.
      try {
        const st = fs.statSync(srcPath);
        if (st.isFile()) fs.copyFileSync(srcPath, dstPath);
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
      copyTree(srcPath, dstPath, false);
      continue;
    }

    if (entry.isFile()) {
      try {
        fs.copyFileSync(srcPath, dstPath);
      } catch {
        /* unreadable file — leave it out of the copy */
      }
    }
  }
}

/** Create an isolated copy of `root` and return it with a cleanup handle. */
export function createIsolatedCopy(root: string, opts: IsolatedCopyOptions = {}): IsolatedCopy {
  const base = fs.mkdtempSync(path.join(opts.tmpDir ?? os.tmpdir(), 'trace-verify-'));
  const dir = path.join(base, 'work');
  fs.mkdirSync(dir, { recursive: true });
  copyTree(path.resolve(root), dir, true);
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
