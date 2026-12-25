---
title: "Zed + trace-mcp — MCP setup and config path"
description: "Zed + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Zed

Zed editor. Keeps MCP servers under context_servers (not mcpServers) in settings.json, with entries stamped source: "custom".

## Setup

```bash
# Interactive (select Zed in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client zed

# Project layer (writes .zed/settings.json)
trace-mcp init --scope project --mcp-client zed
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/zed/settings.json` (Windows: `%APPDATA%\Zed\settings.json`) | JSONC `context_servers.trace` with `source: "custom"` |
| Project | `.zed/settings.json` | JSONC `context_servers.trace` with `source: "custom"` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client zed` (or the desktop app’s **MCP Clients** tab).
- Pickup: restart the application to apply the change.
- Disconnect: `trace-mcp clients disconnect zed` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Zed uses `context_servers`, not `mcpServers`. Comments and the rest of the editor config survive the write.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
