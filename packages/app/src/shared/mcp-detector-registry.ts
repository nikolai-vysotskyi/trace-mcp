/**
 * Single source of truth for the MCP clients trace-mcp knows about.
 *
 * One table entry per client drives:
 *   - `trace-mcp init` / `clients status|update|disconnect` (paths, format,
 *     pickup hint, enforcement-level family, scope rules)
 *   - the desktop app's detector and MCP Clients screen (labels, order, manual
 *     vs one-click, the plain-language description)
 *   - `docs/clients/*` generation (see scripts/check-clients-docs? no: docs are
 *     committed; this table is the reviewable source)
 *
 * Pure data + pure functions on purpose: no node imports, so the renderer can
 * import it without pulling in `node:fs`. Path rules receive a PathContext
 * carrying `home`, `platform`, `env`, `exists` and `join`.
 *
 * Adding a client is one entry here (plus a per-client docs page). A client
 * with no file-based or UI-manageable path must not get a writer: mark it
 * `format: 'manual'` so the app offers the pasteable steps instead of
 * pretending it wrote something.
 */

export type McpClientFormat =
  /** Standard JSON/JSONC: `{ "mcpServers": { "<name>": … } }` */
  | 'mcp-servers'
  /**
   * Standard `mcpServers` JSON plus Muse Code's required `schema_version: 1`
   * root key (without it the app refuses to start).
   */
  | 'muse-json'
  /** JSON `mcpServers` entries that need `type: "stdio"` (Factory Droid). */
  | 'factory-json'
  /** AMP's JSONC file with the literal-dot key `amp.mcpServers`. */
  | 'amp-jsonc'
  /** Zed JSONC with `context_servers` and `source: "custom"`. */
  | 'zed-jsonc'
  /**
   * OpenCode JSONC `mcp.<name>`. OpenCode v2 moved servers under
   * `mcp.servers.<name>`; the writer/matcher handles both shapes in place.
   * MiMo Code uses the same fork schema at its own path.
   */
  | 'opencode-json'
  /** Crush's legacy JSON `crush.json` with the `mcp` map. */
  | 'crush-json'
  /**
   * Codewhale JSON `servers` map or its `mcpServers` alias. Docs require
   * exactly one of the two keys in a file; the writer keeps the key the file
   * already uses and defaults to `servers`.
   */
  | 'codewhale-json'
  /**
   * Autohand Code JSON `mcp.servers` array of `{ name, transport, command,
   * args, … }` entries (`~/.autohand/config.json`).
   */
  | 'autohand-json'
  /** Codex/Grok TOML `[mcp_servers.<name>]` section. */
  | 'codex-toml'
  /** Mistral Vibe TOML `[[mcp_servers]]` array-of-tables with `name = "…"`. */
  | 'vibe-toml'
  /** Hermes Agent YAML `mcp_servers:` map. */
  | 'hermes-yaml'
  /** Goose YAML `extensions:` map (`type: stdio`, `cmd`, `args`). */
  | 'goose-yaml'
  /** Orchestrator connectors managed through `ao connector`, not a file. */
  | 'orchestrator'
  /** No programmatic write path: UI-managed, pasteable steps in the app. */
  | 'manual';

export type McpClientPickup = 'hot-reload' | 'reload-window' | 'restart-session' | 'restart-app';

export type McpClientName =
  | 'claude-code'
  | 'claw-code'
  | 'claude-desktop'
  | 'cursor'
  | 'windsurf'
  | 'continue'
  | 'junie'
  | 'jetbrains-ai'
  | 'codex'
  | 'hermes'
  | 'amp'
  | 'warp'
  | 'factory-droid'
  | 'cline'
  | 'kilocode'
  | 'antigravity'
  | 'minimax-code'
  | 'zed'
  | 'kimi'
  | 'opencode'
  | 'orchestrator'
  | 'qwen-code'
  | 'copilot-cli'
  | 'kiro'
  | 'auggie'
  | 'devin'
  | 'omp'
  | 'pi'
  | 'command-code'
  | 'roo-code'
  | 'amazon-q'
  | 'mimo-code'
  | 'grok'
  | 'vibe'
  | 'goose'
  | 'crush'
  | 'muse'
  | 'trae'
  | 'aider'
  | 'openhands'
  | 'gemini-cli'
  | 'docker-agent'
  | 'mastra-code'
  | 'open-interpreter'
  | 'codewhale'
  | 'autohand'
  | 'memcode';

