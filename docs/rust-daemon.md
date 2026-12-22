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
`/Users/nikolai/.ao/data/artifacts/trace-mcp-20/cli-contract.md`, and
`docs/rust-rewrite.md` (§4.5/§7). This document is the **explicit MVP contract**
and the **explicit list of post-MVP endpoints**.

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
  `--host`. There is **no authentication**; the loopback interface is the trust
  boundary. Non-loopback without `--allow-remote` is refused on stderr, exit `1`.
- **Default port**: `$TRACE_MCP_DAEMON_PORT` when it parses as a `u16`, else
  `3741`; explicit `-p/--port` wins.
- **Exit codes**: `0` graceful shutdown on `SIGINT`/`SIGTERM`/`SIGHUP`;
  `1` bind-host refusal or other startup/bind failure; `2` port already in use
  (EADDRINUSE).
- **Logs**: stderr only (never stdout). `daemon.log` rotation/auto-update/
  launchd supervision are post-MVP.
- **Startup**: the listener binds before project loading; `/health` answers
  `{status:"starting", phase:"startup_index", progress:{...}}` until bootstrap
  (auto-register cwd when it has root markers, then load every registered
  project) completes, then `status:"ok"`.
- **Graceful shutdown**: stops accepting, closes SSE streams, waits up to 2 s
  for in-flight request handlers, background reindex jobs and bootstrap
  (bootstrap is tracked by the active counter; if the grace elapses while a
  long initial index is still running the bootstrap handle is detached rather
  than joined unbounded, so shutdown cannot hang behind startup), exits
  bootstrap between projects, releases DB holder markers and removes
  `daemon.pid`.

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
- Registered but non-resident (startup before load / no sweep in MVP):
  `{root,status:"unloaded",resident:false}`.
- `GET /api/projects` deliberately reports index-readiness instead:
  registered non-resident rows show `status:"ready",resident:false`; resident
  rows show live status; correlate via `resident`.

### `GET /api/projects`

`200` `{projects:[{root,status,error?,resident}]}` (see resident/readiness note
above). Auto-loaded/resident roots not in the registry are appended with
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
  for dangerous roots (filesystem root, home, OS temp root, system dirs, trace
  state tree).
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
- **Busy gate**: deletion takes the project's reindex/load gate first (bounded
  by 2 s). If an in-flight load/reindex still holds it when the drain times
  out, the endpoint answers `503 {"error":"project is busy — reindex in
  progress","retryAfterSec":5}` with `Retry-After: 5` and leaves the project,
  registry row and DB artifacts untouched for a later retry.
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
- Default (no `wait`): queues background work under the project gate and the
  `<projectHash>-reindex.pid` lock, answers `202 {status:"queued",path:<rel>}`
  before indexing; a busy cross-process lock retries until free.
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
    `indexing`/`ready`/`error`/`removed`;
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
  comment, keep-alive pings, server-initiated notifications post-MVP). Missing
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
- **Session mode hints** recorded on the session/client:
  - `?surface=full` — stdio-proxy marker (proxy applies its own preset
    client-side; the Rust slice serves all three builtin tools anyway);
  - `?preset=<name>` — stored verbatim (no preset/tool filtering in the slice);
  - `?worktree=<path>` — stored verbatim; branch-index routing is post-MVP.
- **Tools**: the existing `trace-mcp::Server` surface (`get_outline`,
  `get_symbol`, `search`) over the same `tools/list` / `tools/call` JSON-RPC
  handling as stdio; tool errors are `isError:true` payloads with
  `{error:{code,message}}`. The TS wire shim (`$schema`/`execution` stripping)
  is not needed by the slice's schemas (they contain neither key).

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
- **Dangerous roots** (rejected for registration/auto-register/hints): filesystem
  root, user home, OS temp dir itself, top-level system dirs (`/tmp`, `/etc`,
  `/usr`, `/Users`, ...), configured data dir/`.trace`/`.trace-mcp` tree and any
  path containing a `.trace`/`.trace-mcp` component. Subdirectories of the OS
  temp dir stay allowed. TS test-fixture-path rejection (TRA-2946) is not
  ported.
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

## Session / proxy modes (MVP)

- Direct MCP clients over HTTP (`/mcp`) and stdio-proxy sessions use the same
  `/mcp` endpoint; proxy-relevant query parameters are parsed and stored on the
  session (`surface=full`, `preset`, `worktree`) and client connections are
  tracked in `/api/clients` (`transport:"http"`).
