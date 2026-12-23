# trace-mcp Codex CLI plugin

One-step install of the trace-mcp MCP server, its Codex hooks, and four trace-mcp skills.

## What this plugin gives you

- **`trace` MCP server** registered by `.mcp.json` (`command: trace-mcp`), lean single-server config.
- **PreToolUse Bash guard** — matcher `Bash`, blocks `ls` / `find` / `grep` / `cat` / `head` / `tail` on source trees and routes the agent to trace-mcp tools. Codex 0.179.0 sends canonical `tool_name: "Bash"` and `tool_input.command` for shell-like calls (confirmed in upstream `codex-rs/core/src/tools/hook_names.rs` and hook tests).
- **SessionStart guidance** — injects a compact Codex routing and lean-context contract (`additionalContext`): when to use trace-mcp vs `shell`/`apply_patch`, the `minimal` preset budget (~29 tools / ~11.6K tokens including instructions), `load_tools` escalation, relationship-question routing, and edit-quality checks.
- **UserPromptSubmit hook** — injects matching decision memory as `additionalContext` and resets the guard's navigation streak; relationship-question prompts force routing from the first call.
- **SessionEnd hook** — removes per-session guard state.
- **Skills** — `skills/` ships `trace-mcp`, `trace-mcp-refactoring`, `trace-mcp-codemod`, and `trace-mcp-pre-commit`; Codex discovers them from the plugin manifest's `skills: "./skills/"`.
- **Optional AGENTS.md block** — see [`AGENTS.md`](./AGENTS.md); Codex does not auto-load `AGENTS.md` from a plugin bundle, so copy the block into a project or `~/.codex/AGENTS.md` if you want persistent instructions.

All hook scripts live inside this plugin at `hooks/` and are referenced as `${PLUGIN_ROOT}/hooks/<script>`. Earlier versions referenced `${PLUGIN_ROOT}/../hooks/...`, which escapes the Codex plugin cache (installed at `.../plugins/cache/<marketplace>/<plugin>/<version>/`) and broke after install; the plugin is now self-contained.

## Prerequisites

`trace-mcp` must be installed and resolvable on `PATH`:

```bash
npm install -g trace-mcp
trace-mcp init
```

The hooks use `bash` and `jq` (the guard requires `jq`; SessionStart has a `python3`/plain-text fallback).

## Install (Codex CLI 0.179.0)

```bash
codex plugin marketplace add nikolai-vysotskyi/trace-mcp
codex plugin list
codex plugin add trace-mcp@trace-mcp
```

Notes from a real 0.179.0 run:

- The marketplace name comes from the manifest `name` (`trace-mcp`), so the plugin id is `trace-mcp@trace-mcp`. There is no `codex plugin install` subcommand — use `codex plugin add`.
- **Marketplace discovery limitation:** Codex 0.179.0 searches `.agents/plugins/marketplace.json`, `.agents/plugins/api_marketplace.json`, and `.claude-plugin/marketplace.json`; it did not read `.codex-plugin/marketplace.json` in an isolated test. This repository also ships `.claude-plugin/marketplace.json` (owned outside this directory), so `codex plugin marketplace add <repo>` currently resolves that file and installs the `./.claude-plugin` source instead of this payload. A Codex marketplace manifest whose plugin source points at `./.codex-plugin` installs this payload; verify the source with `codex plugin list`.

## Hook trust

Codex starts plugin hooks as `untrusted` (`hooks/list` reports `trustStatus: "untrusted"`). Review and trust them in the Codex TUI with `/hooks`; until trusted, hooks may not run. Non-interactive automation can pass `codex exec --dangerously-bypass-hook-trust` (Codex emits warnings when it does).

## What gets installed

| File | Role |
|---|---|
| `plugin.json` | Plugin manifest (`mcpServers`, `skills`, `hooks`) |
| `.mcp.json` | Lean MCP server entry (`trace` → `trace-mcp`) |
| `hooks/hooks.json` | `PreToolUse` (Bash), `SessionStart`, `UserPromptSubmit`, `SessionEnd` |
| `hooks/trace-mcp-guard.sh` | Plugin-local copy of `hooks/trace-mcp-guard.sh` (v0.20) |
| `hooks/trace-mcp-session-start.sh` | Codex routing/lean-context guidance |
| `hooks/trace-mcp-user-prompt-submit.sh` | Decision-memory injection + guard navigation signal |
| `hooks/trace-mcp-session-end.sh` | Per-session guard state cleanup |
| `hooks/validate-codex-hooks.sh` | Offline schema/contract validator |
| `skills/*/SKILL.md` | Four trace-mcp agent skills |
| `AGENTS.md` | Optional paste-in persistent guidance block |
| `marketplace.json` | Marketplace listing metadata |

## Codex hook contract notes

