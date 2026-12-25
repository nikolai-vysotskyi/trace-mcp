#!/usr/bin/env bash
# trace-mcp-reindex v0.8.0
# trace-mcp PostToolUse auto-reindex hook
# Daemon-first: posts to the running daemon's /api/projects/reindex-file
# endpoint via curl (no Node startup). Falls back to a cold subprocess
# only when the daemon is unreachable.
#
# v0.5 changes (TRA-694 — the dispatch no longer blocks the agent):
#   - Notifying the daemon that a file changed is fire-and-forget: nothing
#     here consumes the result. (Until #1480 the daemon answered only after
#     the reindex had finished; see v0.7.)
#     Yet the curl ran in the foreground, so every edit paid its round trip —
#     p50 372 ms on the happy path, and the full `--max-time 2` ceiling
#     whenever the daemon was up but not answering. Measured over 16,440
#     recorded runs: 12,215 s (3 h 24 min) of agent wall clock, 70% of it on
#     timeouts. The whole dispatch is now detached; the hook returns in ~5 ms.
#   - Fixed the failure classification. `curl -w '%{http_code}'` prints "000"
#     itself on connection failure AND exits non-zero, so the old
#     `|| echo "000"` appended a second one: HTTP_CODE became "000000", which
#     matched no case arm and was recorded as `other`. Every connection
#     failure in the history is mislabelled, and `no-daemon` — which the tests
#     believed they covered — never occurred once in 16,440 lines.
#
# v0.6 changes (TRA-2032 — daemon answered 404 project-not-registered on
# nearly half of all dispatches):
#   - Canonicalize PROJECT_ROOT and FILE_PATH through the same symlink
#     resolution before posting. `path.resolve` on the daemon side never
#     resolves symlinks, so on macOS the same checkout was `/tmp/x` to the
#     hook and `/private/tmp/x` to the daemon (or the reverse) and every such
#     Edit paid a cold CLI spawn. Both paths go through one spelling, or the
#     daemon's lexical inside-root check would 400 a canonical root paired
#     with an aliased file.
#   - Record the project root on every stats line so the next "hook always
#     falls back" QA run can correlate 404s to the missed root from the
#     stats file alone (previously the line carried no root at all).
#
# v0.7 changes (#1480 — a healthy daemon was recorded as `no-daemon`):
#   - The daemon now answers 202 once the request is queued, instead of after
#     the incremental reindex. On a ~27k-symbol project that reindex took
#     ~2.4 s, so nearly every edit hit `--max-time 2`, was classified
#     `no-daemon`, and spawned a cold `trace-mcp index-file` for a file the
#     daemon was already indexing.
#   - A curl timeout AFTER the TCP connect succeeded (exit 28 with
#     `num_connects` >= 1) means the daemon has the request; it is recorded as
#     `daemon`/`timeout` and no CLI fallback is spawned. A refused or timed
#     out connect is still `no-daemon`, and so is a daemon that died mid
#     request (SIGKILL closes the socket: curl exits 52/56, not 28). The
#     connect test is `num_connects`, not `time_connect`: curl before 7.61
#     prints time_connect with three decimals, so a localhost connect reads
#     as 0.000.
#
# v0.8 changes (wave 5):
#   - Only stdin parsing + extension filter run in the foreground. The git
#     rev-parse project-root probe, realpath/python canonicalization, clock
#     probe, curl and fallback CLI all happen inside the detached dispatch,
#     so an Edit's hook return no longer pays for subprocesses whose result
#     only the background job consumes.
#   - One jq call parses tool_name + file_path (NUL-separated); missing jq or
#     malformed JSON exits 0 silently.
#   - Stats home uses the same precedence as src/global.ts:
#     TRACE_MCP_DATA_DIR → TRACE_MCP_HOME → TRACE_HOME → ~/.trace.
#   - `.mts`/`.cts` count as code; `.mdx`/`.css`/`.scss`/`.sql` skip early.

set -uo pipefail

# jq is required for JSON input and stats lines. Missing jq: silent no-op.
command -v jq >/dev/null 2>&1 || exit 0

INPUT=$(cat 2>/dev/null || true)
[[ -n "$INPUT" ]] || exit 0

