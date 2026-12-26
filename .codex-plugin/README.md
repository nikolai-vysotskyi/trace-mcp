# trace-mcp Codex CLI plugin

One-step install of the trace-mcp MCP server, its Codex hooks, an execpolicy backstop, and four trace-mcp skills.

## What this plugin gives you

- **`trace` MCP server** registered by `.mcp.json` (`command: trace-mcp`), lean single-server config.
- **PreToolUse guard** (catch-all group, `TRACE_MCP_GUARD_NAV_MIN=1`) — one guard invocation for every tool. Codex sends canonical `tool_name: "Bash"` with `tool_input.command`, `apply_patch` with `tool_input.command: "*** Begin Patch…"`, and MCP tools as `mcp__trace__<tool>`. It:
  - blocks shell exploration of source trees (`cat`, `rg`, `find`, `grep`, `ls`, `sed`, `head`/`tail`, `git show`/`diff` on code) and routes the agent to trace-mcp tools;
  - blocks native `apply_patch` on source files (routing to `get_task_context` + `verify_patch`) and any `apply_patch`/shell write to `.trace-mcp/**` guard state; non-code patches stay allowed;
  - rewrites `get_task_context` (and nested `batch` calls) to `mode: "pack"` with the per-prompt `token_budget` (4000 for a small single-file edit, 8000 otherwise), forces `output_format: "json"` (the markdown pack view omits `packId` and cannot seed `verify_patch`), and defaults `verify_patch`'s `apply_on_pass` to `true` via `updatedInput`;
  - enforces the classification-independent post-pack stop: after a pack is delivered only a `verify_patch` call may run — plus a bounded corrective recovery of ONE search-class trace call (`search`/`search_text`/`get_symbol`/`get_outline`) and ONE `get_task_context` re-pack (args preserved, budget rewrite still applies) when the pack is incomplete — and any other call is denied with one unified note (recovery counts live in `.pack-recovery`; batches stay pure-verify only). `verify_patch` is ALWAYS allowed after a pack regardless of edit-intent, and native `apply_patch` stays denied. After `ok:true` (applied) the post-apply latch denies further tool calls.
- **PostToolUse hook** — records a delivered pack, an applied `verify_patch` (`ok:true, applied:true`) and a failed / not-applied `verify_patch` (`ok:false` or `applied != true`) in the per-session guard state. Arming is structural and requires `packId`: a `get_task_context` payload (direct or a `batch` entry) must parse to a pack JSON object with a top-level `packId` plus at least two pack fields. A `verify_patch` echo of `packId`, a `packId` literal inside quoted source text, and the markdown pack view (which omits `packId`) never arm the stop gate. A new pack delivery resets the one-shot search recovery allowance; a failed `verify_patch` clears `.pack-recovery` so both recoveries re-open and never sets `.verify-applied`.
- **SessionStart guidance** — injects a compact enforced-routing contract as `additionalContext` (244 tokens / 267 with JSON envelope, 120 words, measured 2026-12-26; the main skill is an optional reference).
- **UserPromptSubmit hook** — injects matching decision memory (top 2), resets guard streaks and pack/verify latches (`.pack-done`, `.verify-applied`, `.pack-recovery`), and picks the soft 4000/8000 pack budget: 4000 only when the prompt STARTS with an imperative edit verb (optional `please`, no test/feature wording); a short (≤140 chars) `?`-free prompt with a word-boundary edit verb marks edit intent but stays at 8000; everything else defaults to 8000. Edit intent only selects the budget — the post-pack gate never depends on it.
- **SessionEnd hook** — removes per-session guard state.
- **Execpolicy backstop** — `rules/trace-mcp.rules` forbids `cat`, `head`, `tail`, `sed`, `grep`/`rg`/`ag` and `find` at the host level, independent of hook trust. `trace-mcp init --mcp-client codex` installs it to `$CODEX_HOME/rules/trace-mcp.rules`.
- **Skills** — `skills/` ships `trace-mcp` (an optional reference; routing is already in the SessionStart contract and AGENTS.md, so do not read it at runtime), plus the on-demand `trace-mcp-refactoring`, `trace-mcp-codemod`, and `trace-mcp-pre-commit` workflows; Codex discovers them from the plugin manifest's `skills: "./skills/"`.
- **AGENTS.md block** — see [`AGENTS.md`](./AGENTS.md); Codex does not auto-load `AGENTS.md` from a plugin bundle, so `trace-mcp init --mcp-client codex` writes the block into the project's `AGENTS.md` (or paste it into `~/.codex/AGENTS.md` for every session on the machine).

