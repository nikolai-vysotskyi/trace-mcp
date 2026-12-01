---
layout: default
title: Daemon idle memory attribution
permalink: /perf/daemon-idle-memory/
description: Internal working document. Where the trace-mcp daemon's resident memory goes while idle.
noindex: true
---

# Daemon idle memory attribution

Measured 2026-09-04 on darwin 25.5.0 / arm64, daemon v3.16.0 (`serve-http`, 8 projects
registered). TRA-811. Everything below is a reading, not an estimate — the commands are
in each section so the next run can repeat them instead of re-deriving.

> **Correction, 2026-09-07 (TRA-1125): the 949 MB below is not an idle measurement.**
> The `projects_indexing == 0` filter it relies on could never see incremental reindex
> work, so "idle" samples include the daemon at 99% CPU. The honest single-project idle
> figure is **301 MB**. See the 2026-09-07 section at the end before quoting anything here.

## The starting number

`Daemon vitals` in `~/.trace/daemon.log` reported, over 2 178 idle samples
(`projects_indexing == 0`): median `rss_mb` 949, median `heap_used_mb` 186. So ~760 MB of
the resident set is outside the V8 heap that `process.memoryUsage()` reports.

That gap is not mysterious once you know that **`heapUsed` is main-thread only**. Worker
threads have their own isolates and their own WASM memories; all of it lands in the
process RSS and none of it in `heap_used_mb`.

## Attribution

`vmmap -summary <pid>` on a live daemon, plus `vmmap <pid>` for the region detail:

| Region | Resident | What it is |
|---|---|---|
| `Memory Tag 255` | **642 MB** across 2 341 regions | V8 heap pages + WASM memories, main thread **and** all worker threads |
| `mapped file` | 196 MB across 8 `.db` files | SQLite `mmap_size`, 64 MB cap per connection |
| `MALLOC_SMALL` | 163 MB | native allocations (better-sqlite3, tree-sitter, node itself) |
| `__TEXT` / `__LINKEDIT` / `__OBJC_RO` | ~275 MB | shared, file-backed, mostly system libraries |

Named suspects from the issue, resolved:

1. **Extract worker pool — confirmed, and the largest reclaimable piece.**
   `scripts/perf/extract-worker-rss.mjs` spawns N workers against the built
   `dist/extract-worker.js` and reports RSS at four points. With N=8 and one TypeScript
   file parsed per worker:

   | Point | RSS |
   |---|---|
   | baseline | 41 MB |
   | after spawning 8 workers | 330 MB (+36 MB/worker) |
   | after 1 extract per worker | 461 MB (+52 MB/worker) |
   | after `terminate()` | 128 MB |

   So the pool costs ~420 MB resident at size 8, and ~333 MB of that comes straight back
   on terminate. Before TRA-811 the daemon pool was created with `keepAlive: true` and no
   idle timeout, so it paid that for the whole daemon lifetime whether or not anything was
   being indexed.

2. **SQLite page cache — real but second, and mostly clean pages.** The 196 MB above is
   `mmap_size` (64 MB per connection, `src/db/schema.ts`), not `cache_size` (16 MB per
   connection). It grows toward 512 MB as the eight DBs get touched. These are clean,
   file-backed pages the kernel can evict under pressure, so they inflate RSS at a lower
   real cost than the worker heaps. Left alone deliberately: lowering `index_mmap_mb`
   trades query latency for a number that is already evictable.

3. **ONNX runtime — not a suspect at all.** No `onnxruntime` image is mapped into the
   daemon process (`vmmap <pid> | grep -i onnx` returns nothing). Local embeddings load
   lazily and were never resident in any sample. Zero bytes.

## What changed

`KEEPALIVE_IDLE_TERMINATE_MS` (`src/indexer/extract-pool.ts`): daemon pools now release
their workers after 5 minutes with nothing in flight, instead of never. Warm-pool
behaviour across a burst of edits is unchanged — the window is far longer than any edit
burst — and the next `extract()` re-spawns lazily at the usual ~150-300 ms × N.

Expected steady-state effect on an idle daemon with 8 workers: about **-420 MB** resident,
taking the idle median from ~950 MB toward ~530 MB. Not yet confirmed in the field; the
daemon on the measuring machine restarts every ~3 min (TRA-809), so it never sits idle
long enough to cross the 5-minute window there.

**TRA-971 follow-up:** 5 minutes was still long enough that a daemon idle for under an
hour of a workday kept the pool warm the whole time. `KEEPALIVE_IDLE_TERMINATE_MS` is now
45 seconds — comfortably inside the 60s idle bar from the acceptance criteria — with a
per-instance `keepAliveIdleMs` override on `ExtractPoolOptions` so tests don't have to
wait out the real default.

---

## 2026-09-07 — the field confirmation, and why it took three weeks (TRA-1125)

Two results, and the second one invalidates how we had been reading the first.

### The prediction held. Idle RSS settles at 301 MB.

Measured on darwin 25.5.0 / arm64, daemon v3.22.0, built from `c148138e`, isolated
`TRACE_MCP_DATA_DIR` on port 3799 so nothing else on the machine could touch it. One
project (this repo, 2 240 files indexed in 3.8 s), then left alone:

| Since index finished | RSS | CPU |
|---|---|---|
| 0 s | 624 MB | — |
| 15 s | 410 MB | 0.0% |
| **45 s** | **301 MB** | 0.0% |
| 45 s → 255 s | 301 MB, flat | 0.0% |

The step at 45 s is `KEEPALIVE_IDLE_TERMINATE_MS` releasing the extract pool, exactly as
TRA-971 intended. It is flat afterwards to the sample resolution, at 0.0% CPU. The
`-420 MB` this document predicted in 2026-09-04 and could not confirm is real: **624 → 301
MB, -323 MB, and the remainder never accumulates.**

