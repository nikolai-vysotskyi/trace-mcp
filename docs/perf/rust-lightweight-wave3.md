---
layout: default
title: Rust lightweight runtime wave 3
permalink: /perf/rust-lightweight-wave3/
description: Internal working document. Release-profile, LTO, opt-level, allocator and codegen-unit evaluation for the Rust trace CLI, with measured before/after size, RSS, startup and CPU.
noindex: true
---

# Rust lightweight runtime wave 3

Measured 2026-12-23 on macOS (darwin arm64, Apple M5 Max, 18 cores), base
`4d755fe3`, `rustc 1.100.1`. Scope: release profile, allocator, feature
trimming and build settings for the `trace` CLI binary. Only
`rust/Cargo.toml` and `rust/crates/trace-cli/{Cargo.toml,src/main.rs}` were
candidates; parser/index/store/daemon sources were untouched.

**Adopted:** none. `[profile.release]` stays at the base settings: `lto = "thin"`,
`codegen-units = 1`, `opt-level = 3`, `strip = "symbols"` and default unwind
panics. Every candidate below was measured and reverted.

`panic = "abort"` was initially a size candidate (-2.30 MB / -3.75%) but was
rejected on review: the release binary runs the long-lived `serve-http` daemon
and native `serve` server (`rust/crates/trace-cli/src/main.rs`), where request,
reindex and bootstrap threads rely on unwinding for `Store::with_transaction` /
`with_savepoint` rollback, `with_bulk_fts` trigger recovery, RAII lock/daemon
cleanup and poisoned-mutex recovery (`trace-store`, `trace-daemon`). Abort turns
a single thread-local panic into a process-wide SIGABRT, dropping every MCP
client and reversing the server safety-net contract; the measured gain did not
justify that risk.

## Method

Because this machine runs other workers' builds (load average 25-45 during the
pass), every candidate was compared with an interleaved A/B harness: for each
round, baseline and variant ran back-to-back across all scenarios, then the
round was repeated (3 rounds, 15 startup samples per round). Reported pairs are
medians of that A/B run unless marked as snapshot. RSS is `getrusage` `ru_maxrss`
from `wait4(2)` (macOS bytes); serving RSS is `ps -o rss=` sampled mid-session;
CPU is child `ru_utime + ru_stime`. Wall clock is load-sensitive and is not
claimed as a win.

Corpora:

- **small**: 20 copies of `rust/fixtures/wp-l/shared-repo` (160 indexed files,
  840 symbols), same corpus as the conformance perf gate.
- **large**: tracked-file snapshot (`git archive 4d755fe3`) of this repository:
  3528 indexed files, 29,716 symbols, 34,326 edges.
- stdio server: JSON-RPC `initialize` → `tools/list` → 2 warm-up + 50 `search`
  calls; query `AuthService` on small, `index` on large.
- daemon: `serve-http` on an ephemeral loopback port, fresh home, auto-registers
  and indexes the corpus in-process; sampled after ready and after 1 s idle;
  peak from `wait4` after SIGTERM.

## Measured candidate (not adopted): `panic = "abort"`

Paired A/B medians (baseline `4d755fe3` vs `panic = "abort"` build), MB = 10^6 B.
The profile was reverted; the shipped binary is the baseline column.

| Metric | Baseline | Final | Delta |
|---|---:|---:|---:|
| Release binary size | 61,311,264 B (61.31 MB) | 59,012,896 B (59.01 MB) | **-2,298,368 B (-3.75%)** |
| `trace --version` startup (median / p90) | 5.42 / 6.01 ms | 5.33 / 5.57 ms | -0.10 ms (-1.8%), within noise |
| Cold index small — peak RSS | 19.25 MB | 18.86 MB | -0.39 MB (-2.0%) |
| Cold index small — wall / CPU | 114 / 145 ms | 113 / 146 ms | neutral |
| Cold index large — peak RSS | 195.53 MB | 197.41 MB | +1.88 MB (+1.0%), within noise |
| Cold index large — wall / CPU | 4.21 s / 7.01 s | 3.38 s / 6.43 s | load-sensitive, not claimed |
| stdio spawn-only RSS | 8.04 MB (snapshot) | 7.95 MB (snapshot) | -0.09 MB |
| stdio small — init latency | 13.6 ms | 8.1 ms | load-sensitive, not claimed |
| stdio small — serving RSS / peak | 11.35 / 11.39 MB | 11.26 / 11.27 MB | -0.09 / -0.12 MB (-0.8% / -1.0%) |
| stdio small — search p50 / p95 | 0.58 / 0.77 ms | 0.53 / 0.82 ms | within noise |
| stdio large — serving RSS / peak | 24.18 / 24.22 MB | 24.18 / 24.20 MB | neutral |
| stdio large — search p50 / p95 | 1.02 / 1.38 ms | 1.07 / 1.23 ms | within noise |
| daemon small — idle RSS / peak | 18.81 / 18.87 MB | 18.40 / 18.45 MB | -0.41 / -0.42 MB (-2.2%) |
| daemon large — idle / peak RSS | 188.12 / 200.38 MB | 183.19 / 195.44 MB | -4.93 / -4.94 MB (-2.6% / -2.5%) |