TOOL_NAME_JSON=""; FILE_PATH=""; JSON_OK=""
{
  IFS= read -r -d '' TOOL_NAME_JSON || true
  IFS= read -r -d '' FILE_PATH || true
  IFS= read -r -d '' JSON_OK || true
} < <(printf '%s' "$INPUT" | jq -j '
  def s: if . == null then "" elif type == "string" then . else "" end;
  (((.tool_input? // {}) | if type == "object" then . else {} end) | .file_path) as $f
  | [ (.tool_name | s), ($f | s), "ok" ] | join("\u0000") + "\u0000"
' 2>/dev/null || true)
[[ "$JSON_OK" == "ok" ]] || exit 0

TOOL_NAME="${CLAUDE_TOOL_NAME:-$TOOL_NAME_JSON}"

# Only handle edit-like tools
case "$TOOL_NAME" in
  Edit|Write|MultiEdit) ;;
  *) exit 0 ;;
esac

[[ -n "$FILE_PATH" ]] || exit 0

# Code file extensions to reindex
CODE_EXT_RE='\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro|blade\.php)$'

# Non-code extensions — skip silently
NONCODE_EXT_RE='\.(md|mdx|json|jsonc|yaml|yml|toml|ini|cfg|env|txt|html|css|scss|sql|xml|csv|svg|lock|log|sh|bash|zsh|fish|ps1|bat|cmd|dockerfile|dockerignore|gitignore|gitattributes|editorconfig|prettierrc|eslintrc|stylelintrc)$'

# Skip non-code files
if printf '%s' "$FILE_PATH" | grep -qiE "$NONCODE_EXT_RE"; then
  exit 0
fi

# Skip if not a recognised code file
if ! printf '%s' "$FILE_PATH" | grep -qiE "$CODE_EXT_RE"; then
  exit 0
fi

# Everything below runs in the detached subshell: none of it is needed to
# decide whether this edit should be reindexed.
run_dispatch() {
  # Resolve project root: prefer git toplevel, then walk up looking for
  # .git or trace-mcp.config.json. Skip silently when the file isn't in a
  # tracked project.
  local PROJECT_ROOT="" FILE_DIR dir
  FILE_DIR=$(dirname "$FILE_PATH")
  if command -v git >/dev/null 2>&1; then
    PROJECT_ROOT=$(cd "$FILE_DIR" 2>/dev/null && git rev-parse --show-toplevel 2>/dev/null || true)
  fi
  if [[ -z "$PROJECT_ROOT" ]]; then
    dir="$FILE_DIR"
    while [[ "$dir" != "/" && -n "$dir" ]]; do
      if [[ -d "$dir/.git" || -f "$dir/trace-mcp.config.json" ]]; then
        PROJECT_ROOT="$dir"
        break
      fi
      dir=$(dirname "$dir")
    done
  fi
  [[ -n "$PROJECT_ROOT" ]] || return 0

  # TRA-2032: canonicalize symlink aliases (macOS /tmp -> /private/tmp) so the
  # posted root matches the spelling the daemon registered. realpath first
  # (ships on macOS 15+ and GNU), python3's non-strict realpath as the portable
  # fallback (never fails lexically, even for not-yet-existing paths), else keep
  # the path as-is.
  canon_path() {
    local p="$1" out=""
    out=$(realpath "$p" 2>/dev/null) || out=""
    if [[ -z "$out" ]]; then
      out=$(python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$p" 2>/dev/null) || out=""
    fi
    if [[ -z "$out" ]]; then
      printf '%s' "$p"
    else
      printf '%s' "$out"
    fi
  }
  PROJECT_ROOT=$(canon_path "$PROJECT_ROOT")
  FILE_PATH=$(canon_path "$FILE_PATH")

  # Daemon port: env override, then default 3741.
  local PORT="${TRACE_MCP_DAEMON_PORT:-3741}"

  # Stats file — best-effort JSONL telemetry for `daemon stats`.
  # State home precedence matches src/global.ts:
  # TRACE_MCP_DATA_DIR → TRACE_MCP_HOME → TRACE_HOME → ~/.trace.
  local _raw_home STATS_HOME STATS_FILE STATS_MAX_BYTES
  _raw_home="${TRACE_MCP_DATA_DIR:-${TRACE_MCP_HOME:-${TRACE_HOME:-}}}"
  if [[ -n "$_raw_home" ]]; then
    case "$_raw_home" in
      "~") _raw_home="$HOME" ;;
      "~"/*) _raw_home="$HOME/${_raw_home#\~/}" ;;
    esac
    STATS_HOME="$_raw_home"
  else
    STATS_HOME="$HOME/.trace"
  fi
  STATS_FILE="$STATS_HOME/hook-stats.jsonl"
  STATS_MAX_BYTES=$((10 * 1024 * 1024))

  # Per-install daemon token. State-changing /api routes require it; a missing
  # file means an old daemon that did not gate them, so the request still works.
  local DAEMON_TOKEN=""
  if [[ -f "$STATS_HOME/daemon-token" ]]; then
    DAEMON_TOKEN=$(tr -d '\r\n' < "$STATS_HOME/daemon-token" 2>/dev/null || true)
  fi

  # Portable millisecond clock. Prefer EPOCHREALTIME (bash 5) — strip the
  # decimal point to get ms. Fall back to GNU date, then python.
  #
  # The strategy is resolved ONCE, at load. The previous version re-probed on
  # every call, so under bash 3.2 (macOS system bash — no EPOCHREALTIME) each
  # now_ms cost three processes (date + grep + python3) and a hook run cost
  # nine, purely to read a clock. That is the slowest path in the hook and the
  # widest window for anything watching it to time out.
  local MS_CLOCK
  if [[ -n "${EPOCHREALTIME:-}" ]]; then
    MS_CLOCK=bash
  else
    local _ms_probe
    _ms_probe=$(date +%s%3N 2>/dev/null || true)
    if [[ "$_ms_probe" =~ ^[0-9]+$ ]]; then
      MS_CLOCK=date
    else
      MS_CLOCK=python3
    fi
  fi

  now_ms() {
    case "$MS_CLOCK" in
      bash)
        local s="${EPOCHREALTIME%.*}"
        local us="${EPOCHREALTIME#*.}"
        # us is always 6 digits in bash 5; take first 3 for ms.
        printf '%s%s' "$s" "${us:0:3}"
        ;;
      date) date +%s%3N ;;
      *) python3 -c 'import time; print(int(time.time()*1000))' 2>/dev/null || echo 0 ;;
    esac
  }

  write_stat() {
    local path_kind="$1"
    local reason="$2"
    local wall_ms="$3"
    # Callers already read the clock to close out WALL_MS — reuse it rather
    # than paying for another reading.
    local ts="$4"
    # TRA-2032: the project root, so 404/respond-miss lines can be correlated to
    # the missed root from the stats file alone. Built with jq (already a hard
    # hook dependency for input parsing) so arbitrary bytes in the path can't
    # break the JSONL line.
    local project="${5:-}"
    mkdir -p "$STATS_HOME" 2>/dev/null || return 0
    # Rotate when over ~10 MB. Truncate (not delete) so concurrent appenders
    # keep their fd alive; data loss is acceptable for telemetry.
    if [[ -f "$STATS_FILE" ]]; then
      local size
      # Same GNU/BSD split as rotate_log in trace-mcp-launcher.sh (TRA-707): GNU
      # stat reads `-f%z FILE` as a filesystem query, prints a report on stdout
      # and exits 1, so a single `a || b` substitution captures that report with
      # the fallback's number stuck on the end. Here it was worse than a missed
      # rotation — `[[ x -gt y ]]` on that string prints a bash syntax error to
      # stderr. Try each form separately and require a plain number.
      size=$(stat -c%s "$STATS_FILE" 2>/dev/null) || size=''
      case "$size" in
        ''|*[!0-9]*) size=$(stat -f%z "$STATS_FILE" 2>/dev/null) || size='' ;;
      esac
      case "$size" in
        ''|*[!0-9]*) size=0 ;;
      esac
      if [[ "$size" -gt "$STATS_MAX_BYTES" ]]; then
        : > "$STATS_FILE" 2>/dev/null || true
      fi
    fi
    # Single jq for atomic-ish append; JSONL tolerates interleaved whole lines.
    # Wrap in a subshell with stderr suppressed so bash's own redirection errors
    # (e.g. read-only stats dir) never leak to the caller. `-c` keeps one event
    # on one line — without it jq pretty-prints and the file stops being JSONL.
    ( jq -nc --argjson ts "$ts" --arg path "$path_kind" --arg reason "$reason" \
        --argjson wallclock_ms "$wall_ms" --arg project "$project" \
        '{ts:$ts,path:$path,reason:$reason,wallclock_ms:$wallclock_ms,project:$project}' \
        >> "$STATS_FILE" ) 2>/dev/null || true
  }

  resolve_cli() {
    local c
    command -v trace-mcp >/dev/null 2>&1 && { command -v trace-mcp; return 0; }
    for c in \
      "$STATS_HOME/bin/trace" \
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

  # Wallclock for the dispatch attempt.
  local START_MS END_MS WALL_MS HTTP_CODE REASON
  START_MS=$(now_ms)

  # Try daemon first — single curl, ~5 ms RTT. No Node startup.
  # `-w '%{http_code} %{num_connects}'` yields "000" on any pre-HTTP failure
  # (refused, timeout, DNS) and num_connects 0 when the TCP connect never
  # completed. The printed code is the main signal and `|| echo` here corrupts
  # it (see v0.5); the exit status only tells a timeout apart (see v0.7).
  local CURL_OUT CURL_RC CONNECTS
  CURL_OUT=$(curl -sS --max-time 2 -o /dev/null -w '%{http_code} %{num_connects}' -X POST \
      -H 'Content-Type: application/json' \
      -H "X-Trace-Token: ${DAEMON_TOKEN}" \
      -d "$(jq -n --arg p "$PROJECT_ROOT" --arg f "$FILE_PATH" '{project:$p,path:$f}')" \
      "http://127.0.0.1:${PORT}/api/projects/reindex-file" 2>/dev/null) && CURL_RC=0 || CURL_RC=$?
  HTTP_CODE="${CURL_OUT%% *}"
  CONNECTS=""
  [[ "$CURL_OUT" == *" "* ]] && CONNECTS="${CURL_OUT#* }"
  # Empty means curl is missing or died before writing anything — same
  # observable state as a refused connection.
  [[ -z "$HTTP_CODE" ]] && HTTP_CODE="000"

  END_MS=$(now_ms)
  WALL_MS=$((END_MS - START_MS))

  if [[ "$HTTP_CODE" =~ ^2[0-9][0-9]$ ]]; then
    write_stat "daemon" "ok" "$WALL_MS" "$END_MS" "$PROJECT_ROOT"
    return 0
  fi

  # v0.7 (#1480): timed out (curl exit 28) after the connect succeeded — the
  # daemon has the request and will run it. A cold `index-file` here would
  # only index the same file a second time.
  if [[ "$CURL_RC" == "28" && "$CONNECTS" =~ ^[0-9]+$ && "$CONNECTS" -ge 1 ]]; then
    write_stat "daemon" "timeout" "$WALL_MS" "$END_MS" "$PROJECT_ROOT"
    return 0
  fi

  # Classify failure for stats. 000 here = the connect itself failed or timed
  # out (refused, no listener) — a timeout after connect returned above.
  case "$HTTP_CODE" in
    400) REASON="400" ;;
    404) REASON="404" ;;
    503) REASON="503" ;;
    5*)  REASON="5xx" ;;
    000) REASON="no-daemon" ;;
    *)   REASON="other" ;;
  esac

  # Fallback: cold spawn (legacy behavior). Only hit when daemon is down.
  # Phase 5+7 audit fix: `nohup ... &` returns immediately after fork, so any
  # duration we measure post-fork is just the spawn cost — NOT the cold CLI
  # reindex duration the user actually pays. Record only the curl wallclock so
  # `daemon stats` shows the cost of *detecting* the daemon is down, not a
  # misleading fake reindex time.
  local TRACE_MCP_BIN
  TRACE_MCP_BIN=$(resolve_cli || true)
  if [[ -n "$TRACE_MCP_BIN" ]]; then
    nohup "$TRACE_MCP_BIN" index-file "$FILE_PATH" </dev/null >/dev/null 2>&1 &
    write_stat "cli" "$REASON" "$WALL_MS" "$END_MS" "$PROJECT_ROOT"
  else
    write_stat "skipped" "$REASON" "$WALL_MS" "$END_MS" "$PROJECT_ROOT"
  fi
}

# Detach. Redirecting all three fds is not cosmetic: a background job that
# keeps the hook's stdout open makes the caller block reading that pipe until
# the job ends, which would reinstate exactly the wait we are removing.
run_dispatch </dev/null >/dev/null 2>&1 &
disown 2>/dev/null || true

exit 0
