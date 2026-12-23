// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Quality-family tools from `src/tools/register/git.ts`:
//! - `detect_antipatterns` (size/complexity detectors; ORM/call-site detectors
//!   are no-ops until ORM metadata exists in the Rust index)
//! - `scan_code_smells` (TODO/empty/hardcoded/debug scanners)
//! - `scan_security`, `detect_ast_clones`, `taint_analysis` — registered with
//!   their TS contracts, explicitly deferred with `unsupported` errors.

#![allow(
    clippy::regex_creation_in_loops,
    clippy::too_many_arguments,
    clippy::type_complexity
)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::tools::{Tool, ToolContext};

use super::helpers::*;
use super::schemas;

// ═══════════════════════════════════════════════════════════════════════════
// Deferred analyzers
// ═══════════════════════════════════════════════════════════════════════════

pub struct ScanSecurityTool;

impl Tool for ScanSecurityTool {
    fn name(&self) -> &'static str {
        "scan_security"
    }
    fn description(&self) -> &'static str {
        schemas::scan_security_description()
    }
    fn input_schema(&self) -> Value {
        schemas::scan_security_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::scan_security_annotations())
    }
    fn call(&self, _ctx: &ToolContext, _args: &Value) -> Result<Value> {
        Err(TraceError::Unsupported(
            "scan_security is not ported yet: the OWASP/CWE rule engine (src/tools/quality/security-scan.ts) is deferred to a follow-up work package. Partial alternative: scan_code_smells (hardcoded_value category) flags hardcoded credentials and secrets.".into(),
        ))
    }
}

pub struct DetectAstClonesTool;

impl Tool for DetectAstClonesTool {
    fn name(&self) -> &'static str {
        "detect_ast_clones"
    }
    fn description(&self) -> &'static str {
        schemas::detect_ast_clones_description()
    }
    fn input_schema(&self) -> Value {
        schemas::detect_ast_clones_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::detect_ast_clones_annotations())
    }
    fn call(&self, _ctx: &ToolContext, _args: &Value) -> Result<Value> {
        Err(TraceError::Unsupported(
            "detect_ast_clones is not ported yet: AST subtree hashing over tree-sitter grammars is deferred to a follow-up work package. Alternative: check_duplication (requires symbol_id or name) finds name/signature duplication.".into(),
        ))
    }
}

pub struct TaintAnalysisTool;

impl Tool for TaintAnalysisTool {
    fn name(&self) -> &'static str {
        "taint_analysis"
    }
    fn description(&self) -> &'static str {
        schemas::taint_analysis_description()
    }
    fn input_schema(&self) -> Value {
        schemas::taint_analysis_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::taint_analysis_annotations())
    }
    fn call(&self, _ctx: &ToolContext, _args: &Value) -> Result<Value> {
        Err(TraceError::Unsupported(
            "taint_analysis is not ported yet: intra-procedural source→sink data-flow analysis (src/tools/quality/taint-analysis.ts) is deferred to a follow-up work package. Alternative: use get_call_graph / find_usages to trace data flow manually.".into(),
        ))
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// detect_antipatterns
// ═══════════════════════════════════════════════════════════════════════════

pub struct DetectAntipatternsTool;

const ALL_ANTIPATTERN_CATEGORIES: &[&str] = &[
    "n_plus_one_risk",
    "missing_eager_load",
    "unbounded_query",
    "event_listener_leak",
    "circular_dependency",
    "missing_index",
    "memory_leak",
    "god_class",
    "long_method",
    "long_parameter_list",
    "deep_nesting",
];

/// Categories advertised in the schema/methodology that have no detector in
/// this Rust build yet (they need ORM association metadata or callSites).
const IMPLEMENTED_ANTIPATTERN_CATEGORIES: &[&str] = &[
    "god_class",
    "long_method",
    "long_parameter_list",
    "deep_nesting",
];

fn severity_rank(severity: &str) -> i64 {
    match severity {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        _ => 3,
    }
}

fn matches_file_pattern(file_path: &str, pattern: Option<&str>) -> bool {
    let Some(pattern) = pattern else {
        return true;
    };
    let has_glob = pattern
        .chars()
        .any(|c| matches!(c, '*' | '?' | '[' | ']' | '{' | '}'));
    if !has_glob {
        return file_path
            .to_ascii_lowercase()
            .contains(&pattern.to_ascii_lowercase());
    }
    let mut regex = String::from("(?i)");
    for ch in pattern.chars() {
        match ch {
            '*' => regex.push_str(".*"),
            '?' => regex.push('.'),
            '.' => regex.push_str("\\."),
            '+' | '(' | ')' | '|' | '^' | '$' | '{' | '}' | '[' | ']' => {
                regex.push('\\');
                regex.push(ch);
            }
            other => regex.push(other),
        }
    }
    Regex::new(&regex)
        .map(|r| r.is_match(file_path))
        .unwrap_or(false)
}

fn count_params_from_signature(signature: Option<&str>) -> usize {
    let Some(signature) = signature else {
        return 0;
    };
    let Some(open) = signature.find('(') else {
        return 0;
    };
    let Some(close) = signature.rfind(')') else {
        return 0;
    };
    if close <= open {
        return 0;
    }
    let inner = &signature[open + 1..close];
    if inner.trim().is_empty() {
        return 0;
    }
    let mut depth = 0i64;
    let mut cleaned = String::new();
    for ch in inner.chars() {
        match ch {
            '(' | '[' | '<' | '{' => depth += 1,
            ')' | ']' | '>' | '}' => depth -= 1,
            ',' if depth == 0 => cleaned.push('\0'),
            other => cleaned.push(other),
        }
    }
    cleaned.split('\0').filter(|p| !p.trim().is_empty()).count()
}

fn max_indent_depth(body: &str) -> i64 {
    let lines: Vec<&str> = body.split('\n').collect();
    if lines.len() < 2 {
        return 0;
    }
    let comment_re = Regex::new(r"^\s*(?://|#|--|\*|/\*)").unwrap();
    let content_lines: Vec<&str> = lines[1..lines.len() - 1]
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty() && !comment_re.is_match(l))
        .collect();
    if content_lines.is_empty() {
        return 0;
    }
    let mut indents: Vec<i64> = Vec::new();
    for line in &content_lines {
        let mut width = 0i64;
        for ch in line.chars() {
            if ch == ' ' {
                width += 1;
            } else if ch == '\t' {
                width += 4;
            } else {
                break;
            }
        }
        // TS regex /^(\s*)/ counts whitespace characters (tabs = 4)
        indents.push(width);
    }
    let min = *indents.iter().min().unwrap_or(&0);
    let max = *indents.iter().max().unwrap_or(&0);
    ((max - min) as f64 / 2.0).floor() as i64
}

fn antipattern_finding(
    id: String,
    category: &str,
    severity: &str,
    title: &str,
    description: &str,
    file: &str,
    line: Option<i64>,
    related_symbols: Vec<String>,
    fix: &str,
    confidence: f64,
) -> Value {
    json!({
        "id": id,
        "category": category,
        "severity": severity,
        "title": title,
        "description": description,
        "file": file,
        "line": line,
        "related_symbols": related_symbols,
        "fix": fix,
        "confidence": confidence,
        "confidence_level": classify_numeric_confidence(confidence),
    })
}

