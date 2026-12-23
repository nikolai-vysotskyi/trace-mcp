---
noindex: true
---

# Project guide (`trace guide`)

A lightweight, read-only project guide inspired by Zodchi's `project guide`
(profiles + receipts): one call reads existing project state and returns a
focused, token-efficient summary with suggested next steps. It does not run
tests, builds, indexers, or models.

Implementation:

- Rust: `rust/crates/trace-cli/src/commands/guide.rs` (registered in
  `commands/mod.rs` and `main.rs`)
- TypeScript fallback: `src/cli/guide.ts` (registered inline in `src/cli.ts`)
- Agent skill: `skills/trace-guide/SKILL.md`

## Command surface

```bash
trace guide                  # concise markdown (default)
trace guide --json           # pretty JSON
trace guide --compact        # minified JSON (implies --json)
trace guide --compact-json   # alias for --compact
trace guide --root <path>    # explicit project root
trace guide --db <path>      # explicit index DB
# TS/npm fallback:
trace-mcp guide --compact
```

Root resolution: `--root` → `$TRACE_PROJECT_ROOT` → project-root marker walk-up
from cwd → cwd. Database resolution: `--db` → `$TRACE_MCP_DB_PATH` → registry
entry for the root → default per-project DB path.

The TS command is registered inline in `src/cli.ts`, which skips the lazy
command catalog for `guide` so it does not pay the unknown-command fallback.
Heavy imports (`better-sqlite3`, global/registry/project-root modules) are
loaded only inside the action.

## Read-only contract and receipts

- Index DB and decision memory are opened with `readonly` flags; manifests are
  read as text. No write statements are issued.
- `receipts` records what was actually read:
  `indexDb`, `decisionsDb`, `manifests`, `readOnly: true`, `testsRun: false`,
  `modelsRun: false`.
- `limits` states that recent edits come from indexed `mtime_ms`, not a live
  `git status`.

## Payload (JSON)

Top-level keys (both implementations):

| Key | Contents |
|---|---|
| `schemaVersion` | `1` (payload schema, independent of DB schema) |
| `generatedAt` | ISO timestamp |
| `project` | `{ name, root, dbPath, indexed }` |
| `health` | `{ status, files, symbols, edges, routes, components, testFiles, lastIndexedAt, schemaVersion?, progress }` |
| `languages` | `[{ name, files, inferred? }]` from index language counts, or manifest inference with `files: 0, inferred: true` when there is no index |
| `frameworks` | `[{ name, via }]` deduped, sorted, capped at 16 |
| `recent.edits` | Up to 5 `{ path, language?, mtime }` ordered by indexed `mtime_ms` |
| `recent.decisions` | Up to 5 active `{ title, type?, createdAt, file?, symbol? }` for this project root |
| `suggest.task` | `{ title, why, files, tests }` or `null` |
| `suggest.files` | Up to 3 `{ path, why, symbols, tests }` candidates |
| `suggest.tests` | Up to 5 `{ path, why }` related tests |
| `next` | Short ordered action strings |
| `limits` | Scope/read-only notices |
| `receipts` | Evidence of data sources and guarantees |

`health.status` is one of `ready`, `indexing`, `error`, `empty`, `missing`.
Missing or corrupt index DBs do not fail the command; the guide reports the
status and actionable `next` steps.

## Detection and suggestions (deterministic, index-backed)

- **Languages**: `files.language` counts (top 12). Without an index, root
  manifests infer languages (e.g. `package.json` + `tsconfig.json` →
  `typescript`, `Cargo.toml` → `rust`).
- **Frameworks**: index rows from `components.framework` and `orm_models.orm`
  plus root manifests:
  - `package.json` dependencies/devDependencies (`vue`, `react`, `next`, `nuxt`,
    `express`, `@nestjs/core`, `vitest`, `jest`, `prisma`, ...)
  - `composer.json` require/require-dev (`laravel/framework`, `livewire/livewire`, ...)
  - `pyproject.toml` / `requirements.txt` (django, flask, fastapi, pytest, ...)
  - `Cargo.toml` dep keys (axum, actix-web, rocket, tauri, ...)
  - `go.mod` module paths (gin, echo, fiber, gorm, ...)
  - `Gemfile` quoted gems (rails, sinatra, rspec, ...)
- **Recent edits**: top `files` rows by indexed `mtime_ms` (fallback to
  `indexed_at`), up to 5.
- **Recent decisions**: active rows in `decisions` for the exact project root
  (`valid_until` null/empty/future), newest first, up to 5.
- **Candidates**: non-test indexed source files with symbol counts, ordered by
  `mtime_ms DESC, indexed_at DESC, path ASC`; excludes `node_modules`, `target`,
  `vendor`, `dist`, `build`, `.git`, `out`, `coverage`.
- **Related tests**:
  1. `test_covers` graph edges from test files to the candidate file or its
     symbols (reason `test_covers edge covers <file>`)
  2. filename heuristic on indexed test files (reason `filename matches <file>`),
     supporting `.test.*`, `.spec.*`, `__tests__/`, `tests/`, `test_*`, `*_test`
  3. test files are never chosen as the suggested source task
- **Suggested task** uses the top candidate:
  - with related tests: “Review recent changes in `<file>` and update its tests”
  - without: “Add tests for `<file>`”
  - exit criteria are never claimed as executed; `next` points at
    `trace outline <file>` / `get_outline` and the user's test command.

## Token efficiency (measured)

Measured on the unit-test fixture (3 source/test files, 3 symbols, 1 test file,
4 frameworks, 1 decision; ~100-byte temp root path); token estimate is
`ceil(bytes / 4)`, the repo's standard proxy.

