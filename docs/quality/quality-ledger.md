---
noindex: true
---

# Quality-economy ledger

A per-session, per-client, per-tool record of what trace-mcp actually did for an
agent: calls served, tokens served versus a naive file-read baseline, whether the
response carried usable evidence, how confident the response was allowed to be,
how fresh the underlying index was, and how many calls failed or repeated.

This page is the design reference for the Wave 5 quality ledger. It covers what
was already in the repository, what the ledger adds, the storage and privacy
rules, the helper API, and the measurements taken on 2026-12-23.

## What existed before

Four separate systems already recorded pieces of the story, with no shared row
and no shared taxonomy:

- `src/savings.ts` tracks **live** per-session and persistent cumulative token
  savings. `recordCall` books an assumed response size (`COMPRESSION_RATIO`)
  before the tool runs, and `recordActualTokens` / `recordFailedCall` correct it
  with the measured response size afterwards. `flush()` writes the cumulative
  numbers to `savings.json`. It knows nothing about evidence, confidence,
  freshness, retries, clients, or projects.
- `src/analytics/log-parser.ts` reads agent session JSONL logs into
  `ParsedSession` objects. Each tool call carries the tool name, server, short
  name, model, timestamp, input size, and a result with output size, error and
  `semanticDegraded` flags. `parseSessionFile` already separates trace-mcp calls
  from other tools via `TRACE_TOOL_SERVERS`.
- `src/analytics/analytics-store.ts` persists parsed sessions to
  `analytics.db` (`sessions`, `tool_calls`, `sync_state`) during
  `syncAnalytics` / `syncProjectAnalytics` in `src/analytics/sync.ts`.
  `src/analytics/real-savings.ts` derives opportunity numbers from those rows.
- `src/session/journal.ts` deduplicates repeated calls inside a session using a
  parameter hash, and `src/telemetry/` exports optional OTLP / Langfuse spans
  plus an anonymous usage ping. Neither is a durable quality ledger.

The gaps that mattered for quality accounting:

1. No single row joined a call to its **session, client, project, and tool**.
2. Savings were recorded but **quality was not**: a 0-result search counted the
   same as a rich one, a degraded response counted as a full saving, and a
   failed call had no dedicated outcome beyond the measured block.
3. Retry detection existed only inside the journal, not in the savings or
   analytics numbers.
4. Client attribution was not captured at all; the log parser knew only the
   session file and project path.

## What the ledger adds

### Event model

A ledger event is one trace-mcp tool call (`QualityCallEvent` in
`src/analytics/quality-ledger.ts`). Every field is either a count, a token
estimate, or a small enum:

- `tool`, `session_id`, `project_id`, `client`, `model`, `timestamp`
- `served_tokens` — measured response cost when known, assumed otherwise
- `baseline_tokens` — the naive file-read cost from `RAW_COST_ESTIMATES` in
  `src/analytics/quality-baseline.ts` (`rawCostFor(tool)`); tools with no honest
  baseline are listed in `NO_BASELINE_TOOLS` and credit zero
- `tokens_saved` — `max(0, baseline - served)`, forced to `0` on failure
- `failed`, `retry`
- `evidence`: `strong | weak | empty | none`
- `confidence`: `high | medium | low | unknown`
- `freshness`: `fresh | stale | unknown`

Outcomes come from `analyzeResultOutcome` (pure, no I/O):

- errors → `evidence: none`, `confidence: low`
- zero-length or whitespace-only output → `evidence: empty`, `confidence: low`
- semantically degraded or truncated output → `evidence: weak`, `confidence: low`
- stale markers in the response → `freshness: stale`; freshness markers or index
  timestamps → `freshness: fresh`
- explicit confidence markers raise `confidence`; an empty response never raises
  it by default

The baseline table and trace-server name set moved to
`src/analytics/quality-baseline.ts` so `src/savings.ts` and the analytics store
use the same definitions instead of keeping two copies. Existing imports from
`src/analytics/analytics-store.ts` are unchanged.

### Aggregation and output shapes

`aggregateQualityEvents` folds events into `QualityLedgerEntry` rows keyed by
`(session_id, tool)`. Each row carries `started_at`, `updated_at`, calls,
failures, retries, the three token fields, and count breakdowns for every
evidence / confidence / freshness value, plus the `model` and normalized
`client`.

