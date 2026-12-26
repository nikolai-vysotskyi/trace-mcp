---
title: "Claude Code plugin — install, hooks, and context budget"
description: "Install the trace-mcp Claude Code plugin, understand its forcing guard, one-shot pack flow, and permissions backstop, and reproduce its measured token and context costs."
updated: 2026-12-26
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
  The manifest marks the server `alwaysLoad: false`: when Claude Code tool
  search is active the 18 trace schemas are deferred behind it (eager surface
  ~25 native tools instead of 46); without tool search they load as before.
- **8 hook registrations across 7 lifecycle events** (harness-only, no model
  context cost at startup):
  - `SessionStart` (`startup|resume|clear|compact|fork`) — active decisions
    only (at most 5, one line each) plus a one-line routing hint. When there
    are no decisions the shared hook emits nothing; the old ~735-char empty
    wake-up block (project, "0 decisions", memory counters, tip) is gone.
  - `UserPromptSubmit` — decision-memory matches, the guard v2 signal for
    relationship questions ("who calls", "what breaks", "which tests"), and the
    one-shot flow state: a soft pack budget (4000 for a clear edit prompt,
    8000 otherwise) and reset of the previous prompt's latches. The edit-intent
    heuristic never gates tools.
  - `PreToolUse`
    (`Read|Grep|Glob|Bash|Agent|Task|Write|Edit|MultiEdit|NotebookEdit|WebFetch|WebSearch|mcp__…`)
    — routes native code exploration through the shared guard, protects
    `.trace-mcp/` state from agent edits, rewrites `get_task_context` pack
    budgets, and enforces the one-shot latches.
  - `PostToolUse` (`Edit|Write|MultiEdit`) — reindexes edited source files.
  - `PostToolUse` (`mcp__plugin_trace-mcp_trace__.*|mcp__trace__.*|mcp__trace-mcp__.*`)
    — records a delivered task pack (`packId`) and an applied `verify_patch`
    (`ok:true` + `applied:true`) in the guard's per-session state dir.
  - `PreCompact` (`manual|auto`) — converts the session snapshot to plain text
    (Claude Code discards PreCompact `systemMessage`) and adds a
    post-compaction reminder.
  - `Stop` — detached session mining and analytics sync.
  - `SessionEnd` — per-session guard-state cleanup and journal marker.
- **No plugin-local skills or commands.** The `project-guide` skill and
  `/trace-mcp:quality` command were removed to trim the always-on skill
  surface; the routing hint and guard messages carry the workflow. The
  repository's own `skills/` directory (`trace-mcp`, `trace-mcp-codemod`,
  `trace-mcp-pre-commit`, `trace-mcp-refactoring`, `trace-guide`) still loads
  because the repository root is the official plugin root.
- **Permissions backstop fragment** — `.claude-plugin/settings.fragment.json`
  ships the `permissions.deny` rules for plugin-only installs; `trace-mcp init`
  / `setup-hooks` merges the same list into the client settings (and removes it
  on uninstall).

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

## Forcing defaults (Claude Code 2.1.358)

A 2026-12-25 benchmark showed the plugin as shipped saved tokens on one repo
but cost tokens on another: a fresh install ran the guard in `coach` (zero
`deny` decisions), the navigation gate let the first two native calls through,
and a `grep -rn … . --exclude-dir=.git` command slipped past the Bash
classifier. The defaults are now:

- **Enforcing from registration.** A fresh project is pinned to
  `.trace-mcp/guard-mode` = `strict`; registration never seeds `coach` or an
  install date. `coach`/`off` remain explicit choices, and the automatic
  degrade (5 denies / 5 min with no consultation markers) still works.
- **First native call denied.** `TRACE_MCP_GUARD_NAV_MIN` defaults to `1`
  instead of `3`; set `TRACE_MCP_GUARD_NAV_MIN=3` to restore the measured
  light-question streak gate. Relationship prompts still force routing from
  the first call.
