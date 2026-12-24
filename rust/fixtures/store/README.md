# Store fixtures (WP-A)

Shared SQLite fixture databases copied from the v38 porting-spec artifacts
(`trace-mcp-18/fixtures/samples/`, generated from TS v3.48.1 / commit
`8cf15754`). Schema v38 is byte-compatible with the TypeScript store.

| File | Purpose |
|---|---|
| `index-v38-schema.db` | Fresh v38 index DB (51 tables incl. FTS shadow tables, 85 indexes, 7 triggers, seed catalogs and `schema_migrations` 2–38). Used to diff `sqlite_master` object definitions against a fresh Rust-created DB. |
| `index-v38-sample.db` | Same schema plus representative rows (routes, components, migrations, ORM models/associations, env vars, heritage, embeddings/edges/predictive/runtime samples). Used for repository read parity. |
| `expected_contract.json` | Expected repository reads and stats extracted from the fixture (TS-produced data), asserted by `trace-store/tests/wp_a_store.rs`. |

Store contract tests: `cargo test -p trace-store`.
