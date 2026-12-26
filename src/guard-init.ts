/**
 * Guard mode state for a project.
 *
 * The guard hook reads `<projectRoot>/.trace-mcp/guard-mode` before each tool
 * call and falls back to `strict` when it is absent.
 *
 * Registration used to seed a 7-day `coach` grace period (TRA-341). A benchmark
 * on Claude Code showed what that did in practice: a fresh plugin install ran
 * the guard in coach for a week, never emitted a single `deny`, and the agent
 * routed only one voluntary trace-mcp call before falling back to native
 * Read/Bash — the plugin cost more tokens instead of saving them. So a fresh
 * project is now armed with `strict`, enforcing from the first native call.
 * `coach`/`off` remain available as explicit choices (guard-mode file or
 * TRACE_MCP_GUARD_MODE env); registration never writes them.
 *
 * The desktop app keeps its own copy of this logic in
 * `packages/app/src/main/guard-control.ts` (separate build, no shared module
 * between the two packages); both are idempotent and write the same file, so
 * whichever runs first wins and the other no-ops.
 */

import fs from 'node:fs';
import path from 'node:path';

import { PROJECT_LOCAL_DIRNAME } from './shared/paths.js';

export function guardModeFile(projectRoot: string): string {
  return path.join(projectRoot, PROJECT_LOCAL_DIRNAME, 'guard-mode');
}

export function guardInstallDateFile(projectRoot: string): string {
  return path.join(projectRoot, PROJECT_LOCAL_DIRNAME, 'install-date');
}

/**
 * Pin a project to the enforcing guard on first encounter.
 *
 * Idempotent: no-ops when the mode file already exists (an explicit `coach`
 * or `off` choice is never overwritten), so calling it from more than one
 * entry point is safe. Best-effort — a read-only or otherwise unwritable
 * project root must not fail registration; the guard still defaults to strict
 * when the file is absent.
 *
 * Returns true iff this call wrote the mode file.
 */
export function initializeGuard(projectRoot: string): boolean {
  const modeFile = guardModeFile(projectRoot);
  // Exclusive create rather than existsSync-then-write: the check-then-use
  // shape is a TOCTOU race (CodeQL js/file-system-race), and EEXIST answers
  // "already initialized" atomically. An unwritable root fails the same way
  // and is equally a no-op.
  try {
    fs.mkdirSync(path.dirname(modeFile), { recursive: true, mode: 0o700 });
    fs.writeFileSync(modeFile, 'strict\n', { flag: 'wx', mode: 0o600 });
  } catch {
    return false;
  }
  return true;
}
