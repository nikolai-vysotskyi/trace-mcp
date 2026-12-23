---
layout: default
title: "Rust daemon REST/SSE contract — TS serve-http route surface and goldens"
description: "Behavioral contract for the trace serve-http REST/SSE API: every route, query/body, status, JSON shape, dispatch order, normalization rules and the differential harness gate."
noindex: true
---

# Rust daemon REST/SSE contract

Behavioral contract for the `trace serve-http` daemon. The TypeScript
implementation (`src/cli.ts`, `src/api/*.ts`, `src/daemon/rest/*.ts`,
`src/config.ts`) is the reference; the Rust `trace-daemon` crate must mirror
its wire shapes exactly. This document enumerates the full TS route surface,
the deterministic golden fixtures captured from it, and the differential
harness that gates the Rust implementation against those goldens.

Related documents: [`docs/rust-daemon.md`](rust-daemon.md) (Rust MVP contract
and the post-MVP parity checklist), `rust/conformance/README.md` (harness
usage), `scripts/capture-daemon-rest-contracts.ts` (golden capture).

## Golden fixtures

`rust/fixtures/contracts/daemon_rest/` holds the captured reference contract:

| File | Family | Requests | Routes covered |
|---|---|---:|---|
| `core.json` | core transport, `/mcp` router, project registry, clients, events, reindex | 20 | OPTIONS, health, projects, reindex, reindex-file, clients, events, `/mcp` |
| `config.json` | settings | 2 | `GET/PUT /api/settings` |
| `dashboard.json` | dashboard | 2 | `GET /api/dashboard/projects`, `POST /api/dashboard/refresh` |
| `stats.json` | daemon stats | 1 | `GET /api/stats` |
| `savings.json` | savings report | 1 | `GET /api/savings` |
| `debug.json` | debug memory | 1 | `GET /debug/memory` |
| `ai-activity.json` | AI activity | 1 | `GET /api/ai/activity` |
| `symbols.json` | symbols / edges | 3 | `GET /api/projects/symbols`, `/api/projects/symbol/edges` |
| `graph.json` | graph | 4 | `GET /api/projects/graph`, `/graph/html`, `/graph-stats` |
| `project-stats.json` | project stats | 2 | `GET /api/projects/stats`, `/api/projects/full-stats` |
| `quality.json` | quality overview | 1 | `GET /api/projects/quality` |
| `smells.json` | code smells | 1 | `GET /api/projects/smells` |
| `security.json` | security scan | 1 | `GET /api/projects/security` |
| `coverage.json` | coverage gaps | 1 | `GET /api/projects/coverage` |
| `files.json` | file listing | 1 | `GET /api/projects/files` |
| `worktree.json` | worktree state | 2 | `GET/DELETE /api/projects/worktree` |
| `journal.json` | activity journal | 2 | `GET /api/projects/journal`, `/journal/stats` |
| `subprojects-services.json` | subprojects / services | 5 | `GET/POST/DELETE /api/projects/subprojects`, `PATCH /api/projects/services` |
| `memory.json` | decisions, corpora, sessions, memory status | 16 | `/api/projects/decisions*`, `/corpora*`, `/sessions`, `/memory/status`, `/memory/mine` |
| `ask.json` | ask provider, chat sessions | 9 | `/api/ask/provider`, `/api/ask`, `/api/ask/sessions*` |
| `benchmark-lab.json` | benchmark lab | 5 | `/api/benchmark-lab/arms`, `/fixtures`, `/runs`, `/export`, `/run` |

`manifest.json` records `families`, the capture `sequence` (replay order),
`seed` (fixed timestamps, decision/corpus/chat/activity seed data, and
machine-independent seed SQL + corpus files), and the normalization rules.

**Totals:** 81 captured requests over **69 unique route patterns** (65 x
`200`, 3 x `201`, 2 x `202`, 1 x `204`, 5 x `400`, 5 x `404`). The capture is
byte-deterministic: running it twice yields identical files.

### Re-capturing

```bash
# from the repository root (needs a prior `pnpm build`)
pnpm exec tsx scripts/capture-daemon-rest-contracts.ts
pnpm exec biome format --write rust/fixtures/contracts/daemon_rest
# options: --out <dir> --cli <dist/cli.js> --keep
```

`--out` is guarded before the capture starts: the script only replaces the
`rust/fixtures/contracts/daemon_rest/` root itself or a directory inside it, a
directory strictly inside the OS temp dir (never the temp dir root), a path
that does not exist yet, or a previous capture directory carrying its
`manifest.json` sentinel (`schema` + `generator`). Any other existing
directory (e.g. a mistyped `--out .`, `--out ~` or `--out $TMPDIR`) is refused
without deleting anything.

The script boots `node dist/cli.js serve-http -p <free port> --host 127.0.0.1`
in an isolated temp `HOME` + `TRACE_MCP_DATA_DIR`, copies
`rust/fixtures/daemon/{repo,second}`, seeds decisions/corpora/activity/chat,
replays every canonical request in order, normalizes volatile values and
writes `manifest.json` + the family files. Machine-dependent values live in
the seed: `manifest.seed.databases` contains full SQL for `decisions.db`,
`activity.db` and `chat.db`; `manifest.seed.files` contains the `demo` and
`scratch` corpus manifests and pack bodies. Paths use `{{PROJECT_ROOT}}`,
`{{SECOND_PROJECT_ROOT}}`, `{{TRACE_MCP_HOME}}`, `{{CAPTURE_HOME}}`,
`{{TEMP_ROOT}}`; live-relative journal seed rows use
`{{NOW_MS_MINUS_<offset>}}` so the 24 h journal window stays fresh at replay
time.

### Differential harness gate

```bash
# from rust/ (or use --manifest-path rust/Cargo.toml from the repo root)
cargo run -p trace-conformance -- daemon-rest
# optional: --report <file.json>  --fail-on-gaps  --goldens <dir>
#           --rust-bin <trace>  --timeout-ms 15000  --startup-timeout-ms 90000
#           --keep-temp
```

