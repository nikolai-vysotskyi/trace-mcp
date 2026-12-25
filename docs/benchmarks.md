---
title: "Token Benchmarks — One-Shot Runner and MCP Savings, Measured"
description: "Measured token cost of trace-mcp's one-shot runner and MCP workflow on greenfield and existing-code tasks, with baselines, Zodchi comparison and caveats."
category: benchmarks
updated: 2026-12-25
schema: benchmarks
---

# Token Benchmarks — One-Shot Runner and MCP Savings

`trace-mcp oneshot` (4.0.0-rc.10) builds one deterministic task pack, makes **one**
model call and verifies the patch. On paired `WITHOUT trace-mcp` baselines, on the
same model, it cut total tokens by **96.77%** on Nokia 3310 plain and **89.07%**
on an existing Laravel repo (Scenario C default mean; **90.12%** at 8k). This page
has the scorecard, the charts, a real worked example, then the full tables — every
number traces to [`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json)
and the sources at the bottom.

<div class="stat-grid" markdown="1">

<div class="stat-card" markdown="1">
<span class="stat-value">96.77%</span>
<span class="stat-label">fewer tokens · Nokia 3310 plain (n=3)</span>
<span class="stat-detail">63,790.67 mean vs 1,972,823 WITHOUT · 97.73% vs archived baseline</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">89.07%</span>
<span class="stat-label">fewer tokens · Scenario C mean, default (n=3 per prompt)</span>
<span class="stat-detail">14,464.67 mean vs 132,312.5 WITHOUT · 90.12% at 8k (13,072.33)</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">3/3</span>
<span class="stat-label">static eval pass · all four Scenario C cells</span>
<span class="stat-detail">p2 11/11 ×3 at both budgets · p1 mean 10.33/11 default, 10.67/11 at 8k</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">0/2</span>
<span class="stat-label">Nokia Zodchi-style · not reported</span>
<span class="stat-detail">both runs hit the 300 s model timeout · rc.8 prior 44,367 mean (n=2)</span>
</div>

</div>

**Read this with the caveats, not instead of them:**
- **Not a like-for-like win over Zodchi.** Our percentage is against a 1.97–2.8M
  token baseline on our model and harness; Zodchi's is against 55–128k low cells on
  GPT-6.x/Codex CLI. Our absolute runner totals are above their low cells. See
  [Comparison with Zodchi's published numbers](#comparison-with-zodchis-published-numbers).
- **The Nokia plain mean is worse than rc.8 on this sample, not better:**
  63,790.67 (median 51,311) vs rc.8's 38,606.67 (+65.23%). One run cost 98,858
  (85,545 reasoning, 2 calls) and one succeeded after a 300 s timeout retry.
- **Agentic rc.6 did not save:** it ranged from a 10.0% win to a 3.9× regression on
  the same tasks because the model kept looping after the pack.
- **Static quality gate only** — `verify_patch`, `node --check` / `php -l` and
  static evals; no functional browser, PHPUnit or database run.

## Charts

<figure>
  <img class="theme-light-only" src="images/benchmark-oneshot-tokens.svg" alt="Nokia 3310 total tokens per run: without trace-mcp 1,972,823; agentic one-shot mean 4,805,813; trace-mcp oneshot mean 63,790.67; Zodchi published 6.3 Astra low 11,013" width="1160" height="564" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-oneshot-tokens-dark.svg" alt="Nokia 3310 total tokens per run: without trace-mcp 1,972,823; agentic one-shot mean 4,805,813; trace-mcp oneshot mean 63,790.67; Zodchi published 6.3 Astra low 11,013" width="1160" height="564" loading="lazy">
  <figcaption><strong>Figure 1 — Nokia 3310, total tokens per run on a log scale.</strong> The first three bars share one model, harness family and task. Runner rc.10: 41,203 / 51,311 / 98,858, mean 63,790.67, median 51,311. The Zodchi bar is its published 6.3 Astra low cell (74,986 → 11,013, −85.3%) on a different model, harness and baseline — scale only.</figcaption>
</figure>

<figure>
  <img class="theme-light-only" src="images/benchmark-scenario-c.svg" alt="Scenario C total tokens per run: p1 comprehension WITHOUT 98,110, runner default 13,441.67, runner 8k 7,458.00; p2 edit WITHOUT 166,515, runner default 15,487.67, runner 8k 18,686.67" width="1160" height="560" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-scenario-c-dark.svg" alt="Scenario C total tokens per run: p1 comprehension WITHOUT 98,110, runner default 13,441.67, runner 8k 7,458.00; p2 edit WITHOUT 166,515, runner default 15,487.67, runner 8k 18,686.67" width="1160" height="560" loading="lazy">
  <figcaption><strong>Figure 2 — Scenario C (626-file Laravel repo), total tokens per run on a log scale.</strong> Runner n=3 per cell (bars are means), paired WITHOUT n=1 per prompt. Default budget 16k, alternate 8k. Lower is better.</figcaption>
</figure>

<figure>
  <img class="theme-light-only" src="images/benchmark-savings.svg" alt="Savings against each arm's own baseline: runner 96.77% on Nokia plain, 89.07% on Scenario C mean; agentic one-shot −24.7% and −143.6%; Zodchi published 91.6% and 85.3% on a different model and harness" width="1160" height="692" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-savings-dark.svg" alt="Savings against each arm's own baseline: runner 96.77% on Nokia plain, 89.07% on Scenario C mean; agentic one-shot −24.7% and −143.6%; Zodchi published 91.6% and 85.3% on a different model and harness" width="1160" height="692" loading="lazy">
  <figcaption><strong>Figure 3 — percent fewer total tokens than each arm's own same-task WITHOUT baseline.</strong> The agentic Nokia bar is clipped at −40%; the actual figure is −143.6% (3.9× its baseline). Zodchi's bars are its published percentages against its own baseline, not ours.</figcaption>
</figure>

## How the runner works in 3 steps

<figure>
  <img class="theme-light-only" src="images/oneshot-runner-flow.svg" alt="trace-mcp oneshot runner flow: task and repo to deterministic task pack, one model call, verify_patch in an isolated copy, applied patch or compact error retry" width="1160" height="300" loading="lazy">
  <img class="theme-dark-only" src="images/oneshot-runner-flow-dark.svg" alt="trace-mcp oneshot runner flow: task and repo to deterministic task pack, one model call, verify_patch in an isolated copy, applied patch or compact error retry" width="1160" height="300" loading="lazy">
  <figcaption><strong>Figure 4 — pack → one model call → <code>verify_patch</code>.</strong> The pack builder and verifier are the same code the MCP tools use; only the model/harness loop is removed.</figcaption>
</figure>

1. **Pack.** `trace-mcp oneshot` builds the deterministic task pack with the
   existing `get_task_context(mode:"pack")` code path — files, hashes, checks and a
   token budget (default 16k for an existing repo; 3k create default for an empty one).
2. **One call.** It makes exactly **one** OpenAI-compatible `/chat/completions` POST
   with `[system, user]` messages and no tools (system prompt ≤ ~500 tokens; user =
   task + pack JSON). The reply is parsed tolerantly as a JSON patch (or plain answer
   with `--mode answer`), with one repair call if invalid.
3. **Verify.** `verify_patch(pack_id, patch, apply_on_pass:true)` runs in an isolated
   copy: `node --check` / `php -l`, stale check, apply only on pass; the runner never
   writes project files itself. On `ok:false`, the next call gets only a compact error
   block (≤ ~400 tokens) with no transcript accumulation.

### A real worked example (rc.10 run records)

| Step | Scenario C p2 — edit + verify (`r50`) | Nokia 3310 plain (`r1`) |
|---|---|---|
| Sample prompt | the Scenario C edit prompt: add `access_reason` values and admin visibility plus tests, on a 626-file Laravel repo | the 198-byte Russian task: "Создайте Nokia 3310 с пиксельным экраном, игрой Змейка, составлением SMS и визуализатором классического рингтона." |
| Pack → request input | 11,825 prompt tokens (16k budget; full edit-target controller and full `LeadContactGateTest.php`), 0 tools | 297 prompt tokens (empty git repo, pack `mode:"create"`, 3k budget) |
| One model call | output 1,263 + reasoning 2,163 = 3,426 tokens | output 10,426 + reasoning 30,480 = 40,906 tokens |
| Result | `verify_patch`: applied 2 files, `php -l` ok; static eval 11/11; 1 call, 23.07 s | `verify_patch`: applied 3 files, `node --check` ok; static eval 6/6; 1 call, 203.70 s |
| Total vs WITHOUT | **15,251** vs 166,515 → **90.84%** fewer | **41,203** vs 1,972,823 → **97.91%** fewer |

Every run's exact record is in the expander at the bottom of this page; the
headline tables below are means over n=3.

```bash
trace-mcp oneshot --task "Add a discount-code field to checkout" --root . --json
```

## Results: headline tables

**Sign convention:** in **Saved vs WITHOUT**, positive means fewer total tokens than
the same-task WITHOUT baseline; negative means the arm spent more. In the rc.8 prior
comparison, **Δ total** is `(rc.10 − rc.8) / rc.8`, so negative means fewer tokens
than rc.8.

### Scenario C (existing Laravel repo)

| Task | WITHOUT trace-mcp | Agentic one-shot rc.6 | Runner rc.10 default (16k) | Runner rc.10 8k budget | Saved vs WITHOUT (default / 8k) | Eval (rc.10) |
|---|---:|---:|---:|---:|---:|---|
| Scenario C p1 (comprehension) | 98,110 | 180,062 (−83.5% saved) | **13,441.67** | **7,458.00** | **86.30%** / **92.40%** | default 3/3 pass (mean 10.33/11); 8k 3/3 pass (mean 10.67/11) |
| Scenario C p2 (edit, verify+apply) | 166,515 | 149,846 (+10.0% saved) | **15,487.67** | **18,686.67** | **90.70%** / **88.78%** | default 3/3 pass (11/11 ×3); 8k 3/3 pass (11/11 ×3; 2/3 runs used 2 calls) |
| Scenario C mean (p1+p2) | 132,312.5 | 164,954 | **14,464.67** | **13,072.33** | **89.07%** / **90.12%** | all four cells 3/3 pass |

_Labels: default means 16k; p1 is read-only answer mode, p2 runs `verify_patch`;
WITHOUT n=1 per prompt, runner n=3 per cell (12 runs). Static eval only; no PHPUnit,
database or browser run. p2@8k 2/3 runs used a second model call (`r53`/`r54` at
22,803 / 22,594; single-call `r55` at 10,663)._

### Nokia 3310 (greenfield)

| Task | WITHOUT trace-mcp | Agentic one-shot rc.6 | Runner rc.10 | Saved vs WITHOUT | Eval (rc.10) |
|---|---:|---:|---:|---:|---|
| Nokia 3310 plain, n=3 | 1,972,823 fresh / 2,804,344 archived | 7,713,983 / 1,897,642 (mean 4,805,813) | 41,203 / 51,311 / 98,858 → **mean 63,790.67**, median 51,311 | **96.77%** fresh / **97.73%** archived (98.67% lower than rc.6 mean) | static 3/3 (6/6 each) |
| Nokia 3310 Zodchi-style prompt, n=2 | 2,510,047 (rc.6 zodchi WITHOUT) | 2,254,640 (rc.6, 0 trace calls) | **not reported — 0/2 succeeded** (both attempts and retries hit the 300 s model timeout; 0 tokens; no files) | **not reported** (rc.8 prior: 44,367 mean, n=2) | 0/2 (0/6 each, no files) |

_Plain per-run savings against the fresh 1,972,823 baseline: 97.91 / 97.40 / 94.99%;
against the archived 2,804,344 baseline: 98.53 / 98.17 / 96.47%. The fresh plain
baseline failed the three-file static check (single `index.html`, 4/6); the archived
baseline is the static-passing three-file run, and both are shown so neither can be
cherry-picked. The 63,790.67 mean is pulled above the 51,311 median by `r3` (98,858,
85,545 reasoning, 2 calls, 519.42 s) and `r2` (51,311, succeeded after its first
attempt hit the 300 s timeout and was retried). On this n=3 sample rc.10's plain mean
is **+65.23% above rc.8's 38,606.67** — the median and per-run savings are the more
stable signals. Zodchi-style rc.10 produced no completed run, so no savings
percentage is reported for it._

## Comparison with Zodchi's published numbers

**Zodchi is a different kind of product, and the difference matters when reading the
percentages.** It is not a code-retrieval graph or MCP server: it turns a selected
task into a constrained "task envelope" (goal, allowed files, checks), sends that to
a model through a gateway, applies the patch in a separate copy, runs the project's
checks (up to three attempts) and returns a verified patch or verified failure. Its
published −91.6% mean over 45 model×effort cells is a **workflow/gateway** effect on
one code-generation task family, not evidence about retrieval; it compares a full
agent harness with Zodchi's pipeline, so the savings conflate context restriction,
task scripting, harness, tool surface and prompt framing. It is vendor-run, cells
hold 3–5 runs, confidence intervals are wide at high effort, and it has not been
independently reproduced.

| Axis | Our runner (rc.10) | Zodchi published | Comparable? |
|---|---|---|---|
| Task prompt | Same 198-byte Nokia 3310 task; plain and zodchi-style variants | Same task, different starting repo (three stubs vs empty) and hidden gateway context | Partial |
| Model | `opencode-go/deepseek-v4.1-flash#low` | GPT-6.x (6.3 Astra, 6.2 Astra, 6.2 Sol, 6.1 Terra, 6.1 Sol) | No |
| Harness / arm | `trace-mcp oneshot` CLI: one OpenAI-compatible call, no tools, `verify_patch` after | One writer call via gateway, no tool loop, structured patch | Similar shape, different context |
| Baseline | Paired on our harness: 1,972,823 fresh plain / 2,804,344 archived; Scenario C 98,110 / 166,515 | 55–128k on low cells, built from three stub files | No — order of magnitude |
| Quality gate | Isolated `verify_patch` + static eval; rc.10 Scenario C all four cells 3/3 pass | Visual smoke, `functional_acceptance: null` | Ours stronger, both short of functional |
| Sample | Nokia plain n=3, zodchi n=2 planned (0/2 succeeded); Scenario C n=3 per prompt and budget (12 runs) | Site 286 pairs; cells typically n=3 | Not comparable in size |
| Token counting | input + cache_read + cache_write + output + reasoning (provider-reported) | cached + uncached + output (reasoning inside output), cache at full tokens | Close; both count full tokens |
| Absolute total | Nokia plain 41.2–98.9k; Scenario C 7.1–22.8k (mean default 14,464.67) | Low cells 7,990–12,326; high 10,998–27,409; XHigh/Max higher | Above on Nokia; overlaps on Scenario C p1@8k (7,081–7,879) |

**What we can claim:** on our own harness, model and paired baselines, the runner
cuts total tokens by 96.77–97.73% on Nokia plain (n=3) and by 86.30–90.70% on
Scenario C default cells (mean 89.07%), 88.78–92.40% at 8k (mean 90.12%). As a
percentage our Nokia figure is above Zodchi's published site mean of 91.6% and its
low cells around 85.3%; our Scenario C default mean (89.07%) is below their site
mean and above their low cell. **What we cannot claim:** a like-for-like win, or an
absolute-token win. Our baseline is 1.97–2.8M against their 55–128k, our model and
harness differ, and our absolute runner totals are 7.1–98.9k against their
7,990–12,326 low cells. The runner's total is dominated by model reasoning and
output (Nokia plain reasoning 30.5–85.5k; Scenario C p2@8k reasoning 3.7–8.3k);
their low-effort model produced 3–6k output. Also, rc.10's Nokia plain mean is worse
than rc.8's on this sample, and rc.10 has no completed zodchi run.

**Quality, with scope:** every successful runner edit passed `verify_patch`
(isolated copy, syntax check, stale check, apply only on pass) and the static eval;
rc.10 Scenario C passed 3/3 on all four cells and Nokia plain passed static 6/6 ×3.
That is stronger than a visual smoke check but still not a functional test, and no
browser/SMS/ringtone or PHPUnit run was performed. Nokia zodchi produced no files
(0/2 upstream timeouts).

<details markdown="1">
<summary>Zodchi's published cells and what it measures</summary>

Per the Zodchi site and its `codex-gateway-2026-12-20` benchmark branch (read
2026-12-24):

- **Claim:** 286 paired runs, 9 models × 5 efforts, **−91.6% tokens on average**;
  cells usually hold 3 pairs. The downloadable final-four CSV has 120 rows / 60
  pairs (4 models × 5 efforts × 3 pairs).
- **Task:** the same 198-byte Nokia 3310 prompt. The Codex arm receives a 362-byte
  preamble (`Work only in this clean project...`; 560 bytes total); the Zodchi arm's
  public prompt is the bare task, with constraints and JSON patch schema inside
  hidden gateway/system context.
- **Arm:** one writer generation through a gateway — input ≈5.0–5.1k tokens
  (≈3.3k cached prefix + ≈1.8k fresh), output 3–43k by effort, structured
  `diff.patch` edits applied by the gateway. No planner/reviewer loop and no tool
  loop; 2 of 120 rows were `delivered=False`. Checks and acceptance run afterward
  and do not count in tokens.
- **Quality:** visual smoke / headless Chrome at desktop and 390 px, with
  `functional_acceptance: null`; their README notes the smoke check does not prove
  Snake, SMS or ringtone behaviour.
- **Counting:** provider counters, `total = cached_input + uncached_input + output`,
  and `output` already includes reasoning; cache is counted at full tokens.

| Model | Low: Codex → Zodchi | Medium: Codex → Zodchi | High: Codex → Zodchi |
|---|---|---|---|
| **6.3 Astra** | **74,986 → 11,013 (−85.3%)** | **127,840 → 12,326 (−90.4%)** | **820,748 → 27,409 (−96.7%)** |
| 6.2 Astra | 55,071 → 8,123 (−85.3%) | 57,765 → 8,556 (−85.2%) | 107,993 → 10,998 (−89.8%) |
| 6.2 Sol | 69,958 → 9,477 (−86.5%) | 141,972 → 12,569 (−91.1%) | 334,431 → 22,096 (−93.8%) |
| 6.1 Terra | 54,604 → 7,990 (−85%) | 70,479 → 7,775 (−89%) | 70,130 → 8,297 (−88%) |
| 6.1 Sol | 57,410 → 8,282 (−86%) | 95,541 → 11,352 (−88%) | 149,035 → 16,849 (−89%) |

For 6.3 Astra, the site's higher efforts read XHigh 1,992,948 → 89,091 (−96%) and
Max 3,058,341 → 72,080 (−98%).

**The cliffs that matter:** (1) an absolute floor around **5–12k tokens** on
low/medium/high because input is ≈5k fixed and low/medium output is 3–6k; (2) on
low/medium the percentage caps near **85–91%** because their baseline is only
55–128k, while high/xhigh/max baselines balloon to 0.3–4.4M and percentages reach
93–98%; (3) low/medium cells are stable at n=3, high+ baselines are not (Codex Max
95% CI 1.4–4.7M).

</details>

## Caveats

- **Small samples.** Runner n=3 per Scenario C cell (12 runs), n=3 Nokia plain, n=2
  zodchi planned (0/2 succeeded). The agentic rc.6 arm has n=2 on Nokia plain and
  n=1 per Scenario C prompt. Single model and low effort only. Reasoning varies
  widely (Scenario C p2@8k 3,652–8,318; Nokia plain 30,480–85,545) and drives the
  spread; small deltas are not statistically settled, and a same-code sanity build
  showed 1–14% cross-run spread on these cells.
- **Nokia plain is outlier-driven.** rc.10's n=3 mean is 63,790.67 (median 51,311,
  range 41,203–98,858) against rc.8's 38,606.67 (+65.23%). Run `r3` spent 98,858
  tokens (85,545 reasoning, 2 model calls, 519.42 s) and `r2` succeeded only after
  its first attempt hit the 300 s timeout. Do not read the mean as an improvement in
  token efficiency; the median and per-run savings vs WITHOUT (94.99–97.91% fresh)
  are the more stable signals.
