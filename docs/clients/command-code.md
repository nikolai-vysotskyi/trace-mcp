---
title: "Command Code + trace-mcp — MCP setup and config path"
description: "Command Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Command Code

Command Code CLI. Standard mcpServers JSON in ~/.commandcode/mcp.json; global only (its local .mcp.json is shared with other clients).

## Setup

```bash
# Interactive (select Command Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client command-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.commandcode/mcp.json` | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client command-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect command-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Global-only; its project `.mcp.json` is shared with other clients.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
