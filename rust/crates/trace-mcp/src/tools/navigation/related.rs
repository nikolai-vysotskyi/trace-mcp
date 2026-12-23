// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_related_symbols` — sibling discovery via co-location, shared file
//! importers, and name-token Jaccard overlap.

use std::collections::{HashMap, HashSet};

use rusqlite::params;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common::{self, strip_nulls};
use super::store;

pub const GET_RELATED_SYMBOLS_DESCRIPTION: &str = "Find symbols related via co-location (same file), shared importers, and name similarity. Use when exploring a symbol to discover sibling code. For call-graph relationships use get_call_graph instead; for all usages use find_usages. Read-only. Returns JSON: { related: [{ symbol_id, name, kind, file, relation_type, score }] }.";

pub struct GetRelatedSymbolsTool;

impl Tool for GetRelatedSymbolsTool {
    fn name(&self) -> &'static str {
        "get_related_symbols"
    }

    fn description(&self) -> &'static str {
        GET_RELATED_SYMBOLS_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "symbol_id": {
                    "type": "string",
                    "maxLength": 512,
                    "description": "Symbol ID to find related symbols for"
                },
                "max_results": {
                    "description": "Max results (default 20)",
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 100
                }
            },
            "required": ["symbol_id"]
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let symbol_id = common::require_str(args, "symbol_id")?;
        if symbol_id.chars().count() > 512 {
            return Err(TraceError::InvalidInput(
                "symbol_id must be at most 512 characters".into(),
            ));
        }
        let max_results = common::optional_int(args, "max_results", 1, 100)?.unwrap_or(20) as usize;
        let conn = ctx.store.connection();
        get_related_symbols(conn, symbol_id, max_results)
    }
}

struct ScoreEntry {
    symbol_db_id: i64,
    co_location: f64,
    shared_importers: f64,
    name_overlap: f64,
}

fn ensure_entry(
    scores: &mut Vec<ScoreEntry>,
    index: &mut HashMap<i64, usize>,
    symbol_db_id: i64,
) -> usize {
    if let Some(idx) = index.get(&symbol_db_id) {
        return *idx;
    }
    let idx = scores.len();
    scores.push(ScoreEntry {
        symbol_db_id,
        co_location: 0.0,
        shared_importers: 0.0,
        name_overlap: 0.0,
    });
    index.insert(symbol_db_id, idx);
    idx
}

pub fn tokenize_name(name: &str) -> HashSet<String> {
    let mut with_underscores = String::with_capacity(name.len() + 4);
    let mut prev_lower = false;
    for ch in name.chars() {
        if prev_lower && ch.is_ascii_uppercase() {
            with_underscores.push('_');
        }
        with_underscores.push(ch);
        prev_lower = ch.is_ascii_lowercase();
    }
    with_underscores
        .to_lowercase()
        .split(['_', '-', '.'])
        .filter(|p| p.chars().count() > 1)
        .map(|p| p.to_string())
        .collect()
}

pub fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let intersection = a.iter().filter(|t| b.contains(*t)).count();
    let union = a.len() + b.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