- **Nokia zodchi 0/2 — not reported.** Both planned runs failed every attempt at
  the runner's 300 s model-request timeout with 0 tokens and no files. No 429/quota
  or HTTP 5xx occurred; these are upstream model latency/timeout failures, not pack
  or eval failures. No rc.10 zodchi token-saving figure is published. The rc.8 prior
  zodchi mean was 44,367 (n=2); rc.9 also had a zodchi timeout failure.
- **Retries and extra calls.** Plain `r2` used its one retry after the 300 s timeout
  and succeeded; plain `r3` used 2 model calls (one repair) and one verify attempt.
  Zodchi `r1`/`r2` each used one retry after a timeout and both failed again.
  Scenario C p2@8k `r53`/`r54` used 2 model calls and 2 verify attempts; `r55`
  succeeded on 1 call (10,663). No Scenario C run hit an upstream error or timeout.
- **8k budget effect.** On p1, 8k cut the mean to 7,458.00 and still passed 3/3
  (mean 10.67/11 vs 10.33/11 at default) — the rc.9 zero-pass comprehension
  regression is gone. On p2, 8k passed 3/3 at 11/11 but 2/3 runs needed a second
  model call; its mean 18,686.67 is above the default 15,487.67, and only the
  single-call run (10,663) is lower.
