#!/usr/bin/env bash
# trace-mcp-session-start v0.1.0 (Codex plugin)
# Codex SessionStart hook: inject a compact routing + lean-context contract.
#
# Codex CLI 0.179.0 sends session_id, transcript_path, cwd, model,
# permission_mode, source and hook_event_name="SessionStart". The output uses
# hookSpecificOutput.additionalContext, which Codex appends as developer
# context (verified against the embedded schema and upstream
# codex-rs/hooks/src/events/session_start.rs; plain stdout is also treated as
# additional context by that parser).
#
# Soft budget: instant — no CLI or network calls. Degrades silently so it can
# never block a session from starting.
set -uo pipefail

# Drain stdin; JSON is not needed for static guidance.
cat >/dev/null 2>&1 || true

if [[ "${TRACE_MCP_SESSION_START_OFF:-0}" == "1" ]]; then
  exit 0
fi

CONTEXT='[trace-mcp] Codex routing and lean-context contract:
- For codebase navigation, search, call graphs, change impact, tests, security, and refactors, use trace-mcp MCP tools instead of shell (`cat`, `rg`, `find`) or reading whole files. Keep native shell for builds, tests, git, commands, and non-code files (.md, .json, .yaml, configs). Edits go through apply_patch.
- Start work with get_project_map {summary_only:true} and get_task_context; call get_outline before reading a code file and get_symbol for one symbol. Batch 2+ independent queries with batch. Never re-read after editing: call register_edit instead.
- Relationship questions ("who calls X", "what breaks if Y", "which tests cover Z") route to find_usages / get_call_graph / get_change_impact / get_tests_for from the first call. An isolated light lookup can stay native when no relationship is involved.
- Lean device/session budget: the default minimal preset advertises ~29 tools (~11.6K tokens including instructions). Do not call load_tools or switch to the full preset unless a needed tool is absent; use load_tools({tools:[...]}) for that one need only. Non-code files and targeted pre-edit reads stay native.
- Quality routing: verify cross-file renames with check_rename before apply_rename; run check_quality_gates {scope:"changed"} and get_tests_for after edits; use scan_security on security-sensitive changes. If a trace query returns empty, read its confidence/caveat or _meta fields before concluding no relationship exists.
- Guard: if PreToolUse blocks a shell read, call get_outline/get_symbol/get_task_context instead of retrying the same command. Review plugin hooks with /hooks (Codex marks new plugin hooks untrusted until then).'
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
