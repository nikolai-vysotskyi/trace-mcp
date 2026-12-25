---
title: "Muse Code + trace-mcp — MCP setup and config path"
description: "Muse Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Muse Code

Meta Muse Code. Writes canonical mcpServers into ~/.config/muse/settings.json and keeps the required schema_version: 1 root key; user-level only.

## Setup

```bash
# Interactive (select Muse Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client muse
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/muse/settings.json` (`$XDG_CONFIG_HOME/muse/settings.json`) | JSON `mcpServers` + required root `schema_version: 1` |
| Project | — (global only) | JSON `mcpServers` + required root `schema_version: 1` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client muse` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect muse` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Adds `schema_version: 1` when missing (Muse Code requires it) and migrates a legacy `mcp_servers` trace entry to canonical `mcpServers`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
