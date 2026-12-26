---
title: "Codex CLI plugin — install, hooks, and lean-context routing"
description: "Install the trace-mcp Codex CLI plugin (codex plugin add trace-mcp@trace-mcp), review its PreToolUse guard and PostToolUse hooks, seed hook trust and execpolicy rules, and keep the context budget lean."
updated: 2026-12-26
noindex: true
---

# Codex CLI integration

trace-mcp works with Codex CLI through either the standard MCP config entry (`trace-mcp init --mcp-client codex`) or the self-contained plugin in [`.codex-plugin/`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/.codex-plugin/README.md). The plugin adds routing hooks, an execpolicy backstop, and skills on top of the `trace` MCP server so the agent is actually routed through trace-mcp tools rather than only being advised to.

Hook payloads were validated against **codex-cli 0.179.0** on 2026-12-23 and the plugin/hook/trust surface was re-probed on 0.180.0 on 2026-12-26 (isolated `CODEX_HOME`, no model calls). Codex changes its plugin/hook surface quickly; re-run the checks below after upgrading.

## What the plugin wires

| Component | What it does |
|---|---|
| `.mcp.json` | Registers the `trace` MCP server with one lean entry: `{"trace": {"command": "trace-mcp"}}` |
| `PreToolUse` hook (catch-all, `TRACE_MCP_GUARD_NAV_MIN=1`) | One guard invocation for every tool: blocks shell exploration of source trees (`cat`, `rg`, `find`, `grep`, `ls`, `sed`, `head`/`tail`, `git show`/`diff` on code); blocks native `apply_patch` on source files and `.trace-mcp/**` guard state; rewrites `get_task_context`/`verify_patch` arguments; enforces the classification-independent post-pack stop (one unified note: answer from the pack, or ONE `verify_patch`; `verify_patch` is always allowed after a pack) with a bounded recovery (ONE search-class call + ONE `get_task_context` re-pack) and the post-apply stop gate |
| `PostToolUse` hook (catch-all) | Records per-session state structurally: a delivered task pack — a `get_task_context` payload (direct or a `batch` entry) that parses to a pack JSON object carrying a top-level `packId` plus pack fields — an applied `verify_patch` (`ok: true, applied: true`), and a failed / not-applied `verify_patch` (`ok: false` or `applied != true`). A new pack delivery resets the one-shot search recovery allowance; a failed `verify_patch` clears `.pack-recovery` so recovery re-opens (and never sets `.verify-applied`). A `verify_patch` echo of `packId`, a `packId` literal inside source text, and the markdown pack view (no `packId`) never arm the gate |
| `SessionStart` hook | Injects a compact enforced-routing contract as `additionalContext` |
| `UserPromptSubmit` hook | Injects matching decision memory; resets guard streaks and pack/verify/recovery state (`.pack-done`, `.verify-applied`, `.pack-recovery`); picks the soft pack budget — `4000` only when the prompt starts with an imperative edit verb (no test/feature wording), otherwise `8000`. Edit intent never gates tools |
| `SessionEnd` hook | Cleans per-session guard state |
| `rules/trace-mcp.rules` | Codex execpolicy backstop (prefix rules forbidding `cat`, `head`, `tail`, `sed`, `grep`/`rg`/`ag`, `find`) — host-level, independent of hook trust |
| `skills/` | Four skills: `trace-mcp` is an optional reference (routing is injected by SessionStart/AGENTS.md and should not be read at runtime); `trace-mcp-refactoring`, `trace-mcp-codemod`, and `trace-mcp-pre-commit` are on-demand workflows |
| `AGENTS.md` | Paste-in persistent instructions (Codex does not auto-load `AGENTS.md` from a plugin bundle; `trace-mcp init` writes the block) |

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

This writes a `[mcp_servers.trace]` table to `~/.codex/config.toml` (or `<project>/.codex/config.toml` with the project scope) and, for a fresh project, sets up the forced-routing tier:

