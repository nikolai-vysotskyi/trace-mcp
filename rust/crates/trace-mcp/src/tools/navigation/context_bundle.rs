// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_context_bundle` — symbol source + import dependencies + optional
//! callers packed into a token budget. JSON output intentionally carries only
//! metadata (no source bodies); markdown output adds `content` with bodies.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common::{self, estimate_tokens, strip_nulls};
use super::resolve::{self, FlexResolution};
use super::store;

pub const GET_CONTEXT_BUNDLE_DESCRIPTION: &str = "Get a symbol's source code + its import dependencies + optional callers, packed within a token budget. Supports batch queries with shared-import deduplication. Use instead of chaining get_symbol calls. For a single symbol without imports, use get_symbol — lighter. Read-only. Returns JSON: { primary: [{ symbol_id, file, source }], imports: [{ file, source }], token_usage }.";

const IMPORT_EDGES: &[&str] = &["esm_imports", "imports", "py_imports", "py_reexports"];
const CALL_EDGES: &[&str] = &[
    "calls",
    "references",
    "dispatches",
    "routes_to",
    "validates_with",
    "nest_injects",
    "graphql_resolves",
];
const MAX_FULL_SOURCE_DEPS: usize = 10;
/// Whole-file wrappers above this token size yield to a signature pointer.
const WRAPPER_FULL_SOURCE_MAX_TOKENS: i64 = 500;

pub struct GetContextBundleTool;

