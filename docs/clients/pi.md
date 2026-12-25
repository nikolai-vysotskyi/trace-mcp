---
title: "Pi + trace-mcp — MCP setup and config path"
description: "Pi + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Pi

Pi coding agent. Standard mcpServers JSON in ~/.pi/agent/mcp.json or .pi/mcp.json in a trusted project.

## Setup

```bash
# Interactive (select Pi in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client pi

# Project layer (writes .pi/mcp.json)
trace-mcp init --scope project --mcp-client pi
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.pi/agent/mcp.json` | JSON `mcpServers` |
| Project | `.pi/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client pi` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect pi` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Project entries are read by Pi after project trust.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
