#!/usr/bin/env bash
# trace-mcp plugin SessionStart hook (plugin-local wrapper).
#
# Calls the shared trace-mcp-session-start.sh for the compact project wake-up
# context (~300 tokens) and merges a one-paragraph routing/context-budget hint.
# Falls back to the hint alone when the shared script or jq is unavailable.
# Never blocks session start; always exits 0.
#
# Opt-outs:
#   TRACE_MCP_SESSION_START_OFF=1  — disable the whole SessionStart hook
#   TRACE_MCP_PLUGIN_HINTS_OFF=1   — keep the wake-up, drop the routing hint

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_HOOK="$SCRIPT_DIR/../../hooks/trace-mcp-session-start.sh"

# shellcheck source=./trace-mcp-context-hints.sh
source "$SCRIPT_DIR/trace-mcp-context-hints.sh" 2>/dev/null || true

INPUT=$(cat 2>/dev/null || true)

if [[ "${TRACE_MCP_SESSION_START_OFF:-0}" == "1" ]]; then
  exit 0
fi

HINT="${TRACE_MCP_SESSION_HINT:-}"
if [[ "${TRACE_MCP_PLUGIN_HINTS_OFF:-0}" == "1" ]]; then
  HINT=""
fi

ROOT_CTX=""
if [[ -f "$ROOT_HOOK" ]] && command -v jq >/dev/null 2>&1; then
  ROOT_OUT=$(printf '%s' "$INPUT" | bash "$ROOT_HOOK" 2>/dev/null || true)
  if [[ -n "$ROOT_OUT" ]]; then
    ROOT_CTX=$(printf '%s' "$ROOT_OUT" | jq -r '.hookSpecificOutput.additionalContext // empty' 2>/dev/null || true)
  fi
fi

CTX="$ROOT_CTX"
if [[ -n "$HINT" ]]; then
  if [[ -n "$CTX" ]]; then
    CTX="${CTX}"$'\n'"${HINT}"
  else
    CTX="$HINT"
  fi
fi

if [[ -z "$CTX" ]]; then
  exit 0
fi

if command -v jq >/dev/null 2>&1; then
  jq -n --arg ctx "$CTX" '{
    hookSpecificOutput: {
      hookEventName: "SessionStart",
      additionalContext: $ctx
    }
  }'
else
  # Static JSON fallback: the hint has no quotes or backslashes by design.
  if [[ -n "$HINT" ]]; then
    printf '{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":"%s"}}\n' "$HINT"
  fi
fi

exit 0