- **No `--exclude-dir` leak.** `--exclude-dir` / `--exclude` / `--exclude-from`
  arguments are stripped before the Bash classifier runs, and a recursive
  `grep`/`rg`/`ag` over `.` or `./` counts as code exploration even with no
  source-dir token or file extension. Commands whose operands are only
  non-code extensions (`.md`, `.json`, `.yaml`, `.toml`, `.txt`, …) or live
  under `docs/`/`config/` stay allowed (`find . -name "*.md"`,
  `grep 'TODO' docs/`, `cat config/app.yaml`, `cat templates/page.yaml`); a
  source-dir or repo-root scan restricted by a positive non-code
  `--include`/`-g` glob (`grep -rn key src/ --include="*.json"`,
  `grep -rn TODO . --include="*.md"`) is allowed, while a scan still covering
  code (`grep -rn foo src/ README.md`, `rg -n foo . -g "!*.md"`) is denied.
- **Guard state is read-only.** PreToolUse blocks `Write`/`Edit`/
  `MultiEdit`/`NotebookEdit` under `.trace-mcp/`, and Bash blocks shell writes
  to `.trace-mcp/guard-mode` / `install-date`.
- **One-shot pack flow (classification-independent).** `get_task_context(mode:"pack")`
  gets the per-prompt soft `token_budget`: 4000 when the prompt is a clear edit
  (no `NO_CHANGE` instruction and either it starts after an optional
  please/polite prefix with an imperative edit verb, or it is a short
  <=140-char non-question prompt containing an edit verb at word boundaries),
  8000 otherwise; markdown is forced to JSON so the response carries
  `packId`. The server's pack `mode` is deliberately ignored (it comes from
  `classify_intent`, not an edit-request classifier). There is no answer/edit
  pack kind: after a pack is delivered the guard blocks every tool except
  `verify_patch` with one unified note — "If the task is a question, answer
  now from the pack with no further tool calls. If it needs code changes, call
  `verify_patch({pack_id, patch, apply_on_pass:true})` now; no other tool
  calls." `verify_patch` stays allowed for both kinds, so an explanation
  prompt (`explain how add and delete files work`, `explain the create and
  update methods`, `explain the flow, fix the crash`) is budgeted as an answer
  (8000) and never locked out of a real edit, while `fix the crash`,
  `add tests for X` and `update the config` get 4000. After `verify_patch`
  returns top-level `ok:true` + `applied:true` (nested per-check `ok` values
  are ignored), only a corrective `verify_patch` may run. A new user prompt
  resets the latches.

## Host permissions backstop (strict opt-in)

The hook is the message-rich layer; Claude Code's own `permissions.deny` is the
optional hard layer that survives hook failure. Because static host denies
ignore `GUARD_MODE=coach/off`, `TRACE_MCP_ENFORCE=advisory/off` and
`TRACE_MCP_GUARD_OFF=1`, they are installed only on an explicit strict tier:
`trace-mcp setup-hooks --strict` (or `--enforce strict`). Automatic refresh
paths (`trace-mcp init`, `trace-mcp upgrade`, the post-update hook refresh) pass
no tier and preserve both the rules and the ownership record. An explicit
non-strict tier (`setup-hooks --enforce advisory|off`) withdraws rules a
previous strict install added.

The strict backstop is 56 rules, merged next to the guard hook:

- `Read(**/*.<ext>)` for 25 code extensions (ts, tsx, js, jsx, mjs, cjs, py,
  pyi, go, rs, java, kt, kts, rb, php, cs, cpp, c, h, hpp, swift, scala, vue,
  svelte, astro);
- `Read(**/<dir>/**)` for 29 source directories (src, lib, packages, apps, app,
  server, client, pkg, internal, modules, services, pipelines, cmd, tests, test,
  specs, spec, features, feature, routes, database, templates, migrations,
  bootstrap, public, traits, entities, domain, infra);
- `Edit(**/.trace-mcp/**)`, `Write(**/.trace-mcp/**)`.

