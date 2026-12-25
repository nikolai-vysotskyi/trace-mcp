#!/bin/bash
# trace-mcp-launcher v0.6.18
# Stable shim: MCP clients invoke this path forever; it resolves node + cli.js
# at runtime from a config file written by `trace-mcp init`, with a probe
# fallback for when the config is stale (e.g. Node was reinstalled, or the
# global package moved to a different npm prefix).
#
# Managed by trace-mcp — do not edit by hand. Re-run `trace-mcp init` to refresh.

set -u

# HOME is not guaranteed. A systemd unit with `User=` but no `Environment=HOME`,
# a container ENTRYPOINT, a bare launchd job, an `env -i` wrapper — all of them
# spawn the MCP client without it, and every bare `$HOME` below is then a hard
# abort under `set -u`: exit 1, a raw bash error into the client's stderr, no
# recovery message, no log line, no probe. The probe loss is the worse half:
# `node_candidates` expands its whole `for` list before the first iteration, so
# `/opt/homebrew/bin/node` — listed *before* the `$HOME` entry — is never even
# emitted, and a machine with a perfectly good node reports "node binary not
# found" (TRA-1163, reproduced both ways).
#
# One guard here rather than `${HOME:-}` at ~15 call sites: the failure is the
# class, not any one path. Bash expands `~` from the passwd database when HOME
# is unset, which is exactly the value the missing variable should have had.
#
# The `unset` is load-bearing, not tidiness. HOME set to the EMPTY STRING is a
# real spawn shape (a launcher that exports every variable it knows, known or
# not), and `~` consults the passwd database ONLY when HOME is unset — with
# HOME="" it expands to the current value, i.e. stays empty, and every path
# below resolves against `/`: `$HOME/.trace` becomes `/.trace`, which is
# unwritable for a normal user and, in a container running as root, is
# silently CREATED at the filesystem root.
#
# If passwd has no home either, refuse to root paths at `/` — a nonexistent
# directory makes the probe fall through to its npm-prefix sources and, at
# worst, die with the recovery message, which is the honest outcome.
#
# Exported, because cli.js resolves its own state directory from it and an
# unset HOME there is a second outage hiding behind this one.
if [ -z "${HOME:-}" ]; then
  unset HOME
  HOME=~
  [ -n "$HOME" ] || HOME=/nonexistent
fi
export HOME

# The shim inherits the MCP client's PATH, and a client started in a project
# directory routinely carries that repository's `node_modules/.bin` on it. Every
# helper this script runs (date, sed, head, ls, realpath, mv, ...) would
# otherwise be resolvable to a repo-controlled executable. Pin PATH to system
# directories for our own work and hand the client's PATH back to node right
# before exec — the server itself needs it to find git, LSP servers and npm.
CLIENT_PATH="$PATH"
PATH=/usr/bin:/bin:/usr/sbin:/sbin
PINNED_PATH="$PATH"
export PATH

# Determine TRACE_HOME:
# 1. Explicit TRACE_MCP_HOME or TRACE_MCP_DATA_DIR override always wins.
# 2. Sibling directory of this shim: the shim is installed at <TRACE_HOME>/bin/trace
#    or <TRACE_HOME>/bin/trace-mcp. If launcher.env exists in that parent directory,
#    use it. This survives MCP clients spawned with an isolated or modified HOME
#    (e.g. Antigravity, containers, launchd, Claude Code --isolated).
# 3. $HOME/.trace (the standard default).
# 4. $HOME/.trace-mcp (pre-TRA-611 legacy home).
if [ -n "${TRACE_MCP_HOME:-}" ]; then
  TRACE_HOME="$TRACE_MCP_HOME"
elif [ -n "${TRACE_MCP_DATA_DIR:-}" ]; then
  TRACE_HOME="$TRACE_MCP_DATA_DIR"