- **Runner is a CLI, not the agent.** Its total does not include a harness system
  prompt, tool schema or history because none is sent. It is not comparable
  token-by-token with agentic runs beyond "tokens billed to the model".
- **Static quality only.** Nokia checks expected files, canvas/keywords and
  `node --check`; Scenario C checks static answers, two-file scope and `php -l`
  (Herd PHP 8.5.14). No functional browser, PHPUnit or DB test was run; this is the
  same limitation Zodchi states for its smoke check. `verify_patch` proves only that
  the patch applies and changed files parse.
- **Agentic rc.6 is noisy and partly confounded.** The WITH plain `r1` outlier
  (7,713,983) vs `r2` (1,897,642) comes from 39 vs 16 steps and self-testing after
  apply. The zodchi WITH run made zero trace-mcp calls, so its +10.18% delta is not
  attributable to trace-mcp. A preserved aborted WITHOUT attempt (SIGTERM at
  ~1,249 s, 61 steps) is reported but excluded from all figures.
- **Pack checks were empty in rc.6 Scenario C.** `verify_patch` linted only the
  changed files, so pack-level checks were not exercised. The rc.6 one-shot pack
  was `mode:"create"` on an empty index for Nokia, so existing-code packs are only
  exercised by Scenario C.
- **rc.7 preview runs** (via a local header-injector proxy, before #2157) gave p1
  17,923, p2 20,344, p1-8k 10,125, p2-8k 16,334, plain 33,561/58,419/28,291, zodchi
  36,188/33,120 — consistent with rc.8 and kept for prior reference only.
- **Scenario C rc.6 wall times are indicative only:** another measurement ran
  concurrently; tokens are the metric.

## Methodology

<details markdown="1" id="methodology">
<summary>Methodology: tasks, harness, counting and samples</summary>

### Tasks

**Nokia 3310 (greenfield).** The same 198-byte Russian task Zodchi uses:
"Создайте Nokia 3310 с пиксельным экраном, игрой Змейка, составлением SMS и
визуализатором классического рингтона." Two prompt variants exist: **plain** (exact
198-byte task in an empty git repo) and **zodchi-style** (the exact 362-byte
preamble Zodchi gives its Codex arm plus the task, 560 bytes total). The expected
artefact is `index.html`, `style.css`, `app.js`; the static eval checks those files
exist, `<canvas>`, the snake/SMS/ringtone keywords, no external URLs, and
`node --check app.js`. The runner's `verify_patch` applies the patch in an isolated
copy and runs `node --check` on the JS.