There are deliberately no static `Bash(...)` denies: they are path-unaware and
would block the documented non-code reads (`cat package.json`, `grep docs/`,
`find . -name "*.md"`). The Bash layer stays the guard hook, whose classifier
strips `--exclude-dir` options and exempts commands whose operands are only
non-code extensions (`.md`, `.json`, `.yaml`, `.toml`, `.txt`, …) or live under
`docs/`/`config/`. Docs/config reads stay allowed under the Read denies too.

trace-mcp records exactly which rules it added in
`~/.claude/hooks/trace-mcp-guard.permissions.json` (keyed by settings file).
Uninstall removes only recorded rules, so a user's pre-existing identical rule
survives; with no record (hook never installed) permissions are untouched.
`.claude-plugin/settings.fragment.json` carries the same 56-rule list for
plugin-only installs (copy it into `~/.claude/settings.json` or
`.claude/settings.local.json`). Caveats: a `Read` deny short-circuits the
PreToolUse hook for that Read, so the model sees the generic permission message
instead of the guard's routing guidance; `Read(**/<dir>/**)` also blocks
non-code files inside source dirs (e.g. `src/**/*.md`); interpreters
(`python3 -c`, `node -e`) and other read commands are left to the guard's
classifier. Use `TRACE_MCP_GUARD_MODE` / `TRACE_MCP_ENFORCE` env or the app to
change modes instead of editing `.trace-mcp/guard-mode`.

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
  `TRACE_MCP_USER_PROMPT_OFF=1`, `TRACE_MCP_PACK_LATCH_OFF=1`,
  `TRACE_MCP_STOP_OFF=1`, `TRACE_MCP_SESSION_END_OFF=1`. Set them in the
  environment Claude Code inherits (shell profile or Claude Code settings
  `env`).
- Guard knobs: `TRACE_MCP_GUARD_NAV_MIN=3` restores the old light-question
  streak gate (default 1: deny from the first native navigation call);
  `TRACE_MCP_GUARD_MODE=coach|off` is the explicit non-enforcing mode
  (registration itself always pins a fresh project to `strict`).

## Layout and path rules

The repository root is the plugin root; the manifest is
`.claude-plugin/plugin.json`. Component paths are explicit so everything lives
inside the plugin directory:

- `.claude-plugin/hooks/hooks.json` is referenced by the manifest `hooks` field;
  plugin-local wrappers are in `.claude-plugin/hooks/`.
- Shared hook scripts remain in `hooks/` and are invoked as
  `${CLAUDE_PLUGIN_ROOT}/hooks/<script>.sh` — including the new
  `hooks/trace-mcp-pack-latch.sh` PostToolUse latch.
- The manifest no longer declares `skills` or `commands` (the two plugin-local
  entries were removed to trim the always-on surface); it keeps the `trace` MCP
  server inline. `.claude-plugin/settings.fragment.json` carries the optional
  permissions backstop for plugin-only installs.

This avoids the old `../hooks` path escaping the plugin root, which breaks when
Claude Code copies a marketplace plugin into its cache.

## Measured cost and benefit

Baseline measured on Claude Code **2.1.358** (2026-12-25) with the plugin as
shipped *before* this revision — the forcing changes below have **not** been
re-benchmarked end-to-end yet, so treat that run as the "before" column:

- WITH the plugin, `system/init.tools` exposed **46 tools vs 25** without
  (+21 trace MCP tool schemas: 18 trace + 3 MCP-resource tools) and **25 vs 19
  skill entries** (7 plugin skills, ~559 always-on tokens).
- The fixed first-call prefix was **29,009 vs 22,114 tokens (+6,895, +31%)**:
  MCP schemas plus the plugin's skills, routing instructions and the ~733–736
  char SessionStart wake-up text.
- Two tasks, both eval-pass: the WITH arm spent **+54% more total tokens** on
  Nokia 3310 (943,312 vs 612,345) and **+14.3% more** on Laravel p2 (234,528 vs
  205,190). The guard ran in `coach` (0 denies), the first two native calls were
  free under the old nav gate, and `grep … . --exclude-dir=.git` slipped past
  the Bash classifier — so the plugin paid its prefix tax and still did not
  route the model.

