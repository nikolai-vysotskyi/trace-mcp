#!/usr/bin/env bash
# trace-mcp-stop v0.2.0
# trace-mcp Stop hook
#
# After the agent stops, mines newly produced session logs in the background
# so newly emitted decisions land in the index without manual invocation, then
# ingests them into the analytics DB so `analytics report/optimize/savings`
# and anything reading the analytics DB directly stay current (TRA-695).
#
# Async by design: the foreground process exits within milliseconds. The mine
# runs in a detached `&` subshell so the agent's turn completion is never
# blocked. Soft budget ~180s per background command.
#
# Install: add to ~/.claude/settings.json under Stop
# See README.md for setup instructions.

set -uo pipefail

# Per-user opt-out without uninstalling.
if [[ "${TRACE_MCP_STOP_OFF:-0}" == "1" ]]; then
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

# Single-flight guard: if a mine for this project is already running, skip.
# Project hash matches the launcher / guard hashing scheme (sha256, 12 hex).
PROJECT_HASH=""
if command -v sha256sum >/dev/null 2>&1; then
  PROJECT_HASH=$(printf '%s' "$PROJECT_ROOT" | sha256sum 2>/dev/null | cut -c1-12)
elif command -v shasum >/dev/null 2>&1; then
  PROJECT_HASH=$(printf '%s' "$PROJECT_ROOT" | shasum -a 256 2>/dev/null | cut -c1-12)
fi

LOCK_FILE="${TMPDIR:-/tmp}/trace-mcp-stop-mining-${PROJECT_HASH:-none}.pid"
if [[ -n "$PROJECT_HASH" && -f "$LOCK_FILE" ]]; then
  EXISTING_PID=$(cat "$LOCK_FILE" 2>/dev/null || true)
  # Validate numeric PID before kill -0; an empty/garbled lock is stale.
  if [[ "$EXISTING_PID" =~ ^[0-9]+$ ]] && kill -0 "$EXISTING_PID" 2>/dev/null; then
    # Another mine still running — skip this turn's mine.
    exit 0
  fi
  rm -f "$LOCK_FILE" 2>/dev/null || true
fi

LOG_FILE="${TMPDIR:-/tmp}/trace-mcp-stop-mining-${PROJECT_HASH:-none}.log"

# Fire-and-forget: detach via `&` and ignore SIGHUP via subshell/disown.
# BASHPID is undefined on macOS's /bin/bash 3.2 (it expanded to "" and the
# lock held no PID), so the parent records the child's `$!` instead.
(
  run_bounded() {
    if command -v timeout >/dev/null 2>&1; then
      timeout 180s "$@"
    elif command -v gtimeout >/dev/null 2>&1; then
      gtimeout 180s "$@"
    else
      "$@"
    fi
  }
  run_bounded "$TRACE_MCP_BIN" memory mine \
    --project "$PROJECT_ROOT" \
    >"$LOG_FILE" 2>&1 || true
  # Incremental: skips every session log whose mtime hasn't moved. Deliberately
  # NOT --project — the whole point of TRA-695 is that a project nobody stops in
  # goes stale unnoticed, and a global pass costs one stat per log file.
  run_bounded "$TRACE_MCP_BIN" analytics sync >>"$LOG_FILE" 2>&1 || true
  rm -f "$LOCK_FILE" 2>/dev/null || true
) </dev/null >/dev/null 2>&1 &
CHILD_PID=$!
printf '%s\n' "$CHILD_PID" > "$LOCK_FILE" 2>/dev/null || true
disown 2>/dev/null || true

exit 0
