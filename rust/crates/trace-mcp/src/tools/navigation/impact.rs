// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_change_impact` — reverse-dependency blast radius with risk scoring,
//! breaking changes, affected tests, co-change couplings, churn, compact
//! observation paging and bundle recall.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use trace_core::{Result, SymbolRow, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common::{self, clamp01, round2, run_git, strip_nulls};
use super::resolve;
use super::store::{self, NavEdge};

pub const GET_CHANGE_IMPACT_DESCRIPTION: &str = "Full change impact report: risk score + mitigations, breaking change detection, enriched dependents (complexity, coverage, exports), module groups, affected tests, co-change hidden couplings. Pass symbol_ids to scope to changed symbols. Use before modifying code. For a quick risk score alone use assess_change_risk; for who-calls-what use get_call_graph. compact pages results; bundle recalls. Read-only. Returns JSON: { risk, dependents, affectedTests, breakingChanges, totalAffected }.";

const MAX_AFFECTED_TEST_FILES: usize = 25;
const MAX_MODULE_FILES: usize = 15;
const MAX_EMITTED_DEPENDENTS: usize = 25;
const MAX_SYMBOLS_PER_DEPENDENT: usize = 4;
const OBSERVATION_THRESHOLD_BYTES: usize = 10 * 1024;
const OBSERVATION_FIRST_PAGE_ITEMS: usize = 25;
const OBSERVATION_RECALL_MAX_ITEMS: usize = 500;

const CHANGE_IMPACT_METHODOLOGY: &str = "{\"algorithm\":\"reverse_dependency_graph_bfs\",\"signals\":[\"static import/export edges from the dependency graph\",\"co-change pairs from git history (temporal coupling)\",\"breaking-change detection via exported-symbol comparison\"],\"confidence_formula\":\"medium — BFS over reverse dependency edges gives the static blast radius; co-change couplings add hidden runtime coupling. Dynamic requires/imports and runtime DI bindings are not traced.\",\"limitations\":[\"dynamic require() / import() calls not resolved\",\"runtime dependency injection bindings not traversed\",\"transitive depth capped — very deep chains may be truncated\",\"co-change signal requires git history; absent in fresh repos\"]}";

const HERITAGE_EDGE_TYPES: &[&str] = &[
    "ts_extends",
    "ts_implements",
    "extends",
    "implements",
    "py_inherits",
];

pub struct GetChangeImpactTool;

impl Tool for GetChangeImpactTool {
    fn name(&self) -> &'static str {
        "get_change_impact"
    }

    fn description(&self) -> &'static str {
        GET_CHANGE_IMPACT_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "file_path": {
                    "description": "Relative file path to analyze",
                    "type": "string",
                    "maxLength": 512
                },
                "symbol_id": {
                    "description": "Symbol ID to analyze",
                    "type": "string",
                    "maxLength": 512
                },
                "fqn": {
                    "description": "Fully qualified name to analyze (alternative to symbol_id)",
                    "type": "string",
                    "maxLength": 512
                },
                "symbol_ids": {
                    "description": "Diff-aware: only analyze impact of these specific symbols (e.g. from get_changed_symbols)",
                    "maxItems": 50,
                    "type": "array",
                    "items": { "type": "string", "maxLength": 512 }
                },
                "decorator_filter": {
                    "description": "Filter dependents to only those with this decorator/annotation/attribute (e.g. \"Route\", \"Transactional\", \"csrf_protect\")",
                    "type": "string",
                    "maxLength": 256
                },
                "depth": {
                    "description": "Max traversal depth (default 3)",
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 20
                },
                "max_dependents": {
                    "description": "Cap on returned dependents (default 200)",
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 5000
                },
                "compact": {
                    "description": "Paged recall (opt-in).",
                    "type": "boolean"
                },
                "bundle": {
                    "description": "Handle; @N = page N.",
                    "type": "string"
                }
            }
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let file_path = common::optional_nonempty_str(args, "file_path", 512)?;
        let symbol_id = common::optional_nonempty_str(args, "symbol_id", 512)?;
        let fqn_raw = common::optional_str_raw(args, "fqn", 512)?;
        let fqn = fqn_raw.clone().filter(|s| !s.is_empty());
        let symbol_ids = common::optional_string_array(args, "symbol_ids", 50, 512)?;
        let decorator_filter =
            common::optional_str_raw(args, "decorator_filter", 256)?.filter(|s| !s.is_empty());
        let depth_limit = common::optional_int(args, "depth", 1, 20)?.unwrap_or(3);
        let max_dependents = common::optional_int(args, "max_dependents", 1, 5000)?.unwrap_or(200);
        let compact = common::optional_bool(args, "compact")?.unwrap_or(false);
        let bundle = common::optional_str_raw(args, "bundle", 100_000)?.filter(|s| !s.is_empty());

        let conn = ctx.store.connection();

        if let Some(bundle) = bundle {
            let (id, offset) = parse_bundle_handle(&bundle)?;
            let page = recall_observation(&id, offset, OBSERVATION_FIRST_PAGE_ITEMS)?;
            let has_deps = !page.items.is_empty();
            let payload = json!({
                "bundle": id,
                "dependents": page.items,
                "bundle_offset": page.offset,
                "next_offset": page.next_offset,
                "eof": page.eof,
                "total_dependents": page.total,
                "_hints": common::change_impact_hints(has_deps),
            });
            return Ok(strip_nulls(payload));
        }

        if let Some(fp) = &file_path {
            if !resolve::path_is_confined(fp, &ctx.project_root) {
                return Err(TraceError::InvalidInput(format!(
                    "Path traversal detected: {fp}"
                )));
            }
        }

        let opts = ImpactOptions {
            file_path: file_path.clone(),
            symbol_id: symbol_id.clone(),
            fqn: fqn.clone(),
            symbol_ids: symbol_ids.clone(),
            decorator_filter: decorator_filter.clone(),
            depth: depth_limit,
            max_dependents: max_dependents as usize,
            emit_all_dependents: compact,
        };
        let mut payload = compute_change_impact(conn, &ctx.project_root, &opts)?;

        let total_affected = payload
            .get("totalAffected")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let risk_level = payload
            .get("risk")
            .and_then(|r| r.get("level"))
            .and_then(Value::as_str)
            .unwrap_or("low")
            .to_string();
        if total_affected == 0 || risk_level == "high" || risk_level == "critical" {
            let methodology: Value =
                serde_json::from_str(CHANGE_IMPACT_METHODOLOGY).unwrap_or(Value::Null);
            if let Value::Object(map) = &mut payload {
                map.insert("_methodology".into(), methodology);
            }
        }

        if compact && total_affected > 0 {
            let dependents = payload
                .get("dependents")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let dependents_json = serde_json::to_string(&Value::Array(dependents.clone()))
                .unwrap_or_else(|_| "[]".to_string());
            if should_archive_observation(dependents.len(), dependents_json.len()) {
                let query_key = if let Some(s) = &symbol_id {
                    s.clone()
                } else if let Some(f) = &fqn_raw {
                    f.clone()
                } else if let Some(p) = &file_path {
                    p.clone()
                } else if let Some(ids) = &symbol_ids {
                    ids.join(",")
                } else {
                    "unknown".to_string()
                };
                if let Ok(stored) = store_observation("get_change_impact", &query_key, &dependents)
                {
                    let page: Vec<Value> = dependents
                        .iter()
                        .take(OBSERVATION_FIRST_PAGE_ITEMS)
                        .cloned()
                        .collect();
                    let next_offset = page.len();
                    let eof = next_offset >= dependents.len();
                    if let Value::Object(map) = &mut payload {
                        map.insert("dependents".into(), Value::Array(page));
                        map.insert(
                            "observation".into(),
                            json!({
                                "id": stored.id,
                                "tool": "get_change_impact",
                                "total_dependents": stored.total_items,
                                "next_offset": next_offset,
                                "eof": eof,
                                "recall": "Large result archived locally. Recall page N with get_change_impact {\"bundle\": \"<id>@N\"}.",
                            }),
                        );
                    }
                }
            }
        }

        if total_affected == 0 {
            let target_path = payload
                .get("target")
                .and_then(|t| t.get("path"))
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(target_path) = target_path {
                if let Some(note) =
                    build_empty_result_note(conn, &ctx.project_root, Some(&target_path))?
                {
                    if let Value::Object(map) = &mut payload {
                        map.insert("empty_result_note".into(), json!(note));
                    }
                }
            }
        }

        let has_dependents = payload
            .get("dependents")
            .and_then(Value::as_array)
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        if let Value::Object(map) = &mut payload {
            map.insert("_hints".into(), common::change_impact_hints(has_dependents));
        }
        Ok(strip_nulls(payload))
    }
}

