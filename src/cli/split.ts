/**
 * `trace-mcp split <dir>` command.
 *
 * TRA-3186: a container root (e.g. a personal "folder of projects" like
 * `~/PhpstormProjects/general`) that holds dozens of independent repos grows
 * past the indexer's file-count limit faster than that limit can reasonably
 * be raised. The fix isn't a bigger limit — it's registering the already
 * machine-detected workspace boundaries (`detectWorkspaces`: pnpm/npm/
 * composer workspaces, or the implicit "sibling package.json" scan) as their
 * own projects, the same supported pattern already used for `thewed` /
 * `top100` under `general`. Each one gets full, un-truncated coverage; the
 * container's own reindex then excludes them automatically via
 * `descendantExcludeGlobs`, so nothing is indexed twice.
 *
 * Deliberately narrower than `findUnregisteredNestedRepos` (any nested
 * `.git`, used by `doctor`'s warning): that list is dominated by scratch
 * checkouts, PR-review clones and worktrees a user would never want
 * registered. `detectWorkspaces` only returns directories with their own
 * package manifest, which is what makes the dry-run list safe to act on in
 * bulk instead of one `trace-mcp add` at a time.
 */

import fs from 'node:fs';
import path from 'node:path';
import { Command } from 'commander';
import { detectWorkspaces } from '../indexer/monorepo.js';
import { REGISTRY_PATH } from '../global.js';
import { getProject, listProjects, type RegistryEntry } from '../registry.js';
import { setupProject } from '../project-setup.js';
import { runIndexing } from './add.js';

/**
 * Every candidate is, by construction, nested inside `containerRoot`, which is
 * always registered — so `findOverlapForNewRoot` (registry.ts) would just
 * return that expected overlap on its first iteration and never see anything
 * past it. This mirrors its containment check but skips the container,
 * surfacing only a genuinely unexpected overlap with some *other* project.
 */
function findThirdPartyOverlap(candidateRoot: string, containerRoot: string): string | undefined {
  for (const proj of listProjects()) {
    if (proj.root === containerRoot || proj.root === candidateRoot) continue;
    if (proj.type === 'multi-root' && proj.children?.includes(candidateRoot)) continue;
    const relFrom = path.relative(proj.root, candidateRoot);
    if (relFrom !== '' && !relFrom.startsWith('..') && !path.isAbsolute(relFrom)) return proj.root;
    const relTo = path.relative(candidateRoot, proj.root);
    if (relTo !== '' && !relTo.startsWith('..') && !path.isAbsolute(relTo)) return proj.root;
  }
  return undefined;
}

const COST_ESTIMATE_SKIP_DIRS = new Set([
  'node_modules',
  '.git',
  'vendor',
  'dist',
  'build',
  'out',
  '.next',
  '.nuxt',
  '.turbo',
  '.cache',
  'coverage',
  'storage',
]);

/** Best-effort file count for the dry-run cost estimate — not the indexer's real walk. */
function estimateFileCount(dir: string, depth = 0): number {
  if (depth > 12) return 0;
  let entries: fs.Dirent[];
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return 0;
  }
  let count = 0;
  for (const entry of entries) {
    if (entry.isDirectory()) {
      if (COST_ESTIMATE_SKIP_DIRS.has(entry.name)) continue;
      count += estimateFileCount(path.join(dir, entry.name), depth + 1);
    } else if (entry.isFile()) {
      count += 1;
    }
  }
  return count;
}

export interface SplitCandidate {
  name: string;
  relPath: string;
  path: string;
  fileCount: number;
  /** Set when a *different* registered project already overlaps this path — not the
   *  expected container/child overlap, which every candidate has by construction. */
  unexpectedOverlapWith?: string;
}

export interface SplitPlan {
  containerRoot: string;
  containerName: string;
  totalWorkspacesDetected: number;
  alreadyRegistered: string[];
  candidates: SplitCandidate[];
  totalCandidateFileCount: number;
}

