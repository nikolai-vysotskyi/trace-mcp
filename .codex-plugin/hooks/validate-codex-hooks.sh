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
ok()   { printf 'ok   - %s\n' "$1"; PASS=$((PASS + 1)); }
bad()  { printf 'FAIL - %s\n' "$1" >&2; FAIL=$((FAIL + 1)); }
skip() { printf 'skip - %s\n' "$1"; }

need() {
  if command -v "$1" >/dev/null 2>&1; then ok "dependency available: $1"; else bad "missing dependency: $1"; fi
}
need bash
need python3
# Use the runner's jq even when it is installed outside the Unix system paths.
JQ_PATH="$(type -P jq)"
if [[ -n "$JQ_PATH" ]]; then
  JQ_DIR="$(cd "$(dirname "$JQ_PATH")" && pwd -P)"
  ok "dependency available: jq"
elif [[ "${CI:-}" == "true" ]]; then
  bad "missing dependency: jq (required for hook execution contracts in CI)"
fi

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
                        check(resolved.is_file() and root.resolve() in resolved.parents,
                              f"{where} script exists inside plugin root: {rel}")
                    except Exception as e:
                        errors.append(f"{where} script resolution failed: {e}")
    pre = events.get("PreToolUse", [])
    matchers = [g.get("matcher") for g in pre if isinstance(g, dict)]
    # A catch-all group (no matcher key) fires for every tool, including
    # Codex's canonical shell name Bash; an explicit Bash matcher also passes.
    check(
        any(m is None for m in matchers) or "Bash" in matchers,
        "PreToolUse matcher covers Codex canonical shell name Bash",
    )
    check(
        any(m is None for m in matchers),
        "PreToolUse has a catch-all group so apply_patch and mcp__trace__* reach the guard",
    )
    post = events.get("PostToolUse", [])
    check(bool(post) and any(isinstance(g, dict) and g.get("matcher") is None for g in post),
          "PostToolUse has a catch-all group for pack/verify state tracking")
else:
    errors.append("hooks/hooks.json is missing a hooks object")

rules = root / "rules" / "trace-mcp.rules"
if rules.is_file():
    rtext = rules.read_text(errors="replace")
    for cmd in ("cat", "head", "tail", "sed", "grep", "find"):
        check(f'["{cmd}"]' in rtext or (cmd == "grep" and '"grep"' in rtext),
              f"rules/trace-mcp.rules forbids {cmd}")
    check('decision="forbidden"' in rtext, "rules declare decision=forbidden")
else:
    errors.append("rules/trace-mcp.rules is missing")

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
if [[ -z "$JQ_PATH" ]]; then
  skip "hook execution contracts (jq not installed; hooks exit/skip without it)"
else
hash_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s' "$1" | sha256sum | cut -c1-12
  else
    printf '%s' "$1" | shasum -a 256 | cut -c1-12
  fi
}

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
  # Model a live daemon heartbeat between calls, even on a slow CI runner.
  # The server-unavailable fixture deletes the sentinel before calling the hook.
  local heartbeat="$STATE/status/trace-mcp-alive-${HASH:-}"
  if [[ -f "$heartbeat" ]]; then touch "$heartbeat"; fi
  ( cd "$project" && env -i \
      PATH="$BIN:$JQ_DIR:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin" \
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

# Arm a fresh prompt + delivered structured pack for a session (shared by the
# bounded-recovery checks below).
arm_pack() {
  local sid="$1" pack_id="$2"
  run_hook trace-mcp-user-prompt-submit.sh \
    '{"session_id":"'"$sid"'","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"fix the off-by-one bug in src/app.ts"}' \
    "$PROJECT" >/dev/null
  run_hook trace-mcp-post-tool.sh \
    '{"session_id":"'"$sid"'","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":{"packId":"'"$pack_id"'","task":"fix src/app.ts","mode":"edit","files":[]}}' \
    "$PROJECT"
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

# 3c2. Codex native apply_patch: source files denied, non-code allowed, guard state never writable
PATCH_SRC='{"session_id":"s2","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"apply_patch","tool_use_id":"call_p1","tool_input":{"command":"*** Begin Patch\n*** Update File: src/app.ts\n@@\n-export const x = 1\n+export const x = 2\n*** End Patch"}}'
AP_DENY="$(run_hook trace-mcp-guard.sh "$PATCH_SRC" "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "apply_patch on a source file is denied and routed to verify_patch" "$AP_DENY" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'verify_patch' in d['hookSpecificOutput']['additionalContext'] and 'get_task_context' in d['hookSpecificOutput']['additionalContext']"
PATCH_MD='{"session_id":"s2","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"apply_patch","tool_use_id":"call_p2","tool_input":{"command":"*** Begin Patch\n*** Update File: README.md\n@@\n-# readme\n+# readme2\n*** End Patch"}}'
AP_ALLOW="$(run_hook trace-mcp-guard.sh "$PATCH_MD" "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ -z "$AP_ALLOW" ]]; then
  ok "apply_patch on a non-code file (.md) is allowed silently"
