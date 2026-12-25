---
title: "Memcode + trace-mcp — MCP setup and config path"
description: "Memcode + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Memcode

Memcode CLI. Reads standard mcpServers JSON from ~/.memcode/mcp.json; user-level only here because its project .mcp.json is shared with other clients.

## Setup

```bash
# Interactive (select Memcode in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client memcode
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.memcode/mcp.json` | JSON `mcpServers` |
| Project | — (global only; Memcode’s project `.mcp.json` is shared with other clients) | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client memcode` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect memcode` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Memcode stores its user scope in `~/.memcode/mcp.json`; its local scope lives under `projects` in that same file and its project scope is the repo-root `.mcp.json` shared with other clients, so trace-mcp writes the user-level file only.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
