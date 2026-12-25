# trace-conformance (WP-L)

Conformance harness for the trace-mcp Rust rewrite. It sits beside the workspace
crates (package `trace-conformance`, workspace member) and contains **no
production code**: only fixtures, a replay/differential driver and perf gates.

| Deliverable | Where | What it does |
|---|---|---|
| Golden wire replay | `src/replay.rs`, `src/wire.rs` | Feeds every recorded TS MCP request from `rust/fixtures/wp-l/golden-mcp-wire.jsonl` to the Rust `trace serve --stdio` binary on the extracted golden fixture project, normalizes responses and compares them to the recorded TS responses and `tools/list` schemas. |
| Differential runner | `src/differential.rs` | Runs the same MCP session (`initialize` → `tools/list` → 8-call matrix) against the TS reference server and the Rust binary on `rust/fixtures/wp-l/shared-repo`, or compares Rust to the recorded TS responses offline. Strips volatile fields/absolute paths and reports outcome/schema/value divergence. |
| Perf gate | `src/perf.rs` | Generates a corpus from `shared-repo` copies and measures cold index, incremental index (1 changed file), query p50/p95, peak RSS via `getrusage` `ru_maxrss` for index/server runs, and post-query server RSS for Rust vs the TS baseline, evaluating thresholds in `rust/fixtures/contracts/conformance_perf_gate.json`. |
| Daemon REST/SSE differential | `src/daemon_diff.rs` | Boots the Rust `trace serve-http` binary in a temp workspace seeded from `rust/fixtures/contracts/daemon_rest/manifest.json` (seed SQL via `rusqlite` + corpus files), replays the 81 captured TS REST/SSE requests over raw HTTP/1.1, normalizes volatile fields and gates implemented routes against the goldens. Unimplemented routes returning the empty `404` fallthrough are reported as `expected_missing` gaps (not failures); documented post-MVP partials (events progress shape, `DELETE /api/projects` counts, subprojects topology store init) are `expected_gap` with explicit diff-path allowances. `--fail-on-gaps` makes gaps fail the gate. |
| Baselines/contracts | `rust/fixtures/contracts/conformance_*.json` | Reviewable snapshots of the current gap surface (unsupported tools, per-exchange classifications, diff paths, Rust response hashes) and perf thresholds. |
| CI | `.github/workflows/rust.yml` → `cargo test --workspace` | The Rust CI job runs the conformance tests (replay, recorded differential, perf smoke, daemon REST contract); the commands below produce JSON reports on demand. |

Fixture provenance is documented in
[`rust/fixtures/wp-l/README.md`](../fixtures/wp-l/README.md). Inputs come from
the capture artifacts `trace-mcp-27` (golden wire/schemas/fixture project) and
`trace-mcp-17` (`server-contract.json`).

## Quick start

From `rust/` (the Cargo workspace). Build the workspace first after Rust
changes so the `trace` binary used by the harness is current (`cargo build
--workspace`; the CI job does this before tests):

```bash
cargo build --workspace
cargo test -p trace-conformance            # unit + replay + recorded differential + perf smoke + daemon REST
cargo run -p trace-conformance -- replay   # replay golden wire, compare baseline
cargo run -p trace-conformance -- differential
cargo run -p trace-conformance -- perf
cargo run -p trace-conformance -- daemon-rest   # REST/SSE contract gate against TS goldens
```

The binary is resolved in this order: `--rust-bin`, `$TRACE_BIN`,
`target/debug/trace`, `target/release/trace`, otherwise `cargo build -p
trace-cli` is invoked. Perf gates use a release-first resolver instead:
`--rust-bin`, `$TRACE_BIN`, `target/release/trace`, otherwise `cargo build
--release -p trace-cli`; perf never automatically selects a debug binary
because unoptimized timings are misleading. The TS CLI is resolved from
`--ts-cli`, `$TRACE_TS_CLI`, `dist/cli.js`, or the macOS app bundle
(`~/Applications/trace-mcp.app/Contents/Resources/server/dist/cli.js`).

Useful flags:

