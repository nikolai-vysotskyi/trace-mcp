# trace-mcp Claude Code plugin

One-step install of the trace-mcp MCP server, routing hooks, a project-guide
skill, and a quality command for Claude Code.

## What this plugin gives you

- **`trace` MCP server** registered automatically (`trace-mcp` binary) — code
  intelligence tools such as `search`, `get_outline`, `get_symbol`,
  `get_task_context`, `get_change_impact`, `apply_rename`, and `scan_security`
  become available without manual `.mcp.json` wiring.
- **Full routing and lifecycle hooks** — the shared trace-mcp guard routes
  `Read`, `Grep`, `Glob`, `Bash`, and `Agent` to trace-mcp tools, and the
  lifecycle hooks inject compact context and keep session memory fresh.
- **`project-guide` skill** — starts work from the cheapest context path
  (`get_project_map` → `get_task_context` → `get_outline` → `get_symbol`) instead
  of reading files one by one.
- **`quality` command** — `/trace-mcp:quality [project|changed]` runs the quality
  gate, security, antipattern, and dead-code flow before commit or PR.
- **Plugin-local hook wrappers** under `.claude-plugin/hooks/` add a routing /
  context-budget hint at session start, convert the PreCompact snapshot to the
  plain-text channel Claude Code actually uses for compaction instructions, and
  fall back gracefully if a shared hook script is unavailable.

## Prerequisites

Node 22+ and the `trace-mcp` binary must be installed and resolvable on `PATH`:

```bash
npm install -g trace-mcp
trace-mcp add        # index and register the current project
```

The plugin's `mcpServers.trace.command` points at `trace-mcp`, so Claude Code
spawns it directly. `trace` is also installed as an alias bin, but the plugin
keeps the long name for compatibility with older global installs.

## Install

From inside Claude Code:

```text
/plugin marketplace add nikolai-vysotskyi/trace-mcp
/plugin install trace-mcp@trace-mcp
```

Or from a shell:

```bash
claude plugin marketplace add nikolai-vysotskyi/trace-mcp
claude plugin install trace-mcp@trace-mcp
```

A one-step form also works when you want the CLI to add the marketplace first:

```bash
claude plugin install --marketplace nikolai-vysotskyi/trace-mcp trace-mcp
```

For a local checkout (loads in place, picks up edits on the next session or
`/reload-plugins`):

```bash
claude plugin install --marketplace /path/to/trace-mcp trace-mcp
```

## Plugin layout and pickup

The repository root is the plugin root; `.claude-plugin/plugin.json` is the
manifest. Component paths are explicit in the manifest so the files stay inside
`.claude-plugin/`:

| Path | Role |
|---|---|
| `.claude-plugin/plugin.json` | Manifest: name/version, inline `mcpServers`, `hooks`, `skills`, `commands` |
| `.claude-plugin/marketplace.json` | Marketplace listing (`source: "./"`) |
| `.claude-plugin/hooks/hooks.json` | Hook registrations and matchers |
| `.claude-plugin/hooks/trace-mcp-session-start.sh` | SessionStart wrapper + routing/budget hint |
| `.claude-plugin/hooks/trace-mcp-guard.sh` | PreToolUse wrapper around the shared guard + fallback hint |
| `.claude-plugin/hooks/trace-mcp-precompact.sh` | PreCompact plain-text snapshot + post-compaction reminder |
| `.claude-plugin/hooks/trace-mcp-context-hints.sh` | Shared hint strings (not a hook entry) |
| `.claude-plugin/skills/project-guide/SKILL.md` | `project-guide` skill |
| `.claude-plugin/commands/quality.md` | `quality` slash command |

Shared executable hooks live in `hooks/` at the plugin root and are invoked as
`${CLAUDE_PLUGIN_ROOT}/hooks/<script>.sh`; plugin-local wrappers live under
`.claude-plugin/hooks/`. This keeps every path inside the plugin root, so cached
marketplace copies work instead of relying on `../hooks`. The plugin repository
also ships its four agent skills in `skills/`, which the official plugin-root
layout loads alongside `project-guide`.

Local-path marketplaces load in place: changes apply on the next session or
`/reload-plugins`. Cached/remote marketplaces pin the manifest `version`; run
`claude plugin update trace-mcp` after a release. Use `claude plugin disable
trace-mcp` (or `/plugin`) to turn the plugin off without deleting it.

## Hooks

| Event | Matcher | Script | Role |
|---|---|---|---|
| `SessionStart` | `startup\|resume\|clear\|compact\|fork` | `.claude-plugin/hooks/trace-mcp-session-start.sh` | Shared wake-up context plus a concise routing/context-budget hint |
| `UserPromptSubmit` | — | `hooks/trace-mcp-user-prompt-submit.sh` | Decision-memory lookup + guard v2 relationship-question signal |
| `PreToolUse` | `Read\|Grep\|Glob\|Bash\|Agent` | `.claude-plugin/hooks/trace-mcp-guard.sh` | Routes source exploration to trace-mcp tools through the shared guard; fallback hint if the shared script is absent |
| `PostToolUse` | `Edit\|Write\|MultiEdit` | `hooks/trace-mcp-reindex.sh` | Reindex edited source files (daemon-first, detached) |
| `PreCompact` | `manual\|auto` | `.claude-plugin/hooks/trace-mcp-precompact.sh` | Session snapshot as plain text (Claude Code discards PreCompact `systemMessage`) + post-compaction reminder |
| `Stop` | — | `hooks/trace-mcp-stop.sh` | Detached session mining + analytics sync |
| `SessionEnd` | — | `hooks/trace-mcp-session-end.sh` | Per-session guard-state cleanup + journal marker |

