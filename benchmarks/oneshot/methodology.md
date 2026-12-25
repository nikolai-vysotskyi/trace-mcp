# One-shot runner benchmark — methodology

Paired token and quality measurement of `trace-mcp oneshot`, the headless
single-call runner (`get_task_context(mode:"pack")` → one OpenAI-compatible
chat completion → `verify_patch`). The measured data is in
[`results-rc10.json`](results-rc10.json) (current) and
[`results-rc8.json`](results-rc8.json) (labelled prior reference); all tables
and savings percentages are rendered deterministically from them by
[`summarize.mjs`](summarize.mjs).

**Latest measurement:** rc.10, 2026-12-25 (Asia/Dubai). **No LLM/network
calls are needed to read or summarize the committed results.** Re-collecting
a run needs a paid model API key and the external harness described below; it
is never run in CI.

## Provenance (rc.10 official)

| Item | Value |
| --- | --- |
| trace-mcp | `4.0.0-rc.10`, master `2e11e9c1e` (pack-selection fix; rc.9 held) |
| Model | `opencode-go/deepseek-v4.1-flash#low` (same model/effort for every arm) |
| Endpoint | `https://opencode.ai/inference/go/openai/v1` (real, no proxy) |
| Source records | Runner invocations recorded via the external harness (`runner.json`, `eval.json` per run); rc.6 baselines carried forward unchanged from `results-rc8.json`; Zodchi published site cells |
| Run ids (committed) | Scenario C `C_p1_fixed_with_r56`–`r58` (p1 default), `C_p1_fixed_with_r59`–`r61` (p1 8k), `C_p2_fixed_with_r50`–`r52` (p2 default), `C_p2_fixed_with_r53`–`r55` (p2 8k); Nokia `O_plain_runner_r1`–`r3_rc10` (plain) and `O_zodchi_runner_r1`–`r2_rc10` (zodchi, 0/2 succeeded) |
| Collected | Harness invoked the installed rc.10 CLI with an isolated HOME/TMPDIR/project and run-local trace data dir; provider-reported token counts recorded per run; static eval run on the produced files. |

## What the runner does

`trace-mcp oneshot --task <task> --root <proj> --json [--mode patch|answer]
[--budget N]`:

1. builds the task pack through the existing `get_task_context(mode:"pack")`
   code path (deterministic files, hashes, checks);
2. makes exactly one OpenAI-compatible `/chat/completions` POST with
   `[system, user]` messages and no tools (system prompt ≤ ~500 tokens; user =
   task + pack JSON);
3. parses the JSON patch/answer tolerantly (fences etc.; one repair call if
   invalid);
4. in patch mode calls the existing `verify_patch(pack_id, patch,
   apply_on_pass:true)` directly in an isolated copy (`node --check` /
   `php -l`, stale check, apply only on pass); the runner never writes project
   files itself;
5. on `ok:false`, the next call carries only a compact error (≤ ~400 tokens) —
   no transcript accumulation — and stops on `ok:true` or attempts exhausted.
   `--mode answer` is one plain-text call with no verify.

rc.10's pack selection keeps the full edit-target controller at 16k, the
response tail at 8k and the full `LeadContactGateTest.php` at both budgets,
and demotes the route file to a truncated head. Measurements at rc.9 were
held because an A/B check found the pack v2 truncation regressed two
Scenario C quality cells (p2 at 16k and p1 at 8k); rc.10 fixes selection and
restores eval pass rates — all four Scenario C cells passed 3/3.

## Tasks and arms

| Suite | Task | Variants / budgets |
| --- | --- | --- |
| Scenario C | Existing Laravel repo snapshot (626 files) | `p1` comprehension (read-only answer, no verify), `p2` edit with `verify_patch` apply; pack budgets default 16k and alternate 8k |
| Nokia 3310 | Greenfield empty repo: pixel screen, Snake, SMS, ringtone | `plain` 198-byte task; `zodchi` 362-byte preamble + task (560 bytes) |

Arms, always compared within the same harness and model:

- **Runner (rc.10)** — the one-shot CLI arm above. `modelCalls` is the number
  of chat completions (usually 1), `attempts` is the number of `verify_patch`
  attempts consumed (0 for answer mode, 1 when applied on attempt 1).
- **Fresh same-variant WITHOUT (rc.6)** — the agentic OpenCode baseline from
  the matching prompt/task, run with the same model and isolated setup:
  Scenario C `C_p1_prefix_without_r5` / `C_p2_prefix_without_r5`; Nokia plain
  `O_plain_without_r1_rc6` and zodchi `O_zodchi_without_r1_rc6`. The rc.6
  plain WITHOUT produced a single `index.html` and fails the 3-file static
  expectation (4/6); it is kept as-is, not discarded.
- **Archived plain WITHOUT (`A_without_r2`, 2,804,344 tokens)** — the older
  static-passing Nokia plain baseline, reported alongside the fresh baseline.
- **rc.6 agentic WITH** — included for context (it is what the one-shot runner
  replaces); not the headline arm.

Sample sizes: Scenario C runner `n=3` per prompt per budget (12 runs); Nokia
plain `n=3`; Nokia zodchi planned `n=2`, **0/2 succeeded** (both first
attempts and single retries hit the runner's 300 s model-request timeout with
0 tokens and no files — no rc.10 zodchi token-saving number is reported). rc.6
baselines are `n=1` per prompt/variant except rc.6 Nokia plain WITH (`n=2`).
Do not over-read a small sample.

## Token accounting

All numbers are provider-reported per run:

```
total = prompt + output + reasoning
prompt = inputFresh + cacheRead + cacheWrite   (total input tokens)
completion = output + reasoning
output = completion - reasoning
```

