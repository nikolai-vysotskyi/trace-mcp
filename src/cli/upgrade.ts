/**
 * `trace-mcp upgrade` command.
 * Updates hooks, runs DB migrations, force-reindexes, refreshes CLAUDE.md.
 * Operates on all registered projects by default, or a specific one if [dir] is given.
 */

import fs from 'node:fs';
import path from 'node:path';
import { Command } from 'commander';
import { updateClaudeMd } from '../init/claude-md.js';
import { detectGuardHook } from '../init/detector.js';
import {
  installGuardHook,
  installPackLatchHook,
  installWorktreeHook,
  isHookOutdated,
} from '../init/hooks.js';
import { setupLauncher } from '../init/launcher.js';
import { refreshStampAfterHookRefresh, STAMP_PATH } from '../init/version-stamp.js';

declare const PKG_VERSION_INJECTED: string;
const PKG_VERSION =
  typeof PKG_VERSION_INJECTED !== 'undefined' ? PKG_VERSION_INJECTED : '0.0.0-dev';

import { loadConfig } from '../config.js';
import { migrateGlobalConfig } from '../config-jsonc.js';
import { initializeDatabase } from '../db/schema.js';
import { Store } from '../db/store.js';
import { ensureGlobalDirs, getDbPath, GLOBAL_CONFIG_PATH } from '../global.js';
import { IndexingPipeline } from '../indexer/pipeline.js';
import type { InitStepResult } from '../init/types.js';
import { logger } from '../logger.js';
import { PluginRegistry } from '../plugin-api/registry.js';
import { listProjects, updateLastIndexed } from '../registry.js';