**Scenario C (existing code).** A 626-file Laravel repository snapshot (452 files
indexed at `trace add` time; DB: 508 files, 2,592 symbols, 7,549 edges, 125 routes,
94 migrations). Prompt **p1** is read-only comprehension and is scored by an
11-point static answer check; prompt **p2** is an edit adding `access_reason` values
and admin visibility plus tests, scored by an 11-point static check and PHP lint.
The expected changed files are `app/Http/Controllers/Leads/LeadController.php` and
the Laravel feature test `LeadContactGateTest.php`; anything else is a miss.

### Harness, model and builds

- **Model:** `opencode-go/deepseek-v4.1-flash#low` at low effort, the same for
  every arm in both the runner and agentic comparisons, sent to
  `https://opencode.ai/inference/go/openai/v1` (real endpoint, no proxy).
- **Agentic harness (rc.6):** OpenCode v2.6.7 (`--standalone --auto`, Code Mode),
  integration snapshot from master `28cdaedbe`, preset `minimal`, with the
  trace-mcp MCP server connected and the one-shot workflow available
  (`get_task_context(mode:"pack")` → `verify_patch(apply_on_pass:true)`).
- **Runner (rc.10):** `trace-mcp` CLI **4.0.0-rc.10** at master `2e11e9c1e`
  (the shipped app-bundle CLI; the Rust binary in the same bundle also reports
  4.0.0-rc.10). It is invoked as a CLI; no harness system prompt, tool schema
  or prior history is sent, so those tokens do not exist in its total. The
  rc.10 pack selection keeps the full edit-target controller at 16k, retains
  the response tail at 8k, keeps `LeadContactGateTest.php` full at both
  budgets, and demotes the route file to a truncated head.
