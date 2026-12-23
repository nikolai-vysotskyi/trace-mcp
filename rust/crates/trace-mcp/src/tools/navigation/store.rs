// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Read-side SQL used by the navigation tool family. All statements run on the
//! existing [`Store`] connection via its documented `connection()` escape hatch
//! so WP-A's `trace-store` repository modules stay untouched.

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};

use trace_core::{FileRow, Result, SymbolRow, TraceError};

macro_rules! symbol_cols {
    () => {
        "s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
         s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, \
         s.metadata, s.cyclomatic, s.max_nesting, s.param_count"
    };
}
macro_rules! file_cols {
    () => {
        "f.id, f.path, f.language, f.framework_role, f.status, f.content_hash, \
         f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms"
    };
}
const SYMBOL_COLS_LEN: usize = 17;
const CHUNK: usize = 900;

// Static SQL strings so the connection's prepared-statement cache (~128
// entries, configured by trace-store) eliminates per-call SQL parsing for the
// navigation hot paths.
const SQL_SYMBOLS_BY_NAME: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.name = ?1 ORDER BY s.symbol_id LIMIT ?2"
);
const SQL_SYMBOL_BY_FQN_ONE: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.fqn = ?1 LIMIT 1"
);
const SQL_SYMBOLS_BY_ID_PREFIX: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.symbol_id LIKE ?1 ESCAPE '\\' ORDER BY s.symbol_id LIMIT ?2"
);
const SQL_SYMBOL_BY_SYMBOL_ID: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.symbol_id = ?1"
);
const SQL_SYMBOL_BY_ID: &str =
    concat!("SELECT ", symbol_cols!(), " FROM symbols s WHERE s.id = ?1");
const SQL_SYMBOL_CHILDREN: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.parent_id = ?1 ORDER BY s.id"
);
const SQL_SYMBOLS_BY_FILE_BYTE: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.file_id = ?1 \
     ORDER BY (s.byte_start IS NULL), s.byte_start, s.id"
);
const SQL_OUTLINE_BY_FILE: &str =
    "SELECT s.symbol_id, s.name, s.kind, s.fqn, s.signature, s.line_start, s.line_end, s.metadata \
     FROM symbols s WHERE s.file_id = ?1 \
     ORDER BY (s.byte_start IS NULL), s.byte_start, s.id";
const SQL_SYMBOL_IDS_BY_FILE: &str = "SELECT s.id FROM symbols s WHERE s.file_id = ?1 \
     ORDER BY (s.byte_start IS NULL), s.byte_start, s.id";
const SQL_FILE_BY_PATH: &str = concat!("SELECT ", file_cols!(), " FROM files f WHERE f.path = ?1");
const SQL_FILE_BY_ID: &str = concat!("SELECT ", file_cols!(), " FROM files f WHERE f.id = ?1");
const SQL_SYMBOLS_BY_FILE_IDS_TOP: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.file_id IN (?) AND s.parent_id IS NULL"
);
const SQL_SYMBOLS_BY_FILE_IDS_ALL: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.file_id IN (?)"
);
const SQL_SYMBOL_BY_NAME_KIND: &str = concat!(
    "SELECT ",
    symbol_cols!(),
    " FROM symbols s WHERE s.name = ?1 AND s.kind = ?2 LIMIT 1"
);

macro_rules! edge_cols {
    () => {
        "e.id, e.source_node_id, e.target_node_id, et.name, \
         e.resolved, e.resolution_tier, e.metadata"
    };
}
macro_rules! edge_select {
    () => {
        concat!(
            "SELECT ",
            edge_cols!(),
            " FROM edges e JOIN edge_types et ON et.id = e.edge_type_id"
        )
    };
}
const SQL_OUTGOING_EDGES: &str = concat!(edge_select!(), " WHERE e.source_node_id = ?1");
const SQL_NODE_ID: &str = "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2";
const SQL_NODE_ID_BY_SYMBOL: &str =
    "SELECT id FROM nodes WHERE node_type = 'symbol' AND ref_id = ?1";
