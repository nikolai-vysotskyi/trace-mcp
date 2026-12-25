---
title: "Grok CLI + trace-mcp — MCP setup and config path"
description: "Grok CLI + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Grok CLI

Grok Build CLI (xAI). Reads TOML [mcp_servers.trace] from ~/.grok/config.toml or .grok/config.toml in a project.

## Setup

```bash
# Interactive (select Grok CLI in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client grok

# Project layer (writes .grok/config.toml)
trace-mcp init --scope project --mcp-client grok
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.grok/config.toml` | TOML `[mcp_servers.trace]` |
| Project | `.grok/config.toml` | TOML `[mcp_servers.trace]` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client grok` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect grok` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Grok Build CLI loads the same `[mcp_servers.<name>]` table shape as Codex.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
