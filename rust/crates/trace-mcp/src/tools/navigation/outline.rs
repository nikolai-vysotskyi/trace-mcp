// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_outline` — file symbol outline with decorators, freshness metadata and
//! optional tree-sitter nested-function expansion (`nested: true`).

use serde_json::{json, Map, Value};
use tree_sitter::{Node, Parser, Tree};

use trace_core::{FileRow, Result, TraceError};

use crate::tools::verdict;
use crate::tools::{Tool, ToolContext};

use super::common::{self, strip_nulls};
use super::resolve;

pub const GET_OUTLINE_DESCRIPTION: &str = "Signatures for every symbol in a file — cheaper than Read before editing. Follow up with get_symbol for the source of one symbol; `nested: true` expands large top-level symbols into inner declarations (max depth 3). Read-only. `detail_level` and `output_format: \"toon\"` supported. `_meta.verdict` says found|absent|partial|degraded.";

const MAX_NESTING_DEPTH: usize = 3;
const TS_FUNCTION_NODE_TYPES: &[&str] = &[
    "function_declaration",
    "function",
    "function_expression",
    "arrow_function",
    "method_definition",
    "generator_function",
    "generator_function_declaration",
];
const PY_FUNCTION_NODE_TYPES: &[&str] = &["function_definition", "lambda"];
const GO_FUNCTION_NODE_TYPES: &[&str] =
    &["function_declaration", "method_declaration", "func_literal"];

fn function_node_types_for(language: &str) -> Option<&'static [&'static str]> {
    match language {
        "typescript" | "javascript" | "tsx" | "jsx" => Some(TS_FUNCTION_NODE_TYPES),
        "python" => Some(PY_FUNCTION_NODE_TYPES),
        "go" => Some(GO_FUNCTION_NODE_TYPES),
        _ => None,
    }
}

pub struct GetOutlineTool;

