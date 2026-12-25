---
title: "Mastra Code + trace-mcp — MCP setup and config path"
description: "Mastra Code + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Mastra Code

Mastra Code CLI. Standard mcpServers JSON in ~/.mastracode/mcp.json for every project or .mastracode/mcp.json in a project (the highest-priority files in its MCP lookup).

## Setup

```bash
# Interactive (select Mastra Code in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client mastra-code

# Project layer (writes .mastracode/mcp.json)
trace-mcp init --scope project --mcp-client mastra-code
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.mastracode/mcp.json` | JSON `mcpServers` |
| Project | `.mastracode/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client mastra-code` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect mastra-code` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- `.mastracode/mcp.json` is the highest-priority project MCP file in Mastra Code’s documented lookup; it also reads `.mcp.json` at the project root and a Claude Code / Codex global fallback when enabled.
- Entries carry no `cwd`; the client launches the server in its own workspace.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
