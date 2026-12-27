---
title: "Same Prompt at Three Effort Levels — trace-mcp"
description: "Seven models build one Nokia 3310 page at three effort levels, with and without trace-mcp. Compare tokens and cost, and play each demo."
category: benchmarks
updated: 2026-12-27
schema: effort
---

# One prompt, seven models, three effort levels

**This is one run per cell.** A single run can land high or low by chance, so read each pair as an example, not as an average. The [benchmarks page](/benchmarks.html) has the repeated runs.

Every page below was built from the same 198-byte Nokia 3310 prompt in an empty project. **Without** is the stock agent. **With** is `trace-mcp oneshot` 4.1.0: one task pack, one model call if the first attempt passes, and one verified patch. The levels are low, medium and high, except for Qwen4, which ran low, high and xhigh. Select a screenshot to enlarge the pair, or play the demo.

{% include effort-matrix.html %}

## How to read the numbers

- **Generation** is every token the model wrote, including reasoning. **Prefill** is all input, including cached input. Cached input is cheaper, so cost falls less than prefill does.
- **Cost** is what Claude Code reported for Claude models. For Codex models it is an estimate at standard API list prices. Both ran on subscriptions.
- **Percentages** compare with to without. Blue means lower with trace-mcp, and red means higher.
- **A run counts as successful** if the page loads without JavaScript errors and its code contains Snake, SMS and a ringtone. We did not score how well each page plays, so open the demos and judge for yourself.
- **Screenshots** show a fresh load with no input. The prompt is in Russian, so most pages are too.

The baselines ran in Claude Code 2.1.358, Codex CLI 0.179.0 and, for Qwen4, OpenCode 2.6.7, on 27 December 2026. The [full dataset](https://github.com/nikolai-vysotskyi/trace-mcp/blob/master/docs/_data/nokia_effort_matrix.json) has the exact count for every run.