else
  SHIM_FILE=""
  if [ -n "${BASH_SOURCE[0]:-}" ]; then
    SHIM_FILE="${BASH_SOURCE[0]}"
  elif [ -n "${0:-}" ]; then
    SHIM_FILE="$0"
  fi
  if [ -n "$SHIM_FILE" ]; then
    REAL_SHIM="$SHIM_FILE"
    # Dereference symlinks so invoking via ~/.trace-mcp/bin/trace-mcp (which symlinks
    # to ~/.trace/bin/trace) resolves to the canonical install directory holding
    # launcher.env even when ~/.trace-mcp has no config of its own.
    while [ -L "$REAL_SHIM" ]; do
      target="$(readlink "$REAL_SHIM" 2>/dev/null)" || break
      case "$target" in
        /*) REAL_SHIM="$target" ;;
        *) REAL_SHIM="$(dirname "$REAL_SHIM")/$target" ;;
      esac
    done
    SHIM_DIR="$(dirname "$REAL_SHIM")"
    if [ -d "$SHIM_DIR" ]; then
      CANDIDATE_HOME="$(cd "$SHIM_DIR/.." 2>/dev/null && pwd -P)"
      if [ -n "$CANDIDATE_HOME" ] && { [ -f "$CANDIDATE_HOME/launcher.env" ] || [ -f "$CANDIDATE_HOME/.config.json" ]; }; then
        TRACE_HOME="$CANDIDATE_HOME"
      fi
    fi
  fi
  if [ -z "${TRACE_HOME:-}" ]; then
    TRACE_HOME="$HOME/.trace"
    if [ ! -d "$TRACE_HOME" ] && [ -d "$HOME/.trace-mcp" ]; then
      TRACE_HOME="$HOME/.trace-mcp"
    fi
  fi
fi

# Export so cli.js (and src/global.ts) connects to the same state directory
export TRACE_MCP_HOME="$TRACE_HOME"
export TRACE_MCP_DATA_DIR="$TRACE_HOME"

CONFIG="$TRACE_HOME/launcher.env"
LOG="$TRACE_HOME/launcher.log"
# One global node_modules root per line, appended by each install.
PKG_ROOTS_FILE="$TRACE_HOME/pkg-roots"
# Where the desktop app last saw itself, written by the app on every launch
# (packages/app/src/main/install-path.ts). The only pointer to an app-only
# install that survives the app being moved.
APP_LOCATION_FILE="$TRACE_HOME/app-location.json"

# Rotate once per invocation, before the first append (TRA-702). The shim runs
# once per MCP client launch and writes a couple of lines, so a size check here
# costs one stat and bounds the file at 2 x LOG_MAX_BYTES across both
# generations. Without it launcher.log only ever grew — 9.7 MB observed.
LOG_MAX_BYTES=${TRACE_MCP_LOG_MAX_BYTES:-5242880}
# The override is user input. `[ x -gt y ]` on a non-numeric operand prints
# "integer expression expected" straight to the MCP client's stderr, which is
# exactly the leak TRA-797 closed elsewhere — bound it here, as the shim
# already does for NODE_MIN_MAJOR below.
case "$LOG_MAX_BYTES" in
  ''|*[!0-9]*) LOG_MAX_BYTES=5242880 ;;
esac
rotate_log() {
  [ -f "$LOG" ] || return 0
  # stat is not portable between GNU and BSD, and the two disagree in a way a
  # single `a || b` substitution cannot survive: GNU reads `-f %z FILE` as a
  # request for the filesystem holding `%z`, prints a multi-line report for
  # FILE on *stdout* and exits 1 — so the fallback runs but its number is
  # captured appended to that report, and the numeric guard below then rejects
  # the lot. That is why this never rotated on Linux (TRA-707). Try each form
  # separately and check for a plain number after each; BSD rejects `-c` on
  # stderr only, so nothing leaks either way.
  size=$(stat -c %s "$LOG" 2>/dev/null) || size=''
  case "$size" in
    ''|*[!0-9]*) size=$(stat -f %z "$LOG" 2>/dev/null) || size='' ;;
  esac
  case "$size" in
    ''|*[!0-9]*) return 0 ;;
  esac
  [ "$size" -gt "$LOG_MAX_BYTES" ] || return 0
  mv -f "$LOG" "$LOG.1" 2>/dev/null || true
}
rotate_log

log() {
  # Best-effort append; never abort on log failure. `2>/dev/null` precedes the
  # append for the same reason it does in heal_config: redirections are applied
  # left to right, so an unwritable state home is silent instead of printing a
  # shell error into the MCP client's stderr on every start (TRA-797).
  printf '[%s] %s\n' "$(date -u +%FT%TZ 2>/dev/null || echo '-')" "$1" 2>/dev/null >> "$LOG" || true
}

die() {
  log "ERROR: $1"
  printf 'trace-mcp launcher: %s\n' "$1" >&2
  printf 'Recovery: npm i -g trace-mcp && trace-mcp init\n' >&2
  printf '          (or set TRACE_MCP_NODE_OVERRIDE / TRACE_MCP_CLI_OVERRIDE)\n' >&2
  exit 127
}

# cli.js is built for the `engines.node` range in package.json. An older node
# does not fail loudly — it dies on a SyntaxError the MCP client can only report
# as "failed to connect", which is why the major is checked before we exec.
NODE_MIN_MAJOR=${TRACE_MCP_NODE_MIN_MAJOR:-22}
# Env input, and it lands in `[ -lt ]` — bound it here for the same reason
# is_bounded_major exists below. Anything else falls back to the default.
case "$NODE_MIN_MAJOR" in
  [0-9]|[0-9][0-9]|[0-9][0-9][0-9]) ;;
  *) NODE_MIN_MAJOR=22 ;;
esac

# --- 1. Parse config safely (no `source` — RCE-safe, whitelist keys) ---
NODE_PATH=""
CLI_PATH=""
CONFIG_VERSION=""
CONFIG_ENGINE_MCP=""
CONFIG_ENGINE_SHORT=""
CONFIG_RUST_MCP=""
CONFIG_RUST_SHORT=""
CONFIG_RUST_VERSION_MCP=""
CONFIG_RUST_VERSION_SHORT=""
CONFIG_LAUNCHER_VERSION_MCP=""
CONFIG_LAUNCHER_VERSION_SHORT=""

# `-f` as well as `-r`: `-r` is true for a directory too, and reading one is
# an error, not an empty config (TRA-797).
if [ -f "$CONFIG" ] && [ -r "$CONFIG" ]; then
  # Read line by line, split on first `=`, whitelist allowed keys, strip one
  # layer of surrounding quotes. Unknown keys and shell metacharacters in
  # values are never evaluated — values are treated as opaque strings.
  #
  # `${key:-}`, not `$key`: when the very first `read` fails — an I/O error on
  # a network mount, a config that turned into a directory — `key` was never
  # assigned, and under `set -u` a bare `$key` aborts the shim with exit 1 and
  # a raw bash error. The client sees neither the recovery message nor the
  # probe fallback: an unreadable config becomes a dead server (TRA-797).
  while IFS='=' read -r key value || [ -n "${key:-}" ]; do
    # Strip trailing carriage returns for CRLF support (TRA-1197)
    key="${key%$'\r'}"
    value="${value%$'\r'}"
    # Skip comments and blank lines
    case "$key" in
      ''|\#*) continue ;;
    esac
    # Strip surrounding double-quotes (emitted by init for safety)
    value="${value%\"}"
    value="${value#\"}"
    case "$key" in
      TRACE_MCP_NODE) NODE_PATH="$value" ;;
      TRACE_MCP_CLI)  CLI_PATH="$value" ;;
      TRACE_MCP_VERSION) CONFIG_VERSION="$value" ;;
      # Engine selection / Rust binary keys written by the engine-aware
      # postinstall and desktop app. TRACE_MCP_* wins over the short
      # TRACE_* spellings when both appear, matching launcher.rs.
      TRACE_MCP_ENGINE) CONFIG_ENGINE_MCP="$value" ;;
      TRACE_ENGINE) CONFIG_ENGINE_SHORT="$value" ;;
      TRACE_MCP_RUST_CLI) CONFIG_RUST_MCP="$value" ;;
      TRACE_RUST_CLI) CONFIG_RUST_SHORT="$value" ;;
      TRACE_MCP_RUST_VERSION) CONFIG_RUST_VERSION_MCP="$value" ;;
      TRACE_RUST_VERSION) CONFIG_RUST_VERSION_SHORT="$value" ;;
      TRACE_MCP_LAUNCHER_VERSION) CONFIG_LAUNCHER_VERSION_MCP="$value" ;;
      TRACE_LAUNCHER_VERSION) CONFIG_LAUNCHER_VERSION_SHORT="$value" ;;
      # TRACE_MCP_NODE_MAJOR may appear in configs written by older versions.
    esac
  done < "$CONFIG"
fi
CONFIG_ENGINE="${CONFIG_ENGINE_MCP:-$CONFIG_ENGINE_SHORT}"
CONFIG_RUST_CLI="${CONFIG_RUST_MCP:-$CONFIG_RUST_SHORT}"
CONFIG_RUST_VERSION="${CONFIG_RUST_VERSION_MCP:-$CONFIG_RUST_VERSION_SHORT}"
CONFIG_LAUNCHER_VERSION="${CONFIG_LAUNCHER_VERSION_MCP:-$CONFIG_LAUNCHER_VERSION_SHORT}"

# --- 2. Env overrides (escape hatch for debugging) ---
# USING_OVERRIDE gates persistence (never bake an override into the config);
# USING_NODE_OVERRIDE gates the version check, and only the node override may
# waive that.
USING_OVERRIDE=0
USING_NODE_OVERRIDE=0
if [ -n "${TRACE_MCP_NODE_OVERRIDE:-}" ]; then
  NODE_PATH="$TRACE_MCP_NODE_OVERRIDE"
  USING_OVERRIDE=1
  USING_NODE_OVERRIDE=1
fi
if [ -n "${TRACE_MCP_CLI_OVERRIDE:-}"  ]; then CLI_PATH="$TRACE_MCP_CLI_OVERRIDE";   USING_OVERRIDE=1; fi

# The fast path lives below, after the helpers it needs — see section 3.

# --- 4. Probe fallback (stable sources only, no version globs) ---

# True for a script this shim can actually hand to node: a regular file with
# something in it.
#
# Both halves are load-bearing. `-f` alone was the TRA-1132 bug: it accepts a
# zero-byte dist/cli.js, which node runs as a valid empty program — exit 0, no
# output, no stderr — so the client sees a server that starts, says nothing and
# leaves, the shim logs no ERROR because its own exec worked, and the pair is
# already healed into launcher.env so every later start repeats it.
#
# `-s` alone reintroduces a different hole: it means "exists and size > 0",
# which a DIRECTORY satisfies (review of #1097). A stray `dist/cli.js`
# directory — the same half-restored-backup class this gate exists for, just
# in another shape — would then be accepted and exec'd instead of falling
# through to probe_cli, the swap-window backup and the app bundle, which is
# the fallback chain this whole path exists to keep reliable.
#
# ponytail: this catches truncation to zero, the shape an interrupted write
# actually leaves. A non-empty but incomplete bundle still gets exec'd —
# detecting that needs a parse, i.e. a fork on every client start, and there
# the exec itself is the cheaper detector.
is_usable_script() {
  [ -f "$1" ] && [ -s "$1" ]
}

# True for a value `[ -lt ]` can safely compare. Digits alone are not enough:
# a long-but-numeric string makes bash arithmetic abort with "integer
# expression expected", the test fails, and the gate would fail OPEN. Three
# digits covers every Node major this shim will ever meet.
is_bounded_major() {
  case "${1:-}" in
    [0-9]|[0-9][0-9]|[0-9][0-9][0-9]) return 0 ;;
    *) return 1 ;;
  esac
}

# Major version of a node binary, or non-zero if it will not run at all.
node_major() {
  local v
  # `ELECTRON_RUN_AS_NODE` is meaningless to a real node binary and is what
  # makes the app's own binary answer `-v` as the Node it embeds, so one form
  # covers both kinds of candidate.
  v=$(ELECTRON_RUN_AS_NODE=1 "$1" -v 2>/dev/null) || return 1
  v="${v#v}"
  v="${v%%.*}"
  is_bounded_major "$v" || return 1
  echo "$v"
}

# True unless $1 is one of our own `node-runtime` shims with a dangling target.
#
# The desktop app records `~/.trace/bin/node-runtime` as TRACE_MCP_NODE — a
# bash script that execs the binary inside trace-mcp.app with
# ELECTRON_RUN_AS_NODE (packages/app/src/main/daemon-install.ts). `[ -x ]` is
# true for that script long after the .app it points at has been replaced by an
# update, moved, or dragged to the Trash. So the fast path execs it, bash exits
# 126, and the MCP client loses all ~170 tools for the rest of the session —
# with no ERROR line anywhere, because from the shim's own side the exec
# succeeded. Reproduced against a real Homebrew node and cli.js sitting unused
# on the same disk (TRA-965).
#
# Two gates, in this order, and both matter:
#
#  1. The basename. RUNTIME_SHIM_NAME in daemon-install.ts is always
#     `node-runtime`, so anything else — every real node binary — is answered
#     without opening the file at all. Still worth having now that the fast
#     path verifies the node for real (TRA-1040): probing a shim means starting
#     Electron, and two builtin string tests are far cheaper than that.
#  2. The marker, matched anywhere in the header rather than on a fixed line:
#     the shim has gained comment lines before and may again, and a
#     line-number match would silently stop recognising it.
#
# Parsing uses shell builtins only, for gate 1's reason. Once the marker says
# this IS our shim, an unreadable or unparseable body is a failure, not a pass:
# returning "fine" there restores the exact outage this closes the moment the
# generator's `exec` line changes shape. Reprobing costs a probe; exec-ing an
# unverified shim costs the session.
node_runtime_shim_ok() {
  local line target='' marked=0 i=0
  case "$1" in
    */node-runtime|node-runtime) ;;
    *) return 0 ;;
  esac
  [ -f "$1" ] && [ -r "$1" ] || return 1
  while [ "$i" -lt 8 ] && IFS= read -r line; do
    i=$((i + 1))
    line="${line%$'\r'}"
    case "$line" in
      '# Managed by the trace-mcp app'*) marked=1 ;;
      'exec "'*'" "$@"')
        target="${line#exec \"}"
        target="${target%\" \"\$@\"}"
        ;;
    esac
  done < "$1"
  [ "$marked" = 1 ] || return 0
  [ -n "$target" ] && [ -x "$target" ]
}

