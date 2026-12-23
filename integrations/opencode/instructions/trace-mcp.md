# trace-mcp Tool Routing (OpenCode)

trace-mcp is connected as the MCP server `trace`. Its tools are prefixed `trace_` (for example `trace_search`, `trace_get_outline`, `trace_get_task_context`). Use them for **any** code exploration instead of native `read`, `grep`, `glob`, or shell `cat`/`rg`/`find`.

Start a session with `trace_get_project_map` (`summary_only: true`) and use `trace_get_task_context` for broad tasks instead of reading many files.

| Task | trace tool | Instead of |
|------|------------|------------|
| Find a function / class / method | `trace_search` | `grep` |
| Understand a file before editing | `trace_get_outline` | `read` (full file) |
| Read one symbol's source | `trace_get_symbol` | `read` (full file) |
| Multiple symbols + shared imports | `trace_get_context_bundle` | chained `get_symbol` |
| What breaks if I change X | `trace_get_change_impact` | guessing |
| Who calls this / what does it call | `trace_get_call_graph` | `grep` |
| All usages of a symbol | `trace_find_usages` | `grep` |
| Implementations of an interface | `trace_get_implementations` | `grep` / `ls` |
| Tests for a symbol or file | `trace_get_tests_for` | `glob` + `grep` |
| Project overview | `trace_get_project_map` (`summary_only: true`) | shell `ls`/`find` |
| Context for a task | `trace_get_task_context` / `trace_get_feature_context` | reading many files |
| HTTP request flow | `trace_get_request_flow` | reading routes/controllers |
| DB model relationships | `trace_get_model_context` | reading models/migrations |
| Component tree | `trace_get_component_tree` | reading component files |
| Circular dependencies | `trace_get_circular_imports` | manual tracing |
| Dead code / unused exports | `trace_get_dead_code` (`mode: "exports_only"`) | `grep` |
| Project health / coverage gaps | `trace_self_audit` | manual inspection |
| List env keys (never values) | `trace_get_env_vars` | `cat .env` |

## Rules

1. **Never use native `read`, `grep`, `glob`, `list`, or shell `cat`/`rg`/`find` for source code** (`.ts`, `.tsx`, `.js`, `.jsx`, `.py`, `.php`, `.go`, `.rs`, `.java`, `.vue`, `.svelte`, etc.).
2. Native `read` / `grep` are fine for non-code files (`.md`, `.json`, `.yaml`, config) and for a targeted pre-edit slice (`offset`/`limit` on `read`).
3. **Never read `.env` files** — secrets leak into model context. Use `trace_get_env_vars` (keys and types only). Template files (`.env.example`, `.env.sample`) are safe.
4. After editing a file, call `trace_register_edit` with the file path to reindex it.
5. Use `trace_batch` when you need two or more independent tool calls.
6. When you load extra tools with `trace_load_tools`, they become available directly; `trace_batch` can also call any deferred tool by name.
7. For relationship questions ("who calls X", "what breaks if I change Y", "which tests cover Z"), call `trace_find_usages`, `trace_get_call_graph`, `trace_get_change_impact`, or `trace_get_tests_for` immediately.
8. If trace-mcp is unavailable or returns an error, fall back to native tools and check the MCP server in OpenCode. The plugin guard auto-degrades after repeated denials with no consultation.