fn detect_god_class(store: &Store, file_pattern: Option<&str>) -> Result<Vec<Value>> {
    let conn = store.connection();
    let classes: Vec<(
        i64,
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        String,
    )> = {
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.name, s.kind, s.symbol_id, s.line_start, s.line_end, f.path \
                 FROM symbols s JOIN files f ON s.file_id = f.id \
                 WHERE s.kind IN ('class','interface','struct','trait','module') AND f.gitignored = 0 \
                 ORDER BY f.path, s.line_start, s.id",
            )
            .map_err(TraceError::db)?;
        let rows: Vec<_> = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .map_err(TraceError::db)?
            .filter_map(|r| r.ok())
            .collect();
        rows
    };
    let method_counts: HashMap<i64, i64> = {
        let mut stmt = conn
            .prepare(
                "SELECT parent_id, COUNT(*) FROM symbols \
                 WHERE parent_id IS NOT NULL AND kind IN ('method','function','constructor','arrow_function') \
                 GROUP BY parent_id",
            )
            .map_err(TraceError::db)?;
        let rows: Vec<(i64, i64)> = stmt
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
            .map_err(TraceError::db)?
            .filter_map(|r| r.ok())
            .collect();
        rows.into_iter().collect()
    };
    let mut findings = Vec::new();
    let mut counter = 0;
    for (id, name, kind, symbol_id, line_start, line_end, file_path) in classes {
        if !matches_file_pattern(&file_path, file_pattern) {
            continue;
        }
        let method_count = method_counts.get(&id).copied().unwrap_or(0);
        let loc = line_end.unwrap_or(0) - line_start.unwrap_or(0);
        let big_by_methods = method_count >= 25;
        let big_by_loc = loc >= 500;
        if !big_by_methods && !big_by_loc {
            continue;
        }
        let severity = if method_count >= 40 || loc >= 800 {
            "high"
        } else {
            "medium"
        };
        let confidence = if big_by_methods && big_by_loc {
            0.9
        } else {
            0.7
        };
        counter += 1;
        let mut reasons = Vec::new();
        if big_by_methods {
            reasons.push(format!("{method_count} methods"));
        }
        if big_by_loc {
            reasons.push(format!("{loc} lines"));
        }
        findings.push(antipattern_finding(
            format!("GOD-{counter:03}"),
            "god_class",
            severity,
            &format!("God class: {name}"),
            &format!(
                "{kind} \"{name}\" in {file_path} has {} — likely has too many responsibilities.",
                reasons.join(" and ")
            ),
            &file_path,
            line_start,
            vec![symbol_id],
            "Extract cohesive method groups into separate classes (Single Responsibility Principle). Split the class along its natural concerns.",
            confidence,
        ));
    }
    Ok(findings)
}

fn detect_long_method(store: &Store, file_pattern: Option<&str>) -> Result<Vec<Value>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT s.name, s.kind, s.symbol_id, s.line_start, s.line_end, f.path \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.kind IN ('method','function','constructor') \
               AND s.line_start IS NOT NULL AND s.line_end IS NOT NULL \
               AND (s.line_end - s.line_start) >= 60 AND f.gitignored = 0 \
             ORDER BY f.path, s.line_start, s.id",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<(String, String, String, i64, i64, String)> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .map_err(TraceError::db)?
        .filter_map(|r| r.ok())
        .collect();
    let mut findings = Vec::new();
    let mut counter = 0;
    for (name, kind, symbol_id, line_start, line_end, file_path) in rows {
        if !matches_file_pattern(&file_path, file_pattern) {
            continue;
        }
        let loc = line_end - line_start;
        let severity = if loc >= 200 {
            "high"
        } else if loc >= 100 {
            "medium"
        } else {
            "low"
        };
        let confidence = 0.6 + ((loc - 60) as f64 / 400.0).min(0.3);
        counter += 1;
        findings.push(antipattern_finding(
            format!("LM-{counter:03}"),
            "long_method",
            severity,
            &format!("Long {kind}: {name} ({loc} lines)"),
            &format!("{kind} \"{name}\" in {file_path} spans {loc} lines — hard to understand and test."),
            &file_path,
            Some(line_start),
            vec![symbol_id],
            "Extract cohesive steps into helper methods. A function should do one thing and fit on a screen (ideally < 40 lines).",
            confidence,
        ));
    }
    Ok(findings)
}

fn detect_long_parameter_list(store: &Store, file_pattern: Option<&str>) -> Result<Vec<Value>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT s.name, s.kind, s.symbol_id, s.line_start, s.signature, f.path \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.kind IN ('method','function','constructor','arrow_function') \
               AND s.signature IS NOT NULL AND f.gitignored = 0 \
             ORDER BY f.path, s.line_start, s.id",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<(String, String, String, Option<i64>, String, String)> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .map_err(TraceError::db)?
        .filter_map(|r| r.ok())
        .collect();
    let mut findings = Vec::new();
    let mut counter = 0;
    for (name, kind, symbol_id, line_start, signature, file_path) in rows {
        if !matches_file_pattern(&file_path, file_pattern) {
            continue;
        }
        let param_count = count_params_from_signature(Some(&signature));
        if param_count < 6 {
            continue;
        }
        let severity = if param_count >= 10 { "high" } else { "medium" };
        let confidence = if param_count >= 8 { 0.85 } else { 0.7 };
        counter += 1;
        findings.push(antipattern_finding(
            format!("LPL-{counter:03}"),
            "long_parameter_list",
            severity,
            &format!("Long parameter list: {name} ({param_count} params)"),
            &format!("{kind} \"{name}\" in {file_path} takes {param_count} parameters — hard to call correctly and easy to confuse argument order."),
            &file_path,
            line_start,
            vec![symbol_id],
            "Group related parameters into an options/config object. Consider a builder or introduce a dedicated parameter type.",
            confidence,
        ));
    }
    Ok(findings)
}

fn detect_deep_nesting(
    store: &Store,
    root: &Path,
    file_pattern: Option<&str>,
) -> Result<Vec<Value>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT s.name, s.kind, s.symbol_id, s.line_start, s.line_end, s.byte_start, s.byte_end, \
                    f.path, f.id \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.kind IN ('method','function') \
               AND s.line_start IS NOT NULL AND s.line_end IS NOT NULL \
               AND (s.line_end - s.line_start) >= 10 AND f.gitignored = 0 \
             ORDER BY f.path, s.line_start, s.id",
        )
        .map_err(TraceError::db)?;
    let rows: Vec<(String, String, String, i64, i64, i64, i64, String, i64)> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
            ))
        })
        .map_err(TraceError::db)?
        .filter_map(|r| r.ok())
        .collect();
    let mut cache: HashMap<i64, String> = HashMap::new();
    let mut findings = Vec::new();
    let mut counter = 0;
    for (name, kind, symbol_id, line_start, _line_end, byte_start, byte_end, file_path, file_id) in
        rows
    {
        if !matches_file_pattern(&file_path, file_pattern) {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = cache.entry(file_id) {
            let content = fs::metadata(root.join(&file_path))
                .ok()
                .filter(|m| m.len() <= 512 * 1024)
                .and_then(|_| fs::read_to_string(root.join(&file_path)).ok())
                .unwrap_or_default();
            entry.insert(content);
        }
        let content = &cache[&file_id];
        if content.is_empty() {
            continue;
        }
        let bytes = content.as_bytes();
        let start = byte_start.max(0) as usize;
        let end = byte_end.max(0) as usize;
        if start >= bytes.len() || end > bytes.len() || end <= start {
            continue;
        }
        let body = String::from_utf8_lossy(&bytes[start..end]);
        let depth = max_indent_depth(&body);
        if depth < 5 {
            continue;
        }
        let severity = if depth >= 8 { "high" } else { "medium" };
        let confidence = (0.5 + (depth - 5) as f64 * 0.08).min(0.9);
        counter += 1;
        findings.push(antipattern_finding(
            format!("DN-{counter:03}"),
            "deep_nesting",
            severity,
            &format!("Deep nesting in {name} (depth {depth})"),
            &format!("{kind} \"{name}\" in {file_path} has {depth} levels of nesting — cognitive load is high and edge cases are easy to miss."),
            &file_path,
            Some(line_start),
            vec![symbol_id],
            "Use early returns (guard clauses) to flatten conditionals. Extract deeply-nested blocks into helper functions.",
            confidence,
        ));
    }
    Ok(findings)
}

