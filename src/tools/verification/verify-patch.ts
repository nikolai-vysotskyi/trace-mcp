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
import { atomicWriteString } from '../../utils/atomic-write.js';
import { formatAttemptLog, resolveChecks, runChecks, toCompactCheck } from './checks.js';
import { type IsolatedCopy, createIsolatedCopy } from './isolated-copy.js';
import { isValidPackId, packFilePath, readPack, writePack, writeVerifyLog } from './pack-store.js';
import {
  allowedPathsFor,
  normalizeRelPath,
  planPatch,
  resolveInsideRoot,
  sha256Hex,
  touchedPaths,
  validatePatch,
} from './patch-plan.js';
import type { NextAction, PatchSpec, TaskPack, VerifyConfig, VerifyPatchResult } from './types.js';

export interface VerifyPatchInput {
  packId: string;
  patch: PatchSpec | unknown;
  applyOnPass?: boolean;
}

export interface VerifyPatchDeps {
  /** The real project workspace root the pack belongs to. */
  projectRoot: string;
  /** Parsed (or partial) trace-mcp config; only `verify` is read. */
  config?: { verify?: Partial<VerifyConfig> | null } | Record<string, unknown>;
}

const DEFAULT_MAX_ATTEMPTS = 3;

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

function readTextIfExists(absPath: string): string | null {
  try {
    return fs.readFileSync(absPath, 'utf8');
  } catch {
    return null;
  }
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
    const abs = resolveInsideRoot(root, norm);
    if (!abs) return true;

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

function writePlannedToCopy(copyDir: string, writes: Map<string, string>): string | null {
  for (const [rel, content] of writes) {
    const dest = resolveInsideRoot(copyDir, rel);
    if (!dest) return `path escapes project root: ${rel}`;
    try {
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      fs.writeFileSync(dest, content, 'utf8');
    } catch (err) {
      return `cannot write in isolated copy: ${rel}: ${err instanceof Error ? err.message : String(err)}`;
    }
  }
  return null;
}

/** Pre-write validation for the real workspace: no symlinks, no directories. */
function validateRealTargets(root: string, writes: Map<string, string>): string | null {
  for (const rel of writes.keys()) {
    const dest = resolveInsideRoot(root, rel);
    if (!dest) return `path escapes project root: ${rel}`;
    try {
      const st = fs.lstatSync(dest);
      if (st.isSymbolicLink()) return `refusing to write through symlink: ${rel}`;
      if (st.isDirectory()) return `refusing to overwrite directory: ${rel}`;
    } catch {
      /* does not exist yet — fine */
    }
  }
  return null;
}

function applyWritesToWorkspace(root: string, writes: Map<string, string>): string | null {
  const precheck = validateRealTargets(root, writes);
  if (precheck) return precheck;
  for (const [rel, content] of writes) {
    const dest = resolveInsideRoot(root, rel);
    if (!dest) return `path escapes project root: ${rel}`;
    try {
      fs.mkdirSync(path.dirname(dest), { recursive: true });
      atomicWriteString(dest, content, { trailingNewline: false, rejectSymlinks: true });
    } catch (err) {
      return `apply failed for ${rel}: ${err instanceof Error ? err.message : String(err)}`;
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
    (priorAttempts >= maxAttempts && pack.lastResult?.ok !== true);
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

  // Validate the patch structure and path allowlist before copying anything.
  const precheck = validatePatch(input.patch, { root, allowed });
  if (!precheck.ok) return validationFailure(packId, precheck.error, priorAttempts, maxAttempts);

  let copy: IsolatedCopy | undefined;
  try {
    copy = createIsolatedCopy(root);

    // Read pre-images from the copy for every referenced path, then plan the
    // patch fully in memory (all edit matches validated before any write).
    const preImages = new Map<string, string | null>();
    for (const rel of touchedPaths(input.patch)) {
      const abs = resolveInsideRoot(copy.dir, rel);
      preImages.set(rel, abs ? readTextIfExists(abs) : null);
    }
    const planned = planPatch(preImages, input.patch, { root: copy.dir, allowed });
    if (!planned.ok) return validationFailure(packId, planned.error, priorAttempts, maxAttempts);
    const { changedFiles, writes } = planned.plan;

    const copyWriteError = writePlannedToCopy(copy.dir, writes);
    if (copyWriteError)
      return validationFailure(packId, copyWriteError, priorAttempts, maxAttempts);

    const checks = resolveChecks(pack, verifyConfig, changedFiles, copy.dir);
    const attempt = priorAttempts + 1;
    const executed = checks.length > 0 ? await runChecks(checks, copy.dir) : [];
    const compactChecks = executed.map(toCompactCheck);
    const allOk = executed.every((r) => r.ok);

    let logRef: string | undefined;
    if (checks.length > 0) {
      try {
        logRef = writeVerifyLog(packId, attempt, formatAttemptLog(packId, attempt, executed));
      } catch {
        logRef = undefined;
      }
    }

    const base = {
      packId,
      attempt,
      maxAttempts,
      checks: compactChecks,
      changedFiles,
      ...(logRef ? { logRef } : {}),
    };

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
    for (const rel of touchedPaths(input.patch)) {
      const abs = resolveInsideRoot(root, rel);
      realPreImages.set(rel, abs ? readTextIfExists(abs) : null);
    }
    const realPlan = planPatch(realPreImages, input.patch, { root, allowed });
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
    const applyError = applyWritesToWorkspace(root, realPlan.plan.writes);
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
