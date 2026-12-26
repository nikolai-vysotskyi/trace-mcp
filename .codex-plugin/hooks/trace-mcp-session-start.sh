#!/usr/bin/env bash
# trace-mcp-session-start v0.3.0 (Codex plugin)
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
# envelope) before v0.2.0; v0.2.0 trimmed it to 226 tokens (246 for the full
# JSON), and this routing-core text is 244 tokens for the additionalContext
# (267 for the full JSON, 120 words), measured with gpt-tokenizer's default
# encoder on 2026-12-26. The main skill (skills/trace-mcp/SKILL.md) is an
# optional reference only and should not be read at runtime.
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
- Use trace tools for code: get_project_map({summary_only:true}), get_task_context, get_outline before reading, get_symbol, search; batch 2+ calls. Shell cat/head/tail/sed/grep/rg/find on source and apply_patch on code are blocked by execpolicy/guard; shell stays for builds, tests, git, non-code files (.md, .json, .yaml, config), apply_patch for non-code edits.
- Relationship questions ("who calls X", "what breaks if Y"): find_usages, get_call_graph, get_change_impact first.
- FIRST call: get_task_context({task, mode:"pack", token_budget:4000 small edit else 8000}); do not batch map/outline/search first. After the pack: edit -> ONE verify_patch({pack_id, patch:{files|edits}, apply_on_pass:true}); question -> answer from pack; ok:true -> STOP.
- Default minimal preset: 11 tools, ~2.3K tokens; do not switch to full or call load_tools unless a tool is missing. Never read .env (use get_env_vars).'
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
