---
name: trace-mcp
description: Code navigation, impact, and one-shot delegated edits via trace-mcp instead of native read/grep/glob (MCP server `trace`).
---

# trace-mcp — OpenCode

## Default one-shot flow (code changes)

1. FIRST `get_task_context({ "task": "<user task text>", "mode": "pack", "token_budget": 8000 })`. Never start with project_map/outline/search/get_symbol/read/grep/shell.
2. Read the pack (`packId`, allowed `files` with content, `checks`, `maxAttempts`, `patchContract`). Next response: complete change in ONE `verify_patch({ "pack_id": "<packId>", "patch": { "files": {"path":"full content"}, "edits": [{"file","old","new"}] }, "apply_on_pass": true })` call with ALL new files from `pack.files`. Build file content there; no signature lookups.
3. `ok:false`: fix only reported check failures, retry `verify_patch` (max `pack.maxAttempts`, default 3). `error` (validation/stale): fix patch. Fetch a file/symbol only if `truncated:true` or error says missing file.
4. `ok:true` + `applied:true` (`next:"done"`): STOP immediately and reply with a 2-line summary. No tests, lint, shell, edits, re-reads, self-review. Never edit incrementally or call `register_edit`.

**Comprehension:** call pack mode and answer from it; follow up only if a requested fact is missing. No verify. Be terse; write the patch directly.
**Greenfield/empty repo:** pack proposes allowed files (default `index.html`/`style.css`/`app.js`); ONE `verify_patch` call must include ALL new files from `pack.files` with `apply_on_pass: true`.
**Fallback (no `verify_patch`):** `get_task_context` -> `get_outline` -> `get_symbol`/`search`; `batch` for parallel calls; `get_project_map` (`summary_only:true`) only if empty; `register_edit` optional only if querying the index again (watcher auto-reindexes).

## Code Mode / tools

Inside `execute`: `tools.trace.get_task_context({ "task": "...", "mode": "pack" })` and `tools.trace.verify_patch({ ... })` (generic `tools.trace.<tool>(args)`). v1 flat: `trace_get_task_context`, `trace_verify_patch`, `trace_get_outline`, `trace_search`. `Promise.allSettled([...])` is fine.

| Task | Tool | Instead of |
|---|---|---|
| Find symbol | `search` | `grep` |
| File structure / symbol | `get_outline` / `get_symbol` | `read` |
| Symbols + imports | `get_context_bundle` | chained `get_symbol` |
| Callers / what calls | `get_call_graph` | `grep` |
| What breaks | `get_change_impact` | guessing |
| Usages / implementations | `find_usages` / `get_implementations` | `grep`/`ls` |
| Tests / project map | `get_tests_for` / `get_project_map` (`summary_only`) | `glob`+`grep`/`ls` |
| Flows / models / components | `get_request_flow` / `get_model_context` / `get_component_tree` | reading files |
| Dead code / cycles | `get_dead_code` / `get_circular_imports` | `grep`/tracing |
| Env keys only | `get_env_vars` | `cat .env` |

## Rules

- Native `read`/`grep`/`glob`/`list`/shell only for non-code files (`.md`,`.json`,`.yaml`, config) or targeted pre-edit slices (`offset`/`limit`). Never read `.env` directly, dump `process.env`, or run a module to print it; use `get_env_vars` (keys only; filter `{ "pattern": "DB_" }`).
- Do not read files twice; `get_outline` then `get_symbol`; prefer `get_context_bundle`; `batch` independent calls.
- Do not delegate code exploration to subagents; keep it in the main conversation.
- Before new symbols `check_duplication` (`{name, kind}`).
- Once per session: `audit_config`, `self_audit`, `get_tech_debt`, `get_optimization_report`.
- Related: `trace-mcp-refactoring`, `trace-mcp-codemod`, `trace-mcp-pre-commit`.
