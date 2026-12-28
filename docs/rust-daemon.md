---
layout: default
title: "Rust daemon (WP-I) — HTTP/SSE serving, project registry and locks"
description: "MVP contract for the trace-daemon crate: endpoints, registry, locks, session modes and explicit post-MVP endpoints."
noindex: true
---

# Rust daemon (WP-I) — HTTP/SSE serving, project registry and locks

Status: **MVP implemented** in the new `trace-daemon` crate (workspace member)
and wired into `trace-cli` as `trace serve-http` (and `trace serve --http`).
It reuses the existing `trace-mcp::Server` (JSON-RPC handler + the three slice
tools `get_outline`, `get_symbol`, `search`), the same SQLite v37 store and
indexer, and the same per-project DB path convention as the TS daemon.

Reference contracts: `/Users/nikolai/.ao/data/artifacts/trace-mcp-20/daemon-api-contract.md`,
`/Users/nikolai/.ao/data/artifacts/trace-mcp-20/cli-contract.md`,
`docs/rust-rewrite.md` (§4.5/§7), and the captured TS route contract
[`docs/rust-daemon-api-contract.md`](rust-daemon-api-contract.md). This
document is the **explicit MVP contract**, the **explicit list of post-MVP
endpoints** and the tracked **parity checklist** below.

## Running

```bash
# Default: 127.0.0.1:3741, data dir $TRACE_MCP_DATA_DIR → $TRACE_MCP_HOME → $TRACE_HOME → ~/.trace
trace serve-http [-p/--port <port>] [--host <host>] [--allow-remote] [--preset <name>]

# Equivalent alias with defaults (port still honours $TRACE_MCP_DAEMON_PORT):
trace serve --http

# Example against a temp data dir
TRACE_MCP_DATA_DIR=/tmp/trace-data trace serve-http -p 3741
```

- **Bind/trust boundary**: loopback only (`localhost`, `::1`, `::ffff:127.x`,
  `127.0.0.0/8`, empty) unless `--allow-remote` is passed for a non-loopback
  `--host`. Non-loopback without `--allow-remote` is refused on stderr, exit `1`.
  Every request is additionally checked by the HTTP boundary before routing:
  loopback `Host` (unless `--allow-remote`), app-only `Origin`
  (`trace-app://app`, never `null`), no cross-site fetch metadata, and the
  per-install token at `<data-dir>/daemon-token` (mode `0600`, auto-generated
  on first start) on state-changing `/api/*` requests. `GET /api/settings`
  masks `ai.api_key`; `PUT /api/settings` rejects changed command-bearing
  settings (`lsp.servers`, `scip.indexers`, `verify.checks`, including
  per-project overrides). See `SECURITY.md` → "Daemon HTTP Boundary".
- **Default port**: `$TRACE_MCP_DAEMON_PORT` when it parses as a `u16`, else
  `3741`; explicit `-p/--port` wins.
- **Exit codes**: `0` graceful shutdown on `SIGINT`/`SIGTERM`/`SIGHUP`;
  `1` bind-host refusal or other startup/bind failure; `2` port already in use
  (EADDRINUSE).
- **Logs**: stderr only (never stdout). The CLI wires `serve-http` into the
  same supervision lifecycle as the TS daemon: `TRACE_MCP_DATA_DIR/daemon.log`
  append with launchd/detached stdio, copytruncate rotation at 20 MiB (60 s
  check), `Daemon vitals` + synchronous exit breadcrumb lines, `Daemon
  shutting down` attribution (`describeStopContext`), and EADDRINUSE exit `2`
  breadcrumb (`eaddrinuse-bind-race`). Auto-update background checks remain
  post-MVP.
- **Startup**: the listener binds before project loading; `/health` answers
  `{status:"starting", phase:"startup_index", progress:{...}}` until bootstrap
  (auto-register cwd when it has root markers, sweep orphan status sentinels
  past TTL, then eager-load registered projects up to
  `daemon_eager_load_projects` — Rust daemon default `4`, env
  `TRACE_MCP_EAGER_LOAD_PROJECTS`, `0` = unlimited, most-recently-indexed first,
  with multi-root children pulled in with their parent) completes, then
  `status:"ok"`. Projects beyond the cap stay registered (`/health` reports
  `unloaded`, `resident:false`) and load lazily on first request.
- **Resident runtime**: after a project reaches `ready`, the daemon starts its
  filesystem watcher (incremental reindex on changes, prune on deletes) and a
  per-project status sentinel under `<data_dir>/status/`. A background
  maintenance loop runs the idle-unload/LRU sweep, vitals breadcrumbs, heap
  guard, sentinel flushes, daily orphan-sentinel sweep and idle self-exit.
- **Graceful shutdown**: stops watchers, closes SSE streams and stops accepting
  new work, waits up to 2 s for in-flight request handlers, background reindex
  jobs and bootstrap (bootstrap is tracked by the active counter; if the grace
  elapses while a long initial index is still running the bootstrap handle is
  detached rather than joined unbounded, so shutdown cannot hang behind
  startup), exits bootstrap between projects, releases DB holder markers,
  removes status sentinels and `daemon.pid`.

## HTTP transport contract (MVP subset)

- HTTP/1.1 over TCP, one request per connection (`Connection: close` on JSON
  responses), 5 MiB `Content-Length` body cap (`413 {"error":"Request body too
  large"}`), `Expect: 100-continue` honoured.
- **CORS** on every response: `Access-Control-Allow-Origin: *`,
  `Access-Control-Expose-Headers: X-Graph-Nodes, X-Graph-Edges,
  X-Graph-Communities`. `OPTIONS` → `204` with
  `Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS` and
  `Access-Control-Allow-Headers: Content-Type` (matching TS; PATCH/PUT are not
  advertised).
- **Rate limit**: per-IP token bucket 2000 req/60 s; loopback IPs exempt; max
  10 000 buckets (expired evicted first, then new IPs rejected). Over limit →
  `429 {"error":"Too many requests"}` + `Retry-After: 60`.
- **Shutdown gate**: once shutdown starts, any request still handled answers
  `503 {"error":"Daemon is shutting down"}` with `Connection: close`.
- **Unmatched route/method** → `404` with empty body (still CORS), like the TS
  daemon's fallthrough.
- Known transport limits: no keep-alive/pipelining, no chunked **request**
  bodies (`400`), no HTTP/2, no TLS.

## Implemented endpoints (MVP contract)

### `GET /health`

`200` `{status:"ok"|"starting", transport:"http", version, uptime, pid,
projects:[{root,status,resident,error?}]}`, plus while starting
`phase:"startup_index"` and `progress:{projectsReady,projectsTotal}`.

- Resident runtime: live status (`starting`/`indexing`/`ready`/`error`), with
  `resident:true` and `error` on failures. A resident root that vanished from
  disk is overlaid as `status:"missing"`.
- Registered but non-resident (deferred beyond the eager-load cap or
  idle-unloaded): `{root,status:"unloaded",resident:false}`.
- `GET /api/projects` deliberately reports index-readiness instead:
  registered non-resident rows show `status:"ready",resident:false`; resident
  rows show live status; correlate via `resident`.

### `GET /debug/memory`

`200` process/cache diagnostics mirroring `memory-report.ts`: `{process:{rss,
footprint,heapUsed,heapTotal,external,arrayBuffers}, heap:{used,total,limit,malloced,
peakMalloced,usedRatio}, uptime_seconds, caches:{clients,sseConnections,
rateBuckets,lastProgressEmittedAt,progressUnsubscribers,sessionTransports,
...,registered_projects,stall_warned_roots,...}, sessions_top:[{sessionId,
entries,compactBytes}] (top 10), loaded_projects:[{root,status}]}`. `process.rss`
is resident size; `process.footprint` is `phys_footprint` on macOS (RSS fallback
elsewhere). The guard/heap proxy (`heap.used`/`heap.total`/`process.heapUsed`)
tracks footprint against the ceiling `heap_limit_mb`/default 4096 MB.

### `GET /api/projects`

`200` `{projects:[{root,status,error?,warning?,resident}]}` (see
resident/readiness note above). `warning` is set when the root exceeded an advisory
`security.max_files` / `security.max_total_bytes` default but fit the hard ceiling.
Auto-loaded/resident roots not in the registry are appended with
`resident:true`.

### `POST /api/projects`

Body `{root:string}`.

- `201 {status:"added",project:<absRoot>}` — registers, loads and indexes
  (incremental content-hash) synchronously; emits SSE `project_status`
  `indexing` → `ready`/`error`.
- `200 {status:"using_parent",project:<registered ancestor>,requested:<absRoot>}`
  when `root` is a subdirectory of a registered project.
- `400 {"error":"Invalid or missing root path"}` for missing/non-existent root.
- `400 {"error":"Refusing to register \"<root>\" as a project: <reason>. ..."}`
  for dangerous roots (filesystem root, home, OS temp trees at every depth,
  system dirs, trace state tree, and ancestors containing a state tree).
  Isolated test daemons opt temp fixtures back in via `allow_test_roots`
  (`TRACE_MCP_ALLOW_TEST_ROOTS=1`, `TRACE_MCP_MANAGED_BY=test`, `VITEST` or
  `NODE_ENV=test`).
- `422 {"error":"Refusing to add oversized project \"<root>\": <limit message>","quarantined":true}`
  when the bounded preflight walk breaches a hard limit: an explicit
  `security.max_files` / `security.max_total_bytes` (both accept `0` to disable the
  check) or, when unset, the hard ceilings of 1,000,000 files / 64 GiB
  (`security.max_file_size_bytes` defaults to 1 MiB per file and is not a quarantine
  trigger). A root above the advisory defaults (100,000 files / 8 GiB) but under the
  hard ceiling is accepted with a `warning` instead. On breach the root is persisted
  as an `oversized` quarantine entry and no `.config.json` section, registry row, DB
  or watcher is created. An explicit re-add/reindex clears the quarantine and
  re-runs the preflight.
- `403 {"error":"Auto-registration is disabled (auto_register.mode: \"<mode>\"). Register \"<absRoot>\" deliberately with \`trace-mcp add\` to index it."}`
  when `auto_register.mode` is `never`/`ask` (global `.config.json`, overridden
  by `TRACE_MCP_AUTO_REGISTER_MODE`) and `root` is neither registered nor
  inside a registered ancestor (ancestor routing still answers `using_parent`).
- `500 {"error":"Failed to add project: ..."}` for registry persistence errors.

### `DELETE /api/projects?project=<root>`

- `200` response shape:
  `{status:"removed", project, deletedFiles, keptFiles, kept, freedBytes,
  topology:{subprojects,services}, decisions:{decisions,chunks,clusters,memos},
  failures, watcherUnsubscribed:true}`.
- Missing `?project=` → `400 {"error":"Missing ?project= query param"}`.
- Removes registry row, tears down sessions/clients bound to the project
  (broadcasting `client_disconnect`), releases the DB holder, deletes the index
  DB family (`<db>`, `-wal`, `-shm`, `-journal`, `.watcher-snapshot`) and
  per-connection/session/task-cache DBs (`<name>-<hash>-session-*.db`,
  `daemon-task-cache-*-<hash>.db`), then broadcasts `project_status` `removed`.