# Resolve node from an nvm-layout tree ($1 = root, e.g. ~/.nvm or ~/Library/.../Herd/config/nvm).
# Handles: concrete aliases (v22.22.2), chained aliases (default → lts/hydrogen), and
# major-only shortcuts (default=22 → glob versions/node/v22.*).
node_from_nvm_tree() {
  local root="$1"
  [ -f "$root/alias/default" ] || return 1

  local ver
  ver=$(head -1 "$root/alias/default" 2>/dev/null)
  ver="${ver%$'\r'}"
  # Follow up to 2 levels of alias indirection (default → lts/hydrogen → v18.x.y)
  local i
  for i in 1 2; do
    if [ -n "$ver" ] && [ -f "$root/alias/$ver" ]; then
      ver=$(head -1 "$root/alias/$ver" 2>/dev/null)
      ver="${ver%$'\r'}"
    fi
  done
  [ -n "$ver" ] || return 1

  # Exact-match: v22.22.2 or bare v22.22.2 (no leading v is legal too)
  if [ -x "$root/versions/node/$ver/bin/node" ]; then
    echo "$root/versions/node/$ver/bin/node"
    return 0
  fi
  if [ -x "$root/versions/node/v$ver/bin/node" ]; then
    echo "$root/versions/node/v$ver/bin/node"
    return 0
  fi

  # Major-only shortcut: alias=`22` → expand to newest v22.* (sort -V = version-sort)
  if [[ "$ver" =~ ^[0-9]+$ ]]; then
    local match
    match=$(ls -d "$root/versions/node/v$ver".* 2>/dev/null | sort -V | tail -1)
    if [ -n "$match" ] && [ -x "$match/bin/node" ]; then
      echo "$match/bin/node"
      return 0
    fi
  fi

  return 1
}

