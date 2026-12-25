---
title: "MiMo Code + trace-mcp — MCP setup and config path"
description: "MiMo Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on MiMo Code

Xiaomi MiMo Code CLI (OpenCode fork). JSONC mimocode.json(c) with an mcp map, under ~/.config/mimocode or .mimocode in a project.

## Setup

```bash
# Interactive (select MiMo Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client mimo-code

# Project layer (writes .mimocode/mimocode.jsonc (or .json))
trace-mcp init --scope project --mcp-client mimo-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/mimocode/mimocode.jsonc` (or `.json`) | JSONC `mcp.<name>` / `mcp.servers.<name>` (OpenCode-fork shape) |
| Project | `.mimocode/mimocode.jsonc` (or `.json`) | JSONC `mcp.<name>` / `mcp.servers.<name>` (OpenCode-fork shape) |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client mimo-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect mimo-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Follows OpenCode’s schema: an existing v2 `mcp.servers` object gets the entry under `mcp.servers.trace`; otherwise v1 `mcp.trace` is written.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