Repeating with four projects registered (four full trace-mcp checkouts):

| | RSS |
|---|---|
| peak during the concurrent index | 1 222 MB |
| settled, flat | 478 MB |

So, from two points: **base ≈ 242 MB + ≈ 59 MB per loaded project**, and a transient peak
during concurrent indexing of ~2.6× the settled floor.

### The ceiling

A flat number is the wrong shape — this daemon is asked to hold 1 project on one machine
and 23 on another. The ceiling scales with what it was asked to hold:

> **`idle_rss_mb ≤ 250 + 75 × projects_loaded`**, measured ≥ 45 s after the last indexing
> work finishes, with CPU at 0.0%.

Measured today: 301 MB against a 325 MB ceiling at N=1; 478 MB against 550 MB at N=4.
Both inside, with ~10% of headroom. The 75 MB slope is the measured 59 MB plus room for
repositories larger than this one — this corpus is 2 240 files, and field repositories run
several times bigger, so the slope is a floor and must be re-measured on a large repo
before it is quoted as a general law.

This replaces the flat `tree_rss_idle_mb > 500` trigger in the autopilot brief, which
cannot be right: at four ordinary projects a correctly-behaving daemon exceeds it.

### The number that was wrong for three weeks: 949 MB was never an idle measurement

The 949 MB median at the top of this document, and every figure since derived by filtering
`Daemon vitals` on `projects_indexing == 0`, is a mix of idle and busy samples.

`projects_indexing` was computed only from `ManagedProject.status`, which
`project-manager.ts` sets on the **initial load** path.
`reindex-file-handler.ts` — every incremental reindex, which is what a daemon on an active
machine spends its day doing — *requires* status `ready` to proceed (it returns 503
otherwise) and never changes it. By construction, incremental reindex work could not
appear in the counter.

Observed directly on 2026-09-07: daemon pid 2113 logged **264 vitals samples, 264 of them
reporting `projects_indexing: 0`**, over a 4.5 h window that includes the moment
`/health` timed out with no response at all after 5 s while the process burned 99.3% CPU
and held 1 454 MB. `sample(1)` on it put 4 652 of 7 519 main-thread samples — **62% of the
wall clock — inside synchronous `better-sqlite3` `sqlite3_step`** (`JS_run` 3 565,
`JS_all` 1 087) on the same thread that serves `/health`. The daemon called that idle.

Consequences worth stating plainly:

1. Filtered on the fixed counter, the honest single-project idle figure is **301 MB**, not
   949 MB. The old number was measuring indexing bursts and calling them rest.
2. The `922 MB` median this run first computed from the same filter is contaminated the
   same way, and is not published as an idle number here.
3. Any conclusion drawn from "idle" daemon RSS before v3.23.0 should be re-derived.

Fixed in this PR: `beginReindex()` / `countReindexingProjects()` in
`reindex-file-handler.ts` track in-flight single-file reindexes, and `getCounts` in
`cli.ts` adds them to `projects_indexing`. **Both** reindex paths are counted — the HTTP
handler and `register_edit` in `src/tools/register/core.ts`, which reindexes in-process on
the daemon's own MCP server and is the path CLAUDE.md tells every agent to call after
every edit. Covering only the HTTP path (as the first revision of this change did) would
have left the dominant share of a busy daemon's work still reporting idle. Guarded by
`src/daemon/__tests__/reindex-in-flight-vitals.test.ts`.

### Still open (2026-09-07)

`/health` returning nothing for 5 s while the main thread sits in synchronous SQLite is a
separate defect from the counter that hid it — a health endpoint starved by the work it
reports on. Not fixed here; filed separately as TRA-1763.

---

## 2026-09-21 — the counter covers the deferred paths too (TRA-1763)

TRA-1125 fixed the counter on the single-file paths only (HTTP handler +
`register_edit`). Field datum on daemon v3.31.0: a full storm window logged
`projects_indexing: 0` at 99% CPU and 926→1629 MB RSS — the deferred full
edge-reconcile (`fireEdgeReconcile` in `src/indexer/pipeline.ts`, timer +
`_lock`, outside every in-flight window) and the inline full-pass resolvers of
bulk indexes did the work, invisibly, after `status: ready`.

Fixed here: the pipeline holds a `beginReindex` mark for `indexAll`,
`indexFiles` (watcher batches included, so the >200-file bulk full-pass
fallback is covered), the deferred edge reconcile, and the deferred coverage
check. The registry moved to `src/indexer/reindex-inflight.ts` so the
pipeline can mark its own runs without an indexer→daemon import;
`daemon/reindex-file-handler.ts` re-exports it for the existing callers.
`getCounts` in `cli.ts` excludes marked roots from the status-based term, so
the initial load counts once, not twice. Guarded by
`src/indexer/__tests__/reconcile-in-flight-vitals.test.ts`.

> **Ceiling validity note:** `idle_rss_mb ≤ 250 + 75 × projects_loaded` is only
> meaningful on builds that include this fix. Any `projects_indexing == 0`
> sample taken on an older build can still mix idle and reconcile-busy, the
> same way pre-TRA-1125 samples mixed idle and reindex-busy.

### Still open: `/health` under a reconcile storm

