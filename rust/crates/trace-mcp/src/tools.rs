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

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use trace_core::{build_file_outline, FileRow, Result, SymbolRow, TraceError};
use trace_store::{SearchFilter, Store};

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
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value>;
    /// Whether `output_format: "toon"` is encoded by the server for this tool.
    fn supports_toon(&self) -> bool {
        false
    }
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
    /// Registry with the tools ported in the vertical slice.
    pub fn with_builtin() -> Self {
        Self {
            tools: vec![
                Box::new(GetOutlineTool),
                Box::new(GetSymbolTool),
                Box::new(SearchTool),
                Box::new(crate::presets::LoadToolsTool),
            ],
        }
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

    /// One `tools/list` entry: metadata, annotations and the always-load stamp.
    pub fn tool_entry(&self, tool: &dyn Tool) -> Value {
        let mut entry = Map::new();
        entry.insert("name".into(), json!(tool.name()));
        entry.insert("description".into(), json!(tool.description()));
        entry.insert("inputSchema".into(), tool.input_schema());
        entry.insert(
            "annotations".into(),
            crate::annotations::annotations_for(tool.name()),
        );
        if crate::presets::is_always_load_tool(tool.name()) {
            entry.insert("_meta".into(), json!({ "anthropic/alwaysLoad": true }));
        }
        Value::Object(entry)
    }

    /// `tools/list` result payload (all registered tools).
    pub fn tools_list(&self) -> Value {
        self.tools_list_filtered(|_| true)
    }

    /// `tools/list` result payload filtered to the session's advertised surface.
    pub fn tools_list_filtered(&self, filter: impl Fn(&str) -> bool) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .filter(|tool| filter(tool.name()))
            .map(|tool| self.tool_entry(tool.as_ref()))
            .collect();
        json!({ "tools": tools })
    }

    /// `load_tools` entry in its response `tools` array (`input_schema` is
    /// snake_case there, matching TS `runLoadTools`).
    pub fn load_tools_descriptor(&self, name: &str) -> Option<Value> {
        let tool = self.get(name)?;
        Some(json!({
            "name": tool.name(),
            "description": tool.description(),
            "input_schema": tool.input_schema(),
        }))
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

// ── get_outline ────────────────────────────────────────────────────────────

pub struct GetOutlineTool;

const GET_OUTLINE_DESCRIPTION: &str = "Get all symbols for a file (signatures only, no bodies) — cheaper than Read for understanding a file before editing. Follow up with get_symbol to read one symbol's source. `nested: true` expands large top-level symbols (default ≥100 LOC) into inner declarations, each carrying `parentId` + `depth` (max 3). Accepts project-relative or absolute file paths. For files in other registered projects, use call_project_tool. Read-only. Returns JSON: { path, language, symbols: [{ symbolId, name, kind, signature, lineStart, lineEnd, parentId?, depth? }] }. Supports `output_format: \"toon\"`.";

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
                    "type": "string",
                    "enum": ["minimal", "medium", "full"],
                    "description": "Response detail level; minimal returns { name, kind, line } per symbol"
                },
                "nested": {
                    "type": "boolean",
                    "description": "Walk the body of each top-level symbol past min_loc_for_nesting and emit inner declarations as extra rows carrying `parentId` + `depth`. Default false. (Not ported in the Rust slice.)"
                },
                "min_loc_for_nesting": {
                    "type": "integer",
                    "minimum": 10,
                    "maximum": 10000,
                    "description": "Minimum (line_end - line_start) for a top-level symbol to be expanded when nested=true. Default 100."
                },
                "output_format": {
                    "type": "string",
                    "enum": ["json", "toon", "markdown"],
                    "description": "\"json\" (default) or \"toon\" (lossless, 30-60% fewer tokens). \"markdown\" behaves as json here."
                }
            },
            "required": ["path"]
        })
    }

    fn supports_toon(&self) -> bool {
        true
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = require_object(args)?;
        let path = require_str(args, "path")?;
        if path.trim().is_empty() {
            return Err(TraceError::InvalidInput("path must not be empty".into()));
        }
        if optional_bool(args, "nested")?.unwrap_or(false) {
            return Err(TraceError::Unsupported(
                "get_outline nested=true is not ported yet (work package: navigation parity)"
                    .into(),
            ));
        }
        let file = resolve_file(&ctx.store, &ctx.project_root, path)?;
        let symbols = ctx.store.get_symbols_by_file(file.id)?;
        let minimal = matches!(
            optional_str(args, "detail_level")?.as_deref(),
            Some("minimal")
        );
        if minimal {
            let compact: Vec<Value> = symbols
                .iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "kind": s.kind,
                        "line": s.line_start,
                    })
                })
                .collect();
            Ok(json!({
                "path": file.path,
                "language": file.language,
                "symbols": compact,
            }))
        } else {
            let outline = build_file_outline(&file, &symbols);
            to_value(&outline)
        }
    }
}