impl Tool for GetContextBundleTool {
    fn name(&self) -> &'static str {
        "get_context_bundle"
    }

    fn description(&self) -> &'static str {
        GET_CONTEXT_BUNDLE_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "symbol_id": {
                    "description": "Single symbol ID",
                    "type": "string",
                    "maxLength": 512
                },
                "symbol_ids": {
                    "description": "Batch: multiple symbol IDs",
                    "maxItems": 20,
                    "type": "array",
                    "items": { "type": "string", "maxLength": 512 }
                },
                "fqn": {
                    "description": "Alternative: look up by FQN",
                    "type": "string",
                    "maxLength": 512
                },
                "include_callers": {
                    "description": "Include who calls these symbols (default false)",
                    "type": "boolean"
                },
                "token_budget": {
                    "description": "Max tokens (default 8000)",
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 100000
                },
                "max_tokens": {
                    "description": "Alias for token_budget",
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 100000
                },
                "focus": {
                    "description": "\"symbols\" (default) fits requested bodies first; \"balanced\" splits budget by group.",
                    "type": "string",
                    "enum": ["symbols", "balanced"]
                },
                "include_bodies": {
                    "description": "Include full bodies (default true; false = signatures only).",
                    "type": "boolean"
                },
                "output_format": {
                    "description": "Output format (default json).",
                    "type": "string",
                    "enum": ["json", "markdown"]
                }
            }
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let symbol_id = common::optional_nonempty_str(args, "symbol_id", 512)?;
        let symbol_ids = common::optional_string_array(args, "symbol_ids", 20, 512)?;
        let fqn = common::optional_nonempty_str(args, "fqn", 512)?;
        let include_callers = common::optional_bool(args, "include_callers")?.unwrap_or(false);
        let token_budget = common::optional_int(args, "token_budget", 100, 100000)?;
        let max_tokens = common::optional_int(args, "max_tokens", 100, 100000)?;
        let budget = max_tokens.or(token_budget).unwrap_or(8000);
        let focus =
            common::optional_str_raw(args, "focus", 16)?.unwrap_or_else(|| "symbols".to_string());
        if !matches!(focus.as_str(), "symbols" | "balanced") {
            return Err(TraceError::InvalidInput(format!("invalid focus: {focus}")));
        }
        let allocation_priority = focus != "balanced";
        let full_first = focus != "balanced";
        let include_bodies = common::optional_bool(args, "include_bodies")?.unwrap_or(true);
        let output_format = common::optional_str_raw(args, "output_format", 16)?;
        if let Some(fmt) = &output_format {
            if !matches!(fmt.as_str(), "json" | "markdown") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid output_format: {fmt}"
                )));
            }
        }

        let mut ids: Vec<String> = match symbol_ids {
            Some(arr) => arr,
            None => symbol_id
                .as_ref()
                .map(|s| vec![s.clone()])
                .unwrap_or_default(),
        };
        let conn = ctx.store.connection();
        if ids.is_empty() {
            if let Some(fqn) = &fqn {
                if let Some(sym) = store::get_symbol_by_fqn_one(conn, fqn)? {
                    ids.push(sym.symbol_id);
                }
            }
        }
        if ids.is_empty() {
            return Err(TraceError::InvalidInput(
                "Provide symbol_id, symbol_ids, or fqn".into(),
            ));
        }
        // Preserve request order while collapsing duplicate ids so coverage and
        // body packing never count the same symbol twice.
        dedupe_ids_preserving_order(&mut ids);

        let mut primary_symbols: Vec<(SymbolRow, FileRow)> = Vec::new();
        for id in &ids {
            match resolve::resolve_symbol_flexible(conn, Some(&ctx.project_root), id)? {
                FlexResolution::Found(hit) => primary_symbols.push((hit.symbol, hit.file)),
                FlexResolution::Ambiguous { candidates } => {
                    return Err(resolve::not_found_symbol(id, Some(&candidates)))
                }
                FlexResolution::Miss => return Err(resolve::not_found_symbol(id, None)),
            }
        }

        let primary_internal_ids: Vec<i64> = primary_symbols.iter().map(|(s, _)| s.id).collect();
        let primary_node_map = store::get_node_ids_for_symbols(conn, &primary_internal_ids)?;
        let primary_node_ids: Vec<i64> = primary_internal_ids
            .iter()
            .filter_map(|id| primary_node_map.get(id).copied())
            .collect();

        // Dependencies.
        let mut seen_dep_ids: HashSet<i64> = primary_internal_ids.iter().copied().collect();
        let mut dep_node_ids: Vec<i64> = Vec::new();
        if !primary_node_ids.is_empty() {
            let edges = store::get_outgoing_edges_for_types(conn, &primary_node_ids, IMPORT_EDGES)?;
            let mut targets_by_source: HashMap<i64, Vec<i64>> = HashMap::new();
            for edge in edges {
                targets_by_source
                    .entry(edge.source_node_id)
                    .or_default()
                    .push(edge.target_node_id);
            }
            for node_id in &primary_node_ids {
                if let Some(targets) = targets_by_source.get(node_id) {
                    dep_node_ids.extend(targets.iter().copied());
                }
            }
        }
        let mut dep_symbols: Vec<(SymbolRow, FileRow)> = Vec::new();
        if !dep_node_ids.is_empty() {
            let mut seen_nodes: HashSet<i64> = HashSet::new();
            let mut unique_dep_nodes: Vec<i64> = Vec::new();
            for id in dep_node_ids {
                if seen_nodes.insert(id) {
                    unique_dep_nodes.push(id);
                }
            }
            let node_refs = store::get_node_refs_rows(conn, &unique_dep_nodes)?;
            let mut symbol_ref_ids: Vec<i64> = Vec::new();
            let mut file_ref_ids: Vec<i64> = Vec::new();
            for r in &node_refs {
                if r.node_type == "symbol" {
                    symbol_ref_ids.push(r.ref_id);
                } else if r.node_type == "file" {
                    file_ref_ids.push(r.ref_id);
                }
            }
            if !symbol_ref_ids.is_empty() {
                let dep_syms = store::get_symbols_by_ids(conn, &symbol_ref_ids)?;
                let fids: Vec<i64> = dep_syms
                    .iter()
                    .map(|s| s.file_id)
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect();
                let fmap: HashMap<i64, FileRow> = store::get_files_by_ids(conn, &fids)?
                    .into_iter()
                    .map(|f| (f.id, f))
                    .collect();
                for sym in dep_syms {
                    if !seen_dep_ids.insert(sym.id) {
                        continue;
                    }
                    if let Some(file) = fmap.get(&sym.file_id) {
                        dep_symbols.push((sym, file.clone()));
                    }
                }
            }
            if !file_ref_ids.is_empty() {
                let dep_file_map: HashMap<i64, FileRow> =
                    store::get_files_by_ids(conn, &file_ref_ids)?
                        .into_iter()
                        .map(|f| (f.id, f))
                        .collect();
                let file_syms = store::get_symbols_by_file_ids(conn, &file_ref_ids, true)?;
                for sym in file_syms {
                    if !seen_dep_ids.insert(sym.id) {
                        continue;
                    }
                    if let Some(file) = dep_file_map.get(&sym.file_id) {
                        dep_symbols.push((sym, file.clone()));
                    }
                }
            }
        }

        // Callers.
        let mut caller_symbols: Vec<(SymbolRow, FileRow)> = Vec::new();
        if include_callers {
            let mut caller_node_ids: Vec<i64> = Vec::new();
            if !primary_node_ids.is_empty() {
                let edges =
                    store::get_incoming_edges_for_types(conn, &primary_node_ids, CALL_EDGES)?;
                let mut sources_by_target: HashMap<i64, Vec<i64>> = HashMap::new();
                for edge in edges {
                    sources_by_target
                        .entry(edge.target_node_id)
                        .or_default()
                        .push(edge.source_node_id);
                }
                for node_id in &primary_node_ids {
                    if let Some(sources) = sources_by_target.get(node_id) {
                        caller_node_ids.extend(sources.iter().copied());
                    }
                }
            }
            if !caller_node_ids.is_empty() {
                let mut seen_nodes: HashSet<i64> = HashSet::new();
                let mut unique_callers: Vec<i64> = Vec::new();
                for id in caller_node_ids {
                    if seen_nodes.insert(id) {
                        unique_callers.push(id);
                    }
                }
                let node_refs = store::get_node_refs_rows(conn, &unique_callers)?;
                let symbol_ref_ids: Vec<i64> = node_refs
                    .iter()
                    .filter(|r| r.node_type == "symbol")
                    .map(|r| r.ref_id)
                    .collect();
                if !symbol_ref_ids.is_empty() {
                    let syms = store::get_symbols_by_ids(conn, &symbol_ref_ids)?;
                    let fids: Vec<i64> = syms
                        .iter()
                        .map(|s| s.file_id)
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .collect();
                    let fmap: HashMap<i64, FileRow> = store::get_files_by_ids(conn, &fids)?
                        .into_iter()
                        .map(|f| (f.id, f))
                        .collect();
                    for sym in syms {
                        if !seen_dep_ids.insert(sym.id) {
                            continue;
                        }
                        if let Some(file) = fmap.get(&sym.file_id) {
                            caller_symbols.push((sym, file.clone()));
                        }
                    }
                }
            }
        }

        // Source cache.
        let mut cache: HashMap<i64, Option<String>> = HashMap::new();

        // Whole-file wrappers requested together with a contained symbol are
        // demoted to signature pointers when they are much larger than the
        // contained bytes or over WRAPPER_FULL_SOURCE_MAX_TOKENS.
        let primary_whole_file: Vec<bool> = primary_symbols
            .iter()
            .map(|(sym, file)| is_whole_file_wrapper(sym, file))
            .collect();
        let span_bytes = |sym: &SymbolRow| -> i64 { (sym.byte_end - sym.byte_start).max(0) };
        let mut elided_containers: HashSet<usize> = HashSet::new();
        for (i, (p_sym, p_file)) in primary_symbols.iter().enumerate() {
            if !primary_whole_file[i] || span_bytes(p_sym) == 0 {
                continue;
            }
            let contained: Vec<&(SymbolRow, FileRow)> = primary_symbols
                .iter()
                .enumerate()
                .filter(|(j, (o_sym, _))| {
                    *j != i
                        && o_sym.file_id == p_sym.file_id
                        && o_sym.byte_start >= p_sym.byte_start
                        && o_sym.byte_end <= p_sym.byte_end
                        && (o_sym.byte_start > p_sym.byte_start || o_sym.byte_end < p_sym.byte_end)
                })
                .map(|(_, entry)| entry)
                .collect();
            let contained_bytes: i64 = contained.iter().map(|(o, _)| span_bytes(o)).sum();
            let wrapper_source = read_symbol_cached(&ctx.project_root, &mut cache, p_sym, p_file);
            let wrapper_tokens = wrapper_source.as_deref().map(estimate_tokens).unwrap_or(0);
            let larger_than_members =
                !contained.is_empty() && span_bytes(p_sym) > contained_bytes * 2;
            if larger_than_members || wrapper_tokens > WRAPPER_FULL_SOURCE_MAX_TOKENS {
                elided_containers.insert(i);
            }
        }

        let primary_spans: Vec<Span<'_>> = primary_symbols
            .iter()
            .map(|(s, _)| Span {
                file_id: s.file_id,
                start: s.byte_start,
                end: s.byte_end,
                symbol_id: s.symbol_id.as_str(),
            })
            .collect();
        let primary_container: Vec<i64> = (0..primary_symbols.len())
            .map(|i| container_index_by_span(&primary_spans, i, Some(&elided_containers)))
            .collect();

        let mut emitted: Vec<Span<'_>> =
            Vec::with_capacity(primary_symbols.len() + dep_symbols.len() + caller_symbols.len());
        for (sym, _) in primary_symbols
            .iter()
            .chain(dep_symbols.iter())
            .chain(caller_symbols.iter())
        {
            emitted.push(Span {
                file_id: sym.file_id,
                start: sym.byte_start,
                end: sym.byte_end,
                symbol_id: sym.symbol_id.as_str(),
            });
        }

        let is_signature_only =
            |sym: &SymbolRow, file: &FileRow, i: usize, union_offset: usize| -> bool {
                !include_bodies
                    || i >= MAX_FULL_SOURCE_DEPS
                    || file.language.as_deref() == Some("markdown")
                    || is_whole_file_container(sym)
                    || container_index_by_span(&emitted, union_offset + i, None) >= 0
                    || contains_any(sym, &primary_spans)
            };

        let dep_sig_only: Vec<bool> = dep_symbols
            .iter()
            .enumerate()
            .map(|(i, (sym, file))| is_signature_only(sym, file, i, primary_symbols.len()))
            .collect();
        let caller_sig_only: Vec<bool> = caller_symbols
            .iter()
            .enumerate()
            .map(|(i, (sym, file))| {
                is_signature_only(sym, file, i, primary_symbols.len() + dep_symbols.len())
            })
            .collect();

        let make_item = |sym: &SymbolRow,
                         file: &FileRow,
                         _idx: usize,
                         score: f64,
                         signature_only: bool,
                         cache: &mut HashMap<i64, Option<String>>,
                         root: &Path|
         -> CtxItem {
            let source = if signature_only {
                None
            } else {
                read_symbol_cached(root, cache, sym, file)
            };
            CtxItem {
                id: sym.symbol_id.clone(),
                score,
                source,
                signature: sym.signature.clone(),
                metadata: format!(
                    "[{}] {} — {}",
                    sym.kind,
                    sym.fqn.as_deref().unwrap_or(sym.name.as_str()),
                    file.path
                ),
            }
        };

        let build_primary_items =
            |dropped: &HashSet<usize>, cache: &mut HashMap<i64, Option<String>>| -> Vec<CtxItem> {
                let mut items = Vec::new();
                for (i, (sym, file)) in primary_symbols.iter().enumerate() {
                    if dropped.contains(&i) {
                        continue;
                    }
                    items.push(make_item(
                        sym,
                        file,
                        i,
                        1.0 - i as f64 * 0.01,
                        !include_bodies || elided_containers.contains(&i),
                        cache,
                        &ctx.project_root,
                    ));
                }
                items
            };

        let mut dep_items: Vec<CtxItem> = Vec::new();
        for (i, (sym, file)) in dep_symbols.iter().enumerate() {
            dep_items.push(make_item(
                sym,
                file,
                i,
                0.8 - i as f64 * 0.005,
                dep_sig_only[i],
                &mut cache,
                &ctx.project_root,
            ));
        }
        let mut caller_items: Vec<CtxItem> = Vec::new();
        for (i, (sym, file)) in caller_symbols.iter().enumerate() {
            caller_items.push(make_item(
                sym,
                file,
                i,
                0.6 - i as f64 * 0.005,
                caller_sig_only[i],
                &mut cache,
                &ctx.project_root,
            ));
        }

        let mut dropped: HashSet<usize> = (0..primary_symbols.len())
            .filter(|i| primary_container[*i] >= 0)
            .collect();
        let include_content = output_format.as_deref() == Some("markdown");
        let primary_items = build_primary_items(&dropped, &mut cache);
        let mut assembled = assemble_structured_borrowed(
            &primary_items,
            &dep_items,
            &caller_items,
            &[],
            budget as f64,
            None,
            allocation_priority,
            full_first,
            include_content,
        );

        let ancestors_of = |i: usize| -> Vec<usize> {
            let mut chain = Vec::new();
            let mut at = i;
            while primary_container[at] >= 0 && chain.len() <= primary_symbols.len() {
                at = primary_container[at] as usize;
                chain.push(at);
            }
            chain
        };

        for _pass in 0..primary_symbols.len() {
            let full: HashSet<String> = assembled
                .primary
                .iter()
                .filter(|item| item.detail == "full")
                .map(|item| item.id.clone())
                .collect();
            let mut uncovered: Vec<usize> = dropped
                .iter()
                .copied()
                .filter(|i| {
                    !ancestors_of(*i).iter().any(|a| {
                        !dropped.contains(a) && full.contains(&primary_symbols[*a].0.symbol_id)
                    })
                })
                .collect();
            uncovered.sort_unstable();
            if uncovered.is_empty() {
                break;
            }
            let still_dropped: HashSet<usize> = uncovered.iter().copied().collect();
            let outermost: Vec<usize> = uncovered
                .iter()
                .copied()
                .filter(|i| !ancestors_of(*i).iter().any(|a| still_dropped.contains(a)))
                .collect();
            if outermost.is_empty() {
                break;
            }
            for i in &outermost {
                dropped.remove(i);
            }
            let primary_items = build_primary_items(&dropped, &mut cache);
            assembled = assemble_structured_borrowed(
                &primary_items,
                &dep_items,
                &caller_items,
                &[],
                budget as f64,
                None,
                allocation_priority,
                full_first,
                include_content,
            );
        }

        let primary_by_id: HashMap<String, usize> = primary_symbols
            .iter()
            .enumerate()
            .map(|(i, (s, _))| (s.symbol_id.clone(), i))
            .collect();
        let dep_by_id: HashMap<String, usize> = dep_symbols
            .iter()
            .enumerate()
            .map(|(i, (s, _))| (s.symbol_id.clone(), i))
            .collect();
        let caller_by_id: HashMap<String, usize> = caller_symbols
            .iter()
            .enumerate()
            .map(|(i, (s, _))| (s.symbol_id.clone(), i))
            .collect();

        let mut primary_values: Vec<Value> = assembled
            .primary
            .iter()
            .filter_map(|item| {
                let idx = *primary_by_id.get(&item.id)?;
                let (sym, file) = &primary_symbols[idx];
                Some(bundle_item_value(sym, file, &item.detail))
            })
            .collect();
        let dependency_values: Vec<Value> = assembled
            .dependencies
            .iter()
            .filter_map(|item| {
                let idx = *dep_by_id.get(&item.id)?;
                let (sym, file) = &dep_symbols[idx];
                Some(bundle_item_value(sym, file, &item.detail))
            })
            .collect();
        let caller_values: Vec<Value> = assembled
            .callers
            .iter()
            .filter_map(|item| {
                let idx = *caller_by_id.get(&item.id)?;
                let (sym, file) = &caller_symbols[idx];
                Some(bundle_item_value(sym, file, &item.detail))
            })
            .collect();

        let primary_detail_by_id: HashMap<String, String> = assembled
            .primary
            .iter()
            .map(|item| (item.id.clone(), item.detail.clone()))
            .collect();
        let mut contained_primaries: Vec<Value> = Vec::new();
        for (i, (sym, file)) in primary_symbols.iter().enumerate() {
            if !dropped.contains(&i) {
                continue;
            }
            let Some(carrier) = ancestors_of(i).into_iter().find(|a| !dropped.contains(a)) else {
                continue;
            };
            let carrier_id = &primary_symbols[carrier].0.symbol_id;
            if let Some(detail) = primary_detail_by_id.get(carrier_id) {
                contained_primaries.push(bundle_item_value(sym, file, detail));
            }
        }
        primary_values.extend(contained_primaries);

        // Coverage / delivery-honesty reporting.
        let group_coverage = |requested: usize, delivered: &[Value]| -> Value {
            let full = delivered
                .iter()
                .filter(|v| v.get("detail").and_then(Value::as_str) == Some("full"))
                .count();
            json!({
                "requested": requested,
                "full": full,
                "degraded": delivered.len().saturating_sub(full),
                "dropped": requested.saturating_sub(delivered.len()),
            })
        };
        let mut primary_omitted: Vec<Value> = Vec::new();
        for (i, (sym, file)) in primary_symbols.iter().enumerate() {
            let detail_opt = if dropped.contains(&i) {
                ancestors_of(i)
                    .into_iter()
                    .find(|a| !dropped.contains(a))
                    .and_then(|carrier| {
                        primary_detail_by_id.get(&primary_symbols[carrier].0.symbol_id)
                    })
                    .cloned()
            } else {
                primary_detail_by_id.get(&sym.symbol_id).cloned()
            };
            let detail = detail_opt.unwrap_or_else(|| "dropped".to_string());
            if detail == "full" {
                continue;
            }
            let source = if include_bodies {
                read_symbol_cached(&ctx.project_root, &mut cache, sym, file)
            } else {
                None
            };
            let reason = if elided_containers.contains(&i) {
                "container_elided"
            } else if !include_bodies {
                "include_bodies_disabled"
            } else if source.is_some() {
                "budget"
            } else {
                "missing_source"
            };
            let mut omitted = Map::new();
            omitted.insert("symbol_id".into(), json!(sym.symbol_id));
            omitted.insert("name".into(), json!(sym.name));
            omitted.insert("kind".into(), json!(sym.kind));
            omitted.insert("file".into(), json!(file.path));
            omitted.insert("line".into(), json!(sym.line_start));
            omitted.insert("detail".into(), json!(detail));
            omitted.insert("reason".into(), json!(reason));
            if let Some(source) = &source {
                omitted.insert("body_tokens".into(), json!(estimate_tokens(source)));
            }
            primary_omitted.push(Value::Object(omitted));
        }
        let mut primary_coverage = group_coverage(primary_symbols.len(), &primary_values);
        if let Value::Object(map) = &mut primary_coverage {
            map.insert("omitted".into(), Value::Array(primary_omitted.clone()));
        }
        let coverage = json!({
            "primary": primary_coverage,
            "dependencies": group_coverage(dep_symbols.len(), &dependency_values),
            "callers": group_coverage(caller_symbols.len(), &caller_values),
        });
        let budget_dropped = primary_omitted
            .iter()
            .any(|o| o.get("reason").and_then(Value::as_str) == Some("budget"));
        let result_truncated = assembled.truncated || budget_dropped;

        // Markdown content from the assembled result (JSON output skips
        // materializing `content` strings during assembly).
        let content = if include_content {
            Some(render_structured_context(&assembled))
        } else {
            None
        };

        // Handler enrichment: per-primary `_freshness` + `_meta`. Every
        // primary value comes from `primary_symbols`, so map paths from those
        // rows directly instead of re-querying files.
        let mut file_by_path: HashMap<&str, &FileRow> = HashMap::new();
        for (_, file) in &primary_symbols {
            file_by_path.insert(file.path.as_str(), file);
        }
        let mut freshness_by_path: HashMap<&str, &'static str> = HashMap::new();
        for (path, file) in &file_by_path {
            freshness_by_path.insert(
                *path,
                common::compute_file_freshness(&ctx.project_root, file),
            );
        }
        let mut meta_value: Option<Value> = None;
        if !primary_values.is_empty() {
            let mut levels: Vec<&'static str> = Vec::new();
            for item in &mut primary_values {
                if let Value::Object(map) = item {
                    let path = map
                        .get("file")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let level = freshness_by_path
                        .get(path.as_str())
                        .copied()
                        .unwrap_or("fresh");
                    levels.push(level);
                    map.insert("_freshness".into(), json!(level));
                }
            }
            let summary = common::aggregate_freshness(&levels);
            let top = primary_values.first().cloned().unwrap_or(Value::Null);
            let top_name = top.get("name").and_then(Value::as_str);
            let query_string = fqn
                .clone()
                .or(symbol_id.clone())
                .or_else(|| ids.first().cloned())
                .unwrap_or_default();
            // Preserve each primary's positional score (1.0, 0.99, ...) so
            // multi-symbol bundles report a meaningful top_gap instead of a
            // synthetic all-ones list.
            let primary_score_by_id: HashMap<&str, f64> = primary_symbols
                .iter()
                .enumerate()
                .map(|(i, (sym, _))| (sym.symbol_id.as_str(), 1.0 - i as f64 * 0.01))
                .collect();
            let scores: Vec<f64> = primary_values
                .iter()
                .map(|value| {
                    value
                        .get("symbol_id")
                        .and_then(Value::as_str)
                        .and_then(|id| primary_score_by_id.get(id).copied())
                        .unwrap_or(1.0)
                })
                .collect();
            let confidence =
                common::compute_confidence(&scores, top_name, None, Some(&query_string), &summary);
            meta_value = Some(common::meta_block(&summary, confidence.as_ref()));
        }

        let mut payload = Map::new();
        payload.insert("primary".into(), Value::Array(primary_values));
        payload.insert("dependencies".into(), Value::Array(dependency_values));
        payload.insert("callers".into(), Value::Array(caller_values));
        payload.insert("totalTokens".into(), json!(assembled.total_tokens));
        payload.insert("truncated".into(), json!(result_truncated));
        payload.insert("coverage".into(), coverage);
        if let Some(content) = content {
            payload.insert("content".into(), json!(content));
        }
        if let Some(meta) = meta_value {
            payload.insert("_meta".into(), meta);
        }
        Ok(strip_nulls(Value::Object(payload)))
    }
}

