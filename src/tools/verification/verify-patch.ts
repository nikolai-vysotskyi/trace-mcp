/**
 * `verify_patch` — verify a delegated one-shot patch in an isolated copy.
 *
 * Flow:
 *   load pack -> validate patch paths against the pack allowlist -> copy the
 *   working tree to a temp dir (heavy dirs excluded) -> apply files + edits in
 *   memory and write them to the copy -> run the pack's checks inside the copy
 *   -> persist full logs + attempt counters -> return a compact JSON summary.
 *
 * Only when every check passes AND the caller passed `apply_on_pass: true` is
 * the same patch applied to the real workspace, after re-validating the pack's
 * pre-image sha256 hashes (otherwise `error: "stale"`, nothing written). Never
 * commits. Validation errors return `error` + `next: "fix"` without counting
 * an attempt.
 */
import fs from 'node:fs';
import path from 'node:path';
import { atomicWriteBuffer, atomicWriteString } from '../../utils/atomic-write.js';
import {
  formatAttemptLog,
  isPhpLintOnlyPlan,
  resolveChecks,
  resolvePhpInterpreter,
  runChecks,
  toCompactCheck,
  type ExecutedCheck,
} from './checks.js';
import { protectedCheckPaths } from './check-paths.js';
import { type IsolatedCopy, createIsolatedCopy, createPhpLintCopy } from './isolated-copy.js';
import { isProvingCheck, testChecksByName } from './test-checks.js';
import { isValidPackId, packFilePath, readPack, writePack, writeVerifyLog } from './pack-store.js';
import {
  allowedPathsFor,
  normalizeRelPath,
  planPatch,
  resolveContainedPath,
  sha256Hex,
  touchedPaths,
  validatePatch,
  validateWriteTarget,
} from './patch-plan.js';
import { WEB_SOUND_CHECK_NAME } from './web-checks.js';
import { WEB_LAYOUT_CHECK_NAME } from './web-layout-check.js';
import type { NextAction, PatchSpec, TaskPack, VerifyConfig, VerifyPatchResult } from './types.js';

export interface VerifyPatchInput {
  packId: string;
  patch: PatchSpec | unknown;
  applyOnPass?: boolean;
  /** The caller will not retry; by default this follows the pack's attempt budget. */
  lastAttempt?: boolean;
}

export interface VerifyPatchDeps {
  /** The real project workspace root the pack belongs to. */
  projectRoot: string;
  /** Parsed (or partial) trace-mcp config; only `verify` is read. */
  config?: { verify?: Partial<VerifyConfig> | null } | Record<string, unknown>;
  /**
   * Do not judge the patch by checks that also fail without it; list them in
   * `skippedChecks`. One-shot leaves this off and handles them itself.
   */
  skipFailingBaseline?: boolean;
  /**
   * The pack is a starting point, not a boundary: an agent may also edit files it
   * found itself. One-shot leaves this off, because it sees only the pack.
   */
  anyProjectFile?: boolean;
  /**
   * One-shot: a patch judged only by syntax/lint checks is not verified. It
   * must not apply or report ok; the caller hands the task to an agent instead.
   */
  requireProvingCheck?: boolean;
}

/**
 * The failed checks that also fail on the unpatched tree. Per-file syntax checks
 * are left out: they only exist for changed files, so the patch owns them.
 */
export async function checksFailingWithoutPatch(
  pack: TaskPack,
  failed: ReadonlySet<string>,
  root: string,
  verifyConfig: Partial<VerifyConfig> | null | undefined,
): Promise<string[]> {
  const copy = createIsolatedCopy(root);
  try {
    const testOptions = {
      projectRoot: root,
      phpInterpreter: () => resolvePhpInterpreter(copy.dir),
    };
    // Test checks are resolved at verification time from the changed files,
    // which the unpatched baseline does not have: rebuild them by name.
    const checks = [
      ...resolveChecks(pack, verifyConfig, [], copy.dir, { projectRoot: root }),
      ...testChecksByName(failed, copy.dir, testOptions),
    ].filter((check) => failed.has(check.name));
    return (await runChecks(checks, copy.dir)).filter((r) => !r.ok).map((r) => r.name);
  } finally {
    copy.cleanup();
  }
}

