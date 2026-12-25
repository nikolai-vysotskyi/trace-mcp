#!/usr/bin/env bash
# trace-mcp-worktree v0.4.0
# trace-mcp WorktreeCreate / WorktreeRemove hook
#
# WorktreeCreate: ensures the *main* repo's index is ready, then exits.
#   The serve command automatically detects the worktree and shares the main
#   repo's DB — no separate full re-index needed.
#
# WorktreeRemove: asks a running daemon to drop the worktree's branch index
#   (the copy of the main index the daemon keeps per live worktree, GH #1481).
#   Best-effort: no daemon, no copy, or an old daemon — nothing happens, and
#   the daemon's own GC removes the copy once the worktree is gone. The main
#   repo's DB is never touched.
#
# Install: add to ~/.claude/settings.json or .claude/settings.local.json
# See README.md for setup instructions.

set -uo pipefail

INPUT=$(cat 2>/dev/null || true)

# Claude Code passes the event type via CLAUDE_HOOK_EVENT or hook_event_name.
EVENT="${CLAUDE_HOOK_EVENT:-}"
J_EVENT=""; J_PATH=""; J_CWD=""; J_OK=""
if command -v jq >/dev/null 2>&1 && [[ -n "$INPUT" ]]; then
  {
    IFS= read -r -d '' J_EVENT || true
    IFS= read -r -d '' J_PATH || true
    IFS= read -r -d '' J_CWD || true
    IFS= read -r -d '' J_OK || true
  } < <(printf '%s' "$INPUT" | jq -j '
    def s: if . == null then "" else tostring end;
    [ (.hook_event_name // .event | s),
      (.tool_input.path // .worktree_path // .path | s),
      (.cwd | s), "ok" ] | join("\u0000") + "\u0000"
  ' 2>/dev/null || true)
  [[ "$J_OK" == "ok" ]] || exit 0
fi

if [[ -z "$EVENT" ]]; then
  EVENT="$J_EVENT"
fi

# Extract worktree path from hook input, falling back to cwd.
WORKTREE_PATH="$J_PATH"
if [[ -z "$WORKTREE_PATH" ]]; then
  WORKTREE_PATH="$J_CWD"
fi
if [[ -z "$WORKTREE_PATH" ]]; then
  exit 0
fi

# Resolve to absolute path
WORKTREE_PATH=$(cd "$WORKTREE_PATH" 2>/dev/null && pwd || echo "$WORKTREE_PATH")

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

case "$EVENT" in
  WorktreeCreate|worktree_create|create)
    # Resolve the main repo root from the worktree's .git file.
    # A linked worktree has .git as a file: "gitdir: /main/.git/worktrees/<name>"
    GIT_FILE="$WORKTREE_PATH/.git"
    MAIN_ROOT=""

    if [[ -f "$GIT_FILE" ]]; then
      GITDIR_LINE=$(grep '^gitdir:' "$GIT_FILE" 2>/dev/null || true)
      if [[ -n "$GITDIR_LINE" ]]; then
        ADMIN_DIR="${GITDIR_LINE#gitdir: }"
        # Make absolute if relative
        if [[ "$ADMIN_DIR" != /* ]]; then
          ADMIN_DIR="$WORKTREE_PATH/$ADMIN_DIR"
        fi
        # commondir points (relative to admin dir) to the main .git dir
        if [[ -f "$ADMIN_DIR/commondir" ]]; then
          COMMONDIR=$(cat "$ADMIN_DIR/commondir" 2>/dev/null || true)
          if [[ "$COMMONDIR" != /* ]]; then
            COMMONDIR="$ADMIN_DIR/$COMMONDIR"
          fi
          # Resolve symlinks / relative components
          MAIN_GIT=$(cd "$COMMONDIR" 2>/dev/null && pwd || echo "")
          if [[ -d "$MAIN_GIT" ]]; then
            MAIN_ROOT=$(dirname "$MAIN_GIT")
          fi
        fi
      fi
    fi

    # Fallback: try git rev-parse from the worktree dir itself
    if [[ -z "$MAIN_ROOT" ]]; then
      COMMON=$(cd "$WORKTREE_PATH" 2>/dev/null && git rev-parse --git-common-dir 2>/dev/null || true)
      if [[ -n "$COMMON" ]]; then
        if [[ "$COMMON" != /* ]]; then
          COMMON="$WORKTREE_PATH/$COMMON"
        fi
        MAIN_GIT=$(cd "$COMMON" 2>/dev/null && pwd || echo "")
        if [[ -d "$MAIN_GIT" ]]; then
          MAIN_ROOT=$(dirname "$MAIN_GIT")
        fi
      fi
    fi

    TRACE_MCP_BIN=$(resolve_cli || true)

    if [[ -z "$MAIN_ROOT" ]]; then
      # Can't determine main root — fall back to indexing the worktree itself
      if [[ -n "$TRACE_MCP_BIN" ]]; then
        nohup "$TRACE_MCP_BIN" add "$WORKTREE_PATH" --force --json \
          </dev/null >/dev/null 2>&1 &
        disown 2>/dev/null || true
      fi
      exit 0
    fi

    # Check whether the main repo is already registered and indexed. The
    # registry lives under the resolved state home (was hard-coded ~/.trace-mcp).
    REGISTRY="$STATE_HOME/registry.json"
    NEEDS_INDEX=true
    if [[ -f "$REGISTRY" ]] && command -v jq >/dev/null 2>&1; then
      LAST_INDEXED=$(jq -r --arg r "$MAIN_ROOT" '.projects[$r].lastIndexed // empty' "$REGISTRY" 2>/dev/null || true)
      if [[ -n "$LAST_INDEXED" && "$LAST_INDEXED" != "null" ]]; then
        NEEDS_INDEX=false
      fi
    fi

    if [[ "$NEEDS_INDEX" == "true" && -n "$TRACE_MCP_BIN" ]]; then
      # Main repo not yet indexed — index it in the background
      nohup "$TRACE_MCP_BIN" add "$MAIN_ROOT" --json </dev/null >/dev/null 2>&1 &
      disown 2>/dev/null || true
    fi
    # else: main repo already indexed; serve will share its DB automatically
    ;;

  WorktreeRemove|worktree_remove|remove)
    # The main repo's DB is shared — do not delete it. Only the worktree's
    # branch index goes; the daemon matches it by the sidecar it wrote.
    if command -v curl >/dev/null 2>&1 && command -v jq >/dev/null 2>&1; then
      PORT="${TRACE_MCP_DAEMON_PORT:-3741}"
      ENC=$(jq -rn --arg p "$WORKTREE_PATH" '$p|@uri' 2>/dev/null || true)
      # State-changing /api route: attach the per-install token when present.
      TOKEN=""
      if [[ -f "$STATE_HOME/daemon-token" ]]; then
        TOKEN=$(tr -d '\r\n' < "$STATE_HOME/daemon-token" 2>/dev/null || true)
      fi
      if [[ -n "$ENC" ]]; then
        curl -sS --max-time 2 -o /dev/null -X DELETE \
          -H "X-Trace-Token: ${TOKEN}" \
          "http://127.0.0.1:${PORT}/api/projects/worktree?project=${ENC}" 2>/dev/null || true
      fi
    fi
    ;;
esac

exit 0
