---
title: "Windsurf + trace-mcp — MCP setup and config path"
description: "Windsurf + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Windsurf

Windsurf (Codeium) IDE. Current builds read ~/.codeium/windsurf/mcp_config.json; the older ~/.windsurf/mcp.json is still detected and edited when it is the file you already have.

## Setup

```bash
# Interactive (select Windsurf in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client windsurf

# Project layer (writes .windsurf/mcp.json)
trace-mcp init --scope project --mcp-client windsurf
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.codeium/windsurf/mcp_config.json` (preferred; legacy `~/.windsurf/mcp.json` is edited when that is the file you have) | JSON `mcpServers` |
| Project | `.windsurf/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client windsurf` (or the desktop app’s **MCP Clients** tab).
- Pickup: reload the client window to apply the change.
- Disconnect: `trace-mcp clients disconnect windsurf` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- trace-mcp picks the Codeium path when it exists; existing `~/.windsurf/mcp.json` installs keep working.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