- Supported events in 0.179.0: `PreToolUse`, `PermissionRequest`, `PostToolUse`, `PreCompact`, `PostCompact`, `SessionStart`, `SessionEnd`, `SubagentStart`, `SubagentStop`, `Stop`, `Interrupt`, `PreModelRequest`, `PostModelRequest`, and `UserPromptSubmit`.
- `PreToolUse` input has `hook_event_name`, `session_id`, `turn_id`, `cwd`, `model`, `permission_mode`, `tool_name`, `tool_input`, `tool_use_id`, `transcript_path`. Shell-like calls send `tool_name: "Bash"` and `tool_input: {"command": "..."}`; edits send `tool_name: "apply_patch"` (matcher aliases `Write`/`Edit`); subagents send `spawn_agent` (alias `Agent`); MCP tools use `mcp__<server>__<tool>`.
- Matchers are exact/pipe-alternative for alphanumeric patterns (`Bash`, `Edit|Write`), or regex when metacharacters are present. Omitting a matcher matches all.
- `PreToolUse` command output supports `hookSpecificOutput.hookEventName: "PreToolUse"`, `permissionDecision: "deny"` with `permissionDecisionReason`, and `additionalContext`. `permissionDecision: "allow"` without `updatedInput` and `permissionDecision: "ask"` are rejected (fail open) by the synchronous parser; the guard emits deny only, or allow-with-context by printing no `permissionDecision`. Exit code 2 with stderr blocks too.
- `SessionStart` and `UserPromptSubmit` support `hookSpecificOutput.additionalContext`; both were observed firing under `codex exec` with `PLUGIN_ROOT`/`CLAUDE_PLUGIN_ROOT` and `PLUGIN_DATA`/`CLAUDE_PLUGIN_DATA` set.
- `PreCompact`/`PostCompact` exist, but their command output schema has no `additionalContext` channel (only `continue`, `stopReason`, `suppressOutput`, `systemMessage`), so the Claude Code plugin's pre-compact snapshot injection is intentionally not ported here.

## Validation evidence (2026-12-23, macOS, codex-cli 0.179.0)

1. **Offline validator** — `bash .codex-plugin/hooks/validate-codex-hooks.sh` checks shell syntax, JSON schema/wiring, all hook commands stay inside `${PLUGIN_ROOT}/hooks/`, skills frontmatter, and synthetic hook executions:
   - PreToolUse `Bash` guard with a synthetic live heartbeat → `permissionDecision: "deny"` + reason + context;
   - PreToolUse with no heartbeat → allow-with-context fallback (no `permissionDecision`);
   - SessionStart → valid `hookSpecificOutput.hookEventName: "SessionStart"` + `additionalContext`;
   - UserPromptSubmit → decision-memory `additionalContext` + `.nav-force` state for a relationship question;
   - SessionEnd → per-session state directory removed.
2. **Isolated `CODEX_HOME` install** — `codex plugin marketplace add <temp-market>` (manifest source pointing at this `.codex-plugin`), `codex plugin add trace-mcp@<temp-market> --json` succeeded; cached tree contained `plugin.json`, `.mcp.json`, `hooks/*.sh`, `skills/*/SKILL.md`.
3. **App-server inventory** — `hooks/list` returned all four hooks (`pre_tool_use` matcher `Bash`, `session_start`, `user_prompt_submit`, `session_end`) with `${PLUGIN_ROOT}` resolved to the installed cache root and source under the plugin; `mcpServerStatus/list`/`codex mcp list` listed `trace` with `trace-mcp`; `plugin/list` showed the installed plugin.
4. **Runtime firing** — `codex exec` in an isolated `CODEX_HOME` invoked `SessionStart` and `UserPromptSubmit` hooks with the documented JSON fields and plugin env aliases. The model turn itself hit the account usage limit, so a live model-driven `PreToolUse` shell call was not observed in a real turn; that path is covered by the synthetic guard tests plus upstream `hook_names.rs` / `hooks` test suite evidence above.

## Limitations and risks

- Validated only on macOS with `codex-cli 0.179.0`; Windows/PowerShell hook execution was not tested. Scripts are bash and use `jq` (required by the guard).
- Plugin hooks start untrusted and must be reviewed with `/hooks` (or bypassed explicitly for automation).
- The repo-level marketplace currently prefers `.claude-plugin/marketplace.json` on Codex 0.179.0; see the marketplace discovery limitation above.
- `SessionStart` guidance costs a fixed measured payload per session start: **377 tokens** for the 238-word `additionalContext` text (**412 tokens** for the full 1,827-character JSON), tokenized with `gpt-tokenizer` `cl100k_base` on 2026-12-23. It avoids duplicating the MCP server instructions and is opt-out via `TRACE_MCP_SESSION_START_OFF=1`. `TRACE_MCP_USER_PROMPT_OFF=1` and `TRACE_MCP_SESSION_END_OFF=1` disable the other hooks; guard overrides remain `TRACE_MCP_GUARD_OFF=1`, `TRACE_MCP_GUARD_MODE=coach|off`, and `TRACE_MCP_ENFORCE=advisory|strict|off`.