The fair yields (TRA-1127) bound the wait *between* resolver stages to the
largest single synchronous span — but the spans themselves are whole SQLite
transactions on the main thread (the file-projection multi-JOIN
`INSERT…SELECT`, FTS rebuilds, `storeRawEdges` batches), each seconds long on
a large repo, back to back across a dozen projects. No handler-side change can
fix that: the loop is starved, not the handler. Honest options are a health
signal off the main thread or moving reconcile passes to a worker — the large
work this issue explicitly scopes out, tracked separately. Until then, a
`/health` latency spike during a reconcile storm is expected, and
`projects_indexing > 0` during the same window now says what it is: busy, not
idle.

---

## 2026-09-21 — reconcile passes time-slice (TRA-1764)

Follow-up to the TRA-1763 section above: the "Still open" health defect is
narrowed here, not closed. The fair yields (TRA-1127) bound the wait
*between* stages; this change bounds the stages themselves. The six heaviest
write passes (`esm-imports`, `ts/py/php-calls`, `test_covers`, file
projection) commit in chunks (`src/indexer/resolver-budget.ts`: 250 rows /
2000 id-span per transaction) with a fair yield between transactions, so the
longest synchronous span a health check can observe is one chunk, not the
whole pass. Guarded by `tests/indexer/resolver-budget.test.ts`, which asserts
a queued probe runs mid-pass, and by the unchanged full-vs-incremental edge
snapshot test (`tests/indexer/incremental-edge-resolution.test.ts`).

Field-style check (synthetic, not the 14-project original): 6000 src files +
300 test files, 30k edges, file-backed DB — worst event-loop block 71 ms
(bulk index), 12 ms (churn batch), 29 ms (deferred reconcile flush), all
under the 1 s health budget.

Residual: framework-plugin edges, `storeRawEdges`, FTS rebuilds, and the
smaller single-transaction resolvers still run whole-pass transactions — a
pathological single stage can still exceed 1 s on a very large repo. Moving
reconcile off the main thread remains the real fix, in its own issue.

---

## 2026-10-12 — Vue framework resolution stall (TRA-2352)

The v3.36.5 field log had repeated 22–26 s event-loop stalls during reindex.
The stalls fell between successive framework-edge storage logs. An isolated
process using a SQLite backup of the affected multi-workspace index (113
detected workspaces) attributed 17.5–17.6 s of one pass to
`vue-framework.resolveEdges`; `buildImportMap` alone took 13.3 s over about
3,000 Vue files. It rebuilt the complete component-path map for every Vue
file, an O(V²) walk, even when no template tag needed fallback resolution.
The main-thread timer could not run during that synchronous pass.

The resolver now builds the map once, retaining the last two distinct paths
per alias so excluding the current component keeps the prior collision
behavior. It also yields during the Vue-file and dynamic-reference loops.
On a separate backup of the same index, Vue resolution fell to 257 ms; the
whole framework pass's maximum observed event-loop lag was 614 ms, with no
20 s stall. Both backup runs ended with 139,129 edges. The regression test
queues a health-style timer during the pass and checks that the file list is
read only once. These are isolated measurements, not post-release field
evidence; repeat the live `lagMs` check after release without changing
`max_files` or treating `projects_indexing == 0` as proof of idleness.

---

## 2026-10-13 — exclude macOS sleep from stall attribution (TRA-2375)

`Slow SQLite statement blocked the event loop` reported
`ms: 368310` for `SELECT * FROM symbols WHERE file_id = ? ORDER BY byte_start`
at 01:59:00 +0400. The macOS power log shows sleep at 01:52:50 and dark wake
at 01:59:00, a 370-second gap. The slow-statement guard uses `Date.now()`
around the call, so its measurement includes suspended time. On the same
file-backed index, five read-only executions of that query for the file with
the most symbols (3,955) took 5.05–7.01 ms. The original call may have had
some real latency, but the 368-second warning is not evidence of continuous
SQLite work or an event-loop stall. Correlate any wall-clock stall with
`pmset -g log` before attributing it to indexing. TRA-2375 tracks a
sleep-aware diagnostic and a separate check of framework-plugin timeouts
observed around wake.

---

## 2026-10-15 — field baseline before the TRA-2434 release

Read-only observation of the installed v3.37.3 daemon (PID 93105, port 3741),
02:00–02:03:38 +0400. This build predates the merged scope-aware framework
resolution fix in TRA-2434 / PR #1603; the observation is **not** a verdict on
that fix.

In `~/.agy/3/.trace/daemon.log`, the window contains 15 `Event loop stall`
warnings (2,068–57,443 ms), all with `reindexInFlight: 2`; four
`resolveEdges` timeouts (Laravel 1, Blade 1, Vue 2); 501 watcher
`reindex-file` events; and two FSEvents drops. Vitals stayed near 1.94 GB RSS
with two projects indexing. A `GET /health` timed out after 3 s while the
process still owned the listening socket. `pmset -g log` has no sleep/wake
transition in that window, so the 57 s stall should not be dismissed as a
suspend-time artifact. The watcher events and FSEvents drops are concurrent
signals, not an established cause of the stalls.

After a release containing PR #1603 is installed, repeat the same bounded log
query and `/health` probe during comparable indexing work. Compare timeout
counts and stall duration, and keep `projects_indexing` in view: these are busy
samples and must not be used to test the idle RSS ceiling above.

---

## 2026-10-16 — the field daemon exceeds the idle RSS ceiling (TRA-2459)

Read-only observation of the installed v3.37.4 daemon, PID 74675. Between
2026-10-15 21:42:38 and 21:47:38 UTC, six consecutive one-minute vitals
samples had `projects_loaded: 3`, `projects_indexing: 0`, and RSS 1100–1102 MB
(heap used 584–587 MB). The stated ceiling at three loaded projects is
`250 + 75 × 3 = 475 MB`; this field window exceeds it by at least 625 MB.
The log contains no indexing start/completion or warning in the window. Its
seven watcher `reindex-file` telemetry records each indexed zero files and
took 0–1 ms. This is a stronger idle check than filtering a single vitals
sample, though it does not identify the retained objects.

