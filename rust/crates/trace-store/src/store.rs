// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLite store backed by `rusqlite` (bundled SQLite, WAL, FTS5).
//!
//! This is the Rust counterpart of `src/db/store.ts` + repositories. Schema
//! bootstrap matches TS schema v37 (including pragmas, seed rows and
//! `schema_migrations` 2–37). Entity repositories live in
//! [`crate::repositories`]; this module holds core file/symbol/graph/search
//! operations and cross-repository helpers.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use trace_core::{
    EdgeSpec, ExtractedFile, ExtractedSymbol, FileRow, NodeRef, Result, SearchHit, SymbolRow,
    TraceError,
};

use crate::offset::utf8_to_utf16_offset_map;
use crate::repositories::delete_entities_by_file as delete_entities_for_file;
use crate::repositories::symbol_heritage::{extract_heritage_entries, sync_symbol_heritage};
use crate::schema;
use crate::util::table_exists;

const SYMBOL_COL_COUNT: usize = 17;
const FILE_COL_COUNT: usize = 12;

pub(crate) const SYMBOL_COLS: &str =
    "s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
    s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, s.metadata, \
    s.cyclomatic, s.max_nesting, s.param_count";
pub(crate) const FILE_COLS: &str =
    "f.id, f.path, f.language, f.framework_role, f.status, f.content_hash, \
    f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms";

/// Number of extracted candidates above which TS bulk-indexing drops FTS
/// triggers and rebuilds both index families at the end (TRA-2433 / TRA-1541).
pub const FTS_REBUILD_THRESHOLD: usize = 500;

/// `repo_metadata` key persisted while a bulk FTS rebuild is in flight.
pub const FTS_REBUILD_PENDING_KEY: &str = "fts_rebuild_pending";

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

/// Input mirroring TS `RawSymbol` (`src/plugin-api/types.ts`).
///
/// `symbol_id`, `byte_start` and `byte_end` are optional so framework plugins
/// can omit them; callers that set offsets pass schema-v37 UTF-16 code-unit
/// offsets (use [`crate::offset::utf8_byte_to_utf16_offset`] when converting
/// from tree-sitter's UTF-8 bytes).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawSymbol {
    #[serde(alias = "symbolId")]
    pub symbol_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub fqn: Option<String>,
    #[serde(alias = "parentSymbolId")]
    pub parent_symbol_id: Option<String>,
    #[serde(alias = "parentId")]
    pub parent_id: Option<i64>,
    pub signature: Option<String>,
    pub summary: Option<String>,
    #[serde(alias = "byteStart")]
    pub byte_start: Option<i64>,
    #[serde(alias = "byteEnd")]
    pub byte_end: Option<i64>,
    #[serde(alias = "lineStart")]
    pub line_start: Option<i64>,
    #[serde(alias = "lineEnd")]
    pub line_end: Option<i64>,
    pub metadata: Option<serde_json::Value>,
    pub cyclomatic: Option<i64>,
    #[serde(alias = "maxNesting")]
    pub max_nesting: Option<i64>,
    #[serde(alias = "paramCount")]
    pub param_count: Option<i64>,
}

impl RawSymbol {
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            ..Default::default()
        }
    }
}

impl From<&ExtractedSymbol> for RawSymbol {
    fn from(sym: &ExtractedSymbol) -> Self {
        let meta = sym.metadata.as_ref();
        Self {
            symbol_id: Some(sym.symbol_id.clone()),
            name: sym.name.clone(),
            kind: sym.kind.clone(),
            fqn: sym.fqn.clone(),
            parent_symbol_id: None,
            parent_id: None,
            signature: sym.signature.clone(),
            summary: None,
            byte_start: Some(sym.byte_start as i64),
            byte_end: Some(sym.byte_end as i64),
            line_start: Some(sym.line_start),
            line_end: Some(sym.line_end),
            metadata: sym.metadata.clone(),
            cyclomatic: metadata_i64(meta, "cyclomatic"),
            max_nesting: metadata_i64(meta, "max_nesting"),
            param_count: metadata_i64(meta, "param_count"),
        }
    }
}

impl From<ExtractedSymbol> for RawSymbol {
    fn from(sym: ExtractedSymbol) -> Self {
        RawSymbol::from(&sym)
    }
}

impl From<&RawSymbol> for RawSymbol {
    fn from(sym: &RawSymbol) -> Self {
        sym.clone()
    }
}

impl From<&SymbolRow> for RawSymbol {
    fn from(row: &SymbolRow) -> Self {
        let meta = row
            .metadata
            .as_deref()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok());
        Self {
            symbol_id: Some(row.symbol_id.clone()),
            name: row.name.clone(),
            kind: row.kind.clone(),
            fqn: row.fqn.clone(),
            parent_symbol_id: None,
            parent_id: row.parent_id,
            signature: row.signature.clone(),
            summary: row.summary.clone(),
            byte_start: Some(row.byte_start),
            byte_end: Some(row.byte_end),
            line_start: row.line_start,
            line_end: row.line_end,
            metadata: meta,
            cyclomatic: row.cyclomatic.or_else(|| {
                row.metadata
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                    .as_ref()
                    .and_then(|v| metadata_i64(Some(v), "cyclomatic"))
            }),
            max_nesting: row.max_nesting,
            param_count: row.param_count,
        }
    }
}

fn metadata_i64(metadata: Option<&serde_json::Value>, key: &str) -> Option<i64> {
    let value = metadata?.get(key)?;
    value.as_i64().or_else(|| value.as_f64().map(|f| f as i64))
}

/// Edge-count + cross-connection change-validated PageRank memo (mirrors the
/// TS per-Database WeakMap cache, keyed additionally by iterations and damping).
#[derive(Debug)]
struct PageRankCacheEntry {
    edge_count: i64,
    data_version: i64,
    iterations: usize,
    damping_bits: u64,
    scores: Arc<HashMap<i64, f64>>,
}

/// Handle to a trace-mcp project database.
pub struct Store {
    pub(crate) conn: Connection,
    pagerank_cache: RefCell<Option<PageRankCacheEntry>>,
}