Two read shapes are built from those rows:

- **`QualityLedgerReport`** (`buildQualityLedgerReport`) — full report with
  `totals`, `by_client`, `by_tool`, `by_session` (top tools per session), a
  `window_days` window, `retention_days`, and the baseline and privacy notes.
  This is for dashboards and CLI inspection.
- **`QualityReceipt`** (`buildQualityReceipt`) — a deliberately tiny receipt:
  scope (`session` / `client` / `all`), call counts, served/baseline/saved
  tokens and percentage, outcome tuples `ev` / `cf` / `fr`, and at most three
  `top` tools. It is bounded in size regardless of total volume, so it can be
  attached to a session summary or shown in a UI badge without blowing up the
  context budget.

`estimateQualityJsonTokens` is the local approximation used to report receipt
size (serialized characters divided by four, rounded up). It is an estimate,
not a tokenizer.

### Ingestion from session logs

`src/analytics/quality-ingest.ts` converts a `ParsedSession` into events with
`parsedSessionToQualityEvents`. It:

- keeps only calls whose `toolServer` is a trace-mcp server
- carries the outcome signals attached to each result by the log parser
- treats an identical call following a failure or a repeated parameter
  fingerprint as a retry
- hashes or omits anything path-like; only the project hash reaches the ledger

`src/analytics/log-parser.ts` derives the outcome labels per tool result and
accepts an optional client name on `parseSessionFile`; `src/analytics/sync.ts`
passes that client through. Session summaries gain an optional `client` field,
which is additive and omitted when unknown, so existing consumers see the same
shape.

### Live recording

`SavingsTracker` in `src/savings.ts` records quality events as calls happen:

- `recordCall(tool, actualTokens?, meta?)`
- `recordActualTokens(tool, actualTokens, meta?)`
- `recordFailedCall(tool, actualTokens?, meta?)`

All trailing `meta` arguments are optional; omitting them keeps the old session
statistics, `flush()` output, and `savings.json` schema exactly as they were.

The tracker keeps a bounded in-memory event list (oldest dropped), a small FIFO
of pending calls per tool so a provisional call is corrected rather than
double-counted, and a set of opaque fingerprints to spot retries. Fingerprints
must be hashes; raw parameters are never accepted and never leave the tracker.

The constructor takes an optional third argument (`SavingsQualityDefaults`) for
explicit `client`, `sessionId`, `model`, `projectId`, or `env`. Without it, the
session id is `live-<projectHash>-<time>`, the project id is the project hash,
and the client is resolved by `src/session/client-attribution.ts`:

1. explicit `clientName`
2. provider id passed by a session provider
3. environment markers, with Orchestrator markers taking precedence
4. `.ao/data/worktrees` path heuristic
5. `unknown`

The provider adapters in `src/session/providers/codex.ts` and
`src/session/providers/hermes.ts` pass their provider id as `client`.
`src/session/tracker.ts` re-exports the quality types alongside the existing
session types.

Live reads are exposed as methods on the tracker:

- `getQualityLedgerEntries({ includePending? })`
- `getQualityReport(opts?)`
- `getQualityReceipt(opts?)`

Pending calls are folded in with the same assumed token values the session
stats booked for them unless `includePending: false` is passed.

### Persistence

`quality_ledger` is a new table in `analytics.db`, created with
`CREATE TABLE IF NOT EXISTS` in `src/analytics/analytics-store.ts`, with
indexes on `updated_at`, `started_at`, `client`, and `project_id`. It is keyed
by `(session_id, tool)`. Existing tables are not altered and the schema
`user_version` is not bumped — the existing migration contract stays at version
1, and a legacy database picks up the new table on the next open with all old
rows intact.

During `storeSession`, the session upsert and its quality rows are written in
the same transaction: the session's old quality rows are deleted and the freshly
aggregated rows inserted, so re-syncing a log is idempotent and a changed log
cannot leave stale tool rows behind. `recordQualityLedger` inserts or replaces
complete rows; `replaceQualityLedgerForSession` replaces one session's rows
atomically.

`pruneQualityLedger` deletes rows whose `updated_at` is older than the
retention horizon (90 days by default, `QUALITY_LEDGER_RETENTION_DAYS`).
`syncAnalytics` and `syncProjectAnalytics` call it best-effort at the end of a
sync; a prune failure is logged as a warning and never fails the sync.

