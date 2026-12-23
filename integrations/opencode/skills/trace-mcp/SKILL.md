---
name: trace-mcp
description: Use trace-mcp tools for code navigation, impact analysis, and framework-aware queries instead of native read/grep/glob. Activate whenever exploring, understanding, or modifying a codebase indexed by trace-mcp (MCP server `trace`).
---

# trace-mcp — Code Intelligence Routing (OpenCode)

trace-mcp exposes a framework-aware dependency graph. When the `trace_*` MCP tools are available, they are almost always cheaper and more accurate than native `read`, `grep`, `glob`, or shell `cat`/`rg`/`find`.

## When to Use

Activate whenever you need to:
- Find a function, class, method, route, component, or any symbol
- Understand a file, module, or feature before editing
- Determine what breaks if you change something
- Trace a request flow, call graph, or data flow
- Audit architecture, dead code, tests, or security

**Do not use** `read`, `grep`, `glob`, or shell `ls`/`find`/`cat`/`head`/`tail` for exploring source code (`.ts`, `.js`, `.py`, `.php`, `.go`, `.rs`, `.vue`, `.svelte`, etc.). Native tools stay allowed only for non-code files (`.md`, `.json`, `.yaml`, configs) or immediately before an `edit` on a known file (use `read` with `offset`/`limit`).

## Start of Session

1. `trace_get_project_map` with `summary_only: true` — orient yourself to the project structure.
2. `trace_get_task_context` with `task: "<natural-language description>"` — gather relevant code in one call instead of chaining `search` → `get_symbol` → `read`.

## Decision Matrix

| Task | trace-mcp tool | Instead of |
|---|---|---|
| Find a symbol by name | `trace_search` | `grep` |
| Understand a file before editing | `trace_get_outline` | `read` (full file) |
| Read one symbol's source | `trace_get_symbol` | `read` (full file) |
| Multiple symbols + shared imports | `trace_get_context_bundle` | chained `get_symbol` |
| What breaks if I change X | `trace_get_change_impact` | guessing |
| Who calls this / what does it call | `trace_get_call_graph` | `grep` |
| All usages of a symbol | `trace_find_usages` | `grep` |
| Implementations of an interface | `trace_get_implementations` | `grep` / `ls` |
| Classes implementing X | `trace_search` with `implements` filter | `grep` |
| Tests for a symbol or file | `trace_get_tests_for` | `glob` + `grep` |
| Project overview | `trace_get_project_map` (`summary_only: true`) | shell `ls`/`find` |
| Context for a task | `trace_get_task_context` / `trace_get_feature_context` | reading many files |
| HTTP request flow | `trace_get_request_flow` | reading route/controller files |
| DB model relationships | `trace_get_model_context` | reading model + migrations |
| Component tree | `trace_get_component_tree` | reading component files |
| Circular dependencies | `trace_get_circular_imports` | manual tracing |
| Dead code / dead exports | `trace_get_dead_code` (`mode: "exports_only"`) | `grep` for unused |
| Complexity / hotspots | `trace_get_complexity_report` / `trace_get_risk_hotspots` | guessing |
| List env keys / config | `trace_get_env_vars` (keys + types only, never values) | `cat .env` |

## Environment Variables (Safe Path)

- "list env keys / what config exists" → `trace_get_env_vars`. Returns keys plus inferred types/formats only — never values.
- `trace_get_env_vars { "pattern": "DB_" }` filters by key prefix.
- `trace_get_env_vars { "file": ".env", "redacted": true }` gives a redacted per-file view.
- **Never** `cat` or read `.env` files directly, dump `process.env`/`os.environ`, or import a module to print it. Secrets would leak into model context.

## Token-Efficiency Rules

1. **Batch independent queries** with `trace_batch`:
   ```
   trace_batch({ calls: [
     { tool: "get_outline", args: { path: "src/foo.ts" } },
     { tool: "get_outline", args: { path: "src/bar.ts" } },
     { tool: "search",      args: { query: "handleRequest", kind: "function" } }
   ]})
   ```
2. **Never read the same file twice.** Use `get_outline` once, then `get_symbol` for specific pieces.
3. **Prefer `get_context_bundle`** over chained `get_symbol` calls.
4. **Read-before-edit:** call `get_outline` first to find the line range, then `read` only that range (`offset` + `limit`). Never read a 500-line file to edit 5 lines.
5. **Do not delegate code exploration to subagents**; use trace-mcp tools in the main conversation.

## After Editing a File

- Call `trace_register_edit` with the edited `file_path` to reindex just that file. This is much lighter than a full `reindex`.
- If the response includes `_duplication_warnings`, review the referenced symbols — you may be duplicating existing logic.
- Do **not** re-read the file to "verify" the edit.

## Before Creating New Symbols

- Call `trace_check_duplication` with `{ name, kind }` to verify no similar symbol exists.

## Health Checks (Once Per Session)

- `trace_audit_config` — stale references in AGENTS.md / config
- `trace_self_audit` — dead exports, untested code, hotspots
- `trace_get_tech_debt` — per-module tech-debt grades
- `trace_get_optimization_report` — repeated reads, shell grep usage, missed trace opportunities

## Related Skills

- `trace-mcp-refactoring` — safe refactoring workflow (risk assessment → rename → impact check)
- `trace-mcp-codemod` — bulk mechanical changes via `apply_codemod`
- `trace-mcp-pre-commit` — security, quality-gate, and antipattern checks before commit
