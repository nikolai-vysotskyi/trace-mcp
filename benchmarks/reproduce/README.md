# Reproducible model benchmarks

Everything needed to repeat the model-based tables: prompts, runner, checks and
aggregation. One command per table. No private repositories, keys or scripts.

**Status:** harness only. The numbers for the next release are not measured yet.
The published effort comparison (`../nokia-effort/manifest.json`, 2026-12-27) used
an earlier private version of this runner, has **one run per cell**, and is not
confirmed by the rules below.

## Commands

| Table | Question | Command |
| --- | --- | --- |
| Create from scratch | What does one working web app cost, with and without trace-mcp, per model and effort? | `node benchmarks/reproduce/run.mjs nokia --trace <version> --runs 3` |
| Create from scratch, DeepSeek V4.1 Flash | The same page for DeepSeek V4.1 Flash on OpenCode Go at reasoning `low`, `high` and `max` | `BENCH_OPENCODE_AUTH_DB=<copy of opencode.db> node benchmarks/reproduce/run.mjs nokia-deepseek --trace <version> --runs 3 --timeout-min 180` |
| Create from scratch, local model | The same for a model on your own machine | `node benchmarks/reproduce/run.mjs nokia-local --trace <version> --runs 3` |
| Existing repositories | What do questions and edits cost in public repositories at pinned commits? | `node benchmarks/reproduce/run.mjs repos --trace <version> --runs 3` |
| Render a finished table | No model calls | `node benchmarks/reproduce/run.mjs table <manifest.json>` |

`--trace` takes an npm version (`4.3.0`) or a path to a built `dist/cli.js`.
Useful options: `--only <regex>` selects runs by id, `--dry-run` lists them,
`--out <dir>` sets the result directory, `--timeout-min` (default 45) limits one
run. Repeat the same command to resume: finished runs are never repeated. If the
trace-mcp build, the harness files, the prices or the timeout changed, the runner refuses
to continue in that directory and asks for a new `--out`.

`--timeout-min` stays at 45 by default, including for `nokia`. A single DeepSeek V4.1 Flash
request at `high` or `max` reasoning can run longer than 45 minutes: its output limit is
384k tokens and throughput varies, so one oneshot call, or one agent run, can exceed the
default. The `nokia-deepseek` cohort therefore uses `--timeout-min 180`. The timeout is part
of the measurement identity: resuming a directory with a different value exits 2.

`BENCH_ONESHOT_ARGS` passes extra flags to the `with` arm's `trace-mcp oneshot` call: the value is
split on whitespace and appended to its argv, for example `BENCH_ONESHOT_ARGS="--split-files"`.
The flags are recorded as `oneshot_args` in the measurement identity; when the variable is unset the
field is omitted, so directories recorded before this option existed still resume.

One runner per `--out` directory. The runner writes `runner.lock` (pid, host, started_at)
there and exits with code 2 if a live runner already holds it. A lock left by a dead
process on the same host, or an unreadable lock, is cleared automatically; a lock from
another host cannot be checked and is refused until removed by hand. The lock is released
on exit and on SIGINT, SIGTERM and SIGHUP (the current run's process group is stopped
first).

Needs Node 22+, git, Google Chrome (`BENCH_CHROME` for another path), and the
logged-in CLI of each model you run: `claude`, `codex`, or `opencode` with a
local OpenAI-compatible server (`BENCH_LOCAL_BASE_URL`). The Django task also needs
a Python version that Django 6.1 supports. The first start downloads trace-mcp,
`playwright-core` and the pinned repositories into the result directory.

The agent arms let a model run shell commands. On macOS the Claude arms are
blocked from writing to your home directory outside the run. Other systems have no
such block: use a container or a spare account.

## What is compared

| Arm | What runs |
| --- | --- |
| `without` | The stock agent: `claude -p`, `codex exec` or `opencode run`, its own tools, no trace-mcp |
| `mcp` | The same agent with the trace-mcp MCP server added (`repos` table only) |
| `with` | `trace-mcp oneshot`: one task pack, one model call without tools, a verified patch, and a retry if verification fails |