- **Isolation:** every run used its own `HOME`, `TMPDIR`, project copy and
  run-local `TRACE_MCP_DATA_DIR = TRACE_MCP_HOME = <run>/trace`,
  `TRACE_MCP_NO_DAEMON=1`, `TRACE_MCP_DAEMON_PORT=39999`, and the API key in a
  process-scoped env var (never written to summaries). `TRACE_MCP_AI_CONSENT=1`
  was process-scoped for the remote endpoint. Pack JSON and `verify_logs` lived
  under each run's isolated `trace/`; the live `~/.trace` was unchanged, and no
  run called the live daemon on port 3741.
- **PHP:** 8.5.14 (`php -l`) for both the runner and agentic verification.

### Counting and quality

Total tokens are provider-reported **`input + cache_read + cache_write + output +
reasoning`**. The runner has no `cache_read` (no conversation to cache). Reasoning
is reported as a separate field by our provider and is added in full, as is cached
input (cache discounts change price, not token count). `cost` was reported as 0.0 /
not reported and is not used.

Quality checks are **static**, not full functional tests. The one-shot runs verify
`applied` files through `verify_patch`'s isolated checks (syntax, stale detection,
apply only on pass). Nokia has `node --check` plus the static eval; Scenario C has
`php -l` plus the static eval. No PHPUnit, database or browser functional run was
executed in these measurements — the same limitation Zodchi documents for its visual
smoke test.