const DEFAULT_MAX_ATTEMPTS = 3;
const SOFT_WEB_CHECKS = new Set([WEB_LAYOUT_CHECK_NAME, WEB_SOUND_CHECK_NAME]);

/** A check that could not finish or start says nothing about the patch. */
function isInfrastructureFailure(check: ExecutedCheck): boolean {
  return check.timedOut || check.spawnError !== undefined || check.exitCode === 127;
}

function describeInfrastructureFailures(failed: ExecutedCheck[]): string {
  const parts = failed.map((check) => {
    if (check.timedOut) return `check ${check.name} ${check.failure ?? 'timed out'}`;
    const detail = check.failure ? `: ${check.failure}` : '';
    return `check ${check.name} could not start (exit ${check.exitCode ?? 127})${detail}`;
  });
  return `${parts.join('; ')}; the patch was not judged`;
}

function toNonNegInt(value: unknown, fallback = 0): number {
  if (typeof value === 'number' && Number.isFinite(value) && value >= 0) return Math.floor(value);
  return fallback;
}

function clampMaxAttempts(value: unknown): number {
  const n = toNonNegInt(value, DEFAULT_MAX_ATTEMPTS);
  if (n < 1) return 1;
  if (n > 10) return 10;
  return n;
}

function validationFailure(
  packId: string,
  error: string,
  attempt: number,
  maxAttempts: number,
): VerifyPatchResult {
  return { ok: false, packId, attempt, maxAttempts, error, applied: false, next: 'fix' };
}

function missingNewFilesFailure(
  packId: string,
  missing: string[],
  attempt: number,
  maxAttempts: number,
): VerifyPatchResult {
  return {
    ok: false,
    packId,
    attempt,
    maxAttempts,
    error: `missing new files: ${missing.join(', ')}`,
    missingFiles: missing,
    applied: false,
    next: 'fix',
  };
}

/**
 * Create-mode completeness: one patch must supply every `status: "new"` pack
 * file (in `patch.files`) unless it is an optional scaffold suggestion or
 * already exists in the scratch copy.
 * Missing files are reported as a validation error before any check runs or
 * an attempt is counted.
 */
function findMissingNewFiles(
  pack: TaskPack,
  patchFilePaths: Set<string>,
  copyDir: string,
): string[] {
  if (String(pack.mode ?? '').toLowerCase() !== 'create') return [];
  const files = Array.isArray(pack.files) ? pack.files : [];
  const missing = new Set<string>();
  for (const entry of files) {
    if (!entry || typeof entry !== 'object') continue;
    if (entry.status !== 'new' || entry.optional === true) continue;
    const norm = normalizeRelPath(entry.path);
    if (!norm) continue;
    if (patchFilePaths.has(norm)) continue;
    const contained = resolveContainedPath(copyDir, norm);
    if (contained.ok && pathExists(contained.abs)) continue;
    missing.add(norm);
  }
  return [...missing].sort();
}

function readTextIfExists(absPath: string): string | null {
  try {
    return fs.readFileSync(absPath, 'utf8');
  } catch {
    return null;
  }
}

/** First check-defining file whose content differs from the pack snapshot. */
function firstChangedCheckSource(
  checkSources: Record<string, string> | undefined,
  root: string,
): string | null {
  if (!checkSources || typeof checkSources !== 'object') return null;
  for (const [rel, expected] of Object.entries(checkSources)) {
    if (typeof expected !== 'string') continue;
    const norm = normalizeRelPath(rel);
    if (!norm) continue;
    const contained = resolveContainedPath(root, norm);
    const content = contained.ok ? readTextIfExists(contained.abs) : null;
    if (content === null || sha256Hex(content) !== expected) return norm;
  }
  return null;
}

function pathExists(absPath: string): boolean {
  try {
    fs.lstatSync(absPath);
    return true;
  } catch {
    return false;
  }
}

function persistPack(packId: string, pack: TaskPack): void {
  try {
    writePack(packId, pack);
  } catch {
    // A read-only data dir should not turn a completed verification into a
    // thrown error; the result still reports what happened.
  }
}

/**
 * Check every existing pack file against its stored pre-image sha256 (and that
 * files the pack marks `new` still do not exist). Returns true when the
 * workspace drifted since the pack was built.
 */
