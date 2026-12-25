/**
 * MCP client configuration: detect and write trace-mcp server entries.
 * Supports both project-scoped and global installation.
 */

import { execSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { applyEdits, type FormattingOptions, modify, parse as parseJsonc } from 'jsonc-parser';
import YAML from 'yaml';
import { atomicWriteJson, atomicWriteString } from '../utils/atomic-write.js';
import { buildToolPrefixMigrationStep } from '../utils/path-migration.js';
import { readIfExists } from '../utils/safe-fs.js';
import { getHomeDir } from './home.js';
import { isGuardHookInstalled } from './hooks.js';
import { getLauncherPath } from './launcher.js';
import { hasTweakccPrompts } from './tweakcc.js';
import {
  defaultOrchestratorCliPath,
  listOrchestratorConnectors,
  orchestratorConnectorMatches,
  pinpointOrchestratorConnectorDrift,
  resolveOrchestratorCli,
  runOrchestratorCli,
} from '../../packages/app/src/shared/orchestrator.js';
import type { DetectedMcpClient, InitStepResult } from './types.js';
import {
  ALL_MCP_CLIENT_NAMES as REGISTRY_ALL_MCP_CLIENT_NAMES,
  ALWAYS_GLOBAL_CLIENTS as REGISTRY_ALWAYS_GLOBAL_CLIENTS,
  CLAUDE_FAMILY_CONFIG_DIR as REGISTRY_CLAUDE_FAMILY_CONFIG_DIR,
  getMcpClientSpec,
  MCP_CLIENT_PICKUP as REGISTRY_MCP_CLIENT_PICKUP,
  resolveMcpClientPath,
  type McpClientFormat,
  type McpClientName,
  type McpClientPathContext,
  type McpClientPickup,
  type McpClientSpec,
} from '../../packages/app/src/shared/mcp-detector-registry.js';

export type { McpClientPickup };

function getHome(): string {
  return getHomeDir();
}

/**
 * Server key clients register us under. `MCP_KEY` is what `init` writes
 * going forward; `LEGACY_MCP_KEY` is the pre-TRA-611 name every writer below
 * also deletes/replaces in place, so re-running `init` migrates a client
 * seamlessly instead of leaving both keys registered side by side.
 */
export const MCP_KEY = 'trace';
export const LEGACY_MCP_KEY = 'trace-mcp';

/**
 * Detect whether Claude Desktop (the unified Claude.app on macOS, or the
 * Claude Desktop binary on Windows/Linux) is currently running.
 *
 * Why this matters: Claude.app owns `claude_desktop_config.json` at runtime
 * and rewrites the whole file whenever its `preferences` change, WITHOUT
 * preserving foreign top-level keys like `mcpServers`. So if we write an
 * mcpServers entry while the app is open, the next preferences update
 * silently drops it.
 */
function isClaudeDesktopRunning(): boolean {
  try {
    if (process.platform === 'darwin') {
      // Can't use `pgrep -x Claude` — on macOS ps reports the full bundle path
      // as the comm, and `-x` needs an exact match. Can't use `pgrep Claude`
      // either — it would also match the Claude Code CLI (lowercase `claude`
      // binary in ~/.cursor/... or ~/Library/.../claude.app). Match the
      // unified-app bundle path explicitly.
      const out = execSync('ps -A -o command=', {
        encoding: 'utf-8',
        stdio: ['ignore', 'pipe', 'ignore'],
      });
      return /\/Applications\/Claude\.app\/Contents\/MacOS\/Claude(?:\s|$)/m.test(out);
    }
    if (process.platform === 'linux') {
      // Linux Claude Desktop binary is `claude-desktop` — distinct from Code CLI.
      execSync('pgrep -x claude-desktop', { stdio: 'ignore' });
      return true;
    }
    if (process.platform === 'win32') {
      const out = execSync('tasklist /FI "IMAGENAME eq Claude.exe" /FO CSV /NH', {
        encoding: 'utf-8',
        stdio: ['ignore', 'pipe', 'ignore'],
      });
      return /Claude\.exe/i.test(out);
    }
  } catch {
    // Non-zero exit or missing tool — treat as not running.
  }
  return false;
}

interface McpServerEntry {
  command: string;
  args: string[];
  cwd?: string;
  env?: Record<string, string>;
  /**
   * Legacy field, never written by `init` anymore (GH #354): setting it
   * server-wide forced Claude Code to load all ~169 tools into the system
   * prompt (~52k tokens) instead of the per-tool `_meta: {
   * 'anthropic/alwaysLoad': true }` stamp already applied by
   * `stampAlwaysLoad()` (src/server/tool-gate-helpers.ts) to the 15
   * first-five-minutes tools, which gives the same "available from turn
   * one" property at ~6.9k tokens. Kept on the type only so drift detection
   * (`entryMatches`/`pinpointEntryDrift`) can recognize and flag a `true`
   * left over from an older `trace-mcp init` run as stale.
   */
  alwaysLoad?: boolean;
}

/**
 * Build the MCP command entry. All clients use the stable launcher shim at
 * ~/.trace-mcp/bin/trace-mcp — the shim resolves node + dist/cli.js at
 * runtime from launcher.env (or probe fallback), so the MCP registration
 * path is version-independent and survives node upgrades.
 */
function buildMcpEntry(): { command: string } {
  return { command: getLauncherPath() };
}

/**
 * CLI-facing instructions for a client with no writable config file. The app
 * owns its own copyable snippets (manualHints.ts); this keeps `init` and
 * `clients update` honest instead of reporting a write that never happened.
 */
function manualSetupDetail(name: DetectedMcpClient['name']): string {
  const launcher = getLauncherPath();
  switch (name) {
    case 'jetbrains-ai':
      return `Add via Settings → Tools → AI Assistant → MCP → Add → Command: ${launcher}, Args: serve`;
    case 'warp':
      return `Open Settings → Agents → MCP servers → + Add → paste: ${JSON.stringify({ mcpServers: { [MCP_KEY]: { command: launcher, args: ['serve'] } } })}`;
    case 'aider':
      return `Aider has no native MCP config; point your MCP bridge at ${launcher} serve`;
    case 'openhands':
      return `Add via Settings → MCP Servers → stdio → Command: ${launcher}, Args: serve`;
    case 'gemini-cli':
      return `Gemini CLI is deprecated in favour of Antigravity; add manually via ~/.gemini/settings.json (Command: ${launcher}, Args: serve)`;
    case 'docker-agent':
      return `Add under mcps: in your Docker Agent YAML — command: ${launcher}, args: [serve]`;
    case 'trae':
      return `Trae publishes no global config path — use project scope (.trae/mcp.json) or Settings → MCP → Command: ${launcher}, Args: serve`;
    default: {
      const label = getMcpClientSpec(name)?.label ?? name;
      return `Configure ${label} manually (Command: ${launcher}, Args: serve)`;
    }
  }
}

export type McpScope = 'global' | 'project';

/**
 * Configure selected MCP clients to use trace-mcp.
 * Global scope: writes to user-level config (works in any project).
 * Project scope: writes to project-local config.
 */
export function configureMcpClients(
  clientNames: DetectedMcpClient['name'][],
  projectRoot: string,
  opts: { scope: McpScope; dryRun?: boolean },
): InitStepResult[] {
  const results: InitStepResult[] = [];

  for (const name of clientNames) {
    const spec = getMcpClientSpec(name);
    const format = spec?.format ?? 'manual';

    // JetBrains AI Assistant: config stored in IDE XML (llm.mcpServers.xml), not editable as JSON.
    // If Claude Desktop is also selected, user can "Import from Claude" in the IDE.
    // TRA-1109: name the absolute launcher shim, not a bare binary from PATH —
    // that can resolve to a stale install while auto-configured clients use the shim.
    if (name === 'jetbrains-ai') {
      const hasClaudeDesktop = clientNames.includes('claude-desktop');
      const launcher = getLauncherPath();
      results.push({
        target: 'JetBrains AI Assistant',
        action: 'skipped',
        detail: hasClaudeDesktop
          ? 'Use "Import from Claude" in Settings → Tools → AI Assistant → MCP'
          : `Add via Settings → Tools → AI Assistant → MCP → Add → Command: ${launcher}, Args: serve`,
      });
      continue;
    }

    // Warp: configuration is stored in cloud-synced storage, not a writable file.
    // The user must paste the entry via Settings → Agents → MCP servers. If
    // claude-code is also selected, Warp can pick our entry up automatically
    // via "File-based MCP servers" detection.
    if (name === 'warp') {
      const hasClaudeCode = clientNames.includes('claude-code');
      const launcher = getLauncherPath();
      // No working_directory: Warp's MCP config is cloud-synced and user-level,
      // so pinning it to the directory `init` ran in would be wrong everywhere
      // else (TRA-501). Warp launches the server in the session's own directory.
      const snippet = JSON.stringify({
        mcpServers: {
          [MCP_KEY]: { command: launcher, args: ['serve'] },
        },
      });
      results.push({
        target: 'Warp',
        action: 'skipped',
        detail: hasClaudeCode
          ? 'Enable Settings → Agents → MCP servers → "File-based MCP servers" to inherit trace from Claude Code, or paste: ' +
            snippet
          : 'Open Settings → Agents → MCP servers → + Add → paste: ' + snippet,
      });
      continue;
    }

    // Orchestrator (Orchestrator.inc / AO): connectors are daemon-managed and
    // registered through `ao connector add <key> -- <command> [args...]`.
    // Global-only — a connector is given to every agent session. Existing
    // sessions keep the connectors they started with, so the pickup code is
    // restart-session.
    if (name === 'orchestrator') {
      const aoCli = resolveOrchestratorCli(getHome());
      const configPath = aoCli ?? defaultOrchestratorCliPath(getHome());
      if (!aoCli) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail:
            'Error: Orchestrator CLI (ao) not found — install Orchestrator from https://orchestrator.inc and retry.',
        });
        continue;
      }

      const launcher = buildMcpEntry().command;
      const args = ['serve'];
      const listing = listOrchestratorConnectors(aoCli);
      const connectors = listing.ok ? listing.connectors : [];
      const trace = connectors.find((c) => c.key === MCP_KEY);
      const legacy = connectors.find((c) => c.key === LEGACY_MCP_KEY);
      const traceMatches = Boolean(trace && orchestratorConnectorMatches(trace, launcher, args));

      if (traceMatches && !legacy) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }

      try {
        if (traceMatches) {
          // The trace connector is already correct; only the legacy key lingers.
          const removed = runOrchestratorCli(aoCli, ['connector', 'remove', LEGACY_MCP_KEY]);
          if (!removed.ok) throw new Error(removed.error ?? 'Could not remove legacy connector');
          results.push({
            target: configPath,
            action: 'updated',
            detail: `${name} (${opts.scope})`,
          });
          continue;
        }
        // `ao connector add` refuses an existing key (`CONNECTOR_KEY_EXISTS`),
        // so replace drifted entries and drop the pre-TRA-611 legacy key.
        if (legacy) {
          const removed = runOrchestratorCli(aoCli, ['connector', 'remove', LEGACY_MCP_KEY]);
          if (!removed.ok) throw new Error(removed.error ?? 'Could not remove legacy connector');
        }
        if (trace) {
          const removed = runOrchestratorCli(aoCli, ['connector', 'remove', MCP_KEY]);
          if (!removed.ok) throw new Error(removed.error ?? 'Could not remove connector');
        }
        const added = runOrchestratorCli(aoCli, [
          'connector',
          'add',
          MCP_KEY,
          '--',
          launcher,
          ...args,
        ]);
        if (!added.ok) throw new Error(added.error ?? 'Could not add connector');
        results.push({
          target: configPath,
          action: trace || legacy ? 'updated' : 'created',
          detail: `${name} (${opts.scope})`,
        });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Manual-only clients: no writable config file. Keep the row honest — a
    // skipped step with the paste-ready steps, never a pretend write.
    if (format === 'manual') {
      results.push({ target: name, action: 'skipped', detail: manualSetupDetail(name) });
      continue;
    }

    // AMP (Sourcegraph Amp): JSONC with the literal-dot key `amp.mcpServers`.
    // Use jsonc-parser's modify()/applyEdits() so existing comments and formatting
    // are preserved across writes.
    if (format === 'amp-jsonc') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);

      if (fs.existsSync(configPath) && ampEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeAmpJsoncEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Factory Droid: standard JSON `mcpServers`, but each entry needs `type: "stdio"`.
    if (format === 'factory-json') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope) as McpServerEntry & {
        type: 'stdio';
      };

      if (fs.existsSync(configPath) && factoryEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeFactoryJsonEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Zed: `context_servers` (not `mcpServers`) in settings.json, entries
    // stamped `source: "custom"`. jsonc-parser modify()/applyEdits() so the
    // rest of the editor config (and any comments) survives the write.
    if (format === 'zed-jsonc') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);

      if (fs.existsSync(configPath) && zedEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeZedJsoncEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // OpenCode: JSON format with `mcp` key and `command: string[]`
    if (format === 'opencode-json') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedOpenCodeEntry();

      if (fs.existsSync(configPath) && opencodeEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeOpenCodeJsonEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Hermes Agent: YAML format, always global, key `mcp_servers.trace-mcp`.
    if (format === 'hermes-yaml') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }

      const entry = buildExpectedEntry(name, projectRoot, opts.scope);

      if (fs.existsSync(configPath) && hermesEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }

      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }

      try {
        const action = writeHermesYamlEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Codex: TOML format
    if (format === 'codex-toml') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }

      const entry = buildExpectedEntry(name, projectRoot, opts.scope);

      if (fs.existsSync(configPath) && codexEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }

      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }

      try {
        const action = writeCodexTomlEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Muse Code: standard mcpServers JSON, but the app refuses to start
    // without the root `schema_version: 1` key.
    if (format === 'muse-json') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);
      if (fs.existsSync(configPath) && museEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeMuseJsonEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Goose: YAML `extensions:` map (not mcpServers).
    if (format === 'goose-yaml') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);
      if (fs.existsSync(configPath) && gooseEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeGooseYamlEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Mistral Vibe: TOML `[[mcp_servers]]` array-of-tables with name/transport.
    if (format === 'vibe-toml') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);
      if (fs.existsSync(configPath) && vibeEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeVibeTomlEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Crush (legacy JSON): top-level `mcp` map, stdio entries carry type: stdio.
    if (format === 'crush-json') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);
      if (fs.existsSync(configPath) && crushEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeCrushJsonEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Codewhale: JSON `servers` map or its `mcpServers` alias (exactly one).
    if (format === 'codewhale-json') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);
      if (fs.existsSync(configPath) && codewhaleEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeCodewhaleJsonEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // Autohand Code: JSON `mcp.servers` array keyed by `name`.
    if (format === 'autohand-json') {
      const configPath = getConfigPath(name, projectRoot, opts.scope);
      if (!configPath) {
        results.push({ target: name, action: 'skipped', detail: 'Unknown client' });
        continue;
      }
      const entry = buildExpectedEntry(name, projectRoot, opts.scope);
      if (fs.existsSync(configPath) && autohandEntryMatches(configPath, entry)) {
        results.push({ target: configPath, action: 'already_configured', detail: name });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would configure ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        const action = writeAutohandJsonEntry(configPath, entry);
        results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    // All other clients: JSON format with mcpServers key
    const configPath = getConfigPath(name, projectRoot, opts.scope);
    if (!configPath) {
      results.push({
        target: name,
        action: 'skipped',
        detail: spec?.manual ? manualSetupDetail(name) : 'Unknown client',
      });
      continue;
    }

    // Claude Desktop (the unified Claude.app) rewrites claude_desktop_config.json
    // whenever its own preferences change, dropping any foreign top-level keys.
    // If it's running during init, our write wins briefly and then gets clobbered
    // on the next preferences flush. Refuse to write and tell the user to quit.
    // The `Error:` prefix is the failure marker: `clients update` keys its
    // exit code on it, and the desktop app keys its blocked-sheet on it
    // (TRA-1645) — without it a refusal exits 0 and the Update button spins
    // into nothing.
    if (name === 'claude-desktop' && !opts.dryRun && isClaudeDesktopRunning()) {
      results.push({
        target: configPath,
        action: 'skipped',
        detail:
          'Error: Claude.app is running — it will overwrite mcpServers. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp init`.',
      });
      continue;
    }

    if (opts.dryRun) {
      results.push({
        target: configPath,
        action: 'skipped',
        detail: `Would configure ${name} (${opts.scope})`,
      });
      continue;
    }

    // All clients point at the stable launcher shim. The shim handles all
    // node/cli-path resolution at runtime, so the registration stays valid
    // across node upgrades, nvm switches, and trace-mcp reinstalls.
    const entry: McpServerEntry = buildExpectedEntry(name, projectRoot, opts.scope);

    // Refresh-in-place: if an existing entry matches what we'd write, report
    // already_configured; otherwise overwrite. This keeps the entry current
    // when node/bin paths change across trace-mcp upgrades without requiring
    // --force, and heals stale bare-`trace-mcp` commands from older installs.
    if (fs.existsSync(configPath) && entryMatches(configPath, entry)) {
      results.push({ target: configPath, action: 'already_configured', detail: name });
      continue;
    }

    try {
      const action = writeJsonEntry(configPath, entry);

      // For Claude Desktop specifically, verify the write survived. The app
      // may have been launched between our isClaudeDesktopRunning() check
      // and now; if it flushed preferences, our entry is already gone.
      // Same `Error:` failure marker as the refusal above (TRA-1645).
      if (name === 'claude-desktop' && !verifyTraceMcpEntry(configPath)) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail:
            'Error: Write was overwritten by Claude.app. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp init`.',
        });
        continue;
      }

      results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });
    } catch (err) {
      results.push({
        target: configPath,
        action: 'skipped',
        detail: `Error: ${(err as Error).message}`,
      });
    }
  }

  // TRA-650: the mcpServers entry above and a Claude-family client's
  // settings.json (permission allowlist entries, hook `matcher` strings) are
  // two different files that go stale on the exact same rename — rewriting
  // the tool-name prefix here keeps them in sync as part of this function's
  // own consistency boundary. This is deliberately in `configureMcpClients`
  // itself, not only in `trace init`'s `migrateLegacyToolPrefix` step: the
  // desktop app's "Migrate" button calls `trace clients update`, which calls
  // this function directly and nothing else (see clients.ts's own comment on
  // why it can't route through `init`) — without this, clicking Migrate left
  // an allowlisted tool re-prompting and a hook matcher silently dead
  // immediately after the click (review finding on this PR).
  for (const name of clientNames) {
    const configDir = CLAUDE_FAMILY_CONFIG_DIR[name];
    if (!configDir) continue;

    // claude-desktop shares '.claude' with claude-code here but, like its
    // mcpServers entry above (see ALWAYS_GLOBAL_CLIENTS on buildExpectedEntry),
    // its settings.json is never project-scoped — a project-scoped run must
    // not go pinning a `<project>/.claude/settings.local.json` write for it.
    const effectiveScope: McpScope = ALWAYS_GLOBAL_CLIENTS.has(name) ? 'global' : opts.scope;
    const settingsFile =
      effectiveScope === 'global'
        ? path.join(getHome(), configDir, 'settings.json')
        : path.resolve(projectRoot, configDir, 'settings.local.json');

    const step = buildToolPrefixMigrationStep(settingsFile, { dryRun: opts.dryRun });
    if (step) results.push(step);
  }

  return results;
}

