#!/usr/bin/env bash
# trace-mcp-pack-latch v0.5.0
# trace-mcp PostToolUse hook for the trace MCP server.
#
# Job: remember the two one-shot moments of the pack workflow so the PreToolUse
# guard can stop the loop:
#
#   1. get_task_context(mode: "pack") returned a pack (JSON carries a 16-hex
#      `packId` and `verificationEnabled: true`). Record `.pack-done`. There is no pack-kind classification:
#      the guard then blocks every non-verify_patch tool call with one unified
#      note (answer from the pack, or call verify_patch for code changes) until
#      verify passes or the next user prompt resets the latch.
#      The pack response's `mode` (edit/create/understand) is deliberately
#      ignored: the server derives it from classify_intent, which is not an
#      edit-request classifier (e.g. "explain how add works" can classify as
#      edit). Edit intent only picks the soft prompt budget (UserPromptSubmit).
#   2. verify_patch returned ok:true AND applied:true. Record `.verify-applied`;
#      the guard then blocks everything except a corrective verify_patch.
#      Exhaustion or missing checks release only the matching pending pack.
#
# Writes only into the shared per-session state dir
#   ${TMPDIR:-/tmp}/trace-mcp-reads-<session_id>
# (same contract as .nav-streak / .nav-force). Never blocks; always exits 0.
#
# Opt-out: TRACE_MCP_PACK_LATCH_OFF=1

set -uo pipefail

if [[ "${TRACE_MCP_PACK_LATCH_OFF:-0}" == "1" ]]; then
  exit 0
fi

command -v jq >/dev/null 2>&1 || exit 0

INPUT=$(cat 2>/dev/null || true)
if [[ -z "$INPUT" ]]; then
  exit 0
fi

TOOL_NAME=$(printf '%s' "$INPUT" | jq -r '.tool_name // empty' 2>/dev/null || true)
case "$TOOL_NAME" in
  mcp__trace__*|mcp__trace-mcp__*|mcp__plugin_trace-mcp_trace__*) ;;
  *) exit 0 ;;
esac

SESSION_ID=$(printf '%s' "$INPUT" | jq -r '.session_id // "default"' 2>/dev/null || true)
SESSION_ID="${SESSION_ID:-default}"
READS_DIR="${TMPDIR:-/tmp}/trace-mcp-reads-${SESSION_ID}"
mkdir -p "$READS_DIR" 2>/dev/null || true
[[ -d "$READS_DIR" ]] || exit 0
PACK_DONE_FILE="$READS_DIR/.pack-done"

BARE="${TOOL_NAME##*__}"

# Extract the tool result as a top-level JSON object. MCP results arrive as a
# JSON string (sometimes nested under content[].text), so flatten strings from
# tool_response and take the last one that parses as an object. Never grep the
# text for "ok":true / "applied":true: verify_patch nests a per-check `ok` in
# its checks array, so a failed verification (top-level ok:false) contains
# "ok":true for the checks that passed and would latch as a success.
PAYLOAD=$(printf '%s' "$INPUT" | jq -c '
  if ((.tool_response | type) == "object")
     and ((.tool_response | has("ok")) or (.tool_response | has("packId")) or (.tool_response | has("applied")))
  then .tool_response
  else
    [(.tool_response // empty) | .. | strings]
    | map(fromjson? | select(type == "object"))
    | (.[-1] // empty)
  end
' 2>/dev/null || true)

emit_context() {
  local ctx="$1"
  jq -nc --arg ctx "$ctx" \
    '{hookSpecificOutput:{hookEventName:"PostToolUse",additionalContext:$ctx}}' 2>/dev/null || true
}

case "$BARE" in
  get_task_context)
    MODE=$(printf '%s' "$INPUT" | jq -r '(.tool_input // {}).mode // empty' 2>/dev/null || true)
    [[ "$MODE" == "pack" ]] || exit 0
    PACK_ID=""
    # A pack with no existing code (a guessed `files` path) answers nothing:
    # latching on it would block every way to find the real file.
    if [[ -n "$PAYLOAD" ]]; then
      PACK_ID=$(printf '%s' "$PAYLOAD" | jq -r '
        select(.verificationEnabled == true)
        | select(.mode == "create" or (.files // []) == [] or any(.files[]; .status == "existing"))
        | (.packId // .pack_id // "")
        | if type == "string" then . else "" end
      ' 2>/dev/null || true)
    fi
    if [[ "$PACK_ID" =~ ^[0-9a-fA-F]{8,}$ ]]; then
      printf '%s\n' "$PACK_ID" > "$PACK_DONE_FILE" 2>/dev/null || true
      rm -f "$READS_DIR/.pack-kind" "$READS_DIR/.latch-reminded" "$READS_DIR/.verify-applied" 2>/dev/null || true
      # One unified note: question → answer from the pack; code changes →
      # verify_patch (always allowed by the guard). No classification.
      emit_context '[trace-mcp guard] Pack delivered: core files in full, the methods they call and their routes under related. Question: if the pack holds the code that answers it, answer now without widening its scope. Code change: call verify_patch({pack_id, patch, apply_on_pass:true}) now; it may edit any project file. If code you must cite or edit is missing or truncated, look it up first, all in one turn (Read or Grep on one code file, get_symbol, search).'
    fi
    ;;
  verify_patch)
    OK="0"
    APPLIED="0"
    if [[ -n "$PAYLOAD" ]]; then
      OK=$(printf '%s' "$PAYLOAD" | jq -r 'if .ok == true then "1" else "0" end' 2>/dev/null || echo 0)
      APPLIED=$(printf '%s' "$PAYLOAD" | jq -r 'if .applied == true then "1" else "0" end' 2>/dev/null || echo 0)
    fi
    if [[ "$OK" == "1" && "$APPLIED" == "1" ]]; then
      : > "$READS_DIR/.verify-applied" 2>/dev/null || true
      rm -f "$READS_DIR/.latch-reminded" 2>/dev/null || true
      emit_context '[trace-mcp] verify_patch applied (ok:true). If the whole request is done, STOP and reply with a 2-line summary. If a part of it is missing, add it with verify_patch; it may edit any project file.'
    elif [[ "$OK" == "1" ]]; then
      emit_context '[trace-mcp] Checks passed but nothing was written. Call verify_patch once more with apply_on_pass:true.'
    elif [[ -f "$PACK_DONE_FILE" && -n "$PAYLOAD" ]]; then
      RECOVERY_ID=$(printf '%s' "$PAYLOAD" | jq -r '
        select(.ok == false and .applied == false and (.next == "exhausted" or .error == "no_checks"))
        | .packId | strings
      ' 2>/dev/null || true)
      if [[ -n "$RECOVERY_ID" && "$RECOVERY_ID" == "$(cat "$PACK_DONE_FILE" 2>/dev/null)" ]]; then
        rm -f "$PACK_DONE_FILE" 2>/dev/null &&
          emit_context '[trace-mcp] Verification cannot continue with this pack. Continue through the normal guard workflow and request a fresh pack if verification can be retried.'
      fi
    fi
    ;;
esac

exit 0
