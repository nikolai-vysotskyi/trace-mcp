---
layout: default
title: Rust PGO wave 4 study
permalink: /perf/rust-pgo-wave4/
description: Internal working document. Profile-guided optimization study for the Rust trace CLI with measured paired A/B CPU, latency, RSS and binary size on macOS arm64.
noindex: true
---

# Rust PGO wave 4 study

Measured 2026-12-23 on macOS (darwin 27.2 arm64, Apple M5 Max, 18 cores),
base `7466162a`, `rustc 1.100.1` (LLVM 23.1.5), `cargo 1.100.1`, and
`llvm-profdata` from `rustup component add llvm-tools-preview`
(`LLVM 23.1.5-rust-1.100.1-stable`). Scope: profile-guided optimization (PGO)
for the release `trace` CLI binary. Only a new study harness
`rust/scripts/pgo-rust.py` and this document were added; production Rust
source, `rust/Cargo.toml`, `[profile.release]`, CI workflows, and conformance
were not changed.

**Adopted:** none. PGO reduced total binary size by 0.89% (text by 4.75%) and
peak RSS by 6-8% consistently in both measurement passes, but the CPU/wall
signal was small and load-sensitive (primary pass neutral-to-worse; a second
pass showed 0.7-6.2% lower CPU), and per-target training would roughly double
release build time across three release targets. The measured gain does not
justify the release-pipeline complexity below. `[profile.release]` stays at
`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`.

## Method

- **Toolchain**: `rustup component add llvm-tools-preview` installs the
  matching `llvm-profdata` under rustc's sysroot
  (`lib/rustlib/<host>/bin/llvm-profdata`). The Xcode toolchain's
  `llvm-profdata` is LLVM 21.0.0 and cannot merge rustc 1.100.1's LLVM 23 raw
  profile: it fails with `raw profile version mismatch: Profile uses raw
  profile format version = 11; expected version = 10`. The harness refuses a
  major-version mismatch instead of silently degrading.
- **Builds**: three isolated `CARGO_TARGET_DIR`s under
  `rust/target/pgo-study`:
  1. baseline: `cargo build --release --locked -p trace-cli`
  2. instrumented: same with `RUSTFLAGS="-Cprofile-generate=<raw dir>"`
  3. profile-use: same with `RUSTFLAGS="-Cprofile-use=<merged profile>"`
  Every build keeps the repository's default release profile (`thin` LTO,
  `codegen-units = 1`, `strip = "symbols"`).
- **Corpus**: 20 copies of `rust/fixtures/wp-l/shared-repo` plus a root
  `package.json`: 161 files, the same generated corpus as the conformance perf
  gate.
- **Training workload** (instrumented binary, 2 rounds): per round, one cold
  `trace index <corpus> --db <db> --json`, one `--force` reindex on the same
  DB, one MCP `serve --stdio` session with 50 `search` calls, and one session
  with 10 `get_task_context` calls after 2 warm-ups. It emitted 38 `.profraw`
  files (15.81 MB), merged to an 11.60 MB profile with 31,885 functions /
  475,415 blocks / 54,667,230 total counts (`llvm-profdata show`). The harness
  names merged profiles by content digest so Cargo does not reuse a build with
  a stale profile path.
- **Measurement**: 5 interleaved paired rounds (baseline vs profile-use; order
  alternated each round). Per variant per round: fresh-DB cold index (no
  arguments beyond the corpus and `--db`), then `--force` index on the same
  DB, then fresh MCP stdio sessions for 100 `search` calls and 25
  `get_task_context` calls (2 warm-ups, four rotating queries/tasks). CPU is
  child `ru_utime + ru_stime` via `wait4(2)`; peak RSS is `ru_maxrss`
  (macOS bytes); MCP wall is the measured call loop; p50/p95 pool all call
  samples across rounds. The machine is shared with other workers (load
  average rose to ~50 during the pass), so wall clock and tail latency are
  load-sensitive; CPU and RSS are the more stable metrics.
- **Replication**: an additional 10 interleaved paired rounds on the same
  binaries and workload (load average 46-52) was run with the same harness
  measurement functions to separate PGO effects from machine noise.

## Measured results

### Primary 5-round paired A/B (medians; MB = 10^6 bytes)