All hook scripts live inside this plugin at `hooks/` and are referenced as `${PLUGIN_ROOT}/hooks/<script>`. Earlier versions referenced `${PLUGIN_ROOT}/../hooks/...`, which escapes the Codex plugin cache (installed at `.../plugins/cache/<marketplace>/<plugin>/<version>/`) and broke after install; the plugin is now self-contained.

## Prerequisites

`trace-mcp` must be installed and resolvable on `PATH`:

```bash
npm install -g trace-mcp
trace-mcp init --mcp-client codex
```

The hooks use `bash` and `jq` (the guard requires `jq`; SessionStart has a `python3`/plain-text fallback).

## Install (Codex CLI 0.179.0; hook surface re-probed on 0.180.0)

```bash
codex plugin marketplace add nikolai-vysotskyi/trace-mcp
codex plugin list
codex plugin add trace-mcp@trace-mcp
```

Notes from a real 0.179.0 run:

- The marketplace name comes from the manifest `name` (`trace-mcp`), so the plugin id is `trace-mcp@trace-mcp`. There is no `codex plugin install` subcommand — use `codex plugin add`.
- **Marketplace discovery limitation:** Codex 0.179.0 searches `.agents/plugins/marketplace.json`, `.agents/plugins/api_marketplace.json`, and `.claude-plugin/marketplace.json`; it did not read `.codex-plugin/marketplace.json` in an isolated test. This repository also ships `.claude-plugin/marketplace.json` (owned outside this directory), so `codex plugin marketplace add <repo>` currently resolves that file and installs the `./.claude-plugin` source instead of this payload. A Codex marketplace manifest whose plugin source points at `./.codex-plugin` installs this payload; verify the source with `codex plugin list`.

## Hook trust and the rules backstop

Codex starts plugin hooks as `untrusted` (`hooks/list` reports `trustStatus: "untrusted"`) and silently skips untrusted hooks in `codex exec`. Trust is pinned to hook content: editing a hook invalidates its hash. Two ways to trust:

- `trace-mcp init --mcp-client codex` — queries `codex app-server` hooks/list, takes each trace-mcp hook's content hash (Codex 0.179 reports a composite `sha256:<content>/sha256:<config>`; only the first component is the `trusted_hash` Codex compares), and seeds `[hooks.state."<key>"] trusted_hash = "sha256:…"` into `$CODEX_HOME/config.toml` (replacing stale trace-mcp tables, leaving the rest of the file alone). Verified in an isolated `CODEX_HOME` on 0.179.0: all five plugin hooks go from `trustStatus: "untrusted"` to `"trusted"`. Re-run after a plugin upgrade.
- Review the hooks in the Codex TUI with `/hooks`. Non-interactive automation can pass `codex exec --dangerously-bypass-hook-trust` (Codex emits warnings when it does).

The execpolicy rules file is a host-level backstop that applies even when hooks are untrusted or bypassed:

```bash
codex execpolicy check -r rules/trace-mcp.rules cat src/app.ts   # decision: forbidden
codex execpolicy check -r rules/trace-mcp.rules npm test         # matchedRules: [] (allowed)
```

## What gets installed

| File | Role |
|---|---|
| `plugin.json` | Plugin manifest (`mcpServers`, `skills`, `hooks`) |
| `.mcp.json` | Lean MCP server entry (`trace` → `trace-mcp`) |
| `hooks/hooks.json` | `PreToolUse` (catch-all guard), `PostToolUse` (pack/verify state), `SessionStart`, `UserPromptSubmit`, `SessionEnd` |
| `hooks/trace-mcp-guard.sh` | Guard (v0.22): shell + `apply_patch` + MCP interception, pack budget rewrite, post-pack/apply stop gates, bounded post-pack recovery |
| `hooks/trace-mcp-post-tool.sh` | Records delivered packs, applied `verify_patch` results and failed `verify_patch` results (recovery reset) |
| `hooks/trace-mcp-session-start.sh` | Slim enforced-routing contract |
| `hooks/trace-mcp-user-prompt-submit.sh` | Decision-memory injection, edit-intent + pack budget, guard navigation signals |
| `hooks/trace-mcp-session-end.sh` | Per-session guard state cleanup |
| `rules/trace-mcp.rules` | Execpolicy backstop (`cat`/`head`/`tail`/`sed`/`grep`/`rg`/`ag`/`find` forbidden) |
| `hooks/validate-codex-hooks.sh` | Offline schema/contract validator |
| `skills/*/SKILL.md` | Four trace-mcp agent skills |
| `AGENTS.md` | Paste-in persistent guidance block (also installed by `trace-mcp init --mcp-client codex`) |
| `marketplace.json` | Marketplace listing metadata |