Writes are sanitized in one place (`sanitizeQualityEntry`): session ids and
tools are trimmed and length-capped, clients normalized, counts clamped to
non-negative integers, and a raw filesystem path passed as `project_id` is
hashed before it reaches SQLite.

### Read helpers

`src/analytics/quality-report.ts` is the only layer app and route code should
call:

- `readQualityLedger(store, query?)` → raw `QualityLedgerEntry[]`
- `readQualityLedgerReport(store, opts?)` → `QualityLedgerReport`
- `readQualityReceipt(store, opts?)` → `QualityReceipt`

Each accepts session, client, project, `since`, `until`, and `limit` filters,
and forwards only the query fields the store understands. The helpers have no
side effects and do not create a store.

## Privacy and retention

The ledger stores aggregates, not content. A written row contains:

- an opaque session id
- a hashed project id (`projectHash`, never a raw path)
- a normalized client name from a fixed list, or `unknown`
- a tool name and an optional model name
- timestamps and counts, token estimates, and outcome counts

It never stores file paths, search queries, tool parameters, prompts, response
bodies, or raw fingerprints. The test `tests/analytics/quality-store.test.ts`
serializes every `quality_ledger` row and asserts that raw project paths and
queries from the fixture do not appear.

Rows older than 90 days are pruned on sync. Because the table lives beside
`analytics.db`'s existing local data and is additive, disabling analytics or
deleting the database removes it along with everything else.

## Measurements

Run `npx vitest run tests/analytics/quality-overhead.test.ts` to reproduce. The
test prints `QUALITY_MEASURE` lines. Results on 2026-12-23 (a local run, so
treat them as order-of-magnitude evidence, not a benchmark):

| Path | Work | Time |
| --- | --- | --- |
| Aggregate 2,000 events into 200 `(session, tool)` rows | pure | 7.23 ms total, 3.61 µs/event |
| Build full report from those rows | pure | 1.22 ms |
| Build both compact receipts | pure | 0.29 ms |
| Insert 200 rows into SQLite | store | 2.40 ms |
| Query 200 rows back | store | 0.94 ms |
| Live `SavingsTracker`: 5,000 record + correction pairs | hot path | 10.71 ms total, 2.14 µs/call |
| Live compact receipt after 5,000 calls | read | 3.06 ms |
| Derive 2,000 events from a parsed session | ingest | 5.66 ms total, 2.83 µs/call |

Compact output size:

- session receipt and all-scope receipt: 295 characters, about **74 tokens**
- live receipt after 5,000 calls: 321 characters, about **81 tokens**
- full report for the 2,000-event dataset: 36,037 characters, about **9,010
  tokens** — 122.2× the compact receipt

The compact receipt stays under 480 characters and 120 estimated tokens in the
tests' regression ceilings, independent of total call or session volume.

## Known limits and risks

- **Baselines are hand-written estimates.** `RAW_COST_ESTIMATES` is the same
  table TRA-880 audited; "tokens saved" means "saved relative to that assumed
  read", not a measured counterfactual. The report and receipt both carry the
  baseline note so a reader is not misled.
- **Outcome heuristics are string markers.** Evidence, confidence, and
  freshness are inferred from small markers in tool output, not from a human
  judgment. Unknown or unmarked output stays `unknown`; an empty result is
  explicitly `low` confidence. Treat the outcome buckets as signals, not
  guarantees.
- **Ingestion requires fresh logs.** Retrofitting the ledger to older sessions
  depends on re-syncing their JSONL logs; `storeSession` only replaces the rows
  for the session being stored. Until a log is re-synced, that session has no
  quality rows.
- **Retries are approximated.** Live retries are detected from explicit flags,
  a previous failure on the same tool, or an opaque fingerprint; log-ingested
  retries use the same fingerprint idea. Parallel or corrected calls can be
  missed.
- **Additive table, no migration version bump.** That keeps old readers and the
  existing migration test working, but a future schema change to
  `quality_ledger` will need its own explicit migration step.
- **Project hashes are stable identifiers, not anonymous.** They reveal that
  two sessions ran in the same project without revealing which project; they are
  still correlatable on the local machine.
- **Live events are capped in memory.** A long-lived process drops the oldest
  events beyond the cap. Persistent totals belong in the analytics store after a
  sync, not in one process's memory.
