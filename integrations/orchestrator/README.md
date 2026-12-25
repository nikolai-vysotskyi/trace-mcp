# trace-mcp on Orchestrator (AO)

Orchestrator gives every new agent session the MCP servers you register as **connectors**. This directory is the Orchestrator-specific integration for trace-mcp: one connector key (`trace`), a stable launcher command, a lean preset recommendation, an AO-tailored skill, an instructions template, and health-check/connect scripts.

See the user guide at [`docs/clients/orchestrator.md`](../../docs/clients/orchestrator.md).

## What is in this directory

| Path | Purpose |
|---|---|
| `manifest.json` | Machine-readable integration metadata: connector key/args, launcher paths, presets, engine env vars, skill/instructions locations. Read by the scripts and tests. |
| `lib.mjs` | Dependency-free helpers shared by `scripts/orchestrator-*.mjs`: `ao`/launcher discovery, connector list parsing, engine resolution, AO CLI wrappers, skill installation. |
| `skills/trace-mcp/SKILL.md` | Lean AO skill teaching agents to route code exploration through the trace connector instead of `Read`/`Grep`/`Glob`/shell search. |
| `instructions/AGENTS.template.md` | Copy-paste instruction block for Orchestrator project rules (`agentRulesFile` / `orchestratorRulesFile` / `reviewerRulesFile`) or `AGENTS.md`. |
| `tests/lib.test.mjs` | `node --test` unit tests for discovery, connector matching and engine resolution. |

## Quick start

```bash
# 1. Register trace-mcp once with Orchestrator (uses the stable launcher shim)
ao connector add trace -- "$HOME/.trace/bin/trace" serve

# 2. Or let the integration script detect the launcher and verify the result
node scripts/orchestrator-connect.mjs connect

# 3. Confirm the daemon can connect, list tools and report the active preset
node scripts/orchestrator-verify.mjs
```

`trace-mcp init` and the desktop app's **MCP Clients** tab also support Orchestrator: they detect the `ao` CLI, check `ao connector list --json` for a matching `trace` connector, migrate the legacy `trace-mcp` key, and report drift (including a disabled connector) through `packages/app/src/shared/orchestrator.ts`.

## Lean preset guidance

The default trace-mcp preset is `minimal` (preset table count 20; 29 advertised tools including ungated meta tools on a live install). That is the recommended surface for Orchestrator sessions. `registered_tools` from `get_preset_info` can vary between direct stdio and the daemon proxy; use the advertised `tools/list` count and `active_preset` as the source of truth.

- **`minimal` (default)** — best default: core navigation, context, change impact, decisions and `batch`/`load_tools` for escalation.
- **`router`** — leanest surface (10 advertised tools): `batch` dispatches any deferred tool by name and `load_tools` lists the catalog. Good for large multi-worker setups where every session's context counts.
- **Role presets** (`review`, `dev`, `security`, `design`, `perf`, `architecture`) — opt into a role-specific surface when the worker's job is known.
- Avoid `full` (all tools) unless a session genuinely needs every schema; `standard` is also heavier than needed for spawned workers.

Set the preset without changing the canonical connector arguments by adding an env value to the connector:

```bash
ao connector remove trace
ao connector add trace --env TRACE_MCP_PRESET=router -- "$HOME/.trace/bin/trace" serve
```

`node scripts/orchestrator-connect.mjs connect --preset router` does this for you. Because the preset travels in `TRACE_MCP_PRESET`, the stored command stays `serve` and the desktop app still sees the connector as up to date.

## Agent skill and instructions

Orchestrator sessions already know how to use the `ao` CLI; this integration adds trace-mcp routing guidance in the two ways Orchestrator supports:

