---
title: "Gemini CLI + trace-mcp — manual setup"
description: "Gemini CLI + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project config exists."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Gemini CLI

Legacy Google Gemini CLI. Deprecated in favour of Antigravity (same ~/.gemini area); trace-mcp deliberately stopped writing it in TRA-1931, so this row is manual-only.

## Setup

trace-mcp does not write a config file for Gemini CLI. The desktop app’s **MCP Clients** row offers **Set up manually…** with copyable steps; the CLI reports the same row as `unmanageable`.

```json
{
  "mcpServers": {
    "trace": { "command": "~/.trace/bin/trace", "args": ["serve"] }
  }
}
```

Use the absolute launcher shim installed by `trace-mcp init` — `~/.trace/bin/trace` on macOS/Linux or `%USERPROFILE%\.trace\bin\trace.cmd` on Windows — not a bare `trace` from `PATH`.

## Verify, pick up, disconnect

- This client has no entry for trace-mcp to verify or remove; manage it in Gemini CLI’s own settings.

## Notes

- Google deprecated Gemini CLI in favour of Antigravity. trace-mcp stopped writing `~/.gemini/settings.json` in TRA-1931; use the Antigravity entry (`~/.gemini/config/mcp_config.json`). If you still run Gemini CLI, paste the snippet into `~/.gemini/settings.json` yourself.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
