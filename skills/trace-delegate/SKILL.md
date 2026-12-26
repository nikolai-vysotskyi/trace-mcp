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

## Read the result

- `"ok": true`: the change is applied and its checks passed. Report `verify.changedFiles` briefly and stop. Do not re-read the files to confirm.
- `"ok": false`: nothing was applied. Do the task yourself, using `error` and `verify.error` as your starting point. Do not retry the same command more than once.

## Delegate without being asked

Set `TRACE_MCP_DELEGATE=1` to have the Claude Code prompt hook hand every edit request to this command (macOS and Linux). It is off by default: it spends a second model call on your own login.

## Orchestrators

For a bounded task you would give to a subagent or worker, run this command in that
project instead. A new agent pays for its whole startup context before its first edit;
this pays for one model call.
