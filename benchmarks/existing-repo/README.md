# Existing-repo benchmark

Does the trace-mcp plugin make Claude Code cheaper on an existing codebase, without
worse results? Twelve tasks on three public repositories at pinned commits. Anyone
can run it.

**Result so far: no.** Results are equally good, but on this task set the plugin
used 12% more tokens and cost 16% more (Claude Haiku 5.5, 28 December 2026).

## Arms

- **without**: Claude Code alone.
- **with**: Claude Code plus the trace-mcp **plugin**: MCP server, hooks and guidance.
  This is not the bare MCP server; numbers for that setup will differ.

Both arms get the same model, effort, prompt, tools and a fresh copy of the
repository. User settings, memory and other MCP servers are off.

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

## Results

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
