---
title: "KiloCode + trace-mcp — MCP setup and config path"
description: "KiloCode + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on KiloCode

Kilo Code legacy VS Code extension. Uses mcp_settings.json in VS Code globalStorage (kilocode.kilo-code); the newer Kilo CLI has a different config that trace-mcp does not write.

## Setup

```bash
# Interactive (select KiloCode in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client kilocode
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | VS Code `User/globalStorage/kilocode.kilo-code/settings/mcp_settings.json` | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client kilocode` (or the desktop app’s **MCP Clients** tab).
- Pickup: reload the client window to apply the change.
- Disconnect: `trace-mcp clients disconnect kilocode` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Targets the legacy Kilo Code VS Code extension config only; the newer Kilo CLI uses a different file trace-mcp does not write.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