export const upgradeCommand = new Command('upgrade')
  .description(
    'Upgrade trace-mcp: run DB migrations, reindex with latest plugins, update hooks and CLAUDE.md',
  )
  .argument('[dir]', 'Project directory (omit to upgrade all registered projects)')
  .option('--skip-hooks', 'Do not update guard hooks')
  .option('--skip-reindex', 'Do not trigger reindex')
  .option('--skip-claude-md', 'Do not update CLAUDE.md block')
  .option('--dry-run', 'Show what would be done without writing files')
  .option('--json', 'Output results as JSON')
  .action(
    async (
      dir: string | undefined,
      opts: {
        skipHooks?: boolean;
        skipReindex?: boolean;
        skipClaudeMd?: boolean;
        dryRun?: boolean;
        json?: boolean;
      },
    ) => {
      // Determine which projects to upgrade
      const projectRoots: string[] = [];

      if (dir) {
        projectRoots.push(path.resolve(dir));
      } else {
        const projects = listProjects();
        for (const p of projects) {
          if (fs.existsSync(p.root)) {
            projectRoots.push(p.root);
          } else {
            logger.warn({ root: p.root }, 'Skipping stale project (directory not found)');
          }
        }
        // Note: no projects is allowed — global work (launcher, hooks,
        // CLAUDE.md) still runs so `npm i -g trace-mcp@new && trace-mcp upgrade`
        // refreshes the shim even before any project is registered.
      }

      const allSteps: Array<{ projectRoot: string; steps: InitStepResult[] }> = [];

      for (const projectRoot of projectRoots) {
        const steps: InitStepResult[] = [];

        // Load config for this project
        const configResult = await loadConfig(projectRoot);
        if (configResult.isErr()) {
          logger.error(
            { error: configResult.error, project: projectRoot },
            'Failed to load config',
          );
          steps.push({ target: projectRoot, action: 'skipped', detail: 'Config load failed' });
          allSteps.push({ projectRoot, steps });
          continue;
        }
        const config = configResult.value;

        // Resolve DB path
        const dbPath = getDbPath(projectRoot);
        ensureGlobalDirs();

        if (!opts.dryRun) {
          try {
            // Run migrations
            const db = initializeDatabase(dbPath);
            const store = new Store(db);

            const versionRow = db
              .prepare('SELECT value FROM schema_meta WHERE key = ?')
              .get('schema_version') as { value: string } | undefined;
            const currentVersion = versionRow ? parseInt(versionRow.value, 10) : 0;
            steps.push({
              target: dbPath,
              action: 'updated',
              detail: `Schema v${currentVersion}`,
            });

            // Force reindex
            if (!opts.skipReindex) {
              const registry = PluginRegistry.createWithDefaults();

              const pipeline = new IndexingPipeline(store, registry, config, projectRoot);
              const result = await pipeline.indexAll(true);
              steps.push({
                target: projectRoot,
                action: 'updated',
                detail: `Reindexed: ${result.indexed} files, ${result.skipped} skipped, ${result.errors} errors`,
              });
              updateLastIndexed(projectRoot);
            }

            db.close();
          } catch (err) {
            logger.error({ error: (err as Error).message, project: projectRoot }, 'Upgrade failed');
            steps.push({
              target: projectRoot,
              action: 'skipped',
              detail: `Upgrade failed: ${(err as Error).message}`,
            });
          }
        } else {
          steps.push({ target: dbPath, action: 'skipped', detail: 'Would run migrations' });
          if (!opts.skipReindex) {
            steps.push({ target: projectRoot, action: 'skipped', detail: 'Would force reindex' });
          }
        }

        allSteps.push({ projectRoot, steps });
      }

      // Global steps run regardless of whether any projects are registered.
      // Ensure a bucket exists so they surface in output even with no projects.
      let globalSteps: InitStepResult[];
      if (allSteps.length > 0) {
        globalSteps = allSteps[0].steps;
      } else {
        globalSteps = [];
        allSteps.push({ projectRoot: '(global)', steps: globalSteps });
      }

      // Global: bring the config file itself forward (new keys, and the TRA-538
      // `tools.preset` default rewrite). `init` already did this; an upgrade
      // that skipped it left every pre-existing install on its old defaults.
      if (opts.dryRun) {
        globalSteps.push({
          target: GLOBAL_CONFIG_PATH,
          action: 'skipped',
          detail: 'Would migrate global config',
        });
      } else {
        const migration = migrateGlobalConfig();
        if (migration.changed) {
          globalSteps.push({
            target: GLOBAL_CONFIG_PATH,
            action: 'updated',
            detail: `Config migrated — ${migration.added.join(', ')}`,
          });
        }
      }

      // Refresh the stable launcher shim + config. Must run on every upgrade —
      // launcher.env embeds absolute node + cli paths, and those change whenever
      // trace-mcp is reinstalled under a different Node version.
      globalSteps.push(
        ...setupLauncher({
          dryRun: opts.dryRun,
          force: false,
          pkgVersion: PKG_VERSION,
        }),
      );

      // Global: update guard hook if outdated
      if (!opts.skipHooks) {
        const { hasGuardHook, guardHookVersion } = detectGuardHook();
        if (hasGuardHook && isHookOutdated(guardHookVersion)) {
          globalSteps.push(installGuardHook({ dryRun: opts.dryRun }));
        }
        // Always ensure pack-latch and worktree hooks are installed
        globalSteps.push(installPackLatchHook({ dryRun: opts.dryRun }));
        globalSteps.push(...installWorktreeHook({ dryRun: opts.dryRun }));
      }

      // Global: refresh CLAUDE.md
      if (!opts.skipClaudeMd) {
        globalSteps.push(updateClaudeMd(process.cwd(), { dryRun: opts.dryRun, scope: 'global' }));
      }

      // Refresh version stamp after hook/launcher upgrade so session start doesn't emit false version drift warning
      const stampRefreshed = refreshStampAfterHookRefresh(PKG_VERSION, {
        dryRun: opts.dryRun,
        skipHooks: opts.skipHooks,
      });
      if (stampRefreshed) {
        globalSteps.push({
          target: STAMP_PATH,
          action: 'updated',
          detail: `Version stamp refreshed (${PKG_VERSION})`,
        });
      } else if (opts.dryRun && !opts.skipHooks) {
        globalSteps.push({
          target: STAMP_PATH,
          action: 'skipped',
          detail: `Would refresh version stamp (${PKG_VERSION})`,
        });
      }

      // Report
      const header = opts.dryRun ? 'trace-mcp upgrade (dry run)' : 'trace-mcp upgrade';
      if (opts.json) {
        console.log(JSON.stringify(allSteps, null, 2));
      } else {
        console.log(header);
        for (const { projectRoot, steps } of allSteps) {
          const header =
            projectRoot === '(global)'
              ? '\n  Global'
              : `\n  Project: ${path.basename(projectRoot)} (${projectRoot})`;
          console.log(header);
          for (const step of steps) {
            console.log(`    ${step.action}: ${step.detail ?? step.target}`);
          }
        }
        console.log();
      }
    },
  );
