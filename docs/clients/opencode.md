---
title: "OpenCode + trace-mcp: Plugin, MCP Setup and Tool Routing"
description: "Install trace-mcp in OpenCode (v1 and v2): auto-registered MCP server with the minimal preset, hidden native tools, permissions backstop, post-pack stop gate, pack budget rewrite and compaction guidance."
updated: 2026-12-26
noindex: true
---

# trace-mcp for OpenCode

A real OpenCode integration in [`integrations/opencode/`](https://github.com/nikolai-vysotskyi/trace-mcp/tree/master/integrations/opencode) that:

- **Registers the trace MCP server** as `trace` with the lean preset
  (`trace-mcp serve --preset minimal`) — no manual config editing.
- **Routes code exploration to trace tools** through a slim instructions file
  (~195 B), a `trace-mcp` skill asset, and two commands (`trace-context`,
  `trace-impact`). The v2 install skips the skills catalog to keep prompts lean.
- **Keeps the first prompt lean** — the v2 plugin removes 22 native file tools
  from the model catalog via `context.tool.transform`, and the installer
  appends a 53-rule host `permissions` backstop denying native read/edit on
  source code (removed again on uninstall).
- **Defaults code changes to a one-shot delegated flow** — one
  `get_task_context(mode:"pack")` call (budget auto-rewritten to 4000 for small
  single-file edits, 8000 otherwise), one complete patch via `verify_patch`
  with isolated checks, and apply on pass (no exploratory read/edit loops).
- **Guards native `read` / `grep` / `glob` / `list` / `bash` exploration** with
  OpenCode plugin hooks: hard routing (default `navigationMin: 1`) or an
  immediate relationship question resolves to a block whose message names the
  trace tool to call. After a pack, only the final answer (no tool calls) or
  `verify_patch` is allowed for both question and edit prompts; after an applied
  `verify_patch`, all further tools are blocked. `.env` reads are always routed to
  `trace_get_env_vars`.
- **Guides compaction** with routing guidance plus the live trace-mcp snapshot
  when it is fresh (under 10 minutes).
- **Installs, verifies and uninstalls** with a zero-dependency Node script that
  supports both OpenCode 1.x and 2.x config formats.

## Install

Requires Node.js >= 22.18 (for type stripping and the installer) and
`trace-mcp` on `PATH` (or pass `--bin <path>`).

```bash
# Global (default): ~/.config/opencode/opencode.json
#                    + ~/.config/opencode/trace-mcp/{plugin,instructions,skills,commands}
node integrations/opencode/scripts/install.mjs install

# Project-local: <project>/opencode.json + <project>/.opencode/trace-mcp/
node integrations/opencode/scripts/install.mjs install --project /path/to/repo

# Preview / custom preset / absolute binary
node integrations/opencode/scripts/install.mjs install --dry-run
node integrations/opencode/scripts/install.mjs install --preset router --bin /abs/path/to/trace-mcp
```

The installer copies the integration into a self-contained directory and merges
the config idempotently (keeping a one-time backup `opencode.json.trace-mcp.bak`).
Other MCP servers, unrelated keys and an explicit user `--preset` are preserved.
Re-running is a no-op.

Verify without starting OpenCode:

```bash
node integrations/opencode/scripts/install.mjs verify
node integrations/opencode/scripts/install.mjs verify --json
node integrations/opencode/scripts/install.mjs verify --live   # also runs `opencode mcp/plugin list --standalone` + `debug config --standalone`
```

Reproduce the live check against a private server in a temp HOME (your config
and background OpenCode service are never touched):

```bash
node integrations/opencode/scripts/live-verify.mjs --opencode /path/to/opencode
```

Uninstall:

```bash
node integrations/opencode/scripts/install.mjs uninstall
```

## What the installer writes

Format is auto-detected (`--format auto`): OpenCode 2.x gets the native v2 shape;
OpenCode 1.x or a config with `plugin` / flat `mcp.<name>` entries keeps the v1
shape. Force with `--format v1|v2`.

**OpenCode 2.x (`v2`)**

```jsonc
{
  "mcp": {
    "servers": {
      "trace": {
        "type": "local",
        "command": ["trace-mcp", "serve", "--preset", "minimal"],
        "disabled": false
      }
    }
  },
  "instructions": ["/Users/you/.config/opencode/trace-mcp/instructions/trace-mcp.md"],
  // 53 host backstop rules: read/edit deny on 25 code extensions, .env read
  // deny, .env.example read allow. No "skills" key — the catalog is skipped in v2.
  "permissions": [
    { "action": "read", "resource": "*.php", "effect": "deny" },
    { "action": "edit", "resource": "*.php", "effect": "deny" }
  ],
  "plugins": [
    {
      "package": "/Users/you/.config/opencode/trace-mcp/plugin",
      "options": {
        "preset": "minimal",
        "bin": "trace-mcp",
        "guardOptions": { "stopAfterPack": true, "allowTargetedReads": false }
      }
    }
  ]
}
```

The v2 installer appends the full permission set once at the end of any existing
`permissions` array (a later rule wins) and removes only its own rules on
uninstall, leaving user rules intact. `verify` also checks
`permissions.code_ext`. The v2 install skips the skills catalog because it costs
prompt tokens on every request; the skill asset is still copied for v1 use.

**OpenCode 1.x (`v1`)**

```jsonc
{
  "mcp": {
    "trace": {
      "type": "local",
      "command": ["trace-mcp", "serve", "--preset", "minimal"],
      "enabled": true
    }
  },
  "instructions": ["/Users/you/.config/opencode/trace-mcp/instructions/trace-mcp.md"],
  "skills": { "paths": ["/Users/you/.config/opencode/trace-mcp/skills"] },
  "plugin": ["/Users/you/.config/opencode/trace-mcp/plugin/trace-mcp.ts"]
}
```

Command files land in `~/.config/opencode/commands/` (or
`<project>/.opencode/commands/`): `trace-context.md` and `trace-impact.md`.

The v2 entry omits `codemode`, so OpenCode 2.x uses **Code Mode**: one
`execute` tool instead of all MCP tool schemas in the first prompt. Calls use
`tools.trace.<tool>(args)` inside `execute` (for example
`tools.trace.get_outline({ path: "src/app.ts" })`). Re-running the installer
removes an old `codemode: false`; the guard recognises trace calls in `execute`
scripts and recursively inside `batch({ calls: [...] })` and
`Promise.allSettled([...])`.

## One-shot delegated task flow

The instructions, skill and command assets teach this default for
implementation / code-change tasks:

1. **FIRST call** `get_task_context` with `mode: "pack"` and the user task text.
   The plugin rewrites the call's `token_budget` to 4000 for small single-file
   edits and 8000 for comprehension or test/feature (cross-file) edits. The
   pack returns `packId`, allowed files with full content (`status: "new"`
   entries are empty), `checks`, `maxAttempts`, and `patchContract`. Do not
   call project_map/outline/search/read/grep/shell first.
2. In the next response, write the **complete** change in one `verify_patch`
   call: `patch.files` maps path to full new content, `patch.edits` is an array
   of `{ file, old, new }` exact unique replacements, with
   `apply_on_pass: true`. A successful pack returns a note in the tool result
   and system prompt; after the pack only the final answer (no tool call) or
   `verify_patch` is allowed, whichever fits the task.
3. `verify_patch` applies the patch in an isolated copy, runs detected/configured
   checks, and returns compact `ok`/`checks`/`error`/`next`; it writes the real
   workspace only when checks pass.
4. On `ok:false` (check failure), fix only the reported failures and retry
   `verify_patch`, up to `pack.maxAttempts` (default 3). Only a pack with
   `truncated: true`, or an error naming a missing file, permits fetching that
   specific file/symbol. On `ok:true` + `applied:true` the guard stops further
   tool calls; finish with a brief summary (no incremental edits, shell
   tests/lint, or `register_edit`). For truncated summaries use single-line
   `old` anchors.

Comprehension/explain tasks call `get_task_context(mode:"pack")` and answer
from the pack without `verify_patch`; greenfield/empty repos get proposed files
(`index.html`, `style.css`, `app.js` by default) written in one patch.
**Fallback:** when `verify_patch` is unavailable on an older server, the assets
use normal trace routing (`get_task_context` -> `get_outline` -> `get_symbol` /
`search`, `batch` for parallel calls, optional `register_edit`).

## Plugin behavior

`plugin/trace-mcp.ts` exports a default object with both `server()` (classic v1
hooks) and `setup(context)` (OpenCode 2.x `context.tool.hook`,
`context.session.hook`, `context.event.subscribe`). Both adapters share
`plugin/lib/engine.ts`.

| Behavior | v1 hook | v2 hook |
|---|---|---|
| Config merge (v1 only; v2 config comes from the installer) | `config` | — |
| Hide native file tools from the model catalog | — | `context.tool.transform` |
| Prompt analysis + streak reset | `chat.message` | `session.hook('prompt')` |
| Guard before a tool runs | `tool.execute.before` | `tool.hook('execute.before')` |
| Advisory warning appended to tool result | `tool.execute.after` | `tool.hook('execute.after')` |
| System prompt routing hint + queued guidance | `experimental.chat.system.transform` | `session.hook('context')` |
| Compaction guidance + live snapshot | `experimental.session.compacting` | `session.hook('compaction')` |
| Session cleanup / post-compaction reminder | `event` | `event.subscribe(...)` |

Trace tools record a consultation (and consulted files). `get_task_context` in
pack mode and `verify_patch` are approved consultations; a pack covers its
files so follow-up reads are not blocked, and the guard never forces
`register_edit`. With the installer's `guardOptions` (`stopAfterPack: true`,
`allowTargetedReads: false`), native file tools are hidden from the v2 catalog,
targeted reads no longer bypass the gate, and after a pack returns a `packId`
only the final answer (no tool call) or `verify_patch` is allowed, regardless of
edit-intent classification. Native `read`/`grep`/`glob`/`list`/`bash` stay allowed for
non-code files, out-of-repo paths, and builds/tests/git status (heredoc bodies
are ignored when classifying shell commands; runner output piped through read
filters stays allowed). Source-dir detection also recognises framework trees
(`routes`, `config`, `database`, `resources`, `templates`, `migrations`, ...).
With the default `navigationMin: 1`, the first code exploration is blocked with
a message naming the trace tool to call; after an applied `verify_patch` all
further tool calls are blocked until the next prompt. `.env` access is always
blocked, including after a pack. After repeated denials with no consultation
the guard auto-degrades for 5 minutes.