The harness creates a fresh temp workspace, replays `seed.files` and
`seed.databases` via `rusqlite`, boots the Rust `trace serve-http` binary on a
free loopback port (cwd = the copied fixture repo), and replays the 81 captured
requests over raw HTTP/1.1 (`Connection: close`, chunked SSE). Each response is
normalized with the same rules as the capture and compared with the golden.
Exit code `0` = gate passed; `1` = gate failed; `2` = invocation/harness
error.

Per route outcome:

- **matched** — the Rust response equals the golden after normalization.
- **expected_missing** — the route is not implemented by the Rust daemon yet
  (`IMPLEMENTED_ROUTES` in `rust/conformance/src/daemon_diff.rs`) and the
  daemon returned its documented empty `404` fallthrough. Listed in the
  known-gaps report; not a failure. This includes TS routes whose own golden is
  a `404` (e.g. `GET /api/benchmark-lab/export`) or a validation `400`.
- **expected_gap** — the route is implemented but diverges only in explicitly
  documented post-MVP fields (`KNOWN_PARTIAL_GAPS`: `/api/events` snapshot
  progress shape, `DELETE /api/projects` topology/deleted-file counts, and
  `GET`/`DELETE /api/projects/subprojects` topology store initialization).
  Any diff outside those allowance paths fails the gate.
- **failed** — any other status/header/body mismatch on an implemented route,
  including an implemented route answering the empty `404` fallthrough.

`--fail-on-gaps` additionally fails the gate while any expected-missing or
expected-gap request remains. The full JSON report is written with
`--report`.

## Transport and dispatch order

- Listener: `127.0.0.1:3741` by default; `serve-http [-p <port>] [--host
  <host>] [--allow-remote] [--preset <name>]`. Data dir precedence in Rust:
  `TRACE_MCP_DATA_DIR` > `TRACE_MCP_HOME` > `TRACE_HOME`. The cwd is
  auto-registered as a project at boot.
- CORS headers are set on every response (except the pre-CORS shutdown
  branch):
  `Access-Control-Allow-Origin: *`,
  `Access-Control-Expose-Headers: X-Graph-Nodes, X-Graph-Edges, X-Graph-Communities`.
- `OPTIONS` (any path) short-circuits with
  `Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS`,
  `Access-Control-Allow-Headers: Content-Type`, `204 No Content`, empty body.
- Error bodies are JSON `{"error":"<message>"}` unless noted (`/mcp` uses
  JSON-RPC errors). Unknown routes return `404` with an **empty** body and no
  `Content-Type`.
- Rate limiter: per-remote-IP token bucket, 2000 requests / 60 s; loopback is
  exempt. Over limit → `429 {"error":"Too many requests"}` with
  `Retry-After: 60`.

TS `<src/cli.ts>` dispatch order (first match wins; order is observable for
overlapping paths e.g. `/api/projects` vs `/api/projects/decisions`):

1. Shutting down → `503 {"error":"Daemon is shutting down"}` (`Connection: close`, no CORS).
2. CORS headers; `OPTIONS` → `204`.
3. Rate limit → `429`.
4. Graph/smells router (`handleGraphSmellsRequest`): `GET /api/projects/graph`,
   `GET /api/projects/graph/html`, `GET /api/projects/smells` (returns `false`
   for other paths; handles ETag/`If-None-Match` → `304`, `X-Cache`,
   `Cache-Control: private, max-age=0, must-revalidate`, pagination).
5. `url.pathname === '/mcp'` — all methods (Streamable HTTP router).
6. `GET /health`.
7. `GET /api/projects/symbols`.
8. `GET /api/projects/symbol/edges`.
9. `GET /api/projects/graph`, `GET /api/projects/graph/html`,
   `GET /api/projects/graph-stats`.
10. `GET /api/projects/stats`.
11. `GET /api/projects/worktree`, `DELETE /api/projects/worktree`.
12. `GET /api/projects/smells`.
13. `GET /api/projects/security`.
14. `GET /api/projects/coverage`.
15. `GET /api/projects/files`.
16. `GET /api/projects/subprojects`, `PATCH /api/projects/services`,
    `POST /api/projects/subprojects`, `DELETE /api/projects/subprojects`.
17. `GET /api/projects`.
18. `POST /api/projects/reindex`.
19. `POST /api/projects/reindex-file`.
20. `GET /api/savings`.
21. Benchmark Lab: `GET /api/benchmark-lab/arms`, `GET /api/benchmark-lab/fixtures`,
    `POST /api/benchmark-lab/run`, `GET /api/benchmark-lab/runs`,
    `GET /api/benchmark-lab/export`.
22. `GET /api/stats`.
23. `POST /api/projects`, `DELETE /api/projects`.
24. `GET /api/clients`.
25. `GET /debug/memory`.
26. `POST /api/clients`, `PATCH /api/clients`, `DELETE /api/clients`.
27. `GET /api/settings`, `PUT /api/settings`.
28. `GET /api/ai/activity`.
29. `GET /api/ask/provider`.
30. `POST /api/ask`.
31. `GET /api/events` (SSE).
32. `GET /api/projects/journal`.
33. `handleJournalStatsRequest`: `GET /api/projects/journal/stats`.
34. `handleProjectStatsRequest`: `GET /api/projects/quality` (delegates to
    `handleProjectQualityRequest`), then `GET /api/projects/full-stats`.
35. `handleMemoryRequest`: `POST /api/projects/decisions`,
    `PATCH /api/projects/decisions/:id`,
    `POST /api/projects/decisions/:id/invalidate`,
    `POST /api/projects/decisions/:id/review`,
    `POST /api/projects/corpora/:name/query`,
    `DELETE /api/projects/corpora/:name`,
    `POST /api/projects/memory/mine`,
    `GET/POST /api/projects/decisions`, `GET /api/projects/decisions/timeline`,
    `GET /api/projects/decisions/stats`, `GET /api/projects/corpora`,
    `GET /api/projects/sessions`, `GET /api/projects/memory/status`.