```bash
# Replay: write a full JSON report / refresh the baseline after intentional changes
cargo run -p trace-conformance -- replay --report target/conformance/replay-report.json
cargo run -p trace-conformance -- replay --update-baseline
cargo run -p trace-conformance -- replay --fail-on-gaps   # future strict mode

# Differential: live TS run + record its responses; offline run from the recording
cargo run -p trace-conformance -- differential \
  --record fixtures/wp-l/shared-repo-ts-recorded.json --update-baseline
cargo run -p trace-conformance -- differential \
  --recorded fixtures/wp-l/shared-repo-ts-recorded.json
cargo run -p trace-conformance -- differential --require-ts --fail-on-divergence

# Perf: TS live baseline ratios; override corpus size/runs for quick local loops
# Release gate: build the optimized binary once and measure it (recommended)
cargo build --release -p trace-cli
cargo run -p trace-conformance -- perf \
  --rust-bin target/release/trace --require-ts \
  --report target/conformance/perf-report.json
# `perf` defaults to the release resolver (auto-builds release if missing)
cargo run -p trace-conformance -- perf --require-ts
cargo run -p trace-conformance -- perf --report target/conformance/perf-report.json
cargo run -p trace-conformance -- perf --runs 1 --corpus-copies 4

# Daemon REST/SSE contract: report, strict mode, custom fixture/binary
cargo run -p trace-conformance -- daemon-rest
cargo run -p trace-conformance -- daemon-rest --report target/conformance/daemon-rest-report.json
cargo run -p trace-conformance -- daemon-rest --fail-on-gaps
cargo run -p trace-conformance -- daemon-rest --goldens fixtures/contracts/daemon_rest
```

From the repository root the equivalent commands are:

```bash
cargo build --manifest-path rust/Cargo.toml --release -p trace-cli
cargo run --manifest-path rust/Cargo.toml -p trace-conformance -- perf \
  --rust-bin rust/target/release/trace --require-ts \
  --report target/conformance/perf-report.json
```

`UPDATE_CONTRACTS=1 cargo test -p trace-conformance` rewrites the replay and
differential baselines from the current run (only for intentional changes —
review the diff before committing). Baseline and recorded-fixture JSON are
committed Biome-formatted; after refreshing them run
`pnpm exec biome format --write rust/fixtures/contracts/conformance_*.json rust/fixtures/wp-l/*.json`
so the repo `biome ci` job stays green.

When `differential` finds no live TS CLI and no `--recorded` path, the CLI
falls back to the committed `shared-repo-ts-recorded.json`; a library caller
gets `DifferentialOutcome::Skipped` unless `--require-ts` is set.

## Daemon REST/SSE contract (`daemon-rest`)

`cargo run -p trace-conformance -- daemon-rest` is the differential gate for
the `trace serve-http` REST/SSE API (see
`docs/rust-daemon-api-contract.md` for the full route contract). The
reference goldens are captured from the TypeScript daemon into
`rust/fixtures/contracts/daemon_rest/` (`manifest.json` + 21 family files,
81 requests over 69 route patterns) by:

```bash
# from the repository root (needs a prior `pnpm build`)
pnpm exec tsx scripts/capture-daemon-rest-contracts.ts
pnpm exec biome format --write rust/fixtures/contracts/daemon_rest
```

`--out` only replaces the committed fixtures root or a directory inside it, a
directory strictly inside the OS temp dir (never the temp root itself), a
not-yet-existing path, or a previous capture dir with its `manifest.json`
sentinel; other existing targets are refused before capture.

The manifest is self-contained: `seed.files` (corpus manifests/pack bodies)
and `seed.databases` (full SQL for `decisions.db`, `activity.db`, `chat.db`)
are substituted with the harness temp paths and replayed via `rusqlite`
before the Rust daemon boots. Every request in `manifest.sequence` is sent
over raw `std::net::TcpStream` HTTP/1.1 (`Connection: close`, chunked SSE read
until the expected number of `data:` events) and compared with the golden
status, contract headers, content type and normalized body. After reading the
expected SSE events the client sends FIN and waits (bounded) for the daemon to
end the stream — mirroring the capture's `AbortController` teardown so later
reads such as `/debug/memory` `caches.sseConnections` stay deterministic.