fn get_related_symbols(
    conn: &rusqlite::Connection,
    symbol_id: &str,
    max_results: usize,
) -> Result<Value> {
    let (target, target_file) = match store::get_symbol_with_file_by_symbol_id(conn, symbol_id)? {
        Some(pair) => pair,
        None => {
            if store::get_symbol_by_symbol_id(conn, symbol_id)?.is_some() {
                return Err(TraceError::NotFound(format!(
                    "'file for {symbol_id}' is not in the index"
                )));
            }
            return Err(TraceError::NotFound(format!(
                "'{symbol_id}' is not in the index"
            )));
        }
    };

    let mut scores: Vec<ScoreEntry> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();

    // 1. Co-located symbols.
    let colocated_ids = store::get_symbol_ids_by_file(conn, target.file_id)?;
    for sym_id in colocated_ids {
        if sym_id == target.id {
            continue;
        }
        let idx = ensure_entry(&mut scores, &mut index, sym_id);
        scores[idx].co_location = 1.0;
    }

    // 2. Shared importers.
    if let Some(target_file_node) = store::get_node_id(conn, "file", target.file_id)? {
        const SQL_SHARED_IMPORTERS: &str = "
            WITH importers AS (
              SELECT DISTINCT e.source_node_id
              FROM edges e
              JOIN edge_types et ON e.edge_type_id = et.id
              WHERE e.target_node_id = ?1
              AND et.name IN ('esm_imports', 'imports', 'py_imports', 'py_reexports')
              LIMIT 100
            ),
            total_importers AS (
              SELECT COUNT(*) as cnt FROM importers
            ),
            co_imported_files AS (
              SELECT e.target_node_id as node_id, COUNT(DISTINCT e.source_node_id) as shared_count
              FROM edges e
              JOIN edge_types et ON e.edge_type_id = et.id
              JOIN importers i ON e.source_node_id = i.source_node_id
              WHERE et.name IN ('esm_imports', 'imports', 'py_imports', 'py_reexports')
              AND e.target_node_id != ?2
              GROUP BY e.target_node_id
            )
            SELECT cif.node_id, cif.shared_count, ti.cnt as total_importers
            FROM co_imported_files cif, total_importers ti
            ORDER BY cif.shared_count DESC
            LIMIT 50
        ";
        let rows: Vec<(i64, i64, i64)> = {
            let mut stmt = conn
                .prepare_cached(SQL_SHARED_IMPORTERS)
                .map_err(TraceError::db)?;
            let mapped = stmt
                .query_map(params![target_file_node, target_file_node], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(row.map_err(TraceError::db)?);
            }
            out
        };
        if !rows.is_empty() {
            let node_ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
            let refs: HashMap<i64, (String, i64)> = store::get_node_refs_rows(conn, &node_ids)?
                .into_iter()
                .map(|r| (r.id, (r.node_type, r.ref_id)))
                .collect();
            let mut file_node_map: HashMap<i64, (i64, i64)> = HashMap::new();
            let mut co_file_ids: Vec<i64> = Vec::new();
            for (node_id, shared, total) in &rows {
                if let Some((node_type, ref_id)) = refs.get(node_id) {
                    if node_type == "file" && !file_node_map.contains_key(ref_id) {
                        file_node_map.insert(*ref_id, (*shared, *total));
                        co_file_ids.push(*ref_id);
                    }
                }
            }
            if !co_file_ids.is_empty() {
                let all_co_symbols = store::get_symbol_ids_by_file_ids(conn, &co_file_ids)?;
                for (sym_id, sym_file_id) in all_co_symbols {
                    if sym_id == target.id {
                        continue;
                    }
                    let Some((shared, total)) = file_node_map.get(&sym_file_id) else {
                        continue;
                    };
                    let shared_score = if *total > 0 {
                        *shared as f64 / *total as f64
                    } else {
                        0.0
                    };
                    let idx = ensure_entry(&mut scores, &mut index, sym_id);
                    if shared_score > scores[idx].shared_importers {
                        scores[idx].shared_importers = shared_score;
                    }
                }
            }
        }
    }

    // 3. Name-token overlap.
    let candidate_ids: Vec<i64> = scores.iter().map(|s| s.symbol_db_id).collect();
    let candidate_symbols: HashMap<i64, store::RelatedSymbolRow> =
        store::get_related_symbols_by_ids(conn, &candidate_ids)?
            .into_iter()
            .map(|s| (s.id, s))
            .collect();
    let candidate_file_ids: Vec<i64> = candidate_symbols
        .values()
        .map(|s| s.file_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let file_map: HashMap<i64, String> = store::get_file_paths_by_ids(conn, &candidate_file_ids)?
        .into_iter()
        .collect();
    let target_tokens = tokenize_name(&target.name);
    for entry in &mut scores {
        if let Some(sym) = candidate_symbols.get(&entry.symbol_db_id) {
            let overlap = jaccard(&target_tokens, &tokenize_name(&sym.name));
            if overlap > 0.0 {
                entry.name_overlap = overlap;
            }
        }
    }

    let mut results: Vec<(f64, Value)> = Vec::new();
    for entry in &scores {
        let Some(sym) = candidate_symbols.get(&entry.symbol_db_id) else {
            continue;
        };
        if common::is_synthetic_module_wrapper(&sym.name) {
            continue;
        }
        let composite =
            entry.co_location * 0.3 + entry.shared_importers * 0.5 + entry.name_overlap * 0.2;
        if composite <= 0.0 {
            continue;
        }
        let file_path = file_map.get(&sym.file_id).cloned().unwrap_or_default();
        let mut m = Map::new();
        m.insert("symbol_id".into(), json!(sym.symbol_id));
        m.insert("name".into(), json!(sym.name));
        m.insert("kind".into(), json!(sym.kind));
        m.insert("file".into(), json!(file_path));
        m.insert("line".into(), json!(sym.line_start));
        m.insert("score".into(), common::num(common::round3(composite)));
        m.insert(
            "signals".into(),
            json!({
                "co_location": common::num(common::round3(entry.co_location)),
                "shared_importers": common::num(common::round3(entry.shared_importers)),
                "name_overlap": common::num(common::round3(entry.name_overlap)),
            }),
        );
        results.push((common::round3(composite), Value::Object(m)));
    }
    results.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let related: Vec<Value> = results
        .into_iter()
        .take(max_results)
        .map(|(_, v)| v)
        .collect();

    let payload = json!({
        "target": {
            "symbol_id": target.symbol_id,
            "name": target.name,
            "file": target_file.path,
        },
        "related": related,
    });
    Ok(strip_nulls(payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenize_name_splits_camel_and_snake_and_jaccard() {
        let a = tokenize_name("applyDiscount");
        assert!(a.contains("apply") && a.contains("discount"));
        let b = tokenize_name("discount_apply");
        assert_eq!(jaccard(&a, &b), 1.0);
        let c = tokenize_name("x");
        assert!(c.is_empty());
        assert_eq!(jaccard(&a, &c), 0.0);
        assert_eq!(jaccard(&HashSet::new(), &HashSet::new()), 0.0);
    }
}