// ---------------------------------------------------------------------------
// Removal (disconnect): the mirror of configureMcpClients (TRA-1932)
// ---------------------------------------------------------------------------

/**
 * Remove the trace-mcp server entry for selected MCP clients.
 *
 * Boundary (TRA-1932): this removes ONLY the MCP entry — both the current
 * `trace` key and the legacy `trace-mcp` key. Hooks, tweakcc prompts and the
 * CLAUDE.md block are shared across the Claude family and stay untouched:
 * disconnecting Cursor must not rip the redirect out from under Claude Code.
 *
 * Missing config file (or a file with neither key) is `already_absent`, not
 * an error — disconnect is idempotent, so a second run reports absence.
 * Real failures carry the same `Error:` marker `clients update` keys its exit
 * code (and the desktop app its blocked sheet) on.
 */
export function removeMcpClients(
  clientNames: DetectedMcpClient['name'][],
  projectRoot: string,
  opts: { scope: McpScope; dryRun?: boolean },
): InitStepResult[] {
  const results: InitStepResult[] = [];

  for (const name of clientNames) {
    // JetBrains AI Assistant / Warp: IDE/cloud-managed config, no file to edit.
    if (name === 'jetbrains-ai' || name === 'warp') {
      results.push({
        target: name,
        action: 'skipped',
        detail: `Remove the trace entry for ${name} in its Settings UI (managed outside trace-mcp)`,
      });
      continue;
    }

    // New manual-only clients have no file to remove; older daemons still send
    // only the pair above through rich status, so handle both by registry flag.
    const removeSpec = getMcpClientSpec(name);
    if (removeSpec?.format === 'manual') {
      results.push({
        target: name,
        action: 'skipped',
        detail: `Remove the trace entry for ${name} in its Settings UI (managed outside trace-mcp)`,
      });
      continue;
    }

    // Orchestrator connectors are daemon-managed; removal goes through the CLI.
    if (name === 'orchestrator') {
      const aoCli = resolveOrchestratorCli(getHome());
      const configPath = aoCli ?? defaultOrchestratorCliPath(getHome());
      if (!aoCli) {
        results.push({
          target: configPath,
          action: 'already_absent',
          detail: `${name} (${opts.scope})`,
        });
        continue;
      }
      const listing = listOrchestratorConnectors(aoCli);
      if (!listing.ok) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${listing.error ?? 'Could not list Orchestrator connectors'}`,
        });
        continue;
      }
      const keys = [MCP_KEY, LEGACY_MCP_KEY].filter((key) =>
        listing.connectors.some((c) => c.key === key),
      );
      if (keys.length === 0) {
        results.push({
          target: configPath,
          action: 'already_absent',
          detail: `${name} (${opts.scope})`,
        });
        continue;
      }
      if (opts.dryRun) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would disconnect ${name} (${opts.scope})`,
        });
        continue;
      }
      try {
        for (const key of keys) {
          const removed = runOrchestratorCli(aoCli, ['connector', 'remove', key]);
          if (!removed.ok) throw new Error(removed.error ?? `Could not remove connector ${key}`);
        }
        results.push({ target: configPath, action: 'removed', detail: `${name} (${opts.scope})` });
      } catch (err) {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Error: ${(err as Error).message}`,
        });
      }
      continue;
    }

    const configPath = getConfigPath(name, projectRoot, opts.scope);
    if (!configPath) {
      results.push({
        target: name,
        action: 'skipped',
        detail: removeSpec?.manual ? manualSetupDetail(name) : 'Unknown client',
      });
      continue;
    }

    // Same clobber as the write path (TRA-1645): Claude.app rewrites
    // claude_desktop_config.json while running, so a removal now would read
    // back as still present — or worse, report success for a no-op. Refuse
    // with the `Error:` failure marker instead of a silent lie.
    if (name === 'claude-desktop' && !opts.dryRun && isClaudeDesktopRunning()) {
      results.push({
        target: configPath,
        action: 'skipped',
        detail:
          'Error: Claude.app is running — it will overwrite mcpServers. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp clients disconnect`.',
      });
      continue;
    }

    try {
      const action = removeEntryForClient(name, configPath, opts.dryRun);
      // A dry run never writes: a removal it WOULD perform reports as
      // `skipped`, mirroring configureMcpClients' "Would configure" rows
      // (which also keep the exit code at 0 — see clients.ts).
      if (opts.dryRun && action === 'removed') {
        results.push({
          target: configPath,
          action: 'skipped',
          detail: `Would disconnect ${name} (${opts.scope})`,
        });
        continue;
      }
      results.push({ target: configPath, action, detail: `${name} (${opts.scope})` });

      // Post-write verify for Claude Desktop: the app may have launched
      // between the running check above and the write. Same `Error:` marker
      // as the refusal (TRA-1645).
      if (name === 'claude-desktop' && !opts.dryRun && action === 'removed') {
        if (verifyTraceMcpEntryAbsent(configPath)) continue;
        results[results.length - 1] = {
          target: configPath,
          action: 'skipped',
          detail:
            'Error: Removal was overwritten by Claude.app. Quit Claude.app completely (Cmd+Q on macOS), then re-run `trace-mcp clients disconnect`.',
        };
      }
    } catch (err) {
      results.push({
        target: configPath,
        action: 'skipped',
        detail: `Error: ${(err as Error).message}`,
      });
    }
  }

  return results;
}

/** Dispatch to the per-format remover. `dryRun` only suppresses the write —
 *  presence detection still reads the file, so absence stays `already_absent`. */
