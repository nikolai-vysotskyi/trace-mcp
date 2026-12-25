---
title: "Token Benchmarks — One-Shot Runner and MCP Savings, Measured"
description: "Measured token cost of trace-mcp's one-shot runner and MCP workflow on greenfield and existing-code tasks, with baselines, Zodchi comparison and caveats."
category: benchmarks
updated: 2026-12-25
---

# Token Benchmarks — One-Shot Runner and MCP Savings

<script type="application/ld+json">
{
  "@context": "https://schema.org",
  "@type": "TechArticle",
  "headline": {{ page.title | jsonify }},
  "description": {{ page.description | jsonify }},
  "url": "https://trace-mcp.com/benchmarks.html",
  "datePublished": "2026-12-25",
  "dateModified": {{ page.updated | jsonify }},
  "author": {
    "@type": "Person",
    "name": "Nikolai Vysotskyi",
    "url": "https://github.com/nikolai-vysotskyi"
  },
  "publisher": {
    "@type": "Person",
    "name": "Nikolai Vysotskyi",
    "url": "https://github.com/nikolai-vysotskyi"
  },
  "mainEntityOfPage": {
    "@type": "WebPage",
    "@id": "https://trace-mcp.com/benchmarks.html"
  }
}
</script>

This page reports two measurements taken on 25 December 2026 (Asia/Dubai): the
headless one-shot runner (`trace-mcp oneshot`, 4.0.0-rc.8), and the agentic MCP
loop it replaces (4.0.0-rc.6), both against paired `WITHOUT trace-mcp`
baselines on two tasks. It also places our runner beside Zodchi's published
numbers, and says plainly which parts are comparable and which are not.

