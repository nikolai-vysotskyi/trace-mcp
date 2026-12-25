---
title: "Roo Code + trace-mcp — MCP setup and config path"
description: "Roo Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Roo Code

Roo Code VS Code extension (Cline fork). Reads mcp_settings.json from VS Code globalStorage (rooveterinaryinc.roo-cline) or .roo/mcp.json in a project.

## Setup

```bash
# Interactive (select Roo Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client roo-code

# Project layer (writes .roo/mcp.json)
trace-mcp init --scope project --mcp-client roo-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | VS Code `User/globalStorage/rooveterinaryinc.roo-cline/settings/cline_mcp_settings.json` (existing `mcp_settings.json` is edited when present) | JSON `mcpServers` |
| Project | `.roo/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client roo-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: reload the client window to apply the change.
- Disconnect: `trace-mcp clients disconnect roo-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Roo Code is a Cline fork and keeps a similar globalStorage filename; trace-mcp prefers the documented `cline_mcp_settings.json` and falls back to an existing `mcp_settings.json`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
