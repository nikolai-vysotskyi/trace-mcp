# Pack vs raw reads — deterministic token benchmark

Measures what `get_task_context(mode: "pack")` returns in tokens against
reading source files raw, on a representative existing-code task. No LLM is
involved: the server runs locally over stdio on an isolated copy of the
committed 46-file [`benchmarks/token-economy/fixtures/sample-repo/`](../token-economy/fixtures/sample-repo/)
fixture, and both sides are priced with the repo's own estimators
(`src/utils/token-counter.ts`: `estimateTokens`, the heuristic the task-pack
producer itself uses, and the calibrated `estimateTokensAccurate`).

Task: `change token signing behavior` → `get_task_context({ task, mode: "pack",
token_budget: 16000 })`.

## Latest result (2026-12-25)

`estimateTokens` / `estimateTokensAccurate` are sums over the response text.
Raw reads are the full file contents concatenated per file (no Read-tool line
numbers or headers — a conservative lower bound for the raw arm).

| arm | files | chars | estimateTokens | estimateTokensAccurate |
| --- | ---: | ---: | ---: | ---: |
| `get_task_context` pack (response JSON, normalized) | 20 | 10,266 | **2,952** | **3,170** |
| raw reads: task files (`src/auth.ts`, `src/token.ts`, `src/api/routes.ts`, `src/utils/format.ts`, `tests/auth.test.ts`) | 5 | 3,879 | 1,118 | 1,032 |
| raw reads: all fixture source files (`.ts/.tsx/.js/.php`) | 43 | 11,464 | 3,332 | 3,063 |

| comparison | estimateTokens | estimateTokensAccurate |
| --- | ---: | ---: |
| pack vs all source reads (`saved%`, positive = fewer tokens) | **11.4%** (1.13×) | −3.49% |
| pack vs task files (`saved%`) | −164.04% | −207.17% |

The pack is smaller than reading all 43 fixture source files under the
producer's own `estimateTokens` heuristic, but **not** under the calibrated
estimator, and it is **2.6–3.1× larger than reading only the 5 task-relevant
files**. The fixture is tiny (its 43 source files total only ~11.5 KB), so
the JSON envelope dominates; the pack's structured selection is designed to
cap large repos at a token budget, not to beat targeted reads on a 46-file
fixture. Report both facts; do not use this table as evidence that the pack
is cheaper than reading the relevant files.

Pack details: mode `understand`, 20 files, 0 truncated, 0 checks,
`reportedEstimatedTokens` 2,976 (the server's own count on the unnormalized
response; ours is 2,952 after replacing the temp root with `<ROOT>` and the
`packId` with a fixed 16-hex placeholder). Raw source file list is in
[`results.json`](results.json).

## Run

Requires the built server (`pnpm run build`) and an isolated temp HOME/data
dir; the harness blocks the daemon port so it never talks to a live daemon or
`~/.trace`.

```sh
pnpm run build

# re-measure and print the markdown table + JSON result
pnpm exec tsx benchmarks/pack-efficiency/run.ts
pnpm exec tsx benchmarks/pack-efficiency/run.ts --out benchmarks/pack-efficiency/results.json

# CI-safe methodology check: re-measures and fails on drift or invariant regression
pnpm exec tsx benchmarks/pack-efficiency/run.ts --check

# Pure invariant test (no server, runs in vitest)
pnpm exec vitest run benchmarks/pack-efficiency/pack-efficiency.test.ts
```

`--check` fails if the fresh measurement differs from `results.json`
(deterministic; `measuredAt` is pinned in the runner, not wall-clock) or if an
invariant fails: `tokenBudget === 16000`, pack mode `understand`, ≤20 files,
≤budget, expected task files present, and pack smaller than all-source reads.
The warm run takes ~1.2 s.
