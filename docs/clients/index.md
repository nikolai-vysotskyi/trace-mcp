---
title: "Supported MCP clients — trace-mcp init and desktop app matrix"
description: "Every MCP client trace-mcp configures: automatic config paths, manual setup steps, clipboard snippets, pickup hints and one-click disconnect."
updated: 2026-12-25
noindex: true
---

# Supported MCP clients

trace-mcp configures **47 MCP clients** from one shared registry
([`packages/app/src/shared/mcp-detector-registry.ts`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/packages/app/src/shared/mcp-detector-registry.ts))
used by `trace-mcp init`, `trace-mcp clients`, the desktop app’s MCP Clients
tab, and the app’s detector. The CLI prompt lists every row in registry order.

There are three setup kinds:

- **Automatic** — trace-mcp writes the client’s own config file, detects drift,
  reports a pickup hint, and removes the entry on Disconnect.
- **Project auto · global manual** — the client has a documented project file
  (`.trae/mcp.json`) but no confirmed user-level path; global setup is manual.
- **Manual** — there is no writable config file the app can safely own (UI-only
  settings, encrypted settings stores, deprecated clients, or no native MCP
  config). The desktop app shows a **Set up manually…** row with copyable steps
  or a snippet; the CLI reports the row as `unmanageable` and never pretends to
  write it.

Every automatic write registers the server key `trace` with the stable launcher
shim and argument `serve`; re-running replaces a legacy `trace-mcp` key in
place, and Disconnect removes both. See
[What `trace-mcp init` installs](../what-trace-init-installs.md) for everything
else `init` writes.

## Client matrix

