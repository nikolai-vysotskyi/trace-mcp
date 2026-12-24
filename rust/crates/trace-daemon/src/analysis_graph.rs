// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Graph data builder for `GET /api/projects/graph` and `/graph/html`.
//!
//! Rust port of the pieces of `src/tools/analysis/visualize.ts` that the REST
//! routes use: `buildGraphData` (file-level and symbol-level builders),
//! `finalize` (label-propagation communities, importance, optional isolation
//! filter, community labels), `enrichWithBottlenecks`
//! (`computeBottlenecksForVizGraph` from `bottlenecks.ts`), and `generateHtml`.
//!
//! The subproject federation layer (`buildSubprojectGraph`) is not ported;
//! the REST handler resolves the project's own store and builds a
//! single-project graph.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use rusqlite::Connection;
use serde::{Serialize, Serializer};

use trace_core::{FileRow, SymbolRow};
use trace_store::Store;

// ── Wire types ───────────────────────────────────────────────────────────

fn serialize_f64_js<S>(value: &f64, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    if value.is_finite() && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0 {
        serializer.serialize_i64(*value as i64)
    } else if value.is_finite() {
        serializer.serialize_f64(*value)
    } else {
        serializer.serialize_none()
    }
}

fn serialize_opt_f64_js<S>(value: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match value {
        Some(v) => serialize_f64_js(v, serializer),
        None => serializer.serialize_none(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VizNode {
    pub id: String,
    pub label: String,
    #[serde(rename = "type")]
    pub node_type: &'static str,
    pub language: Option<String>,
    pub framework_role: Option<String>,
    pub community: i64,
    #[serde(serialize_with = "serialize_f64_js")]
    pub importance: f64,
    #[serde(rename = "isArticulation", skip_serializing_if = "Option::is_none")]
    pub is_articulation: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VizEdge {
    pub source: String,
    pub target: String,
    #[serde(rename = "type")]
    pub edge_type: String,
    pub weight: i64,
    #[serde(
        rename = "bottleneckScore",
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_opt_f64_js"
    )]
    pub bottleneck_score: Option<f64>,
    #[serde(rename = "isBridge", skip_serializing_if = "Option::is_none")]
    pub is_bridge: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VizCommunity {
    pub id: i64,
    pub label: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GraphResult {
    pub nodes: Vec<VizNode>,
    pub edges: Vec<VizEdge>,
    pub communities: Vec<VizCommunity>,
}

#[derive(Debug, Clone)]
pub struct GraphOptions {
    pub scope: String,
    pub depth: i64,
    pub granularity: String,
    pub hide_isolated: bool,
    pub symbol_kinds: Option<Vec<String>>,
    pub max_files: Option<i64>,
    pub max_nodes: Option<i64>,
    pub include_bottlenecks: bool,
}

impl Default for GraphOptions {
    fn default() -> Self {
        Self {
            scope: "project".to_string(),
            depth: 2,
            granularity: "file".to_string(),
            hide_isolated: false,
            symbol_kinds: None,
            max_files: None,
            max_nodes: None,
            include_bottlenecks: false,
        }
    }
}

// ── JS-compatible helpers ────────────────────────────────────────────────

/// JS `Math.round` for non-negative values (half rounds toward +Infinity).
fn js_round(x: f64) -> f64 {
    if x >= 0.0 {
        (x + 0.5).floor()
    } else {
        (x - 0.5).ceil()
    }
}

fn round3(x: f64) -> f64 {
    js_round(x * 1000.0) / 1000.0
}

/// JS `Array.prototype.slice(start, end)` semantics on a slice length.
fn js_slice_bounds(len: usize, start: i64, end: Option<i64>) -> (usize, usize) {
    let len_i = len as i64;
    let norm = |v: i64| -> i64 {
        if v < 0 {
            (len_i + v).max(0)
        } else {
            v.min(len_i)
        }
    };
    let s = norm(start);
    let e = end.map(norm).unwrap_or(len_i);
    if e <= s {
        (s as usize, s as usize)
    } else {
        (s as usize, e as usize)
    }
}

fn js_slice<T: Clone>(items: &[T], start: i64, end: Option<i64>) -> Vec<T> {
    let (s, e) = js_slice_bounds(items.len(), start, end);
    items[s..e].to_vec()
}

// ── Path exclusion / scope matching ──────────────────────────────────────

const GRAPH_EXCLUDE_DIRS: &[&str] = &[
    "node_modules",
    "vendor",
    ".git",
    "dist",
    "build",
    "__pycache__",
    ".venv",
    ".next",
    ".nuxt",
    ".output",
    "coverage",
    ".turbo",
    ".cache",
];

fn is_excluded_path(file_path: &str) -> bool {
    file_path
        .split('/')
        .any(|seg| GRAPH_EXCLUDE_DIRS.contains(&seg))
}

/// Minimal picomatch-style glob matcher (`dot: true`): supports `**`, `*`,
/// `?`, `[...]` classes and `{a,b}` alternation.
fn glob_to_regex(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::from("^");
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    // `**` (optionally followed by `/`)
                    if i + 2 < chars.len() && chars[i + 2] == '/' {
                        out.push_str("(?:.*/)?");
                        i += 3;
                        continue;
                    }
                    out.push_str(".*");
                    i += 2;
                    continue;
                }
                out.push_str("[^/]*");
                i += 1;
            }
            '?' => {
                out.push_str("[^/]");
                i += 1;
            }
            '[' => {
                // Find closing bracket.
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '!' || chars[j] == '^') {
                    j += 1;
                }
                while j < chars.len() && chars[j] != ']' {
                    j += 1;
                }
                if j >= chars.len() {
                    out.push_str("\\[");
                    i += 1;
                } else {
                    let mut class = String::from("[");
                    let mut k = i + 1;
                    if k < chars.len() && (chars[k] == '!' || chars[k] == '^') {
                        class.push('^');
                        k += 1;
                    }
                    while k < j {
                        let ch = chars[k];
                        if ch == '\\' {
                            class.push_str("\\\\");
                        } else {
                            class.push(ch);
                        }
                        k += 1;
                    }
                    class.push(']');
                    out.push_str(&class);
                    i = j + 1;
                }
            }
            '{' => {
                // Find matching closing brace (no nesting).
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '}' {
                    j += 1;
                }
                if j >= chars.len() {
                    out.push_str("\\{");
                    i += 1;
                } else {
                    let inner: String = chars[i + 1..j].iter().collect();
                    let alts: Vec<String> = inner
                        .split(',')
                        .map(|alt| {
                            let sub: String = alt
                                .chars()
                                .map(|ch| match ch {
                                    '.' | '+' | '(' | ')' | '|' | '^' | '$' | '\\' => {
                                        format!("\\{ch}")
                                    }
                                    other => other.to_string(),
                                })
                                .collect();
                            // Allow * inside alternatives via recursive conversion.
                            let inner_re = glob_to_regex(&sub);
                            inner_re
                                .trim_start_matches('^')
                                .trim_end_matches('$')
                                .to_string()
                        })
                        .collect();
                    out.push_str("(?:");
                    out.push_str(&alts.join("|"));
                    out.push(')');
                    i = j + 1;
                }
            }
            other => {
                if "\\.+()|^$".contains(other) {
                    out.push('\\');
                }
                out.push(other);
                i += 1;
            }
        }
    }
    out.push('$');
    out
}

fn glob_match(pattern: &str, path: &str) -> bool {
    match Regex::new(&glob_to_regex(pattern)) {
        Ok(re) => re.is_match(path),
        Err(_) => false,
    }
}

// ── DB helpers (batch queries mirroring the TS repositories) ─────────────

const DEDUPE_CHUNK: usize = 900;
const EDGE_CHUNK: usize = 450;

#[derive(Debug, Clone)]
struct EdgeRowLite {
    source_node_id: i64,
    target_node_id: i64,
    edge_type_id: i64,
    edge_type_name: String,
    metadata: Option<String>,
    pivot_node_id: i64,
}