`GET /debug/memory` later, after the daemon loaded five projects and resumed
indexing, reported 1509 MB RSS and 826 MB heap used. The session journal had
zero entries and its compact buffer used zero bytes; the tree cache reported
about 5.9 MB. Those later numbers are **not** an idle measurement. They only
rule out the already-capped journal and the visible tree cache as explanations
for the then-current heap size. TRA-2061 owns attribution of the remaining
growth. Until that investigation is resolved and the ceiling is remeasured on
a live build, treat `250 + 75 × projects_loaded` as an isolated-test target,
not an achieved field bound.

---

## 2026-10-17 — repeated no-change reindex stalls on v3.37.7

Read-only field observation of the installed v3.37.7 daemon (PID 69058,
port 3741). Five watcher events for the same `assetfeed` log file, spaced
about ten minutes apart, all reported `skippedHash: true`, `indexed: 0`, and
`queuedMs: 0–4`. Nevertheless, each `indexFiles` run took 11,829–14,345 ms.
Each run coincided with an `Event loop stall` warning of 6,939–9,126 ms and
`reindexInFlight: 1`. The repeated no-change input gives TRA-2456 a narrow
reproduction target: inspect why the postprocess shortcut is bypassed, then
profile the synchronous work that remains. The logs do not establish which
stage consumed the time or prove a client fallback in these five windows.

Memory remains above the field ceiling on this build. With three projects
loaded and `projects_indexing: 0`, consecutive one-minute vitals samples held
at 889–947 MB RSS and 342–348 MB heap used, versus the 475 MB target. These
samples were between the periodic reindexes, not during them. `/health`
returned HTTP 200 in 0.6 ms when probed outside a stall. TRA-2061 continues
to own memory attribution; these data do not identify retained objects.

---

## 2026-10-18 — idle RSS remains high on v3.37.8

Read-only observation of the installed v3.37.8 daemon (PID 19856). Four
consecutive one-minute vitals at 2026-10-17 21:55:58–21:58:58 UTC reported
`projects_loaded: 3`, `projects_indexing: 0`, and RSS 903–913 MB (heap used
389–399 MB). That is at least 428 MB above the `250 + 75 × 3 = 475 MB` idle
target. The next vitals sample at 21:59:59 had `projects_indexing: 1`, so it
is excluded from the idle window. The daemon was reachable at `/health` during
this run; no restart or configuration change was made. This confirms that the
field ceiling is still unmet after the v3.37.8 release, without identifying
the retained objects. TRA-2061 and TRA-2459 continue to own attribution and
remediation.

---

## 2026-10-19 — v3.37.10 field daemon remains above the idle target

Read-only observation of the installed v3.37.10 daemon (PID 41509). At
2026-10-18 21:56:32 UTC, the project sweeper logged five `Unloading idle
project` events. Vitals changed from eight loaded projects and 754 MB RSS
one minute earlier to three loaded projects and 737 MB RSS. Four consecutive
one-minute samples through 21:59:32 held at 737 MB RSS, 191–193 MB heap used,
`projects_loaded: 3`, and `projects_indexing: 0`. The three-project target is
`250 + 75 × 3 = 475 MB`, so the post-unload plateau exceeds it by 262 MB.
The log contains no full index in that interval. Its periodic `reindex-file`
records indexed zero files. These checks mean it is not the isolated 0% CPU
setup used to establish the target.

At 22:00 UTC, project loads and a dropped-event reconcile triggered full
indexing. The next vitals sample rose to 897 MB RSS / 327 MB
heap used; it is excluded from the quiet-window comparison. `/health` later
returned `ok` and version 3.37.10. The field gap predates that indexing burst.
TRA-2061 owns attribution; these observations do not isolate the retained
memory or demonstrate a new regression from v3.37.8. It does show that
unloading five idle projects released only 17 MB of RSS within four minutes.

---

## 2026-10-20 — session pins explain a higher project count, not the heap growth

Read-only observation of the installed v3.37.10 daemon (PID 58174) on
2026-10-19 21:46–22:03 UTC. The log's one-minute vitals rose from 13 loaded
projects / 3,479 MB RSS to 17 loaded / 3,960 MB RSS. In the final sample,
`projects_indexing: 1`, `sweep_pinned: 17`, and `sweep_evictable: 0`.
Several earlier samples had `projects_indexing: 0`, 15 loaded projects and
3,593 MB RSS. `GET /health` still returned `ok`. The 8-project setting is
a **soft eviction target**: `unloadIdleProjects` preserves projects with
live session references. A count above eight is therefore not, by itself,
proof that the sweep stopped working.

At 22:03 UTC, `GET /debug/memory` reported 17 resident projects, 74 MCP
session handles, 3,982 MB RSS and 2,313 MB main-thread heap used (V8 heap
used ratio 0.558). Its session-journal compact buffers totaled only 35 KB,
and the tree cache about 6.1 MB. Those two bounded caches cannot account
for the observed heap. The endpoint currently reports only aggregate session
and resource-pool counts, so this sample cannot establish which projects
were legitimately active or whether any session reference was leaked.
TRA-2061 remains the owner of heap attribution; use per-project refcounts
and session ages before treating the pins as a regression of TRA-1738.

These samples are **not an idle-memory baseline**: connected sessions pin
projects even while `projects_indexing` and instantaneous CPU are zero. Do
not apply the isolated `250 + 75 × projects_loaded` target to this window.

---

