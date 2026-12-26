# trace-mcp Codex guidance (AGENTS.md block)

Codex plugins ship `skills/` (auto-discovered) and hooks, but Codex 0.179.0 does
not auto-load an `AGENTS.md` from a plugin bundle. `trace-mcp init --mcp-client
codex` installs the block below into `<project>/AGENTS.md`; you can also paste
it into `~/.codex/AGENTS.md` manually for every Codex session on the machine.

The plugin's `SessionStart` hook injects a shorter version of the routing
reminder automatically; this block is the persistent copy. Keep it in sync with
the block in `src/init/codex.ts`.

```md
<!-- trace:start -->
## trace-mcp routing (Codex, enforced)

- Code exploration uses trace-mcp tools only: `search`, `get_outline`, `get_symbol`, `find_usages`, `get_task_context`, `batch`. Shell `cat`, `head`, `tail`, `sed`, `grep`, `rg` and `find` on source files are rejected by Codex execpolicy and the PreToolUse guard; native `apply_patch` on source files is rejected too.
- Shell remains for builds, tests, git status/commit, and non-code files (`.md`, `.json`, `.yaml`, config). Use `apply_patch` only for non-code edits.
- FIRST call: `get_task_context({task, mode: "pack", token_budget: 4000})` for a small single-file edit, else `token_budget: 8000`. Do not batch `get_project_map`/`get_outline`/`search` first — the pack covers the files.
- After the pack: edit task → ONE `verify_patch({pack_id, patch: {files | edits}, apply_on_pass: true})`; comprehension question → answer from the pack. `ok: true` → STOP with a 2-line summary and no more tool calls.
- The `minimal` preset is enough; do not call `load_tools` unless a needed tool is genuinely absent. Never read `.env` directly — use `get_env_vars`. After a native non-code edit, call `register_edit`.
<!-- trace:end -->
```
