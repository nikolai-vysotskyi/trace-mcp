---
description: Load focused trace-mcp task context before starting work
---
Use trace-mcp to gather focused context for: $ARGUMENTS

1. If you have not oriented yet, call `trace_get_project_map` with `{ "summary_only": true }`.
2. Call `trace_get_task_context` with `{ "task": "$ARGUMENTS" }`.
3. Call `trace_get_feature_context` with `{ "description": "$ARGUMENTS" }` if the task spans a feature.

Summarize the relevant files, symbols, and risks. Do not use native read/grep/glob for source exploration; follow up with `trace_get_symbol` / `trace_get_outline` only where needed.
