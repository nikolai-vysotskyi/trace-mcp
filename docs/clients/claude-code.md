---
title: "Claude Code plugin — install, hooks, and context budget"
description: "Install the trace-mcp Claude Code plugin, understand its routing hooks and skills, and reproduce its measured token and context costs."
updated: 2026-12-23
noindex: true
---

# trace-mcp on Claude Code (plugin)

This guide covers the one-step Claude Code plugin: what it installs, what each
hook does, how to pick it up or disable it, and how to measure its context cost
yourself. For repo-wide token tactics see
[How to reduce Claude Code token usage](/reduce-claude-code-token-usage.html);
for measured comparison numbers see the
[PR review context benchmark](/pr-context-benchmark.html).

## What the plugin installs

- **MCP server `trace`** — runs `trace-mcp` (Node 22+, install with
  `npm install -g trace-mcp`). In Claude Code plugin context its tools are
  named `mcp__plugin_trace-mcp_trace__<tool>`; the server key stays `trace` and
  the binary stays `trace-mcp` (the `trace` bin is also installed as an alias).
  The server is not marked `alwaysLoad`, so Claude Code tool search can defer
  schemas on supported models.
- **7 hooks** (harness-only, no model context cost at startup):
  - `SessionStart` (`startup|resume|clear|compact|fork`) — shared wake-up
    context plus a concise routing/context-budget hint (plugin-local wrapper).
  - `UserPromptSubmit` — decision-memory matches plus the guard v2 signal for
    relationship questions ("who calls", "what breaks", "which tests").
  - `PreToolUse` (`Read|Grep|Glob|Bash|Agent`) — routes source exploration to
    trace-mcp tools through the shared guard; a plugin-local wrapper adds a
    fallback hint if the shared script is missing.
  - `PostToolUse` (`Edit|Write|MultiEdit`) — reindexes edited source files.
  - `PreCompact` (`manual|auto`) — converts the session snapshot to plain text
    (Claude Code discards PreCompact `systemMessage`) and adds a
    post-compaction reminder.
  - `Stop` — detached session mining and analytics sync.
  - `SessionEnd` — per-session guard-state cleanup and journal marker.
- **`project-guide` skill** — orients in a project with `get_project_map` →
  `get_task_context` → `get_outline` → `get_symbol`, batching independent
  queries and avoiding repeated reads.
- **`/trace-mcp:quality` command** — runs the whole-project
  `check_quality_gates`, `scan_security`, `detect_antipatterns`,
  `scan_code_smells`, and `get_dead_code` flow before commit or PR.
- **Existing repository skills** — `trace-mcp`, `trace-mcp-codemod`,
  `trace-mcp-pre-commit`, and `trace-mcp-refactoring` also load because the
  repository root is the official plugin root.

## Install

Prerequisites: Node 22+, `npm install -g trace-mcp`, and `trace-mcp add` (or
`trace add`) run once in the project you want indexed.

Inside Claude Code:

```text
/plugin marketplace add nikolai-vysotskyi/trace-mcp
/plugin install trace-mcp@trace-mcp
```

From a shell:

```bash
claude plugin marketplace add nikolai-vysotskyi/trace-mcp
claude plugin install trace-mcp@trace-mcp
```

One-step CLI form:

```bash
claude plugin install --marketplace nikolai-vysotskyi/trace-mcp trace-mcp
```

Local checkout (loads in place):

```bash
claude plugin install --marketplace /path/to/trace-mcp trace-mcp
```

If you already ran `trace-mcp init` and wired hooks into
`~/.claude/settings.json` or `.claude/settings.local.json`, do not also install
the plugin hooks unless you want both; `trace-mcp init --uninstall --global`
(or the `setup-hooks --uninstall` / lifecycle options) removes the manual set
first.

## Pickup, updates, and disabling

- Local-path marketplaces load in place; edits apply on the next session or
  after `/reload-plugins`.
- Cached/remote marketplaces pin the manifest `version`; update with
  `claude plugin update trace-mcp`.
- Disable the whole plugin with `claude plugin disable trace-mcp` or `/plugin`.
  Plugin and settings hooks merge; there is no per-matcher `false` override in
  `settings.local.json`.
