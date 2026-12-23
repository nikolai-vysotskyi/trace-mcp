/**
 * Safe repo-relative path rules for work profiles.
 *
 * A profile is an allowlist of files a focused writer may touch. Every path
 * in it (and every path derived from a goal) is checked here before it can be
 * joined with a worktree root:
 *
 *  - repo-relative POSIX spelling only: no absolute paths, drive letters,
 *    UNC prefixes, `~`, backslashes, empty segments, `.`/`..` traversal;
 *  - no control characters, no NUL, bounded length (240 chars);
 *  - no `.git` path segment;
 *  - no hidden segments (leading `.`) for editable paths — the profile file
 *    itself may live in a hidden directory such as `.trace-mcp/`;
 *  - no segment that starts or ends with a dot or a space, and no Windows
 *    reserved device names (`CON`, `NUL`, `COM1`, …).
 *
 * These are lexical checks. Symlink escape and realpath confinement are
 * enforced separately against the filesystem in `worktree.ts` /
 * `profile-validator.ts`.
 */
import path from 'node:path';

const SEGMENT_CHAR_RE = /^[\p{L}\p{N}\p{M}_ .-]+$/u;
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/;
const DRIVE_PREFIX_RE = /^[A-Za-z]:/;

const WINDOWS_DEVICE_NAMES = new Set([
  'CON',
  'PRN',
  'AUX',
  'NUL',
  'COM1',
  'COM2',
  'COM3',
  'COM4',
  'COM5',
  'COM6',
  'COM7',
  'COM8',
  'COM9',
  'LPT1',
  'LPT2',
  'LPT3',
  'LPT4',
  'LPT5',
  'LPT6',
  'LPT7',
  'LPT8',
  'LPT9',
]);

export const PROFILE_PATH_MAX_LENGTH = 240;

export type PathSafetyCode = 'PATH' | 'TRAVERSAL';

export type PathSafetyResult = { ok: true } | { ok: false; code: PathSafetyCode; message: string };

export interface CheckProfilePathOptions {
  /**
   * Allow dot-prefixed segments (e.g. `.trace-mcp/work-profiles/shop.json`).
   * Editable file/create paths leave this off; the profile's own path opts in.
   */
  allowHiddenSegments?: boolean;
}

function isWindowsDeviceName(segment: string): boolean {
  const stem = segment.split('.')[0] ?? '';
  return WINDOWS_DEVICE_NAMES.has(stem.toUpperCase());
}

/**
 * Validate one repo-relative path. Returns a code + message on failure;
 * never touches the filesystem.
 */
export function checkProfilePath(
  raw: string,
  opts: CheckProfilePathOptions = {},
): PathSafetyResult {
  if (typeof raw !== 'string' || raw.length === 0) {
    return { ok: false, code: 'PATH', message: 'path must be a non-empty repo-relative string' };
  }
  if (raw.length > PROFILE_PATH_MAX_LENGTH) {
    return {
      ok: false,
      code: 'PATH',
      message: `path exceeds ${PROFILE_PATH_MAX_LENGTH} characters (${raw.length})`,
    };
  }
  if (CONTROL_RE.test(raw)) {
    return { ok: false, code: 'PATH', message: 'path contains control characters' };
  }
  if (raw.includes('\\')) {
    return { ok: false, code: 'PATH', message: 'path must use forward slashes' };
  }
  if (raw.startsWith('/') || raw.startsWith('~') || DRIVE_PREFIX_RE.test(raw)) {
    return { ok: false, code: 'TRAVERSAL', message: `absolute paths are not allowed: ${raw}` };
  }
  if (raw.endsWith('/')) {
    return { ok: false, code: 'PATH', message: `path must name a file, not a directory: ${raw}` };
  }

  const segments = raw.split('/');
  for (let i = 0; i < segments.length; i++) {
    const segment = segments[i] as string;
    if (segment === '') {
      return { ok: false, code: 'PATH', message: `path contains an empty segment: ${raw}` };
    }
    if (segment === '.' || segment === '..') {
      return {
        ok: false,
        code: 'TRAVERSAL',
        message: `path traversal ("..") is not allowed: ${raw}`,
      };
    }
    if (segment.toLowerCase() === '.git') {
      return { ok: false, code: 'PATH', message: `.git path segment is not allowed: ${raw}` };
    }
    if (!opts.allowHiddenSegments && segment.startsWith('.')) {
      return {
        ok: false,
        code: 'PATH',
        message: `hidden path segments are not allowed: ${raw}`,
      };
    }
    const hiddenAllowed =
      opts.allowHiddenSegments === true && segment.startsWith('.') && segment.length > 1;
    if (
      segment.startsWith(' ') ||
      segment.endsWith('.') ||
      segment.endsWith(' ') ||
      (segment.startsWith('.') && !hiddenAllowed)
    ) {
      return {
        ok: false,
        code: 'PATH',
        message: `path segment must not start or end with a dot or space: "${segment}"`,
      };
    }
    if (isWindowsDeviceName(segment)) {
      return {
        ok: false,
        code: 'PATH',
        message: `Windows device names are not allowed: "${segment}"`,
      };
    }
    if (!SEGMENT_CHAR_RE.test(segment)) {
      return {
        ok: false,
        code: 'PATH',
        message: `path contains disallowed characters: ${raw}`,
      };
    }
  }

  return { ok: true };
}

/**
 * True when `absPath` is strictly inside `rootReal` (not equal to it).
 * Lexical check only — callers must pass canonical paths when they need
 * symlink safety.
 */
export function isStrictlyInside(rootReal: string, absPath: string): boolean {
  const rel = path.relative(rootReal, absPath);
  if (rel === '' || path.isAbsolute(rel)) return false;
  // Only an actual parent hop escapes: `..foo/a.ts` is a file under the root,
  // not a traversal.
  return rel !== '..' && !rel.startsWith(`..${path.sep}`) && !rel.startsWith('../');
}