36. `handleDashboardRequest`: `GET /api/dashboard/projects`,
    `POST /api/dashboard/refresh`.
37. `handleAskSessionsRequest`: `GET/POST /api/ask/sessions`,
    `GET/DELETE /api/ask/sessions/:id`, `POST /api/ask/sessions/:id/messages`,
    `POST /api/ask/sessions/:id/slash`.
38. Fallthrough: `404` empty body.

## Response header contract

The goldens record only observable contract headers; the harness compares
exactly these when the golden carries them:

- `access-control-allow-origin`, `access-control-expose-headers`,
  `access-control-allow-methods`, `access-control-allow-headers`
- `cache-control`, `retry-after`, `x-total-count`
- `content-type` (base type before `;`)

`x-cache` and `etag` are not in the golden header set; graph/smells responses
still emit them in TS. `cache-control` is captured on `/api/events`
(`no-cache`), graph/smells (`private, max-age=0, must-revalidate`) and
`/journal/stats`, `/full-stats`, `/quality` (`no-store`); `x-total-count` is
captured on `/api/projects/smells`.

## Route catalog

Shapes are shown after golden normalization (`<TIMESTAMP>`, `<UUID>`,
`<NUMBER>`, `<PROJECT_ROOT>`, `<SECOND_PROJECT_ROOT>`, `<TRACE_MCP_HOME>`).
The exact bytes (including every field, enum value and array item) are the
golden JSON in `rust/fixtures/contracts/daemon_rest/<family>.json`; each entry
id is listed so a route can be traced to its golden request/response.

### Core transport, registry, clients, events and `/mcp`

| Route | Canonical request | Status | Golden id(s) |
|---|---|---:|---|
| `OPTIONS *` | any path; `Origin`, `Access-Control-Request-Method` headers | 204 | `core.options.preflight` |
| `GET /health` | none | 200 | `core.health` |
| `GET /api/projects` | none | 200 | `core.projects.list.initial`, `.two`, `.after_remove` |
| `POST /api/projects` | JSON `{root}` | 201 | `core.projects.add.second` |
| `DELETE /api/projects` | `?project=<root>` | 200 | `core.projects.remove.second` |
| `POST /api/projects/reindex` | `?project=<root>` | 202 | `core.reindex.started` |
| `POST /api/projects/reindex-file` | `?project=<root>`; JSON `{project, path}` | 202 | `core.reindex_file.queued` |
| `GET /api/clients` | none | 200 | `core.clients.list.*` |
| `POST /api/clients` | JSON `{id, project, transport?, name?}` | 201 | `core.clients.create` |
| `PATCH /api/clients` | JSON `{id, name?}` | 200 | `core.clients.update` |
| `DELETE /api/clients` | `?id=<id>` | 200 | `core.clients.delete` |
| `GET /api/events` | SSE | 200 | `core.events.initial_snapshot` |
| `GET /mcp` | no session (probe) | 404 | `core.mcp.get.probe` |
| `POST /mcp` | `{}` (probe) | 404 | `core.mcp.post.probe` |
| `DELETE /mcp` | no session (probe) | 404 | `core.mcp.delete.probe` |

Shapes (applied by all captured requests, canonicalized by golden):

```jsonc
// GET /health
{"status":"ok","transport":"http","version":"3.48.1","uptime":"<NUMBER>","pid":"<NUMBER>",
 "projects":[{"root":"<PROJECT_ROOT>","status":"ready","resident":true}]}
// GET /api/projects
{"projects":[{"root":"<PROJECT_ROOT>","status":"ready","resident":true}]}
// POST /api/projects
{"status":"added","project":"<SECOND_PROJECT_ROOT>"}
// DELETE /api/projects
{"status":"removed","project":"<SECOND_PROJECT_ROOT>","deletedFiles":2,"keptFiles":0,"kept":[],
 "freedBytes":"<NUMBER>","topology":{"subprojects":1,"services":1},
 "decisions":{"decisions":0,"chunks":0,"clusters":0,"memos":0},"failures":[],"watcherUnsubscribed":true}
// POST /api/projects/reindex
{"status":"reindex_started","project":"<PROJECT_ROOT>"}
// POST /api/projects/reindex-file (no wait)
{"status":"queued","path":"src/app.ts"}
// GET /api/clients (empty / after create)
{"clients":[]}
{"clients":[{"id":"capture-client-1","name":"Capture Client","project":"<PROJECT_ROOT>",
             "transport":"http","connectedAt":"<TIMESTAMP>","lastSeen":"<TIMESTAMP>"}]}
// POST /api/clients, PATCH /api/clients, DELETE /api/clients
{"status":"registered"} / {"status":"updated"} / {"status":"removed"}
// GET /mcp, POST /mcp, DELETE /mcp without a session
{"jsonrpc":"2.0","error":{"code":-32000,"message":"Session expired, reinitialize required"},"id":null}
// GET /api/events — initial SSE snapshot event
{"type":"project_status","project":"<PROJECT_ROOT>","status":"ready",
 "progress":{"indexing":{"phase":"completed","processed":1,"total":1,"startedAt":"<TIMESTAMP>",
   "completedAt":"<TIMESTAMP>","scope":"full","percentage":100,"elapsedMs":"<NUMBER>"},
  "summarization":{"phase":"idle","processed":0,"total":0,"startedAt":0,"completedAt":0,
    "percentage":null,"elapsedMs":"<NUMBER>"},
  "embedding":{"phase":"idle","processed":0,"total":0,"startedAt":0,"completedAt":0,
    "percentage":null,"elapsedMs":"<NUMBER>"}}}
```

Additional statuses in TS (not triggered by the canonical capture):
`POST /api/projects` → `200 {status:"using_parent",project,requested}` for a
root below a registered project; `400` invalid/missing root or dangerous root;
`500` registry error. `DELETE /api/projects` → `400` missing `?project=`,
`503` busy project with `Retry-After: 5`. `POST /api/projects/reindex` →
`400` missing project, `404` resolution errors, `503` loading with
`Retry-After: 5`. `POST /api/projects/reindex-file` → `400` validation,
`404` unknown project, `503` not ready, `wait=1|true` returns `204` on
success. `/mcp` full Streamable-HTTP semantics (sessions, SSE stream, JSON-RPC
errors, project resolution) are covered by `docs/rust-daemon.md` and the MCP
golden replay, not by these probes.