else
  bad "apply_patch on a non-code file (.md) should be allowed silently (got: ${AP_ALLOW:0:200})"
fi
PATCH_STATE='{"session_id":"s2","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"apply_patch","tool_use_id":"call_p3","tool_input":{"command":"*** Begin Patch\n*** Update File: .trace-mcp/guard-mode\n@@\n-strict\n+coach\n*** End Patch"}}'
AP_STATE="$(run_hook trace-mcp-guard.sh "$PATCH_STATE" "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "apply_patch on .trace-mcp guard state is denied" "$AP_STATE" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'guard state' in d['hookSpecificOutput']['permissionDecisionReason']"
BASH_STATE="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s2","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_p4","tool_input":{"command":"echo coach > .trace-mcp/guard-mode"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "shell write to .trace-mcp guard state is denied" "$BASH_STATE" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'guard state' in d['hookSpecificOutput']['permissionDecisionReason']"

# 3c3. Edit intent → 4000-token pack budget, mode forced to pack, verify_patch apply_on_pass defaulted
run_hook trace-mcp-user-prompt-submit.sh \
  '{"session_id":"s5","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"fix the off-by-one bug in src/app.ts"}' \
  "$PROJECT" >/dev/null
if [[ -f "$TMPHOME/trace-mcp-reads-s5/.edit-intent" && "$(cat "$TMPHOME/trace-mcp-reads-s5/.pack-budget" 2>/dev/null)" == "4000" ]]; then
  ok "UserPromptSubmit records edit intent and 4000-token pack budget"
else
  bad "UserPromptSubmit records edit intent and 4000-token pack budget"
fi
GTC_OUT="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_5","tool_input":{"task":"fix the off-by-one bug in src/app.ts","max_tokens":16000}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "get_task_context is rewritten to mode=pack + token_budget=4000 via updatedInput" "$GTC_OUT" \
  "d['hookSpecificOutput']['permissionDecision']=='allow' and d['hookSpecificOutput']['updatedInput']['mode']=='pack' and d['hookSpecificOutput']['updatedInput']['token_budget']==4000 and 'max_tokens' not in d['hookSpecificOutput']['updatedInput']"
BATCH_OUT="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__batch","tool_use_id":"call_6","tool_input":{"calls":[{"tool":"get_task_context","args":{"task":"fix it"}},{"tool":"verify_patch","args":{"pack_id":"abcdef1234567890","patch":{}}}]}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "batch rewrites nested get_task_context and verify_patch args" "$BATCH_OUT" \
  "d['hookSpecificOutput']['updatedInput']['calls'][0]['args']['token_budget']==4000 and d['hookSpecificOutput']['updatedInput']['calls'][0]['args']['mode']=='pack' and d['hookSpecificOutput']['updatedInput']['calls'][0]['args']['output_format']=='json' and d['hookSpecificOutput']['updatedInput']['calls'][1]['args']['apply_on_pass'] is True"
CONTEXT_OUT="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_7","tool_input":{"task":"x","mode":"context","token_budget":2000}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ -z "$CONTEXT_OUT" ]]; then
  ok "explicit mode=context get_task_context is left untouched"
else
  bad "explicit mode=context get_task_context should be untouched (got: ${CONTEXT_OUT:0:200})"