### Dates and samples

| Measurement | Date (Asia/Dubai) | Build / model | Runs |
|---|---|---|---|
| Runner rc.10 — Nokia + Scenario C | 2026-12-25 | 4.0.0-rc.10 (`2e11e9c1e`), `opencode-go/deepseek-v4.1-flash#low` | Scenario C n=3 per prompt and budget (12 runs); Nokia plain n=3; zodchi n=2 planned (0/2 succeeded — upstream 300 s model timeouts) |
| Runner rc.8 — prior reference only | 2026-12-25 | 4.0.0-rc.8 (`fd79af831`), same model | Scenario C n=1 per prompt and budget; Nokia plain n=3 + zodchi n=2 |
| Agentic one-shot rc.6 — Nokia | 2026-12-25 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=2 WITH plain, n=1 WITH zodchi, paired WITHOUT runs |
| Agentic one-shot rc.6 — Scenario C | 2026-12-25 01:13–01:18 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=1 per prompt (p1, p2) |
| Zodchi published | 2026-12-20 / 21 (read 2026-12-24) | GPT-6.x, Codex CLI 0.179.0 | site claims 286 pairs; downloaded final-four CSV has 60 pairs |

### rc.9 was held; rc.10 fixes pack selection

Measurements at 4.0.0-rc.9 were held: an A/B check found that the pack v2 truncation
regressed two Scenario C quality cells (p2 at 16k and p1 at 8k), where the pack hid
content the model needed to edit or answer. 4.0.0-rc.10 fixes selection and restores
eval pass rates — rc.10 verified 3/3 on all four Scenario C cells.

</details>

## Detailed results

<details markdown="1">
<summary>Per-run rc.10 records (17 runs, both tasks)</summary>

