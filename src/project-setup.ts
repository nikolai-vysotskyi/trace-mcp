/**
 * Shared project registration logic.
 *
 * Every path that registers a project (CLI add, CLI init, daemon addProject,
 * MCP auto-register) MUST go through `setupProject` to guarantee consistent
 * behavior: detect → generate config → save config → create DB → register.
 */

import fs from 'node:fs';
import path from 'node:path';
import { saveProjectConfigJsonc as saveProjectConfig } from './config-jsonc.js';
import { initializeDatabase } from './db/schema.js';
import { ensureGlobalDirs, getAutoRegisterMode } from './global.js';
import { generateConfig } from './init/config-generator.js';
import type { DetectionResult } from './init/types.js';
import { detectProject } from './init/detector.js';
import { logger } from './logger.js';
import type { NewRootOverlap, RegistryEntry } from './registry.js';
import { findOverlapForNewRoot, getProject, registerProject } from './registry.js';
import { isDangerousProjectRoot, isTestContext, isTestFixturePath } from './dangerous-root.js';
import { getQuarantineStore } from './daemon/quarantine.js';

// Re-exported so the many existing `from './project-setup.js'` importers keep working.
export { isDangerousProjectRoot, isTestContext, isTestFixturePath };

export interface ProjectSetupResult {
  entry: RegistryEntry;
  detection: DetectionResult;
  dbPath: string;
  migrated: boolean;
  isNew: boolean;
  /**
   * Set when this root overlaps an already-registered project (ancestor or
   * descendant, excluding declared multi-root children). Registering nested
   * repos separately is supported (the ancestor's watcher/index excludes the
   * descendant — see #209), but the overlap is worth surfacing to whoever
   * called `setupProject` since it's easy to form by accident.
   */
  overlapWarning?: NewRootOverlap;
}

/**
 * Standard project registration pipeline:
 * 1. Detect frameworks, languages, package managers
 * 2. Generate & save per-project config
 * 3. Migrate old local DB (if migrateOldDb is set)
 * 4. Initialize database at global path
 * 5. Register in global registry
 *
 * Idempotent when `force` is false — returns existing entry if already registered.
 * Also checks for ancestor/descendant overlap with an already-registered
 * project (see `findOverlapForNewRoot`) and logs a warning plus returns it as
 * `overlapWarning` — registration still proceeds, since a nested repo
 * registered on its own is a supported pattern, not necessarily a mistake.
 */