## 2026-10-22 — v3.38.0 recovers from a watcher overflow; heap remains unattributed

Read-only field observation of the installed v3.38.0 daemon (PID 99565).
At 2026-10-21 21:58–22:00 UTC, three consecutive one-minute vitals samples
reported six loaded projects, zero indexing projects, 1,789 MB RSS, and
1,060 MB heap used. Three projects were session-pinned and three were still
fresh, so this is **not** a controlled idle baseline and cannot be compared
with the isolated RSS ceiling.

During a burst of checkout and plugin-cache file events, `fs_drops` and
`fs_reconciles` both rose from 2 to 3. The log records a dropped-event
reconcile at 22:01:07 UTC; `/health` subsequently returned `ok` with the
same PID. The current log file's last-hour window contained 5,043
`reindex-file` telemetry records,
many for unchanged files, and transient `ENOENT` warnings from disappearing
plugin-cache paths. This establishes that the current daemon survived and
started reconciliation for this burst. It does not prove that every changed
file was indexed or test wake-from-sleep recovery.

After two more projects loaded, `/debug/memory` reported eight resident
projects, 22 session handles, 1,944 MB RSS and 1,162 MB heap used. The
session journal held one entry with zero compact bytes; the tree cache was
about 42 MB. Neither visible cache explains the heap total. TRA-2061 owns
attribution; the project-count and session mix changed during this sample,
so this observation does not establish a v3.38.0 memory regression or a
per-hour leak rate.

---

## 2026-10-23 — sleep triggered a false fatal stall and daemon restart (TRA-2622)

Read-only correlation of the installed v3.38.0 daemon logs with `pmset -g log`.
PID 20456 logged its last line at 2026-10-22 18:44:28.437 UTC. macOS had
entered Maintenance Sleep at 18:44:27 and woke at 18:53:56. The separate
`~/.trace/index/stall-alerts.jsonl` records `stalled` at 18:53:56.496
(`stallMs=567970`) and `fatal` at 18:53:57.497 (`stallMs=568971`) for PID
20456. Successor PID 80521 started at 18:53:58 and its last-will diagnostic
attributed the unclean stop to `stall-watchdog SIGKILL`. It later returned
`ok` from `/health` on port 3741. Neither the live daemon nor the app was
manually restarted for this check.

Two earlier DarkWake cycles in the same sleep interval produced `stalled` /
`recovered` pairs, then the final wake led to `fatal` before a main-thread
heartbeat. The watchdog uses wall-clock `Date.now()` for its heartbeat age;
it counts sleep as an active stall and can run before the main thread on wake.
This is a confirmed false kill, distinct from the no-sleep blockage in
TRA-2603. TRA-2622 owns the watchdog fix; TRA-2583 / draft PR #1694 addresses
only the same-thread lag monitor.

---

## 2026-10-24 — memory persists after unpinned projects unload

Read-only observation of the installed v3.38.0 daemon (PID 80521, uptime about
27 hours). The one-minute `Daemon vitals` records show a project sweep reducing
the loaded count while the process retained most of its memory:

| UTC | Loaded | Pinned | Indexing | RSS | Heap used |
|---|---:|---:|---:|---:|---:|
| 2026-10-23 21:50:02 | 4 | 1 | 0 | 4,705 MB | 2,658 MB |
| 21:51:02–21:57:02 | 3 | 0 | 0 | 4,676–4,735 MB | 2,542–2,698 MB |
| 21:58:02 | 3 | 0 | 0 | 4,512 MB | 2,503 MB |
| 21:59:02 | 2 | 0 | 0 | 4,492 MB | 2,529 MB |
| 22:00:02 | 2 | 0 | 0 | 4,494 MB | 2,544 MB |

At 21:59:01 the log explicitly records `Unloading idle project (stays
registered)`. No event-loop stall is recorded in this window. A read-only
`/debug/memory` request shortly after 22:01 reported 5,378 MB RSS and 2,722 MB
heap used, but by then two projects had loaded again, so that later reading is
not part of the two-project plateau. Its reported compact session-journal
bytes were zero; the tree cache was about 10 MB.

This is stronger evidence than the earlier samples with session-pinned
projects: the high heap persisted for at least nine minutes with zero pins,
then remained above 2.5 GB after another project unloaded. It does not prove
that unloaded projects are the retained objects, nor is this a controlled idle
baseline: watcher activity and recent indexing may still influence RSS. A
heap snapshot or per-project retained-size attribution is needed to identify
the accumulator. TRA-2061 owns that investigation.

---

## 2026-10-26 — dropped FSEvents during two workspace checkouts

Read-only field observation of the installed v3.37.9 daemon (PID 38969) at
2026-10-25 22:01–22:02 UTC. Two agent workdirs were being populated; no
failure was injected and the daemon was not restarted. Each workdir's watcher
reported two dropped-event errors, 229 ms and 627 ms apart respectively.
The daemon started a full-walk reconcile for each report, serially within each
watcher. For each workdir the first walk saw 3,001 files, indexed 3,000, and
completed with zero errors in 8.7 s / 9.5 s. The trailing walk saw the same
3,001 files, skipped all of them, and completed with zero errors in 0.8 s /
0.6 s. The second pass is required by the current pending-rescan rule: a drop
reported while a walk is running might cover changes after that walk began.
These logs cannot show whether any such later changes existed here.

The one-minute vitals moved from five loaded projects, 1,112 MB RSS and
319 MB heap used before the burst to seven loaded projects, 1,648 MB RSS and
392 MB heap used during it. The next sample was 1,274 MB RSS and 428 MB heap
used with seven loaded projects. `fs_drops` and `fs_reconciles` each rose by
four (11→15 and 8→12), `fs_reconcile_suppressed` stayed at four, and
`GET /health` still returned `ok` for the same PID. This confirms that the
recovery work ran and finished without an indexing error; it does not prove
complete index parity with disk. The changing resident-project count and
recent indexing work make these samples unsuitable for the idle RSS ceiling.