| Run | Total | Prompt | Output | Reasoning | Model calls | Attempts | Verify | Eval | Wall (s) |
|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `C_p2_fixed_with_r50` | 15,251 | 11,825 | 1,263 | 2,163 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 23.07 |
| `C_p2_fixed_with_r51` | 15,132 | 11,847 | 1,215 | 2,070 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 18.85 |
| `C_p2_fixed_with_r52` | 16,080 | 11,791 | 1,376 | 2,913 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 25.68 |
| `C_p2_fixed_with_r53` (8k budget) | 22,803 | 12,442 | 2,043 | 8,318 | 2 | 2 | ok, applied (2 files) | pass 11/11, PHP lint ok | 61.59 |
| `C_p2_fixed_with_r54` (8k budget) | 22,594 | 12,442 | 2,066 | 8,086 | 2 | 2 | ok, applied (2 files) | pass 11/11, PHP lint ok | 64.35 |
| `C_p2_fixed_with_r55` (8k budget) | 10,663 | 6,136 | 875 | 3,652 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 27.13 |
| `C_p1_fixed_with_r56` | 13,721 | 11,802 | 772 | 1,147 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) | 14.50 |
| `C_p1_fixed_with_r57` | 13,436 | 11,802 | 1,028 | 606 | 1 | 0 | n/a (answer) | pass 11/11 | 11.44 |
| `C_p1_fixed_with_r58` | 13,168 | 11,802 | 840 | 526 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) | 10.06 |
| `C_p1_fixed_with_r59` (8k budget) | 7,081 | 5,831 | 1,001 | 249 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) | 9.82 |
| `C_p1_fixed_with_r60` (8k budget) | 7,414 | 5,831 | 761 | 822 | 1 | 0 | n/a (answer) | pass 11/11 | 12.75 |
| `C_p1_fixed_with_r61` (8k budget) | 7,879 | 5,831 | 914 | 1,134 | 1 | 0 | n/a (answer) | pass 11/11 | 17.39 |
| `O_plain_runner_r1_rc10` | 41,203 | 297 | 10,426 | 30,480 | 1 | 1 | ok, applied (3 files) | static 6/6 | 203.70 |
| `O_plain_runner_r2_rc10` (retry) | 51,311 | 297 | 10,783 | 40,231 | 1 | 1 | ok, applied (3 files) | static 6/6 | 225.82 |
| `O_plain_runner_r3_rc10` | 98,858 | 620 | 12,693 | 85,545 | 2 | 1 | ok, applied (3 files) | static 6/6 | 519.42 |
| `O_zodchi_runner_r1_rc10` | 0 | 0 | 0 | 0 | 1 | 0 | failed — 300 s model timeout after retry | 0/6 (no files) | 300.60 |
| `O_zodchi_runner_r2_rc10` | 0 | 0 | 0 | 0 | 1 | 0 | failed — 300 s model timeout after retry | 0/6 (no files) | 300.23 |

Wall time was 9.82–64.35 s for Scenario C and 203.70–519.42 s for Nokia plain;
each failed zodchi attempt ran to the 300 s model timeout. On every successful
Scenario C p2 and Nokia plain run the runner JSON reported `ok:true` and
`verify_patch` applied (2 files for Scenario C p2, 3 for Nokia plain).
`C_p2_fixed_with_r53` / `r54` used 2 model calls and 2 verify attempts (only
the final successful verify wrote `attempt-1.log`); `r55` succeeded on 1 call.
Plain `r2`'s first attempt hit the 300 s timeout and succeeded on its retry;
plain `r3` used 2 calls (one repair). Both zodchi runs failed after a retry,
with 0 tokens and no files. Pack JSON and verify logs live under each run's
isolated `trace/` (`task_packs/<packId>.json`,
`verify_logs/<packId>/attempt-1.log`).

</details>

<details markdown="1">
<summary>Prior comparison — rc.8 official results (labelled prior)</summary>