const SQL_NODE_ID_BY_FILE: &str = "SELECT id FROM nodes WHERE node_type = 'file' AND ref_id = ?1";
const SQL_NODE_REF: &str = "SELECT node_type, ref_id FROM nodes WHERE id = ?1";
const SQL_TRAVERSE_INCOMING_COUNT: &str = "WITH RECURSIVE traverse(node_id, depth) AS ( \
        SELECT ?1, 0 \
        UNION ALL \
        SELECT e.source_node_id, t.depth + 1 FROM edges e \
        JOIN traverse t ON e.target_node_id = t.node_id WHERE t.depth < ?2 \
    ) SELECT COUNT(DISTINCT e.id) FROM traverse t \
      JOIN edges e ON e.target_node_id = t.node_id WHERE t.depth < ?3";
const SQL_CO_CHANGES: &str =
    "SELECT CASE WHEN file_a = ?1 THEN file_b ELSE file_a END AS co_file, \
        confidence FROM co_changes WHERE (file_a = ?1 OR file_b = ?1) \
        AND confidence >= 0.3 AND co_change_count >= 3 \
        ORDER BY confidence DESC LIMIT 15";
const SQL_TESTED_FILE_IDS: &str = "SELECT DISTINCT CASE \
        WHEN n.node_type = 'file' THEN n.ref_id \
        WHEN n.node_type = 'symbol' THEN s.file_id \
        END AS fid \
        FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
        JOIN nodes n ON e.target_node_id = n.id \
        LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id \
        WHERE et.name = 'test_covers'";
const SQL_TESTED_SYMBOL_NAMES: &str = "SELECT DISTINCT \
        CASE WHEN tgt_n.node_type = 'file' THEN tgt_n.ref_id \
             WHEN tgt_n.node_type = 'symbol' THEN tgt_s.file_id \
        END AS source_file_id, ts.name \
        FROM edges e \
        JOIN edge_types et ON e.edge_type_id = et.id \
        JOIN nodes src_n ON e.source_node_id = src_n.id AND src_n.node_type = 'file' \
        JOIN nodes tgt_n ON e.target_node_id = tgt_n.id \
        JOIN symbols ts ON ts.file_id = src_n.ref_id \
        LEFT JOIN symbols tgt_s ON tgt_n.node_type = 'symbol' AND tgt_s.id = tgt_n.ref_id \
        WHERE et.name = 'test_covers'";
const SQL_CALL_EDGE_RESOLUTION: &str = "SELECT COUNT(*) AS total, \
        COALESCE(SUM(CASE WHEN e.resolution_tier IN ('scip_resolved','lsp_resolved','ast_resolved') \
        THEN 1 ELSE 0 END), 0) AS resolved \
        FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
        JOIN nodes n ON n.id = e.source_node_id \
        LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id \
        JOIN files f ON f.id = CASE n.node_type WHEN 'symbol' THEN s.file_id WHEN 'file' THEN n.ref_id END \
        WHERE et.name IN ('calls','references') AND f.language = ?1";
const SQL_FEATURE_EDGES: &str = concat!(
    edge_select!(),
    " WHERE et.name IN ('feature_defined_in','feature_checked_by','feature_gates_route') \
       AND e.metadata IS NOT NULL AND json_valid(e.metadata) \
       AND json_extract(e.metadata, '$.featureName') = ?1 \
       ORDER BY e.id"
);

