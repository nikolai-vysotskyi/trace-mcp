/**
 * Missing project root policy (shared by the daemon eviction sweeps).
 *
 * A registered root whose directory no longer exists used to linger as a
 * "Missing folder" row for seven days (or forever when its parent directory
 * was gone too, e.g. a cleaned-up worktree whose container was removed). The
 * policy below decides when a missing root may be pruned, with one hard
 * safety exception: a root on a volume that is not currently mounted must be
 * preserved so it reappears when the drive does.
 *
 * It reads the global config directly rather than importing `config.ts`, so
 * the dependency-free registry/sweep modules can ask the same question
 * without pulling in the full config stack.
 */
import fs from 'node:fs';
import path from 'node:path';
import { GLOBAL_CONFIG_PATH, stripJsonComments } from './global.js';
import { readIfExists } from './utils/safe-fs.js';

/** Parent directories that hold mountable volumes on macOS and Linux. */
const VOLUME_PARENT_DIRS = ['/Volumes', '/media', '/mnt', '/run/media'];

export interface MissingRootAssessment {
  /** The root directory does not exist on disk. */
  missing: boolean;
  /**
   * The root is absent because the volume that holds it is not mounted. Such
   * a root is preserved: the drive may come back with the project on it.
   */
  protectedByUnmountedVolume: boolean;
  /** Safe to remove the registry row and index artifacts right now. */
  prunable: boolean;
}

function isPathWithin(candidate: string, parent: string): boolean {
  if (candidate === parent) return true;
  const prefix = parent.endsWith(path.sep) ? parent : parent + path.sep;
  return candidate.startsWith(prefix);
}

/**
 * True when the missing `absRoot` lives under a mount parent whose volume
 * directory is itself absent (e.g. `/Volumes/MyDrive` when MyDrive is
 * unmounted), or under an arbitrary mount point root that is currently
 * mounted (the nearest existing ancestor is a different device).
 */
function isMissingRootOnUnmountedVolume(absRoot: string): boolean {
  const parsed = path.parse(absRoot);
  // Windows: a drive letter whose root does not resolve is not mounted.
  if (parsed.root && !fs.existsSync(parsed.root)) return true;

  // Unix volume parents: `/Volumes/MyDrive/...` where `/Volumes/MyDrive` is
  // gone. Checked by path shape (not only by device) so it behaves the same
  // on a machine where the parent directory does not exist at all.
  for (const parent of VOLUME_PARENT_DIRS) {
    if (!isPathWithin(absRoot, parent)) continue;
    const rel = path.relative(parent, absRoot);
    if (!rel) return true;
    const parts = rel.split(path.sep);
    // Linux removable media lives at `/run/media/<user>/<volume>`; the
    // username component is not the volume itself.
    const volumeDepth = parent === '/run/media' ? 2 : 1;
    if (parts.length < volumeDepth) return true;
    let volumeRoot = path.join(parent, ...parts.slice(0, volumeDepth));
    if (!volumeRoot || volumeRoot === parent) return true;
    if (!fs.existsSync(volumeRoot)) return true;
    // Volume is mounted: still let the mount-point check below decide, since
    // a missing project under a mount-point root is preserved by policy.
    break;
  }

  // Arbitrary mount points: walk up to the nearest existing ancestor and treat
  // a mount point root (stat device differs from its parent) as protected.
  let nearest = absRoot;
  while (!fs.existsSync(nearest)) {
    const parent = path.dirname(nearest);
    if (parent === nearest) break;
    nearest = parent;
  }
  if (nearest !== absRoot && nearest !== parsed.root) {
    try {
      const nearestStat = fs.statSync(nearest);
      const parentStat = fs.statSync(path.dirname(nearest));
      if (nearestStat.dev !== parentStat.dev) return true;
    } catch {
      /* races are not evidence of an unmounted volume */
    }
  }
  return false;
}

/**
 * Classify a registered root. `enabled` is the `prune_missing_projects`
 * config value; when false nothing is prunable, but missing/unmounted
 * classification still reports the facts.
 */
export function assessMissingRoot(root: string, enabled = true): MissingRootAssessment {
  const absRoot = path.resolve(root);
  if (fs.existsSync(absRoot)) {
    return { missing: false, protectedByUnmountedVolume: false, prunable: false };
  }
  const protectedByUnmountedVolume = isMissingRootOnUnmountedVolume(absRoot);
  return {
    missing: true,
    protectedByUnmountedVolume,
    prunable: enabled && !protectedByUnmountedVolume,
  };
}

function parseBooleanEnv(raw: string | undefined): boolean | undefined {
  if (raw === undefined) return undefined;
  switch (raw.trim().toLowerCase()) {
    case '1':
    case 'true':
    case 'on':
    case 'yes':
      return true;
    case '0':
    case 'false':
    case 'off':
    case 'no':
      return false;
    default:
      return undefined;
  }
}

/**
 * Effective `prune_missing_projects` (default true): env override first, then
 * the global config file. A misspelled/invalid value keeps the default.
 */
export function resolvePruneMissingProjects(): boolean {
  const env = parseBooleanEnv(process.env.TRACE_MCP_PRUNE_MISSING_PROJECTS);
  if (env !== undefined) return env;
  try {
    const raw = readIfExists(GLOBAL_CONFIG_PATH);
    if (raw === null) return true;
    const config = JSON.parse(stripJsonComments(raw)) as { prune_missing_projects?: unknown };
    return typeof config.prune_missing_projects === 'boolean'
      ? config.prune_missing_projects
      : true;
  } catch {
    return true;
  }
}
