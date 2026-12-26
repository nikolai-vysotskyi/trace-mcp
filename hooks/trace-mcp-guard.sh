#!/usr/bin/env bash
# trace-mcp-guard v0.21
# REQUIRES: trace-mcp >= 1.32.7   (status JSON sentinel introduced in this version)
#
# v0.21 quality pass (hooks wave 5):
#   - Robust input/config handling: missing jq, malformed stdin JSON and empty
#     tool names exit 0 silently instead of aborting under `set -e` (fail-open
#     with no JSON is not a deny). Non-guarded tools exit before any sentinel,
#     sha256, stat or state-directory work.
#   - All tool_input fields are parsed in one NUL-delimited jq call instead of
#     5-6 separate jq forks; hasher/stat/date are resolved once. Status JSON is
#     read in one jq call. No eager mkdir of the state home unless a bypass is
#     written.
#   - Valid JSON envelope for arbitrary user text: reason/context are emitted
#     through jq --arg (Grep patterns with `\d` or `"`, quoted paths, newlines
#     no longer break deny JSON and get dropped).
#   - The StateEngine hint no longer short-circuits the turn: it is attached on
#     an allowing exit and deferred when a deny/security rule wins, so a `.env`
#     Read on the hint turn is still blocked.
#   - Fewer false positives: Grep on a non-code file path / excluded dir /
#     out-of-repo path, Glob under excluded dirs or outside the project, and
#     boundary-safe EXCLUDE/SOURCE match on commands. `.mts`/`.cts` are code.
#   - .env safety: Bash secret detection is token-based (pipes/redirections and
#     a trailing .env.example can no longer hide `cat .env`), template variants
#     are exempted per token, and Grep/Glob env patterns are anchored so
#     `.environment`/`*.envrc` are not false positives.
#   - Conciser route messages for token economy; behavior and guards unchanged.
#   - Works with TRACE_MCP_HOME / TRACE_HOME state-home overrides and modern
#     ~/.trace/bin/trace launcher path (legacy ~/.trace-mcp still supported).
#
# v0.20 changes (GH #1481 — linked git worktrees):
#   - A linked worktree is served from the MAIN checkout's index, so the index
#     holds the main version of every file the branch changed. The guard had no
#     worktree notion: the sentinel is hashed by the main root, the walk up from
#     a worktree path never reaches it, and the session read as "server not
#     running" — strict routing off for the whole session.
#   - The hook now detects a linked worktree (pure bash, reads .git metadata,
#     no subprocess in a main checkout) and, when no sentinel is found for the
#     worktree path (or only a stale one), falls back to the main checkout's
#     sentinel and consultation markers.
#   - Read (and Grep with a file path) on a file the worktree changed relative
#     to the main checkout's HEAD — `git diff --name-only <main HEAD>` plus
#     untracked files, cached TRACE_MCP_GUARD_WORKTREE_TTL seconds (default 5)
#     — is allowed without a consultation: trace would answer with the main
#     version. Files modified on disk since the cache was written count too.
#     Everything else is routed exactly as in a main checkout.
#   - Outside a linked worktree nothing changes.
#
# v0.19 changes (TRA-1791 — unresolvable-session fallback):
#   - The guard knew only "daemon alive / daemon dead". A session whose MCP
#     client connected with an unusable root (cwd=/ → dangerous hint dropped
#     → ambiguous over N registered projects) has a LIVE daemon and can never
#     earn a consultation marker — every trace call 400s — so each code Read
#     stayed BLOCKED until the 5-deny auto-degrade tripped, expired, and
#     tripped again. The loop users felt as "the guard randomly blocks Reads".
#   - The daemon now persists unresolvable /mcp resolutions to
#     <state home>/status/trace-mcp-daemon.json (daemon-global: an ambiguous
#     failure has no project to attribute it to). When that file shows a
#     FRESH unresolvable resolution, this session holds ZERO consultation
#     markers, and the session already suffered UNRESOLVABLE_MIN_DENIES
#     (default 2) denies, the hook allows with a warning instead of denying:
#     consultation is impossible here, not skipped. First denies stay strict
#     so healthy sessions keep the "call get_outline first" nudge, and a
#     per-session latch keeps the session usable (no re-block loop) until a
#     marker proves the channel healed. No daemon file (older server) behaves
#     exactly as v0.18.
#
# v0.18 changes (TRA-1088 — find the sentinel from a subdirectory):
#   - Resolves the project root by walking up from the cwd to the nearest
#     ancestor a server has claimed, instead of demanding that the cwd itself
#     be the root the MCP client launched with. Working one directory down —
#     a checked-out repo, a monorepo package — made the guard report a live
#     session as dead and wave every Read/Grep through.
#   - `/` is never accepted as that ancestor: a registry row for `/` is a known
#     pathology (TRA-37) and sits on the walk of every path.
#
# v0.17 changes (TRA-763 — StateEngine discovery hint):
#   - Counts guarded tool calls per session and, on the 30th (default,
#     TRACE_MCP_STATE_HINT_TURNS), emits one advisory additionalContext
#     pointing at load_tools + trace_state_init. TRA-724 measured the
#     break-even for that loop at turns 25-28; the seven schemas are kept off
#     the default `minimal` preset for the short sessions that lose, which
#     left the feature unreachable in the long ones that win.
#   - Silent when the channel is dead, when TRACE_MCP_PRESET already
#     advertises the tools, when state.db has been written since the session
#     started, and after the one shot. Never blocks.
#
# v0.16 changes (TRA-869 — sentinels moved out of $TMPDIR):
#   - The heartbeat, status, consultation-marker and bypass paths are read from
#     <state home>/status/ first, $TMPDIR second. $TMPDIR is per-process: the
#     server is spawned by the MCP client and this hook by the agent harness,
#     and on macOS they routinely hold different values. Measured live: the
#     server refreshed /var/folders/.../T/trace-mcp-alive-<hash> every 5s while
#     the hook looked in /tmp/multica-task-<id>/, so every call reported
#     "trace-mcp server not running" and degraded to the Read/Grep fallback,
#     against a healthy connected session.
#   - The $TMPDIR fallback keeps a server older than that fix discoverable.
#
# v0.15.1 changes (TRA-845 — Bash branch had no liveness fallback):
#   - Read, Grep and Glob all degrade to allow-with-warning when trace-mcp is
#     unreachable (no heartbeat, stale heartbeat, stalled channel, transport
#     mismatch, manual or auto bypass). The Bash branch never checked any of
#     it, so with the daemon stopped `grep -rn foo src/`, `cat src/x.ts`,
#     `ls src/`, `git diff src/x.ts` and `cmd < src/x.ts` were hard-denied
#     while the tools they redirect to could not answer either.
#   - Each of those six deny sites now calls bash_fallback_if_unavailable
#     first. Ordinary Bash calls (builds, tests, git status) stay silent, and
#     the .env rule stays unconditional — it is a secrets rule, not a
#     navigation-cost tradeoff.
#
# v0.15 changes (guard v2 — TRA-711, navigation streak gate):
#   - The guard no longer intervenes on an isolated navigation call. TRA-705
#     measured the trace path at 1.45x the cost of a bare grep agent on a light
#     navigation question with identical correctness (27/30 vs 27/30) — routing
#     that question through us is a measured regression, not a saving. The win
#     is on multi-step work (1.39x our way), so the guard now waits for the
#     session to actually be crawling.
#   - Navigation-class denies (Read/Grep/Glob/Bash code exploration/git
#     show|diff|log -p) now fire from the TRACE_MCP_GUARD_NAV_MIN'th (default 3)
#     navigation attempt within TRACE_MCP_GUARD_NAV_WINDOW seconds (default
#     300). Below that the hook exits silently.
#   - Relationship questions ("who calls X", "what breaks if I change Y",
#     "which tests cover Z") bypass the gate and are routed from the first
#     call — that is the shape where the advantage is measured. The
#     UserPromptSubmit hook (v0.3.0) sets the flag and resets the streak on
#     each new user prompt.
#   - Security rules (.env) and Agent(Explore) are unaffected: they are not
#     navigation-cost tradeoffs.
#
# v0.14 changes (fixes TRA-152 — recursive/pathless grep-cat bypass):
#   - The Bash grep/rg/find/cat/head/tail/etc. code-exploration rule required
#     a code-file extension at the very END of the command string ($-anchored
#     CODE_EXT_RE). That never matched recursive/pathless forms with no
#     filename at all (`grep -rn foo src/`, `grep -rln -i avif app/`), nor
#     commands where the filename isn't the last token (`cat src/App.tsx |
#     wc -l`) — the dominant real-world shape of these commands.
#   - Fix: the rule now also fires on a known source-tree directory argument
#     (same SOURCE_DIR_RE heuristic the ls/find rule already used), and the
#     extension check itself no longer requires the match to be at the end
#     of the command.
#
# v0.13 changes (transport-aware liveness — fixes GH #297):
#   - Status JSON now carries `transport` ("stdio" | "http" — which command
#     produced the sentinel). If PROJECT_ROOT/.mcp.json declares a different
#     transport for trace-mcp, the heartbeat is proof of the WRONG process
#     being alive (e.g. a leftover `serve-http` while the client is
#     configured for stdio `serve`) — treated as dead instead of trusted.
#   - `mcp_sessions_active == 0` now marks the channel dead unconditionally
#     (previously only checked when tool_calls_total > 0, which meant "no
#     client ever connected" was invisible to the stall detector).
#   - Requires trace-mcp server writing the `transport` field (schema 2);
#     older status JSON without it simply skips the transport check.
#
# v0.11 changes (enforcement tier — TRACE_MCP_ENFORCE):
#   - New env var TRACE_MCP_ENFORCE with three values:
#       advisory (DEFAULT): warn on stderr, allow the tool call (exit 0).
#       strict:             hard-deny via permissionDecision:deny JSON.
#                           The denial message names the trace-mcp route to use.
#       off:                fully silent, always allow (exit 0).
#     Unknown/typo value falls back to advisory (never hard-blocks on bad input).
#   - Exemptions that always pass even under strict:
#       * Read with offset/limit present (targeted pre-Edit reads).
#       * Non-code files (.md/.json/.yaml/.env/config).
#       * Paths outside the project root (not in an indexed repo).
#       * Anything the heartbeat/bypass logic would already allow (MCP down).
#   - scripts/trace-mcp-enable-guard.sh gains a --strict flag that writes
#     TRACE_MCP_ENFORCE=strict into the hook's env block in settings.json.
#     Running without --strict (re)sets TRACE_MCP_ENFORCE=advisory.
#
# v0.10 changes (fix wave for hook over-triggering):
#   - Agent verb allowlist expanded: compare/audit/benchmark/measure/verify/
#     evaluate/rewrite/convert/expand/reduce/flip/validate/inspect/add/
#     remove/delete/update/enable/disable/wire/port/extract/inline/flatten/
#     harden/patch/bump/rename/move/split/merge/drop/introduce/replace/
#     annotate/optimize/profile/debug — these are concrete actions, not
#     exploration. Allowlist now matches ANY word in the description, so
#     multi-word descriptions like "add empty-index warning to co_changes"
#     and "reduce fps in scanners" are correctly allowed.
#   - Opt-in hook backoff (TRACE_MCP_GUARD_BACKOFF_LIMIT, default off): when
#     set to N, the same advice category goes silent after N hits in one
#     session. Default is off to keep legacy behaviour intact.
#   - `git stash list/show/pop/push/drop/save/apply` and
#     `git show stash@{N}[:path]` are now allowed regardless of file
#     extension — stash extraction is a git-internal op, not source reading.
#   - `ls`/`find` on /tmp, /var, /private, /usr, /etc, $HOME, plus existing
#     dist/build/.git exclusions, are explicitly whitelisted.
#   - Heartbeat-dead fallback message no longer promises "within 30s" —
#     it now reads: "If MCP is unreachable, fall back to native tools."
# trace-mcp PreToolUse guard
# Routes Read/Grep/Glob/Bash/Agent on source code files through trace-mcp.
#
# v0.9 changes:
#   - .md "doc tour" detection: when N+ markdown files are read inside source
#     directories in one session (per-feature docs co-located with code), the
#     hook injects a get_feature_context / get_task_context hint via
#     additionalContext. Read still passes — this is a nudge, not a block.
#     README/CHANGELOG/LICENSE in repo root are unaffected.
#   - `ls` on source-tree paths is now denied (e.g. `ls src/...`,
#     `ls /abs/.../packages/foo/`), redirecting to get_project_map / get_outline.
#     Plain `ls`, `ls .`, `ls -la`, `ls dist/`, `ls node_modules/...` keep working.
#
# Three modes (TRACE_MCP_GUARD_MODE env, default strict):
#   - strict   : block code Read/Grep/Glob until trace-mcp consultation;
#                full enforcement.
#   - coach    : never block; instead inject the trace-mcp suggestion as
#                additionalContext on every call that *would* have been
#                denied. Designed for first-week users — value without
#                friction; auto-promotes to strict via the desktop app.
#   - off      : disable the hook entirely.
#
# Stall detection (v0.8): the server now writes a rich JSON status sentinel
# (trace-mcp-status-{hash}.json). The hook reads `last_successful_tool_call_at`
# and treats a long quiet period (>5min) with no recent calls as a stalled
# MCP channel — auto-fallback without waiting for 5 denied attempts.
#
# Earlier fallback paths still apply:
#   - Manual bypass via scripts/trace-mcp-{disable,enable}-guard.sh.
#   - Auto-degradation when N denies pile up with zero consultation markers.
#
# Design (v0.7 — closes the retry-bypass loophole from v0.6):
#
#   1. Consultation markers are the ONLY way to unlock Read on a code file.
#      Calling get_outline / get_symbol / find_usages / etc. on a file makes
#      the trace-mcp server write a marker; the hook reads it and allows
#      subsequent Read. There is no longer a "retry once and you're in" path.
#
#   2. Heartbeat sentinel handles the legitimate fallback case. The trace-mcp
#      server periodically touches $TMPDIR/trace-mcp-alive-{projectHash}. If
#      the file is missing or older than $STALE_THRESHOLD_SEC, the server is
#      considered unavailable and Read is allowed with a warning. This covers
#      crashed servers, "session not found", and not-yet-started servers
#      without giving the agent a knob to bypass a healthy server.
#
#   3. Repeat-deny escalation. When the agent retries Read on a file without
#      consulting trace-mcp first, the deny message escalates from advisory
#      to a hard imperative on the second attempt and beyond. The escalation
#      counter resets when a consultation marker appears.
#
#   4. Manual user override: TRACE_MCP_GUARD_OFF=1 fully bypasses the guard.
#      Intended for direct user shell sessions, not the agent.
#
# Install: add to ~/.claude/settings.json or .claude/settings.local.json
# See README.md for setup instructions.

set -euo pipefail

# ─── Manual user override ──────────────────────────────────────────
# Allow direct shell users to opt out without editing settings.json.
if [[ "${TRACE_MCP_GUARD_OFF:-0}" == "1" ]]; then
  exit 0
fi

# ─── Mode selection ────────────────────────────────────────────────
# Resolution order:
#   1. <PROJECT_ROOT>/.trace-mcp/guard-mode file (per-project, written at
#      registration by the CLI/daemon, and by the desktop app)
#   2. TRACE_MCP_GUARD_MODE env var (global default for non-app users)
#   3. "strict"
PROJECT_MODE_FILE="$(pwd)/.trace-mcp/guard-mode"
if [[ -f "$PROJECT_MODE_FILE" ]]; then
  GUARD_MODE=$(head -n1 "$PROJECT_MODE_FILE" 2>/dev/null | tr -d ' \t\n\r')
