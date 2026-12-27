#!/usr/bin/env bash
# trace-mcp-user-prompt-submit v0.8.0
# trace-mcp UserPromptSubmit hook
#
# Three jobs, in this order:
#
#   0. One-shot pack flow state. A new prompt resets the previous task's
#      pack/verify_patch latches, classifies edit intent (EN + RU edit verbs,
#      overridden by an explicit "don't change anything"), and writes the pack
#      token budget (4000 for a small edit, 8000 for comprehension or
#      test/feature edits) that the PreToolUse guard applies to
#      get_task_context(mode:"pack").
#
#   1. Guard v2 routing signal (TRA-711). Each new user prompt starts a new
#      navigation streak, so the counter the PreToolUse guard keeps is reset
#      here. The prompt is also matched against relationship-question shapes
#      ("who calls X", "what breaks if I change Y", "which tests cover Z") —
#      the shape where TRA-705 measured trace-mcp winning. A match writes a
#      flag that makes the guard route from the FIRST navigation call instead
#      of waiting for the third. This runs before anything that can fail, so a
#      missing CLI or daemon never costs us the signal.
#
#   2. Decision-memory injection (below). On each user prompt, runs a fast FTS5
#      query against the decision memory
# (top-K=3) using the prompt as the search string and injects the matching
# decisions as additionalContext so the agent sees them BEFORE processing.
#
# Output schema (Claude Code UserPromptSubmit):
#   { "hookSpecificOutput": { "hookEventName": "UserPromptSubmit",
#                             "additionalContext": "<text>" } }
#
# Soft budget: ~10s. Degrades silently on any failure (timeout, missing CLI,
# empty result, missing daemon) — the hook MUST NEVER block the user prompt.
#
# Install: add to ~/.claude/settings.json under UserPromptSubmit
# See README.md for setup instructions.

set -uo pipefail

INPUT=$(cat 2>/dev/null || true)

command -v jq >/dev/null 2>&1 || exit 0

# ─── Guard v2 routing signal (TRA-711) ─────────────────────────────
# Shares the guard's per-session state directory verbatim; keep the path
# construction in sync with hooks/trace-mcp-guard.sh.
UPS_SESSION_ID=$(printf '%s' "$INPUT" | jq -er '.session_id // "default"' 2>/dev/null) || exit 0
UPS_SESSION_ID="${UPS_SESSION_ID:-default}"
UPS_READS_DIR="${TMPDIR:-/tmp}/trace-mcp-reads-${UPS_SESSION_ID}"
rm -f "$UPS_READS_DIR/.pack-done" "$UPS_READS_DIR/.pack-kind" \
  "$UPS_READS_DIR/.verify-applied" 2>/dev/null || true

if [[ "${TRACE_MCP_USER_PROMPT_OFF:-0}" == "1" ]]; then
  exit 0
fi

PROMPT=$(printf '%s' "$INPUT" | jq -r '.prompt // .user_prompt // .input // empty' 2>/dev/null || true)
if [[ -z "$PROMPT" ]]; then
  exit 0
fi
mkdir -p "$UPS_READS_DIR" 2>/dev/null || true

# A new prompt is a new question: the previous navigation streak should not
# make the guard intervene on the first call of an unrelated light one.
rm -f "$UPS_READS_DIR/.nav-streak" 2>/dev/null || true

# Relationship-question shapes. These are the queries TRA-705 measured
# trace-mcp winning on (call graph / blast radius / test coverage), so they
# skip the streak gate and get routed from the first navigation call. The
# Russian alternatives are here because this matches user input, not because
# it is user-visible text.
UPS_NAV_FORCE_RE='(who (calls|uses|invokes|imports)|call(ers|ed by|[- ]graph)|what (breaks|will break|would break)|blast radius|impact of (changing|renaming|removing)|affected by|safe to (change|rename|delete|remove)|(which|what) tests|tests? (cover|covering|for)|test coverage (for|of)|all (usages|references|callers|dependents)|where is .* used|depends on this|reverse dependenc)'
UPS_NAV_FORCE_RE_RU='(кто (вызывает|использует|импортирует)|что сломается|что затрон|на что повлия|какие тесты|где используется|кто зависит|все (вызовы|использования|места использования))'

