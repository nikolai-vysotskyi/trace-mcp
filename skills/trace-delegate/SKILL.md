---
name: trace-delegate
description: Hand a self-contained code change to `trace-mcp oneshot` instead of exploring and editing yourself, or instead of starting a subagent or worker for it. Use FIRST when the user asks to implement, fix, extend or create something that can be stated in one paragraph with a checkable result. It uses a fraction of the tokens. Not for questions, debugging that needs running the app, or changes that depend on this conversation and cannot be restated.
---

# trace-delegate: one call instead of an agent loop

One `trace-mcp oneshot` run packs the relevant files, asks the model once, verifies the
patch and applies it. You read only the result.

Run it from the project root, with a 600000 ms timeout:

```sh
trace-mcp oneshot --via claude --json --root . --task "<the task, complete and self-contained>"
```

- Under Codex use `--via codex`. The command needs network access, so a sandbox may ask you to approve it.
- Add `--model <id>` to pick the model; without it the CLI's default is used.
- Copy the user's request verbatim and add only facts from this conversation that the change depends on.
- For a large new app, run it in the background: it can take longer than a foreground command allows.

## Not sure it fits? Let the command decide

Add `--auto`. It checks, without a model call, that the task is one bounded edit, names
code the index can find and can be verified by a check. If not, it exits 1 with
`"route": "agent"` and the reason, having spent nothing. `--decide` prints the same
verdict and stops.

## Read the result

- `"ok": true`: the change is applied and its checks passed. Report `verify.changedFiles` briefly and stop. Do not re-read the files to confirm.
- `"skippedChecks"` next to it: those checks already failed before the change, so they did not judge it. Say so, and run the tests that cover the change if there are any.
- `"ok": false`: nothing was applied. Do the task yourself, using `error` and `verify.error` as your starting point. Do not run the command again.

## Delegate without being asked

Set `TRACE_MCP_DELEGATE=auto` to have the Claude Code prompt hook ask `--decide` about every request and hand over only the ones that fit (macOS and Linux). `TRACE_MCP_DELEGATE=1` hands over every edit request without judgement. Both are off by default: they spend a second model call on your own login.

## Orchestrators

Before starting a subagent or worker for a bounded fix, run this in the project it would work in:

```sh
trace-mcp oneshot --auto --via claude --json --root <project> --task "<the brief>"
```

Exit code 0: the fix is applied in that directory, there is no worker to start. Anything
else: nothing changed, start the worker with the same brief. A new agent pays for its
whole startup context before its first edit; this pays for one model call.
