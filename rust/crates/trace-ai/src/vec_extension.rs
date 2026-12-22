// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Optional sqlite-vec (vec0) accelerator compatibility layer.
//!
//! Mirrors `src/ai/vec-extension.ts`. `vec_symbol_embeddings` is a derived
//! accelerator over the canonical `symbol_embeddings` BLOB table, never a
//! replacement. Every method here swallows vec0 errors: the BLOB table stays
//! canonical and search falls back to brute-force cosine.
//!
//! Detection works without loading anything: if the SQLite connection already
//! provides `vec_version()`, the accelerator is used. With the `sqlite-vec`
//! Cargo feature enabled, [`Vec0Index::try_create`] also attempts to load a
//! shared library named by `TRACE_MCP_SQLITE_VEC_PATH` (entry point
//! `sqlite3_vec_init`). The default build never loads native code.

use std::cell::Cell;

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use crate::error::AiResult;
use crate::vector_store::VectorHit;

/// Name of the vec0 accelerator table over `symbol_embeddings`.
pub const VEC_TABLE_NAME: &str = "vec_symbol_embeddings";

/// Validate a SQLite identifier before interpolating it into DDL/DML (SQLite
/// cannot bind table/column names as parameters). Matches the TypeScript
/// `SAFE_SQLITE_IDENTIFIER_RE = /^[a-zA-Z_][a-zA-Z0-9_]*$/` allow-list.
pub fn is_safe_sqlite_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn assert_safe_sqlite_identifier(name: &str) {
    assert!(
        is_safe_sqlite_identifier(name),
        "Vec0Index: unsafe table identifier: {name:?}"
    );
}

/// Optional vec0 accelerator over `symbol_embeddings`.
pub struct Vec0Index<'a> {
    conn: &'a Connection,
    table: &'static str,
    dim: Cell<Option<usize>>,
    ready: Cell<bool>,
}

impl<'a> Vec0Index<'a> {
    /// Use vec0 when the connection already has it (or load it via
    /// `TRACE_MCP_SQLITE_VEC_PATH` with the `sqlite-vec` feature). Returns
    /// `None` when unavailable — callers keep the brute-force path.
    pub fn try_create(conn: &'a Connection) -> Option<Self> {
        if vec_version(conn).is_ok() {
            return Some(Self::new(conn));
        }
        #[cfg(feature = "sqlite-vec")]
        {
            if let Ok(path) = std::env::var("TRACE_MCP_SQLITE_VEC_PATH") {
                if !path.trim().is_empty()
                    && load_sqlite_vec(conn, std::path::Path::new(path.trim())).is_ok()
                    && vec_version(conn).is_ok()
                {
                    return Some(Self::new(conn));
                }
            }
        }
        None
    }

    fn new(conn: &'a Connection) -> Self {
        // Defense-in-depth mirroring the TS constructor assertion.
        assert_safe_sqlite_identifier(VEC_TABLE_NAME);
        Self {
            conn,
            table: VEC_TABLE_NAME,
            dim: Cell::new(None),
            ready: Cell::new(false),
        }
    }

