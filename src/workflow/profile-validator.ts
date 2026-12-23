/**
 * Validate a work profile against a real git worktree.
 *
 * Pure rules (schema, path syntax, argv safety, tool slots) live in
 * `profile-schema.ts`; this module adds everything that needs the checkout:
 *
 *  - the profile itself is a tracked regular file, ≤64 KiB, not a symlink,
 *    and cannot list itself as editable or creatable;
 *  - every `files` entry is a tracked regular file (git mode 100644/100755,
 *    stage 0), present on disk, with no symlink anywhere in its path and a
 *    realpath that stays inside the worktree root;
 *  - every `create` entry is absent from the index and the disk, not
 *    gitignored, and sits under an existing, tracked, non-symlink parent
 *    directory inside the root;
 *  - every `checks` argv is frozen: a file named in a check command cannot be
 *    edited or created by the profile.
 *
 * No model calls, no writes, no network. Git runs with `safeGitEnv()` and
 * argv arrays only.
 */
import fs from 'node:fs';
import path from 'node:path';
import { canonicalJson } from '../tools/_common/canonical-json.js';
import {
  WorkProfileValidationError,
  type WorkProfileIssue,
  type WorkProfileIssueCode,
} from './errors.js';
import {
  canonicalizePath,
  countLines,
  findSymlinkInPath,
  isEnoent,
  isRealPathInside,
  sha256Hex,
} from './files.js';
import { checkProfilePath } from './path-safety.js';
import {
  collectFrozenPaths,
  parseWorkProfileDetailed,
  validateProfileSemantics,
  WORK_PROFILE_MAX_BYTES,
  type FrozenPathRef,
  type WorkProfile,
} from './profile-schema.js';
import {
  isGitIgnored,
  readWorktreeSnapshot,
  resolveGitWorktreeRoot,
  WorktreeGitError,
  type WorktreeSnapshot,
} from './worktree.js';

export interface ValidatedProfileFile {
  path: string;
  /** Git index mode, e.g. `100644`. */
  mode: string;
  /** Git blob SHA-1 from the index. */
  blob: string;
  bytes: number;
  /** SHA-256 of the exact file text. */
  sha256: string;
  lines: number;
}

export interface ValidatedCreatePath {
  path: string;
  /** Repo-relative parent directory, or `.` for the worktree root. */
  parent: string;
}

export interface ValidatedWorkProfile {
  /** Canonical worktree root the profile was validated against. */
  root: string;
  /** Repo-relative POSIX path of the profile file. */
  profilePath: string;
  profile: WorkProfile;
  /** SHA-256 of canonical JSON of the parsed profile. */
  profileHash: string;
  /** SHA-256 of the exact on-disk profile file text when readable. */
  profileFileHash: string | null;
  files: ValidatedProfileFile[];
  create: ValidatedCreatePath[];
  frozenPaths: FrozenPathRef[];
}

export function computeProfileHash(profile: WorkProfile): string {
  return sha256Hex(canonicalJson(profile));
}

function issue(code: WorkProfileIssueCode, at: string, message: string): WorkProfileIssue {
  return { code, path: at, message };
}

function isRegularGitMode(mode: string): boolean {
  return mode === '100644' || mode === '100755';
}

function sameOrInside(rootReal: string, absPath: string): boolean {
  const real = canonicalizePath(absPath);
  if (real === null) return false;
  const realRoot = canonicalizePath(rootReal) ?? rootReal;
  if (real === realRoot) return true;
  return isRealPathInside(realRoot, absPath);
}

