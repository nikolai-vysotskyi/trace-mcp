// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLite store backed by `rusqlite` (bundled SQLite, WAL, FTS5).
//!
//! This is the Rust counterpart of `src/db/store.ts` + repositories. The slice
//! covers the tables the vertical slice needs (files, symbols, nodes, edges,
//! FTS5 search) while the schema itself is the full v37 DDL.

use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use trace_core::{
    EdgeSpec, ExtractedFile, FileRow, NodeRef, Result, SearchHit, SymbolRow, TraceError,
};

use crate::schema;

const SYMBOL_COL_COUNT: usize = 17;
const FILE_COL_COUNT: usize = 12;

const SYMBOL_COLS: &str = "s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
    s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, s.metadata, \
    s.cyclomatic, s.max_nesting, s.param_count";
const FILE_COLS: &str = "f.id, f.path, f.language, f.framework_role, f.status, f.content_hash, \
    f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms";

/// Filter accepted by `Store::search_symbols`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchFilter {
    pub kind: Option<String>,
    pub language: Option<String>,
    /// SQL LIKE pattern matched against `files.path` (`%`/`_` wildcards).
    pub file_pattern: Option<String>,
}

/// Result page from `Store::search_symbols`.
#[derive(Debug, Clone, Default)]
pub struct SearchOutcome {
    pub hits: Vec<SearchHit>,
    pub total: usize,
}

/// Compact DB counters used by CLI output and `index_status`-style tools.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoreStats {
    pub files: i64,
    pub symbols: i64,
    pub edges: i64,
    pub schema_version: i64,
}

/// Outcome of persisting one extracted file.
#[derive(Debug, Clone)]
pub struct PersistedFile {
    pub file_id: i64,
    /// DB ids of inserted symbols, in `ExtractedFile.symbols` order.
    pub symbol_db_ids: Vec<i64>,
}