function removeEntryForClient(
  name: DetectedMcpClient['name'],
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  switch (getMcpClientSpec(name)?.format ?? 'manual') {
    case 'codex-toml':
      return removeCodexTomlEntries(configPath, dryRun);
    case 'hermes-yaml':
      return removeHermesYamlEntries(configPath, dryRun);
    case 'goose-yaml':
      return removeGooseYamlEntries(configPath, dryRun);
    case 'amp-jsonc':
      return removeJsoncKeys(configPath, 'amp.mcpServers', dryRun);
    case 'zed-jsonc':
      return removeJsoncKeys(configPath, 'context_servers', dryRun);
    case 'opencode-json':
      // v1 `mcp.<name>` and v2 `mcp.servers.<name>` both live in this file.
      return removeOpenCodeJsonEntries(configPath, dryRun);
    case 'vibe-toml':
      return removeVibeTomlEntries(configPath, dryRun);
    case 'crush-json':
      return removeJsoncKeys(configPath, 'mcp', dryRun);
    case 'muse-json':
      return removeMuseJsonEntries(configPath, dryRun);
    case 'codewhale-json':
      return removeCodewhaleJsonEntries(configPath, dryRun);
    case 'autohand-json':
      return removeAutohandJsonEntries(configPath, dryRun);
    default:
      // Standard `mcpServers` JSON (claude-code, cursor, …) and Factory
      // Droid: removal doesn't care about the entry shape (`type: "stdio"`
      // or otherwise), only the keys.
      return removeJsoncKeys(configPath, 'mcpServers', dryRun);
  }
}

/**
 * Delete both server keys under one top-level object of a JSON/JSONC file,
 * preserving comments and formatting around untouched regions via
 * jsonc-parser modify()/applyEdits(). A missing file — or a file with
 * neither key — is `already_absent`.
 */
function removeJsoncKeys(
  configPath: string,
  topKey: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let content: string;
  try {
    content = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }

  const parsed = parseJsonc(content) as Record<string, unknown> | null;
  const top = parsed?.[topKey] as Record<string, unknown> | undefined;
  const present = [MCP_KEY, LEGACY_MCP_KEY].filter(
    (key) => top && typeof top === 'object' && key in top,
  );
  if (present.length === 0) return 'already_absent';
  if (dryRun) return 'removed';

  // modify() with value=undefined throws when the path doesn't exist — only
  // the keys proven present above are removed, one edit pass each on the
  // evolving text so offsets stay valid.
  let updated = content;
  for (const key of present) {
    const edits = modify(updated, [topKey, key], undefined, {
      formattingOptions: AMP_FORMATTING,
    });
    updated = applyEdits(updated, edits);
  }
  atomicWriteString(configPath, updated.endsWith('\n') ? updated : updated + '\n', {
    rejectSymlinks: true,
  });
  return 'removed';
}

/**
 * Delete both keys under `mcp_servers` in the Hermes YAML config, via the
 * Document API so comments and neighbouring keys survive. `hasIn` guards
 * `deleteIn`, which throws on a missing collection (see writeHermesYamlEntry).
 */
function removeHermesYamlEntries(
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let raw: string;
  try {
    raw = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }

  const doc = YAML.parseDocument(raw);
  if (doc.errors.length > 0) {
    throw new Error(`Hermes config.yaml has parse errors: ${doc.errors[0].message}`);
  }
  const present = [MCP_KEY, LEGACY_MCP_KEY].filter((key) => doc.hasIn(['mcp_servers', key]));
  if (present.length === 0) return 'already_absent';
  if (dryRun) return 'removed';

  for (const key of present) doc.deleteIn(['mcp_servers', key]);
  atomicWriteString(configPath, doc.toString({ lineWidth: 0 }), { rejectSymlinks: true });
  return 'removed';
}

/**
 * Drop both `[mcp_servers.<key>]` sections (each with its `.env` sub-table,
 * if any) from the Codex TOML config. Reuses stripCodexTomlSection — the same
 * narrowly-scoped line filter the writer uses, so removal deletes exactly the
 * shape the writer produces.
 */
function removeCodexTomlEntries(
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let existing: string;
  try {
    existing = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }

  const present =
    codexSectionHeaderPattern(MCP_KEY).test(existing) ||
    codexSectionHeaderPattern(LEGACY_MCP_KEY).test(existing);
  if (!present) return 'already_absent';
  if (dryRun) return 'removed';

  const stripped = stripCodexTomlSection(stripCodexTomlSection(existing, LEGACY_MCP_KEY), MCP_KEY);
  atomicWriteString(configPath, stripped, { rejectSymlinks: true });
  return 'removed';
}

/**
 * Verify that NEITHER server key survived on disk — the removal-side twin of
 * verifyTraceMcpEntry (Claude.app overwrite race, TRA-1645).
 */
function verifyTraceMcpEntryAbsent(configPath: string): boolean {
  try {
    const content = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    const servers = content?.mcpServers;
    if (!servers || typeof servers !== 'object') return true;
    return !(MCP_KEY in servers) && !(LEGACY_MCP_KEY in servers);
  } catch {
    return false;
  }
}

// ---------------------------------------------------------------------------
// JSON writers (Claude Code, Claw, Claude Desktop, Cursor, Windsurf, Continue, Junie)
// ---------------------------------------------------------------------------

/**
 * Verify that `mcpServers[MCP_KEY]` is present on disk. Used after writing
 * Claude Desktop's config to detect the Claude.app overwrite race.
 */
function verifyTraceMcpEntry(configPath: string): boolean {
  try {
    const content = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    return Boolean(content?.mcpServers?.[MCP_KEY]);
  } catch {
    return false;
  }
}

function entryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
      string,
      unknown
    > | null;
    const servers = content?.mcpServers as Record<string, unknown> | undefined;
    // A lingering legacy key must always force the write path (which deletes
    // it) — otherwise a config with both `trace` (already correct) and a
    // stale `trace-mcp` short-circuits to already_configured, and the client
    // keeps spawning two copies of the same server forever.
    if (servers && typeof servers === 'object' && LEGACY_MCP_KEY in servers) return false;
    const current = servers?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') return false;
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    // env is optional — compare only if either side has it
    if (expected.env || current.env) {
      if (JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})) return false;
    }
    // alwaysLoad must match — we never expect it set anymore (GH #354), so a
    // stale `true` left by an older `init` is flagged and refreshed away.
    if ((current.alwaysLoad ?? false) !== (expected.alwaysLoad ?? false)) return false;
    return true;
  } catch {
    return false;
  }
}

function writeJsonEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    try {
      const parsed = parseJsonc(raw);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        config = parsed as Record<string, unknown>;
        isNew = false;
      }
    } catch {
      /* malformed — overwrite */
    }
  }

  if (!config.mcpServers || typeof config.mcpServers !== 'object') {
    config.mcpServers = {};
  }
  const servers = config.mcpServers as Record<string, unknown>;
  delete servers[LEGACY_MCP_KEY];
  servers[MCP_KEY] = entry;

  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// YAML writer (Hermes Agent)
// ---------------------------------------------------------------------------

interface HermesYamlEntry extends McpServerEntry {
  timeout?: number;
  connect_timeout?: number;
}

/** Parse existing config.yaml (if any) and check whether our entry already
 *  matches. Uses a real YAML parse so comments and neighbouring keys are not
 *  mistaken for the trace-mcp block. */
function hermesEntryMatches(configPath: string, expected: HermesYamlEntry): boolean {
  try {
    const doc = YAML.parse(fs.readFileSync(configPath, 'utf-8')) as Record<string, unknown> | null;
    const servers = doc?.mcp_servers as Record<string, unknown> | undefined;
    // A lingering legacy key must force the write path (which deletes it) —
    // see entryMatches() above for why.
    if (servers && LEGACY_MCP_KEY in servers) return false;
    const current = servers?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current) return false;
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    return true;
  } catch {
    return false;
  }
}

/** Update or append the `mcp_servers.trace-mcp` block in `~/.hermes/config.yaml`.
 *  Preserves existing keys/comments by parsing → mutating via the Document API →
 *  serializing back, which keeps the surrounding document shape intact. */
function writeHermesYamlEntry(configPath: string, entry: HermesYamlEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let doc: YAML.Document;
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    isNew = false;
    doc = YAML.parseDocument(raw);
    if (doc.errors.length > 0) {
      // Can't trust an unparseable doc — start fresh to avoid destroying user data.
      throw new Error(`Hermes config.yaml has parse errors: ${doc.errors[0].message}`);
    }
  } else {
    doc = new YAML.Document({});
  }

  const value: Record<string, unknown> = {
    command: entry.command,
    args: entry.args,
    ...(entry.cwd ? { cwd: entry.cwd } : {}),
    // Hermes' own defaults are low — trace's first boot (indexing) can be slow.
    timeout: entry.timeout ?? 180,
    connect_timeout: entry.connect_timeout ?? 120,
  };

  // hasIn guards deleteIn: on a document with no `mcp_servers` collection yet
  // (fresh install), deleteIn throws instead of no-op'ing.
  if (doc.hasIn(['mcp_servers', LEGACY_MCP_KEY])) {
    doc.deleteIn(['mcp_servers', LEGACY_MCP_KEY]);
  }
  doc.setIn(['mcp_servers', MCP_KEY], value);
  atomicWriteString(configPath, doc.toString({ lineWidth: 0 }), { rejectSymlinks: true });
  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// AMP JSONC writer (top-level key is the literal `amp.mcpServers`)
// ---------------------------------------------------------------------------

const AMP_FORMATTING: FormattingOptions = { tabSize: 2, insertSpaces: true, eol: '\n' };

function ampEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const content = fs.readFileSync(configPath, 'utf-8');
    const parsed = parseJsonc(content) as Record<string, unknown> | null;
    const servers = parsed?.['amp.mcpServers'] as Record<string, unknown> | undefined;
    // A lingering legacy key must force the write path (which deletes it) —
    // see entryMatches() above for why.
    if (servers && LEGACY_MCP_KEY in servers) return false;
    const current = servers?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current) return false;
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    return true;
  } catch {
    return false;
  }
}

function writeAmpJsoncEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  const value: Record<string, unknown> = {
    command: entry.command,
    args: entry.args,
    ...(entry.cwd ? { cwd: entry.cwd } : {}),
    ...(entry.env ? { env: entry.env } : {}),
  };

  let isNew = true;
  let content = '{}';
  // Atomic read: avoids TOCTOU between existsSync and readFileSync.
  try {
    content = fs.readFileSync(configPath, 'utf-8') || '{}';
    isNew = false;
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code !== 'ENOENT') throw e;
  }

  // jsonc-parser preserves comments and formatting around untouched regions.
  // modify() with value=undefined throws if the path doesn't already exist —
  // only ask it to delete the legacy key when there's actually one there.
  const existingServers = (parseJsonc(content) as Record<string, unknown> | null)?.[
    'amp.mcpServers'
  ] as Record<string, unknown> | undefined;
  if (existingServers && LEGACY_MCP_KEY in existingServers) {
    const removeEdits = modify(content, ['amp.mcpServers', LEGACY_MCP_KEY], undefined, {
      formattingOptions: AMP_FORMATTING,
    });
    content = applyEdits(content, removeEdits);
  }
  const addEdits = modify(content, ['amp.mcpServers', MCP_KEY], value, {
    formattingOptions: AMP_FORMATTING,
  });
  const updated = applyEdits(content, addEdits);
  atomicWriteString(configPath, updated.endsWith('\n') ? updated : updated + '\n', {
    rejectSymlinks: true,
  });
  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// Factory Droid JSON writer (entries need `type: "stdio"`)
// ---------------------------------------------------------------------------

function factoryEntryMatches(
  configPath: string,
  expected: McpServerEntry & { type: 'stdio' },
): boolean {
  try {
    const content = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    const servers = content?.mcpServers;
    // A lingering legacy key must force the write path (which deletes it) —
    // see entryMatches() above for why.
    if (servers && typeof servers === 'object' && LEGACY_MCP_KEY in servers) return false;
    const current = servers?.[MCP_KEY];
    if (!current || typeof current !== 'object') return false;
    if (current.type !== expected.type) return false;
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    return true;
  } catch {
    return false;
  }
}

function writeFactoryJsonEntry(
  configPath: string,
  entry: McpServerEntry & { type: 'stdio' },
): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  // Atomic read: avoids TOCTOU between existsSync and readFileSync.
  try {
    config = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
    isNew = false;
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code !== 'ENOENT') {
      // malformed JSON — overwrite
    }
  }

  if (!config.mcpServers || typeof config.mcpServers !== 'object') {
    config.mcpServers = {};
  }
  const servers = config.mcpServers as Record<string, unknown>;
  delete servers[LEGACY_MCP_KEY];
  servers[MCP_KEY] = entry;
  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// Zed JSONC writer (`context_servers`, entries stamped `source: "custom"`)
// ---------------------------------------------------------------------------

function zedServersOf(configPath: string): Record<string, unknown> | undefined {
  const content = fs.readFileSync(configPath, 'utf-8');
  const parsed = parseJsonc(content) as Record<string, unknown> | null;
  return parsed?.context_servers as Record<string, unknown> | undefined;
}

function zedEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const servers = zedServersOf(configPath);
    // A lingering legacy key must force the write path (which deletes it) —
    // see entryMatches() above for why.
    if (servers && LEGACY_MCP_KEY in servers) return false;
    const current = servers?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') return false;
    // `source` is deliberately not compared: entries added through Zed's own
    // UI may not carry it, and that alone is not drift worth rewriting for.
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    if (expected.env || current.env) {
      if (JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})) return false;
    }
    if ((current.alwaysLoad ?? false) !== (expected.alwaysLoad ?? false)) return false;
    return true;
  } catch {
    return false;
  }
}

function pinpointZedEntryDrift(configPath: string, expected: McpServerEntry): string {
  try {
    const servers = zedServersOf(configPath);
    const current = servers?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') {
      return servers?.[LEGACY_MCP_KEY] ? 'legacy-key' : 'entry-missing';
    }
    // A correct new key with a lingering legacy key beside it still needs the
    // write path (which deletes the legacy key), not a field comparison.
    if (servers && typeof servers === 'object' && LEGACY_MCP_KEY in servers) return 'legacy-key';
    if (current.command !== expected.command) return 'command';
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return 'args';
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return 'cwd';
    if (
      (expected.env || current.env) &&
      JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})
    ) {
      return 'env';
    }
    if ((current.alwaysLoad ?? false) !== (expected.alwaysLoad ?? false)) return 'alwaysLoad';
    return 'fields';
  } catch {
    return 'parse-error';
  }
}

function writeZedJsoncEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  // Manual entries are stamped source:"custom" (the documented value for
  // hand-added servers; third-party guides call it required, official docs
  // show working entries without it). Written on every write, not only
  // create: once trace-mcp manages the entry it is manual by definition,
  // whatever the UI wrote before. The matcher deliberately ignores `source`,
  // so a UI-added entry without it still verifies as up_to_date.
  const value: Record<string, unknown> = {
    source: 'custom',
    command: entry.command,
    args: entry.args,
    ...(entry.cwd ? { cwd: entry.cwd } : {}),
    ...(entry.env ? { env: entry.env } : {}),
  };

  let isNew = true;
  let content = '{}';
  // Atomic read: avoids TOCTOU between existsSync and readFileSync.
  try {
    content = fs.readFileSync(configPath, 'utf-8') || '{}';
    isNew = false;
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code !== 'ENOENT') throw e;
  }

  // jsonc-parser preserves comments and formatting around untouched regions.
  // modify() with value=undefined throws if the path doesn't already exist —
  // only ask it to delete the legacy key when there's actually one there.
  const existingServers = (parseJsonc(content) as Record<string, unknown> | null)?.[
    'context_servers'
  ] as Record<string, unknown> | undefined;
  if (existingServers && LEGACY_MCP_KEY in existingServers) {
    const removeEdits = modify(content, ['context_servers', LEGACY_MCP_KEY], undefined, {
      formattingOptions: AMP_FORMATTING,
    });
    content = applyEdits(content, removeEdits);
  }
  const addEdits = modify(content, ['context_servers', MCP_KEY], value, {
    formattingOptions: AMP_FORMATTING,
  });
  const updated = applyEdits(content, addEdits);
  atomicWriteString(configPath, updated.endsWith('\n') ? updated : updated + '\n', {
    rejectSymlinks: true,
  });
  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// OpenCode JSON writer (top-level `mcp` key, `type: "local"`, `command: string[]`)
// ---------------------------------------------------------------------------

export interface OpenCodeMcpServerEntry {
  type: 'local';
  command: string[];
  enabled: boolean;
  cwd?: string;
  environment?: Record<string, string>;
}

function buildExpectedOpenCodeEntry(): OpenCodeMcpServerEntry {
  return {
    type: 'local',
    command: [getLauncherPath(), 'serve'],
    enabled: true,
  };
}

interface OpenCodeEntryLookup {
  current?: Record<string, unknown>;
  legacy: boolean;
  hasAny: boolean;
}

/** v2 moved servers under `mcp.servers`; v1 keeps them directly under `mcp`. */
function opencodeV2Servers(mcp: Record<string, unknown>): Record<string, unknown> | undefined {
  const servers = mcp.servers;
  if (!servers || typeof servers !== 'object' || Array.isArray(servers)) return undefined;
  return servers as Record<string, unknown>;
}

function lookupOpenCodeEntry(content: Record<string, unknown> | null): OpenCodeEntryLookup {
  const mcp = content?.mcp as Record<string, unknown> | undefined;
  if (!mcp || typeof mcp !== 'object') return { legacy: false, hasAny: false };
  const valid = (v: unknown): v is Record<string, unknown> => Boolean(v && typeof v === 'object');
  const servers = opencodeV2Servers(mcp);
  if (servers) {
    // v2 layout: only `mcp.servers.<key>` counts. A direct `mcp.<key>` is a
    // leftover v1 entry the writer removes, so it forces the write path
    // instead of letting the matcher short-circuit and leave it behind.
    const strayV1 = MCP_KEY in mcp || LEGACY_MCP_KEY in mcp;
    const legacy = strayV1 || LEGACY_MCP_KEY in servers;
    const current = valid(servers[MCP_KEY])
      ? (servers[MCP_KEY] as Record<string, unknown>)
      : undefined;
    return { current, legacy, hasAny: Boolean(current) || legacy };
  }
  const legacy = LEGACY_MCP_KEY in mcp;
  const current = valid(mcp[MCP_KEY]) ? (mcp[MCP_KEY] as Record<string, unknown>) : undefined;
  return { current, legacy, hasAny: Boolean(current) || legacy };
}

function opencodeEntryMatches(configPath: string, expected: OpenCodeMcpServerEntry): boolean {
  try {
    const raw = fs.readFileSync(configPath, 'utf-8');
    const content = parseJsonc(raw) as Record<string, unknown> | null;
    const { current, legacy } = lookupOpenCodeEntry(content);
    // A lingering legacy key must force the write path (which deletes it)
    if (legacy) return false;
    if (!current) return false;
    if (current.type !== expected.type) return false;
    if (JSON.stringify(current.command ?? []) !== JSON.stringify(expected.command)) return false;
    if ((current.enabled ?? true) !== expected.enabled) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    return true;
  } catch {
    return false;
  }
}

function writeOpenCodeJsonEntry(
  configPath: string,
  entry: OpenCodeMcpServerEntry,
): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    try {
      config = parseJsonc(raw) as Record<string, unknown>;
      isNew = false;
    } catch {
      /* malformed — overwrite */
    }
  }

  const existingMcp =
    config.mcp && typeof config.mcp === 'object' && !Array.isArray(config.mcp)
      ? (config.mcp as Record<string, unknown>)
      : null;
  const v2Servers = existingMcp ? opencodeV2Servers(existingMcp) : undefined;
  if (v2Servers) {
    // Existing OpenCode v2 layout: keep servers under mcp.servers and drop a
    // stray v1 entry so the app cannot see two trace servers at once.
    delete v2Servers[LEGACY_MCP_KEY];
    v2Servers[MCP_KEY] = entry;
    if (existingMcp) {
      delete existingMcp[LEGACY_MCP_KEY];
      delete existingMcp[MCP_KEY];
    }
  } else {
    if (!existingMcp) config.mcp = {};
    const mcp = config.mcp as Record<string, unknown>;
    delete mcp[LEGACY_MCP_KEY];
    mcp[MCP_KEY] = entry;
  }

  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

function pinpointOpenCodeEntryDrift(configPath: string, expected: OpenCodeMcpServerEntry): string {
  try {
    const raw = fs.readFileSync(configPath, 'utf-8');
    const content = parseJsonc(raw) as Record<string, unknown> | null;
    const { current, legacy, hasAny } = lookupOpenCodeEntry(content);
    if (!current) return hasAny ? 'legacy-key' : 'entry-missing';
    if (legacy) return 'legacy-key';
    if (current.type !== expected.type) return 'type';
    if (JSON.stringify(current.command ?? []) !== JSON.stringify(expected.command))
      return 'command';
    if ((current.enabled ?? true) !== expected.enabled) return 'enabled';
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return 'cwd';
    return 'fields';
  } catch {
    return 'parse-error';
  }
}

/**
 * Remove both server keys from either OpenCode schema shape, again in place:
 * v1 `mcp.<key>` and v2 `mcp.servers.<key>`.
 */
function removeOpenCodeJsonEntries(
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let content: string;
  try {
    content = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }

  const parsed = parseJsonc(content) as Record<string, unknown> | null;
  const mcp = parsed?.mcp as Record<string, unknown> | undefined;
  if (!mcp || typeof mcp !== 'object') return 'already_absent';
  const servers = opencodeV2Servers(mcp);

  const keyPaths: string[][] = [];
  for (const key of [MCP_KEY, LEGACY_MCP_KEY]) {
    if (key in mcp) keyPaths.push(['mcp', key]);
    if (servers && key in servers) keyPaths.push(['mcp', 'servers', key]);
  }
  if (keyPaths.length === 0) return 'already_absent';
  if (dryRun) return 'removed';

  let updated = content;
  for (const keyPath of keyPaths) {
    const edits = modify(updated, keyPath, undefined, { formattingOptions: AMP_FORMATTING });
    updated = applyEdits(updated, edits);
  }
  atomicWriteString(configPath, updated.endsWith('\n') ? updated : updated + '\n', {
    rejectSymlinks: true,
  });
  return 'removed';
}

// ---------------------------------------------------------------------------
// TOML writer (Codex)
// ---------------------------------------------------------------------------

/**
 * Matches a `[mcp_servers.<key>]` header, including its `.env` sub-table.
 * `m` so `^` anchors to line starts when tested against full file content,
 * not just the single already-isolated lines stripCodexTomlSection tests.
 */
export function codexSectionHeaderPattern(key: string): RegExp {
  return new RegExp(`^\\[mcp_servers\\s*\\.\\s*["']?${key}["']?(\\s*\\.[^\\]]*)?\\s*\\]`, 'm');
}

/**
 * Drop a `[mcp_servers.<key>]` section (and its `.env` sub-table, if any)
 * from raw TOML text. Codex config is append-only elsewhere in this file —
 * we never parse arbitrary TOML — so this is a narrowly-scoped line filter,
 * not a general TOML editor: it only recognizes section headers matching
 * `key` at the start of a line, which is exactly the shape writeCodexTomlEntry
 * itself always produces.
 */
export function stripCodexTomlSection(content: string, key: string): string {
  const header = codexSectionHeaderPattern(key);
  const out: string[] = [];
  let skipping = false;
  for (const line of content.split('\n')) {
    const trimmed = line.trim();
    if (header.test(trimmed)) {
      skipping = true;
      continue;
    }
    if (skipping && trimmed.startsWith('[')) skipping = false;
    if (!skipping) out.push(line);
  }
  return out.join('\n');
}

interface ParsedCodexEntry {
  command?: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
}

export function parseCodexTomlSection(content: string, key: string): ParsedCodexEntry | null {
  const header = codexSectionHeaderPattern(key);
  if (!header.test(content)) return null;

  const entry: ParsedCodexEntry = {};
  let currentSection: 'main' | 'env' | 'none' = 'none';

  for (const rawLine of content.split('\n')) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;

    if (line.startsWith('[')) {
      if (header.test(line)) {
        if (/\.env\s*\]/.test(line)) {
          currentSection = 'env';
        } else {
          currentSection = 'main';
        }
      } else {
        currentSection = 'none';
      }
      continue;
    }

    if (currentSection === 'main') {
      const mCmd = line.match(/^command\s*=\s*["']([^"']+)["']/);
      if (mCmd) {
        entry.command = mCmd[1];
        continue;
      }
      const mCwd = line.match(/^cwd\s*=\s*["']([^"']+)["']/);
      if (mCwd) {
        entry.cwd = mCwd[1];
        continue;
      }
      const mArgs = line.match(/^args\s*=\s*\[(.*)\]/);
      if (mArgs) {
        const rawItems = mArgs[1]
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
        entry.args = rawItems.map((s) => {
          if ((s.startsWith('"') && s.endsWith('"')) || (s.startsWith("'") && s.endsWith("'"))) {
            return s.slice(1, -1);
          }
          return s;
        });
        continue;
      }
    } else if (currentSection === 'env') {
      const mKv = line.match(/^([A-Za-z0-9_.-]+)\s*=\s*["']([^"']*)["']/);
      if (mKv) {
        if (!entry.env) entry.env = {};
        entry.env[mKv[1]] = mKv[2];
        continue;
      }
    }
  }

  return entry;
}

export function codexEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const content = fs.readFileSync(configPath, 'utf-8');
    // A lingering legacy key must force the write path (which deletes it)
    if (codexSectionHeaderPattern(LEGACY_MCP_KEY).test(content)) return false;
    const current = parseCodexTomlSection(content, MCP_KEY);
    if (!current || !current.command) return false;
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    if (expected.env || current.env) {
      if (JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})) return false;
    }
    return true;
  } catch {
    return false;
  }
}

