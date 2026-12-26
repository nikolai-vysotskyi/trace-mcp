#!/usr/bin/env bash
# trace-mcp-post-tool v0.3.0 (Codex plugin)
# Codex PostToolUse hook: record when a task pack was delivered and when a
# verify_patch applied successfully, so the PreToolUse guard can enforce the
# post-pack stop (one unified note: answer from the pack, or ONE verify_patch)
# and the post-apply latch.
#
# Codex sends hook_event_name="PostToolUse", session_id, tool_name, tool_input
# and tool_response. Nested code-mode calls (mcp__trace__*) fire their own
# events. Output is intentionally empty: state lives in the per-session guard
# dir shared with trace-mcp-guard.sh and trace-mcp-user-prompt-submit.sh.
#
# The decisions are STRUCTURAL, not a grep over the serialized response:
#   - .pack-done arms only from a get_task_context (direct, or a batch_results
#     entry with tool "get_task_context") whose payload parses to a pack
#     OBJECT carrying a top-level packId plus at least two other pack fields
#     (task, mode, files, patchContract, allowedPaths, estimatedTokens,
#     tokenBudget). A verify_patch response (every result echoes packId, even
#     ok:false failures), a source snippet that happens to contain a packId
#     literal, and the markdown pack view (which omits packId) must never arm
#     the post-pack stop. Cross-checked against the Codex hook payload.
#   - .verify-applied arms only from a verify_patch (or batch entry with tool
#     "verify_patch") whose result object is ok:true AND applied:true.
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

PACK_DONE_FILE="$READS_DIR/.pack-done"
VERIFY_APPLIED_FILE="$READS_DIR/.verify-applied"

# Structural classifier. Prints two space-separated booleans: "<pack> <verified>".
JQ_LIB='
  # Peel string-encoded JSON and MCP content envelopes until we have the
  # payload value (object) or plain text.
  def unwrap:
    if type == "string" then
      (try fromjson catch null) as $p
      | if $p == null then . else ($p | unwrap) end
    elif (type == "object") and ((.content // null) | type) == "array"
         and ((.batch_results // null) | type) != "array" then
      (.content
       | map(if (type == "object") and (.type == "text") then (.text // "") else "" end)
       | join("") | unwrap)
    else . end;
  # A structured task pack payload: top-level packId + at least two other pack
  # fields. The markdown pack view has no packId and does not arm; verify_patch
  # results share `packId` (and `maxAttempts`) but none of these fields.
  def pack_obj:
    if type == "object" then
      ((.packId // null) | type) == "string" and ((.packId | length) > 0)
      and (([.task, .mode, .files, .patchContract, .allowedPaths, .estimatedTokens, .tokenBudget]
            | map(select(. != null)) | length) >= 2)
    else false end;
  def is_pack:
    (unwrap) as $u
    | if ($u | type) == "object" then ($u | pack_obj) else false end;
  def is_verified:
    (unwrap) as $u
    | if ($u | type) == "object" then (($u.ok == true) and ($u.applied == true))
      else false end;
  def batch_results:
    (unwrap) as $b
    | if ($b | type) == "object" and (($b.batch_results // null) | type) == "array"
      then $b.batch_results else null end;
  def flags($base; $r):
    if $base == "get_task_context" then [($r | is_pack), false]
    elif $base == "verify_patch" then [false, ($r | is_verified)]
    elif $base == "batch" then
      ($r | batch_results) as $br
      | if ($br | type) == "array" then
          [ any($br[]; (type == "object") and ((.tool // "") == "get_task_context")
                       and ((.result // null) != null) and (.result | is_pack)),
            any($br[]; (type == "object") and ((.tool // "") == "verify_patch")
                       and ((.result // null) != null) and (.result | is_verified)) ]
        else [false, false] end
    else [false, false] end
    | map(tostring) | join(" ");
'

FLAGS=$(printf '%s' "$INPUT" | jq -r --arg base "$BASE" "${JQ_LIB}"'
  (.tool_response // null) as $r | flags($base; $r)
' 2>/dev/null || true)
PACK_FLAG="${FLAGS%% *}"
VERIFY_FLAG="${FLAGS##* }"
[[ "$PACK_FLAG" == "true" ]] || PACK_FLAG="false"
[[ "$VERIFY_FLAG" == "true" ]] || VERIFY_FLAG="false"

# Pack delivered by get_task_context (or a batch get_task_context entry) with a
# structured payload carrying packId → arm the post-pack stop for this prompt.
if [[ "$PACK_FLAG" == "true" ]]; then
  : > "$PACK_DONE_FILE" 2>/dev/null || true
  rm -f "$READS_DIR/.pack-pending" 2>/dev/null || true
fi

# verify_patch applied to the workspace → ok:true + applied:true. Latch it so
# the guard stops the session from spending more tools.
if [[ "$VERIFY_FLAG" == "true" ]]; then
  : > "$VERIFY_APPLIED_FILE" 2>/dev/null || true
  rm -f "$READS_DIR/.pack-pending" 2>/dev/null || true
fi

exit 0
