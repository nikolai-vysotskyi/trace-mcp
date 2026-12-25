---
title: "Hermes Agent + trace-mcp — MCP setup and config path"
description: "Hermes Agent + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Hermes Agent

Hermes Agent. Reads the YAML mcp_servers map from ~/.hermes/config.yaml (or $HERMES_HOME/config.yaml); user-level only.

## Setup

```bash
# Interactive (select Hermes Agent in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client hermes
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.hermes/config.yaml` (`$HERMES_HOME/config.yaml` when set) | YAML `mcp_servers.trace` |
| Project | — (global only) | YAML `mcp_servers.trace` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client hermes` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect hermes` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- User-level only; the entry includes generous `timeout`/`connect_timeout` defaults because first-boot indexing can be slow.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
