#!/usr/bin/env bash
# trace-mcp-session-start v0.2.0 (Codex plugin)
# Codex SessionStart hook: inject a compact routing + stop-gate contract.
#
# Codex CLI 0.179.0 sends session_id, transcript_path, cwd, model,
# permission_mode, source and hook_event_name="SessionStart". The output uses
# hookSpecificOutput.additionalContext, which Codex appends as developer
# context (verified against the embedded schema and upstream
# codex-rs/hooks/src/events/session_start.rs; plain stdout is also treated as
# additional context by that parser).
#
# Slim by design: the per-session payload was 377 tokens (412 with JSON
# envelope) before v0.2.0; this is 226 tokens for the additionalContext text
# (246 for the full JSON), measured with gpt-tokenizer's default encoder on
# 2026-12-26. The detailed skill table lives in skills/trace-mcp/SKILL.md
# (loaded on demand).
#
# Soft budget: instant — no CLI or network calls. Degrades silently so it can
# never block a session from starting.
set -uo pipefail

# Drain stdin; JSON is not needed for static guidance.
cat >/dev/null 2>&1 || true

if [[ "${TRACE_MCP_SESSION_START_OFF:-0}" == "1" ]]; then
  exit 0
fi

CONTEXT='[trace-mcp] Codex routing (enforced):
- Code exploration uses trace tools only: search, get_outline, get_symbol, find_usages, get_task_context, batch. Shell cat/grep/rg/find/sed/head/tail on source and native apply_patch on code are blocked by policy and the PreToolUse guard. Shell stays for builds, tests, git status/commit and non-code files (.md, .json, .yaml, config); use apply_patch for non-code edits.
- FIRST call: get_task_context({task, mode:"pack", token_budget:4000 for a small single-file edit, else 8000}); do not batch project_map/outline/search first. After the pack: edit task -> ONE verify_patch({pack_id, patch:{files|edits}, apply_on_pass:true}); question -> answer from the pack. ok:true -> STOP with a 2-line summary, no more tools.
- The minimal preset is enough; do not call load_tools. Never read .env (use get_env_vars). After a native non-code edit, call register_edit.'
if [[ -z "$CONTEXT" ]]; then
  exit 0
fi

if command -v jq >/dev/null 2>&1; then
  jq -n --arg ctx "$CONTEXT" '{
    hookSpecificOutput: {
      hookEventName: "SessionStart",
      additionalContext: $ctx
    }
  }'
elif command -v python3 >/dev/null 2>&1; then
  python3 -c 'import json,sys; print(json.dumps({"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext":sys.argv[1]}}))' "$CONTEXT"
else
  # Codex treats plain stdout from SessionStart as additionalContext.
  printf '%s\n' "$CONTEXT"
fi
exit 0