| Implementation | Output | Bytes | Est. tokens |
|---|---|---:|---:|
| Rust | `--compact` | 2,458 | 615 |
| Rust | markdown (default) | 1,172 | 293 |
| Rust | `--json` (pretty) | 3,269 | — |
| TS | `--compact` | 2,258 | 565 |
| TS | markdown (default) | 1,087 | 272 |
| TS | `--json` (pretty) | ~3,059 | — |

The suite enforces upper bounds on the fixture (`compact ≤ 800` estimated
tokens, markdown ≤ 400). Real projects grow with recent items only (caps: 5
edits, 5 decisions, 3 files, 5 tests) and path lengths; arrays are bounded and
`--compact` omits all pretty-print whitespace.

## Examples

Default markdown from the fixture:

```text
# Project guide — repo
Root: /path/to/repo
Index: ready · 3 files · 3 symbols · 2 edges · 1 test files
Last indexed: 2026-12-20T00:00:00.000Z
Languages: typescript 3
Frameworks: Express (package.json), Mongoose (index.orm_models), Vitest (package.json), Vue (index.components)
Recent edits:
- src/guide.ts (typescript, 2026-12-22T12:00:00.000Z)
- src/guide.test.ts (typescript, 2026-12-22T08:00:00.000Z)
Recent decisions:
- Guide decisions are read-only (architecture_decision, 2026-12-23T07:03:01.090Z, src/guide.ts)
Suggested task: Review recent changes in src/guide.ts and update its tests
  why: Most recently edited source file (1 symbol); 1 covering test found in index.
  files: src/guide.ts
  tests: src/guide.test.ts
Next steps:
- Inspect `src/guide.ts` with `trace outline src/guide.ts` (or MCP `get_outline`) before editing.
- Verify or update its tests: src/guide.test.ts, then run your project's test command.
Read-only guide — no tests or models were run.
```

Compact JSON (abridged; full payload is single-line):

```json
{"schemaVersion":1,"generatedAt":"2026-12-23T00:00:00.000Z","project":{"name":"repo","root":"/path/to/repo","dbPath":"/path/to/index.db","indexed":true},"health":{"status":"ready","files":3,"symbols":3,"edges":2,"routes":0,"components":1,"testFiles":1,"lastIndexedAt":"2026-12-20T00:00:00.000Z","progress":null,"schemaVersion":37},"languages":[{"name":"typescript","files":3}],"frameworks":[{"name":"Express","via":"package.json"},{"name":"Mongoose","via":"index.orm_models"},{"name":"Vitest","via":"package.json"},{"name":"Vue","via":"index.components"}],"recent":{"edits":[{"path":"src/guide.ts","mtime":"2026-12-22T12:00:00.000Z","language":"typescript"}],"decisions":[{"title":"Guide decisions are read-only","createdAt":"2026-12-23T07:03:01.090Z","type":"architecture_decision","file":"src/guide.ts","symbol":"function:src/guide.ts:hello"}]},"suggest":{"task":{"title":"Review recent changes in src/guide.ts and update its tests","why":"Most recently edited source file (1 symbol); 1 covering test found in index.","files":["src/guide.ts"],"tests":["src/guide.test.ts"]},"files":[{"path":"src/guide.ts","why":"recent edit","symbols":1,"tests":1}],"tests":[{"path":"src/guide.test.ts","why":"test_covers edge covers src/guide.ts"}]},"next":["Inspect `src/guide.ts` with `trace outline src/guide.ts` (or MCP `get_outline`) before editing."],"limits":["Read-only: reads the index DB, project manifests, and decision memory; runs no tests or models."],"receipts":{"indexDb":"/path/to/index.db","decisionsDb":"/path/to/decisions.db","manifests":["package.json"],"readOnly":true,"testsRun":false,"modelsRun":false}}
```

## Validation

Targeted checks run for this change:

```bash
cargo test -p trace-cli --bin trace guide -- --nocapture
cargo test -p trace-cli --bin trace
cargo test -p trace-cli --test cli_contract
pnpm exec vitest run src/cli/__tests__/guide.test.ts \
  src/cli/__tests__/lazy-commands.test.ts tests/cli/status.test.ts
pnpm exec tsc --noEmit
pnpm exec biome check src/cli/guide.ts src/cli/__tests__/guide.test.ts src/cli.ts
```

Rust tests cover payload fields, missing-index behavior, markdown, compact JSON,
token bounds, and test-path helpers. TS tests cover the same against a real
v37 SQLite index, a DecisionStore fixture, and `--root/--db/--compact/--compact-json`
flag dispatch.

## Risks and limitations

- **Suggestions are heuristics**, not verified work: `test_covers` edges require
  an index built with test resolution; filename matching can over-match files
  with the same stem in different directories.
- **Recent edits reflect the index snapshot** (indexed `mtime_ms`), so a file
  edited since the last index may not appear until reindexed.
- **Decision matching is exact-root** (`project_root = root`); decisions
  recorded against a linked worktree path will not appear for the main checkout
  (and vice versa).
- **Read-only WAL access**: decision/index DBs are opened read-only; if a writer
  holds an exclusive lock or a DB is corrupt, the guide degrades to empty
  sections/`error` status rather than mutating or retrying. `health.status:
  "error"` points to the index error next step.
- **Framework detection is manifest-substring based** for Python/Go/Gem/Cargo
  (no full TOML/Gemfile parser), so unusual formatting can be missed.
- **TS command registration is intentionally outside `lazy-commands.ts`** due
  to file ownership; `src/cli.ts` special-cases `guide` to skip the lazy
  catalog load. A future cleanup can move it into the lazy table.