### Config — `GET/PUT /api/settings`

| Route | Canonical request | Status | Shape / golden |
|---|---|---:|---|
| `GET /api/settings` | none | 200 | `config.settings.get` |
| `PUT /api/settings` | JSON `{}` (no-op write) | 200 | `config.settings.put.noop` |

```jsonc
// GET /api/settings
{"settings":{ /* full Config: ai, security, predictive, intent, runtime, topology,
   quality_gates, tools, ignore, auto_register, frameworks, logging, watch, projects */ },
 "path":"<TRACE_MCP_HOME>/.config.json","staleProjectPaths":[],
 "daemon":{"port":"<NUMBER>","host":"127.0.0.1","log_path":"<TRACE_MCP_HOME>/daemon.log",
           "uptime":"<NUMBER>","pid":"<NUMBER>"}}
// PUT /api/settings
{"status":"updated","settings":{ /* same Config shape */ }}
```

The golden captures the full default `settings` object (including
`projects` keyed by project root, which is normalized to `<PROJECT_ROOT>` /
`<SECOND_PROJECT_ROOT>`); `PUT` echoes the merged settings.

### Stats, savings, debug memory, AI activity

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/stats` | none (optional `?since=1h`) | 200 | `stats.reindex.summary` |
| `GET /api/savings` | none | 200 | `savings.report` |
| `GET /debug/memory` | none | 200 | `debug.memory` |
| `GET /api/ai/activity` | `?limit=50` | 200 | `ai-activity.recent` |

```jsonc
// GET /api/stats
{"total":0,"fast_skipped_recent":0,"fast_skipped_hash":0,"fast_skipped_churn":0,"indexed":0,
 "errors":0,"p50_ms":0,"p95_ms":0,"p95_queued_ms":0,
 "session_fallbacks":{"total":0,"byReason":{},"excludedFromTotal":{},"perMin":0,"windowMs":1}}
// GET /api/savings
{"calls":0,"unmeasured_calls":0,"baseline_tokens":0,"response_tokens":0,"tokens_saved":0,
 "reduction_pct":0,"usd_saved":0,"usd_saved_floor":0,"price_model":"claude-opus-5-5",
 "price_per_mtok_usd":4,"model_source":"reference","since":null,
 "methodology_url":"https://trace-mcp.com/perf/response-tokens/","redirect_active":false,
 "periods":[{"id":"7d","days":7,"enough_data":false,"tracked":false,"partial":false,
   "tracked_from":null,"calls":0,"baseline_tokens":0,"response_tokens":0,
   "tokens_saved":0,"reduction_pct":0,"usd_saved":0} /* 30d, 90d ... */],
 "daily":[],"daily_since":null,"as_of":"<TIMESTAMP>","min_measured_calls":25,
 "enough_data":false,"reason":"..."}
// GET /debug/memory
{"process":{"rss":"<NUMBER>","heapUsed":"<NUMBER>","heapTotal":"<NUMBER>","external":"<NUMBER>",
            "arrayBuffers":"<NUMBER>"},
 "heap":{"used":"<NUMBER>","total":"<NUMBER>","limit":"<NUMBER>","malloced":"<NUMBER>",
         "peakMalloced":"<NUMBER>","usedRatio":"<NUMBER>"},
 "uptime_seconds":"<NUMBER>",
 "caches":{"clients":0,"sseConnections":0,"rateBuckets":0,"lastProgressEmittedAt":0,
   "progressUnsubscribers":0,"projectSessions":0,"sessionTransports":0,"sessionHandles":0,
   "sessionClients":0,"sessionLastSeen":0,"registered_projects":1,"recent_reindex_total_entries":0,
   "recent_reindex_projects":0,"project_stats_cache_entries":0,"tree_cache_entries":"<NUMBER>",
   "tree_cache_approx_bytes":"<NUMBER>","descendant_wake_entries":0,"stall_warned_roots":0,
   "resource_pool_entries":0,"session_journal_total_entries":0,"session_journal_compact_bytes":0},
 "sessions_top":[],"loaded_projects":[{"root":"<PROJECT_ROOT>","status":"ready"}]}
// GET /api/ai/activity?limit=50
{"entries":[],"stats":{"total_requests":0,"total_errors":0,"total_duration_ms":0,"by_type":{}}}
```

### Dashboard

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/dashboard/projects` | none | 200 | `dashboard.projects.read` |
| `POST /api/dashboard/refresh` | none | 200 | `dashboard.refresh` |

```jsonc
// GET /api/dashboard/projects
{"projects":[{"root":"<PROJECT_ROOT>","name":"repo","lastIndexed":"<TIMESTAMP>",
              "totalFiles":1,"totalSymbols":4,"totalEdges":4,"deadExports":3,
              "untestedSymbols":3,"securityFindings":0,"status":"ok"}],
 "computing":false,"computedAt":"<TIMESTAMP>"}
// POST /api/dashboard/refresh
{"ok":true}
```

### Symbols and graph

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/symbols` | `?project=<root>&limit=200` (default), `?project=<root>&q=greet&limit=50` (search) | 200 | `symbols.list.default`, `symbols.list.search` |
| `GET /api/projects/symbol/edges` | `?project=<root>&id=<symbolId>` | 200 | `symbols.edges.first` |
| `GET /api/projects/graph` | `?project=<root>&scope=src&depth=2&granularity=file&layout=force&hideIsolated=false`; also `scope=project` (merged) | 200 | `graph.default`, `graph.project_merged` |
| `GET /api/projects/graph/html` | `?project=<root>&scope=src&hideIsolated=false&theme=dark` | 200 `text/html` | `graph.html.dark` |
| `GET /api/projects/graph-stats` | `?project=<root>` | 200 | `graph.stats` |

```jsonc
// GET /api/projects/symbols
{"symbols":[{"id":1,"name":"Greeter","fqn":null,"kind":"class","file_path":"src/app.ts",
             "line_start":1,"line_end":5} /* ... */],"count":4}
