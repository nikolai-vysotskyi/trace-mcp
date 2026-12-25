---
title: "Amazon Q Developer CLI + trace-mcp — MCP setup and config path"
description: "Amazon Q Developer CLI + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Amazon Q Developer CLI

Amazon Q Developer CLI. Standard mcpServers JSON in ~/.aws/amazonq/mcp.json or .amazonq/mcp.json inside a project.

## Setup

```bash
# Interactive (select Amazon Q Developer CLI in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client amazon-q

# Project layer (writes .amazonq/mcp.json)
trace-mcp init --scope project --mcp-client amazon-q
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.aws/amazonq/mcp.json` | JSON `mcpServers` |
| Project | `.amazonq/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client amazon-q` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect amazon-q` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Amazon Q Developer CLI also stores per-agent `mcpServers` under `~/.aws/amazonq/cli-agents/`; trace-mcp writes the shared config only.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
