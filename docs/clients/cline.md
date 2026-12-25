---
title: "Cline + trace-mcp — MCP setup and config path"
description: "Cline + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Cline

Cline VS Code extension. Reads mcp_settings.json from VS Code’s globalStorage (saoudrizwan.claude-dev); global only, and hot-reloads on change.

## Setup

```bash
# Interactive (select Cline in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client cline
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | VS Code `User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client cline` (or the desktop app’s **MCP Clients** tab).
- Pickup: this client hot-reloads the config; no restart is needed.
- Disconnect: `trace-mcp clients disconnect cline` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Global-only (VS Code extension globalStorage). Cline watches the file and hot-reloads changed servers itself.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