impl Store {
    /// Open (or create) the SQLite database at `path`, applying the TS v37
    /// pragma profile and ensuring the v37 schema exists (upgrading older
    /// databases, repairing dropped FTS triggers and pending bulk rebuilds).
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        // page_size / auto_vacuum only take effect before the first table.
        let fresh = std::fs::metadata(path)
            .map(|meta| meta.len() == 0)
            .unwrap_or(true);
        let conn = Connection::open(path).map_err(TraceError::db)?;
        if fresh {
            conn.execute_batch("PRAGMA page_size = 4096; PRAGMA auto_vacuum = INCREMENTAL;")
                .map_err(TraceError::db)?;
        }
        Self::configure(&conn, true)?;
        schema::ensure_schema(&conn)?;
        let store = Self {
            conn,
            pagerank_cache: RefCell::new(None),
        };
        // A pending bulk-FTS marker implies crashed triggers; repairing it
        // rebuilds the indexes and re-arms all triggers in one pass, so the
        // idempotent trigger probe is only needed on the normal path.
        if !store.repair_pending_fts_rebuild()? {
            schema::ensure_fts5_triggers(store.connection())?;
        }
        Ok(store)
    }

    /// In-memory store with the full v37 schema (for tests and ephemeral work).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().map_err(TraceError::db)?;
        conn.execute_batch("PRAGMA page_size = 4096; PRAGMA auto_vacuum = INCREMENTAL;")
            .map_err(TraceError::db)?;
        Self::configure(&conn, false)?;
        // `init_schema` applies the v37 DDL, which already contains both FTS
        // trigger families; no second trigger probe is needed here.
        schema::init_schema(&conn)?;
        Ok(Self {
            conn,
            pagerank_cache: RefCell::new(None),
        })
    }

    fn configure(conn: &Connection, wal: bool) -> Result<()> {
        // Keep hot write/read statements prepared across calls. The rusqlite
        // default cache is 16 entries, which thrashes with the per-file persist
        // statements (file upsert, node create, symbol/heritage sync, edges).
        conn.set_prepared_statement_cache_capacity(128);
        conn.busy_timeout(Duration::from_millis(5000))
            .map_err(TraceError::db)?;
        if wal {
            let _: String = conn
                .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                .map_err(TraceError::db)?;
        }
        conn.execute_batch(
            "PRAGMA journal_size_limit = 104857600;\
             PRAGMA synchronous = NORMAL;\
             PRAGMA foreign_keys = ON;\
             PRAGMA cache_size = -16384;\
             PRAGMA mmap_size = 67108864;\
             PRAGMA temp_store = MEMORY;\
             PRAGMA wal_autocheckpoint = 10000;",
        )
        .map_err(TraceError::db)?;
        Ok(())
    }

    /// Escape hatch for advanced queries in other crates/tests.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Run `f` inside one `BEGIN IMMEDIATE` … `COMMIT` write transaction when
    /// no transaction is active, rolling back on error or unwind. When a
    /// transaction is already active this simply runs `f` in it (nest with
    /// [`Store::with_savepoint`] to isolate per-file failures).
    ///
    /// `IMMEDIATE` acquires the write lock up front so `busy_timeout` applies
    /// instead of a deferred read→write upgrade failing with `SQLITE_BUSY`.
    pub fn with_transaction<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        if !self.conn.is_autocommit() {
            return f(self);
        }
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(TraceError::db)?;
        match catch_unwind(AssertUnwindSafe(|| f(self))) {
            Ok(Ok(value)) => {
                if let Err(err) = self.conn.execute_batch("COMMIT") {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    return Err(TraceError::db(err));
                }
                Ok(value)
            }
            Ok(Err(err)) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
            Err(payload) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                resume_unwind(payload);
            }
        }
    }

    /// Run `f` inside a SQLite savepoint. On error or unwind only `f`'s writes
    /// are rolled back and the original error/panic is propagated; when called
    /// outside a transaction the savepoint itself is the transaction.
    pub fn with_savepoint<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        self.conn
            .execute_batch("SAVEPOINT trace_store_savepoint")
            .map_err(TraceError::db)?;
        match catch_unwind(AssertUnwindSafe(|| f(self))) {
            Ok(Ok(value)) => {
                if let Err(err) = self.conn.execute_batch("RELEASE trace_store_savepoint") {
                    let _ = self.conn.execute_batch(
                        "ROLLBACK TO trace_store_savepoint; RELEASE trace_store_savepoint",
                    );
                    return Err(TraceError::db(err));
                }
                Ok(value)
            }
            Ok(Err(err)) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO trace_store_savepoint; RELEASE trace_store_savepoint",
                );
                Err(err)
            }
            Err(payload) => {
                let _ = self.conn.execute_batch(
                    "ROLLBACK TO trace_store_savepoint; RELEASE trace_store_savepoint",
                );
                resume_unwind(payload);
            }
        }
    }

    /// Schema version stamped in `schema_meta`.
    pub fn schema_version(&self) -> Result<i64> {
        schema::schema_version(&self.conn)
    }

    // ── Files ────────────────────────────────────────────────────────────

    /// Insert or update a file row and ensure its `nodes` row. Mirrors TS
    /// `FileRepository.insertFile` (latest non-null values win on conflict).
    pub fn insert_file(
        &self,
        path: &str,
        language: Option<&str>,
        content_hash: Option<&str>,
        byte_length: Option<i64>,
        workspace: Option<&str>,
        mtime_ms: Option<i64>,
    ) -> Result<i64> {
        let file_id: i64 = query_row_cached(
            &self.conn,
            "INSERT INTO files (path, language, content_hash, byte_length, indexed_at, workspace, mtime_ms) \
             VALUES (?1, ?2, ?3, ?4, datetime('now'), ?5, ?6) \
             ON CONFLICT(path) DO UPDATE SET \
               language     = COALESCE(excluded.language, files.language), \
               content_hash = COALESCE(excluded.content_hash, files.content_hash), \
               byte_length  = COALESCE(excluded.byte_length, files.byte_length), \
               indexed_at   = datetime('now'), \
               workspace    = COALESCE(excluded.workspace, files.workspace), \
               mtime_ms     = COALESCE(excluded.mtime_ms, files.mtime_ms) \
             RETURNING id",
            params![
                path,
                language,
                content_hash,
                byte_length,
                workspace,
                mtime_ms
            ],
            |row| row.get(0),
        )
        .map_err(TraceError::db)?;
        let _ = crate::repositories::create_node(&self.conn, "file", file_id)?;
        Ok(file_id)
    }

    pub fn get_file_by_path(&self, path: &str) -> Result<Option<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.path = ?1");
        query_row_cached(&self.conn, &sql, [path], |row| map_file_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    /// Alias matching TS `Store.getFile`.
    pub fn get_file(&self, path: &str) -> Result<Option<FileRow>> {
        self.get_file_by_path(path)
    }

    /// Exact path lookup, then unique suffix match, then longest-tail match
    /// for absolute paths. Mirrors TS `FileRepository.resolveFile`: strips an
    /// optional leading `./` or single leading `/`, treats `/`, `\` and
    /// Windows drive spellings (`C:\...`, `C:/...`) as absolute, and tries
    /// longest-tail-first exact/suffix probes.
    pub fn resolve_file(&self, path: &str) -> Result<Option<FileRow>> {
        if let Some(exact) = self.get_file_by_path(path)? {
            return Ok(Some(exact));
        }
        let normalized = strip_leading_dot_or_slash(path);
        if normalized.is_empty() {
            return Ok(None);
        }
        if normalized != path {
            if let Some(exact) = self.get_file_by_path(normalized)? {
                return Ok(Some(exact));
            }
        }
        if let Some(hit) = self.resolve_suffix_unique(normalized)? {
            return Ok(Some(hit));
        }
        if is_absolute_path_like(path) {
            let segments: Vec<&str> = normalized
                .split(['/', '\\'])
                .filter(|s| !s.is_empty())
                .collect();
            for i in 1..segments.len() {
                let tail = segments[i..].join("/");
                if let Some(exact) = self.get_file_by_path(&tail)? {
                    return Ok(Some(exact));
                }
                if let Some(hit) = self.resolve_suffix_unique(&tail)? {
                    return Ok(Some(hit));
                }
            }
        }
        Ok(None)
    }

    fn resolve_suffix_unique(&self, suffix: &str) -> Result<Option<FileRow>> {
        let pattern = format!("%/{}", crate::repositories::escape_like(suffix));
        let sql =
            format!("SELECT {FILE_COLS} FROM files f WHERE f.path LIKE ?1 ESCAPE '\\' LIMIT 2");
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([pattern], |row| map_file_offset(row, 0))
            .map_err(TraceError::db)?;
        let rows = collect_rows(rows)?;
        if rows.len() == 1 {
            Ok(Some(rows.into_iter().next().unwrap()))
        } else {
            Ok(None)
        }
    }

    pub fn get_file_by_id(&self, id: i64) -> Result<Option<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.id = ?1");
        query_row_cached(&self.conn, &sql, [id], |row| map_file_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    /// Symbols whose `symbol_id` starts with `{prefix}#` (flexible lookup for
    /// shorthand ids like `src/auth.ts::AuthService` or `file::Class::method`).
    pub fn find_symbols_by_symbol_prefix(&self, prefix: &str) -> Result<Vec<SymbolRow>> {
        let pattern = format!("{}#%", escape_like(prefix));
        // `LIKE` is ASCII case-insensitive, so a plain prefix `LIKE` cannot use
        // the BINARY autoindex on `symbol_id`. When the prefix is ASCII we can
        // still seek a superset range through the index: `upper(prefix)` is a
        // lower bound for every ASCII-case variant and `lower(prefix)` with its
        // last byte incremented is an upper bound. The `LIKE` predicate keeps
        // exact semantics and filters any rows that only fall in the range.
        if let Some((lower_bound, upper_bound)) = like_prefix_range_bounds(prefix) {
            let sql = format!(
                "SELECT {SYMBOL_COLS} FROM symbols s \
                 WHERE s.symbol_id >= ?1 AND s.symbol_id < ?2 \
                   AND s.symbol_id LIKE ?3 ESCAPE '\\' \
                 ORDER BY s.id LIMIT 10"
            );
            let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params![lower_bound, upper_bound, pattern], |row| {
                    map_symbol_offset(row, 0)
                })
                .map_err(TraceError::db)?;
            return collect_rows(rows);
        }
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id LIKE ?1 ESCAPE '\\' \
             ORDER BY s.id LIMIT 10"
        );
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([pattern], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn get_symbol_by_id(&self, id: i64) -> Result<Option<SymbolRow>> {
        let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.id = ?1");
        query_row_cached(&self.conn, &sql, [id], |row| map_symbol_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    pub fn list_files(&self) -> Result<Vec<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f ORDER BY f.path");
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| map_file_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    /// Alias matching TS `Store.getAllFiles()`.
    pub fn get_all_files(&self) -> Result<Vec<FileRow>> {
        self.list_files()
    }

    pub fn get_files_under_path(&self, dir: &str) -> Result<Vec<FileRow>> {
        let trimmed = dir.trim_end_matches('/');
        let prefix = format!("{trimmed}/");
        let upper = format!("{}0", &prefix[..prefix.len().saturating_sub(1)]);
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.path >= ?1 AND f.path < ?2");
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params![prefix, upper], |row| map_file_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn update_file_workspace(&self, file_id: i64, workspace: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE files SET workspace = ?1 WHERE id = ?2",
                params![workspace, file_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    pub fn get_files_by_workspace(&self, workspace: &str) -> Result<Vec<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.workspace = ?1");
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([workspace], |row| map_file_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn update_file_hash(
        &self,
        file_id: i64,
        hash: &str,
        byte_length: i64,
        mtime_ms: Option<i64>,
    ) -> Result<()> {
        self.conn
            .execute(
                "UPDATE files SET content_hash = ?1, byte_length = ?2, mtime_ms = ?3, \
                 indexed_at = datetime('now') WHERE id = ?4",
                params![hash, byte_length, mtime_ms, file_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    pub fn update_file_mtime(&self, file_id: i64, mtime_ms: Option<i64>) -> Result<()> {
        self.conn
            .execute(
                "UPDATE files SET mtime_ms = ?1 WHERE id = ?2",
                params![mtime_ms, file_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    pub fn update_file_status(
        &self,
        file_id: i64,
        status: &str,
        framework_role: Option<&str>,
    ) -> Result<()> {
        self.conn
            .execute(
                "UPDATE files SET status = ?1, framework_role = COALESCE(?2, framework_role) \
                 WHERE id = ?3",
                params![status, framework_role, file_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    pub fn update_file_gitignored(&self, file_id: i64, gitignored: bool) -> Result<()> {
        self.conn
            .execute(
                "UPDATE files SET gitignored = ?1 WHERE id = ?2",
                params![if gitignored { 1 } else { 0 }, file_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    pub fn update_file_path(&self, file_id: i64, new_path: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE files SET path = ?1, indexed_at = datetime('now') WHERE id = ?2",
                params![new_path, file_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    pub fn find_files_by_content_hash(&self, hash: &str) -> Result<Vec<FileRow>> {
        let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.content_hash = ?1");
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([hash], |row| map_file_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn get_files_by_ids(&self, ids: &[i64]) -> Result<HashMap<i64, FileRow>> {
        let mut map = HashMap::new();
        if ids.is_empty() {
            return Ok(map);
        }
        for chunk in ids.chunks(900) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.id IN ({placeholders})");
            let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    map_file_offset(row, 0)
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let file = row.map_err(TraceError::db)?;
                map.insert(file.id, file);
            }
        }
        Ok(map)
    }

    pub fn get_files_by_paths(&self, paths: &[String]) -> Result<HashMap<String, FileRow>> {
        let mut map = HashMap::new();
        if paths.is_empty() {
            return Ok(map);
        }
        for chunk in paths.chunks(900) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.path IN ({placeholders})");
            let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    map_file_offset(row, 0)
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let file = row.map_err(TraceError::db)?;
                map.insert(file.path.clone(), file);
            }
        }
        Ok(map)
    }

    /// Delete a file by row id (entities, symbols, nodes, file row). Returns
    /// `false` when the id does not exist.
    pub fn delete_file_by_id(&self, file_id: i64) -> Result<bool> {
        let exists: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM files WHERE id = ?1",
                [file_id],
                |row| row.get(0),
            )
            .map_err(TraceError::db)?;
        if exists == 0 {
            return Ok(false);
        }
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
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
        self.invalidate_pagerank_cache();
        Ok(true)
    }

    pub fn delete_entities_by_file(&self, file_id: i64) -> Result<()> {
        delete_entities_for_file(&self.conn, file_id)
    }

    // ── Persistence ──────────────────────────────────────────────────────

    /// Persist one parsed file (file row + all symbols) inside a transaction.
    /// Existing symbols for the file are replaced and their unified `nodes`
    /// rows removed (which cascades their edges). Symbol offsets are assumed
    /// to already follow the schema-v37 UTF-16 convention; use
    /// [`Store::persist_extracted_file_with_source`] to convert tree-sitter
    /// UTF-8 byte offsets from source text.
    pub fn persist_extracted_file(
        &self,
        extracted: &ExtractedFile,
        mtime_ms: Option<i64>,
    ) -> Result<PersistedFile> {
        self.persist_internal(extracted, None, mtime_ms)
    }

    /// Persist one parsed file after converting tree-sitter's UTF-8 byte
    /// offsets to the schema-v37 UTF-16 code-unit offsets using `source`.
    pub fn persist_extracted_file_with_source(
        &self,
        extracted: &ExtractedFile,
        source: &str,
        mtime_ms: Option<i64>,
    ) -> Result<PersistedFile> {
        self.persist_internal(extracted, Some(source), mtime_ms)
    }

    fn persist_internal(
        &self,
        extracted: &ExtractedFile,
        source: Option<&str>,
        mtime_ms: Option<i64>,
    ) -> Result<PersistedFile> {
        // When the caller already opened a write transaction (chunked index
        // persistence), participate in it instead of starting a nested one;
        // the caller isolates each file with a savepoint.
        if !self.conn.is_autocommit() {
            let result = Self::persist_in_tx(&self.conn, extracted, source, mtime_ms)?;
            self.invalidate_pagerank_cache();
            return Ok(result);
        }
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let result = Self::persist_in_tx(&tx, extracted, source, mtime_ms)?;
        tx.commit().map_err(TraceError::db)?;
        self.invalidate_pagerank_cache();
        Ok(result)
    }

    fn persist_in_tx(
        conn: &Connection,
        extracted: &ExtractedFile,
        source: Option<&str>,
        mtime_ms: Option<i64>,
    ) -> Result<PersistedFile> {
        let existing: Option<i64> = {
            let mut stmt = conn
                .prepare_cached("SELECT id FROM files WHERE path = ?1")
                .map_err(TraceError::db)?;
            stmt.query_row([&extracted.path], |row| row.get(0))
                .optional()
                .map_err(TraceError::db)?
        };

        let file_id = if let Some(id) = existing {
            let mut stmt = conn
                .prepare_cached(
                    "UPDATE files SET language = ?1, content_hash = ?2, byte_length = ?3, \
                     indexed_at = datetime('now'), mtime_ms = ?4, status = 'ok', \
                     metadata = '{\"needsEdgeResolution\":true}' WHERE id = ?5",
                )
                .map_err(TraceError::db)?;
            stmt.execute(params![
                extracted.language.as_str(),
                extracted.content_hash,
                extracted.byte_length as i64,
                mtime_ms,
                id
            ])
            .map_err(TraceError::db)?;
            id
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "INSERT INTO files (path, language, content_hash, byte_length, indexed_at, \
                     mtime_ms, status, metadata) \
                     VALUES (?1, ?2, ?3, ?4, datetime('now'), ?5, 'ok', \
                     '{\"needsEdgeResolution\":true}')",
                )
                .map_err(TraceError::db)?;
            stmt.execute(params![
                extracted.path,
                extracted.language.as_str(),
                extracted.content_hash,
                extracted.byte_length as i64,
                mtime_ms
            ])
            .map_err(TraceError::db)?;
            let id = conn.last_insert_rowid();
            let _ = crate::repositories::create_node(conn, "file", id)?;
            id
        };
        let existed = existing.is_some();

        // Precompute UTF-8 -> UTF-16 offsets once per file (sorted single
        // scan) instead of rescanning the source prefix for every symbol.
        let offset_map = source.map(|text| {
            utf8_to_utf16_offset_map(
                text,
                extracted
                    .symbols
                    .iter()
                    .flat_map(|sym| [sym.byte_start, sym.byte_end]),
            )
        });

        // Fast path (mirrors TS `tryFastSymbolUpdate`): when the file's
        // symbols are structurally identical (same symbol ids/names/kinds/
        // fqn/signatures and parent links) update positions and metadata in
        // place instead of delete+reinsert. This keeps symbol/node ids, skips
        // heritage/FTS churn, and is only taken when it cannot change the
        // outcome of the full delete+reinsert path (heritage rows and any
        // cascade-dependent symbol rows must be absent/equal).
        if existed {
            if let Some(persisted) = try_fast_symbol_update(conn, file_id, extracted, &offset_map)?
            {
                delete_symbol_outgoing_edges(conn, file_id)?;
                return Ok(persisted);
            }
        }

        // Capture unified node rows of the old symbols so retained symbols keep
        // their node ids (and therefore incoming edges from other files). A
        // brand-new file row has no symbols yet, so this query is skipped on
        // the cold-index path.
        let mut old_nodes: Vec<(i64, String)> = Vec::new();
        if existed {
            let mut stmt = conn
                .prepare_cached(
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

        {
            let mut stmt = conn
                .prepare_cached("DELETE FROM symbols WHERE file_id = ?1")
                .map_err(TraceError::db)?;
            stmt.execute([file_id]).map_err(TraceError::db)?;
        }

        let mut inserted: Vec<Option<i64>> = Vec::with_capacity(extracted.symbols.len());
        // Only re-persisted files can have retained nodes to relink.
        let mut fresh_ids: HashMap<String, i64> = if existed {
            HashMap::with_capacity(extracted.symbols.len())
        } else {
            HashMap::new()
        };
        {
            let mut stmt = conn
                .prepare_cached(
                    "INSERT OR IGNORE INTO symbols (file_id, symbol_id, name, kind, fqn, parent_id, \
                     signature, byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                     max_nesting, param_count) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                )
                .map_err(TraceError::db)?;
            for (idx, sym) in extracted.symbols.iter().enumerate() {
                let parent_id = sym
                    .parent_index
                    .filter(|p| *p < idx)
                    .and_then(|p| inserted.get(p).copied().flatten());
                let metadata = sym.metadata.as_ref().map(|value| value.to_string());
                let (start, end) = match &offset_map {
                    Some(map) => (
                        *map.get(&sym.byte_start).unwrap_or(&sym.byte_start) as i64,
                        *map.get(&sym.byte_end).unwrap_or(&sym.byte_end) as i64,
                    ),
                    None => (sym.byte_start as i64, sym.byte_end as i64),
                };
                let cyclomatic = metadata_i64(sym.metadata.as_ref(), "cyclomatic");
                let max_nesting = metadata_i64(sym.metadata.as_ref(), "max_nesting");
                let param_count = metadata_i64(sym.metadata.as_ref(), "param_count");
                let changed = stmt
                    .execute(params![
                        file_id,
                        sym.symbol_id,
                        sym.name,
                        sym.kind,
                        sym.fqn,
                        parent_id,
                        sym.signature,
                        start,
                        end,
                        sym.line_start,
                        sym.line_end,
                        metadata,
                        cyclomatic,
                        max_nesting,
                        param_count,
                    ])
                    .map_err(TraceError::db)?;
                if changed > 0 {
                    let db_id = conn.last_insert_rowid();
                    if existed {
                        fresh_ids.insert(sym.symbol_id.clone(), db_id);
                    }
                    inserted.push(Some(db_id));
                    // The symbol row is freshly inserted (the file's prior
                    // symbols, and their cascade-deleted heritage rows, were
                    // removed above), so only new heritage entries are written.
                    crate::repositories::symbol_heritage::insert_symbol_heritage(
                        conn,
                        db_id,
                        sym.metadata.as_ref(),
                    )?;
                } else {
                    inserted.push(None);
                }
            }
        }

        // Re-link retained symbol nodes, drop nodes of removed symbols (their
        // edges cascade). Also refresh outgoing symbol edges for this file:
        // they are re-resolved by the indexer after persistence.
        if !old_nodes.is_empty() {
            let mut update_node = conn
                .prepare_cached("UPDATE nodes SET ref_id = ?1 WHERE id = ?2")
                .map_err(TraceError::db)?;
            let mut delete_node = conn
                .prepare_cached("DELETE FROM nodes WHERE id = ?1")
                .map_err(TraceError::db)?;
            for (node_id, symbol_id) in old_nodes {
                match fresh_ids.get(&symbol_id) {
                    Some(new_id) => {
                        update_node
                            .execute(params![new_id, node_id])
                            .map_err(TraceError::db)?;
                    }
                    None => {
                        delete_node.execute([node_id]).map_err(TraceError::db)?;
                    }
                }
            }
        }
        delete_symbol_outgoing_edges(conn, file_id)?;

        Ok(PersistedFile {
            file_id,
            symbol_db_ids: inserted.into_iter().flatten().collect(),
        })
    }

    /// Remove outgoing edges of the file's unified node (used before
    /// re-resolving `imports` edges for a re-indexed file).
    pub fn clear_file_outgoing_edges(&self, file_path: &str) -> Result<usize> {
        let changed = crate::repositories::execute_cached(
            &self.conn,
            "DELETE FROM edges WHERE source_node_id IN ( \
               SELECT n.id FROM nodes n JOIN files f ON f.id = n.ref_id \
               WHERE n.node_type = 'file' AND f.path = ?1)",
            [file_path],
        )?;
        if changed > 0 {
            self.invalidate_pagerank_cache();
        }
        Ok(changed)
    }

    /// Delete a file and everything it owns from the index: its symbols, the
    /// unified node rows for those symbols and for the file itself (incident
    /// edges cascade via `ON DELETE CASCADE` with `foreign_keys=ON`), then the
    /// file row. Returns `false` when the path is not indexed.
    pub fn delete_file(&self, path: &str) -> Result<bool> {
        let file_id: Option<i64> = self
            .conn
            .query_row("SELECT id FROM files WHERE path = ?1", [path], |row| {
                row.get(0)
            })
            .optional()
            .map_err(TraceError::db)?;
        match file_id {
            Some(file_id) => self.delete_file_by_id(file_id),
            None => Ok(false),
        }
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
                .prepare_cached(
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
            .prepare_cached("SELECT symbol_id, name FROM symbols")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    // ── Symbols ──────────────────────────────────────────────────────────

    /// Upsert one symbol preserving its row id on `symbol_id` conflict, create
    /// its unified node and refresh materialized `symbol_heritage` rows.
    pub fn insert_symbol<S: Into<RawSymbol>>(&self, file_id: i64, sym: S) -> Result<i64> {
        let sym = sym.into();
        insert_symbol_conn(&self.conn, file_id, &sym, None, true)
    }

    /// Batch-insert symbols in one transaction, bulk-creating symbol nodes and
    /// materializing heritage rows like TS `insertSymbols`.
    pub fn insert_symbols<S>(
        &self,
        file_id: i64,
        symbols: impl IntoIterator<Item = S>,
    ) -> Result<Vec<i64>>
    where
        S: Into<RawSymbol>,
    {
        let converted: Vec<RawSymbol> = symbols.into_iter().map(Into::into).collect();
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let mut parent_map: HashMap<String, i64> = HashMap::new();

        let parent_ids: Vec<String> = converted
            .iter()
            .filter_map(|s| s.parent_symbol_id.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for chunk in parent_ids.chunks(900) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql =
                format!("SELECT symbol_id, id FROM symbols WHERE symbol_id IN ({placeholders})");
            let mut stmt = tx.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let (symbol_id, id) = row.map_err(TraceError::db)?;
                parent_map.insert(symbol_id, id);
            }
        }

        let mut ids: Vec<i64> = Vec::with_capacity(converted.len());
        for sym in &converted {
            let mut parent_override: Option<Option<i64>> = None;
            if let Some(parent_symbol_id) = &sym.parent_symbol_id {
                let mut parent_id = parent_map.get(parent_symbol_id).copied();
                if parent_id.is_none() {
                    if let Some(idx) = converted
                        .iter()
                        .position(|s| s.symbol_id.as_deref() == Some(parent_symbol_id.as_str()))
                    {
                        if idx < ids.len() {
                            parent_id = Some(ids[idx]);
                        }
                    }
                }
                parent_override = Some(parent_id);
            }
            let id = insert_symbol_conn(&tx, file_id, sym, parent_override, false)?;
            ids.push(id);
            if let Some(symbol_id) = &sym.symbol_id {
                parent_map.insert(symbol_id.clone(), id);
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO nodes (node_type, ref_id) \
             SELECT 'symbol', id FROM symbols WHERE file_id = ?1",
            [file_id],
        )
        .map_err(TraceError::db)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(ids)
    }

    pub fn delete_symbols_by_file(&self, file_id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        delete_symbols_by_file_conn(&tx, file_id)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(())
    }

    pub fn get_symbol_by_symbol_id(&self, symbol_id: &str) -> Result<Option<SymbolRow>> {
        let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id = ?1");
        query_row_cached(&self.conn, &sql, [symbol_id], |row| {
            map_symbol_offset(row, 0)
        })
        .optional()
        .map_err(TraceError::db)
    }

    /// Alias matching TS `Store.getSymbolBySymbolId`.
    pub fn get_symbol_by_symbol_id_alias(&self, symbol_id: &str) -> Result<Option<SymbolRow>> {
        self.get_symbol_by_symbol_id(symbol_id)
    }

    pub fn find_symbols_by_fqn(&self, fqn: &str) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.fqn = ?1 \
             ORDER BY s.file_id, s.line_start, s.id"
        );
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([fqn], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn get_symbol_by_fqn(&self, fqn: &str) -> Result<Option<SymbolRow>> {
        let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.fqn = ?1 LIMIT 1");
        query_row_cached(&self.conn, &sql, [fqn], |row| map_symbol_offset(row, 0))
            .optional()
            .map_err(TraceError::db)
    }

    /// Symbols of a file ordered by `byte_start` ascending, mirroring TS
    /// `SymbolRepository.getSymbolsByFileId` / `get_outline` ordering.
    pub fn get_symbols_by_file(&self, file_id: i64) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id = ?1 \
             ORDER BY s.byte_start, s.id"
        );
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_id], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    /// Legacy outline ordering by line_start (used where line ordering is the
    /// explicit contract).
    pub fn get_symbols_by_file_ordered_by_line(&self, file_id: i64) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id = ?1 \
             ORDER BY (s.line_start IS NULL), s.line_start, s.id"
        );
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_id], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn get_symbols_by_file_ids(&self, file_ids: &[i64]) -> Result<Vec<SymbolRow>> {
        if file_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for chunk in file_ids.chunks(900) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id IN ({placeholders}) \
                 ORDER BY s.file_id, s.byte_start"
            );
            let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    map_symbol_offset(row, 0)
                })
                .map_err(TraceError::db)?;
            out.extend(collect_rows(rows)?);
        }
        Ok(out)
    }

    pub fn get_symbol_by_name(&self, name: &str, kind: Option<&str>) -> Result<Option<SymbolRow>> {
        let (sql, values): (String, Vec<String>) = match kind {
            Some(kind) => (
                format!(
                    "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.name = ?1 AND s.kind = ?2 LIMIT 1"
                ),
                vec![name.to_string(), kind.to_string()],
            ),
            None => (
                format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.name = ?1 LIMIT 1"),
                vec![name.to_string()],
            ),
        };
        self.conn
            .query_row(&sql, params_from_iter(values.iter()), |row| {
                map_symbol_offset(row, 0)
            })
            .optional()
            .map_err(TraceError::db)
    }

    pub fn find_symbols_by_name(&self, name: &str, limit: i64) -> Result<Vec<SymbolRow>> {
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.name = ?1 \
             ORDER BY s.symbol_id LIMIT ?2"
        );
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params![name, limit], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn get_symbol_children(&self, parent_id: i64) -> Result<Vec<SymbolRow>> {
        let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.parent_id = ?1");
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([parent_id], |row| map_symbol_offset(row, 0))
            .map_err(TraceError::db)?;
        collect_rows(rows)
    }

    pub fn update_symbol_summary(&self, symbol_id: i64, summary: &str) -> Result<()> {
        self.conn
            .execute(
                "UPDATE symbols SET summary = ?1 WHERE id = ?2",
                params![summary, symbol_id],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }

    // ── Edges ────────────────────────────────────────────────────────────

    /// Insert a single edge (idempotent: duplicate `(src, dst, type)` ignored).
    pub fn insert_edge(&self, edge: &EdgeSpec) -> Result<bool> {
        let mut writer = EdgeWriter::new(&self.conn)?;
        let mut edge_types = HashMap::new();
        let inserted = writer.insert(edge, &mut edge_types)?;
        if inserted {
            self.invalidate_pagerank_cache();
        }
        Ok(inserted)
    }

    /// Insert many edges in one transaction, returning the number newly added.
    pub fn insert_edges(&self, edges: &[EdgeSpec]) -> Result<usize> {
        if edges.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let mut inserted = 0usize;
        // Statements are prepared once for the whole batch and edge types are
        // resolved once per name (`calls`, `imports`, ...).
        let mut writer = EdgeWriter::new(&tx)?;
        let mut edge_types: HashMap<String, i64> = HashMap::new();
        for edge in edges {
            if writer.insert(edge, &mut edge_types)? {
                inserted += 1;
            }
        }
        drop(writer);
        tx.commit().map_err(TraceError::db)?;
        if inserted > 0 {
            self.invalidate_pagerank_cache();
        }
        Ok(inserted)
    }

    pub fn edge_counts_by_type(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare_cached(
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

    // ── Graph helpers used by entity repositories ──────────────────────

    pub fn create_node(&self, node_type: &str, ref_id: i64) -> Result<i64> {
        crate::repositories::create_node(&self.conn, node_type, ref_id)
    }

    pub fn get_node_id(&self, node_type: &str, ref_id: i64) -> Result<Option<i64>> {
        crate::repositories::get_node_id(&self.conn, node_type, ref_id)
    }

    // ── Repo metadata ───────────────────────────────────────────────────

    pub fn get_repo_metadata(&self, key: &str) -> Result<Option<String>> {
        query_row_cached(
            &self.conn,
            "SELECT value FROM repo_metadata WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .map_err(TraceError::db)
    }

    pub fn set_repo_metadata(&self, key: &str, value: &str) -> Result<()> {
        crate::repositories::execute_cached(
            &self.conn,
            "INSERT OR REPLACE INTO repo_metadata (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_repo_metadata(&self, key: &str) -> Result<()> {
        crate::repositories::execute_cached(
            &self.conn,
            "DELETE FROM repo_metadata WHERE key = ?1",
            [key],
        )?;
        Ok(())
    }

    // ── FTS maintenance (TRA-1541 bulk toggle / rebuild) ────────────────

    /// Drop both FTS trigger families for bulk inserts.
    pub fn disable_fts5_triggers(&self) -> Result<()> {
        schema::disable_fts5_triggers(&self.conn)
    }

    /// Rebuild both FTS index families from `symbols` and re-arm triggers.
    pub fn enable_fts5_triggers(&self) -> Result<()> {
        schema::enable_fts5_triggers(&self.conn)
    }

    /// Idempotently repair triggers without an expensive rebuild.
    pub fn ensure_fts5_triggers(&self) -> Result<()> {
        schema::ensure_fts5_triggers(&self.conn)
    }

    /// Whether a batch of candidates should use the bulk FTS path
    /// (`candidates > FTS_REBUILD_THRESHOLD = 500`).
    pub fn should_use_bulk_fts(candidate_count: usize) -> bool {
        candidate_count > FTS_REBUILD_THRESHOLD
    }

    /// Repair a prior crashed bulk run: if `repo_metadata.fts_rebuild_pending`
    /// is `'1'`, rebuild both FTS indexes, re-arm triggers and clear the marker.
    pub fn repair_pending_fts_rebuild(&self) -> Result<bool> {
        if self.get_repo_metadata(FTS_REBUILD_PENDING_KEY)?.as_deref() != Some("1") {
            return Ok(false);
        }
        schema::enable_fts5_triggers(&self.conn)?;
        self.delete_repo_metadata(FTS_REBUILD_PENDING_KEY)?;
        Ok(true)
    }

    /// Run `f` with FTS triggers disabled and the pending marker set inside one
    /// encompassing write transaction, then rebuild both indexes, re-arm
    /// triggers and clear the marker before committing.
    ///
    /// Readers on other connections keep seeing the previous consistent
    /// snapshot (symbols + FTS postings + triggers together) until the final
    /// commit, and the transaction is unwind-safe: a panic still finalizes the
    /// FTS indexes/triggers and clears the marker before the panic resumes
    /// (rolling back instead if finalization failed).
    pub fn with_bulk_fts<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        let owns_transaction = self.conn.is_autocommit();
        let tx = if owns_transaction {
            Some(
                rusqlite::Transaction::new_unchecked(
                    &self.conn,
                    rusqlite::TransactionBehavior::Immediate,
                )
                .map_err(TraceError::db)?,
            )
        } else {
            None
        };

        let setup = self
            .set_repo_metadata(FTS_REBUILD_PENDING_KEY, "1")
            .and_then(|_| schema::disable_fts5_triggers(&self.conn));
        setup?;

        let outcome = catch_unwind(AssertUnwindSafe(|| f(self)));
        // Always rebuild both FTS families from the in-transaction symbol
        // state, re-arm triggers and clear the marker.
        let finalize = schema::enable_fts5_triggers(&self.conn)
            .and_then(|_| self.delete_repo_metadata(FTS_REBUILD_PENDING_KEY));

        match outcome {
            Ok(Ok(value)) => {
                finalize?;
                if let Some(tx) = tx {
                    tx.commit().map_err(TraceError::db)?;
                }
                Ok(value)
            }
            Ok(Err(err)) => {
                let committed = match tx {
                    Some(tx) => tx.commit().map_err(TraceError::db),
                    None => Ok(()),
                };
                match (committed, finalize) {
                    (Err(commit_err), _) => Err(commit_err),
                    (Ok(()), Ok(())) => Err(err),
                    (Ok(()), Err(finalize_err)) => Err(TraceError::Db(format!(
                        "{err}; additionally failed to restore FTS triggers: {finalize_err}"
                    ))),
                }
            }
            Err(payload) => {
                if let Some(tx) = tx {
                    if finalize.is_ok() {
                        let _ = tx.commit();
                    } else {
                        drop(tx);
                    }
                }
                resume_unwind(payload);
            }
        }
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

    /// FTS5 branch used by [`Store::search_symbols`]: BM25 over
    /// `symbols_fts` for pre-tokenized `tokens` with optional filters.
    pub fn search_fts(
        &self,
        tokens: &[String],
        filter: &SearchFilter,
        limit: usize,
        offset: usize,
    ) -> Result<SearchOutcome> {
        let mut match_expr = String::new();
        for (i, t) in tokens.iter().enumerate() {
            if i > 0 {
                match_expr.push_str(" OR ");
            }
            match_expr.push('"');
            for ch in t.chars() {
                if ch == '"' {
                    match_expr.push('"');
                }
                match_expr.push(ch);
            }
            match_expr.push('"');
        }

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

        let mut count_from = String::from("symbols_fts");
        if where_sql != "symbols_fts MATCH ?" {
            count_from.push_str(" JOIN symbols s ON s.id = symbols_fts.rowid");
            if filter.language.is_some() || filter.file_pattern.is_some() {
                count_from.push_str(" JOIN files f ON f.id = s.file_id");
            }
        }
        let total_sql = format!("SELECT COUNT(*) FROM {count_from} WHERE {where_sql}");
        let total: i64 = query_row_cached(
            &self.conn,
            &total_sql,
            params_from_iter(values.iter()),
            |row| row.get(0),
        )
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
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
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

    /// `LIKE` fallback branch used by [`Store::search_symbols`] when FTS5 has
    /// no hits (and for substring queries FTS tokenization cannot match).
    pub fn search_like(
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

        // Fetch only the columns needed to score and order candidates; the
        // full symbol/file rows are loaded for the requested page afterwards.
        let sql = format!(
            "SELECT s.id, s.name, s.fqn, s.signature FROM symbols s \
             JOIN files f ON f.id = s.file_id WHERE {where_sql} LIMIT 5000"
        );
        let mut stmt = self.conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(TraceError::db)?;

        struct LikeCandidate {
            id: i64,
            name_lower: String,
            score: f64,
        }

        let query_lower = query.trim().to_ascii_lowercase();
        let mut candidates: Vec<LikeCandidate> = Vec::new();
        for row in rows {
            let (id, mut name_lower, fqn, signature) = row.map_err(TraceError::db)?;
            name_lower.make_ascii_lowercase();
            let score = like_score_lower(
                &name_lower,
                fqn.as_deref(),
                signature.as_deref(),
                &query_lower,
            );
            candidates.push(LikeCandidate {
                id,
                name_lower,
                score,
            });
        }
        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.name_lower.cmp(&b.name_lower))
                .then_with(|| a.id.cmp(&b.id))
        });
        let total = candidates.len();
        let page: Vec<(i64, f64)> = candidates
            .iter()
            .skip(offset)
            .take(limit)
            .map(|c| (c.id, c.score))
            .collect();
        if page.is_empty() {
            return Ok(SearchOutcome {
                hits: Vec::new(),
                total,
            });
        }
        let page_ids: Vec<i64> = page.iter().map(|(id, _)| *id).collect();
        let mut symbol_map = crate::search::get_symbols_by_ids(&self.conn, &page_ids)?;
        let mut file_ids: Vec<i64> = Vec::new();
        let mut seen_files = HashSet::new();
        for (id, _) in &page {
            if let Some(symbol) = symbol_map.get(id) {
                if seen_files.insert(symbol.file_id) {
                    file_ids.push(symbol.file_id);
                }
            }
        }
        let file_map = crate::search::get_files_by_ids(&self.conn, &file_ids)?;
        let mut hits = Vec::with_capacity(page.len());
        for (id, score) in page {
            let Some(symbol) = symbol_map.remove(&id) else {
                continue;
            };
            let Some(file) = file_map.get(&symbol.file_id) else {
                continue;
            };
            hits.push(SearchHit {
                symbol,
                file: file.clone(),
                score,
            });
        }
        Ok(SearchOutcome { hits, total })
    }

    // ── PageRank cache ──────────────────────────────────────────────────

    /// Edge-count and cross-connection-validated PageRank result for the
    /// current graph. Mirrors TS `computePageRank`'s per-Database cache
    /// (validated by an unfiltered `COUNT(*) FROM edges`), additionally keyed
    /// by `iterations`/`damping` and `PRAGMA data_version` so a commit from
    /// another connection (for example an in-process `reindex` or
    /// `register_edit` opening its own Store) invalidates this memo even when
    /// the total edge count is unchanged.
    pub fn cached_pagerank(
        &self,
        iterations: usize,
        damping: f64,
    ) -> Result<Arc<HashMap<i64, f64>>> {
        let edge_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM edges", [], |row| row.get(0))
            .map_err(TraceError::db)?;
        let data_version: i64 = self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(TraceError::db)?;
        if let Some(entry) = self.pagerank_cache.borrow().as_ref() {
            if entry.edge_count == edge_count
                && entry.data_version == data_version
                && entry.iterations == iterations
                && entry.damping_bits == damping.to_bits()
            {
                return Ok(Arc::clone(&entry.scores));
            }
        }
        let computed = crate::search::compute_pagerank(&self.conn, iterations, damping)?;
        let scores = Arc::new(computed);
        *self.pagerank_cache.borrow_mut() = Some(PageRankCacheEntry {
            edge_count,
            data_version,
            iterations,
            damping_bits: damping.to_bits(),
            scores: Arc::clone(&scores),
        });
        Ok(scores)
    }

    /// Drop the PageRank memo after edge mutations.
    pub fn invalidate_pagerank_cache(&self) {
        *self.pagerank_cache.borrow_mut() = None;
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

    /// Rebuild both FTS5 index families from the `symbols` content table and
    /// re-arm sync triggers.
    pub fn rebuild_fts(&self) -> Result<()> {
        schema::enable_fts5_triggers(&self.conn)
    }

    /// `ANALYZE` the database (post-bulk maintenance).
    pub fn analyze(&self) -> Result<()> {
        self.conn.execute_batch("ANALYZE;").map_err(TraceError::db)
    }

    /// Truncate the WAL after bulk loading.
    pub fn checkpoint_truncate(&self) -> Result<()> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .map_err(TraceError::db)
    }
}

// ── Free helpers ──────────────────────────────────────────────────────────

struct ExistingSymbolRow {
    id: i64,
    name: String,
    kind: String,
    fqn: Option<String>,
    signature: Option<String>,
    parent_id: Option<i64>,
}

fn delete_symbol_outgoing_edges(conn: &Connection, file_id: i64) -> Result<()> {
    let mut stmt = conn
        .prepare_cached(
            "DELETE FROM edges WHERE source_node_id IN ( \
               SELECT n.id FROM nodes n JOIN symbols s ON s.id = n.ref_id \
               WHERE n.node_type = 'symbol' AND s.file_id = ?1)",
        )
        .map_err(TraceError::db)?;
    stmt.execute([file_id]).map_err(TraceError::db)?;
    Ok(())
}

fn symbol_byte_span(
    sym: &ExtractedSymbol,
    offset_map: &Option<HashMap<usize, usize>>,
) -> (i64, i64) {
    match offset_map {
        Some(map) => (
            *map.get(&sym.byte_start).unwrap_or(&sym.byte_start) as i64,
            *map.get(&sym.byte_end).unwrap_or(&sym.byte_end) as i64,
        ),
        None => (sym.byte_start as i64, sym.byte_end as i64),
    }
}

/// In-place update for a re-persisted file whose symbols are structurally
/// identical. Returns `None` whenever the full delete+reinsert path must run
/// (different symbol set, changed heritage, or cascade-dependent rows exist)
/// so the observable outcome is identical to that path.
fn try_fast_symbol_update(
    conn: &Connection,
    file_id: i64,
    extracted: &ExtractedFile,
    offset_map: &Option<HashMap<usize, usize>>,
) -> Result<Option<PersistedFile>> {
    if extracted.symbols.is_empty() {
        return Ok(None);
    }
    let existing_count: i64 = {
        let mut stmt = conn
            .prepare_cached("SELECT COUNT(*) FROM symbols WHERE file_id = ?1")
            .map_err(TraceError::db)?;
        stmt.query_row([file_id], |row| row.get(0))
            .map_err(TraceError::db)?
    };
    if existing_count as usize != extracted.symbols.len() {
        return Ok(None);
    }

    let mut existing: HashMap<String, ExistingSymbolRow> =
        HashMap::with_capacity(extracted.symbols.len());
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, symbol_id, name, kind, fqn, signature, parent_id \
                 FROM symbols WHERE file_id = ?1",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    ExistingSymbolRow {
                        id: 0,
                        name: row.get(2)?,
                        kind: row.get(3)?,
                        fqn: row.get(4)?,
                        signature: row.get(5)?,
                        parent_id: row.get(6)?,
                    },
                ))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (id, symbol_id, mut old) = row.map_err(TraceError::db)?;
            old.id = id;
            if existing.insert(symbol_id, old).is_some() {
                return Ok(None);
            }
        }
    }

    let mut new_heritage: Vec<(String, String, String)> = Vec::new();
    for sym in &extracted.symbols {
        for entry in extract_heritage_entries(sym.metadata.as_ref()) {
            new_heritage.push((sym.symbol_id.clone(), entry.parent_name, entry.kind));
        }
    }
    new_heritage.sort();

    let mut ids: Vec<i64> = Vec::with_capacity(extracted.symbols.len());
    for (idx, sym) in extracted.symbols.iter().enumerate() {
        let Some(old) = existing.remove(&sym.symbol_id) else {
            return Ok(None);
        };
        if old.name != sym.name
            || old.kind != sym.kind
            || old.fqn != sym.fqn
            || old.signature != sym.signature
        {
            return Ok(None);
        }
        let expected_parent = sym
            .parent_index
            .filter(|p| *p < idx)
            .and_then(|p| ids.get(p).copied());
        if old.parent_id != expected_parent {
            return Ok(None);
        }
        ids.push(old.id);
    }
    if !existing.is_empty() {
        return Ok(None);
    }

    let mut old_heritage: Vec<(String, String, String)> = Vec::new();
    {
        let mut stmt = conn
            .prepare_cached(
                "SELECT s.symbol_id, h.parent_name, h.kind FROM symbol_heritage h \
                 JOIN symbols s ON s.id = h.symbol_id WHERE s.file_id = ?1",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            old_heritage.push(row.map_err(TraceError::db)?);
        }
    }
    old_heritage.sort();
    if old_heritage != new_heritage {
        return Ok(None);
    }

    // The full path deletes symbol rows, cascading these dependent tables.
    // Only take the fast path when that cascade would be a no-op.
    let dependents: i64 = {
        let mut stmt = conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM symbol_embeddings \
                    WHERE symbol_id IN (SELECT id FROM symbols WHERE file_id = ?1)) \
                 OR EXISTS(SELECT 1 FROM symbol_domains \
                    WHERE symbol_id IN (SELECT id FROM symbols WHERE file_id = ?1))",
            )
            .map_err(TraceError::db)?;
        stmt.query_row([file_id], |row| row.get(0))
            .map_err(TraceError::db)?
    };
    if dependents != 0 {
        return Ok(None);
    }

    let mut update = conn
        .prepare_cached(
            "UPDATE symbols SET byte_start = ?1, byte_end = ?2, line_start = ?3, \
             line_end = ?4, cyclomatic = ?5, max_nesting = ?6, param_count = ?7, \
             metadata = ?8, summary = NULL WHERE id = ?9",
        )
        .map_err(TraceError::db)?;
    for (sym, id) in extracted.symbols.iter().zip(ids.iter().copied()) {
        let (start, end) = symbol_byte_span(sym, offset_map);
        let metadata = sym.metadata.as_ref().map(|value| value.to_string());
        let cyclomatic = metadata_i64(sym.metadata.as_ref(), "cyclomatic");
        let max_nesting = metadata_i64(sym.metadata.as_ref(), "max_nesting");
        let param_count = metadata_i64(sym.metadata.as_ref(), "param_count");
        update
            .execute(params![
                start,
                end,
                sym.line_start,
                sym.line_end,
                cyclomatic,
                max_nesting,
                param_count,
                metadata,
                id,
            ])
            .map_err(TraceError::db)?;
    }

    Ok(Some(PersistedFile {
        file_id,
        symbol_db_ids: ids,
    }))
}

fn insert_symbol_conn(
    conn: &Connection,
    file_id: i64,
    sym: &RawSymbol,
    parent_override: Option<Option<i64>>,
    create_node: bool,
) -> Result<i64> {
    let symbol_id = sym
        .symbol_id
        .clone()
        .unwrap_or_else(|| format!("file:{file_id}::{}#{}", sym.name, sym.kind));

    let (raw_parent_id, parent_validated) = match parent_override {
        Some(parent) => (parent, false),
        None => {
            if let Some(parent_id) = sym.parent_id {
                (parent_exists(conn, parent_id)?.then_some(parent_id), true)
            } else if let Some(parent_symbol_id) = &sym.parent_symbol_id {
                let mut stmt = conn
                    .prepare_cached("SELECT id FROM symbols WHERE symbol_id = ?1")
                    .map_err(TraceError::db)?;
                let id: Option<i64> = stmt
                    .query_row([parent_symbol_id], |row| row.get(0))
                    .optional()
                    .map_err(TraceError::db)?;
                (id, true)
            } else {
                (None, true)
            }
        }
    };
    // TRA-2551: never keep a dangling parent FK.
    let parent_id = match raw_parent_id {
        Some(id) if parent_validated || parent_exists(conn, id)? => Some(id),
        _ => None,
    };

    let metadata = sym.metadata.as_ref().map(|value| value.to_string());
    let cyclomatic = sym
        .cyclomatic
        .or_else(|| metadata_i64(sym.metadata.as_ref(), "cyclomatic"));
    let max_nesting = sym
        .max_nesting
        .or_else(|| metadata_i64(sym.metadata.as_ref(), "max_nesting"));
    let param_count = sym
        .param_count
        .or_else(|| metadata_i64(sym.metadata.as_ref(), "param_count"));

    let row_id: i64 = {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO symbols (file_id, symbol_id, name, kind, fqn, parent_id, signature, \
                 byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                 param_count) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
                 ON CONFLICT(symbol_id) DO UPDATE SET \
                   file_id = excluded.file_id, name = excluded.name, kind = excluded.kind, \
                   fqn = excluded.fqn, parent_id = excluded.parent_id, \
                   signature = excluded.signature, byte_start = excluded.byte_start, \
                   byte_end = excluded.byte_end, line_start = excluded.line_start, \
                   line_end = excluded.line_end, metadata = excluded.metadata, \
                   cyclomatic = excluded.cyclomatic, max_nesting = excluded.max_nesting, \
                   param_count = excluded.param_count \
                 RETURNING id",
            )
            .map_err(|e| TraceError::Db(format!("insertSymbol {symbol_id}: {e}")))?;
        stmt.query_row(
            params![
                file_id,
                symbol_id,
                sym.name,
                sym.kind,
                sym.fqn,
                parent_id,
                sym.signature,
                sym.byte_start.unwrap_or(0),
                sym.byte_end.unwrap_or(0),
                sym.line_start,
                sym.line_end,
                metadata,
                cyclomatic,
                max_nesting,
                param_count,
            ],
            |row| row.get(0),
        )
        .map_err(|e| TraceError::Db(format!("insertSymbol {symbol_id}: {e}")))?
    };

    if create_node {
        let _ = crate::repositories::create_node(conn, "symbol", row_id)?;
    }
    sync_symbol_heritage(conn, row_id, sym.metadata.as_ref())?;
    Ok(row_id)
}

fn parent_exists(conn: &Connection, id: i64) -> Result<bool> {
    let mut stmt = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM symbols WHERE id = ?1)")
        .map_err(TraceError::db)?;
    let exists: i64 = stmt
        .query_row([id], |row| row.get(0))
        .map_err(TraceError::db)?;
    Ok(exists != 0)
}

fn delete_symbols_by_file_conn(conn: &Connection, file_id: i64) -> Result<()> {
    let doomed: Vec<i64> = {
        let mut stmt = conn
            .prepare_cached("SELECT id FROM symbols WHERE file_id = ?1")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_id], |row| row.get(0))
            .map_err(TraceError::db)?;
        collect_rows(rows)?
    };
    {
        let mut stmt = conn
            .prepare_cached(
                "DELETE FROM nodes WHERE node_type = 'symbol' \
                 AND ref_id IN (SELECT id FROM symbols WHERE file_id = ?1)",
            )
            .map_err(TraceError::db)?;
        stmt.execute([file_id]).map_err(TraceError::db)?;
    }
    {
        let mut stmt = conn
            .prepare_cached("DELETE FROM symbols WHERE file_id = ?1")
            .map_err(TraceError::db)?;
        stmt.execute([file_id]).map_err(TraceError::db)?;
    }
    // GH#1447: best-effort vec0 accelerator cleanup (extension/table optional).
    if !doomed.is_empty() && table_exists(conn, "vec_symbol_embeddings")? {
        let _ = (|| -> rusqlite::Result<()> {
            for chunk in doomed.chunks(900) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let sql = format!(
                    "DELETE FROM vec_symbol_embeddings WHERE symbol_id IN ({placeholders})"
                );
                conn.execute(&sql, params_from_iter(chunk.iter()))?;
            }
            Ok(())
        })();
    }
    Ok(())
}

fn strip_leading_dot_or_slash(path: &str) -> &str {
    // Mirrors TS `path.replace(/^\.?\//, '')`.
    if let Some(rest) = path.strip_prefix("./") {
        rest
    } else if let Some(rest) = path.strip_prefix('/') {
        rest
    } else {
        path
    }
}

fn is_absolute_path_like(path: &str) -> bool {
    // Mirrors TS `isAbsolutePathLike`: /^([A-Za-z]:)?[\\/]/.
    let bytes = path.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if matches!(bytes[0], b'/' | b'\\') {
        return true;
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

fn collect_rows<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Single-row query through the prepared-statement cache.
fn query_row_cached<T, P, F>(conn: &Connection, sql: &str, params: P, f: F) -> rusqlite::Result<T>
where
    P: rusqlite::Params,
    F: FnOnce(&Row<'_>) -> rusqlite::Result<T>,
{
    let mut stmt = conn.prepare_cached(sql)?;
    stmt.query_row(params, f)
}

pub(crate) fn map_symbol_offset(row: &Row<'_>, o: usize) -> rusqlite::Result<SymbolRow> {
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

pub(crate) fn map_file_offset(row: &Row<'_>, o: usize) -> rusqlite::Result<FileRow> {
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

/// Prepared statements reused for every edge in an `insert_edges` batch.
struct EdgeWriter<'conn> {
    symbol_node: rusqlite::CachedStatement<'conn>,
    file_node: rusqlite::CachedStatement<'conn>,
    insert_node: rusqlite::CachedStatement<'conn>,
    select_node: rusqlite::CachedStatement<'conn>,
    edge_type_select: rusqlite::CachedStatement<'conn>,
    edge_type_insert: rusqlite::CachedStatement<'conn>,
    insert_stmt: rusqlite::CachedStatement<'conn>,
}

impl<'conn> EdgeWriter<'conn> {
    fn new(conn: &'conn Connection) -> Result<Self> {
        let prep = |sql: &str| conn.prepare_cached(sql).map_err(TraceError::db);
        Ok(Self {
            symbol_node: prep(
                "SELECT s.id, n.id FROM symbols s \
                 LEFT JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id \
                 WHERE s.symbol_id = ?1 LIMIT 1",
            )?,
            file_node: prep(
                "SELECT f.id, n.id FROM files f \
                 LEFT JOIN nodes n ON n.node_type = 'file' AND n.ref_id = f.id \
                 WHERE f.path = ?1 LIMIT 1",
            )?,
            insert_node: prep("INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)")?,
            select_node: prep("SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2")?,
            edge_type_select: prep("SELECT id FROM edge_types WHERE name = ?1")?,
            edge_type_insert: prep(
                "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
                 VALUES (?1, 'core', 1, NULL)",
            )?,
            insert_stmt: prep(
                "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, \
                 resolved, metadata, is_cross_ws, resolution_tier, confidence) \
                 VALUES (?1, ?2, ?3, 1, ?4, 0, ?5, ?6)",
            )?,
        })
    }

    fn node_id(&mut self, node: &NodeRef) -> Result<i64> {
        let (node_type, ref_id, existing_node) = match node {
            NodeRef::Symbol(symbol_id) => {
                let row: Option<(i64, Option<i64>)> = self
                    .symbol_node
                    .query_row([symbol_id], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .map_err(TraceError::db)?;
                let (ref_id, existing) =
                    row.ok_or_else(|| TraceError::NotFound(format!("symbol {symbol_id}")))?;
                ("symbol", ref_id, existing)
            }
            NodeRef::File(path) => {
                let row: Option<(i64, Option<i64>)> = self
                    .file_node
                    .query_row([path], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .map_err(TraceError::db)?;
                let (ref_id, existing) =
                    row.ok_or_else(|| TraceError::NotFound(format!("file {path}")))?;
                ("file", ref_id, existing)
            }
        };
        if let Some(id) = existing_node {
            return Ok(id);
        }
        self.insert_node
            .execute(params![node_type, ref_id])
            .map_err(TraceError::db)?;
        self.select_node
            .query_row(params![node_type, ref_id], |row| row.get(0))
            .map_err(TraceError::db)
    }

    fn edge_type_id(&mut self, name: &str, edge_types: &mut HashMap<String, i64>) -> Result<i64> {
        if let Some(id) = edge_types.get(name) {
            return Ok(*id);
        }
        let existing: Option<i64> = self
            .edge_type_select
            .query_row([name], |row| row.get(0))
            .optional()
            .map_err(TraceError::db)?;
        let id = match existing {
            Some(id) => id,
            None => {
                self.edge_type_insert
                    .execute([name])
                    .map_err(TraceError::db)?;
                self.edge_type_select
                    .query_row([name], |row| row.get(0))
                    .map_err(TraceError::db)?
            }
        };
        edge_types.insert(name.to_string(), id);
        Ok(id)
    }

    fn insert(&mut self, edge: &EdgeSpec, edge_types: &mut HashMap<String, i64>) -> Result<bool> {
        let source_id = self.node_id(&edge.source)?;
        let target_id = self.node_id(&edge.target)?;
        let type_id = self.edge_type_id(&edge.edge_type, edge_types)?;
        let confidence = edge.confidence.unwrap_or(0.95);
        let changed = self
            .insert_stmt
            .execute(params![
                source_id,
                target_id,
                type_id,
                edge.metadata,
                edge.resolution_tier,
                confidence
            ])
            .map_err(TraceError::db)?;
        Ok(changed > 0)
    }
}

fn tokenize_query(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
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

pub(crate) fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Superset range bounds for an ASCII prefix matched case-insensitively (the
/// default `LIKE` behavior). Returns `(lower, upper)` such that every string
/// whose first `prefix.len()` bytes equal `prefix` under ASCII case folding
/// lies in `[lower, upper)`, or `None` when the prefix needs the plain scan.
fn like_prefix_range_bounds(prefix: &str) -> Option<(String, String)> {
    if prefix.is_empty() || !prefix.is_ascii() {
        return None;
    }
    let last = *prefix.as_bytes().last()?;
    if last >= 0x7F {
        return None;
    }
    let lower_bound = prefix.to_ascii_uppercase();
    let mut lower = prefix.as_bytes().to_vec();
    lower.make_ascii_lowercase();
    let mut upper = lower;
    *upper.last_mut()? += 1;
    let upper_bound = String::from_utf8(upper).ok()?;
    Some((lower_bound, upper_bound))
}

/// Allocation-free ASCII case-insensitive substring test equivalent to
/// `haystack.to_ascii_lowercase().contains(needle_lower)`.
fn contains_ascii_lower(haystack: &str, needle_lower: &str) -> bool {
    let needle = needle_lower.as_bytes();
    if needle.is_empty() {
        return true;
    }
    let hay = haystack.as_bytes();
    if needle.len() > hay.len() {
        return false;
    }
    let first = needle[0];
    let first_upper = first.to_ascii_uppercase();
    let last_start = hay.len() - needle.len();
    let mut start = 0;
    while start <= last_start {
        let byte = hay[start];
        if (byte == first || byte == first_upper)
            && hay[start..start + needle.len()].eq_ignore_ascii_case(needle)
        {
            return true;
        }
        start += 1;
    }
    false
}

fn like_score_lower(
    name_lower: &str,
    fqn: Option<&str>,
    signature: Option<&str>,
    query_lower: &str,
) -> f64 {
    if name_lower == query_lower {
        return 10.0;
    }
    if name_lower.starts_with(query_lower) {
        return 6.0;
    }
    if name_lower.contains(query_lower) {
        return 4.0;
    }
    if fqn.is_some_and(|fqn| contains_ascii_lower(fqn, query_lower)) {
        return 2.5;
    }
    if signature.is_some_and(|signature| contains_ascii_lower(signature, query_lower)) {
        return 1.5;
    }
    0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_i64_reads_numbers() {
        let value = serde_json::json!({"cyclomatic": 4, "max_nesting": 2.0});
        assert_eq!(metadata_i64(Some(&value), "cyclomatic"), Some(4));
        assert_eq!(metadata_i64(Some(&value), "max_nesting"), Some(2));
        assert_eq!(metadata_i64(Some(&value), "missing"), None);
    }

    #[test]
    fn re_persist_structurally_identical_file_updates_in_place() {
        let store = Store::open_in_memory().unwrap();
        let mk = |path: &str,
                  name: &str,
                  parent: Option<usize>,
                  start: usize,
                  end: usize,
                  meta: Option<serde_json::Value>| {
            let mut sym = ExtractedSymbol::new(
                path,
                name,
                "class",
                Some(format!("A.{name}")),
                parent,
                Some(format!("class {name}")),
                start,
                end,
                1,
                3,
            );
            sym.metadata = meta;
            sym
        };
        let file_a = ExtractedFile {
            path: "src/a.ts".into(),
            language: trace_core::Language::TypeScript,
            content_hash: "h-a1".into(),
            byte_length: 100,
            symbols: vec![
                mk(
                    "src/a.ts",
                    "Base",
                    None,
                    0,
                    10,
                    Some(serde_json::json!({"extends": "Root"})),
                ),
                mk("src/a.ts", "run", Some(0), 11, 20, None),
            ],
            calls: Vec::new(),
            imports: Vec::new(),
        };
        let first = store.persist_extracted_file(&file_a, Some(1)).unwrap();
        // Another file after A gives it higher symbol rowids, so a
        // delete+reinsert of A would change A's ids (proving the fast path).
        let file_b = ExtractedFile {
            path: "src/b.ts".into(),
            language: trace_core::Language::TypeScript,
            content_hash: "h-b1".into(),
            byte_length: 50,
            symbols: vec![mk("src/b.ts", "Other", None, 0, 5, None)],
            calls: Vec::new(),
            imports: Vec::new(),
        };
        store.persist_extracted_file(&file_b, Some(1)).unwrap();

        let same_structure = ExtractedFile {
            path: "src/a.ts".into(),
            language: trace_core::Language::TypeScript,
            content_hash: "h-a2".into(),
            byte_length: 120,
            symbols: vec![
                mk(
                    "src/a.ts",
                    "Base",
                    None,
                    5,
                    15,
                    Some(serde_json::json!({"extends": "Root", "cyclomatic": 3})),
                ),
                mk("src/a.ts", "run", Some(0), 16, 30, None),
            ],
            calls: Vec::new(),
            imports: Vec::new(),
        };
        let second = store
            .persist_extracted_file(&same_structure, Some(2))
            .unwrap();
        assert_eq!(second.symbol_db_ids, first.symbol_db_ids);
        let rows = store.get_symbols_by_file(first.file_id).unwrap();
        let base = rows.iter().find(|s| s.name == "Base").unwrap();
        let run = rows.iter().find(|s| s.name == "run").unwrap();
        assert_eq!((base.byte_start, base.byte_end), (5, 15));
        assert_eq!(base.cyclomatic, Some(3));
        assert_eq!(run.parent_id, Some(base.id));
        assert_eq!(store.find_implementors("Root").unwrap().len(), 1);
        assert_eq!(
            store
                .search_symbols("run", &SearchFilter::default(), 10, 0)
                .unwrap()
                .total,
            1
        );

        // Changed heritage must fall back to the full delete+reinsert path.
        let changed_heritage = ExtractedFile {
            path: "src/a.ts".into(),
            language: trace_core::Language::TypeScript,
            content_hash: "h-a3".into(),
            byte_length: 120,
            symbols: vec![
                mk(
                    "src/a.ts",
                    "Base",
                    None,
                    5,
                    15,
                    Some(serde_json::json!({"extends": "NewRoot"})),
                ),
                mk("src/a.ts", "run", Some(0), 16, 30, None),
            ],
            calls: Vec::new(),
            imports: Vec::new(),
        };
        store
            .persist_extracted_file(&changed_heritage, Some(3))
            .unwrap();
        assert_eq!(store.find_implementors("Root").unwrap().len(), 0);
        assert_eq!(store.find_implementors("NewRoot").unwrap().len(), 1);
    }

    #[test]
    fn bulk_fts_hides_intermediate_state_from_concurrent_readers() {
        let tmp = trace_testkit::TempDir::new("bulk-reader");
        let writer = Store::open(tmp.db_path()).unwrap();
        let file_id = writer
            .insert_file("src/r.ts", Some("typescript"), None, None, None, None)
            .unwrap();
        writer
            .insert_symbol(
                file_id,
                RawSymbol {
                    symbol_id: Some("src/r.ts::existing#function".into()),
                    name: "existing".into(),
                    kind: "function".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let reader = Store::open(tmp.db_path()).unwrap();
        assert_eq!(
            reader
                .search_symbols("existing", &SearchFilter::default(), 10, 0)
                .unwrap()
                .total,
            1
        );

        let mut during = (0usize, 0usize);
        writer
            .with_bulk_fts(|s| {
                s.insert_symbol(
                    file_id,
                    RawSymbol {
                        symbol_id: Some("src/r.ts::pending#function".into()),
                        name: "pending".into(),
                        kind: "function".into(),
                        ..Default::default()
                    },
                )?;
                // Uncommitted bulk work: the reader must still see the old
                // consistent snapshot (symbols + FTS postings + triggers).
                during = (
                    reader
                        .search_symbols("existing", &SearchFilter::default(), 10, 0)?
                        .total,
                    reader
                        .search_symbols("pending", &SearchFilter::default(), 10, 0)?
                        .total,
                );
                Ok(())
            })
            .unwrap();
        assert_eq!(during, (1, 0));

        // After commit the new symbol and its FTS posting are visible.
        assert_eq!(
            reader
                .search_symbols("existing", &SearchFilter::default(), 10, 0)
                .unwrap()
                .total,
            1
        );
        assert_eq!(
            reader
                .search_symbols("pending", &SearchFilter::default(), 10, 0)
                .unwrap()
                .total,
            1
        );
        let triggers: i64 = reader
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 7);
    }

    #[test]
    fn with_bulk_fts_panic_restores_triggers_and_clears_marker() {
        let store = Store::open_in_memory().unwrap();
        let file_id = store
            .insert_file("src/p.ts", Some("typescript"), None, None, None, None)
            .unwrap();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.with_bulk_fts(|s| {
                s.insert_symbol(
                    file_id,
                    RawSymbol {
                        symbol_id: Some("src/p.ts::kept#function".into()),
                        name: "kept".into(),
                        kind: "function".into(),
                        ..Default::default()
                    },
                )?;
                s.with_savepoint(|inner| -> Result<()> {
                    inner.insert_symbol(
                        file_id,
                        RawSymbol {
                            symbol_id: Some("src/p.ts::rolled_back#function".into()),
                            name: "rolled_back".into(),
                            kind: "function".into(),
                            ..Default::default()
                        },
                    )?;
                    panic!("boom");
                })?;
                Ok(())
            })
        }));
        assert!(panic.is_err());
        assert_eq!(
            store.get_repo_metadata(FTS_REBUILD_PENDING_KEY).unwrap(),
            None
        );
        let triggers: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 7);
        assert_eq!(
            store
                .search_symbols("kept", &SearchFilter::default(), 10, 0)
                .unwrap()
                .total,
            1
        );
        assert_eq!(
            store
                .search_symbols("rolled_back", &SearchFilter::default(), 10, 0)
                .unwrap()
                .total,
            0
        );
    }

    #[test]
    fn write_transactions_batch_and_savepoints_isolate_failures() {
        let store = Store::open_in_memory().unwrap();
        store
            .with_transaction(|s| {
                s.insert_file("a.ts", Some("typescript"), None, None, None, None)?;
                let isolated = s.with_savepoint(|inner| -> Result<()> {
                    inner.insert_file("b.ts", Some("typescript"), None, None, None, None)?;
                    Err(TraceError::InvalidInput("boom".into()))
                });
                assert!(isolated.is_err());
                Ok(())
            })
            .unwrap();
        assert!(store.get_file_by_path("a.ts").unwrap().is_some());
        assert!(store.get_file_by_path("b.ts").unwrap().is_none());

        let err = store
            .with_transaction(|s| -> Result<()> {
                s.insert_file("c.ts", Some("typescript"), None, None, None, None)?;
                Err(TraceError::InvalidInput("rollback".into()))
            })
            .unwrap_err();
        assert!(err.to_string().contains("rollback"));
        assert!(store.get_file_by_path("c.ts").unwrap().is_none());

        // A savepoint outside a transaction is itself a transaction.
        store
            .with_savepoint(|s| s.insert_file("d.ts", Some("typescript"), None, None, None, None))
            .unwrap();
        assert!(store.get_file_by_path("d.ts").unwrap().is_some());
        let err = store
            .with_savepoint(|s| -> Result<()> {
                s.insert_file("e.ts", Some("typescript"), None, None, None, None)?;
                Err(TraceError::InvalidInput("top".into()))
            })
            .unwrap_err();
        assert!(err.to_string().contains("top"));
        assert!(store.get_file_by_path("e.ts").unwrap().is_none());
    }

    fn insert_test_symbol(
        store: &Store,
        file_id: i64,
        symbol_id: &str,
        name: &str,
        kind: &str,
        fqn: Option<&str>,
        signature: Option<&str>,
    ) {
        store
            .insert_symbol(
                file_id,
                RawSymbol {
                    symbol_id: Some(symbol_id.into()),
                    name: name.into(),
                    kind: kind.into(),
                    fqn: fqn.map(Into::into),
                    signature: signature.map(Into::into),
                    ..Default::default()
                },
            )
            .unwrap();
    }

    #[test]
    fn search_like_preserves_scores_ordering_and_pagination() {
        let store = Store::open_in_memory().unwrap();
        let file_id = store
            .insert_file("src/a.ts", Some("typescript"), None, None, None, None)
            .unwrap();
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::Login#function",
            "Login",
            "function",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::loginHelper#function",
            "loginHelper",
            "function",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::doLogin#function",
            "doLogin",
            "function",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::Other#function",
            "Other",
            "function",
            Some("pkg.login"),
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::Sig#function",
            "Sig",
            "function",
            None,
            Some("fn login()"),
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::NoMatch#function",
            "NoMatch",
            "function",
            None,
            None,
        );

        let tokens = vec!["login".to_string()];
        let outcome = store
            .search_like(&tokens, "login", &SearchFilter::default(), 20, 0)
            .unwrap();
        assert_eq!(outcome.total, 5);
        let names: Vec<(&str, f64)> = outcome
            .hits
            .iter()
            .map(|hit| (hit.symbol.name.as_str(), hit.score))
            .collect();
        assert_eq!(
            names,
            vec![
                ("Login", 10.0),
                ("loginHelper", 6.0),
                ("doLogin", 4.0),
                ("Other", 2.5),
                ("Sig", 1.5),
            ]
        );

        // Pagination keeps the same order and reports the unpaginated total.
        let page = store
            .search_like(&tokens, "login", &SearchFilter::default(), 2, 1)
            .unwrap();
        assert_eq!(page.total, 5);
        let page_names: Vec<&str> = page
            .hits
            .iter()
            .map(|hit| hit.symbol.name.as_str())
            .collect();
        assert_eq!(page_names, vec!["loginHelper", "doLogin"]);

        // Ties order by ASCII-lowercased name, then row id.
        let file_b = store
            .insert_file("src/b.ts", Some("typescript"), None, None, None, None)
            .unwrap();
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::Zed#function",
            "Zed",
            "function",
            Some("pkg.login"),
            None,
        );
        insert_test_symbol(
            &store,
            file_b,
            "src/b.ts::alpha#function",
            "alpha",
            "function",
            Some("pkg.login"),
            None,
        );
        let tied = store
            .search_like(&tokens, "login", &SearchFilter::default(), 20, 0)
            .unwrap();
        let tied_names: Vec<&str> = tied
            .hits
            .iter()
            .filter(|hit| hit.score == 2.5)
            .map(|hit| hit.symbol.name.as_str())
            .collect();
        assert_eq!(tied_names, vec!["alpha", "Other", "Zed"]);
    }

    #[test]
    fn search_fts_total_survives_empty_page() {
        let store = Store::open_in_memory().unwrap();
        let file_id = store
            .insert_file("src/a.ts", Some("typescript"), None, None, None, None)
            .unwrap();
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::login#function",
            "login",
            "function",
            Some("auth.login"),
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a.ts::other#function",
            "other",
            "function",
            Some("other.login"),
            None,
        );
        let tokens = vec!["login".to_string()];
        let filter = SearchFilter::default();

        let some = store.search_fts(&tokens, &filter, 1, 0).unwrap();
        assert_eq!(some.total, 2);
        assert_eq!(some.hits.len(), 1);

        // Empty page because offset is past the matches still returns total.
        let past = store.search_fts(&tokens, &filter, 10, 10).unwrap();
        assert!(past.hits.is_empty());
        assert_eq!(past.total, 2);

        // Limit zero also falls back to the count-only query.
        let zero = store.search_fts(&tokens, &filter, 0, 0).unwrap();
        assert!(zero.hits.is_empty());
        assert_eq!(zero.total, 2);
    }

    #[test]
    fn find_symbols_by_symbol_prefix_matches_like_semantics() {
        let store = Store::open_in_memory().unwrap();
        let file_id = store
            .insert_file("src/a.ts", Some("typescript"), None, None, None, None)
            .unwrap();
        insert_test_symbol(
            &store,
            file_id,
            "src/auth.ts::AuthService#class",
            "AuthService",
            "class",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "SRC/Auth.ts::authservice#class",
            "authservice",
            "class",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/auth.ts::AuthServiceExtra#class",
            "AuthServiceExtra",
            "class",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/a_b.ts::foo#function",
            "foo",
            "function",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/aXb.ts::foo#function",
            "foo",
            "function",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/z.ts::Zoo#class",
            "Zoo",
            "class",
            None,
            None,
        );
        insert_test_symbol(
            &store,
            file_id,
            "src/é.ts::Café#function",
            "Café",
            "function",
            None,
            None,
        );

        let ids = |prefix: &str| -> Vec<String> {
            store
                .find_symbols_by_symbol_prefix(prefix)
                .unwrap()
                .into_iter()
                .map(|row| row.symbol_id)
                .collect()
        };

        assert_eq!(
            ids("src/auth.ts::AuthService"),
            vec![
                "src/auth.ts::AuthService#class".to_string(),
                "SRC/Auth.ts::authservice#class".to_string(),
            ]
        );
        // Case-insensitive prefix and a prefix ending in `z` (upper bound `{`).
        assert!(
            ids("SRC/AUTH.TS::AUTHSERVICE").contains(&"src/auth.ts::AuthService#class".to_string())
        );
        assert_eq!(
            ids("src/z.ts::zoo"),
            vec!["src/z.ts::Zoo#class".to_string()]
        );
        // `_` is literal, not a LIKE wildcard.
        assert_eq!(
            ids("src/a_b.ts::foo"),
            vec!["src/a_b.ts::foo#function".to_string()]
        );
        // Non-ASCII prefixes take the plain LIKE path and still match ASCII case.
        assert_eq!(
            ids("src/é.ts::café"),
            vec!["src/é.ts::Café#function".to_string()]
        );
    }
}
