# DeepSeek V4.1 Flash on Nokia 3310 — per-run dataset

[`manifest.json`](manifest.json) holds the 30 runs of two DeepSeek V4.1 Flash reasoning-effort
cohorts on the Nokia 3310 page task ([`../reproduce/nokia-deepseek.json`](../reproduce/nokia-deepseek.json)):

- **2026-12-28** — `low`, `high`, `max` at a 45-minute cap, 18 runs.
- **2026-12-29** — `high`, `max` at a 180-minute cap, 12 runs (same task, model and pinned
  trace-mcp 4.3.0; the cap is the only methodological change).

Both cohorts compare the stock OpenCode CLI (`without`) with `trace-mcp oneshot 4.3.0`
(`with`), 3 runs per cell, a fresh project per run, and one `opencode-go/deepseek-v4.1-flash`
request at the cell's effort for each oneshot run. They are separate measurements and are not
pooled.

The homepage's `max/with` cell uses a later rerun of that cell,
[`2026-12-29-max-split/manifest.json`](2026-12-29-max-split/manifest.json): three runs on
`trace-mcp` 4.5.0 + PR #2268 in `--split-files` mode (180-minute cap, harness `27270628`).
All three passed with usage and cost recorded: median output 251,934 tokens, input 17,326
tokens and cost $0.1526878. The single-call `4.3.0` baseline failed 0/3 on `max/with` in both earlier cohorts — two HTTP
504s after retries and one 180-minute timeout on 29 Dec, and three 45-minute timeouts on
28 Dec. This rerun is not pooled with either cohort.

```
BENCH_OPENCODE_AUTH_DB=<copy of opencode.db> node benchmarks/reproduce/run.mjs nokia-deepseek \
  --trace <trace-mcp 4.3.0 build> --runs 3 --timeout-min 45            # 2026-12-28
BENCH_OPENCODE_AUTH_DB=<copy of opencode.db> node benchmarks/reproduce/run.mjs nokia-deepseek \
  --trace <trace-mcp 4.3.0 build> --runs 3 --timeout-min 180 \
  --only '_(high|max)_(with|without)_r[123]$'                         # 2026-12-29
```

## Results

2026-12-28 cohort (45-minute cap):

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median cost, known runs (n) | Visual 0–10 |
| --- | --- | --- | --- | --- | --- | --- |
| low | without | 2/3 | 1,849.4 | 189,155 (3) | $0.2134 (3) | 8, 5, 0 |
| low | with | 3/3 | 530.8 | 98,944 (3) | $0.0595 (3) | 10, 10, 8 |
| high | without | 2/3 | 2,008.7 | 217,209 (2) | $0.2346 (2) | 4, 5, 5 |
| high | with | 2/3 | 1,411.4 | 79,247 (2) | $0.0476 (2) | —, 10, 10 |
| max | without | 1/3 | 2,700 | 314,588 (1) | $0.3302 (1) | 1, 8, 10 |
| max | with | 0/3 | 2,700 | — | unknown (0) | — |

2026-12-29 cohort (180-minute cap):

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median cost, known runs (n) | Visual 0–10 |
| --- | --- | --- | --- | --- | --- | --- |
| high | without | 2/3 | 2,085.5 | 243,797 (1) | $0.5203 (1) ‡ | 1, 7, 0 |
| high | with | 1/3 | 4,269.5 | 125,483 (1) | $0.0754 (1) | 10, —, — |
| max | without | 1/3 | 2,427.7 | 263,632 (2) | $0.4141 (2) | 1, 0, 0 |
| max | with | 0/3 | 4,897.2 | — | unknown (0) | — |

2026-12-29 max/with rerun (`trace-mcp` 4.5.0 + PR #2268, `--split-files`, 180-minute cap):

| Effort | Arm | Passed | Median wall, s | Median output tok (known n) | Median cost, known runs (n) |
| --- | --- | --- | --- | --- | --- |
| max | with | 3/3 | 786.3 | 251,934 (3) | $0.1527 (3) |

`—` means no value (unknown usage, no page or no screenshot). Visual scores are listed in run
order r1, r2, r3 on the fresh-load 1280x960 screenshot with the fixed 0–10 rubric (silhouette,
keypad, screen, readability, layout; 0–2 each).

## What failed, and how to read the numbers

- **Unknown usage is never estimated or zeroed.** A run whose final model call returned no usage
  has `usage_known: false` and `null` tokens and cost. `partial_usage`, when present, is the sum
  of the completed calls only and is a lower bound, not a total.
- **2026-12-29 oneshot runs (`with`).** `high_with_r2` and `high_with_r3` ended on gateway HTTP
  504 after 8 attempts (no page, no usage). `max_with_r1` and `max_with_r2` ended the same way.
  `max_with_r3` reached the 180-minute cap after seven 504 retries; its 8th attempt was aborted
  by the deadline. None returned usage or a page.
- **2026-12-29 baseline load failures.** `high_without_r3`, `max_without_r2` and `max_without_r3`
  completed but their page did not load. `high_without_r1` and `high_without_r2` passed with
  final usage unknown (`read ETIMEDOUT` / client disconnect).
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
- **Cohort conditions.** The 180-minute cohort ran on the same account while a separate
  decomposition experiment was running (00:34–08:40 UTC on 2026-12-29), so its wall times are
  noisier than a clean sequential measurement. n=3 per cell; everything is descriptive of these
  30 runs.

The 45- and 180-minute cohorts each carry the full harness/tool versions in the `method` block
and every run's per-call usage, retries, defects and visual breakdown in `runs`. `harness_commit`
is the commit the runner recorded when the runs were made: the 180-minute cohort used `a48c57eb`
on a working branch, and the harness files from it are added by the first commit of this branch
(rebased onto `db005954`); `BENCH_ONESHOT_ARGS` was added afterwards and is not part of those runs.
The `2026-12-29-max-split` manifest carries the same per-run records, with its own `versions`
and `measurement` blocks (`--split-files`, 180-minute cap).