- **Busy gate**: deletion cancels the project runtime's `CancelToken` first,
  so any in-flight walk/preflight/extract/edge-resolve/reindex aborts
  cooperatively (error `index cancelled for <root>: project is being removed`)
  and releases the gate promptly, then waits on the per-project
  reindex/load gate (bounded by 2 s). If a non-cooperative holder still holds
  it when the drain times out, the endpoint answers `503 {"error":"project is
  busy — reindex in progress","retryAfterSec":5}` with `Retry-After: 5` and
  leaves the project, registry row and DB artifacts untouched for a later
  retry.
- **Persisted removal sticks**: removal deletes the `.config.json`
  `projects[<root>]` section (and strips the root from any multi-root parent's
  `children` list) as well as the registry row, so a restart does not resurrect
  it from persisted config.
- **Deletion tombstone**: for the whole handler (including writing the
  response) the root is marked deleting. Concurrent `POST /api/projects` and
  MCP initialize for it answer `503 {"error":"project is stopping"}` (with
  `retryAfterSec:5`/`Retry-After: 5`), and the old runtime stays resident with
  status `error` while artifacts are removed so no replacement runtime can be
  created in parallel. After removal, any raced replacement runtime is gated,
  removed and its row unregistered (or the endpoint answers 503) before
  `removed` is returned.