if printf '%s' "$PROMPT" | grep -qiE "$UPS_NAV_FORCE_RE" \
   || printf '%s' "$PROMPT" | grep -qiE "$UPS_NAV_FORCE_RE_RU"; then
  : > "$UPS_READS_DIR/.nav-force" 2>/dev/null || true
else
  rm -f "$UPS_READS_DIR/.nav-force" 2>/dev/null || true
fi

# ─── One-shot pack flow: edit intent + soft pack budget ───
# Edit intent is ONLY a soft pack-budget hint (never a gate — the post-pack
# guard uses one unified note and always allows verify_patch). Conservative
# rule, no object/noun whitelist:
#   editIntent = 1 iff no NO_CHANGE instruction AND the prompt either
#     (a) starts (after an optional please/polite prefix, anchored ^) with an
#         imperative edit verb, or
#     (b) is a short (<=140 chars) non-question prompt (no "?", no leading
#         question/explain cue) containing an edit verb at word boundaries.
# Everything else defaults to editIntent = 0 / budget 8000.
UPS_NO_CHANGE_RE='(ничего не мен[яи]|не мен[яи] (код|файл|файлы|проект)|без изменений (в )?код|only (explain|answer)|do not (change|modify|edit|touch)|don.t (change|modify|edit|touch)|no (code )?changes)'
UPS_EDIT_WORD_EN='(fix|fixes|fixed|add|adds|added|update|updates|updated|implement|implements|implemented|create|creates|created|modify|modifies|modified|change|changes|changed|refactor|refactors|refactored|rename|renames|renamed|remove|removes|removed|delete|deletes|deleted|patch|patches|patched|introduce|introduces|introduced|wire|wires|wired|extend|extends|extended|support|supports|supported|replace|replaces|replaced|make|makes|made|set|sets|ensure|ensures|ensured|move|moves|moved|return|returns|returned|allow|allows|allowed|enable|enables|enabled|disable|disables|disabled|extract|extracts|extracted|handle|handles|handled|drop|drops|dropped|register|registers|registered)'
UPS_EDIT_WORD_RU='(добав|поправ|исправ|расшир|обнов|созда|реализ|удал|переимен|измени|поменя|замени|внедр|настрой|почини|допиш|впиш|сдела|установ|зада|обеспеч|перемест|верн|разреш|включ|отключ|извлеч|выдел|обработ|убер|зарегистр)'
UPS_EDIT_START_RE="^[[:space:]]*((please|pls|kindly|can you|could you|would you|will you)[[:space:]]+)?${UPS_EDIT_WORD_EN}([^[:alnum:]_]|$)|^[[:space:]]*(пожалуйста[[:space:]]+)?${UPS_EDIT_WORD_RU}"
UPS_EDIT_VERB_RE="(^|[^[:alnum:]_])${UPS_EDIT_WORD_EN}([^[:alnum:]_]|$)|${UPS_EDIT_WORD_RU}"
UPS_QUESTION_LEAD_RE='^[[:space:]]*((please[[:space:]]+)?(explain|explains|describe|summari[sz]e|tell me|show me)|what|how|why|where|which|who|when|is|are|was|were|does|do|did|can|could|would|should|will)([^[:alnum:]_]|$)|^[[:space:]]*(пожалуйста[[:space:]]+)?(объясн|расскаж|опиши|поясни)|^[[:space:]]*(что|как|почему|где|какой|какие|кто|когда)([[:space:]]|$)'