### Guard modes and environment variables

| Variable | Effect |
|---|---|
| `TRACE_MCP_OPENCODE_GUARD=strict` (default) | Block native code exploration after the streak; the message returns to the model. |
| `TRACE_MCP_OPENCODE_GUARD=advisory` (alias `coach`) | Never blocks; guidance is queued to the next system prompt and appended to the tool result. |
| `TRACE_MCP_OPENCODE_GUARD=off` | Disable the guard entirely. |
| `TRACE_MCP_PRESET=<name>` | Preset used when registering the MCP server (default `minimal`). |
| `TRACE_MCP_BIN=<path>` | trace-mcp executable (default `trace-mcp`). |
| `TRACE_MCP_SERVER_NAME=<name>` | OpenCode MCP server key (default `trace`). |
| `TRACE_MCP_DATA_DIR=<path>` | trace-mcp state home for consultation markers and snapshots. |

Plugin options can be passed in the v2 `plugins` object (`options`) or the v1
`[path, options]` tuple: `preset`, `bin`, `serverName`, `guard`,
`guardOptions` (`navigationMin`, `autoDegradeDenies`, `stateHintTurns`,
`stopAfterPack`, `allowTargetedReads`, `packBudgetLarge`, `packBudgetSmall`),
`injectRoutingHint`, `injectFirstPromptHint`, `compactionGuidance`.