// ── get_symbol ─────────────────────────────────────────────────────────────

pub struct GetSymbolTool;

const GET_SYMBOL_DESCRIPTION: &str = "Look up a symbol by symbol_id or FQN and return its source code. Use instead of Read when you need one specific function/class/method — returns only the symbol, not the whole file. For multiple symbols at once, prefer get_context_bundle. Read-only. Returns JSON: { symbol_id, name, kind, fqn, signature, file, line_start, line_end, source }.";

impl Tool for GetSymbolTool {
    fn name(&self) -> &'static str {
        "get_symbol"
    }

    fn description(&self) -> &'static str {
        GET_SYMBOL_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "symbol_id": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 512,
                    "description": "The symbol_id to look up"
                },
                "fqn": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 512,
                    "description": "The fully qualified name to look up"
                },
                "max_lines": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10000,
                    "description": "Truncate source to this many lines (omit for full source)"
                },
                "verify_against_git": {
                    "type": "boolean",
                    "description": "Compare the indexed source against the current git HEAD slice; mismatches set `git_mismatch: true` in the response. (Accepted but skipped in the Rust slice: git verification not ported yet.)"
                }
            }
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = require_object(args)?;
        let symbol_id = optional_str(args, "symbol_id")?;
        let fqn = optional_str(args, "fqn")?;
        let input = symbol_id.as_deref().or(fqn.as_deref()).ok_or_else(|| {
            TraceError::InvalidInput("one of `symbol_id` or `fqn` is required".into())
        })?;
        let max_lines = optional_i64(args, "max_lines")?;
        if let Some(max) = max_lines {
            if !(1..=10000).contains(&max) {
                return Err(TraceError::InvalidInput(
                    "max_lines must be between 1 and 10000".into(),
                ));
            }
        }
        let _verify_against_git = optional_bool(args, "verify_against_git")?;

        let (symbol, file) = resolve_symbol(&ctx.store, input)?;
        let mut source = read_symbol_source(&ctx.project_root, &file, &symbol);
        let mut truncated = false;
        if let Some(max) = max_lines {
            let lines: Vec<&str> = source.split('\n').collect();
            if lines.len() as i64 > max {
                source = format!("{}\n// ... truncated", lines[..max as usize].join("\n"));
                truncated = true;
            }
        }

        let mut payload = Map::new();
        payload.insert("symbol_id".into(), json!(symbol.symbol_id));
        payload.insert("name".into(), json!(symbol.name));
        payload.insert("kind".into(), json!(symbol.kind));
        payload.insert("fqn".into(), json!(symbol.fqn));
        payload.insert("signature".into(), json!(symbol.signature));
        payload.insert("summary".into(), json!(symbol.summary));
        payload.insert("file".into(), json!(file.path));
        payload.insert("line_start".into(), json!(symbol.line_start));
        payload.insert("line_end".into(), json!(symbol.line_end));
        payload.insert("source".into(), json!(source));
        if truncated {
            payload.insert("truncated".into(), json!(true));
        }
        Ok(Value::Object(payload))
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
                    "description": "\"json\" (default), \"markdown\" (behaves as json here), or \"toon\" (lossless, 30-60% fewer tokens)."
                }
            },
            "required": ["query"]
        })
    }

    fn supports_toon(&self) -> bool {
        true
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

fn to_value<T: serde::Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value)
        .map_err(|e| TraceError::Parse(format!("json serialization failed: {e}")))
}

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

