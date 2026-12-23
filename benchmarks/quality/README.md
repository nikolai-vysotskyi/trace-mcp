# Quality and token-economy benchmark

Deterministic, judge-free benchmark for the questions an agent cares about when
it calls trace-mcp: did the right symbol/file/decision come back, does the
response carry real source evidence, are cited paths real, what did the call
cost in tokens, and how long did it take. Both the TypeScript server and the
Rust engine are driven through the same MCP stdio protocol against a clean
snapshot of this repository, so the comparison is apples-to-apples.

No LLM judge is involved. Every expectation in `dataset.json` is a literal
`symbol_id`, repo-relative path, source substring, or seeded decision title.

The methodology, baseline table, engine differences, and known limits are
written up in [`docs/quality/quality-benchmark.md`](../../docs/quality/quality-benchmark.md).
Raw single-run output for the committed baseline is in `baseline.json`.

## Layout

| File | Role |
| --- | --- |
| `dataset.json` | 20 tasks across 6 categories + 4 seeded decisions with curated ground truth |
| `mcp-client.ts` | Dependency-free MCP stdio client (newline-delimited JSON-RPC 2.0) |
| `scoring.ts` | Pure scoring: exact `gpt-tokenizer` (`o200k_base`) tokens, evidence/source/citation matching, P@k/recall/MRR/top-1, aggregation |
| `harness.ts` | Snapshot/data-dir isolation, index preparation, server lifecycle, decision seeding, task execution |
| `run.ts` | CLI: snapshot export, progress logging, report table, JSON output |
| `quality-benchmark.test.ts` | Vitest unit tests, mock MCP server test, gated two-engine smoke test on a tiny fixture |
| `baseline.json` | Committed baseline at `trace-mcp@5602c1d6` (`darwin-arm64`, Node v22.22.2) |

## Prerequisites

```sh
pnpm install
pnpm run build                                             # dist/cli.js (TypeScript server)
cargo build --manifest-path rust/Cargo.toml --release -p trace-cli
# or point at an existing binary with TRACE_BIN=/path/to/trace
```

If `dist/cli.js` or the Rust binary is missing, the harness fails with the
build command to run. The smoke test in `quality-benchmark.test.ts` is skipped
when neither engine is built, so unit tests still run anywhere.

## Commands

```sh
# Full baseline: export tracked files of HEAD with `git archive` into a clean
# temp snapshot, then run both engines over all 20 tasks.
npx tsx benchmarks/quality/run.ts --snapshot HEAD --out benchmarks/quality/baseline.json

# Pretty table only, no file write
npx tsx benchmarks/quality/run.ts --snapshot HEAD

# Single task / subset, one engine
npx tsx benchmarks/quality/run.ts --engines ts --only search-estimate-tokens,impact-decision-store

# Benchmark an existing checkout instead of a git ref (e.g. a CI workspace)
npx tsx benchmarks/quality/run.ts --repo /path/to/checkout

# Keep the temp directory (snapshot + data dirs) for debugging, print JSON
npx tsx benchmarks/quality/run.ts --snapshot HEAD --work-dir /tmp/quality-run --keep --json

# Tests
npx vitest run benchmarks/quality/quality-benchmark.test.ts
```

Other flags: `--dataset <file>`, `--ts-entry <file>`, `--rust-bin <file>`,
`--no-warmup`, `-h`. The runner resolves the default Rust binary from
`$TRACE_BIN`, then `rust/target/release/trace`, then `rust/target/debug/trace`.

## What the harness controls

- **Clean snapshot.** By default the target is `git archive` of the requested
  ref (no `.git`, no `node_modules`), not the working tree. This keeps runs
  reproducible and avoids the TypeScript server's linked-worktree rule
  (`serve` run from a linked worktree indexes the main checkout, not the
  worktree).
- **Isolated data directories.** Each engine gets its own `ts-data/` and
  `rust-data/` under the run's temp dir. `TRACE_MCP_TELEMETRY=off`,
  `TRACE_MCP_NO_AUTO_UPDATE=1`, `TRACE_MCP_NO_DAEMON=1`,
  `TRACE_MCP_LOG_LEVEL=info` (readiness is detected from the indexer's
  info-level completion log, so an ambient `warn`/`error` level must not hide
  it), and `TRACE_MCP_DAEMON_PORT` set to a freshly reserved free port. The unused port
  matters on a developer machine: the TS stdio session probes the configured
  daemon port and would otherwise proxy to a real trace-mcp daemon running on
  the default port, serving that daemon's projects instead of this run's data.