/// Handle to a trace-mcp project database.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open (or create) the SQLite database at `path`, applying WAL + FK
    /// pragmas and ensuring the v37 schema exists.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path).map_err(TraceError::db)?;
        Self::configure(&conn, true)?;
        schema::ensure_schema(&conn)?;
        Ok(Self { conn })
    }

    /// In-memory store with the full v37 schema (for tests and ephemeral work).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(TraceError::db)?;
        Self::configure(&conn, false)?;
        schema::init_schema(&conn)?;
        Ok(Self { conn })
    }

    fn configure(conn: &Connection, wal: bool) -> Result<()> {
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(TraceError::db)?;
        if wal {
            let _: String = conn
                .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                .map_err(TraceError::db)?;
        }
        conn.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")
            .map_err(TraceError::db)?;
        Ok(())
    }

    /// Escape hatch for advanced queries in other crates/tests.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Schema version stamped in `schema_meta`.
    pub fn schema_version(&self) -> Result<i64> {
        schema::schema_version(&self.conn)
    }

    // ── Files ────────────────────────────────────────────────────────────

    pub fn get_file_by_path(&self, path: &str) -> Result<Option<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.path = ?1");
        self.conn
            .query_row(&sql, [path], |row| map_file_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    pub fn get_file_by_id(&self, id: i64) -> Result<Option<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.id = ?1");
        self.conn
            .query_row(&sql, [id], |row| map_file_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    /// Symbols whose `symbol_id` starts with `{prefix}#` (flexible lookup for
    /// shorthand ids like `src/auth.ts::AuthService` or `file::Class::method`).
    pub fn find_symbols_by_symbol_prefix(&self, prefix: &str) -> Result<Vec<SymbolRow>> {
        let pattern = format!("{}#%", escape_like(prefix));
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id LIKE ?1 ESCAPE '\\' \
             ORDER BY s.id LIMIT 10"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([pattern], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn get_symbol_by_id(&self, id: i64) -> Result<Option<SymbolRow>> {
        let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.id = ?1");
        self.conn
            .query_row(&sql, [id], |row| map_symbol_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    pub fn list_files(&self) -> Result<Vec<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f ORDER BY f.path");
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| map_file_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    // ── Persistence ──────────────────────────────────────────────────────

    /// Persist one parsed file (file row + all symbols) inside a transaction.
    /// Existing symbols for the file are replaced and their unified `nodes`
    /// rows removed (which cascades their edges).
    pub fn persist_extracted_file(
        &self,
        extracted: &ExtractedFile,
        mtime_ms: Option<i64>,
    ) -> Result<PersistedFile> {
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let result = Self::persist_in_tx(&tx, extracted, mtime_ms)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(result)
    }

    fn persist_in_tx(
        conn: &Connection,
        extracted: &ExtractedFile,
        mtime_ms: Option<i64>,
    ) -> Result<PersistedFile> {
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM files WHERE path = ?1",
                [&extracted.path],
                |row| row.get(0),
            )
            .optional()
            .map_err(TraceError::db)?;

        let file_id = if let Some(id) = existing {
            conn.execute(
                "UPDATE files SET language = ?1, content_hash = ?2, byte_length = ?3, \
                 indexed_at = datetime('now'), mtime_ms = ?4, status = 'ok', \
                 metadata = '{\"needsEdgeResolution\":true}' WHERE id = ?5",
                params![
                    extracted.language.as_str(),
                    extracted.content_hash,
                    extracted.byte_length as i64,
                    mtime_ms,
                    id
                ],
            )
            .map_err(TraceError::db)?;
            id
        } else {
            conn.execute(
                "INSERT INTO files (path, language, content_hash, byte_length, indexed_at, \
                 mtime_ms, status, metadata) \
                 VALUES (?1, ?2, ?3, ?4, datetime('now'), ?5, 'ok', \
                 '{\"needsEdgeResolution\":true}')",
                params![
                    extracted.path,
                    extracted.language.as_str(),
                    extracted.content_hash,
                    extracted.byte_length as i64,
                    mtime_ms
                ],
            )
            .map_err(TraceError::db)?;
            conn.last_insert_rowid()
        };

        // Capture unified node rows of the old symbols so retained symbols keep
        // their node ids (and therefore incoming edges from other files).
        let mut old_nodes: Vec<(i64, String)> = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT n.id, s.symbol_id FROM nodes n \
                     JOIN symbols s ON s.id = n.ref_id \
                     WHERE n.node_type = 'symbol' AND s.file_id = ?1",
                )
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([file_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(TraceError::db)?;
            for row in rows {
                old_nodes.push(row.map_err(TraceError::db)?);
            }
        }

        conn.execute("DELETE FROM symbols WHERE file_id = ?1", [file_id])
            .map_err(TraceError::db)?;

        let mut inserted: Vec<Option<i64>> = Vec::with_capacity(extracted.symbols.len());
        let mut fresh_ids: std::collections::HashMap<String, i64> =
            std::collections::HashMap::with_capacity(extracted.symbols.len());
        {
            let mut stmt = conn
                .prepare_cached(
                    "INSERT OR IGNORE INTO symbols (file_id, symbol_id, name, kind, fqn, parent_id, \
                     signature, byte_start, byte_end, line_start, line_end, metadata) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                )
                .map_err(TraceError::db)?;
            for (idx, sym) in extracted.symbols.iter().enumerate() {
                let parent_id = sym
                    .parent_index
                    .filter(|p| *p < idx)
                    .and_then(|p| inserted.get(p).copied().flatten());
                let metadata = sym.metadata.as_ref().map(|value| value.to_string());
                let changed = stmt
                    .execute(params![
                        file_id,
                        sym.symbol_id,
                        sym.name,
                        sym.kind,
                        sym.fqn,
                        parent_id,
                        sym.signature,
                        sym.byte_start as i64,
                        sym.byte_end as i64,
                        sym.line_start,
                        sym.line_end,
                        metadata,
                    ])
                    .map_err(TraceError::db)?;
                if changed > 0 {
                    let db_id = conn.last_insert_rowid();
                    fresh_ids.insert(sym.symbol_id.clone(), db_id);
                    inserted.push(Some(db_id));
                } else {
                    inserted.push(None);
                }
            }
        }

        // Re-link retained symbol nodes, drop nodes of removed symbols (their
        // edges cascade). Also refresh outgoing symbol edges for this file:
        // they are re-resolved by the indexer after persistence.
        for (node_id, symbol_id) in old_nodes {
            match fresh_ids.get(&symbol_id) {
                Some(new_id) => {
                    conn.execute(
                        "UPDATE nodes SET ref_id = ?1 WHERE id = ?2",
                        params![new_id, node_id],
                    )
                    .map_err(TraceError::db)?;
                }
                None => {
                    conn.execute("DELETE FROM nodes WHERE id = ?1", [node_id])
                        .map_err(TraceError::db)?;
                }
            }
        }
        conn.execute(
            "DELETE FROM edges WHERE source_node_id IN ( \
               SELECT n.id FROM nodes n JOIN symbols s ON s.id = n.ref_id \
               WHERE n.node_type = 'symbol' AND s.file_id = ?1)",
            [file_id],
        )
        .map_err(TraceError::db)?;

        Ok(PersistedFile {
            file_id,
            symbol_db_ids: inserted.into_iter().flatten().collect(),
        })
    }

    /// Remove outgoing edges of the file's unified node (used before
    /// re-resolving `imports` edges for a re-indexed file).
    pub fn clear_file_outgoing_edges(&self, file_path: &str) -> Result<usize> {
        let changed = self
            .conn
            .execute(
                "DELETE FROM edges WHERE source_node_id IN ( \
                   SELECT n.id FROM nodes n JOIN files f ON f.id = n.ref_id \
                   WHERE n.node_type = 'file' AND f.path = ?1)",
                [file_path],
            )
            .map_err(TraceError::db)?;
        Ok(changed)
    }

    /// Delete a file and everything it owns from the index: its symbols, the
    /// unified node rows for those symbols and for the file itself (incident
    /// edges cascade via `ON DELETE CASCADE` with `foreign_keys=ON`), then the
    /// file row. Returns `false` when the path is not indexed.
    pub fn delete_file(&self, path: &str) -> Result<bool> {
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let file_id: Option<i64> = tx
            .query_row("SELECT id FROM files WHERE path = ?1", [path], |row| {
                row.get(0)
            })
            .optional()
            .map_err(TraceError::db)?;
        let Some(file_id) = file_id else {
            return Ok(false);
        };

        // Mirror TS FileRepository.deleteEntitiesByFile + FK-safe cleanup so
        // this works on databases populated by the TS indexer:
        // 1. Associations in other files may point at this file's models via
        //    target_model_id (no ON DELETE action) — unresolve them first.
        tx.execute(
            "UPDATE orm_associations SET target_model_id = NULL \
             WHERE target_model_id IN (SELECT id FROM orm_models WHERE file_id = ?1)",
            [file_id],
        )
        .map_err(TraceError::db)?;

        // 2. Routes owned by this file, or whose controller_symbol_id points
        //    at a symbol in this file (no ON DELETE action): drop their
        //    unified `route` nodes and the route rows before deleting symbols.
        tx.execute(
            "DELETE FROM nodes WHERE node_type = 'route' AND ref_id IN ( \
               SELECT id FROM routes WHERE file_id = ?1 \
               OR controller_symbol_id IN (SELECT id FROM symbols WHERE file_id = ?1))",
            [file_id],
        )
        .map_err(TraceError::db)?;
        tx.execute(
            "DELETE FROM routes WHERE file_id = ?1 \
             OR controller_symbol_id IN (SELECT id FROM symbols WHERE file_id = ?1)",
            [file_id],
        )
        .map_err(TraceError::db)?;

        // 3. Per-file entity tables that cascade from the file row, plus their
        //    unified node rows (routes handled above).
        for (table, node_type) in [
            ("components", "component"),
            ("migrations", "migration"),
            ("orm_models", "orm_model"),
            ("rn_screens", "rn_screen"),
        ] {
            tx.execute(
                &format!(
                    "DELETE FROM nodes WHERE node_type = ?1 \
                     AND ref_id IN (SELECT id FROM {table} WHERE file_id = ?2)"
                ),
                params![node_type, file_id],
            )
            .map_err(TraceError::db)?;
            tx.execute(
                &format!("DELETE FROM {table} WHERE file_id = ?1"),
                [file_id],
            )
            .map_err(TraceError::db)?;
        }
        // Associations belonging to this file (file_id has no ON DELETE
        // action); associations owned by models of this file cascade above.
        tx.execute("DELETE FROM orm_associations WHERE file_id = ?1", [file_id])
            .map_err(TraceError::db)?;

        // 4. Symbol nodes, file node, then symbol and file rows. Edges cascade
        //    via the nodes FK; symbols.parent_id self-FK resolves because the
        //    whole file's symbols are removed in one statement.
        tx.execute(
            "DELETE FROM nodes WHERE node_type = 'symbol' \
             AND ref_id IN (SELECT id FROM symbols WHERE file_id = ?1)",
            [file_id],
        )
        .map_err(TraceError::db)?;
        tx.execute(
            "DELETE FROM nodes WHERE node_type = 'file' AND ref_id = ?1",
            [file_id],
        )
        .map_err(TraceError::db)?;
        tx.execute("DELETE FROM symbols WHERE file_id = ?1", [file_id])
            .map_err(TraceError::db)?;
        tx.execute("DELETE FROM files WHERE id = ?1", [file_id])
            .map_err(TraceError::db)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(true)
    }

    /// Clear the `needsEdgeResolution` marker from `files.metadata` after the
    /// indexer successfully resolved edges for these files. Other metadata
    /// keys (if any) are preserved; an empty object becomes `NULL`.
    pub fn clear_edge_resolution_markers(&self, paths: &[String]) -> Result<usize> {
        if paths.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let mut cleared = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "UPDATE files SET metadata = NULLIF(json_remove(metadata, \
                     '$.needsEdgeResolution'), '{}') \
                     WHERE path = ?1 AND json_valid(metadata) \
                     AND json_extract(metadata, '$.needsEdgeResolution') IS NOT NULL",
                )
                .map_err(TraceError::db)?;
            for path in paths {
                cleared += stmt.execute([path]).map_err(TraceError::db)?;
            }
        }
        tx.commit().map_err(TraceError::db)?;
        Ok(cleared)
    }

    /// `(symbol_id, name)` for every indexed symbol (edge-resolution index).
    pub fn all_symbol_refs(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT symbol_id, name FROM symbols")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    // ── Symbols ──────────────────────────────────────────────────────────

    pub fn get_symbol_by_symbol_id(&self, symbol_id: &str) -> Result<Option<SymbolRow>> {
        let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id = ?1");
        self.conn
            .query_row(&sql, [symbol_id], |row| map_symbol_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    pub fn find_symbols_by_fqn(&self, fqn: &str) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.fqn = ?1 \
             ORDER BY s.file_id, s.line_start, s.id"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([fqn], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    /// Symbols of a file ordered by `line_start` ascending (the `get_outline`
    /// contract, backed by `idx_symbols_file_line`).
    pub fn get_symbols_by_file(&self, file_id: i64) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id = ?1 \
             ORDER BY (s.line_start IS NULL), s.line_start, s.id"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_id], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    // ── Edges ────────────────────────────────────────────────────────────

    /// Insert a single edge (idempotent: duplicate `(src, dst, type)` ignored).
    pub fn insert_edge(&self, edge: &EdgeSpec) -> Result<bool> {
        insert_edge_conn(&self.conn, edge)
    }

    /// Insert many edges in one transaction, returning the number newly added.
    pub fn insert_edges(&self, edges: &[EdgeSpec]) -> Result<usize> {
        if edges.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let mut inserted = 0usize;
        for edge in edges {
            if insert_edge_conn(&tx, edge)? {
                inserted += 1;
            }
        }
        tx.commit().map_err(TraceError::db)?;
        Ok(inserted)
    }

    pub fn edge_counts_by_type(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT et.name, COUNT(*) FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id \
                 GROUP BY et.name ORDER BY et.name",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    // ── Search ───────────────────────────────────────────────────────────

    /// Lexical symbol search: FTS5 `bm25` over `symbols_fts` (name, fqn,
    /// signature, summary) with a `LIKE` fallback when FTS yields no rows.
    pub fn search_symbols(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
        offset: usize,
    ) -> Result<SearchOutcome> {
        let tokens = tokenize_query(query);
        if tokens.is_empty() {
            return Ok(SearchOutcome::default());
        }
        match self.search_fts(&tokens, filter, limit, offset) {
            Ok(outcome) if outcome.total > 0 => Ok(outcome),
            _ => self.search_like(&tokens, query, filter, limit, offset),
        }
    }

    fn search_fts(
        &self,
        tokens: &[String],
        filter: &SearchFilter,
        limit: usize,
        offset: usize,
    ) -> Result<SearchOutcome> {
        let match_expr = tokens
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR ");

        let mut where_sql = String::from("symbols_fts MATCH ?");
        let mut values: Vec<Value> = vec![Value::Text(match_expr)];

        if let Some(kind) = &filter.kind {
            where_sql.push_str(" AND s.kind = ?");
            values.push(Value::Text(kind.clone()));
        }
        if let Some(language) = &filter.language {
            where_sql.push_str(" AND f.language = ?");
            values.push(Value::Text(language.clone()));
        }
        if let Some(pattern) = &filter.file_pattern {
            where_sql.push_str(" AND f.path LIKE ?");
            values.push(Value::Text(pattern.clone()));
        }

        let total_sql = format!(
            "SELECT COUNT(*) FROM symbols_fts \
             JOIN symbols s ON s.id = symbols_fts.rowid \
             JOIN files f ON f.id = s.file_id WHERE {where_sql}"
        );
        let total: i64 = self
            .conn
            .query_row(&total_sql, params_from_iter(values.iter()), |row| {
                row.get(0)
            })
            .map_err(TraceError::db)?;

        let mut page_values = values.clone();
        page_values.push(Value::Integer(limit as i64));
        page_values.push(Value::Integer(offset as i64));

        let sql = format!(
            "SELECT {SYMBOL_COLS}, {FILE_COLS}, bm25(symbols_fts) AS bm \
             FROM symbols_fts \
             JOIN symbols s ON s.id = symbols_fts.rowid \
             JOIN files f ON f.id = s.file_id \
             WHERE {where_sql} \
             ORDER BY bm, s.name COLLATE NOCASE, s.id LIMIT ? OFFSET ?"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(page_values.iter()), |row| {
                let symbol = map_symbol_offset(row, 0)?;
                let file = map_file_offset(row, SYMBOL_COL_COUNT)?;
                let bm: f64 = row.get(SYMBOL_COL_COUNT + FILE_COL_COUNT)?;
                Ok(SearchHit {
                    symbol,
                    file,
                    score: -bm,
                })
            })
            .map_err(TraceError::db)?;
        let hits = collect_rows(rows)?;
        Ok(SearchOutcome {
            hits,
            total: total.max(0) as usize,
        })
    }

    fn search_like(
        &self,
        tokens: &[String],
        query: &str,
        filter: &SearchFilter,
        limit: usize,
        offset: usize,
    ) -> Result<SearchOutcome> {
        let mut where_parts: Vec<String> = Vec::new();
        let mut values: Vec<Value> = Vec::new();

        for token in tokens {
            let pattern = format!("%{}%", escape_like(token));
            where_parts.push(
                "(s.name LIKE ? ESCAPE '\\' OR s.fqn LIKE ? ESCAPE '\\' \
                  OR s.signature LIKE ? ESCAPE '\\')"
                    .to_string(),
            );
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Text(pattern));
        }
        let mut where_sql = format!("({})", where_parts.join(" OR "));

        if let Some(kind) = &filter.kind {
            where_sql.push_str(" AND s.kind = ?");
            values.push(Value::Text(kind.clone()));
        }
        if let Some(language) = &filter.language {
            where_sql.push_str(" AND f.language = ?");
            values.push(Value::Text(language.clone()));
        }
        if let Some(pattern) = &filter.file_pattern {
            where_sql.push_str(" AND f.path LIKE ?");
            values.push(Value::Text(pattern.clone()));
        }

        let sql = format!(
            "SELECT {SYMBOL_COLS}, {FILE_COLS} FROM symbols s \
             JOIN files f ON f.id = s.file_id WHERE {where_sql} LIMIT 5000"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                let symbol = map_symbol_offset(row, 0)?;
                let file = map_file_offset(row, SYMBOL_COL_COUNT)?;
                Ok((symbol, file))
            })
            .map_err(TraceError::db)?;

        let query_lower = query.trim().to_ascii_lowercase();
        let mut hits: Vec<SearchHit> = Vec::new();
        for row in rows {
            let (symbol, file) = row.map_err(TraceError::db)?;
            let score = like_score(&symbol, &query_lower);
            hits.push(SearchHit {
                symbol,
                file,
                score,
            });
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    a.symbol
                        .name
                        .to_ascii_lowercase()
                        .cmp(&b.symbol.name.to_ascii_lowercase())
                })
                .then_with(|| a.symbol.id.cmp(&b.symbol.id))
        });
        let total = hits.len();
        let hits = hits.into_iter().skip(offset).take(limit).collect();
        Ok(SearchOutcome { hits, total })
    }

    // ── Stats / maintenance ──────────────────────────────────────────────

    pub fn stats(&self) -> Result<StoreStats> {
        let count = |table: &str| -> Result<i64> {
            self.conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .map_err(TraceError::db)
        };
        Ok(StoreStats {
            files: count("files")?,
            symbols: count("symbols")?,
            edges: count("edges")?,
            schema_version: self.schema_version()?,
        })
    }

    /// Rebuild both FTS5 index families from the `symbols` content table.
    pub fn rebuild_fts(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "INSERT INTO symbols_fts(symbols_fts) VALUES('rebuild');\
                 INSERT INTO symbols_name_tri(symbols_name_tri) VALUES('rebuild');",
            )
            .map_err(TraceError::db)
    }
}

