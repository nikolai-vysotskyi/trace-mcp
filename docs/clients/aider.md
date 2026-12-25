---
title: "Aider + trace-mcp — manual setup"
description: "Aider + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project config exists."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Aider

Aider has no native MCP client config — MCP support is an open feature request — so trace-mcp gives you the launcher command to bridge it rather than inventing a config file.

## Setup

trace-mcp does not write a config file for Aider. The desktop app’s **MCP Clients** row offers **Set up manually…** with copyable steps; the CLI reports the same row as `unmanageable`.

```text
Point an MCP bridge at: ~/.trace/bin/trace serve
```

Use the absolute launcher shim installed by `trace-mcp init` — `~/.trace/bin/trace` on macOS/Linux or `%USERPROFILE%\.trace\bin\trace.cmd` on Windows — not a bare `trace` from `PATH`.

## Verify, pick up, disconnect

- This client has no entry for trace-mcp to verify or remove; manage it in Aider’s own settings.

## Notes

- Aider has no native MCP client config; MCP support is an open feature request. trace-mcp gives you the launcher command instead of inventing a config file.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
