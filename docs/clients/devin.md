---
title: "Devin CLI + trace-mcp — MCP setup and config path"
description: "Devin CLI + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Devin CLI

Devin CLI (Cognition). Standard mcpServers JSON in ~/.config/devin/mcp_config.json (%APPDATA%\devin on Windows) or .devin/mcp_config.json in a project.

## Setup

```bash
# Interactive (select Devin CLI in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client devin

# Project layer (writes .devin/mcp_config.json)
trace-mcp init --scope project --mcp-client devin
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/devin/mcp_config.json` (Windows: `%APPDATA%\devin\mcp_config.json`) | JSON `mcpServers` |
| Project | `.devin/mcp_config.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client devin` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect devin` removes both `trace` and the legacy `trace-mcp` key.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