This revision changes the inputs to those numbers: strict from the first native
call (nav min 1), the exclude-dir leak closed, one-shot pack latches, the
strict-only permissions backstop, an empty SessionStart wake-up when there are no decisions
(was ~735 chars), shorter hints (SessionStart hint 176 chars vs 374, reminder
87 vs 230, fallback 101 vs 217), and two fewer plugin skills (7 → 5; the five
repository-root skills still load because the repository root is the plugin
root). `claude plugin details` now reports Skills (5) at ~305 tokens always-on
(was 7 skills, ~559 in the benchmark harness) and Hooks (7 event types; 8
registrations). The trace server's own schema surface (18 tools on the
`claude-code` profile) is unchanged.

Reproduce with Claude Code **2.1.358**:

```bash
claude plugin validate . --json
claude plugin validate .claude-plugin/plugin.json --json
claude plugin details trace-mcp@trace-mcp
```

- **Hooks (8 registrations, 7 events)** are harness-only: `claude plugin
  details` reports no model context cost. The MCP server shows as `trace`;
  schemas are resolved at runtime and not counted by `details`.
- **Repo-level routing payoff** (these are measurements of trace-mcp responses,
  not of the plugin wrappers): measured payloads used **67.4% fewer tokens
  across 18,329 tool calls** (measured side real; baseline estimated), and the
  PR review context benchmark measured **86.9% fewer input tokens to review a
  pull request** — median across 60 merged PRs in 6 repositories. Both are
  reported with their method in the linked pages.

Context-quality wins that are not token counts: PreCompact now actually
delivers the session snapshot into compaction instructions instead of writing a
`systemMessage` that Claude Code discards; the guard denies native code
exploration from the first call (and from the first call of a relationship
question via the guard v2 signal); the one-shot pack flow stops the model after
a delivered pack / applied `verify_patch`; and `PostToolUse` reindexing keeps
the graph fresh after edits.

## Validation and troubleshooting

```bash
claude plugin validate . --json
claude plugin validate . --strict --json     # see known warnings below
claude plugin details trace-mcp@trace-mcp
claude --debug-file /tmp/claude-hooks.log    # hook errors and timings
```

Known non-blocking warnings on `--strict`: the repository-root `CLAUDE.md` is
not loaded as plugin project context (instructions ship via hooks), and an
icon is optional listing metadata. Neither affects hook loading or tool
availability. On Windows, hook commands use `bash`; Claude Code uses Git Bash
when available, otherwise use `trace-mcp init`, which installs the native
`.cmd`/PowerShell hooks (`hooks/trace-mcp-guard.cmd`,
`hooks/trace-mcp-user-prompt-submit.cmd`, `hooks/trace-mcp-pack-latch.cmd`,
and the lifecycle hooks). The Windows `.cmd` hooks implement the forcing
defaults and one-shot flow: `.trace-mcp/guard-mode` resolution (strict default,
coach 7-day expiry, off), `TRACE_MCP_GUARD_NAV_MIN` default 1, the pack budget
rewrite, the post-pack/post-verify latches, Write/Edit guard-state protection,
and the UserPromptSubmit latch reset + `.edit-intent`/`.pack-budget` write.
They do not yet have full POSIX parity: the `--exclude-dir`-aware Bash
classifier, the heartbeat/consultation-marker fallback, linked-worktree
handling, and the PowerShell worktree/stall checks remain POSIX-only. The
shared hook contract is covered by POSIX tests on macOS/Linux and Windows
`.cmd` tests on Windows CI.

Troubleshooting forcing: run `claude --debug-file /tmp/claude-hooks.log` to see
hook decisions. A model that suddenly sees bare `Permission to use Bash…` /
`File is in a directory that is denied…` errors is hitting the host
`permissions.deny` backstop (expected); if trace-mcp is unreachable the guard
falls back to allow-with-warning and the deny rules remain. `--bare` /
`--safe-mode` skip plugin hooks, and `--restricted` ignores user/project/local
settings — use managed settings when you need policy that survives those.
