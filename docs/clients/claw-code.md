---
title: "Claw Code + trace-mcp — MCP setup and config path"
description: "Claw Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Claw Code

Claude Code-compatible coding agent that keeps its config in ~/.claw. Shares the Claude-style hooks, levels and tool prefix.

## Setup

```bash
# Interactive (select Claw Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client claw-code

# Project layer (writes .claw.json)
trace-mcp init --scope project --mcp-client claw-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.claw/settings.json` | JSON `mcpServers` |
| Project | `.claw.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client claw-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect claw-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Shares the Claude-style guard hooks, enforcement levels and `trace` tool prefix.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
