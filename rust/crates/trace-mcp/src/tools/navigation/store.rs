// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Read-side SQL used by the navigation tool family. All statements run on the
//! existing [`Store`] connection via its documented `connection()` escape hatch
//! so WP-A's `trace-store` repository modules stay untouched.

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::Value;

use trace_core::{FileRow, Result, SymbolRow, TraceError};

const SYMBOL_COLS: &str = "s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
    s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, s.metadata, \
    s.cyclomatic, s.max_nesting, s.param_count";
const FILE_COLS: &str = "f.id, f.path, f.language, f.framework_role, f.status, f.content_hash, \
    f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms";
const CHUNK: usize = 900;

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

const EDGE_SELECT: &str = "SELECT e.id, e.source_node_id, e.target_node_id, et.name, \
    e.resolved, e.resolution_tier, e.metadata FROM edges e \
    JOIN edge_types et ON et.id = e.edge_type_id";

pub fn get_symbols_by_name(conn: &Connection, name: &str, limit: usize) -> Result<Vec<SymbolRow>> {
    let sql = format!(
        "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.name = ?1 ORDER BY s.symbol_id LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![name, limit as i64], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbol_by_fqn_one(conn: &Connection, fqn: &str) -> Result<Option<SymbolRow>> {
    let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.fqn = ?1 LIMIT 1");
    conn.query_row(&sql, [fqn], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbols_by_id_prefix(
    conn: &Connection,
    prefix: &str,
    limit: usize,
) -> Result<Vec<SymbolRow>> {
    let pattern = format!("{}#%", escape_like(prefix));
    let sql = format!(
        "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id LIKE ?1 ESCAPE '\\' \
         ORDER BY s.symbol_id LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![pattern, limit as i64], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbol_by_symbol_id(conn: &Connection, symbol_id: &str) -> Result<Option<SymbolRow>> {
    let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id = ?1");
    conn.query_row(&sql, [symbol_id], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbol_by_id(conn: &Connection, id: i64) -> Result<Option<SymbolRow>> {
    let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.id = ?1");
    conn.query_row(&sql, [id], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_symbol_children(conn: &Connection, parent_id: i64) -> Result<Vec<SymbolRow>> {
    let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.parent_id = ?1 ORDER BY s.id");
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([parent_id], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbols_by_file_byte(conn: &Connection, file_id: i64) -> Result<Vec<SymbolRow>> {
    let sql = format!(
        "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id = ?1 \
         ORDER BY (s.byte_start IS NULL), s.byte_start, s.id"
    );
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_symbols_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<SymbolRow>> {
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_symbol(r, 0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_file_exact(conn: &Connection, path: &str) -> Result<Option<FileRow>> {
    let sql = format!("SELECT {FILE_COLS} FROM files f WHERE f.path = ?1");
    conn.query_row(&sql, [path], |r| map_file(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn get_files_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<FileRow>> {
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {FILE_COLS} FROM files f WHERE f.id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| map_file(r, 0))
            .map_err(TraceError::db)?;
        out.extend(collect(rows)?);
    }
    Ok(out)
}

pub fn get_files_by_paths(conn: &Connection, paths: &[String]) -> Result<Vec<FileRow>> {
    let mut out = Vec::new();
    for chunk in paths.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {FILE_COLS} FROM files f WHERE f.path IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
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
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id IN ({}){filter}",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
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
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        params![node_type, ref_id],
        |r| r.get(0),
    )
    .optional()
    .map_err(TraceError::db)
}

pub fn get_node_ref(conn: &Connection, node_id: i64) -> Result<Option<(String, i64)>> {
    conn.query_row(
        "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
        [node_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(TraceError::db)
}

pub fn get_node_refs_rows(conn: &Connection, ids: &[i64]) -> Result<Vec<NodeRefRow>> {
    let mut out = Vec::new();
    for chunk in ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT id, node_type, ref_id FROM nodes WHERE id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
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
    let mut out = HashMap::new();
    for chunk in symbol_ids.chunks(CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT ref_id, id FROM nodes WHERE node_type = 'symbol' AND ref_id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
        let values: Vec<SqlValue> = chunk.iter().map(|id| SqlValue::Integer(*id)).collect();
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (sym_id, node_id) = row.map_err(TraceError::db)?;
            out.insert(sym_id, node_id);
        }
    }
    Ok(out)
}

pub fn get_outgoing_edges(conn: &Connection, node_id: i64) -> Result<Vec<NavEdge>> {
    let sql = format!("{EDGE_SELECT} WHERE e.source_node_id = ?1");
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], map_edge)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_incoming_edges(conn: &Connection, node_id: i64) -> Result<Vec<NavEdge>> {
    let sql = format!("{EDGE_SELECT} WHERE e.target_node_id = ?1");
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], map_edge)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_edges_by_type(conn: &Connection, edge_type: &str) -> Result<Vec<NavEdge>> {
    let sql = format!("{EDGE_SELECT} WHERE et.name = ?1");
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([edge_type], map_edge)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_edges_for_nodes_batch(
    conn: &Connection,
    node_ids: &[i64],
) -> Result<Vec<EdgeWithPivot>> {
    let mut out = Vec::new();
    for chunk in node_ids.chunks(450) {
        if chunk.is_empty() {
            continue;
        }
        let ph = placeholders(chunk.len());
        let sql =
            format!("{EDGE_SELECT} WHERE e.source_node_id IN ({ph}) OR e.target_node_id IN ({ph})");
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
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
    let sql =
        format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.name = ?1 AND s.kind = ?2 LIMIT 1");
    conn.query_row(&sql, params![name, kind], |r| map_symbol(r, 0))
        .optional()
        .map_err(TraceError::db)
}

pub fn all_symbols(conn: &Connection) -> Result<Vec<SymbolRow>> {
    let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s ORDER BY s.id");
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| map_symbol(r, 0))
        .map_err(TraceError::db)?;
    collect(rows)
}

/// Implementors of `parent_name`: rows in `symbol_heritage` unioned with rows
/// whose `metadata.extends`/`metadata.implements` names `parent_name`. The
/// union keeps the tool useful before WP-A materializes heritage and remains
/// equivalent once it does (heritage is derived from the same metadata).
pub fn find_implementors(conn: &Connection, parent_name: &str) -> Result<Vec<ImplementorRow>> {
    let mut out: Vec<ImplementorRow> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let sql = format!(
        "SELECT DISTINCT {SYMBOL_COLS}, f.path AS file_path \
         FROM symbol_heritage h \
         JOIN symbols s ON s.id = h.symbol_id \
         JOIN files f ON s.file_id = f.id \
         WHERE h.parent_name = ?1"
    );
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([parent_name], |r| {
            let symbol = map_symbol(r, 0)?;
            let file_path: String = r.get(17)?;
            Ok(ImplementorRow { symbol, file_path })
        })
        .map_err(TraceError::db)?;
    for row in rows {
        let row = row.map_err(TraceError::db)?;
        if seen.insert(row.symbol.id) {
            out.push(row);
        }
    }

    // Metadata fallback/union.
    let symbols = all_symbols(conn)?;
    let files: HashMap<i64, String> =
        get_files_by_ids(conn, &symbols.iter().map(|s| s.file_id).collect::<Vec<_>>())?
            .into_iter()
            .map(|f| (f.id, f.path))
            .collect();
    for sym in symbols {
        if seen.contains(&sym.id) {
            continue;
        }
        let Some(raw) = sym.metadata.as_deref() else {
            continue;
        };
        let Ok(meta) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let mut names: Vec<String> = Vec::new();
        match meta.get("extends") {
            Some(Value::String(s)) => names.push(s.clone()),
            Some(Value::Array(arr)) => {
                names.extend(arr.iter().filter_map(|v| v.as_str().map(str::to_string)))
            }
            _ => {}
        }
        if let Some(Value::Array(arr)) = meta.get("implements") {
            names.extend(arr.iter().filter_map(|v| v.as_str().map(str::to_string)));
        }
        if names.iter().any(|n| n == parent_name) {
            if let Some(path) = files.get(&sym.file_id) {
                seen.insert(sym.id);
                out.push(ImplementorRow {
                    symbol: sym,
                    file_path: path.clone(),
                });
            }
        }
    }
    Ok(out)
}

pub fn traverse_incoming_count(conn: &Connection, node_id: i64, depth: i64) -> Result<i64> {
    let sql = "WITH RECURSIVE traverse(node_id, depth) AS ( \
        SELECT ?1, 0 \
        UNION ALL \
        SELECT e.source_node_id, t.depth + 1 FROM edges e \
        JOIN traverse t ON e.target_node_id = t.node_id WHERE t.depth < ?2 \
    ) SELECT COUNT(DISTINCT e.id) FROM traverse t \
      JOIN edges e ON e.target_node_id = t.node_id WHERE t.depth < ?3";
    conn.query_row(sql, params![node_id, depth, depth], |r| r.get(0))
        .map_err(TraceError::db)
}

pub fn get_co_changes(conn: &Connection, file_path: &str) -> Result<Vec<(String, f64)>> {
    let sql = "SELECT CASE WHEN file_a = ?1 THEN file_b ELSE file_a END AS co_file, confidence \
         FROM co_changes WHERE (file_a = ?1 OR file_b = ?1) \
         AND confidence >= 0.3 AND co_change_count >= 3 \
         ORDER BY confidence DESC LIMIT 15";
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_path], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn tested_file_ids(conn: &Connection) -> Result<HashSet<i64>> {
    let sql = "SELECT DISTINCT CASE \
        WHEN n.node_type = 'file' THEN n.ref_id \
        WHEN n.node_type = 'symbol' THEN (SELECT file_id FROM symbols WHERE id = n.ref_id) \
        END AS fid \
        FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
        JOIN nodes n ON e.target_node_id = n.id WHERE et.name = 'test_covers'";
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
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
    let sql = "SELECT src_n.ref_id AS test_file_id, \
        CASE WHEN tgt_n.node_type = 'file' THEN tgt_n.ref_id \
        WHEN tgt_n.node_type = 'symbol' THEN (SELECT file_id FROM symbols WHERE id = tgt_n.ref_id) \
        END AS source_file_id \
        FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
        JOIN nodes src_n ON e.source_node_id = src_n.id \
        JOIN nodes tgt_n ON e.target_node_id = tgt_n.id \
        WHERE et.name = 'test_covers' AND src_n.node_type = 'file'";
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
        })
        .map_err(TraceError::db)?;
    let mut test_to_sources: HashMap<i64, Vec<i64>> = HashMap::new();
    for row in rows {
        let (test_file_id, source_file_id) = row.map_err(TraceError::db)?;
        if let Some(src) = source_file_id {
            test_to_sources.entry(test_file_id).or_default().push(src);
        }
    }
    let mut result: HashMap<i64, HashSet<String>> = HashMap::new();
    for (test_file_id, source_ids) in test_to_sources {
        let test_symbols = get_symbols_by_file_byte(conn, test_file_id)?;
        let names: HashSet<String> = test_symbols
            .into_iter()
            .map(|s| s.name.to_lowercase())
            .collect();
        for src in source_ids {
            result.entry(src).or_default().extend(names.iter().cloned());
        }
    }
    Ok(result)
}

pub fn call_edge_resolution(conn: &Connection, language: &str) -> Result<(i64, i64)> {
    let sql = "SELECT COUNT(*) AS total, \
        COALESCE(SUM(CASE WHEN e.resolution_tier IN ('scip_resolved','lsp_resolved','ast_resolved') \
        THEN 1 ELSE 0 END), 0) AS resolved \
        FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
        JOIN nodes n ON n.id = e.source_node_id \
        LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id \
        JOIN files f ON f.id = CASE n.node_type WHEN 'symbol' THEN s.file_id WHEN 'file' THEN n.ref_id END \
        WHERE et.name IN ('calls','references') AND f.language = ?1";
    conn.query_row(sql, [language], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(TraceError::db)
}

/// Simple PageRank over resolved edges (20 iterations, d = 0.85, sink mass
/// redistributed evenly), mirroring `src/scoring/pagerank.ts`.
pub fn compute_pagerank(conn: &Connection) -> Result<HashMap<i64, f64>> {
    let edges: Vec<(i64, i64)> = {
        let mut stmt = conn
            .prepare("SELECT source_node_id, target_node_id FROM edges WHERE resolved = 1")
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