- **Not ported in WP-I**: the stdio→HTTP `StdioSession`/`ProxyBackend` router
  and `proxy-entry.ts` thin proxy (the Rust `trace serve --stdio` remains a
  local in-process server). Tool preset filtering, worktree branch indexes,
  and snapshot fast-path are post-MVP.

## Explicit post-MVP endpoints (return empty `404` in the MVP)

These are documented in the daemon API contract but intentionally **not**
implemented yet; unmatched routes currently answer `404` with an empty body:

- Core/config: `GET/PUT /api/settings`, `GET /api/stats`, `GET /api/savings`,
  `GET /debug/memory`, `GET /api/dashboard/projects`,
  `POST /api/dashboard/refresh`.
- Project analysis/graph/quality: `GET /api/projects/symbols`,
  `GET /api/projects/symbol/edges`, `GET /api/projects/graph`,
  `GET /api/projects/graph/html`, `GET /api/projects/graph-stats`,
  `GET /api/projects/stats`, `GET/DELETE /api/projects/worktree`,
  `GET /api/projects/smells`, `GET /api/projects/security`,
  `GET /api/projects/coverage`, `GET /api/projects/files`,
  `GET /api/projects/subprojects`, `PATCH /api/projects/services`,
  `POST/DELETE /api/projects/subprojects`, `GET /api/projects/full-stats`.
- Journal/activity: `GET /api/projects/journal`,
  `GET /api/projects/journal/stats` (session journals / `activity.db`).
- Memory/decisions/corpora/sessions: `GET/POST /api/projects/decisions`,
  `PATCH /api/projects/decisions/:id`, `POST .../invalidate`,
  `POST .../review`, `GET .../timeline`, `GET .../stats`,
  `GET /api/projects/corpora`, `POST /api/projects/corpora/:name/query`,
  `DELETE /api/projects/corpora/:name`, `GET /api/projects/sessions`,
  `GET /api/projects/memory/status`, `POST /api/projects/memory/mine`.
- AI/ask/benchmark: `GET /api/ai/activity`, `GET /api/ask/provider`,
  `POST /api/ask`, `GET/POST /api/ask/sessions*` (`GET/POST` sessions,
  `GET/DELETE /:id`, `POST /:id/messages`, `POST /:id/slash`),
  `GET /api/benchmark-lab/arms|fixtures|runs|export`,
  `POST /api/benchmark-lab/run`.
- Project/config persistence: `.config.json` sections, `config.json` project
  entries, `auto_register.mode` gating (`never`/`ask` → `403`), topology and
  decisions DB cleanup/counts, status sentinels, activity DB journaling.
- Daemon lifecycle/supervision: `trace daemon start|stop|restart|status|logs|stats`
  (launchd plist / detached process / spawn locks), `daemon.log` rotation,
  post-update pending-reindex stamps, auto-update, idle unload/LRU sweep,
  eager-load cap, filesystem watcher incremental indexing, worktree branch
  index manager, `call_project_tool` relay, background memory scheduler.
- MCP surface details: presets/tool filtering, deferred `load_tools`, TOON
  output, wire shim (`$schema`/`execution`), resources/prompts registries,
  client profile retargeting, server-initiated notifications on `GET /mcp`.

## Contract tests

- Unit tests in-crate cover HTTP parsing/CORS/SSE chunking, registry
  persistence/extras/aliases, dangerous roots/markers, PID locks/holders/DB
  family, event throttle, resolution precedence, time/UUID and rate limiting.
- Integration (`trace-daemon/tests/daemon_integration.rs`): real TCP HTTP/SSE
  roundtrips on an ephemeral loopback port with isolated temp dirs — startup
  phases, project add/reindex/reindex-file/delete, 413/400/404/503 contracts,
  Streamable-HTTP sessions (SSE + JSON, notifications, GET stream, DELETE,
  stale sweep), project resolution/auto-register/hints, `/api/events` snapshot
  and live events, clients CRUD, lock busy 503, graceful shutdown releasing pid
  and holders.
- CLI e2e (`trace-cli/tests/serve_http.rs`): spawns the real `trace` binary —
  bind-host refusal, EADDRINUSE exit `2`, cwd auto-registration + MCP over
  HTTP + SIGTERM exit `0`, `$TRACE_MCP_DAEMON_PORT` and `serve --http` alias.
- Snapshot: `rust/fixtures/contracts/daemon_resolution_errors.json`.
- Fixtures: `rust/fixtures/daemon/{repo,second}/`.
