/**
 * Manual-setup hints for MCP clients the app cannot configure itself
 * (TRA-1109).
 *
 * The rule these follow: a hint a human types or pastes must produce exactly
 * the entry the automatic setup would have written. Every automatic write
 * points `command` at the absolute launcher shim
 * (`~/.trace/bin/trace`, resolved in the main process via
 * `getLauncherShimPath`), never at a bare binary name resolved from PATH —
 * on a machine with a stale npm install beside the desktop app those are two
 * different programs at two different versions.
 *
 * The menu paths ("Settings → Tools → …") stay untranslated on purpose: they
 * are the literal path a user clicks inside somebody else's app, and a
 * translated path sends them looking for a menu that is not there.
 */

/** Server key `init` registers under (mirrors `MCP_KEY` in src/init/mcp-client.ts). */
export const MANUAL_MCP_KEY = 'trace';

/** Fallback command token when the shim path is not known (no IPC in dev browsers). */
export const MANUAL_FALLBACK_COMMAND = 'trace';

/** Every client the desktop app offers manual setup steps for. Mirrors the
 *  registry's `manual: true` entries; the type keeps the switch exhaustive. */
export type ManualClientName =
  | 'jetbrains-ai'
  | 'warp'
  | 'trae'
  | 'aider'
  | 'openhands'
  | 'gemini-cli'
  | 'docker-agent';

function commandOf(shimPath: string | null | undefined): string {
  const cmd = shimPath?.trim();
  return cmd ? cmd : MANUAL_FALLBACK_COMMAND;
}

/**
 * The `command` + `args` entry the automatic setup would write for this
 * client, as a paste-ready JSON snippet (Warp, Gemini CLI's settings file).
 */
export function buildWarpSnippet(shimPath: string | null | undefined): string {
  return JSON.stringify({
    mcpServers: {
      [MANUAL_MCP_KEY]: { command: commandOf(shimPath), args: ['serve'] },
    },
  });
}

/** Docker Agent's agent YAML `mcps:` block, paste-ready. */
export function buildDockerAgentSnippet(shimPath: string | null | undefined): string {
  return `mcps:\n  ${MANUAL_MCP_KEY}:\n    command: ${commandOf(shimPath)}\n    args:\n      - serve`;
}

/** The full one-line hint shown under the row once expanded. */
export function buildManualHint(
  name: ManualClientName,
  shimPath: string | null | undefined,
): string {
  const command = commandOf(shimPath);
  switch (name) {
    case 'jetbrains-ai':
      return `Settings → Tools → AI Assistant → MCP → Add → Command: ${command}, Args: serve`;
    case 'warp':
      return `Settings → Agents → MCP servers → + Add → paste ${buildWarpSnippet(shimPath)}`;
    case 'trae':
      return `Settings → MCP → + Add → Command: ${command}, Args: serve (or use project .trae/mcp.json)`;
    case 'aider':
      return `No native MCP config — point your MCP bridge at: ${command} serve`;
    case 'openhands':
      return `Settings → MCP Servers → Add stdio server → Command: ${command}, Args: serve`;
    case 'gemini-cli':
      return `Deprecated in favour of Antigravity — if still used, add to ~/.gemini/settings.json: ${buildWarpSnippet(shimPath)}`;
    case 'docker-agent':
      return `Add to your Docker Agent YAML under mcps: ${MANUAL_MCP_KEY} → command: ${command}, args: [serve]`;
  }
}

/**
 * Whether the row's Copy button puts a config snippet (not a bare command) on
 * the clipboard — drives the button's label.
 */
export function manualCopyIsSnippet(name: ManualClientName): boolean {
  return name === 'warp' || name === 'gemini-cli' || name === 'docker-agent';
}

/**
 * What the row's Copy button puts on the clipboard: the value the user would
 * otherwise type (JetBrains: the long shim path) or paste (Warp: the snippet).
 */
export function buildManualCopyText(
  name: ManualClientName,
  shimPath: string | null | undefined,
): string {
  switch (name) {
    case 'jetbrains-ai':
    case 'trae':
    case 'aider':
    case 'openhands':
      return commandOf(shimPath);
    case 'warp':
    case 'gemini-cli':
      return buildWarpSnippet(shimPath);
    case 'docker-agent':
      return buildDockerAgentSnippet(shimPath);
  }
}