    /// Name of the accelerator table.
    pub fn table_name(&self) -> &'static str {
        self.table
    }

    /// Create the vec0 virtual table for a dimensionality (idempotent per dim).
    fn ensure(&self, dim: usize) -> bool {
        if self.ready.get() {
            return self.dim.get() == Some(dim);
        }
        let table = self.table;
        assert_safe_sqlite_identifier(table);
        let sql = format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {table} USING vec0(\
             symbol_id integer primary key, embedding float[{dim}] distance_metric=cosine)"
        );
        match self.conn.execute_batch(&sql) {
            Ok(()) => {
                self.dim.set(Some(dim));
                self.ready.set(true);
                true
            }
            Err(_) => false,
        }
    }

    /// Upsert one vector. vec0 rejects `INSERT OR REPLACE`, so emulate upsert
    /// with delete-then-insert (same as TS). Never throws.
    pub fn insert(&self, id: i64, vector_buf: &[u8], dim: usize) {
        if !self.ensure(dim) {
            return;
        }
        let table = self.table;
        let sql_del = format!("DELETE FROM {table} WHERE symbol_id = ?1");
        let sql_ins = format!("INSERT INTO {table}(symbol_id, embedding) VALUES (?1, vec_f32(?2))");
        let result = (|| -> rusqlite::Result<()> {
            self.conn.execute(&sql_del, [id])?;
            self.conn.execute(&sql_ins, params![id, vector_buf])?;
            Ok(())
        })();
        let _ = result;
    }

    /// Delete one accelerator row. No-op before the table exists.
    pub fn delete(&self, id: i64) {
        if !self.ready.get() {
            return;
        }
        let sql = format!("DELETE FROM {} WHERE symbol_id = ?1", self.table);
        let _ = self.conn.execute(&sql, [id]);
    }

    /// Delete many accelerator rows in bounded `IN (...)` chunks (900 ids).
    pub fn delete_many(&self, ids: &[i64]) {
        if ids.is_empty() || !self.table_exists() {
            return;
        }
        let table = self.table;
        for chunk in ids.chunks(900) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("DELETE FROM {table} WHERE symbol_id IN ({placeholders})");
            let _ = self.conn.execute(&sql, params_from_iter(chunk.iter()));
        }
    }

    /// True when the vec0 table exists in this database.
    fn table_exists(&self) -> bool {
        self.conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
                [self.table],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    /// Accelerator rows whose symbol no longer exists.
    pub fn count_orphans(&self) -> i64 {
        if !self.table_exists() {
            return 0;
        }
        let sql = format!(
            "SELECT COUNT(*) AS c FROM {} WHERE symbol_id NOT IN (SELECT id FROM symbols)",
            self.table
        );
        self.conn
            .query_row(&sql, [], |row| row.get::<_, i64>(0))
            .unwrap_or(0)
    }

    /// Cheap existence probe for the sync fast path.
    pub fn has_orphans(&self) -> bool {
        if !self.table_exists() {
            return false;
        }
        let sql = format!(
            "SELECT 1 AS one FROM {} WHERE symbol_id NOT IN (SELECT id FROM symbols) LIMIT 1",
            self.table
        );
        self.conn
            .query_row(&sql, [], |_| Ok(()))
            .optional()
            .ok()
            .flatten()
            .is_some()
    }

    /// Canonical BLOB rows with no accelerator row, or `-1` when unknown.
    pub fn count_missing(&self) -> i64 {
        if !self.table_exists() {
            return -1;
        }
        let sql = format!(
            "SELECT COUNT(*) AS c FROM symbol_embeddings \
             WHERE symbol_id NOT IN (SELECT symbol_id FROM {})",
            self.table
        );
        self.conn
            .query_row(&sql, [], |row| row.get::<_, i64>(0))
            .unwrap_or(-1)
    }

    /// Delete every accelerator row whose symbol no longer exists.
    pub fn prune_orphans(&self) -> usize {
        if !self.table_exists() {
            return 0;
        }
        let sql = format!(
            "DELETE FROM {} WHERE symbol_id NOT IN (SELECT id FROM symbols)",
            self.table
        );
        self.conn.execute(&sql, []).unwrap_or(0)
    }

    /// Drop the accelerator table entirely (recreated lazily on next insert).
    pub fn clear(&self) {
        // Defensive re-validation immediately before the DDL statement.
        assert_safe_sqlite_identifier(self.table);
        let sql = format!("DROP TABLE IF EXISTS {}", self.table);
        let _ = self.conn.execute_batch(&sql);
        self.ready.set(false);
        self.dim.set(None);
    }

    /// Row count of the accelerator table (`0` when absent/unreadable).
    pub fn count(&self) -> i64 {
        if !self.ready.get() {
            return 0;
        }
        let sql = format!("SELECT COUNT(*) AS c FROM {}", self.table);
        self.conn
            .query_row(&sql, [], |row| row.get::<_, i64>(0))
            .unwrap_or(0)
    }

    /// KNN search; `None` means "not usable — fall back to brute force".
    /// An empty `Some(vec)` is a real "no matches".
    pub fn search(&self, query_buf: &[u8], limit: usize, dim: usize) -> Option<Vec<VectorHit>> {
        if !self.ensure(dim) {
            return None;
        }
        let sql = format!(
            "SELECT symbol_id AS id, distance FROM {} \
             WHERE embedding MATCH vec_f32(?1) ORDER BY distance LIMIT ?2",
            self.table
        );
        let mut stmt = self.conn.prepare(&sql).ok()?;
        let rows = stmt
            .query_map(params![query_buf, limit as i64], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
            })
            .ok()?;
        let mut hits = Vec::new();
        for row in rows {
            let (id, distance) = row.ok()?;
            // Column is `distance_metric=cosine`, so distance = 1 - cosine;
            // invert back to a similarity score (higher = better).
            hits.push(VectorHit {
                id,
                score: 1.0 - distance,
            });
        }
        Some(hits)
    }

    /// Backfill materialized chunks into the accelerator (delete-then-insert).
    pub fn backfill(&self, rows: &[(i64, Vec<u8>)], dim: usize) {
        if !self.ensure(dim) {
            return;
        }
        let table = self.table;
        let sql_del = format!("DELETE FROM {table} WHERE symbol_id = ?1");
        let sql_ins = format!("INSERT INTO {table}(symbol_id, embedding) VALUES (?1, vec_f32(?2))");
        let result = (|| -> rusqlite::Result<()> {
            let tx = self.conn.unchecked_transaction()?;
            {
                let mut del = tx.prepare_cached(&sql_del)?;
                let mut ins = tx.prepare_cached(&sql_ins)?;
                for (id, embedding) in rows {
                    del.execute([id])?;
                    ins.execute(params![id, embedding])?;
                }
            }
            tx.commit()
        })();
        let _ = result;
    }

    /// Exclusive row-count baseline for callers/tests (`Some` only when vec0 is
    /// actually loaded on the connection).
    pub fn is_ready(&self) -> bool {
        self.ready.get()
    }
}

fn vec_version(conn: &Connection) -> AiResult<String> {
    Ok(conn.query_row("SELECT vec_version()", [], |row| row.get(0))?)
}

#[cfg(feature = "sqlite-vec")]
fn load_sqlite_vec(conn: &Connection, path: &std::path::Path) -> rusqlite::Result<()> {
    // Safety: loading a shared library executes native code. This path is only
    // reachable when the operator explicitly enables the `sqlite-vec` feature
    // and points TRACE_MCP_SQLITE_VEC_PATH at a trusted sqlite-vec library.
    unsafe {
        conn.load_extension_enable()?;
        let result = conn.load_extension(path, Some("sqlite3_vec_init"));
        let _ = conn.load_extension_disable();
        result
    }
}
