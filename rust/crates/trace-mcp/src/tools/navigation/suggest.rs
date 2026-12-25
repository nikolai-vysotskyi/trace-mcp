// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `suggest_queries` — onboarding helper ported from
//! `src/tools/navigation/suggest.ts`. Shows language/symbol-kind breakdowns,
//! the most-imported files (by in-degree), the most connected symbols
//! (PageRank), and example queries built from real index data.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};

use crate::tools::{Tool, ToolContext};

use super::store;

pub const SUGGEST_QUERIES_DESCRIPTION: &str = "Onboarding helper: shows top imported files, most connected symbols (PageRank), language stats, and example tool calls. Call this first when exploring an unfamiliar project. For a structured project map use get_project_map instead. Read-only. Returns JSON: { topFiles, topSymbols, languageStats, exampleQueries }.";

const PAGERANK_ITERATIONS: usize = 20;
const PAGERANK_DAMPING: f64 = 0.85;

pub struct SuggestQueriesTool;

impl Tool for SuggestQueriesTool {
    fn name(&self) -> &'static str {
        "suggest_queries"
    }

    fn description(&self) -> &'static str {
        SUGGEST_QUERIES_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn supports_toon(&self) -> bool {
        // Suggest queries has no output_format parameter; it never emits TOON.
        false
    }

    fn call(&self, ctx: &ToolContext, _args: &Value) -> Result<Value> {
        suggest_queries(ctx)
    }
}

fn parse_language_breakdown(conn: &rusqlite::Connection) -> Result<Vec<Value>> {
    let mut stmt = conn
        .prepare(
            "SELECT language, COUNT(*) as files FROM files \
             WHERE language IS NOT NULL \
             GROUP BY language ORDER BY files DESC",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let language: String = row.get(0).map_err(TraceError::db)?;
        let files: i64 = row.get(1).map_err(TraceError::db)?;
        out.push(json!({ "language": language, "files": files }));
    }
    Ok(out)
}

fn parse_symbol_kinds(conn: &rusqlite::Connection) -> Result<Vec<Value>> {
    let mut stmt = conn
        .prepare(
            "SELECT kind, COUNT(*) as count FROM symbols \
             GROUP BY kind ORDER BY count DESC LIMIT 15",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let kind: String = row.get(0).map_err(TraceError::db)?;
        let count: i64 = row.get(1).map_err(TraceError::db)?;
        out.push(json!({ "kind": kind, "count": count }));
    }
    Ok(out)
}

/// Compute per-file in-degree over import edges (mirrors TS `buildFileGraph`
/// + `filesByImporters` in `suggestQueries`).
fn import_in_degrees(ctx: &ToolContext) -> Result<Vec<Value>> {
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT \
               CASE WHEN n1.node_type = 'file' THEN n1.ref_id ELSE s1.file_id END AS src_file_id, \
               CASE WHEN n2.node_type = 'file' THEN n2.ref_id ELSE s2.file_id END AS tgt_file_id \
             FROM edges e \
             JOIN edge_types et ON e.edge_type_id = et.id \
             JOIN nodes n1 ON e.source_node_id = n1.id \
             JOIN nodes n2 ON e.target_node_id = n2.id \
             LEFT JOIN symbols s1 ON n1.node_type = 'symbol' AND n1.ref_id = s1.id \
             LEFT JOIN symbols s2 ON n2.node_type = 'symbol' AND n2.ref_id = s2.id \
             WHERE et.name IN ('esm_imports', 'imports', 'py_imports', 'py_reexports') \
             ORDER BY src_file_id, tgt_file_id",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut reverse: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut path_map: HashMap<i64, String> = HashMap::new();
    for file in ctx.store.list_files()? {
        path_map.insert(file.id, file.path);
    }
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let src: Option<i64> = row.get(0).map_err(TraceError::db)?;
        let tgt: Option<i64> = row.get(1).map_err(TraceError::db)?;
        let (Some(src), Some(tgt)) = (src, tgt) else {
            continue;
        };
        if src == tgt {
            continue;
        }
        reverse.entry(tgt).or_default().insert(src);
    }
    let mut entries: Vec<(i64, usize)> = reverse
        .iter()
        .map(|(file_id, importers)| (*file_id, importers.len()))
        .collect();
    // Deterministic ordering for equal in-degrees.
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let out = entries
        .into_iter()
        .take(10)
        .map(|(file_id, count)| {
            let path = path_map
                .get(&file_id)
                .cloned()
                .unwrap_or_else(|| format!("[file:{file_id}]"));
            json!({ "path": path, "importers": count })
        })
        .collect();
    Ok(out)
}

