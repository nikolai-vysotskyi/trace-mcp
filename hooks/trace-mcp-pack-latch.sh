#!/usr/bin/env bash
# trace-mcp-pack-latch v0.1.0
# trace-mcp PostToolUse hook for the trace MCP server.
#
# Job: remember the two one-shot moments of the pack workflow so the PreToolUse
# guard can stop the loop:
#
#   1. get_task_context(mode: "pack") returned a pack (JSON carries a 16-hex
#      `packId`). Record `.pack-done` and whether this prompt asked for a
#      change (`.edit-intent` → pack kind `edit`) or only an answer (`answer`).
#      The guard then blocks every non-verify_patch tool call until verify
#      passes (or the next user prompt resets the latch).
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

# Flatten every string inside tool_response (plain text, {content:[{text}]},
# or a JSON string) into one blob we can grep. Payloads are never printed.
RESP=$(printf '%s' "$INPUT" | jq -r '[(.tool_response // empty) | .. | strings] | join("\n")' 2>/dev/null \
  | sed 's/\\"/"/g' 2>/dev/null || true)

emit_context() {
  local ctx="$1"
  jq -nc --arg ctx "$ctx" \
    '{hookSpecificOutput:{hookEventName:"PostToolUse",additionalContext:$ctx}}' 2>/dev/null || true
}

case "$BARE" in
  get_task_context)
    MODE=$(printf '%s' "$INPUT" | jq -r '(.tool_input // {}).mode // empty' 2>/dev/null || true)
    [[ "$MODE" == "pack" ]] || exit 0
    # Any 8+ lowercase hex string under a packId key (Claude/pack JSON uses the
    # camelCase `packId`; tolerate snake_case too).
    if printf '%s' "$RESP" | grep -qE '"(packId|pack_id)"?[[:space:]]*:[[:space:]]*"[0-9a-f]{8,}"'; then
      KIND="answer"
      if [[ -f "$READS_DIR/.edit-intent" ]]; then
        _ei=$(head -n1 "$READS_DIR/.edit-intent" 2>/dev/null | tr -d ' \t\r\n')
        [[ "$_ei" == "1" ]] && KIND="edit"
      fi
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
    OK_LINE=$(printf '%s' "$RESP" | grep -cE '"ok"[[:space:]]*:[[:space:]]*true' 2>/dev/null || true)
    APPLIED_LINE=$(printf '%s' "$RESP" | grep -cE '"applied"[[:space:]]*:[[:space:]]*true' 2>/dev/null || true)
    if [[ "${OK_LINE:-0}" -gt 0 && "${APPLIED_LINE:-0}" -gt 0 ]]; then
      : > "$READS_DIR/.verify-applied" 2>/dev/null || true
      emit_context '[trace-mcp] verify_patch applied (ok:true). STOP: reply with a 2-line summary; do not call any more tools.'
    elif [[ "${OK_LINE:-0}" -gt 0 ]]; then
      emit_context '[trace-mcp] Checks passed but nothing was written. Call verify_patch once more with apply_on_pass:true.'
    fi
    ;;
esac

exit 0
