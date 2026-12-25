---
title: "GitHub Copilot CLI + trace-mcp — MCP setup and config path"
description: "GitHub Copilot CLI + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on GitHub Copilot CLI

GitHub Copilot CLI. Reads mcpServers from ~/.copilot/mcp-config.json (or $COPILOT_HOME/mcp-config.json); global only here, and project .mcp.json is shared with other clients.

## Setup

```bash
# Interactive (select GitHub Copilot CLI in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client copilot-cli
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.copilot/mcp-config.json` (`$COPILOT_HOME/mcp-config.json` when set) | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client copilot-cli` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect copilot-cli` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Global-only here; Copilot CLI also reads a project `.mcp.json`, which is shared with Claude Code.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