#[derive(Debug, Clone)]
pub struct NavEdge {
    #[allow(dead_code)]
    pub id: i64,
    pub source_node_id: i64,
    pub target_node_id: i64,
    pub edge_type_name: String,
    pub resolved: i64,
    pub resolution_tier: Option<String>,
    pub metadata: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EdgeWithPivot {
    pub edge: NavEdge,
    pub pivot_node_id: i64,
}

#[derive(Debug, Clone)]
pub struct NodeRefRow {
    pub id: i64,
    pub node_type: String,
    pub ref_id: i64,
}

#[derive(Debug, Clone)]
pub struct ImplementorRow {
    pub symbol: SymbolRow,
    pub file_path: String,
}

/// Lean projection for `get_outline` rows.
#[derive(Debug, Clone)]
pub struct OutlineSymbolRow {
    pub symbol_id: String,
    pub name: String,
    pub kind: String,
    pub fqn: Option<String>,
    pub signature: Option<String>,
    pub line_start: Option<i64>,
    pub line_end: Option<i64>,
    pub metadata: Option<String>,
}

/// Lean projection for `get_related_symbols` candidates.
#[derive(Debug, Clone)]
pub struct RelatedSymbolRow {
    pub id: i64,
    pub file_id: i64,
    pub symbol_id: String,
    pub name: String,
    pub kind: String,
    pub line_start: Option<i64>,
}

pub fn map_symbol(row: &Row<'_>, o: usize) -> rusqlite::Result<SymbolRow> {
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

pub fn map_file(row: &Row<'_>, o: usize) -> rusqlite::Result<FileRow> {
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

fn map_outline_symbol(row: &Row<'_>) -> rusqlite::Result<OutlineSymbolRow> {
    Ok(OutlineSymbolRow {
        symbol_id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        fqn: row.get(3)?,
        signature: row.get(4)?,
        line_start: row.get(5)?,
        line_end: row.get(6)?,
        metadata: row.get(7)?,
    })
}

fn map_related_symbol(row: &Row<'_>) -> rusqlite::Result<RelatedSymbolRow> {
    Ok(RelatedSymbolRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        symbol_id: row.get(2)?,
        name: row.get(3)?,
        kind: row.get(4)?,
        line_start: row.get(5)?,
    })
}

fn collect<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn placeholders(n: usize) -> String {
    std::iter::repeat_n("?", n).collect::<Vec<_>>().join(",")
}

pub fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn map_edge(row: &Row<'_>) -> rusqlite::Result<NavEdge> {
    Ok(NavEdge {
        id: row.get(0)?,
        source_node_id: row.get(1)?,
        target_node_id: row.get(2)?,
        edge_type_name: row.get(3)?,
        resolved: row.get(4)?,
        resolution_tier: row.get(5)?,
        metadata: row.get(6)?,
    })
}

pub fn get_symbols_by_name(conn: &Connection, name: &str, limit: usize) -> Result<Vec<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOLS_BY_NAME)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![name, limit as i64], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbol_by_fqn_one(conn: &Connection, fqn: &str) -> Result<Option<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOL_BY_FQN_ONE)
        .map_err(TraceError::db)?;
    stmt.query_row([fqn], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbol_with_file_by_fqn(
    conn: &Connection,
    fqn: &str,
) -> Result<Option<(SymbolRow, FileRow)>> {
    let Some(symbol) = get_symbol_by_fqn_one(conn, fqn)? else {
        return Ok(None);
    };
    let Some(file) = get_file_by_id(conn, symbol.file_id)? else {
        return Ok(None);
    };
    Ok(Some((symbol, file)))
}

pub fn get_symbols_by_id_prefix(
    conn: &Connection,
    prefix: &str,
    limit: usize,
) -> Result<Vec<SymbolRow>> {
    let pattern = format!("{}#%", escape_like(prefix));
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOLS_BY_ID_PREFIX)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![pattern, limit as i64], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbols_by_symbol_ids(
    conn: &Connection,
    symbol_ids: &[String],
) -> Result<HashMap<String, SymbolRow>> {
    let mut out = HashMap::new();
    if symbol_ids.is_empty() {
        return Ok(out);
    }
    if symbol_ids.len() == 1 {
        if let Some(sym) = get_symbol_by_symbol_id(conn, &symbol_ids[0])? {
            out.insert(sym.symbol_id.clone(), sym);
        }
        return Ok(out);
    }
    for chunk in symbol_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {} FROM symbols s WHERE s.symbol_id IN ({})",
            symbol_cols!(),
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Text(id.clone())).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_symbol(r, 0))
            .map_err(TraceError::db)?;
        for row in rows {
            let sym = row.map_err(TraceError::db)?;
            out.insert(sym.symbol_id.clone(), sym);
        }
    }
    Ok(out)
}

