---
title: "AMP + trace-mcp — MCP setup and config path"
description: "AMP + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on AMP

Sourcegraph AMP coding agent. Stores MCP servers in its settings JSON/JSONC under the literal key amp.mcpServers; comments and formatting are preserved.

## Setup

```bash
# Interactive (select AMP in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client amp

# Project layer (writes .amp/settings.json (existing .jsonc edited in place))
trace-mcp init --scope project --mcp-client amp
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/amp/settings.json` (existing `settings.jsonc` edited in place) | JSONC `amp.mcpServers` (literal dotted key) |
| Project | `.amp/settings.json` (existing `.jsonc` edited in place) | JSONC `amp.mcpServers` (literal dotted key) |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client amp` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect amp` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Comments and formatting around the entry are preserved with `jsonc-parser`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
