---
title: "trace-mcp Configuration Guide — .trace.json Reference"
description: "Configure trace-mcp in .trace.json: indexing, presets for 10 workflows, LSP servers, quality gates. Copy a working example — every key stays optional."
category: guides
updated: 2026-12-28
schema: configuration
---

# trace-mcp Configuration

Configuration is optional — trace-mcp works out of the box for standard projects.

This page is the reference for the file itself: where it lives, how the layers
merge, and what the keys you reach for actually do. Several sections of it are
big enough to have their own page — the [quality gates](quality-gates.md)
thresholds, the [MCP tracing](telemetry.md) span exporter, the memory knobs that
bound the [daemon](daemon-memory.md), and the [tweakcc](tweakcc.md) enforcement
tier that `trace-mcp init` writes here on your behalf.

For the exhaustive list — every key the schema accepts, with its type, allowed
values and real default, generated from the schema itself — see the
[config index](config-index.md).

---

## How config works

All trace state lives in `~/.trace/` (with automatic backwards compatibility and fallback from legacy `~/.trace-mcp/`):

```
~/.trace/
  .config.json              # global config + per-project sections
  registry.json             # registered projects
  index/
    my-app-a1b2c3d4e5f6.db  # per-project databases
```

### Pruning of projects

Starting the server in a directory auto-registers it, so both `registry.json` and the
`projects[...]` map in `.config.json` grow on their own — and both are read on every
server start. The first session that causes a registration says so: the `initialize`
instructions carry a one-off notice naming the directory and `trace-mcp remove <path>`,
and `trace-mcp list` marks such entries `[auto-added on MCP connect]`. An hourly sweep
bounds them:

- a root that no longer exists (after a 7-day grace, so an unmounted drive keeps its
  registration) and one-shot agent-run workdirs are dropped;
- at most **100 auto-registered projects** are kept, least recently indexed first;
- at most **100 config sections that no registry entry claims** are kept, oldest first —
  and only sections that still look exactly as trace-mcp generated them. A section you
  edited by hand (any extra key, or a comment inside it) is never evicted, however old.

Projects you registered yourself with `trace add` or `trace init` are exempt from the
caps and are only removed by `trace remove` / `trace-mcp doctor --fix`. Eviction only
deregisters — your directory and its index database are left alone, so an evicted
project is re-registered the next time you open it.

### Oversized roots and quarantine

Before the daemon opens a project's index DB, starts its watcher or registers a new
root, it runs a bounded preflight walk counting the files the indexer would read and
their bytes. Both daemons' preflights apply the same eligibility rules as their
indexer: project include/exclude globs, `ignore.directories`/`ignore.patterns`, root
`.gitignore` and `.traceignore`, and the default ignored directories, so ignored or
non-matching files do not count against the limits (files above
`security.max_file_size_bytes` still count toward the file cap but not toward total
bytes).

The limits are `security.max_files`, `security.max_total_bytes` and
`security.max_file_size_bytes` (default **1 MiB**):

- **Advisory defaults:** `security.max_files` defaults to **100,000** files and
  `security.max_total_bytes` to **8 GiB** (8,589,934,592 bytes) of indexable files per
  root. Exceeding an advisory default is not an error: indexing proceeds and
  `/health` / `/api/projects` carry a non-fatal `warning` naming the exceeded default.
- **Hard ceilings:** when a limit is not configured, the hard cap is **1,000,000**
  files and **64 GiB** (68,719,476,736 bytes). A root beyond the hard ceiling is
  quarantined.
- **Explicit overrides:** `security.max_files` and `security.max_total_bytes` can be
  set globally, per project under `projects["<absRoot>"].security`, or in a project's
  local config file. An explicit value is the hard cap (no advisory warning above it),
  and **`0` disables that check entirely**.

A root that breaches a hard cap is quarantined deterministically instead of being
half-indexed and watched: it gets an entry in `<data dir>/quarantine.json`
(`{version:1, entries:{<absRoot>:{root, reason, message, quarantinedAt}}}` written
atomically; `reason` is `oversized` or `heap_pressure`), no DB/watcher/registry/config
write is made, `POST /api/projects` answers `422 {"error":...,"quarantined":true}`, and
both `/health` and `/api/projects` report the registered root as `status:"error"`
with the limit message in `error`. MCP clients that connect with cwd
inside a quarantined root get a JSON-RPC `-32002` `project_quarantined` error instead
of an auto-register attempt.

- **Clearing:** an explicit `POST /api/projects`, `POST /api/projects/reindex`,
  `trace-mcp add`, or `trace-mcp index` clears the entry and re-runs the preflight (a
  still-oversized root is quarantined again). `DELETE /api/projects` / `trace-mcp
  remove` clears it too.
- **One-click raise:** `POST /api/projects/raise-limit?project=<root>` (the app's
  **Raise limit and index** action) bumps the breached limit for that project — ×10
  files, ×8 total bytes, floored at the advisory defaults, and `0`/unlimited once
  beyond the extreme ceiling — persists the explicit override in the per-project
  config and any local override that defines it, clears the quarantine, and forces a
  reindex. Limits that did not breach are left unset.
- **Heap-pressure cooldown:** a shutdown triggered by the heap guard records the
  resident roots as `heap_pressure` entries so the next startup skips them rather than
  re-loading the same memory offenders into a restart loop. A normal shutdown clears
  those `heap_pressure` entries; explicit add/reindex clears any quarantine for that
  root.

### Excluding throwaway checkouts from auto-registration

Short-lived checkouts — CI gates, git worktrees off a bare mirror, `/tmp` clones —
otherwise auto-register as persistent projects, cold-index from scratch, and linger as
"Missing folder" once deleted. Two knobs in the global config control this:

```jsonc
{
  "auto_register": {
    "mode": "always", // "always" | "never" | "ask" ("ask" currently behaves as "never")
    "exclude": [      // globs matched against the resolved root
      "~/.gate/worktrees/**",
      "/tmp/**",
      "/private/tmp/**",
      "$TMPDIR/**"
    ]
  }
}
```

- `exclude` extends the built-in one-shot patterns. An excluded root is never written
  to `registry.json` — its index lives in the ephemeral index dir and is collected by
  age. When the checkout shares a git remote with an already-indexed project (including
  bare-mirror worktrees, which share no common dir), read-only lookups route to that
  canonical index instead of building a redundant one.
- **Temp and system roots are refused by the built-in root guard regardless of
  `exclude`**: filesystem root, user home, top-level system directories, the trace
  state tree (and any ancestor that *contains* it), and **any descendant of an OS temp
  tree** (`/tmp`, `/private/tmp`, `/var/tmp`, `/var/folders/**`, `$TMPDIR/**`,
  `/var/db/**`, Windows temp). This is what stops an MCP client spawned in a scratch
  directory (e.g. an agent probe under `/private/var/folders/.../T/probe-*`) from
  auto-registering its temp parent and indexing thousands of scratch files. Isolated
  test/QA daemons opt back in with `TRACE_MCP_ALLOW_TEST_ROOTS=1` (or
  `TRACE_MCP_MANAGED_BY=test`, `VITEST`, `NODE_ENV=test`). Because the guard already
  covers temp trees, `exclude` defaults to `[]` — list only additional scratch globs
  that are not temp/system paths (the `/tmp/**` entries in the example above are
  redundant on a live daemon and exist only as explicit reminders).
- Removed projects are deleted from both registry and persisted config: `DELETE
  /api/projects` / `trace-mcp remove` removes the `projects[<root>]` `.config.json`
  section and strips the root from any multi-root parent's `children`, so removal
  sticks across restarts.
- Supported glob dialect is `*`, `**`, `?`, and `[...]` character classes (including
  `[!...]` negation). `{a,b}` brace expansion is **not** supported — a pattern using
  braces never matches. Write patterns as absolute paths (after `~` / `$VAR` expansion):
  a relative pattern such as `gate/**` matches at *any* depth system-wide, so prefer
  `~/gate/**`. On macOS list both `/tmp/**` and `/private/tmp/**` (`/tmp` is a symlink;
  matching resolves both sides best-effort, but an explicit pair never depends on it).
- `mode: "never"` disables every implicit registration; the daemon answers new roots
  with an honest "not indexed" error instead of a cold index. Deliberate
  `trace-mcp add` / `trace-mcp init` always still works.
- `TRACE_MCP_AUTO_REGISTER_MODE` and `TRACE_MCP_AUTO_REGISTER_EXCLUDE` (comma-separated
  globs) override the file — useful for gates that cannot edit the global config.
  `TRACE_MCP_REPO_ROOT` redirects the session root for both `serve` and the shim's
  proxy path.

Removing one checkout of a same-remote pair (`trace-mcp remove <clone>`) unregisters
only that checkout: a database still claimed by another registered project (or a live
process) is kept, and the output says so.

### Pruning projects whose folder no longer exists

A registered project whose root directory was deleted used to linger on the dashboard
as **Missing folder** (0 files) with its index database still on disk — and, when the
parent directory was gone too (a cleaned-up worktree or task container), it could stay
there indefinitely. Both daemons now remove such entries automatically:

- at daemon startup, before eager-load selection;
- on `GET /api/projects`, throttled to at most once every 5 seconds;
- in the periodic idle sweep (when that sweep is armed).

Removal drops the `registry.json` row, its `projects[<root>]` `.config.json` section,
the dashboard cache row and the project's index DB family (base `.db` plus WAL/SHM/
journal/snapshot/holders). Only trace-mcp's own index and state files are deleted —
project files are never touched. Explicit removal (`DELETE /api/projects?project=...`,
`trace-mcp remove`) keeps its existing semantics.

| Key | Default | Env override | Effect |
|---|---|---|---|
| `prune_missing_projects` | `true` | `TRACE_MCP_PRUNE_MISSING_PROJECTS` (`0`/`false`/`off`) | Remove registered projects whose root folder no longer exists. Set `false` to keep missing rows so they can be removed manually. |

**Unmounted volumes are always preserved.** A missing root is left alone when its
`/Volumes/<name>` (macOS), `/media/<name>`, `/mnt/<name>`, `/run/media/<user>/<name>`
volume directory is absent, or when the nearest existing ancestor is a mount point
root (the filesystem device differs from its parent). Other multi-level missing paths
(`.../worktrees/<gone-container>/<project>`) are pruned like any other deleted folder.
The periodic sweeps honor the same rules: set `prune_missing_projects` to `false` (or
put the root on an unmounted volume) and both its registry row and its index DB stay
put until the user removes the project manually. In the desktop app a retained missing
row stays visible with its **Remove** action; once the daemon prunes a missing row, the
row leaves the list and a dismissible notice reports how many projects were removed.

Checkouts that share a git remote share one index database only while they sit on the
same commit. A checkout on a different commit registers onto its own database instead,
so its branch-only files never land in the canonical checkout's index. A checkout that
diverges *after* sharing (or was registered before this guard) is served from the
owner's index read-only — no indexing, no file watcher — until its commit matches the
owner's again.

### Linked worktrees: files changed on the branch

A linked git worktree is served from the main checkout's index, so for every file the
branch touched the index still holds the main version. trace-mcp computes the
difference (`git diff --name-status <main HEAD>` run in the worktree, plus untracked
files, cached for two seconds) and uses it in three places:

- Tool results (including `batch` sub-calls) whose `path` / `file` / `file_path` /
  `filePath` names a changed file carry `stale_on_branch: true`, and the response gets
  one `_warnings` line listing them: read those files from disk.
- `get_index_health` and `GET /api/projects/worktree?project=<worktree root>` return the
  delta (`modified`, `deleted`, `untracked`, both HEADs, capped at 200 paths per list).
- The guard hook allows `Read` (and `Grep` on a single file) for changed files without a
  consultation and routes everything else through trace as in a main checkout. Tune the
  hook's cache with `TRACE_MCP_GUARD_WORKTREE_TTL` (seconds, default 5).

Nothing changes in a main checkout. Uncommitted edits in the main checkout itself are not
part of the delta, and untracked files are reported but cannot be flagged (they are not in
the index).

### Linked worktrees: branch index

Flags fix reading, but callers, usages and change impact still walk edges stored in the
main index. With `worktree_index.enabled: true` (opt-in, off by default) the HTTP daemon
also keeps a **branch index** per live worktree: a copy of the main checkout's index with
the worktree delta re-indexed into it.