#[derive(Clone)]
pub(crate) struct CtxItem {
    pub(crate) id: String,
    pub(crate) score: f64,
    pub(crate) source: Option<String>,
    pub(crate) signature: Option<String>,
    pub(crate) metadata: String,
}

pub(crate) struct AssembledItem {
    pub(crate) id: String,
    pub(crate) score: f64,
    pub(crate) detail: String,
    pub(crate) content: String,
    pub(crate) tokens: i64,
}

pub(crate) struct AssembledOutcome {
    pub(crate) items: Vec<AssembledItem>,
    pub(crate) total_tokens: i64,
    pub(crate) truncated: bool,
}

pub(crate) struct StructuredOutcome {
    pub(crate) primary: Vec<AssembledItem>,
    pub(crate) dependencies: Vec<AssembledItem>,
    pub(crate) callers: Vec<AssembledItem>,
    pub(crate) type_context: Vec<AssembledItem>,
    pub(crate) total_tokens: i64,
    pub(crate) truncated: bool,
}

pub(crate) fn assemble_context(
    mut items: Vec<&CtxItem>,
    token_budget: i64,
    full_first: bool,
    include_content: bool,
) -> AssembledOutcome {
    items.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if full_first {
        assemble_full_first(&items, token_budget, include_content)
    } else {
        assemble_greedy(&items, token_budget, include_content)
    }
}

