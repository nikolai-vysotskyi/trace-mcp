// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Materialized `symbol_heritage` side table (TRA-2002).
//!
//! One row per `(symbol, parent_name, kind)` edge extracted from symbol
//! metadata (`extends` / `implements`). Maintained at write time by the
//! symbol insert path and backfilled for upgraded databases by migration 34,
//! so `findImplementors` is an indexed equality seek on `parent_name`
//! instead of a leading-wildcard `LIKE` over `json_extract(metadata, ...)`.

use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use trace_core::{Result, SymbolRow, TraceError};

use crate::store::Store;

/// A heritage edge extracted from symbol metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeritageEntry {
    pub parent_name: String,
    pub kind: String,
}

/// Row from the `symbol_heritage` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolHeritageRow {
    pub symbol_id: i64,
    pub parent_name: String,
    pub kind: String,
}

/// `symbols.*` row joined with `files.path` (the shape TS returns as
/// `SymbolRow & { file_path: string }`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SymbolWithFilePath {
    pub id: i64,
    pub file_id: i64,
    pub symbol_id: String,
    pub name: String,
    pub kind: String,
    pub fqn: Option<String>,
    pub parent_id: Option<i64>,
    pub signature: Option<String>,
    pub summary: Option<String>,
    pub byte_start: i64,
    pub byte_end: i64,
    pub line_start: Option<i64>,
    pub line_end: Option<i64>,
    pub metadata: Option<String>,
    pub cyclomatic: Option<i64>,
    pub max_nesting: Option<i64>,
    pub param_count: Option<i64>,
    pub file_path: String,
}

impl SymbolWithFilePath {
    /// Borrow the symbol columns as the shared `SymbolRow` type.
    pub fn symbol(&self) -> SymbolRow {
        SymbolRow {
            id: self.id,
            file_id: self.file_id,
            symbol_id: self.symbol_id.clone(),
            name: self.name.clone(),
            kind: self.kind.clone(),
            fqn: self.fqn.clone(),
            parent_id: self.parent_id,
            signature: self.signature.clone(),
            summary: self.summary.clone(),
            byte_start: self.byte_start,
            byte_end: self.byte_end,
            line_start: self.line_start,
            line_end: self.line_end,
            metadata: self.metadata.clone(),
            cyclomatic: self.cyclomatic,
            max_nesting: self.max_nesting,
            param_count: self.param_count,
        }
    }
}

const SYMBOL_WITH_FILE_COLS: &str =
    "s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, s.signature, \
     s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, s.metadata, \
     s.cyclomatic, s.max_nesting, s.param_count, f.path";

/// Exact findImplementors query pinned by the TS plan regression test.
pub const FIND_IMPLEMENTORS_SQL: &str = "SELECT DISTINCT s.id, s.file_id, s.symbol_id, s.name, \
    s.kind, s.fqn, s.parent_id, s.signature, s.summary, s.byte_start, s.byte_end, \
    s.line_start, s.line_end, s.metadata, s.cyclomatic, s.max_nesting, s.param_count, \
    f.path AS file_path \
    FROM symbol_heritage h \
    JOIN symbols s ON s.id = h.symbol_id \
    JOIN files f ON s.file_id = f.id \
    WHERE h.parent_name = ?1";

fn map_symbol_with_file(row: &Row<'_>) -> rusqlite::Result<SymbolWithFilePath> {
    Ok(SymbolWithFilePath {
        id: row.get(0)?,
        file_id: row.get(1)?,
        symbol_id: row.get(2)?,
        name: row.get(3)?,
        kind: row.get(4)?,
        fqn: row.get(5)?,
        parent_id: row.get(6)?,
        signature: row.get(7)?,
        summary: row.get(8)?,
        byte_start: row.get(9)?,
        byte_end: row.get(10)?,
        line_start: row.get(11)?,
        line_end: row.get(12)?,
        metadata: row.get(13)?,
        cyclomatic: row.get(14)?,
        max_nesting: row.get(15)?,
        param_count: row.get(16)?,
        file_path: row.get(17)?,
    })
}

fn push_names(out: &mut Vec<HeritageEntry>, value: Option<&serde_json::Value>, kind: &str) {
    match value {
        Some(serde_json::Value::String(name)) if !name.is_empty() => out.push(HeritageEntry {
            parent_name: name.clone(),
            kind: kind.to_string(),
        }),
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                if let serde_json::Value::String(name) = item {
                    if !name.is_empty() {
                        out.push(HeritageEntry {
                            parent_name: name.clone(),
                            kind: kind.to_string(),
                        });
                    }
                }
            }
        }
        _ => {}
    }
}