1. `~/.codex/rules/trace-mcp.rules` — the execpolicy backstop (rewritten idempotently).
2. `<project>/.trace-mcp/guard-mode` = `strict` (an existing `coach`/`off` choice is left alone).
3. `<project>/AGENTS.md` — the Codex routing block (replaces the generic `<!-- trace:start -->` block in place).
4. `~/.codex/config.toml` — `[hooks.state."<key>"] trusted_hash = "sha256:…"` entries for the installed trace-mcp plugin hooks, read from `codex app-server` hooks/list. Codex 0.179 returns `currentHash` as a composite `sha256:<content>/sha256:<config>`; `init` stores only the first component, which is what Codex compares against. Re-run `trace-mcp init --mcp-client codex` after a plugin upgrade because trust is pinned to hook content.

`--skip-hooks` writes only the `AGENTS.md` block; `--dry-run` reports each step without writing. Restart Codex after config changes — Codex reads `config.toml` once at startup. Legacy `[mcp_servers.trace-mcp]` entries are detected and renamed by `init`.

Validate the rules file offline (no model, no real `CODEX_HOME`):

```bash
codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules cat src/app.ts
# {"matchedRules":[{"prefixRuleMatch":{"matchedPrefix":["cat"],"decision":"forbidden",…}}],"decision":"forbidden"}
```

### Hook trust

Codex starts plugin hooks as `untrusted` (hooks/list reports `trustStatus: "untrusted"`) and silently skips them in `codex exec`; editing a hook's content invalidates its hash. `trace-mcp init --mcp-client codex` seeds `trusted_hash` into `$CODEX_HOME/config.toml` from hooks/list; you can also review them in the Codex TUI with `/hooks`. Non-interactive automation can pass `codex exec --dangerously-bypass-hook-trust` (Codex emits warnings when it does). The execpolicy rules are a host-level backstop that applies even when hooks are untrusted or bypassed.

## Verify the connection

```bash
codex mcp list                 # should list: trace  trace-mcp  enabled
codex plugin list              # installed plugin + source path
codex doctor --json            # config load, installation, MCP summary
```

Inside Codex, `/mcp` should show the `trace` server connected, and `/hooks` lists the plugin hooks. `trace-mcp clients status --client codex` (from this repo) reports drift between `config.toml` and what `init` expects; `trace-mcp clients update codex` rewrites it.

## Forced routing flow

Codex's native code exploration is shell (`cat`, `rg`, `find`) and its edit tool is `apply_patch`. The guard, the execpolicy rules, and the SessionStart/AGENTS.md guidance enforce one flow:

1. **Orient once:** `get_task_context({ task, mode: "pack", token_budget: 4000 })` for a small single-file edit, `token_budget: 8000` otherwise. The guard rewrites the call to `mode: "pack"` and the per-prompt budget (`4000` only when `UserPromptSubmit` saw the prompt start with an imperative edit verb and no test/feature wording; everything else defaults to `8000`), and forces `output_format: "json"` (the markdown pack view omits `packId`, which `verify_patch` needs); an explicit `mode: "context"` is left alone. Do not batch `get_project_map`/`get_outline`/`search` first.
2. **Edit tasks:** after the pack, ONE `verify_patch({ pack_id, patch: { files | edits }, apply_on_pass: true })` call with the complete change. The guard defaults `apply_on_pass` to `true`. On `ok: false`, fix and retry (max `pack.maxAttempts`).
3. **Comprehension tasks:** after the pack, answer from the pack — the post-pack stop denies any further tool call. A misclassified prompt is never trapped: the deny note names both paths and `verify_patch` is always allowed after a pack.
4. **Incomplete / rejected pack:** the post-pack stop allows a bounded recovery before/after a failed `verify_patch`: ONE search-class call (`search`/`search_text`/`get_symbol`/`get_outline`) and ONE `get_task_context` re-pack (args preserved, budget rewrite still applies; pass explicit `files` or a refined task), counted in `.pack-recovery`. A new pack delivery resets the search allowance; `verify_patch` `ok:false` / not applied clears `.pack-recovery` so the model can recover and retry instead of being trapped. Batches remain pure-verify only and native `apply_patch` stays denied.
5. **Stop:** after `ok: true` + `applied: true`, reply with a short summary; the post-apply latch denies further tools.

What is blocked and where:

