# DeepSeek V4.1 Flash on Nokia 3310 — per-run dataset

[`2027-01-01/manifest.json`](2027-01-01/manifest.json) holds the 18 runs of the
current DeepSeek V4.1 Flash reasoning-effort cohort on the Nokia 3310 page task
([`../reproduce/nokia-deepseek.json`](../reproduce/nokia-deepseek.json)):

- **2027-01-01** — `trace-mcp` 4.6.0 default `oneshot`, `low`, `high`, `max` at a
  180-minute cap, 18 runs (3 per cell), 1–2 January 2027 UTC.

Two earlier cohorts remain in [`manifest.json`](manifest.json) as history:

- **2026-12-28** — `low`, `high`, `max` at a 45-minute cap, 18 runs.
- **2026-12-29** — `high`, `max` at a 180-minute cap, 12 runs (same task, model and pinned
  trace-mcp 4.3.0; the cap is the only methodological change).

All three cohorts compare the stock OpenCode CLI (`without`) with `trace-mcp oneshot`
(`with`), 3 runs per cell, a fresh project per run, and one
`opencode-go/deepseek-v4.1-flash` request at the cell's effort for each oneshot run.
They are separate measurements and are not pooled. The homepage's six DeepSeek cells
use the 2027-01-01 cohort.

The earlier `max/with` rerun in
[`2026-12-29-max-split/manifest.json`](2026-12-29-max-split/manifest.json) remains as
history for the 2026-12-29 cohorts: three runs on `trace-mcp` 4.5.0 + PR #2268 in
`--split-files` mode (180-minute cap, harness `27270628`). All three passed with usage
and cost recorded: median output 251,934 tokens, input 17,326 tokens and cost
$0.1526878. The single-call `4.3.0` baseline failed 0/3 on `max/with` in both earlier
cohorts — two HTTP 504s after retries and one 180-minute timeout on 29 Dec, and three
45-minute timeouts on 28 Dec. This rerun is not pooled with either cohort.

```
BENCH_OPENCODE_AUTH_DB=<copy of opencode.db> node benchmarks/reproduce/run.mjs nokia-deepseek \
  --trace 4.6.0 --runs 3 --timeout-min 180                                # 2027-01-01
BENCH_OPENCODE_AUTH_DB=<copy of opencode.db> node benchmarks/reproduce/run.mjs nokia-deepseek \
  --trace <trace-mcp 4.3.0 build> --runs 3 --timeout-min 45              # 2026-12-28
BENCH_OPENCODE_AUTH_DB=<copy of opencode.db> node benchmarks/reproduce/run.mjs nokia-deepseek \
  --trace <trace-mcp 4.3.0 build> --runs 3 --timeout-min 180 \
  --only '_(high|max)_(with|without)_r[123]$'                             # 2026-12-29
```

## Results

### 2027-01-01 cohort (`trace-mcp` 4.6.0, default oneshot, 180-minute cap)

Harness `fc54c1c7`, node v22.22.2, darwin 27.2.0 arm64, `opencode v2.7.0`, no
`BENCH_ONESHOT_ARGS` (`oneshot_args` absent from `measurement`). First start
2027-01-01T17:43:24Z; the two runs cut off by the subscription limit were re-measured
2027-01-02T13:59:31Z–15:41:31Z. No visual scores were recorded in this cohort.

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median input tok (known n) | Median cost, known runs (n) |
| --- | --- | --- | --- | --- | --- | --- |
| low | without | 3/3 | 1,944.8 | 145,651 (1) | 10,040,291 (1) | $0.1437 (1) |
| low | with | 3/3 | 555.8 | 96,678 (3) | 987 (3) | $0.0596 (3) |
| high | without | 1/3 | 2,187.4 | 251,391 (1) | 21,796,618 (1) | $0.2613 (1) ‡ |
| high | with | 3/3 | 675.5 | 136,030 (3) | 987 (3) | $0.0835 (3) |
| max | without | 1/3 | 2,679.8 | 272,202 (1) | 42,500,421 (1) | $0.3352 (1) ‡ |
| max | with | 3/3 | 1,222.3 | 200,456 (3) | 987 (3) | $0.1204 (3) |

