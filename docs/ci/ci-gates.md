---
layout: default
title: CI gates and flash turnaround
permalink: /ci/ci-gates/
description: Internal working document. Which CI checks run on every PR, which run on the merge queue and master, and the measured effect on PR wall-clock time.
noindex: true
---

# CI gates and fast PR turnaround

Internal working document for the CI split in `.github/workflows/ci.yml`,
`.github/workflows/rust.yml`, `.github/workflows/codeql.yml`,
`.github/workflows/semgrep.yml` and `.github/workflows/eval.yml`.

## Why

Across one day of runs (2026-12-23), a typical TypeScript PR took **16–18
minutes** from push to green (run `51339164826`: 16m04s) and a master push
took **21m47s** (run `51336658788`). Two things dominated the clock:

1. **Runner-queue saturation.** A PR touching shipped code created ~26 jobs
   against the account's **20-concurrent-job** limit. Jobs waited 3–8 minutes
   in "queued" before starting; the 7 macOS/Windows legs alone were 4.5–7
   minutes each on the critical path.
2. **A 384 MB artifact unpacked everywhere.** `build` tarred `dist` **and**
   `node_modules` (`build-output.tar.zst`); the pack step alone cost **78 s**
   in a 142–162 s build, and every downstream job downloaded and unpacked it.
   The two informational report jobs (`quality-gates-report`,
   `security-scan-report`) each re-downloaded it and re-indexed the repo.

The fixes are in two layers: **keep the PR gate fast while keeping master
fully gated**, and **stop shipping the things that make jobs slow and
plentiful**.

## Gate model

### Every PR (`pull_request`)

Fast Linux gate only; the aggregate `ci-gate` job always reports.

| Job | Trigger | Typical |
|---|---|---|
| `changes` | always | seconds |
| `audit`, `no-ai-marks`, `scope-guard` | always (scope-guard PR-only by design) | ~10–15 s |
| `biome` | any non-Rust change (`lint` filter) | ~20–30 s |
| `build` | `core` filter (shipped source, tests, configs, docs, workflows) | ~60–90 s |
| `test` × 3 shards | after `build` | ~90–130 s |
| `test-integration` | after `build` (integration + daemon + sql corpus) | ~80–105 s |
| `impact-report` | PR only, after `build` (**required**) | ~45–95 s |
| `app-typecheck` | `packages/app/` changed | matrix |
| `vscode-extension` | `packages/vscode-extension/` changed | ~1–2 m |
| `bb-plugin` | `integrations/bb/` changed | ~1–2 m |
| `ci-gate` | `always()`, aggregates every job above | seconds |

macOS/Windows (`cross-platform-test`) and the informational report jobs
(`repo-reports`) **do not run on typical PR pushes**. They run in the full
gate (below). A PR can opt in before merge with labels:

- `cross-platform` → run the full macOS 22+26 × 2-shard and Windows 22 ×
  3-shard matrix on the PR.
- `reports` → run `repo-reports` (quality gates + security-scan SARIF).
- `eval` → run the retrieval-quality baseline in `eval.yml`.

`pull_request` includes `labeled` in its types, so applying a label starts
the opt-in job without a new commit.

### Full gate (`merge_group`, push to `master`, nightly, release PRs, dispatch)

The full gate reruns the PR gate's checks **plus**:

- `cross-platform-test`: 7 legs, each installs/builds/tests on its own OS.
  Runs on `merge_group` when the `platform` filter matches, on master pushes
  when `platform` matches, on release-please PRs, nightly schedule, and
  `workflow_dispatch` (`run_cross_platform != 'false'`).
- `repo-reports`: one job, one node_modules restore, one dist download, one
  index, then both `quality-gates.sarif` and `security-scan.sarif`
  (both `continue-on-error`; SARIF goes to code scanning).
- `remote-claims` (schedule/dispatch only; its PR-side guard is the
  `core` filter forcing `build` on `.github/` and docs changes as before).
