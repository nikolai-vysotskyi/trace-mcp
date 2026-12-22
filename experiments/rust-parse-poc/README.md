# Rust parse + SQLite/FTS5 PoC (trace-mcp rewrite spike)

Standalone throwaway crate that measures what a native Rust pipeline buys on the
**parsing + symbol extraction + SQLite/FTS5 persistence** slice of trace-mcp.
It does **not** touch `rust/` (owned by the lead worker) and is not production
code: no framework plugins, no edges/resolution, no LSP/SCIP, no embeddings.

Measured: 2026-12-22, Apple M5 Max (18 logical CPUs, 128 GiB RAM), macOS 27.2
(Darwin 27.2.0 arm64), `rustc 1.100.1` / `cargo 1.100.1`, Node v22.22.2 for the
benchmark harness.

## What it does

- Walks a corpus recursively for `.ts`, `.tsx`, `.js`/`.jsx`/`.mjs`/`.cjs`, `.php`.
- Parses with native tree-sitter grammars:
  `tree-sitter 0.27.3`, `tree-sitter-typescript 0.23.2`,
  `tree-sitter-javascript 0.25.0`, `tree-sitter-php 0.25.2`.
- Extracts functions, classes (plus PHP interface/trait/enum), and methods;
  SHA-256 content hash per file; fqn/parent tracking; source line/byte spans and
  first-line signature.
- Persists to SQLite (`rusqlite 0.44.0` bundled, runtime `SQLite 3.55.0`) with a
  trace-mcp-shaped schema:
  `files`, `symbols`, and external-content `symbols_fts` FTS5
  (`name, fqn, signature, summary`, `content='symbols'`) kept in sync by
  `symbols_ai` / `symbols_ad` / `symbols_au` triggers.
  PRAGMAs: `journal_mode=WAL`, `synchronous=NORMAL`, `temp_store=MEMORY`,
  `cache_size=-65536` (64 MiB), `foreign_keys=ON`.
- Single-threaded, one transaction per cold index / incremental update.

Modes:

```bash
# cold full rebuild (drops/recreates schema, one transaction)
./target/release/rust-parse-poc index --corpus DIR --db FILE [--json OUT]

# targeted 1-file update (hash compare, parse/extract/replace symbols if changed)
./target/release/rust-parse-poc incremental --corpus DIR --db FILE --file REL_OR_ABS [--json OUT]

# full-corpus hash-gate scan (what a watcher pays if it re-hashes everything)
./target/release/rust-parse-poc sync --corpus DIR --db FILE [--json OUT]
```

## Reproduce

```bash
cd experiments/rust-parse-poc
~/.cargo/bin/cargo build --release
node scripts/bench.mjs              # writes results/measurements.json + results/summary.md
```

`scripts/bench.mjs` builds a deterministic 300-file corpus with
`scripts/make-corpus.sh`: 150 `.ts` from `src/`, 40 `.ts`/`.tsx` from
`tests/fixtures/`, 60 `.php` from `tests/fixtures/`, 50 `.js`/`.mjs` from the
repo (mostly `scripts/`). Corpus manifest digest
(`sha256(corpus.sha256)`): `652024c08dd65aac173d5d59a94551645552ecca6f266b8d2daf37bd21b9075f`.
It then runs 5 cold indexes on fresh DBs, 5 targeted 1-file increments (appending
one unique TS function each time), 1 no-op incremental, 3 sync-0/3 sync-1 runs,
and (secondary) 3 cold indexes over all 1115 `src/**/*.ts` files. Peak RSS is
`getrusage(RUSAGE_SELF).ru_maxrss` (bytes on macOS), cross-checked against
`/usr/bin/time -l` (identical value in the recorded run).

## Results (median; full data in `results/measurements.json`)

300-file mixed corpus: 2,041,927 bytes, 1,548 symbols
(class 90, function 1058, method 400), 3 TS files with grammar ERROR nodes,
4 `symbol_id` collisions (disambiguated with `@line`).

| Cold index stage | Median ms | Share of internal total |
|---|---:|---:|
| Discovery (walk + ext filter) | 3.98 | 3.3% |
| Schema create | 0.67 | 0.6% |
| Read files | 6.16 | 5.1% |
| SHA-256 | 0.71 | 0.6% |
| tree-sitter parse | 77.18 | 63.7% |
| Symbol extraction (AST walk) | 10.98 | 9.1% |
| SQLite persist incl. FTS triggers | 14.81 | 12.2% |
| Commit | 0.81 | 0.7% |
| **Internal total (through commit)** | **121.24** | 100% |
| Checkpoint (after timing) | 1.02 | — |

- Cold local throughput: **~2,474 files/s**, **0.404 ms/file** (single-thread).
- External process wall (node spawn): median **126.21 ms** (min 123.88 ms);
  the first run after a rebuild showed a 493 ms cold-start outlier (Gatekeeper /
  first launch), while its internal total was 137.48 ms.
- Peak RSS cold: **12.4 MB** (`12,992,512` bytes median).
- DB size after `wal_checkpoint(TRUNCATE)`: **692,224 bytes (676 KiB)** = 0.34×
  source bytes; 1,548 FTS rows; `PRAGMA quick_check` = `ok`; FTS `MATCH` probe
  hits a real symbol.
- Transaction WAL before checkpoint: 766,352 bytes.