Operationally, a paired FSEvents drop can cost an additional hash-gated full
walk even when every file is unchanged. Keep the pending pass for correctness;
quantify its cost separately from idle memory when investigating checkout
bursts or wake-from-sleep storms.

---

## 2026-10-27 — high RSS with a small JS heap on v3.41.0

Read-only observation of the installed v3.41.0 daemon (PID 65296) from
`~/.trace/daemon.log`. Six consecutive one-minute vitals at 21:54:35–21:59:35
UTC reported eight loaded projects, `projects_indexing: 0`, and exactly
1,777 MB RSS. Heap used stayed at 273–279 MB. The same interval contained
36 `reindex-file telemetry` records with `indexed: 0`, two `Deleted files
from index` records, and no `Project indexAll starting` record. This is a
quiet field window, although it is not the isolated 0% CPU setup used to set
the idle ceiling. The eight-project ceiling is 850 MB, so observed RSS was
927 MB above it.

A later read-only `/debug/memory` sample, after the loaded count had risen
to ten, reported 1,953 MB RSS, 309 MB heap used, about 40 MB external, a
5 MB tree cache, and about 21 KB of compact session-journal data. Do not
compare its absolute RSS to the eight-project plateau as a leak rate: the
project mix changed. It does establish that neither the reported JS heap
nor these visible caches account for most of the process RSS at that point.

`vmmap -summary` on the same live PID reported about 885 MB resident in
Malloc Small (about 366 MB dirty), 246 MB resident mapped files, and 527 MB
physical footprint. RSS therefore includes substantial reclaimable or shared
memory; the 927 MB ceiling gap must not be described as 927 MB of private
memory pressure. This snapshot does not identify the owner of the retained
native allocations. TRA-2061 owns the memory attribution and fix.

---

## 2026-10-28 — sleep gaps separated from post-wake event-loop stalls

Read-only field correlation on the installed v3.41.0 daemon (PID 9078).
`pmset -g log` records Clamshell Sleep at 23:39:53 +0400 on October 27,
several DarkWake/maintenance-sleep cycles, and a final user Wake at 00:05:22
+0400 on October 28. During the sleep cycles, `daemon.log` reported event-loop
lags of 122,209, 457,761, 600,368, and 291,129 ms; the matching watchdog
alerts were `stalled`/`recovered` pairs, with no `fatal`. These are wall-clock
gaps during confirmed system sleep, not evidence of equally long CPU stalls.
TRA-2583 and TRA-2622 already own the two sleep-aware monitor fixes.

The post-wake window 00:05:23–02:02:00 +0400 had no further Sleep/DarkWake
transition in `pmset`. In the same PID's JSON log, 39 event-loop warnings
remained, with a maximum lag of 10,145 ms. At warning time,
`reindexInFlight` was zero for 35 and positive for four. The 116 one-minute
vitals in that window showed RSS between 2,734 and 5,110 MB and at most two
projects indexing. The same PID later answered `/health` with `status: ok`.
This is evidence of shorter, real service delays after wake, but the log does
not identify their blocking operation or prove that memory growth caused them.
TRA-2603 owns attribution of no-sleep stalls; keep these 39 warnings separate
from the sleep-contaminated maximum when assessing that work.

---

## 2026-10-29 — SIGTERM waited on one HTTP socket after project drain

Read-only field observation of installed v3.42.0 in `~/.trace/daemon.log`.
PID 84617 received SIGTERM at 2026-10-28 18:06:22 UTC with seven loaded
projects and no reindex in flight. `Projects stopped` followed in 78 ms,
with seven HTTP sockets still open. At 18:06:42 UTC the 20-second shutdown
deadline forced exit; one socket was still open. This is a confirmed slow
shutdown after the project drain, not evidence that indexing held the stop.

The daemon calls `closeIdleConnections()` before `httpServer.close()`, so the
remaining socket was not removed by that call. The log does not identify its
client, request, or whether it was active. TRA-2760 tracks request-level
attribution, an isolated reproduction, and a bounded close that preserves the
daemon's in-flight request contract. Do not infer an idle keep-alive leak from
the socket count alone.

The same read-only check found the current PID 59435 answering `/health`
with `status: ok`. The last release workflow on 2026-10-28 had successful
`build-app-mac` and `build-app-win` jobs. These checks do not establish
sleep/wake recovery or a runtime reconnect under injected failure.

---

## 2026-10-31 — retained RSS with two loaded projects on v3.42.0

Read-only field observation of the installed v3.42.0 daemon (PID 59435,
uptime about 52 hours). From 2026-10-30 21:42 through 22:00 UTC, 19 consecutive
one-minute vitals reported two loaded projects, `projects_indexing: 0`,
1,649–1,653 MB RSS, and 878–881 MB heap used. The two-project ceiling above
is 400 MB, so the RSS gap was at least 1,249 MB. The heap and RSS were nearly
flat during this window; the sample demonstrates retained memory, not a
positive leak rate over those 19 minutes. `projects_indexing: 0` alone is
insufficient to prove strict idle, and the changing project set before and
after the window prevents a same-project baseline comparison.

`GET /health` answered HTTP 200 in under 1 ms during the check. A subsequent
`GET /debug/memory`, after the loaded count had risen to four, reported about
1,975 MB RSS, 990 MB heap used, 19 MB external memory, four project sessions,
eight session transports, and one session-journal entry with zero compact
bytes. The later reading is not directly comparable with the two-project
plateau, but again rules out the compact session journal as the dominant
retained allocation. A contemporaneous `vmmap -summary` reported a 1.3 GB
physical footprint, so the large RSS is not entirely private memory pressure.