fn placeholders(n: usize) -> String {
    let mut s = String::with_capacity(n * 2);
    for i in 0..n {
        if i > 0 {
            s.push(',');
        }
        s.push('?');
    }
    s
}

fn get_symbol_file_refs_by_file_ids(
    conn: &Connection,
    file_ids: &[i64],
) -> Result<Vec<(i64, i64)>, String> {
    let mut out = Vec::new();
    for chunk in file_ids.chunks(DEDUPE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT id, file_id FROM symbols WHERE file_id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

/// Ordered `ref_id → node_id` map for one node type (insertion order of rows).
fn get_node_ids_batch(
    conn: &Connection,
    node_type: &str,
    ref_ids: &[i64],
) -> Result<Vec<(i64, i64)>, String> {
    let mut out: Vec<(i64, i64)> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    for chunk in ref_ids.chunks(DEDUPE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT ref_id, id FROM nodes WHERE node_type = ? AND ref_id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(chunk.len() + 1);
        values.push(rusqlite::types::Value::Text(node_type.to_string()));
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (ref_id, node_id) = row.map_err(|e| e.to_string())?;
            if seen.insert(ref_id) {
                out.push((ref_id, node_id));
            }
        }
    }
    Ok(out)
}

fn get_edges_for_nodes_batch(
    conn: &Connection,
    node_ids: &[i64],
) -> Result<Vec<EdgeRowLite>, String> {
    if node_ids.is_empty() {
        return Ok(Vec::new());
    }
    let node_set: HashSet<i64> = node_ids.iter().copied().collect();
    let mut results = Vec::new();
    for chunk in node_ids.chunks(EDGE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let ph = placeholders(chunk.len());
        let sql = format!(
            "SELECT e.source_node_id, e.target_node_id, e.edge_type_id, e.metadata, \
                    et.name AS edge_type_name \
             FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
             WHERE e.source_node_id IN ({ph}) OR e.target_node_id IN ({ph})"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut values: Vec<rusqlite::types::Value> = Vec::with_capacity(chunk.len() * 2);
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        values.extend(chunk.iter().map(|id| rusqlite::types::Value::Integer(*id)));
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (source_node_id, target_node_id, edge_type_id, metadata, edge_type_name) =
                row.map_err(|e| e.to_string())?;
            let pivot_node_id = if node_set.contains(&source_node_id) {
                source_node_id
            } else {
                target_node_id
            };
            results.push(EdgeRowLite {
                source_node_id,
                target_node_id,
                edge_type_id,
                edge_type_name,
                metadata,
                pivot_node_id,
            });
        }
    }
    Ok(results)
}

/// Ordered `node_id → (node_type, ref_id)` entries.
fn get_node_refs_batch(
    conn: &Connection,
    node_ids: &[i64],
) -> Result<Vec<(i64, String, i64)>, String> {
    let mut out: Vec<(i64, String, i64)> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    for chunk in node_ids.chunks(DEDUPE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT id, node_type, ref_id FROM nodes WHERE id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, node_type, ref_id) = row.map_err(|e| e.to_string())?;
            if seen.insert(id) {
                out.push((id, node_type, ref_id));
            }
        }
    }
    Ok(out)
}

const SYMBOL_COLS: &str =
    "id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
    byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, param_count";

fn map_symbol_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SymbolRow> {
    Ok(SymbolRow {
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
    })
}

fn get_symbols_by_ids_ordered(
    conn: &Connection,
    ids: &[i64],
) -> Result<Vec<(i64, SymbolRow)>, String> {
    let mut out: Vec<(i64, SymbolRow)> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    for chunk in ids.chunks(DEDUPE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols WHERE id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), map_symbol_row)
            .map_err(|e| e.to_string())?;
        for row in rows {
            let sym = row.map_err(|e| e.to_string())?;
            match index.get(&sym.id).copied() {
                Some(pos) => out[pos].1 = sym,
                None => {
                    index.insert(sym.id, out.len());
                    out.push((sym.id, sym));
                }
            }
        }
    }
    Ok(out)
}

fn get_symbols_by_file_ids_ordered(
    conn: &Connection,
    file_ids: &[i64],
) -> Result<Vec<SymbolRow>, String> {
    let mut out = Vec::new();
    for chunk in file_ids.chunks(DEDUPE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols WHERE file_id IN ({}) ORDER BY file_id, byte_start",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), map_symbol_row)
            .map_err(|e| e.to_string())?;
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

const FILE_COLS: &str = "id, path, language, framework_role, status, content_hash, byte_length, \
    indexed_at, metadata, workspace, gitignored, mtime_ms";

fn map_file_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: row.get(0)?,
        path: row.get(1)?,
        language: row.get(2)?,
        framework_role: row.get(3)?,
        status: row.get(4)?,
        content_hash: row.get(5)?,
        byte_length: row.get(6)?,
        indexed_at: row.get(7)?,
        metadata: row.get(8)?,
        workspace: row.get(9)?,
        gitignored: row.get(10)?,
        mtime_ms: row.get(11)?,
    })
}

fn get_files_by_ids_ordered(conn: &Connection, ids: &[i64]) -> Result<Vec<(i64, FileRow)>, String> {
    let mut out: Vec<(i64, FileRow)> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    for chunk in ids.chunks(DEDUPE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {FILE_COLS} FROM files WHERE id IN ({})",
            placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), map_file_row)
            .map_err(|e| e.to_string())?;
        for row in rows {
            let file = row.map_err(|e| e.to_string())?;
            match index.get(&file.id).copied() {
                Some(pos) => out[pos].1 = file,
                None => {
                    index.insert(file.id, out.len());
                    out.push((file.id, file));
                }
            }
        }
    }
    Ok(out)
}

fn get_all_files(conn: &Connection) -> Result<Vec<FileRow>, String> {
    let sql = format!("SELECT {FILE_COLS} FROM files");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], map_file_row)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

// ── Graph builders ───────────────────────────────────────────────────────

pub fn build_graph_data(store: &Store, opts: &GraphOptions) -> Result<GraphResult, String> {
    let mut result = build_single_project_graph(store, opts)?;
    if opts.include_bottlenecks {
        enrich_with_bottlenecks(store, &mut result.nodes, &mut result.edges);
    }
    Ok(result)
}

fn build_single_project_graph(store: &Store, opts: &GraphOptions) -> Result<GraphResult, String> {
    let conn = store.connection();
    let all_files = get_all_files(conn)?;
    let all_files: Vec<FileRow> = all_files
        .into_iter()
        .filter(|f| !is_excluded_path(&f.path))
        .collect();

    let mut seed_files: Vec<FileRow> = if opts.scope == "project" {
        all_files
    } else {
        let scope = &opts.scope;
        if scope.contains('*') {
            all_files
                .into_iter()
                .filter(|f| glob_match(scope, &f.path))
                .collect()
        } else if scope.ends_with('/') || !scope.contains('.') {
            let prefix = scope.strip_suffix('/').unwrap_or(scope);
            all_files
                .into_iter()
                .filter(|f| f.path.starts_with(prefix))
                .collect()
        } else {
            all_files.into_iter().filter(|f| f.path == *scope).collect()
        }
    };

    if opts.granularity == "symbol" {
        return build_symbol_graph(conn, &seed_files, opts);
    }

    if let Some(max_files) = opts.max_files {
        if max_files != 0 && (seed_files.len() as i64) > max_files {
            seed_files = js_slice(&seed_files, 0, Some(max_files));
        }
    }
    build_file_graph(conn, &seed_files, opts)
}