- **Fresh TS start.** The TypeScript data dir is emptied before every run.
  `serve` indexes the snapshot in the background (~11.5 s here) and is then
  writable. A pre-built shared index makes `serve` seed from it and stay in
  read-only fallback, which refuses decision writes (`SQLITE_READONLY`).
  Measured tasks start only after the indexer logs `Indexing pipeline
  completed` with `incremental:false` (search starts returning hits while graph
  edges are still being built, so a non-empty search is not a completion
  signal).
- **Rust index.** Built synchronously with `trace index <snapshot> --db
  rust-data/index.repo.db --json` before `trace serve --stdio --root <snapshot>
  --db ...` starts.
- **Decision seeds.** Seeded through `remember_decision` with `git_branch:
  null`, `service_name: "trace-mcp"`, a code reference, tags, and content over
  200 characters, so both engines accept them as approved (confidence 0.9–1.0).
  `query_decisions` queries pass `git_branch: "all"`.

## Metric definitions

| Metric | Definition |
| --- | --- |
| Evidence recall | Fraction of the task's expected literal evidence items present in the response text (symbol id, repo-relative file path, or decision title). |
| Source grounded | Fraction of expected literal source substrings present in the response text (`get_symbol` / `get_context_bundle` tasks only). |
| Citation valid rate | Of the unique structured file locators in the response (`items[].file`, `dependents[].path`, `sections.*[].filePath`, …), the fraction whose path exists in the snapshot. Synthetic externals (`__external__/*`, `*.synthetic`) are ignored. `null` when the response carries no structured locators. |
| Precision@k (search) | Relevant = the primary symbol id or a member method of it (`<primary-symbol-id>::` prefix). Denominator is `min(k, returned)`. Search tasks use `limit: 5`, `k: 5`. |
| Recall@k / MRR / top-1 | Recall of the explicit `relevant_symbol_ids`; reciprocal rank and top-1 against `primary`. Decision-memory queries use decision titles in place of symbol ids. |
| Input tokens | Exact `o200k_base` token count of `JSON.stringify(task.args)`. |
| Output tokens | Exact `o200k_base` token count of the tool's concatenated text response. |
| Latency | Wall-clock ms from writing the JSON-RPC `tools/call` to receiving its response over stdio. Warm index; single process; no transport/network. |

Aggregates are computed per engine over non-unsupported tasks: means for rates,
nearest-rank p50/p95 for latency and output tokens. `null` metrics are excluded
from ratio means (e.g. citation validity for responses with no locators).

## Task categories (20 tasks)

- `find_symbol` (3) — `get_symbol` for a large class, a mid-size function, and
  a class from another module; checks identity, defining file, and real body
  lines.
- `search_relevance` (4) — `search` for `IndexingPipeline`, `DecisionStore`,
  `estimateTokens` (three same-name definitions; shared utility is primary),
  and `getContextBundle`.
- `explain_impact` (3) — `get_change_impact` for `resolveSymbolFlexible`,
  `estimateTokens`, and `DecisionStore`; expected files are the curated direct
  importers/callers verified in source.
- `context_for_change` (3) — `get_context_bundle` with
  `output_format: "markdown"` (JSON is metadata-only and carries no source
  bodies); checks the primary symbol, caller files, and body terms.
- `task_context` (3) — `get_task_context` for a bundle token-budget change,
  branch-agnostic decision queries, and incremental indexing; expected files
  curated in `src/` and `tests/`.
- `decisions_memory` (4) — `query_decisions` by full-text search, linked
  `symbol_id`, tag, and a second full-text query, against the four seeded
  decisions.

## Baseline at `trace-mcp@5602c1d6`

Single run on 2026-12-23, `darwin-arm64`, Node `v22.22.2`, exact `o200k_base`
tokens. TS index ready in 11.5 s; Rust index 1.9 s; 4/4 decisions approved on
both; 20/20 tasks `ok` on both.