impl Tool for GetOutlineTool {
    fn name(&self) -> &'static str {
        "get_outline"
    }

    fn description(&self) -> &'static str {
        GET_OUTLINE_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "maxLength": 512,
                    "description": "Relative file path from project root (or absolute path)"
                },
                "detail_level": {
                    "description": "Output verbosity. \"minimal\" saves ~40-60% tokens (drops scores, fqn, signatures, summaries). Use to pick a candidate before get_symbol. Default: \"default\".",
                    "type": "string",
                    "enum": ["minimal", "default", "full"]
                },
                "nested": {
                    "description": "Walk the body of each top-level symbol past min_loc_for_nesting and emit inner declarations as extra rows carrying `parentId` + `depth`. Default false.",
                    "type": "boolean"
                },
                "min_loc_for_nesting": {
                    "description": "Minimum (line_end - line_start) for a top-level symbol to be expanded when nested=true. Default 100.",
                    "type": "integer",
                    "minimum": 10,
                    "maximum": 10000
                },
                "output_format": {
                    "description": "\"json\" (default) or \"toon\" (lossless, 30-60% fewer tokens). \"markdown\" is unsupported here and behaves as json.",
                    "type": "string",
                    "enum": ["json", "markdown", "toon", "auto"]
                }
            },
            "required": ["path"]
        })
    }

    fn supports_toon(&self) -> bool {
        true
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let path = common::require_str(args, "path")?;
        if common::exceeds_char_limit(path, 512) {
            return Err(TraceError::InvalidInput(
                "path must be at most 512 characters".into(),
            ));
        }
        let detail_level = common::optional_str_raw(args, "detail_level", 64)?;
        if let Some(level) = &detail_level {
            if !matches!(level.as_str(), "minimal" | "default" | "full") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid detail_level: {level}"
                )));
            }
        }
        let nested = common::optional_bool(args, "nested")?.unwrap_or(false);
        let min_loc = common::optional_int(args, "min_loc_for_nesting", 10, 10000)?.unwrap_or(100);
        let output_format = common::optional_str_raw(args, "output_format", 32)?;
        if let Some(fmt) = &output_format {
            if !matches!(fmt.as_str(), "json" | "markdown" | "toon" | "auto") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid output_format: {fmt}"
                )));
            }
        }
        let minimal = matches!(detail_level.as_deref(), Some("minimal"));

        let normalized_path = resolve::normalize_to_project_relative(path, &ctx.project_root);
        if !resolve::path_is_confined(&normalized_path, &ctx.project_root) {
            return Err(TraceError::InvalidInput(format!(
                "Path traversal detected: {path}"
            )));
        }

        let conn = ctx.store.connection();
        let file = resolve::resolve_file(conn, &normalized_path)?
            .ok_or_else(|| TraceError::NotFound(format!("'{path}' is not in the index")))?;
        let symbols = super::store::get_outline_symbols_by_file(conn, file.id)?;

        let nesting_language = if nested && file.language.is_some() {
            file.language
                .as_deref()
                .filter(|language| function_node_types_for(language).is_some())
        } else {
            None
        };
        let mut parsed: Option<(String, Tree)> = None;

        let mut rows: Vec<OutlineRow> = Vec::with_capacity(symbols.len());
        for sym in &symbols {
            rows.push(OutlineRow::from_symbol(sym));
            if let Some(language) = nesting_language {
                let (Some(line_start), Some(line_end)) = (sym.line_start, sym.line_end) else {
                    continue;
                };
                if line_end - line_start < min_loc {
                    continue;
                }
                let nested_rows = extract_nested_rows(
                    &ctx.project_root,
                    &file,
                    language,
                    &sym.symbol_id,
                    line_start,
                    line_end,
                    &mut parsed,
                );
                rows.extend(nested_rows);
            }
        }

        let symbols_json = if minimal {
            Value::Array(
                rows.iter()
                    .map(|r| {
                        let mut m = Map::new();
                        m.insert("name".into(), json!(r.name));
                        m.insert("kind".into(), json!(r.kind));
                        m.insert("line".into(), json!(r.line_start));
                        Value::Object(m)
                    })
                    .collect(),
            )
        } else {
            Value::Array(rows.iter().map(OutlineRow::to_json).collect())
        };

        let mut payload = Map::new();
        payload.insert("path".into(), json!(file.path));
        payload.insert("language".into(), json!(file.language));
        payload.insert("symbols".into(), symbols_json);

        let freshness = common::compute_file_freshness(&ctx.project_root, &file);
        if minimal {
            payload.insert("detail_level".into(), json!("minimal"));
        } else {
            payload.insert("_freshness".into(), json!(freshness));
        }

        let unsupported_language = symbols.is_empty()
            && (file.language.is_none()
                || !trace_parse::ParserRegistry::new().supports(&file.path));
        let mut signals = verdict::base_signals(&verdict::StoreCoverage::read(conn));
        signals.match_count = symbols.len();
        signals.stale = Some(freshness != "fresh");
        signals.unsupported_language = unsupported_language;
        verdict::apply_verdict(&mut payload, &signals, minimal);

        Ok(strip_nulls(Value::Object(payload)))
    }

    fn error_payload(&self, ctx: &ToolContext, args: &Value, err: &TraceError) -> Option<Value> {
        if !err.is_not_found() {
            return None;
        }
        let args = args.as_object()?;
        let minimal = args.get("detail_level").and_then(Value::as_str) == Some("minimal");
        let raw_file = args.get("path").and_then(Value::as_str);
        let conn = ctx.store.connection();
        let signals = verdict::lookup_error_signals(conn, &ctx.project_root, false, raw_file);
        Some(verdict::error_payload(err, &signals, minimal))
    }
}

struct OutlineRow {
    symbol_id: String,
    name: String,
    kind: String,
    signature: Option<String>,
    line_start: Option<i64>,
    line_end: Option<i64>,
    decorators: Option<Vec<String>>,
    parent_id: Option<String>,
    depth: Option<i64>,
}

