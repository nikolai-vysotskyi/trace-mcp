#!/usr/bin/env bash
# trace-mcp-precompact v0.3.0
# trace-mcp PreCompact hook
# Injects session snapshot into compacted context to prevent "compaction amnesia".
# Reads the live snapshot file written by the running trace-mcp MCP server and
# returns it via the systemMessage field in Claude Code's hook output schema
# (the Claude Code plugin wrapper converts it to plain stdout, which is the
# channel Claude Code keeps as compaction instructions).
#
# Also acts as a GC point for guard-hook per-session state dirs
# (trace-mcp-reads-*, trace-mcp-guard-*) older than 24h.
#
# Install: add to ~/.claude/settings.json or .claude/settings.local.json under PreCompact
# See README.md for setup instructions.

set -uo pipefail

# --- Guard-hook state GC (trace-mcp-guard-* / trace-mcp-reads-*) ---
# These are written by trace-mcp-guard.sh per-session. Current session's dir
# has fresh mtime and is protected by the -mmin +1440 filter (>24h old).
GUARD_TMP_BASE="${TMPDIR:-/tmp}"
if [[ -d "$GUARD_TMP_BASE" ]]; then
  find "$GUARD_TMP_BASE" -maxdepth 1 -type d \
    \( -name 'trace-mcp-reads-*' -o -name 'trace-mcp-guard-*' \) \
    -mmin +1440 -exec rm -rf {} + 2>/dev/null || true
fi

# No JSON parser → emit nothing rather than a shell error.
command -v jq >/dev/null 2>&1 || exit 0

# Determine project root from working directory
PROJECT_ROOT="$(pwd)"

# Compute project hash (same algorithm as trace-mcp: sha256, first 12 hex chars)
PROJECT_HASH=""
if command -v sha256sum >/dev/null 2>&1; then
  PROJECT_HASH=$(printf '%s' "$PROJECT_ROOT" | sha256sum 2>/dev/null | cut -c1-12)
elif command -v shasum >/dev/null 2>&1; then
  PROJECT_HASH=$(printf '%s' "$PROJECT_ROOT" | shasum -a 256 2>/dev/null | cut -c1-12)
fi
[[ -n "$PROJECT_HASH" ]] || exit 0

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

SNAPSHOT_FILE="$STATE_HOME/sessions/${PROJECT_HASH}-snapshot.json"
# Legacy install compatibility: read the pre-rename home's snapshot only when
# the caller did not override the state home and the new path is absent.
if [[ -z "$_raw_state_home" && ! -f "$SNAPSHOT_FILE" ]]; then
  SNAPSHOT_FILE="$HOME/.trace-mcp/sessions/${PROJECT_HASH}-snapshot.json"
fi

# If no snapshot file exists, exit silently (no session data yet)
if [[ ! -f "$SNAPSHOT_FILE" ]]; then
  exit 0
fi

# Check file freshness — skip if older than 10 minutes (stale session)
case "${OSTYPE:-}" in
  darwin*) FILE_MTIME=$(stat -f %m "$SNAPSHOT_FILE" 2>/dev/null || echo 0) ;;
  linux*) FILE_MTIME=$(stat -c %Y "$SNAPSHOT_FILE" 2>/dev/null || echo 0) ;;
  *)
    FILE_MTIME=$(stat -c %Y "$SNAPSHOT_FILE" 2>/dev/null || true)
    case "$FILE_MTIME" in ''|*[!0-9]*) FILE_MTIME=$(stat -f %m "$SNAPSHOT_FILE" 2>/dev/null || echo 0) ;; esac
    ;;
esac
case "$FILE_MTIME" in ''|*[!0-9]*) FILE_MTIME=0 ;; esac
NOW=$(date +%s)
AGE=$((NOW - FILE_MTIME))
if (( AGE > 600 )); then
  exit 0
fi

# Read the markdown snapshot from the JSON file, capped below Claude Code's
# 10k-character PreCompact context budget (leaving room for wrapper reminders).
MAX_CHARS=9000
MARKDOWN=$(jq -r --argjson max "$MAX_CHARS" '
  (.markdown // "") | if type != "string" then ""
  elif length > $max then .[0:($max - 3)] + "..." else . end
' "$SNAPSHOT_FILE" 2>/dev/null || true)

if [[ -z "$MARKDOWN" ]]; then
  exit 0
fi

# Output systemMessage for the shared/standalone hook contract
jq -n --arg msg "$MARKDOWN" '{ "systemMessage": $msg }' 2>/dev/null || true

exit 0