The rc.8 official run (4.0.0-rc.8, `fd79af831`, same model; n=1 per Scenario C
prompt and budget; Nokia plain n=3, zodchi n=2) is retained as a prior
measurement in [`benchmarks/oneshot/results-rc8.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc8.json).
It is not the current result:

| Cell | rc.8 official | rc.10 mean (n=3) | Δ total | rc.8 eval | rc.10 eval |
|---|---:|---:|---:|---|---|
| Scenario C p1 @16k default | 17,298 | **13,441.67** | **−22.29%** | 10/11 | 3/3 pass (mean 10.33/11) |
| Scenario C p2 @16k default | 20,186 | **15,487.67** | **−23.28%** | 11/11 | 3/3 pass (11/11 ×3) |
| Scenario C default mean | 18,742 | **14,464.67** | **−22.82%** | — | 3/3 pass all cells |
| Scenario C p1 @8k | 10,048 | **7,458.00** | **−25.78%** | 8/11 | 3/3 pass (mean 10.67/11) |
| Scenario C p2 @8k | 20,314 | **18,686.67** | **−8.01%** | 11/11 | 3/3 pass (11/11 ×3) |
| Scenario C 8k mean | 15,181 | **13,072.33** | **−13.89%** | — | 3/3 pass all cells |
| Nokia plain mean (n=3) | 38,606.67 (median 42,447) | **63,790.67** (median 51,311) | **+65.23%** | static 3/3 | static 3/3 |
| Nokia zodchi mean (n=2) | 44,366.5 | **not reported** (0/2 timed out) | n/a | static 2/2 | 0/2 (no files) |

rc.8's per-run Scenario C totals were 17,298 / 20,186 at default and 10,048 /
20,314 at 8k; its Nokia plain runs were 28,794 / 42,447 / 44,579 and its
zodchi runs 35,066 / 53,667.

</details>

<details markdown="1">
<summary>Baselines (Nokia 3310)</summary>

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

</details>

<details markdown="1">
<summary>Agentic one-shot rc.6 — what happened</summary>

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

### Agentic one-shot rc.6 on Scenario C (paired same-session baseline)

| Prompt / scope | WITHOUT | rc.6 WITH | Delta | Saved % | Ratio | Eval |
|---|---:|---:|---:|---:|---:|---|
| p1 comprehension (n=1) | 98,110 | 180,062 | +81,952 | **−83.5%** | 1.84× | pass 10/11 both |
| p2 edit (n=1) | 166,515 | 149,846 | −16,669 | **+10.0%** | 0.90× | pass 11/11 both |
| all (n=2) | mean 132,312.5 | mean 164,954 | +65,283 | **−24.7%** | 1.25× | — |

Both WITH runs started with `get_task_context(mode:"pack")`. p2's WITH run
called `verify_patch(apply_on_pass:true)` once and got `ok:true, applied:true`,
attempt 1/3, 2/2 PHP lint checks, changing only the two expected files; the
WITHOUT p2 run used one native edit and changed the same two files. p1 WITH
cost 1.84× its baseline because it still did search, get_symbol, grep and read
calls after the pack. Relative to rc.5 fresh numbers, rc.6 WITH mean was
−41.3% lower, but fresh WITHOUT also drifted −16.7%; saved% improved from
−77.1% to −24.7%. Sample is n=1 per prompt.

</details>

## Reproduction

The committed data and its deterministic renderer are in this repository:
[`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json)
(the values reported above) and
[`benchmarks/oneshot/summarize.mjs`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/summarize.mjs)
(default reads rc10; pass `--results results-rc8.json --measurement rc8` for the
prior rc.8 view). `benchmarks/oneshot/results-rc8.json` keeps the prior rc.8
results and rc.6 baselines. Re-collecting a run needs a paid model API key and
the external harness described in `benchmarks/oneshot/methodology.md` — its
run-driver scripts are **not** in the public checkout, so the commands below are
the invocation recorded in the benchmark artifact directory, not a scripted path
you can run from a clean clone.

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

<details markdown="1">
<summary>Run isolation and recorded run identifiers</summary>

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
`eval.json`, `tools.json`, `out.json`, and (for runner runs) `trace/task_packs/`
and `trace/verify_logs/`. For rc.10 the recorded run identifiers were Scenario C
`r50`–`r52` (p2, default), `r53`–`r55` (p2, `--budget 8000`), `r56`–`r58` (p1,
default) and `r59`–`r61` (p1, 8k); Nokia plain `r1`–`r3` (`r2` retried once
after a 300 s timeout) and zodchi `r1`–`r2` (both attempts and retries timed out
at 300 s with 0 tokens). The rc.6 agentic baselines are unchanged and are
carried in the committed results files.

Whole runs are sequential. `--dry-run` validates paths before spending model
calls; `eval.json` records the static checks. None of the harnesses touch the
live `~/.trace`, `~/.config/opencode` or port 3741.

</details>

## Sources

All measurement artifacts are dated 25 December 2026 unless noted; each
number on this page is taken from one of them:

- **`benchmarks/oneshot/results-rc10.json`** — committed structured copy of
  the official rc.10 runner results and the unchanged rc.6 baselines
  (headline table, baseline comparisons, per-run records, wall times and the
  Zodchi comparison); rendered deterministically by
  `benchmarks/oneshot/summarize.mjs`. `benchmarks/oneshot/methodology.md` and
  `schema.md` document provenance, token accounting, task definitions and the
  record schema. The original per-run markdown notes live in the private
  benchmark artifact directory and are not part of this repository.
- **`benchmarks/oneshot/results-rc8.json`** — the prior rc.8 official runner
  results and rc.6 baselines, retained for the labelled prior comparison
  only.
- **Zodchi published reference** — the Zodchi site
  (`https://axisrow.github.io/zodchi/`) and `axisrow/zodchi` branches
  `codex-gateway-2026-12-20` / `nokia-3310-2026-12-21`; downloaded dataset
  120 rows / 60 pairs, published cells and cliffs.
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