function checkProfileFile(
  snapshot: WorktreeSnapshot,
  root: string,
  profilePath: string,
  issues: WorkProfileIssue[],
): void {
  const at = '(profile)';
  const entries = snapshot.entries.get(profilePath);
  if (!entries) {
    issues.push(
      issue('UNTRACKED_PROFILE', at, `profile must be a tracked regular file: ${profilePath}`),
    );
  } else if (entries.length !== 1 || entries[0]?.stage !== 0) {
    issues.push(
      issue('UNMERGED', at, `profile has unmerged or multi-stage index entries: ${profilePath}`),
    );
  } else if (entries[0].mode === '120000') {
    issues.push(
      issue('SYMLINK', at, `profile must be a regular file, not a symlink: ${profilePath}`),
    );
  } else if (!isRegularGitMode(entries[0].mode)) {
    issues.push(
      issue(
        'NOT_REGULAR_FILE',
        at,
        `profile has unsupported git mode ${entries[0].mode}: ${profilePath}`,
      ),
    );
  }

  const abs = path.join(root, profilePath);
  const symlinkAt = findSymlinkInPath(root, profilePath, { includeFinal: true });
  if (symlinkAt) {
    issues.push(
      issue(
        'SYMLINK',
        at,
        symlinkAt === profilePath
          ? `profile file is a symlink: ${profilePath}`
          : `symlink in profile path is not allowed: ${symlinkAt}`,
      ),
    );
    return;
  }

  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(abs);
  } catch (err) {
    issues.push(
      issue(
        isEnoent(err) ? 'MISSING' : 'UNREADABLE',
        at,
        isEnoent(err)
          ? `profile file is missing on disk: ${profilePath}`
          : `profile file cannot be inspected: ${profilePath}`,
      ),
    );
    return;
  }
  if (stat.isSymbolicLink()) {
    issues.push(issue('SYMLINK', at, `profile file is a symlink: ${profilePath}`));
    return;
  }
  if (!stat.isFile()) {
    issues.push(issue('NOT_REGULAR_FILE', at, `profile must be a regular file: ${profilePath}`));
    return;
  }
  if (!sameOrInside(root, abs)) {
    issues.push(
      issue('SYMLINK', at, `profile path escapes worktree root via symlink: ${profilePath}`),
    );
  }
}

function validateProfileFiles(
  profile: WorkProfile,
  snapshot: WorktreeSnapshot,
  root: string,
  issues: WorkProfileIssue[],
): ValidatedProfileFile[] {
  const validated: ValidatedProfileFile[] = [];
  profile.files.forEach((filePath, index) => {
    const at = `files.${index}`;
    if (!checkProfilePath(filePath).ok) return; // syntax issue already recorded

    const entries = snapshot.entries.get(filePath);
    const stage0 = snapshot.trackedStage0.get(filePath);
    if (!entries) {
      issues.push(issue('NOT_TRACKED', at, `file is not tracked by git: ${filePath}`));
    } else if (entries.length !== 1 || entries[0]?.stage !== 0) {
      issues.push(issue('UNMERGED', at, `file has unmerged index entries: ${filePath}`));
    } else if (stage0?.mode === '120000') {
      issues.push(issue('SYMLINK_FILE', at, `file is a tracked symlink: ${filePath}`));
    } else if (stage0?.mode === '160000') {
      issues.push(
        issue('NOT_REGULAR_FILE', at, `gitlink (submodule) is not a regular file: ${filePath}`),
      );
    } else if (stage0 && !isRegularGitMode(stage0.mode)) {
      issues.push(
        issue('INVALID_FILE_MODE', at, `unsupported git mode ${stage0.mode} for ${filePath}`),
      );
    }

    const symlinkAt = findSymlinkInPath(root, filePath, { includeFinal: true });
    if (symlinkAt) {
      if (symlinkAt === filePath) {
        issues.push(issue('SYMLINK_FILE', at, `file is a symlink: ${filePath}`));
      } else {
        issues.push(issue('SYMLINK', at, `symlink in path is not allowed: ${symlinkAt}`));
      }
      return;
    }

    const abs = path.join(root, filePath);
    let stat: fs.Stats;
    try {
      stat = fs.lstatSync(abs);
    } catch (err) {
      issues.push(
        issue(
          isEnoent(err) ? 'MISSING' : 'UNREADABLE',
          at,
          isEnoent(err)
            ? `file does not exist on disk: ${filePath}`
            : `file cannot be inspected: ${filePath}`,
        ),
      );
      return;
    }
    if (stat.isSymbolicLink()) {
      issues.push(issue('SYMLINK_FILE', at, `file is a symlink: ${filePath}`));
      return;
    }
    if (!stat.isFile()) {
      issues.push(issue('NOT_REGULAR_FILE', at, `not a regular file: ${filePath}`));
      return;
    }
    if (!sameOrInside(root, abs)) {
      issues.push(issue('SYMLINK', at, `path escapes worktree root via symlink: ${filePath}`));
      return;
    }

    let content: string;
    try {
      content = fs.readFileSync(abs, 'utf8');
    } catch {
      issues.push(issue('UNREADABLE', at, `file could not be read: ${filePath}`));
      return;
    }
    validated.push({
      path: filePath,
      mode: stage0?.mode ?? '100644',
      blob: stage0?.blob ?? '',
      bytes: Buffer.byteLength(content, 'utf8'),
      sha256: sha256Hex(content),
      lines: countLines(content),
    });
  });
  return validated;
}