// ── Path / symbol resolution ───────────────────────────────────────────────

/// Fold an absolute path under `root` (or a `./`-prefixed path) to the
/// repo-relative spelling stored in `files.path`.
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

/// Resolve a file by exact relative path, absolute path, or unique path suffix
/// (mirrors `Store.resolveFile` in `src/db/store.ts`).
fn resolve_file(store: &Store, root: &Path, input: &str) -> Result<FileRow> {
    let rel = fold_to_relative(root, input);
    if let Some(file) = store.get_file_by_path(&rel)? {
        return Ok(file);
    }
    let files = store.list_files()?;
    let suffix = format!("/{rel}");
    let matches: Vec<&FileRow> = files
        .iter()
        .filter(|f| f.path == rel || f.path.ends_with(&suffix))
        .collect();
    match matches.len() {
        0 => Err(TraceError::NotFound(format!(
            "file not found in index: {input}"
        ))),
        1 => Ok(matches[0].clone()),
        _ => Err(TraceError::InvalidInput(format!(
            "ambiguous file path: {input} (matches: {})",
            matches
                .iter()
                .take(5)
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Resolve a symbol by exact `symbol_id`, exact `fqn`, or unique shorthand
/// prefix (`file::Name` → `file::Name#kind`).
fn resolve_symbol(store: &Store, input: &str) -> Result<(SymbolRow, FileRow)> {
    if let Some(symbol) = store.get_symbol_by_symbol_id(input)? {
        return with_file(store, symbol);
    }
    let by_fqn = store.find_symbols_by_fqn(input)?;
    match by_fqn.len() {
        1 => return with_file(store, by_fqn.into_iter().next().unwrap()),
        n if n > 1 => {
            let candidates: Vec<&str> = by_fqn
                .iter()
                .take(5)
                .map(|s| s.symbol_id.as_str())
                .collect();
            return Err(TraceError::InvalidInput(format!(
                "ambiguous fqn '{input}' (matches: {})",
                candidates.join(", ")
            )));
        }
        _ => {}
    }
    let by_prefix = store.find_symbols_by_symbol_prefix(input)?;
    match by_prefix.len() {
        1 => return with_file(store, by_prefix.into_iter().next().unwrap()),
        n if n > 1 => {
            let candidates: Vec<&str> = by_prefix
                .iter()
                .take(5)
                .map(|s| s.symbol_id.as_str())
                .collect();
            return Err(TraceError::InvalidInput(format!(
                "ambiguous symbol '{input}' (matches: {})",
                candidates.join(", ")
            )));
        }
        _ => {}
    }
    Err(TraceError::NotFound(format!("symbol not found: {input}")))
}

fn with_file(store: &Store, symbol: SymbolRow) -> Result<(SymbolRow, FileRow)> {
    let file = store.get_file_by_id(symbol.file_id)?.ok_or_else(|| {
        TraceError::NotFound(format!("file row missing for {}", symbol.symbol_id))
    })?;
    Ok((symbol, file))
}

/// Read the indexed byte range `[byte_start, byte_end)` from the file on disk.
/// Falls back to the stored signature when the file is unavailable or the
/// recorded range no longer fits.
fn read_symbol_source(root: &Path, file: &FileRow, symbol: &SymbolRow) -> String {
    let fallback = || {
        symbol
            .signature
            .clone()
            .unwrap_or_else(|| "// source unavailable".to_string())
    };
    let abs = root.join(&file.path);
    let Ok(bytes) = std::fs::read(&abs) else {
        return fallback();
    };
    let start = symbol.byte_start.max(0) as usize;
    let end = symbol.byte_end.max(0) as usize;
    if start > end || end > bytes.len() || start > bytes.len() {
        return fallback();
    }
    String::from_utf8_lossy(&bytes[start..end]).into_owned()
}