// GET /api/projects/symbol/edges
{"symbol":{"id":1,"fqn":null,"kind":"class","file_path":"src/app.ts","line_start":1,"line_end":5},
 "nodeId":2,"outgoing":[],
 "incoming":[{"type":"calls","metadata":"{\"callee\":\"Greeter\",\"line\":12,\"new\":true}",
              "id":4,"fqn":null,"kind":"function","file_path":"src/app.ts"} /* ... */]}
// GET /api/projects/graph
{"nodes":[{"id":"src/app.ts","label":"app.ts","type":"file","language":"typescript",
           "framework_role":null,"community":0,"importance":0}],
 "edges":[],
 "communities":[{"id":0,"label":"root","color":"#4e79a7"}]}
// GET /api/projects/graph-stats
{"totalSymbols":4,"totalEdges":4,"isolatedCount":0,
 "kindBreakdown":[{"kind":"function","count":2} /* ... */],
 "edgeBreakdown":[{"type":"calls","count":3} /* ... */]}
// GET /api/projects/graph/html — 200 text/html, self-contained D3 page (golden text)
```

`hideIsolated` defaults to `true` in TS (`hideIsolated=false` is passed by the
capture because the single fixture file only has intra-file symbol edges).
Graph/smells routes also send `ETag` and answer `If-None-Match` with `304`;
`/api/projects/graph` accepts additive `offset`/`limit` page params and
`/api/projects/smells` accepts `offset`/`limit` pagination. Invalid graph
params answer `400 text/plain`.

### Project stats and quality

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/stats` | `?project=<root>` | 200 | `project-stats.summary` |
| `GET /api/projects/full-stats` | `?project=<root>` | 200 | `project-stats.full` |
| `GET /api/projects/quality` | `?project=<root>` | 200 | `quality.overview` |

```jsonc
// GET /api/projects/stats
{"files":1,"symbols":4,"edges":4,"lastIndexed":"<TIMESTAMP>"}
// GET /api/projects/full-stats
{"project":"<PROJECT_ROOT>","generated_at":"<TIMESTAMP>",
 "index":{"files":1,"symbols":4,"edges":4,"resolution_tiers":{"ast_resolved":4},
          "last_indexed":"<TIMESTAMP>","dependency_coverage_pct":100},
 "tools":{"window_ms":86400000,"total_calls":3,
          "per_tool":[{"tool":"search","count":2,"median_ms":9,"p95_ms":9} /* ... */]},
 "decisions":{"total":2,"by_type":{"architecture_decision":1,"convention":1},
              "confidence_histogram":{"75-100":2},"top_linked":[]},
 "performance":{"embedding_cache_hit_rate":null,"search_latency_p50_ms":9,
                "search_latency_p95_ms":9,"indexer_throughput_files_per_sec":"<NUMBER>",
                "notes":["..."]},
 "subprojects":{"count":1,"items":[{"name":"repo","repoRoot":"<PROJECT_ROOT>",
                "serviceCount":0,"endpointCount":0,"link_health":"ok"}]},
 "quality":{"dead_exports":0,"untested_symbols":4,
            "complexity_hotspots":[{"name":"Greeter","file":"src/app.ts","line":1,"cyclomatic":1} /* ... */]},
 "content":{"languages":[{"language":"typescript","files":1}],
            "largest_files":[{"path":"src/app.ts","symbols":4}],
            "frameworks":[{"framework":"none","files":1}]}}
// GET /api/projects/quality
{"project":"<PROJECT_ROOT>","generated_at":"<TIMESTAMP>","window_ms":86400000,
 "window_end":"<TIMESTAMP>","recording_since":"<TIMESTAMP>",
 "activity":{"total_calls":3,"task_runs":0,"context_runs":0,"error_calls":0,
             "error_rate":0,"context_share_pct":0},
 "recent_runs":[],
 "routing":[{"tool":"search","family":"retrieval","calls":2,"share_pct":66.7,
             "avg_latency_ms":9,"error_count":0} /* ... */],
 "families":[{"family":"task","calls":0,"share_pct":0} /* ... */],
 "savings":{"available":true,"enough_data":false,"calls":0,"tokens_saved":0,"reduction_pct":0,
            "usd_saved":0,"price_model":"claude-opus-5-5","price_per_mtok_usd":4,
            "model_source":"reference","redirect_active":false,"min_measured_calls":25,"since":null},
 "evidence":{"evidence_runs":0,"evidence_rate":null,"zero_result_runs":0,"error_runs":0,
             "avg_sources_per_run":null,"avg_result_tokens":null,"context_success_rate":null},
 "quality":{"files":1,"symbols":4,"edges":4,"last_indexed":"<TIMESTAMP>","edge_confidence":0.95,
            "resolution_tiers":[{"tier":"ast_resolved","edges":4,"share_pct":100}],
            "complexity_hotspots":0,"truncated":null},
 "freshness":{"last_indexed":"<TIMESTAMP>","age_ms":"<NUMBER>","stale_after_ms":86400000,
              "index_age_stale":false,"index_head_sha":null,"current_head_sha":null,
              "repo_is_stale":null},
 "alerts":[{"code":"no_context_runs","severity":"info","value":3} /* ... */]}
```

`GET /api/projects/full-stats` and `/api/projects/quality` answer
`400 {"error":"project query param is required"}` when `?project=` is absent;
`/quality` also accepts `window` and answers `400` for invalid windows (non-GET
→ `405`).

### Smells, security, coverage, files

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/smells` | `?project=<root>&limit=50` | 200 | `smells.list` |
| `GET /api/projects/security` | `?project=<root>&limit=20` | 200 | `security.scan` |
| `GET /api/projects/coverage` | `?project=<root>&limit=50` | 200 | `coverage.gaps` |
| `GET /api/projects/files` | `?project=<root>&sort=symbols&limit=30` | 200 | `files.list.by_symbols` |

```jsonc
// GET /api/projects/smells
{"files_scanned":1,"findings":[],
 "summary":{"todo_comment":0,"empty_function":0,"hardcoded_value":0,"debug_artifact":0},
 "total":0}