function validateCreatePaths(
  profile: WorkProfile,
  snapshot: WorktreeSnapshot,
  root: string,
  issues: WorkProfileIssue[],
): ValidatedCreatePath[] {
  const validated: ValidatedCreatePath[] = [];
  profile.create.forEach((createPath, index) => {
    const at = `create.${index}`;
    if (!checkProfilePath(createPath).ok) return; // syntax issue already recorded

    let alreadyTracked = false;
    if (snapshot.entries.has(createPath)) {
      alreadyTracked = true;
      issues.push(issue('CREATE_TRACKED', at, `create path is already tracked: ${createPath}`));
    } else {
      const lowerCollision = snapshot.trackedLower.get(createPath.toLowerCase());
      if (lowerCollision) {
        alreadyTracked = true;
        issues.push(
          issue(
            'CREATE_TRACKED',
            at,
            `create path collides with tracked path "${lowerCollision}" (case-insensitive): ${createPath}`,
          ),
        );
      }
    }

    const abs = path.join(root, createPath);
    // A tracked path normally exists on disk too; one root-cause issue is
    // clearer than also reporting CREATE_EXISTS for the same file.
    if (!alreadyTracked) {
      try {
        fs.lstatSync(abs);
        issues.push(
          issue('CREATE_EXISTS', at, `create path already exists on disk: ${createPath}`),
        );
      } catch (err) {
        if (!isEnoent(err)) {
          issues.push(issue('UNREADABLE', at, `create path cannot be inspected: ${createPath}`));
        }
      }
    }

    const symlinkAt = findSymlinkInPath(root, createPath, { includeFinal: false });
    if (symlinkAt) {
      issues.push(issue('SYMLINK', at, `symlink in path is not allowed: ${symlinkAt}`));
      return;
    }

    const parentRelRaw = path.posix.dirname(createPath);
    const parentRel = parentRelRaw === '.' ? '' : parentRelRaw;
    const parentAbs = parentRel ? path.join(root, parentRel) : root;
    const parentLabel = parentRel || '.';
    let parentStat: fs.Stats;
    try {
      parentStat = fs.lstatSync(parentAbs);
    } catch (err) {
      issues.push(
        issue(
          isEnoent(err) ? 'CREATE_PARENT' : 'UNREADABLE',
          at,
          isEnoent(err)
            ? `parent directory does not exist: ${parentLabel}`
            : `parent directory cannot be inspected: ${parentLabel}`,
        ),
      );
      return;
    }
    if (parentStat.isSymbolicLink()) {
      issues.push(issue('SYMLINK', at, `symlink in path is not allowed: ${parentLabel}`));
      return;
    }
    if (!parentStat.isDirectory()) {
      issues.push(issue('CREATE_PARENT', at, `parent is not a directory: ${parentLabel}`));
      return;
    }
    if (!sameOrInside(root, parentAbs)) {
      issues.push(
        issue('SYMLINK', at, `parent directory escapes worktree root via symlink: ${parentLabel}`),
      );
      return;
    }
    if (parentRel !== '') {
      const prefix = `${parentRel}/`;
      let trackedParent = false;
      for (const tracked of snapshot.trackedPaths) {
        if (tracked.startsWith(prefix)) {
          trackedParent = true;
          break;
        }
      }
      if (!trackedParent) {
        issues.push(
          issue('CREATE_PARENT', at, `parent directory is not tracked by git: ${parentRel}`),
        );
      }
    }

    const ignored = isGitIgnored(root, createPath);
    if (ignored === true) {
      issues.push(
        issue('CREATE_IGNORED', at, `create path is ignored by .gitignore: ${createPath}`),
      );
    } else if (ignored === null) {
      issues.push(issue('GIT_ERROR', at, `git check-ignore failed for create path: ${createPath}`));
    }

    validated.push({ path: createPath, parent: parentLabel });
  });
  return validated;
}

