---
title: "trace-mcp on Orchestrator (AO) — Connector Setup, Lean Presets & Verification"
description: "Register trace-mcp once as an Orchestrator connector with ao connector add, verify with ao connector test, choose a lean preset, install the AO skill, and fall back between the TypeScript and Rust engines."
category: guides
updated: 2026-12-23
noindex: true
---

# trace-mcp on Orchestrator (AO)

Orchestrator (Orchestrator.inc / AO) is a local desktop app, mobile app, and `ao` CLI for running parallel coding-agent sessions. Its long-running local daemon supervises sessions and gives each new session the MCP servers registered as **connectors**. This page covers registering trace-mcp once as the `trace` connector, verifying it, keeping its context lean, and handling TypeScript/Rust engine fallback.

The integration metadata lives in [`integrations/orchestrator/`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/integrations/orchestrator/README.md), with scripts under `scripts/orchestrator-*.mjs`.

## How the integration works

- **Connectors are daemon-owned.** Trace-mcp never edits `~/.claude.json`, Codex config, `.mcp.json`, or Orchestrator's daemon store directly. Every change goes through `ao connector add|list|test|remove|enable|disable|import`.
- **One key, every new session.** Registering the connector with key `trace` gives it to every new Orchestrator session (by default, all projects). Existing sessions keep the connectors they started with — start or restart a session after adding/changing a connector.
- **Stable stdio command.** The connector runs `serve` through the version-independent trace-mcp launcher (the native `trace-mcp-launcher` binary when the install ships one, otherwise the shell/PowerShell shim):

  ```text
  ao connector add trace -- "$HOME/.trace/bin/trace" serve
  ```

  The launcher resolves Node + `dist/cli.js` (TypeScript engine) or the Rust engine at runtime, so the connector survives Node upgrades and trace-mcp upgrades. Never use a bare `trace`: on macOS `/usr/bin/trace` is Apple's system tracing tool, not trace-mcp.
- **Legacy key migration.** trace-mcp versions before TRA-611 used the key `trace-mcp`. The app MCP Clients status, `trace-mcp init`, and `scripts/orchestrator-connect.mjs connect` detect the legacy key, remove it, and register `trace` with the current launcher.
- **Native collisions.** Orchestrator skips handing a connector to a session when the harness already has its own MCP server with the same normalized name (`trace` or `trace-mcp`). Remove the native duplicate (or rename it) so the connector wins.

### Requirements