- **Kept DB**: if another registered entry points at the same `dbPath` or a
  live holder marker from another root claims it, the DB family is left in
  place (`keptFiles>`0`, paths in `kept`, `freedBytes:0`); the registry row and
  project bookkeeping are still removed.
- Topology/decision stores are post-MVP, so their counts are always the
  documented zero objects and `failures` only reports filesystem errors.

### `POST /api/projects/reindex?project=<root>`

- `202 {status:"reindex_started",project}`; broadcasts `reindex_started`
  `{type,project,pipeline:"index"}` immediately, runs a forced full
  `index_repository(force=true)` in the background under the per-project
  serialization gate + `<projectHash>-reindex.pid` lock, then broadcasts
  `reindex_completed {type,project,pipeline:"index",duration_ms,summary}`
  (`summary` is the serialised `IndexReport`) or `reindex_errored
  {type,project,pipeline:"index",message}` on failure/lock contention.
- Errors: `400 {"error":"Missing ?project= query param"}`; `404` resolution
  errors `{error, reason:"not_registered"|"folder_missing"}`; `503
  {error, reason:"loading"}` with `Retry-After: 5` when registered but not
  resident (also kicks off a background reload).

### `POST /api/projects/raise-limit?project=<root>`

Bumps the breached limit for a registered project and recovers it from an oversized
quarantine: ×10 for the file limit, ×8 for the total-bytes limit, floored at the
advisory defaults (100,000 files / 8 GiB) and `0` (disabled) past the extreme
ceiling. Only the breached limit is written, as an explicit per-project override in
`.config.json` and in any local config file that already defines that limit; the
unbreached limit stays unset. Clears the quarantine and starts a forced reindex.

- `202 {status:"reindex_started",project:<absRoot>,limits:{max_files,max_total_bytes}}`
- `404` when the project is neither registered, resident, nor quarantined (a
  quarantined root rejected on add is adopted and registered by the action)
- `400` for a dangerous root, missing `project`, or invalid config

### `POST /api/projects/reindex-file[?wait=1|true]`

Body `{project:string, path:string}`.

- Validation errors: `400 {"error":"invalid JSON body: ..."}`,
  `400 {"error":"project is required"}`, `400 {"error":"path is required"}`,
  `400 {"error":"path is outside project root"}` (lexical confinement, with a
  canonical-path retry for mixed symlink spellings, mirroring TS).
- `404 {"error":"project not registered: <project>"}` when unknown.
- `503` + `Retry-After: 5` when the project is registered but idle-unloaded
  (`{"error":"project not ready: reloading"}`, also kicks off lazy reload) or
  resident with status `!= ready` (`{"error":"project not ready: <status>"}`).
- Default (no `wait`): enqueues the repo-relative path in the project's
  deduplicated FIFO queue and answers `202 {status:"queued",path:<rel>}`; one
  drain worker batches up to 64 paths per pass under the project gate and the
  `<projectHash>-reindex.pid` lock, retrying a busy lock with 250 ms → 2 s
  backoff (logging one warning per batch after 30 s of waiting) and stopping
  cleanly on shutdown/project removal.
- `wait=1|true`: runs the incremental index synchronously; `204 No Content` on
  success, `500 {"error":...}` on index failure, and `503 Retry-After: 5
  {"error":"reindex_in_progress: ..."}` when the `<projectHash>-reindex.pid`
  lock is held by a live process or when this daemon's own reindex/load gate
  is already held (immediate `try_lock`, no blocking behind the in-flight
  run).
- A successful full reindex (`POST /api/projects/reindex`) clears a previous
  `Error` project status back to `ready` and broadcasts `project_status
  ready`; MCP initialize / lazy reload re-attempt a runtime settled in `Error`
  (single-flight on the status revision) instead of treating it as final.
- Scoped incremental indexing: the validated/confined repo-relative path is
  fed to `index_paths`, so only that dirty path is read/hashed/parsed (no
  repository walk or content-hash scan of untouched files). If the path no
  longer exists (or is ignored/oversize/non-regular), its prior row is removed
  and its nodes/edges cascade; cross-file edge resolution still uses the
  indexed symbol graph. Response and lock semantics match.

### `GET/DELETE /api/projects/worktree`

- `GET ?project=<worktree>` → `400 {"error":"Missing ?project= query param"}`
  when absent; `200 {"is_linked_worktree":false}` for a main checkout / plain
  directory; `404 {"error":"Canonical checkout \"<name>\" isn't registered
  with this daemon."}` when the worktree's main checkout is not registered;
  `503 {"error":"git could not compute the worktree delta"}` when git cannot
  answer; otherwise `200` with `summarizeWorktreeDelta` (worktree/canonical
  roots + HEADs, `modified`/`deleted`/`untracked` capped at 200, `total`,
  `truncated`, `served_from`, optional `branch_index`, `note`). Delta is
  cached for 2 s.
- `DELETE ?project=<absolute worktree>` → `400 {"error":"Missing or relative
  ?project= query param"}`; deletes only branch-index copies whose sidecar
  names that worktree (never the canonical index) → `200 {"dropped":<n>}`.
- The branch index manager copies the canonical SQLite DB (rusqlite online
  backup), re-indexes the worktree delta with `index_paths`, reuses copies
  after idle unload, rebuilds when `index_head_sha` changes, enforces
  `max_loaded`/`max_snapshots`/`max_disk_mb`/`max_delta_files`, and GCs copies
  whose worktree is gone. `POST /api/projects/reindex-file` for an
  unregistered linked worktree routes to its copy (`204`), or answers
  `202 {"status":"no_copy","reason":...,"path":...}`.
- `serve-http` reads the global config `worktree_index` section (`enabled`
  default `false`, `initial_wait_ms` 3000, `sync_wait_ms` 1000,
  `idle_unload_minutes` 30, `max_loaded` 3, `max_snapshots` 8,
  `max_disk_mb` 8192, `max_delta_files` 2000); `TRACE_MCP_WORKTREE_INDEX`
  forces on/off.

### `GET/POST/PATCH/DELETE /api/clients`

- `GET` → `200 {clients:[{id,name?,project,transport,connectedAt,lastSeen}]}`
  (insertion order). HTTP `/mcp` sessions register a client with
  `transport:"http"` and no `name` (matching TS); `name` can be set by
  `PATCH /api/clients`.
- `POST` body `{id,project,transport?,name?}` (transport default `"stdio"`,
  overwrites same `id`) → `201 {status:"registered"}`; broadcasts
  `client_connect`. Missing `id`/`project` → `400 {"error":"id is required"}` /
  `"project is required"`; malformed JSON → `400 {"error":"invalid JSON body: ..."}`.
- `PATCH` body `{id,name?}` → `200 {status:"updated"}` (also 200 when `id` is
  absent); updates `name` when non-empty, refreshes `lastSeen`, broadcasts
  `client_update` with the provided `name` when the client exists.
- `DELETE ?id=<id>` → `200 {status:"removed"}` always; removes + broadcasts
  `client_disconnect` when the client existed. Missing `id` is still `200`.

### `GET /api/events` (SSE)

- `200 text/event-stream`, `Cache-Control: no-cache`, chunked transfer,
  frames are `data: <JSON>\n\n` (no named events), `: ping\n\n` every 30 s
  (configurable internally for tests), connection stays open until client
  disconnect or shutdown.
- Initial snapshot: one `project_status` per resident project including
  `error?` and a `progress:{phase,processed,total}` object.
- Live events emitted by the MVP:
  - `project_status` `{type,project,status,error?}` for
    `indexing`/`ready`/`error`/`unloaded`/`removed`;
  - `client_connect {type,clientId,project,transport?,name?}`,
    `client_update {type,clientId,project?,name?}`,
    `client_disconnect {type,clientId,project?}`;
  - `reindex_started`, `reindex_completed {duration_ms,summary}`,
    `reindex_errored {message}` (pipeline `"index"`).
- Progress throttle: `indexing_progress` / `embed_progress` are throttled to
  one event per 200 ms per `(project,pipeline)` bucket; terminal
  `reindex_completed`/`reindex_errored`/`embed_completed` events clear the
  bucket and always pass. (The Rust indexer currently emits no progress events,
  but the bus implements the contract for when it does.)

### `/mcp` — MCP Streamable HTTP

- `POST /mcp`: JSON-RPC 2.0 messages; `Accept` containing
  `text/event-stream` (or `*/*`) → `200 text/event-stream` with
  `event: message\ndata: <json>\n\n`; otherwise `200 application/json` with the
  JSON-RPC body. Notifications (no `id`, e.g. `notifications/initialized`) →
  `202 Accepted` empty body. Invalid JSON with a valid session → `400`
  JSON-RPC parse error `-32700`; non-object JSON → `400` `-32600`.
- `initialize` creates a session; the response carries `mcp-session-id: <uuid>`
  (pre-allocated UUID v4, also stored server-side). Subsequent requests must
  send `mcp-session-id`.
  - Unknown session → `404 {"jsonrpc":"2.0","error":{"code":-32000,"message":"Session not found"},"id":null}`.
  - Missing session id on a non-initialize request (any method) →
    `404 {"jsonrpc":"2.0","error":{"code":-32000,"message":"Session expired, reinitialize required"},"id":null}`.
- `GET /mcp` with a valid session id and `Accept: text/event-stream` opens a
  chunked SSE stream (initial `: trace-mcp streamable-http session <id>`
  comment, keep-alive pings, and server-initiated notifications queued by
  requests that did not answer as SSE — see the parity section below). Missing
  `Accept: text/event-stream` → `406` JSON-RPC error; unknown session → `404`.
  Closing the GET stream does not close the session.
- `DELETE /mcp` with a valid session id terminates the session, removes its
  tracked client entry and broadcasts `client_disconnect`; `200` empty body.
  Unknown/missing session follow the 404 errors above.
- Unsupported HTTP method on `/mcp` → `405` with `Allow: GET, POST, DELETE`.
- **Project resolution** for a new session (precedence, pure implementation in
  `trace_daemon::mcp::resolve_project_for_mcp_request`):
  1. `?project=<path>` query param
  2. `X-Trace-Project` header
  3. JSON-RPC body `params._meta["traceMcp/projectRoot"]`
  4. `initialize` `params.clientInfo.name` matched to a tracked client name
     whose project is still registered (unique match only)
  5. sole registered project
  6. zero → `404` JSON-RPC `-32002` `data.reason:"no_projects_registered"`
  7. multiple → `400` JSON-RPC `-32602` `data.reason:"ambiguous_project"`,
     `data.registered:[...]`
  - A hint (1-3) naming a dangerous root is **dropped and logged**; resolution
    continues with the remaining steps. If it then fails, the response is
    `404` `-32002` with `data.reason:"dangerous_root"` and
    `data.projectRoot:<rejected hint>`.
  - The resolved path is widened/narrowed to the deepest known registered root
    (registered ancestor). If no runtime exists:
    - folder missing → `404` `data.reason:"folder_missing"`;
    - dangerous root → `404` `data.reason:"dangerous_root"`;
    - no root markers and unregistered → `404` `data.reason:"no_project_markers"`;
    - otherwise (markers present, or already registered) auto-registers (when
      unregistered) and indexes before creating the session; a failed
      auto-register → `404` `data.reason:"auto_register_failed"`. A failed
      auto-register load rolls back both the registry row and the resident
      runtime (holder released), so the next connect can register and load
      cleanly; an existing runtime settled in `Error` is also re-registered
      when auto-addable before retrying.
  - Existing sessions are routed by session id only (bound project); they do
    not re-run project resolution.
  - Error envelope contract snapshot:
    `rust/fixtures/contracts/daemon_resolution_errors.json`.
- **Session mode hints** resolved per session (see the parity section below
  for precedence and config merging):
  - `?surface=full` — serves the full tool surface (`serve_full_surface`)
    while the `initialize` instructions stay shaped by the client/daemon/config
    preset;
  - `?preset=<name>` — client preset hint (beats env/config, stored verbatim);
  - `?worktree=<path>` — linked-worktree hint; when the global config
    `worktree_index` section (or `TRACE_MCP_WORKTREE_INDEX=1`) enables the
    branch index and the hint names a linked worktree of this canonical
    checkout, index-scope tool calls are served from a branch copy of the
    canonical index (falling back to canonical with `stale_on_branch` marks).
    The stdio proxy passes the session's worktree hint here.
- **Tools**: `trace-mcp::Server` over the same `tools/list` / `tools/call`
  JSON-RPC handling as stdio, shaped per session by the resolved preset,
  `tools.include`/`tools.exclude`, `instructions_verbosity`,
  `agent_behavior` and the separate full-surface serving flag; tool errors
  are `isError:true` payloads with
  `{error:{code,message}}`. The TS wire shim (`$schema`/`execution` stripping)
  is not needed by the slice's schemas (they contain neither key).

### Projects extras

Storage (same files the TS daemon uses):

- `<data_dir>/activity.db` — `journal_entries` + `meta` tables. Opened
  lazily on the first journal/stats request; the open reproduces the TS
  `ActivityStore` constructor (WAL, `busy_timeout=5000`, `synchronous=NORMAL`,
  schema creation and the `meta.recording_since` initialization/read). If the
  open fails, the journal falls back to an empty list and stats omits
  `recording_since` (the TS missing-`ActivityStore` fallback; the Rust daemon
  has no live session journal to fall back to).
- `<data_dir>/topology.db` — `services`, `api_contracts`, `api_endpoints`,
  `subprojects`, `client_calls`, ... (`TOPOLOGY_DDL` subset plus the
  `services.project_group` migration). `GET`/`DELETE` open an existing file
  only; `POST`/`PATCH` create it if missing. The TS `preMigrate()` step runs
  before the DDL: a legacy `federated_repos` table is cleared/dropped (along
  with a legacy `client_calls` FK to it) and a legacy `subprojects` table
  without `project_root` is cleared/dropped so the DDL recreates the current
  schema. The remaining `runOnce` data migrations (dangerous-root pruning,
  duplicate-contract cleanup, snapshot cleanups) are not run.

#### `GET /api/projects/journal?project=<root>&limit=<n>`

- `project` required (missing/empty → `400 {"error":"project query param is required"}`).
- `limit`: `parseInt` base 10, `|| 200`, clamped to `1..1000`.
- Reads `journal_entries` for `project` in `[now - 24h, now]` oldest-first,
  takes the newest `limit`, returns newest-first as
  `[{type:"journal_entry", project, ts, tool, params_summary, result_count,
  result_tokens?, latency_ms?, is_error, session_id}]`; NULL
  `result_tokens`/`latency_ms` are omitted, `is_error` is `r.is_error === 1`.
- `200 []` when the store is absent/unopenable.

#### `GET /api/projects/journal/stats?project=<root>&window=<ms>&before=<ms>`

- `project` required (same `400` as above).
- `window`: digits-only after trim, else
  `400 {"error":"window must be a positive integer number of milliseconds","got":<raw>}`;
  default `3600000` when absent (or `parseInt` yields `0`), clamped to
  `1..86400000`.
- `before`: JS `Number(raw)`, finite and `> 0`; otherwise `now`.
- `200` with `Cache-Control: no-store`, key order `window_ms, window_end,
  total_calls, error_rate, hot_tools, hot_files, latency_buckets,
  error_groups, by_minute, recording_since?` (assigned last, like TS).
  Aggregation mirrors `aggregate()` in `src/api/journal-stats-routes.ts`:
  inclusive `[before-window, before]` window, count-stable hot tools/files
  (top 10), latency buckets `[0,10,50,100,500,1000,5000]` plus open-ended
  `bucket_ms:-1`, error groups in first-seen order, minute-floor pre-filled
  `by_minute` across the window. `recording_since` is
  `max(stored, now - 7d)` when the store is available.

#### `GET /api/projects/subprojects?project=<root>`

- Missing topology DB (or failed open) → `200 {"repos":[],"services":[]}`.
- `project` optional (empty string is treated as absent).
  `repos` = `subprojects` rows (filtered by `project_root` when given) ordered
  by `name`, shaped `{name, repoRoot, services, endpoints, clientCalls,
  lastSynced}` where counts come from `services` at that `repo_root`,
  `api_endpoints` for those services and `client_calls.source_repo_id`.
  `services` = `services` shaped `{id, name, repoRoot, serviceType,
  projectGroup, endpointCount}` ordered by `project_group NULLS LAST, name`,
  scoped to the project's subproject `repo_root`s when `project` is given.
- Query errors → `500 {"error":"<message>"}`.

#### `PATCH /api/projects/services`

Body `{serviceId, projectGroup}`.

- Malformed JSON, `null` or a non-bindable value → `400 {"error":"Invalid JSON body"}`.
- `serviceId` null/missing → `400 {"error":"serviceId is required"}`.
- Opens/creates topology DB (open failure → `500 {"error":"<message>"}`),
  runs `UPDATE services SET project_group = ? WHERE id = ?` with
  `projectGroup ?? null`, returns `200 {"ok":true}` (also for unknown ids).

#### `POST /api/projects/subprojects`

Body `{repoPath, project}`.

- Malformed JSON/`null` → `400 {"error":"Invalid JSON body"}`;
  missing/empty fields → `400 {"error":"repoPath and project are required"}`.
- Opens/creates topology DB (failure → `500`). Resolves both paths
  lexically; nonexistent repo → `400 Repository path does not exist: <abs>`;
  dangerous repo/project roots → `400 Refusing to use "<abs>" as a subproject
  <repo|project> root: <reason>. Point it at a specific source directory, not
  a system or root path.`
- Upserts the `subprojects` row on `(repo_root, project_root)` with
  `name=basename(absRoot)`, `db_path` when the registry index DB exists, and
  refreshes `last_synced`, then returns
  `200 {repo, name, services, contracts, endpoints, clientCalls, linkedCalls}`.
- **Not ported**: `detectServices`, `parseContracts`, `scanClientCalls` and
  cross-service edge building. The response therefore reports `services:0,
  clientCalls:0, linkedCalls:0`, while `contracts`/`endpoints` are the real
  global counts from `api_contracts`/`api_endpoints`.

#### `DELETE /api/projects/subprojects?name=<name-or-repo-root>`

- Missing/empty `name` → `400 {"error":"name parameter is required"}`;
  missing/unopenable topology DB → `404 {"error":"No subproject data"}`.
- Resolves `name` by `subprojects.name = ? OR repo_root = ?` (with the TS
  realpath-on-miss probe), then runs the transactional
  `removeByRepoRoot(repo.repo_root)` cascade: repo-root candidates include the
  path, lexical abs, realpath and `/private` ↔ `/tmp`/`/var` aliases;
  project-root candidates add the same for `projectRoot ?? repoRoot` plus
  TRA-2782 canonical-path project-root discovery. Detaches
  `client_calls.matched_endpoint_id` and `client_calls.target_repo_id`, then
  deletes the repo's services (FK cascade to contracts/endpoints/events/edges/
  snapshots) and scoped subprojects in one transaction, with
  `PRAGMA foreign_keys = ON`.
- `200 {"ok":true}` on match; `404 {"error":"Subproject '<name>' not found"}` otherwise;
  cascade errors → `500 {"error":"<message>"}`.
- **TS parity note**: the TS route calls `manager.remove(name)` →
  `removeByRepoRoot(repo.repo_root)` without a `projectRoot`, so candidate
  project roots are derived from `repo_root`. A row whose `project_root`
  differs from `repo_root` (e.g. registered by `POST` with a separate
  `project`) has its services removed and the route returns `{ "ok": true }`,
  but the `subprojects` row itself is left in place. The Rust port matches
  this behavior (`src/topology/topology-subprojects.ts#removeByRepoRoot`).

## Resident-project runtime (ported from the TS daemon)

- **Filesystem watcher** (`watcher.rs`): one polling watcher per resident
  project. Each scan walks the root with the indexer's ignore stack (hidden
  files, `DEFAULT_IGNORED_DIRS`, `max_file_bytes`, skip symlinks) and diffs
  `(size, mtime_ms)`. Changed paths accumulate in a debounce queue (default
  300 ms, configurable) and fire one incremental `index_paths` batch; deletes
  fire immediately and prune their rows. SQLite sidecars (`-wal`/`-shm`/
  `-journal`), hot-churn runtime state (browser caches, ML tmp/logs, Laravel
  `storage/framework|logs`, Codex scratch trees, atomic-write temporaries),
  config exclude/include globs and descendant-root globs are filtered before
  debouncing. A scan with more changes than the overflow cap reports a dropped
  event in a process-wide tally and runs (or coalesces through) a reconcile
  storm breaker (`3` drops inside `5 min` → `5 min` cooldown → one trailing
  full reconcile), mirroring `src/indexer/watcher.ts`. The baseline snapshot
  is captured before the initial index runs and handed to the watcher when the
  project reaches `ready`, so edits made while indexing are reported on the
  first poll instead of being adopted as already indexed. A root that vanished
  on disk (`walk_repo_report` → `NotFound`) is never treated as an empty tick:
  the watcher triggers the reconcile/unload path once per missing episode.