fn collect_rows<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn map_symbol_offset(row: &Row<'_>, o: usize) -> rusqlite::Result<SymbolRow> {
    Ok(SymbolRow {
        id: row.get(o)?,
        file_id: row.get(o + 1)?,
        symbol_id: row.get(o + 2)?,
        name: row.get(o + 3)?,
        kind: row.get(o + 4)?,
        fqn: row.get(o + 5)?,
        parent_id: row.get(o + 6)?,
        signature: row.get(o + 7)?,
        summary: row.get(o + 8)?,
        byte_start: row.get(o + 9)?,
        byte_end: row.get(o + 10)?,
        line_start: row.get(o + 11)?,
        line_end: row.get(o + 12)?,
        metadata: row.get(o + 13)?,
        cyclomatic: row.get(o + 14)?,
        max_nesting: row.get(o + 15)?,
        param_count: row.get(o + 16)?,
    })
}

fn map_file_offset(row: &Row<'_>, o: usize) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: row.get(o)?,
        path: row.get(o + 1)?,
        language: row.get(o + 2)?,
        framework_role: row.get(o + 3)?,
        status: row.get(o + 4)?,
        content_hash: row.get(o + 5)?,
        byte_length: row.get(o + 6)?,
        indexed_at: row.get(o + 7)?,
        metadata: row.get(o + 8)?,
        workspace: row.get(o + 9)?,
        gitignored: row.get(o + 10)?,
        mtime_ms: row.get(o + 11)?,
    })
}

