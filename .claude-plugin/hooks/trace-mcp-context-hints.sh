#!/usr/bin/env bash
# Shared hint strings for the trace-mcp Claude Code plugin hooks.
# Sourced by the plugin-local hook wrappers; not referenced directly from
# hooks.json. Single-line, no double quotes or backslashes, so the strings can
# also be embedded in static JSON fallbacks without an escaping dependency.

TRACE_MCP_SESSION_HINT='[trace-mcp] Code question or edit: the first call is get_task_context with mode pack and the user request verbatim as task, before any search. Then answer from the pack or edit via verify_patch. search/get_outline/find_usages replace Read/grep; never re-read.'

TRACE_MCP_COMPACT_REMINDER='[trace-mcp] After compaction: call get_task_context in pack mode; do not re-read files.'

TRACE_MCP_GUARD_FALLBACK='[trace-mcp] Use trace tools for code: search, get_outline, get_symbol, find_usages, get_task_context.'
