---
name: trace-mcp
description: Use the trace-mcp connector for code navigation, context gathering and change-impact analysis in Orchestrator sessions instead of Read/Grep/Glob/shell search.
---

# trace-mcp in Orchestrator

You are working in an Orchestrator (AO) session. Orchestrator registers trace-mcp once as the **`trace` connector** and gives it to every new session; the user's agent config files are not rewritten. Tool names start with the connector key, so in this session each base tool below may appear with a harness-specific prefix (for example `mcp__trace__search` or `trace_search`). Match on the base name and call the tool that is actually exposed.

If no trace tool is visible, the connector was disabled, scoped to other projects, shadowed by a native MCP entry with the same name, or the session started before the connector was added. Keep working with the tools you have and tell the user to run `ao connector test trace` and start/restart a session after it reports `connected`.

## Start of a session

1. Call `get_project_map` with `summary_only: true` to orient yourself.
2. Call `get_index_health` once to confirm the project is indexed.
3. For a concrete task, call `get_task_context` with a short natural-language description before reading files.

## Routing — use the trace tool instead of native exploration

| Task | Tool | Instead of |
|---|---|---|
| Find a symbol by name | `search` | Grep |
| Full-text / comment search | `search_text` | Grep |
| Understand a file before editing | `get_outline` | Read (whole file) |
| Read one symbol's source | `get_symbol` | Read (whole file) |
| Several symbols sharing imports | `get_context_bundle` | chained `get_symbol` |
| Feature / task context pack | `get_task_context` or `get_feature_context` | reading many files |
| Who calls this / what does it call | `get_call_graph` | Grep |
| All usages of a symbol | `find_usages` | Grep |
| What breaks if I change X | `get_change_impact` | guessing |
| Tests for a symbol or file | `get_tests_for` | Glob + Grep |
| Implementations of an interface | `get_implementations` | directory search |
| Dead code / unused exports | `get_dead_code` | Grep for unused |
| Circular imports | `get_circular_imports` | manual tracing |
| Env keys and config shape | `get_env_vars` (keys and types only) | printing env or `cat .env` |
| Project health / coverage gaps | `self_audit` / `get_coverage_report` | manual inspection |

Use native file tools only for non-code files (`.md`, `.json`, `.yaml`, configs) or immediately before editing a known line range. Never dump environment variables or read `.env` values for discovery; `get_env_vars` is safe and redacted.

## Token efficiency

- **Batch independent calls** with `batch`:
  ```
  batch({ calls: [
    { tool: "get_outline", args: { path: "src/a.ts" } },
    { tool: "get_outline", args: { path: "src/b.ts" } },
    { tool: "search", args: { query: "handleRequest", kind: "function" } }
  ]})
  ```
- **Read before edit**: `get_outline` → `Read` only the target line range → edit. Do not re-read the file to verify an edit the Edit tool confirmed.
- **After editing a file** call `register_edit` with its path instead of a full `reindex`.
- **Before creating a symbol** call `check_duplication` with its name and kind.
- **Do not delegate code exploration to a subagent** in a fresh context; use trace tools in this conversation.

## Presets in Orchestrator

The connector normally runs the `minimal` preset. If the user configured a leaner preset (`router`), only meta tools such as `batch`, `load_tools` and `get_preset_info` are advertised: call `load_tools` to see available tool names and invoke deferred tools through `batch`. Call `get_preset_info` if you are unsure which preset is active; do not assume a tool is missing just because it is deferred. When a tool is deferred, one `load_tools` call is cheaper than falling back to file reads.

## Decisions and session state

- Store durable project decisions with `remember_decision`; look them up with `query_decisions` before re-deciding an architectural question; use `invalidate_decision` when a decision is superseded.
- For multi-step work, use the state tools if the preset advertises them; otherwise keep the plan concise in the conversation.
- Call `get_optimization_report` if you notice repeated reads or grep usage — it shows missed trace-mcp opportunities for this session.
