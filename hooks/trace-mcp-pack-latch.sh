#!/usr/bin/env bash
# trace-mcp-pack-latch v0.5.0
# trace-mcp PostToolUse hook for the trace MCP server.
#
# Job: tell the model what to do with the result, and tell the PreToolUse guard
# that a pack was delivered (`.pack-done`), which opens native tools.
#
#   get_task_context(mode: "pack"): answer from it or call verify_patch; or edit
#   natively when no check could judge the edit; or search when the named files
#   do not exist.
#   verify_patch: finish when applied; edit natively when it cannot be verified.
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
    [[ -n "$PAYLOAD" ]] || exit 0
    PACK_ID=$(printf '%s' "$PAYLOAD" | jq -r '(.packId // .pack_id // "") | strings' 2>/dev/null || true)
    [[ "$PACK_ID" =~ ^[0-9a-fA-F]{8,}$ ]] || exit 0
    printf '%s\n' "$PACK_ID" > "$PACK_DONE_FILE" 2>/dev/null || true
    # One note per case; the guard itself never blocks after a pack.
    case "$(printf '%s' "$PAYLOAD" | jq -r '
      if .mode != "create" and (.files // []) != [] and all(.files[]; .status != "existing") then "nofile"
      elif .verificationEnabled == true then "ready" else "nocheck" end
    ' 2>/dev/null)" in
      nofile) emit_context '[trace-mcp guard] None of the files you named exist. Find the right one with search or Grep; Read and Grep are open now.' ;;
      ready) emit_context '[trace-mcp guard] Pack delivered: core files in full, the methods they call and their routes under related. Question: if the pack holds the code that answers it, answer now without widening its scope. Code change: call verify_patch({pack_id, patch, apply_on_pass:true}) now; it may edit other source files too. If code you must cite or edit is missing or truncated, look it up in one turn; Read and Grep are open now.' ;;
      nocheck) emit_context '[trace-mcp guard] Pack delivered. This project has no check that could verify an edit to these files, so make the change with Edit, not verify_patch. Read and Grep are open now.' ;;
    esac
    ;;
  verify_patch)
    [[ -n "$PAYLOAD" ]] || exit 0
    # Top-level fields only: a failed result nests "ok":true for passed checks.
    case "$(printf '%s' "$PAYLOAD" | jq -r '
      if .ok == true and .applied == true then "applied"
      elif .ok == true then "passed"
      elif .ok == false and .applied == false and (.next == "exhausted" or .error == "no_checks") then "stuck"
      else "" end
    ' 2>/dev/null)" in
      applied) emit_context '[trace-mcp] verify_patch applied (ok:true). If the whole request is done, reply with a 2-line summary now.' ;;
      passed) emit_context '[trace-mcp] Checks passed but nothing was written. Call verify_patch once more with apply_on_pass:true.' ;;
      stuck) emit_context '[trace-mcp] This patch cannot be verified here and nothing was changed. Make the change with Edit instead.' ;;
    esac
    ;;
esac

exit 0
