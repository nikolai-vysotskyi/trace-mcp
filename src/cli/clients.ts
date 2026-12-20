/**
 * `trace-mcp clients status` — report whether each detected MCP client's
 * config currently matches what `trace-mcp init` would write.
 *
 * Used by the desktop app's MCP Clients screen to decide between an
 * "Install" and an "Update" button: when a managed field has drifted from
 * what `init` would write now — including a stale `alwaysLoad: true` left
 * by a pre-#354 `init` run — the row should prompt the user to refresh the
 * config rather than pretend the integration is healthy.
 *
 * `trace-mcp clients update` is the repair half of the same pair, and exists
 * because `init` could not be it. What drifts is the MCP server entry —
 * `command`, `cwd`, a leftover `alwaysLoad` — and repairing it is a different
 * operation from setting trace-mcp up: setup asks which enforcement level to
 * run at, repair must not, because the answer is already in the user's config
 * and re-asking it can only change what the user already chose. `init` is a
 * setup command through and through: `--skip-hooks` writes
 * `tools.agent_behavior = "off"`, and omitting it installs hooks and tweakcc.
 * There is no flag combination that means "reconcile the entry and touch
 * nothing else", so the desktop app's Update button had no safe call to make.
 * This command is that call.
 */

import { Command } from 'commander';
import path from 'node:path';
import {
  configureMcpClients,
  getMcpClientStatuses,
  getProjectPromptsStatus,
  MCP_CLIENT_PICKUP,
  removeMcpClients,
  type McpClientPickup,
  type McpClientStatus,
  type ProjectPromptsStatus,
} from '../init/mcp-client.js';
import type { DetectedMcpClient, InitStepResult } from '../init/types.js';
import { findProjectRoot } from '../project-root.js';
import { minMax } from '../util/minmax.js';

export const clientsCommand = new Command('clients').description(
  'Inspect MCP client configurations',
);

/**
 * Project root for the scope-dependent parts of a client config. Global-scope
 * entries no longer use it at all (TRA-501), so a cwd with no root marker is
 * not a reason to fail: `findProjectRoot` throws there, which is exactly what
 * the desktop app hits when it shells out from inside a packaged bundle.
 *
 * TRA-1933: the app passes `--project` explicitly — its bundled cwd is never
 * the project the user is looking at, so the cwd fallback must not be used
 * when the caller names the root.
 */
function resolveProjectRoot(explicit?: string): string {
  if (explicit) return path.resolve(explicit);
  try {
    return findProjectRoot(process.cwd());
  } catch {
    return process.cwd();
  }
}

clientsCommand
  .command('status')
  .description(
    'Report per-client config status (missing | up_to_date | stale | unmanageable | unknown)',
  )
  .option('--json', 'Output machine-readable JSON')
  .option('--scope <scope>', 'Config scope: global | project', 'global')
  .option('--project <path>', 'Project root for project scope (default: auto-detect from cwd)')
  .option(
    '--client <name>',
    'Restrict to one client (e.g. claude-code). Repeat by passing comma-separated names.',
  )
  .action(
    (opts: { json?: boolean; scope?: 'global' | 'project'; project?: string; client?: string }) => {
      const scope = opts.scope === 'project' ? 'project' : 'global';
      const projectRoot = resolveProjectRoot(opts.project);
      const clientNames = opts.client
        ? // biome-ignore lint/suspicious/noExplicitAny: validated downstream by getMcpClientStatuses
          (opts.client
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean) as any[])
        : undefined;
      const statuses = getMcpClientStatuses(projectRoot, scope, clientNames);

      if (opts.json) {
        console.log(JSON.stringify({ scope, projectRoot, statuses }, null, 2));
        return;
      }

      printHumanReport(scope, statuses);
    },
  );

clientsCommand
  .command('update')
  .description(
    'Rewrite the trace-mcp entry in one or more client configs. Never touches hooks, tweakcc or agent_behavior.',
  )
  .argument(
    '[clients...]',
    'Clients to repair (e.g. cursor amp). Omit to repair every client whose config has drifted.',
  )
  .option('--json', 'Output machine-readable JSON')
  .option('--scope <scope>', 'Config scope: global | project', 'global')
  .option('--project <path>', 'Project root for project scope (default: auto-detect from cwd)')
  .option('--dry-run', 'Report what would be written without writing it')
  .action(
    (
      clients: string[],
      opts: { json?: boolean; scope?: 'global' | 'project'; project?: string; dryRun?: boolean },
    ) => {
      const scope = opts.scope === 'project' ? 'project' : 'global';
      const projectRoot = resolveProjectRoot(opts.project);

      const targets = (
        clients.length > 0
          ? (clients as DetectedMcpClient['name'][])
          : getMcpClientStatuses(projectRoot, scope)
              .filter((s) => s.status === 'stale')
              .map((s) => s.client)
      ) as DetectedMcpClient['name'][];

      const steps =
        targets.length > 0
          ? configureMcpClients(targets, projectRoot, { scope, dryRun: opts.dryRun })
          : [];

      if (opts.json) {
        console.log(JSON.stringify({ scope, projectRoot, clients: targets, steps }, null, 2));
      } else {
        printUpdateReport(targets, steps);
      }

      /* A repair that wrote nothing because every write failed is not a success.
       `skipped` is also how configureMcpClients reports an unknown client name
       and the manual-only pair, so the app can tell "nothing to do" from
       "asked for something impossible" by the exit code alone. */
      if (steps.some((s) => s.action === 'skipped' && s.detail?.startsWith('Error:'))) {
        process.exitCode = 1;
      }
    },
  );

