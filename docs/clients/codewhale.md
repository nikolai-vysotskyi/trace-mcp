---
title: "Codewhale + trace-mcp — MCP setup and config path"
description: "Codewhale + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Codewhale

Codewhale CLI. Writes ~/.codewhale/mcp.json or a trusted project’s .codewhale/mcp.json, keeping whichever server key (servers or mcpServers) the file already uses and never both.

## Setup

```bash
# Interactive (select Codewhale in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client codewhale

# Project layer (writes .codewhale/mcp.json)
trace-mcp init --scope project --mcp-client codewhale
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.codewhale/mcp.json` (`$CODEWHALE_MCP_CONFIG` / `$DEEPSEEK_MCP_CONFIG` when set; legacy `~/.deepseek/mcp.json` when present) | JSON `servers` or its `mcpServers` alias |
| Project | `.codewhale/mcp.json` (trusted workspace) | JSON `servers` or its `mcpServers` alias |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client codewhale` (or the desktop app’s **MCP Clients** tab).
- Pickup: run `/mcp reload` in the Codewhale TUI, or start a new session; headless runtimes need a restart.
- Disconnect: `trace-mcp clients disconnect codewhale` removes both `trace` and the legacy `trace-mcp` entry from whichever server key holds it.

## Notes

- Codewhale documents `servers` and its `mcpServers` alias as alternatives and requires exactly one of the two keys per file. The writer keeps the key the file already uses, defaults to `servers` for a fresh file, and clears a duplicate trace entry from the alias.
- Project files are read only from trusted workspaces; entries carry no `cwd`.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