The live log also recorded 8,638 watcher-driven `reindex-file` telemetry
events in the preceding three hours, 8,470 with `indexed: 0`; these came from
several projects. This is background activity, so do not label the plateau an
isolated idle benchmark or infer that the watcher caused the retained memory.
TRA-2061 remains the owner of memory attribution and the long-term slope.

---

## 2026-11-06 — RSS and private footprint on v3.42.10

Read-only field sample of the installed daemon (PID 11872, uptime 52 minutes)
after three projects reported `ready` from `/debug/memory`. The endpoint reported
820 MiB `process.rss`, 153 MiB `heapUsed`, four session-journal entries and zero
compact journal bytes. `ps` independently reported 840,160 KiB RSS. This is
345 MiB above the three-project idle ceiling (`250 + 75 × 3 = 475 MiB`), but
the projects had just been indexed and the sample was not taken under the
isolated, sustained 0% CPU conditions used to establish that ceiling.

At the same time, `vmmap -summary` reported a 402 MiB physical footprint.
Its region table separately showed 279 MiB resident `Malloc Small`, 160 MiB
resident `Malloc Small (empty)`, and 111 MiB resident mapped files. Its region-total resident
figure is not interchangeable with `process.rss`; the two tools account for
shared mappings differently. The gap between RSS and footprint means the
345 MiB ceiling gap cannot be read as 345 MiB of private memory pressure.
No leak rate follows from this single snapshot. TRA-2061 continues to own
the retained-memory investigation; future comparisons need the same loaded
projects and a sustained quiet window.

---

## 2026-11-07 — recovery after repeated FSEvents drops

Read-only review of the installed v3.42.10 daemon's JSON log (PID 11872).
Between 2026-11-06 20:11:12 and 22:06:20 UTC, one registered project produced
30 `File system events were dropped` warnings. The storm guard deferred full
walks seven times and started five trailing walks after cooldown. After the
last two drops at 22:06:19–22:06:20 UTC, the log recorded a 3,048-item index
completion at 22:06:35 and another 3,048-item completion at 22:06:36. Those
completions show the daemon made progress, but do not prove that every dropped
event was reconciled or explain the two close completions.

No stall-watchdog alert was recorded after 20:00 UTC in that interval. At
approximately 22:09 UTC, `/health` returned `status: ok` from the same PID;
ten sequential probes took 0.3–10.9 ms (median 0.5 ms). These probes were
after the storm and therefore do not establish `/health` availability *during*
the full walks. TRA-2603 owns the unresolved stall/reconcile attribution;
TRA-1765 owns the main-thread health latency under a storm. The observed
`Cannot read file` burst (42 `ENOENT` warnings in one second) belongs to the
already tracked transient-tree case, TRA-2581.

---

## 2026-11-08 — short event-loop stalls on v3.42.11 without sleep or reindex

Read-only review of the installed daemon's JSON log (PID 38905) after the
v3.42.11 release. It recorded two event-loop warnings at 2026-11-07 21:37:58
and 21:43:28 UTC, with `lagMs` of 2,024 and 2,862 respectively. Both records
had `reindexInFlight: 0`. Nearby one-minute vitals showed zero projects
indexing, RSS of 658 and 442 MB, and heap used of 115 and 126 MB. The first
FSEvents-drop warning from this PID came later, at 21:47:37 UTC, so these
two delays cannot be assigned to that later reconcile.

`pmset -g log` has no Sleep, Wake, or DarkWake transition during the local
01:30–01:49 (+0400) window around both warnings. The same PID subsequently
answered `/health` with `status: ok`. This rules out a sleep gap for these
two samples and establishes recovery, but does not identify the blocking
operation or measure `/health` latency during either delay. TRA-2603 owns
attribution of real event-loop stalls; the much longer October incident in
that issue remains a separate observation.

---

## 2026-11-15 — heap pressure recovery and a new v3.44.1 field sample

Read-only review of the installed daemon's JSON log and `/debug/memory`; the
live daemon was not restarted. The preceding process (PID 14390) ended after
logging `Heap pressure over restart threshold`, followed by `Daemon shutdown
complete` and a synchronous exit breadcrumb. Its last vitals reported 4,844
MiB RSS and 3,671 MiB heap used with five projects loaded. This confirms the
graceful heap-pressure restart path ran for that process; it does not identify
the object retaining the heap.

Its v3.44.1 successor (PID 17920) answered `/health` after 46 minutes. The
first minute's vitals reported 157 MiB RSS, 60 MiB heap used and no loaded
projects. At minute 47, vitals reported 2,338 MiB RSS and 851 MiB heap used
with four loaded projects; a subsequent `/debug/memory` sample reported
approximately 2,552 MiB RSS and 1,055 MiB heap used. The cache breakdown
included 147 session transports, four session-journal entries with zero
compact bytes and approximately 7.6 MiB of tree cache. Six five-minute
session sweeps in that process reaped 317 inactive sessions in total, so the
transport count alone is not evidence of unbounded retention.

The loaded-project count changed throughout this window, and indexing and
watcher traffic continued. These two endpoints therefore cannot establish an
idle leak rate or an isolated memory ceiling. TRA-2061 remains the owner of
heap attribution; TRA-3054 separately tracks the client-record lifecycle.

---

## 2026-11-21 — RSS versus physical footprint during checkout churn