1. **Copy.** On the first session for a worktree (a stdio proxy routing a worktree to its
   main checkout sends `?worktree=`), the daemon copies the main index with SQLite's
   online backup, a few MB per event-loop turn through the main project's own connection:
   it holds no long lock, never blocks the main index's writer and picks up its WAL. The
   copy lives in `<data dir>/index/worktrees/` as
   `<name>-<hash of the worktree path>-<main HEAD>-<stamp>.db` plus a `.json` sidecar
   naming the worktree, the main checkout and the HEAD the main index had indexed when
   the copy was taken. The copy waits (up to 5 s) for the main index to finish a run and
   to catch up with its git HEAD, so a pull whose watcher batch is still pending is not
   copied half-way.
2. **Re-index the delta.** The modified and untracked files are re-indexed into the copy
   with the worktree as root, deleted ones are removed, through the same incremental path
   a watcher batch takes (edge resolution and the deferred reconcile, embeddings and
   summaries when AI is on).
3. **Serve.** While the copy is being built the session works as described above (main
   index, `stale_on_branch`); its first calls wait for the copy, together up to
   `initial_wait_ms` counted from the session's first call.
   From then on index tools answer from the copy — `stale_on_branch` is set only for a
   file edited after the copy last re-indexed it — and `get_index_health` reports
   `worktree.served_from: "branch_index"`. Session tools (journal, state, memory, pins,
   cross-project calls) stay on the session: each tool declares its scope where its
   annotations live (`src/server/tool-annotations.ts`), and a tool that declares none
   stays on the session.

The copy has no file watcher. Each call re-checks the delta (the same two-second cache) and
re-indexes what changed, waiting up to `sync_wait_ms` for the re-index. A call that outruns
the budget is not answered as current: until the re-check has worked out which of the
delta's files changed, every one of them is flagged `stale_on_branch`, afterwards only
those still being re-indexed; when git cannot compute the delta, the copy flags everything
it knows of. `POST /api/projects/reindex-file` for a file in the worktree (the PostToolUse
hook) writes into the copy, never into the main index. While no copy is ready (still being
built, refused by a limit below, main index not ready) the daemon answers `202` with
`{"status": "no_copy", "reason": …}` and queues nothing: the file is in the git delta from
then on, so the main index answers flagged until a copy exists, and the copy being built
reads the worktree as it is. The copy is
rebuilt once the main index has indexed a HEAD past the one it was taken at (the old copy
keeps serving, and keeps following the worktree, until the new one is ready), unloaded after `idle_unload_minutes` without use (the file
stays and is reused while the main HEAD matches), deleted by the `WorktreeRemove` hook
(`DELETE /api/projects/worktree?project=<worktree root>`), and garbage-collected once the
worktree directory is gone or `git worktree list` no longer names it.

Daemon-wide settings, in the global config:

```jsonc
"worktree_index": {
  "enabled": false,         // opt-in; true (or TRACE_MCP_WORKTREE_INDEX=1) turns it on
  "initial_wait_ms": 3000,  // how long the first calls wait for a copy being built
  "sync_wait_ms": 1000,     // how long a call waits for re-indexing recent edits
  "idle_unload_minutes": 30,
  "max_loaded": 3,          // copies held open at once
  "max_snapshots": 8,       // copies kept on disk
  "max_disk_mb": 8192,      // total size of the copies (0: no limit)
  "max_delta_files": 2000   // a larger delta gets no copy
}
```

A copy costs disk about the size of the main index and, while loaded, one SQLite
connection, a pipeline and a tool-host server in the daemon. When `max_loaded` copies are
open, a new worktree takes the slot of the least recently used copy that has been idle for
a minute; a copy serving a live session is never evicted, so the newcomer answers from the
main index (flagged) and tries again 30 seconds later. Not covered: the stdio
local fallback (no daemon) and a worktree registered as a project of its own keep the
behaviour above; the Windows `WorktreeRemove` hook does not call the daemon (GC still
removes the copy).

### Config merge order

1. **Global defaults** — `~/.trace/.config.json` (or `~/.trace-mcp/.config.json` fallback)
2. **Per-project section** — `~/.trace/.config.json → projects["/path/to/project"]` (created by `trace add`)
3. **Local override** — `.trace.json` (or legacy `.trace-mcp.json`) in the project directory
4. **Zod schema defaults** — fallback values

### Global config example

`~/.trace/.config.json`:
```jsonc
{
  // Global defaults (apply to all projects)
  "ai": {
    "enabled": true
    // provider defaults to "onnx" — local embeddings, no API keys
  },
  "security": {
    "max_file_size_bytes": 524288
  },

  // Per-project settings (created by `trace add`)
  "projects": {
    "/Users/me/projects/my-app": {
      "root": ".",
      "include": ["app/**/*.php", "routes/**/*.php", "src/**/*.{ts,vue}"],
      "exclude": ["vendor/**", "node_modules/**"]
    },
    "/Users/me/projects/api": {
      "root": ".",
      "include": ["src/**/*.ts"],
      "exclude": ["node_modules/**", "dist/**"]
    }
  }
}
```

### Per-project config file (optional)

You can place a config file at `.trace/.config.json` in your project root to override settings without editing the global config:

```jsonc
// /path/to/project/.trace/.config.json
{
  "include": ["src/**/*.ts", "lib/**/*.ts"],
  "exclude": ["node_modules/**", "dist/**", "coverage/**"],
  "ignore": {
    "directories": ["generated", "proto"],
    "patterns": ["**/fixtures/**", "**/*.generated.ts"],
    // Respect the project's root .gitignore when walking (default: true).
    // Set false to index git-ignored trees too — vendored and generated code
    // then competes with your own in every search result.
    "gitignore": true
  }
}
```

Alternative locations (checked in order): `.trace/.config.json`, `.trace.json`, `.trace-mcp/.config.json`, `.trace-mcp.json`, `.trace-mcp`, `.config/trace.json`, `.config/trace-mcp.json`, `package.json` (under `"trace-mcp"` key). The `trace-mcp`-spelled names keep working permanently — nothing is removed.

---

## Migration from trace-mcp to trace

**The project is `trace-mcp`; the command is `trace`.** The rename lives at exactly that boundary — the CLI verb, the MCP server key written into client configs, and the local state directory shorten to `trace`, and nothing else does: not the npm package, not this repo, not the domain, not the registry entry. The reason is ergonomics, not efficiency — the same shape as `rg` for ripgrep or `kubectl` for kubernetes. The measured token saving from the shorter tool prefix (`mcp__trace__<tool>` vs. `mcp__trace-mcp__<tool>`) is real but small: 66–366 tokens per turn depending on tokenizer and preset, 0.74–1.23% of a tool list that already costs 8k–45k tokens.

**The npm package keeps its name.** It is `trace-mcp` and stays `trace-mcp`: `trace` on npm is an unrelated package by another author, so `npm install -g trace` would install someone else's code. Install with `npm install -g trace-mcp` or `npx -y trace-mcp@latest`.

| | Before | After |
|---|---|---|
| npm package | `trace-mcp` | `trace-mcp` (unchanged) |
| Command | `trace-mcp <cmd>` | `trace <cmd>` — `trace-mcp` kept as an alias |
| MCP server key in client configs | `trace-mcp` | `trace` |
| State directory | `~/.trace-mcp/` | `~/.trace/`, falling back to `~/.trace-mcp/` |
| Project config | `.trace-mcp.json` | `.trace.json`, then `.trace-mcp.json` |
| Plugin / registry ids | `trace-mcp` | `trace-mcp` (unchanged) |

`trace init` and `trace upgrade` rename an existing `mcpServers["trace-mcp"]` entry to `mcpServers["trace"]` in every client they can write to, preserving whatever else you configured on that entry. Nothing is deleted, and an entry you leave spelled `trace-mcp` keeps connecting — it just costs the longer tool prefix. Existing indexes are not rebuilt.

---

## .traceignore

Place a `.traceignore` file in your project root to exclude files and directories from indexing. It uses the same syntax as `.gitignore`:

```gitignore
# Skip generated code
generated/
**/generated/**

# Skip protobuf definitions
proto/

# Skip test fixtures
tests/fixtures/

# Skip specific file patterns
*.generated.ts
*.pb.go

# Negation — re-include something
!proto/important.proto
```

### Difference from .gitignore

| | `.gitignore` | `.traceignore` |
|---|---|---|
| **Effect** | Files are indexed for the dependency graph, but source content is hidden from AI output | Files are **completely skipped** — not indexed at all |
| **Use case** | Secrets, credentials, env files | Generated code, vendored deps, large data files |

### Built-in skip directories

These directories are always skipped (no configuration needed):

`node_modules`, `.git`, `dist`, `build`, `.next`, `__pycache__`, `.venv`, `vendor`, `.trace-mcp`, `coverage`, `.turbo`

You can add **more** directory names to skip via `.traceignore` or the `ignore.directories` config key — both only *add* to the skip list, they don't remove anything from it.

`trace-mcp add` / `trace-mcp index` print a "Skipped top-level folders" line after indexing listing every top-level directory that got skipped this way, so a folder missing from the index isn't a silent surprise.

### Getting a skipped folder indexed

Two different things can leave a folder out of the index — check which one applies:

1. **The folder name collides with a built-in skip dir** (e.g. you have your own `vendor/` or `build/` with real source in it). There's currently no per-project way to un-skip a built-in name — rename the folder, or [open an issue](https://github.com/nikolai-vysotskyi/trace-mcp/issues) if this collision is common enough to warrant a config override.
2. **The folder just isn't a built-in skip dir, but nothing in `include` matches its files.** The default `include` covers every extension a registered language plugin claims, *except* the pure data formats — JSON, XML (`.xml`, `.svg`, `.csproj`, ...) and INI (`.ini`, `.conf`, `.properties`, ...) — which are left out because lockfiles and fixtures would swamp the index. Add an explicit pattern for those:

   ```jsonc
   // .trace/.config.json
   {
     "include": ["schemas/**/*.json"]
   }
   ```

   `include` in a per-project config file **replaces** the built-in list rather than adding to it (config merge is shallow) — copy the defaults from [`src/config.ts`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/src/config.ts) alongside your addition if you still want the rest of the project indexed.

---

## Options

