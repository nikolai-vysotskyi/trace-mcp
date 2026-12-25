---
title: "Auggie + trace-mcp — MCP setup and config path"
description: "Auggie + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Auggie

Augment Code CLI (Auggie). Standard mcpServers JSON in ~/.augment/settings.json or .augment/settings.json in a project.

## Setup

```bash
# Interactive (select Auggie in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client auggie

# Project layer (writes .augment/settings.json)
trace-mcp init --scope project --mcp-client auggie
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.augment/settings.json` | JSON `mcpServers` |
| Project | `.augment/settings.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client auggie` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect auggie` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Augment Code CLI (`auggie`) checks the entry with `/mcp`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
