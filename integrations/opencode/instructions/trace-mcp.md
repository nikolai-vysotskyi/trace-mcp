# trace-mcp Routing (OpenCode)

MCP server `trace` indexes this repo. Use it for exploration instead of native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find`.

Code Mode: call `tools["trace"].<tool>(...)` in `execute`; v1: flat `trace_*`.

Flow: for code-change/understand tasks, start with `get_task_context { "task": "<user task text>" }`; then `get_outline` -> `get_symbol` as needed. `get_project_map { "summary_only": true }` only for optional orientation or if task context is empty. `get_context_bundle` for imports; `batch` for parallel calls.

Rules:
1. Never use native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find` on source code.
2. Native tools OK for non-code files (`.md`, `.json`, `.yaml`, config) and small pre-edit slices (`offset`/`limit`).
3. Never read `.env` files - use `get_env_vars` (keys only; `.env.example` is safe).
4. `register_edit` is optional: only if you will query the index again this session; prefer one batched call (daemon/watcher auto-reindexes when available).
5. For callers, impact, or tests, call `find_usages`, `get_call_graph`, `get_change_impact`, or `get_tests_for`.
6. If trace-mcp is unavailable/errors, fall back to native tools.