| Option | Type | Default | Description |
|---|---|---|---|
| `root` | `string` | `"."` | Project root directory |
| `include` | `string[]` | Auto-detected | Glob patterns for files to index |
| `exclude` | `string[]` | Common exclusions | Glob patterns to skip |
| `follow_symlinks` | `boolean` | `false` | Follow directory symlinks during file discovery. Leave off unless you know the tree is free of symlink cycles — enabling it on a tree with a cycle (e.g. Ansible Molecule's `roles/<role>/molecule/<scenario>/roles/<role> -> ../../../` layout) can silently truncate traversal. Symlinked *files* are always skipped regardless of this setting. |
| `ignore.directories` | `string[]` | `[]` | Extra directory names to skip (added to built-in list) |
| `ignore.patterns` | `string[]` | `[]` | Extra gitignore-style patterns to exclude from indexing |
| `plugins` | `string[]` | `[]` | Paths to custom plugins — see [development](development.md#adding-a-new-integration-plugin) for the plugin interface |
| `security.secret_patterns` | `string[]` | Common patterns | Regex patterns for secret filtering |
| `security.max_file_size_bytes` | `number` | `1048576` | Max file size to index (bytes); files above it are skipped |
| `security.max_files` | `number` | `100000` advisory (hard cap `1000000` when unset) | Max files counted by the bounded preflight walk (and index cap). Above the advisory default indexing continues with a warning; above the hard ceiling (or above an explicit value) the root is quarantined. `0` disables the check — see [Oversized roots and quarantine](#oversized-roots-and-quarantine) |
| `security.max_total_bytes` | `number` | `8589934592` advisory (hard cap `68719476736` when unset) | Max total bytes of indexable files for a root. 8 GiB advisory default, 64 GiB hard ceiling; explicit per-project values are hard caps and `0` disables the check — see [Oversized roots and quarantine](#oversized-roots-and-quarantine) |

### Framework-specific options

```jsonc
{
  "frameworks": {
    "laravel": {
      "artisan": {
        "enabled": true,    // Enable artisan integration
        "timeout": 10000    // Command timeout in ms
      },
      "graceful_degradation": true  // Continue if artisan fails
    }
  }
}
```

---

## AI configuration

AI features enable semantic search (vector embeddings) and optional LLM-powered summarization. trace-mcp supports three embedding providers, with a **zero-config local option** as the default.

### Provider overview

| Provider | Embeddings | LLM (summarization) | Requires | Setup |
|---|---|---|---|---|
| **`onnx`** (default) | ✓ local, offline | ✗ | `@huggingface/transformers` (optional dep) | Zero-config — model auto-downloads (~23 MB) on first use |
| **`ollama`** | ✓ via Ollama | ✓ via Ollama | Running Ollama instance | Install Ollama + pull models |
| **`lmstudio`** | ✓ via LM Studio | ✓ via LM Studio | LM Studio server running | OpenAI-compatible, no API key |
| **`openai`** | ✓ | ✓ | API key | `api_key` or `OPENAI_API_KEY` env |
| **`anthropic`** | ✗ (no embeddings API) | ✓ | API key | `api_key` or `ANTHROPIC_API_KEY` env |
| **`gemini`** | ✓ | ✓ | API key | Google Generative Language API (consumer) — `api_key` (AIza…) or `GEMINI_API_KEY` env |
| **`vertex`** | ✓ | ✓ | OAuth token + GCP project | Google Vertex AI (GCP) — `api_key` = access token, plus `vertex_project` + `vertex_location` |
| **`voyage`** | ✓ (code-tuned) | ✗ | API key | Voyage AI embeddings only — pair with another provider for inference |
| **`mistral`** / **`groq`** / **`together`** / **`deepseek`** / **`xai`** | ✓ | ✓ | API key | OpenAI-compatible endpoints — per-provider `*_API_KEY` env |

### Minimal setup — local embeddings (no API keys)

```jsonc
{
  "ai": {
    "enabled": true
    // provider defaults to "onnx"
    // model defaults to Xenova/all-MiniLM-L6-v2 (384 dims, Apache 2.0)
    // auto-downloads ~23 MB on first embed_repo or semantic search
  }
}
```

This enables semantic/hybrid `search` and `query_by_intent` with zero configuration. No API keys, no external services, works fully offline after first model download.

### Full setup — Ollama (embeddings + LLM summarization)

```jsonc
{
  "ai": {
    "enabled": true,
    "provider": "ollama",
    "base_url": "http://localhost:11434",
    "inference_model": "gemma4:e4b",
    "fast_model": "gemma4:e4b",
    "embedding_model": "qwen3-embedding:0.6b",
    "embedding_dimensions": 1024,
    "summarize_on_index": true,
    "summarize_batch_size": 20,
    "summarize_kinds": ["class", "function", "method", "interface", "trait", "enum", "type"],
    "concurrency": 4
  }
}
```

> **Ollama embedding dimensions — match your model.** Ollama embedding models
> vary in output dimensionality (`nomic-embed-text` → 768, `qwen3-embedding:0.6b`
> → 1024, `mxbai-embed-large` → 1024, etc.). When `ai.embedding_dimensions` is
> **omitted**, trace-mcp auto-detects the real dimension by probing the model on
> first use, so you don't have to set it. When you **do** set it, the value MUST
> equal the model's real dimension — a wrong value makes every vector insert fail
> with a dimension mismatch, and `embed_repo` then returns `status: "error"`
> (`dimension_mismatch`) rather than a silent 0-coverage "completed". If you
> switch to a model with a different dimension, either update
> `embedding_dimensions` to match (or remove it) and re-run
> `embed_repo({ force: true })`.

### Full setup — OpenAI

```jsonc
{
  "ai": {
    "enabled": true,
    "provider": "openai",
    "api_key": "sk-...",
    "inference_model": "gpt-4o-mini",
    "embedding_model": "text-embedding-3-small",
    "embedding_dimensions": 1536,
    "summarize_on_index": true
  }
}
```

### Full setup — Google Gemini (consumer API)

Uses the Google Generative Language API (`generativelanguage.googleapis.com`) with a simple `AIza…` API key from [ai.google.dev](https://ai.google.dev). For GCP-governed workloads, use the `vertex` provider instead.

```jsonc
{
  "ai": {
    "enabled": true,
    "provider": "gemini",
    "api_key": "AIza...",
    "inference_model": "gemini-2.5-flash",
    "embedding_model": "text-embedding-004",
    "embedding_dimensions": 768
  }
}
```

### Full setup — Google Vertex AI (GCP)

Uses Vertex AI with a short-lived OAuth2 access token (~1h TTL). Generate via `gcloud auth print-access-token` — you're responsible for refreshing it.

```jsonc
{
  "ai": {
    "enabled": true,
    "provider": "vertex",
    "api_key": "ya29....",                // `gcloud auth print-access-token`
    "vertex_project": "my-gcp-project",
    "vertex_location": "us-central1",
    "inference_model": "gemini-2.5-flash",
    "embedding_model": "text-embedding-005",
    "embedding_dimensions": 768
  }
}
```

Environment variables: `GOOGLE_ACCESS_TOKEN`, `GOOGLE_CLOUD_PROJECT`, `GOOGLE_CLOUD_LOCATION` are honored when the config fields are unset.

### Full setup — Voyage AI (embeddings only)

Voyage specializes in retrieval-grade embeddings. `voyage-code-3` is tuned for source code and is the recommended default for this project. Voyage has no inference API — keep `features.inference` disabled, or layer Voyage embeddings on top of Anthropic/OpenAI/Ollama for summarization by switching providers per-capability in your own setup.

```jsonc
{
  "ai": {
    "enabled": true,
    "provider": "voyage",
    "api_key": "pa-...",                   // or VOYAGE_API_KEY env
    "embedding_model": "voyage-code-3",
    "embedding_dimensions": 1024,
    "features": { "embedding": true, "inference": false, "fast_inference": false }
  }
}
```

### All options

| Option | Default | Description |
|---|---|---|
| `ai.enabled` | `false` | Enable AI features |
| `ai.provider` | `"onnx"` | `onnx`, `ollama`, `lmstudio`, `openai`, `anthropic`, `gemini`, `vertex`, `voyage`, `mistral`, `groq`, `together`, `deepseek`, `xai` |
| `ai.base_url` | — | Custom API endpoint (providers that honor it) |
| `ai.api_key` | — | API key, or OAuth access token for `vertex`. Env fallbacks: `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `GOOGLE_ACCESS_TOKEN`, `VOYAGE_API_KEY`, etc. |
| `ai.vertex_project` | — | Vertex only — GCP project ID (or `GOOGLE_CLOUD_PROJECT` env) |
| `ai.vertex_location` | `us-central1` | Vertex only — GCP region (or `GOOGLE_CLOUD_LOCATION` env) |
| `ai.inference_model` | — | LLM for explanations and reviews (ollama/openai only) |
| `ai.fast_model` | — | Faster LLM for lightweight tasks (ollama/openai only) |
| `ai.embedding_model` | auto per provider | `"Xenova/all-MiniLM-L6-v2"` (onnx), `"qwen3-embedding:0.6b"` (ollama), `"text-embedding-3-small"` (openai) |
| `ai.embedding_dimensions` | auto per provider | `384` (onnx), `768` (ollama), `1536` (openai) |
| `ai.summarize_on_index` | `false` | Auto-summarize symbols after indexing (requires ollama/openai with LLM model) |
| `ai.summarize_batch_size` | `20` | Symbols per summarization batch |
| `ai.summarize_kinds` | `["class", "function", ...]` | Symbol kinds to summarize |
| `ai.summarize_max_tokens` | `100` | Output-token budget per symbol summary — raise (e.g. `1024`) for reasoning models that otherwise return empty summaries (GH#1423) |
| `ai.rerank_max_tokens` | `200` | Output-token budget per rerank call — same reasoning-model caveat; an empty rerank response degrades every semantic search to RRF order while still paying full rerank latency. Scaled up automatically as `max(base, n*6+32)` for large candidate lists (GH#1442) |
| `ai.rerank_max_candidates` | `100` | Max documents sent to the LLM per rerank call — the RRF-fused head is kept, the tail fills back in RRF order so large limits still return full rows (GH#1442) |
| `ai.concurrency` | `1` | Max parallel requests to AI provider (1–32) |
| `ai.reranker_model` | — | Model for search result reranking (ollama/openai only) |

> **When the embedding endpoint is unreachable:** connection-level failures
> (`ECONNREFUSED`/`ENOTFOUND` — e.g. LM Studio or Ollama not running) fail fast
> without retries and log exactly one warn summary per daemon process
> ("Embeddings unavailable — …, search is FTS-only"). The circuit breaker trips
> on the first such failure and then pauses for 10 minutes. Other failures
> (HTTP 5xx, timeouts, mid-run disconnects after successful batches) keep the
> retry + `Embedding batch failed` error path — those are real regressions. The
> pause is stored in the project DB, so it survives a daemon restart instead of
> re-attempting the whole backlog on every start. While it is open,
> `get_index_health` reports `embedding: { enabled, totalSymbols, embedded,
> coveragePct, queued, pausedUntil, lastError }` and adds a warning — semantic
> and hybrid search results are incomplete until the provider is reachable.
> `embed_repo` ignores the pause and retries immediately.
>
> Vector coverage is reported whenever symbols exist — not only while a pause
> is open (TRA-1904). `ai.enabled` defaults to `false`, so a project that
> never configured AI reports `enabled: false, coveragePct: 0` with an
> FTS-only warning instead of an absent block; an undrained backlog with no
> recorded failure is reported as `degraded` with a backfill hint.

> **`ai.enabled` takes effect per project start.** A project already open in the
> daemon keeps the config it was started with, so flipping `ai.enabled` off stops
> embedding for that project only after it restarts.

> **ONNX provider details:** Uses `@huggingface/transformers` (installed as optional dependency). The default model `Xenova/all-MiniLM-L6-v2` is Apache 2.0 licensed, produces 384-dimensional L2-normalized mean-pooled vectors, and weighs ~23 MB. The model is cached locally after first download. You can use any ONNX-compatible model from HuggingFace by setting `embedding_model`.

> **Ollama parallelism:** When setting `concurrency` > 1, you must also configure Ollama to handle parallel requests. The desktop app UI does not expose this setting — use one of these methods:
>
> **Option 1 — Environment variable for the desktop app (macOS):**
> ```bash
> launchctl setenv OLLAMA_NUM_PARALLEL 4
> ```
> Then quit and reopen the Ollama app. The variable persists until logout.
>
> **Option 2 — Run from terminal instead of the desktop app:**
> ```bash
> OLLAMA_NUM_PARALLEL=4 ollama serve
> ```
>
> **Option 3 — Persist via shell profile** (add to `~/.zshrc`):
> ```bash
> export OLLAMA_NUM_PARALLEL=4
> ```
> Then `source ~/.zshrc` and restart Ollama.
>
> Set `OLLAMA_NUM_PARALLEL` to match your `ai.concurrency` value. Higher parallelism uses more VRAM/RAM — start with 2–4 and increase if your hardware allows.

---

## LSP enrichment

trace-mcp can optionally use Language Server Protocol (LSP) servers to enrich call graph edges with **compiler-grade type resolution**. This resolves dynamic dispatch, interface polymorphism, generics, and other cases that tree-sitter AST analysis alone cannot handle.

**Disabled by default** — opt-in via configuration. When enabled, LSP runs as a post-indexing enrichment pass (Pass 3) after the standard tree-sitter indexing completes. If an LSP server is not installed or fails to start, indexing continues normally without LSP edges.

```jsonc
{
  "lsp": {
    "enabled": true,              // default: false — must opt-in
    "auto_detect": true,          // default: true — auto-detect available LSP servers
    "max_concurrent_servers": 2,  // default: 2 — limit parallel LSP processes
    "enrichment_timeout_ms": 120000, // default: 120000 — overall enrichment timeout
    "batch_size": 100,            // default: 100 — symbols per batch
    "servers": {                  // optional: override auto-detected server commands
      "typescript": {
        "command": "npx",
        "args": ["typescript-language-server", "--stdio"],
        "timeout_ms": 30000
      }
    }
  }
}
```

| Option | Default | Description |
|---|---|---|
| `lsp.enabled` | `false` | Enable LSP enrichment pass |
| `lsp.auto_detect` | `true` | Auto-detect available LSP servers based on project files |
| `lsp.max_concurrent_servers` | `2` | Maximum number of LSP servers running simultaneously |
| `lsp.enrichment_timeout_ms` | `120000` | Overall timeout for the entire LSP enrichment pass |
| `lsp.batch_size` | `100` | Number of symbols to process per batch |
| `lsp.servers.<lang>.command` | — | Override the LSP server command for a language |
| `lsp.servers.<lang>.args` | `[]` | Arguments for the LSP server command |
| `lsp.servers.<lang>.timeout_ms` | `30000` | Per-request timeout for this server |
| `lsp.servers.<lang>.initializationOptions` | — | Custom LSP initialization options |

### Auto-detected servers

| Language | Server | Detection |
|---|---|---|
| TypeScript/JavaScript | `typescript-language-server` | `tsconfig.json` or `package.json` exists |
| Python | `pyright-langserver` | `pyproject.toml`, `requirements.txt`, or `setup.py` exists |
| Go | `gopls` | `go.mod` exists |
| Rust | `rust-analyzer` | `Cargo.toml` exists |

Servers are only started if the corresponding language has files in the index AND the server binary is available on PATH.

---

## Tool exposure & agent behavior

The `tools.*` section controls what the MCP server injects into every session — tool set, instruction verbosity, and optional agent behavior rules.

```jsonc
{
  "tools": {
    "preset": "minimal",                 // "full" | "standard" | "minimal" | "review" | "architecture" | "dev" | "security" | "design" | "perf" | "router"
    "description_verbosity": "minimal",  // "minimal" | "full" | "none"
    "instructions_verbosity": "minimal", // "minimal" | "full" | "none" — controls the tool-routing block
    "client_profile": "auto",            // "auto" | "off" | "claude-code" | "codex" | "cursor" | "vscode" | "generic"
    "agent_behavior": "off",             // "strict" | "minimal" | "off" — see below
    "meta_fields": true,                 // true | false | ["_hints", "_budget_warning", ...]
    "compact_schemas": false             // strip advanced params from tool schemas (saves tokens)
  }
}
```

| Option | Default | Description |
|---|---|---|
| `tools.preset` | `"minimal"` | Tool preset — the number is the upper bound on the tool surface; framework-gated tools only appear when the framework is detected. `minimal` (11 tools, default — 10 preset members plus `load_tools`), `standard` (62 tools — covers >99% of real-world tool calls per session-log mining), `review` (33 tools), `architecture` (42 tools), `dev` (44 tools), `security` (36 tools), `design` (26 tools), `perf` (35 tools), `router` (10 tools — see [The router preset](#the-router-preset)), or `full` (every registered tool, opt-in). A preset is a *deferral*, not a restriction: everything outside it is registered but hidden, and `load_tools` pulls any of it in mid-session. `minimal` also defers the eight on-demand session meta-tools (`get_preset_info`, `get_session_analytics`, `get_optimization_report`, `get_coverage_report`, `get_real_savings`, `get_usage_trends`, `get_session_stats`, `plan_turn`); only `batch` and `load_tools` stay advertised by default. `tools.exclude` remains a hard restriction that `load_tools` cannot undo. |
| `tools.include` | — | Whitelist specific tools by name |
| `tools.exclude` | — | Blacklist specific tools by name |
| `tools.description_verbosity` | `"minimal"` | Per-tool description length. `minimal` = first sentence plus the routing sentence for tool-family members, with per-parameter prose stripped; `full` = the long-form descriptions; `none` = empty |
| `tools.instructions_verbosity` | `"minimal"` | Server-level instructions (the tool-routing block). `minimal` = the short key-tools block (~0.15K tokens); `full` ~2K tokens; `none` = empty |
| `tools.client_profile` | `"auto"` | Tailors the advertised surface to the connected host — see [Client profiles](#client-profiles). `auto` detects it from the `initialize` handshake, a profile name pins it, `off` disables the layer. Env override: `TRACE_MCP_CLIENT_PROFILE` |
| `tools.agent_behavior` | `"off"` | Behavior rules appended to instructions — see [Agent behavior rules](#agent-behavior-rules) |
| `tools.meta_fields` | `true` | Meta fields in responses (`_hints`, `_budget_warning`, etc.). Set `false` or list to narrow |
| `tools.compact_schemas` | `false` | Strip advanced/optional params from tool schemas. Cuts schema size ~42% (measured 2026-08-29) |

### Patch verification (`verify`)

`verify_patch` verifies a delegated one-shot patch in an **isolated temporary copy** of the working tree and only touches the real workspace when every check passes and the caller passed `apply_on_pass: true`. `get_task_context(mode: "pack")` writes a pack to `task_packs/<packId>.json`; `verify_patch` reads it, rejects unknown packs and paths outside the pack's allowlist, applies `files` (full new content) and `edits` (exact unique `old` → `new` replacements), and runs the pack's checks — or the configured checks below when the pack carries none. Failed attempts are counted per pack (3 by default); a call after exhaustion returns the last compact summary with `exhausted: true` and runs nothing. Full output is logged under `verify_logs/<packId>/attempt-<n>.log`, captured at 8 KiB per stream; checks default to a 60 s timeout (capped at 180 s). The copy excludes `.git` (whether a directory or a linked-worktree pointer file), `.next` and `.trace-mcp`; top-level `node_modules`, `vendor`, `target` and `dist` are copied (copy-on-write where the filesystem supports it, real copy otherwise) — never symlinked back to the workspace — so checks can resolve dependencies without an install or network access and cannot mutate the real tree. In-project symlinks are preserved as relative links resolving inside the copy; symlinks that leave the project root are skipped. Patch paths are validated on the real filesystem, so a path whose realpath escapes the project root (through a symlinked parent or target) is rejected, and writes never traverse a symlink. Writes are atomic temp + rename and preserve an existing target's mode (exec bit) in both the copy and the workspace. At least one check must resolve: a patch with no pack/config/detected checks fails verification (`error: "no_checks"`) and is never applied. When a check fails, the tool runs it once more on the unpatched copy. A check that already fails there says nothing about the patch, so it is left out and listed in `skippedChecks`, and the remaining checks decide. If none remain, or none could start (exit 127, tool not installed), the result is `no_checks` and nothing is applied.

```jsonc
{
  "verify": {
    "enabled": true,          // register the verify_patch tool (default true)
    "max_attempts": 3,        // 1..10 failed attempts before the pack is exhausted
    "run_detected": true,     // add conservative auto-detected checks for changed files
    "timeout_ms": 60000,      // 1000..600000; per-check default (capped at 180000)
    "checks": [               // shell commands run in the isolated copy
      { "name": "tests", "command": "npm test", "timeout_ms": 120000 }
    ],
    "protected_paths": []     // extra globs/prefixes a patch may never edit
  }
}
```

| Option | Default | Description |
|---|---|---|
| `verify.enabled` | `true` | Register `verify_patch`. `false` removes it from the tool surface |
| `verify.max_attempts` | `3` | Failed attempts allowed per pack (1..10) |
| `verify.run_detected` | `true` | Include conservative auto-detected checks: syntax checks (`node --check`, `php -l`, `python3 -m py_compile`, `gofmt -e`) and, when `node_modules` exists, `package.json` scripts (`test`, `lint`, `typecheck`, `build`, `check`) via the detected package manager. For a page created from scratch the TypeScript server also runs `web-quality` (static page checks), `web-sound`, `web-load` and `web-layout` (see below) |
| `verify.timeout_ms` | `60000` | Per-check default timeout in ms (1000..600000; each check is capped at 180000) |
| `verify.checks` | `[]` | `[{ name, command, timeout_ms? }]` — `command` is a shell string run in the isolated copy |
| `verify.protected_paths` | `[]` | Extra globs/prefixes (relative to the project root) a `verify_patch` may never edit, on top of the automatic check/test/manifest protection |

**Check protection.** A delegated patch never edits the checks that judge it. Paths that define tests, check helpers or build/test config — test files and directories, `package.json`, lockfiles, `tsconfig*.json`, `pytest.ini`, `conftest.py`, `build.rs`, `*.config.*`, `.trace-mcp.json`/`.trace.json`, literal helper scripts named by check commands or `package.json` scripts, and everything in `verify.protected_paths` — stay readable in the pack (`files`) but are left out of `allowedPaths` and rejected if a patch tries to create or change them. Dot-paths (`.github/`, `.claude/`, `.husky/`, `.mcp.json`, …) are rejected in create mode too, even under the `*` wildcard. A greenfield create patch may still scaffold a new manifest such as `package.json` for the first time. The pack also records sha256 digests of the protected check-defining files present at build time (`checkSources`) and verification refuses to run if any changed afterwards.

**Trust boundary.** `verify.checks[].command` is executed through the system shell (`/bin/sh -c`, or `cmd.exe /c` on Windows) inside the throwaway copy with your user's permissions — treat it with the same trust as a script in your own `package.json`. The runner never installs dependencies and never makes network calls by itself; only configure commands you would run in your own shell. Per-project overrides work like every other section (`projects["/abs/root"]` in the global config, or a project-local `.trace-mcp.json`).

**Page load check.** `web-load` runs the scripts of a newly created page and fails on an uncaught error at load. It needs no browser: the scripts run against a small built-in DOM in a separate Node process with no file access, no child processes, an empty environment and a 5-second limit per page. It proves only that the page starts, not that it looks or behaves right. When the page depends on a browser feature the built-in DOM lacks, the check passes with a `note` that starts with `not judged:`.

**Page layout check.** `web-layout` opens a newly created page at 390x844 and 1280x720 in an installed Chrome, Chromium or Edge (Brave on macOS) and fails when the page is wider than the screen, a control or canvas is cut off, text is cut off, covered or drawn on a canvas too small to read, a canvas is empty, or a canvas or button lies on another button. The browser runs headless with a throwaway profile and no network, for at most 20 seconds. It judges the page as it looks a few seconds after load, not later screens. Set `CHROME_BIN` to choose the browser; without one the check passes with a `not judged:` note. On the last attempt a layout problem or missing sound does not reject the page: it is applied and the problem is reported in the check's `note`.

**Page sound check.** `web-sound` runs only when the task asks for something that is heard, such as a ringtone, a melody or a metronome. It fails when the page's code has no audio at all. It does not listen to the result.

Both the TypeScript server and the Rust rewrite implement the `verify` section and the `verify_patch` tool with the same schema and behavior; the Rust server reads the same `verify` config key. Skipping checks that already fail without the patch is TypeScript-only for now.

### Progressive tool disclosure

A preset used to be permanent: a tool outside it was never registered, so the
session that saved schema tokens also lost the tool for the rest of its life.
That made the small presets a bad trade, and most sessions ran `full` and paid
the whole surface up front.

Since v3.3 a preset is a *deferral*. Tools outside it are registered but
disabled — absent from `tools/list`, so you don't pay their schemas — and the
always-available `load_tools` pulls any of them in mid-session:

```
load_tools()                                  # list what this session deferred
load_tools({ tools: ["taint_analysis"] })     # load one
load_tools({ preset: "architecture" })        # load a preset's worth
load_tools({ preset: "full" })                # load everything deferred
```

Configs written before v3.3 pinned `"preset": "full"` — that was the default at
the time, not a choice, and it kept those installs paying for the whole surface
long after the default moved. Upgrading rewrites that one value to the shipped
default, once and without asking, and records that it did so; set `full` (or any
other preset) yourself afterwards and no later upgrade will touch it. To go back
to the old behaviour, set `"preset": "full"` or run `load_tools({ preset: "full" })`.

Loading emits `notifications/tools/list_changed`, and clients that honour it
(Claude Code among them) re-read the larger surface and can call the new tools
directly. Clients that ignore the notification are not stuck: `load_tools`
returns each loaded tool's full JSON schema in its response, and the loaded tool
is immediately reachable through `batch` — `batch({ calls: [{ tool, args }] })`
— which is in every preset.

`batch` dispatches by name against the whole registry, deferred tools included,
so a deferred tool is callable through it *without* loading it first. That is
deliberate (it is what the `router` preset below is built on), and the price is
one round-trip's worth of schema you never see: you have to know the tool's
arguments, or read them from `load_tools`. `tools.exclude` is not reachable this
way — the exclusion is checked on the inner call names too, on both the local
and the daemon-backed path.

What escalation cannot do is widen `tools.exclude`. Exclusion stays a hard
restriction; `load_tools` reports those names under `blocked` and leaves them
off. If you want a tool gone, exclude it — don't rely on the preset.

A preset name that doesn't resolve — a typo, or a preset added in a version
newer than the one installed — falls back to `minimal` and logs a warning naming
the available presets. Before v3.12 it fell back to `full`, which turned a typo
in a flag set to save tokens into the full surface instead of the cheap one.
Failing toward the cheap surface costs at most one `load_tools` round-trip.

Measured `tools/list` cost of each preset on this repo with the shipped default
verbosity (serialized `name`/`description`/`inputSchema` chars, then o200k
tokens, 2026-12-26): `router` 5.1k / 1.2k,
`design` 11.8k / 2.8k, `perf` 18.8k / 4.5k, `minimal`
8.0k / 1.9k, `review` 18.9k / 4.5k, `security` 20.9k / 5.0k, `architecture`
21.5k / 5.1k, `dev` 26.0k / 6.3k, `standard` 30.2k / 7.3k, `full` 76.4k /
18.2k. Against `full`, that is a 66% cut on the widest role preset (`dev`) and
85% on the narrowest (`design`) — framework-gated tools are registered here only
where the repo's stack is detected, so a project on another stack pays more.
`load_tools` itself is 0.7k chars / 0.16k tokens of that — the price of making
the other ~75k characters optional. Setting
`description_verbosity: "full"` restores the long descriptions and roughly
doubles these figures (the 11-tool default becomes 14.8k chars / 3.5k tokens).

### The router preset

`"preset": "router"` advertises **no** code-intelligence tools at all — only the
session meta-tools that are never gated, `load_tools` and `batch` among them. Ten
tools, 1.2k tokens of `tools/list` (1.3k with its instructions), 93.5% below
`full` and 39% below the `minimal` default.

It is usable rather than crippled because the two halves cover each other:
`load_tools()` names the ~154 deferred tools (names only — the schemas are what
you are not paying for), and `batch` calls any of them directly. So the session
pays for a catalog instead of a surface, and there is no escalation round-trip
unless you want the schemas.

```jsonc
{ "tools": { "preset": "router" } }      // or: trace-mcp --preset router
```

It is **opt-in and will not become the default.** At ~1.3k tokens on the wire it
is ~0.8k cheaper than the shipped `minimal` default and ~17k cheaper than an
explicit `full`, but it takes away exactly the first-five-minutes tools that the
eager-load stamp exists to protect — and on a host that already defers tool
schemas itself (Claude Code's ToolSearch) that trade buys less. Take it if your
client has no tool deferral of its own, or if you are running many short
sessions where the surface is most of what you pay. For what other MCP
servers charge for the same surface, see [how trace-mcp
compares](/comparisons.html).

### Client profiles

The preset decides *how much* capability a session advertises. The client
profile decides what that particular host does not need to be told about.

The connected client names itself in the `initialize` handshake, so trace-mcp
knows whether it is talking to Claude Code, Codex, Cursor, VS Code, or something
it has never seen. Two things follow from that:

- **Tools the host already has are not advertised.** A CLI coding agent arrives
  with its own content search; offering ours alongside it costs schema tokens
  and gives the model two ways to do one thing. Suppression lists are short and
  deliberately conservative — `search_text` and `discover_hermes_sessions` today.
- **The instructions name the host's own tools.** The routing block is written
  for a host it cannot see, so it says "`read`, `content-match`, `glob` mean
  whatever yours are called". Once the handshake identifies the host it says
  `Read`/`Grep`/`Glob` on Claude Code and `shell` (cat/rg/find) with
  `apply_patch` on Codex.

The profile composes *after* the preset — it only removes names from whatever
the preset already advertised — and it never removes capability. A suppressed
tool stays callable by name, `load_tools({ tools: ["search_text"] })` puts it
back on `tools/list`, and `"client_profile": "off"` (or
`TRACE_MCP_CLIENT_PROFILE=off`) disables the layer entirely. An unrecognised
host resolves to `generic`, which suppresses nothing.

Measured on a live `initialize` + `tools/list` round-trip against the built
server, default `minimal` preset and default `minimal` verbosity (serialized
`name`/`description`/`inputSchema` chars + instructions, 2026-12-26):

| Client | instructions | `tools/list` | advertised | handshake total |
|---|---|---|---|---|
| `generic` (or `client_profile: "off"`) | 555 | 8,035 | 11 | 8,590 |
| `claude-code` | 812 | 7,237 | 10 | 8,049 (−6.3%) |
| `codex` | 841 | 7,237 | 10 | 8,078 (−6.0%) |
| `cursor` | 837 | 7,237 | 10 | 8,074 (−6.0%) |

The instructions grow slightly because the profile appends one line naming what
it hid and how to get it back — without it a suppressed tool is invisible, since
`load_tools()` lists what the *preset* deferred and a suppressed tool is inside
the preset.

Every `tools.*` option works from a project-local config file (`.trace/.config.json`) as well as the global one — none of them are global-only. The tool surface is built once per MCP session, so a change takes effect on the next session (restart the MCP client); the daemon does not need restarting.

### Agent behavior rules

`tools.agent_behavior` appends generic discipline rules (anti-sycophancy, anti-fabrication, goal-driven execution, 2-strike session hygiene, no drive-by refactors) to the server instructions. These are client-agnostic — every MCP-compatible client (Claude Code, Cursor, Codex, Windsurf, …) receives them.

| Value | What ships | When to use |
|---|---|---|
| `"off"` *(default)* | Nothing | Default — you already manage agent behavior elsewhere (CLAUDE.md, [tweakcc](tweakcc.md)), or don't want opinionated rules |
| `"minimal"` | One rule: never fabricate paths/symbols/APIs — call `search`/`get_symbol`/run the command | Minimal nudge tied to trace-mcp tool use, no personality prescription |
| `"strict"` | 8 rules: no flattery, disagree on wrong premises, never fabricate, stop when confused, goal-driven execution, verify before reporting "done", 2-strike rule, surgical changes only | Max-tier default — aligns agent behavior across a team |

**Auto-set by `trace-mcp init`:** picking the **Max** enforcement level writes `"agent_behavior": "strict"` to your global config. Picking Base/Standard writes `"off"`. Re-run `init` to change tiers — the value updates idempotently.

**Why it lives in MCP instructions (not CLAUDE.md or tweakcc):**
- Cross-client — Cursor/Codex/Windsurf users get the same behavior without CC-specific setup.
- Auto-updates on `npm upgrade trace-mcp` — no re-init required to pull new rule wording.
- Single source of truth alongside the tool-routing block.

If you want to override in one project without affecting others, put `"agent_behavior": "off"` (or any other value) in that project's `.trace/.config.json` — per-project config takes precedence over global.

### 4-tier resolution system

Every edge in the call graph carries a `resolution_tier` indicating how it was resolved:

| Tier | Source | Confidence |
|---|---|---|
| `scip_resolved` | Offline SCIP index ingestion (opt-in) | Compiler-grade (highest) |
| `lsp_resolved` | LSP call hierarchy | Compiler-grade |
| `ast_resolved` | Tree-sitter + module resolution | Static AST (default) |
| `ast_inferred` | Heuristic inference from imports | Medium |
| `text_matched` | Name/text similarity matching | Lowest |

The `get_call_graph` tool reports a `resolution_tiers` summary showing the distribution across all edges, so you can see how much of the graph has compiler-grade confidence.

---

## Topology & subprojects

trace-mcp includes a **topology layer** for cross-service analysis and a **subproject layer** for linking dependency graphs across subprojects within a project.

A **subproject** is any working repository that is part of your project's ecosystem: microservices, frontends, backends, shared libraries, CLI tools, etc. Each directory with its own root marker (`package.json`, `composer.json`, `go.mod`, etc.) is a subproject. A project contains one or more subprojects; the project itself is not a subproject. Subprojects can live inside the project directory (e.g. `project/frontend/`) or outside it (added manually via `subproject add`).

Both topology and subprojects are **enabled by default** — every indexed project auto-detects its subprojects.

```jsonc
{
  "topology": {
    "enabled": true,           // default: true — enable topology + subproject tools
    "auto_discover": true,     // default: true — auto-detect and register subprojects on indexing
    "auto_detect": true,       // default: true — auto-detect from Docker Compose
    "repos": [],               // additional repo paths to include in topology
    "contract_globs": []       // explicit contract file patterns (e.g. ["api/openapi.yaml"])
  }
}
```

| Option | Default | Description |
|---|---|---|
| `topology.enabled` | `true` | Enable topology and subproject tools |
| `topology.auto_discover` | `true` | Auto-detect and register subprojects on every index |
| `topology.auto_detect` | `true` | Auto-detect subprojects from Docker Compose / workspace structure |
| `topology.repos` | `[]` | Additional repo paths to include in the topology graph |
| `topology.contract_globs` | — | Explicit paths to API contract files (relative to project root) |

### Auto-discovery flow

Auto-discovery records services for topology and contract linking. It does not
index every discovered service as a separate project. An index of a registered
parent can cover its child services; otherwise `doctor` reports them as
unindexed candidates without failing its exit code. To index a candidate you
actually work on, run `trace-mcp add <path>` with that service's repository root
(`--allow-overlap` may be needed if a registered parent covers it).
`trace-mcp subproject sync` refreshes contracts and client calls but does not
create an index. Trace state directories are excluded from new discovery and
legacy entries under them are removed when the topology database opens.

When a project is indexed (via `serve`, `serve-http`, or `index`):

1. **Subprojects are detected** within the project root using these strategies (in order):
   - **Docker Compose** — parses `docker-compose.yml` / `compose.yml` for service definitions
   - **Flat workspace** — scans first-level subdirectories for root markers (`package.json`, `composer.json`, `go.mod`, etc.). Requires ≥2 found (e.g. `project/frontend/` + `project/backend/`)
   - **Grouped workspace** — scans two levels deep (`root/group/service/`). Requires ≥2 found (e.g. `project/org/service-a/` + `project/org/service-b/`)
   - **Monolith fallback** — treats the project root as a single subproject
2. Each detected subproject is **registered** and bound to the project in `~/.trace/topology.db`
3. **API contracts** are parsed (OpenAPI, GraphQL SDL, Protobuf) for each subproject
4. Code is **scanned** for HTTP/gRPC client calls (fetch, axios, Http::, requests, etc.)
5. Client calls are **matched** to known endpoints from other subprojects
6. **Cross-subproject edges** are created

This is non-blocking — the server starts immediately, and subproject syncs in the background.

### Disabling

To disable auto-discovery while keeping topology tools:
```jsonc
{ "topology": { "enabled": true, "auto_discover": false } }
```

To disable everything:
```jsonc
{ "topology": { "enabled": false } }
```

### Subproject CLI

```bash
# Add a subproject (can be inside or outside project dir)
trace-mcp subproject add --repo=../service-b --project=. [--contract=openapi.yaml] [--name=my-service]
trace-mcp subproject remove <name-or-path>
trace-mcp subproject list [--project=.] [--json]
trace-mcp subproject sync
trace-mcp subproject impact --endpoint=/api/users [--method=GET] [--service=user-svc]
```

### Supported contract formats

| Format | Auto-detected files |
|---|---|
| **OpenAPI / Swagger** | `openapi.yml`, `openapi.yaml`, `openapi.json`, `swagger.yml`, `swagger.yaml`, `swagger.json`, `api-spec.yml`, `api-spec.yaml`, `api-spec.json` |
| **GraphQL SDL** | `schema.graphql`, `schema.gql` |
| **Protobuf / gRPC** | `*.proto` |

### Supported client call patterns

The scanner detects HTTP/gRPC/GraphQL calls in 12+ patterns across all supported languages:

| Pattern | Languages | Example |
|---|---|---|
| `fetch()` | JS/TS | `fetch('/api/users')` |
| `axios.*()` | JS/TS | `axios.get('/api/users')` |
| `Http::*()` | PHP/Laravel | `Http::post('/api/orders')` |
| `requests.*()` | Python | `requests.get('https://api.example.com/users')` |
| `http.Get/Post()` | Go | `http.Get("http://svc/api/users")` |
| `RestTemplate.*()` | Java/Kotlin | `.getForObject("/api/users")` |
| gRPC stubs | All | `client.GetUser()` |
| GraphQL operations | All | `query GetUser { ... }` |

### Cross-project tools

Every MCP session is still attached to exactly one project (see [stdio vs HTTP](#stdio-vs-http--choosing-your-setup)) — but two tools let an agent reach across to any OTHER project already registered with trace-mcp, without opening a second MCP connection:

- **`list_projects`** — lists every project in `~/.trace/registry.json` (root, name, type, last-indexed timestamp), plus known subprojects when topology is enabled for the current session.
- **`call_project_tool { project, tool, args }`** — runs any of the {{ site.data.counts.tools }} normal trace-mcp tools against a DIFFERENT registered project's already-indexed data and returns that tool's response verbatim. `project` must be a root from `list_projects`; an unregistered root or an unknown `tool` name returns a structured `{ error: { code, message, data } }` payload instead of throwing.

This is read-only relay wiring — it never starts indexing or a file watcher for the target project. In the HTTP daemon, a target project already warm in memory is served directly; a cold one is opened on demand via the same read-mostly path used for on-demand subprojects. Under `stdio` (no daemon), the target project's existing index database is opened directly; a project that has never been indexed cannot be relayed to.

No existing tool's schema changes because of this — `call_project_tool` dispatches to the target project's own registered handler for `tool`, so that tool's contract is exactly what it is when called directly.

---

## Supported MCP clients

trace-mcp supports **47 MCP clients** from one shared registry (`packages/app/src/shared/mcp-detector-registry.ts`), used by `trace init`, `trace clients`, the desktop app's MCP Clients tab and its detector. `trace init` (or `trace-mcp init`) writes a `trace` server entry into each automatic client's native config (with `trace-mcp` legacy compatibility preserved). Pick clients interactively, or pass `--mcp-client <name>` for non-interactive runs.

- **40 auto-wired** — 27 with global + project config (Claude Code, Claw Code, Cursor, Windsurf, Continue, Junie, Codex, AMP, Factory Droid, Zed, OpenCode, Qwen Code, Kiro, Auggie, Devin CLI, OMP, Pi, Roo Code, Amazon Q Developer CLI, MiMo Code, Grok CLI, Mistral Vibe, Crush, Mastra Code, Open Interpreter, Codewhale, Autohand Code) and 13 global-only (Claude Desktop, Hermes Agent, Cline, KiloCode, Antigravity, MiniMax Code, Kimi Code CLI, Orchestrator, GitHub Copilot CLI, Command Code, Goose, Muse Code, Memcode).
- **7 manual rows** — Trae (project `.trae/mcp.json` is auto-wired; global setup is manual), JetBrains AI Assistant, Warp, Aider, OpenHands, Gemini CLI and Docker Agent. The desktop app shows **Set up manually…** with a copyable command or snippet; the CLI reports them as `unmanageable` and never invents a config file.

Per-client guides, exact config paths, formats, pickup hints and manual steps: [all 47 clients](clients/index.md) · [what trace init installs](/what-trace-init-installs.html).

**Format families:**

- **JSON / JSONC `mcpServers`** — Claude Code, Claw Code, Claude Desktop, Cursor, Windsurf, Continue, Junie, Cline, KiloCode, Antigravity, MiniMax Code, Kimi Code CLI, Qwen Code, GitHub Copilot CLI, Kiro, Auggie, Devin CLI, OMP, Pi, Command Code, Roo Code, Amazon Q Developer CLI, Trae (project), Factory Droid (entries stamped `type: "stdio"`), Mastra Code and Memcode.
- **JSONC special shapes** — AMP (`amp.mcpServers` dotted key), Zed (`context_servers` entries stamped `source: "custom"`), OpenCode and MiMo Code (`mcp.<name>` v1 or `mcp.servers.<name>` v2, preserving the file's existing shape), and Muse Code (`mcpServers` with required root `schema_version: 1`).
- **Codewhale JSON** — `servers` or its `mcpServers` alias (exactly one per file; the writer keeps the key the file already uses, defaults to `servers`, and never adds the other).
- **Autohand Code JSON** — `mcp.servers` array of `{ name, transport, command, args }` entries, keyed by `name` (`stdio` transport).
- **TOML** — Codex, Grok CLI and Open Interpreter (`[mcp_servers.trace]`), Mistral Vibe (`[[mcp_servers]]` with `name = "trace"` and `transport = "stdio"`).
- **YAML** — Hermes Agent (`mcp_servers.trace`), Goose (`extensions.trace` with `type: stdio`, `cmd`, `args`).
- **Legacy JSON** — Crush (global `~/.config/crush/crush.json` or project `.crush.json` / `crush.json`, top-level `mcp.trace`).
- **Orchestrator connector** — daemon-managed `ao connector add trace -- <launcher> serve`; a legacy `trace-mcp` connector is migrated to `trace`. Existing sessions keep the connectors they started with — restart the Orchestrator session after init/update.
- **Manual clients** — no writable config file trace-mcp can safely own: JetBrains AI Assistant (Settings → Tools → AI Assistant → MCP; "Import from Claude" if Claude Desktop is configured), Warp (Settings → Agents → MCP servers → paste JSON; enable "File-based MCP servers" to inherit trace from `~/.claude.json`), Trae global setup, Aider, OpenHands, Gemini CLI and Docker Agent.

**Keep in mind:**

- **Windsurf paths** — current builds read `~/.codeium/windsurf/mcp_config.json`; the legacy `~/.windsurf/mcp.json` is edited when that is the file you have. Project scope writes `.windsurf/mcp.json`. Also writes `.windsurfrules`.
- **Codex** — a legacy `[mcp_servers.trace-mcp]` table is detected and renamed on `init`, and Codex reads `config.toml` once at startup, so restart it after `init`/`clients update` (see [Verifying the Codex connection](#verifying-the-codex-connection)).
- **Claude Desktop** — quit Claude.app before `init`; it overwrites foreign keys on preference flush.
- **Cline / KiloCode / Roo Code** — VS Code clients using `User/globalStorage/...`. Cline and KiloCode are global-only; Roo Code also has a project `.roo/mcp.json`. The newer Kilo CLI (≥ v7) uses a `~/.config/kilo/kilo.jsonc` shape trace does not write — configure that manually.
- **Antigravity** — `~/.gemini/config/mcp_config.json`, global-only; separate from the deprecated Gemini CLI's `~/.gemini/settings.json`, which trace no longer reads or writes.
- **MiniMax Code** — `~/.minimax/mcp.json` (existing legacy `~/.mavis/...` files are edited where they live). Restart the app and verify the server appears (their v3.0.48 runtime has a known non-builtin pickup bug).

> `<VS Code User>` is `~/Library/Application Support/Code/User` (macOS), `%APPDATA%\Code\User` (Windows), or `~/.config/Code/User` (Linux).

**Enforcement tiers (Claude Code / Claw Code / Claude Desktop only):**
- **Base** — `CLAUDE.md` block with tool routing rules.
- **Standard** — Base + PreToolUse guard hooks that intercept built-in Read/Grep/Glob.
- **Max** — Standard + tweakcc system-prompt patches and strict agent-behavior rules.

For all other clients only the Base tier applies — there is no equivalent of Claude Code hooks or tweakcc in those tools.

### Verifying the Codex connection

Codex reads `config.toml` once at startup, so **restart it after every
`init` or `clients update`** — otherwise the entry sits on disk while the
running session still uses the old config. Then verify from either side:

- Inside Codex, run `/mcp` — the `trace` server should list as connected.
- From a shell, run `codex mcp list` — same check without opening a session.
- From this repo, run `trace-mcp clients status --client codex` (add
  `--scope project` for the `<project>/.codex/config.toml` layer) — anything
  but `up_to_date` names the drifted field in `staleReason`, and
  `trace-mcp clients update codex` rewrites it.

### Renaming `trace-mcp` → `trace`: what `init` can and can't reach

MCP clients advertise every tool prefixed with the server key, so the rename
also renames the tool prefix a client-side config may reference in full:
`mcp__trace-mcp__search` becomes `mcp__trace__search`. `trace init` (and the
post-update migration that runs automatically when the daemon starts after
an upgrade) rewrites this everywhere it owns the file:

- The `mcpServers` entry itself, in every supported client above.
- Claude Code / Claw Code **permission allowlist entries**
  (`permissions.allow` / `permissions.deny`) and **hook `matcher` strings**,
  in both the global `settings.json` and the project-scoped
  `settings.local.json`.

**What stays manual.** Anything you wrote yourself outside those specific
fields is not touched — most commonly, tool names spelled out in your own
prose inside `CLAUDE.md` / `AGENTS.md` (`init` only rewrites the routing
block it generated, not arbitrary text you added), or a permission/hook
config in a file trace-mcp doesn't manage the shape of. If a tool call stops
matching a hook, or an allowlisted tool starts re-prompting for approval
after upgrading, grep your own config for `mcp__trace-mcp__` and replace it
with `mcp__trace__`.

### Multica workspace agents

Multica agents don't run `trace-mcp init` — each agent's MCP wiring is set directly with `multica agent update --mcp-config-file <json>` (or `agent create --mcp-config-file` on first setup), scoped to that one agent. An agent with no `mcp_config` inherits the machine's own MCP setup, so its preset is whatever `tools.preset` says in `~/.trace/.config.json` (`minimal` unless you changed it).

Setting `mcp_config` does **not** override the inherited `trace-mcp` entry by name — Multica launches that agent with `--strict-mcp-config`, so it gets *only* the servers you list. Everything else the machine provides (user-scope servers, plugin servers, hosted connectors) disappears for that agent. List every server the role still needs, not just `trace-mcp`:

```json
{
  "mcpServers": {
    "trace-mcp": { "command": "trace-mcp", "args": ["serve", "--preset", "dev"] },
    "context7": { "command": "context7-mcp", "args": [] }
  }
}
```

`--preset` is an option of the `serve` subcommand — `args` without `serve` starts nothing.

```bash
multica agent update <agent-id> --mcp-config-file ./trace-mcp-dev.json
```

> **Check that the agent's installed `trace-mcp` supports `--preset` before rolling this out.** The flag shipped after 3.11.0; an older binary exits immediately with `unknown option '--preset'`, and because a dead MCP server is silent, the agent simply runs with **zero** trace-mcp tools instead of a smaller set. Verify with `trace-mcp --help | grep -- --preset` on the machine the agent runs on. Same trap applies to a `command` pointing at a build inside a per-task working directory — those get cleaned up.

The role → preset matrix used in the trace-mcp workspace itself (adjust to your own roles):

| Agent role | Preset | Why |
|---|---|---|
| Independent code review | `review` | rename-safety, quality gates, risk/impact assessment — no refactor or design tools |
| Security audit | `security` | `scan_security`, `taint_analysis`, SBOM, config audit — no refactor/design tools |
| Design/UX review | `design` | component tree, screens, navigation, state — no security/perf tools |
| Implementation & bugfixing | `dev` | refactor + codemod tools (`apply_rename`, `extract_function`, `change_signature`) |
| Performance analysis | `perf` | `analyze_perf`, complexity/coupling trends, risk hotspots |

`multica agent update --mcp-config*` **replaces** the agent's entire `mcp_config` — it does not merge. If the agent already has other private MCP servers configured, read them back first (only a workspace owner/admin can; `mcp_config` reads redacted for agent actors) and include them in the new payload, or the update will silently remove them.

If you can't read it back (agent actors can't), you can still recover the *set* of servers a past run had from Claude Code's own connection logs on the machine that ran it — `~/Library/Caches/claude-cli-nodejs/<encoded-workdir>/mcp-logs-<server>/` has one directory per connected server. Under `--strict-mcp-config` that listing is exactly the config's server set; only each server's argv is still unknown.

The desktop app's MCP Clients screen shows this wiring read-only (Multica agents section): workspace-library assignment, custom-config presence, and the preset when the raw config is readable. Writing `mcp_config` from the app is intentionally not offered — use the `multica` CLI above.

---

## stdio vs HTTP — choosing your setup

trace speaks MCP over two transports. Which one to pick depends on whether you want a process per repo or one long-lived daemon serving many projects.

### stdio — recommended for per-repo agent sessions

`trace serve` runs the server over stdio. Your MCP client launches one process per session with the working directory set to the repo you opened, so the project is auto-detected from there — no URL, no `?project=`, and each session is isolated to its own repo. No daemon is required: it runs in-process, and if a daemon happens to be running it transparently reuses the warm index.

Wire it up without touching a committed file:

```bash
# Across all your projects (stored in ~/.claude.json, not committed):
claude mcp add --scope user trace -- npx -y trace-mcp@latest serve

# Just one project, not committed (local scope):
claude mcp add --scope local trace -- npx -y trace-mcp@latest serve
```

To share one config with the whole team, commit a portable stdio entry to `.mcp.json` — it carries no machine-specific URL or path:

```json
{
  "mcpServers": {
    "trace": { "command": "npx", "args": ["-y", "trace-mcp@latest", "serve"] }
  }
}
```

Each developer's session spawns its own per-repo process; nothing is shared or hardcoded. Avoid committing an absolute HTTP URL such as `http://127.0.0.1:3741/mcp?project=/Users/you/...` — that path only exists on your machine and would break for everyone else.

### HTTP daemon — one warm index shared across many projects

`trace serve-http` runs a long-lived daemon (default `127.0.0.1:3741`) that holds warm indexes for several registered projects and backs the desktop app. MCP clients connect with the target project in the URL:

```
http://127.0.0.1:3741/mcp?project=/absolute/path/to/repo
```

Holding several indexes warm is what the daemon costs you in RAM: [daemon memory](daemon-memory.md) breaks the resident set down region by region and names the knob that bounds each one.

The daemon multiplexes projects — one process serves all of them — but each MCP registration is bound to a single project via `?project=` (or, for clients that cannot append a query string, the `X-Trace-Project` header or `params._meta["traceMcp/projectRoot"]`). Pick this when you want one warm index reused across sessions and tools and you're comfortable managing the per-registration URL. For one-session-per-repo workflows, stdio is simpler.

> **The daemon's boundary is loopback Host + the app origin + a per-install token.** `serve-http` rejects non-loopback `Host` headers and foreign or `null` browser `Origin`s, sends no wildcard CORS headers, and requires the random token at `<data-dir>/daemon-token` (mode `0600`) on state-changing `/api/*` routes; the desktop app receives that token through preload and calls from its `trace-app://app` origin. `?project=` / `X-Trace-Project` / `params._meta["traceMcp/projectRoot"]` can still name any directory on the machine to an allowed caller — on loopback that grants nothing extra, because anything able to reach the port already runs as you and can read those files directly. Binding elsewhere hands that power to the network, so a non-loopback `--host` is refused unless you also pass `--allow-remote`; that disables the loopback `Host` check, and you are expected to put your own authentication (SSH tunnel, reverse proxy, VPN) in front of the port. `GET /api/settings` masks `ai.api_key` and `PUT /api/settings` rejects changes to command-bearing settings (`lsp.servers`, `scip.indexers`, `verify.checks`); edit those in the local config file. See [SECURITY.md](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/SECURITY.md#daemon-http-boundary).

> **One project per session.** Both transports resolve exactly one project per MCP session — stdio from the working directory, HTTP from `?project=`. A single session cannot query across repositories today; to work with several repos, register each (`trace add <path>`) and add one MCP entry per repo (HTTP) or open one session per repo (stdio). Cross-repo queries inside a single session — useful for multi-repo/pseudo-monorepo setups — are tracked as an enhancement in [#199](https://github.com/nikolai-vysotskyi/trace-mcp/issues/199).

| | stdio | HTTP daemon |
|---|---|---|
| Process model | one per session | one shared daemon |
| Project scope | auto-detected from cwd | `?project=` per registration |
| Config | command, no URL | URL with absolute path |
| Warm-index reuse | per session (shared if a daemon is running) | always shared |
| Best for | per-repo agent sessions, committed team config | desktop app, many projects, one shared index |

> **Why daemon-backed is the default.** stdio sessions prefer a running daemon (`auto_spawn_daemon`, on by default) because the trade that once argued against it no longer holds: proxied sessions stay thin, the first answer is served from the on-disk index snapshot without waiting for the daemon, and write work (reindexing) happens once in the daemon instead of once per session. A session on its own is fine for one-shot or sandboxed use (`TRACE_MCP_NO_DAEMON=1`); past a couple of concurrent sessions the shared daemon is cheaper on both memory and CPU. The resident-set breakdown behind this is in [daemon memory](daemon-memory.md).

#### Daemon residency and heap guard

Two global config keys bound how many project indexes the daemon holds warm. The
Rust daemon reads both (plus env overrides) when it starts; restart to pick up
a change:

| Key | Rust daemon default | Env override | Effect |
|---|---|---|---|
| `daemon_eager_load_projects` | **4** (`0` = unlimited) | `TRACE_MCP_EAGER_LOAD_PROJECTS` | Startup eager-load cap and steady-state LRU ceiling. Projects above the cap stay registered and lazy-load on first request. |
| `project_idle_unload_minutes` | **30** (`0` disables the TTL rule) | `TRACE_MCP_PROJECT_IDLE_UNLOAD_MINUTES` | Unloads a resident project idle past the TTL. Also derives `session_idle_ttl` as half the value, clamped to 5–60 min. |

The ceiling ignores projects that are `starting`/`indexing` or pinned by a live
session, so it stays best-effort while work is in flight. See [daemon
memory](daemon-memory.md) for the measured cost per resident project (~100 MB).

The heap guard samples **physical footprint** (`phys_footprint` on macOS via
`proc_pid_rusage`; RSS fallback elsewhere) every 60 s against the configured
ceiling (`heap_limit_mb`, default 4096 MB). Warn fires once at 75 % and restart
requires 3 consecutive eligible ticks at 87 %; overrides are
`TRACE_MCP_HEAP_WARN_MB`, `TRACE_MCP_HEAP_RESTART_MB`, and
`TRACE_MCP_HEAP_GUARD=0` disables the guard. Restarts are blocked during the
30 s startup grace, while bootstrap runs, and while any project is indexing.
RSS is still reported alongside footprint in vitals logs and
`GET /debug/memory`. After index/reindex completion, during the idle sweep and
before each guard sample, empty allocator pages are returned to the OS
(`malloc_zone_pressure_relief` on macOS, `malloc_trim` on Linux).

The legacy TypeScript `serve`/`serve-http` processes also run an opportunistic
V8 GC policy for repeated heavy tool calls: after a large tool response (for
example a `get_task_context` pack) and when `heapUsed` crosses a soft threshold
(default 256 MB). It is safe when V8 GC is unavailable and is tuned with
`TRACE_MCP_SERVE_GC_MB` (MB; `0` disables) or `TRACE_MCP_SERVE_GC=0`.

---

## Hermes Agent sessions

Hermes Agent (NousResearch) stores conversations in a SQLite database at `$HERMES_HOME/state.db` (default `~/.hermes/state.db`) plus one DB per profile under `<home>/profiles/<name>/state.db`. trace reads these read-only and exposes them through:

- `discover_hermes_sessions` — MCP tool that lists sessions without mining or indexing them.
- `mine_sessions` — if you pass a `project_root`, the decision miner also walks every Hermes session it can see and records any decisions it finds under that project. When `project_root` is absent Hermes is skipped entirely — global conversations are deliberately not attributed to a guessed project.

Hermes sessions are global (no per-project binding in the upstream schema). Do not expect project scoping on the provider side.

```jsonc
{
  "hermes": {
    "enabled": "auto",       // "auto" (default) | true | false
    "home_override": null,   // override $HERMES_HOME / ~/.hermes resolution
    "profile": null          // scope discovery to <home>/profiles/<name>/
  }
}
```

With `enabled: "auto"` the provider is registered at boot; discovery returns an empty list when no `state.db` exists, so there is no penalty on machines that don't use Hermes.

---

## Environment variables

| Variable | Description |
|---|---|
| `TRACE_MCP_LOG_LEVEL` | Log level (debug, info, warn, error) |
| `TRACE_MCP_ENGINE` | Engine selection: `rust` (default), `ts` (legacy Node.js/TypeScript), or `auto` (compatibility alias for `rust`). Invalid values behave as `ts`. Overrides `launcher.env`; see [Engine selection](#engine-selection). |
| `TRACE_ENGINE` | Shorter alias for `TRACE_MCP_ENGINE`; `TRACE_MCP_ENGINE` wins when both are set. |
| `TRACE_MCP_NO_RUST` | Set to `1` to force the legacy TypeScript/Node engine (highest precedence). |
| `TRACE_MCP_RUST_BIN` | Diagnostic/execution override for the Rust binary path; never persisted. |
| `HERMES_HOME` | Override for Hermes Agent storage root (default `~/.hermes`). Read by `discover_hermes_sessions` and the Hermes session provider. |
| `TRACE_MCP_COMPUTE_TIMEOUT_MS` | Wall-clock ceiling for one heavy graph traversal (default `15000`). |
| `TRACE_MCP_COMPUTE_RSS_MB` | Resident-memory ceiling checked during a traversal (default `3000`). |
| `TRACE_MCP_COMPUTE_MAX_ITERATIONS` | Iteration ceiling for one traversal (default `2000000`). |
| `TRACE_MCP_NO_COMPUTE_GUARD` | Set to `1` to disable all compute ceilings (debugging). |
| `TRACE_MCP_EAGER_LOAD_PROJECTS` | Override `daemon_eager_load_projects` for the Rust daemon (default `4`; `0` = unlimited). |
| `TRACE_MCP_PROJECT_IDLE_UNLOAD_MINUTES` | Override `project_idle_unload_minutes` for the Rust daemon (default `30`; `0` disables the TTL rule). |
| `TRACE_MCP_PRUNE_MISSING_PROJECTS` | Override `prune_missing_projects` (default `true`); `0`/`false`/`off` keeps registered projects whose folder no longer exists. |
| `TRACE_MCP_HEAP_WARN_MB` / `TRACE_MCP_HEAP_RESTART_MB` | Override the heap guard's warn/restart thresholds (default 75 % / 87 % of `heap_limit_mb`). |
| `TRACE_MCP_HEAP_GUARD` | Set to `0` to disable the daemon heap guard. |
| `TRACE_MCP_SERVE_GC_MB` | Soft heap threshold (MB) for opportunistic V8 GC in long-lived `serve`/`serve-http` processes (default `256`; `0` disables). Collects after heavy tool responses (e.g. `get_task_context` pack) and on a 60 s heap check. |
| `TRACE_MCP_SERVE_GC` | Set to `0` to disable the serve/stdio opportunistic GC policy. |

### Engine selection

The Rust engine is the default. The legacy Node.js/TypeScript engine remains
available as an explicit fallback/opt-in: choose **Node.js** in the desktop
app's **Settings → Engine**, or set `TRACE_MCP_ENGINE=ts` /
`TRACE_MCP_NO_RUST=1`. The desktop control writes
`TRACE_MCP_ENGINE="rust"` or `TRACE_MCP_ENGINE="ts"` to
`~/.trace/launcher.env` atomically (preserving every other key and comment)
and restarts the app's daemon; connected MCP sessions pick the change up on
their next start. Precedence, highest first:

1. `TRACE_MCP_NO_RUST=1` → legacy `ts`
2. `TRACE_MCP_ENGINE` / `TRACE_ENGINE` in the environment (`rust`, `ts`, or
   `auto`; invalid → `ts`) — an environment value also overrides the desktop
   app's control until unset
3. persisted `TRACE_MCP_ENGINE` / `TRACE_ENGINE` in `~/.trace/launcher.env`
   (absent or empty → default `rust`; present-but-invalid, e.g. `TS` or
   `node`, → safe `ts` fallback)
4. default `rust`

`auto` is a compatibility alias for `rust` and resolves the same way. When
`rust` (or `auto`) is requested but no usable Rust binary is found, the
launcher logs the fallback (naming the resolved engine) and uses Node.js. A
missing engine key takes the `rust` default; only a key that is present with an
unrecognized value falls back to `ts` in every resolver (shell/PowerShell
shims, native launcher, desktop app Settings and postinstall).

Existing installs upgraded to this release converge on the next npm
postinstall or desktop-app update: a persisted `auto`, or a legacy
`launcher.env` with no engine key, is rewritten as `TRACE_MCP_ENGINE="rust"`
once a usable Rust binary is present. An explicit persisted
`TRACE_MCP_ENGINE="ts"` (user opt-out, including the desktop app's Settings
control) is preserved and never auto-migrated; an install without a usable
Rust binary keeps the key-free TS fallback shape.

The stable launcher routes only **server invocations** — `serve`,
`serve-http`, bare `--preset NAME` / `--preset=NAME`, or no arguments — to the
Rust engine. Every other CLI subcommand still execs Node `dist/cli.js`, even
when a Rust binary is installed: `init`, `index`, `index-file`, `status`,
`list`, `add`, `remove`, `prune`, `doctor` (`repair`), `guide`, `clients`,
`consent`, `savings`, `daemon`, `classify-env`, `outline`, `search`, `symbol`,
plus the commands the Rust CLI marks unported — `setup-hooks`, `upgrade`,
`split`, `detect-llm`, `ci-report`, `check`, `scan-security`, `bundles`,
`subproject`, `memory`, `analytics`, `benchmark`, `eval`, `visualize`,
`install-app`, `ask`, `blast`, `export-security-context` — and `oneshot`,
which exists only in the TypeScript CLI. (`launcher status` / `launcher path`
are answered in-process by the native launcher; command aliases such as
`sub`, `mem`, `viz` and `impact` follow their primary subcommands.)

### Compute ceilings

`get_call_graph`, `get_change_impact`, `get_dependency_diagram`,
`get_circular_imports`, `find_usages` and `get_pagerank` tick a per-call guard
inside their traversal loops. When a ceiling is hit the tool returns the
**partial** result with a `_budget_exceeded` field naming the ceiling, the
limit, and the elapsed time — never a tool-call error — and the daemon log
gets one `Compute budget exceeded` line with the tool name.

The defaults come from `scripts/bench-compute-guard.ts`: a deliberately heavy
`get_call_graph` (37,449 symbols, depth 5) consumes 79,577 ticks in ~85 ms, so
every ceiling sits one to two orders of magnitude above anything a real query
reaches. Measured tick overhead on that same query is within run-to-run noise
(−2.7% … +2.1% across five runs).

---

## CLI

*(All commands support both `trace <command>` and legacy `trace-mcp <command>` aliases.)*

```bash
# Setup
trace init                 # One-time global setup (MCP clients, hooks, CLAUDE.md)
trace add [dir]            # Register a project for indexing
trace list                 # List all registered projects
trace upgrade [dir]        # Upgrade all projects (or specific one) — migrations + reindex

# Server
trace serve                # Start MCP server (stdio transport)
trace serve-http           # Start HTTP/SSE server (default: 127.0.0.1:3741)
  -p, --port <port>        # Custom port
  --host <host>            # Custom host (loopback only unless --allow-remote)
  --allow-remote           # Permit a non-loopback --host (disables loopback Host/Origin checks)

# Manual indexing
trace index <dir>          # Index a project directory
  -f, --force              # Force reindex all files

# Subprojects (= services bound to projects)
trace subproject add       # Add a subproject to a project
  --repo <path>            # Subproject/service path (required)
  --project <path>         # Project this subproject belongs to (required)
  --contract <paths...>    # Explicit contract file paths
  --name <name>            # Display name
trace subproject remove <name-or-path>   # Remove a subproject
trace subproject list                    # List subprojects
  --project <path>         # Filter to a specific project
  --json                   # Output as JSON
trace subproject sync                    # Re-scan all subprojects
trace subproject impact                  # Cross-subproject impact analysis
  --endpoint <path>        # Endpoint path pattern
  --method <method>        # HTTP method filter
  --service <name>         # Service name filter
  --json                   # Output as JSON

# Hooks
trace setup-hooks          # Install guard hook (blocks Read/Grep/Glob/Bash on code + Agent(Explore))
  --global                 # Install globally
  --uninstall              # Remove hook

# What trace-mcp gave back (local, measured — see docs/perf/response-tokens.md)
trace savings              # Input tokens this install got back, and what that is worth
  --json                   # Output as JSON
                           # Also printed by `trace doctor`.

# Analytics (see docs/analytics.md)
trace analytics sync       # Parse session logs into analytics DB
  --full                   # Force full rescan
trace analytics report     # Token usage report
  --period <p>             # today, week, month, all (default: week)
trace analytics optimize   # Optimization recommendations
trace analytics savings    # Real savings analysis
trace analytics benchmark  # Synthetic token efficiency benchmark
  --queries <n>            # Queries per scenario (default: 10)
  --format <fmt>           # text, json, markdown
trace analytics coverage   # Technology coverage report
trace analytics trends     # Daily usage trends
  --days <n>               # Number of days (default: 30)
```

### Headless one-shot runner (`trace oneshot`)

Drives the delegated `pack -> verify_patch` loop without an agent: build a
deterministic task pack (same builder as `get_task_context(mode:"pack")`), make
ONE OpenAI-compatible chat completion that returns a JSON patch, verify it with
`verify_patch` (isolated copy, checks), and retry only on failure with a compact
error block (never the prior patch/transcript). The runner never writes project
files itself — `verify_patch` applies only after checks pass. With `--mode answer`
the same pack is built and ONE model call answers the task in plain
text/markdown from the pack only: no `verify_patch`, no file writes, and the
JSON output carries `answer` (string) instead of `verify`.

An explicit `trace-mcp oneshot` run is itself your request to send this task and
pack to the configured model endpoint, so remote `--base-url` endpoints work
without prior consent setup: when no consent is recorded yet (no
`TRACE_MCP_AI_CONSENT=1` and no matching `trace-mcp consent grant <provider>`),
oneshot automatically records a persisted consent grant for that provider/host
in the same store (`$TRACE_MCP_HOME/consent.json`) and proceeds. One short
notice is printed to stderr in human mode only — never in `--json` stdout, and
API keys are never printed or logged. Pass `--no-consent-persist` to proceed for
this run without writing the grant. Loopback/private-network endpoints are local
and write nothing; the SSRF guard still rejects metadata/always-blocked
addresses. Other tools keep the shared outbound-LLM consent gate unchanged
(`TRACE_MCP_AI_CONSENT=1` or `trace-mcp consent grant <provider>`). The consent
provider label is the host for custom endpoints (`opencode.ai` for the default
base URL, `openai` for `api.openai.com`, …), so `trace-mcp consent grant
opencode.ai` or `TRACE_MCP_AI_CONSENT=1` also unlocks them explicitly.

API key resolution: an explicit `--api-key-env <NAME>` reads only that env var;
otherwise `TRACE_MCP_ONESHOT_API_KEY`, then `OPENCODE_API_KEY`. When neither is
set and the effective base URL host is `opencode.ai` (or `*.opencode.ai`),
oneshot tries read-only discovery of the locally active OpenCode credential:
SQLite DB `$XDG_DATA_HOME/opencode/opencode.db`, then
`~/.local/share/opencode/opencode.db`, then
`~/.local/share/opencode-v2-home/opencode/opencode.db`; it reads table
`credential` where `integration_id = 'opencode'` and `active = 1`, and uses the
`key` of a `{"type":"key","key":"…"}` value or the `access` of a
`{"type":"oauth","access":"…"}` value as the Bearer token. The DB is opened
read-only and never written; the token is never printed, logged, or stored in
results. Missing/unreadable/incompatible DBs silently fall through to the clear
missing-key error, non-`opencode.ai` hosts never read the DB, and
`--no-auto-key` disables discovery.

A patch whose `files` map would rewrite a pack entry marked `truncated: true` is
rejected before `verify_patch` (repair must use `edits`): the model only saw the
clipped prefix, so a full rewrite would delete the remainder. Response parsing
shares the request timeout budget (`TRACE_MCP_ONESHOT_TIMEOUT_MS`, default
600000 ms).

Model responses are streamed (`stream: true` with
`stream_options.include_usage`), so a slow reasoning model keeps the connection
active. The timeout covers the whole stream, and a timed-out or broken request is
never retried because it may already be billed. A server that ignores `stream` and
answers with plain JSON still works; use `--no-stream` for one that rejects the
streaming fields. While a request is in flight, a progress line goes to stderr
every 15 seconds, also with `--json` (stdout stays one JSON object):

```text
oneshot: waiting 15s...
oneshot: receiving 30s: 48210 bytes, reasoning 5120 chars, content 0 chars
```

Set `TRACE_MCP_ONESHOT_HEARTBEAT_MS` to change the interval, or to `0` to turn it
off. With `--via`, the lines show elapsed time only.

```bash
# Requires an indexed project (no auto-indexing). Uses TRACE_MCP_ONESHOT_API_KEY
# or OPENCODE_API_KEY, or discovers the active local OpenCode credential for the
# default opencode.ai endpoint. Remote endpoints auto-record consent.
# Use TRACE_MCP_NO_DAEMON=1 for full local isolation.
trace oneshot --task "create a landing page for a todo app" --root "$PWD" --json

trace oneshot "fix the bug in app.js" \
  --root ./app \
  --files app.js,src/util.js \
  --budget 8000 \
  --max-attempts 3 \
  --model deepseek-v4.1-flash \
  --effort high \
  --json
```

Flags:

| Flag | Meaning |
|---|---|
| `--task <task>` (or positional) | Task text (required) |
| `--mode <patch\|answer>` | `patch` (default): JSON patch → `verify_patch`; `answer`: one plain-text answer from the pack, no verify/file writes |
| `--root <dir>` | Project root (default: cwd) |
| `--files a,b` | Optional allowed-paths override for the pack |
| `--budget <n>` | Pack token budget (default: pack builder defaults) |
| `--max-attempts <n>` | Max verify attempts (default: `pack.maxAttempts`) |
| `--model <id>` | Model id (default: `TRACE_MCP_ONESHOT_MODEL` or `deepseek-v4.1-flash`) |
| `--base-url <url>` | OpenAI-compatible base URL (default: `TRACE_MCP_ONESHOT_BASE_URL` or `https://opencode.ai/inference/go/openai/v1`) |
| `--effort <low\|medium\|high\|max>` | `reasoning_effort` sent to the model (default: `high` for create+HTML packs, `low` otherwise) |
| `--via <claude\|codex>` | Call the model through a logged-in CLI instead of an API |
| `--auto` | Run only if the task fits one-shot; otherwise exit 1 with `route: "agent"` and make no model call |
| `--decide` | Print the `--auto` verdict (`{ route, reason }` with `--json`) and stop |
| `--no-apply` | Verify only (`apply_on_pass: false`); exit 0 on a passing verification |
| `--no-consent-persist` | Auto-approve a remote endpoint for this run without writing the consent grant |
| `--no-auto-key` | Disable read-only OpenCode credential discovery for `opencode.ai` base URLs |
| `--no-stream` | Request one plain JSON response instead of a streamed one |
| `--api-key-env <NAME>` | Env var holding the API key (default order: `TRACE_MCP_ONESHOT_API_KEY`, then `OPENCODE_API_KEY`; when passed, only this env var is read) |
| `--json` | Machine-readable output on stdout |

Environment: `TRACE_MCP_ONESHOT_API_KEY` / `OPENCODE_API_KEY` (API key, never
printed or logged), `TRACE_MCP_ONESHOT_MODEL`, `TRACE_MCP_ONESHOT_BASE_URL`,
`TRACE_MCP_ONESHOT_TIMEOUT_MS` (request timeout, default 600000 ms),
`TRACE_MCP_ONESHOT_HEARTBEAT_MS` (stderr progress interval, default 15000 ms, `0`
disables),
`TRACE_MCP_NO_DAEMON=1`, `TRACE_MCP_DATA_DIR` / `TRACE_MCP_HOME` (pack,
verify-log, index and consent storage), and `XDG_DATA_HOME` / `HOME` (local
OpenCode credential discovery). Requests always send
`User-Agent: trace-mcp/<version>`; OpenCode Go base URLs (`opencode.ai` /
`*.opencode.ai`) also receive a stable per-run `x-opencode-session` header
(override with `TRACE_MCP_ONESHOT_SESSION_ID`).
The runner spawns no daemons and writes no
project files itself: `verify_patch` copies the tree to a temp dir and only
applies to the workspace when every check passes.

`--auto` and `--decide` use the task text and the index only. A task goes to
one-shot when it is a single bounded edit, names a file, symbol or route in the
index, and the project has a check that can verify it. Questions, investigations,
tasks that need the running app or this conversation, git or release work, wide
changes and lists of several parts stay with the agent.

A check that fails with the patch is run once more on the untouched code. If it fails
there too, no patch could pass it: it is dropped, listed in `skippedChecks`, and the
remaining checks judge the patch. With no check left the run fails and applies
nothing. A test suite that is red or slower than the 60 s check timeout therefore
adds its own run time twice; set `verify.checks` with `run_detected: false` to name
the checks that should judge a patch.

`TRACE_MCP_DELEGATE` makes the Claude Code prompt hook hand requests to this runner:
`auto` only when `--decide` says so, `1` for every edit request. Unset is off.

Output (`--json`): `{ ok, packId, packPath?, modelCalls, attempts, tokens: { prompt, completion, reasoning, total }, verify: { ok, applied, changedFiles, checks, next, error? }, skippedChecks?, wallMs }`.
In `answer` mode: `{ ok, packId, packPath?, answer, modelCalls, attempts: 0, tokens, wallMs }`
(`verify` omitted). Exit code is `0` when verification passed and the patch was
applied (or `--no-apply` was passed) — in answer mode, when the model returned
an answer — non-zero on failure. Human mode prints 2-4 short lines.

---

## Security

- **Path traversal protection** — all file access validated against project root
- **Symlink detection** — prevents escape from project boundary
- **Secret pattern filtering** — configurable regex patterns filter out secrets from tool output
- **File size limits** — per-file byte cap prevents OOM on large files
- **Artisan whitelist** — only safe artisan commands allowed (when Laravel integration is enabled)
- **HTTP rate limiting** — 60 req/min per IP on HTTP/SSE transport

What counts as a failing security finding *in your own code* is a separate
setting — `quality_gates.rules.max_security_critical_findings`, documented with
this project's own calibrated numbers under [quality gates](quality-gates.md).
