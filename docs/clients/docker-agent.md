---
title: "Docker Agent + trace-mcp — manual setup"
description: "Docker Agent + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project config exists."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Docker Agent

Docker Agent. MCP servers live in an agent YAML under a top-level mcps: map (no shared user config file), so trace-mcp shows a paste-ready YAML block.

## Setup

trace-mcp does not write a config file for Docker Agent. The desktop app’s **MCP Clients** row offers **Set up manually…** with copyable steps; the CLI reports the same row as `unmanageable`.

```yaml
mcps:
  trace:
    command: ~/.trace/bin/trace
    args:
      - serve
```

Use the absolute launcher shim installed by `trace-mcp init` — `~/.trace/bin/trace` on macOS/Linux or `%USERPROFILE%\.trace\bin\trace.cmd` on Windows — not a bare `trace` from `PATH`.

## Verify, pick up, disconnect

- This client has no entry for trace-mcp to verify or remove; manage it in Docker Agent’s own settings.

## Notes

- Docker Agent declares MCP servers in an agent configuration YAML, not a global user file. Paste the `mcps` block into the agent config you use.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