- **Eager-load cap**: bootstrap loads at most `daemon_eager_load_projects`
  (Rust daemon default `4`, env `TRACE_MCP_EAGER_LOAD_PROJECTS`, `0` =
  unlimited) by recency (`lastIndexed ?? addedAt`); registered projects
  beyond the cap stay `unloaded` (`resident:false`) and lazy-load on first
  request. Four keeps the resident set bounded while warming the projects a
  user is most likely to open.
- **Idle-unload / LRU sweep** (`idle.rs`): every `idle_sweep_interval`
  (default 5 min) resident projects idle past `project_idle_unload_minutes`
  (default `30`, env `TRACE_MCP_PROJECT_IDLE_UNLOAD_MINUTES`; `0` disables
  the TTL rule) are unloaded, then LRU-first evictables fill any over-cap
  remainder. Thirty minutes stays the default because it matches the config
  schema and gives an active working set room to breathe; lower it to 15–20
  for a tighter footprint. Busy (`starting`/`indexing`) and
  pinned (live MCP sessions bound to the root) projects are exempt; an
  over-cap remainder that cannot be evicted logs one warning per episode.
  Unload stops the watcher, releases the DB holder/sentinel/throttle state,
  broadcasts `project_status {"status":"unloaded"}`, and keeps the registry
  row; the next request answers `503` + `Retry-After: 5` while reloading.
  Each sweep also returns retained allocator pages to the OS.
- **Session idle bookkeeping**: `resolve_session_idle_ms` (half the project TTL
  clamped to 5 min…1 h) and `collect_idle_sessions` expose the TS session reap
  threshold contract; the daemon's configurable session TTL sweep reaps stale
  sessions and their client rows.
- **Stalled-indexing warning latch**: projects in `starting`/`indexing` for
  ≥ 15 min log a single warning per episode (`TRA-1843`).
- **Status sentinels** (`heartbeat.ts` / `prune.ts`): per-resident-project
  `<data_dir>/status/trace-mcp-status-<hash>.json` (schema 2: pid, transport,
  heartbeat, tool-call totals/timestamps, active session count) plus
  `trace-mcp-alive-<hash>`, flushed every 5 s while sessions are active and
  30 s idle. Deleting a project removes its sentinel files; a gated orphan
  sweep at startup/daily removes sentinels for unregistered hashes older than
  1 day.
- **Vitals / heap guard / idle exit** (`memory.rs`): periodic single-line
  `Daemon vitals` JSON (RSS, physical footprint, heap proxy, uptime,
  loaded/indexing counts, sweep eligibility breakdown, watcher
  drop/reconcile tally). The heap guard samples physical footprint
  (`phys_footprint` via `proc_pid_rusage` on macOS; RSS fallback elsewhere)
  every 60 s against an absolute ceiling: warn=75 % / restart=87 % of the
  ceiling (default 4096 MB, `TRACE_MCP_HEAP_WARN_MB` /
  `TRACE_MCP_HEAP_RESTART_MB` overrides, `TRACE_MCP_HEAP_GUARD=0` disables).
  Restart requests are gated: none during the 30 s startup grace, while
  bootstrap is running, while any project is `starting`/`indexing`, and only
  after 3 consecutive eligible ticks at the restart threshold; the warn
  fires once per episode. Per-tick RSS is kept as a diagnostic and reported
  alongside footprint in vitals and `/debug/memory`. Before each guard
  sample, after index/reindex completion and during the idle sweep, the
  daemon returns empty allocator pages to the OS
  (`malloc_zone_pressure_relief(NULL, 0)` on macOS, `malloc_trim(0)` on
  Linux; no-op elsewhere) — on the profiled 8-project workload RSS was
  971 MB while live malloc was 61 MB and `phys_footprint` 171 MB. On macOS the
  relief lowers `phys_footprint`, not RSS: returned pages stay in RSS as clean
  reusable memory until the kernel needs them. Crossing
  restart requests graceful shutdown (`heap-pressure`), which records
  resident roots as `heap_pressure` quarantine cooldowns. With no clients,
  sessions, SSE subscribers or in-flight requests for
  `daemon_idle_exit_minutes` (default 15, `0` disables, disabled under
  `TRACE_MCP_MANAGED_BY=launchd`), the daemon self-exits (`idle-exit`).

### Memory REST API (`api_memory.rs`)

Mirrors the TS `memory-routes.ts` / `memory-routes-handlers.ts` contract:

- Decisions: `GET/POST /api/projects/decisions`,
  `PATCH /api/projects/decisions/:id`, `POST /api/projects/decisions/:id/invalidate`
  (optional JSON body `{valid_until}`; absent → now),
  `POST /api/projects/decisions/:id/review`, `GET /api/projects/decisions/timeline`,
  `GET /api/projects/decisions/stats`. List filters: `project` (required),
  `type`, `source`, `symbol_id`, `file_path`, `branch=current|all|<name>`
  (NULL branches included), `q` (FTS, escaped), `review_status`, `include_pending`,
  `limit`/`offset`. Decision `tags` write as a JSON array string; PATCH accepts
  a comma-separated string or array.
- Corpora: `GET /api/projects/corpora?project=`,
  `POST /api/projects/corpora/:name/query` (relevance-ranked excerpt with
  `max_tokens` cap), `DELETE /api/projects/corpora/:name?project_root=` (also
  removes the companion `.pack.md`).
- Sessions: `GET /api/projects/sessions?project=&limit=` lists mined sessions
  attributed to the project (Claude/Claw JSONL discovery plus mined-history
  cursor rows, ownership checked via project path/cwd/config).
- Memory status/mine: `GET /api/projects/memory/status?project=` resolves
  global + per-project + local `.trace-mcp.json` config for
  `memory.background.enabled`; `POST /api/projects/memory/mine` incrementally
  mines conversation JSONL into decisions (regex extractor with the TS quality
  gate, cursor offsets, worktree root adoption, tags, confidence, review state).
- Wire/error behavior follows TS: missing DB reads as empty on GET; writes
  return `503 decisions.db not initialised — run trace-mcp serve first` or
  `404 decisions.db not found`; validation errors use the TS strings/statuses.
  Provider-session mining is not ported (no provider session logs are read).

## Project analysis REST routes (GET)

`rust/crates/trace-daemon/src/api_analysis.rs` ports the TS daemon's
project-analysis REST family (`src/cli.ts`, `src/daemon/rest/graph-smells-routes.ts`,
`src/api/project-stats-routes.ts`). All are `GET` only; other methods fall
through to the shared `404`.

| Route | Behavior |
| --- | --- |
| `/api/projects/symbols` | `?project=&q=&kind=&limit=&isolated=`; `{symbols,count}`; `LIKE` on `name`/`fqn`; `limit` = `min(parseInt(limit ?? 50), 200)`; `isolated=true` keeps ruleless symbols. |
| `/api/projects/symbol/edges` | `?project=&id=`; `{symbol,nodeId,outgoing,incoming}`; `symbol` is omitted when not found, `nodeId` is `null`; missing `id` → 400 `Missing ?project= or ?id= query param`. |
| `/api/projects/graph` | `?project=&scope=&depth=&granularity=&layout=&hideIsolated=&symbolKinds=&maxFiles=&maxNodes=&includeBottlenecks=&highlightDepth=&offset=&limit=`. Cached 30 s with ETag/304 (`X-Cache: HIT\|MISS`). Legacy shape `{nodes,edges,communities}`; opt-in `offset`/`limit` adds `page` (`offset,limit,total_nodes,total_edges,has_more`) and keeps only edges whose endpoints are on the page. |
| `/api/projects/graph/html` | Same graph params + `embedded=true` + `theme=dark\|light`; self-contained D3 HTML (`graph_template.html`). Headers `X-Graph-Nodes/Edges/Communities`; errors and resolution failures are `text/plain`. |
| `/api/projects/graph-stats` | `{totalSymbols,totalEdges,isolatedCount,kindBreakdown,edgeBreakdown}`. |
| `/api/projects/stats` | `{files,symbols,edges,lastIndexed}` (`lastIndexed` ISO-8601 UTC, `null` when empty) plus `truncated:{found,limit}` only when `repo_metadata` proves a capped walk. |
| `/api/projects/smells` | `?priority_threshold=high\|medium\|low`, `category` (comma list), `limit` clamped 0..=2000 (default 500), `offset` strict 0..=1_000_000. Cached 10 s with ETag/304, `X-Total-Count`; `offset>0` adds `offset`/`limit`/`has_more`. `summary`/`total` always describe the full scan. |
| `/api/projects/security` | `?rules=all\|comma-list`, `severity_threshold=critical\|high\|medium\|low`, `include_low_confidence=1\|true`, `limit` clamped 0..=2000. Project resolution runs before query validation (TS order). Unknown rules → 500 `{"error":"[object Object]"}`. Findings are sliced by `limit`. |
| `/api/projects/coverage` | `?project=&limit=`; no registry resolution (any root accepted), 60 s in-process cache, deduplicated gaps/unknown across recursively discovered child projects; invalid `limit` falls back to 500. |
| `/api/projects/files` | `?project=&sort=symbols\|edges\|isolated\|recent&scope=&limit=`; `{files,sort}`; code-file filter + scope matching (`*` glob → `LIKE`, trailing `/`, path fragment); `limit` = `min(parseInt(limit ?? 30), 100)`. |
| `/api/projects/full-stats` | `?project=`; `{project,generated_at,index,tools,decisions,performance,subprojects,quality,content}`, 30 s per-project cache (max 32 entries), `Cache-Control: no-store`, per-section failures degrade to `null`. Registry lookup uses exact `entry.root` match. |

Shared behavior:

- Project resolution reuses `resolve_project_for_rest` (404 `not_registered` /
  `folder_missing`, 503 `loading` + `Retry-After: 5`); a missing index DB for a
  resolved runtime answers 503 `loading`. JSON errors are `{error,reason}`;
  `/graph/html` writes the message as `text/plain`.
- The bounded response cache mirrors `src/daemon/rest/response-cache.ts`:
  24 MiB total, 4 MiB per entry, 64 entries, LRU eviction, scope+version
  pruning, strong ETag `"<hex-len>-<sha256[:16]>"`, `If-None-Match` (weak
  validators and comma lists) → `304`, `Cache-Control: private, max-age=0,
  must-revalidate`, and `Access-Control-Expose-Headers` appended with
  `X-Cache, ETag, X-Total-Count`.
- Cache version uses `total_changes()` plus `PRAGMA data_version` observed on a
  long-lived per-DB connection, so reindexes from another connection invalidate
  entries.

### Known parity gaps

- **Subproject graph merge** (`buildSubprojectGraph` / `topology.db`): the
  graph routes build the single-project graph only; `?scope=project` does not
  merge connected subproject repos.
- **Journal/activity tools + performance latency**: the Rust daemon does not
  write session journals yet. `/api/projects/full-stats` reads
  `<data_dir>/activity.db` (`journal_entries`) when present, but never falls
  back to in-memory per-session journals, so `tools` is an empty window and
  `performance.search_latency_*` is `null` on a Rust-only daemon.
  `embedding_cache_hit_rate` stays `null` (matches TS).
- **`quality.dead_exports` / `untested_symbols`** use the TS route's cheap SQL
  proxies, not the full `get_dead_code` / `untested_symbols` pipelines.
