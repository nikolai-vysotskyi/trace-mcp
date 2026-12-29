/**
 * Shared shapes for the delegated one-shot verify workflow.
 *
 * `get_task_context(mode: "pack")` writes a pack to
 * `task_packs/<packId>.json`; `verify_patch` reads it back, applies a patch in
 * an isolated copy of the working tree, runs the pack's checks and returns a
 * compact JSON result. See docs/configuration.md ("Patch verification").
 */
import type { TraceMcpConfig } from '../../config.js';

export type VerifyConfig = NonNullable<TraceMcpConfig['verify']>;

/** A file entry as persisted by the pack builder in `task_packs/<packId>.json`. */
export interface TaskPackFile {
  path: string;
  status?: string;
  /** A fallback scaffold suggestion that may be omitted from a create-mode patch. */
  optional?: boolean;
  sha256?: string;
  content?: string;
  [key: string]: unknown;
}

/**
 * A check as persisted by the pack. Packs store argv arrays (`["node",
 * "--check", "app.js"]`); config `verify.checks` stores shell command strings.
 * The runner accepts both.
 */
export interface PackCheck {
  name?: string;
  command: string | string[];
  timeoutMs?: number;
  timeout_ms?: number;
}

export interface TaskPack {
  packId?: string;
  task?: string;
  mode?: string;
  root?: string;
  base?: string | null;
  files?: TaskPackFile[];
  checks?: PackCheck[];
  /** Allowed-path override, if a pack carries one separately. */
  allowedPaths?: string[];
  maxAttempts?: number;
  max_attempts?: number;
  /** Attempt counter persisted across calls. */
  attempts?: number;
  attempt?: number;
  failedAttempts?: number;
  exhausted?: boolean;
  lastResult?: VerifyPatchResult;
  /** Checks found to fail without any patch; not run again for this pack. */
  skippedChecks?: string[];
  /**
   * sha256 of check-defining files (tests, manifests, helper scripts named by
   * checks) captured when the pack was built. Verification refuses a patch if
   * any of them changed in the workspace since.
   */
  checkSources?: Record<string, string>;
  [key: string]: unknown;
}

export interface PatchEdit {
  file: string;
  old: string;
  new: string;
}

export interface PatchSpec {
  files?: Record<string, string>;
  edits?: PatchEdit[];
}

export interface CheckResult {
  name: string;
  ok: boolean;
  exitCode: number | null;
  /** First <=240 chars of failing output (omitted when the check passed). */
  failure?: string;
  /** Why a passing check could not judge the change (omitted when it could). */
  note?: string;
  /** True when the check hit its timeout and was killed. */
  timedOut?: boolean;
  /** True when a test runner exited 0 without running any test. */
  zeroTests?: boolean;
}

export type NextAction = 'done' | 'fix' | 'apply' | 'exhausted' | 'agent';

export interface VerifyPatchResult {
  ok: boolean;
  packId?: string;
  attempt?: number;
  maxAttempts?: number;
  checks?: CheckResult[];
  changedFiles?: string[];
  applied?: boolean;
  logRef?: string;
  next: NextAction;
  error?: string;
  missingFiles?: string[];
  /** Checks that also fail without the patch, so they did not judge it. */
  skippedChecks?: string[];
  exhausted?: boolean;
}