struct ImpactOptions {
    file_path: Option<String>,
    symbol_id: Option<String>,
    fqn: Option<String>,
    symbol_ids: Option<Vec<String>>,
    decorator_filter: Option<String>,
    depth: i64,
    max_dependents: usize,
    emit_all_dependents: bool,
}

#[derive(Clone)]
struct DependentSymbol {
    symbol_id: String,
    symbol_name: String,
    symbol_kind: String,
    resolution_tier: String,
    complexity: Option<i64>,
    is_exported: Option<bool>,
    has_test_reach: Option<bool>,
}

#[derive(Clone)]
struct EnrichedDependent {
    path: String,
    edge_types: Vec<String>,
    depth: i64,
    has_tests: Option<bool>,
    symbols: Vec<DependentSymbol>,
}

impl EnrichedDependent {
    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("path".into(), json!(self.path));
        m.insert("edgeTypes".into(), json!(self.edge_types));
        m.insert("depth".into(), json!(self.depth));
        if let Some(t) = self.has_tests {
            m.insert("hasTests".into(), json!(t));
        }
        if !self.symbols.is_empty() {
            let symbols: Vec<Value> = self
                .symbols
                .iter()
                .map(|s| {
                    let mut sm = Map::new();
                    sm.insert("symbolId".into(), json!(s.symbol_id));
                    sm.insert("symbolName".into(), json!(s.symbol_name));
                    sm.insert("symbolKind".into(), json!(s.symbol_kind));
                    sm.insert("resolutionTier".into(), json!(s.resolution_tier));
                    if let Some(c) = s.complexity {
                        sm.insert("complexity".into(), json!(c));
                    }
                    if let Some(e) = s.is_exported {
                        sm.insert("isExported".into(), json!(e));
                    }
                    if let Some(r) = s.has_test_reach {
                        sm.insert("hasTestReach".into(), json!(r));
                    }
                    Value::Object(sm)
                })
                .collect();
            m.insert("symbols".into(), Value::Array(symbols));
        }
        Value::Object(m)
    }

    fn weight(&self) -> f64 {
        let mut w = 0.0;
        for s in &self.symbols {
            if s.is_exported == Some(true) {
                w += 2.0;
            }
            w += s.complexity.unwrap_or(0).min(30) as f64 / 10.0;
        }
        if self.has_tests == Some(false) {
            w += 0.5;
        }
        w
    }
}

#[derive(Clone)]
struct RawDependent {
    path: String,
    symbol_id: Option<String>,
    symbol_name: Option<String>,
    symbol_kind: Option<String>,
    edge_type: String,
    resolution_tier: String,
    depth: i64,
    complexity: Option<i64>,
    has_tests: Option<bool>,
    has_test_reach: Option<bool>,
    is_exported: Option<bool>,
    decorators: Option<Vec<String>>,
}

fn empty_resolution_tiers() -> Value {
    json!({
        "scip_resolved": 0,
        "lsp_resolved": 0,
        "ast_resolved": 0,
        "ast_inferred": 0,
        "text_matched": 0,
    })
}

fn infer_resolution(edge: &NavEdge) -> String {
    if let Some(tier) = edge.resolution_tier.as_deref() {
        if matches!(
            tier,
            "scip_resolved" | "lsp_resolved" | "ast_resolved" | "ast_inferred" | "text_matched"
        ) {
            return tier.to_string();
        }
    }
    if edge.resolved == 0 {
        return "text_matched".to_string();
    }
    if edge.edge_type_name == "imports" || edge.edge_type_name == "esm_imports" {
        return "ast_inferred".to_string();
    }
    "ast_resolved".to_string()
}