| Metric | Baseline | PGO | Delta |
|---|---:|---:|---:|
| Release binary size | 61,597,952 B (61.60 MB) | 61,051,936 B (61.05 MB) | **-546,016 B (-0.89%)** |
| Cold index — wall | 197.14 ms | 206.56 ms | +4.78% |
| Cold index — CPU | 153.72 ms | 157.55 ms | +2.49% |
| Cold index — peak RSS | 17.96 MB | 16.47 MB | **-1.49 MB (-8.30%)** |
| Force index — wall | 108.53 ms | 117.25 ms | +8.03% |
| Force index — CPU | 110.17 ms | 111.40 ms | +1.12% |
| Force index — peak RSS | 16.50 MB | 15.19 MB | **-1.31 MB (-7.94%)** |
| MCP search loop — wall | 118.67 ms | 123.06 ms | +3.69% |
| MCP search — server CPU | 74.11 ms | 72.78 ms | -1.79% |
| MCP search — peak RSS | 11.37 MB | 10.52 MB | **-0.85 MB (-7.49%)** |
| MCP search — call p50 / p95 | 0.874 / 4.054 ms | 0.913 / 4.117 ms | +4.48% / +1.56% |
| MCP task loop — wall | 52.72 ms | 66.03 ms | +25.25% |
| MCP task — server CPU | 50.10 ms | 51.75 ms | +3.29% |
| MCP task — peak RSS | 11.81 MB | 11.12 MB | **-0.69 MB (-5.83%)** |
| MCP task — call p50 / p95 | 1.851 / 4.459 ms | 2.006 / 8.862 ms | +8.37% / +98.73% |

The primary pass showed no CPU win and an alarming `get_task_context` p95
(+98.7%), driven by a handful of outliers in later PGO rounds (single task
calls up to 21.6 ms vs 6.8 ms baseline; round p95s varied 2.47-10.92 ms in
PGO and 2.48-10.92 ms in baseline). Wall and tail latency on this shared
machine are not reliable at this sample size, so the pass was repeated.

### Replication 10-round paired A/B (medians; load average 46-52)

| Metric | Baseline | PGO | Delta |
|---|---:|---:|---:|
| Cold index — CPU | 147.63 ms | 146.58 ms | -0.71% |
| Force index — CPU | 112.28 ms | 108.50 ms | -3.37% |
| MCP search — server CPU | 70.23 ms | 66.59 ms | -5.18% |
| MCP task — server CPU | 50.75 ms | 47.59 ms | -6.23% |
| Cold / force index — peak RSS | 17.99 / 16.50 MB | 16.65 / 15.31 MB | -7.45% / -7.21% |
| MCP search / task — peak RSS | 11.33 / 11.77 MB | 10.52 / 11.05 MB | -7.15% / -6.12% |
| MCP search — call p50 / p95 | 0.811 / 3.346 ms | 0.769 / 2.780 ms | -5.18% / -16.92% |
| MCP task — call p50 / p95 | 2.089 / 6.513 ms | 1.760 / 4.318 ms | -15.75% / -33.70% |
| Cold / force index — wall | 160.58 / 107.16 ms | 185.75 / 107.05 ms | +15.70% / -0.10% |
| MCP search / task — loop wall | 123.34 / 55.51 ms | 109.18 / 46.91 ms | -11.48% / -15.49% |

The replication reverses the latency signs and shows a modest CPU edge, while
RSS remains 6-7% lower in every scenario. Combined reading: the reliable PGO
effect is size/RSS (text smaller, fewer touched text pages), with a small,
load-sensitive CPU change between roughly neutral and -6%; wall clock and
tail latency are dominated by shared-machine load. The index hot path is
mostly linked C (tree-sitter grammars and bundled SQLite compiled via `cc`,
not rustc PGO); the Rust text section is only ~12.9 MB of the ~61.6 MB binary
and the `__const` grammar tables are ~45.9 MB.

### Size, profile and reproducibility details

- Instrumented binary: 75,140,720 B (+13.54 MB, +22.0% vs baseline) with
  profiling runtime/counters. It is a build-only artifact and writes
  `default_%m_%p.profraw` files (or `LLVM_PROFILE_FILE`) when run.
- Profile-use binary sections: `__TEXT,__text` 12,959,848 B -> 12,343,972 B
  (**-615,876 B, -4.75%**); `__TEXT,__const` 45,931,620 B -> 45,926,500 B;
  other sections grew ~44 KB; total file -546,016 B.
  Profile-use build emitted no profile warnings in the build log.
- Build time on this machine: baseline 126.9 s, instrumented 120.0 s,
  profile-use 128.0 s (~2x one release build plus training for a PGO release).
- **Reproducibility**: a second profile-use build from the same merged profile
  in a separate target directory produced the same size (61,051,936 B) and
  identical executable section bytes, but not the same file hash: 48 bytes
  differed, only the Mach-O `LC_UUID` (`0x798`, 16 bytes) and 32 bytes in the
  embedded ad-hoc code-signature digest. The release pipeline re-signs the
  binary with the Developer ID identity, so this is a toolchain UUID
  non-determinism, not a code difference. Profile generation itself is
  workload- and scheduling-dependent and is not bit-reproducible across
  machines or runs.