- `eval.yml` job (merge_group, master push, weekly schedule, or `eval`
  label on a PR).
- `rust.yml` jobs when `rust/` or the workflow file changed; on
  `merge_group` a `changes` job path-filters the jobs.

### `ci-gate`

`ci-gate` depends on every job in `ci.yml` and runs with `if: always()`.
`scripts/ci/aggregate-gate.mjs` reads `toJSON(needs)` and fails unless every
job's result is `success` or `skipped`. Consequences:

- A failing job always fails `ci-gate`; a job that was skipped because its
  dependency failed still leaves that dependency's failure in the aggregate,
  and `changes` itself is in the list so a filter failure can never hide.
- "Skipped" is only legitimate opt-out (path filter / event gate) — it
  cannot mask a failure.
- Branch protection can require this one check instead of enumerating each
  job. Existing required checks (`impact-report`, `scope-guard`, `audit`,
  `CodeQL`, `Semgrep scan`) remain satisfied; on `merge_group`,
  `impact-report` and `scope-guard` are reported as `skipped` (skipped
  checks count as passing for branch protection; this is why the old
  PR-only jobs could be required at all).

## Concurrency

Every workflow uses a per-workflow, per-ref concurrency group and cancels
only superseded PR runs:

```yaml
concurrency:
  group: ci-${{ github.workflow }}-${{ github.ref }}
  cancel-in-progress: ${{ github.event_name == 'pull_request' }}
```

`pull_request` superseded pushes cancel their own earlier run. Master
pushes, `merge_group` entries, scheduled runs, release runs and
`workflow_dispatch` never cancel in-flight runs.

## Build once, restore the cache everywhere

`build` now uploads only `dist/` (`dist-output.tar.zst`, ~10 MB). It already
populates the exact-key `node_modules` cache (`node_modules-v2-<os>-node22-<lockfile hash>`)
and exports the key as the job output `cache_key`. Every downstream job
(`test` shards, `test-integration`, `impact-report`, `repo-reports`) does:

1. `actions/cache/restore` for `node_modules` + `packages/*/node_modules`
   with `key: ${{ needs.build.outputs.cache_key }}` and
   `fail-on-cache-miss: true`;
2. download the small `dist-output` artifact and unpack it.

This removes the 78 s pack of 384 MB of `node_modules` from every `build`
and the 384 MB download/unpack from every downstream job. The cache is
saved once per lockfile by `build`'s `actions/cache` post-step; the cache
key is content-addressed, so a stale lockfile can never restore a
mismatched tree (and there are no `restore-keys` on that cache).

## Rust (`rust.yml`)

- Workflow-level `paths: rust/**` + `.github/workflows/rust.yml` on push/PR.
- `merge_group` added; a `changes` job (`dorny/paths-filter` v4.0.3, which
  reads `merge_group.base_sha/head_sha`) gates `fmt`, `clippy`, `test`,
  `bench`, so a TS-only merge group pays no Rust runner.
- `test` uses **cargo-nextest** (`taiki-e/install-action` pinned to
  v2.91.7 by full SHA) plus a separate `cargo test --workspace --doc`
  step, because nextest does not run doctests.
- `bench` is a compile-only job (`cargo bench --workspace --no-run`; it
  never runs benches). It overrides `CARGO_PROFILE_{RELEASE,BENCH}_{LTO=false,CODEGEN_UNITS=16,STRIP=none}`
  — the output is never executed, so thin LTO / single codegen unit /
  symbol stripping only cost time (was 4–5 minutes for the compile). Cache
  namespace bumped to `cargo-target-bench-v2-...` so it cannot mix with a
  real release-build cache.
- Concurrency cancels superseded PR runs only (`cancel-in-progress: ${{ github.event_name == 'pull_request' }}`).

## Flaky tests fixed instead of rerun

### `src/utils/__tests__/stall-watchdog.test.ts`

