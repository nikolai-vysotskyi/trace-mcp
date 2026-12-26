# trace-mcp × OpenCode

A real OpenCode integration for [trace-mcp](https://github.com/nikolai-vysotskyi/trace-mcp):

- **Auto-registers the MCP server** as `trace` with the lean `minimal` preset
  (`trace-mcp serve --preset minimal`) — no manual config editing.
- **Routes code exploration to trace tools** with a slim instructions file
  (~195 B), one-shot session/user-prompt hints and two commands. The v2 install
  skips the skills catalog (the skill asset still ships for v1 / manual use).
- **Keeps the first prompt lean**: the v2 plugin removes 22 native file tools
  (`read`, `edit`, `write`, `grep`, `glob`, `list`, `shell`, `bash`, ...) from
  the model catalog via `context.tool.transform`, and the installer appends a
  53-rule host `permissions` backstop denying native read/edit on source code
  (removed on uninstall).
- **Guards native `read` / `grep` / `glob` / `list` / `bash` exploration** and
  native `write` / `edit` via OpenCode plugin hooks: the first source-code
  read, search or exploration is routed to `get_task_context({ mode: "pack" })`
  (or `get_outline`), source writes are routed to one `verify_patch` call.
  After a pack is delivered, the guard allows only the final answer (no tool
  calls) or `verify_patch`; all other tools are blocked regardless of whether
  the prompt looks like a question or an edit. The pack's `token_budget` is
  rewritten to 4000 for small single-file edits and 8000 otherwise (unclear
  prompts default to 8000). After a successful apply the guard blocks further
  tool calls (STOP). `.env` reads are always routed to `trace_get_env_vars`.
- **Guides compaction** (`experimental.session.compacting`): preserves
  trace-mcp findings and appends the server's live session snapshot.
- **Installs / verifies / uninstalls** with a zero-dependency script.

## Install

From the repository root:

```bash
# Global (default): ~/.config/opencode/opencode.json + assets under
# ~/.config/opencode/trace-mcp/ (+ command files in ~/.config/opencode/commands/)
node integrations/opencode/scripts/install.mjs install

# Project-local: <project>/opencode.json + <project>/.opencode/trace-mcp/
node integrations/opencode/scripts/install.mjs install --project /path/to/repo

# Dry run / custom preset / binary
node integrations/opencode/scripts/install.mjs install --dry-run
node integrations/opencode/scripts/install.mjs install --preset router --bin /abs/path/to/trace-mcp
```

The installer copies `plugin/`, `instructions/`, `skills/` and `commands/` into a
self-contained directory (`<config-dir>/trace-mcp/` or
`<project>/.opencode/trace-mcp/`) and merges the config **idempotently**, keeping
a one-time backup (`opencode.json.trace-mcp.bak`). Existing keys, other MCP
servers and an explicit user preset are preserved.

Verify without starting OpenCode:

```bash
node integrations/opencode/scripts/install.mjs verify
node integrations/opencode/scripts/install.mjs verify --json
node integrations/opencode/scripts/install.mjs verify --live   # also runs `opencode mcp/plugin list --standalone` + `debug config --standalone`
```

Uninstall:

```bash
node integrations/opencode/scripts/install.mjs uninstall
```

## What the installer writes

The installer auto-detects the config format (`--format auto`): OpenCode 2.x
gets the native v2 shape, OpenCode 1.x (or a config with `plugin` /
`mcp.<name>` entries) keeps the v1 shape. Force with `--format v1|v2`.

**OpenCode 2.x (`--format v2`)** — global `~/.config/opencode/opencode.json`
(or `opencode.jsonc` when it exists):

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
  // deny, .env.example read allow. No "skills" key: the catalog is skipped in v2.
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

The v2 installer appends the full permission rule set once at the end of an
existing `permissions` array (last match wins) and removes only those rules on
uninstall; user rules are preserved. The `skills` catalog is not listed in v2
to keep the first prompt lean; the skill asset is still copied for v1.

**OpenCode 1.x (`--format v1`)** — classic shape:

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

Command files are copied to `~/.config/opencode/commands/trace-context.md` and
`trace-impact.md` (or `<project>/.opencode/commands/`). An existing explicit
`--preset` in the MCP command is never overwritten.

The v2 entry omits `codemode`, so OpenCode 2.x uses **Code Mode** by default:
the model sees one `execute` tool and calls trace-mcp tools inside it as
`tools.trace.get_outline({ path: "src/app.ts" })`, instead of paying for
every MCP tool schema in the first prompt. Re-running the installer migrates an
old `codemode: false` entry to Code Mode; the guard recognises trace tool calls
in `execute` scripts (including bracket syntax) and recursively inside `batch`
calls and `Promise.allSettled([...])`.

For code changes the assets teach a one-shot delegated flow: FIRST
`get_task_context({ task, mode: "pack", token_budget: 8000 })`, then ONE
`verify_patch({ pack_id, patch, apply_on_pass: true })` call in the next
response with the complete change (all new files), retrying only compact
failures up to `pack.maxAttempts` (default 3); on `ok: true` + `applied: true`
the agent stops with a short summary. No `register_edit`, no incremental
read/edit/shell loops, no shell tests, no shell redirection writes to source.
The plugin rewrites the pack call's `token_budget` to the session budget:
4000 for small single-file edits (no test/feature mention in the prompt) and
8000 for comprehension or cross-file/test edits. After the pack, the guard
blocks every tool call except `verify_patch`, so the model either answers from
the pack with no tool call or submits the patch; the unified pack note, block
message and system hint always offer both options. Edit-intent classification
only chooses the soft pack budget. `truncated: true` or a missing-file
error permits targeted follow-up; older servers without `verify_patch` fall back
to normal trace routing.

## Plugin behavior

The plugin (`plugin/trace-mcp.ts`) is a dual entry: its default export has both
`server()` (classic v1 hooks) and `setup()` (OpenCode v2 `context.tool.hook`,
`context.session.hook`, `context.event.subscribe`). Both surfaces share
`plugin/lib/engine.ts`.

| Behavior | v1 hook | v2 hook |
|---|---|---|
| Config merge (v1 only; v2 config comes from the installer) | `config` | — |
| Prompt analysis + streak reset | `chat.message` | `session.hook('prompt')` |
| Guard before a tool runs | `tool.execute.before` | `tool.hook('execute.before')` |
| Advisory warning appended to tool result | `tool.execute.after` | `tool.hook('execute.after')` |
| System prompt routing hint + queued guidance | `experimental.chat.system.transform` | `session.hook('context')` |
| Compaction guidance + live snapshot | `experimental.session.compacting` | `session.hook('compaction')` |
| Session cleanup / post-compaction reminder | `event` (`session.deleted`, `session.compacted`) | `event.subscribe(...)` (`session.deleted`, `session.compaction.ended`) |

Pass plugin options either in the v2 `plugins` object (`options`, as the
installer writes it) or, for v1, in the `[path, options]` tuple:

```jsonc
// v2: plugins: [{ "package": "/abs/path/plugin", "options": { ... } }]
"plugins": [{
  "package": "/abs/path/plugin",
  "options": {
    "preset": "minimal",
    "guard": "strict",
    "guardOptions": {
      "navigationMin": 1,
      "autoDegradeDenies": 5,
      "stateHintTurns": 30,
      "stopAfterPack": true,
      "allowTargetedReads": false
    },
    "injectRoutingHint": true,
    "injectFirstPromptHint": true,
    "compactionGuidance": true
  }
}]

// v1: plugin: [["/abs/path/plugin/trace-mcp.ts", { ...same options... }]]
```

The guard scope: trace tools record a consultation (and consulted files).
`get_task_context(mode:"pack")` and `verify_patch` are approved consultations; a
pack covers its files so follow-up reads are not blocked, and the guard never
forces `register_edit`. In the v2 install the plugin also hides 22 native file
tools from the model catalog, and `allowTargetedReads: false` removes the
`offset`/`limit` targeted-read escape. Native `read`/`grep`/`glob`/`list`/`bash`
remain allowed for non-code files, out-of-repo paths, builds/tests/git status,
root listings and non-code shell reads (heredoc bodies are ignored when
classifying shell commands; runner output piped through read filters is
allowed). Source-dir detection covers framework trees (`routes`, `config`,
`database`, `resources`, `templates`, `migrations`, `bootstrap`, `public`, ...)
in addition to `src`/`app`/`tests`. With the default `navigationMin: 1`, the
first source read, search, source-dir listing, source exploration command or
shell redirection into a source file is blocked with a message naming
`get_task_context` / `verify_patch`; raise `navigationMin` to allow a short
streak. Native `write`/`edit` of source (or `.html`/`.css`) files is always
routed to `verify_patch`; non-code writes stay allowed. After a pack returns a
`packId`, `stopAfterPack: true` blocks every tool except `verify_patch` (a
final answer needs no tool call); the pack call's `token_budget` is rewritten
to 4000 for clear small single-file edits and 8000 otherwise. After
`verify_patch` returns `ok: true` + `applied: true` (detected from the tool
result, including Code Mode `execute`), further native and trace tool calls are
blocked with a STOP hint until the next user prompt. `.env` access is always
blocked, even after a pack. Repeated edit denials auto-degrade to native editing
for 5 minutes (escape hatch when trace tooling is unavailable). Compaction
reuses the live `~/.trace-mcp/sessions/<hash>-snapshot.json` when fresher than
10 minutes.

### Guard modes & environment variables

| Variable | Effect |
|---|---|
| `TRACE_MCP_OPENCODE_GUARD=strict` (default) | Block native code exploration/reads/writes until trace routing (and further tool calls after a successful apply); message is returned to the model. Auto-degrades for 5 minutes after 5 denials with no consultation (and after 5 repeated edit denials). |
| `TRACE_MCP_OPENCODE_GUARD=advisory` (alias `coach`) | Never blocks; guidance is queued to the next system prompt and appended to the tool result. |
| `TRACE_MCP_OPENCODE_GUARD=off` | Guard is disabled entirely. |
| `TRACE_MCP_PRESET=<name>` | Preset used when registering the MCP server (default `minimal`). |
| `TRACE_MCP_BIN=<path>` | trace-mcp executable (default `trace-mcp`). |
| `TRACE_MCP_SERVER_NAME=<name>` | OpenCode MCP server key (default `trace`). |
| `TRACE_MCP_DATA_DIR=<path>` | trace-mcp state home used to read server consultation markers and snapshots. |

## Layout

```
integrations/opencode/
├── plugin/
│   ├── trace-mcp.ts          # dual entry (default export: id, server(), setup())
│   ├── package.json          # plugin package metadata
│   └── lib/
│       ├── policy.ts         # trace-tool matching, path/command classifiers
│       ├── guard.ts          # stateful navigation guard (+ server marker lookup)
│       ├── context.ts        # routing hints, snapshot reader, compaction context
│       ├── config.ts         # v1 + v2 OpenCode config merge helpers
│       ├── engine.ts         # per-session wiring shared by both plugin surfaces
│       ├── v1.ts             # classic hooks surface
│       └── v2.ts             # OpenCode 2.x setup(context) surface
├── instructions/trace-mcp.md # routing table loaded via `instructions`
├── skills/trace-mcp/SKILL.md # OpenCode skill
├── commands/                 # trace-context.md, trace-impact.md
├── scripts/
│   ├── install.mjs           # install / verify / uninstall
│   └── live-verify.mjs       # isolated-HOME live CLI verification
└── tests/                    # node:test suites (no dependencies)
```

## Tests

```bash
cd integrations/opencode
npm test          # node --test tests/*.test.ts (Node >= 22.18, zero dependencies)
npm run live      # isolated-HOME opencode serve verification (needs opencode 2.x on PATH)
```

`scripts/live-verify.mjs` starts a private `opencode serve` on a random port
with a temp HOME (your config and background service are never touched), checks
that the plugin loads, `trace` connects with the minimal preset, and the skill,
commands, config and MCP resources are discovered. `--keep` preserves the temp
directory and server log; it exits 2 when `opencode` is missing or is v1.

## Requirements

- Node.js >= 22.18 for tests and the installer (type stripping).
- `trace-mcp` on `PATH` (or pass `--bin <path>`).
- OpenCode 1.x or 2.x with MCP + plugin support. See the client guide at
  [`docs/clients/opencode.md`](../../docs/clients/opencode.md) for verified
  commands, API notes and known gaps.