- Orchestrator installed (desktop app or CLI) with the `ao` CLI available on the machine.
- trace-mcp installed (`trace-mcp init` installs the launcher shim and app registration) and the project indexed (`trace-mcp add` or the app's indexer).
- Node.js ≥ 22 for the TypeScript engine, or a usable Rust engine binary. See [TypeScript and Rust engines](#typescript-and-rust-engines).

### How `ao` is located

`trace-mcp init` and the desktop app's MCP Clients tab resolve `ao` in this order (see `packages/app/src/shared/orchestrator.ts`):

1. `TRACE_MCP_AO_BIN` or `TRACE_MCP_AO_CLI` (when the file exists)
2. `AO_INSTALL_BIN_DIR/ao` (or `ao.exe` on Windows)
3. `~/.local/bin/ao`
4. Orchestrator host paths under `~/.ao/host`, `~/.ao/host/current/resources/daemon/ao`, `~/.ao/bin/ao`
5. `ao` on `PATH`

On Windows only `ao.exe` is resolved — not `.cmd` shims, because Node's `execFileSync` cannot spawn batch files without a shell. If `ao` is not found, install Orchestrator from [orchestrator.inc](https://orchestrator.inc) or point `TRACE_MCP_AO_BIN` at the binary.

## Install

### Desktop app or `trace-mcp init`

Both the desktop app's **MCP Clients** tab and the `trace-mcp init` CLI detect Orchestrator when the `ao` CLI is present and inspect `ao connector list --json`:

- no `trace` connector → adds `trace` with `[launcher] serve`;
- a matching `trace` connector (enabled or disabled) → reports up to date (a disabled connector is never destructively replaced);
- `node scripts/orchestrator-connect.mjs connect` re-enables a disabled connector in place, and `node scripts/orchestrator-verify.mjs` fails its `connector-enabled` check;
- a drifted `trace` connector or lingering `trace-mcp` key → removes/replaces and re-adds `trace`.

The desktop status row's `configPath` is the resolved `ao` binary; the connector list is the configuration. Why the reported pickup is `restart-session`: Orchestrator only gives connectors to sessions that start after the change.

### Manual setup

```bash
# Stable launcher installed by trace-mcp init (macOS/Linux)
ao connector add trace -- "$HOME/.trace/bin/trace" serve

# Windows
ao connector add trace -- "%USERPROFILE%\.trace\bin\trace.cmd" serve

# Instead of the shim, the launcher symlink also works (Unix)
ao connector add trace -- "$HOME/.local/bin/trace-mcp" serve
```

If using `--json` with `ao connector add`, put it **before** the `--` argument separator:

```bash
ao connector add trace --json -- "$HOME/.trace/bin/trace" serve
```

Anything after `--` is passed to trace-mcp as connector arguments. Putting `--json` after `serve` stores it as an argument (`args: ["serve", "--json"]`), which breaks initialization. The connect script below gets this right and repairs such a connector.

Project scoping (same rules as `ao connector add`):

```bash
# Only these projects
ao connector add trace --project <project-id> -- "$HOME/.trace/bin/trace" serve

# Every project except these (including projects added later)
ao connector add trace --exclude-project <project-id> -- "$HOME/.trace/bin/trace" serve
```

`--project` and `--exclude-project` cannot be combined. A single `--project` is stored as `projectId`; multiple are stored as `projectIds`. The key is fixed once created (`CONNECTOR_KEY_FIXED`) — to change a key you must remove and re-add the connector.

### Using the integration script

```bash
node scripts/orchestrator-connect.mjs status
node scripts/orchestrator-connect.mjs connect --dry-run
node scripts/orchestrator-connect.mjs connect
node scripts/orchestrator-connect.mjs connect --preset router
node scripts/orchestrator-connect.mjs connect --engine ts
node scripts/orchestrator-connect.mjs disconnect
```

`connect` resolves `ao` and the trace launcher, adds the `trace` connector with the stable launcher and `serve`, re-enables a disabled connector in place (preserving project scope and env) when no update flags are given, and by default runs `ao connector test trace` before exiting. Re-running without `--preset`/`--engine`/`--name`/`--project`/`--exclude-project` reports `already_configured` for a matching connector; passing any of those flags (on an enabled or disabled connector) re-adds it so the requested env and scope/name are applied. Every re-add (preset/engine change, scope/name change, drift repair, legacy migration) carries over the existing connector's display `name`, `projectId`/`projectIds`, and `excludedProjectIds` unless `--name`/`--project`/`--exclude-project` overrides them. Lingering legacy `trace-mcp` connectors are removed on every `connect` — even when the `trace` connector already matches or is only re-enabled — so no stale connector keeps exposing tools; a legacy connector with unexposed stored env is kept (and connect refuses) unless `--force` is given, and `--dry-run` only plans the removal.

Safety behavior: `ao connector list --json` exposes only env **names** (`envKeys`), never values. If replacing a connector would drop stored env values that the desired command does not set, `connect` refuses and asks for `--force` instead of silently discarding them; `--force` performs the remove/re-add (so `--preset`/`--engine` is actually applied) and drops those unexposed values. Use `--dry-run` to see the planned `ao connector` actions.

`disconnect` removes both `trace` and legacy `trace-mcp` connectors and is idempotent. All three commands accept `--json` and exit `0` on success, `1` on failure, `2` on usage errors.

## Verify

Fastest check:

```bash
ao connector list --json | grep -A 12 '"key": "trace"'
ao connector test trace --json
```

`ao connector test` connects, lists the tools, saves the status and tool names, and prints the `connected` connector object. If it fails, the connector's `statusDetail.step` identifies where: `reach`, `start`, `sign-in`, `initialize`, or `list tools`. Status values are `connected`, `needs_signin`, `unavailable`, `unchecked`, and `off` (when disabled; the stored `status` may still read `connected`).

Full health wrapper (combines `ao connector list`, `ao connector test`, a direct MCP `initialize` → `tools/list` → `get_preset_info` handshake, engine resolution, and skill status):

```bash
node scripts/orchestrator-verify.mjs
node scripts/orchestrator-verify.mjs --json --expect-preset minimal
node scripts/orchestrator-verify.mjs --expect-engine ts
```

Example healthy result on this machine (trace-mcp 3.48.1, Node 22, TypeScript engine):

```text
Orchestrator trace-mcp health (trace)
  ao:      /Users/nikolai/.ao/data/runtime/ao-path/.../ao
  launcher: /Users/nikolai/.trace/bin/trace (stable-launcher)
  engine:  ts (configured ts, source default)

[ok]   launcher: ...
[ok]   engine: effective=ts configured=ts source=default
[ok]   ao-cli: ...
[ok]   connector-list: key=trace enabled=true status=connected tools=11
[ok]   connector-enabled: enabled for new sessions
[ok]   connector-shape: command=/Users/nikolai/.trace/bin/trace args=["serve"]
[ok]   connector-test: connected — 11 tools listed by ao connector test
[ok]   connector-status: connected
[ok]   connector-tools: 11 tools
[ok]   mcp-handshake: initialize + tools/list via /Users/nikolai/.trace/bin/trace: 11 tools (trace 3.48.1)
[ok]   mcp-tools: 11 tools advertised
[ok]   preset: active=minimal advertised=11
[ok]   preset-tools: lookup tools present (search, get_symbol)
[ok]   ao-skill: installed at ...

HEALTHY — ...
```

`verify` exits `0` healthy, `1` unhealthy, `2` usage error. `--strict` turns warnings into failures. Useful flags: `--key <key>` to inspect a temporary connector, `--skip-connector-test` for a read-only list check, `--skip-mcp` to skip the direct handshake, `--direct-only` to verify the launcher/MCP without `ao`, `--preset <name>` to align the direct handshake with a connector `TRACE_MCP_PRESET` override, and `--expect-engine ts|rust`.

Why both checks? `ao connector test` proves Orchestrator's daemon can spawn the command with the connector's env and sees its tools. The direct handshake proves the same launcher advertises tools and reports its active preset without going through the daemon; it also catches a connector command that points at the wrong binary. If the connector has a `TRACE_MCP_PRESET` env override the two tool counts can differ — pass `--preset <name>` to align them (verify warns about the mismatch).

## Lean presets in Orchestrator

Every Orchestrator session pays for trace-mcp's advertised tool schemas. The default preset is `minimal`, which is the right default for spawned workers; `router` is the leanest option; role presets fit specific worker jobs.

| Preset | `get_preset_info` toolCount | When to use in Orchestrator |
|---|---|---|
| `router` | 0 (+ ungated meta tools; 10 advertised) | Leanest surface. Agents call `load_tools` to discover names and `batch` to dispatch any deferred tool. Best for many parallel workers or very tight context budgets. |
| `minimal` (default) | 10 (11 advertised including meta) | Recommended default. Core navigation, task context, change impact, `register_edit`, `batch`, and `load_tools` for anything deferred. The eight on-demand meta-tools are themselves deferred until `load_tools` pulls them in. |
| `state` | 11 | Agent-state tracking workflows (`trace_state_*` suite); opt-in, not a code-navigation default. |
| `review` | 24 | Code review workers. |
| `dev` | 35 | General development workers that want a couple more tools always loaded. |
| `security` | 27 | Security audit workers. |
| `design` | 17 | Design/UI-focused workers. |
| `perf` | 30 | Performance investigation workers. |
| `architecture` | 33 | Architecture/refactoring workers. |
| `standard` | 52 | Heavier; only if a worker repeatedly needs analysis tools without `load_tools`. |
| `full` | all | Avoid in Orchestrator sessions; every session pays for every schema. |

Counts come from live `get_preset_info` on trace-mcp 3.48.1; advertised counts include ungated meta tools such as `get_preset_info`, `load_tools`, `batch`, `plan_turn`, and analytics/savings tools.

### Set a preset without breaking connector detection

Connector arguments are part of the app's drift check (`["serve"]` is canonical). Pass the preset through the connector environment instead, keeping the stored command `[launcher] serve`:

```bash
# Re-add with the router preset in the connector's environment
ao connector remove trace
ao connector add trace --env TRACE_MCP_PRESET=router -- "$HOME/.trace/bin/trace" serve

# Or let the script do remove + add safely
node scripts/orchestrator-connect.mjs connect --preset router
```

`TRACE_MCP_PRESET` takes precedence over the project's `.trace-mcp.json` `tools.preset`. An unresolvable preset name falls back to `minimal` with a warning. Because `orchestrator.ts` drift checks compare only transport, command and args, a connector using `--env TRACE_MCP_PRESET=router` still reads as `up_to_date` in the app.

Alternatively set `"tools": { "preset": "router" }` in the project's `.trace-mcp.json` when you want the preset tied to a project rather than the global connector. Env wins if both are present.

Check what a session actually uses:

```bash
# Direct check through the launcher (sets TRACE_MCP_PRESET for this probe)
node scripts/orchestrator-verify.mjs --preset router --expect-preset router

# In an agent session: call get_preset_info
```

If only `batch`, `load_tools`, `get_preset_info` and meta tools are advertised, the session is on `router`; tell the agent to use `load_tools` and `batch` instead of assuming tools are missing.

## Try one-shot before spawning a worker

A bounded fix often needs no worker. An orchestrating agent that can run shell commands can try the fix first:

```bash
trace-mcp oneshot --auto --via claude --json --root <project> --task "<the brief>"
```

Exit code `0` means the fix is applied and verified in that directory. Any other code means nothing changed, so spawn the worker with the same brief. `--auto` declines unsuitable tasks without a model call. Use `--via codex` for a Codex login, and point `--root` at the checkout that should receive the change: this path creates no worktree, branch or pull request.

To make it a habit, add the command to the orchestrator's own rules (this replaces the existing text, so include it):

```bash
ao orchestrator set-config <id> --orchestrator-rules "<your rules, plus: before spawning a worker for a bounded fix, run ... first>"
```

## Agent skill and instructions

Orchestrator supports two complementary ways to teach agents to use trace-mcp.

### 1. AO skill

`scripts/orchestrator-skill.mjs install` copies the lean skill from `integrations/orchestrator/skills/trace-mcp/SKILL.md` into:

- `~/.agents/skills/trace-mcp` (Codex and other agents that read the shared skills folder)
- `~/.claude/skills/trace-mcp` when `~/.claude` exists (Claude Code)

This mirrors `ao skills install`, which installs the built-in `using-ao` skill into the same folders; Orchestrator sessions already include `using-ao`. Turn on **Settings → General → Share skills between agents** if a harness reads a different skills folder; a repo-local skill of the same name wins. Open sessions pick up skill changes on their next resume.

```bash
node scripts/orchestrator-skill.mjs install
node scripts/orchestrator-skill.mjs install --scope project --project .
node scripts/orchestrator-skill.mjs install --dir /path/to/skills-folder
node scripts/orchestrator-skill.mjs status
node scripts/orchestrator-skill.mjs uninstall
```

The installer writes a `.trace-mcp-managed` marker inside the skill folder. It refuses to overwrite a foreign `trace-mcp` skill folder unless `--force` is passed, and `uninstall` removes only folders carrying the marker. Installing or updating replaces the skill folder's contents rather than merging, so stale files from a previous or foreign folder are removed and repeated installs converge. The job does not replace any existing `~/.agents/skills/trace-mcp` you installed from the `trace-mcp` skills repository unless you pass `--force`.

The skill teaches agents to route symbol search, outlines, symbol reads, call graphs, change impact, tests, env keys, and project health through the trace connector instead of `Read`/`Grep`/`Glob`/shell search; it explains `router` (`load_tools`/`batch`) and `minimal`, `register_edit` after edits, and `remember_decision`/`query_decisions`.

### 2. Project instructions

Orchestrator does **not** automatically read a repository's `AGENTS.md` or `CLAUDE.md` unless the project config points a rules field at it. Configure instructions per role in the project settings (or **Developer mode → Project instructions**):

| Field | Applies to |
|---|---|
| `agentRules` / `agentRulesFile` | Worker sessions |
| `orchestratorRules` / `orchestratorRulesFile` | Orchestrator sessions |
| `reviewerRules` / `reviewerRulesFile` | Reviewer sessions only |

Inline and file values combine; files are repo-relative and read when a session starts (reviewer rules from the default branch, capped at 16 KiB). Reviewers never receive worker/orchestrator rules.

Print the compact instruction block from this repository:

```bash
node scripts/orchestrator-skill.mjs print-instructions
```

Paste it into the project rules field (or into `AGENTS.md` and set `agentRulesFile: "AGENTS.md"`). The block is wrapped in `<!-- trace-mcp:orchestrator:start -->` / `<!-- trace-mcp:orchestrator:end -->` markers. It reminds agents to use `batch`, `get_task_context`, `register_edit`, and `load_tools`, and what to do when trace tools are absent.

### Tool names in sessions

Orchestrator uses the connector key (`trace`) as the MCP server name and documents that the key “starts each tool name.” The exact rendered separator per harness is not documented consistently across Claude Code, Codex, OpenCode and other harnesses (for example `mcp__trace__search` vs `trace_search`). The skill and instructions therefore tell agents to match the **base tool name** (`search`, `get_outline`, `get_symbol`, `batch`, …) and call the prefixed tool actually exposed in their session.

### `ao mcp` is a different integration

`ao mcp` serves Orchestrator's own session-management tools to an outside agent (`claude mcp add orchestrator -- ao mcp`, optionally with `AO_TOKEN`). That is the reverse direction; it does not add trace-mcp to Orchestrator sessions. Use the `trace` connector above for trace-mcp.

## TypeScript and Rust engines

The connector command is always the stable launcher (`$TRACE_MCP_HOME/bin/trace`, default `~/.trace/bin/trace`) with argument `serve` — for both engines. The launcher (installed native `trace-mcp-launcher` binary, or the shell/PowerShell shim fallback) resolves the engine at runtime, so there is no separate connector or argument change when switching engines. The Rust CLI accepts `serve` (its `--stdio` flag is optional for stdio).

What the launcher routes:

- **Server invocations** — `serve`, `serve-http`, `--preset` forms (`--preset <name>`, `--preset=<name>`, `serve --preset …`) and no arguments — exec the Rust engine when the resolved engine is `rust`, or `auto` with a usable Rust binary; otherwise they exec `node dist/cli.js` exactly as the shim did. Plain `serve`/`--preset` invocations use the thin `dist/proxy.js` fast path when the daemon port (`TRACE_MCP_DAEMON_PORT`, default 3741) is already open.
- **Non-server invocations** (`init`, `clients`, `daemon`, `status`, `upgrade`, `index`, …) always delegate to the TypeScript CLI.
- **`launcher status` / `launcher path`** are handled inside the native launcher (the TypeScript CLI has no `launcher` command), so they work even when Node is missing or broken.
- **Fallback** — `engine=rust` with no usable Rust binary falls back to the TypeScript engine and records the fallback in `~/.trace/launcher.log`; every routing decision is logged there. `trace launcher status --json` reports `native`/`kind` (native binary vs shell shim vs missing/foreign), the configured `engine`, and `effectiveEngine` (what a `serve` invocation would actually exec); `trace launcher path --json` prints the canonical paths.

Engine selection precedence (mirrors `scripts/postinstall-control-plane.mjs` and the Rust launcher):

1. `TRACE_MCP_NO_RUST=1` → TypeScript (`ts`)
2. `TRACE_MCP_ENGINE` or `TRACE_ENGINE` = `ts` | `rust` | `auto` (invalid value → `ts`) → env override
3. persisted `TRACE_MCP_ENGINE` in `~/.trace/launcher.env` (packaging writes `rust` by default; `auto` is accepted as a compatibility alias)
4. default `rust`

Rust binary resolution (first usable executable wins):

- `TRACE_MCP_RUST_BIN` — diagnostic/execution override, never persisted, wins when set.
- `TRACE_MCP_RUST_CLI` (or `TRACE_RUST_CLI`) from the environment, then persisted in `launcher.env` — written by packaging when the optional `@trace-mcp/cli-<target>/bin/trace-mcp` package (or bundled `bin/trace-mcp`) is present.
- Sibling of the running launcher (`bin/trace-mcp` next to `bin/trace`) and the optional-package / bundled payload layouts rooted at `launcher.env`'s CLI path. A candidate resolving to the launcher binary itself is ignored (no self-exec recursion).
- `trace launcher status --json` reports the resolved `rustBin`, `native` (ownership sidecar match), `kind`, `installedVersion`, `engine` and `effectiveEngine`; `scripts/orchestrator-verify.mjs` also reads env + `launcher.env` and checks `TRACE_MCP_RUST_BIN`/`TRACE_MCP_RUST_CLI` itself for older TS-only installs that lack `launcher status`.

### Forcing or falling back engines in the connector

`scripts/orchestrator-connect.mjs connect --engine ...` stores the selection in the connector's env (again leaving args canonical):

| `--engine` | Connector env added | Effect |
|---|---|---|
| `ts` | `TRACE_MCP_NO_RUST=1` | Always TypeScript |
| `rust` | `TRACE_MCP_ENGINE=rust` | Use Rust binary; launcher falls back to TS if no usable binary |
| `auto` | `TRACE_MCP_ENGINE=auto` | Compatibility alias for `rust`: Rust when a usable binary exists, otherwise TS |
| omitted | none | Follows `launcher.env`/environment, which default to `rust` |

Fallback cases:

- **Rust requested but binary missing:** the connector still starts on TypeScript (launcher/verify reports `fallback: true`, and the native launcher logs the missing-binary fallback to `launcher.log`). Install the optional Rust package, point `TRACE_MCP_RUST_BIN`/`TRACE_MCP_RUST_CLI` at a binary, or run `connect --engine ts` to make the choice explicit.
- **No stable launcher:** `scripts/orchestrator-connect.mjs` falls back to `TRACE_MCP_RUST_BIN`, a `launcher.env` Rust binary, or a `trace-mcp` executable on `PATH` (reported as `rust-fallback`/PATH). The desktop app compares against the launcher shim path, so it may report command drift until `trace-mcp init` restores the launcher; `verify` still tests the working command.
- **Broken Node/TS runtime:** restore `trace-mcp init` or force the Rust engine (`--engine rust`, or `TRACE_MCP_ENGINE=rust`); the verify script checks the Rust binary exists before claiming the Rust engine is effective.

Engine API caveat: the connector itself is unchanged, so reconnect is not required when switching engines via `launcher.env`, only when changing connector-level `--env` flags.

## Troubleshooting

| Symptom | Likely cause | Fix |
|---|---|---|
| `Orchestrator CLI (ao) not found` | Orchestrator not installed or `ao` outside known paths | Install Orchestrator; set `TRACE_MCP_AO_BIN=/path/to/ao`; confirm `ao version`. |
| `ao connector test trace` fails at `initialize` with `EOF` / connection closed | Wrong command (often bare `trace` = macOS `/usr/bin/trace`), or `--json` stored after `--` in `args` | `ao connector list --json` and check `command`/`args`. Re-add with `"$HOME/.trace/bin/trace" serve`; `node scripts/orchestrator-connect.mjs connect` repairs drift when no stored env values would be lost. |
| `CONNECTOR_KEY_EXISTS` | A connector with key `trace` already exists (possibly disabled) | `node scripts/orchestrator-connect.mjs connect` (enables/replaces in place), or `ao connector remove trace` then re-add. Keys cannot be renamed. |
| Connector status is `stale` with `legacy-key` | Old `trace-mcp` connector still present | Run `trace-mcp init` or `node scripts/orchestrator-connect.mjs connect`; it removes `trace-mcp` and keeps `trace`. |
| Connector list says `status: connected` but new sessions don't get trace | Connector is disabled (`enabled: false`, shown as `off`), project-scoped out, or a native `trace`/`trace-mcp` MCP entry shadows it | `ao connector enable trace` or the connect script; check `projectIds`/`excludedProjectIds`; remove/rename the native harness MCP server; start a new/restarted session. `orchestrator-verify` reports a failed `connector-enabled` check for a disabled connector. |
| Current session lacks trace tools after adding the connector | Orchestrator only gives connectors to sessions that start after the change | Start a new session or restart the agent session. In a Chat session, `connector_list` shows which connectors this session started with (`inThisSession`). |
| Connector test fails at `start` | Launcher missing, not executable, or daemon environment can't spawn it | Check `ls -l "$HOME/.trace/bin/trace"`, run `"$HOME/.trace/bin/trace" --version`, `tail ~/.trace/launcher.log`, re-run `trace-mcp init`. |
| Connector test fails at `list tools` | Server starts but `serve` errors before MCP response | Run the command manually with `TRACE_MCP_NO_DAEMON=1` and watch stderr; check Node version ≥ 22, `launcher.env` paths, recent `~/.trace` logs; try `node scripts/orchestrator-verify.mjs --json`. |
| `ao connector test` reports `needs_signin` | Connector was registered as an HTTP/OAuth server rather than local stdio | Remove and re-add as stdio: `ao connector remove trace && ao connector add trace -- "$HOME/.trace/bin/trace" serve`. Sign-in is not used for stdio connectors. |
| Tools are missing in a session | A lean preset is active; deferred tools are not advertised | Call `get_preset_info`; on `router`, call `load_tools` and invoke via `batch`; on any preset deferred tools are one `load_tools` call away. Do not switch to `full` just to find a tool. |
| Verify warns preset is `standard`/`full` | Heavier preset than recommended | `node scripts/orchestrator-connect.mjs connect --preset minimal` (or `--preset router`); the connector args stay canonical. |
| `connect` refuses to replace the connector (`stored env values ...`) | Connector has env names not provided by the desired command; `ao connector list` never exposes env values, so replacing could drop secrets | Keep the connector and edit it in Settings → Connectors, or re-run with `--force` if losing those values is acceptable. |
| Connector works in `ao connector test` but direct verify handshake shows a different preset/count | Connector has `--env TRACE_MCP_PRESET=...`; the direct handshake doesn't see daemon-stored values | Re-run `node scripts/orchestrator-verify.mjs --preset <connector-preset> --expect-preset <connector-preset>`. |
| Rust engine requested but verify shows `fallback: true` or `effective=ts` | No usable Rust binary found at `TRACE_MCP_RUST_BIN` / `launcher.env` / optional package | Install the optional Rust package, set `TRACE_MCP_RUST_BIN`, or force `--engine ts`. Never set `TRACE_MCP_ENGINE=rust` without a binary. |
| `trace launcher status --json` prints `unknown option '--json'` | Installed build is the TypeScript CLI (3.48.1) without the Rust-only launcher diagnostic command | Use `node scripts/orchestrator-verify.mjs` for engine and connector checks; the Rust CLI supports `trace launcher status --json`. |
| Windows connector fails to launch | `ao`/launcher path wrong or `.cmd` invoked without a shell | Use `%USERPROFILE%\.trace\bin\trace.cmd` for the connector (Orchestrator's Go daemon spawns it directly); the Node app/scripts resolve `ao.exe` and avoid `.cmd` shims. |
| Orchestrator's Chat/OpenCode session doesn't receive connectors | Some terminal/bridged harnesses don't receive Orchestrator project connectors (verified source gaps for OpenCode terminal and bridged Chat) | Prefer Chat sessions; verify `connector_list` in that harness; as a fallback configure trace-mcp in the harness's own MCP config (`trace-mcp init`). |

### Security notes

- The default trace connector is a local stdio command with no auth, no URL, and no secrets. Do not put tokens in connector arguments; use `--env` if a future connector needs them.
- Orchestrator API/list output exposes only env/header **names** (`envKeys`, `headerKeys`), not values. Stored connector values live in the daemon's data file (`mcp-connectors.json`, mode `0600` per Orchestrator source) — treat that file as sensitive.
- The integration scripts never print `launcher.env` values, env values, or connector secrets. `verify --json` reports paths, tool names, preset names, and counts only.
- Never paste tokens into a chat session; use Settings → Connectors or `ao connector connect <key>` for auth flows.

## Reference

- Integrations package: [`integrations/orchestrator/`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/integrations/orchestrator/README.md)
- Scripts: `scripts/orchestrator-connect.mjs`, `scripts/orchestrator-verify.mjs`, `scripts/orchestrator-skill.mjs`
- Launcher engine selection and packaging: [`docs/rust-wp-k-clients-launcher.md`](../rust-wp-k-clients-launcher.md)
- trace-mcp client configuration: [`docs/configuration.md`](../configuration.md#supported-mcp-clients)
- Orchestrator docs: [docs.orchestrator.inc](https://docs.orchestrator.inc/), [CLI commands](https://docs.orchestrator.inc/cli/commands/), [Configuration / project instructions](https://docs.orchestrator.inc/configuration/), [OrchestratorInc/agent-orchestrator](https://github.com/OrchestratorInc/agent-orchestrator)
- Orchestrator connector guide (`ao` built-in skill): [`.opencode/skills/using-ao/commands/connector.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/.opencode/skills/using-ao/commands/connector.md), also installed at `~/.ao/data/skills/using-ao/commands/connector.md`; [upstream copy](https://github.com/OrchestratorInc/agent-orchestrator/blob/main/backend/internal/skillassets/using-ao/commands/connector.md)