- **`decisions` / `subprojects` sections** read `<data_dir>/decisions.db` /
  `<data_dir>/topology.db` directly when those files exist; absent DBs yield
  empty sections (`total: 0`, `count: 0`).
- **Bottleneck sampling**: for graphs over 500 nodes TS picks random source
  nodes; the Rust port uses a deterministic LCG, so scores are stable across
  calls but may differ from a TS run's sampled approximation (full Brandes runs
  are identical).
- **Graph security/real-ES regex differences**: the Rust rule engine in
  `analysis_security.rs` ports `security-scan.ts` with explicit alternatives
  for the constructs the `regex` crate cannot express (lookahead, PHP `<?=`
  guard, backreferences) and post-filters in code; malformed or exotic inputs
  could classify differently from the JS engine.
- **`full-stats` quality section on unreadable schemas**: queries are run
  best-effort and return `null` for a section query failure, matching TS.

### Core/config/dashboard REST

Mostly in `trace-daemon/src/api_core.rs` (`/debug/memory` lives in `api.rs`)
atop the shared `trace-config` crate (also used by `trace-cli` for JSONC,
state paths and PID-lock helpers):

- `GET /api/settings` → `200 {settings, path, staleProjectPaths, daemon:{port,
  host, log_path, uptime, pid}}`. `settings` is the raw JSONC config at
  `<data_dir>/.config.json` (default template when absent); `staleProjectPaths`
  lists `settings.projects` roots whose folder no longer exists.
- `PUT /api/settings` → validates known sections and root keys with
  Zod-compatible errors: `422 {error:"Validation failed", details:[...]}`
  (`<section>.<path>: <message>` and `<path>: <message>` for
  `auto_update`/`auto_update_check_interval_hours`/`logLevel`; unknown keys
  pass through). Success → `200 {status:"updated", settings}`; malformed or
  non-object JSON → `400 {error}`. Writes a comment-preserving leaf deep merge
  under the `global-config` named lock with an atomic `0o600` write; explicit
  `null` removes a key, arrays/primitives replace wholesale, nested siblings
  survive.
- `GET /api/stats[?since=]` → in-memory reindex ring summary `{total,
  fast_skipped_recent, fast_skipped_hash, fast_skipped_churn, indexed, errors,
  p50_ms, p95_ms, p95_queued_ms}` plus `session_fallbacks:{total, byReason,
  excludedFromTotal, perMin, windowMs}` read from
  `<data_dir>/session-fallbacks.jsonl` (`proxy-send-transient` is excluded from
  `total`). HTTP `reindex-file` calls record ring events. `?since=` accepts
  `s`/`m`/`h`/`d` (bare number = hours); bad values → `400 {"error":"invalid
  'since' duration: <v>. Use s/m/h/d suffix (e.g. 1h, 24h, 7d)."}`.
- `GET /api/savings` → `buildSavingsReport(undefined, {includeDaily:true})`
  shape: measured totals, periods, `daily` array `{date, calls,
  baseline_tokens, response_tokens, tokens_saved, reduction_pct}` and
  `daily_since`, read from `<data_dir>/savings.json`.
- `GET /debug/memory` → `{process, heap, uptime_seconds, caches,
  sessions_top, loaded_projects}` with the TS cache key names
  (`registered_projects`, `clients`, `rateBuckets`, ...).
- `GET /api/dashboard/projects` → `{projects, computing, computedAt}` served
  from a version-2 in-memory cache mirrored to
  `<data_dir>/dashboard-cache.json`; never computes inline. Stale (>5 min),
  cold or version-mismatched caches trigger a background pass; only rows
  present in the registry are returned (placeholder `computing` until filled).
  `POST /api/dashboard/refresh` → `200 {ok:true}` starts a forced background
  pass. Rows carry real SQLite COUNTs plus dead-export/untested-symbol/
  tech-debt approximations; missing registry roots report `status:"missing"`
  and do not carry forward stale grades or findings. `/api/dashboard/history`
  does not exist in the TS contract and stays an empty `404`.
- `GET /api/ai/activity[?limit=]` → `{entries, stats}` from the 200-entry
  newest-first AI request ring; `limit` parses as JS `parseInt` and clamps to
  `1..200` (default 50).

Known WAVE-D gaps: security findings remain `0` (security scanner not ported);
dead-export, untested-symbol and tech-debt grade queries are Rust-side SQL
approximations of the TS analyses (`getDeadExports`, `getUntestedSymbols`,
`getTechDebt`) rather than shared tool calls.

## Registry, paths and locks

- **Data dir**: `$TRACE_MCP_DATA_DIR` → `$TRACE_MCP_HOME` → `$TRACE_HOME`
  (leading `~` expanded) → `~/.trace`, via `trace-core`.
- **Registry** `<data_dir>/registry.json`: `{version:1, projects:{<absRoot>:
  {name, root, dbPath, lastIndexed, addedAt, ...unknown fields preserved}}}`.
  Atomic temp-file + rename writes; failed saves roll back the in-memory
  mutation (registration/unregistration/lastIndexed) so failed persistence is
  never reported as success and a retry re-attempts the save. The store reloads
  externally changed files (mtime + size invalidation with a 50 ms timestamp
  granularity guard, mirroring TS) before reads and before mutating saves, so
  CLI/other-daemon writers sharing the data dir are preserved instead of being
  clobbered by a stale snapshot. Reads tolerate missing/corrupt/unsupported
  versions as an empty registry, drop
  `__proto__`/`constructor`/`prototype` keys, and resolve exact paths plus
  filesystem aliases (`/tmp` vs `/private/tmp`). Registering an existing root
  is idempotent (keeps original `dbPath`/`addedAt`/`lastIndexed`).
- **Per-project DB path**: `<data_dir>/index/<projectName>-<projectHash12>.db`
  (same naming as TS `getDbPath`; existing registry `dbPath` wins).
- **Dangerous roots** (rejected at every registration path — registry, daemon
  HTTP/MCP auto-register, explicit add/init, parent synthesis, and config
  pruning): filesystem root, user home, top-level system dirs (`/tmp`, `/etc`,
  `/usr`, `/Users`, ...), **every descendant of an OS temp tree** (`/tmp`,
  `/var/tmp`, `/var/folders/**`, `$TMPDIR`, `/var/db`, ...), the configured
  data dir/`~/.trace`/`~/.trace-mcp` tree, any path containing a
  `.trace`/`.trace-mcp` component, and any ancestor that contains a trace
  state directory. Isolated test/QA daemons opt temp fixtures back in via
  `DaemonConfig.allow_test_roots` (`TRACE_MCP_ALLOW_TEST_ROOTS=1`,
  `TRACE_MCP_MANAGED_BY=test`, `VITEST`, `NODE_ENV=test`); a live daemon never
  sets any of these, so temp trees stay refused.
- **Root markers** (auto-register/cwd): `.git`, `package.json`, `go.mod`,
  `Cargo.toml`, `composer.json`, `pyproject.toml`, `setup.py`, `setup.cfg`,
  `Gemfile`, `pom.xml`, `build.gradle(.kts)`, `CMakeLists.txt`, `meson.build`,
  `Directory.Build.props`, `pubspec.yaml`, `mix.exs` and similar (see
  `registry::ROOT_MARKERS`).
- **Reindex PID lock** `<data_dir>/locks/<projectHash12>-reindex.pid`:
  JSON `{pid, started_at (epoch ms), hostname, op, stack?}`; exclusive claim
  via temp payload + hard link (O_EXCL semantics); a live same-host holder
  returns `LockError` with holder attribution; dead-pid, malformed or
  different-host stale locks are reclaimed once. Released on drop.
- **DB holder markers** `<dbPath>.holders/<sha256(absRoot)[:16]>.json`:
  JSON `{pid, root, startedAt}` announced while a project runtime is resident
  and removed on release/shutdown/removal; live = pid exists and marker age
  ≤ 24 h. Deletion paths fail safe: unreadable holder dirs count as "in use".
- **DB family**: `<db>` + `-wal`, `-shm`, `-journal`, `.watcher-snapshot`
  (plus `<db>.holders/`). Deletion reports every deleted path and byte count;
  errors are recorded under `failures:[{tier,error}]`.
- **Daemon PID file** `<data_dir>/daemon.pid`: `"<pid>\n[token]\n"` (Linux
  start-time token when readable), written on bind and removed on shutdown if
  it still names this process.
- **Single-flight**: one in-process load per root (`Starting` →
  `Indexing` → `Ready`/`Error`) serialized on the per-project reindex/load
  gate; initial load/index, full reindex, `reindex-file` and artifact deletion
  all take that gate (and indexing takes the `<projectHash>-reindex.pid` PID
  lock), re-checking shutdown, registration and runtime membership after the
  gate is acquired so queued work cannot touch a removed project's DB or
  recreate it after deletion. Different projects load/index on independent
  request/bootstrap threads (SQLite WAL, 5 s busy timeout).

### Preflight limits and quarantine

- **Persisted quarantine** `<data_dir>/quarantine.json`:
  `{version:1, entries:{"<absRoot>":{root,reason:"oversized"|"heap_pressure",message,quarantinedAt}}}`,
  written atomically (temp file + rename; corrupt/unknown-version files read empty).
  Entries survive restarts so a rejected root is not retried on every boot. The
  TypeScript daemon (`serve-http`) reads and writes the same file format and applies
  the same preflight/quarantine/cooldown contract.
- **Bounded preflight** runs before opening a project's index DB / starting a
  watcher on every load, reindex, watch rescan/reconcile and explicit add: a
  bounded walk (`index.check_repo_limits_with_filter_cancel`) counts only the
  non-hidden files the project's index filter accepts (include/exclude globs,
  `ignore.directories`/`ignore.patterns`, root `.gitignore` and `.traceignore`,
  with declared multi-root children exempt from container root `.gitignore`
  rules that ignore the child root or an ancestor directory)
  and their bytes against `security.max_files` / `security.max_total_bytes`:
  advisory defaults are 100,000 files and 8 GiB (exceeding them indexes with a
  non-fatal `warning`), hard ceilings when unset are 1,000,000 files and 64 GiB,
  explicit config values (including `0` to disable a check) are hard caps, and
  `security.max_file_size_bytes` defaults to 1 MiB per file. On breach the root gets an
  `oversized` quarantine entry, status `error` (message naming the breached limit),
  and **no** DB is created or half-indexed and **no** watcher starts, so edits inside
  an oversized tree cannot trigger a watcher storm. Bootstrap skips quarantined roots
  entirely; `POST /api/projects` returns the 422 above before persisting anything.
  Explicit add/reindex or `POST /api/projects/raise-limit` clears the quarantine and
  re-runs the preflight.
- **Heap-restart loop prevention**: a shutdown triggered by heap pressure
  snapshots the resident roots into `heap_pressure` quarantine entries; the
  next startup skips them instead of re-residenting the same heavy projects
  into a restart loop. A normal shutdown/restart clears `heap_pressure`
  entries; explicit add/reindex clears any quarantine for that root.
- **Bootstrap config hygiene**: startup prunes stale `.config.json`
  `projects[<root>]` sections whose key is a dangerous root (with a log), so
  temp fixture bloat in the persisted model is cleaned automatically; removal
  deletes the section and registration preflights before writing either the
  registry or the config.