# Resolve all candidate nodes from an nvm-layout tree ($1 = root).
# Emits the default alias first, then all installed versions sorted newest-first.
# This prevents an older default alias (e.g. Node 18) or missing default alias from
# masking newer supported Node versions installed in the same tree (TRA-1266).
nodes_from_nvm_tree() {
  local root="$1" n='' v list
  [ -d "$root/versions/node" ] || return 0
  if n=$(node_from_nvm_tree "$root"); then
    echo "$n"
  fi
  list=$(ls -d "$root"/versions/node/* 2>/dev/null | sort -V -r) || return 0
  while IFS= read -r v; do
    [ -n "$v" ] || continue
    [ -x "$v/bin/node" ] || continue
    [ -n "$n" ] && [ "$v/bin/node" = "$n" ] && continue
    echo "$v/bin/node"
  done <<< "$list"
}

# Resolve all global node_modules roots from an nvm-layout tree ($1 = root).
# Emits the default alias root first, then all installed versions sorted newest-first.
# This finds trace-mcp installed under another Node version even when the active alias
# points to a sibling version (TRA-1266).
pkg_roots_from_nvm_tree() {
  local root="$1" n='' v n_root='' list
  [ -d "$root/versions/node" ] || return 0
  if n=$(node_from_nvm_tree "$root"); then
    n_root="$(dirname "$n")/../lib/node_modules"
    [ -d "$n_root" ] && echo "$n_root"
  fi
  list=$(ls -d "$root"/versions/node/* 2>/dev/null | sort -V -r) || return 0
  while IFS= read -r v; do
    [ -n "$v" ] || continue
    [ -d "$v/lib/node_modules" ] || continue
    [ -n "$n_root" ] && [ "$v/lib/node_modules" = "$n_root" ] && continue
    echo "$v/lib/node_modules"
  done <<< "$list"
}

# Candidate user homes to probe for node managers and global packages.
# Survives MCP clients spawned with an isolated or modified HOME
# (e.g. Antigravity setting HOME=~/.agy/4, sandboxed runners, launchd, Claude Code --isolated).
candidate_homes() {
  local seen=":" th_base th_parent u u_home
  # 1. $HOME
  if [ -n "${HOME:-}" ] && [ -d "$HOME" ]; then
    seen="$seen$HOME:"
    echo "$HOME"
  fi
  # 2. Enclosing home of TRACE_HOME
  if [ -n "${TRACE_HOME:-}" ]; then
    th_base="$(basename "$TRACE_HOME" 2>/dev/null || true)"
    th_parent="$(dirname "$TRACE_HOME" 2>/dev/null || true)"
    if { [ "$th_base" = ".trace" ] || [ "$th_base" = ".trace-mcp" ]; } && [ -n "$th_parent" ] && [ -d "$th_parent" ]; then
      case "$seen" in
        *":$th_parent:"*) ;;
        *) seen="$seen$th_parent:"; echo "$th_parent" ;;
      esac
    fi
  fi
  # 3. System passwd user home (sanitize strictly to POSIX username chars to prevent injection via eval)
  for u in "${USER:-}" "${LOGNAME:-}"; do
    [ -n "$u" ] || continue
    case "$u" in
      ""|*[!a-zA-Z0-9_.-]*) continue ;;
    esac
    u_home="$(eval echo "~$u" 2>/dev/null || true)"
    case "$u_home" in
      ""|"~$u"|"~") continue ;;
    esac
    if [ -d "$u_home" ]; then
      case "$seen" in
        *":$u_home:"*) ;;
        *) seen="$seen$u_home:"; echo "$u_home" ;;
      esac
      break
    fi
  done
}

# Node shipped inside a prefix we only know about because our package lives
# there: a bundled runtime (Hermes, Antigravity) or a corporate
# `npm config set prefix`. pkg_roots() already enumerates those roots for the
# cli.js lookup; the node beside one of them is exactly the pair
# `trace-mcp init` recorded. Without this, a machine whose ONLY node is such a
# runtime dies with "node binary not found" while a working node + cli.js sit
# on disk — the mirror image of the prefix-pairing bug fixed in v0.4.0.
#
# Emits EVERY such node, not just the first: with the version gate below,
# stopping at the first one lets a root holding an old runtime mask a newer
# node recorded in a later root.
node_from_pkg_roots() {
  local root candidate
  while IFS= read -r root; do
    root="${root%$'\r'}"
    [ -n "$root" ] || continue
    # <prefix>/lib/node_modules → <prefix>/bin/node
    candidate="$root/../../bin/node"
    [ -x "$candidate" ] && normalise_path "$candidate"
  done <<< "$(pkg_roots)"
  return 0
}

# Absolute path of the desktop app bundle, per the location file the app
# rewrites on every launch. Parsed with builtins — the shim never spawns a
# JSON tool, and the value is an opaque path, never evaluated.
app_bundle() {
  local line path=''
  [ -f "$APP_LOCATION_FILE" ] && [ -r "$APP_LOCATION_FILE" ] || return 1
  # `|| [ -n "${line:-}" ]` — the same guard the config parser and pkg_roots
  # use, for the same reason: `read` reports failure on a final line with no
  # trailing newline, so a plain loop silently drops it. Today the writer emits
  # `appPath` first and pretty-printed, so only a closing brace would be lost —
  # but that is an accident of key order, not something this parser checks
  # (review of #1011).
  while IFS= read -r line || [ -n "${line:-}" ]; do
    line="${line%$'\r'}"
    case "$line" in
      *'"appPath"'*)
        path="${line#*\"appPath\"}"
        path="${path#*:}"
        path="${path#"${path%%[![:space:]]*}"}"   # ltrim
        path="${path#\"}"
        path="${path%%\"*}"
        ;;
    esac
  done < "$APP_LOCATION_FILE"
  case "$path" in
    /*) [ -d "$path" ] && echo "$path" && return 0 ;;
  esac
  return 1
}

# node and cli.js from inside the app bundle (TRA-996).
#
# A DMG install carries its own Node and its own cli.js and needs neither npm
# nor a system node — that is the whole point of `bin/node-runtime`. But every
# recovery path in this shim searched npm prefixes only, so the moment
# launcher.env stopped describing reality the machine had no second source:
# `probe_node` found nothing and the client lost all ~170 tools until someone
# re-launched the app. Reproduced two ways on an app-only sandbox: dragging
# trace-mcp.app to another folder (TRA-965's shim check fires, then dies at the
# probe), and deleting launcher.env. Both now recover without the app running.
#
# Bundle layout is macOS-only, matching daemon-install.ts, which is the only
# platform that ships an .app. `Contents/MacOS/*` rather than a hardcoded
# binary name: a bundle has exactly one main executable and the app is free to
# rename it.
# ponytail: glob the one binary instead of parsing Info.plist — CFBundleExecutable
# if a bundle ever ships a second executable there.
node_from_app_bundle() {
  local app c
  app=$(app_bundle) || return 1
  for c in "$app"/Contents/MacOS/*; do
    [ -f "$c" ] && [ -x "$c" ] && normalise_path "$c" && return 0
  done
  return 1
}

cli_from_app_bundle() {
  local app cli
  app=$(app_bundle) || return 1
  cli="$app/Contents/Resources/server/dist/cli.js"
  is_usable_script "$cli" && normalise_path "$cli"
}

# True when $1 is the app's own binary, or a node-runtime shim whose target
# is inside an .app bundle.
is_app_runtime() {
  case "$1" in
    *.app/Contents/MacOS/*) return 0 ;;
    */node-runtime|node-runtime)
      if [ -f "$1" ] && [ -r "$1" ]; then
        local line target='' i=0
        while [ "$i" -lt 8 ] && IFS= read -r line; do
          i=$((i + 1))
          line="${line%$'\r'}"
          case "$line" in
            'exec "'*'" "$@"')
              target="${line#exec \"}"
              target="${target%\" \"\$@\"}"
              ;;
          esac
        done < "$1"
        case "$target" in
          *.app/Contents/MacOS/*) return 0 ;;
        esac
      fi
      return 1
      ;;
    *) return 1 ;;
  esac
}

# Every node worth trying, one per line, most-likely-first.
node_candidates() {
  local n fnm_dir candidate h

  # 4a. System-wide stable paths (Homebrew, /usr/local)
  for candidate in /opt/homebrew/bin/node /usr/local/bin/node; do
    [ -x "$candidate" ] && echo "$candidate"
  done

  # 4b. Stable candidate-home paths: ~/.local, ~/.volta, nvm, Herd, fnm
  while IFS= read -r h; do
    [ -n "$h" ] || continue
    [ -x "$h/.local/bin/node" ] && echo "$h/.local/bin/node"
    [ -x "$h/.volta/bin/node" ] && echo "$h/.volta/bin/node"
    [ -x "$h/Library/pnpm/node" ] && echo "$h/Library/pnpm/node"
    [ -x "$h/.local/share/pnpm/node" ] && echo "$h/.local/share/pnpm/node"

    # 4c. nvm default alias + all installed versions (sorted newest-first)
    # 4d. Herd (same nvm-compatible tree)
    nodes_from_nvm_tree "$h/.nvm"
    nodes_from_nvm_tree "$h/Library/Application Support/Herd/config/nvm"

    # 4e. fnm default alias (three possible locations)
    for fnm_dir in \
      "$h/.local/share/fnm/aliases/default" \
      "$h/.fnm/aliases/default" \
      "$h/Library/Application Support/fnm/aliases/default"; do
      [ -x "$fnm_dir/bin/node" ] && echo "$fnm_dir/bin/node"
    done
  done <<< "$(candidate_homes)"

  # 4f. Node found on the client's original PATH (e.g. custom toolchains, non-standard managers).
  # Exclude any relative entry, anything inside $PWD, or any entry carrying node_modules
  # to prevent untrusted repo-controlled executables from being invoked.
  if [ -n "${CLIENT_PATH:-}" ]; then
    local p client_dirs pwd_real
    pwd_real="$(pwd -P 2>/dev/null || echo "$PWD")"
    IFS=':' read -ra client_dirs <<< "$CLIENT_PATH"
    for p in "${client_dirs[@]}"; do
      case "$p" in
        /*) ;; # Must be an absolute path
        *) continue ;;
      esac
      case "$p" in
        *node_modules*|"$PWD"|"$PWD"/*|"$pwd_real"|"$pwd_real"/*) continue ;;
      esac
      local p_real
      p_real="$(cd "$p" 2>/dev/null && pwd -P)" || p_real="$p"
      case "$p_real" in
        *node_modules*|"$PWD"|"$PWD"/*|"$pwd_real"|"$pwd_real"/*) continue ;;
      esac
      [ -x "$p/node" ] && [ ! -d "$p/node" ] && echo "$p/node"
    done
  fi

  # 4g. Last resort: prefixes that only pkg_roots knows about.
  node_from_pkg_roots

  # 4h. The Node embedded in the desktop app. Last, because a real node needs
  # no `ELECTRON_RUN_AS_NODE` dance — but on a DMG-only machine it is the only
  # one there is.
  node_from_app_bundle

  return 0
}

# First candidate new enough to run cli.js. Picking merely the first one that
# exists is what makes a machine whose default node is an old LTS fail forever:
# the exec succeeds, cli.js dies on a SyntaxError, and the pair gets healed into
# launcher.env so every later start repeats it — with no error line anywhere.
probe_node() {
  local c m
  while IFS= read -r c; do
    c="${c%$'\r'}"
    [ -n "$c" ] || continue
    m=$(node_major "$c") || continue
    if [ "$m" -ge "$NODE_MIN_MAJOR" ]; then
      echo "$c"
      return 0
    fi
  done <<< "$(node_candidates)"
  return 1
}

# Print every global `node_modules` root worth searching, one per line,
# most-likely-first.
#
# Node and cli.js are resolved INDEPENDENTLY on purpose: any working node can
# run any cli.js. Tying the package lookup to the prefix of the selected node
# (the pre-v0.4.0 behaviour) killed the server whenever the two lived in
# different prefixes — the single largest source of launcher failures.
#
# $1 (optional): the node binary we are about to use; its own prefix is tried
# first, since that is the pair `trace-mcp init` recorded.
pkg_roots() {
  local n fnm_dir root h
  if [ -n "${1:-}" ]; then
    echo "$(dirname "$1")/../lib/node_modules"
  fi

  # Custom prefix from NPM_CONFIG_PREFIX env var if set (overrides .npmrc)
  if [ -n "${NPM_CONFIG_PREFIX:-}" ] && [ -d "$NPM_CONFIG_PREFIX/lib/node_modules" ]; then
    echo "$NPM_CONFIG_PREFIX/lib/node_modules"
  fi

  # Custom prefix from PNPM_HOME env var if set
  if [ -n "${PNPM_HOME:-}" ]; then
    [ -d "$PNPM_HOME/global/5/node_modules" ] && echo "$PNPM_HOME/global/5/node_modules"
    [ -d "$PNPM_HOME/node_modules" ] && echo "$PNPM_HOME/node_modules"
  fi

  # Version-manager prefixes across candidate homes: that is where `npm i -g` lands for nvm /
  # Herd / fnm / Volta users, which is most of them.
  while IFS= read -r h; do
    [ -n "$h" ] || continue
    pkg_roots_from_nvm_tree "$h/.nvm"
    pkg_roots_from_nvm_tree "$h/Library/Application Support/Herd/config/nvm"
    for fnm_dir in \
      "$h/.local/share/fnm/aliases/default" \
      "$h/.fnm/aliases/default" \
      "$h/Library/Application Support/fnm/aliases/default"; do
      [ -d "$fnm_dir/lib/node_modules" ] && echo "$fnm_dir/lib/node_modules"
    done
    # Volta keeps each global package under its own image directory.
    [ -d "$h/.volta/tools/image/packages/trace-mcp/lib/node_modules" ] &&
      echo "$h/.volta/tools/image/packages/trace-mcp/lib/node_modules"

    # pnpm global roots
    for pnpm_dir in \
      "$h/Library/pnpm/global"/*/node_modules \
      "$h/Library/pnpm/node_modules" \
      "$h/.local/share/pnpm/global"/*/node_modules \
      "$h/.local/share/pnpm/node_modules"; do
      [ -d "$pnpm_dir" ] && echo "$pnpm_dir"
    done

    # bun and yarn global roots
    [ -d "$h/.bun/install/global/node_modules" ] && echo "$h/.bun/install/global/node_modules"
    [ -d "$h/.config/yarn/global/node_modules" ] && echo "$h/.config/yarn/global/node_modules"

    # Runtimes that bundle their own node and install us into it. Named here
    # because their prefix is on no standard list and predates the registry
    # above — an install under one of them now records itself too.
    [ -d "$h/.hermes/node/lib/node_modules" ] &&
      echo "$h/.hermes/node/lib/node_modules"

    # ~/.local prefix (npm/node installed into ~/.local)
    [ -d "$h/.local/lib/node_modules" ] && echo "$h/.local/lib/node_modules"

    # pnpm global prefixes across macOS and Linux/XDG
    [ -d "$h/Library/pnpm/global/5/node_modules" ] && echo "$h/Library/pnpm/global/5/node_modules"
    [ -d "$h/.local/share/pnpm/global/5/node_modules" ] && echo "$h/.local/share/pnpm/global/5/node_modules"
    [ -d "$h/.pnpm-global/5/node_modules" ] && echo "$h/.pnpm-global/5/node_modules"

    # Custom prefixes (`npm config set prefix`) from $h/.npmrc (only when NPM_CONFIG_PREFIX is unset)
    if [ -z "${NPM_CONFIG_PREFIX:-}" ] && [ -r "$h/.npmrc" ]; then
      local n_npmrc
      n_npmrc=$(sed -n 's/^[[:space:]]*prefix[[:space:]]*=[[:space:]]*//p' "$h/.npmrc" | tail -1)
      n_npmrc="${n_npmrc%$'\r'}"
      # Strip surrounding quotes and expand a leading ~ — npm accepts both.
      n_npmrc="${n_npmrc%\"}"; n_npmrc="${n_npmrc#\"}"; n_npmrc="${n_npmrc%\'}"; n_npmrc="${n_npmrc#\'}"
      case "$n_npmrc" in '~'/*) n_npmrc="$h/${n_npmrc#\~/}" ;; esac
      [ -n "$n_npmrc" ] && [ -d "$n_npmrc/lib/node_modules" ] && echo "$n_npmrc/lib/node_modules"
    fi
  done <<< "$(candidate_homes)"

  # System prefixes.
  for root in /opt/homebrew/lib/node_modules /usr/local/lib/node_modules; do
    [ -d "$root" ] && echo "$root"
  done

  # Roots recorded by past installs. This is how a prefix we cannot name in
  # advance — a bundled runtime, a corporate `npm config set prefix` — becomes
  # findable, without asking npm at runtime. Values are opaque paths, never
  # evaluated; same trust model as launcher.env.
  # Same `-f` + `${root:-}` guards as the config parser above, for the same
  # reason: a failed first `read` under `set -u` would abort the shim.
  if [ -f "$PKG_ROOTS_FILE" ] && [ -r "$PKG_ROOTS_FILE" ]; then
    while IFS= read -r root || [ -n "${root:-}" ]; do
      root="${root%$'\r'}"
      case "$root" in ''|\#*) continue ;; esac
      [ -d "$root" ] && echo "$root"
    done < "$PKG_ROOTS_FILE"
  fi

  return 0
}

# Normalise a `..`-containing path for cleaner logging and config rewrites.
# Best-effort: leave it as-is when realpath is unavailable.
normalise_path() {
  if command -v realpath >/dev/null 2>&1; then
    realpath "$1" 2>/dev/null || echo "$1"
  else
    echo "$1"
  fi
}

# Find dist/cli.js in any known global root. $1 = roots, newline-separated.
probe_cli() {
  local roots="$1" root cli bak group

  while IFS= read -r root; do
    root="${root%$'\r'}"
    [ -n "$root" ] || continue
    cli="$root/trace-mcp/dist/cli.js"
    if is_usable_script "$cli"; then
      normalise_path "$cli"
      return 0
    fi
  done <<< "$roots"

  # Last resort: an update is swapping the package right this second. Both npm
  # and our own updater rename the live directory aside before unpacking the
  # new one, so a stale-but-working copy is on disk for the length of the
  # window. Serving the previous version beats losing every tool for the
  # rest of the client's session.
  while IFS= read -r root; do
    root="${root%$'\r'}"
    [ -n "$root" ] || continue
    # Two classes, in this order: a complete backup our updater renamed aside,
    # then npm's own staging directory. Never one combined sort — npm rewrites
    # the staging dir throughout the unpack, so its mtime is almost always the
    # newest, and a `dist/cli.js` that exists there may still be mid-write.
    #
    # Within each class, newest by mtime. The suffix is the crashed updater's
    # PID, so glob order says nothing about which copy is more recent, and the
    # old first-match pick could serve a build many versions old for the
    # client's whole session (TRA-881). PATH is pinned above, and a glob that
    # matches nothing yields an empty list rather than a literal.
    for group in \
      "$(ls -td "$root"/trace-mcp.tmcp-bak-* 2>/dev/null)" \
      "$(ls -td "$root"/.trace-mcp-* 2>/dev/null)"; do
      [ -n "$group" ] || continue
      while IFS= read -r bak; do
        bak="${bak%$'\r'}"
        [ -n "$bak" ] || continue
        if is_usable_script "$bak/dist/cli.js"; then
          normalise_path "$bak/dist/cli.js"
          return 0
        fi
      done <<< "$group"
    done
  done <<< "$roots"

  return 1
}

# Persist a freshly probed pair so the next start takes the fast path, and so
# a client that never reaches `trace-mcp init` still stops paying for the probe.
heal_config() {
  local node="$1" cli="$2" tmp old_umask probed_ver kv key val
  # The shim strips exactly one pair of quotes and never expands; a literal
  # quote in a path would corrupt the file, so skip rather than mangle.
  case "$node$cli" in *'"'*) return 0 ;; esac
  # Never pin the config to a swap-window backup: that directory is about to
  # be deleted, so the "fast path" it buys would be a dangling one.
  case "$cli" in
    */pnpm/dlx/*|*/_npx/*|*trace-mcp.tmcp-bak-*|*/.trace-mcp-*) return 0 ;;
  esac
  # Never heal an app bundle over an existing npm-configured launcher.env (TRA-2687).
  # Serving an app bundle when npm is unavailable is an emergency fallback
  # for the current session, not a persistent downgrade of the user's config.
  case "$cli" in
    *.app/*)
      if [ -f "$CONFIG" ] && [ -r "$CONFIG" ]; then
        if grep -q 'TRACE_MCP_CLI=.*node_modules' "$CONFIG" 2>/dev/null; then
          log "heal_config: skipping config rewrite to app bundle $cli because $CONFIG is npm-configured (TRA-2687)"
          return 0
        fi
      fi
      ;;
  esac
  # A config path that is not a regular file — a directory left by a botched
  # restore or a stray `mkdir`, a socket, a device node — cannot be replaced by
  # `mv`: POSIX `mv` moves the tmp INSIDE a directory rather than over it. The
  # heal never lands, so every later start deposits another orphan there, and
  # nothing collects them: sweepOrphanTmpFilesUnderHome only reads the state
  # dirs it knows by name, and this one is not among them (TRA-829). Refuse,
  # and log it as an error — the shim cannot fix this, a human has to.
  if [ -e "$CONFIG" ] && [ ! -f "$CONFIG" ]; then
    log "ERROR: $CONFIG is not a regular file — cannot persist the probed pair; remove it and run: trace-mcp init"
    return 0
  fi
  if [ ! -d "$TRACE_HOME" ]; then
    mkdir -p "$TRACE_HOME" 2>/dev/null || return 0
    chmod 700 "$TRACE_HOME" 2>/dev/null || true
  fi
  # `.tmp.<pid>.<12 hex>` is the shape sweepOrphanTmpFiles collects
  # (src/utils/atomic-write.ts) — its pattern requires the trailing hex. A shim
  # killed between the write and the rename leaks this file, and without the
  # suffix the sweeper would never match it, so it would sit in the state home
  # forever (TRA-797). $RANDOM is 0..32767, so %04x is always four digits.
  tmp="$CONFIG.tmp.$$.$(printf '%04x%04x%04x' "$RANDOM" "$RANDOM" "$RANDOM")"
  # launcher.env is a 0600 file by contract (src/init/launcher.ts). The
  # process umask must not be allowed to widen it during a heal.
  probed_ver=""
  if [ -f "$(dirname "$cli")/../package.json" ]; then
    while IFS= read -r line || [ -n "$line" ]; do
      case "$line" in
        *\"version\"*\"*\"*)
          tmp_ver="${line#*\"version\"}"
          tmp_ver="${tmp_ver#*:}"
          tmp_ver="${tmp_ver#*\"}"
          probed_ver="${tmp_ver%%\"*}"
          break
          ;;
      esac
    done < "$(dirname "$cli")/../package.json" 2>/dev/null || true
  fi
  old_umask=$(umask)
  umask 077
  {
    printf '# Managed by trace-mcp — do not edit by hand.\n'
    printf '# Rewritten by the launcher after a successful probe.\n'
    printf 'TRACE_MCP_NODE="%s"\n' "$node"
    printf 'TRACE_MCP_CLI="%s"\n' "$cli"
    if [ -n "$probed_ver" ]; then
      printf 'TRACE_MCP_VERSION="%s"\n' "$probed_ver"
    fi
    # Preserve the persisted engine selection and Rust/launcher metadata: a
    # self-heal must not silently turn an auto/rust install into ts. Writes
    # canonical TRACE_MCP_* keys only, matching writeLauncherConfig.
    for kv in \
      "TRACE_MCP_ENGINE=$CONFIG_ENGINE" \
      "TRACE_MCP_RUST_CLI=$CONFIG_RUST_CLI" \
      "TRACE_MCP_RUST_VERSION=$CONFIG_RUST_VERSION" \
      "TRACE_MCP_LAUNCHER_VERSION=$CONFIG_LAUNCHER_VERSION"; do
      key="${kv%%=*}"
      val="${kv#*=}"
      case "$val" in
        ''|*'"'*) ;;
        *) printf '%s="%s"\n' "$key" "$val" ;;
      esac
    done
  # `2>/dev/null` comes BEFORE `> "$tmp"` on purpose: redirections are applied
  # left to right, so stderr is already discarded by the time the shell tries
  # to open the tmp. The other order lets a read-only or root-owned state home
  # print "Permission denied" into the MCP client's stderr on every single
  # start — a healthy server that looks broken in the client's log (TRA-797).
  } 2>/dev/null > "$tmp" && mv -f "$tmp" "$CONFIG" 2>/dev/null || rm -f "$tmp" 2>/dev/null
  umask "$old_umask"
  return 0
}

# --- TRA-970: daemon-aware fast path ---
#
# When a trace-mcp daemon is already listening, exec the thin proxy bundle
# (dist/proxy.js, sibling of cli.js) instead of cli.js itself: it skips
# loading Commander, PluginRegistry, better-sqlite3 and tree-sitter into this
# process entirely, rather than loading all of it and only then discovering a
# daemon exists — cli.js pays that cost just by being started, no matter which
# subcommand runs.
#
# `/dev/tcp` only proves *something* is listening on the port, not that it is
# a healthy trace-mcp daemon — deliberately cheap and approximate. proxy.js's
# own StdioSession makes the real call (a proper /health request) and
# transparently falls back to local mode if this guessed wrong (see
# src/proxy-entry.ts and src/daemon/router/session.ts). A false positive here
# costs a little startup latency, never correctness; a false negative just
# skips the optimization for this one run.
daemon_port_open() {
  local port="${TRACE_MCP_DAEMON_PORT:-3741}"
  ( : <"/dev/tcp/127.0.0.1/$port" ) 2>/dev/null
}

# True when argv is a plain `serve` invocation this shim understands well
# enough to route to the thin proxy: no args, `serve`, `serve --preset X`,
# `--preset X`, or `--preset=X`.
# Anything else (serve-http, doctor, add, unrecognised flags, ...) always
# takes the full cli.js path — Commander stays the source of truth for
# everything this heuristic does not explicitly recognise.
is_plain_serve() {
  case $# in
    0) return 0 ;;
    1)
      if [ "$1" = "serve" ]; then
        return 0
      fi
      case "$1" in
        --preset=*) [ "${1#--preset=}" != "" ] ;;
        *) return 1 ;;
      esac
      ;;
    2)
      if [ "$1" = "serve" ]; then
        case "$2" in
          --preset=*) [ "${2#--preset=}" != "" ] ;;
          *) return 1 ;;
        esac
      elif [ "$1" = "--preset" ]; then
        [ -n "$2" ] && [ "${2#-}" = "$2" ]
      else
        return 1
      fi
      ;;
    3) [ "$1" = "serve" ] && [ "$2" = "--preset" ] && [ -n "$3" ] && [ "${3#-}" = "$3" ] ;;
    *) return 1 ;;
  esac
}

# Echoes the script to exec: the thin proxy sibling of $1 when it exists, this
# is a plain `serve` invocation, a daemon is reachable, and the session did not
# opt out via TRACE_MCP_NO_DAEMON=1 — $1 (cli.js) otherwise. Never errors;
# worst case it just echoes $1 back.
resolve_exec_target() {
  local cli="$1" proxy
  shift
  proxy="$(dirname "$cli")/proxy.js"
  if is_usable_script "$proxy" && is_plain_serve "$@" && [ "${TRACE_MCP_NO_DAEMON:-}" != "1" ] && daemon_port_open; then
    echo "$proxy"
  else
    echo "$cli"
  fi
}

# --- Native Rust engine routing (mirrors trace-mcp-launcher) ---
#
# The native trace-mcp-launcher routes server invocations to the Rust engine
# whenever the resolved engine is `rust`, or `auto` with a usable binary. The
# shell/PowerShell shims remain the fallback when no native launcher could be
# installed (unsupported platform, --no-optional, refused foreign file) but
# they used to ignore those engine keys and always exec Node — and
# dist/proxy.js when a daemon was listening. That made the ~94 MB Node proxy
# the process for an install whose launcher.env already said auto/rust. Keep
# the fallback on the same routing contract so dist/proxy.js is reached only
# when the engine actually resolves to TS.

trim_ws() {
  local value="${1:-}"
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  printf '%s' "$value"
}

# Engine precedence (spec §8.1): NO_RUST=1 → ts; env TRACE_MCP_ENGINE /
# TRACE_ENGINE; persisted launcher.env; default rust (`auto` is a
# compatibility alias). Invalid values → ts.
resolve_engine() {
  if [ "$(trim_ws "${TRACE_MCP_NO_RUST:-}")" = "1" ]; then
    printf 'ts'
    return 0
  fi
  local raw="" candidate
  for candidate in "${TRACE_MCP_ENGINE:-}" "${TRACE_ENGINE:-}"; do
    candidate="$(trim_ws "$candidate")"
    if [ -n "$candidate" ]; then
      raw="$candidate"
      break
    fi
  done
  if [ -n "$raw" ]; then
    case "$raw" in
      ts|rust|auto) printf '%s' "$raw" ;;
      *) printf 'ts' ;;
    esac
    return 0
  fi
  raw="$(trim_ws "${CONFIG_ENGINE:-}")"
  # Absent/empty persisted key takes the rust default; a present-but-invalid
  # value (e.g. a hand-edited `TS` or `node`) keeps the safe ts fallback.
  if [ -z "$raw" ]; then
    printf 'rust'
    return 0
  fi
  case "$raw" in
    ts|rust|auto) printf '%s' "$raw" ;;
    *) printf 'ts' ;;
  esac
}

# argv shapes trace-mcp-launcher treats as a server invocation: `serve`,
# `serve-http`, `--preset` forms, or no args. Everything else stays on TS.
is_server_invocation() {
  [ "$#" -eq 0 ] && return 0
  case "$1" in
    serve|serve-http|--preset=*) return 0 ;;
    --preset) [ "$#" -eq 2 ] && return 0 ;;
  esac
  return 1
}

is_usable_binary() {
  [ -n "${1:-}" ] && [ -f "$1" ] && [ -s "$1" ] && [ -x "$1" ]
}

# Resolve the running shim so candidate discovery can never pick the shim
# itself: `bin/trace-mcp` is a symlink to `bin/trace` on legacy layouts, and a
# TRACE_MCP_RUST_* override can point back here. Exec'ing it would re-enter the
# shim for the rest of the session's life. The native launcher excludes
# same_file(launcher_exe, bin) for the same reason.
SHIM_SELF="${REAL_SHIM:-${BASH_SOURCE[0]:-${0:-}}}"

is_usable_rust_bin() {
  local candidate="${1:-}"
  is_usable_binary "$candidate" || return 1
  if [ -n "$SHIM_SELF" ] && [ "$candidate" -ef "$SHIM_SELF" ]; then
    return 1
  fi
  return 0
}

# npm optional-package label(s) for the Rust binary layout. Linux can be
# installed under a libc-specific or the base target label; probing the disk
# avoids asking ldd and is safe on hosts without it.
rust_target_labels() {
  local os arch
  os="$(uname -s 2>/dev/null || true)"
  arch="$(uname -m 2>/dev/null || true)"
  case "$arch" in
    arm64|aarch64) arch="arm64" ;;
    x86_64|amd64) arch="x64" ;;
    *) return 0 ;;
  esac
  case "$os" in
    Darwin) printf 'darwin-%s\n' "$arch" ;;
    Linux)
      printf 'linux-%s-gnu\n' "$arch"
      printf 'linux-%s-musl\n' "$arch"
      printf 'linux-%s\n' "$arch"
      ;;
  esac
}

# First usable Rust CLI binary in launcher.rs candidate order. Prints nothing
# when none exists; never errors.
find_usable_rust_bin() {
  local candidate label root root_parent
  for candidate in \
    "${TRACE_MCP_RUST_BIN:-}" \
    "${TRACE_MCP_RUST_CLI:-}" \
    "${TRACE_RUST_CLI:-}" \
    "${CONFIG_RUST_CLI:-}"; do
    if is_usable_rust_bin "$candidate"; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done

  # Siblings of the installed shim: <home>/bin/trace-mcp next to trace.
  local shim_dir="${SHIM_DIR:-$TRACE_HOME/bin}"
  for candidate in "$shim_dir/trace-mcp" "$TRACE_HOME/bin/trace-mcp"; do
    if is_usable_rust_bin "$candidate"; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done

  # Package / payload layouts rooted at the recorded cli.js and at the state
  # home (matches launcher.rs push_layout): <root>/bin/trace-mcp, the optional
  # package under <root>/node_modules/@trace-mcp/cli-<label>, and its sibling
  # under <root>/../@trace-mcp/.
  local roots=""
  if [ -n "${CLI_PATH:-}" ]; then
    local cli_dir cli_pkg_root
    cli_dir="$(dirname "$CLI_PATH")"
    cli_pkg_root="$(dirname "$cli_dir")"
    if [ "$cli_pkg_root" != "/" ] && [ -n "$cli_pkg_root" ]; then
      roots="$cli_pkg_root"
    fi
  fi
  if [ -n "$TRACE_HOME" ] && [ "$TRACE_HOME" != "/" ]; then
    roots="${roots:+$roots
}$TRACE_HOME"
  fi
  local labels
  labels="$(rust_target_labels)"
  while IFS= read -r root; do
    [ -n "$root" ] || continue
    if is_usable_rust_bin "$root/bin/trace-mcp"; then
      printf '%s\n' "$root/bin/trace-mcp"
      return 0
    fi
    root_parent="$(dirname "$root")"
    for label in $labels; do
      for candidate in \
        "$root/node_modules/@trace-mcp/cli-$label/bin/trace-mcp" \
        "$root_parent/@trace-mcp/cli-$label/bin/trace-mcp"; do
        if is_usable_rust_bin "$candidate"; then
          printf '%s\n' "$candidate"
          return 0
        fi
      done
    done
  done <<ROOTS
$roots
ROOTS
  return 1
}

# Route server invocations to the Rust engine before any Node validation: the
# Rust binary needs no Node at all, and a missing/broken Node must not block a
# working engine.
RESOLVED_ENGINE="$(resolve_engine)"
if is_server_invocation "$@"; then
  if [ "$RESOLVED_ENGINE" = "rust" ] || [ "$RESOLVED_ENGINE" = "auto" ]; then
    RUST_BIN="$(find_usable_rust_bin || true)"
    if [ -n "$RUST_BIN" ]; then
      log "route: engine=$RESOLVED_ENGINE effective=rust rust_bin=$RUST_BIN argc=$# arg0=${1:-<none>}"
      log "exec(rust) bin=$RUST_BIN argc=$# arg0=${1:-<none>}"
      PATH="$CLIENT_PATH"
      # Every file check above passed, but execve can still fail: wrong
      # architecture, a corrupt binary, a missing dynamic loader/interpreter,
      # or a TRACE_MCP_RUST_BIN/CLI override that is merely executable. Under
      # a non-interactive shell a bare `exec` then exits 126/127 and takes the
      # session down even though a working Node pair is configured. `execfail`
      # turns that into a fallthrough: restore the pinned system PATH, log it,
      # and run the Node path below (mirrors the native launcher's WARN +
      # fallback to ts). Unset it afterwards so a failing Node exec keeps its
      # original exit behaviour.
      shopt -s execfail
      exec "$RUST_BIN" "$@"
      RUST_EXEC_STATUS=$?
      shopt -u execfail
      PATH="$PINNED_PATH"
      log "WARN: rust exec failed — falling back to ts bin=$RUST_BIN status=$RUST_EXEC_STATUS argc=$# arg0=${1:-<none>}"
    else
      log "route: engine=$RESOLVED_ENGINE effective=ts rust_bin=- reason=no usable Rust binary — falling back to ts argc=$# arg0=${1:-<none>}"
    fi
  fi
fi

# --- 3. Fast path: config is good → exec directly ---
#
# "Good" means the recorded pair still exists AND the recorded node still runs;
# a config that stopped describing reality heals itself here instead of failing
# forever.
# Only the NODE override exempts a run from the gate. Sharing one flag with
# TRACE_MCP_CLI_OVERRIDE would let a CLI-only debugging override carry the
# configured node past the check — the exact failure this gate exists to stop.
if [ "$USING_NODE_OVERRIDE" = 0 ] && [ -n "$NODE_PATH" ] && [ -x "$NODE_PATH" ]; then
  if ! node_runtime_shim_ok "$NODE_PATH"; then
    log "ERROR: config node=$NODE_PATH is an app runtime shim whose target is gone (app updated, moved or removed) — reprobing"
    NODE_PATH=""
  fi
fi

# An app runtime (Electron with Hardened Runtime / ABI 145) can only run the
# server bundled inside the app. Exec-ing an external npm package fails with
# ERR_DLOPEN_FAILED (macOS Team ID mismatch) and NODE_MODULE_VERSION mismatch.
if [ "$USING_OVERRIDE" = 0 ] && is_app_runtime "$NODE_PATH" && [ -n "$CLI_PATH" ]; then
  case "$CLI_PATH" in
    *.app/Contents/Resources/server/dist/cli.js) ;;
    *)
      log "ERROR: app runtime node=$NODE_PATH cannot load external package cli=$CLI_PATH (Team ID / ABI mismatch) — reprobing"
      CLI_PATH=""
      ;;
  esac
fi

# The version gate is also the liveness gate, and it runs on EVERY start.
#
# It used to be skipped whenever launcher.env carried a cached
# TRACE_MCP_NODE_MAJOR, on the theory that a node's major never changes. True —
# but the question the fast path actually needs answered is not "which major is
# this" but "does this binary still run at all", and `[ -x ]` cannot answer it.
# A node broken in place — a Homebrew dylib bump, an arch mismatch after a
# machine migration, a code signature macOS stopped honouring — is still +x, so
# the shim exec'd it, the exec succeeded from its own side, and nothing was
# logged and nothing healed. The client lost all ~170 tools for the session and
# every later start repeated it, with a working node and cli.js on the same disk
# (TRA-1040, reproduced). TRA-965 closed one instance of this — a `node-runtime`
# shim with a dead target — by name; this closes the class.
#
# The cost is one `node -v` per client start (~12 ms measured), which is the
# price of the pair being real rather than merely recorded, on a path that is
# about to load a whole Node process anyway. TRACE_MCP_NODE_MAJOR is no longer
# read or written; older configs still carrying it are simply ignored.
if [ "$USING_NODE_OVERRIDE" = 0 ] && [ -n "$NODE_PATH" ] && [ -x "$NODE_PATH" ]; then
  VERIFIED_MAJOR=$(node_major "$NODE_PATH") || VERIFIED_MAJOR=0
  if [ "$VERIFIED_MAJOR" -lt "$NODE_MIN_MAJOR" ]; then
    if [ "$VERIFIED_MAJOR" = 0 ]; then
      log "ERROR: config node=$NODE_PATH exists but cannot run (broken install, moved runtime or arch mismatch) — reprobing"
    else
      log "config node=$NODE_PATH is node $VERIFIED_MAJOR, need >= $NODE_MIN_MAJOR — reprobing"
    fi
    NODE_PATH=""
  fi
fi

# Older postinstall versions could pin a disposable pnpm dlx or npx extract
# into launcher.env. Its file may still exist today, so the normal fast path
# would keep using it until a cache cleanup kills a future client start.
# Prefer a durable global install when one is available, while retaining the
# working cache as an emergency fallback when there is no replacement yet.
if [ "$USING_OVERRIDE" = 0 ] && [ -n "$NODE_PATH" ] && [ -n "$CLI_PATH" ]; then
  case "$CLI_PATH" in
    */pnpm/dlx/*|*/_npx/*)
      DURABLE_CLI=$(probe_cli "$(pkg_roots "$NODE_PATH")") || DURABLE_CLI=""
      case "$DURABLE_CLI" in
        ""|*/pnpm/dlx/*|*/_npx/*|*trace-mcp.tmcp-bak-*|*/.trace-mcp-*) ;;
        *)
          log "replacing disposable cached cli=$CLI_PATH with durable cli=$DURABLE_CLI"
          CLI_PATH="$DURABLE_CLI"
          heal_config "$NODE_PATH" "$CLI_PATH"
          CONFIG_VERSION=""
          ;;
      esac
      ;;
  esac
