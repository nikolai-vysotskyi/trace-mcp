// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Schema bootstrap for trace-mcp schema v37.
//!
//! The DDL in `schema_ddl.rs` is copied verbatim from the TypeScript
//! `src/db/schema.ts` `DDL` template (669 lines, 41 tables, 2 FTS5 virtual
//! tables + triggers) so a database created by Rust has the same shape as one
//! created by TS. Seed rows (`node_types`, `edge_types`, progress rows and
//! `schema_meta.schema_version = 37`) mirror the TS `seedDatabase()`.

// Generated file kept separate so the huge raw string does not drown the logic.
#[path = "schema_ddl.rs"]
mod schema_ddl;

pub use schema_ddl::{
    SCHEMA_DDL, SCHEMA_VERSION, SEED_EDGE_TYPES, SEED_EXTRA_INDEXES, SEED_NODE_TYPES,
};

use rusqlite::{params, Connection};

use trace_core::{Result, TraceError};

/// Create the v37 schema and seed rows on a fresh connection. Idempotent.
pub fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA_DDL).map_err(TraceError::db)?;
    conn.execute_batch(SEED_EXTRA_INDEXES)
        .map_err(TraceError::db)?;

    {
        let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
        {
            let mut nt = tx
                .prepare("INSERT OR IGNORE INTO node_types (name) VALUES (?1)")
                .map_err(TraceError::db)?;
            for name in SEED_NODE_TYPES {
                nt.execute([name]).map_err(TraceError::db)?;
            }
            let mut et = tx
                .prepare(
                    "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
                     VALUES (?1, ?2, 1, ?3)",
                )
                .map_err(TraceError::db)?;
            for (name, category, description) in SEED_EDGE_TYPES {
                et.execute(params![name, category, description])
                    .map_err(TraceError::db)?;
            }
            tx.execute_batch(
                "INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('indexing');\
                 INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('summarization');\
                 INSERT OR IGNORE INTO indexing_progress (pipeline) VALUES ('embedding');",
            )
            .map_err(TraceError::db)?;
            tx.execute(
                "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', ?1)",
                params![SCHEMA_VERSION.to_string()],
            )
            .map_err(TraceError::db)?;
        }
        tx.commit().map_err(TraceError::db)?;
    }
    Ok(())
}

/// Ensure the database is at schema v37. Fresh/empty databases are created;
/// a database stamped with a different schema version is rejected so we never
/// silently corrupt a TS-owned index.
pub fn ensure_schema(conn: &Connection) -> Result<()> {
    let has_meta: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_meta'",
            [],
            |row| row.get(0),
        )
        .map_err(TraceError::db)?;

    if has_meta > 0 {
        let current: Option<String> = conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .ok();
        if let Some(version) = current {
            if version.trim() == SCHEMA_VERSION.to_string() {
                return Ok(());
            }
            return Err(TraceError::Unsupported(format!(
                "database schema version {version} does not match {} (migrate it with the TypeScript CLI first)",
                SCHEMA_VERSION
            )));
        }
    }

    init_schema(conn)
}

/// Query the schema version recorded in `schema_meta`.
pub fn schema_version(conn: &Connection) -> Result<i64> {
    let raw: String = conn
        .query_row(
            "SELECT value FROM schema_meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .map_err(TraceError::db)?;
    raw.trim()
        .parse::<i64>()
        .map_err(|e| TraceError::Db(format!("invalid schema_version {raw:?}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_core::SCHEMA_VERSION as CORE_SCHEMA_VERSION;

    #[test]
    fn schema_constants_match_core() {
        assert_eq!(SCHEMA_VERSION, CORE_SCHEMA_VERSION);
        assert_eq!(SCHEMA_VERSION, 37);
    }

    #[test]
    fn init_schema_is_idempotent_and_seeds_types() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        init_schema(&conn).unwrap();

        assert_eq!(schema_version(&conn).unwrap(), 37);
        let node_types: i64 = conn
            .query_row("SELECT COUNT(*) FROM node_types", [], |r| r.get(0))
            .unwrap();
        assert_eq!(node_types, SEED_NODE_TYPES.len() as i64);
        let edge_types: i64 = conn
            .query_row("SELECT COUNT(*) FROM edge_types", [], |r| r.get(0))
            .unwrap();
        assert_eq!(edge_types, SEED_EDGE_TYPES.len() as i64);
        let calls: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM edge_types WHERE name = 'calls'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(calls, 1);
    }

    #[test]
    fn rejects_unknown_schema_version() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        conn.execute(
            "UPDATE schema_meta SET value = '12' WHERE key = 'schema_version'",
            [],
        )
        .unwrap();
        let err = ensure_schema(&conn).unwrap_err();
        assert!(
            matches!(err, TraceError::Unsupported(_)),
            "unexpected: {err:?}"
        );
    }
}