The candidate binary also passed the repo's perf gate (`cargo run -p
trace-conformance -- perf --rust-bin target/release/trace`): **PASS** — cold
159.40 ms (peak 19.91 MB), incremental 51.46 ms (peak 12.23 MB), query p50
0.80 ms / p95 1.03 ms, server RSS 10.72 MB / peak 10.73 MB, all thresholds
passed (including all speedup/RSS ratios against the TS baseline). The passing
gate is not sufficient for `panic = "abort"` because the test suite/profile does
not exercise the daemon's unwind/recovery paths under a release abort build.

The binary is dominated by linked tree-sitter grammar tables: the `__const`
section is ~45.9 MB of the ~59 MB binary (`trace-parse` grammar crates, not
owned here), so profile/allocator changes can only move the remaining ~13 MB
text plus headers/allocator.

## Rejected variants

Each was built and A/B-measured; all were reverted. MB = 10^6 B. The LTO,
opt-level, codegen-unit and allocator rows were measured on top of
`panic = "abort"` to compare build settings against the thin+abort baseline;
they were not adopted either.

| Variant | Binary | Key measured result | Verdict |
|---|---:|---|---|
| `panic = "abort"` | 59.01 MB (-2.30 MB, -3.75%) | startup 5.42 vs 5.33 ms; RSS deltas -0.4 to -4.9 MB on most scenarios, +1% on large index; daemon small idle 18.81 vs 18.40 MB | Rejected: abort drops all daemon clients on one thread panic, skipping unwind rollback/cleanup and the server safety-net contract |
| `lto = "fat"` (+ abort) | 58.41 MB (-0.60 MB vs thin) | index large CPU 7.25 vs 6.71 s; stdio large query p50 1.11 vs 0.64 ms; daemon small idle 19.25 vs 18.37 MB; startup 7.68 vs 5.63 ms (reversed A/B) | Rejected: 1% size win, consistent CPU/latency/RSS regressions, slower build |
| `opt-level = "s"` (+ abort) | 57.41 MB (-1.60 MB) | index large CPU 7.92 vs 7.41 s (+7%); daemon large ready 5.01 vs 3.91 s; index small CPU 0.196 vs 0.182 s | Rejected: runtime regression for size |
| `codegen-units = 16` (+ thin+abort) | 59.98 MB (+1.03 MB) | stdio small serving 11.39 vs 11.08 MB; daemon small idle 19.27 vs 18.92 MB; startup 5.22 vs 4.96 ms; index CPU noisy | Rejected: larger and no runtime win |
| `mimalloc` feature (+ abort) | 59.18 MB (+0.17 MB) | startup 8.82 vs 7.07 ms; small index peak 24.36 vs 18.73 MB; daemon small idle 25.25 vs 18.35 MB; index large peak 213.5 vs 198.8 MB; index large CPU 7.33 vs 7.68 s (-4.5%) | Rejected: large RSS regressions, startup slower |
| `tikv-jemallocator` feature (+ abort) | 59.39 MB (+0.38 MB) | small index peak 32.47 vs 18.46 MB; daemon small idle 31.24 vs 18.19 MB (+72%); query/latency neutral-worse | Rejected: large RSS regressions |

Allocator changes were only tried behind optional Cargo features and removed
together with their `Cargo.lock` entries, so the shipped default stays the
system allocator. tcmalloc was not evaluated (no first-class macOS crate; would
need a non-portable system library).

Other checked items, no change adopted:

- **Unused deps/features**: every direct `trace-cli` dependency is used
  (`sha2` launcher, `rusqlite` doctor/status/prune, `libc` paths/locks/process
  probes, `jsonc-parser`/`toml_edit`/`yaml-edit` client config editing).
  `default = []` already keeps the optional AI crate out. Trimming clap's
  default features was not adopted: it would change CLI error/help behavior
  (color, suggestions, error context) for a small slice of the non-const text.
- **Runtime knobs in `main.rs`**: no rayon pool or allocator cache lives in the
  CLI crate. Rayon thread count is configured in `trace-index`
  (`TRACE_INDEX_THREADS`/`TRACE_MCP_WORKERS`/`RAYON_NUM_THREADS`, default
  `min(available_parallelism, 8)`); SQLite `cache_size`/`mmap_size` live in
  `trace-store`. Neither is owned by this change.

## Risks and rollback

- No production setting changed: `[profile.release]` is identical to the base
  commit (`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`, default
  unwind panics). No rollback is required.
- `panic = "abort"` must not be re-enabled while `trace` serves long-lived
  daemon/MCP threads: unwinding is load-bearing for transaction rollback,
  trigger recovery, RAII cleanup and poisoned-mutex recovery. Rollback if ever
  reintroduced is a one-line removal from `[profile.release]`.
- Allocator experiments were only tried behind optional Cargo features and
  removed with their `Cargo.lock` entries; `rust/Cargo.lock` is unchanged from
  the base commit.

## Verification

- `cargo fmt --check` — pass
- `cargo clippy --workspace --all-targets -- -D warnings` — pass
- `cargo test --workspace` — pass
- `biome ci` (Biome 2.6.9 via `pnpm dlx`) — pass (exit 0; repo config schema
  warning only)
- `cargo run -p trace-conformance -- perf --rust-bin target/release/trace` —
  PASS, all thresholds
