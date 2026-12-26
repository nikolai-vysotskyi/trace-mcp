#!/usr/bin/env bash
# trace-mcp-user-prompt-submit v0.5.0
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

# Per-user opt-out without uninstalling.
if [[ "${TRACE_MCP_USER_PROMPT_OFF:-0}" == "1" ]]; then
  exit 0
fi

command -v jq >/dev/null 2>&1 || exit 0

PROMPT=$(printf '%s' "$INPUT" | jq -r '.prompt // .user_prompt // .input // empty' 2>/dev/null || true)
if [[ -z "$PROMPT" ]]; then
  exit 0
fi

# ─── Guard v2 routing signal (TRA-711) ─────────────────────────────
# Shares the guard's per-session state directory verbatim; keep the path
# construction in sync with hooks/trace-mcp-guard.sh.
UPS_SESSION_ID=$(printf '%s' "$INPUT" | jq -r '.session_id // "default"' 2>/dev/null || true)
UPS_SESSION_ID="${UPS_SESSION_ID:-default}"
UPS_READS_DIR="${TMPDIR:-/tmp}/trace-mcp-reads-${UPS_SESSION_ID}"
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

# ─── One-shot pack flow: edit intent + pack budget + latch reset ───
# A new prompt is a new task: forget the previous pack/verify_patch latches so
# the guard routes from scratch. Record whether this prompt asks for a change
# (a small edit gets a 4000-token pack; comprehension and test/feature work get
# 8000) — the PreToolUse guard rewrites get_task_context(mode:"pack") to it.
# English verbs require word boundaries (a bare substring match classified
# "dispatch" as patch, "address" as add, "fixture" as fix). An explanation /
# question intent only counts when it is the LEADING intent (anchored at the
# start): "where is X defined" / "explain the flow" are answers, while
# "fix the bug where the parser crashes" and "add retry logic which handles
# timeouts" are edits. A bare where/which/who/why anywhere no longer suppresses
# an edit verb. Interrogative leads (what/how/why/...) are always answers, even
# when operation names are coordinated ("what do create, update, and delete
# do"). An explanation lead ("explain ...") becomes an edit only when a
# follow-up clause is clearly imperative: punctuation or and/then + edit verb +
# an object ("fix the bug", "add tests", "update src/foo.ts") — not coordinated
# operation names like "explain the create and update flows" / "how add and
# delete work". The pack's own `mode` (pack-latch) is authoritative anyway.
rm -f "$UPS_READS_DIR/.pack-done" "$UPS_READS_DIR/.pack-kind" \
  "$UPS_READS_DIR/.verify-applied" 2>/dev/null || true

UPS_NO_CHANGE_RE='(ничего не мен[яи]|не мен[яи] (код|файл|файлы|проект)|без изменений (в )?код|only (explain|answer)|do not (change|modify|edit|touch)|don.t (change|modify|edit|touch)|no (code )?changes)'
UPS_QUESTION_LEAD_RE='^[[:space:]]*(what|how|why|where|which|who|when|is|are|was|were|does|do|did|list|find)([^[:alnum:]_]|$)|^[[:space:]]*(что([[:space:]]|$)|как([[:space:]]|$)|почему|где([[:space:]]|$)|какой|какие|кто|когда)'
UPS_EXPLAIN_LEAD_RE='^[[:space:]]*(please[[:space:]]+)?(explain|explains|describe|summari[sz]e|tell me|show me)([^[:alnum:]_]|$)|^[[:space:]]*(пожалуйста[[:space:]]+)?(объясн|расскаж|опиши|поясни)'
UPS_EDIT_OBJ='(the|a|an|it|them|this|that|these|those|my|our|your|its|their|some|any|one|two|all|missing|broken|new|existing|tests?|files?|code|bugs?|docs?|logs?|errors?|types?|logic|config|handlers?|functions?|methods?|classes?|modules?|components?|fields?|params?|options?|checks?|flags?|[^[:space:]]*/[^[:space:]]*|[^[:space:]]*\.[A-Za-z][A-Za-z0-9]*)'
UPS_EDIT_VERB_FOLLOW='(fix|add|update|implement|create|modify|change|refactor|rename|remove|delete|patch|introduce|wire|extend|support)'
UPS_EDIT_AFTER_EXPLAIN_RE="([,;][[:space:]]+((and|then)[[:space:]]+)?|[[:space:]](and|then)[[:space:]]+)(please[[:space:]]+)?${UPS_EDIT_VERB_FOLLOW}[[:space:]]+${UPS_EDIT_OBJ}([^[:alnum:]_]|$)|[,;][[:space:]]+(и[[:space:]]+)?(исправ|добав|обнов|созда|реализ|удал|переимен|измени|поменя|замени|внедр|настрой|почини|допиш|впиш)|[[:space:]](и|потом|затем)[[:space:]]+(исправ|добав|обнов|созда|реализ|удал|переимен|измени|поменя|замени|внедр|настрой|почини|допиш|впиш)"
UPS_EDIT_VERB_EN='(^|[^[:alnum:]_])(fix|fixes|fixed|add|adds|added|update|updates|updated|implement|implements|create|creates|modify|modifies|change|changes|refactor|refactors|rename|renames|remove|removes|delete|deletes|patch|patches|introduce|introduces|wire|wires|extend|extends|support|supports)([^[:alnum:]_]|$)'
UPS_EDIT_VERB_RU='(добав|поправ|исправ|расшир|обнов|созда|реализ|удал|переимен|измени|поменя|замени|внедр|настрой|почини|допиш|впиш)'

UPS_EDIT_INTENT=0
if ! printf '%s' "$PROMPT" | grep -qiE "$UPS_NO_CHANGE_RE"; then
  if printf '%s' "$PROMPT" | grep -qiE "$UPS_QUESTION_LEAD_RE"; then
    UPS_EDIT_INTENT=0
  elif printf '%s' "$PROMPT" | grep -qiE "$UPS_EXPLAIN_LEAD_RE"; then
    if printf '%s' "$PROMPT" | grep -qiE "$UPS_EDIT_AFTER_EXPLAIN_RE"; then
      UPS_EDIT_INTENT=1
    fi
  elif printf '%s' "$PROMPT" | grep -qiE "$UPS_EDIT_VERB_EN" \
    || printf '%s' "$PROMPT" | grep -qiE "$UPS_EDIT_VERB_RU"; then
    UPS_EDIT_INTENT=1
  fi
fi
printf '%s\n' "$UPS_EDIT_INTENT" > "$UPS_READS_DIR/.edit-intent" 2>/dev/null || true

UPS_PACK_BUDGET=8000
if [[ "$UPS_EDIT_INTENT" == "1" ]] && ! printf '%s' "$PROMPT" | grep -qiE '(тест|test|feature|специф)'; then
  UPS_PACK_BUDGET=4000
fi
printf '%s\n' "$UPS_PACK_BUDGET" > "$UPS_READS_DIR/.pack-budget" 2>/dev/null || true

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