pub fn get_symbol_by_symbol_id(conn: &Connection, symbol_id: &str) -> Result<Option<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOL_BY_SYMBOL_ID)
        .map_err(TraceError::db)?;
    stmt.query_row([symbol_id], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbol_with_file_by_symbol_id(
    conn: &Connection,
    symbol_id: &str,
) -> Result<Option<(SymbolRow, FileRow)>> {
    let Some(symbol) = get_symbol_by_symbol_id(conn, symbol_id)? else {
        return Ok(None);
    };
    let Some(file) = get_file_by_id(conn, symbol.file_id)? else {
        return Ok(None);
    };
    Ok(Some((symbol, file)))
}

pub fn get_symbol_by_id(conn: &Connection, id: i64) -> Result<Option<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOL_BY_ID)
        .map_err(TraceError::db)?;
    stmt.query_row([id], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbol_children(conn: &Connection, parent_id: i64) -> Result<Vec<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOL_CHILDREN)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([parent_id], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbols_by_file_byte(conn: &Connection, file_id: i64) -> Result<Vec<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOLS_BY_FILE_BYTE)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_outline_symbols_by_file(
    conn: &Connection,
    file_id: i64,
) -> Result<Vec<OutlineSymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_OUTLINE_BY_FILE)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], map_outline_symbol)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbol_ids_by_file(conn: &Connection, file_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOL_IDS_BY_FILE)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], |r| r.get::<_, i64>(0))
        .map_err(TraceError::db)?;
    collect(rows)
}