fn assemble_greedy(
    sorted: &[&CtxItem],
    token_budget: i64,
    include_content: bool,
) -> AssembledOutcome {
    let mut result = Vec::new();
    let mut total_tokens = 0i64;
    let mut truncated = false;
    for item in sorted {
        let remaining = token_budget - total_tokens;
        if remaining <= 0 {
            truncated = true;
            break;
        }
        if let Some(assembled) = try_assemble(item, remaining, include_content) {
            total_tokens += assembled.tokens;
            result.push(assembled);
        } else {
            truncated = true;
        }
    }
    AssembledOutcome {
        items: result,
        total_tokens,
        truncated,
    }
}

/// Two-pass packing: complete bodies first, then degraded stubs for what is
/// left, preserving score order in the result.
fn assemble_full_first(
    sorted: &[&CtxItem],
    token_budget: i64,
    include_content: bool,
) -> AssembledOutcome {
    let mut chosen: Vec<Option<AssembledItem>> = (0..sorted.len()).map(|_| None).collect();
    let mut total_tokens = 0i64;
    let mut truncated = false;

    for (i, item) in sorted.iter().enumerate() {
        let remaining = token_budget - total_tokens;
        if let Some(full) = try_full_within(item, remaining, include_content) {
            total_tokens += full.tokens;
            chosen[i] = Some(full);
        }
    }
    for (i, item) in sorted.iter().enumerate() {
        if chosen[i].is_some() {
            continue;
        }
        let remaining = token_budget - total_tokens;
        let degraded = if remaining > 0 {
            try_degraded(item, remaining, include_content)
        } else {
            None
        };
        if let Some(degraded) = degraded {
            total_tokens += degraded.tokens;
            chosen[i] = Some(degraded);
        } else {
            truncated = true;
        }
    }
    AssembledOutcome {
        items: chosen.into_iter().flatten().collect(),
        total_tokens,
        truncated,
    }
}