export interface McpClientPathContext {
  home: string;
  projectRoot?: string;
  platform: string;
  env: Record<string, string | undefined>;
  /** Whether a candidate path already exists (used to prefer an existing file). */
  exists: (filePath: string) => boolean;
  /** `node:path.join` (POSIX-style on the host; injected to keep this module portable). */
  join: (...parts: string[]) => string;
}

/** Returns absolute path or null when the scope has no config for this client. */
export type McpClientPathRule = (ctx: McpClientPathContext) => string | null;

export interface McpClientSpec {
  name: McpClientName;
  /** Product name; unchanged across locales (i18n-exempt in the app). */
  label: string;
  /** One plain-language sentence for tooltips and docs. */
  description: string;
  format: McpClientFormat;
  /** What the client needs after a write to pick the entry up; null for manual. */
  pickup: McpClientPickup | null;
  /** User-level config path, or null when the client has no writable global file. */
  globalPath: McpClientPathRule | null;
  /** Per-project config path; absent when the client is user-level only. */
  projectPath?: McpClientPathRule;
  /** Scope 'project' resolves to the global path (user-level-only client). */
  alwaysGlobal?: boolean;
  /** Project entries omit `cwd` because the file already lives at the project root. */
  noCwd?: boolean;
  /** Offered in the app as "Set up manually…" (no writable global file). */
  manual?: boolean;
  /** Claude-family settings.json directory for hook/level detection. */
  claudeFamilyDir?: string;
}

// ── Path helpers (pure; use ctx.join so the module stays Node-free) ──────

function homePath(...segments: string[]): McpClientPathRule {
  return (ctx) => ctx.join(ctx.home, ...segments);
}

function projectPath(...segments: string[]): McpClientPathRule {
  return (ctx) => (ctx.projectRoot ? ctx.join(ctx.projectRoot, ...segments) : null);
}

function projectOrHome(ctx: McpClientPathContext): string {
  return ctx.projectRoot ?? ctx.home;
}

/** `$XDG_CONFIG_HOME/<app>` or `~/.config/<app>` on every platform (docs' rule). */
function configDir(ctx: McpClientPathContext, app: string): string {
  const xdg = ctx.env.XDG_CONFIG_HOME?.trim();
  return ctx.join(xdg || ctx.join(ctx.home, '.config'), app);
}

function appDataDir(ctx: McpClientPathContext): string {
  return ctx.env.APPDATA ?? ctx.join(ctx.home, 'AppData', 'Roaming');
}

/** VS Code user dir: ~/Library/Application Support/Code/User (mac), %APPDATA%\Code\User (win), ~/.config/Code/User (linux). */
function vscodeUserDir(ctx: McpClientPathContext): string {
  if (ctx.platform === 'darwin') {
    return ctx.join(ctx.home, 'Library', 'Application Support', 'Code', 'User');
  }
  if (ctx.platform === 'win32') {
    return ctx.join(appDataDir(ctx), 'Code', 'User');
  }
  return ctx.join(ctx.home, '.config', 'Code', 'User');
}

function vscodeGlobalStorage(ctx: McpClientPathContext, extensionId: string, file: string): string {
  return ctx.join(vscodeUserDir(ctx), 'globalStorage', extensionId, 'settings', file);
}

/**
 * Prefer an existing candidate (jsonc vs json etc.); when none exists, create
 * `fallback` (defaults to the first candidate).
 */
function preferExisting(
  ctx: McpClientPathContext,
  candidates: string[],
  fallback: string = candidates[0],
): string {
  return candidates.find((p) => ctx.exists(p)) ?? fallback;
}

// ── Client table (order = CLI prompt / app list order) ───────────────────