clientsCommand
  .command('disconnect')
  .description(
    'Remove the trace-mcp entry from one or more client configs. Never touches hooks, tweakcc, CLAUDE.md or agent_behavior.',
  )
  .argument(
    '[clients...]',
    'Clients to disconnect (e.g. cursor amp). Omit to disconnect every client with a trace-mcp entry.',
  )
  .option('--json', 'Output machine-readable JSON')
  .option('--scope <scope>', 'Config scope: global | project', 'global')
  .option('--project <path>', 'Project root for project scope (default: auto-detect from cwd)')
  .option('--dry-run', 'Report what would be removed without removing it')
  .action(
    (
      clients: string[],
      opts: { json?: boolean; scope?: 'global' | 'project'; project?: string; dryRun?: boolean },
    ) => {
      const scope = opts.scope === 'project' ? 'project' : 'global';
      const projectRoot = resolveProjectRoot(opts.project);

      /* `legacy` never comes out of getMcpClientStatuses today (a lingering
         legacy key reports as `stale` with reason `legacy-key`), but the
         desktop app already speaks it — match it too so a future status can't
         silently opt a configured client out of a bare disconnect. */
      const targets = (
        clients.length > 0
          ? (clients as DetectedMcpClient['name'][])
          : getMcpClientStatuses(projectRoot, scope)
              .filter(
                (s) =>
                  s.status === 'up_to_date' ||
                  s.status === 'stale' ||
                  (s.status as string) === 'legacy',
              )
              .map((s) => s.client)
      ) as DetectedMcpClient['name'][];

      const steps =
        targets.length > 0
          ? removeMcpClients(targets, projectRoot, { scope, dryRun: opts.dryRun })
          : [];

      if (opts.json) {
        console.log(JSON.stringify({ scope, projectRoot, clients: targets, steps }, null, 2));
      } else {
        printDisconnectReport(targets, steps);
      }

      /* Same failure contract as `update`: only a `skipped` carrying the
         `Error:` marker fails the command. `already_absent` is the
         idempotent second run, not a failure. */
      if (steps.some((s) => s.action === 'skipped' && s.detail?.startsWith('Error:'))) {
        process.exitCode = 1;
      }
    },
  );

clientsCommand
  .command('prompts')
  .description(
    'Report project-level prompt/hook state (CLAUDE.md trace block, project settings.local.json hook, tweakcc). Read-only.',
  )
  .option('--json', 'Output machine-readable JSON')
  .option('--project <path>', 'Project root to inspect (default: auto-detect from cwd)')
  .action((opts: { json?: boolean; project?: string }) => {
    const prompts = getProjectPromptsStatus(resolveProjectRoot(opts.project));

    if (opts.json) {
      console.log(JSON.stringify(prompts, null, 2));
      return;
    }

    printPromptsReport(prompts);
  });

function printPromptsReport(p: ProjectPromptsStatus): void {
  console.log(`Project prompts (${p.projectRoot})\n`);
  const block = (exists: boolean, hasBlock: boolean) =>
    !exists ? '[absent]' : hasBlock ? '[ok]    ' : '[plain] ';
  console.log(`  CLAUDE.md  ${block(p.claudeMdExists, p.claudeMdHasTraceBlock)}  trace block`);
  console.log(`  AGENTS.md  ${block(p.agentsMdExists, p.agentsMdHasTraceBlock)}  trace block`);
  console.log(
    `  hook       ${p.projectHook === 'active' ? '[ok]    ' : '[missing]'}  ${p.projectHookPath ?? 'no settings.local.json'}`,
  );
  console.log(`  tweakcc    ${p.tweakccPrompts ? '[ok]    ' : '[absent]'}  system prompts`);
}