`with` is a different way of working, not the same agent with a plugin. Read a
saving in the `with` row as "one-shot instead of an agent". Only the `mcp` row
answers "does adding the server to my agent help?".
`tools_used` counts the tool calls of each agent run, so you can see whether the agent called the
server at all. This arm is the bare server: no hooks and no `CLAUDE.md` guidance from `trace-mcp init`.

Both arms get the same prompt, model and effort, a fresh project, an empty
trace-mcp index and no user settings, plugins, memory or project instructions.
Indexing is recorded as `index_seconds` and `indexed_files` and is not part of
`seconds`. The index uses trace-mcp's default settings. If it misses a project's
files, that is a result of the product and stays in the table.

Tasks:

- **Nokia** ([`nokia.json`](nokia.json)): one 198-byte prompt in Russian (English
  translation in the file), empty project.
- **Nokia, DeepSeek V4.1 Flash** ([`nokia-deepseek.json`](nokia-deepseek.json)): the same
  prompt and originality constraint at reasoning `low`, `high` and `max`, on OpenCode Go.
  Runs the stock OpenCode CLI against the trace-mcp oneshot with the same page checks.
  Needs `BENCH_OPENCODE_AUTH_DB` pointing to a copy of the OpenCode credential database,
  because every run gets an isolated session directory. Both arms send requests through a
  local recording proxy that adds `x-opencode-session`, retries 429/5xx with backoff and
  records the effort, usage and provider-reported list cost. Use `--timeout-min 180`.
- **Express 5.3.0** and **Django 6.1.4** ([`repos.json`](repos.json)): one question
  and one edit each. The edits are features that do not exist upstream, so a model
  cannot recall the solution. Models do know both projects well, which helps
  every arm.

## Rules for a published number

1. The matrix, the prompts, the checks and these rules are committed before the
   measurement starts. A later change to any of them means a new measurement.
2. A headline needs **at least 3 runs in both arms**. The table prints
   `unconfirmed` below that.
3. The primary metric is **cost per working result**: everything spent in the
   cell, failed runs included, divided by the number of passing runs.
4. Every run is reported. Failed and timed-out runs stay in the table. Only runs
   cut off by a subscription limit or by stopping the harness are set aside, and
   they are listed under `excluded` with the reason. Nobody picks runs by looks.
5. A run killed at the time limit reports no usage. Its cost is shown as unknown, the
   cell's cost as a lower bound ("or more"), and no percentage is given for that cell.
   The model request still in flight when the run was stopped stays in the run's `calls`
   with `aborted: true`, `started_at`, `elapsed`, `usage_known: false` and no tokens or
   cost. Tables count it as a non-completed call, never as usage.
6. If the cost ranges of the two arms overlap, the table says so. Such a cell is
   a tendency, not a result.
7. Cells where trace-mcp costs more, is slower or fails are published in the same
   table as the others.

Repeats are the outer loop and the arm order flips every round. So an
interrupted measurement still has equal n in its finished rounds, and neither arm always
runs first. Runs are sequential.

## How things are counted

- **Tokens:** as reported by the CLI or the local server, summed over all model
  calls of the run, including retries and subagents. `input_tokens` includes
  cached and cache-write tokens. `output_tokens` includes reasoning. An `aborted`
  call (the request was still open when the run was killed or the client
  disconnected) keeps `started_at` and `elapsed` but no tokens or cost, and keeps
  the run's usage unknown.
- **Total tokens are not cost.** An agent rereads its cached context on every
  step, and cached input is much cheaper. Compare cost first.
- **Cost, Claude:** `total_cost_usd` from Claude Code. **Cost, Codex:** tokens
  times the list prices in [`nokia.json`](nokia.json) (standard tier, short context, source and
  date in the file). On a subscription this is the list-price equivalent, not
  money paid. **Local models:** no cost.
- **Effort:** passed explicitly in both arms and read back from what was applied:
  Claude Code's Stop hook, Codex's telemetry log, or the request to the local
  server. `effort_verified` is false if they differ.
