#!/usr/bin/env bash
# trace-mcp-pack-latch v0.1.0
# trace-mcp PostToolUse hook for the trace MCP server.
#
# Job: remember the two one-shot moments of the pack workflow so the PreToolUse
# guard can stop the loop:
#
#   1. get_task_context(mode: "pack") returned a pack (JSON carries a 16-hex
#      `packId` and a `mode`: edit/create/understand). Record `.pack-done` and
#      the pack kind from that authoritative `mode` (edit/create → `edit`,
#      understand → `answer`), falling back to the prompt `.edit-intent` only
#      when the payload carries no mode. The guard then blocks every
#      non-verify_patch tool call until verify passes (or the next user prompt
#      resets the latch).
#   2. verify_patch returned ok:true AND applied:true. Record `.verify-applied`;
#      the guard then blocks everything except a corrective verify_patch.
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
    if [[ -n "$PAYLOAD" ]]; then
      PACK_ID=$(printf '%s' "$PAYLOAD" | jq -r '
        (.packId // .pack_id // "")
        | if type == "string" then . else "" end
      ' 2>/dev/null || true)
    fi
    if [[ "$PACK_ID" =~ ^[0-9a-fA-F]{8,}$ ]]; then
      # The pack's own `mode` is authoritative: edit/create → the model must
      # write via verify_patch; understand → answer from the pack. Fall back
      # to the prompt heuristic only when the payload carries no mode.
      PACK_MODE=""
      if [[ -n "$PAYLOAD" ]]; then
        PACK_MODE=$(printf '%s' "$PAYLOAD" | jq -r '(.mode // "") | if type == "string" then . else "" end' 2>/dev/null || true)
      fi
      case "$PACK_MODE" in
        edit|create) KIND="edit" ;;
        understand) KIND="answer" ;;
        *)
          KIND="answer"
          if [[ -f "$READS_DIR/.edit-intent" ]]; then
            _ei=$(head -n1 "$READS_DIR/.edit-intent" 2>/dev/null | tr -d ' \t\r\n')
            [[ "$_ei" == "1" ]] && KIND="edit"
          fi
          ;;
      esac
      printf '%s\n' "$KIND" > "$READS_DIR/.pack-kind" 2>/dev/null || true
      : > "$READS_DIR/.pack-done" 2>/dev/null || true
      rm -f "$READS_DIR/.verify-applied" 2>/dev/null || true
      if [[ "$KIND" == "edit" ]]; then
        emit_context '[trace-mcp] Pack delivered. Call verify_patch({pack_id, patch, apply_on_pass:true}) with the patch now; native read/edit is blocked.'
      else
        emit_context '[trace-mcp] Pack delivered. Answer now from the pack; no more tool calls.'
      fi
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
      emit_context '[trace-mcp] verify_patch applied (ok:true). STOP: reply with a 2-line summary; do not call any more tools.'
    elif [[ "$OK" == "1" ]]; then
      emit_context '[trace-mcp] Checks passed but nothing was written. Call verify_patch once more with apply_on_pass:true.'
    fi
    ;;
esac

exit 0