fn node_id(conn: &Connection, node: &NodeRef) -> Result<i64> {
    let (node_type, ref_id): (&str, i64) = match node {
        NodeRef::Symbol(symbol_id) => {
            let id: Option<i64> = conn
                .query_row(
                    "SELECT id FROM symbols WHERE symbol_id = ?1",
                    [symbol_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(TraceError::db)?;
            let id = id.ok_or_else(|| TraceError::NotFound(format!("symbol {symbol_id}")))?;
            ("symbol", id)
        }
        NodeRef::File(path) => {
            let id: Option<i64> = conn
                .query_row("SELECT id FROM files WHERE path = ?1", [path], |row| {
                    row.get(0)
                })
                .optional()
                .map_err(TraceError::db)?;
            let id = id.ok_or_else(|| TraceError::NotFound(format!("file {path}")))?;
            ("file", id)
        }
    };
    conn.execute(
        "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)",
        params![node_type, ref_id],
    )
    .map_err(TraceError::db)?;
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        params![node_type, ref_id],
        |row| row.get(0),
    )
    .map_err(TraceError::db)
}

fn edge_type_id(conn: &Connection, name: &str) -> Result<i64> {
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM edge_types WHERE name = ?1", [name], |row| {
            row.get(0)
        })
        .optional()
        .map_err(TraceError::db)?;
    if let Some(id) = existing {
        return Ok(id);
    }
    conn.execute(
        "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
         VALUES (?1, 'core', 1, NULL)",
        [name],
    )
    .map_err(TraceError::db)?;
    conn.query_row("SELECT id FROM edge_types WHERE name = ?1", [name], |row| {
        row.get(0)
    })
    .map_err(TraceError::db)
}

