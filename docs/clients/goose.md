---
title: "Goose + trace-mcp — MCP setup and config path"
description: "Goose + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Goose

Block Goose. Declares MCP servers under extensions: in ~/.config/goose/config.yaml (%APPDATA%\Block\goose on Windows); user-level only.

## Setup

```bash
# Interactive (select Goose in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client goose
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/goose/config.yaml` (Windows: `%APPDATA%\Block\goose\config\config.yaml`) | YAML `extensions.trace` (`type: stdio`, `cmd`, `args`, `enabled`, `timeout`) |
| Project | — (global only) | YAML `extensions.trace` (`type: stdio`, `cmd`, `args`, `enabled`, `timeout`) |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client goose` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect goose` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Goose uses `extensions:`, not `mcpServers`; the rest of the YAML document and comments are preserved via the YAML Document API.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