`—` means no value (unknown usage, no page or no screenshot).

### 2026-12-28 cohort (45-minute cap)

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median cost, known runs (n) | Visual 0–10 |
| --- | --- | --- | --- | --- | --- | --- |
| low | without | 2/3 | 1,849.4 | 189,155 (3) | $0.2134 (3) | 8, 5, 0 |
| low | with | 3/3 | 530.8 | 98,944 (3) | $0.0595 (3) | 10, 10, 8 |
| high | without | 2/3 | 2,008.7 | 217,209 (2) | $0.2346 (2) | 4, 5, 5 |
| high | with | 2/3 | 1,411.4 | 79,247 (2) | $0.0476 (2) | —, 10, 10 |
| max | without | 1/3 | 2,700 | 314,588 (1) | $0.3302 (1) | 1, 8, 10 |
| max | with | 0/3 | 2,700 | — | unknown (0) | — |

### 2026-12-29 cohort (180-minute cap)

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median cost, known runs (n) | Visual 0–10 |
| --- | --- | --- | --- | --- | --- | --- |
| high | without | 2/3 | 2,085.5 | 243,797 (1) | $0.5203 (1) ‡ | 1, 7, 0 |
| high | with | 1/3 | 4,269.5 | 125,483 (1) | $0.0754 (1) | 10, —, — |
| max | without | 1/3 | 2,427.7 | 263,632 (2) | $0.4141 (2) | 1, 0, 0 |
| max | with | 0/3 | 4,897.2 | — | unknown (0) | — |

### 2026-12-29 max/with rerun (`trace-mcp` 4.5.0 + PR #2268, `--split-files`, 180-minute cap)

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median cost, known runs (n) |
| --- | --- | --- | --- | --- | --- |
| max | with | 3/3 | 786.3 | 251,934 (3) | $0.1527 (3) |

Visual scores in the 2026 tables are listed in run order r1, r2, r3 on the fresh-load
1280x960 screenshot with the fixed 0–10 rubric (silhouette, keypad, screen,
readability, layout; 0–2 each).

## What failed, and how to read the numbers

- **Unknown usage is never estimated or zeroed.** A run whose calls include a call with unknown
  usage has `usage_known: false` and `null` tokens and cost. `partial_usage`, when present, is the
  sum of the completed calls only and is a lower bound, not a total.
- **2027-01-01 excluded runs.** `max_without_r3` and `max_with_r3` were cut off by the
  OpenCode Go weekly subscription limit (HTTP 429 `GoUsageLimitError`) in the first pass,
  set aside under `excluded` in the manifest, and re-measured on 2027-01-02 after the
  isolated OpenCode auth copy was refreshed. They are not model results. The manifest's
  `config.cohort` still carries the suite-file label `nokia-deepseek-2026-12-28`; the
  folder and the homepage cohort date are 2027-01-01.
- **2027-01-01 unknown usage.** Six `without` runs have `usage_known: false` because one
  mid-run model call lost its usage to a transport error, not a timeout — call 11 of 153
  (`low_without_r1`, `read ECONNRESET`), call 23 of 119 (`low_without_r2`, `read ETIMEDOUT`),
  call 128 of 187 (`high_without_r2`, `read ECONNRESET`, passed page check), call 23 of 128
  (`high_without_r3`, `read ETIMEDOUT`), call 103 of 118 (`max_without_r2`, `read ECONNRESET`)
  and call 18 of 162 (`max_without_r3`, `read ETIMEDOUT`, passed page check). Each run
  continued with further calls that have known usage, so the run total is unknown. In
  `high` and `max` the single known-value baseline run failed its page check, and the
  passing baseline run has unknown usage, so the baseline cost shown is the failed run (‡),
  not a cost of a working result.
- **2027-01-01 baseline screenshots.** Four of the five passing baseline runs
  (`low_without_r2`, `low_without_r3`, `high_without_r2`, `max_without_r3`) passed the
  page check but had their `file:///src/main.js` module script blocked by the `file://`
  CORS policy, so the page rendered bare, unstyled HTML. `low_without_r1` has no such
  defect and supplies the low baseline screenshot; the high and max baseline screenshots
  are from affected runs and are not the working page. None of the oneshot runs has this
  defect.