## Codex hook contract notes

- Supported events in 0.179.0: `PreToolUse`, `PermissionRequest`, `PostToolUse`, `PreCompact`, `PostCompact`, `SessionStart`, `SessionEnd`, `SubagentStart`, `SubagentStop`, `Stop`, `Interrupt`, `PreModelRequest`, `PostModelRequest`, and `UserPromptSubmit`.
- `PreToolUse` input has `hook_event_name`, `session_id`, `turn_id`, `cwd`, `model`, `permission_mode`, `tool_name`, `tool_input`, `tool_use_id`, `transcript_path`. Shell-like calls send `tool_name: "Bash"` and `tool_input: {"command": "..."}`; edits send `tool_name: "apply_patch"` with `tool_input.command` holding the `*** Begin Patch` text (matcher aliases `Write`/`Edit`); subagents send `spawn_agent` (alias `Agent`); MCP tools use `mcp__<server>__<tool>` (also for nested code-mode calls).
- Matchers are exact/pipe-alternative for alphanumeric patterns (`Bash`, `Edit|Write`), or regex when metacharacters are present. Omitting a matcher matches all — the plugin uses a catch-all `PreToolUse` group so Bash, `apply_patch` and `mcp__trace__*` all reach the guard.
- `PreToolUse` command output supports `hookSpecificOutput.hookEventName: "PreToolUse"`, `permissionDecision: "deny"` with `permissionDecisionReason`, `additionalContext`, and `updatedInput`. `permissionDecision: "allow"` without `updatedInput` and `permissionDecision: "ask"` are rejected (fail open) by the synchronous parser; the guard emits deny, allow-with-context (no `permissionDecision`), or `allow` + `updatedInput` for the pack-budget/`apply_on_pass` rewrites. Exit code 2 with stderr blocks too.
- `PostToolUse` fires for tool calls with `tool_response`; the plugin's hook only writes per-session state and prints nothing.
- `SessionStart` and `UserPromptSubmit` support `hookSpecificOutput.additionalContext`.
- `PreCompact`/`PostCompact` exist, but their command output schema has no `additionalContext` channel (only `continue`, `stopReason`, `suppressOutput`, `systemMessage`), so the Claude Code plugin's pre-compact snapshot injection is intentionally not ported here.

## Validation evidence (2026-12-23 → 2026-12-26, macOS, codex-cli 0.179.0)

1. **Offline validator** — `bash .codex-plugin/hooks/validate-codex-hooks.sh` (62 checks) covers shell syntax, JSON schema/wiring (catch-all `PreToolUse`/`PostToolUse`, `rules/trace-mcp.rules`), that every hook command stays inside `${PLUGIN_ROOT}/hooks/`, skills frontmatter, and synthetic hook executions in an isolated temp dir:
   - PreToolUse `Bash` guard with a live heartbeat → `deny` + reason + context; without a heartbeat → allow-with-context fallback;
   - `apply_patch` on a source file → deny routed to `get_task_context` + `verify_patch`; on a `.md` → silent allow; on `.trace-mcp/**` → deny; shell write to `.trace-mcp/guard-mode` → deny; `apply_patch` falls back to allow-with-context when trace-mcp is unavailable;
   - edit prompt → `.edit-intent` + budget `4000`; `Replace the timeout constant with 30s` → `4000`; `explain how add and delete work` → `8000`; `get_task_context` rewritten (`mode: "pack"`, `token_budget: 4000`, `output_format: "json"` even when markdown was requested, `max_tokens` dropped); nested `batch` args rewritten; `mode: "context"` untouched;
   - budget defaults stay `8000` for question-led / noun-form prompts ("How does the update pipeline work?", "Explain the patch in foo.ts", "What does add() do", "Can you add a test…?"); a question-led prompt sets no edit intent;
   - delivered pack (`PostToolUse`) → `.pack-done` (no `.pack-kind`); post-pack stop denies Bash with the one unified note naming both paths, allows `verify_patch` with `apply_on_pass: true` (for edit-intent AND answer-kind prompts), denies a batch mixing `verify_patch` with another call; post-pack recovery allows ONE search-class call and ONE `get_task_context` re-pack (args preserved, budget rewrite applied), then denies with the unified note; a new pack resets the search allowance while the one re-pack stays spent; a failed / not-applied `verify_patch` clears `.pack-recovery` (no `.verify-applied`, `.pack-done` stays) and re-opens recovery, while `ok:true` + `applied:true` latches `.verify-applied` and denies further calls; native `apply_patch` stays denied after a pack; a new prompt clears the latches (question → budget `8000`);
   - a `verify_patch` failure echoing `packId`, a `batch` containing only `verify_patch`, a context-mode payload quoting a `packId` literal, a `packId`-only object, and the markdown pack view (no `packId`) do not arm `.pack-done`; a `batch` with a structured `get_task_context` pack entry does; only `ok:true` + `applied:true` latches `.verify-applied`;
   - SessionStart context, UserPromptSubmit decision memory + nav-force, SessionEnd cleanup.