| Native action | Blocked by |
|---|---|
| `cat`/`head`/`tail`/`sed`/`grep`/`rg`/`ag`/`find` on any path | Codex execpolicy (`rules/trace-mcp.rules`) + PreToolUse guard on source trees/files |
| `apply_patch` touching a source file (`.ts`, `.js`, `.php`, `.py`, `.go`, `.rs`, `.vue`, …) | PreToolUse guard → route to `get_task_context` + `verify_patch` |
| `apply_patch` or shell writes to `.trace-mcp/guard-mode` / `install-date` | PreToolUse guard (guard state is not agent-writable) |
| Any tool call after a delivered pack (except `verify_patch` always allowed, plus ONE search-class call and ONE `get_task_context` re-pack as bounded recovery) | PreToolUse post-pack stop (one unified note naming the answer, `verify_patch` and the one recovery option) |
| Any tool call after `verify_patch` applied (except another `verify_patch`) | PreToolUse post-apply latch |

Native shell remains available for builds, tests, git status/commit and system commands; `apply_patch` remains available for non-code files (`.md`, `.json`, `.yaml`, configs). When the trace-mcp server is unavailable (heartbeat missing/stale or bypassed), the guard falls back to allow-with-context for native tools and native `apply_patch`, so the session is never left without a working edit path.

### Routing reference

- **Code questions → trace-mcp:** `get_project_map({ summary_only: true })`, `get_task_context`, `get_outline` before reading a file, `get_symbol`, `search`, `find_usages`, and `batch` for 2+ independent calls.
- **Relationship questions** ("who calls X", "what breaks if I change Y") route to trace-mcp from the first call (`UserPromptSubmit` flags `.nav-force`); with the Codex plugin the nav threshold is pinned to `1`, so every code-exploration attempt is routed (`find_usages`, `get_call_graph`, `get_change_impact`).
- **Native shell** stays for builds, tests, git status/commit, system commands and non-code files (`.md`, `.json`, `.yaml`, config); `apply_patch` stays for non-code edits.
- **Specialized tools** outside the default surface (test lookup, security scan, quality gates, refactor helpers, edit registration) remain registered and are reachable with `load_tools` when a task genuinely needs one — they are not part of the default post-edit flow.

### Lean device / context budget

trace-mcp's shipped default is the `minimal` preset: **11 tools, ~2.3K tokens including server instructions** (schema ~2.1K + instructions ~0.15K; ~2.1K on the chars/4 estimate used elsewhere). That is deliberate for limited context/device budgets:

1. Do not switch to `full` or call `load_tools` unless a needed tool is missing; then request only that tool (`load_tools({ tools: ["get_dead_code"] })`).
2. Use `batch` for 2+ independent queries instead of serial tool round trips. The `batch` tool (max 10 calls) accepts `get_task_context` and `verify_patch` like any other tool, and the guard rewrites their args inside the batch too. A batch that mixes `verify_patch` with anything else is denied after a pack.
3. Use `get_outline` before reading a code file and `get_symbol` for one symbol; avoid whole-file reads.
4. Let the Codex client profile do its job: when Codex identifies itself, trace-mcp's `codex` profile hides `search_text` from `tools/list` **and** rejects it inside `batch` (it was callable by name through batch before) until reinstated with `load_tools`; instructions are retargeted to `shell`/`apply_patch`. Override with `TRACE_MCP_CLIENT_PROFILE=codex` (or `off` to disable) or `tools.client_profile` in `.trace.json`.
5. Server `instructions` are additive to tool schemas — that is why the SessionStart hook stays compact and the `trace-mcp` skill is only an optional reference instead of duplicating the routing table.
6. The plugin's `SessionStart` hook is static (no CLI or network call) and adds a fixed measured payload: **244 tokens** for the `additionalContext` text (**267 tokens** for the full JSON, 120 words), measured with `gpt-tokenizer`'s default encoder on 2026-12-26 — the earlier trim was 226/246, down from 377/412 on 2026-12-23. Opt out with `TRACE_MCP_SESSION_START_OFF=1`. `UserPromptSubmit` decision memory is capped at 2 decisions, 80-char titles / 160-char excerpts.

### Optional specialist tools

