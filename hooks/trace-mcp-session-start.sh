#!/usr/bin/env bash
# trace-mcp-session-start v0.3.0
# trace-mcp SessionStart hook
#
# Injects the project's active decisions at session start (at most 5, one line
# each). When there are none the hook emits NOTHING: the previous block spent
# ~735 chars per session on a fresh project saying "0 decisions" plus memory
# counters and a tip, a per-call prefix tax for every session. A startup-watch
# warning still rides along when the CLI reports growth.
#
# Output schema (Claude Code SessionStart):
#   { "hookSpecificOutput": { "hookEventName": "SessionStart",
#                             "additionalContext": "<text>" } }
#
# Soft budget: ~15s. Degrades silently on any failure — the hook MUST NEVER
# block the agent from starting.
#
# Install: add to ~/.claude/settings.json under SessionStart
# See README.md for setup instructions.

set -uo pipefail

# Read stdin (Claude Code passes a JSON envelope) — discard, we only need cwd.
INPUT=$(cat 2>/dev/null || true)

# Per-user opt-out without uninstalling.
if [[ "${TRACE_MCP_SESSION_START_OFF:-0}" == "1" ]]; then
  exit 0
fi

# No JSON parser → emit nothing (raw wake JSON is not a valid hook envelope).
command -v jq >/dev/null 2>&1 || exit 0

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

# Locate the trace-mcp CLI. Prefer PATH, fall back to the launcher shim
# (modern ~/.trace/bin/trace, then legacy ~/.trace-mcp/bin/trace-mcp).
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

# Soft timeout: 15s budget. GNU timeout/gtimeout when available; otherwise a
# portable bash watchdog so macOS (no coreutils by default) does not run the
# CLI unbounded.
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

WAKE_JSON=$(run_with_timeout 15 "$TRACE_MCP_BIN" memory wake-up \
  --project "$PROJECT_ROOT" --json 2>/dev/null) || exit 0

if [[ -z "$WAKE_JSON" ]]; then
  exit 0
fi

# Build a compact orientation block from the JSON. Empty decision memory emits
# nothing: the old block spent ~735 chars per session telling every fresh
# project that it had 0 decisions. When decisions exist, list at most 5 (no
# memory counters, no tip line). Capped so a huge list cannot flood context.
MAX_CHARS=1200
CONTEXT=$(printf '%s' "$WAKE_JSON" | jq -r --argjson max "$MAX_CHARS" '
  def truncate($n): if (. | length) > $n then .[0:($n - 3)] + "..." else . end;
  def safe(s): s // "(unknown)";
  (.decisions.recent // []) as $recent
  | (if ($recent | length) > 0 then
      ([
        "[trace-mcp] " + safe(.project.name) + ": "
          + ((.decisions.total_active // ($recent | length)) | tostring) + " active decisions",
        ($recent[:5][] | "  - #" + (.id | tostring) + " [" + (.type // "decision") + "] "
          + ((.title // "") | truncate(80))
          + (if .symbol then " → " + .symbol elif .file then " → " + .file else "" end))
      ] | join("\n"))
     else "" end) as $decisions
  | (if (.startupWatch != null) then (.startupWatch.message // "") else "" end) as $watch
  | ([$decisions, $watch] | map(select(length > 0)) | join("\n"))
  | if length > $max then .[0:($max - 3)] + "..." else . end
' 2>/dev/null) || exit 0

if [[ -z "$CONTEXT" ]]; then
  exit 0
fi

# Emit as additionalContext under the SessionStart hook envelope.
jq -n --arg ctx "$CONTEXT" '{
  hookSpecificOutput: {
    hookEventName: "SessionStart",
    additionalContext: $ctx
  }
}' 2>/dev/null || exit 0

exit 0
