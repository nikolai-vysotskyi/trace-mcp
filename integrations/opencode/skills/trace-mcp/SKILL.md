---
name: trace-mcp
description: Use trace-mcp tools for code navigation, impact analysis, and framework-aware queries instead of native read/grep/glob. Activate whenever exploring, understanding, or modifying a codebase indexed by trace-mcp (MCP server `trace`).
---

# trace-mcp — Code Intelligence Routing (OpenCode)

## When to Use

Use for finding symbols/routes/components, understanding files/features before editing, impact ("what breaks"), call/data/request flows, and architecture/dead-code/test/security audits.

**Do not use** native `read`/`grep`/`glob` or shell `ls`/`find`/`cat`/`head`/`tail` for source code. Native tools are allowed for non-code files (`.md`, `.json`, `.yaml`, config) or a targeted pre-edit slice (`read` with `offset`/`limit`).

## Start of Session

For code-change/understand tasks, start with `get_task_context` (`task: "<user task text>"`) — relevant code in one call. `get_project_map` (`summary_only: true`) is only optional orientation or fallback when it returns nothing.

## Decision Matrix

| Task | Tool | Instead of |
|---|---|---|
| Find a symbol | `search` | `grep` |
| Understand a file | `get_outline` | `read` (full file) |
| Read one symbol | `get_symbol` | `read` (full file) |
| Multiple symbols + imports | `get_context_bundle` | chained `get_symbol` |
| What breaks if I change X | `get_change_impact` | guessing |
| Who calls this / what it calls | `get_call_graph` | `grep` |
| All usages | `find_usages` | `grep` |
| Implementations | `get_implementations` | `grep` / `ls` |
| Tests for a symbol/file | `get_tests_for` | `glob` + `grep` |
| Project overview | `get_project_map` | shell `ls`/`find` |
| Context for a task | `get_task_context` / `get_feature_context` | reading many files |
| HTTP request flow | `get_request_flow` | reading routes |
| DB model relationships | `get_model_context` | reading models/migrations |
| Component tree | `get_component_tree` | reading component files |
| Circular dependencies | `get_circular_imports` | manual tracing |
| Dead code / unused exports | `get_dead_code` (`mode: "exports_only"`) | `grep` |
| Complexity / hotspots | `get_complexity_report` / `get_risk_hotspots` | guessing |
| Env keys only | `get_env_vars` | `cat .env` |

In Code Mode call tools inside `execute`: `tools["trace"].get_outline({ path: "src/app.ts" })`.

## Token-Efficiency Rules

1. Batch independent calls with `batch({ calls: [{ tool: "get_outline", args: { path: "src/a.ts" } }, ...] })`.
2. Never read the same file twice; `get_outline` once, then `get_symbol`.
3. Prefer `get_context_bundle` over chained `get_symbol`.
4. Read-before-edit: `get_outline` for line ranges, then `read` only that range.
5. Do not delegate code exploration to subagents; use trace-mcp in the main conversation.

## Environment Variables

`get_env_vars` returns keys/types only, never values. Filter with `{ "pattern": "DB_" }`; redacted view with `{ "file": ".env", "redacted": true }`. Never read `.env` directly, dump `process.env`, or run a module to print it.

## After Editing

`register_edit` is optional: call it only if you will query the index again this session, prefer one batched call for multiple files; the daemon/watcher reindexes edits automatically when available. Review `_duplication_warnings`; do not re-read the file to verify.

## Before Creating Symbols

`check_duplication` with `{ name, kind }`.

## Health Checks (Once per Session)

`audit_config`, `self_audit`, `get_tech_debt`, `get_optimization_report`.

## Related Skills

`trace-mcp-refactoring`, `trace-mcp-codemod`, `trace-mcp-pre-commit`.
