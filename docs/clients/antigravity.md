---
title: "Antigravity + trace-mcp — MCP setup and config path"
description: "Antigravity + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Antigravity

Google Antigravity IDE/CLI. Shares ~/.gemini/config/mcp_config.json with the agy CLI; the deprecated Gemini CLI settings.json is never read or written.

## Setup

```bash
# Interactive (select Antigravity in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client antigravity
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.gemini/config/mcp_config.json` | JSON `mcpServers` |
| Project | — (global only) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client antigravity` (or the desktop app’s **MCP Clients** tab).
- Pickup: reload the client window to apply the change.
- Disconnect: `trace-mcp clients disconnect antigravity` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Shared with the `agy` CLI. The deprecated Gemini CLI `~/.gemini/settings.json` is deliberately never read or written (TRA-1931).

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