## Session / proxy modes (MVP)

- Direct MCP clients over HTTP (`/mcp`) and stdio-proxy sessions use the same
  `/mcp` endpoint; proxy-relevant query parameters are parsed and stored on the
  session (`surface=full`, `preset`, `worktree`) and client connections are
  tracked in `/api/clients` (`transport:"http"`).
- Both daemon and stdio paths share the same `trace_mcp::Server` surface,
  including presets, `load_tools` escalation and `get_preset_info`.

### Rust stdio proxy (`trace serve --stdio`)

`trace serve --stdio` mirrors the TS `StdioSession` router
(`rust/crates/trace-cli/src/serve_session/`):

- **Daemon proxy by default**: `/health` + `daemon.pid` decide reachability at
  `$TRACE_MCP_DAEMON_PORT` (default 3741). A reachable daemon receives every
  frame at `POST /mcp?project=<root>[&worktree=<hint>]&surface=full&preset=<name>`
  with `X-Trace-Project` and `mcp-session-id` headers. Only a daemon whose
  `/health` reports the same state home (`dataDir`, or legacy `daemon.pid`)
  owns the session; otherwise a silent/foreign daemon selects the in-process
  `trace_mcp::Server` local backend. No daemon auto-spawn.
  `TRACE_MCP_NO_DAEMON=1` and `auto_spawn_daemon=false` both force local-only
  stdio (no probe, no proxy, no spawn).
  `TRACE_MCP_PROXY_INITIALIZE_TIMEOUT` (ms, default 1000) and
  `TRACE_MCP_PROXY_WARMUP_GRACE_MS` (ms, default 20000) tune the adaptive
  initialize budget (`starting` slices while startup progress moves,
  alive-but-busy grace, RTT-scaled load extra, 120 s absolute cap).
- **Project routing**: deepest registered ancestor (`?project=`), independent
  nested git checkout below a known root, or a linked git worktree routed to its
  canonical repo with a `?worktree=` hint; `X-Trace-Project` is sent as the
  routing fallback.
- **Client lifecycle**: best-effort `POST /api/projects` +
  `POST /api/clients` (`transport:"stdio-proxy"`) at start and on recovery;
  best-effort `DELETE /api/clients?id=<id>` on stop. The id is a per-session
  UUID (`uuid_v4`).
- **Session preset boundary**: `tools/list` responses are filtered by the
  session filter (preset + `tools.include` + `tools.exclude` + `load_tools`
  escalations); filtered-out `tools/call`s answer `-32601`; `load_tools` and
  `get_preset_info` are answered locally from the daemon's full catalog
  (`load_tools` emits `notifications/tools/list_changed`); `batch` rejects
  inner excluded tool names. The local backend builds its `ServerOptions` from
  the same resolved config and implements `get_preset_info` natively.
- **Zero-downtime fallback**: transient send retries (3 attempts, 200/400 ms);
  a lost daemon session (`404` session-not-found / session-expired) is repaired
  by replaying the cached client `initialize` (2 attempts, 10 s) and retrying
  the frame; a failed send probes `/health` — an alive-but-starved daemon keeps
  the session on the proxy and fails only that request (`-32603 Backend send
  failed`, transient streak limit 3, then pinned local with a 60 s re-adoption
  recheck via pid change or `probeMcpHandshake`), while a dead daemon promotes
  to local and replays the same frame. A polling watcher (10 s interval, 30 s
  stability window) swaps backends on stable `/health` transitions. Failed
  notifications are logged and dropped, never promoting.
- **Tests**: `trace-cli/tests/stdio_proxy.rs` spawns the real `trace` binary
  and a `trace serve-http` daemon on an ephemeral port — proxy mode + preset
  filtering + local `get_preset_info`/`load_tools` + client registration and
  unregistration; SIGKILL mid-session followed by transparent local answers in
  the same session; daemon restart followed by transparent reinitialize/retry.
  `mcp_stdio.rs` runs the local path with an isolated data dir and dead daemon
  port.
- **Not ported**: snapshot fast-path and the TS `proxy-entry.ts` thin shim.

## Daemon CLI + supervision (implemented)

`trace daemon` — commands `start`, `stop`, `restart`, `status`, `logs`,
`stats` (`trace-cli/src/commands/daemon.rs` plus `daemon_lifecycle.rs`,
`daemon_diagnostics.rs`, `daemon_inventory.rs`) mirror `src/cli/daemon.ts`,
`src/cli/daemon-stats.ts` and `src/daemon/lifecycle.ts`:

- Exact output strings, flags and exit codes for all six commands (including
  `--force` restart throttle override, `--since` usage error exit `2`,
  `logs --local`, `-n/--lines`, `-f/--follow`, and cross-profile log lookup
  via `lsof` on macOS / `/proc/<pid>/fd/{1,2}` on Linux).
- Spawn lock `<HOME>/daemon-spawn.lock` (`O_EXCL`, `<pid>\n[token\n]`, 30 s
  stale / dead-holder takeover), shared with the desktop app.
- PID ownership `<HOME>/daemon.pid` (`<pid>\n<linux:jiffies|posix:lstart>\n`,
  atomic 0600), liveness + start-token verification against PID reuse,
  re-assert every 30 s while serving, and removal on clean shutdown.
- launchd LaunchAgent on macOS (`~/Library/LaunchAgents/com.trace-mcp.server.plist`)
  generated byte-for-byte with `PLIST_MARKER` `trace-mcp plist v5`,
  `ExitTimeOut` 30 s, `NumberOfFiles` 4096, `StandardOut/ErrorPath` =
  `daemon.log`, `WorkingDirectory` = state home, `TRACE_MCP_MANAGED_BY=launchd`;
  `launchctl bootstrap/bootout/kickstart -k` with attribution NDJSON lines;
  `launchctl print` last-exit / runs parsing and status formatting.
- Detached `serve-http --port N` spawn on other platforms (setsid, append log
  fd, `TRACE_MCP_MANAGED_BY=spawn`, cwd = state home) with child PID file.
- Restart marker `<HOME>/daemon-restart.marker` JSON
  (`{restartedAt, iso, pid}`), 10 min cooldown for a live daemon, `--force`
  override; opt-out sentinel `<HOME>/daemon.disabled`
  (`{reason, disabledAt}`) written by `stop`, cleared by `start`/`restart`.
- `serve-http` startup refusals (Multica `.task_owner` guard + ephemeral
  install path guard, `TRACE_MCP_ALLOW_EPHEMERAL_DAEMON=1` override), launchd
  post-mortem log, unclean-stop diagnosis (`stall-alerts.jsonl` tail,
  OOM `.ips` reports correlated by PID/start time, telemetry reliability
  counters in `telemetry-state.json`), and exit breadcrumb.
- Process inventory (`ps -ax -o pid=,ppid=,rss=,etime=,command=` parsing,
  role classification, duplicate/orphan diagnosis) backs `daemon stop`'s
  stray `serve-http` sweep.

Known gaps in the Rust port: the Rust daemon is a single binary, so the JS
`extract-worker.js` / tree-sitter WASM runtime-intact check is provided as a
function but not applied to the Rust entry; vitals report `projects_loaded`
and `projects_indexing` as `0` (the daemon crate does not expose its project
manager counts to the CLI); launchd calls are not exercised by CI (tests use
temp state homes and fake processes, never the real LaunchAgent); auto-update
and pending-reindex stamps remain post-MVP. Idle unload/LRU, eager-load cap
and watcher indexing are covered by the resident-project runtime section
above.

## AI, Ask and Benchmark Lab (WAVE D)

`rust/crates/trace-daemon/src/api_ai.rs` implements the AI REST family with
TS-compatible wire shapes (methods, paths, query params, JSON fields, status
codes, SSE frames and error bodies):

- `GET /api/ask/provider?project=<root>` — resolves the project with
  `requireReady` (`404 not_registered` / `folder_missing`, `503 indexing` /
  `loading` with `Retry-After: 3|5`), then mirrors TS `resolveProvider`
  precedence: environment keys (`GROQ_API_KEY` → `groq
  (llama-3.3-70b-versatile)`, `ANTHROPIC_API_KEY` → `anthropic
  (claude-sonnet-4-6)`, `OPENAI_API_KEY` → `openai (gpt-4o-mini)`,
  `GOOGLE_ACCESS_TOKEN` + `GOOGLE_CLOUD_PROJECT` → `vertex
  (gemini-2.5-flash)`), then config fallback (`ai.enabled` + `ai.provider`
  `openai|ollama|vertex` with `api_key`/`base_url`/`inference_model`/
  `vertex_project`/`vertex_location`). `ai.enabled && ai.features.inference ===
  false` yields the TS disabled-inference message; no provider yields the
  multi-line `No LLM provider found…` hint. `GET` wraps resolution failures in
  `200 {"error": message}`. Config is read from `<data_dir>/.config.json`
  (JSONC, global `projects[projectRoot]` overlay) plus local cosmiconfig search
  places walked up from the project root.
- `POST /api/ask?project=<root>` (SSE) — body `{messages, model?, provider?,
  budget?}`. Validation errors in TS order: `Missing ?project= parameter`,
  `Invalid JSON body`, `messages array is required`, `No user message found`.
  Streams `data: {"type":"phase","phase":"retrieving"}`, the retrieval phases
  and a terminal `error` event.
- Ask sessions: `GET/POST /api/ask/sessions`, `GET/DELETE
  /api/ask/sessions/:id`, `POST /api/ask/sessions/:id/messages` (SSE, adds the
  `{type:"context_envelope"}` event before streaming), `POST
  /api/ask/sessions/:id/slash` (`find`, `impact`, `scan`). Session/message
  order matches TS: session lookup → body parse → validation → project ready
  check → persist the user message (auto-title: `New chat` → first 60 chars) →
  SSE. Validation errors include `project_root is required`, `content is
  required`, `Session not found`, `Project not found or not ready`, `command
  must be one of: find, impact, scan`, `/find requires a query argument`,
  `/impact requires a symbol_id argument`.
- Chat storage: `<data_dir>/chat.db` (SQLite WAL, `0600`, 5 s busy timeout,
  `foreign_keys=ON`) with `chat_sessions` + `chat_messages` (FK cascade,
  indexes `idx_chat_messages_session`, `idx_chat_sessions_project`), epoch-ms
  `created_at`/`last_msg_at`.
- Slash replies persist as assistant messages with NULL `context_envelope` and
  return `200 {id, content}`: `/find` via the Rust `search` tool; `/impact` via
  `get_change_impact`; `/scan` calls `scan_security`.
