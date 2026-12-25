# One-shot runner benchmark — methodology

Paired token and quality measurement of `trace-mcp oneshot`, the headless
single-call runner (`get_task_context(mode:"pack")` → one OpenAI-compatible
chat completion → `verify_patch`). The measured data is in
[`results-rc8.json`](results-rc8.json); all tables and savings percentages are
rendered deterministically from it by [`summarize.mjs`](summarize.mjs).

**Latest measurement:** rc.8, 2026-12-25 (Asia/Dubai). **No LLM/network calls
are needed to read or summarize the committed results.** Re-collecting a run
needs a paid model API key and the external harness described below; it is
never run in CI.

## Provenance (rc.8 official)

| Item | Value |
| --- | --- |
| trace-mcp | `4.0.0-rc.8`, master `fd79af831` (oneshot runner #2156 + OpenCode Go headers #2157) |
| Model | `opencode-go/deepseek-v4.1-flash#low` (same model/effort for every arm) |
| Endpoint | `https://opencode.ai/inference/go/openai/v1` (real, no proxy) |
| Source records | `nokia-runner-benchmark-rc8.md`, `nokia-scenario-c-oneshot-rc6.md`, `nokia-oneshot-rc6.md`, `zodchi-benchmark-methodology.md` (benchmark artifact directory, not this repo) |
| Run dirs | runner: `work_c/runs/C_p{1,2}_fixed_with_r{6,7}`, `work_a_oneshot/runs/O_{plain,zodchi}_runner_r*_rc8`; rc.6 baselines: `work_c/runs/C_p{1,2}_{prefix_without,fixed_with}_r5`, `work_a_oneshot/runs/O_*_rc6`, archive `work/A_without_r2` |
| Collected | Harness invoked the installed rc.8 CLI with an isolated HOME/TMPDIR/project and run-local trace data dir; provider-reported token counts recorded per run; static eval run on the produced files. |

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

## Tasks and arms

| Suite | Task | Variants / budgets |
| --- | --- | --- |
| Scenario C | Existing Laravel repo snapshot (626 files) | `p1` comprehension (read-only answer, no verify), `p2` edit with `verify_patch` apply; pack budgets default 16k and alternate 8k |
| Nokia 3310 | Greenfield empty repo: pixel screen, Snake, SMS, ringtone | `plain` 198-byte task; `zodchi` 362-byte preamble + task (560 bytes) |

Arms, always compared within the same harness and model:

- **Runner (rc.8)** — the one-shot CLI arm above. `modelCalls` is the number of
  chat completions (usually 1), `attempts` is the number of `verify_patch`
  attempts consumed (0 for answer mode, 1 when applied).
- **Fresh same-variant WITHOUT (rc.6)** — the agentic OpenCode baseline from
  the matching prompt/task, run with the same model and isolated setup:
  Scenario C `r5` per prompt; Nokia plain `O_plain_without_r1_rc6` and zodchi
  `O_zodchi_without_r1_rc6`. The rc.6 plain WITHOUT produced a single
  `index.html` and fails the 3-file static expectation (4/6); it is kept
  as-is, not discarded.
- **Archived plain WITHOUT (`A_without_r2`, 2,804,344 tokens)** — the older
  static-passing Nokia plain baseline, reported alongside the fresh baseline.
- **rc.6 agentic WITH** — included for context (it is what the one-shot runner
  replaces); not the headline arm.

Sample sizes: Scenario C runner `n=1` per prompt per budget; Nokia runner
`n=3` plain and `n=2` zodchi (`n=5` all runner). rc.6 baselines are `n=1` per
prompt/variant except rc.6 Nokia plain WITH (`n=2`). Do not over-read a single
sample.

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
  means fewer tokens than the baseline. The rc.8 writeup expresses the same
  reduction as a negative change (`−82.37%` = `82.37%` saved); `summarize.mjs`
  states its convention above the tables.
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

## How the rc.8 results were collected

1. Build/install the rc.8 CLI from `fd79af831`; snapshot the Scenario C repo
   and the greenfield Nokia project in isolated temp directories.
2. Run the runner once per task/variant and budget with the CLI flags above,
   serializing runs so no shared daemon or project state was used.
3. After each run, record `runner.json` (token fields, `modelCalls`,
   `attempts`, `verify`) and `eval.json` (static checks, comprehension score /
   edit checks, changed files); for rc.6 baselines read `summary.json`,
   `runner.json`/`eval.json` from their run directories and the reports.
4. Copy the measured values into [`results-rc8.json`](results-rc8.json) and
   render with `node benchmarks/oneshot-runner/summarize.mjs`.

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
  2,737 vs 10,821; Nokia 21k–45k). Run-to-run spread is large at these n.
- **8k budget trade-off:** on p1 it cuts tokens (17,298 → 10,048) but drops
  answer detail from 10/11 to 8/11; on p2 it gave no token win on this sample
  (20,186 → 20,314, reasoning variance) and stayed 11/11.
- **Baseline caveats:** rc.6 plain fresh WITHOUT fails the 3-file static
  expectation; the archived `A_without_r2` is the static-passing plain
  reference. Both are shown. rc.6 zodchi WITH made 0 trace-mcp calls, so its
  delta is not attributable to trace-mcp. rc.6 Nokia plain WITH r1 is a token
  outlier (39 steps); n=2.
- **Quality depth:** static eval only; no functional browser test on Nokia and
  no phpunit/DB on Scenario C. `verify_patch` applied in attempt 1 on every
  p2/Nokia runner run; p1 is answer-only.
- **Zodchi published numbers are external** — a different model (GPT-6.x),
  harness (Codex CLI), prompt/constraints, baseline (three stubs, 55–128k low
  cells) and hidden gateway context; their quality is visual smoke with
  `functional_acceptance: null`. Percentages are not apples-to-apples; the
  table in `summarize.mjs` labels them as external.
- rc.7 preview runs (local header-injector proxy, before #2157) were
  consistent with rc.8 and are kept under artifact `*_rc7` directories; they
  are not included in the official rc.8 numbers.