- Cross-file renames: `check_rename` → `apply_rename`, not a blind search/replace `apply_patch`.
- Tools like `get_tests_for`, `scan_security`, `check_quality_gates` and `register_edit` stay registered behind `load_tools`; load one only when a task explicitly needs it, not as a routine after every edit.
- If a trace query returns empty, read its confidence/caveat or `_meta` fields before concluding the relationship does not exist (the graph may not see dynamic dispatch or the file may not be indexed).
- Tool inputs accept the legacy aliases models actually send — `register_edit` accepts `file_path`/`file`/`path`/`filePath` plus `files`/`edits` arrays (a bare string counts as one path, never iterated character by character); `scan_security` defaults `rules` to all rules and accepts `path`/`file_path`/`file`/`files`/`paths` (and `scope: "changed"`, which scans only git-changed files; explicit file/path/files/paths aliases take precedence and limit the scan to exactly the named files — changed or not — as with any other scope, and a clean worktree with no aliases scans nothing plus a `_warnings` note instead of widening to the whole project). Batch bypasses zod, so handlers normalize these shapes themselves.
- Skills (`trace-mcp-refactoring`, `trace-mcp-codemod`, `trace-mcp-pre-commit`) carry the detailed workflows and are auto-discovered by Codex from the plugin; `trace-mcp` itself is optional reference only.

### AGENTS.md guidance