// GET /api/projects/security
{"files_scanned":1,"findings":[],
 "summary":{"critical":0,"high":0,"medium":0,"low":0},"suppressed_low_confidence":0}
// GET /api/projects/coverage
{"coverage":{"total_significant":0,"covered":0,"coverage_pct":100},"gaps":[],"unknown":[]}
// GET /api/projects/files
{"files":[{"path":"src/app.ts","symbols":4,"edges":0}],"sort":"symbols"}
```

`/smells` supports additive `offset`/`limit` pagination (`total` and `summary`
describe the full scan; `offset`/`has_more` appear only when `offset > 0`).
`/files` accepts `sort=symbols` (default), `sort=isolated`, `sort=edges` or
`sort=recent`, plus `limit` (default 30, max 100) and `scope` filter. Missing
`?project=` answers `400 {"error":"Missing ?project= query param"}`.

### Worktree

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/worktree` | `?project=<root>` | 200 | `worktree.delta.main_checkout` |
| `DELETE /api/projects/worktree` | `?project=<root>` | 200 | `worktree.drop.main_checkout` |

```jsonc
// GET /api/projects/worktree (main checkout — not a linked worktree)
{"is_linked_worktree":false}
// DELETE /api/projects/worktree
{"dropped":0}
```

For linked worktrees `GET` reports the delta fields (`base_branch`,
`branch`, `files`, ...) per TS; `?worktree=<path>` is stored verbatim.

### Journal

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/journal` | `?project=<root>&limit=200` | 200 | `journal.snapshot.recent` |
| `GET /api/projects/journal/stats` | `?project=<root>&window=600000&before=<anchorMs>` | 200 | `journal.stats.fixed_window` |

```jsonc
// GET /api/projects/journal — JSON array of live journal entries (newest first)
[{"type":"journal_entry","project":"<PROJECT_ROOT>","ts":"<TIMESTAMP>",
  "tool":"find_usages","params_summary":"query=greet file=src/app.ts#recent-2",
  "result_count":2,"result_tokens":80,"latency_ms":10,"is_error":false,
  "session_id":"seeded-recent-session"}]
// GET /api/projects/journal/stats
{"window_ms":600000,"window_end":"<TIMESTAMP>","total_calls":7,"error_rate":0.1429,
 "hot_tools":[{"tool":"search","count":3,"avg_latency_ms":16,"error_count":0} /* ... */],
 "hot_files":[{"file":"src/app.ts","count":2} /* ... */],
 "latency_buckets":[{"bucket_ms":0,"count":3} /* ... */],
 "error_groups":[{"tool":"find_usages","sample_summary":"symbol=formatGreeting","count":1}],
 "by_minute":[{"ts":"<TIMESTAMP>","count":0,"error_count":0} /* ... */],
 "recording_since":"<TIMESTAMP>"}
```

`/api/projects/journal` reads the live 24 h activity journal; `/journal/stats`
accepts `window` (positive integer ms, default in TS) and optional `before`
epoch-ms anchor. Missing/invalid `project`/`window` → `400 {"error":...}`.

### Subprojects and services

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/subprojects` | `?project=<root>` | 200 | `subprojects.list.initial`, `subprojects.list.after_store_init` |
| `POST /api/projects/subprojects` | JSON `{}` (validation probe) | 400 | `subprojects.add.validation` |
| `DELETE /api/projects/subprojects` | `?name=missing-subproject` | 404 | `subprojects.remove.missing` |
| `PATCH /api/projects/services` | JSON `{serviceId, projectGroup}` | 200 | `services.update.group` |

```jsonc
// GET /api/projects/subprojects
{"repos":[{"name":"repo","repoRoot":"<PROJECT_ROOT>","services":1,"endpoints":0,
           "clientCalls":0,"lastSynced":"<TIMESTAMP>"}],
 "services":[{"id":1,"name":"repo","repoRoot":"<PROJECT_ROOT>","serviceType":"monolith",
              "projectGroup":null,"endpointCount":0}]}
// POST /api/projects/subprojects — validation error
{"error":"repoPath and project are required"}
// DELETE /api/projects/subprojects?name=missing-subproject
{"error":"Subproject 'missing-subproject' not found"}
// PATCH /api/projects/services
{"ok":true}
```

`PATCH /api/projects/services` persists `projectGroup` on the service (the
second `GET /api/projects/subprojects` golden shows `"projectGroup":"core"`).
Valid `POST /api/projects/subprojects` takes `{repoPath, project, name?}`;
`DELETE` takes `?name=<name>`.

