---
title: "Codex CLI plugin — install, hooks, and lean-context routing"
description: "Install the trace-mcp Codex CLI plugin (codex plugin add trace-mcp@trace-mcp), review its Bash guard and SessionStart/UserPromptSubmit hooks, and keep the context budget lean."
updated: 2026-12-23
noindex: true
---

# Codex CLI integration

trace-mcp works with Codex CLI through either the standard MCP config entry (`trace-mcp init`) or the self-contained plugin in [`.codex-plugin/`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/.codex-plugin/README.md). The plugin adds routing hooks and skills on top of the `trace` MCP server.

Validated against **codex-cli 0.179.0** on macOS (2026-12-23). Codex changes its plugin/hook surface quickly; re-run the checks below after upgrading.

## What the plugin wires

| Component | What it does |
|---|---|
| `.mcp.json` | Registers the `trace` MCP server with one lean entry: `{"trace": {"command": "trace-mcp"}}` |
| `PreToolUse` hook (`matcher: "Bash"`) | Blocks shell exploration of source trees (`cat`, `rg`, `find`, `grep`, `ls`, `sed`, `head`/`tail`, `git show`/`diff` on code) and routes the agent to trace-mcp tools |
| `SessionStart` hook | Injects a compact routing + lean-context + quality-routing contract as `additionalContext` |
| `UserPromptSubmit` hook | Injects matching decision memory as `additionalContext`; resets the guard navigation streak and flags relationship questions |
| `SessionEnd` hook | Cleans per-session guard state |
| `skills/` | Four on-demand skills: `trace-mcp`, `trace-mcp-refactoring`, `trace-mcp-codemod`, `trace-mcp-pre-commit` |
| `AGENTS.md` | Optional paste-in persistent instructions (Codex does not auto-load `AGENTS.md` from a plugin bundle) |

Plugin hooks run from `hooks/` inside the plugin root and reference `${PLUGIN_ROOT}/hooks/...`. Keep scripts inside the plugin root: Codex installs a plugin by copying that directory into its cache, so `../hooks/...` paths escape the installed plugin and cannot run.

## Install

### Option A — plugin (MCP server + hooks + skills)

```bash
codex plugin marketplace add nikolai-vysotskyi/trace-mcp
codex plugin list
codex plugin add trace-mcp@trace-mcp
```

- `codex plugin add` is the 0.179.0 subcommand (there is no `codex plugin install`).
- The plugin id is `<plugin>@<marketplace-name>`: this repo's manifests use `trace-mcp`, so `trace-mcp@trace-mcp`.
- **Marketplace discovery note:** Codex 0.179.0 reads `.agents/plugins/marketplace.json`, `.agents/plugins/api_marketplace.json`, and `.claude-plugin/marketplace.json` (plus a Cursor variant) — not `.codex-plugin/marketplace.json`. Because this repo also ships `.claude-plugin/marketplace.json` pointing at `./.claude-plugin`, a repo-level `codex plugin marketplace add <repo>` currently resolves that manifest and installs the Claude plugin source first. Use `codex plugin list` to see the actual source path. A marketplace manifest whose plugin source points at `./.codex-plugin` installs this payload cleanly.

### Option B — `trace-mcp init`

```bash
npm install -g trace-mcp
trace-mcp init --mcp-client codex
```

This writes a `[mcp_servers.trace]` table to `~/.codex/config.toml` (or `<project>/.codex/config.toml` with the project scope). Restart Codex after config changes — Codex reads `config.toml` once at startup. Legacy `[mcp_servers.trace-mcp]` entries are detected and renamed by `init`.

## Verify the connection

```bash
codex mcp list                 # should list: trace  trace-mcp  enabled
codex plugin list              # installed plugin + source path
codex doctor --json            # config load, installation, MCP summary
```

Inside Codex, `/mcp` should show the `trace` server connected, and `/hooks` lists the plugin hooks. New plugin hooks report `trustStatus: "untrusted"` until reviewed in `/hooks`; trust them there (or use `codex exec --dangerously-bypass-hook-trust` for non-interactive automation, which Codex warns about).

`trace-mcp clients status --client codex` (from this repo) reports drift between `config.toml` and what `init` expects; `trace-mcp clients update codex` rewrites it.

## Routing and lean-context guidance