export function pinpointCodexEntryDrift(
  configPath: string,
  expected: McpServerEntry,
): 'legacy-key' | 'entry-missing' | 'command' | 'args' | 'cwd' | 'env' | 'fields' | 'parse-error' {
  let content: string;
  try {
    content = fs.readFileSync(configPath, 'utf-8');
  } catch {
    return 'parse-error';
  }
  const current = parseCodexTomlSection(content, MCP_KEY);
  if (!current || !current.command) {
    return codexSectionHeaderPattern(LEGACY_MCP_KEY).test(content) ? 'legacy-key' : 'entry-missing';
  }
  // The new key can be entirely correct on its own while a legacy key still
  // lingers alongside it (a previous run failed partway, or a config was
  // hand-edited) — that's still the reason to re-run, not a field mismatch.
  if (codexSectionHeaderPattern(LEGACY_MCP_KEY).test(content)) return 'legacy-key';
  if (current.command !== expected.command) return 'command';
  if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return 'args';
  if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return 'cwd';
  if (
    (expected.env || current.env) &&
    JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})
  ) {
    return 'env';
  }
  return 'fields';
}

function writeCodexTomlEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  const argsToml = entry.args.map((a) => `"${a}"`).join(', ');
  const section = [
    '',
    `[mcp_servers.${MCP_KEY}]`,
    `command = "${entry.command}"`,
    `args = [${argsToml}]`,
  ];
  if (entry.cwd) {
    section.push(`cwd = "${entry.cwd}"`);
  }
  if (entry.env) {
    section.push(`[mcp_servers.${MCP_KEY}.env]`);
    for (const [k, v] of Object.entries(entry.env)) {
      section.push(`${k} = "${v}"`);
    }
  }
  const block = `${section.join('\n')}\n`;

  let isNew = true;
  const existing = readIfExists(configPath);
  if (existing !== null) {
    isNew = false;
    // Strip both keys, not just the legacy one — a file that already has a
    // [mcp_servers.trace] section (interrupted prior migration, hand edit)
    // would otherwise keep it untouched and get a second, duplicate header
    // appended below, which is invalid TOML.
    const withoutExisting = stripCodexTomlSection(
      stripCodexTomlSection(existing, LEGACY_MCP_KEY),
      MCP_KEY,
    ).trimEnd();
    atomicWriteString(
      configPath,
      withoutExisting.length > 0 ? `${withoutExisting}\n${block}` : block.trimStart(),
      { rejectSymlinks: true },
    );
  } else {
    atomicWriteString(configPath, block.trimStart(), { rejectSymlinks: true });
  }

  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// Muse Code JSON writer (standard mcpServers + required schema_version: 1)
// ---------------------------------------------------------------------------

function standardServerFieldsMatch(
  current: Record<string, unknown>,
  expected: McpServerEntry,
): boolean {
  if (current.command !== expected.command) return false;
  if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
  if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
  if (expected.env || current.env) {
    if (JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})) return false;
  }
  return true;
}

function museEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
      string,
      unknown
    > | null;
    if (!content || content.schema_version !== 1) return false;
    const servers = content.mcpServers as Record<string, unknown> | undefined;
    const legacyServers = content.mcp_servers as Record<string, unknown> | undefined;
    if (
      legacyServers &&
      typeof legacyServers === 'object' &&
      (MCP_KEY in legacyServers || LEGACY_MCP_KEY in legacyServers)
    ) {
      return false;
    }
    if (!servers || typeof servers !== 'object') return false;
    if (LEGACY_MCP_KEY in servers) return false;
    const current = servers[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') return false;
    return standardServerFieldsMatch(current, expected);
  } catch {
    return false;
  }
}

function writeMuseJsonEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    try {
      const parsed = parseJsonc(raw);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        config = parsed as Record<string, unknown>;
        isNew = false;
      }
    } catch {
      /* malformed — overwrite */
    }
  }
  if (isNew) {
    config = { schema_version: 1 };
  } else if (typeof config.schema_version !== 'number') {
    // Keep schema_version first when adding it to an existing settings file.
    config = { schema_version: 1, ...config };
  }
  if (
    !config.mcpServers ||
    typeof config.mcpServers !== 'object' ||
    Array.isArray(config.mcpServers)
  ) {
    config.mcpServers = {};
  }
  const servers = config.mcpServers as Record<string, unknown>;
  delete servers[LEGACY_MCP_KEY];
  servers[MCP_KEY] = entry;

  // Drop any trace entries under the legacy snake_case spelling so the app
  // cannot read a stale duplicate.
  const legacyServers = config.mcp_servers;
  if (legacyServers && typeof legacyServers === 'object' && !Array.isArray(legacyServers)) {
    const legacy = legacyServers as Record<string, unknown>;
    delete legacy[MCP_KEY];
    delete legacy[LEGACY_MCP_KEY];
  }

  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

function removeMuseJsonEntries(configPath: string, dryRun?: boolean): 'removed' | 'already_absent' {
  let raw: string;
  try {
    raw = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }
  const parsed = parseJsonc(raw) as Record<string, unknown> | null;
  if (!parsed || typeof parsed !== 'object') return 'already_absent';
  const keyPaths: string[][] = [];
  for (const topKey of ['mcpServers', 'mcp_servers']) {
    const container = parsed[topKey];
    if (container && typeof container === 'object' && !Array.isArray(container)) {
      for (const key of [MCP_KEY, LEGACY_MCP_KEY]) {
        if (key in (container as Record<string, unknown>)) keyPaths.push([topKey, key]);
      }
    }
  }
  if (keyPaths.length === 0) return 'already_absent';
  if (dryRun) return 'removed';

  let updated = raw;
  for (const keyPath of keyPaths) {
    const edits = modify(updated, keyPath, undefined, { formattingOptions: AMP_FORMATTING });
    updated = applyEdits(updated, edits);
  }
  atomicWriteString(configPath, updated.endsWith('\n') ? updated : updated + '\n', {
    rejectSymlinks: true,
  });
  return 'removed';
}

// ---------------------------------------------------------------------------
// Mistral Vibe TOML writer ([[mcp_servers]] array-of-tables)
// ---------------------------------------------------------------------------

/**
 * Decode a TOML string literal the writers emit — basic strings (`"..."`, as
 * produced by JSON.stringify) and literal strings (`'...'`). Windows paths are
 * escaped in basic strings (`C:\\Users\\...`) and must be decoded back to the
 * single-backslash path so status/health comparisons see the real path.
 * Returns null when the value is not a quoted string. A string with invalid
 * escapes falls back to its raw body so hand-edited/legacy files still read.
 */
export function parseTomlStringValue(raw: string): string | null {
  const value = raw.trim();
  if (value.startsWith("'")) {
    const end = value.indexOf("'", 1);
    return end === -1 ? null : value.slice(1, end);
  }
  if (!value.startsWith('"')) return null;
  let out = '';
  let valid = true;
  for (let i = 1; i < value.length; i++) {
    const ch = value[i]!;
    if (ch === '"') return valid ? out : value.slice(1, i);
    if (ch !== '\\') {
      out += ch;
      continue;
    }
    const esc = value[i + 1];
    if (esc === undefined) return null;
    let decoded: string | null = null;
    let extra = 1; // characters consumed after the backslash
    switch (esc) {
      case 'b':
        decoded = '\b';
        break;
      case 't':
        decoded = '\t';
        break;
      case 'n':
        decoded = '\n';
        break;
      case 'f':
        decoded = '\f';
        break;
      case 'r':
        decoded = '\r';
        break;
      case '"':
        decoded = '"';
        break;
      case '\\':
        decoded = '\\';
        break;
      case 'u':
      case 'U': {
        const len = esc === 'u' ? 4 : 8;
        const hex = value.slice(i + 2, i + 2 + len);
        if (hex.length === len && /^[0-9a-fA-F]+$/.test(hex)) {
          const cp = Number.parseInt(hex, 16);
          if (cp <= 0x10ffff) {
            decoded = String.fromCodePoint(cp);
            extra = 1 + len;
          }
        }
        break;
      }
      default:
        break;
    }
    if (decoded === null) {
      valid = false;
      out += '\\';
      continue;
    }
    out += decoded;
    i += extra;
  }
  return null;
}

interface VibeMcpBlock {
  name: string | null;
  transport?: string;
  command?: string;
  args?: string[];
  cwd?: string;
}

function vibeBlockString(line: string, key: string): string | undefined {
  const m = line.match(new RegExp(`^${key}\\s*=\\s*(.+)$`));
  if (!m) return undefined;
  return parseTomlStringValue(m[1]!) ?? undefined;
}

function parseVibeTomlBlocks(content: string): VibeMcpBlock[] {
  const blocks: VibeMcpBlock[] = [];
  let current: VibeMcpBlock | null = null;
  const pushCurrent = () => {
    if (current) {
      blocks.push(current);
      current = null;
    }
  };
  for (const rawLine of content.split('\n')) {
    const line = rawLine.trim();
    if (/^\[\[\s*mcp_servers\s*\]\]$/.test(line)) {
      pushCurrent();
      current = { name: null };
      continue;
    }
    if (line.startsWith('[')) {
      // Any other table header ends the current array element; the writer
      // never emits sub-tables under [[mcp_servers]].
      pushCurrent();
      continue;
    }
    if (!current || !line || line.startsWith('#')) continue;
    const name = vibeBlockString(line, 'name');
    if (name !== undefined) {
      current.name = name;
      continue;
    }
    const transport = vibeBlockString(line, 'transport');
    if (transport !== undefined) {
      current.transport = transport;
      continue;
    }
    const command = vibeBlockString(line, 'command');
    if (command !== undefined) {
      current.command = command;
      continue;
    }
    const cwd = vibeBlockString(line, 'cwd');
    if (cwd !== undefined) {
      current.cwd = cwd;
      continue;
    }
    const mArgs = line.match(/^args\s*=\s*\[(.*)\]/);
    if (mArgs) {
      current.args = mArgs[1]!
        .split(',')
        .map((item) => item.trim())
        .filter(Boolean)
        .map((item) => parseTomlStringValue(item) ?? item);
    }
  }
  pushCurrent();
  return blocks;
}

function stripVibeTomlBlocks(
  content: string,
  names: ReadonlyArray<string>,
): { content: string; removed: boolean } {
  const lines = content.split('\n');
  const out: string[] = [];
  let block: string[] | null = null;
  let removed = false;
  const flush = () => {
    if (!block) return;
    const nameLine = block.find((line) => /^\s*name\s*=/.test(line));
    const m = nameLine?.match(/name\s*=\s*["']([^"']*)["']/);
    if (m && names.includes(m[1])) {
      removed = true;
    } else {
      out.push(...block);
    }
    block = null;
  };
  for (const line of lines) {
    const trimmed = line.trim();
    if (/^\[\[\s*mcp_servers\s*\]\]$/.test(trimmed)) {
      flush();
      block = [line];
      continue;
    }
    if (trimmed.startsWith('[')) {
      flush();
      out.push(line);
      continue;
    }
    if (block) block.push(line);
    else out.push(line);
  }
  flush();
  return { content: out.join('\n'), removed };
}

function vibeEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const blocks = parseVibeTomlBlocks(fs.readFileSync(configPath, 'utf-8'));
    if (blocks.some((block) => block.name === LEGACY_MCP_KEY)) return false;
    const current = blocks.find((block) => block.name === MCP_KEY);
    if (!current) return false;
    if (current.transport !== 'stdio') return false;
    if (current.command !== expected.command) return false;
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return false;
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return false;
    return true;
  } catch {
    return false;
  }
}

function writeVibeTomlEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  const argsToml = entry.args.map((arg) => JSON.stringify(arg)).join(', ');
  const section = [
    '',
    '[[mcp_servers]]',
    `name = "${MCP_KEY}"`,
    'transport = "stdio"',
    `command = ${JSON.stringify(entry.command)}`,
    `args = [${argsToml}]`,
  ];
  if (entry.cwd) section.push(`cwd = ${JSON.stringify(entry.cwd)}`);
  const block = `${section.join('\n')}\n`;

  const existing = readIfExists(configPath);
  if (existing !== null) {
    const stripped = stripVibeTomlBlocks(existing, [MCP_KEY, LEGACY_MCP_KEY]).content.trimEnd();
    atomicWriteString(
      configPath,
      stripped.length > 0 ? `${stripped}\n${block}` : block.trimStart(),
      { rejectSymlinks: true },
    );
    return 'updated';
  }
  atomicWriteString(configPath, block.trimStart(), { rejectSymlinks: true });
  return 'created';
}

function removeVibeTomlEntries(configPath: string, dryRun?: boolean): 'removed' | 'already_absent' {
  let content: string;
  try {
    content = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }
  const { content: stripped, removed } = stripVibeTomlBlocks(content, [MCP_KEY, LEGACY_MCP_KEY]);
  if (!removed) return 'already_absent';
  if (dryRun) return 'removed';
  atomicWriteString(configPath, stripped, { rejectSymlinks: true });
  return 'removed';
}