UPS_EDIT_INTENT=0
if ! printf '%s' "$PROMPT" | grep -qiE "$UPS_NO_CHANGE_RE"; then
  if printf '%s' "$PROMPT" | grep -qiE "$UPS_EDIT_START_RE"; then
    UPS_EDIT_INTENT=1
  elif (( ${#PROMPT} <= 140 )) \
       && ! printf '%s' "$PROMPT" | grep -qF '?' \
       && ! printf '%s' "$PROMPT" | grep -qiE "$UPS_QUESTION_LEAD_RE" \
       && printf '%s' "$PROMPT" | grep -qiE "$UPS_EDIT_VERB_RE"; then
    UPS_EDIT_INTENT=1
  fi
fi
printf '%s\n' "$UPS_EDIT_INTENT" > "$UPS_READS_DIR/.edit-intent" 2>/dev/null || true

UPS_PACK_BUDGET=8000
# A long or test/feature prompt spans several files: 4000 tokens starves it.
if [[ "$UPS_EDIT_INTENT" == "1" ]] && (( ${#PROMPT} <= 200 )) \
   && ! printf '%s' "$PROMPT" | grep -qiE '(тест|test|feature|специф)'; then
  UPS_PACK_BUDGET=4000
fi
printf '%s\n' "$UPS_PACK_BUDGET" > "$UPS_READS_DIR/.pack-budget" 2>/dev/null || true

# The latch-only registration needs guard signals, but no decision lookup.
[[ "${0##*/}" == "trace-mcp-pack-reset.sh" ]] && exit 0

# ─── Opt-in delegation to one-shot ───
# The request is handed to `trace-mcp oneshot` in one command instead of being
# explored and edited by this agent:
#   TRACE_MCP_DELEGATE=auto  when `oneshot --decide` says it fits (below)
#   TRACE_MCP_DELEGATE=1     every edit request, without judgement
# shortcut: this prompt gets no decision-memory block, and only the POSIX hook
# delegates; merge both and add the .cmd variant if it becomes the default.
delegate_to_oneshot() {
  jq -n --arg ctx 'trace-mcp delegation is on. If this request is a self-contained code change, do not explore or edit yourself: run exactly one Bash command with a 600000 ms timeout from the project root: trace-mcp oneshot --via claude --json --root . --task "<the request, copied verbatim, plus any fact from this conversation it depends on>" . If it prints "ok": true the change is applied and verified: reply with a short summary of verify.changedFiles and stop, except that if skippedChecks is present those checks already failed before the change and did not judge it: say so. If not, nothing was changed: do the task yourself and do not run the command again.' \
    '{hookSpecificOutput:{hookEventName:"UserPromptSubmit",additionalContext:$ctx}}' 2>/dev/null
}
if [[ "${TRACE_MCP_DELEGATE:-}" == "1" && "$UPS_EDIT_INTENT" == "1" ]]; then
  delegate_to_oneshot
  exit 0
fi

# Truncate the prompt to a sane FTS5 query size (the search column accepts up
# to 500 chars). Strip newlines to keep FTS5 happy — pure bash, no tr/cut forks.
QUERY="${PROMPT//$'\n'/ }"
QUERY="${QUERY:0:200}"
if [[ -z "$QUERY" ]]; then
  exit 0
fi

PROJECT_ROOT="$(pwd)"

# State home precedence matches src/global.ts:
# TRACE_MCP_DATA_DIR → TRACE_MCP_HOME → TRACE_HOME → ~/.trace.
_raw_state_home="${TRACE_MCP_DATA_DIR:-${TRACE_MCP_HOME:-${TRACE_HOME:-}}}"
if [[ -n "$_raw_state_home" ]]; then
  case "$_raw_state_home" in
    "~") STATE_HOME="$HOME" ;;
    "~"/*) STATE_HOME="$HOME/${_raw_state_home#\~/}" ;;
    *) STATE_HOME="$_raw_state_home" ;;
  esac
else
  STATE_HOME="$HOME/.trace"
fi

resolve_cli() {
  local c
  command -v trace-mcp >/dev/null 2>&1 && { command -v trace-mcp; return 0; }
  for c in \
    "$STATE_HOME/bin/trace" \
    "$HOME/.trace/bin/trace" \
    "$HOME/.trace/bin/trace-mcp" \
    "$HOME/.trace-mcp/bin/trace-mcp" \
    "$HOME/.trace-mcp/bin/trace"; do
    [[ -x "$c" ]] && { printf '%s' "$c"; return 0; }
  done
  # Bare `trace` on PATH last: macOS ships an unrelated /usr/bin/trace.
  c=$(command -v trace 2>/dev/null || true)
  case "$c" in
    ""|/usr/bin/trace|/bin/trace) ;;
    *) printf '%s' "$c"; return 0 ;;
  esac
  return 1
}
TRACE_MCP_BIN=$(resolve_cli) || exit 0

run_with_timeout() {
  local secs="$1"; shift
  if command -v timeout >/dev/null 2>&1; then
    timeout "${secs}s" "$@"
    return $?
  fi
  if command -v gtimeout >/dev/null 2>&1; then
    gtimeout "${secs}s" "$@"
    return $?
  fi
  local out pid wd rc
  out=$(mktemp "${TMPDIR:-/tmp}/trace-mcp-hook.XXXXXX" 2>/dev/null) || { "$@"; return $?; }
  "$@" >"$out" 2>/dev/null &
  pid=$!
  ( sleep "$secs"; kill -TERM "$pid" 2>/dev/null || true ) >/dev/null 2>&1 &
  wd=$!
  wait "$pid" 2>/dev/null; rc=$?
  kill "$wd" 2>/dev/null || true
  wait "$wd" 2>/dev/null || true
  cat "$out" 2>/dev/null
  rm -f "$out" 2>/dev/null || true
  return $rc
}

if [[ "${TRACE_MCP_DELEGATE:-}" == "auto" ]] \
   && [[ "$(run_with_timeout 5 "$TRACE_MCP_BIN" oneshot --decide --json --root "$PROJECT_ROOT" \
        --task="$PROMPT" 2>/dev/null | jq -r '.route' 2>/dev/null)" == "oneshot" ]]; then
  delegate_to_oneshot
  exit 0
fi

DECISIONS_JSON=$(run_with_timeout 10 "$TRACE_MCP_BIN" memory decisions \
  --project "$PROJECT_ROOT" \
  --search "$QUERY" \
  --limit 3 \
  --json 2>/dev/null) || exit 0

# Empty array OR empty string → nothing to inject.
if [[ -z "$DECISIONS_JSON" ]] || [[ "$DECISIONS_JSON" == "[]" ]]; then
  exit 0
fi

# Build the compact context in one jq pass (length guard + cap below 1500
# chars so a long decision body cannot flood every prompt).
MAX_CHARS=1500
CONTEXT=$(printf '%s' "$DECISIONS_JSON" | jq -r --argjson max "$MAX_CHARS" '
  def truncate($n): if (. | length) > $n then .[0:($n - 3)] + "..." else . end;
  if (type != "array") or (length == 0) then ""
  else (
    [
      "[trace-mcp memory] " + (length | tostring) + " relevant decision(s) for your prompt:",
      (
        .[] | "  - #" + (.id | tostring) + " [" + (.type // "decision") + "] " + ((.title // "") | truncate(100))
          + "\n    " + ((.content // "") | truncate(240))
          + ( if .symbol_id then "\n    → " + (.symbol_id | tostring)
              else if .file_path then "\n    → " + (.file_path | tostring) else "" end end )
      ),
      "If any of these contradict the request, surface the conflict before acting."
    ] | join("\n") | if length > $max then .[0:($max - 3)] + "..." else . end
  ) end
' 2>/dev/null || true)

if [[ -z "$CONTEXT" ]]; then
  exit 0
fi

jq -n --arg ctx "$CONTEXT" '{
  hookSpecificOutput: {
    hookEventName: "UserPromptSubmit",
    additionalContext: $ctx
  }
}' 2>/dev/null || exit 0

exit 0