## Verified evidence

Measured on 2026-12-23 with `opencode v2.6.7` and `trace-mcp 3.48.1` in a
throwaway HOME on a random port (unit suite count re-run 2026-12-26):

- `opencode debug config --standalone` reads the installed
  `opencode.json` (`mcp.servers.trace`, `plugins`, `skills`, `instructions`).
- Server log after startup:
  - `msg="loading plugin" ... entrypoint=file:///.../trace-mcp/plugin/trace-mcp.ts`
  - `message="mcp connected" server=trace tools=28` — the `minimal` preset
    registered 28 tools.
- `GET /api/config` lists the installed document with `mcp.servers.trace`.
- `GET /api/skill` listed `trace-mcp` with the copied `SKILL.md` path (today's
  v2 install skips the skills catalog to save prompt tokens; the asset still
  ships and `live-verify` checks it is present on disk).
- `GET /api/command` lists `trace-context` and `trace-impact`.
- `GET /api/mcp/resource` lists trace-mcp resources (`project-communities`,
  `project-dead-code`, `project-god-nodes`, ...).
- Unit suite: **157 tests pass, 0 fail** via `node --test tests/*.test.ts`
  (8 files: policy, guard, config, context, prompt-assets, plugin/v1, v2,
  installer).

## Known gaps and notes

