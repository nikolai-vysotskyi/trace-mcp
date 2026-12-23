/**
 * One-call entry point: load + validate a tracked work profile from a git
 * worktree and pack a focused work packet for a goal.
 *
 * Equivalent to `loadWorkProfile` followed by `buildWorkPacket`; kept here so
 * callers and tests have a single deterministic path.
 */
import type { Store } from '../db/store.js';
import { buildWorkPacket, type PackWorkPacketOptions, type WorkPacket } from './packing.js';
import { loadWorkProfile, type ValidatedWorkProfile } from './profile-validator.js';

export interface PrepareWorkPacketOptions {
  /** Directory inside the git worktree (typically the worktree root). */
  root: string;
  /** Repo-relative POSIX path of the profile JSON file. */
  profilePath: string;
  /** Task statement. */
  goal: string;
  /** Optional existing trace-mcp index for symbol-level selection. */
  store?: Store;
  /** Tuning forwarded to `buildContextSelection`. */
  selectionOptions?: PackWorkPacketOptions['selectionOptions'];
  /** Override the profile byte ceiling (tests only). */
  maxProfileBytes?: number;
  maxGoalBytes?: number;
  maxPromptBytes?: number;
}

export interface PreparedWorkPacket {
  profile: ValidatedWorkProfile;
  packet: WorkPacket;
}

export function prepareWorkPacket(opts: PrepareWorkPacketOptions): PreparedWorkPacket {
  const profile = loadWorkProfile({
    root: opts.root,
    profilePath: opts.profilePath,
    ...(opts.maxProfileBytes !== undefined ? { maxBytes: opts.maxProfileBytes } : {}),
  });
  const packet = buildWorkPacket({
    profile,
    goal: opts.goal,
    ...(opts.store !== undefined ? { store: opts.store } : {}),
    ...(opts.selectionOptions !== undefined ? { selectionOptions: opts.selectionOptions } : {}),
    ...(opts.maxGoalBytes !== undefined ? { maxGoalBytes: opts.maxGoalBytes } : {}),
    ...(opts.maxPromptBytes !== undefined ? { maxPromptBytes: opts.maxPromptBytes } : {}),
  });
  return { profile, packet };
}
