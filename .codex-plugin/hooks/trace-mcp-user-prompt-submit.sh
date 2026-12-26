#!/usr/bin/env bash
# trace-mcp-user-prompt-submit v0.4.0
# trace-mcp UserPromptSubmit hook
#
# Two jobs, in this order:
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

if ! command -v jq >/dev/null 2>&1; then
  exit 0
fi

PROMPT=$(printf '%s' "$INPUT" | jq -r '.prompt // .user_prompt // .input // empty' 2>/dev/null)
if [[ -z "$PROMPT" ]]; then
  exit 0
fi

# ─── Guard v2 routing signal (TRA-711) ─────────────────────────────
# Shares the guard's per-session state directory verbatim; keep the path
# construction in sync with hooks/trace-mcp-guard.sh.
UPS_SESSION_ID=$(printf '%s' "$INPUT" | jq -r '.session_id // "default"' 2>/dev/null)
UPS_READS_DIR="${TMPDIR:-/tmp}/trace-mcp-reads-${UPS_SESSION_ID:-default}"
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

# ─── Edit-intent + pack budget + per-prompt stop state ─────────────
# A new user prompt is a new task: clear the previous prompt's pack ->
# verify_patch latch and recompute what this prompt asks for. The PreToolUse
# guard reads .pack-done/.verify-applied/.pack-recovery for the post-pack stop
# and .pack-budget for the get_task_context rewrite. (.pack-kind is no longer
# written: the post-pack gate is classification-independent and always allows
# verify_patch; the rm below only clears a stale file from older versions.)
rm -f "$UPS_READS_DIR/.pack-done" "$UPS_READS_DIR/.pack-kind" \
      "$UPS_READS_DIR/.verify-applied" "$UPS_READS_DIR/.pack-pending" \
      "$UPS_READS_DIR/.pack-recovery" 2>/dev/null || true

# One line for start/length matching (newlines become spaces).
UPS_PROMPT_FLAT=$(printf '%s' "$PROMPT" | tr '\r\n' '  ')

# Explicit "don't touch the code" instruction wins over edit verbs.
UPS_NO_CHANGE_RE='(ничего не мен[яи]|не мен[яи] (код|файл|файлы|проект)|без изменений (в )?код|only (explain|answer)|do not (change|modify|edit|touch)|don'"'"'t (change|modify|edit|touch)|no (code )?changes)'

# Edit intent only selects the SOFT pack budget (4000 small edit vs 8000
# default): the post-pack gate is classification-independent and verify_patch
# is always allowed after a pack, so a wrong guess can never trap the agent.
# Safe heuristic (Claude/OpenCode parity):
#   1. the prompt STARTS (anchored ^, optional please/пожалуйста) with an
#      imperative edit verb, or
#   2. the prompt is short (<=140 chars), has no '?', and contains a
#      word-boundary edit verb somewhere.
# The 4000 budget additionally needs (1) and no test/feature wording;
# everything else defaults to 8000.
UPS_EDIT_VERBS_EN='add|fix|update|implement|create|modify|change|refactor|rename|remove|delete|patch|introduce|wire|extend|support|replace|make|set|ensure|move|return|allow|enable|disable|extract|handle|drop|register|expose|emit|log|print|type|doc|document'
UPS_EDIT_VERBS_RU='добавь|добавьте|добавить|поправь|поправьте|поправить|исправь|исправьте|исправить|расширь|расширьте|расширить|обнови|обновите|обновить|создай|создайте|создать|реализуй|реализуйте|реализовать|удали|удалите|удалить|переименуй|переименуйте|переименовать|измени|измените|изменить|поменяй|поменяйте|поменять|замени|замените|заменить|внедри|внедрите|внедрить|настрой|настройте|настроить|почини|почините|починить|допиши|допишите|дописать|впиши|впишите|вписать'
UPS_EDIT_VERB="(${UPS_EDIT_VERBS_EN}|${UPS_EDIT_VERBS_RU})"
# (1) imperative position at the very start (optional please / пожалуйста).
UPS_EDIT_START_RE="^[[:space:]]*(please,?[[:space:]]+|пожалуйста,?[[:space:]]+)?${UPS_EDIT_VERB}([^[:alnum:]_]|\$)"
# (2) word-boundary edit verb anywhere (used only for short, '?'-free prompts).
UPS_EDIT_WORD_RE="(^|[^[:alnum:]_])${UPS_EDIT_VERB}([^[:alnum:]_]|\$)"

