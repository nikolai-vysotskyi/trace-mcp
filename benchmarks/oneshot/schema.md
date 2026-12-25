# `results-rc10.json` schema (`oneshot-runner-bench/v1`)

Structured record of the measured one-shot runner benchmark and its baselines.
Fields are copied from run summaries/eval outputs; unknown or unmeasured values
are `null`, never guessed. New rc measurements are written to a new
`results-rcN.json` file with the same shape; old files are kept unchanged
(`results-rc8.json` remains the labelled prior reference).

## Top level

| Field | Meaning |
| --- | --- |
| `schema` | `"oneshot-runner-bench/v1"` |
| `measuredAt` | Date of the latest measurement (`YYYY-MM-DD`, `timezone` applies) |
| `timezone` | IANA zone for dates/walls (`Asia/Dubai`) |
| `description` | Human summary of what is in the file |
| `provenance` | Runner version, commit, model (`opencode-go/...#low`), endpoint, source documents, run-collection run ids, isolation summary |
| `tokenAccounting` | Formula and field definitions (`total = prompt + output + reasoning`, savings formula) |
| `methodology` | Runner flow, task descriptions, sample sizes, caveats (failed runs listed, excluded from means) |
| `comparisons` | Which baseline IDs each suite's runner blocks are compared against, and which measurement is the current runner |
| `suites` | `scenario-c` and `nokia`, each with `baselines[]` and `runs[]` |
| `externalReferences` | Non-apples-to-apples published references (Zodchi), explicitly labelled external |

## Record (element of `suites.<suite>.baselines[]` and `runs[]`)

Common fields:

| Field | Type | Meaning |
| --- | --- | --- |
| `id` | string | Run directory / stable identifier (`C_p1_fixed_with_r56`, `O_plain_runner_r1_rc10`, `A_without_r2`) |
| `suite` | `"scenario-c"` \| `"nokia"` | Task suite |
| `measurement` | string | `rc10` runner, `rc6` agentic baseline, `archived` for `A_without_r2`; prior file uses `rc8` |
| `arm` | `"runner"` \| `"without"` \| `"agentic-with"` | Arm: one-shot CLI, fresh/archived agentic WITHOUT, rc.6 agentic WITH |
| `task` | string | `p1`/`p2` for Scenario C, `nokia-3310` for Nokia |
| `taskType` | string? | `comprehension` / `edit` (Scenario C) |
| `variant` | `plain` \| `zodchi` \| null | Nokia prompt variant; null for Scenario C |
| `run` | number | Run ordinal within its series |
| `budgetRequested` | number \| null | `--budget` argument (null when omitted) |
| `budgetEffective` | number | Effective pack budget (Scenario C default 16000, 8000 for r7; Nokia create-mode default 3000) |
| `budgetSource` | string | `cli`, `default`, or `pack-create-default` |
| `promptBytes` | number? | Prompt bytes for Nokia runs (198 plain, 560 zodchi) |
| `tokens` | object | Token accounting, see below |
| `modelCalls` | number \| null | Runner chat-completion calls; null where the agentic harness did not report a count |
| `attempts` | number \| null | Runner `verify_patch` attempts consumed; null when not a runner/answer run |
| `verify` | object \| null | `{ ok, applied, changedFiles, checks, attempts?, next?, note?, source? }`; null for answer mode and agentic WITHOUT |
| `eval` | object | Static quality: Scenario C `{pass, score, missed?, checksPassed?, checksTotal?, changedFiles?, lintFailures?}` or Nokia `{pass, staticPass, passedStatic, totalStatic, nodeCheckPass, expectedFilesPresent}` |
| `wallSec` | number | Wall seconds from the run summary |
| `runnerWallMs` | number? | Runner-internal wall ms (CLI runs) |
| `rc` | number | Process exit code |
| `timedOut` | boolean | Harness timeout flag |
| `steps` | number? | Agentic steps (rc.6 baselines) |
| `toolCalls` | number? | Agentic tool-call count (rc.6 baselines) |
| `traceCallsByTool` | object? | Agentic harness `trace_mcp_calls_by_tool` (`{ get_task_context: 1, ... }`) |
| `guardBlocks` | number? | Agentic guard block count |
| `note` | string? | Run-specific caveat (single-file baseline, outlier, 0 trace calls, timeout/retry, etc.) |

`tokens` object:

| Field | Meaning |
| --- | --- |
| `prompt` | Total input tokens = `inputFresh + cacheRead + cacheWrite` (for runner, `prompt` field from runner JSON) |
| `inputFresh` | Uncached input tokens |
| `cacheRead` | Cache-read input tokens (0 for runner) |
| `cacheWrite` | Cache-write input tokens (0 everywhere in this data) |
| `output` | Provider output tokens excluding reasoning |
| `reasoning` | Provider reasoning tokens (reported separately) |
| `completion` | `output + reasoning` |
| `total` | `prompt + completion` (provider-reported total) |

Invariants to preserve when appending: `prompt === inputFresh + cacheRead +
cacheWrite`, `completion === output + reasoning`, `total === prompt +
completion`; no cache discount is applied in `total`.

## `comparisons`

- `scenarioC.baselineByTask` maps `p1`/`p2` to the fresh same-session rc.6
  WITHOUT record id; `defaultBudget` (16000) and `alternateBudget` (8000).
- `nokia.freshBaselineByVariant` maps `plain`/`zodchi` to fresh rc.6 WITHOUT
  record ids; `archivedBaseline` is `A_without_r2`; `agenticWithMeasurement`
  identifies the rc.6 WITH rows shown only for context.
- `summarize.mjs` uses the comparison ids to compute `savedPct =
  (baselineTotal - armTotal) / baselineTotal * 100`; positive means fewer
  tokens. No hand-written percentages are stored in this file.

## `externalReferences.zodchi`

Explicitly labelled `EXTERNAL — different model, harness, prompt, baseline,
hidden gateway context; not apples-to-apples`. Holds the published site
average (`siteAverageSavingsPct: -91.6`, `pairs: 286`) and representative
model/effort rows with `changePct` as published (negative = reduction), plus
notes on their single-call gateway arm and visual-smoke quality. Never pool
these rows into our savings tables.

## Adding a new rc measurement

1. Create `results-rcN.json` with the same schema: runner runs under the
   matching `suites.<suite>.runs[]` with `measurement: "rcN"`, new unique
   `id`s, and the same fields. Add new fresh baselines under `baselines[]` if
   the baseline changed; keep old rc6/archived rows.
2. Set `provenance.runnerVersion` / `masterCommit` / source documents and
   `methodology` caveats for the new rc; add or update the record ids in
   `comparisons` if a new baseline replaces the old one.
3. Set `measuredAt` to the latest measured generation.
4. `summarize.mjs` reads `results-rc10.json` by default; pass
   `--results results-rc8.json --measurement rc8` (or `--measurement rcN` on a
   file containing several measurements) to render an older view, which must
   remain reproducible.
5. Do not delete failed runs or edit older numbers; add `note` explaining a
   changed baseline or caveat, and exclude failed runs (`rc !== 0`) from
   means (report "not reported" for a group with zero successful runs).
   Dates stay in `Asia/Dubai` when written.