- For the **runner**, `prompt` is the full request input (system prompt + task
  + pack JSON) and `cacheRead = cacheWrite = 0`; the provider reports
  `completion` including reasoning, which the harness maps to
  `output = completion - reasoning`.
- For **agentic rc.6** runs, `inputFresh` is the uncached input, `cacheRead` is
  the cache-read input, and both are included in `prompt`; `total` includes
  cache reads at full token weight (no discount) plus output and reasoning.
- **`savedPct = (baselineTotal - armTotal) / baselineTotal * 100`**. Positive
  means fewer tokens than the baseline. The report expresses the same
  reduction as a negative change (`−86.30%` = `86.30%` saved);
  `summarize.mjs` states its convention above the tables.
- No cache discount is applied. The runner has no prompt cache, so its total
  is strictly input + output + reasoning.

## Isolation

Every run used an isolated `HOME`, `TMPDIR` and project directory, with
`TRACE_MCP_DATA_DIR=TRACE_MCP_HOME=<run>/trace`, `TRACE_MCP_NO_DAEMON=1`,
`TRACE_MCP_DAEMON_PORT=39999`, and `TRACE_MCP_AI_CONSENT=1` (process-scoped
env for the remote endpoint). The API key was passed via environment only and
never written to summaries. Pack JSON and `verify_logs` lived under each run's
isolated `trace/`; the live `~/.trace/task_packs` and `~/.trace/verify_logs`
were listed before and after and were unchanged, and the live daemon on 3741
was never called by the runner.

Scenario C quality is static only (file expectations, PHP syntax via Herd PHP
8.5.14; `verify_patch` linted the two changed files); no phpunit/DB/browser
run. Nokia quality is static files + `node --check`; no functional browser
smoke.

## How the rc.10 results were collected

1. Build/install the rc.10 CLI from `2e11e9c1e`; snapshot the Scenario C repo
   and the greenfield Nokia project in isolated temp directories.
2. Run the runner per task/variant and budget with the CLI flags above,
   serializing runs so no shared daemon or project state was used.
3. After each run, record `runner.json` (token fields, `modelCalls`,
   `attempts`, `verify`) and `eval.json` (static checks, comprehension score /
   edit checks, changed files); for rc.6 baselines reuse the committed records.
4. Copy the measured values into [`results-rc10.json`](results-rc10.json) and
   render with `node benchmarks/oneshot/summarize.mjs` (default reads rc.10;
   `--results results-rc8.json --measurement rc8` renders the labelled prior
   rc.8 view).

The run-collection scripts live with the benchmark artifacts, not in this
repository; this package commits the structured data, methodology, and a
deterministic summary so the tables can be reproduced and audited without
re-running paid models. Adding a future rc follows [`schema.md`](schema.md).

## Known caveats

- **Runner vs agentic is not a token-by-token comparison.** The runner sends
  no harness system prompt, tool schemas or history, so only "tokens billed to
  the model" is comparable; the runner is invoked as CLI → model →
  `verify_patch`.
- **Variance is dominated by reasoning tokens** (Scenario C p2 at 8k budget:
  3,652–8,318; Nokia plain 30,480–85,545). Run-to-run spread is large at
  n=3.
- **Nokia plain mean is worse than rc.8 on this sample**: 63,790.67 (median
  51,311, range 41,203–98,858) vs rc.8's 38,606.67 (+65.23%). Plain r3 spent
  98,858 (85,545 reasoning, 2 model calls, 519.42 s); plain r2 (51,311)
  succeeded only after its first attempt hit the 300 s timeout and was
  retried. Per-run savings vs WITHOUT remain 94.99–97.91% fresh /
  96.47–98.53% archived.
- **Nokia zodchi 0/2 — not reported.** Both planned runs failed every attempt
  at the runner's 300 s model-request timeout with 0 tokens and no files.
  These are upstream model latency/timeout failures, not pack or eval
  failures; no 429/quota or HTTP 5xx occurred. No rc.10 zodchi token-saving
  figure is published; the prior rc.8 zodchi mean was 44,367 (n=2).
- **8k budget trade-off:** on p1 it cut the mean to 7,458.00 and still passed
  3/3 (mean 10.67/11 vs 10.33/11 at default); on p2 8k passed 3/3 at 11/11
  but 2/3 runs needed a second model call (`r53`/`r54` at 22,803 / 22,594;
  single-call `r55` at 10,663), so its mean 18,686.67 is above the default
  15,487.67.
- **Baseline caveats:** rc.6 plain fresh WITHOUT fails the 3-file static
  expectation; the archived `A_without_r2` is the static-passing plain
  reference. Both are shown. rc.6 zodchi WITH made 0 trace-mcp calls, so its
  delta is not attributable to trace-mcp. rc.6 Nokia plain WITH r1 is a token
  outlier (39 steps); n=2.
- **Quality depth:** static eval only; no functional browser test on Nokia and
  no phpunit/DB on Scenario C. `verify_patch` applied in attempt 1 on every
  p2/Nokia plain runner run; p1 is answer-only.
- **Zodchi published numbers are external** — a different model (GPT-6.x),
  harness (Codex CLI), prompt/constraints, baseline (three stubs, 55–128k low
  cells) and hidden gateway context; their quality is visual smoke with
  `functional_acceptance: null`. Percentages are not apples-to-apples; the
  table in `summarize.mjs` labels them as external.
- **Prior measurements are retained, not current:** `results-rc8.json` holds
  the rc.8 official runner results (Scenario C n=1 per prompt/budget, Nokia
  plain n=3 + zodchi n=2) and is rendered with `--results results-rc8.json
  --measurement rc8` for labelled comparison only.