| Group | ok/tasks | Evidence recall | Source grounded | Citation valid | P@k | MRR | p50 ms | p95 ms | Mean out tok | Total out tok |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| ts · overall | 20/20 | 96.3% | 100.0% | 100.0% | 81.7% | 91.7% | 8.3 | 79.3 | 5,030 | 100,609 |
| ts · find_symbol | 3/3 | 100.0% | 100.0% | 100.0% | — | — | 6.8 | 13.2 | 16,081 | 48,243 |
| ts · search_relevance | 4/4 | 100.0% | — | 100.0% | 63.3% | 83.3% | 4.7 | 10.3 | 366 | 1,465 |
| ts · explain_impact | 3/3 | 100.0% | — | 100.0% | — | — | 79.3 | 83.3 | 4,358 | 13,073 |
| ts · context_for_change | 3/3 | 100.0% | 100.0% | 100.0% | — | — | 4.1 | 5.3 | 4,292 | 12,875 |
| ts · task_context | 3/3 | 75.0% | — | 100.0% | — | — | 9.7 | 13.6 | 7,890 | 23,671 |
| ts · decisions_memory | 4/4 | 100.0% | — | 100.0% | 100.0% | 100.0% | 27.7 | 28.2 | 321 | 1,282 |
| rust · overall | 20/20 | 79.4% | 100.0% | 100.0% | 100.0% | 91.7% | 1.7 | 18.3 | 4,516 | 90,314 |
| rust · find_symbol | 3/3 | 100.0% | 100.0% | 100.0% | — | — | 0.7 | 2.5 | 16,075 | 48,226 |
| rust · search_relevance | 4/4 | 100.0% | — | 100.0% | 100.0% | 83.3% | 0.5 | 1.1 | 417 | 1,667 |
| rust · explain_impact | 3/3 | 60.0% | — | 100.0% | — | — | 18.3 | 19.2 | 2,260 | 6,779 |
| rust · context_for_change | 3/3 | 94.4% | 100.0% | 100.0% | — | — | 0.3 | 0.7 | 4,260 | 12,779 |
| rust · task_context | 3/3 | 8.3% | — | 100.0% | — | — | 4.2 | 5.1 | 6,558 | 19,673 |
| rust · decisions_memory | 4/4 | 100.0% | — | 100.0% | 100.0% | 100.0% | 1.9 | 2.5 | 298 | 1,190 |

## Known limits and what the baseline shows

- **One tree, one run.** Numbers are a deterministic scoring of a single run on
  one machine. Latencies are observations, not statistical estimates; TS index
  startup ranged 11.5–16.3 s across runs on this machine.
- **Rust `get_change_impact` gaps.** On this dataset Rust returns zero
  dependents for `estimateTokens` (all four direct importers are missed) and
  omits test-file callers from callers/impact (`resolveSymbolFlexible` test file,
  `get_context_bundle` caller list). TS returns all curated dependents.
- **Task-context corpus difference.** TS honors `.trace-mcp.json` include globs
  (`src`, `lib`, `tests`); Rust indexes the whole repository including `rust/`,
  so `get_task_context` surfaces rust/ files instead of the curated TS files
  (8.3% vs 75.0% evidence recall). This is an engine-input difference, not a
  scoring adjustment.
- **Search P@k definition.** Rust returns five members for `IndexingPipeline` /
  `DecisionStore`; TS returns the class plus non-member matches (P@k 33.3% /
  20.0%). Both rank the primary symbol first. The relevant set is deliberately
  narrow (primary + its methods).
- **Token dominance of `get_symbol`.** Returning a 3,000-line class body costs
  ~35k output tokens. The three `find_symbol` tasks account for 48.0% (TS) and
  53.4% (Rust) of all output tokens. `get_context_bundle` markdown renders
  function bodies without the `export` keyword, so bundle source terms use
  body-level substrings.
- **Citation validity is structural.** A 100% rate means every cited path
  exists in the snapshot; it does not prove the path is the right place to
  edit. Evidence recall checks literal expected items, not prose quality.
- **No daemon/remote path.** Servers run local-only stdio; daemon proxy and
  network latency are out of scope.
