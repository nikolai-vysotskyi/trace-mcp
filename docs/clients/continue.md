---
title: "Continue + trace-mcp — MCP setup and config path"
description: "Continue + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Continue

Continue IDE extension and CLI. Keeps MCP servers in mcpServers/mcp.json under ~/.continue or .continue.

## Setup

```bash
# Interactive (select Continue in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client continue

# Project layer (writes .continue/mcpServers/mcp.json)
trace-mcp init --scope project --mcp-client continue
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.continue/mcpServers/mcp.json` | JSON `mcpServers` |
| Project | `.continue/mcpServers/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client continue` (or the desktop app’s **MCP Clients** tab).
- Pickup: reload the client window to apply the change.
- Disconnect: `trace-mcp clients disconnect continue` removes both `trace` and the legacy `trace-mcp` key.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
