---
title: "MiniMax Code + trace-mcp — MCP setup and config path"
description: "MiniMax Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on MiniMax Code

MiniMax Code CLI. Standard mcpServers JSON in ~/.minimax/mcp.json (legacy ~/.mavis paths are read when present); global only.

## Setup

```bash
# Interactive (select MiniMax Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client minimax-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.minimax/mcp.json` (already-existing `~/.minimax/mcp/mcp.json` or `~/.mavis/...` files are edited where they live) | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client minimax-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: restart the application to apply the change.
- Disconnect: `trace-mcp clients disconnect minimax-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Global-only; MiniMax Code writes its own project `.mcp.json`, which is shared with Claude Code.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