const OMITTED_PREFIX: &str = "\n[body omitted — ";
const OMITTED_SUFFIX: &str = " tokens, over this section's budget]";

fn try_full_within(item: &CtxItem, remaining: i64, include_content: bool) -> Option<AssembledItem> {
    let source = item.source.as_deref().filter(|s| !s.is_empty())?;
    let units = common::utf16_len(&item.metadata) + 1 + common::utf16_len(source);
    let tokens = common::tokens_for_units(units);
    if tokens > remaining {
        return None;
    }
    let content = if include_content {
        format!("{}\n{}", item.metadata, source)
    } else {
        String::new()
    };
    Some(AssembledItem {
        id: item.id.clone(),
        score: item.score,
        detail: "full".into(),
        content,
        tokens,
    })
}

fn try_degraded(item: &CtxItem, remaining: i64, include_content: bool) -> Option<AssembledItem> {
    if let Some(signature) = item.signature.as_deref().filter(|s| !s.is_empty()) {
        let body_tokens = item
            .source
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(common::estimate_tokens);
        let signature_units = common::utf16_len(signature);
        let omitted_units = match body_tokens {
            Some(t) => {
                let digits = if t > 0 { t.ilog10() as usize + 1 } else { 1 };
                common::utf16_len(OMITTED_PREFIX) + digits + common::utf16_len(OMITTED_SUFFIX)
            }
            None => 0,
        };
        let tokens = common::tokens_for_units(
            common::utf16_len(&item.metadata) + 1 + signature_units + omitted_units,
        );
        if tokens <= remaining {
            let content = if include_content {
                match body_tokens {
                    Some(t) => format!(
                        "{}\n{}{}{}{}",
                        item.metadata, signature, OMITTED_PREFIX, t, OMITTED_SUFFIX
                    ),
                    None => format!("{}\n{}", item.metadata, signature),
                }
            } else {
                String::new()
            };
            return Some(AssembledItem {
                id: item.id.clone(),
                score: item.score,
                detail: "no_source".into(),
                content,
                tokens,
            });
        }
    }
    if let Some(signature) = item.signature.as_deref().filter(|s| !s.is_empty()) {
        let tokens = common::tokens_for_units(common::utf16_len(signature));
        if tokens <= remaining {
            return Some(AssembledItem {
                id: item.id.clone(),
                score: item.score,
                detail: "signature_only".into(),
                content: if include_content {
                    signature.to_string()
                } else {
                    String::new()
                },
                tokens,
            });
        }
    }
    None
}

fn try_assemble(item: &CtxItem, remaining: i64, include_content: bool) -> Option<AssembledItem> {
    try_full_within(item, remaining, include_content)
        .or_else(|| try_degraded(item, remaining, include_content))
}