- Benchmark Lab: `GET /api/benchmark-lab/arms` (`file-reading`, `minimal`,
  `standard`; preset tools from `trace_mcp::presets::preset_members`), `GET
  /api/benchmark-lab/fixtures` (the eight pinned fixtures from
  `tests/recall-harness/fixtures`, embedded at build time), `GET
  /api/benchmark-lab/runs[?id=]`, `GET /api/benchmark-lab/export?id=` (markdown
  report; `400 Missing ?id= query param`, `404 No Benchmark Lab run: <id>`),
  `POST /api/benchmark-lab/run` (`{project?, arms?, fixtureIds?}`; errors `No
  project selected and none registered. Add a project first.`, `No index for
  <root>. Run \`trace-mcp add <root>\` first.`, `Unknown arm. See GET
  /api/benchmark-lab/arms.`). Run records are written atomically to
  `<data_dir>/benchmark-runs/<sanitized-run-id>.json`; the list is newest-first
  and skips unreadable/invalid files. The runner uses the Rust tools
  (`search`, `search_text`, `get_symbol`, `pack_context`) and a temporary
  SQLite decisions DB (same DDL/FTS5 ranking as the TS store) for
  `decisions_seed` fixtures.

### AI / Ask / Benchmark Lab gaps

- **LLM streaming transport**: no HTTP/TLS client crate is linked into
  `trace-daemon`, so once a provider resolves and retrieval succeeds, `POST
  /api/ask` and `POST /api/ask/sessions/:id/messages` emit the phase (and
  `context_envelope`) events and end with `{type:"error", message:
  "<provider>: LLM streaming transport is not available in the Rust daemon
  build (no HTTP/TLS client linked)"}`. No assistant turn is persisted, which
  matches the TS catch-path behavior. Provider resolution, validation, project
  gating, retrieval envelope, SSE framing, session persistence and slash
  commands are at parity.
- **`/scan` slash command**: the Rust `scan_security` tool is not ported yet
  (`unsupported: scan_security is not ported yet…`), so the command renders
  the TS error markdown `<!-- slash:scan -->\n**Error:** …`.
- **Benchmark Lab token counts**: `trace_token::estimate_tokens` (a
  deterministic fixed-point estimate) stands in for exact `o200k_base`
  tokenization, so `tokens`, `total_tokens`, `median_tokens_per_fixture` and
  `cost_usd` are estimates.

## Post-MVP parity checklist (TS-golden tracked)

Every route is tracked against the captured TypeScript goldens in
`rust/fixtures/contracts/daemon_rest/` (full route catalog:
[`docs/rust-daemon-api-contract.md`](rust-daemon-api-contract.md)).
`[x]` = Rust matches the TS golden; `[ ]` = not at parity yet (expected-missing
empty `404`, or a documented partial gap — see `KNOWN_PARTIAL_GAPS` in
`rust/conformance/src/daemon_diff.rs`).

Run the differential gate after implementing a route:

```bash
cargo run -p trace-conformance -- daemon-rest
cargo run -p trace-conformance -- daemon-rest --report target/conformance/daemon-rest-report.json
cargo run -p trace-conformance -- daemon-rest --fail-on-gaps   # strict: fails while any [ ] remains
```

### Core / config / dashboard / settings / stats / savings / debug / AI activity

- [x] `OPTIONS *` CORS preflight; `GET /health`; `GET/POST /api/projects`;
  `POST /api/projects/reindex`; `POST /api/projects/raise-limit`;
  `POST /api/projects/reindex-file`;
  `GET/POST/PATCH/DELETE /api/clients` — golden `core.json` (match TS).
- [x] `/mcp` `GET/POST/DELETE` probe payloads — golden `core.json`; full MCP
  wire parity is tracked by `cargo run -p trace-conformance -- replay`.
- [ ] `GET /api/events` initial SSE snapshot progress shape — golden
  `core.json` (`core.events.initial_snapshot`). Rust MVP emits
  `progress:{phase,processed,total}`; TS emits
  `progress:{indexing,summarization,embedding}` snapshots (allowed diff path
  `/0/progress`).
- [ ] `DELETE /api/projects` topology/decision-store counts and DB family
  deletion — golden `core.json` (`core.projects.remove.second`). Rust MVP
  reports `deletedFiles:1` and zero topology counts, TS reports
  `deletedFiles:2`, `topology:{subprojects:1,services:1}` (allowed diff paths
  `/deletedFiles`, `/topology`, `/decisions`).
- [ ] `GET/PUT /api/settings` — golden `config.json`.
- [ ] `GET /api/dashboard/projects`, `POST /api/dashboard/refresh` — golden
  `dashboard.json`.
- [ ] `GET /api/stats` — golden `stats.json`.
- [ ] `GET /api/savings` — golden `savings.json`.
- [x] `GET /debug/memory` — golden `debug.json` (harness sends FIN after
  reading the earlier `/api/events` snapshot and waits for the daemon to end
  the stream, so `caches.sseConnections` is captured at 0 like TS).
- [ ] `GET /api/ai/activity` — golden `ai-activity.json`.

### Graph / quality / stats / symbols / smells / security / coverage / files

- [ ] `GET /api/projects/symbols`, `GET /api/projects/symbol/edges` — golden
  `symbols.json` (expected-gap: Rust's TS parser fills `fqn`, its node ids
  differ, and it lacks TS `member_of` edges / `calls` metadata).
- [x] `GET /api/projects/graph`, `GET /api/projects/graph/html` — golden
  `graph.json`.
- [ ] `GET /api/projects/graph-stats` — golden `graph.json` (expected-gap:
  Rust indexer lacks `member_of` edges).
- [ ] `GET /api/projects/stats`, `GET /api/projects/full-stats` — golden
  `project-stats.json` (expected-gap: missing `member_of` edges, no symbol
  cyclomatic metrics, topology.db subproject rows not auto-created).
- [ ] `GET /api/projects/quality` — golden `quality.json`.
- [x] `GET /api/projects/smells` — golden `smells.json`.
- [x] `GET /api/projects/security` — golden `security.json`.
- [x] `GET /api/projects/coverage` — golden `coverage.json`.
- [x] `GET /api/projects/files` — golden `files.json`.

Analysis routes are implemented in `api_analysis.rs`; see
"Project analysis REST routes (GET)" above for contract details. The
`daemon-rest` gate reports `matched` for the checked routes and
`expected_gap` for the remaining indexer/topology differences documented
in `KNOWN_PARTIAL_GAPS` (`rust/conformance/src/daemon_diff.rs`).

### Journal / subprojects / services

- [x] `GET /api/projects/journal`, `GET /api/projects/journal/stats` — golden
  `journal.json` (`activity.db`).
- [x] `POST /api/projects/subprojects` validation, `PATCH /api/projects/services`
  persistence — golden `subprojects-services.json` (validation probe + write).
- [ ] `GET/DELETE /api/projects/subprojects` on a fresh store — golden
  `subprojects-services.json`. Rust reads `topology.db` but does not run the TS
  store initialization on project add/index (`detectServices`/subproject row),
  so a fresh store lists `repos:[]`/`services:[]` and DELETE answers
  `404 {"error":"No subproject data"}` where TS reports the repo/monolith
  service and `Subproject '<name>' not found` (allowed diff paths: `/repos`,
  `/services`, `/error`).

### Memory / decisions / corpora / sessions

- [x] `GET/POST /api/projects/decisions`, `PATCH /api/projects/decisions/:id`,
  `POST .../invalidate`, `POST .../review`, `GET .../timeline`,
  `GET .../stats` — golden `memory.json`.
- [x] `GET /api/projects/corpora`, `POST /api/projects/corpora/:name/query`,
  `DELETE /api/projects/corpora/:name` — golden `memory.json`.
- [x] `GET /api/projects/sessions`, `GET /api/projects/memory/status`,
  `POST /api/projects/memory/mine` — golden `memory.json`.

### Ask / AI / benchmark-lab

- [ ] `GET /api/ask/provider`, `POST /api/ask`, `GET/POST /api/ask/sessions`,
  `GET/DELETE /api/ask/sessions/:id`, `POST /api/ask/sessions/:id/messages`,
  `POST /api/ask/sessions/:id/slash` — golden `ask.json`.
- [ ] `GET /api/benchmark-lab/arms|fixtures|runs|export`,
  `POST /api/benchmark-lab/run` — golden `benchmark-lab.json`.

### Worktree

- [ ] `GET /api/projects/worktree`, `DELETE /api/projects/worktree` — golden
  `worktree.json`.

### MCP router and daemon plumbing (non-route post-MVP items)

- [x] `/mcp` probe payloads and MVP session router (see `/mcp` contract above;
  wire parity tracked by `cargo run -p trace-conformance -- replay`).
- [x] `/mcp` session router parity: project resolution (incl. topology.db
  subprojects served read-mostly), auto-register notice + notice gate
  (`never`/`ask` → `403` on `POST /api/projects`, `404` on `/mcp`),
  resolution telemetry snapshot, server-initiated notifications on POST SSE
  and the standalone `GET /mcp` stream, per-session presets/tool filtering,
  deferred `load_tools`, idle-session and orphaned session-DB sweeps (see
  `/mcp` session-router parity below).
- [ ] MCP surface details: TOON output, wire shim (`$schema`/`execution`),
  resources/prompts registries, client profile retargeting.
  (Presets/tool filtering, `load_tools`, `get_preset_info` and the Rust CLI
  stdio proxy/router in `trace-cli/src/serve_session/` are implemented.)
- [ ] Project/config persistence: full `.config.json` write paths/sections,
  `config.json` project entries, `auto_register.exclude` globs, topology and
  decisions DB cleanup/counts, status sentinels, activity DB journaling.
- [ ] Daemon lifecycle/supervision beyond the implemented CLI parity (see
  "Daemon CLI + supervision (implemented)" above): `trace daemon
  start|stop|restart|status|logs|stats`, launchd plist v5 / detached spawn,
  spawn locks, PID ownership, `daemon.log` rotation/vitals/breadcrumbs, and
  `daemon stop` stray-process sweep are ported **but not golden-tracked here**;
  still open:
  post-update pending-reindex stamps, auto-update, worktree branch index
  manager, `call_project_tool` relay, background memory scheduler.

The harness gate fails on any divergence from the golden on an implemented
route; the `expected_gap` allowances listed above (and in `KNOWN_PARTIAL_GAPS`)
are the only documented partials. When a route reaches golden parity, tick its
checkbox here and run the harness with `--fail-on-gaps` in review.

## Contract tests

- Unit tests in-crate cover HTTP parsing/CORS/SSE chunking, registry
  persistence/extras/aliases, dangerous roots/markers, PID locks/holders/DB
  family, event throttle, resolution precedence, time/UUID and rate limiting.
- Resident-project runtime units: watcher debounce/filters/glob matcher/storm
  breaker/snapshot diff, eager-load ranking + multi-root child pull-in,
  idle/unload planning + pin/busy exemptions + stall latch, status sentinel
  write/delete/orphan sweep, heap threshold resolution + guard state machine,
  vitals + `/debug/memory` payload shapes, reindex queue dedupe/backoff.
- Integration (`trace-daemon/tests/daemon_integration.rs` + `project_runtime.rs`):
  real TCP HTTP/SSE roundtrips on an ephemeral loopback port with isolated temp
  dirs — startup phases, project add/reindex/reindex-file/delete, 413/400/
  404/503 contracts, Streamable-HTTP sessions (SSE + JSON, notifications, GET
  stream, DELETE, stale sweep), project resolution/auto-register/hints,
  `/api/events` snapshot and live events, clients CRUD, lock busy 503, graceful
  shutdown releasing pid and holders; plus watcher incremental reindex +
  delete-prune, eager-load cap deferral, LRU unload with `unloaded` event and
  lazy reload, pinned-project exemption, queued reindex-file retry backoff,
  `/debug/memory` + sentinel lifecycle/tool-call counter + delete cleanup,
  client-aware idle self-exit and heap-guard restart shutdown.