- **Hook execution against a live model is covered by unit tests only.** The
  live check proves plugin loading, `setup(context)` registration, MCP
  connection, skill/command discovery and resources; it does not drive a model
  turn through OpenCode's provider (no model/provider is configured in the
  isolated HOME).
- **`/api/mcp` and `/api/plugin` returned empty `data: []`** in `opencode v2.6.7`
  even while the log showed `mcp connected server=trace tools=28`, `/api/config`
  listed the config, and `/api/mcp/resource` returned trace resources. Treat
  those two list endpoints (and `opencode mcp list --standalone` /
  `opencode plugin list --standalone`, which also report nothing in the
  isolated HOME) as listing quirks in this build; verify via the log, config,
  skill, command and resource endpoints.
- **OpenCode's HTTP API is marked experimental** (`opencode HttpApi 0.0.1`).
  Endpoint names and hook surfaces can change between OpenCode versions; the
  plugin wraps hook registration and callback work in `try/catch` so a missing
  or renamed hook does not break setup.
- **v1 live run not repeated here.** The classic surface is unit-tested
  (`integrations/opencode/tests/plugin.test.ts`), while the installed CLI
  available was 2.6.7.
- **Installing both global and project scopes in the same project loads the
  plugin twice** (one per config document). Pick one scope per project; the
  hooks are idempotent.
- The OpenCode skill references companion skills (`trace-mcp-refactoring`,
  `trace-mcp-codemod`, `trace-mcp-pre-commit`) that live in the repository's
  `skills/` directory and are not copied by this installer.

## Files

| Path | Purpose |
|---|---|
| `integrations/opencode/plugin/trace-mcp.ts` | Dual v1/v2 plugin entry |
| `integrations/opencode/plugin/lib/{v1,v2,engine,guard,policy,context,config}.ts` | Hook wiring, guard, routing/compaction context, config merges |
| `integrations/opencode/instructions/trace-mcp.md` | Routing instructions loaded via `instructions` |
| `integrations/opencode/skills/trace-mcp/SKILL.md` | OpenCode skill |
| `integrations/opencode/commands/trace-{context,impact}.md` | Slash commands |
| `integrations/opencode/scripts/install.mjs` | Install / verify / uninstall |
| `integrations/opencode/scripts/live-verify.mjs` | Isolated-HOME live verification |
| `integrations/opencode/tests/*.test.ts` | Zero-dependency `node:test` suite |