fi
MD_FMT_OUT="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_7b","tool_input":{"task":"fix it","output_format":"markdown"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "get_task_context output_format=markdown is rewritten to json (packId must reach the agent)" "$MD_FMT_OUT" \
  "d['hookSpecificOutput']['permissionDecision']=='allow' and d['hookSpecificOutput']['updatedInput']['mode']=='pack' and d['hookSpecificOutput']['updatedInput']['output_format']=='json'"

# 3c4. PostToolUse pack delivery → post-pack stop gate; verify_patch applied → stop latch
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s5","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":{"packId":"abcdef1234567890","task":"fix it","mode":"edit","files":[],"patchContract":{"files":"...","edits":"..."},"allowedPaths":["src/app.ts"]}}' \
  "$PROJECT"
if [[ -f "$TMPHOME/trace-mcp-reads-s5/.pack-done" && ! -f "$TMPHOME/trace-mcp-reads-s5/.pack-kind" ]]; then
  ok "PostToolUse records a delivered pack (packId-bearing payload; no pack-kind classification)"
else
  bad "PostToolUse records a delivered pack (packId-bearing payload; no pack-kind classification)"
fi
POST_PACK_BASH="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_8","tool_input":{"command":"git status"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack stop denies Bash with the unified answer/verify_patch note" "$POST_PACK_BASH" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'Pack delivered.' in d['hookSpecificOutput']['permissionDecisionReason'] and 'answer now from the pack' in d['hookSpecificOutput']['permissionDecisionReason'] and 'call ONE verify_patch' in d['hookSpecificOutput']['permissionDecisionReason']"
VP_OUT="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_use_id":"call_9","tool_input":{"pack_id":"abcdef1234567890","patch":{"files":{}}}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack stop allows verify_patch and defaults apply_on_pass=true" "$VP_OUT" \
  "d['hookSpecificOutput']['permissionDecision']=='allow' and d['hookSpecificOutput']['updatedInput']['apply_on_pass'] is True"
MIXED_BATCH="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__batch","tool_use_id":"call_10","tool_input":{"calls":[{"tool":"verify_patch","args":{"pack_id":"x","patch":{}}},{"tool":"search","args":{"query":"x"}}]}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack stop denies a batch that mixes verify_patch with other tools" "$MIXED_BATCH" \
  "d['hookSpecificOutput']['permissionDecision']=='deny'"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s5","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_input":{},"tool_response":{"ok":true,"applied":true,"next":"done"}}' \
  "$PROJECT"
LATCH_OUT="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__search","tool_use_id":"call_11","tool_input":{"query":"x"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-apply latch denies further trace calls" "$LATCH_OUT" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'already applied' in d['hookSpecificOutput']['permissionDecisionReason']"
# A new prompt resets the latch and recomputes the budget (question → 8000).
run_hook trace-mcp-user-prompt-submit.sh \
  '{"session_id":"s5","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"how does src/app.ts work?"}' \
  "$PROJECT" >/dev/null
if [[ ! -f "$TMPHOME/trace-mcp-reads-s5/.pack-done" && ! -f "$TMPHOME/trace-mcp-reads-s5/.verify-applied" \
      && ! -f "$TMPHOME/trace-mcp-reads-s5/.pack-kind" \
      && ! -f "$TMPHOME/trace-mcp-reads-s5/.pack-recovery" \
      && "$(cat "$TMPHOME/trace-mcp-reads-s5/.pack-budget" 2>/dev/null)" == "8000" ]]; then
  ok "new prompt clears pack/verify latches and restores the 8000 budget"
else
  bad "new prompt clears pack/verify latches and restores the 8000 budget"
fi
QUESTION_PACK="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_12","tool_input":{"task":"how does app.ts work"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "question prompt uses the 8000-token pack budget" "$QUESTION_PACK" \
  "d['hookSpecificOutput']['updatedInput']['token_budget']==8000"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s5","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":"{\"packId\":\"00112233aabbccdd\",\"task\":\"how does app.ts work\",\"mode\":\"understand\",\"files\":[]}"}' \
  "$PROJECT"
ANSWER_BASH="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_13","tool_input":{"command":"git status"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack stop denies non-verify calls for an answer-kind prompt with the same unified note" "$ANSWER_BASH" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'Pack delivered.' in d['hookSpecificOutput']['permissionDecisionReason'] and 'answer now from the pack' in d['hookSpecificOutput']['permissionDecisionReason'] and 'call ONE verify_patch' in d['hookSpecificOutput']['permissionDecisionReason']"
# Classification-independent: verify_patch is ALWAYS allowed after a pack, even
# when the prompt was classified as a question (no .edit-intent).
ANSWER_VP="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s5","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_use_id":"call_14","tool_input":{"pack_id":"00112233aabbccdd","patch":{"files":{}}}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack stop allows verify_patch for an answer-kind prompt (always allowed)" "$ANSWER_VP" \
  "d['hookSpecificOutput']['permissionDecision']=='allow' and d['hookSpecificOutput']['updatedInput']['apply_on_pass'] is True"

# 3c5. PostToolUse must arm a pack only from a STRUCTURAL get_task_context pack
# payload that carries packId — never from a verify_patch echo, a batch with no
# pack entry, a packId-shaped literal quoted inside a source snippet, a
# packId-only object, or the markdown pack view (which omits packId).
run_hook trace-mcp-user-prompt-submit.sh \
  '{"session_id":"s7","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"fix src/app.ts"}' \
  "$PROJECT" >/dev/null
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_input":{},"tool_response":{"ok":false,"packId":"abcdef1234567890","attempt":1,"maxAttempts":3,"applied":false,"next":"fix","error":"validation failed"}}' \
  "$PROJECT"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__batch","tool_input":{},"tool_response":{"batch_results":[{"tool":"verify_patch","result":{"ok":false,"packId":"abcdef1234567890","applied":false,"next":"fix"}}],"total":1}}' \
  "$PROJECT"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":{"sections":{"primary":[{"name":"f","source":"const x = {\"packId\":\"deadbeefcafebabe\",\"task\":\"t\",\"mode\":\"edit\",\"files\":[]};"}]}}}' \
  "$PROJECT"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":"{\"packId\":\"00112233aabbccdd\"}"}' \
  "$PROJECT"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":{"content":[{"type":"text","text":"# Task\nfix src/app.ts\n\nMode: edit\nChecks: test\n\nFiles (1, in priority order):\n\n## src/app.ts (existing)\n"}]}}' \
  "$PROJECT"
if [[ ! -f "$TMPHOME/trace-mcp-reads-s7/.pack-done" && ! -f "$TMPHOME/trace-mcp-reads-s7/.verify-applied" ]]; then
  ok "PostToolUse ignores verify_patch echoes / batch non-pack results / snippet packId literals / packId-only / markdown pack view"
else
  bad "PostToolUse armed state from a non-pack response (pack-done=$([[ -f "$TMPHOME/trace-mcp-reads-s7/.pack-done" ]] && echo yes || echo no) verify-applied=$([[ -f "$TMPHOME/trace-mcp-reads-s7/.verify-applied" ]] && echo yes || echo no))"
fi
# Markdown pack view must not arm the gate: the guard stays open for other tools.
MARKDOWN_GUARD="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s7","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_md","tool_input":{"command":"git status"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ "$MARKDOWN_GUARD" != *'"permissionDecision":"deny"'* ]]; then
  ok "markdown pack result does not arm the post-pack stop"
else
  bad "markdown pack result armed the post-pack stop (got: ${MARKDOWN_GUARD:0:200})"
fi
# A batch whose get_task_context entry IS a structured pack payload arms the gate.
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__batch","tool_input":{},"tool_response":{"batch_results":[{"tool":"get_task_context","result":{"packId":"abcdef1234567890","task":"fix src/app.ts","mode":"edit","files":[],"patchContract":{"files":"...","edits":"..."}}},{"tool":"get_project_map","result":{}}],"total":2}}' \
  "$PROJECT"
if [[ -f "$TMPHOME/trace-mcp-reads-s7/.pack-done" && ! -f "$TMPHOME/trace-mcp-reads-s7/.pack-kind" ]]; then
  ok "PostToolUse arms from a batch get_task_context pack entry"
else
  bad "PostToolUse should arm from a batch get_task_context pack entry"
fi
# verify_patch ok:true + applied:true (echoing packId) latches the post-apply stop.
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"s7","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_input":{},"tool_response":{"ok":true,"applied":true,"packId":"abcdef1234567890","next":"done"}}' \
  "$PROJECT"
if [[ -f "$TMPHOME/trace-mcp-reads-s7/.verify-applied" ]]; then
  ok "PostToolUse latches only an actually applied verify_patch (ok:true, applied:true)"
else
  bad "PostToolUse should latch verify_patch ok:true + applied:true"
fi

# 3c7. Bounded post-pack recovery: while .pack-done is armed (and
# .verify-applied is not) the guard allows ONE search-class call and ONE
# get_task_context re-pack (args preserved, budget rewrite still applies), then
# denies extra calls with the unified note; a new pack delivery resets the
# search allowance; a failed/not-applied verify_patch re-opens both; native
# apply_patch is never relaxed; ok:true+applied:true keeps the post-apply latch.
REC_SID="s11"
arm_pack "$REC_SID" "aaaabbbbccccdddd"
if [[ -f "$TMPHOME/trace-mcp-reads-$REC_SID/.pack-done" ]]; then
  ok "recovery fixture: delivered pack arms .pack-done"
else
  bad "recovery fixture: delivered pack should arm .pack-done"
fi

# Native apply_patch stays denied after a pack (post-pack stop wins).
REC_AP="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"apply_patch","tool_use_id":"call_r0","tool_input":{"command":"*** Begin Patch\n*** Update File: src/app.ts\n@@\n-export const x = 1\n+export const x = 2\n*** End Patch"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack recovery never relaxes native apply_patch (still denied)" "$REC_AP" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'Pack delivered.' in d['hookSpecificOutput']['permissionDecisionReason']"

# (a) first search-class call allowed, the second denied with the unified note.
REC_SEARCH1="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__search","tool_use_id":"call_r1","tool_input":{"query":"LeadController"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ "$REC_SEARCH1" != *'"permissionDecision":"deny"'* ]]; then
  ok "post-pack recovery allows the first search-class call after a pack"
