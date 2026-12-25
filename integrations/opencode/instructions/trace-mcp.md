# trace-mcp Routing (OpenCode)

Use `trace` tools, never native `read`/`grep`/`glob`/`list` or shell `cat`/`rg`/`find` on code.
Code Mode: `tools.trace.<tool>(...)` in `execute`; v1: flat `trace_*`.

**Code changes (one-shot):**
1. FIRST `get_task_context({"task":"<task>","mode":"pack","token_budget":8000})`.
2. Next response: COMPLETE patch in ONE `verify_patch({"pack_id":"<id>","patch":{...},"apply_on_pass":true})` with ALL new files from `pack.files`; build files in that call; no signature lookups.
3. `ok:false`: fix only reported failures, retry (max `pack.maxAttempts`, default 3). Fetch only if `truncated:true` or missing file.
4. `ok:true`+`applied:true` (`next:"done"`): STOP, 2-line summary. No tests, lint, shell, edits, or re-reads.

**Comprehension:** pack; answer from it; follow up only if a fact is missing.
**Greenfield:** ONE `verify_patch` with ALL new files (`index.html`/`style.css`/`app.js`); no placeholder patches.
**Fallback (no `verify_patch`):** `get_task_context` -> `get_outline` -> `get_symbol`/`search`; `batch`; no `register_edit`.

Be terse. Native only for non-code (`.md`,`.json`,`.yaml`,config) or targeted slices. Never read `.env` — use `get_env_vars`.