Gate outcomes per request:

- `matched` — equals the golden after normalization.
- `expected_missing` — route not in `IMPLEMENTED_ROUTES` and the Rust daemon
  answered the empty `404` fallthrough; reported in the known-gaps list, not a
  failure (TS routes whose own golden is `404`/`400` are included).
- `expected_gap` — implemented route diverging only inside the documented
  `KNOWN_PARTIAL_GAPS` diff-path allowances (`GET /api/events` progress shape;
  `DELETE /api/projects` topology/deleted-file counts;
  `GET`/`DELETE /api/projects/subprojects` topology store initialization).
- `failed` — any other divergence on an implemented route; fails the gate.

The normalization rules mirror the capture script: temp path tokens (raw and
URI-encoded, in keys too), ISO timestamps and UUIDs, timestamp-key values
(`0`/`"0"`/`null` preserved), top-level `version` values (`<VERSION>`),
volatile numeric keys, all numbers directly
under `heap`, and 4-decimal float quantization. Unlike `replay`/`differential`
there is no committed baseline snapshot: the TS goldens are the contract.
`--fail-on-gaps` turns the remaining `expected_missing`/`expected_gap`
requests into a gate failure.

Current status (reference slice 3.48.1, after the projects-extras API): **PASS
— 81 requests: 23 matched, 53 expected-missing, 5 expected-gap, 0 failed.**

## What is normalized

`normalize.rs` removes TS-side enrichment/volatile fields recursively before
comparison and hashing:
`_freshness`, `_meta`, `_hints`, `_warnings`, `_budget_warning`,
`_budget_level`, `_dedup`, `_duplicate_warning`, `_optimization_hint`,
`stale_on_branch`, `timing_ms`, `duration_ms`, `durationMs`, `elapsed_ms`.
Absolute project/DB paths are replaced with `<PROJECT_ROOT>` / `<DB_PATH>`.
Everything else is diffed structurally (`added`, `removed`, `changed`,
`type_changed`, `length_changed`) with JSON-pointer paths. Tool payloads are
parsed out of `content[0].text` before diffing; JSON-RPC envelopes, outcome
(`success` / `tool_error` / `protocol_error`) and error codes are checked
separately.

Baselines contain stable diff signatures (`added:/items/0/fqn`), counts, and a
SHA-256 of the canonical normalized Rust outcome/payload per exchange, so a
behavioral regression fails the baseline comparison even when the set of diff
paths is unchanged. No temp paths, timings or machine identifiers are stored.

## Current status (Rust slice `3.48.1`)

Replay passes with zero hard failures and **clearly reports the current
unsupported surface**:

- Rust advertises 3 tools: `get_outline`, `get_symbol`, `search`.
- **53 tools** present in the golden standard `tools/list` (56 tools) are
  reported as unsupported, e.g. `find_usages`, `get_change_impact`,
  `get_changed_symbols`, `get_context_bundle`, `get_task_context`, `batch`,
  `load_tools`, `get_index_health`, `get_project_map`, `get_call_graph`, ...
- All 6 golden sessions are replayed (66 records): HTTP is replayed over stdio
  because the Rust daemon is not ported; non-`standard` presets (`minimal` 29
  tools, `router` 10 tools) are flagged `preset_not_implemented`.
- Known payload/schema gaps are reported as categorized gaps rather than
  failures: initialize capabilities/instructions, tool schema description/enum
  differences, missing annotations/`_meta`, preset ordering, additive Rust
  fields (`fqn`, `summary`), signature/source `export` prefix differences,
  search ranking/`search_mode`/`mode` differences, lowercase error codes and
  error envelope differences, HTTP-vs-stdio unknown-tool error envelopes.
- Golden fixture project: Rust now indexes all 15 TS/PHP/Python files (56
  symbols, 46 edges after WP-B1/WP-B4); only `package.json` remains
  unsupported. TS indexes 19 files / 61 symbols.
- Differential on `shared-repo` (8 calls): all outcomes match (6 success,
  2 tool-error); all 8 calls report payload parity gaps (search ranking,
  outline/symbol fields/signatures, error payload format) documented in the
  baseline.
