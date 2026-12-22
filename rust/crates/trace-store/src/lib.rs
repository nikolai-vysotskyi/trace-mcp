// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLite persistence for trace-mcp: schema v37 bootstrap, FTS5 symbol search,
//! files/symbols/edges repositories.

mod schema;
pub mod store;

pub use schema::{init_schema, schema_version, SCHEMA_VERSION, SEED_EDGE_TYPES, SEED_NODE_TYPES};
pub use store::{PersistedFile, SearchFilter, SearchOutcome, Store, StoreStats};