/// `(symbols.id, symbols.file_id)` for each symbol in the given files, in the
/// table's natural order (matching `get_symbols_by_file_ids`).
pub fn get_symbol_ids_by_file_ids(conn: &Connection, file_ids: &[i64]) -> Result<Vec<(i64, i64)>> {
    let mut out = Vec::new();
    for chunk in file_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT s.id, s.file_id FROM symbols s WHERE s.file_id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_symbols_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<SymbolRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() == 1 {
        return Ok(get_symbol_by_id(conn, ids[0])?.into_iter().collect());
    }
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {} FROM symbols s WHERE s.id IN ({})",
            symbol_cols!(),
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_symbol(r, 0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_related_symbols_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<RelatedSymbolRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT s.id, s.file_id, s.symbol_id, s.name, s.kind, s.line_start \
             FROM symbols s WHERE s.id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), map_related_symbol)
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_file_exact(conn: &Connection, path: &str) -> Result<Option<FileRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_FILE_BY_PATH)
        .map_err(TraceError::db)?;
    stmt.query_row([path], |r| map_file(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_file_by_id(conn: &Connection, id: i64) -> Result<Option<FileRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_FILE_BY_ID)
        .map_err(TraceError::db)?;
    stmt.query_row([id], |r| map_file(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_files_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<FileRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() == 1 {
        return Ok(get_file_by_id(conn, ids[0])?.into_iter().collect());
    }
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {} FROM files f WHERE f.id IN ({})",
            file_cols!(),
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_file(r, 0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

/// `(files.id, files.path)` projection used by related-symbol enrichment.
pub fn get_file_paths_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<(i64, String)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() == 1 {
        return Ok(get_file_by_id(conn, ids[0])?
            .map(|f| vec![(f.id, f.path)])
            .unwrap_or_default());
    }
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT f.id, f.path FROM files f WHERE f.id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_files_by_paths(conn: &Connection, paths: &[String]) -> Result<Vec<FileRow>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for chunk in paths.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {} FROM files f WHERE f.path IN ({})",
            file_cols!(),
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|p| SqlValue::Text(p.clone())).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_file(r, 0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_symbols_by_file_ids(
    conn: &Connection,
    file_ids: &[i64],
    top_level_only: bool,
) -> Result<Vec<SymbolRow>> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    if file_ids.len() == 1 {
        let sql = if top_level_only {
            SQL_SYMBOLS_BY_FILE_IDS_TOP
        } else {
            SQL_SYMBOLS_BY_FILE_IDS_ALL
        };
        let mut stmt = conn.prepare_cached(sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([file_ids[0]], |r| map_symbol(r, 0))
            .map_err(TraceError::db)?;
        return collect(rows);
    }
    let mut out = Vec::new();
    for chunk in file_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let filter = if top_level_only {
            " AND s.parent_id IS NULL"
        } else {
            ""
        };
        let sql = format!(
            "SELECT {} FROM symbols s WHERE s.file_id IN ({}){filter}",
            symbol_cols!(),
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_symbol(r, 0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

// ── Nodes / edges ───────────────────────────────────────────────────────────

pub fn get_node_id(conn: &Connection, node_type: &str, ref_id: i64) -> Result<Option<i64>> {
    let mut stmt = conn.prepare_cached(SQL_NODE_ID).map_err(TraceError::db)?;
    stmt.query_row(params![node_type, ref_id], |r| r.get(0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_node_ref(conn: &Connection, node_id: i64) -> Result<Option<(String, i64)>> {
    let mut stmt = conn.prepare_cached(SQL_NODE_REF).map_err(TraceError::db)?;
    stmt.query_row([node_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_node_refs_rows(conn: &Connection, ids: &[i64]) -> Result<Vec<NodeRefRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if ids.len() == 1 {
        let id = ids[0];
        return Ok(get_node_ref(conn, id)?
            .map(|(node_type, ref_id)| NodeRefRow {
                id,
                node_type,
                ref_id,
            })
            .into_iter()
            .collect());
    }
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT id, node_type, ref_id FROM nodes WHERE id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| {
                Ok(NodeRefRow {
                    id: r.get(0)?,
                    node_type: r.get(1)?,
                    ref_id: r.get(2)?,
                })
            })
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_node_ids_for_symbols(
    conn: &Connection,
    symbol_ids: &[i64],
) -> Result<HashMap<i64, i64>> {
    get_node_ids_for_type(conn, "symbol", symbol_ids, Some(SQL_NODE_ID_BY_SYMBOL))
}

pub fn get_node_ids_for_files(conn: &Connection, file_ids: &[i64]) -> Result<HashMap<i64, i64>> {
    get_node_ids_for_type(conn, "file", file_ids, Some(SQL_NODE_ID_BY_FILE))
}

fn get_node_ids_for_type(
    conn: &Connection,
    node_type: &str,
    ref_ids: &[i64],
    single_sql: Option<&str>,
) -> Result<HashMap<i64, i64>> {
    let mut out = HashMap::new();
    if ref_ids.is_empty() {
        return Ok(out);
    }
    if ref_ids.len() == 1 {
        let sql = single_sql.unwrap_or("SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2");
        let mut stmt = conn.prepare_cached(sql).map_err(TraceError::db)?;
        let row: Option<i64> = if single_sql.is_some() {
            stmt.query_row([ref_ids[0]], |r| r.get(0))
                .optional()
                .map_err(TraceError::db)?
        } else {
            stmt.query_row(params![node_type, ref_ids[0]], |r| r.get(0))
                .optional()
                .map_err(TraceError::db)?
        };
        if let Some(node_id) = row {
            out.insert(ref_ids[0], node_id);
        }
        return Ok(out);
    }
    for chunk in ref_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT ref_id, id FROM nodes WHERE node_type = ?1 AND ref_id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let mut values: Vec<SqlValue> = vec![SqlValue::Text(node_type.to_string())];
        values.extend(chunk.iter().map(|id| SqlValue::Integer(*id)));
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (ref_id, node_id) = row.map_err(TraceError::db)?;
            out.insert(ref_id, node_id);
        }
    }
    Ok(out)
}

pub fn get_outgoing_edges(conn: &Connection, node_id: i64) -> Result<Vec<NavEdge>> {
    let mut stmt = conn
        .prepare_cached(SQL_OUTGOING_EDGES)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], map_edge)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_feature_edges(conn: &Connection, feature_name: &str) -> Result<Vec<NavEdge>> {
    let mut stmt = conn
        .prepare_cached(SQL_FEATURE_EDGES)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([feature_name], map_edge)
        .map_err(TraceError::db)?;
    collect(rows)
}

fn get_edges_directed_batch(
    conn: &Connection,
    node_ids: &[i64],
    edge_types: &[&str],
    outgoing: bool,
) -> Result<Vec<NavEdge>> {
    let mut out = Vec::new();
    if node_ids.is_empty() {
        return Ok(out);
    }
    let col = if outgoing {
        "e.source_node_id"
    } else {
        "e.target_node_id"
    };
    let edge_select = edge_select!();
    for chunk in node_ids.chunks(450) {
        if chunk.is_empty() {
            continue;
        }
        let mut sql = format!(
            "{edge_select} WHERE {col} IN ({})",
            placeholders(chunk.len())
        );
        let mut values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        if !edge_types.is_empty() {
            sql.push_str(&format!(
                " AND et.name IN ({})",
                placeholders(edge_types.len())
            ));
            values.extend(
                edge_types
                    .iter()
                    .map(|name| SqlValue::Text((*name).to_string())),
            );
        }
        sql.push_str(" ORDER BY e.id");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), map_edge)
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_outgoing_edges_for_types(
    conn: &Connection,
    node_ids: &[i64],
    edge_types: &[&str],
) -> Result<Vec<NavEdge>> {
    get_edges_directed_batch(conn, node_ids, edge_types, true)
}

pub fn get_incoming_edges_for_types(
    conn: &Connection,
    node_ids: &[i64],
    edge_types: &[&str],
) -> Result<Vec<NavEdge>> {
    get_edges_directed_batch(conn, node_ids, edge_types, false)
}

pub fn get_incoming_edges_batch(conn: &Connection, node_ids: &[i64]) -> Result<Vec<NavEdge>> {
    get_edges_directed_batch(conn, node_ids, &[], false)
}

/// Distinct `test_covers` `(source_node_id, target_node_id)` pairs whose
/// target is one of `target_node_ids`. Ordered by source then target so test
/// discovery and ranking are deterministic.
pub fn get_incoming_test_cover_pairs(
    conn: &Connection,
    target_node_ids: &[i64],
) -> Result<Vec<(i64, i64)>> {
    let mut out = Vec::new();
    for chunk in target_node_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT DISTINCT e.source_node_id, e.target_node_id FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE et.name = 'test_covers' AND e.target_node_id IN ({}) \
             ORDER BY e.source_node_id, e.target_node_id",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// Source node ids of `test_covers` edges targeting any of `target_node_ids`.
pub fn get_incoming_test_cover_sources(
    conn: &Connection,
    target_node_ids: &[i64],
) -> Result<Vec<i64>> {
    let mut out = Vec::new();
    for chunk in target_node_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT DISTINCT e.source_node_id FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE et.name = 'test_covers' AND e.target_node_id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| r.get::<_, i64>(0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

/// Resolve node ids to their file paths using cached single-table lookups
/// (file nodes directly, symbol nodes through their owning file).
pub fn get_node_file_paths(conn: &Connection, node_ids: &[i64]) -> Result<HashMap<i64, String>> {
    let mut out = HashMap::new();
    if node_ids.is_empty() {
        return Ok(out);
    }
    let refs = get_node_refs_rows(conn, node_ids)?;
    let mut symbol_ids: Vec<i64> = Vec::new();
    let mut file_ids: Vec<i64> = Vec::new();
    for row in &refs {
        if row.node_type == "symbol" {
            symbol_ids.push(row.ref_id);
        } else if row.node_type == "file" {
            file_ids.push(row.ref_id);
        }
    }
    let symbols = get_symbols_by_ids(conn, &symbol_ids)?;
    let symbol_file_ids: HashMap<i64, i64> = symbols.iter().map(|s| (s.id, s.file_id)).collect();
    file_ids.extend(symbol_file_ids.values().copied());
    let unique_file_ids: Vec<i64> = file_ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let file_paths: HashMap<i64, String> = get_files_by_ids(conn, &unique_file_ids)?
        .into_iter()
        .map(|f| (f.id, f.path))
        .collect();
    for row in refs {
        let file_id = match row.node_type.as_str() {
            "file" => Some(row.ref_id),
            "symbol" => symbol_file_ids.get(&row.ref_id).copied(),
            _ => None,
        };
        if let Some(file_id) = file_id {
            if let Some(path) = file_paths.get(&file_id) {
                out.insert(row.id, path.clone());
            }
        }
    }
    Ok(out)
}

pub fn get_edges_for_nodes_batch(
    conn: &Connection,
    node_ids: &[i64],
) -> Result<Vec<EdgeWithPivot>> {
    let edge_select = edge_select!();
    let mut out = Vec::new();
    for chunk in node_ids.chunks(450) {
        if chunk.is_empty() {
            continue;
        }
        let ph = placeholders(chunk.len());
        let sql =
            format!("{edge_select} WHERE e.source_node_id IN ({ph}) OR e.target_node_id IN ({ph})");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let mut values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        values.extend(chunk.iter().map(|id| SqlValue::Integer(*id)));
        let in_set: HashSet<i64> = chunk.iter().copied().collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), map_edge)
            .map_err(TraceError::db)?;
        for row in rows {
            let edge = row.map_err(TraceError::db)?;
            let pivot = if in_set.contains(&edge.source_node_id) {
                edge.source_node_id
            } else {
                edge.target_node_id
            };
            out.push(EdgeWithPivot {
                edge,
                pivot_node_id: pivot,
            });
        }
    }
    Ok(out)
}

pub fn get_symbol_by_name_kind(
    conn: &Connection,
    name: &str,
    kind: &str,
) -> Result<Option<SymbolRow>> {
    let mut stmt = conn
        .prepare_cached(SQL_SYMBOL_BY_NAME_KIND)
        .map_err(TraceError::db)?;
    stmt.query_row(params![name, kind], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbol_with_file_by_name_kind(
    conn: &Connection,
    name: &str,
    kind: &str,
) -> Result<Option<(SymbolRow, FileRow)>> {
    let Some(symbol) = get_symbol_by_name_kind(conn, name, kind)? else {
        return Ok(None);
    };
    let Some(file) = get_file_by_id(conn, symbol.file_id)? else {
        return Ok(None);
    };
    Ok(Some((symbol, file)))
}

/// Implementors of `parent_name`: rows in `symbol_heritage` unioned with rows
/// whose `metadata.extends`/`metadata.implements` names `parent_name`. The
/// union keeps the tool useful before WP-A materializes heritage and remains
/// equivalent once it does (heritage is derived from the same metadata).
pub fn find_implementors(conn: &Connection, parent_name: &str) -> Result<Vec<ImplementorRow>> {
    let mut out: Vec<ImplementorRow> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let sql = concat!(
        "SELECT DISTINCT ",
        symbol_cols!(),
        ", f.path AS file_path \
         FROM symbol_heritage h \
         JOIN symbols s ON s.id = h.symbol_id \
         JOIN files f ON s.file_id = f.id \
         WHERE h.parent_name = ?1"
    );
    let mut stmt = conn.prepare_cached(sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([parent_name], |r| {
            let symbol = map_symbol(r, 0)?;
            let file_path: String = r.get(SYMBOL_COLS_LEN)?;
            Ok(ImplementorRow { symbol, file_path })
        })
        .map_err(TraceError::db)?;
    for row in rows {
        let row = row.map_err(TraceError::db)?;
        if seen.insert(row.symbol.id) {
            out.push(row);
        }
    }

    // Metadata fallback/union. Restricted to the rows covered by the
    // `idx_symbols_has_heritage` partial index (metadata with extends/implements)
    // and matched in SQL instead of loading + JSON-parsing every symbol row.
    let meta_sql = concat!(
        "SELECT ",
        symbol_cols!(),
        ", f.path AS file_path \
         FROM symbols s JOIN files f ON f.id = s.file_id \
         WHERE s.metadata IS NOT NULL AND json_valid(s.metadata) \
           AND (json_extract(s.metadata, '$.extends') IS NOT NULL \
                OR json_extract(s.metadata, '$.implements') IS NOT NULL) \
           AND (json_extract(s.metadata, '$.extends') = ?1 \
                OR (json_type(s.metadata, '$.extends') = 'array' AND EXISTS ( \
                    SELECT 1 FROM json_each(s.metadata, '$.extends') je WHERE je.value = ?1)) \
                OR (json_type(s.metadata, '$.implements') = 'array' AND EXISTS ( \
                    SELECT 1 FROM json_each(s.metadata, '$.implements') je WHERE je.value = ?1))) \
         ORDER BY s.id"
    );
    let mut meta_stmt = conn.prepare_cached(meta_sql).map_err(TraceError::db)?;
    let meta_rows = meta_stmt
        .query_map([parent_name], |r| {
            let symbol = map_symbol(r, 0)?;
            let file_path: String = r.get(SYMBOL_COLS_LEN)?;
            Ok(ImplementorRow { symbol, file_path })
        })
        .map_err(TraceError::db)?;
    for row in meta_rows {
        let row = row.map_err(TraceError::db)?;
        if seen.insert(row.symbol.id) {
            out.push(row);
        }
    }
    Ok(out)
}

pub fn traverse_incoming_count(conn: &Connection, node_id: i64, depth: i64) -> Result<i64> {
    let mut stmt = conn
        .prepare_cached(SQL_TRAVERSE_INCOMING_COUNT)
        .map_err(TraceError::db)?;
    stmt.query_row(params![node_id, depth, depth], |r| r.get(0))
        .map_err(TraceError::db)
}

pub fn get_co_changes(conn: &Connection, file_path: &str) -> Result<Vec<(String, f64)>> {
    let mut stmt = conn
        .prepare_cached(SQL_CO_CHANGES)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_path], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn tested_file_ids(conn: &Connection) -> Result<HashSet<i64>> {
    let mut stmt = conn
        .prepare_cached(SQL_TESTED_FILE_IDS)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, Option<i64>>(0))
        .map_err(TraceError::db)?;
    let mut set = HashSet::new();
    for row in rows {
        if let Some(id) = row.map_err(TraceError::db)? {
            set.insert(id);
        }
    }
    Ok(set)
}

pub fn tested_symbol_names(conn: &Connection) -> Result<HashMap<i64, HashSet<String>>> {
    let mut stmt = conn
        .prepare_cached(SQL_TESTED_SYMBOL_NAMES)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(TraceError::db)?;
    let mut result: HashMap<i64, HashSet<String>> = HashMap::new();
    for row in rows {
        let (source_file_id, name) = row.map_err(TraceError::db)?;
        if let Some(src) = source_file_id {
            result.entry(src).or_default().insert(name.to_lowercase());
        }
    }
    Ok(result)
}

pub fn call_edge_resolution(conn: &Connection, language: &str) -> Result<(i64, i64)> {
    let mut stmt = conn
        .prepare_cached(SQL_CALL_EDGE_RESOLUTION)
        .map_err(TraceError::db)?;
    stmt.query_row([language], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(TraceError::db)
}

/// Simple PageRank over resolved edges (20 iterations, d = 0.85, sink mass
/// redistributed evenly), mirroring `src/scoring/pagerank.ts`.
/// Kept as the standalone reference implementation; callers use the cached
/// `Store::cached_pagerank` API.
#[allow(dead_code)]
pub fn compute_pagerank(conn: &Connection) -> Result<HashMap<i64, f64>> {
    let edges: Vec<(i64, i64)> = {
        let mut stmt = conn
            .prepare_cached("SELECT source_node_id, target_node_id FROM edges WHERE resolved = 1")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?;
        collect(rows)?
    };
    let mut nodes: Vec<i64> = Vec::new();
    let mut node_seen: HashSet<i64> = HashSet::new();
    let mut outgoing: HashMap<i64, Vec<i64>> = HashMap::new();
    for (source, target) in edges {
        if node_seen.insert(source) {
            nodes.push(source);
        }
        if node_seen.insert(target) {
            nodes.push(target);
        }
        outgoing.entry(source).or_default().push(target);
    }
    let n = nodes.len();
    if n == 0 {
        return Ok(HashMap::new());
    }
    let damping = 0.85f64;
    let base = (1.0 - damping) / n as f64;
    let mut scores: HashMap<i64, f64> = nodes.iter().map(|id| (*id, 1.0 / n as f64)).collect();
    for _ in 0..20 {
        let mut new_scores: HashMap<i64, f64> = nodes.iter().map(|id| (*id, base)).collect();
        let mut sink_mass = 0.0f64;
        for node_id in &nodes {
            match outgoing.get(node_id) {
                Some(targets) if !targets.is_empty() => {
                    let share = scores.get(node_id).copied().unwrap_or(0.0) * damping
                        / targets.len() as f64;
                    for target in targets {
                        *new_scores.entry(*target).or_insert(base) += share;
                    }
                }
                _ => {
                    sink_mass += scores.get(node_id).copied().unwrap_or(0.0) * damping;
                }
            }
        }
        if sink_mass > 0.0 {
            let sink_share = sink_mass / n as f64;
            for node_id in &nodes {
                *new_scores.entry(*node_id).or_insert(base) += sink_share;
            }
        }
        for node_id in &nodes {
            if let Some(v) = new_scores.get(node_id) {
                scores.insert(*node_id, *v);
            }
        }
    }
    Ok(scores)
}
