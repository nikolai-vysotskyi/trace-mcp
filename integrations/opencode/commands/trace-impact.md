---
description: Analyze what breaks if a symbol or file changes
---
Use trace-mcp to analyze the impact of changing: $ARGUMENTS

1. Call `trace_get_task_context` with `{ "task": "$ARGUMENTS", "mode": "pack" }` first (v2 Code Mode: `tools["trace"].get_task_context(...)` inside `execute`).
2. Answer from the pack; follow up with `trace_find_usages`, `trace_get_change_impact`, `trace_get_tests_for` and `trace_get_call_graph` only where the pack lacks detail.
3. Summarize affected files, callers, tests, and a risk level. Do not use native read/grep/glob or shell exploration for source; never read `.env` — use `trace_get_env_vars`.