- Projects extras (`trace-daemon/tests/projects_extras.rs`): HTTP roundtrips
  with seeded `activity.db`/`topology.db` — journal list/limit/omissions,
  stats window/`before`/error contract + `Cache-Control`/`recording_since`,
  subproject list filters/counts/ordering, service group updates, subproject
  add validation/upsert, delete cascade/FK detach/symlink alias, legacy
  topology pre-migration (`federated_repos`, `subprojects` without
  `project_root`) and the manager.remove scope parity case.
- Integration (`trace-daemon/tests/worktree_index.rs`): real temporary git
  main repo + linked worktree — worktree REST GET/DELETE, branch-index serving
  of index-scope tools, `get_index_health` worktree summary, reindex-file
  routing, canonical fallback `stale_on_branch` warnings, delta-limit refusal.
- Analysis REST (`trace-daemon/tests/analysis_rest.rs`): all 11 analysis
  routes against an indexed fixture — resolution errors (400/404/503),
  `stats`/`graph-stats`/`symbols`/`symbol/edges`/`files` shapes, graph JSON
  cache HIT/304, pagination + edge filtering, malformed numeric params,
  graph HTML + embedded CSS + `X-Graph-*` headers, smells pagination and
  `X-Total-Count`, security findings/rule filters/error mapping, coverage
  dedup + limit fallback + unregistered-root behavior, and full-stats
  sections with `Cache-Control: no-store`.
- AI REST (`trace-daemon/tests/ai_api.rs`, offline): Ask provider resolution
  (no-provider hint vs. resolved provider, unregistered project 404), `POST
  /api/ask` validation + SSE error stream, ask-session CRUD / messages /
  auto-title persistence, slash `/find` + `/impact` + `/scan` markdown, and
  Benchmark Lab arms/fixtures/runs/export plus a full run against a
  temp-indexed fixture repo.
- Memory REST (`trace-daemon/tests/memory_api.rs`): isolated temp `HOME` and
  data dir covering validation/error envelopes, decision CRUD/filter/FTS/
  pagination/review/invalidate/stats/timeline, corpora list/query/delete
  (including `project` vs `project_root`), status config merge, incremental
  mining, and sessions ownership filtering.
- Integrations (`trace-daemon/tests/core_api.rs`): settings GET/PUT
  (deep merge, comment preservation, section `null` removal, Zod-shaped 422s,
  400s, stale project paths), `/api/stats` ring + fallback summaries and bad
  `?since=`, `/api/savings` populated `daily`, `/debug/memory`,
  `/api/ai/activity` clamping, dashboard disk-cache version 2 / refresh /
  missing-root stale-grade removal, and `/api/dashboard/history` 404.
- `trace-config` unit tests cover JSONC parsing/comment-preserving edits,
  named locks, duration parsing, reindex/fallback/AI-tracker summaries and
  settings validation formatting.
- CLI e2e (`trace-cli/tests/serve_http.rs`): spawns the real `trace` binary —
  bind-host refusal, EADDRINUSE exit `2`, cwd auto-registration + MCP over
  HTTP + SIGTERM exit `0`, `$TRACE_MCP_DAEMON_PORT` and `serve --http` alias.
- CLI stdio proxy (`trace-cli/tests/stdio_proxy.rs`): spawned daemon on an
  ephemeral port — proxy mode with preset filtering, `get_preset_info` /
  `load_tools`, client registration lifecycle, SIGKILL mid-session → local
  fallback without a session drop, restart → reinitialize + retry.
- Snapshot: `rust/fixtures/contracts/daemon_resolution_errors.json`.
- Differential REST/SSE contract harness (`rust/conformance`, `daemon-rest`):
  boots the Rust `trace` binary in a seeded temp workspace and replays the 81
  captured TS requests from `rust/fixtures/contracts/daemon_rest/`
  (`cargo run -p trace-conformance -- daemon-rest`; see the parity checklist
  above and `docs/rust-daemon-api-contract.md`).
- Fixtures: `rust/fixtures/daemon/{repo,second}/`.

## `/mcp` session-router parity (WAVE D)

The behaviors below port `src/cli.ts` serve-http `/mcp` +
`src/daemon/{router,project-bookkeeping,session-guards,resolution-telemetry}`
to the Rust daemon (the daemon serves `/mcp` directly; the `trace-cli`
stdio proxy in `serve_session/` routes to it).

### Project resolution extras

- **Known subprojects** (`src/subproject/resolve.ts`): read-only
  `topology.db` (`<data_dir>/topology.db`, table `subprojects.repo_root`).
  Resolution picks the deeper of the registered ancestor and the deepest
  registered subproject root covering the requested path; `/` rows are
  ignored. A root that is itself a known subproject and not in
  `registry.json` is served **read-mostly**: indexed once, no registry row,
  DB under `<data_dir>/index/ephemeral/<name>-<hash>.db`, `auto_register.mode`
  does not block it, and a failed load evicts only the runtime. Registry
  projects always win full watched mode.
- **Telemetry** (`src/daemon/resolution-telemetry.ts`): every unresolvable
  resolution (`no-projects`, `ambiguous`) best-effort writes
  `<data_dir>/status/trace-mcp-daemon.json` (`schema:1`, `pid`, `started_at`,
  `updated_at`, `unresolvable_total`, `dangerous_hints_total`,
  `last_unresolvable_at`, `last_resolution`, `last_hinted_root`,
  `last_hint_reason`). Dropped dangerous hints increment
  `dangerous_hints_total` and set `last_hinted_root`/`last_hint_reason`
  without changing `last_resolution`; resolvable requests do not touch it.
- **Auto-register gate** (GH#1371 / TRA-1881): `auto_register.mode`
  `never`/`ask` (global `.config.json`, overridden by
  `TRACE_MCP_AUTO_REGISTER_MODE=always|never|ask`; JSONC comments/trailing
  commas accepted) refuses new implicit registrations. `POST /api/projects`
  answers the exact TS `403`; `/mcp` keeps the existing `404`
  `auto_register_failed` envelope. Already-registered roots and ancestor
  routing still resolve, and the config is re-read per request.
- **Auto-register notice** (`src/daemon/router/auto-register-notice.ts`):
  on an `initialize` that created a new registry row (not previously
  registered, not explicit), the exact notice text is appended to the
  initialize `result.instructions`. The claim is single-flight across
  concurrent sessions and persisted as `autoRegisterNoticedAt` on the
  registry entry; later sessions and `explicit:true` entries stay quiet.
  Deliberate deviation: TS attaches the notice in the stdio proxy; the Rust
  daemon places the notice on the `/mcp` initialize instructions directly,
  and the stdio proxy forwards them.

### Sessions, sweeps and clients

- **Server-initiated notifications** (`notifications/tools/list_changed`
  from `load_tools`, etc.): after a `POST /mcp` tool call, pending
  notifications are drained. If the POST accepted SSE they are written as
  `event: message\ndata: <json>\n\n` frames before the response frame (TS
  order); otherwise they queue on the session and wake its `GET /mcp` SSE
  reader (per-session wake pipe) so the standalone stream emits them.
- **Idle session sweep** (`project-bookkeeping.ts`): `session_idle_ttl` is
  derived at startup from `project_idle_unload_minutes` (default 30 → half =
  15 min; env `TRACE_MCP_PROJECT_IDLE_UNLOAD_MINUTES` overrides), clamped to
  `[5 min, 1 h]`; sessions are reaped when `now - lastSeen >= idleMs` (a
  non-positive TTL disables the TTL sweep), waking any `GET /mcp` stream and
  closing it.
- **Dead proxies**: the stdio proxy sends its process ID (`/mcp?pid=`, and
  `pid` in the `POST /api/clients` body). The same sweep (every 5 min) closes
  the session and client rows of a proxy whose process is gone, for example
  after `SIGKILL`, without waiting for the idle TTL. A PID the daemon cannot see
  at registration is ignored. `pid` is never returned by `GET /api/clients`.
- **Stale clients**: the periodic sweep reaps `/api/clients` rows whose
  `lastSeen` is older than 1 h and broadcasts `client_disconnect`. `/mcp`
  traffic does not touch client `lastSeen` (only client PATCH does), matching
  TS.
- **Session DB sweep** (`src/daemon/router/session-db.ts`): at startup
  (bootstrap thread) and hourly, orphaned
  `*-session-<8 hex>.db` families in `<data_dir>/index/` are removed
  (sidecars `-wal`/`-shm`/`-journal`/`.watcher-snapshot`): dead owner pid
  (from `server_state` `pid`), empty files older than 5 min, or unreadable
  owner older than 7 days. Live owner pids, fresh empty files and non-matching
  project DBs are kept.
- **Client rows**: `GET/POST/PATCH/DELETE /api/clients` remain compatible;
  `/mcp` `initialize` registers a tracked client row (`transport:"http"`)
  bound to the project, and `DELETE /mcp` removes it and broadcasts
  `client_disconnect`.

### Per-session options

- Config merge mirrors `loadConfig`: global defaults → global
  `projects[absRoot]` section → local cosmiconfig file (search order
  `.trace/.config.json`, `.trace.json`, `.trace-mcp/.config.json`,
  `.trace-mcp.json`, `.trace-mcp`, `.config/trace.json`,
  `.config/trace-mcp.json`, `package.json` (`trace-mcp` key), stopping at
  `$HOME`). Top-level merge is shallow; local `null` values are skipped.
- Preset precedence: `?preset=<name>`; else daemon `--preset`; else
  `TRACE_MCP_PRESET`; else `tools.preset`; else `minimal`. `?surface=full`
  sets `ServerOptions.serve_full_surface`: `tools/list`/`tools/call` serve the
  full surface while the `initialize` instructions stay shaped by the resolved
  preset (matching TS `serveFullSurface`). `tools.instructions_verbosity`,
  `tools.agent_behavior`, `tools.include`, `tools.exclude` and
  `tools.client_profile` (env `TRACE_MCP_CLIENT_PROFILE` first) feed
  `trace_mcp::ServerOptions`.
- Deliberate deviation: the `client_profile` value is passed through as a
  profile name; the TS profile-retargeting layer is post-MVP.

### Deliberate gaps (out of scope)

- `auto_register.exclude` glob matching and the TS `isEphemeralProjectRoot`
  path heuristic for ordinary roots are not implemented (only read-mostly
  subprojects use `index/ephemeral`).
- `src/daemon/router/{message-router,proxy-timeout,handshake-watchdog}.ts`
  are stdio-proxy plumbing: the Rust daemon answers each `/mcp` request
  in-process while the `trace-cli` stdio proxy implements client-side routing,
  adaptive initialize timeout and local fallback (`trace-cli/src/serve_session/`).
  Session guards that apply to direct HTTP sessions are honored daemon-side;
  proxy-only handshake watchdog semantics are N/A there.
- `GET /api/projects/subprojects` and the topology write paths remain
  post-MVP; only read-only subproject resolution is implemented.
- Other TS backends (`config.json` project entries, decisions/topology
  cleanup counts, activity journals) remain as listed under post-MVP.