/// Extract heritage edges from a symbol's parsed metadata object.
///
/// Mirrors TS `extractHeritageEntries`:
/// - TypeScript: `extends: string`, `implements: string[]`
/// - PHP: `extends: string[]`, `implements: string[]`
///
/// Python `bases` are deliberately not materialized (TRA-2002 review).
pub fn extract_heritage_entries(metadata: Option<&serde_json::Value>) -> Vec<HeritageEntry> {
    let Some(serde_json::Value::Object(meta)) = metadata else {
        return Vec::new();
    };
    let mut out = Vec::new();
    push_names(&mut out, meta.get("extends"), "extends");
    push_names(&mut out, meta.get("implements"), "implements");
    out
}

/// Borrowed `(parent_name, kind)` pairs in `extract_heritage_entries` order
/// without allocating `String`s (skips `Vec` allocation when the metadata has
/// no `extends`/`implements` keys).
pub(crate) fn borrowed_heritage_names(metadata: Option<&serde_json::Value>) -> Vec<(&str, &str)> {
    let Some(serde_json::Value::Object(meta)) = metadata else {
        return Vec::new();
    };
    let extends = meta.get("extends");
    let implements = meta.get("implements");
    if extends.is_none() && implements.is_none() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (value, kind) in [(extends, "extends"), (implements, "implements")] {
        match value {
            Some(serde_json::Value::String(name)) if !name.is_empty() => {
                out.push((name.as_str(), kind));
            }
            Some(serde_json::Value::Array(items)) => {
                for item in items {
                    if let serde_json::Value::String(name) = item {
                        if !name.is_empty() {
                            out.push((name.as_str(), kind));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn insert_borrowed_heritage(
    conn: &Connection,
    symbol_id: i64,
    entries: &[(&str, &str)],
) -> Result<usize> {
    if entries.is_empty() {
        return Ok(0);
    }
    let mut stmt = conn
        .prepare_cached(
            "INSERT OR IGNORE INTO symbol_heritage (symbol_id, parent_name, kind) \
             VALUES (?1, ?2, ?3)",
        )
        .map_err(TraceError::db)?;
    for (parent_name, kind) in entries {
        stmt.execute(params![symbol_id, parent_name, kind])
            .map_err(TraceError::db)?;
    }
    Ok(entries.len())
}

/// Insert heritage edges for a freshly inserted symbol row (no prior rows can
/// exist, so the stale-row delete in [`sync_symbol_heritage`] is skipped).
pub(crate) fn insert_symbol_heritage(
    conn: &Connection,
    symbol_id: i64,
    metadata: Option<&serde_json::Value>,
) -> Result<usize> {
    let entries = borrowed_heritage_names(metadata);
    insert_borrowed_heritage(conn, symbol_id, &entries)
}

/// Refresh materialized heritage rows for one symbol: delete stale rows then
/// insert current metadata entries (so an upsert that removes heritage clears
/// it). Mirrors TS `SymbolRepository.syncHeritage`.
pub fn sync_symbol_heritage(
    conn: &Connection,
    symbol_id: i64,
    metadata: Option<&serde_json::Value>,
) -> Result<usize> {
    crate::repositories::execute_cached(
        conn,
        "DELETE FROM symbol_heritage WHERE symbol_id = ?1",
        [symbol_id],
    )?;
    let entries = borrowed_heritage_names(metadata);
    insert_borrowed_heritage(conn, symbol_id, &entries)
}

/// Backfill `symbol_heritage` from existing `symbols.metadata` rows.
///
/// `json_valid(metadata)` is evaluated first so corrupt/legacy metadata blobs
/// are skipped instead of aborting the migration with `SQLITE_ERROR`; lenient
/// parsing mirrors TS `extractFromStoredJson`.
pub fn backfill_symbol_heritage(conn: &Connection) -> Result<usize> {
    crate::util::run_write_tx(conn, backfill_in_conn)
}

fn backfill_in_conn(conn: &Connection) -> Result<usize> {
    let mut count = 0usize;
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, metadata FROM symbols \
             WHERE json_valid(metadata) \
               AND (json_extract(metadata, '$.extends') IS NOT NULL \
                 OR json_extract(metadata, '$.implements') IS NOT NULL)",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let symbol_id: i64 = row.get(0).map_err(TraceError::db)?;
        let stored: Option<String> = row.get(1).map_err(TraceError::db)?;
        let Some(stored) = stored else { continue };
        let parsed: serde_json::Value = match serde_json::from_str(&stored) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let entries = borrowed_heritage_names(Some(&parsed));
        count += insert_borrowed_heritage(conn, symbol_id, &entries)?;
    }
    Ok(count)
}

/// Subclasses / implementors of `name`, served from `symbol_heritage`.
pub fn find_implementors(conn: &Connection, name: &str) -> Result<Vec<SymbolWithFilePath>> {
    let mut stmt = conn
        .prepare_cached(FIND_IMPLEMENTORS_SQL)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([name], map_symbol_with_file)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbols_with_heritage(
    conn: &Connection,
    file_ids: Option<&[i64]>,
) -> Result<Vec<SymbolWithFilePath>> {
    let base = format!(
        "SELECT {SYMBOL_WITH_FILE_COLS} FROM symbols s \
         JOIN files f ON s.file_id = f.id \
         WHERE s.metadata IS NOT NULL \
           AND (json_extract(s.metadata, '$.extends') IS NOT NULL \
             OR json_extract(s.metadata, '$.implements') IS NOT NULL)"
    );
    match file_ids {
        Some(ids) if !ids.is_empty() => {
            let mut out = Vec::new();
            const CHUNK: usize = 900;
            for chunk in ids.chunks(CHUNK) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let sql = format!("{base} AND s.file_id IN ({placeholders})");
                let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
                let rows = stmt
                    .query_map(
                        rusqlite::params_from_iter(chunk.iter()),
                        map_symbol_with_file,
                    )
                    .map_err(TraceError::db)?;
                for row in rows {
                    out.push(row.map_err(TraceError::db)?);
                }
            }
            Ok(out)
        }
        _ => {
            let mut stmt = conn.prepare_cached(&base).map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], map_symbol_with_file)
                .map_err(TraceError::db)?;
            collect(rows)
        }
    }
}

pub fn get_symbol_heritage_rows(conn: &Connection) -> Result<Vec<SymbolHeritageRow>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT symbol_id, parent_name, kind FROM symbol_heritage \
             ORDER BY symbol_id, parent_name, kind",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(SymbolHeritageRow {
                symbol_id: row.get(0)?,
                parent_name: row.get(1)?,
                kind: row.get(2)?,
            })
        })
        .map_err(TraceError::db)?;
    collect(rows)
}