- Per-feature environment opt-outs: `TRACE_MCP_PLUGIN_HINTS_OFF=1` (drop
  plugin-local hints), `TRACE_MCP_SESSION_START_OFF=1`,
  `TRACE_MCP_USER_PROMPT_OFF=1`, `TRACE_MCP_STOP_OFF=1`,
  `TRACE_MCP_SESSION_END_OFF=1`. Set them in the environment Claude Code
  inherits (shell profile or Claude Code settings `env`).

## Layout and path rules

The repository root is the plugin root; the manifest is
`.claude-plugin/plugin.json`. Component paths are explicit so everything lives
inside the plugin directory:

- `.claude-plugin/hooks/hooks.json` is referenced by the manifest `hooks` field;
  plugin-local wrappers are in `.claude-plugin/hooks/`.
- Shared hook scripts remain in `hooks/` and are invoked as
  `${CLAUDE_PLUGIN_ROOT}/hooks/<script>.sh`.
- `skills` and `commands` point at `.claude-plugin/skills` and
  `.claude-plugin/commands`; the manifest also keeps the `trace` MCP server
  inline.

This avoids the old `../hooks` path escaping the plugin root, which breaks when
Claude Code copies a marketplace plugin into its cache.

## Measured cost and benefit

Reproduce with Claude Code **2.1.355** (measured 2026-12-23):

```bash
claude plugin validate . --json
claude plugin validate .claude-plugin/plugin.json --json
claude plugin details trace-mcp@trace-mcp
```

Results:

- **Hooks (7)** are harness-only: `claude plugin details` reports no model
  context cost. The MCP server shows as `trace`; schemas are resolved at
  runtime and not counted by `details`.
- **Always-on skill/command listing: ~291 tokens.** Breakdown: the 4 existing
  repository skills (`trace-mcp-refactoring` ~50, `trace-mcp-codemod` ~50,
  `trace-mcp` ~60, `trace-mcp-pre-commit` ~60) plus `project-guide` ~40 and
  `quality` ~30. Skill bodies and on-invoke content are paid only when used.
  Previously, with `source: "./.claude-plugin"`, `claude plugin details`
  reported ~0 always-on tokens and 0 skills, but that install path also could
  not load the shared hooks or escape-safe paths.
- **Plugin-local hook text**, tokenized with `gpt-tokenizer` (`cl100k_base`):
  SessionStart routing hint 86 tokens, PreCompact reminder 49 tokens, guard
  fallback 53 tokens (only emitted when the shared guard is missing). Guard and
  UserPromptSubmit add no persistent context; the shared SessionStart wake-up
  context is the compact project orientation block.
- **Repo-level routing payoff** (these are measurements of trace-mcp responses,
  not of the plugin wrappers): measured payloads used **67.4% fewer tokens
  across 18,329 tool calls** (measured side real; baseline estimated), and the
  PR review context benchmark measured **86.9% fewer input tokens to review a
  pull request** — median across 60 merged PRs in 6 repositories. Both are
  reported with their method in the linked pages.

Context-quality wins that are not token counts: PreCompact now actually
delivers the session snapshot into compaction instructions instead of writing a
`systemMessage` that Claude Code discards; the full `Read|Grep|Glob|Bash|Agent`
matcher routes reads/searches from the first relationship-question call via the
guard v2 signal; and `PostToolUse` reindexing keeps the graph fresh after edits.

## Validation and troubleshooting

```bash
claude plugin validate . --json
claude plugin validate . --strict --json     # see known warnings below
claude plugin details trace-mcp@trace-mcp
claude --debug-file /tmp/claude-hooks.log    # hook errors and timings
```

Known non-blocking warnings on `--strict`: the repository-root `CLAUDE.md` is
not loaded as plugin project context (instructions ship via skills), and an
icon is optional listing metadata. Neither affects hook loading or tool
availability. On Windows, hook commands use `bash`; Claude Code uses Git Bash
when available, otherwise use `trace-mcp init`, which installs the native
`.cmd`/PowerShell hooks. The shared hook contract is covered by POSIX tests on
macOS/Linux and Windows `.cmd` tests on Windows CI.
