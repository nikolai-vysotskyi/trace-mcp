---
title: "Crush + trace-mcp — MCP setup and config path"
description: "Crush + trace-mcp: automatic MCP setup, config paths, pickup steps, verification and one-command disconnect. Works with trace-mcp init."
updated: 2026-12-25
noindex: true
---

# trace-mcp on Crush

Charm Crush. trace-mcp edits the still-supported legacy JSON crush.json (mcp map) at ~/.config/crush/crush.json or .crush.json/crush.json in a project; Bash crushrc is left alone.

## Setup

```bash
# Interactive (select Crush in the prompt)
trace-mcp init

# Or non-interactive
trace-mcp init --mcp-client crush

# Project layer (writes .crush.json (preferred when present) or crush.json)
trace-mcp init --scope project --mcp-client crush
```

## Config paths and format

| Scope | Path | Format |
|---|---|---|
| Global | `~/.config/crush/crush.json` | JSON `mcp.trace` (`type: "stdio"`, `command`, `args`) |
| Project | `.crush.json` (preferred when present) or `crush.json` | JSON `mcp.trace` (`type: "stdio"`, `command`, `args`) |

## Verify, pick up, disconnect

- Status: `trace-mcp clients status --client crush` (or the desktop app’s **MCP Clients** tab).
- Pickup: start a new agent session (or restart the current one) to apply the change.
- Disconnect: `trace-mcp clients disconnect crush` removes both `trace` and the legacy `trace-mcp` key.

## Notes

- trace-mcp edits the still-supported legacy JSON config. Crush’s primary Bash `crushrc` and `.crushrc` are deliberately left alone rather than rewritten.

## Related

- [All supported MCP clients](index.md)
- [MCP client configuration](../configuration.md#supported-mcp-clients)
- [What `trace-mcp init` installs](../what-trace-init-installs.md)
