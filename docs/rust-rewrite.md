---
layout: default
title: "Rust rewrite — architecture, contracts and porting plan"
description: "Crate ownership, MCP/SQLite/CLI contract parity and parallel work packages for the trace-mcp Rust rewrite."
noindex: true
---

# Rust rewrite — architecture, contracts and porting plan

Status: **foundation scaffold + vertical slice** (Cargo workspace under
`rust/`, PR `feat(rust): scaffold Rust rewrite workspace and vertical slice`).
The TypeScript implementation in `src/` is untouched and remains the reference
and legacy fallback.

**Engine default:** the stable launcher now defaults to the Rust engine for
server invocations (`serve`, `serve-http`, preset forms, no arguments). The
TypeScript/Node engine remains the fallback when no usable Rust binary exists
and is an explicit opt-in via `TRACE_MCP_ENGINE=ts` / `TRACE_MCP_NO_RUST=1`,
`TRACE_MCP_ENGINE="ts"` in `~/.trace/launcher.env`, or the desktop app's
**Settings → Engine**. Non-server CLI subcommands still exec Node
`dist/cli.js` through the launcher — see
[Configuration — Engine selection](configuration.md#engine-selection) for the
precedence and the full routing list.

Context: the migration research
(`/Users/nikolai/.ao/data/artifacts/trace-mcp-15/rust-migration-research.html`)
identified where time/memory actually go (JS extraction plugins ≈45 % of cold
indexing, JS edge resolvers ≈21 %, SQLite/FTS5 persist ≈17 %, `parse()` only
≈4.7 %, Node/worker RSS, daemon start). The user decided to skip incremental
TypeScript optimizations and execute a **full Rust rewrite** with a parallel
fleet, starting with this scaffold.

---

## 1. Goals and non-goals

**Goals**

- Native single-binary core whose measurable targets are the hot path
  (indexing/extraction/edge resolution, query latency without cache, memory,
  start time), validated against the TS implementation on fixed fixtures.
- **Contract compatibility** as a hard gate: MCP JSON-RPC surface (`tools/list`
  descriptions + input schemas, `tools/call` payloads, `resources`, prompts),
  SQLite schema v37 (same tables/FTS/triggers, WAL), CLI flags/env vars and
  DB-path rules, client config compatibility.
- Parallel-friendly crate boundaries so many workers can port languages, tools
  and integrations without touching the same files.

**Non-goals for the scaffold**

- Full 183-tool / 10-resource parity, 81 languages, 91 integration plugins
  (land incrementally via work packages).
- Electron desktop app, auto-update, release signing.
- ONNX/embeddings on the hot path (deferred behind a feature flag; TS
  `project-manager` also runs embeddings in the background after `ready`).

---

## 2. Architecture

```
                        ┌────────────────────────────────────────────┐
  trace index  ───────▶ │ trace-index::index_repository               │
                        │   walk.rs  → deterministic file discovery   │
                        │   pipeline.rs:                              │
                        │     Pass 1: read → SHA-256 → skip unchanged │
                        │             → trace-parse → persist file    │
                        │     Pass 2: resolve calls/imports → edges   │
                        └───────────────┬────────────────────────────┘
                                        │ uses
              ┌─────────────────────────┼──────────────────────────┐
              ▼                         ▼                          ▼
      ┌───────────────┐        ┌────────────────┐         ┌─────────────────┐
      │ trace-parse   │        │ trace-store    │         │ trace-core       │
      │ tree-sitter   │        │ rusqlite       │◀────────│ types, ids,      │
      │ TS/TSX/JS/JSX │        │ (bundled), WAL │         │ config, errors   │
      │ PHP           │        │ FTS5, v37 DDL  │         │                  │
      └───────────────┘        └────────────────┘         └─────────────────┘
                                        ▲
                                        │ reads (WAL, shared DB)
  MCP client ◀── stdio JSON-RPC ──▶ trace-mcp::Server
                                    initialize / tools/list / tools/call
                                    tools: get_outline, get_symbol, search
                                        ▲
                                        │
                                   trace-cli (`trace`)
                                   index | serve --stdio | outline | search | symbol
```

- `trace-mcp::Server` is transport-agnostic (`handle_message` / `handle_line`);
  `serve_stdio` is a thin newline-delimited loop. The HTTP daemon WP reuses the
  same server.
- `trace-store::Store` owns all SQL. `Store::open` creates the v37 schema on a
  fresh DB, applies `journal_mode=WAL`, `synchronous=NORMAL`,
  `foreign_keys=ON`, `busy_timeout=5000ms`, and refuses DBs stamped with a
  different schema version (migrate them with the TS CLI first).
- `trace-parse::LanguagePlugin` is the language plugin contract
  (`Send + Sync`, stateless, parse one file → symbols/calls/imports);
  `ParserRegistry` routes by extension and attaches language, size, SHA-256.
- Indexing is incremental by content hash. Re-persisting a file preserves the
  unified `nodes` row of retained `symbol_id`s (so incoming edges from
  unchanged files survive), drops nodes of removed symbols (edges cascade) and
  refreshes that file's outgoing edges. Deleted/renamed/hidden files are pruned
  from the index on the next run, but pruning is skipped when the walk was
  incomplete (unreadable directory/entry, reported in `IndexReport.errors`).
  Each persist stamps `files.metadata.needsEdgeResolution=true`; the marker is
  cleared only after edge resolution commits, so an interrupted run
  re-processes marked files instead of skipping them. `Store::delete_file`
  removes entity rows and their unified nodes the TS way (null
  `orm_associations.target_model_id` for the file's models, delete routes
  whose `controller_symbol_id` belongs to the file, delete
  `routes/components/migrations/orm_models/rn_screens` + nodes, then symbols,
  file node and file row) so TS-populated databases prune without FK
  violations. Files that are not valid UTF-8 fail cleanly (`files_failed`,
  error recorded) so tree-sitter offsets and hash always describe the exact
  bytes on disk.

---

## 3. Crate ownership map

| Crate | Owns | Key files | Extension point | Tests |
|---|---|---|---|---|
| `trace-core` | Shared types (`ExtractedSymbol`, `FileRow`, `SymbolRow`, `EdgeSpec`, `NodeRef`, outline DTOs), symbol-id conventions, `Language`, path/DB-path rules, `TraceError` | `rust/crates/trace-core/src/types.rs`, `rust/crates/trace-core/src/ids.rs`, `rust/crates/trace-core/src/language.rs`, `rust/crates/trace-core/src/config.rs`, `rust/crates/trace-core/src/error.rs` | New value types; **do not** add DB/parser deps here | unit tests in-crate |
| `trace-store` | SQLite store: v37 schema bootstrap, WAL pragmas, file/symbol persistence, unified nodes/edges, FTS5 search + LIKE fallback, stats/rebuild | `rust/crates/trace-store/src/store.rs`, `rust/crates/trace-store/src/schema.rs`, generated `rust/crates/trace-store/src/schema_ddl.rs` | New repository methods (one module per entity family recommended) | `rust/crates/trace-store/tests/store_contract.rs` |
| `trace-parse` | Language plugin trait + registry, tree-sitter grammars, symbol/call/import extraction, shared AST helpers | `rust/crates/trace-parse/src/lib.rs`, `rust/crates/trace-parse/src/util.rs`, `rust/crates/trace-parse/src/typescript.rs`, `rust/crates/trace-parse/src/php.rs` | Add `rust/crates/trace-parse/src/<lang>.rs` implementing `LanguagePlugin`; register in `ParserRegistry::new()` | unit tests per plugin |
| `trace-index` | Walker (ignore rules), pipeline (hash skip, persist), edge resolution (`calls`, `imports`), `IndexReport` | `rust/crates/trace-index/src/walk.rs`, `rust/crates/trace-index/src/pipeline.rs` | Add resolvers/integration passes as new modules; extend `IndexOptions` | `rust/crates/trace-index/tests/index_fixture.rs` |
| `trace-mcp` | MCP protocol helpers, `Server` dispatcher, `Tool` trait + registry, `ToolContext`, tool implementations | `rust/crates/trace-mcp/src/protocol.rs`, `rust/crates/trace-mcp/src/server.rs`, `rust/crates/trace-mcp/src/tools.rs` | Implement `Tool` and register in `ToolRegistry::with_builtin()`; split tool families into new modules | `rust/crates/trace-mcp/tests/handler_contract.rs` |
| `trace-cli` | `trace` binary: arg parsing, config/env resolution, subcommands, stdio harness | `rust/crates/trace-cli/src/main.rs` | Add subcommands as new `commands/*.rs` modules | `rust/crates/trace-cli/tests/mcp_stdio.rs` (real binary) |
| `trace-testkit` | Dev-only helpers: fixture/contract paths, `TempDir`, fixture copy, `assert_contract_matches` | `rust/crates/trace-testkit/src/lib.rs` | Add fixture builders for new WPs | in-crate tests |

**Parallel merge hygiene**

- One worker owns one file/module; the shared edit points are small and
  append-only: `ParserRegistry::new()` (one `Box::new` line),
  `ToolRegistry::with_builtin()` (one `Box::new` line), `trace-core::Language`
  enum (one variant + match arms), `Server::handle_message` for new methods.
- Do not edit `rust/fixtures/sample-repo/` or existing contract snapshots from
  a work package: add `rust/fixtures/<wp>/` (or `fixtures/languages/<lang>/`)
  and your own contract files (`rust/fixtures/contracts/<topic>.json`).
- Snapshot refresh: `UPDATE_CONTRACTS=1 cargo test -p trace-mcp --test handler_contract`
  (only for snapshots you own).

---

## 4. Public-contract compatibility

### 4.1 MCP wire protocol (implemented)

- Transport: **newline-delimited JSON-RPC 2.0** over stdin/stdout, one compact
  JSON message per line (no embedded newlines); notifications (no `id`,
  e.g. `notifications/initialized`) never receive a response.
- `initialize`: echoes requested `protocolVersion` when in
  `["2025-06-18", "2025-03-26", "2024-11-05"]`, otherwise answers
  `2025-06-18`. Result carries `capabilities.tools`
  (`{listChanged:false}`), `capabilities.resources`, `instructions`, and
  `serverInfo = { name: "trace", title: "Trace — Code Intelligence",
  description, websiteUrl: "https://trace-mcp.com", version: "3.48.1" }`
  (identity constants mirror `SERVER_IDENTITY` in `src/server/server.ts`).
- `tools/list`: `{ tools: [{ name, description, inputSchema }] }`, stable
  order (currently `get_outline`, `get_symbol`, `search`). Descriptions and
  schemas are copied from `src/tools/register/navigation/{lookup,search}-tools.ts`.
- `tools/call`: `{ content: [{ type: "text", text: <compact JSON> }], isError }`.
  Tool failures are `isError: true` with `text = {"error":{"code","message"}}`
  (codes: `not_found`, `invalid_input`, `unsupported`, `io_error`, `db_error`,
  `parse_error`). Unknown tool name / missing `name` are JSON-RPC errors
  `-32602`; unknown method `-32601`; invalid JSON `-32700`; missing method
  `-32600`. Requests that explicitly ask for an unported feature get an
  explicit `unsupported` error rather than being silently ignored.
- `ping` → `{}`; `resources/list` → `{resources:[]}`;
  `resources/templates/list` → `{resourceTemplates:[]}`; `prompts/list` →
  `{prompts:[]}` (stubs so probing clients work; real resource/prompt
  registries are WP-G).

### 4.2 Tools matrix (slice vs TS)

| Tool | Rust slice | TS contract notes / gaps |
|---|---|---|
| `get_outline` | Full payload `{path, language, symbols:[{symbolId,name,kind,fqn,signature,lineStart,lineEnd}]}` ordered by `lineStart`; absolute path + unique-suffix resolution; `detail_level: "minimal"` → `{name,kind,line}` | `nested: true` returns `unsupported` (needs AST re-walk + `parentId`/`depth`); `decorators` not projected (stored in `metadata`); `output_format: "toon"` answers JSON |
| `get_symbol` | Payload `{symbol_id,name,kind,fqn,signature,summary,file,line_start,line_end,source[,truncated]}`; exact `symbol_id`, exact `fqn`, unique prefix (`file::Class::method`); `max_lines` truncation with `\n// ... truncated` | `verify_against_git` accepted but `git_mismatch` not computed; `_freshness`/`_meta` fields from TS omitted |
| `search` | `{items:[{symbol_id,name,kind,fqn,signature,summary,file,line,score}], total, search_mode:"single"}`; FTS5 bm25 (`symbols_fts`) with LIKE fallback; filters `kind`, `language`, `file_pattern` (glob `*`/`?`); `limit` (1–500, default 20), `offset` (0–50000); `mode` `single`/`flat`; `semantic: "off"|"auto"` (lexical); `detail_level: "minimal"` → `{name,kind,file,line}` | `mode` tiered/drill/get, `retriever`, `fuzzy*`, `fusion`, `semantic: on/only`, `implements`/`extends`/`decorator` → explicit `unsupported`; ranking is bm25 only (no signal fusion/rerank) |
| Other 179 tools | Not registered yet | WP-F ports them family-by-family from `src/tools/register/{core,advanced,analysis,framework,git,knowledge,memory,navigation,projects,quality,refactoring,retrieval,session,state}.ts` |

TS-only surface still to port: tool presets (`minimal` 11 tools, deferred tool
loading `load_tools`, the eight deferred on-demand meta-tools), `batch`, `call_project_tool`, annotations, output
formats (`toon`), resources (10), prompts, client profiles / host-tool
retargeting, instruction verbosity.

### 4.3 SQLite schema (compatible — full v37 DDL)

- `rust/crates/trace-store/src/schema_ddl.rs` is **generated** from
  `src/db/schema.ts`: `SCHEMA_DDL` is a verbatim copy of the TS `DDL` template
  (669 lines, 41 tables, `symbols_fts` + `symbols_name_tri` FTS5 virtual
  tables and their insert/delete/update triggers, partial/expression indexes),
  plus the same 8 `node_types`, 201 `edge_types` and post-migration indexes.
  Regenerate with `python3 rust/scripts/gen-schema-ddl.py`; `trace-store`
  asserts the generated `SCHEMA_VERSION` equals `trace-core::SCHEMA_VERSION`
  (37).
- Fresh DB bootstrap applies the TS pragma profile (`page_size=4096`,
  `auto_vacuum=INCREMENTAL` before the first table; WAL, `journal_size_limit`,
  `foreign_keys=ON`, `busy_timeout=5000`, `synchronous=NORMAL`, `cache_size`,
  `mmap_size`, `temp_store=MEMORY`, `wal_autocheckpoint=10000`), seeds
  `node_types`/`edge_types`/`indexing_progress` and stamps
  `schema_meta['schema_version'] = '37'` plus `schema_migrations` rows 2–37
  with one ISO timestamp, matching TS `seedDatabase()`.
- Older DBs are upgraded by reproducing `MIGRATIONS[2..=37]` in version order
  (each in its own transaction, recording `schema_migrations` and advancing
  `schema_meta`); a DB stamped newer than 37 fails with `Unsupported` so Rust
  never downgrades it.
- **WP-A store completeness:** repository modules
  (`trace-store/src/repositories/{routes,components,migrations,orm_models,env_vars,symbol_heritage}.rs`)
  cover routes/components/migrations/ORM models+associations/env vars and
  write-time `symbol_heritage` materialization (plus migration-34 backfill).
  `stats.rs` mirrors `IndexStats`; `verify.rs`/`repair.rs` mirror
  `verifyIndex`/`repairIndex` (`drop-orphans`, `drop-vec`, `rebuild-fts`,
  embedding-dim inference/orphans, FTS integrity, provider/disk/truncation
  checks). Bulk FTS helpers toggle both trigger families (bm25 + trigram,
  TRA-1541), set/repair the `repo_metadata.fts_rebuild_pending` marker and
  rebuild in a finally-style path. Shared TS fixture DBs live in
  `rust/fixtures/store/` with `expected_contract.json`; tests are in
  `trace-store/tests/wp_a_store.rs`.
- **Offset convention (settled in WP-A): schema v37 stores UTF-16 code
  units.** TS tree-sitter bindings and readers (`source-reader.ts`,
  `navigation.ts`) already treat `symbols.byte_start/byte_end` as UTF-16
  code-unit indices. Rust therefore writes UTF-16 code-unit offsets into the
  same v37 columns — no schema change — converting tree-sitter Rust's UTF-8
  byte offsets at the persistence boundary via
  `trace_store::offset` (`utf8_byte_to_utf16_offset`,
  `persist_extracted_file_with_source`), and converts back when slicing source
  (`utf16_slice`, `slice_symbol_source`, used by `get_symbol`). ASCII is
  identity. For early Rust-written DBs carrying raw UTF-8 byte offsets,
  `Store::migrate_utf8_offsets_to_utf16(root)` reinterprets indexed files from
  disk and records a per-file `repo_metadata` marker in the same transaction,
  so retries after missing files are safe and already-converted files are
  skipped. TS-written DBs need no migration.
- Per-project DB path matches `getDbPath`: `<data_dir>/index/<projectName>-<projectHash>.db`
  where `projectHash = sha256(absPath)[..12]` and `projectName` is the
  sanitized basename. `<data_dir>` = `$TRACE_MCP_DATA_DIR` → `$TRACE_MCP_HOME`
  → `~/.trace`. Override with `$TRACE_MCP_DB_PATH` or `--db`.

### 4.4 CLI

Implemented: `trace --version` / `-v` (bare `3.48.1`, matching Commander),
`trace index [path] [--db PATH] [--force] [--json]`,
`trace serve --stdio [--root PATH] [--db PATH] [--preset NAME]` (also default
when no transport flag), debug helpers `trace outline <path>`,
`trace search <query>` (`--limit`, `--kind`, `--language`, `--file-pattern`),
`trace symbol <id>`.
`trace serve --stdio` mirrors the TS `StdioSession` router: it proxies to a
reachable Rust daemon on `$TRACE_MCP_DAEMON_PORT` (routing via `?project=`,
`?worktree=`, `?surface=full&preset=`, registering through `/api/clients`,
applying the session preset at the proxy boundary, answering `load_tools` /
`get_preset_info` locally), and falls back to the in-process
`trace_mcp::Server` with no session drop when the daemon is unreachable, dies
mid-session, or wedges. A daemon advertising a different state home
(`/health.dataDir`, or legacy `daemon.pid`) is treated as absent. No daemon
auto-spawn; `TRACE_MCP_NO_DAEMON=1` and `auto_spawn_daemon=false` force
local-only stdio in both TS and Rust. `TRACE_MCP_PROXY_INITIALIZE_TIMEOUT` (ms,
default 1000) and `TRACE_MCP_PROXY_WARMUP_GRACE_MS` (ms, default 20000) tune
the adaptive initialize budget.
Env: `TRACE_PROJECT_ROOT`, `TRACE_MCP_DB_PATH`, `TRACE_MCP_DATA_DIR`,
`TRACE_MCP_HOME`, `TRACE_HOME` (leading `~` expanded against the home dir, matching TS).

Daemon lifecycle commands are implemented with TS parity:
`trace daemon start|stop|restart|status|logs|stats` (output strings, flags,
exit codes, spawn lock, PID ownership with start tokens, launchd plist v5 /
detached spawn, log rotation, restart throttle marker, opt-out sentinel,
post-mortems and process-inventory sweep) in
`trace-cli/src/commands/{daemon,daemon_lifecycle,daemon_diagnostics,daemon_inventory}.rs`.
`trace serve-http` is wired into the same lifecycle (refusals, pid re-assert,
vitals, rotation, exit breadcrumb, clean-stop counter). See
`docs/rust-daemon.md` for the supervision contract and remaining gaps.

Not yet ported: the rest of the TS CLI (`init`, `reindex`, `status`,
`doctor`/`repair`, `projects`, `stats`, update, analytics, savings, hooks,
client config install) → WP-H.

### 4.5 Client configs, daemon, desktop

Not started (unchanged TS). Contracts to preserve when porting (WP-H/I/K):

- Loopback HTTP daemon on `127.0.0.1:3741` (`trace serve-http`), project
  selection via `X-Trace-Project` hint, `/mcp` endpoint, health endpoint,
  graceful shutdown/supervision (implemented: daemon CLI parity, launchd
  plist v5 / detached spawn, spawn lock, pid ownership + re-assert,
  `daemon.log` rotation/vitals/breadcrumbs, stall/OOM/unclean-stop
  diagnostics), shared index across MCP clients.
- Launcher shim `~/.trace/bin/trace` + `~/.trace/launcher.env`
  (`scripts/postinstall-control-plane.mjs`), `proxy-entry.ts` thin proxy
  (~73 MB RSS session vs full local session). The launcher defaults to the
  Rust engine for server invocations and execs Node `dist/cli.js` for
  non-server CLI subcommands; see
  [Configuration — Engine selection](configuration.md#engine-selection).
- The live MCP client registry (`packages/app/src/shared/mcp-detector-registry.ts`)
  and its writers are the source of truth for client configs; the Rust WP-K
  port covers a 21-client snapshot of it — plus 10 resources; Electron app
  IPC/HTTP — out of scope until the core parity gates pass.

---

## 5. Porting order and work packages

Sequencing principle: **contracts first, breadth second** — a worker should be
able to run `cargo test -p <crate>` for its own WP with zero cross-WP edits.
Recommended porting order: WP-A/B/C/D (core parity) → WP-E/F (breadth) →
WP-G/H/I (surface + daemon) → WP-J/K/L (AI/packaging/conformance).

| WP | Scope | Owned files / crates | Depends on | Exit criteria |
|---|---|---|---|---|
| **WP-0 (done)** | Workspace scaffold, v37 schema copy, TS/JS/PHP parsers, walk/index pipeline, MCP stdio `initialize`/`tools/list`/`tools/call` (3 tools), CLI `--version`/`index`/`serve --stdio`, fixtures + contract snapshots, CI | `rust/**`, `.github/workflows/rust.yml`, this doc | — | `cargo test --workspace` green; stdio e2e + contract snapshots pass |
| **WP-A** | Store completeness: repositories for routes/components/migrations/orm_models/env_vars/symbol_heritage (incl. write-time heritage rows), migrations/`schema_migrations` parity, bulk FTS trigger toggle + rebuild (TRA-1541), stats/repair helpers, offset-convention decision | `trace-store/src/repositories/*`, `trace-store/src/schema.rs` | WP-0 | Records match TS store tests on shared fixture DBs; `get_outline`/search unchanged; schema bytes identical v37 |
| **WP-B1..B4** | Language plugins in parallel batches (B1 Python/Go/Ruby; B2 Java/Kotlin/C#; B3 C/C++/Rust/TS extras; B4 PHP extras + template languages), each plugin file self-contained | `trace-parse/src/<lang>.rs`, `trace-core/src/language.rs`, `trace-parse/src/lib.rs` registry line, `fixtures/languages/<lang>/`, `contracts/languages/<lang>.json` | WP-0 (parser trait) | Per-language golden symbol/edge snapshots match TS language plugin output; one registry line per batch |
| **WP-C** | Navigation tool parity: `get_outline` nested expansion + decorators, `get_symbol` git verification + richer flexible lookup, `get_related_symbols`, `get_change_impact`, `get_context_bundle`, etc. | `trace-mcp/src/tools/navigation*.rs` | WP-0 (+ WP-A for heritage) | Contract snapshots per tool; `cargo test -p trace-mcp` |
| **WP-D** | Retrieval parity: search modes (`tiered`/`drill`/`flat`/`get`), fuzzy trigram search, filters (`implements`/`extends`/`decorator`), fusion/ranking weights, symbol-type triples | `trace-mcp/src/tools/search*.rs`, `trace-store/src/search*.rs` | WP-0, WP-A | Side-by-side search snapshots vs TS on mixed fixture; all search params supported or explicitly deferred |
| **WP-E** | Edge resolution + framework integrations: module/import resolvers per language, call-graph accuracy, first integration plugins (routes/ORM/views), `resolve_edges` passes, heritage metadata | `trace-index/src/resolvers/*`, `trace-parse/src/integrations/*`, `trace-index/src/pipeline.rs` | WP-B (languages) | Fixture graph parity vs TS `edges` counts for covered integrations |
| **WP-F1..F4** | Remaining MCP tool families (4 parallel workers, one file per family, split by `src/tools/register/*`): F1 core+projects+git, F2 memory+knowledge+state+session, F3 analysis+quality+refactoring, F4 framework+advanced | `trace-mcp/src/tools/<family>.rs`, registry lines, per-family contract snapshots | WP-C/D for shared helpers | Tools listed in `tools/list` with TS-identical names/descriptions/schemas; payload snapshots |
| **WP-G** | Surface details: resources (10), prompts, instructions verbosity + client profile retargeting, presets/`load_tools` deferral, TOON output format, tool annotations | `trace-mcp/src/resources.rs`, `prompts.rs`, `instructions.rs`, `presets.rs`, `toon.rs` | WP-F | Golden fixtures for presets/resources/toon |
| **WP-H** | CLI parity: remaining `trace` subcommands, config discovery (`.trace-mcp.json` etc.), hooks, status/repair, daemon client commands | `trace-cli/src/commands/*.rs` | WP-0 | CLI golden help/behavior tests |
| **WP-I** | HTTP daemon: `trace serve-http` on `127.0.0.1:3741`, shared project registry, `X-Trace-Project`, proxy/session modes, lockfiles, supervision, health | new `trace-daemon` crate + `trace-mcp/src/http.rs` | WP-0, WP-A | Multi-client integration test; stdio + HTTP answer identically |
| **WP-J** | AI/embeddings behind feature flags (`ort`/ONNX or external TS sidecar), lazy background pipeline, sqlite-vec, summaries | new `trace-ai` crate (feature-gated) | WP-A | Off by default; no ONNX in default build; feature test optional |
| **WP-K** | Client configs (21-client WP-K snapshot; live list in `packages/app/src/shared/mcp-detector-registry.ts`), launcher shim/`launcher.env`, release packaging/signing, Electron/server-payload hooks | `trace-cli/src/clients/*`, `ops/`, packaging scripts | WP-H/I | Config snapshot per client; install smoke |
| **WP-L** | Conformance harness: replay TS-recorded wire fixtures (`scripts/record-wire-fixtures.ts`), differential TS-vs-Rust runs on shared fixture repos, recall/benchmark gates | `rust/conformance/**`, contract files | WP-0 onward | CI job comparing normalized outputs; perf gate (`≥2–3×` hot path per research) |

Suggested swarm start order: **WP-A, WP-B1..B4, WP-C, WP-D** in parallel
(store, parsers, navigation, retrieval) → then **WP-E, WP-F1..F4** → **WP-G,
WP-H, WP-I** → **WP-J, WP-K, WP-L**.

---

## 6. Contract-test harness

| Path | Purpose |
|---|---|
| `rust/fixtures/sample-repo/` | Canonical small mixed repo (TS, JS, TSX, PHP, ignored `node_modules`, unsupported `README.md`). Indexed counts today: 7 files, 39 symbols, 16 `calls` + 3 `imports` edges. |
| `rust/fixtures/contracts/tools_list.json` | Exact `tools/list` result snapshot. |
| `rust/fixtures/contracts/initialize.json` | Exact `initialize` result snapshot (protocol `2025-06-18`, server identity/version). |
| `rust/fixtures/contracts/get_outline_auth.json` | `get_outline` payload for `rust/fixtures/sample-repo/src/auth.ts`. |
| `rust/fixtures/contracts/search_login.json` | `search` payload for query `login`. |
| `rust/fixtures/contracts/get_symbol_login.json` | `get_symbol` payload for `rust/fixtures/sample-repo/src/auth.ts::AuthService::login#method`. |

- `trace_testkit::assert_contract_matches(name, &value)` compares JSON values
  (key-order agnostic) and rewrites the snapshot when `UPDATE_CONTRACTS=1`.
- `trace_testkit::TempDir::from_fixture` copies a fixture into
  `<tmp>/repo` and puts the SQLite DB at `<tmp>/trace-index.db` (outside the
  walked tree so DB sidecar files never affect `files_unsupported`).
- Test tiers:
  1. unit tests inside crates (`trace-core`, `trace-parse`, `trace-store`, `trace-index`);
  2. crate-level contract tests (`trace-store/tests/store_contract.rs`,
     `trace-index/tests/index_fixture.rs`, `trace-mcp/tests/handler_contract.rs`);
  3. real-binary e2e (`trace-cli/tests/mcp_stdio.rs`: spawns
     `trace serve --stdio`, exchanges JSON-RPC, compares contract snapshots,
     verifies clean EOF exit).
- For parallel WPs: put your fixtures in `rust/fixtures/<wp-or-language>/`
  and snapshots in `rust/fixtures/contracts/<topic>.json`. For cross-runtime
  parity, WP-L should normalize volatile fields (absolute roots, timings,
  `_freshness`) and replay captured TS wire traffic.

---

## 7. Known gaps in the slice

Behavioral gaps (also documented as explicit `unsupported` errors where a
caller requests them):

- `get_outline`: `nested=true` unsupported; decorators stored in `metadata`
  but not projected into the response row; `output_format=toon` answers JSON.
- `get_symbol`: `verify_against_git` accepted but `git_mismatch` not computed;
  `_freshness`/`_meta` omitted; flexible resolution handles exact id, exact
  fqn, unique `#kind`-prefix (no cross-project relay / descendant project
  lookup).
- `search`: only `single`/`flat` modes, bm25 + LIKE fallback; no fuzzy,
  semantic, fusion, `implements`/`extends`/`decorator`, retriever registry;
  LIKE fallback scans up to 5000 rows then ranks in memory (fine for fixtures,
  revisit before large repos).
- Store: WP-A added repository writes for routes/components/migrations/ORM
  models/env vars/heritage, migrations 2–37 upgrade parity, bulk FTS trigger
  toggle + rebuild (TRA-1541), and stats/verify/repair helpers. Embeddings/AI
  tables remain empty until WP-J; `ANALYZE`/WAL checkpoint helpers exist but
  are not yet scheduled on the hot path.
- Parser coverage: TypeScript/TSX/JavaScript/JSX/PHP only; class fields /
  PHP properties / interface method signatures / JSX components not emitted;
  call sites are name-based (no scope/type resolution), so ambiguous
  cross-file callees are left unresolved; `imports` edges only resolve
  relative TS/JS specifiers (PHP namespaces and path aliases are future WP-E).
- Byte offset convention is UTF-16 code units for both runtimes (see §4.3);
  early Rust DBs can run the idempotent
  `Store::migrate_utf8_offsets_to_utf16(root)` migration.
- An in-process stdio session (daemon unreachable or killed) opens its own
  SQLite connection while a concurrent `trace index` write may fail after the
  5 s busy timeout; a proxied session shares the daemon's project runtime.
- TS-only env `TRACE_HOME` is the third data-dir fallback in Rust too; the
  `.agy` sandbox home special-case from TS `resolveUserHome()` is not ported.
- `files.metadata` is used by the Rust indexer for `{"needsEdgeResolution":true}`
  while a file's outgoing edges are pending; TS ignores the key, but do not
  store other file metadata under that key.
- Walker only applies the built-in ignore list (`node_modules`, `target`, hidden
  files/dirs, …) — `.gitignore` / `.traceignore` parsing is still a placeholder.
- Ephemeral workdir DB routing (`~/.trace/index/ephemeral`, legacy/tmp-root
  heuristics from TS `isEphemeralProjectRoot`) is not ported: every project uses
  the standard per-project DB path.
- No resources, prompts, annotations, or TOON; worktree branch indexes and
  the snapshot fast-path are not ported (presets, `load_tools`,
  `get_preset_info` and stdio↔daemon session fallback are).
- No AI/embeddings/onnx, no Electron/desktop integration, no updater.

---

## 8. Build, test, CI

```bash
export PATH="$HOME/.cargo/bin:$PATH"   # this machine: cargo 1.100.1
cd rust
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
```

- Toolchain: stable Rust (edition 2021, `rust-version = 1.80` in workspace;
  tested on 1.100.1). Dependencies are deliberately small: `serde`/`serde_json`,
  `rusqlite` (bundled SQLite with FTS5), `tree-sitter` + TS/JS/PHP grammars,
  `sha2`, `clap`, `thiserror`.
- CI: `.github/workflows/rust.yml` (new workflow; existing TS CI untouched),
  triggers on `rust/**` and the workflow file, runs fmt check, clippy
  `-D warnings`, build, test on `ubuntu-latest`.
- Schema sync: `python3 rust/scripts/gen-schema-ddl.py` from repo root after
  `src/db/schema.ts` changes.
- Contract refresh: `UPDATE_CONTRACTS=1 cargo test -p trace-mcp --test handler_contract`
  (only for snapshots you own).

---

## 9. Risks and open decisions

1. **Offset convention — resolved in WP-A:** schema v37 stores UTF-16 code
   units (matching TS); Rust converts tree-sitter UTF-8 bytes at the store
   boundary and slices UTF-16 for reads. See §4.3 for the conversion helpers
   and one-shot legacy migration.
2. **Semantic parity for JS plugins**: 73k lines of plugin behavior cannot be
   guessed from the core; each plugin WP needs differential tests against TS
   on real fixture repos (recall harness / recorded fixtures).
3. **ONNX/embeddings**: keep out of the default binary; either feature-gate
   `ort` or keep the TS AI sidecar until a dedicated benchmark justifies it.
4. **Daemon concurrency model**: multiple stdio sessions currently share the
   SQLite file via WAL; the daemon WP should decide on a single writer process
   vs per-session connections, keeping the lock/claim semantics
   (`announceDbHolder`, `db-holders.ts`).
5. **Performance gate**: measure Rust vs TS on the same fixture (cold index,
   incremental 1/100 files, query latency, RSS, start) before/while porting
   breadth — the research doc's suggested acceptance gate was ≥2–3× on the hot
   path with 100 % behavioral parity.