UPS_EDIT_INTENT=0
if ! printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_NO_CHANGE_RE"; then
  if printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_EDIT_START_RE"; then
    UPS_EDIT_INTENT=1
  elif (( ${#UPS_PROMPT_FLAT} <= 140 )) \
       && ! printf '%s' "$UPS_PROMPT_FLAT" | grep -qF '?' \
       && printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_EDIT_WORD_RE"; then
    UPS_EDIT_INTENT=1
  fi
fi
if (( UPS_EDIT_INTENT == 1 )); then
  : > "$UPS_READS_DIR/.edit-intent" 2>/dev/null || true
else
  rm -f "$UPS_READS_DIR/.edit-intent" 2>/dev/null || true
fi

# Pack budget: 4000 only for a prompt that STARTS with an imperative edit verb
# and mentions no test/feature wording; comprehension and everything ambiguous
# default to 8000.
UPS_PACK_BUDGET=8000
if (( UPS_EDIT_INTENT == 1 )) \
   && printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_EDIT_START_RE" \
   && ! printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE '(тест|test|feature|специф)'; then
  UPS_PACK_BUDGET=4000
fi
echo "$UPS_PACK_BUDGET" > "$UPS_READS_DIR/.pack-budget" 2>/dev/null || true

# Truncate the prompt to a sane FTS5 query size (the search column accepts up
# to 500 chars). Strip newlines to keep FTS5 happy.
QUERY=$(printf '%s' "$PROMPT" | tr '\n' ' ' | cut -c1-200)
if [[ -z "$QUERY" ]]; then
  exit 0
fi

PROJECT_ROOT="$(pwd)"

if command -v trace-mcp >/dev/null 2>&1; then
  TRACE_MCP_BIN=trace-mcp
elif [[ -x "$HOME/.trace-mcp/bin/trace-mcp" ]]; then
  TRACE_MCP_BIN="$HOME/.trace-mcp/bin/trace-mcp"
else
  exit 0
fi

run_with_timeout() {
  if command -v timeout >/dev/null 2>&1; then
    timeout 10s "$@"
  elif command -v gtimeout >/dev/null 2>&1; then
    gtimeout 10s "$@"
  else
    "$@"
  fi
}

DECISIONS_JSON=$(run_with_timeout "$TRACE_MCP_BIN" memory decisions \
  --project "$PROJECT_ROOT" \
  --search "$QUERY" \
  --limit 2 \
  --json 2>/dev/null) || exit 0

# Empty array OR empty string → nothing to inject.
if [[ -z "$DECISIONS_JSON" ]] || [[ "$DECISIONS_JSON" == "[]" ]]; then
  exit 0
fi

COUNT=$(printf '%s' "$DECISIONS_JSON" | jq 'length' 2>/dev/null || echo 0)
if [[ "$COUNT" == "0" ]]; then
  exit 0
fi

CONTEXT=$(printf '%s' "$DECISIONS_JSON" | jq -r '
  def truncate($n): if (. | length) > $n then .[0:$n] + "..." else . end;
  [
    "[trace-mcp memory] " + (length | tostring) + " decision(s) for this prompt:",
    (
      .[] | "  - #" + (.id | tostring) + " [" + .type + "] " + (.title | truncate(80))
        + ( if (.content // "") != "" then "\n    " + ((.content // "") | truncate(160)) else "" end )
        + ( if .symbol_id then "\n    → " + .symbol_id
            else if .file_path then "\n    → " + .file_path else "" end end )
    ),
    "If any contradict the request, say so first."
  ] | join("\n")
' 2>/dev/null) || exit 0

if [[ -z "$CONTEXT" ]]; then
  exit 0
fi

jq -n --arg ctx "$CONTEXT" '{
  hookSpecificOutput: {
    hookEventName: "UserPromptSubmit",
    additionalContext: $ctx
  }
}'

exit 0