Read-only sample of the installed v3.44.7 daemon (PID 27622) at about
22:02 UTC, 49 minutes after startup. `/health` returned `ok`; `/debug/memory`
reported approximately 2,347 MB RSS, 174 MB used JS heap, 41 MB external
memory, two loaded projects, seven session transports, and about 253 KB of
tree cache. `footprint -p 27622` reported a **353 MB physical footprint**
(2,812 MB peak), while `ps` reported about 3,097 MB RSS. The footprint is a
separate macOS accounting measure, not the same quantity as RSS; this sample
does not support describing the RSS gap as private memory held by the daemon.

The same process's one-minute vitals fluctuated from 2,143 to 2,979 MB RSS
as the loaded-project count changed from two to three. The log also recorded
13 FSEvents-drop warnings, four storm deferrals and three cooldown passes,
and `ps` showed CPU above 200% at the time of the footprint sample. This was
**not an idle measurement** and cannot validate the idle ceiling or establish
a leak rate. TRA-2061 remains the owner of heap attribution; TRA-3068 and
TRA-2603 cover the reconcile stalls. For future field samples, collect both
`/debug/memory` and `footprint -p <pid>` before interpreting high RSS.

---

## 2026-11-26 — distinguish sleep gaps from live event-loop stalls

Read-only review of the installed v3.44.11 daemon (PID 11220, started 2026-11-25
14:29 UTC). Its JSON log recorded 82 event-loop warnings: 52 with
`reindexInFlight: 1`, 17 with zero, eight with two and five with three. The
largest reported lag, 862,671 ms at 18:55:08 UTC, overlaps a macOS sleep from
22:40:43 to 22:55:07 +0400. A 133,301 ms warning at 18:40:34 UTC likewise
overlaps the preceding 136-second sleep. These are wall-clock gaps, not evidence
of a blocked event loop; TRA-2583 tracks the monitor's sleep accounting.

A separate indexing window at 20:19–20:23 UTC has no Sleep, Wake or DarkWake
event in `pmset -g log` at 00:18–00:23 +0400. It contains 53,205 ms and
46,571 ms lag warnings with `reindexInFlight: 1`, seven `Resolver chunk took
suspiciously long` warnings (2,125–4,443 ms per reported chunk), and two
SQLite queries taking 4,234 and 2,219 ms. The indexing pipeline completed at
20:23:13 UTC after 316,207 ms. These records confirm progress after the stall
but do not identify the operation responsible for the 53-second gap or measure
`/health` latency during it. TRA-2603 owns that attribution; TRA-1765 owns
main-thread health responsiveness. A later 13,865 ms warning at 20:27:41 UTC
had `reindexInFlight: 0`, with no sleep event in that local minute.

At one read-only sample after this window, `/health` returned `ok` with four
resident projects. Near-simultaneous measurements gave `/debug/memory` RSS
1,393 MB, JS heap used 351 MB, `ps` RSS 1,361 MB and macOS `footprint`
628 MB. CPU was 0.3% at one instant; this is not a sustained idle sample and
does not validate the idle ceiling or establish a leak rate. TRA-2061 owns
retained-memory attribution.

---

## 2026-12-01 — TRA-3300: native RSS attribution and scratch churn

Read-only sample of the installed v3.45.1 daemon, PID 83233, about 85 minutes
after launch: `/debug/memory` reported 2,466,938,880 bytes RSS, 266,707,200
bytes used JS heap and about 38 MB external. `ps` reported 2,408,432 KiB RSS;
macOS `footprint -p 83233` reported **542 MB physical footprint**. These tools
sampled seconds apart and use different accounting. `vmmap -summary` placed
about 1.5 GB resident in `Malloc Small`, including a large reclaimable part;
the malloc zone reported only **187.5 MB allocated** and 480 MB dirty. It also
reported about 179 MB resident mapped files. This is strong evidence that
most of the RSS-to-heap gap at this instant was **not live native allocations**.
It does not prove which code path first raised the allocator high-water mark,
or that the 3.7 GiB RSS reading from the issue was harmless at its peak:
the same process recorded a 3.0 GB peak physical footprint.

`scripts/perf/daemon-rss-churn.mjs` reproduces registration, watcher edits and
deletion on an isolated `TRACE_MCP_DATA_DIR` and port. It samples `/debug/memory`,
`ps`, `vmmap -summary` and `footprint`, then forces GC on the **scratch process**
only. Run after `pnpm build`:

```bash
node scripts/perf/daemon-rss-churn.mjs --port 37433 > profile.jsonl
```

On this host, ten projects of 600 tiny TypeScript files each, three cycles,
30 seconds after each deletion, gave the following post-GC readings (MiB,
except malloc allocated as reported by `vmmap`):

| Cycle | RSS | heap used | footprint | malloc allocated |
|---:|---:|---:|---:|---:|
| baseline | 176 | 60 | 139 | 9.6 |
| 1 | 274 | 94 | 185 | 15.3 |
| 2 | 318 | 127 | 223 | 18.7 |
| 3 | 357 | 161 | 254 | 22.0 |

SQLite mapped-file residency returned to about 128 KB after each deletion.
The retained rise is dominated by JS heap and V8 page residency, with only
about 3–4 MB additional live malloc allocations per cycle. This short profile
does **not** reproduce the gigabyte-sized outside-heap growth from the field
incident. It neither validates nor replaces the old idle RSS ceiling: the
fixture is small, it uses ordinary watcher edits rather than an actual dropped
FSEvents reconcile, and each idle window is only 30 seconds. TRA-2061 tracks
the heap slope. TRA-3300 still needs a representative long-running scratch
profile with real project sizes and FSEvents drops before a native fix or a
new ceiling can be justified.
