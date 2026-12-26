#!/usr/bin/env bash
# trace-mcp-post-tool v0.1.0 (Codex plugin)
# Codex PostToolUse hook: record when a task pack was delivered and when a
# verify_patch applied successfully, so the PreToolUse guard can enforce the
# post-pack stop (answer from the pack / one verify_patch) and the post-apply
# latch.
#
# Codex sends hook_event_name="PostToolUse", session_id, tool_name, tool_input
# and tool_response. Nested code-mode calls (mcp__trace__*) fire their own
# events. Output is intentionally empty: state lives in the per-session guard
# dir shared with trace-mcp-guard.sh and trace-mcp-user-prompt-submit.sh.
#
# Soft budget: ~50ms, no CLI calls. Never blocks a tool call.
set -uo pipefail

if [[ "${TRACE_MCP_POST_TOOL_OFF:-0}" == "1" ]]; then
  exit 0
fi

INPUT=$(cat 2>/dev/null || true)
[[ -n "$INPUT" ]] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

SESSION_ID=$(printf '%s' "$INPUT" | jq -r '.session_id // "default"' 2>/dev/null)
SESSION_ID="${SESSION_ID:-default}"
TOOL_NAME=$(printf '%s' "$INPUT" | jq -r '.tool_name // empty' 2>/dev/null)
[[ -n "$TOOL_NAME" ]] || exit 0

BASE="${TOOL_NAME##*__}"
case "$BASE" in
  get_task_context|batch|verify_patch) ;;
  *) exit 0 ;;
esac

READS_DIR="${TMPDIR:-/tmp}/trace-mcp-reads-${SESSION_ID}"
mkdir -p "$READS_DIR" 2>/dev/null || exit 0

RESP=$(printf '%s' "$INPUT" | jq -r 'if .tool_response == null then "" elif (.tool_response | type) == "string" then .tool_response else (.tool_response | tojson) end' 2>/dev/null)
[[ -n "$RESP" ]] || RESP="$INPUT"

PACK_DONE_FILE="$READS_DIR/.pack-done"
PACK_KIND_FILE="$READS_DIR/.pack-kind"
VERIFY_APPLIED_FILE="$READS_DIR/.verify-applied"
EDIT_INTENT_FILE="$READS_DIR/.edit-intent"

# Pack delivered → JSON contains "packId":"<8+ hex>" (also matches escaped
# quotes inside a batch response string). Mark the first pack of a prompt.
if printf '%s' "$RESP" | grep -qE '\\?"packId\\?"[[:space:]]*:[[:space:]]*\\?"[0-9a-fA-F]{8,}\\?"'; then
  if [[ ! -f "$PACK_DONE_FILE" ]]; then
    if [[ -f "$EDIT_INTENT_FILE" ]]; then
      echo "patch" > "$PACK_KIND_FILE" 2>/dev/null || true
    else
      echo "answer" > "$PACK_KIND_FILE" 2>/dev/null || true
    fi
    : > "$PACK_DONE_FILE" 2>/dev/null || true
  fi
  rm -f "$READS_DIR/.pack-pending" 2>/dev/null || true
fi

# verify_patch applied to the workspace → ok:true + applied:true. Latch it so
# the guard stops the session from spending more tools.
if printf '%s' "$RESP" | grep -qE '\\?"applied\\?"[[:space:]]*:[[:space:]]*true' \
   && printf '%s' "$RESP" | grep -qE '\\?"ok\\?"[[:space:]]*:[[:space:]]*true'; then
  : > "$VERIFY_APPLIED_FILE" 2>/dev/null || true
  rm -f "$READS_DIR/.pack-pending" 2>/dev/null || true
fi

exit 0