### Memory — decisions, corpora, sessions, status

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/projects/decisions` | `?project=<root>&limit=50` (list), `?project=<root>&q=SQLite&limit=50` (FTS), `?project=<root>&limit=50&include_pending=1&branch=all` (after writes) | 200 | `memory.decisions.list`, `.search`, `.list.after_writes` |
| `GET /api/projects/decisions/timeline` | `?project=<root>` | 200 | `memory.decisions.timeline` |
| `GET /api/projects/decisions/stats` | `?project=<root>` | 200 | `memory.decisions.stats` |
| `POST /api/projects/decisions` | JSON `{project_root,title,content,type,tags?,source?,git_branch?,...}` | 201 | `memory.decisions.create` |
| `PATCH /api/projects/decisions/:id` | JSON `{title?, confidence?, ...}` | 200 | `memory.decisions.update` |
| `POST /api/projects/decisions/:id/review` | JSON `{status}` | 200 | `memory.decisions.review` |
| `POST /api/projects/decisions/:id/invalidate` | JSON `{valid_until:<epoch ms>}` | 200 | `memory.decisions.invalidate` |
| `GET /api/projects/corpora` | `?project=<root>` | 200 | `memory.corpora.list`, `.list.after_delete` |
| `POST /api/projects/corpora/:name/query` | JSON `{project_root, query, max_tokens}` | 200 | `memory.corpora.query` |
| `DELETE /api/projects/corpora/:name` | `?project_root=<root>` | 200 | `memory.corpora.delete` |
| `GET /api/projects/sessions` | `?project=<root>` | 200 | `memory.sessions.list` |
| `GET /api/projects/memory/status` | `?project=<root>` | 200 | `memory.status` |
| `POST /api/projects/memory/mine` | JSON `{project_root}` | 200 | `memory.mine` |

```jsonc
// GET /api/projects/decisions
{"decisions":[{"id":1,"title":"Use SQLite WAL for daemon state","content":"...",
  "type":"architecture_decision","project_root":"<PROJECT_ROOT>","service_name":null,
  "symbol_id":null,"file_path":"src/app.ts","tags":"[\"storage\",\"sqlite\"]",
  "valid_from":"<TIMESTAMP>","valid_until":null,"session_id":null,"source":"manual",
  "confidence":1,"git_branch":null,"review_status":null,"created_at":"<TIMESTAMP>",
  "hit_count":0,"last_hit_at":null,"updated_at":"<TIMESTAMP>"}],"total":1,"limit":50,"offset":0}
// GET /api/projects/decisions/timeline
{"entries":[{"id":1,"title":"Use SQLite WAL for daemon state","type":"architecture_decision",
             "valid_from":"<TIMESTAMP>","valid_until":null,"is_active":1} /* ... */]}
// GET /api/projects/decisions/stats
{"total":2,"active":2,"by_type":{"architecture_decision":1,"convention":1},
 "by_source":{"manual":2},"pending_reviews":1}
// POST /api/projects/decisions -> {"id":3}
// PATCH /api/projects/decisions/1 -> {"ok":true}
// POST /api/projects/decisions/1/review -> {"ok":true,"id":1,"review_status":"approved"}
// POST /api/projects/decisions/2/invalidate -> {"ok":true}
// GET /api/projects/corpora
{"corpora":[{"name":"demo","scope":"project","tokenBudget":2000,"createdAt":"<TIMESTAMP>",
  "updatedAt":"<TIMESTAMP>","description":"Greeter fixture corpus","symbolCount":4,
  "fileCount":1,"estimatedTokens":43,"sizeKB":0.2} /* ... */]}
// POST /api/projects/corpora/demo/query
{"excerpt":"...","tokens_used":42,"corpus_name":"demo"}
// DELETE /api/projects/corpora/scratch -> {"ok":true}
// GET /api/projects/sessions -> {"sessions":[]} (mined sessions; golden)
// GET /api/projects/memory/status -> {"backgroundEnabled":false}
// POST /api/projects/memory/mine -> {"scanned":0,"mined":0,"added":0,"durationMs":"<NUMBER>"}
```

Note: `GET /api/projects/sessions` is the mined-session list from
`decisions.db` (empty in the fixture seed); chat sessions live under
`/api/ask/sessions`.

### Ask — provider, streaming ask, chat sessions

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/ask/provider` | `?project=<root>` | 200 | `ask.provider.resolve` |
| `POST /api/ask` | `?project=<root>`; JSON `{}` (validation probe) | 400 | `ask.ask.validation_no_messages` |
| `GET /api/ask/sessions` | `?project=<root>` | 200 | `ask.sessions.list.initial`, `ask.sessions.list.after_create_delete` |
| `POST /api/ask/sessions` | JSON `{project_root, title}` | 200 | `ask.sessions.create` |
| `GET /api/ask/sessions/:id` | seeded session id | 200 | `ask.sessions.get.seeded` |
| `POST /api/ask/sessions/:id/messages` | JSON `{}` (validation probe) | 400 | `ask.sessions.message.validation` |
| `POST /api/ask/sessions/:id/slash` | JSON `{command:"bogus"}` (validation probe) | 400 | `ask.sessions.slash.validation` |
| `DELETE /api/ask/sessions/:id` | seeded session id | 200 | `ask.sessions.delete.seeded` |

```jsonc
// GET /api/ask/provider — no AI provider configured; full message in the golden
{"error":"No LLM provider found. Set one of these environment variables:\n  GROQ_API_KEY ..."}
// POST /api/ask — validation error
{"error":"messages array is required"}
// POST /api/ask/sessions/:id/messages — validation error
{"error":"content is required"}
// POST /api/ask/sessions/:id/slash — validation error
{"error":"command must be one of: find, impact, scan"}
// GET /api/ask/sessions
{"sessions":[{"id":"<UUID>","project_root":"<PROJECT_ROOT>","title":"Seeded chat session",
              "created_at":"<TIMESTAMP>","last_msg_at":"<TIMESTAMP>","msg_count":2}]}
// POST /api/ask/sessions -> {"id":"<UUID>"}
// GET /api/ask/sessions/:id
{"id":"<UUID>","title":"Seeded chat session","project_root":"<PROJECT_ROOT>",
 "messages":[{"id":"<UUID>","role":"user","content":"Where is the greeting formatted?",
              "created_at":"<TIMESTAMP>","context_envelope":null} /* ... */]}
// DELETE /api/ask/sessions/:id -> {"ok":true}
```

Valid `POST /api/ask` and `POST .../messages` stream SSE from a live LLM
provider, so the goldens pin their validation contracts only. Valid slash
commands are `find`, `impact`, `scan`.

### Benchmark Lab

| Route | Canonical request | Status | Golden |
|---|---|---:|---|
| `GET /api/benchmark-lab/arms` | none | 200 | `benchmark.arms` |
| `GET /api/benchmark-lab/fixtures` | none | 200 | `benchmark.fixtures` |
| `GET /api/benchmark-lab/runs` | none | 200 | `benchmark.runs.list` |
| `GET /api/benchmark-lab/export` | `?id=missing-run` | 404 | `benchmark.export.missing` |
| `POST /api/benchmark-lab/run` | JSON `{arms:["bogus-arm"]}` (validation probe) | 400 | `benchmark.run.unknown_arm` |

