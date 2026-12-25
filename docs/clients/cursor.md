---
title: "Cursor + trace-mcp — MCP setup and config path"
description: "Cursor + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Cursor

Cursor IDE. Reads mcpServers from .cursor/mcp.json in the project or ~/.cursor/mcp.json for every project; restart Cursor after a change.

## Setup

```bash
# Interactive (select Cursor in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client cursor

# Project layer (writes .cursor/mcp.json)
trace-mcp init --scope project --mcp-client cursor
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.cursor/mcp.json` | JSON `mcpServers` |
| Project | `.cursor/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client cursor` (or the desktop app’s **MCP Clients** tab).
- Pickup: restart the application to apply the change.
- Disconnect: `trace-mcp clients disconnect cursor` removes both `trace` and the legacy `trace-mcp` key.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
