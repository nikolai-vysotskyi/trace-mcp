---
title: "Kiro + trace-mcp — MCP setup and config path"
description: "Kiro + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Kiro

Kiro IDE and CLI. Standard mcpServers JSON at ~/.kiro/settings/mcp.json or .kiro/settings/mcp.json in the workspace; supports disabled/autoApprove fields left to the client.

## Setup

```bash
# Interactive (select Kiro in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client kiro

# Project layer (writes .kiro/settings/mcp.json)
trace-mcp init --scope project --mcp-client kiro
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.kiro/settings/mcp.json` | JSON `mcpServers` |
| Project | `.kiro/settings/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client kiro` (or the desktop app’s **MCP Clients** tab).
- Pickup: reload the client window to apply the change.
- Disconnect: `trace-mcp clients disconnect kiro` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Kiro watches the workspace file and reloads changed servers; client-specific fields like `disabled`, `autoApprove` and `requestTimeout` are left untouched.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