```jsonc
// GET /api/benchmark-lab/arms
{"arms":[{"id":"file-reading","label":"File reading — no trace-mcp (baseline)",
          "description":"...","tools":[]} /* ... */]}
// GET /api/benchmark-lab/fixtures
{"fixtures":[{"id":"01-search-indexer-entry-point","kind":"symbol","query":"IndexingPipeline","k":5} /* ... */]}
// GET /api/benchmark-lab/runs
{"runs":[]}
// GET /api/benchmark-lab/export?id=missing-run
{"error":"No Benchmark Lab run: missing-run"}
// POST /api/benchmark-lab/run (unknown arm)
{"error":"Unknown arm. See GET /api/benchmark-lab/arms."}
```

## Normalization rules

Applied recursively to every response before writing the goldens and mirrored
by the harness (`DaemonNormalizer` in `rust/conformance/src/daemon_diff.rs`):

1. Absolute temp paths are replaced with tokens (`<PROJECT_ROOT>`,
   `<SECOND_PROJECT_ROOT>`, `<TRACE_MCP_HOME>`, `<CAPTURE_HOME>`,
   `<TEMP_ROOT>`), raw and URI-encoded, longest prefix first; object keys are
   normalized too (`settings.projects`).
2. ISO-8601 timestamp strings become `<TIMESTAMP>`; UUIDs become `<UUID>`.
3. Values under timestamp keys (`connectedAt`, `lastSeen`, `createdAt`,
   `updatedAt`, `created_at`, `updated_at`, `mined_at`, `valid_from`,
   `valid_until`, `indexed_at`, `lastIndexed`, `last_indexed`, `mtime`,
   `mtimeMs`, `session_mtime_ms`, `recording_since`, `computedAt`,
   `computed_at`, `generated_at`, `generatedAt`, `ts`, `timestamp`,
   `startedAt`, `started_at`, `completedAt`, `completed_at`, `finishedAt`,
   `finished_at`, `window_end`, `lastSynced`, `last_synced`,
   `lastProgressEmittedAt`, `lastProgressEmitted`, `firstSeen`, `first_seen`,
   `last_msg_at`, `lastActivityAt`, `last_activity_at`, `as_of`, `asOf`)
   become `<TIMESTAMP>`. `0`, `"0"` and `null` stay verbatim (idle-progress
   sentinels).
4. Values under volatile numeric keys (`pid`, `uptime`, `uptime_seconds`,
   `duration_ms`, `durationMs`, `elapsed_ms`, `elapsedMs`, `freedBytes`,
   `freed_bytes`, `rss`/heap/external/arrayBuffers metrics, `port`, `age_ms`,
   `ageMs`, `indexer_throughput_files_per_sec`, `tree_cache_entries`,
   `tree_cache_approx_bytes`, `db*`/`file*`/`total*`/`size*` bytes, `cpu_ms`)
   become `<NUMBER>`.
5. Every numeric value directly under the `heap` object (V8 heap statistics in
   `/debug/memory`) becomes `<NUMBER>`.
6. Non-integer floats are quantized to 4 decimal places; integers, booleans and
   `null` pass through.

The exact key lists and rule strings are recorded in `manifest.json`
(`normalization.timestampKeys`, `normalization.volatileNumberKeys`,
`normalization.rules`).

## Current Rust parity (reference slice 3.48.1)

`cargo run -p trace-conformance -- daemon-rest` reports: **PASS — 81
requests: 23 matched, 53 expected-missing, 5 expected-gap, 0 failed.**

- **Matched (18 route patterns, 23 requests):** `OPTIONS *`, `GET /health`,
  `GET /debug/memory`, `GET/POST /api/projects`, `DELETE /api/projects`
  (partial fields only), `POST /api/projects/reindex`,
  `POST /api/projects/reindex-file`, `GET/POST/PATCH/DELETE /api/clients`,
  `GET /api/events` (partial fields only), `GET/POST/DELETE /mcp` probe
  payloads, `GET /api/projects/journal`, `GET /api/projects/journal/stats`,
  `POST /api/projects/subprojects` (validation probe),
  `PATCH /api/projects/services`.
- **Known partial gaps (4 route patterns, 5 requests):**
  - `GET /api/events` — Rust MVP emits `progress:{phase,processed,total}` while
    the TS contract emits `progress:{indexing,summarization,embedding}`
    snapshots. Allowed diff path: `/0/progress`.
  - `DELETE /api/projects` — Rust MVP reports `deletedFiles:1` and zero
    topology/decision-store counts (post-MVP stores; see
    `docs/rust-daemon.md`); TS reports `deletedFiles:2` and
    `topology:{subprojects:1,services:1}`. Allowed diff paths:
    `/deletedFiles`, `/topology`, `/decisions`.
  - `GET /api/projects/subprojects` (two requests) — Rust reads `topology.db`
    but does not run the TS store initialization on project add/index
    (per-project subproject row + monolith service detection), so a fresh store
    lists no `repos`/`services` until a write creates them. Allowed diff paths:
    `/repos`, `/services`.
  - `DELETE /api/projects/subprojects` — with no topology store yet, Rust
    answers `404 {"error":"No subproject data"}` where TS answers
    `"Subproject '<name>' not found"`. Allowed diff path: `/error`.
- **Expected-missing (50 route patterns, 53 requests):** every remaining route
  in the catalog above (config, dashboard, stats/savings/ai-activity,
  symbols/graph/quality/smells/security/coverage/files, worktree, memory, ask,
  benchmark-lab). They answer the documented empty `404` fallthrough.

The harness closes the `/api/events` SSE stream after the expected snapshot
events and waits (bounded) for the daemon to end the response, mirroring the
TS capture's `AbortController` teardown; that keeps the later `/debug/memory`
`caches.sseConnections` at 0.

The post-MVP parity checklist lives in
[`docs/rust-daemon.md`](rust-daemon.md); the gate fails on any divergence of
an implemented route and `--fail-on-gaps` turns the remaining gaps into a
failing gate.
