// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_type_hierarchy` and `get_implementations` — heritage introspection over
//! symbol metadata (`extends`/`implements`) and `symbol_heritage`.

use std::collections::HashSet;
use std::time::Instant;

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use trace_core::{Result, SymbolRow, TraceError};
use trace_store::Store;

use crate::tools::{Tool, ToolContext};

use super::common::{self, strip_nulls};
use super::store;

const GET_TYPE_HIERARCHY_DESCRIPTION: &str = "Walk TypeScript class/interface hierarchy: ancestors (what it extends/implements) and descendants (what extends/implements it). Use to understand inheritance trees. For a flat list of implementations only use get_implementations instead. Read-only. Returns JSON: { name, ancestors: [...], descendants: [...] }.";

const GET_IMPLEMENTATIONS_DESCRIPTION: &str = "Find all classes that implement or extend a given interface or base class. Use when you know the interface name. For full hierarchy tree (ancestors + descendants) use get_type_hierarchy instead. Read-only. Returns JSON: { implementations: [{ symbol_id, name, kind, file, line }], total }.";

const TOOL_SUGGESTION_TYPE_HIERARCHY: &str = "This name has no parents (extends/implements) and no descendants in the indexed codebase. Either it is a standalone class/interface, or the name does not match any indexed type.";
const TOOL_SUGGESTION_IMPLEMENTATIONS: &str = "No classes implement or extend this name. It may be unused, an external type, or the indexer did not capture the heritage relation.";

const COMMON_NAMES: &[&str] = &[
    "push",
    "pop",
    "shift",
    "unshift",
    "slice",
    "splice",
    "concat",
    "join",
    "map",
    "filter",
    "reduce",
    "forEach",
    "find",
    "some",
    "every",
    "includes",
    "indexOf",
    "sort",
    "get",
    "set",
    "has",
    "delete",
    "clear",
    "add",
    "size",
    "keys",
    "values",
    "entries",
    "then",
    "catch",
    "finally",
    "resolve",
    "reject",
    "all",
    "race",
    "allSettled",
    "init",
    "start",
    "stop",
    "run",
    "next",
    "prev",
    "open",
    "close",
    "read",
    "write",
    "send",
    "receive",
    "load",
    "save",
    "create",
    "update",
    "destroy",
    "render",
    "mount",
    "unmount",
    "on",
    "off",
    "emit",
    "toString",
    "valueOf",
    "len",
    "str",
    "int",
    "list",
    "dict",
    "tuple",
    "append",
    "extend",
    "remove",
    "print",
    "range",
    "iter",
    "__init__",
    "__str__",
    "__repr__",
];

// ── get_type_hierarchy ──────────────────────────────────────────────────────

pub struct GetTypeHierarchyTool;

impl Tool for GetTypeHierarchyTool {
    fn name(&self) -> &'static str {
        "get_type_hierarchy"
    }

    fn description(&self) -> &'static str {
        GET_TYPE_HIERARCHY_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Class or interface name (e.g. \"LanguagePlugin\", \"Store\")"
                },
                "max_depth": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 20,
                    "description": "Max traversal depth (default 10)"
                }
            },
            "required": ["name"]
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let name = common::require_str(args, "name")?;
        if name.chars().count() > 256 {
            return Err(TraceError::InvalidInput(
                "name must be at most 256 characters".into(),
            ));
        }
        let max_depth = common::optional_int(args, "max_depth", 1, 20)?.unwrap_or(10);
        let conn = ctx.store.connection();

        let mut ancestors = Vec::new();
        let mut visited = HashSet::new();
        walk_ancestors(conn, name, &mut ancestors, &mut visited, max_depth);
        let mut descendants = Vec::new();
        let mut visited_desc = HashSet::new();
        walk_descendants(conn, name, &mut descendants, &mut visited_desc, max_depth);

        let mut payload = Map::new();
        payload.insert("root".into(), json!(name));
        payload.insert("ancestors".into(), Value::Array(ancestors.clone()));
        payload.insert("descendants".into(), Value::Array(descendants.clone()));
        if ancestors.is_empty() && descendants.is_empty() {
            let stats = ctx.store.stats()?;
            let target = symbol_named(conn, name)?;
            let (kind, occurrences) = match &target {
                Some(sym) if sym.kind == "class" => (
                    Some(sym.kind.as_str()),
                    count_name_occurrences(&ctx.project_root, &ctx.store, name),
                ),
                Some(sym) => (Some(sym.kind.as_str()), 0),
                None => (None, 0),
            };
            let verdict = if target.is_some() {
                "indexed_no_edges"
            } else {
                "not_found"
            };
            let evidence = build_negative_evidence(
                stats.files,
                stats.symbols,
                TOOL_SUGGESTION_TYPE_HIERARCHY,
                verdict,
                Some(name),
                kind,
                occurrences,
            );
            payload.insert("evidence".into(), evidence);
        }
        Ok(strip_nulls(Value::Object(payload)))
    }
}

