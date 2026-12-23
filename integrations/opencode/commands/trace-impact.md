---
description: Analyze what breaks if a symbol or file changes
---
Use trace-mcp to analyze the impact of changing: $ARGUMENTS

1. Locate the target with `trace_search` (`{ "query": "$ARGUMENTS" }`).
2. Call `trace_get_change_impact` and `trace_find_usages` for the symbol.
3. Call `trace_get_tests_for` to list covering tests, and `trace_get_call_graph` when callers need tracing.

Summarize affected files, callers, tests, and a risk level. Do not use native grep/read/glob for source exploration.
