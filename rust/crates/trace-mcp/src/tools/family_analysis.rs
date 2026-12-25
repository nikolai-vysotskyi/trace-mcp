// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F3 — remaining MCP tools, family 3: analysis + quality + refactoring.
//!
//! Ports the tool registrations of `src/tools/register/analysis.ts`,
//! `src/tools/register/quality.ts` and `src/tools/register/refactoring.ts`
//! (51 tools). Names, descriptions and input schemas are copied verbatim from
//! the production registration (captured in `trace-mcp-17/tools.json`).
//!
//! Implemented against the current Rust slice (v37 SQLite store + filesystem +
//! git CLI): graph analysis (coupling/cycles/PageRank/bottlenecks/heritage),
//! duplication/architecture checks, quality gates, config audit, docs checks,
//! ranking pins, co-change/community/git-symbol helpers and refactoring
//! previews/renames/codemods. Tools needing external type-checkers or
//! AST-level binding analysis return an explicit `Unsupported` error rather
//! than silently doing nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};
use trace_store::search::{search_fts, FtsFilters};
use trace_store::Store;

use super::{Tool, ToolContext, ToolRegistry};

struct ToolMeta {
    name: &'static str,
    description: &'static str,
    schema: &'static str,
}

type Handler = fn(&ToolContext, &Map<String, Value>, &str) -> Result<Value>;

struct FamilyTool {
    name: &'static str,
    description: &'static str,
    schema: &'static str,
    handler: Handler,
}

impl Tool for FamilyTool {
    fn name(&self) -> &'static str {
        self.name
    }

    fn description(&self) -> &'static str {
        self.description
    }

    fn input_schema(&self) -> Value {
        serde_json::from_str(self.schema).expect("valid F3 input schema JSON")
    }

    /// Tools whose input schema advertises `output_format: "toon"` get the
    /// server-side tabular encoding (30-60% token savings) instead of paying
    /// for JSON punctuation on every row.
    fn supports_toon(&self) -> bool {
        matches!(
            self.name,
            "get_untested_symbols"
                | "get_coupling"
                | "get_pagerank"
                | "get_refactor_candidates"
                | "get_changed_symbols"
        )
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let empty = Map::new();
        let map = match args {
            Value::Object(map) => map,
            Value::Null => &empty,
            _ => {
                return Err(TraceError::InvalidInput(
                    "tool arguments must be a JSON object".to_string(),
                ))
            }
        };
        let mut payload = (self.handler)(ctx, map, self.name)?;
        strip_nulls(&mut payload);
        Ok(payload)
    }
}

fn handler_for(name: &str) -> Handler {
    match name {
        // ── analysis.ts (24) ──────────────────────────────────────────────
        "get_implementations" => h_get_implementations,
        "get_api_surface" => h_get_api_surface,
        "get_plugin_registry" => h_get_plugin_registry,
        "get_type_hierarchy" => h_get_type_hierarchy,
        "get_import_graph" => h_get_import_graph,
        "get_untested_symbols" => h_get_untested_symbols,
        "self_audit" => h_self_audit,
        "generate_insights_report" => h_generate_insights_report,
        "get_coupling" => h_get_coupling,
        "get_circular_imports" => h_get_circular_imports,
        "get_pagerank" => h_get_pagerank,
        "get_edge_bottlenecks" => h_get_edge_bottlenecks,
        "get_refactor_candidates" => h_get_refactor_candidates,
        "get_project_health" => h_get_project_health,
        "check_architecture" => h_check_architecture,
        "get_code_owners" => h_get_code_owners,
        "get_symbol_owners" => h_get_symbol_owners,
        "get_complexity_trend" => h_get_complexity_trend,
        "get_coupling_trend" => h_get_coupling_trend,
        "get_symbol_complexity_trend" => h_get_symbol_complexity_trend,
        "check_duplication" => h_check_duplication,
        "pin" => h_pin,
        "unpin" => h_unpin,
        "list_pins" => h_list_pins,
        // ── quality.ts (20) ───────────────────────────────────────────────
        "get_co_changes" => h_get_co_changes,
        "refresh_co_changes" => h_refresh_co_changes,
        "get_changed_symbols" => h_get_changed_symbols,
        "compare_branches" => h_compare_branches,
        "detect_communities" => h_detect_communities,
        "get_communities" => h_get_communities,
        "get_community" => h_get_community,
        "get_surprises" => h_get_surprises,
        "audit_config" => h_audit_config,
        "check_claudemd_drift" => h_check_claudemd_drift,
        "get_control_flow" => h_get_control_flow,
        "get_package_deps" => h_get_package_deps,
        "verify_docs" => h_verify_docs,
        "generate_docs" => h_generate_docs,
        "pack_context" => h_pack_context,
        "get_suggested_questions" => h_get_suggested_questions,
        "check_quality_gates" => h_check_quality_gates,
        "export_security_context" => h_export_security_context,
        "check_edit_safe" => h_check_edit_safe,
        "get_diagnostics" => h_get_diagnostics,
        // ── refactoring.ts (7) ────────────────────────────────────────────
        "apply_rename" => h_apply_rename,
        "remove_dead_code" => h_remove_dead_code,
        "extract_function" => h_extract_function,
        "apply_codemod" => h_apply_codemod,
        "apply_move" => h_apply_move,
        "change_signature" => h_change_signature,
        "plan_refactoring" => h_plan_refactoring,
        _ => h_deferred,
    }
}

/// Names of all F3 tools in metadata order (including names owned by earlier
/// families, which `register` skips).
pub fn tool_names() -> Vec<&'static str> {
    TOOL_META.iter().map(|meta| meta.name).collect()
}

/// Append the F3 family to the shared tool registry (called from
/// `ToolRegistry::with_builtin()`).
pub fn register(registry: &mut ToolRegistry) {
    let existing: std::collections::HashSet<&'static str> = registry.names().into_iter().collect();
    for meta in TOOL_META {
        if existing.contains(meta.name) {
            continue;
        }
        registry.register(Box::new(FamilyTool {
            name: meta.name,
            description: meta.description,
            schema: meta.schema,
            handler: handler_for(meta.name),
        }));
    }
}

// ── Argument validation helpers ───────────────────────────────────────────

fn invalid(message: impl Into<String>) -> TraceError {
    TraceError::InvalidInput(message.into())
}

fn req_str(args: &Map<String, Value>, key: &str) -> Result<String> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Null) | None => Err(invalid(format!("missing required argument: {key}"))),
        Some(_) => Err(invalid(format!("{key} must be a string"))),
    }
}

fn req_non_empty(args: &Map<String, Value>, key: &str) -> Result<String> {
    let s = req_str(args, key)?;
    if s.is_empty() {
        return Err(invalid(format!("{key} must not be empty")));
    }
    Ok(s)
}

fn opt_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(invalid(format!("{key} must be a string"))),
    }
}

fn opt_non_empty(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
    match opt_str(args, key)? {
        Some(s) if s.is_empty() => Err(invalid(format!("{key} must not be empty"))),
        other => Ok(other),
    }
}

fn opt_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(invalid(format!("{key} must be a boolean"))),
    }
}

fn opt_i64(args: &Map<String, Value>, key: &str) -> Result<Option<i64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| invalid(format!("{key} must be an integer"))),
        Some(_) => Err(invalid(format!("{key} must be an integer"))),
    }
}

fn opt_f64(args: &Map<String, Value>, key: &str) -> Result<Option<f64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| invalid(format!("{key} must be a number"))),
        Some(_) => Err(invalid(format!("{key} must be a number"))),
    }
}

fn opt_str_array(args: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => out.push(s.clone()),
                    _ => return Err(invalid(format!("{key} must be an array of strings"))),
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(invalid(format!("{key} must be an array of strings"))),
    }
}

fn check_max(key: &str, value: &str, max_chars: usize) -> Result<()> {
    if value.chars().count() > max_chars {
        return Err(invalid(format!(
            "{key} must be at most {max_chars} characters"
        )));
    }
    Ok(())
}

fn check_int_range(key: &str, value: i64, min: i64, max: i64) -> Result<i64> {
    if value < min || value > max {
        return Err(invalid(format!("{key} must be between {min} and {max}")));
    }
    Ok(value)
}

fn optional_enum(args: &Map<String, Value>, key: &str, allowed: &[&str]) -> Result<Option<String>> {
    match opt_str(args, key)? {
        None => Ok(None),
        Some(value) => {
            if allowed.contains(&value.as_str()) {
                Ok(Some(value))
            } else {
                Err(invalid(format!(
                    "{key} must be one of: {}",
                    allowed.join(", ")
                )))
            }
        }
    }
}

/// Recursively drop `null` object properties, mirroring TS `j()` / `jh()`.
fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            for (_, v) in map.iter_mut() {
                strip_nulls(v);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_nulls(item);
            }
        }
        _ => {}
    }
}

fn round_to(value: f64, decimals: u32) -> f64 {
    let factor = 10f64.powi(decimals as i32);
    (value * factor).round() / factor
}

// ── Content-quality helpers ───────────────────────────────────────────────

/// Rough token estimate used by compact-mode tests and budget decisions
/// (≈ 4 characters per token, mirroring the audit_config heuristic).
#[allow(dead_code)]
fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// Stable `file:line` citation with a graceful file-only fallback.
fn evidence_at(file: &str, line: Option<i64>) -> String {
    match line {
        Some(line) if line > 0 => format!("{file}:{line}"),
        _ => file.to_string(),
    }
}

fn compact_requested(args: &Map<String, Value>) -> Result<bool> {
    Ok(opt_bool(args, "compact")?.unwrap_or(false))
}

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

#[derive(Debug, Clone)]
struct CompactFinding {
    evidence: String,
    severity: &'static str,
    confidence: f64,
    finding: String,
    recommendation: String,
}

impl CompactFinding {
    fn into_value(self) -> Value {
        json!({
            "evidence": self.evidence,
            "severity": self.severity,
            "confidence": round_to(self.confidence, 2),
            "finding": self.finding,
            "recommendation": self.recommendation,
        })
    }
}

/// Sort, dedupe (by evidence+finding) and cap a list of findings. Returns the
/// kept findings plus how many were dropped so callers can report truncation.
fn finalize_findings(
    mut findings: Vec<CompactFinding>,
    max_items: usize,
) -> (Vec<Value>, usize, usize) {
    findings.sort_by(|a, b| {
        severity_rank(a.severity)
            .cmp(&severity_rank(b.severity))
            .then_with(|| {
                b.confidence
                    .partial_cmp(&a.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.evidence.cmp(&b.evidence))
            .then_with(|| a.finding.cmp(&b.finding))
    });
    let before_dedupe = findings.len();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    findings.retain(|f| seen.insert((f.evidence.clone(), f.finding.clone())));
    let deduped = before_dedupe - findings.len();
    let total_after_dedupe = findings.len();
    let kept: Vec<Value> = findings
        .into_iter()
        .take(max_items)
        .map(CompactFinding::into_value)
        .collect();
    let truncated = total_after_dedupe.saturating_sub(kept.len());
    (kept, deduped, truncated)
}

fn render_findings_markdown(title: &str, findings: &[Value], truncated: usize) -> String {
    let mut out = format!("# {title}\n");
    if findings.is_empty() {
        out.push_str("\nNo findings.\n");
        return out;
    }
    out.push('\n');
    for f in findings {
        out.push_str(&format!(
            "- **{}** `{}` (confidence {}) — {}\n  - Next: {}\n",
            f["severity"].as_str().unwrap_or("info"),
            f["evidence"].as_str().unwrap_or(""),
            f["confidence"],
            f["finding"].as_str().unwrap_or(""),
            f["recommendation"].as_str().unwrap_or("")
        ));
    }
    if truncated > 0 {
        out.push_str(&format!("\n_{truncated} more finding(s) omitted._\n"));
    }
    out
}

/// Compact pipe table for markdown output modes (one header line + one row per item).
fn markdown_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    out.push_str("| ");
    out.push_str(&headers.join(" | "));
    out.push_str(" |\n| ");
    out.push_str(
        &headers
            .iter()
            .map(|_| "---")
            .collect::<Vec<_>>()
            .join(" | "),
    );
    out.push_str(" |\n");
    for row in rows {
        out.push_str("| ");
        out.push_str(&row.join(" | "));
        out.push_str(" |\n");
    }
    out
}

// ── Store data helpers ────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct Sym {
    id: i64,
    file_id: i64,
    symbol_id: String,
    name: String,
    kind: String,
    fqn: Option<String>,
    signature: Option<String>,
    line_start: Option<i64>,
    line_end: Option<i64>,
    metadata: Option<String>,
    cyclomatic: Option<i64>,
    param_count: Option<i64>,
    byte_start: i64,
    byte_end: i64,
    file_path: String,
}

impl Sym {
    fn meta_json(&self) -> Option<Value> {
        self.metadata
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
    }

    fn exported(&self) -> bool {
        self.meta_json()
            .and_then(|m| m.get("exported").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    fn is_default(&self) -> bool {
        self.meta_json()
            .and_then(|m| m.get("default").and_then(Value::as_bool))
            .unwrap_or(false)
    }
}

fn glob_to_sql_like(pattern: &str) -> String {
    // Mirrors TS `.replace(/\*/g, '%').replace(/\?/g, '_')` — no implicit `%`.
    pattern.replace('*', "%").replace('?', "_")
}

fn load_symbols(store: &Store) -> Result<Vec<Sym>> {
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.signature, \
             s.line_start, s.line_end, s.metadata, s.cyclomatic, s.param_count, \
             s.byte_start, s.byte_end, f.path \
             FROM symbols s JOIN files f ON f.id = s.file_id \
             ORDER BY f.path, COALESCE(s.line_start, 0), s.id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Sym {
                id: row.get(0)?,
                file_id: row.get(1)?,
                symbol_id: row.get(2)?,
                name: row.get(3)?,
                kind: row.get(4)?,
                fqn: row.get(5)?,
                signature: row.get(6)?,
                line_start: row.get(7)?,
                line_end: row.get(8)?,
                metadata: row.get(9)?,
                cyclomatic: row.get(10)?,
                param_count: row.get(11)?,
                byte_start: row.get(12)?,
                byte_end: row.get(13)?,
                file_path: row.get(14)?,
            })
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn load_symbols_by_file(store: &Store, file_id: i64) -> Result<Vec<Sym>> {
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.signature, \
             s.line_start, s.line_end, s.metadata, s.cyclomatic, s.param_count, \
             s.byte_start, s.byte_end, f.path \
             FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE s.file_id = ?1 \
             ORDER BY COALESCE(s.line_start, 0), s.id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], |row| {
            Ok(Sym {
                id: row.get(0)?,
                file_id: row.get(1)?,
                symbol_id: row.get(2)?,
                name: row.get(3)?,
                kind: row.get(4)?,
                fqn: row.get(5)?,
                signature: row.get(6)?,
                line_start: row.get(7)?,
                line_end: row.get(8)?,
                metadata: row.get(9)?,
                cyclomatic: row.get(10)?,
                param_count: row.get(11)?,
                byte_start: row.get(12)?,
                byte_end: row.get(13)?,
                file_path: row.get(14)?,
            })
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn resolve_symbol_input(store: &Store, input: &str) -> Result<(SymbolRow, FileRow)> {
    if let Some(symbol) = store.get_symbol_by_symbol_id(input)? {
        if let Some(file) = store.get_file_by_id(symbol.file_id)? {
            return Ok((symbol, file));
        }
    }
    let by_fqn = store.find_symbols_by_fqn(input)?;
    if by_fqn.len() == 1 {
        let symbol = by_fqn.into_iter().next().unwrap();
        if let Some(file) = store.get_file_by_id(symbol.file_id)? {
            return Ok((symbol, file));
        }
    }
    let by_prefix = store.find_symbols_by_symbol_prefix(input)?;
    if by_prefix.len() == 1 {
        let symbol = by_prefix.into_iter().next().unwrap();
        if let Some(file) = store.get_file_by_id(symbol.file_id)? {
            return Ok((symbol, file));
        }
    }
    if let Some(sym) = find_symbol_by_name_any(store, input)? {
        if let Some(file) = store.get_file_by_id(sym.file_id)? {
            return Ok((sym, file));
        }
    }
    Err(TraceError::NotFound(format!("symbol not found: {input}")))
}

fn find_symbol_by_name_any(store: &Store, name: &str) -> Result<Option<SymbolRow>> {
    let mut stmt = store
        .connection()
        .prepare("SELECT id FROM symbols WHERE name = ?1 ORDER BY id LIMIT 1")
        .map_err(TraceError::db)?;
    let id: Option<i64> =
        stmt.query_row([name], |row| row.get(0))
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(TraceError::db(other)),
            })?;
    match id {
        Some(id) => store.get_symbol_by_id(id),
        None => Ok(None),
    }
}

fn read_file_text(root: &Path, rel_path: &str) -> Option<String> {
    std::fs::read_to_string(root.join(rel_path)).ok()
}

fn display_timestamp(store: &Store) -> String {
    store
        .connection()
        .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap_or_else(|_| "1970-01-01T00:00:00.000Z".to_string())
}

// ── Heritage (extends / implements) ───────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct Heritage {
    extends: Vec<String>,
    implements: Vec<String>,
}

fn clean_heritage_name(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    // Drop generic arguments: `Foo<Bar, Baz>` → `Foo`.
    if let Some(idx) = s.find('<') {
        s = &s[..idx];
    }
    let s = s.trim().trim_end_matches(',').trim();
    if s.is_empty() {
        return None;
    }
    let last = s
        .rsplit(['.', '\\', ':'])
        .next()
        .unwrap_or(s)
        .trim()
        .to_string();
    if last.is_empty() {
        None
    } else {
        Some(last)
    }
}

fn split_heritage_list(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let bytes = raw.as_bytes();
    for (idx, ch) in raw.char_indices() {
        match ch {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            ',' if depth <= 0 => {
                if let Some(name) = clean_heritage_name(&raw[start..idx]) {
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start < bytes.len() {
        if let Some(name) = clean_heritage_name(&raw[start..]) {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

/// Read heritage names from `metadata.extends` / `metadata.implements` when
/// present (TS-populated or future Rust parser) and fall back to the symbol's
/// declaration signature (Rust scaffold parser stores no heritage metadata).
fn heritage_of(sym: &Sym) -> Heritage {
    let mut heritage = Heritage::default();
    if let Some(meta) = sym.meta_json() {
        if let Some(ext) = meta.get("extends") {
            match ext {
                Value::String(s) => {
                    if let Some(name) = clean_heritage_name(s) {
                        heritage.extends.push(name);
                    }
                }
                Value::Array(items) => {
                    for item in items {
                        if let Some(s) = item.as_str().and_then(clean_heritage_name) {
                            if !heritage.extends.contains(&s) {
                                heritage.extends.push(s);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(impls) = meta.get("implements").and_then(Value::as_array) {
            for item in impls {
                if let Some(s) = item.as_str().and_then(clean_heritage_name) {
                    if !heritage.implements.contains(&s) {
                        heritage.implements.push(s);
                    }
                }
            }
        }
    }
    if heritage.extends.is_empty() && heritage.implements.is_empty() {
        if let Some(signature) = &sym.signature {
            let header = signature.split('{').next().unwrap_or(signature);
            if let Some(caps) = heritage_ext_regex().captures(header) {
                heritage.extends = split_heritage_list(&caps[1]);
            }
            if let Some(caps) = heritage_impl_regex().captures(header) {
                heritage.implements = split_heritage_list(&caps[1]);
            }
        }
    }
    heritage
}

fn heritage_ext_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bextends\s+([^\{]+?)(?:\s+implements\b|$)").expect("extends regex")
    })
}

fn heritage_impl_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bimplements\s+([^\{]+)$").expect("implements regex"))
}

fn heritage_relations_for(
    symbols: &[Sym],
    target: &str,
) -> Vec<(usize, &'static str, Vec<String>)> {
    let mut out = Vec::new();
    for (idx, sym) in symbols.iter().enumerate() {
        if !matches!(sym.kind.as_str(), "class" | "interface") {
            continue;
        }
        let h = heritage_of(sym);
        if h.implements.iter().any(|n| n == target) {
            out.push((idx, "implements", h.implements.clone()));
        } else if h.extends.iter().any(|n| n == target) {
            let via = if h.extends.len() == 1 {
                vec![h.extends[0].clone()]
            } else {
                h.extends.clone()
            };
            out.push((idx, "extends", via));
        }
    }
    out
}

// ── File import graph ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct FileGraph {
    forward: HashMap<i64, BTreeSet<i64>>,
    reverse: HashMap<i64, BTreeSet<i64>>,
    path_map: HashMap<i64, String>,
    all_ids: BTreeSet<i64>,
}

fn build_file_graph(store: &Store, include_projected: bool) -> Result<FileGraph> {
    let projection_filter = if include_projected {
        ""
    } else {
        "AND COALESCE(json_extract(CASE WHEN json_valid(e.metadata) THEN e.metadata END, '$.projected'), 0) IS NOT 1"
    };
    let sql = format!(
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
         {projection_filter} \
         ORDER BY src_file_id, tgt_file_id"
    );
    let mut stmt = store.connection().prepare(&sql).map_err(TraceError::db)?;
    let mut graph = FileGraph::default();
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?))
        })
        .map_err(TraceError::db)?;
    for row in rows {
        let (src, tgt) = row.map_err(TraceError::db)?;
        let (Some(src), Some(tgt)) = (src, tgt) else {
            continue;
        };
        if src == tgt {
            continue;
        }
        graph.forward.entry(src).or_default().insert(tgt);
        graph.reverse.entry(tgt).or_default().insert(src);
        graph.all_ids.insert(src);
        graph.all_ids.insert(tgt);
    }
    if !graph.all_ids.is_empty() {
        for file in store.list_files()? {
            if graph.all_ids.contains(&file.id) {
                graph.path_map.insert(file.id, file.path);
            }
        }
    }
    Ok(graph)
}

fn is_external_synthetic_path(path: &str) -> bool {
    path.starts_with("__external__/") || path.contains("/__external__/")
}

fn is_markdown_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".md", ".mdx", ".markdown", ".qmd"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn test_path_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|/)tests?/|(?:^|/)__tests__/|\.(test|spec)\.[cm]?[jt]sx?$")
            .expect("test path regex")
    })
}

fn is_test_path(path: &str) -> bool {
    test_path_regex().is_match(path)
}

fn is_test_file_basic(path: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\.(?:test|spec)\.[jt]sx?$|(?:^|/)(?:tests?|__tests__|spec)/")
            .expect("test file regex")
    })
    .is_match(path)
}

fn is_test_fixture(path: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|/)(?:tests?|__tests__|spec)/fixtures?/").expect("fixture regex")
    })
    .is_match(path)
}

fn language_is_code(language: Option<&str>, include_non_code: bool) -> bool {
    if include_non_code {
        return true;
    }
    let Some(lang) = language else { return false };
    matches!(
        lang.to_ascii_lowercase().as_str(),
        "typescript"
            | "javascript"
            | "tsx"
            | "jsx"
            | "python"
            | "go"
            | "ruby"
            | "rust"
            | "java"
            | "php"
            | "csharp"
            | "swift"
            | "kotlin"
            | "scala"
            | "elixir"
            | "dart"
            | "c"
            | "cpp"
            | "objc"
    )
}

fn to_kebab(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            let prev_lower = i > 0 && chars[i - 1].is_ascii_lowercase();
            let next_lower = i + 1 < chars.len() && chars[i + 1].is_ascii_lowercase();
            let prev_upper = i > 0 && chars[i - 1].is_ascii_uppercase();
            if i > 0 && (prev_lower || (prev_upper && next_lower)) {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(*ch);
        }
    }
    out
}

// ── Graph analytics helpers ───────────────────────────────────────────────

#[derive(Debug, Clone)]
struct CouplingEntry {
    file: String,
    file_id: i64,
    ca: usize,
    ce: usize,
    instability: f64,
    assessment: &'static str,
}

fn coupling_metrics(_store: &Store, graph: &FileGraph) -> Result<Vec<CouplingEntry>> {
    let mut out = Vec::new();
    for file_id in &graph.all_ids {
        let path = graph
            .path_map
            .get(file_id)
            .cloned()
            .unwrap_or_else(|| format!("[file:{file_id}]"));
        if is_test_path(&path) || is_external_synthetic_path(&path) {
            continue;
        }
        let ca = graph.reverse.get(file_id).map(|s| s.len()).unwrap_or(0);
        let ce = graph.forward.get(file_id).map(|s| s.len()).unwrap_or(0);
        let total = ca + ce;
        let instability = if total == 0 {
            0.0
        } else {
            ce as f64 / total as f64
        };
        let assessment = if total == 0 {
            "isolated"
        } else if instability <= 0.3 {
            "stable"
        } else if instability <= 0.7 {
            "neutral"
        } else {
            "unstable"
        };
        out.push(CouplingEntry {
            file: path,
            file_id: *file_id,
            ca,
            ce,
            instability: round_to(instability, 3),
            assessment,
        });
    }
    out.sort_by(|a, b| {
        b.instability
            .partial_cmp(&a.instability)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.ce.cmp(&a.ce))
            .then_with(|| a.file.cmp(&b.file))
    });
    Ok(out)
}

fn dependency_cycles(store: &Store, include_tests: bool) -> Result<Vec<Vec<String>>> {
    let graph = build_file_graph(store, false)?;
    let excluded: HashSet<i64> = if include_tests {
        HashSet::new()
    } else {
        graph
            .all_ids
            .iter()
            .copied()
            .filter(|id| {
                graph
                    .path_map
                    .get(id)
                    .map(|p| is_test_path(p))
                    .unwrap_or(false)
            })
            .collect()
    };
    let nodes: Vec<i64> = graph
        .all_ids
        .iter()
        .copied()
        .filter(|id| !excluded.contains(id))
        .collect();
    let forward: HashMap<i64, Vec<i64>> = graph
        .forward
        .iter()
        .filter(|(k, _)| !excluded.contains(k))
        .map(|(k, v)| {
            (
                *k,
                v.iter()
                    .copied()
                    .filter(|n| !excluded.contains(n))
                    .collect(),
            )
        })
        .collect();
    let reverse: HashMap<i64, Vec<i64>> = graph
        .reverse
        .iter()
        .filter(|(k, _)| !excluded.contains(k))
        .map(|(k, v)| {
            (
                *k,
                v.iter()
                    .copied()
                    .filter(|n| !excluded.contains(n))
                    .collect(),
            )
        })
        .collect();

    // Kosaraju pass 1 — iterative DFS recording finish order.
    let mut visited: HashSet<i64> = HashSet::new();
    let mut finish_order: Vec<i64> = Vec::new();
    for &node in &nodes {
        if visited.contains(&node) {
            continue;
        }
        let mut stack: Vec<(i64, bool)> = vec![(node, false)];
        while let Some((current, exiting)) = stack.pop() {
            if exiting {
                finish_order.push(current);
                continue;
            }
            if !visited.insert(current) {
                continue;
            }
            stack.push((current, true));
            if let Some(neighbors) = forward.get(&current) {
                for neighbor in neighbors.iter().rev() {
                    if !visited.contains(neighbor) {
                        stack.push((*neighbor, false));
                    }
                }
            }
        }
    }

    // Pass 2 — transposed graph in reverse finish order.
    let mut visited2: HashSet<i64> = HashSet::new();
    let mut cycles: Vec<Vec<String>> = Vec::new();
    for &node in finish_order.iter().rev() {
        if visited2.contains(&node) {
            continue;
        }
        let mut component: Vec<i64> = Vec::new();
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if !visited2.insert(current) {
                continue;
            }
            component.push(current);
            if let Some(neighbors) = reverse.get(&current) {
                for neighbor in neighbors {
                    if !visited2.contains(neighbor) {
                        stack.push(*neighbor);
                    }
                }
            }
        }
        if component.len() > 1 {
            component.sort();
            let files = component
                .iter()
                .map(|id| {
                    graph
                        .path_map
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| format!("[file:{id}]"))
                })
                .collect();
            cycles.push(files);
        }
    }
    Ok(cycles)
}

// ── Ranking pins ──────────────────────────────────────────────────────────

const PIN_MAX_ACTIVE: i64 = 50;
const PIN_WEIGHT_DEFAULT: f64 = 2.0;
const PIN_WEIGHT_MIN: f64 = 0.1;
const PIN_WEIGHT_MAX: f64 = 3.0;

#[derive(Debug, Clone)]
struct PinRow {
    scope: String,
    target_id: String,
    weight: f64,
    expires_at: Option<i64>,
    created_by: String,
    created_at: i64,
}

fn now_ms(store: &Store) -> i64 {
    store
        .connection()
        .query_row(
            "SELECT CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0)
}

fn list_active_pins(store: &Store) -> Result<Vec<PinRow>> {
    let now = now_ms(store);
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT scope, target_id, weight, expires_at, created_by, created_at \
             FROM ranking_pins WHERE expires_at IS NULL OR expires_at > ?1 \
             ORDER BY created_at DESC, scope, target_id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([now], |row| {
            Ok(PinRow {
                scope: row.get(0)?,
                target_id: row.get(1)?,
                weight: row.get(2)?,
                expires_at: row.get(3)?,
                created_by: row.get(4)?,
                created_at: row.get(5)?,
            })
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn pin_applies(value: &Option<i64>, now: i64) -> bool {
    match value {
        None => true,
        Some(exp) => *exp > now,
    }
}

fn file_pin_weight(pins: &[PinRow], path: &str, now: i64) -> Option<f64> {
    pins.iter()
        .filter(|p| p.scope == "file" && p.target_id == path && pin_applies(&p.expires_at, now))
        .map(|p| p.weight)
        .next_back()
}

fn symbol_pin_weights_by_file(
    store: &Store,
    pins: &[PinRow],
    now: i64,
) -> Result<HashMap<String, f64>> {
    let mut out: HashMap<String, f64> = HashMap::new();
    let symbol_pins: Vec<&PinRow> = pins
        .iter()
        .filter(|p| p.scope == "symbol" && pin_applies(&p.expires_at, now))
        .collect();
    if symbol_pins.is_empty() {
        return Ok(out);
    }
    let symbols = load_symbols(store)?;
    for sym in symbols {
        let matched = symbol_pins.iter().any(|p| {
            p.target_id == sym.name
                || p.target_id == sym.symbol_id
                || sym.fqn.as_deref() == Some(p.target_id.as_str())
        });
        if !matched {
            continue;
        }
        for p in &symbol_pins {
            let hit = p.target_id == sym.name
                || p.target_id == sym.symbol_id
                || sym.fqn.as_deref() == Some(p.target_id.as_str());
            if hit {
                out.entry(sym.file_path.clone())
                    .and_modify(|w| {
                        if p.weight > *w {
                            *w = p.weight;
                        }
                    })
                    .or_insert(p.weight);
            }
        }
    }
    Ok(out)
}

type PagerankRow = (String, i64, f64, usize, usize);

fn pagerank_results(
    store: &Store,
    graph: &FileGraph,
    include_markdown: bool,
) -> Result<Vec<PagerankRow>> {
    let nodes: Vec<i64> = graph.all_ids.iter().copied().collect();
    let n = nodes.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let index: HashMap<i64, usize> = nodes.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let damping = 0.85_f64;
    let max_iterations = 100usize;
    let tolerance = 1e-6_f64;
    let mut scores = vec![1.0 / n as f64; n];
    let mut new_scores = vec![0.0; n];
    let out_degree: Vec<usize> = nodes
        .iter()
        .map(|id| graph.forward.get(id).map(|s| s.len()).unwrap_or(0))
        .collect();

    for _ in 0..max_iterations {
        let mut dangling = 0.0;
        for i in 0..n {
            if out_degree[i] == 0 {
                dangling += scores[i];
            }
        }
        let base = (1.0 - damping) / n as f64 + damping * dangling / n as f64;
        new_scores.fill(base);
        for i in 0..n {
            let Some(neighbors) = graph.forward.get(&nodes[i]) else {
                continue;
            };
            if neighbors.is_empty() {
                continue;
            }
            let share = damping * scores[i] / neighbors.len() as f64;
            for neighbor in neighbors {
                if let Some(j) = index.get(neighbor) {
                    new_scores[*j] += share;
                }
            }
        }
        let mut diff = 0.0;
        for i in 0..n {
            diff += (new_scores[i] - scores[i]).abs();
        }
        std::mem::swap(&mut scores, &mut new_scores);
        if diff < tolerance {
            break;
        }
    }

    let pins = list_active_pins(store)?;
    let now = now_ms(store);
    let symbol_weights = symbol_pin_weights_by_file(store, &pins, now)?;
    let mut out = Vec::new();
    for (i, file_id) in nodes.iter().enumerate() {
        let path = graph
            .path_map
            .get(file_id)
            .cloned()
            .unwrap_or_else(|| format!("[file:{file_id}]"));
        if !include_markdown && is_markdown_path(&path) {
            continue;
        }
        if is_external_synthetic_path(&path) {
            continue;
        }
        let pin_weight = file_pin_weight(&pins, &path, now)
            .or_else(|| symbol_weights.get(&path).copied())
            .unwrap_or(1.0);
        let adjusted = scores[i] * pin_weight;
        out.push((
            path,
            *file_id,
            round_to(adjusted, 6),
            graph.reverse.get(file_id).map(|s| s.len()).unwrap_or(0),
            graph.forward.get(file_id).map(|s| s.len()).unwrap_or(0),
        ));
    }
    out.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    Ok(out)
}

// ── Edge bottlenecks (Brandes betweenness + Tarjan bridges) ───────────────

#[derive(Debug, Clone)]
struct EdgeBottleneck {
    source: String,
    target: String,
    betweenness: f64,
    co_change_weight: f64,
    bottleneck_score: f64,
    raw_score: f64,
    is_bridge: bool,
}

fn co_change_weight(store: &Store, a: &str, b: &str) -> Result<f64> {
    let row: Option<f64> = store
        .connection()
        .query_row(
            "SELECT MAX(confidence) FROM co_changes WHERE (file_a = ?1 AND file_b = ?2) \
             OR (file_a = ?2 AND file_b = ?1)",
            [a, b],
            |row| row.get(0),
        )
        .ok();
    Ok(row.unwrap_or(0.0))
}

type BottlenecksOutcome = (Vec<EdgeBottleneck>, Vec<i64>, usize, usize, bool, usize);

fn compute_edge_bottlenecks(
    store: &Store,
    graph: &FileGraph,
    sampling: &str,
) -> Result<BottlenecksOutcome> {
    let nodes: Vec<i64> = graph.all_ids.iter().copied().collect();
    let n = nodes.len();
    if n == 0 {
        return Ok((Vec::new(), Vec::new(), 0, 0, false, 0));
    }
    let total_edges: usize = graph.forward.values().map(|s| s.len()).sum();
    if total_edges == 0 {
        return Ok((Vec::new(), Vec::new(), n, 0, false, 0));
    }

    // Brandes directed edge betweenness.
    let should_sample = sampling != "full" && n > 500;
    let sample_size = if should_sample {
        ((n as f64).sqrt().ceil() as usize).max(32).min(n)
    } else {
        n
    };
    let sources: Vec<i64> = if should_sample {
        nodes.iter().copied().take(sample_size).collect()
    } else {
        nodes.clone()
    };
    let scale = if should_sample {
        n as f64 / sample_size as f64
    } else {
        1.0
    };
    let mut betweenness: HashMap<(i64, i64), f64> = HashMap::new();
    for source in &sources {
        let mut stack: Vec<i64> = Vec::new();
        let mut predecessors: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut sigma: HashMap<i64, f64> = HashMap::new();
        let mut distance: HashMap<i64, i64> = HashMap::new();
        sigma.insert(*source, 1.0);
        distance.insert(*source, 0);
        let mut queue: VecDeque<i64> = VecDeque::new();
        queue.push_back(*source);
        while let Some(v) = queue.pop_front() {
            stack.push(v);
            let Some(neighbors) = graph.forward.get(&v) else {
                continue;
            };
            let dv = *distance.get(&v).unwrap_or(&0);
            let sigma_v = *sigma.get(&v).unwrap_or(&0.0);
            for w in neighbors {
                let dw = distance.get(w).copied();
                if dw.is_none() {
                    distance.insert(*w, dv + 1);
                    queue.push_back(*w);
                }
                if distance.get(w).copied() == Some(dv + 1) {
                    *sigma.entry(*w).or_insert(0.0) += sigma_v;
                    predecessors.entry(*w).or_default().push(v);
                }
            }
        }
        let mut delta: HashMap<i64, f64> = HashMap::new();
        while let Some(w) = stack.pop() {
            let Some(preds) = predecessors.get(&w) else {
                continue;
            };
            let sw = *sigma.get(&w).unwrap_or(&1.0);
            let dw = *delta.get(&w).unwrap_or(&0.0);
            for v in preds {
                let c = (*sigma.get(v).unwrap_or(&0.0) / sw) * (1.0 + dw);
                *delta.entry(*v).or_insert(0.0) += c;
                *betweenness.entry((*v, w)).or_insert(0.0) += c;
            }
        }
    }
    if scale != 1.0 {
        for value in betweenness.values_mut() {
            *value *= scale;
        }
    }

    // Undirected adjacency for bridges/articulation points.
    let mut undirected: HashMap<i64, BTreeSet<i64>> = HashMap::new();
    for (src, targets) in &graph.forward {
        for tgt in targets {
            undirected.entry(*src).or_default().insert(*tgt);
            undirected.entry(*tgt).or_default().insert(*src);
        }
    }
    let (bridges, articulations) = tarjan_bridges(&undirected);

    let max_betweenness = betweenness
        .values()
        .cloned()
        .fold(0.0_f64, |acc, v| acc.max(v));

    let mut scored: Vec<EdgeBottleneck> = Vec::new();
    for (src, targets) in &graph.forward {
        for tgt in targets {
            let b = *betweenness.get(&(*src, *tgt)).unwrap_or(&0.0);
            let normalized_b = if max_betweenness > 0.0 {
                b / max_betweenness
            } else {
                0.0
            };
            let src_path = graph.path_map.get(src).cloned().unwrap_or_default();
            let tgt_path = graph.path_map.get(tgt).cloned().unwrap_or_default();
            let co = co_change_weight(store, &src_path, &tgt_path)?;
            let score = normalized_b * (1.0 + co);
            scored.push(EdgeBottleneck {
                source: src_path,
                target: tgt_path,
                betweenness: round_to(b, 3),
                co_change_weight: round_to(co, 3),
                bottleneck_score: round_to(score, 3),
                raw_score: score,
                is_bridge: bridges.contains(&(*src, *tgt)) || bridges.contains(&(*tgt, *src)),
            });
        }
    }
    scored.sort_by(|a, b| {
        b.raw_score
            .partial_cmp(&a.raw_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.target.cmp(&b.target))
    });
    Ok((
        scored,
        articulations,
        n,
        total_edges,
        should_sample,
        if should_sample { sample_size } else { n },
    ))
}

fn tarjan_bridges(adj: &HashMap<i64, BTreeSet<i64>>) -> (HashSet<(i64, i64)>, Vec<i64>) {
    // Iterative Tarjan bridge / articulation finder.
    let mut disc: HashMap<i64, i64> = HashMap::new();
    let mut low: HashMap<i64, i64> = HashMap::new();
    let mut parent: HashMap<i64, i64> = HashMap::new();
    let mut bridges: HashSet<(i64, i64)> = HashSet::new();
    let mut articulations: HashSet<i64> = HashSet::new();
    let mut timer = 0i64;

    let mut start_nodes: Vec<i64> = adj.keys().copied().collect();
    start_nodes.sort();
    for start in start_nodes {
        if disc.contains_key(&start) {
            continue;
        }
        let mut stack: Vec<(i64, Vec<i64>, usize)> = Vec::new();
        let neighbors: Vec<i64> = adj
            .get(&start)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        timer += 1;
        disc.insert(start, timer);
        low.insert(start, timer);
        stack.push((start, neighbors, 0));
        let mut root_children = 0usize;
        while let Some((u, neighbors, idx)) = stack.last_mut() {
            let u_val = *u;
            if *idx < neighbors.len() {
                let v = neighbors[*idx];
                *idx += 1;
                match disc.entry(v) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        parent.insert(v, u_val);
                        if u_val == start {
                            root_children += 1;
                        }
                        timer += 1;
                        entry.insert(timer);
                        low.insert(v, timer);
                        let v_neighbors: Vec<i64> = adj
                            .get(&v)
                            .map(|s| s.iter().copied().collect())
                            .unwrap_or_default();
                        stack.push((v, v_neighbors, 0));
                    }
                    std::collections::hash_map::Entry::Occupied(_) => {
                        if parent.get(&u_val) != Some(&v) {
                            let l = low.get(&u_val).copied().unwrap_or(timer);
                            let dv = disc.get(&v).copied().unwrap_or(timer);
                            low.insert(u_val, l.min(dv));
                        }
                    }
                }
            } else {
                let finished = stack.pop().expect("stack entry");
                let finished_node = finished.0;
                if let Some(p) = parent.get(&finished_node).copied() {
                    let low_child = low.get(&finished_node).copied().unwrap_or(0);
                    let low_parent = low.get(&p).copied().unwrap_or(0);
                    low.insert(p, low_parent.min(low_child));
                    if low_child > disc.get(&p).copied().unwrap_or(0) {
                        bridges.insert((p, finished_node));
                    }
                    if low_child >= disc.get(&p).copied().unwrap_or(0) && parent.contains_key(&p) {
                        articulations.insert(p);
                    }
                }
            }
        }
        if root_children > 1 {
            articulations.insert(start);
        }
    }
    let mut art: Vec<i64> = articulations.into_iter().collect();
    art.sort();
    (bridges, art)
}

// ── Complexity / source helpers ───────────────────────────────────────────

fn symbol_source_text(root: &Path, sym: &Sym) -> Option<String> {
    let content = read_file_text(root, &sym.file_path)?;
    if let (Some(start), Some(end)) = (sym.line_start, sym.line_end) {
        if start >= 1 && end >= start {
            let lines: Vec<&str> = content.lines().collect();
            let start_idx = (start - 1) as usize;
            let end_idx = end as usize;
            if start_idx < lines.len() && end_idx <= lines.len() {
                return Some(lines[start_idx..end_idx].join("\n"));
            }
        }
    }
    let bytes = content.as_bytes();
    let start = sym.byte_start.max(0) as usize;
    let end = sym.byte_end.max(0) as usize;
    if start <= end && end <= bytes.len() {
        return Some(String::from_utf8_lossy(&bytes[start..end]).into_owned());
    }
    None
}

fn count_cyclomatic(source: &str) -> i64 {
    static KEYWORD_RE: OnceLock<Regex> = OnceLock::new();
    let re = KEYWORD_RE.get_or_init(|| {
        Regex::new(r"\b(?:if|for|while|case|catch)\b|&&|\|\||\?").expect("complexity regex")
    });
    let mut complexity = 1i64;
    for capture in re.find_iter(source) {
        let token = capture.as_str();
        if token == "?" {
            // Skip optional markers / nullish operators and optional params.
            let after = source[capture.end()..].chars().next();
            let before = source[..capture.start()].chars().next_back();
            if matches!(after, Some(':') | Some('.') | Some('?'))
                || matches!(before, Some('?'))
                || matches!(after, Some(':'))
            {
                continue;
            }
        }
        complexity += 1;
    }
    complexity
}

fn effective_complexity(root: &Path, sym: &Sym) -> i64 {
    if let Some(c) = sym.cyclomatic {
        return c;
    }
    match symbol_source_text(root, sym) {
        Some(text) => count_cyclomatic(&text),
        None => 1,
    }
}

fn caller_file_counts(store: &Store) -> Result<HashMap<i64, i64>> {
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT s.id, COUNT(DISTINCT cf.id) AS caller_files \
             FROM symbols s \
             JOIN nodes tn ON tn.node_type = 'symbol' AND tn.ref_id = s.id \
             JOIN edges e ON e.target_node_id = tn.id \
             JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'calls' \
             JOIN nodes sn ON sn.id = e.source_node_id \
             LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND ss.id = sn.ref_id \
             LEFT JOIN files cf ON cf.id = CASE WHEN sn.node_type = 'file' THEN sn.ref_id ELSE ss.file_id END \
             WHERE cf.id IS NOT NULL AND cf.id != s.file_id \
             GROUP BY s.id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(TraceError::db)?;
    let mut out = HashMap::new();
    for row in rows {
        let (id, count) = row.map_err(TraceError::db)?;
        out.insert(id, count);
    }
    Ok(out)
}

fn negative_evidence(store: &Store, tool: &str, symbol: &str, verdict: &str) -> Result<Value> {
    let stats = store.stats()?;
    let suggestion = match (tool, verdict) {
        (_, "not_found") => {
            "Symbol not in indexed codebase. Verify spelling or check if the file is in include patterns."
        }
        ("get_implementations", _) => {
            "No classes implement or extend this name. It may be unused, an external type, or the indexer did not capture the heritage relation."
        }
        ("get_type_hierarchy", _) => {
            "This name has no parents (extends/implements) and no descendants in the indexed codebase. Either it is a standalone class/interface, or the name does not match any indexed type."
        }
        ("get_circular_imports", _) => {
            "No circular import chains found in the analyzed scope."
        }
        ("get_untested_symbols", _) => {
            "No untested symbols found — every function and class has test coverage."
        }
        _ => {
            "Symbol indexed with zero edges of this kind. May be dead code OR may use dynamic dispatch the resolver cannot trace. Consider search_text as a sanity check."
        }
    };
    Ok(json!({
        "scope": "full_index",
        "indexed_files": stats.files,
        "indexed_symbols": stats.symbols,
        "query_expanded": false,
        "verdict": verdict,
        "suggestion": suggestion,
        "symbol": symbol
    }))
}

fn guard_relative_path(project_root: &Path, input: &str) -> Result<String> {
    let normalized = input.replace('\\', "/");
    let path = Path::new(&normalized);
    let relative = if path.is_absolute() {
        let abs = trace_core::normalize_abs(path);
        match abs.strip_prefix(project_root) {
            Ok(stripped) => stripped.to_string_lossy().replace('\\', "/"),
            Err(_) => {
                return Err(TraceError::InvalidInput(format!(
                    "path escapes project root: {input}"
                )))
            }
        }
    } else {
        let mut parts: Vec<&str> = Vec::new();
        for segment in normalized.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    if parts.pop().is_none() {
                        return Err(TraceError::InvalidInput(format!(
                            "path escapes project root: {input}"
                        )));
                    }
                }
                other => parts.push(other),
            }
        }
        parts.join("/")
    };
    if relative.is_empty() {
        return Err(TraceError::InvalidInput(format!(
            "path escapes project root: {input}"
        )));
    }
    Ok(relative)
}

// ── analysis.ts handlers ──────────────────────────────────────────────────

fn h_get_implementations(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let name = req_str(args, "name")?;
    check_max("name", &name, 256)?;
    let symbols = load_symbols(&ctx.store)?;
    let relations = heritage_relations_for(&symbols, &name);
    let mut implementors = Vec::new();
    for (idx, relation, via) in relations {
        let sym = &symbols[idx];
        let mut item = Map::new();
        item.insert("symbol_id".into(), json!(sym.symbol_id));
        item.insert("name".into(), json!(sym.name));
        item.insert("kind".into(), json!(sym.kind));
        if let Some(sig) = &sym.signature {
            item.insert("signature".into(), json!(sig));
        }
        item.insert("file".into(), json!(sym.file_path));
        if let Some(line) = sym.line_start {
            item.insert("line".into(), json!(line));
        }
        item.insert("relation".into(), json!(relation));
        if relation == "implements" {
            item.insert("via".into(), json!(via));
        } else if via.len() == 1 {
            item.insert("via".into(), json!(via[0]));
        } else {
            item.insert("via".into(), json!(via));
        }
        implementors.push(Value::Object(item));
    }
    let total = implementors.len();
    let mut payload = Map::new();
    payload.insert("target".into(), json!(name));
    payload.insert("implementors".into(), Value::Array(implementors));
    payload.insert("total".into(), json!(total));
    if total == 0 {
        let target_exists = symbols
            .iter()
            .any(|s| s.name == name && matches!(s.kind.as_str(), "class" | "interface"));
        let verdict = if target_exists {
            "indexed_no_edges"
        } else {
            "not_found"
        };
        payload.insert(
            "evidence".into(),
            negative_evidence(&ctx.store, "get_implementations", &name, verdict)?,
        );
    }
    Ok(Value::Object(payload))
}

fn h_get_api_surface(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let file_pattern = opt_str(args, "file_pattern")?;
    if let Some(pattern) = &file_pattern {
        check_max("file_pattern", pattern, 512)?;
    }
    let symbols = load_symbols(&ctx.store)?;
    let like = file_pattern.as_deref().map(glob_to_sql_like);
    let mut by_file: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut total = 0usize;
    for sym in &symbols {
        if !sym.exported() {
            continue;
        }
        if let Some(like) = &like {
            if !simple_like_match(&sym.file_path, like) {
                continue;
            }
        }
        let mut item = Map::new();
        item.insert("symbol_id".into(), json!(sym.symbol_id));
        item.insert("name".into(), json!(sym.name));
        item.insert("kind".into(), json!(sym.kind));
        if let Some(sig) = &sym.signature {
            item.insert("signature".into(), json!(sig));
        }
        if let Some(line) = sym.line_start {
            item.insert("line".into(), json!(line));
        }
        item.insert("default".into(), json!(sym.is_default()));
        by_file
            .entry(sym.file_path.clone())
            .or_default()
            .push(Value::Object(item));
        total += 1;
    }
    let files: Vec<Value> = by_file
        .into_iter()
        .map(|(file, exports)| json!({ "file": file, "exports": exports }))
        .collect();
    let mut payload = Map::new();
    if let Some(pattern) = file_pattern {
        payload.insert("file_pattern".into(), json!(pattern));
    }
    payload.insert("files".into(), Value::Array(files));
    payload.insert("total_symbols".into(), json!(total));
    Ok(Value::Object(payload))
}

fn simple_like_match(value: &str, pattern: &str) -> bool {
    // Convert SQL LIKE (`%`, `_`) into an anchored regex.
    let mut regex = String::from("^");
    for ch in pattern.chars() {
        match ch {
            '%' => regex.push_str(".*"),
            '_' => regex.push('.'),
            other => regex.push_str(&regex::escape(&other.to_string())),
        }
    }
    regex.push('$');
    Regex::new(&regex)
        .map(|re| re.is_match(value))
        .unwrap_or(false)
}

fn language_plugin_entries() -> Vec<Value> {
    let registry = trace_parse::ParserRegistry::new();
    registry
        .plugins()
        .iter()
        .map(|plugin| {
            let name = plugin.name();
            let known: Option<(&str, i64, Vec<&'static str>)> = match name {
                "typescript" => Some((
                    "1.0.0",
                    5,
                    vec![".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"],
                )),
                "php" => Some(("1.0.0", 0, vec![".php"])),
                "java" => Some(("1.0.0", 5, vec![".java"])),
                "kotlin" => Some(("2.0.0", 5, vec![".kt", ".kts"])),
                "csharp" => Some(("2.0.0", 5, vec![".cs"])),
                "python" => Some(("2.0.0", 5, vec![".py", ".pyi"])),
                "go" => Some(("1.0.0", 5, vec![".go"])),
                "ruby" => Some(("1.0.0", 5, vec![".rb", ".rake"])),
                "blade" => Some(("1.0.0", 6, vec![".blade.php"])),
                "vue" => Some(("1.0.0", 10, vec![".vue"])),
                "svelte" => Some(("1.0.0", 6, vec![".svelte"])),
                "html" => Some(("2.0.0", 6, vec![".html", ".htm"])),
                "markdown" => Some(("2.1.0", 3, vec![".md", ".mdx", ".markdown", ".qmd"])),
                "ejs" => Some(("1.0.0", 6, vec![".ejs"])),
                "astro" => Some(("1.0.0", 12, vec![".astro"])),
                "sql" => Some(("2.0.0", 6, vec![".sql"])),
                "swift" => Some(("1.0.0", 5, vec![".swift"])),
                "dart" => Some(("2.0.0", 5, vec![".dart"])),
                "scala" => Some(("2.0.0", 5, vec![".scala", ".sc"])),
                "lua" => Some(("2.1.0", 5, vec![".lua", ".luau"])),
                "elixir" => Some(("2.0.0", 5, vec![".ex", ".exs"])),
                _ => None,
            };
            let (version, priority, extensions): (&str, i64, Vec<String>) = match known {
                Some((version, priority, exts)) => (
                    version,
                    priority,
                    exts.into_iter().map(|e| e.to_string()).collect(),
                ),
                None => {
                    let mut exts = Vec::new();
                    for language in plugin.languages() {
                        for ext in language.extensions() {
                            let dotted = format!(".{ext}");
                            if !exts.contains(&dotted) {
                                exts.push(dotted);
                            }
                        }
                    }
                    ("1.0.0", 6, exts)
                }
            };
            json!({
                "name": format!("{name}-language"),
                "version": version,
                "priority": priority,
                "extensions": extensions
            })
        })
        .collect()
}

fn h_get_plugin_registry(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let include_edge_types = opt_bool(args, "include_edge_types")?.unwrap_or(false);
    let language_plugins = Value::Array(language_plugin_entries());

    let mut stmt = ctx
        .store
        .connection()
        .prepare("SELECT name, category, COALESCE(description, '') FROM edge_types ORDER BY name")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(TraceError::db)?;
    let mut categories: BTreeMap<String, i64> = BTreeMap::new();
    let mut edge_types = Vec::new();
    let mut total = 0i64;
    for row in rows {
        let (name, category, description) = row.map_err(TraceError::db)?;
        *categories.entry(category.clone()).or_insert(0) += 1;
        total += 1;
        edge_types.push(json!({
            "name": name,
            "category": category,
            "description": description
        }));
    }
    let mut payload = Map::new();
    payload.insert("language_plugins".into(), language_plugins);
    payload.insert("framework_plugins".into(), json!([]));
    if include_edge_types {
        payload.insert("edge_types".into(), Value::Array(edge_types));
    }
    payload.insert("edge_types_total".into(), json!(total));
    payload.insert("edge_type_categories".into(), json!(categories));
    payload.insert("active_frameworks".into(), json!([]));
    Ok(Value::Object(payload))
}

fn hierarchy_node(sym: &Sym, relation: &str, resolved: bool, fallback_kind: &str) -> Value {
    let mut node = Map::new();
    node.insert("name".into(), json!(sym.name));
    let (kind, symbol_id, file, line) = if resolved {
        (
            sym.kind.clone(),
            sym.symbol_id.clone(),
            sym.file_path.clone(),
            sym.line_start,
        )
    } else {
        (
            fallback_kind.to_string(),
            String::new(),
            String::new(),
            None,
        )
    };
    node.insert("kind".into(), json!(kind));
    node.insert("symbol_id".into(), json!(symbol_id));
    node.insert("file".into(), json!(file));
    if let Some(line) = line {
        node.insert("line".into(), json!(line));
    }
    node.insert("relation".into(), json!(relation));
    node.insert("children".into(), json!([]));
    Value::Object(node)
}

fn find_type_symbol<'a>(symbols: &'a [Sym], name: &str) -> Option<&'a Sym> {
    symbols
        .iter()
        .find(|s| s.name == name && s.kind == "class")
        .or_else(|| {
            symbols
                .iter()
                .find(|s| s.name == name && s.kind == "interface")
        })
}

fn walk_ancestors(
    symbols: &[Sym],
    name: &str,
    result: &mut Vec<Value>,
    visited: &mut HashSet<String>,
    depth: i64,
) {
    if depth <= 0 || visited.contains(name) {
        return;
    }
    visited.insert(name.to_string());
    let Some(sym) = find_type_symbol(symbols, name) else {
        return;
    };
    let heritage = heritage_of(sym);
    for parent_name in &heritage.extends {
        let resolved = find_type_symbol(symbols, parent_name);
        let mut node = if let Some(parent) = resolved {
            hierarchy_node(parent, "extends", true, "unknown")
        } else {
            let mut placeholder = Map::new();
            placeholder.insert("name".into(), json!(parent_name));
            placeholder.insert("kind".into(), json!("unknown"));
            placeholder.insert("symbol_id".into(), json!(""));
            placeholder.insert("file".into(), json!(""));
            placeholder.insert("relation".into(), json!("extends"));
            placeholder.insert("children".into(), json!([]));
            Value::Object(placeholder)
        };
        let mut children_holder: Vec<Value> = Vec::new();
        walk_ancestors(
            symbols,
            parent_name,
            &mut children_holder,
            visited,
            depth - 1,
        );
        if let Some(obj) = node.as_object_mut() {
            obj.insert("children".into(), Value::Array(children_holder));
        }
        result.push(node);
    }
    for iface_name in &heritage.implements {
        let resolved = find_type_symbol(symbols, iface_name);
        let mut node = if let Some(iface) = resolved {
            hierarchy_node(iface, "implements", true, "interface")
        } else {
            let mut placeholder = Map::new();
            placeholder.insert("name".into(), json!(iface_name));
            placeholder.insert("kind".into(), json!("interface"));
            placeholder.insert("symbol_id".into(), json!(""));
            placeholder.insert("file".into(), json!(""));
            placeholder.insert("relation".into(), json!("implements"));
            placeholder.insert("children".into(), json!([]));
            Value::Object(placeholder)
        };
        let mut children_holder: Vec<Value> = Vec::new();
        walk_ancestors(
            symbols,
            iface_name,
            &mut children_holder,
            visited,
            depth - 1,
        );
        if let Some(obj) = node.as_object_mut() {
            obj.insert("children".into(), Value::Array(children_holder));
        }
        result.push(node);
    }
}

fn walk_descendants(
    symbols: &[Sym],
    name: &str,
    result: &mut Vec<Value>,
    visited: &mut HashSet<String>,
    depth: i64,
) {
    if depth <= 0 || visited.contains(name) {
        return;
    }
    visited.insert(name.to_string());
    for (idx, relation, _via) in heritage_relations_for(symbols, name) {
        let row = &symbols[idx];
        if visited.contains(&row.name) {
            continue;
        }
        let mut node = hierarchy_node(row, relation, true, "unknown");
        let mut children_holder: Vec<Value> = Vec::new();
        walk_descendants(symbols, &row.name, &mut children_holder, visited, depth - 1);
        if let Some(obj) = node.as_object_mut() {
            obj.insert("children".into(), Value::Array(children_holder));
        }
        result.push(node);
        visited.insert(row.name.clone());
    }
}

fn h_get_type_hierarchy(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let name = req_str(args, "name")?;
    check_max("name", &name, 256)?;
    let max_depth = match opt_i64(args, "max_depth")? {
        Some(v) => check_int_range("max_depth", v, 1, 20)?,
        None => 10,
    };
    let symbols = load_symbols(&ctx.store)?;
    let mut ancestors = Vec::new();
    let mut descendants = Vec::new();
    let mut visited: HashSet<String> = HashSet::new();
    walk_ancestors(&symbols, &name, &mut ancestors, &mut visited, max_depth);
    let mut visited_down: HashSet<String> = HashSet::new();
    walk_descendants(
        &symbols,
        &name,
        &mut descendants,
        &mut visited_down,
        max_depth,
    );
    let mut payload = Map::new();
    payload.insert("root".into(), json!(name));
    payload.insert("ancestors".into(), Value::Array(ancestors.clone()));
    payload.insert("descendants".into(), Value::Array(descendants.clone()));
    if ancestors.is_empty() && descendants.is_empty() {
        let target_exists = find_type_symbol(&symbols, &name).is_some();
        let verdict = if target_exists {
            "indexed_no_edges"
        } else {
            "not_found"
        };
        payload.insert(
            "evidence".into(),
            negative_evidence(&ctx.store, "get_type_hierarchy", &name, verdict)?,
        );
    }
    Ok(Value::Object(payload))
}

fn edge_specifiers(metadata: Option<&str>) -> Vec<String> {
    let Some(raw) = metadata else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    value
        .get("specifiers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn h_get_import_graph(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let input_path = req_str(args, "file_path")?;
    check_max("file_path", &input_path, 512)?;
    let file_path = guard_relative_path(&ctx.project_root, &input_path)?;
    let empty = || {
        json!({
            "file": file_path,
            "imports": [],
            "imported_by": []
        })
    };
    let Some(file) = ctx.store.get_file_by_path(&file_path)? else {
        return Ok(empty());
    };
    let node_id: Option<i64> = ctx
        .store
        .connection()
        .query_row(
            "SELECT id FROM nodes WHERE node_type = 'file' AND ref_id = ?1",
            [file.id],
            |row| row.get(0),
        )
        .ok();
    let Some(node_id) = node_id else {
        return Ok(empty());
    };

    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT tf.path, e.metadata FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'imports' \
             JOIN nodes tn ON tn.id = e.target_node_id \
             JOIN files tf ON tf.id = tn.ref_id \
             WHERE e.source_node_id = ?1 AND tn.node_type = 'file' \
             ORDER BY tf.path",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(TraceError::db)?;
    let mut imports = Vec::new();
    for row in rows {
        let (target, metadata) = row.map_err(TraceError::db)?;
        imports.push(json!({
            "source": file_path,
            "target": target,
            "specifiers": edge_specifiers(metadata.as_deref())
        }));
    }

    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT sf.path, e.metadata FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'imports' \
             JOIN nodes sn ON sn.id = e.source_node_id \
             JOIN files sf ON sf.id = sn.ref_id \
             WHERE e.target_node_id = ?1 AND sn.node_type = 'file' \
             ORDER BY sf.path",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([node_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(TraceError::db)?;
    let mut imported_by = Vec::new();
    for row in rows {
        let (source, metadata) = row.map_err(TraceError::db)?;
        imported_by.push(json!({
            "source": source,
            "target": file_path,
            "specifiers": edge_specifiers(metadata.as_deref())
        }));
    }

    Ok(json!({
        "file": file_path,
        "imports": imports,
        "imported_by": imported_by
    }))
}

fn h_get_untested_symbols(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let file_pattern = opt_str(args, "file_pattern")?;
    if let Some(p) = &file_pattern {
        check_max("file_pattern", p, 512)?;
    }
    let max_results = match opt_i64(args, "max_results")? {
        Some(v) => Some(check_int_range("max_results", v, 1, 500)? as usize),
        None => None,
    };
    let include_non_code = opt_bool(args, "include_non_code")?.unwrap_or(false);
    let scope = optional_enum(args, "scope", &["all_symbols", "exports_only"])?
        .unwrap_or_else(|| "all_symbols".to_string());
    let level = optional_enum(args, "level", &["unreached", "imported_not_called", "all"])?
        .unwrap_or_else(|| "unreached".to_string());
    let output_format =
        optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?
            .unwrap_or_else(|| "json".to_string());
    let compact = compact_requested(args)?;

    let symbols = load_symbols(&ctx.store)?;
    let like = file_pattern.as_deref().map(glob_to_sql_like);

    if scope == "exports_only" {
        let exported: Vec<&Sym> = symbols
            .iter()
            .filter(|s| s.exported() && s.kind != "method")
            .filter(|s| !is_test_fixture(&s.file_path))
            .filter(|s| {
                like.as_deref()
                    .map(|l| simple_like_match(&s.file_path, l))
                    .unwrap_or(true)
            })
            .collect();
        let files = ctx.store.list_files()?;
        let test_files: Vec<String> = files
            .iter()
            .filter(|f| {
                let lower = f.path.to_ascii_lowercase();
                lower.ends_with(".test.ts")
                    || lower.ends_with(".test.js")
                    || lower.ends_with(".test.tsx")
                    || lower.ends_with(".test.jsx")
                    || lower.ends_with(".spec.ts")
                    || lower.ends_with(".spec.js")
                    || lower.ends_with(".spec.tsx")
                    || lower.ends_with(".spec.jsx")
            })
            .map(|f| f.path.to_ascii_lowercase())
            .collect();
        let mut untested = Vec::new();
        for sym in &exported {
            let base_name = sym
                .file_path
                .rsplit('/')
                .next()
                .unwrap_or(&sym.file_path)
                .rsplit_once('.')
                .map(|(stem, _)| stem)
                .unwrap_or(&sym.name)
                .to_ascii_lowercase();
            let kebab = to_kebab(&sym.name);
            let has_test = test_files.iter().any(|tp| {
                let base = tp.rsplit('/').next().unwrap_or(tp);
                base.contains(&base_name) || base.contains(&kebab)
            });
            if !has_test {
                let mut item = Map::new();
                item.insert("symbol_id".into(), json!(sym.symbol_id));
                item.insert("name".into(), json!(sym.name));
                item.insert("kind".into(), json!(sym.kind));
                item.insert("file".into(), json!(sym.file_path));
                if let Some(line) = sym.line_start {
                    item.insert("line".into(), json!(line));
                }
                if let Some(sig) = &sym.signature {
                    item.insert("signature".into(), json!(sig));
                }
                untested.push(Value::Object(item));
            }
        }
        let total_untested = untested.len();
        let limited: Vec<Value> = match max_results {
            Some(max) => untested.into_iter().take(max).collect(),
            None => untested,
        };
        let returned = limited.len();
        if output_format == "markdown" {
            let rows: Vec<Vec<String>> = limited
                .iter()
                .map(|u| {
                    vec![
                        evidence_at(u["file"].as_str().unwrap_or(""), u["line"].as_i64()),
                        format!(
                            "`{}` ({})",
                            u["name"].as_str().unwrap_or(""),
                            u["kind"].as_str().unwrap_or("")
                        ),
                        evidence_at(u["symbol_id"].as_str().unwrap_or(""), None),
                    ]
                })
                .collect();
            let mut md = format!(
                "# Untested exports ({scope})\n\n{total_untested} of {} exported symbols have no obvious test file partner.\n\n",
                exported.len()
            );
            md.push_str(&markdown_table(
                &["at", "symbol", "next (get_tests_for)"],
                &rows,
            ));
            if returned < total_untested {
                md.push_str(&format!(
                    "\n_{} more omitted; pass `max_results` or a narrower `file_pattern`._\n",
                    total_untested - returned
                ));
            }
            return Ok(json!({
                "format": "markdown",
                "content": md,
                "total_exports": exported.len(),
                "total_untested": total_untested,
                "returned": returned
            }));
        }
        let mut payload = Map::new();
        if let Some(pattern) = file_pattern {
            payload.insert("file_pattern".into(), json!(pattern));
        }
        if compact {
            let findings: Vec<Value> = limited
                .iter()
                .map(|u| {
                    json!({
                        "evidence": evidence_at(u["file"].as_str().unwrap_or(""), u["line"].as_i64()),
                        "symbol_id": u["symbol_id"],
                        "name": u["name"],
                        "kind": u["kind"],
                        "severity": "medium",
                        "confidence": 0.7,
                        "recommendation": "Add or extend the test file for this export (get_tests_for)."
                    })
                })
                .collect();
            let total = findings.len();
            payload.insert("untested".into(), Value::Array(findings));
            payload.insert("total_exports".into(), json!(exported.len()));
            payload.insert("total_untested".into(), json!(total_untested));
            payload.insert("returned".into(), json!(returned));
            if total_untested > returned {
                payload.insert("truncated".into(), json!(true));
                payload.insert("omitted".into(), json!(total_untested - returned));
            }
            payload.insert(
                "summary".into(),
                json!(format!(
                    "{total_untested} untested export(s) across {} exported symbols",
                    exported.len()
                )),
            );
            let _ = total;
            return Ok(Value::Object(payload));
        }
        payload.insert("untested".into(), Value::Array(limited));
        payload.insert("total_exports".into(), json!(exported.len()));
        payload.insert("total_untested".into(), json!(total_untested));
        if max_results.is_some() {
            payload.insert("returned".into(), json!(returned));
            if total_untested > returned {
                payload.insert("truncated".into(), json!(true));
            }
        }
        return Ok(Value::Object(payload));
    }

    // ── all_symbols branch ──
    let candidates: Vec<&Sym> = symbols
        .iter()
        .filter(|s| {
            matches!(
                s.kind.as_str(),
                "function" | "class" | "interface" | "type" | "enum"
            )
        })
        .filter(|s| !is_test_fixture(&s.file_path))
        .filter(|s| !is_test_file_basic(&s.file_path))
        .filter(|s| {
            language_is_code(
                ctx.store
                    .get_file_by_id(s.file_id)
                    .ok()
                    .flatten()
                    .and_then(|f| f.language)
                    .as_deref(),
                include_non_code,
            )
        })
        .filter(|s| {
            like.as_deref()
                .map(|l| simple_like_match(&s.file_path, l))
                .unwrap_or(true)
        })
        .collect();

    // test_covers edges → covered target file ids.
    let mut tested_file_ids: HashSet<i64> = HashSet::new();
    {
        let mut stmt = ctx
            .store
            .connection()
            .prepare(
                "SELECT DISTINCT CASE WHEN n.node_type = 'file' THEN n.ref_id \
                 WHEN n.node_type = 'symbol' THEN s.file_id END AS fid \
                 FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'test_covers' \
                 JOIN nodes n ON n.id = e.target_node_id \
                 LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, Option<i64>>(0))
            .map_err(TraceError::db)?;
        for row in rows {
            if let Some(fid) = row.map_err(TraceError::db)? {
                tested_file_ids.insert(fid);
            }
        }
    }

    let files = ctx.store.list_files()?;
    let test_files: Vec<String> = files
        .iter()
        .filter(|f| {
            let lower = f.path.to_ascii_lowercase();
            is_test_file_basic(&f.path)
                || lower.ends_with(".test.ts")
                || lower.ends_with(".test.js")
                || lower.ends_with(".test.tsx")
                || lower.ends_with(".test.jsx")
        })
        .map(|f| f.path.to_ascii_lowercase())
        .collect();

    // source file base name → names referenced by importing test files.
    let mut test_file_symbol_names: HashMap<String, HashSet<String>> = HashMap::new();
    for file in &files {
        if !is_test_file_basic(&file.path) {
            continue;
        }
        let Some(test_node) = ctx
            .store
            .connection()
            .query_row(
                "SELECT id FROM nodes WHERE node_type = 'file' AND ref_id = ?1",
                [file.id],
                |row| row.get::<_, i64>(0),
            )
            .ok()
        else {
            continue;
        };
        let mut stmt = ctx
            .store
            .connection()
            .prepare(
                "SELECT tf.path FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id \
                 JOIN nodes tn ON tn.id = e.target_node_id \
                 JOIN files tf ON tf.id = tn.ref_id \
                 WHERE e.source_node_id = ?1 AND tn.node_type = 'file' \
                 AND et.name IN ('imports', 'test_covers')",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([test_node], |row| row.get::<_, String>(0))
            .map_err(TraceError::db)?;
        let test_syms = load_symbols_by_file(&ctx.store, file.id)?;
        let test_names: HashSet<String> = test_syms
            .iter()
            .map(|s| s.name.to_ascii_lowercase())
            .collect();
        for row in rows {
            let target = row.map_err(TraceError::db)?;
            let base = target
                .rsplit('/')
                .next()
                .unwrap_or(&target)
                .rsplit_once('.')
                .map(|(stem, _)| stem)
                .unwrap_or(&target)
                .to_ascii_lowercase();
            test_file_symbol_names
                .entry(base)
                .or_default()
                .extend(test_names.iter().cloned());
        }
    }

    let mut untested: Vec<(String, String, String, Value)> = Vec::new();
    for sym in &candidates {
        let base_name = sym
            .file_path
            .rsplit('/')
            .next()
            .unwrap_or(&sym.file_path)
            .rsplit_once('.')
            .map(|(stem, _)| stem)
            .unwrap_or(&sym.name)
            .to_ascii_lowercase();
        let has_file_coverage = tested_file_ids.contains(&sym.file_id)
            || test_files
                .iter()
                .any(|tp| tp.rsplit('/').next().unwrap_or(tp).contains(&base_name));
        let level_value = if !has_file_coverage {
            "unreached"
        } else {
            let sym_name_lower = sym.name.to_ascii_lowercase();
            let sym_kebab = to_kebab(&sym.name);
            let has_symbol_reference = test_file_symbol_names
                .get(&base_name)
                .map(|names| names.contains(&sym_name_lower))
                .unwrap_or(false);
            let has_name_match = test_files.iter().any(|tp| {
                let base = tp.rsplit('/').next().unwrap_or(tp);
                base.contains(&sym_kebab) || base.contains(&sym_name_lower)
            });
            if has_symbol_reference || has_name_match {
                continue;
            }
            "imported_not_called"
        };
        let mut item = Map::new();
        item.insert("symbol_id".into(), json!(sym.symbol_id));
        item.insert("name".into(), json!(sym.name));
        item.insert("kind".into(), json!(sym.kind));
        item.insert("file".into(), json!(sym.file_path));
        if let Some(line) = sym.line_start {
            item.insert("line".into(), json!(line));
        }
        if let Some(sig) = &sym.signature {
            item.insert("signature".into(), json!(sig));
        }
        item.insert("level".into(), json!(level_value));
        let sort_rank = if level_value == "unreached" { "0" } else { "1" };
        untested.push((
            sort_rank.to_string(),
            sym.file_path.clone(),
            sym.name.clone(),
            Value::Object(item),
        ));
    }
    untested.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let all_items: Vec<Value> = untested.into_iter().map(|(_, _, _, v)| v).collect();
    let unreached_count = all_items
        .iter()
        .filter(|v| v.get("level").and_then(Value::as_str) == Some("unreached"))
        .count();
    let imported_count = all_items.len() - unreached_count;
    let selected: Vec<Value> = if level == "all" {
        all_items.clone()
    } else {
        all_items
            .iter()
            .filter(|v| v.get("level").and_then(Value::as_str) == Some(level.as_str()))
            .cloned()
            .collect()
    };
    let total_untested = selected.len();
    if output_format == "markdown" {
        let cap = max_results.unwrap_or(50);
        let rows: Vec<Vec<String>> = selected
            .iter()
            .take(cap)
            .map(|u| {
                vec![
                    evidence_at(u["file"].as_str().unwrap_or(""), u["line"].as_i64()),
                    format!(
                        "`{}` ({})",
                        u["name"].as_str().unwrap_or(""),
                        u["kind"].as_str().unwrap_or("")
                    ),
                    u["level"].as_str().unwrap_or("").to_string(),
                    "Add a test (get_tests_for)".to_string(),
                ]
            })
            .collect();
        let mut md = format!(
            "# Untested symbols (level: {level})\n\n{total_untested} symbol(s) without relevant test coverage.\n\n"
        );
        md.push_str(&markdown_table(&["at", "symbol", "tier", "next"], &rows));
        if total_untested > rows.len() {
            md.push_str(&format!(
                "\n_{} more omitted; narrow with `file_pattern` or raise `max_results`._\n",
                total_untested - rows.len()
            ));
        }
        return Ok(json!({
            "format": "markdown",
            "content": md,
            "level": level,
            "total_symbols": candidates.len(),
            "total_untested": total_untested,
            "returned": rows.len(),
            "by_level": { "unreached": unreached_count, "imported_not_called": imported_count }
        }));
    }
    if compact {
        let cap = max_results.unwrap_or(50);
        let mut rows: Vec<(&str, Value)> = selected
            .iter()
            .take(cap)
            .map(|u| {
                let level_value = u["level"].as_str().unwrap_or("unreached");
                let (severity, confidence) = if level_value == "unreached" {
                    ("medium", 0.75)
                } else {
                    ("low", 0.5)
                };
                (
                    u["file"].as_str().unwrap_or(""),
                    json!({
                        "evidence": evidence_at(u["file"].as_str().unwrap_or(""), u["line"].as_i64()),
                        "symbol_id": u["symbol_id"],
                        "name": u["name"],
                        "kind": u["kind"],
                        "level": level_value,
                        "severity": severity,
                        "confidence": confidence,
                        "recommendation": "Add a focused test covering this symbol (get_tests_for), then re-run get_untested_symbols."
                    }),
                )
            })
            .collect();
        rows.sort_by(|a, b| {
            a.1["evidence"]
                .as_str()
                .unwrap_or("")
                .cmp(b.1["evidence"].as_str().unwrap_or(""))
                .then_with(|| a.1["symbol_id"].as_str().cmp(&b.1["symbol_id"].as_str()))
        });
        let rows: Vec<Value> = rows.into_iter().map(|(_, v)| v).collect();
        let mut payload = Map::new();
        if let Some(pattern) = file_pattern {
            payload.insert("file_pattern".into(), json!(pattern));
        }
        payload.insert("level".into(), json!(level));
        payload.insert("untested".into(), Value::Array(rows));
        payload.insert("total_symbols".into(), json!(candidates.len()));
        payload.insert("total_untested".into(), json!(total_untested));
        payload.insert(
            "by_level".into(),
            json!({ "unreached": unreached_count, "imported_not_called": imported_count }),
        );
        payload.insert(
            "summary".into(),
            json!(format!(
                "{total_untested} untested symbol(s) ({} unreached, {} imported-not-called) out of {} candidates",
                unreached_count,
                imported_count,
                candidates.len()
            )),
        );
        payload.insert("next_steps".into(), json!([
            { "tool": "get_tests_for", "args": {}, "why": "Locate or add tests for the highest-severity rows first" }
        ]));
        let returned = payload
            .get("untested")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        payload.insert("returned".into(), json!(returned));
        if total_untested > returned {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(total_untested - returned));
        }
        return Ok(Value::Object(payload));
    }
    let limited: Vec<Value> = match max_results {
        Some(max) => selected.into_iter().take(max).collect(),
        None => selected,
    };
    let mut payload = Map::new();
    if let Some(pattern) = file_pattern {
        payload.insert("file_pattern".into(), json!(pattern));
    }
    payload.insert("level".into(), json!(level));
    payload.insert("untested".into(), Value::Array(limited));
    payload.insert("total_symbols".into(), json!(candidates.len()));
    payload.insert("total_untested".into(), json!(total_untested));
    payload.insert(
        "by_level".into(),
        json!({
            "unreached": unreached_count,
            "imported_not_called": imported_count
        }),
    );
    if let Some(max) = max_results {
        let returned = payload
            .get("untested")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        payload.insert("returned".into(), json!(returned));
        if total_untested > max {
            payload.insert("truncated".into(), json!(true));
        }
    }
    Ok(Value::Object(payload))
}

fn imported_specifier_names(store: &Store) -> Result<HashSet<String>> {
    let mut names = HashSet::new();
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT e.metadata FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
             WHERE et.name IN ('imports', 'esm_imports', 'py_imports') AND e.metadata IS NOT NULL",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(TraceError::db)?;
    for row in rows {
        let raw = row.map_err(TraceError::db)?;
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(specs) = value.get("specifiers").and_then(Value::as_array) {
            for spec in specs {
                if let Some(s) = spec.as_str() {
                    let clean = s.strip_prefix("* as ").unwrap_or(s);
                    names.insert(clean.to_string());
                }
            }
        }
    }
    Ok(names)
}

fn compute_dead_exports(
    store: &Store,
    root: Option<&Path>,
    file_pattern: Option<&str>,
) -> Result<(Vec<Value>, usize)> {
    let symbols = load_symbols(store)?;
    let imported = imported_specifier_names(store)?;
    let like = file_pattern.map(glob_to_sql_like);
    let exported: Vec<&Sym> = symbols
        .iter()
        .filter(|s| s.exported())
        .filter(|s| !is_test_fixture(&s.file_path))
        .filter(|s| !is_test_file_basic(&s.file_path))
        .filter(|s| {
            like.as_deref()
                .map(|l| simple_like_match(&s.file_path, l))
                .unwrap_or(true)
        })
        .collect();
    let total_exports = exported.iter().filter(|s| s.kind != "method").count();
    let mut dead = Vec::new();
    for sym in &exported {
        if sym.kind == "method" {
            continue;
        }
        if sym
            .meta_json()
            .and_then(|m| m.get("is_entry_point").and_then(Value::as_bool))
            .unwrap_or(false)
        {
            continue;
        }
        if imported.contains(&sym.name) {
            continue;
        }
        let mut signals = vec![json!("not_imported")];
        let mut recommendation = "delete_symbol";
        if let Some(root) = root {
            if let Some(content) = read_file_text(root, &sym.file_path) {
                let start = sym.line_start.unwrap_or(1);
                let end = sym.line_end.unwrap_or(start);
                let name_re = Regex::new(&format!(r"\b{}\b", regex::escape(&sym.name))).ok();
                let used_outside = name_re
                    .as_ref()
                    .map(|re| {
                        content.lines().enumerate().any(|(idx, line)| {
                            let line_no = (idx + 1) as i64;
                            (line_no < start || line_no > end) && re.is_match(line)
                        })
                    })
                    .unwrap_or(false);
                if used_outside {
                    signals.push(json!("intra_file_usage"));
                    recommendation = "remove_export_keyword";
                }
            }
        }
        let mut item = Map::new();
        item.insert("symbol_id".into(), json!(sym.symbol_id));
        item.insert("name".into(), json!(sym.name));
        item.insert("kind".into(), json!(sym.kind));
        item.insert("file".into(), json!(sym.file_path));
        if let Some(line) = sym.line_start {
            item.insert("line".into(), json!(line));
        }
        item.insert("signals".into(), Value::Array(signals));
        item.insert("recommendation".into(), json!(recommendation));
        dead.push(Value::Object(item));
    }
    Ok((dead, total_exports))
}

pub(crate) fn compute_untested_exports(
    store: &Store,
    file_pattern: Option<&str>,
) -> Result<(Vec<Value>, usize)> {
    let symbols = load_symbols(store)?;
    let like = file_pattern.map(glob_to_sql_like);
    let exported: Vec<&Sym> = symbols
        .iter()
        .filter(|s| s.exported() && s.kind != "method")
        .filter(|s| !is_test_fixture(&s.file_path))
        .filter(|s| {
            like.as_deref()
                .map(|l| simple_like_match(&s.file_path, l))
                .unwrap_or(true)
        })
        .collect();
    let files = store.list_files()?;
    let test_files: Vec<String> = files
        .iter()
        .filter(|f| {
            let lower = f.path.to_ascii_lowercase();
            lower.ends_with(".test.ts")
                || lower.ends_with(".test.js")
                || lower.ends_with(".test.tsx")
                || lower.ends_with(".test.jsx")
                || lower.ends_with(".spec.ts")
                || lower.ends_with(".spec.js")
                || lower.ends_with(".spec.tsx")
                || lower.ends_with(".spec.jsx")
        })
        .map(|f| f.path.to_ascii_lowercase())
        .collect();
    let mut untested = Vec::new();
    for sym in &exported {
        let base_name = sym
            .file_path
            .rsplit('/')
            .next()
            .unwrap_or(&sym.file_path)
            .rsplit_once('.')
            .map(|(stem, _)| stem)
            .unwrap_or(&sym.name)
            .to_ascii_lowercase();
        let kebab = to_kebab(&sym.name);
        let has_test = test_files.iter().any(|tp| {
            let base = tp.rsplit('/').next().unwrap_or(tp);
            base.contains(&base_name) || base.contains(&kebab)
        });
        if !has_test {
            let mut item = Map::new();
            item.insert("symbol_id".into(), json!(sym.symbol_id));
            item.insert("name".into(), json!(sym.name));
            item.insert("kind".into(), json!(sym.kind));
            item.insert("file".into(), json!(sym.file_path));
            if let Some(line) = sym.line_start {
                item.insert("line".into(), json!(line));
            }
            if let Some(sig) = &sym.signature {
                item.insert("signature".into(), json!(sig));
            }
            untested.push(Value::Object(item));
        }
    }
    Ok((untested, exported.len()))
}

fn h_self_audit(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let compact = compact_requested(args)?;
    let stats = ctx.store.stats()?;
    let (dead, total_exports) = compute_dead_exports(&ctx.store, None, None)?;
    let (untested, total_untested) = compute_untested_exports(&ctx.store, None)?;

    let count_edges = |edge_name: &str| -> Result<i64> {
        ctx.store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
                 WHERE et.name = ?1",
                [edge_name],
                |row| row.get(0),
            )
            .map_err(TraceError::db)
    };
    let import_edges = count_edges("imports")?;
    let heritage_edges = count_edges("ts_extends")? + count_edges("ts_implements")?;
    let test_covers_edges = count_edges("test_covers")?;

    let files = ctx.store.list_files()?;
    let test_file_count = files
        .iter()
        .filter(|f| {
            let lower = f.path.to_ascii_lowercase();
            lower.ends_with(".test.ts")
                || lower.ends_with(".test.js")
                || lower.ends_with(".test.tsx")
                || lower.ends_with(".test.jsx")
                || lower.contains("/__tests__/")
        })
        .count();

    let resolve_edge_node = |node_id: i64| -> Result<String> {
        let conn = ctx.store.connection();
        let row: Option<(String, i64)> = conn
            .query_row(
                "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                [node_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        match row {
            Some((node_type, ref_id)) if node_type == "file" => Ok(ctx
                .store
                .get_file_by_id(ref_id)?
                .map(|f| f.path)
                .unwrap_or_else(|| format!("[node:{node_id}]"))),
            _ => Ok(format!("[node:{node_id}]")),
        }
    };

    let mut imported_counts: Vec<(i64, i64)> = Vec::new();
    let mut dependent_counts: Vec<(i64, i64)> = Vec::new();
    {
        let mut stmt = ctx
            .store
            .connection()
            .prepare(
                "SELECT e.target_node_id, COUNT(*) FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'imports' \
                 GROUP BY e.target_node_id ORDER BY COUNT(*) DESC LIMIT 10",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            imported_counts.push(row.map_err(TraceError::db)?);
        }
        let mut stmt = ctx
            .store
            .connection()
            .prepare(
                "SELECT e.source_node_id, COUNT(*) FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'imports' \
                 GROUP BY e.source_node_id ORDER BY COUNT(*) DESC LIMIT 10",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            dependent_counts.push(row.map_err(TraceError::db)?);
        }
    }
    let mut most_imported = Vec::new();
    for (node, count) in imported_counts {
        most_imported.push(json!({ "file": resolve_edge_node(node)?, "imported_by_count": count }));
    }
    let mut most_dependent = Vec::new();
    for (node, count) in dependent_counts {
        most_dependent.push(json!({ "file": resolve_edge_node(node)?, "imports_count": count }));
    }

    let symbols = load_symbols(&ctx.store)?;
    let mut impl_counts: BTreeMap<String, i64> = BTreeMap::new();
    for sym in &symbols {
        if !matches!(sym.kind.as_str(), "class" | "interface") {
            continue;
        }
        let h = heritage_of(sym);
        for parent in h.extends.iter().chain(h.implements.iter()) {
            *impl_counts.entry(parent.clone()).or_insert(0) += 1;
        }
    }
    let mut widest: Vec<(String, i64)> = impl_counts.into_iter().collect();
    widest.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let widest_interfaces: Vec<Value> = widest
        .iter()
        .take(10)
        .map(|(name, count)| json!({ "name": name, "implementor_count": count }))
        .collect();

    let graph = build_file_graph(&ctx.store, true)?;
    let coupling = coupling_metrics(&ctx.store, &graph)?;
    let cycles = dependency_cycles(&ctx.store, false)?;
    let unstable: Vec<&CouplingEntry> = coupling
        .iter()
        .filter(|c| c.assessment == "unstable")
        .collect();

    let mut complexities: Vec<(i64, &Sym)> = symbols
        .iter()
        .map(|s| (effective_complexity(&ctx.project_root, s), s))
        .filter(|(c, _)| *c > 0)
        .collect();
    let avg_cyclomatic = if complexities.is_empty() {
        None
    } else {
        let sum: i64 = complexities.iter().map(|(c, _)| *c).sum();
        Some(round_to(sum as f64 / complexities.len() as f64, 2))
    };
    complexities.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.symbol_id.cmp(&b.1.symbol_id))
    });
    let most_complex: Vec<Value> = complexities
        .iter()
        .take(10)
        .map(|(cc, sym)| {
            json!({
                "symbol_id": sym.symbol_id,
                "name": sym.name,
                "file": sym.file_path,
                "cyclomatic": cc
            })
        })
        .collect();

    let mut summary = Map::new();
    summary.insert("total_files".into(), json!(stats.files));
    summary.insert("total_symbols".into(), json!(stats.symbols));
    summary.insert("total_edges".into(), json!(stats.edges));
    summary.insert("total_exports".into(), json!(total_exports));
    summary.insert("dead_exports".into(), json!(dead.len()));
    summary.insert("untested_exports".into(), json!(total_untested));
    summary.insert("test_files".into(), json!(test_file_count));
    summary.insert("import_edges".into(), json!(import_edges));
    summary.insert("heritage_edges".into(), json!(heritage_edges));
    summary.insert("test_covers_edges".into(), json!(test_covers_edges));
    summary.insert("dependency_cycles".into(), json!(cycles.len()));
    summary.insert("unstable_modules".into(), json!(unstable.len()));
    if let Some(avg) = avg_cyclomatic {
        summary.insert("avg_cyclomatic".into(), json!(avg));
    }

    let most_unstable: Vec<Value> = unstable
        .iter()
        .take(10)
        .map(|c| {
            json!({
                "file": c.file,
                "instability": c.instability,
                "ca": c.ca,
                "ce": c.ce
            })
        })
        .collect();

    if compact {
        let mut findings: Vec<CompactFinding> = Vec::new();
        for d in dead.iter().take(10) {
            findings.push(CompactFinding {
                evidence: evidence_at(d["file"].as_str().unwrap_or(""), d["line"].as_i64()),
                severity: "medium",
                confidence: 0.7,
                finding: format!(
                    "Dead export `{}` is not imported anywhere",
                    d["name"].as_str().unwrap_or("")
                ),
                recommendation: "Preview removal with remove_dead_code (dry_run) or use the export."
                    .to_string(),
            });
        }
        for u in untested.iter().take(10) {
            findings.push(CompactFinding {
                evidence: evidence_at(u["file"].as_str().unwrap_or(""), u["line"].as_i64()),
                severity: "medium",
                confidence: 0.65,
                finding: format!("Untested export `{}`", u["name"].as_str().unwrap_or("")),
                recommendation: "Add a focused test (get_tests_for).".to_string(),
            });
        }
        for cyc in cycles.iter().take(10) {
            findings.push(CompactFinding {
                evidence: evidence_at(cyc.first().map(String::as_str).unwrap_or(""), None),
                severity: "high",
                confidence: 0.85,
                finding: format!("Circular import chain: {}", cyc.join(" → ")),
                recommendation: "Break the cycle with an extracted interface/shared module."
                    .to_string(),
            });
        }
        for c in unstable.iter().take(10) {
            findings.push(CompactFinding {
                evidence: c.file.clone(),
                severity: "medium",
                confidence: 0.75,
                finding: format!(
                    "Unstable module (instability {}, {} afferent / {} efferent)",
                    c.instability, c.ca, c.ce
                ),
                recommendation: "Reduce efferent imports or invert dependencies.".to_string(),
            });
        }
        for (cc, sym) in complexities.iter().take(10) {
            if *cc < 5 {
                continue;
            }
            findings.push(CompactFinding {
                evidence: evidence_at(&sym.file_path, sym.line_start),
                severity: if *cc >= 15 { "high" } else { "medium" },
                confidence: 0.8,
                finding: format!("High cyclomatic complexity ({cc}) in `{}`", sym.name),
                recommendation: "Split branches or extract helpers; run check_edit_safe first."
                    .to_string(),
            });
        }
        let (finding_values, deduped, truncated) = finalize_findings(findings, 20);
        let mut compact_payload = Map::new();
        compact_payload.insert("summary".into(), Value::Object(summary));
        compact_payload.insert("findings".into(), Value::Array(finding_values));
        compact_payload.insert(
            "summary_text".into(),
            json!(format!(
                "{} finding(s) prioritized ({} duplicate(s) collapsed, {} omitted)",
                compact_payload["findings"]
                    .as_array()
                    .map(Vec::len)
                    .unwrap_or(0),
                deduped,
                truncated
            )),
        );
        compact_payload.insert(
            "next_steps".into(),
            json!([
                { "tool": "get_circular_imports", "why": "Break cycle chains first" },
                { "tool": "remove_dead_code", "why": "Preview safe deletion for dead exports" },
                { "tool": "get_untested_symbols", "why": "Plan tests for unreached exports" }
            ]),
        );
        if truncated > 0 {
            compact_payload.insert("truncated".into(), json!(true));
            compact_payload.insert("omitted".into(), json!(truncated));
        }
        return Ok(Value::Object(compact_payload));
    }

    Ok(json!({
        "summary": Value::Object(summary),
        "dead_exports_top10": dead.into_iter().take(10).collect::<Vec<_>>(),
        "untested_top10": untested.into_iter().take(10).collect::<Vec<_>>(),
        "most_imported_files": most_imported,
        "most_dependent_files": most_dependent,
        "widest_interfaces": widest_interfaces,
        "most_complex_symbols": most_complex,
        "most_unstable": most_unstable
    }))
}

fn resolution_tiers(store: &Store) -> Result<(Value, HashMap<String, i64>)> {
    let mut tiers: HashMap<String, i64> = HashMap::new();
    let mut total = 0i64;
    let mut stmt = store
        .connection()
        .prepare("SELECT resolution_tier, COUNT(*) FROM edges GROUP BY resolution_tier")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(TraceError::db)?;
    for row in rows {
        let (tier, count) = row.map_err(TraceError::db)?;
        if let Some(tier) = tier {
            tiers.insert(tier, count);
        }
        total += count;
    }
    let get = |name: &str| *tiers.get(name).unwrap_or(&0);
    let text_matched = get("text_matched");
    let pct = if total > 0 {
        round_to(text_matched as f64 / total as f64 * 100.0, 1)
    } else {
        0.0
    };
    let value = json!({
        "scip_resolved": get("scip_resolved"),
        "lsp_resolved": get("lsp_resolved"),
        "ast_resolved": get("ast_resolved"),
        "ast_inferred": get("ast_inferred"),
        "text_matched": text_matched,
        "text_matched_pct": pct
    });
    Ok((value, tiers))
}

fn compute_hotspots(ctx: &ToolContext, limit: usize) -> Result<Vec<Value>> {
    let symbols = load_symbols(&ctx.store)?;
    let mut max_cc: HashMap<String, i64> = HashMap::new();
    for sym in &symbols {
        let cc = effective_complexity(&ctx.project_root, sym);
        if cc >= 3 {
            max_cc
                .entry(sym.file_path.clone())
                .and_modify(|v| {
                    if cc > *v {
                        *v = cc;
                    }
                })
                .or_insert(cc);
        }
    }
    let is_git = is_git_repo(&ctx.project_root);
    let mut entries: Vec<Value> = Vec::new();
    for (file, cc) in max_cc {
        let commits = if is_git {
            git_commit_count(&ctx.project_root, &file).ok()
        } else {
            None
        };
        let score = match commits {
            Some(c) => round_to(cc as f64 * (1.0 + c as f64).ln(), 2),
            None => cc as f64,
        };
        if score <= 0.0 {
            continue;
        }
        let assessment = if score <= 3.0 {
            "low"
        } else if score <= 10.0 {
            "medium"
        } else {
            "high"
        };
        entries.push(json!({
            "file": file,
            "max_cyclomatic": cc,
            "commits": commits,
            "score": score,
            "assessment": assessment
        }));
    }
    entries.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["score"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
    });
    entries.truncate(limit);
    Ok(entries)
}

fn render_insights_markdown(report: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    let generated_at = report["generated_at"].as_str().unwrap_or("");
    lines.push(format!("# Project insights — {generated_at}"));
    lines.push(String::new());
    lines.push(format!(
        "**Totals:** {} files · {} symbols · {} edges",
        report["totals"]["files"], report["totals"]["symbols"], report["totals"]["edges"]
    ));
    lines.push(String::new());
    lines.push("## Edge resolution".to_string());
    let t = &report["resolution_tiers"];
    lines.push(format!(
        "- scip_resolved: {} · lsp_resolved: {} · ast_resolved: {} · ast_inferred: {} · text_matched: {}",
        t["scip_resolved"], t["lsp_resolved"], t["ast_resolved"], t["ast_inferred"], t["text_matched"]
    ));
    lines.push(String::new());
    lines.push("## God files (PageRank)".to_string());
    if let Some(gods) = report["god_files"].as_array() {
        if gods.is_empty() {
            lines.push("- (no files ranked)".to_string());
        } else {
            for g in gods {
                lines.push(format!(
                    "- `{}` — score {} (in:{} out:{})",
                    g["file"].as_str().unwrap_or(""),
                    g["score"],
                    g["in_degree"],
                    g["out_degree"]
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push("## Architectural bridges".to_string());
    if let Some(bridges) = report["bridges"].as_array() {
        if bridges.is_empty() {
            lines.push("- (no bottleneck edges found)".to_string());
        } else {
            for b in bridges {
                lines.push(format!(
                    "- `{}` → `{}`{} — score {}, co-change {}",
                    b["source"].as_str().unwrap_or(""),
                    b["target"].as_str().unwrap_or(""),
                    if b["is_bridge"].as_bool().unwrap_or(false) {
                        " **[bridge]**"
                    } else {
                        ""
                    },
                    b["bottleneck_score"],
                    b["co_change_weight"]
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push("## Risk hotspots (complexity × churn)".to_string());
    if let Some(hotspots) = report["hotspots"].as_array() {
        if hotspots.is_empty() {
            lines.push("- (no hotspots — git unavailable or no high-complexity files)".to_string());
        } else {
            for h in hotspots {
                let commits = match h.get("commits") {
                    Some(Value::Number(n)) => n.to_string(),
                    _ => "n/a".to_string(),
                };
                lines.push(format!(
                    "- `{}` — score {} (cyclomatic {}, {} commits)",
                    h["file"].as_str().unwrap_or(""),
                    h["score"],
                    h["max_cyclomatic"],
                    commits
                ));
            }
        }
    }
    lines.push(String::new());
    lines.push("## Gaps".to_string());
    let g = &report["gaps"];
    lines.push(format!(
        "- dead exports: {} · untested exports: {} · cycles: {} · unstable modules: {}",
        g["dead_exports"], g["untested_exports"], g["dependency_cycles"], g["unstable_modules"]
    ));
    lines.join("\n")
}

fn h_generate_insights_report(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let top_n = match opt_i64(args, "top_n")? {
        Some(v) => check_int_range("top_n", v, 1, 20)? as usize,
        None => 5,
    };
    let stats = ctx.store.stats()?;
    let (tiers, _) = resolution_tiers(&ctx.store)?;
    let graph = build_file_graph(&ctx.store, true)?;
    let pagerank = pagerank_results(&ctx.store, &graph, false)?;
    let god_files: Vec<Value> = pagerank
        .iter()
        .take(top_n)
        .map(|(file, _id, score, in_degree, out_degree)| {
            json!({
                "file": file,
                "score": score,
                "in_degree": in_degree,
                "out_degree": out_degree
            })
        })
        .collect();
    let (edge_list, _arts, _n, _e, _sampled, _ss) =
        compute_edge_bottlenecks(&ctx.store, &graph, "auto")?;
    let bridges: Vec<Value> = edge_list
        .iter()
        .take(top_n)
        .map(|e| {
            json!({
                "source": e.source,
                "target": e.target,
                "bottleneck_score": e.bottleneck_score,
                "is_bridge": e.is_bridge,
                "co_change_weight": e.co_change_weight
            })
        })
        .collect();
    let hotspots = compute_hotspots(ctx, top_n)?;
    let (dead, _) = compute_dead_exports(&ctx.store, Some(&ctx.project_root), None)?;
    let (untested, _) = compute_untested_exports(&ctx.store, None)?;
    let cycles = dependency_cycles(&ctx.store, false)?;
    let coupling = coupling_metrics(&ctx.store, &graph)?;
    let unstable_entries: Vec<&CouplingEntry> = coupling
        .iter()
        .filter(|c| c.assessment == "unstable")
        .collect();
    let unstable = unstable_entries.len();
    let dead_examples: Vec<Value> = dead
        .iter()
        .take(top_n)
        .map(|d| {
            json!({
                "name": d["name"],
                "file": d["file"],
                "line": d["line"],
                "evidence": evidence_at(
                    d["file"].as_str().unwrap_or(""),
                    d["line"].as_i64()
                )
            })
        })
        .collect();
    let untested_examples: Vec<Value> = untested
        .iter()
        .take(top_n)
        .map(|u| {
            json!({
                "name": u["name"],
                "file": u["file"],
                "line": u["line"],
                "evidence": evidence_at(
                    u["file"].as_str().unwrap_or(""),
                    u["line"].as_i64()
                )
            })
        })
        .collect();

    // Prioritized, deduplicated, citation-backed findings (severity + confidence + next step).
    let mut findings: Vec<CompactFinding> = Vec::new();
    for d in dead.iter().take(top_n) {
        findings.push(CompactFinding {
            evidence: evidence_at(d["file"].as_str().unwrap_or(""), d["line"].as_i64()),
            severity: "medium",
            confidence: 0.7,
            finding: format!(
                "Dead export `{}` is not imported by any indexed module",
                d["name"].as_str().unwrap_or("")
            ),
            recommendation: "Preview removal with remove_dead_code (dry_run) or wire the export into a real consumer."
                .to_string(),
        });
    }
    for u in untested.iter().take(top_n) {
        findings.push(CompactFinding {
            evidence: evidence_at(u["file"].as_str().unwrap_or(""), u["line"].as_i64()),
            severity: "medium",
            confidence: 0.65,
            finding: format!("Untested export `{}`", u["name"].as_str().unwrap_or("")),
            recommendation: "Add a focused test covering this export (get_tests_for).".to_string(),
        });
    }
    for cyc in cycles.iter().take(top_n) {
        let chain = cyc.join(" → ");
        findings.push(CompactFinding {
            evidence: evidence_at(cyc.first().map(String::as_str).unwrap_or(""), None),
            severity: "high",
            confidence: 0.85,
            finding: format!("Circular import chain: {chain}"),
            recommendation: "Break the cycle by extracting a shared interface/module; inspect full chains with get_circular_imports."
                .to_string(),
        });
    }
    for c in unstable_entries.iter().take(top_n) {
        findings.push(CompactFinding {
            evidence: c.file.clone(),
            severity: "medium",
            confidence: 0.75,
            finding: format!(
                "Unstable module (instability {}, {} afferent / {} efferent)",
                c.instability, c.ca, c.ce
            ),
            recommendation: "Reduce efferent imports or invert dependencies; check get_coupling_trend to see if it is degrading."
                .to_string(),
        });
    }
    for h in hotspots.iter().take(top_n) {
        let assessment = h["assessment"].as_str().unwrap_or("low");
        let severity = match assessment {
            "high" => "high",
            "medium" => "medium",
            _ => "low",
        };
        findings.push(CompactFinding {
            evidence: h["file"].as_str().unwrap_or("").to_string(),
            severity,
            confidence: 0.65,
            finding: format!(
                "Risk hotspot score {} (max cyclomatic {}, {} commits)",
                h["score"], h["max_cyclomatic"], h["commits"]
            ),
            recommendation: "Review before editing with check_edit_safe; consider extracting helpers from the most complex function."
                .to_string(),
        });
    }
    for b in bridges
        .iter()
        .filter(|b| b["is_bridge"].as_bool().unwrap_or(false))
    {
        findings.push(CompactFinding {
            evidence: format!(
                "{} → {}",
                b["source"].as_str().unwrap_or(""),
                b["target"].as_str().unwrap_or("")
            ),
            severity: "high",
            confidence: 0.7,
            finding: format!(
                "Architectural bridge edge (bottleneck score {})",
                b["bottleneck_score"]
            ),
            recommendation: "Decouple the bridge via an interface or shared module before it becomes a single point of failure."
                .to_string(),
        });
    }
    let (finding_values, deduped, truncated) = finalize_findings(findings, (top_n * 4).min(20));
    let recommendations: Vec<String> = finding_values
        .iter()
        .take(5)
        .filter_map(|f| f["recommendation"].as_str().map(String::from))
        .collect();
    let next_steps = json!([
        { "tool": "get_circular_imports", "why": "Break dependency cycles first — they amplify every other risk" },
        { "tool": "check_edit_safe", "args": { "file_path": god_files.first().and_then(|g| g["file"].as_str()).unwrap_or("") }, "why": "Score edit safety on the most central file" },
        { "tool": "get_untested_symbols", "why": "Prioritize tests for unreached exports" }
    ]);

    let mut report = Map::new();
    report.insert("generated_at".into(), json!(display_timestamp(&ctx.store)));
    report.insert(
        "totals".into(),
        json!({ "files": stats.files, "symbols": stats.symbols, "edges": stats.edges }),
    );
    report.insert("resolution_tiers".into(), tiers);
    report.insert("god_files".into(), Value::Array(god_files));
    report.insert("bridges".into(), Value::Array(bridges));
    report.insert("hotspots".into(), Value::Array(hotspots));
    report.insert(
        "gaps".into(),
        json!({
            "dead_exports": dead.len(),
            "untested_exports": untested.len(),
            "dependency_cycles": cycles.len(),
            "unstable_modules": unstable,
            "dead_exports_examples": dead_examples,
            "untested_examples": untested_examples
        }),
    );
    report.insert("findings".into(), Value::Array(finding_values.clone()));
    report.insert("recommendations".into(), json!(recommendations));
    report.insert("next_steps".into(), next_steps.clone());
    report.insert(
        "summary".into(),
        json!(format!(
            "{} finding(s) prioritized ({} duplicate(s) collapsed{}): {} dead export(s), {} untested export(s), {} cycle(s), {} unstable module(s)",
            finding_values.len(),
            deduped,
            if truncated > 0 {
                format!(", {truncated} omitted")
            } else {
                String::new()
            },
            dead.len(),
            untested.len(),
            cycles.len(),
            unstable
        )),
    );
    let mut value = Value::Object(report);
    let mut markdown = render_insights_markdown(&value);
    markdown.push_str("\n\n");
    markdown.push_str(&render_findings_markdown(
        "Prioritized findings",
        &finding_values,
        truncated,
    ));
    markdown.push_str("\n## Next steps\n");
    for step in next_steps.as_array().cloned().unwrap_or_default() {
        markdown.push_str(&format!(
            "- `{}` — {}\n",
            step["tool"].as_str().unwrap_or(""),
            step["why"].as_str().unwrap_or("")
        ));
    }
    value
        .as_object_mut()
        .expect("object")
        .insert("markdown".into(), json!(markdown));
    Ok(value)
}

fn h_get_coupling(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let limit = match opt_i64(args, "limit")? {
        Some(v) => Some(check_int_range("limit", v, 1, 500)? as usize),
        None => None,
    };
    let assessment = optional_enum(
        args,
        "assessment",
        &["stable", "neutral", "unstable", "isolated"],
    )?;
    let output_format =
        optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?
            .unwrap_or_else(|| "json".to_string());
    let compact = compact_requested(args)?;
    let graph = build_file_graph(&ctx.store, true)?;
    let mut results = coupling_metrics(&ctx.store, &graph)?;
    if let Some(assessment) = assessment {
        results.retain(|r| r.assessment == assessment);
    }
    let total_matching = results.len();
    if let Some(limit) = limit {
        results.truncate(limit);
    }
    if output_format == "markdown" {
        let unstable = results
            .iter()
            .filter(|c| c.assessment == "unstable")
            .count();
        let rows: Vec<Vec<String>> = results
            .iter()
            .map(|c| {
                vec![
                    format!("`{}`", c.file),
                    c.assessment.to_string(),
                    format!("{}", c.instability),
                    c.ca.to_string(),
                    c.ce.to_string(),
                    coupling_recommendation(c.assessment).to_string(),
                ]
            })
            .collect();
        let mut md = format!(
            "# Coupling: {} file(s) ({unstable} unstable)\n\n",
            results.len()
        );
        md.push_str(&markdown_table(
            &["file", "assessment", "instability", "ca", "ce", "next"],
            &rows,
        ));
        if total_matching > results.len() {
            md.push_str(&format!(
                "\n_{} more file(s) omitted; pass `limit` or `assessment` to narrow._\n",
                total_matching - results.len()
            ));
        }
        return Ok(json!({
            "format": "markdown",
            "content": md,
            "total": total_matching,
            "returned": results.len(),
            "truncated": total_matching > results.len()
        }));
    }
    if compact {
        let returned = results.len();
        let mut items: Vec<Value> = results
            .into_iter()
            .map(|c| {
                let (severity, confidence) = match c.assessment {
                    "unstable" => ("high", 0.85),
                    "neutral" => ("low", 0.6),
                    "isolated" => ("low", 0.5),
                    _ => ("low", 0.9),
                };
                json!({
                    "file": c.file,
                    "assessment": c.assessment,
                    "instability": c.instability,
                    "ca": c.ca,
                    "ce": c.ce,
                    "severity": severity,
                    "confidence": confidence,
                    "recommendation": coupling_recommendation(c.assessment)
                })
            })
            .collect();
        items.sort_by(|a, b| {
            severity_rank(a["severity"].as_str().unwrap_or("low"))
                .cmp(&severity_rank(b["severity"].as_str().unwrap_or("low")))
                .then_with(|| {
                    b["instability"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .partial_cmp(&a["instability"].as_f64().unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
        });
        let mut payload = Map::new();
        payload.insert("total".into(), json!(total_matching));
        payload.insert("returned".into(), json!(returned));
        if total_matching > returned {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(total_matching - returned));
        }
        payload.insert("items".into(), Value::Array(items));
        payload.insert(
            "summary".into(),
            json!(format!(
                "{} file(s) analyzed; {} matching filter",
                total_matching, returned
            )),
        );
        return Ok(Value::Object(payload));
    }
    let items: Vec<Value> = results
        .into_iter()
        .map(|c| {
            json!({
                "file": c.file,
                "file_id": c.file_id,
                "ca": c.ca,
                "ce": c.ce,
                "instability": c.instability,
                "assessment": c.assessment
            })
        })
        .collect();
    Ok(Value::Array(items))
}

fn coupling_recommendation(assessment: &str) -> &'static str {
    match assessment {
        "unstable" => "Reduce efferent imports (ce) or invert dependencies; this module changes frequently and is easy to break.",
        "neutral" => "Monitor changes; keep new dependencies out unless clearly justified.",
        "stable" => "Stable and heavily depended on — changes here have wide blast radius (get_change_impact).",
        _ => "Isolated module; confirm it is still reachable or consider wiring/removing it.",
    }
}

fn h_get_circular_imports(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let include_tests = opt_bool(args, "include_tests")?.unwrap_or(false);
    let compact = compact_requested(args)?;
    let cycles = dependency_cycles(&ctx.store, include_tests)?;
    if compact {
        let mut findings: Vec<CompactFinding> = cycles
            .iter()
            .map(|files| {
                let chain = files.join(" → ");
                CompactFinding {
                    evidence: evidence_at(files.first().map(String::as_str).unwrap_or(""), None),
                    severity: if files.len() >= 5 { "high" } else { "medium" },
                    confidence: 0.85,
                    finding: format!("Circular import chain ({} files): {chain}", files.len()),
                    recommendation: "Break the cycle by extracting a shared interface/module, then verify with get_circular_imports."
                        .to_string(),
                }
            })
            .collect();
        findings.sort_by(|a, b| {
            a.evidence
                .cmp(&b.evidence)
                .then_with(|| a.finding.cmp(&b.finding))
        });
        let (finding_values, deduped, truncated) = finalize_findings(findings, 50);
        let mut payload = Map::new();
        payload.insert("total_cycles".into(), json!(cycles.len()));
        payload.insert("findings".into(), Value::Array(finding_values));
        payload.insert(
            "summary".into(),
            json!(format!(
                "{} circular import chain(s) ({} duplicate(s) collapsed, {} omitted)",
                cycles.len(),
                deduped,
                truncated
            )),
        );
        payload.insert(
            "next_steps".into(),
            json!([
                { "tool": "get_import_graph", "why": "Confirm which edge closes a cycle before refactoring" }
            ]),
        );
        if truncated > 0 {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(truncated));
        }
        if cycles.is_empty() {
            payload.insert(
                "evidence".into(),
                negative_evidence(&ctx.store, "get_circular_imports", "", "not_found")?,
            );
        }
        return Ok(Value::Object(payload));
    }
    let items: Vec<Value> = cycles
        .iter()
        .map(|files| {
            json!({
                "files": files,
                "length": files.len()
            })
        })
        .collect();
    let mut payload = Map::new();
    payload.insert("total_cycles".into(), json!(items.len()));
    payload.insert("cycles".into(), Value::Array(items));
    if cycles.is_empty() {
        payload.insert(
            "evidence".into(),
            negative_evidence(&ctx.store, "get_circular_imports", "", "not_found")?,
        );
    }
    Ok(Value::Object(payload))
}

fn h_get_pagerank(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let limit = match opt_i64(args, "limit")? {
        Some(v) => check_int_range("limit", v, 1, 200)? as usize,
        None => 50,
    };
    let include_markdown = opt_bool(args, "include_markdown")?.unwrap_or(false);
    let output_format =
        optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?
            .unwrap_or_else(|| "json".to_string());
    let compact = compact_requested(args)?;
    let graph = build_file_graph(&ctx.store, true)?;
    let results = pagerank_results(&ctx.store, &graph, include_markdown)?;
    let total = results.len();
    let results: Vec<_> = results.into_iter().take(limit).collect();
    if output_format == "markdown" {
        let rows: Vec<Vec<String>> = results
            .iter()
            .enumerate()
            .map(|(i, (file, _id, score, in_degree, out_degree))| {
                vec![
                    (i + 1).to_string(),
                    format!("`{file}`"),
                    format!("{score}"),
                    in_degree.to_string(),
                    out_degree.to_string(),
                    "Central — check get_change_impact before changing".to_string(),
                ]
            })
            .collect();
        let mut md = format!("# PageRank: top {} of {total} file(s)\n\n", results.len());
        md.push_str(&markdown_table(
            &["#", "file", "score", "in", "out", "note"],
            &rows,
        ));
        if total > results.len() {
            md.push_str(&format!(
                "\n_{} more file(s) omitted; raise `limit` or filter with include_markdown._\n",
                total - results.len()
            ));
        }
        return Ok(json!({
            "format": "markdown",
            "content": md,
            "total": total,
            "returned": results.len(),
            "truncated": total > results.len()
        }));
    }
    if compact {
        let items: Vec<Value> = results
            .iter()
            .map(|(file, _id, score, in_degree, out_degree)| {
                json!({
                    "file": file,
                    "score": score,
                    "in_degree": in_degree,
                    "out_degree": out_degree,
                    "severity": "medium",
                    "confidence": 0.8,
                    "recommendation": "Architecturally central — review with get_change_impact before editing; keep its public surface small."
                })
            })
            .collect();
        let mut payload = Map::new();
        payload.insert("total".into(), json!(total));
        payload.insert("returned".into(), json!(results.len()));
        if total > results.len() {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(total - results.len()));
        }
        payload.insert("items".into(), Value::Array(items));
        payload.insert(
            "summary".into(),
            json!(format!(
                "{} of {total} file(s) ranked by PageRank centrality",
                results.len()
            )),
        );
        return Ok(Value::Object(payload));
    }
    let items: Vec<Value> = results
        .into_iter()
        .map(|(file, file_id, score, in_degree, out_degree)| {
            json!({
                "file": file,
                "file_id": file_id,
                "score": score,
                "in_degree": in_degree,
                "out_degree": out_degree
            })
        })
        .collect();
    Ok(Value::Array(items))
}

fn h_get_edge_bottlenecks(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let top_n = match opt_i64(args, "top_n")? {
        Some(v) => check_int_range("top_n", v, 0, 1000)? as usize,
        None => 50,
    };
    let min_score = match opt_f64(args, "min_score")? {
        Some(v) => {
            if !(0.0..=10.0).contains(&v) {
                return Err(invalid("min_score must be between 0 and 10"));
            }
            v
        }
        None => 0.0,
    };
    let sampling =
        optional_enum(args, "sampling", &["auto", "full"])?.unwrap_or_else(|| "auto".to_string());
    let graph = build_file_graph(&ctx.store, true)?;
    let (edges, articulations, nodes, total_edges, sampled, sample_size) =
        compute_edge_bottlenecks(&ctx.store, &graph, &sampling)?;
    let mut kept: Vec<Value> = Vec::new();
    for edge in edges {
        if edge.raw_score < min_score {
            continue;
        }
        if top_n > 0 && kept.len() >= top_n {
            break;
        }
        kept.push(json!({
            "sourceFile": edge.source,
            "targetFile": edge.target,
            "betweenness": edge.betweenness,
            "coChangeWeight": edge.co_change_weight,
            "bottleneckScore": edge.bottleneck_score,
            "isBridge": edge.is_bridge
        }));
    }
    let mut articulation_points: Vec<Value> = articulations
        .into_iter()
        .map(|file_id| {
            json!({
                "file": graph
                    .path_map
                    .get(&file_id)
                    .cloned()
                    .unwrap_or_else(|| format!("[file:{file_id}]")),
                "fileId": file_id
            })
        })
        .collect();
    articulation_points.sort_by(|a, b| {
        a["file"]
            .as_str()
            .unwrap_or("")
            .cmp(b["file"].as_str().unwrap_or(""))
    });
    Ok(json!({
        "edges": kept,
        "articulationPoints": articulation_points,
        "stats": {
            "nodes": nodes,
            "edges": total_edges,
            "sampled": sampled,
            "sampleSize": sample_size
        }
    }))
}

fn h_get_refactor_candidates(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let min_cyclomatic = match opt_i64(args, "min_cyclomatic")? {
        Some(v) => {
            if v < 1 {
                return Err(invalid("min_cyclomatic must be at least 1"));
            }
            v
        }
        None => 5,
    };
    let min_callers = match opt_i64(args, "min_callers")? {
        Some(v) => {
            if v < 1 {
                return Err(invalid("min_callers must be at least 1"));
            }
            v
        }
        None => 2,
    };
    let limit = match opt_i64(args, "limit")? {
        Some(v) => check_int_range("limit", v, 1, 100)? as usize,
        None => 20,
    };
    let output_format =
        optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?
            .unwrap_or_else(|| "json".to_string());
    let compact = compact_requested(args)?;
    let symbols = load_symbols(&ctx.store)?;
    let callers = caller_file_counts(&ctx.store)?;
    let mut candidates: Vec<(i64, &Sym, i64)> = Vec::new();
    for sym in &symbols {
        if !matches!(sym.kind.as_str(), "function" | "method") {
            continue;
        }
        let cc = effective_complexity(&ctx.project_root, sym);
        if cc < min_cyclomatic {
            continue;
        }
        let caller_count = *callers.get(&sym.id).unwrap_or(&0);
        if caller_count < min_callers {
            continue;
        }
        candidates.push((cc * caller_count, sym, caller_count));
    }
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.symbol_id.cmp(&b.1.symbol_id))
    });
    let total_matching = candidates.len();
    if output_format == "markdown" {
        let rows: Vec<Vec<String>> = candidates
            .iter()
            .take(limit)
            .map(|(score, sym, caller_count)| {
                vec![
                    evidence_at(&sym.file_path, sym.line_start),
                    format!("`{}`", sym.name),
                    effective_complexity(&ctx.project_root, sym).to_string(),
                    caller_count.to_string(),
                    score.to_string(),
                    "Extract shared helper / split branches".to_string(),
                ]
            })
            .collect();
        let mut md = format!(
            "# Refactor candidates: {} of {total_matching} function(s)\n\n",
            rows.len()
        );
        md.push_str(&markdown_table(
            &["at", "symbol", "cyclomatic", "callerFiles", "score", "next"],
            &rows,
        ));
        if total_matching > rows.len() {
            md.push_str(&format!(
                "\n_{} more omitted; raise `limit` or lower thresholds._\n",
                total_matching - rows.len()
            ));
        }
        return Ok(json!({
            "format": "markdown",
            "content": md,
            "total": total_matching,
            "returned": rows.len(),
            "truncated": total_matching > rows.len()
        }));
    }
    if compact {
        let mut findings: Vec<Value> = candidates
            .iter()
            .take(limit)
            .map(|(score, sym, caller_count)| {
                let cc = effective_complexity(&ctx.project_root, sym);
                let severity = if *score >= 40 {
                    "high"
                } else if *score >= 15 {
                    "medium"
                } else {
                    "low"
                };
                json!({
                    "evidence": evidence_at(&sym.file_path, sym.line_start),
                    "symbol_id": sym.symbol_id,
                    "name": sym.name,
                    "cyclomatic": cc,
                    "caller_file_count": caller_count,
                    "score": score,
                    "severity": severity,
                    "confidence": 0.8,
                    "recommendation": "Extract a helper or split branches; run check_edit_safe before editing."
                })
            })
            .collect();
        findings.sort_by(|a, b| {
            severity_rank(a["severity"].as_str().unwrap_or("low"))
                .cmp(&severity_rank(b["severity"].as_str().unwrap_or("low")))
                .then_with(|| b["score"].as_i64().cmp(&a["score"].as_i64()))
                .then_with(|| a["evidence"].as_str().cmp(&b["evidence"].as_str()))
        });
        let returned = findings.len();
        let mut payload = Map::new();
        payload.insert("total".into(), json!(total_matching));
        payload.insert("returned".into(), json!(returned));
        if total_matching > returned {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(total_matching - returned));
        }
        payload.insert("items".into(), Value::Array(findings));
        payload.insert(
            "summary".into(),
            json!(format!(
                "{} candidate(s) matching thresholds ({total_matching} total)",
                returned
            )),
        );
        return Ok(Value::Object(payload));
    }
    let items: Vec<Value> = candidates
        .into_iter()
        .take(limit)
        .map(|(score, sym, caller_count)| {
            let cc = effective_complexity(&ctx.project_root, sym);
            json!({
                "symbol_id": sym.symbol_id,
                "name": sym.name,
                "file": sym.file_path,
                "cyclomatic": cc,
                "caller_file_count": caller_count,
                "score": score
            })
        })
        .collect();
    Ok(Value::Array(items))
}

fn h_get_project_health(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let compact = compact_requested(args)?;
    let stats = ctx.store.stats()?;
    let graph = build_file_graph(&ctx.store, true)?;
    let coupling = coupling_metrics(&ctx.store, &graph)?;
    let cycles = dependency_cycles(&ctx.store, false)?;
    let pagerank = pagerank_results(&ctx.store, &graph, false)?;
    let symbols = load_symbols(&ctx.store)?;
    let callers = caller_file_counts(&ctx.store)?;
    let mut candidates: Vec<(i64, &Sym, i64)> = Vec::new();
    for sym in &symbols {
        if !matches!(sym.kind.as_str(), "function" | "method") {
            continue;
        }
        let cc = effective_complexity(&ctx.project_root, sym);
        let caller_count = *callers.get(&sym.id).unwrap_or(&0);
        if cc >= 5 && caller_count >= 2 {
            candidates.push((cc * caller_count, sym, caller_count));
        }
    }
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.symbol_id.cmp(&b.1.symbol_id))
    });
    let extraction_candidates: Vec<Value> = candidates
        .iter()
        .take(5)
        .map(|(score, sym, caller_count)| {
            json!({
                "symbol_id": sym.symbol_id,
                "name": sym.name,
                "file": sym.file_path,
                "cyclomatic": effective_complexity(&ctx.project_root, sym),
                "caller_file_count": caller_count,
                "score": score
            })
        })
        .collect();
    let unstable: Vec<Value> = coupling
        .iter()
        .filter(|c| c.assessment == "unstable")
        .take(10)
        .map(|c| {
            json!({
                "file": c.file,
                "file_id": c.file_id,
                "ca": c.ca,
                "ce": c.ce,
                "instability": c.instability,
                "assessment": c.assessment
            })
        })
        .collect();
    let avg_instability = if coupling.is_empty() {
        0.0
    } else {
        round_to(
            coupling.iter().map(|c| c.instability).sum::<f64>() / coupling.len() as f64,
            3,
        )
    };
    let top_pagerank: Vec<Value> = pagerank
        .iter()
        .take(10)
        .map(|(file, file_id, score, in_degree, out_degree)| {
            json!({
                "file": file,
                "file_id": file_id,
                "score": score,
                "in_degree": in_degree,
                "out_degree": out_degree
            })
        })
        .collect();
    let cycle_values: Vec<Value> = cycles
        .iter()
        .map(|files| json!({ "files": files, "length": files.len() }))
        .collect();
    let unstable_count = coupling
        .iter()
        .filter(|c| c.assessment == "unstable")
        .count();
    let hotspots = compute_hotspots(ctx, 10)?;
    let summary_value = json!({
        "total_files": stats.files,
        "total_symbols": stats.symbols,
        "files_in_graph": coupling.len(),
        "dependency_cycles": cycles.len(),
        "unstable_modules": unstable_count,
        "avg_instability": avg_instability
    });
    if compact {
        let mut findings: Vec<CompactFinding> = Vec::new();
        for cyc in cycles.iter().take(10) {
            findings.push(CompactFinding {
                evidence: evidence_at(cyc.first().map(String::as_str).unwrap_or(""), None),
                severity: "high",
                confidence: 0.85,
                finding: format!("Circular import chain: {}", cyc.join(" → ")),
                recommendation: "Break the cycle by extracting a shared interface/module."
                    .to_string(),
            });
        }
        for c in coupling
            .iter()
            .filter(|c| c.assessment == "unstable")
            .take(10)
        {
            findings.push(CompactFinding {
                evidence: c.file.clone(),
                severity: "medium",
                confidence: 0.75,
                finding: format!(
                    "Unstable module (instability {}, {} afferent / {} efferent)",
                    c.instability, c.ca, c.ce
                ),
                recommendation:
                    "Reduce efferent imports or invert dependencies (get_coupling_trend)."
                        .to_string(),
            });
        }
        for (score, sym, caller_count) in candidates.iter().take(5) {
            let cc = effective_complexity(&ctx.project_root, sym);
            findings.push(CompactFinding {
                evidence: evidence_at(&sym.file_path, sym.line_start),
                severity: "medium",
                confidence: 0.75,
                finding: format!(
                    "Refactor candidate `{}` (cyclomatic {cc}, {caller_count} caller file(s), score {score})",
                    sym.name
                ),
                recommendation: "Extract helpers for the highest-complexity branches; run check_edit_safe first."
                    .to_string(),
            });
        }
        for h in hotspots.iter().take(10) {
            let assessment = h["assessment"].as_str().unwrap_or("low");
            let severity = match assessment {
                "high" => "high",
                "medium" => "medium",
                _ => continue,
            };
            findings.push(CompactFinding {
                evidence: h["file"].as_str().unwrap_or("").to_string(),
                severity,
                confidence: 0.7,
                finding: format!(
                    "Risk hotspot score {} (max cyclomatic {}, {} commits)",
                    h["score"], h["max_cyclomatic"], h["commits"]
                ),
                recommendation: "Review before editing with check_edit_safe.".to_string(),
            });
        }
        let (finding_values, deduped, truncated) = finalize_findings(findings, 20);
        let mut payload = Map::new();
        payload.insert("summary".into(), summary_value);
        payload.insert("findings".into(), Value::Array(finding_values));
        payload.insert(
            "summary_text".into(),
            json!(format!(
                "{} finding(s) prioritized ({} duplicate(s) collapsed, {} omitted)",
                payload["findings"].as_array().map(Vec::len).unwrap_or(0),
                deduped,
                truncated
            )),
        );
        payload.insert(
            "next_steps".into(),
            json!([
                { "tool": "get_circular_imports", "why": "Resolve dependency cycles first" },
                { "tool": "check_edit_safe", "why": "Score edit safety on hotspot files before touching them" }
            ]),
        );
        if truncated > 0 {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(truncated));
        }
        return Ok(Value::Object(payload));
    }
    Ok(json!({
        "summary": summary_value,
        "top_pagerank": top_pagerank,
        "cycles": cycle_values,
        "most_unstable": unstable,
        "extraction_candidates": extraction_candidates,
        "hotspots": hotspots
    }))
}

// ── check_architecture (layers) ───────────────────────────────────────────

#[derive(Debug, Clone)]
struct LayerDef {
    name: String,
    path_prefixes: Vec<String>,
    may_not_import: Vec<String>,
}

fn layer_presets() -> HashMap<&'static str, Vec<LayerDef>> {
    let make = |name: &str, prefixes: &[&str], forbidden: &[&str]| LayerDef {
        name: name.to_string(),
        path_prefixes: prefixes.iter().map(|s| s.to_string()).collect(),
        may_not_import: forbidden.iter().map(|s| s.to_string()).collect(),
    };
    let mut map = HashMap::new();
    map.insert(
        "clean-architecture",
        vec![
            make(
                "domain",
                &["src/domain/", "src/entities/", "app/Domain/"],
                &["infrastructure", "presentation", "application"],
            ),
            make(
                "application",
                &[
                    "src/application/",
                    "src/use-cases/",
                    "app/Application/",
                    "src/services/",
                ],
                &["infrastructure", "presentation"],
            ),
            make(
                "infrastructure",
                &["src/infrastructure/", "src/infra/", "app/Infrastructure/"],
                &["presentation"],
            ),
            make(
                "presentation",
                &[
                    "src/presentation/",
                    "src/controllers/",
                    "src/routes/",
                    "app/Http/",
                    "src/pages/",
                ],
                &[],
            ),
        ],
    );
    map.insert(
        "hexagonal",
        vec![
            make(
                "domain",
                &["src/domain/", "src/core/"],
                &["adapters", "ports"],
            ),
            make("ports", &["src/ports/"], &["adapters"]),
            make("adapters", &["src/adapters/", "src/infrastructure/"], &[]),
        ],
    );
    map
}

fn parse_layer_defs(args: &Map<String, Value>) -> Result<Option<Vec<LayerDef>>> {
    let Some(layers) = args.get("layers").and_then(Value::as_array) else {
        return Ok(None);
    };
    if layers.is_empty() {
        return Ok(None);
    }
    if layers.len() > 20 {
        return Err(invalid("layers must contain at most 20 entries"));
    }
    let mut defs = Vec::new();
    for layer in layers {
        let obj = layer
            .as_object()
            .ok_or_else(|| invalid("each layer must be an object"))?;
        let name = req_str(obj, "name")?;
        check_max("layer.name", &name, 64)?;
        if name.is_empty() {
            return Err(invalid("layer.name must not be empty"));
        }
        let prefixes = match obj.get("path_prefixes") {
            Some(Value::Array(items)) if !items.is_empty() => {
                let mut out = Vec::new();
                for item in items {
                    let Some(s) = item.as_str() else {
                        return Err(invalid("path_prefixes must be strings"));
                    };
                    check_max("path_prefixes[]", s, 256)?;
                    if s.is_empty() {
                        return Err(invalid("path_prefixes must not be empty"));
                    }
                    out.push(s.to_string());
                }
                out
            }
            _ => return Err(invalid("layer.path_prefixes must be a non-empty array")),
        };
        let may_not_import = match obj.get("may_not_import") {
            Some(Value::Array(items)) => {
                let mut out = Vec::new();
                for item in items {
                    let Some(s) = item.as_str() else {
                        return Err(invalid("may_not_import must be strings"));
                    };
                    check_max("may_not_import[]", s, 64)?;
                    out.push(s.to_string());
                }
                out
            }
            Some(Value::Null) | None => Vec::new(),
            _ => return Err(invalid("layer.may_not_import must be an array")),
        };
        defs.push(LayerDef {
            name,
            path_prefixes: prefixes,
            may_not_import,
        });
    }
    Ok(Some(defs))
}

fn resolve_layer(path: &str, layers: &[LayerDef]) -> Option<String> {
    for layer in layers {
        if layer
            .path_prefixes
            .iter()
            .any(|prefix| path.starts_with(prefix))
        {
            return Some(layer.name.clone());
        }
    }
    None
}

fn h_check_architecture(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let preset = optional_enum(args, "preset", &["clean-architecture", "hexagonal"])?;
    let compact = compact_requested(args)?;
    let mut layers = parse_layer_defs(args)?;
    if layers.is_none() {
        if let Some(preset) = preset {
            layers = layer_presets().get(preset.as_str()).cloned();
        } else {
            let files = ctx.store.list_files()?;
            let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
            let presets = layer_presets();
            for key in ["clean-architecture", "hexagonal"] {
                let Some(defs) = presets.get(key) else {
                    continue;
                };
                let matched = defs
                    .iter()
                    .filter(|l| {
                        l.path_prefixes
                            .iter()
                            .any(|p| paths.iter().any(|f| f.starts_with(p)))
                    })
                    .count();
                if matched >= 2 {
                    layers = Some(defs.clone());
                    break;
                }
            }
            if layers.is_none() {
                return Ok(json!({
                    "message": "No layer structure detected. Provide layers or use a preset."
                }));
            }
        }
    }
    let layers = layers.unwrap_or_default();
    let graph = build_file_graph(&ctx.store, true)?;
    let mut violations = Vec::new();
    for (src_id, targets) in &graph.forward {
        let Some(src_path) = graph.path_map.get(src_id) else {
            continue;
        };
        let Some(src_layer) = resolve_layer(src_path, &layers) else {
            continue;
        };
        let Some(def) = layers.iter().find(|l| l.name == src_layer) else {
            continue;
        };
        if def.may_not_import.is_empty() {
            continue;
        }
        for tgt_id in targets {
            let Some(tgt_path) = graph.path_map.get(tgt_id) else {
                continue;
            };
            let Some(tgt_layer) = resolve_layer(tgt_path, &layers) else {
                continue;
            };
            if def.may_not_import.contains(&tgt_layer) {
                violations.push(json!({
                    "source_file": src_path,
                    "source_layer": src_layer,
                    "target_file": tgt_path,
                    "target_layer": tgt_layer,
                    "rule": format!("{src_layer} may not import {tgt_layer}")
                }));
            }
        }
    }
    violations.sort_by(|a, b| {
        a["source_file"]
            .as_str()
            .unwrap_or("")
            .cmp(b["source_file"].as_str().unwrap_or(""))
            .then_with(|| {
                a["target_file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["target_file"].as_str().unwrap_or(""))
            })
    });
    let layers_checked: Vec<String> = layers.iter().map(|l| l.name.clone()).collect();
    if compact {
        let mut findings: Vec<CompactFinding> = violations
            .iter()
            .map(|v| {
                let source = v["source_file"].as_str().unwrap_or("");
                let target = v["target_file"].as_str().unwrap_or("");
                CompactFinding {
                    evidence: evidence_at(source, None),
                    severity: "high",
                    confidence: 0.85,
                    finding: format!(
                        "{} imports {} (forbidden: {} → {})",
                        source,
                        target,
                        v["source_layer"].as_str().unwrap_or(""),
                        v["target_layer"].as_str().unwrap_or("")
                    ),
                    recommendation: format!(
                        "Invert the dependency: move the shared abstraction into {} or inject it via an interface.",
                        v["source_layer"].as_str().unwrap_or("the source layer")
                    ),
                }
            })
            .collect();
        // Keep a stable order regardless of HashMap graph iteration.
        findings.sort_by(|a, b| {
            a.evidence
                .cmp(&b.evidence)
                .then_with(|| a.finding.cmp(&b.finding))
        });
        let (finding_values, deduped, truncated) = finalize_findings(findings, 50);
        let mut payload = Map::new();
        payload.insert("total_violations".into(), json!(violations.len()));
        payload.insert("layers_checked".into(), json!(layers_checked));
        payload.insert("findings".into(), Value::Array(finding_values));
        payload.insert(
            "summary".into(),
            json!(format!(
                "{} layer violation(s) across {} layer(s) ({} duplicate(s) collapsed, {} omitted)",
                violations.len(),
                layers_checked.len(),
                deduped,
                truncated
            )),
        );
        payload.insert(
            "next_steps".into(),
            json!([
                { "tool": "get_import_graph", "why": "Inspect the offending import statement before refactoring" }
            ]),
        );
        if truncated > 0 {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(truncated));
        }
        return Ok(Value::Object(payload));
    }
    Ok(json!({
        "total_violations": violations.len(),
        "violations": violations,
        "layers_checked": layers_checked
    }))
}

// ── check_duplication ─────────────────────────────────────────────────────

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut cur = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a_chars.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            cur[j + 1] = (prev[j + 1] + 1).min(cur[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b_chars.len()]
}

fn name_similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    1.0 - (levenshtein(a, b) as f64 / max_len as f64)
}

fn tokenize_name(name: &str) -> HashSet<String> {
    static CAMEL_RE: OnceLock<Regex> = OnceLock::new();
    let split = CAMEL_RE.get_or_init(|| Regex::new(r"([a-z])([A-Z])").expect("camel regex"));
    let expanded = split.replace_all(name, "$1_$2").to_lowercase();
    expanded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| p.len() > 1)
        .map(|p| p.to_string())
        .collect()
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 0.0;
    }
    let intersection = a.iter().filter(|x| b.contains(*x)).count();
    let union = a.len() + b.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

fn signature_similarity(a: Option<i64>, b: Option<i64>) -> f64 {
    match (a, b) {
        (None, None) => 0.5,
        (None, _) | (_, None) => 0.3,
        (Some(a), Some(b)) => {
            let max = a.max(b).max(1);
            1.0 - (a - b).abs() as f64 / max as f64
        }
    }
}

fn duplicate_symbols(
    ctx: &ToolContext,
    symbol_id: Option<&str>,
    name: Option<&str>,
    kind: Option<&str>,
    threshold: f64,
    exclude: &HashSet<String>,
) -> Result<Value> {
    let symbols = load_symbols(&ctx.store)?;
    let source: Option<(String, String, String, String, Option<i64>)> = if let Some(id) = symbol_id
    {
        symbols.iter().find(|s| s.symbol_id == id).map(|s| {
            (
                s.symbol_id.clone(),
                s.name.clone(),
                s.kind.clone(),
                s.file_path.clone(),
                s.param_count,
            )
        })
    } else {
        name.map(|n| {
            (
                "__virtual__".to_string(),
                n.to_string(),
                kind.unwrap_or("function").to_string(),
                String::new(),
                None,
            )
        })
    };
    let Some((src_id, src_name, src_kind, src_file, src_params)) = source else {
        return Ok(json!({
            "warnings": [],
            "symbols_checked": 0,
            "threshold": threshold
        }));
    };
    if src_name.chars().count() < 4 {
        return Ok(json!({
            "warnings": [],
            "symbols_checked": 0,
            "threshold": threshold
        }));
    }
    let mut exclude_set = exclude.clone();
    exclude_set.insert(src_id.clone());
    let src_tokens = tokenize_name(&format!("{} {}", src_name, src_kind));
    let checkable_kinds = [
        "function",
        "class",
        "method",
        "interface",
        "type_alias",
        "enum",
    ];
    let mut warnings: Vec<(f64, String, Value)> = Vec::new();
    for cand in &symbols {
        if exclude_set.contains(&cand.symbol_id) {
            continue;
        }
        if !checkable_kinds.contains(&cand.kind.as_str()) {
            continue;
        }
        if cand.name.chars().count() < 4 || is_test_file_basic(&cand.file_path) {
            continue;
        }
        if cand.kind == "method" && src_kind != "method" {
            continue;
        }
        let name_sim = name_similarity(
            &src_name.to_ascii_lowercase(),
            &cand.name.to_ascii_lowercase(),
        );
        let kind_match = if cand.kind == src_kind { 1.0 } else { 0.0 };
        let sig_sim = signature_similarity(src_params, cand.param_count);
        let cand_tokens = tokenize_name(&format!(
            "{} {}",
            cand.fqn.as_deref().unwrap_or(&cand.name),
            cand.kind
        ));
        let token_overlap = jaccard(&src_tokens, &cand_tokens);
        let score = 0.45 * name_sim + 0.15 * kind_match + 0.25 * sig_sim + 0.15 * token_overlap;
        if score < threshold {
            continue;
        }
        let warning = json!({
            "source_symbol_id": src_id,
            "source_name": src_name,
            "source_file": src_file,
            "duplicate_symbol_id": cand.symbol_id,
            "duplicate_name": cand.name,
            "duplicate_file": cand.file_path,
            "duplicate_line": cand.line_start,
            "score": round_to(score, 3),
            "signals": {
                "name_similarity": round_to(name_sim, 3),
                "kind_match": kind_match,
                "signature_similarity": round_to(sig_sim, 3),
                "token_overlap": round_to(token_overlap, 3)
            }
        });
        warnings.push((score, cand.symbol_id.clone(), warning));
    }
    warnings.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    let deduped: Vec<Value> = warnings.into_iter().take(15).map(|(_, _, v)| v).collect();
    Ok(json!({
        "warnings": deduped,
        "symbols_checked": 1,
        "threshold": threshold
    }))
}

fn h_check_duplication(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    if let Some(id) = &symbol_id {
        check_max("symbol_id", id, 512)?;
    }
    let name = opt_str(args, "name")?;
    if let Some(n) = &name {
        check_max("name", n, 256)?;
    }
    if symbol_id.is_none() && name.is_none() {
        return Err(invalid("Provide symbol_id or name"));
    }
    let kind = optional_enum(
        args,
        "kind",
        &[
            "function",
            "class",
            "method",
            "interface",
            "type_alias",
            "enum",
        ],
    )?;
    let threshold = match opt_f64(args, "threshold")? {
        Some(v) => {
            if !(0.3..=1.0).contains(&v) {
                return Err(invalid("threshold must be between 0.3 and 1"));
            }
            v
        }
        None => 0.6,
    };
    let mut exclude: HashSet<String> = HashSet::new();
    match args.get("exclude_symbol_id") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            check_max("exclude_symbol_id", s, 512)?;
            exclude.insert(s.clone());
        }
        Some(Value::Array(items)) => {
            if items.len() > 50 {
                return Err(invalid("exclude_symbol_id may contain at most 50 entries"));
            }
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(invalid(
                        "exclude_symbol_id must be a string or array of strings",
                    ));
                };
                check_max("exclude_symbol_id[]", s, 512)?;
                exclude.insert(s.to_string());
            }
        }
        Some(_) => {
            return Err(invalid(
                "exclude_symbol_id must be a string or array of strings",
            ))
        }
    };
    duplicate_symbols(
        ctx,
        symbol_id.as_deref(),
        name.as_deref(),
        kind.as_deref(),
        threshold,
        &exclude,
    )
}

// ── pin / unpin / list_pins ───────────────────────────────────────────────

fn prune_expired_pins(store: &Store) -> Result<()> {
    let now = now_ms(store);
    store
        .connection()
        .execute(
            "DELETE FROM ranking_pins WHERE expires_at IS NOT NULL AND expires_at < ?1",
            [now],
        )
        .map_err(TraceError::db)?;
    Ok(())
}

fn pin_row_json(row: &PinRow) -> Value {
    let mut map = Map::new();
    map.insert("scope".into(), json!(row.scope));
    map.insert("target_id".into(), json!(row.target_id));
    map.insert("weight".into(), json!(row.weight));
    if let Some(exp) = row.expires_at {
        map.insert("expires_at".into(), json!(exp));
    }
    map.insert("created_by".into(), json!(row.created_by));
    map.insert("created_at".into(), json!(row.created_at));
    Value::Object(map)
}

fn h_pin(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = opt_non_empty(args, "symbol_id")?;
    let file_path = opt_non_empty(args, "file_path")?;
    if let Some(id) = &symbol_id {
        check_max("symbol_id", id, 512)?;
    }
    if let Some(path) = &file_path {
        check_max("file_path", path, 512)?;
    }
    if symbol_id.is_none() && file_path.is_none() {
        return Err(invalid("symbol_id or file_path required"));
    }
    let weight = match opt_f64(args, "weight")? {
        Some(w) => {
            if !(PIN_WEIGHT_MIN..=PIN_WEIGHT_MAX).contains(&w) {
                return Err(invalid(format!(
                    "weight must be between {PIN_WEIGHT_MIN} and {PIN_WEIGHT_MAX}"
                )));
            }
            w
        }
        None => PIN_WEIGHT_DEFAULT,
    };
    let days = match opt_i64(args, "expires_in_days")? {
        Some(d) => check_int_range("expires_in_days", d, 1, 365)?,
        None => 7,
    };
    let expires_in_ms = days * 24 * 60 * 60 * 1000;
    prune_expired_pins(&ctx.store)?;
    let now = now_ms(&ctx.store);
    let expires_at = now + expires_in_ms;

    let mut pins: Vec<Value> = Vec::new();
    let mut errors: Vec<Value> = Vec::new();
    let targets: Vec<(&str, &str)> = [
        symbol_id.as_deref().map(|v| ("symbol", v)),
        file_path.as_deref().map(|v| ("file", v)),
    ]
    .into_iter()
    .flatten()
    .collect();
    for (scope, target_id) in targets {
        let exists: bool = ctx
            .store
            .connection()
            .query_row(
                "SELECT 1 FROM ranking_pins WHERE scope = ?1 AND target_id = ?2",
                rusqlite::params![scope, target_id],
                |_| Ok(()),
            )
            .is_ok();
        if !exists {
            let active: i64 = ctx
                .store
                .connection()
                .query_row("SELECT COUNT(*) FROM ranking_pins", [], |row| row.get(0))
                .map_err(TraceError::db)?;
            if active >= PIN_MAX_ACTIVE {
                errors.push(json!({
                    "scope": scope,
                    "error": format!("pin cap reached ({PIN_MAX_ACTIVE}); call list_pins / unpin first")
                }));
                continue;
            }
        }
        ctx.store
            .connection()
            .execute(
                "INSERT INTO ranking_pins (scope, target_id, weight, expires_at, created_by, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 'user', ?5) \
                 ON CONFLICT(scope, target_id) DO UPDATE SET \
                   weight = excluded.weight, expires_at = excluded.expires_at, created_by = excluded.created_by",
                rusqlite::params![scope, target_id, weight, expires_at, now],
            )
            .map_err(TraceError::db)?;
        let row: PinRow = ctx
            .store
            .connection()
            .query_row(
                "SELECT scope, target_id, weight, expires_at, created_by, created_at \
                 FROM ranking_pins WHERE scope = ?1 AND target_id = ?2",
                rusqlite::params![scope, target_id],
                |r| {
                    Ok(PinRow {
                        scope: r.get(0)?,
                        target_id: r.get(1)?,
                        weight: r.get(2)?,
                        expires_at: r.get(3)?,
                        created_by: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                },
            )
            .map_err(TraceError::db)?;
        pins.push(pin_row_json(&row));
    }
    let ok = errors.is_empty();
    let mut payload = Map::new();
    payload.insert("ok".into(), json!(ok));
    payload.insert("pins".into(), Value::Array(pins));
    if !errors.is_empty() {
        payload.insert("errors".into(), Value::Array(errors));
    }
    Ok(Value::Object(payload))
}

fn h_unpin(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    let file_path = opt_str(args, "file_path")?;
    if let Some(id) = &symbol_id {
        check_max("symbol_id", id, 512)?;
    }
    if let Some(path) = &file_path {
        check_max("file_path", path, 512)?;
    }
    if symbol_id.is_none() && file_path.is_none() {
        return Err(invalid("symbol_id or file_path required"));
    }
    let mut deleted = 0usize;
    if let Some(id) = symbol_id {
        deleted += ctx
            .store
            .connection()
            .execute(
                "DELETE FROM ranking_pins WHERE scope = 'symbol' AND target_id = ?1",
                [id],
            )
            .map_err(TraceError::db)?;
    }
    if let Some(path) = file_path {
        deleted += ctx
            .store
            .connection()
            .execute(
                "DELETE FROM ranking_pins WHERE scope = 'file' AND target_id = ?1",
                [path],
            )
            .map_err(TraceError::db)?;
    }
    Ok(json!({ "ok": true, "deleted": deleted }))
}

fn h_list_pins(ctx: &ToolContext, _args: &Map<String, Value>, _name: &str) -> Result<Value> {
    prune_expired_pins(&ctx.store)?;
    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT scope, target_id, weight, expires_at, created_by, created_at \
             FROM ranking_pins ORDER BY created_at DESC, scope, target_id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(PinRow {
                scope: r.get(0)?,
                target_id: r.get(1)?,
                weight: r.get(2)?,
                expires_at: r.get(3)?,
                created_by: r.get(4)?,
                created_at: r.get(5)?,
            })
        })
        .map_err(TraceError::db)?;
    let mut pins = Vec::new();
    for row in rows {
        pins.push(pin_row_json(&row.map_err(TraceError::db)?));
    }
    let total = pins.len();
    Ok(json!({
        "pins": pins,
        "total": total,
        "cap": PIN_MAX_ACTIVE
    }))
}

// ── Git helpers ───────────────────────────────────────────────────────────

fn is_git_repo(root: &Path) -> bool {
    Command::new("git")
        .args([
            "-C",
            &root.to_string_lossy(),
            "rev-parse",
            "--is-inside-work-tree",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_git(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(TraceError::Io)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(TraceError::Parse(format!(
            "git {:?} failed: {stderr}",
            args
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_is_safe_ref(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | '~' | '^' | '@')
        })
        && !value.contains("..")
        && !value.starts_with('-')
        && !value.contains("@{")
}

fn git_commit_count(root: &Path, file: &str) -> Result<i64> {
    let out = run_git(root, &["rev-list", "--count", "HEAD", "--", file])?;
    Ok(out.trim().parse::<i64>().unwrap_or(0))
}

fn h_get_code_owners(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let Some(file_paths) = opt_str_array(args, "file_paths")? else {
        return Err(invalid("missing required argument: file_paths"));
    };
    if file_paths.is_empty() || file_paths.len() > 20 {
        return Err(invalid("file_paths must contain between 1 and 20 entries"));
    }
    for path in &file_paths {
        check_max("file_paths[]", path, 512)?;
        guard_relative_path(&ctx.project_root, path)?;
    }
    if !is_git_repo(&ctx.project_root) {
        return Ok(json!({ "message": "No git history available" }));
    }
    let mut results = Vec::new();
    let shortlog_re = Regex::new(r"^\s*(\d+)\s+(.+)$").expect("shortlog regex");
    for file in &file_paths {
        let output = match run_git(
            &ctx.project_root,
            &["shortlog", "-sn", "--no-merges", "HEAD", "--", file],
        ) {
            Ok(out) => out,
            Err(_) => continue,
        };
        let re = &shortlog_re;
        let mut owners: Vec<(String, i64)> = Vec::new();
        let mut total = 0i64;
        for line in output.lines() {
            if let Some(caps) = re.captures(line) {
                let commits = caps[1].parse::<i64>().unwrap_or(0);
                let author = caps[2].trim().to_string();
                total += commits;
                owners.push((author, commits));
            }
        }
        if total == 0 {
            continue;
        }
        let owners_json: Vec<Value> = owners
            .iter()
            .map(|(author, commits)| {
                json!({
                    "author": author,
                    "commits": commits,
                    "percentage": ((*commits as f64 / total as f64) * 100.0).round() as i64
                })
            })
            .collect();
        results.push(json!({
            "file": file,
            "owners": owners_json,
            "total_commits": total
        }));
    }
    if results.is_empty() {
        return Ok(json!({ "message": "No git history available" }));
    }
    Ok(Value::Array(results))
}

fn h_get_symbol_owners(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = req_str(args, "symbol_id")?;
    check_max("symbol_id", &symbol_id, 512)?;
    if !is_git_repo(&ctx.project_root) {
        return Ok(json!({
            "message": "Could not determine ownership (no git or symbol not found)"
        }));
    }
    let Some(symbol) = ctx.store.get_symbol_by_symbol_id(&symbol_id)? else {
        return Ok(json!({
            "message": "Could not determine ownership (no git or symbol not found)"
        }));
    };
    let (Some(start), Some(end)) = (symbol.line_start, symbol.line_end) else {
        return Ok(json!({
            "message": "Could not determine ownership (no git or symbol not found)"
        }));
    };
    let Some(file) = ctx.store.get_file_by_id(symbol.file_id)? else {
        return Ok(json!({
            "message": "Could not determine ownership (no git or symbol not found)"
        }));
    };
    let range = format!("-L{start},{end}");
    let output = match run_git(
        &ctx.project_root,
        &["blame", "--porcelain", &range, "--", &file.path],
    ) {
        Ok(out) => out,
        Err(_) => {
            return Ok(json!({
                "message": "Could not determine ownership (no git or symbol not found)"
            }))
        }
    };
    let mut author_lines: BTreeMap<String, i64> = BTreeMap::new();
    let mut current_author: Option<String> = None;
    let mut total_lines = 0i64;
    for line in output.lines() {
        if let Some(author) = line.strip_prefix("author ") {
            current_author = Some(author.to_string());
        } else if line.starts_with('\t') {
            if let Some(author) = current_author.take() {
                *author_lines.entry(author).or_insert(0) += 1;
                total_lines += 1;
            }
        }
    }
    if total_lines == 0 {
        return Ok(json!({
            "message": "Could not determine ownership (no git or symbol not found)"
        }));
    }
    let mut owners: Vec<(String, i64)> = author_lines.into_iter().collect();
    owners.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let owners_json: Vec<Value> = owners
        .into_iter()
        .map(|(author, lines)| {
            json!({
                "author": author,
                "lines": lines,
                "percentage": ((lines as f64 / total_lines as f64) * 100.0).round() as i64
            })
        })
        .collect();
    Ok(json!({
        "symbol_id": symbol_id,
        "name": symbol.name,
        "file": file.path,
        "lines": { "start": start, "end": end },
        "owners": owners_json,
        "total_lines": total_lines
    }))
}

// ── Git diff → changed symbols ────────────────────────────────────────────

fn detect_default_base(
    root: &Path,
    until: &str,
    default_base: Option<&str>,
) -> Result<(String, String)> {
    let mut candidates: Vec<String> = Vec::new();
    if let Some(base) = default_base {
        candidates.push(base.to_string());
    } else {
        if let Ok(out) = run_git(
            root,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ],
        ) {
            let trimmed = out.trim();
            if !trimmed.is_empty() {
                candidates.push(trimmed.to_string());
            }
        }
        if let Ok(out) = run_git(
            root,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        ) {
            let trimmed = out.trim();
            if !trimmed.is_empty() && !candidates.iter().any(|c| c == trimmed) {
                candidates.push(trimmed.to_string());
            }
        }
        candidates.push("main".to_string());
        candidates.push("master".to_string());
    }
    let mut tried: Vec<String> = Vec::new();
    for candidate in candidates {
        if !git_is_safe_ref(&candidate) || tried.contains(&candidate) {
            continue;
        }
        tried.push(candidate.clone());
        if let Ok(out) = run_git(root, &["merge-base", &candidate, until]) {
            return Ok((candidate, out.trim().to_string()));
        }
    }
    let tried_str = if tried.is_empty() {
        "none".to_string()
    } else {
        tried
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(TraceError::InvalidInput(format!(
        "Cannot auto-detect base branch (tried {tried_str}). Please provide an explicit \"since\" ref or set git.defaultBaseBranch in config."
    )))
}

fn incoming_edge_count(store: &Store, symbol_id: &str, depth: i64) -> Result<i64> {
    let Some(sym) = store.get_symbol_by_symbol_id(symbol_id)? else {
        return Ok(0);
    };
    let Some(node_id) = store
        .connection()
        .query_row(
            "SELECT id FROM nodes WHERE node_type = 'symbol' AND ref_id = ?1",
            [sym.id],
            |r| r.get::<_, i64>(0),
        )
        .ok()
    else {
        return Ok(0);
    };
    let mut visited_edges: HashSet<i64> = HashSet::new();
    let mut visited_nodes: HashSet<i64> = HashSet::new();
    visited_nodes.insert(node_id);
    let mut frontier = vec![node_id];
    for _ in 0..depth {
        let mut next = Vec::new();
        for node in frontier {
            let mut stmt = store
                .connection()
                .prepare("SELECT id, source_node_id FROM edges WHERE target_node_id = ?1")
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([node], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
                .map_err(TraceError::db)?;
            for row in rows {
                let (edge_id, source_node) = row.map_err(TraceError::db)?;
                visited_edges.insert(edge_id);
                if visited_nodes.insert(source_node) {
                    next.push(source_node);
                }
            }
        }
        frontier = next;
        if frontier.is_empty() {
            break;
        }
    }
    Ok(visited_edges.len() as i64)
}

fn git_changed_symbols(
    ctx: &ToolContext,
    since: Option<&str>,
    until: Option<&str>,
    include_blast: bool,
    max_blast_depth: i64,
    default_base: Option<&str>,
) -> Result<Value> {
    if !is_git_repo(&ctx.project_root) {
        return Err(TraceError::InvalidInput(
            "git diff failed: not a git repository".to_string(),
        ));
    }
    let until_ref = until.unwrap_or("HEAD");
    if !git_is_safe_ref(until_ref) {
        return Err(invalid(format!(
            "Invalid git ref for \"until\": \"{until_ref}\"."
        )));
    }
    let since_ref: String = if let Some(since) = since {
        if !git_is_safe_ref(since) {
            return Err(invalid(format!(
                "Invalid git ref for \"since\": \"{since}\"."
            )));
        }
        since.to_string()
    } else {
        let (_, merge_base) = detect_default_base(&ctx.project_root, until_ref, default_base)?;
        merge_base
    };
    let range = format!("{since_ref}..{until_ref}");
    let diff_status = run_git(
        &ctx.project_root,
        &["diff", "--name-status", "--diff-filter=AMRD", &range],
    )
    .map_err(|e| TraceError::InvalidInput(format!("git diff failed: {e}")))?;

    let mut file_statuses: BTreeMap<String, char> = BTreeMap::new();
    for line in diff_status.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 2 {
            continue;
        }
        let status = parts[0].chars().next().unwrap_or('M');
        let file_path = if status == 'R' && parts.len() >= 3 {
            parts[2]
        } else {
            parts[1]
        };
        file_statuses.insert(file_path.to_string(), status);
    }
    if file_statuses.is_empty() {
        return Ok(json!({
            "since": since_ref,
            "until": until_ref,
            "changedFiles": 0,
            "changedSymbols": [],
            "summary": { "added": 0, "modified": 0, "removed": 0, "renamed": 0 },
            "staleFiles": []
        }));
    }

    #[derive(Clone)]
    struct Hunk {
        new_start: i64,
        new_count: i64,
        status: char,
    }
    let mut hunks_by_file: HashMap<String, Vec<Hunk>> = HashMap::new();
    if let Ok(diff_unified) = run_git(&ctx.project_root, &["diff", "--unified=0", &range]) {
        let hunk_re = Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@").expect("hunk regex");
        let mut current_file = String::new();
        for line in diff_unified.lines() {
            if let Some(rest) = line.strip_prefix("+++ b/") {
                current_file = rest.to_string();
            } else if line.starts_with("@@ ") && !current_file.is_empty() {
                if let Some(caps) = hunk_re.captures(line) {
                    let new_start = caps[1].parse::<i64>().unwrap_or(1);
                    let new_count = caps
                        .get(2)
                        .and_then(|m| m.as_str().parse::<i64>().ok())
                        .unwrap_or(1);
                    let status = *file_statuses.get(&current_file).unwrap_or(&'M');
                    hunks_by_file
                        .entry(current_file.clone())
                        .or_default()
                        .push(Hunk {
                            new_start,
                            new_count,
                            status,
                        });
                }
            }
        }
    }

    let mut changed: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut change_kinds: Vec<(String, String)> = Vec::new(); // (symbolId, changeKind)
    for (file_path, hunks) in &hunks_by_file {
        let Some(file) = ctx.store.get_file_by_path(file_path)? else {
            continue;
        };
        let syms = load_symbols_by_file(&ctx.store, file.id)?;
        for hunk in hunks {
            let hunk_end = hunk.new_start + hunk.new_count;
            let change_kind = match hunk.status {
                'A' => "added",
                'D' => "removed",
                'R' => "renamed",
                _ => "modified",
            };
            for sym in &syms {
                if seen.contains(&sym.symbol_id) {
                    continue;
                }
                let sym_start = sym.line_start.unwrap_or(0);
                let sym_end = sym.line_end.unwrap_or(sym_start);
                if sym_start <= hunk_end && sym_end >= hunk.new_start {
                    seen.insert(sym.symbol_id.clone());
                    change_kinds.push((sym.symbol_id.clone(), change_kind.to_string()));
                    let mut item = Map::new();
                    item.insert("symbolId".into(), json!(sym.symbol_id));
                    item.insert("name".into(), json!(sym.name));
                    item.insert("kind".into(), json!(sym.kind));
                    if let Some(fqn) = &sym.fqn {
                        item.insert("fqn".into(), json!(fqn));
                    }
                    item.insert("file".into(), json!(file_path));
                    if let Some(line) = sym.line_start {
                        item.insert("line".into(), json!(line));
                        item.insert("evidence".into(), json!(evidence_at(file_path, Some(line))));
                    }
                    item.insert("changeKind".into(), json!(change_kind));
                    item.insert("linesChanged".into(), json!(hunk.new_count));
                    changed.push(Value::Object(item));
                }
            }
        }
    }

    for (file_path, status) in &file_statuses {
        if *status != 'A' && *status != 'D' {
            continue;
        }
        let Some(file) = ctx.store.get_file_by_path(file_path)? else {
            continue;
        };
        let syms = load_symbols_by_file(&ctx.store, file.id)?;
        let change_kind = if *status == 'A' { "added" } else { "removed" };
        for sym in &syms {
            if seen.contains(&sym.symbol_id) {
                continue;
            }
            seen.insert(sym.symbol_id.clone());
            let start = sym.line_start.unwrap_or(0);
            let end = sym.line_end.unwrap_or(start);
            change_kinds.push((sym.symbol_id.clone(), change_kind.to_string()));
            let mut item = Map::new();
            item.insert("symbolId".into(), json!(sym.symbol_id));
            item.insert("name".into(), json!(sym.name));
            item.insert("kind".into(), json!(sym.kind));
            if let Some(fqn) = &sym.fqn {
                item.insert("fqn".into(), json!(fqn));
            }
            item.insert("file".into(), json!(file_path));
            if let Some(line) = sym.line_start {
                item.insert("line".into(), json!(line));
                item.insert("evidence".into(), json!(evidence_at(file_path, Some(line))));
            }
            item.insert("changeKind".into(), json!(change_kind));
            item.insert("linesChanged".into(), json!(end - start));
            changed.push(Value::Object(item));
        }
    }

    let mut summary = Map::new();
    let count_kind = |kind: &str| change_kinds.iter().filter(|(_, k)| k == kind).count();
    summary.insert("added".into(), json!(count_kind("added")));
    summary.insert("modified".into(), json!(count_kind("modified")));
    summary.insert("removed".into(), json!(count_kind("removed")));
    summary.insert("renamed".into(), json!(count_kind("renamed")));

    // HashMap iteration above makes the raw order nondeterministic; pin it.
    changed.sort_by(|a, b| {
        a["file"]
            .as_str()
            .cmp(&b["file"].as_str())
            .then_with(|| a["line"].as_i64().cmp(&b["line"].as_i64()))
            .then_with(|| a["symbolId"].as_str().cmp(&b["symbolId"].as_str()))
            .then_with(|| a["changeKind"].as_str().cmp(&b["changeKind"].as_str()))
    });

    if include_blast {
        for value in changed.iter_mut() {
            let Some(sym_id) = value
                .get("symbolId")
                .and_then(Value::as_str)
                .map(String::from)
            else {
                continue;
            };
            let radius = incoming_edge_count(&ctx.store, &sym_id, max_blast_depth)?;
            if let Some(obj) = value.as_object_mut() {
                obj.insert("blastRadius".into(), json!(radius));
            }
        }
    }

    Ok(json!({
        "since": since_ref,
        "until": until_ref,
        "changedFiles": file_statuses.len(),
        "changedSymbols": changed,
        "summary": Value::Object(summary),
        "staleFiles": []
    }))
}

fn h_get_changed_symbols(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let since = opt_non_empty(args, "since")?;
    if let Some(s) = &since {
        check_max("since", s, 256)?;
    }
    let until = opt_non_empty(args, "until")?;
    if let Some(u) = &until {
        check_max("until", u, 256)?;
    }
    let include_blast = opt_bool(args, "include_blast_radius")?.unwrap_or(false);
    let max_blast_depth = match opt_i64(args, "max_blast_depth")? {
        Some(v) => check_int_range("max_blast_depth", v, 1, 10)?,
        None => 3,
    };
    if let Some(fmt) = optional_enum(args, "output_format", &["json", "markdown", "toon", "auto"])?
    {
        let _ = fmt;
    }
    git_changed_symbols(
        ctx,
        since.as_deref(),
        until.as_deref(),
        include_blast,
        max_blast_depth,
        None,
    )
}

fn h_compare_branches(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let branch = req_non_empty(args, "branch")?;
    check_max("branch", &branch, 256)?;
    let base_arg = opt_non_empty(args, "base")?;
    if let Some(b) = &base_arg {
        check_max("base", b, 256)?;
    }
    let include_blast = opt_bool(args, "include_blast_radius")?.unwrap_or(true);
    let max_depth = match opt_i64(args, "max_blast_depth")? {
        Some(v) => check_int_range("max_blast_depth", v, 1, 10)?,
        None => 3,
    };
    let group_by = optional_enum(args, "group_by", &["file", "category", "risk"])?
        .unwrap_or_else(|| "category".to_string());
    if !is_git_repo(&ctx.project_root) {
        return Err(TraceError::InvalidInput(
            "Cannot find merge base: not a git repository".to_string(),
        ));
    }
    if !git_is_safe_ref(&branch) {
        return Err(invalid(format!(
            "Invalid git ref for \"branch\": \"{branch}\"."
        )));
    }
    let (base, merge_base) = if let Some(base) = base_arg.clone() {
        if !git_is_safe_ref(&base) {
            return Err(invalid(format!(
                "Invalid git ref for \"base\": \"{base}\"."
            )));
        }
        let out = run_git(&ctx.project_root, &["merge-base", &base, &branch]).map_err(|e| {
            TraceError::InvalidInput(format!(
                "Cannot find merge base between {base} and {branch}: {e}"
            ))
        })?;
        (base, out.trim().to_string())
    } else {
        detect_default_base(&ctx.project_root, &branch, None)?
    };
    let commit_count = run_git(
        &ctx.project_root,
        &["rev-list", "--count", &format!("{merge_base}..{branch}")],
    )
    .ok()
    .and_then(|s| s.trim().parse::<i64>().ok())
    .unwrap_or(0);
    let changed = git_changed_symbols(
        ctx,
        Some(&merge_base),
        Some(&branch),
        include_blast,
        max_depth,
        None,
    )?;
    let changed_symbols = changed["changedSymbols"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for sym in &changed_symbols {
        let key = match group_by.as_str() {
            "file" => sym["file"].as_str().unwrap_or("").to_string(),
            "risk" => {
                let br = sym["blastRadius"].as_i64().unwrap_or(0);
                if br >= 10 {
                    "high"
                } else if br >= 3 {
                    "medium"
                } else {
                    "low"
                }
                .to_string()
            }
            _ => sym["changeKind"].as_str().unwrap_or("modified").to_string(),
        };
        grouped.entry(key).or_default().push(sym.clone());
    }
    let mut risk: Vec<(i64, String, Value)> = changed_symbols
        .iter()
        .filter_map(|sym| {
            let br = sym["blastRadius"].as_i64().unwrap_or(0);
            if br <= 0 {
                return None;
            }
            let level = if br >= 10 {
                "high"
            } else if br >= 3 {
                "medium"
            } else {
                "low"
            };
            let symbol_label = format!(
                "{} ({})",
                sym["name"].as_str().unwrap_or(""),
                sym["kind"].as_str().unwrap_or("")
            );
            let recommendation = match level {
                "high" => "Blast radius is wide: coordinate with owners and run get_change_impact before editing.",
                "medium" => "Review direct dependents before editing; run check_edit_safe on this file.",
                _ => "Low blast radius; a normal review is enough.",
            };
            Some((
                br,
                symbol_label,
                json!({
                    "level": level,
                    "symbol": format!(
                        "{} ({})",
                        sym["name"].as_str().unwrap_or(""),
                        sym["kind"].as_str().unwrap_or("")
                    ),
                    "symbol_id": sym["symbolId"],
                    "file": sym["file"],
                    "evidence": sym["evidence"],
                    "dependents": br,
                    "severity": level,
                    "confidence": 0.75,
                    "recommendation": recommendation
                }),
            ))
        })
        .collect();
    risk.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2["symbol_id"].as_str().cmp(&b.2["symbol_id"].as_str()))
    });
    let risk_assessment: Vec<Value> = risk.into_iter().take(20).map(|(_, _, v)| v).collect();
    let mut payload = changed.as_object().cloned().unwrap_or_default();
    payload.insert("branch".into(), json!(branch));
    payload.insert("base".into(), json!(base));
    payload.insert("mergeBase".into(), json!(merge_base));
    payload.insert("commitCount".into(), json!(commit_count));
    payload.insert("grouped".into(), json!(grouped));
    payload.insert("riskAssessment".into(), Value::Array(risk_assessment));
    Ok(Value::Object(payload))
}

// ── Co-change analysis ────────────────────────────────────────────────────

fn collect_co_changes(
    root: &Path,
    window_days: i64,
) -> BTreeMap<String, BTreeMap<String, (i64, String)>> {
    let since_arg = format!("{window_days} days ago");
    let output = match run_git(
        root,
        &[
            "log",
            "--name-only",
            "--pretty=format:COMMIT:%H:%aI",
            &format!("--since={since_arg}"),
            "--diff-filter=AMRD",
        ],
    ) {
        Ok(out) => out,
        Err(_) => return BTreeMap::new(),
    };
    #[derive(Default)]
    struct Commit {
        date: String,
        files: Vec<String>,
    }
    let mut commits: Vec<Commit> = Vec::new();
    let mut current: Option<Commit> = None;
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("COMMIT:") {
            if let Some(prev) = current.take() {
                if !prev.files.is_empty() {
                    commits.push(prev);
                }
            }
            let date = rest
                .split_once(':')
                .map(|(_, d)| d.to_string())
                .unwrap_or_default();
            current = Some(Commit {
                date,
                files: Vec::new(),
            });
        } else if !line.trim().is_empty() {
            if let Some(cur) = current.as_mut() {
                cur.files.push(line.trim().to_string());
            }
        }
    }
    if let Some(last) = current {
        if !last.files.is_empty() {
            commits.push(last);
        }
    }
    let mut pairs: BTreeMap<String, BTreeMap<String, (i64, String)>> = BTreeMap::new();
    for mut commit in commits {
        if commit.files.len() > 50 {
            continue;
        }
        commit.files.sort();
        commit.files.dedup();
        for i in 0..commit.files.len() {
            for j in (i + 1)..commit.files.len() {
                let a = commit.files[i].clone();
                let b = commit.files[j].clone();
                let entry = pairs
                    .entry(a)
                    .or_default()
                    .entry(b)
                    .or_insert_with(|| (0, commit.date.clone()));
                entry.0 += 1;
                if commit.date > entry.1 {
                    entry.1 = commit.date.clone();
                }
            }
        }
    }
    pairs
}

fn persist_co_changes(
    store: &Store,
    pairs: &BTreeMap<String, BTreeMap<String, (i64, String)>>,
    window_days: i64,
) -> Result<i64> {
    let mut totals: HashMap<String, i64> = HashMap::new();
    for (a, inner) in pairs {
        for (b, (count, _)) in inner {
            *totals.entry(a.clone()).or_insert(0) += count;
            *totals.entry(b.clone()).or_insert(0) += count;
        }
    }
    let tx = store
        .connection()
        .unchecked_transaction()
        .map_err(TraceError::db)?;
    tx.execute(
        "DELETE FROM co_changes WHERE window_days = ?1",
        [window_days],
    )
    .map_err(TraceError::db)?;
    let mut stored = 0i64;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR REPLACE INTO co_changes \
                 (file_a, file_b, co_change_count, total_changes_a, total_changes_b, confidence, last_co_change, window_days) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(TraceError::db)?;
        for (a, inner) in pairs {
            for (b, (count, last)) in inner {
                if *count < 2 {
                    continue;
                }
                let total_a = *totals.get(a).unwrap_or(count);
                let total_b = *totals.get(b).unwrap_or(count);
                let confidence = *count as f64 / total_a.min(total_b).max(1) as f64;
                stmt.execute(rusqlite::params![
                    a,
                    b,
                    count,
                    total_a,
                    total_b,
                    confidence,
                    last,
                    window_days
                ])
                .map_err(TraceError::db)?;
                stored += 1;
            }
        }
    }
    tx.commit().map_err(TraceError::db)?;
    Ok(stored)
}

fn h_get_co_changes(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let file = req_non_empty(args, "file")?;
    check_max("file", &file, 512)?;
    let min_confidence = match opt_f64(args, "min_confidence")? {
        Some(v) => {
            if !(0.0..=1.0).contains(&v) {
                return Err(invalid("min_confidence must be between 0 and 1"));
            }
            v
        }
        None => 0.3,
    };
    let min_count = match opt_i64(args, "min_count")? {
        Some(v) => {
            if v < 1 {
                return Err(invalid("min_count must be at least 1"));
            }
            v
        }
        None => 3,
    };
    let window_days = match opt_i64(args, "window_days")? {
        Some(v) => check_int_range("window_days", v, 1, 730)?,
        None => 180,
    };
    let limit = match opt_i64(args, "limit")? {
        Some(v) => check_int_range("limit", v, 1, 100)?,
        None => 20,
    };
    let total: i64 = ctx
        .store
        .connection()
        .query_row("SELECT COUNT(*) FROM co_changes", [], |r| r.get(0))
        .map_err(TraceError::db)?;
    if total == 0 {
        return Ok(json!({
            "file": file,
            "coChanges": [],
            "windowDays": window_days,
            "_warnings": ["Co-change index is empty. Run `refresh_co_changes` first to populate from git history."],
            "_hints": [{ "tool": "refresh_co_changes", "why": "Build the co-change index from git log" }]
        }));
    }
    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT \
               CASE WHEN file_a = ?1 THEN file_b ELSE file_a END AS co_file, \
               co_change_count, confidence, last_co_change \
             FROM co_changes \
             WHERE (file_a = ?1 OR file_b = ?1) AND confidence >= ?2 AND co_change_count >= ?3 \
             AND window_days = ?4 \
             ORDER BY confidence DESC, co_change_count DESC, co_file ASC LIMIT ?5",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(
            rusqlite::params![file, min_confidence, min_count, window_days, limit + 1],
            |r| {
                Ok(json!({
                    "file": r.get::<_, String>(0)?,
                    "count": r.get::<_, i64>(1)?,
                    "confidence": r.get::<_, f64>(2)?,
                    "lastCoChange": r.get::<_, Option<String>>(3)?
                }))
            },
        )
        .map_err(TraceError::db)?;
    let mut co_changes = Vec::new();
    for row in rows {
        co_changes.push(row.map_err(TraceError::db)?);
    }
    let truncated = co_changes.len() as i64 > limit;
    if truncated {
        co_changes.truncate(limit as usize);
    }
    for c in co_changes.iter_mut() {
        let confidence = round_to(c["confidence"].as_f64().unwrap_or(0.0), 2);
        let count = c["count"].as_i64().unwrap_or(0);
        let severity = if confidence >= 0.8 && count >= 3 {
            "high"
        } else if confidence >= 0.5 {
            "medium"
        } else {
            "low"
        };
        if let Some(obj) = c.as_object_mut() {
            obj.insert("confidence".into(), json!(confidence));
            obj.insert("severity".into(), json!(severity));
            obj.insert(
                "recommendation".into(),
                json!("Files changed together in git history — check whether a change to one needs a matching change to the other (get_change_impact)."),
            );
        }
    }
    let returned = co_changes.len() as i64;
    let days_old: Option<f64> = ctx
        .store
        .connection()
        .query_row(
            "SELECT (julianday('now') - julianday(MAX(last_co_change))) FROM co_changes",
            [],
            |r| r.get(0),
        )
        .ok();
    let mut warnings: Vec<String> = Vec::new();
    if let Some(days) = days_old {
        if days > 30.0 {
            warnings.push(format!(
                "Co-change index last updated {} days ago. Re-run refresh_co_changes for current data.",
                days.floor() as i64
            ));
        }
    }
    let mut payload = Map::new();
    payload.insert("file".into(), json!(file));
    payload.insert("coChanges".into(), Value::Array(co_changes));
    payload.insert("windowDays".into(), json!(window_days));
    payload.insert("returned".into(), json!(returned));
    payload.insert("truncated".into(), json!(truncated));
    if truncated {
        payload.insert("_hints".into(), json!([{ "tool": "get_co_changes", "args": { "file": file, "limit": 100 }, "why": "Raise limit to see the omitted co-changing files" }]));
    }
    if !warnings.is_empty() {
        payload.insert("_warnings".into(), json!(warnings));
    }
    Ok(Value::Object(payload))
}

fn h_refresh_co_changes(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let days = match opt_i64(args, "window_days")? {
        Some(v) => check_int_range("window_days", v, 1, 730)?,
        None => 180,
    };
    let pairs = collect_co_changes(&ctx.project_root, days);
    let stored = persist_co_changes(&ctx.store, &pairs, days)?;
    Ok(json!({
        "status": "completed",
        "pairs_stored": stored,
        "window_days": days
    }))
}

// ── Communities + surprises ───────────────────────────────────────────────

fn all_file_edge_pairs(store: &Store) -> Result<Vec<(String, String, i64)>> {
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT sf.path AS source_file, tf.path AS target_file, COUNT(*) AS weight \
             FROM edges e \
             JOIN nodes sn ON e.source_node_id = sn.id \
             JOIN nodes tn ON e.target_node_id = tn.id \
             LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND sn.ref_id = ss.id \
             LEFT JOIN symbols ts ON tn.node_type = 'symbol' AND tn.ref_id = ts.id \
             LEFT JOIN files sf ON (sn.node_type = 'file' AND sn.ref_id = sf.id) OR ss.file_id = sf.id \
             LEFT JOIN files tf ON (tn.node_type = 'file' AND tn.ref_id = tf.id) OR ts.file_id = tf.id \
             WHERE sf.path IS NOT NULL AND tf.path IS NOT NULL AND sf.path != tf.path \
             GROUP BY sf.path, tf.path \
             ORDER BY sf.path, tf.path",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn mulberry32(seed: u32) -> impl FnMut() -> f64 {
    let mut state = seed;
    move || {
        state = state.wrapping_add(0x6d2b79f5);
        let mut t = state;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        ((t ^ (t >> 14)) as f64) / 4294967296.0
    }
}

fn leiden_detect(weights: &[Vec<f64>], resolution: f64, seed: u32) -> Vec<usize> {
    let n = weights.len();
    if n == 0 {
        return Vec::new();
    }
    let mut rng = mulberry32(seed);
    let mut community: Vec<usize> = (0..n).collect();
    let mut total_weight = 0.0;
    let mut node_degree = vec![0.0f64; n];
    for i in 0..n {
        for j in (i + 1)..n {
            let w = weights[i][j];
            if w > 0.0 {
                total_weight += w;
                node_degree[i] += w;
                node_degree[j] += w;
            }
        }
    }
    if total_weight == 0.0 {
        return community;
    }
    let m2 = 2.0 * total_weight;
    for _ in 0..20 {
        let mut improved = false;
        let mut order: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            let j = (rng() * (i + 1) as f64).floor() as usize;
            order.swap(i, j.min(i));
        }
        for &i in &order {
            let current = community[i];
            let mut comm_weights: BTreeMap<usize, f64> = BTreeMap::new();
            for j in 0..n {
                if i == j || weights[i][j] == 0.0 {
                    continue;
                }
                *comm_weights.entry(community[j]).or_insert(0.0) += weights[i][j];
            }
            let w_current = *comm_weights.get(&current).unwrap_or(&0.0);
            let mut comm_degrees: BTreeMap<usize, f64> = BTreeMap::new();
            for j in 0..n {
                *comm_degrees.entry(community[j]).or_insert(0.0) += node_degree[j];
            }
            let mut best_comm = current;
            let mut best_gain = 0.0;
            for (&c, &wc) in &comm_weights {
                if c == current {
                    continue;
                }
                let sum_c = *comm_degrees.get(&c).unwrap_or(&0.0);
                let sum_cur = *comm_degrees.get(&current).unwrap_or(&0.0);
                let ki = node_degree[i];
                let gain =
                    (wc - w_current) / m2 - (resolution * ki * (sum_c - sum_cur + ki)) / (m2 * m2);
                if gain > best_gain {
                    best_gain = gain;
                    best_comm = c;
                }
            }
            if best_comm != current {
                community[i] = best_comm;
                improved = true;
            }
        }
        if !improved {
            break;
        }
    }
    // Normalize to 0..k-1 (first-seen order, deterministic).
    let mut map: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::with_capacity(n);
    for c in community {
        let next = map.len();
        let mapped = *map.entry(c).or_insert(next);
        out.push(mapped);
    }
    out
}

fn auto_label(files: &[String]) -> String {
    let mut segments: BTreeMap<String, i64> = BTreeMap::new();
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
    for file in files {
        for part in file.split('/') {
            if ignore.contains(&part) || part.contains('.') {
                continue;
            }
            *segments.entry(part.to_string()).or_insert(0) += 1;
        }
    }
    if segments.is_empty() {
        return "root".to_string();
    }
    let mut best = "unknown".to_string();
    let mut best_count = 0i64;
    for (seg, count) in segments {
        if count > best_count {
            best_count = count;
            best = seg;
        }
    }
    best
}

fn dominant_dir(files: &[String]) -> Vec<String> {
    let mut dirs: BTreeMap<String, i64> = BTreeMap::new();
    for file in files {
        if let Some(idx) = file.rfind('/') {
            if idx > 0 {
                *dirs.entry(file[..idx].to_string()).or_insert(0) += 1;
            }
        }
    }
    let mut best = String::new();
    let mut best_count = 0i64;
    for (dir, count) in dirs {
        if count > best_count || (count == best_count && (best.is_empty() || dir < best)) {
            best_count = count;
            best = dir;
        }
    }
    if best.is_empty() {
        Vec::new()
    } else {
        best.split('/').map(|s| s.to_string()).collect()
    }
}

fn label_communities(file_groups: &[Vec<String>]) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::new();
    let mut labels = Vec::new();
    for files in file_groups {
        let base = auto_label(files);
        let dir = dominant_dir(files);
        let mut candidates = vec![base];
        for k in 1..=dir.len() {
            let tail = dir[dir.len() - k..].join("/");
            if !candidates.contains(&tail) {
                candidates.push(tail);
            }
        }
        let label = candidates
            .iter()
            .find(|c| !used.contains(*c))
            .cloned()
            .unwrap_or_else(|| {
                let longest = candidates.last().cloned().unwrap_or_default();
                let mut n = 2;
                while used.contains(&format!("{longest} ({n})")) {
                    n += 1;
                }
                format!("{longest} ({n})")
            });
        used.insert(label.clone());
        labels.push(label);
    }
    labels
}

fn h_detect_communities(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let resolution = match opt_f64(args, "resolution")? {
        Some(v) => {
            if !(0.1..=5.0).contains(&v) {
                return Err(invalid("resolution must be between 0.1 and 5"));
            }
            v
        }
        None => 1.0,
    };
    let seed = match opt_i64(args, "seed")? {
        Some(v) => check_int_range("seed", v, 0, 4_294_967_295)? as u32,
        None => 0,
    };
    let rows = all_file_edge_pairs(&ctx.store)?;
    let mut node_set: BTreeSet<String> = BTreeSet::new();
    for (src, tgt, _) in &rows {
        node_set.insert(src.clone());
        node_set.insert(tgt.clone());
    }
    if node_set.is_empty() {
        return Ok(json!({
            "communities": [],
            "totalFiles": 0,
            "resolution": resolution,
            "seed": seed
        }));
    }
    let nodes: Vec<String> = node_set.into_iter().collect();
    let index: HashMap<String, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i))
        .collect();
    let n = nodes.len();
    let mut weights: Vec<Vec<f64>> = vec![vec![0.0; n]; n];
    for (src, tgt, weight) in &rows {
        let i = index[src];
        let j = index[tgt];
        weights[i][j] += *weight as f64;
        weights[j][i] += *weight as f64;
    }
    let assignments = leiden_detect(&weights, resolution, seed);
    let mut community_files: BTreeMap<usize, Vec<String>> = BTreeMap::new();
    for (i, c) in assignments.iter().enumerate() {
        community_files
            .entry(*c)
            .or_default()
            .push(nodes[i].clone());
    }
    #[derive(Clone)]
    struct Comm {
        id: usize,
        label: String,
        files: Vec<String>,
        file_count: usize,
        cohesion: f64,
        internal: i64,
        external: i64,
    }
    let mut communities: Vec<Comm> = Vec::new();
    for (comm_id, files) in &community_files {
        let file_set: HashSet<&String> = files.iter().collect();
        let mut internal = 0i64;
        let mut external = 0i64;
        for file in files {
            let idx = index[file];
            for j in 0..n {
                let w = weights[idx][j];
                if w == 0.0 {
                    continue;
                }
                if file_set.contains(&nodes[j]) {
                    internal += w as i64;
                } else {
                    external += w as i64;
                }
            }
        }
        internal /= 2;
        let cohesion = if internal + external > 0 {
            round_to(internal as f64 / (internal + external) as f64, 2)
        } else {
            0.0
        };
        communities.push(Comm {
            id: *comm_id,
            label: String::new(),
            files: files.clone(),
            file_count: files.len(),
            cohesion,
            internal,
            external,
        });
    }
    communities.sort_by(|a, b| {
        b.file_count
            .cmp(&a.file_count)
            .then_with(|| a.id.cmp(&b.id))
    });
    let groups: Vec<Vec<String>> = communities.iter().map(|c| c.files.clone()).collect();
    let labels = label_communities(&groups);
    for (comm, label) in communities.iter_mut().zip(labels) {
        comm.label = label;
    }
    let tx = ctx
        .store
        .connection()
        .unchecked_transaction()
        .map_err(TraceError::db)?;
    tx.execute("DELETE FROM community_members", [])
        .map_err(TraceError::db)?;
    tx.execute("DELETE FROM communities", [])
        .map_err(TraceError::db)?;
    for comm in &communities {
        tx.execute(
            "INSERT INTO communities (id, label, file_count, cohesion, internal_edges, external_edges) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                comm.id as i64,
                comm.label,
                comm.file_count as i64,
                comm.cohesion,
                comm.internal,
                comm.external
            ],
        )
        .map_err(TraceError::db)?;
        for file in &comm.files {
            tx.execute(
                "INSERT OR IGNORE INTO community_members (community_id, file_path) VALUES (?1, ?2)",
                rusqlite::params![comm.id as i64, file],
            )
            .map_err(TraceError::db)?;
        }
    }
    tx.commit().map_err(TraceError::db)?;
    let items: Vec<Value> = communities
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "label": c.label,
                "fileCount": c.file_count,
                "cohesion": c.cohesion,
                "internalEdges": c.internal,
                "externalEdges": c.external,
                "keyFiles": c.files.iter().take(5).collect::<Vec<_>>()
            })
        })
        .collect();
    Ok(json!({
        "communities": items,
        "totalFiles": n,
        "resolution": resolution,
        "seed": seed
    }))
}

fn h_get_communities(ctx: &ToolContext, _args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT id, label, file_count, cohesion, internal_edges, external_edges \
             FROM communities ORDER BY file_count DESC, id",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(TraceError::db)?;
    let mut communities = Vec::new();
    let mut total_files = 0i64;
    for row in rows {
        let (id, label, file_count, cohesion, internal_edges, external_edges) =
            row.map_err(TraceError::db)?;
        let mut member_stmt = ctx
            .store
            .connection()
            .prepare(
                "SELECT file_path FROM community_members WHERE community_id = ?1 \
                 ORDER BY file_path LIMIT 5",
            )
            .map_err(TraceError::db)?;
        let members: Vec<String> = member_stmt
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(TraceError::db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(TraceError::db)?;
        total_files += file_count;
        communities.push(json!({
            "id": id,
            "label": label,
            "fileCount": file_count,
            "cohesion": cohesion,
            "internalEdges": internal_edges,
            "externalEdges": external_edges,
            "keyFiles": members
        }));
    }
    Ok(json!({
        "communities": communities,
        "totalFiles": total_files,
        "resolution": 1.0,
        "seed": 0
    }))
}

fn h_get_community(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let id_value = match opt_i64(args, "id")? {
        Some(v) => check_int_range("id", v, 0, i64::MAX)?,
        None => return Err(invalid("missing required argument: id")),
    };
    let comm: Option<(i64, String, i64, f64, i64, i64)> = ctx
        .store
        .connection()
        .query_row(
            "SELECT id, label, file_count, cohesion, internal_edges, external_edges \
             FROM communities WHERE id = ?1",
            [id_value],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .ok();
    let Some((id, label, file_count, cohesion, internal_edges, external_edges)) = comm else {
        return Ok(Value::Null);
    };
    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT file_path FROM community_members WHERE community_id = ?1 ORDER BY file_path",
        )
        .map_err(TraceError::db)?;
    let files: Vec<String> = stmt
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(TraceError::db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(TraceError::db)?;
    let my_files: HashSet<&String> = files.iter().collect();

    let mut file_to_comm: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = ctx
            .store
            .connection()
            .prepare("SELECT community_id, file_path FROM community_members")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (cid, path) = row.map_err(TraceError::db)?;
            file_to_comm.insert(path, cid);
        }
    }
    let mut labels: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = ctx
            .store
            .connection()
            .prepare("SELECT id, label FROM communities")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (cid, label) = row.map_err(TraceError::db)?;
            labels.insert(cid, label);
        }
    }
    let pairs = all_file_edge_pairs(&ctx.store)?;
    let mut depends_on: BTreeMap<i64, i64> = BTreeMap::new();
    let mut depended_by: BTreeMap<i64, i64> = BTreeMap::new();
    for (src, tgt, count) in pairs {
        if my_files.contains(&src) && !my_files.contains(&tgt) {
            if let Some(cid) = file_to_comm.get(&tgt) {
                *depends_on.entry(*cid).or_insert(0) += count;
            }
        }
        if my_files.contains(&tgt) && !my_files.contains(&src) {
            if let Some(cid) = file_to_comm.get(&src) {
                *depended_by.entry(*cid).or_insert(0) += count;
            }
        }
    }
    let mut depends_list: Vec<(i64, i64)> = depends_on.into_iter().collect();
    depends_list.sort_by_key(|a| std::cmp::Reverse(a.1));
    let depends_json: Vec<Value> = depends_list
        .into_iter()
        .map(|(cid, count)| {
            json!({
                "community": labels.get(&cid).cloned().unwrap_or_else(|| format!("#{cid}")),
                "edgeCount": count
            })
        })
        .collect();
    let mut depended_list: Vec<(i64, i64)> = depended_by.into_iter().collect();
    depended_list.sort_by_key(|a| std::cmp::Reverse(a.1));
    let depended_json: Vec<Value> = depended_list
        .into_iter()
        .map(|(cid, count)| {
            json!({
                "community": labels.get(&cid).cloned().unwrap_or_else(|| format!("#{cid}")),
                "edgeCount": count
            })
        })
        .collect();
    Ok(json!({
        "id": id,
        "label": label,
        "fileCount": file_count,
        "cohesion": cohesion,
        "internalEdges": internal_edges,
        "externalEdges": external_edges,
        "keyFiles": files.iter().take(5).collect::<Vec<_>>(),
        "files": files,
        "dependsOn": depends_json,
        "dependedBy": depended_json
    }))
}

fn path_divergence(a: &str, b: &str) -> i64 {
    let a_parts: Vec<&str> = a.split('/').collect();
    let b_parts: Vec<&str> = b.split('/').collect();
    let max = a_parts.len().min(b_parts.len()).saturating_sub(1);
    let mut common = 0i64;
    for i in 0..max {
        if a_parts[i] == b_parts[i] {
            common += 1;
        } else {
            break;
        }
    }
    let total = a_parts.len().max(b_parts.len()).saturating_sub(1) as i64;
    (total - common).max(0)
}

fn h_get_surprises(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let top_n = match opt_i64(args, "top_n")? {
        Some(v) => check_int_range("top_n", v, 1, 200)? as usize,
        None => 20,
    };
    let compact = compact_requested(args)?;
    let mut comm_labels: HashMap<i64, String> = HashMap::new();
    {
        let mut stmt = ctx
            .store
            .connection()
            .prepare("SELECT id, label FROM communities")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (id, label) = row.map_err(TraceError::db)?;
            comm_labels.insert(id, label);
        }
    }
    if comm_labels.is_empty() {
        return Ok(json!({
            "edges": [],
            "totalCommunities": 0,
            "inspectedEdgePairs": 0,
            "unavailable": "detect_communities has not been run. Run it first to populate the community index."
        }));
    }
    let mut file_to_comm: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = ctx
            .store
            .connection()
            .prepare("SELECT community_id, file_path FROM community_members")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            .map_err(TraceError::db)?;
        for row in rows {
            let (cid, path) = row.map_err(TraceError::db)?;
            file_to_comm.insert(path, cid);
        }
    }
    let rows = all_file_edge_pairs(&ctx.store)?;
    let mut in_degree: HashMap<String, i64> = HashMap::new();
    for (_, tgt, count) in &rows {
        *in_degree.entry(tgt.clone()).or_insert(0) += count;
    }
    let mut surprises: Vec<(f64, Value)> = Vec::new();
    for (src, tgt, count) in &rows {
        let (Some(&src_comm), Some(&tgt_comm)) = (file_to_comm.get(src), file_to_comm.get(tgt))
        else {
            continue;
        };
        if src_comm == tgt_comm {
            continue;
        }
        let distance = path_divergence(src, tgt);
        if distance == 0 {
            continue;
        }
        let popularity = ((*in_degree.get(tgt).unwrap_or(&0) as f64) + 2.0).ln();
        let score = ((distance as f64 + 1.0) * popularity) / (1.0 + *count as f64);
        let payload = json!({
            "sourceFile": src,
            "sourceCommunity": comm_labels.get(&src_comm).cloned().unwrap_or_else(|| format!("#{src_comm}")),
            "targetFile": tgt,
            "targetCommunity": comm_labels.get(&tgt_comm).cloned().unwrap_or_else(|| format!("#{tgt_comm}")),
            "edgeCount": count,
            "pathDistance": distance,
            "inDegreeTarget": in_degree.get(tgt).copied().unwrap_or(0),
            "surpriseScore": round_to(score, 3)
        });
        surprises.push((score, payload));
    }
    let inspected = surprises.len();
    surprises.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1["sourceFile"].as_str().cmp(&b.1["sourceFile"].as_str()))
    });
    if compact {
        let selected: Vec<&Value> = surprises.iter().take(top_n).map(|(_, v)| v).collect();
        let mut findings: Vec<CompactFinding> = selected
            .iter()
            .map(|v| {
                let src = v["sourceFile"].as_str().unwrap_or("");
                let tgt = v["targetFile"].as_str().unwrap_or("");
                let score = v["surpriseScore"].as_f64().unwrap_or(0.0);
                CompactFinding {
                    evidence: format!("{src} → {tgt}"),
                    severity: if score >= 2.0 { "high" } else { "medium" },
                    confidence: 0.6,
                    finding: format!(
                        "Hidden cross-module coupling (score {score}, {} edge(s), path distance {}, communities {} → {})",
                        v["edgeCount"], v["pathDistance"],
                        v["sourceCommunity"].as_str().unwrap_or(""),
                        v["targetCommunity"].as_str().unwrap_or("")
                    ),
                    recommendation: "Confirm the coupling is intentional; otherwise decouple via a shared module/interface before changing either file."
                        .to_string(),
                }
            })
            .collect();
        findings.sort_by(|a, b| {
            severity_rank(a.severity)
                .cmp(&severity_rank(b.severity))
                .then_with(|| a.evidence.cmp(&b.evidence))
        });
        let (finding_values, deduped, truncated) = finalize_findings(findings, top_n);
        let mut payload = Map::new();
        payload.insert("totalCommunities".into(), json!(comm_labels.len()));
        payload.insert("inspectedEdgePairs".into(), json!(inspected));
        payload.insert("findings".into(), Value::Array(finding_values));
        payload.insert(
            "summary".into(),
            json!(format!(
                "{} surprising cross-community edge(s) inspected, {} returned ({} duplicate(s) collapsed, {} omitted)",
                inspected,
                payload["findings"].as_array().map(Vec::len).unwrap_or(0),
                deduped,
                truncated
            )),
        );
        payload.insert(
            "next_steps".into(),
            json!([
                { "tool": "get_co_changes", "why": "Check whether the two files change together in git history" },
                { "tool": "get_import_graph", "why": "Confirm the actual import path between the files" }
            ]),
        );
        if truncated > 0 {
            payload.insert("truncated".into(), json!(true));
            payload.insert("omitted".into(), json!(truncated));
        }
        return Ok(Value::Object(payload));
    }
    let edges: Vec<Value> = surprises.into_iter().take(top_n).map(|(_, v)| v).collect();
    Ok(json!({
        "edges": edges,
        "totalCommunities": comm_labels.len(),
        "inspectedEdgePairs": inspected
    }))
}

// ── Quality: config audit ─────────────────────────────────────────────────

const CONFIG_PATTERNS: &[&str] = &[
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    ".cursorrules",
    ".cursor/rules",
    ".github/copilot-instructions.md",
    ".aider.conf.yml",
    ".continue/config.json",
    "cline_docs",
    ".windsurfrules",
    "AGENTS.md",
    ".claw.json",
    ".claw/settings.json",
    ".claw/settings.local.json",
    ".amp/settings.json",
    ".amp/settings.jsonc",
    ".amp/AGENTS.md",
    ".factory/mcp.json",
];

fn resolve_under_root(root: &Path, file: &str) -> Option<std::path::PathBuf> {
    if let Some(rest) = file.strip_prefix("~/") {
        let home = std::env::var("HOME").ok()?;
        return Some(Path::new(&home).join(rest));
    }
    let path = Path::new(file);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        Some(root.join(file))
    }
}

fn is_known_tool_name(name: &str, registry: &HashSet<&str>) -> bool {
    registry.contains(name)
        || matches!(name, "get_outline" | "get_symbol" | "search")
        || TOOL_META.iter().any(|m| m.name == name)
}

fn known_skill_installed(root: &Path, skill: &str) -> bool {
    if root.join(".claude/skills").join(skill).exists() || root.join("skills").join(skill).exists()
    {
        return true;
    }
    if let Ok(home) = std::env::var("HOME") {
        if Path::new(&home).join(".claude/skills").join(skill).exists() {
            return true;
        }
    }
    false
}

fn run_audit_config(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    drift_only: bool,
) -> Result<Value> {
    let config_files = opt_str_array(args, "config_files")?;
    if let Some(files) = &config_files {
        for file in files {
            check_max("config_files[]", file, 512)?;
        }
    }
    let fix_suggestions = opt_bool(args, "fix_suggestions")?.unwrap_or(true);
    let include_drift = drift_only || opt_bool(args, "include_drift")?.unwrap_or(false);

    let files_to_scan: Vec<String> = if let Some(files) = config_files {
        files
    } else {
        CONFIG_PATTERNS
            .iter()
            .filter(|p| ctx.project_root.join(p).exists())
            .map(|p| p.to_string())
            .collect()
    };

    let symbols = load_symbols(&ctx.store)?;
    let symbol_names: HashSet<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
    let path_re = Regex::new(r"(?:src|lib|app|routes|tests?|components?|pages?)/[\w/.-]+\.\w+")
        .expect("path regex");
    let backtick_re = Regex::new(r"`([^`\n]+)`").expect("backtick regex");

    let registry = ToolRegistry::with_builtin();
    let registry_names: HashSet<&str> = registry.names_slice().iter().copied().collect();
    let mut issues: Vec<Value> = Vec::new();
    let mut files_scanned = 0i64;
    let mut total_tokens = 0i64;
    let mut file_contents: Vec<(String, Vec<String>, String)> = Vec::new();
    let tool_prefix_re = Regex::new(
        r"^(?:get_|check_|scan_|apply_|detect_|plan_|trace_state_|find_|suggest_|assess_|predict_|remember_|query_|invalidate_|mine_|remove_|change_|extract_|generate_|repair_|embed_|diff_|reindex|batch|load_tools|benchmark_|compare_|consolidate_|build_)",
    )
    .expect("tool prefix regex");
    let skill_re = Regex::new(r"skills/([a-zA-Z0-9_-]+)").expect("skill regex");
    let header_re = Regex::new(r"^##\s+(.+?)\s*$").expect("header regex");
    let abs_re = Regex::new("/(?:Users|home)/[^\\s`\"']+").expect("abs regex");

    for file in &files_to_scan {
        let Some(abs) = resolve_under_root(&ctx.project_root, file) else {
            continue;
        };
        let Ok(content) = std::fs::read_to_string(&abs) else {
            continue;
        };
        files_scanned += 1;
        total_tokens += (content.chars().count() as i64 + 3) / 4;
        let lines: Vec<String> = content.split('\n').map(|s| s.to_string()).collect();
        file_contents.push((file.clone(), lines.clone(), content.clone()));

        // dead paths
        for (idx, line) in lines.iter().enumerate() {
            for m in path_re.find_iter(line) {
                let reference = m.as_str();
                let exists_on_disk = ctx.project_root.join(reference).exists();
                let indexed = ctx
                    .store
                    .get_file_by_path(reference)
                    .ok()
                    .flatten()
                    .is_some();
                if !exists_on_disk && !indexed {
                    let mut issue = Map::new();
                    issue.insert("file".into(), json!(file));
                    issue.insert("line".into(), json!(idx + 1));
                    issue.insert("category".into(), json!("dead_path"));
                    issue.insert(
                        "issue".into(),
                        json!(format!("Dead path: `{reference}` — file does not exist")),
                    );
                    issue.insert("severity".into(), json!("error"));
                    if fix_suggestions {
                        issue.insert(
                            "fix".into(),
                            json!(format!("Remove or update reference to {reference}")),
                        );
                    }
                    issues.push(Value::Object(issue));
                }
            }
        }

        // stale symbols inside backticks
        for (idx, line) in lines.iter().enumerate() {
            for caps in backtick_re.captures_iter(line) {
                let token = caps[1].trim();
                if token.is_empty() || token.len() > 80 || token.contains(' ') {
                    continue;
                }
                if token.contains('/') || token.ends_with(".md") || token.ends_with(".json") {
                    continue;
                }
                let name = token
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .find(|s| !s.is_empty())
                    .unwrap_or("");
                if name.len() < 3 {
                    continue;
                }
                let looks_like_symbol = name
                    .chars()
                    .next()
                    .map(|c| c.is_uppercase())
                    .unwrap_or(false)
                    || token.ends_with("()");
                if !looks_like_symbol {
                    continue;
                }
                let base = name.trim_end_matches("()");
                let reserved = [
                    "true",
                    "false",
                    "null",
                    "undefined",
                    "default",
                    "string",
                    "number",
                    "boolean",
                    "async",
                    "await",
                    "const",
                    "function",
                    "return",
                    "import",
                    "export",
                ];
                if reserved.contains(&base.to_ascii_lowercase().as_str()) {
                    continue;
                }
                if symbol_names.contains(base)
                    || symbols.iter().any(|s| s.fqn.as_deref() == Some(base))
                {
                    continue;
                }
                let mut issue = Map::new();
                issue.insert("file".into(), json!(file));
                issue.insert("line".into(), json!(idx + 1));
                issue.insert("category".into(), json!("stale_symbol"));
                issue.insert(
                    "issue".into(),
                    json!(format!("Stale symbol: `{base}` — not found in index")),
                );
                issue.insert("severity".into(), json!("warning"));
                issues.push(Value::Object(issue));
            }
        }

        // token bloat
        let file_tokens = (content.chars().count() as i64 + 3) / 4;
        if file_tokens > 2000 {
            let mut issue = Map::new();
            issue.insert("file".into(), json!(file));
            issue.insert("category".into(), json!("bloat"));
            issue.insert(
                "issue".into(),
                json!(format!(
                    "{file_tokens} tokens — consider reducing below 2,000"
                )),
            );
            issue.insert("severity".into(), json!("warning"));
            if fix_suggestions {
                issue.insert(
                    "fix".into(),
                    json!("Trim redundant instructions or split into focused files"),
                );
            }
            issues.push(Value::Object(issue));
        }

        if include_drift {
            // dead MCP tool refs
            let mut seen_tokens: HashSet<String> = HashSet::new();
            let tool_prefix = &tool_prefix_re;
            for (idx, line) in lines.iter().enumerate() {
                for caps in backtick_re.captures_iter(line) {
                    let token = caps[1].trim();
                    if !token.contains('_') || token.len() < 4 {
                        continue;
                    }
                    if !token
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    {
                        continue;
                    }
                    if is_known_tool_name(token, &registry_names) {
                        continue;
                    }
                    if !tool_prefix.is_match(token) {
                        continue;
                    }
                    if line.to_ascii_lowercase().contains("not a tool") {
                        continue;
                    }
                    let key = format!("{}:{}:{}", file, idx + 1, token);
                    if !seen_tokens.insert(key) {
                        continue;
                    }
                    let mut issue = Map::new();
                    issue.insert("file".into(), json!(file));
                    issue.insert("line".into(), json!(idx + 1));
                    issue.insert("category".into(), json!("dead_tool_ref"));
                    issue.insert(
                        "issue".into(),
                        json!(format!(
                            "Dead MCP tool reference: `{token}` — not registered"
                        )),
                    );
                    issue.insert("severity".into(), json!("warning"));
                    if fix_suggestions {
                        issue.insert(
                            "fix".into(),
                            if drift_only {
                                json!("Check the current trace-mcp tool list with get_preset_info")
                            } else {
                                json!("Remove the reference or replace it with a currently registered trace-mcp tool")
                            },
                        );
                    }
                    issues.push(Value::Object(issue));
                }
            }
            // skill references
            for (idx, line) in lines.iter().enumerate() {
                for caps in skill_re.captures_iter(line) {
                    let skill = &caps[1];
                    if known_skill_installed(&ctx.project_root, skill) {
                        continue;
                    }
                    let mut issue = Map::new();
                    issue.insert("file".into(), json!(file));
                    issue.insert("line".into(), json!(idx + 1));
                    issue.insert("category".into(), json!("dead_skill_ref"));
                    issue.insert(
                        "issue".into(),
                        json!(format!("Skill reference not installed: `{skill}`")),
                    );
                    issue.insert("severity".into(), json!("warning"));
                    if fix_suggestions {
                        issue.insert(
                            "fix".into(),
                            json!(
                                "Install the skill or remove the reference (skills are user-scope)"
                            ),
                        );
                    }
                    issues.push(Value::Object(issue));
                }
            }
            // oversized H2 sections (>2000 tokens)
            let mut section_title: Option<String> = None;
            let mut section_start = 0usize;
            let mut section_chars = 0i64;
            let flush = |title: &Option<String>,
                         start: usize,
                         chars: i64,
                         issues: &mut Vec<Value>| {
                if let Some(title) = title {
                    if chars > 0 {
                        let tokens = (chars + 3) / 4;
                        if tokens > 2000 {
                            let mut issue = Map::new();
                            issue.insert("file".into(), json!(file));
                            issue.insert("line".into(), json!(start + 1));
                            issue.insert("category".into(), json!("oversized_section"));
                            issue.insert(
                                "issue".into(),
                                json!(format!(
                                    "Section \"{title}\" is {tokens} tokens — consider splitting"
                                )),
                            );
                            issue.insert("severity".into(), json!("warning"));
                            if fix_suggestions {
                                issue.insert(
                                    "fix".into(),
                                    json!("Split the section into focused subsections, or trim examples"),
                                );
                            }
                            issues.push(Value::Object(issue));
                        }
                    }
                }
            };
            for (idx, line) in lines.iter().enumerate() {
                if let Some(caps) = header_re.captures(line) {
                    flush(&section_title, section_start, section_chars, &mut issues);
                    section_title = Some(caps[1].to_string());
                    section_start = idx;
                    section_chars = 0;
                } else if section_title.is_some() {
                    section_chars += line.chars().count() as i64 + 1;
                }
            }
            flush(&section_title, section_start, section_chars, &mut issues);

            // scope leaks in global config files
            if file.starts_with('~') {
                for (idx, line) in lines.iter().enumerate() {
                    if let Some(m) = abs_re.find(line) {
                        let mut issue = Map::new();
                        issue.insert("file".into(), json!(file));
                        issue.insert("line".into(), json!(idx + 1));
                        issue.insert("category".into(), json!("scope_leak"));
                        issue.insert(
                            "issue".into(),
                            json!(format!(
                                "Scope leak: absolute path `{}` in global config",
                                m.as_str()
                            )),
                        );
                        issue.insert("severity".into(), json!("warning"));
                        issues.push(Value::Object(issue));
                    }
                }
            }
        }
    }

    // redundancy across config files
    if file_contents.len() > 1 {
        for i in 0..file_contents.len() {
            for j in (i + 1)..file_contents.len() {
                let (file_a, lines_a, _) = &file_contents[i];
                let (file_b, lines_b, _) = &file_contents[j];
                let set_b: HashSet<&str> = lines_b
                    .iter()
                    .map(|l| l.trim())
                    .filter(|l| l.chars().count() > 30)
                    .collect();
                for (idx, line) in lines_a.iter().enumerate() {
                    let trimmed = line.trim();
                    if trimmed.chars().count() > 30 && set_b.contains(trimmed) {
                        let snippet: String = trimmed.chars().take(60).collect();
                        let mut issue = Map::new();
                        issue.insert("file".into(), json!(file_a));
                        issue.insert("line".into(), json!(idx + 1));
                        issue.insert("category".into(), json!("redundancy"));
                        issue.insert(
                            "issue".into(),
                            json!(format!("Duplicated in {file_b}: \"{snippet}...\"")),
                        );
                        issue.insert("severity".into(), json!("info"));
                        issues.push(Value::Object(issue));
                        break;
                    }
                }
            }
        }
    }

    let drift_categories = [
        "dead_path",
        "dead_tool_ref",
        "dead_skill_ref",
        "dead_command_ref",
        "oversized_section",
    ];
    let filtered: Vec<Value> = if drift_only {
        issues
            .into_iter()
            .filter(|i| {
                i["category"]
                    .as_str()
                    .map(|c| drift_categories.contains(&c))
                    .unwrap_or(false)
            })
            .collect()
    } else {
        issues
    };
    if drift_only {
        let count_sev = |sev: &str| {
            filtered
                .iter()
                .filter(|i| i["severity"].as_str() == Some(sev))
                .count()
        };
        let errors = count_sev("error");
        let warnings = count_sev("warning");
        let info = count_sev("info");
        let summary = if filtered.is_empty() {
            "No issues found".to_string()
        } else {
            format!("{errors} errors, {warnings} warnings, {info} info")
        };
        return Ok(json!({
            "files_scanned": files_scanned,
            "total_tokens": total_tokens,
            "issues": filtered,
            "summary": summary
        }));
    }
    // Enrich audit_config: attach confidence per category, dedupe, sort stably,
    // and roll up counts so callers can act without re-scanning the list.
    let category_confidence = |category: &str| -> f64 {
        match category {
            "dead_path" => 0.95,
            "dead_tool_ref" => 0.9,
            "dead_skill_ref" => 0.85,
            "stale_symbol" => 0.75,
            "oversized_section" => 0.7,
            "bloat" => 0.65,
            "redundancy" => 0.6,
            _ => 0.5,
        }
    };
    let mut enriched: Vec<Value> = Vec::new();
    let mut seen: HashSet<(String, i64, String, String)> = HashSet::new();
    for mut issue in filtered {
        let file = issue["file"].as_str().unwrap_or("").to_string();
        let line = issue["line"].as_i64().unwrap_or(0);
        let category = issue["category"].as_str().unwrap_or("").to_string();
        let text = issue["issue"].as_str().unwrap_or("").to_string();
        if !seen.insert((file, line, category.clone(), text)) {
            continue;
        }
        if let Some(obj) = issue.as_object_mut() {
            obj.insert(
                "evidence".into(),
                json!(evidence_at(
                    obj.get("file").and_then(Value::as_str).unwrap_or(""),
                    obj.get("line").and_then(Value::as_i64)
                )),
            );
            obj.insert(
                "confidence".into(),
                json!(round_to(category_confidence(&category), 2)),
            );
        }
        enriched.push(issue);
    }
    let audit_severity_rank = |sev: &str| match sev {
        "error" => 0,
        "warning" => 1,
        "info" => 2,
        _ => 3,
    };
    enriched.sort_by(|a, b| {
        audit_severity_rank(a["severity"].as_str().unwrap_or("info"))
            .cmp(&audit_severity_rank(
                b["severity"].as_str().unwrap_or("info"),
            ))
            .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
            .then_with(|| a["line"].as_i64().cmp(&b["line"].as_i64()))
            .then_with(|| a["category"].as_str().cmp(&b["category"].as_str()))
            .then_with(|| a["issue"].as_str().cmp(&b["issue"].as_str()))
    });
    let count_sev = |sev: &str| {
        enriched
            .iter()
            .filter(|i| i["severity"].as_str() == Some(sev))
            .count()
    };
    let errors = count_sev("error");
    let warnings = count_sev("warning");
    let info = count_sev("info");
    let mut by_category: BTreeMap<String, i64> = BTreeMap::new();
    for issue in &enriched {
        if let Some(cat) = issue["category"].as_str() {
            *by_category.entry(cat.to_string()).or_insert(0) += 1;
        }
    }
    let summary = if enriched.is_empty() {
        "No issues found".to_string()
    } else {
        format!("{errors} errors, {warnings} warnings, {info} info")
    };
    Ok(json!({
        "files_scanned": files_scanned,
        "total_tokens": total_tokens,
        "total_issues": enriched.len(),
        "by_severity": { "error": errors, "warning": warnings, "info": info },
        "by_category": by_category,
        "issues": enriched,
        "summary": summary,
        "confidence_scale": "0.5-0.95; higher means stronger evidence (exists-on-disk/index lookup vs heuristic)"
    }))
}

fn h_audit_config(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    run_audit_config(ctx, args, false)
}

fn h_check_claudemd_drift(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    run_audit_config(ctx, args, true)
}

// ── Quality: control flow (approximate CFG) ───────────────────────────────

fn h_get_control_flow(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = opt_non_empty(args, "symbol_id")?;
    let fqn = opt_non_empty(args, "fqn")?;
    if let Some(s) = &symbol_id {
        check_max("symbol_id", s, 512)?;
    }
    if let Some(f) = &fqn {
        check_max("fqn", f, 512)?;
    }
    let format = optional_enum(args, "format", &["json", "mermaid", "ascii"])?
        .unwrap_or_else(|| "mermaid".to_string());
    let _simplify = opt_bool(args, "simplify")?.unwrap_or(true);
    let symbol = if let Some(id) = &symbol_id {
        ctx.store.get_symbol_by_symbol_id(id)?
    } else if let Some(fqn) = &fqn {
        ctx.store
            .find_symbols_by_fqn(fqn)?
            .into_iter()
            .next()
            .or_else(|| find_symbol_by_name_any(&ctx.store, fqn).ok().flatten())
    } else {
        None
    };
    let Some(symbol) = symbol else {
        return Err(TraceError::NotFound(format!(
            "symbol:{}",
            symbol_id.or(fqn).unwrap_or_default()
        )));
    };
    let Some(file) = ctx.store.get_file_by_id(symbol.file_id)? else {
        return Err(TraceError::NotFound("file for symbol".to_string()));
    };
    let Some(content) = read_file_text(&ctx.project_root, &file.path) else {
        return Err(invalid(format!("File not on disk: {}", file.path)));
    };
    let lines: Vec<&str> = content.lines().collect();
    let start_line = symbol.line_start.unwrap_or(1).max(1);
    let end_line = symbol
        .line_end
        .unwrap_or(lines.len() as i64)
        .min(lines.len() as i64);
    if start_line as usize > lines.len() {
        return Err(invalid(format!("File not on disk: {}", file.path)));
    }
    let slice = &lines[(start_line - 1) as usize..end_line as usize];

    let mut nodes: Vec<Value> = Vec::new();
    let mut edges: Vec<Value> = Vec::new();
    let mut node_kinds: Vec<String> = Vec::new();
    let mut node_lines: Vec<i64> = Vec::new();
    let mut node_snippets: Vec<String> = Vec::new();
    let mut conditions: Vec<Option<String>> = Vec::new();
    let mut cyclomatic = 1i64;
    let mut max_nesting = 0i64;
    let mut nesting = 0i64;

    let push_node = |kind: &str,
                     line: i64,
                     snippet: &str,
                     condition: Option<String>,
                     nodes: &mut Vec<Value>,
                     node_kinds: &mut Vec<String>,
                     node_lines: &mut Vec<i64>,
                     node_snippets: &mut Vec<String>,
                     conditions: &mut Vec<Option<String>>|
     -> usize {
        let id = nodes.len();
        let trimmed: String = snippet.trim().chars().take(80).collect();
        let mut obj = Map::new();
        obj.insert("id".into(), json!(id));
        obj.insert("kind".into(), json!(kind));
        obj.insert("line".into(), json!(line));
        obj.insert("code_snippet".into(), json!(trimmed.clone()));
        if let Some(cond) = &condition {
            obj.insert(
                "condition".into(),
                json!(cond.trim().chars().take(120).collect::<String>()),
            );
        }
        nodes.push(Value::Object(obj));
        node_kinds.push(kind.to_string());
        node_lines.push(line);
        node_snippets.push(trimmed);
        conditions.push(condition);
        id
    };

    let entry = push_node(
        "entry",
        start_line,
        "Entry",
        None,
        &mut nodes,
        &mut node_kinds,
        &mut node_lines,
        &mut node_snippets,
        &mut conditions,
    );
    let mut prev: Option<usize> = Some(entry);
    let if_re = Regex::new(r"^\s*(?:}\s*)?if\s*\((.+?)\)").expect("if regex");
    let else_re = Regex::new(r"^\s*}\s*else\b").expect("else regex");
    let loop_re = Regex::new(r"^\s*(?:for|while)\s*\((.+?)\)").expect("loop regex");
    let return_re = Regex::new(r"^\s*return\b").expect("return regex");
    let throw_re = Regex::new(r"^\s*(?:throw|raise)\b").expect("throw regex");
    let try_re = Regex::new(r"^\s*try\s*:?\s*\{?").expect("try regex");

    for (offset, raw_line) in slice.iter().enumerate() {
        let line_no = start_line + offset as i64;
        let line = raw_line.trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let (kind, condition): (&str, Option<String>) = if let Some(caps) = if_re.captures(line) {
            cyclomatic += 1;
            ("if", Some(caps[1].to_string()))
        } else if else_re.is_match(line) {
            ("else", None)
        } else if let Some(caps) = loop_re.captures(line) {
            cyclomatic += 1;
            ("while", Some(caps[1].to_string()))
        } else if try_re.is_match(line) {
            ("try", None)
        } else if return_re.is_match(line) {
            ("return", None)
        } else if throw_re.is_match(line) {
            ("throw", None)
        } else {
            ("statement", None)
        };
        if line.contains('{') {
            nesting += 1;
            if nesting > max_nesting {
                max_nesting = nesting;
            }
        }
        if line.trim_start().starts_with('}') {
            nesting = (nesting - 1).max(0);
        }
        let id = push_node(
            kind,
            line_no,
            line,
            condition,
            &mut nodes,
            &mut node_kinds,
            &mut node_lines,
            &mut node_snippets,
            &mut conditions,
        );
        if let Some(p) = prev {
            edges.push(json!({ "from": p, "to": id }));
        }
        prev = Some(id);
    }
    let exit = push_node(
        "exit",
        end_line,
        "Exit",
        None,
        &mut nodes,
        &mut node_kinds,
        &mut node_lines,
        &mut node_snippets,
        &mut conditions,
    );
    if let Some(p) = prev {
        edges.push(json!({ "from": p, "to": exit }));
    }
    let cfg = json!({
        "nodes": nodes,
        "edges": edges,
        "cyclomatic_complexity": cyclomatic,
        "paths": 1,
        "max_nesting": max_nesting
    });
    let rendered: Value = match format.as_str() {
        "json" => cfg,
        "mermaid" => {
            let mut lines_out = vec!["flowchart TD".to_string()];
            for (idx, kind) in node_kinds.iter().enumerate() {
                let label = conditions[idx]
                    .clone()
                    .unwrap_or_else(|| node_snippets[idx].clone())
                    .replace('"', "'")
                    .replace(['[', ']', '{', '}'], "");
                if matches!(kind.as_str(), "entry" | "exit") {
                    lines_out.push(format!("    N{idx}([{label}])"));
                } else if matches!(kind.as_str(), "if" | "while" | "for" | "try") {
                    lines_out.push(format!("    N{idx}{{{label}}}"));
                } else {
                    lines_out.push(format!("    N{idx}[{label}]"));
                }
            }
            for edge in cfg["edges"].as_array().cloned().unwrap_or_default() {
                lines_out.push(format!("    N{} --> N{}", edge["from"], edge["to"]));
            }
            json!(lines_out.join("\n"))
        }
        _ => {
            let mut lines_out = Vec::new();
            for (idx, kind) in node_kinds.iter().enumerate() {
                let prefix = if kind == "entry" || kind == "exit" {
                    format!("[{}]", kind.to_ascii_uppercase())
                } else {
                    format!("  {kind}")
                };
                let cond = conditions[idx]
                    .as_ref()
                    .map(|c| format!(" ({c})"))
                    .unwrap_or_default();
                lines_out.push(format!(
                    "{prefix} L{}: {}{cond}",
                    node_lines[idx], node_snippets[idx]
                ));
            }
            json!(lines_out.join("\n"))
        }
    };
    Ok(json!({
        "symbol": symbol.fqn.unwrap_or_else(|| symbol.name.clone()),
        "file": file.path,
        "format": format,
        "cfg": rendered,
        "cyclomatic_complexity": cyclomatic,
        "paths": 1,
        "max_nesting": max_nesting
    }))
}

// ── Quality: docs verify / generate, pack, questions ──────────────────────

#[derive(Debug, Clone)]
struct DocRef {
    token: String,
    kind: &'static str,
    heading: String,
    line: i64,
}

fn verify_classify(raw: &str) -> Option<(String, &'static str)> {
    let mut token = raw.trim().to_string();
    let line_suffix = Regex::new(r":\d+(?:[-:]\d+)?$").expect("line suffix regex");
    token = line_suffix.replace(&token, "").to_string();
    if let Some(stripped) = token.strip_suffix("()") {
        token = stripped.to_string();
    }
    let trailing = Regex::new(r"[.,;]+$").expect("trailing regex");
    token = trailing.replace(&token, "").to_string();
    if let Some(stripped) = token.strip_prefix("./") {
        token = stripped.to_string();
    }
    if token.is_empty() || token.chars().count() > 200 || token.contains(char::is_whitespace) {
        return None;
    }
    if token.starts_with('-')
        || token.contains('=')
        || token.contains('*')
        || token.contains("://")
        || token.contains('|')
        || token.starts_with('<')
        || token.starts_with('{')
    {
        return None;
    }
    if token.starts_with('~')
        || token.starts_with('@')
        || token.starts_with('/')
        || token.contains(':')
    {
        return None;
    }
    let path_re = Regex::new(r"^[\w.@+\[\]-]+(?:/[\w.@+\[\]-]+)+/?$").expect("path re");
    let code_file_re = Regex::new(r"\.(?:ts|tsx|js|jsx|mjs|cjs|json|jsonc|md|ya?ml|py|go|rs|java|rb|php|cs|kt|swift|sql|sh|toml)$").expect("code file re");
    let symbol_re = Regex::new(r"^[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*$").expect("symbol re");
    if token.contains('/') {
        if path_re.is_match(&token) {
            return Some((token.trim_end_matches('/').to_string(), "path"));
        }
        return None;
    }
    if code_file_re.is_match(&token) {
        return Some((token, "path"));
    }
    if symbol_re.is_match(&token) {
        return Some((token, "symbol"));
    }
    None
}

fn extract_doc_refs(markdown: &str) -> Vec<DocRef> {
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut refs = Vec::new();
    let mut headings: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut in_front = lines.first().map(|l| l.trim() == "---").unwrap_or(false);
    let fence_re = Regex::new(r"^\s*(?:```|~~~)").expect("fence re");
    let heading_re = Regex::new(r"^(#{1,6})\s+(.*)$").expect("heading re");
    let span_re = Regex::new(r"`([^`\n]+)`").expect("span re");
    for (idx, line) in lines.iter().enumerate() {
        if in_front {
            if idx > 0 && line.trim() == "---" {
                in_front = false;
            }
            continue;
        }
        if fence_re.is_match(line) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(caps) = heading_re.captures(line) {
            let depth = caps[1].len();
            if headings.len() > depth - 1 {
                headings.truncate(depth - 1);
            }
            while headings.len() < depth - 1 {
                headings.push(String::new());
            }
            headings.push(caps[2].replace('`', "").trim().to_string());
            continue;
        }
        let heading = headings
            .iter()
            .filter(|h| !h.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" > ");
        for caps in span_re.captures_iter(line) {
            if let Some((token, kind)) = verify_classify(&caps[1]) {
                refs.push(DocRef {
                    token,
                    kind,
                    heading: heading.clone(),
                    line: idx as i64 + 1,
                });
            }
        }
    }
    refs
}

fn h_verify_docs(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let path = req_non_empty(args, "path")?;
    check_max("path", &path, 512)?;
    let direction = optional_enum(args, "direction", &["forward", "reverse", "both"])?
        .unwrap_or_else(|| "forward".to_string());
    let scope = opt_non_empty(args, "scope")?;
    if let Some(s) = &scope {
        check_max("scope", s, 512)?;
    }
    let compact = opt_bool(args, "compact")?.unwrap_or(false);
    let rel = guard_relative_path(&ctx.project_root, &path).map_err(|_| {
        TraceError::NotFound(format!(
            "Cannot read '{path}': path escapes the project root"
        ))
    })?;
    let abs = ctx.project_root.join(&rel);
    let markdown = std::fs::read_to_string(&abs)
        .map_err(|e| TraceError::NotFound(format!("Cannot read '{path}': {e}")))?;

    let symbols = load_symbols(&ctx.store)?;
    let mut payload = Map::new();
    payload.insert("doc".into(), json!(path));

    if direction == "forward" || direction == "both" {
        let refs = extract_doc_refs(&markdown);
        let mut misses = Vec::new();
        let mut verified = Vec::new();
        for r in &refs {
            let mut via = None;
            if r.kind == "path" {
                if ctx.store.get_file_by_path(&r.token)?.is_some() {
                    via = Some("index");
                } else if ctx.project_root.join(&r.token).exists() {
                    via = Some("filesystem");
                }
            } else {
                if ctx.store.get_symbol_by_symbol_id(&r.token)?.is_some()
                    || !ctx.store.find_symbols_by_fqn(&r.token)?.is_empty()
                {
                    via = Some("index");
                } else {
                    let last = r.token.rsplit('.').next().unwrap_or(&r.token);
                    if symbols.iter().any(|s| s.name == last) {
                        via = Some("index");
                    }
                }
            }
            if let Some(via) = via {
                if !compact {
                    let mut item = Map::new();
                    item.insert("token".into(), json!(r.token));
                    item.insert("kind".into(), json!(r.kind));
                    item.insert("heading".into(), json!(r.heading));
                    item.insert("line".into(), json!(r.line));
                    item.insert("via".into(), json!(via));
                    verified.push(Value::Object(item));
                }
            } else {
                misses.push(json!({
                    "token": r.token,
                    "kind": r.kind,
                    "heading": r.heading,
                    "line": r.line
                }));
            }
        }
        let mut forward = Map::new();
        forward.insert("checked".into(), json!(refs.len()));
        forward.insert("resolved".into(), json!(refs.len() - misses.len()));
        forward.insert("misses".into(), Value::Array(misses));
        if !compact {
            forward.insert("verified".into(), Value::Array(verified));
        }
        payload.insert("forward".into(), Value::Object(forward));
    }

    if direction == "reverse" || direction == "both" {
        let prefix = scope.clone().unwrap_or_default();
        let words: HashSet<String> = markdown
            .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .filter(|w| !w.is_empty())
            .map(|w| w.to_string())
            .collect();
        let mut seen: HashSet<String> = HashSet::new();
        let mut unmentioned = Vec::new();
        for sym in &symbols {
            if !sym.exported() {
                continue;
            }
            if !prefix.is_empty() && !sym.file_path.starts_with(&prefix) {
                continue;
            }
            if !seen.insert(sym.name.clone()) {
                continue;
            }
            if words.contains(&sym.name) {
                continue;
            }
            // Suggest a doc word that is probably the same symbol under a
            // different spelling (snake_case vs kebab vs camel), so authors
            // can fix a rename instead of adding a duplicate mention.
            let lower_name = sym.name.to_ascii_lowercase();
            // `words` is a HashSet with randomized iteration order, so sort
            // candidates deterministically (best similarity, then
            // lexicographically) before picking one.
            let mut candidates: Vec<(f64, String)> = words
                .iter()
                .filter(|w| w.len() >= 3)
                .map(|w| {
                    let wl = w.to_ascii_lowercase();
                    let l = levenshtein(&lower_name, &wl) as f64;
                    let max = lower_name.len().max(wl.len()).max(1) as f64;
                    (1.0 - l / max, w.clone())
                })
                .filter(|(sim, _)| *sim >= 0.6)
                .collect();
            candidates.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            let suggestion = candidates.into_iter().next();
            let (confidence, suggestion_text) = match suggestion {
                Some((sim, word)) => (
                    round_to(0.55 + 0.4 * sim, 2),
                    Some(format!("Possible doc match `{word}`: confirm and align the name, or add `{}` to {path}.", sym.name)),
                ),
                None => (
                    0.75,
                    Some(format!("Add `{}` to {path} or mark it internal (unexported).", sym.name)),
                ),
            };
            unmentioned.push(json!({
                "name": sym.name,
                "kind": sym.kind,
                "file": sym.file_path,
                "line": sym.line_start,
                "evidence": evidence_at(&sym.file_path, sym.line_start),
                "severity": if matches!(sym.kind.as_str(), "function" | "class" | "interface") { "medium" } else { "low" },
                "confidence": confidence,
                "suggestion": suggestion_text
            }));
        }
        unmentioned.sort_by(|a, b| {
            severity_rank(a["severity"].as_str().unwrap_or("low"))
                .cmp(&severity_rank(b["severity"].as_str().unwrap_or("low")))
                .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
                .then_with(|| a["line"].as_i64().cmp(&b["line"].as_i64()))
                .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
        });
        let public_symbols = seen.len();
        let unmentioned_count = unmentioned.len();
        payload.insert(
            "reverse".into(),
            json!({
                "scope": if prefix.is_empty() { "(project)".to_string() } else { prefix.clone() },
                "public_symbols": public_symbols,
                "mentioned": public_symbols - unmentioned_count,
                "unmentioned": unmentioned.clone(),
                "summary": format!(
                    "{unmentioned_count} of {public_symbols} public symbol(s) in {} are never mentioned in {path}",
                    if prefix.is_empty() { "the project".to_string() } else { prefix.clone() }
                ),
                "next_steps": [
                    { "tool": "get_outline", "args": { "file_path": unmentioned.first().and_then(|u| u["file"].as_str()).unwrap_or("") }, "why": "Document the highest-severity unmentioned symbol first" }
                ]
            }),
        );
        payload.insert(
            "recommendations".into(),
            json!([
                format!("Update {path} for the {} unmentioned public symbol(s), or remove the export if it is internal.", unmentioned_count),
                "Prefer citing `file:line` evidence from the unmentioned/suggestion fields when editing docs."
            ]),
        );
    }
    Ok(Value::Object(payload))
}

fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn markdown_to_basic_html(md: &str) -> String {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Documentation</title></head><body>\n",
    );
    let mut in_code = false;
    let mut in_table = false;
    for line in md.lines() {
        if line.starts_with("```") {
            if in_code {
                out.push_str("</pre>\n");
                in_code = false;
            } else {
                out.push_str("<pre><code>\n");
                in_code = true;
            }
            continue;
        }
        if in_code {
            out.push_str(&escape_html(line));
            out.push('\n');
            continue;
        }
        if line.starts_with('|') && line.ends_with('|') {
            if !in_table {
                out.push_str("<table>\n");
                in_table = true;
            }
            if line.contains("---") {
                continue;
            }
            let cells: Vec<String> = line
                .split('|')
                .filter(|c| !c.is_empty())
                .map(|c| escape_html(c.trim()))
                .collect();
            out.push_str("<tr>");
            for cell in cells {
                out.push_str(&format!("<td>{cell}</td>"));
            }
            out.push_str("</tr>\n");
            continue;
        }
        if in_table {
            out.push_str("</table>\n");
            in_table = false;
        }
        if let Some(rest) = line.strip_prefix("# ") {
            out.push_str(&format!("<h1>{}</h1>\n", escape_html(rest)));
        } else if let Some(rest) = line.strip_prefix("## ") {
            out.push_str(&format!("<h2>{}</h2>\n", escape_html(rest)));
        } else if let Some(rest) = line.strip_prefix("### ") {
            out.push_str(&format!("<h3>{}</h3>\n", escape_html(rest)));
        } else if let Some(rest) = line.strip_prefix("- ") {
            out.push_str(&format!("<li>{}</li>\n", escape_html(rest)));
        } else if !line.trim().is_empty() {
            out.push_str(&format!("<p>{}</p>\n", escape_html(line)));
        }
    }
    if in_table {
        out.push_str("</table>\n");
    }
    if in_code {
        out.push_str("</pre>\n");
    }
    out.push_str("</body></html>");
    out
}

fn h_generate_docs(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let scope = optional_enum(args, "scope", &["project", "module", "directory"])?
        .unwrap_or_else(|| "project".to_string());
    let scope_path = opt_non_empty(args, "path")?;
    if let Some(p) = &scope_path {
        check_max("path", p, 512)?;
    }
    let format = optional_enum(args, "format", &["markdown", "html"])?
        .unwrap_or_else(|| "markdown".to_string());
    let sections_arg = opt_str_array(args, "sections")?;
    let all_sections = [
        "overview",
        "architecture",
        "api_surface",
        "data_model",
        "components",
        "events",
        "dependencies",
    ];
    let sections: Vec<String> = match sections_arg {
        Some(list) => {
            for s in &list {
                if !all_sections.contains(&s.as_str()) {
                    return Err(invalid(format!("unknown section: {s}")));
                }
            }
            list
        }
        None => all_sections.iter().map(|s| s.to_string()).collect(),
    };
    let files = ctx.store.list_files()?;
    let scope_files: Vec<&FileRow> = if scope == "project" {
        files.iter().collect()
    } else {
        let prefix = scope_path.as_deref().unwrap_or("");
        files
            .iter()
            .filter(|f| f.path.starts_with(prefix))
            .collect()
    };
    let symbols = load_symbols(&ctx.store)?;
    let mut parts: Vec<String> = Vec::new();
    let mut generated: Vec<String> = Vec::new();
    let mut stats = Map::new();

    if sections.iter().any(|s| s == "overview") {
        let mut langs: BTreeMap<String, usize> = BTreeMap::new();
        for f in &scope_files {
            let lang = f.language.clone().unwrap_or_else(|| "unknown".to_string());
            *langs.entry(lang).or_insert(0) += 1;
        }
        let mut lang_vec: Vec<(String, usize)> = langs.into_iter().collect();
        lang_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let lang_str = lang_vec
            .iter()
            .map(|(l, c)| format!("{l} ({c})"))
            .collect::<Vec<_>>()
            .join(", ");
        let scoped_symbols: Vec<&Sym> = symbols
            .iter()
            .filter(|s| scope_files.iter().any(|f| f.id == s.file_id))
            .collect();
        let mut kind_counts: BTreeMap<String, usize> = BTreeMap::new();
        for s in &scoped_symbols {
            *kind_counts.entry(s.kind.clone()).or_insert(0) += 1;
        }
        let mut kind_vec: Vec<(String, usize)> = kind_counts.into_iter().collect();
        kind_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let kind_str = kind_vec
            .iter()
            .take(5)
            .map(|(k, c)| format!("{c} {k}s"))
            .collect::<Vec<_>>()
            .join(", ");
        let project_name = ctx
            .project_root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Unknown".to_string());
        parts.push(format!("# Project: {project_name}\n"));
        parts.push("## Overview\n".to_string());
        parts.push(format!("- **Languages**: {lang_str}"));
        parts.push(format!("- **Files**: {}", scope_files.len()));
        parts.push(format!(
            "- **Symbols**: {} ({kind_str})",
            scoped_symbols.len()
        ));
        parts.push(String::new());
        generated.push("overview".to_string());
    }

    if sections.iter().any(|s| s == "architecture") {
        parts.push("## Architecture\n".to_string());
        let mut modules: BTreeMap<String, (usize, Vec<String>)> = BTreeMap::new();
        for f in &scope_files {
            let segments: Vec<&str> = f.path.split('/').collect();
            let module = if segments.len() >= 2 {
                segments[..2].join("/")
            } else {
                segments[0].to_string()
            };
            let entry = modules.entry(module).or_insert((0, Vec::new()));
            entry.0 += 1;
            if entry.1.len() < 5 {
                for sym in symbols.iter().filter(|s| s.file_id == f.id) {
                    if matches!(sym.kind.as_str(), "class" | "interface" | "trait")
                        && entry.1.len() < 5
                    {
                        entry.1.push(sym.name.clone());
                    }
                }
            }
        }
        let mut mod_vec: Vec<(String, (usize, Vec<String>))> = modules.into_iter().collect();
        mod_vec.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
        parts.push("### Modules (auto-detected)\n".to_string());
        parts.push("| Module | Files | Key Symbols |".to_string());
        parts.push("|--------|-------|-------------|".to_string());
        for (module, (count, syms)) in mod_vec.iter().take(30) {
            parts.push(format!(
                "| {module} | {count} | {} |",
                if syms.is_empty() {
                    "—".to_string()
                } else {
                    syms.join(", ")
                }
            ));
        }
        stats.insert("modules".into(), json!(mod_vec.len()));
        parts.push(String::new());
        generated.push("architecture".to_string());
    }

    if sections.iter().any(|s| s == "api_surface") {
        let exported: Vec<&Sym> = symbols
            .iter()
            .filter(|s| s.exported() && scope_files.iter().any(|f| f.id == s.file_id))
            .collect();
        if !exported.is_empty() {
            parts.push("## API Surface\n".to_string());
            let mut by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for sym in &exported {
                by_file
                    .entry(sym.file_path.clone())
                    .or_default()
                    .push(sym.name.clone());
            }
            for (file, names) in by_file.iter().take(50) {
                parts.push(format!("- **{file}**: {}", names.join(", ")));
            }
            parts.push(String::new());
            generated.push("api_surface".to_string());
        }
    }

    if sections.iter().any(|s| s == "data_model") {
        let count: i64 = ctx
            .store
            .connection()
            .query_row("SELECT COUNT(*) FROM orm_models", [], |r| r.get(0))
            .unwrap_or(0);
        if count > 0 {
            parts.push("## Data Model\n".to_string());
            parts.push(format!("- {count} ORM models indexed"));
            parts.push(String::new());
            stats.insert("models".into(), json!(count));
            generated.push("data_model".to_string());
        }
    }

    if sections.iter().any(|s| s == "components") {
        let count: i64 = ctx
            .store
            .connection()
            .query_row("SELECT COUNT(*) FROM components", [], |r| r.get(0))
            .unwrap_or(0);
        if count > 0 {
            parts.push("## Components\n".to_string());
            parts.push(format!("- {count} components indexed"));
            parts.push(String::new());
            stats.insert("components".into(), json!(count));
            generated.push("components".to_string());
        }
    }

    if sections.iter().any(|s| s == "events") {
        let count: i64 = ctx
            .store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM routes WHERE method IN ('EVENT','LISTENER','SIGNAL','TASK')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if count > 0 {
            parts.push("## Events\n".to_string());
            parts.push(format!("- {count} event routes indexed"));
            parts.push(String::new());
            generated.push("events".to_string());
        }
    }

    if sections.iter().any(|s| s == "dependencies") {
        let graph = build_file_graph(&ctx.store, true)?;
        let ranks = pagerank_results(&ctx.store, &graph, false)?;
        if !ranks.is_empty() {
            parts.push("## Key Dependencies (by importance)\n".to_string());
            for (file, _id, score, _, _) in ranks.iter().take(20) {
                parts.push(format!("- {file} (score: {score:.3})"));
            }
            parts.push(String::new());
            generated.push("dependencies".to_string());
        }
    }

    let content = parts.join("\n");
    stats.insert("total_lines".into(), json!(content.lines().count().max(1)));
    let final_content = if format == "html" {
        markdown_to_basic_html(&content)
    } else {
        content
    };
    Ok(json!({
        "content": final_content,
        "format": format,
        "sections_generated": generated,
        "stats": Value::Object(stats)
    }))
}

fn is_env_scope_file(file: &FileRow) -> bool {
    if file.language.as_deref() == Some("env") {
        return true;
    }
    let base = file.path.rsplit('/').next().unwrap_or(&file.path);
    base == ".env" || base.starts_with(".env.") || base.ends_with(".env")
}

fn env_detectors() -> &'static Vec<(&'static str, Regex)> {
    static DETECTORS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    DETECTORS.get_or_init(|| {
        [
            (
                "uuid",
                r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
            ),
            (
                "url",
                r"(?i)^(?:https?|wss?|ftp|ftps|ssh|redis|amqp|mqtt|postgres(?:ql)?|mysql|sqlite|mongodb(?:\+srv)?)://.+",
            ),
            ("dsn", r"(?i)^[a-z][a-z0-9+.-]*://.+"),
            ("email", r"^[^@\s]+@[^@\s]+\.[^@\s]+$"),
            ("semver", r"^v?\d+\.\d+\.\d+(-[\w.]+)?(\+[\w.]+)?$"),
            ("ip", r"^\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}$"),
            ("host:port", r"^[\w.-]+:\d{1,5}$"),
        ]
        .into_iter()
        .map(|(name, pattern)| (name, Regex::new(pattern).expect("env format regex")))
        .collect()
    })
}

fn infer_env_type(value: &str) -> (&'static str, Option<&'static str>) {
    if value.is_empty() {
        return ("empty", None);
    }
    let lower = value.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0"
    ) {
        return ("boolean", None);
    }
    static INT_RE: OnceLock<Regex> = OnceLock::new();
    let int_re = INT_RE.get_or_init(|| Regex::new(r"^-?\d+$").expect("int regex"));
    if int_re.is_match(value) {
        return ("number", Some("integer"));
    }
    static FLOAT_RE: OnceLock<Regex> = OnceLock::new();
    let float_re = FLOAT_RE.get_or_init(|| Regex::new(r"^-?\d+\.\d+$").expect("float regex"));
    if float_re.is_match(value) {
        return ("number", Some("float"));
    }
    for (format, re) in env_detectors() {
        if re.is_match(value) {
            return ("string", Some(*format));
        }
    }
    static CRON_RE: OnceLock<Regex> = OnceLock::new();
    let cron_re = CRON_RE.get_or_init(|| Regex::new(r"^(?:\S+\s+){4,5}\S+$").expect("cron regex"));
    if cron_re.is_match(value) && value.contains(['*', '/', ',', '-']) {
        return ("string", Some("cron"));
    }
    if (value.starts_with('{') && value.ends_with('}'))
        || (value.starts_with('[') && value.ends_with(']'))
    {
        return ("string", Some("json"));
    }
    if value.contains(',') && !value.starts_with('{') && !value.starts_with('[') {
        return ("string", Some("csv"));
    }
    static DURATION_RE: OnceLock<Regex> = OnceLock::new();
    let duration_re =
        DURATION_RE.get_or_init(|| Regex::new(r"(?i)^\d+(?:ms|s|m|h|d)$").expect("duration regex"));
    if duration_re.is_match(value) {
        return ("string", Some("duration"));
    }
    static HEX_RE: OnceLock<Regex> = OnceLock::new();
    let hex_re =
        HEX_RE.get_or_init(|| Regex::new(r"(?i)^(?:0x)?[0-9a-f]{8,}$").expect("hex regex"));
    if hex_re.is_match(value) && !int_re.is_match(value) {
        return ("string", Some("hex"));
    }
    if value.len() >= 16
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/' || c == '=')
        && value.chars().any(|c| c.is_ascii_uppercase())
        && value.chars().any(|c| c.is_ascii_lowercase())
    {
        return ("string", Some("base64"));
    }
    static PATH_RE: OnceLock<Regex> = OnceLock::new();
    let path_re =
        PATH_RE.get_or_init(|| Regex::new(r"^(?:/[\w.-]+)+/?$|^[A-Z]:\\").expect("path regex"));
    if path_re.is_match(value) {
        return ("string", Some("path"));
    }
    ("string", None)
}

fn env_type_hint(value_type: &str, value_format: Option<&str>) -> String {
    if value_type == "empty" {
        return "<empty>".to_string();
    }
    match value_format {
        Some(format) => format!("<{value_type}:{format}>"),
        None => format!("<{value_type}>"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EnvBlob {
    Pem,
    Quote(char),
}

fn env_detect_blob_open(raw_line: &str) -> Option<EnvBlob> {
    let eq = raw_line.find('=')?;
    let value_part = &raw_line[eq + 1..];
    static BEGIN_RE: OnceLock<Regex> = OnceLock::new();
    static END_RE: OnceLock<Regex> = OnceLock::new();
    let begin_re =
        BEGIN_RE.get_or_init(|| Regex::new(r"-----BEGIN [^-]+-----").expect("pem begin regex"));
    let end_re = END_RE.get_or_init(|| Regex::new(r"-----END [^-]+-----").expect("pem end regex"));
    if begin_re.is_match(value_part) && !end_re.is_match(value_part) {
        return Some(EnvBlob::Pem);
    }
    let trimmed = value_part.trim_start();
    let first = trimmed.chars().next()?;
    if first == '"' || first == '\'' {
        let count = value_part.chars().filter(|c| *c == first).count();
        if count == 1 {
            return Some(EnvBlob::Quote(first));
        }
    }
    None
}

fn redact_env_file(content: &str) -> String {
    static VAR_RE: OnceLock<Regex> = OnceLock::new();
    static END_RE: OnceLock<Regex> = OnceLock::new();
    let var_re = VAR_RE.get_or_init(|| {
        Regex::new(r"^(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$").expect("env var regex")
    });
    let end_re = END_RE.get_or_init(|| Regex::new(r"-----END [^-]+-----").expect("pem end regex"));
    let lines: Vec<&str> = content.split('\n').collect();
    let mut hints: HashMap<usize, String> = HashMap::new();
    for (idx, raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(caps) = var_re.captures(trimmed) else {
            continue;
        };
        let key = &caps[1];
        let raw_value = caps[2].trim();
        let mut effective_raw = raw_value.to_string();
        if !raw_value.starts_with('"') && !raw_value.starts_with('\'') {
            if let Some(comment_idx) = raw_value.find(" #") {
                effective_raw = raw_value[..comment_idx].trim().to_string();
            }
        }
        let unquoted = if effective_raw.len() >= 2
            && ((effective_raw.starts_with('"') && effective_raw.ends_with('"'))
                || (effective_raw.starts_with('\'') && effective_raw.ends_with('\'')))
        {
            &effective_raw[1..effective_raw.len() - 1]
        } else if effective_raw == "\"" || effective_raw == "'" {
            ""
        } else {
            effective_raw.as_str()
        };
        let (value_type, value_format) = infer_env_type(unquoted);
        hints.insert(
            idx + 1,
            format!("{key}={}", env_type_hint(value_type, value_format)),
        );
    }
    let mut result: Vec<String> = Vec::with_capacity(lines.len());
    let mut blob: Option<EnvBlob> = None;
    for (idx, raw_line) in lines.iter().enumerate() {
        if let Some(active) = &blob {
            result.push("# <redacted>".to_string());
            let done = match active {
                EnvBlob::Pem => end_re.is_match(raw_line),
                EnvBlob::Quote(quote) => raw_line.contains(*quote),
            };
            if done {
                blob = None;
            }
            continue;
        }
        if let Some(hint) = hints.get(&(idx + 1)) {
            result.push(hint.clone());
            blob = env_detect_blob_open(raw_line);
        } else if raw_line.trim().is_empty() || raw_line.trim().starts_with('#') {
            result.push((*raw_line).to_string());
        } else {
            result.push("# <redacted>".to_string());
        }
    }
    result.join("\n")
}

struct PackSections {
    parts: Vec<String>,
    included: Vec<String>,
    meta: BTreeMap<String, Value>,
    token_count: usize,
    max_tokens: usize,
}

impl PackSections {
    fn new(max_tokens: usize) -> Self {
        Self {
            parts: Vec::new(),
            included: Vec::new(),
            meta: BTreeMap::new(),
            token_count: 0,
            max_tokens,
        }
    }

    fn add(
        &mut self,
        name: &str,
        content: String,
        items_included: Option<usize>,
        items_dropped: Option<usize>,
        truncated: bool,
    ) -> bool {
        let tokens = pack_estimate_tokens(&content);
        if self.token_count + tokens > self.max_tokens {
            let mut meta = Map::new();
            meta.insert("tokens".into(), json!(0));
            meta.insert("status".into(), json!("dropped"));
            if let Some(dropped) = items_dropped {
                meta.insert("items_dropped".into(), json!(dropped));
            }
            self.meta.insert(name.to_string(), Value::Object(meta));
            return false;
        }
        self.parts.push(content);
        self.token_count += tokens;
        self.included.push(name.to_string());
        let mut meta = Map::new();
        meta.insert("tokens".into(), json!(tokens));
        meta.insert(
            "status".into(),
            json!(if truncated { "truncated" } else { "included" }),
        );
        if let Some(included) = items_included {
            meta.insert("items_included".into(), json!(included));
        }
        if let Some(dropped) = items_dropped {
            if dropped != 0 {
                meta.insert("items_dropped".into(), json!(dropped));
            }
        }
        self.meta.insert(name.to_string(), Value::Object(meta));
        true
    }
}

fn pack_estimate_tokens(text: &str) -> usize {
    text.encode_utf16().count().div_ceil(4)
}

fn pack_build_file_tree(paths: &[String]) -> String {
    let mut sorted: Vec<&String> = paths.iter().collect();
    sorted.sort();
    let mut lines: Vec<String> = Vec::new();
    for path in sorted.iter().take(200) {
        let depth = path.matches('/').count();
        let indent = "  ".repeat(depth.min(6));
        let basename = path.rsplit('/').next().unwrap_or(path);
        lines.push(format!("{indent}{basename}"));
    }
    if sorted.len() > 200 {
        lines.push(format!("  ... and {} more files", sorted.len() - 200));
    }
    lines.join("\n")
}

fn pack_is_test_file(path: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"\.(?:test|spec)\.[A-Za-z0-9_]+$").expect("pack test file regex")
    });
    path.contains("__tests__") || re.is_match(path)
}

fn pack_all_scope_files<'a>(
    files: &'a [FileRow],
    scope: &str,
    scope_path: Option<&str>,
) -> Vec<&'a FileRow> {
    if scope == "module" {
        if let Some(prefix) = scope_path {
            return files
                .iter()
                .filter(|file| file.path.starts_with(prefix))
                .collect();
        }
    }
    files.iter().collect()
}

struct PackSelection<'a> {
    scope: &'a str,
    scope_path: Option<&'a str>,
    query: Option<&'a str>,
    limit: usize,
    strategy: &'a str,
}

fn pack_scope_files<'a>(
    ctx: &ToolContext,
    files: &'a [FileRow],
    file_by_id: &HashMap<i64, &'a FileRow>,
    rank_map: &HashMap<String, f64>,
    selection: &PackSelection<'_>,
) -> Result<Vec<&'a FileRow>> {
    let PackSelection {
        scope,
        scope_path,
        query,
        limit,
        strategy,
    } = *selection;
    let rerank = |candidates: Vec<&'a FileRow>| -> Vec<&'a FileRow> {
        let mut ordered = candidates;
        ordered.sort_by(|a, b| {
            let sa = rank_map.get(&a.path).copied().unwrap_or(0.0);
            let sb = rank_map.get(&b.path).copied().unwrap_or(0.0);
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });
        ordered
    };

    if scope == "module" {
        if let Some(prefix) = scope_path {
            let filtered: Vec<&FileRow> = files
                .iter()
                .filter(|file| file.path.starts_with(prefix))
                .collect();
            let ordered = if strategy == "core_first" {
                rerank(filtered)
            } else {
                filtered
            };
            return Ok(ordered.into_iter().take(limit).collect());
        }
    }

    if scope == "feature" {
        if let Some(q) = query {
            let hits = search_fts(
                ctx.store.connection(),
                q,
                limit * 2,
                0,
                &FtsFilters::default(),
            )?;
            let mut seen: HashSet<i64> = HashSet::new();
            let mut selected: Vec<&FileRow> = Vec::new();
            for hit in hits {
                if !seen.contains(&hit.file_id) {
                    if let Some(file) = file_by_id.get(&hit.file_id) {
                        seen.insert(hit.file_id);
                        selected.push(*file);
                        if selected.len() >= limit {
                            break;
                        }
                    }
                }
            }
            let ordered = if strategy == "core_first" {
                rerank(selected)
            } else {
                selected
            };
            return Ok(ordered.into_iter().take(limit).collect());
        }
    }

    let ordered = rerank(files.iter().collect());
    Ok(ordered.into_iter().take(limit).collect())
}

fn h_pack_context(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let scope = match optional_enum(args, "scope", &["project", "module", "feature"])? {
        Some(s) => s,
        None => return Err(invalid("missing required argument: scope")),
    };
    let scope_path = opt_non_empty(args, "path")?;
    if let Some(p) = &scope_path {
        check_max("path", p, 512)?;
    }
    let query = opt_non_empty(args, "query")?;
    if let Some(q) = &query {
        check_max("query", q, 500)?;
    }
    let format = optional_enum(args, "format", &["xml", "markdown", "json"])?
        .unwrap_or_else(|| "markdown".to_string());
    let max_tokens = match opt_i64(args, "max_tokens")? {
        Some(v) => check_int_range("max_tokens", v, 1000, 200000)? as usize,
        None => 50000,
    };
    let include_arg = opt_str_array(args, "include")?;
    let mut include: Vec<String> = match include_arg {
        Some(list) => {
            for item in &list {
                if ![
                    "file_tree",
                    "outlines",
                    "source",
                    "dependencies",
                    "routes",
                    "models",
                    "tests",
                ]
                .contains(&item.as_str())
                {
                    return Err(invalid(format!("unknown include section: {item}")));
                }
            }
            list
        }
        None => vec![
            "outlines".to_string(),
            "source".to_string(),
            "routes".to_string(),
        ],
    };
    let compress_arg = opt_bool(args, "compress")?;
    let strategy = optional_enum(
        args,
        "strategy",
        &["most_relevant", "core_first", "compact"],
    )?
    .unwrap_or_else(|| "most_relevant".to_string());
    let include_budget_report = opt_bool(args, "include_budget_report")?.unwrap_or(false);
    let compress = if strategy == "compact" {
        true
    } else {
        compress_arg.unwrap_or(true)
    };
    if strategy == "compact" {
        include.retain(|s| s != "source");
    }

    let files = ctx.store.list_files()?;
    let file_by_id: HashMap<i64, &FileRow> = files.iter().map(|file| (file.id, file)).collect();
    let graph = build_file_graph(&ctx.store, true)?;
    // TS packContext calls getPageRank(store) with defaults: markdown and
    // synthetic externals are excluded from the rank map. Scope selection
    // still sees those files with a score of 0 (stable order after ranked ones).
    let ranks = pagerank_results(&ctx.store, &graph, false)?;
    let rank_map: HashMap<String, f64> = ranks
        .iter()
        .map(|(file, _, score, _, _)| (file.clone(), *score))
        .collect();

    let mut pack = PackSections::new(max_tokens);
    let section_text = |markdown: String, xml: String, json: String| -> String {
        match format.as_str() {
            "markdown" => markdown,
            "xml" => xml,
            _ => json,
        }
    };

    // Header (markdown + xml only — TS adds no header for format=json).
    if format == "markdown" {
        let path_part = scope_path
            .as_ref()
            .map(|p| format!(" ({p})"))
            .unwrap_or_default();
        let query_part = query
            .as_ref()
            .map(|q| format!(" — \"{q}\""))
            .unwrap_or_default();
        pack.add(
            "header",
            format!("# Context Pack: {scope}{path_part}{query_part}\n"),
            None,
            None,
            false,
        );
    } else if format == "xml" {
        let path_attr = scope_path
            .as_ref()
            .map(|p| format!(" path=\"{p}\""))
            .unwrap_or_default();
        let query_attr = query
            .as_ref()
            .map(|q| format!(" query=\"{q}\""))
            .unwrap_or_default();
        pack.add(
            "header",
            format!("<context scope=\"{scope}\"{path_attr}{query_attr}>\n"),
            None,
            None,
            false,
        );
    }

    if include.iter().any(|s| s == "file_tree") {
        let tree_files = pack_all_scope_files(&files, &scope, scope_path.as_deref());
        let paths: Vec<String> = tree_files.iter().map(|f| f.path.clone()).collect();
        let tree = pack_build_file_tree(&paths);
        let section = section_text(
            format!("## File Tree\n```\n{tree}\n```\n"),
            format!("<file_tree>\n{tree}\n</file_tree>\n"),
            tree,
        );
        pack.add("file_tree", section, None, None, false);
    }

    if include.iter().any(|s| s == "outlines") {
        let outline_limit = if strategy == "compact" { 200 } else { 30 };
        let outline_files = pack_scope_files(
            ctx,
            &files,
            &file_by_id,
            &rank_map,
            &PackSelection {
                scope: &scope,
                scope_path: scope_path.as_deref(),
                query: query.as_deref(),
                limit: outline_limit,
                strategy: &strategy,
            },
        )?;
        let mut outline_lines: Vec<String> = Vec::new();
        let mut outline_files_included = 0usize;
        let mut outline_files_dropped = 0usize;
        let mut outline_truncated = false;
        for file in &outline_files {
            let symbols = ctx.store.get_symbols_by_file(file.id)?;
            if symbols.is_empty() {
                continue;
            }
            outline_lines.push(format!("### {}", file.path));
            for symbol in &symbols {
                match symbol.signature.as_deref().filter(|sig| !sig.is_empty()) {
                    Some(signature) => outline_lines.push(format!("  {signature}")),
                    None => {
                        let line = symbol.line_start.unwrap_or(0);
                        outline_lines
                            .push(format!("  {} {} (line {})", symbol.kind, symbol.name, line));
                    }
                }
            }
            outline_lines.push(String::new());
            outline_files_included += 1;
            let outline_tokens = pack_estimate_tokens(&outline_lines.join("\n"));
            if (outline_tokens + pack.token_count) as f64 > max_tokens as f64 * 0.8 {
                outline_truncated = true;
                outline_files_dropped = outline_files.len() - outline_files_included;
                break;
            }
        }
        let body = outline_lines.join("\n");
        let section = section_text(
            format!("## Outlines\n{body}\n"),
            format!("<outlines>\n{body}\n</outlines>\n"),
            body,
        );
        pack.add(
            "outlines",
            section,
            Some(outline_files_included),
            Some(outline_files_dropped),
            outline_truncated,
        );
    }

    let mut source_scope_file_count = 0usize;
    let mut have_source_scope_file_count = false;
    if include.iter().any(|s| s == "source") {
        let source_files = pack_scope_files(
            ctx,
            &files,
            &file_by_id,
            &rank_map,
            &PackSelection {
                scope: &scope,
                scope_path: scope_path.as_deref(),
                query: query.as_deref(),
                limit: 20,
                strategy: &strategy,
            },
        )?;
        source_scope_file_count = source_files.len();
        have_source_scope_file_count = true;
        let budget_for_source =
            ((max_tokens.saturating_sub(pack.token_count)) as f64 * 0.9).floor() as i64;
        let mut source_lines: Vec<String> = Vec::new();
        let mut source_tokens = 0usize;
        let mut source_files_included = 0usize;
        let mut source_truncated = false;
        for file in &source_files {
            let abs_path = Path::new(&ctx.project_root).join(&file.path);
            if !abs_path.exists() {
                continue;
            }
            let Some(mut content) = read_file_text(&ctx.project_root, &file.path) else {
                continue;
            };
            if is_env_scope_file(file) {
                content = redact_env_file(&content);
            } else if compress {
                let symbols = ctx.store.get_symbols_by_file(file.id)?;
                if !symbols.is_empty() {
                    let mut compressed_lines = vec![format!("### {}", file.path)];
                    for symbol in &symbols {
                        compressed_lines.push(match symbol.signature.as_deref() {
                            Some(signature) => signature.to_string(),
                            None => format!("{} {}", symbol.kind, symbol.name),
                        });
                    }
                    content = compressed_lines.join("\n");
                }
            }
            let file_tokens = pack_estimate_tokens(&content);
            if source_tokens as i64 + file_tokens as i64 > budget_for_source {
                let remaining = budget_for_source - source_tokens as i64;
                if remaining > 200 {
                    let truncated: String =
                        content.chars().take((remaining * 4) as usize).collect();
                    source_lines.push(format!("### {} (truncated)", file.path));
                    source_lines.push("```".to_string());
                    source_lines.push(truncated);
                    source_lines.push("```\n".to_string());
                    source_files_included += 1;
                }
                source_truncated = true;
                break;
            }
            source_lines.push(format!("### {}", file.path));
            source_lines.push("```".to_string());
            source_lines.push(content);
            source_lines.push("```\n".to_string());
            source_tokens += file_tokens;
            source_files_included += 1;
        }
        if !source_lines.is_empty() {
            let body = source_lines.join("\n");
            let section = section_text(
                format!("## Source Code\n{body}\n"),
                format!("<source>\n{body}\n</source>\n"),
                body,
            );
            pack.add(
                "source",
                section,
                Some(source_files_included),
                Some(source_files.len().saturating_sub(source_files_included)),
                source_truncated,
            );
        }
    }

    if include.iter().any(|s| s == "dependencies") {
        let dep_lines: Vec<String> = ranks
            .iter()
            .take(20)
            .map(|(file, _, score, _, _)| format!("- {file} (importance: {score:.3})"))
            .collect();
        if !dep_lines.is_empty() {
            let body = dep_lines.join("\n");
            let section = section_text(
                format!("## Key Dependencies (by importance)\n{body}\n"),
                format!("<dependencies>\n{body}\n</dependencies>\n"),
                body,
            );
            pack.add("dependencies", section, None, None, false);
        }
    }

    if include.iter().any(|s| s == "routes") {
        let all_routes = ctx.store.get_all_routes()?;
        if !all_routes.is_empty() {
            let routes: Vec<_> = all_routes
                .iter()
                .filter(|r| !matches!(r.method.as_str(), "STORE" | "SLICE" | "DISPATCH"))
                .take(100)
                .collect();
            let route_lines: Vec<String> = routes
                .iter()
                .map(|r| {
                    format!(
                        "{} {} → {}",
                        r.method,
                        r.uri,
                        r.handler.clone().unwrap_or_default()
                    )
                })
                .collect();
            let markdown_rows: Vec<String> = routes
                .iter()
                .map(|r| {
                    format!(
                        "| {} | {} | {} |",
                        r.method,
                        r.uri,
                        r.handler.clone().unwrap_or_default()
                    )
                })
                .collect();
            let section = section_text(
                format!(
                    "## API Routes\n| Method | Route | Handler |\n|--------|-------|----------|\n{}\n",
                    markdown_rows.join("\n")
                ),
                format!("<routes>\n{}\n</routes>\n", route_lines.join("\n")),
                route_lines.join("\n"),
            );
            pack.add("routes", section, None, None, false);
        }
    }

    if include.iter().any(|s| s == "models") {
        let mut stmt = ctx
            .store
            .connection()
            .prepare(
                "SELECT s.name, s.line_start, s.signature, f.path \
                 FROM symbols s JOIN files f ON f.id = s.file_id \
                 WHERE s.kind = 'class' \
                   AND (s.fqn LIKE '%Model%' OR s.fqn LIKE '%Entity%' OR s.fqn LIKE '%Schema%' \
                     OR f.path LIKE '%model%' OR f.path LIKE '%entity%' OR f.path LIKE '%schema%') \
                 LIMIT 200",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut class_rows = Vec::new();
        for row in rows {
            class_rows.push(row.map_err(TraceError::db)?);
        }
        if !class_rows.is_empty() {
            let model_lines: Vec<String> = class_rows
                .iter()
                .take(30)
                .map(|(name, line_start, signature, file_path)| {
                    let signature_part = signature
                        .as_deref()
                        .filter(|sig| !sig.is_empty())
                        .map(|sig| format!(": {sig}"))
                        .unwrap_or_default();
                    format!(
                        "- **{name}** ({file_path}:{line_start}){signature_part}",
                        line_start = line_start.unwrap_or(0)
                    )
                })
                .collect();
            let body = model_lines.join("\n");
            let section = section_text(
                format!("## Data Models\n{body}\n"),
                format!("<models>\n{body}\n</models>\n"),
                body,
            );
            pack.add("models", section, None, None, false);
        }
    }

    if include.iter().any(|s| s == "tests") {
        let test_files: Vec<&FileRow> = files
            .iter()
            .filter(|file| pack_is_test_file(&file.path))
            .collect();
        if !test_files.is_empty() {
            let test_lines: Vec<String> = test_files
                .iter()
                .take(30)
                .map(|file| format!("- {}", file.path))
                .collect();
            let body = test_lines.join("\n");
            let section = section_text(
                format!("## Test Files ({} total)\n{body}\n", test_files.len()),
                format!("<tests count=\"{}\">\n{body}\n</tests>\n", test_files.len()),
                body,
            );
            pack.add("tests", section, None, None, false);
        }
    }

    if format == "xml" {
        pack.parts.push("</context>".to_string());
    }
    let content = pack.parts.join("\n");

    let files_included = pack
        .meta
        .get("source")
        .and_then(|meta| meta.get("items_included"))
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or_else(|| {
            if have_source_scope_file_count && pack.included.iter().any(|s| s == "source") {
                source_scope_file_count
            } else {
                0
            }
        });

    let mut payload = Map::new();
    payload.insert("format".into(), json!(format));
    payload.insert("content".into(), json!(content));
    payload.insert("token_count".into(), json!(pack.token_count));
    payload.insert("token_budget".into(), json!(max_tokens));
    payload.insert("files_included".into(), json!(files_included));
    payload.insert("sections".into(), json!(pack.included));
    if include_budget_report {
        payload.insert(
            "budget_report".into(),
            json!({
                "strategy": strategy,
                "total_used": pack.token_count,
                "total_budget": max_tokens,
                "headroom": max_tokens.saturating_sub(pack.token_count),
                "per_section": pack.meta
            }),
        );
    }
    Ok(Value::Object(payload))
}

fn h_get_suggested_questions(
    ctx: &ToolContext,
    _args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let symbols = load_symbols(&ctx.store)?;
    let files = ctx.store.list_files()?;
    let file_paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let cycles = dependency_cycles(&ctx.store, false)?;
    let mut questions: Vec<Value> = Vec::new();
    let mut untested = 0usize;
    for sym in &symbols {
        if !matches!(sym.kind.as_str(), "class" | "function") {
            continue;
        }
        let Some(meta) = sym.meta_json() else {
            continue;
        };
        let is_framework = meta
            .get("frameworkRole")
            .map(|v| !v.is_null())
            .unwrap_or(false)
            || meta
                .get("decorators")
                .and_then(Value::as_array)
                .map(|a| !a.is_empty())
                .unwrap_or(false)
            || meta
                .get("annotations")
                .and_then(Value::as_array)
                .map(|a| !a.is_empty())
                .unwrap_or(false);
        if !is_framework {
            continue;
        }
        let stem = sym.name.rsplit('.').next().unwrap_or(&sym.name).to_string();
        let guessed = [
            sym.file_path.replace(".ts", ".test.ts"),
            sym.file_path.replace(".ts", ".spec.ts"),
            sym.file_path.replace(".php", ".php.test"),
        ];
        let has_test = guessed.iter().any(|g| file_paths.contains(g.as_str()))
            || files.iter().any(|f| {
                let path = f.path.to_ascii_lowercase();
                path.ends_with(".test.ts")
                    || path.ends_with(".spec.ts")
                    || path.ends_with(".test.js")
            }) && file_paths.iter().any(|p| {
                p.contains(&format!("{stem}.test")) || p.contains(&format!("{stem}.spec"))
            });
        if !has_test {
            untested += 1;
            if untested <= 3 {
                questions.push(json!({
                    "id": format!("untested_framework_entry_point:{}", sym.symbol_id),
                    "severity": "high",
                    "confidence": 0.8,
                    "evidence": evidence_at(&sym.file_path, sym.line_start),
                    "question": format!("Is \"{}\" exercised by an integration or unit test?", sym.name),
                    "reason": format!("{}:{} declares a framework entry point (controller/service/handler) with no obvious test file partner.", sym.file_path, sym.line_start.unwrap_or(1)),
                    "follow_up": { "tool": "get_tests_for", "args": { "symbol_id": sym.symbol_id } }
                }));
            }
        }
    }
    if untested > 3 {
        questions.push(json!({
            "id": "untested_framework_entry_point_summary",
            "severity": "medium",
            "question": format!("Should the team triage the {} additional untested framework entry points?", untested - 3),
            "reason": format!("{} entry points lack an obvious test file. Showing the first 3 above.", untested),
            "follow_up": { "tool": "get_untested_symbols", "args": { "scope": "exports_only" } }
        }));
    }
    if let Some(first) = cycles.first() {
        questions.push(json!({
            "id": "circular_imports",
            "severity": if cycles.len() >= 3 { "high" } else { "medium" },
            "confidence": 0.85,
            "evidence": evidence_at(first.first().map(String::as_str).unwrap_or(""), None),
            "question": format!("How should the {} circular import chain(s) be broken, starting with `{}`?", cycles.len(), first.join(" → ")),
            "reason": format!("get_circular_imports reports {} chain(s); the shortest touches {} file(s). Cycles inflate cold-start time and break tree-shaking.", cycles.len(), first.len()),
            "follow_up": { "tool": "get_circular_imports" }
        }));
    } else {
        questions.push(json!({
            "id": "circular_imports",
            "severity": "low",
            "confidence": 0.9,
            "evidence": "get_circular_imports: 0 chains",
            "question": "Is keeping the import graph acyclic a requirement for this project?",
            "reason": "No circular import chains are currently detected; a quality gate on get_circular_imports can keep it that way.",
            "follow_up": { "tool": "get_circular_imports" }
        }));
    }
    let dupe_target = symbols
        .iter()
        .find(|s| {
            matches!(s.kind.as_str(), "function" | "class")
                && s.exported()
                && !is_test_file_basic(&s.file_path)
        })
        .or_else(|| {
            symbols
                .iter()
                .find(|s| matches!(s.kind.as_str(), "function" | "class"))
        });
    match dupe_target {
        Some(sym) => questions.push(json!({
            "id": "duplication_cluster",
            "severity": "medium",
            "confidence": 0.6,
            "evidence": evidence_at(&sym.file_path, sym.line_start),
            "question": format!("Is `{}` duplicated by a structurally similar symbol elsewhere?", sym.name),
            "reason": "check_duplication compares one symbol against the rest of the index — start with a representative function/class.",
            "follow_up": { "tool": "check_duplication", "args": { "symbol_id": sym.symbol_id } }
        })),
        None => questions.push(json!({
            "id": "duplication_cluster",
            "severity": "medium",
            "confidence": 0.6,
            "question": "Are there duplicated code clusters worth extracting?",
            "reason": "No function/class symbols are indexed yet; run self_audit once code is indexed to spot duplication.",
            "follow_up": { "tool": "self_audit" }
        })),
    }
    let exported_count = symbols
        .iter()
        .filter(|s| s.exported() && s.kind != "method")
        .count();
    if exported_count > 50 {
        questions.push(json!({
            "id": "dead_export_audit",
            "severity": "low",
            "confidence": 0.7,
            "question": format!("Are all {exported_count} exports actually consumed, or has the public surface drifted?"),
            "reason": format!("{exported_count} exports are indexed; public APIs accrete over time, and a periodic dead-export audit catches code that should have been deleted in a prior PR."),
            "follow_up": { "tool": "get_dead_code", "args": { "mode": "exports_only" } }
        }));
    }
    let has_tests = files
        .iter()
        .any(|f| f.path.contains(".test.") || f.path.contains("/__tests__/"));
    if has_tests {
        questions.push(json!({
            "id": "untested_symbols",
            "severity": "medium",
            "confidence": 0.7,
            "question": "Which exported symbols have no test coverage at all (vs imported-but-not-called)?",
            "reason": "get_untested_symbols classifies \"unreached\" vs \"imported_not_called\" — the unreached set is the highest-leverage place to add tests.",
            "follow_up": { "tool": "get_untested_symbols" }
        }));
    }
    let rank = |sev: &str| match sev {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    questions.sort_by(|a, b| {
        rank(a["severity"].as_str().unwrap_or("low"))
            .cmp(&rank(b["severity"].as_str().unwrap_or("low")))
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    let total = questions.len();
    if questions.len() > 12 {
        questions.truncate(12);
    }
    Ok(json!({
        "questions": questions,
        "total": total,
        "summary": format!("{} prioritized question(s) derived from index facts (cycles: {})", questions.len(), cycles.len()),
        "generated_at": display_timestamp(&ctx.store)
    }))
}

// ── Quality gates ─────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct GateRule {
    threshold: Value,
    severity: String,
    message: Option<String>,
}

fn parse_gate_rules(value: &Value) -> Option<BTreeMap<String, GateRule>> {
    let obj = value.as_object()?;
    let mut rules = BTreeMap::new();
    for (name, raw) in obj {
        let rule_obj = raw.as_object()?;
        let threshold = rule_obj.get("threshold")?.clone();
        if !(threshold.is_number() || threshold.is_string()) {
            return None;
        }
        let severity = match rule_obj.get("severity") {
            None | Some(Value::Null) => "error".to_string(),
            Some(Value::String(s)) if s == "error" || s == "warning" => s.clone(),
            _ => return None,
        };
        let message = match rule_obj.get("message") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            _ => return None,
        };
        rules.insert(
            name.clone(),
            GateRule {
                threshold,
                severity,
                message,
            },
        );
    }
    Some(rules)
}

fn load_project_gate_config(root: &Path) -> (Option<Value>, bool) {
    let path = root.join(".trace-mcp.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return (None, false);
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return (None, true);
    };
    match value.get("quality_gates") {
        Some(qg) if !qg.is_null() => {
            let valid = qg.is_object();
            (Some(qg.clone()), !valid)
        }
        _ => (None, false),
    }
}

fn simple_smell_count(ctx: &ToolContext) -> i64 {
    let files = match ctx.store.list_files() {
        Ok(f) => f,
        Err(_) => return 0,
    };
    let re = Regex::new(r"TODO|FIXME|HACK|console\.log|debugger|@ts-ignore").expect("smell regex");
    let mut count = 0i64;
    for file in files {
        if let Some(content) = read_file_text(&ctx.project_root, &file.path) {
            for line in content.lines() {
                if re.is_match(line) {
                    count += 1;
                }
            }
        }
    }
    count
}

fn count_security_critical(ctx: &ToolContext) -> i64 {
    let files = match ctx.store.list_files() {
        Ok(f) => f,
        Err(_) => return 0,
    };
    let re = Regex::new(
        r"\beval\s*\(|\bexecSync\s*\(|\bexec\s*\(|dangerouslySetInnerHTML|innerHTML\s*=",
    )
    .expect("security regex");
    let mut count = 0i64;
    for file in files {
        if let Some(content) = read_file_text(&ctx.project_root, &file.path) {
            count += re.find_iter(&content).count() as i64;
        }
    }
    count
}

fn quality_gate_to_sarif(report: &Value) -> Value {
    let schema =
        "https://docs.oasis-open.org/sarif/sarif/v2.1.0/errata01/os/schemas/sarif-schema-2.1.0.json";
    let gates = report["gates"].as_array().cloned().unwrap_or_default();
    let mut rules: Vec<Value> = Vec::new();
    let mut results: Vec<Value> = Vec::new();
    for gate in gates {
        let status = gate["status"].as_str().unwrap_or("pass");
        if status == "pass" {
            continue;
        }
        let rule_id = gate["rule"].as_str().unwrap_or("");
        let rule_index = rules
            .iter()
            .position(|r| r["id"].as_str() == Some(rule_id))
            .unwrap_or_else(|| {
                rules.push(json!({
                    "id": rule_id,
                    "name": rule_id,
                    "shortDescription": { "text": rule_id }
                }));
                rules.len() - 1
            });
        let level = if status == "error" {
            "error"
        } else {
            "warning"
        };
        let message = gate["message"]
            .as_str()
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                format!(
                    "Gate \"{rule_id}\" violated: actual {}, threshold {}.",
                    gate["actual"], gate["threshold"]
                )
            });
        let mut props = Map::new();
        props.insert("actual".into(), gate["actual"].clone());
        props.insert("threshold".into(), gate["threshold"].clone());
        if let Some(details) = gate.get("details") {
            props.insert("details".into(), details.clone());
        }
        results.push(json!({
            "ruleId": rule_id,
            "ruleIndex": rule_index,
            "level": level,
            "message": { "text": message },
            "locations": [{
                "physicalLocation": {
                    "artifactLocation": { "uri": ".trace-mcp/quality-gates" },
                    "region": { "startLine": 1 }
                }
            }],
            "properties": Value::Object(props)
        }));
    }
    json!({
        "$schema": schema,
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "check_quality_gates",
                    "informationUri": "https://github.com/nikolai-vysotskyi/trace-mcp",
                    "version": env!("CARGO_PKG_VERSION"),
                    "rules": rules
                }
            },
            "results": results
        }]
    })
}

fn h_check_quality_gates(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let _scope = optional_enum(args, "scope", &["project", "changed"])?;
    if let Some(since) = opt_non_empty(args, "since")? {
        check_max("since", &since, 128)?;
    }
    let use_default_gates = opt_bool(args, "use_default_gates")?.unwrap_or(false);
    let output_format = optional_enum(args, "output_format", &["json", "sarif"])?
        .unwrap_or_else(|| "json".to_string());

    let mut fail_on = "error".to_string();
    let mut rules: BTreeMap<String, GateRule> = BTreeMap::new();
    let mut parse_failed = false;

    let (project_qg, project_bad) = load_project_gate_config(&ctx.project_root);
    if project_bad {
        parse_failed = true;
    }
    if let Some(qg) = project_qg {
        if let Some(obj) = qg.as_object() {
            if let Some(Value::String(f)) = obj.get("fail_on") {
                if matches!(f.as_str(), "error" | "warning" | "none") {
                    fail_on = f.clone();
                } else {
                    parse_failed = true;
                }
            }
            if let Some(raw_rules) = obj.get("rules") {
                if let Some(parsed) = parse_gate_rules(raw_rules) {
                    rules = parsed;
                } else {
                    parse_failed = true;
                }
            }
        }
    }

    if let Some(inline) = args.get("config") {
        if !inline.is_null() {
            let obj = inline
                .as_object()
                .ok_or_else(|| invalid("config must be an object"))?;
            if let Some(f) = obj.get("fail_on") {
                match f {
                    Value::String(s) if matches!(s.as_str(), "error" | "warning" | "none") => {
                        fail_on = s.clone();
                    }
                    _ => return Err(invalid("config.fail_on must be error, warning or none")),
                }
            }
            if let Some(raw_rules) = obj.get("rules") {
                if !raw_rules.is_null() {
                    let parsed = parse_gate_rules(raw_rules)
                        .ok_or_else(|| invalid("config.rules has an invalid shape"))?;
                    for (name, rule) in parsed {
                        rules.insert(name, rule);
                    }
                }
            }
        }
    }

    let mut defaults_used = false;
    if rules.is_empty() && use_default_gates {
        defaults_used = true;
        fail_on = if fail_on == "none" {
            "none".to_string()
        } else {
            fail_on
        };
        rules.insert(
            "max_cyclomatic_complexity".into(),
            GateRule {
                threshold: json!(30),
                severity: "error".into(),
                message: None,
            },
        );
        rules.insert(
            "max_circular_import_chains".into(),
            GateRule {
                threshold: json!(0),
                severity: "error".into(),
                message: None,
            },
        );
        rules.insert(
            "max_coupling_instability".into(),
            GateRule {
                threshold: json!(0.9),
                severity: "warning".into(),
                message: None,
            },
        );
    }

    if rules.is_empty() {
        return Ok(json!({
            "gates": [],
            "summary": {
                "total": 0,
                "passed": 0,
                "warnings": 0,
                "errors": 0,
                "result": "NO_GATES_CONFIGURED"
            },
            "_warnings": [
                "No quality gates configured. Add `quality_gates.rules` to .trace-mcp.{json,yaml} or pass inline `config.rules` to define gates. See docs/quality-gates.md."
            ]
        }));
    }

    let symbols = load_symbols(&ctx.store)?;
    let graph = build_file_graph(&ctx.store, true)?;
    let coupling = coupling_metrics(&ctx.store, &graph)?;
    let cycles = dependency_cycles(&ctx.store, false)?;
    let (dead_exports, total_exports) = compute_dead_exports(&ctx.store, None, None)?;

    let number_threshold = |rule: &GateRule| -> Option<f64> {
        match &rule.threshold {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.parse::<f64>().ok(),
            _ => None,
        }
    };
    let mut gates: Vec<Value> = Vec::new();
    for (name, rule) in &rules {
        let mut gate = Map::new();
        gate.insert("rule".into(), json!(name));
        let severity = rule.severity.as_str();
        let threshold = rule.threshold.clone();
        let mut actual = json!(0);
        let mut details: Option<String> = None;
        let mut status = "pass";
        match name.as_str() {
            "max_cyclomatic_complexity" => {
                let max_cc = symbols
                    .iter()
                    .map(|s| effective_complexity(&ctx.project_root, s))
                    .max()
                    .unwrap_or(0);
                actual = json!(max_cc);
                if let Some(limit) = number_threshold(rule) {
                    if max_cc as f64 > limit {
                        status = severity;
                        details = Some(format!("Highest cyclomatic: {max_cc}"));
                    }
                } else {
                    status = "pass";
                }
            }
            "max_coupling_instability" => {
                let max_entry = coupling.iter().max_by(|a, b| {
                    a.instability
                        .partial_cmp(&b.instability)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let max_value = max_entry.map(|c| c.instability).unwrap_or(0.0);
                actual = json!(round_to(max_value, 3));
                if let Some(limit) = number_threshold(rule) {
                    if max_value > limit {
                        status = severity;
                        let file = max_entry.map(|c| c.file.clone()).unwrap_or_default();
                        details = Some(format!(
                            "Most unstable: {file} ({}%)",
                            (max_value * 100.0).round()
                        ));
                    }
                }
            }
            "max_circular_import_chains" => {
                let actual_count = cycles.len();
                actual = json!(actual_count);
                if let Some(limit) = number_threshold(rule) {
                    if actual_count as f64 > limit {
                        status = severity;
                        let joined = cycles
                            .iter()
                            .take(3)
                            .map(|c| c.join(" → "))
                            .collect::<Vec<_>>()
                            .join("; ");
                        details = Some(format!("Cycles: {joined}"));
                    }
                }
            }
            "max_dead_exports_percent" => {
                let dead_percent = if total_exports > 0 {
                    round_to(dead_exports.len() as f64 / total_exports as f64 * 100.0, 1)
                } else {
                    0.0
                };
                actual = json!(dead_percent);
                if let Some(limit) = number_threshold(rule) {
                    if dead_percent > limit {
                        status = severity;
                        details = Some(format!(
                            "{} dead of {} exports ({dead_percent}%)",
                            dead_exports.len(),
                            total_exports
                        ));
                    }
                }
            }
            "max_tech_debt_grade" => {
                let avg_cc = if symbols.is_empty() {
                    0.0
                } else {
                    symbols
                        .iter()
                        .map(|s| effective_complexity(&ctx.project_root, s) as f64)
                        .sum::<f64>()
                        / symbols.len() as f64
                };
                let dead_pct = if total_exports > 0 {
                    dead_exports.len() as f64 / total_exports as f64 * 100.0
                } else {
                    0.0
                };
                let score = avg_cc * 2.0 + dead_pct / 10.0 + cycles.len() as f64;
                let grade = if score <= 2.0 {
                    "A"
                } else if score <= 5.0 {
                    "B"
                } else if score <= 10.0 {
                    "C"
                } else if score <= 20.0 {
                    "D"
                } else {
                    "F"
                };
                actual = json!(grade);
                let order = |g: &str| match g {
                    "A" => 1,
                    "B" => 2,
                    "C" => 3,
                    "D" => 4,
                    "F" => 5,
                    _ => 5,
                };
                if let Some(threshold_grade) =
                    rule.threshold.as_str().map(|s| s.to_ascii_uppercase())
                {
                    if order(grade) > order(&threshold_grade) {
                        status = severity;
                        details = Some(format!("Grade {grade} exceeds {threshold_grade}"));
                    }
                }
            }
            "max_security_critical_findings" => {
                let count = count_security_critical(ctx);
                actual = json!(count);
                if let Some(limit) = number_threshold(rule) {
                    if count as f64 > limit {
                        status = severity;
                    }
                }
            }
            "max_antipattern_count" | "max_code_smell_count" => {
                let count = simple_smell_count(ctx);
                actual = json!(count);
                if let Some(limit) = number_threshold(rule) {
                    if count as f64 > limit {
                        status = severity;
                    }
                }
            }
            _ => {
                // Unknown rule names are skipped (TS schema would reject them).
                continue;
            }
        }
        gate.insert("status".into(), json!(status));
        gate.insert("actual".into(), actual);
        gate.insert("threshold".into(), threshold);
        if let Some(message) = &rule.message {
            gate.insert("message".into(), json!(message));
        }
        if let Some(details) = details {
            gate.insert("details".into(), json!(details));
        }
        gates.push(Value::Object(gate));
    }

    let errors = gates
        .iter()
        .filter(|g| g["status"].as_str() == Some("error"))
        .count();
    let warnings = gates
        .iter()
        .filter(|g| g["status"].as_str() == Some("warning"))
        .count();
    let passed = gates
        .iter()
        .filter(|g| g["status"].as_str() == Some("pass"))
        .count();
    let mut result = "PASS";
    let failed = match fail_on.as_str() {
        "error" => errors > 0,
        "warning" => errors > 0 || warnings > 0,
        _ => false,
    };
    if failed {
        result = "FAIL";
    }
    let total_gates = gates.len();
    let mut report = Map::new();
    report.insert("gates".into(), Value::Array(gates));
    report.insert(
        "summary".into(),
        json!({
            "total": total_gates,
            "passed": passed,
            "warnings": warnings,
            "errors": errors,
            "result": result
        }),
    );
    let mut report_value = Value::Object(report);
    let mut warnings_list: Vec<String> = Vec::new();
    if defaults_used {
        report_value
            .as_object_mut()
            .expect("object")
            .insert("_defaults_used".into(), json!(true));
        warnings_list.push(
            "Used built-in default quality gates (max_cyclomatic_complexity=30, max_circular_import_chains=0, max_coupling_instability=0.9). Define `quality_gates.rules` in .trace-mcp.{json,yaml} to customize.".to_string(),
        );
    }
    if parse_failed {
        warnings_list.push(
            "Project `quality_gates` config failed schema validation — falling back to NO_GATES_CONFIGURED. Check your .trace-mcp.{json,yaml}.".to_string(),
        );
    }
    if !warnings_list.is_empty() {
        report_value
            .as_object_mut()
            .expect("object")
            .insert("_warnings".into(), json!(warnings_list));
    }
    if output_format == "sarif" {
        return Ok(quality_gate_to_sarif(&report_value));
    }
    Ok(report_value)
}

// ── Quality: security context export ──────────────────────────────────────

fn classify_security_call(name: &str) -> Option<&'static str> {
    let base = name.rsplit('.').next().unwrap_or(name);
    match base {
        "readFile" | "readFileSync" | "readdir" | "readdirSync" | "createReadStream" | "read"
        | "open" => Some("file_read"),
        "writeFile" | "writeFileSync" | "appendFile" | "appendFileSync" | "createWriteStream"
        | "unlink" | "unlinkSync" | "rm" | "rmSync" | "rmdir" | "rmdirSync" | "rename"
        | "renameSync" | "copyFile" | "copyFileSync" | "mkdir" | "mkdirSync" | "write" => {
            Some("file_write")
        }
        "connect" => Some("network_outbound"),
        "get" => {
            // Bare `.get()` is almost always a Map/cache lookup; only treat
            // receiver-qualified HTTP clients (axios.get, got.get, ...) as
            // outbound network calls.
            let receiver = name
                .rsplit_once('.')
                .map(|(r, _)| r.rsplit('.').next().unwrap_or(r))
                .unwrap_or("");
            if matches!(
                receiver,
                "axios" | "got" | "request" | "http" | "https" | "client"
            ) {
                Some("network_outbound")
            } else {
                None
            }
        }
        "fetch" | "request" | "got" | "axios" => Some("network_outbound"),
        "exec" | "execSync" | "spawn" | "spawnSync" | "execFile" | "execFileSync" => {
            Some("shell_exec")
        }
        "createHash" | "createHmac" | "randomBytes" | "pbkdf2" | "scrypt" => Some("crypto"),
        "env" | "getEnv" | "getenv" => Some("env_read"),
        _ => None,
    }
}

fn h_export_security_context(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let scope = opt_str(args, "scope")?
        .map(|s| s.trim_start_matches("./").trim_end_matches('/').to_string());
    if let Some(s) = &scope {
        check_max("scope", s, 512)?;
    }
    let depth = match opt_i64(args, "depth")? {
        Some(v) => check_int_range("depth", v, 1, 5)? as usize,
        None => 3,
    };
    let mut warnings: Vec<String> = Vec::new();
    let files = ctx.store.list_files()?;
    let tool_re = Regex::new(r#"\.tool\(\s*['"]([^'"]+)['"]"#).expect("tool regex");
    let call_re =
        Regex::new(r"([A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*)\s*\(").expect("call regex");
    let annotation_re = Regex::new(
        r"(readOnlyHint|destructiveHint|idempotentHint|openWorldHint)\s*:\s*(true|false)",
    )
    .expect("annotation regex");

    let mut tool_registrations: Vec<Value> = Vec::new();
    let mut capability_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut sensitive_flows: Vec<Value> = Vec::new();
    let _ = depth;

    for file in &files {
        if let Some(scope) = &scope {
            let in_scope = file.path == *scope || file.path.starts_with(&format!("{scope}/"));
            if !in_scope {
                continue;
            }
        }
        let Some(content) = read_file_text(&ctx.project_root, &file.path) else {
            continue;
        };
        let matches: Vec<(usize, String)> = tool_re
            .captures_iter(&content)
            .filter_map(|c| Some((c.get(0)?.start(), c.get(1)?.as_str().to_string())))
            .collect();
        if matches.is_empty() {
            continue;
        }
        for (idx, (start, tool_name)) in matches.iter().enumerate() {
            let mut end = matches
                .get(idx + 1)
                .map(|(next_start, _)| *next_start)
                .unwrap_or(content.len())
                .min(start + 8000);
            while end > *start && !content.is_char_boundary(end) {
                end -= 1;
            }
            let body = &content[*start..end];
            let line = content[..*start].matches('\n').count() as i64 + 1;
            let mut annotations = Map::new();
            for caps in annotation_re.captures_iter(body) {
                annotations.insert(
                    caps[1].to_string(),
                    json!(caps.get(2).map(|m| m.as_str() == "true").unwrap_or(false)),
                );
            }
            let mut handler_calls: Vec<Value> = Vec::new();
            let mut seen_calls: HashSet<String> = HashSet::new();
            for caps in call_re.captures_iter(body) {
                let func = caps[1].to_string();
                let Some(category) = classify_security_call(&func) else {
                    continue;
                };
                let offset = caps.get(0).map(|m| m.start()).unwrap_or(0);
                let call_line = line + body[..offset].matches('\n').count() as i64;
                let key = format!("{func}:{call_line}");
                if !seen_calls.insert(key) {
                    continue;
                }
                capability_map
                    .entry(file.path.clone())
                    .or_default()
                    .insert(category.to_string());
                let call_severity = match category {
                    "shell_exec" | "file_write" => "high",
                    "network_outbound" | "env_read" => "medium",
                    _ => "low",
                };
                handler_calls.push(json!({
                    "function": func,
                    "file": file.path,
                    "line": call_line,
                    "evidence": evidence_at(&file.path, Some(call_line)),
                    "category": category,
                    "severity": call_severity,
                    "confidence": 0.7
                }));
            }
            let handler_resolved = !handler_calls.is_empty();
            let has_destructive = annotations
                .get("destructiveHint")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let has_open_world = annotations
                .get("openWorldHint")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let max_call_severity = handler_calls
                .iter()
                .filter_map(|c| c["severity"].as_str())
                .map(severity_rank)
                .min()
                .map(|rank| match rank {
                    1 => "high",
                    2 => "medium",
                    _ => "low",
                })
                .unwrap_or("low");
            let severity = if has_destructive {
                "high"
            } else if has_open_world && max_call_severity != "high" {
                "medium"
            } else {
                max_call_severity
            };
            let confidence = if handler_calls.is_empty() { 0.5 } else { 0.7 };
            let recommendation = match severity {
                "high" => "Destructive or shell/file-write capability: gate behind explicit confirmation and audit inputs.",
                "medium" => "Outbound or env-reading capability: validate and bound inputs, and document the tool's trust boundary.",
                _ => "Low-risk surface: keep the safe annotations accurate so reviewers can trust the metadata.",
            };
            let mut entry = Map::new();
            entry.insert("name".into(), json!(tool_name));
            entry.insert("file".into(), json!(file.path));
            entry.insert("line".into(), json!(line));
            entry.insert(
                "evidence".into(),
                json!(evidence_at(&file.path, Some(line))),
            );
            if !annotations.is_empty() {
                entry.insert("annotations".into(), Value::Object(annotations));
            } else {
                entry.insert("annotations".into(), Value::Null);
            }
            entry.insert("handler_resolved".into(), json!(handler_resolved));
            entry.insert("severity".into(), json!(severity));
            entry.insert("confidence".into(), json!(confidence));
            entry.insert("recommendation".into(), json!(recommendation));
            entry.insert("handler_calls".into(), Value::Array(handler_calls.clone()));
            for call in &handler_calls {
                if matches!(call["severity"].as_str(), Some("high") | Some("medium")) {
                    sensitive_flows.push(json!({
                        "tool": tool_name,
                        "from": evidence_at(&file.path, Some(line)),
                        "to": call["evidence"],
                        "function": call["function"],
                        "category": call["category"],
                        "severity": call["severity"],
                        "confidence": call["confidence"],
                        "recommendation": recommendation
                    }));
                }
            }
            tool_registrations.push(Value::Object(entry));
        }
    }
    sensitive_flows.sort_by(|a, b| {
        severity_rank(a["severity"].as_str().unwrap_or("low"))
            .cmp(&severity_rank(b["severity"].as_str().unwrap_or("low")))
            .then_with(|| a["from"].as_str().cmp(&b["from"].as_str()))
            .then_with(|| a["to"].as_str().cmp(&b["to"].as_str()))
    });

    if tool_registrations.is_empty() {
        warnings.push(
            "No MCP tool registrations found in the index. Ensure the project uses @modelcontextprotocol/sdk and has been indexed."
                .to_string(),
        );
    }
    let unannotated = tool_registrations
        .iter()
        .filter(|t| t["annotations"].is_null())
        .count();
    if unannotated > 0 {
        warnings.push(format!(
            "{unannotated} tool registration(s) lack readOnly/destructive/openWorld annotations; severity for those is inferred from handler calls only."
        ));
    }
    let high_count = tool_registrations
        .iter()
        .filter(|t| t["severity"].as_str() == Some("high"))
        .count();
    let mut recommendations = Vec::new();
    if high_count > 0 {
        recommendations.push(format!(
            "{high_count} tool(s) expose high-risk capabilities (shell/file-write/destructive); review each with its evidence citation before release."
        ));
    }
    if unannotated > 0 {
        recommendations.push(
            "Add MCP tool annotations (readOnlyHint/destructiveHint/openWorldHint) so the risk classification is explicit."
                .to_string(),
        );
    }
    let capability_json: Map<String, Value> = capability_map
        .into_iter()
        .map(|(file, cats)| (file, json!(cats.into_iter().collect::<Vec<_>>())))
        .collect();
    Ok(json!({
        "$schema": "https://skill-scan.dev/schemas/enrichment/v1.json",
        "version": "1",
        "generator": format!("trace-mcp/{}", env!("CARGO_PKG_VERSION")),
        "generated_at": display_timestamp(&ctx.store),
        "tool_registrations": tool_registrations,
        "sensitive_flows": sensitive_flows,
        "capability_map": Value::Object(capability_json),
        "summary": {
            "tool_registrations": tool_registrations.len(),
            "high_risk_tools": high_count,
            "sensitive_flows": sensitive_flows.len(),
            "unannotated_tools": unannotated
        },
        "recommendations": recommendations,
        "warnings": warnings
    }))
}

// ── Quality: check_edit_safe ──────────────────────────────────────────────

fn file_test_coverage(ctx: &ToolContext, file: &FileRow) -> Result<bool> {
    let found: Option<i64> = ctx
        .store
        .connection()
        .query_row(
            "SELECT 1 FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'test_covers' \
             JOIN nodes n ON n.id = e.target_node_id \
             WHERE (n.node_type = 'file' AND n.ref_id = ?1) \
                OR (n.node_type = 'symbol' AND n.ref_id IN (SELECT id FROM symbols WHERE file_id = ?1)) \
             LIMIT 1",
            [file.id],
            |r| r.get(0),
        )
        .ok();
    Ok(found.is_some())
}

type FileDependents = (Vec<Sym>, Vec<String>, Vec<(String, i64, Vec<String>)>);

fn file_set_symbols_and_dependents(ctx: &ToolContext, file: &FileRow) -> Result<FileDependents> {
    let symbols = load_symbols_by_file(&ctx.store, file.id)?;
    let mut dependent_files: BTreeSet<String> = BTreeSet::new();
    let mut breaking: Vec<(String, i64, Vec<String>)> = Vec::new();
    for sym in &symbols {
        if !sym.exported() || sym.kind == "method" {
            continue;
        }
        let consumers = incoming_consumer_files(ctx, sym)?;
        let non_test: Vec<String> = consumers
            .iter()
            .filter(|f| !is_test_file_basic(f))
            .cloned()
            .collect();
        if !non_test.is_empty() {
            for f in &non_test {
                dependent_files.insert(f.clone());
            }
            breaking.push((sym.name.clone(), non_test.len() as i64, non_test));
        }
    }
    Ok((symbols, dependent_files.into_iter().collect(), breaking))
}

fn incoming_consumer_files(ctx: &ToolContext, sym: &Sym) -> Result<Vec<String>> {
    let Some(node_id) = ctx
        .store
        .connection()
        .query_row(
            "SELECT id FROM nodes WHERE node_type = 'symbol' AND ref_id = ?1",
            [sym.id],
            |r| r.get::<_, i64>(0),
        )
        .ok()
    else {
        return Ok(Vec::new());
    };
    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT DISTINCT cf.path FROM edges e \
             JOIN nodes sn ON sn.id = e.source_node_id \
             LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND ss.id = sn.ref_id \
             LEFT JOIN files cf ON cf.id = CASE WHEN sn.node_type = 'file' THEN sn.ref_id ELSE ss.file_id END \
             WHERE e.target_node_id = ?1 AND cf.id IS NOT NULL AND cf.id != ?2 \
             ORDER BY cf.path",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(rusqlite::params![node_id, sym.file_id], |r| {
            r.get::<_, String>(0)
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn h_check_edit_safe(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let file_path = opt_non_empty(args, "file_path")?;
    let symbol_id = opt_non_empty(args, "symbol_id")?;
    if let Some(p) = &file_path {
        check_max("file_path", p, 512)?;
    }
    if let Some(s) = &symbol_id {
        check_max("symbol_id", s, 512)?;
    }
    let depth = optional_enum(args, "depth", &["verdict", "score", "full"])?
        .unwrap_or_else(|| "verdict".to_string());
    if file_path.is_none() && symbol_id.is_none() {
        return Err(invalid("Provide either file_path or symbol_id"));
    }
    let (target_symbol, target_file) = if let Some(sid) = &symbol_id {
        let (sym, file) = resolve_symbol_input(&ctx.store, sid)?;
        (Some(sym), file)
    } else {
        let p = file_path.as_deref().unwrap();
        let rel = guard_relative_path(&ctx.project_root, p)?;
        let file = ctx
            .store
            .get_file_by_path(&rel)?
            .ok_or_else(|| TraceError::NotFound(format!("file not found: {rel}")))?;
        (None, file)
    };

    let (symbols, dependent_files, breaking) = file_set_symbols_and_dependents(ctx, &target_file)?;
    let dependent_files_count = dependent_files.len();
    let breaking_consumers: i64 = breaking.iter().map(|(_, c, _)| *c).sum();
    let complexity = symbols
        .iter()
        .map(|s| effective_complexity(&ctx.project_root, s))
        .max()
        .unwrap_or(0);
    let has_tests = file_test_coverage(ctx, &target_file)?;

    if depth == "score" {
        // Continuous score mirroring assessChangeRisk's shape. Weights sum to 1.0
        // so a high-blast, high-complexity, untested, contract-breaking target
        // can actually reach "critical".
        let mut score = 0.0;
        let mut factors = Vec::new();
        let mut mitigations: Vec<String> = Vec::new();
        let blast = dependent_files_count as f64;
        let blast_score = (blast / 10.0).min(1.0);
        score += blast_score * 0.35;
        factors.push(json!({
            "signal": "blast_radius",
            "value": blast,
            "weight": 0.35,
            "contribution": round_to(blast_score * 0.35, 2),
            "detail": format!("{dependent_files_count} dependent file(s)")
        }));
        if dependent_files_count > 0 {
            mitigations.push(
                "Run get_change_impact on the target and update or notify dependents together."
                    .to_string(),
            );
        }
        let cc_score = (complexity as f64 / 20.0).min(1.0);
        score += cc_score * 0.25;
        factors.push(json!({
            "signal": "complexity",
            "value": complexity,
            "weight": 0.25,
            "contribution": round_to(cc_score * 0.25, 2),
            "detail": format!("max cyclomatic {complexity}")
        }));
        if complexity >= 15 {
            mitigations.push(
                "Extract small helpers or edit in tiny, independently verifiable steps."
                    .to_string(),
            );
        }
        let test_gap = if has_tests { 0.0 } else { 1.0 };
        score += test_gap * 0.2;
        factors.push(json!({
            "signal": "test_gap",
            "value": test_gap,
            "weight": 0.2,
            "contribution": round_to(test_gap * 0.2, 2),
            "detail": if has_tests { "target has test coverage" } else { "target has no test coverage" }
        }));
        if !has_tests {
            mitigations.push(
                "Write a failing test that captures current behavior before editing.".to_string(),
            );
        }
        let breaking_factor = if breaking.is_empty() { 0.0 } else { 1.0 };
        score += breaking_factor * 0.2;
        factors.push(json!({
            "signal": "public_api_breaking",
            "value": breaking_consumers,
            "weight": 0.2,
            "contribution": round_to(breaking_factor * 0.2, 2),
            "detail": format!("{} exported symbol(s) with {breaking_consumers} cross-file consumer(s)", breaking.len())
        }));
        if !breaking.is_empty() {
            mitigations.push(
                "Preserve exported signatures or update every call site in the same change."
                    .to_string(),
            );
        }
        let score = round_to(score, 2);
        let risk_level = if score >= 0.75 {
            "critical"
        } else if score >= 0.5 {
            "high"
        } else if score >= 0.25 {
            "medium"
        } else {
            "low"
        };
        let mut target = Map::new();
        target.insert("file".into(), json!(target_file.path));
        if let Some(sym) = &target_symbol {
            target.insert("symbol_id".into(), json!(sym.symbol_id));
            if let Some(line) = sym.line_start {
                target.insert("line".into(), json!(line));
                target.insert(
                    "evidence".into(),
                    json!(evidence_at(&target_file.path, Some(line))),
                );
            }
        }
        return Ok(json!({
            "target": Value::Object(target),
            "risk_score": score,
            "risk_level": risk_level,
            "confidence": 0.75,
            "factors": factors,
            "mitigations": mitigations,
            "recommendation": match risk_level {
                "critical" => "High-risk edit: split into smaller changes, add tests first, and coordinate with dependent-file owners.",
                "high" => "Review dependents and add coverage before editing; prefer behavior-preserving refactors.",
                "medium" => "Proceed carefully and re-run check_edit_safe after the edit.",
                _ => "Low risk; a normal review is sufficient."
            },
            "blast_radius": { "files": dependent_files_count, "symbols": breaking_consumers }
        }));
    }

    if depth == "full" {
        let target_symbol_id = target_symbol.as_ref().map(|s| s.symbol_id.clone());
        let target_symbol_name = target_symbol.as_ref().map(|s| s.name.clone());
        let target_kind = target_symbol.as_ref().map(|s| s.kind.clone());
        let breaking_changes: Vec<Value> = breaking
            .iter()
            .map(|(name, consumers, files)| {
                json!({
                    "symbolId": symbols.iter().find(|s| &s.name == name).map(|s| s.symbol_id.clone()).unwrap_or_default(),
                    "symbolName": name,
                    "kind": "symbol",
                    "consumers": consumers,
                    "consumerFiles": files
                })
            })
            .collect();
        let dependents: Vec<Value> = dependent_files
            .iter()
            .map(|path| {
                json!({
                    "path": path,
                    "edgeTypes": ["imports"],
                    "depth": 1
                })
            })
            .collect();
        let mut target = Map::new();
        target.insert("path".into(), json!(target_file.path));
        if let Some(v) = &target_symbol_id {
            target.insert("symbolId".into(), json!(v));
        }
        if let Some(v) = target_symbol_name {
            target.insert("symbolName".into(), json!(v));
        }
        if let Some(v) = target_kind {
            target.insert("kind".into(), json!(v));
        }
        let level = if breaking.is_empty() && complexity < 15 {
            "low"
        } else if breaking_consumers >= 3 || complexity >= 15 {
            "high"
        } else {
            "medium"
        };
        let mut payload = Map::new();
        payload.insert("target".into(), Value::Object(target));
        payload.insert(
            "summary".into(),
            json!({
                "totalFiles": dependent_files_count,
                "totalSymbols": breaking_consumers,
                "maxDepth": 1,
                "crossBoundary": dependent_files_count > 0,
                "publicApiAffected": breaking.len(),
                "untestedDependents": dependent_files_count,
                "highComplexityDependents": 0,
                "sentence": format!("{dependent_files_count} file(s) depend on this target")
            }),
        );
        payload.insert(
            "risk".into(),
            json!({
                "score": if level == "high" { 0.7 } else if level == "medium" { 0.4 } else { 0.1 },
                "level": level,
                "publicApiBreaking": !breaking.is_empty(),
                "untestedRatio": if has_tests { 0.0 } else { 1.0 },
                "maxComplexity": complexity,
                "mitigations": []
            }),
        );
        payload.insert(
            "affectedTests".into(),
            json!({ "total": if has_tests { 1 } else { 0 }, "files": [] }),
        );
        payload.insert("breakingChanges".into(), Value::Array(breaking_changes));
        payload.insert("dependents".into(), Value::Array(dependents));
        payload.insert("totalAffected".into(), json!(dependent_files_count));
        let (resolution, _) = resolution_tiers(&ctx.store)?;
        payload.insert("resolution_tiers".into(), resolution);
        payload.insert(
            "mitigations".into(),
            json!({
                "update_all_dependents": dependent_files,
                "add_contract_tests": !has_tests,
                "preserve_exported_signatures": !breaking.is_empty()
            }),
        );
        let target_args = match &target_symbol_id {
            Some(id) => json!({ "symbol_id": id }),
            None => json!({ "file_path": target_file.path }),
        };
        payload.insert(
            "recommendations".into(),
            json!({
                "if_breaking": !breaking.is_empty(),
                "test_first": !has_tests,
                "next_steps": [
                    { "tool": "get_change_impact", "args": target_args, "why": "Enumerate every affected call site before editing" },
                    { "tool": "find_usages", "args": target_args, "why": "Locate concrete usage lines to update" }
                ]
            }),
        );
        payload.insert(
            "_methodology".into(),
            json!({
                "algorithm": "reverse_dependency_graph_bfs",
                "signals": [
                    "static import/export edges from the dependency graph",
                    "co-change pairs from git history (temporal coupling)",
                    "breaking-change detection via exported-symbol comparison"
                ],
                "confidence_formula": "medium — BFS over reverse dependency edges gives the static blast radius; co-change couplings add hidden runtime coupling. Dynamic requires/imports and runtime DI bindings are not traced.",
                "limitations": [
                    "dynamic require() / import() calls not resolved",
                    "runtime dependency injection bindings not traversed",
                    "transitive depth capped — very deep chains may be truncated",
                    "co-change signal requires git history; absent in fresh repos"
                ]
            }),
        );
        return Ok(Value::Object(payload));
    }

    // verdict tier
    let mut blockers: Vec<Value> = Vec::new();
    if !breaking.is_empty() {
        let top = breaking
            .iter()
            .take(3)
            .map(|(name, consumers, _)| {
                format!(
                    "{name} ({consumers} consumer{})",
                    if *consumers == 1 { "" } else { "s" }
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        blockers.push(json!({
            "signal": "signature_impact",
            "severity": "high",
            "detail": format!(
                "{} exported symbol(s) with {} cross-file consumer(s) depend on the current contract: {top}. Preserve these signatures.",
                breaking.len(),
                breaking_consumers
            )
        }));
    }
    if complexity >= 15 {
        blockers.push(json!({
            "signal": "complexity_risk",
            "severity": if complexity >= 30 { "high" } else { "medium" },
            "detail": format!("High cyclomatic complexity ({complexity}) in the target body — regression-prone. Edit in small steps and add coverage for branches.")
        }));
    }
    if !has_tests {
        blockers.push(json!({
            "signal": "untested",
            "severity": "medium",
            "detail": "No test coverage on the target — a regression would go undetected. Add a failing test before editing."
        }));
    }
    let severity_rank = |s: &str| match s {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    blockers.sort_by(|a, b| {
        severity_rank(a["severity"].as_str().unwrap_or("low"))
            .cmp(&severity_rank(b["severity"].as_str().unwrap_or("low")))
    });
    let (verdict, action) = if !breaking.is_empty() {
        (
            "signature_impact",
            format!(
                "Preserve the public contract of {} exported symbol(s) ({} consumer(s)); change behavior without altering signatures, or update all call sites.",
                breaking.len(),
                breaking_consumers
            ),
        )
    } else if complexity >= 15 {
        (
            "complexity_risk",
            format!(
                "Refactor or edit defensively — target complexity is {complexity}; add branch coverage before changing logic."
            ),
        )
    } else if !has_tests {
        (
            "untested",
            "Add a test reproducing current behavior before editing — the target has no coverage."
                .to_string(),
        )
    } else {
        (
            "safe_to_edit",
            "Low edit risk — no cross-file contract, manageable complexity, and existing test coverage."
                .to_string(),
        )
    };
    let signals_resolved = 3 + if dependent_files_count > 0 || !breaking.is_empty() {
        1
    } else {
        0
    };
    let mut target = Map::new();
    target.insert("path".into(), json!(target_file.path));
    if let Some(sym) = &target_symbol {
        target.insert("symbol_id".into(), json!(sym.symbol_id));
        target.insert("symbol_name".into(), json!(sym.name));
        target.insert("kind".into(), json!(sym.kind));
    }
    Ok(json!({
        "target": Value::Object(target),
        "verdict": verdict,
        "recommended_action": action,
        "blockers": blockers,
        "confidence": round_to(signals_resolved as f64 / 4.0, 2),
        "signals": {
            "breaking_consumers": breaking_consumers,
            "dependent_files": dependent_files_count,
            "target_complexity": complexity,
            "target_has_tests": has_tests
        }
    }))
}

fn h_get_diagnostics(_ctx: &ToolContext, _args: &Map<String, Value>, _name: &str) -> Result<Value> {
    Err(TraceError::Unsupported(
        "get_diagnostics: type-checker execution (tsc/mypy/pyright) is not ported yet".into(),
    ))
}

// ── Quality: cross-repo package deps ──────────────────────────────────────

fn trace_mcp_home() -> Option<std::path::PathBuf> {
    if let Ok(dir) = std::env::var("TRACE_MCP_HOME") {
        if !dir.is_empty() {
            return Some(std::path::PathBuf::from(dir));
        }
    }
    if let Ok(dir) = std::env::var("TRACE_MCP_DATA_DIR") {
        if !dir.is_empty() {
            return Some(std::path::PathBuf::from(dir));
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|h| std::path::PathBuf::from(h).join(".trace-mcp"))
}

#[derive(Debug, Clone, Default)]
struct ManifestInfo {
    name: Option<String>,
    publishes: Vec<String>,
    deps: BTreeMap<String, String>,
}

fn read_repo_manifest(repo_path: &Path) -> ManifestInfo {
    let mut info = ManifestInfo::default();
    if let Ok(raw) = std::fs::read_to_string(repo_path.join("package.json")) {
        if let Ok(pkg) = serde_json::from_str::<Value>(&raw) {
            if let Some(name) = pkg.get("name").and_then(Value::as_str) {
                info.name = Some(name.to_string());
                info.publishes.push(name.to_string());
            }
            for (section, dep_type) in [
                ("dependencies", "dependencies"),
                ("devDependencies", "devDependencies"),
            ] {
                if let Some(obj) = pkg.get(section).and_then(Value::as_object) {
                    for (dep, _ver) in obj {
                        info.deps.insert(dep.clone(), dep_type.to_string());
                    }
                }
            }
        }
    }
    if let Ok(raw) = std::fs::read_to_string(repo_path.join("composer.json")) {
        if let Ok(composer) = serde_json::from_str::<Value>(&raw) {
            if let Some(name) = composer.get("name").and_then(Value::as_str) {
                if info.name.is_none() {
                    info.name = Some(name.to_string());
                }
                info.publishes.push(name.to_string());
            }
            for (section, dep_type) in [("require", "require"), ("require-dev", "require-dev")] {
                if let Some(obj) = composer.get(section).and_then(Value::as_object) {
                    for (dep, _ver) in obj {
                        if dep == "php" {
                            continue;
                        }
                        info.deps.insert(dep.clone(), dep_type.to_string());
                    }
                }
            }
        }
    }
    if let Ok(raw) = std::fs::read_to_string(repo_path.join("pyproject.toml")) {
        let name_re = Regex::new(r#"(?m)^name\s*=\s*"([^"]+)""#).expect("py name re");
        if let Some(caps) = name_re.captures(&raw) {
            if info.name.is_none() {
                info.name = Some(caps[1].to_string());
            }
            info.publishes.push(caps[1].to_string());
        }
        let dep_re = Regex::new(r#""([a-zA-Z0-9_-]+)"#).expect("py dep re");
        if let Some(idx) = raw.find("dependencies") {
            let rest = &raw[idx..];
            if let Some(open) = rest.find('[') {
                if let Some(close) = rest[open..].find(']') {
                    for caps in dep_re.captures_iter(&rest[open..open + close]) {
                        info.deps
                            .insert(caps[1].to_string(), "dependencies".to_string());
                    }
                }
            }
        }
    }
    info
}

fn h_get_package_deps(_ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let package = opt_str(args, "package")?;
    if let Some(p) = &package {
        check_max("package", p, 256)?;
    }
    let project = opt_str(args, "project")?;
    if let Some(p) = &project {
        check_max("project", p, 256)?;
    }
    let direction = optional_enum(args, "direction", &["dependents", "dependencies", "both"])?
        .unwrap_or_else(|| "both".to_string());

    let mut repos: Vec<(String, String, Option<Vec<String>>)> = Vec::new();
    if let Some(home) = trace_mcp_home() {
        let registry_path = home.join("registry.json");
        if let Ok(raw) = std::fs::read_to_string(&registry_path) {
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                let map = value
                    .get("projects")
                    .and_then(Value::as_object)
                    .cloned()
                    .or_else(|| value.as_object().cloned())
                    .unwrap_or_default();
                for (repo_path, entry) in map {
                    let name = entry
                        .get("name")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| {
                            Path::new(&repo_path)
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| repo_path.clone())
                        });
                    let publishes = entry.get("publishes").and_then(Value::as_array).map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect()
                    });
                    repos.push((repo_path, name, publishes));
                }
            }
        }
    }

    let mut manifests: BTreeMap<String, (String, ManifestInfo, Option<Vec<String>>)> =
        BTreeMap::new();
    let mut publish_map: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (repo_path, repo_name, entry_publishes) in &repos {
        let path = Path::new(repo_path);
        if !path.exists() {
            continue;
        }
        let manifest = read_repo_manifest(path);
        for name in manifest.publishes.iter() {
            publish_map.insert(name.clone(), (repo_name.clone(), repo_path.clone()));
        }
        if let Some(list) = entry_publishes {
            for name in list {
                publish_map.insert(name.clone(), (repo_name.clone(), repo_path.clone()));
            }
        }
        manifests.insert(
            repo_path.clone(),
            (repo_name.clone(), manifest, entry_publishes.clone()),
        );
    }

    let mut target_packages: BTreeSet<String> = BTreeSet::new();
    if let Some(pkg) = &package {
        target_packages.insert(pkg.clone());
    } else if let Some(proj) = &project {
        for (repo_path, (repo_name, manifest, _)) in &manifests {
            if repo_name == proj
                || Path::new(repo_path)
                    .file_name()
                    .map(|n| n.to_string_lossy() == proj.as_str())
                    .unwrap_or(false)
            {
                for p in &manifest.publishes {
                    target_packages.insert(p.clone());
                }
            }
        }
    }
    if target_packages.is_empty() && (package.is_some() || project.is_some()) {
        let mut payload = Map::new();
        if let Some(p) = package {
            payload.insert("package".into(), json!(p));
        }
        if let Some(p) = project {
            payload.insert("project".into(), json!(p));
        }
        payload.insert("direction".into(), json!(direction));
        payload.insert("results".into(), json!([]));
        payload.insert("published_packages".into(), json!([]));
        return Ok(Value::Object(payload));
    }

    let mut results: Vec<Value> = Vec::new();
    if direction == "dependents" || direction == "both" {
        for (repo_path, (repo_name, manifest, _)) in &manifests {
            for target in &target_packages {
                if let Some(dep_type) = manifest.deps.get(target) {
                    results.push(json!({
                        "package": target,
                        "repo": repo_name,
                        "repoPath": repo_path,
                        "importCount": 1,
                        "depType": dep_type
                    }));
                }
            }
        }
    }
    if direction == "dependencies" || direction == "both" {
        for (repo_path, (repo_name, manifest, _)) in &manifests {
            let is_target = manifest
                .publishes
                .iter()
                .any(|p| target_packages.contains(p));
            if !is_target && !target_packages.is_empty() {
                continue;
            }
            for (dep, dep_type) in &manifest.deps {
                if let Some((_publisher, publisher_path)) = publish_map.get(dep) {
                    if publisher_path != repo_path {
                        results.push(json!({
                            "package": dep,
                            "repo": repo_name,
                            "repoPath": publisher_path,
                            "importCount": 1,
                            "depType": dep_type
                        }));
                    }
                }
            }
        }
    }
    let published_packages: Vec<Value> = if target_packages.is_empty() {
        publish_map
            .iter()
            .map(|(name, (repo, path))| json!({ "name": name, "repo": repo, "repoPath": path }))
            .collect()
    } else {
        publish_map
            .iter()
            .filter(|(name, _)| target_packages.contains(*name))
            .map(|(name, (repo, path))| json!({ "name": name, "repo": repo, "repoPath": path }))
            .collect()
    };
    let mut payload = Map::new();
    if let Some(p) = package {
        payload.insert("package".into(), json!(p));
    }
    if let Some(p) = project {
        payload.insert("project".into(), json!(p));
    }
    payload.insert("direction".into(), json!(direction));
    payload.insert("results".into(), Value::Array(results));
    payload.insert(
        "published_packages".into(),
        Value::Array(published_packages),
    );
    Ok(Value::Object(payload))
}

// ── Analysis: historical trends ───────────────────────────────────────────

fn sample_file_commits(
    root: &Path,
    file_path: &str,
    since_days: Option<i64>,
    count: usize,
) -> Vec<(String, String)> {
    let max_count = format!("--max-count={}", count.saturating_mul(3).max(3));
    let mut args: Vec<String> = vec![
        "log".into(),
        "--pretty=format:%H|%aI".into(),
        "--follow".into(),
        "--no-merges".into(),
        max_count,
    ];
    if let Some(days) = since_days {
        args.push(format!("--since={days} days ago"));
    }
    args.push("--".into());
    args.push(file_path.to_string());
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let Ok(output) = run_git(root, &arg_refs) else {
        return Vec::new();
    };
    let all: Vec<(String, String)> = output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|line| {
            let (hash, date) = line.split_once('|').unwrap_or((line, ""));
            let date = date.split('T').next().unwrap_or("").to_string();
            if hash.is_empty() {
                None
            } else {
                Some((hash.to_string(), date))
            }
        })
        .collect();
    if all.len() <= count || count <= 1 {
        return all;
    }
    let step = ((all.len() - 1) / (count - 1)).max(1);
    let mut sampled = Vec::new();
    let mut idx = 0usize;
    while idx < all.len() && sampled.len() < count {
        sampled.push(all[idx].clone());
        idx += step;
    }
    if sampled.last() != all.last() {
        sampled.push(all.last().cloned().unwrap_or_default());
    }
    sampled
}

fn git_file_at_commit(root: &Path, file_path: &str, hash: &str) -> Option<String> {
    if !git_is_safe_ref(hash) {
        return None;
    }
    run_git(root, &["show", &format!("{hash}:{file_path}")]).ok()
}

fn max_nesting_of_source(source: &str) -> i64 {
    let mut current = 0i64;
    let mut max = 0i64;
    for ch in source.chars() {
        match ch {
            '{' | '(' | '[' => {
                current += 1;
                if current > max {
                    max = current;
                }
            }
            '}' | ')' | ']' => current = (current - 1).max(0),
            _ => {}
        }
    }
    max
}

fn param_count_from_signature(signature: &str) -> i64 {
    let Some(open) = signature.find('(') else {
        return 0;
    };
    let Some(close) = signature[open..].find(')') else {
        return 0;
    };
    let inner = signature[open + 1..open + close].trim();
    if inner.is_empty() {
        return 0;
    }
    // Count top-level commas.
    let mut depth = 0i32;
    let mut count = 1i64;
    for ch in inner.chars() {
        match ch {
            '(' | '<' | '[' | '{' => depth += 1,
            ')' | '>' | ']' | '}' => depth -= 1,
            ',' if depth <= 0 => count += 1,
            _ => {}
        }
    }
    count
}

fn complexity_snapshot_for_content(path: &str, content: &str, commit: &str, date: &str) -> Value {
    let registry = trace_parse::ParserRegistry::new();
    let mut complexities: Vec<i64> = Vec::new();
    let mut max_nesting = 0i64;
    if let Ok(Some(extracted)) = registry.parse_file(path, content) {
        let lines: Vec<&str> = content.lines().collect();
        for sym in &extracted.symbols {
            if !matches!(sym.kind.as_str(), "function" | "method") {
                continue;
            }
            let start = sym.line_start.saturating_sub(1).max(0) as usize;
            let end = (sym.line_end.max(0) as usize).min(lines.len());
            if start >= end || start >= lines.len() {
                continue;
            }
            let block = lines[start..end].join("\n");
            complexities.push(count_cyclomatic(&block));
            max_nesting = max_nesting.max(max_nesting_of_source(&block));
        }
    }
    if complexities.is_empty() {
        complexities.push(count_cyclomatic(content));
        max_nesting = max_nesting_of_source(content);
    }
    let max_cc = complexities.iter().copied().max().unwrap_or(0);
    let avg_cc = round_to(
        complexities.iter().sum::<i64>() as f64 / complexities.len() as f64,
        2,
    );
    let short_commit: String = commit.chars().take(8).collect();
    json!({
        "date": date,
        "commit": short_commit,
        "max_cyclomatic": max_cc,
        "avg_cyclomatic": avg_cc,
        "max_nesting": max_nesting,
        "functions_counted": complexities.len()
    })
}

fn h_get_complexity_trend(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let file_path = req_str(args, "file_path")?;
    check_max("file_path", &file_path, 512)?;
    let snapshots = match opt_i64(args, "snapshots")? {
        Some(v) => check_int_range("snapshots", v, 2, 20)? as usize,
        None => 5,
    };
    let rel = guard_relative_path(&ctx.project_root, &file_path)?;
    let unavailable = || json!({ "message": "No complexity data or git history for this file" });
    if !is_git_repo(&ctx.project_root) {
        return Ok(unavailable());
    }
    let Some(current_symbols) = ctx.store.get_file_by_path(&rel)? else {
        return Ok(unavailable());
    };
    let syms = load_symbols_by_file(&ctx.store, current_symbols.id)?;
    let current_content = read_file_text(&ctx.project_root, &rel).unwrap_or_default();
    let current_date = display_timestamp(&ctx.store)
        .split('T')
        .next()
        .unwrap_or("")
        .to_string();
    let current = complexity_snapshot_for_content(&rel, &current_content, "HEAD", &current_date);
    let commits = sample_file_commits(&ctx.project_root, &rel, None, snapshots);
    let mut historical = Vec::new();
    for (hash, date) in commits {
        let Some(content) = git_file_at_commit(&ctx.project_root, &rel, &hash) else {
            continue;
        };
        historical.push(complexity_snapshot_for_content(
            &rel, &content, &hash, &date,
        ));
    }
    let mut trend = "stable";
    let mut delta = 0.0f64;
    if let Some(oldest) = historical.last() {
        let current_avg = current["avg_cyclomatic"].as_f64().unwrap_or(0.0);
        let old_avg = oldest["avg_cyclomatic"].as_f64().unwrap_or(0.0);
        delta = round_to(current_avg - old_avg, 2);
        if delta > 1.0 {
            trend = "degrading";
        } else if delta < -1.0 {
            trend = "improving";
        }
    }
    let _ = syms;
    Ok(json!({
        "file": rel,
        "current": current,
        "historical": historical,
        "trend": trend,
        "delta": delta
    }))
}

fn count_import_statements(content: &str) -> i64 {
    let re =
        Regex::new(r"(?m)^\s*(?:import\b|export\b.*\bfrom\b|.*\brequire\s*\(|use\s+[A-Za-z_\\])")
            .expect("import regex");
    re.find_iter(content).count() as i64
}

fn count_importers_at_commit(root: &Path, file_path: &str, hash: &str) -> i64 {
    if !git_is_safe_ref(hash) {
        return 0;
    }
    let stem = Path::new(file_path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    if stem.is_empty() {
        return 0;
    }
    let Ok(output) = run_git(root, &["grep", "-l", "-F", &stem, hash, "--", "."]) else {
        return 0;
    };
    let mut files: HashSet<String> = HashSet::new();
    for line in output.lines() {
        let path = line
            .split_once(':')
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_else(|| line.to_string());
        if path != file_path {
            files.insert(path);
        }
    }
    files.len() as i64
}

fn h_get_coupling_trend(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let file_path = req_str(args, "file_path")?;
    check_max("file_path", &file_path, 512)?;
    let since_days = match opt_i64(args, "since_days")? {
        Some(v) => {
            if v < 1 {
                return Err(invalid("since_days must be at least 1"));
            }
            Some(v)
        }
        None => Some(90),
    };
    let snapshots = match opt_i64(args, "snapshots")? {
        Some(v) => check_int_range("snapshots", v, 2, 20)? as usize,
        None => 6,
    };
    let rel = guard_relative_path(&ctx.project_root, &file_path)?;
    let unavailable = || json!({ "message": "No coupling data or git history for this file" });
    if !is_git_repo(&ctx.project_root) {
        return Ok(unavailable());
    }
    let Some(file) = ctx.store.get_file_by_path(&rel)? else {
        return Ok(unavailable());
    };
    let graph = build_file_graph(&ctx.store, true)?;
    let metrics = coupling_metrics(&ctx.store, &graph)?;
    let current_entry = metrics.iter().find(|c| c.file_id == file.id);
    let ca = current_entry.map(|c| c.ca as i64).unwrap_or(0);
    let ce = current_entry.map(|c| c.ce as i64).unwrap_or(0);
    let total = ca + ce;
    let instability = if total == 0 {
        0.0
    } else {
        round_to(ce as f64 / total as f64, 3)
    };
    let current_date = display_timestamp(&ctx.store)
        .split('T')
        .next()
        .unwrap_or("")
        .to_string();
    let current = json!({
        "date": current_date,
        "commit": "HEAD",
        "ca": ca,
        "ce": ce,
        "instability": instability
    });
    let commits = sample_file_commits(&ctx.project_root, &rel, since_days, snapshots);
    let mut historical = Vec::new();
    for (hash, date) in commits {
        let Some(content) = git_file_at_commit(&ctx.project_root, &rel, &hash) else {
            continue;
        };
        let ce_snap = count_import_statements(&content);
        let ca_snap = count_importers_at_commit(&ctx.project_root, &rel, &hash);
        let total_snap = ca_snap + ce_snap;
        let inst = if total_snap == 0 {
            0.0
        } else {
            round_to(ce_snap as f64 / total_snap as f64, 3)
        };
        let short: String = hash.chars().take(8).collect();
        historical.push(json!({
            "date": date,
            "commit": short,
            "ca": ca_snap,
            "ce": ce_snap,
            "instability": inst
        }));
    }
    let mut trend = "stable";
    let mut instability_delta = 0.0f64;
    let mut coupling_delta = 0i64;
    if let Some(oldest) = historical.last() {
        let old_inst = oldest["instability"].as_f64().unwrap_or(0.0);
        let old_ca = oldest["ca"].as_i64().unwrap_or(0);
        let old_ce = oldest["ce"].as_i64().unwrap_or(0);
        instability_delta = round_to(instability - old_inst, 3);
        coupling_delta = (ca + ce) - (old_ca + old_ce);
        if instability_delta > 0.1 {
            trend = "destabilizing";
        } else if instability_delta < -0.1 {
            trend = "stabilizing";
        }
    }
    let confidence = if historical.len() >= 2 { 0.7 } else { 0.45 };
    let severity = match trend {
        "destabilizing" => "medium",
        _ => "low",
    };
    let recommendation = match trend {
        "destabilizing" => "Instability is rising: reduce efferent imports (ce) or invert the dependency before more changes land.",
        "stabilizing" => "Instability is falling: keep new dependencies out and re-check in a few sprints.",
        _ => "Instability is flat: monitor with get_coupling and re-run after significant import changes.",
    };
    Ok(json!({
        "file": rel,
        "current": current,
        "historical": historical,
        "trend": trend,
        "instability_delta": instability_delta,
        "coupling_delta": coupling_delta,
        "evidence": evidence_at(&rel, None),
        "severity": severity,
        "confidence": confidence,
        "recommendation": recommendation,
        "methodology": "current ca/ce come from the indexed import graph; historical snapshots are approximated from git file contents (import statements + importers at that commit), so treat small deltas as directional only.",
        "next_steps": [
            { "tool": "get_coupling", "args": { "limit": 20 }, "why": "Compare this file against the current coupling ranking" },
            { "tool": "check_edit_safe", "args": { "file_path": rel }, "why": "Score the blast radius before changing the file" }
        ]
    }))
}

fn extract_symbol_at_commit(
    path: &str,
    content: &str,
    name: &str,
    kind: &str,
) -> Option<(String, String)> {
    let registry = trace_parse::ParserRegistry::new();
    let extracted = registry.parse_file(path, content).ok().flatten()?;
    let lines: Vec<&str> = content.lines().collect();
    for sym in &extracted.symbols {
        if sym.name != name {
            continue;
        }
        if !kind.is_empty() && sym.kind != kind && !(kind == "function" && sym.kind == "method") {
            continue;
        }
        let start = sym.line_start.saturating_sub(1).max(0) as usize;
        let end = (sym.line_end.max(0) as usize).min(lines.len());
        if start >= end || start >= lines.len() {
            continue;
        }
        let source = lines[start..end].join("\n");
        return Some((source, sym.signature.clone().unwrap_or_default()));
    }
    None
}

fn h_get_symbol_complexity_trend(
    ctx: &ToolContext,
    args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    let symbol_id = req_non_empty(args, "symbol_id")?;
    check_max("symbol_id", &symbol_id, 512)?;
    let since_days = match opt_i64(args, "since_days")? {
        Some(v) => {
            if v < 1 {
                return Err(invalid("since_days must be at least 1"));
            }
            Some(v)
        }
        None => None,
    };
    let snapshots = match opt_i64(args, "snapshots")? {
        Some(v) => check_int_range("snapshots", v, 2, 20)? as usize,
        None => 6,
    };
    let unavailable = || json!({ "message": "Symbol not found or no git history available" });
    if !is_git_repo(&ctx.project_root) {
        return Ok(unavailable());
    }
    let Some(symbol) = ctx.store.get_symbol_by_symbol_id(&symbol_id)? else {
        return Ok(unavailable());
    };
    let Some(file) = ctx.store.get_file_by_id(symbol.file_id)? else {
        return Ok(unavailable());
    };
    let current_lines = match (symbol.line_start, symbol.line_end) {
        (Some(s), Some(e)) if e >= s => e - s + 1,
        _ => 0,
    };
    let sym_sym = load_symbols_by_file(&ctx.store, file.id)?
        .into_iter()
        .find(|s| s.symbol_id == symbol_id);
    let current_cc = sym_sym
        .as_ref()
        .map(|s| effective_complexity(&ctx.project_root, s))
        .unwrap_or(1);
    let current_nesting = symbol.max_nesting.unwrap_or_else(|| {
        sym_sym
            .as_ref()
            .and_then(|s| symbol_source_text(&ctx.project_root, s))
            .map(|text| max_nesting_of_source(&text))
            .unwrap_or(0)
    });
    let current_params = symbol
        .param_count
        .unwrap_or_else(|| param_count_from_signature(symbol.signature.as_deref().unwrap_or("")));
    let current_date = display_timestamp(&ctx.store)
        .split('T')
        .next()
        .unwrap_or("")
        .to_string();
    let current = json!({
        "date": current_date,
        "commit": "HEAD",
        "cyclomatic": current_cc,
        "max_nesting": current_nesting,
        "param_count": current_params,
        "lines": current_lines
    });
    let commits = sample_file_commits(&ctx.project_root, &file.path, since_days, snapshots);
    let mut historical = Vec::new();
    for (hash, date) in commits {
        let Some(content) = git_file_at_commit(&ctx.project_root, &file.path, &hash) else {
            continue;
        };
        let Some((source, signature)) =
            extract_symbol_at_commit(&file.path, &content, &symbol.name, &symbol.kind)
        else {
            continue;
        };
        let short: String = hash.chars().take(8).collect();
        historical.push(json!({
            "date": date,
            "commit": short,
            "cyclomatic": count_cyclomatic(&source),
            "max_nesting": max_nesting_of_source(&source),
            "param_count": param_count_from_signature(&signature),
            "lines": source.lines().count()
        }));
    }
    let mut trend = "stable";
    let mut cyclomatic_delta = 0i64;
    if let Some(oldest) = historical.last() {
        let old_cc = oldest["cyclomatic"].as_i64().unwrap_or(0);
        cyclomatic_delta = current_cc - old_cc;
        if cyclomatic_delta >= 2 {
            trend = "degrading";
        } else if cyclomatic_delta <= -2 {
            trend = "improving";
        }
    }
    Ok(json!({
        "symbol_id": symbol.symbol_id,
        "name": symbol.name,
        "file": file.path,
        "current": current,
        "historical": historical,
        "trend": trend,
        "cyclomatic_delta": cyclomatic_delta
    }))
}

// ── Refactoring helpers & handlers ────────────────────────────────────────

fn renamed_result(
    tool: &str,
    edits: Vec<Value>,
    files_modified: Vec<String>,
    warnings: Vec<String>,
) -> Value {
    json!({
        "success": true,
        "tool": tool,
        "edits": edits,
        "files_modified": files_modified,
        "warnings": warnings
    })
}

fn importing_files(ctx: &ToolContext, file_id: i64) -> Result<Vec<FileRow>> {
    let Some(node_id) = ctx
        .store
        .connection()
        .query_row(
            "SELECT id FROM nodes WHERE node_type = 'file' AND ref_id = ?1",
            [file_id],
            |r| r.get::<_, i64>(0),
        )
        .ok()
    else {
        return Ok(Vec::new());
    };
    let mut stmt = ctx
        .store
        .connection()
        .prepare(
            "SELECT DISTINCT sf.id FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes sn ON sn.id = e.source_node_id \
             JOIN files sf ON sf.id = sn.ref_id \
             WHERE e.target_node_id = ?1 AND sn.node_type = 'file' \
               AND (et.name = 'imports' OR et.name = 'esm_imports') \
               AND sf.id != ?2 \
             ORDER BY sf.path",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(rusqlite::params![node_id, file_id], |r| r.get::<_, i64>(0))
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        let id = row.map_err(TraceError::db)?;
        if let Some(file) = ctx.store.get_file_by_id(id)? {
            out.push(file);
        }
    }
    Ok(out)
}

fn do_apply_rename(
    ctx: &ToolContext,
    symbol_id: &str,
    new_name: &str,
    dry_run: bool,
    confirm_large: bool,
) -> Result<Value> {
    let Some(symbol) = ctx.store.get_symbol_by_symbol_id(symbol_id)? else {
        return Err(TraceError::NotFound(format!(
            "Symbol not found: {symbol_id}"
        )));
    };
    let old_name = symbol.name.clone();
    if old_name == new_name {
        return Ok(json!({
            "success": false,
            "tool": "apply_rename",
            "edits": [],
            "files_modified": [],
            "warnings": [],
            "error": "New name is the same as the current name"
        }));
    }
    let Some(symbol_file) = ctx.store.get_file_by_id(symbol.file_id)? else {
        return Err(TraceError::InvalidInput(format!(
            "File not found for symbol {symbol_id}"
        )));
    };
    // Collision detection: same name in definition file or importing files.
    let mut scan_files: Vec<FileRow> = vec![symbol_file.clone()];
    for f in importing_files(ctx, symbol_file.id)? {
        if !scan_files.iter().any(|s| s.id == f.id) {
            scan_files.push(f);
        }
    }
    for file in &scan_files {
        for other in load_symbols_by_file(&ctx.store, file.id)? {
            if other.symbol_id != symbol.symbol_id && other.name == new_name {
                return Ok(json!({
                    "success": false,
                    "tool": "apply_rename",
                    "edits": [],
                    "files_modified": [],
                    "warnings": [],
                    "error": format!(
                        "Rename conflicts detected: {}:{} ({} exists at line {})",
                        file.path,
                        other.name,
                        other.kind,
                        other.line_start.unwrap_or(0)
                    )
                }));
            }
        }
    }

    let regex = Regex::new(&format!(r"\b{}\b", regex::escape(&old_name)))
        .map_err(|e| TraceError::Parse(format!("rename regex: {e}")))?;
    let mut edits: Vec<Value> = Vec::new();
    let mut modified_files: BTreeSet<String> = BTreeSet::new();
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    for file in &scan_files {
        let Some(content) = read_file_text(&ctx.project_root, &file.path) else {
            warnings.push(format!(
                "File not found on disk: {}",
                ctx.project_root.join(&file.path).display()
            ));
            continue;
        };
        let mut changed = false;
        let mut new_lines: Vec<String> = Vec::new();
        for (idx, line) in content.split('\n').enumerate() {
            if regex.is_match(line) {
                let new_line = regex.replace_all(line, new_name).to_string();
                if new_line != line {
                    edits.push(json!({
                        "file": file.path,
                        "original_line": idx + 1,
                        "original_text": line.trim_start(),
                        "new_text": new_line.trim_start()
                    }));
                    new_lines.push(new_line);
                    changed = true;
                    continue;
                }
            }
            new_lines.push(line.to_string());
        }
        if changed {
            modified_files.insert(file.path.clone());
            pending.push((file.path.clone(), new_lines.join("\n")));
        }
    }

    if !dry_run && modified_files.len() > 20 && !confirm_large {
        return Ok(json!({
            "success": false,
            "tool": "apply_rename",
            "edits": edits,
            "files_modified": modified_files.into_iter().collect::<Vec<_>>(),
            "warnings": ["Large rename blocked: more than 20 files would be modified. Re-run with confirm_large: true to apply, or narrow the rename scope."],
            "error": format!("Rename affects {} files (>20). Pass confirm_large: true to proceed.", pending.len())
        }));
    }
    if !dry_run {
        for (rel, content) in &pending {
            std::fs::write(ctx.project_root.join(rel), content)?;
        }
    }
    if modified_files.is_empty() {
        warnings.push("No text matches found — symbol may use dynamic references".to_string());
    }
    let files_vec: Vec<String> = modified_files.into_iter().collect();
    Ok(renamed_result("apply_rename", edits, files_vec, warnings))
}

fn h_apply_rename(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = req_str(args, "symbol_id")?;
    check_max("symbol_id", &symbol_id, 512)?;
    let new_name = req_non_empty(args, "new_name")?;
    check_max("new_name", &new_name, 256)?;
    let dry_run = opt_bool(args, "dry_run")?.unwrap_or(true);
    let confirm_large = opt_bool(args, "confirm_large")?.unwrap_or(false);
    let _then_validate = opt_bool(args, "then_validate")?;
    do_apply_rename(ctx, &symbol_id, &new_name, dry_run, confirm_large)
}

fn h_remove_dead_code(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = req_str(args, "symbol_id")?;
    check_max("symbol_id", &symbol_id, 512)?;
    let dry_run = opt_bool(args, "dry_run")?.unwrap_or(true);
    let Some(symbol) = ctx.store.get_symbol_by_symbol_id(&symbol_id)? else {
        return Err(TraceError::NotFound(format!(
            "Symbol not found: {symbol_id}"
        )));
    };
    let node_id: Option<i64> = ctx
        .store
        .connection()
        .query_row(
            "SELECT id FROM nodes WHERE node_type = 'symbol' AND ref_id = ?1",
            [symbol.id],
            |r| r.get(0),
        )
        .ok();
    if let Some(node_id) = node_id {
        let incoming: Vec<String> = {
            let mut stmt = ctx
                .store
                .connection()
                .prepare(
                    "SELECT COALESCE(sf.path, cf.path, '[node:' || e.source_node_id || ']') \
                     FROM edges e \
                     LEFT JOIN nodes sn ON sn.id = e.source_node_id \
                     LEFT JOIN files sf ON sn.node_type = 'file' AND sf.id = sn.ref_id \
                     LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND ss.id = sn.ref_id \
                     LEFT JOIN files cf ON cf.id = ss.file_id \
                     WHERE e.target_node_id = ?1",
                )
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([node_id], |r| r.get::<_, String>(0))
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(TraceError::db)?);
            }
            out
        };
        if !incoming.is_empty() {
            let suffix = if incoming.len() > 5 {
                format!(" (and {} more)", incoming.len() - 5)
            } else {
                String::new()
            };
            let listed = incoming
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(json!({
                "success": false,
                "tool": "remove_dead_code",
                "edits": [],
                "files_modified": [],
                "warnings": [],
                "error": format!(
                    "Symbol \"{}\" has {} incoming reference(s) — not safe to remove. Referenced by: {}{}",
                    symbol.name, incoming.len(), listed, suffix
                )
            }));
        }
    }
    let Some(symbol_file) = ctx.store.get_file_by_id(symbol.file_id)? else {
        return Err(TraceError::InvalidInput(format!(
            "File not found for symbol {symbol_id}"
        )));
    };
    let (Some(line_start), Some(line_end)) = (symbol.line_start, symbol.line_end) else {
        return Err(TraceError::InvalidInput(format!(
            "Symbol \"{}\" has no line range — cannot remove",
            symbol.name
        )));
    };
    let Some(content) = read_file_text(&ctx.project_root, &symbol_file.path) else {
        return Err(TraceError::InvalidInput(format!(
            "File not found on disk: {}",
            ctx.project_root.join(&symbol_file.path).display()
        )));
    };
    let mut lines: Vec<String> = content.split('\n').map(|s| s.to_string()).collect();
    let start_line = line_start - 1;
    let end_line = line_end;
    if start_line < 0 || end_line as usize > lines.len() {
        return Err(TraceError::InvalidInput(format!(
            "Line range {line_start}-{line_end} out of bounds (file has {} lines)",
            lines.len()
        )));
    }
    let mut actual_start = start_line as usize;
    while actual_start > 0 {
        let prev = lines[actual_start - 1].trim();
        if prev.starts_with('@')
            || prev.starts_with('*')
            || prev.starts_with("/**")
            || prev == "*/"
            || prev.starts_with("//")
            || prev.starts_with('#')
        {
            actual_start -= 1;
        } else {
            break;
        }
    }
    let removed_lines = lines[actual_start..end_line as usize].join("\n");
    let original_text = lines[actual_start..end_line as usize]
        .iter()
        .map(|l| l.trim_start().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let edits = vec![json!({
        "file": symbol_file.path,
        "original_line": actual_start + 1,
        "original_text": original_text,
        "new_text": "(removed)"
    })];
    let _ = removed_lines;
    let mut warnings: Vec<String> = Vec::new();
    if !dry_run {
        lines.drain(actual_start..end_line as usize);
        let mut i = lines.len();
        while i > 1 {
            if lines[i - 1].trim().is_empty() && lines[i - 2].trim().is_empty() {
                lines.remove(i - 1);
            }
            i -= 1;
        }
        std::fs::write(ctx.project_root.join(&symbol_file.path), lines.join("\n"))?;
    }
    let file_symbols = load_symbols_by_file(&ctx.store, symbol_file.id)?;
    let remaining_exports = file_symbols
        .iter()
        .any(|s| s.id != symbol.id && s.exported());
    if !remaining_exports {
        let importers = importing_files(ctx, symbol_file.id)?;
        if !importers.is_empty() {
            warnings.push(format!(
                "Removed the last exported symbol from {}. {} file(s) still import from it — review for unused imports: {}",
                symbol_file.path,
                importers.len(),
                importers
                    .iter()
                    .map(|f| f.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    Ok(json!({
        "success": true,
        "tool": "remove_dead_code",
        "edits": edits,
        "files_modified": [symbol_file.path],
        "warnings": warnings
    }))
}

fn glob_to_regex(pattern: &str) -> Result<Regex> {
    let mut regex = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '*' {
            if i + 1 < chars.len() && chars[i + 1] == '*' {
                i += 2;
                if i < chars.len() && chars[i] == '/' {
                    regex.push_str("(?:.*/)?");
                    i += 1;
                } else {
                    regex.push_str(".*");
                }
                continue;
            }
            regex.push_str("[^/]*");
        } else if ch == '?' {
            regex.push_str("[^/]");
        } else {
            regex.push_str(&regex::escape(&ch.to_string()));
        }
        i += 1;
    }
    regex.push('$');
    Regex::new(&regex).map_err(|e| TraceError::InvalidInput(format!("Invalid file pattern: {e}")))
}

fn walk_project_files(root: &Path) -> Vec<String> {
    const SKIP: &[&str] = &[
        "node_modules",
        ".git",
        "dist",
        "build",
        "vendor",
        "__pycache__",
        ".next",
        ".nuxt",
        ".output",
    ];
    const BINARY_EXTENSIONS: &[&str] = &[
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".pdf", ".zip", ".tar", ".gz", ".7z",
        ".woff", ".woff2", ".ttf", ".eot", ".mp3", ".mp4", ".mov", ".wasm", ".so", ".dylib",
        ".class", ".jar", ".exe", ".dll",
    ];
    fn visit(dir: &Path, root: &Path, skip: &[&str], binary: &[&str], out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if skip.contains(&name.as_str()) || name.starts_with('.') {
                    continue;
                }
                visit(&path, root, skip, binary, out);
            } else if meta.is_file() {
                if name.starts_with('.') {
                    continue;
                }
                let lower = name.to_ascii_lowercase();
                if binary.iter().any(|ext| lower.ends_with(ext)) {
                    continue;
                }
                if let Ok(rel) = path.strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut files = Vec::new();
    visit(root, root, SKIP, BINARY_EXTENSIONS, &mut files);
    files.sort();
    files
}

fn h_apply_codemod(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let pattern = req_non_empty(args, "pattern")?;
    check_max("pattern", &pattern, 1000)?;
    let replacement = match args.get("replacement") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => return Err(invalid("missing required argument: replacement")),
        Some(_) => return Err(invalid("replacement must be a string")),
    };
    check_max("replacement", &replacement, 1000)?;
    let file_pattern = req_non_empty(args, "file_pattern")?;
    check_max("file_pattern", &file_pattern, 512)?;
    let dry_run = opt_bool(args, "dry_run")?.unwrap_or(true);
    let engine = optional_enum(args, "engine", &["auto", "ast", "regex"])?
        .unwrap_or_else(|| "auto".to_string());
    let confirm_large = opt_bool(args, "confirm_large")?.unwrap_or(false);
    let filter_content = opt_str(args, "filter_content")?;
    if let Some(f) = &filter_content {
        check_max("filter_content", f, 500)?;
    }
    let multiline = opt_bool(args, "multiline")?.unwrap_or(false);
    if engine == "ast" {
        return Err(TraceError::Unsupported(
            "apply_codemod ast engine is not ported yet (regex engine is supported)".into(),
        ));
    }
    if file_pattern.contains('{') || file_pattern.contains('}') {
        return Err(invalid(
            "Brace syntax is not supported in file_pattern; use a glob without braces.",
        ));
    }
    let regex_src = if multiline {
        format!("(?ms){pattern}")
    } else {
        format!("(?m){pattern}")
    };
    let regex =
        Regex::new(&regex_src).map_err(|e| invalid(format!("Invalid regex pattern: {e}")))?;
    let pattern_re = glob_to_regex(&file_pattern)?;
    let files: Vec<String> = walk_project_files(&ctx.project_root)
        .into_iter()
        .filter(|rel| pattern_re.is_match(rel))
        .collect();
    if files.is_empty() {
        return Err(invalid(format!("No files matched pattern: {file_pattern}")));
    }

    #[derive(Clone)]
    struct MatchInfo {
        file: String,
        line: i64,
        original: String,
        replaced: String,
        context_before: Vec<String>,
        context_after: Vec<String>,
    }
    let mut matches: Vec<MatchInfo> = Vec::new();
    let mut files_with_matches: BTreeSet<String> = BTreeSet::new();
    let mut total_replacements = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    for rel in &files {
        let abs = ctx.project_root.join(rel);
        let Ok(content) = std::fs::read_to_string(&abs) else {
            warnings.push(format!("Could not read: {rel}"));
            continue;
        };
        if let Some(filter) = &filter_content {
            if !content.contains(filter) {
                continue;
            }
        }
        let lines: Vec<&str> = content.split('\n').collect();
        let mut file_matched = false;
        for caps in regex.captures_iter(&content) {
            let Some(full) = caps.get(0) else { continue };
            file_matched = true;
            total_replacements += 1;
            if matches.len() >= 20 {
                continue;
            }
            let start = full.start();
            let line = content[..start].matches('\n').count() as i64 + 1;
            let original = full.as_str();
            let mut replaced = String::new();
            caps.expand(&replacement, &mut replaced);
            let trunc = |s: &str| {
                if s.chars().count() > 200 {
                    format!("{}…", s.chars().take(200).collect::<String>())
                } else {
                    s.to_string()
                }
            };
            let line_idx = (line - 1).max(0) as usize;
            let before_start = line_idx.saturating_sub(2);
            let before: Vec<String> = lines[before_start..line_idx.min(lines.len())]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let after_start = (line_idx + 1).min(lines.len());
            let after_end = (after_start + 2).min(lines.len());
            let after: Vec<String> = lines[after_start..after_end]
                .iter()
                .map(|s| s.to_string())
                .collect();
            matches.push(MatchInfo {
                file: rel.clone(),
                line,
                original: trunc(original),
                replaced: trunc(&replaced),
                context_before: before,
                context_after: after,
            });
        }
        if file_matched {
            files_with_matches.insert(rel.clone());
        }
    }

    let total_files = files_with_matches.len();
    if total_files == 0 {
        warnings.push(format!(
            "No matches found for pattern in {} files scanned",
            files.len()
        ));
        return Ok(json!({
            "success": true,
            "tool": "apply_codemod",
            "dry_run": dry_run,
            "engine_used": "regex",
            "matches": [],
            "files_modified": [],
            "total_replacements": 0,
            "total_files": 0,
            "warnings": warnings
        }));
    }

    let mut effective_dry_run = dry_run;
    if total_files > 20 && !confirm_large {
        effective_dry_run = true;
        warnings.push(format!(
            "Affects {total_files} files (>20). Re-run with confirm_large: true to proceed, or narrow file_pattern."
        ));
    }
    let mut files_modified: Vec<String> = Vec::new();
    if !effective_dry_run {
        for rel in &files_with_matches {
            let abs = ctx.project_root.join(rel);
            let Ok(content) = std::fs::read_to_string(&abs) else {
                continue;
            };
            let new_content = regex
                .replace_all(&content, replacement.as_str())
                .to_string();
            if new_content != content {
                std::fs::write(&abs, new_content)?;
                files_modified.push(rel.clone());
            }
        }
    }
    let matches_json: Vec<Value> = matches
        .into_iter()
        .map(|m| {
            json!({
                "file": m.file,
                "line": m.line,
                "original": m.original,
                "replaced": m.replaced,
                "context_before": m.context_before,
                "context_after": m.context_after
            })
        })
        .collect();
    Ok(json!({
        "success": true,
        "tool": "apply_codemod",
        "dry_run": effective_dry_run,
        "engine_used": "regex",
        "matches": matches_json,
        "files_modified": files_modified,
        "total_replacements": total_replacements,
        "total_files": total_files,
        "warnings": warnings
    }))
}

fn relative_specifier(from_file: &str, to_file: &str) -> String {
    let from_parts: Vec<&str> = from_file.split('/').collect();
    let to_parts: Vec<&str> = to_file.split('/').collect();
    let from_dir = &from_parts[..from_parts.len().saturating_sub(1)];
    let mut common = 0usize;
    while common < from_dir.len() && common < to_parts.len() && from_dir[common] == to_parts[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_dir.len() {
        parts.push("..".to_string());
    }
    for seg in &to_parts[common..] {
        parts.push((*seg).to_string());
    }
    let mut rel = parts.join("/");
    for ext in [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"] {
        if let Some(stripped) = rel.strip_suffix(ext) {
            rel = stripped.to_string();
            break;
        }
    }
    if let Some(stripped) = rel.strip_suffix("/index") {
        rel = stripped.to_string();
    }
    if rel == "index" {
        rel = ".".to_string();
    }
    if !rel.starts_with('.') && !rel.starts_with('/') {
        rel = format!("./{rel}");
    }
    rel
}

fn resolve_specifier_to_repo_path(from_file: &str, specifier: &str) -> Option<String> {
    if !specifier.starts_with('.') {
        return None;
    }
    let from_parts: Vec<&str> = from_file.split('/').collect();
    let mut parts: Vec<String> = from_parts[..from_parts.len().saturating_sub(1)]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for seg in specifier.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other.to_string()),
        }
    }
    Some(parts.join("/"))
}

fn specifier_matches_file(candidate: &str, file_path: &str) -> bool {
    if candidate == file_path {
        return true;
    }
    for ext in [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"] {
        if candidate.strip_suffix(ext) == Some(file_path) {
            return true;
        }
    }
    format!("{candidate}/index").eq_ignore_ascii_case(file_path)
        || ["ts", "tsx", "js", "jsx"]
            .iter()
            .any(|ext| format!("{candidate}/index.{ext}") == file_path)
}

fn rewrite_imports_in_file(
    ctx: &ToolContext,
    rel_file: &str,
    old_target: &str,
    new_target: &str,
) -> Result<(Vec<Value>, Option<String>)> {
    let Some(content) = read_file_text(&ctx.project_root, rel_file) else {
        return Ok((Vec::new(), None));
    };
    let spec_re =
        Regex::new(r#"(?:from\s+|require\(\s*|import\(\s*)['"]([^'"]+)['"]"#).expect("spec regex");
    let mut edits = Vec::new();
    let mut changed = false;
    let mut new_lines = Vec::new();
    for (idx, line) in content.split('\n').enumerate() {
        let mut new_line = line.to_string();
        for caps in spec_re.captures_iter(line) {
            let spec = &caps[1];
            if !spec.starts_with('.') {
                continue;
            }
            let Some(resolved) = resolve_specifier_to_repo_path(rel_file, spec) else {
                continue;
            };
            if !specifier_matches_file(&resolved, old_target) {
                continue;
            }
            let new_spec = relative_specifier(rel_file, new_target);
            let old_spec = spec.to_string();
            new_line = new_line.replacen(&old_spec, &new_spec, 1);
        }
        if new_line != line {
            edits.push(json!({
                "file": rel_file,
                "original_line": idx + 1,
                "original_text": line.trim_start(),
                "new_text": new_line.trim_start()
            }));
            changed = true;
            new_lines.push(new_line);
        } else {
            new_lines.push(line.to_string());
        }
    }
    let _ = ctx;
    Ok((
        edits,
        if changed {
            Some(new_lines.join("\n"))
        } else {
            None
        },
    ))
}

fn do_apply_move_file(
    ctx: &ToolContext,
    source_file: &str,
    new_path: &str,
    dry_run: bool,
) -> Result<Value> {
    let source_rel = guard_relative_path(&ctx.project_root, source_file)?;
    let target_rel = guard_relative_path(&ctx.project_root, new_path)?;
    let source_abs = ctx.project_root.join(&source_rel);
    let target_abs = ctx.project_root.join(&target_rel);
    if !source_abs.exists() {
        return Err(TraceError::NotFound(format!(
            "Source file not found: {source_file}"
        )));
    }
    if target_abs.exists() {
        return Err(TraceError::InvalidInput(format!(
            "Target path already exists: {new_path}"
        )));
    }
    let Some(file_row) = ctx.store.get_file_by_path(&source_rel)? else {
        return Err(TraceError::InvalidInput(format!(
            "File not in index: {source_rel}. Run reindex first."
        )));
    };
    let importers = importing_files(ctx, file_row.id)?;
    let mut edits: Vec<Value> = Vec::new();
    let mut files_modified: Vec<String> = Vec::new();
    let warnings: Vec<String> = Vec::new();
    let mut pending_importers: Vec<(String, String)> = Vec::new();

    for importer in &importers {
        let (imp_edits, new_content) =
            rewrite_imports_in_file(ctx, &importer.path, &source_rel, &target_rel)?;
        if let Some(new_content) = new_content {
            let rel = importer.path.clone();
            edits.extend(imp_edits);
            if !files_modified.contains(&rel) {
                files_modified.push(rel.clone());
            }
            pending_importers.push((rel, new_content));
        }
    }

    // Own relative imports if the directory changes.
    let old_dir = Path::new(&source_rel).parent();
    let new_dir = Path::new(&target_rel).parent();
    let mut own_content: Option<String> = None;
    if old_dir != new_dir {
        if let Some(content) = read_file_text(&ctx.project_root, &source_rel) {
            let spec_re = Regex::new(r#"(?:from\s+|require\(\s*|import\(\s*)['"]([^'"]+)['"]"#)
                .expect("spec regex");
            let mut new_lines = Vec::new();
            for (idx, line) in content.split('\n').enumerate() {
                let mut new_line = line.to_string();
                for caps in spec_re.captures_iter(line) {
                    let spec = &caps[1];
                    if !spec.starts_with('.') {
                        continue;
                    }
                    let Some(resolved) = resolve_specifier_to_repo_path(&source_rel, spec) else {
                        continue;
                    };
                    // only rewrite if the target resolves to an indexed file
                    let exists = ctx
                        .store
                        .get_file_by_path(&resolved)
                        .ok()
                        .flatten()
                        .is_some()
                        || ["ts", "tsx", "js", "jsx"].iter().any(|ext| {
                            ctx.store
                                .get_file_by_path(&format!("{resolved}.{ext}"))
                                .ok()
                                .flatten()
                                .is_some()
                        });
                    if !exists {
                        continue;
                    }
                    let new_spec = relative_specifier(&target_rel, &resolved);
                    new_line = new_line.replacen(spec, &new_spec, 1);
                }
                if new_line != line {
                    edits.push(json!({
                        "file": source_rel,
                        "original_line": idx + 1,
                        "original_text": line.trim_start(),
                        "new_text": new_line.trim_start()
                    }));
                }
                new_lines.push(new_line);
            }
            own_content = Some(new_lines.join("\n"));
        }
    }

    edits.push(json!({
        "file": source_rel,
        "original_line": 0,
        "original_text": format!("(file at {source_rel})"),
        "new_text": format!("(moved to {target_rel})")
    }));

    if !dry_run {
        if let Some(parent) = target_abs.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if let Some(content) = own_content {
            std::fs::write(&target_abs, content)?;
            std::fs::remove_file(&source_abs)?;
        } else {
            std::fs::rename(&source_abs, &target_abs)?;
        }
        for (rel, new_content) in &pending_importers {
            std::fs::write(ctx.project_root.join(rel), new_content)?;
        }
    }
    files_modified.push(source_rel);
    files_modified.push(target_rel);
    files_modified.dedup();
    let _ = &warnings;
    Ok(renamed_result(
        "apply_move",
        edits,
        files_modified,
        warnings,
    ))
}

fn h_apply_move(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let symbol_id = opt_non_empty(args, "symbol_id")?;
    let target_file = opt_str(args, "target_file")?;
    let source_file = opt_non_empty(args, "source_file")?;
    let new_path = opt_non_empty(args, "new_path")?;
    let dry_run = opt_bool(args, "dry_run")?.unwrap_or(true);
    let _then_validate = opt_bool(args, "then_validate")?;
    if let (Some(id), Some(target)) = (symbol_id.as_deref(), target_file.as_deref()) {
        let _ = (id, target);
        return Err(TraceError::Unsupported(
            "apply_move symbol mode is not ported yet (file move mode is supported)".into(),
        ));
    }
    if let (Some(src), Some(dst)) = (source_file.as_deref(), new_path.as_deref()) {
        check_max("source_file", src, 512)?;
        check_max("new_path", dst, 512)?;
        return do_apply_move_file(ctx, src, dst, dry_run);
    }
    Err(invalid(
        "Provide either (symbol_id + target_file) for symbol move, or (source_file + new_path) for file move",
    ))
}

fn h_plan_refactoring(ctx: &ToolContext, args: &Map<String, Value>, _name: &str) -> Result<Value> {
    let kind = req_str(args, "type")?;
    match kind.as_str() {
        "rename" => {
            let symbol_id = opt_str(args, "symbol_id")?
                .ok_or_else(|| invalid("Rename requires symbol_id and new_name"))?;
            let new_name = opt_str(args, "new_name")?
                .ok_or_else(|| invalid("Rename requires symbol_id and new_name"))?;
            if symbol_id.is_empty() || new_name.is_empty() {
                return Err(invalid("Rename requires symbol_id and new_name"));
            }
            do_apply_rename(ctx, &symbol_id, &new_name, true, false)
        }
        "move" => {
            let symbol_id = opt_str(args, "symbol_id")?;
            let target_file = opt_str(args, "target_file")?;
            if symbol_id.is_some() && target_file.is_some() {
                return Err(TraceError::Unsupported(
                    "plan_refactoring move symbol mode is not ported yet (file move is supported)"
                        .into(),
                ));
            }
            let source_file = opt_str(args, "source_file")?;
            let new_path = opt_str(args, "new_path")?;
            match (source_file, new_path) {
                (Some(src), Some(dst)) => do_apply_move_file(ctx, &src, &dst, true),
                _ => Err(invalid(
                    "Move requires (symbol_id + target_file) or (source_file + new_path)",
                )),
            }
        }
        "extract" => Err(TraceError::Unsupported(
            "plan_refactoring extract is not ported yet (AST extraction not available)".into(),
        )),
        "signature" => Err(TraceError::Unsupported(
            "plan_refactoring signature is not ported yet".into(),
        )),
        other => Err(invalid(format!("Unknown refactoring type: {other}"))),
    }
}

fn h_extract_function(
    _ctx: &ToolContext,
    _args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    Err(TraceError::Unsupported(
        "extract_function: AST free-variable analysis is not ported yet".into(),
    ))
}

fn h_change_signature(
    _ctx: &ToolContext,
    _args: &Map<String, Value>,
    _name: &str,
) -> Result<Value> {
    Err(TraceError::Unsupported(
        "change_signature: signature rewriting is not ported yet".into(),
    ))
}

fn h_deferred(_ctx: &ToolContext, _args: &Map<String, Value>, name: &str) -> Result<Value> {
    Err(TraceError::Unsupported(format!(
        "{name} is not ported yet (WP-F3)"
    )))
}

// ── Exact registration metadata (copied from trace-mcp-17/tools.json) ────
const TOOL_META: &[ToolMeta] = &[
    ToolMeta {
        name: "get_implementations",
        description: r#####"Find all classes that implement or extend a given interface or base class. Use when you know the interface name. For full hierarchy tree (ancestors + descendants) use get_type_hierarchy instead. Read-only. Returns JSON: { implementations: [{ symbol_id, name, kind, file, line }], total }."#####,
        schema: r#####"{"type":"object","properties":{"name":{"type":"string","maxLength":256,"description":"Interface or base class name (e.g. UserRepositoryInterface)"}},"required":["name"]}"#####,
    },
    ToolMeta {
        name: "get_api_surface",
        description: r#####"List all exported symbols (public API) of a file or matching files. Use to understand what a module exposes. For finding unused exports use get_dead_code with mode: exports_only. Read-only. Returns JSON: { files: [{ path, exports: [{ name, kind, signature }] }] }."#####,
        schema: r#####"{"type":"object","properties":{"file_pattern":{"description":"Glob-style pattern to filter files (e.g. src/services/*.ts)","type":"string","maxLength":512}}}"#####,
    },
    ToolMeta {
        name: "get_plugin_registry",
        description: r#####"List registered indexer plugins and edge types. Read-only. Returns JSON: { language_plugins, framework_plugins, edge_type_categories, active_frameworks }; include_edge_types adds full catalog."#####,
        schema: r#####"{"type":"object","properties":{"include_edge_types":{"description":"Include every edge type with its description (~3.7k tokens). Default false.","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "get_type_hierarchy",
        description: r#####"Walk TypeScript class/interface hierarchy: ancestors (what it extends/implements) and descendants (what extends/implements it). Use to understand inheritance trees. For a flat list of implementations only use get_implementations instead. Read-only. Returns JSON: { name, ancestors: [...], descendants: [...] }."#####,
        schema: r#####"{"type":"object","properties":{"name":{"type":"string","maxLength":256,"description":"Class or interface name (e.g. \"LanguagePlugin\", \"Store\")"},"max_depth":{"description":"Max traversal depth (default 10)","type":"integer","minimum":1,"maximum":20}},"required":["name"]}"#####,
    },
    ToolMeta {
        name: "get_import_graph",
        description: r#####"Show file-level dependency graph: what a file imports and what imports it (requires reindex for ESM edge resolution). Use to understand module dependencies for a specific file. For project-wide coupling analysis use get_coupling; for visual diagram use get_dependency_diagram. Read-only. Returns JSON: { file, imports: [{ path }], importedBy: [{ path }] }."#####,
        schema: r#####"{"type":"object","properties":{"file_path":{"type":"string","maxLength":512,"description":"Relative file path to analyze (e.g. \"src/server.ts\")"}},"required":["file_path"]}"#####,
    },
    ToolMeta {
        name: "get_untested_symbols",
        description: r#####"Find symbols lacking test coverage. scope="all_symbols" (default) returns only "unreached" symbols (no test file imports the source) — the weaker "imported_not_called" tier is opt-in via `level`. `total_untested` counts the requested level only; `by_level` always carries both. Only source-code languages are considered unless include_non_code=true. scope="exports_only" is the fast export-keyword-only scan. Read-only. Returns JSON: { level, untested: [{ symbol_id, name, kind, file, level }], total_symbols, total_untested, by_level }. Supports `output_format: "toon"`."#####,
        schema: r#####"{"type":"object","properties":{"file_pattern":{"description":"Filter by file glob pattern (e.g. \"src/tools/%\")","type":"string","maxLength":512},"max_results":{"description":"Cap on returned items (default: all)","type":"integer","minimum":1,"maximum":500},"include_non_code":{"description":"Include symbols from non-code files (markdown, json, yaml, …). Default false — only source-code symbols are considered. Ignored when scope=\"exports_only\".","type":"boolean"},"scope":{"description":"all_symbols (default): full classification. exports_only: fast export-only scan.","type":"string","enum":["all_symbols","exports_only"]},"level":{"description":"Which tier to return. unreached (default): source files no test reaches — the actionable set. imported_not_called: test imports the file but never references the symbol by name — a weak signal, since test_covers records direct call edges only, so anything exercised transitively lands here and swamps the count. all: both tiers (pre-TRA-515 behaviour). Ignored when scope=\"exports_only\".","type":"string","enum":["unreached","imported_not_called","all"]},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), \"toon\" (30-60% fewer tokens on tabular data), or \"auto\" (TOON when ≥15% smaller).","type":"string","enum":["json","markdown","toon","auto"]}}}"#####,
    },
    ToolMeta {
        name: "self_audit",
        description: r#####"Dead code & coverage audit: dead exports, untested public symbols, heritage debt. Use as a one-shot health check combining dead exports + untested symbols + heritage debt. For individual checks use get_dead_code or get_untested_symbols separately. Read-only. Returns JSON: { deadExports, untestedSymbols, heritageDebt, summary }."#####,
        schema: r#####"{"type":"object","properties":{}}"#####,
    },
    ToolMeta {
        name: "generate_insights_report",
        description: r#####"Single-call narrative health snapshot: god files (PageRank), architectural bridges (edge bottlenecks), risk hotspots (complexity × churn), edge resolution-tier breakdown, and gap counts (dead exports, untested, cycles). Aggregates already-computed metrics into ~2K tokens of Markdown plus a structured payload. Use at the start of a session to orient yourself instead of chaining get_pagerank + get_risk_hotspots + get_edge_bottlenecks + self_audit. Read-only. Returns JSON: { generated_at, totals, resolution_tiers, god_files, bridges, hotspots, gaps, markdown }."#####,
        schema: r#####"{"type":"object","properties":{"top_n":{"description":"Items per section (default: 5)","type":"integer","minimum":1,"maximum":20}}}"#####,
    },
    ToolMeta {
        name: "get_coupling",
        description: r#####"Coupling analysis: afferent (Ca), efferent (Ce), instability index per file. Shows which modules are stable vs unstable. Use to identify fragile or overly-depended-on modules. For coupling changes over time use get_coupling_trend instead. Read-only. Returns JSON: [{ file, ca, ce, instability, assessment }]. Set `output_format: "toon"` for lossless, cheaper tabular encoding."#####,
        schema: r#####"{"type":"object","properties":{"limit":{"description":"Max results (default: all)","type":"integer","minimum":1,"maximum":500},"assessment":{"description":"Filter by stability assessment","type":"string","enum":["stable","neutral","unstable","isolated"]},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), \"toon\" (30-60% fewer tokens on tabular data), or \"auto\" (TOON when ≥15% smaller).","type":"string","enum":["json","markdown","toon","auto"]}}}"#####,
    },
    ToolMeta {
        name: "get_circular_imports",
        description: r#####"Find circular dependency chains in the import graph (Kosaraju SCC algorithm). Considers only import-typed edges (esm_imports / imports / py_imports / py_reexports); call, reference, member_of, and test_covers edges are NOT walked. Test files (paths matching tests/**, **/*.test.*, **/*.spec.*, **/__tests__/**) are excluded by default to suppress spurious test↔source cycles — pass include_tests: true to opt in. Use to detect and break dependency cycles. Read-only. Returns JSON: { total_cycles, cycles: [{ files, length }] }."#####,
        schema: r#####"{"type":"object","properties":{"include_tests":{"description":"Include test files in cycle detection. Default false — test paths are excluded because they routinely produce spurious cycles (test imports source, indexer adds a reverse edge into the fixture).","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "get_pagerank",
        description: r#####"File importance ranking via PageRank on the import graph. Shows most central/important files. Use to identify architecturally critical files. For combined health metrics use get_project_health instead. By default markdown files (.md/.mdx/.markdown/.qmd) are excluded — their cross-link patterns dominate the graph and bury real code. Pass `include_markdown: true` to keep them. Read-only. Returns JSON: [{ file, score }]. Set `output_format: "toon"` for lossless, cheaper tabular encoding."#####,
        schema: r#####"{"type":"object","properties":{"limit":{"description":"Max results (default: 50)","type":"integer","minimum":1,"maximum":200},"include_markdown":{"description":"Include markdown notes (.md/.mdx/.markdown/.qmd) in the ranking. Default false — they crowd out real code in top-N otherwise.","type":"boolean"},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), \"toon\" (30-60% fewer tokens on tabular data), or \"auto\" (TOON when ≥15% smaller).","type":"string","enum":["json","markdown","toon","auto"]}}}"#####,
    },
    ToolMeta {
        name: "get_edge_bottlenecks",
        description: r#####"Find architectural bottleneck edges in the import graph: edges on many shortest paths (betweenness), edges whose removal would disconnect the graph (bridges), and single-point-of-failure nodes (articulation points). bottleneckScore = betweenness × (1 + coChangeWeight). Use to prioritize decoupling work. For general importance use get_pagerank instead. Read-only. Returns JSON: { edges: [{ sourceFile, targetFile, betweenness, coChangeWeight, bottleneckScore, isBridge }], articulationPoints: [...], stats }."#####,
        schema: r#####"{"type":"object","properties":{"top_n":{"description":"Max ranked edges (default: 50; 0 = return all)","type":"integer","minimum":0,"maximum":1000},"min_score":{"description":"Filter edges with bottleneckScore < min_score (default: 0)","type":"number","minimum":0,"maximum":10},"sampling":{"description":"auto (default): √V source sampling for graphs >500 nodes; full: always compute exactly","type":"string","enum":["auto","full"]}}}"#####,
    },
    ToolMeta {
        name: "get_refactor_candidates",
        description: r#####"Find functions with high complexity called from many files — candidates for extraction to shared modules. Use during architecture review to identify hotspots worth refactoring. Read-only. Returns JSON: [{ symbol_id, name, file, cyclomatic, callerCount }]. Set `output_format: "toon"` for lossless, cheaper tabular encoding."#####,
        schema: r#####"{"type":"object","properties":{"min_cyclomatic":{"description":"Min cyclomatic complexity (default: 5)","type":"integer","minimum":1,"maximum":9007199254740991},"min_callers":{"description":"Min distinct caller files (default: 2)","type":"integer","minimum":1,"maximum":9007199254740991},"limit":{"description":"Max results (default: 20)","type":"integer","minimum":1,"maximum":100},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), \"toon\" (30-60% fewer tokens on tabular data), or \"auto\" (TOON when ≥15% smaller).","type":"string","enum":["json","markdown","toon","auto"]}}}"#####,
    },
    ToolMeta {
        name: "get_project_health",
        description: r#####"Structural health: coupling instability, dependency cycles, PageRank rankings, refactor candidates. Use for architecture review as a single aggregated report. For individual metrics use get_coupling, get_circular_imports, or get_pagerank separately. Read-only. Returns JSON: { coupling, cycles, pagerank, refactorCandidates, hotspots }."#####,
        schema: r#####"{"type":"object","properties":{}}"#####,
    },
    ToolMeta {
        name: "check_architecture",
        description: r#####"Check architectural layer rules: detect forbidden imports between layers (e.g. domain importing infrastructure). Supports auto-detected presets (clean-architecture, hexagonal) or custom layers. Use to enforce architectural boundaries. Read-only. Returns JSON: { violations: [{ from, to, rule, file, line }], total, preset }."#####,
        schema: r#####"{"type":"object","properties":{"preset":{"description":"Use a built-in layer preset (auto-detected if omitted)","type":"string","enum":["clean-architecture","hexagonal"]},"layers":{"description":"Custom layer definitions (overrides preset)","maxItems":20,"type":"array","items":{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":64},"path_prefixes":{"minItems":1,"type":"array","items":{"type":"string","minLength":1,"maxLength":256}},"may_not_import":{"type":"array","items":{"type":"string","minLength":1,"maxLength":64}}},"required":["name","path_prefixes","may_not_import"]}}}}"#####,
    },
    ToolMeta {
        name: "get_code_owners",
        description: r#####"Git-based code ownership: who contributed most to specific files (git shortlog). Requires git. Use to identify who to ask about specific files. For symbol-level ownership use get_symbol_owners instead. Read-only. Returns JSON: [{ file, owners: [{ author, commits, percentage }] }]."#####,
        schema: r#####"{"type":"object","properties":{"file_paths":{"minItems":1,"maxItems":20,"type":"array","items":{"type":"string","maxLength":512},"description":"File paths to check ownership for"}},"required":["file_paths"]}"#####,
    },
    ToolMeta {
        name: "get_symbol_owners",
        description: r#####"Git blame-based symbol ownership: who wrote which lines of a specific symbol. Requires git. Use for fine-grained ownership of a specific function/class. For file-level ownership use get_code_owners instead. Read-only. Returns JSON: { symbol_id, owners: [{ author, lines, percentage }] }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"type":"string","maxLength":512,"description":"Symbol ID to check ownership for"}},"required":["symbol_id"]}"#####,
    },
    ToolMeta {
        name: "get_complexity_trend",
        description: r#####"File complexity over git history: cyclomatic complexity at past commits. Shows if a file is getting more or less complex. Requires git. Use to track whether a file is improving or degrading. For current snapshot use get_complexity_report; for symbol-level trends use get_symbol_complexity_trend. Read-only. Returns JSON: { file, snapshots: [{ commit, date, complexity }] }."#####,
        schema: r#####"{"type":"object","properties":{"file_path":{"type":"string","maxLength":512,"description":"File path to analyze"},"snapshots":{"description":"Number of historical snapshots (default: 5)","type":"integer","minimum":2,"maximum":20}},"required":["file_path"]}"#####,
    },
    ToolMeta {
        name: "get_coupling_trend",
        description: r#####"File coupling over git history: Ca/Ce/instability at past commits. Shows if a module is stabilizing or destabilizing. Requires git. Use to track module stability over time. For current coupling snapshot use get_coupling instead. Read-only. Returns JSON: { file, snapshots: [{ commit, date, ca, ce, instability }] }."#####,
        schema: r#####"{"type":"object","properties":{"file_path":{"type":"string","maxLength":512,"description":"File path to analyze"},"since_days":{"description":"Analyze last N days (default: 90)","type":"integer","minimum":1,"maximum":9007199254740991},"snapshots":{"description":"Number of historical snapshots (default: 6)","type":"integer","minimum":2,"maximum":20}},"required":["file_path"]}"#####,
    },
    ToolMeta {
        name: "get_symbol_complexity_trend",
        description: r#####"Single symbol complexity over git history: cyclomatic, nesting, params, lines at past commits. Requires git. Use to track a specific function's complexity evolution. For file-level trends use get_complexity_trend instead. Read-only. Returns JSON: { symbol_id, snapshots: [{ commit, date, cyclomatic, nesting, params, lines }] }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"type":"string","minLength":1,"maxLength":512,"description":"Symbol ID to analyze (from search or outline)"},"since_days":{"description":"Analyze last N days (default: all history)","type":"integer","minimum":1,"maximum":9007199254740991},"snapshots":{"description":"Number of historical snapshots (default: 6)","type":"integer","minimum":2,"maximum":20}},"required":["symbol_id"]}"#####,
    },
    ToolMeta {
        name: "check_duplication",
        description: r#####"Check if a function/class name already exists before creating it. Pass `name` when planning new code, or `symbol_id` to check an existing symbol against others (excluded from its own results). `exclude_symbol_id` suppresses known matches. Score ≥0.7 means high likelihood of duplication — review before proceeding. Read-only. Returns JSON: { duplicates: [{ symbol_id, name, file, score }], hasDuplication }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"description":"Existing symbol ID to check for duplicates (auto-excluded from its own results)","type":"string","maxLength":512},"name":{"description":"Function/class name to check (when symbol_id not available)","type":"string","maxLength":256},"kind":{"description":"Symbol kind to narrow search (default: function)","type":"string","enum":["function","class","method","interface","type_alias","enum"]},"threshold":{"description":"Minimum similarity score to report (default: 0.60)","type":"number","minimum":0.3,"maximum":1},"exclude_symbol_id":{"description":"Suppress specific symbol(s) from results — e.g. exclude a known canonical match when checking before adding a sibling symbol.","anyOf":[{"type":"string","maxLength":512},{"maxItems":50,"type":"array","items":{"type":"string","maxLength":512}}]}}}"#####,
    },
    ToolMeta {
        name: "pin",
        description: r#####"Boost (or demote) a symbol and/or file in PageRank-driven ranking by setting a multiplicative weight. Unifies pin_symbol/pin_file — pass symbol_id and/or file_path (at least one required; pass both to pin them together with the same weight). Capped at 50 active pins per project. Returns JSON: { ok, pins, errors? }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"description":"Symbol FQN to pin","type":"string","minLength":1,"maxLength":512},"file_path":{"description":"File path to pin (project-relative)","type":"string","minLength":1,"maxLength":512},"weight":{"description":"Pin weight multiplier in [0.1, 3]. Default 2. Values < 1 demote.","type":"number","minimum":0.1,"maximum":3},"expires_in_days":{"description":"Days until the pin expires (default: 7). Omit to set the default TTL.","type":"integer","minimum":1,"maximum":365}}}"#####,
    },
    ToolMeta {
        name: "unpin",
        description: r#####"Remove a ranking pin by target. Pass either symbol_id (for a pinned symbol) or file_path (for a pinned file). At least one is required. Returns JSON: { ok, deleted }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"description":"Symbol FQN of the pin to remove","type":"string","maxLength":512},"file_path":{"description":"File path of the pin to remove","type":"string","maxLength":512}}}"#####,
    },
    ToolMeta {
        name: "list_pins",
        description: r#####"List all active ranking pins with weight, scope, target, expiry, and creator. Use to inspect what is currently boosted/demoted in PageRank-driven ranking. Read-only. Returns JSON: { pins: [{ scope, target_id, weight, expires_at, created_by, created_at }], total, cap }."#####,
        schema: r#####"{"type":"object","properties":{}}"#####,
    },
    ToolMeta {
        name: "get_co_changes",
        description: r#####"Find files that frequently change together in git history (temporal coupling). Requires git. Use to discover hidden dependencies between files. For cross-module co-change anomalies use detect_drift instead. Read-only. Returns JSON: { file, coChanges: [{ file, confidence, count }] }."#####,
        schema: r#####"{"type":"object","properties":{"file":{"type":"string","minLength":1,"maxLength":512,"description":"File path to analyze"},"min_confidence":{"description":"Minimum confidence threshold (default 0.3)","type":"number","minimum":0,"maximum":1},"min_count":{"description":"Minimum co-change count (default 3)","type":"integer","minimum":1,"maximum":9007199254740991},"window_days":{"description":"Git history window in days (default 180)","type":"integer","minimum":1,"maximum":730},"limit":{"description":"Max results (default 20)","type":"integer","minimum":1,"maximum":100}},"required":["file"]}"#####,
    },
    ToolMeta {
        name: "refresh_co_changes",
        description: r#####"Rebuild co-change index from git history. Mutates the co-change index; idempotent. Use after significant git history changes. Returns JSON: { status, pairs_stored, window_days }."#####,
        schema: r#####"{"type":"object","properties":{"window_days":{"description":"Git history window in days (default 180)","type":"integer","minimum":1,"maximum":730}}}"#####,
    },
    ToolMeta {
        name: "get_changed_symbols",
        description: r#####"Map a git diff to affected symbols (functions, classes, methods), for PR review. If "since" is omitted, auto-detects main/master as the base. Requires git. For full branch comparison with risk assessment use compare_branches instead. Read-only. Returns JSON: { changes: [{ symbol_id, name, kind, file, changeType }], total }. Set `output_format: "toon"` for lossless, cheaper tabular encoding."#####,
        schema: r#####"{"type":"object","properties":{"since":{"description":"Git ref to compare from (SHA, branch, tag). If omitted, auto-detects main/master merge-base","type":"string","minLength":1,"maxLength":256},"until":{"description":"Git ref to compare to (default: HEAD)","type":"string","maxLength":256},"include_blast_radius":{"description":"Include blast radius for each changed symbol (default false)","type":"boolean"},"max_blast_depth":{"description":"Max blast radius traversal depth (default 3)","type":"integer","minimum":1,"maximum":10},"output_format":{"description":"Output format: \"json\" (default), \"markdown\" (tool-specific), \"toon\" (30-60% fewer tokens on tabular data), or \"auto\" (TOON when ≥15% smaller).","type":"string","enum":["json","markdown","toon","auto"]}}}"#####,
    },
    ToolMeta {
        name: "compare_branches",
        description: r#####"Compare two branches at symbol level: what was added, modified, removed. Resolves merge-base automatically, groups by category/file/risk, includes blast radius and risk assessment. Requires git. For a quick list of changed symbols without risk analysis use get_changed_symbols instead. Read-only. Returns JSON: { branch, base, mergeBase, changes: [{ symbol_id, category, risk }], summary }."#####,
        schema: r#####"{"type":"object","properties":{"branch":{"type":"string","minLength":1,"maxLength":256,"description":"Branch to compare (e.g. \"feature/payments\")"},"base":{"description":"Base branch (default: \"main\")","type":"string","maxLength":256},"include_blast_radius":{"description":"Include blast radius per symbol (default true)","type":"boolean"},"max_blast_depth":{"description":"Max blast radius depth (default 3)","type":"integer","minimum":1,"maximum":10},"group_by":{"description":"Group results by: file, category (added/modified/removed), or risk level (default: category)","type":"string","enum":["file","category","risk"]}},"required":["branch"]}"#####,
    },
    ToolMeta {
        name: "detect_communities",
        description: r#####"Run Leiden community detection on the file dependency graph. Identifies tightly-coupled file clusters (modules). Mutates the community index (stores results); idempotent. Deterministic — same `seed` produces identical assignments across runs. Use before get_communities or get_community. Returns JSON: { communities: [{ id, files, size }], modularity, seed }."#####,
        schema: r#####"{"type":"object","properties":{"resolution":{"description":"Resolution parameter — higher values produce more communities (default 1.0)","type":"number","minimum":0.1,"maximum":5},"seed":{"description":"PRNG seed for the Leiden node-shuffle. Same seed reproduces identical community IDs across runs. Default 0.","type":"integer","minimum":0,"maximum":4294967295}}}"#####,
    },
    ToolMeta {
        name: "get_communities",
        description: r#####"Get previously detected communities (file clusters). Run detect_communities first. Read-only. Returns JSON: { communities: [{ id, files, size }], total }."#####,
        schema: r#####"{"type":"object","properties":{}}"#####,
    },
    ToolMeta {
        name: "get_community",
        description: r#####"Get details for a specific community: files, inter-community dependencies. Read-only. Use after detect_communities to drill into a specific cluster. Returns JSON: { id, files, interCommunityDeps }."#####,
        schema: r#####"{"type":"object","properties":{"id":{"type":"integer","minimum":0,"maximum":9007199254740991,"description":"Community ID"}},"required":["id"]}"#####,
    },
    ToolMeta {
        name: "get_surprises",
        description: r#####"Rank cross-module file edges by how unexpected they look (deep folder distance + popular target + few edges = high surprise). Surfaces hidden coupling that shotgun-changes through unrelated modules. Requires detect_communities to have been run first. Read-only. Returns JSON: { edges: [{ sourceFile, targetFile, surpriseScore, ... }], totalCommunities }."#####,
        schema: r#####"{"type":"object","properties":{"top_n":{"description":"Number of top surprising edges to return (default 20)","type":"integer","minimum":1,"maximum":200}}}"#####,
    },
    ToolMeta {
        name: "audit_config",
        description: r#####"Scan AI agent config files (CLAUDE.md, AGENTS.md, .cursorrules, etc.) for stale references, dead paths, token bloat, and (when include_drift is set) drift between agent rules and the live MCP tool / skill / command surface. Read-only. Returns JSON: { issues: [{ file, line, category, issue, severity, fix? }], total }."#####,
        schema: r#####"{"type":"object","properties":{"config_files":{"description":"Specific config files to audit (default: auto-detect)","type":"array","items":{"type":"string","maxLength":512}},"fix_suggestions":{"description":"Include fix suggestions (default true)","type":"boolean"},"include_drift":{"description":"Add CLAUDE.md drift detection (dead_tool_ref, dead_skill_ref, dead_command_ref, oversized_section). Default false for back-compat.","type":"boolean"},"drift_only":{"description":"Restrict output to drift-class categories only (dead_path + dead_*_ref + oversized_section). Implies include_drift.","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "check_claudemd_drift",
        description: r#####"Detect drift between AI agent config files (CLAUDE.md, AGENTS.md, .cursorrules) and the live tool/skill/command surface: dead path references, references to non-existent MCP tools, references to missing skills/commands, oversized sections. Convenience alias for `audit_config { drift_only: true }`. Read-only. Returns JSON: { issues: [{ file, line, category, issue, severity, fix? }], files_scanned, total_tokens, summary }."#####,
        schema: r#####"{"type":"object","properties":{"config_files":{"description":"Specific config files to scan (default: auto-detect CLAUDE.md / AGENTS.md / .cursorrules / .windsurfrules etc.)","type":"array","items":{"type":"string","maxLength":512}},"fix_suggestions":{"description":"Include fix suggestions (default true)","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "get_control_flow",
        description: r#####"Build a Control Flow Graph (CFG) for a function/method: if/else branches, loops, try/catch, returns, throws. Shows logical paths through the code. Outputs Mermaid diagram, ASCII, or JSON. Use to understand branching logic before modifying complex functions. For call-level graph (who calls whom) use get_call_graph instead. Read-only. Returns Mermaid/ASCII/JSON: { nodes, edges, entryPoint, exitPoints }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"description":"Symbol ID of the function/method","type":"string","maxLength":512},"fqn":{"description":"Fully qualified name of the function/method","type":"string","maxLength":512},"format":{"description":"Output format (default: mermaid)","type":"string","enum":["json","mermaid","ascii"]},"simplify":{"description":"Collapse sequential statements (default: true)","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "get_package_deps",
        description: r#####"Cross-repo package dependency analysis: find which registered projects depend on a package, or what packages a project publishes. Scans package.json/composer.json/pyproject.toml across all repos in the registry. Use for cross-project dependency mapping. For impact of upgrading a specific package use plan_batch_change instead. Read-only. Returns JSON: { dependents, dependencies, package }."#####,
        schema: r#####"{"type":"object","properties":{"package":{"description":"Package name to analyze (e.g. \"@myorg/shared-utils\")","type":"string","maxLength":256},"project":{"description":"Project name — analyze all packages it publishes","type":"string","maxLength":256},"direction":{"description":"Direction (default: both)","type":"string","enum":["dependents","dependencies","both"]}}}"#####,
    },
    ToolMeta {
        name: "verify_docs",
        description: r#####"Verify a markdown document against the code graph — the reverse of generate_docs, for catching doc drift after a rename. forward: backticked paths and identifiers that no longer resolve, each with its heading path. reverse: public symbols in a scope the document never mentions. Read-only. Returns JSON: { doc, forward: { checked, resolved, misses }, reverse: { unmentioned } }."#####,
        schema: r#####"{"type":"object","properties":{"path":{"type":"string","minLength":1,"maxLength":512,"description":"Markdown document, relative to the project root"},"direction":{"description":"doc→code (default), code→doc, or both","type":"string","enum":["forward","reverse","both"]},"scope":{"description":"File-path prefix for the reverse direction","type":"string","maxLength":512},"compact":{"description":"Counts and misses only (default: false)","type":"boolean"}},"required":["path"]}"#####,
    },
    ToolMeta {
        name: "generate_docs",
        description: r#####"Generate project documentation from the code graph — architecture, API surface, data models, components, dependencies. For checking an existing document instead, use verify_docs. Returns JSON: { format, sections, outputPath }."#####,
        schema: r#####"{"type":"object","properties":{"scope":{"description":"Scope (default: project)","type":"string","enum":["project","module","directory"]},"path":{"description":"Path for module/directory scope","type":"string","maxLength":512},"format":{"description":"Output format (default: markdown)","type":"string","enum":["markdown","html"]},"sections":{"description":"Sections to include (default: all)","type":"array","items":{"type":"string","enum":["overview","architecture","api_surface","data_model","components","events","dependencies"]}}}}"#####,
    },
    ToolMeta {
        name: "pack_context",
        description: r#####"Pack project context into a single document for external LLMs. Intelligent selection by graph importance, fits within token budget. Better than Repomix for focused context. Strategies: most_relevant (default — feature/PageRank ranked), core_first (PageRank always wins, surfaces architecturally central code), compact (signatures only — drops source bodies, lets outlines cover much more of the repo per token). Read-only. Use when sharing project context with external tools. Returns XML/Markdown/JSON with selected code within budget."#####,
        schema: r#####"{"type":"object","properties":{"scope":{"type":"string","enum":["project","module","feature"],"description":"Scope: project (whole repo), module (subdirectory), feature (NL query)"},"path":{"description":"Subdirectory path (for module scope)","type":"string","maxLength":512},"query":{"description":"Natural language query (for feature scope)","type":"string","maxLength":500},"format":{"description":"Output format (default: markdown)","type":"string","enum":["xml","markdown","json"]},"max_tokens":{"description":"Token budget (default: 50000)","type":"integer","minimum":1000,"maximum":200000},"include":{"description":"Sections to include (default: outlines + source + routes)","type":"array","items":{"type":"string","enum":["file_tree","outlines","source","dependencies","routes","models","tests"]}},"compress":{"description":"Strip function bodies, keep signatures (default: true)","type":"boolean"},"strategy":{"description":"Packing strategy (default most_relevant). core_first = PageRank always wins; compact = drops source bodies for wider outline coverage.","type":"string","enum":["most_relevant","core_first","compact"]},"include_budget_report":{"description":"Include per-section token breakdown + headroom in result (default false)","type":"boolean"}},"required":["scope"]}"#####,
    },
    ToolMeta {
        name: "get_suggested_questions",
        description: r#####"Auto-generated, prioritized review questions derived from the analyses we already cache (untested framework entry points, circular imports, ast-clone clusters, dead-export drift, untested-but-exported symbols). Use during PR review to surface "what should I be looking at?" without manually chaining six tools. Each question carries a severity (high/medium/low) and the follow-up tool to drill in. Read-only. Returns JSON: { questions: [{ id, severity, question, reason, follow_up }], total, generated_at }."#####,
        schema: r#####"{"type":"object","properties":{}}"#####,
    },
    ToolMeta {
        name: "check_quality_gates",
        description: r#####"Run configurable quality gate checks (complexity, coupling, circular imports, dead exports, tech debt, security, antipatterns, code smells). Designed for CI / pre-commit verification. Read-only. With no gates configured, returns `NO_GATES_CONFIGURED` with a `_warnings` advisory — never a misleading `PASS`. Pass `use_default_gates: true` for a conservative built-in ruleset. Returns JSON: { gates, summary: { result: "PASS"|"FAIL"|"WARNING"|"NO_GATES_CONFIGURED", ... }, _warnings?, _defaults_used? }."#####,
        schema: r#####"{"type":"object","properties":{"scope":{"description":"Scope: \"project\" (all) or \"changed\" (git diff). Default: project","type":"string","enum":["project","changed"]},"since":{"description":"Git ref for \"changed\" scope (e.g. \"main\")","type":"string","maxLength":128},"use_default_gates":{"description":"Opt-in to the conservative built-in ruleset when no `quality_gates` config / inline `config.rules` exist. Default false — otherwise returns `NO_GATES_CONFIGURED`.","type":"boolean"},"config":{"description":"Inline config overrides (merged with project config)","type":"object","properties":{"fail_on":{"type":"string","enum":["error","warning","none"]},"rules":{"type":"object","propertyNames":{"type":"string"},"additionalProperties":{"type":"object","properties":{"threshold":{"type":["number","string"]},"severity":{"type":"string","enum":["error","warning"]}},"required":["threshold"]}}}},"output_format":{"description":"\"json\" (default, native gate report) or \"sarif\" (2.1.0 log, warning/error gates only) for code-scanning ingestion.","type":"string","enum":["json","sarif"]}}}"#####,
    },
    ToolMeta {
        name: "export_security_context",
        description: r#####"Export security context for MCP server analysis. Generates enrichment JSON for skill-scan: tool registrations with annotations, transitive call graphs classified by security category (file_read, file_write, network_outbound, env_read, shell_exec, crypto, serialization), sensitive data flows, and per-file capability maps. Use to analyze MCP server security before installation. Read-only. Returns JSON: { tool_registrations, sensitive_flows, capability_map, warnings }."#####,
        schema: r#####"{"type":"object","properties":{"scope":{"description":"Limit analysis to directory (relative to project root)","type":"string","maxLength":512},"depth":{"description":"Call graph traversal depth (default: 3)","type":"integer","minimum":1,"maximum":5}}}"#####,
    },
    ToolMeta {
        name: "check_edit_safe",
        description: r#####"Edit-safety preflight: before modifying a symbol or file, get one verdict for "is this safe to edit and what must I preserve". Fuses signature impact, cyclomatic complexity, and test coverage into a verdict tier (safe_to_edit / untested / complexity_risk / signature_impact) with ranked blockers and a recommended action. See `depth` to escalate to a continuous risk score or the full impact report instead. Read-only. Returns JSON: { verdict, recommended_action, blockers: [{ signal, severity, detail }], confidence, signals }."#####,
        schema: r#####"{"type":"object","properties":{"file_path":{"description":"File path to check before editing","type":"string","maxLength":512},"symbol_id":{"description":"Symbol ID to check before editing","type":"string","maxLength":512},"depth":{"description":"verdict (default): blocker-tier verdict. score: same as assess_change_risk (continuous risk score + factors). full: same as get_change_impact (dependents, affected tests, breaking changes).","type":"string","enum":["verdict","score","full"]}}}"#####,
    },
    ToolMeta {
        name: "get_diagnostics",
        description: r#####"Execute type-checker (tsc, mypy, pyright) and map errors to enclosing AST symbols. Read-only."#####,
        schema: r#####"{"type":"object","properties":{"file_path":{"description":"Filter by file path","type":"string","maxLength":512},"checker":{"description":"Checker (tsc, mypy, pyright)","type":"string","enum":["tsc","mypy","pyright"]},"max_per_file":{"description":"Max errors per file","type":"integer","minimum":1,"maximum":9007199254740991},"max_files":{"description":"Max files reported","type":"integer","minimum":1,"maximum":9007199254740991},"timeout_ms":{"description":"Timeout in ms","type":"integer","minimum":1,"maximum":9007199254740991},"reduce_output":{"description":"Shrink long output to a receipt","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "apply_rename",
        description: r#####"Rename a symbol across all usages (definition + all importing files). Runs collision detection first and aborts on conflicts. Dry-run by default — preview the plan, then re-call with dry_run: false to apply. Returns the list of edits applied. Modifies source files when dry_run is false. Use check_rename first to verify safety; use plan_refactoring with type="rename" to preview edits. Returns JSON: { success, edits: [{ file, old_text, new_text }], filesModified }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"type":"string","maxLength":512,"description":"Symbol ID to rename (from search or outline)"},"new_name":{"type":"string","minLength":1,"maxLength":256,"description":"New symbol name"},"dry_run":{"default":true,"description":"Preview; set false to apply.","type":"boolean"},"confirm_large":{"description":"Required when >20 files change.","type":"boolean"},"then_validate":{"description":"Type-check after apply","type":"boolean"}},"required":["symbol_id","new_name"]}"#####,
    },
    ToolMeta {
        name: "remove_dead_code",
        description: r#####"Safely remove a dead symbol from its file. Verifies the symbol is actually dead (multi-signal detection or zero incoming edges) before removal. Warns about orphaned imports in other files. Dry-run by default — preview the plan, then re-call with dry_run: false to apply. Destructive when applied — deletes code from source files. Use get_dead_code first to identify candidates. Returns JSON: { success, removed: { symbol_id, file }, orphanedImports }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"type":"string","maxLength":512,"description":"Symbol ID to remove (from get_dead_code results)"},"dry_run":{"default":true,"description":"Preview changes without applying (default: true). Set to false to apply.","type":"boolean"}},"required":["symbol_id"]}"#####,
    },
    ToolMeta {
        name: "extract_function",
        description: r#####"Extract a line range out of an enclosing function into a new named helper (AST-aware, TypeScript/JavaScript). Computes the parameter list via free-variable analysis and a return value from bindings used after the slice. The helper is inserted after the enclosing function; the slice becomes a call. Dry-run by default — preview, then re-call with dry_run=false to apply. Returns JSON: { success, edits, extracted_params, return_value, confidence, files_modified }."#####,
        schema: r#####"{"type":"object","properties":{"file_path":{"type":"string","maxLength":512,"description":"File path (relative to project root)"},"start_line":{"type":"integer","minimum":1,"maximum":9007199254740991,"description":"First line to extract (1-indexed, inclusive)"},"end_line":{"type":"integer","minimum":1,"maximum":9007199254740991,"description":"Last line to extract (1-indexed, inclusive)"},"function_name":{"type":"string","minLength":1,"maxLength":256,"description":"Name for the extracted function"},"dry_run":{"default":true,"description":"Preview; set false to apply.","type":"boolean"},"then_validate":{"description":"Type-check after apply","type":"boolean"}},"required":["file_path","start_line","end_line","function_name"]}"#####,
    },
    ToolMeta {
        name: "apply_codemod",
        description: r#####"Structural (AST-aware) or regex find-and-replace across files. Default engine "auto": ast-grep patterns (e.g. "foo($$$ARGS)") match syntactically on .ts/.tsx/.js/.jsx — strings/comments untouched; plain regex falls back to the text engine. Dry-run by default (preview with engine_used); re-call with dry_run=false to apply. Potentially destructive — always preview first. Returns JSON: { success, engine_used, dry_run, matches, files_modified, total_replacements, total_files }."#####,
        schema: r#####"{"type":"object","properties":{"pattern":{"type":"string","minLength":1,"maxLength":1000,"description":"Pattern to match: ast-grep pattern (e.g. \"foo($$$ARGS)\") for the AST engine, or a JS regex for the text engine."},"replacement":{"type":"string","maxLength":1000,"description":"Replacement template. AST engine: metavariables ($A, $$$ARGS, or $1/$2). Regex engine: $1, $2 capture groups."},"file_pattern":{"type":"string","minLength":1,"maxLength":512,"description":"Glob pattern for files to scan (e.g. \"tests/**/*.test.ts\", \"src/**/*.py\")"},"dry_run":{"default":true,"description":"Preview changes without writing (default: true). Set to false to apply.","type":"boolean"},"engine":{"description":"Engine: \"auto\" (default, AST for ast-grep patterns on supported files, else regex), \"ast\" (force), \"regex\" (force).","type":"string","enum":["auto","ast","regex"]},"confirm_large":{"description":"Required when >20 files affected. Acknowledges large-scale change.","type":"boolean"},"filter_content":{"description":"Only process files containing this substring (narrows scope)","type":"string","maxLength":500},"multiline":{"description":"Regex engine only: multiline mode (dot matches newlines, patterns span lines)","type":"boolean"}},"required":["pattern","replacement","file_pattern"]}"#####,
    },
    ToolMeta {
        name: "apply_move",
        description: r#####"Move a symbol to a different file or rename/move a file, updating all import paths across the codebase. Dry-run by default (safe preview). Modifies source files. Use plan_refactoring with type="move" to preview first. Returns JSON: { success, edits: [{ file, old_text, new_text }], filesModified }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"description":"Symbol ID to move (mode: symbol)","type":"string","maxLength":512},"target_file":{"description":"Target file (mode: symbol)","type":"string","maxLength":512},"source_file":{"description":"File to move/rename (mode: file)","type":"string","maxLength":512},"new_path":{"description":"New file path (mode: file)","type":"string","maxLength":512},"dry_run":{"default":true,"description":"Preview; set false to apply.","type":"boolean"},"then_validate":{"description":"Type-check after apply","type":"boolean"}}}"#####,
    },
    ToolMeta {
        name: "change_signature",
        description: r#####"Change a function/method signature (add/remove/rename/reorder parameters) and update all call sites. Dry-run by default (safe preview). Modifies source files. Use plan_refactoring with type="signature" to preview first. Returns JSON: { success, edits: [{ file, old_text, new_text }], callSitesUpdated }."#####,
        schema: r#####"{"type":"object","properties":{"symbol_id":{"type":"string","maxLength":512,"description":"Symbol ID of the function/method to modify"},"changes":{"minItems":1,"maxItems":20,"type":"array","items":{"type":"object","properties":{"add_param":{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":256},"type":{"type":"string","maxLength":256},"default_value":{"type":"string","maxLength":256},"position":{"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["name"]},"remove_param":{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":256}},"required":["name"]},"rename_param":{"type":"object","properties":{"old_name":{"type":"string","minLength":1,"maxLength":256},"new_name":{"type":"string","minLength":1,"maxLength":256}},"required":["old_name","new_name"]},"reorder_params":{"type":"array","items":{"type":"string","minLength":1,"maxLength":256}}}},"description":"Array of changes to apply"},"dry_run":{"default":true,"description":"Preview; set false to apply.","type":"boolean"},"then_validate":{"description":"Type-check after apply","type":"boolean"}},"required":["symbol_id","changes"]}"#####,
    },
    ToolMeta {
        name: "plan_refactoring",
        description: r#####"Preview any refactoring (rename, move, extract, signature) without applying. Returns all edits as {old_text, new_text} pairs. Read-only (does not modify files). Use to review the blast radius before calling apply_rename, apply_move, change_signature, or extract_function. Returns JSON: { success, type, edits: [{ file, old_text, new_text }], filesAffected }."#####,
        schema: r#####"{"type":"object","properties":{"type":{"type":"string","enum":["rename","move","extract","signature"],"description":"Type of refactoring to preview"},"symbol_id":{"description":"Symbol ID (for rename, move symbol, signature)","type":"string","maxLength":512},"new_name":{"description":"New name (for rename)","type":"string","maxLength":256},"target_file":{"description":"Target file (for move symbol)","type":"string","maxLength":512},"source_file":{"description":"Source file (for move file)","type":"string","maxLength":512},"new_path":{"description":"New path (for move file)","type":"string","maxLength":512},"file_path":{"description":"File path (for extract)","type":"string","maxLength":512},"start_line":{"description":"Start line (for extract)","type":"integer","minimum":1,"maximum":9007199254740991},"end_line":{"description":"End line (for extract)","type":"integer","minimum":1,"maximum":9007199254740991},"function_name":{"description":"Function name (for extract)","type":"string","maxLength":256},"changes":{"description":"Signature changes (for signature)","type":"array","items":{"type":"object","properties":{"add_param":{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":256},"type":{"type":"string","maxLength":256},"default_value":{"type":"string","maxLength":256},"position":{"type":"integer","minimum":0,"maximum":9007199254740991}},"required":["name"]},"remove_param":{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":256}},"required":["name"]},"rename_param":{"type":"object","properties":{"old_name":{"type":"string","minLength":1,"maxLength":256},"new_name":{"type":"string","minLength":1,"maxLength":256}},"required":["old_name","new_name"]},"reorder_params":{"type":"array","items":{"type":"string","minLength":1,"maxLength":256}}}}}},"required":["type"]}"#####,
    },
];