export const MCP_CLIENT_SPECS: ReadonlyArray<McpClientSpec> = [
  {
    name: 'claude-code',
    label: 'Claude Code', // i18n-exempt
    description:
      'Anthropic’s terminal coding agent. Reads user-level MCP servers from ~/.claude.json and project servers from .mcp.json; also carries the guard hooks and enforcement levels.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.claude.json'),
    projectPath: projectPath('.mcp.json'),
    noCwd: true,
    claudeFamilyDir: '.claude',
  },
  {
    name: 'claw-code',
    label: 'Claw Code', // i18n-exempt
    description:
      'Claude Code-compatible coding agent that keeps its config in ~/.claw. Shares the Claude-style hooks, levels and tool prefix.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.claw', 'settings.json'),
    projectPath: projectPath('.claw.json'),
    noCwd: true,
    claudeFamilyDir: '.claw',
  },
  {
    name: 'claude-desktop',
    label: 'Claude Desktop', // i18n-exempt
    description:
      'The Claude desktop app (macOS/Windows). Reads claude_desktop_config.json at launch and rewrites the file while running, so quit it before init updates anything.',
    format: 'mcp-servers',
    pickup: 'restart-app',
    alwaysGlobal: true,
    claudeFamilyDir: '.claude',
    globalPath: (ctx) =>
      ctx.platform === 'darwin'
        ? ctx.join(
            ctx.home,
            'Library',
            'Application Support',
            'Claude',
            'claude_desktop_config.json',
          )
        : ctx.join(appDataDir(ctx), 'Claude', 'claude_desktop_config.json'),
  },
  {
    name: 'cursor',
    label: 'Cursor', // i18n-exempt
    description:
      'Cursor IDE. Reads mcpServers from .cursor/mcp.json in the project or ~/.cursor/mcp.json for every project; restart Cursor after a change.',
    format: 'mcp-servers',
    pickup: 'restart-app',
    globalPath: homePath('.cursor', 'mcp.json'),
    projectPath: projectPath('.cursor', 'mcp.json'),
  },
  {
    name: 'windsurf',
    label: 'Windsurf', // i18n-exempt
    description:
      'Windsurf (Codeium) IDE. Current builds read ~/.codeium/windsurf/mcp_config.json; the older ~/.windsurf/mcp.json is still detected and edited when it is the file you already have.',
    format: 'mcp-servers',
    pickup: 'reload-window',
    globalPath: (ctx) =>
      preferExisting(ctx, [
        ctx.join(ctx.home, '.codeium', 'windsurf', 'mcp_config.json'),
        ctx.join(ctx.home, '.windsurf', 'mcp.json'),
      ]),
    projectPath: projectPath('.windsurf', 'mcp.json'),
  },
  {
    name: 'continue',
    label: 'Continue', // i18n-exempt
    description:
      'Continue IDE extension and CLI. Keeps MCP servers in mcpServers/mcp.json under ~/.continue or .continue.',
    format: 'mcp-servers',
    pickup: 'reload-window',
    globalPath: homePath('.continue', 'mcpServers', 'mcp.json'),
    projectPath: projectPath('.continue', 'mcpServers', 'mcp.json'),
  },
  {
    name: 'junie',
    label: 'Junie', // i18n-exempt
    description:
      'JetBrains Junie coding agent. Reads its own mcp/mcp.json under ~/.junie or the project’s .junie directory.',
    format: 'mcp-servers',
    pickup: 'restart-app',
    globalPath: homePath('.junie', 'mcp', 'mcp.json'),
    projectPath: projectPath('.junie', 'mcp', 'mcp.json'),
  },
  {
    name: 'jetbrains-ai',
    label: 'JetBrains AI Assistant', // i18n-exempt
    description:
      'JetBrains IDE AI Assistant. MCP servers live in the IDE’s own XML settings, so trace-mcp shows the exact settings path and commands to add instead of editing IDE internals.',
    format: 'manual',
    pickup: null,
    manual: true,
    globalPath: null,
  },
  {
    name: 'codex',
    label: 'Codex', // i18n-exempt
    description:
      'OpenAI Codex CLI. Reads TOML [mcp_servers.trace] from ~/.codex/config.toml (or .codex/config.toml in a project) once at startup.',
    format: 'codex-toml',
    pickup: 'restart-session',
    globalPath: homePath('.codex', 'config.toml'),
    projectPath: projectPath('.codex', 'config.toml'),
  },
  {
    name: 'amp',
    label: 'AMP', // i18n-exempt
    description:
      'Sourcegraph AMP coding agent. Stores MCP servers in its settings JSON/JSONC under the literal key amp.mcpServers; comments and formatting are preserved.',
    format: 'amp-jsonc',
    pickup: 'restart-session',
    globalPath: (ctx) => {
      const jsonc = ctx.join(ctx.home, '.config', 'amp', 'settings.jsonc');
      const json = ctx.join(ctx.home, '.config', 'amp', 'settings.json');
      return preferExisting(ctx, [jsonc, json], json);
    },
    projectPath: (ctx) => {
      const base = projectOrHome(ctx);
      const jsonc = ctx.join(base, '.amp', 'settings.jsonc');
      const json = ctx.join(base, '.amp', 'settings.json');
      return preferExisting(ctx, [jsonc, json], json);
    },
  },
  {
    name: 'warp',
    label: 'Warp', // i18n-exempt
    description:
      'Warp terminal. MCP servers are configured in cloud-synced Warp Settings, so trace-mcp gives you a paste-ready JSON snippet (and notes Warp’s Claude Code inheritance option).',
    format: 'manual',
    pickup: null,
    manual: true,
    globalPath: null,
  },
  {
    name: 'factory-droid',
    label: 'Factory Droid', // i18n-exempt
    description:
      'Factory Droid CLI. Uses standard mcpServers JSON at ~/.factory/mcp.json or .factory/mcp.json; each entry must carry type: "stdio".',
    format: 'factory-json',
    pickup: 'restart-session',
    globalPath: homePath('.factory', 'mcp.json'),
    projectPath: projectPath('.factory', 'mcp.json'),
  },
  {
    name: 'hermes',
    label: 'Hermes Agent', // i18n-exempt
    description:
      'Hermes Agent. Reads the YAML mcp_servers map from ~/.hermes/config.yaml (or $HERMES_HOME/config.yaml); user-level only.',
    format: 'hermes-yaml',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: (ctx) =>
      ctx.join(ctx.env.HERMES_HOME ?? ctx.join(ctx.home, '.hermes'), 'config.yaml'),
  },
  {
    name: 'cline',
    label: 'Cline', // i18n-exempt
    description:
      'Cline VS Code extension. Reads mcp_settings.json from VS Code’s globalStorage (saoudrizwan.claude-dev); global only, and hot-reloads on change.',
    format: 'mcp-servers',
    pickup: 'hot-reload',
    alwaysGlobal: true,
    globalPath: (ctx) =>
      vscodeGlobalStorage(ctx, 'saoudrizwan.claude-dev', 'cline_mcp_settings.json'),
  },
  {
    name: 'kilocode',
    label: 'KiloCode', // i18n-exempt
    description:
      'Kilo Code legacy VS Code extension. Uses mcp_settings.json in VS Code globalStorage (kilocode.kilo-code); the newer Kilo CLI has a different config that trace-mcp does not write.',
    format: 'mcp-servers',
    pickup: 'reload-window',
    alwaysGlobal: true,
    globalPath: (ctx) =>
      vscodeGlobalStorage(ctx, 'kilocode.kilo-code', 'mcp_settings.json'),
  },
  {
    name: 'antigravity',
    label: 'Antigravity', // i18n-exempt
    description:
      'Google Antigravity IDE/CLI. Shares ~/.gemini/config/mcp_config.json with the agy CLI; the deprecated Gemini CLI settings.json is never read or written.',
    format: 'mcp-servers',
    pickup: 'reload-window',
    alwaysGlobal: true,
    globalPath: homePath('.gemini', 'config', 'mcp_config.json'),
  },
  {
    name: 'minimax-code',
    label: 'MiniMax Code', // i18n-exempt
    description:
      'MiniMax Code CLI. Standard mcpServers JSON in ~/.minimax/mcp.json (legacy ~/.mavis paths are read when present); global only.',
    format: 'mcp-servers',
    pickup: 'restart-app',
    alwaysGlobal: true,
    globalPath: (ctx) =>
      preferExisting(ctx, [
        ctx.join(ctx.home, '.minimax', 'mcp.json'),
        ctx.join(ctx.home, '.minimax', 'mcp', 'mcp.json'),
        ctx.join(ctx.home, '.mavis', 'mcp', 'mcp.json'),
        ctx.join(ctx.home, '.mavis', 'mcp.json'),
      ]),
  },
  {
    name: 'zed',
    label: 'Zed', // i18n-exempt
    description:
      'Zed editor. Keeps MCP servers under context_servers (not mcpServers) in settings.json, with entries stamped source: "custom".',
    format: 'zed-jsonc',
    pickup: 'restart-app',
    globalPath: (ctx) => {
      if (ctx.platform === 'win32') {
        return ctx.join(appDataDir(ctx), 'Zed', 'settings.json');
      }
      const xdg = ctx.env.XDG_CONFIG_HOME?.trim();
      return ctx.join(xdg || ctx.join(ctx.home, '.config'), 'zed', 'settings.json');
    },
    projectPath: projectPath('.zed', 'settings.json'),
  },
  {
    name: 'kimi',
    label: 'Kimi Code CLI', // i18n-exempt
    description:
      'Moonshot Kimi Code CLI. Standard mcpServers JSON at ~/.kimi/mcp.json; global only.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: homePath('.kimi', 'mcp.json'),
  },
  {
    name: 'opencode',
    label: 'OpenCode', // i18n-exempt
    description:
      'OpenCode CLI. Uses JSONC opencode.json(c) with an mcp map; the writer handles both the v1 mcp.<name> shape and the v2 mcp.servers.<name> shape in place.', // i18n-exempt
    format: 'opencode-json',
    pickup: 'restart-session',
    noCwd: true,
    globalPath: (ctx) => {
      const dir = configDir(ctx, 'opencode');
      const jsonc = ctx.join(dir, 'opencode.jsonc');
      const json = ctx.join(dir, 'opencode.json');
      return preferExisting(ctx, [jsonc, json], json);
    },
    projectPath: (ctx) => {
      const root = projectOrHome(ctx);
      const jsonc = ctx.join(root, 'opencode.jsonc');
      const json = ctx.join(root, 'opencode.json');
      return preferExisting(ctx, [jsonc, json], json);
    },
  },
  {
    name: 'orchestrator',
    label: 'Orchestrator', // i18n-exempt
    description:
      'Orchestrator (Orchestrator.inc). Registers trace-mcp once as a daemon-managed connector through the ao CLI, so every new agent session gets it.',
    format: 'orchestrator',
    pickup: 'restart-session',
    globalPath: null,
  },
  // ── Added in the 2026 client expansion ────────────────────────────────
  {
    name: 'qwen-code',
    label: 'Qwen Code', // i18n-exempt
    description:
      'Alibaba Qwen Code CLI. Standard mcpServers JSON in ~/.qwen/settings.json for every project or .qwen/settings.json inside a project.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.qwen', 'settings.json'),
    projectPath: projectPath('.qwen', 'settings.json'),
  },
  {
    name: 'copilot-cli',
    label: 'GitHub Copilot CLI', // i18n-exempt
    description:
      'GitHub Copilot CLI. Reads mcpServers from ~/.copilot/mcp-config.json (or $COPILOT_HOME/mcp-config.json); global only here, and project .mcp.json is shared with other clients.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: (ctx) => {
      const base = ctx.env.COPILOT_HOME?.trim();
      return base
        ? ctx.join(base, 'mcp-config.json')
        : ctx.join(ctx.home, '.copilot', 'mcp-config.json');
    },
  },
  {
    name: 'kiro',
    label: 'Kiro', // i18n-exempt
    description:
      'Kiro IDE and CLI. Standard mcpServers JSON at ~/.kiro/settings/mcp.json or .kiro/settings/mcp.json in the workspace; supports disabled/autoApprove fields left to the client.',
    format: 'mcp-servers',
    pickup: 'reload-window',
    globalPath: homePath('.kiro', 'settings', 'mcp.json'),
    projectPath: projectPath('.kiro', 'settings', 'mcp.json'),
  },
  {
    name: 'auggie',
    label: 'Auggie', // i18n-exempt
    description:
      'Augment Code CLI (Auggie). Standard mcpServers JSON in ~/.augment/settings.json or .augment/settings.json in a project.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.augment', 'settings.json'),
    projectPath: projectPath('.augment', 'settings.json'),
  },
  {
    name: 'devin',
    label: 'Devin CLI', // i18n-exempt
    description:
      'Devin CLI (Cognition). Standard mcpServers JSON in ~/.config/devin/mcp_config.json (%APPDATA%\\devin on Windows) or .devin/mcp_config.json in a project.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: (ctx) =>
      ctx.platform === 'win32'
        ? ctx.join(appDataDir(ctx), 'devin', 'mcp_config.json')
        : ctx.join(configDir(ctx, 'devin'), 'mcp_config.json'),
    projectPath: projectPath('.devin', 'mcp_config.json'),
  },
  {
    name: 'omp',
    label: 'OMP', // i18n-exempt
    description:
      'Oh My Pi (omp) coding agent. Standard mcpServers JSON in ~/.omp/agent/mcp.json or .omp/mcp.json in a project.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.omp', 'agent', 'mcp.json'),
    projectPath: projectPath('.omp', 'mcp.json'),
  },
  {
    name: 'pi',
    label: 'Pi', // i18n-exempt
    description:
      'Pi coding agent. Standard mcpServers JSON in ~/.pi/agent/mcp.json or .pi/mcp.json in a trusted project.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.pi', 'agent', 'mcp.json'),
    projectPath: projectPath('.pi', 'mcp.json'),
  },
  {
    name: 'command-code',
    label: 'Command Code', // i18n-exempt
    description:
      'Command Code CLI. Standard mcpServers JSON in ~/.commandcode/mcp.json; global only (its local .mcp.json is shared with other clients).',
    format: 'mcp-servers',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: homePath('.commandcode', 'mcp.json'),
  },
  {
    name: 'roo-code',
    label: 'Roo Code', // i18n-exempt
    description:
      'Roo Code VS Code extension (Cline fork). Reads mcp_settings.json from VS Code globalStorage (rooveterinaryinc.roo-cline) or .roo/mcp.json in a project.',
    format: 'mcp-servers',
    pickup: 'reload-window',
    globalPath: (ctx) => {
      const dir = ctx.join(
        vscodeUserDir(ctx),
        'globalStorage',
        'rooveterinaryinc.roo-cline',
        'settings',
      );
      const documented = ctx.join(dir, 'cline_mcp_settings.json');
      const alternate = ctx.join(dir, 'mcp_settings.json');
      return preferExisting(ctx, [documented, alternate], documented);
    },
    projectPath: projectPath('.roo', 'mcp.json'),
  },
  {
    name: 'amazon-q',
    label: 'Amazon Q Developer CLI', // i18n-exempt
    description:
      'Amazon Q Developer CLI. Standard mcpServers JSON in ~/.aws/amazonq/mcp.json or .amazonq/mcp.json inside a project.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.aws', 'amazonq', 'mcp.json'),
    projectPath: projectPath('.amazonq', 'mcp.json'),
  },
  {
    name: 'mimo-code',
    label: 'MiMo Code', // i18n-exempt
    description:
      'Xiaomi MiMo Code CLI (OpenCode fork). JSONC mimocode.json(c) with an mcp map, under ~/.config/mimocode or .mimocode in a project.',
    format: 'opencode-json',
    pickup: 'restart-session',
    noCwd: true,
    globalPath: (ctx) => {
      const dir = configDir(ctx, 'mimocode');
      const jsonc = ctx.join(dir, 'mimocode.jsonc');
      const json = ctx.join(dir, 'mimocode.json');
      return preferExisting(ctx, [jsonc, json], jsonc);
    },
    projectPath: (ctx) => {
      const root = projectOrHome(ctx);
      const jsonc = ctx.join(root, '.mimocode', 'mimocode.jsonc');
      const json = ctx.join(root, '.mimocode', 'mimocode.json');
      return preferExisting(ctx, [jsonc, json], jsonc);
    },
  },
  {
    name: 'grok',
    label: 'Grok CLI', // i18n-exempt
    description:
      'Grok Build CLI (xAI). Reads TOML [mcp_servers.trace] from ~/.grok/config.toml or .grok/config.toml in a project.',
    format: 'codex-toml',
    pickup: 'restart-session',
    noCwd: true,
    globalPath: homePath('.grok', 'config.toml'),
    projectPath: projectPath('.grok', 'config.toml'),
  },
  {
    name: 'vibe',
    label: 'Mistral Vibe', // i18n-exempt
    description:
      'Mistral Vibe CLI. Appends a [[mcp_servers]] TOML table (name = "trace", transport = "stdio") to ~/.vibe/config.toml or .vibe/config.toml in a project.',
    format: 'vibe-toml',
    pickup: 'restart-session',
    noCwd: true,
    globalPath: (ctx) => {
      const home = ctx.env.VIBE_HOME?.trim() || ctx.join(ctx.home, '.vibe');
      return ctx.join(home, 'config.toml');
    },
    projectPath: projectPath('.vibe', 'config.toml'),
  },
  {
    name: 'goose',
    label: 'Goose', // i18n-exempt
    description:
      'Block Goose. Declares MCP servers under extensions: in ~/.config/goose/config.yaml (%APPDATA%\\Block\\goose on Windows); user-level only.',
    format: 'goose-yaml',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: (ctx) =>
      ctx.platform === 'win32'
        ? ctx.join(appDataDir(ctx), 'Block', 'goose', 'config', 'config.yaml')
        : ctx.join(configDir(ctx, 'goose'), 'config.yaml'),
  },
  {
    name: 'crush',
    label: 'Crush', // i18n-exempt
    description:
      'Charm Crush. trace-mcp edits the still-supported legacy JSON crush.json (mcp map) at ~/.config/crush/crush.json or .crush.json/crush.json in a project; Bash crushrc is left alone.',
    format: 'crush-json',
    pickup: 'restart-session',
    noCwd: true,
    globalPath: (ctx) => ctx.join(configDir(ctx, 'crush'), 'crush.json'),
    projectPath: (ctx) => {
      const root = projectOrHome(ctx);
      return preferExisting(ctx, [
        ctx.join(root, '.crush.json'),
        ctx.join(root, 'crush.json'),
      ]);
    },
  },
  {
    name: 'muse',
    label: 'Muse Code', // i18n-exempt
    description:
      'Meta Muse Code. Writes canonical mcpServers into ~/.config/muse/settings.json and keeps the required schema_version: 1 root key; user-level only.',
    format: 'muse-json',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: (ctx) => ctx.join(configDir(ctx, 'muse'), 'settings.json'),
  },
  // ── Added after the docs-verification rollout ─────────────────────────
  {
    name: 'mastra-code',
    label: 'Mastra Code', // i18n-exempt
    description:
      'Mastra Code CLI. Standard mcpServers JSON in ~/.mastracode/mcp.json for every project or .mastracode/mcp.json in a project (the highest-priority files in its MCP lookup).',
    format: 'mcp-servers',
    pickup: 'restart-session',
    globalPath: homePath('.mastracode', 'mcp.json'),
    projectPath: projectPath('.mastracode', 'mcp.json'),
    noCwd: true,
  },
  {
    name: 'open-interpreter',
    label: 'Open Interpreter', // i18n-exempt
    description:
      'Open Interpreter CLI. Reads TOML [mcp_servers.trace] from ~/.openinterpreter/config.toml or .openinterpreter/config.toml in a trusted project.',
    format: 'codex-toml',
    pickup: 'restart-session',
    globalPath: homePath('.openinterpreter', 'config.toml'),
    projectPath: projectPath('.openinterpreter', 'config.toml'),
  },
  {
    name: 'codewhale',
    label: 'Codewhale', // i18n-exempt
    description:
      'Codewhale CLI. Writes ~/.codewhale/mcp.json or a trusted project’s .codewhale/mcp.json, keeping whichever server key (servers or mcpServers) the file already uses and never both.',
    format: 'codewhale-json',
    pickup: 'restart-session',
    globalPath: (ctx) => {
      const explicit =
        ctx.env.CODEWHALE_MCP_CONFIG?.trim() || ctx.env.DEEPSEEK_MCP_CONFIG?.trim();
      if (explicit) return explicit;
      return preferExisting(
        ctx,
        [
          ctx.join(ctx.home, '.codewhale', 'mcp.json'),
          ctx.join(ctx.home, '.deepseek', 'mcp.json'),
        ],
        ctx.join(ctx.home, '.codewhale', 'mcp.json'),
      );
    },
    projectPath: projectPath('.codewhale', 'mcp.json'),
    noCwd: true,
  },
  {
    name: 'autohand',
    label: 'Autohand Code', // i18n-exempt
    description:
      'Autohand Code CLI. Stores MCP servers as entries in mcp.servers in ~/.autohand/config.json (or $AUTOHAND_HOME/config.json) or .autohand/config.json in a project.',
    format: 'autohand-json',
    pickup: 'restart-session',
    globalPath: (ctx) =>
      ctx.join(
        ctx.env.AUTOHAND_HOME?.trim() || ctx.join(ctx.home, '.autohand'),
        'config.json',
      ),
    projectPath: projectPath('.autohand', 'config.json'),
    noCwd: true,
  },
  {
    name: 'memcode',
    label: 'Memcode', // i18n-exempt
    description:
      'Memcode CLI. Reads standard mcpServers JSON from ~/.memcode/mcp.json; user-level only here because its project .mcp.json is shared with other clients.',
    format: 'mcp-servers',
    pickup: 'restart-session',
    alwaysGlobal: true,
    globalPath: homePath('.memcode', 'mcp.json'),
  },
  {
    name: 'trae',
    label: 'Trae', // i18n-exempt
    description:
      'Trae IDE. Official docs document a project-level .trae/mcp.json (mcpServers); no global config file path is published, so global setup is manual and project scope is one click.',
    format: 'mcp-servers',
    pickup: null,
    manual: true,
    globalPath: null,
    projectPath: projectPath('.trae', 'mcp.json'),
  },
  {
    name: 'aider',
    label: 'Aider', // i18n-exempt
    description:
      'Aider has no native MCP client config — MCP support is an open feature request — so trace-mcp gives you the launcher command to bridge it rather than inventing a config file.',
    format: 'manual',
    pickup: null,
    manual: true,
    globalPath: null,
  },
  {
    name: 'openhands',
    label: 'OpenHands', // i18n-exempt
    description:
      'OpenHands keeps MCP servers in its own UI/settings store (Customize → MCP Servers), not a plain editable file; add the stdio server there with the shown command.',
    format: 'manual',
    pickup: null,
    manual: true,
    globalPath: null,
  },
  {
    name: 'gemini-cli',
    label: 'Gemini CLI', // i18n-exempt
    description:
      'Legacy Google Gemini CLI. Deprecated in favour of Antigravity (same ~/.gemini area); trace-mcp deliberately stopped writing it in TRA-1931, so this row is manual-only.',
    format: 'manual',
    pickup: null,
    manual: true,
    globalPath: null,
  },
  {
    name: 'docker-agent',
    label: 'Docker Agent', // i18n-exempt
    description:
      'Docker Agent. MCP servers live in an agent YAML under a top-level mcps: map (no shared user config file), so trace-mcp shows a paste-ready YAML block.',
    format: 'manual',
    pickup: null,
    manual: true,
    globalPath: null,
  },
];

