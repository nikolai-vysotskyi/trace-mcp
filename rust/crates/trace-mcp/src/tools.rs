// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP tool implementations for the vertical slice.
//!
//! Every tool mirrors the name, description, input schema and JSON payload
//! shape of its TypeScript counterpart in `src/tools/register/`:
//! - `get_outline` → `getFileOutline` (`src/tools/navigation/navigation.ts`)
//! - `get_symbol`  → `getSymbol`
//! - `search`      → lexical FTS branch of the `search` tool
//!
//! Tools are registered through the `Tool` trait so parallel workers can add
//! one file per tool family without touching the dispatcher.

pub mod family_framework;
pub mod family_memory;

use std::path::PathBuf;

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::{SearchFilter, Store};

pub mod family_analysis;
pub mod family_core;
pub mod navigation;

pub use navigation::{
    GetChangeImpactTool, GetChangedSymbolsTool, GetContextBundleTool, GetImplementationsTool,
    GetOutlineTool, GetRelatedSymbolsTool, GetSymbolTool, GetTaskContextTool, GetTypeHierarchyTool,
};

/// Shared per-project context passed to tool handlers.
pub struct ToolContext {
    pub project_root: PathBuf,
    pub store: Store,
}

impl ToolContext {
    pub fn new(project_root: impl Into<PathBuf>, store: Store) -> Self {
        Self {
            project_root: trace_core::normalize_abs(&project_root.into()),
            store,
        }
    }
}

/// One MCP tool: metadata + synchronous handler.
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    /// JSON Schema for `tools/call` arguments (`inputSchema` on the wire).
    fn input_schema(&self) -> Value;
    /// Optional MCP `annotations` object emitted in `tools/list` (WP-G owns
    /// global annotation defaults; family workers may supply their own).
    fn annotations(&self) -> Option<Value> {
        None
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value>;
}

/// Ordered registry of available tools. `tools/list` preserves this order.
pub struct ToolRegistry {
    tools: Vec<Box<dyn Tool>>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::with_builtin()
    }
}

impl ToolRegistry {
    /// Registry with the tools ported so far. Order is append-only and
    /// preserved by `tools/list`.
    pub fn with_builtin() -> Self {
        let mut registry = Self {
            tools: vec![
                Box::new(GetOutlineTool),
                Box::new(GetSymbolTool),
                Box::new(SearchTool),
                Box::new(GetRelatedSymbolsTool),
                Box::new(GetChangeImpactTool),
                Box::new(GetContextBundleTool),
                Box::new(GetTaskContextTool),
                Box::new(GetChangedSymbolsTool),
                Box::new(GetTypeHierarchyTool),
                Box::new(GetImplementationsTool),
            ],
        };
        registry.tools.extend(family_memory::builtin_tools());
        crate::tools::family_framework::register(&mut registry);
        family_core::register(&mut registry);
        family_analysis::register(&mut registry);
        registry
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        self.tools.push(tool);
    }

    pub fn get(&self, name: &str) -> Option<&dyn Tool> {
        self.tools
            .iter()
            .find(|t| t.name() == name)
            .map(|t| t.as_ref())
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.tools.iter().map(|t| t.name()).collect()
    }

    /// `tools/list` result payload.
    pub fn tools_list(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|tool| {
                let mut entry = json!({
                    "name": tool.name(),
                    "description": tool.description(),
                    "inputSchema": tool.input_schema(),
                });
                if let Some(annotations) = tool.annotations() {
                    entry["annotations"] = annotations;
                }
                entry
            })
            .collect();
        json!({ "tools": tools })
    }

    /// Dispatch a `tools/call` invocation to the named tool.
    pub fn call(&self, ctx: &ToolContext, name: &str, args: &Value) -> Result<Value> {
        let tool = self
            .get(name)
            .ok_or_else(|| TraceError::InvalidInput(format!("unknown tool: {name}")))?;
        if !args.is_object() && !args.is_null() {
            return Err(TraceError::InvalidInput(
                "tool arguments must be a JSON object".to_string(),
            ));
        }
        tool.call(ctx, args)
    }
}

// ── search ─────────────────────────────────────────────────────────────────

pub struct SearchTool;

