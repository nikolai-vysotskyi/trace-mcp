# trace-mcp Codex guidance (optional AGENTS.md block)

Codex plugins ship `skills/` (auto-discovered) and hooks, but Codex 0.179.0 does not auto-load an `AGENTS.md` from a plugin bundle. Copy this block into either:

- `<project>/AGENTS.md` for one repository, or
- `~/.codex/AGENTS.md` for every Codex session on the machine.

The plugin's `SessionStart` hook injects a shorter version of the routing reminder automatically; this file is for users who want persistent project/global instructions.

```md
## trace-mcp routing (Codex)

- Use trace-mcp MCP tools for code exploration, search, call graphs, change impact, tests, security, and refactors. Keep native shell for builds, tests, git, commands, and non-code files (.md, .json, .yaml, configs). Edit with apply_patch.
- Start with `get_project_map` (`summary_only: true`) and `get_task_context`; call `get_outline` before reading a code file and `get_symbol` for one symbol. Use `batch` for 2+ independent queries. After editing, call `register_edit`; do not re-read the file to verify.
- Relationship questions ("who calls X", "what breaks if Y", "which tests cover Z") use `find_usages`, `get_call_graph`, `get_change_impact`, or `get_tests_for` from the first call. An isolated light lookup can stay native.
- Keep the context lean: the default `minimal` preset is ~29 tools / ~11.6K tokens including instructions. Do not switch to the `full` preset or call `load_tools` unless a needed tool is absent; then load only that tool. Prefer `get_outline` + `get_symbol` over whole-file reads, and `batch` over serial calls.
- Route by quality, not just cost: check `check_rename` before `apply_rename`; run `check_quality_gates` (`scope: "changed"`) and `get_tests_for` after edits; use `scan_security` on security-sensitive changes. If a trace result is empty, read its confidence/caveat or `_meta` fields before concluding the relationship does not exist.
- The PreToolUse guard blocks shell exploration of source trees; if it blocks a command, call `get_outline`/`get_symbol`/`get_task_context` instead of retrying the same shell command.
```