const SPEC_BY_NAME = new Map<string, McpClientSpec>(
  MCP_CLIENT_SPECS.map((spec) => [spec.name, spec]),
);

export function getMcpClientSpec(name: string): McpClientSpec | undefined {
  return SPEC_BY_NAME.get(name);
}

/** Every client we know how to surface, in display order. */
export const ALL_MCP_CLIENT_NAMES: ReadonlyArray<McpClientName> = MCP_CLIENT_SPECS.map(
  (spec) => spec.name,
);

export const MCP_CLIENT_PICKUP: Record<McpClientName, McpClientPickup | null> = Object.fromEntries(
  MCP_CLIENT_SPECS.map((spec) => [spec.name, spec.pickup]),
) as Record<McpClientName, McpClientPickup | null>;

export const MCP_CLIENT_DISPLAY_NAMES: Record<McpClientName, string> = Object.fromEntries(
  MCP_CLIENT_SPECS.map((spec) => [spec.name, spec.label]),
) as Record<McpClientName, string>;

export const CLAUDE_FAMILY_CONFIG_DIR: Partial<Record<McpClientName, string>> = Object.fromEntries(
  MCP_CLIENT_SPECS.filter((s) => s.claudeFamilyDir).map((s) => [s.name, s.claudeFamilyDir]),
);

export const ALWAYS_GLOBAL_CLIENTS: ReadonlySet<McpClientName> = new Set(
  MCP_CLIENT_SPECS.filter((s) => s.alwaysGlobal).map((s) => s.name),
);

export const MANUAL_CLIENTS: ReadonlySet<McpClientName> = new Set(
  MCP_CLIENT_SPECS.filter((s) => s.manual).map((s) => s.name),
);

/**
 * Resolve a client's config path for a scope using the registry's path rules.
 * Project scope resolves to the global path for user-level-only clients
 * (alwaysGlobal) and to null for manual clients with no file.
 */
export function resolveMcpClientPath(
  name: McpClientName,
  scope: 'global' | 'project',
  ctx: McpClientPathContext,
): string | null {
  const spec = SPEC_BY_NAME.get(name);
  if (!spec) return null;
  if (scope === 'project' && !spec.alwaysGlobal && spec.projectPath) {
    return spec.projectPath(ctx);
  }
  return spec.globalPath ? spec.globalPath(ctx) : null;
}
