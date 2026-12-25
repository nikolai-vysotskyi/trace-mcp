// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F4 — framework + advanced MCP tool families.
//!
//! Ported from `src/tools/register/framework.ts` and
//! `src/tools/register/advanced.ts`. Every tool registers with the exact TS
//! name, description and JSON input schema (captured in [`F4_TOOLS_JSON`]).
//! Tools whose data source is absent from the Rust index (multi-repo topology,
//! OTLP runtime intelligence, git-backed predictive intelligence) return a
//! clear `unsupported` error instead of pretending the answer is empty.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};

use trace_core::{Result, SymbolRow, TraceError};
use trace_store::Store;

use super::search::compute_repo_freshness;
use super::verdict;
use super::{Tool, ToolContext, ToolRegistry};

// ── Spec registry ───────────────────────────────────────────────────────────

struct F4Spec {
    name: &'static str,
    description: &'static str,
    schema: Value,
}

fn specs() -> &'static [F4Spec] {
    static SPECS: OnceLock<Vec<F4Spec>> = OnceLock::new();
    SPECS.get_or_init(|| {
        let raw: Value =
            serde_json::from_str(F4_TOOLS_JSON).expect("embedded F4 tool manifest is valid JSON");
        raw.as_array()
            .expect("F4 manifest is an array")
            .iter()
            .map(|entry| {
                let name = Box::leak(
                    entry["name"]
                        .as_str()
                        .expect("tool name")
                        .to_string()
                        .into_boxed_str(),
                );
                let description = Box::leak(
                    entry["description"]
                        .as_str()
                        .expect("tool description")
                        .to_string()
                        .into_boxed_str(),
                );
                F4Spec {
                    name,
                    description,
                    schema: entry["input_schema"].clone(),
                }
            })
            .collect()
    })
}

fn spec(index: usize) -> &'static F4Spec {
    &specs()[index]
}

/// Names of all 59 framework/advanced tools, in registration order.
pub fn tool_names() -> Vec<&'static str> {
    specs().iter().map(|spec| spec.name).collect()
}

/// Append all 59 framework/advanced tools to a registry.
pub fn register(registry: &mut ToolRegistry) {
    for index in 0..specs().len() {
        registry.register(Box::new(FamilyTool { index }));
    }
}

struct FamilyTool {
    index: usize,
}

impl Tool for FamilyTool {
    fn name(&self) -> &'static str {
        spec(self.index).name
    }

    fn description(&self) -> &'static str {
        spec(self.index).description
    }

    fn input_schema(&self) -> Value {
        spec(self.index).schema.clone()
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let obj = require_object(args)?;
        validate_tool_args(&spec(self.index).schema, obj)?;
        dispatch(spec(self.index).name, ctx, args)
    }

    fn error_payload(&self, ctx: &ToolContext, args: &Value, err: &TraceError) -> Option<Value> {
        if self.name() == "find_usages" {
            return find_usages_error_payload(ctx, args, err);
        }
        None
    }
}

fn find_usages_error_payload(ctx: &ToolContext, args: &Value, err: &TraceError) -> Option<Value> {
    if !err.is_not_found() {
        return None;
    }
    let args = args.as_object()?;
    let minimal = args.get("detail_level").and_then(Value::as_str) == Some("minimal");
    let raw_file = args
        .get("file_path")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            let input = args
                .get("symbol_id")
                .or_else(|| args.get("fqn"))
                .and_then(Value::as_str)?;
            input.split_once("::").map(|(file, _)| file.to_string())
        });
    let conn = ctx.store.connection();
    let signals =
        verdict::lookup_error_signals(conn, &ctx.project_root, false, raw_file.as_deref());
    Some(verdict::error_payload(err, &signals, minimal))
}

fn dispatch(name: &str, ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    match name {
        // framework.ts
        "get_component_tree" => get_component_tree(ctx, args),
        "get_request_flow" => get_request_flow(ctx, args),
        "get_middleware_chain" => get_middleware_chain(ctx, args),
        "get_module_graph" => get_module_graph(ctx, args),
        "get_di_tree" => get_di_tree(ctx, args),
        "get_navigation_graph" => get_navigation_graph(ctx, args),
        "get_screen_context" => get_screen_context(ctx, args),
        "get_model_context" => get_model_context(ctx, args),
        "get_schema" => get_schema(ctx, args),
        "get_event_graph" => get_event_graph(ctx, args),
        "find_usages" => find_usages(ctx, args),
        "get_call_graph" => get_call_graph(ctx, args),
        "get_tests_for" => get_tests_for(ctx, args),
        "get_livewire_context" => get_livewire_context(ctx, args),
        "get_nova_resource" => get_nova_resource(ctx, args),
        "get_state_stores" => get_state_stores(ctx, args),
        // advanced.ts — topology (no topology store in this build)
        "get_service_map"
        | "get_cross_service_impact"
        | "get_api_contract"
        | "get_service_deps"
        | "get_contract_drift"
        | "get_federation_impact"
        | "get_subproject_graph"
        | "get_subproject_impact"
        | "subproject_add_repo"
        | "subproject_sync"
        | "detect_topic_tunnels"
        | "get_subproject_clients"
        | "get_contract_versions"
        | "visualize_subproject_topology" => unsupported_topology(name),
        "discover_claude_sessions" => discover_claude_sessions(ctx, args),
        // advanced.ts — runtime intelligence (no OTLP ingestion)
        "get_runtime_profile"
        | "get_runtime_call_graph"
        | "get_endpoint_analytics"
        | "get_runtime_deps" => Err(TraceError::Unsupported(format!(
            "{name}: runtime intelligence (OTLP trace ingestion) is not available in this build"
        ))),
        "discover_hermes_sessions" => Err(TraceError::Unsupported(
            "discover_hermes_sessions: Hermes session provider is not ported yet".into(),
        )),
        // advanced.ts — intent / domains
        "query_by_intent" => query_by_intent(ctx, args),
        "get_domain_map" => get_domain_map(ctx, args),
        "get_domain_context" => get_domain_context(ctx, args),
        "get_cross_domain_deps" => get_cross_domain_deps(ctx, args),
        // advanced.ts — graph
        "graph_query" => graph_query(ctx, args),
        "traverse_graph" => traverse_graph(ctx, args),
        "get_dataflow" => get_dataflow(ctx, args),
        "snapshot_graph" => snapshot_graph(ctx, args),
        "list_graph_snapshots" => list_graph_snapshots(ctx),
        "diff_graph_snapshots" => diff_graph_snapshots(ctx, args),
        "get_graph_timeline" => Err(TraceError::Unsupported(
            "get_graph_timeline: git-history timeline sampling is not ported yet".into(),
        )),
        "export_graph" => export_graph(ctx, args),
        "visualize_graph" => visualize_graph(ctx, args),
        "get_dependency_diagram" => get_dependency_diagram(ctx, args),
        "search_text" => search_text(ctx, args),
        // advanced.ts — predictive intelligence (git-backed)
        "predict_bugs"
        | "detect_drift"
        | "get_tech_debt"
        | "assess_change_risk"
        | "get_file_health_timeline" => Err(TraceError::Unsupported(format!(
            "{name}: git-backed predictive intelligence is not ported yet"
        ))),
        "get_health_trends" => get_health_trends(ctx, args),
        // advanced.ts — workspaces
        "get_workspace_map" => get_workspace_map(ctx, args),
        "get_cross_workspace_impact" => get_cross_workspace_impact(ctx, args),
        other => Err(TraceError::Unsupported(format!(
            "{other}: not implemented in the framework/advanced tool family"
        ))),
    }
}

fn unsupported_topology(name: &str) -> Result<Value> {
    Err(TraceError::Unsupported(format!(
        "{name}: multi-repo topology store is not available in this build (framework/advanced family)"
    )))
}

fn validate_tool_args(schema: &Value, args: &Map<String, Value>) -> Result<()> {
    if let Some(required) = schema.get("required").and_then(|v| v.as_array()) {
        for key in required.iter().filter_map(|v| v.as_str()) {
            if !args.contains_key(key) || args.get(key).is_some_and(|v| v.is_null()) {
                return Err(TraceError::InvalidInput(format!(
                    "missing required argument: {key}"
                )));
            }
        }
    }
    let Some(props) = schema.get("properties").and_then(|v| v.as_object()) else {
        return Ok(());
    };
    for (key, value) in args {
        if value.is_null() {
            continue;
        }
        let Some(prop_schema) = props.get(key) else {
            continue;
        };
        validate_schema_value(key, prop_schema, value)?;
    }
    Ok(())
}

fn validate_schema_value(path: &str, schema: &Value, value: &Value) -> Result<()> {
    let Some(kind) = schema.get("type").and_then(|v| v.as_str()) else {
        return Ok(());
    };
    match kind {
        "string" => {
            let Some(s) = value.as_str() else {
                return Err(TraceError::InvalidInput(format!("{path} must be a string")));
            };
            if let Some(min) = schema.get("minLength").and_then(|v| v.as_u64()) {
                if (s.chars().count() as u64) < min {
                    return Err(TraceError::InvalidInput(format!(
                        "{path} must be at least {min} characters"
                    )));
                }
            }
            if let Some(max) = schema.get("maxLength").and_then(|v| v.as_u64()) {
                if (s.chars().count() as u64) > max {
                    return Err(TraceError::InvalidInput(format!(
                        "{path} must be at most {max} characters"
                    )));
                }
            }
            if let Some(list) = schema.get("enum").and_then(|v| v.as_array()) {
                if !list.iter().any(|item| item.as_str() == Some(s)) {
                    return Err(TraceError::InvalidInput(format!(
                        "{path} must be one of the allowed values"
                    )));
                }
            }
        }
        "integer" => {
            let Some(n) = value.as_i64() else {
                return Err(TraceError::InvalidInput(format!(
                    "{path} must be an integer"
                )));
            };
            if let Some(min) = schema.get("minimum").and_then(|v| v.as_i64()) {
                if n < min {
                    return Err(TraceError::InvalidInput(format!("{path} must be >= {min}")));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(|v| v.as_i64()) {
                if n > max {
                    return Err(TraceError::InvalidInput(format!("{path} must be <= {max}")));
                }
            }
        }
        "number" => {
            let Some(n) = value.as_f64() else {
                return Err(TraceError::InvalidInput(format!("{path} must be a number")));
            };
            if let Some(min) = schema.get("minimum").and_then(|v| v.as_f64()) {
                if n < min {
                    return Err(TraceError::InvalidInput(format!("{path} must be >= {min}")));
                }
            }
            if let Some(max) = schema.get("maximum").and_then(|v| v.as_f64()) {
                if n > max {
                    return Err(TraceError::InvalidInput(format!("{path} must be <= {max}")));
                }
            }
        }
        "boolean" => {
            if !value.is_boolean() {
                return Err(TraceError::InvalidInput(format!(
                    "{path} must be a boolean"
                )));
            }
        }
        "array" => {
            let Some(items) = value.as_array() else {
                return Err(TraceError::InvalidInput(format!("{path} must be an array")));
            };
            if let Some(item_schema) = schema.get("items") {
                for (i, item) in items.iter().enumerate() {
                    validate_schema_value(&format!("{path}[{i}]"), item_schema, item)?;
                }
            }
        }
        "object" => {
            let Some(obj) = value.as_object() else {
                return Err(TraceError::InvalidInput(format!(
                    "{path} must be an object"
                )));
            };
            validate_tool_args(schema, obj)?;
        }
        _ => {}
    }
    Ok(())
}

// ── Argument helpers ────────────────────────────────────────────────────────

fn require_object(args: &Value) -> Result<&Map<String, Value>> {
    match args {
        Value::Object(map) => Ok(map),
        _ => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
    }
}

fn req_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.as_str()),
        Some(Value::String(_)) => Err(TraceError::InvalidInput(format!("{key} must not be empty"))),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn opt_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.is_empty() {
                Ok(None)
            } else {
                Ok(Some(s.clone()))
            }
        }
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn opt_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a boolean"))),
    }
}

fn opt_i64(args: &Map<String, Value>, key: &str) -> Result<Option<i64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| TraceError::InvalidInput(format!("{key} must be an integer"))),
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an integer"
        ))),
    }
}

fn opt_str_list(args: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(TraceError::InvalidInput(format!(
                        "{key} must be an array of strings"
                    )));
                };
                out.push(s.to_string());
            }
            Ok(Some(out))
        }
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an array of strings"
        ))),
    }
}

fn clamp_i64(value: Option<i64>, default: i64, min: i64, max: i64) -> i64 {
    value.unwrap_or(default).clamp(min, max)
}

/// Preserve first-seen order while dropping duplicates.
fn dedup_preserve<T: Eq + std::hash::Hash + Clone>(items: Vec<T>) -> Vec<T> {
    let mut seen: HashSet<T> = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

/// Bounded "available: a, b, c (+N more)" suffix for NotFound messages.
fn candidates_suffix(label: &str, candidates: &[String]) -> String {
    if candidates.is_empty() {
        return String::new();
    }
    let shown: Vec<&str> = candidates.iter().take(8).map(String::as_str).collect();
    let more = candidates.len().saturating_sub(shown.len());
    if more > 0 {
        format!("; {label}: {} (+{more} more)", shown.join(", "))
    } else {
        format!("; {label}: {}", shown.join(", "))
    }
}

/// Dedup JSON entries by an extracted key, preserving first-seen order.
fn dedup_values_by_key(items: Vec<Value>, key: impl Fn(&Value) -> String) -> Vec<Value> {
    let mut seen: HashSet<String> = HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(key(&item)) {
            out.push(item);
        }
    }
    out
}

// ── SQLite / graph helpers ──────────────────────────────────────────────────

#[derive(Debug, Clone)]
#[allow(dead_code)]
struct EdgeLite {
    source_node_id: i64,
    target_node_id: i64,
    edge_type: String,
    resolution_tier: String,
    resolved: i64,
    confidence: f64,
    metadata: Option<String>,
}

#[derive(Debug, Clone)]
struct NodeDesc {
    id: String,
    kind: String,
    name: String,
}

type FileKey = (i64, String, Option<String>, Option<String>);
type ComponentParts = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);
type RnScreenRow = (
    i64,
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);
type StateRouteRow = (String, String, Option<String>, Option<String>, Option<i64>);
type SubEdgeNames = (Vec<String>, Vec<String>, Vec<String>, Vec<String>);
type ExportEdgeRow = (i64, i64, i64, String, f64);
type HealthRow = (
    String,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
    Option<f64>,
);

fn node_id_of(conn: &rusqlite::Connection, node_type: &str, ref_id: i64) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        params![node_type, ref_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(TraceError::db)
}

fn graph_stats(conn: &rusqlite::Connection) -> Result<(i64, i64)> {
    let files: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .map_err(TraceError::db)?;
    let symbols: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
        .map_err(TraceError::db)?;
    Ok((files, symbols))
}

fn edges_by_type(conn: &rusqlite::Connection, name: &str) -> Result<Vec<EdgeLite>> {
    let mut stmt = conn
        .prepare(
            "SELECT e.source_node_id, e.target_node_id, et.name, e.resolution_tier, \
                    e.resolved, e.confidence, e.metadata \
             FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE et.name = ?1 ORDER BY e.id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt.query_map([name], map_edge).map_err(TraceError::db)?;
    collect_rows(rows)
}

fn outgoing_edges(conn: &rusqlite::Connection, node_id: i64) -> Result<Vec<EdgeLite>> {
    let mut stmt = conn
        .prepare(
            "SELECT e.source_node_id, e.target_node_id, et.name, e.resolution_tier, \
                    e.resolved, e.confidence, e.metadata \
             FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE e.source_node_id = ?1 ORDER BY e.id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], map_edge)
        .map_err(TraceError::db)?;
    collect_rows(rows)
}

fn incoming_edges(conn: &rusqlite::Connection, node_id: i64) -> Result<Vec<EdgeLite>> {
    let mut stmt = conn
        .prepare(
            "SELECT e.source_node_id, e.target_node_id, et.name, e.resolution_tier, \
                    e.resolved, e.confidence, e.metadata \
             FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE e.target_node_id = ?1 ORDER BY e.id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], map_edge)
        .map_err(TraceError::db)?;
    collect_rows(rows)
}

fn map_edge(row: &rusqlite::Row<'_>) -> rusqlite::Result<EdgeLite> {
    Ok(EdgeLite {
        source_node_id: row.get(0)?,
        target_node_id: row.get(1)?,
        edge_type: row.get(2)?,
        resolution_tier: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        resolved: row.get::<_, Option<i64>>(4)?.unwrap_or(1),
        confidence: row.get::<_, Option<f64>>(5)?.unwrap_or(0.95),
        metadata: row.get(6)?,
    })
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn infer_resolution(edge: &EdgeLite) -> &'static str {
    match edge.resolution_tier.as_str() {
        "scip_resolved" => "scip_resolved",
        "lsp_resolved" => "lsp_resolved",
        "ast_resolved" => "ast_resolved",
        "ast_inferred" => "ast_inferred",
        "text_matched" => "text_matched",
        _ => {
            if edge.resolved == 0 {
                "text_matched"
            } else if edge.edge_type == "imports" || edge.edge_type == "esm_imports" {
                "ast_inferred"
            } else {
                "ast_resolved"
            }
        }
    }
}

fn resolution_rank(tier: &str) -> u8 {
    match tier {
        "scip_resolved" => 0,
        "lsp_resolved" => 1,
        "ast_resolved" => 2,
        "ast_inferred" => 3,
        _ => 4,
    }
}

fn empty_tiers() -> [i64; 5] {
    [0; 5]
}

fn bump_tier(tiers: &mut [i64; 5], tier: &str) {
    let idx = resolution_rank(tier) as usize;
    tiers[idx.min(4)] += 1;
}

fn tiers_json(tiers: &[i64; 5]) -> Value {
    json!({
        "scip_resolved": tiers[0],
        "lsp_resolved": tiers[1],
        "ast_resolved": tiers[2],
        "ast_inferred": tiers[3],
        "text_matched": tiers[4],
    })
}

fn describe_node(conn: &rusqlite::Connection, node_id: i64) -> Result<Option<NodeDesc>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    let Some((node_type, ref_id)) = row else {
        return Ok(None);
    };
    if node_type == "symbol" {
        let sym: Option<(String, String)> = conn
            .query_row(
                "SELECT symbol_id, name FROM symbols WHERE id = ?1",
                [ref_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(TraceError::db)?;
        return Ok(sym.map(|(id, name)| NodeDesc {
            id,
            kind: "symbol".into(),
            name,
        }));
    }
    if node_type == "file" {
        let path: Option<String> = conn
            .query_row("SELECT path FROM files WHERE id = ?1", [ref_id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(TraceError::db)?;
        return Ok(path.map(|p| NodeDesc {
            name: p.rsplit('/').next().unwrap_or(&p).to_string(),
            id: p,
            kind: "file".into(),
        }));
    }
    Ok(None)
}

fn symbol_by_id(conn: &rusqlite::Connection, id: i64) -> Result<Option<SymbolRow>> {
    let row = conn
        .query_row(
            "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                    byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                    param_count FROM symbols WHERE id = ?1",
            [id],
            map_symbol,
        )
        .optional()
        .map_err(TraceError::db)?;
    Ok(row)
}

fn file_path_by_id(conn: &rusqlite::Connection, id: i64) -> Result<Option<String>> {
    conn.query_row("SELECT path FROM files WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(TraceError::db)
}

fn map_symbol(row: &rusqlite::Row<'_>) -> rusqlite::Result<SymbolRow> {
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

fn fold_to_relative(root: &Path, input: &str) -> String {
    let normalized = input.replace('\\', "/");
    let path = Path::new(&normalized);
    if path.is_absolute() {
        if let Ok(stripped) = path.strip_prefix(root) {
            return stripped.to_string_lossy().replace('\\', "/");
        }
        let abs = trace_core::normalize_abs(path);
        if let Ok(stripped) = abs.strip_prefix(root) {
            return stripped.to_string_lossy().replace('\\', "/");
        }
        return normalized.trim_start_matches('/').to_string();
    }
    let mut s = normalized.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    s.to_string()
}

fn resolve_file(store: &Store, root: &Path, input: &str) -> Result<Option<FileKey>> {
    let rel = fold_to_relative(root, input);
    if let Some(f) = store.get_file_by_path(&rel)? {
        return Ok(Some((f.id, f.path, f.language, f.framework_role)));
    }
    let files = store.list_files()?;
    let suffix = format!("/{rel}");
    let matches: Vec<_> = files
        .iter()
        .filter(|f| f.path == rel || f.path.ends_with(&suffix))
        .collect();
    match matches.len() {
        0 => Ok(None),
        1 => {
            let f = matches[0];
            Ok(Some((
                f.id,
                f.path.clone(),
                f.language.clone(),
                f.framework_role.clone(),
            )))
        }
        _ => Err(TraceError::InvalidInput(format!(
            "ambiguous file path: {input}"
        ))),
    }
}

fn with_file(
    conn: &rusqlite::Connection,
    symbol: SymbolRow,
) -> Result<Option<(SymbolRow, i64, String)>> {
    let Some(path) = file_path_by_id(conn, symbol.file_id)? else {
        return Ok(None);
    };
    let file_id = symbol.file_id;
    Ok(Some((symbol, file_id, path)))
}

fn symbol_by_symbol_id(conn: &rusqlite::Connection, symbol_id: &str) -> Result<Option<SymbolRow>> {
    conn.query_row(
        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                param_count FROM symbols WHERE symbol_id = ?1",
        [symbol_id],
        map_symbol,
    )
    .optional()
    .map_err(TraceError::db)
}

fn symbol_by_fqn_first(conn: &rusqlite::Connection, fqn: &str) -> Result<Option<SymbolRow>> {
    conn.query_row(
        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                param_count FROM symbols WHERE fqn = ?1 ORDER BY id LIMIT 1",
        [fqn],
        map_symbol,
    )
    .optional()
    .map_err(TraceError::db)
}

fn symbol_by_name_opt(conn: &rusqlite::Connection, name: &str) -> Result<Option<SymbolRow>> {
    conn.query_row(
        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                param_count FROM symbols WHERE name = ?1 ORDER BY id LIMIT 1",
        [name],
        map_symbol,
    )
    .optional()
    .map_err(TraceError::db)
}

fn count_symbols_by_name(conn: &rusqlite::Connection, name: &str) -> Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM symbols WHERE name = ?1",
        [name],
        |r| r.get(0),
    )
    .map_err(TraceError::db)
}

/// Flexible symbol resolution (exact id -> fqn -> bare unique name -> path-folded
/// `file::Name#kind` -> kind-less `file::Name` prefix), mirroring
/// `resolveSymbolFlexible` in `src/tools/shared/resolve.ts`.
fn resolve_symbol_flexible(
    ctx: &ToolContext,
    symbol_id: Option<&str>,
    fqn: Option<&str>,
) -> Result<Option<(SymbolRow, i64, String)>> {
    let conn = ctx.store.connection();
    let Some(input) = symbol_id.or(fqn) else {
        return Ok(None);
    };
    if let Some(sym) = symbol_by_symbol_id(conn, input)? {
        return with_file(conn, sym);
    }
    if let Some(sym) = symbol_by_fqn_first(conn, input)? {
        return with_file(conn, sym);
    }
    let sep = input.find("::");
    if sep.is_none() {
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                        byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                        max_nesting, param_count FROM symbols WHERE name = ?1 ORDER BY id LIMIT 6",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([input], map_symbol)
            .map_err(TraceError::db)?;
        let matches = collect_rows(rows)?;
        if matches.len() == 1 {
            return with_file(conn, matches.into_iter().next().unwrap());
        }
        if matches.len() > 1 {
            return Ok(None);
        }
        if let Some(dot) = input.rfind('.') {
            let method_name = &input[dot + 1..];
            let mut stmt = conn
                .prepare(
                    "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, \
                            summary, byte_start, byte_end, line_start, line_end, metadata, \
                            cyclomatic, max_nesting, param_count FROM symbols \
                     WHERE name = ?1 ORDER BY id LIMIT 6",
                )
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([method_name], map_symbol)
                .map_err(TraceError::db)?;
            let sub = collect_rows(rows)?;
            let filtered: Vec<SymbolRow> = sub
                .into_iter()
                .filter(|m| {
                    m.fqn.as_deref() == Some(input)
                        || m.fqn
                            .as_deref()
                            .is_some_and(|f| input.ends_with(&format!(".{f}")))
                        || m.symbol_id
                            .contains(&format!("::{}", input.replace('.', "::")))
                })
                .collect();
            if filtered.len() == 1 {
                return with_file(conn, filtered.into_iter().next().unwrap());
            }
        }
        return Ok(None);
    }

    let sep = sep.unwrap();
    let raw_file_part = &input[..sep];
    let rest = &input[sep + 2..];
    let folded = fold_to_relative(&ctx.project_root, raw_file_part);
    let file_part = if folded != raw_file_part {
        folded
    } else {
        raw_file_part.to_string()
    };

    if let Some(hash) = rest.find('#') {
        let name_part = &rest[..hash];
        let kind_part = &rest[hash + 1..];
        let mut variants = vec![name_part.to_string()];
        if name_part.contains('.') {
            variants.push(name_part.replace('.', "::"));
        }
        let mut files_to_try = vec![file_part.clone()];
        if file_part != raw_file_part {
            files_to_try.push(raw_file_part.to_string());
        }
        if let Ok(Some((_, resolved_path, _, _))) =
            resolve_file(&ctx.store, &ctx.project_root, &file_part)
        {
            if !files_to_try.contains(&resolved_path) {
                files_to_try.push(resolved_path);
            }
        }
        for f in &files_to_try {
            for n in &variants {
                let candidate = format!("{f}::{n}#{kind_part}");
                if let Some(sym) = symbol_by_symbol_id(conn, &candidate)? {
                    return with_file(conn, sym);
                }
            }
        }
        return Ok(None);
    }

    let effective_file = resolve_file(&ctx.store, &ctx.project_root, &file_part)?
        .map(|(_, path, _, _)| path)
        .unwrap_or_else(|| file_part.clone());
    let mut rest_variants = vec![rest.to_string()];
    if rest.contains('.') {
        rest_variants.push(rest.replace('.', "::"));
    }
    for r in &rest_variants {
        let prefix = format!("{effective_file}::{r}");
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                        byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                        max_nesting, param_count FROM symbols \
                 WHERE symbol_id LIKE ?1 ESCAPE '\\' ORDER BY id LIMIT 6",
            )
            .map_err(TraceError::db)?;
        let pattern = format!(
            "{}#%",
            prefix
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let rows = stmt
            .query_map([pattern], map_symbol)
            .map_err(TraceError::db)?;
        let candidates = collect_rows(rows)?;
        if candidates.len() == 1 {
            return with_file(conn, candidates.into_iter().next().unwrap());
        }
        if candidates.len() > 1 {
            return Ok(None);
        }
    }
    Ok(None)
}

// ── CHA (class hierarchy analysis) ─────────────────────────────────────────

struct ChaMatch {
    symbol: SymbolRow,
    node_id: i64,
    relation: &'static str,
}

fn expand_method_via_cha(conn: &rusqlite::Connection, symbol: &SymbolRow) -> Result<Vec<ChaMatch>> {
    let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? else {
        return Ok(Vec::new());
    };
    if symbol.kind != "method" {
        return Ok(vec![ChaMatch {
            symbol: symbol.clone(),
            node_id,
            relation: "self",
        }]);
    }
    let Some(parent_id) = symbol.parent_id else {
        return Ok(vec![ChaMatch {
            symbol: symbol.clone(),
            node_id,
            relation: "self",
        }]);
    };
    let Some(parent) = symbol_by_id(conn, parent_id)? else {
        return Ok(vec![ChaMatch {
            symbol: symbol.clone(),
            node_id,
            relation: "self",
        }]);
    };
    if parent.kind != "class" && parent.kind != "interface" {
        return Ok(vec![ChaMatch {
            symbol: symbol.clone(),
            node_id,
            relation: "self",
        }]);
    }

    let mut results = vec![ChaMatch {
        symbol: symbol.clone(),
        node_id,
        relation: "self",
    }];

    let mut ancestor_ids: HashSet<i64> = HashSet::new();
    let mut descendant_ids: HashSet<i64> = HashSet::new();
    collect_ancestors(conn, &parent, &mut ancestor_ids, &mut HashSet::new(), 10)?;
    collect_descendants(conn, &parent, &mut descendant_ids, &mut HashSet::new(), 10)?;

    let mut add_class_methods = |class_ids: &HashSet<i64>, relation: &'static str| -> Result<()> {
        for class_id in class_ids {
            if let Some(method) = find_method_on_class(conn, *class_id, &symbol.name)? {
                if method.id != symbol.id {
                    if let Some(nid) = node_id_of(conn, "symbol", method.id)? {
                        results.push(ChaMatch {
                            symbol: method,
                            node_id: nid,
                            relation,
                        });
                    }
                }
            }
        }
        Ok(())
    };
    add_class_methods(&ancestor_ids, "ancestor_method")?;
    add_class_methods(&descendant_ids, "descendant_method")?;
    Ok(results)
}

fn heritage_edge_types() -> &'static [&'static str] {
    &[
        "ts_extends",
        "ts_implements",
        "extends",
        "implements",
        "py_inherits",
        "heritage",
    ]
}

fn collect_ancestors(
    conn: &rusqlite::Connection,
    class_symbol: &SymbolRow,
    result: &mut HashSet<i64>,
    visited: &mut HashSet<i64>,
    depth: i64,
) -> Result<()> {
    if depth <= 0 || visited.contains(&class_symbol.id) {
        return Ok(());
    }
    visited.insert(class_symbol.id);
    let mut parents: Vec<SymbolRow> = Vec::new();
    if let Some(node_id) = node_id_of(conn, "symbol", class_symbol.id)? {
        for edge in outgoing_edges(conn, node_id)? {
            if !heritage_edge_types().contains(&edge.edge_type.as_str()) {
                continue;
            }
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [edge.target_node_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some((t, ref_id)) = row {
                if t == "symbol" {
                    if let Some(parent) = symbol_by_id(conn, ref_id)? {
                        result.insert(parent.id);
                        parents.push(parent);
                    }
                }
            }
        }
    }
    // Metadata fallback: extends/implements/bases.
    if let Some(meta) = class_symbol
        .metadata
        .as_deref()
        .and_then(|m| serde_json::from_str::<Value>(m).ok())
    {
        let mut names: Vec<String> = Vec::new();
        for key in ["extends", "implements", "bases"] {
            match meta.get(key) {
                Some(Value::String(s)) => names.push(s.clone()),
                Some(Value::Array(items)) => {
                    for item in items {
                        if let Some(s) = item.as_str() {
                            names.push(s.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        for name in names {
            let short = name.rsplit('.').next().unwrap_or(&name);
            let found: Option<SymbolRow> = conn
                .query_row(
                    "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, \
                            summary, byte_start, byte_end, line_start, line_end, metadata, \
                            cyclomatic, max_nesting, param_count FROM symbols \
                     WHERE name = ?1 AND kind IN ('class', 'interface') ORDER BY id LIMIT 1",
                    [short],
                    map_symbol,
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some(parent) = found {
                if result.insert(parent.id) {
                    parents.push(parent);
                }
            }
        }
    }
    // symbol_heritage rows for this class.
    {
        let mut stmt = conn
            .prepare("SELECT parent_name FROM symbol_heritage WHERE symbol_id = ?1")
            .map_err(TraceError::db)?;
        let names: Vec<String> = collect_rows(
            stmt.query_map([class_symbol.id], |r| r.get::<_, String>(0))
                .map_err(TraceError::db)?,
        )?;
        for name in names {
            let short = name.rsplit(['\\', '.', ':']).next().unwrap_or(&name);
            let found: Option<SymbolRow> = conn
                .query_row(
                    "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, \
                            summary, byte_start, byte_end, line_start, line_end, metadata, \
                            cyclomatic, max_nesting, param_count FROM symbols \
                     WHERE name = ?1 AND kind IN ('class', 'interface') ORDER BY id LIMIT 1",
                    [short],
                    map_symbol,
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some(parent) = found {
                if result.insert(parent.id) {
                    parents.push(parent);
                }
            }
        }
    }

    for parent in parents {
        collect_ancestors(conn, &parent, result, visited, depth - 1)?;
    }
    Ok(())
}

fn collect_descendants(
    conn: &rusqlite::Connection,
    class_symbol: &SymbolRow,
    result: &mut HashSet<i64>,
    visited: &mut HashSet<i64>,
    depth: i64,
) -> Result<()> {
    if depth <= 0 || visited.contains(&class_symbol.id) {
        return Ok(());
    }
    visited.insert(class_symbol.id);
    let mut children: Vec<SymbolRow> = Vec::new();
    if let Some(node_id) = node_id_of(conn, "symbol", class_symbol.id)? {
        for edge in incoming_edges(conn, node_id)? {
            if !heritage_edge_types().contains(&edge.edge_type.as_str()) {
                continue;
            }
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [edge.source_node_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some((t, ref_id)) = row {
                if t == "symbol" {
                    if let Some(child) = symbol_by_id(conn, ref_id)? {
                        result.insert(child.id);
                        children.push(child);
                    }
                }
            }
        }
    }
    // symbol_heritage rows referencing this class name.
    {
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
                        s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, \
                        s.line_end, s.metadata, s.cyclomatic, s.max_nesting, s.param_count \
                 FROM symbol_heritage h JOIN symbols s ON s.id = h.symbol_id \
                 WHERE h.parent_name = ?1",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([class_symbol.name.as_str()], map_symbol)
            .map_err(TraceError::db)?;
        for child in collect_rows(rows)? {
            if result.insert(child.id) {
                children.push(child);
            }
        }
    }
    for child in children {
        collect_descendants(conn, &child, result, visited, depth - 1)?;
    }
    Ok(())
}

fn find_method_on_class(
    conn: &rusqlite::Connection,
    class_id: i64,
    method_name: &str,
) -> Result<Option<SymbolRow>> {
    conn.query_row(
        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                param_count FROM symbols \
         WHERE parent_id = ?1 AND name = ?2 AND kind = 'method' ORDER BY id LIMIT 1",
        params![class_id, method_name],
        map_symbol,
    )
    .optional()
    .map_err(TraceError::db)
}

// ── Shared evidence / freshness helpers ────────────────────────────────────

fn extract_bare_name(symbol_or_fqn: &str) -> Option<String> {
    let mut s = symbol_or_fqn;
    if let Some(idx) = s.rfind("::") {
        s = &s[idx + 2..];
    }
    if let Some(idx) = s.find('#') {
        s = &s[..idx];
    }
    if let Some(idx) = s.rfind('.') {
        s = &s[idx + 1..];
    }
    if let Some(idx) = s.rfind('/') {
        s = &s[idx + 1..];
    }
    let cleaned: String = s
        .chars()
        .filter(|c| !matches!(c, '(' | ')' | '<' | '>' | '[' | ']'))
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
        return None;
    }
    Some(trimmed.to_string())
}

fn probe_symbol_name(ctx: &ToolContext, symbol_or_fqn: &str) -> i64 {
    let Some(bare) = extract_bare_name(symbol_or_fqn) else {
        return 0;
    };
    let Ok(re) = regex::RegexBuilder::new(&format!(r"\b{}\b", regex::escape(&bare)))
        .case_insensitive(false)
        .build()
    else {
        return 0;
    };
    let Ok(files) = ctx.store.list_files() else {
        return 0;
    };
    let mut count = 0i64;
    for file in files {
        let ext = Path::new(&file.path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        if !matches!(ext, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py") {
            continue;
        }
        if file.language.as_deref() == Some("env") {
            continue;
        }
        let abs = ctx.project_root.join(&file.path);
        let Ok(content) = fs::read_to_string(&abs) else {
            continue;
        };
        for line in content.lines() {
            if re.is_match(line) {
                count += 1;
                if count >= 8 {
                    return count;
                }
            }
        }
    }
    count
}

fn negative_evidence(
    files: i64,
    symbols: i64,
    tool: &str,
    verdict: &str,
    symbol: Option<&str>,
) -> Value {
    let suggestion = match tool {
        "search_text" => "No text matches found in the indexed files. Check spelling or try a broader pattern.",
        "query_by_intent" => "No symbols matched this intent query. Rephrase with concrete terms (function names, class names, patterns).",
        "find_usages" => "Zero references in the dependency graph. This may mean the symbol is dead, OR that callers use it through a parametric type / dynamic dispatch the resolver did not link. Confirm with `search_text { query: \"<symbol_name>\" }` (or Bash grep) before treating it as dead.",
        "get_tests_for" => "No tests found for this symbol/file. Consider creating tests or check if tests use a different naming convention.",
        "get_call_graph" => "This symbol is a leaf in the call graph: no callers and no callees were resolved. Either it is dead code, only invoked dynamically, or its call edges were not extracted (check the language plugin).",
        _ => "Symbol not in indexed codebase. Verify spelling or check if the file is in include patterns.",
    };
    let mut obj = Map::new();
    obj.insert("scope".into(), json!("full_index"));
    obj.insert("indexed_files".into(), json!(files));
    obj.insert("indexed_symbols".into(), json!(symbols));
    obj.insert("query_expanded".into(), json!(false));
    obj.insert("verdict".into(), json!(verdict));
    obj.insert("suggestion".into(), json!(suggestion));
    if let Some(s) = symbol {
        obj.insert("symbol".into(), json!(s));
    }
    Value::Object(obj)
}

// ── Framework tools: component / request flow / middleware ──────────────────

fn available_components(conn: &rusqlite::Connection, limit: usize) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT c.name, f.path FROM components c JOIN files f ON f.id = c.file_id \
         ORDER BY f.path, c.id",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (name, path) in rows.flatten() {
        out.push(format!("{name} ({path})"));
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn get_component_tree(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let component_path = req_str(args, "component_path")?.to_string();
    let depth = clamp_i64(opt_i64(args, "depth")?, 3, 1, 20);
    let token_budget = clamp_i64(opt_i64(args, "token_budget")?, 8000, 100, 100000);
    let conn = ctx.store.connection();
    let Some((file_id, file_path, _, _)) =
        resolve_file(&ctx.store, &ctx.project_root, &component_path)?
    else {
        let hint = candidates_suffix("available components", &available_components(conn, 6));
        return Err(TraceError::NotFound(format!(
            "component_path {component_path} (file not found in index; pass a relative path to a component file{hint})"
        )));
    };
    let component: Option<ComponentParts> = conn
        .query_row(
            "SELECT name, props, emits, slots, composables FROM components \
             WHERE file_id = ?1 ORDER BY id LIMIT 1",
            [file_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    let Some((name, props, emits, slots, composables)) = component else {
        let hint = candidates_suffix("available components", &available_components(conn, 6));
        return Err(TraceError::NotFound(format!(
            "{component_path} (file exists but has no component entry — is it a component file?{hint})"
        )));
    };
    let mut visited: HashSet<String> = HashSet::new();
    let mut remaining = token_budget;
    let mut truncated = false;
    let root = build_component_node(
        ctx,
        &name,
        &file_path,
        props.as_deref(),
        emits.as_deref(),
        slots.as_deref(),
        composables.as_deref(),
        depth,
        &mut visited,
        &mut remaining,
        &mut truncated,
    )?;
    let mut out = Map::new();
    out.insert("root".into(), root);
    out.insert("totalComponents".into(), json!(visited.len()));
    if truncated {
        out.insert("truncated".into(), json!(true));
    }
    Ok(Value::Object(out))
}

fn parse_str_keys(json_text: Option<&str>) -> Option<Vec<String>> {
    let text = json_text?;
    let value: Value = serde_json::from_str(text).ok()?;
    value.as_object().map(|m| m.keys().cloned().collect())
}

fn parse_str_array(json_text: Option<&str>) -> Option<Vec<String>> {
    let text = json_text?;
    let value: Value = serde_json::from_str(text).ok()?;
    value.as_array().map(|a| {
        a.iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect()
    })
}

#[allow(clippy::too_many_arguments)]
fn build_component_node(
    ctx: &ToolContext,
    name: &str,
    file_path: &str,
    props: Option<&str>,
    emits: Option<&str>,
    slots: Option<&str>,
    composables: Option<&str>,
    depth: i64,
    visited: &mut HashSet<String>,
    remaining: &mut i64,
    truncated: &mut bool,
) -> Result<Value> {
    visited.insert(file_path.to_string());
    let mut node = Map::new();
    node.insert("name".into(), json!(name));
    node.insert("path".into(), json!(file_path));
    if let Some(keys) = parse_str_keys(props) {
        node.insert("props".into(), json!(keys));
    }
    if let Some(list) = parse_str_array(emits) {
        node.insert("emits".into(), json!(list));
    }
    if let Some(list) = parse_str_array(slots) {
        node.insert("slots".into(), json!(list));
    }
    if let Some(list) = parse_str_array(composables) {
        node.insert("composables".into(), json!(list));
    }
    node.insert("children".into(), json!([]));
    *remaining -= (serde_json::to_string(&Value::Object(node.clone()))
        .map(|s| s.len())
        .unwrap_or(0) as i64)
        / 4;
    if depth <= 0 {
        return Ok(Value::Object(node));
    }
    let conn = ctx.store.connection();
    let Some((file_id, _, _, _)) = resolve_file(&ctx.store, &ctx.project_root, file_path)? else {
        return Ok(Value::Object(node));
    };
    let class_symbol: Option<SymbolRow> = conn
        .query_row(
            "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                    byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                    max_nesting, param_count FROM symbols \
             WHERE file_id = ?1 AND kind = 'class' ORDER BY id LIMIT 1",
            [file_id],
            map_symbol,
        )
        .optional()
        .map_err(TraceError::db)?;
    let Some(class_symbol) = class_symbol else {
        return Ok(Value::Object(node));
    };
    let Some(node_id) = node_id_of(conn, "symbol", class_symbol.id)? else {
        return Ok(Value::Object(node));
    };
    let mut children = Vec::new();
    for edge in outgoing_edges(conn, node_id)? {
        if edge.edge_type != "renders_component" && edge.edge_type != "renders" {
            continue;
        }
        let Some((node_type, ref_id)) = conn
            .query_row(
                "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                [edge.target_node_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(TraceError::db)?
        else {
            continue;
        };
        if node_type != "symbol" {
            continue;
        }
        let Some(target_symbol) = symbol_by_id(conn, ref_id)? else {
            continue;
        };
        let Some(target_path) = file_path_by_id(conn, target_symbol.file_id)? else {
            continue;
        };
        if visited.contains(&target_path) {
            continue;
        }
        let target_comp: Option<ComponentParts> = conn
            .query_row(
                "SELECT name, props, emits, slots, composables FROM components \
                 WHERE file_id = ?1 ORDER BY id LIMIT 1",
                [target_symbol.file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(TraceError::db)?;
        let Some((tname, tprops, temits, tslots, tcomp)) = target_comp else {
            continue;
        };
        if *remaining <= 0 {
            *truncated = true;
            break;
        }
        let child = build_component_node(
            ctx,
            &tname,
            &target_path,
            tprops.as_deref(),
            temits.as_deref(),
            tslots.as_deref(),
            tcomp.as_deref(),
            depth - 1,
            visited,
            remaining,
            truncated,
        )?;
        children.push(child);
    }
    node.insert("children".into(), Value::Array(children));
    Ok(Value::Object(node))
}

fn get_request_flow(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let url = req_str(args, "url")?.to_string();
    let method = opt_str(args, "method")?
        .unwrap_or_else(|| "GET".to_string())
        .to_uppercase();
    let conn = ctx.store.connection();
    // Match exact patterns first, then parameterized patterns (`:id`, `{id}`,
    // `<int:pk>`) using the same regex the middleware resolver uses, choosing
    // the most specific deterministic candidate.
    let mut stmt = conn
        .prepare(
            "SELECT id, method, uri, name, handler, controller_symbol_id, middleware, metadata, \
                    file_id, line FROM routes WHERE UPPER(method) = ?1 ORDER BY id",
        )
        .map_err(TraceError::db)?;
    let routes: Vec<RouteRow> = collect_rows(
        stmt.query_map(params![method], map_route)
            .map_err(TraceError::db)?,
    )?;
    let Some(route) = select_route(&routes, &url) else {
        let hint = candidates_suffix(
            "available routes",
            &available_routes(conn, Some(&method), 8),
        );
        return Err(TraceError::NotFound(format!(
            "route:{method} {url} (no indexed route matches; pass a concrete or pattern URL, e.g. /api/users/42 or /api/users/:id, or run reindex{hint})"
        )));
    };
    let mut steps: Vec<Value> = Vec::new();
    steps.push(json!({
        "type": "route",
        "name": route.name.clone().unwrap_or(format!("{} {}", route.method, route.uri)),
        "details": {
            "method": route.method,
            "uri": route.uri,
            "routeName": route.name,
        }
    }));
    let (middleware, controller_ref) = parse_route_middleware(route.middleware.as_deref());
    for m in dedup_preserve(middleware) {
        steps.push(json!({ "type": "middleware", "name": m }));
    }
    let mut controller_fqn: Option<String> = None;
    let mut action: Option<String> = None;
    let mut controller_symbol: Option<SymbolRow> = None;
    let mut method_symbol: Option<SymbolRow> = None;
    if let Some(controller_sel) = controller_ref.clone() {
        let (fqn, act) = match controller_sel.rfind("::") {
            Some(idx) if idx > 0 => (
                controller_sel[..idx].to_string(),
                Some(controller_sel[idx + 2..].to_string()),
            ),
            _ => (controller_sel.clone(), None),
        };
        controller_fqn = Some(fqn.clone());
        action = act;
        controller_symbol = symbol_by_fqn_first(conn, &fqn)?;
        let method_fqn = action.as_ref().map(|a| format!("{fqn}::{a}"));
        method_symbol = match method_fqn.as_deref() {
            Some(fqn) => symbol_by_fqn_first(conn, fqn)?,
            None => None,
        };
        if controller_symbol.is_none() && method_symbol.is_none() {
            if let Some(route_file_id) = route.file_id {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, \
                                summary, byte_start, byte_end, line_start, line_end, metadata, \
                                cyclomatic, max_nesting, param_count FROM symbols \
                         WHERE file_id = ?1 ORDER BY id",
                    )
                    .map_err(TraceError::db)?;
                let syms = collect_rows(
                    stmt.query_map([route_file_id], map_symbol)
                        .map_err(TraceError::db)?,
                )?;
                let method_name = controller_fqn
                    .as_deref()
                    .unwrap_or(&fqn)
                    .rsplit(['\\', '.', ':'])
                    .next()
                    .unwrap_or(&fqn);
                if let Some(m) = syms
                    .into_iter()
                    .find(|s| s.name == method_name && (s.kind == "function" || s.kind == "method"))
                {
                    controller_symbol = Some(m);
                    method_symbol = controller_symbol.clone();
                }
            }
        }
    } else if let Some(sym_id) = route.controller_symbol_id {
        // `controller_symbol_id` is a numeric symbols.id row reference — resolve
        // it instead of stringifying the row id into a bogus controller name.
        if let Some(sym) = symbol_by_id(conn, sym_id)? {
            if sym.kind == "method" {
                let parent = match sym.parent_id {
                    Some(pid) => symbol_by_id(conn, pid)?,
                    None => None,
                };
                match parent {
                    Some(parent) => {
                        action = Some(sym.name.clone());
                        controller_fqn =
                            Some(parent.fqn.clone().unwrap_or_else(|| parent.name.clone()));
                        controller_symbol = Some(parent);
                        method_symbol = Some(sym);
                    }
                    None => {
                        controller_fqn = Some(sym.fqn.clone().unwrap_or_else(|| sym.name.clone()));
                        controller_symbol = Some(sym);
                    }
                }
            } else {
                controller_fqn = Some(sym.fqn.clone().unwrap_or_else(|| sym.name.clone()));
                controller_symbol = Some(sym);
            }
        }
    }
    if let Some(controller_fqn) = controller_fqn {
        let method_fqn = action.as_ref().map(|a| format!("{controller_fqn}::{a}"));
        steps.push(json!({
            "type": "controller",
            "name": match &action {
                Some(a) => format!("{controller_fqn}@{a}"),
                None => controller_fqn.clone(),
            },
            "symbolId": method_symbol.as_ref().or(controller_symbol.as_ref()).map(|s| s.symbol_id.clone()),
            "fqn": method_fqn.clone().unwrap_or_else(|| controller_fqn.clone()),
            "details": { "action": action },
        }));
        let mut seen_validate = false;
        for sym in [&method_symbol, &controller_symbol] {
            let Some(sym) = sym else { continue };
            let Some(nid) = node_id_of(conn, "symbol", sym.id)? else {
                continue;
            };
            for edge in outgoing_edges(conn, nid)? {
                if edge.edge_type == "validates_with" && !seen_validate {
                    seen_validate = true;
                    if let Some(target) = resolve_edge_target_symbol(conn, &edge)? {
                        steps.push(json!({
                            "type": "form_request",
                            "name": target.fqn.clone().unwrap_or_else(|| target.name.clone()),
                            "symbolId": target.symbol_id,
                            "fqn": target.fqn,
                        }));
                    }
                }
                if edge.edge_type == "inertia_renders" {
                    if let Some(target) = resolve_edge_target_symbol(conn, &edge)? {
                        let meta: Value = edge
                            .metadata
                            .as_deref()
                            .and_then(|m| serde_json::from_str(m).ok())
                            .unwrap_or_else(|| json!({}));
                        let page_name = meta.get("pageName").cloned().unwrap_or(Value::Null);
                        let already = steps.iter().any(|s| {
                            s.get("type") == Some(&json!("inertia_page"))
                                && s.pointer("/details/pageName") == Some(&page_name)
                        });
                        if !already {
                            let target_file = file_path_by_id(conn, target.file_id)?;
                            steps.push(json!({
                                "type": "inertia_page",
                                "name": target.name,
                                "symbolId": target.symbol_id,
                                "details": {
                                    "pageName": page_name,
                                    "propNames": meta.get("propNames").cloned().unwrap_or(Value::Null),
                                    "filePath": target_file,
                                }
                            }));
                        }
                    }
                }
            }
        }
    }
    Ok(json!({
        "url": url,
        "method": method,
        "steps": steps,
    }))
}

#[derive(Clone)]
#[allow(dead_code)]
struct RouteRow {
    id: i64,
    method: String,
    uri: String,
    name: Option<String>,
    controller_symbol_id: Option<i64>,
    middleware: Option<String>,
    file_id: Option<i64>,
}

fn map_route(row: &rusqlite::Row<'_>) -> rusqlite::Result<RouteRow> {
    Ok(RouteRow {
        id: row.get(0)?,
        method: row.get(1)?,
        uri: row.get(2)?,
        name: row.get(3)?,
        controller_symbol_id: row.get(5)?,
        middleware: row.get(6)?,
        file_id: row.get(8)?,
    })
}

fn parse_route_middleware(text: Option<&str>) -> (Vec<String>, Option<String>) {
    let Some(text) = text else {
        return (Vec::new(), None);
    };
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return (Vec::new(), None);
    };
    if let Some(arr) = value.as_array() {
        return (
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
            None,
        );
    }
    if let Some(obj) = value.as_object() {
        let middleware = obj
            .get("middleware")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let controller = obj
            .get("controllerRef")
            .and_then(|v| v.as_str())
            .map(String::from);
        return (middleware, controller);
    }
    (Vec::new(), None)
}

fn resolve_edge_target_symbol(
    conn: &rusqlite::Connection,
    edge: &EdgeLite,
) -> Result<Option<SymbolRow>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [edge.target_node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    if let Some((t, ref_id)) = row {
        if t == "symbol" {
            return symbol_by_id(conn, ref_id);
        }
    }
    Ok(None)
}

fn route_uri_regex(uri: &str) -> Option<regex::Regex> {
    const PARAM: &str = "\u{0}PARAM\u{0}";
    let colon = regex::Regex::new(r":[^/]+").ok()?;
    let brace = regex::Regex::new(r"\{[^}]+\}").ok()?;
    let angle = regex::Regex::new(r"<[^>]+>").ok()?;
    let normalized = angle.replace_all(uri, PARAM);
    let normalized = brace.replace_all(&normalized, PARAM);
    let normalized = colon.replace_all(&normalized, PARAM);
    let pattern = normalized
        .split(PARAM)
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join("[^/]+");
    regex::Regex::new(&format!("^{pattern}$")).ok()
}

/// Normalize a requested URL for route matching: drop query/fragment and a
/// trailing slash (except for the root path).
fn normalize_request_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        "/".to_string()
    } else {
        path.to_string()
    }
}

/// Normalize a route pattern by trimming a trailing slash only. A `?` inside a
/// path pattern (e.g. Express `/ab?cd`) is part of the pattern, not a query
/// separator.
fn normalize_route_pattern(pattern: &str) -> String {
    let trimmed = pattern.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Count literal (non-parameter) characters in a route pattern. Parameter
/// tokens are replaced with a placeholder and excluded, so long parameter
/// names can't make a generic route outrank a more literal one.
fn route_literal_chars(route: &str) -> usize {
    const PARAM: &str = "\u{0}PARAM\u{0}";
    let angle = regex::Regex::new(r"<[^>]+>").ok();
    let brace = regex::Regex::new(r"\{[^}]+\}").ok();
    let colon = regex::Regex::new(r":[^/]+").ok();
    let mut normalized = route.to_string();
    if let Some(re) = angle {
        normalized = re.replace_all(&normalized, PARAM).to_string();
    }
    if let Some(re) = brace {
        normalized = re.replace_all(&normalized, PARAM).to_string();
    }
    if let Some(re) = colon {
        normalized = re.replace_all(&normalized, PARAM).to_string();
    }
    normalized
        .split(PARAM)
        .map(|part| part.chars().count())
        .sum()
}

/// Specificity of a route pattern against a request URL. `None` = no match.
/// Exact matches outrank parameterized ones; among parameterized patterns the
/// one with more literal characters wins.
fn route_match_specificity(route_uri: &str, url: &str) -> Option<usize> {
    let norm_route = normalize_route_pattern(route_uri);
    let norm_url = normalize_request_url(url);
    if norm_route == norm_url {
        return Some(1000 + norm_route.len());
    }
    let re = route_uri_regex(&norm_route)?;
    if !re.is_match(&norm_url) {
        return None;
    }
    Some(route_literal_chars(&norm_route))
}

fn select_route(routes: &[RouteRow], url: &str) -> Option<RouteRow> {
    routes
        .iter()
        .enumerate()
        .filter_map(|(idx, r)| route_match_specificity(&r.uri, url).map(|s| (s, idx, r)))
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
        .map(|(_, _, r)| r.clone())
}

fn available_routes(
    conn: &rusqlite::Connection,
    method: Option<&str>,
    limit: usize,
) -> Vec<String> {
    const HTTP: &[&str] = &[
        "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "ANY",
    ];
    let Ok(mut stmt) = conn.prepare("SELECT method, uri FROM routes ORDER BY id") else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (m, uri) in rows.flatten() {
        if !HTTP.contains(&m.as_str()) {
            continue;
        }
        if let Some(want) = method {
            if m != want {
                continue;
            }
        }
        out.push(format!("{m} {uri}"));
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Scope for framework-level middleware lookups: the matched route's file and
/// optional controller/handler reference.
struct RouteScope<'a> {
    file: Option<&'a str>,
    handler: Option<&'a str>,
}

fn chain_dedup(items: Vec<Value>) -> Vec<Value> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let key = format!(
            "{}|{}|{}|{}",
            item.get("name").and_then(Value::as_str).unwrap_or(""),
            item.get("scope").and_then(Value::as_str).unwrap_or(""),
            item.get("path").and_then(Value::as_str).unwrap_or(""),
            item.get("file").and_then(Value::as_str).unwrap_or(""),
        );
        if seen.insert(key) {
            out.push(item);
        }
    }
    out
}

fn get_middleware_chain(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let url = req_str(args, "url")?.to_string();
    let conn = ctx.store.connection();
    let all_routes: Vec<RouteRow> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, method, uri, name, handler, controller_symbol_id, middleware, \
                        metadata, file_id, line FROM routes ORDER BY id",
            )
            .map_err(TraceError::db)?;
        let rows = collect_rows(stmt.query_map([], map_route).map_err(TraceError::db)?)?;
        rows
    };
    let Some(route) = select_route(&all_routes, &url) else {
        let hint = candidates_suffix("available routes", &available_routes(conn, None, 8));
        return Err(TraceError::NotFound(format!(
            "{url} (no matching route found — run reindex after adding routes, or query an indexed path{hint})"
        )));
    };
    let mut files: Vec<(i64, String, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT id, path, framework_role FROM files ORDER BY path")
            .map_err(TraceError::db)?;
        let rows = collect_rows(
            stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(TraceError::db)?,
        )?;
        rows
    };
    files.sort_by(|a, b| a.1.cmp(&b.1));
    let framework = detect_framework(&files);
    let route_file = match route.file_id {
        Some(fid) => file_path_by_id(conn, fid)?,
        None => None,
    };
    let (_, controller_ref) = parse_route_middleware(route.middleware.as_deref());
    let scope = RouteScope {
        file: route_file.as_deref(),
        handler: controller_ref.as_deref(),
    };
    let mut chain: Vec<Value> = Vec::new();
    match framework.as_str() {
        "express" => build_express_chain(ctx, &files, &url, &mut chain)?,
        "nestjs" => build_nest_chain(ctx, &files, &scope, &mut chain)?,
        "flask" => build_flask_chain(ctx, &mut chain)?,
        "fastapi" => build_fastapi_chain(ctx, &files, &scope, &mut chain)?,
        "django" => build_django_chain(ctx, &files, &mut chain)?,
        _ => {}
    }
    let mut chain = chain_dedup(chain);
    if let Some(mw) = route.middleware.as_deref() {
        let (items, _) = parse_route_middleware(Some(mw));
        for item in dedup_preserve(items) {
            chain.push(json!({ "name": item, "scope": "route", "path": route.uri }));
        }
    }
    Ok(json!({
        "url": url,
        "framework": framework,
        "chain": chain,
    }))
}

fn detect_framework(files: &[(i64, String, Option<String>)]) -> String {
    let mut found: HashSet<&'static str> = HashSet::new();
    for (_, _, role) in files {
        let Some(role) = role.as_deref() else {
            continue;
        };
        if role.starts_with("nest_") {
            found.insert("nestjs");
        }
        if role.starts_with("express_") {
            found.insert("express");
        }
        if role.starts_with("flask_") {
            found.insert("flask");
        }
        if role.starts_with("fastapi_") {
            found.insert("fastapi");
        }
        if role.starts_with("django_") || role == "url_config" {
            found.insert("django");
        }
    }
    for candidate in ["nestjs", "express", "fastapi", "flask", "django"] {
        if found.contains(candidate) {
            return candidate.into();
        }
    }
    "unknown".into()
}

fn read_project_source(ctx: &ToolContext, rel: &str) -> Option<String> {
    fs::read_to_string(ctx.project_root.join(rel)).ok()
}

/// Whether an Express mount path applies to a request URL, respecting path
/// segment boundaries and treating `/` and `*` as app-wide mounts.
fn express_path_matches(mount: &str, url: &str) -> bool {
    let mount = normalize_route_pattern(mount);
    let url = normalize_request_url(url);
    if mount == "/" || mount == "*" || mount == "/*" {
        return true;
    }
    url == mount || url.starts_with(&format!("{mount}/"))
}

fn build_express_chain(
    ctx: &ToolContext,
    files: &[(i64, String, Option<String>)],
    url: &str,
    chain: &mut Vec<Value>,
) -> Result<()> {
    let global_re = regex::Regex::new(
        r"(?:app|router)\s*\.\s*use\s*\(\s*([A-Za-z][\w.]*(?:\s*\(\s*[^)]*\))?)\s*[,)]",
    )
    .unwrap();
    let path_re = regex::Regex::new(
        r#"(?:app|router)\s*\.\s*use\s*\(\s*['"`]([^'"`]+)['"`]\s*,\s*([A-Za-z][\w.]*)"#,
    )
    .unwrap();
    for (_, path, role) in files {
        if role.as_deref() != Some("express_router")
            && role.as_deref() != Some("express_middleware")
        {
            continue;
        }
        let Some(source) = read_project_source(ctx, path) else {
            continue;
        };
        for cap in global_re.captures_iter(&source) {
            let name = cap[1].trim();
            if name.starts_with(['\'', '"', '`']) {
                continue;
            }
            chain.push(json!({ "name": name, "scope": "global", "file": path }));
        }
        for cap in path_re.captures_iter(&source) {
            let mw_path = &cap[1];
            if express_path_matches(mw_path, url) {
                chain.push(json!({
                    "name": &cap[2], "scope": "router", "path": mw_path, "file": path
                }));
            }
        }
    }
    Ok(())
}

/// Split call arguments on top-level commas, honoring nested brackets and
/// string literals.
fn split_balanced_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            current.push(ch);
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                quote = Some(ch);
                current.push(ch);
            }
            '(' | '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            ')' | ']' | '}' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

/// Extract decorator arguments (`@UseGuards(AuthGuard, RolesGuard('admin'))` →
/// `["AuthGuard", "RolesGuard"]`), balancing nested parens and string literals
/// and dropping call arguments from each entry.
fn decorator_call_args(source: &str, decorator: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut search_from = 0usize;
    let bytes = source.as_bytes();
    while let Some(rel) = source[search_from..].find(decorator) {
        let after = search_from + rel + decorator.len();
        let mut i = after;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            search_from = after;
            continue;
        }
        let open = i;
        let mut depth = 0i32;
        let mut quote: Option<u8> = None;
        let mut close = None;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            } else {
                match b {
                    b'\'' | b'"' | b'`' => quote = Some(b),
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        let Some(close) = close else { break };
        let body = &source[open + 1..close];
        for raw in split_balanced_args(body) {
            let item = raw.trim();
            if item.is_empty() {
                continue;
            }
            let name = match item.find('(') {
                Some(p) => item[..p].trim(),
                None => item,
            };
            let name = name.trim_matches(|c| c == '\'' || c == '"' || c == '`');
            if !name.is_empty() {
                out.push(name.to_string());
            }
        }
        search_from = close + 1;
    }
    out
}

fn build_nest_chain(
    ctx: &ToolContext,
    files: &[(i64, String, Option<String>)],
    route_scope: &RouteScope<'_>,
    chain: &mut Vec<Value>,
) -> Result<()> {
    // Prefer the matched route's own controller file so guards from unrelated
    // controllers do not leak into the answer.
    let scoped_controller = route_scope.file.filter(|path| {
        files
            .iter()
            .any(|(_, p, role)| p == path && role.as_deref() == Some("nest_controller"))
    });
    for (_, path, role) in files {
        if role.as_deref() != Some("nest_controller") {
            continue;
        }
        if let Some(only) = scoped_controller {
            if path != only {
                continue;
            }
        }
        let Some(source) = read_project_source(ctx, path) else {
            continue;
        };
        for (decorator, scope) in [
            ("@UseGuards", "guard"),
            ("@UsePipes", "pipe"),
            ("@UseInterceptors", "interceptor"),
            ("@UseFilters", "filter"),
        ] {
            for item in decorator_call_args(&source, decorator) {
                chain.push(json!({ "name": item, "scope": scope, "file": path }));
            }
        }
    }
    Ok(())
}

fn build_flask_chain(ctx: &ToolContext, chain: &mut Vec<Value>) -> Result<()> {
    let conn = ctx.store.connection();
    for (edge_type, scope) in [
        ("flask_before_request", "before_request"),
        ("flask_error_handler", "error_handler"),
    ] {
        for edge in edges_by_type(conn, edge_type)? {
            if let Some(target) = resolve_edge_source_symbol(conn, &edge)? {
                let path = file_path_by_id(conn, target.file_id)?.unwrap_or_default();
                chain.push(json!({ "name": target.name, "scope": scope, "file": path }));
            }
        }
    }
    Ok(())
}

fn build_fastapi_chain(
    ctx: &ToolContext,
    files: &[(i64, String, Option<String>)],
    route_scope: &RouteScope<'_>,
    chain: &mut Vec<Value>,
) -> Result<()> {
    let re = regex::Regex::new(r"(?:app|router)\s*\.\s*add_middleware\s*\(\s*([\w.]+)").unwrap();
    for (_, path, role) in files {
        if role.as_deref() != Some("fastapi_routes") && role.as_deref() != Some("fastapi_app") {
            continue;
        }
        if let Some(source) = read_project_source(ctx, path) {
            for cap in re.captures_iter(&source) {
                chain.push(json!({ "name": &cap[1], "scope": "middleware", "file": path }));
            }
        }
    }
    let conn = ctx.store.connection();
    for edge in edges_by_type(conn, "fastapi_depends")? {
        let meta: Value = edge
            .metadata
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok())
            .unwrap_or_else(|| json!({}));
        let edge_handler = meta.get("handler").and_then(Value::as_str);
        let Some(source_sym) = resolve_edge_source_symbol(conn, &edge)? else {
            continue;
        };
        let path = file_path_by_id(conn, source_sym.file_id)?.unwrap_or_default();
        if let Some(want_file) = route_scope.file {
            let meta_file = meta.get("file").and_then(Value::as_str);
            if meta_file != Some(want_file) && path != want_file {
                continue;
            }
        }
        if let Some(want_handler) = route_scope.handler {
            if edge_handler.is_some_and(|h| h != want_handler) {
                continue;
            }
        }
        chain.push(json!({ "name": source_sym.name, "scope": "depends", "file": path }));
    }
    Ok(())
}

fn build_django_chain(
    ctx: &ToolContext,
    files: &[(i64, String, Option<String>)],
    chain: &mut Vec<Value>,
) -> Result<()> {
    let mw_re = regex::Regex::new(r"MIDDLEWARE\s*=\s*\[([\s\S]*?)\]").unwrap();
    let item_re = regex::Regex::new(r#"['"]([^'"]+)['"]"#).unwrap();
    for (_, path, _) in files {
        if !path.ends_with("settings.py") && !path.contains("settings/") {
            continue;
        }
        if let Some(source) = read_project_source(ctx, path) {
            if let Some(cap) = mw_re.captures(&source) {
                for item in item_re.captures_iter(&cap[1]) {
                    chain.push(json!({
                        "name": &item[1], "scope": "global", "file": path
                    }));
                }
            }
        }
    }
    Ok(())
}

fn resolve_edge_source_symbol(
    conn: &rusqlite::Connection,
    edge: &EdgeLite,
) -> Result<Option<SymbolRow>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [edge.source_node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    if let Some((t, ref_id)) = row {
        if t == "symbol" {
            return symbol_by_id(conn, ref_id);
        }
    }
    Ok(None)
}

// ── Framework tools: NestJS module/DI, RN, ORM, events ────────────────────

/// Extract the balanced `@Module({ ... })` decorator body, honoring nested
/// brackets and string literals. Falls back to `None` when no decorator call is
/// present.
fn nest_module_body(source: &str) -> Option<&str> {
    let bytes = source.as_bytes();
    let rel = source.find("@Module")?;
    let after = rel + "@Module".len();
    let mut i = after;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'(' {
        return None;
    }
    let open = i;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' | b'`' => quote = Some(b),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&source[open + 1..i]);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn symbol_by_name_kind(
    conn: &rusqlite::Connection,
    name: &str,
    kind: &str,
) -> Result<Option<SymbolRow>> {
    conn.query_row(
        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                param_count FROM symbols \
         WHERE name = ?1 AND kind = ?2 ORDER BY id LIMIT 1",
        params![name, kind],
        map_symbol,
    )
    .optional()
    .map_err(TraceError::db)
}

/// Resolve the class name decorated by `@Module`: search from the decorator
/// onward, preferring an exported declaration and falling back to the first
/// class declaration in that scope.
fn nest_module_class_name(source: &str) -> Option<String> {
    let scope = match source.find("@Module") {
        Some(idx) => &source[idx..],
        None => source,
    };
    let exported =
        regex::Regex::new(r"export\s+(?:default\s+)?(?:abstract\s+)?class\s+(\w+)").ok()?;
    if let Some(cap) = exported.captures(scope) {
        return Some(cap[1].to_string());
    }
    let any = regex::Regex::new(r"(?:abstract\s+)?class\s+(\w+)").ok()?;
    any.captures(scope).map(|c| c[1].to_string())
}

fn get_module_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let module_name = req_str(args, "module_name")?.to_string();
    let conn = ctx.store.connection();
    let files: Vec<(i64, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, path FROM files WHERE framework_role = 'nest_module' ORDER BY path",
            )
            .map_err(TraceError::db)?;
        let rows = collect_rows(
            stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
                .map_err(TraceError::db)?,
        )?;
        rows
    };
    if files.is_empty() {
        return Err(TraceError::NotFound(format!(
            "{module_name} (no NestJS module files indexed — run reindex, or check that @Module() classes are present)"
        )));
    }
    let mut modules: HashMap<String, Value> = HashMap::new();
    for (file_id, path) in &files {
        let Some(source) = read_project_source(ctx, path) else {
            continue;
        };
        let name = nest_module_class_name(&source).unwrap_or_else(|| {
            Path::new(path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(path)
                .to_string()
        });
        let body = nest_module_body(&source).unwrap_or(source.as_str());
        let imports = dedup_preserve(extract_nest_array(body, "imports"));
        let controllers = dedup_preserve(extract_nest_array(body, "controllers"));
        let providers = dedup_preserve(extract_nest_array(body, "providers"));
        let exports = dedup_preserve(extract_nest_array(body, "exports"));
        let line: Option<i64> = conn
            .query_row(
                "SELECT line_start FROM symbols WHERE file_id = ?1 AND name = ?2 AND kind = 'class' \
                 ORDER BY id LIMIT 1",
                params![file_id, name.as_str()],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(TraceError::db)?
            .flatten();
        let mut entry = Map::new();
        entry.insert("name".into(), json!(name));
        entry.insert("file".into(), json!(path));
        if let Some(line) = line {
            entry.insert("line".into(), json!(line));
        }
        entry.insert("imports".into(), json!(imports));
        entry.insert("controllers".into(), json!(controllers));
        entry.insert("providers".into(), json!(providers));
        entry.insert("exports".into(), json!(exports));
        modules.entry(name).or_insert_with(|| Value::Object(entry));
    }
    if !modules.contains_key(&module_name) {
        let mut available: Vec<String> = modules.keys().cloned().collect();
        available.sort();
        let hint = candidates_suffix("available modules", &available);
        return Err(TraceError::NotFound(format!(
            "{module_name} (not found among indexed NestJS modules — pass the @Module class name, e.g. AppModule{hint})"
        )));
    }
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(module_name.clone());
    let mut result: Vec<Value> = Vec::new();
    while let Some(current) = queue.pop_front() {
        if !visited.insert(current.clone()) {
            continue;
        }
        let Some(module) = modules.get(&current) else {
            continue;
        };
        result.push(module.clone());
        if let Some(imports) = module.get("imports").and_then(|v| v.as_array()) {
            for imp in imports {
                if let Some(name) = imp.as_str() {
                    let clean = name.split('.').next().unwrap_or(name).to_string();
                    if !visited.contains(&clean) {
                        queue.push_back(clean);
                    }
                }
            }
        }
    }
    Ok(json!({ "rootModule": module_name, "modules": result }))
}

fn extract_nest_array(source: &str, key: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut search_from = 0usize;
    while let Some(rel) = source[search_from..].find(key) {
        let after = search_from + rel + key.len();
        // Only treat `key:` object properties as module arrays.
        let mut i = after;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b':' {
            search_from = after;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'[' {
            search_from = after;
            continue;
        }
        let open = i;
        let mut depth = 0i32;
        let mut quote: Option<u8> = None;
        let mut close = None;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            } else {
                match b {
                    b'\'' | b'"' | b'`' => quote = Some(b),
                    b'[' => depth += 1,
                    b']' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i += 1;
        }
        let Some(close) = close else { break };
        let body = &source[open + 1..close];
        let mut out = Vec::new();
        for raw in split_balanced_args(body) {
            let item = simplify_nest_entry(&raw);
            if !item.is_empty() {
                out.push(item);
            }
        }
        return out;
    }
    Vec::new()
}

fn simplify_nest_entry(entry: &str) -> String {
    let trimmed = entry.trim();
    let base = if trimmed.starts_with("forwardRef") {
        // `forwardRef(() => AuthModule)` → `AuthModule`.
        match trimmed.rfind("=>") {
            Some(pos) => trimmed[pos + 2..]
                .trim()
                .trim_start_matches('(')
                .trim_end_matches(')')
                .trim(),
            None => trimmed,
        }
    } else {
        // Drop call arguments: `ConfigModule.forRoot({...})` → `ConfigModule.forRoot`.
        // Only the first `(` matters, so arrow functions inside arguments
        // (`useFactory: () => createConfig()`) cannot hijack the result.
        match trimmed.find('(') {
            Some(paren) => trimmed[..paren].trim(),
            None => trimmed,
        }
    };
    base.trim_matches(|c| c == '\'' || c == '"' || c == '`' || c == ',')
        .trim()
        .to_string()
}

fn get_di_tree(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let service_name = req_str(args, "service_name")?.to_string();
    let conn = ctx.store.connection();
    let symbol = match symbol_by_fqn_first(conn, &service_name)? {
        Some(s) if s.kind == "class" => Some(s),
        found => symbol_by_name_kind(conn, &service_name, "class")?.or(found),
    }
    .or(symbol_by_name_opt(conn, &service_name)?);
    let Some(symbol) = symbol else {
        let mut candidates = Vec::new();
        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT s.fqn, s.name FROM symbols s \
                 JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id \
                 JOIN edges e ON (e.source_node_id = n.id OR e.target_node_id = n.id) \
                 JOIN edge_types et ON et.id = e.edge_type_id \
                 WHERE et.name = 'nest_injects' ORDER BY s.name LIMIT 8",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        for (fqn, name) in collect_rows(rows)? {
            candidates.push(fqn.unwrap_or(name));
        }
        let hint = candidates_suffix("known DI participants", &candidates);
        return Err(TraceError::NotFound(format!(
            "{service_name} (service/provider class not found — pass the class name or FQN{hint})"
        )));
    };
    let file = file_path_by_id(conn, symbol.file_id)?;
    let service = json!({
        "name": symbol.name,
        "symbolId": symbol.symbol_id,
        "file": file,
        "line": symbol.line_start,
    });
    let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? else {
        return Ok(json!({ "service": service, "injects": [], "injectedBy": [] }));
    };
    let mut injects = Vec::new();
    let mut seen_injects: HashSet<String> = HashSet::new();
    for edge in outgoing_edges(conn, node_id)? {
        if edge.edge_type != "nest_injects" {
            continue;
        }
        if let Some(target) = resolve_edge_target_symbol(conn, &edge)? {
            if !seen_injects.insert(target.symbol_id.clone()) {
                continue;
            }
            let kind = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str::<Value>(m).ok())
                .and_then(|v| v.get("kind").and_then(Value::as_str).map(String::from))
                .unwrap_or_else(|| "constructor".to_string());
            injects.push(json!({
                "name": target.name,
                "kind": kind,
                "symbolId": target.symbol_id,
                "file": file_path_by_id(conn, target.file_id)?,
                "line": target.line_start,
            }));
        }
    }
    let mut injected_by = Vec::new();
    let mut seen_injected_by: HashSet<String> = HashSet::new();
    for edge in incoming_edges(conn, node_id)? {
        if edge.edge_type != "nest_injects" {
            continue;
        }
        if let Some(source_sym) = resolve_edge_source_symbol(conn, &edge)? {
            if !seen_injected_by.insert(source_sym.symbol_id.clone()) {
                continue;
            }
            let kind = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str::<Value>(m).ok())
                .and_then(|v| v.get("kind").and_then(Value::as_str).map(String::from))
                .unwrap_or_else(|| "constructor".to_string());
            injected_by.push(json!({
                "name": source_sym.name,
                "kind": kind,
                "symbolId": source_sym.symbol_id,
                "file": file_path_by_id(conn, source_sym.file_id)?,
                "line": source_sym.line_start,
            }));
        }
    }
    Ok(json!({
        "service": service,
        "injects": injects,
        "injectedBy": injected_by,
    }))
}

fn get_navigation_graph(ctx: &ToolContext, _args: &Map<String, Value>) -> Result<Value> {
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT id, file_id, name, component_path, navigator_type, options, deep_link, metadata \
             FROM rn_screens ORDER BY id",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<RnScreenRow> = collect_rows(
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map_err(TraceError::db)?,
    )?;
    let mut navigates: HashMap<String, Vec<String>> = HashMap::new();
    let mut node_to_screen: HashMap<i64, String> = HashMap::new();
    for row in &rows {
        if let Some(nid) = node_id_of(conn, "rn_screen", row.0)? {
            node_to_screen.insert(nid, row.2.clone());
        }
    }
    for edge in edges_by_type(conn, "rn_navigates_to")? {
        if let (Some(src), Some(tgt)) = (
            node_to_screen.get(&edge.source_node_id),
            node_to_screen.get(&edge.target_node_id),
        ) {
            navigates.entry(src.clone()).or_default().push(tgt.clone());
        }
    }
    let mut screens = Vec::new();
    let mut navigator_types: Vec<String> = Vec::new();
    let mut deep_links = Vec::new();
    for (_, _, name, component_path, nav_type, _options, deep_link, metadata) in rows {
        if let Some(t) = nav_type.clone() {
            if !navigator_types.contains(&t) {
                navigator_types.push(t);
            }
        }
        if let Some(link) = deep_link.clone() {
            deep_links.push(json!({ "screen": name, "path": link }));
        }
        let mut screen = Map::new();
        screen.insert("screen".into(), json!(name));
        if let Some(c) = component_path {
            screen.insert("component".into(), json!(c));
        }
        if let Some(t) = nav_type {
            screen.insert("navigatorType".into(), json!(t));
        }
        if let Some(link) = deep_link {
            screen.insert("deepLink".into(), json!(link));
        }
        screen.insert(
            "navigatesTo".into(),
            json!(navigates.get(&name).cloned().unwrap_or_default()),
        );
        if let Some(meta) = metadata {
            screen.insert(
                "metadata".into(),
                serde_json::from_str(&meta).unwrap_or(Value::Null),
            );
        }
        screens.push(Value::Object(screen));
    }
    Ok(json!({
        "screens": screens,
        "navigatorTypes": navigator_types,
        "deepLinks": deep_links,
        "totalScreens": screens.len(),
    }))
}

fn screen_name_for_node(conn: &rusqlite::Connection, node_id: i64) -> Result<Option<String>> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    let Some((node_type, ref_id)) = row else {
        return Ok(None);
    };
    if node_type != "rn_screen" {
        return Ok(None);
    }
    conn.query_row("SELECT name FROM rn_screens WHERE id = ?1", [ref_id], |r| {
        r.get(0)
    })
    .optional()
    .map_err(TraceError::db)
}

fn get_screen_context(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let screen_name = req_str(args, "screen_name")?.to_string();
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT id, file_id, name, component_path, navigator_type, options, deep_link, metadata \
             FROM rn_screens ORDER BY id",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<RnScreenRow> = collect_rows(
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
            ))
        })
        .map_err(TraceError::db)?,
    )?;
    let needle = screen_name.to_lowercase();
    let screen = rows
        .iter()
        .find(|r| r.2 == screen_name || r.3.as_deref() == Some(screen_name.as_str()))
        .or_else(|| rows.iter().find(|r| r.2.to_lowercase() == needle))
        .or_else(|| {
            rows.iter()
                .find(|r| r.2.to_lowercase().starts_with(&needle))
        })
        .or_else(|| rows.iter().find(|r| r.2.to_lowercase().contains(&needle)))
        .cloned();
    let Some((id, file_id, name, component_path, nav_type, options, deep_link, metadata)) = screen
    else {
        let names: Vec<String> = rows.iter().map(|r| r.2.clone()).collect();
        let hint = candidates_suffix("available screens", &names);
        return Err(TraceError::NotFound(format!(
            "screen:{screen_name} (no React Native screen matches — pass the screen name or a prefix{hint})"
        )));
    };
    let meta: Value = metadata
        .as_deref()
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or_else(|| json!({}));
    let my_calls: Vec<String> = meta
        .get("navigationCalls")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let mut navigated_from = Vec::new();
    for (other_id, _, other_name, _, _, _, _, other_meta) in &rows {
        if *other_id == id {
            continue;
        }
        let other: Value = other_meta
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok())
            .unwrap_or_else(|| json!({}));
        if let Some(calls) = other.get("navigationCalls").and_then(|v| v.as_array()) {
            if calls.iter().any(|v| v.as_str() == Some(name.as_str())) {
                navigated_from.push(other_name.clone());
            }
        }
    }
    let mut navigates_to = Vec::new();
    for target in &my_calls {
        let lower = target.to_lowercase();
        if let Some(found) = rows
            .iter()
            .find(|r| r.2 == *target || r.3.as_deref() == Some(target.as_str()))
            .or_else(|| rows.iter().find(|r| r.2.to_lowercase().starts_with(&lower)))
            .or_else(|| {
                rows.iter()
                    .find(|r| r.3.as_deref().is_some_and(|p| p.contains(target)))
            })
        {
            navigates_to.push(found.2.clone());
        } else {
            navigates_to.push(target.clone());
        }
    }
    // Fold in `rn_navigates_to` edges so graph-only navigation is visible too.
    if let Some(nid) = node_id_of(conn, "rn_screen", id)? {
        for edge in outgoing_edges(conn, nid)? {
            if edge.edge_type != "rn_navigates_to" {
                continue;
            }
            if let Some(target) = screen_name_for_node(conn, edge.target_node_id)? {
                navigates_to.push(target);
            }
        }
        for edge in incoming_edges(conn, nid)? {
            if edge.edge_type != "rn_navigates_to" {
                continue;
            }
            if let Some(source) = screen_name_for_node(conn, edge.source_node_id)? {
                navigated_from.push(source);
            }
        }
    }
    let navigated_from = dedup_preserve(navigated_from);
    let navigates_to = dedup_preserve(navigates_to);
    let mut out = Map::new();
    out.insert("screen".into(), json!(name));
    out.insert("component".into(), json!(component_path));
    out.insert("filePath".into(), json!(file_path_by_id(conn, file_id)?));
    out.insert("navigatorType".into(), json!(nav_type));
    out.insert("navigatedFrom".into(), json!(navigated_from));
    out.insert("navigatesTo".into(), json!(navigates_to));
    out.insert("deepLink".into(), json!(deep_link));
    out.insert(
        "platformSpecific".into(),
        meta.get("platformSpecific")
            .cloned()
            .unwrap_or_else(|| json!({})),
    );
    out.insert(
        "nativeModulesUsed".into(),
        meta.get("nativeModules")
            .cloned()
            .unwrap_or_else(|| json!([])),
    );
    let mut params = Value::Null;
    if let Some(opts) = options
        .as_deref()
        .and_then(|o| serde_json::from_str::<Value>(o).ok())
    {
        if let Some(p) = opts.get("params") {
            params = p.clone();
        }
    }
    out.insert("params".into(), params);
    Ok(Value::Object(out))
}

fn get_model_context(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let model_name = req_str(args, "model_name")?.to_string();
    let conn = ctx.store.connection();
    let orm_model: Option<OrmModelRow> = conn
        .query_row(
            "SELECT id, file_id, name, orm, collection_or_table, fields, options, metadata \
             FROM orm_models WHERE name = ?1 ORDER BY id LIMIT 1",
            [model_name.as_str()],
            map_orm_model,
        )
        .optional()
        .map_err(TraceError::db)?;
    if let Some(orm) = orm_model {
        let file = file_path_by_id(conn, orm.file_id)?.unwrap_or_default();
        let mut stmt = conn
            .prepare(
                "SELECT source_model_id, target_model_id, target_model_name, kind, options, \
                        file_id, line FROM orm_associations WHERE source_model_id = ?1 ORDER BY id",
            )
            .map_err(TraceError::db)?;
        let assocs: Vec<(Option<String>, String, String)> = collect_rows(
            stmt.query_map([orm.id], |r| {
                let _src: i64 = r.get(0)?;
                let _target: Option<i64> = r.get(1)?;
                let target_name: String = r.get(2)?;
                let kind: String = r.get(3)?;
                let options: Option<String> = r.get(4)?;
                Ok((options, target_name, kind))
            })
            .map_err(TraceError::db)?,
        )?;
        let relationships: Vec<Value> = dedup_values_by_key(
            assocs
                .into_iter()
                .map(|(options, target_name, kind)| {
                    let method = options
                        .as_deref()
                        .and_then(|o| serde_json::from_str::<Value>(o).ok())
                        .and_then(|v| v.get("as").and_then(|x| x.as_str()).map(String::from));
                    let mut rel = Map::new();
                    rel.insert("type".into(), json!(kind));
                    rel.insert("relatedModel".into(), json!(target_name));
                    if let Some(method) = method {
                        rel.insert("method".into(), json!(method));
                    }
                    Value::Object(rel)
                })
                .collect(),
            relationship_key,
        );
        let fields: Value = orm
            .fields
            .as_deref()
            .and_then(|f| serde_json::from_str(f).ok())
            .unwrap_or_else(|| json!([]));
        let schema = if fields.as_array().is_some_and(|a| !a.is_empty()) {
            vec![json!({
                "tableName": orm.collection_or_table.clone().unwrap_or_else(|| format!("{}s", orm.name.to_lowercase())),
                "columns": fields,
                "operation": "schema",
            })]
        } else {
            Vec::new()
        };
        let metadata: Value = orm
            .metadata
            .as_deref()
            .and_then(|m| serde_json::from_str(m).ok())
            .unwrap_or_else(|| json!({}));
        return Ok(json!({
            "model": {
                "name": orm.name,
                "fqn": orm.name,
                "symbolId": format!("orm:{}", orm.name),
                "filePath": file,
                "orm": orm.orm,
                "collection": orm.collection_or_table,
            },
            "relationships": relationships,
            "schema": schema,
            "relatedControllers": [],
            "relatedRequests": [],
            "ormMetadata": metadata,
        }));
    }
    let model_symbol = match symbol_by_fqn_first(conn, &model_name)? {
        Some(s) => Some(s),
        None => symbol_by_fqn_first(conn, &format!("App\\Models\\{model_name}"))?,
    }
    .or_else(|| {
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                        byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                        max_nesting, param_count FROM symbols \
                 WHERE name = ?1 AND kind = 'class' ORDER BY id LIMIT 1",
            )
            .ok()?;
        let rows: Vec<SymbolRow> = stmt
            .query_map([model_name.as_str()], map_symbol)
            .ok()?
            .flatten()
            .collect();
        rows.into_iter().next()
    });
    let Some(model_symbol) = model_symbol else {
        let hint = candidates_suffix("available models", &available_orm_models(conn, 8)?);
        return Err(TraceError::NotFound(format!(
            "model:{model_name} (no ORM model or model class found — pass the model class name, e.g. User{hint})"
        )));
    };
    let Some(file_path) = file_path_by_id(conn, model_symbol.file_id)? else {
        return Err(TraceError::NotFound(format!(
            "file for model:{model_name} (symbol {} has no indexed file — try reindex)",
            model_symbol.symbol_id
        )));
    };
    let relationships = model_relationships(conn, &model_symbol)?;
    let table = model_name_to_table(&model_name);
    let schema = model_schema(conn, &table)?;
    let eco = model_ecosystem_refs(conn, &model_symbol)?;
    let mut out = Map::new();
    out.insert(
        "model".into(),
        json!({
            "name": model_symbol.name,
            "fqn": model_symbol.fqn.clone().unwrap_or_else(|| model_symbol.name.clone()),
            "symbolId": model_symbol.symbol_id,
            "filePath": file_path,
        }),
    );
    out.insert("relationships".into(), relationships);
    out.insert("schema".into(), schema);
    out.insert("relatedControllers".into(), json!([]));
    out.insert("relatedRequests".into(), json!([]));
    for (k, v) in eco {
        out.insert(k, v);
    }
    Ok(Value::Object(out))
}

struct OrmModelRow {
    id: i64,
    file_id: i64,
    name: String,
    orm: String,
    collection_or_table: Option<String>,
    fields: Option<String>,
    metadata: Option<String>,
}

fn map_orm_model(row: &rusqlite::Row<'_>) -> rusqlite::Result<OrmModelRow> {
    Ok(OrmModelRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        name: row.get(2)?,
        orm: row.get(3)?,
        collection_or_table: row.get(4)?,
        fields: row.get(5)?,
        metadata: row.get(7)?,
    })
}

fn relationship_key(rel: &Value) -> String {
    format!(
        "{}|{}|{}|{}",
        rel.get("type").and_then(Value::as_str).unwrap_or(""),
        rel.get("relatedModel")
            .and_then(Value::as_str)
            .unwrap_or(""),
        rel.get("relatedSymbolId")
            .and_then(Value::as_str)
            .unwrap_or(""),
        rel.get("method").and_then(Value::as_str).unwrap_or(""),
    )
}

fn available_orm_models(conn: &rusqlite::Connection, limit: usize) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT name FROM orm_models ORDER BY name LIMIT ?1")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([limit as i64], |r| r.get::<_, String>(0))
        .map_err(TraceError::db)?;
    collect_rows(rows)
}

fn model_relationships(conn: &rusqlite::Connection, symbol: &SymbolRow) -> Result<Value> {
    let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? else {
        return Ok(json!([]));
    };
    let rel_types = [
        "has_many",
        "belongs_to",
        "belongs_to_many",
        "has_one",
        "morphs_to",
    ];
    let mut out = Vec::new();
    for edge in outgoing_edges(conn, node_id)? {
        if !rel_types.contains(&edge.edge_type.as_str()) {
            continue;
        }
        if let Some(target) = resolve_edge_target_symbol(conn, &edge)? {
            let method = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str::<Value>(m).ok())
                .and_then(|v| v.get("method").and_then(|x| x.as_str()).map(String::from));
            let mut rel = Map::new();
            rel.insert("type".into(), json!(edge.edge_type));
            rel.insert(
                "relatedModel".into(),
                json!(target.fqn.clone().unwrap_or_else(|| target.name.clone())),
            );
            rel.insert("relatedSymbolId".into(), json!(target.symbol_id));
            if let Some(m) = method {
                rel.insert("method".into(), json!(m));
            }
            out.push(Value::Object(rel));
        }
    }
    for edge in incoming_edges(conn, node_id)? {
        if !rel_types.contains(&edge.edge_type.as_str()) {
            continue;
        }
        if let Some(source_sym) = resolve_edge_source_symbol(conn, &edge)? {
            let method = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str::<Value>(m).ok())
                .and_then(|v| v.get("method").and_then(|x| x.as_str()).map(String::from));
            let mut rel = Map::new();
            rel.insert("type".into(), json!(format!("inverse:{}", edge.edge_type)));
            rel.insert(
                "relatedModel".into(),
                json!(source_sym
                    .fqn
                    .clone()
                    .unwrap_or_else(|| source_sym.name.clone())),
            );
            rel.insert("relatedSymbolId".into(), json!(source_sym.symbol_id));
            if let Some(m) = method {
                rel.insert("method".into(), json!(m));
            }
            out.push(Value::Object(rel));
        }
    }
    let out = dedup_values_by_key(out, relationship_key);
    Ok(Value::Array(out))
}

fn model_schema(conn: &rusqlite::Connection, table: &str) -> Result<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT table_name, operation, columns, timestamp FROM migrations \
             WHERE table_name = ?1 ORDER BY timestamp ASC",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<(String, String, Option<String>, Option<String>)> = collect_rows(
        stmt.query_map([table], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .map_err(TraceError::db)?,
    )?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(table_name, operation, columns, timestamp)| {
            let cols: Value = columns
                .as_deref()
                .and_then(|c| serde_json::from_str(c).ok())
                .unwrap_or_else(|| json!([]));
            let mut obj = Map::new();
            obj.insert("tableName".into(), json!(table_name));
            obj.insert("columns".into(), cols);
            obj.insert("operation".into(), json!(operation));
            if let Some(ts) = timestamp {
                obj.insert("timestamp".into(), json!(ts));
            }
            Value::Object(obj)
        })
        .collect();
    Ok(Value::Array(out))
}

fn model_ecosystem_refs(
    conn: &rusqlite::Connection,
    symbol: &SymbolRow,
) -> Result<Vec<(String, Value)>> {
    let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? else {
        return Ok(Vec::new());
    };
    let mut result: Vec<(String, Value)> = Vec::new();
    let mut livewire = Vec::new();
    let mut data_classes = Vec::new();
    for edge in incoming_edges(conn, node_id)? {
        match edge.edge_type.as_str() {
            "livewire_uses_model" => {
                if let Some(src) = resolve_edge_source_symbol(conn, &edge)? {
                    livewire.push(json!({
                        "name": src.name,
                        "fqn": src.fqn,
                        "symbolId": src.symbol_id,
                    }));
                }
            }
            "data_wraps" => {
                if let Some(src) = resolve_edge_source_symbol(conn, &edge)? {
                    data_classes.push(json!({
                        "name": src.name,
                        "fqn": src.fqn,
                        "symbolId": src.symbol_id,
                    }));
                }
            }
            "nova_resource_for" => {
                if let Some(src) = resolve_edge_source_symbol(conn, &edge)? {
                    let (actions, filters, lenses, metrics) = sub_edge_names(
                        conn,
                        src.id,
                        "nova_action_on",
                        "nova_filter_on",
                        "nova_lens_on",
                        "nova_metric_queries",
                    )?;
                    result.push((
                        "nova".into(),
                        json!({
                            "resource": { "name": src.name, "fqn": src.fqn, "symbolId": src.symbol_id },
                            "actions": actions,
                            "filters": filters,
                            "lenses": lenses,
                            "metrics": metrics,
                        }),
                    ));
                }
            }
            "filament_resource_for" => {
                if let Some(src) = resolve_edge_source_symbol(conn, &edge)? {
                    let (relation_managers, pages, widgets, _) = sub_edge_names(
                        conn,
                        src.id,
                        "filament_relation_manager",
                        "filament_page_for",
                        "filament_widget_queries",
                        "",
                    )?;
                    result.push((
                        "filament".into(),
                        json!({
                            "resource": { "name": src.name, "fqn": src.fqn, "symbolId": src.symbol_id },
                            "relationManagers": relation_managers,
                            "pages": pages,
                            "widgets": widgets,
                        }),
                    ));
                }
            }
            _ => {}
        }
    }
    if !livewire.is_empty() {
        result.push(("livewireComponents".into(), Value::Array(livewire)));
    }
    if !data_classes.is_empty() {
        result.push(("dataClasses".into(), Value::Array(data_classes)));
    }
    Ok(result)
}

#[allow(clippy::too_many_arguments)]
fn sub_edge_names(
    conn: &rusqlite::Connection,
    symbol_id: i64,
    t1: &str,
    t2: &str,
    t3: &str,
    t4: &str,
) -> Result<SubEdgeNames> {
    let mut a = Vec::new();
    let mut b = Vec::new();
    let mut c = Vec::new();
    let mut d = Vec::new();
    let Some(nid) = node_id_of(conn, "symbol", symbol_id)? else {
        return Ok((a, b, c, d));
    };
    for edge in outgoing_edges(conn, nid)? {
        let name = if let Some(target) = resolve_edge_target_symbol(conn, &edge)? {
            target.fqn.unwrap_or(target.name)
        } else {
            edge.metadata
                .as_deref()
                .and_then(|m| serde_json::from_str::<Value>(m).ok())
                .and_then(|v| {
                    v.get("targetFqn")
                        .and_then(|x| x.as_str())
                        .map(String::from)
                })
                .unwrap_or_default()
        };
        if name.is_empty() {
            continue;
        }
        if edge.edge_type == t1 {
            a.push(name);
        } else if edge.edge_type == t2 {
            b.push(name);
        } else if edge.edge_type == t3 {
            c.push(name);
        } else if !t4.is_empty() && edge.edge_type == t4 {
            d.push(name);
        }
    }
    Ok((a, b, c, d))
}

fn model_name_to_table(name: &str) -> String {
    let short = name.rsplit('\\').next().unwrap_or(name);
    let mut snake = String::new();
    let chars: Vec<char> = short.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if i > 0 && ch.is_uppercase() && chars[i - 1].is_lowercase() {
            snake.push('_');
        }
        snake.push(ch.to_ascii_lowercase());
    }
    if snake.ends_with('y')
        && !snake.ends_with("ay")
        && !snake.ends_with("ey")
        && !snake.ends_with("oy")
        && !snake.ends_with("uy")
    {
        return format!("{}ies", &snake[..snake.len() - 1]);
    }
    if snake.ends_with('s')
        || snake.ends_with("sh")
        || snake.ends_with("ch")
        || snake.ends_with('x')
        || snake.ends_with('z')
    {
        return format!("{snake}es");
    }
    format!("{snake}s")
}

fn get_schema(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let table_name = opt_str(args, "table_name")?;
    let conn = ctx.store.connection();
    let mut tables: Vec<Value> = Vec::new();
    let mut orm_schemas: Vec<Value> = Vec::new();
    if let Some(name) = &table_name {
        if let Some(table) = reconstruct_table(conn, name)? {
            tables.push(table);
        }
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, name, orm, collection_or_table, fields, options, metadata \
                 FROM orm_models ORDER BY id",
            )
            .map_err(TraceError::db)?;
        let models: Vec<OrmModelRow> =
            collect_rows(stmt.query_map([], map_orm_model).map_err(TraceError::db)?)?;
        if let Some(model) = models.into_iter().find(|m| {
            m.name.eq_ignore_ascii_case(name)
                || m.collection_or_table
                    .as_deref()
                    .is_some_and(|c| c.eq_ignore_ascii_case(name))
        }) {
            orm_schemas.push(build_orm_schema(&model));
        }
    } else {
        let mut stmt = conn
            .prepare("SELECT table_name FROM migrations GROUP BY table_name ORDER BY table_name")
            .map_err(TraceError::db)?;
        let names: Vec<String> = collect_rows(
            stmt.query_map([], |r| r.get::<_, String>(0))
                .map_err(TraceError::db)?,
        )?;
        for name in names {
            if let Some(table) = reconstruct_table(conn, &name)? {
                tables.push(table);
            }
        }
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, name, orm, collection_or_table, fields, options, metadata \
                 FROM orm_models ORDER BY id",
            )
            .map_err(TraceError::db)?;
        let models: Vec<OrmModelRow> =
            collect_rows(stmt.query_map([], map_orm_model).map_err(TraceError::db)?)?;
        for model in models {
            orm_schemas.push(build_orm_schema(&model));
        }
    }
    let orm_schemas = dedup_values_by_key(orm_schemas, |s| {
        format!(
            "{}|{}|{}",
            s.get("name").and_then(Value::as_str).unwrap_or(""),
            s.get("orm").and_then(Value::as_str).unwrap_or(""),
            s.get("collection").and_then(Value::as_str).unwrap_or(""),
        )
    });
    let mut out = Map::new();
    out.insert("tables".into(), Value::Array(tables));
    if !orm_schemas.is_empty() {
        out.insert("ormSchemas".into(), Value::Array(orm_schemas));
    }
    Ok(Value::Object(out))
}

fn reconstruct_table(conn: &rusqlite::Connection, table_name: &str) -> Result<Option<Value>> {
    let mut stmt = conn
        .prepare(
            "SELECT operation, columns, timestamp FROM migrations \
             WHERE table_name = ?1 ORDER BY timestamp ASC",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<(String, Option<String>, Option<String>)> = collect_rows(
        stmt.query_map([table_name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(TraceError::db)?,
    )?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut column_map: Vec<(String, Value)> = Vec::new();
    let mut operations = Vec::new();
    for (operation, columns, timestamp) in rows {
        let mut op = Map::new();
        op.insert("operation".into(), json!(operation));
        if let Some(ts) = timestamp {
            op.insert("timestamp".into(), json!(ts));
        }
        operations.push(Value::Object(op));
        if operation == "drop" {
            column_map.clear();
            continue;
        }
        if let Some(cols) = columns
            .as_deref()
            .and_then(|c| serde_json::from_str::<Value>(c).ok())
        {
            if let Some(arr) = cols.as_array() {
                for col in arr {
                    let Some(name) = col.get("name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let mut tc = Map::new();
                    tc.insert("name".into(), json!(name));
                    tc.insert(
                        "type".into(),
                        json!(col
                            .get("type")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unknown")),
                    );
                    if col.get("nullable").and_then(|v| v.as_bool()) == Some(true) {
                        tc.insert("nullable".into(), json!(true));
                    }
                    if col.get("unique").and_then(|v| v.as_bool()) == Some(true) {
                        tc.insert("unique".into(), json!(true));
                    }
                    if col.get("primary").and_then(|v| v.as_bool()) == Some(true) {
                        tc.insert("primary".into(), json!(true));
                    }
                    if col.get("foreign").and_then(|v| v.as_bool()) == Some(true) {
                        tc.insert("foreign".into(), json!(true));
                    }
                    if col.get("autoIncrement").and_then(|v| v.as_bool()) == Some(true) {
                        tc.insert("autoIncrement".into(), json!(true));
                    }
                    if let Some(default) = col.get("default") {
                        if !default.is_null() {
                            let s = default
                                .as_str()
                                .map(String::from)
                                .unwrap_or_else(|| default.to_string());
                            tc.insert("default".into(), json!(s));
                        }
                    }
                    let value = Value::Object(tc);
                    if let Some(existing) = column_map.iter_mut().find(|(n, _)| n == name) {
                        existing.1 = value;
                    } else {
                        column_map.push((name.to_string(), value));
                    }
                }
            }
        }
    }
    Ok(Some(json!({
        "tableName": table_name,
        "columns": column_map.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
        "operations": operations,
    })))
}

fn build_orm_schema(model: &OrmModelRow) -> Value {
    let fields: Value = model
        .fields
        .as_deref()
        .and_then(|f| serde_json::from_str(f).ok())
        .unwrap_or_else(|| json!([]));
    let meta: Value = model
        .metadata
        .as_deref()
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or_else(|| json!({}));
    let mut out = Map::new();
    out.insert("name".into(), json!(model.name));
    out.insert("orm".into(), json!(model.orm));
    if let Some(c) = &model.collection_or_table {
        out.insert("collection".into(), json!(c));
    }
    out.insert("fields".into(), fields);
    if let Some(indexes) = meta.get("indexes") {
        out.insert("indexes".into(), indexes.clone());
    }
    Value::Object(out)
}

fn get_event_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let event_name = opt_str(args, "event_name")?;
    let conn = ctx.store.connection();
    let listener_types = ["listens_to", "django_signal_receiver"];
    let dispatch_types = ["dispatches", "celery_dispatches"];
    let mut events: Vec<Value> = Vec::new();
    if let Some(name) = event_name {
        let event_symbol = symbol_by_fqn_first(conn, &name)?
            .or(symbol_by_fqn_first(conn, &format!("App\\Events\\{name}"))?)
            .or_else(|| {
                let mut stmt = conn
                    .prepare(
                        "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, \
                                summary, byte_start, byte_end, line_start, line_end, metadata, \
                                cyclomatic, max_nesting, param_count FROM symbols \
                         WHERE name = ?1 AND kind = 'class' ORDER BY id LIMIT 1",
                    )
                    .ok()?;
                let rows: Vec<SymbolRow> = stmt
                    .query_map([name.as_str()], map_symbol)
                    .ok()?
                    .flatten()
                    .collect();
                rows.into_iter().next()
            });
        let Some(event_symbol) = event_symbol else {
            return Err(TraceError::NotFound(format!("event:{name}")));
        };
        events.push(build_event_node(
            conn,
            &event_symbol,
            &listener_types,
            &dispatch_types,
        )?);
    } else {
        let mut seen: HashSet<i64> = HashSet::new();
        let mut target_ids: Vec<i64> = Vec::new();
        for edge_type in listener_types.iter().chain(dispatch_types.iter()) {
            for edge in edges_by_type(conn, edge_type)? {
                if seen.insert(edge.target_node_id) {
                    target_ids.push(edge.target_node_id);
                }
            }
        }
        for nid in target_ids {
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [nid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some((t, ref_id)) = row {
                if t != "symbol" {
                    continue;
                }
                if let Some(sym) = symbol_by_id(conn, ref_id)? {
                    events.push(build_event_node(
                        conn,
                        &sym,
                        &listener_types,
                        &dispatch_types,
                    )?);
                }
            }
        }
    }
    Ok(json!({ "events": events }))
}

fn build_event_node(
    conn: &rusqlite::Connection,
    event_symbol: &SymbolRow,
    listener_types: &[&str],
    dispatch_types: &[&str],
) -> Result<Value> {
    let mut listeners: Vec<Value> = Vec::new();
    let mut dispatchers: Vec<Value> = Vec::new();
    let mut broadcasting: Option<Value> = None;
    if let Some(node_id) = node_id_of(conn, "symbol", event_symbol.id)? {
        for edge in incoming_edges(conn, node_id)? {
            let Some(source_sym) = resolve_edge_source_symbol(conn, &edge)? else {
                continue;
            };
            let entry = json!({
                "name": source_sym.name,
                "fqn": source_sym.fqn.clone().unwrap_or_else(|| source_sym.name.clone()),
                "symbolId": source_sym.symbol_id,
            });
            if listener_types.contains(&edge.edge_type.as_str()) {
                listeners.push(entry);
            } else if dispatch_types.contains(&edge.edge_type.as_str()) {
                dispatchers.push(entry);
            }
        }
        let mut channels = Vec::new();
        let mut broadcast_as: Option<String> = None;
        for edge in outgoing_edges(conn, node_id)? {
            let meta: Value = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str(m).ok())
                .unwrap_or_else(|| json!({}));
            if edge.edge_type == "broadcasts_on" {
                channels.push(json!({
                    "name": meta.get("channelName").and_then(|v| v.as_str()).unwrap_or(""),
                    "type": meta.get("channelType").and_then(|v| v.as_str()).unwrap_or("public"),
                }));
            } else if edge.edge_type == "broadcast_as" {
                broadcast_as = meta
                    .get("broadcastAs")
                    .and_then(|v| v.as_str())
                    .map(String::from);
            }
        }
        if !channels.is_empty() {
            let payload_fields = event_symbol
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str::<Value>(m).ok())
                .and_then(|v| v.get("payloadFields").cloned());
            let mut b = Map::new();
            b.insert("channels".into(), Value::Array(channels));
            if let Some(ba) = broadcast_as {
                b.insert("broadcastAs".into(), json!(ba));
            }
            if let Some(pf) = payload_fields {
                b.insert("payloadFields".into(), pf);
            }
            broadcasting = Some(Value::Object(b));
        }
    }
    let mut obj = Map::new();
    obj.insert("name".into(), json!(event_symbol.name));
    obj.insert(
        "fqn".into(),
        json!(event_symbol
            .fqn
            .clone()
            .unwrap_or_else(|| event_symbol.name.clone())),
    );
    obj.insert("symbolId".into(), json!(event_symbol.symbol_id));
    obj.insert("listeners".into(), Value::Array(listeners));
    obj.insert("dispatchers".into(), Value::Array(dispatchers));
    if let Some(b) = broadcasting {
        obj.insert("broadcasting".into(), b);
    }
    Ok(Value::Object(obj))
}

fn get_livewire_context(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let component_name = req_str(args, "component_name")?.to_string();
    let conn = ctx.store.connection();
    let Some(symbol) = symbol_by_fqn_first(conn, &component_name)?.or_else(|| {
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                        byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                        max_nesting, param_count FROM symbols \
                 WHERE name = ?1 AND kind = 'class' ORDER BY id LIMIT 1",
            )
            .ok()?;
        let rows: Vec<SymbolRow> = stmt
            .query_map([component_name.as_str()], map_symbol)
            .ok()?
            .flatten()
            .collect();
        rows.into_iter().next()
    }) else {
        return Err(TraceError::NotFound(component_name));
    };
    let Some(file_path) = file_path_by_id(conn, symbol.file_id)? else {
        return Err(TraceError::NotFound(format!("file for {component_name}")));
    };
    let meta: Value = symbol
        .metadata
        .as_deref()
        .and_then(|m| serde_json::from_str(m).ok())
        .unwrap_or_else(|| json!({}));
    let properties: Vec<Value> = dedup_values_by_key(
        meta.get("properties")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|p| {
                        let mut o = Map::new();
                        o.insert(
                            "name".into(),
                            json!(p.get("name").and_then(|v| v.as_str()).unwrap_or("")),
                        );
                        if let Some(t) = p.get("type").and_then(|v| v.as_str()) {
                            o.insert("type".into(), json!(t));
                        }
                        Value::Object(o)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        |p| {
            p.get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        },
    );
    let actions: Vec<Value> = dedup_values_by_key(
        meta.get("actions")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(
                        |a| json!({ "name": a.get("name").and_then(|v| v.as_str()).unwrap_or("") }),
                    )
                    .collect()
            })
            .unwrap_or_default(),
        |a| {
            a.get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        },
    );
    let mut dispatches: Vec<String> = Vec::new();
    let mut listens: Vec<String> = Vec::new();
    let mut child_components: Vec<String> = Vec::new();
    let mut view_path: Option<String> = None;
    let mut view_symbol_id: Option<String> = None;
    let mut uses_model: Option<String> = None;
    if let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? {
        for edge in outgoing_edges(conn, node_id)? {
            let edge_meta: Value = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str(m).ok())
                .unwrap_or_else(|| json!({}));
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [edge.target_node_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
            match edge.edge_type.as_str() {
                "livewire_renders" => {
                    if let Some((t, ref_id)) = &row {
                        if t == "file" {
                            view_path = file_path_by_id(conn, *ref_id)?;
                        } else if t == "symbol" {
                            if let Some(s) = symbol_by_id(conn, *ref_id)? {
                                view_symbol_id = Some(s.symbol_id);
                                view_path = file_path_by_id(conn, s.file_id)?;
                            }
                        }
                    }
                }
                "livewire_dispatches" => {
                    if let Some(ev) = edge_meta.get("event").and_then(|v| v.as_str()) {
                        dispatches.push(ev.to_string());
                    }
                }
                "livewire_uses_model" => {
                    if let Some((t, ref_id)) = &row {
                        if t == "symbol" {
                            if let Some(s) = symbol_by_id(conn, *ref_id)? {
                                uses_model = Some(s.name);
                            }
                        }
                    }
                }
                "livewire_child_of" | "livewire_form" => {
                    if let Some((t, ref_id)) = &row {
                        if t == "symbol" {
                            if let Some(s) = symbol_by_id(conn, *ref_id)? {
                                child_components.push(s.name);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for edge in incoming_edges(conn, node_id)? {
            if edge.edge_type == "livewire_listens" {
                let edge_meta: Value = edge
                    .metadata
                    .as_deref()
                    .and_then(|m| serde_json::from_str(m).ok())
                    .unwrap_or_else(|| json!({}));
                if let Some(ev) = edge_meta.get("event").and_then(|v| v.as_str()) {
                    listens.push(ev.to_string());
                }
            }
        }
    }
    let dispatches = dedup_preserve(dispatches);
    let listens = dedup_preserve(listens);
    let child_components = dedup_preserve(child_components);
    let version = match meta.get("version").and_then(|v| v.as_str()) {
        Some(v) => Some(v.to_string()),
        None => {
            if meta.get("isV3").and_then(|v| v.as_bool()) == Some(true)
                || meta.get("useForms").and_then(|v| v.as_bool()) == Some(true)
            {
                Some("v3".into())
            } else if meta.get("isV2").and_then(|v| v.as_bool()) == Some(true) {
                Some("v2".into())
            } else {
                None
            }
        }
    };
    let mut out = Map::new();
    out.insert(
        "component_class".into(),
        json!({
            "symbol_id": symbol.symbol_id,
            "name": symbol.name,
            "file": file_path,
        }),
    );
    if let Some(vp) = view_path {
        let mut v = Map::new();
        v.insert("path".into(), json!(vp));
        if let Some(vs) = view_symbol_id {
            v.insert("symbol_id".into(), json!(vs));
        }
        out.insert("view".into(), Value::Object(v));
    }
    out.insert("properties".into(), Value::Array(properties));
    out.insert("actions".into(), Value::Array(actions));
    out.insert(
        "events".into(),
        json!({ "dispatches": dispatches, "listens": listens }),
    );
    out.insert("child_components".into(), json!(child_components));
    out.insert("uses_model".into(), json!(uses_model));
    out.insert("version".into(), json!(version));
    Ok(Value::Object(out))
}

fn get_nova_resource(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let resource_name = req_str(args, "resource_name")?.to_string();
    let conn = ctx.store.connection();
    let symbol = match symbol_by_fqn_first(conn, &resource_name)? {
        Some(s) => Some(s),
        None => symbol_by_fqn_first(conn, &format!("App\\Nova\\{resource_name}"))?,
    }
    .or_else(|| {
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                        byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                        max_nesting, param_count FROM symbols \
                 WHERE name = ?1 AND kind = 'class' ORDER BY id LIMIT 1",
            )
            .ok()?;
        let rows: Vec<SymbolRow> = stmt
            .query_map([resource_name.as_str()], map_symbol)
            .ok()?
            .flatten()
            .collect();
        rows.into_iter().next()
    });
    let Some(symbol) = symbol else {
        return Err(TraceError::NotFound(format!(
            "nova_resource:{resource_name}"
        )));
    };
    let Some(file_path) = file_path_by_id(conn, symbol.file_id)? else {
        return Err(TraceError::NotFound(format!(
            "file for nova_resource:{resource_name}"
        )));
    };
    let mut model_info: Option<Value> = None;
    let mut fields: Vec<Value> = Vec::new();
    let mut actions: Vec<String> = Vec::new();
    let mut filters: Vec<String> = Vec::new();
    let mut lenses: Vec<String> = Vec::new();
    let mut metrics: Vec<String> = Vec::new();
    if let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? {
        for edge in outgoing_edges(conn, node_id)? {
            let meta: Value = edge
                .metadata
                .as_deref()
                .and_then(|m| serde_json::from_str(m).ok())
                .unwrap_or_else(|| json!({}));
            let target = resolve_edge_target_symbol(conn, &edge)?;
            match edge.edge_type.as_str() {
                "nova_resource_for" => {
                    if let Some(t) = &target {
                        model_info = Some(json!({
                            "name": t.name,
                            "fqn": t.fqn.clone().unwrap_or_else(|| t.name.clone()),
                            "symbolId": t.symbol_id,
                        }));
                    }
                    if model_info.is_none() {
                        if let Some(fqn) = meta.get("targetFqn").and_then(|v| v.as_str()) {
                            model_info = Some(json!({
                                "name": fqn.rsplit('\\').next().unwrap_or(fqn),
                                "fqn": fqn,
                            }));
                        }
                    }
                }
                "nova_field_relationship" => {
                    let mut f = Map::new();
                    f.insert(
                        "fieldType".into(),
                        json!(meta.get("fieldType").and_then(|v| v.as_str()).unwrap_or("")),
                    );
                    f.insert(
                        "label".into(),
                        json!(meta.get("label").and_then(|v| v.as_str()).unwrap_or("")),
                    );
                    f.insert(
                        "attribute".into(),
                        json!(meta.get("attribute").and_then(|v| v.as_str()).unwrap_or("")),
                    );
                    if let Some(tr) = meta.get("targetFqn").and_then(|v| v.as_str()) {
                        f.insert("targetResource".into(), json!(tr));
                    }
                    fields.push(Value::Object(f));
                }
                "nova_action_on" => push_target_name(&mut actions, target.as_ref(), &meta),
                "nova_filter_on" => push_target_name(&mut filters, target.as_ref(), &meta),
                "nova_lens_on" => push_target_name(&mut lenses, target.as_ref(), &meta),
                "nova_metric_queries" => push_target_name(&mut metrics, target.as_ref(), &meta),
                _ => {}
            }
        }
    }
    if fields.is_empty() || actions.is_empty() {
        if let Some(meta) = symbol
            .metadata
            .as_deref()
            .and_then(|m| serde_json::from_str::<Value>(m).ok())
        {
            if fields.is_empty() {
                if let Some(arr) = meta.get("fieldRelationships").and_then(|v| v.as_array()) {
                    for f in arr {
                        fields.push(json!({
                            "fieldType": f.get("fieldType").and_then(|v| v.as_str()).unwrap_or(""),
                            "label": f.get("label").and_then(|v| v.as_str()).unwrap_or(""),
                            "attribute": f.get("attribute").and_then(|v| v.as_str()).unwrap_or(""),
                            "targetResource": f.get("targetResourceFqn").cloned().unwrap_or(Value::Null),
                        }));
                    }
                }
            }
            for (key, dest) in [
                ("actions", &mut actions),
                ("filters", &mut filters),
                ("lenses", &mut lenses),
                ("metrics", &mut metrics),
            ] {
                if dest.is_empty() {
                    if let Some(arr) = meta.get(key).and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                dest.push(s.to_string());
                            }
                        }
                    }
                }
            }
            if model_info.is_none() {
                if let Some(fqn) = meta.get("modelFqn").and_then(|v| v.as_str()) {
                    model_info = Some(json!({
                        "name": fqn.rsplit('\\').next().unwrap_or(fqn),
                        "fqn": fqn,
                    }));
                }
            }
        }
    }
    let fields = dedup_values_by_key(fields, |f| {
        format!(
            "{}|{}|{}|{}",
            f.get("fieldType").and_then(Value::as_str).unwrap_or(""),
            f.get("label").and_then(Value::as_str).unwrap_or(""),
            f.get("attribute").and_then(Value::as_str).unwrap_or(""),
            f.get("targetResource")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
    });
    let actions = dedup_preserve(actions);
    let filters = dedup_preserve(filters);
    let lenses = dedup_preserve(lenses);
    let metrics = dedup_preserve(metrics);
    let mut out = Map::new();
    out.insert(
        "resource".into(),
        json!({
            "name": symbol.name,
            "fqn": symbol.fqn.clone().unwrap_or_else(|| symbol.name.clone()),
            "symbolId": symbol.symbol_id,
            "filePath": file_path,
        }),
    );
    if let Some(m) = model_info {
        out.insert("model".into(), m);
    }
    out.insert("fields".into(), Value::Array(fields));
    out.insert("actions".into(), json!(actions));
    out.insert("filters".into(), json!(filters));
    out.insert("lenses".into(), json!(lenses));
    out.insert("metrics".into(), json!(metrics));
    Ok(Value::Object(out))
}

fn push_target_name(dest: &mut Vec<String>, target: Option<&SymbolRow>, meta: &Value) {
    if let Some(t) = target {
        dest.push(t.fqn.clone().unwrap_or_else(|| t.name.clone()));
    } else if let Some(fqn) = meta.get("targetFqn").and_then(|v| v.as_str()) {
        dest.push(fqn.to_string());
    }
}

fn get_state_stores(ctx: &ToolContext, _args: &Map<String, Value>) -> Result<Value> {
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT method, uri, handler, metadata, file_id FROM routes \
             WHERE method IN ('STORE', 'SLICE', 'DISPATCH') ORDER BY id",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<StateRouteRow> = collect_rows(
        stmt.query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(TraceError::db)?,
    )?;
    let mut stores = Vec::new();
    let mut dispatches = Vec::new();
    for (method, uri, handler, metadata, file_id) in rows {
        match method.as_str() {
            "STORE" | "SLICE" => {
                stores.push(json!({
                    "type": if method == "STORE" { "zustand" } else { "redux" },
                    "name": uri
                        .strip_prefix("zustand:")
                        .or_else(|| uri.strip_prefix("redux:"))
                        .unwrap_or(&uri),
                    "handler": handler,
                    "metadata": metadata.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
                }));
            }
            "DISPATCH" => {
                let file = match file_id {
                    Some(id) => file_path_by_id(conn, id)?,
                    None => None,
                };
                dispatches.push(json!({
                    "action": uri.strip_prefix("action:").unwrap_or(&uri),
                    "file": file,
                }));
            }
            _ => {}
        }
    }
    let stores = dedup_values_by_key(stores, |s| {
        format!(
            "{}|{}|{}",
            s.get("type").and_then(Value::as_str).unwrap_or(""),
            s.get("name").and_then(Value::as_str).unwrap_or(""),
            s.get("handler").and_then(Value::as_str).unwrap_or(""),
        )
    });
    let dispatches = dedup_values_by_key(dispatches, |d| {
        format!(
            "{}|{}",
            d.get("action").and_then(Value::as_str).unwrap_or(""),
            d.get("file").and_then(Value::as_str).unwrap_or(""),
        )
    });
    Ok(json!({
        "stores": stores,
        "dispatches": dispatches,
        "totalStores": stores.len(),
        "totalDispatches": dispatches.len(),
    }))
}

// ── find_usages ─────────────────────────────────────────────────────────────

fn find_usages(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    let fqn = opt_str(args, "fqn")?;
    let file_path = opt_str(args, "file_path")?;
    let include_ambiguous = opt_bool(args, "include_ambiguous_text_matched")?.unwrap_or(false);
    let limit = clamp_i64(opt_i64(args, "limit")?, 50, 1, 1000) as usize;
    let detail_level = opt_str(args, "detail_level")?;

    let conn = ctx.store.connection();
    let mut target = Map::new();
    let node_id: Option<i64>;
    let mut resolved_symbol: Option<SymbolRow> = None;
    let resolved_file: Option<String>;

    if symbol_id.is_some() || fqn.is_some() {
        let input = symbol_id.as_deref().or(fqn.as_deref());
        let Some((sym, _, path)) =
            resolve_symbol_flexible(ctx, symbol_id.as_deref(), fqn.as_deref())?
        else {
            return Err(TraceError::NotFound(input.unwrap_or("unknown").to_string()));
        };
        target.insert("symbol_id".into(), json!(sym.symbol_id));
        target.insert("fqn".into(), json!(sym.fqn));
        target.insert("file".into(), json!(path));
        node_id = node_id_of(conn, "symbol", sym.id)?;
        resolved_file = Some(path);
        resolved_symbol = Some(sym);
    } else if let Some(fp) = &file_path {
        let Some((fid, path, _, _)) = resolve_file(&ctx.store, &ctx.project_root, fp)? else {
            return Err(TraceError::NotFound(fp.clone()));
        };
        target.insert("file".into(), json!(path));
        node_id = node_id_of(conn, "file", fid)?;
        resolved_file = Some(path);
    } else {
        return Err(TraceError::InvalidInput(
            "find_usages needs a target: pass one of symbol_id, fqn, or file_path. Use search() to locate the symbol first."
                .into(),
        ));
    }

    let Some(node_id) = node_id else {
        // Node not in the graph (symbol/file indexed but no edges yet): treat
        // the same as a zero-result lookup so evidence, coverage caveats and
        // the retrieval verdict stay consistent.
        let anchor = symbol_id
            .clone()
            .or_else(|| fqn.clone())
            .or_else(|| file_path.clone())
            .unwrap_or_default();
        return zero_find_usages_payload(
            ctx,
            conn,
            target,
            &anchor,
            resolved_symbol.as_ref(),
            resolved_file.as_deref(),
            tiers_json(&empty_tiers()),
            detail_level.as_deref() == Some("minimal"),
        );
    };

    // CHA expansion for methods.
    let mut all_target_nodes: Vec<i64> = vec![node_id];
    let mut alias_names: HashMap<i64, String> = HashMap::new();
    let mut cha_expansion: Vec<Value> = Vec::new();
    if let Some(sym) = &resolved_symbol {
        let matches = expand_method_via_cha(conn, sym)?;
        if matches.len() > 1 {
            all_target_nodes = matches.iter().map(|m| m.node_id).collect();
            for m in matches.iter().filter(|m| m.relation != "self") {
                alias_names.insert(m.node_id, m.symbol.name.clone());
                cha_expansion.push(json!({
                    "symbol_id": m.symbol.symbol_id,
                    "name": m.symbol.name,
                    "relation": m.relation,
                }));
            }
        }
    }

    let mut incoming: Vec<(EdgeLite, Option<String>)> = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();
    for target_nid in &all_target_nodes {
        for edge in incoming_edges(conn, *target_nid)? {
            let key = format!(
                "{}:{}:{}",
                edge.source_node_id, edge.target_node_id, edge.edge_type
            );
            if !seen_keys.insert(key) {
                continue;
            }
            let via = if *target_nid != node_id {
                alias_names.get(target_nid).cloned()
            } else {
                None
            };
            incoming.push((edge, via));
        }
    }

    let mut references: Vec<Value> = Vec::new();
    for (edge, via_cha) in &incoming {
        let source_row: Option<(String, i64)> = conn
            .query_row(
                "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                [edge.source_node_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(TraceError::db)?;
        let Some((source_type, ref_id)) = source_row else {
            continue;
        };
        let file: String;
        let mut symbol_value = Value::Null;
        if source_type == "symbol" {
            let Some(sym) = symbol_by_id(conn, ref_id)? else {
                continue;
            };
            file = file_path_by_id(conn, sym.file_id)?.unwrap_or_default();
            symbol_value = json!({
                "symbol_id": sym.symbol_id,
                "name": sym.name,
                "kind": sym.kind,
                "fqn": sym.fqn,
                "signature": sym.signature,
                "line_start": sym.line_start,
            });
        } else if source_type == "file" {
            file = file_path_by_id(conn, ref_id)?.unwrap_or_default();
        } else {
            file = format!("[{source_type}:{ref_id}]");
        }
        let mut item = Map::new();
        item.insert("edge_type".into(), json!(edge.edge_type));
        item.insert("resolution_tier".into(), json!(infer_resolution(edge)));
        item.insert("symbol".into(), symbol_value);
        item.insert("file".into(), json!(file));
        if let Some(v) = via_cha {
            item.insert("via_cha".into(), json!(v));
        }
        references.push(Value::Object(item));
    }

    // Phantom god-node filter.
    let mut kept = references;
    let mut ambiguous_filtered: Option<Value> = None;
    if !include_ambiguous && (symbol_id.is_some() || fqn.is_some()) {
        if let Some(sym) = &resolved_symbol {
            let collisions = count_symbols_by_name(conn, &sym.name)?;
            if collisions >= 3 {
                let before = kept.len();
                kept.retain(|r| {
                    r.get("resolution_tier").and_then(|v| v.as_str()) != Some("text_matched")
                });
                let dropped = before - kept.len();
                if dropped > 0 {
                    ambiguous_filtered = Some(json!({
                        "dropped": dropped,
                        "nameCollisions": collisions,
                    }));
                }
            }
        }
    }

    let mut tiers = empty_tiers();
    for r in &kept {
        if let Some(tier) = r.get("resolution_tier").and_then(|v| v.as_str()) {
            bump_tier(&mut tiers, tier);
        }
    }

    let total = kept.len();
    let page: Vec<Value> = if total > limit {
        let mut sorted = kept.clone();
        sorted.sort_by_key(|r| {
            resolution_rank(
                r.get("resolution_tier")
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
            )
        });
        sorted.into_iter().take(limit).collect()
    } else {
        kept
    };

    // Minimal detail level + zero-result evidence path.
    if total == 0 {
        let anchor = symbol_id
            .clone()
            .or_else(|| fqn.clone())
            .or_else(|| file_path.clone())
            .unwrap_or_default();
        return zero_find_usages_payload(
            ctx,
            conn,
            target,
            &anchor,
            resolved_symbol.as_ref(),
            resolved_file.as_deref(),
            tiers_json(&tiers),
            detail_level.as_deref() == Some("minimal"),
        );
    }

    let minimal_selected = detail_level.as_deref() == Some("minimal");
    let repo_stale = compute_repo_freshness(&ctx.store, &ctx.project_root)
        .and_then(|v| v.get("repo_is_stale").and_then(Value::as_bool))
        .unwrap_or(false);
    let mut references_stale: Option<bool> = None;
    let mut out = Map::new();
    out.insert("target".into(), Value::Object(target));
    if minimal_selected {
        let refs_stale = page.iter().any(|r| {
            let file = r.get("file").and_then(|v| v.as_str()).unwrap_or("");
            file_freshness(ctx, conn, file) != "fresh"
        });
        references_stale = Some(refs_stale || repo_stale);
        let compact: Vec<Value> = page
            .iter()
            .map(|r| {
                let sym = r.get("symbol");
                let mut item = Map::new();
                item.insert("file".into(), r.get("file").cloned().unwrap_or(Value::Null));
                item.insert(
                    "line".into(),
                    sym.and_then(|s| s.get("line_start"))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
                if let Some(name) = sym.and_then(|s| s.get("name")).cloned() {
                    item.insert("name".into(), name);
                }
                Value::Object(item)
            })
            .collect();
        out.insert("references".into(), Value::Array(compact));
        out.insert("detail_level".into(), json!("minimal"));
    } else {
        // Freshness enrichment + `_meta`.
        let mut freshness_counts = [0i64; 3]; // fresh, edited_uncommitted, stale_index
        let enriched: Vec<Value> = page
            .iter()
            .map(|r| {
                let file = r.get("file").and_then(|v| v.as_str()).unwrap_or("");
                let level = file_freshness(ctx, conn, file);
                let idx = match level {
                    "fresh" => 0,
                    "edited_uncommitted" => 1,
                    _ => 2,
                };
                freshness_counts[idx] += 1;
                let mut item = r.clone();
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("_freshness".into(), json!(level));
                }
                item
            })
            .collect();
        let total_assessed = enriched.len() as f64;
        if total_assessed > 0.0 {
            let count = enriched.len();
            // Mirrors computeRetrievalConfidence with scores = [1.0; references.len()].
            let max_score = 1.0_f64;
            let top1 = 1.0_f64;
            let top2 = if count > 1 { 1.0_f64 } else { 0.0_f64 };
            let top1_strength = (top1 / max_score).clamp(0.0, 1.0);
            let top_gap = ((top1 - top2).max(0.0) / max_score).clamp(0.0, 1.0);
            let identity_match = 0.0_f64;
            let freshness_signal = freshness_counts[0] as f64 / total_assessed;
            let confidence = 0.4 * top1_strength
                + 0.25 * top_gap
                + 0.2 * identity_match
                + 0.15 * freshness_signal;
            let confidence = (confidence * 1000.0).round() / 1000.0;
            let signals = json!({
                "top1_strength": top1_strength,
                "top_gap": top_gap,
                "identity_match": identity_match,
                "freshness": (freshness_signal * 1000.0).round() / 1000.0,
            });
            out.insert("references".into(), Value::Array(enriched));
            let combined_stale = freshness_counts[1] + freshness_counts[2] > 0 || repo_stale;
            references_stale = Some(combined_stale);
            out.insert(
                "_meta".into(),
                json!({
                    "freshness": {
                        "fresh": freshness_counts[0],
                        "edited_uncommitted": freshness_counts[1],
                        "stale_index": freshness_counts[2],
                        "repo_is_stale": combined_stale,
                    },
                    "confidence": confidence,
                    "confidence_signals": signals,
                }),
            );
        } else {
            out.insert("references".into(), Value::Array(enriched));
        }
    }
    out.insert("total".into(), json!(total));
    out.insert("resolution_tiers".into(), tiers_json(&tiers));
    let usage_signals = {
        let coverage = verdict::StoreCoverage::read(conn);
        let mut signals = verdict::base_signals(&coverage);
        signals.match_count = page.len();
        signals.truncated = page.len() < total;
        signals.stale = references_stale;
        signals
    };
    verdict::apply_verdict(&mut out, &usage_signals, minimal_selected);
    if page.len() < total {
        out.insert(
            "truncated".into(),
            json!({ "returned": page.len(), "of": total }),
        );
    }
    if !cha_expansion.is_empty() {
        out.insert("cha_expansion".into(), Value::Array(cha_expansion));
    }
    if let Some(af) = ambiguous_filtered {
        out.insert("ambiguous_filtered".into(), af);
    }
    Ok(Value::Object(out))
}

/// Shared zero-result `find_usages` payload: negative evidence,
/// `empty_result_note` caveat and the retrieval verdict. Used both for a
/// healthy lookup with zero references and for a target that has no graph
/// node yet (mirrors TS framework.ts, which treats the latter as total 0).
#[allow(clippy::too_many_arguments)]
fn zero_find_usages_payload(
    ctx: &ToolContext,
    conn: &rusqlite::Connection,
    target: Map<String, Value>,
    anchor: &str,
    resolved_symbol: Option<&SymbolRow>,
    resolved_file: Option<&str>,
    resolution_tiers: Value,
    minimal: bool,
) -> Result<Value> {
    let (files, symbols) = graph_stats(conn)?;
    let mut ev = negative_evidence(
        files,
        symbols,
        "find_usages",
        "indexed_no_edges",
        Some(anchor),
    );
    let occ = probe_symbol_name(ctx, anchor);
    if let Some(obj) = ev.as_object_mut() {
        if let Some(kind) = resolved_symbol.map(|s| s.kind.clone()) {
            if kind != "interface" && kind != "type" {
                if let Some(bare) = extract_bare_name(anchor) {
                    if occ > 2 && !is_common_name(&bare) {
                        obj.insert("verdict".into(), json!("resolver_gap_suspected"));
                        obj.insert("text_occurrences".into(), json!(occ));
                        let suggestion = format!(
                            "Symbol indexed but edges incomplete. search_text finds {occ} occurrences of \"{bare}\" — the resolver likely missed parametric / dynamic call sites. Confirm with search_text or grep."
                        );
                        obj.insert("suggestion".into(), json!(suggestion));
                    }
                }
            }
        }
    }
    let mut out = Map::new();
    out.insert("target".into(), Value::Object(target));
    out.insert("references".into(), json!([]));
    out.insert("total".into(), json!(0));
    out.insert("resolution_tiers".into(), resolution_tiers);
    let resolver_gap = ev
        .get("verdict")
        .and_then(Value::as_str)
        .is_some_and(|v| v == "resolver_gap_suspected");
    out.insert("evidence".into(), ev);
    let caveat = empty_result_caveat(ctx, conn, resolved_file);
    if let Some((note, _)) = &caveat {
        out.insert("empty_result_note".into(), json!(note));
    }
    let signals = zero_usage_signals(
        ctx,
        conn,
        caveat.as_ref().map(|(_, reason)| *reason),
        compute_repo_freshness(&ctx.store, &ctx.project_root),
        resolver_gap,
    );
    verdict::apply_verdict(&mut out, &signals, minimal);
    Ok(Value::Object(out))
}

fn is_common_name(name: &str) -> bool {
    matches!(
        name,
        "push"
            | "pop"
            | "shift"
            | "unshift"
            | "slice"
            | "splice"
            | "concat"
            | "join"
            | "map"
            | "filter"
            | "reduce"
            | "forEach"
            | "find"
            | "some"
            | "every"
            | "includes"
            | "indexOf"
            | "sort"
            | "get"
            | "set"
            | "has"
            | "delete"
            | "clear"
            | "add"
            | "size"
            | "keys"
            | "values"
            | "entries"
            | "then"
            | "catch"
            | "finally"
            | "resolve"
            | "reject"
            | "all"
            | "race"
            | "allSettled"
            | "init"
            | "start"
            | "stop"
            | "run"
            | "next"
            | "prev"
            | "open"
            | "close"
            | "read"
            | "write"
            | "send"
            | "receive"
            | "load"
            | "save"
            | "create"
            | "update"
            | "destroy"
            | "render"
            | "mount"
            | "unmount"
            | "on"
            | "off"
            | "emit"
            | "toString"
            | "valueOf"
            | "len"
            | "str"
            | "int"
            | "list"
            | "dict"
            | "tuple"
            | "append"
            | "extend"
            | "remove"
            | "print"
            | "range"
            | "iter"
            | "__init__"
            | "__str__"
            | "__repr__"
    )
}

fn file_freshness(ctx: &ToolContext, conn: &rusqlite::Connection, file_path: &str) -> &'static str {
    let row: Option<(Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT byte_length, mtime_ms FROM files WHERE path = ?1",
            [file_path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((byte_length, mtime_ms)) = row else {
        return "fresh";
    };
    let abs = ctx.project_root.join(file_path);
    let Ok(meta) = fs::metadata(&abs) else {
        return "stale_index";
    };
    let size_now = meta.len() as i64;
    let mtime_now = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    let len_changed = byte_length.is_some_and(|b| b != size_now);
    let mtime_changed = match (mtime_ms, mtime_now) {
        (Some(a), Some(b)) => (a - b).abs() > 1_000,
        _ => false,
    };
    if len_changed || mtime_changed {
        "edited_uncommitted"
    } else {
        "fresh"
    }
}

/// Build the note AND its machine-readable reason for a zero-result
/// usage/caller response. Mirrors TS `buildEmptyResultCaveat` (including the
/// per-file freshness check). First hit wins: not indexed, index behind the
/// file on disk, no call edges, too few call edges, low resolved share.
fn empty_result_caveat(
    ctx: &ToolContext,
    conn: &rusqlite::Connection,
    file_path: Option<&str>,
) -> Option<(String, &'static str)> {
    let path = file_path?;
    let row: Option<(Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT language, mtime_ms FROM files WHERE path = ?1",
            [path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((language, mtime_ms)) = row else {
        return Some((
            cap_note(&format!(
                "{path} is not in the index; this zero reflects coverage, not the code."
            )),
            verdict::NOT_INDEXED,
        ));
    };

    if !caveat_file_is_fresh(&ctx.project_root, path, mtime_ms) {
        return Some((
            cap_note(&format!(
                "Index is behind {path} on disk — reindex before reading this zero as \"no callers\"."
            )),
            verdict::INDEX_STALE,
        ));
    }

    let language = language.filter(|l| !l.is_empty())?;
    let (total, resolved): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(CASE WHEN e.resolution_tier IN ('scip_resolved','lsp_resolved','ast_resolved') THEN 1 ELSE 0 END), 0)
             FROM edges e
             JOIN edge_types et ON et.id = e.edge_type_id
             JOIN nodes n ON n.id = e.source_node_id
             LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id
             JOIN files f ON f.id = CASE n.node_type WHEN 'symbol' THEN s.file_id WHEN 'file' THEN n.ref_id END
             WHERE et.name IN ('calls','references') AND f.language = ?1",
            [language.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap_or((0, 0));
    if total == 0 {
        return Some((
            cap_note(&format!(
                "No {language} call edges in this index at all — this zero reflects coverage, not the code."
            )),
            verdict::NO_CALL_EDGES,
        ));
    }
    if total < 20 {
        return Some((
            cap_note(&format!(
                "Only {total} {language} call edges indexed — too few to read this zero as proof of no callers."
            )),
            verdict::SPARSE_CALL_EDGES,
        ));
    }
    let share = resolved as f64 / total as f64;
    if share < 0.5 {
        return Some((
            cap_note(&format!(
                "Only {}% of {language} call edges here resolve — this zero may be a resolver gap, not absence.",
                (share * 100.0).round() as i64
            )),
            verdict::LOW_EDGE_RESOLUTION,
        ));
    }
    None
}

/// Per-file freshness check matching TS `computeFileFreshness`: missing file
/// or missing baseline mtime count as fresh; an mtime newer than the indexed
/// baseline marks the file stale.
fn caveat_file_is_fresh(root: &Path, rel_path: &str, indexed_mtime_ms: Option<i64>) -> bool {
    let Ok(meta) = fs::metadata(root.join(rel_path)) else {
        return false;
    };
    let Some(indexed_mtime_ms) = indexed_mtime_ms else {
        return true;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let Ok(age) = modified.duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    let current_ms = age.as_millis() as i64;
    current_ms <= indexed_mtime_ms
}

/// Note-only wrapper used by `get_call_graph` evidence.
fn empty_result_note(
    ctx: &ToolContext,
    conn: &rusqlite::Connection,
    file_path: Option<&str>,
) -> Option<String> {
    empty_result_caveat(ctx, conn, file_path).map(|(note, _)| note)
}

/// Verdict signals for a zero-result `find_usages` response.
fn zero_usage_signals(
    _ctx: &ToolContext,
    conn: &rusqlite::Connection,
    caveat_reason: Option<&'static str>,
    repo_freshness: Option<Value>,
    resolver_gap: bool,
) -> verdict::VerdictSignals {
    let coverage = verdict::StoreCoverage::read(conn);
    let mut signals = verdict::base_signals(&coverage);
    signals.match_count = 0;
    signals.not_indexed = caveat_reason == Some(verdict::NOT_INDEXED);
    signals.stale = if caveat_reason == Some(verdict::INDEX_STALE) {
        Some(true)
    } else {
        repo_freshness.and_then(|v| v.get("repo_is_stale").and_then(Value::as_bool))
    };
    signals.edge_caveat = match caveat_reason {
        Some(verdict::NO_CALL_EDGES) => Some(verdict::NO_CALL_EDGES),
        Some(verdict::SPARSE_CALL_EDGES) => Some(verdict::SPARSE_CALL_EDGES),
        Some(verdict::LOW_EDGE_RESOLUTION) => Some(verdict::LOW_EDGE_RESOLUTION),
        _ => None,
    };
    signals.resolver_gap = resolver_gap;
    signals
}

fn cap_note(text: &str) -> String {
    if text.chars().count() <= 140 {
        return text.to_string();
    }
    let mut out: String = text.chars().take(139).collect();
    out.push('…');
    out
}

// ── get_call_graph ──────────────────────────────────────────────────────────

fn call_edge_types() -> &'static [&'static str] {
    &[
        "calls",
        "references",
        "dispatches",
        "routes_to",
        "validates_with",
        "nest_injects",
        "graphql_resolves",
        "aws_call",
        "polars_udf",
        "polars_dataframe_flow",
        "esm_imports",
        "imports",
        "uses",
        "renders_component",
        "uses_composable",
    ]
}

fn get_call_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    let fqn = opt_str(args, "fqn")?;
    let depth = clamp_i64(opt_i64(args, "depth")?, 2, 1, 20).min(10);
    let conn = ctx.store.connection();
    let Some((symbol, _, file_path)) =
        resolve_symbol_flexible(ctx, symbol_id.as_deref(), fqn.as_deref())?
    else {
        return Err(TraceError::NotFound(
            symbol_id.or(fqn).unwrap_or_else(|| "unknown".into()),
        ));
    };
    let Some(root_node_id) = node_id_of(conn, "symbol", symbol.id)? else {
        let root = json!({
            "symbol_id": symbol.symbol_id,
            "name": symbol.name,
            "kind": symbol.kind,
            "file": file_path,
            "line": symbol.line_start,
            "calls": [],
            "called_by": [],
        });
        let mut out = Map::new();
        out.insert("root".into(), root);
        out.insert("edge_types_used".into(), json!([]));
        out.insert("max_depth".into(), json!(depth));
        out.insert("resolution_tiers".into(), tiers_json(&empty_tiers()));
        return add_call_graph_evidence(ctx, out, &symbol.symbol_id, Some(&symbol), &file_path);
    };

    // CHA aliases merge edges into the root.
    let cha_matches = expand_method_via_cha(conn, &symbol)?;
    let alias_node_ids: HashSet<i64> = cha_matches
        .iter()
        .filter(|m| m.relation != "self")
        .map(|m| m.node_id)
        .collect();

    let mut edge_types_used: Vec<String> = Vec::new();
    let mut tiers = empty_tiers();
    let mut node_info: HashMap<i64, CallNodeInfo> = HashMap::new();
    let mut visited: HashSet<i64> = HashSet::new();
    let mut frontier: Vec<i64> = vec![root_node_id];
    visited.insert(root_node_id);
    for alias in &alias_node_ids {
        visited.insert(*alias);
        frontier.push(*alias);
    }
    node_info.insert(
        root_node_id,
        CallNodeInfo {
            symbol_ref_id: symbol.id,
            outgoing: Vec::new(),
            incoming: Vec::new(),
        },
    );

    for _ in 0..depth {
        if frontier.is_empty() {
            break;
        }
        let mut new_neighbors: HashSet<i64> = HashSet::new();
        for pivot in &frontier {
            let edges = outgoing_edges(conn, *pivot)?;
            let inc = incoming_edges(conn, *pivot)?;
            for edge in edges {
                if !call_edge_types().contains(&edge.edge_type.as_str()) {
                    continue;
                }
                if !edge_types_used.contains(&edge.edge_type) {
                    edge_types_used.push(edge.edge_type.clone());
                }
                let tier = infer_resolution(&edge);
                bump_tier(&mut tiers, tier);
                let effective_pivot = if alias_node_ids.contains(pivot) {
                    root_node_id
                } else {
                    *pivot
                };
                if let Some(info) = node_info.get_mut(&effective_pivot) {
                    if edge.source_node_id == *pivot
                        && !visited.contains(&edge.target_node_id)
                        && !alias_node_ids.contains(&edge.target_node_id)
                    {
                        info.outgoing.push(CallEdgeRef {
                            node_id: edge.target_node_id,
                            edge_type: edge.edge_type.clone(),
                            resolution: tier.to_string(),
                        });
                        new_neighbors.insert(edge.target_node_id);
                    }
                }
            }
            for edge in inc {
                if !call_edge_types().contains(&edge.edge_type.as_str()) {
                    continue;
                }
                if !edge_types_used.contains(&edge.edge_type) {
                    edge_types_used.push(edge.edge_type.clone());
                }
                let tier = infer_resolution(&edge);
                bump_tier(&mut tiers, tier);
                let effective_pivot = if alias_node_ids.contains(pivot) {
                    root_node_id
                } else {
                    *pivot
                };
                if let Some(info) = node_info.get_mut(&effective_pivot) {
                    if edge.target_node_id == *pivot
                        && !visited.contains(&edge.source_node_id)
                        && !alias_node_ids.contains(&edge.source_node_id)
                    {
                        info.incoming.push(CallEdgeRef {
                            node_id: edge.source_node_id,
                            edge_type: edge.edge_type.clone(),
                            resolution: tier.to_string(),
                        });
                        new_neighbors.insert(edge.source_node_id);
                    }
                }
            }
        }
        if new_neighbors.is_empty() {
            break;
        }
        let mut next_frontier = Vec::new();
        for nid in new_neighbors {
            let row: Option<(String, i64)> = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [nid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
            let Some((t, ref_id)) = row else {
                continue;
            };
            if t != "symbol" {
                continue;
            }
            visited.insert(nid);
            node_info.insert(
                nid,
                CallNodeInfo {
                    symbol_ref_id: ref_id,
                    outgoing: Vec::new(),
                    incoming: Vec::new(),
                },
            );
            next_frontier.push(nid);
        }
        frontier = next_frontier;
    }

    let root_tree = build_call_graph_tree(
        conn,
        root_node_id,
        depth,
        "both",
        &node_info,
        &mut HashSet::new(),
    )?;

    let mut out = Map::new();
    out.insert("root".into(), root_tree);
    out.insert("edge_types_used".into(), json!(edge_types_used));
    out.insert("max_depth".into(), json!(depth));
    out.insert("resolution_tiers".into(), tiers_json(&tiers));
    let is_isolated = out
        .get("root")
        .map(|r| {
            let calls = r
                .get("calls")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let called_by = r
                .get("called_by")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            calls == 0 && called_by == 0
        })
        .unwrap_or(false);
    if is_isolated {
        return add_call_graph_evidence(ctx, out, &symbol.symbol_id, Some(&symbol), &file_path);
    }
    Ok(Value::Object(out))
}

struct CallNodeInfo {
    symbol_ref_id: i64,
    outgoing: Vec<CallEdgeRef>,
    incoming: Vec<CallEdgeRef>,
}

struct CallEdgeRef {
    node_id: i64,
    edge_type: String,
    resolution: String,
}

fn build_call_graph_tree(
    conn: &rusqlite::Connection,
    node_id: i64,
    depth: i64,
    direction: &str,
    info_map: &HashMap<i64, CallNodeInfo>,
    visited: &mut HashSet<i64>,
) -> Result<Value> {
    let Some(info) = info_map.get(&node_id) else {
        return Ok(json!({
            "symbol_id": "", "name": "?", "kind": "unknown", "file": "", "line": null
        }));
    };
    let Some(sym) = symbol_by_id(conn, info.symbol_ref_id)? else {
        return Ok(json!({
            "symbol_id": "", "name": "?", "kind": "unknown", "file": "", "line": null
        }));
    };
    let file = file_path_by_id(conn, sym.file_id)?.unwrap_or_default();
    visited.insert(node_id);
    let mut base = Map::new();
    base.insert("symbol_id".into(), json!(sym.symbol_id));
    base.insert("name".into(), json!(sym.name));
    base.insert("kind".into(), json!(sym.kind));
    base.insert("file".into(), json!(file));
    base.insert("line".into(), json!(sym.line_start));
    if depth <= 0 {
        return Ok(Value::Object(base));
    }
    let mut calls: Vec<Value> = Vec::new();
    if direction != "up" {
        for edge in &info.outgoing {
            if visited.contains(&edge.node_id) || !info_map.contains_key(&edge.node_id) {
                continue;
            }
            let mut child = build_call_graph_tree(
                conn,
                edge.node_id,
                depth - 1,
                "down",
                info_map,
                &mut visited.clone(),
            )?;
            if let Some(obj) = child.as_object_mut() {
                obj.insert(
                    "edge".into(),
                    json!({ "resolution": edge.resolution, "edge_type": edge.edge_type }),
                );
            }
            calls.push(child);
        }
    }
    let mut called_by: Vec<Value> = Vec::new();
    if direction != "down" {
        for edge in &info.incoming {
            if visited.contains(&edge.node_id) || !info_map.contains_key(&edge.node_id) {
                continue;
            }
            let mut child = build_call_graph_tree(
                conn,
                edge.node_id,
                depth - 1,
                "up",
                info_map,
                &mut visited.clone(),
            )?;
            if let Some(obj) = child.as_object_mut() {
                obj.insert(
                    "edge".into(),
                    json!({ "resolution": edge.resolution, "edge_type": edge.edge_type }),
                );
            }
            called_by.push(child);
        }
    }
    if !calls.is_empty() {
        base.insert("calls".into(), Value::Array(calls));
    }
    if !called_by.is_empty() {
        base.insert("called_by".into(), Value::Array(called_by));
    }
    Ok(Value::Object(base))
}

fn add_call_graph_evidence(
    ctx: &ToolContext,
    mut out: Map<String, Value>,
    symbol_id: &str,
    symbol: Option<&SymbolRow>,
    file_path: &str,
) -> Result<Value> {
    let conn = ctx.store.connection();
    let (files, symbols) = graph_stats(conn)?;
    let mut ev = negative_evidence(
        files,
        symbols,
        "get_call_graph",
        "indexed_no_edges",
        Some(symbol_id),
    );
    let occ = probe_symbol_name(ctx, symbol_id);
    if let Some(obj) = ev.as_object_mut() {
        if let Some(kind) = symbol.map(|s| s.kind.clone()) {
            if kind != "interface" && kind != "type" && occ > 2 {
                if let Some(bare) = extract_bare_name(symbol_id) {
                    if !is_common_name(&bare) {
                        obj.insert("verdict".into(), json!("resolver_gap_suspected"));
                        obj.insert("text_occurrences".into(), json!(occ));
                    }
                }
            }
        }
    }
    out.insert(
        "_methodology".into(),
        json!({
            "algorithm": "index_call_graph",
            "signals": [
                "import edges extracted from AST by language plugins",
                "explicit call references tracked during symbol indexing",
                "LSP call hierarchy resolution (when lsp.enabled, for supported languages)"
            ],
            "confidence_formula": "Tier-based: lsp_resolved (compiler-grade) > ast_resolved (static AST) > ast_inferred (heuristic) > text_matched (name similarity). Dynamic dispatch resolved when LSP enabled; otherwise limited to static AST.",
            "limitations": [
                "LSP resolution requires lsp.enabled and language server installed",
                "dynamic dispatch resolved only with LSP; AST-only misses polymorphism",
                "higher-order function calls may be missing without LSP",
                "accuracy depends on language plugin AST pass completeness",
                "stale if index has not been refreshed since last edit"
            ],
        }),
    );
    out.insert("evidence".into(), ev);
    if let Some(note) = empty_result_note(ctx, conn, Some(file_path)) {
        out.insert("empty_result_note".into(), json!(note));
    }
    Ok(Value::Object(out))
}

// ── get_tests_for ───────────────────────────────────────────────────────────

fn get_tests_for(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    let fqn = opt_str(args, "fqn")?;
    let file_path = opt_str(args, "file_path")?;
    let min_confidence =
        opt_str(args, "min_confidence")?.unwrap_or_else(|| "import_and_call".into());
    let conn = ctx.store.connection();

    let target_file: Option<String>;
    let mut target_symbol: Option<SymbolRow> = None;
    let mut symbol_node_id: Option<i64> = None;
    let file_node_id: Option<i64>;

    if symbol_id.is_some() || fqn.is_some() {
        let Some((sym, fid, path)) =
            resolve_symbol_flexible(ctx, symbol_id.as_deref(), fqn.as_deref())?
        else {
            return Err(TraceError::NotFound(
                symbol_id.or(fqn).unwrap_or_else(|| "unknown".into()),
            ));
        };
        target_file = Some(path);
        symbol_node_id = node_id_of(conn, "symbol", sym.id)?;
        file_node_id = node_id_of(conn, "file", fid)?;
        target_symbol = Some(sym);
    } else if let Some(fp) = &file_path {
        let Some((fid, path, _, _)) = resolve_file(&ctx.store, &ctx.project_root, fp)? else {
            return Err(TraceError::NotFound(fp.clone()));
        };
        target_file = Some(path);
        file_node_id = node_id_of(conn, "file", fid)?;
    } else {
        return Err(TraceError::InvalidInput(
            "get_tests_for needs a target: pass one of symbol_id, fqn, or file_path. Use search() to locate the symbol first."
                .into(),
        ));
    }

    let file_level =
        collect_file_level_tests(conn, target_file.as_deref(), symbol_node_id, file_node_id)?;
    if target_symbol.is_none() {
        let mut out = Map::new();
        let mut tgt = Map::new();
        tgt.insert("file".into(), json!(target_file));
        out.insert("target".into(), Value::Object(tgt));
        out.insert("tests".into(), Value::Array(file_level.clone()));
        out.insert("total".into(), json!(file_level.len()));
        if file_level.is_empty() {
            enrich_empty_tests(
                ctx,
                &mut out,
                symbol_id
                    .as_deref()
                    .or(fqn.as_deref())
                    .or(file_path.as_deref()),
                None,
            );
        }
        return Ok(Value::Object(out));
    }

    let target_symbol = target_symbol.unwrap();
    let min_rank = match min_confidence.as_str() {
        "direct_invocation" => 2,
        "text_match" => 0,
        _ => 1,
    };

    // Build direct-call file IDs and importer file IDs.
    let mut direct_file_ids: HashSet<i64> = HashSet::new();
    if let Some(nid) = symbol_node_id {
        for edge in incoming_edges(conn, nid)? {
            if edge.edge_type == "test_covers" || infer_resolution(&edge) == "text_matched" {
                continue;
            }
            if let Some(src) = resolve_edge_source_symbol(conn, &edge)? {
                direct_file_ids.insert(src.file_id);
            } else if let Some((t, ref_id)) = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [edge.source_node_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?
            {
                if t == "file" {
                    direct_file_ids.insert(ref_id);
                }
            }
        }
    }
    let mut importer_file_ids: HashSet<i64> = HashSet::new();
    if let Some(nid) = file_node_id {
        for edge in incoming_edges(conn, nid)? {
            if let Some((t, ref_id)) = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [edge.source_node_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?
            {
                if t == "file" {
                    importer_file_ids.insert(ref_id);
                }
            }
        }
    }
    let name_pattern =
        regex::Regex::new(&format!(r"\b{}\b", regex::escape(&target_symbol.name))).ok();

    let mut narrowed: Vec<Value> = Vec::new();
    for cand in file_level.clone() {
        let cand_file = cand.get("test_file").and_then(|v| v.as_str()).unwrap_or("");
        let cand_edge_type = cand.get("edge_type").and_then(|v| v.as_str()).unwrap_or("");
        if cand_edge_type == "test_covers" {
            let mut item = cand.clone();
            if let Some(obj) = item.as_object_mut() {
                obj.insert("confidence".into(), json!("direct_invocation"));
            }
            narrowed.push(item);
            continue;
        }
        let file_row: Option<i64> = conn
            .query_row("SELECT id FROM files WHERE path = ?1", [cand_file], |r| {
                r.get(0)
            })
            .optional()
            .map_err(TraceError::db)?;
        let Some(file_id) = file_row else {
            continue;
        };
        let mut confidence: Option<&str> = None;
        if direct_file_ids.contains(&file_id) {
            confidence = Some("direct_invocation");
        }
        let line_hit =
            find_first_matching_line(&ctx.project_root, cand_file, name_pattern.as_ref());
        let mut line = line_hit;
        let mut enclosing: Option<(String, String, i64)> = None;
        if let Some(lh) = line_hit {
            enclosing = find_enclosing_test_block(conn, file_id, lh)?;
            if confidence.is_none() {
                confidence = Some(if importer_file_ids.contains(&file_id) {
                    "import_and_call"
                } else {
                    "text_match"
                });
            }
        } else if confidence.is_none() {
            continue;
        }
        let mut item = cand.clone();
        if let Some(obj) = item.as_object_mut() {
            if let Some((sid, sname, sline)) = enclosing {
                obj.insert("symbol_id".into(), json!(sid));
                obj.insert("test_name".into(), json!(sname));
                obj.insert("line".into(), json!(sline));
                line = None;
            } else if let Some(l) = line {
                obj.insert("line".into(), json!(l));
                line = None;
            }
            if let Some(c) = confidence {
                obj.insert("confidence".into(), json!(c));
            }
        }
        if let Some(obj) = item.as_object() {
            let c = obj.get("confidence").and_then(|v| v.as_str()).unwrap_or("");
            let rank = match c {
                "direct_invocation" => 2,
                "import_and_call" => 1,
                _ => 0,
            };
            if rank < min_rank {
                continue;
            }
        }
        let _ = line;
        narrowed.push(item);
    }

    let mut out = Map::new();
    let mut tgt = Map::new();
    tgt.insert("symbol_id".into(), json!(target_symbol.symbol_id));
    tgt.insert("file".into(), json!(target_file));
    out.insert("target".into(), Value::Object(tgt));
    if narrowed.is_empty() {
        out.insert("tests".into(), Value::Array(file_level.clone()));
        out.insert("total".into(), json!(file_level.len()));
        out.insert("symbol_filtered".into(), json!(true));
        out.insert("fell_back_to_file_level".into(), json!(true));
    } else {
        out.insert("total".into(), json!(narrowed.len()));
        out.insert("tests".into(), Value::Array(narrowed));
        out.insert("symbol_filtered".into(), json!(true));
    }
    if out.get("total").and_then(|v| v.as_i64()) == Some(0) {
        enrich_empty_tests(
            ctx,
            &mut out,
            Some(&target_symbol.symbol_id),
            Some(&target_symbol.kind),
        );
    }
    Ok(Value::Object(out))
}

fn enrich_empty_tests(
    ctx: &ToolContext,
    out: &mut Map<String, Value>,
    anchor: Option<&str>,
    kind: Option<&str>,
) {
    let conn = ctx.store.connection();
    let Ok((files, symbols)) = graph_stats(conn) else {
        return;
    };
    let anchor = anchor.unwrap_or("");
    let mut ev = negative_evidence(
        files,
        symbols,
        "get_tests_for",
        "indexed_no_edges",
        Some(anchor),
    );
    let occ = probe_symbol_name(ctx, anchor);
    if let Some(obj) = ev.as_object_mut() {
        if kind.is_some_and(|k| k != "interface" && k != "type") && occ > 2 {
            if let Some(bare) = extract_bare_name(anchor) {
                if !is_common_name(&bare) {
                    obj.insert("verdict".into(), json!("resolver_gap_suspected"));
                    obj.insert("text_occurrences".into(), json!(occ));
                }
            }
        }
    }
    out.insert("evidence".into(), ev);
}

fn collect_file_level_tests(
    conn: &rusqlite::Connection,
    target_file: Option<&str>,
    symbol_node_id: Option<i64>,
    file_node_id: Option<i64>,
) -> Result<Vec<Value>> {
    let mut tests = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut node_ids: Vec<i64> = Vec::new();
    if let Some(n) = symbol_node_id {
        node_ids.push(n);
    }
    if let Some(n) = file_node_id {
        node_ids.push(n);
    }
    for nid in node_ids {
        for edge in incoming_edges(conn, nid)? {
            if edge.edge_type != "test_covers" {
                continue;
            }
            if let Some((t, ref_id)) = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [edge.source_node_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?
            {
                if t == "file" {
                    if let Some(path) = file_path_by_id(conn, ref_id)? {
                        if seen.insert(path.clone()) {
                            tests.push(json!({ "test_file": path, "edge_type": "test_covers" }));
                        }
                    }
                } else if t == "symbol" {
                    if let Some(sym) = symbol_by_id(conn, ref_id)? {
                        if let Some(path) = file_path_by_id(conn, sym.file_id)? {
                            if seen.insert(path.clone()) {
                                let mut item = Map::new();
                                item.insert("test_file".into(), json!(path));
                                item.insert("symbol_id".into(), json!(sym.symbol_id));
                                item.insert("test_name".into(), json!(sym.name));
                                item.insert("line".into(), json!(sym.line_start));
                                item.insert("edge_type".into(), json!("test_covers"));
                                tests.push(Value::Object(item));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(target_file) = target_file {
        let base_name = Path::new(target_file)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let mut variants = vec![base_name.to_lowercase()];
        let normalized = snake_kebab(base_name);
        if normalized != variants[0] {
            variants.push(normalized);
        }
        let files = ctx_files_for_tests(conn)?;
        for (path, _) in files {
            if seen.contains(&path) || !is_test_file(&path) {
                continue;
            }
            let test_base = Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if variants.iter().any(|v| test_base.contains(v)) {
                seen.insert(path.clone());
                tests.push(json!({ "test_file": path, "edge_type": "heuristic_path" }));
            }
        }
    }
    Ok(tests)
}

fn ctx_files_for_tests(conn: &rusqlite::Connection) -> Result<Vec<(String, i64)>> {
    let mut stmt = conn
        .prepare("SELECT path, id FROM files ORDER BY path")
        .map_err(TraceError::db)?;
    let rows = collect_rows(
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?,
    )?;
    Ok(rows)
}

fn snake_kebab(base_name: &str) -> String {
    let mut out = String::new();
    for (i, ch) in base_name.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn find_first_matching_line(root: &Path, rel: &str, pattern: Option<&regex::Regex>) -> Option<i64> {
    let pattern = pattern?;
    let content = fs::read_to_string(root.join(rel)).ok()?;
    for (idx, line) in content.lines().enumerate() {
        if pattern.is_match(line) {
            return Some(idx as i64 + 1);
        }
    }
    None
}

fn find_enclosing_test_block(
    conn: &rusqlite::Connection,
    file_id: i64,
    line: i64,
) -> Result<Option<(String, String, i64)>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                    byte_start, byte_end, line_start, line_end, metadata, cyclomatic, max_nesting, \
                    param_count FROM symbols WHERE file_id = ?1",
        )
        .map_err(TraceError::db)?;
    let symbols = collect_rows(
        stmt.query_map([file_id], map_symbol)
            .map_err(TraceError::db)?,
    )?;
    let mut best: Option<SymbolRow> = None;
    let mut best_span = i64::MAX;
    for s in symbols {
        let (Some(start), Some(end)) = (s.line_start, s.line_end) else {
            continue;
        };
        if line < start || line > end {
            continue;
        }
        let span = end - start;
        if span < best_span {
            best_span = span;
            best = Some(s);
        }
    }
    Ok(best.map(|s| (s.symbol_id, s.name, s.line_start.unwrap_or(line))))
}

fn is_test_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.ends_with(".test.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".test.js")
        || lower.ends_with(".test.jsx")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with(".spec.js")
        || lower.ends_with(".spec.jsx")
        || lower.ends_with("_test.py")
        || lower.ends_with("test.php")
        || lower.contains("/tests/")
        || lower.contains("/__tests__/")
        || lower.starts_with("tests/")
        || lower.contains("test_")
}

// ── discover_claude_sessions ────────────────────────────────────────────────

fn discover_claude_sessions(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    if opt_bool(args, "add_as_subprojects")?.unwrap_or(false) {
        return Err(TraceError::Unsupported(
            "discover_claude_sessions: add_as_subprojects=true needs the multi-repo topology store, which is not available in this build"
                .into(),
        ));
    }
    let scan_root = opt_str(args, "scan_root")?
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".claude")
                .join("projects")
        });
    if !scan_root.exists() {
        return Err(TraceError::InvalidInput(format!(
            "Claude projects root not found: {}",
            scan_root.display()
        )));
    }
    let exclude_default = opt_bool(args, "exclude_current")?.unwrap_or(true);
    let exclude_prefix = if exclude_default {
        Some(ctx.project_root.to_string_lossy().to_string())
    } else {
        None
    };
    let only_existing = opt_bool(args, "only_existing")?.unwrap_or(true);
    let limit = opt_i64(args, "limit")?.unwrap_or(50).max(0) as usize;

    let entries = fs::read_dir(&scan_root).map_err(|e| {
        TraceError::InvalidInput(format!("Failed to read {}: {e}", scan_root.display()))
    })?;
    let mut total_dirs = 0i64;
    let mut sessions: Vec<Value> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        total_dirs += 1;
        let dir_name = entry.file_name().to_string_lossy().to_string();
        let Some(decoded) = decode_claude_project_name(&dir_name) else {
            continue;
        };
        if let Some(excl) = &exclude_prefix {
            if &decoded == excl {
                continue;
            }
        }
        let path = Path::new(&decoded);
        let exists = path.is_dir();
        if only_existing && !exists {
            continue;
        }
        let project_state_dir = entry.path();
        let session_files = count_session_files(&project_state_dir);
        let has_memory = project_state_dir.join("memory").exists();
        let last_active_ms = fs::metadata(&project_state_dir)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        let mut item = Map::new();
        item.insert("projectPath".into(), json!(decoded));
        item.insert("exists".into(), json!(exists));
        item.insert("sessionFiles".into(), json!(session_files));
        item.insert("hasMemory".into(), json!(has_memory));
        item.insert("lastActiveMs".into(), json!(last_active_ms));
        sessions.push(Value::Object(item));
    }
    sessions.sort_by(|a, b| {
        let am = a.get("lastActiveMs").and_then(|v| v.as_i64()).unwrap_or(0);
        let bm = b.get("lastActiveMs").and_then(|v| v.as_i64()).unwrap_or(0);
        bm.cmp(&am)
    });
    if limit > 0 && sessions.len() > limit {
        sessions.truncate(limit);
    }
    Ok(json!({
        "scannedRoot": scan_root.to_string_lossy(),
        "totalDirs": total_dirs,
        "sessions": sessions,
    }))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn decode_claude_project_name(name: &str) -> Option<String> {
    if !name.starts_with('-') {
        return None;
    }
    let tokens: Vec<&str> = name[1..].split('-').filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() {
        return Some("/".into());
    }
    let mut current = PathBuf::from("/");
    let mut i = 0usize;
    while i < tokens.len() {
        let Ok(entries) = fs::read_dir(&current) else {
            return Some(fallback_decode(&current, &tokens[i..]));
        };
        let entry_set: HashSet<String> = entries
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        let mut matched: Option<usize> = None;
        for j in (i + 1..=tokens.len()).rev() {
            let candidate = tokens[i..j].join("-");
            if entry_set.contains(&candidate) {
                current = current.join(candidate);
                matched = Some(j);
                break;
            }
        }
        match matched {
            Some(j) => i = j,
            None => return Some(fallback_decode(&current, &tokens[i..])),
        }
    }
    Some(current.to_string_lossy().to_string())
}

fn fallback_decode(base: &Path, rest: &[&str]) -> String {
    base.join(rest.join("/")).to_string_lossy().to_string()
}

fn count_session_files(dir: &Path) -> i64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.ends_with(".jsonl") || n.ends_with(".json")
        })
        .count() as i64
}

// ── Intent / domain tools ───────────────────────────────────────────────────

#[derive(Clone)]
struct DomainRow {
    id: i64,
    name: String,
    parent_id: Option<i64>,
    description: Option<String>,
    confidence: f64,
}

fn domain_rows(conn: &rusqlite::Connection) -> Result<Vec<DomainRow>> {
    let mut stmt = conn
        .prepare("SELECT id, name, parent_id, description, confidence FROM domains ORDER BY name")
        .map_err(TraceError::db)?;
    let rows = collect_rows(
        stmt.query_map([], |r| {
            Ok(DomainRow {
                id: r.get(0)?,
                name: r.get(1)?,
                parent_id: r.get(2)?,
                description: r.get(3)?,
                confidence: r.get::<_, Option<f64>>(4)?.unwrap_or(1.0),
            })
        })
        .map_err(TraceError::db)?,
    )?;
    Ok(rows)
}

fn directory_domain(seg: &str) -> Option<&'static str> {
    Some(match seg {
        "auth" | "authentication" | "login" => "authentication",
        "billing" | "payment" | "payments" | "checkout" => "payments",
        "subscription" | "subscriptions" => "subscriptions",
        "user" | "users" | "account" | "accounts" | "profile" => "users",
        "notification" | "notifications" | "email" => "notifications",
        "admin" | "dashboard" => "admin",
        "order" | "orders" => "orders",
        "product" | "products" | "catalog" | "inventory" => "products",
        "shipping" | "delivery" => "shipping",
        "search" => "search",
        "report" | "reports" | "reporting" | "analytics" => "reporting",
        "settings" => "settings",
        "config" | "configuration" => "configuration",
        "api" => "api",
        "webhook" | "webhooks" => "webhooks",
        "integration" | "integrations" | "sync" => "integrations",
        "queue" | "job" | "jobs" => "messaging",
        "event" | "events" => "events",
        "cache" | "database" | "storage" => "infrastructure",
        "upload" | "media" | "image" | "file" => "media",
        "security" | "permission" | "role" => "security",
        "test" | "tests" | "spec" => "testing",
        "migration" | "migrations" | "seed" | "seeders" => "database",
        _ => return None,
    })
}

fn classify_symbol_domain(file_path: &str, name: &str) -> Option<(String, f64)> {
    let segments: Vec<String> = file_path
        .to_lowercase()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    let mut best: Option<(String, f64)> = None;
    for seg in &segments {
        if let Some(domain) = directory_domain(seg) {
            if best.as_ref().map(|(_, c)| 0.7 > *c).unwrap_or(true) {
                best = Some((domain.to_string(), 0.7));
            }
        }
    }
    if best.is_none() {
        let lower = name.to_lowercase();
        for (domain, words) in [
            (
                "authentication",
                &["auth", "login", "logout", "session", "token", "credential"][..],
            ),
            (
                "payments",
                &[
                    "payment",
                    "billing",
                    "invoice",
                    "charge",
                    "refund",
                    "subscription",
                ][..],
            ),
            (
                "users",
                &["user", "account", "profile", "registration", "signup"][..],
            ),
            (
                "notifications",
                &["notification", "notify", "alert", "email", "sms", "push"][..],
            ),
            ("orders", &["order", "cart", "checkout", "purchase"][..]),
            (
                "products",
                &["product", "catalog", "item", "sku", "inventory"][..],
            ),
            (
                "shipping",
                &["shipping", "delivery", "tracking", "fulfillment"][..],
            ),
            ("search", &["search", "filter", "query"][..]),
            (
                "reporting",
                &["report", "analytics", "metric", "statistic", "dashboard"][..],
            ),
            ("admin", &["admin", "management", "moderate"][..]),
            (
                "integrations",
                &["webhook", "callback", "integration", "sync"][..],
            ),
            ("messaging", &["queue", "job", "worker", "dispatch"][..]),
            ("infrastructure", &["cache", "redis", "memcache"][..]),
            ("media", &["upload", "media", "image", "attachment"][..]),
            (
                "security",
                &["permission", "role", "acl", "policy", "gate"][..],
            ),
            ("testing", &["test", "spec", "mock", "stub", "fixture"][..]),
            ("database", &["migration", "schema", "seed"][..]),
            ("configuration", &["config", "setting", "preference"][..]),
            (
                "observability",
                &["logging", "audit", "trace", "monitor"][..],
            ),
        ] {
            if words.iter().any(|w| lower.contains(w)) {
                best = Some((domain.to_string(), 0.5));
                break;
            }
        }
    }
    best
}

fn classifiable_symbols_batch(
    conn: &rusqlite::Connection,
    limit: i64,
    offset: i64,
) -> Result<Vec<(i64, String, String)>> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.name, f.path FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE s.kind IN ('class','function','method','interface','trait','enum','type') \
             ORDER BY s.id LIMIT ?1 OFFSET ?2",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![limit, offset], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(TraceError::db)?;
    collect_rows(rows)
}

fn ensure_domains(ctx: &ToolContext) -> Result<()> {
    let conn = ctx.store.connection();
    let existing = domain_rows(conn)?;
    if !existing.is_empty() {
        return Ok(());
    }
    // Step 1: infer taxonomy from a bounded sample (matches TS DOMAIN_SAMPLE_LIMIT=500).
    let sample = classifiable_symbols_batch(conn, 500, 0)?;
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, name, path) in &sample {
        if let Some((domain, _)) = classify_symbol_domain(path, name) {
            *counts.entry(domain).or_insert(0) += 1;
        }
    }
    let mut domain_ids: HashMap<String, i64> = HashMap::new();
    let mut ordered: Vec<(String, usize)> = counts.into_iter().collect();
    ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (domain, count) in ordered {
        if count < 2 {
            continue;
        }
        let id = ensure_domain_row(conn, &domain)?;
        domain_ids.insert(domain, id);
    }
    // Step 2: classify every classifiable symbol in batches (no sample cap).
    const BATCH: i64 = 500;
    let mut offset = 0i64;
    loop {
        let batch = classifiable_symbols_batch(conn, BATCH, offset)?;
        if batch.is_empty() {
            break;
        }
        for (symbol_id, name, path) in &batch {
            let Some((domain, conf)) = classify_symbol_domain(path, name) else {
                continue;
            };
            let domain_id = if let Some(id) = domain_ids.get(&domain) {
                *id
            } else {
                let id = ensure_domain_row(conn, &domain)?;
                domain_ids.insert(domain, id);
                id
            };
            conn.execute(
                "INSERT OR REPLACE INTO symbol_domains (symbol_id, domain_id, relevance, inferred_by, is_manual) \
                 VALUES (?1, ?2, ?3, 'heuristic', 0)",
                params![symbol_id, domain_id, conf],
            )
            .map_err(TraceError::db)?;
        }
        offset += BATCH;
        if (batch.len() as i64) < BATCH {
            break;
        }
    }
    Ok(())
}

fn ensure_domain_row(conn: &rusqlite::Connection, name: &str) -> Result<i64> {
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM domains WHERE name = ?1 AND parent_id IS NULL",
            [name],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map_err(TraceError::db)?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO domains (name, parent_id, description, confidence, is_manual) \
         VALUES (?1, NULL, ?2, 0.7, 0)",
        params![name, format!("Business domain: {name}")],
    )
    .map_err(TraceError::db)?;
    Ok(conn.last_insert_rowid())
}

fn query_by_intent(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let query = req_str(args, "query")?.to_string();
    let limit = clamp_i64(opt_i64(args, "limit")?, 15, 1, 50) as usize;
    let conn = ctx.store.connection();
    let fts_hits = search_symbol_rows(ctx, &query, limit * 2)?;
    let mut symbols: Vec<Value> = Vec::new();
    let mut domains_touched: Vec<String> = Vec::new();
    for hit in fts_hits {
        let Some(file_path) = file_path_by_id(conn, hit.file_id)? else {
            continue;
        };
        let domain: Option<(String, f64)> = conn
            .query_row(
                "SELECT d.name, sd.relevance FROM symbol_domains sd JOIN domains d ON d.id = sd.domain_id \
                 WHERE sd.symbol_id = ?1 ORDER BY sd.relevance DESC LIMIT 1",
                [hit.id],
                |r| Ok((r.get(0)?, r.get::<_, Option<f64>>(1)?.unwrap_or(0.0))),
            )
            .optional()
            .map_err(TraceError::db)?;
        let (domain_name, relevance) = domain.unwrap_or_else(|| ("uncategorized".into(), 0.0));
        if !domains_touched.contains(&domain_name) {
            domains_touched.push(domain_name.clone());
        }
        symbols.push(json!({
            "symbol_id": hit.symbol_id,
            "name": hit.name,
            "kind": hit.kind,
            "file": file_path,
            "domain": domain_name,
            "relevance": relevance,
        }));
        if symbols.len() >= limit {
            break;
        }
    }
    // Domain-name / description matches.
    let query_lower = query.to_lowercase();
    for d in domain_rows(conn)? {
        let name_match = d.name.to_lowercase().contains(&query_lower);
        let desc_match = d
            .description
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains(&query_lower));
        if name_match || desc_match {
            if !domains_touched.contains(&d.name) {
                domains_touched.push(d.name.clone());
            }
            if symbols.len() >= limit {
                break;
            }
            let domain_symbols = symbols_for_domain(conn, d.id, true)?;
            for ds in domain_symbols.into_iter().take(5) {
                if symbols.len() >= limit {
                    break;
                }
                let sid = ds.get("symbol_id").and_then(|v| v.as_str()).unwrap_or("");
                if symbols
                    .iter()
                    .any(|s| s.get("symbol_id").and_then(|v| v.as_str()) == Some(sid))
                {
                    continue;
                }
                symbols.push(json!({
                    "symbol_id": sid,
                    "name": ds.get("name"),
                    "kind": ds.get("kind"),
                    "file": ds.get("file"),
                    "domain": d.name,
                    "relevance": ds.get("relevance"),
                }));
            }
        }
    }
    symbols.truncate(limit);
    let mut out = Map::new();
    out.insert("query".into(), json!(query));
    out.insert("symbols".into(), Value::Array(symbols));
    out.insert("domains_touched".into(), json!(domains_touched));
    if out
        .get("symbols")
        .and_then(|v| v.as_array())
        .is_some_and(|a| a.is_empty())
    {
        let (files, syms) = graph_stats(conn)?;
        out.insert(
            "evidence".into(),
            negative_evidence(files, syms, "query_by_intent", "not_found", None),
        );
    }
    Ok(Value::Object(out))
}

fn search_symbol_rows(ctx: &ToolContext, query: &str, limit: usize) -> Result<Vec<SymbolRow>> {
    let conn = ctx.store.connection();
    let tokens: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    let match_expr = tokens
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let sql = "SELECT s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
                      s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, \
                      s.line_end, s.metadata, s.cyclomatic, s.max_nesting, s.param_count \
               FROM symbols_fts JOIN symbols s ON s.id = symbols_fts.rowid \
               WHERE symbols_fts MATCH ?1 ORDER BY bm25(symbols_fts), s.name COLLATE NOCASE LIMIT ?2";
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![match_expr, limit as i64], map_symbol)
        .map_err(TraceError::db)?;
    let mut out = collect_rows(rows)?;
    if out.is_empty() {
        let pattern = format!("%{}%", tokens[0].replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, parent_id, signature, summary, \
                        byte_start, byte_end, line_start, line_end, metadata, cyclomatic, \
                        max_nesting, param_count FROM symbols \
                 WHERE name LIKE ?1 ESCAPE '\\' OR fqn LIKE ?1 ESCAPE '\\' \
                 ORDER BY name COLLATE NOCASE, id LIMIT ?2",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params![pattern, limit as i64], map_symbol)
            .map_err(TraceError::db)?;
        out = collect_rows(rows)?;
    }
    Ok(out)
}

fn symbols_for_domain(
    conn: &rusqlite::Connection,
    domain_id: i64,
    include_children: bool,
) -> Result<Vec<Value>> {
    let mut ids = if include_children {
        let mut out = collect_descendant_ids(conn, domain_id, &mut HashSet::new())?;
        out.push(domain_id);
        out
    } else {
        vec![domain_id]
    };
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT s.id, s.symbol_id, s.name, s.kind, f.path, sd.relevance \
         FROM symbol_domains sd JOIN symbols s ON sd.symbol_id = s.id \
         JOIN files f ON s.file_id = f.id WHERE sd.domain_id IN ({placeholders}) \
         ORDER BY sd.relevance DESC"
    );
    let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
    let val_refs: Vec<&dyn rusqlite::ToSql> =
        ids.iter().map(|id| id as &dyn rusqlite::ToSql).collect();
    let rows = stmt
        .query_map(val_refs.as_slice(), |r| {
            Ok(json!({
                "symbol_id": r.get::<_, String>(1)?,
                "name": r.get::<_, String>(2)?,
                "kind": r.get::<_, String>(3)?,
                "file": r.get::<_, String>(4)?,
                "relevance": r.get::<_, Option<f64>>(5)?.unwrap_or(0.0),
            }))
        })
        .map_err(TraceError::db)?;
    collect_rows(rows)
}

fn collect_descendant_ids(
    conn: &rusqlite::Connection,
    parent_id: i64,
    visited: &mut HashSet<i64>,
) -> Result<Vec<i64>> {
    if !visited.insert(parent_id) {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare("SELECT id FROM domains WHERE parent_id = ?1")
        .map_err(TraceError::db)?;
    let children: Vec<i64> = collect_rows(
        stmt.query_map([parent_id], |r| r.get(0))
            .map_err(TraceError::db)?,
    )?;
    let mut out = Vec::new();
    for child in children {
        out.push(child);
        out.extend(collect_descendant_ids(conn, child, visited)?);
    }
    Ok(out)
}

fn get_domain_map(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let depth = clamp_i64(opt_i64(args, "depth")?, 3, 1, 5);
    ensure_domains(ctx)?;
    let conn = ctx.store.connection();
    let all = domain_rows(conn)?;
    let counts = symbol_counts_per_domain(conn)?;
    let tree = build_domain_tree(&all, &counts, None, 1, depth);
    let total_domains = all.len();
    let mapped: i64 = conn
        .query_row(
            "SELECT COUNT(DISTINCT symbol_id) FROM symbol_domains",
            [],
            |r| r.get(0),
        )
        .map_err(TraceError::db)?;
    let total_symbols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM symbols WHERE kind IN ('class','function','method','interface','trait','enum','type')",
            [],
            |r| r.get(0),
        )
        .map_err(TraceError::db)?;
    Ok(json!({
        "domains": tree,
        "stats": {
            "totalDomains": total_domains,
            "mappedSymbols": mapped,
            "unmappedSymbols": total_symbols - mapped,
        },
    }))
}

fn symbol_counts_per_domain(conn: &rusqlite::Connection) -> Result<HashMap<i64, i64>> {
    let mut stmt = conn
        .prepare("SELECT domain_id, COUNT(*) FROM symbol_domains GROUP BY domain_id")
        .map_err(TraceError::db)?;
    let mut map = HashMap::new();
    for row in stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
        .map_err(TraceError::db)?
    {
        let (id, count) = row.map_err(TraceError::db)?;
        map.insert(id, count);
    }
    Ok(map)
}

fn build_domain_tree(
    all: &[DomainRow],
    counts: &HashMap<i64, i64>,
    parent_id: Option<i64>,
    current_depth: i64,
    max_depth: i64,
) -> Vec<Value> {
    let children: Vec<&DomainRow> = all.iter().filter(|d| d.parent_id == parent_id).collect();
    children
        .into_iter()
        .map(|d| {
            let child_nodes = if current_depth >= max_depth {
                Vec::new()
            } else {
                build_domain_tree(all, counts, Some(d.id), current_depth + 1, max_depth)
            };
            json!({
                "id": d.id,
                "name": d.name,
                "description": d.description,
                "confidence": d.confidence,
                "symbol_count": counts.get(&d.id).copied().unwrap_or(0),
                "children": child_nodes,
            })
        })
        .collect()
}

fn find_domain_by_path(conn: &rusqlite::Connection, path: &str) -> Result<Option<DomainRow>> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let mut parent: Option<i64> = None;
    let mut current: Option<DomainRow> = None;
    for part in parts {
        let row: Option<DomainRow> = conn
            .query_row(
                "SELECT id, name, parent_id, description, confidence FROM domains \
                 WHERE name = ?1 AND parent_id IS ?2",
                params![part, parent],
                |r| {
                    Ok(DomainRow {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        parent_id: r.get(2)?,
                        description: r.get(3)?,
                        confidence: r.get::<_, Option<f64>>(4)?.unwrap_or(1.0),
                    })
                },
            )
            .optional()
            .map_err(TraceError::db)?;
        let Some(row) = row else {
            return Ok(None);
        };
        parent = Some(row.id);
        current = Some(row);
    }
    Ok(current)
}

fn get_domain_context(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let domain_name = req_str(args, "domain")?.to_string();
    let include_related = opt_bool(args, "include_related")?.unwrap_or(false);
    ensure_domains(ctx)?;
    let conn = ctx.store.connection();
    let domain = match find_domain_by_path(conn, &domain_name)? {
        Some(d) => d,
        None => {
            let first = domain_name.split('/').next().unwrap_or(&domain_name);
            match find_domain_by_path(conn, first)? {
                Some(d) => d,
                None => {
                    let all: Vec<String> = domain_rows(conn)?.into_iter().map(|d| d.name).collect();
                    return Err(TraceError::NotFound(format!(
                        "{domain_name} ({})",
                        all.join(", ")
                    )));
                }
            }
        }
    };
    let syms = symbols_for_domain(conn, domain.id, true)?;
    let files: Vec<String> = {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for s in &syms {
            if let Some(f) = s.get("file").and_then(|v| v.as_str()) {
                if seen.insert(f.to_string()) {
                    out.push(f.to_string());
                }
            }
        }
        out
    };
    let mut related_domains: Vec<String> = Vec::new();
    if include_related {
        for dep in cross_domain_deps(conn, Some(domain.id))? {
            let source = dep
                .get("source_domain")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let target = dep
                .get("target_domain")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if source != domain.name && !related_domains.contains(&source.to_string()) {
                related_domains.push(source.to_string());
            }
            if target != domain.name && !related_domains.contains(&target.to_string()) {
                related_domains.push(target.to_string());
            }
        }
    }
    let symbols: Vec<Value> = syms
        .into_iter()
        .take(100)
        .map(|s| {
            json!({
                "symbol_id": s.get("symbol_id"),
                "name": s.get("name"),
                "kind": s.get("kind"),
                "file": s.get("file"),
                "relevance": s.get("relevance"),
            })
        })
        .collect();
    Ok(json!({
        "domain": { "name": domain.name, "description": domain.description },
        "symbols": symbols,
        "files": files,
        "related_domains": related_domains,
    }))
}

fn cross_domain_deps(conn: &rusqlite::Connection, focus: Option<i64>) -> Result<Vec<Value>> {
    let sql = if focus.is_some() {
        "SELECT d1.name, d2.name, et.name, COUNT(*) as cnt \
         FROM edges e \
         JOIN nodes n1 ON e.source_node_id = n1.id AND n1.node_type = 'symbol' \
         JOIN nodes n2 ON e.target_node_id = n2.id AND n2.node_type = 'symbol' \
         JOIN symbol_domains sd1 ON sd1.symbol_id = n1.ref_id \
         JOIN symbol_domains sd2 ON sd2.symbol_id = n2.ref_id \
         JOIN domains d1 ON d1.id = sd1.domain_id \
         JOIN domains d2 ON d2.id = sd2.domain_id \
         JOIN edge_types et ON e.edge_type_id = et.id \
         WHERE sd1.domain_id != sd2.domain_id AND (sd1.domain_id = ?1 OR sd2.domain_id = ?1) \
         GROUP BY sd1.domain_id, sd2.domain_id, et.name ORDER BY cnt DESC"
    } else {
        "SELECT d1.name, d2.name, et.name, COUNT(*) as cnt \
         FROM edges e \
         JOIN nodes n1 ON e.source_node_id = n1.id AND n1.node_type = 'symbol' \
         JOIN nodes n2 ON e.target_node_id = n2.id AND n2.node_type = 'symbol' \
         JOIN symbol_domains sd1 ON sd1.symbol_id = n1.ref_id \
         JOIN symbol_domains sd2 ON sd2.symbol_id = n2.ref_id \
         JOIN domains d1 ON d1.id = sd1.domain_id \
         JOIN domains d2 ON d2.id = sd2.domain_id \
         JOIN edge_types et ON e.edge_type_id = et.id \
         WHERE sd1.domain_id != sd2.domain_id \
         GROUP BY sd1.domain_id, sd2.domain_id, et.name ORDER BY cnt DESC"
    };
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let rows: Vec<(String, String, String, i64)> = if let Some(id) = focus {
        collect_rows(
            stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(TraceError::db)?,
        )?
    } else {
        collect_rows(
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(TraceError::db)?,
        )?
    };
    let mut order: Vec<String> = Vec::new();
    let mut pairs: HashMap<String, (String, String, i64, Vec<String>)> = HashMap::new();
    for (source, target, edge_type, cnt) in rows {
        let key = format!("{source}\u{2192}{target}");
        let entry = pairs.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            (source, target, 0, Vec::new())
        });
        entry.2 += cnt;
        if !entry.3.contains(&edge_type) {
            entry.3.push(edge_type);
        }
    }
    let mut deps: Vec<Value> = order
        .into_iter()
        .filter_map(|k| pairs.remove(&k))
        .map(|(source, target, count, types)| {
            json!({
                "source_domain": source,
                "target_domain": target,
                "edge_count": count,
                "edge_types": types,
            })
        })
        .collect();
    deps.sort_by_key(|d| -d.get("edge_count").and_then(|v| v.as_i64()).unwrap_or(0));
    Ok(deps)
}

fn get_cross_domain_deps(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let domain = opt_str(args, "domain")?;
    ensure_domains(ctx)?;
    let conn = ctx.store.connection();
    let focus_id = if let Some(name) = &domain {
        match find_domain_by_path(conn, name)? {
            Some(d) => Some(d.id),
            None => {
                let all: Vec<String> = domain_rows(conn)?.into_iter().map(|d| d.name).collect();
                return Err(TraceError::NotFound(format!("{name} ({})", all.join(", "))));
            }
        }
    } else {
        None
    };
    Ok(json!({ "dependencies": cross_domain_deps(conn, focus_id)? }))
}

// ── traverse_graph ──────────────────────────────────────────────────────────

fn traverse_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let start_symbol_id = opt_str(args, "start_symbol_id")?;
    let start_file_path = opt_str(args, "start_file_path")?;
    if start_symbol_id.is_none() && start_file_path.is_none() {
        return Err(TraceError::InvalidInput(
            "one of start_symbol_id or start_file_path is required".into(),
        ));
    }
    let direction = opt_str(args, "direction")?.unwrap_or_else(|| "outgoing".into());
    if !matches!(direction.as_str(), "outgoing" | "incoming" | "both") {
        return Err(TraceError::InvalidInput(format!(
            "direction must be outgoing, incoming or both (got {direction})"
        )));
    }
    let max_depth = clamp_i64(opt_i64(args, "max_depth")?, 3, 1, 15);
    let max_nodes = clamp_i64(opt_i64(args, "max_nodes")?, 100, 1, 2000) as usize;
    let token_budget = clamp_i64(opt_i64(args, "token_budget")?, 4000, 200, 50000);
    let edge_filter: Option<HashSet<String>> = opt_str_list(args, "edge_types")?
        .filter(|v| !v.is_empty())
        .map(|v| v.into_iter().collect());
    let conn = ctx.store.connection();

    let root = if let Some(sid) = &start_symbol_id {
        let row: Option<(i64,)> = conn
            .query_row("SELECT id FROM symbols WHERE symbol_id = ?1", [sid], |r| {
                Ok((r.get(0)?,))
            })
            .optional()
            .map_err(TraceError::db)?;
        let Some((sym_id,)) = row else {
            return Err(TraceError::NotFound("start node not found in index".into()));
        };
        node_id_of(conn, "symbol", sym_id)?.map(|nid| (nid, "symbol".to_string()))
    } else if let Some(path) = &start_file_path {
        let Some((fid, resolved_path, _, _)) = resolve_file(&ctx.store, &ctx.project_root, path)?
        else {
            return Err(TraceError::NotFound("start node not found in index".into()));
        };
        node_id_of(conn, "file", fid)?.map(|nid| (nid, resolved_path))
    } else {
        None
    };
    let Some((root_node_id, _)) = root else {
        return Err(TraceError::NotFound("start node not found in index".into()));
    };
    let Some(root_desc) = describe_node(conn, root_node_id)? else {
        return Err(TraceError::NotFound("start node not found in index".into()));
    };

    let mut visited: HashMap<i64, TraverseNode> = HashMap::new();
    let mut queue: VecDeque<(i64, i64, Option<String>)> = VecDeque::new();
    queue.push_back((root_node_id, 0, None));
    let mut truncated_by_nodes = false;
    let mut truncated_by_depth = false;
    let mut truncated_by_budget = false;
    let mut token_sum = 0i64;

    while let Some((id, depth, edge_type)) = queue.pop_front() {
        if let Some(existing) = visited.get_mut(&id) {
            existing.in_degree += 1;
            continue;
        }
        let Some(desc) = describe_node(conn, id)? else {
            continue;
        };
        let in_degree = if id == root_node_id { 0 } else { 1 };
        let cost = ((desc.id.len() + desc.name.len() + 50) as f64 / 4.0).ceil() as i64;
        if token_sum + cost > token_budget {
            truncated_by_budget = true;
            break;
        }
        token_sum += cost;
        visited.insert(
            id,
            TraverseNode {
                id: desc.id,
                kind: desc.kind,
                name: desc.name,
                depth,
                edge_type,
                in_degree,
            },
        );
        if visited.len() >= max_nodes {
            truncated_by_nodes = true;
            break;
        }
        if depth >= max_depth {
            let neighbors = fetch_traverse_neighbors(conn, id, &direction, edge_filter.as_ref())?;
            if neighbors.iter().any(|(nid, _)| !visited.contains_key(nid)) {
                truncated_by_depth = true;
            }
            continue;
        }
        let neighbors = fetch_traverse_neighbors(conn, id, &direction, edge_filter.as_ref())?;
        for (nid, etype) in neighbors {
            if visited.contains_key(&nid) {
                if let Some(existing) = visited.get_mut(&nid) {
                    existing.in_degree += 1;
                }
            } else {
                queue.push_back((nid, depth + 1, Some(etype)));
            }
        }
    }

    let mut nodes: Vec<TraverseNode> = visited.into_values().collect();
    nodes.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.name.cmp(&b.name)));
    let nodes_json: Vec<Value> = nodes
        .iter()
        .map(|n| {
            json!({
                "id": n.id,
                "kind": n.kind,
                "name": n.name,
                "depth": n.depth,
                "edge_type": n.edge_type,
                "in_degree": n.in_degree,
            })
        })
        .collect();
    Ok(json!({
        "start": { "id": root_desc.id, "kind": root_desc.kind, "name": root_desc.name },
        "direction": direction,
        "nodes": nodes_json,
        "total_visited": nodes.len(),
        "truncated_by_depth": truncated_by_depth,
        "truncated_by_nodes": truncated_by_nodes,
        "truncated_by_budget": truncated_by_budget,
    }))
}

struct TraverseNode {
    id: String,
    kind: String,
    name: String,
    depth: i64,
    edge_type: Option<String>,
    in_degree: i64,
}

fn fetch_traverse_neighbors(
    conn: &rusqlite::Connection,
    node_id: i64,
    direction: &str,
    filter: Option<&HashSet<String>>,
) -> Result<Vec<(i64, String)>> {
    let mut out: Vec<(i64, String)> = Vec::new();
    if direction == "outgoing" || direction == "both" {
        let mut stmt = conn
            .prepare(
                "SELECT e.target_node_id, et.name FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id WHERE e.source_node_id = ?1",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([node_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (nid, etype) = row.map_err(TraceError::db)?;
            if filter.map(|f| f.contains(&etype)).unwrap_or(true) {
                out.push((nid, etype));
            }
        }
    }
    if direction == "incoming" || direction == "both" {
        let mut stmt = conn
            .prepare(
                "SELECT e.source_node_id, et.name FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id WHERE e.target_node_id = ?1",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([node_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (nid, etype) = row.map_err(TraceError::db)?;
            if filter.map(|f| f.contains(&etype)).unwrap_or(true) {
                out.push((nid, etype));
            }
        }
    }
    Ok(out)
}

// ── graph_query ─────────────────────────────────────────────────────────────

fn all_traversal_edges() -> &'static [&'static str] {
    &[
        "calls",
        "references",
        "imports",
        "esm_imports",
        "py_imports",
        "extends",
        "implements",
        "uses_trait",
        "dispatches",
        "routes_to",
        "validates_with",
        "nest_injects",
        "graphql_resolves",
        "inertia_renders",
        "renders",
        "has_one",
        "has_many",
        "belongs_to",
        "many_to_many",
        "uses_middleware",
        "listens_to",
        "polars_udf",
        "polars_dataframe_flow",
    ]
}

fn looks_like_sql(query: &str) -> bool {
    let strong = regex::Regex::new(
        r"(?i)\b(SELECT\s+(?:\*|DISTINCT|COUNT|SUM|AVG|MIN|MAX|TOP))\b|\bINSERT\s+INTO\b|\bUPDATE\s+\w+\s+SET\b|\bDELETE\s+FROM\b|\bCOUNT\s*\(\s*\*\s*\)",
    )
    .unwrap();
    if strong.is_match(query) {
        return true;
    }
    let tokens = regex::Regex::new(
        r"(?i)\b(SELECT|FROM|WHERE|GROUP\s+BY|ORDER\s+BY|JOIN|INSERT|UPDATE|DELETE)\b",
    )
    .unwrap();
    let mut distinct: HashSet<String> = HashSet::new();
    for m in tokens.find_iter(query) {
        let name = m
            .as_str()
            .to_uppercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        distinct.insert(name);
    }
    if distinct.len() < 2 {
        return false;
    }
    let graph_phrase = regex::Regex::new(
        r"(?i)\b(flow|depends?|breaks?|calls?|imports?|references?|how|path|trace)\b|→",
    )
    .unwrap();
    !graph_phrase.is_match(query)
}

fn classify_graph_query(query: &str) -> (String, Vec<String>) {
    let path_patterns = [
        r"(?i)how\s+does?\s+(.+?)\s+(?:flow|get|reach|connect|go)\s+(?:to|from|into|through)\s+(.+)",
        r"(?i)(?:trace|path|flow)\s+(?:from|between)\s+(.+?)\s+(?:to|and|through)\s+(.+)",
        r"(?i)from\s+(.+?)\s+to\s+(.+)",
    ];
    for pat in path_patterns {
        if let Some(cap) = regex::Regex::new(pat).ok().and_then(|re| {
            re.captures(query)
                .map(|c| (c[1].trim().to_string(), c[2].trim().to_string()))
        }) {
            return ("path".into(), vec![cap.0, cap.1]);
        }
    }
    let between_patterns = [
        r"(?i)(?:what\s+connects?|relationship|link)\s+(?:between\s+)?(.+?)\s+(?:and|to|with)\s+(.+)",
        r"(?i)(?:between)\s+(.+?)\s+(?:and)\s+(.+)",
    ];
    for pat in between_patterns {
        if let Some(cap) = regex::Regex::new(pat).ok().and_then(|re| {
            re.captures(query)
                .map(|c| (c[1].trim().to_string(), c[2].trim().to_string()))
        }) {
            return ("between".into(), vec![cap.0, cap.1]);
        }
    }
    let dependent_patterns = [
        r"(?i)what\s+(?:depends?\s+on|uses?|imports?|consumes?|calls?)\s+(.+)",
        r"(?i)(?:dependents?|callers?|consumers?|importers?)\s+(?:of|for)\s+(.+)",
        r"(?i)who\s+(?:uses?|calls?|depends?\s+on)\s+(.+)",
    ];
    for pat in dependent_patterns {
        if let Some(cap) = regex::Regex::new(pat)
            .ok()
            .and_then(|re| re.captures(query).map(|c| c[1].trim().to_string()))
        {
            return ("dependents".into(), vec![cap]);
        }
    }
    let dependency_patterns = [
        r"(?i)what\s+does?\s+(.+?)\s+(?:depend\s+on|use|import|call|require)",
        r"(?i)(?:dependencies|imports)\s+(?:of|for)\s+(.+)",
    ];
    for pat in dependency_patterns {
        if let Some(cap) = regex::Regex::new(pat)
            .ok()
            .and_then(|re| re.captures(query).map(|c| c[1].trim().to_string()))
        {
            return ("dependencies".into(), vec![cap]);
        }
    }
    let flow_patterns = [
        r"(?i)(?:trace|show|visuali[sz]e)\s+(?:the\s+)?(?:flow|path|chain|pipeline)\s+(?:of|through|for|in)\s+(.+)",
        r"(?i)(?:flow|lifecycle|chain)\s+(?:of|for)\s+(.+)",
    ];
    for pat in flow_patterns {
        if let Some(cap) = regex::Regex::new(pat)
            .ok()
            .and_then(|re| re.captures(query).map(|c| c[1].trim().to_string()))
        {
            return ("flow".into(), vec![cap]);
        }
    }
    let cleaned: String = query
        .chars()
        .filter(|c| !matches!(c, '?' | '!' | '.' | ',' | ';' | ':' | '\'' | '"'))
        .collect();
    let stop = [
        "how", "does", "the", "from", "what", "is", "are", "and", "to", "in", "of", "for", "a",
        "an", "this", "that", "with",
    ];
    let tokens: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|t| t.len() > 2 && !stop.contains(&t.to_lowercase().as_str()))
        .collect();
    if tokens.len() >= 2 {
        return (
            "path".into(),
            vec![tokens[0].to_string(), tokens[tokens.len() - 1].to_string()],
        );
    }
    if let Some(first) = tokens.first() {
        return ("flow".into(), vec![first.to_string()]);
    }
    ("flow".into(), Vec::new())
}

#[allow(dead_code)]
struct AnchorResolution {
    symbol: Option<SymbolRow>,
    score: f64,
    name_collisions: i64,
    is_weak: bool,
    anchor: String,
}

fn resolve_anchor(ctx: &ToolContext, anchor: &str) -> Result<AnchorResolution> {
    let conn = ctx.store.connection();
    if let Some(sym) = symbol_by_symbol_id(conn, anchor)? {
        return Ok(AnchorResolution {
            name_collisions: count_symbols_by_name(conn, &sym.name)?,
            symbol: Some(sym),
            score: 1.0,
            is_weak: false,
            anchor: anchor.into(),
        });
    }
    if let Some(sym) = symbol_by_fqn_first(conn, anchor)? {
        return Ok(AnchorResolution {
            name_collisions: count_symbols_by_name(conn, &sym.name)?,
            symbol: Some(sym),
            score: 0.9,
            is_weak: false,
            anchor: anchor.into(),
        });
    }
    if let Some(sym) = symbol_by_name_opt(conn, anchor)? {
        let collisions = count_symbols_by_name(conn, &sym.name)?;
        let weak = collisions >= 10;
        return Ok(AnchorResolution {
            symbol: Some(sym),
            score: if weak { 0.3 } else { 0.7 },
            name_collisions: collisions,
            is_weak: weak,
            anchor: anchor.into(),
        });
    }
    let hits = search_symbol_rows(ctx, anchor, 5)?;
    if let Some(sym) = hits.into_iter().next() {
        let collisions = count_symbols_by_name(conn, &sym.name)?;
        let anchor_lower = anchor.to_lowercase();
        let exactish = anchor_lower == sym.name.to_lowercase()
            || sym
                .fqn
                .as_deref()
                .is_some_and(|f| f.to_lowercase() == anchor_lower)
            || sym.symbol_id.to_lowercase() == anchor_lower;
        let weak = !exactish && collisions >= 10;
        return Ok(AnchorResolution {
            symbol: Some(sym),
            score: if weak { 0.1 } else { 0.4 },
            name_collisions: collisions,
            is_weak: weak,
            anchor: anchor.into(),
        });
    }
    Ok(AnchorResolution {
        symbol: None,
        score: 0.0,
        name_collisions: 0,
        is_weak: true,
        anchor: anchor.into(),
    })
}

fn graph_query(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let query = req_str(args, "query")?.to_string();
    let depth = clamp_i64(opt_i64(args, "depth")?, 3, 1, 6);
    let max_nodes = clamp_i64(opt_i64(args, "max_nodes")?, 100, 1, 200);
    if looks_like_sql(&query) {
        return Err(TraceError::InvalidInput(
            "This query looks like SQL. graph_query is a natural-language graph traversal — see examples. For raw SQL over the index, this is not the right tool."
                .into(),
        ));
    }
    let (intent, anchor_strings) = classify_graph_query(&query);
    if anchor_strings.is_empty() {
        return Err(TraceError::InvalidInput(
            "Could not extract any symbol references from query. Try: \"how does AuthService flow to Database?\" or \"what depends on UserModel?\""
                .into(),
        ));
    }
    let resolutions: Vec<AnchorResolution> = anchor_strings
        .iter()
        .map(|a| resolve_anchor(ctx, a))
        .collect::<Result<Vec<_>>>()?;
    let strong: Vec<&AnchorResolution> = resolutions
        .iter()
        .filter(|r| r.symbol.is_some() && !r.is_weak)
        .collect();
    let weak: Vec<&AnchorResolution> = resolutions
        .iter()
        .filter(|r| r.symbol.is_some() && r.is_weak)
        .collect();
    let unresolved: Vec<&AnchorResolution> =
        resolutions.iter().filter(|r| r.symbol.is_none()).collect();
    if strong.is_empty() {
        if !weak.is_empty() {
            return Err(TraceError::InvalidInput(
                "Could not extract any symbol references from query. All candidate anchors matched too many unrelated symbols (god-name collisions). Try a more specific name, FQN, or symbol_id."
                    .into(),
            ));
        }
        let candidates: Vec<String> = search_symbol_rows(ctx, &anchor_strings[0], 3)?
            .into_iter()
            .map(|s| s.name)
            .collect();
        let msg = if candidates.is_empty() {
            anchor_strings.join(", ")
        } else {
            format!("{} ({})", anchor_strings.join(", "), candidates.join(", "))
        };
        return Err(TraceError::NotFound(msg));
    }
    let mut warnings: Vec<String> = Vec::new();
    if !unresolved.is_empty() {
        warnings.push(format!(
            "Could not resolve: {}. Proceeding with resolved symbols only.",
            unresolved
                .iter()
                .map(|r| r.anchor.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !weak.is_empty() {
        warnings.push(format!(
            "Dropped {} weakly-grounded anchor(s) (god-name collision): {}. Proceeding with stronger anchors only.",
            weak.len(),
            weak.iter()
                .map(|r| format!("\"{}\"", r.anchor))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let conn = ctx.store.connection();
    let anchor_symbols: Vec<SymbolRow> = strong.iter().filter_map(|r| r.symbol.clone()).collect();
    let mut anchor_nodes: Vec<i64> = Vec::new();
    let mut symbol_ids: HashSet<i64> = HashSet::new();
    for sym in &anchor_symbols {
        if let Some(nid) = node_id_of(conn, "symbol", sym.id)? {
            anchor_nodes.push(nid);
            symbol_ids.insert(sym.id);
        }
    }
    if anchor_nodes.is_empty() {
        return Err(TraceError::NotFound(
            "graph nodes for resolved symbols".into(),
        ));
    }

    let mut visited: HashSet<i64> = anchor_nodes.iter().copied().collect();
    let mut collected_edges: Vec<(i64, i64, String)> = Vec::new();
    let mut collected_keys: HashSet<String> = HashSet::new();
    let mut path_node_ids: Option<Vec<i64>> = None;
    let mut path_edge_types: Option<Vec<String>> = None;

    let record_edges = |from: &[i64],
                        direction: &str,
                        visited: &mut HashSet<i64>,
                        edges: &mut Vec<(i64, i64, String)>,
                        keys: &mut HashSet<String>,
                        symbol_ids: &mut HashSet<i64>|
     -> Result<()> {
        let mut frontier: Vec<i64> = from.to_vec();
        for id in &frontier {
            visited.insert(*id);
        }
        for _ in 0..depth {
            if frontier.is_empty() || symbol_ids.len() >= max_nodes as usize {
                break;
            }
            let mut next: Vec<i64> = Vec::new();
            for pivot in &frontier {
                let mut candidates: Vec<EdgeLite> = Vec::new();
                if direction != "incoming" {
                    candidates.extend(outgoing_edges(conn, *pivot)?);
                }
                if direction != "outgoing" {
                    candidates.extend(incoming_edges(conn, *pivot)?);
                }
                for edge in candidates {
                    if !all_traversal_edges().contains(&edge.edge_type.as_str()) {
                        continue;
                    }
                    let neighbor = if direction != "incoming" && edge.source_node_id == *pivot {
                        Some(edge.target_node_id)
                    } else if direction != "outgoing" && edge.target_node_id == *pivot {
                        Some(edge.source_node_id)
                    } else {
                        None
                    };
                    let Some(neighbor) = neighbor else { continue };
                    let key = format!(
                        "{}:{}:{}",
                        edge.source_node_id, edge.target_node_id, edge.edge_type
                    );
                    if keys.insert(key) {
                        edges.push((edge.source_node_id, edge.target_node_id, edge.edge_type));
                    }
                    if visited.insert(neighbor) {
                        next.push(neighbor);
                    }
                }
            }
            for nid in &next {
                if let Some((t, ref_id)) = conn
                    .query_row(
                        "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                        [*nid],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                    )
                    .optional()
                    .map_err(TraceError::db)?
                {
                    if t == "symbol" {
                        symbol_ids.insert(ref_id);
                    }
                }
            }
            if symbol_ids.len() >= max_nodes as usize {
                break;
            }
            frontier = next;
        }
        Ok(())
    };

    match intent.as_str() {
        "path" | "between" => {
            if anchor_nodes.len() >= 2 {
                if let Some((path, edge_types)) =
                    find_shortest_path(conn, anchor_nodes[0], anchor_nodes[1], depth + 2)?
                {
                    for nid in &path {
                        visited.insert(*nid);
                    }
                    record_edges(
                        &path,
                        "both",
                        &mut visited,
                        &mut collected_edges,
                        &mut collected_keys,
                        &mut symbol_ids,
                    )?;
                    path_node_ids = Some(path);
                    path_edge_types = Some(edge_types);
                } else {
                    warnings.push(
                        "No direct path found between the two symbols. Showing neighborhoods instead."
                            .into(),
                    );
                    record_edges(
                        &[anchor_nodes[0]],
                        "both",
                        &mut visited,
                        &mut collected_edges,
                        &mut collected_keys,
                        &mut symbol_ids,
                    )?;
                    record_edges(
                        &[anchor_nodes[1]],
                        "both",
                        &mut visited,
                        &mut collected_edges,
                        &mut collected_keys,
                        &mut symbol_ids,
                    )?;
                }
            } else {
                record_edges(
                    &anchor_nodes,
                    "both",
                    &mut visited,
                    &mut collected_edges,
                    &mut collected_keys,
                    &mut symbol_ids,
                )?;
            }
        }
        "dependents" => {
            record_edges(
                &anchor_nodes,
                "incoming",
                &mut visited,
                &mut collected_edges,
                &mut collected_keys,
                &mut symbol_ids,
            )?;
        }
        "dependencies" => {
            record_edges(
                &anchor_nodes,
                "outgoing",
                &mut visited,
                &mut collected_edges,
                &mut collected_keys,
                &mut symbol_ids,
            )?;
        }
        _ => {
            record_edges(
                &anchor_nodes,
                "both",
                &mut visited,
                &mut collected_edges,
                &mut collected_keys,
                &mut symbol_ids,
            )?;
        }
    }

    // Collect all node refs for visited nodes to resolve symbols.
    let mut symbol_by_node: HashMap<i64, SymbolRow> = HashMap::new();
    for nid in visited.iter().chain(anchor_nodes.iter()) {
        if let Some((t, ref_id)) = conn
            .query_row(
                "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                [*nid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(TraceError::db)?
        {
            if t == "symbol" {
                if let Some(sym) = symbol_by_id(conn, ref_id)? {
                    if symbol_ids.len() < max_nodes as usize
                        || anchor_symbols.iter().any(|a| a.id == sym.id)
                    {
                        symbol_by_node.insert(*nid, sym);
                    }
                }
            }
        }
    }
    // Ensure anchors included.
    for nid in &anchor_nodes {
        if !symbol_by_node.contains_key(nid) {
            if let Some((_, ref_id)) = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [*nid],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?
            {
                if let Some(sym) = symbol_by_id(conn, ref_id)? {
                    symbol_by_node.insert(*nid, sym);
                }
            }
        }
    }

    let mut file_cache: HashMap<i64, String> = HashMap::new();
    let mut output_nodes: Vec<Value> = Vec::new();
    let mut seen_symbol_ids: HashSet<String> = HashSet::new();
    let mut ordered_node_ids: Vec<i64> = symbol_by_node.keys().copied().collect();
    ordered_node_ids.sort_unstable();
    for nid in ordered_node_ids {
        let sym = symbol_by_node.get(&nid).unwrap();
        if !seen_symbol_ids.insert(sym.symbol_id.clone()) {
            continue;
        }
        let file = if let Some(f) = file_cache.get(&sym.file_id) {
            f.clone()
        } else {
            let f = file_path_by_id(conn, sym.file_id)?.unwrap_or_default();
            file_cache.insert(sym.file_id, f.clone());
            f
        };
        output_nodes.push(json!({
            "symbol_id": sym.symbol_id,
            "name": sym.name,
            "kind": sym.kind,
            "file": file,
            "line": sym.line_start,
            "fqn": sym.fqn,
        }));
    }
    let mut output_edges: Vec<Value> = Vec::new();
    for (src_nid, tgt_nid, edge_type) in &collected_edges {
        if let (Some(src), Some(tgt)) = (symbol_by_node.get(src_nid), symbol_by_node.get(tgt_nid)) {
            output_edges.push(json!({
                "source": src.symbol_id,
                "target": tgt.symbol_id,
                "edge_type": edge_type,
            }));
        }
    }
    let mut output_paths: Option<Vec<Value>> = None;
    if let (Some(path), Some(edge_types)) = (path_node_ids, path_edge_types) {
        let mut steps = Vec::new();
        for (i, nid) in path.iter().enumerate() {
            let sym = symbol_by_node.get(nid);
            let file = match sym {
                Some(s) => file_cache
                    .get(&s.file_id)
                    .cloned()
                    .or(file_path_by_id(conn, s.file_id)?)
                    .unwrap_or_default(),
                None => String::new(),
            };
            steps.push(json!({
                "symbol_id": sym.map(|s| s.symbol_id.clone()).unwrap_or_else(|| format!("node:{nid}")),
                "name": sym.map(|s| s.name.clone()).unwrap_or_else(|| "?".into()),
                "kind": sym.map(|s| s.kind.clone()).unwrap_or_else(|| "unknown".into()),
                "file": file,
                "line": sym.and_then(|s| s.line_start),
                "edge_to_next": edge_types.get(i).cloned(),
            }));
        }
        output_paths = Some(vec![Value::Array(steps)]);
    }
    let mut mermaid = generate_graph_mermaid(&output_nodes, &output_edges, output_paths.as_deref());
    if output_nodes.len() >= max_nodes as usize {
        warnings.push(format!(
            "Result capped at {max_nodes} nodes. Use depth or max_nodes to adjust."
        ));
    }
    // Payload cap approximation: drop trailing non-anchor nodes if huge.
    let mut truncated = false;
    let anchor_sids: HashSet<String> = anchor_symbols.iter().map(|s| s.symbol_id.clone()).collect();
    let payload_size = serde_json::to_string(&json!({
        "nodes": output_nodes, "edges": output_edges, "paths": output_paths
    }))
    .map(|s| s.len())
    .unwrap_or(0);
    if payload_size > 100 * 1024 {
        truncated = true;
        let mut sorted = output_nodes.clone();
        sorted.sort_by_key(|n| {
            if anchor_sids.contains(n.get("symbol_id").and_then(|v| v.as_str()).unwrap_or("")) {
                0
            } else {
                1
            }
        });
        let mut lo = 0usize;
        let mut hi = sorted.len();
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let candidate: Vec<Value> = sorted[..mid].to_vec();
            let keep: HashSet<String> = candidate
                .iter()
                .filter_map(|n| {
                    n.get("symbol_id")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .collect();
            let edges: Vec<&Value> = output_edges
                .iter()
                .filter(|e| {
                    keep.contains(e.get("source").and_then(|v| v.as_str()).unwrap_or(""))
                        && keep.contains(e.get("target").and_then(|v| v.as_str()).unwrap_or(""))
                })
                .collect();
            let size = serde_json::to_string(&json!({"nodes": candidate, "edges": edges}))
                .map(|s| s.len())
                .unwrap_or(0);
            if size <= 100 * 1024 {
                lo = mid;
            } else {
                hi = mid.saturating_sub(1);
            }
        }
        let final_nodes = sorted[..lo].to_vec();
        let keep: HashSet<String> = final_nodes
            .iter()
            .filter_map(|n| {
                n.get("symbol_id")
                    .and_then(|v| v.as_str())
                    .map(String::from)
            })
            .collect();
        let final_edges: Vec<Value> = output_edges
            .into_iter()
            .filter(|e| {
                keep.contains(e.get("source").and_then(|v| v.as_str()).unwrap_or(""))
                    && keep.contains(e.get("target").and_then(|v| v.as_str()).unwrap_or(""))
            })
            .collect();
        warnings.push(format!(
            "Result payload exceeded {} bytes — truncated from {} to {} nodes.",
            100 * 1024,
            output_nodes.len(),
            final_nodes.len()
        ));
        output_nodes = final_nodes;
        output_edges = final_edges;
        output_paths = None;
        mermaid = generate_graph_mermaid(&output_nodes, &output_edges, None);
    }
    let mut out = Map::new();
    out.insert("query".into(), json!(query));
    out.insert("intent".into(), json!(intent));
    out.insert(
        "anchors".into(),
        json!(anchor_symbols
            .iter()
            .map(|s| s.symbol_id.clone())
            .collect::<Vec<_>>()),
    );
    out.insert("nodes".into(), Value::Array(output_nodes));
    out.insert("edges".into(), Value::Array(output_edges));
    if let Some(p) = output_paths {
        out.insert("paths".into(), Value::Array(p));
    }
    out.insert("mermaid".into(), json!(mermaid));
    if truncated {
        out.insert("truncated".into(), json!(true));
    }
    if !warnings.is_empty() {
        out.insert("_meta".into(), json!({ "warnings": warnings }));
    }
    Ok(Value::Object(out))
}

fn find_shortest_path(
    conn: &rusqlite::Connection,
    start: i64,
    end: i64,
    max_depth: i64,
) -> Result<Option<(Vec<i64>, Vec<String>)>> {
    if start == end {
        return Ok(Some((vec![start], Vec::new())));
    }
    let mut visited: HashSet<i64> = HashSet::new();
    visited.insert(start);
    let mut parent: HashMap<i64, (i64, String)> = HashMap::new();
    let mut frontier: Vec<i64> = vec![start];
    for _ in 0..max_depth {
        if frontier.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for pivot in &frontier {
            let mut edges = outgoing_edges(conn, *pivot)?;
            edges.extend(incoming_edges(conn, *pivot)?);
            for edge in edges {
                if !all_traversal_edges().contains(&edge.edge_type.as_str()) {
                    continue;
                }
                let mut neighbors: Vec<(i64, i64)> = Vec::new();
                if edge.source_node_id == *pivot {
                    neighbors.push((edge.target_node_id, edge.source_node_id));
                }
                if edge.target_node_id == *pivot {
                    neighbors.push((edge.source_node_id, edge.target_node_id));
                }
                for (node_id, from) in neighbors {
                    if !visited.insert(node_id) {
                        continue;
                    }
                    parent.insert(node_id, (from, edge.edge_type.clone()));
                    next.push(node_id);
                    if node_id == end {
                        let mut path = vec![end];
                        let mut types = Vec::new();
                        let mut cur = end;
                        while cur != start {
                            let (p, t) = parent.get(&cur).unwrap();
                            path.insert(0, *p);
                            types.insert(0, t.clone());
                            cur = *p;
                        }
                        return Ok(Some((path, types)));
                    }
                }
            }
        }
        frontier = next;
    }
    Ok(None)
}

fn sanitize_mermaid(s: &str) -> String {
    s.chars()
        .map(|c| if "[](){}|<>\"".contains(c) { '_' } else { c })
        .collect()
}

fn generate_graph_mermaid(nodes: &[Value], edges: &[Value], paths: Option<&[Value]>) -> String {
    let mut lines = vec!["graph LR".to_string()];
    let mut id_map: HashMap<String, String> = HashMap::new();
    for (counter, node) in nodes.iter().enumerate() {
        let id = format!("n{counter}");
        if let Some(sid) = node.get("symbol_id").and_then(|v| v.as_str()) {
            id_map.insert(sid.to_string(), id.clone());
        }
        let label = sanitize_mermaid(&format!(
            "{}:{}",
            node.get("kind").and_then(|v| v.as_str()).unwrap_or(""),
            node.get("name").and_then(|v| v.as_str()).unwrap_or("")
        ));
        lines.push(format!("  {id}[\"{label}\"]"));
    }
    if let Some(paths) = paths {
        let mut path_symbols: HashSet<String> = HashSet::new();
        for path in paths {
            if let Some(steps) = path.as_array() {
                for step in steps {
                    if let Some(sid) = step.get("symbol_id").and_then(|v| v.as_str()) {
                        path_symbols.insert(sid.to_string());
                    }
                }
            }
        }
        let mut path_ids: Vec<String> = path_symbols
            .iter()
            .filter_map(|s| id_map.get(s).cloned())
            .collect();
        path_ids.sort();
        if !path_ids.is_empty() {
            lines.push(format!(
                "  style {} fill:#f9f,stroke:#333,stroke-width:2px",
                path_ids.join(",")
            ));
        }
    }
    for edge in edges {
        let src = edge
            .get("source")
            .and_then(|v| v.as_str())
            .and_then(|s| id_map.get(s));
        let tgt = edge
            .get("target")
            .and_then(|v| v.as_str())
            .and_then(|s| id_map.get(s));
        if let (Some(src), Some(tgt)) = (src, tgt) {
            let label =
                sanitize_mermaid(edge.get("edge_type").and_then(|v| v.as_str()).unwrap_or(""));
            lines.push(format!("  {src} -->|{label}| {tgt}"));
        }
    }
    lines.join("\n")
}

// ── search_text ─────────────────────────────────────────────────────────────

struct SearchTextOptions {
    is_regex: bool,
    file_pattern: Option<String>,
    language: Option<String>,
    max_results: usize,
    context_lines: usize,
    case_sensitive: bool,
    timeout_ms: i64,
}

fn search_text(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let query = req_str(args, "query")?.to_string();
    if query.is_empty() {
        return Err(TraceError::InvalidInput("query is required".into()));
    }
    if query.chars().count() > 1000 {
        return Err(TraceError::InvalidInput(
            "query too long (max 1000 chars)".into(),
        ));
    }
    let opts = SearchTextOptions {
        is_regex: opt_bool(args, "is_regex")?.unwrap_or(false),
        file_pattern: opt_str(args, "file_pattern")?,
        language: opt_str(args, "language")?,
        max_results: clamp_i64(opt_i64(args, "max_results")?, 50, 1, 200) as usize,
        context_lines: clamp_i64(opt_i64(args, "context_lines")?, 0, 0, 10) as usize,
        case_sensitive: opt_bool(args, "case_sensitive")?.unwrap_or(false),
        timeout_ms: clamp_i64(opt_i64(args, "timeout_ms")?, 2000, 0, 30_000),
    };
    let grouping = opt_str(args, "grouping")?.unwrap_or_else(|| "by_file".into());
    if grouping != "by_file" && grouping != "flat" {
        return Err(TraceError::InvalidInput(
            "grouping must be \"flat\" or \"by_file\"".into(),
        ));
    }

    let pattern = if opts.is_regex {
        query.clone()
    } else {
        regex::escape(&query)
    };
    let pattern = if opts.case_sensitive {
        pattern
    } else {
        format!("(?i){pattern}")
    };
    let regex = regex::RegexBuilder::new(&pattern)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|e| TraceError::InvalidInput(format!("Invalid regex: {e}")))?;

    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare("SELECT path, language FROM files WHERE status != 'error' ORDER BY path")
        .map_err(TraceError::db)?;
    let mut files: Vec<(String, Option<String>)> = collect_rows(
        stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(TraceError::db)?,
    )?;
    if let Some(lang) = &opts.language {
        files.retain(|(_, language)| language.as_deref() == Some(lang.as_str()));
    }
    if let Some(glob) = &opts.file_pattern {
        if let Some(re) = glob_to_regex(glob) {
            files.retain(|(path, _)| re.is_match(path));
        }
    }
    files.retain(|(path, language)| language.as_deref() != Some("env") && !is_env_file(path));

    let files_searched = files.len();
    let start = Instant::now();
    let budget_active = opts.timeout_ms > 0;
    let mut matches: Vec<Value> = Vec::new();
    let mut total_matches: i64 = 0;
    let mut files_matched = 0i64;
    let mut truncated = false;
    let mut timed_out = false;

    for (file_path, language) in &files {
        if matches.len() >= opts.max_results {
            truncated = true;
            break;
        }
        if budget_active && start.elapsed().as_millis() as i64 > opts.timeout_ms {
            timed_out = true;
            break;
        }
        let abs = ctx.project_root.join(file_path);
        let Ok(meta) = fs::metadata(&abs) else {
            continue;
        };
        if meta.len() > 1_048_576 {
            continue;
        }
        let Ok(content) = fs::read_to_string(&abs) else {
            continue;
        };
        let lines: Vec<&str> = content.split('\n').collect();
        let mut file_has_match = false;
        for (idx, line) in lines.iter().enumerate() {
            if matches.len() >= opts.max_results {
                truncated = true;
                break;
            }
            if budget_active
                && idx % 64 == 0
                && start.elapsed().as_millis() as i64 > opts.timeout_ms
            {
                timed_out = true;
                break;
            }
            let Some(m) = regex.find(line) else {
                continue;
            };
            total_matches += 1;
            file_has_match = true;
            let ctx_start = idx.saturating_sub(opts.context_lines);
            let ctx_end = (idx + opts.context_lines).min(lines.len().saturating_sub(1));
            let mut context: Vec<String> = Vec::new();
            for (ci, ctx_line) in lines
                .iter()
                .enumerate()
                .skip(ctx_start)
                .take(ctx_end - ctx_start + 1)
            {
                let prefix = if ci == idx { ">" } else { " " };
                context.push(format!("{prefix} {}: {ctx_line}", ci + 1));
            }
            let column = line[..m.start()].chars().count() as i64 + 1;
            matches.push(json!({
                "file": file_path,
                "language": language,
                "line": idx as i64 + 1,
                "column": column,
                "match": m.as_str(),
                "context": context,
            }));
        }
        if file_has_match {
            files_matched += 1;
        }
        if timed_out {
            break;
        }
    }

    let base = json!({
        "matches": matches,
        "total_matches": total_matches,
        "files_searched": files_searched,
        "files_matched": files_matched,
        "truncated": truncated,
        "timed_out": timed_out,
    });
    let mut payload = if grouping == "by_file" {
        let mut order: Vec<String> = Vec::new();
        let mut buckets: HashMap<String, (Option<String>, Vec<Value>)> = HashMap::new();
        for m in matches {
            let file = m
                .get("file")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let language = m.get("language").cloned().unwrap_or(Value::Null);
            let entry = buckets.entry(file.clone()).or_insert_with(|| {
                order.push(file);
                (language.as_str().map(String::from), Vec::new())
            });
            entry.1.push(json!({
                "line": m.get("line"),
                "column": m.get("column"),
                "match": m.get("match"),
                "context": m.get("context"),
            }));
        }
        let files_json: Vec<Value> = order
            .into_iter()
            .filter_map(|file| {
                buckets.remove(&file).map(|(lang, mut hits)| {
                    hits.sort_by(|a, b| {
                        let al = a.get("line").and_then(|v| v.as_i64()).unwrap_or(0);
                        let bl = b.get("line").and_then(|v| v.as_i64()).unwrap_or(0);
                        let ac = a.get("column").and_then(|v| v.as_i64()).unwrap_or(0);
                        let bc = b.get("column").and_then(|v| v.as_i64()).unwrap_or(0);
                        al.cmp(&bl).then(ac.cmp(&bc))
                    });
                    json!({ "file": file, "language": lang, "hits": hits })
                })
            })
            .collect();
        json!({
            "files": files_json,
            "total_matches": total_matches,
            "files_searched": files_searched,
            "files_matched": files_matched,
            "truncated": truncated,
            "timed_out": timed_out,
        })
    } else {
        base
    };
    if total_matches == 0 {
        let (files_count, syms_count) = graph_stats(conn)?;
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "evidence".into(),
                negative_evidence(files_count, syms_count, "search_text", "not_found", None),
            );
        }
    }
    Ok(payload)
}

fn is_env_file(path: &str) -> bool {
    let base = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    base == ".env" || base.ends_with(".env") || base.starts_with(".env.")
}

fn glob_to_regex(glob: &str) -> Option<regex::Regex> {
    let mut pattern = String::from("^");
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    pattern.push_str(".*");
                    i += 2;
                    if i < chars.len() && chars[i] == '/' {
                        i += 1;
                    }
                } else {
                    pattern.push_str("[^/]*");
                    i += 1;
                }
            }
            '?' => {
                pattern.push_str("[^/]");
                i += 1;
            }
            '{' => {
                let mut j = i + 1;
                let mut options = Vec::new();
                let mut current = String::new();
                while j < chars.len() && chars[j] != '}' {
                    if chars[j] == ',' {
                        options.push(current.clone());
                        current.clear();
                    } else {
                        current.push(chars[j]);
                    }
                    j += 1;
                }
                options.push(current);
                if j >= chars.len() {
                    return None;
                }
                let alt: Vec<String> = options.iter().map(|o| regex::escape(o)).collect();
                pattern.push_str(&format!("(?:{})", alt.join("|")));
                i = j + 1;
            }
            c => {
                pattern.push_str(&regex::escape(&c.to_string()));
                i += 1;
            }
        }
    }
    pattern.push('$');
    regex::Regex::new(&pattern).ok()
}

// ── graph snapshots ─────────────────────────────────────────────────────────

fn ensure_named_snapshots(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS named_graph_snapshots (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            name        TEXT NOT NULL UNIQUE,
            captured_at TEXT NOT NULL,
            summary     TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_named_graph_snapshots_name
            ON named_graph_snapshots(name);",
    )
    .map_err(TraceError::db)
}

fn utc_iso_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs() as i64;
    let millis = now.subsec_millis();
    let days = secs.div_euclid(86_400);
    let sec_of_day = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = sec_of_day / 3600;
    let minute = (sec_of_day % 3600) / 60;
    let second = sec_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn capture_snapshot_summary(conn: &rusqlite::Connection) -> Result<Value> {
    let files: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .map_err(TraceError::db)?;
    let symbols: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .map_err(TraceError::db)?;
    let mut symbols_by_kind = Map::new();
    {
        let mut stmt = conn
            .prepare("SELECT kind, COUNT(*) FROM symbols GROUP BY kind ORDER BY kind")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (k, v) = row.map_err(TraceError::db)?;
            symbols_by_kind.insert(k, json!(v));
        }
    }
    let mut edges_by_type = Map::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT et.name, COUNT(*) FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
                 GROUP BY et.name ORDER BY et.name",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (k, v) = row.map_err(TraceError::db)?;
            edges_by_type.insert(k, json!(v));
        }
    }
    let top_files: Vec<Value> = {
        let mut stmt = conn
            .prepare(
                "SELECT COALESCE(f.path, sf.path) AS p, COUNT(*) AS in_degree \
                 FROM edges e \
                 JOIN nodes n ON n.id = e.target_node_id \
                 LEFT JOIN files f ON n.node_type = 'file' AND n.ref_id = f.id \
                 LEFT JOIN symbols s ON n.node_type = 'symbol' AND n.ref_id = s.id \
                 LEFT JOIN files sf ON s.file_id = sf.id \
                 WHERE COALESCE(f.path, sf.path) IS NOT NULL \
                 GROUP BY COALESCE(f.path, sf.path) \
                 ORDER BY in_degree DESC LIMIT 20",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?;
        collect_rows(rows)?
            .into_iter()
            .map(|(file, in_degree)| json!({ "file": file, "in_degree": in_degree }))
            .collect()
    };
    let communities: Vec<Value> = conn
        .prepare("SELECT id, label, file_count FROM communities ORDER BY file_count DESC LIMIT 30")
        .and_then(|mut stmt| {
            let rows = stmt.query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?,
                    "label": r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    "file_count": r.get::<_, i64>(2)?,
                }))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
        .unwrap_or_default();
    let exported_symbols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM symbols \
             WHERE json_extract(metadata, '$.exported') = 1 AND kind != 'method'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(json!({
        "files": files,
        "symbols": symbols,
        "symbols_by_kind": Value::Object(symbols_by_kind),
        "edges_by_type": Value::Object(edges_by_type),
        "top_files": top_files,
        "communities": communities,
        "exported_symbols": exported_symbols,
    }))
}

fn snapshot_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let name = req_str(args, "name")?.to_string();
    let conn = ctx.store.connection();
    ensure_named_snapshots(conn)?;
    let summary = capture_snapshot_summary(conn)?;
    let captured_at = utc_iso_now();
    conn.execute(
        "INSERT OR REPLACE INTO named_graph_snapshots (name, captured_at, summary) VALUES (?1, ?2, ?3)",
        params![name, captured_at, summary.to_string()],
    )
    .map_err(TraceError::db)?;
    let id: i64 = conn
        .query_row(
            "SELECT id FROM named_graph_snapshots WHERE name = ?1",
            [name.as_str()],
            |r| r.get(0),
        )
        .map_err(TraceError::db)?;
    Ok(json!({
        "id": id,
        "name": name,
        "captured_at": captured_at,
        "summary": summary,
    }))
}

fn list_graph_snapshots(ctx: &ToolContext) -> Result<Value> {
    let conn = ctx.store.connection();
    ensure_named_snapshots(conn)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, name, captured_at, summary FROM named_graph_snapshots \
             ORDER BY captured_at DESC",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<(i64, String, String, String)> = collect_rows(
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(TraceError::db)?,
    )?;
    let mut snapshots = Vec::new();
    for (id, name, captured_at, summary) in rows {
        let parsed: Value = serde_json::from_str(&summary)
            .map_err(|e| TraceError::Parse(format!("malformed snapshot summary: {e}")))?;
        snapshots.push(json!({
            "id": id,
            "name": name,
            "captured_at": captured_at,
            "summary": parsed,
        }));
    }
    Ok(json!({ "snapshots": snapshots, "total": snapshots.len() }))
}

fn load_snapshot(
    conn: &rusqlite::Connection,
    name: &str,
) -> Result<Option<(i64, String, String, Value)>> {
    ensure_named_snapshots(conn)?;
    let row: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT id, name, captured_at, summary FROM named_graph_snapshots WHERE name = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    match row {
        Some((id, name, captured_at, summary)) => {
            let parsed: Value = serde_json::from_str(&summary)
                .map_err(|e| TraceError::Parse(format!("malformed snapshot summary: {e}")))?;
            Ok(Some((id, name, captured_at, parsed)))
        }
        None => Ok(None),
    }
}

fn diff_graph_snapshots(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let base_name = req_str(args, "base")?.to_string();
    let head_name = req_str(args, "head")?.to_string();
    let conn = ctx.store.connection();
    let Some((_, base_name, base_captured, base)) = load_snapshot(conn, &base_name)? else {
        return Err(TraceError::NotFound(
            "one or both snapshots not found".into(),
        ));
    };
    let Some((_, head_name, head_captured, head)) = load_snapshot(conn, &head_name)? else {
        return Err(TraceError::NotFound(
            "one or both snapshots not found".into(),
        ));
    };
    let base_files = base.get("files").and_then(|v| v.as_i64()).unwrap_or(0);
    let head_files = head.get("files").and_then(|v| v.as_i64()).unwrap_or(0);
    let base_symbols = base.get("symbols").and_then(|v| v.as_i64()).unwrap_or(0);
    let head_symbols = head.get("symbols").and_then(|v| v.as_i64()).unwrap_or(0);
    let files_net = head_files - base_files;
    let symbols_net = head_symbols - base_symbols;

    let mut kinds = Map::new();
    let mut all_kinds: Vec<String> = Vec::new();
    for obj in [base.get("symbols_by_kind"), head.get("symbols_by_kind")]
        .into_iter()
        .flatten()
    {
        if let Some(m) = obj.as_object() {
            for k in m.keys() {
                if !all_kinds.contains(k) {
                    all_kinds.push(k.clone());
                }
            }
        }
    }
    all_kinds.sort();
    for k in all_kinds {
        let b = base
            .get("symbols_by_kind")
            .and_then(|m| m.get(&k))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let h = head
            .get("symbols_by_kind")
            .and_then(|m| m.get(&k))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        kinds.insert(k, json!({ "base": b, "head": h, "delta": h - b }));
    }
    let mut edges_by_type = Map::new();
    let mut all_types: Vec<String> = Vec::new();
    for obj in [base.get("edges_by_type"), head.get("edges_by_type")]
        .into_iter()
        .flatten()
    {
        if let Some(m) = obj.as_object() {
            for k in m.keys() {
                if !all_types.contains(k) {
                    all_types.push(k.clone());
                }
            }
        }
    }
    all_types.sort();
    for t in all_types {
        let b = base
            .get("edges_by_type")
            .and_then(|m| m.get(&t))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let h = head
            .get("edges_by_type")
            .and_then(|m| m.get(&t))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        edges_by_type.insert(t, json!({ "base": b, "head": h, "delta": h - b }));
    }
    let community_labels = |v: &Value| -> Vec<String> {
        v.get("communities")
            .and_then(|c| c.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|c| c.get("label").and_then(|l| l.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let base_communities = community_labels(&base);
    let head_communities = community_labels(&head);
    let added_communities: Vec<String> = head_communities
        .iter()
        .filter(|l| !base_communities.contains(l))
        .cloned()
        .collect();
    let removed_communities: Vec<String> = base_communities
        .iter()
        .filter(|l| !head_communities.contains(l))
        .cloned()
        .collect();

    let top_map = |v: &Value| -> HashMap<String, i64> {
        let mut map = HashMap::new();
        if let Some(arr) = v.get("top_files").and_then(|t| t.as_array()) {
            for item in arr {
                if let Some(file) = item.get("file").and_then(|f| f.as_str()) {
                    map.insert(
                        file.to_string(),
                        item.get("in_degree").and_then(|d| d.as_i64()).unwrap_or(0),
                    );
                }
            }
        }
        map
    };
    let base_top = top_map(&base);
    let head_top = top_map(&head);
    let mut all_files: Vec<String> = base_top.keys().chain(head_top.keys()).cloned().collect();
    all_files.sort();
    all_files.dedup();
    let mut rose = Vec::new();
    let mut fell = Vec::new();
    for f in all_files {
        let b = base_top.get(&f).copied().unwrap_or(0);
        let h = head_top.get(&f).copied().unwrap_or(0);
        if h > b {
            rose.push((f, b, h));
        } else if h < b {
            fell.push((f, b, h));
        }
    }
    rose.sort_by_key(|a| std::cmp::Reverse(a.2 - a.1));
    fell.sort_by_key(|a| a.2 - a.1);
    let rose: Vec<Value> = rose
        .into_iter()
        .take(10)
        .map(|(file, from, to)| json!({ "file": file, "from": from, "to": to }))
        .collect();
    let fell: Vec<Value> = fell
        .into_iter()
        .take(10)
        .map(|(file, from, to)| json!({ "file": file, "from": from, "to": to }))
        .collect();
    let base_exported = base
        .get("exported_symbols")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let head_exported = head
        .get("exported_symbols")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    Ok(json!({
        "base": { "name": base_name, "captured_at": base_captured },
        "head": { "name": head_name, "captured_at": head_captured },
        "files": {
            "added": files_net.max(0),
            "removed": (-files_net).max(0),
            "net": files_net,
        },
        "symbols": {
            "added": symbols_net.max(0),
            "removed": (-symbols_net).max(0),
            "net": symbols_net,
        },
        "symbols_by_kind": Value::Object(kinds),
        "edges_by_type": Value::Object(edges_by_type),
        "exported_symbols": {
            "base": base_exported,
            "head": head_exported,
            "delta": head_exported - base_exported,
        },
        "communities": { "added": added_communities, "removed": removed_communities },
        "top_files": { "rose": rose, "fell": fell },
    }))
}

// ── export_graph ────────────────────────────────────────────────────────────

fn export_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let format = req_str(args, "format")?.to_string();
    if !matches!(format.as_str(), "graphml" | "cypher" | "obsidian") {
        return Err(TraceError::InvalidInput(
            "format must be graphml, cypher or obsidian".into(),
        ));
    }
    let max_nodes = clamp_i64(opt_i64(args, "max_nodes")?, 5000, 1, 50000) as usize;
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare("SELECT id, node_type, ref_id FROM nodes ORDER BY id LIMIT ?1")
        .map_err(TraceError::db)?;
    let rows: Vec<(i64, String, i64)> = collect_rows(
        stmt.query_map([max_nodes as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(TraceError::db)?,
    )?;
    let mut id_set: HashSet<i64> = HashSet::new();
    let mut id_map: HashMap<i64, String> = HashMap::new();
    let mut nodes: Vec<Value> = Vec::new();
    for (id, node_type, ref_id) in rows {
        id_set.insert(id);
        if node_type == "symbol" {
            let row: Option<(String, String)> = conn
                .query_row(
                    "SELECT symbol_id, name FROM symbols WHERE id = ?1",
                    [ref_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some((symbol_id, name)) = row {
                id_map.insert(id, symbol_id.clone());
                nodes.push(json!({
                    "id": symbol_id,
                    "kind": "symbol",
                    "label": name,
                }));
            }
        } else if node_type == "file" {
            let path: Option<String> = conn
                .query_row("SELECT path FROM files WHERE id = ?1", [ref_id], |r| {
                    r.get(0)
                })
                .optional()
                .map_err(TraceError::db)?;
            if let Some(path) = path {
                id_map.insert(id, path.clone());
                nodes.push(json!({
                    "id": path,
                    "kind": "file",
                    "label": path.rsplit('/').next().unwrap_or(&path),
                    "path": path,
                }));
            }
        }
    }
    let mut edges: Vec<Value> = Vec::new();
    let selected_node_ids: Vec<i64> = id_set.iter().copied().collect();
    for (_, src, dst, edge_type, confidence) in edges_between_nodes(conn, &selected_node_ids)? {
        let (Some(src_id), Some(dst_id)) = (id_map.get(&src), id_map.get(&dst)) else {
            continue;
        };
        edges.push(json!({
            "source": src_id,
            "target": dst_id,
            "edge_type": edge_type,
            "confidence": confidence,
        }));
    }
    let graph = json!({ "nodes": nodes, "edges": edges });
    let content = match format.as_str() {
        "graphml" => graphml_content(&graph),
        "cypher" => cypher_content(&graph),
        _ => obsidian_content(&graph),
    };
    Ok(json!({
        "format": format,
        "content": content,
        "node_count": nodes.len(),
        "edge_count": edges.len(),
    }))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn graphml_content(graph: &Value) -> String {
    let mut lines = vec![
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>".to_string(),
        "<graphml xmlns=\"http://graphml.graphdrawing.org/xmlns\">".into(),
        "  <key id=\"kind\" for=\"node\" attr.name=\"kind\" attr.type=\"string\"/>".into(),
        "  <key id=\"label\" for=\"node\" attr.name=\"label\" attr.type=\"string\"/>".into(),
        "  <key id=\"path\" for=\"node\" attr.name=\"path\" attr.type=\"string\"/>".into(),
        "  <key id=\"edge_type\" for=\"edge\" attr.name=\"edge_type\" attr.type=\"string\"/>"
            .into(),
        "  <key id=\"confidence\" for=\"edge\" attr.name=\"confidence\" attr.type=\"double\"/>"
            .into(),
        "  <graph edgedefault=\"directed\">".into(),
    ];
    for n in graph
        .get("nodes")
        .and_then(|v| v.as_array())
        .unwrap_or(&Vec::new())
    {
        let id = xml_escape(n.get("id").and_then(|v| v.as_str()).unwrap_or(""));
        lines.push(format!("    <node id=\"{id}\">"));
        lines.push(format!(
            "      <data key=\"kind\">{}</data>",
            xml_escape(n.get("kind").and_then(|v| v.as_str()).unwrap_or(""))
        ));
        lines.push(format!(
            "      <data key=\"label\">{}</data>",
            xml_escape(n.get("label").and_then(|v| v.as_str()).unwrap_or(""))
        ));
        if let Some(p) = n.get("path").and_then(|v| v.as_str()) {
            lines.push(format!("      <data key=\"path\">{}</data>", xml_escape(p)));
        }
        lines.push("    </node>".into());
    }
    for e in graph
        .get("edges")
        .and_then(|v| v.as_array())
        .unwrap_or(&Vec::new())
    {
        let source = xml_escape(e.get("source").and_then(|v| v.as_str()).unwrap_or(""));
        let target = xml_escape(e.get("target").and_then(|v| v.as_str()).unwrap_or(""));
        lines.push(format!(
            "    <edge source=\"{source}\" target=\"{target}\">"
        ));
        lines.push(format!(
            "      <data key=\"edge_type\">{}</data>",
            xml_escape(e.get("edge_type").and_then(|v| v.as_str()).unwrap_or(""))
        ));
        lines.push(format!(
            "      <data key=\"confidence\">{}</data>",
            e.get("confidence").cloned().unwrap_or(json!(0))
        ));
        lines.push("    </edge>".into());
    }
    lines.push("  </graph>".into());
    lines.push("</graphml>".into());
    lines.join("\n")
}

fn cypher_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn cypher_content(graph: &Value) -> String {
    let mut lines = vec![
        "// Cypher import script generated by trace-mcp".to_string(),
        "// Run with: cypher-shell -f <this-file>".into(),
        String::new(),
    ];
    for n in graph
        .get("nodes")
        .and_then(|v| v.as_array())
        .unwrap_or(&Vec::new())
    {
        let label = if n.get("kind").and_then(|v| v.as_str()) == Some("file") {
            "File"
        } else {
            "Symbol"
        };
        let mut props = vec![
            format!(
                "id: '{}'",
                cypher_escape(n.get("id").and_then(|v| v.as_str()).unwrap_or(""))
            ),
            format!(
                "label: '{}'",
                cypher_escape(n.get("label").and_then(|v| v.as_str()).unwrap_or(""))
            ),
        ];
        if let Some(p) = n.get("path").and_then(|v| v.as_str()) {
            props.push(format!("path: '{}'", cypher_escape(p)));
        }
        lines.push(format!("CREATE (:{label} {{ {} }});", props.join(", ")));
    }
    lines.push(String::new());
    for e in graph
        .get("edges")
        .and_then(|v| v.as_array())
        .unwrap_or(&Vec::new())
    {
        let rel: String = e
            .get("edge_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_uppercase()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        lines.push(format!(
            "MATCH (a {{ id: '{}' }}), (b {{ id: '{}' }}) CREATE (a)-[:{rel} {{ confidence: {} }}]->(b);",
            cypher_escape(e.get("source").and_then(|v| v.as_str()).unwrap_or("")),
            cypher_escape(e.get("target").and_then(|v| v.as_str()).unwrap_or("")),
            e.get("confidence").cloned().unwrap_or(json!(0)),
        ));
    }
    lines.join("\n")
}

fn obsidian_slug(id: &str) -> String {
    let replaced: String = id
        .chars()
        .map(|c| match c {
            '/' | '\\' => "__".to_string(),
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '_') => c.to_string(),
            _ => "-".to_string(),
        })
        .collect();
    replaced.chars().take(80).collect()
}

fn obsidian_content(graph: &Value) -> String {
    let empty = Vec::new();
    let nodes = graph
        .get("nodes")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    let edges = graph
        .get("edges")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    let file_nodes: Vec<&Value> = nodes
        .iter()
        .filter(|n| n.get("kind").and_then(|v| v.as_str()) == Some("file"))
        .collect();
    let mut file_by_path: HashMap<String, &Value> = HashMap::new();
    for n in &file_nodes {
        if let Some(id) = n.get("id").and_then(|v| v.as_str()) {
            file_by_path.insert(id.to_string(), *n);
        }
    }
    let mut symbols_by_file: HashMap<String, Vec<&Value>> = HashMap::new();
    for n in nodes {
        if n.get("kind").and_then(|v| v.as_str()) == Some("symbol") {
            if let Some(id) = n.get("id").and_then(|v| v.as_str()) {
                let file = id.split("::").next().unwrap_or(id);
                symbols_by_file.entry(file.to_string()).or_default().push(n);
            }
        }
    }
    let mut edges_by_file: HashMap<String, Vec<&Value>> = HashMap::new();
    for e in edges {
        if let Some(sig) = e.get("source").and_then(|v| v.as_str()) {
            let source_file = if file_by_path.contains_key(sig) {
                sig.to_string()
            } else {
                sig.split("::").next().unwrap_or(sig).to_string()
            };
            edges_by_file.entry(source_file).or_default().push(e);
        }
    }
    let target_slug = |id: &str| -> (String, String) {
        if let Some(n) = nodes
            .iter()
            .find(|n| n.get("id").and_then(|v| v.as_str()) == Some(id))
        {
            if n.get("kind").and_then(|v| v.as_str()) == Some("file") {
                return (
                    obsidian_slug(id),
                    n.get("label")
                        .and_then(|v| v.as_str())
                        .unwrap_or(id)
                        .to_string(),
                );
            }
            let file = id.split("::").next().unwrap_or(id);
            let file_node = file_by_path.get(file);
            return (
                obsidian_slug(
                    file_node
                        .and_then(|n| n.get("id").and_then(|v| v.as_str()))
                        .unwrap_or(file),
                ),
                format!(
                    "{}#{}",
                    file_node
                        .and_then(|n| n.get("label").and_then(|v| v.as_str()))
                        .unwrap_or(file),
                    n.get("label").and_then(|v| v.as_str()).unwrap_or(id)
                ),
            );
        }
        (obsidian_slug(id), id.to_string())
    };
    let mut out: Vec<String> = Vec::new();
    for f in &file_nodes {
        let id = f.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let label = f.get("label").and_then(|v| v.as_str()).unwrap_or(id);
        let path = f.get("path").and_then(|v| v.as_str()).unwrap_or(id);
        out.push(format!("<!--FILE: {}.md-->", obsidian_slug(id)));
        out.push(format!("# {label}"));
        out.push(String::new());
        out.push(format!("> path: `{path}`"));
        out.push(String::new());
        if let Some(syms) = symbols_by_file.get(id) {
            if !syms.is_empty() {
                out.push("## Symbols".into());
                for s in syms {
                    out.push(format!(
                        "- `{}`",
                        s.get("label").and_then(|v| v.as_str()).unwrap_or("")
                    ));
                }
                out.push(String::new());
            }
        }
        if let Some(files_edges) = edges_by_file.get(id) {
            if !files_edges.is_empty() {
                out.push("## Outgoing edges".into());
                for e in files_edges {
                    let (slug, label) =
                        target_slug(e.get("target").and_then(|v| v.as_str()).unwrap_or(""));
                    out.push(format!(
                        "- {} → [[{slug}|{label}]]",
                        e.get("edge_type").and_then(|v| v.as_str()).unwrap_or("")
                    ));
                }
                out.push(String::new());
            }
        }
    }
    out.join("\n")
}

// ── graph visualization (file-level) ────────────────────────────────────────

fn excluded_viz_dir(path: &str) -> bool {
    const DIRS: &[&str] = &[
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
    path.split('/').any(|seg| DIRS.contains(&seg))
}

struct FileVizGraph {
    nodes: Vec<(String, String, f64)>, // (id path, label, importance)
    edges: Vec<(String, String, String, f64)>, // source, target, type, weight
}

fn sql_placeholders(count: usize) -> String {
    vec!["?"; count].join(",")
}

fn node_ids_for_files(conn: &rusqlite::Connection, files: &HashSet<i64>) -> Result<Vec<i64>> {
    let mut ids: Vec<i64> = files.iter().copied().collect();
    ids.sort_unstable();
    let mut out = Vec::new();
    for chunk in ids.chunks(400) {
        let ph = sql_placeholders(chunk.len());
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id FROM nodes WHERE node_type = 'file' AND ref_id IN ({ph}) ORDER BY id"
            ))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |r| r.get(0))
            .map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
        let mut stmt = conn
            .prepare(&format!(
                "SELECT n.id FROM nodes n JOIN symbols s ON s.id = n.ref_id \
                 WHERE n.node_type = 'symbol' AND s.file_id IN ({ph}) ORDER BY n.id"
            ))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |r| r.get(0))
            .map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn resolve_node_files(
    conn: &rusqlite::Connection,
    node_ids: &[i64],
    cache: &mut HashMap<i64, i64>,
) -> Result<()> {
    let mut missing: Vec<i64> = node_ids
        .iter()
        .copied()
        .filter(|id| !cache.contains_key(id))
        .collect();
    missing.sort_unstable();
    missing.dedup();
    for chunk in missing.chunks(400) {
        let ph = sql_placeholders(chunk.len());
        let mut stmt = conn
            .prepare(&format!(
                "SELECT n.id, CASE n.node_type WHEN 'file' THEN n.ref_id \
                        WHEN 'symbol' THEN s.file_id END AS fid \
                 FROM nodes n LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id \
                 WHERE n.id IN ({ph})"
            ))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (nid, fid) = row.map_err(TraceError::db)?;
            if let Some(fid) = fid {
                cache.insert(nid, fid);
            }
        }
    }
    Ok(())
}

fn edges_incident_to_nodes(
    conn: &rusqlite::Connection,
    node_ids: &[i64],
) -> Result<Vec<(i64, i64, i64, String)>> {
    if node_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for chunk in node_ids.chunks(400) {
        let ph = sql_placeholders(chunk.len());
        let mut stmt = conn
            .prepare(&format!(
                "SELECT e.id, e.source_node_id, e.target_node_id, et.name \
                 FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
                 WHERE e.source_node_id IN ({ph}) OR e.target_node_id IN ({ph}) \
                 ORDER BY e.id"
            ))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(chunk.iter().chain(chunk.iter())),
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
    }
    out.sort_by_key(|e| e.0);
    out.dedup_by_key(|e| e.0);
    Ok(out)
}

fn edges_between_nodes(
    conn: &rusqlite::Connection,
    node_ids: &[i64],
) -> Result<Vec<ExportEdgeRow>> {
    if node_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut ids = node_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let target_json = serde_json::to_string(&ids).map_err(|e| TraceError::Parse(e.to_string()))?;
    let mut out = Vec::new();
    for chunk in ids.chunks(400) {
        let ph = sql_placeholders(chunk.len());
        let target_param = chunk.len() + 1;
        let sql = format!(
            "SELECT e.id, e.source_node_id, e.target_node_id, et.name, e.confidence \
             FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE e.source_node_id IN ({ph}) \
               AND e.target_node_id IN (SELECT value FROM json_each(?{target_param})) \
             ORDER BY e.id"
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
        let mut bind: Vec<&dyn rusqlite::ToSql> =
            chunk.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
        bind.push(&target_json);
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                ))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
    }
    out.sort_by_key(|e| e.0);
    out.dedup_by_key(|e| e.0);
    Ok(out)
}

fn build_file_viz_graph(
    conn: &rusqlite::Connection,
    scope: &str,
    depth: i64,
    max_files: Option<i64>,
    edge_filter: Option<&HashSet<String>>,
    hide_isolated: bool,
) -> Result<FileVizGraph> {
    // Seed files.
    let mut stmt = conn
        .prepare("SELECT id, path FROM files ORDER BY path")
        .map_err(TraceError::db)?;
    let all_files: Vec<(i64, String)> = collect_rows(
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(TraceError::db)?,
    )?;
    let mut seed_files: Vec<(i64, String)> = all_files
        .into_iter()
        .filter(|(_, path)| !excluded_viz_dir(path))
        .collect();
    if scope != "project" {
        if scope.contains('*') {
            if let Some(re) = glob_to_regex(scope) {
                seed_files.retain(|(_, path)| re.is_match(path));
            }
        } else if scope.ends_with('/') || !scope.contains('.') {
            let prefix = scope.trim_end_matches('/');
            seed_files
                .retain(|(_, path)| path == prefix || path.starts_with(&format!("{prefix}/")));
        } else {
            seed_files.retain(|(_, path)| path == scope);
        }
    }
    if let Some(max) = max_files {
        seed_files.truncate(max.max(0) as usize);
    }
    let seed_ids: HashSet<i64> = seed_files.iter().map(|(id, _)| *id).collect();

    let mut node_to_file: HashMap<i64, i64> = HashMap::new();
    let mut visited_files: HashSet<i64> = seed_ids.clone();
    let mut scanned_files: HashSet<i64> = HashSet::new();
    let mut frontier: Vec<i64> = seed_ids.iter().copied().collect();
    frontier.sort_unstable();
    let mut collected_edges: Vec<(i64, i64, i64, String)> = Vec::new();
    let mut seen_edge_ids: HashSet<i64> = HashSet::new();

    for _ in 0..depth {
        if frontier.is_empty() {
            break;
        }
        let frontier_set: HashSet<i64> = frontier.iter().copied().collect();
        scanned_files.extend(frontier_set.iter().copied());
        let nodes = node_ids_for_files(conn, &frontier_set)?;
        let edges = edges_incident_to_nodes(conn, &nodes)?;
        let endpoints: Vec<i64> = edges
            .iter()
            .flat_map(|(_, src, dst, _)| [*src, *dst])
            .collect();
        resolve_node_files(conn, &endpoints, &mut node_to_file)?;
        let mut next: HashSet<i64> = HashSet::new();
        for (eid, src, dst, edge_type) in &edges {
            if let Some(filter) = edge_filter {
                if !filter.contains(edge_type) {
                    continue;
                }
            }
            if seen_edge_ids.insert(*eid) {
                collected_edges.push((*eid, *src, *dst, edge_type.clone()));
            }
            for endpoint in [src, dst] {
                if let Some(file) = node_to_file.get(endpoint) {
                    if visited_files.insert(*file) {
                        next.insert(*file);
                    }
                }
            }
        }
        frontier = next.into_iter().collect();
        frontier.sort_unstable();
    }

    // Include edges between newly reached frontier files (matches TS uncovered-node pass)
    // without relaxing the depth boundary.
    let mut unscanned: Vec<i64> = visited_files.difference(&scanned_files).copied().collect();
    unscanned.sort_unstable();
    if !unscanned.is_empty() {
        let unscanned_set: HashSet<i64> = unscanned.iter().copied().collect();
        let nodes = node_ids_for_files(conn, &unscanned_set)?;
        let edges = edges_incident_to_nodes(conn, &nodes)?;
        let endpoints: Vec<i64> = edges
            .iter()
            .flat_map(|(_, src, dst, _)| [*src, *dst])
            .collect();
        resolve_node_files(conn, &endpoints, &mut node_to_file)?;
        for (eid, src, dst, edge_type) in &edges {
            if let Some(filter) = edge_filter {
                if !filter.contains(edge_type) {
                    continue;
                }
            }
            let src_visited = node_to_file
                .get(src)
                .is_some_and(|f| visited_files.contains(f));
            let dst_visited = node_to_file
                .get(dst)
                .is_some_and(|f| visited_files.contains(f));
            if src_visited && dst_visited && seen_edge_ids.insert(*eid) {
                collected_edges.push((*eid, *src, *dst, edge_type.clone()));
            }
        }
    }

    // File paths for visited files only.
    let mut file_paths: HashMap<i64, String> = HashMap::new();
    for (id, path) in &seed_files {
        file_paths.insert(*id, path.clone());
    }
    let mut extra_ids: Vec<i64> = visited_files.difference(&seed_ids).copied().collect();
    extra_ids.sort_unstable();
    for chunk in extra_ids.chunks(400) {
        let ph = sql_placeholders(chunk.len());
        let mut stmt = conn
            .prepare(&format!("SELECT id, path FROM files WHERE id IN ({ph})"))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (id, path) = row.map_err(TraceError::db)?;
            file_paths.insert(id, path);
        }
    }

    let mut nodes_map: HashMap<String, (String, String, f64)> = HashMap::new();
    for (id, path) in &file_paths {
        if !visited_files.contains(id) || excluded_viz_dir(path) {
            continue;
        }
        let label = path.rsplit('/').next().unwrap_or(path).to_string();
        nodes_map.insert(path.clone(), (path.clone(), label, 0.0));
    }
    let mut edge_map: HashMap<String, (String, String, String, f64)> = HashMap::new();
    for (_eid, src_nid, dst_nid, edge_type) in collected_edges {
        let Some(src_fid) = node_to_file.get(&src_nid) else {
            continue;
        };
        let Some(dst_fid) = node_to_file.get(&dst_nid) else {
            continue;
        };
        if src_fid == dst_fid {
            continue;
        }
        let (Some(src_path), Some(dst_path)) = (file_paths.get(src_fid), file_paths.get(dst_fid))
        else {
            continue;
        };
        if !nodes_map.contains_key(src_path) || !nodes_map.contains_key(dst_path) {
            continue;
        }
        let key = format!("{src_path}\u{2192}{dst_path}");
        let entry = edge_map
            .entry(key)
            .or_insert_with(|| (src_path.clone(), dst_path.clone(), edge_type.clone(), 1.0));
        entry.3 += 1.0;
    }
    let mut importance: HashMap<String, f64> = HashMap::new();
    for e in edge_map.values() {
        *importance.entry(e.0.clone()).or_insert(0.0) += e.3;
        *importance.entry(e.1.clone()).or_insert(0.0) += e.3;
    }
    let mut nodes: Vec<(String, String, f64)> = nodes_map
        .into_iter()
        .map(|(path_id, (id, label, _))| {
            let imp = importance.get(&path_id).copied().unwrap_or(0.0);
            (id, label, imp)
        })
        .filter(|(_, _, imp)| !hide_isolated || *imp > 0.0)
        .collect();
    nodes.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let node_ids: HashSet<String> = nodes.iter().map(|(id, _, _)| id.clone()).collect();
    let mut edges: Vec<(String, String, String, f64)> = edge_map
        .into_values()
        .filter(|e| node_ids.contains(&e.0) && node_ids.contains(&e.1))
        .collect();
    edges.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    Ok(FileVizGraph { nodes, edges })
}

fn get_dependency_diagram(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let scope = req_str(args, "scope")?.to_string();
    let depth = clamp_i64(opt_i64(args, "depth")?, 2, 1, 5);
    let max_nodes = clamp_i64(opt_i64(args, "max_nodes")?, 30, 1, 100) as usize;
    let format = opt_str(args, "format")?.unwrap_or_else(|| "mermaid".into());
    if format != "mermaid" && format != "dot" {
        return Err(TraceError::InvalidInput(
            "format must be mermaid or dot".into(),
        ));
    }
    let conn = ctx.store.connection();
    let graph = build_file_viz_graph(conn, &scope, depth, None, None, false)?;
    let top: Vec<&(String, String, f64)> = graph.nodes.iter().take(max_nodes).collect();
    let keep: HashSet<String> = top.iter().map(|(id, _, _)| id.clone()).collect();
    let edges: Vec<&(String, String, String, f64)> = graph
        .edges
        .iter()
        .filter(|(s, t, _, _)| keep.contains(s) && keep.contains(t))
        .collect();
    let diagram = if format == "dot" {
        let mut lines = vec![
            "digraph G {".to_string(),
            "  rankdir=LR;".into(),
            "  node [shape=box, style=rounded];".into(),
        ];
        for (id, label, _) in &top {
            let safe: String = id
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            lines.push(format!("  {safe} [label=\"{label}\"];"));
        }
        for (src, tgt, etype, _) in &edges {
            let s: String = src
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let t: String = tgt
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            lines.push(format!("  {s} -> {t} [label=\"{etype}\"];"));
        }
        lines.push("}".into());
        lines.join("\n")
    } else {
        let mut lines = vec!["graph LR".to_string()];
        let safe = |s: &str| -> String {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .take(40)
                .collect()
        };
        for (id, label, _) in &top {
            lines.push(format!("  {}[{label}]", safe(id)));
        }
        for (src, tgt, etype, _) in &edges {
            lines.push(format!("  {} -->|{etype}| {}", safe(src), safe(tgt)));
        }
        lines.join("\n")
    };
    Ok(json!({
        "diagram": diagram,
        "format": format,
        "nodes": top.len(),
        "edges": edges.len(),
    }))
}

fn write_output_no_symlink(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    // Match TS `writeTmpFileSync` (O_NOFOLLOW): never follow a symlink target.
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(TraceError::InvalidInput(format!(
                "refusing to write through symlink: {}",
                path.display()
            )));
        }
        if meta.is_dir() {
            return Err(TraceError::InvalidInput(format!(
                "output path is a directory: {}",
                path.display()
            )));
        }
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        const O_NOFOLLOW: i32 = 0x0100;
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        const O_NOFOLLOW: i32 = 0x20000;
        options.mode(0o600).custom_flags(O_NOFOLLOW);
    }
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())?;
    file.flush()?;
    Ok(())
}

fn visualize_graph(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let scope = req_str(args, "scope")?.to_string();
    let depth = clamp_i64(opt_i64(args, "depth")?, 2, 1, 5);
    let layout = opt_str(args, "layout")?.unwrap_or_else(|| "force".into());
    let output = opt_str(args, "output")?
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("trace-mcp-graph.html"));
    let hide_isolated = opt_bool(args, "hide_isolated")?.unwrap_or(false);
    let edge_filter: Option<HashSet<String>> =
        opt_str_list(args, "include_edges")?.map(|v| v.into_iter().collect());
    let max_files = opt_i64(args, "max_files")?;
    let granularity = opt_str(args, "granularity")?.unwrap_or_else(|| "file".into());
    if granularity != "file" && granularity != "symbol" {
        return Err(TraceError::InvalidInput(
            "granularity must be file or symbol".into(),
        ));
    }
    let conn = ctx.store.connection();
    let graph = build_file_viz_graph(
        conn,
        &scope,
        depth,
        max_files,
        edge_filter.as_ref(),
        hide_isolated,
    )?;
    if graph.nodes.is_empty() {
        return Err(TraceError::InvalidInput(
            "No nodes found for the given scope. Try a broader scope or ensure the project is indexed."
                .into(),
        ));
    }
    let nodes_json: Vec<Value> = graph
        .nodes
        .iter()
        .map(|(id, label, imp)| json!({ "id": id, "label": label, "importance": imp }))
        .collect();
    let edges_json: Vec<Value> = graph
        .edges
        .iter()
        .map(|(s, t, ty, w)| json!({ "source": s, "target": t, "type": ty, "weight": w }))
        .collect();
    let html = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>trace-mcp graph</title></head>\
         <body><div id=\"graph\" data-layout=\"{layout}\"></div>\
         <script>const GRAPH = {};</script></body></html>",
        json!({ "nodes": nodes_json, "edges": edges_json })
    );
    write_output_no_symlink(&output, &html)?;
    Ok(json!({
        "outputPath": output.to_string_lossy(),
        "nodes": graph.nodes.len(),
        "edges": graph.edges.len(),
        "communities": 0,
    }))
}

// ── get_dataflow ────────────────────────────────────────────────────────────

fn get_dataflow(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    let fqn = opt_str(args, "fqn")?;
    let conn = ctx.store.connection();
    let symbol = match (symbol_id.as_deref(), fqn.as_deref()) {
        (Some(sid), _) => symbol_by_symbol_id(conn, sid)?,
        (None, Some(name)) => symbol_by_fqn_first(conn, name)?,
        _ => None,
    };
    let Some(symbol) = symbol else {
        return Err(TraceError::NotFound(
            symbol_id.or(fqn).unwrap_or_else(|| "unknown".into()),
        ));
    };
    if !matches!(
        symbol.kind.as_str(),
        "function" | "method" | "arrow_function"
    ) {
        return Err(TraceError::InvalidInput(format!(
            "Dataflow analysis is only supported for functions/methods, got: {}",
            symbol.kind
        )));
    }
    let Some(file_path) = file_path_by_id(conn, symbol.file_id)? else {
        return Err(TraceError::NotFound(format!(
            "file for {}",
            symbol.symbol_id
        )));
    };
    let abs = ctx.project_root.join(&file_path);
    let content = fs::read_to_string(&abs)
        .map_err(|_| TraceError::InvalidInput(format!("Cannot read file: {file_path}")))?;
    let all_lines: Vec<&str> = content.split('\n').collect();
    let start_line = symbol.line_start.unwrap_or(1).max(1) as usize;
    let end_line = symbol
        .line_end
        .unwrap_or(all_lines.len() as i64)
        .min(all_lines.len() as i64) as usize;
    let func_lines: Vec<&str> = if start_line <= all_lines.len() && start_line <= end_line {
        all_lines[start_line - 1..end_line].to_vec()
    } else {
        Vec::new()
    };
    let signature = symbol
        .signature
        .clone()
        .unwrap_or_else(|| func_lines.first().copied().unwrap_or("").to_string());
    let params = parse_signature_params(&signature);

    // Callee name -> (symbol_id, file)
    let mut callee_map: HashMap<String, (String, String)> = HashMap::new();
    if let Some(node_id) = node_id_of(conn, "symbol", symbol.id)? {
        for edge in outgoing_edges(conn, node_id)? {
            if let Some(target) = resolve_edge_target_symbol(conn, &edge)? {
                let path = file_path_by_id(conn, target.file_id)?.unwrap_or_default();
                callee_map.insert(target.name.clone(), (target.symbol_id.clone(), path));
            }
        }
    }
    let keywords = [
        "if",
        "while",
        "for",
        "switch",
        "return",
        "throw",
        "new",
        "typeof",
        "instanceof",
        "await",
    ];

    let mut param_results: Vec<Value> = Vec::new();
    for param in &params {
        let mut flows_to: Vec<Value> = Vec::new();
        let mut mutations: Vec<Value> = Vec::new();
        let mutation_re =
            regex::Regex::new(&format!(r"\b{}[.](\w+)\s*=(?!=)", regex::escape(&param.0))).ok();
        let call_re =
            regex::Regex::new(&format!(r"(\w+)\s*\([^)]*\b{}\b", regex::escape(&param.0))).ok();
        let prop_re = regex::Regex::new(&format!(
            r"(\w+)\s*\([^)]*\b{}[.](\w+)",
            regex::escape(&param.0)
        ))
        .ok();
        for (i, line) in func_lines.iter().enumerate() {
            let abs_line = start_line as i64 + i as i64;
            if let Some(re) = &mutation_re {
                for cap in re.captures_iter(line) {
                    mutations.push(json!({
                        "expression": line.trim(),
                        "line": abs_line,
                        "property": &cap[1],
                    }));
                }
            }
            if let Some(re) = &call_re {
                for cap in re.captures_iter(line) {
                    let called = &cap[1];
                    if keywords.contains(&called) {
                        continue;
                    }
                    let resolved = callee_map.get(called);
                    flows_to.push(json!({
                        "kind": "call_arg",
                        "target": called,
                        "line": abs_line,
                        "symbolId": resolved.map(|r| r.0.clone()),
                        "file": resolved.map(|r| r.1.clone()),
                    }));
                }
            }
            if let Some(re) = &prop_re {
                for cap in re.captures_iter(line) {
                    let called = &cap[1];
                    if keywords.contains(&called) {
                        continue;
                    }
                    if flows_to.iter().any(|f| {
                        f.get("target").and_then(|v| v.as_str()) == Some(called)
                            && f.get("line").and_then(|v| v.as_i64()) == Some(abs_line)
                    }) {
                        continue;
                    }
                    let resolved = callee_map.get(called);
                    flows_to.push(json!({
                        "kind": "property_access",
                        "target": format!("{called}({}.{})", param.0, &cap[2]),
                        "line": abs_line,
                        "symbolId": resolved.map(|r| r.0.clone()),
                        "file": resolved.map(|r| r.1.clone()),
                    }));
                }
            }
        }
        param_results.push(json!({
            "name": param.0,
            "type": param.1,
            "flows_to": flows_to,
            "mutations": mutations,
        }));
    }

    let mut returns: Vec<Value> = Vec::new();
    let ret_re = regex::Regex::new(r"\breturn\s+(.+?)(?:;|\s*$)").ok();
    let assign_re = regex::Regex::new(r"(?:const|let|var)\s+(\w+)\s*=\s*(.+?)(?:;|\s*$)").ok();
    let call_re = regex::Regex::new(r"\w+\s*\(").ok();
    let mut local_assignments: Vec<Value> = Vec::new();
    for (i, line) in func_lines.iter().enumerate() {
        let abs_line = start_line as i64 + i as i64;
        if let Some(re) = &ret_re {
            if let Some(cap) = re.captures(line) {
                let expr = cap[1].trim();
                let sources: Vec<String> = params
                    .iter()
                    .filter(|(name, _)| {
                        regex::Regex::new(&format!(r"\b{}\b", regex::escape(name)))
                            .map(|r| r.is_match(expr))
                            .unwrap_or(false)
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                returns.push(json!({ "expression": expr, "line": abs_line, "sources": sources }));
            }
        }
        if let Some(re) = &assign_re {
            if let Some(cap) = re.captures(line) {
                let var_name = &cap[1];
                let source = cap[2].trim();
                let involves_param = params.iter().any(|(name, _)| {
                    regex::Regex::new(&format!(r"\b{}\b", regex::escape(name)))
                        .map(|r| r.is_match(source))
                        .unwrap_or(false)
                });
                let has_call = call_re
                    .as_ref()
                    .map(|r| r.is_match(source))
                    .unwrap_or(false);
                if involves_param || has_call {
                    local_assignments.push(json!({
                        "name": var_name,
                        "source": source,
                        "line": abs_line,
                    }));
                }
            }
        }
    }
    Ok(json!({
        "symbol": {
            "symbolId": symbol.symbol_id,
            "name": symbol.name,
            "kind": symbol.kind,
            "file": file_path,
        },
        "parameters": param_results,
        "returns": returns,
        "localAssignments": local_assignments,
    }))
}

fn parse_signature_params(signature: &str) -> Vec<(String, Option<String>)> {
    let Some(start) = signature.find('(') else {
        return Vec::new();
    };
    let Some(end) = signature.rfind(')') else {
        return Vec::new();
    };
    if end <= start {
        return Vec::new();
    }
    let inner = signature[start + 1..end].trim();
    if inner.is_empty() {
        return Vec::new();
    }
    let ts_re = regex::Regex::new(r"^(\w+)\??\s*:\s*(.+)$").unwrap();
    let py_re = regex::Regex::new(r"^(\w+)(?:\s*:\s*(.+))?$").unwrap();
    let mut out = Vec::new();
    for raw in split_top_level(inner) {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "..." || trimmed == "self" {
            continue;
        }
        let parsed = ts_re
            .captures(trimmed)
            .map(|c| (c[1].to_string(), Some(c[2].trim().to_string())))
            .or_else(|| {
                py_re.captures(trimmed).map(|c| {
                    (
                        c[1].to_string(),
                        c.get(2).map(|m| m.as_str().trim().to_string()),
                    )
                })
            })
            .unwrap_or_else(|| {
                (
                    trimmed
                        .split_whitespace()
                        .next()
                        .unwrap_or(trimmed)
                        .to_string(),
                    None,
                )
            });
        if !parsed.0.is_empty() {
            out.push(parsed);
        }
    }
    out
}

fn split_top_level(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for ch in text.chars() {
        match ch {
            '<' | '(' | '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            '>' | ')' | ']' | '}' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                out.push(current.clone());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

// ── get_health_trends ───────────────────────────────────────────────────────

fn get_health_trends(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let file_path = opt_str(args, "file_path")?;
    let module = opt_str(args, "module")?;
    if file_path.is_none() && module.is_none() {
        return Err(TraceError::InvalidInput(
            "Provide either file_path or module".into(),
        ));
    }
    let limit = clamp_i64(opt_i64(args, "limit")?, 50, 1, 100);
    let target = file_path.clone().or(module.clone()).unwrap_or_default();
    let conn = ctx.store.connection();
    let rows: Vec<HealthRow> = if let Some(fp) = &file_path {
        let mut stmt = conn
            .prepare(
                "SELECT recorded_at, bug_score, complexity_avg, coupling_ce, \
                            churn_per_week, test_coverage FROM pi_health_history \
                     WHERE file_path = ?1 ORDER BY recorded_at DESC LIMIT ?2",
            )
            .map_err(TraceError::db)?;
        let rows = collect_rows(
            stmt.query_map(params![fp, limit], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .map_err(TraceError::db)?,
        )?;
        rows
    } else {
        let mut stmt = conn
            .prepare(
                "SELECT recorded_at, AVG(bug_score), AVG(complexity_avg), AVG(coupling_ce), \
                            AVG(churn_per_week), AVG(test_coverage) FROM pi_health_history \
                     WHERE file_path LIKE ?1 || '%' GROUP BY recorded_at \
                     ORDER BY recorded_at DESC LIMIT ?2",
            )
            .map_err(TraceError::db)?;
        let rows = collect_rows(
            stmt.query_map(params![module.unwrap_or_default(), limit], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .map_err(TraceError::db)?,
        )?;
        rows
    };
    let mut rows = rows;
    rows.reverse();
    let data_points: Vec<Value> = rows
        .iter()
        .map(|(date, bug, complexity, coupling, churn, coverage)| {
            json!({
                "date": date,
                "bug_score": bug,
                "complexity_avg": complexity,
                "coupling": coupling,
                "churn": churn,
                "test_coverage": coverage,
            })
        })
        .collect();
    let mut trend = "stable";
    if data_points.len() >= 2 {
        let recent: Vec<f64> = data_points
            .iter()
            .rev()
            .take(3)
            .filter_map(|d| d.get("bug_score").and_then(|v| v.as_f64()))
            .collect();
        let older: Vec<f64> = data_points
            .iter()
            .take(3)
            .filter_map(|d| d.get("bug_score").and_then(|v| v.as_f64()))
            .collect();
        if !recent.is_empty() && !older.is_empty() {
            let recent_avg: f64 = recent.iter().sum::<f64>() / recent.len() as f64;
            let older_avg: f64 = older.iter().sum::<f64>() / older.len() as f64;
            let delta = recent_avg - older_avg;
            if delta < -0.05 {
                trend = "improving";
            } else if delta > 0.05 {
                trend = "degrading";
            }
        }
    }
    Ok(json!({
        "target": target,
        "data_points": data_points,
        "trend": trend,
    }))
}

// ── workspaces ──────────────────────────────────────────────────────────────

fn get_workspace_map(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let include_dependencies = opt_bool(args, "include_dependencies")?.unwrap_or(true);
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT f.workspace, COUNT(DISTINCT f.id), COUNT(DISTINCT s.id), \
                    GROUP_CONCAT(DISTINCT f.language) \
             FROM files f LEFT JOIN symbols s ON s.file_id = f.id \
             WHERE f.workspace IS NOT NULL GROUP BY f.workspace ORDER BY 2 DESC, f.workspace",
        )
        .map_err(TraceError::db)?;
    let workspaces: Vec<(String, i64, i64, Option<String>)> = collect_rows(
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(TraceError::db)?,
    )?;
    if workspaces.is_empty() {
        return Ok(json!({
            "workspaces": [],
            "note": "No workspaces detected. This project may not be a monorepo, or it has not been indexed yet.",
        }));
    }
    let ws_json: Vec<Value> = workspaces
        .into_iter()
        .map(|(name, files, symbols, languages)| {
            let mut langs: Vec<String> = languages
                .unwrap_or_default()
                .split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            langs.sort();
            json!({
                "name": name,
                "files": files,
                "symbols": symbols,
                "languages": langs,
            })
        })
        .collect();
    let mut out = Map::new();
    out.insert("workspaces".into(), Value::Array(ws_json));
    if include_dependencies {
        let mut stmt = conn
            .prepare(
                "SELECT sf.workspace, tf.workspace, COUNT(*), GROUP_CONCAT(DISTINCT et.name) \
                 FROM edges e \
                 JOIN edge_types et ON e.edge_type_id = et.id \
                 JOIN nodes sn ON e.source_node_id = sn.id \
                 JOIN nodes tn ON e.target_node_id = tn.id \
                 LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND sn.ref_id = ss.id \
                 LEFT JOIN files sf ON (sn.node_type = 'file' AND sn.ref_id = sf.id) OR ss.file_id = sf.id \
                 LEFT JOIN symbols ts ON tn.node_type = 'symbol' AND tn.ref_id = ts.id \
                 LEFT JOIN files tf ON (tn.node_type = 'file' AND tn.ref_id = tf.id) OR ts.file_id = tf.id \
                 WHERE e.is_cross_ws = 1 AND sf.workspace IS NOT NULL AND tf.workspace IS NOT NULL \
                   AND sf.workspace != tf.workspace \
                 GROUP BY sf.workspace, tf.workspace ORDER BY 3 DESC, sf.workspace, tf.workspace",
            )
            .map_err(TraceError::db)?;
        let deps: Vec<(String, String, i64, Option<String>)> = collect_rows(
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(TraceError::db)?,
        )?;
        let deps_json: Vec<Value> = deps
            .into_iter()
            .map(|(from, to, edges, types)| {
                json!({
                    "from": from,
                    "to": to,
                    "edges": edges,
                    "types": types.unwrap_or_default().split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>(),
                })
            })
            .collect();
        out.insert("dependencies".into(), Value::Array(deps_json));
    }
    Ok(Value::Object(out))
}

fn get_cross_workspace_impact(ctx: &ToolContext, args: &Map<String, Value>) -> Result<Value> {
    let workspace = req_str(args, "workspace")?.to_string();
    let conn = ctx.store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT s.name, s.kind, s.fqn, f.path \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id \
             JOIN edges e ON e.target_node_id = n.id AND e.is_cross_ws = 1 \
             WHERE f.workspace = ?1 ORDER BY s.kind, s.name",
        )
        .map_err(TraceError::db)?;
    let exports: Vec<Value> = collect_rows(
        stmt.query_map([workspace.as_str()], |r| {
            Ok(json!({
                "name": r.get::<_, String>(0)?,
                "kind": r.get::<_, String>(1)?,
                "fqn": r.get::<_, Option<String>>(2)?,
                "file": r.get::<_, String>(3)?,
            }))
        })
        .map_err(TraceError::db)?,
    )?;
    let mut stmt = conn
        .prepare(
            "SELECT sf.workspace, tf.workspace, ts.name \
             FROM edges e \
             JOIN nodes sn ON e.source_node_id = sn.id \
             JOIN nodes tn ON e.target_node_id = tn.id \
             LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND sn.ref_id = ss.id \
             LEFT JOIN files sf ON (sn.node_type = 'file' AND sn.ref_id = sf.id) OR ss.file_id = sf.id \
             LEFT JOIN symbols ts ON tn.node_type = 'symbol' AND tn.ref_id = ts.id \
             LEFT JOIN files tf ON (tn.node_type = 'file' AND tn.ref_id = tf.id) OR ts.file_id = tf.id \
             WHERE e.is_cross_ws = 1 AND (sf.workspace = ?1 OR tf.workspace = ?1)",
        )
        .map_err(TraceError::db)?;
    let cross: Vec<(Option<String>, Option<String>, Option<String>)> = collect_rows(
        stmt.query_map([workspace.as_str()], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(TraceError::db)?,
    )?;
    let mut consumers: HashMap<String, HashSet<String>> = HashMap::new();
    let mut providers: HashMap<String, HashSet<String>> = HashMap::new();
    for (source_ws, target_ws, target_symbol) in &cross {
        if target_ws.as_deref() == Some(workspace.as_str()) {
            if let Some(src) = source_ws {
                let entry = consumers.entry(src.clone()).or_default();
                if let Some(sym) = target_symbol {
                    entry.insert(sym.clone());
                }
            }
        }
        if source_ws.as_deref() == Some(workspace.as_str()) {
            if let Some(tgt) = target_ws {
                let entry = providers.entry(tgt.clone()).or_default();
                if let Some(sym) = target_symbol {
                    entry.insert(sym.clone());
                }
            }
        }
    }
    let map_to_value = |map: HashMap<String, HashSet<String>>| -> Value {
        let mut obj = Map::new();
        for (ws, symbols) in map {
            let mut symbols: Vec<String> = symbols.into_iter().collect();
            symbols.sort();
            obj.insert(
                ws,
                json!({ "symbols": symbols.clone(), "count": symbols.len() }),
            );
        }
        Value::Object(obj)
    };
    Ok(json!({
        "workspace": workspace,
        "public_api": exports,
        "consumed_by": map_to_value(consumers),
        "depends_on": map_to_value(providers),
        "cross_workspace_edges": cross.len(),
    }))
}

const F4_TOOLS_JSON: &str = r####"[{"name":"get_component_tree","description":"Build a component render tree starting from a given .vue file. Use to visualize parent-child component hierarchy. Read-only. Returns JSON: { root, children: [{ component, props, slots, depth }], totalComponents }.","input_schema":{"type":"object","properties":{"component_path":{"type":"string","maxLength":512,"description":"Relative path to the root .vue file"},"depth":{"description":"Max tree depth (default 3)","type":"integer","minimum":1,"maximum":20},"token_budget":{"description":"Max tokens for the tree (default 8000)","type":"integer","minimum":100,"maximum":100000}},"required":["component_path"]}},{"name":"get_request_flow","description":"Trace request flow for a URL+method: route → middleware → controller → service (Laravel/Express/NestJS/Fastify/Hono/tRPC/FastAPI/Flask/DRF). Use to understand how a request is handled end-to-end. For middleware-only analysis use get_middleware_chain instead. Read-only. Returns JSON: { route, steps: [{ type, symbol_id, name, file }] }.","input_schema":{"type":"object","properties":{"url":{"type":"string","maxLength":512,"description":"Route URL (e.g. /api/users)"},"method":{"description":"HTTP method (default GET)","type":"string","maxLength":64}},"required":["url"]}},{"name":"get_middleware_chain","description":"Trace middleware chain for a route URL (Express/NestJS/FastAPI/Flask). Use when you only need the middleware stack, not the full request flow. For full route→controller→service flow use get_request_flow instead. Read-only. Returns JSON: { url, middlewares: [{ name, file, order }] }.","input_schema":{"type":"object","properties":{"url":{"type":"string","maxLength":512,"description":"Route URL to trace middleware for"}},"required":["url"]}},{"name":"get_module_graph","description":"Build NestJS module dependency graph (module -> imports -> controllers -> providers -> exports). Use to understand NestJS module structure and DI wiring. For provider-level DI tree use get_di_tree instead. Read-only. Returns JSON: { module, imports, controllers, providers, exports, edges }.","input_schema":{"type":"object","properties":{"module_name":{"type":"string","maxLength":256,"description":"NestJS module class name (e.g. AppModule)"}},"required":["module_name"]}},{"name":"get_di_tree","description":"Trace NestJS dependency injection tree (what a service injects + who injects it). Use to understand DI wiring for a specific provider. For module-level graph use get_module_graph instead. Read-only. Returns JSON: { service, injects: [{ name, kind }], injected_by: [{ name, kind }] }.","input_schema":{"type":"object","properties":{"service_name":{"type":"string","maxLength":256,"description":"NestJS service/provider class name"}},"required":["service_name"]}},{"name":"get_navigation_graph","description":"Build React Native navigation tree from screens, navigators, and deep links. Use to understand app navigation structure. For details on a specific screen use get_screen_context instead. Read-only. Returns JSON: { navigators, screens, deepLinks, edges }.","input_schema":{"type":"object","properties":{}}},{"name":"get_screen_context","description":"Get full context for a React Native screen: navigator, navigation edges, deep link, platform variants, native modules. Use to understand a specific screen before modifying it. For the full navigation tree use get_navigation_graph instead. Read-only. Returns JSON: { screen, navigator, deepLink, platformVariants, nativeModules, navigationEdges }.","input_schema":{"type":"object","properties":{"screen_name":{"type":"string","maxLength":256,"description":"Screen name (e.g. ProfileScreen or Profile)"}},"required":["screen_name"]}},{"name":"get_model_context","description":"Get full model context: relationships, schema, and metadata (Eloquent/Mongoose/Sequelize/SQLAlchemy/Prisma/TypeORM/Drizzle). Use to understand a specific ORM model. For raw table schema without ORM context use get_schema instead. Read-only. Returns JSON: { model, table, relationships: [{ type, related, foreignKey }], fields, metadata }.","input_schema":{"type":"object","properties":{"model_name":{"type":"string","maxLength":256,"description":"Model class name (e.g. User, Post)"}},"required":["model_name"]}},{"name":"get_schema","description":"Get database schema reconstructed from migrations or ORM model definitions. Use to understand table structure. For ORM-level context with relationships use get_model_context instead. Read-only. Returns JSON: { tables: [{ name, columns: [{ name, type, nullable, default }], indexes }] }.","input_schema":{"type":"object","properties":{"table_name":{"description":"Table/collection/model name (omit for all)","type":"string","maxLength":256}}}},{"name":"get_event_graph","description":"Get event/signal/task dispatch graph (Laravel events, Django signals, NestJS events, Celery tasks, Socket.io events). Use to understand event-driven architecture and trace event producers/consumers. Read-only. Returns JSON: { events: [{ name, dispatchers, listeners, file }] }.","input_schema":{"type":"object","properties":{"event_name":{"description":"Filter to a specific event class name","type":"string","maxLength":256}}}},{"name":"find_usages","description":"Find all references to a symbol or file (imports, calls, renders, dispatches). Use instead of Grep for semantic usages; for raw text use search_text, for a call graph use get_call_graph. Phantom text_matched edges are dropped by default; `include_ambiguous_text_matched: true` keeps them. Read-only. `_meta.verdict` says found|absent|partial|degraded.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID to find references for","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name to find references for","type":"string","maxLength":512},"file_path":{"description":"File path to find references for","type":"string","maxLength":512},"detail_level":{"description":"Output verbosity. \"minimal\" saves ~40-60% tokens (drops scores, fqn, signatures, summaries). Use to pick a candidate before get_symbol. Default: \"default\".","type":"string","enum":["minimal","default","full"]},"include_ambiguous_text_matched":{"description":"Keep text_matched edges whose target name collides with >=3 other symbols (default false — they produce phantom god-nodes).","type":"boolean"},"limit":{"description":"Max references returned (default 50).","type":"integer","minimum":1,"maximum":1000}}}},{"name":"get_call_graph","description":"Build a bidirectional call graph centered on a symbol (who calls it + what it calls). Each branch keeps its direction: depth 2 = callers of callers, callees of callees. Use to understand control flow through a function. For flat list of all references use find_usages instead. Read-only. Returns JSON: { root: { symbol_id, name, calls: [...], called_by: [...] } }.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID to center the graph on","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name to center the graph on","type":"string","maxLength":512},"depth":{"description":"Traversal depth on each side (default 2)","type":"integer","minimum":1,"maximum":20}}}},{"name":"get_tests_for","description":"Find test files/functions covering a given symbol or file. Understands test-to-source mapping, not just filename conventions. With symbol_id/fqn, narrows to tests that actually exercise it (direct_invocation, import_and_call, or text_match confidence tiers; default min_confidence is import_and_call). For project-wide coverage gaps use get_untested_symbols instead. Read-only. Returns JSON: { tests: [{ test_file, symbol_id, test_name, line, edge_type, confidence }], total, symbol_filtered?, fell_back_to_file_level? }.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID to find tests for","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name to find tests for","type":"string","maxLength":512},"file_path":{"description":"File path to find tests for","type":"string","maxLength":512},"min_confidence":{"description":"Minimum confidence when narrowing by symbol_id/fqn. Default: import_and_call. Ignored in file-level mode.","type":"string","enum":["text_match","import_and_call","direct_invocation"]}}}},{"name":"get_livewire_context","description":"Get full context for a Livewire component: properties, actions, events, view, child components. Use to understand a specific Livewire component before modifying it. Read-only. Returns JSON: { component, properties, actions, events, view, children }.","input_schema":{"type":"object","properties":{"component_name":{"type":"string","maxLength":256,"description":"Livewire component class name or FQN (e.g. UserProfile or App\\Livewire\\UserProfile)"}},"required":["component_name"]}},{"name":"get_nova_resource","description":"Get full context for a Laravel Nova resource: model, fields, actions, filters, lenses, metrics. Use to understand a Nova admin resource before modifying it. Read-only. Returns JSON: { resource, model, fields, actions, filters, lenses, metrics }.","input_schema":{"type":"object","properties":{"resource_name":{"type":"string","maxLength":256,"description":"Nova resource class name or FQN (e.g. User or App\\Nova\\User)"}},"required":["resource_name"]}},{"name":"get_state_stores","description":"List all Zustand stores and Redux Toolkit slices with their state fields, actions/reducers, and dispatch sites. Use to understand state management architecture. Read-only. Returns JSON: { stores: [{ type, name, handler, metadata }], dispatches, totalStores, totalDispatches }.","input_schema":{"type":"object","properties":{}}},{"name":"get_service_map","description":"Get map of all services, their APIs, and inter-service dependencies. Auto-detects services from Docker Compose or treats each repo as a service. Use to understand microservice topology. For subproject-level graph use get_subproject_graph instead. Read-only. Returns JSON: { services: [{ name, endpoints, dependencies }], total }.","input_schema":{"type":"object","properties":{"include_endpoints":{"description":"Include full endpoint list per service (default false)","type":"boolean"}}}},{"name":"get_cross_service_impact","description":"Analyze cross-service impact of changing an endpoint or event. Shows which services would be affected. Use before modifying a shared endpoint. For within-codebase impact use get_change_impact instead; for the full cross-repo blast radius use get_federation_impact. Read-only. Returns JSON: { service, affectedServices: [{ name, reason }], total }.","input_schema":{"type":"object","properties":{"service":{"type":"string","minLength":1,"maxLength":256,"description":"Service name"},"endpoint":{"description":"Endpoint path (e.g. /api/users/{id})","type":"string","maxLength":512},"event":{"description":"Event channel name (e.g. user.created)","type":"string","maxLength":256}},"required":["service"]}},{"name":"get_api_contract","description":"Get API contract (OpenAPI/gRPC/GraphQL) for a service. Parses spec files found in the service repo. Use to inspect a service's public API. For detecting spec-vs-code mismatches use get_contract_drift instead. Read-only. Returns JSON: { service, contract_type, endpoints, schemas }.","input_schema":{"type":"object","properties":{"service":{"type":"string","minLength":1,"maxLength":256,"description":"Service name"},"contract_type":{"description":"Filter by contract type","type":"string","enum":["openapi","grpc","graphql"]}},"required":["service"]}},{"name":"get_service_deps","description":"Get external service dependencies: which services this one calls (outgoing) and which call it (incoming). Use to understand a single service's dependency profile. For full topology use get_service_map instead. Read-only. Returns JSON: { service, outgoing, incoming }.","input_schema":{"type":"object","properties":{"service":{"type":"string","minLength":1,"maxLength":256,"description":"Service name"},"direction":{"description":"Dependency direction (default both)","type":"string","enum":["outgoing","incoming","both"]}},"required":["service"]}},{"name":"get_contract_drift","description":"Detect mismatches between API spec and implementation: endpoints in spec but not in code, or in code but not in spec. Use to verify API contract accuracy. For reading the contract itself use get_api_contract instead. Read-only. Returns JSON: { service, missingInCode, missingInSpec, total }.","input_schema":{"type":"object","properties":{"service":{"type":"string","minLength":1,"maxLength":256,"description":"Service name"}},"required":["service"]}},{"name":"get_federation_impact","description":"Aggregates cross-repo impact into ONE call: if you change an endpoint, service, or symbol, this combines subproject client-call impact (which repos/files call it), cross-service edge impact (dependent services via HTTP/event edges), and contract drift (spec vs implementation) into a single blast-radius report — instead of manually chaining get_subproject_impact + get_cross_service_impact + get_contract_drift. Requires at least one of endpoint or service. Read-only. Returns JSON: { target, affected_clients, affected_services, contract_drift, risk_level, summary, total_affected }.","input_schema":{"type":"object","properties":{"endpoint":{"description":"Endpoint path or pattern (e.g. /api/users). Used to find client callers and service-level impact.","type":"string","maxLength":512},"service":{"description":"Service name. Used for cross-service edge impact and contract drift.","type":"string","maxLength":256},"symbol_id":{"description":"Symbol FQN being changed (informational, included in the target field; resolved automatically when per-repo indexes exist).","type":"string","maxLength":512},"method":{"description":"HTTP method filter (e.g. GET, POST)","type":"string","maxLength":10}}}},{"name":"get_subproject_graph","description":"Show all subprojects and their cross-repo connections. A subproject is any working repository in your project ecosystem (microservices, frontends, backends, shared libraries, CLI tools, etc.). Displays repos, endpoints, client calls, and inter-repo dependency edges. Use to understand multi-repo topology. Register repos first with subproject_add_repo. Read-only. Returns JSON: { repos, endpoints, clientCalls, edges }.","input_schema":{"type":"object","properties":{}}},{"name":"get_subproject_impact","description":"Cross-repo impact analysis: find all client code across subprojects that would break if an endpoint changes. Resolves down to symbol level when per-repo indexes exist. Use before modifying a shared API endpoint; for the full cross-repo blast radius use get_federation_impact. Read-only. Returns JSON: { endpoint, affectedClients: [{ repo, file, line, callType }], total }.","input_schema":{"type":"object","properties":{"endpoint":{"description":"Endpoint path pattern (e.g. /api/users)","type":"string","maxLength":512},"method":{"description":"HTTP method filter (e.g. GET, POST)","type":"string","maxLength":10},"service":{"description":"Service name filter","type":"string","maxLength":256}}}},{"name":"subproject_add_repo","description":"Add a repository as a subproject of the current project. Pass `repo_path` for a local checkout, or `git_url` to shallow-clone a remote repo into .trace-mcp/subprojects/<owner>/<repo> first (idempotent — re-runs reuse the existing clone). A subproject is any working repository in your ecosystem: microservices, frontends, backends, shared libraries, CLI tools. Discovers services, parses API contracts (OpenAPI/gRPC/GraphQL), scans for HTTP client calls, and links them to known endpoints. Mutates the topology store; idempotent. Returns JSON: { added, services, contracts, clientCalls, cloned? }.","input_schema":{"type":"object","properties":{"repo_path":{"description":"Absolute or relative path to a local repository/service. Mutually exclusive with git_url.","type":"string","minLength":1,"maxLength":1024},"git_url":{"description":"HTTPS or SSH git URL to clone. Restricted to https://host/owner/repo and git@host:owner/repo forms — no shell metacharacters, no leading dash.","type":"string","minLength":1,"maxLength":1024},"git_ref":{"description":"Optional branch / tag / SHA to check out after cloning.","type":"string","maxLength":256},"name":{"description":"Display name for the repo (default: directory basename)","type":"string","maxLength":256},"project":{"description":"Project root this subproject belongs to (default: current project)","type":"string","maxLength":1024},"contract_paths":{"description":"Explicit contract file paths relative to repo root","type":"array","items":{"type":"string","maxLength":512}}}}},{"name":"subproject_sync","description":"Re-scan all subprojects: re-discover services, re-parse contracts, re-scan client calls, and re-link everything. Mutates the topology store; idempotent. Use after code changes in subproject repos. Returns JSON: { synced, services, contracts, clientCalls }.","input_schema":{"type":"object","properties":{}}},{"name":"detect_topic_tunnels","description":"Cross-project topic tunnels: links between registered subprojects sharing canonical entities — manifest package names, top-level declared dependencies, and git contributors (bots filtered). Tunnel weight favors shared people/project names over common deps (noisy deps down-weighted). Use to discover hidden cross-repo coupling or seed cross-project search. Read-only. Returns JSON: { tunnels: [{ project_a, project_b, shared: [{ kind, canonical, display }], weight }], total }.","input_schema":{"type":"object","properties":{"min_weight":{"description":"Minimum raw tunnel weight to surface (default 1).","type":"number","minimum":0,"maximum":100},"limit":{"description":"Cap on tunnels returned (highest-weight first; default 100).","type":"integer","minimum":1,"maximum":500}}}},{"name":"get_subproject_clients","description":"Find all client calls across subprojects that call a specific endpoint. Shows file, line, call type, and confidence. Use to find all consumers of an endpoint before modifying it. Read-only. Returns JSON: { endpoint, clients: [{ repo, file, line, callType, confidence }], total }.","input_schema":{"type":"object","properties":{"endpoint":{"type":"string","minLength":1,"maxLength":512,"description":"Endpoint path to search for (e.g. /api/users)"},"method":{"description":"HTTP method filter","type":"string","maxLength":10}},"required":["endpoint"]}},{"name":"get_contract_versions","description":"Show version history for a service API contract with breaking change detection between versions. Compares request/response schemas across snapshots to flag removed fields, type changes, and renames. Use to review API evolution. For current spec-vs-code drift use get_contract_drift instead. Read-only. Returns JSON: { service, versions: [{ version, date, breakingChanges }] }.","input_schema":{"type":"object","properties":{"service":{"type":"string","minLength":1,"maxLength":256,"description":"Service name"},"limit":{"description":"Max versions to show (default 10)","type":"integer","minimum":1,"maximum":50}},"required":["service"]}},{"name":"discover_claude_sessions","description":"Scan ~/.claude/projects for projects Claude Code has touched on this machine, decode each directory name back to its absolute path, and report which ones still exist plus session-file count and last activity. With add_as_subprojects=true, every existing project is registered as a subproject in one call — useful for spinning up multi-repo intelligence after a fresh clone. Reads local filesystem; with add_as_subprojects=true also mutates topology store. Returns JSON: { projects: [{ path, sessions, lastActivity }], total }.","input_schema":{"type":"object","properties":{"scan_root":{"description":"Override the scan root (default: ~/.claude/projects)","type":"string","maxLength":1024},"exclude_current":{"description":"Exclude the current project from results (default: true)","type":"boolean"},"only_existing":{"description":"Drop entries whose decoded path no longer exists on disk (default: true)","type":"boolean"},"limit":{"description":"Max sessions to return, most recently active first (default: 50)","type":"integer","minimum":1,"maximum":500},"add_as_subprojects":{"description":"Register every discovered project as a subproject in one shot (default: false)","type":"boolean"}}}},{"name":"visualize_subproject_topology","description":"Open interactive HTML visualization of the subproject topology: services as nodes, API calls as edges, health/risk indicators per service. Node size = endpoint count, color = health (green/yellow/red). Writes an HTML file to disk. Use for visual architecture review. Returns JSON: { outputPath, services, edges }.","input_schema":{"type":"object","properties":{"output":{"description":"Output file path (default: /tmp/trace-mcp-subproject-topology.html)","type":"string","maxLength":512},"layout":{"description":"Graph layout (default force)","type":"string","enum":["force","hierarchical","radial"]}}}},{"name":"get_runtime_profile","description":"Runtime profile for a symbol or route: call count, latency percentiles (p50/p95/p99), error rate, calls per hour. Requires OTLP trace ingestion. Read-only, queries external runtime data. Use for performance analysis of specific endpoints. Returns JSON: { symbol_id, callCount, latency: { p50, p95, p99 }, errorRate, callsPerHour }.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID to profile","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name","type":"string","maxLength":512},"route_uri":{"description":"Route URI to profile","type":"string","maxLength":512},"since":{"description":"ISO8601 start time (default: 24h ago)","type":"string","maxLength":64}}}},{"name":"get_runtime_call_graph","description":"Actual call graph from runtime traces (vs static analysis). Shows observed call paths with call counts and latency. Requires OTLP trace ingestion. Read-only, queries external runtime data. For static call graph use get_call_graph instead. Returns JSON: { root, calls: [{ symbol, count, latency }] }.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID as root","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name as root","type":"string","maxLength":512},"depth":{"description":"Max traversal depth (default 3)","type":"integer","minimum":1,"maximum":10},"since":{"description":"ISO8601 start time (default: 24h ago)","type":"string","maxLength":64}}}},{"name":"get_endpoint_analytics","description":"Per-route analytics: request count, error rate, latency, caller services. Requires OTLP trace ingestion. Read-only, queries external runtime data. Use to understand endpoint performance and traffic. Returns JSON: { uri, method, requestCount, errorRate, latency, callerServices }.","input_schema":{"type":"object","properties":{"uri":{"type":"string","maxLength":512,"description":"Route URI (e.g. \"/api/users/{id}\")"},"method":{"description":"HTTP method filter","type":"string","maxLength":10},"since":{"description":"ISO8601 start time (default: 24h ago)","type":"string","maxLength":64}},"required":["uri"]}},{"name":"get_runtime_deps","description":"Which external services (databases, caches, APIs, queues) does this code actually call at runtime. Based on OTLP traces. Read-only, queries external runtime data. Use to discover actual runtime dependencies vs static analysis. Returns JSON: { dependencies: [{ type, name, callCount }] }.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name","type":"string","maxLength":512},"file_path":{"description":"File path","type":"string","maxLength":512}}}},{"name":"discover_hermes_sessions","description":"List Hermes Agent (NousResearch) sessions visible on this machine. Scans $HERMES_HOME (default ~/.hermes) for state.db plus any profiles/<name>/state.db. Hermes conversations are GLOBAL — results are NOT filtered by the current project. Read-only. Returns JSON: { enabled, sessions: [{ sessionId, sourcePath, profile, lastActivity, sizeBytes }], total }.","input_schema":{"type":"object","properties":{"home_override":{"description":"Override HERMES_HOME resolution (bypasses $HERMES_HOME env)","type":"string","maxLength":1024},"profile":{"description":"Scope discovery to a single profile under <home>/profiles/<name>/","type":"string","maxLength":128},"limit":{"description":"Max sessions to return, most recently active first (default: 100)","type":"integer","minimum":1,"maximum":500}}}},{"name":"query_by_intent","description":"Map a business question to domain taxonomy → returns domain ownership and relevance scores (no source code). Use when you need to know WHICH DOMAIN owns specific functionality. For actual source code use get_feature_context instead. Read-only. Returns JSON: { symbols: [{ symbol_id, domain, relevance }] }.","input_schema":{"type":"object","properties":{"query":{"type":"string","minLength":1,"maxLength":500,"description":"Business-level question about the codebase"},"limit":{"description":"Max symbols to return (default 15)","type":"integer","minimum":1,"maximum":50}},"required":["query"]}},{"name":"get_domain_map","description":"Get hierarchical map of business domains with key symbols per domain. Auto-builds domain taxonomy on first call using heuristic classification. Use to understand business domain boundaries. For specific domain code use get_domain_context instead. Read-only. Returns JSON: { domains: [{ name, children, symbols }] }.","input_schema":{"type":"object","properties":{"depth":{"description":"Max taxonomy depth (default 3)","type":"integer","minimum":1,"maximum":5},"include_symbols":{"description":"Include top symbols per domain (default true)","type":"boolean"},"symbols_per_domain":{"description":"Max symbols per domain (default 5)","type":"integer","minimum":1,"maximum":20}}}},{"name":"get_domain_context","description":"Get all code related to a specific business domain. Supports \"parent/child\" notation (e.g. \"payments/refunds\"). Use to explore code within a domain boundary. For the full domain taxonomy use get_domain_map instead. Read-only. Returns JSON: { domain, symbols: [{ symbol_id, name, file, source }], relatedDomains }.","input_schema":{"type":"object","properties":{"domain":{"type":"string","minLength":1,"maxLength":256,"description":"Domain name (e.g. \"payments\" or \"payments/refunds\")"},"include_related":{"description":"Include symbols from related domains (default false)","type":"boolean"},"token_budget":{"description":"Token budget for source context (default 4000)","type":"integer","minimum":500,"maximum":16000}},"required":["domain"]}},{"name":"get_cross_domain_deps","description":"Show which business domains depend on which. Based on edges between symbols in different domains. Use to understand domain coupling. Read-only. Returns JSON: { dependencies: [{ from, to, edgeCount }] }.","input_schema":{"type":"object","properties":{"domain":{"description":"Focus on a specific domain (default: all)","type":"string","maxLength":256}}}},{"name":"graph_query","description":"Trace how named symbols relate in the dependency graph → returns subgraph + Mermaid diagram. Input is NATURAL LANGUAGE only — NOT SQL. Must contain symbol/class names (e.g. \"How does AuthService reach Database?\", \"What depends on UserModel?\", \"trace the flow of LoginHandler\"). SQL-shaped input (SELECT/FROM/WHERE/JOIN…) is rejected with VALIDATION_ERROR — there is no SQL endpoint for the index. Weakly-grounded anchors (single-word collisions with many symbols) are dropped via god-name filter. Use for ad-hoc graph exploration. For structured call graph use get_call_graph instead. Read-only. Returns JSON: { nodes, edges, mermaid, truncated? }.","input_schema":{"type":"object","properties":{"query":{"type":"string","minLength":1,"maxLength":500,"description":"Natural-language question about code relationships. SQL is not accepted — use symbol names, e.g. \"what depends on UserModel\"."},"depth":{"description":"Max traversal depth (default 3)","type":"integer","minimum":1,"maximum":6},"max_nodes":{"description":"Max nodes in result graph (default 100)","type":"integer","minimum":1,"maximum":200}},"required":["query"]}},{"name":"traverse_graph","description":"Walk the dependency graph from a starting symbol or file using BFS/DFS, with a hard token budget on the response. Use when you want a structured \"what reaches this from N hops away?\" answer without committing to the call-graph or impact-radius shape. Read-only. Returns JSON: { start, direction, nodes: [{ id, kind, name, depth, edge_type, in_degree }], total_visited, truncated_by_depth, truncated_by_nodes, truncated_by_budget }.","input_schema":{"type":"object","properties":{"start_symbol_id":{"description":"Symbol ID to start from. Mutually exclusive with start_file_path.","type":"string","maxLength":512},"start_file_path":{"description":"File path to start from. Mutually exclusive with start_symbol_id.","type":"string","maxLength":512},"direction":{"description":"Direction of traversal (default outgoing — follow what the start node points to).","type":"string","enum":["outgoing","incoming","both"]},"max_depth":{"description":"Maximum BFS depth (default 3).","type":"integer","minimum":1,"maximum":15},"max_nodes":{"description":"Maximum nodes to visit (default 100).","type":"integer","minimum":1,"maximum":2000},"edge_types":{"description":"Restrict the walk to these edge types (default: all).","type":"array","items":{"type":"string"}},"token_budget":{"description":"Approximate token cap on the response (default 4000).","type":"integer","minimum":200,"maximum":50000}}}},{"name":"get_dataflow","description":"Intra-function dataflow analysis: track how each parameter flows through the function body — into which calls, where it gets mutated, and what is returned. Phase 1: single function scope. Use to understand data transformations within a function. For security-focused data flow use taint_analysis instead. Read-only. Returns JSON: { symbol_id, params: [{ name, flows: [{ target, mutated }] }], returnPaths }.","input_schema":{"type":"object","properties":{"symbol_id":{"description":"Symbol ID of the function/method to analyze","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name of the function/method","type":"string","maxLength":512},"direction":{"description":"Analysis direction (default both)","type":"string","enum":["forward","backward","both"]},"depth":{"description":"Max analysis depth for chained calls (default 3)","type":"integer","minimum":1,"maximum":5}}}},{"name":"snapshot_graph","description":"Capture the current graph shape (file/symbol counts, edges by type, top in-degree files, communities, exported symbols) under a named label. Use as a checkpoint before/after a refactor; later compare with diff_graph_snapshots. Mutates a single graph_snapshots row; idempotent (re-stamps if name exists). Returns JSON: { id, name, captured_at, summary }.","input_schema":{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":128,"description":"Stable label for the snapshot, e.g. \"before-refactor\" or \"v1.2.0\"."}},"required":["name"]}},{"name":"list_graph_snapshots","description":"List previously captured graph snapshots, most recent first. Each entry includes its summary so you can inspect counts without diffing. Read-only. Returns JSON: { snapshots: [{ id, name, captured_at, summary }], total }.","input_schema":{"type":"object","properties":{}}},{"name":"diff_graph_snapshots","description":"Compare two named graph snapshots and report deltas in counts, communities, and top in-degree files. Use to track graph evolution over time without git as the axis (e.g. before/after a refactor, week-over-week health). Read-only. Returns JSON: { base, head, files, symbols, symbols_by_kind, edges_by_type, exported_symbols, communities, top_files }.","input_schema":{"type":"object","properties":{"base":{"type":"string","minLength":1,"maxLength":128,"description":"Snapshot name to compare from."},"head":{"type":"string","minLength":1,"maxLength":128,"description":"Snapshot name to compare to."}},"required":["base","head"]}},{"name":"get_graph_timeline","description":"Graph-evolution timeline: samples evenly-spaced historical commits (via git log) and reports file-count + commit churn per period, with a short narrative diff marker. Symbol/edge counts reflect the current HEAD only, not reconstructed per historical commit. For point-in-time named checkpoints use snapshot_graph + diff_graph_snapshots instead. Requires git. Read-only. Returns JSON: { since_days, granularity, periods: [{ period, commit, date, file_count, commits_in_period, files_changed, insertions, deletions, narrative }], current: { files, symbols, edges_by_type }, _tier, _methodology }.","input_schema":{"type":"object","properties":{"since_days":{"description":"Git history window in days (default: 90)","type":"integer","minimum":1,"maximum":3650},"granularity":{"description":"Bucket size for periods (default: monthly)","type":"string","enum":["daily","weekly","monthly"]},"max_periods":{"description":"Cap on number of periods returned, most recent kept (default: 24)","type":"integer","minimum":1,"maximum":100}}}},{"name":"export_graph","description":"Export the dependency graph in formats external tools understand. Supports GraphML (Gephi/yEd/NetworkX), Cypher (Neo4j import script), and Obsidian (markdown vault with [[wikilinks]]). Use to crunch the graph in tools that already exist — Cypher queries, betweenness-centrality in NetworkX, vault navigation. For interactive HTML use visualize_graph; for Mermaid/DOT diagrams use get_dependency_diagram. Read-only. Returns JSON: { format, content, node_count, edge_count }.","input_schema":{"type":"object","properties":{"format":{"type":"string","enum":["graphml","cypher","obsidian"],"description":"Export format. graphml=Gephi/yEd, cypher=Neo4j, obsidian=markdown vault."},"max_nodes":{"description":"Cap on exported nodes (default 5000). Beyond ~50k Gephi struggles.","type":"integer","minimum":1,"maximum":50000}},"required":["format"]}},{"name":"visualize_graph","description":"Open interactive HTML graph in browser showing file/symbol dependencies. Supports force/hierarchical/radial layouts, community coloring. Use granularity=symbol to see individual functions/classes/methods as nodes instead of files. Writes an HTML file to disk. For static Mermaid/DOT output use get_dependency_diagram instead. Returns JSON: { outputPath, nodes, edges }.","input_schema":{"type":"object","properties":{"scope":{"type":"string","minLength":1,"maxLength":512,"description":"Scope: file path, directory (e.g. \"src/\"), or \"project\""},"depth":{"description":"Max hops from scope (default 2)","type":"integer","minimum":1,"maximum":5},"layout":{"description":"Graph layout algorithm (default force)","type":"string","enum":["force","hierarchical","radial"]},"color_by":{"description":"Node coloring strategy (default community)","type":"string","enum":["community","language","framework_role"]},"include_edges":{"description":"Filter edge types (default: all)","type":"array","items":{"type":"string"}},"output":{"description":"Output file path (default: /tmp/trace-mcp-graph.html)","type":"string","maxLength":512},"hide_isolated":{"description":"Hide nodes with no edges (default: true — removes disconnected ring)","type":"boolean"},"granularity":{"description":"Node granularity: file (default) or symbol (functions/classes/methods)","type":"string","enum":["file","symbol"]},"symbol_kinds":{"description":"Filter symbol kinds when granularity=symbol (e.g. [\"function\",\"class\",\"method\"])","type":"array","items":{"type":"string"}},"max_files":{"description":"Max seed files for file-level graph (default 10000)","type":"integer","minimum":1,"maximum":100000},"max_nodes":{"description":"Max viz nodes for symbol-level graph (default 100000)","type":"integer","minimum":1,"maximum":100000},"include_bottlenecks":{"description":"Annotate edges with bottleneckScore/isBridge and nodes with isArticulation (file granularity only). Default false.","type":"boolean"}},"required":["scope"]}},{"name":"get_dependency_diagram","description":"Render dependency diagram for a file/directory path as Mermaid or DOT. Input: a path like \"src/tools/\" — not a question. Trims to max_nodes most important nodes. Read-only. For interactive HTML visualization use visualize_graph instead. Returns JSON: { format, diagram, nodes, edges }.","input_schema":{"type":"object","properties":{"scope":{"type":"string","minLength":1,"maxLength":512,"description":"Scope: file path, directory, or \"project\""},"depth":{"description":"Max hops from scope (default 2)","type":"integer","minimum":1,"maximum":5},"max_nodes":{"description":"Max nodes in diagram (default 30)","type":"integer","minimum":1,"maximum":100},"format":{"description":"Output format (default mermaid)","type":"string","enum":["mermaid","dot"]}},"required":["scope"]}},{"name":"search_text","description":"Full-text search across indexed files: regex, glob and language filters. Use for comments, TODOs, config values, errors — anything not a symbol; use search for symbols. Skips .env secrets. Read-only. `grouping: \"flat\"` returns ungrouped matches.","input_schema":{"type":"object","properties":{"query":{"type":"string","minLength":1,"maxLength":1000,"description":"Search string or regex pattern"},"is_regex":{"description":"Treat query as regex (default false)","type":"boolean"},"file_pattern":{"description":"Glob filter, e.g. \"src/**/*.ts\"","type":"string","maxLength":512},"language":{"description":"Filter by language (e.g. \"typescript\", \"python\")","type":"string","maxLength":64},"max_results":{"description":"Max matches to return (default 50)","type":"integer","minimum":1,"maximum":200},"context_lines":{"description":"Lines of context before/after each match (default 0 — set higher if you need surrounding code)","type":"integer","minimum":0,"maximum":10},"case_sensitive":{"description":"Case-sensitive search (default false)","type":"boolean"},"timeout_ms":{"description":"Wall-clock budget in ms — caps a catastrophic-backtracking regex. Default 2000; 0 disables.","type":"integer","minimum":0,"maximum":30000},"grouping":{"default":"by_file","description":"Payload shape. \"by_file\" (default) groups hits per file, so a long path is paid once; \"flat\" is a single matches[] array.","type":"string","enum":["flat","by_file"]}},"required":["query"]}},{"name":"predict_bugs","description":"Heuristic bug-risk triage: ranks files by git churn, fix-commit ratio, complexity, coupling, PageRank, and author count — a prioritization heuristic, NOT a validated predictor (calibration notes in the response's _methodology field). Cached 1h; refresh=true to recompute. Requires git. Use to prioritize where to look, not to certify a file as buggy. For complexity+churn only use get_risk_hotspots, for one file's trend over time get_file_health_timeline. Read-only. Returns JSON: { predictions: [{ file, score, risk, confidence_level, signals }], total }.","input_schema":{"type":"object","properties":{"limit":{"description":"Max results (default: 50)","type":"integer","minimum":1,"maximum":200},"min_score":{"description":"Min bug probability score to include (default: 0)","type":"number","minimum":0,"maximum":1},"file_pattern":{"description":"Filter files containing this substring","type":"string","maxLength":256},"refresh":{"description":"Force recomputation (default: false)","type":"boolean"}}}},{"name":"detect_drift","description":"Detect architectural drift: cross-module co-change anomalies (files in different modules that always change together) and shotgun surgery patterns (commits touching 3+ modules). Requires git. Use to identify hidden coupling across modules. For file-pair co-changes use get_co_changes instead. Read-only. Returns JSON: { anomalies, shotgunSurgery, total }.","input_schema":{"type":"object","properties":{"since_days":{"description":"Analyze commits from last N days (default: 180)","type":"integer","minimum":1,"maximum":9007199254740991},"min_confidence":{"description":"Min Jaccard confidence for co-change anomalies (default: 0.3)","type":"number","minimum":0,"maximum":1}}}},{"name":"get_tech_debt","description":"Per-module tech debt score (A–F grade) combining: complexity, coupling instability, test coverage gaps, and git churn. Includes actionable recommendations. Use for architecture review and prioritizing cleanup. Read-only. Returns JSON: { modules: [{ module, grade, score, factors, recommendations }] }.","input_schema":{"type":"object","properties":{"module":{"description":"Focus on a specific module path (e.g. \"src/tools\")","type":"string","maxLength":256},"refresh":{"description":"Force recomputation (default: false)","type":"boolean"}}}},{"name":"assess_change_risk","description":"Before modifying a file or symbol, predict risk level (low/medium/high/critical) with contributing factors and recommended mitigations. Combines blast radius, complexity, git churn, test coverage, and coupling. Use as a quick risk check. For full impact report with affected tests and dependents use get_change_impact instead. Read-only. Returns JSON: { risk, level, factors: [{ name, value }], mitigations }.","input_schema":{"type":"object","properties":{"file_path":{"description":"File path to assess","type":"string","maxLength":512},"symbol_id":{"description":"Symbol ID to assess","type":"string","maxLength":512}}}},{"name":"get_health_trends","description":"Time-series health metrics for a file or module: bug score, complexity, coupling, churn over time. Populated by predict_bugs runs. Use to track if a module is improving or degrading. Read-only. Returns JSON: { dataPoints: [{ date, bugScore, complexity, coupling, churn }] }.","input_schema":{"type":"object","properties":{"file_path":{"description":"File path to check","type":"string","maxLength":512},"module":{"description":"Module path prefix to check","type":"string","maxLength":256},"limit":{"description":"Max data points (default: 50)","type":"integer","minimum":1,"maximum":100}}}},{"name":"get_file_health_timeline","description":"Aggregates get_complexity_trend, get_coupling_trend, and get_git_churn into one per-file time series: complexity, coupling, and a lightweight risk_score per historical snapshot, plus a whole-window churn summary. Answers \"is this file getting healthier or worse\" in one call. For cross-file bug-risk ranking use predict_bugs instead. Requires git. Read-only. Returns JSON: { file, current, historical: [{ date, commit, max_cyclomatic, avg_cyclomatic, ca, ce, instability, risk_score }], churn, trend }.","input_schema":{"type":"object","properties":{"file_path":{"type":"string","minLength":1,"maxLength":512,"description":"File path to analyze"},"since_days":{"description":"Git history window in days (default: 90)","type":"integer","minimum":1,"maximum":3650},"snapshots":{"description":"Number of historical snapshots to sample (default: 6)","type":"integer","minimum":2,"maximum":20}},"required":["file_path"]}},{"name":"get_workspace_map","description":"List all detected monorepo workspaces with file counts, symbol counts, and languages. Returns dependency graph between workspaces showing cross-workspace imports. Use for monorepo structure overview. For impact of changes on other workspaces use get_cross_workspace_impact instead. Read-only. Returns JSON: { workspaces: [{ name, files, symbols, languages }], dependencies }.","input_schema":{"type":"object","properties":{"include_dependencies":{"description":"Include cross-workspace dependency graph (default: true)","type":"boolean"}}}},{"name":"get_cross_workspace_impact","description":"Show which workspaces are affected by changes in a given workspace. Lists all cross-workspace edges, affected symbols, and the public API surface consumed by other workspaces. Use before modifying shared code in a monorepo. Read-only. Returns JSON: { workspace, public_api, consumed_by, depends_on, cross_workspace_edges }.","input_schema":{"type":"object","properties":{"workspace":{"type":"string","maxLength":256,"description":"Workspace name to analyze"}},"required":["workspace"]}}]"####;