fn symbol_named(conn: &Connection, name: &str) -> Result<Option<SymbolRow>> {
    if let Some(sym) = store::get_symbol_by_name_kind(conn, name, "class")? {
        return Ok(Some(sym));
    }
    store::get_symbol_by_name_kind(conn, name, "interface")
}

fn lookup_named_kind(conn: &Connection, name: &str, kind: &str) -> Option<(SymbolRow, String)> {
    match store::get_symbol_with_file_by_name_kind(conn, name, kind) {
        Ok(Some((sym, file))) => Some((sym, file.path)),
        Ok(None) => match store::get_symbol_by_name_kind(conn, name, kind) {
            Ok(Some(sym)) => Some((sym, String::new())),
            _ => None,
        },
        Err(_) => None,
    }
}

fn lookup_named_symbol(conn: &Connection, name: &str) -> Option<(SymbolRow, String)> {
    lookup_named_kind(conn, name, "class").or_else(|| lookup_named_kind(conn, name, "interface"))
}

fn lookup_interface_symbol(conn: &Connection, name: &str) -> Option<(SymbolRow, String)> {
    lookup_named_kind(conn, name, "interface")
}

fn parse_meta(raw: Option<&str>) -> Map<String, Value> {
    raw.and_then(|r| serde_json::from_str::<Value>(r).ok())
        .and_then(|v| match v {
            Value::Object(m) => Some(m),
            _ => None,
        })
        .unwrap_or_default()
}

fn string_list(meta: &Map<String, Value>, key: &str, allow_string: bool) -> Vec<String> {
    match meta.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Value::String(s)) if allow_string => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn walk_ancestors(
    conn: &Connection,
    name: &str,
    result: &mut Vec<Value>,
    visited: &mut HashSet<String>,
    depth: i64,
) {
    walk_ancestors_prefetched(conn, name, None, result, visited, depth);
}

fn walk_ancestors_prefetched(
    conn: &Connection,
    name: &str,
    prefetched: Option<&(SymbolRow, String)>,
    result: &mut Vec<Value>,
    visited: &mut HashSet<String>,
    depth: i64,
) {
    if depth <= 0 || visited.contains(name) {
        return;
    }
    visited.insert(name.to_string());
    let owned;
    let Some((sym, _)) = (match prefetched {
        Some(hit) => Some(hit),
        None => {
            owned = lookup_named_symbol(conn, name);
            owned.as_ref()
        }
    }) else {
        return;
    };
    let meta = parse_meta(sym.metadata.as_deref());
    let ext_names = string_list(&meta, "extends", true);
    let impl_names = string_list(&meta, "implements", false);

    for parent_name in ext_names {
        let parent = lookup_named_symbol(conn, &parent_name);
        let mut node = Map::new();
        node.insert("name".into(), json!(parent_name));
        node.insert("kind".into(), json!("unknown"));
        node.insert("symbol_id".into(), json!(""));
        node.insert("file".into(), json!(""));
        node.insert("line".into(), json!(null));
        node.insert("relation".into(), json!("extends"));
        let mut children: Vec<Value> = Vec::new();
        walk_ancestors_prefetched(
            conn,
            &parent_name,
            parent.as_ref(),
            &mut children,
            visited,
            depth - 1,
        );
        node.insert("children".into(), Value::Array(children));
        if let Some((parent_sym, parent_file)) = parent {
            node.insert("kind".into(), json!(parent_sym.kind));
            node.insert("symbol_id".into(), json!(parent_sym.symbol_id));
            node.insert("file".into(), json!(parent_file));
            node.insert("line".into(), json!(parent_sym.line_start));
        }
        result.push(Value::Object(node));
    }

    for iface_name in impl_names {
        let prefetched_iface = lookup_named_symbol(conn, &iface_name);
        let mut node = Map::new();
        node.insert("name".into(), json!(iface_name));
        node.insert("kind".into(), json!("interface"));
        node.insert("symbol_id".into(), json!(""));
        node.insert("file".into(), json!(""));
        node.insert("line".into(), json!(null));
        node.insert("relation".into(), json!("implements"));
        let mut children: Vec<Value> = Vec::new();
        walk_ancestors_prefetched(
            conn,
            &iface_name,
            prefetched_iface.as_ref(),
            &mut children,
            visited,
            depth - 1,
        );
        node.insert("children".into(), Value::Array(children));
        let fill_iface = if prefetched_iface
            .as_ref()
            .is_some_and(|(sym, _)| sym.kind == "interface")
        {
            prefetched_iface
        } else {
            lookup_interface_symbol(conn, &iface_name)
        };
        if let Some((iface, iface_file)) = fill_iface {
            node.insert("symbol_id".into(), json!(iface.symbol_id));
            node.insert("file".into(), json!(iface_file));
            node.insert("line".into(), json!(iface.line_start));
        }
        result.push(Value::Object(node));
    }
}