fi
GUARD_MODE="${GUARD_MODE:-${TRACE_MCP_GUARD_MODE:-strict}}"
case "$GUARD_MODE" in
  strict|coach|off) ;;
  *) GUARD_MODE="strict" ;;
esac

# Coach is a 7-day onboarding grace period, not a permanent setting. The
# desktop app promotes it to strict on expiry, but a project is now armed with
# coach at registration (TRA-341) and may never be opened in the app — so the
# hook expires it too. Clearing install-date makes this fire once; a later
# manual switch back to coach writes no date and so never expires.
PROJECT_INSTALL_DATE_FILE="$(pwd)/.trace-mcp/install-date"
if [[ "$GUARD_MODE" == "coach" && -f "$PROJECT_INSTALL_DATE_FILE" ]]; then
  INSTALLED_AT=$(head -n1 "$PROJECT_INSTALL_DATE_FILE" 2>/dev/null | tr -d ' \t\n\r')
  if [[ "$INSTALLED_AT" =~ ^[0-9]+$ ]] && (( $(date +%s) >= INSTALLED_AT + 7 * 24 * 60 * 60 )); then
    GUARD_MODE="strict"
    echo "strict" > "$PROJECT_MODE_FILE" 2>/dev/null || true
    rm -f "$PROJECT_INSTALL_DATE_FILE" 2>/dev/null || true
  fi
fi
if [[ "$GUARD_MODE" == "off" ]]; then
  exit 0
fi

# ─── Enforcement tier (TRACE_MCP_ENFORCE) ─────────────────────────
# Independent of GUARD_MODE. Controls what happens when the guard wants
# to deny a native tool call that trace-mcp can serve.
#
#   advisory — always allow + hint (overrides GUARD_MODE=strict).
#   strict   — always hard-deny (overrides GUARD_MODE=coach).
#   off      — silent, always allow (exit 0).
#   unset    — fall back to GUARD_MODE (back-compat; NEVER hard-block on typo/bad value).
#
# Resolution: TRACE_MCP_ENFORCE env var (set by scripts/trace-mcp-enable-guard.sh --strict).
# When unset, ENFORCE_TIER is empty — GUARD_MODE governs behaviour (back-compat).
ENFORCE_TIER="${TRACE_MCP_ENFORCE:-}"
case "$ENFORCE_TIER" in
  advisory|strict|off) ;;
  *) ENFORCE_TIER="" ;;   # unknown value → treat as unset; never hard-block on typo
esac
if [[ "$ENFORCE_TIER" == "off" ]]; then
  exit 0
fi

if ! command -v jq >/dev/null 2>&1; then
  exit 0   # no JSON parser: degrade silently, never emit non-JSON errors
fi

INPUT=$(cat 2>/dev/null || true)

# Parse every field the branches may need in ONE jq call. NUL-separated so
# quotes/newlines in patterns and paths survive verbatim (bash 3.2 compatible).
TOOL_NAME_JSON=""; SESSION_ID=""; HOOK_CWD=""; FILE_PATH=""; READ_OFFSET=""; READ_LIMIT=""
GREP_PATH=""; GREP_GLOB=""; GREP_TYPE=""; GREP_PATTERN=""; GLOB_PATTERN=""; GLOB_PATH=""
COMMAND=""; SUBAGENT_TYPE=""; DESCRIPTION=""; JSON_OK=""
if [[ -n "$INPUT" ]]; then
  {
    IFS= read -r -d '' TOOL_NAME_JSON || true
    IFS= read -r -d '' SESSION_ID || true
    IFS= read -r -d '' HOOK_CWD || true
    IFS= read -r -d '' FILE_PATH || true
    IFS= read -r -d '' READ_OFFSET || true
    IFS= read -r -d '' READ_LIMIT || true
    IFS= read -r -d '' GREP_PATH || true
    IFS= read -r -d '' GREP_GLOB || true
    IFS= read -r -d '' GREP_TYPE || true
    IFS= read -r -d '' GREP_PATTERN || true
    IFS= read -r -d '' COMMAND || true
    IFS= read -r -d '' SUBAGENT_TYPE || true
    IFS= read -r -d '' DESCRIPTION || true
    IFS= read -r -d '' TRACE_MODE || true
    IFS= read -r -d '' TRACE_OUTPUT_FORMAT || true
    IFS= read -r -d '' JSON_OK || true
  } < <(printf '%s' "$INPUT" | jq -j '
    def s: if . == null then "" elif type == "string" then .
           elif (type == "number" or type == "boolean") then tostring
           else "" end;
    ((.tool_input? // {}) | if type == "object" then . else {} end) as $ti
    | [ .tool_name, .session_id, .cwd, $ti.file_path, $ti.offset, $ti.limit,
        $ti.path, $ti.glob, $ti.type, $ti.pattern, $ti.command,
        $ti.subagent_type, $ti.description, $ti.mode, $ti.output_format ]
    | map(s) | join("\u0000") + "\u0000ok\u0000"
  ' 2>/dev/null || true)
fi
[[ "$JSON_OK" == "ok" ]] || exit 0

TOOL_NAME="${CLAUDE_TOOL_NAME:-$TOOL_NAME_JSON}"
# Tools outside the matcher are a fast no-op: no sentinel walk, no state dirs.
IS_TRACE_TOOL=0
case "$TOOL_NAME" in
  mcp__trace__*|mcp__trace-mcp__*|mcp__plugin_trace-mcp_trace__*)
    IS_TRACE_TOOL=1 ;;
  Read|Grep|Glob|Bash|Agent|Task|Write|Edit|MultiEdit|NotebookEdit|WebFetch|WebSearch) ;;
  *) exit 0 ;;
esac
SESSION_ID="${SESSION_ID:-default}"
PATTERN="$GREP_PATTERN"
# Grep and Glob both carry their search/glob pattern in tool_input.pattern.
GLOB_PATTERN="$GREP_PATTERN"
SUBAGENT_TYPE="${SUBAGENT_TYPE:-general-purpose}"

# ─── File-extension classifiers ────────────────────────────────────
# Code file extensions to guard
CODE_EXT_RE='\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro|blade\.php)$'

# Non-code extensions — always allow
NONCODE_EXT_RE='\.(md|mdx|json|jsonc|yaml|yml|toml|ini|cfg|txt|html|css|scss|sql|xml|csv|svg|lock|log|sh|bash|zsh|fish|ps1|bat|cmd|dockerfile|dockerignore|gitignore|gitattributes|editorconfig|prettierrc|eslintrc|stylelintrc)$'
# Same set for a fragment in a glob/pattern (not necessarily at end of string).
NONCODE_GLOB_RE='\.(md|mdx|json|jsonc|yaml|yml|toml|ini|cfg|txt|html|css|scss|sql|xml|csv|svg|lock|log|sh|bash|zsh|fish|ps1|bat|cmd|dockerfile|dockerignore|gitignore|gitattributes|editorconfig|prettierrc|eslintrc|stylelintrc)([^A-Za-z0-9]|$)'
# Excluded/vendored directories (boundary-safe: `/src/rebuild/x.ts` is not `build/`).
EXCLUDE_PATH_RE='(^|/)(node_modules|vendor|dist|build|coverage|\.git|\.trace-mcp|target|out)(/|$)'
EXCLUDE_DIR_CMD_RE='(^|[[:space:]/])(node_modules|vendor|dist|build|coverage|\.git|\.trace-mcp|target|out)/'

# .env files — always route through trace-mcp to prevent secret leakage
ENV_FILE_RE='\.env(\.[a-zA-Z0-9._-]+)?$'

# Example/template env files — committed to git, contain placeholders.
ENV_EXAMPLE_RE='\.env\.(example|examples|sample|samples|template|templates|dist|defaults?|docs?)$'

# Ask the TS classifier whether the path is a sensitive .env file. The
# classifier is the single source of truth for the secrecy model (see
# src/utils/env-classifier.ts) and recognises trust signals the shell
# cannot see — notably the "# Managed by <trusted-tool>" provenance
# header on tool-emitted files such as ~/.trace-mcp/launcher.env.
#
# Falls back to the filename-only regex when the CLI is missing,
# returns a non-JSON answer, or the path is a pattern rather than a
# real file (grep/glob arguments). The fallback preserves the legacy
# behaviour, so the hook never gets *less* strict on classifier failure.
# Resolve the trace-mcp CLI once (PATH first, then modern launcher shim, then
# legacy shim). Used by the env classifier and other best-effort calls.
trace_cli_path() {
  local c
  command -v trace-mcp >/dev/null 2>&1 && { command -v trace-mcp; return 0; }
  for c in "${TRACE_STATE_HOME:-$HOME/.trace}/bin/trace" "$HOME/.trace/bin/trace" "$HOME/.trace/bin/trace-mcp" "$HOME/.trace-mcp/bin/trace-mcp" "$HOME/.trace-mcp/bin/trace"; do
    [[ -n "$c" && -x "$c" ]] && { printf '%s' "$c"; return 0; }
  done
  # Bare `trace` on PATH last: macOS ships an unrelated /usr/bin/trace.
  c=$(command -v trace 2>/dev/null || true)
  case "$c" in
    ""|/usr/bin/trace|/bin/trace) ;;
    *) printf '%s' "$c"; return 0 ;;
  esac
  return 1
}

classify_env_tier() {
  local p="$1" cli out tier
  [[ -f "$p" ]] || return 0
  cli=$(trace_cli_path) || return 0
  if command -v timeout >/dev/null 2>&1; then
    out=$(timeout 3s "$cli" classify-env "$p" 2>/dev/null) || return 0
  elif command -v gtimeout >/dev/null 2>&1; then
    out=$(gtimeout 3s "$cli" classify-env "$p" 2>/dev/null) || return 0
  else
    out=$("$cli" classify-env "$p" 2>/dev/null) || return 0
  fi
  # Single-line compact JSON like {"tier":"managed","reasons":[...]}; parse the
  # tier without spawning sed/cut (parameter expansion on the quoted value).
  [[ "$out" =~ \"tier\"[[:space:]]*:[[:space:]]*\"([^\"]*)\" ]] || return 0
  tier="${BASH_REMATCH[1]}"
  printf '%s' "$tier"
}

is_sensitive_env_file() {
  local p="$1"
  [[ -n "$p" ]] || return 1
  printf '%s' "$p" | grep -qiE "$ENV_FILE_RE" || return 1
  printf '%s' "$p" | grep -qiE "$ENV_EXAMPLE_RE" && return 1
  case "$(classify_env_tier "$p")" in
    managed|template|not-env) return 1 ;;
  esac
  return 0
}

# True when a Grep path/glob or Glob pattern targets a sensitive .env file.
# Anchored so `.environment.ts` / `*.envrc` are not false positives, and
# template-only globs (.env.example, .env.{example,sample}) stay allowed.
env_pattern_is_sensitive() {
  local s="$1" base inner item
  [[ -n "$s" ]] || return 1
  # Match case-insensitively like ENV_FILE_RE / the old grep -qiE: `.ENV`
  # opens `.env` on the default case-insensitive macOS filesystem.
  base=$(printf '%s' "${s##*/}" | LC_ALL=C tr '[:upper:]' '[:lower:]')
  case "$base" in
    .env|.env.*)
      case "$base" in
        .env.example|.env.examples|.env.sample|.env.samples|.env.template|.env.templates|.env.dist|.env.default|.env.defaults|.env.doc|.env.docs) return 1 ;;
      esac
      if [[ "$base" == .env.*'{'*'}' ]]; then
        inner="${base#.env.}"
        inner="${inner#\{}"
        inner="${inner%\}}"
        local IFS=','
        for item in $inner; do
          case "$item" in
            example|examples|sample|samples|template|templates|dist|default|defaults|doc|docs) ;;
            *) return 0 ;;
          esac
        done
        return 1
      fi
      return 0 ;;
    # Template-only globs with a leading wildcard stay allowed.
    '*.env.example'|'*.env.examples'|'*.env.sample'|'*.env.samples'|'*.env.template'|'*.env.templates'|'*.env.dist'|'*.env.default'|'*.env.defaults'|'*.env.doc'|'*.env.docs') return 1 ;;
  esac
  # Any other glob that can name a dotenv file is sensitive — wildcard forms
  # like `**/.env*`, `*.env*`, `.env?`, `.env-*` and `*.env.local*` and
  # brace-expansion forms like `.env{,.local}` / `*.env{,.prod}` would
  # otherwise slip past the literal cases above and reach native Grep/Glob
  # before the navigation gate fires. Lookalikes such as `.environment.ts`
  # and `*.envrc` have a plain letter after `.env` and stay ordinary patterns.
  case "$base" in
    *'.env'|*'.env.'*|*'.env-'*|*'.env_'*|*'.env{'*|*'.env''*'*|*'.env''?'*|*'.env''['*)
      return 0 ;;
  esac
  return 1
}

# Token-boundary .env detection for shell commands (v0.21). An unanchored
# substring check both missed `cat .env | grep X` (anchored at end of the whole
# command) and exempted `diff .env .env.example` (example suffix at the end).
# Split on shell separators and test each filename basename; templates are
# exempted per token, not per whole command.
command_touches_sensitive_env() {
  local cmd="$1" tok base re example
  re='^\.env(\.[A-Za-z0-9._-]+)?$'
  example='^\.env\.(example|examples|sample|samples|template|templates|dist|defaults?|docs?)$'
  local tokens=()
  local IFS=$' \t\n|;&<>()'
  # Case-insensitive like the Read/Grep path checks: `.ENV` is `.env` on
  # case-insensitive filesystems.
  cmd=$(printf '%s' "$cmd" | LC_ALL=C tr '[:upper:]' '[:lower:]')
  read -r -a tokens <<< "$cmd" || true
  for tok in "${tokens[@]}"; do
    tok="${tok#[\"\'\`]}"; tok="${tok%[\"\'\`]}"
    base="${tok##*/}"
    base="${base%%[,:;\"\']*}"
    if [[ "$base" =~ $re ]] && [[ ! "$base" =~ $example ]]; then
      return 0
    fi
  done
  return 1
}

# Safe Bash command prefixes (full prefix or env-prefixed: `LC_ALL=C cmd`).
SAFE_BASH_RE='^((([A-Z_][A-Z0-9_]*=[^ ]*) +)*)(git|npm|npx|pnpm|yarn|bun|node|deno|cargo|go|make|mvn|gradle|docker|kubectl|helm|terraform|pip|poetry|uv|pytest|vitest|jest|phpunit|composer|artisan|rails|bundle|mix|dotnet|cmake|ninja|meson)( |$)'

# Cross-platform sha256 hash — resolve the hasher once, and strip the filename
# without forking cut on every call.
HASH_STYLE=""
if command -v sha256sum >/dev/null 2>&1; then
  HASH_STYLE=gnu
elif command -v shasum >/dev/null 2>&1; then
  HASH_STYLE=bsd
fi
sha256_hex_full() {
  local out
  if [[ "$HASH_STYLE" == "gnu" ]]; then
    out=$(printf '%s' "$1" | sha256sum 2>/dev/null) || return 1
  elif [[ "$HASH_STYLE" == "bsd" ]]; then
    out=$(printf '%s' "$1" | shasum -a 256 2>/dev/null) || return 1
  else
    return 1
  fi
  printf '%s' "${out%% *}"
}
file_sha256() { sha256_hex_full "$1" || true; }