fn top_symbols(ctx: &ToolContext) -> Result<Vec<Value>> {
    let conn = ctx.store.connection();
    let pagerank = ctx
        .store
        .cached_pagerank(PAGERANK_ITERATIONS, PAGERANK_DAMPING)?;
    let mut node_scores: Vec<(i64, f64)> = pagerank.iter().map(|(id, s)| (*id, *s)).collect();
    node_scores.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let top_node_ids: Vec<i64> = node_scores.iter().take(30).map(|(id, _)| *id).collect();
    let refs = store::get_node_refs_rows(conn, &top_node_ids)?;
    let ref_map: HashMap<i64, store::NodeRefRow> = refs.into_iter().map(|r| (r.id, r)).collect();

    let symbol_ref_ids: Vec<i64> = ref_map
        .values()
        .filter(|r| r.node_type == "symbol")
        .map(|r| r.ref_id)
        .collect();
    let symbol_rows = store::get_symbols_by_ids(conn, &symbol_ref_ids)?;
    let symbol_map: HashMap<i64, trace_core::SymbolRow> =
        symbol_rows.into_iter().map(|s| (s.id, s)).collect();

    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen_files: HashSet<i64> = HashSet::new();
    for symbol in symbol_map.values() {
        if seen_files.insert(symbol.file_id) {
            file_ids.push(symbol.file_id);
        }
    }
    let file_rows = store::get_files_by_ids(conn, &file_ids)?;
    let file_map: HashMap<i64, trace_core::FileRow> =
        file_rows.into_iter().map(|f| (f.id, f)).collect();

    let mut out = Vec::new();
    for (node_id, score) in node_scores {
        if out.len() >= 10 {
            break;
        }
        let Some(node_ref) = ref_map.get(&node_id) else {
            continue;
        };
        if node_ref.node_type != "symbol" {
            continue;
        }
        let Some(sym) = symbol_map.get(&node_ref.ref_id) else {
            continue;
        };
        let file_path = file_map
            .get(&sym.file_id)
            .map(|f| f.path.clone())
            .unwrap_or_default();
        let rounded = (score * 1_000_000.0).round() / 1_000_000.0;
        out.push(json!({
            "symbol_id": sym.symbol_id,
            "name": sym.name,
            "kind": sym.kind,
            "file": file_path,
            "pagerank": crate::resources::js_number(rounded),
        }));
    }
    Ok(out)
}

fn suggest_queries(ctx: &ToolContext) -> Result<Value> {
    let stats = crate::resources::index_stats(&ctx.store)?;
    let languages = parse_language_breakdown(ctx.store.connection())?;
    let symbol_kinds = parse_symbol_kinds(ctx.store.connection())?;
    let top_imported = import_in_degrees(ctx)?;
    let top_syms = top_symbols(ctx)?;

    let stat_i64 = |key: &str| stats.get(key).and_then(Value::as_i64).unwrap_or(0);
    let total_routes = stat_i64("totalRoutes");
    let total_symbols = stat_i64("totalSymbols");

    let mut example_queries: Vec<Value> = Vec::new();
    if let Some(first) = top_syms.first() {
        let name = first.get("name").and_then(Value::as_str).unwrap_or("");
        let symbol_id = first.get("symbol_id").and_then(Value::as_str).unwrap_or("");
        example_queries.push(json!({
            "tool": "get_symbol",
            "description": format!("Read the most connected symbol: {name}"),
            "params": { "symbol_id": symbol_id },
        }));
    }
    if top_syms.len() >= 2 {
        let name = top_syms[1]
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("");
        let symbol_id = top_syms[1]
            .get("symbol_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        example_queries.push(json!({
            "tool": "get_change_impact",
            "description": format!("What breaks if {name} changes?"),
            "params": { "symbol_id": symbol_id },
        }));
    }
    if let Some(first_file) = top_imported.first() {
        example_queries.push(json!({
            "tool": "get_outline",
            "description": "Explore the most-imported file",
            "params": { "file_path": first_file.get("path").and_then(Value::as_str).unwrap_or("") },
        }));
    }
    if total_routes > 0 {
        example_queries.push(json!({
            "tool": "get_request_flow",
            "description": "Trace a request through the stack",
            "params": { "method": "GET", "url": "/" },
        }));
    }
    example_queries.push(json!({
        "tool": "get_feature_context",
        "description": "Get AI-ready context for a task",
        "params": { "description": "authentication flow", "token_budget": 8000 },
    }));
    if let Some(first) = top_syms.first() {
        let name = first.get("name").and_then(Value::as_str).unwrap_or("");
        example_queries.push(json!({
            "tool": "search",
            "description": "Signal Fusion search — best ranking via multi-channel WRR (BM25 + PageRank + identity)",
            "params": { "query": name, "fusion": true },
        }));
    }
    if total_symbols > 50 {
        example_queries.push(json!({
            "tool": "get_project_health",
            "description": "One-shot project health triage",
            "params": {},
        }));
    }

    let mut stats_out = Map::new();
    stats_out.insert("files".into(), json!(stat_i64("totalFiles")));
    stats_out.insert("symbols".into(), json!(total_symbols));
    stats_out.insert("edges".into(), json!(stat_i64("totalEdges")));
    stats_out.insert("routes".into(), json!(total_routes));
    stats_out.insert(
        "resource_routes".into(),
        json!(stat_i64("totalResourceRoutes")),
    );
    stats_out.insert(
        "test_fixture_routes".into(),
        json!(stat_i64("totalTestFixtureRoutes")),
    );
    stats_out.insert("components".into(), json!(stat_i64("totalComponents")));

    let mut out = Map::new();
    out.insert("stats".into(), Value::Object(stats_out));
    out.insert("languages".into(), Value::Array(languages));
    out.insert("symbol_kinds".into(), Value::Array(symbol_kinds));
    out.insert("top_imported_files".into(), Value::Array(top_imported));
    out.insert("top_symbols".into(), Value::Array(top_syms));
    out.insert("example_queries".into(), Value::Array(example_queries));
    Ok(Value::Object(out))
}
