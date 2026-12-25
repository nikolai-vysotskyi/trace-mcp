---
title: "JetBrains AI Assistant + trace-mcp — manual setup"
description: "JetBrains AI Assistant + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project…"
updated: 2026-12-25
noindex: true
---

# trace-mcp on JetBrains AI Assistant

JetBrains IDE AI Assistant. MCP servers live in the IDE’s own XML settings, so trace-mcp shows the exact settings path and commands to add instead of editing IDE internals.

## Setup

trace-mcp does not write a config file for JetBrains AI Assistant. The desktop app’s **MCP Clients** row offers **Set up manually…** with copyable steps; the CLI reports the same row as `unmanageable`.

```text
Settings → Tools → AI Assistant → MCP → Add → Command: `~/.trace/bin/trace`, Args: `serve`
```

Use the absolute launcher shim installed by `trace-mcp init` — `~/.trace/bin/trace` on macOS/Linux or `%USERPROFILE%\.trace\bin\trace.cmd` on Windows — not a bare `trace` from `PATH`.

## Verify, pick up, disconnect

- This client has no entry for trace-mcp to verify or remove; manage it in JetBrains AI Assistant’s own settings.

## Notes

- The IDE owns its XML settings (`mcpServer.xml`); trace-mcp shows the exact settings path instead of editing IDE internals. If Claude Desktop is also configured, use “Import from Claude” in the AI Assistant MCP settings.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
