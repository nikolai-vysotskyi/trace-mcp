# trace-mcp Rust workspace

Foundational Cargo workspace for the trace-mcp Rust rewrite. It sits beside the
TypeScript implementation (`src/`, left untouched as the reference/fallback)
and ships the architecture, crate ownership boundaries, contract snapshots and
one working vertical slice so parallel work packages can be ported on top.

Full design, compatibility matrix, work packages and porting order:
[`docs/rust-rewrite.md`](../docs/rust-rewrite.md).

## Layout

```
rust/
  Cargo.toml                  # workspace (version synced by release-please, resolver 2)
  Cargo.lock                  # committed for reproducible builds
  crates/
    trace-core/               # types, symbol ids, config/data-dir rules, errors
    trace-store/              # SQLite (rusqlite bundled): schema v37, WAL, FTS5
    trace-parse/              # tree-sitter plugins: TS/TSX/JS/JSX + PHP
    trace-index/              # walk → parse → persist → edge resolution
    trace-mcp/                # MCP stdio JSON-RPC server + get_outline/get_symbol/search
    trace-cli/                # bin `trace`: --version, index, serve --stdio, helpers
    trace-testkit/            # fixture/temp-dir/contract-snapshot helpers (dev only)
  fixtures/
    sample-repo/              # canonical mixed TS/JS/TSX/PHP fixture repo
    contracts/                # recorded MCP JSON snapshots (tools/list, initialize, ...)
  scripts/
    gen-schema-ddl.py         # regenerate schema_ddl.rs from src/db/schema.ts
```

## Build & test

Requires a Rust toolchain (`cargo`/`rustc`; tested with 1.100.1). If cargo is
not on PATH in this environment: `export PATH="$HOME/.cargo/bin:$PATH"`.

```bash
cd rust
cargo build --workspace
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Faster targeted loops:

```bash
cargo test -p trace-parse                         # parser unit tests
cargo test -p trace-store --test store_contract   # schema/FTS/edges contract
cargo test -p trace-index --test index_fixture    # fixture indexing/incremental
cargo test -p trace-mcp --test handler_contract   # MCP tool + JSON-RPC contracts
cargo test -p trace-cli --test mcp_stdio          # end-to-end binary over stdio
```

Refresh recorded contract snapshots after an intentional contract change:

```bash
UPDATE_CONTRACTS=1 cargo test -p trace-mcp --test handler_contract
```

## Benchmarks

Criterion benchmarks cover the Rust hot paths: `trace-parse`
(`parse_file_with_meta` and direct plugin parsing), `trace-store`
(`persist_extracted_file_with_source` single/batch, FTS `search_fts`,
`search_like`, `rebuild_fts`, `insert_edges`, `Store::open`), `trace-index`
(`resolve_edges`, `load_project_resolvers`) and `trace-mcp` (`Server::handle_line`,
`tools/list`, `get_outline`, `get_symbol`). Fixtures and temporary databases are
prepared outside the timed region and are deterministic.

```bash
cd rust
cargo bench --workspace --no-run   # compile benches without running them (CI-safe)
cargo bench -p trace-parse         # run one crate's benches
cargo bench -p trace-store
cargo bench -p trace-index
cargo bench -p trace-mcp
cargo bench --workspace            # full local run (slow)
```

The conformance performance gate must measure an optimized binary. `perf`
resolves `target/release/trace` (and builds it with
`cargo build --release -p trace-cli` when missing) rather than the debug
binary; `--rust-bin` / `$TRACE_BIN` still override the path explicitly:

```bash
cd rust
cargo build --release -p trace-cli
cargo run -p trace-conformance -- perf \
  --rust-bin target/release/trace --require-ts \
  --report target/conformance/perf-report.json
```

`--require-ts` enforces the Rust-vs-TypeScript ratio gates; without the TS CLI,
absolute budgets are still checked and ratio checks are reported as skipped.

## Quickstart (vertical slice)

```bash
# Index the fixture repo into a SQLite DB (v37 schema, WAL, FTS5)
cargo run -p trace-cli -- index fixtures/sample-repo --db /tmp/trace-sample.db --json