| Client | ID | Setup | Config path(s) |
|---|---|---|---|
| [Claude Code](claude-code.md) | `claude-code` | Auto (global + project) | `~/.claude.json` · `.mcp.json` |
| [Claw Code](claw-code.md) | `claw-code` | Auto (global + project) | `~/.claw/settings.json` · `.claw.json` |
| [Claude Desktop](claude-desktop.md) | `claude-desktop` | Auto (global only) | macOS: `~/Library/Application Support/Claude/claude_desktop_config.json` · Windows: `%APPDATA%\Claude\claude_desktop_config.json` |
| [Cursor](cursor.md) | `cursor` | Auto (global + project) | `~/.cursor/mcp.json` · `.cursor/mcp.json` |
| [Windsurf](windsurf.md) | `windsurf` | Auto (global + project) | `~/.codeium/windsurf/mcp_config.json` (preferred; legacy `~/.windsurf/mcp.json` is edited when that is the file you have) · `.windsurf/mcp.json` |
| [Continue](continue.md) | `continue` | Auto (global + project) | `~/.continue/mcpServers/mcp.json` · `.continue/mcpServers/mcp.json` |
| [Junie](junie.md) | `junie` | Auto (global + project) | `~/.junie/mcp/mcp.json` · `.junie/mcp/mcp.json` |
| [JetBrains AI Assistant](jetbrains-ai.md) | `jetbrains-ai` | Manual | Manual (no writable file) |
| [Codex](codex.md) | `codex` | Auto (global + project) | `~/.codex/config.toml` · `.codex/config.toml` |
| [AMP](amp.md) | `amp` | Auto (global + project) | `~/.config/amp/settings.json` (existing `settings.jsonc` edited in place) · `.amp/settings.json` (existing `.jsonc` edited in place) |
| [Warp](warp.md) | `warp` | Manual | Manual (no writable file) |
| [Factory Droid](factory-droid.md) | `factory-droid` | Auto (global + project) | `~/.factory/mcp.json` · `.factory/mcp.json` |
| [Hermes Agent](hermes.md) | `hermes` | Auto (global only) | `~/.hermes/config.yaml` (`$HERMES_HOME/config.yaml` when set) |
| [Cline](cline.md) | `cline` | Auto (global only) | VS Code `User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` |
| [KiloCode](kilocode.md) | `kilocode` | Auto (global only) | VS Code `User/globalStorage/kilocode.kilo-code/settings/mcp_settings.json` |
| [Antigravity](antigravity.md) | `antigravity` | Auto (global only) | `~/.gemini/config/mcp_config.json` |
| [MiniMax Code](minimax-code.md) | `minimax-code` | Auto (global only) | `~/.minimax/mcp.json` (already-existing `~/.minimax/mcp/mcp.json` or `~/.mavis/...` files are edited where they live) |
| [Zed](zed.md) | `zed` | Auto (global + project) | `~/.config/zed/settings.json` (Windows: `%APPDATA%\Zed\settings.json`) · `.zed/settings.json` |
| [Kimi Code CLI](kimi.md) | `kimi` | Auto (global only) | `~/.kimi/mcp.json` |
| [OpenCode](opencode.md) | `opencode` | Auto (global + project) | `~/.config/opencode/opencode.json(c)` · `opencode.json(c)` |
| [Orchestrator](orchestrator.md) | `orchestrator` | Auto (global only) | daemon-managed connector (`ao connector add trace`) |
| [Qwen Code](qwen-code.md) | `qwen-code` | Auto (global + project) | `~/.qwen/settings.json` · `.qwen/settings.json` |
| [GitHub Copilot CLI](copilot-cli.md) | `copilot-cli` | Auto (global only) | `~/.copilot/mcp-config.json` (`$COPILOT_HOME/mcp-config.json` when set) |
| [Kiro](kiro.md) | `kiro` | Auto (global + project) | `~/.kiro/settings/mcp.json` · `.kiro/settings/mcp.json` |
| [Auggie](auggie.md) | `auggie` | Auto (global + project) | `~/.augment/settings.json` · `.augment/settings.json` |
| [Devin CLI](devin.md) | `devin` | Auto (global + project) | `~/.config/devin/mcp_config.json` (Windows: `%APPDATA%\devin\mcp_config.json`) · `.devin/mcp_config.json` |
| [OMP](omp.md) | `omp` | Auto (global + project) | `~/.omp/agent/mcp.json` · `.omp/mcp.json` |
| [Pi](pi.md) | `pi` | Auto (global + project) | `~/.pi/agent/mcp.json` · `.pi/mcp.json` |
| [Command Code](command-code.md) | `command-code` | Auto (global only) | `~/.commandcode/mcp.json` |
| [Roo Code](roo-code.md) | `roo-code` | Auto (global + project) | VS Code `User/globalStorage/rooveterinaryinc.roo-cline/settings/cline_mcp_settings.json` (existing `mcp_settings.json` is edited when present) · `.roo/mcp.json` |
| [Amazon Q Developer CLI](amazon-q.md) | `amazon-q` | Auto (global + project) | `~/.aws/amazonq/mcp.json` · `.amazonq/mcp.json` |
| [MiMo Code](mimo-code.md) | `mimo-code` | Auto (global + project) | `~/.config/mimocode/mimocode.jsonc` (or `.json`) · `.mimocode/mimocode.jsonc` (or `.json`) |
| [Grok CLI](grok.md) | `grok` | Auto (global + project) | `~/.grok/config.toml` · `.grok/config.toml` |
| [Mistral Vibe](vibe.md) | `vibe` | Auto (global + project) | `~/.vibe/config.toml` (`$VIBE_HOME/config.toml` when set) · `.vibe/config.toml` |
| [Goose](goose.md) | `goose` | Auto (global only) | `~/.config/goose/config.yaml` (Windows: `%APPDATA%\Block\goose\config\config.yaml`) |
| [Crush](crush.md) | `crush` | Auto (global + project) | `~/.config/crush/crush.json` · `.crush.json` (preferred when present) or `crush.json` |
| [Muse Code](muse.md) | `muse` | Auto (global only) | `~/.config/muse/settings.json` (`$XDG_CONFIG_HOME/muse/settings.json`) |
| [Mastra Code](mastra-code.md) | `mastra-code` | Auto (global + project) | `~/.mastracode/mcp.json` · `.mastracode/mcp.json` |
| [Open Interpreter](open-interpreter.md) | `open-interpreter` | Auto (global + project) | `~/.openinterpreter/config.toml` · `.openinterpreter/config.toml` |
| [Codewhale](codewhale.md) | `codewhale` | Auto (global + project) | `~/.codewhale/mcp.json` (`$CODEWHALE_MCP_CONFIG` / `$DEEPSEEK_MCP_CONFIG` when set; legacy `~/.deepseek/mcp.json` edited when present) · `.codewhale/mcp.json` |
| [Autohand Code](autohand.md) | `autohand` | Auto (global + project) | `~/.autohand/config.json` (`$AUTOHAND_HOME/config.json` when set) · `.autohand/config.json` |
| [Memcode](memcode.md) | `memcode` | Auto (global only) | `~/.memcode/mcp.json` |
| [Trae](trae.md) | `trae` | Project auto · global manual | manual · `.trae/mcp.json` |
| [Aider](aider.md) | `aider` | Manual | Manual (no writable file) |
| [OpenHands](openhands.md) | `openhands` | Manual | Manual (no writable file) |
| [Gemini CLI](gemini-cli.md) | `gemini-cli` | Manual | Manual (no writable file) |
| [Docker Agent](docker-agent.md) | `docker-agent` | Manual | Manual (no writable file) |