// ---------------------------------------------------------------------------
// Goose YAML writer (`extensions:` map, not mcpServers)
// ---------------------------------------------------------------------------

interface GooseExtensionEntry {
  type: 'stdio';
  name: string;
  enabled: boolean;
  cmd: string;
  args: string[];
  timeout: number;
}

function buildExpectedGooseEntry(expected: McpServerEntry): GooseExtensionEntry {
  return {
    type: 'stdio',
    name: MCP_KEY,
    enabled: true,
    cmd: expected.command,
    args: expected.args,
    timeout: 300,
  };
}

function gooseEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const doc = YAML.parse(fs.readFileSync(configPath, 'utf-8')) as Record<string, unknown> | null;
    const extensions = doc?.extensions as Record<string, unknown> | undefined;
    if (extensions && typeof extensions === 'object' && LEGACY_MCP_KEY in extensions) return false;
    const current = extensions?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') return false;
    const exp = buildExpectedGooseEntry(expected);
    return (
      current.type === exp.type &&
      current.name === exp.name &&
      (current.enabled ?? true) === exp.enabled &&
      current.cmd === exp.cmd &&
      JSON.stringify(current.args ?? []) === JSON.stringify(exp.args) &&
      (current.timeout ?? exp.timeout) === exp.timeout
    );
  } catch {
    return false;
  }
}

function writeGooseYamlEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let doc: YAML.Document;
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    isNew = false;
    doc = YAML.parseDocument(raw);
    if (doc.errors.length > 0) {
      throw new Error(`Goose config.yaml has parse errors: ${doc.errors[0].message}`);
    }
  } else {
    doc = new YAML.Document({});
  }

  if (doc.hasIn(['extensions', LEGACY_MCP_KEY])) {
    doc.deleteIn(['extensions', LEGACY_MCP_KEY]);
  }
  doc.setIn(['extensions', MCP_KEY], buildExpectedGooseEntry(entry));
  atomicWriteString(configPath, doc.toString({ lineWidth: 0 }), { rejectSymlinks: true });
  return isNew ? 'created' : 'updated';
}

function removeGooseYamlEntries(
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let raw: string;
  try {
    raw = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }

  const doc = YAML.parseDocument(raw);
  if (doc.errors.length > 0) {
    throw new Error(`Goose config.yaml has parse errors: ${doc.errors[0].message}`);
  }
  const present = [MCP_KEY, LEGACY_MCP_KEY].filter((key) => doc.hasIn(['extensions', key]));
  if (present.length === 0) return 'already_absent';
  if (dryRun) return 'removed';

  for (const key of present) doc.deleteIn(['extensions', key]);
  atomicWriteString(configPath, doc.toString({ lineWidth: 0 }), { rejectSymlinks: true });
  return 'removed';
}

// ---------------------------------------------------------------------------
// Crush JSON writer (legacy crush.json top-level `mcp` map)
// ---------------------------------------------------------------------------

interface CrushMcpEntry {
  type: 'stdio';
  command: string;
  args: string[];
  cwd?: string;
}

function buildExpectedCrushEntry(expected: McpServerEntry): CrushMcpEntry {
  return {
    type: 'stdio',
    command: expected.command,
    args: expected.args,
    ...(expected.cwd ? { cwd: expected.cwd } : {}),
  };
}

function crushEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const parsed = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
      string,
      unknown
    > | null;
    const mcp = parsed?.mcp as Record<string, unknown> | undefined;
    if (!mcp || typeof mcp !== 'object') return false;
    if (LEGACY_MCP_KEY in mcp) return false;
    const current = mcp[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') return false;
    const exp = buildExpectedCrushEntry(expected);
    return (
      current.type === exp.type &&
      current.command === exp.command &&
      JSON.stringify(current.args ?? []) === JSON.stringify(exp.args) &&
      (current.cwd ?? undefined) === (exp.cwd ?? undefined)
    );
  } catch {
    return false;
  }
}

function writeCrushJsonEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    try {
      const parsed = parseJsonc(raw);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        config = parsed as Record<string, unknown>;
        isNew = false;
      }
    } catch {
      /* malformed — overwrite */
    }
  }

  if (!config.mcp || typeof config.mcp !== 'object' || Array.isArray(config.mcp)) {
    config.mcp = {};
  }
  const mcp = config.mcp as Record<string, unknown>;
  delete mcp[LEGACY_MCP_KEY];
  mcp[MCP_KEY] = buildExpectedCrushEntry(entry);

  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

// ---------------------------------------------------------------------------
// Codewhale JSON writer (`servers` or its `mcpServers` alias, exactly one)
// ---------------------------------------------------------------------------

type CodewhaleServerKey = 'servers' | 'mcpServers';

function codewhaleBucket(
  content: Record<string, unknown> | null,
  key: CodewhaleServerKey,
): Record<string, unknown> | null {
  const bucket = content?.[key];
  return bucket && typeof bucket === 'object' && !Array.isArray(bucket)
    ? (bucket as Record<string, unknown>)
    : null;
}

/** Pick the key the file already uses: one holding our entry first, then any
 *  existing server map, and `servers` (Codewhale's own writer default) for a
 *  fresh file. Never introduces the second key or a conflicting alias. */
function codewhaleWriteKey(content: Record<string, unknown>): CodewhaleServerKey {
  const keys: CodewhaleServerKey[] = ['servers', 'mcpServers'];
  for (const key of keys) {
    const bucket = codewhaleBucket(content, key);
    if (bucket && (MCP_KEY in bucket || LEGACY_MCP_KEY in bucket)) return key;
  }
  for (const key of keys) {
    if (codewhaleBucket(content, key)) return key;
  }
  return 'servers';
}

function codewhaleEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
      string,
      unknown
    > | null;
    if (!content || typeof content !== 'object' || Array.isArray(content)) return false;
    const carrying = (['servers', 'mcpServers'] as const).filter((key) => {
      const bucket = codewhaleBucket(content, key);
      return Boolean(bucket && (MCP_KEY in bucket || LEGACY_MCP_KEY in bucket));
    });
    // A correct entry in one bucket while the alias also carries our key is
    // still stale — Codewhale tolerates only one of the two keys in a file.
    if (carrying.length !== 1) return false;
    const bucket = codewhaleBucket(content, carrying[0])!;
    if (LEGACY_MCP_KEY in bucket) return false;
    const current = bucket[MCP_KEY];
    if (!current || typeof current !== 'object' || Array.isArray(current)) return false;
    return standardServerFieldsMatch(current as Record<string, unknown>, expected);
  } catch {
    return false;
  }
}

function writeCodewhaleJsonEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    try {
      const parsed = parseJsonc(raw);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        config = parsed as Record<string, unknown>;
        isNew = false;
      }
    } catch {
      /* malformed — overwrite */
    }
  }

  const key = codewhaleWriteKey(config);
  const servers = codewhaleBucket(config, key) ?? {};
  config[key] = servers;
  delete servers[LEGACY_MCP_KEY];
  servers[MCP_KEY] = entry;

  // Keep the file to one server key: drop our own entries from the alias if a
  // hand-edited file ended up with both. Unrelated servers are left in place.
  const alias = key === 'servers' ? 'mcpServers' : 'servers';
  const other = codewhaleBucket(config, alias);
  if (other) {
    delete other[MCP_KEY];
    delete other[LEGACY_MCP_KEY];
  }

  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

function removeCodewhaleJsonEntries(
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let raw: string;
  try {
    raw = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }
  const parsed = parseJsonc(raw) as Record<string, unknown> | null;
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return 'already_absent';
  const keyPaths: string[][] = [];
  for (const topKey of ['servers', 'mcpServers']) {
    const bucket = codewhaleBucket(parsed, topKey as CodewhaleServerKey);
    if (!bucket) continue;
    for (const key of [MCP_KEY, LEGACY_MCP_KEY]) {
      if (key in bucket) keyPaths.push([topKey, key]);
    }
  }
  if (keyPaths.length === 0) return 'already_absent';
  if (dryRun) return 'removed';

  let updated = raw;
  for (const keyPath of keyPaths) {
    const edits = modify(updated, keyPath, undefined, { formattingOptions: AMP_FORMATTING });
    updated = applyEdits(updated, edits);
  }
  atomicWriteString(configPath, updated.endsWith('\n') ? updated : updated + '\n', {
    rejectSymlinks: true,
  });
  return 'removed';
}

// ---------------------------------------------------------------------------
// Autohand Code JSON writer (`mcp.servers` array keyed by `name`)
// ---------------------------------------------------------------------------

interface AutohandServerEntry {
  name: string;
  transport: 'stdio';
  command: string;
  args: string[];
}

function autohandServersOf(content: Record<string, unknown> | null | undefined): unknown[] | null {
  const mcp = content?.mcp;
  if (!mcp || typeof mcp !== 'object' || Array.isArray(mcp)) return null;
  const servers = (mcp as Record<string, unknown>).servers;
  return Array.isArray(servers) ? servers : null;
}

function autohandServerName(entry: unknown): string | null {
  if (!entry || typeof entry !== 'object' || Array.isArray(entry)) return null;
  const name = (entry as Record<string, unknown>).name;
  return typeof name === 'string' ? name : null;
}

function buildAutohandEntry(expected: McpServerEntry): AutohandServerEntry {
  return {
    name: MCP_KEY,
    transport: 'stdio',
    command: expected.command,
    args: expected.args,
  };
}

function autohandEntryMatches(configPath: string, expected: McpServerEntry): boolean {
  try {
    const content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
      string,
      unknown
    > | null;
    const servers = autohandServersOf(content);
    if (!servers) return false;
    if (servers.some((entry) => autohandServerName(entry) === LEGACY_MCP_KEY)) return false;
    const traces = servers.filter((entry) => autohandServerName(entry) === MCP_KEY);
    if (traces.length !== 1) return false;
    const current = traces[0] as Record<string, unknown>;
    if (current.transport !== 'stdio') return false;
    if (current.command !== expected.command) return false;
    return JSON.stringify(current.args ?? []) === JSON.stringify(expected.args);
  } catch {
    return false;
  }
}

function writeAutohandJsonEntry(configPath: string, entry: McpServerEntry): 'created' | 'updated' {
  const dir = path.dirname(configPath);
  if (!fs.existsSync(dir)) fs.mkdirSync(dir, { recursive: true });

  let config: Record<string, unknown> = {};
  let isNew = true;
  const raw = readIfExists(configPath);
  if (raw !== null) {
    try {
      const parsed = parseJsonc(raw);
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        config = parsed as Record<string, unknown>;
        isNew = false;
      }
    } catch {
      /* malformed — overwrite */
    }
  }

  if (!config.mcp || typeof config.mcp !== 'object' || Array.isArray(config.mcp)) {
    config.mcp = {};
  }
  const mcp = config.mcp as Record<string, unknown>;
  const existing = Array.isArray(mcp.servers) ? (mcp.servers as unknown[]) : [];
  const kept = existing.filter((entry) => {
    const name = autohandServerName(entry);
    return name !== MCP_KEY && name !== LEGACY_MCP_KEY;
  });
  kept.push(buildAutohandEntry(entry));
  mcp.servers = kept;

  atomicWriteJson(configPath, config);
  return isNew ? 'created' : 'updated';
}

function removeAutohandJsonEntries(
  configPath: string,
  dryRun?: boolean,
): 'removed' | 'already_absent' {
  let raw: string;
  try {
    raw = fs.readFileSync(configPath, 'utf-8');
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code === 'ENOENT') return 'already_absent';
    throw e;
  }
  const parsed = parseJsonc(raw) as Record<string, unknown> | null;
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return 'already_absent';
  const servers = autohandServersOf(parsed);
  if (!servers) return 'already_absent';
  const kept = servers.filter((entry) => {
    const name = autohandServerName(entry);
    return name !== MCP_KEY && name !== LEGACY_MCP_KEY;
  });
  if (kept.length === servers.length) return 'already_absent';
  if (dryRun) return 'removed';

  (parsed.mcp as Record<string, unknown>).servers = kept;
  atomicWriteJson(configPath, parsed);
  return 'removed';
}

// ---------------------------------------------------------------------------
// Config path resolution
// ---------------------------------------------------------------------------

/** Get config file path for a client, given scope. */
// ---------------------------------------------------------------------------
// Status detection — used by `trace-mcp clients status` and the desktop app's
// MCP Clients screen. Tells you, for each client we know how to configure,
// whether the config file currently on disk has a trace-mcp entry that
// matches what `trace-mcp init` would write right now. The desktop app uses
// this to swap "Install" → "Update" when a field we manage has drifted —
// including a stale `alwaysLoad: true` left by a pre-#354 `init` run, which
// we now want stripped rather than reapplied.
// ---------------------------------------------------------------------------

