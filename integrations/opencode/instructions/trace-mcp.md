# trace-mcp Routing (OpenCode)

MCP server `trace` indexes this repo. Use it for **all** code exploration instead of native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find`.

Call trace tools via Code Mode `execute` (`tools["trace"].get_outline(...)`) or, in OpenCode 1.x, the flat `trace_*` tools.

Flow: `get_project_map { "summary_only": true }` -> `search` -> `get_outline` -> `get_symbol`; `get_context_bundle` for imported symbols; `get_task_context` for broad tasks; `batch({ calls: [{ tool: "get_outline", args: { path: "src/a.ts" } }] })` for parallel calls.

Rules:
1. Never use native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find` for source code.
2. Native tools are fine for non-code files (`.md`, `.json`, `.yaml`, config) and targeted pre-edit slices (`offset`/`limit`).
3. Never read `.env` files - use `get_env_vars` (keys only; `.env.example` is safe).
4. After editing a file, call `register_edit` with its path.
5. For "who calls X", "what breaks", or "which tests cover Y", call `find_usages`, `get_call_graph`, `get_change_impact`, or `get_tests_for` directly.
6. If trace-mcp is unavailable or errors, fall back to native tools.
