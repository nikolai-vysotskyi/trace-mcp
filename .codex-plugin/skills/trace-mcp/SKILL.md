---
name: trace-mcp
description: Use trace-mcp tools for code navigation, impact analysis, and framework-aware queries instead of shell/Read/Grep. Activate whenever the agent needs to explore, understand, or modify a codebase that has trace-mcp indexed.
---

# trace-mcp — Code Intelligence Routing (Codex)

trace-mcp is a framework-aware code intelligence MCP server. Its tools return semantic, structured results over a cross-language dependency graph and are cheaper and more accurate than native file exploration.

## Codex flow (enforced)

1. **Orient once:** `get_task_context` with `mode: "pack"` and `token_budget: 4000` for a small single-file edit, `8000` otherwise. Do not batch `get_project_map` / `get_outline` / `search` first.
2. **Edit tasks:** after the pack, make ONE `verify_patch({ pack_id, patch: { files: {…} | edits: [{file, old, new}] }, apply_on_pass: true })` call with the complete change. It checks hashes, applies in an isolated copy, runs checks, then applies to the workspace on pass. Fix and retry on `ok: false` (max `pack.maxAttempts`).
3. **Comprehension tasks:** after the pack, answer from the pack — no more tool calls.
4. **Stop:** after `ok: true` + `applied: true`, reply with a short summary; do not call more tools.

Native shell `cat`/`head`/`tail`/`sed`/`grep`/`rg`/`find` on source files and native `apply_patch` on source files are blocked by Codex policy and the PreToolUse guard. Shell remains for builds, tests, git status/commit, and non-code files (`.md`, `.json`, `.yaml`, config); `apply_patch` is allowed for non-code edits only. After a non-code edit, call `register_edit({ file_path })` (or `files`/`edits`).

## Decision matrix

| Task | trace-mcp tool |
|---|---|
| Find a symbol by name | `search` |
| Understand a file before editing | `get_outline` |
| Read one symbol's source | `get_symbol` |
| What breaks if I change X | `get_change_impact` |
| Who calls this / what does it call | `get_call_graph` |
| All usages of a symbol | `find_usages` |
| Implementations / classes implementing X | `get_implementations` / `search` with `implements` |
| Tests for a symbol, file, or route | `get_tests_for` |
| Project overview | `get_project_map` (`summary_only: true`) |
| Task context / patch pack | `get_task_context` / `get_feature_context` |
| Request flow, model context, component tree | `get_request_flow` / `get_model_context` / `get_component_tree` |
| Circular dependencies / dead code / audit | `get_circular_imports` / `get_dead_code` / `self_audit` |
| Complexity, hotspots, debt | `get_complexity_report` / `get_risk_hotspots` / `get_tech_debt` |
| Env keys or config discovery | `get_env_vars` (keys + types only, never values) |

Use the `minimal` preset; only call `load_tools({ tools: [...] })` when a needed tool is genuinely absent. `batch` runs 2+ independent calls in one request (max 10).

## Environment safety

- Never read `.env` files directly (Read/Grep/Glob/shell `cat`) and never dump the environment (`os.environ`, `process.env`). Use `get_env_vars` — it masks sensitive values and returns keys, types and formats only.
- `get_env_vars { pattern: "DB_" }` filters by key prefix; `get_env_vars { file: ".env", redacted: true }` gives a redacted per-file view.

## Token rules

1. Batch 2+ independent queries; never read the same file twice (`get_outline`, then `get_symbol`).
2. Prefer `get_context_bundle` over chained `get_symbol` calls (it deduplicates shared imports).
3. Do not re-read a file to verify an edit; `register_edit` keeps the index fresh.
4. Before creating a new symbol, call `check_duplication({ name, kind })`.
5. Do not delegate code exploration to subagents — they add ~50K tokens of overhead before doing any work.

## Quality routing

- Cross-file renames: `check_rename` → `apply_rename`.
- After edits: `get_tests_for`; use `scan_security` on security-sensitive changes; `check_quality_gates({ scope: "changed", use_default_gates: true })` only when you want a gate check (no configured gates returns `NO_GATES_CONFIGURED`).
- If a trace result is empty, read its `confidence`/caveat or `_meta` fields before concluding the relationship does not exist.

## Related skills

- `trace-mcp-refactoring` — safe refactoring workflow (risk assessment → rename → impact check)
- `trace-mcp-codemod` — bulk mechanical changes via `apply_codemod`
- `trace-mcp-pre-commit` — security, quality-gate, and antipattern checks before commit