/**
 * What the user must do after an entry is written before the client picks it
 * up (TRA-1647) — the "everywhere" half of the TRA-1645 follow-up. This is the
 * *pickup* side, not the *clobber* side: no client below rewrites its config
 * in the background (only Claude Desktop does, guarded by
 * `isClaudeDesktopRunning`), they just read it at different moments.
 *
 * Verified 2026-09-18 against docs and code; each entry carries its source.
 * Where nothing conclusive exists the value is the conservative one — a
 * needless reload is an annoyance, a missing hint reads as "Update did
 * nothing". Never add a running-guard off this table: only a proven
 * background rewrite earns one, and only `claude-desktop` has it.
 */
export const MCP_CLIENT_PICKUP: Record<McpClientName, McpClientPickup | null> =
  REGISTRY_MCP_CLIENT_PICKUP;

/**
 * Per-client config status:
 * - `missing`      — config file or trace-mcp entry not present.
 * - `up_to_date`   — entry on disk equals what we'd write now.
 * - `stale`        — entry exists but a field we manage drifts (command path,
 *                    args, cwd, env, alwaysLoad). UI should show "Update".
 * - `unmanageable` — client doesn't expose a writable file (Warp,
 *                    JetBrains AI Assistant — IDE/cloud-managed config).
 * - `unknown`      — reserved: config exists but its format can't be compared
 *                    safely. No current client reports it — every writable
 *                    format (JSON, JSONC, TOML, YAML) has a field-level matcher.
 */
export type ClientConfigStatus = 'missing' | 'up_to_date' | 'stale' | 'unmanageable' | 'unknown';

/**
 * Enforcement level a Claude-family config is on, as `init` installs it:
 * - `base`     — CLAUDE.md only, no hooks.
 * - `standard` — CLAUDE.md + hooks.
 * - `max`      — CLAUDE.md + hooks + tweakcc system prompts.
 */
export type EnforcementLevel = 'base' | 'standard' | 'max';

export type ClientHookState = 'active' | 'missing' | 'na';

export interface McpClientStatus {
  client: DetectedMcpClient['name'];
  configPath: string | null;
  status: ClientConfigStatus;
  /** Short machine-friendly reason when `status === 'stale'` (e.g. "alwaysLoad"). */
  staleReason?: string;
  /**
   * PreToolUse redirect (guard hook) state for this client.
   * `active` — the guard hook is wired into the client's global settings;
   * `missing` — Claude-family client without it (the value loop is open);
   * `na` — clients that don't run hooks. TRA-1698: `clients status` used to
   * report only the MCP entry, so "Connected" in the app meant "entry present"
   * while agents kept reading files directly.
   */
  hook: ClientHookState;
  /**
   * What the user must do after a write before this client picks it up —
   * `MCP_CLIENT_PICKUP[name]`, fanned out here so `clients status --json`
   * carries it to the desktop app. A code, never a sentence: the renderer
   * owns the wording (DESIGN.md §5).
   */
  pickup: McpClientPickup | null;
  /**
   * Enforcement level the config on disk is currently on, so "Update" can
   * refresh a client without re-asking a setup question the user already
   * answered. `null` whenever the notion doesn't apply or can't be read: a
   * non-Claude client (no hooks/tweakcc to grade), or nothing configured yet
   * (`missing` / `unmanageable`) — where picking a level is a real choice.
   */
  level: EnforcementLevel | null;
  /**
   * Whether `configPath` exists on disk. `missing` covers two facts that look
   * identical to a caller and are not the same thing: the client keeps a config
   * here and simply has no trace-mcp entry in it (an opportunity — one click
   * away), or there is no config at all, which usually means the client is not
   * installed on this machine (noise). Reporting both as a bare "Connect" row
   * is what TRA-479 found on the app's Clients screen.
   */
  configExists: boolean;
}

/**
 * Where each Claude-family client keeps the settings.json that hooks are wired
 * into. Other clients don't run hooks, so they have no level. Also the file
 * `configureMcpClients` migrates the legacy tool-name prefix in (TRA-650) —
 * exported so `clients update` targets exactly the same set without a second,
 * possibly-drifting list.
 */
export const CLAUDE_FAMILY_CONFIG_DIR: Partial<Record<DictClientName, string>> =
  REGISTRY_CLAUDE_FAMILY_CONFIG_DIR;

type DictClientName = DetectedMcpClient['name'];

/** PreToolUse redirect state: only the Claude family runs hooks (TRA-1698). */
function detectHookState(name: DetectedMcpClient['name']): ClientHookState {
  const configDir = CLAUDE_FAMILY_CONFIG_DIR[name];
  if (!configDir) return 'na';
  try {
    return isGuardHookInstalled(configDir) ? 'active' : 'missing';
  } catch {
    return 'missing';
  }
}

/** Read back the level from the artifacts each level installs. */
function detectEnforcementLevel(name: DetectedMcpClient['name']): EnforcementLevel | null {
  const configDir = CLAUDE_FAMILY_CONFIG_DIR[name];
  if (!configDir) return null;
  if (!isGuardHookInstalled(configDir)) return 'base';
  return hasTweakccPrompts() ? 'max' : 'standard';
}

/** Every client we know how to surface in `clients status`. */
export const ALL_MCP_CLIENT_NAMES: ReadonlyArray<DetectedMcpClient['name']> =
  REGISTRY_ALL_MCP_CLIENT_NAMES;

/**
 * Clients whose config file is user-level no matter which scope was asked
 * for — `getConfigPath` ignores `projectRoot` for these, so a project-scoped
 * run would otherwise pin one project's path into a shared global file.
 */
const ALWAYS_GLOBAL_CLIENTS = REGISTRY_ALWAYS_GLOBAL_CLIENTS;

/**
 * Build the entry we'd write for `name` right now. Single source of truth
 * shared by configureMcpClients() and getMcpClientStatuses() so drift
 * detection can never disagree with what init actually writes.
 *
 * A global registration deliberately carries NO `cwd` (TRA-501). `cwd` is the
 * working directory the client spawns `trace-mcp serve` in, and `serve` takes
 * whatever it is handed — so pinning it to `findProjectRoot(process.cwd())`
 * made the "correct" contents of a user-level entry depend on the directory
 * the CLI happened to run in: `clients status` reported `drift: cwd` from any
 * other directory, and a repair driven by the desktop app (which shells out
 * from the Electron bundle) wrote the app's own package directory into every
 * client. Without it the client's own working directory wins, which for an
 * editor is the project the user actually has open.
 */
function buildExpectedEntry(
  name: DetectedMcpClient['name'],
  projectRoot: string,
  scope: McpScope,
): McpServerEntry & { type?: 'stdio' } {
  const spec = getMcpClientSpec(name);
  const base: McpServerEntry = { ...buildMcpEntry(), args: ['serve'] };
  const effectiveScope: McpScope = ALWAYS_GLOBAL_CLIENTS.has(name) ? 'global' : scope;
  // Project configs that already sit at the project root (or whose client
  // picks the workspace up from there) need no cwd; the registry marks them
  // noCwd so this cannot drift per client.
  if (effectiveScope === 'project' && !spec?.noCwd) {
    base.cwd = projectRoot;
  }
  // alwaysLoad is intentionally never set here — see McpServerEntry.alwaysLoad.
  if (spec?.format === 'factory-json') {
    return { type: 'stdio', ...base };
  }
  return base;
}

/**
 * Decide whether the on-disk entry for one client matches what we'd write.
 * Format-driven: a new client that shares an existing format (e.g. Grok with
 * Codex's TOML, MiMo with OpenCode's JSONC, Qwen with plain mcpServers JSON)
 * inherits the same matcher without a new switch arm.
 */