const SEARCH_DESCRIPTION: &str = "Search symbols by name, kind, or text. Use instead of Grep for functions, classes, methods, variables. For raw text/comment search use search_text; for references to a known symbol use find_usages. Read-only. Returns JSON: { items: [{ symbol_id, name, kind, fqn, signature, file, line, score }], total, search_mode } — mode-specific shape when mode!=single. Supports `output_format: \"toon\"`.";

impl Tool for SearchTool {
    fn name(&self) -> &'static str {
        "search"
    }

    fn description(&self) -> &'static str {
        SEARCH_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 500,
                    "description": "Search query"
                },
                "kind": {
                    "type": "string",
                    "maxLength": 64,
                    "description": "Filter by symbol kind (class, method, function, etc.)"
                },
                "language": {
                    "type": "string",
                    "maxLength": 64,
                    "description": "Filter by language"
                },
                "file_pattern": {
                    "type": "string",
                    "maxLength": 512,
                    "description": "Filter by file path pattern"
                },
                "implements": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Filter to classes implementing this interface (not ported in the Rust slice)"
                },
                "extends": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Filter to classes/interfaces extending this name (not ported in the Rust slice)"
                },
                "decorator": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Filter to symbols carrying this decorator/annotation/attribute (not ported in the Rust slice)"
                },
                "fuzzy": {
                    "type": "boolean",
                    "description": "Typo-tolerant search. Auto-enabled when exact search returns 0 results. (Fuzzy matching not ported in the Rust slice.)"
                },
                "fuzzy_threshold": {
                    "type": "number",
                    "minimum": 0,
                    "maximum": 1,
                    "description": "[fuzzy] Min trigram similarity (default 0.3)"
                },
                "max_edit_distance": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10,
                    "description": "[fuzzy] Max edit distance (default 3)"
                },
                "semantic": {
                    "type": "string",
                    "enum": ["auto", "on", "off", "only"],
                    "description": "auto (default): hybrid if AI available. on: force hybrid. off: lexical-only. only: pure vector. Non-\"off\" needs an AI provider. (Rust slice: lexical only; auto behaves as off.)"
                },
                "semantic_weight": {
                    "type": "number",
                    "minimum": 0,
                    "maximum": 1,
                    "description": "[semantic] 0 = lexical only, 0.5 = balanced (default), 1 = vector only."
                },
                "fusion": {
                    "type": "boolean",
                    "description": "Enable Signal Fusion — WRR ranking across lexical, structural, similarity, and identity channels."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 500,
                    "description": "Max results (default 20)"
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 50000,
                    "description": "Offset for pagination"
                },
                "mode": {
                    "type": "string",
                    "enum": ["single", "tiered", "drill", "flat", "get"],
                    "description": "single (default): top-K. tiered: high/medium/low buckets. drill: scoped to drill_from. flat: raw FTS. get: exact lookup. Omit to auto-pick. (Rust slice supports single and flat.)"
                },
                "drill_from": {
                    "type": "string",
                    "maxLength": 512,
                    "description": "[mode=\"drill\"] File path or symbol_id to restrict results to."
                },
                "retriever": {
                    "type": "string",
                    "description": "Run one named retrieval algorithm instead of the mode dispatcher. (Not ported in the Rust slice.)"
                },
                "detail_level": {
                    "type": "string",
                    "enum": ["minimal", "medium", "full"],
                    "description": "Response detail level; minimal compacts items to { name, kind, file, line }"
                },
                "output_format": {
                    "type": "string",
                    "enum": ["json", "toon", "markdown"],
                    "description": "\"json\" (default) or \"toon\" (30-60% fewer tokens). TOON encoding is not ported yet; the slice answers JSON."
                }
            },
            "required": ["query"]
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = require_object(args)?;
        let query = require_str(args, "query")?;
        if query.chars().count() > 500 {
            return Err(TraceError::InvalidInput(
                "query must be at most 500 characters".into(),
            ));
        }
        let kind = optional_str(args, "kind")?;
        let language = optional_str(args, "language")?;
        let file_pattern = optional_str(args, "file_pattern")?.map(|p| glob_to_like(&p));
        let limit = optional_i64(args, "limit")?.unwrap_or(20);
        let offset = optional_i64(args, "offset")?.unwrap_or(0);
        if !(1..=500).contains(&limit) {
            return Err(TraceError::InvalidInput(
                "limit must be between 1 and 500".into(),
            ));
        }
        if !(0..=50000).contains(&offset) {
            return Err(TraceError::InvalidInput(
                "offset must be between 0 and 50000".into(),
            ));
        }

        // Explicitly reject parameters whose semantics are not ported yet
        // instead of silently ignoring them.
        if optional_str(args, "implements")?.is_some()
            || optional_str(args, "extends")?.is_some()
            || optional_str(args, "decorator")?.is_some()
        {
            return Err(TraceError::Unsupported(
                "search filters implements/extends/decorator are not ported yet (work package: retrieval parity)"
                    .into(),
            ));
        }
        if optional_str(args, "retriever")?.is_some() {
            return Err(TraceError::Unsupported(
                "search retriever=<name> is not ported yet".into(),
            ));
        }
        if let Some(mode) = optional_str(args, "mode")? {
            if !matches!(mode.as_str(), "single" | "flat") {
                return Err(TraceError::Unsupported(format!(
                    "search mode \"{mode}\" is not ported yet (Rust slice supports single/flat)"
                )));
            }
        }
        if optional_bool(args, "fuzzy")?.unwrap_or(false)
            || has_non_null(args, "fuzzy_threshold")
            || has_non_null(args, "max_edit_distance")
        {
            return Err(TraceError::Unsupported(
                "search fuzzy matching is not ported yet".into(),
            ));
        }
        match optional_str(args, "semantic")?.as_deref() {
            None | Some("off") | Some("auto") => {}
            Some(other) => {
                return Err(TraceError::Unsupported(format!(
                    "search semantic=\"{other}\" requires the AI pipeline, which is not ported yet"
                )));
            }
        }
        if optional_bool(args, "fusion")?.unwrap_or(false) {
            return Err(TraceError::Unsupported(
                "search fusion=true is not ported yet".into(),
            ));
        }

        let filter = SearchFilter {
            kind,
            language,
            file_pattern,
        };
        let outcome = ctx
            .store
            .search_symbols(query, &filter, limit as usize, offset as usize)?;
        let minimal = matches!(
            optional_str(args, "detail_level")?.as_deref(),
            Some("minimal")
        );

        let items: Vec<Value> = if minimal {
            outcome
                .hits
                .iter()
                .map(|hit| {
                    json!({
                        "name": hit.symbol.name,
                        "kind": hit.symbol.kind,
                        "file": hit.file.path,
                        "line": hit.symbol.line_start,
                    })
                })
                .collect()
        } else {
            outcome
                .hits
                .iter()
                .map(|hit| {
                    let score = (hit.score * 10000.0).round() / 10000.0;
                    json!({
                        "symbol_id": hit.symbol.symbol_id,
                        "name": hit.symbol.name,
                        "kind": hit.symbol.kind,
                        "fqn": hit.symbol.fqn,
                        "signature": hit.symbol.signature,
                        "summary": hit.symbol.summary,
                        "file": hit.file.path,
                        "line": hit.symbol.line_start,
                        "score": score,
                    })
                })
                .collect()
        };

        Ok(json!({
            "items": items,
            "total": outcome.total,
            "search_mode": "single",
        }))
    }
}

// ── Argument helpers ───────────────────────────────────────────────────────

fn require_object(args: &Value) -> Result<&Map<String, Value>> {
    match args {
        Value::Object(map) => Ok(map),
        Value::Null => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
        _ => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
    }
}

fn require_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.as_str()),
        Some(Value::String(_)) => Err(TraceError::InvalidInput(format!("{key} must not be empty"))),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn optional_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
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

fn optional_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a boolean"))),
    }
}

fn has_non_null(args: &Map<String, Value>, key: &str) -> bool {
    matches!(args.get(key), Some(v) if !v.is_null())
}

fn optional_i64(args: &Map<String, Value>, key: &str) -> Result<Option<i64>> {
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

/// Convert a `file_pattern` into a SQL LIKE pattern, mirroring TS
/// `filePatternToLike()` (`src/db/fts.ts`): wildcard-free patterns are wrapped
/// in `%...%` so a plain filename matches anywhere in the path; otherwise
/// `*` → `%` and `?` → `_`.
fn glob_to_like(pattern: &str) -> String {
    if !pattern.contains(['*', '?']) {
        return format!("%{pattern}%");
    }
    pattern.replace('*', "%").replace('?', "_")
}
