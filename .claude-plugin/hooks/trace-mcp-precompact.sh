#!/usr/bin/env bash
# trace-mcp plugin PreCompact hook (plugin-local wrapper).
#
# Claude Code discards JSON `systemMessage` on PreCompact; plain stdout is the
# channel that becomes compaction instructions. This wrapper runs the shared
# trace-mcp-precompact.sh (session snapshot + guard-state GC), converts its
# systemMessage snapshot to plain text, and prepends a concise post-compaction
# routing reminder. Output is capped under Claude Code's 10,000-character
# additional-context budget. Always exits 0.
#
# Opt-outs:
#   TRACE_MCP_PLUGIN_HINTS_OFF=1 — keep the snapshot, drop the reminder

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_HOOK="$SCRIPT_DIR/../../hooks/trace-mcp-precompact.sh"

# shellcheck source=./trace-mcp-context-hints.sh
source "$SCRIPT_DIR/trace-mcp-context-hints.sh" 2>/dev/null || true

INPUT=$(cat 2>/dev/null || true)

ROOT_SNAPSHOT=""
if [[ -f "$ROOT_HOOK" ]]; then
  ROOT_OUT=$(printf '%s' "$INPUT" | bash "$ROOT_HOOK" 2>/dev/null || true)
  if [[ -n "$ROOT_OUT" ]] && command -v jq >/dev/null 2>&1; then
    ROOT_SNAPSHOT=$(printf '%s' "$ROOT_OUT" | jq -r '.systemMessage // empty' 2>/dev/null || true)
  fi
fi

REMINDER=""
if [[ "${TRACE_MCP_PLUGIN_HINTS_OFF:-0}" != "1" ]]; then
  REMINDER="${TRACE_MCP_COMPACT_REMINDER:-}"
fi

if [[ -z "$ROOT_SNAPSHOT" && -z "$REMINDER" ]]; then
  exit 0
fi

if [[ -n "$ROOT_SNAPSHOT" && -n "$REMINDER" ]]; then
  OUT="${REMINDER}"$'\n\n'"${ROOT_SNAPSHOT}"
elif [[ -n "$REMINDER" ]]; then
  OUT="$REMINDER"
else
  OUT="$ROOT_SNAPSHOT"
fi

# Claude Code caps additionalContext / PreCompact instructions at 10k chars.
if [[ ${#OUT} -gt 9500 ]]; then
  OUT="${OUT:0:9500}"
fi

printf '%s\n' "$OUT"
exit 0