fi

if [ -n "$NODE_PATH" ] && [ -x "$NODE_PATH" ] && [ -n "$CLI_PATH" ] && is_usable_script "$CLI_PATH"; then
  # Pure-bash version divergence check between launcher.env and actual CLI package (TRA-2903)
  if [ -n "${CONFIG_VERSION:-}" ] && [ -f "$(dirname "$CLI_PATH")/../package.json" ]; then
    pkg_ver=""
    while IFS= read -r line || [ -n "$line" ]; do
      case "$line" in
        *\"version\"*\"*\"*)
          tmp_ver="${line#*\"version\"}"
          tmp_ver="${tmp_ver#*:}"
          tmp_ver="${tmp_ver#*\"}"
          pkg_ver="${tmp_ver%%\"*}"
          break
          ;;
      esac
    done < "$(dirname "$CLI_PATH")/../package.json" 2>/dev/null || true
    if [ -n "$pkg_ver" ] && [ "$pkg_ver" != "$CONFIG_VERSION" ]; then
      log "WARN: version divergence: config TRACE_MCP_VERSION=$CONFIG_VERSION but $CLI_PATH has version $pkg_ver"
      # The package may have changed in place after postinstall last wrote
      # launcher.env. Repair the metadata now so every later client start does
      # not repeat the stale-version warning. Debug overrides stay ephemeral.
      if [ "$USING_OVERRIDE" = 0 ]; then
        heal_config "$NODE_PATH" "$CLI_PATH"
      fi
    fi
  fi

  EXEC_TARGET=$(resolve_exec_target "$CLI_PATH" "$@")
  log "exec(config) node=$NODE_PATH cli=$CLI_PATH target=$EXEC_TARGET argc=$#"
  PATH="$CLIENT_PATH"
  is_app_runtime "$NODE_PATH" && export ELECTRON_RUN_AS_NODE=1
  exec "$NODE_PATH" "$EXEC_TARGET" "$@"
