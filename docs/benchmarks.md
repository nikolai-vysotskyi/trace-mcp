---
title: "Token Benchmarks — One-Shot Runner and MCP Savings, Measured"
description: "Measured token cost of trace-mcp oneshot on a Nokia 3310 task and an existing Laravel app, with demos, charts, baselines and caveats."
category: benchmarks
updated: 2026-12-25
schema: benchmarks
---

# Token Benchmarks — One-Shot Runner and MCP Savings

`trace-mcp oneshot` on master `f3dc3e38f` (post-#2193; `--version` reports 3.48.1 until the next release) builds one task pack, makes **one** model call and verifies the patch. On the same model, against paired `WITHOUT trace-mcp` baselines, the 26 December rerun cut total tokens by **96.23%** on Nokia 3310 from scratch (74,306.33 mean, n=3) and by **86.46% / 91.07%** on the existing Laravel app's two original tasks at the 16k pack. Two new one-file tasks — a review-comment edit and a pricing-bug fix — saved **59.68%** and **57.43%** against fresh n=2 agent baselines. The earlier 25 December 4.0.0-rc.10 result ([`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json)) is kept below as a labelled reference.

The **pack** is the repo context sent to the model in one call — 16k tokens by default, or 8k with the smaller pack.

<div class="stat-grid" markdown="1">

<div class="stat-card" markdown="1">
<span class="stat-value">96.23%</span>
<span class="stat-label">fewer tokens · Nokia 3310 from scratch (n=3)</span>
<span class="stat-detail">74,306.33 mean vs 1,972,823 WITHOUT · median 75,314 · 97.35% vs archived baseline</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">89.36%</span>
<span class="stat-label">fewer tokens · existing Laravel app, both tasks (16k pack)</span>
<span class="stat-detail">14,077.00 mean vs 132,312.5 WITHOUT · 89.65% with 8k pack · derived from task means</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">59.68%</span>
<span class="stat-label">fewer tokens · new one-file Laravel tasks (16k pack)</span>
<span class="stat-detail">review-comment edit 12,271.67 vs 30,436 (n=3 vs n=2) · pricing-bug fix 57.43%</span>
</div>

<div class="stat-card" markdown="1">
<span class="stat-value">3/3</span>
<span class="stat-label">pass · every Laravel task × pack + Nokia Playwright gate</span>
<span class="stat-detail">executable PHP gates 3/3 WITH vs 2/2 WITHOUT on both one-file tasks</span>
</div>

</div>

_The 26 December 2026 rerun on master `f3dc3e38f` (post-#2193; quality bar + 600 s timeout + `node:http` transport) is the current result. Its raw run records live in the private benchmark artifact directory, not this repository; the committed rc.10 data in [`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json) is the earlier reference._

## Head to head — see it yourself

{% include bench-compare.html %}

### Run detail — Nokia 3310

The same 198-byte Russian task and the same model (`opencode-go/deepseek-v4.1-flash#low`), with and without `trace-mcp`.

| | WITHOUT trace-mcp (agentic baseline rc.6, n=1) | WITH trace-mcp `oneshot` (26 Dec rerun, master `f3dc3e38f`, n=3) |
|---|---:|---:|
| Total tokens | **1,972,823** | **74,306.33** mean / **75,314** median (67,791 / 75,314 / 79,814) |
| Calls / steps | 30 steps | 1 model call each |
| Wall time | 407.76 s | 317.45–365.10 s |
| Files produced | one 40.8 KB `index.html` (single file; canvas/snake/SMS/ringtone keywords present) | `index.html`, `app.js`, `style.css` |
| Checks | static eval 4/6 (the check expects 3 files and `node --check` on `app.js`) | `verify_patch` applied, `node --check` passed, static eval pass and behavioural Playwright gate pass on all 3 runs |

Saved vs WITHOUT: **96.23%** (mean) / **96.18%** (median); per run 95.95% / 96.56% / 96.18%. Against the archived 2,804,344 baseline: **97.35%** mean. The baseline is n=1 and `oneshot` is n=3, so read the range, not just the mean. The median run is r6 and is the playable demo. Playable runs (26 Dec rerun): [WITHOUT trace-mcp](demos/nokia/without-trace-mcp/) · [WITH r4 (alternate)](demos/nokia/with-trace-mcp-r4/) · [WITH r6 (median, primary)](demos/nokia/with-trace-mcp-r6/). Earlier rc.10 runs: [r1](demos/nokia/with-trace-mcp-r1/) · [r2](demos/nokia/with-trace-mcp-r2/) · [r3](demos/nokia/with-trace-mcp-r3/) — labelled rc.10 reference demos.

The rerun build adds the quality bar and a 600 s model timeout (rc.10's 300 s timeout would have killed all three runs, which took 317–365 s); the mean is +16.48% above rc.10's 63,790.67 because all three runs now complete one large, finished page instead of two of three attempts timing out.

## Charts

<figure>
  <img class="theme-light-only" src="images/benchmark-oneshot-tokens.svg" alt="Nokia 3310 from scratch, total tokens per run: WITHOUT trace-mcp 1,972,823; agentic rc.6 mean 4,805,813; trace-mcp oneshot mean 74,306.33 (median 75,314); Zodchi published 6.3 Astra low 11,013" width="1160" height="500" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-oneshot-tokens-dark.svg" alt="Nokia 3310 from scratch, total tokens per run: WITHOUT trace-mcp 1,972,823; agentic rc.6 mean 4,805,813; trace-mcp oneshot mean 74,306.33 (median 75,314); Zodchi published 6.3 Astra low 11,013" width="1160" height="500" loading="lazy">
  <figcaption><strong>Figure 1 — Nokia 3310 from scratch, total tokens per run (log scale).</strong> oneshot bars are the 26 Dec rerun on master <code>f3dc3e38f</code> (n=3, median 75,314); the agentic rc.6 arm is pre-fix. The Zodchi bar is its published 6.3 Astra low result on a different model and harness — scale only.</figcaption>
</figure>

<figure>
  <img class="theme-light-only" src="images/benchmark-existing-app.svg" alt="Existing Laravel app, total tokens per run: understand the code WITHOUT 98,110, oneshot 16k pack 13,281.67, oneshot 8k pack 7,563.00; edit + verify WITHOUT 166,515, oneshot 16k pack 14,872.33, oneshot 8k pack 19,826.67" width="1160" height="505" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-existing-app-dark.svg" alt="Existing Laravel app, total tokens per run: understand the code WITHOUT 98,110, oneshot 16k pack 13,281.67, oneshot 8k pack 7,563.00; edit + verify WITHOUT 166,515, oneshot 16k pack 14,872.33, oneshot 8k pack 19,826.67" width="1160" height="505" loading="lazy">
  <figcaption><strong>Figure 2 — Existing Laravel app (626 files), total tokens per run (log scale).</strong> Bars are means of n=3 on master <code>f3dc3e38f</code> (26 Dec rerun); WITHOUT is n=1 per task. Static eval only.</figcaption>
</figure>

<figure>
  <img class="theme-light-only" src="images/benchmark-savings.svg" alt="Savings against each arm's own baseline: oneshot 96.23% on Nokia 3310 from scratch and 86.46% to 91.07% on the existing Laravel app; agentic rc.6 (pre-fix) −24.7% and −143.6%; Zodchi published 91.6% and 85.3% on a different model and harness" width="1160" height="620" loading="lazy">
  <img class="theme-dark-only" src="images/benchmark-savings-dark.svg" alt="Savings against each arm's own baseline: oneshot 96.23% on Nokia 3310 from scratch and 86.46% to 91.07% on the existing Laravel app; agentic rc.6 (pre-fix) −24.7% and −143.6%; Zodchi published 91.6% and 85.3% on a different model and harness" width="1160" height="620" loading="lazy">
  <figcaption><strong>Figure 3 — percent fewer total tokens than each arm's own same-task WITHOUT baseline.</strong> oneshot bars are the 26 Dec rerun on master <code>f3dc3e38f</code>; the agentic rc.6 bars are pre-fix. The agentic Nokia bar is clipped at −40% (actual −143.6%); Zodchi's bars are its published numbers, not ours.</figcaption>
</figure>

## Headline results

### Nokia 3310 from scratch

| Arm | Total tokens | Calls / steps | Saved vs WITHOUT | Eval |
|---|---:|---:|---:|---|
| WITHOUT trace-mcp (rc.6, n=1) | 1,972,823 fresh / 2,804,344 archived | 30 steps | — | static 4/6 fresh; archived baseline passes |
| Agentic rc.6 WITH MCP (pre-fix, n=2; not re-run) | 7,713,983 / 1,897,642 · mean 4,805,813 | 39 / 16 steps | −143.6% (mean) | static 6/6 both |
| `oneshot` 26 Dec rerun (master `f3dc3e38f`, n=3) | 67,791 / 75,314 / 79,814 · **mean 74,306.33**, median 75,314 | 1 model call each | **96.23%** fresh / **97.35%** archived | static pass + Playwright gate 3/3 |
| `oneshot` rc.10 reference (n=3) | 41,203 / 51,311 / 98,858 · mean 63,790.67, median 51,311 | 1–2 model calls | 96.77% fresh / 97.73% archived | static 6/6 all 3 |

Per-run savings against the fresh 1,972,823 baseline for the 26 Dec rerun: 95.95 / 96.56 / 96.18%; against the archived 2,804,344 baseline: 97.15 / 97.58 / 97.31%. The fresh baseline produced a single `index.html` and failed the static check; the archived baseline is the static-passing three-file run, and both are shown so neither can be cherry-picked. The rerun mean is **+16.48% above rc.10's 63,790.67** (median +46.78% vs 51,311): with the 600 s timeout all three runs complete one large page (wall 317–365 s) instead of two of three attempts timing out at 300 s. The agentic WITH-MCP rc.6 row is pre-fix; a post-fix agent + MCP number is being measured separately and is not reported here.

Nokia 3310 — Zodchi-style prompt (rc.10, not repeated in the 26 Dec rerun): WITHOUT 2,510,047, agentic rc.6 WITH MCP 2,254,640 (0 trace-mcp calls), `oneshot` **not reported — 0/2 succeeded** (both attempts and retries hit the 300 s model timeout; 0 tokens; no files; static 0/6). The rc.8 prior mean was 44,367 (n=2).

### Existing Laravel app

| Task | WITHOUT | Agentic rc.6 WITH MCP (pre-fix) | `oneshot` 16k pack | `oneshot` 8k pack | Saved (16k / 8k) |
|---|---:|---:|---:|---:|---:|
| Existing Laravel app — understand the code | 98,110 | 180,062 | **13,281.67** | **7,563.00** | **86.46%** / **92.29%** |
| Existing Laravel app — edit + verify | 166,515 | 149,846 | **14,872.33** | **19,826.67** | **91.07%** / **88.09%** |
| Existing Laravel app — both tasks (derived average) | 132,312.5 | 164,954 | **14,077.00** | **13,694.84** | **89.36%** / **89.65%** |

_All four task × pack combinations pass static eval 3/3 on the 26 Dec build: understand the code scores 10/11 on every run at both packs; edit + verify scores 11/11 ×3 at both packs. At 8k, edit + verify's mean is pulled up by `r79` (3 model calls / 3 verify attempts, 32,904 tokens; the other two runs were 14,506 and 12,070 — median 14,506). WITHOUT is n=1 per task (mean 132,312.5); `oneshot` is n=3 per task per pack (12 runs). The 26 Dec means moved −1.19% / −3.97% at 16k and +1.41% / +6.10% at 8k vs rc.10. Agentic rc.6 WITH MCP (pre-fix) scored 10/11 on understand and 11/11 on edit + verify; its saved percentages are −83.5% and +10.0% (mean −24.7%). Static eval only; no PHPUnit, database or browser run._

The 8k edit + verify mean includes 32,904 / 14,506 / 12,070; two of the three runs used one model call.

### Two new existing-repo task classes (26 Dec)

Same 626-file Laravel snapshot, same model, 16k pack. WITH is `trace-mcp oneshot` on master `f3dc3e38f`; WITHOUT are fresh agent runs (n=2 per task, no trace-mcp).

| Task (class) | WITHOUT mean (n=2) | WITHOUT steps | WITH mean (n=3) | WITH median | WITH calls | Saved (mean / median) | Gate |
|---|---:|---:|---:|---:|---:|---:|---|
| Review-comment edit — add an Avito source to `EventLead.php` | 30,436 | 5 | **12,271.67** | 12,181 | 1 call | **59.68%** / 59.98% | WITH 3/3, WITHOUT 2/2 |
| Pricing bug fix — clamp the discount in `DiscountHelper.php` | 30,133 | 5 | **12,827.67** | 13,118 | 1 call | **57.43%** / 56.47% | WITH 3/3, WITHOUT 2/2 |

_Wall means: review-comment edit 4.06 s WITH vs 12.65 s WITHOUT; bug fix 7.15 s vs 13.45 s. The gate is diff scope (only the expected file), `php -l`, static structural checks and executable pure-PHP runtime checks — the label map returns `Avito` for `avito`, and the price helper returns `0` for `(1000, 150)`, `500` for `(1000, 50)` and `1000` for `(1000, -10)`. Both arms produced equivalent diffs (2 added lines; clamp-only). PHPUnit was not run: the snapshot has no `vendor/` and `composer.json` needs private Nova repositories. One WITH `bug1` attempt hit a 600 s harness timeout with 0 tokens and was retried once (`--timeout 900`) to success; it is preserved and not counted._

## Caveats

- **Small samples.** 26 Dec rerun: Nokia n=3; original Laravel tasks n=3 per task and pack (12 runs); two new one-file tasks n=3 WITH vs n=2 WITHOUT. WITHOUT is n=1 for Nokia and the original Laravel tasks. One model, low effort; percentages are not statistically settled.
- **Quality gates differ by task and none is a full functional suite.** Nokia: `verify_patch` + `node --check` + static eval + an external Playwright behavioural gate on all 3 runs (fits 1280×720 / 1440×900 / 2560×1440 with 0 overflow or clipping; 390×844 reflows with 105–198 px vertical scroll only; 0 external requests/errors; heading, lead and legend present; keyboard and buttons work for Snake, SMS multi-tap/clear/send and the WebAudio ringtone + visualiser). r6 (the median / primary demo) has no traditional phone-menu screen — modes switch through tabs, soft-Left or Esc — all three scroll vertically at 390 px, visible text is 452–672 chars (r6 452 vs baseline 618; r4 672), and Snake food eating / exact SMS glyphs were partly source-verified rather than forced in the probe. Original Laravel tasks: static eval only. One-file tasks: `php -l` + executable pure-PHP checks. No PHPUnit, database or Laravel browser run; `verify_patch` proves only that the patch applies and changed files parse.
- **The 26 Dec Nokia mean is higher than rc.10 by 16.48%.** 74,306.33 vs 63,790.67 (median 75,314 vs 51,311), because all three runs now finish one large page under the 600 s timeout (317–365 s, zero failures) instead of two of three attempts hitting rc.10's 300 s timeout; the rc.10 median 51,311 came from a thinner page (240 visible chars, no heading/lead, 4/16 labelled buttons). Still **96.23%** below the fresh baseline and **97.35%** below the archived one; per-run savings are 95.95–96.56% fresh.
- **Agentic WITH-MCP rc.6 is pre-fix.** Its Nokia (4,805,813 mean, n=2) and Laravel (−24.7% both-task average) rows are the earlier rc.6 runs; they are not the post-fix agent + MCP result, which is being measured separately. WITHOUT is the agent loop with no trace-mcp: the Nokia and original Laravel baselines are the earlier rc.6 runs; the two one-file baselines were run on 26 Dec (n=2 each).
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
3. **Verify.** `verify_patch(pack_id, patch, apply_on_pass:true)` runs in an isolated copy: `node --check` / `php -l`, stale check, apply only on pass; the runner never writes project files itself. On `ok:false`, the next call gets only a compact error block (≤ ~400 tokens) with no transcript accumulation.

### Tasks

**Nokia 3310 (from scratch).** The same 198-byte Russian task Zodchi uses: "Создайте Nokia 3310 с пиксельным экраном, игрой Змейка, составлением SMS и визуализатором классического рингтона." Two prompt variants exist: **from scratch** (exact 198-byte task in an empty git repo) and **Zodchi-style prompt** (the exact 362-byte preamble Zodchi gives its Codex arm plus the task, 560 bytes total). The expected artefact is `index.html`, `style.css`, `app.js`; the static eval checks those files exist, `<canvas>`, the snake/SMS/ringtone keywords, no external URLs, and `node --check app.js`. The runner's `verify_patch` applies the patch in an isolated copy and runs `node --check` on the JS. The 26 Dec rerun adds an external behavioural Playwright probe (headless Chrome; not part of the runner) covering layout at 1280×720 / 1440×900 / 2560×1440 / 390×844, keyboard and button operation, Snake pause/restart, SMS multi-tap/clear/send, and the WebAudio ringtone + visualiser.

**Existing Laravel app.** A 626-file Laravel repository snapshot (452 files indexed at `trace add` time; DB: 508 files, 2,592 symbols, 7,549 edges, 125 routes, 94 migrations). **Understand the code** is read-only comprehension and is scored by an 11-point static answer check; **edit + verify** adds `access_reason` values and admin visibility plus tests, scored by an 11-point static check and PHP lint. The expected changed files are `app/Http/Controllers/Leads/LeadController.php` and the Laravel feature test `LeadContactGateTest.php`; anything else is a miss.

Two newer task classes use the same snapshot, 16k pack and model. **Review-comment edit (`rv1`)**: add an `Avito` lead source — `SOURCE_AVITO = 'avito'` plus its label in `EventLead::getSourceLabelAttribute()` — touching only `app/Models/Events/EventLead.php` (+2 lines). **Pricing bug fix (`bug1`)**: in `DiscountHelper::calculateDiscountedPrice()`, clamp referral discounts to 0–100% and keep the final price ≥ 0 while leaving normal 0–100% discounts unchanged — touching only `app/Helpers/DiscountHelper.php`. The snapshot has a real defect there: `(1000, 150)` returns `-500` before the fix. Their gate is diff scope + `php -l` + static structural checks + executable pure-PHP runtime checks (framework stubs for `EventLead`; direct `DiscountHelper` calls), not PHPUnit — the snapshot has no `vendor/` and `composer.json` requires private Nova repositories.

### Harness, model and builds

- **Model:** `opencode-go/deepseek-v4.1-flash#low` at low effort, the same for every arm in both the runner and agentic comparisons, sent to `https://opencode.ai/inference/go/openai/v1` (real endpoint, no proxy).
- **Agentic harness (rc.6, pre-fix):** OpenCode v2.6.7 (`--standalone --auto`, Code Mode), integration snapshot from master `28cdaedbe`, preset `minimal`. For the WITH-MCP rows the trace-mcp MCP server was connected and the one-shot workflow available (`get_task_context(mode:"pack")` → `verify_patch(apply_on_pass:true)`); the WITHOUT rows are the same agent loop with no trace-mcp/MCP tools. WITH-MCP rc.6 rows are pre-fix and are labelled that way.
- **Runner (26 Dec rerun):** `trace-mcp` CLI built from master `f3dc3e38f` (post-#2193; `--version` still reports 3.48.1 because no release bump has landed; `dist/cli.js` sha256 `8264201a212fa2bdddda63c44a0303d9f3d1ae4e62b30f9bb8e9269d4c35c59c`). It includes the quality bar ("Quality bar (definition of done)" in the system prompt, ~164 extra prompt tokens: 461 vs 297 for Nokia), `DEFAULT_ONESHOT_TIMEOUT_MS = 600_000`, and the `node:http`/`node:https` transport. It is invoked as a CLI; no harness system prompt, tool schema or prior history is sent, so those tokens do not exist in its total. The rc.10 pack-selection fixes are retained: full edit-target controller at 16k, response tail retained at 8k, `LeadContactGateTest.php` full at both packs, route file demoted to a truncated head. In the two one-file tasks the target file was full in every pack (`rv1`: 10 files, `EventLead.php` full; `bug1`: 17 files, `DiscountHelper.php` full).
- **Runner (rc.10 reference):** earlier `trace-mcp` CLI **4.0.0-rc.10** at master `2e11e9c1e` (the shipped app-bundle CLI; the Rust binary in the same bundle also reports 4.0.0-rc.10), used for the labelled 25 Dec reference rows.
- **Isolation:** every run used its own `HOME`, `TMPDIR`, project copy and run-local `TRACE_MCP_DATA_DIR = TRACE_MCP_HOME = <run>/trace`, `TRACE_MCP_NO_DAEMON=1`, `TRACE_MCP_DAEMON_PORT=39999`, and the API key in a process-scoped env var (never written to summaries). `TRACE_MCP_AI_CONSENT=1` was process-scoped for the remote endpoint. Pack JSON and `verify_logs` lived under each run's isolated `trace/`; the live `~/.trace` was unchanged, and no run called the live daemon on port 3741.
- **PHP:** 8.5.14 (`php -l`) for both the runner and agentic verification.

### Counting and quality

Total tokens are provider-reported **`input + cache_read + cache_write + output + reasoning`**. The runner has no `cache_read` (no conversation to cache). Reasoning is reported as a separate field by our provider and is added in full, as is cached input (cache discounts change price, not token count). `cost` was reported as 0.0 / not reported and is not used.

Quality checks are **not a full functional suite, and they differ by task**. The one-shot runs verify `applied` files through `verify_patch`'s isolated checks (syntax, stale detection, apply only on pass) and the runner never writes project files itself. On the 26 Dec rerun, Nokia additionally passed the static eval and the external behavioural Playwright gate on all 3 runs; the original Laravel tasks are scored by the static evaluator only (no PHPUnit, database or browser run); the two one-file tasks pass `php -l` plus executable pure-PHP runtime checks (no PHPUnit; the snapshot has no `vendor/` and needs private Nova repositories). The runner is a CLI, not the agent: its total excludes a harness system prompt, tool schema or history because none is sent, so it is not comparable token-by-token with agentic runs beyond "tokens billed to the model".

### Dates and samples

| Measurement | Date (Asia/Dubai) | Build / model | Runs |
|---|---|---|---|
| `oneshot` 26 Dec rerun — master `f3dc3e38f` | 2026-12-26 | master `f3dc3e38f` (post-#2193; reports 3.48.1, no release bump), `opencode-go/deepseek-v4.1-flash#low` | Nokia from scratch n=3 (`r4`–`r6`); original Laravel tasks n=3 per task and pack (`r70`–`r81`, 12 runs); one-file tasks n=3 each (`rv1`, `bug1`); WITHOUT n=2 per one-file task |
| `oneshot` rc.10 — earlier reference | 2026-12-25 | 4.0.0-rc.10 (`2e11e9c1e`), same model | Laravel app n=3 per task and pack (12 runs); Nokia from scratch n=3; Zodchi-style prompt n=2 planned (0/2 succeeded — upstream 300 s model timeouts) |
| `oneshot` rc.8 — prior reference only | 2026-12-25 | 4.0.0-rc.8 (`fd79af831`), same model | Laravel app n=1 per task and pack; Nokia from scratch n=3 + Zodchi-style prompt n=2 |
| Agentic rc.6 WITH MCP — Nokia (pre-fix) | 2026-12-25 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=2 WITH from scratch, n=1 WITH Zodchi-style prompt, paired WITHOUT runs |
| Agentic rc.6 WITH MCP — Laravel app (pre-fix) | 2026-12-25 01:13–01:18 | 4.0.0-rc.6, OpenCode v2.6.7, same model | n=1 per task (understand, edit + verify) |
| Zodchi published | 2026-12-20 / 21 (read 2026-12-24) | GPT-6.x, Codex CLI 0.179.0 | site claims 286 pairs; downloaded final-four CSV has 60 pairs |

### rc.9 was held; rc.10 fixes pack selection

Measurements at 4.0.0-rc.9 were held: an A/B check found that the pack v2 truncation regressed two Laravel app quality checks (edit + verify at the 16k pack and understand the code at 8k), where the pack hid content the model needed to edit or answer. 4.0.0-rc.10 fixes selection and restores eval pass rates — 3/3 on all four Laravel app task × pack combinations. The 26 Dec rerun keeps those selection fixes; its build adds the quality bar, 600 s timeout and `node:http` transport.

</details>

<details markdown="1" id="comparison-with-zodchis-published-numbers">
<summary>Comparison with Zodchi's published numbers</summary>

**Zodchi is a different kind of product, and the difference matters when reading the percentages.** It is not a code-retrieval graph or MCP server: it turns a selected task into a constrained "task envelope" (goal, allowed files, checks), sends that to a model through a gateway, applies the patch in a separate copy, runs the project's checks (up to three attempts) and returns a verified patch or verified failure. Its published −91.6% mean over 45 model×effort cells is a **workflow/gateway** effect on one code-generation task family, not evidence about retrieval; it compares a full agent harness with Zodchi's pipeline, so the savings conflate context restriction, task scripting, harness, tool surface and prompt framing. It is vendor-run, cells hold 3–5 runs, confidence intervals are wide at high effort, and it has not been independently reproduced.

| Axis | Our runner (26 Dec rerun, master `f3dc3e38f`) | Zodchi published | Comparable? |
|---|---|---|---|
| Task prompt | Same 198-byte Nokia 3310 task; from-scratch rerun on 26 Dec; Zodchi-style prompt exists on rc.10 reference only | Same task, different starting repo (three stubs vs empty) and hidden gateway context | Partial |
| Model | `opencode-go/deepseek-v4.1-flash#low` | GPT-6.x (6.3 Astra, 6.2 Astra, 6.2 Sol, 6.1 Terra, 6.1 Sol) | No |
| Harness / arm | `trace-mcp oneshot` CLI: one OpenAI-compatible call, no tools, quality bar in prompt, `verify_patch` after | One writer call via gateway, no tool loop, structured patch | Similar shape, different context |
| Baseline | Paired on our harness: 1,972,823 fresh from scratch / 2,804,344 archived; original Laravel app 98,110 / 166,515; new one-file tasks 30,436 / 30,133 (n=2) | 55–128k on low cells, built from three stub files | No — order of magnitude |
| Quality gate | `verify_patch` + static eval; Nokia Playwright gate 3/3; original Laravel 3/3 all four cells; one-file executable PHP gate 3/3 vs 2/2 | Visual smoke, `functional_acceptance: null` | Ours stronger, both short of full functional |
| Sample | Nokia n=3; original Laravel n=3 per task × pack; one-file tasks n=3 WITH / n=2 WITHOUT (26 Dec); rc.10 reference n=3 per cell | Site 286 pairs; cells typically n=3 | Not comparable in size |
| Token counting | input + cache_read + cache_write + output + reasoning (provider-reported) | cached + uncached + output (reasoning inside output), cache at full tokens | Close; both count full tokens |
| Absolute total | Nokia from scratch 67.8–79.8k; original Laravel 7.3–19.8k (both-task mean 14,077); one-file tasks 12.2–12.8k | Low cells 7,990–12,326; high 10,998–27,409; XHigh/Max higher | Above on Nokia; original Laravel 8k understand runs (7,303–7,718) sit below their low-cell range |

**What we can claim:** on our own harness, model and paired baselines, the 26 Dec runner cuts total tokens by 96.23–97.35% on Nokia 3310 from scratch (n=3; mean savings vs fresh / archived baselines; per-run 95.95–96.56% vs fresh), by 86.46–91.07% on the original existing Laravel app tasks at the 16k pack (mean 89.36%), 88.09–92.29% at 8k (mean 89.65%), and by 59.68% / 57.43% on the two new one-file tasks. As a percentage our Nokia figure is above Zodchi's published site mean of 91.6% and its low cells around 85.3%; our original Laravel app 16k-pack mean (89.36%) is below their site mean and above their low cell. **What we cannot claim:** a like-for-like win, or an absolute-token win. Our baseline is 1.97–2.8M against their 55–128k, our model and harness differ, and our absolute runner totals span 7.3–79.8k against their 7,990–12,326 low cells. The runner's total is dominated by model reasoning and output (Nokia rerun totals 67.8–79.8k with 52.6–64.5k reasoning; one-file tasks 12.2–12.5k); their low-effort model produced 3–6k output. Also, the 26 Dec Nokia mean is +16.48% above rc.10's on this sample, and rc.10 produced no completed Zodchi-style prompt run (not re-run on 26 Dec).

**Quality, with scope:** on the 26 Dec rerun every successful runner edit passed `verify_patch` (isolated copy, syntax check, stale check, apply only on pass) and static eval; the original Laravel tasks passed 3/3 in all four task × pack combinations; Nokia passed static eval and the behavioural Playwright gate 3/3; the two one-file tasks passed the executable PHP gate 3/3 WITH and 2/2 WITHOUT. That is stronger than a visual smoke check but still not a full functional suite: no PHPUnit or database run; Nokia's Playwright probe exercises layout, keyboard, Snake, SMS and ringtone behaviour. Zodchi-style prompt produced no files in the rc.10 run (0/2 upstream timeouts).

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

### Per-run 26 Dec rerun records — Nokia 3310 (master `f3dc3e38f`)

| Run | Total | Prompt | Output | Reasoning | Model calls | Attempts | Verify | Eval | Wall (s) |
|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `O_plain_runner_r4_rc13q` | 79,814 | 461 | 14,855 | 64,498 | 1 | 1 | ok, applied (3 files) | static pass + Playwright pass | 341.84 |
| `O_plain_runner_r5_rc13q` | 67,791 | 461 | 14,749 | 52,581 | 1 | 1 | ok, applied (3 files) | static pass + Playwright pass | 317.45 |
| `O_plain_runner_r6_rc13q` (median, primary) | 75,314 | 461 | 15,449 | 59,404 | 1 | 1 | ok, applied (3 files) | static pass + Playwright pass | 365.10 |

Zero failures/timeouts; every run returned 1 model call, 1 attempt, `verify_patch` ok + applied and `node --check` pass. The Playwright column is the external behavioural gate; quiet caveats are under Caveats (r6 modes, 390 px scroll, source-verified food/glyphs).

### Per-run 26 Dec rerun records — original Laravel tasks (12 runs)

| Run | Task@budget | Total | Prompt | Output | Reasoning | Calls | Attempts | Verify | Eval | Wall (s) |
|---|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `C_p1_fixed_with_r70` | p1@16000 | 13,102 | 11,802 | 777 | 523 | 1 | 0 | n/a (answer) | 10/11 | 9.57 |
| `C_p1_fixed_with_r71` | p1@16000 | 13,064 | 11,802 | 710 | 552 | 1 | 0 | n/a (answer) | 10/11 | 10.13 |
| `C_p1_fixed_with_r72` | p1@16000 | 13,679 | 11,802 | 733 | 1,144 | 1 | 0 | n/a (answer) | 10/11 | 12.64 |
| `C_p2_fixed_with_r73` | p2@16000 | 15,114 | 11,825 | 1,078 | 2,211 | 1 | 1 | ok, applied (2 files) | 11/11 | 17.96 |
| `C_p2_fixed_with_r74` | p2@16000 | 15,041 | 11,791 | 1,228 | 2,022 | 1 | 1 | ok, applied (2 files) | 11/11 | 17.09 |
| `C_p2_fixed_with_r75` | p2@16000 | 14,462 | 11,825 | 1,148 | 1,489 | 1 | 1 | ok, applied (2 files) | 11/11 | 13.68 |
| `C_p1_fixed_with_r76` | p1@8000 | 7,668 | 5,831 | 745 | 1,092 | 1 | 0 | n/a (answer) | 10/11 | 12.12 |
| `C_p1_fixed_with_r77` | p1@8000 | 7,303 | 5,831 | 537 | 935 | 1 | 0 | n/a (answer) | 10/11 | 11.07 |
| `C_p1_fixed_with_r78` | p1@8000 | 7,718 | 5,831 | 763 | 1,124 | 1 | 0 | n/a (answer) | 10/11 | 13.13 |
| `C_p2_fixed_with_r79` | p2@8000 | 32,904 | 18,679 | 2,691 | 11,534 | 3 | 3 | ok, applied (2 files) | 11/11 | 75.84 |
| `C_p2_fixed_with_r80` | p2@8000 | 14,506 | 6,157 | 1,303 | 7,046 | 1 | 1 | ok, applied (2 files) | 11/11 | 40.81 |
| `C_p2_fixed_with_r81` | p2@8000 | 12,070 | 6,205 | 1,117 | 4,748 | 1 | 1 | ok, applied (2 files) | 11/11 | 31.09 |

`r79` used 3 model calls / 3 verify attempts, inflating the p2@8k mean to 19,826.67; excluding it, the other two runs mean 13,288. All 12 runs pass eval; no timeouts or upstream errors. "n/a (answer)" is `--mode answer` comprehension (no patch verification, `attempts = 0`).

### Per-run 26 Dec records — two new one-file tasks

WITH `trace-mcp oneshot` (n=3 per task):

| Run | Task | Total | Prompt | Output | Reasoning | Calls | Attempts | Verify | Gate | Wall (s) |
|---|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `N_rv1_with_r1` | rv1 | 12,181 | 11,971 | 152 | 58 | 1 | 1 | ok, applied (`EventLead.php`) | pass 6/6 | 3.88 |
| `N_rv1_with_r2` | rv1 | 12,169 | 11,971 | 158 | 40 | 1 | 1 | ok, applied (`EventLead.php`) | pass 6/6 | 2.93 |
| `N_rv1_with_r3` | rv1 | 12,465 | 11,971 | 166 | 328 | 1 | 1 | ok, applied (`EventLead.php`) | pass 6/6 | 5.36 |
| `N_bug1_with_r1` | bug1 | 13,124 | 11,916 | 215 | 993 | 1 | 1 | ok, applied (`DiscountHelper.php`) | pass 5/5 | 8.81 |
| `N_bug1_with_r2` | bug1 | 13,118 | 11,916 | 123 | 1,079 | 1 | 1 | ok, applied (`DiscountHelper.php`) | pass 5/5 | 8.75 |
| `N_bug1_with_r3` | bug1 | 12,241 | 11,916 | 150 | 175 | 1 | 1 | ok, applied (`DiscountHelper.php`) | pass 5/5 | 3.89 |

WITHOUT the agent loop (OpenCode v2.6.7, no trace-mcp; n=2 per task):

| Run | Task | Total | Input | Cache read | Output | Reasoning | Steps | Tools | Gate | Wall (s) |
|---|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `N_rv1_without_r1` | rv1 | 31,033 | 10,889 | 19,456 | 623 | 65 | 5 | 6 (glob 1, grep 1, read 1, edit 2, shell 1) | pass | 12.18 |
| `N_rv1_without_r2` | rv1 | 29,839 | 11,593 | 17,664 | 547 | 35 | 5 | 5 (grep 1, read 1, edit 2, shell 1) | pass | 13.12 |
| `N_bug1_without_r1` | bug1 | 31,425 | 6,500 | 24,064 | 643 | 218 | 5 | 6 (shell 3, read 2, edit 1) | pass | 13.44 |
| `N_bug1_without_r2` | bug1 | 28,841 | 6,358 | 21,760 | 538 | 185 | 5 | 4 (grep 1, read 1, edit 1, shell 1) | pass | 13.45 |

Both arms changed only the expected file and produced equivalent diffs. One preserved failed attempt, `_failed_N_bug1_with_r2_timeout600s`, had 0 tokens (the harness `--timeout 600` killed a stalled first attempt at the same ceiling as the runner's 600 s model timeout); it was retried once with `--timeout 900` and succeeded as `N_bug1_with_r2`. It is not counted.

### Per-run rc.10 reference records (17 runs, both tasks)

| Run | Total | Prompt | Output | Reasoning | Model calls | Attempts | Verify | Eval | Wall (s) |
|---|---:|---:|---:|---:|---:|---:|---|---|---:|
| `C_p2_fixed_with_r50` | 15,251 | 11,825 | 1,263 | 2,163 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 23.07 |
| `C_p2_fixed_with_r51` | 15,132 | 11,847 | 1,215 | 2,070 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 18.85 |
| `C_p2_fixed_with_r52` | 16,080 | 11,791 | 1,376 | 2,913 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 25.68 |
| `C_p2_fixed_with_r53` (8k pack) | 22,803 | 12,442 | 2,043 | 8,318 | 2 | 2 | ok, applied (2 files) | pass 11/11, PHP lint ok | 61.59 |
| `C_p2_fixed_with_r54` (8k pack) | 22,594 | 12,442 | 2,066 | 8,086 | 2 | 2 | ok, applied (2 files) | pass 11/11, PHP lint ok | 64.35 |
| `C_p2_fixed_with_r55` (8k pack) | 10,663 | 6,136 | 875 | 3,652 | 1 | 1 | ok, applied (2 files) | pass 11/11, PHP lint ok | 27.13 |
| `C_p1_fixed_with_r56` | 13,721 | 11,802 | 772 | 1,147 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) | 14.50 |
| `C_p1_fixed_with_r57` | 13,436 | 11,802 | 1,028 | 606 | 1 | 0 | n/a (answer) | pass 11/11 | 11.44 |
| `C_p1_fixed_with_r58` | 13,168 | 11,802 | 840 | 526 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) | 10.06 |
| `C_p1_fixed_with_r59` (8k pack) | 7,081 | 5,831 | 1,001 | 249 | 1 | 0 | n/a (answer) | pass 10/11 (miss: `event_lead_model`) | 9.82 |
| `C_p1_fixed_with_r60` (8k pack) | 7,414 | 5,831 | 761 | 822 | 1 | 0 | n/a (answer) | pass 11/11 | 12.75 |
| `C_p1_fixed_with_r61` (8k pack) | 7,879 | 5,831 | 914 | 1,134 | 1 | 0 | n/a (answer) | pass 11/11 | 17.39 |
| `O_plain_runner_r1_rc10` | 41,203 | 297 | 10,426 | 30,480 | 1 | 1 | ok, applied (3 files) | static 6/6 | 203.70 |
| `O_plain_runner_r2_rc10` (retry) | 51,311 | 297 | 10,783 | 40,231 | 1 | 1 | ok, applied (3 files) | static 6/6 | 225.82 |
| `O_plain_runner_r3_rc10` | 98,858 | 620 | 12,693 | 85,545 | 2 | 1 | ok, applied (3 files) | static 6/6 | 519.42 |
| `O_zodchi_runner_r1_rc10` | 0 | 0 | 0 | 0 | 1 | 0 | failed — 300 s model timeout after retry | 0/6 (no files) | 300.60 |
| `O_zodchi_runner_r2_rc10` | 0 | 0 | 0 | 0 | 1 | 0 | failed — 300 s model timeout after retry | 0/6 (no files) | 300.23 |

Wall time was 9.82–64.35 s for the Laravel app and 203.70–519.42 s for Nokia from scratch; each failed Zodchi-style prompt attempt ran to the 300 s model timeout. On every successful Laravel app edit + verify and Nokia from scratch run the runner JSON reported `ok:true` and `verify_patch` applied (2 files for Laravel app edit + verify, 3 for Nokia from scratch). `C_p2_fixed_with_r53` / `r54` used 2 model calls and 2 verify attempts (only the final successful verify wrote `attempt-1.log`); `r55` succeeded on 1 call. From-scratch `r2`'s first attempt hit the 300 s timeout and succeeded on its retry; `r3` used 2 calls (one repair). Both Zodchi-style prompt runs failed after a retry, with 0 tokens and no files. Pack JSON and verify logs live under each run's isolated `trace/` (`task_packs/<packId>.json`, `verify_logs/<packId>/attempt-1.log`).

Retries and extra calls: Laravel app edit + verify at 8k `r53`/`r54` used 2 model calls and 2 verify attempts; `r55` succeeded on 1 call (10,663). No Laravel app run hit an upstream error or timeout. The 8k pack on understand the code cut the mean to 7,458.00 and still passed 3/3 (mean 10.67/11 vs 10.33/11 at the 16k pack) — the rc.9 zero-pass comprehension regression is gone. On edit + verify, 8k passed 3/3 at 11/11 but 2/3 runs needed a second model call; its mean 18,686.67 is above the 16k-pack 15,487.67, and only the single-call run (10,663) is lower.

### Baselines (Nokia 3310)

| Baseline | Tokens | Runs | Static eval | Notes |
|---|---:|---:|---|---|
| Fresh from-scratch WITHOUT (`O_plain_without_r1_rc6`) | 1,972,823 | 1 | fail, 4/6 | Built one self-contained `index.html` (40,813 B) instead of three files — reported as-is, not discarded |
| Archived from-scratch WITHOUT (`A_without_r2`) | 2,804,344 | 1 | pass | The earlier static-passing three-file run; kept as the alternate baseline |
| Fresh Zodchi-style prompt WITHOUT (`O_zodchi_without_r1_rc6`) | 2,510,047 | 1 | pass, 6/6 | Same 560-byte prompt as the Zodchi-style variant |
| Aborted from-scratch WITHOUT attempt | 10,486,882 | 1 | not run | Killed externally by SIGTERM at ~1,249 s; preserved, **not used** in any figure |

Because the fresh from-scratch baseline failed the three-file expectation, every Nokia savings percentage above is also shown against the archived 2,804,344 run. Neither baseline was hand-picked after the fact: both are published alongside the wins.

### Agentic rc.6 WITH MCP (pre-fix) — what happened

The intended pack → `verify_patch(apply_on_pass:true)` → applied flow **did run** in both WITH from-scratch runs (each applied on attempt 1, in a run-local `trace/` directory), but the model did not use it as the sole path.

| Run | Arm / variant | Total | Steps | Static eval | What happened |
|---|---|---:|---:|---|---|
| `O_plain_with_r1_rc6` | WITH / from scratch | 7,713,983 | 39 | pass 6/6 | Applied the pack, then spent ~40 host tool calls self-testing; 88 KB verify payload |
| `O_plain_with_r2_rc6` | WITH / from scratch | 1,897,642 | 16 | pass 6/6 | Applied on attempt 1, then self-tested and refined; second verify hit `stale` |
| `O_plain_without_r1_rc6` | WITHOUT / from scratch | 1,972,823 | 30 | fail 4/6 | Single-file HTML output (see baselines) |
| `O_zodchi_with_r1_rc6` | WITH / Zodchi-style prompt | 2,254,640 | 18 | pass 6/6 | MCP connected, **0 trace calls** — the +10.18% vs its WITHOUT is unrelated to trace-mcp |
| `O_zodchi_without_r1_rc6` | WITHOUT / Zodchi-style prompt | 2,510,047 | 23 | pass 6/6 | Baseline |

From-scratch WITH mean and median are both 4,805,813 (n=2) — **−143.60% saved** vs the fresh from-scratch baseline (2.44× the baseline) and **−71.37%** vs the archived one. From-scratch r2 alone was +3.81% vs fresh and +32.33% vs archived. Cache reads were 92–97% of every total; the one-shot flow did not stop the loop. The WITH from-scratch `r1` outlier (7,713,983) vs `r2` (1,897,642) comes from 39 vs 16 steps and self-testing after apply.

#### Agentic rc.6 on the existing Laravel app (paired same-session baseline)

| Prompt / scope | WITHOUT | rc.6 WITH | Delta | Saved % | Ratio | Eval |
|---|---:|---:|---:|---:|---:|---|
| Understand the code (n=1) | 98,110 | 180,062 | +81,952 | **−83.5%** | 1.84× | pass 10/11 both |
| Edit + verify (n=1) | 166,515 | 149,846 | −16,669 | **+10.0%** | 0.90× | pass 11/11 both |
| Both tasks (n=2) | mean 132,312.5 | mean 164,954 | +65,283 | **−24.7%** | 1.25× | — |

Both WITH runs started with `get_task_context(mode:"pack")`. Edit + verify's WITH run called `verify_patch(apply_on_pass:true)` once and got `ok:true, applied:true`, attempt 1/3, 2/2 PHP lint checks, changing only the two expected files; the WITHOUT run used one native edit and changed the same two files. Understand the code's WITH run cost 1.84× its baseline because it still did search, get_symbol, grep and read calls after the pack. Relative to rc.5 fresh numbers, rc.6 WITH mean was −41.3% lower, but fresh WITHOUT also drifted −16.7%; saved% improved from −77.1% to −24.7%. Sample is n=1 per task.

Two rc.6 caveats: pack checks were empty in the Laravel app runs (`verify_patch` linted only the changed files, so pack-level checks were not exercised; the rc.6 one-shot pack was `mode:"create"` on an empty index for Nokia, so existing-code packs are only exercised by the Laravel app), and Laravel app rc.6 wall times are indicative only — another measurement ran concurrently; tokens are the metric.

### Prior comparison — rc.8 official results (labelled prior)

The rc.8 official run (4.0.0-rc.8, `fd79af831`, same model; n=1 per Laravel app task and pack; Nokia from scratch n=3, Zodchi-style prompt n=2) is retained as a prior measurement in [`benchmarks/oneshot/results-rc8.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc8.json). It is not the current result:

| Setting | rc.8 official | rc.10 mean (n=3) | Δ total | rc.8 eval | rc.10 eval |
|---|---:|---:|---:|---|---|
| Existing Laravel app — understand the code, 16k pack | 17,298 | **13,441.67** | **−22.29%** | 10/11 | 3/3 pass (mean 10.33/11) |
| Existing Laravel app — edit + verify, 16k pack | 20,186 | **15,487.67** | **−23.28%** | 11/11 | 3/3 pass (11/11 ×3) |
| Existing Laravel app — both tasks (average), 16k pack | 18,742 | **14,464.67** | **−22.82%** | — | 3/3 pass all combinations |
| Existing Laravel app — understand the code, 8k pack | 10,048 | **7,458.00** | **−25.78%** | 8/11 | 3/3 pass (mean 10.67/11) |
| Existing Laravel app — edit + verify, 8k pack | 20,314 | **18,686.67** | **−8.01%** | 11/11 | 3/3 pass (11/11 ×3) |
| Existing Laravel app — both tasks (average), 8k pack | 15,181 | **13,072.33** | **−13.89%** | — | 3/3 pass all combinations |
| Nokia 3310 from scratch mean (n=3) | 38,606.67 (median 42,447) | **63,790.67** (median 51,311) | **+65.23%** | static 3/3 | static 3/3 |
| Nokia 3310 — Zodchi-style prompt mean (n=2) | 44,366.5 | **not reported** (0/2 timed out) | n/a | static 2/2 | 0/2 (no files) |

rc.8's per-run Laravel app totals were 17,298 / 20,186 at the 16k pack and 10,048 / 20,314 at 8k; its Nokia from scratch runs were 28,794 / 42,447 / 44,579 and its Zodchi-style prompt runs 35,066 / 53,667.

rc.7 preview runs (via a local header-injector proxy, before #2157) gave understand 17,923, edit 20,344, understand-8k 10,125, edit-8k 16,334, from scratch 33,561/58,419/28,291, Zodchi-style 36,188/33,120 — consistent with rc.8 and kept for prior reference only.

</details>

<details markdown="1" id="reproduction">
<summary>Reproduce</summary>

The committed reference data and its deterministic renderer are in this repository: [`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json) (the earlier 25 Dec rc.10 reference values) and [`benchmarks/oneshot/summarize.mjs`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/summarize.mjs) (default reads rc10; pass `--results results-rc8.json --measurement rc8` for the prior rc.8 view). `benchmarks/oneshot/results-rc8.json` keeps the prior rc.8 results and rc.6 baselines. The 26 Dec 2026 rerun on master `f3dc3e38f` (post-#2193) is recorded in the private benchmark artifact directory, not this repository: Nokia `r4`–`r6`, original Laravel p1 `r70`–`r72` (16k) / `r76`–`r78` (8k), p2 `r73`–`r75` (16k) / `r79`–`r81` (8k), one-file tasks `rv1`/`bug1` WITH `r1`–`r3` and WITHOUT `r1`–`r2`. Re-collecting a run needs a paid model API key and the external harness described in `benchmarks/oneshot/methodology.md` — its run-driver scripts are **not** in the public checkout, so the commands below are the invocation recorded in the benchmark artifact directory, not a scripted path you can run from a clean clone.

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

Credentials are read from `TRACE_MCP_ONESHOT_API_KEY`, falling back to `OPENCODE_API_KEY`; `--api-key-env <NAME>` selects another variable. Options include `--mode patch|answer`, `--files <csv>`, `--budget <n>`, `--max-attempts <n>` (default: pack max attempts), `--model <id>`, `--base-url <url>`, `--effort low|high|max`, `--no-apply` and `--json`.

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

The per-run driver scripts live in the private benchmark artifact directory (not this repository) and create one run directory per arm with `summary.json`, `eval.json`, `tools.json`, `out.json`, and (for runner runs) `trace/task_packs/` and `trace/verify_logs/`. For the 26 Dec rerun the recorded run identifiers were Nokia `r4`–`r6`; original Laravel p1 `r70`–`r72` (16k) / `r76`–`r78` (8k) and p2 `r73`–`r75` (16k) / `r79`–`r81` (8k); one-file tasks `N_rv1_with_r1`–`r3`, `N_bug1_with_r1`–`r3`, `N_rv1_without_r1`–`r2`, `N_bug1_without_r1`–`r2` (the first `N_bug1_with_r2` attempt hit a 600 s harness timeout with 0 tokens and was retried with `--timeout 900`). For the rc.10 reference the recorded run identifiers were existing Laravel app edit + verify `r50`–`r52` (16k pack), `r53`–`r55` (8k pack), understand the code `r56`–`r58` (16k), `r59`–`r61` (8k); Nokia from scratch `r1`–`r3` (`r2` retried once after a 300 s timeout) and Zodchi-style prompt `r1`–`r2` (both attempts and retries timed out at 300 s with 0 tokens). The rc.6 agentic baselines are unchanged and are carried in the committed results files.

Whole runs are sequential. `--dry-run` validates paths before spending model calls; `eval.json` records the static checks. None of the harnesses touch the live `~/.trace`, `~/.config/opencode` or port 3741.

</details>

## Sources and related

- Measurement data: the 26 Dec 2026 rerun on master `f3dc3e38f` (post-#2193) — raw records in the private benchmark artifact directory, not this repository; [`benchmarks/oneshot/results-rc10.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc10.json) (earlier rc.10 reference) and [`results-rc8.json`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/results-rc8.json) (prior reference); [`methodology.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/methodology.md) and [`schema.md`](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/benchmarks/oneshot/schema.md) document provenance, token accounting, task definitions and the record schema. The original per-run markdown notes live in the private benchmark artifact directory and are not part of this repository.
- Zodchi published reference: the Zodchi site (`https://axisrow.github.io/zodchi/`) and `axisrow/zodchi` branches `codex-gateway-2026-12-20` / `nokia-3310-2026-12-21`; downloaded dataset 120 rows / 60 pairs.
- Other measurements: [PR review context benchmark](pr-context-benchmark.md) (`docs/_data/pr_context_bench.json` and `pr_context_quality.json`, measured at 3.48.1, `e5ae1038`, 22 December 2026), [TOON output savings](toon-savings.md), [tool response tokens](/perf/response-tokens/) (`docs/_data/response_tokens.json`, measured at 3.31.0, `76996eb9`, 21 September 2026) and Benchmark Lab (`docs/_data/benchmark_lab.json`, 3.33.0, `4e1ac4fd`, 26 September 2026).
- [Comparisons hub](comparisons.md) · [How to reduce Claude Code token usage](reduce-claude-code-token-usage.md) · Client guides: [Claude Code](clients/claude-code.md), [Codex CLI](clients/codex.md), [OpenCode](clients/opencode.md), [Orchestrator](clients/orchestrator.md).
