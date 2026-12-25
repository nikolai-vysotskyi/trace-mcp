---
title: "Mistral Vibe + trace-mcp — MCP setup and config path"
description: "Mistral Vibe + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Mistral Vibe

Mistral Vibe CLI. Appends a [[mcp_servers]] TOML table (name = "trace", transport = "stdio") to ~/.vibe/config.toml or .vibe/config.toml in a project.

## Setup

```bash
# Interactive (select Mistral Vibe in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client vibe

# Project layer (writes .vibe/config.toml)
trace-mcp init --scope project --mcp-client vibe
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.vibe/config.toml` (`$VIBE_HOME/config.toml` when set) | TOML `[[mcp_servers]]` array table with `name = "trace"`, `transport = "stdio"` |
| Project | `.vibe/config.toml` | TOML `[[mcp_servers]]` array table with `name = "trace"`, `transport = "stdio"` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client vibe` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect vibe` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Other `[[mcp_servers]]` entries and top-level settings are preserved; the trace block is replaced in place on update and removed on disconnect.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
