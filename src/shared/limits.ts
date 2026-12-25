/**
 * Index-size limits shared by the daemon preflight walk and the indexing
 * pipeline.
 *
 * Defaults are advisory for modern multi-language repositories: a root may
 * hold up to `DEFAULT_*` without comment, between `DEFAULT_*` and `HARD_*` it
 * indexes with a clear warning instead of being refused, and only beyond
 * `HARD_*` (or an explicit lower `security.max_files` /
 * `security.max_total_bytes`) is it quarantined. Setting either option
 * explicitly — including `0`, which disables that check — opts out of the
 * soft/hard layering for that limit.
 *
 * Mirrored in Rust: `trace-config::config::{DEFAULT_MAX_FILES,
 * DEFAULT_MAX_TOTAL_BYTES}` and `trace-index::walk::{HARD_MAX_FILES,
 * HARD_MAX_TOTAL_BYTES}`.
 */
export const DEFAULT_MAX_FILES = 100_000;
/** 8 GiB of indexable source text per root. */
export const DEFAULT_MAX_TOTAL_BYTES = 8 * 1024 * 1024 * 1024;
/** Hard ceiling applied when no explicit limit is configured: 10× files. */
export const HARD_MAX_FILES = 1_000_000;
/** Hard ceiling applied when no explicit limit is configured: 8× bytes (64 GiB). */
export const HARD_MAX_TOTAL_BYTES = 64 * 1024 * 1024 * 1024;

export interface RepoLimitValues {
  /** Maximum number of indexed files (0 disables the check). */
  maxFiles: number;
  /** Maximum sum of bytes of indexable files (0 disables the check). */
  maxTotalBytes: number;
}

export interface ResolvedLimitPolicy {
  /** Effective hard caps used by preflight and the indexing cap. */
  limits: RepoLimitValues;
  /** Advisory thresholds when a cap came from the default (0 = no warning). */
  advisory: RepoLimitValues;
}

export interface SecurityLimitOverrides {
  max_files?: number;
  max_total_bytes?: number;
}

function configured(value: number | undefined): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : undefined;
}

/**
 * Resolve effective limits from `security` config:
 * - explicit value (including 0 = disabled) is the hard cap, no advisory;
 * - unset uses `HARD_*` as the working cap with `DEFAULT_*` as warning floor.
 */
export function resolveLimitPolicy(security?: SecurityLimitOverrides | null): ResolvedLimitPolicy {
  const files = configured(security?.max_files);
  const bytes = configured(security?.max_total_bytes);
  return {
    limits: {
      maxFiles: files ?? HARD_MAX_FILES,
      maxTotalBytes: bytes ?? HARD_MAX_TOTAL_BYTES,
    },
    advisory: {
      maxFiles: files === undefined ? DEFAULT_MAX_FILES : 0,
      maxTotalBytes: bytes === undefined ? DEFAULT_MAX_TOTAL_BYTES : 0,
    },
  };
}

/** Effective indexing cap for files (0 = unlimited). */
export function effectiveMaxFiles(security?: SecurityLimitOverrides | null): number {
  return resolveLimitPolicy(security).limits.maxFiles;
}

/** Effective indexing cap for total bytes (0 = unlimited). */
export function effectiveMaxTotalBytes(security?: SecurityLimitOverrides | null): number {
  return resolveLimitPolicy(security).limits.maxTotalBytes;
}

/**
 * Next rung for a per-project "raise limit" action: ×10 files, floored at the
 * advisory default; once past the disable threshold the check is disabled (0).
 */
export function raisedFileLimit(current: number): number {
  if (current <= 0) return DEFAULT_MAX_FILES;
  if (current > 100_000_000) return 0;
  return Math.max(current * 10, DEFAULT_MAX_FILES);
}

/** Byte counterpart of `raisedFileLimit` (×8, floored at 8 GiB). */
export function raisedByteLimit(current: number): number {
  if (current <= 0) return DEFAULT_MAX_TOTAL_BYTES;
  if (current > 1024 * 1024 * 1024 * 1024) return 0;
  return Math.max(current * 8, DEFAULT_MAX_TOTAL_BYTES);
}