## CLI and desktop app

```bash
# Configure (or follow the interactive client picker)
trace-mcp init --mcp-client <id>

# Project-scoped entry where the client supports a project file
trace-mcp init --scope project --mcp-client <id>

# Per-client status, repair, and disconnect
trace-mcp clients status --client <id>
trace-mcp clients update <id>
trace-mcp clients disconnect <id>
```

The desktop app’s **MCP Clients** tab shows every row above whether or not the
client is installed: installed clients are detected from their config file or
app presence, configured rows offer **Update**/**Disconnect**, unconfigured
automatic rows offer **Connect**, and manual rows offer **Set up manually…**
with the copyable snippet. Rows also name the pickup step (reload window,
restart session, restart app, or hot-reload) after a write.

## Pickup model

| Pickup | Clients |
|---|---|
| Hot-reload | Cline |
| Reload window | Windsurf, Continue, KiloCode, Antigravity, Kiro, Roo Code |
| Restart session | Claude Code, Claw Code, Codex, Hermes Agent, AMP, Factory Droid, Kimi, OpenCode, Orchestrator, Qwen Code, GitHub Copilot CLI, Auggie, Devin, OMP, Pi, Command Code, Amazon Q, MiMo Code, Grok CLI, Mistral Vibe, Goose, Crush, Muse Code, Mastra Code, Open Interpreter, Codewhale, Autohand Code, Memcode |
| Restart app | Claude Desktop, Cursor, Junie, MiniMax Code, Zed |
| No pickup (manual) | JetBrains AI Assistant, Warp, Trae (global), Aider, OpenHands, Gemini CLI, Docker Agent |

## Formats handled

- **Standard JSON / JSONC** `mcpServers`: Claude Code, Claw Code, Claude
  Desktop, Cursor, Windsurf, Continue, Junie, Cline, KiloCode, Antigravity,
  MiniMax Code, Kimi, Qwen Code, Copilot CLI, Kiro, Auggie, Devin, OMP, Pi,
  Command Code, Roo Code, Amazon Q, Trae, Mastra Code, Memcode.
- **Codewhale** — JSON `servers` map or its `mcpServers` alias (exactly one
  per file; the writer keeps the existing key, defaults to `servers`).
- **Autohand Code** — JSON `mcp.servers` array of `{ name, transport, command,
  args }` entries keyed by `name` (`transport: "stdio"`).
- **Factory Droid** — JSON `mcpServers` with `type: "stdio"` on the entry.
- **AMP** — JSONC with the literal dotted key `amp.mcpServers`.
- **Zed** — JSONC `context_servers` with `source: "custom"`.
- **OpenCode and MiMo Code** — JSONC `mcp.<name>` (v1) or
  `mcp.servers.<name>` (v2), preserving the shape the file already uses.
- **Codex, Grok CLI and Open Interpreter** — TOML `[mcp_servers.trace]`.
- **Mistral Vibe** — TOML `[[mcp_servers]]` with `name = "trace"` and
  `transport = "stdio"`.
- **Hermes Agent** — YAML `mcp_servers.trace`.
- **Goose** — YAML `extensions.trace` (`type: stdio`, `cmd`, `args`).
- **Crush** — legacy JSON `crush.json` top-level `mcp.trace`.
- **Muse Code** — JSON `mcpServers` with required root `schema_version: 1`.
- **Orchestrator** — daemon-managed connector through `ao connector add trace`.
