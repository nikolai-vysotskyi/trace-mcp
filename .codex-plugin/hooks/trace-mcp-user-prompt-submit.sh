#!/usr/bin/env bash
# trace-mcp-user-prompt-submit v0.3.1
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
# guard reads these files for the post-pack stop and pack budget rewrite.
rm -f "$UPS_READS_DIR/.pack-done" "$UPS_READS_DIR/.pack-kind" \
      "$UPS_READS_DIR/.verify-applied" "$UPS_READS_DIR/.pack-pending" 2>/dev/null || true

# One line for sentence-start matching (newlines become spaces).
UPS_PROMPT_FLAT=$(printf '%s' "$PROMPT" | tr '\r\n' '  ')

# Explicit "don't touch the code" instruction wins over edit verbs.
UPS_NO_CHANGE_RE='(ничего не мен[яи]|не мен[яи] (код|файл|файлы|проект)|без изменений (в )?код|only (explain|answer)|do not (change|modify|edit|touch)|don'"'"'t (change|modify|edit|touch)|no (code )?changes)'

# English edit verbs count only in IMPERATIVE or REQUEST position: the same
# words are nouns / named symbols in comprehension prompts ("How does the
# update pipeline work?", "Explain the patch in foo.ts", "What does add() do").
#   imperative: start of the prompt or of a new sentence/clause/bullet,
#               optionally after a softener ("also add", "then fix", "please
#               update");
#   request:    after a polite / modal request phrase anywhere ("can you add",
#               "we need to fix", "make sure to update").
UPS_EDIT_VERB_EN='(add|fix|update|implement|create|modify|change|refactor|rename|remove|delete|patch|introduce|wire|extend|support)'
UPS_EDIT_SOFTENER='(please|also|then|now|and|first|next|can you|could you|would you|will you|can we|could we|i want you to|i'"'"'d like you to)'
UPS_EDIT_IMP_EN="(^[[:space:]]*|[.!?;:,][[:space:]]+)([-*][[:space:]]+)?(${UPS_EDIT_SOFTENER},?[[:space:]]+)?${UPS_EDIT_VERB_EN}([[:space:][:punct:]]|\$)"
UPS_EDIT_REQUEST_EN="(^|[[:space:]])(please,?|can you|could you|would you|will you|can we|could we|i want you to|i'd like you to|you should|we should|we need to|you need to|need to|must|make sure to|don't forget to|remember to)[[:space:]]+${UPS_EDIT_VERB_EN}([[:space:][:punct:]]|\$)"
# Russian imperatives/infinitives in this list have no noun homographs and stay
# position-free; delimited by whitespace or punctuation so "настройки",
# "реализация" or "исправление" never flip a question to edit intent.
UPS_EDIT_VERB_RE_RU='(^|[[:space:][:punct:]])(добавь|добавьте|добавить|поправь|поправьте|поправить|исправь|исправьте|исправить|расширь|расширьте|расширить|обнови|обновите|обновить|создай|создайте|создать|реализуй|реализуйте|реализовать|удали|удалите|удалить|переименуй|переименуйте|переименовать|измени|измените|изменить|поменяй|поменяйте|поменять|замени|замените|заменить|внедри|внедрите|внедрить|настрой|настройте|настроить|почини|почините|починить|допиши|допишите|дописать|впиши|впишите|вписать)([[:space:][:punct:]]|$)'

UPS_EDIT_INTENT=0
if ! printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_NO_CHANGE_RE"; then
  if printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_EDIT_IMP_EN" \
     || printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_EDIT_REQUEST_EN" \
     || printf '%s' "$UPS_PROMPT_FLAT" | grep -qiE "$UPS_EDIT_VERB_RE_RU"; then
    UPS_EDIT_INTENT=1
  fi
fi
if (( UPS_EDIT_INTENT == 1 )); then
  : > "$UPS_READS_DIR/.edit-intent" 2>/dev/null || true
else
  rm -f "$UPS_READS_DIR/.edit-intent" 2>/dev/null || true
fi

# Pack budget: small single-file edits get 4000 tokens; multi-file edits,
# tests/features and comprehension questions get 8000 (OpenCode parity).
UPS_PACK_BUDGET=8000
if (( UPS_EDIT_INTENT == 1 )) && ! printf '%s' "$PROMPT" | grep -qiE '(тест|test|feature|специф)'; then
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
