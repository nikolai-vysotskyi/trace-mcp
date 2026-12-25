---
title: "Kimi Code CLI + trace-mcp — MCP setup and config path"
description: "Kimi Code CLI + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Kimi Code CLI

Moonshot Kimi Code CLI. Standard mcpServers JSON at ~/.kimi/mcp.json; global only.

## Setup

```bash
# Interactive (select Kimi Code CLI in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client kimi
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.kimi/mcp.json` | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client kimi` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect kimi` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Global-only.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
