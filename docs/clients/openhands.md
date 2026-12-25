---
title: "OpenHands + trace-mcp — manual setup"
description: "OpenHands + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project config exists."
updated: 2026-12-25
noindex: true
---

# trace-mcp on OpenHands

OpenHands keeps MCP servers in its own UI/settings store (Customize → MCP Servers), not a plain editable file; add the stdio server there with the shown command.

## Setup

trace-mcp does not write a config file for OpenHands. The desktop app’s **MCP Clients** row offers **Set up manually…** with copyable steps; the CLI reports the same row as `unmanageable`.

```text
Settings → MCP Servers → Add stdio server
Command: ~/.trace/bin/trace
Args: serve

{
  "mcpServers": {
    "trace": { "command": "~/.trace/bin/trace", "args": ["serve"] }
  }
}
```

Use the absolute launcher shim installed by `trace-mcp init` — `~/.trace/bin/trace` on macOS/Linux or `%USERPROFILE%\.trace\bin\trace.cmd` on Windows — not a bare `trace` from `PATH`.

## Verify, pick up, disconnect

- This client has no entry for trace-mcp to verify or remove; manage it in OpenHands’s own settings.

## Notes

- OpenHands keeps MCP servers in its own UI/settings store (`~/.openhands/settings.json` carries encrypted credentials), not a plain editable MCP file; add the stdio server in the UI.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