export type SplitPlanError =
  | { error: 'not_registered'; dir: string }
  | { error: 'multi_root'; dir: string };

/** Read-only: no registry/config/DB writes. Safe to call repeatedly. */
export function planSplit(containerDir: string): SplitPlan | SplitPlanError {
  const containerRoot = path.resolve(containerDir);
  const entry = getProject(containerRoot);
  if (!entry) return { error: 'not_registered', dir: containerRoot };
  if (entry.type === 'multi-root') return { error: 'multi_root', dir: containerRoot };

  const workspaces = detectWorkspaces(containerRoot);
  const alreadyRegistered: string[] = [];
  const candidates: SplitCandidate[] = [];

  for (const ws of workspaces) {
    const absPath = path.resolve(containerRoot, ws.path);
    if (!fs.existsSync(absPath)) continue;

    const existing = getProject(absPath);
    if (existing && path.resolve(existing.root) === absPath) {
      alreadyRegistered.push(ws.path);
      continue;
    }

    const unexpectedOverlapWith = findThirdPartyOverlap(absPath, containerRoot);

    candidates.push({
      name: ws.name,
      relPath: ws.path,
      path: absPath,
      fileCount: estimateFileCount(absPath),
      ...(unexpectedOverlapWith ? { unexpectedOverlapWith } : {}),
    });
  }

  return {
    containerRoot,
    containerName: entry.name,
    totalWorkspacesDetected: workspaces.length,
    alreadyRegistered,
    candidates,
    totalCandidateFileCount: candidates.reduce((sum, c) => sum + c.fileCount, 0),
  };
}

export interface SplitApplyResult {
  backupPath: string | null;
  registered: Array<{ path: string; entry: RegistryEntry; indexed: number }>;
  failed: Array<{ path: string; error: string }>;
  skippedUnsafe: Array<{ path: string; unexpectedOverlapWith: string }>;
  containerReindexed: { indexed: number; skipped: number; errors: number } | null;
}

/** Mutating: registers + indexes each safe candidate, then force-reindexes the
 *  container so `descendantExcludeGlobs` drops the now-duplicate rows. */
export async function applySplit(plan: SplitPlan): Promise<SplitApplyResult> {
  let backupPath: string | null = null;
  if (plan.candidates.length > 0 && fs.existsSync(REGISTRY_PATH)) {
    backupPath = `${REGISTRY_PATH}.bak-${Date.now()}-split`;
    fs.copyFileSync(REGISTRY_PATH, backupPath);
  }

  const registered: SplitApplyResult['registered'] = [];
  const failed: SplitApplyResult['failed'] = [];
  const skippedUnsafe: SplitApplyResult['skippedUnsafe'] = [];

  for (const candidate of plan.candidates) {
    if (candidate.unexpectedOverlapWith) {
      skippedUnsafe.push({
        path: candidate.path,
        unexpectedOverlapWith: candidate.unexpectedOverlapWith,
      });
      continue;
    }
    try {
      const { entry } = setupProject(candidate.path, { explicit: true });
      const indexResult = await runIndexing(candidate.path, { json: true });
      registered.push({ path: candidate.path, entry, indexed: indexResult?.indexed ?? 0 });
    } catch (err) {
      failed.push({ path: candidate.path, error: (err as Error).message });
    }
  }

  let containerReindexed: SplitApplyResult['containerReindexed'] = null;
  if (registered.length > 0) {
    const result = await runIndexing(plan.containerRoot, { json: true });
    if (result) {
      containerReindexed = {
        indexed: result.indexed,
        skipped: result.skipped,
        errors: result.errors,
      };
    }
  }

  return { backupPath, registered, failed, skippedUnsafe, containerReindexed };
}

function shortPath(p: string): string {
  const home = process.env.HOME ?? process.env.USERPROFILE ?? '';
  return home && p.startsWith(home) ? `~${p.slice(home.length)}` : p;
}