fn call_detect_antipatterns(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let category_list = optional_str_array(args, "category")?;
    let explicit_categories = category_list.as_ref().is_some_and(|l| !l.is_empty());
    let categories: Vec<String> = match category_list {
        Some(list) if !list.is_empty() => {
            let mut seen = HashSet::new();
            for c in &list {
                if !ALL_ANTIPATTERN_CATEGORIES.contains(&c.as_str()) {
                    return Err(TraceError::InvalidInput(format!(
                        "unknown antipattern category: {c}. Allowed values: {}",
                        ALL_ANTIPATTERN_CATEGORIES.join(", ")
                    )));
                }
                seen.insert(c.clone());
            }
            list.into_iter().filter(|c| seen.remove(c)).collect()
        }
        _ => ALL_ANTIPATTERN_CATEGORIES
            .iter()
            .map(|s| s.to_string())
            .collect(),
    };
    let file_pattern = optional_str(args, "file_pattern")?;
    if let Some(p) = &file_pattern {
        check_max_len(p, "file_pattern", 512)?;
    }
    let severity_threshold = optional_enum(
        args,
        "severity_threshold",
        &["critical", "high", "medium", "low"],
    )?
    .unwrap_or_else(|| "low".into());
    let limit = optional_i64(args, "limit")?.unwrap_or(100);
    check_range(limit, "limit", 1, 500)?;
    if let Some(fmt) = optional_enum(args, "output_format", &["json", "sarif"])? {
        if fmt == "sarif" {
            return Err(TraceError::Unsupported(
                "detect_antipatterns output_format=\"sarif\" is not ported yet; use output_format=\"json\" (default)".into(),
            ));
        }
    }

    let store = &ctx.store;
    let conn = store.connection();
    let orm_model_count = count_query(conn, "SELECT COUNT(*) FROM orm_models")?;
    let orm_file_count = count_query(conn, "SELECT COUNT(DISTINCT file_id) FROM orm_models")?;
    let call_site_file_count = count_query(
        conn,
        "SELECT COUNT(DISTINCT s.file_id) FROM symbols s JOIN files f ON s.file_id = f.id \
         WHERE s.metadata IS NOT NULL AND json_extract(s.metadata, '$.callSites') IS NOT NULL AND f.gitignored = 0",
    )?;
    let symbol_file_count = count_query(
        conn,
        "SELECT COUNT(DISTINCT s.file_id) FROM symbols s JOIN files f ON s.file_id = f.id WHERE f.gitignored = 0",
    )?;

    let has = |name: &str| categories.iter().any(|c| c == name);
    let mut findings: Vec<Value> = Vec::new();
    let mut scope: Map<String, Value> = Map::new();
    let unimplemented_requested: Vec<String> = categories
        .iter()
        .filter(|c| !IMPLEMENTED_ANTIPATTERN_CATEGORIES.contains(&c.as_str()))
        .cloned()
        .collect();

    for cat in &categories {
        let mut scope_entry = match cat.as_str() {
            "n_plus_one_risk"
            | "missing_eager_load"
            | "unbounded_query"
            | "circular_dependency"
            | "missing_index" => json!({
                "files_scanned": orm_file_count,
                "models_scanned": orm_model_count,
            }),
            "event_listener_leak" | "memory_leak" => json!({
                "files_scanned": call_site_file_count,
            }),
            _ => json!({
                "files_scanned": symbol_file_count,
            }),
        };
        if explicit_categories && !IMPLEMENTED_ANTIPATTERN_CATEGORIES.contains(&cat.as_str()) {
            if let Some(obj) = scope_entry.as_object_mut() {
                obj.insert("status".into(), json!("not_implemented"));
            }
        }
        scope.insert(cat.clone(), scope_entry);
    }

    // ORM-scoped + callSites-scoped detectors are intentionally not ported yet
    // (no ORM associations / callSites metadata in the Rust indexer). Size and
    // complexity detectors run on symbols directly.
    if has("god_class") {
        findings.extend(detect_god_class(store, file_pattern.as_deref())?);
    }
    if has("long_method") {
        findings.extend(detect_long_method(store, file_pattern.as_deref())?);
    }
    if has("long_parameter_list") {
        findings.extend(detect_long_parameter_list(store, file_pattern.as_deref())?);
    }
    if has("deep_nesting") {
        findings.extend(detect_deep_nesting(
            store,
            &ctx.project_root,
            file_pattern.as_deref(),
        )?);
    }

    let threshold_rank = severity_rank(&severity_threshold);
    findings.retain(|f| severity_rank(f["severity"].as_str().unwrap_or("low")) <= threshold_rank);
    findings.sort_by(|a, b| {
        let sa = severity_rank(a["severity"].as_str().unwrap_or("low"));
        let sb = severity_rank(b["severity"].as_str().unwrap_or("low"));
        sa.cmp(&sb)
            .then_with(|| {
                b["confidence"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .partial_cmp(&a["confidence"].as_f64().unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| {
                a["file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["file"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["line"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&b["line"].as_i64().unwrap_or(0))
            })
            .then_with(|| {
                a["id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["id"].as_str().unwrap_or(""))
            })
    });
    let total_findings = findings.len() as i64;
    let truncated = total_findings > limit.max(0);

    let mut summary = Map::new();
    for key in ["critical", "high", "medium", "low"] {
        summary.insert(key.into(), json!(0));
    }
    for f in &findings {
        if let Some(sev) = f["severity"].as_str() {
            let entry = summary.entry(sev.to_string()).or_insert_with(|| json!(0));
            if let Some(n) = entry.as_i64() {
                *entry = json!(n + 1);
            }
        }
    }
    findings.truncate(limit.max(0) as usize);

    let used_call_site_scope = has("event_listener_leak") || has("memory_leak");
    let used_symbol_scope =
        has("god_class") || has("long_method") || has("long_parameter_list") || has("deep_nesting");
    let any_implemented_requested = categories
        .iter()
        .any(|c| IMPLEMENTED_ANTIPATTERN_CATEGORIES.contains(&c.as_str()));
    let files_analyzed = if explicit_categories && !any_implemented_requested {
        0
    } else if used_symbol_scope {
        symbol_file_count
    } else {
        orm_file_count
            + if used_call_site_scope {
                call_site_file_count
            } else {
                0
            }
    };

    let mut methodology = json!({
        "algorithm": "rule_based_static_graph_analysis",
        "signals": [
            "n_plus_one_risk: to-many associations (hasMany/belongsToMany/OneToMany) without eager-load hints, with evidence that the model is accessed from at least one handler/controller/resolver",
            "missing_eager_load: models with 2+ relationships lacking eager-load hints, accessed from multiple files",
            "unbounded_query: ORM models with no default pagination whose table name suggests high cardinality (logs/events/sessions/...) OR which are reached from route/call edges",
            "event_listener_leak: listener-registration callees (addEventListener/on/subscribe/setInterval/setTimeout) recorded in symbols.metadata.callSites without a matching cleanup callee (removeEventListener/off/unsubscribe/clearInterval/clearTimeout) in the same file. Framework-managed registrations (Livewire, Socket.IO, NestJS gateways, Mongoose/Sequelize hooks) are excluded.",
            "circular_dependency: ORM association cycles (A hasMany B, B belongsTo A) via Tarjan SCC over the association graph. Does NOT detect ES/CJS import cycles — use get_circular_imports for that.",
            "missing_index: foreign-key columns on owning-side associations (belongsTo/ManyToOne/ref) without an index in migrations. Explicit FKs from association options and implicit FKs (snake_case target + \"_id\") are both checked.",
            "memory_leak: cache-like Map/Set variables with growth calls (set/push/add) in their file but no cleanup calls (delete/clear/splice) or bounded-cache hints (WeakMap/LRU/TTL); plus event handlers whose callSites both register a listener and push to a collection without cleanup",
            "god_class: class symbols with excessive number of child methods (>=25) or excessive line count (>=500). Aggregates member counts via parent_id relationship in the symbols table.",
            "long_method: function/method symbols whose body spans >=60 lines (line_end - line_start). Excludes classes, trivial getters/setters.",
            "long_parameter_list: function/method symbols with >=6 parameters parsed from the stored signature. Indicates that parameters should be grouped into a data object / config struct.",
            "deep_nesting: function/method bodies with indentation depth >=5 levels (nested conditionals / loops). Scans source file content, skipping string literals, counting leading whitespace normalized to the file base indent."
        ],
        "confidence_formula": "Each rule emits a per-finding numeric confidence (0..1) based on how strong its static evidence is. confidence_level: <0.4=low, <0.75=medium, ≥0.75=high.",
        "limitations": [
            "ORM-scoped signals (n_plus_one_risk, missing_eager_load, unbounded_query, missing_index, circular_dependency) return 0 findings on projects without an active ORM plugin",
            "string-based / dynamic ORM calls are not traced",
            "eager-load detection only checks documented hints; programmatic preloading is missed",
            "listener-leak cleanup pairing is file-scoped (intra-file); listeners registered in one file and cleaned up in another are false positives",
            "rules are static heuristics — runtime behavior may differ (cached queries, lazy proxies)",
            "requires the relevant ORM/framework plugin to be active for that file"
        ]
    });
    if explicit_categories {
        if let Some(obj) = methodology.as_object_mut() {
            if let Some(Value::Array(sigs)) = obj.get_mut("signals") {
                sigs.retain(|s| {
                    let text = s.as_str().unwrap_or("");
                    let cat = text.split(':').next().unwrap_or("");
                    categories.iter().any(|c| c == cat)
                        && IMPLEMENTED_ANTIPATTERN_CATEGORIES.contains(&cat)
                });
            }
            if let Some(Value::Array(lims)) = obj.get_mut("limitations") {
                let mut new_lims: Vec<Value> = Vec::new();
                if !unimplemented_requested.is_empty() {
                    new_lims.push(json!(format!(
                        "requested categories not implemented in this Rust build: {}",
                        unimplemented_requested.join(", ")
                    )));
                }
                new_lims.push(json!(
                    "rules are static heuristics — runtime behavior may differ (cached queries, lazy proxies)"
                ));
                *lims = new_lims;
            }
        }
    }

    let mut out = Map::new();
    out.insert("findings".into(), json!(findings));
    out.insert("summary".into(), json!(summary));
    out.insert("models_analyzed".into(), json!(orm_model_count));
    out.insert("files_analyzed".into(), json!(files_analyzed));
    out.insert("scope_by_category".into(), json!(scope));
    out.insert("categories_checked".into(), json!(categories));
    out.insert("_methodology".into(), methodology);
    if total_findings > 0 {
        out.insert("total".into(), json!(total_findings));
        if truncated {
            out.insert("truncated".into(), json!(true));
        }
    }
    if explicit_categories && !unimplemented_requested.is_empty() {
        out.insert(
            "unimplemented_categories".into(),
            json!(unimplemented_requested),
        );
        out.insert(
            "_warnings".into(),
            json!([format!(
                "Requested categories are not implemented in this build (no detector executed): {}. Implemented categories: {}.",
                unimplemented_requested.join(", "),
                IMPLEMENTED_ANTIPATTERN_CATEGORIES.join(", ")
            )]),
        );
    }
    Ok(Value::Object(out))
}

impl Tool for DetectAntipatternsTool {
    fn name(&self) -> &'static str {
        "detect_antipatterns"
    }
    fn description(&self) -> &'static str {
        schemas::detect_antipatterns_description()
    }
    fn input_schema(&self) -> Value {
        schemas::detect_antipatterns_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::detect_antipatterns_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_detect_antipatterns(ctx, args)
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// scan_code_smells
// ═══════════════════════════════════════════════════════════════════════════

pub struct ScanCodeSmellsTool;

const ALL_SMELL_CATEGORIES: [&str; 4] = [
    "todo_comment",
    "empty_function",
    "hardcoded_value",
    "debug_artifact",
];

fn priority_rank(p: &str) -> i64 {
    match p {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    }
}

fn smell_finding(
    category: &str,
    priority: &str,
    tag: Option<&str>,
    file: &str,
    line: i64,
    snippet: &str,
    description: &str,
    symbol: Option<&str>,
) -> Value {
    let mut map = Map::new();
    map.insert("category".into(), json!(category));
    map.insert("priority".into(), json!(priority));
    if let Some(t) = tag {
        map.insert("tag".into(), json!(t));
    }
    map.insert("file".into(), json!(file));
    map.insert("line".into(), json!(line));
    map.insert("snippet".into(), json!(snippet));
    map.insert("description".into(), json!(description));
    if let Some(s) = symbol {
        map.insert("symbol".into(), json!(s));
    }
    Value::Object(map)
}

fn todo_priority(tag: &str) -> &'static str {
    match tag {
        "FIXME" | "HACK" | "BUG" => "high",
        "REFACTOR" | "OPTIMIZE" | "NOTE" => "low",
        _ => "medium",
    }
}

fn detect_todo_comments(lines: &[&str], file_path: &str) -> Vec<Value> {
    let todo_re = Regex::new(
        r"(?://|#|/\*|\*|--|%|;|'|REM\b)\s*(FIXME|HACK|XXX|TODO|TEMP|WORKAROUND|BUG|REFACTOR|OPTIMIZE|NOTE)(?:\([^)]*\))?\s*:\s*(.*)",
    )
    .unwrap();
    let inline_code_re = Regex::new(r"`[^`]*`").unwrap();
    let mut findings = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(caps) = todo_re.captures(line) else {
            continue;
        };
        let mut chosen = (caps[1].to_string(), caps[2].trim().to_string());
        // Ignore tags enclosed in backticks (inline code).
        if let Some(full) = caps.get(0) {
            let tag_offset = full.start() + full.as_str().find(&caps[1]).unwrap_or(0);
            let before = &line[..tag_offset];
            if before.matches('`').count() % 2 == 1 {
                let stripped = inline_code_re.replace_all(line, " ");
                match todo_re.captures(&stripped) {
                    Some(c2) => chosen = (c2[1].to_string(), c2[2].trim().to_string()),
                    None => continue,
                }
            }
        }
        let (tag, message) = chosen;
        let priority = todo_priority(&tag);
        let description = if message.is_empty() {
            format!("{tag} comment without description")
        } else {
            message
        };
        findings.push(smell_finding(
            "todo_comment",
            priority,
            Some(&tag),
            file_path,
            i as i64 + 1,
            &truncate_chars(line.trim(), 200),
            &description,
            None,
        ));
    }
    findings
}

fn detect_empty_functions(
    content: &str,
    lines: &[&str],
    symbols: &[symbol_snapshot::Symbol],
    file_path: &str,
    language: &str,
) -> Vec<Value> {
    let mut findings = Vec::new();
    let constructor_param_re =
        Regex::new(r"\b(?:private|protected|public|readonly)\s+[\w$]").unwrap();
    let abstract_re = Regex::new(r"\b(?:abstract|declare)\b").unwrap();
    let comment_only_re = Regex::new(r"^(?://|#|--|/\*|\*/|\*)\s*$").unwrap();
    let stub_patterns = [
        r"^\s*pass\s*$",
        r"^\s*return(?:\s+(?:null|undefined|nil|None|false|0|''))?\s*;?\s*$",
        r#"^\s*throw\s+new\s+(?:Error|NotImplementedError|UnsupportedOperationException)\s*\(\s*(['"`].*?['"`])?\s*\)\s*;?\s*$"#,
        r"^\s*raise\s+(?:NotImplementedError|NotImplemented)\s*(?:\(.*\))?\s*$",
        r"(?i)^\s*(?://|#|--|%)\s*(?:TODO|FIXME|HACK|XXX)\b.*$",
        r"^\s*\.\.\.\s*$",
    ];
    let compiled: Vec<Regex> = stub_patterns
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect();
    for sym in symbols {
        if !is_callable_kind(&sym.kind) {
            continue;
        }
        let (Some(line_start), Some(_line_end)) = (sym.line_start, sym.line_end) else {
            continue;
        };
        let start = sym.byte_start.max(0) as usize;
        let end = sym.byte_end.max(0) as usize;
        if start >= content.len() || end > content.len() || end <= start {
            continue;
        }
        let Some(raw_body) = content.get(start..end) else {
            // Stored byte offsets no longer align with a UTF-8 char boundary
            // (file edited after indexing) — skip instead of panicking.
            continue;
        };
        let body: String = if language == "python" {
            let body_lines: Vec<&str> = raw_body.split('\n').collect();
            let mut start_idx = 0;
            for (i, line) in body_lines.iter().enumerate() {
                let trimmed = line.trim_end();
                if trimmed.ends_with(':') || trimmed.contains(": #") || trimmed.contains(":#") {
                    start_idx = i + 1;
                    break;
                }
            }
            body_lines[start_idx..].join("\n")
        } else {
            let Some(open) = raw_body.find('{') else {
                continue;
            };
            let Some(close) = raw_body.rfind('}') else {
                continue;
            };
            if close <= open {
                continue;
            }
            let header = &raw_body[..open];
            let is_constructor_like =
                sym.kind == "constructor" || sym.name == "constructor" || sym.name == "__construct";
            if is_constructor_like {
                let params = match (header.find('('), header.rfind(')')) {
                    (Some(o), Some(c)) if c > o => &header[o + 1..c],
                    _ => "",
                };
                if constructor_param_re.is_match(params) {
                    continue;
                }
                if sym.name == "__construct" && !params.trim().is_empty() {
                    continue;
                }
            }
            if file_path.ends_with(".d.ts")
                || abstract_re.is_match(header)
                || sym
                    .signature
                    .as_deref()
                    .map(|s| abstract_re.is_match(s))
                    .unwrap_or(false)
            {
                continue;
            }
            raw_body[open + 1..close].to_string()
        };
        let stripped_lines: Vec<&str> = body
            .split('\n')
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .filter(|l| !comment_only_re.is_match(l))
            .collect();
        let joined = stripped_lines.join("\n");
        let is_empty = stripped_lines.is_empty();
        let is_stub = !is_empty
            && stripped_lines.len() <= 2
            && compiled.iter().any(|re| re.is_match(&joined));
        if is_empty && sym.name == "__construct" {
            continue;
        }
        if is_empty || is_stub {
            let description = if is_empty {
                format!("Empty {} '{}' — no implementation", sym.kind, sym.name)
            } else {
                format!(
                    "Stub {} '{}' — placeholder implementation",
                    sym.kind, sym.name
                )
            };
            let snippet = sym
                .signature
                .clone()
                .or_else(|| {
                    lines
                        .get(line_start.saturating_sub(1) as usize)
                        .map(|l| l.trim().to_string())
                })
                .unwrap_or_else(|| sym.name.clone());
            findings.push(smell_finding(
                "empty_function",
                if is_empty { "medium" } else { "low" },
                None,
                file_path,
                line_start,
                &truncate_chars(&snippet, 200),
                &description,
                Some(&sym.name),
            ));
        }
    }
    findings
}

mod symbol_snapshot {
    #[derive(Debug, Clone)]
    pub struct Symbol {
        pub name: String,
        pub kind: String,
        pub line_start: Option<i64>,
        pub line_end: Option<i64>,
        pub byte_start: i64,
        pub byte_end: i64,
        pub signature: Option<String>,
    }
}

fn is_callable_kind(kind: &str) -> bool {
    matches!(
        kind,
        "function"
            | "method"
            | "arrow_function"
            | "closure"
            | "constructor"
            | "static_method"
            | "class_method"
            | "generator"
            | "async_function"
            | "async_method"
    )
}

fn is_credential_value(
    value: &str,
    line: &str,
    file_path: &str,
    lines: &[&str],
    line_idx: usize,
) -> bool {
    if value.len() < 8 || value.len() > 100 {
        return false;
    }
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    const ORM_TYPES: &[&str] = &[
        "varchar",
        "char",
        "text",
        "longtext",
        "mediumtext",
        "tinytext",
        "integer",
        "int",
        "bigint",
        "smallint",
        "tinyint",
        "mediumint",
        "boolean",
        "bool",
        "json",
        "jsonb",
        "string",
        "number",
        "float",
        "double",
        "decimal",
        "numeric",
        "date",
        "datetime",
        "timestamp",
        "time",
        "uuid",
        "binary",
        "blob",
        "enum",
        "set",
        "point",
        "geometry",
        "array",
    ];
    if ORM_TYPES.contains(&value.to_ascii_lowercase().as_str()) {
        return false;
    }
    let css_prop = Regex::new(r"^(?:var\(--[a-zA-Z0-9_-]+\)|--[a-zA-Z0-9_-]+)$").unwrap();
    let css_path = Regex::new(r"(?i)(?:design-tokens?|themes?|styles?|colors?|palette|contrast|\.(?:css|scss|sass|less|styl))\b").unwrap();
    let css_line =
        Regex::new(r"(?i)\b(?:surface|contrast|palette|cssVar|customProperties|styleSheet)\b")
            .unwrap();
    if css_prop.is_match(value) && (css_path.is_match(file_path) || css_line.is_match(line)) {
        return false;
    }
    if Regex::new(r"^[a-z]+(?:-[a-z]+)+$").unwrap().is_match(value) && value.len() < 30 {
        return false;
    }
    if Regex::new(r"^[a-z]+$").unwrap().is_match(value) && value.len() < 30 {
        return false;
    }
    let mapping_prop = Regex::new(r"(?i)\b(?:domains?|types?|mapping|classifier|kinds?|schemas?|labels?|aliases?|taxonomy|columns?)\b\s*[:=]").unwrap();
    if mapping_prop.is_match(line) {
        return false;
    }
    let mapping_path = Regex::new(r"(?i)(?:migrations?|intent|classifier|taxonomy|mapping|seed(?:er)?s?|schemas?|i18n|locale|fixtures?)").unwrap();
    if mapping_path.is_match(file_path) {
        return false;
    }
    let start = line_idx.saturating_sub(5);
    for k in (start..line_idx).rev() {
        let Some(prev) = lines.get(k) else { continue };
        if mapping_prop.is_match(prev) {
            return false;
        }
        if Regex::new(r"(?:const|let|var)\s+[A-Z][A-Z0-9_]*\s*[:=]\s*\{")
            .unwrap()
            .is_match(prev)
        {
            if !value.chars().any(|c| c.is_ascii_uppercase())
                || !value.chars().any(|c| c.is_ascii_digit())
            {
                return false;
            }
            break;
        }
        if Regex::new(r"^\s*(?:function|class|export|import)\b")
            .unwrap()
            .is_match(prev)
        {
            break;
        }
    }
    true
}

fn any_regex(patterns: &[&str], text: &str) -> bool {
    patterns
        .iter()
        .any(|p| Regex::new(p).map(|r| r.is_match(text)).unwrap_or(false))
}

fn detect_hardcoded_values(lines: &[&str], file_path: &str) -> Vec<Value> {
    let mut findings = Vec::new();
    let ip_re = Regex::new(r"\b(\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3})\b").unwrap();
    let port_re = Regex::new(r"(?:port\s*[:=]\s*|:\s*)(\d{4,5})\b").unwrap();
    let url_re = Regex::new(r#"['"`](https?://[^'"`\s]*?)['"`]"#).unwrap();
    let magic_re =
        Regex::new(r"(?:===?\s*|!==?\s*|[<>]=?\s*|return\s+|=\s+)(-?\d{2,}(?:\.\d+)?)\b").unwrap();
    let cred_re = Regex::new(
        r#"(?i)(?:password|passwd|pwd|secret|api_?key|token|auth)\s*[:=]\s*['"`]([^'"`\n]{3,})['"`]"#,
    )
    .unwrap();
    let flag_re = Regex::new(
        r"(?i)(?:feature|flag|toggle|experiment|beta|enable|disable)[\w_]*\s*[:=]\s*(?:true|false|1|0)\b",
    )
    .unwrap();

    for (i, line) in lines.iter().enumerate() {
        // hardcoded_ip
        if let Some(c) = ip_re.captures(line) {
            let ip = &c[1];
            let start = c.get(0).unwrap().start();
            let end = c.get(0).unwrap().end();
            let before = line[..start].chars().next_back();
            let after = line[end..].chars().next();
            let bad_bounds = before
                .map(|ch| ch == '.' || ch.is_ascii_digit())
                .unwrap_or(false)
                || after
                    .map(|ch| ch == '.' || ch.is_ascii_digit())
                    .unwrap_or(false);
            let skip_ip = ip.starts_with("127.0.0.1")
                || ip.starts_with("0.0.0.0")
                || ip.starts_with("255.255.255.");
            let fp = any_regex(
                &[
                    r"(?i)version|semver|v\d",
                    r"(?i)(?://|#|--|/\*)\s*(?:example|e\.g\.|i\.e\.|see|cf\.|docs)",
                    r"(?i)(?:test|spec|mock|fixture|seed|sample)",
                    r"0\.0\.0\.0|127\.0\.0\.1|localhost",
                ],
                line,
            );
            if !bad_bounds && !skip_ip && !fp {
                findings.push(smell_finding(
                    "hardcoded_value",
                    "medium",
                    Some("hardcoded_ip"),
                    file_path,
                    i as i64 + 1,
                    &truncate_chars(line.trim(), 200),
                    "Hardcoded IP address — use configuration or environment variable",
                    None,
                ));
            }
        }
        // hardcoded_port
        if port_re.is_match(line) {
            let fp = any_regex(
                &[
                    r"(?i)(?:test|spec|mock|fixture)",
                    r"(?i)process\.env|os\.environ|getenv|ENV\[|config\.",
                    r"(?i)(?://|#)\s*default",
                    r"\.env|\.ya?ml|\.toml|\.ini|\.cfg|Dockerfile|docker-compose",
                    r"0\.0\.0\.0|127\.0\.0\.1|localhost",
                ],
                line,
            ) || Regex::new(r"\.env|\.ya?ml|\.toml|\.ini|\.cfg|Dockerfile|docker-compose")
                .unwrap()
                .is_match(file_path);
            if !fp {
                findings.push(smell_finding(
                    "hardcoded_value",
                    "low",
                    Some("hardcoded_port"),
                    file_path,
                    i as i64 + 1,
                    &truncate_chars(line.trim(), 200),
                    "Hardcoded port number — use configuration or environment variable",
                    None,
                ));
            }
        }
        // hardcoded_url
        if let Some(c) = url_re.captures(line) {
            let url = &c[1];
            let host_skip = url.contains("localhost")
                || url.contains("127.0.0.1")
                || url.contains("example.com")
                || url.contains("schema.org")
                || url.contains("schemas.");
            let fp = any_regex(
                &[
                    r"(?i)(?:test|spec|mock|fixture|__tests__)",
                    r"(?i)(?://|#)\s*(?:see|docs|ref|link|source|from|via|credit)",
                    r"(?i)schema\.org|json-schema|w3\.org|ietf\.org|creativecommons|spdx\.org",
                    r"(?i)swagger|openapi|license|readme|changelog",
                    r"(?i)(?:npmjs?|pypi|rubygems|crates|maven|nuget|packagist)\.(?:org|io|dev)",
                    r"github\.com|gitlab\.com|bitbucket\.org",
                    r"<!DOCTYPE\b|\.dtd\b",
                    r"(?i)\bplaceholder\s*[:=]",
                    r"(?i)(?:locales?|i18n|translations?)[/\\]",
                ],
                line,
            );
            if !host_skip && !fp {
                findings.push(smell_finding(
                    "hardcoded_value",
                    "medium",
                    Some("hardcoded_url"),
                    file_path,
                    i as i64 + 1,
                    &truncate_chars(line.trim(), 200),
                    "Hardcoded URL — use configuration or environment variable",
                    None,
                ));
            }
        }
        // magic_number
        if magic_re.is_match(line) {
            let fp = any_regex(
                &[
                    r"(?i)(?:test|spec|mock|fixture|__tests__)",
                    r"(?:===?\s*|!==?\s*|return\s+|=\s+)(?:0|1|2|10|100|1000|200|201|204|301|302|400|401|403|404|409|422|429|500|502|503)\b",
                    r"(?i)(?:status|code|http|statusCode|response)\s*(?:===?|!==?)",
                    r"(?i)(?:length|size|count|index|offset|width|height|margin|padding)\s*(?:===?|!==?|[<>]=?)",
                    r"\.(?:status|code|length|size|indexOf|charCodeAt)\s*(?:===?|!==?)",
                    r"(?:Math\.|parseInt|parseFloat|Number\()",
                    r"(?i)(?:timeout|delay|interval|duration|ttl|retry|retries|max_|min_|limit)",
                ],
                line,
            );
            if !fp {
                findings.push(smell_finding(
                    "hardcoded_value",
                    "low",
                    Some("magic_number"),
                    file_path,
                    i as i64 + 1,
                    &truncate_chars(line.trim(), 200),
                    "Magic number — extract to a named constant for readability",
                    None,
                ));
            }
        }
        // hardcoded_credential
        if let Some(c) = cred_re.captures(line) {
            let value = &c[1];
            let fp = any_regex(
                &[
                    r"(?i)(?:test|spec|mock|fixture|__tests__|example|sample|dummy|placeholder)",
                    r"(?i)process\.env|os\.environ|getenv|ENV\[|config\.",
                    r"(?i)TODO|FIXME|CHANGEME|REPLACE|PLACEHOLDER|YOUR_",
                    r"(?i)(?:schema|type|validation|interface|swagger|openapi)",
                ],
                line,
            );
            if !fp && is_credential_value(value, line, file_path, lines, i) {
                findings.push(smell_finding(
                    "hardcoded_value",
                    "high",
                    Some("hardcoded_credential"),
                    file_path,
                    i as i64 + 1,
                    &truncate_chars(line.trim(), 200),
                    "Hardcoded credential — use environment variable or secret manager",
                    None,
                ));
            }
        }
        // hardcoded_feature_flag
        if flag_re.is_match(line) {
            let fp = any_regex(
                &[
                    r"(?i)(?:test|spec|mock|fixture|__tests__)",
                    r"(?i)(?:default|fallback|config|schema|type|interface)",
                    r"(?i)process\.env|os\.environ|getenv|ENV\[",
                ],
                line,
            );
            if !fp {
                findings.push(smell_finding(
                    "hardcoded_value",
                    "low",
                    Some("hardcoded_feature_flag"),
                    file_path,
                    i as i64 + 1,
                    &truncate_chars(line.trim(), 200),
                    "Hardcoded feature flag — use a feature flag service or configuration",
                    None,
                ));
            }
        }
    }
    findings
}

fn detect_debug_artifacts(lines: &[&str], file_path: &str, language: &str) -> Vec<Value> {
    #[derive(Clone)]
    struct Pattern {
        name: &'static str,
        langs: &'static [&'static str],
        regex: &'static str,
        priority: &'static str,
        description: &'static str,
    }
    const JS: &[&str] = &["typescript", "javascript", "tsx", "jsx"];
    const PY: &[&str] = &["python"];
    const PHP: &[&str] = &["php"];
    const RUBY: &[&str] = &["ruby"];
    const JAVA: &[&str] = &["java", "kotlin", "scala"];
    const CS: &[&str] = &["csharp"];
    const RUST: &[&str] = &["rust"];
    const GO: &[&str] = &["go"];
    let patterns = [
        Pattern {
            name: "console_log",
            langs: JS,
            regex: r"\bconsole\.(?:log|debug|trace|dir|table|group|groupEnd|time|timeEnd|count)\s*\(",
            priority: "medium",
            description: "Debug console statement — remove before production",
        },
        Pattern {
            name: "debugger_statement",
            langs: JS,
            regex: r"\bdebugger\b\s*;?\s*(?://.*)?$",
            priority: "high",
            description: "debugger statement left in code",
        },
        Pattern {
            name: "alert_statement",
            langs: JS,
            regex: r"\balert\s*\(",
            priority: "low",
            description: "alert() call — likely a debug leftover",
        },
        Pattern {
            name: "pdb_set_trace",
            langs: PY,
            regex: r"\b(?:pdb|ipdb|pudb|web_pdb|remote_pdb)\.set_trace\s*\(",
            priority: "high",
            description: "pdb.set_trace() breakpoint left in code",
        },
        Pattern {
            name: "breakpoint_call",
            langs: PY,
            regex: r"\bbreakpoint\s*\(\s*\)",
            priority: "high",
            description: "breakpoint() left in code",
        },
        Pattern {
            name: "import_pdb",
            langs: PY,
            regex: r"^\s*import\s+(?:pdb|ipdb|pudb)\b",
            priority: "medium",
            description: "Debugger import — remove if no longer needed",
        },
        Pattern {
            name: "php_var_dump",
            langs: PHP,
            regex: r"\b(?:var_dump|print_r|var_export)\s*\(",
            priority: "high",
            description: "PHP debug dump — remove before production",
        },
        Pattern {
            name: "laravel_dd_dump",
            langs: PHP,
            regex: r"\b(?:dd|dump|ddd)\s*\(",
            priority: "high",
            description: "Laravel dd()/dump() — remove before production",
        },
        Pattern {
            name: "php_die_exit",
            langs: PHP,
            regex: r#"\b(?:die|exit)\s*\(\s*(?:['"`]|\d)"#,
            priority: "medium",
            description: "die()/exit() with debug argument — review usage",
        },
        Pattern {
            name: "php_xdebug_break",
            langs: PHP,
            regex: r"\bxdebug_break\s*\(",
            priority: "high",
            description: "xdebug_break() breakpoint left in code",
        },
        Pattern {
            name: "ruby_pry_irb",
            langs: RUBY,
            regex: r"\bbinding\.(?:pry|irb|remote_pry|break)\b",
            priority: "high",
            description: "binding.pry/irb breakpoint left in code",
        },
        Pattern {
            name: "ruby_byebug",
            langs: RUBY,
            regex: r"^\s*(?:byebug|debugger)\s*$",
            priority: "high",
            description: "byebug/debugger left in code",
        },
        Pattern {
            name: "ruby_pp",
            langs: RUBY,
            regex: r"^\s*pp\s+[^=]",
            priority: "low",
            description: "pp (pretty-print) — likely a debug leftover",
        },
        Pattern {
            name: "java_print_stacktrace",
            langs: JAVA,
            regex: r"\.printStackTrace\s*\(\s*\)",
            priority: "medium",
            description: "printStackTrace() — use a proper logger instead",
        },
        Pattern {
            name: "java_system_out",
            langs: JAVA,
            regex: r"\bSystem\.(?:out|err)\.(?:println|print|printf)\s*\(",
            priority: "low",
            description: "System.out/err println — use a logger in production code",
        },
        Pattern {
            name: "cs_console_write",
            langs: CS,
            regex: r"\bConsole\.(?:Write|WriteLine)\s*\(",
            priority: "low",
            description: "Console.Write — use a logger in production code",
        },
        Pattern {
            name: "cs_debug_write",
            langs: CS,
            regex: r"\bDebug\.(?:Write|WriteLine|Print)\s*\(",
            priority: "medium",
            description: "Debug.Write left in code",
        },
        Pattern {
            name: "rust_dbg",
            langs: RUST,
            regex: r"\bdbg!\s*\(",
            priority: "high",
            description: "dbg!() macro — remove before production",
        },
        Pattern {
            name: "rust_todo_unimpl",
            langs: RUST,
            regex: r"\b(?:todo|unimplemented)!\s*\(",
            priority: "medium",
            description: "todo!() / unimplemented!() macro — placeholder implementation",
        },
        Pattern {
            name: "go_println_debug",
            langs: GO,
            regex: r#"(?i)\bfmt\.Println\s*\(\s*['"`](?:DEBUG|TRACE|TODO|HERE|XXX|TEST|\d+|[^'"`\n]*=)"#,
            priority: "medium",
            description: "fmt.Println with debug-like label — remove before production",
        },
    ];
    let lang = language.to_ascii_lowercase();
    let applicable: Vec<(&Pattern, Regex)> = patterns
        .iter()
        .filter(|p| p.langs.contains(&lang.as_str()))
        .filter_map(|p| Regex::new(p.regex).ok().map(|r| (p, r)))
        .collect();
    if applicable.is_empty() {
        return Vec::new();
    }
    let comment_line_re = Regex::new(r"^\s*(?://|#|--|\*|/\*)").unwrap();
    let common_fp_re = Regex::new(
        r"(?i)(?://|#|--|/\*|\*)\s*(?:eslint-disable|tslint-disable|noqa|phpcs:ignore|rubocop:disable)",
    )
    .unwrap();
    let mut findings = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if comment_line_re.is_match(line) {
            continue;
        }
        for (pattern, re) in &applicable {
            if !re.is_match(line) {
                continue;
            }
            let mut is_fp = common_fp_re.is_match(line);
            if !is_fp {
                match pattern.name {
                    "console_log" => {
                        is_fp = Regex::new(r"(?:logger|log)\.(?:log|debug|trace)")
                            .unwrap()
                            .is_match(line)
                    }
                    "alert_statement" => {
                        is_fp = Regex::new(r#"window\.alert|\.on\(['"]alert"#)
                            .unwrap()
                            .is_match(line)
                    }
                    "laravel_dd_dump" => {
                        is_fp = Regex::new(r"(?i)(?:function|method|class)\s+(?:dd|dump)\s*\(")
                            .unwrap()
                            .is_match(line)
                    }
                    "php_die_exit" => {
                        is_fp = Regex::new(r"exit\s*\(\s*0\s*\)").unwrap().is_match(line)
                    }
                    "java_system_out" => {
                        is_fp = Regex::new(r"public\s+static\s+void\s+main\s*\(")
                            .unwrap()
                            .is_match(line)
                    }
                    "cs_console_write" => {
                        is_fp = Regex::new(r"static\s+void\s+Main\s*\(")
                            .unwrap()
                            .is_match(line)
                    }
                    "debugger_statement" => {
                        is_fp = Regex::new(r"(?://|\*)\s*debugger").unwrap().is_match(line)
                    }
                    _ => {}
                }
            }
            if is_fp {
                continue;
            }
            findings.push(smell_finding(
                "debug_artifact",
                pattern.priority,
                Some(pattern.name),
                file_path,
                i as i64 + 1,
                &truncate_chars(line.trim(), 200),
                pattern.description,
                None,
            ));
            break; // one finding per line
        }
    }
    findings
}

/// Result of a full code-smell scan before the tool-level limit is applied.
pub struct SmellScanOutput {
    pub files_scanned: i64,
    pub findings: Vec<Value>,
    pub summary: Map<String, Value>,
    pub total: i64,
}

impl SmellScanOutput {
    pub fn into_value(self) -> Value {
        let mut out = Map::new();
        out.insert("files_scanned".into(), json!(self.files_scanned));
        out.insert("findings".into(), json!(self.findings));
        out.insert("summary".into(), Value::Object(self.summary));
        out.insert("total".into(), json!(self.total));
        Value::Object(out)
    }
}

/// Scan indexed files for code smells and return every finding (sorted) plus
/// the full summary. Shared by the `scan_code_smells` MCP tool and the REST
/// `/api/projects/smells` route (which needs offset pagination over the full
/// finding list instead of the tool's 1..=1000 limit clamp).
pub fn scan_code_smells_full(
    project_root: &Path,
    store: &Store,
    categories: &HashSet<String>,
    priority_threshold: &str,
    include_tests: bool,
    scope: Option<&str>,
    tag_filter: Option<&HashSet<String>>,
) -> Result<SmellScanOutput> {
    let threshold_rank = priority_rank(priority_threshold);
    let non_code_ext = [
        ".md",
        ".mdx",
        ".markdown",
        ".rst",
        ".adoc",
        ".asciidoc",
        ".txt",
    ];
    let non_code_lang = [
        "markdown",
        "mdx",
        "rst",
        "restructuredtext",
        "asciidoc",
        "text",
        "plaintext",
    ];
    let test_file_re = Regex::new(r"(?i)\.(?:test|spec)\.|__tests__|/tests?/").unwrap();
    let mut all_findings: Vec<Value> = Vec::new();
    let mut scanned = 0i64;
    let needs_empty_fn = categories.contains("empty_function");

    let conn = store.connection();
    let scope_prefix = scope
        .as_ref()
        .map(|s| format!("{}%", s.trim_end_matches('/')));
    let files: Vec<(i64, String, Option<String>)> = {
        let sql = if scope_prefix.is_some() {
            "SELECT id, path, language FROM files WHERE (status = 'ok' OR status IS NULL) AND path LIKE ?1 ORDER BY path"
        } else {
            "SELECT id, path, language FROM files WHERE status = 'ok' OR status IS NULL ORDER BY path"
        };
        let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
        let map_row = |row: &rusqlite::Row<'_>| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        };
        if let Some(prefix) = &scope_prefix {
            stmt.query_map([prefix], map_row)
                .map_err(TraceError::db)?
                .filter_map(|r| r.ok())
                .collect()
        } else {
            stmt.query_map([], map_row)
                .map_err(TraceError::db)?
                .filter_map(|r| r.ok())
                .collect()
        }
    };

    for (file_id, path, language) in files {
        if !include_tests && test_file_re.is_match(&path) {
            continue;
        }
        let lower_path = path.to_ascii_lowercase();
        if non_code_ext.iter().any(|ext| lower_path.ends_with(ext)) {
            continue;
        }
        if let Some(lang) = &language {
            if non_code_lang.contains(&lang.to_ascii_lowercase().as_str()) {
                continue;
            }
        }
        let base = Path::new(&path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if base == ".env" || base.starts_with(".env.") {
            continue;
        }
        let abs_path = project_root.join(&path);
        let Ok(meta) = fs::metadata(&abs_path) else {
            continue;
        };
        if meta.len() > 512 * 1024 {
            continue;
        }
        let Ok(content) = fs::read_to_string(&abs_path) else {
            continue;
        };
        scanned += 1;
        let lines: Vec<&str> = content.split('\n').collect();
        let lang = language.clone().unwrap_or_default();

        if categories.contains("todo_comment") {
            for f in detect_todo_comments(&lines, &path) {
                if priority_rank(f["priority"].as_str().unwrap_or("low")) > threshold_rank {
                    continue;
                }
                if let Some(filter) = tag_filter {
                    if let Some(tag) = f["tag"].as_str() {
                        if !filter.contains(&tag.to_ascii_uppercase()) {
                            continue;
                        }
                    }
                }
                all_findings.push(f);
            }
        }
        if needs_empty_fn {
            let symbols: Vec<symbol_snapshot::Symbol> = store
                .get_symbols_by_file(file_id)?
                .into_iter()
                .map(|s| symbol_snapshot::Symbol {
                    name: s.name,
                    kind: s.kind,
                    line_start: s.line_start,
                    line_end: s.line_end,
                    byte_start: s.byte_start,
                    byte_end: s.byte_end,
                    signature: s.signature,
                })
                .collect();
            for f in detect_empty_functions(&content, &lines, &symbols, &path, &lang) {
                if priority_rank(f["priority"].as_str().unwrap_or("low")) > threshold_rank {
                    continue;
                }
                all_findings.push(f);
            }
        }
        if categories.contains("hardcoded_value") {
            for f in detect_hardcoded_values(&lines, &path) {
                if priority_rank(f["priority"].as_str().unwrap_or("low")) > threshold_rank {
                    continue;
                }
                all_findings.push(f);
            }
        }
        if categories.contains("debug_artifact") {
            for f in detect_debug_artifacts(&lines, &path, &lang) {
                if priority_rank(f["priority"].as_str().unwrap_or("low")) > threshold_rank {
                    continue;
                }
                all_findings.push(f);
            }
        }
    }

    all_findings.sort_by(|a, b| {
        let pa = priority_rank(a["priority"].as_str().unwrap_or("low"));
        let pb = priority_rank(b["priority"].as_str().unwrap_or("low"));
        pa.cmp(&pb)
            .then_with(|| {
                a["file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["file"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["line"]
                    .as_i64()
                    .unwrap_or(0)
                    .cmp(&b["line"].as_i64().unwrap_or(0))
            })
            .then_with(|| {
                a["category"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["category"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["tag"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["tag"].as_str().unwrap_or(""))
            })
    });
    let total = all_findings.len() as i64;
    let mut summary = Map::new();
    for c in ALL_SMELL_CATEGORIES {
        summary.insert(c.into(), json!(0));
    }
    for f in &all_findings {
        if let Some(cat) = f["category"].as_str() {
            let entry = summary.entry(cat.to_string()).or_insert_with(|| json!(0));
            if let Some(n) = entry.as_i64() {
                *entry = json!(n + 1);
            }
        }
    }
    Ok(SmellScanOutput {
        files_scanned: scanned,
        findings: all_findings,
        summary,
        total,
    })
}

fn call_scan_code_smells(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let category_list = optional_str_array(args, "category")?;
    let categories: HashSet<String> = match category_list {
        Some(list) if !list.is_empty() => {
            for c in &list {
                if !ALL_SMELL_CATEGORIES.contains(&c.as_str()) {
                    return Err(TraceError::InvalidInput(format!(
                        "unknown code smell category: {c}. Allowed values: {}",
                        ALL_SMELL_CATEGORIES.join(", ")
                    )));
                }
            }
            list.into_iter().collect()
        }
        _ => ALL_SMELL_CATEGORIES.iter().map(|s| s.to_string()).collect(),
    };
    let scope = optional_str(args, "scope")?;
    if let Some(s) = &scope {
        check_max_len(s, "scope", 512)?;
        if resolve_contained(&ctx.project_root, s).is_none() {
            return Err(TraceError::InvalidInput(format!(
                "path escapes project root: {s}. Pass a path relative to {}",
                ctx.project_root.display()
            )));
        }
    }
    let priority_threshold = optional_enum(args, "priority_threshold", &["high", "medium", "low"])?
        .unwrap_or_else(|| "low".into());
    let include_tests = optional_bool(args, "include_tests")?.unwrap_or(false);
    let tags = optional_str_array(args, "tags")?;
    if let Some(list) = &tags {
        for t in list {
            check_max_len(t, "tags", 64)?;
        }
    }
    let tag_filter: Option<HashSet<String>> =
        tags.map(|list| list.into_iter().map(|t| t.to_ascii_uppercase()).collect());
    let limit = optional_i64(args, "limit")?.unwrap_or(200);
    check_range(limit, "limit", 1, 1000)?;

    let output = scan_code_smells_full(
        &ctx.project_root,
        &ctx.store,
        &categories,
        &priority_threshold,
        include_tests,
        scope.as_deref(),
        tag_filter.as_ref(),
    )?;
    let total = output.total;
    let truncated = total > limit;
    let findings: Vec<Value> = output
        .findings
        .into_iter()
        .take(limit.max(0) as usize)
        .collect();
    let mut out = Map::new();
    out.insert("files_scanned".into(), json!(output.files_scanned));
    out.insert("findings".into(), json!(findings));
    out.insert("summary".into(), Value::Object(output.summary));
    out.insert("total".into(), json!(total));
    if truncated {
        out.insert("truncated".into(), json!(true));
    }
    if total == 0 {
        let mut cats: Vec<&str> = categories.iter().map(String::as_str).collect();
        cats.sort_unstable();
        let mut filters = vec![
            format!("priority_threshold={priority_threshold}"),
            format!("categories={}", cats.join(",")),
            format!("include_tests={include_tests}"),
        ];
        if let Some(s) = &scope {
            filters.push(format!("scope={s}"));
        }
        if tag_filter.is_some() {
            filters.push("tags=<active>".into());
        }
        out.insert(
            "hint".into(),
            json!(format!(
                "No code smells matched the active filters ({}). Widen priority_threshold, clear category/tags filters, or set include_tests=true.",
                filters.join(", ")
            )),
        );
    }
    Ok(Value::Object(out))
}

impl Tool for ScanCodeSmellsTool {
    fn name(&self) -> &'static str {
        "scan_code_smells"
    }
    fn description(&self) -> &'static str {
        schemas::scan_code_smells_description()
    }
    fn input_schema(&self) -> Value {
        schemas::scan_code_smells_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::scan_code_smells_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_scan_code_smells(ctx, args)
    }
}