fi

# --- 5. Resolve whatever the config could not ---
HEALED=0

if [ -z "$NODE_PATH" ] || [ ! -x "$NODE_PATH" ]; then
  if ! NODE_PATH=$(probe_node); then
    if [ -n "$(node_candidates)" ]; then
      die "no Node.js >= $NODE_MIN_MAJOR found — trace-mcp needs it; upgrade Node or set TRACE_MCP_NODE_OVERRIDE"
    fi
    die "node binary not found — install Node.js (brew install node / nvm / volta) or set TRACE_MCP_NODE_OVERRIDE"
  fi
  log "probe: node=$NODE_PATH"
  HEALED=1
fi

# The configured cli.js may still exist even though its node disappeared.
# If probing replaced that node with the app runtime, the old npm cli.js is
# incompatible with Electron's native-module ABI and signing identity. The
# fast-path pairing check ran before the probe, so repeat it for this new pair.
if [ "$USING_OVERRIDE" = 0 ] && is_app_runtime "$NODE_PATH" && [ -n "$CLI_PATH" ]; then
  case "$CLI_PATH" in
    *.app/Contents/Resources/server/dist/cli.js) ;;
    *)
      log "ERROR: probed app runtime node=$NODE_PATH cannot load external package cli=$CLI_PATH — reprobing"
      CLI_PATH=""
      ;;
  esac