impl OutlineRow {
    fn from_symbol(sym: &super::store::OutlineSymbolRow) -> Self {
        Self {
            symbol_id: sym.symbol_id.clone(),
            name: sym.name.clone(),
            kind: sym.kind.clone(),
            signature: sym.signature.clone(),
            line_start: sym.line_start,
            line_end: sym.line_end,
            decorators: decorators_from_metadata(sym.metadata.as_deref()),
            parent_id: None,
            depth: None,
        }
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("symbolId".into(), json!(self.symbol_id));
        m.insert("name".into(), json!(self.name));
        m.insert("kind".into(), json!(self.kind));
        m.insert("signature".into(), json!(self.signature));
        m.insert("lineStart".into(), json!(self.line_start));
        m.insert("lineEnd".into(), json!(self.line_end));
        if let Some(decs) = &self.decorators {
            if !decs.is_empty() {
                m.insert("decorators".into(), json!(decs));
            }
        }
        if let Some(parent) = &self.parent_id {
            m.insert("parentId".into(), json!(parent));
        }
        if let Some(depth) = self.depth {
            m.insert("depth".into(), json!(depth));
        }
        Value::Object(m)
    }
}

fn decorators_from_metadata(metadata: Option<&str>) -> Option<Vec<String>> {
    let raw = metadata?;
    if !raw.contains("decorators") && !raw.contains("annotations") && !raw.contains("attributes") {
        return None;
    }
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return None;
    };
    for key in ["decorators", "annotations", "attributes"] {
        if let Some(Value::Array(items)) = value.get(key) {
            let decs: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            if !decs.is_empty() {
                return Some(decs);
            }
        }
    }
    None
}