export const splitCommand = new Command('split')
  .description(
    'Split an oversized monorepo container into separately-registered workspace ' +
      'projects along already-detected workspace boundaries (npm/pnpm/composer ' +
      'workspaces, or implicit sibling packages). Dry-run by default.',
  )
  .argument('<dir>', 'Already-registered container project directory')
  .option('--apply', 'Register each candidate as its own project (default: preview only)')
  .option('--json', 'Output as JSON')
  .action(async (dir: string, opts: { apply?: boolean; json?: boolean }) => {
    const plan = planSplit(dir);
    if ('error' in plan) {
      const message =
        plan.error === 'not_registered'
          ? `"${plan.dir}" is not a registered project. Run \`trace-mcp add ${dir}\` first.`
          : `"${plan.dir}" is already a multi-root project — its children share one index; ` +
            `nothing to split.`;
      if (opts.json) {
        console.log(JSON.stringify({ status: plan.error, dir: plan.dir, message }));
      } else {
        console.error(message);
      }
      process.exitCode = 1;
      return;
    }

    if (!opts.apply) {
      if (opts.json) {
        console.log(JSON.stringify({ status: 'dry_run', plan }, null, 2));
        return;
      }
      console.log(`trace-mcp split — ${plan.containerName} (${shortPath(plan.containerRoot)})\n`);
      console.log(`Detected ${plan.totalWorkspacesDetected} workspace(s).`);
      if (plan.alreadyRegistered.length > 0) {
        console.log(`Already registered individually: ${plan.alreadyRegistered.join(', ')}`);
      }
      if (plan.candidates.length === 0) {
        console.log('\nNothing to do — every detected workspace is already registered.');
        return;
      }
      console.log(`\n${plan.candidates.length} candidate(s) to register:\n`);
      for (const c of plan.candidates) {
        const warn = c.unexpectedOverlapWith
          ? `  [SKIP — overlaps already-registered "${c.unexpectedOverlapWith}"]`
          : '';
        console.log(`  ${c.relPath}  (~${c.fileCount} files)${warn}`);
      }
      console.log(`\nEstimated total: ~${plan.totalCandidateFileCount} files across new projects.`);
      console.log(
        '\nDry-run only — re-run with --apply to register these individually and ' +
          `force-reindex ${plan.containerName} afterwards so nothing is counted twice.\n` +
          `Rollback: restore the automatic registry.json backup --apply writes next to ` +
          `${shortPath(REGISTRY_PATH)}, then \`trace-mcp remove <path>\` + ` +
          `\`trace-mcp index ${shortPath(plan.containerRoot)} --force\`.`,
      );
      return;
    }

    const result = await applySplit(plan);
    if (opts.json) {
      console.log(JSON.stringify({ status: 'applied', plan, result }, null, 2));
      return;
    }
    console.log(`trace-mcp split --apply — ${plan.containerName}\n`);
    console.log(`Registered: ${result.registered.length}`);
    for (const r of result.registered) {
      console.log(`  ${shortPath(r.path)} — indexed ${r.indexed} files`);
    }
    if (result.skippedUnsafe.length > 0) {
      console.log(
        `\nSkipped (unexpected overlap, needs manual review): ${result.skippedUnsafe.length}`,
      );
      for (const s of result.skippedUnsafe) {
        console.log(`  ${shortPath(s.path)} — overlaps "${s.unexpectedOverlapWith}"`);
      }
    }
    if (result.failed.length > 0) {
      console.log(`\nFailed: ${result.failed.length}`);
      for (const f of result.failed) {
        console.log(`  ${shortPath(f.path)} — ${f.error}`);
      }
    }
    if (result.containerReindexed) {
      console.log(
        `\nReindexed ${plan.containerName}: ${result.containerReindexed.indexed} files ` +
          `(was double-counting the now-registered children before this pass).`,
      );
    }
    if (result.backupPath) {
      console.log(`\nRegistry backup: ${shortPath(result.backupPath)}`);
    }
  });
