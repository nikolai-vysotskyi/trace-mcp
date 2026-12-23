#!/usr/bin/env bash
# trace-mcp plugin PreToolUse guard (plugin-local wrapper).
#
# Delegates to the shared trace-mcp-guard.sh so plugin installs and
# `trace-mcp init` share one routing/enforcement implementation for
# Read|Grep|Glob|Bash|Agent (Read/Grep/Glob/Bash routing, .env secret rules,
# Agent(Explore) guard). If the shared script is absent, emits a concise
# allow-with-hint routing message instead of blocking. Always exits 0.
#
# Opt-outs:
#   TRACE_MCP_GUARD_OFF=1          — handled by the shared guard; this wrapper
#                                    still delegates, so the shared opt-out wins.
#   TRACE_MCP_PLUGIN_HINTS_OFF=1   — drop the fallback hint when the shared
#                                    guard is unavailable.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_HOOK="$SCRIPT_DIR/../../hooks/trace-mcp-guard.sh"

# shellcheck source=./trace-mcp-context-hints.sh
source "$SCRIPT_DIR/trace-mcp-context-hints.sh" 2>/dev/null || true

INPUT=$(cat 2>/dev/null || true)

if [[ -f "$ROOT_HOOK" ]]; then
  # Preserve the shared guard's stdout (deny JSON / additionalContext / empty
  # allow) verbatim. It degrades allow-with-warning on its own failures.
  ROOT_OUT=$(printf '%s' "$INPUT" | bash "$ROOT_HOOK" 2>/dev/null || true)
  if [[ -n "$ROOT_OUT" ]]; then
    printf '%s\n' "$ROOT_OUT"
  fi
  exit 0
fi

if [[ "${TRACE_MCP_PLUGIN_HINTS_OFF:-0}" == "1" ]]; then
  exit 0
fi

FALLBACK="${TRACE_MCP_GUARD_FALLBACK:-[trace-mcp] Prefer trace tools over Read/Grep/Glob/Bash for code exploration: search, get_outline, get_symbol, find_usages, get_change_impact, get_tests_for.}"

# Static JSON fallback: the hint has no quotes or backslashes by design.
printf '{"hookSpecificOutput":{"hookEventName":"PreToolUse","additionalContext":"%s"}}\n' "$FALLBACK"

exit 0