- Perf gate thresholds follow the migration research acceptance gate:
  cold/incremental ≥1.5× (target 2×), query p50 ≥1.0×, server post-query RSS
  ratio ≤0.5, and server peak RSS ratio ≤0.5 with matching 128 MB absolute
  caps (peak thresholds added alongside the unchanged existing thresholds).
  On the dev MacBook (20 copies / 161 files, 3 runs): Rust cold ~100 ms vs TS
  ~724 ms (7.3×), incremental ~25 ms vs ~353 ms (14.1×), query p50 ~0.43 ms
  vs ~0.94 ms (2.2×), cold peak RSS ~20 MB vs ~589 MB, incremental peak
  ~12 MB vs ~193 MB, server post-query RSS ~10.3 MB vs ~194 MB (0.053 ratio),
  server peak RSS ~10.3 MB vs ~194 MB. CI without the TS CLI still enforces
  absolute budgets (including `server_peak_rss_max_mb`) and reports ratio
  checks as skipped. See `docs/perf/rust-memory.md` for the memory audit.

## Current contract/decision gaps

These are visible in the reports/baselines and need a decision or later WP:

1. **Presets / deferred tools / `load_tools`** are not implemented in Rust
   (WP-G): golden `minimal`/`router` `tools/list` and disabled-tool calls cannot
   match until presets exist. `tool_not_in_golden_fixture` in preset sessions is
   the Rust slice advertising its 3 tools where the router preset advertises
   only meta-tools.
2. **Tool schemas/descriptions intentionally differ in the slice** (slice notes
   added, `detail_level` enum `minimal|medium|full` vs `minimal|default|full`,
   output_format enum order) and annotations/`_meta` are not emitted. WP-F/G
   should converge them; replay baseline will drift and must be refreshed.
3. **Search payload parity** (WP-D): bm25-only ranking, `search_mode:"single"`
   vs TS `"fts"` plus `"mode"`, Rust adds `fqn`/`summary`, lacks `_meta`/`_hints`.
4. **Outline/symbol signatures & source**: Rust parser/serializer omits the
   `export` modifier in `signature`/`source` and adds `fqn`/`summary` fields
   (TS `get_symbol` has no `fqn`). WP-C/parser work.
5. **Error payloads**: Rust uses lowercase codes (`not_found`,
   `invalid_input`) and structured `{error:{code,message}}`; TS golden uses
   uppercase `NOT_FOUND` plus `projectRoot`/`reason`/`help`, and validation
   errors arrive as plain `MCP error -32602: ...` strings. HTTP transport turns
   unknown-tool errors into `isError` results while Rust stdio returns JSON-RPC
   `-32602` (expected transport difference, tracked as `http_error_envelope_diff`).
6. **Golden fixture includes Python** (5 files), parsed since WP-B1, plus PHP
   extras from WP-B4; gap categories/baseline reflect the parser symbols
   (56 vs TS 61 symbols). Remaining language differences are WP-B/parser
   coverage.
7. **Perf numbers are machine-dependent**; ratio gates require a live TS CLI
   (`--require-ts` to enforce in a dedicated job). The committed thresholds are
   contract, not a recorded machine baseline.

## Layout

```
conformance/
  Cargo.toml
  README.md
  src/
    main.rs           # trace-conformance {replay,differential,perf,daemon-rest}
    lib.rs
    paths.rs          # workspace paths, binary/TS CLI resolution, temp dirs, process/time helpers
    normalize.rs      # volatile stripping, path placeholders, JSON diff, canonical hashing
    response.rs       # envelope checks + tool payload/outcome analysis
    wire.rs           # golden-mcp-wire.jsonl parser/session grouper
    mcp.rs            # async-reader MCP stdio client with timeouts
    replay.rs         # golden replay engine + report/baseline
    differential.rs   # TS-vs-Rust live/recorded runner + report/baseline
    perf.rs           # corpus generator, timing/RSS measurement, threshold evaluation
    daemon_diff.rs    # serve-http REST/SSE contract differential gate (raw TCP client, seed replay, normalizer)
  tests/
    replay_golden.rs
    differential_recorded.rs
    perf_gate.rs
    daemon_diff.rs
```
