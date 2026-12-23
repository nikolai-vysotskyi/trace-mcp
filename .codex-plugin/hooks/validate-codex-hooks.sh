#!/usr/bin/env bash
# Offline schema/contract validator for the trace-mcp Codex plugin.
#
# Runs without a model, network, or Codex account and writes only inside a
# temporary directory. Exercises:
#   1. JSON validity + manifest wiring (plugin.json, .mcp.json, hooks.json)
#   2. Hook commands stay inside ${PLUGIN_ROOT}/hooks/ and reference real files
#   3. Codex event names + skill frontmatter
#   4. Synthetic Codex PreToolUse (deny + unavailable fallback), SessionStart,
#      UserPromptSubmit and SessionEnd hook executions against the JSON schema
#      fields Codex 0.179.0 documents.
#
# Usage: bash .codex-plugin/hooks/validate-codex-hooks.sh
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PLUGIN_ROOT="$(cd "$HERE/.." && pwd)"
HOOKS="$PLUGIN_ROOT/hooks"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/trace-mcp-codex-validate.XXXXXX")"
TMP="$(cd "$TMP" && pwd -P)"
trap 'rm -rf "$TMP"' EXIT

PASS=0
FAIL=0
ok()  { printf 'ok   - %s\n' "$1"; PASS=$((PASS + 1)); }
bad() { printf 'FAIL - %s\n' "$1" >&2; FAIL=$((FAIL + 1)); }

need() {
  if command -v "$1" >/dev/null 2>&1; then ok "dependency available: $1"; else bad "missing dependency: $1"; fi
}
need bash
need jq
need python3

