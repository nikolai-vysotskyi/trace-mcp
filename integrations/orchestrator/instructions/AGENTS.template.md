<!-- trace-mcp:orchestrator:start -->
## trace-mcp Code Intelligence

Trace-mcp is available through the Orchestrator **`trace`** connector. Prefer its tools over
`Read`/`Grep`/`Glob`/shell search for code exploration, symbol lookup, call graphs,
change impact, tests, and project health. Tool names start with the connector key; use the
exposed base tool names below.

- Start with `get_project_map` (`summary_only: true`), check `get_index_health`, and gather
  task context with `get_task_context` or `get_feature_context` instead of reading many files.
- Use `search` / `search_text` instead of Grep, `get_outline` + `get_symbol` instead of Read,
  `find_usages` / `get_call_graph` / `get_change_impact` instead of guessing, `get_tests_for`
  for tests, and `get_env_vars` (keys/types only) instead of dumping environment or `.env` values.
- Batch independent lookups with `batch`; combine symbols with `get_context_bundle`; avoid
  re-reading files you just edited; call `register_edit` after edits.
- The connector normally uses the lean `minimal` preset. If only `batch`/`load_tools`/
  `get_preset_info` are exposed (`router` preset), call `load_tools` and dispatch through `batch`.
- If no trace tool is visible, the connector is disabled, out of project scope, shadowed by a
  native MCP entry named `trace`, or this session started before the connector was added. Tell
  the user to run `ao connector test trace` and start/restart a session after it reports
  `connected`; do not store or request secrets.
<!-- trace-mcp:orchestrator:end -->