function isWorkspaceStale(pack: TaskPack, root: string): boolean {
  if (!Array.isArray(pack.files)) return false;
  for (const entry of pack.files) {
    const norm = normalizeRelPath(entry?.path);
    if (!norm) continue;
    const contained = resolveContainedPath(root, norm);
    // A pre-image path that escapes the workspace through a symlink cannot be
    // trusted as matching — treat it as drift and refuse to apply.
    if (!contained.ok) return true;
    const abs = contained.abs;

    let expected =
      typeof entry.sha256 === 'string' && entry.sha256.length > 0
        ? entry.sha256.toLowerCase()
        : null;
    if (
      !expected &&
      typeof entry.content === 'string' &&
      entry.status !== 'new' &&
      !entry.truncated
    ) {
      expected = sha256Hex(entry.content);
    }
    if (expected) {
      const current = readTextIfExists(abs);
      if (current === null || sha256Hex(current) !== expected) return true;
      continue;
    }
    if (entry.status === 'new' && pathExists(abs)) return true;
  }
  return false;
}

function writePlannedToCopy(
  copyDir: string,
  writes: Map<string, string>,
  exclusivePaths: ReadonlySet<string>,
): string | null {
  for (const [rel, content] of writes) {
    const target = validateWriteTarget(copyDir, rel);
    if (!target.ok) return target.error;
    try {
      fs.mkdirSync(path.dirname(target.abs), { recursive: true });
      atomicWriteString(target.abs, content, {
        trailingNewline: false,
        rejectSymlinks: true,
        noReplace: exclusivePaths.has(rel),
      });
    } catch (err) {
      return `cannot write in isolated copy: ${rel}: ${err instanceof Error ? err.message : String(err)}`;
    }
  }
  return null;
}

function applyWritesToWorkspace(
  root: string,
  writes: Map<string, string>,
  exclusivePaths: ReadonlySet<string>,
): string | null {
  const targets: Array<{ rel: string; content: string; original: Buffer | null }> = [];
  for (const [rel, content] of writes) {
    const target = validateWriteTarget(root, rel);
    if (!target.ok) return target.error;
    const exists = pathExists(target.abs);
    if (exists && exclusivePaths.has(rel)) return 'stale';
    try {
      const original = exists ? fs.readFileSync(target.abs) : null;
      targets.push({ rel, content, original });
    } catch (err) {
      return `cannot snapshot ${rel}: ${err instanceof Error ? err.message : String(err)}`;
    }
  }

  const applied: typeof targets = [];
  for (const entry of targets) {
    const { rel, content } = entry;
    try {
      const target = validateWriteTarget(root, rel);
      if (!target.ok) throw new Error(target.error);
      fs.mkdirSync(path.dirname(target.abs), { recursive: true });
      atomicWriteString(target.abs, content, {
        trailingNewline: false,
        rejectSymlinks: true,
        noReplace: exclusivePaths.has(rel),
      });
      applied.push(entry);
    } catch (err) {
      const failures: string[] = [];
      for (const previous of applied.reverse()) {
        try {
          const target = validateWriteTarget(root, previous.rel);
          if (!target.ok) throw new Error(target.error);
          if (previous.original === null) fs.unlinkSync(target.abs);
          else atomicWriteBuffer(target.abs, previous.original);
        } catch {
          failures.push(previous.rel);
        }
      }
      const stale = exclusivePaths.has(rel) && (err as NodeJS.ErrnoException).code === 'EEXIST';
      const error = stale
        ? 'stale'
        : `apply failed for ${rel}: ${err instanceof Error ? err.message : String(err)}`;
      return failures.length ? `${error}; rollback failed for ${failures.join(', ')}` : error;
    }
  }
  return null;
}