fn walk_descendants(
    conn: &Connection,
    name: &str,
    result: &mut Vec<Value>,
    visited: &mut HashSet<String>,
    depth: i64,
) {
    if depth <= 0 || visited.contains(name) {
        return;
    }
    visited.insert(name.to_string());
    let Ok(implementors) = store::find_implementors(conn, name) else {
        return;
    };
    for row in implementors {
        let meta = parse_meta(row.symbol.metadata.as_deref());
        let relation = match meta.get("implements") {
            Some(Value::Array(items)) if items.iter().any(|v| v.as_str() == Some(name)) => {
                "implements"
            }
            _ => "extends",
        };
        let mut children: Vec<Value> = Vec::new();
        walk_descendants(conn, &row.symbol.name, &mut children, visited, depth - 1);
        let mut node = Map::new();
        node.insert("name".into(), json!(row.symbol.name));
        node.insert("kind".into(), json!(row.symbol.kind));
        node.insert("symbol_id".into(), json!(row.symbol.symbol_id));
        node.insert("file".into(), json!(row.file_path));
        node.insert("line".into(), json!(row.symbol.line_start));
        node.insert("relation".into(), json!(relation));
        node.insert("children".into(), Value::Array(children));
        result.push(Value::Object(node));
    }
}

// ── get_implementations ─────────────────────────────────────────────────────

pub struct GetImplementationsTool;

impl Tool for GetImplementationsTool {
    fn name(&self) -> &'static str {
        "get_implementations"
    }

    fn description(&self) -> &'static str {
        GET_IMPLEMENTATIONS_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Interface or base class name (e.g. UserRepositoryInterface)"
                }
            },
            "required": ["name"]
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let name = common::require_str(args, "name")?;
        if name.chars().count() > 256 {
            return Err(TraceError::InvalidInput(
                "name must be at most 256 characters".into(),
            ));
        }
        let conn = ctx.store.connection();
        let rows = store::find_implementors(conn, name)?;
        let mut implementors = Vec::new();
        for row in &rows {
            let meta = parse_meta(row.symbol.metadata.as_deref());
            let imp = meta.get("implements");
            let ext = meta.get("extends");
            let mut relation = "extends";
            let mut via: Option<Value> = ext.cloned();
            if let Some(Value::Array(items)) = imp {
                if items.iter().any(|v| v.as_str() == Some(name)) {
                    relation = "implements";
                    via = Some(Value::Array(items.clone()));
                }
            }
            let mut item = Map::new();
            item.insert("symbol_id".into(), json!(row.symbol.symbol_id));
            item.insert("name".into(), json!(row.symbol.name));
            item.insert("kind".into(), json!(row.symbol.kind));
            item.insert("signature".into(), json!(row.symbol.signature));
            item.insert("file".into(), json!(row.file_path));
            item.insert("line".into(), json!(row.symbol.line_start));
            item.insert("relation".into(), json!(relation));
            if let Some(v) = via {
                item.insert("via".into(), v);
            }
            implementors.push(Value::Object(item));
        }
        let total = implementors.len();
        let mut payload = Map::new();
        payload.insert("target".into(), json!(name));
        payload.insert("implementors".into(), Value::Array(implementors));
        payload.insert("total".into(), json!(total));
        if total == 0 {
            let stats = ctx.store.stats()?;
            let target = symbol_named(conn, name)?;
            let (kind, occurrences) = match &target {
                Some(sym) if sym.kind == "class" => (
                    Some(sym.kind.as_str()),
                    count_name_occurrences(&ctx.project_root, &ctx.store, name),
                ),
                Some(sym) => (Some(sym.kind.as_str()), 0),
                None => (None, 0),
            };
            let verdict = if target.is_some() {
                "indexed_no_edges"
            } else {
                "not_found"
            };
            // Reuse the hierarchy evidence shape but with the implementations suggestion.
            let mut evidence = Map::new();
            evidence.insert("scope".into(), json!("full_index"));
            evidence.insert("indexed_files".into(), json!(stats.files));
            evidence.insert("indexed_symbols".into(), json!(stats.symbols));
            evidence.insert("query_expanded".into(), json!(false));
            evidence.insert("verdict".into(), json!(verdict));
            evidence.insert("suggestion".into(), json!(TOOL_SUGGESTION_IMPLEMENTATIONS));
            evidence.insert("symbol".into(), json!(name));
            // Apply resolver-gap upgrade for classes with >2 textual occurrences.
            if verdict == "indexed_no_edges"
                && kind != Some("interface")
                && kind != Some("type")
                && occurrences > 2
                && !COMMON_NAMES.contains(&name)
            {
                evidence.insert("verdict".into(), json!("resolver_gap_suspected"));
                evidence.insert(
                    "suggestion".into(),
                    json!(format!(
                        "Symbol indexed but edges incomplete. search_text finds {occurrences} occurrences of \"{name}\" — the resolver likely missed parametric / dynamic call sites. Confirm with search_text or grep."
                    )),
                );
                evidence.insert("text_occurrences".into(), json!(occurrences));
            }
            payload.insert("evidence".into(), Value::Object(evidence));
        }
        Ok(strip_nulls(Value::Object(payload)))
    }
}

