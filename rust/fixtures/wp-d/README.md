# WP-D — retrieval/search parity fixture

`search-repo/` is the mixed TypeScript + PHP fixture used by
`trace-store/tests/search_contract.rs` and `trace-mcp/tests/search_contract.rs`.
It exercises:

- FTS5 BM25 ranking over `symbols_fts` (name / FQN / signature / summary),
- the five search modes (`single`, `tiered`, `drill`, `flat`, `get`),
- trigram fuzzy search and `_near_misses` (query `AuthServce` → `AuthService`),
- metadata filters `implements`, `extends`, `decorator` (heritage values are
  seeded by the test because the current parser slice emits decorators but not
  `metadata.implements`/`metadata.extends` yet),
- signal fusion (`fusion: true`) with the no-AI similarity-channel honesty
  payload, plus lexical/structural/identity channels,
- all six named retrievers (`lexical`, `semantic`, `hybrid`, `summary`,
  `feeling_lucky`, `graph_completion`) in the no-AI configuration,
- text fallback (`API_FALLBACK_MARKER`), negative evidence, and zero-index
  fallback (against an empty DB),
- output contract details: `_freshness`, `_meta` freshness/confidence,
  `repo_freshness` when git metadata exists, `_hints`, null-field elision, and
  prompt-injection sanitization mirroring `src/utils/mcp-sanitize.ts`.

Snapshots live in `rust/fixtures/contracts/search_wp_d_*.json`. The scaffold
search snapshots (`search_login.json`) and the search entry in `tools_list.json`
were refreshed because the slice previously documented unimplemented params as
`unsupported` and returned the simplified `search_mode: "single"` shape.

## Explicit parity notes / deferrals

- **Zero-index fallback** uses an in-process tree walk (no `ripgrep` binary
  dependency). Matches carry 0-based columns like the TS `rg` path; directory
  and size caps follow the TS manual walker.
- **Recency** parses SQLite `indexed_at` (`YYYY-MM-DD HH:MM:SS`) as UTC so
  snapshots are deterministic across timezones. TS's `new Date(indexed_at)`
  treats the string as local time; in UTC CI the values are identical.
- **No AI provider** is configured in the Rust runtime, so semantic channels
  degrade exactly as TS does without `vectorStore`/`embeddingService`:
  `semantic="on"`/`"auto"`/`"off"` are lexical FTS, `semantic="only"` yields an
  empty candidate set (the handler then runs the text-fallback/evidence path),
  and fusion reports `semantic_channel: "skipped"` with its reason.
- **Subproject fan-out** (`ctx.topoStore` layer) is deferred to the project
  registry work stream; Rust has no project topology store yet.
- **TOON encoding**, search-cache LRU, ranking-ledger events, and session budget
  warnings are server/session-level concerns not yet present in the Rust
  runtime; `output_format: "toon"` answers JSON without hints (mirroring TS's
  encoder-failure fallback).
- **Tuning weights** (`<data_dir>/tuning.jsonc`, version 1) are read when
  `fusion: true`; absent the file the signal-fusion defaults apply.