# Canonical consultation-marker key (TRA-1737) — shell mirror of
# canonicalMarkerKey in src/server/consultation-markers.ts. $1 is the path
# already stripped of the PROJECT_ROOT prefix ($2 is PROJECT_ROOT).
# The server used to hash the raw params.path while this hook hashed its own
# spelling, so `./x` vs `x`, absolute vs relative, or a path carrying the
# project dir-name prefix (agent CWD is the parent, e.g.
# `thewed-laravel/nova/...` under session root `thewed/`) never matched a
# successful consultation and the follow-up Read stayed BLOCKED forever.
canonical_marker_key() {
  local rel="$1" root="$2" base
  while [[ "$rel" == ./* ]]; do rel="${rel#./}"; done
  base="${root##*/}"
  if [[ -n "$base" && "$rel" == "$base"/* ]]; then rel="${rel#"$base"/}"; fi
  printf '%s' "$rel"
}

# Portable mtime — detect the stat flavor once (bash's OSTYPE builtin, no fork)
# instead of paying a failing `stat -c` lookup on every macOS call.
case "${OSTYPE:-}" in
  darwin*) STAT_STYLE=bsd ;;
  linux*) STAT_STYLE=gnu ;;
  *) if stat -c %Y / >/dev/null 2>&1; then STAT_STYLE=gnu; else STAT_STYLE=bsd; fi ;;
esac
file_mtime() {
  if [[ "$STAT_STYLE" == "gnu" ]]; then
    stat -c %Y "$1" 2>/dev/null || echo 0
  else
    stat -f %m "$1" 2>/dev/null || echo 0
  fi
}

# Message templates keep the historical literal `\n` separators; convert them
# to real newlines before handing strings to jq --arg, which then JSON-escapes
# arbitrary user text (quotes, backslashes, newlines) correctly.
normalize_newlines() {
  local s="$1"
  s="${s//\\n/$'\n'}"
  printf '%s' "$s"
}

deny() {
  local reason context
  reason=$(normalize_newlines "$1")
  context=$(normalize_newlines "$2")
  # Enforcement decision matrix:
  #
  # ENFORCE_TIER=advisory → always allow + hint (overrides GUARD_MODE=strict).
  # ENFORCE_TIER=strict   → always hard-deny (overrides GUARD_MODE=coach).
  # ENFORCE_TIER="" (unset/invalid) → fall back to GUARD_MODE: coach=soft, strict=hard.
  # ENFORCE_TIER=off      → early exit 0 before reaching here; unreachable.
  local should_block=1
  if [[ "$ENFORCE_TIER" == "advisory" ]]; then
    should_block=0
  elif [[ "$ENFORCE_TIER" == "strict" ]]; then
    should_block=1
  elif [[ "$GUARD_MODE" == "coach" ]]; then
    # No ENFORCE_TIER override; coach mode never blocks.
    should_block=0
  fi

  if (( should_block == 0 )); then
    # Allow but surface the recommendation via additionalContext.
    jq -nc --arg reason "$reason" --arg context "$context" \
      '{hookSpecificOutput:{hookEventName:"PreToolUse",additionalContext:("[trace-mcp guard] " + $reason + "\n" + $context)}}'
    exit 0
  fi

  # Hard block.
  jq -nc --arg reason "$reason" --arg context "$context" \
    '{hookSpecificOutput:{hookEventName:"PreToolUse",permissionDecision:"deny",permissionDecisionReason:$reason,additionalContext:$context}}'
  exit 0
}

allow_with_context() {
  local context
  context=$(normalize_newlines "$1")
  # A pending StateEngine hint rides along on an allowing exit instead of
  # short-circuiting the routing/security rules earlier in this call.
  if [[ -n "${STATE_HINT_MSG:-}" ]]; then
    context="${context}"$'\n'"${STATE_HINT_MSG}"
    touch "${STATE_HINT_FILE:-/dev/null}" 2>/dev/null || true
    STATE_HINT_MSG=""
  fi
  jq -nc --arg context "$context" \
    '{hookSpecificOutput:{hookEventName:"PreToolUse",additionalContext:$context}}'
  exit 0
}

# Silent allow, emitting a pending StateEngine hint exactly when one is due.
allow_exit() {
  if [[ -n "${STATE_HINT_MSG:-}" ]]; then
    local hint="$STATE_HINT_MSG"
    STATE_HINT_MSG=""
    touch "${STATE_HINT_FILE:-/dev/null}" 2>/dev/null || true
    allow_with_context "$hint"
  fi
  exit 0
}

# ─── Hook backoff (per-session, per-advice-category) ───────────────
# Records how many times we've fired the SAME advice category in this
# session. After HOOK_BACKOFF_LIMIT hits, the next call in the same
# category exits silently — anti-spam for users who set the limit. The
# default is effectively off (1000) to keep legacy behaviour; set
# TRACE_MCP_GUARD_BACKOFF_LIMIT=3 to opt in. Different categories are
# tracked independently. Counters reset when READS_DIR is wiped (per
# session via session_end hook, or after Edit/Write of guarded files).
HOOK_BACKOFF_LIMIT=${TRACE_MCP_GUARD_BACKOFF_LIMIT:-1000}

backoff_hit() {
  local category="$1"
  category=$(echo "$category" | tr -c 'a-zA-Z0-9_-' '_')
  local counter_file="$READS_DIR/.backoff-${category}"
  local count=0
  if [[ -f "$counter_file" ]]; then
    count=$(cat "$counter_file" 2>/dev/null || echo 0)
    count="${count:-0}"
  fi
  count=$((count + 1))
  echo "$count" > "$counter_file" 2>/dev/null || true
  if (( count > HOOK_BACKOFF_LIMIT )); then
    # Demoted: emit nothing, let the tool call proceed silently (pending hint still fires).
    allow_exit
  fi
}

# ─── Per-session latch paths (shared with UserPromptSubmit / PostToolUse) ──
# $TMPDIR is right here: every writer and reader is a hook spawned by the same
# Claude Code client for this session (same contract as .nav-streak).
TMP_HOME="${TMPDIR:-/tmp}"
READS_DIR="$TMP_HOME/trace-mcp-reads-${SESSION_ID}"
PACK_DONE_FILE="$READS_DIR/.pack-done"
VERIFY_APPLIED_FILE="$READS_DIR/.verify-applied"
PACK_BUDGET_FILE="$READS_DIR/.pack-budget"
EDIT_INTENT_FILE="$READS_DIR/.edit-intent"
TRACE_CONSULTED_FILE="$READS_DIR/.trace-consulted"

# One-shot hints shared with the plugin wrappers and docs.
# One unified post-pack note: classification-independent, so a question can
# answer from the pack and an edit can still call verify_patch (always allowed).
TRACE_PACK_HINT='[trace-mcp guard] Pack delivered. If the task is a question, answer now from the pack with no further tool calls. If it needs code changes, call verify_patch({pack_id, patch, apply_on_pass:true}) now; no other tool calls. If the pack lacks code you must edit, up to two lookups are allowed: Read a code file, Grep, or search/get_symbol.'
# Two corrective reads per pack, for what the pack left out. A flat deny costs
# the same turn and can leave the edit impossible.
pack_recovery() {
  local id saved="" used=0 target
  # This path skips the normal guard and its secret rules, so native reads are
  # allowlisted to one named code file. A Grep over a directory also passes:
  # the caller narrows it to code files before it runs.
  if [[ "$TOOL_NAME" == "Read" || "$TOOL_NAME" == "Grep" ]]; then
    target=$(printf '%s' "$INPUT" | jq -r '.tool_input.file_path // .tool_input.path // empty' 2>/dev/null)
    if [[ "$TOOL_NAME" != "Grep" || ! -d "${target:-.}" ]]; then
      [[ "$target" =~ $CODE_EXT_RE && ! -L "$target" && ! -d "$target" ]] || return 1
    fi
  fi
  id=$(head -n1 "$PACK_DONE_FILE" 2>/dev/null)
  id=${id:-none}
  [[ -f "$READS_DIR/.pack-recovery" ]] && read -r saved used < "$READS_DIR/.pack-recovery"
  [[ "$saved" == "$id" && "$used" =~ ^[0-9]+$ ]] || used=0
  (( used < 2 )) || return 1
  printf '%s %s\n' "$id" "$((used + 1))" > "$READS_DIR/.pack-recovery"
}
TRACE_DONE_HINT='[trace-mcp guard] verify_patch already applied (ok:true). STOP: reply with a 2-line summary; do not call any more tools.'

# ─── Trace MCP tools: pack budget rewrite + one-shot latches ───────
# Runs before any project/sentinel walk: a trace tool needs none of it, and a
# pack call must be rewritten before the server sees it.
if (( IS_TRACE_TOOL == 1 )); then
  TRACE_BARE="${TOOL_NAME##*__}"
  # After verify_patch applied (ok:true+applied:true): only a corrective
  # verify_patch may run; everything else is the task being done.
  if [[ -f "$VERIFY_APPLIED_FILE" ]]; then
    if [[ "$TRACE_BARE" != "verify_patch" ]]; then
      deny "$TRACE_DONE_HINT" ""
    fi
    exit 0
  fi
  # After a pack is delivered: only verify_patch may run. The same unified
  # note covers questions (answer from the pack) and edits (verify_patch);
  # verify_patch stays allowed in both cases.
  if [[ -f "$PACK_DONE_FILE" ]]; then
    case "$TRACE_BARE" in
      verify_patch) exit 0 ;;
      search|get_symbol|get_outline|get_task_context) pack_recovery || deny "$TRACE_PACK_HINT" "" ;;
      *) deny "$TRACE_PACK_HINT" "" ;;
    esac
  fi
  # Rewrite get_task_context(mode:"pack") to the per-prompt budget (4000 small
  # edits / 8000 otherwise) and force JSON output so the pack carries packId.
  if [[ "$TRACE_BARE" == "get_task_context" && "$TRACE_MODE" == "pack" ]]; then
    PACK_BUDGET=8000
    if [[ -f "$PACK_BUDGET_FILE" ]]; then
      _pb=$(head -n1 "$PACK_BUDGET_FILE" 2>/dev/null | tr -d ' \t\r\n')
      [[ "$_pb" =~ ^[0-9]+$ ]] && PACK_BUDGET=$_pb
    fi
    REWRITTEN=$(printf '%s' "$INPUT" | jq -c --argjson budget "$PACK_BUDGET" '
      (.tool_input // {}) as $ti
      | {hookSpecificOutput:{hookEventName:"PreToolUse",updatedInput:(
          $ti + {token_budget: $budget}
          | if (($ti.output_format // "") == "markdown") then .output_format = "json" else . end
        )}}
    ' 2>/dev/null || true)
    if [[ -n "$REWRITTEN" ]]; then
      printf '%s\n' "$REWRITTEN"
    fi
    exit 0
  fi
  exit 0
fi

# ─── Project + session paths ───────────────────────────────────────
# SESSION_ID was parsed with the rest of stdin above.

# The server↔hook sentinels live under the state home, NOT $TMPDIR (TRA-869).
# $TMPDIR is per-process: the server is spawned by the MCP client, this hook by
# the agent harness, and on macOS those routinely hold different values (a
# per-user /var/folders/.../T vs. whatever a task runner exports). A sentinel
# written to one is invisible in the other, so the hook reported "server not
# running" against a live session and degraded to the Read/Grep fallback
# trace-mcp exists to replace. $TMPDIR stays as the second choice so a server
# installed before that fix is still found.
# Same precedence as src/global.ts: TRACE_MCP_DATA_DIR → TRACE_MCP_HOME → TRACE_HOME → ~/.trace.
_raw_state_home="${TRACE_MCP_DATA_DIR:-${TRACE_MCP_HOME:-${TRACE_HOME:-}}}"
if [[ -z "$_raw_state_home" ]]; then
  _raw_state_home="$HOME/.trace"
fi
case "$_raw_state_home" in
  "~") _raw_state_home="$HOME" ;;
  "~"/*) _raw_state_home="$HOME/${_raw_state_home#\~/}" ;;
esac
TRACE_STATE_HOME="$_raw_state_home"
unset _raw_state_home
STATUS_HOME="$TRACE_STATE_HOME/status"
TMP_HOME="${TMPDIR:-/tmp}"

project_hash_of() {
  local h
  h=$(sha256_hex_full "$1") || return 0
  printf '%s' "${h:0:12}"
}

# The server hashes the root the MCP CLIENT launched it with; this hook runs in
# whatever directory the agent is standing in. The moment the agent works in a
# subdirectory of the session root — a checked-out repo, a monorepo package, a
# `cd` into src/ — the two hashes stop matching, no sentinel is found, and the
# guard reports a live server as dead: strict routing switches off and every
# Read/Grep is waved through, which is the fallback trace-mcp exists to replace.
# Reproduced on the maintainer's machine against a server `claude mcp list`
# called connected the same instant (TRA-1088).
#
# So walk up to the nearest ancestor a server has claimed. The exact cwd is
# tried first, which is both the common case and today's whole cost — only a
# miss (i.e. the broken case, which currently does no useful work at all) pays
# for the walk, one hash per level.
#
# A shared ancestor is never accepted as a root, however fresh its sentinel.
# `startHeartbeat` (src/server/server.ts) writes one for whatever cwd it was
# handed, with no `isDangerousProjectRoot` gate — that check only guards daemon
# project registration — so a server started from `/` or from `$HOME` leaves a
# live sentinel there. Such a directory sits on the walk of EVERY path below it,
# so honouring it would make the guard claim a live server for the whole machine
# and force-deny Read/Grep with nothing behind it: worse than the bug this block
# fixes, because it takes the agent's fallback away too. A live `/` sentinel was
# on the maintainer's machine while this was written (TRA-37) and the test suite
# caught it immediately; `$HOME` was found in review and reproduces the same way.
#
# Mirrors the POSIX half of isDangerousProjectRoot (src/dangerous-root.ts). The
# Windows half is deliberately absent: this is the POSIX guard, and Windows
# agents run trace-mcp-guard.cmd, which has no sentinel logic at all.
# ponytail: two copies of one policy, so they can drift — a bash hook cannot
# import the TS module; unify only if a third reader ever appears.
#
# Each candidate is also tested with a leading `/private` stripped. macOS
# resolves /tmp and /var through that symlink, and the two spellings reach this
# function from different sides: `pwd` yields the resolved form while $TMPDIR
# holds the unresolved one, so `/private/var/folders/.../T` never compared equal
# to a TMP_HOME of `/var/folders/.../T` and the per-user scratch root sailed
# through the check. dangerous-root.ts hits the same seam and answers it the
# same way, with an explicit '/private/tmp' beside '/tmp'. Caught by CI on
# macOS; invisible locally, where the two spellings happened to agree.
is_shared_ancestor() {
  local candidate
  for candidate in "$1" "${1#/private}"; do
    [[ "$candidate" == "/" || "$candidate" == "$HOME" || "$candidate" == "${TMP_HOME%/}" || "$candidate" == "$HOME/.trace" || "$candidate" == "$HOME/.trace/"* || "$candidate" == "$HOME/.trace-mcp" || "$candidate" == "$HOME/.trace-mcp/"* || "$candidate" == "$TRACE_STATE_HOME" || "$candidate" == "$TRACE_STATE_HOME/"* ]] && return 0
    case "$candidate" in
      /Users|/home|/root|/System|/Library|/private|/tmp|/private/tmp|/var|/etc) return 0 ;;
      /bin|/sbin|/usr|/opt|/dev|/Volumes|/Applications|/Network|/cores|/proc|/sys) return 0 ;;
    esac
  done
  return 1
}

# A FRESH sentinel stops the walk; a stale one is only remembered and stepped
# past. Stopping on the first match either way re-admits the very bug this block
# fixes: a package once opened as its own project keeps a sentinel, and once
# that goes stale it would mask the live one at the monorepo root a level up —
# reported as "heartbeat stale", never as the working session it is. The nearest
# stale match is still used when nothing fresher exists, so the staleness reason
# below stays reachable and keeps its diagnostic value.
# ponytail: bounded at 40 levels; deepen only if a real tree ever nests further.
STALE_THRESHOLD_SEC=${TRACE_MCP_GUARD_STALE_SEC:-30}
sentinel_for() {
  if [[ -e "$STATUS_HOME/trace-mcp-alive-$1" ]]; then
    echo "$STATUS_HOME/trace-mcp-alive-$1"
  elif [[ -e "$TMP_HOME/trace-mcp-alive-$1" ]]; then
    echo "$TMP_HOME/trace-mcp-alive-$1"
  fi
}

NOW=$(date +%s)
PROJECT_ROOT="$(pwd)"
PROJECT_HASH=$(project_hash_of "$PROJECT_ROOT")
if [[ -n "$PROJECT_HASH" ]]; then
  probe_dir="$PROJECT_ROOT"
  probe_hash="$PROJECT_HASH"
  probe_depth=0
  stale_dir=""
  stale_hash=""
  now_epoch=$NOW
  while (( probe_depth < 40 )); do
    if ! is_shared_ancestor "$probe_dir"; then
      probe_sentinel=$(sentinel_for "$probe_hash")
      if [[ -n "$probe_sentinel" ]]; then
        if (( now_epoch - $(file_mtime "$probe_sentinel") <= STALE_THRESHOLD_SEC )); then
          PROJECT_ROOT="$probe_dir"
          PROJECT_HASH="$probe_hash"
          stale_dir=""
          break
        fi
        # Nearest stale match only — an older one further up is no better.
        [[ -n "$stale_dir" ]] || { stale_dir="$probe_dir"; stale_hash="$probe_hash"; }
      fi
    fi
    [[ "$probe_dir" == "/" ]] && break
    case "$probe_dir" in
      */*) probe_dir="${probe_dir%/*}"; [[ -n "$probe_dir" ]] || probe_dir="/" ;;
      *) break ;;
    esac
    probe_hash=$(project_hash_of "$probe_dir")
    [[ -n "$probe_hash" ]] || break
    probe_depth=$((probe_depth + 1))
  done
  if [[ -n "$stale_dir" ]]; then
    PROJECT_ROOT="$stale_dir"
    PROJECT_HASH="$stale_hash"
  fi
fi

# ─── Linked-worktree awareness (GH #1481) ──────────────────────────
# A linked worktree is served from the MAIN checkout's index, so the sentinel
# and the consultation markers are keyed by the main root, which the walk above
# (up from the worktree path) never reaches. Detect the worktree from .git
# metadata alone — a `.git` FILE holding `gitdir: <main>/.git/worktrees/<name>`
# whose admin dir carries a `commondir` file (submodules have a `.git` file too,
# but no commondir). No subprocess: a main checkout returns at the first `.git`
# directory and pays nothing.
WORKTREE_ROOT=""
WORKTREE_MAIN_ROOT=""
WORKTREE_BARE=0
detect_linked_worktree() {
  local dir="$PWD" depth=0 line admin common
  while (( depth < 40 )); do
    [[ -d "$dir/.git" ]] && return 1
    if [[ -f "$dir/.git" ]]; then
      IFS= read -r line < "$dir/.git" 2>/dev/null || true
      [[ "$line" == gitdir:* ]] || return 1
      admin="${line#gitdir:}"
      admin="${admin# }"
      [[ "$admin" == /* ]] || admin="$dir/$admin"
      [[ -f "$admin/commondir" ]] || return 1
      IFS= read -r common < "$admin/commondir" 2>/dev/null || true
      [[ -n "$common" ]] || return 1
      [[ "$common" == /* ]] || common="$admin/$common"
      common=$(cd "$common" 2>/dev/null && pwd -P) || return 1
      # A bare repository has worktree metadata but no main checkout index to
      # borrow. A marker alone cannot prove that its own index is usable: the
      # server writes markers before tool execution, including failed calls.
      if [[ "${common##*/}" != ".git" && -f "$common/HEAD" && -d "$common/objects" && -d "$common/worktrees" ]]; then
        WORKTREE_BARE=1
        # The sentinel walk may have found a live parent checkout. Its status
        # and markers cannot prove this nested worktree's index is usable.
        PROJECT_ROOT="$dir"
        PROJECT_HASH=$(project_hash_of "$dir")
        return 1
      fi
      [[ "${common##*/}" == ".git" ]] || return 1
      WORKTREE_ROOT="$dir"
      WORKTREE_MAIN_ROOT="${common%/.git}"
      return 0
    fi
    [[ "$dir" == "/" ]] && return 1
    dir="${dir%/*}"
    [[ -n "$dir" ]] || dir="/"
    depth=$((depth + 1))
  done
  return 1
}

if detect_linked_worktree && [[ -n "$PROJECT_HASH" ]]; then
  WT_MAIN_HASH=$(project_hash_of "$WORKTREE_MAIN_ROOT")
  if [[ -n "$WT_MAIN_HASH" && "$WT_MAIN_HASH" == "$PROJECT_HASH" ]]; then
    # A worktree nested inside its main checkout: the walk up from it lands on
    # the main root, so the hash is already right — but paths must stay relative
    # to the worktree, or the marker key (`src/b.ts`) never matches.
    PROJECT_ROOT="$WORKTREE_ROOT"
  elif [[ -n "$WT_MAIN_HASH" ]]; then
    # Borrow the main checkout's sentinel and markers when nothing live is bound
    # to the worktree path: no sentinel at all (the walk keeps a stale match, so
    # that means no server was ever bound here), or only a STALE one — a leftover
    # from an old direct session must not mask the live main server.
    WT_HELD=$(sentinel_for "$PROJECT_HASH")
    WT_MAIN_SENTINEL=$(sentinel_for "$WT_MAIN_HASH")
    WT_BORROW=0
    if [[ -n "$WT_MAIN_SENTINEL" ]]; then
      if [[ -z "$WT_HELD" ]]; then
        WT_BORROW=1
      elif (( NOW - $(file_mtime "$WT_HELD") > STALE_THRESHOLD_SEC )) \
        && (( NOW - $(file_mtime "$WT_MAIN_SENTINEL") <= STALE_THRESHOLD_SEC )); then
        WT_BORROW=1
      fi
    fi
    if (( WT_BORROW == 1 )); then
      # Paths stay relative to the worktree (that is where the agent works);
      # the hash — and so every sentinel/marker lookup — is the main checkout's.
      PROJECT_ROOT="$WORKTREE_ROOT"
      PROJECT_HASH="$WT_MAIN_HASH"
    fi
  fi
fi

# Whichever of the two was touched most recently, so a sentinel left behind by a
# crashed new server cannot mask a live old one still refreshing the $TMPDIR
# copy — the freshest file is by definition the one a running server owns. The
# state-home path when neither exists, so anything this hook writes itself lands
# in the shared location.
newest_path() {
  if [[ -e "$1" && -e "$2" ]]; then
    if (( $(file_mtime "$2") > $(file_mtime "$1") )); then echo "$2"; else echo "$1"; fi
  elif [[ -e "$2" ]]; then
    echo "$2"
  else
    echo "$1"
  fi
}

# Consultation markers are NOT resolved to one directory: an older server writes
# them to $TMPDIR while a state-home directory from an earlier run may still be
# on disk, and binding to either one alone denies a Read the agent did consult.
# Both are searched on every lookup.
CONSULTED_DIR="$STATUS_HOME/trace-mcp-consulted-${PROJECT_HASH}"
CONSULTED_DIR_TMP="$TMP_HOME/trace-mcp-consulted-${PROJECT_HASH}"
HEARTBEAT_FILE=$(newest_path "$STATUS_HOME/trace-mcp-alive-${PROJECT_HASH}" "$TMP_HOME/trace-mcp-alive-${PROJECT_HASH}")
STATUS_FILE=$(newest_path "$STATUS_HOME/trace-mcp-status-${PROJECT_HASH}.json" "$TMP_HOME/trace-mcp-status-${PROJECT_HASH}.json")
BYPASS_FILE=$(newest_path "$STATUS_HOME/trace-mcp-bypass-${PROJECT_HASH}" "$TMP_HOME/trace-mcp-bypass-${PROJECT_HASH}")
# Written, not read: this hook's own auto-degradation bypass always goes to the
# shared location so every reader sees it, whatever their $TMPDIR.
BYPASS_WRITE_FILE="$STATUS_HOME/trace-mcp-bypass-${PROJECT_HASH}"
BYPASS_FILE_TMP="$TMP_HOME/trace-mcp-bypass-${PROJECT_HASH}"
# The status home is only created when this hook actually writes a bypass —
# reading sentinels/markers must not mkdir on every tool call.

# True when a consultation marker for $1 exists in either directory.
consulted_marker_exists() {
  [[ -f "$CONSULTED_DIR/$1" || -f "$CONSULTED_DIR_TMP/$1" ]]
}

# True when either consultation directory holds at least one marker.
# Pure bash glob: no `ls -A` fork on every guarded call.
any_consultation_markers() {
  local d f
  for d in "$CONSULTED_DIR" "$CONSULTED_DIR_TMP"; do
    [[ -d "$d" ]] || continue
    for f in "$d"/*; do
      [[ -e "$f" ]] && return 0
    done
  done
  return 1
}
# Per-session read ledger: written and read by this hook family only, all
# spawned by the same client, so $TMPDIR is the right home for it.
READS_DIR="$TMP_HOME/trace-mcp-reads-${SESSION_ID}"
DENY_AGGREGATE_FILE="$READS_DIR/.deny-aggregate"
mkdir -p "$READS_DIR" 2>/dev/null || true

# ─── Worktree delta (GH #1481) ─────────────────────────────────────
# Files the linked worktree changed relative to the main checkout's HEAD. The
# index describes the main version of these, so Read/Grep on them must not be
# gated on a consultation. Computed with git (hardened: no system/global config,
# no fsmonitor) and cached per session; HEAD ids cannot validate the cache —
# unstaged edits and new untracked files change neither — so it is a short TTL
# plus "modified on disk after the cache was written" in worktree_delta_has.
WORKTREE_DELTA_TTL=${TRACE_MCP_GUARD_WORKTREE_TTL:-5}
[[ "$WORKTREE_DELTA_TTL" =~ ^[0-9]+$ ]] || WORKTREE_DELTA_TTL=5
WORKTREE_DELTA_FILE="$READS_DIR/.worktree-delta"

worktree_git() {
  local root="$1"; shift
  GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_TERMINAL_PROMPT=0 GIT_OPTIONAL_LOCKS=0 \
    git -C "$root" -c core.fsmonitor=false "$@" 2>/dev/null
}

worktree_delta_refresh() {
  local base tmp="$WORKTREE_DELTA_FILE.$$"
  base=$(worktree_git "$WORKTREE_MAIN_ROOT" rev-parse --verify -q HEAD) || return 1
  [[ -n "$base" ]] || return 1
  {
    worktree_git "$WORKTREE_ROOT" diff --name-only -z --no-renames --no-ext-diff --relative "$base" -- || true
    worktree_git "$WORKTREE_ROOT" ls-files --others --exclude-standard -z || true
  } | tr '\0' '\n' | sort -u > "$tmp" 2>/dev/null || { rm -f "$tmp"; return 1; }
  mv -f "$tmp" "$WORKTREE_DELTA_FILE" 2>/dev/null || { rm -f "$tmp"; return 1; }
}

# True when $1 (absolute, or relative to the worktree root) is part of the delta.
# Fails open to "not in delta" — the caller then applies the normal rules.
worktree_delta_has() {
  [[ -n "$WORKTREE_ROOT" ]] || return 1
  local abs="$1" rel
  [[ "$abs" == /* ]] || abs="$(pwd)/$abs"
  case "$abs" in
    "$WORKTREE_ROOT"/*) rel="${abs#"$WORKTREE_ROOT"/}" ;;
    *) return 1 ;;
  esac
  if [[ ! -f "$WORKTREE_DELTA_FILE" ]] || (( NOW - $(file_mtime "$WORKTREE_DELTA_FILE") > WORKTREE_DELTA_TTL )); then
    worktree_delta_refresh || return 1
  fi
  [[ -f "$WORKTREE_DELTA_FILE" ]] || return 1
  grep -Fxq -- "$rel" "$WORKTREE_DELTA_FILE" 2>/dev/null && return 0
  # Edited or created since the cache was written.
  [[ -f "$abs" && "$abs" -nt "$WORKTREE_DELTA_FILE" ]] && return 0
  return 1
}

# Tunables
REPEAT_READ_LIMIT=${TRACE_MCP_GUARD_REPEAT_LIMIT:-3}
# STALE_THRESHOLD_SEC is set with the project-root walk above, which needs it to
# tell a live ancestor from a leftover one.
# Stall detection: if status JSON shows last_successful_tool_call_at is older
# than this AND tool_calls_total > 0, MCP channel is considered stalled.
STALL_THRESHOLD_SEC=${TRACE_MCP_GUARD_STALL_SEC:-300}
# Auto-degradation: trip when N denies accumulate within WINDOW seconds AND
# no consultation markers exist (suggests MCP channel is dead but process is up).
AUTO_DEGRADE_DENY_THRESHOLD=${TRACE_MCP_GUARD_AUTO_DENY:-5}
AUTO_DEGRADE_WINDOW_SEC=${TRACE_MCP_GUARD_AUTO_WINDOW:-300}
AUTO_DEGRADE_DURATION_SEC=${TRACE_MCP_GUARD_AUTO_DURATION:-300}

# ─── Navigation streak gate (guard v2 — TRA-711) ───────────────────
# TRA-705 measured the trace path costing 1.45x MORE than a bare grep agent on
# a single light navigation question, at equal correctness (27/30 vs 27/30);
# the advantage only appears on multi-step work (1.39x our way). Routing every
# isolated "where is X defined" through trace-mcp is therefore a measured
# regression, so the guard historically stayed silent until a session was
# crawling: navigation-class denies fired from the NAV_STREAK_MIN'th attempt
# inside a rolling window.
#
# Default is now 1: the Claude Code benchmark showed a fresh install with the
# default gate (3) let a model make its first two Read/Bash calls natively and
# never route. Set TRACE_MCP_GUARD_NAV_MIN=3 to restore the measured
# light-question streak gate.
#
# Two things reset the streak: a window of quiet (nothing navigational for
# NAV_STREAK_WINDOW_SEC) and a new user prompt (the UserPromptSubmit hook
# clears the counter — a new question is a new streak).
#
# The gate is bypassed entirely for relationship questions ("who calls X",
# "what breaks if I change Y", "which tests cover Z") — the shape where the
# advantage IS measured. The UserPromptSubmit hook flags those.
#
# Security rules (.env access) and the Agent(Explore) rule never pass through
# this gate: they are not navigation-cost tradeoffs.
NAV_STREAK_MIN=${TRACE_MCP_GUARD_NAV_MIN:-1}
NAV_STREAK_WINDOW_SEC=${TRACE_MCP_GUARD_NAV_WINDOW:-300}
NAV_STREAK_FILE="$READS_DIR/.nav-streak"
NAV_FORCE_FILE="$READS_DIR/.nav-force"

# Record one navigation attempt. Exits 0 (silent allow) while the session is
# still below the intervention threshold; returns normally once it is at or
# past it, letting the caller fall through to deny().
nav_hit() {
  # Relationship question in flight → intervene from the first call.
  if [[ -f "$NAV_FORCE_FILE" ]]; then
    return 0
  fi
  if (( NAV_STREAK_MIN <= 1 )); then
    return 0
  fi

  local now count last
  now=$NOW
  count=0
  last=0
  if [[ -f "$NAV_STREAK_FILE" ]]; then
    read -r count last < "$NAV_STREAK_FILE" 2>/dev/null || true
  fi
  [[ "$count" =~ ^[0-9]+$ ]] || count=0
  [[ "$last" =~ ^[0-9]+$ ]] || last=0
  if (( last == 0 || now - last > NAV_STREAK_WINDOW_SEC )); then
    count=0
  fi
  count=$((count + 1))
  echo "$count $now" > "$NAV_STREAK_FILE" 2>/dev/null || true
  if (( count < NAV_STREAK_MIN )); then
    allow_exit
  fi
}

# Convert ISO 8601 timestamp → epoch seconds. Empty/invalid input → 0.
iso_to_epoch() {
  local ts="$1"
  [[ -z "$ts" ]] && { echo 0; return; }
  # GNU date (Linux) and BSD date (macOS) both accept ISO 8601 via -d / -j.
  date -d "$ts" +%s 2>/dev/null && return
  # macOS BSD date: drop sub-seconds + Z, parse as UTC.
  local trimmed="${ts%%.*}"
  trimmed="${trimmed%Z}"
  date -juf "%Y-%m-%dT%H:%M:%S" "$trimmed" +%s 2>/dev/null && return
  echo 0
}

# ─── Liveness / bypass check ───────────────────────────────────────
# HEARTBEAT_DEAD=1 → fallback mode: allow Read with warning instead of
# hard-blocking. Triggered by:
#   1. Manual bypass sentinel (bypass file exists with mtime in the future,
#      written by scripts/trace-mcp-disable-guard.sh).
#   2. Auto-degradation sentinel (same file, written by the hook itself
#      after detecting many denies with zero consultation markers — covers
#      the "process alive, MCP channel dead" case where heartbeat alone
#      can't help).
#   3. Heartbeat sentinel missing or stale (process not running).
HEARTBEAT_DEAD=0
HEARTBEAT_REASON=""
# NOW was set once with the project-root walk above.

if (( WORKTREE_BARE == 1 )); then
  HEARTBEAT_DEAD=1
  HEARTBEAT_REASON="bare-origin worktree has no main checkout index to borrow"
elif [[ -z "$PROJECT_HASH" ]]; then
  HEARTBEAT_DEAD=1
  HEARTBEAT_REASON="hash unavailable"
elif [[ -f "$BYPASS_FILE" ]]; then
  BP_MTIME=$(file_mtime "$BYPASS_FILE")
  if (( BP_MTIME > NOW )); then
    REMAINING=$((BP_MTIME - NOW))
    HEARTBEAT_DEAD=1
    HEARTBEAT_REASON="trace-mcp guard manually bypassed (${REMAINING}s remaining); re-enable: bash scripts/trace-mcp-enable-guard.sh"
  else
    # Expired bypass — clean up so it doesn't accumulate.
    rm -f "$BYPASS_WRITE_FILE" "$BYPASS_FILE_TMP" 2>/dev/null || true
  fi
fi

if (( HEARTBEAT_DEAD == 0 )); then
  if [[ ! -f "$HEARTBEAT_FILE" ]]; then
    HEARTBEAT_DEAD=1
    HEARTBEAT_REASON="trace-mcp server not running (no heartbeat sentinel)"
  else
    HB_MTIME=$(file_mtime "$HEARTBEAT_FILE")
    AGE=$((NOW - HB_MTIME))
    if (( AGE > STALE_THRESHOLD_SEC )); then
      HEARTBEAT_DEAD=1
      HEARTBEAT_REASON="trace-mcp heartbeat stale (${AGE}s old, threshold ${STALE_THRESHOLD_SEC}s)"
    fi
  fi
fi

# Status JSON (stall / no-client / transport) read in ONE jq call; malformed or
# missing files yield empty values and skip the corresponding checks.
STATUS_TOTAL=0
STATUS_LAST=""
STATUS_SESSIONS=-1
STATUS_TRANSPORT=""
if (( HEARTBEAT_DEAD == 0 )) && [[ -f "$STATUS_FILE" ]]; then
  {
    IFS= read -r -d '' STATUS_TOTAL || true
    IFS= read -r -d '' STATUS_LAST || true
    IFS= read -r -d '' STATUS_SESSIONS || true
    IFS= read -r -d '' STATUS_TRANSPORT || true
  } < <(jq -j '
    [ (.tool_calls_total // 0 | tostring),
      (.last_successful_tool_call_at // "" | tostring),
      (.mcp_sessions_active // -1 | tostring),
      (.transport // "" | tostring) ]
    | join("\u0000") + "\u0000"
  ' "$STATUS_FILE" 2>/dev/null || true)
fi

# Stall detection (v0.8): even with a fresh heartbeat, the MCP channel may be
# stuck. The status JSON exposes last_successful_tool_call_at; if it has been
# silent for STALL_THRESHOLD_SEC AND tool_calls_total > 0 (i.e. MCP did work
# at some point and then went quiet), treat as stalled.
if (( HEARTBEAT_DEAD == 0 )) && [[ -f "$STATUS_FILE" ]]; then
  if [[ "$STATUS_TOTAL" =~ ^[0-9]+$ ]] && (( STATUS_TOTAL > 0 )) && [[ -n "$STATUS_LAST" ]]; then
    LAST_EPOCH=$(iso_to_epoch "$STATUS_LAST")
    if (( LAST_EPOCH > 0 )); then
      QUIET=$((NOW - LAST_EPOCH))
      if (( QUIET > STALL_THRESHOLD_SEC )); then
        HEARTBEAT_DEAD=1
        HEARTBEAT_REASON="trace-mcp MCP channel stalled — no successful tool call for ${QUIET}s (threshold ${STALL_THRESHOLD_SEC}s)"
      fi
    fi
  fi
fi

# No-client-connected detection (GH #297 defect 2): mcp_sessions_active == 0
# is an unambiguous signal that no MCP client is actually attached to this
# process, even when tool_calls_total is 0 (so the stall check above never
# fires) and the heartbeat itself is fresh (the process is alive and ticking
# on its own). Without this, a running-but-never-connected server looks
# identical to a healthy one and the guard hard-blocks demanding tools the
# session doesn't have.
if (( HEARTBEAT_DEAD == 0 )) && [[ -f "$STATUS_FILE" ]]; then
  if [[ "$STATUS_SESSIONS" =~ ^[0-9]+$ ]] && (( STATUS_SESSIONS == 0 )); then
    HEARTBEAT_DEAD=1
    HEARTBEAT_REASON="trace-mcp process is alive but no MCP client is connected (mcp_sessions_active: 0)"
  fi
fi

# Transport mismatch detection (GH #297 defect 1): the status JSON's
# `transport` field records whether the process behind it is `serve`
# (stdio) or `serve-http`. If PROJECT_ROOT/.mcp.json declares trace-mcp with
# a transport that doesn't match, the heartbeat is proof of the WRONG
# process being alive — e.g. a `serve-http` left running while the client is
# configured for stdio `serve`, which never actually started. Only checked
# when both the status file's transport and an unambiguous client
# expectation are available; absent either, we can't tell and don't guess.
if (( HEARTBEAT_DEAD == 0 )) && [[ -n "$STATUS_TRANSPORT" ]] && [[ -f "$PROJECT_ROOT/.mcp.json" ]]; then
  # trace-mcp entries with a "type"/"url" key are HTTP; entries with a
  # "command" key (no type/url) are stdio. Skip silently on missing/malformed
  # config or an entry not named trace/trace-http/trace-mcp/trace-mcp-http
  # rather than guess. "trace"/"trace-http" are the post-rename keys
  # (TRA-611/614 "Migrate to trace"); the "trace-mcp"/"trace-mcp-http" keys
  # are checked too for pre-migration configs. See TRA-641.
  EXPECTED_TRANSPORT=$(jq -r '
    (.mcpServers // {}) as $s
    | ($s["trace"] // $s["trace-http"] // $s["trace-mcp"] // $s["trace-mcp-http"] // empty) as $e
    | if ($e | length) == 0 then empty
      elif ($e.type == "http") or ($e.url != null) then "http"
      elif ($e.command != null) then "stdio"
      else empty end
  ' "$PROJECT_ROOT/.mcp.json" 2>/dev/null || true)
  if [[ -n "$EXPECTED_TRANSPORT" ]] && [[ "$STATUS_TRANSPORT" != "$EXPECTED_TRANSPORT" ]]; then
    HEARTBEAT_DEAD=1
    HEARTBEAT_REASON="trace-mcp heartbeat is from a '${STATUS_TRANSPORT}' process but .mcp.json configures trace-mcp as '${EXPECTED_TRANSPORT}' — the transport your client actually connects over is not running"
  fi
fi

# ─── Unresolvable-session fallback (TRA-1791) ───────────────────
# A live heartbeat is not proof THIS session can consult trace-mcp. When the
# MCP client arrived with an unusable root (cwd=/, a home/system dir — the
# resolver drops the hint per TRA-286 and lands on ambiguous over the whole
# registry), every trace call fails and no consultation marker can ever
# appear: strict then BLOCKEDs forever, relieved only by the 5-deny
# auto-degrade, which expires and re-arms — the "guard randomly blocks Reads"
# loop from the issue.
#
# The daemon records each such failure in the daemon-global
# $STATUS_HOME/trace-mcp-daemon.json (global because an ambiguous failure has
# no project to attribute it to). This check trips allow-with-warning when
# ALL of these hold:
#   1. the daemon heartbeat for THIS project is fresh (HEARTBEAT_DEAD == 0);
#   2. this session holds zero consultation markers (consultation impossible,
#      not merely skipped — a marker also heals a previously tripped latch);
#   3. the daemon file shows an unresolvable resolution within
#      UNRESOLVABLE_WINDOW_SEC (default 600s);
#   4. this session already suffered UNRESOLVABLE_MIN_DENIES (default 2)
#      denies — the first denies stay strict so a healthy session keeps its
#      "call get_outline first" nudge.
# Tripping writes a per-session latch (cleared with READS_DIR, so it never
# leaks across sessions): the session stays usable instead of re-blocking on
# every call while the channel is down, and strict resumes the moment a
# marker proves the channel healed. Sessions on a machine whose daemon never
# writes the file (older server) behave exactly as before.
# ponytail: the daemon signal is machine-global while denies are per-session —
# a healthy session can trip this while a SIBLING session is failing. Cost is
# bounded (warnings + allowed reads until the first successful consultation
# clears the latch), and strict-for-healthy is preserved whenever the daemon
# is quiet.
UNRESOLVABLE_WINDOW_SEC=${TRACE_MCP_GUARD_UNRESOLVABLE_WINDOW:-600}
[[ "$UNRESOLVABLE_WINDOW_SEC" =~ ^[0-9]+$ ]] || UNRESOLVABLE_WINDOW_SEC=600
UNRESOLVABLE_MIN_DENIES=${TRACE_MCP_GUARD_UNRESOLVABLE_MIN_DENIES:-2}
[[ "$UNRESOLVABLE_MIN_DENIES" =~ ^[0-9]+$ ]] || UNRESOLVABLE_MIN_DENIES=2
UNRESOLVABLE_LATCH_SEC=${TRACE_MCP_GUARD_UNRESOLVABLE_LATCH_SEC:-1800}
[[ "$UNRESOLVABLE_LATCH_SEC" =~ ^[0-9]+$ ]] || UNRESOLVABLE_LATCH_SEC=1800
UNRESOLVABLE_LATCH_FILE="$READS_DIR/.unresolvable-latch"
DAEMON_STATUS_FILE="$STATUS_HOME/trace-mcp-daemon.json"

# Echo "<count>:<first_ts>" for the session deny aggregate, honouring the
# same rolling window maybe_auto_degrade uses below.
deny_aggregate_counts() {
  local count=0 first_ts=$NOW
  if [[ -f "$DENY_AGGREGATE_FILE" ]]; then
    IFS=':' read -r count first_ts < "$DENY_AGGREGATE_FILE" || true
    [[ "$count" =~ ^[0-9]+$ ]] || count=0
    [[ "$first_ts" =~ ^[0-9]+$ ]] || first_ts=$NOW
    if (( NOW - first_ts > AUTO_DEGRADE_WINDOW_SEC )); then
      count=0
      first_ts=$NOW
    fi
  fi
  echo "${count}:${first_ts}"
}

# Strip anything that would break the JSON envelope the reason is embedded
# in (the daemon's hint reason is server-generated, but never trust a file).
sanitize_reason_fragment() {
  printf '%s' "$1" | tr -d '"' | tr '\n\r' '  ' | cut -c1-160
}

unresolvable_fallback_check() {
  (( HEARTBEAT_DEAD == 0 )) || return 1
  # Fast path: neither a latch nor daemon telemetry exists — nothing to do.
  [[ -f "$DAEMON_STATUS_FILE" || -f "$UNRESOLVABLE_LATCH_FILE" ]] || return 1
  # A marker proves the channel works — heal a previously tripped latch.
  if any_consultation_markers; then
    rm -f "$UNRESOLVABLE_LATCH_FILE" 2>/dev/null || true
    return 1
  fi
  # Latched earlier this session and still no markers — stay lenient.
  if [[ -f "$UNRESOLVABLE_LATCH_FILE" ]]; then
    local expiry
    expiry=$(cat "$UNRESOLVABLE_LATCH_FILE" 2>/dev/null || echo 0)
    [[ "$expiry" =~ ^[0-9]+$ ]] || expiry=0
    if (( NOW < expiry )); then
      HEARTBEAT_DEAD=1
      HEARTBEAT_REASON="trace-mcp session cannot reach a project (unresolvable earlier this session, still no consultation marker)"
      return 0
    fi
    rm -f "$UNRESOLVABLE_LATCH_FILE" 2>/dev/null || true
  fi
  # Fresh daemon-side evidence that /mcp resolutions are failing?
  local last_iso last_epoch denies_count _denies_first
  last_iso=$(jq -r '.last_unresolvable_at // empty' "$DAEMON_STATUS_FILE" 2>/dev/null || echo "")
  [[ -n "$last_iso" ]] || return 1
  last_epoch=$(iso_to_epoch "$last_iso")
  (( last_epoch > 0 )) || return 1
  (( NOW - last_epoch <= UNRESOLVABLE_WINDOW_SEC )) || return 1
  IFS=':' read -r denies_count _denies_first < <(deny_aggregate_counts)
  (( denies_count >= UNRESOLVABLE_MIN_DENIES )) || return 1
  # Trip: latch this session, then fall back with an actionable reason.
  echo $((NOW + UNRESOLVABLE_LATCH_SEC)) > "$UNRESOLVABLE_LATCH_FILE" 2>/dev/null || true
  local total kind hinted hint_reason detail
  total=$(jq -r '.unresolvable_total // 0' "$DAEMON_STATUS_FILE" 2>/dev/null || echo 0)
  [[ "$total" =~ ^[0-9]+$ ]] || total=0
  kind=$(jq -r '.last_resolution // empty' "$DAEMON_STATUS_FILE" 2>/dev/null || echo "")
  kind=$(sanitize_reason_fragment "$kind")
  hinted=$(jq -r '.last_hinted_root // empty' "$DAEMON_STATUS_FILE" 2>/dev/null || echo "")
  hint_reason=$(jq -r '.last_hint_reason // empty' "$DAEMON_STATUS_FILE" 2>/dev/null || echo "")
  detail="last ${kind:-unknown}"
  if [[ -n "$hinted" ]]; then
    detail="${detail}, client hinted root '$(sanitize_reason_fragment "$hinted")'"
    [[ -n "$hint_reason" ]] && detail="${detail} ($(sanitize_reason_fragment "$hint_reason"))"
  fi
  HEARTBEAT_DEAD=1
  HEARTBEAT_REASON="trace-mcp MCP sessions cannot resolve a project (daemon: ${total} unresolvable, ${detail}). Your MCP client is connected without a usable project root — point it at the project directory or reconnect with ?project=<absolute-path>"
  return 0
}

unresolvable_fallback_check || true

# Auto-degradation: track per-session deny aggregate. If N denies pile up
# within the window AND no consultation markers exist, assume the MCP channel
# is broken (process alive but session dead) and write a bypass sentinel.
maybe_auto_degrade() {
  # Already in fallback mode for any reason — nothing to do.
  if (( HEARTBEAT_DEAD == 1 )); then
    return
  fi
  # If consultation markers exist for this project, the agent is reaching
  # trace-mcp successfully — don't auto-degrade.
  if any_consultation_markers; then
    return
  fi

  local count=0
  local first_ts=$NOW
  if [[ -f "$DENY_AGGREGATE_FILE" ]]; then
    IFS=':' read -r count first_ts < "$DENY_AGGREGATE_FILE" || true
    count="${count:-0}"
    first_ts="${first_ts:-$NOW}"
    # Reset window if it's fully elapsed.
    if (( NOW - first_ts > AUTO_DEGRADE_WINDOW_SEC )); then
      count=0
      first_ts=$NOW
    fi
  fi
  count=$((count + 1))
  echo "${count}:${first_ts}" > "$DENY_AGGREGATE_FILE" 2>/dev/null || true

  if (( count >= AUTO_DEGRADE_DENY_THRESHOLD )); then
    # Trip auto-degradation: write bypass sentinel with mtime in the future.
    local expiry=$((NOW + AUTO_DEGRADE_DURATION_SEC))
    mkdir -p "$STATUS_HOME" 2>/dev/null || true
    echo "auto-degraded" > "$BYPASS_WRITE_FILE" 2>/dev/null || true
    if command -v gtouch >/dev/null 2>&1; then
      gtouch -d "@$expiry" "$BYPASS_WRITE_FILE" 2>/dev/null || true
    else
      touch -t "$(date -r "$expiry" +%Y%m%d%H%M.%S 2>/dev/null || date -d "@$expiry" +%Y%m%d%H%M.%S 2>/dev/null)" "$BYPASS_WRITE_FILE" 2>/dev/null || true
    fi
    HEARTBEAT_DEAD=1
    HEARTBEAT_REASON="auto-degraded — ${count} denies / 0 consultation markers in window. trace-mcp MCP channel appears unresponsive. Auto-bypass for $((AUTO_DEGRADE_DURATION_SEC / 60))min; will re-arm on next consultation marker"
    rm -f "$DENY_AGGREGATE_FILE" 2>/dev/null || true
  fi
}

# Reset deny aggregate as soon as ANY consultation marker exists — that proves
# the MCP channel is alive in this session.
if any_consultation_markers; then
  rm -f "$DENY_AGGREGATE_FILE" 2>/dev/null || true
fi


# ─── StateEngine discovery hint (TRA-763) ──────────────────────────
# TRA-724 put the break-even for the trace_state_* loop at turns 25-28: below
# it the state block costs more than the history it replaces (median -5.6% to
# -8.4% billed), from turn 30 on 667 of 669 real sessions came out ahead
# (+33.2% billed at 50-99 turns, +68.7% at 200+). The seven schemas (838
# tokens) are therefore kept off the default `minimal` preset — which leaves
# the feature unreachable in exactly the sessions it pays off in. This counts
# guarded tool calls and, once past the threshold, points the agent at
# load_tools. Once per session, advisory only, never blocks.
STATE_HINT_TURNS=${TRACE_MCP_STATE_HINT_TURNS:-30}
# A non-numeric value here is not a bad hint, it is a dead guard: under
# `set -u` bash reads the string inside (( )) as a variable name and aborts
# the hook with no JSON on stdout, which fails open for every remaining
# guarded call in the session. Fall back to the default instead.
[[ "$STATE_HINT_TURNS" =~ ^-?[0-9]+$ ]] || STATE_HINT_TURNS=30
STATE_HINT_FILE="$READS_DIR/.state-hint-emitted"
STATE_SESSION_START="$READS_DIR/.session-start"
STATE_TURN_COUNTER="$READS_DIR/.session-turn-count"
STATE_HINT_MSG=""

# Count the call and prepare the one-shot hint message, but do NOT exit or
# bypass tool policy here: a deny/security decision on this turn still wins.
# allow_exit / allow_with_context emit the pending message on an allowing exit.
state_hint_prepare() {
  (( STATE_HINT_TURNS <= 0 )) && return 0        # 0 or negative disables the hint
  (( HEARTBEAT_DEAD == 1 )) && return 0          # no live channel to enable it on
  [[ -f "$STATE_HINT_FILE" ]] && return 0        # one shot per session
  case "${TRACE_MCP_PRESET:-}" in state|full) return 0 ;; esac  # already advertised

  local count=0
  [[ -f "$STATE_TURN_COUNTER" ]] && count=$(cat "$STATE_TURN_COUNTER" 2>/dev/null || echo 0)
  [[ "$count" =~ ^[0-9]+$ ]] || count=0
  count=$((count + 1))
  [[ "$count" == "1" ]] && touch "$STATE_SESSION_START" 2>/dev/null
  echo "$count" > "$STATE_TURN_COUNTER" 2>/dev/null || true
  (( count < STATE_HINT_TURNS )) && return 0

  # ponytail: "state is already in use" is inferred from state.db having been
  # written since this session started, not from watching the calls — the
  # guard's matcher is Read|Grep|Glob|Bash|Agent, so trace_state_* calls never
  # reach this hook. A concurrent session writing state.db swallows one soft
  # hint; a marker written by the server is the upgrade if that ever matters.
  if [[ -f "$STATE_SESSION_START" ]] && \
     [[ -n "$(find "$TRACE_STATE_HOME/state.db" -newer "$STATE_SESSION_START" 2>/dev/null)" ]]; then
    touch "$STATE_HINT_FILE" 2>/dev/null || true
    return 0
  fi

  STATE_HINT_MSG="[trace-mcp] ${count} tool calls this session. Past ~30 turns carry goal/plan in the state tools instead of restating progress: load_tools({ tools: [\"trace_state_init\", \"trace_state_patch\", \"trace_state_get\", \"trace_state_add_dead_end\"] }), then trace_state_init and patch per step. Skip if nearly done."
}

state_hint_prepare || true

# ─── One-shot latches for native tools ─────────────────────────────
# PostToolUse records a delivered pack and an applied verify_patch; from then
# on native exploration/editing is stopped so the model answers or patches
# from the pack instead of spending another round of Read/Bash tokens.
if [[ -f "$VERIFY_APPLIED_FILE" ]]; then
  deny "$TRACE_DONE_HINT" ""
fi
if [[ -f "$PACK_DONE_FILE" ]]; then
  case "$TOOL_NAME" in
    Read) pack_recovery && exit 0 ;;
    Grep)
      if pack_recovery; then
        _gt=$(printf '%s' "$INPUT" | jq -r '.tool_input.path // empty' 2>/dev/null)
        if [[ -d "${_gt:-.}" ]]; then
          # Never let an un-narrowed search through: no rewrite, no pass.
          [[ ! -L "$_gt" ]] || deny "$TRACE_PACK_HINT" ""
          _rw=$(printf '%s' "$INPUT" | jq -c '{hookSpecificOutput:{hookEventName:"PreToolUse",updatedInput:(
            (.tool_input // {}) + {glob:"*.{ts,tsx,mts,cts,js,jsx,mjs,cjs,py,pyi,go,rs,java,kt,kts,rb,php,cs,cpp,c,h,hpp,swift,scala,vue,svelte,astro}"}
            | del(.type))}}' 2>/dev/null)
          [[ -n "$_rw" ]] || deny "$TRACE_PACK_HINT" ""
          printf '%s\n' "$_rw"
        fi
        exit 0
      fi ;;
  esac
  deny "$TRACE_PACK_HINT" ""
fi

# ─── Write / Edit: guard state is off-limits ───────────────────────
# The guard mode file is project-local and otherwise agent-writable; the
# host permissions rule is the backstop, this is the message-rich layer.
if [[ "$TOOL_NAME" == "Write" || "$TOOL_NAME" == "Edit" || "$TOOL_NAME" == "MultiEdit" || "$TOOL_NAME" == "NotebookEdit" ]]; then
  case "$FILE_PATH" in
    .trace-mcp|.trace-mcp/*|*/.trace-mcp|*/.trace-mcp/*)
      deny \
        "trace-mcp guard state (.trace-mcp/) is read-only for the agent." \
        "Do not edit .trace-mcp/guard-mode or other guard state. Use TRACE_MCP_GUARD_MODE / TRACE_MCP_ENFORCE env or the trace-mcp app to change modes."
      ;;
  esac
  allow_exit
fi

if [[ "$TOOL_NAME" == "WebFetch" || "$TOOL_NAME" == "WebSearch" ]]; then
  allow_exit
fi

# ─── Read ──────────────────────────────────────────────────────────
if [[ "$TOOL_NAME" == "Read" ]]; then
  # .env files — always block, including narrow reads and fallback mode.
  # Secret leakage risk is independent of trace-mcp availability.
  if is_sensitive_env_file "$FILE_PATH"; then
    REL_PATH="${FILE_PATH#"$(pwd)"/}"
    deny \
      "Use get_env_vars for .env files — it masks secrets." \
      "get_env_vars { \"file\": \"${REL_PATH}\" } lists keys/types without values.\\nFilter: get_env_vars { \"pattern\": \"DB_\" }. Never read .env files directly (templates like .env.example are allowed)."
  fi

  # Targeted pre-Edit reads (offset/limit present) — always allow regardless
  # of ENFORCE_TIER. Read-before-Edit is a mandatory workflow step; blocking it
  # would prevent the agent from safely modifying code files.
  if [[ -n "$READ_OFFSET" ]] || [[ -n "$READ_LIMIT" ]]; then
    allow_exit
  fi

  # Non-code files — allow, but watch for "Second Brain" / per-feature .md
  # tours. Markdown files co-located with code (e.g. src/pipelines/steps/foo/
  # foo.md sitting next to executor.js) are a popular doc layout. Reading
  # 5+ of them is the same kind of token-burning navigation the guard blocks
  # for .ts files, just under a different extension. Counter is per-session;
  # README/CHANGELOG/LICENSE in repo root are unaffected because they don't
  # live under src/lib/packages/...
  if printf '%s' "$FILE_PATH" | grep -qiE "$NONCODE_EXT_RE"; then
    if printf '%s' "$FILE_PATH" | grep -qiE '\.mdx?$' \
       && printf '%s' "$FILE_PATH" | grep -qE '/(src|lib|packages|apps?|server|client|pkg|internal|modules|services|pipelines|cmd|tests?|specs?|features?)/' \
       && ! printf '%s' "$FILE_PATH" | grep -qE '/(docs?|node_modules|vendor|dist|build|\.git|target|out)/'; then
      MD_TOUR_THRESHOLD=${TRACE_MCP_GUARD_MD_HINT_THRESHOLD:-3}
      [[ "$MD_TOUR_THRESHOLD" =~ ^[0-9]+$ ]] || MD_TOUR_THRESHOLD=3
      MD_TOUR_FILE="$READS_DIR/.md-tour-count"
      MD_TOUR_COUNT=0
      if [[ -f "$MD_TOUR_FILE" ]]; then
        MD_TOUR_COUNT=$(cat "$MD_TOUR_FILE" 2>/dev/null || echo 0)
        [[ "$MD_TOUR_COUNT" =~ ^[0-9]+$ ]] || MD_TOUR_COUNT=0
      fi
      MD_TOUR_COUNT=$((MD_TOUR_COUNT + 1))
      echo "$MD_TOUR_COUNT" > "$MD_TOUR_FILE" 2>/dev/null || true
      if (( MD_TOUR_COUNT >= MD_TOUR_THRESHOLD )); then
        REL_PATH="${FILE_PATH#"$PROJECT_ROOT"/}"
        allow_with_context \
          "trace-mcp guard: ${MD_TOUR_COUNT}x docs inside source dirs — looks like a doc tour (${REL_PATH}). Reading is allowed; for per-feature docs get_feature_context / get_task_context is usually cheaper.\\n- get_feature_context { \"description\": \"...\" }\\n- get_task_context { \"task\": \"...\" }\\n- search { \"query\": \"...\", \"file_pattern\": \"**/*.md\" }"
      fi
    fi
    allow_exit
  fi

  # Files outside source dirs (e.g. configs without standard extensions).
  BASENAME="${FILE_PATH##*/}"
  if [[ "$BASENAME" != *.* ]] || printf '%s' "$FILE_PATH" | grep -qE '(^|/)(node_modules|vendor|dist|build|coverage|\.git|target|out)/'; then
    allow_exit
  fi

  # Code files: route through consultation marker / heartbeat.
  if printf '%s' "$FILE_PATH" | grep -qiE "$CODE_EXT_RE"; then
    REL_PATH="${FILE_PATH#"$PROJECT_ROOT"/}"

    # Out-of-repo paths — trace-mcp cannot index them, so strict must not block.
    # A path is out-of-repo when it is absolute and does not start with PROJECT_ROOT,
    # or when REL_PATH still starts with / (absolute path outside cwd).
    if [[ "$FILE_PATH" == /* ]] && [[ "$REL_PATH" == /* ]]; then
      # Absolute path that doesn't live under PROJECT_ROOT — not indexed.
      allow_exit
    fi

    # Heartbeat fallback — server is unavailable, allow Read with warning.
    # This is the legitimate fallback path; agents do not control it.
    if (( HEARTBEAT_DEAD == 1 )); then
      allow_with_context \
        "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Read as fallback — restart trace-mcp or run \\\"trace-mcp serve\\\" to re-enable strict routing."
    fi

    FILE_HASH=$(file_sha256 "$FILE_PATH")
    READ_STATE="$READS_DIR/$FILE_HASH"
    DENY_STATE="$READS_DIR/$FILE_HASH.deny"
    PREV_COUNT=0
    PREV_MTIME=""
    if [[ -f "$READ_STATE" ]]; then
      IFS=':' read -r PREV_COUNT PREV_MTIME < "$READ_STATE" || true
      [[ "$PREV_COUNT" =~ ^[0-9]+$ ]] || PREV_COUNT=0
    fi
    CUR_MTIME=$(file_mtime "$FILE_PATH")
    if [[ "$CUR_MTIME" != "$PREV_MTIME" ]]; then
      PREV_COUNT=0
    fi

    # Consultation marker check — server-side flag that the agent has called
    # a trace-mcp tool that touches this file. If present, Read is allowed.
    # The key is canonicalized (TRA-1737) the same way the server
    # canonicalizes it, so spelling variants of one file share one marker.
    REL_PATH_FOR_HASH=$(canonical_marker_key "$REL_PATH" "$PROJECT_ROOT")
    CONSULTED_HASH=$(file_sha256 "$REL_PATH_FOR_HASH")
    HAS_MARKER=0
    if [[ -n "$PROJECT_HASH" ]] && consulted_marker_exists "$CONSULTED_HASH"; then
      HAS_MARKER=1
    fi

    # Linked worktree: a file the branch changed is described by the index in its
    # main-checkout version, so a consultation cannot unlock anything useful —
    # the file on disk is the source of truth (GH #1481). Treated like a
    # consulted file below, so the read ledger and deny state stay accurate.
    if (( HAS_MARKER == 0 )) && worktree_delta_has "$FILE_PATH"; then
      HAS_MARKER=1
    fi

    # Ancestor-root fallback (TRA-1737): the server hashes its marker dir by
    # the session root it was launched with, which may be a PARENT of the
    # root this hook resolved (the sentinel walk stops at the nearest claimed
    # ancestor, usually the more specific one). When the primary lookup
    # misses, re-key the file against each ancestor root up to a bounded
    # depth and check that root's marker dir — a consultation recorded under
    # the parent then still unlocks the Read instead of deadlocking.
    if (( HAS_MARKER == 0 )) && [[ -n "$PROJECT_HASH" ]]; then
      case "$FILE_PATH" in
        /*) ABS_FILE="$FILE_PATH" ;;
        *) ABS_FILE="$(pwd)/$FILE_PATH" ;;
      esac
      ANCESTOR_DIR="$PROJECT_ROOT"
      ANCESTOR_DEPTH=0
      while (( ANCESTOR_DEPTH < 5 )); do
        ANCESTOR_DIR=$(dirname "$ANCESTOR_DIR")
        [[ "$ANCESTOR_DIR" == "/" ]] && break
        if is_shared_ancestor "$ANCESTOR_DIR"; then break; fi
        case "$ABS_FILE" in
          "$ANCESTOR_DIR"/*)
            ANCESTOR_REL="${ABS_FILE#"$ANCESTOR_DIR"/}"
            ANCESTOR_KEY=$(canonical_marker_key "$ANCESTOR_REL" "$ANCESTOR_DIR")
            ANCESTOR_HASH=$(project_hash_of "$ANCESTOR_DIR")
            ANCESTOR_MARKER=$(file_sha256 "$ANCESTOR_KEY")
            if [[ -n "$ANCESTOR_HASH" ]] && [[ -f "$STATUS_HOME/trace-mcp-consulted-${ANCESTOR_HASH}/${ANCESTOR_MARKER}" || -f "$TMP_HOME/trace-mcp-consulted-${ANCESTOR_HASH}/${ANCESTOR_MARKER}" ]]; then
              HAS_MARKER=1
              break
            fi
            ;;
        esac
        ANCESTOR_DEPTH=$((ANCESTOR_DEPTH + 1))
      done
    fi

    if (( HAS_MARKER == 1 )); then
      # Reset deny escalation — the agent did consult trace-mcp.
      rm -f "$DENY_STATE" 2>/dev/null || true
      # Repeat-read limit on unchanged file: force narrower lookups.
      if (( PREV_COUNT >= REPEAT_READ_LIMIT )); then
        deny \
          "Already read ${REL_PATH} ${PREV_COUNT}x this session — use get_symbol/get_outline instead of re-reading." \
          "Read ONE symbol with get_symbol { \"fqn\": \"SymbolName\" }, or get_outline { \"path\": \"${REL_PATH}\" } for signatures; get_context_bundle bundles a symbol with its imports. Counter resets when you Edit/Write the file."
      fi
      echo "$((PREV_COUNT + 1)):${CUR_MTIME}" > "$READ_STATE" 2>/dev/null || true
      allow_exit
    fi

    # No marker → first check whether we should auto-degrade based on
    # session-wide failure pattern. If maybe_auto_degrade trips, it sets
    # HEARTBEAT_DEAD=1 and we fall through to the fallback branch below.
    maybe_auto_degrade
    if (( HEARTBEAT_DEAD == 1 )); then
      allow_with_context \
        "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Read as fallback — restart trace-mcp to re-enable strict routing."
    fi

    # Navigation gate: an isolated read is cheaper natively than through us.
    nav_hit
    # No marker → deny. Track repeat denies for escalation.
    DENY_COUNT=0
    if [[ -f "$DENY_STATE" ]]; then
      DENY_COUNT=$(cat "$DENY_STATE" 2>/dev/null || echo 0)
      [[ "$DENY_COUNT" =~ ^[0-9]+$ ]] || DENY_COUNT=0
    fi
    DENY_COUNT=$((DENY_COUNT + 1))
    echo "$DENY_COUNT" > "$DENY_STATE" 2>/dev/null || true

    if (( DENY_COUNT >= 3 )); then
      backoff_hit "read-escalated"
      # Escalated diagnosis (TRA-1737), not a repeated hint: by the third
      # deny the get_outline calls so far are landing in a different root or
      # an empty index — say so and point at list_projects instead of
      # repeating the call that already failed to record a marker.
      deny \
        "BLOCKED (attempt #${DENY_COUNT}). No trace-mcp consultation for ${REL_PATH} under ${PROJECT_ROOT}." \
        "Diagnosis: ${DENY_COUNT}x blocked Reads with no marker for ${REL_PATH}. get_outline is hitting another project root or an empty index.\\nNext: list_projects to find the owning project, then get_outline { \"path\": \"...\" } relative to THAT root (or call_project_tool); one consultation unlocks Read.\\nIf trace-mcp is unreachable, fall back to native tools — auto-degrade after ${AUTO_DEGRADE_DENY_THRESHOLD} denies without a marker."
    fi

    if (( DENY_COUNT >= 2 )); then
      backoff_hit "read-escalated"
      # Escalated: hard imperative, no advisory framing.
      deny \
        "BLOCKED (attempt #${DENY_COUNT}). Read of ${REL_PATH} requires a prior trace-mcp consultation — none recorded." \
        "Required next call: get_outline { \"path\": \"${REL_PATH}\" }. Read is allowed once it succeeds.\\nIf trace-mcp is unreachable, fall back to native tools — auto-degrade after ${AUTO_DEGRADE_DENY_THRESHOLD} denies without a marker."
    fi

    # First-time deny: standard advisory, no "retry will work" hint.
    echo "0:${CUR_MTIME}" > "$READ_STATE" 2>/dev/null || true
    backoff_hit "read-first"
    deny \
      "Use trace-mcp for code reading — call get_outline first, then Read is allowed." \
      "For ${REL_PATH}: get_outline { \"path\": \"${REL_PATH}\" } records consultation (signatures only).\\nAlso: get_symbol { \"fqn\": \"SymbolName\" } for one symbol; search { \"query\": \"keyword\" } to locate code; get_feature_context { \"description\": \"...\" } for task context."
  fi

  allow_exit
fi

# ─── Grep ──────────────────────────────────────────────────────────
if [[ "$TOOL_NAME" == "Grep" ]]; then
  # GREP_PATH / GREP_GLOB / GREP_TYPE / PATTERN were parsed above in one jq.

  GREP_BLOCK_ENV=0
  if env_pattern_is_sensitive "$GREP_GLOB"; then
    GREP_BLOCK_ENV=1
  fi
  if is_sensitive_env_file "$GREP_PATH"; then
    GREP_BLOCK_ENV=1
  fi
  if (( GREP_BLOCK_ENV == 1 )); then
    deny \
      "Use get_env_vars for .env files — it masks sensitive values." \
      "get_env_vars { \"pattern\": \"KEY_PREFIX\" } — find env vars without exposing values. Template files (.env.example/.env.sample) are allowed."
  fi

  if printf '%s' "$GREP_GLOB" | grep -qE "$NONCODE_GLOB_RE"; then
    allow_exit
  fi
  case "$GREP_TYPE" in
    md|mdx|json|jsonc|yaml|yml|toml|xml|html|css|scss|sql|csv|txt) allow_exit ;;
  esac
  if [[ -n "$GREP_PATH" ]] && printf '%s' "$GREP_PATH" | grep -qE "$EXCLUDE_PATH_RE"; then
    allow_exit
  fi
  # Grep on a non-code file (e.g. README.md, package.json) is legitimate.
  if [[ -n "$GREP_PATH" ]] && printf '%s' "$GREP_PATH" | grep -qiE "$NONCODE_EXT_RE"; then
    allow_exit
  fi
  # Out-of-repo path — trace-mcp cannot index it.
  if [[ "$GREP_PATH" == /* && "$GREP_PATH" != "$PROJECT_ROOT" && "$GREP_PATH" != "$PROJECT_ROOT/"* ]]; then
    allow_exit
  fi

  # Linked worktree: grep on a single file the branch changed (GH #1481).
  if [[ -n "$GREP_PATH" ]] && worktree_delta_has "$GREP_PATH"; then
    allow_exit
  fi

  # Heartbeat / bypass fallback applies to Grep too. Also try auto-degrade.
  if (( HEARTBEAT_DEAD == 1 )); then
    allow_with_context \
      "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Grep as fallback — restart trace-mcp to re-enable strict routing."
  fi
  maybe_auto_degrade
  if (( HEARTBEAT_DEAD == 1 )); then
    allow_with_context \
      "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Grep as fallback."
  fi

  nav_hit
  deny \
    "Use trace-mcp for code search — it understands symbols and relationships." \
    "For \"${PATTERN}\": search { \"query\": \"${PATTERN}\" } locates symbols; find_usages { \"fqn\": \"...\" } lists usage sites, callers and references. Grep is for non-code files (.md, .json, .yaml, config)."
fi

# ─── Glob ──────────────────────────────────────────────────────────
if [[ "$TOOL_NAME" == "Glob" ]]; then
  # GLOB_PATTERN was parsed above in one jq.

  if env_pattern_is_sensitive "$GLOB_PATTERN"; then
    deny \
      "Use get_env_vars for .env files — it masks sensitive values." \
      "get_env_vars {} lists all env vars across all .env files. Template files (.env.example/.env.sample) are allowed."
  fi

  if printf '%s' "$GLOB_PATTERN" | grep -qE "$NONCODE_GLOB_RE"; then
    allow_exit
  fi
  # Excluded/vendored dirs — trace-mcp ignores them, glob them directly.
  if printf '%s' "$GLOB_PATTERN" | grep -qE "$EXCLUDE_PATH_RE"; then
    allow_exit
  fi
  # Outside the project root — trace-mcp cannot index it.
  if [[ "$GLOB_PATTERN" == /* && "$GLOB_PATTERN" != "$PROJECT_ROOT" && "$GLOB_PATTERN" != "$PROJECT_ROOT/"* ]]; then
    allow_exit
  fi

  if (( HEARTBEAT_DEAD == 1 )); then
    allow_with_context \
      "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Glob as fallback."
  fi
  maybe_auto_degrade
  if (( HEARTBEAT_DEAD == 1 )); then
    allow_with_context \
      "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Glob as fallback."
  fi

  nav_hit
  deny \
    "Use trace-mcp for code file discovery — it knows your project structure." \
    "For \"${GLOB_PATTERN}\": get_project_map { \"summary_only\": true } shows structure; search { \"query\": \"keyword\", \"file_pattern\": \"src/**\" } finds symbols; get_outline { \"path\": \"path/to/file\" } shows a file. Glob is for non-code files."
fi

# ─── Bash ──────────────────────────────────────────────────────────
if [[ "$TOOL_NAME" == "Bash" ]]; then
  # COMMAND was parsed above in one jq.

  # .env access via shell — block (independent of heartbeat). Token-based so
  # pipes/redirections and trailing template args can't hide `cat .env`.
  if command_touches_sensitive_env "$COMMAND"; then
    deny \
      "Use get_env_vars for .env files — it masks sensitive values." \
      "get_env_vars {} lists env vars across .env files; get_env_vars { \"pattern\": \"DB_\" } filters by key prefix. Never cat/grep .env via shell — secrets leak into context. Templates (.env.example/.env.sample) are allowed."
  fi

  # Guard state is managed by trace-mcp, not by the agent running shell
  # commands: `echo coach > .trace-mcp/guard-mode` would silently disable
  # enforcement. Host permissions also deny Write/Edit there.
  GUARD_STATE_WRITE_RE='(\.trace-mcp/(guard-mode|install-date))|((>|>>|tee|sed[[:space:]]+-i|rm|mv|cp|touch|chmod)[^;&|]*\.trace-mcp(/|[^A-Za-z0-9._-]|$))'
  if printf '%s' "$COMMAND" | grep -qE "$GUARD_STATE_WRITE_RE"; then
    deny \
      "trace-mcp guard state (.trace-mcp/guard-mode) is read-only for the agent." \
      "Do not modify .trace-mcp/guard-mode or install-date. Set TRACE_MCP_GUARD_MODE / TRACE_MCP_ENFORCE in the environment or change the mode in the trace-mcp app."
  fi

  # Strip grep/rg --exclude* option arguments before classification. An
  # `--exclude-dir=.git --exclude-dir=.trace-mcp` filter is a search option,
  # NOT proof the searched tree is excluded: `grep -rn foo . --exclude-dir=.git`
  # still greps every source file in the repo and used to slip through.
  CLASSIFY_CMD=$(printf '%s' "$COMMAND" | sed -E 's/--exclude-(dir|from)(=|[[:space:]]+)[^[:space:]]+//g; s/--exclude(=|[[:space:]]+)[^[:space:]]+//g')

  # Git stash internals: `git stash list/show/pop/push/drop/save/apply`,
  # and `git show stash@{N}[:path]` for stash inspection/extraction. These
  # are workflow ops on git-internal refs, not source-code reading, so
  # they bypass the code-ext deny below.
  if printf '%s' "$COMMAND" | grep -qE '(^|[ |;&])git +stash( |$)'; then
    allow_exit
  fi
  if printf '%s' "$COMMAND" | grep -qE '(^|[ |;&])git +show +(--[a-zA-Z=-]+ +)*stash@\{[0-9]+\}(:|$| )'; then
    allow_exit
  fi

  # ─── Fallback when trace-mcp can't answer (TRA-845) ───────────────
  # Read/Grep/Glob all degrade to allow-with-warning when the heartbeat is
  # dead, bypassed or auto-degraded. The Bash branch never did, so a stopped
  # daemon hard-denied `grep -rn foo src/`, `cat src/x.ts`, `ls src/` and
  # `git diff` with no working alternative — the "self-inflicted footgun"
  # an external review named. Called immediately before each navigation
  # deny below (not at branch entry) so ordinary Bash calls stay silent.
  # The .env rule above stays unconditional: it is a secrets rule, not a
  # navigation-cost tradeoff.
  # ponytail: reads the liveness verdict only; it deliberately does NOT call
  # maybe_auto_degrade. The deny counter is shared across tools, and feeding
  # it from six Bash sites tripped the auto-bypass on ordinary sessions. Read/
  # Grep/Glob denies still drive it, and the bypass sentinel they write is
  # honoured here — Bash rides along instead of counting twice.
  bash_fallback_if_unavailable() {
    if (( HEARTBEAT_DEAD == 1 )); then
      allow_with_context \
        "trace-mcp guard: ${HEARTBEAT_REASON}. Allowing Bash as fallback — restart trace-mcp to re-enable strict routing."
    fi
  }

  # Code extension appearing anywhere in a command (not `$`-anchored): catches
  # `cat src/App.tsx | wc -l` and git commands with trailing pipes/flags.
  CODE_EXT_ANYWHERE_RE='\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro|blade\.php)([^a-zA-Z0-9]|$)'

  # git show/diff/log -p/blame on code paths — these are de-facto Read.
  if printf '%s' "$COMMAND" | grep -qiE "$CODE_EXT_ANYWHERE_RE"; then
    if printf '%s' "$COMMAND" | grep -qE '(^|[ |;&])git +(show|blame|cat-file)( |$)'; then
      bash_fallback_if_unavailable
      nav_hit
      backoff_hit "bash-git-show"
      deny \
        "Use trace-mcp instead of \"git show/blame/cat-file\" for reading code." \
        "get_symbol { \"fqn\": \"...\" } reads one symbol; get_outline { \"path\": \"...\" } shows structure; get_changed_symbols compares branches. Use git show/blame only on non-code files."
    fi
    if printf '%s' "$COMMAND" | grep -qE '(^|[ |;&])git +log +.*(-p|--patch)( |$)'; then
      bash_fallback_if_unavailable
      nav_hit
      backoff_hit "bash-git-log-p"
      deny \
        "Use trace-mcp instead of \"git log -p\" for reading code." \
        "compare_branches { \"branch\": \"current\" } diffs symbols; get_changed_symbols {} lists changed symbols."
    fi
    if printf '%s' "$COMMAND" | grep -qE '(^|[ |;&])git +diff( |$)'; then
      bash_fallback_if_unavailable
      nav_hit
      backoff_hit "bash-git-diff"
      deny \
        "Use trace-mcp instead of \"git diff\" on code files." \
        "compare_branches { \"branch\": \"current\" } diffs symbols; get_changed_symbols {} lists changed symbols. Use git diff only on non-code files."
    fi
  fi

  # ─── Shared source-dir heuristic ──────────────────────────────────
  # Matching on known source-tree directory names (rather than requiring a
  # trailing file extension on the whole command) catches pathless/recursive
  # forms like `grep -rn foo src/` or `find src -type f` where no filename
  # with an extension ever appears.
  # Deliberately excludes docs/ and config/ (and resources/): read-only shell
  # access to non-code config/docs must stay allowed (cat config/app.yaml,
  # grep -rn db config/, grep -rn TODO docs/).
  SOURCE_DIR_RE='(^|[ /])(src|lib|packages|apps?|server|client|pkg|internal|modules|services|pipelines|cmd|tests?|specs?|features?|routes|database|templates|migrations|bootstrap|public|traits|entities|domain|infra)([/ ]|$)'
  SAFE_ROOT_RE='(^|[ ])(/tmp|/var|/private|/usr|/etc|~/|\$HOME)'

  # Command-position match: `ls`/`find` at the start of a simple command (after
  # separators, env assignments, `command`, or `xargs`) — not `echo ls src/`.
  LS_FIND_CMD_RE='(^|[|;&(`])[[:space:]]*([A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*[[:space:]]+)*(command[[:space:]]+)?(ls|find)([[:space:]]|$)|xargs[[:space:]]+(ls|find)([[:space:]]|$)'

  # Recursive text search over the repo root (`.` / `./`) is code exploration
  # even without a source-dir token or file extension — exactly the shape
  # Claude Code emitted itself (`grep -rn ... . --exclude-dir=.git`).
  SEARCH_CMD_RE='(^|[|;&(`])[[:space:]]*([A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*[[:space:]]+)*(command[[:space:]]+)?(grep|rg|ag)([[:space:]]|$)|xargs[[:space:]]+(grep|rg|ag)([[:space:]]|$)'
  REPO_ROOT_SCAN=0
  if printf '%s' "$CLASSIFY_CMD" | grep -qE "$SEARCH_CMD_RE"; then
    case " $CLASSIFY_CMD " in
      *" . "*|*" ./ "*|*' "." '*|*' "./" '*|*" \"\.\" "*|*" \"\./\" "*) REPO_ROOT_SCAN=1 ;;
    esac
  fi

  # `ls` / `find` on source-tree paths — code exploration disguised as listing.
  # Allows: `ls`, `ls .`, `ls -la`, `ls /tmp/...`, `ls dist/`, `find . -name foo`,
  #         `find /tmp -type f`; denies: `ls src/...`, `find src -type f`.
  if printf '%s' "$CLASSIFY_CMD" | grep -qE "$LS_FIND_CMD_RE" \
     && printf '%s' "$CLASSIFY_CMD" | grep -qE "$SOURCE_DIR_RE" \
     && ! printf '%s' "$CLASSIFY_CMD" | grep -qE "$EXCLUDE_DIR_CMD_RE" \
     && ! printf '%s' "$CLASSIFY_CMD" | grep -qE "$SAFE_ROOT_RE"; then
    bash_fallback_if_unavailable
    nav_hit
    backoff_hit "bash-ls-find"
    deny \
      "Use trace-mcp instead of \"ls\"/\"find\" on source-tree paths — it knows your project structure." \
      "get_project_map { \"summary_only\": true } shows structure; get_outline { \"path\": \"src/foo/bar.ts\" } lists symbols; search { \"query\": \"keyword\", \"file_pattern\": \"src/**\" } finds symbols. Use ls/find on non-source dirs (dist/, build/, /tmp, ~, node_modules/)."
  fi

  # Safe Bash whitelist (allows env-prefixed forms like `LC_ALL=C git ...`).
  if printf '%s' "$COMMAND" | grep -qE "$SAFE_BASH_RE"; then
    allow_exit
  fi

  # Code exploration via shell on code files — block.
  # Triggers: grep/rg/find/cat/head/tail/less/more/awk/sed/bat/code/subl/view
  # in command position combined with EITHER a code-file extension anywhere,
  # a known source-tree directory argument, OR a recursive search over the
  # repo root. `--exclude-dir` options were stripped above, so they cannot
  # whitelist the command.
  SHELL_READ_CMD_RE='(^|[|;&(`])[[:space:]]*([A-Za-z_][A-Za-z0-9_]*=[^[:space:]]*[[:space:]]+)*(command[[:space:]]+)?(grep|rg|find|cat|head|tail|less|more|awk|sed|bat|view|subl|code)([[:space:]]|$)|xargs[[:space:]]+(grep|rg|find|cat|head|tail|less|more|awk|sed|bat)([[:space:]]|$)'

  # Non-code operands: a command may target ONLY non-code files (e.g.
  # `cat templates/page.yaml`, `cat templates/page.html`), but a non-code
  # extension mentioned anywhere must not clear a scan that still targets
  # code (`grep -rn foo src/ README.md`, `rg -n foo . -g "!*.md"`). Check the
  # path operands themselves; a source-dir operand must be a non-code file OR
  # the command must carry a positive non-code include/glob
  # (`grep -rn key src/ --include="*.json"`), and a repo-root scan always needs
  # that positive non-code include/glob. Uses the same NONCODE ext set as the
  # Read branch (NONCODE_GLOB_RE).
  NONCODE_GLOB_ARG_RE="(^|[[:space:]])(--include|-g|--glob)(=|[[:space:]]+)[\"']?[^\"'![:space:]]*${NONCODE_GLOB_RE}"
  HAS_NONCODE_GLOB_ARG=0
  if printf '%s' "$CLASSIFY_CMD" | grep -qE "$NONCODE_GLOB_ARG_RE"; then
    HAS_NONCODE_GLOB_ARG=1
  fi
  NONCODE_TARGETS_ONLY=0
  if printf '%s' "$CLASSIFY_CMD" | grep -qiE "$NONCODE_GLOB_RE"; then
    NONCODE_TARGETS_ONLY=1
    while IFS= read -r _tok; do
      [[ -n "$_tok" ]] || continue
      _tok="${_tok#\"}"
      _tok="${_tok%\"}"
      _tok="${_tok#\'}"
      _tok="${_tok%\'}"
      if printf '%s' "$_tok" | grep -qE "$SOURCE_DIR_RE" \
         && ! printf '%s' "$_tok" | grep -qiE "$NONCODE_GLOB_RE" \
         && (( HAS_NONCODE_GLOB_ARG == 0 )); then
        NONCODE_TARGETS_ONLY=0
        break
      fi
    done < <(printf '%s' "$CLASSIFY_CMD" | tr '[:blank:]' '\n')
    if (( NONCODE_TARGETS_ONLY == 1 )) && (( REPO_ROOT_SCAN == 1 )) \
       && (( HAS_NONCODE_GLOB_ARG == 0 )); then
      NONCODE_TARGETS_ONLY=0
    fi
  fi

  if printf '%s' "$CLASSIFY_CMD" | grep -qE "$SHELL_READ_CMD_RE" \
     && ! printf '%s' "$CLASSIFY_CMD" | grep -qE "$EXCLUDE_DIR_CMD_RE" \
     && ! printf '%s' "$CLASSIFY_CMD" | grep -qE "$SAFE_ROOT_RE" \
     && { printf '%s' "$CLASSIFY_CMD" | grep -qiE "$CODE_EXT_ANYWHERE_RE" \
          || { { printf '%s' "$CLASSIFY_CMD" | grep -qE "$SOURCE_DIR_RE" || (( REPO_ROOT_SCAN == 1 )); } \
               && (( NONCODE_TARGETS_ONLY == 0 )); }; }; then
    bash_fallback_if_unavailable
    nav_hit
    backoff_hit "bash-code-shell"
    deny \
      "Use trace-mcp instead of shell commands for code exploration." \
      "trace-mcp has structured tools: search (symbols by name), get_symbol (one symbol), get_outline (file structure), find_usages (all references). Use Bash for builds, tests, git, and system commands."
  fi

  # Input redirection from a code file: `cmd < src/foo.ts`.
  if printf '%s' "$COMMAND" | grep -qE '< +[^ ]+' && printf '%s' "$COMMAND" | grep -qiE "$CODE_EXT_ANYWHERE_RE"; then
    bash_fallback_if_unavailable
    nav_hit
    backoff_hit "bash-input-redir"
    deny \
      "Use trace-mcp instead of shell input-redirection on code files." \
      "get_symbol reads one symbol; get_outline shows structure."
  fi

  allow_exit
fi

# ─── Agent ─────────────────────────────────────────────────────────
# Whitelist-based: allow Agent(general-purpose) only when description
# contains an explicit non-exploration verb. Agent(Explore) is always denied.
if [[ "$TOOL_NAME" == "Agent" || "$TOOL_NAME" == "Task" ]]; then
  # SUBAGENT_TYPE and DESCRIPTION were parsed above in one jq. The allowlist
  # match is case-insensitive (grep -qiE), staying bash-3.2 portable.

  if [[ "$SUBAGENT_TYPE" == "Explore" ]]; then
    deny \
      "Agent(Explore) wastes ~50K tokens on overhead. Use trace-mcp tools instead (~4K tokens)." \
      "get_task_context { \"task\": \"your exploration goal\" } gets focused context in one call; get_feature_context { \"description\": \"what you need\" } finds relevant symbols; get_project_map { \"summary_only\": true } shows project structure."
  fi

  if [[ "$SUBAGENT_TYPE" == "general-purpose" ]]; then
    # Allowed verbs — Agent is reasonable for these. The regex matches ANY
    # word in the description (not just the first word), so multi-word
    # descriptions like "add empty-index warning to co_changes" match via
    # `add` and "reduce fps in security scanners" matches via `reduce`.
    #
    # Pure-exploration verbs we deliberately DO NOT add: explore, investigate,
    # understand, find (out), research, discover, document, list, where (is),
    # how (does), analyze (alone — typically maps to exploration; pair it
    # with fix/refactor/etc. to opt back in).
    ALLOW_RE='\b(write|writes|writing|wrote|implement|implements|implementing|implemented|build|builds|building|built|create|creates|creating|created|generate|generates|generating|generated|run|runs|running|ran|execute|executes|executing|executed|test|tests|testing|tested|deploy|deploys|deploying|deployed|publish|publishes|publishing|published|fix|fixes|fixing|fixed|refactor|refactors|refactoring|refactored|migrate|migrates|migrating|migrated|upgrade|upgrades|upgrading|upgraded|configure|configures|configuring|configured|install|installs|installing|installed|fetch|fetches|fetching|fetched|web search|search the web|plan|plans|planning|planned|review pr|review the pr|open a pr|open pr|compare|compares|comparing|compared|audit|audits|auditing|audited|benchmark|benchmarks|benchmarking|benchmarked|measure|measures|measuring|measured|verify|verifies|verifying|verified|evaluate|evaluates|evaluating|evaluated|rewrite|rewrites|rewriting|rewrote|rewritten|convert|converts|converting|converted|expand|expands|expanding|expanded|reduce|reduces|reducing|reduced|flip|flips|flipping|flipped|validate|validates|validating|validated|inspect|inspects|inspecting|inspected|add|adds|adding|added|remove|removes|removing|removed|delete|deletes|deleting|deleted|update|updates|updating|updated|enable|enables|enabling|enabled|disable|disables|disabling|disabled|wire|wires|wiring|wired|port|ports|porting|ported|extract|extracts|extracting|extracted|inline|inlines|inlining|inlined|flatten|flattens|flattening|flattened|harden|hardens|hardening|hardened|patch|patches|patching|patched|bump|bumps|bumping|bumped|rename|renames|renaming|renamed|move|moves|moving|moved|split|splits|splitting|merge|merges|merging|merged|drop|drops|dropping|dropped|introduce|introduces|introducing|introduced|replace|replaces|replacing|replaced|annotate|annotates|annotating|annotated|optimize|optimizes|optimizing|optimized|profile|profiles|profiling|profiled|debug|debugs|debugging|debugged)\b'
    if ! printf '%s' "$DESCRIPTION" | grep -qiE "$ALLOW_RE"; then
      backoff_hit "agent-no-verb"
      deny \
        "Agent(general-purpose) without an explicit action verb is treated as exploration. Use trace-mcp tools instead — they cost ~4K tokens vs ~50K per agent." \
        "get_task_context { \"task\": \"${DESCRIPTION}\" } replaces exploration agents (~4K tokens); get_feature_context { \"description\": \"...\" } finds relevant code; find_usages / get_change_impact analyze relationships; batch { \"calls\": [...] } runs multiple lookups. For real coding work, rephrase with an action verb (add/fix/refactor/compare/audit/benchmark/rewrite/reduce/expand/extract/harden/wire/...)."
    fi
  fi

  allow_exit
fi

exit 0
