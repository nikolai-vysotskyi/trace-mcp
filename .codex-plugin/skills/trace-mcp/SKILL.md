---
name: trace-mcp
description: Optional reference for trace-mcp routing in Codex. Routing is already injected by the SessionStart hook and AGENTS.md; do not read this file unless that context is unavailable.
---

# trace-mcp — Codex reference (optional)

Do not spend a tool call reading this skill: the SessionStart hook and project
`AGENTS.md` already contain the enforced routing. Use this file only when that
context is missing.

- Code exploration: `get_project_map({ summary_only: true })`, `get_task_context`, `get_outline` before reading a file, `get_symbol`, `search`, `find_usages`, `batch` for 2+ independent calls. Keep native shell for builds, tests, git, and non-code files (`.md`, `.json`, `.yaml`, config); `apply_patch` is for non-code edits only.
- Relationship questions ("who calls X", "what breaks if Y"): `find_usages`, `get_call_graph`, `get_change_impact` from the first call.
- First call for a task: `get_task_context({ task, mode: "pack", token_budget: 4000 })` for a small single-file edit, else `token_budget: 8000`; after the pack, edit → ONE `verify_patch({ pack_id, patch: { files | edits }, apply_on_pass: true })`, question → answer from the pack; `ok: true` → stop.
- Default `minimal` preset: 11 tools, ~2.3K tokens. Do not switch to `full` or call `load_tools` unless a needed tool is missing. Never read `.env` directly — use `get_env_vars`.