#[allow(clippy::too_many_arguments)]
fn assemble_structured_refs(
    primary: &[CtxItem],
    dependencies: &[CtxItem],
    callers: &[CtxItem],
    type_context: &[CtxItem],
    total_budget: f64,
    weights: Option<(f64, f64, f64, f64)>,
    priority: bool,
    full_first: bool,
    include_content: bool,
) -> StructuredOutcome {
    if priority {
        let mut remaining = total_budget.max(0.0) as i64;
        let mut total_tokens = 0i64;
        let mut truncated = false;
        let mut take = |items: &[CtxItem]| -> Vec<AssembledItem> {
            let outcome = assemble_context(
                items.iter().collect(),
                remaining,
                full_first,
                include_content,
            );
            remaining -= outcome.total_tokens;
            total_tokens += outcome.total_tokens;
            truncated = truncated || outcome.truncated;
            outcome.items
        };
        let primary_items = take(primary);
        let dep_items = take(dependencies);
        let caller_items = take(callers);
        let type_items = take(type_context);
        return StructuredOutcome {
            primary: primary_items,
            dependencies: dep_items,
            callers: caller_items,
            type_context: type_items,
            total_tokens,
            truncated,
        };
    }

    let (wp, wd, wc, wt) = weights.unwrap_or((0.4, 0.3, 0.2, 0.1));
    let weights = [wp, wd, wc, wt];
    let counts = [
        primary.len(),
        dependencies.len(),
        callers.len(),
        type_context.len(),
    ];
    let mut surplus_weight = 0.0;
    let mut active_weight = 0.0;
    for i in 0..4 {
        if counts[i] == 0 {
            surplus_weight += weights[i];
        } else {
            active_weight += weights[i];
        }
    }
    let mut effective = [0.0f64; 4];
    for i in 0..4 {
        if counts[i] == 0 {
            effective[i] = 0.0;
        } else if active_weight > 0.0 {
            effective[i] = weights[i] + surplus_weight * (weights[i] / active_weight);
        }
    }
    let planned = [
        (total_budget * effective[0]).floor() as i64,
        (total_budget * effective[1]).floor() as i64,
        (total_budget * effective[2]).floor() as i64,
        (total_budget * effective[3]).floor() as i64,
    ];
    // Groups run in priority order; budget a group cannot consume (few items,
    // tiny or missing bodies) carries forward to the next group instead of
    // being discarded.
    let total_tokens_budget = total_budget.max(0.0).floor() as i64;
    let mut remaining_budget = total_tokens_budget;
    let mut carry = 0i64;
    let run_group = |items: &[CtxItem],
                     index: usize,
                     carry: &mut i64,
                     remaining_budget: &mut i64|
     -> AssembledOutcome {
        let budget = planned[index]
            .saturating_add(*carry)
            .min(*remaining_budget)
            .max(0);
        let outcome = assemble_context(items.iter().collect(), budget, full_first, include_content);
        let unused = (budget - outcome.total_tokens).max(0);
        *remaining_budget = (*remaining_budget - outcome.total_tokens).max(0);
        *carry = unused;
        outcome
    };
    let primary_result = run_group(primary, 0, &mut carry, &mut remaining_budget);
    let deps_result = run_group(dependencies, 1, &mut carry, &mut remaining_budget);
    let callers_result = run_group(callers, 2, &mut carry, &mut remaining_budget);
    let type_result = run_group(type_context, 3, &mut carry, &mut remaining_budget);
    StructuredOutcome {
        total_tokens: primary_result.total_tokens
            + deps_result.total_tokens
            + callers_result.total_tokens
            + type_result.total_tokens,
        truncated: primary_result.truncated
            || deps_result.truncated
            || callers_result.truncated
            || type_result.truncated,
        primary: primary_result.items,
        dependencies: deps_result.items,
        callers: callers_result.items,
        type_context: type_result.items,
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn assemble_structured(
    primary: Vec<CtxItem>,
    dependencies: Vec<CtxItem>,
    callers: Vec<CtxItem>,
    type_context: Vec<CtxItem>,
    total_budget: f64,
    weights: Option<(f64, f64, f64, f64)>,
    priority: bool,
    full_first: bool,
) -> StructuredOutcome {
    assemble_structured_refs(
        &primary,
        &dependencies,
        &callers,
        &type_context,
        total_budget,
        weights,
        priority,
        full_first,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn assemble_structured_borrowed(
    primary: &[CtxItem],
    dependencies: &[CtxItem],
    callers: &[CtxItem],
    type_context: &[CtxItem],
    total_budget: f64,
    weights: Option<(f64, f64, f64, f64)>,
    priority: bool,
    full_first: bool,
    include_content: bool,
) -> StructuredOutcome {
    assemble_structured_refs(
        primary,
        dependencies,
        callers,
        type_context,
        total_budget,
        weights,
        priority,
        full_first,
        include_content,
    )
}

fn render_structured_context(result: &StructuredOutcome) -> String {
    let mut sections: Vec<String> = Vec::new();
    if !result.primary.is_empty() {
        sections.push(format!(
            "=== Primary Symbol ===\n{}",
            result
                .primary
                .iter()
                .map(|i| i.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        ));
    }
    if !result.dependencies.is_empty() {
        sections.push(format!(
            "=== Dependencies ===\n{}",
            result
                .dependencies
                .iter()
                .map(|i| i.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        ));
    }
    if !result.callers.is_empty() {
        sections.push(format!(
            "=== Callers ===\n{}",
            result
                .callers
                .iter()
                .map(|i| i.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        ));
    }
    if !result.type_context.is_empty() {
        sections.push(format!(
            "=== Type Hierarchy ===\n{}",
            result
                .type_context
                .iter()
                .map(|i| i.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        ));
    }
    sections.join("\n\n")
}

fn read_symbol_cached(
    root: &Path,
    cache: &mut HashMap<i64, Option<String>>,
    sym: &SymbolRow,
    file: &FileRow,
) -> Option<String> {
    let buf = cache.entry(file.id).or_insert_with(|| {
        std::fs::read(root.join(&file.path))
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    });
    let buf = buf.as_deref()?;
    if file.gitignored != 0 {
        return Some("[gitignored]".to_string());
    }
    Some(resolve::slice_utf16_source_fast(
        buf,
        sym.byte_start,
        sym.byte_end,
    ))
}

fn is_whole_file_container(sym: &SymbolRow) -> bool {
    if sym.byte_start != 0 {
        return false;
    }
    let Some(raw) = sym.metadata.as_deref() else {
        return false;
    };
    if !raw.contains("synthetic") {
        return false;
    }
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("synthetic").and_then(Value::as_bool))
        == Some(true)
}

fn contains_any(sym: &SymbolRow, others: &[Span<'_>]) -> bool {
    others.iter().any(|other| {
        other.file_id == sym.file_id
            && other.symbol_id != sym.symbol_id.as_str()
            && sym.byte_start <= other.start
            && sym.byte_end >= other.end
    })
}

fn is_whole_file_wrapper(sym: &SymbolRow, file: &FileRow) -> bool {
    if is_whole_file_container(sym) {
        return true;
    }
    if sym.byte_start != 0 {
        return false;
    }
    if let Some(len) = file.byte_length {
        if sym.byte_end < len {
            return false;
        }
    }
    sym.symbol_id.contains("::__module__#")
        || sym.symbol_id.contains("::<module>#")
        || file.language.as_deref() == Some("markdown")
}

struct Span<'a> {
    file_id: i64,
    start: i64,
    end: i64,
    symbol_id: &'a str,
}

fn container_index_by_span(entries: &[Span<'_>], i: usize, skip: Option<&HashSet<usize>>) -> i64 {
    let e = &entries[i];
    let mut best: i64 = -1;
    let mut best_span = i64::MAX;
    for (j, o) in entries.iter().enumerate() {
        if j == i || o.file_id != e.file_id {
            continue;
        }
        if let Some(skip) = skip {
            if skip.contains(&j) {
                continue;
            }
        }
        if o.start > e.start || o.end < e.end {
            continue;
        }
        let same_span = o.start == e.start && o.end == e.end;
        if same_span && j > i {
            continue;
        }
        let span = o.end - o.start;
        if span < best_span {
            best = j as i64;
            best_span = span;
        }
    }
    best
}

fn dedupe_ids_preserving_order(ids: &mut Vec<String>) {
    let mut seen: HashSet<String> = HashSet::with_capacity(ids.len());
    ids.retain(|id| seen.insert(id.clone()));
}

fn bundle_item_value(sym: &SymbolRow, file: &FileRow, detail: &str) -> Value {
    let mut m = Map::new();
    m.insert("symbol_id".into(), json!(sym.symbol_id));
    m.insert("name".into(), json!(sym.name));
    m.insert("kind".into(), json!(sym.kind));
    m.insert("file".into(), json!(file.path));
    m.insert("line".into(), json!(sym.line_start));
    m.insert("detail".into(), json!(detail));
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::navigation::common;

    fn item(
        id: &str,
        score: f64,
        metadata: &str,
        source: Option<&str>,
        signature: Option<&str>,
    ) -> CtxItem {
        CtxItem {
            id: id.to_string(),
            score,
            source: source.map(str::to_string),
            signature: signature.map(str::to_string),
            metadata: metadata.to_string(),
        }
    }

    fn ref_try_full(item: &CtxItem) -> Option<AssembledItem> {
        let source = item.source.as_deref().filter(|s| !s.is_empty())?;
        let content = format!("{}\n{}", item.metadata, source);
        let tokens = common::estimate_tokens(&content);
        Some(AssembledItem {
            id: item.id.clone(),
            score: item.score,
            detail: "full".into(),
            content,
            tokens,
        })
    }

    fn ref_try_degraded(item: &CtxItem, remaining: i64) -> Option<AssembledItem> {
        if let Some(signature) = item.signature.as_deref().filter(|s| !s.is_empty()) {
            let omitted = match item.source.as_deref().filter(|s| !s.is_empty()) {
                Some(source) => format!(
                    "\n[body omitted — {} tokens, over this section's budget]",
                    common::estimate_tokens(source)
                ),
                None => String::new(),
            };
            let content = format!("{}\n{}{}", item.metadata, signature, omitted);
            let tokens = common::estimate_tokens(&content);
            if tokens <= remaining {
                return Some(AssembledItem {
                    id: item.id.clone(),
                    score: item.score,
                    detail: "no_source".into(),
                    content,
                    tokens,
                });
            }
        }
        if let Some(signature) = item.signature.as_deref().filter(|s| !s.is_empty()) {
            let tokens = common::estimate_tokens(signature);
            if tokens <= remaining {
                return Some(AssembledItem {
                    id: item.id.clone(),
                    score: item.score,
                    detail: "signature_only".into(),
                    content: signature.to_string(),
                    tokens,
                });
            }
        }
        None
    }

    fn ref_try_assemble(item: &CtxItem, remaining: i64) -> Option<AssembledItem> {
        if let Some(full) = ref_try_full(item) {
            if full.tokens <= remaining {
                return Some(full);
            }
        }
        ref_try_degraded(item, remaining)
    }

    fn ref_assemble_context(
        items: Vec<CtxItem>,
        token_budget: i64,
        full_first: bool,
    ) -> AssembledOutcome {
        let mut sorted = items;
        sorted.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut result = Vec::new();
        let mut total_tokens = 0i64;
        let mut truncated = false;
        if full_first {
            let mut chosen: Vec<Option<AssembledItem>> = (0..sorted.len()).map(|_| None).collect();
            for (i, item) in sorted.iter().enumerate() {
                if let Some(full) = ref_try_full(item) {
                    if total_tokens + full.tokens <= token_budget {
                        total_tokens += full.tokens;
                        chosen[i] = Some(full);
                    }
                }
            }
            for (i, item) in sorted.iter().enumerate() {
                if chosen[i].is_some() {
                    continue;
                }
                let remaining = token_budget - total_tokens;
                let degraded = if remaining > 0 {
                    ref_try_degraded(item, remaining)
                } else {
                    None
                };
                if let Some(degraded) = degraded {
                    total_tokens += degraded.tokens;
                    chosen[i] = Some(degraded);
                } else {
                    truncated = true;
                }
            }
            result = chosen.into_iter().flatten().collect();
        } else {
            for item in sorted {
                let remaining = token_budget - total_tokens;
                if remaining <= 0 {
                    truncated = true;
                    break;
                }
                if let Some(assembled) = ref_try_assemble(&item, remaining) {
                    total_tokens += assembled.tokens;
                    result.push(assembled);
                } else {
                    truncated = true;
                }
            }
        }
        AssembledOutcome {
            items: result,
            total_tokens,
            truncated,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ref_assemble_structured(
        primary: Vec<CtxItem>,
        dependencies: Vec<CtxItem>,
        callers: Vec<CtxItem>,
        type_context: Vec<CtxItem>,
        total_budget: f64,
        weights: Option<(f64, f64, f64, f64)>,
        priority: bool,
        full_first: bool,
    ) -> StructuredOutcome {
        if priority {
            let mut remaining = total_budget.max(0.0) as i64;
            let mut total_tokens = 0i64;
            let mut truncated = false;
            let mut take = |items: Vec<CtxItem>| -> Vec<AssembledItem> {
                let outcome = ref_assemble_context(items, remaining, full_first);
                remaining -= outcome.total_tokens;
                total_tokens += outcome.total_tokens;
                truncated = truncated || outcome.truncated;
                outcome.items
            };
            let primary_items = take(primary);
            let dep_items = take(dependencies);
            let caller_items = take(callers);
            let type_items = take(type_context);
            return StructuredOutcome {
                primary: primary_items,
                dependencies: dep_items,
                callers: caller_items,
                type_context: type_items,
                total_tokens,
                truncated,
            };
        }
        let (wp, wd, wc, wt) = weights.unwrap_or((0.4, 0.3, 0.2, 0.1));
        let weights = [wp, wd, wc, wt];
        let counts = [
            primary.len(),
            dependencies.len(),
            callers.len(),
            type_context.len(),
        ];
        let mut surplus_weight = 0.0;
        let mut active_weight = 0.0;
        for i in 0..4 {
            if counts[i] == 0 {
                surplus_weight += weights[i];
            } else {
                active_weight += weights[i];
            }
        }
        let mut effective = [0.0f64; 4];
        for i in 0..4 {
            if counts[i] == 0 {
                effective[i] = 0.0;
            } else if active_weight > 0.0 {
                effective[i] = weights[i] + surplus_weight * (weights[i] / active_weight);
            }
        }
        let planned = [
            (total_budget * effective[0]).floor() as i64,
            (total_budget * effective[1]).floor() as i64,
            (total_budget * effective[2]).floor() as i64,
            (total_budget * effective[3]).floor() as i64,
        ];
        let mut remaining_budget = total_budget.max(0.0).floor() as i64;
        let mut carry = 0i64;
        let run_group = |items: Vec<CtxItem>,
                         index: usize,
                         carry: &mut i64,
                         remaining_budget: &mut i64|
         -> AssembledOutcome {
            let budget = planned[index]
                .saturating_add(*carry)
                .min(*remaining_budget)
                .max(0);
            let outcome = ref_assemble_context(items, budget, full_first);
            let unused = (budget - outcome.total_tokens).max(0);
            *remaining_budget = (*remaining_budget - outcome.total_tokens).max(0);
            *carry = unused;
            outcome
        };
        let primary_result = run_group(primary, 0, &mut carry, &mut remaining_budget);
        let deps_result = run_group(dependencies, 1, &mut carry, &mut remaining_budget);
        let callers_result = run_group(callers, 2, &mut carry, &mut remaining_budget);
        let type_result = run_group(type_context, 3, &mut carry, &mut remaining_budget);
        StructuredOutcome {
            total_tokens: primary_result.total_tokens
                + deps_result.total_tokens
                + callers_result.total_tokens
                + type_result.total_tokens,
            truncated: primary_result.truncated
                || deps_result.truncated
                || callers_result.truncated
                || type_result.truncated,
            primary: primary_result.items,
            dependencies: deps_result.items,
            callers: callers_result.items,
            type_context: type_result.items,
        }
    }

    fn assert_items_match(label: &str, expected: &[AssembledItem], actual: &[AssembledItem]) {
        assert_eq!(expected.len(), actual.len(), "{label}: item count");
        for (e, a) in expected.iter().zip(actual.iter()) {
            assert_eq!(e.id, a.id, "{label}: id order");
            assert_eq!(e.score, a.score, "{label}: score");
            assert_eq!(e.detail, a.detail, "{label}: detail for {}", e.id);
            assert_eq!(e.tokens, a.tokens, "{label}: tokens for {}", e.id);
            assert_eq!(e.content, a.content, "{label}: content for {}", e.id);
        }
    }

    fn assert_outcomes_match(
        label: &str,
        expected: &StructuredOutcome,
        actual: &StructuredOutcome,
    ) {
        assert_eq!(expected.total_tokens, actual.total_tokens, "{label}: total");
        assert_eq!(expected.truncated, actual.truncated, "{label}: truncated");
        assert_items_match(
            &format!("{label}:primary"),
            &expected.primary,
            &actual.primary,
        );
        assert_items_match(
            &format!("{label}:deps"),
            &expected.dependencies,
            &actual.dependencies,
        );
        assert_items_match(
            &format!("{label}:callers"),
            &expected.callers,
            &actual.callers,
        );
        assert_items_match(
            &format!("{label}:types"),
            &expected.type_context,
            &actual.type_context,
        );
    }

    #[test]
    fn budgeted_assembly_matches_eager_reference_across_budgets_and_orderings() {
        let primary = vec![
            item(
                "a::Alpha#class",
                1.0,
                "[class] mod::Alpha — src/a.ts",
                Some("export class Alpha {\n  run() { return 1; }\n}\n"),
                Some("export class Alpha"),
            ),
            item(
                "src/uni.ts::greet#function",
                0.99,
                "[function] mod::greet — src/uni.ts",
                Some("export async function greet() { return 'héllo 😀 中文'; }\n"),
                Some("export async function greet()"),
            ),
            item(
                "b::Beta#method",
                0.98,
                "[method] mod::Beta::go — src/b.ts",
                None,
                Some("go(): void"),
            ),
            item(
                "c::Gamma#class",
                0.97,
                "[class] mod::Gamma — src/c.ts",
                Some(""),
                Some("export class Gamma"),
            ),
        ];
        let dependencies = vec![
            item(
                "dep::One#function",
                0.8,
                "[function] dep::One — src/dep1.ts",
                Some("export function one() {\n  return 1;\n}\n"),
                Some("export function one()"),
            ),
            item(
                "dep::Two#function",
                0.795,
                "[function] dep::Two — src/dep2.ts",
                None,
                None,
            ),
        ];
        let callers = vec![item(
            "caller::Three#function",
            0.6,
            "[function] caller::Three — src/caller.ts",
            Some("export function three() { one(); }\n"),
            Some("export function three()"),
        )];
        let type_context = vec![item(
            "type::T#interface",
            0.5,
            "[interface] type::T — src/t.ts",
            Some("export interface T { id: string }\n"),
            None,
        )];

        for priority in [true, false] {
            for full_first in [true, false] {
                for budget in [0.0, 1.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0] {
                    let label =
                        format!("priority={priority} full_first={full_first} budget={budget}");
                    let expected = ref_assemble_structured(
                        primary.clone(),
                        dependencies.clone(),
                        callers.clone(),
                        type_context.clone(),
                        budget,
                        None,
                        priority,
                        full_first,
                    );
                    let actual = assemble_structured(
                        primary.clone(),
                        dependencies.clone(),
                        callers.clone(),
                        type_context.clone(),
                        budget,
                        None,
                        priority,
                        full_first,
                    );
                    assert_outcomes_match(&label, &expected, &actual);

                    let borrowed = assemble_structured_borrowed(
                        &primary,
                        &dependencies,
                        &callers,
                        &type_context,
                        budget,
                        None,
                        priority,
                        full_first,
                        false,
                    );
                    for items in [
                        &borrowed.primary,
                        &borrowed.dependencies,
                        &borrowed.callers,
                        &borrowed.type_context,
                    ] {
                        assert!(
                            items.iter().all(|i| i.content.is_empty()),
                            "{label}: JSON-only assembly must not materialize content"
                        );
                    }
                    assert_eq!(expected.total_tokens, borrowed.total_tokens, "{label}");
                    assert_eq!(expected.truncated, borrowed.truncated, "{label}");
                    let sections = [
                        (&expected.primary, &borrowed.primary),
                        (&expected.dependencies, &borrowed.dependencies),
                        (&expected.callers, &borrowed.callers),
                        (&expected.type_context, &borrowed.type_context),
                    ];
                    for (exp, act) in sections {
                        assert_eq!(exp.len(), act.len(), "{label}: section len");
                        for (e, a) in exp.iter().zip(act.iter()) {
                            assert_eq!(e.id, a.id, "{label}: order");
                            assert_eq!(e.detail, a.detail, "{label}: detail");
                            assert_eq!(e.tokens, a.tokens, "{label}: tokens");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn score_order_is_preserved_for_equal_scores() {
        let items = vec![
            item("first", 0.5, "m1", Some("body one"), None),
            item("second", 0.5, "m2", Some("body two"), None),
            item("third", 0.9, "m3", Some("body three"), None),
        ];
        let outcome = assemble_structured(
            items.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            10_000.0,
            None,
            true,
            true,
        );
        let ids: Vec<&str> = outcome.primary.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["third", "first", "second"]);
        let reference = ref_assemble_structured(
            items,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            10_000.0,
            None,
            true,
            true,
        );
        assert_outcomes_match("equal-score", &reference, &outcome);
    }

    #[test]
    fn duplicate_requested_ids_collapse_in_first_seen_order() {
        let mut ids = vec![
            "b".to_string(),
            "a".to_string(),
            "b".to_string(),
            "c".to_string(),
            "a".to_string(),
        ];
        dedupe_ids_preserving_order(&mut ids);
        assert_eq!(ids, vec!["b", "a", "c"]);
    }

    #[test]
    fn balanced_packing_carries_unused_group_budget_to_next_group() {
        let body = "x".repeat(16);
        let primary = vec![item("p", 1.0, "", Some("xxxx"), None)];
        let deps = vec![
            item("d1", 0.8, "", Some(&body), None),
            item("d2", 0.7, "", Some(&body), None),
            item("d3", 0.6, "", Some(&body), None),
        ];
        let outcome = assemble_structured(
            primary,
            deps,
            Vec::new(),
            Vec::new(),
            20.0,
            None,
            false,
            true,
        );
        // primary uses ~2 tokens of its ~11-token share; the unused budget
        // lets all three ~5-token dependencies fit within the same 20 tokens.
        assert_eq!(outcome.primary.len(), 1);
        assert_eq!(outcome.dependencies.len(), 3);
        assert!(outcome.total_tokens <= 20, "{}", outcome.total_tokens);
        assert!(outcome.total_tokens >= 17, "{}", outcome.total_tokens);
        let reference = ref_assemble_structured(
            vec![item("p", 1.0, "", Some("xxxx"), None)],
            vec![
                item("d1", 0.8, "", Some(&body), None),
                item("d2", 0.7, "", Some(&body), None),
                item("d3", 0.6, "", Some(&body), None),
            ],
            Vec::new(),
            Vec::new(),
            20.0,
            None,
            false,
            true,
        );
        assert_outcomes_match("carry", &reference, &outcome);
    }
}
