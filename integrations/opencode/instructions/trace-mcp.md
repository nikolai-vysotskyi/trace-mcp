# trace-mcp Routing (OpenCode)

Use `trace` tools instead of native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find`.
Code Mode: `tools["trace"].<tool>(...)` in `execute`; v1: flat `trace_*`.

**Code changes:**
1. FIRST `get_task_context({"task":"<task>","mode":"pack"})`. Do NOT call project_map/outline/search/get_symbol/read/grep/shell first.
2. Next response: COMPLETE patch in ONE `verify_patch({"pack_id":"<packId>","patch":{"files":{...},"edits":[...]},"apply_on_pass":true})`. No incremental edits, shell tests/lint, or `register_edit`.
3. `ok:false`: fix only reported failures and retry (max `pack.maxAttempts`, default 3). Fetch file/symbol only if `truncated:true` or error says missing file. Finish with a brief summary.

**Comprehension:** pack mode, answer from it; `search`/`get_symbol` only if needed.
**Greenfield:** pack gives allowed files (`index.html`/`style.css`/`app.js`); write ALL in one `verify_patch`.
**Fallback (no `verify_patch`):** `get_task_context` -> `get_outline` -> `get_symbol`/`search`; `batch`; `register_edit` optional on old flow.

Native OK for non-code (`.md`,`.json`,`.yaml`,config) or targeted slices. Never read `.env` — use `get_env_vars`.