# Inspect the index via the debug helpers
cargo run -p trace-cli -- outline src/auth.ts --root fixtures/sample-repo --db /tmp/trace-sample.db
cargo run -p trace-cli -- search login --root fixtures/sample-repo --db /tmp/trace-sample.db
cargo run -p trace-cli -- symbol 'src/auth.ts::AuthService::login#method' \
  --root fixtures/sample-repo --db /tmp/trace-sample.db

# Serve MCP over stdio (newline-delimited JSON-RPC 2.0)
cargo run -p trace-cli -- serve --stdio --root fixtures/sample-repo --db /tmp/trace-sample.db

# Version (matches the TS CLI: prints the bare semver)
cargo run -p trace-cli -- --version
```

Example MCP client config:

```json
{
  "mcpServers": {
    "trace": {
      "command": "/abs/path/to/rust/target/release/trace",
      "args": ["serve", "--stdio", "--root", "/abs/project", "--db", "/abs/trace-index.db"]
    }
  }
}
```

Without `--db`, `trace serve` / `trace index` resolve the DB the same way the
TS CLI does: `$TRACE_MCP_DB_PATH` → `<data_dir>/index/<projectName>-<projectHash>.db`
where `<data_dir>` is `$TRACE_MCP_DATA_DIR` → `$TRACE_MCP_HOME` → `~/.trace`.
Project root: `--root` → `$TRACE_PROJECT_ROOT` → current directory.

## What works today

- **Store**: full schema v37 DDL copied verbatim from `src/db/schema.ts`
  (41 tables, `symbols_fts` + `symbols_name_tri` FTS5 tables and triggers),
  seeded node/edge types, WAL, foreign keys, `schema_meta.schema_version=37`.
- **Parse**: TypeScript, TSX, JavaScript, JSX (tree-sitter-typescript /
  tree-sitter-javascript) and PHP (tree-sitter-php): symbols, kinds, FQNs,
  parent links, signatures, decorators/attributes, call sites, imports.
- **Index**: deterministic walker (ignores `.git`, `node_modules`, `target`,
  hidden dirs, ...; `.gitignore`/`.traceignore` not parsed yet), content-hash
  incremental skip, deleted-file pruning (skipped when the walk is incomplete)
  with FK-safe entity/route/ORM cleanup for TS-populated DBs,
  pending-resolution recovery marker, strict UTF-8 rejection, per-file
  transaction, `calls` edges (same-file `ast_resolved`, unique cross-file
  `ast_inferred`) and relative `imports` edges (`ast_resolved`).
- **MCP**: `initialize` (protocol negotiation), `tools/list`, `tools/call`
  for `get_outline`, `get_symbol`, `search` (FTS5 bm25 + LIKE fallback),
  `ping`, `resources/list` / `prompts/list` stubs, notifications ignored,
  standard JSON-RPC errors.
- **CLI**: `--version`/`-v`, `index`, `serve --stdio`, plus `outline`,
  `search`, `symbol` debug helpers.

Known gaps and deliberate `Unsupported` errors (rather than silent no-ops) are
listed in [`docs/rust-rewrite.md`](../docs/rust-rewrite.md#known-gaps-in-the-slice).

## Adding things (for parallel work packages)

- **New language plugin**: add `crates/trace-parse/src/<lang>.rs`
  implementing `LanguagePlugin`, register it in `ParserRegistry::new()`, add
  its `Language` variants in `trace-core/src/language.rs`, add tests and a
  per-WP fixture under `rust/fixtures/<wp-name>/`.
- **New MCP tool**: implement `trace_mcp::Tool` in a new file under
  `crates/trace-mcp/src/tools/` (or alongside `tools.rs`), register it in
  `ToolRegistry::with_builtin()`, add a payload snapshot in
  `fixtures/contracts/` via `assert_contract_matches`.
- **New JSON-RPC method**: extend `Server::handle_message`.
- **New schema version**: bump `src/db/schema.ts`, run
  `python3 rust/scripts/gen-schema-ddl.py`, update `SCHEMA_VERSION` in
  `trace-core/src/types.rs`, re-run `cargo test -p trace-store`.
- Avoid editing `fixtures/sample-repo/` from a work package: add your own
  fixture directory instead so contract snapshots stay stable for other WPs.