/**
 * Validate a parsed profile against the git worktree containing `root`.
 * Throws `WorkProfileValidationError` with every issue found (deterministic
 * order: profile, semantics, self-edit, files, create).
 */
export function validateWorkProfile(
  profile: WorkProfile,
  opts: { root: string; profilePath: string },
): ValidatedWorkProfile {
  const label = profile.name || opts.profilePath || '<profile>';
  const root = resolveGitWorktreeRoot(opts.root);
  if (!root) {
    throw new WorkProfileValidationError(label, [
      issue('NOT_A_REPOSITORY', '(root)', `not inside a git work tree: ${opts.root}`),
    ]);
  }

  let snapshot: WorktreeSnapshot;
  try {
    snapshot = readWorktreeSnapshot(root);
  } catch (err) {
    const message = err instanceof WorktreeGitError ? err.message : String(err);
    throw new WorkProfileValidationError(label, [issue('GIT_ERROR', '(root)', message)]);
  }

  const profilePathIssues: WorkProfileIssue[] = [];
  const profileSyntax = checkProfilePath(opts.profilePath, { allowHiddenSegments: true });
  if (!profileSyntax.ok) {
    profilePathIssues.push(issue(profileSyntax.code, '(profile)', profileSyntax.message));
  } else {
    checkProfileFile(snapshot, root, opts.profilePath, profilePathIssues);
  }

  const semanticIssues = validateProfileSemantics(profile);

  // Self-edit: the profile may not list itself (case-insensitive on every OS,
  // matching how a case-insensitive filesystem would resolve it).
  const selfEditIssues: WorkProfileIssue[] = [];
  if (profileSyntax.ok) {
    const profileLower = opts.profilePath.toLowerCase();
    profile.files.forEach((filePath, index) => {
      if (filePath.toLowerCase() === profileLower) {
        selfEditIssues.push(
          issue('SELF_EDIT', `files.${index}`, `profile may not edit itself: ${opts.profilePath}`),
        );
      }
    });
    profile.create.forEach((createPath, index) => {
      if (createPath.toLowerCase() === profileLower) {
        selfEditIssues.push(
          issue(
            'SELF_EDIT',
            `create.${index}`,
            `profile may not create itself: ${opts.profilePath}`,
          ),
        );
      }
    });
  }

  const fileIssues: WorkProfileIssue[] = [];
  const validatedFiles = validateProfileFiles(profile, snapshot, root, fileIssues);
  const createIssues: WorkProfileIssue[] = [];
  const validatedCreate = validateCreatePaths(profile, snapshot, root, createIssues);

  const issues = [
    ...profilePathIssues,
    ...semanticIssues,
    ...selfEditIssues,
    ...fileIssues,
    ...createIssues,
  ];
  if (issues.length > 0) throw new WorkProfileValidationError(label, issues);

  let profileFileHash: string | null = null;
  try {
    const text = fs.readFileSync(path.join(root, opts.profilePath), 'utf8');
    profileFileHash = sha256Hex(text);
  } catch {
    profileFileHash = null;
  }

  return {
    root,
    profilePath: opts.profilePath,
    profile,
    profileHash: computeProfileHash(profile),
    profileFileHash,
    files: validatedFiles,
    create: validatedCreate,
    frozenPaths: collectFrozenPaths(profile),
  };
}