export async function verifyPatch(
  input: VerifyPatchInput,
  deps: VerifyPatchDeps,
): Promise<VerifyPatchResult> {
  const rawConfig = deps.config as Record<string, unknown> | undefined;
  const verifyConfig = ((rawConfig?.verify as Partial<VerifyConfig> | null | undefined) ??
    {}) as Partial<VerifyConfig>;
  const configMaxAttempts = clampMaxAttempts(verifyConfig.max_attempts);

  const requestedId = typeof input.packId === 'string' ? input.packId : String(input.packId ?? '');
  if (!isValidPackId(input.packId)) {
    return validationFailure(requestedId, 'invalid pack_id', 0, configMaxAttempts);
  }
  const packId = input.packId;
  const pack = readPack(packId);
  if (!pack) {
    const exists = fs.existsSync(packFilePath(packId));
    return validationFailure(
      packId,
      exists ? 'invalid pack' : 'unknown pack',
      0,
      configMaxAttempts,
    );
  }

  const maxAttempts = clampMaxAttempts(
    pack.maxAttempts ?? pack.max_attempts ?? verifyConfig.max_attempts,
  );
  const priorAttempts = toNonNegInt(pack.attempts ?? pack.attempt ?? 0);
  const priorFailed = toNonNegInt(pack.failedAttempts ?? 0);
  const hasFailedCounter =
    typeof pack.failedAttempts === 'number' && Number.isFinite(pack.failedAttempts);
  const root = path.resolve(deps.projectRoot);

  if (verifyConfig.enabled === false) {
    return validationFailure(packId, 'verification disabled', priorAttempts, maxAttempts);
  }
  if (typeof pack.root === 'string' && pack.root.length > 0 && path.resolve(pack.root) !== root) {
    return validationFailure(packId, 'pack root mismatch', priorAttempts, maxAttempts);
  }

  // Exhausted: the failed-attempt budget is spent (or a pack built before
  // this counter existed already reached maxAttempts without a passing run).
  // Replay the last compact summary and run nothing.
  const exhausted =
    pack.exhausted === true ||
    priorFailed >= maxAttempts ||
    (!hasFailedCounter && priorAttempts >= maxAttempts && pack.lastResult?.ok !== true);
  if (exhausted) {
    const last =
      pack.lastResult && typeof pack.lastResult === 'object' ? pack.lastResult : undefined;
    return {
      ...(last ?? {}),
      ok: false,
      packId,
      attempt: last?.attempt ?? priorAttempts,
      maxAttempts,
      applied: false,
      exhausted: true,
      next: 'exhausted',
    };
  }

  const allowed = allowedPathsFor(pack);
  const protectedPaths = protectedCheckPaths({
    root,
    checks: pack.checks,
    verifyChecks: verifyConfig.checks,
    protectedPaths: verifyConfig.protected_paths,
    packPaths: Array.isArray(pack.files) ? pack.files.map((file) => String(file?.path ?? '')) : [],
  });
  const mode = String(pack.mode ?? '');

  // Validate the patch structure and path allowlist before copying anything.
  const { anyProjectFile } = deps;
  const precheck = validatePatch(input.patch, {
    root,
    allowed,
    anyProjectFile,
    protectedPaths,
    mode,
  });
  if (!precheck.ok) return validationFailure(packId, precheck.error, priorAttempts, maxAttempts);

  let copy: IsolatedCopy | undefined;
  try {
    const touched = touchedPaths(input.patch);
    copy =
      (isPhpLintOnlyPlan(pack, verifyConfig, touched, root)
        ? createPhpLintCopy(root, touched)
        : null) ?? createIsolatedCopy(root);

    // Read pre-images from the copy for every referenced path, then plan the
    // patch fully in memory (all edit matches validated before any write).
    const preImages = new Map<string, string | null>();
    for (const rel of touched) {
      const contained = resolveContainedPath(copy.dir, rel);
      preImages.set(rel, contained.ok ? readTextIfExists(contained.abs) : null);
    }
    const planned = planPatch(preImages, input.patch, {
      root: copy.dir,
      allowed,
      anyProjectFile,
      protectedPaths,
      mode,
    });
    if (!planned.ok) return validationFailure(packId, planned.error, priorAttempts, maxAttempts);
    const { changedFiles, writes } = planned.plan;

    const patchFilePaths = new Set(precheck.value.files.map(([rel]) => rel));
    const createMode = String(pack.mode ?? '').toLowerCase() === 'create';
    const exclusivePaths = new Set(
      changedFiles.filter(
        (rel) => preImages.get(rel) === null && (!allowed.has(rel) || createMode),
      ),
    );
    const missing = findMissingNewFiles(pack, patchFilePaths, copy.dir);
    if (missing.length > 0) {
      return missingNewFilesFailure(packId, missing, priorAttempts, maxAttempts);
    }

    const copyWriteError = writePlannedToCopy(copy.dir, writes, exclusivePaths);
    if (copyWriteError)
      return validationFailure(packId, copyWriteError, priorAttempts, maxAttempts);

    // Check definitions must match the snapshot captured when the pack was
    // built: a manifest/test/helper changed between pack and verify would
    // otherwise silently rewrite what "passing" means. Compare against the
    // real workspace: a sparse PHP-lint copy only holds root/touched files.
    const changedCheckSource = firstChangedCheckSource(pack.checkSources, root);
    if (changedCheckSource) {
      return {
        ...validationFailure(
          packId,
          `check source changed since pack was built: ${changedCheckSource}`,
          priorAttempts,
          maxAttempts,
        ),
        next: 'agent',
      };
    }

    const skipped = new Set(pack.skippedChecks ?? []);
    const checks = resolveChecks(pack, verifyConfig, changedFiles, copy.dir, {
      projectRoot: root,
    }).filter((check) => !skipped.has(check.name));
    const noChecks = (): VerifyPatchResult => ({
      ...validationFailure(packId, 'no_checks', priorAttempts, maxAttempts),
      ...(skipped.size > 0 ? { skippedChecks: [...skipped] } : {}),
    });
    // Never let an empty check list pass vacuously: with no pack checks, no
    // configured checks and nothing detectable (e.g. a .ts/.tsx/.rs edit under
    // default config), verification did not run and must not apply.
    if (checks.length === 0) {
      return noChecks();
    }
    const attempt = priorAttempts + 1;
    let executed = await runChecks(checks, copy.dir);

    let logRef: string | undefined;
    try {
      logRef = writeVerifyLog(packId, attempt, formatAttemptLog(packId, attempt, executed));
    } catch {
      logRef = undefined;
    }
    // A timeout or a check that could not start is not a faulty patch: report
    // it for an agent to inspect without spending a retry against the patch.
    const failedExecuted = executed.filter((r) => !r.ok);
    if (failedExecuted.length > 0 && failedExecuted.every(isInfrastructureFailure)) {
      const allCouldNotStart = executed.every((r) => r.exitCode === 127);
      const result: VerifyPatchResult = {
        ok: false,
        packId,
        attempt,
        maxAttempts,
        checks: executed.map(toCompactCheck),
        changedFiles,
        ...(logRef ? { logRef } : {}),
        ...(skipped.size > 0 ? { skippedChecks: [...skipped] } : {}),
        applied: false,
        error: allCouldNotStart ? 'no_checks' : describeInfrastructureFailures(failedExecuted),
        next: 'agent',
      };
      pack.attempts = attempt;
      pack.failedAttempts = priorFailed;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }
    // Zero-test failures stay hard failures: rerunning a check that exited 0
    // with no tests on the unpatched tree would mark it as a pre-existing
    // failure and let the patch pass without any proof.
    const baselineFailed = new Set(
      failedExecuted.filter((r) => r.zeroTests !== true).map((r) => r.name),
    );
    if (deps.skipFailingBaseline && baselineFailed.size > 0 && !pack.skippedChecks && !createMode) {
      pack.skippedChecks = await checksFailingWithoutPatch(
        pack,
        baselineFailed,
        root,
        verifyConfig,
      );
      for (const name of pack.skippedChecks) skipped.add(name);
      persistPack(packId, pack);
      executed = executed.filter((r) => !skipped.has(r.name));
    }
    // Every check was skipped as failing without the patch.
    if (executed.length === 0) return noChecks();
    const compactChecks = executed.map(toCompactCheck);
    // A working page with a layout flaw or without its sound beats no page: on
    // the last attempt the flaw is a note, not a failure.
    if (
      (input.lastAttempt === true || priorFailed + 1 >= maxAttempts) &&
      executed.every((r) => r.ok || SOFT_WEB_CHECKS.has(r.name))
    ) {
      executed.forEach((flaw, i) => {
        if (flaw.ok) return;
        executed[i] = { ...flaw, ok: true };
        compactChecks[i] = {
          name: flaw.name,
          ok: true,
          exitCode: flaw.exitCode,
          note: `not fixed: ${flaw.failure}`,
        };
      });
    }
    const allOk = executed.every((r) => r.ok);

    const base = {
      packId,
      attempt,
      maxAttempts,
      checks: compactChecks,
      changedFiles,
      ...(logRef ? { logRef } : {}),
      ...(skipped.size > 0 ? { skippedChecks: [...skipped] } : {}),
    };

    // Syntax/lint alone only shows the patch parses or compiles, not that it
    // does the job. Report it as unverified and leave the workspace untouched
    // so an agent (which can look the code up) does the task instead.
    if (
      deps.requireProvingCheck === true &&
      allOk &&
      !executed.some((r) => isProvingCheck(r.name))
    ) {
      const failedAttempts = priorFailed + 1;
      const isExhausted = failedAttempts >= maxAttempts;
      const result: VerifyPatchResult = {
        ok: false,
        ...base,
        applied: false,
        error:
          `unverified: only syntax/lint checks ran (${executed.map((r) => r.name).join(', ')}); ` +
          'no test or configured check judged the change',
        next: 'agent',
        ...(isExhausted ? { exhausted: true } : {}),
      };
      pack.attempts = attempt;
      pack.failedAttempts = failedAttempts;
      pack.exhausted = isExhausted;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }

    if (!allOk) {
      const failedAttempts = priorFailed + 1;
      const isExhausted = failedAttempts >= maxAttempts;
      const next: NextAction = isExhausted ? 'exhausted' : 'fix';
      const result: VerifyPatchResult = {
        ok: false,
        ...base,
        applied: false,
        next,
        ...(isExhausted ? { exhausted: true } : {}),
      };
      pack.attempts = attempt;
      pack.failedAttempts = failedAttempts;
      pack.exhausted = isExhausted;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }

    if (input.applyOnPass !== true) {
      const result: VerifyPatchResult = {
        ok: true,
        ...base,
        applied: false,
        next: 'apply',
      };
      pack.attempts = attempt;
      pack.exhausted = false;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }

    // apply_on_pass: re-validate the pack pre-image in the real workspace first.
    if (isWorkspaceStale(pack, root)) {
      const result: VerifyPatchResult = {
        ok: false,
        ...base,
        applied: false,
        error: 'stale',
        next: 'fix',
      };
      pack.attempts = attempt;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }

    // Re-plan against the real workspace (validate every edit before writing).
    const realPreImages = new Map<string, string | null>();
    let realPathError: string | null = null;
    for (const rel of touchedPaths(input.patch)) {
      const contained = resolveContainedPath(root, rel);
      if (!contained.ok) {
        realPathError = contained.error;
        break;
      }
      if (exclusivePaths.has(rel) && pathExists(contained.abs)) {
        realPathError = 'stale';
        break;
      }
      realPreImages.set(rel, readTextIfExists(contained.abs));
    }
    if (realPathError) {
      const result: VerifyPatchResult = {
        ok: false,
        ...base,
        applied: false,
        error: realPathError,
        next: 'fix',
      };
      pack.attempts = attempt;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }
    const realPlan = planPatch(realPreImages, input.patch, {
      root,
      allowed,
      anyProjectFile,
      protectedPaths,
      mode,
    });
    if (!realPlan.ok) {
      const result: VerifyPatchResult = {
        ok: false,
        ...base,
        applied: false,
        error: realPlan.error,
        next: 'fix',
      };
      pack.attempts = attempt;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }
    const applyError = applyWritesToWorkspace(root, realPlan.plan.writes, exclusivePaths);
    if (applyError) {
      const result: VerifyPatchResult = {
        ok: false,
        ...base,
        applied: false,
        error: applyError,
        next: 'fix',
      };
      pack.attempts = attempt;
      pack.lastResult = result;
      persistPack(packId, pack);
      return result;
    }

    const result: VerifyPatchResult = {
      ok: true,
      ...base,
      changedFiles: realPlan.plan.changedFiles,
      applied: true,
      next: 'done',
    };
    pack.attempts = attempt;
    pack.exhausted = false;
    pack.lastResult = result;
    persistPack(packId, pack);
    return result;
  } finally {
    copy?.cleanup();
  }
}