fn collect<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Lightweight wrapper mirroring the TS heritage helpers/repository surface.
pub struct SymbolHeritageRepository<'a> {
    conn: &'a Connection,
}

impl<'a> SymbolHeritageRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn sync_symbol_heritage(
        &self,
        symbol_id: i64,
        metadata: Option<&serde_json::Value>,
    ) -> Result<usize> {
        sync_symbol_heritage(self.conn, symbol_id, metadata)
    }

    pub fn backfill_symbol_heritage(&self) -> Result<usize> {
        backfill_symbol_heritage(self.conn)
    }

    pub fn find_implementors(&self, name: &str) -> Result<Vec<SymbolWithFilePath>> {
        find_implementors(self.conn, name)
    }

    pub fn get_symbols_with_heritage(
        &self,
        file_ids: Option<&[i64]>,
    ) -> Result<Vec<SymbolWithFilePath>> {
        get_symbols_with_heritage(self.conn, file_ids)
    }

    pub fn get_symbol_heritage_rows(&self) -> Result<Vec<SymbolHeritageRow>> {
        get_symbol_heritage_rows(self.conn)
    }
}

impl Store {
    pub fn sync_symbol_heritage(
        &self,
        symbol_id: i64,
        metadata: Option<&serde_json::Value>,
    ) -> Result<usize> {
        sync_symbol_heritage(self.connection(), symbol_id, metadata)
    }

    pub fn backfill_symbol_heritage(&self) -> Result<usize> {
        backfill_symbol_heritage(self.connection())
    }

    pub fn find_implementors(&self, name: &str) -> Result<Vec<SymbolWithFilePath>> {
        find_implementors(self.connection(), name)
    }

    pub fn get_symbols_with_heritage(
        &self,
        file_ids: Option<&[i64]>,
    ) -> Result<Vec<SymbolWithFilePath>> {
        get_symbols_with_heritage(self.connection(), file_ids)
    }

    pub fn get_symbol_heritage_rows(&self) -> Result<Vec<SymbolHeritageRow>> {
        get_symbol_heritage_rows(self.connection())
    }
}