- **Seconds:** wall time of the agent or of `oneshot`, including its verification.
- **Prompt caches** can survive between runs. They mostly make the agent arms
  cheaper, and no correction is applied.

## What "passed" means

The same rule applies to every arm, and the process must also have finished on its own.

- **Page:** a page exists, loads in Chrome without an uncaught error, renders, and
  its code contains the requested features. This is not a play-through.
- **Edit:** hidden tests from [`checks/`](checks) are copied in after the agent
  has finished and must pass, together with the existing tests of that area.
  Express's own tests are flaky on some machines, so mocha gets `--retries 5`.
- **Question:** the answer names every fact in the task's `facts` list, matched by
  regular expressions. This checks completeness, not the quality of the explanation.

[`page-check.mjs`](page-check.mjs) also plays the page with the sound muted and lists
`defects`, such as keys that act on a hidden screen or horizontal overflow. They do not
change `passed`. `notes` names what it could not cover on that page, so do not rank
pages by the number of defects.

## Results

The result directory gets `manifest.json` and `table.md` after every run. The manifest holds
the versions of every tool (the agent CLI's also per run), the harness commit, the configuration with prices,
and one record per run: model, effort, arm, run number, start time, tokens, cost,
seconds, exit code, verdict with evidence, and each model call. User name, host name
and local paths are removed. `runs/<id>/` keeps the produced project, the raw
logs and the screenshot. The raw logs are **not** scrubbed, so do not publish them unread.

To publish, commit `manifest.json` as `benchmarks/reproduce/results/<table>-<version>.json`.
Anyone can then rebuild the table from it with the `table` command. The DeepSeek V4.1 Flash
Nokia runs (`nokia-deepseek`) are published under [`../nokia-deepseek/`](../nokia-deepseek/README.md):
the current 2027-01-01 cohort (`trace-mcp` 4.6.0, 3 per cell, 180-minute cap) in
[`../nokia-deepseek/2027-01-01/manifest.json`](../nokia-deepseek/2027-01-01/manifest.json),
the earlier 2026-12-28/29 cohorts (`trace-mcp` 4.3.0) in
[`../nokia-deepseek/manifest.json`](../nokia-deepseek/manifest.json), and the separate
2026-12-29 max/with `--split-files` rerun in
[`../nokia-deepseek/2026-12-29-max-split/manifest.json`](../nokia-deepseek/2026-12-29-max-split/manifest.json).
The tables and caveats are in [`../nokia-deepseek/README.md`](../nokia-deepseek/README.md).

## Limits and budget

API keys are removed from the environment, so runs use the CLI's subscription login.
`--allow-api-key` passes them through and **will bill your account**. The runner stops
before the next run when a Claude usage window reaches 93% (`--max-usage`), when a limit is hit,
or when the CLI reports paid overage. Codex does not report its remaining limit, so there it can only
stop after a refusal.

Plan for the release measurement, based on the single round of 2026-12-27
(list-price equivalents):

| Part | One round | n=3 | n=5 |
| --- | --- | --- | --- |
| Nokia, 3 Claude models, 18 cells | $10.8, 1 h 45 min | $32, 5 h 15 min | $54, 8 h 45 min |
| Nokia, 3 Codex models, 18 cells | $6.1, 1 h 10 min | $18, 3 h 30 min | $30, 5 h 45 min |
| Nokia, qwen4, 6 cells | local, 1 h 50 min | 5 h 30 min | 9 h 10 min |
| Repositories, 24 cells | Express on Haiku (6 cells): $0.05, 10 min. The rest is not measured yet | | |

$8.7 of Claude runs used 51% of one 5-hour window and 5% of the weekly limit, while
other work ran on the same account. So n=3 for all Claude cells needs about two
5-hour windows and a fifth of the week. That fits, and **n=3 for the full Claude
matrix is the target**. Raise only the headline cells to n=5
(`--runs 5 --only <cell>`), and decide which cells those are before looking at the results. Codex needs
available credits first. If they do not cover n=3, publish its cells as unconfirmed.

Order: `repos` round 1 to learn its cost, then `nokia` for Claude, `nokia-local`,
then Codex.
