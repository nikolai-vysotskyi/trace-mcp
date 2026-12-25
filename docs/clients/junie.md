---
title: "Junie + trace-mcp — MCP setup and config path"
description: "Junie + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Junie

JetBrains Junie coding agent. Reads its own mcp/mcp.json under ~/.junie or the project’s .junie directory.

## Setup

```bash
# Interactive (select Junie in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client junie

# Project layer (writes .junie/mcp/mcp.json)
trace-mcp init --scope project --mcp-client junie
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.junie/mcp/mcp.json` | JSON `mcpServers` |
| Project | `.junie/mcp/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client junie` (or the desktop app’s **MCP Clients** tab).
- Pickup: restart the application to apply the change.
- Disconnect: `trace-mcp clients disconnect junie` removes both `trace` and the legacy `trace-mcp` key.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