function printDisconnectReport(targets: string[], steps: InitStepResult[]): void {
  if (targets.length === 0) {
    console.log('No client config holds a trace-mcp entry.');
    return;
  }
  for (const s of steps) {
    console.log(`  ${s.action.padEnd(18)}  ${s.target}${s.detail ? `  (${s.detail})` : ''}`);
  }
  // TRA-1647, removal side: the client unloads the server only on restart, so
  // a row that just lost its entry still shows the server until then. Name
  // the next step per client, right under the row that was removed. (The
  // mocked mcp-client module in tests/cli/clients.test.ts does not export the
  // table — hence the optional access, same as printUpdateReport.)
  for (const name of targets) {
    const pickup = (MCP_CLIENT_PICKUP as Record<string, McpClientPickup | null> | undefined)?.[
      name
    ];
    if (!pickup || pickup === 'hot-reload') continue;
    const removed = steps.some((s) => s.action === 'removed' && s.detail?.startsWith(`${name} (`));
    if (removed) console.log(`  → ${formatDisconnectHint(name, pickup)}`);
  }
}

/**
 * English CLI copy of the disconnect pickup metadata. "Unload", not "apply
 * the update" — the entry is gone, what lingers is the running server. Keep
 * these sentences in sync with the `disconnectPickup*` catalogue keys in
 * packages/app/src/shared/i18n/catalog/en/clients.ts.
 */
function formatDisconnectHint(name: string, pickup: McpClientPickup): string {
  const label = formatClientDisplayName(name);
  switch (pickup) {
    case 'restart-app':
      return `Restart ${label} to unload the server.`;
    case 'restart-session':
      return `Restart the ${label} session to unload the server.`;
    case 'reload-window':
      return `Reload the ${label} window to unload the server.`;
    case 'hot-reload':
      return '';
  }
}

function printUpdateReport(targets: string[], steps: InitStepResult[]): void {
  if (targets.length === 0) {
    console.log('Every MCP client config already matches what trace-mcp writes.');
    return;
  }
  for (const s of steps) {
    console.log(`  ${s.action.padEnd(18)}  ${s.target}${s.detail ? `  (${s.detail})` : ''}`);
  }
  // TRA-1647: a write that landed but isn't picked up until restart reads as
  // "Update did nothing". Say the next step, per client, right under the row
  // that wrote. (The mocked mcp-client module in tests/cli/clients.test.ts
  // does not export the table — hence the optional access.)
  for (const name of targets) {
    const pickup = (MCP_CLIENT_PICKUP as Record<string, McpClientPickup | null> | undefined)?.[
      name
    ];
    if (!pickup || pickup === 'hot-reload') continue;
    const wrote = steps.some(
      (s) =>
        (s.action === 'created' || s.action === 'updated') && s.detail?.startsWith(`${name} (`),
    );
    if (wrote) console.log(`  → ${formatPickupHint(name, pickup)}`);
  }
}

/**
 * English CLI copy of the pickup metadata. The CLI prints English directly
 * (unlike the desktop app, which localises the same codes) — keep these three
 * sentences in sync with the `pickup*` catalogue keys in
 * packages/app/src/shared/i18n/catalog/en/clients.ts.
 */
function formatPickupHint(name: string, pickup: McpClientPickup): string {
  const label = formatClientDisplayName(name);
  switch (pickup) {
    case 'restart-app':
      return `Restart ${label} to apply the update.`;
    case 'restart-session':
      return `Restart the ${label} session to apply the update.`;
    case 'reload-window':
      return `Reload the ${label} window to apply the update.`;
    case 'hot-reload':
      return '';
  }
}

function formatClientDisplayName(name: string): string {
  const names: Record<string, string> = {
    'claude-code': 'Claude Code',
    'claw-code': 'Claw Code',
    'claude-desktop': 'Claude Desktop',
    cursor: 'Cursor',
    windsurf: 'Windsurf',
    continue: 'Continue',
    junie: 'Junie',
    codex: 'Codex',
    hermes: 'Hermes Agent',
    amp: 'AMP',
    'factory-droid': 'Factory Droid',
    cline: 'Cline',
    kilocode: 'KiloCode',
    antigravity: 'Antigravity',
    kimi: 'Kimi Code CLI',
    opencode: 'OpenCode',
    orchestrator: 'Orchestrator',
  };
  return names[name] ?? name;
}

function printHumanReport(scope: string, statuses: McpClientStatus[]): void {
  console.log(`MCP client configurations (scope: ${scope})\n`);
  const widthName = Math.max(6, minMax(statuses.map((s) => s.client.length)).max);
  for (const s of statuses) {
    const pad = s.client.padEnd(widthName);
    const tag = formatStatusTag(s);
    const path = s.configPath ?? '—';
    const reason = s.staleReason ? `  (drift: ${s.staleReason})` : '';
    const level = s.level ? `  level: ${s.level}` : '';
    const hook = s.hook && s.hook !== 'na' ? `  hook: ${s.hook}` : '';
    console.log(`  ${pad}  ${tag}  ${path}${level}${hook}${reason}`);
  }
}

function formatStatusTag(s: McpClientStatus): string {
  switch (s.status) {
    case 'up_to_date':
      return '[ok]      ';
    case 'missing':
      return '[install] ';
    case 'stale':
      return '[update]  ';
    case 'unmanageable':
      return '[manual]  ';
    case 'unknown':
      return '[present] ';
  }
}
