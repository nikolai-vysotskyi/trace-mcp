# trace-mcp Claude Code plugin

One-step install of the trace-mcp MCP server, the forcing routing guard, and
the one-shot task-pack hooks for Claude Code.

## What this plugin gives you

- **`trace` MCP server** registered automatically (`trace-mcp` binary) — code
  intelligence tools such as `search`, `get_outline`, `get_symbol`,
  `get_task_context`, `get_change_impact`, `apply_rename`, and `scan_security`
  become available without manual `.mcp.json` wiring.
- **Forcing guard + one-shot pack flow** — the shared trace-mcp guard blocks
  native code exploration (`Read`/`Bash`) from the FIRST call, pins fresh
  projects to `strict`, and after `get_task_context(mode:"pack")` stops the
  model with one unified note (answer from the pack, or call `verify_patch`
  for edits — `verify_patch` always stays open). After `verify_patch` applies,
  it stops again. `UserPromptSubmit` sets a soft pack budget: 4000 only for a
  clear edit prompt (leading imperative edit verb, or a short <=140-char
  non-question prompt with an edit verb at word boundaries), 8000 otherwise;
  the pack's server-side `mode` is ignored. Edit intent never gates tools.
- **Host permissions backstop (strict opt-in)** — `.claude-plugin/settings.fragment.json`
  carries the same `permissions.deny` list `trace-mcp setup-hooks --strict`
  merges into Claude settings: code-extension and source-dir `Read` denies and
  `Edit`/`Write` protection for `.trace-mcp/**`. Static host denies cannot honour
  `GUARD_MODE=coach/off` or `TRACE_MCP_ENFORCE=advisory/off`, so they are only
  installed on an explicit strict tier; there are no path-unaware `Bash(...)`
  denies (the guard classifier handles shell reads). trace-mcp records the
  rules it added and removes only those on uninstall / downgrade.
- **Plugin-local hook wrappers** under `.claude-plugin/hooks/` add a one-line
  routing hint at session start (the shared wake-up is empty when there are no
  decisions), convert the PreCompact snapshot to the plain-text channel Claude
  Code actually uses for compaction instructions, and fall back gracefully if a
  shared hook script is unavailable.
- **No plugin-local skills** — the previous `project-guide` skill and
  `/trace-mcp:quality` command were removed to trim the always-on surface; the
  repository's own `skills/` still load because the repository root is the
  plugin root.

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
| `.claude-plugin/plugin.json` | Manifest: name/version, inline `mcpServers`, `hooks` |
| `.claude-plugin/marketplace.json` | Marketplace listing (`source: "./"`) |
| `.claude-plugin/hooks/hooks.json` | Hook registrations and matchers |
| `.claude-plugin/hooks/trace-mcp-session-start.sh` | SessionStart wrapper + routing hint |
| `.claude-plugin/hooks/trace-mcp-guard.sh` | PreToolUse wrapper around the shared guard + fallback hint |
| `.claude-plugin/hooks/trace-mcp-precompact.sh` | PreCompact plain-text snapshot + post-compaction reminder |
| `.claude-plugin/hooks/trace-mcp-context-hints.sh` | Shared hint strings (not a hook entry) |
| `.claude-plugin/settings.fragment.json` | `permissions.deny` backstop for plugin-only installs |
| `hooks/trace-mcp-pack-latch.sh` | PostToolUse pack/verify_patch latch recorder (shared hook) |

Shared executable hooks live in `hooks/` at the plugin root and are invoked as
`${CLAUDE_PLUGIN_ROOT}/hooks/<script>.sh`; plugin-local wrappers live under
`.claude-plugin/hooks/`. This keeps every path inside the plugin root, so cached
marketplace copies work instead of relying on `../hooks`. The plugin repository
also ships its agent skills in `skills/` (loaded automatically because the
repository root is the plugin root).

Local-path marketplaces load in place: changes apply on the next session or
`/reload-plugins`. Cached/remote marketplaces pin the manifest `version`; run
`claude plugin update trace-mcp` after a release. Use `claude plugin disable
trace-mcp` (or `/plugin`) to turn the plugin off without deleting it.

## Hooks