- **2027-01-01 oneshot retries.** All nine `with` runs have known usage. `result.json` has
  only `oneshot: {attempts, modelCalls}`: six runs have `attempts: 1`, `low_with_r2` and
  `high_with_r2` have `attempts: 2`, and `max_with_r3` has `attempts: 3` (195,613 +
  55,813 + 68,584 output tokens). There is no split field and no HTTP 4xx/5xx or 504
  recorded in any call. `max/with` passed 3/3; `max_without_r3` also passed, so
  `max/without` is 1/3.
- **2027-01-01 timeouts and billing.** `timed_out: false` for all 18 runs. Every recorded
  call has `provider_billing_source: "go"`; cost is the OpenCode Go gateway list cost.
  No visual scores were recorded for this cohort.
- **2026-12-29 oneshot runs (`with`).** `high_with_r2` and `high_with_r3` ended on gateway HTTP
  504 after 8 attempts (no page, no usage). `max_with_r1` and `max_with_r2` ended the same way.
  `max_with_r3` reached the 180-minute cap after seven 504 retries; its 8th attempt was aborted
  by the deadline. None returned usage or a page.
- **2026-12-29 baseline load failures.** `high_without_r3`, `max_without_r2` and
  `max_without_r3` completed but their page did not load. `high_without_r1` and
  `high_without_r2` passed with final usage unknown (`read ETIMEDOUT` / client disconnect).
- **2026-12-29 high/without cost is ‡ n=1 and comes from the run that failed the page check.**
  The $0.5203 median is `high_without_r3` (failed, 2× price window); the two passing runs are
  unpriced, so it is not a cost of a working result. For `max/without`, the two known costs are
  `max_without_r1` ($0.3370, passed, 1×) and `max_without_r3` ($0.4912, failed page check, 2×).
- **2026-12-28 timeouts.** 7 of 18 runs stopped at the 45-minute cap: all four oneshot
  `high`/`max` runs produced no page (`high_with_r1`, `max_with_r1`–`r3`), and three baseline
  runs were capped (`high_without_r1`, `max_without_r1`, `max_without_r3`). The `low/without`
  median cost includes the failed run `low_without_r3` ($0.1835, page did not load).
- **Cost.** Figures are the OpenCode Go gateway list cost from recorded usage (input $0.15/M,
  cache read $0.003/M, output $0.6/M) as charged. The catalog applies a 2× weekday multiplier
  01:00–04:00 and 06:00–10:00 UTC; `price_multiplier` in the dataset is the recorded cost over the
  base-price formula (1 or 2). Costs are not normalised.
- **Cohort conditions.** The 2026-12-29 180-minute cohort ran on the same account while a
  separate decomposition experiment was running (00:34–08:40 UTC on 2026-12-29), so its wall
  times are noisier than a clean sequential measurement. For 2027-01-01 the two max-cell
  reruns ran after a new active credential was copied into the isolated host. n=3 per cell;
  everything is descriptive of these runs.

The 45- and 180-minute 2026 cohorts each carry the full harness/tool versions in the `method` block
and every run's per-call usage, retries, defects and visual breakdown in `runs`. `harness_commit`
is the commit the runner recorded when the runs were made: the 2026-12-29 cohort used `a48c57eb`
on a working branch, and the harness files from it are added by the first commit of this branch
(rebased onto `db005954`); `BENCH_ONESHOT_ARGS` was added afterwards and is not part of those runs.
The `2026-12-29-max-split` manifest carries the same per-run records, with its own `versions`
and `measurement` blocks (`--split-files`, 180-minute cap). The `2027-01-01` manifest uses
harness `fc54c1c7` (release 4.6.0), trace-mcp 4.6.0 from npm (`trace_mcp_sha256`
`55756bf6d5140d052296256007981a2f63e8aee39fae05f0773b188d28cc2297`), no `oneshot_args`,
and includes the per-call usage and retry records. Raw run logs are not published; the
manifest is enough to rebuild the table with the `table` command.
