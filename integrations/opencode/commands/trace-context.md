---
description: Load focused trace-mcp task context before starting work
---
Use trace-mcp for: $ARGUMENTS

1. FIRST call `trace_get_task_context` with `{ "task": "$ARGUMENTS", "mode": "pack", "token_budget": 8000 }` (v2 Code Mode: `tools.trace.get_task_context(...)` inside `execute`).
2. For code changes, write the complete change in ONE `trace_verify_patch` call: `{ "pack_id": "<packId>", "patch": { "files": { "path": "full content" }, "edits": [{ "file": "path", "old": "unique", "new": "replacement" }] }, "apply_on_pass": true }`. Fix only reported failures and retry (max `pack.maxAttempts`, default 3). Do not edit incrementally, run tests/lint in shell, call `register_edit`, or start with project_map/outline/search/read/grep/shell. Fetch a file/symbol only if `truncated:true` or the error says a file is missing.
3. `ok:true` + `applied:true` (`next:"done"`): STOP and reply with a 2-line summary. No tests, lint, shell, edits, or re-reads.
4. For comprehension tasks, answer from the pack; use `trace_search` / `trace_get_symbol` only if needed.
5. Never read `.env` — use `trace_get_env_vars`.