fn insert_edge_conn(conn: &Connection, edge: &EdgeSpec) -> Result<bool> {
    let source_id = node_id(conn, &edge.source)?;
    let target_id = node_id(conn, &edge.target)?;
    let type_id = edge_type_id(conn, &edge.edge_type)?;
    let confidence = edge.confidence.unwrap_or(0.95);
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, \
             resolved, metadata, is_cross_ws, resolution_tier, confidence) \
             VALUES (?1, ?2, ?3, 1, ?4, 0, ?5, ?6)",
            params![
                source_id,
                target_id,
                type_id,
                edge.metadata,
                edge.resolution_tier,
                confidence
            ],
        )
        .map_err(TraceError::db)?;
    Ok(changed > 0)
}

fn tokenize_query(query: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut tokens = Vec::new();
    for raw in query.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let key = token.to_ascii_lowercase();
        if seen.insert(key) {
            tokens.push(token.to_string());
        }
        if tokens.len() >= 16 {
            break;
        }
    }
    tokens
}

fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn like_score(symbol: &SymbolRow, query_lower: &str) -> f64 {
    let name = symbol.name.to_ascii_lowercase();
    if name == query_lower {
        return 10.0;
    }
    if name.starts_with(query_lower) {
        return 6.0;
    }
    if name.contains(query_lower) {
        return 4.0;
    }
    let fqn = symbol.fqn.as_deref().unwrap_or("").to_ascii_lowercase();
    if fqn.contains(query_lower) {
        return 2.5;
    }
    let signature = symbol
        .signature
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    if signature.contains(query_lower) {
        return 1.5;
    }
    0.5
}