# ─── 1. Shell syntax ──────────────────────────────────────────────
for script in "$HOOKS"/*.sh; do
  name="$(basename "$script")"
  if bash -n "$script" 2>/dev/null; then ok "bash -n $name"; else bad "bash -n $name"; fi
done

# ─── 2. JSON/manifest/schema checks ───────────────────────────────
if python3 - "$PLUGIN_ROOT" <<'PY'
import json, pathlib, re, sys

root = pathlib.Path(sys.argv[1])
hooks_dir = root / "hooks"
errors = []
checks = []

def check(cond, msg):
    if cond:
        checks.append(msg)
    else:
        errors.append(msg)

def load(rel):
    p = root / rel
    try:
        return json.loads(p.read_text())
    except Exception as e:
        errors.append(f"{rel}: invalid JSON ({e})")
        return None

plugin = load("plugin.json")
mcp = load(".mcp.json")
hooks_json = load("hooks/hooks.json")

if isinstance(plugin, dict):
    check(isinstance(plugin.get("name"), str) and plugin["name"] == "trace-mcp", "plugin.json name is trace-mcp")
    check(plugin.get("mcpServers") == "./.mcp.json", "plugin.json mcpServers points at ./.mcp.json")
    check(plugin.get("hooks") == "./hooks/hooks.json", "plugin.json hooks points at ./hooks/hooks.json")
    check(plugin.get("skills") == "./skills/", "plugin.json skills points at ./skills/")
else:
    errors.append("plugin.json is not an object")

if isinstance(mcp, dict):
    # Both the flat legacy shape and {"mcpServers": {...}} are accepted by Codex;
    # this plugin keeps the lean flat shape asserted by tests/plugin/manifest-sync.test.ts.
    servers = mcp.get("mcpServers", mcp)
    check(isinstance(servers, dict) and list(servers.keys()) == ["trace"],
          ".mcp.json declares exactly the trace server (lean)")
    entry = servers.get("trace") if isinstance(servers, dict) else None
    check(isinstance(entry, dict) and entry.get("command") == "trace-mcp" and
          set(entry.keys()) == {"command"},
          ".mcp.json trace entry is lean: {command: trace-mcp} only")
else:
    errors.append(".mcp.json is not an object")

SUPPORTED_EVENTS = {
    "PreToolUse", "PermissionRequest", "PostToolUse", "PreCompact", "PostCompact",
    "SessionStart", "SessionEnd", "SubagentStart", "SubagentStop", "Stop",
    "Interrupt", "PreModelRequest", "PostModelRequest", "UserPromptSubmit",
}
if isinstance(hooks_json, dict) and isinstance(hooks_json.get("hooks"), dict):
    events = hooks_json["hooks"]
    check(bool(events), "hooks.json declares hook events")
    for event, groups in events.items():
        check(event in SUPPORTED_EVENTS, f"hooks.json event supported by Codex: {event}")
        check(isinstance(groups, list) and bool(groups), f"hooks.json {event} has matcher groups")
        for gi, group in enumerate(groups if isinstance(groups, list) else []):
            handlers = group.get("hooks") if isinstance(group, dict) else None
            check(isinstance(handlers, list) and bool(handlers), f"hooks.json {event}[{gi}] has handlers")
            for hi, handler in enumerate(handlers if isinstance(handlers, list) else []):
                where = f"{event}[{gi}].hooks[{hi}]"
                if not isinstance(handler, dict):
                    errors.append(f"{where} is not an object"); continue
                check(handler.get("type") == "command", f"{where} type=command")
                cmd = handler.get("command", "")
                m = re.search(r'\$\{PLUGIN_ROOT\}/([^"\s]+)', cmd if isinstance(cmd, str) else "")
                check(bool(m), f"{where} command uses ${{PLUGIN_ROOT}}/...")
                if m:
                    rel = m.group(1)
                    check(".." not in pathlib.PurePosixPath(rel).parts,
                          f"{where} command stays inside plugin root (no ..): {rel}")
                    target = hooks_dir / pathlib.PurePosixPath(rel)
                    try:
                        resolved = (root / rel).resolve()
                        check(resolved.is_file() and str(resolved).startswith(str(root.resolve()) + "/"),
                              f"{where} script exists inside plugin root: {rel}")
                    except Exception as e:
                        errors.append(f"{where} script resolution failed: {e}")
    pre = events.get("PreToolUse", [])
    matchers = [g.get("matcher") for g in pre if isinstance(g, dict)]
    check("Bash" in matchers, "PreToolUse matcher includes Codex canonical shell name Bash")
else:
    errors.append("hooks/hooks.json is missing a hooks object")

skills_dir = root / "skills"
skill_dirs = sorted(p for p in skills_dir.iterdir() if p.is_dir()) if skills_dir.is_dir() else []
check(len(skill_dirs) == 4, f"skills/ ships 4 skills (found {len(skill_dirs)})")
for d in skill_dirs:
    md = d / "SKILL.md"
    if not md.is_file():
        errors.append(f"{d.name}: missing SKILL.md"); continue
    text = md.read_text(errors="replace")
    fm = re.match(r"---\n(.*?)\n---\n", text, re.S)
    check(bool(fm), f"{d.name}: SKILL.md has YAML frontmatter")
    if fm:
        body = fm.group(1)
        check("name:" in body and "description:" in body, f"{d.name}: frontmatter has name and description")

agents = root / "AGENTS.md"
check(agents.is_file() and "trace-mcp" in agents.read_text(errors="replace"),
      "AGENTS.md guidance block exists (optional pasted instructions)")

for c in checks:
    print("ok   - " + c)
for e in errors:
    print("FAIL - " + e, file=sys.stderr)
sys.exit(1 if errors else 0)
PY
then ok "manifest/schema assertions"; else bad "manifest/schema assertions"; fi

# ─── 3. Hook execution contracts ──────────────────────────────────
hash_of() { printf '%s' "$1" | shasum -a 256 | cut -c1-12; }

# Isolated project + state; never touch the user's ~/.trace or ~/.trace-mcp.
PROJECT="$TMP/project"
STATE="$TMP/state"
TMPHOME="$TMP/tmp"
HOMEDIR="$TMP/home"
BIN="$TMP/bin"
mkdir -p "$PROJECT/src" "$STATE/status" "$TMPHOME" "$HOMEDIR" "$BIN"
printf 'export const x = 1\n' > "$PROJECT/src/app.ts"
printf '{"id":1,"type":"decision","title":"Use trace tools","content":"Route code lookup through trace-mcp"}\n' > "$TMP/news.json"

# Stub CLI so UserPromptSubmit hooks do not touch the real trace-mcp index.
cat > "$BIN/trace-mcp" <<EOF
#!/usr/bin/env bash
echo '[{"id":1,"type":"decision","title":"Use trace tools","content":"Route code lookup through trace-mcp"}]'
EOF
chmod +x "$BIN/trace-mcp"

run_hook() {
  local script="$1" input="$2" project="$3"
  shift 3
  ( cd "$project" && env -i \
      PATH="$BIN:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin" \
      HOME="$HOMEDIR" TMPDIR="$TMPHOME" TRACE_MCP_DATA_DIR="$STATE" \
      "$@" bash "$HOOKS/$script" <<<"$input" )
}

assert_json() {
  local label="$1" json="$2" pycheck="$3"
  if printf '%s' "$json" | python3 -c "import json,sys; d=json.load(sys.stdin); assert $pycheck, d" 2>/dev/null; then
    ok "$label"
  else
    bad "$label (got: ${json:0:300})"
  fi
}

# 3a. SessionStart guidance (static, no CLI needed)
SS_OUT="$(run_hook trace-mcp-session-start.sh '{"session_id":"s1","hook_event_name":"SessionStart","cwd":"/tmp","source":"startup"}' "$PROJECT")"
assert_json "SessionStart emits valid additionalContext JSON" "$SS_OUT" \
  "d['hookSpecificOutput']['hookEventName']=='SessionStart' and 'minimal' in d['hookSpecificOutput']['additionalContext'] and 'apply_patch' in d['hookSpecificOutput']['additionalContext'] and 'get_outline' in d['hookSpecificOutput']['additionalContext']"

# 3b. UserPromptSubmit decision memory + guard nav-force signal
UPS_OUT="$(run_hook trace-mcp-user-prompt-submit.sh '{"session_id":"s1","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"which tests cover src/app.ts"}' "$PROJECT")"
assert_json "UserPromptSubmit emits decision memory additionalContext" "$UPS_OUT" \
  "d['hookSpecificOutput']['hookEventName']=='UserPromptSubmit' and '[trace-mcp memory]' in d['hookSpecificOutput']['additionalContext']"
if [[ -f "$TMPHOME/trace-mcp-reads-s1/.nav-force" ]]; then
  ok "UserPromptSubmit sets relationship-question nav-force flag"
else
  bad "UserPromptSubmit sets relationship-question nav-force flag"
fi

# 3c. PreToolUse deny when trace-mcp is alive + consults expected
HASH="$(hash_of "$PROJECT")"
touch "$STATE/status/trace-mcp-alive-$HASH"
printf '{"mcp_sessions_active":1,"tool_calls_total":0,"transport":"stdio"}\n' \
  > "$STATE/status/trace-mcp-status-$HASH.json"
GUARD_DENY="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s2","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_1","tool_input":{"command":"cat src/app.ts"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1 TRACE_MCP_GUARD_WORKTREE_TTL=5)"
assert_json "PreToolUse Bash guard emits Codex deny + additionalContext JSON" "$GUARD_DENY" \
  "d['hookSpecificOutput']['hookEventName']=='PreToolUse' and d['hookSpecificOutput']['permissionDecision']=='deny' and bool(d['hookSpecificOutput'].get('permissionDecisionReason')) and bool(d['hookSpecificOutput'].get('additionalContext'))"

# 3d. PreToolUse fallback when heartbeat is absent: allow with context, never block
rm -f "$STATE/status/trace-mcp-alive-$HASH" "$STATE/status/trace-mcp-status-$HASH.json"
GUARD_FALLBACK="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s3","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_2","tool_input":{"command":"cat src/app.ts"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "PreToolUse fallback allows with context when server is unavailable" "$GUARD_FALLBACK" \
  "d['hookSpecificOutput']['hookEventName']=='PreToolUse' and 'permissionDecision' not in d['hookSpecificOutput'] and bool(d['hookSpecificOutput'].get('additionalContext'))"

# 3e. SessionEnd cleanup of per-session state dir
mkdir -p "$TMPHOME/trace-mcp-reads-s4"
printf 'x' > "$TMPHOME/trace-mcp-reads-s4/.nav-streak"
run_hook trace-mcp-session-end.sh '{"session_id":"s4","hook_event_name":"SessionEnd","cwd":"'"$PROJECT"'"}' "$PROJECT" >/dev/null
if [[ ! -d "$TMPHOME/trace-mcp-reads-s4" ]]; then
  ok "SessionEnd removes per-session guard state"
else
  bad "SessionEnd removes per-session guard state"
fi

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
if (( FAIL > 0 )); then exit 1; fi
exit 0
