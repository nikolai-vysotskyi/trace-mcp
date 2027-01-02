---
title: "Token and Cost Benchmarks — trace-mcp oneshot"
description: "Paired trace-mcp oneshot benchmarks on a new Nokia 3310 page and a private existing app. Compare generation, prefill, costs and playable demos."
category: benchmarks
updated: 2027-01-02
schema: benchmarks
---

# Token and Cost Benchmarks

`trace-mcp oneshot` 4.1.0 uses one task pack and one model call on a successful first attempt. It verifies the patch in an isolated copy before applying it. You can run it with an existing Claude Code or Codex CLI login. The new-page prompt guides layout, typography, color and responsive details. Play the paired demos to see the difference on the same Nokia 3310 brief.

Across the six published model pairs, the one-shot arm used **80–95% fewer total tokens**. Claude Code reported **about 45–64% lower cost**. The sample is small: two runs per Claude arm and one per Codex arm. Claude used its default effort (medium), and Codex used medium. The 4.1.0 results used a local CLI bridge. The baseline was the stock Claude Code or Codex agent.

## Nokia build savings

The [paired dataset](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/docs/_data/nokia_homepage_benchmark.json)
uses the latest run for each model, effort level and arm. Each run builds the
same Nokia 3310 page from an empty project. A pair counts when both arms pass
their run's page and feature checks. Five of 21 pairs did not pass in both arms
and are excluded from these savings. See the [effort matrix](/effort.html) for
the task and example outputs. That matrix shows the earlier 27 December runs
for every model, including Codex; the savings above also include the newer
28 December Codex runs.

- **Prefill:** Median reduction of **99.17%** across 16 passing pairs, ranging from 91.20% to 99.99%. Input across those pairs, including cached input, fell from 19,403,394 to 233,164 tokens, a **98.80%** reduction in the total. The homepage's **up to 99.7%** is the largest combined saving for a priced Claude or GPT model across its passing efforts: Claude Opus 5.6 at 99.73% for low, medium and high effort together. The best priced single pair saved 99.82%; a local Qwen4 pair saved 99.99%.
- **Cost:** Total reported or list-price-equivalent cost fell from **$11.01 to $5.28** across 14 priced passing pairs, a **52.00%** reduction. Claude Code reported its own costs. Codex costs use API-equivalent pricing. The two unpriced local Qwen pairs count only toward prefill.

