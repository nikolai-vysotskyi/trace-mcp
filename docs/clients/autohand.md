---
title: "Autohand Code + trace-mcp — MCP setup and config path"
description: "Autohand Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Autohand Code

Autohand Code CLI. Stores MCP servers as entries in mcp.servers in ~/.autohand/config.json (or $AUTOHAND_HOME/config.json) or .autohand/config.json in a project.

## Setup

```bash
# Interactive (select Autohand Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client autohand

# Project layer (writes .autohand/config.json)
trace-mcp init --scope project --mcp-client autohand
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.autohand/config.json` (`$AUTOHAND_HOME/config.json` when set) | JSON `mcp.servers` array keyed by `name` |
| Project | `.autohand/config.json` | JSON `mcp.servers` array keyed by `name` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client autohand` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect autohand` removes both the `trace` and legacy `trace-mcp` array entries.

## Notes

- Writes `{ "name": "trace", "transport": "stdio", "command": "<launcher>", "args": ["serve"] }` into `mcp.servers`, preserving other servers and the rest of `config.json` (including `mcp.enabled`).
- Entries carry no `cwd`; the documented fields are `name`, `transport`, `command`, `args`, `env`, `headers` and `autoConnect`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
