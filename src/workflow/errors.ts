/**
 * Error types for the work-profile / focused-packet module.
 *
 * Everything here is deterministic and local: no model calls, no network, no
 * writes. Validation errors carry a machine-readable `code` per issue so
 * callers (CLI, MCP, tests) can branch without parsing prose, while the Error
 * message stays readable for humans.
 */

export type WorkProfileIssueCode =
  | 'INVALID_JSON'
  | 'DUPLICATE_KEY'
  | 'SCHEMA'
  | 'PROFILE_TOO_LARGE'
  | 'NOT_A_REPOSITORY'
  | 'GIT_ERROR'
  | 'PATH'
  | 'TRAVERSAL'
  | 'CASE_DUPLICATE'
  | 'UNTRACKED_PROFILE'
  | 'UNMERGED'
  | 'SYMLINK'
  | 'SYMLINK_FILE'
  | 'NOT_REGULAR_FILE'
  | 'INVALID_FILE_MODE'
  | 'NOT_TRACKED'
  | 'MISSING'
  | 'UNREADABLE'
  | 'CREATE_TRACKED'
  | 'CREATE_EXISTS'
  | 'CREATE_IGNORED'
  | 'CREATE_PARENT'
  | 'SELF_EDIT'
  | 'CHECK_FROZEN'
  | 'DUPLICATE_CHECK'
  | 'ARGV'
  | 'PURPOSE'
  | 'TOOL_SLOT';

export interface WorkProfileIssue {
  /** Stable machine-readable reason. */
  code: WorkProfileIssueCode;
  /** Field location, e.g. `files.2`, `checks.0.argv.1`, `$`, `(profile)`. */
  path: string;
  /** Human-readable explanation; never contains file source or secrets. */
  message: string;
}

/** One-line rendering for a single issue: `files.2: ...`. */
export function formatProfileIssue(issue: WorkProfileIssue): string {
  return `${issue.path}: ${issue.message}`;
}

/** Semicolon-separated rendering for a set of issues. */
export function formatProfileIssues(issues: readonly WorkProfileIssue[]): string {
  return issues.map(formatProfileIssue).join('; ');
}

/**
 * Thrown when a profile fails strict JSON parsing, schema bounds, or
 * validation against a git worktree.
 */
export class WorkProfileValidationError extends Error {
  readonly issues: WorkProfileIssue[];

  constructor(label: string, issues: WorkProfileIssue[]) {
    const prefix = label ? `Invalid work profile "${label}"` : 'Invalid work profile';
    super(`${prefix}: ${formatProfileIssues(issues)}`);
    this.name = 'WorkProfileValidationError';
    this.issues = issues;
  }
}

export type WorkPacketErrorCode =
  | 'EMPTY_GOAL'
  | 'GOAL_TOO_LARGE'
  | 'PROMPT_TOO_LARGE'
  | 'INVALID_SELECTION'
  | 'INVALID_OPTION';

/** Thrown when a focused work packet cannot be built within its limits. */
export class WorkPacketError extends Error {
  readonly code: WorkPacketErrorCode;

  constructor(code: WorkPacketErrorCode, message: string) {
    super(message);
    this.name = 'WorkPacketError';
    this.code = code;
  }
}
