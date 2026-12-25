---
title: "Claude Desktop + trace-mcp — MCP setup and config path"
description: "Claude Desktop + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Claude Desktop

The Claude desktop app (macOS/Windows). Reads claude_desktop_config.json at launch and rewrites the file while running, so quit it before init updates anything.

## Setup

```bash
# Interactive (select Claude Desktop in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client claude-desktop
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | macOS: `~/Library/Application Support/Claude/claude_desktop_config.json` · Windows: `%APPDATA%\Claude\claude_desktop_config.json` | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client claude-desktop` (or the desktop app’s **MCP Clients** tab).
- Pickup: restart the application to apply the change.
- Disconnect: `trace-mcp clients disconnect claude-desktop` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Claude.app rewrites this file while running and drops foreign keys, so quit Claude.app completely before `trace-mcp init` or `trace-mcp clients update`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
