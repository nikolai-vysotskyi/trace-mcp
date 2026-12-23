---
name: trace-guide
description: Use trace-mcp's read-only project guide to get index health, detected languages/frameworks, recent edits/decisions, and suggested next task/tests/files in one token-efficient call. Activate when starting work in a project, resuming after a pause, or when the user asks "where do I start?" or "what next?".
---

# trace-guide — focused project context and next steps

`trace guide` reads existing project state once and returns a token-efficient
guide: index health, detected languages/frameworks, recent edits and decisions,
index-backed next-task suggestions, and concrete next steps. It never runs
tests, builds, indexers, or models, and opens SQLite indexes read-only.

## Run it

```bash
trace guide                     # concise markdown (default)
trace guide --json              # pretty JSON
trace guide --compact           # minified JSON (implies --json; alias --compact-json)
trace guide --root <path>       # explicit project root
trace guide --db <path>         # explicit index database
# TypeScript/npm fallback:
trace-mcp guide --compact
```

## Read the answer in this order

1. **`health.status`** — `ready`, `indexing`, `error`, `empty`, or `missing`.
   If it is not `ready`, follow `next` first (usually index or wait, then re-run).
2. **`languages` / `frameworks`** — what the index and root manifests detected.
   `inferred: true` means manifest-only (no index yet).
3. **`recent.edits` / `recent.decisions`** — the latest indexed mtimes and active
   decision-memory entries, capped to five each.
4. **`suggest.task` / `suggest.files` / `suggest.tests`** — the suggested next
   task, files to inspect, and existing tests from `test_covers` edges or
   filename matches. These are read-only heuristics, not a guarantee.
5. **`next` / `receipts`** — concise next steps plus evidence of what was read:
   `indexDb`, `decisionsDb`, `manifests`, `readOnly: true`, `testsRun: false`,
   `modelsRun: false`.

## Boundaries

- Do not describe guide suggestions as test results: nothing was executed.
- Use `get_outline` / `trace outline` on `suggest.task.files[0]` before editing.
- If the index is missing/empty, suggest `trace index <root>` or `trace add <root>`
  and re-run `trace guide`; do not present suggestions as complete.
- Prefer `--compact` when feeding the guide back into context; default markdown
  is already small (~270-300 estimated tokens for the test fixture).