The 27 December Claude and local Qwen runs used trace-mcp 4.1.0. The newer
28 December Codex runs used trace-mcp 4.3.0 through the native Codex route.
This comparison pools results from those builds and applies to from-scratch
page creation. The separate 1–2 January 2027 [DeepSeek V4.1 Flash
reasoning-effort rerun](#deepseek-reasoning-effort) uses 3 runs per cell, a
180-minute cap and trace-mcp 4.6.0; its unknown-usage and failed runs are
reported on their own and are not pooled into these paired figures or the
homepage headline.

## DeepSeek V4.1 Flash by reasoning effort {#deepseek-reasoning-effort}

On 1–2 January 2027, the same Nokia 3310 page task was re-run on
`opencode-go/deepseek-v4.1-flash` through OpenCode Go at three reasoning settings
(low, high, max), 3 runs per cell and a 180-minute cap per run, with
`trace-mcp` 4.6.0 `oneshot` at its default settings (harness `fc54c1c7`). The
baseline is the stock OpenCode CLI agent loop. Medians read without → with. No
visual scores were recorded in this cohort.

| Effort | Passed | Median cost | Median time | Median input | Median output |
| --- | ---: | ---: | ---: | ---: | ---: |
| Low | 3/3 → 3/3 | $0.144 (n=1) → $0.060 | 1,945 s → 556 s (3.5× faster) | 10,040,291 (n=1) → 987 | 145,651 (n=1) → 96,678 |
| High | 1/3 → 3/3 | $0.261 (n=1) → $0.083 | 2,187 s → 676 s (3.2× faster) | 21,796,618 (n=1) → 987 | 251,391 (n=1) → 136,030 |
| Max | 1/3 → 3/3 | $0.335 (n=1) → $0.120 | 2,680 s → 1,222 s (2.2× faster) | 42,500,421 (n=1) → 987 | 272,202 (n=1) → 200,456 |

Wall times are medians over all three runs; token and cost medians are over the
runs with known usage.

Step by step:

- **Low:** 3/3 in both arms; median cost $0.144 → $0.060 (−59%); 3.5× faster
  (1,945 s → 556 s); median input 10,040,291 → 987 tokens; median output
  145,651 → 96,678.
- **High:** 1/3 → 3/3; median cost $0.261 → $0.083 (−68%); 3.2× faster
  (2,187 s → 676 s); median input 21,796,618 → 987; median output 251,391 →
  136,030.
- **Max:** 1/3 → 3/3; median cost $0.335 → $0.120 (−64%); 2.2× faster
  (2,680 s → 1,222 s); median input 42,500,421 → 987; median output 272,202 →
  200,456.

All 18 runs finished without hitting the 180-minute cap. Six without-arm runs
have unknown usage because one mid-run model call lost its usage to a transport
error (`read ECONNRESET` or `read ETIMEDOUT`), not because of a timeout; each
run continued with further calls that have known usage, so the run total is
unknown. Their tokens and cost are null and are never estimated or zeroed. In
high and max the single known-value baseline run failed its page check, and the
one passing baseline run in each cell (`high_without_r2`, `max_without_r3`) has
unknown usage, so the baseline cost shown is the failed run, not a
working-result cost. Two original max runs (`max_without_r3`, `max_with_r3`)
were cut off by the OpenCode Go weekly subscription limit (HTTP 429
`GoUsageLimitError`), set aside under `excluded` in the manifest and re-measured
the next day; they are not model results. `max/with` passed 3/3 even though one
run used three oneshot attempts (195,613 + 55,813 + 68,584 output tokens;
`attempts=3` in `result.json`).

Four of the five passing baseline runs (`low_without_r2`, `low_without_r3`,
`high_without_r2`, `max_without_r3`) passed the page check but had their
`file:///src/main.js` module script blocked by the `file://` CORS policy, so
their screenshots show bare, unstyled HTML rather than the working page. The
high and max baseline screenshots are from such runs; the low baseline
screenshot uses `low_without_r1`, which has no such defect, and none of the
oneshot runs has it.

No HTTP 4xx/5xx or 504 errors and no split fallback appear in the results.
Provider billing was the OpenCode Go subscription for every recorded call, and
cost is the recorded gateway list cost. This cohort is not pooled with the
paired savings above or with the earlier 28–29 December DeepSeek cohorts.

For `max/with`, the earlier `trace-mcp` 4.3.0 single-call run failed 0/3; a 4.5.0
rerun with `--split-files` passed 3/3 (median 251,934 output tokens, $0.1527).
The 4.6.0 default-oneshot cohort above passes 3/3 at a median 200,456 output
tokens and $0.1204. The cohorts remain separate measurements.

## Public-repository edits with MCP

In a separate [Haiku 5.5 benchmark of edits on public repositories](https://github.com/nikolai-vysotskyi/trace-mcp/tree/master/benchmarks/existing-repo),
using the MCP plugin with the agent used **12% more tokens** and cost **16% more**
than the stock agent. These runs used the MCP plugin for edits in existing
repositories, while the Nokia runs used oneshot to build from scratch.

## Generation, prefill and cost

Each cell shows **without trace-mcp → with `oneshot` 4.1.0** on the Nokia 3310 task. Figures are means per run. Generation includes reasoning. Prefill counts all input, including cached input.

| Model | Generation tokens | Prefill tokens | Cost |
| --- | ---: | ---: | ---: |
| Claude Haiku 5.5 | 61,371 → 67,029 | 916,244 → 1,820 | $0.0620 → $0.0339 |
| Claude Sonnet 5.6 | 21,941 → 19,640 | 400,204 → 1,798 | $0.4288 → $0.2009 |
| Claude Opus 5.6 | 46,758 → 33,986 | 478,532 → 1,794 | $1.8901 → $0.6887 |
| Codex GPT-6 Luna | 4,449 → 2,556 | 74,960 → 13,559 | $0.0038 → $0.0018 |
| Codex GPT-6.2 Sol | 12,153 → 9,450 | 244,905 → 15,261 | $0.1841 → $0.1046 |
| Codex GPT-6.3 Astra | 10,484 → 8,949 | 384,384 → 13,318 | $0.7239 → $0.3974 |

Most of the reduction came from prefill. Haiku generated **9% more** tokens, even as its total fell by **93%**. Cost fell less than total tokens because cached input is priced below fresh input and generation.

Claude costs are as reported by Claude Code. Codex costs are API-equivalent estimates, calculated per run using [OpenAI’s Standard short-context rates](https://developers.openai.com/api/docs/pricing), checked 27 December 2026. The calculation prices uncached input, cached input and generation separately. The [paired dataset](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/docs/_data/nokia_model_pairs.json) records the counts and rates used.

To see how the effort setting changes the result, [compare seven models at low, medium and high effort](/effort.html). That page has one run per cell, with a screenshot and a demo for each successful run.

## Paired demos on 4.1.0

The Sonnet, Opus, Sol and Astra one-shot runs build cohesive handset layouts. Haiku has keyboard-focus and SMS navigation defects. Luna is missing the number keypad and has ringtone visualizer defects. The demo notes below describe what happened in the browser.

{% include bench-matrix.html %}

## Earlier DeepSeek measurements

The release-candidate study measured the same Nokia brief and a private existing app on `opencode-go/deepseek-v4.1-flash#low`. The pack is the project context sent to the model. The private-app study used 16k- and 8k-token pack budgets.

<div class="stat-grid" markdown="1">

<div class="stat-card" markdown="1">
<span class="stat-value">96.77%</span>
<span class="stat-label">fewer tokens · Nokia 3310 from scratch (n=3)</span>
<span class="stat-detail">63,790.67 mean vs 1,972,823 WITHOUT</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">89.07%</span>
<span class="stat-label">fewer tokens · private existing app, both tasks (16k pack)</span>
<span class="stat-detail">14,464.67 mean vs 132,312.5 WITHOUT · 90.12% with the 8k pack</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">3/3</span>
<span class="stat-label">static eval pass · every private app task × pack</span>
<span class="stat-detail">all four combinations · Nokia 3310 3/3 at 6/6</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">0/2</span>
<span class="stat-label">Nokia 3310 — Zodchi-style prompt · not reported</span>
<span class="stat-detail">both runs hit the 300 s model timeout</span>
</div>

</div>

## Head to head — see it yourself

{% include bench-compare.html %}

### Run detail — Nokia 3310

The same 198-byte Russian task and the same model (`opencode-go/deepseek-v4.1-flash#low`), with and without `trace-mcp`.

| | WITHOUT trace-mcp (agentic baseline rc.6, n=1) | WITH trace-mcp `oneshot` (rc.10, n=3) |
|---|---:|---:|
| Total tokens | **1,972,823** | **63,790.67** mean / **51,311** median (41,203 / 51,311 / 98,858) |
| Calls / steps | 30 steps | 1–2 model calls |
| Wall time | 407.76 s | 204–519 s |
| Files produced | one 40.8 KB `index.html` (single file; canvas/snake/SMS/ringtone keywords present) | `index.html`, `app.js`, `style.css` |
| Checks | static eval 4/6 (the check expects 3 files and `node --check` on `app.js`) | `verify_patch` applied, `node --check` passed, static eval 6/6 on all 3 runs |

Saved vs WITHOUT: **96.77%** (mean) / **97.40%** (median). The baseline is n=1 and `oneshot` is n=3, so read the range, not just the mean. Playable runs: [WITHOUT trace-mcp](demos/nokia/without-trace-mcp/) · [WITH r1](demos/nokia/with-trace-mcp-r1/) · [WITH r2 (median, primary)](demos/nokia/with-trace-mcp-r2/) · [WITH r3](demos/nokia/with-trace-mcp-r3/).

## Charts

<figure>
  <img class="theme-light-only" src="images/benchmark-oneshot-tokens.svg" alt="Nokia 3310 from scratch, total tokens per run: WITHOUT trace-mcp 1,972,823; agentic rc.6 mean 4,805,813; trace-mcp oneshot 63,790.67; Zodchi published 6.3 Astra low 11,013" width="1160" height="500" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-oneshot-tokens-dark.svg" alt="Nokia 3310 from scratch, total tokens per run: WITHOUT trace-mcp 1,972,823; agentic rc.6 mean 4,805,813; trace-mcp oneshot 63,790.67; Zodchi published 6.3 Astra low 11,013" width="1160" height="500" loading="lazy">
  <figcaption><strong>Figure 1 — Nokia 3310 from scratch, total tokens per run (log scale).</strong> The Zodchi bar is its published 6.3 Astra low result on a different model and harness — scale only.</figcaption>
</figure>

<figure>
  <img class="theme-light-only" src="images/benchmark-existing-app.svg" alt="Private existing app, total tokens per run: understand the code WITHOUT 98,110, oneshot 16k pack 13,441.67, oneshot 8k pack 7,458.00; edit + verify WITHOUT 166,515, oneshot 16k pack 15,487.67, oneshot 8k pack 18,686.67" width="1160" height="505" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-existing-app-dark.svg" alt="Private existing app, total tokens per run: understand the code WITHOUT 98,110, oneshot 16k pack 13,441.67, oneshot 8k pack 7,458.00; edit + verify WITHOUT 166,515, oneshot 16k pack 15,487.67, oneshot 8k pack 18,686.67" width="1160" height="505" loading="lazy">
  <figcaption><strong>Figure 2 — Private existing app, total tokens per run (log scale).</strong> Bars are means of n=3; WITHOUT is n=1 per task.</figcaption>
</figure>

<figure>
  <img class="theme-light-only" src="images/benchmark-savings.svg" alt="Savings against each arm's own baseline: oneshot 96.77% on Nokia 3310 from scratch, 89.07% on the private existing app; agentic rc.6 −24.7% and −143.6%; Zodchi published 91.6% and 85.3% on a different model and harness" width="1160" height="620" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-savings-dark.svg" alt="Savings against each arm's own baseline: oneshot 96.77% on Nokia 3310 from scratch, 89.07% on the private existing app; agentic rc.6 −24.7% and −143.6%; Zodchi published 91.6% and 85.3% on a different model and harness" width="1160" height="620" loading="lazy">
  <figcaption><strong>Figure 3 — percent fewer total tokens than each arm's own same-task WITHOUT baseline.</strong> The agentic Nokia bar is clipped at −40% (actual −143.6%); Zodchi's bars are its published numbers, not ours.</figcaption>
</figure>

## Headline results

### Nokia 3310 from scratch

| Arm | Total tokens | Calls / steps | Saved vs WITHOUT | Eval |
|---|---:|---:|---:|---|
| WITHOUT trace-mcp (rc.6, n=1) | 1,972,823 fresh / 2,804,344 archived | 30 steps | — | 4/6 fresh; archived baseline passes |
| Agentic rc.6 (n=2) | 7,713,983 / 1,897,642 · mean 4,805,813 | 39 / 16 steps | −143.6% (mean) | 6/6 both |
| `oneshot` rc.10 (n=3) | 41,203 / 51,311 / 98,858 · **mean 63,790.67**, median 51,311 | 1–2 model calls | **96.77%** fresh / **97.73%** archived | 6/6 all 3 |

Per-run savings against the fresh 1,972,823 baseline: 97.91 / 97.40 / 94.99%; against the archived 2,804,344 baseline: 98.53 / 98.17 / 96.47%. The fresh baseline produced a single `index.html` and failed the static check; the archived baseline is the static-passing three-file run, and both are shown so neither can be cherry-picked. `oneshot` is 98.67% lower than the agentic rc.6 mean.

Nokia 3310 — Zodchi-style prompt (n=2): WITHOUT 2,510,047, agentic rc.6 2,254,640 (0 trace-mcp calls), `oneshot` **not reported — 0/2 succeeded** (both attempts and retries hit the 300 s model timeout; 0 tokens; no files; static 0/6). The rc.8 prior mean was 44,367 (n=2).

### Private existing app

| Task | WITHOUT | Agentic rc.6 | `oneshot` 16k pack | `oneshot` 8k pack | Saved (16k / 8k) |
|---|---:|---:|---:|---:|---:|
| Private existing app — understand the code | 98,110 | 180,062 | **13,441.67** | **7,458.00** | **86.30%** / **92.40%** |
| Private existing app — edit + verify | 166,515 | 149,846 | **15,487.67** | **18,686.67** | **90.70%** / **88.78%** |
| Private existing app — both tasks (average) | 132,312.5 | 164,954 | **14,464.67** | **13,072.33** | **89.07%** / **90.12%** |

_All four task × pack combinations pass static eval 3/3: understand the code scores a mean 10.33/11 at 16k and 10.67/11 at 8k; edit + verify scores 11/11 ×3 at both, and 2/3 runs at 8k needed a second model call. WITHOUT is n=1 per task (mean 132,312.5); `oneshot` is n=3 per task per pack (12 runs). Agentic rc.6 scored 10/11 on understand and 11/11 on edit + verify; its saved percentages are −83.5% and +10.0% (mean −24.7%). Static eval only; no test-suite, database or browser run._

The 8k edit + verify mean includes 22,803 / 22,594 for the two two-call runs and 10,663 for the single-call run.

## Caveats

- **Small samples.** `oneshot` n=3 per task and pack (12 private app runs, 3 Nokia runs); WITHOUT n=1; agentic rc.6 n=2 on Nokia and n=1 per private app task. One model, low effort; reasoning varies widely (private-app edit + verify at 8k: 3,652–8,318; Nokia from scratch: 30,480–85,545 tokens), so small deltas are not settled.
- **Static quality gate only.** `verify_patch`, `node --check` or a syntax check and static evals; no functional browser, test-suite or database run. `verify_patch` proves only that the patch applies and changed files parse.
- **Nokia mean is outlier-driven.** 63,790.67 mean vs 51,311 median (range 41,203–98,858); run `r3` used 98,858 tokens (85,545 reasoning, 2 calls, 519.42 s) and `r2` succeeded after a 300 s timeout retry. That mean is **+65.23% above rc.8's 38,606.67** on this sample; the median and per-run savings (94.99–97.91%) are the more stable signals. Zodchi-style prompt: 0/2 succeeded, not reported.
- **Zodchi is not like-for-like.** Its published numbers are on GPT-6.x / Codex CLI against a 55–128k baseline, not our model or harness, so a higher percentage does not mean lower absolute tokens. [Details below](#comparison-with-zodchis-published-numbers).

<details markdown="1" id="methodology">
<summary>Methodology: tasks, harness, counting and samples</summary>

<figure>
  <img class="theme-light-only" src="images/oneshot-runner-flow.svg" alt="trace-mcp oneshot runner flow: task and repo to deterministic task pack, one model call, verify_patch in an isolated copy, applied patch or compact error retry" width="1160" height="300" loading="lazy">
  <img class="theme-dark-only" src="images/oneshot-runner-flow-dark.svg" alt="trace-mcp oneshot runner flow: task and repo to deterministic task pack, one model call, verify_patch in an isolated copy, applied patch or compact error retry" width="1160" height="300" loading="lazy">
  <figcaption><strong>Figure 4 — pack → one model call → <code>verify_patch</code>.</strong> The pack builder and verifier are the same code the MCP tools use; only the model/harness loop is removed.</figcaption>
</figure>

1. **Pack.** `trace-mcp oneshot` builds the deterministic task pack with the existing `get_task_context(mode:"pack")` code path — files, hashes, checks and a token budget (16k pack default for an existing repo; 3k create default for an empty one).
2. **One call.** It makes exactly **one** OpenAI-compatible `/chat/completions` POST with `[system, user]` messages and no tools (system prompt ≤ ~500 tokens; user = task + pack JSON). The reply is parsed tolerantly as a JSON patch (or plain answer with `--mode answer`), with one repair call if invalid.
3. **Verify.** `verify_patch(pack_id, patch, apply_on_pass:true)` runs in an isolated copy: `node --check` or a syntax check, stale check, apply only on pass; the runner never writes project files itself. On `ok:false`, the next call gets only a compact error block (≤ ~400 tokens) with no transcript accumulation.

### Tasks

**Nokia 3310 (from scratch).** The same 198-byte Russian task Zodchi uses: "Создайте Nokia 3310 с пиксельным экраном, игрой Змейка, составлением SMS и визуализатором классического рингтона." Two prompt variants exist: **from scratch** (exact 198-byte task in an empty git repo) and **Zodchi-style prompt** (the exact 362-byte preamble Zodchi gives its Codex arm plus the task, 560 bytes total). The expected artefact is `index.html`, `style.css`, `app.js`; the static eval checks those files exist, `<canvas>`, the snake/SMS/ringtone keywords, no external URLs, and `node --check app.js`. The runner's `verify_patch` applies the patch in an isolated copy and runs `node --check` on the JS.

**Private existing app.** A private web application that is not part of this repository; its stack, layout and domain are not published. **Understand the code** is read-only comprehension, scored by an 11-point static answer check. **Edit + verify** is a small change to one controller and its test, scored by an 11-point static check and a syntax check; a change to any other file is a miss. Because the project is private, these two tasks cannot be reproduced from this repository.

### Harness, model and builds

- **Model:** `opencode-go/deepseek-v4.1-flash#low` at low effort, the same for every arm in both the runner and agentic comparisons, sent to `https://opencode.ai/inference/go/openai/v1` (real endpoint, no proxy).
- **Agentic harness (rc.6):** OpenCode v2.6.7 (`--standalone --auto`, Code Mode), integration snapshot from master `28cdaedbe`, preset `minimal`, with the trace-mcp MCP server connected and the one-shot workflow available (`get_task_context(mode:"pack")` → `verify_patch(apply_on_pass:true)`).
- **Runner (rc.10):** `trace-mcp` CLI **4.0.0-rc.10** at master `2e11e9c1e` (the shipped app-bundle CLI; the Rust binary in the same bundle also reports 4.0.0-rc.10). It is invoked as a CLI; no harness system prompt, tool schema or prior history is sent, so those tokens do not exist in its total. The rc.10 pack selection keeps the full edit-target controller at the 16k pack, retains the response tail at 8k, keeps `the feature test` full at both packs, and demotes the route file to a truncated head.
- **Isolation:** every run used its own `HOME`, `TMPDIR`, project copy and run-local `TRACE_MCP_DATA_DIR = TRACE_MCP_HOME = <run>/trace`, `TRACE_MCP_NO_DAEMON=1`, `TRACE_MCP_DAEMON_PORT=39999`, and the API key in a process-scoped env var (never written to summaries). `TRACE_MCP_AI_CONSENT=1` was process-scoped for the remote endpoint. Pack JSON and `verify_logs` lived under each run's isolated `trace/`; the live `~/.trace` was unchanged, and no run called the live daemon on port 3741.

### Counting and quality

Total tokens are provider-reported **`input + cache_read + cache_write + output + reasoning`**. The runner has no `cache_read` (no conversation to cache). Reasoning is reported as a separate field by our provider and is added in full, as is cached input (cache discounts change price, not token count). `cost` was reported as 0.0 / not reported and is not used.

Quality checks are **static**, not full functional tests. The one-shot runs verify `applied` files through `verify_patch`'s isolated checks (syntax, stale detection, apply only on pass). Nokia has `node --check` plus the static eval; the private app has a syntax check plus the static eval. No test-suite, database or browser functional run was executed in these measurements — the same limitation Zodchi documents for its visual smoke test. The runner is a CLI, not the agent: its total excludes a harness system prompt, tool schema or history because none is sent, so it is not comparable token-by-token with agentic runs beyond "tokens billed to the model".

### Dates and samples

| Measurement | Date (Asia/Dubai) | Build / model | Runs |
|---|---|---|---|
| `oneshot` rc.10 — Nokia + private app | 2026-12-25 | 4.0.0-rc.10 (`2e11e9c1e`), `opencode-go/deepseek-v4.1-flash#low` | private app n=3 per task and pack (12 runs); Nokia from scratch n=3; Zodchi-style prompt n=2 planned (0/2 succeeded — upstream 300 s model timeouts) |
| `oneshot` rc.8 — prior reference only | 2026-12-25 | 4.0.0-rc.8 (`fd79af831`), same model | private app n=1 per task and pack; Nokia from scratch n=3 + Zodchi-style prompt n=2 |
| Agentic rc.6 — Nokia | 2026-12-25 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=2 WITH from scratch, n=1 WITH Zodchi-style prompt, paired WITHOUT runs |
| Agentic rc.6 — private app | 2026-12-25 01:13–01:18 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=1 per task (understand, edit + verify) |
| Zodchi published | 2026-12-20 / 21 (read 2026-12-24) | GPT-6.x, Codex CLI 0.179.0 | site claims 286 pairs; downloaded final-four CSV has 60 pairs |

### rc.9 was held; rc.10 fixes pack selection

Measurements at 4.0.0-rc.9 were held: an A/B check found that the pack v2 truncation regressed two private app quality checks (edit + verify at the 16k pack and understand the code at 8k), where the pack hid content the model needed to edit or answer. 4.0.0-rc.10 fixes selection and restores eval pass rates — 3/3 on all four private app task × pack combinations.

</details>

<details markdown="1" id="comparison-with-zodchis-published-numbers">
<summary>Comparison with Zodchi's published numbers</summary>

**Zodchi is a different kind of product, and the difference matters when reading the percentages.** It is not a code-retrieval graph or MCP server: it turns a selected task into a constrained "task envelope" (goal, allowed files, checks), sends that to a model through a gateway, applies the patch in a separate copy, runs the project's checks (up to three attempts) and returns a verified patch or verified failure. Its published −91.6% mean over 45 model×effort cells is a **workflow/gateway** effect on one code-generation task family, not evidence about retrieval; it compares a full agent harness with Zodchi's pipeline, so the savings conflate context restriction, task scripting, harness, tool surface and prompt framing. It is vendor-run, cells hold 3–5 runs, confidence intervals are wide at high effort, and it has not been independently reproduced.

| Axis | Our runner (rc.10) | Zodchi published | Comparable? |
|---|---|---|---|
| Task prompt | Same 198-byte Nokia 3310 task; from-scratch and Zodchi-style prompt variants | Same task, different starting repo (three stubs vs empty) and hidden gateway context | Partial |
| Model | `opencode-go/deepseek-v4.1-flash#low` | GPT-6.x (6.3 Astra, 6.2 Astra, 6.2 Sol, 6.1 Terra, 6.1 Sol) | No |
| Harness / arm | `trace-mcp oneshot` CLI: one OpenAI-compatible call, no tools, `verify_patch` after | One writer call via gateway, no tool loop, structured patch | Similar shape, different context |
| Baseline | Paired on our harness: 1,972,823 fresh from scratch / 2,804,344 archived; private existing app 98,110 / 166,515 | 55–128k on low cells, built from three stub files | No — order of magnitude |
| Quality gate | Isolated `verify_patch` + static eval; rc.10 private app all four combinations 3/3 pass | Visual smoke, `functional_acceptance: null` | Ours stronger, both short of functional |
| Sample | Nokia from scratch n=3, Zodchi-style prompt n=2 planned (0/2 succeeded); private app n=3 per task and pack (12 runs) | Site 286 pairs; cells typically n=3 | Not comparable in size |
| Token counting | input + cache_read + cache_write + output + reasoning (provider-reported) | cached + uncached + output (reasoning inside output), cache at full tokens | Close; both count full tokens |
| Absolute total | Nokia from scratch 41.2–98.9k; private app 7.1–22.8k (mean 14,464.67) | Low cells 7,990–12,326; high 10,998–27,409; XHigh/Max higher | Above on Nokia; overlaps on private app understand at 8k (7,081–7,879) |

**What we can claim:** on our own harness, model and paired baselines, the runner cuts total tokens by 96.77–97.73% on Nokia 3310 from scratch (n=3) and by 86.30–90.70% on the private existing app at the 16k pack (mean 89.07%), 88.78–92.40% at 8k (mean 90.12%). As a percentage our Nokia figure is above Zodchi's published site mean of 91.6% and its low cells around 85.3%; our private app 16k-pack mean (89.07%) is below their site mean and above their low cell. **What we cannot claim:** a like-for-like win, or an absolute-token win. Our baseline is 1.97–2.8M against their 55–128k, our model and harness differ, and our absolute runner totals are 7.1–98.9k against their 7,990–12,326 low cells. The runner's total is dominated by model reasoning and output (Nokia from scratch reasoning 30.5–85.5k; private app edit + verify at 8k reasoning 3.7–8.3k); their low-effort model produced 3–6k output. Also, rc.10's Nokia from scratch mean is worse than rc.8's on this sample, and rc.10 has no completed Zodchi-style prompt run.

**Quality, with scope:** every successful runner edit passed `verify_patch` (isolated copy, syntax check, stale check, apply only on pass) and the static eval; rc.10 passed 3/3 on all four private app combinations and Nokia from scratch passed static 6/6 ×3. That is stronger than a visual smoke check but still not a functional test, and no browser/SMS/ringtone or test-suite run was performed. Nokia Zodchi-style prompt produced no files (0/2 upstream timeouts).

### Zodchi's published cells and what it measures

Per the Zodchi site and its `codex-gateway-2026-12-20` benchmark branch (read 2026-12-24):

- **Claim:** 286 paired runs, 9 models × 5 efforts, **−91.6% tokens on average**; cells usually hold 3 pairs. The downloadable final-four CSV has 120 rows / 60 pairs (4 models × 5 efforts × 3 pairs).
- **Task:** the same 198-byte Nokia 3310 prompt. The Codex arm receives a 362-byte preamble (`Work only in this clean project...`; 560 bytes total); the Zodchi arm's public prompt is the bare task, with constraints and JSON patch schema inside hidden gateway/system context.
- **Arm:** one writer generation through a gateway — input ≈5.0–5.1k tokens (≈3.3k cached prefix + ≈1.8k fresh), output 3–43k by effort, structured `diff.patch` edits applied by the gateway. No planner/reviewer loop and no tool loop; 2 of 120 rows were `delivered=False`. Checks and acceptance run afterward and do not count in tokens.
- **Quality:** visual smoke / headless Chrome at desktop and 390 px, with `functional_acceptance: null`; their README notes the smoke check does not prove Snake, SMS or ringtone behaviour.
- **Counting:** provider counters, `total = cached_input + uncached_input + output`, and `output` already includes reasoning; cache is counted at full tokens.

| Model | Low: Codex → Zodchi | Medium: Codex → Zodchi | High: Codex → Zodchi |
|---|---|---|---|
| **6.3 Astra** | **74,986 → 11,013 (−85.3%)** | **127,840 → 12,326 (−90.4%)** | **820,748 → 27,409 (−96.7%)** |
| 6.2 Astra | 55,071 → 8,123 (−85.3%) | 57,765 → 8,556 (−85.2%) | 107,993 → 10,998 (−89.8%) |
| 6.2 Sol | 69,958 → 9,477 (−86.5%) | 141,972 → 12,569 (−91.1%) | 334,431 → 22,096 (−93.8%) |
| 6.1 Terra | 54,604 → 7,990 (−85%) | 70,479 → 7,775 (−89%) | 70,130 → 8,297 (−88%) |
| 6.1 Sol | 57,410 → 8,282 (−86%) | 95,541 → 11,352 (−88%) | 149,035 → 16,849 (−89%) |

For 6.3 Astra, the site's higher efforts read XHigh 1,992,948 → 89,091 (−96%) and Max 3,058,341 → 72,080 (−98%).

**The cliffs that matter:** (1) an absolute floor around **5–12k tokens** on low/medium/high because input is ≈5k fixed and low/medium output is 3–6k; (2) on low/medium the percentage caps near **85–91%** because their baseline is only 55–128k, while high/xhigh/max baselines balloon to 0.3–4.4M and percentages reach 93–98%; (3) low/medium cells are stable at n=3, high+ baselines are not (Codex Max 95% CI 1.4–4.7M).

</details>

<details markdown="1">
<summary>Per-run records, baselines and prior builds</summary>

### Per-run rc.10 records (17 runs, both tasks)

| Run | Total | Prompt | Output | Reasoning | Model calls | Attempts | Verify | Eval | Wall (s) |
|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `C_p2_fixed_with_r50` | 15,251 | 11,825 | 1,263 | 2,163 | 1 | 1 | ok, applied (2 files) | pass 11/11, syntax check ok | 23.07 |
| `C_p2_fixed_with_r51` | 15,132 | 11,847 | 1,215 | 2,070 | 1 | 1 | ok, applied (2 files) | pass 11/11, syntax check ok | 18.85 |
| `C_p2_fixed_with_r52` | 16,080 | 11,791 | 1,376 | 2,913 | 1 | 1 | ok, applied (2 files) | pass 11/11, syntax check ok | 25.68 |
| `C_p2_fixed_with_r53` (8k pack) | 22,803 | 12,442 | 2,043 | 8,318 | 2 | 2 | ok, applied (2 files) | pass 11/11, syntax check ok | 61.59 |
| `C_p2_fixed_with_r54` (8k pack) | 22,594 | 12,442 | 2,066 | 8,086 | 2 | 2 | ok, applied (2 files) | pass 11/11, syntax check ok | 64.35 |
| `C_p2_fixed_with_r55` (8k pack) | 10,663 | 6,136 | 875 | 3,652 | 1 | 1 | ok, applied (2 files) | pass 11/11, syntax check ok | 27.13 |
| `C_p1_fixed_with_r56` | 13,721 | 11,802 | 772 | 1,147 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `check_a`) | 14.50 |
| `C_p1_fixed_with_r57` | 13,436 | 11,802 | 1,028 | 606 | 1 | 0 | n/a (answer) | pass 11/11 | 11.44 |
| `C_p1_fixed_with_r58` | 13,168 | 11,802 | 840 | 526 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `check_a`) | 10.06 |
| `C_p1_fixed_with_r59` (8k pack) | 7,081 | 5,831 | 1,001 | 249 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `check_a`) | 9.82 |
| `C_p1_fixed_with_r60` (8k pack) | 7,414 | 5,831 | 761 | 822 | 1 | 0 | n/a (answer) | pass 11/11 | 12.75 |
| `C_p1_fixed_with_r61` (8k pack) | 7,879 | 5,831 | 914 | 1,134 | 1 | 0 | n/a (answer) | pass 11/11 | 17.39 |
| `O_plain_runner_r1_rc10` | 41,203 | 297 | 10,426 | 30,480 | 1 | 1 | ok, applied (3 files) | static 6/6 | 203.70 |
| `O_plain_runner_r2_rc10` (retry) | 51,311 | 297 | 10,783 | 40,231 | 1 | 1 | ok, applied (3 files) | static 6/6 | 225.82 |
| `O_plain_runner_r3_rc10` | 98,858 | 620 | 12,693 | 85,545 | 2 | 1 | ok, applied (3 files) | static 6/6 | 519.42 |
| `O_zodchi_runner_r1_rc10` | 0 | 0 | 0 | 0 | 1 | 0 | failed — 300 s model timeout after retry | 0/6 (no files) | 300.60 |
| `O_zodchi_runner_r2_rc10` | 0 | 0 | 0 | 0 | 1 | 0 | failed — 300 s model timeout after retry | 0/6 (no files) | 300.23 |

Wall time was 9.82–64.35 s for the private app and 203.70–519.42 s for Nokia from scratch; each failed Zodchi-style prompt attempt ran to the 300 s model timeout. On every successful private app edit + verify and Nokia from scratch run the runner JSON reported `ok:true` and `verify_patch` applied (2 files for private app edit + verify, 3 for Nokia from scratch). `C_p2_fixed_with_r53` / `r54` used 2 model calls and 2 verify attempts (only the final successful verify wrote `attempt-1.log`); `r55` succeeded on 1 call. From-scratch `r2`'s first attempt hit the 300 s timeout and succeeded on its retry; `r3` used 2 calls (one repair). Both Zodchi-style prompt runs failed after a retry, with 0 tokens and no files. Pack JSON and verify logs live under each run's isolated `trace/` (`task_packs/<packId>.json`, `verify_logs/<packId>/attempt-1.log`).

Retries and extra calls: private app edit + verify at 8k `r53`/`r54` used 2 model calls and 2 verify attempts; `r55` succeeded on 1 call (10,663). No private app run hit an upstream error or timeout. The 8k pack on understand the code cut the mean to 7,458.00 and still passed 3/3 (mean 10.67/11 vs 10.33/11 at the 16k pack) — the rc.9 zero-pass comprehension regression is gone. On edit + verify, 8k passed 3/3 at 11/11 but 2/3 runs needed a second model call; its mean 18,686.67 is above the 16k-pack 15,487.67, and only the single-call run (10,663) is lower.

### Baselines (Nokia 3310)

| Baseline | Tokens | Runs | Static eval | Notes |
|---|---:|---:|---|---|
| Fresh from-scratch WITHOUT (`O_plain_without_r1_rc6`) | 1,972,823 | 1 | fail, 4/6 | Built one self-contained `index.html` (40,813 B) instead of three files — reported as-is, not discarded |
| Archived from-scratch WITHOUT (`A_without_r2`) | 2,804,344 | 1 | pass | The earlier static-passing three-file run; kept as the alternate baseline |
| Fresh Zodchi-style prompt WITHOUT (`O_zodchi_without_r1_rc6`) | 2,510,047 | 1 | pass, 6/6 | Same 560-byte prompt as the Zodchi-style variant |
| Aborted from-scratch WITHOUT attempt | 10,486,882 | 1 | not run | Killed externally by SIGTERM at ~1,249 s; preserved, **not used** in any figure |

Because the fresh from-scratch baseline failed the three-file expectation, every Nokia savings percentage above is also shown against the archived 2,804,344 run. Neither baseline was hand-picked after the fact: both are published alongside the wins.

### Agentic rc.6 — what happened

The intended pack → `verify_patch(apply_on_pass:true)` → applied flow **did run** in both WITH from-scratch runs (each applied on attempt 1, in a run-local `trace/` directory), but the model did not use it as the sole path.

| Run | Arm / variant | Total | Steps | Static eval | What happened |
|---|---|---:|---:|---|---|
| `O_plain_with_r1_rc6` | WITH / from scratch | 7,713,983 | 39 | pass 6/6 | Applied the pack, then spent ~40 host tool calls self-testing; 88 KB verify payload |
| `O_plain_with_r2_rc6` | WITH / from scratch | 1,897,642 | 16 | pass 6/6 | Applied on attempt 1, then self-tested and refined; second verify hit `stale` |
| `O_plain_without_r1_rc6` | WITHOUT / from scratch | 1,972,823 | 30 | fail 4/6 | Single-file HTML output (see baselines) |
| `O_zodchi_with_r1_rc6` | WITH / Zodchi-style prompt | 2,254,640 | 18 | pass 6/6 | MCP connected, **0 trace calls** — the +10.18% vs its WITHOUT is unrelated to trace-mcp |
| `O_zodchi_without_r1_rc6` | WITHOUT / Zodchi-style prompt | 2,510,047 | 23 | pass 6/6 | Baseline |

From-scratch WITH mean and median are both 4,805,813 (n=2) — **−143.60% saved** vs the fresh from-scratch baseline (2.44× the baseline) and **−71.37%** vs the archived one. From-scratch r2 alone was +3.81% vs fresh and +32.33% vs archived. Cache reads were 92–97% of every total; the one-shot flow did not stop the loop. The WITH from-scratch `r1` outlier (7,713,983) vs `r2` (1,897,642) comes from 39 vs 16 steps and self-testing after apply.

#### Agentic rc.6 on the private existing app (paired same-session baseline)

| Prompt / scope | WITHOUT | rc.6 WITH | Delta | Saved % | Ratio | Eval |
|---|---:|---:|---:|---:|---:|---|
| Understand the code (n=1) | 98,110 | 180,062 | +81,952 | **−83.5%** | 1.84× | pass 10/11 both |
| Edit + verify (n=1) | 166,515 | 149,846 | −16,669 | **+10.0%** | 0.90× | pass 11/11 both |
| Both tasks (n=2) | mean 132,312.5 | mean 164,954 | +65,283 | **−24.7%** | 1.25× | — |

Both WITH runs started with `get_task_context(mode:"pack")`. Edit + verify's WITH run called `verify_patch(apply_on_pass:true)` once and got `ok:true, applied:true`, attempt 1/3, 2/2 syntax check checks, changing only the two expected files; the WITHOUT run used one native edit and changed the same two files. Understand the code's WITH run cost 1.84× its baseline because it still did search, get_symbol, grep and read calls after the pack. Relative to rc.5 fresh numbers, rc.6 WITH mean was −41.3% lower, but fresh WITHOUT also drifted −16.7%; saved% improved from −77.1% to −24.7%. Sample is n=1 per task.

Two rc.6 caveats: pack checks were empty in the private app runs (`verify_patch` linted only the changed files, so pack-level checks were not exercised; the rc.6 one-shot pack was `mode:"create"` on an empty index for Nokia, so existing-code packs are only exercised by the private app), and private app rc.6 wall times are indicative only — another measurement ran concurrently; tokens are the metric.

### Prior comparison — rc.8 official results (labelled prior)

The rc.8 official run (4.0.0-rc.8, `fd79af831`, same model; n=1 per private app task and pack; Nokia from scratch n=3, Zodchi-style prompt n=2) is retained as a prior measurement in [`benchmarks/oneshot/results-rc8.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc8.json). It is not the current result:

| Setting | rc.8 official | rc.10 mean (n=3) | Δ total | rc.8 eval | rc.10 eval |
|---|---:|---:|---:|---|---|
| Private existing app — understand the code, 16k pack | 17,298 | **13,441.67** | **−22.29%** | 10/11 | 3/3 pass (mean 10.33/11) |
| Private existing app — edit + verify, 16k pack | 20,186 | **15,487.67** | **−23.28%** | 11/11 | 3/3 pass (11/11 ×3) |
| Private existing app — both tasks (average), 16k pack | 18,742 | **14,464.67** | **−22.82%** | — | 3/3 pass all combinations |
| Private existing app — understand the code, 8k pack | 10,048 | **7,458.00** | **−25.78%** | 8/11 | 3/3 pass (mean 10.67/11) |
| Private existing app — edit + verify, 8k pack | 20,314 | **18,686.67** | **−8.01%** | 11/11 | 3/3 pass (11/11 ×3) |
| Private existing app — both tasks (average), 8k pack | 15,181 | **13,072.33** | **−13.89%** | — | 3/3 pass all combinations |
| Nokia 3310 from scratch mean (n=3) | 38,606.67 (median 42,447) | **63,790.67** (median 51,311) | **+65.23%** | static 3/3 | static 3/3 |
| Nokia 3310 — Zodchi-style prompt mean (n=2) | 44,366.5 | **not reported** (0/2 timed out) | n/a | static 2/2 | 0/2 (no files) |

rc.8's per-run private app totals were 17,298 / 20,186 at the 16k pack and 10,048 / 20,314 at 8k; its Nokia from scratch runs were 28,794 / 42,447 / 44,579 and its Zodchi-style prompt runs 35,066 / 53,667.

rc.7 preview runs (via a local header-injector proxy, before #2157) gave understand 17,923, edit 20,344, understand-8k 10,125, edit-8k 16,334, from scratch 33,561/58,419/28,291, Zodchi-style 36,188/33,120 — consistent with rc.8 and kept for prior reference only.

</details>

<details markdown="1" id="reproduction">
<summary>Reproduce</summary>

The committed data and its deterministic renderer are in this repository: [`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json) (the values reported above) and [`benchmarks/oneshot/summarize.mjs`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/summarize.mjs) (default reads rc10; pass `--results results-rc8.json --measurement rc8` for the prior rc.8 view). `benchmarks/oneshot/results-rc8.json` keeps the prior rc.8 results and rc.6 baselines. Re-collecting a run needs a paid model API key and the external harness described in `benchmarks/oneshot/methodology.md` — its run-driver scripts are **not** in the public checkout, so the commands below are the invocation recorded in the benchmark artifact directory, not a scripted path you can run from a clean clone.

The runner is reproducible from the CLI:

```bash
# One patch attempt + verify_patch/apply; emits JSON on stdout
trace-mcp oneshot --task "Create a Nokia 3310 in a greenfield repo" \
  --root ./proj --json

# Comprehension: one plain-text call, no verification
trace-mcp oneshot --task "How does access control work?" \
  --root ./repo --mode answer --json

# Tighter pack budget and explicit attempt cap
trace-mcp oneshot --task "..." --root ./repo --budget 8000 --max-attempts 3 --json
```

Credentials are read from `TRACE_MCP_ONESHOT_API_KEY`, falling back to `OPENCODE_API_KEY`; `--api-key-env <NAME>` selects another variable. Options include `--mode patch|answer`, `--files <csv>`, `--budget <n>`, `--max-attempts <n>` (default: pack max attempts), `--model <id>`, `--base-url <url>`, `--effort low|medium|high|max` (default: `high` for create+HTML asks, `low` otherwise), `--no-apply` and `--json`.

### Run isolation and recorded run identifiers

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

The per-run driver scripts live in the private benchmark artifact directory (not this repository) and create one run directory per arm with `summary.json`, `eval.json`, `tools.json`, `out.json`, and (for runner runs) `trace/task_packs/` and `trace/verify_logs/`. For rc.10 the recorded run identifiers were private existing app edit + verify `r50`–`r52` (16k pack), `r53`–`r55` (8k pack), understand the code `r56`–`r58` (16k), `r59`–`r61` (8k); Nokia from scratch `r1`–`r3` (`r2` retried once after a 300 s timeout) and Zodchi-style prompt `r1`–`r2` (both attempts and retries timed out at 300 s with 0 tokens). The rc.6 agentic baselines are unchanged and are carried in the committed results files.

Whole runs are sequential. `--dry-run` validates paths before spending model calls; `eval.json` records the static checks. None of the harnesses touch the live `~/.trace`, `~/.config/opencode` or port 3741.

</details>

## Rust engine performance

On 22 December 2026, the trace-mcp conformance benchmark compared a release
build of the Rust engine with the TypeScript engine on Apple silicon macOS.
Both indexed the same 161-file corpus, generated from 20 copies of the shared
repository fixture.

| Measurement | TypeScript | Rust | Result |
| --- | ---: | ---: | --- |
| Cold index peak memory | 589.38 MB | 20.08 MB | 29× lower peak |
| Incremental index peak memory | 193.02 MB | 12.45 MB | 15× lower peak |
| Server lifetime peak memory | 193.84 MB | 10.33 MB | 19× lower peak |
| Incremental indexing | 754 ms | 36.6 ms | 20× faster |
| Cold indexing | 1,321 ms | 264 ms | 5× faster |
| Median search latency | 1.36 ms | 0.52 ms | 2.6× faster |

Memory is peak resident set size, read from the operating system at process
exit. Indexing times are wall-clock measurements. The results apply to this
fixture and machine. Timing varies with system load.

To reproduce the comparison, build the release `trace-cli` in the Rust
workspace and run the [conformance benchmark](https://github.com/nikolai-vysotskyi/trace-mcp/tree/master/rust/conformance)
with `cargo run -p trace-conformance -- perf --rust-bin target/release/trace`.

## Sources and related

- Measurement data: [`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json) (current) and [`results-rc8.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc8.json) (prior); [`methodology.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/methodology.md) and [`schema.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/schema.md) document provenance, token accounting, task definitions and the record schema. The original per-run markdown notes live in the private benchmark artifact directory and are not part of this repository.
- Zodchi published reference: the Zodchi site (`https://axisrow.github.io/zodchi/`) and `axisrow/zodchi` branches `codex-gateway-2026-12-20` / `nokia-3310-2026-12-21`; downloaded dataset 120 rows / 60 pairs.
- Other measurements: [PR review context benchmark](pr-context-benchmark.md) (`docs/_data/pr_context_bench.json` and `pr_context_quality.json`, measured at 3.48.1, `e5ae1038`, 22 December 2026), [TOON output savings](toon-savings.md), [tool response tokens](/perf/response-tokens/) (`docs/_data/response_tokens.json`, measured at 3.31.0, `76996eb9`, 21 September 2026) and Benchmark Lab (`docs/_data/benchmark_lab.json`, 3.33.0, `4e1ac4fd`, 26 September 2026).
- [Comparisons hub](comparisons.md) · [How to reduce Claude Code token usage](reduce-claude-code-token-usage.md) · Client guides: [Claude Code](clients/claude-code.md), [Codex CLI](clients/codex.md), [OpenCode](clients/opencode.md), [Orchestrator](clients/orchestrator.md).
