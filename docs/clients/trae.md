---
title: "Trae + trace-mcp — project setup and manual global setup"
description: "Trae + trace-mcp: manual setup steps, paste-ready snippet and where the MCP entry belongs. No file is written unless a supported project config exists."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Trae

Trae IDE. Official docs document a project-level .trae/mcp.json (mcpServers); no global config file path is published, so global setup is manual and project scope is one click.

## Setup

Global setup is manual (no user-level path is published). Project setup writes `.trae/mcp.json`:

```bash
# Interactive (select Trae in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client trae

# Project layer (writes .trae/mcp.json)
trace-mcp init --scope project --mcp-client trae
```

## Manual global setup

Settings → MCP → + Add → Command: `~/.trace/bin/trace`, Args: `serve`

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | — (manual only) | JSON `mcpServers` |
| Project | `.trae/mcp.json` | JSON `mcpServers` |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --scope project --client trae` once the project file exists.
- Disconnect: `trace-mcp clients disconnect --scope project trae` removes the project entry.

## Notes

- Trae’s official docs document the project `.trae/mcp.json`; no user-level config path is published, so the global row is manual and project scope is one-click (enable project MCP in Trae).

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
