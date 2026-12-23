// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Targeted repair operations mirroring TS `src/db/repair.ts`.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::schema;
use crate::store::Store;
use crate::util::table_exists;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepairMode {
    DropOrphans,
    DropVec,
    RebuildFts,
}

impl RepairMode {
    pub fn as_str(self) -> &'static str {
        match self {
            RepairMode::DropOrphans => "drop-orphans",
            RepairMode::DropVec => "drop-vec",
            RepairMode::RebuildFts => "rebuild-fts",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "drop-orphans" => Some(RepairMode::DropOrphans),
            "drop-vec" => Some(RepairMode::DropVec),
            "rebuild-fts" => Some(RepairMode::RebuildFts),
            _ => None,
        }
    }
}

impl std::fmt::Display for RepairMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for RepairMode {
    type Err = TraceError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        RepairMode::parse(s)
            .ok_or_else(|| TraceError::InvalidInput(format!("unknown repair mode: {s}")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairResult {
    pub mode: RepairMode,
    pub ok: bool,
    pub detail: String,
    pub affected: i64,
}

/// Apply a repair mode. Each mode is wrapped in a transaction so a partial
/// failure leaves the DB unchanged.
pub fn repair_index(conn: &Connection, mode: RepairMode) -> Result<RepairResult> {
    match mode {
        RepairMode::DropOrphans => drop_orphans(conn),
        RepairMode::DropVec => drop_vec(conn),
        RepairMode::RebuildFts => rebuild_fts(conn),
    }
}

fn run_in_tx<T>(conn: &Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    crate::util::run_write_tx(conn, f)
}

fn drop_orphans(conn: &Connection) -> Result<RepairResult> {
    if !table_exists(conn, "symbol_embeddings")? {
        return Ok(RepairResult {
            mode: RepairMode::DropOrphans,
            ok: true,
            detail: "No symbol_embeddings table — nothing to drop".to_string(),
            affected: 0,
        });
    }
    let (affected, vec_pruned) = run_in_tx(conn, |conn| {
        let affected = conn
            .execute(
                "DELETE FROM symbol_embeddings WHERE symbol_id NOT IN (SELECT id FROM symbols)",
                [],
            )
            .map_err(TraceError::db)? as i64;
        let mut vec_pruned = 0i64;
        if table_exists(conn, "vec_symbol_embeddings")? {
            if let Ok(changed) = conn.execute(
                "DELETE FROM vec_symbol_embeddings WHERE symbol_id NOT IN (SELECT id FROM symbols)",
                [],
            ) {
                vec_pruned = changed as i64;
            }
        }
        Ok((affected, vec_pruned))
    })?;
    let detail = if vec_pruned > 0 {
        format!("Deleted {affected} orphan embedding row(s) + {vec_pruned} vec0 orphan(s)")
    } else {
        format!("Deleted {affected} orphan embedding row(s)")
    };
    Ok(RepairResult {
        mode: RepairMode::DropOrphans,
        ok: true,
        detail,
        affected: affected + vec_pruned,
    })
}

fn drop_vec(conn: &Connection) -> Result<RepairResult> {
    let affected = run_in_tx(conn, |conn| {
        let mut affected = 0i64;
        if table_exists(conn, "symbol_embeddings")? {
            affected = conn
                .query_row("SELECT COUNT(*) FROM symbol_embeddings", [], |row| {
                    row.get(0)
                })
                .map_err(TraceError::db)?;
            conn.execute_batch("DROP TABLE symbol_embeddings")
                .map_err(TraceError::db)?;
        }
        if table_exists(conn, "embedding_meta")? {
            conn.execute_batch("DROP TABLE embedding_meta")
                .map_err(TraceError::db)?;
        }
        Ok(affected)
    })?;
    Ok(RepairResult {
        mode: RepairMode::DropVec,
        ok: true,
        detail: format!(
            "Dropped vector store ({affected} embeddings discarded). Run embed_repo to rebuild."
        ),
        affected,
    })
}

fn rebuild_fts(conn: &Connection) -> Result<RepairResult> {
    if !table_exists(conn, "symbols")? {
        return Ok(RepairResult {
            mode: RepairMode::RebuildFts,
            ok: false,
            detail: "symbols table missing — nothing to rebuild from".to_string(),
            affected: 0,
        });
    }
    let temp_store = schema::TempStoreFileGuard::activate(conn)?;
    schema::record_fts_rebuild_temp_store(conn);
    let affected = run_in_tx(conn, |conn| {
        if table_exists(conn, "symbols_fts")? {
            conn.execute_batch("DROP TABLE symbols_fts")
                .map_err(TraceError::db)?;
        }
        schema::create_symbols_fts_table(conn, false)?;
        let info = conn
            .execute(
                "INSERT INTO symbols_fts (rowid, name, fqn, signature, summary) \
                 SELECT id, name, fqn, signature, summary FROM symbols",
                [],
            )
            .map_err(TraceError::db)? as i64;
        if table_exists(conn, "symbols_name_tri")? {
            conn.execute_batch("DROP TABLE symbols_name_tri")
                .map_err(TraceError::db)?;
        }
        schema::create_symbols_name_tri_table(conn, false)?;
        conn.execute_batch("INSERT INTO symbols_name_tri(symbols_name_tri) VALUES('rebuild')")
            .map_err(TraceError::db)?;
        // Re-arms both trigger families (idempotent).
        schema::ensure_fts5_triggers(conn)?;
        Ok(info)
    })?;
    temp_store.restore()?;
    Ok(RepairResult {
        mode: RepairMode::RebuildFts,
        ok: true,
        detail: format!("Rebuilt symbols_fts + symbols_name_tri ({affected} rows reloaded)"),
        affected,
    })
}

fn error_text<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

/// True when `err` looks like a SQLite corruption failure (`SQLITE_CORRUPT`
/// or `database disk image is malformed`).
pub fn is_corrupt_db_error<E: std::fmt::Display>(err: E) -> bool {
    let text = error_text(err);
    text.contains("database disk image is malformed")
        || text.to_uppercase().contains("SQLITE_CORRUPT")
}

/// True for SQLite lock/contention errors (`SQLITE_BUSY` / `SQLITE_LOCKED`).
pub fn is_sqlite_busy_error<E: std::fmt::Display>(err: E) -> bool {
    let text = error_text(err);
    text.contains("database is locked")
        || text.contains("database table is locked")
        || text.to_uppercase().contains("SQLITE_BUSY")
        || text.to_uppercase().contains("SQLITE_LOCKED")
}

/// True for foreign-key constraint failures (`SQLITE_CONSTRAINT_FOREIGNKEY`).
pub fn is_foreign_key_violation<E: std::fmt::Display>(err: E) -> bool {
    let text = error_text(err);
    text.contains("FOREIGN KEY constraint failed")
        || text.to_uppercase().contains("SQLITE_CONSTRAINT_FOREIGNKEY")
}

impl Store {
    pub fn repair_index(&self, mode: RepairMode) -> Result<RepairResult> {
        repair_index(self.connection(), mode)
    }

    /// Free-page reclamation (schema v37 `auto_vacuum=INCREMENTAL`). Reclaims
    /// only when the freelist exceeds 25% of pages, mirroring the TS guard;
    /// returns the number of pages fed to `incremental_vacuum` (0 when skipped).
    pub fn reclaim_free_pages(&self, max_pages: i64) -> Result<i64> {
        let auto_vacuum: i64 = self
            .connection()
            .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
            .map_err(TraceError::db)?;
        if auto_vacuum != 2 {
            return Ok(0);
        }
        let page_count: i64 = self
            .connection()
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .map_err(TraceError::db)?;
        let freelist: i64 = self
            .connection()
            .query_row("PRAGMA freelist_count", [], |row| row.get(0))
            .map_err(TraceError::db)?;
        if page_count <= 0 || (freelist as f64) <= 0.25 * (page_count as f64) {
            return Ok(0);
        }
        let pages = freelist.min(max_pages.max(0));
        if pages > 0 {
            self.connection()
                .execute_batch(&format!("PRAGMA incremental_vacuum({pages});"))
                .map_err(TraceError::db)?;
        }
        Ok(pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuild_fts_restores_temp_store_mode() {
        let store = Store::open_in_memory().unwrap();
        store
            .connection()
            .execute_batch(
                "PRAGMA temp_store = MEMORY;\
                 INSERT INTO files (path, indexed_at) VALUES ('a.ts', 'now');\
                 INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end) \
                 VALUES (1, 'a.ts::f#function', 'f', 'function', 0, 1);",
            )
            .unwrap();
        schema::LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.set(None));
        let rebuilt = repair_index(store.connection(), RepairMode::RebuildFts).unwrap();
        assert!(rebuilt.ok);
        assert_eq!(rebuilt.affected, 1);
        assert_eq!(
            schema::LAST_FTS_REBUILD_TEMP_STORE.with(|slot| slot.get()),
            Some(1),
            "repair rebuild must run with FILE temp_store"
        );
        let mode: i64 = store
            .connection()
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, 2, "repair rebuild restores the connection mode");
        let hits: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'f'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
    }
}