2. **Execpolicy** — `codex execpolicy check -r .codex-plugin/rules/trace-mcp.rules …` (0.179.0): `cat`, `head`, `tail`, `sed`, `find`, `grep` and `rg` → `forbidden`; `npm test` → no match.
3. **Isolated `CODEX_HOME` install** (2026-12-23, 0.179.0) — `codex plugin marketplace add <temp-market>` + `codex plugin add trace-mcp@<temp-market> --json` succeeded; cached tree contained `plugin.json`, `.mcp.json`, `hooks/*.sh`, `skills/*/SKILL.md`.
4. **App-server inventory and trust** — isolated install of this plugin from a temp marketplace on 0.179.0 (2026-12-26): hooks/list listed all five hooks (`pre_tool_use`, `post_tool_use`, `session_start`, `session_end`, `user_prompt_submit`), keys `trace-mcp@trace-mcp:hooks/hooks.json:<event>:0:0`; after `seedCodexHookTrust` wrote `[hooks.state."…"] trusted_hash` (first component of the composite `currentHash`), hooks/list reported `trustStatus: "trusted"` for all five (the raw composite hash produced `"modified"`). 0.180.0 probe: hooks/list returns `key`, `currentHash`, `trustStatus`.
5. **Runtime firing** — `codex exec` invoked `SessionStart` and `UserPromptSubmit`. PreToolUse/PostToolUse payloads were captured from app-server probes (`Bash`, `apply_patch`, `mcp__trace__*`), not from a live model turn.

## Limitations and risks

- Validated only on macOS with codex-cli 0.179.0 (0.180.0 probed for hooks/list + payloads); Windows/PowerShell hook execution was not tested. Scripts are bash and use `jq` (required by the guard).
- Plugin hooks start untrusted; `/hooks` review, `trace-mcp init --mcp-client codex`, or the explicit bypass flag is required before they run.
- `updatedInput` end-to-end semantics (whether Codex applies rewritten tool args) were not exercised with a live model turn; the guard still denies/stops based on its own state and guidance remains in SessionStart/AGENTS.md.
- Execpolicy rules match command tokens, not file types: `cat README.md` is rejected as well. Remove a `prefix_rule` line if that is unwanted.
- The repo-level marketplace currently prefers `.claude-plugin/marketplace.json` on Codex 0.179.0; see the marketplace discovery limitation above.
- `SessionStart` guidance costs a fixed measured payload per session start: **244 tokens** for the `additionalContext` text (**267 tokens** for the full JSON, 120 words), measured with `gpt-tokenizer`'s default encoder on 2026-12-26; the earlier trim was 226/246, down from 377/412 on 2026-12-23. It avoids duplicating the MCP server instructions and is opt-out via `TRACE_MCP_SESSION_START_OFF=1`. `TRACE_MCP_USER_PROMPT_OFF=1`, `TRACE_MCP_POST_TOOL_OFF=1` and `TRACE_MCP_SESSION_END_OFF=1` disable the other hooks; guard overrides remain `TRACE_MCP_GUARD_OFF=1`, `TRACE_MCP_GUARD_MODE=coach|off`, and `TRACE_MCP_ENFORCE=advisory|strict|off`.
