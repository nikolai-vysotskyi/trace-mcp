---
title: "Factory Droid + trace-mcp — MCP setup and config path"
description: "Factory Droid + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Factory Droid

Factory Droid CLI. Uses standard mcpServers JSON at ~/.factory/mcp.json or .factory/mcp.json; each entry must carry type: "stdio".

## Setup

```bash
# Interactive (select Factory Droid in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client factory-droid

# Project layer (writes .factory/mcp.json)
trace-mcp init --scope project --mcp-client factory-droid
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.factory/mcp.json` | JSON `mcpServers` with `type: "stdio"` per entry |
| Project | `.factory/mcp.json` | JSON `mcpServers` with `type: "stdio"` per entry |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client factory-droid` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect factory-droid` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Factory Droid requires `type: "stdio"` on each server entry; the writer adds it automatically.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