export interface LoadWorkProfileOptions {
  /** Directory inside the git worktree (typically the worktree root). */
  root: string;
  /** Repo-relative POSIX path of the profile JSON file. */
  profilePath: string;
  /** Override the 64 KiB profile size ceiling (tests/examples only). */
  maxBytes?: number;
}

/**
 * Read a profile file from a git worktree, strict-parse it, and validate it
 * against that worktree. Throws `WorkProfileValidationError` on any failure.
 */
export function loadWorkProfile(opts: LoadWorkProfileOptions): ValidatedWorkProfile {
  const fallbackLabel = opts.profilePath || '<profile>';
  const root = resolveGitWorktreeRoot(opts.root);
  if (!root) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue('NOT_A_REPOSITORY', '(root)', `not inside a git work tree: ${opts.root}`),
    ]);
  }

  const syntax = checkProfilePath(opts.profilePath, { allowHiddenSegments: true });
  if (!syntax.ok) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue(syntax.code, '(profile)', syntax.message),
    ]);
  }

  const symlinkAt = findSymlinkInPath(root, opts.profilePath, { includeFinal: true });
  if (symlinkAt) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue(
        'SYMLINK',
        '(profile)',
        symlinkAt === opts.profilePath
          ? `profile file is a symlink: ${opts.profilePath}`
          : `symlink in profile path is not allowed: ${symlinkAt}`,
      ),
    ]);
  }

  const abs = path.join(root, opts.profilePath);
  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(abs);
  } catch (err) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue(
        isEnoent(err) ? 'UNTRACKED_PROFILE' : 'UNREADABLE',
        '(profile)',
        isEnoent(err)
          ? `profile file does not exist: ${opts.profilePath}`
          : `profile file cannot be inspected: ${opts.profilePath}`,
      ),
    ]);
  }
  if (stat.isSymbolicLink()) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue('SYMLINK', '(profile)', `profile file is a symlink: ${opts.profilePath}`),
    ]);
  }
  if (!stat.isFile()) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue('NOT_REGULAR_FILE', '(profile)', `profile must be a regular file: ${opts.profilePath}`),
    ]);
  }
  if (!sameOrInside(root, abs)) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue(
        'SYMLINK',
        '(profile)',
        `profile path escapes worktree root via symlink: ${opts.profilePath}`,
      ),
    ]);
  }

  const maxBytes = opts.maxBytes ?? WORK_PROFILE_MAX_BYTES;
  if (stat.size > maxBytes) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue(
        'PROFILE_TOO_LARGE',
        '(profile)',
        `profile is ${stat.size} bytes, exceeding the ${maxBytes} byte limit`,
      ),
    ]);
  }

  let text: string;
  try {
    text = fs.readFileSync(abs, 'utf8');
  } catch {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue('UNREADABLE', '(profile)', `profile file could not be read: ${opts.profilePath}`),
    ]);
  }
  const byteLength = Buffer.byteLength(text, 'utf8');
  if (byteLength > maxBytes) {
    throw new WorkProfileValidationError(fallbackLabel, [
      issue(
        'PROFILE_TOO_LARGE',
        '(profile)',
        `profile is ${byteLength} bytes, exceeding the ${maxBytes} byte limit`,
      ),
    ]);
  }

  const parsed = parseWorkProfileDetailed(text);
  if (!parsed.ok) {
    throw new WorkProfileValidationError(opts.profilePath, parsed.issues);
  }

  return validateWorkProfile(parsed.profile, { root, profilePath: opts.profilePath });
}