fn ts_language_for(language: &str, file_path: &str) -> Option<tree_sitter::Language> {
    let ext = std::path::Path::new(file_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    if ext == "tsx" || ext == "jsx" {
        return Some(tree_sitter_typescript::LANGUAGE_TSX.into());
    }
    match language {
        "typescript" => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "tsx" => Some(tree_sitter_typescript::LANGUAGE_TSX.into()),
        "javascript" | "jsx" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "python" => Some(tree_sitter_python::LANGUAGE.into()),
        "go" => Some(tree_sitter_go::LANGUAGE.into()),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_nested_rows(
    root: &std::path::Path,
    file: &FileRow,
    language: &str,
    parent_symbol_id: &str,
    parent_line_start: i64,
    parent_line_end: i64,
    parsed: &mut Option<(String, Tree)>,
) -> Vec<OutlineRow> {
    let Some(func_types) = function_node_types_for(language) else {
        return Vec::new();
    };
    if parsed.is_none() {
        let Some(ts_language) = ts_language_for(language, &file.path) else {
            return Vec::new();
        };
        let abs = root.join(&file.path);
        let Ok(bytes) = std::fs::read(&abs) else {
            return Vec::new();
        };
        if bytes.len() > 1024 * 1024 {
            return Vec::new();
        }
        let source = String::from_utf8_lossy(&bytes).into_owned();
        let mut parser = Parser::new();
        if parser.set_language(&ts_language).is_err() {
            return Vec::new();
        }
        let Some(tree) = parser.parse(&source, None) else {
            return Vec::new();
        };
        *parsed = Some((source, tree));
    }
    let Some((source, tree)) = parsed.as_ref() else {
        return Vec::new();
    };
    let Some((start_byte, end_byte)) = line_byte_range(source, parent_line_start, parent_line_end)
    else {
        return Vec::new();
    };
    let root_node = tree.root_node();
    let Some(parent_node) = root_node.descendant_for_byte_range(start_byte, end_byte) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    collect_nested(
        parent_node,
        source,
        func_types,
        parent_line_start,
        parent_line_end,
        MAX_NESTING_DEPTH,
        0,
        &mut candidates,
    );
    candidates
        .into_iter()
        .map(|n| OutlineRow {
            symbol_id: trace_core::nested_symbol_id(parent_symbol_id, n.line_start),
            name: n.name,
            kind: n.kind,
            signature: None,
            line_start: Some(n.line_start),
            line_end: Some(n.line_end),
            decorators: None,
            parent_id: Some(parent_symbol_id.to_string()),
            depth: Some(n.depth),
        })
        .collect()
}

struct NestedCandidate {
    name: String,
    kind: String,
    line_start: i64,
    line_end: i64,
    depth: i64,
}

fn line_byte_range(source: &str, line_start: i64, line_end: i64) -> Option<(usize, usize)> {
    if line_start < 1 || line_end < line_start {
        return None;
    }
    let mut line = 1i64;
    let mut start_byte: Option<usize> = None;
    let mut end_byte: Option<usize> = None;
    if line_start == 1 {
        start_byte = Some(0);
    }
    for (idx, b) in source.bytes().enumerate() {
        if b == b'\n' {
            line += 1;
            if line == line_start {
                start_byte = Some(idx + 1);
            }
            if line == line_end + 1 {
                end_byte = Some(idx);
                break;
            }
        }
    }
    let start = start_byte?;
    let end = end_byte.unwrap_or(source.len()).max(start);
    Some((start, end))
}

#[allow(clippy::too_many_arguments)]
fn collect_nested(
    node: Node<'_>,
    source: &str,
    func_types: &[&str],
    parent_line_start: i64,
    parent_line_end: i64,
    max_depth: usize,
    depth: usize,
    out: &mut Vec<NestedCandidate>,
) {
    if depth >= max_depth {
        return;
    }
    for i in 0..node.child_count() {
        let Some(child) = node.child(i) else {
            continue;
        };
        let kind = child.kind();
        if func_types.contains(&kind) {
            let line_start = child.start_position().row as i64 + 1;
            let line_end = child.end_position().row as i64 + 1;
            if line_start == parent_line_start && line_end == parent_line_end {
                collect_nested(
                    child,
                    source,
                    func_types,
                    parent_line_start,
                    parent_line_end,
                    max_depth,
                    depth,
                    out,
                );
                continue;
            }
            let child_depth = depth + 1;
            if child_depth <= max_depth {
                out.push(NestedCandidate {
                    name: best_effort_name(child, source),
                    kind: kind_for_node(child, kind).to_string(),
                    line_start,
                    line_end,
                    depth: child_depth as i64,
                });
                collect_nested(
                    child,
                    source,
                    func_types,
                    parent_line_start,
                    parent_line_end,
                    max_depth,
                    child_depth,
                    out,
                );
            }
        } else {
            collect_nested(
                child,
                source,
                func_types,
                parent_line_start,
                parent_line_end,
                max_depth,
                depth,
                out,
            );
        }
    }
}

fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

fn best_effort_name(node: Node<'_>, source: &str) -> String {
    if let Some(name) = node.child_by_field_name("name") {
        let text = node_text(name, source);
        if !text.is_empty() {
            return text.to_string();
        }
    }
    if let Some(parent) = node.parent() {
        match parent.kind() {
            "variable_declarator" | "assignment_expression" => {
                let left = parent
                    .child_by_field_name("name")
                    .or_else(|| parent.child_by_field_name("left"));
                if let Some(left) = left {
                    return node_text(left, source).to_string();
                }
            }
            "pair" | "property_definition" => {
                let key = parent
                    .child_by_field_name("key")
                    .or_else(|| parent.child_by_field_name("name"));
                if let Some(key) = key {
                    return node_text(key, source).to_string();
                }
            }
            _ => {}
        }
    }
    "<anonymous>".to_string()
}

fn kind_for_node<'a>(node: Node<'_>, _kind: &'a str) -> &'a str {
    match node.kind() {
        "method_definition" | "method_declaration" => "method",
        "arrow_function" => "arrow_function",
        "function_expression" | "function" | "func_literal" => "function_expression",
        "function_declaration"
        | "function_definition"
        | "generator_function"
        | "generator_function_declaration" => "function",
        "lambda" => "lambda",
        _ => "function",
    }
}
