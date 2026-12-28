# Existing-repo benchmark

Does the trace-mcp plugin make Claude Code cheaper on an existing codebase, without
worse results? Twelve tasks on three public repositories at pinned commits. Anyone
can run it.

It also measures `trace-mcp oneshot` on the same tasks: see [One-shot](#one-shot).

**Plugin result so far: no.** Results are equally good, but on this task set the plugin
used 12% more tokens and cost 16% more (Claude Haiku 5.5, 28 December 2026).

## Arms

- **without**: Claude Code alone.
- **with**: Claude Code plus the trace-mcp **plugin**: MCP server, hooks and guidance.
  This is not the bare MCP server; numbers for that setup will differ.
- **oneshot**: `trace-mcp oneshot --via claude`, the headless command that sends one
  prepared prompt instead of running an agent. It has no tools, so only the model, effort,
  prompt and repository match the other arms.

All arms get the same model, effort, prompt and a fresh copy of the repository. The two
agent arms also get the same tools. User settings, memory and other MCP servers are off.

Claude Code reads `CLAUDE.md` from every parent folder, so a work folder below your home
directory adds your own `~/.claude/CLAUDE.md` to every arm. `run` refuses to start there;
set `BENCH_WORK` to a folder outside it (macOS: `/Users/Shared/trace-existing-repo`; trace-mcp
does not index system temp folders).

## Tasks

| Repository | Language | Commit |
| --- | --- | --- |
| [pallets/click](https://github.com/pallets/click) | Python | `fb0a8e1a6283` |
| [gin-gonic/gin](https://github.com/gin-gonic/gin) | Go | `83c3daf63456` |
| [koel/koel](https://github.com/koel/koel) | PHP (Laravel) | `a6543064ac9a` |

Each has a question, a small edit, a bug fix and a feature with a test. Prompts and
checks are in [`tasks.json`](tasks.json). They were committed before the first model
run (`17deb4444`); later only field names changed.

- **Edits** are judged by code that runs the changed behaviour. The agent never sees
  it. `self-test` proves that each check fails on the untouched repository and passes
  on the patch in [`reference/`](reference).
- **Questions** are judged by a fixed list of facts the answer must name, and the
  repository must be unchanged. This does not judge how well the answer is written.

## Run it

Needs git, Python 3, Go, PHP 8.3+, Node 22+ and a logged-in `claude` CLI.

For the one-shot arm to verify patches with the project's own tests, the source
checkouts also need their test dependencies installed once: a Python virtualenv with
pytest for click, Composer `vendor/` (plus `.env` from `.env.example`) for koel, and Go
modules for gin. Without them one-shot has no test that can judge an edit, so it hands
the task back instead of reporting a syntax-only success.

```sh
pnpm install && pnpm run build
python3 benchmarks/existing-repo/run.py self-test                # no model calls
python3 benchmarks/existing-repo/run.py run --trace . --runs 3   # 72 runs
python3 benchmarks/existing-repo/run.py report benchmarks/existing-repo/results/local.jsonl
```

`--tasks gin` or `--tasks click-bug` runs a part, `--models` and `--effort` change the
model. Runs use your Claude login and count against its limit. Every run is written to
the file, failed ones too. A run the API refused or a timeout killed has no token
count and is left out of the averages.

## One-shot

```sh
python3 benchmarks/existing-repo/run.py run --trace . --arms without oneshot \
  --models claude-haiku-5-5 claude-sonnet-5-6 --out benchmarks/existing-repo/results/mine.jsonl
python3 benchmarks/existing-repo/run.py savings benchmarks/existing-repo/results/mine.jsonl
```

`savings` reports each `--budget` separately, against the same runs without trace-mcp. For the
budget-2000 numbers below, give it both Haiku files.

**One-shot does not save 99% of prefill on these tasks.** When both arms passed, it saved
about 87% (Haiku 5.5: median 86.5%, total 86.9%; Sonnet 5.6: median and total 87.5%). None
of the 50 passed pairs reached 99%. One-shot passed 24/36 and 26/36 runs; Claude Code alone
passed 36/36 with both models.

**Before measurement, 4.4.0.** The tables below are kept as published for build
`0dfed4cfc`. A follow-up change on branch `orchestrator/trace-mcp-302/oneshot-verified-edits`
makes a one-shot pack match task words to indexed symbol names and their usages, keeps
frontend and docs out when the task rules them out, and verifies a patch with the project's
own tests before reporting `ok` (a syntax-only check escalates to an agent instead of
applying). The after-measurement runs separately on that build (Koel first on Haiku 5.5,
Sonnet 5.6 and DeepSeek, then the remaining tasks on Haiku if budget allows) and will be
added here when it lands. The before numbers below are unchanged.

Build `0dfed4cfc` (4.4.0), effort `low`, 3 runs per cell, 28 December 2026. Prefill is all
input, cached or not. Task rows are medians of all three runs, failed ones included.

### Claude Haiku 5.5

| Task | Prefill without | Prefill oneshot | Prefill saved | Output without | Output oneshot | Cost without | Cost oneshot | Passed without | Passed oneshot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| click-question | 160,178 | 9,622 | 94.0% | 4,508 | 1,642 | $0.0076 | $0.0027 | 3/3 | 0/3 |
| click-small | 176,836 | 43,191 | 75.6% | 3,520 | 2,181 | $0.0059 | $0.0097 | 3/3 | 3/3 |
| click-bug | 97,302 | 21,212 | 78.2% | 1,982 | 779 | $0.0034 | $0.0046 | 3/3 | 3/3 |
| click-feature | 388,805 | 21,231 | 94.5% | 8,189 | 2,891 | $0.0121 | $0.0057 | 3/3 | 3/3 |
| gin-question | 95,628 | 12,539 | 86.9% | 4,543 | 685 | $0.0060 | $0.0028 | 3/3 | 0/3 |
| gin-small | 76,106 | 25,449 | 66.6% | 1,082 | 187 | $0.0026 | $0.0052 | 3/3 | 3/3 |
| gin-bug | 271,074 | 24,610 | 90.9% | 5,177 | 5,543 | $0.0084 | $0.0077 | 3/3 | 3/3 |
| gin-feature | 116,872 | 24,653 | 78.9% | 2,430 | 2,139 | $0.0049 | $0.0060 | 3/3 | 3/3 |
| koel-question | 543,817 | 11,287 | 97.9% | 7,822 | 1,132 | $0.0173 | $0.0028 | 3/3 | 0/3 |
| koel-small | 182,236 | 22,363 | 87.7% | 2,234 | 388 | $0.0077 | $0.0047 | 3/3 | 3/3 |
| koel-bug | 209,389 | 7,708 | 96.3% | 3,626 | 1,732 | $0.0087 | $0.0025 | 3/3 | 3/3 |
| koel-feature | 422,109 | 4,847 | 98.9% | 5,649 | 1,707 | $0.0136 | $0.0018 | 3/3 | 0/3 |

| Pairs | Count | Median prefill saved | Total prefill saved | Median cost saved | Total cost saved |
| --- | ---: | ---: | ---: | ---: | ---: |
| Both passed, all tasks | 24 | 86.5% | 86.9% | 4.4% | 10.0% |
| Both passed, edits only | 24 | 86.5% | 86.9% | 4.4% | 10.0% |
| All pairs, failures included | 36 | 90.6% | 91.0% | 40.1% | 38.2% |
| All pairs, failed one-shots redone by the agent | 36 | | 48.1% | | -5.8% |
| All pairs, one-shot only where `--auto` picks it (15), failures redone | 36 | | 34.5% | | 4.6% |

### Claude Sonnet 5.6

| Task | Prefill without | Prefill oneshot | Prefill saved | Output without | Output oneshot | Cost without | Cost oneshot | Passed without | Passed oneshot |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| click-question | 164,507 | 9,603 | 94.2% | 4,600 | 1,439 | $0.1852 | $0.0528 | 3/3 | 2/3 |
| click-small | 130,753 | 21,555 | 83.5% | 2,423 | 1,054 | $0.0843 | $0.0968 | 3/3 | 3/3 |
| click-bug | 181,851 | 21,193 | 88.3% | 3,816 | 466 | $0.1253 | $0.0894 | 3/3 | 3/3 |
| click-feature | 231,459 | 21,212 | 90.8% | 7,353 | 2,806 | $0.1784 | $0.1129 | 3/3 | 3/3 |
| gin-question | 101,180 | 12,520 | 87.6% | 3,317 | 1,228 | $0.1193 | $0.0624 | 3/3 | 0/3 |
| gin-small | 78,637 | 25,457 | 67.6% | 1,077 | 357 | $0.0526 | $0.1054 | 3/3 | 3/3 |
| gin-bug | 113,097 | 24,591 | 78.3% | 5,099 | 3,770 | $0.1135 | $0.1361 | 3/3 | 3/3 |
| gin-feature | 118,203 | 24,634 | 79.2% | 2,313 | 995 | $0.0883 | $0.1085 | 3/3 | 3/3 |
| koel-question | 711,061 | 11,269 | 98.4% | 9,426 | 1,033 | $0.5095 | $0.0554 | 3/3 | 0/3 |
| koel-small | 296,537 | 22,344 | 92.5% | 4,367 | 218 | $0.2177 | $0.0916 | 3/3 | 3/3 |
| koel-bug | 173,380 | 18,506 | 89.3% | 2,521 | 855 | $0.1419 | $0.0826 | 3/3 | 3/3 |
| koel-feature | 256,162 | 9,699 | 96.2% | 2,792 | 1,622 | $0.1889 | $0.0550 | 3/3 | 0/3 |

| Pairs | Count | Median prefill saved | Total prefill saved | Median cost saved | Total cost saved |
| --- | ---: | ---: | ---: | ---: | ---: |
| Both passed, all tasks | 26 | 87.5% | 87.5% | 27.2% | 26.1% |
| Both passed, edits only | 24 | 85.6% | 87.1% | 15.6% | 20.6% |
| All pairs, failures included | 36 | 89.3% | 91.5% | 41.1% | 48.9% |
| All pairs, failed one-shots redone by the agent | 36 | | 48.5% | | 5.8% |
| All pairs, one-shot only where `--auto` picks it (15), failures redone | 36 | | 23.3% | | 2.3% |

How to read it:

- **Cost falls much less than prefill.** The agent's repeated input is mostly cheap cache
  reads; the one-shot prompt is written to the cache at full price. On short tasks one-shot
  costs more: `gin-small` cost twice as much with both models.
- **A failed one-shot saves nothing**, because the task still has to be done. With the agent
  redoing the failures, prefill falls by about half, and cost ends up 6% higher on Haiku and
  6% lower on Sonnet.
- **`--auto` would use one-shot for 5 of the 12 tasks** and hand the rest to an agent. All
  30 of those runs passed, but over all 12 tasks that saves 34.5% (Haiku) and 23.3% (Sonnet)
  of prefill.
- **Every failed run reported success** (22 of 22, `ok: true`).

### Why it fails

- **Questions (2 of 18 runs passed).** The prepared context leaves out the code that holds the
  answer, or cuts it: for `koel-question` neither `PlayController` nor `SongPolicy` is in it.
- **`koel-feature` (0 of 6).** `app/Enums/ListeningPeriod.php`, the file to change, is not in the
  context. The model writes a test only; the only check that runs is a syntax check, so
  one-shot reports success.
- The other 8 edits passed in all 48 runs.

### What would get closer to 99%

1. **Smaller context.** The default sends 21,000 to 26,000 tokens for most edits. With
   `--budget 2000` the nine edits saved 97.6% of prefill (median) and 67% of cost on Haiku,
   but passed 18/27 instead of 24/27, and 1 of 18 passed pairs reached 99%
   ([data](results/2026-12-28-oneshot-haiku-5.5-budget-2000.jsonl)). Starting small and
   sending more only after a failure is worth testing.
2. **Finding the right code.** Missing it caused every failure above. Smaller contexts need it even
   more: `koel-small` dropped from 3/3 to 0/3.
3. **A real check before reporting success**: run the project's tests, and hand the task to an
   agent when only a syntax check is available. Implemented on the follow-up branch;
   after-measurement pending.

For short tasks 99% is out of reach at any quality. The agent needs about 76,000 tokens for
`gin-small`, so 99% leaves 760, and an empty one-shot call through the Claude CLI already
uses about 900.

### Notes on the one-shot runs

- Repeats of one prompt would hit the previous run's prompt cache and look up to 7 times
  cheaper. Each one-shot run therefore starts with a unique id. The agent arm has no such
  id, so its cost profits from a warm system prompt, as in daily use.
- A first round was discarded: it ran below the home directory, and the machine owner's
  `CLAUDE.md` added about 3,100 tokens to every call of both arms. It showed the same picture
  (about 86% saved, 24/36 and 25/36 passed). One stray baseline run of an aborted start was
  dropped as well.
- Codex was not measured.

## Results

The plugin runs in this section were made below a home directory with a personal `CLAUDE.md`,
which both arms read (see [Arms](#arms)). Both arms had it, but the token counts are too high
and the comparison should be repeated.

[`results/2026-12-28-haiku-5.5.jsonl`](results/2026-12-28-haiku-5.5.jsonl): build
`8f62a46e9`, effort `low`, 3 runs per cell. Tokens include cached input.

| Task | Tokens without | Tokens with | Change | Cost change | Passed without | Passed with |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| click-question | 196,430 | 246,440 | +25% | +32% | 3/3 | 3/3 |
| click-small | 224,807 | 209,489 | −7% | +13% | 3/3 | 3/3 |
| click-bug | 159,679 | 186,965 | +17% | +1% | 3/3 | 3/3 |
| click-feature | 447,769 | 495,292 | +11% | +7% | 3/3 | 3/3 |
| gin-question | 115,619 | 91,418 | −21% | +23% | 3/3 | 3/3 |
| gin-small | 99,292 | 86,109 | −13% | +29% | 3/3 | 3/3 |
| gin-bug | 305,941 | 237,417 | −22% | −5% | 3/3 | 3/3 |
| gin-feature | 132,402 | 147,147 | +11% | +42% | 3/3 | 3/3 |
| koel-question | 416,148 | 728,652 | +75% | +28% | 3/3 | 3/3 |
| koel-small | 280,598 | 400,901 | +43% | +24% | 3/3 | 3/3 |
| koel-bug | 260,479 | 167,978 | −36% | −9% | 3/3 | 3/3 |
| koel-feature | 534,352 | 544,097 | +2% | +15% | 3/3 | 3/3 |
| **All tasks** | 3,173,516 | 3,541,906 | +12% | +16% | 36/36 | 36/36 |

The plugin takes 10% fewer steps, but each step is about 25% larger, because the
context pack is sent again on every turn. It pays off when the pack ends the search
and costs extra when the agent still has to look around.

## Limits

- One model at one effort, three runs per cell, twelve tasks. Single tasks vary a lot
  between runs; read the total, not one row.
- Earlier builds failed some of these tasks, and the causes were fixed before this
  measurement. The tasks are therefore not a clean holdout for the plugin.
