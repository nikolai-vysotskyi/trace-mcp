---
title: "Warp + trace-mcp — manual setup"
description: "Warp + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project config exists."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Warp

Warp terminal. MCP servers are configured in cloud-synced Warp Settings, so trace-mcp gives you a paste-ready JSON snippet (and notes Warp’s Claude Code inheritance option).

## Setup

trace-mcp does not write a config file for Warp. The desktop app’s **MCP Clients** row offers **Set up manually…** with copyable steps; the CLI reports the same row as `unmanageable`.

```json
{
  "mcpServers": {
    "trace": { "command": "~/.trace/bin/trace", "args": ["serve"] }
  }
}
```

Use the absolute launcher shim installed by `trace-mcp init` — `~/.trace/bin/trace` on macOS/Linux or `%USERPROFILE%\.trace\bin\trace.cmd` on Windows — not a bare `trace` from `PATH`.

## Verify, pick up, disconnect

- This client has no entry for trace-mcp to verify or remove; manage it in Warp’s own settings.

## Notes

- Open Settings → Agents → MCP servers → + Add and paste the snippet. Warp can also inherit trace from Claude Code through “File-based MCP servers”.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