fn build_file_graph(
    conn: &Connection,
    seed_files: &[FileRow],
    opts: &GraphOptions,
) -> Result<GraphResult, String> {
    let mut seen_file_ids: HashSet<i64> = HashSet::new();
    let file_ids: Vec<i64> = seed_files
        .iter()
        .filter(|f| seen_file_ids.insert(f.id))
        .map(|f| f.id)
        .collect();

    // 1. Collect ALL symbol node IDs for the seed files.
    let all_symbols = get_symbol_file_refs_by_file_ids(conn, &file_ids)?;
    let sym_ref_ids: Vec<i64> = all_symbols.iter().map(|(id, _)| *id).collect();
    let sym_node_map = get_node_ids_batch(conn, "symbol", &sym_ref_ids)?;
    let sym_node_by_ref: HashMap<i64, i64> = sym_node_map.iter().copied().collect();

    let file_node_map = get_node_ids_batch(conn, "file", &file_ids)?;

    // Reverse: nodeId → fileId for collapsing symbol edges to file level.
    let mut node_id_to_file_id: HashMap<i64, i64> = HashMap::new();
    for (sym_id, file_id) in &all_symbols {
        if let Some(node_id) = sym_node_by_ref.get(sym_id) {
            node_id_to_file_id.insert(*node_id, *file_id);
        }
    }
    for (file_ref, node_id) in &file_node_map {
        node_id_to_file_id.insert(*node_id, *file_ref);
    }

    // 2. Query edges for all seed nodes (symbols + files).
    let mut all_seed_node_ids: Vec<i64> = Vec::new();
    let mut seed_set: HashSet<i64> = HashSet::new();
    for (_, node_id) in &sym_node_map {
        if seed_set.insert(*node_id) {
            all_seed_node_ids.push(*node_id);
        }
    }
    for (_, node_id) in &file_node_map {
        if seed_set.insert(*node_id) {
            all_seed_node_ids.push(*node_id);
        }
    }
    let raw_edges = if all_seed_node_ids.is_empty() {
        Vec::new()
    } else {
        get_edges_for_nodes_batch(conn, &all_seed_node_ids)?
    };

    // 3. Expand frontier by depth at node level.
    let mut visited_nodes: Vec<i64> = all_seed_node_ids.clone();
    let mut visited_set: HashSet<i64> = all_seed_node_ids.iter().copied().collect();
    let mut frontier: Vec<i64> = all_seed_node_ids.clone();
    let mut all_collected_edges: Vec<EdgeRowLite> = raw_edges.clone();

    let mut d = 0i64;
    while d < opts.depth && !frontier.is_empty() {
        let mut next_frontier: Vec<i64> = Vec::new();
        let mut next_set: HashSet<i64> = HashSet::new();
        let batch_edges = if d == 0 {
            raw_edges.clone()
        } else {
            get_edges_for_nodes_batch(conn, &frontier)?
        };
        if d > 0 {
            all_collected_edges.extend(batch_edges.iter().cloned());
        }
        for edge in &batch_edges {
            let other_node = if edge.pivot_node_id == edge.source_node_id {
                edge.target_node_id
            } else {
                edge.source_node_id
            };
            if !visited_set.contains(&other_node) && visited_set.len() < 5000 {
                visited_set.insert(other_node);
                visited_nodes.push(other_node);
                if next_set.insert(other_node) {
                    next_frontier.push(other_node);
                }
            }
        }
        frontier = next_frontier;
        d += 1;
    }

    // Fetch edges for nodes discovered during expansion.
    let uncovered_nodes: Vec<i64> = visited_nodes
        .iter()
        .copied()
        .filter(|n| !seed_set.contains(n))
        .collect();
    if !uncovered_nodes.is_empty() {
        let extra_edges = get_edges_for_nodes_batch(conn, &uncovered_nodes)?;
        all_collected_edges.extend(extra_edges);
    }

    // 4. Resolve all expanded nodes back to files.
    let node_refs = get_node_refs_batch(conn, &visited_nodes)?;
    let mut expanded_file_ids: Vec<i64> = Vec::new();
    let mut expanded_file_set: HashSet<i64> = HashSet::new();
    let mut expanded_symbol_ids: Vec<i64> = Vec::new();
    let mut expanded_symbol_set: HashSet<i64> = HashSet::new();

    for (_, node_type, ref_id) in &node_refs {
        if node_type == "file" {
            if expanded_file_set.insert(*ref_id) {
                expanded_file_ids.push(*ref_id);
            }
        } else if node_type == "symbol" && expanded_symbol_set.insert(*ref_id) {
            expanded_symbol_ids.push(*ref_id);
        }
    }

    let expanded_symbol_rows = if expanded_symbol_ids.is_empty() {
        Vec::new()
    } else {
        get_symbols_by_ids_ordered(conn, &expanded_symbol_ids)?
    };
    let expanded_symbol_map: HashMap<i64, SymbolRow> = expanded_symbol_rows.into_iter().collect();

    for (node_id, node_type, ref_id) in &node_refs {
        if node_type == "symbol" {
            if let Some(sym) = expanded_symbol_map.get(ref_id) {
                node_id_to_file_id.insert(*node_id, sym.file_id);
                if expanded_file_set.insert(sym.file_id) {
                    expanded_file_ids.push(sym.file_id);
                }
            }
        } else if node_type == "file" {
            node_id_to_file_id.insert(*node_id, *ref_id);
        }
    }

    let all_files_by_id_list = get_files_by_ids_ordered(conn, &expanded_file_ids)?;
    let all_files_by_id: HashMap<i64, &FileRow> = all_files_by_id_list
        .iter()
        .map(|(id, file)| (*id, file))
        .collect();

    // 5. Build file-level viz nodes (exclude vendor/node_modules even if reached).
    let mut viz_nodes: Vec<VizNode> = Vec::new();
    let mut viz_node_index: HashMap<String, usize> = HashMap::new();
    for (_, file) in &all_files_by_id_list {
        if viz_node_index.contains_key(&file.path) {
            continue;
        }
        if is_excluded_path(&file.path) {
            continue;
        }
        viz_node_index.insert(file.path.clone(), viz_nodes.len());
        viz_nodes.push(VizNode {
            id: file.path.clone(),
            label: Path::new(&file.path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&file.path)
                .to_string(),
            node_type: "file",
            language: file.language.clone(),
            framework_role: file.framework_role.clone(),
            community: 0,
            importance: 0.0,
            is_articulation: None,
        });
    }

    // 6. Collapse symbol→symbol edges into file→file edges.
    let mut edge_map: Vec<VizEdge> = Vec::new();
    let mut edge_index: HashMap<String, usize> = HashMap::new();
    for edge in &all_collected_edges {
        let Some(src_file_id) = node_id_to_file_id.get(&edge.source_node_id).copied() else {
            continue;
        };
        let Some(tgt_file_id) = node_id_to_file_id.get(&edge.target_node_id).copied() else {
            continue;
        };
        if src_file_id == tgt_file_id {
            continue;
        }
        let (Some(src_file), Some(tgt_file)) = (
            all_files_by_id.get(&src_file_id).copied(),
            all_files_by_id.get(&tgt_file_id).copied(),
        ) else {
            continue;
        };
        let key = format!("{}\u{2192}{}", src_file.path, tgt_file.path);
        if let Some(pos) = edge_index.get(&key).copied() {
            edge_map[pos].weight += 1;
        } else {
            edge_index.insert(key, edge_map.len());
            edge_map.push(VizEdge {
                source: src_file.path.clone(),
                target: tgt_file.path.clone(),
                edge_type: edge.edge_type_name.clone(),
                weight: 1,
                bottleneck_score: None,
                is_bridge: None,
            });
        }
    }

    Ok(finalize(viz_nodes, edge_map, opts.hide_isolated))
}

/// Default viz-node cap for symbol-level graphs. Overridable with
/// `TRACE_MCP_GRAPH_MAX_NODES` (positive integer) or an explicit `maxNodes`
/// query parameter; the response shape is unchanged either way. Kept
/// deliberately small so the default symbol view stays a bounded payload for
/// the daemon and the Graph tab instead of serializing every indexed symbol.
const DEFAULT_GRAPH_MAX_NODES: i64 = 20_000;

fn default_max_viz_nodes() -> i64 {
    static DEFAULT: OnceLock<i64> = OnceLock::new();
    *DEFAULT.get_or_init(|| {
        std::env::var("TRACE_MCP_GRAPH_MAX_NODES")
            .ok()
            .and_then(|raw| raw.trim().parse::<i64>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_GRAPH_MAX_NODES)
    })
}