All hooks degrade silently and never block a prompt on their own failures.
`WorktreeCreate` is intentionally not registered: a command hook on that event
replaces Claude Code's default `git worktree` behavior unless it prints the new
worktree path. `PostToolUse Read|Bash` output mirroring stays opt-in via
`trace-mcp init --mirror` because it rewrites model-visible output.

### Opt-outs

- `TRACE_MCP_SESSION_START_OFF=1` — disable the whole SessionStart hook
- `TRACE_MCP_PLUGIN_HINTS_OFF=1` — keep wake-up/snapshot, drop the plugin-local
  routing/compaction hints (and the guard fallback hint)
- `TRACE_MCP_USER_PROMPT_OFF=1` — disable UserPromptSubmit injection
- `TRACE_MCP_STOP_OFF=1` — disable Stop mining
- `TRACE_MCP_SESSION_END_OFF=1` — disable SessionEnd cleanup
- `/plugin` or `claude plugin disable trace-mcp` — disable the plugin as a
  whole; hooks from plugins and settings merge, so there is no per-matcher
  `false` override in `settings.local.json`.

Environment variables for a plugin hook must be set in the environment Claude
Code inherits (for example your shell profile or Claude Code settings `env`).

## MCP naming and compatibility

- Server key: `trace`; command: `trace-mcp`.
- In a Claude Code plugin context, MCP tools are namespaced
  `mcp__plugin_trace-mcp_trace__<tool>` (the server key stays `trace`; renaming
  the key to `trace-mcp` would produce a confusing double name).
- Hook matchers target built-in tools (`Read`, `Grep`, `Glob`, `Bash`,
  `Agent`), not MCP tool names, so the guard never interferes with trace-mcp
  calls.
- The server is not marked `alwaysLoad`; Claude Code's tool search can defer
  the full schemas on supported models. Use `trace-mcp init` or the
  `minimal`/`standard` presets if your session needs a smaller tool surface.

## Windows

Hook commands use `bash`. Claude Code runs hook commands with Git Bash when it
is installed; without Git Bash, use `trace-mcp init`, which installs native
`.cmd`/PowerShell hooks from `hooks/*.cmd` and `hooks/*.ps1`. The shared hook
contract tests cover the POSIX scripts on macOS/Linux and the `.cmd` hooks on
Windows CI.

## Measured context cost and benefit

Measured on Claude Code **2.1.355** (2026-12-23) against this plugin:

- `claude plugin details trace-mcp@trace-mcp` reports **7 hooks** as
  harness-only (no model context cost), **1 MCP server** (`trace`), and
  **~291 tokens always-on** for the 6 skill/command entries. That total is the
  4 existing repository skills (~50–60 tokens each, ~220 total) plus
  `project-guide` (~40) and `quality` (~30). Skill bodies and on-invoke content
  are only paid when used.
- Plugin-local static hook text, tokenized with `gpt-tokenizer`
  (`cl100k_base`): SessionStart routing hint **86 tokens**, PreCompact
  reminder **49 tokens**, guard fallback **53 tokens** (only if the shared guard
  is missing). The guard and UserPromptSubmit hooks add no persistent context.
- Before this update the plugin registered only **2 hooks** and, with the
  previous `source: "./.claude-plugin"` layout, loaded **0 skills**; the old
  `../hooks` paths also pointed outside the plugin root and could not work in
  cached marketplace copies. With the old layout `claude plugin details`
  reported `~0 tok` always-on, but the Bash guard and PreCompact hook were
  unavailable in that install path.

Repo-level measurements that motivate the routing hooks (not measurements of
the plugin wrappers themselves): response payloads measured **67.4% fewer tokens
across 18,329 tool calls** (measured side real; baseline estimated), and the PR
review context benchmark measured **86.9% fewer input tokens to review a pull
request** (median across 60 merged PRs in 6 repositories). Both are documented
at https://trace-mcp.com/reduce-claude-code-token-usage.html and
https://trace-mcp.com/pr-context-benchmark.html.

## Validation

```bash
claude plugin validate . --json
claude plugin validate .claude-plugin/plugin.json --json
claude plugin details trace-mcp@trace-mcp
claude --debug-file /tmp/claude-hooks.log   # hook failures and timings
```

`claude plugin validate .` passes with no manifest errors or warnings. The
repository-root `CLAUDE.md` warning is a pre-existing repo/plugin-root warning
outside `.claude-plugin/` (context ships through skills instead), and an icon is
optional listing metadata. `--strict` treats those warnings as errors.