Secondary all-`src/**/*.ts` (1115 files, 11,670,524 bytes, 7,532 symbols,
13 grammar-error files) cold: **638.27 ms** median (~1,747 files/s,
0.572 ms/file), parse 434.39 ms, extract 60.66 ms, persist 74.94 ms, peak RSS
**15.6 MB**, DB **3,121,152 bytes (3.0 MiB)**.

Incremental (warm DB, target
`src/indexer/plugins/integration/framework/laravel/migrations.ts`, 6,836 bytes):

| Mode | Internal total | Process wall | Peak RSS | Notes |
|---|---:|---:|---:|---|
| Targeted 1-file update | **1.76 ms** | 5.58 ms | 6.4 MB | parse 0.41, persist 0.50, commit 0.20 |
| No-op targeted update | 0.44 ms | — | — | hash unchanged, no parse/write |
| Full-corpus sync, 0 changed | 9.29 ms | 12.83 ms | 5.8 MB | scan read 4.32, scan hash 0.70 |
| Full-corpus sync, 1 changed | 11.88 ms | 16.15 ms | 7.3 MB | discovery 4.10, parse 0.47, persist 0.78 |

PHP and JS one-shot incremental probes also succeeded (total 0.95 ms / 1.58 ms).

## Compared with the Node baseline (`docs/perf/index-throughput.md`)

Baseline fixture: 1903 files at `fc47c10f`, M-series Mac, 18 logical CPUs,
Node v22.22.3 (2026-09-05/17). Node benchmark was not re-run here because
`node_modules` is absent in this worktree; compare per-file, not absolutes.

| Metric | Node baseline | Rust PoC | Note |
|---|---:|---:|---|
| Cold, production 8-worker pool | 3051 ms / 1903 files (**624 files/s, 1.60 ms/file**) | 121.24 ms / 300 files (**2,474 files/s, 0.404 ms/file**) | ~3.97× per-file; Rust single-thread vs Node 8-worker full pipeline |
| Cold, single-threaded | 7783 ms / 1903 files (244 files/s, 4.09 ms/file) | same | ~10.1× per-file |
| Parse only, single-thread | 2293 ms / 3506 calls (~0.65 ms/call, ~1.20 ms/file) | 77.18 ms / 300 files (~0.257 ms/file) | ~4.7× per-file; different corpus size (avg 6.8 KB here) |
| Peak RSS, cold | 1168 MB pooled / 694 MB single-thread | 12.4 MB (300-file) / 15.6 MB (1115-file) | ~94× / ~56× lower; Node includes WASM grammars, workers, plugins |
| Incremental 1 file | 160–377 ms depending on revision (JSON run: 326.7 ms; edge stage 185.3 ms) | 1.76 ms internal / 5.58 ms process wall | Rust has no edge resolution or plugin work; Node's extract+persist alone was 2.3+1.1 ms |

Secondary Rust 1115-file `src` run: 0.572 ms/file → ~2.8× faster per file than
Node's pooled full pipeline and ~7.1× vs its single-threaded run.

## Limitations / honest scope

- **Scope mismatch is the headline caveat.** Node's baseline covers framework
  plugins (87 integrations), edge resolution, content-hash gate scaffolding, worker
  IPC, etc.; Rust measures only parse + minimal extraction + SQLite/FTS5 writes.
  The ~4× cold gap is therefore an upper bound on what a Rust rewrite buys if it
  also has to port the full pipeline; the low-level floor (parse 63.7% of Rust
  time, SQLite+FTS ~13%) is what a native implementation would start from.
- **Incremental comparison is not like-for-like:** Node's 1-file path spent
  ~185 ms in edge resolution in the recorded JSON run; Rust resolves no edges.
  Node's non-edge extract+persist for 1 file was ~3.4 ms in that run.
- **Minimal extractor:** functions (incl. TS/JS arrow/function assigned to
  variables), classes, methods, PHP class-like kinds; no TS interfaces/types,
  properties, imports, calls, routes, components, complexity metrics, parents
  beyond pre-order scope, or annotations. 3/300 corpus files (13/1115 full-src)
  had tree-sitter ERROR nodes; parsing continued and partial symbols were kept.
- **Single-threaded** (no pool/rayon), no incremental tree reparse/cache; each
  incremental re-parses the changed file from scratch.
- **Corpus differs from the Node fixture**: 300 deterministic sampled files
  (2.04 MB, mostly small fixtures for PHP/TSX) and a 1115 TS-only secondary run;
  per-file normalization is approximate and file-size distributions differ.
- **Warm OS page cache** after the first run (median of 5; first external launch
  outlier noted). One sample per config in the Node baseline; Rust n=5/5/3.
- **DB size baseline** for Node is not recorded in `docs/perf`, so only Rust DB
  sizes are reported. WAL is checkpointed before sizing; `-shm` (32 KiB) is
  transient.
- **Dependencies:** crates.io was reachable (sparse index + cargo fetch OK).
  `rusqlite 0.44.0` no longer has an `fts5` feature; `bundled` includes FTS5
  (verified by creating the virtual table and running `MATCH`). Bundled SQLite
  reports 3.55.0.

## Files

- `src/main.rs` — CLI + parser/extractor + SQLite writer.
- `Cargo.toml`, `Cargo.lock` — exact dependency versions.
- `scripts/make-corpus.sh` — deterministic 300-file corpus builder.
- `scripts/bench.mjs` — cold/incremental/sync/full-src benchmark harness.
- `results/measurements.json`, `results/summary.md` — recorded run (2026-12-22).