export function setupProject(
  projectRoot: string,
  opts?: { force?: boolean; migrateOldDb?: boolean; explicit?: boolean },
): ProjectSetupResult {
  const absRoot = path.resolve(projectRoot);

  if (!fs.existsSync(absRoot)) {
    throw new Error(`Project directory does not exist: "${absRoot}"`);
  }

  // Refuse dangerous roots before the existing-entry early-return: a legacy
  // persisted row (e.g. a temp parent root auto-registered by an older
  // version) must not get a free pass just because it is already registered.
  // `evictDeletedProjects`/`softGcSweep` clean such rows out of disk state.
  const dangerReason = isDangerousProjectRoot(absRoot);
  if (dangerReason) {
    throw new Error(
      `Refusing to register "${absRoot}" as a trace-mcp project: ${dangerReason}. ` +
        `Projects must point to a specific source directory, not a system or root path. ` +
        `This usually means an MCP client spawned trace-mcp with an unexpected working directory — ` +
        `configure a "cwd" on the MCP server entry or run trace-mcp from inside your project folder.`,
    );
  }

  // Explicit add/init is the documented escape hatch from a persisted
  // quarantine (oversized or heap-pressure cooldown). The caller re-runs the
  // limit preflight separately where relevant, so a still-oversized root is
  // quarantined again instead of silently reloaded on every boot.
  if (opts?.explicit) {
    try {
      getQuarantineStore().clear(absRoot);
    } catch (err) {
      logger.warn({ err, projectRoot: absRoot }, 'Failed to clear quarantine on explicit add');
    }
  }

  // Already-registered roots resolve without touching any gate below: an
  // implicit `setupProject` during daemon boot (`loadAllRegistered`), lazy
  // reload, or a `POST /api/projects` re-add must keep working under
  // `auto_register.mode: "never"` (GH#1371 / TRA-1881 review). Only fresh
  // roots are subject to the mode gate.
  const existing = getProject(absRoot);
  if (existing && !opts?.force) {
    // TRA-706: a deliberate `add`/`init` on an already auto-registered project
    // is still the moment the user claims it, so promote it out of the capped
    // implicit class even though there is nothing else left to set up.
    // TRA-2032: promote under the stored spelling — `existing` may have
    // matched via a symlink alias, and re-registering the as-given spelling
    // would write a second row for the same checkout.
    const entry =
      opts?.explicit && !existing.explicit
        ? registerProject(existing.root, { explicit: true })
        : existing;
    return {
      entry,
      detection: {
        projectRoot: absRoot,
        languages: [],
        frameworks: [],
        packageManagers: [],
        mcpClients: [],
        existingConfig: null,
        existingDb: null,
        hasClaudeMd: false,
        claudeMdHasTraceMcpBlock: false,
        hasGuardHook: false,
        guardHookVersion: null,
      },
      dbPath: entry.dbPath,
      migrated: false,
      isNew: false,
    };
  }

  // GH#1371 / TRA-1881: `auto_register.mode: "never"` (and `"ask"`, which has
  // no interactive prompt yet) disables every *implicit* registration. Only
  // absence of deliberate opts counts as implicit — `add`/`init` pass
  // `explicit`, `ask` passes `force`, and both bypass this gate.
  if (!opts?.explicit && !opts?.force) {
    const mode = getAutoRegisterMode();
    if (mode === 'never' || mode === 'ask') {
      throw new Error(
        `Auto-registration is disabled (auto_register.mode: "${mode}"). ` +
          `Register "${absRoot}" deliberately with \`trace-mcp add\` to index it.`,
      );
    }
  }

  // Prevention gap (TRA-95): findOverlapForNewRoot() existed with full test
  // coverage but nothing ever called it before writing a new registry entry,
  // so overlapping registrations kept forming with zero signal until someone
  // ran `doctor`. Check here, the one choke point every registration path
  // goes through, and surface it — but don't block: a nested repo registered
  // on its own is a supported pattern (the ancestor's watcher/index excludes
  // it, see #209 / project-manager-ancestor-watcher.test.ts), so refusing
  // outright would break that flow.
  const overlap = findOverlapForNewRoot(absRoot);
  if (overlap) {
    const { existing, relation } = overlap;
    const detail =
      relation === 'existing_contains_candidate'
        ? `nested inside the already-registered project "${existing.root}"`
        : `would contain the already-registered project "${existing.root}"`;
    logger.warn(
      { candidateRoot: absRoot, existingRoot: existing.root, relation },
      `Registering "${absRoot}": ${detail}. If unintentional, this double-indexes shared files; ` +
        `run \`trace-mcp doctor\` to review, or register "${existing.root}" as a multi-root ` +
        `project with "${absRoot}" listed as a child.`,
    );
  }

  // 1. Detect project
  const detection = detectProject(absRoot);

  // 2. Generate & save config
  const config = generateConfig(detection);
  // TRA-702: this write is unconditional on purpose, ephemeral roots included.
  // Skipping it for one-shot workdirs looks like the obvious fix for the
  // .config.json bloat, but both stdio startup and the daemon's project loader
  // call setupProject() and then immediately loadConfig(root) — which reads
  // back exactly this section. Skipping the write silently downgrades the run
  // to schema defaults, losing the detected framework include/exclude set (for
  // presets like n8n's `**/*.json` that means not indexing the files the
  // integration exists for). Collecting these sections afterwards is
  // softGcSweep's job; see pruneProjectConfigSections.
  saveProjectConfig(absRoot, {
    root: config.root,
    include: config.include,
    exclude: config.exclude,
  });

  // 3. Ensure global dirs, then register in the global registry. Registering
  // here (rather than after DB init, as before TRA-38) resolves the actual
  // dbPath first: when this root's git remote matches an already-registered
  // *different* root, registerProject() reuses that project's existing
  // dbPath instead of handing back a fresh path-based one. Doing this before
  // initializeDatabase means a duplicate checkout of an already-known repo
  // (e.g. Multica's per-run ephemeral clones) initializes the shared DB in
  // place, rather than creating-then-abandoning an empty DB file at a
  // path-based location nothing ends up using.
  ensureGlobalDirs();
  // TRA-706: only pass an `opts` object when the registration is deliberate —
  // `registerProject` reads the *presence* of `opts` as "not a one-shot
  // workdir", so a `{ explicit: false }` would persist agent-run checkouts.
  const entry = registerProject(absRoot, opts?.explicit ? { explicit: true } : undefined);
  const dbPath = entry.dbPath;

  // 4. Migrate old local DB if requested. We treat an EMPTY (0-byte) local
  // .trace-mcp/index.db as cruft from a previous run, not as a real migration
  // candidate — older versions created the empty file on init even when the
  // daemon was the real index home. Such 0-byte files persist forever and
  // confuse users into thinking the local index is broken. Drop them.
  let migrated = false;
  const oldDbPath = path.join(absRoot, '.trace-mcp', 'index.db');
  if (fs.existsSync(oldDbPath)) {
    try {
      const size = fs.statSync(oldDbPath).size;
      if (size === 0) {
        // Best-effort cleanup; ignore failures (read-only FS, permissions, etc.)
        try {
          fs.unlinkSync(oldDbPath);
        } catch {
          /* leave the stray file rather than crashing setup */
        }
      } else if (opts?.migrateOldDb && !fs.existsSync(dbPath)) {
        fs.copyFileSync(oldDbPath, dbPath);
        migrated = true;
      }
    } catch {
      /* unreadable — don't block setup */
    }
  }

  // 5. Initialize database (at the dbPath resolved by registerProject above —
  // either freshly computed or reused from a same-remote sibling entry)
  const db = initializeDatabase(dbPath);
  db.close();

  return {
    entry,
    detection,
    dbPath,
    migrated,
    isNew: !existing,
    overlapWarning: overlap ?? undefined,
  };
}
