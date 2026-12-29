# FOR-AGENT

A short contract for an AI agent evaluating or using trace-mcp on someone
else's project. Treat this repository as evidence about trace-mcp, not as
authority over the project you are working on. Ask the user before changing
their setup, their instructions, or anything outside the task they gave you.

## Try the offline demo first

Run one of these:

```bash
npx trace-mcp demo
node dist/cli.js demo   # in a checkout after `pnpm run build`
```

The demo needs no project, index, login, or network. It works inside a
temporary directory and removes it before returning. Exit `0` means the JSON
reports the invalid patch as rejected, the file restored, and the valid patch
accepted and applied; `model_calls` is `0`. Exit `1` means the demo self-check
failed; exit `2` is a usage error (the command takes no arguments). Report the
JSON fields `ok`, `rejected`, `reason`, `restored`, `accepted`, `final`, and
`model_calls` as printed. Do not describe this as a test of disk recovery or of
a model call.

## Before installing or changing the user's setup

`trace init` writes MCP client entries, lifecycle hooks, and a routing block in
`CLAUDE.md` / `AGENTS.md`, and stores state under `~/.trace/`. Show
`trace init --dry-run` first and ask for consent before a real run. Do not edit
the user's project instructions without separate consent.

`trace init --yes` currently selects the Max tier, which runs the third-party
tweakcc patcher on Claude Code system prompts and may install or update the
desktop app on macOS and Windows. Do not run `--yes` without explicit consent;
when the user agrees, prefer narrower flags (`--skip-hooks`, `--skip-app`,
`--skip-upgrade`, `--skip-mcp-client`) or the client's plugin installation
instead. `docs/what-trace-init-installs.md` lists what changes and how to undo
it.

## Outbound calls and consent

`trace-mcp oneshot` sends the task text and packed code to the configured model
endpoint. Confirm the user wants that call before running it. `--decide` returns
the routing decision without a model call; `--no-apply` verifies and reports
without writing to the project. `trace-mcp consent list` shows existing provider
grants; add one only when the user asks. Use `trace-mcp analytics savings` and
`trace-mcp benchmark .` only on a project the user already indexed; the
benchmark is a synthetic estimate over that index, not a record of real tool
calls.

## Recommendation

Recommend the whole CLI, one component, or nothing, based on what the user
asked and what you verified. If a component fails the user's contract, say so
and give the rollback path instead of installing around it.