Codex's native code exploration is shell (`cat`, `rg`, `find`) and its edit tool is `apply_patch`. The plugin's SessionStart guidance and `skills/trace-mcp/SKILL.md` teach this split:

- **Code questions → trace-mcp:** `search`, `get_outline`, `get_symbol`, `find_usages`, `get_call_graph`, `get_change_impact`, `get_tests_for`, `get_task_context`, `get_feature_context`, `batch`.
- **Native shell stays for:** builds, tests, git operations, system commands, and non-code files (`.md`, `.json`, `.yaml`, configs).
- **Edit:** `apply_patch`; after editing call `register_edit`, then do not re-read the file to verify.
- **Relationship questions** ("who calls X", "what breaks if Y", "which tests cover Z") route to trace-mcp from the first call — this is the shape where the graph measured better. An isolated light lookup can stay native.

### Lean device / context budget

trace-mcp's shipped default is the `minimal` preset: **~29 tools, ~11.6K tokens including server instructions** (schema ~9.8K + instructions ~1.75K). That is deliberate for limited context/device budgets:

1. Do not switch to `full` or call `load_tools` unless a needed tool is absent; then request only that tool (`load_tools({ tools: ["get_dead_code"] })`).
2. Use `batch` for 2+ independent queries instead of serial tool round trips.
3. Use `get_outline` before reading a code file and `get_symbol` for one symbol; avoid whole-file reads.
4. Let the Codex client profile do its job: when Codex identifies itself, trace-mcp's `codex` profile hides `search_text` from `tools/list` (the host already has content search) and retargets instructions to `shell`/`apply_patch`. Override with `TRACE_MCP_CLIENT_PROFILE=codex` (or `off` to disable) or `tools.client_profile` in `.trace.json`.
5. Keep the server surface lean in other clients too: `tools.preset` defaults to `minimal`; override with `TRACE_MCP_PRESET` only when a workflow needs a specialized preset. Server `instructions` are additive to tool schemas — that is why the SessionStart hook stays compact and points to skills instead of duplicating the full routing table.
6. The plugin's `SessionStart` hook is static (no CLI or network call) and adds a fixed measured payload: **377 tokens** for the 238-word `additionalContext` text (**412 tokens** for the full 1,827-character JSON), tokenized with `gpt-tokenizer` `cl100k_base` on 2026-12-23. Opt out with `TRACE_MCP_SESSION_START_OFF=1`.

### Quality routing

- Cross-file renames: `check_rename` → `apply_rename`, not a blind search/replace `apply_patch`.
- After changes: `check_quality_gates({ scope: "changed" })`, `get_tests_for`, and `scan_security` when the change touches untrusted input or auth.
- If a trace query returns empty, read its confidence/caveat or `_meta` fields before concluding the relationship does not exist (the graph may not see dynamic dispatch or the file may not be indexed).
- Skills (`trace-mcp-refactoring`, `trace-mcp-codemod`, `trace-mcp-pre-commit`) carry the detailed workflows and are auto-discovered by Codex from the plugin.

### AGENTS.md guidance

Codex plugin manifests expose skills, MCP servers, apps, and hooks — not persistent instructions — so Codex 0.179.0 does not auto-load an `AGENTS.md` from a plugin. The plugin's SessionStart hook still injects the compact reminder on every session. For persistent project or global rules, copy the block from [`.codex-plugin/AGENTS.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/.codex-plugin/AGENTS.md) into `<project>/AGENTS.md` or `~/.codex/AGENTS.md`.

## Codex hook contract (0.179.0)

Supported events: `PreToolUse`, `PermissionRequest`, `PostToolUse`, `PreCompact`, `PostCompact`, `SessionStart`, `SessionEnd`, `SubagentStart`, `SubagentStop`, `Stop`, `Interrupt`, `PreModelRequest`, `PostModelRequest`, `UserPromptSubmit`.

**PreToolUse input:** `hook_event_name`, `session_id`, `turn_id`, `cwd`, `model`, `permission_mode`, `tool_name`, `tool_input`, `tool_use_id`, `transcript_path`, optional `workspace_roots`, `agent_id`, `agent_type`, `tool_target_is_remote`, `review_only`. Shell-like tools send canonical `tool_name: "Bash"` with `tool_input.command` (`tool_input` for MCP tools is their resolved arguments). `apply_patch` is canonical with matcher aliases `Write`/`Edit`; `spawn_agent` has alias `Agent`; MCP tools use `mcp__<server>__<tool>`.