fi

if [ -z "$CLI_PATH" ] || ! is_usable_script "$CLI_PATH"; then
  if is_app_runtime "$NODE_PATH"; then
    CLI_PATH=$(cli_from_app_bundle) || CLI_PATH=""
    if [ -n "$CLI_PATH" ]; then
      log "probe: cli=$CLI_PATH"
      HEALED=1
    else
      # An app runtime cannot run external npm packages (Team ID / ABI mismatch).
      # If the app bundle has no cli.js, drop the app runtime and reprobe a real node.
      log "app runtime node=$NODE_PATH has no bundled cli.js — reprobing for a real node"
      NODE_PATH=""
      if ! NODE_PATH=$(probe_node); then
        if [ -n "$(node_candidates)" ]; then
          die "no Node.js >= $NODE_MIN_MAJOR found — trace-mcp needs it; upgrade Node or set TRACE_MCP_NODE_OVERRIDE"
        fi
        die "node binary not found — install Node.js (brew install node / nvm / volta) or set TRACE_MCP_NODE_OVERRIDE"
      fi
      log "probe: node=$NODE_PATH"
      HEALED=1
    fi
  fi
  if [ -z "$CLI_PATH" ] || ! is_usable_script "$CLI_PATH"; then
    # During an update, keep serving the configured installation's complete
    # backup before considering a different Node prefix. Otherwise another
    # global install can silently downgrade this client and heal that older
    # path into launcher.env for all later sessions.
    case "$CLI_PATH" in
      */trace-mcp/dist/cli.js)
        PREFERRED_ROOT="${CLI_PATH%/trace-mcp/dist/cli.js}"
        PREFERRED_CLI=$(probe_cli "$PREFERRED_ROOT") || PREFERRED_CLI=""
        [ -z "$PREFERRED_CLI" ] || CLI_PATH="$PREFERRED_CLI"
        ;;
    esac
    if [ -z "$CLI_PATH" ] || ! is_usable_script "$CLI_PATH"; then
      ROOTS=$(pkg_roots "$NODE_PATH")
      CLI_PATH=$(probe_cli "$ROOTS") || {
        # An update (npm install -g or self-update) may be swapping the package
        # directory right this second. Wait briefly and retry before declaring
        # a fatal error — MCP clients tolerate a 1-2s start delay but exit 127
        # kills the session permanently.
        retry=0
        while [ "$retry" -lt 10 ]; do
          sleep 0.3 2>/dev/null || sleep 1 2>/dev/null || true
          retry=$((retry + 1))
          CLI_PATH=$(probe_cli "$ROOTS") && break
        done
      }
    fi
    # No npm prefix holds us: check for an app bundle (app-only install, TRA-996).
    # This must run AFTER npm roots retry: during a package update, an installed
    # app bundle must never preempt an in-flight npm directory swap (TRA-2687).
    if [ -z "$CLI_PATH" ] || ! is_usable_script "$CLI_PATH"; then
      CLI_PATH=$(cli_from_app_bundle) || CLI_PATH=""
    fi
    [ -n "$CLI_PATH" ] || die "trace-mcp package not found in any known npm prefix — run: npm i -g trace-mcp && trace-mcp init"
    log "probe: cli=$CLI_PATH"
    HEALED=1
  fi
fi

# Overrides are a debugging escape hatch; never bake them into the config.
if [ "$HEALED" = 1 ] && [ "$USING_OVERRIDE" = 0 ]; then
  heal_config "$NODE_PATH" "$CLI_PATH"
fi

EXEC_TARGET=$(resolve_exec_target "$CLI_PATH" "$@")
log "exec(probe) node=$NODE_PATH cli=$CLI_PATH target=$EXEC_TARGET argc=$#"
PATH="$CLIENT_PATH"
# Set only for the app's own binary, never globally: the server spawns git and
# LSP children, and an inherited ELECTRON_RUN_AS_NODE would follow them.
is_app_runtime "$NODE_PATH" && export ELECTRON_RUN_AS_NODE=1
exec "$NODE_PATH" "$EXEC_TARGET" "$@"
