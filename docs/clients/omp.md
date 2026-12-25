---
title: "OMP + trace-mcp — MCP setup and config path"
description: "OMP + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on OMP

Oh My Pi (omp) coding agent. Standard mcpServers JSON in ~/.omp/agent/mcp.json or .omp/mcp.json in a project.

## Setup

```bash
# Interactive (select OMP in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client omp

# Project layer (writes .omp/mcp.json)
trace-mcp init --scope project --mcp-client omp
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.omp/agent/mcp.json` | JSON `mcpServers` |
| Project | `.omp/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client omp` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect omp` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Oh My Pi can also read other tools’ project configs; trace-mcp writes its own `.omp/mcp.json`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
