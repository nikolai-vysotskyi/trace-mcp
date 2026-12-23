/**
 * Deterministic file helpers shared by profile validation, focused selection,
 * and packet packing: hashing, exact line slicing, and symlink-aware path
 * inspection.
 */
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { isStrictlyInside } from './path-safety.js';

/** Lowercase hex SHA-256 of UTF-8 text or raw bytes. */
export function sha256Hex(input: string | Buffer): string {
  return createHash('sha256').update(input).digest('hex');
}

/** Character offsets at which each line starts (always begins with 0). */
export function lineStarts(content: string): number[] {
  const starts: number[] = [0];
  for (let i = 0; i < content.length; i++) {
    if (content.charCodeAt(i) === 10) starts.push(i + 1);
  }
  return starts;
}

/**
 * Number of logical lines. A trailing newline terminates the last line and
 * does not create an extra empty one; an empty file has zero lines.
 */
export function countLines(content: string): number {
  if (content.length === 0) return 0;
  const count = lineStarts(content).length;
  return content.endsWith('\n') ? count - 1 : count;
}

/**
 * Exact text of lines `startLine..endLine` (1-based, inclusive), preserving
 * every character including `\r\n` line endings and the final newline of the
 * range. Returns `''` when the range is empty.
 */
export function sliceExactLines(content: string, startLine: number, endLine: number): string {
  if (content.length === 0) return '';
  const total = countLines(content);
  const start = Math.max(1, startLine);
  const end = Math.min(total, endLine);
  if (end < start) return '';
  const starts = lineStarts(content);
  const begin = starts[start - 1] ?? content.length;
  const finish = end < total ? (starts[end] ?? content.length) : content.length;
  return content.slice(begin, finish);
}

/** 1-based line number containing `offset` (clamped to the text bounds). */
export function lineNumberAtOffset(content: string, offset: number): number {
  const clamped = Math.max(0, Math.min(content.length, offset));
  let line = 1;
  for (let i = 0; i < clamped; i++) {
    if (content.charCodeAt(i) === 10) line++;
  }
  return line;
}

/** Canonical real path for an existing path, or `null` on failure. */
export function canonicalizePath(p: string): string | null {
  const realpathFn =
    typeof fs.realpathSync.native === 'function' ? fs.realpathSync.native : fs.realpathSync;
  try {
    return realpathFn(p);
  } catch {
    return null;
  }
}

/** Read an exact UTF-8 text file. Callers validate size/type first. */
export function readExactText(absPath: string): string {
  return fs.readFileSync(absPath, 'utf8');
}

/**
 * Return the repo-relative prefix (e.g. `src/link`) of the first symlink
 * encountered while walking `relPath` under `rootReal`, or `null` when every
 * inspected segment is a real entry (or missing, which callers distinguish).
 *
 * `includeFinal=false` checks ancestors only — used for create paths whose
 * final component must not exist yet.
 */
export function findSymlinkInPath(
  rootReal: string,
  relPath: string,
  opts: { includeFinal: boolean },
): string | null {
  const segments = relPath.split('/');
  const limit = opts.includeFinal ? segments.length : segments.length - 1;
  let current = rootReal;
  for (let i = 0; i < limit; i++) {
    current = path.join(current, segments[i] as string);
    let stat: fs.Stats;
    try {
      stat = fs.lstatSync(current);
    } catch {
      return null; // missing segment; the caller reports existence separately
    }
    if (stat.isSymbolicLink()) {
      return segments.slice(0, i + 1).join('/');
    }
  }
  return null;
}

/**
 * Realpath confinement: resolves symlinks and requires the target to stay
 * strictly inside `rootReal`. Returns false for missing paths.
 */
export function isRealPathInside(rootReal: string, absPath: string): boolean {
  const real = canonicalizePath(absPath);
  if (real === null) return false;
  const realRoot = canonicalizePath(rootReal) ?? rootReal;
  return isStrictlyInside(realRoot, real);
}

/** True when `err` is a Node.js ENOENT error. */
export function isEnoent(err: unknown): boolean {
  return (err as NodeJS.ErrnoException | undefined)?.code === 'ENOENT';
}
