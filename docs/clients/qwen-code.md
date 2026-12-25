---
title: "Qwen Code + trace-mcp — MCP setup and config path"
description: "Qwen Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Qwen Code

Alibaba Qwen Code CLI. Standard mcpServers JSON in ~/.qwen/settings.json for every project or .qwen/settings.json inside a project.

## Setup

```bash
# Interactive (select Qwen Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client qwen-code

# Project layer (writes .qwen/settings.json)
trace-mcp init --scope project --mcp-client qwen-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.qwen/settings.json` | JSON `mcpServers` |
| Project | `.qwen/settings.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client qwen-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect qwen-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- Existing JSON or JSONC settings are preserved (comments are not written back). Untrusted folders skip MCP until approved in Qwen Code.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