fn build_symbol_graph(
    conn: &Connection,
    seed_files: &[FileRow],
    opts: &GraphOptions,
) -> Result<GraphResult, String> {
    let max_viz_nodes: i64 = opts.max_nodes.unwrap_or_else(default_max_viz_nodes);
    let file_ids: Vec<i64> = seed_files.iter().map(|f| f.id).collect();

    // Seed file node IDs (import edges are file→file).
    let file_node_map = get_node_ids_batch(conn, "file", &file_ids)?;
    let seed_file_node_ids: Vec<i64> = file_node_map.iter().map(|(_, n)| *n).collect();

    let mut node_id_to_file_id: HashMap<i64, i64> = HashMap::new();
    for (file_ref, node_id) in &file_node_map {
        node_id_to_file_id.insert(*node_id, *file_ref);
    }

    // Expand frontier using file node edges.
    let raw_edges = if seed_file_node_ids.is_empty() {
        Vec::new()
    } else {
        get_edges_for_nodes_batch(conn, &seed_file_node_ids)?
    };
    let mut visited_file_nodes: Vec<i64> = seed_file_node_ids.clone();
    let mut visited_file_set: HashSet<i64> = seed_file_node_ids.iter().copied().collect();
    let mut frontier: Vec<i64> = seed_file_node_ids.clone();
    let mut collected_edges: Vec<EdgeRowLite> = raw_edges.clone();

    let mut d = 0i64;
    while d < opts.depth && !frontier.is_empty() {
        let mut next_frontier: Vec<i64> = Vec::new();
        let mut next_set: HashSet<i64> = HashSet::new();
        let batch_edges = if d == 0 {
            raw_edges.clone()
        } else {
            get_edges_for_nodes_batch(conn, &frontier)?
        };
        if d > 0 {
            collected_edges.extend(batch_edges.iter().cloned());
        }
        for edge in &batch_edges {
            let other_node = if edge.pivot_node_id == edge.source_node_id {
                edge.target_node_id
            } else {
                edge.source_node_id
            };
            if !visited_file_set.contains(&other_node) && visited_file_set.len() < 5000 {
                visited_file_set.insert(other_node);
                visited_file_nodes.push(other_node);
                if next_set.insert(other_node) {
                    next_frontier.push(other_node);
                }
            }
        }
        frontier = next_frontier;
        d += 1;
    }

    // Resolve all visited file nodes to file IDs.
    let file_node_refs = get_node_refs_batch(conn, &visited_file_nodes)?;
    let candidate_file_ref_ids: Vec<i64> = file_node_refs
        .iter()
        .filter(|(_, t, _)| t == "file")
        .map(|(_, _, ref_id)| *ref_id)
        .collect();
    let candidate_files_list = if candidate_file_ref_ids.is_empty() {
        Vec::new()
    } else {
        get_files_by_ids_ordered(conn, &candidate_file_ref_ids)?
    };
    let candidate_files_map: HashMap<i64, FileRow> = candidate_files_list.into_iter().collect();

    let mut connected_file_ids: Vec<i64> = Vec::new();
    let mut connected_file_set: HashSet<i64> = HashSet::new();
    for (node_id, node_type, ref_id) in &file_node_refs {
        if node_type == "file" {
            if let Some(file) = candidate_files_map.get(ref_id) {
                if is_excluded_path(&file.path) {
                    continue;
                }
            }
            node_id_to_file_id.insert(*node_id, *ref_id);
            if connected_file_set.insert(*ref_id) {
                connected_file_ids.push(*ref_id);
            }
        }
    }

    // Determine which files have edges.
    let mut edge_connected_file_ids: HashSet<i64> = HashSet::new();
    for edge in &collected_edges {
        if let Some(fid) = node_id_to_file_id.get(&edge.source_node_id) {
            edge_connected_file_ids.insert(*fid);
        }
        if let Some(fid) = node_id_to_file_id.get(&edge.target_node_id) {
            edge_connected_file_ids.insert(*fid);
        }
    }

    // Load symbols (prioritize files with edges).
    let all_symbols = if connected_file_ids.is_empty() {
        Vec::new()
    } else {
        get_symbols_by_file_ids_ordered(conn, &connected_file_ids)?
    };
    let filtered_symbols: Vec<SymbolRow> = match &opts.symbol_kinds {
        Some(kinds) => all_symbols
            .into_iter()
            .filter(|s| kinds.contains(&s.kind))
            .collect(),
        None => all_symbols,
    };

    let capped_symbols: Vec<SymbolRow> = if (filtered_symbols.len() as i64) > max_viz_nodes {
        let with_edges: Vec<SymbolRow> = filtered_symbols
            .iter()
            .filter(|s| edge_connected_file_ids.contains(&s.file_id))
            .cloned()
            .collect();
        let without_edges: Vec<SymbolRow> = filtered_symbols
            .iter()
            .filter(|s| !edge_connected_file_ids.contains(&s.file_id))
            .cloned()
            .collect();
        let remaining = max_viz_nodes - with_edges.len() as i64;
        if remaining > 0 {
            let mut out = with_edges;
            out.extend(js_slice(&without_edges, 0, Some(remaining)));
            out
        } else {
            js_slice(&with_edges, 0, Some(max_viz_nodes))
        }
    } else {
        filtered_symbols
    };

    let mut symbols_by_id: Vec<(i64, SymbolRow)> = Vec::new();
    let mut symbols_index: HashMap<i64, usize> = HashMap::new();
    for sym in capped_symbols {
        if let Some(pos) = symbols_index.get(&sym.id).copied() {
            symbols_by_id[pos].1 = sym;
        } else {
            symbols_index.insert(sym.id, symbols_by_id.len());
            symbols_by_id.push((sym.id, sym));
        }
    }

    // Symbol-level edges (heritage, etc.) for capped symbols only.
    let capped_sym_ref_ids: Vec<i64> = symbols_by_id.iter().map(|(id, _)| *id).collect();
    let capped_sym_node_map = get_node_ids_batch(conn, "symbol", &capped_sym_ref_ids)?;
    let capped_sym_node_ids: Vec<i64> = capped_sym_node_map
        .iter()
        .map(|(_, node_id)| *node_id)
        .collect();
    let sym_edges = if capped_sym_node_ids.is_empty() {
        Vec::new()
    } else {
        get_edges_for_nodes_batch(conn, &capped_sym_node_ids)?
    };
    collected_edges.extend(sym_edges.iter().cloned());

    // Resolve heritage-connected symbols from OUTSIDE the capped set.
    let mut sym_node_to_sym_id: HashMap<i64, i64> =
        capped_sym_node_map.iter().map(|(r, n)| (*n, *r)).collect();
    let capped_set: HashSet<i64> = capped_sym_node_ids.iter().copied().collect();
    let mut heritage_external_node_ids: Vec<i64> = Vec::new();
    for edge in &sym_edges {
        for nid in [edge.source_node_id, edge.target_node_id] {
            if !capped_set.contains(&nid) && !sym_node_to_sym_id.contains_key(&nid) {
                heritage_external_node_ids.push(nid);
            }
        }
    }
    if !heritage_external_node_ids.is_empty() {
        let ext_refs = get_node_refs_batch(conn, &heritage_external_node_ids)?;
        let mut ext_sym_ids: Vec<i64> = Vec::new();
        for (node_id, node_type, ref_id) in &ext_refs {
            if node_type == "symbol" {
                sym_node_to_sym_id.insert(*node_id, *ref_id);
                ext_sym_ids.push(*ref_id);
            }
        }
        if !ext_sym_ids.is_empty() {
            let ext_syms = get_symbols_by_ids_ordered(conn, &ext_sym_ids)?;
            for (id, sym) in ext_syms {
                match symbols_index.get(&id).copied() {
                    Some(pos) => symbols_by_id[pos].1 = sym,
                    None => {
                        symbols_index.insert(id, symbols_by_id.len());
                        symbols_by_id.push((id, sym));
                    }
                }
            }
        }
    }

    // Build viz nodes.
    let mut all_file_ids: Vec<i64> = Vec::new();
    let mut all_file_set: HashSet<i64> = HashSet::new();
    for (_, sym) in &symbols_by_id {
        if all_file_set.insert(sym.file_id) {
            all_file_ids.push(sym.file_id);
        }
    }
    let files_by_id_list = get_files_by_ids_ordered(conn, &all_file_ids)?;
    let files_by_id: HashMap<i64, FileRow> = files_by_id_list.into_iter().collect();

    let mut viz_nodes: Vec<VizNode> = Vec::new();
    let mut file_id_to_viz_ids: HashMap<i64, Vec<String>> = HashMap::new();
    let mut symbol_id_to_viz_id: HashMap<i64, String> = HashMap::new();
    for (_, sym) in &symbols_by_id {
        let file = files_by_id.get(&sym.file_id);
        if let Some(f) = file {
            if is_excluded_path(&f.path) {
                continue;
            }
        }
        viz_nodes.push(VizNode {
            id: sym.symbol_id.clone(),
            label: sym.name.clone(),
            node_type: "symbol",
            language: file.and_then(|f| f.language.clone()),
            framework_role: file.and_then(|f| f.framework_role.clone()),
            community: 0,
            importance: 0.0,
            is_articulation: None,
        });
        file_id_to_viz_ids
            .entry(sym.file_id)
            .or_default()
            .push(sym.symbol_id.clone());
        symbol_id_to_viz_id.insert(sym.id, sym.symbol_id.clone());
    }

    // Map symbol node IDs to viz IDs for heritage edges.
    let mut node_id_to_viz_id: HashMap<i64, String> = HashMap::new();
    for (node_id, sym_id) in &sym_node_to_sym_id {
        if let Some(viz_id) = symbol_id_to_viz_id.get(sym_id) {
            node_id_to_viz_id.insert(*node_id, viz_id.clone());
        }
    }

    // Symbol name lookup per file (for specifier matching).
    let mut file_symbol_by_name: HashMap<i64, HashMap<String, String>> = HashMap::new();
    for (_, sym) in &symbols_by_id {
        file_symbol_by_name
            .entry(sym.file_id)
            .or_default()
            .insert(sym.name.clone(), sym.symbol_id.clone());
    }

    // Build edges.
    let mut edge_map: Vec<VizEdge> = Vec::new();
    let mut edge_index: HashMap<String, usize> = HashMap::new();
    let mut add_viz_edge = |source: &str, target: &str, edge_type: &str| {
        if source == target {
            return;
        }
        let key = format!("{source}\u{2192}{target}");
        if let Some(pos) = edge_index.get(&key).copied() {
            edge_map[pos].weight += 1;
        } else {
            edge_index.insert(key, edge_map.len());
            edge_map.push(VizEdge {
                source: source.to_string(),
                target: target.to_string(),
                edge_type: edge_type.to_string(),
                weight: 1,
                bottleneck_score: None,
                is_bridge: None,
            });
        }
    };

    let mut seen_edges: HashSet<String> = HashSet::new();
    for edge in &collected_edges {
        let edge_key = format!(
            "{}-{}-{}",
            edge.source_node_id, edge.target_node_id, edge.edge_type_id
        );
        if !seen_edges.insert(edge_key) {
            continue;
        }

        let source_viz = node_id_to_viz_id.get(&edge.source_node_id);
        let target_viz = node_id_to_viz_id.get(&edge.target_node_id);
        if let (Some(sv), Some(tv)) = (source_viz, target_viz) {
            add_viz_edge(sv, tv, &edge.edge_type_name);
            continue;
        }

        let Some(src_file_id) = node_id_to_file_id.get(&edge.source_node_id).copied() else {
            continue;
        };
        let Some(tgt_file_id) = node_id_to_file_id.get(&edge.target_node_id).copied() else {
            continue;
        };
        if src_file_id == tgt_file_id {
            continue;
        }
        let (Some(src_symbols), Some(tgt_symbols)) = (
            file_id_to_viz_ids.get(&src_file_id),
            file_id_to_viz_ids.get(&tgt_file_id),
        ) else {
            continue;
        };
        if src_symbols.is_empty() || tgt_symbols.is_empty() {
            continue;
        }

        let mut matched = false;
        if let Some(meta_raw) = &edge.metadata {
            if let Ok(meta) = serde_json::from_str::<serde_json::Value>(meta_raw) {
                if let Some(specs) = meta.get("specifiers").and_then(|v| v.as_array()) {
                    if !specs.is_empty() {
                        if let Some(tgt_name_map) = file_symbol_by_name.get(&tgt_file_id) {
                            for spec in specs {
                                if let Some(spec_name) = spec.as_str() {
                                    if let Some(tgt_viz) = tgt_name_map.get(spec_name) {
                                        add_viz_edge(
                                            &src_symbols[0],
                                            tgt_viz,
                                            &edge.edge_type_name,
                                        );
                                        matched = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !matched {
            add_viz_edge(&src_symbols[0], &tgt_symbols[0], &edge.edge_type_name);
        }
    }

    Ok(finalize(viz_nodes, edge_map, opts.hide_isolated))
}

// ── Finalize: communities, importance, isolation filter, labels ──────────

fn detect_communities(viz_nodes: &[VizNode], edges: &[VizEdge]) -> Vec<i64> {
    let n = viz_nodes.len();
    let index: HashMap<&str, usize> = viz_nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();
    let mut labels: Vec<i64> = (0..n as i64).collect();

    // Adjacency list in edge insertion order (source→target, target→source).
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for e in edges {
        let s = index.get(e.source.as_str()).copied();
        let t = index.get(e.target.as_str()).copied();
        if let (Some(si), Some(ti)) = (s, t) {
            adj[si].push(ti);
            adj[ti].push(si);
        } else if let Some(si) = s {
            // Target missing from node set: contributes label 0 during propagation.
            adj[si].push(usize::MAX);
        } else if let Some(ti) = t {
            adj[ti].push(usize::MAX);
        }
    }

    for _ in 0..5 {
        for i in 0..n {
            if adj[i].is_empty() {
                continue;
            }
            // Most frequent label among neighbors (insertion-order first wins ties).
            let mut freq: Vec<(i64, usize)> = Vec::new();
            for &nb in &adj[i] {
                let label = if nb == usize::MAX { 0 } else { labels[nb] };
                if let Some(entry) = freq.iter_mut().find(|(l, _)| *l == label) {
                    entry.1 += 1;
                } else {
                    freq.push((label, 1));
                }
            }
            let mut max_label = labels[i];
            let mut max_count = 0usize;
            for (label, count) in freq {
                if count > max_count {
                    max_count = count;
                    max_label = label;
                }
            }
            labels[i] = max_label;
        }
    }

    // Normalize community IDs to 0..N (insertion order of first appearance).
    // Isolated nodes (no incident edges) share one community rather than each
    // becoming its own singleton community: symbol graphs are mostly isolated
    // symbols, and one community per isolated node bloats the JSON payload and
    // made community grouping/labeling quadratic in the number of nodes.
    const ISOLATED_COMMUNITY_KEY: i64 = -1;
    let mut remap: HashMap<i64, i64> = HashMap::new();
    let mut isolated_community: Option<i64> = None;
    for (i, label) in labels.iter_mut().enumerate() {
        let mapped = if adj[i].is_empty() {
            match isolated_community {
                Some(id) => id,
                None => {
                    let id = remap.len() as i64;
                    remap.insert(ISOLATED_COMMUNITY_KEY, id);
                    isolated_community = Some(id);
                    id
                }
            }
        } else {
            let next = remap.len() as i64;
            *remap.entry(*label).or_insert(next)
        };
        *label = mapped;
    }
    labels
}

const COMMUNITY_COLORS: [&str; 10] = [
    "#4e79a7", "#f28e2b", "#e15759", "#76b7b2", "#59a14f", "#edc948", "#b07aa1", "#ff9da7",
    "#9c755f", "#bab0ac",
];

fn auto_label(files: &[&str]) -> String {
    if files.is_empty() {
        return "unknown".to_string();
    }
    let ignore = [
        "src",
        "lib",
        "app",
        "dist",
        "build",
        "node_modules",
        "vendor",
        "index",
    ];
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut order: Vec<&str> = Vec::new();
    for &file in files {
        for part in file.split('/') {
            if part.is_empty() || ignore.contains(&part) || part.contains('.') {
                continue;
            }
            if let Some(count) = counts.get_mut(part) {
                *count += 1;
            } else {
                counts.insert(part, 1);
                order.push(part);
            }
        }
    }
    if order.is_empty() {
        return "root".to_string();
    }
    let mut best_segment = "unknown".to_string();
    let mut best_count = 0usize;
    for seg in order {
        let count = counts.get(seg).copied().unwrap_or(0);
        if count > best_count {
            best_count = count;
            best_segment = seg.to_string();
        }
    }
    best_segment
}

fn dominant_dir(files: &[&str]) -> Vec<String> {
    let mut dirs: HashMap<&str, usize> = HashMap::new();
    for &file in files {
        let Some(cut) = file.rfind('/') else {
            continue;
        };
        if cut == 0 {
            continue;
        }
        let dir = &file[..cut];
        *dirs.entry(dir).or_insert(0) += 1;
    }
    let mut best = "";
    let mut best_count = 0usize;
    for (dir, count) in dirs {
        if count > best_count || (count == best_count && dir < best) {
            best_count = count;
            best = dir;
        }
    }
    if best.is_empty() {
        Vec::new()
    } else {
        best.split('/').map(str::to_string).collect()
    }
}

fn label_communities(file_groups: &[Vec<&str>]) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(file_groups.len());
    for files in file_groups {
        let base = auto_label(files);
        let dir = dominant_dir(files);
        let mut candidates: Vec<String> = vec![base];
        for k in 1..=dir.len() {
            let tail = dir[dir.len() - k..].join("/");
            if !candidates.contains(&tail) {
                candidates.push(tail);
            }
        }
        let label = match candidates.iter().find(|c| !used.contains(*c)) {
            Some(found) => found.clone(),
            None => {
                let longest = candidates
                    .last()
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string());
                let mut n = 2usize;
                while used.contains(&format!("{longest} ({n})")) {
                    n += 1;
                }
                format!("{longest} ({n})")
            }
        };
        used.insert(label.clone());
        out.push(label);
    }
    out
}

fn finalize(mut viz_nodes: Vec<VizNode>, edges: Vec<VizEdge>, hide_isolated: bool) -> GraphResult {
    let labels = detect_communities(&viz_nodes, &edges);
    for (i, node) in viz_nodes.iter_mut().enumerate() {
        node.community = labels.get(i).copied().unwrap_or(0);
    }

    // Importance (degree centrality).
    let mut degree: HashMap<&str, f64> = HashMap::new();
    for e in &edges {
        *degree.entry(e.source.as_str()).or_insert(0.0) += 1.0;
        *degree.entry(e.target.as_str()).or_insert(0.0) += 1.0;
    }
    let max_deg = degree
        .values()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .max(1.0);
    for node in viz_nodes.iter_mut() {
        let d = degree.get(node.id.as_str()).copied().unwrap_or(0.0);
        node.importance = js_round((d / max_deg) * 100.0) / 100.0;
    }

    if hide_isolated {
        let mut connected: HashSet<&str> = HashSet::new();
        for e in &edges {
            connected.insert(e.source.as_str());
            connected.insert(e.target.as_str());
        }
        viz_nodes.retain(|n| connected.contains(n.id.as_str()));
    }

    // Community list with unique labels, largest community first. Grouping is
    // a single linear pass over the nodes (was a linear scan per node over all
    // communities, i.e. quadratic once isolated nodes became communities).
    let mut by_community: HashMap<i64, Vec<usize>> = HashMap::new();
    let mut community_set: Vec<i64> = Vec::new();
    for (i, n) in viz_nodes.iter().enumerate() {
        match by_community.entry(n.community) {
            std::collections::hash_map::Entry::Occupied(mut entry) => entry.get_mut().push(i),
            std::collections::hash_map::Entry::Vacant(entry) => {
                community_set.push(n.community);
                entry.insert(vec![i]);
            }
        }
    }
    let mut ordered: Vec<i64> = community_set.clone();
    ordered.sort_by(|a, b| {
        let ca = by_community.get(a).map_or(0, Vec::len);
        let cb = by_community.get(b).map_or(0, Vec::len);
        cb.cmp(&ca)
    });
    let file_groups: Vec<Vec<&str>> = ordered
        .iter()
        .map(|id| {
            by_community
                .get(id)
                .map(|members| {
                    members
                        .iter()
                        .map(|&i| viz_nodes[i].id.split("::").next().unwrap_or(""))
                        .collect()
                })
                .unwrap_or_default()
        })
        .collect();
    let labels = label_communities(&file_groups);
    let label_by_id: HashMap<i64, String> = ordered.into_iter().zip(labels).collect();

    let communities: Vec<VizCommunity> = community_set
        .iter()
        .map(|id| VizCommunity {
            id: *id,
            label: label_by_id
                .get(id)
                .cloned()
                .unwrap_or_else(|| format!("group-{id}")),
            color: COMMUNITY_COLORS[(*id as usize) % COMMUNITY_COLORS.len()].to_string(),
        })
        .collect();

    GraphResult {
        nodes: viz_nodes,
        edges,
        communities,
    }
}

// ── Bottleneck enrichment (viz-graph variant) ────────────────────────────

const SAMPLING_THRESHOLD: usize = 500;
const MIN_SAMPLE_SIZE: usize = 32;

/// Deterministic PRNG substituted for `Math.random()` in source sampling.
struct Lcg(u64);

impl Lcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
}

struct BottleneckEnrichment {
    edge_scores: HashMap<String, f64>,
    bridges: HashSet<String>,
    articulations: HashSet<String>,
}

fn fetch_viz_co_change_weights(store: &Store, nodes: &[VizNode]) -> HashMap<String, f64> {
    let mut co_change_paths: HashMap<String, f64> = HashMap::new();
    let conn = store.connection();
    let table_exists: bool = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='co_changes'",
            [],
            |row| row.get::<_, String>(0),
        )
        .is_ok();
    if !table_exists {
        return co_change_paths;
    }
    let path_set: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let Ok(mut stmt) =
        conn.prepare("SELECT file_a, file_b, confidence FROM co_changes WHERE confidence > 0")
    else {
        return co_change_paths;
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, f64>(2)?,
        ))
    }) else {
        return co_change_paths;
    };
    for row in rows {
        let Ok((file_a, file_b, confidence)) = row else {
            continue;
        };
        if !path_set.contains(file_a.as_str()) || !path_set.contains(file_b.as_str()) {
            continue;
        }
        co_change_paths.insert(format!("{file_a}|{file_b}"), confidence);
        co_change_paths.insert(format!("{file_b}|{file_a}"), confidence);
    }
    co_change_paths
}

fn compute_bottlenecks_for_viz_graph(
    nodes: &[VizNode],
    edges: &[VizEdge],
    co_change_by_edge: &HashMap<String, f64>,
) -> BottleneckEnrichment {
    let mut str_to_num: HashMap<&str, usize> = HashMap::new();
    let mut num_to_str: Vec<String> = Vec::new();
    for n in nodes {
        if !str_to_num.contains_key(n.id.as_str()) {
            str_to_num.insert(n.id.as_str(), num_to_str.len());
            num_to_str.push(n.id.clone());
        }
    }
    let n = num_to_str.len();

    let mut forward: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut reverse: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut forward_sets: Vec<HashSet<usize>> = vec![HashSet::new(); n];
    for e in edges {
        let Some(&sn) = str_to_num.get(e.source.as_str()) else {
            continue;
        };
        let Some(&tn) = str_to_num.get(e.target.as_str()) else {
            continue;
        };
        if sn == tn {
            continue;
        }
        if forward_sets[sn].insert(tn) {
            forward[sn].push(tn);
        }
        if !reverse[tn].contains(&sn) {
            reverse[tn].push(sn);
        }
    }

    if n == 0 || forward.iter().all(|v| v.is_empty()) {
        return BottleneckEnrichment {
            edge_scores: HashMap::new(),
            bridges: HashSet::new(),
            articulations: HashSet::new(),
        };
    }

    let big_n = n;
    let should_sample = big_n > SAMPLING_THRESHOLD;
    let sample_size = if should_sample {
        MIN_SAMPLE_SIZE.max((big_n as f64).sqrt().ceil() as usize)
    } else {
        big_n
    };

    let betweenness = compute_edge_betweenness(&forward, big_n, should_sample, sample_size);

    // Tarjan bridges + articulation points (undirected).
    let mut undirected_adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (src, targets) in forward.iter().enumerate() {
        for &tgt in targets {
            if !undirected_adj[src].contains(&tgt) {
                undirected_adj[src].push(tgt);
            }
            if !undirected_adj[tgt].contains(&src) {
                undirected_adj[tgt].push(src);
            }
        }
    }
    let (bridge_keys, articulation_nums) = tarjan_bridges_and_articulations(&undirected_adj, n);

    // Translate string-keyed co-change weights to numeric edge keys.
    let mut co_change_num: HashMap<(usize, usize), f64> = HashMap::new();
    for (k, w) in co_change_by_edge {
        let Some(sep) = k.find('|') else {
            continue;
        };
        let src_str = &k[..sep];
        let tgt_str = &k[sep + 1..];
        if let (Some(&sn), Some(&tn)) = (str_to_num.get(src_str), str_to_num.get(tgt_str)) {
            co_change_num.insert((sn, tn), *w);
        }
    }

    let mut bc_max = 0.0f64;
    for v in betweenness.values() {
        if *v > bc_max {
            bc_max = *v;
        }
    }
    let mut cc_max = 0.0f64;
    for v in co_change_num.values() {
        if *v > cc_max {
            cc_max = *v;
        }
    }

    // Raw scores first, then normalize to [0..1].
    let mut raw: Vec<((usize, usize), f64)> = Vec::new();
    let mut score_max = 0.0f64;
    // Iterate betweenness entries in edge insertion order (numeric keys).
    let mut bc_keys: Vec<(usize, usize)> = betweenness.keys().copied().collect();
    bc_keys.sort();
    for key in bc_keys {
        let bc = betweenness[&key];
        let bc_norm = if bc_max > 0.0 { bc / bc_max } else { 0.0 };
        let cc = co_change_num.get(&key).copied().unwrap_or(0.0);
        let cc_norm = if cc_max > 0.0 { cc / cc_max } else { 0.0 };
        let score = bc_norm * (1.0 + cc_norm);
        if score > 0.0 {
            raw.push((key, score));
            if score > score_max {
                score_max = score;
            }
        }
    }

    let mut edge_scores: HashMap<String, f64> = HashMap::new();
    if score_max > 0.0 {
        for ((src_num, tgt_num), score) in raw {
            let src_str = &num_to_str[src_num];
            let tgt_str = &num_to_str[tgt_num];
            edge_scores.insert(format!("{src_str}|{tgt_str}"), round3(score / score_max));
        }
    }

    let mut bridges: HashSet<String> = HashSet::new();
    for (src_num, tgt_num) in bridge_keys {
        if !forward_sets[src_num].contains(&tgt_num) {
            continue;
        }
        bridges.insert(format!("{}|{}", num_to_str[src_num], num_to_str[tgt_num]));
    }

    let mut articulations: HashSet<String> = HashSet::new();
    for num in articulation_nums {
        articulations.insert(num_to_str[num].clone());
    }

    BottleneckEnrichment {
        edge_scores,
        bridges,
        articulations,
    }
}

fn compute_edge_betweenness(
    forward: &[Vec<usize>],
    n: usize,
    should_sample: bool,
    sample_size: usize,
) -> HashMap<(usize, usize), f64> {
    let mut betweenness: HashMap<(usize, usize), f64> = HashMap::new();
    let nodes: Vec<usize> = (0..n).collect();

    let (sources, scale_factor): (Vec<usize>, f64) = if should_sample && sample_size < n {
        let mut rng = Lcg(0x9e3779b97f4a7c15);
        let mut arr = nodes.clone();
        for i in 0..sample_size {
            let j = i + (rng.next_f64() * ((arr.len() - i) as f64)).floor() as usize;
            let j = j.min(arr.len() - 1);
            arr.swap(i, j);
        }
        (
            arr.into_iter().take(sample_size).collect(),
            n as f64 / sample_size as f64,
        )
    } else {
        (nodes, 1.0)
    };

    for s in sources {
        accumulate_brandes(s, forward, &mut betweenness);
    }

    if scale_factor != 1.0 {
        for v in betweenness.values_mut() {
            *v *= scale_factor;
        }
    }
    betweenness
}

fn accumulate_brandes(
    source: usize,
    forward: &[Vec<usize>],
    betweenness: &mut HashMap<(usize, usize), f64>,
) {
    let n = forward.len();
    let mut stack: Vec<usize> = Vec::new();
    let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut sigma: Vec<f64> = vec![0.0; n];
    let mut distance: Vec<i64> = vec![-1; n];

    sigma[source] = 1.0;
    distance[source] = 0;

    let mut queue: Vec<usize> = vec![source];
    let mut head = 0usize;
    while head < queue.len() {
        let v = queue[head];
        head += 1;
        stack.push(v);
        let dv = distance[v];
        let sigma_v = sigma[v];
        for &w in &forward[v] {
            if distance[w] == -1 {
                distance[w] = dv + 1;
                queue.push(w);
            }
            if distance[w] == dv + 1 {
                sigma[w] += sigma_v;
                predecessors[w].push(v);
            }
        }
    }

    let mut delta: Vec<f64> = vec![0.0; n];
    while let Some(w) = stack.pop() {
        if predecessors[w].is_empty() {
            continue;
        }
        let sw = sigma[w];
        let dw = delta[w];
        let preds = std::mem::take(&mut predecessors[w]);
        for v in preds {
            let c = (sigma[v] / sw) * (1.0 + dw);
            delta[v] += c;
            *betweenness.entry((v, w)).or_insert(0.0) += c;
        }
    }
}

fn tarjan_bridges_and_articulations(
    adj: &[Vec<usize>],
    n: usize,
) -> (Vec<(usize, usize)>, Vec<usize>) {
    let mut disc: Vec<i64> = vec![-1; n];
    let mut low: Vec<i64> = vec![0; n];
    let mut bridges: Vec<(usize, usize)> = Vec::new();
    let mut articulations: HashSet<usize> = HashSet::new();
    let mut time: i64 = 0;

    struct Frame {
        v: usize,
        parent: i64,
        neighbors: Vec<usize>,
        iter: usize,
        child_count: usize,
    }

    for root in 0..n {
        if disc[root] != -1 {
            continue;
        }
        let mut stack: Vec<Frame> = Vec::new();
        disc[root] = time;
        low[root] = time;
        time += 1;
        stack.push(Frame {
            v: root,
            parent: -1,
            neighbors: adj[root].clone(),
            iter: 0,
            child_count: 0,
        });

        while !stack.is_empty() {
            let top_idx = stack.len() - 1;
            if stack[top_idx].iter < stack[top_idx].neighbors.len() {
                let w = stack[top_idx].neighbors[stack[top_idx].iter];
                stack[top_idx].iter += 1;
                if disc[w] == -1 {
                    stack[top_idx].child_count += 1;
                    let v = stack[top_idx].v;
                    disc[w] = time;
                    low[w] = time;
                    time += 1;
                    stack.push(Frame {
                        v: w,
                        parent: v as i64,
                        neighbors: adj[w].clone(),
                        iter: 0,
                        child_count: 0,
                    });
                } else if w as i64 != stack[top_idx].parent {
                    let v = stack[top_idx].v;
                    low[v] = low[v].min(disc[w]);
                }
            } else {
                let top = stack.pop().unwrap();
                if stack.is_empty() {
                    if top.child_count >= 2 {
                        articulations.insert(top.v);
                    }
                } else {
                    let parent_idx = stack.len() - 1;
                    let parent_v = stack[parent_idx].v;
                    let child_low = low[top.v];
                    low[parent_v] = low[parent_v].min(child_low);
                    if child_low > disc[parent_v] {
                        bridges.push((parent_v, top.v));
                        bridges.push((top.v, parent_v));
                    }
                    if stack[parent_idx].parent != -1 && child_low >= disc[parent_v] {
                        articulations.insert(parent_v);
                    }
                }
            }
        }
    }

    let mut arts: Vec<usize> = articulations.into_iter().collect();
    arts.sort_unstable();
    (bridges, arts)
}

fn enrich_with_bottlenecks(store: &Store, nodes: &mut [VizNode], edges: &mut [VizEdge]) {
    if nodes.is_empty() || edges.is_empty() {
        return;
    }
    let co_change_by_edge = if nodes[0].node_type == "file" {
        let path_map = fetch_viz_co_change_weights(store, nodes);
        let mut out = HashMap::new();
        for e in edges.iter() {
            let key = format!("{}|{}", e.source, e.target);
            if let Some(w) = path_map.get(&key) {
                out.insert(key, *w);
            }
        }
        out
    } else {
        HashMap::new()
    };

    let enrichment = compute_bottlenecks_for_viz_graph(nodes, edges, &co_change_by_edge);
    for e in edges.iter_mut() {
        let key = format!("{}|{}", e.source, e.target);
        if let Some(score) = enrichment.edge_scores.get(&key) {
            e.bottleneck_score = Some(*score);
        }
        if enrichment.bridges.contains(&key) {
            e.is_bridge = Some(true);
        }
    }
    for n in nodes.iter_mut() {
        if enrichment.articulations.contains(&n.id) {
            n.is_articulation = Some(true);
        }
    }
}

// ── HTML generation ──────────────────────────────────────────────────────

const GRAPH_TEMPLATE_HTML: &str = include_str!("graph_template.html");

/// Render the self-contained D3 HTML page (port of `generateHtml`).
pub fn generate_html(result: &GraphResult, layout: &str, highlight_depth: Option<i64>) -> String {
    let data = serde_json::to_string(result).unwrap_or_else(|_| "{}".to_string());
    let highlight = highlight_depth.unwrap_or(1);
    GRAPH_TEMPLATE_HTML
        .replacen("__TRACE_GRAPH_DATA__", &data, 1)
        .replacen(
            "__TRACE_GRAPH_LAYOUT__",
            &serde_json::to_string(layout).unwrap_or_else(|_| "\"force\"".to_string()),
            1,
        )
        .replacen("__TRACE_GRAPH_HIGHLIGHT_DEPTH__", &highlight.to_string(), 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_double_star_and_extensions() {
        assert!(glob_match("src/**/*.ts", "src/a/b.ts"));
        assert!(glob_match("src/*.ts", "src/a.ts"));
        assert!(!glob_match("src/*.ts", "src/a/b.ts"));
        assert!(glob_match("**/*.{ts,tsx}", "pkg/x.tsx"));
        assert!(glob_match("src/app/*.ts", "src/app/main.ts"));
    }

    #[test]
    fn js_slice_handles_negative_bounds() {
        let items = vec![1, 2, 3, 4, 5];
        assert_eq!(js_slice(&items, 0, Some(-1)), vec![1, 2, 3, 4]);
        assert_eq!(js_slice(&items, 1, Some(3)), vec![2, 3]);
        assert_eq!(js_slice(&items, 0, Some(99)), vec![1, 2, 3, 4, 5]);
    }

    #[test]
    fn excluded_paths_split_on_slash() {
        assert!(is_excluded_path("node_modules/pkg/index.js"));
        assert!(is_excluded_path("a/b/.git/HEAD"));
        assert!(!is_excluded_path("src/graph/build.ts"));
    }

    #[test]
    fn label_ladder_disambiguates_duplicate_segments() {
        let groups = vec![vec!["packages/a/index.ts"], vec!["packages/b/index.ts"]];
        let labels = label_communities(&groups);
        assert_eq!(labels.len(), 2);
        assert_ne!(labels[0], labels[1]);
    }

    use trace_core::{EdgeSpec, NodeRef};
    use trace_store::RawSymbol;

    fn symbol_file(fi: usize) -> String {
        format!("src/module_{}/file_{fi}.ts", fi / 50)
    }

    fn symbol_id(fi: usize, si: usize) -> String {
        format!("{}::sym{si}#function", symbol_file(fi))
    }

    fn seed_symbol_store(files: usize, symbols_per_file: usize) -> Store {
        let store = Store::open_in_memory().unwrap();
        for fi in 0..files {
            let file_id = store
                .insert_file(
                    &symbol_file(fi),
                    Some("typescript"),
                    Some("hash"),
                    Some(100),
                    None,
                    None,
                )
                .unwrap();
            let symbols: Vec<RawSymbol> = (0..symbols_per_file)
                .map(|si| RawSymbol {
                    symbol_id: Some(symbol_id(fi, si)),
                    name: format!("sym{si}"),
                    kind: "function".to_string(),
                    ..Default::default()
                })
                .collect();
            store.insert_symbols(file_id, symbols).unwrap();
        }
        store
    }

    fn symbol_graph_options(max_nodes: Option<i64>) -> GraphOptions {
        GraphOptions {
            scope: "project".to_string(),
            depth: 2,
            granularity: "symbol".to_string(),
            hide_isolated: false,
            symbol_kinds: None,
            max_files: None,
            max_nodes,
            include_bottlenecks: false,
        }
    }

    #[test]
    fn symbol_graph_merges_isolated_nodes_into_one_community() {
        let store = seed_symbol_store(400, 5);
        let edge = EdgeSpec::new(
            NodeRef::Symbol(symbol_id(0, 0)),
            NodeRef::Symbol(symbol_id(1, 0)),
            "calls",
        );
        store.insert_edge(&edge).unwrap();

        let graph = build_graph_data(&store, &symbol_graph_options(Some(5_000))).unwrap();
        assert_eq!(graph.nodes.len(), 2_000);
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(
            graph.communities.len(),
            2,
            "expected one connected community plus one shared isolated community"
        );
        let connected_community = graph
            .nodes
            .iter()
            .find(|node| node.id == symbol_id(0, 0))
            .unwrap()
            .community;
        let isolated_communities: HashSet<i64> = graph
            .nodes
            .iter()
            .filter(|node| node.id != symbol_id(0, 0) && node.id != symbol_id(1, 0))
            .map(|node| node.community)
            .collect();
        assert_eq!(
            isolated_communities.len(),
            1,
            "isolated nodes must not each become a community"
        );
        assert!(!isolated_communities.contains(&connected_community));
        assert!(graph
            .communities
            .iter()
            .all(|community| !community.label.is_empty() && community.color.starts_with('#')));
    }

    #[test]
    fn symbol_graph_default_cap_is_bounded_and_explicit_max_nodes_wins() {
        let store = Store::open_in_memory().unwrap();
        let file_id = store
            .insert_file(
                "src/big.ts",
                Some("typescript"),
                Some("hash"),
                Some(100),
                None,
                None,
            )
            .unwrap();
        let default_cap = usize::try_from(DEFAULT_GRAPH_MAX_NODES).unwrap();
        let symbols: Vec<RawSymbol> = (0..default_cap + 1)
            .map(|i| RawSymbol {
                symbol_id: Some(format!("src/big.ts::sym{i}#function")),
                name: format!("sym{i}"),
                kind: "function".to_string(),
                ..Default::default()
            })
            .collect();
        store.insert_symbols(file_id, symbols).unwrap();

        let default_graph = build_graph_data(&store, &symbol_graph_options(None)).unwrap();
        assert_eq!(default_graph.nodes.len(), default_cap);
        assert_eq!(default_graph.communities.len(), 1);

        let explicit = build_graph_data(&store, &symbol_graph_options(Some(100))).unwrap();
        assert_eq!(explicit.nodes.len(), 100);
        assert_eq!(explicit.communities.len(), 1);
    }
}
