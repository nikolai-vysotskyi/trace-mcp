---
name: project-guide
description: Orient in a trace-mcp-indexed project with the cheapest context path: project map, task context, outlines, and targeted symbol reads.
---

# Project guide

Use this at the start of a task in an unfamiliar or large repository. The goal
is to answer from trace-mcp's graph and decision memory instead of reading
files one by one.

1. **Map the project**: call `get_project_map` with `{ "summary_only": true }` for
   detected frameworks, languages, counts, and structure.
2. **Gather task context in one call**: call `get_task_context` with
   `{ "task": "<what you are about to do>", "focus": "broad", "include_tests": true }`.
   For a narrower keyword/topic lookup use `get_feature_context` with
   `{ "description": "<concept>" }`.
3. **Outline before reading bodies**: call `get_outline` with `{ "path": "<file>" }`,
   then `get_symbol` for the one symbol you need (by `symbol_id` or `fqn`), or
   `get_context_bundle` for several symbols at once.
4. **Relationship questions**: use `get_change_impact` (what breaks),
   `get_call_graph` / `find_usages` (who calls / where used), `get_tests_for`
   (tests covering a symbol or file), and `get_circular_imports` (cycles).
5. **Batch independent lookups** in one `batch` call; never read the same file
   twice. For env/config keys use `get_env_vars` (values are never exposed).
6. **After edits** call `register_edit` with `{ "file_path": "<path>" }`. Before
   adding a new symbol, call `check_duplication` if a sibling may already exist.

Keep native `Read`/`Grep`/`Glob`/Bash for non-code files (`.md`, `.json`, `.yaml`,
config), builds/tests/git, or the narrow line range you need immediately before
an `Edit`. For large payloads, use `detail_level: "minimal"` to pick candidates
and `output_format: "toon"` where the tool supports it for flat/tabular results.