Every table carries its sample size, model, harness and build. Every number
traces to a named measurement artifact listed under
[Sources](#sources). Other benchmarks on this site measure different things:
the [PR review context benchmark](pr-context-benchmark.md) measures review
context cost on 60 real pull requests, [TOON savings](toon-savings.md)
measures output encoding, and the
[tool response token cost page](/perf/response-tokens/) measures per-tool
wire cost against an estimated file-reading baseline. Tool-level comparison
tables live on the [comparisons hub](comparisons.md).

## TL;DR

| Task (sample) | WITHOUT trace-mcp | Agentic one-shot rc.6 | `trace-mcp oneshot` rc.8 | Saved vs same-task baseline |
|---|---:|---:|---:|---:|
| Nokia 3310, plain prompt (baseline n=1; runner n=3) | 1,972,823 | 4,805,813 mean (n=2) | **38,607 mean** | **98.04%** |
| Nokia 3310, Zodchi-style prompt (baseline n=1; runner n=2) | 2,510,047 | 2,254,640 (n=1, 0 trace calls) | **44,367 mean** | **98.23%** |
| Scenario C, existing Laravel repo — understand (n=1) | 98,110 | 180,062 | **17,298** | **82.37%** |
| Scenario C — edit, verify, apply (n=1) | 166,515 | 149,846 | **20,186** | **87.88%** |
| Scenario C — mean of both prompts | 132,312.5 | 164,954 | **18,742** | **85.84%** |
| Nokia 3310, all runner runs (n=5) | 1,972,823 fresh / 2,804,344 archived | — | **40,911 mean** (median 42,447) | **97.93% / 98.54%** |

- **Headline:** in one model call per task, the runner cut total tokens by
  **97.93%** against our fresh plain baseline on Nokia 3310 (n=5) and by
  **85.84%** on the existing-code Scenario C mean (n=1 per prompt). The agentic
  rc.6 loop instead ranged from a 10% win to a 3.9× regression on the same
  tasks because the model kept looping after the pack.
- **Not a like-for-like win over Zodchi.** Our percentage is larger, but our
  baseline is 1.97–2.8M tokens against Zodchi's 55–128k low-effort cells, on a
  different model and harness. Our absolute runner totals (28.8–53.7k on
  Nokia, 17.3–20.3k on Scenario C) are above their published low cells
  (7,990–12,326). The [comparison section](#comparison-with-zodchis-published-numbers)
  spells out each axis.

## Figures

![Nokia 3310 total tokens per run: without trace-mcp 1,972,823; agentic one-shot mean 4,805,813; trace-mcp oneshot mean 40,911; Zodchi published 6.3 Astra low 11,013](images/benchmark-oneshot-tokens.svg)

_Figure 1 — Nokia 3310, total tokens per run on a log scale. The first three
bars share one model, harness family and task. The Zodchi bar is its published
6.3 Astra low cell (74,986 → 11,013, −85.3%) on a different model, harness and
baseline; it is shown for scale only._

![Savings against each arm's own baseline: runner 98.04% on Nokia plain, 85.84% on Scenario C mean; agentic one-shot −24.7% and −143.6%; Zodchi published 91.6% and 85.3%](images/benchmark-savings.svg)

_Figure 2 — percent fewer total tokens than each arm's own same-task WITHOUT
baseline. The agentic Nokia bar is clipped at −40%; the actual figure is
−143.6% (3.9× its baseline). Zodchi's bars are its published percentages
against its own baseline, not ours._

## What the one-shot runner does

`trace-mcp oneshot` (4.0.0-rc.8) is a headless single-call runner. For each
task it:

1. builds the deterministic task pack with the existing
   `get_task_context(mode:"pack")` code path;
2. makes exactly **one** OpenAI-compatible `/chat/completions` POST with
   messages `[system, user]` and no tools (system prompt ≤ ~500 tokens; user =
   task + pack JSON);
3. parses the JSON patch tolerantly (fences and similar; one repair call if
   invalid);
4. calls the existing `verify_patch(pack_id, patch, apply_on_pass:true)`
   directly — isolated copy, `node --check` / `php -l`, stale check, apply
   only on pass; it never writes project files itself;
5. on `ok:false`, sends the next call only a compact error block (≤ ~400
   tokens) with no transcript accumulation, stopping on `ok:true` or when
   attempts are exhausted.

`--mode answer` makes one call for a plain-text answer and skips verification
(comprehension). The pack builder and verifier are the same code the MCP tools
use; only the model loop is removed.

```bash
trace-mcp oneshot --task "Add a discount-code field to checkout" --root . --json
```

## Methodology

### Tasks

**Nokia 3310 (greenfield).** The same 198-byte Russian task Zodchi uses:
"Создайте Nokia 3310 с пиксельным экраном, игрой Змейка, составлением SMS и
визуализатором классического рингтона." Two prompt variants exist: **plain**
(exact 198-byte task in an empty git repo) and **zodchi-style** (the exact
362-byte preamble Zodchi gives its Codex arm plus the task, 560 bytes total).
The expected artefact is `index.html`, `style.css`, `app.js`; the static eval
checks those files exist, `<canvas>`, the snake/SMS/ringtone keywords, no
external URLs, and `node --check app.js`. The runner's `verify_patch` applies
the patch in an isolated copy and runs `node --check` on the JS.

**Scenario C (existing code).** A 626-file Laravel repository snapshot (452
files indexed at `trace add` time; DB: 508 files, 2,592 symbols, 7,549 edges,
125 routes, 94 migrations). Prompt **p1** is read-only comprehension and is
scored by an 11-point static answer check; prompt **p2** is an edit adding
`access_reason` values and admin visibility plus tests, scored by an 11-point
static check and PHP lint. The expected changed files are
`app/Http/Controllers/Leads/LeadController.php` and the Laravel feature test
`LeadContactGateTest.php`; anything else is a miss.

### Harness, model and builds

- **Model:** `opencode-go/deepseek-v4.1-flash#low` at low effort, the same for
  every arm in both the runner and agentic comparisons, sent to
  `https://opencode.ai/inference/go/openai/v1` (real endpoint, no proxy).
- **Agentic harness (rc.6):** OpenCode v2.6.7 (`--standalone --auto`, Code
  Mode), integration snapshot from master `28cdaedbe`, preset `minimal`, with
  the trace-mcp MCP server connected and the one-shot workflow available
  (`get_task_context(mode:"pack")` → `verify_patch(apply_on_pass:true)`).
- **Runner (rc.8):** `trace-mcp` CLI **4.0.0-rc.8** at master `fd79af831`
  (the build that ships the runner, #2156, and the OpenCode Go headers,
  #2157). It is invoked as a CLI; no harness system prompt, tool schema or
  prior history is sent, so those tokens do not exist in its total.
- **Isolation:** every run used its own `HOME`, `TMPDIR`, project copy and
  run-local `TRACE_MCP_DATA_DIR = TRACE_MCP_HOME = <run>/trace`,
  `TRACE_MCP_NO_DAEMON=1`, `TRACE_MCP_DAEMON_PORT=39999`, and the API key in a
  process-scoped env var (never written to summaries). `TRACE_MCP_AI_CONSENT=1`
  was process-scoped for the remote endpoint. The live `~/.trace` was
  unchanged (19 pre-existing `task_packs` files with identical names/mtimes,
  empty `verify_logs`), and no run called the live daemon on port 3741.
- **PHP:** 8.5.14 (`php -l`) for both the runner and agentic verification.

### Counting and quality

Total tokens are provider-reported **`input + cache_read + cache_write +
output + reasoning`**. The runner has no `cache_read` (no conversation to
cache). Reasoning is reported as a separate field by our provider and is added
in full, as is cached input (cache discounts change price, not token count).
`cost` was reported as 0.0 / not reported and is not used.

Quality checks are **static**, not full functional tests. The one-shot runs
verify `applied` files through `verify_patch`'s isolated checks (syntax, stale
detection, apply only on pass). Nokia has `node --check` plus the static eval;
Scenario C has `php -l` plus the static eval. No PHPUnit, database or browser
functional run was executed in these measurements — the same limitation
Zodchi documents for its visual smoke test.

### Dates and samples

| Measurement | Date (Asia/Dubai) | Build / model | Runs |
|---|---|---|---|
| Runner rc.8 — Nokia + Scenario C | 2026-12-25 | 4.0.0-rc.8 (`fd79af831`), `opencode-go/deepseek-v4.1-flash#low` | Nokia n=3 plain + n=2 zodchi; Scenario C n=1 per prompt and budget |
| Agentic one-shot rc.6 — Nokia | 2026-12-25 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=2 WITH plain, n=1 WITH zodchi, paired WITHOUT runs |
| Agentic one-shot rc.6 — Scenario C | 2026-12-25 01:13–01:18 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=1 per prompt (p1, p2) |
| Zodchi published | 2026-12-20 / 21 (read 2026-12-24) | GPT-6.x, Codex CLI 0.179.0 | site claims 286 pairs; downloaded final-four CSV has 60 pairs |

## Results: headline tables

**Sign convention:** in the **Saved vs WITHOUT** column, positive means fewer total tokens than the same-task WITHOUT baseline; negative means the arm spent more. Both tasks use this convention.

### Scenario C (existing Laravel repo)

| Task | WITHOUT trace-mcp | Agentic one-shot rc.6 | Runner rc.8 | Saved vs WITHOUT | Steps (runner) |
|---|---:|---:|---:|---:|---:|
| Scenario C p1 (comprehension) | 98,110 | 180,062 (−83.5% saved) | **17,298** (default budget) / **10,048** (8k budget) | **82.37%** / **89.76%** | 1 call, 0 verify |
| Scenario C p2 (edit, verify+apply) | 166,515 | 149,846 (+10.0% saved) | **20,186** (default) / **20,314** (8k) | **87.88%** / **87.80%** | 1 call, 1 attempt |
| Scenario C mean (p1+p2, default budget) | 132,312.5 | 164,954 | **18,742** | **85.84%** (88.64% lower than rc.6 WITH) | 1 call |

### Nokia 3310 (greenfield)

| Task | WITHOUT trace-mcp | Agentic one-shot rc.6 | Runner rc.8 | Saved vs WITHOUT | Steps (runner) |
|---|---:|---:|---:|---:|---:|
| Nokia 3310 plain, n=3 | 1,972,823 fresh / 2,804,344 archived | 7,713,983 / 1,897,642 (mean 4,805,813) | 28,794 / 42,447 / 44,579 → **mean 38,607**, median 42,447 | **98.04%** fresh / **98.62%** archived (99.20% lower than rc.6 mean) | 1 call, 1 attempt each |
| Nokia 3310 zodchi-prompt, n=2 | 2,510,047 (rc.6 zodchi WITHOUT) | 2,254,640 (rc.6, 0 trace calls) | 35,066 / 53,667 → **mean 44,367** | **98.23%** vs rc.6 zodchi WITHOUT; 97.75% fresh plain / 98.42% archived | 1 call, 1 attempt each |
| Nokia all runner (plain+zodchi, n=5) | 1,972,823 / 2,804,344 | — | **mean 40,911**, median 42,447 | **97.93%** / **98.54%** | 1 call, 1 attempt each |

Per-run savings against the fresh plain baseline (1,972,823) and the archived
baseline (2,804,344): plain **98.54 / 97.85 / 97.74%** and **98.97 / 98.49 /
98.41%**; zodchi-style **98.22 / 97.28%** and **98.75 / 98.09%** (against the
fresh plain and archived baselines respectively).

### Baselines (Nokia 3310)

| Baseline | Tokens | Runs | Static eval | Notes |
|---|---:|---:|---|---|
| Fresh plain WITHOUT (`O_plain_without_r1_rc6`) | 1,972,823 | 1 | fail, 4/6 | Built one self-contained `index.html` (40,813 B) instead of three files — reported as-is, not discarded |
| Archived plain WITHOUT (`A_without_r2`) | 2,804,344 | 1 | pass | The earlier static-passing three-file run; kept as the alternate baseline |
| Fresh zodchi-style WITHOUT (`O_zodchi_without_r1_rc6`) | 2,510,047 | 1 | pass, 6/6 | Same 560-byte prompt as the zodchi variant |
| Aborted plain WITHOUT attempt | 10,486,882 | 1 | not run | Killed externally by SIGTERM at ~1,249 s; preserved, **not used** in any figure |

Because the fresh plain baseline failed the three-file expectation, every
Nokia savings percentage above is also shown against the archived 2,804,344
run. Neither baseline was hand-picked after the fact: both are published
alongside the wins.

### Agentic one-shot rc.6 — what happened

The intended pack → `verify_patch(apply_on_pass:true)` → applied flow **did
run** in both WITH plain runs (each applied on attempt 1, in a run-local
`trace/` directory), but the model did not use it as the sole path.

| Run | Arm / variant | Total | Steps | Static eval | What happened |
|---|---|---:|---:|---|---|
| `O_plain_with_r1_rc6` | WITH / plain | 7,713,983 | 39 | pass 6/6 | Applied the pack, then spent ~40 host tool calls self-testing; 88 KB verify payload |
| `O_plain_with_r2_rc6` | WITH / plain | 1,897,642 | 16 | pass 6/6 | Applied on attempt 1, then self-tested and refined; second verify hit `stale` |
| `O_plain_without_r1_rc6` | WITHOUT / plain | 1,972,823 | 30 | fail 4/6 | Single-file HTML output (see baselines) |
| `O_zodchi_with_r1_rc6` | WITH / zodchi | 2,254,640 | 18 | pass 6/6 | MCP connected, **0 trace calls** — the +10.18% vs its WITHOUT is unrelated to trace-mcp |
| `O_zodchi_without_r1_rc6` | WITHOUT / zodchi | 2,510,047 | 23 | pass 6/6 | Baseline |

Plain WITH mean and median are both 4,805,813 (n=2) — **−143.60% saved** vs
the fresh plain baseline (2.44× the baseline) and **−71.37%** vs the archived
one. Plain r2 alone was +3.81% vs fresh and +32.33% vs archived. Cache reads
were 92–97% of every total; the one-shot flow did not stop the loop.

### Runner rc.8 — per-run table (both tasks)

| Run | Total | Prompt | Output | Reasoning | Model calls | Attempts | Verify | Eval |
|---|---:|---:|---:|---:|---:|---:|---|---|
| `C_p1_fixed_with_r6` | 17,298 | 16,272 | 410 | 616 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) |
| `C_p2_fixed_with_r6` | 20,186 | 16,170 | 1,279 | 2,737 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok |
| `C_p1_fixed_with_r7` (budget 8k) | 10,048 | 8,602 | 637 | 809 | 1 | 0 | n/a (answer) | pass 8/11 (miss: `user_has_lead_access`, `compute_is_paid`, `event_lead_model`) |
| `C_p2_fixed_with_r7` (budget 8k) | 20,314 | 8,494 | 999 | 10,821 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok |
| `O_plain_runner_r1_rc8` | 28,794 | 428 | 7,095 | 21,271 | 1 | 1 | ok, applied (3 files) | static 6/6 |
| `O_plain_runner_r2_rc8` | 42,447 | 426 | 11,291 | 30,730 | 1 | 1 | ok, applied (3 files) | static 6/6 |
| `O_plain_runner_r3_rc8` | 44,579 | 427 | 9,975 | 34,177 | 1 | 1 | ok, applied (3 files) | static 6/6 |
| `O_zodchi_runner_r1_rc8` | 35,066 | 585 | 7,415 | 27,066 | 1 | 1 | ok, applied (3 files) | static 6/6 |
| `O_zodchi_runner_r2_rc8` | 53,667 | 583 | 8,447 | 44,637 | 1 | 1 | ok, applied (3 files) | static 6/6 |

Wall time was 9.6–82 s for Scenario C and 144–294 s for Nokia (model
generation dominates). On every Scenario C p2 and Nokia run the runner JSON
reported `ok:true`, one model call, and `verify_patch` applied on attempt 1;
pack JSON and verify logs live under each run's isolated `trace/`
(`task_packs/<packId>.json`, `verify_logs/<packId>/attempt-1.log`).

## Results: Scenario C (existing Laravel repo)

### Agentic one-shot rc.6 (paired same-session baseline)

| Prompt / scope | WITHOUT | rc.6 WITH | Delta | Saved % | Ratio | Eval |
|---|---:|---:|---:|---:|---:|---|
| p1 comprehension (n=1) | 98,110 | 180,062 | +81,952 | **−83.5%** | 1.84× | pass 10/11 both |
| p2 edit (n=1) | 166,515 | 149,846 | −16,669 | **+10.0%** | 0.90× | pass 11/11 both |
| all (n=2) | mean 132,312.5 | mean 164,954 | +65,283 | **−24.7%** | 1.25× | — |

Both WITH runs started with `get_task_context(mode:"pack")`. p2's WITH run
called `verify_patch(apply_on_pass:true)` once and got `ok:true,
applied:true`, attempt 1/3, 2/2 PHP lint checks, changing only the two
expected files; the WITHOUT p2 run used one native edit and changed the same
two files. p1 WITH cost 1.84× its baseline because it still did search,
get_symbol, grep and read calls after the pack. Relative to rc.5 fresh
numbers, rc.6 WITH mean was −41.3% lower, but fresh WITHOUT also drifted
−16.7%; saved% improved from −77.1% to −24.7%. Sample is n=1 per prompt.

### Runner rc.8 (same rc.6 WITHOUT baselines)

- **p1 comprehension:** 17,298 vs 98,110 → **82.37% saved** (10/11, same
  single miss `event_lead_model`).
- **p2 edit:** 20,186 vs 166,515 → **87.88% saved**; `verify_patch` applied 2
  files on attempt 1, 11/11, PHP lint ok.
- **mean:** 18,742 vs 132,312.5 → **85.84% saved** (vs the rc.6 WITH mean of
  164,954: 88.64% lower).
- **8k budget:** p1 10,048 → **89.76% saved** but the answer check dropped to
  8/11 (two extra misses: `user_has_lead_access`, `compute_is_paid`); p2
  20,314 → **87.80% saved**, 11/11 (slightly more tokens than 20,186 because
  reasoning rose from 2,737 to 10,821 on this sample).

The agentic rc.6 WITH runs each used the pack once and then continued host
tool calls; the runner removed the loop, at the cost of a static quality gate
that checks files, answers and syntax rather than executing the app.

## Comparison with Zodchi's published numbers

**Zodchi is a different kind of product, and the difference matters when reading the percentages.** It is not a code-retrieval graph or MCP server: it turns a selected task into a constrained "task envelope" (goal, allowed files, checks), sends that to a model through a gateway, applies the patch in a separate copy, runs the project's checks (up to three attempts) and returns a verified patch or verified failure. Its published −91.6% mean over 45 model×effort cells is therefore a **workflow/gateway** effect on one code-generation task family, not evidence about retrieval; it compares a full agent harness with Zodchi's pipeline, so the savings conflate context restriction, task scripting, harness, tool surface and prompt framing. It is vendor-run, cells hold 3–5 runs, confidence intervals are wide at high effort (some lower bounds negative), and it has not been independently reproduced. Where a *retrieval* tool is the comparison, its numbers are not interchangeable with jCodeMunch's grep-top-3 benchmark, code-review-graph's whole-codebase number or ours.

### What Zodchi measures

Per the Zodchi site and its `codex-gateway-2026-12-20` benchmark branch
(read 2026-12-24):

- **Claim:** 286 paired runs, 9 models × 5 efforts, **−91.6% tokens on
  average**; cells usually hold 3 pairs. The downloadable final-four CSV has
  120 rows / 60 pairs (4 models × 5 efforts × 3 pairs).
- **Task:** the same 198-byte Nokia 3310 prompt. The Codex arm receives a
  362-byte preamble (`Work only in this clean project...`; 560 bytes total);
  the Zodchi arm's public prompt is the bare task, with constraints and JSON
  patch schema inside hidden gateway/system context.
- **Arm:** one writer generation through a gateway — input ≈5.0–5.1k tokens
  (≈3.3k cached prefix + ≈1.8k fresh), output 3–43k by effort, structured
  `diff.patch` edits applied by the gateway. No planner/reviewer loop and no
  tool loop; 2 of 120 rows were `delivered=False` (non-strict JSON, no-op
  edit). Checks and acceptance run afterward and do not count in tokens.
- **Baseline:** same base commit with three stub files (`index.html`,
  `style.css`, `app.js`); our plain and zodchi-style runs start from an empty
  git repo, not three stubs.
- **Quality:** visual smoke / headless Chrome at desktop and 390 px, with
  `functional_acceptance: null`; their README notes the smoke check does not
  prove Snake, SMS or ringtone behaviour.
- **Counting:** provider counters, `total = cached_input + uncached_input +
  output`, and `output` already includes reasoning (a subset, not added
  again); cache is counted at full tokens (the discount applies to price
  only).

### Published cells

| Model | Low: Codex → Zodchi | Medium: Codex → Zodchi | High: Codex → Zodchi |
|---|---|---|---|
| **6.3 Astra** | **74,986 → 11,013 (−85.3%)** | **127,840 → 12,326 (−90.4%)** | **820,748 → 27,409 (−96.7%)** |
| 6.2 Astra | 55,071 → 8,123 (−85.3%) | 57,765 → 8,556 (−85.2%) | 107,993 → 10,998 (−89.8%) |
| 6.2 Sol | 69,958 → 9,477 (−86.5%) | 141,972 → 12,569 (−91.1%) | 334,431 → 22,096 (−93.8%) |
| 6.1 Terra | 54,604 → 7,990 (−85%) | 70,479 → 7,775 (−89%) | 70,130 → 8,297 (−88%) |
| 6.1 Sol | 57,410 → 8,282 (−86%) | 95,541 → 11,352 (−88%) | 149,035 → 16,849 (−89%) |

For 6.3 Astra, the site's higher efforts read XHigh 1,992,948 → 89,091
(−96%) and Max 3,058,341 → 72,080 (−98%).

**The cliffs that matter:** (1) an absolute floor around **5–12k tokens** on
low/medium/high because input is ≈5k fixed and low/medium output is 3–6k;
(2) on low/medium the percentage caps near **85–91%** because their baseline
is only 55–128k, while high/xhigh/max baselines balloon to 0.3–4.4M and
percentages reach 93–98%; (3) low/medium cells are stable at n=3, high+
baselines are not (Codex Max 95% CI 1.4–4.7M).

### Apples-to-apples check

| Axis | Our runner (rc.8) | Zodchi published | Comparable? |
|---|---|---|---|
| Task prompt | Same 198-byte Nokia 3310 task; plain and zodchi-style variants | Same task, different starting repo (three stubs vs empty) and hidden gateway context | Partial |
| Model | `opencode-go/deepseek-v4.1-flash#low` | GPT-6.x (6.3 Astra, 6.2 Astra, 6.2 Sol, 6.1 Terra, 6.1 Sol) | No |
| Harness / arm | `trace-mcp oneshot` CLI: one OpenAI-compatible call, no tools, `verify_patch` after | One writer call via gateway, no tool loop, structured patch | Similar shape, different context |
| Baseline | Paired on our harness: 1,972,823 fresh plain / 2,804,344 archived | 55–128k on low cells, built from three stub files | No — order of magnitude |
| Quality gate | Isolated `verify_patch` (syntax/stale/apply only on pass) + static eval | Visual smoke, `functional_acceptance: null` | Ours stronger, both short of functional |
| Sample | Nokia n=5 total (3 plain + 2 zodchi); Scenario C n=1 per prompt (n=2 on p2 at 8k) | Site 286 pairs; cells typically n=3 | Not comparable in size |
| Token counting | input + cache_read + cache_write + output + reasoning (provider-reported) | cached + uncached + output (reasoning inside output), cache at full tokens | Close; both count full tokens |
| Absolute total | 28.8–53.7k Nokia; 17.3–20.3k Scenario C | Low cells 7,990–12,326; high 10,998–27,409; XHigh/Max higher | Ours is higher on low cells |

### What we can and cannot claim

- **Can claim:** on our own harness, model and paired baselines, the runner
  cuts total tokens by 97.93–98.62% on Nokia 3310 (n=5) and by 82.37–87.88%
  on Scenario C (mean 85.84%). As a percentage that is above Zodchi's
  published site mean of 91.6% and its low cells around 85.3% — while our
  Scenario C mean sits inside their low/medium range.
- **Cannot claim:** a like-for-like win, or an absolute-token win. Our
  baseline is 1.97–2.8M against their 55–128k, our model and harness differ,
  and our absolute runner totals are 28.8–53.7k against their 8–11k low
  cells. The runner's total is dominated by model reasoning and output
  (28–53k on Nokia); their low-effort model produced 3–6k output.
- **Can claim on quality, with scope:** every runner edit passed
  `verify_patch` (isolated copy, syntax check, stale check, apply only on
  pass) and the static eval; Scenario C p2 passed both PHP lint checks and
  11/11. That is stronger than a visual smoke check but still not a
  functional test, and no browser/SMS/ringtone or PHPUnit run was performed.

## Caveats

- **Small samples.** Runner n=3 plain, n=2 zodchi-style, one run per Scenario
  C prompt at the default budget (two at 8k on p2). The agentic rc.6 arm has
  n=2 on Nokia plain and n=1 per Scenario C prompt. Reasoning varies widely
  (Nokia 21k–45k; Scenario C p2 at 8k: 2,737 vs 10,821) and drives the
  spread.
- **The 8k budget is not free.** On p1 it cut tokens to 10,048 but lost two
  answer details (8/11 vs 10/11). On p2 it did not save tokens on this sample
  (20,314 vs 20,186) because reasoning rose; p2 stayed 11/11.
- **Runner is a CLI, not the agent.** Its total does not include a harness
  system prompt, tool schema or history because none is sent. It is not
  comparable token-by-token with agentic runs beyond "tokens billed to the
  model".
- **Static quality only.** Nokia checks expected files, canvas/keywords and
  `node --check`; Scenario C checks static answers, two-file scope and
  `php -l` (Herd PHP 8.5.14). No functional browser, PHPUnit or DB test was
  run; this is the same limitation Zodchi states for its smoke check.
- **Agentic rc.6 is noisy and partly confounded.** The WITH plain r1 outlier
  (7,713,983) vs r2 (1,897,642) comes from 39 vs 16 steps and self-testing
  after apply. The zodchi WITH run made zero trace-mcp calls, so its +10.18%
  delta is not attributable to trace-mcp. A preserved aborted WITHOUT attempt
  (SIGTERM at ~1,249 s, 61 steps) is reported but excluded from all figures.
- **The fresh plain baseline failed the three-file static check** (one
  `index.html` with inline CSS/JS, 4/6). The archived 2,804,344 baseline is
  the static-passing one; both comparisons are shown so neither can be
  cherry-picked.
- **Pack checks were empty in rc.6 Scenario C.** `verify_patch` linted only
  the changed files, so pack-level checks were not exercised. The rc.6
  one-shot pack was `mode:"create"` on an empty index for Nokia, so
  existing-code packs are only exercised by Scenario C.
- **rc.7 preview runs** (via a local header-injector proxy, before #2157)
  gave p1 17,923, p2 20,344, p1-8k 10,125, p2-8k 16,334, plain
  33,561/58,419/28,291, zodchi 36,188/33,120 — consistent with rc.8 and kept
  under `*_rc7proxy` / `*_rc7` directories for reference.
- **Scenario C rc.6 wall times are indicative only:** another measurement
  (Scenario C in `work_c/`) ran concurrently; tokens are the metric.

## Reproduction

The committed data and its deterministic renderer are in this repository:
`benchmarks/oneshot-runner/results-rc8.json` (the values reported below) and
`benchmarks/oneshot-runner/summarize.mjs`. Re-collecting a run needs a paid
model API key and the external harness described in
`benchmarks/oneshot-runner/methodology.md` — its run-driver scripts are **not**
in the public checkout, so the commands below are the invocation recorded in
the benchmark artifact directory, not a scripted path you can run from a clean
clone.

The runner is reproducible from the CLI:

```bash
# One patch attempt + verify_patch/apply; emits JSON on stdout
trace-mcp oneshot --task "Create a Nokia 3310 in a greenfield repo" \
  --root ./proj --json

# Comprehension: one plain-text call, no verification
trace-mcp oneshot --task "How does Lead access control work?" \
  --root ./repo --mode answer --json

# Tighter pack budget and explicit attempt cap
trace-mcp oneshot --task "..." --root ./repo --budget 8000 --max-attempts 3 --json
```

Credentials are read from `TRACE_MCP_ONESHOT_API_KEY`, falling back to
`OPENCODE_API_KEY`; `--api-key-env <NAME>` selects another variable. Options
include `--mode patch|answer`, `--files <csv>`, `--budget <n>`,
`--max-attempts <n>` (default: pack max attempts), `--model <id>`,
`--base-url <url>`, `--effort low|high|max`, `--no-apply` and `--json`.

Run isolation used in the benchmark:

```bash
RUN=/tmp/trace-bench-run
export HOME="$RUN/home" TMPDIR="$RUN/tmp"
export TRACE_MCP_DATA_DIR="$RUN/trace" TRACE_MCP_HOME="$RUN/trace"
export TRACE_MCP_NO_DAEMON=1 TRACE_MCP_DAEMON_PORT=39999
export TRACE_MCP_AI_CONSENT=1          # process-scoped, for the remote endpoint
export OPENCODE_API_KEY=...            # env only; never written to summaries
node dist/cli.js oneshot --task "..." --root "$RUN/proj" --json
```

The per-run driver scripts live in the private benchmark artifact directory
(not this repository) and create one run directory per arm with `summary.json`,
`eval.json`, `tools.json`, `out.json`, and (for WITH/runner runs)
`trace/task_packs/` and `trace/verify_logs/`. The command lines recorded there
were:

```bash
# Runner arm — Scenario C (fixed prompts; run 6 default budget, run 7 = 8k)
python3 work_c/run_runner_arm_c.py --prompt p2 --run 6 --tag fixed --trace-cli "$CLI"
python3 work_c/run_runner_arm_c.py --prompt p1 --run 6 --tag fixed --trace-cli "$CLI"
python3 work_c/run_runner_arm_c.py --prompt p2 --run 7 --tag fixed --trace-cli "$CLI" --budget 8000
python3 work_c/run_runner_arm_c.py --prompt p1 --run 7 --tag fixed --trace-cli "$CLI" --budget 8000

# Runner arm — Nokia 3310 (plain n=3, zodchi-style n=2)
python3 work_a_oneshot/run_runner_arm.py --variant plain --run 1 --tag rc8 --trace-cli "$CLI"
python3 work_a_oneshot/run_runner_arm.py --variant zodchi --run 1 --tag rc8 --trace-cli "$CLI"

# Agentic one-shot arm rc.6 (for comparison)
python3 work_a_oneshot/run_oneshot_arm.py --arm with --prompt-variant plain --run 1 --tag rc6 \
  --integration work/_integration_rc6 --trace-cli "$CLI" --timeout 1800
```

Whole runs are sequential. `--dry-run` validates paths before spending model
calls; `eval.json` records the static checks. None of the harnesses touch the
live `~/.trace`, `~/.config/opencode` or port 3741.

## Sources

All measurement artifacts are dated 25 December 2026 unless noted; each
number on this page is taken from one of them:

- **`benchmarks/oneshot-runner/results-rc8.json`** — committed structured copy
  of the official rc.8 runner results and rc.6 baselines (headline table,
  baseline comparisons, per-run records, wall times and the Zodchi comparison);
  rendered deterministically by `benchmarks/oneshot-runner/summarize.mjs`.
  `benchmarks/oneshot-runner/methodology.md` and `schema.md` document
  provenance, token accounting, task definitions and the record schema. The
  per-run markdown notes the numbers were first written in
  (`nokia-runner-benchmark-rc8.md`, `nokia-oneshot-rc6.md`,
  `nokia-scenario-c-oneshot-rc6.md`, `zodchi-benchmark-methodology.md`) live in
  the benchmark artifact directory and are not part of this repository.
- **`zodchi-benchmark-methodology.md`** (2026-12-24, benchmark artifact
  directory — not committed) — Zodchi site
  (`https://axisrow.github.io/zodchi/`) and `axisrow/zodchi` branches
  `codex-gateway-2026-12-20` / `nokia-3310-2026-12-21`,
  downloaded dataset `work_a_oneshot/zodchi-token-data.csv` (120 rows / 60
  pairs), published cells and cliffs.
- **`docs/_data/pr_context_bench.json`** (measured at 3.48.1, `e5ae1038`,
  22 December 2026) and **`docs/_data/pr_context_quality.json`** — the
  separate PR review context benchmark linked above.
- **`docs/_data/response_tokens.json`** (measured at 3.31.0, `76996eb9`,
  21 September 2026) — tool response cost, estimated baseline.
- **`docs/_data/benchmark_lab.json`** (3.33.0, `4e1ac4fd`, 26 September
  2026) — Benchmark Lab arms.

## Related

- [PR review context benchmark](pr-context-benchmark.md) — review context cost
  on 60 merged pull requests, with the quality half.
- [TOON output savings](toon-savings.md) and
  [tool response token cost](/perf/response-tokens/).
- [Comparisons hub](comparisons.md) — feature tables and each peer's own
  claims, with sources.
- Client guides: [Claude Code](clients/claude-code.md),
  [Codex CLI](clients/codex.md), [OpenCode](clients/opencode.md),
  [Orchestrator](clients/orchestrator.md).
- [How to reduce Claude Code token usage](reduce-claude-code-token-usage.md).
