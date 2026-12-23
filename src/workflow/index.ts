/**
 * Work profiles and focused context packets.
 *
 * A work profile is a tracked JSON allowlist of files a focused task may edit
 * or create, the checks that define done, and an optional tool map. Profiles
 * are validated against the git worktree, then packed with a task-scoped
 * minimal context selection into a stable prompt with untrusted-content
 * delimiters, patch schema, checks, and reuse/resume keys.
 *
 * Public API (all deterministic, no model calls, no writes, no network):
 *
 *  - `parseWorkProfile` / `loadWorkProfile` / `validateWorkProfile`
 *  - `validateProfileSemantics`, `collectFrozenPaths`
 *  - `buildContextSelection`, `buildWholeProfileSelection`
 *  - `buildWorkPacket`, `prepareWorkPacket`
 *  - `buildBriefSummary`, `formatBriefSummary`, `formatBriefSummaryLines`
 *  - `WorkProfileValidationError`, `WorkPacketError`
 */
export {
  WorkPacketError,
  WorkProfileValidationError,
  formatProfileIssue,
  formatProfileIssues,
  type WorkPacketErrorCode,
  type WorkProfileIssue,
  type WorkProfileIssueCode,
} from './errors.js';
export { parseStrictJson, StrictJsonError, type StrictJsonErrorKind } from './strict-json.js';
export {
  checkProfilePath,
  isStrictlyInside,
  PROFILE_PATH_MAX_LENGTH,
  type CheckProfilePathOptions,
  type PathSafetyCode,
  type PathSafetyResult,
} from './path-safety.js';
export {
  canonicalizePath,
  countLines,
  findSymlinkInPath,
  isEnoent,
  isRealPathInside,
  lineNumberAtOffset,
  lineStarts,
  readExactText,
  sha256Hex,
  sliceExactLines,
} from './files.js';
export {
  collectFrozenPaths,
  createWorkProfile,
  parseWorkProfile,
  parseWorkProfileDetailed,
  validateProfileSemantics,
  WORK_PROFILE_LIMITS,
  WORK_PROFILE_MAX_BYTES,
  WORK_PROFILE_TOOL_SLOTS,
  WORK_PROFILE_VERSION,
  WorkProfileSchema,
  type FrozenPathRef,
  type MinimalWorkProfileInput,
  type ParseWorkProfileResult,
  type WorkProfile,
  type WorkProfileCheck,
  type WorkProfileToolSlot,
  type WorkProfileTools,
} from './profile-schema.js';
export {
  isGitIgnored,
  parseLsFilesOutput,
  readWorktreeSnapshot,
  resolveGitWorktreeRoot,
  WorktreeGitError,
  type TrackedFileEntry,
  type WorktreeSnapshot,
} from './worktree.js';
export {
  computeProfileHash,
  loadWorkProfile,
  validateWorkProfile,
  type LoadWorkProfileOptions,
  type ValidatedCreatePath,
  type ValidatedProfileFile,
  type ValidatedWorkProfile,
} from './profile-validator.js';
export {
  buildContextSelection,
  buildWholeProfileSelection,
  goalTerms,
  SELECTION_DEFAULTS,
  type ChunkReason,
  type ContextSelection,
  type OmittedFile,
  type OmittedReason,
  type SelectedChunk,
  type SelectedFile,
  type SelectFocusedContextOptions,
  type SelectionFallbackReason,
  type SelectionStrategy,
} from './selection.js';
export {
  buildWorkPacket,
  chooseUntrustedBoundary,
  computeWorkPacketKeys,
  PACKET_LIMITS,
  WORK_PACKET_FORMAT,
  WORK_PACKET_VERSION,
  WORK_PATCH_JSON_SCHEMA,
  WORK_PATCH_SCHEMA_HASH,
  WORK_PATCH_SCHEMA_JSON_TEXT,
  WorkPatchSchema,
  type PackWorkPacketOptions,
  type UntrustedBoundary,
  type WorkPacket,
  type WorkPacketIdentityInput,
  type WorkPacketKeys,
  type WorkPacketProfileInfo,
  type WorkPacketStats,
  type WorkPatch,
} from './packing.js';
export {
  prepareWorkPacket,
  type PreparedWorkPacket,
  type PrepareWorkPacketOptions,
} from './prepare.js';
export {
  BRIEF_PREVIEW_LIMITS,
  buildBriefSummary,
  formatBriefSummary,
  formatBriefSummaryLines,
  normalizeUsage,
  previewText,
  shortKey,
  WORK_BRIEF_VERSION,
  type BuildBriefSummaryOptions,
  type WorkBriefResult,
  type WorkBriefSummary,
  type WorkCheckInput,
  type WorkCheckSummary,
  type WorkOutcomeInput,
  type WorkUsageInput,
  type WorkUsageSummary,
} from './summary.js';