1. **Skill** — install the AO-tailored `trace-mcp` skill where Orchestrator sessions look for skills (`~/.agents/skills` and `~/.claude/skills` when present):

   ```bash
   node scripts/orchestrator-skill.mjs install
   # project-local instead:
   node scripts/orchestrator-skill.mjs install --scope project --project .
   ```

   Enable **Settings → General → Share skills between agents** if your harness reads another skills folder. The installer refuses to overwrite a foreign `trace-mcp` skill folder unless `--force` is passed.

2. **Instructions** — Orchestrator does not automatically read `AGENTS.md` unless the project points a rules field at it. Copy `instructions/AGENTS.template.md` into the project's `AGENTS.md` (or a dedicated rules file) and set `agentRulesFile` / `orchestratorRulesFile` / `reviewerRulesFile` in project settings, or paste the block into **Developer mode → Project instructions**. `node scripts/orchestrator-skill.mjs print-instructions` prints the block.

## Fallback TS / Rust engine support

The connector invokes the stable launcher (`$TRACE_MCP_HOME/bin/trace`, default `~/.trace/bin/trace`), not a versioned `dist/cli.js` path. The launcher resolves the TypeScript engine (Node + built CLI) or delegates to the Rust engine according to:

1. `TRACE_MCP_NO_RUST=1` → TypeScript
2. `TRACE_MCP_ENGINE` / `TRACE_ENGINE` (`ts`, `rust`, `auto`; invalid → `ts`)
3. persisted `TRACE_MCP_ENGINE` in `~/.trace/launcher.env`
4. default `rust` (`auto` is a compatibility alias for `rust`)

`scripts/orchestrator-verify.mjs` reports the requested, effective and fallback engine and checks the Rust binary path when one is selected (`TRACE_MCP_RUST_BIN`, or `TRACE_MCP_RUST_CLI` from `launcher.env`). `scripts/orchestrator-connect.mjs --engine ts` adds `TRACE_MCP_NO_RUST=1` to the connector env; `--engine rust` adds `TRACE_MCP_ENGINE=rust`; `auto` writes `TRACE_MCP_ENGINE=auto` (same resolution as `rust`); omitting `--engine` leaves the launcher default, which is now Rust. If the stable launcher is missing, both scripts can fall back to a Rust binary or a `trace-mcp` executable on `PATH` — never a bare `trace` (on macOS `/usr/bin/trace` is Apple's system tracing tool, not trace-mcp).

## Scripts

All scripts are dependency-free Node ESM, honor `TRACE_MCP_AO_BIN`/`TRACE_MCP_AO_CLI`/`AO_INSTALL_BIN_DIR` for the `ao` CLI and `TRACE_MCP_HOME`/`HOME` for trace-mcp state, and accept `--json`.

| Script | Commands | What it does |
|---|---|---|
| `scripts/orchestrator-connect.mjs` | `status`, `connect`, `disconnect` | Detect `ao` and the trace launcher; idempotently add/enable/remove the `trace` connector (and legacy `trace-mcp`); supports `--dry-run`, `--preset`, `--engine`, `--project`, `--exclude-project`, `--force`, `--no-test`. |
| `scripts/orchestrator-verify.mjs` | (default verify) | Health/test wrapper over `ao connector list --json` and `ao connector test <key> --json`, plus a direct MCP `initialize`/`tools/list`/`get_preset_info` handshake and engine check. Exit `0` healthy, `1` failed, `2` usage. |
| `scripts/orchestrator-skill.mjs` | `install`, `uninstall`, `status`, `print-instructions` | Installs the AO skill into user/project skills folders with ownership tracking, or prints the instructions block. |

## Tests

```bash
node --test integrations/orchestrator/tests/lib.test.mjs
```

## Troubleshooting

See the troubleshooting section of [`docs/clients/orchestrator.md`](../../docs/clients/orchestrator.md#troubleshooting). Common quick checks:

```bash
ao connector list --json | grep -A 12 '"key": "trace"'
ao connector test trace --json
node scripts/orchestrator-verify.mjs --json
~/.trace/bin/trace --version
cat ~/.trace/launcher.env
```