function detectClientStatus(
  name: DetectedMcpClient['name'],
  projectRoot: string,
  scope: McpScope,
): Omit<McpClientStatus, 'level' | 'configExists' | 'pickup' | 'hook'> {
  const spec = getMcpClientSpec(name);
  if (name === 'jetbrains-ai' || name === 'warp') {
    return { client: name, configPath: null, status: 'unmanageable' };
  }
  if (name === 'orchestrator') {
    return detectOrchestratorStatus();
  }
  const format = spec?.format ?? 'manual';
  if (format === 'manual') {
    return { client: name, configPath: null, status: 'unmanageable' };
  }
  const configPath = getConfigPath(name, projectRoot, scope);
  if (!configPath) {
    return { client: name, configPath: null, status: 'unmanageable' };
  }
  if (!fs.existsSync(configPath)) {
    return { client: name, configPath, status: 'missing' };
  }
  const expected = buildExpectedEntry(name, projectRoot, scope);

  switch (format) {
    case 'hermes-yaml': {
      const hermesEntry = expected as HermesYamlEntry;
      const present = (() => {
        try {
          const text = fs.readFileSync(configPath, 'utf-8');
          // Legacy-only counts as present (falls through to 'stale' below, not
          // 'missing') so `init` re-running migrates it rather than "installing".
          return /(^|\n)\s*(trace|trace-mcp)\s*:/.test(text);
        } catch {
          return false;
        }
      })();
      if (!present) return { client: name, configPath, status: 'missing' };
      return hermesEntryMatches(configPath, hermesEntry)
        ? { client: name, configPath, status: 'up_to_date' }
        : { client: name, configPath, status: 'stale', staleReason: 'fields' };
    }
    case 'goose-yaml': {
      let extensions: Record<string, unknown> | undefined;
      try {
        const doc = YAML.parse(fs.readFileSync(configPath, 'utf-8')) as Record<
          string,
          unknown
        > | null;
        extensions = doc?.extensions as Record<string, unknown> | undefined;
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
      const present = Boolean(
        extensions &&
          typeof extensions === 'object' &&
          (MCP_KEY in extensions || LEGACY_MCP_KEY in extensions),
      );
      if (!present) return { client: name, configPath, status: 'missing' };
      if (gooseEntryMatches(configPath, expected)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      const reason = extensions && LEGACY_MCP_KEY in extensions ? 'legacy-key' : 'fields';
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
    case 'vibe-toml': {
      let blocks: VibeMcpBlock[];
      try {
        blocks = parseVibeTomlBlocks(fs.readFileSync(configPath, 'utf-8'));
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
      const hasTrace = blocks.some((block) => block.name === MCP_KEY);
      const hasLegacy = blocks.some((block) => block.name === LEGACY_MCP_KEY);
      if (!hasTrace && !hasLegacy) return { client: name, configPath, status: 'missing' };
      if (hasLegacy) {
        return { client: name, configPath, status: 'stale', staleReason: 'legacy-key' };
      }
      if (vibeEntryMatches(configPath, expected)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      return { client: name, configPath, status: 'stale', staleReason: 'fields' };
    }
    case 'crush-json': {
      let mcp: Record<string, unknown> | undefined;
      try {
        const parsed = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
          string,
          unknown
        > | null;
        mcp = parsed?.mcp as Record<string, unknown> | undefined;
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
      const present = Boolean(
        mcp && typeof mcp === 'object' && (MCP_KEY in mcp || LEGACY_MCP_KEY in mcp),
      );
      if (!present) return { client: name, configPath, status: 'missing' };
      if (crushEntryMatches(configPath, expected)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      const reason = mcp && LEGACY_MCP_KEY in mcp ? 'legacy-key' : 'fields';
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
    case 'codewhale-json': {
      let content: Record<string, unknown> | null;
      try {
        content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
          string,
          unknown
        > | null;
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
      const buckets = (['servers', 'mcpServers'] as const)
        .map((key) => codewhaleBucket(content, key))
        .filter((bucket): bucket is Record<string, unknown> => bucket !== null);
      const present = buckets.some((bucket) => MCP_KEY in bucket || LEGACY_MCP_KEY in bucket);
      if (!present) return { client: name, configPath, status: 'missing' };
      if (codewhaleEntryMatches(configPath, expected as McpServerEntry)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      const reason = buckets.some((bucket) => LEGACY_MCP_KEY in bucket) ? 'legacy-key' : 'fields';
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
    case 'autohand-json': {
      let content: Record<string, unknown> | null;
      try {
        content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
          string,
          unknown
        > | null;
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
      const servers = autohandServersOf(content);
      const names = servers ? servers.map((entry) => autohandServerName(entry)) : [];
      if (!names.includes(MCP_KEY) && !names.includes(LEGACY_MCP_KEY)) {
        return { client: name, configPath, status: 'missing' };
      }
      if (autohandEntryMatches(configPath, expected as McpServerEntry)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      const reason = names.includes(LEGACY_MCP_KEY) ? 'legacy-key' : 'fields';
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
    case 'muse-json': {
      let content: Record<string, unknown> | null;
      try {
        content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
          string,
          unknown
        > | null;
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
      const hasTraceKey = (value: unknown): boolean =>
        Boolean(
          value &&
            typeof value === 'object' &&
            !Array.isArray(value) &&
            (MCP_KEY in (value as Record<string, unknown>) ||
              LEGACY_MCP_KEY in (value as Record<string, unknown>)),
        );
      const present = hasTraceKey(content?.mcpServers) || hasTraceKey(content?.mcp_servers);
      if (!present) return { client: name, configPath, status: 'missing' };
      return museEntryMatches(configPath, expected)
        ? { client: name, configPath, status: 'up_to_date' }
        : { client: name, configPath, status: 'stale', staleReason: 'fields' };
    }
    case 'amp-jsonc': {
      const present = (() => {
        try {
          const text = fs.readFileSync(configPath, 'utf-8');
          return /["'](trace|trace-mcp)["']\s*:/.test(text);
        } catch {
          return false;
        }
      })();
      if (!present) return { client: name, configPath, status: 'missing' };
      return ampEntryMatches(configPath, expected as McpServerEntry)
        ? { client: name, configPath, status: 'up_to_date' }
        : { client: name, configPath, status: 'stale', staleReason: 'fields' };
    }
    case 'factory-json': {
      const factoryEntry = expected as McpServerEntry & { type: 'stdio' };
      const present = (() => {
        try {
          const content = JSON.parse(fs.readFileSync(configPath, 'utf-8'));
          const servers = content?.mcpServers as Record<string, unknown> | undefined;
          return Boolean(servers?.[MCP_KEY] ?? servers?.[LEGACY_MCP_KEY]);
        } catch {
          return false;
        }
      })();
      if (!present) return { client: name, configPath, status: 'missing' };
      return factoryEntryMatches(configPath, factoryEntry)
        ? { client: name, configPath, status: 'up_to_date' }
        : { client: name, configPath, status: 'stale', staleReason: 'fields' };
    }
    case 'zed-jsonc': {
      const present = (() => {
        try {
          const parsed = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
            string,
            unknown
          > | null;
          const servers = parsed?.context_servers as Record<string, unknown> | undefined;
          return Boolean(servers?.[MCP_KEY] ?? servers?.[LEGACY_MCP_KEY]);
        } catch {
          return false;
        }
      })();
      if (!present) return { client: name, configPath, status: 'missing' };
      if (zedEntryMatches(configPath, expected as McpServerEntry)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      const reason = pinpointZedEntryDrift(configPath, expected as McpServerEntry);
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
    case 'codex-toml': {
      try {
        const content = fs.readFileSync(configPath, 'utf-8');
        const present =
          codexSectionHeaderPattern(MCP_KEY).test(content) ||
          codexSectionHeaderPattern(LEGACY_MCP_KEY).test(content);
        if (!present) return { client: name, configPath, status: 'missing' };
        if (codexEntryMatches(configPath, expected as McpServerEntry)) {
          return { client: name, configPath, status: 'up_to_date' };
        }
        const reason = pinpointCodexEntryDrift(configPath, expected as McpServerEntry);
        return { client: name, configPath, status: 'stale', staleReason: reason };
      } catch {
        return { client: name, configPath, status: 'missing' };
      }
    }
    case 'opencode-json': {
      const openCodeExpected = buildExpectedOpenCodeEntry();
      const present = (() => {
        try {
          const raw = fs.readFileSync(configPath, 'utf-8');
          const content = parseJsonc(raw) as Record<string, unknown> | null;
          return lookupOpenCodeEntry(content).hasAny;
        } catch {
          return false;
        }
      })();
      if (!present) return { client: name, configPath, status: 'missing' };
      if (opencodeEntryMatches(configPath, openCodeExpected)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      const reason = pinpointOpenCodeEntryDrift(configPath, openCodeExpected);
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
    default: {
      // Standard mcpServers JSON: Claude family, Cursor, Windsurf, Continue,
      // Junie, Qwen Code, Copilot CLI, Kiro, Auggie, Devin, OMP, Pi, Command
      // Code, Roo Code, Amazon Q, Cline, KiloCode, Antigravity, MiniMax Code,
      // Kimi, Trae.
      const present = (() => {
        try {
          const content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
            string,
            unknown
          > | null;
          const servers = content?.mcpServers as Record<string, unknown> | undefined;
          return Boolean(servers?.[MCP_KEY] ?? servers?.[LEGACY_MCP_KEY]);
        } catch {
          return false;
        }
      })();
      if (!present) return { client: name, configPath, status: 'missing' };
      if (entryMatches(configPath, expected as McpServerEntry)) {
        return { client: name, configPath, status: 'up_to_date' };
      }
      // Pinpoint the field that diverged so the UI can be specific.
      const reason = pinpointEntryDrift(configPath, expected as McpServerEntry);
      return { client: name, configPath, status: 'stale', staleReason: reason };
    }
  }
}

/**
 * Orchestrator status reads the daemon's connector list through the `ao`
 * CLI. The connector config is daemon-owned, so "configured" means a `trace`
 * connector whose command/args match the launcher shim; a lingering legacy
 * `trace-mcp` connector reports `stale` / `legacy-key` like the JSON clients.
 */
function detectOrchestratorStatus(): Omit<
  McpClientStatus,
  'level' | 'configExists' | 'pickup' | 'hook'
> {
  const aoCli = resolveOrchestratorCli(getHome());
  const configPath = aoCli ?? defaultOrchestratorCliPath(getHome());
  if (!aoCli) return { client: 'orchestrator', configPath, status: 'missing' };
  const listing = listOrchestratorConnectors(aoCli);
  if (!listing.ok) return { client: 'orchestrator', configPath, status: 'missing' };
  const trace = listing.connectors.find((c) => c.key === MCP_KEY);
  const legacy = listing.connectors.find((c) => c.key === LEGACY_MCP_KEY);
  if (!trace && !legacy) return { client: 'orchestrator', configPath, status: 'missing' };
  if (legacy) {
    return { client: 'orchestrator', configPath, status: 'stale', staleReason: 'legacy-key' };
  }
  const launcher = buildMcpEntry().command;
  if (trace && orchestratorConnectorMatches(trace, launcher, ['serve'])) {
    return { client: 'orchestrator', configPath, status: 'up_to_date' };
  }
  return {
    client: 'orchestrator',
    configPath,
    status: 'stale',
    staleReason: trace
      ? pinpointOrchestratorConnectorDrift(trace, launcher, ['serve'])
      : 'entry-missing',
  };
}

function pinpointEntryDrift(configPath: string, expected: McpServerEntry): string {
  try {
    const content = parseJsonc(fs.readFileSync(configPath, 'utf-8')) as Record<
      string,
      unknown
    > | null;
    const servers = content?.mcpServers as Record<string, unknown> | undefined;
    const current = servers?.[MCP_KEY] as Record<string, unknown> | undefined;
    if (!current || typeof current !== 'object') {
      return servers?.[LEGACY_MCP_KEY] ? 'legacy-key' : 'entry-missing';
    }
    // The new key can be entirely correct on its own while a legacy key still
    // lingers alongside it (a previous run failed partway, or a config was
    // hand-edited) — that's still the reason to re-run, not a field mismatch.
    if (servers && typeof servers === 'object' && LEGACY_MCP_KEY in servers) return 'legacy-key';
    if (current.command !== expected.command) return 'command';
    if (JSON.stringify(current.args ?? []) !== JSON.stringify(expected.args)) return 'args';
    if ((current.cwd ?? undefined) !== (expected.cwd ?? undefined)) return 'cwd';
    if (
      (expected.env || current.env) &&
      JSON.stringify(current.env ?? {}) !== JSON.stringify(expected.env ?? {})
    ) {
      return 'env';
    }
    if ((current.alwaysLoad ?? false) !== (expected.alwaysLoad ?? false)) return 'alwaysLoad';
    return 'fields';
  } catch {
    return 'parse-error';
  }
}

/**
 * Generic per-client status report. Pass `clientNames` to limit the scan,
 * otherwise checks every client we know how to configure. Stable order
 * matches `ALL_MCP_CLIENT_NAMES` so the desktop app can render rows
 * deterministically.
 */
export function getMcpClientStatuses(
  projectRoot: string,
  scope: McpScope,
  clientNames?: DetectedMcpClient['name'][],
): McpClientStatus[] {
  const targets = clientNames ?? ALL_MCP_CLIENT_NAMES;
  return targets.map((name) => {
    const status = detectClientStatus(name, projectRoot, scope);
    // Nothing on disk yet means the level is still an open choice, not a fact
    // to report — only a configured client has one.
    const configured = status.status !== 'missing' && status.status !== 'unmanageable';
    return {
      ...status,
      pickup: MCP_CLIENT_PICKUP[name] ?? null,
      hook: detectHookState(name),
      level: configured ? detectEnforcementLevel(name) : null,
      configExists: status.configPath ? fs.existsSync(status.configPath) : false,
    };
  });
}

/**
 * Project-level prompt/hook state for the Clients screen (TRA-1933 Phase B).
 *
 * Read-only by construction: it never writes, only reports what
 * `detectProject` (CLAUDE.md trace block) and the TRA-650 migration path
 * (`<project>/.claude/settings.local.json` (or `.claw/…`) hook wiring) already know,
 * plus the tweakcc prompt presence `init` grades levels on. The desktop app
 * surfaces this next to the per-file client rows; every fix routes through
 * the existing actions (re-run `init`, one-click redirect), so no new
 * writers are introduced here.
 */
export interface ProjectPromptsStatus {
  projectRoot: string;
  claudeMdExists: boolean;
  claudeMdHasTraceBlock: boolean;
  agentsMdExists: boolean;
  agentsMdHasTraceBlock: boolean;
  /**
   * Guard hook in project scope: `active` when a project-scoped
   * `settings.local.json` carries a PreToolUse entry running
   * `trace-mcp-guard`; `missing` otherwise (including when no such file
   * exists at all — there is simply no project-scoped hook then).
   */
  projectHook: 'active' | 'missing';
  /** The settings.local.json that carries the hook, else the first candidate checked. */
  projectHookPath: string | null;
  /** `init`'s own Max-level signal, machine-wide (tweakcc has no project layer). */
  tweakccPrompts: boolean;
}

/** Markers `init` looks for — same pair `detectProject` grades on. */
const TRACE_BLOCK_MARKERS = ['<!-- trace:start -->', '<!-- trace-mcp:start -->'];

const GUARD_SCRIPT_NAME = 'trace-mcp-guard';

function settingsLocalHasGuardHook(filePath: string): boolean {
  let parsed: Record<string, unknown> | null;
  try {
    parsed = parseJsonc(fs.readFileSync(filePath, 'utf-8')) as Record<string, unknown> | null;
  } catch {
    return false;
  }
  const hooks = parsed?.hooks as Record<string, unknown[]> | undefined;
  const entries = hooks?.PreToolUse;
  if (!Array.isArray(entries)) return false;
  return entries.some((h) =>
    (h as { hooks?: { command?: string }[] }).hooks?.some(
      (hh) => typeof hh.command === 'string' && hh.command.includes(GUARD_SCRIPT_NAME),
    ),
  );
}

export function getProjectPromptsStatus(projectRoot: string): ProjectPromptsStatus {
  const root = path.resolve(projectRoot);
  const claudeMd = readIfExists(path.join(root, 'CLAUDE.md'));
  const agentsMd = readIfExists(path.join(root, 'AGENTS.md'));
  const candidates = ['.claude', '.claw'].map((d) => path.join(root, d, 'settings.local.json'));
  const existing = candidates.filter((p) => fs.existsSync(p));
  const activePath = existing.find((p) => settingsLocalHasGuardHook(p)) ?? null;
  return {
    projectRoot: root,
    claudeMdExists: claudeMd !== null,
    claudeMdHasTraceBlock:
      claudeMd !== null && TRACE_BLOCK_MARKERS.some((m) => claudeMd.includes(m)),
    agentsMdExists: agentsMd !== null,
    agentsMdHasTraceBlock:
      agentsMd !== null && TRACE_BLOCK_MARKERS.some((m) => agentsMd.includes(m)),
    projectHook: activePath ? 'active' : 'missing',
    projectHookPath: activePath ?? existing[0] ?? null,
    tweakccPrompts: hasTweakccPrompts(),
  };
}

function clientPathContext(projectRoot?: string): McpClientPathContext {
  return {
    home: getHome(),
    projectRoot,
    platform: process.platform,
    env: process.env,
    exists: (p: string) => fs.existsSync(p),
    join: (...parts: string[]) => path.join(...parts),
  };
}

export function getConfigPath(
  name: DetectedMcpClient['name'],
  projectRoot: string,
  scope: McpScope,
): string | null {
  return resolveMcpClientPath(name, scope, clientPathContext(projectRoot));
}
