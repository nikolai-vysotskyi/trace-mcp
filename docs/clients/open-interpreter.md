---
title: "Open Interpreter + trace-mcp — MCP setup and config path"
description: "Open Interpreter + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Open Interpreter

Open Interpreter CLI. Reads TOML [mcp_servers.trace] from ~/.openinterpreter/config.toml or .openinterpreter/config.toml in a trusted project.

## Setup

```bash
# Interactive (select Open Interpreter in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client open-interpreter

# Project layer (writes .openinterpreter/config.toml)
trace-mcp init --scope project --mcp-client open-interpreter
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.openinterpreter/config.toml` | TOML `[mcp_servers.trace]` |
| Project | `.openinterpreter/config.toml` | TOML `[mcp_servers.trace]` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client open-interpreter` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect open-interpreter` removes both `trace` and the legacy `trace-mcp` section.

## Notes

- The writer preserves other TOML keys and existing server sections; project entries include `cwd` pointing at the project root.
- Project configuration is read from trusted projects only, per Open Interpreter’s config documentation.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