fn compute_change_impact(conn: &Connection, root: &Path, opts: &ImpactOptions) -> Result<Value> {
    let mut start_node_ids: Vec<i64> = Vec::new();
    let target_path: String;
    let mut target_symbol_id: Option<String> = None;
    let mut target_symbol_name: Option<String> = None;
    let mut target_kind: Option<String> = None;
    let mut scoped_to_symbols: Option<Vec<String>> = None;

    let start_push = |node: i64, ids: &mut Vec<i64>| {
        if !ids.contains(&node) {
            ids.push(node);
        }
    };

    if let Some(symbol_ids) = opts.symbol_ids.as_ref().filter(|v| !v.is_empty()) {
        scoped_to_symbols = Some(symbol_ids.clone());
        let mut first_sym: Option<SymbolRow> = None;
        let symbols_by_id = store::get_symbols_by_symbol_ids(conn, symbol_ids)?;
        for sid in symbol_ids {
            let Some(sym) = symbols_by_id.get(sid) else {
                continue;
            };
            if first_sym.is_none() {
                first_sym = Some(sym.clone());
            }
            let cha = get_cha_node_ids(conn, sym)?;
            if !cha.is_empty() {
                for node in cha {
                    start_push(node, &mut start_node_ids);
                }
            } else if let Some(node) = store::get_node_id(conn, "symbol", sym.id)? {
                start_push(node, &mut start_node_ids);
            }
        }
        let Some(first) = first_sym else {
            return Err(TraceError::NotFound(format!(
                "'{}' is not in the index",
                symbol_ids[0]
            )));
        };
        let file_path = store::get_file_by_id(conn, first.file_id)?
            .map(|f| f.path)
            .unwrap_or_else(|| "unknown".to_string());
        target_path = file_path;
        target_symbol_id = Some(first.symbol_id);
        target_symbol_name = Some(first.name);
        target_kind = Some(first.kind);
    } else if opts.symbol_id.is_some()
        || opts.fqn.as_deref().map(|s| !s.is_empty()).unwrap_or(false)
    {
        let resolved = resolve::resolve_symbol_input(
            conn,
            Some(root),
            opts.symbol_id.as_deref(),
            opts.fqn.as_deref(),
        )?;
        let Some(hit) = resolved else {
            let id = opts
                .symbol_id
                .clone()
                .or_else(|| opts.fqn.clone().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "unknown".to_string());
            return Err(TraceError::NotFound(format!("'{id}' is not in the index")));
        };
        let cha = get_cha_node_ids(conn, &hit.symbol)?;
        if !cha.is_empty() {
            for node in cha {
                start_push(node, &mut start_node_ids);
            }
        } else if let Some(node) = store::get_node_id(conn, "symbol", hit.symbol.id)? {
            start_push(node, &mut start_node_ids);
        }
        target_path = hit.file.path;
        target_symbol_id = Some(hit.symbol.symbol_id);
        target_symbol_name = Some(hit.symbol.name);
        target_kind = Some(hit.symbol.kind);
    } else if let Some(file_path) = opts.file_path.as_deref() {
        let Some(file) = store::get_file_exact(conn, file_path)?.into_iter().next() else {
            return Err(TraceError::NotFound(format!(
                "'{file_path}' is not in the index"
            )));
        };
        target_path = file.path;
        if let Some(node) = store::get_node_id(conn, "file", file.id)? {
            start_push(node, &mut start_node_ids);
        }
        let symbols = store::get_symbols_by_file_byte(conn, file.id)?;
        if let Some(primary) = symbols
            .iter()
            .find(|s| s.kind == "class")
            .or_else(|| symbols.first())
        {
            target_symbol_id = Some(primary.symbol_id.clone());
            target_symbol_name = Some(primary.name.clone());
            target_kind = Some(primary.kind.clone());
        }
        let symbol_node_map = {
            let symbol_ids: Vec<i64> = symbols.iter().map(|s| s.id).collect();
            store::get_node_ids_for_symbols(conn, &symbol_ids)?
        };
        for sym in &symbols {
            if let Some(node) = symbol_node_map.get(&sym.id) {
                start_push(*node, &mut start_node_ids);
            }
        }
    } else {
        return Err(TraceError::InvalidInput(
            "No file_path, symbol_id, fqn, or symbol_ids provided — specify at least one".into(),
        ));
    }

    let pennant = get_pennant_impact(
        conn,
        opts.symbol_id
            .as_deref()
            .or(opts.file_path.as_deref())
            .unwrap_or(""),
    )?;

    if start_node_ids.is_empty() {
        let mut target = Map::new();
        target.insert("path".into(), json!(target_path));
        if let Some(v) = &target_symbol_id {
            target.insert("symbolId".into(), json!(v));
        }
        if let Some(v) = &target_symbol_name {
            target.insert("symbolName".into(), json!(v));
        }
        if let Some(v) = &target_kind {
            target.insert("kind".into(), json!(v));
        }
        let mut result = Map::new();
        result.insert("target".into(), Value::Object(target));
        result.insert(
            "summary".into(),
            json!({
                "totalFiles": 0,
                "totalSymbols": 0,
                "maxDepth": 0,
                "crossBoundary": false,
                "publicApiAffected": 0,
                "untestedDependents": 0,
                "highComplexityDependents": 0,
                "sentence": "No dependents found.",
            }),
        );
        result.insert(
            "risk".into(),
            json!({
                "score": 0,
                "level": "low",
                "publicApiBreaking": false,
                "untestedRatio": 0,
                "maxComplexity": 0,
                "mitigations": [],
            }),
        );
        result.insert("dependents".into(), Value::Array(Vec::new()));
        result.insert("affectedTests".into(), json!({ "total": 0, "files": [] }));
        result.insert("totalAffected".into(), json!(0));
        result.insert("resolution_tiers".into(), empty_resolution_tiers());
        return Ok(Value::Object(result));
    }

    let tested_file_ids = store::tested_file_ids(conn)?;
    let tested_sym_names = store::tested_symbol_names(conn)?;

    let mut raw_deps: Vec<RawDependent> = Vec::new();
    let mut visited: HashSet<i64> = start_node_ids.iter().copied().collect();
    let mut frontier: Vec<i64> = start_node_ids.clone();

    for depth in 1..=opts.depth {
        if frontier.is_empty() || raw_deps.len() >= opts.max_dependents {
            break;
        }
        let all_edges = store::get_edges_for_nodes_batch(conn, &frontier)?;
        let frontier_set: HashSet<i64> = frontier.iter().copied().collect();
        let mut new_frontier: Vec<i64> = Vec::new();
        let mut source_ids: Vec<i64> = Vec::new();
        let mut edge_by_source: HashMap<i64, (String, String)> = HashMap::new();

        for ewp in all_edges {
            let edge = ewp.edge;
            if raw_deps.len() + source_ids.len() >= opts.max_dependents {
                break;
            }
            if !frontier_set.contains(&edge.target_node_id) {
                continue;
            }
            if edge.source_node_id == edge.target_node_id {
                continue;
            }
            let src = edge.source_node_id;
            if visited.contains(&src) {
                continue;
            }
            visited.insert(src);
            source_ids.push(src);
            let tier = infer_resolution(&edge);
            edge_by_source.insert(src, (edge.edge_type_name.clone(), tier));
            new_frontier.push(src);
        }
        if source_ids.is_empty() {
            break;
        }

        let refs_rows = store::get_node_refs_rows(conn, &source_ids)?;
        let refs: HashMap<i64, (String, i64)> = refs_rows
            .into_iter()
            .map(|r| (r.id, (r.node_type, r.ref_id)))
            .collect();
        let mut symbol_ids: Vec<i64> = Vec::new();
        let mut file_ids: Vec<i64> = Vec::new();
        for (node_type, ref_id) in refs.values() {
            if node_type == "symbol" {
                symbol_ids.push(*ref_id);
            } else if node_type == "file" {
                file_ids.push(*ref_id);
            }
        }
        let symbols: HashMap<i64, SymbolRow> = store::get_symbols_by_ids(conn, &symbol_ids)?
            .into_iter()
            .map(|s| (s.id, s))
            .collect();
        let mut all_file_ids: Vec<i64> = file_ids;
        all_file_ids.extend(symbols.values().map(|s| s.file_id));
        let unique_file_ids: Vec<i64> = all_file_ids
            .into_iter()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let file_map: HashMap<i64, trace_core::FileRow> =
            store::get_files_by_ids(conn, &unique_file_ids)?
                .into_iter()
                .map(|f| (f.id, f))
                .collect();

        for src_id in &source_ids {
            if raw_deps.len() >= opts.max_dependents {
                break;
            }
            let Some((node_type, ref_id)) = refs.get(src_id) else {
                continue;
            };
            let mut file_path: Option<String> = None;
            let mut symbol_id: Option<String> = None;
            let mut symbol_name: Option<String> = None;
            let mut symbol_kind: Option<String> = None;
            let mut complexity: Option<i64> = None;
            let mut is_exported: Option<bool> = None;
            let mut decorators: Option<Vec<String>> = None;
            let mut file_id: Option<i64> = None;

            if node_type == "symbol" {
                if let Some(sym) = symbols.get(ref_id) {
                    symbol_id = Some(sym.symbol_id.clone());
                    symbol_name = Some(sym.name.clone());
                    symbol_kind = Some(sym.kind.clone());
                    file_path = file_map.get(&sym.file_id).map(|f| f.path.clone());
                    file_id = Some(sym.file_id);
                    complexity = sym.cyclomatic;
                    if let Some(raw) = sym.metadata.as_deref() {
                        if let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(raw) {
                            is_exported = Some(
                                meta.get("exported")
                                    .map(|v| v == &json!(true) || v == &json!(1))
                                    .unwrap_or(false),
                            );
                            for key in ["decorators", "annotations", "attributes"] {
                                if let Some(Value::Array(arr)) = meta.get(key) {
                                    let decs: Vec<String> = arr
                                        .iter()
                                        .filter_map(|v| v.as_str().map(str::to_string))
                                        .collect();
                                    if !decs.is_empty() {
                                        decorators = Some(decs);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            } else if node_type == "file" {
                if let Some(f) = file_map.get(ref_id) {
                    file_path = Some(f.path.clone());
                    file_id = Some(f.id);
                }
            }

            if let Some(file_path) = file_path {
                let has_test_reach = match (file_id, symbol_name.as_deref()) {
                    (Some(fid), Some(sym_name)) if tested_file_ids.contains(&fid) => {
                        let sym_name = sym_name.to_lowercase();
                        Some(
                            tested_sym_names
                                .get(&fid)
                                .map(|names| names.contains(&sym_name))
                                .unwrap_or(false),
                        )
                    }
                    _ => None,
                };
                let (edge_type, resolution_tier) = edge_by_source
                    .get(src_id)
                    .cloned()
                    .unwrap_or_else(|| ("unknown".to_string(), "ast_resolved".to_string()));
                raw_deps.push(RawDependent {
                    path: file_path,
                    symbol_id,
                    symbol_name,
                    symbol_kind,
                    edge_type,
                    resolution_tier,
                    depth,
                    complexity,
                    has_tests: file_id.map(|fid| tested_file_ids.contains(&fid)),
                    has_test_reach,
                    is_exported,
                    decorators,
                });
            }
        }
        frontier = new_frontier;
    }

    let bfs_truncated = raw_deps.len() >= opts.max_dependents;

    let filtered_owned: Vec<RawDependent>;
    let filtered_deps: &[RawDependent] = match &opts.decorator_filter {
        Some(filter) => {
            let filter = filter.to_lowercase();
            filtered_owned = raw_deps
                .iter()
                .filter(|d| {
                    d.decorators
                        .as_ref()
                        .map(|decs| {
                            decs.iter().any(|dec| {
                                let dec = dec.to_lowercase();
                                dec == filter
                                    || dec.ends_with(&format!(".{filter}"))
                                    || dec.starts_with(&format!("{filter}("))
                            })
                        })
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            &filtered_owned
        }
        None => &raw_deps,
    };

    let dependents = deduplicate_by_file(filtered_deps);

    let mut by_edge_type: Vec<(String, i64)> = Vec::new();
    let mut by_depth: Vec<(i64, i64)> = Vec::new();
    for raw in filtered_deps {
        if let Some(entry) = by_edge_type.iter_mut().find(|(k, _)| *k == raw.edge_type) {
            entry.1 += 1;
        } else {
            by_edge_type.push((raw.edge_type.clone(), 1));
        }
        if let Some(entry) = by_depth.iter_mut().find(|(k, _)| *k == raw.depth) {
            entry.1 += 1;
        } else {
            by_depth.push((raw.depth, 1));
        }
    }

    let target_module = get_module(&target_path);
    let mut module_order: Vec<String> = Vec::new();
    let mut module_map: HashMap<String, ModuleAgg> = HashMap::new();
    let mut graph_files: HashSet<String> = HashSet::new();
    let mut cross_boundary = false;
    let mut public_api_affected = 0i64;
    let mut untested_dependents = 0i64;
    let mut high_complexity_dependents = 0i64;
    let mut max_complexity = 0i64;
    let mut max_depth_seen = 0i64;

    for dep in &dependents {
        let module = get_module(&dep.path);
        if module != target_module {
            cross_boundary = true;
        }
        let agg = module_map.entry(module.clone()).or_insert_with(|| {
            module_order.push(module.clone());
            ModuleAgg {
                files: Vec::new(),
                file_set: HashSet::new(),
                max_depth: 0,
                has_untested: false,
            }
        });
        if agg.file_set.insert(dep.path.clone()) {
            agg.files.push(dep.path.clone());
        }
        agg.max_depth = agg.max_depth.max(dep.depth);
        if dep.has_tests == Some(false) {
            agg.has_untested = true;
            untested_dependents += 1;
        }
        graph_files.insert(dep.path.clone());
        if dep.depth > max_depth_seen {
            max_depth_seen = dep.depth;
        }
        for sym in &dep.symbols {
            if sym.is_exported == Some(true) {
                public_api_affected += 1;
            }
            if sym.complexity.unwrap_or(0) > 15 {
                high_complexity_dependents += 1;
            }
            if sym.complexity.unwrap_or(0) > max_complexity {
                max_complexity = sym.complexity.unwrap_or(0);
            }
        }
    }

    let mut by_module: Vec<Value> = module_order
        .iter()
        .filter_map(|name| {
            let agg = module_map.get(name)?;
            Some(json!({
                "module": name,
                "count": agg.files.len(),
                "files": agg.files.iter().take(MAX_MODULE_FILES).cloned().collect::<Vec<_>>(),
                "maxDepth": agg.max_depth,
                "hasUntested": agg.has_untested,
            }))
        })
        .collect();
    by_module.sort_by(|a, b| {
        let ac = a.get("count").and_then(Value::as_i64).unwrap_or(0);
        let bc = b.get("count").and_then(Value::as_i64).unwrap_or(0);
        bc.cmp(&ac)
    });

    let dep_paths: Vec<String> = dependents.iter().take(50).map(|d| d.path.clone()).collect();
    let affected_tests = find_affected_tests(conn, &target_path, &dep_paths)?;

    graph_files.insert(target_path.clone());
    let co_change_all: Vec<(String, f64)> =
        store::get_co_changes(conn, &target_path).unwrap_or_default();
    let co_change_hidden: Vec<Value> = co_change_all
        .iter()
        .filter(|(file, _)| !graph_files.contains(file))
        .map(|(file, confidence)| {
            json!({
                "file": file,
                "confidence": common::num(round2(*confidence)),
                "inGraph": false,
            })
        })
        .collect();

    let target_file = store::get_file_exact(conn, &target_path)?;
    let target_has_tests = target_file
        .as_ref()
        .map(|f| tested_file_ids.contains(&f.id))
        .unwrap_or(false);

    let churn_commits = get_file_churn(root, &target_path, 180);

    let total_files = dependents.len().max(1) as f64;
    let untested_ratio = round2(untested_dependents as f64 / total_files);
    let blast_score = clamp01(dependents.len() as f64, 50.0);
    let complexity_score = clamp01(max_complexity as f64, 20.0);
    let test_gap_score = if target_has_tests { 0.0 } else { 0.8 };
    let churn_score = clamp01(churn_commits as f64, 30.0);
    let public_api_score = if public_api_affected > 0 { 0.3 } else { 0.0 };
    let risk_score = round2(
        0.3 * blast_score
            + 0.2 * complexity_score
            + 0.2 * test_gap_score
            + 0.15 * churn_score
            + 0.15 * public_api_score,
    );
    let risk_level = if risk_score >= 0.75 {
        "critical"
    } else if risk_score >= 0.5 {
        "high"
    } else if risk_score >= 0.25 {
        "medium"
    } else {
        "low"
    };

    let mut mitigations: Vec<String> = Vec::new();
    if !target_has_tests {
        mitigations.push("Add test coverage for the target before modifying".into());
    }
    if blast_score > 0.5 {
        mitigations.push(format!(
            "High blast radius ({} files) — consider incremental rollout",
            dependents.len()
        ));
    }
    if complexity_score > 0.7 {
        mitigations.push("High complexity in dependents — review carefully for regressions".into());
    }
    if untested_ratio > 0.5 {
        mitigations.push(format!(
            "{untested_dependents}/{total_files} dependents lack tests — add integration tests"
        ));
    }
    if public_api_affected > 0 {
        mitigations.push(format!(
            "{public_api_affected} public API symbol(s) affected — check for breaking changes"
        ));
    }
    if churn_commits > 15 {
        mitigations.push(format!(
            "High churn ({churn_commits} commits/180d) — review recent history"
        ));
    }
    if !co_change_hidden.is_empty() {
        let names: Vec<String> = co_change_hidden
            .iter()
            .take(3)
            .filter_map(|v| v.get("file").and_then(Value::as_str).map(str::to_string))
            .collect();
        mitigations.push(format!(
            "{} hidden coupling(s) via git history: {}",
            co_change_hidden.len(),
            names.join(", ")
        ));
    }

    let mod_count = by_module.len();
    let sym_count: usize = dependents.iter().map(|d| d.symbols.len()).sum();
    let affected_total = affected_tests
        .get("total")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!(
        "{} file(s) across {} module(s)",
        dependents.len(),
        mod_count
    ));
    if public_api_affected > 0 {
        parts.push(format!("{public_api_affected} public API"));
    }
    if untested_dependents > 0 {
        parts.push(format!("{untested_dependents} untested"));
    }
    if high_complexity_dependents > 0 {
        parts.push(format!("{high_complexity_dependents} high-complexity"));
    }
    if affected_total > 0 {
        parts.push(format!("{affected_total} test(s) to run"));
    }
    if !co_change_hidden.is_empty() {
        parts.push(format!("{} hidden coupling(s)", co_change_hidden.len()));
    }

    let sentence = format!(
        "Impact: {}.{}",
        parts.join(", "),
        if risk_level != "low" {
            format!(" Risk: {risk_level}.")
        } else {
            String::new()
        }
    );
    let mut summary_sentence = sentence;

    let breaking_changes =
        detect_breaking_changes(conn, &target_path, scoped_to_symbols.as_deref())?;
    if !breaking_changes.is_empty() {
        let total_consumers: i64 = breaking_changes
            .iter()
            .map(|b| b.get("consumers").and_then(Value::as_i64).unwrap_or(0))
            .sum();
        mitigations.push(format!(
            "{} exported symbol(s) with {} consumer(s) — signature change = breaking",
            breaking_changes.len(),
            total_consumers
        ));
        parts.push(format!("{} breaking risk(s)", breaking_changes.len()));
        summary_sentence = format!(
            "Impact: {}.{}",
            parts.join(", "),
            if risk_level != "low" {
                format!(" Risk: {risk_level}.")
            } else {
                String::new()
            }
        );
    }

    let mut resolution_tiers = Map::new();
    for key in [
        "scip_resolved",
        "lsp_resolved",
        "ast_resolved",
        "ast_inferred",
        "text_matched",
    ] {
        resolution_tiers.insert(key.into(), json!(0));
    }
    for raw in &raw_deps {
        let current = resolution_tiers
            .get(&raw.resolution_tier)
            .and_then(Value::as_i64)
            .unwrap_or(0);
        resolution_tiers.insert(raw.resolution_tier.clone(), json!(current + 1));
    }

    // Emission cap.
    let total_affected = dependents.len();
    let mut truncated = bfs_truncated;
    let emit_dependents: Vec<EnrichedDependent> = if opts.emit_all_dependents {
        rank_dependents(dependents)
            .into_iter()
            .map(trim_dependent_symbols)
            .collect()
    } else {
        let ranked = rank_dependents(dependents);
        if total_affected > MAX_EMITTED_DEPENDENTS {
            truncated = true;
        }
        ranked
            .into_iter()
            .take(MAX_EMITTED_DEPENDENTS)
            .map(|d| {
                let before = d.symbols.len();
                let trimmed = trim_dependent_symbols(d);
                if trimmed.symbols.len() < before {
                    truncated = true;
                }
                trimmed
            })
            .collect()
    };
    if emit_dependents.len() < total_affected {
        truncated = true;
    }

    let mut result = Map::new();
    let mut target = Map::new();
    target.insert("path".into(), json!(target_path));
    if let Some(v) = &target_symbol_id {
        target.insert("symbolId".into(), json!(v));
    }
    if let Some(v) = &target_symbol_name {
        target.insert("symbolName".into(), json!(v));
    }
    if let Some(v) = &target_kind {
        target.insert("kind".into(), json!(v));
    }
    result.insert("target".into(), Value::Object(target));
    result.insert(
        "summary".into(),
        json!({
            "totalFiles": total_affected,
            "totalSymbols": sym_count,
            "maxDepth": max_depth_seen,
            "crossBoundary": cross_boundary,
            "publicApiAffected": public_api_affected,
            "untestedDependents": untested_dependents,
            "highComplexityDependents": high_complexity_dependents,
            "sentence": summary_sentence,
        }),
    );
    result.insert(
        "risk".into(),
        json!({
            "score": common::num(risk_score),
            "level": risk_level,
            "publicApiBreaking": public_api_affected > 0,
            "untestedRatio": common::num(untested_ratio),
            "maxComplexity": max_complexity,
            "mitigations": mitigations,
        }),
    );
    result.insert("affectedTests".into(), affected_tests);
    if !breaking_changes.is_empty() {
        result.insert("breakingChanges".into(), Value::Array(breaking_changes));
    }
    if !by_module.is_empty() {
        result.insert("byModule".into(), Value::Array(by_module));
    }
    if !by_edge_type.is_empty() {
        let mut map = Map::new();
        for (k, v) in by_edge_type {
            map.insert(k, json!(v));
        }
        result.insert("byEdgeType".into(), Value::Object(map));
    }
    if !by_depth.is_empty() {
        let mut map = Map::new();
        for (k, v) in by_depth {
            map.insert(k.to_string(), json!(v));
        }
        result.insert("byDepth".into(), Value::Object(map));
    }
    if !co_change_hidden.is_empty() {
        result.insert("coChangeHidden".into(), Value::Array(co_change_hidden));
    }
    result.insert(
        "dependents".into(),
        Value::Array(emit_dependents.iter().map(|d| d.to_json()).collect()),
    );
    result.insert("totalAffected".into(), json!(total_affected));
    result.insert("resolution_tiers".into(), Value::Object(resolution_tiers));
    if truncated {
        result.insert("truncated".into(), json!(true));
    }
    if let Some(p) = pennant {
        result.insert("pennant".into(), p);
    }
    if let Some(scoped) = scoped_to_symbols {
        result.insert("scopedToSymbols".into(), json!(scoped));
    }
    Ok(Value::Object(result))
}

struct ModuleAgg {
    files: Vec<String>,
    file_set: HashSet<String>,
    max_depth: i64,
    has_untested: bool,
}

fn get_module(file_path: &str) -> String {
    let parts: Vec<&str> = file_path.split('/').collect();
    if parts.len() <= 2 {
        parts.first().copied().unwrap_or("").to_string()
    } else {
        format!("{}/{}", parts[0], parts[1])
    }
}

fn deduplicate_by_file(raw_deps: &[RawDependent]) -> Vec<EnrichedDependent> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut result: Vec<EnrichedDependent> = Vec::new();
    for raw in raw_deps {
        let idx = match index.get(&raw.path) {
            Some(idx) => *idx,
            None => {
                let idx = result.len();
                index.insert(raw.path.clone(), idx);
                result.push(EnrichedDependent {
                    path: raw.path.clone(),
                    edge_types: Vec::new(),
                    depth: raw.depth,
                    has_tests: raw.has_tests,
                    symbols: Vec::new(),
                });
                idx
            }
        };
        let entry = &mut result[idx];
        if !entry.edge_types.contains(&raw.edge_type) {
            entry.edge_types.push(raw.edge_type.clone());
        }
        entry.depth = entry.depth.min(raw.depth);
        if raw.has_tests.is_some() {
            entry.has_tests = raw.has_tests;
        }
        if let (Some(symbol_id), Some(symbol_name), Some(symbol_kind)) =
            (&raw.symbol_id, &raw.symbol_name, &raw.symbol_kind)
        {
            if !entry.symbols.iter().any(|s| &s.symbol_id == symbol_id) {
                entry.symbols.push(DependentSymbol {
                    symbol_id: symbol_id.clone(),
                    symbol_name: symbol_name.clone(),
                    symbol_kind: symbol_kind.clone(),
                    resolution_tier: raw.resolution_tier.clone(),
                    complexity: raw.complexity,
                    is_exported: raw.is_exported,
                    has_test_reach: raw.has_test_reach,
                });
            }
        }
    }
    result.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.path.cmp(&b.path)));
    result
}

fn rank_dependents(deps: Vec<EnrichedDependent>) -> Vec<EnrichedDependent> {
    if deps.len() <= MAX_EMITTED_DEPENDENTS {
        return deps;
    }
    let mut sorted = deps;
    sorted.sort_by(|a, b| {
        a.depth.cmp(&b.depth).then_with(|| {
            b.weight()
                .partial_cmp(&a.weight())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
    sorted
}

fn trim_dependent_symbols(mut d: EnrichedDependent) -> EnrichedDependent {
    if d.symbols.len() > MAX_SYMBOLS_PER_DEPENDENT {
        d.symbols.truncate(MAX_SYMBOLS_PER_DEPENDENT);
    }
    d
}

fn find_affected_tests(
    conn: &Connection,
    target_path: &str,
    dependent_paths: &[String],
) -> Result<Value> {
    let mut all_paths = vec![target_path.to_string()];
    all_paths.extend(dependent_paths.iter().cloned());

    let mut first_file_by_path: HashMap<String, i64> = HashMap::new();
    for file in store::get_files_by_paths(conn, &all_paths)? {
        first_file_by_path.entry(file.path).or_insert(file.id);
    }
    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen_file_ids: HashSet<i64> = HashSet::new();
    for path in &all_paths {
        if let Some(id) = first_file_by_path.get(path) {
            if seen_file_ids.insert(*id) {
                file_ids.push(*id);
            }
        }
    }

    let symbols = store::get_symbols_by_file_ids(conn, &file_ids, false)?;
    let file_node_ids = store::get_node_ids_for_files(conn, &file_ids)?;
    let symbol_ids: Vec<i64> = symbols.iter().map(|s| s.id).collect();
    let symbol_node_ids = store::get_node_ids_for_symbols(conn, &symbol_ids)?;
    let mut target_node_ids: Vec<i64> = file_node_ids.values().copied().collect();
    target_node_ids.extend(symbol_node_ids.values().copied());
    target_node_ids.sort_unstable();
    target_node_ids.dedup();

    let source_node_ids = store::get_incoming_test_cover_sources(conn, &target_node_ids)?;
    let node_paths = store::get_node_file_paths(conn, &source_node_ids)?;
    let mut seen_order: Vec<String> = node_paths.into_values().collect();
    seen_order.sort();
    seen_order.dedup();
    let total = seen_order.len();
    let files: Vec<String> = seen_order
        .into_iter()
        .take(MAX_AFFECTED_TEST_FILES)
        .collect();
    Ok(json!({
        "total": total,
        "files": files,
        "truncated": total > MAX_AFFECTED_TEST_FILES,
    }))
}

fn detect_breaking_changes(
    conn: &Connection,
    target_path: &str,
    scoped: Option<&[String]>,
) -> Result<Vec<Value>> {
    let Some(file) = store::get_file_exact(conn, target_path)? else {
        return Ok(Vec::new());
    };
    let symbols = store::get_symbols_by_file_byte(conn, file.id)?;
    let mut exported_symbols = Vec::new();
    for sym in &symbols {
        let Some(raw) = sym.metadata.as_deref() else {
            continue;
        };
        let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        let exported = meta
            .get("exported")
            .map(|v| v == &json!(true) || v == &json!(1))
            .unwrap_or(false);
        if !exported {
            continue;
        }
        if let Some(scoped) = scoped {
            if !scoped.contains(&sym.symbol_id) {
                continue;
            }
        }
        exported_symbols.push(sym);
    }
    if exported_symbols.is_empty() {
        return Ok(Vec::new());
    }
    let symbol_ids: Vec<i64> = exported_symbols.iter().map(|s| s.id).collect();
    let node_map = store::get_node_ids_for_symbols(conn, &symbol_ids)?;
    let node_ids: Vec<i64> = node_map.values().copied().collect();
    let mut edges_by_node: HashMap<i64, Vec<NavEdge>> = HashMap::new();
    for edge in store::get_incoming_edges_batch(conn, &node_ids)? {
        if edge.edge_type_name == "test_covers" {
            continue;
        }
        edges_by_node
            .entry(edge.target_node_id)
            .or_default()
            .push(edge);
    }
    let mut source_set: HashSet<i64> = HashSet::new();
    for edges in edges_by_node.values() {
        for edge in edges {
            source_set.insert(edge.source_node_id);
        }
    }
    let source_ids: Vec<i64> = source_set.into_iter().collect();
    let node_paths = store::get_node_file_paths(conn, &source_ids)?;

    let mut breaking: Vec<(i64, Value)> = Vec::new();
    for sym in exported_symbols {
        let Some(node_id) = node_map.get(&sym.id) else {
            continue;
        };
        let mut consumer_files: Vec<String> = Vec::new();
        let mut consumer_set: HashSet<String> = HashSet::new();
        if let Some(edges) = edges_by_node.get(node_id) {
            for edge in edges {
                let Some(path) = node_paths.get(&edge.source_node_id) else {
                    continue;
                };
                if path != target_path && consumer_set.insert(path.clone()) {
                    consumer_files.push(path.clone());
                }
            }
        }
        if !consumer_files.is_empty() {
            let consumers = consumer_files.len() as i64;
            let value = json!({
                "symbolId": sym.symbol_id,
                "symbolName": sym.name,
                "kind": sym.kind,
                "consumers": consumers,
                "consumerFiles": consumer_files.iter().take(10).cloned().collect::<Vec<_>>(),
            });
            breaking.push((consumers, value));
        }
    }
    breaking.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok(breaking.into_iter().map(|(_, v)| v).collect())
}

fn get_cha_node_ids(conn: &Connection, symbol: &SymbolRow) -> Result<Vec<i64>> {
    if symbol.kind != "method" {
        return Ok(store::get_node_id(conn, "symbol", symbol.id)?
            .into_iter()
            .collect());
    }
    let Some(parent_id) = symbol.parent_id else {
        return Ok(store::get_node_id(conn, "symbol", symbol.id)?
            .into_iter()
            .collect());
    };
    let Some(parent) = store::get_symbol_by_id(conn, parent_id)? else {
        return Ok(store::get_node_id(conn, "symbol", symbol.id)?
            .into_iter()
            .collect());
    };
    if parent.kind != "class" && parent.kind != "interface" {
        return Ok(store::get_node_id(conn, "symbol", symbol.id)?
            .into_iter()
            .collect());
    }
    let mut results: Vec<i64> = Vec::new();
    if let Some(self_node) = store::get_node_id(conn, "symbol", symbol.id)? {
        results.push(self_node);
    }
    let mut ancestor_ids: HashSet<i64> = HashSet::new();
    collect_ancestor_classes(conn, &parent, &mut ancestor_ids, &mut HashSet::new(), 10)?;
    let mut descendant_ids: HashSet<i64> = HashSet::new();
    collect_descendant_classes(
        conn,
        &parent.name,
        &mut descendant_ids,
        &mut HashSet::new(),
        10,
    )?;
    for class_id in ancestor_ids.into_iter().chain(descendant_ids) {
        for child in store::get_symbol_children(conn, class_id)? {
            if child.id != symbol.id
                && child.name == symbol.name
                && (child.kind == "method" || child.kind == "function")
            {
                if let Some(node) = store::get_node_id(conn, "symbol", child.id)? {
                    if !results.contains(&node) {
                        results.push(node);
                    }
                }
            }
        }
    }
    Ok(results)
}

fn collect_ancestor_classes(
    conn: &Connection,
    class_symbol: &SymbolRow,
    result: &mut HashSet<i64>,
    visited: &mut HashSet<i64>,
    depth: i64,
) -> Result<()> {
    if depth <= 0 || !visited.insert(class_symbol.id) {
        return Ok(());
    }
    if let Some(node_id) = store::get_node_id(conn, "symbol", class_symbol.id)? {
        for edge in store::get_outgoing_edges(conn, node_id)? {
            if !HERITAGE_EDGE_TYPES.contains(&edge.edge_type_name.as_str()) {
                continue;
            }
            if let Some((node_type, ref_id)) = store::get_node_ref(conn, edge.target_node_id)? {
                if node_type == "symbol" && result.insert(ref_id) {
                    if let Some(parent) = store::get_symbol_by_id(conn, ref_id)? {
                        collect_ancestor_classes(conn, &parent, result, visited, depth - 1)?;
                    }
                }
            }
        }
    }
    if let Some(raw) = class_symbol.metadata.as_deref() {
        if let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(raw) {
            let mut names: Vec<String> = Vec::new();
            for key in ["extends", "implements", "bases"] {
                match meta.get(key) {
                    Some(Value::String(s)) => names.push(s.clone()),
                    Some(Value::Array(arr)) => {
                        names.extend(arr.iter().filter_map(|v| v.as_str().map(str::to_string)))
                    }
                    _ => {}
                }
            }
            for name in names {
                let short = name.rsplit('.').next().unwrap_or(&name).to_string();
                let parent = match store::get_symbol_by_name_kind(conn, &short, "class")? {
                    Some(s) => Some(s),
                    None => store::get_symbol_by_name_kind(conn, &short, "interface")?,
                };
                if let Some(parent) = parent {
                    if result.insert(parent.id) {
                        collect_ancestor_classes(conn, &parent, result, visited, depth - 1)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn collect_descendant_classes(
    conn: &Connection,
    class_name: &str,
    result: &mut HashSet<i64>,
    visited: &mut HashSet<String>,
    depth: i64,
) -> Result<()> {
    if depth <= 0 || !visited.insert(class_name.to_string()) {
        return Ok(());
    }
    for row in store::find_implementors(conn, class_name)? {
        if result.insert(row.symbol.id) {
            collect_descendant_classes(conn, &row.symbol.name, result, visited, depth - 1)?;
        }
    }
    Ok(())
}

fn get_pennant_impact(conn: &Connection, name: &str) -> Result<Option<Value>> {
    if name.is_empty() {
        return Ok(None);
    }
    let mut defined_in: Vec<Value> = Vec::new();
    let mut checked_by: Vec<Value> = Vec::new();
    let mut gated_routes: Vec<Value> = Vec::new();
    for edge in store::get_feature_edges(conn, name)? {
        let Some(raw) = edge.metadata.as_deref() else {
            continue;
        };
        let Ok(Value::Object(meta)) = serde_json::from_str::<Value>(raw) else {
            continue;
        };
        if meta.get("featureName").and_then(Value::as_str) != Some(name) {
            continue;
        }
        let file_path = meta
            .get("filePath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let line = meta.get("line").and_then(Value::as_i64).unwrap_or(0);
        match edge.edge_type_name.as_str() {
            "feature_defined_in" => defined_in.push(json!({ "filePath": file_path, "line": line })),
            "feature_checked_by" => {
                let usage = meta
                    .get("usageType")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                checked_by.push(json!({ "filePath": file_path, "line": line, "usageType": usage }));
            }
            _ => gated_routes.push(json!({ "filePath": file_path, "line": line })),
        }
    }
    if defined_in.is_empty() && checked_by.is_empty() && gated_routes.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({
        "featureName": name,
        "definedIn": defined_in,
        "checkedBy": checked_by,
        "gatedRoutes": gated_routes,
    })))
}

fn build_empty_result_note(
    conn: &Connection,
    root: &Path,
    file_path: Option<&str>,
) -> Result<Option<String>> {
    let Some(file_path) = file_path else {
        return Ok(None);
    };
    let Some(file) = store::get_file_exact(conn, file_path)?.into_iter().next() else {
        return Ok(Some(cap_note(format!(
            "{file_path} is not in the index; this zero reflects coverage, not the code."
        ))));
    };
    if common::compute_file_freshness(root, &file) != "fresh" {
        return Ok(Some(cap_note(format!(
            "Index is behind {} on disk — reindex before reading this zero as \"no callers\".",
            file.path
        ))));
    }
    let Some(language) = file.language.as_deref() else {
        return Ok(None);
    };
    let (total, resolved) = store::call_edge_resolution(conn, language)?;
    if total == 0 {
        return Ok(Some(cap_note(format!(
            "No {language} call edges in this index at all — this zero reflects coverage, not the code."
        ))));
    }
    if total < 20 {
        return Ok(Some(cap_note(format!(
            "Only {total} {language} call edges indexed — too few to read this zero as proof of no callers."
        ))));
    }
    let share = resolved as f64 / total as f64;
    if share < 0.5 {
        let pct = (share * 100.0).round() as i64;
        return Ok(Some(cap_note(format!(
            "Only {pct}% of {language} call edges here resolve — this zero may be a resolver gap, not absence."
        ))));
    }
    Ok(None)
}

fn cap_note(text: String) -> String {
    let count = text.chars().count();
    if count <= 140 {
        text
    } else {
        let mut out: String = text.chars().take(139).collect();
        out.push('…');
        out
    }
}

fn get_file_churn(root: &Path, file_path: &str, days: i64) -> i64 {
    if days <= 0 {
        return 0;
    }
    let date = iso_date_days_ago(days);
    let args = vec![
        "log".to_string(),
        format!("--since={date}"),
        "--oneline".to_string(),
        "--".to_string(),
        file_path.to_string(),
    ];
    match run_git(root, &args, 5_000, 4 * 1024 * 1024) {
        Ok(out) => String::from_utf8_lossy(&out)
            .split('\n')
            .filter(|line| !line.trim().is_empty())
            .count() as i64,
        Err(_) => 0,
    }
}

fn iso_date_days_ago(days: i64) -> String {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let day = now_secs.div_euclid(86400) - days;
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ── Observation pack (compact paging + bundle recall) ───────────────────────

/// Archive compact dependents when either the page cap or byte threshold is
/// exceeded, so small-but-numerous results are recallable instead of silently
/// truncated.
fn should_archive_observation(item_count: usize, serialized_bytes: usize) -> bool {
    item_count > OBSERVATION_FIRST_PAGE_ITEMS || serialized_bytes > OBSERVATION_THRESHOLD_BYTES
}

struct StoredObservation {
    id: String,
    total_items: usize,
}

struct RecallPage {
    items: Vec<Value>,
    offset: u64,
    next_offset: u64,
    eof: bool,
    total: usize,
}

fn observation_root() -> std::path::PathBuf {
    trace_core::data_dir()
        .join("observation-pack")
        .join("objects")
}

fn parse_bundle_handle(bundle: &str) -> Result<(String, u64)> {
    let (id_part, offset_part) = match bundle.split_once('@') {
        Some((id, off)) => (id, Some(off)),
        None => (bundle, None),
    };
    let valid_id = id_part.len() == 28
        && id_part.starts_with("obs_")
        && id_part[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
    if !valid_id {
        return Err(TraceError::InvalidInput(format!(
            "Unknown observation id: {bundle}"
        )));
    }
    let offset = match offset_part {
        None => 0u64,
        Some(off) if !off.is_empty() && off.chars().all(|c| c.is_ascii_digit()) => off
            .parse::<u64>()
            .map_err(|_| TraceError::InvalidInput(format!("Unknown observation id: {bundle}")))?,
        Some(_) => {
            return Err(TraceError::InvalidInput(format!(
                "Unknown observation id: {bundle}"
            )))
        }
    };
    Ok((id_part.to_string(), offset))
}

fn observation_id(tool: &str, query_key: &str, payload_json: &str) -> String {
    let content_hash = common::sha256_hex(payload_json.as_bytes());
    let combined = format!("{tool}\0{query_key}\0{content_hash}");
    let full = common::sha256_hex(combined.as_bytes());
    format!("obs_{}", &full[..24])
}

fn assert_regular_file_or_absent(path: &Path, id: &str) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(std::io::Error::other(format!(
                    "Stored observation is not a regular file for {id}"
                ))
                .into());
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn store_observation(
    tool: &str,
    query_key: &str,
    dependents: &[Value],
) -> Result<StoredObservation> {
    let dependents_json =
        serde_json::to_string(&Value::Array(dependents.to_vec())).map_err(TraceError::db)?;
    let payload_json = serde_json::to_string(&json!({
        "tool": tool,
        "queryKey": query_key,
        "dependents": dependents,
    }))
    .map_err(TraceError::db)?;
    let id = observation_id(tool, query_key, &dependents_json);
    let root = observation_root();
    std::fs::create_dir_all(&root)?;
    let dir_meta = std::fs::symlink_metadata(&root)?;
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return Err(TraceError::Db(format!(
            "Observation directory is not a regular directory for {id}"
        )));
    }
    let path = root.join(format!("{id}.json"));
    assert_regular_file_or_absent(&path, &id)?;
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(payload_json.as_bytes())?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            assert_regular_file_or_absent(&path, &id)?;
            let existing = std::fs::read_to_string(&path)?;
            if common::sha256_hex(existing.as_bytes())
                != common::sha256_hex(payload_json.as_bytes())
            {
                return Err(TraceError::Db(format!(
                    "Content-addressed observation hash mismatch for {id}"
                )));
            }
        }
        Err(e) => return Err(e.into()),
    }
    Ok(StoredObservation {
        id,
        total_items: dependents.len(),
    })
}

fn recall_observation(id: &str, offset: u64, limit: usize) -> Result<RecallPage> {
    let safe_limit = limit.clamp(1, OBSERVATION_RECALL_MAX_ITEMS);
    let root = observation_root();
    let path = root.join(format!("{id}.json"));
    if assert_regular_file_or_absent(&path, id).is_err() {
        return Err(TraceError::InvalidInput(format!(
            "Unknown observation id: {id}"
        )));
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            TraceError::InvalidInput(format!("Unknown observation id: {id}"))
        } else {
            TraceError::Io(e)
        }
    })?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|_| TraceError::InvalidInput(format!("Unknown observation id: {id}")))?;
    let Some(dependents) = parsed.get("dependents").and_then(Value::as_array) else {
        return Err(TraceError::InvalidInput(format!(
            "Unknown observation id: {id}"
        )));
    };
    if offset as usize > dependents.len() {
        return Err(TraceError::InvalidInput(format!(
            "Offset {offset} exceeds observation size {}",
            dependents.len()
        )));
    }
    let start = offset as usize;
    let end = (start + safe_limit).min(dependents.len());
    let items: Vec<Value> = dependents[start..end].to_vec();
    let next_offset = end as u64;
    Ok(RecallPage {
        items,
        offset,
        next_offset,
        eof: end >= dependents.len(),
        total: dependents.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_archives_when_item_count_or_byte_threshold_exceeded() {
        assert!(!should_archive_observation(
            OBSERVATION_FIRST_PAGE_ITEMS,
            OBSERVATION_THRESHOLD_BYTES
        ));
        assert!(should_archive_observation(
            OBSERVATION_FIRST_PAGE_ITEMS + 1,
            128
        ));
        assert!(should_archive_observation(
            OBSERVATION_FIRST_PAGE_ITEMS,
            OBSERVATION_THRESHOLD_BYTES + 1
        ));
    }
}