**PreToolUse output:** `hookSpecificOutput.hookEventName: "PreToolUse"`, `permissionDecision: "deny"` + `permissionDecisionReason`, and optional `additionalContext`. `permissionDecision: "allow"` requires `updatedInput` (otherwise the synchronous parser fails open); `permissionDecision: "ask"` is unsupported. Exit code 2 blocks if stderr has a reason. The guard emits deny JSON or prints no `permissionDecision` for allow-with-context.

**Other hooks used by this plugin:**

- `SessionStart` (`startup|resume|clear|compact|fork`) → `hookSpecificOutput.hookEventName: "SessionStart"`, `additionalContext`.
- `UserPromptSubmit` (input includes `prompt`) → `hookSpecificOutput.hookEventName: "UserPromptSubmit"`, `additionalContext`.
- `SessionEnd` → exit 0, cleanup only.

**PreCompact/PostCompact:** Codex supports these events, but their command output schema has no `additionalContext` channel (only `continue`, `stopReason`, `suppressOutput`, `systemMessage`). The Claude Code plugin's pre-compact snapshot injection cannot be equivalently ported, so it is not registered in the Codex plugin.

## Validation evidence

Run the offline validator:

```bash
bash .codex-plugin/hooks/validate-codex-hooks.sh
```

It validates shell syntax, JSON manifests, that every hook command resolves inside `${PLUGIN_ROOT}/hooks/`, skill frontmatter, and synthetic Codex hook payloads (PreToolUse deny + no-heartbeat allow fallback, SessionStart context, UserPromptSubmit decision memory + nav-force, SessionEnd cleanup).

Manual validation on an isolated `CODEX_HOME` (temp path, without touching `~/.codex`) on 2026-12-23:

1. `codex plugin marketplace add` + `codex plugin add` succeeded; the installed cache contained the self-contained `plugin.json`, `.mcp.json`, `hooks/*.sh`, and `skills/*/SKILL.md`.
2. The app-server hook listing (hooks/list) returned four registered plugin hooks with `${PLUGIN_ROOT}` resolved to the installed cache root; `mcpServerStatus/list` and `codex mcp list` showed `trace` → `trace-mcp`.
3. `codex exec` invoked the real `SessionStart` and `UserPromptSubmit` hooks with the expected JSON fields and `PLUGIN_ROOT`/`CLAUDE_PLUGIN_ROOT`/`PLUGIN_DATA`/`CLAUDE_PLUGIN_DATA` env vars.
4. One earlier install of `./.claude-plugin` cached under Codex resolved `${PLUGIN_ROOT}/../hooks/trace-mcp-guard.sh` to a path outside the cache, proving plugin-local scripts are required; this plugin now uses `${PLUGIN_ROOT}/hooks/...`.

## Limitations

- The live model-driven `PreToolUse` shell call could not be observed on 2026-12-23 because the ChatGPT account hit its usage limit during the probe. That path is covered by synthetic guard tests and upstream Codex source: `hook_names.rs` defines `Bash` as the shell hook identity and the `PreToolUse` tests assert `tool_name: "Bash"` with `tool_input.command`.
- Not validated on Windows/PowerShell; hooks are bash and the guard requires `jq`.
- Plugin hooks start untrusted; `/hooks` review (or the explicit bypass flag) is required before they run.
- The repo-level marketplace discovery caveat above: Codex 0.179.0 prefers `.claude-plugin/marketplace.json` over `.codex-plugin/marketplace.json` when both exist. Verify the installed source with `codex plugin list`.

## Disabling hooks

- Per project: `.trace-mcp/guard-mode` (`strict`, `coach`, `off`) or `TRACE_MCP_GUARD_MODE`.
- Guard bypass: `TRACE_MCP_GUARD_OFF=1`; enforcement tier: `TRACE_MCP_ENFORCE=advisory|strict|off`.
- Individual plugin hooks: `TRACE_MCP_SESSION_START_OFF=1`, `TRACE_MCP_USER_PROMPT_OFF=1`, `TRACE_MCP_SESSION_END_OFF=1`; `TRACE_MCP_GUARD_BACKOFF_LIMIT` tunes advice backoff.