| Event | Matcher | Script | Role |
|---|---|---|---|
| `SessionStart` | `startup\|resume\|clear\|compact\|fork` | `.claude-plugin/hooks/trace-mcp-session-start.sh` | Shared decisions block (empty when there are none) plus a one-line routing hint |
| `UserPromptSubmit` | — | `hooks/trace-mcp-user-prompt-submit.sh` | Decision-memory lookup, relationship-question signal, edit intent, pack budget, latch reset |
| `PreToolUse` | `Read\|Grep\|Glob\|Bash\|Agent\|Task\|Write\|Edit\|MultiEdit\|NotebookEdit\|WebFetch\|WebSearch\|mcp__…` | `.claude-plugin/hooks/trace-mcp-guard.sh` | Routes native code exploration from the first call; protects `.trace-mcp/`; rewrites pack budgets; enforces one-shot latches |
| `PostToolUse` | `Edit\|Write\|MultiEdit` | `hooks/trace-mcp-reindex.sh` | Reindex edited source files (daemon-first, detached) |
| `PostToolUse` | `mcp__plugin_trace-mcp_trace__.*\|mcp__trace__.*\|mcp__trace-mcp__.*` | `hooks/trace-mcp-pack-latch.sh` | Record a delivered pack (`packId`) and an applied `verify_patch` for the one-shot stop |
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
- `TRACE_MCP_PACK_LATCH_OFF=1` — stop recording pack/verify_patch latches
- `TRACE_MCP_GUARD_NAV_MIN=3` — restore the old light-question streak gate
  (default 1: deny from the first native navigation call)
- `TRACE_MCP_GUARD_MODE=coach|off` — explicit non-enforcing mode (fresh
  projects are pinned to `strict` at registration)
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
- PreToolUse matches built-in tools and trace MCP tools; trace calls pass
  through untouched except `get_task_context(mode:"pack")` (budget rewrite)
  and the post-pack / post-verify latch blocks. PostToolUse matches trace MCP
  tools only to record those latches.
- The manifest sets `alwaysLoad: false` on the `trace` server so Claude Code's
  tool search can defer the schemas on supported models (eager surface ~25
  native tools instead of 46 when tool search is active; without it they load
  as before). Use `trace-mcp init` or the `minimal`/`standard` presets if your
  session needs a smaller tool surface without tool search.

## Windows

Hook commands use `bash`. Claude Code runs hook commands with Git Bash when it
is installed; without Git Bash, use `trace-mcp init`, which installs native
`.cmd`/PowerShell hooks from `hooks/*.cmd` and `hooks/*.ps1`. The Windows
`.cmd` guard, UserPromptSubmit and pack-latch hooks implement the forcing
defaults and one-shot flow (guard-mode resolution, nav default 1, pack budget
rewrite, post-pack/post-verify latches, prompt latch reset +
edit-intent/pack-budget); the `--exclude-dir` Bash classifier,
heartbeat/consultation-marker fallback and worktree handling remain POSIX-only.
The shared hook contract tests cover the POSIX scripts on macOS/Linux and the
`.cmd` hooks on Windows CI.

## Measured context cost and benefit

Baseline measured on Claude Code **2.1.358** (2026-12-25) with the plugin as
shipped *before* this revision:

- WITH the plugin: **46 tools vs 25** without (+21 trace MCP schemas) and
  **25 vs 19 skill entries** (7 plugin skills, ~559 always-on tokens).
- Fixed first-call prefix **29,009 vs 22,114 tokens (+6,895, +31%)**; the
  SessionStart hook injected ~733–736 chars.
- Both tasks eval-pass, yet the WITH arm spent **+54% more total tokens** on
  Nokia 3310 (943,312 vs 612,345) and **+14.3% more** on Laravel p2 (234,528 vs
  205,190): the guard was in `coach` (0 denies), the nav gate let the first two
  native calls through, and an `--exclude-dir` grep slipped past the Bash
  classifier.

This revision has **not** been re-benchmarked end-to-end. It changes the
inputs: strict from the first native call, exclude-dir leak closed, one-shot
pack latches, permissions backstop, SessionStart wake-up empty when there are
no decisions (was ~735 chars), shorter hints (176/87/101 chars vs 374/230/217),
and two fewer plugin skills (7 → 5; repository skills in `skills/` still load).
`claude plugin details` now reports **Skills (5)** (~305 tok always-on vs ~559
with 7 skills), **Hooks (7 event types; 8 registrations)** as harness-only (no
model context cost), and **1 MCP server** (`trace`).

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
outside `.claude-plugin/` (context ships through hooks instead), and an icon is
optional listing metadata. `--strict` treats those warnings as errors.