Fixed sleeps assumed the worker thread runs its 20 ms check tick within
350 ms (or 100 ms after a clock jump). On a loaded runner the main thread
resumed beats before the worker wrote `fatal`, so `fatal` was never
written; clock-jump tests asserted before the worker ticked.

- Added `waitFor(...)`: polls the alert file (or a `testClock` state the
  worker has replied to) until the expected line appears, up to 8 s. It
  passes as soon as the observable state is true; load only delays it.
- The "beats stop and resume" test waits for `stalled` + `fatal` before
  resuming beats, then beats until `recovered` appears, so the worker
  cannot miss the fatal threshold.
- The pre-sleep and delayed-wake tests wait for `stalled`/`recovered` at
  each clock step; the delayed-wake test proves the worker processed the
  late Wake record (advances to 22:54:25, expects a second `stalled` and no
  `fatal`).
- `readLines` tolerates a partially-written trailing JSONL line while
  polled; the quiet test widens `alertAfterMs` to 2000 ms (was 500 ms).

### `tests/daemon/health-starvation.test.ts`

`max` is a single event-loop-delay sample; one scheduler preemption on a
shared runner put 176–181 ms into it, tripping `max < 120 ms` on correct
code. The fairness check now uses the histogram's **median** and the
**sample count**:

- `runInOwnTurn` guarantees one 30 ms spin per event-loop turn, so the
  median delay is 30 ms; stacking N callers in one turn makes it N × 30 ms
  (measured: plain `setImmediate` at 8 workers gives p50 240 ms, fair chain
  gives 30 ms). The bound is `p50 < 2 × UNIT`.
- A microtask-only drain never reaches the timer phase, so the monitor
  records 0 samples and `percentile(50)` returns 0 — which would pass an
  upper bound. The test therefore also requires the sample count
  (96 turns × 1 sample fair vs ~12 when stacked 8-per-turn, 0 when never
  yielding): `count >= UNITS * 6` for 8 workers, `>= UNITS / 2` for one.
- The real-indexing arms keep their existing p99-ratio comparison (3×)
  with the quarantine retry; they are not the source of the shared-runner
  flakes.

## Measured effect

Baseline (2026-12-23, before this change):

| Run | Event | Wall |
|---|---|---|
| `51339164826` | PR (shipped code) | 16m04s |
| `51337299090` | release-please PR | 17m30s |
| `51336658788` | master push | 21m47s |

After: measured on this PR's own CI runs; numbers are appended below once
the run completes.

| Run | Event | Wall |
|---|---|---|
| _filled from PR run_ | PR (fast gate) | — |
| _filled from dispatch_ | full gate (`workflow_dispatch`) | — |
| _filled from rust workflow run_ | `rust.yml` (nextest + bench LTO off) | — |

## Maintainer settings (repo-level, not in this repo)

1. **Enable the merge queue on `master`** (Settings → Rules → protect
   `master` → Require merge queue). Until it is enabled, `merge_group`
   events never fire; all `merge_group:` triggers are ready for it.
2. **Required status checks.** Keep `CodeQL` (GitHub code scanning) and
   `Semgrep scan`; replace the per-job list (`impact-report`, `scope-guard`,
   `audit`) with `ci-gate`, or add `ci-gate` alongside them. On a merge
   group, `impact-report` and `scope-guard` are reported as `skipped`
   (skipped checks count as passing for branch protection), while
   `ci-gate` always reports. If the merge queue rejects skipped required
   checks, require `ci-gate`, `CodeQL`, `Semgrep scan` and drop
   `impact-report`/`scope-guard` from the required list — they are
   covered by `ci-gate` on PRs.
3. Optional: add `cross-platform`, `reports`, `eval` to the repo label
   list so authors can opt in before merge. Add the same labels to the
   repository labels used by the paths-filter docs.
4. `merge_group` jobs use the `pull-requests: read` permission in
   `ci.yml`'s `changes` job (for PR API diffing); no new secrets are
   needed.
