# trace-mcp Routing (OpenCode)

Use `trace` tools instead of native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find`.
Code Mode: `tools.trace.<tool>(...)` in `execute`; v1: flat `trace_*`.

**Code changes:**
1. FIRST `get_task_context({"task":"<task>","mode":"pack"})`. Do NOT call project_map/outline/search/read/grep/shell first.
2. Next response: COMPLETE patch in ONE `verify_patch({"pack_id":"<id>","patch":{...},"apply_on_pass":true})` call with ALL new files from `pack.files`. No incremental edits, shell tests/lint, or `register_edit`.
3. `ok:false`: fix only reported failures and retry (max `pack.maxAttempts`, default 3). Fetch file/symbol only if `truncated:true` or error says missing file. Brief summary.

**Comprehension:** pack mode, answer from it; `search`/`get_symbol` only if needed.
**Greenfield:** ONE `verify_patch` with ALL new files from `pack.files` (default `index.html`/`style.css`/`app.js`), `apply_on_pass:true`.
**Fallback (no `verify_patch`):** `get_task_context` -> `get_outline` -> `get_symbol`/`search`; `batch`; `register_edit` optional old flow.

Native OK for non-code (`.md`,`.json`,`.yaml`,config) or slices. Never read `.env` — use `get_env_vars`.