Codex plugin manifests expose skills, MCP servers, apps, and hooks — not persistent instructions — so Codex 0.179.0 does not auto-load an `AGENTS.md` from a plugin. The plugin's SessionStart hook still injects the compact reminder on every session, and `trace-mcp init --mcp-client codex` writes the persistent block into the project's `AGENTS.md`. For manual setup, copy the block from [`.codex-plugin/AGENTS.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/.codex-plugin/AGENTS.md) into `<project>/AGENTS.md` or `~/.codex/AGENTS.md`.

## Codex hook contract (0.179.0; re-probed on 0.180.0)

Supported events: `PreToolUse`, `PermissionRequest`, `PostToolUse`, `PreCompact`, `PostCompact`, `SessionStart`, `SessionEnd`, `SubagentStart`, `SubagentStop`, `Stop`, `Interrupt`, `PreModelRequest`, `PostModelRequest`, `UserPromptSubmit`.

**PreToolUse input:** `hook_event_name`, `session_id`, `turn_id`, `cwd`, `model`, `permission_mode`, `tool_name`, `tool_input`, `tool_use_id`, `transcript_path`, optional `workspace_roots`, `agent_id`, `agent_type`, `tool_target_is_remote`, `review_only`. Shell-like tools send canonical `tool_name: "Bash"` with `tool_input.command` (`tool_input` for MCP tools is their resolved arguments). `apply_patch` is canonical with matcher aliases `Write`/`Edit` and `tool_input: {"command": "*** Begin Patch…"}`; `spawn_agent` has alias `Agent`; MCP tools use `mcp__<server>__<tool>` (during code-mode runs these fire for the nested calls). Rows without a `matcher` match every tool — the plugin uses a catch-all so Bash, `apply_patch` and `mcp__trace__*` all reach one guard.

**PreToolUse output:** `hookSpecificOutput.hookEventName: "PreToolUse"`, `permissionDecision: "deny"` + `permissionDecisionReason`, and optional `additionalContext`. `permissionDecision: "allow"` requires `updatedInput` (otherwise the synchronous parser fails open); `permissionDecision: "ask"` is unsupported. Exit code 2 blocks if stderr has a reason. The guard emits deny JSON, plain allow-with-context (no `permissionDecision`), or allow + `updatedInput` for the pack-budget/`apply_on_pass` rewrites.

**Other hooks used by this plugin:**

- `PostToolUse` (input includes `tool_response`) → records pack delivery / verified apply / failed apply in the per-session guard dir; output is empty and never blocks. Matching is structural and requires `packId`: `.pack-done` arms only from a `get_task_context` payload (direct or a `batch` entry) that parses to a pack JSON object with a top-level `packId` plus at least two pack fields; `.verify-applied` arms only from a `verify_patch` result with `ok: true` + `applied: true`. A new pack resets the one-shot search allowance in `.pack-recovery`; a failed / not-applied `verify_patch` (`ok: false` or `applied != true`, direct or in a `batch`) clears `.pack-recovery` so recovery re-opens and never sets `.verify-applied`. A `verify_patch` response that echoes `packId`, a `packId` literal inside quoted source text, a `packId`-only object, and the pack markdown view (which omits `packId`) do not arm the post-pack stop.
- `SessionStart` (`startup|resume|clear|compact|fork`) → `hookSpecificOutput.hookEventName: "SessionStart"`, `additionalContext`.
- `UserPromptSubmit` (input includes `prompt`) → `hookSpecificOutput.hookEventName: "UserPromptSubmit"`, `additionalContext`; writes `.edit-intent`, `.pack-budget`, `.nav-force` state and clears `.pack-done`/`.verify-applied`/`.pack-recovery` for the new prompt. Edit intent is a soft budget hint only: `1` when the prompt (with an explicit "don't change anything" override) starts with an imperative edit verb, or is a short (≤140 chars) `?`-free prompt with a word-boundary edit verb; the `4000` budget additionally requires the imperative start and no test/feature wording, so everything else defaults to `8000`. The post-pack gate never reads it.
- `SessionEnd` → exit 0, cleanup only.

**PreCompact/PostCompact:** Codex supports these events, but their command output schema has no `additionalContext` channel (only `continue`, `stopReason`, `suppressOutput`, `systemMessage`). The Claude Code plugin's pre-compact snapshot injection cannot be equivalently ported, so it is not registered in the Codex plugin.

## Validation evidence

Run the offline validator:

```bash
bash .codex-plugin/hooks/validate-codex-hooks.sh
```

It validates shell syntax, JSON manifests (catch-all PreToolUse + PostToolUse groups, `rules/trace-mcp.rules` prefix rules), that every hook command resolves inside `${PLUGIN_ROOT}/hooks/`, skill frontmatter, and synthetic Codex hook payloads in an isolated temp dir:

- PreToolUse `Bash` deny with a live heartbeat and allow-with-context fallback without one;
- `apply_patch` on a source file denied, on a non-code `.md` allowed, on `.trace-mcp/**` denied; shell write to `.trace-mcp/guard-mode` denied; `apply_patch` falls back to allow when trace-mcp is unavailable;
- `UserPromptSubmit` edit prompt → `.edit-intent` + budget `4000`; `Replace the timeout constant with 30s` → `4000`; `explain how add and delete work`, `How does the update pipeline work?`, `Explain the patch in foo.ts`, `What does add() do` → `8000`; `get_task_context` rewritten to `mode: "pack"`, `token_budget: 4000`, `output_format: "json"` (even when `markdown` was requested), `max_tokens` dropped; nested `batch` args rewritten; explicit `mode: "context"` untouched;
- `PostToolUse` pack delivery → `.pack-done` (no `.pack-kind`); post-pack stop denies Bash with the one unified note (both `answer now from the pack` and `call ONE verify_patch`), allows `verify_patch` (defaulting `apply_on_pass: true`) for edit-intent AND answer-kind prompts, denies a mixed batch; post-pack recovery allows ONE search-class call and ONE `get_task_context` re-pack (args preserved, budget rewrite applied), denies extra calls with the unified note, keeps native `apply_patch` denied, resets the search allowance on a new pack (re-pack allowance stays spent) and re-opens recovery after a failed / not-applied `verify_patch` (`ok:false` or `applied:false`, direct or in a batch) without setting `.verify-applied`; applied `verify_patch` → `.verify-applied` latch denies further calls; a new prompt clears the latches and a question prompt gets budget `8000`; a `verify_patch` failure echoing `packId`, a `batch` with no pack entry, a `packId` literal quoted in a source snippet, a `packId`-only object, and the markdown pack view do not arm `.pack-done`;
- SessionStart context, UserPromptSubmit decision memory + nav-force, SessionEnd cleanup.

Execpolicy rules checked with codex-cli 0.179.0:

```bash
codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules cat src/app.ts   # forbidden
codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules rg foo src       # forbidden
codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules sed -n 1p a.ts   # forbidden
codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules find src -type f # forbidden
codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules npm test         # no match (allowed)
```

Manual validation on an isolated `CODEX_HOME` (temp path, without touching `~/.codex`):

1. 2026-12-23 (0.179.0): `codex plugin marketplace add` + `codex plugin add` succeeded; the installed cache contained the self-contained `plugin.json`, `.mcp.json`, `hooks/*.sh`, and `skills/*/SKILL.md`; hooks/list returned the plugin hooks with `${PLUGIN_ROOT}` resolved to the installed cache root; `mcpServerStatus/list` and `codex mcp list` showed `trace` → `trace-mcp`; `codex exec` invoked the real `SessionStart` and `UserPromptSubmit` hooks.
2. 2026-12-26 (0.179.0, this change): the updated plugin was installed from a temp marketplace into a temp `CODEX_HOME`; hooks/list listed all five hooks (`pre_tool_use`, `post_tool_use`, `session_start`, `session_end`, `user_prompt_submit`) with keys shaped `trace-mcp@trace-mcp:hooks/hooks.json:<event>:0:0` and `trustStatus: "untrusted"`; running the `init` trust seeding wrote `[hooks.state."…"] trusted_hash` entries and hooks/list then reported **`trustStatus: "trusted"` for all five**. Storing the raw composite `currentHash` (`sha256:…/sha256:…`) instead produced `trustStatus: "modified"`, which is why only the first component is stored.
3. 2026-12-26 (0.180.0 probes): hooks/list returns `key`, `currentHash`, `trustStatus`; `apply_patch` PreToolUse fires with `tool_name: "apply_patch"` and `tool_input.command` holding the `*** Begin Patch` text; a catch-all PreToolUse group fires for Bash, `apply_patch` and MCP tools.
4. One earlier install of `./.claude-plugin` cached under Codex resolved `${PLUGIN_ROOT}/../hooks/trace-mcp-guard.sh` to a path outside the cache, proving plugin-local scripts are required; this plugin uses `${PLUGIN_ROOT}/hooks/...`.

## Limitations

- **`updatedInput` semantics were not observed in a live model turn**: the synchronous PreToolUse parser accepts `permissionDecision: "allow"` + `updatedInput` (rejects `allow` without it), and the guard emits that shape for the pack-budget/`apply_on_pass` rewrites, but whether Codex 0.179/0.180 applies the modified input end-to-end was not exercised with a model call. If a host ignored it, the guard's deny/stop gates and the SessionStart/AGENTS guidance still apply, and the model can still pass the budget/`apply_on_pass` itself.
- **Hook trust is content-pinned**: editing a hook script (including a plugin upgrade) invalidates its seeded `trusted_hash`; re-run `trace-mcp init --mcp-client codex` or review in `/hooks`.
- **Execpolicy matches command tokens, not file types**: `cat README.md` is rejected by `rules/trace-mcp.rules` too (the guard alone would allow it). Remove a `prefix_rule` line if that trade-off is unwanted.
- Not validated on Windows/PowerShell; hooks are bash and the guard requires `jq`.
- The repo-level marketplace discovery caveat above: Codex 0.179.0 prefers `.claude-plugin/marketplace.json` over `.codex-plugin/marketplace.json` when both exist. Verify the installed source with `codex plugin list`.
- The ablation-A2 guidance trim (2026-12-26) removes the post-edit quality/test/security/register-edit checklist and makes the main skill an optional reference; its token/behaviour effect is re-benchmarked separately, not re-measured here. The earlier 0.179.0 runtime validation predates this trim.

## Disabling hooks

- Per project: `.trace-mcp/guard-mode` (`strict`, `coach`, `off`) or `TRACE_MCP_GUARD_MODE`.
- Guard bypass: `TRACE_MCP_GUARD_OFF=1`; enforcement tier: `TRACE_MCP_ENFORCE=advisory|strict|off`.
- Individual plugin hooks: `TRACE_MCP_SESSION_START_OFF=1`, `TRACE_MCP_USER_PROMPT_OFF=1`, `TRACE_MCP_POST_TOOL_OFF=1`, `TRACE_MCP_SESSION_END_OFF=1`; `TRACE_MCP_GUARD_BACKOFF_LIMIT` tunes advice backoff. The execpolicy rules are host-level: remove `~/.codex/rules/trace-mcp.rules`, or pass `--ignore-rules` to `codex exec`, to disable them.
