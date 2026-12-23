#!/usr/bin/env bash
# Shared hint strings for the trace-mcp Claude Code plugin hooks.
# Sourced by the plugin-local hook wrappers; not referenced directly from
# hooks.json. Single-line, no double quotes or backslashes, so the strings can
# also be embedded in static JSON fallbacks without an escaping dependency.

TRACE_MCP_SESSION_HINT='[trace-mcp routing] Map before reading: get_project_map {summary_only:true} -> get_task_context -> get_outline -> get_symbol or get_context_bundle. Batch independent calls; never re-read a file; use get_change_impact / get_call_graph / get_tests_for for who-calls / what-breaks / tests. Keep Read/Grep for non-code or targeted pre-edit reads; call register_edit after edits.'

TRACE_MCP_COMPACT_REMINDER='[trace-mcp] Preserve the session snapshot in the compaction summary. After compaction, do not re-read files from scratch: call get_session_snapshot, then get_task_context / get_outline / get_symbol; call register_edit after edits.'

TRACE_MCP_GUARD_FALLBACK='[trace-mcp] Prefer trace tools over Read/Grep/Glob/Bash for code exploration: search, get_outline, get_symbol, find_usages, get_change_impact, get_tests_for. Keep native tools for non-code and targeted pre-edit reads.'
