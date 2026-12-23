/**
 * Git worktree snapshot used by work-profile validation.
 *
 * All git invocations use argv arrays (never a shell) and `safeGitEnv()` so a
 * hostile repository config cannot run hooks, aliases, or a pager during
 * read-only inspection. Output is parsed from NUL-delimited `git ls-files -s`
 * entries, which is exact for arbitrary filenames (spaces, quotes, unicode).
 */
import { execFileSync, spawnSync } from 'node:child_process';
import { safeGitEnv } from '../utils/git-env.js';
import { canonicalizePath } from './files.js';

const GIT_TIMEOUT_MS = 10_000;
const GIT_MAX_BUFFER = 64 * 1024 * 1024;

/**
 * `safeGitEnv()` with repository-redirect variables removed. A stray `GIT_DIR`
 * or `GIT_INDEX_FILE` in the caller's environment would otherwise make git
 * inspect a different repository than the `cwd` the caller asked about.
 */
function worktreeGitEnv(): NodeJS.ProcessEnv {
  return safeGitEnv({
    GIT_DIR: undefined,
    GIT_WORK_TREE: undefined,
    GIT_INDEX_FILE: undefined,
    GIT_COMMON_DIR: undefined,
    GIT_OBJECT_DIRECTORY: undefined,
    GIT_ALTERNATE_OBJECT_DIRECTORIES: undefined,
    GIT_NAMESPACE: undefined,
    GIT_PREFIX: undefined,
  });
}

export interface TrackedFileEntry {
  /** Octal mode string: 100644 / 100755 / 120000 / 160000. */
  mode: string;
  /** Git blob SHA-1. */
  blob: string;
  /** Index stage: 0 for a normal entry, 1-3 for an unmerged conflict. */
  stage: number;
}

export interface WorktreeSnapshot {
  /** Canonical absolute path of the worktree top-level. */
  root: string;
  /** All index entries grouped by repo-relative POSIX path. */
  entries: Map<string, TrackedFileEntry[]>;
  /** Paths with exactly one stage-0 entry (normal tracked files). */
  trackedStage0: Map<string, TrackedFileEntry>;
  trackedPaths: Set<string>;
  /** Lowercased path -> actual tracked path, for case-insensitive collision checks. */
  trackedLower: Map<string, string>;
}

export class WorktreeGitError extends Error {
  readonly code: 'NOT_A_REPOSITORY' | 'GIT_ERROR';

  constructor(code: 'NOT_A_REPOSITORY' | 'GIT_ERROR', message: string) {
    super(message);
    this.name = 'WorktreeGitError';
    this.code = code;
  }
}

function gitErrorMessage(err: unknown): string {
  if (err && typeof err === 'object') {
    const stderr = (err as { stderr?: unknown }).stderr;
    if (typeof stderr === 'string' && stderr.trim().length > 0)
      return stderr.trim().split('\n')[0]!;
    if (Buffer.isBuffer(stderr) && stderr.length > 0) {
      return stderr.toString('utf8').trim().split('\n')[0]!;
    }
    const message = (err as { message?: unknown }).message;
    if (typeof message === 'string') return message;
  }
  return String(err);
}

/**
 * Resolve the git worktree top-level containing `dir`, canonicalised through
 * realpath (macOS `/var` → `/private/var`, Windows 8.3 names). Returns `null`
 * when `dir` is not inside a git working tree or git is unavailable.
 */
export function resolveGitWorktreeRoot(dir: string): string | null {
  if (!dir) return null;
  try {
    const out = execFileSync('git', ['rev-parse', '--show-toplevel'], {
      cwd: dir,
      encoding: 'utf-8',
      stdio: ['ignore', 'pipe', 'ignore'],
      timeout: 5_000,
      env: worktreeGitEnv(),
    }).trim();
    if (!out) return null;
    return canonicalizePath(out) ?? out;
  } catch {
    return null;
  }
}

/** Parse the output of `git ls-files -s -z`. */
export function parseLsFilesOutput(output: string): Map<string, TrackedFileEntry[]> {
  const entries = new Map<string, TrackedFileEntry[]>();
  for (const record of output.split('\0')) {
    if (record.length === 0) continue;
    const tab = record.indexOf('\t');
    if (tab < 0) continue;
    const header = record.slice(0, tab).split(' ');
    const mode = header[0];
    const blob = header[1];
    const stage = Number(header[2]);
    if (!mode || !blob || !Number.isInteger(stage)) continue;
    const filePath = record.slice(tab + 1);
    if (filePath.length === 0) continue;
    const list = entries.get(filePath);
    const entry: TrackedFileEntry = { mode, blob, stage };
    if (list) list.push(entry);
    else entries.set(filePath, [entry]);
  }
  return entries;
}

/**
 * Read the worktree's git index. Throws `WorktreeGitError('GIT_ERROR')` when
 * git fails (not a repo, missing binary, timeout).
 */
export function readWorktreeSnapshot(root: string): WorktreeSnapshot {
  const canonicalRoot = canonicalizePath(root) ?? root;
  let output: string;
  try {
    output = execFileSync('git', ['-c', 'core.fsmonitor=false', 'ls-files', '-s', '-z'], {
      cwd: canonicalRoot,
      encoding: 'utf-8',
      stdio: ['ignore', 'pipe', 'pipe'],
      timeout: GIT_TIMEOUT_MS,
      maxBuffer: GIT_MAX_BUFFER,
      env: worktreeGitEnv(),
    });
  } catch (err) {
    throw new WorktreeGitError('GIT_ERROR', `git ls-files failed: ${gitErrorMessage(err)}`);
  }

  const entries = parseLsFilesOutput(output);
  const trackedStage0 = new Map<string, TrackedFileEntry>();
  const trackedLower = new Map<string, string>();
  for (const [filePath, list] of entries) {
    trackedLower.set(filePath.toLowerCase(), filePath);
    if (list.length === 1 && list[0]?.stage === 0) {
      trackedStage0.set(filePath, list[0]);
    }
  }
  return {
    root: canonicalRoot,
    entries,
    trackedStage0,
    trackedPaths: new Set(entries.keys()),
    trackedLower,
  };
}

/**
 * Ask git whether `relPath` would be ignored by `.gitignore` (including
 * nested files, `.git/info/exclude` and global excludes via git's own rules).
 *
 * Returns `true` (ignored), `false` (not ignored), or `null` when git itself
 * failed — callers treat `null` as a hard validation error rather than
 * guessing.
 */
export function isGitIgnored(root: string, relPath: string): boolean | null {
  const result = spawnSync(
    'git',
    ['-c', 'core.fsmonitor=false', 'check-ignore', '-q', '--no-index', '--', relPath],
    {
      cwd: root,
      encoding: 'utf-8',
      stdio: ['ignore', 'ignore', 'ignore'],
      timeout: 5_000,
      env: worktreeGitEnv(),
    },
  );
  if (result.error) return null;
  if (result.status === 0) return true;
  if (result.status === 1) return false;
  return null;
}