else
  bad "post-pack recovery allows the first search-class call after a pack (got: ${REC_SEARCH1:0:200})"
fi
REC_SEARCH2="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__search","tool_use_id":"call_r2","tool_input":{"query":"routes/api.php"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack recovery denies the second search with the unified note" "$REC_SEARCH2" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'Pack delivered.' in d['hookSpecificOutput']['permissionDecisionReason'] and 'call ONE verify_patch' in d['hookSpecificOutput']['permissionDecisionReason'] and 'corrective call' in d['hookSpecificOutput']['permissionDecisionReason']"

# (b) one get_task_context re-pack allowed (rewritten, args preserved); the
# second is denied; a new pack delivery resets the search allowance but keeps
# the one re-pack allowance spent.
REC_REPACK="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_r3","tool_input":{"task":"fix the off-by-one bug in src/app.ts","files":["src/app.ts"]}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack recovery allows one get_task_context re-pack with args preserved and budget rewrite" "$REC_REPACK" \
  "d['hookSpecificOutput']['permissionDecision']=='allow' and d['hookSpecificOutput']['updatedInput']['mode']=='pack' and d['hookSpecificOutput']['updatedInput']['token_budget']==4000 and d['hookSpecificOutput']['updatedInput']['output_format']=='json' and d['hookSpecificOutput']['updatedInput']['task']=='fix the off-by-one bug in src/app.ts' and d['hookSpecificOutput']['updatedInput']['files']==['src/app.ts']"
REC_REPACK2="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_r4","tool_input":{"task":"fix it again"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-pack recovery denies a second get_task_context re-pack" "$REC_REPACK2" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'Pack delivered.' in d['hookSpecificOutput']['permissionDecisionReason']"
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_input":{},"tool_response":{"packId":"bbbbccccddddeeee","task":"fix src/app.ts","mode":"edit","files":["src/app.ts"]}}' \
  "$PROJECT"
REC_SEARCH3="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_symbol","tool_use_id":"call_r5","tool_input":{"name":"LeadController"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ "$REC_SEARCH3" != *'"permissionDecision":"deny"'* ]]; then
  ok "new pack delivery resets the post-pack search allowance (get_symbol allowed)"
else
  bad "new pack delivery resets the post-pack search allowance (got: ${REC_SEARCH3:0:200})"
fi
REC_REPACK3="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_r6","tool_input":{"task":"third attempt"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "new pack delivery keeps the one re-pack allowance spent" "$REC_REPACK3" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'Pack delivered.' in d['hookSpecificOutput']['permissionDecisionReason']"

# (c1) verify_patch ok:false (not applied) re-opens the recovery allowance and
# never latches .verify-applied; .pack-done stays armed.
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_input":{},"tool_response":{"ok":false,"packId":"bbbbccccddddeeee","attempt":1,"maxAttempts":3,"applied":false,"next":"fix","error":"path not allowed: index.html"}}' \
  "$PROJECT"
if [[ ! -f "$TMPHOME/trace-mcp-reads-$REC_SID/.pack-recovery" && ! -f "$TMPHOME/trace-mcp-reads-$REC_SID/.verify-applied" \
      && -f "$TMPHOME/trace-mcp-reads-$REC_SID/.pack-done" ]]; then
  ok "failed verify_patch re-opens recovery (.pack-recovery cleared, no .verify-applied, .pack-done stays)"
else
  bad "failed verify_patch must clear .pack-recovery, keep .pack-done and never arm .verify-applied"
fi
REC_SEARCH4="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_outline","tool_use_id":"call_r7","tool_input":{"path":"routes/api.php"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ "$REC_SEARCH4" != *'"permissionDecision":"deny"'* ]]; then
  ok "search-class recovery is allowed again after a failed verify_patch (get_outline)"
else
  bad "search-class recovery should be allowed again after a failed verify_patch (got: ${REC_SEARCH4:0:200})"
fi
REC_REPACK4="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__get_task_context","tool_use_id":"call_r8","tool_input":{"task":"include LeadController.php and routes/api.php"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "get_task_context re-pack is allowed again after a failed verify_patch" "$REC_REPACK4" \
  "d['hookSpecificOutput']['permissionDecision']=='allow' and d['hookSpecificOutput']['updatedInput']['token_budget']==4000"

# (c2) a failed verify_patch inside a batch also re-opens recovery.
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__batch","tool_input":{},"tool_response":{"batch_results":[{"tool":"verify_patch","result":{"ok":false,"packId":"bbbbccccddddeeee","applied":false,"next":"fix"}}],"total":1}}' \
  "$PROJECT"
if [[ ! -f "$TMPHOME/trace-mcp-reads-$REC_SID/.pack-recovery" && ! -f "$TMPHOME/trace-mcp-reads-$REC_SID/.verify-applied" ]]; then
  ok "failed verify_patch inside a batch re-opens recovery"
else
  bad "failed verify_patch inside a batch should clear .pack-recovery and not latch"
fi

# (c3) ok:true + applied:true latches .verify-applied; recovery tools are then
# denied by the post-apply latch.
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_input":{},"tool_response":{"ok":true,"applied":true,"packId":"bbbbccccddddeeee","next":"done"}}' \
  "$PROJECT"
REC_AFTER="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$REC_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__search","tool_use_id":"call_r9","tool_input":{"query":"x"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "post-apply latch still denies recovery calls after verify_patch ok:true" "$REC_AFTER" \
  "d['hookSpecificOutput']['permissionDecision']=='deny' and 'already applied' in d['hookSpecificOutput']['permissionDecisionReason']"

# (c4) ok:true WITHOUT applied:true is "not applied" → re-opens recovery, no latch.
NOTAPP_SID="s12"
arm_pack "$NOTAPP_SID" "ccccddddeeeeffff"
run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$NOTAPP_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__search","tool_use_id":"call_n1","tool_input":{"query":"x"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1 >/dev/null
run_hook trace-mcp-post-tool.sh \
  '{"session_id":"'"$NOTAPP_SID"'","hook_event_name":"PostToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__verify_patch","tool_input":{},"tool_response":{"ok":true,"applied":false,"packId":"ccccddddeeeeffff","next":"fix"}}' \
  "$PROJECT"
if [[ ! -f "$TMPHOME/trace-mcp-reads-$NOTAPP_SID/.pack-recovery" && ! -f "$TMPHOME/trace-mcp-reads-$NOTAPP_SID/.verify-applied" ]]; then
  ok "verify_patch ok:true without applied:true counts as not applied (re-opens recovery, no latch)"
else
  bad "verify_patch ok:true with applied:false must re-open recovery and not latch"
fi
NOTAPP_SEARCH="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"'"$NOTAPP_SID"'","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"mcp__trace__search_text","tool_use_id":"call_n2","tool_input":{"query":"x"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
if [[ "$NOTAPP_SEARCH" != *'"permissionDecision":"deny"'* ]]; then
  ok "search_text recovery is allowed again after a not-applied verify_patch"
else
  bad "search_text recovery should be allowed again after a not-applied verify_patch (got: ${NOTAPP_SEARCH:0:200})"
fi

# 3c6. Edit intent only picks the SOFT pack budget (4000 vs 8000): the
# post-pack gate is classification-independent and always allows verify_patch,
# so a wrong guess only changes the token budget. 4000 requires a prompt that
# STARTS with an imperative edit verb (no test/feature wording); a short
# '?'-free prompt with a word-boundary edit verb may mark intent but stays at
# 8000; everything else defaults to 8000.
for pair in \
  "Replace the timeout constant with 30s|4000" \
  "fix the off-by-one bug in src/app.ts|4000" \
  "explain how add and delete work|8000" \
  "How does the update pipeline work?|8000" \
  "Explain the patch in foo.ts|8000" \
  "What does add() do|8000" \
  "Can you add a test for the parser?|8000"; do
  probe="${pair%%|*}"; want="${pair##*|}"
  sid="s9-$RANDOM"
  run_hook trace-mcp-user-prompt-submit.sh \
    '{"session_id":"'"$sid"'","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"'"$probe"'"}' \
    "$PROJECT" >/dev/null
  got="$(cat "$TMPHOME/trace-mcp-reads-$sid/.pack-budget" 2>/dev/null)"
  if [[ "$got" == "$want" ]]; then
    ok "pack budget $want: $probe"
  else
    bad "pack budget should be $want (got ${got:-none}): $probe"
  fi
done
# A '?'-led / question-led prompt sets no edit intent at all.
QPUP_ID="s10-$RANDOM"
run_hook trace-mcp-user-prompt-submit.sh \
  '{"session_id":"'"$QPUP_ID"'","hook_event_name":"UserPromptSubmit","cwd":"'"$PROJECT"'","prompt":"How does the update pipeline work?"}' \
  "$PROJECT" >/dev/null
if [[ ! -f "$TMPHOME/trace-mcp-reads-$QPUP_ID/.edit-intent" && "$(cat "$TMPHOME/trace-mcp-reads-$QPUP_ID/.pack-budget" 2>/dev/null)" == "8000" ]]; then
  ok "question-led prompt sets no edit intent (default 8000)"
else
  bad "question-led prompt should set no edit intent and budget 8000"
fi

# 3d. PreToolUse fallback when heartbeat is absent: allow with context, never block
rm -f "$STATE/status/trace-mcp-alive-$HASH" "$STATE/status/trace-mcp-status-$HASH.json"
GUARD_FALLBACK="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s3","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"Bash","tool_use_id":"call_2","tool_input":{"command":"cat src/app.ts"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "PreToolUse fallback allows with context when server is unavailable" "$GUARD_FALLBACK" \
  "d['hookSpecificOutput']['hookEventName']=='PreToolUse' and 'permissionDecision' not in d['hookSpecificOutput'] and bool(d['hookSpecificOutput'].get('additionalContext'))"
PATCH_FALLBACK="$(run_hook trace-mcp-guard.sh \
  '{"session_id":"s6","hook_event_name":"PreToolUse","cwd":"'"$PROJECT"'","tool_name":"apply_patch","tool_use_id":"call_3","tool_input":{"command":"*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch"}}' \
  "$PROJECT" TRACE_MCP_GUARD_NAV_MIN=1)"
assert_json "apply_patch falls back to allow-with-context when trace-mcp is unavailable" "$PATCH_FALLBACK" \
  "d['hookSpecificOutput']['hookEventName']=='PreToolUse' and 'permissionDecision' not in d['hookSpecificOutput'] and 'fallback' in d['hookSpecificOutput']['additionalContext']"

# 3e. SessionEnd cleanup of per-session state dir
mkdir -p "$TMPHOME/trace-mcp-reads-s4"
printf 'x' > "$TMPHOME/trace-mcp-reads-s4/.nav-streak"
run_hook trace-mcp-session-end.sh '{"session_id":"s4","hook_event_name":"SessionEnd","cwd":"'"$PROJECT"'"}' "$PROJECT" >/dev/null
if [[ ! -d "$TMPHOME/trace-mcp-reads-s4" ]]; then
  ok "SessionEnd removes per-session guard state"
else
  bad "SessionEnd removes per-session guard state"
fi
fi

printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"
if (( FAIL > 0 )); then exit 1; fi
exit 0