## Toolchain, reproducibility and cross-platform constraints

- Matching `llvm-profdata` is required: the rustup `llvm-tools-preview`
  component matches rustc's LLVM 23.1.5; Xcode's LLVM 21 tool rejects the raw
  profile format. Raw profiles are versioned per LLVM major, and profile-use
  is tied to the exact rustc/LLVM version, source revision, codegen flags and
  target architecture.
- Release CI builds `aarch64-apple-darwin` and `x86_64-apple-darwin` in one
  macOS job and `x86_64-pc-windows-msvc` in a Windows job
  (`.github/workflows/release.yml`). A PGO profile cannot be collected by
  cross-compiling: each target needs its instrumented binary executed on that
  target (x86_64 macOS via a runner or Rosetta, Windows natively), then a
  separate profile-use build. The study harness uses POSIX `wait4`/`getrusage`
  and is macOS/Linux only; Windows would need a separate measurement path.
- Release jobs currently rely on runner-preinstalled Rust (not pinned by
  commit). PGO would require pinning rustc/LLVM and installing
  `llvm-tools-preview` on every target job, training on the exact release
  commit, regenerating or invalidating profiles on each Rust update, and
  budgeting two release builds per target. Stale or mismatched profiles can
  silently lose coverage or fail to match changed functions.
- A profile-use binary is an ordinary release binary with no runtime profile
  I/O (the binary contains no profile path strings), so it could be signed,
  notarized and shipped like today's binary. The profiles and instrumented
  binary must not ship: raw profiles were 15.81 MB and merged 11.60 MB here,
  contain function names/CFG hashes/counters and are tied to this build;
  keep them under ignored `rust/target/` and delete them, never release assets
  or repository files. The instrumented binary adds 22% size and writes
  profile files at runtime, so it must never be distributed.

## Recommendation

**Do not adopt PGO now; adopt nothing in this wave.** The measurable wins are
size (-0.89% total, -4.75% text) and peak RSS (-6 to -8%, about 0.7-1.5 MB),
while CPU improvements are at best low-single-digit and load-sensitive.
Against that, release would need per-target instrumented training and
double-builds for three desktop targets, pinned toolchains/LLVM tools, a
Windows-capable harness, and profile regeneration on every release, for a
binary that is embedded in the Electron app and whose hot parser/SQLite work
is C code outside rustc PGO. Revisit only if the Rust CLI ships standalone,
toolchains are pinned in release CI, and per-target release build time is
already budgeted; `rust/scripts/pgo-rust.py` can reproduce the comparison.

No production setting changed. Rollback is deleting
`rust/target/pgo-study` (ignored build/work data) and the optional harness/doc;
nothing is embedded in the shipped binary or `rust/Cargo.toml`.

## Reproduce

```bash
# one-time toolchain component (must match rustc's LLVM major)
rustup component add llvm-tools-preview

# from the repository root; writes ignored artifacts under rust/target/pgo-study
python3 rust/scripts/pgo-rust.py --report /tmp/pgo-report.json
python3 rust/scripts/pgo-rust.py --repro-check --report /tmp/pgo-report.json
python3 rust/scripts/pgo-rust.py --rounds 10 --report /tmp/pgo-10-round.json
```

The harness builds baseline/instrumented/profile-use binaries, runs training,
merges profiles, measures paired A/B and prints the table above. `--help`
lists corpus, call-count, round, timeout and report options; `--corpus` can
point at a larger tree instead of the generated fixture.

## Verification

- `python3 -m py_compile rust/scripts/pgo-rust.py` — pass
- `python3 rust/scripts/pgo-rust.py --self-test` — 8 tests pass (bare
  `23.1.5`, rustup/Apple/lowercase prefixed versions, unknown text, matching
  and mismatched `llvm-profdata` guard)
- full study run with `--repro-check` (report written outside the repo) —
  exit 0; all builds, training, merge, paired A/B and reproducibility check ran
- short rerun with the content-addressed merged-profile path — exit 0
- `python3 rust/scripts/pgo-rust.py --help` — pass
- `cargo fmt --all -- --check` — not affected (no `.rs` files touched)
- `pnpm dlx @biomejs/biome@2.6.9 ci` — pass (exit 0; 2,658 files checked, only
  the pre-existing config-schema warning; Markdown formatting is disabled and
  `.py` is outside Biome)