// ── evidence helpers ────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn build_negative_evidence(
    indexed_files: i64,
    indexed_symbols: i64,
    tool_suggestion: &str,
    verdict: &str,
    symbol: Option<&str>,
    symbol_kind: Option<&str>,
    text_occurrences: usize,
) -> Value {
    let mut normalized = verdict.to_string();
    let mut suggestion = tool_suggestion.to_string();
    let mut used_occurrences: Option<usize> = None;
    if normalized == "indexed_no_edges" && text_occurrences > 2 {
        let kind = symbol_kind.unwrap_or("").to_lowercase();
        let common = symbol.map(|s| COMMON_NAMES.contains(&s)).unwrap_or(false);
        if kind != "interface" && kind != "type" && kind != "type_alias" && !common {
            normalized = "resolver_gap_suspected".to_string();
            let bare = symbol.unwrap_or("");
            suggestion = format!(
                "Symbol indexed but edges incomplete. search_text finds {text_occurrences} occurrences of \"{bare}\" — the resolver likely missed parametric / dynamic call sites. Confirm with search_text or grep."
            );
            used_occurrences = Some(text_occurrences);
        }
    }
    let mut evidence = Map::new();
    evidence.insert("scope".into(), json!("full_index"));
    evidence.insert("indexed_files".into(), json!(indexed_files));
    evidence.insert("indexed_symbols".into(), json!(indexed_symbols));
    evidence.insert("query_expanded".into(), json!(false));
    evidence.insert("verdict".into(), json!(normalized));
    evidence.insert("suggestion".into(), json!(suggestion));
    if let Some(sym) = symbol {
        evidence.insert("symbol".into(), json!(sym));
    }
    if let Some(occ) = used_occurrences {
        evidence.insert("text_occurrences".into(), json!(occ));
    }
    Value::Object(evidence)
}

/// Count textual occurrences of `name` across indexed files (word-ish
/// boundaries), capped at 8 and a 800ms time budget.
pub fn count_name_occurrences(root: &std::path::Path, store: &Store, name: &str) -> usize {
    if name.is_empty() {
        return 0;
    }
    let started = Instant::now();
    let Ok(files) = store.list_files() else {
        return 0;
    };
    let needle = name.as_bytes();
    let mut total = 0usize;
    for file in files {
        if started.elapsed().as_millis() > 800 {
            break;
        }
        let Ok(bytes) = std::fs::read(root.join(&file.path)) else {
            continue;
        };
        let mut i = 0usize;
        while i + needle.len() <= bytes.len() {
            if &bytes[i..i + needle.len()] == needle {
                let before_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
                let after = i + needle.len();
                let after_ok = after == bytes.len() || !is_ident_byte(bytes[after]);
                if before_ok && after_ok {
                    total += 1;
                    if total >= 8 {
                        return total;
                    }
                }
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }
    total
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}
