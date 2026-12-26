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

- Use trace-mcp for code: `get_project_map({ summary_only: true })`, `get_task_context`, `get_outline` before reading, `get_symbol`, `search`, `batch` for 2+ independent calls. Shell `cat`/`head`/`tail`/`sed`/`grep`/`rg`/`find` on source and `apply_patch` on code are blocked by execpolicy and the PreToolUse guard; shell stays for builds, tests, git, and non-code files (`.md`, `.json`, `.yaml`, config), `apply_patch` for non-code edits.
- Relationship questions ("who calls X", "what breaks if Y"): `find_usages`, `get_call_graph`, `get_change_impact` from the first call.
- FIRST call for a task: `get_task_context({ task, mode: "pack", token_budget: 4000 })` for a small single-file edit, else `8000`; don't batch map/outline/search first. After the pack: edit → ONE `verify_patch({ pack_id, patch: { files | edits }, apply_on_pass: true })`; question → answer from the pack; `ok: true` → STOP.
- Default `minimal` preset: 11 tools, ~2.3K tokens. Don't switch to `full` or call `load_tools` unless a needed tool is missing. Never read `.env` — use `get_env_vars`.
<!-- trace:end -->
```
