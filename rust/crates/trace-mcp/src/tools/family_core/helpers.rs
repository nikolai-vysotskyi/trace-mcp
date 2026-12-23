// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared helpers for the WP-F1 core/projects/git tool family.

use std::path::{Component, Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

// ── Argument validation ────────────────────────────────────────────────────

pub fn require_object(args: &Value) -> Result<&Map<String, Value>> {
    match args {
        Value::Object(map) => Ok(map),
        _ => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
    }
}

pub fn require_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.as_str()),
        Some(Value::String(_)) => Err(TraceError::InvalidInput(format!("{key} must not be empty"))),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

/// Required string that may be empty (matches `z.string().max(N)` without min).
pub fn require_str_allow_empty<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

pub fn optional_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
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

pub fn optional_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a boolean"))),
    }
}

pub fn optional_i64(args: &Map<String, Value>, key: &str) -> Result<Option<i64>> {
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

pub fn optional_f64(args: &Map<String, Value>, key: &str) -> Result<Option<f64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| TraceError::InvalidInput(format!("{key} must be a number"))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a number"))),
    }
}

pub fn optional_str_array(args: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => out.push(s.clone()),
                    _ => {
                        return Err(TraceError::InvalidInput(format!(
                            "{key} must be an array of strings"
                        )))
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an array of strings"
        ))),
    }
}

pub fn optional_enum(
    args: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
) -> Result<Option<String>> {
    match optional_str(args, key)? {
        None => Ok(None),
        Some(value) => {
            if allowed.contains(&value.as_str()) {
                Ok(Some(value))
            } else {
                Err(TraceError::InvalidInput(format!(
                    "{key} must be one of: {}",
                    allowed.join(", ")
                )))
            }
        }
    }
}

pub fn required_enum(args: &Map<String, Value>, key: &str, allowed: &[&str]) -> Result<String> {
    let raw = require_str(args, key)?;
    if allowed.contains(&raw) {
        Ok(raw.to_string())
    } else {
        Err(TraceError::InvalidInput(format!(
            "{key} must be one of: {}",
            allowed.join(", ")
        )))
    }
}

pub fn check_max_len(value: &str, key: &str, max: usize) -> Result<()> {
    if value.chars().count() > max {
        Err(TraceError::InvalidInput(format!(
            "{key} must be at most {max} characters"
        )))
    } else {
        Ok(())
    }
}

pub fn check_range(value: i64, key: &str, min: i64, max: i64) -> Result<()> {
    if value < min || value > max {
        Err(TraceError::InvalidInput(format!(
            "{key} must be between {min} and {max}"
        )))
    } else {
        Ok(())
    }
}

// ── Path helpers ───────────────────────────────────────────────────────────

/// Resolve an absolute path against a root and ensure it stays inside it
/// (mirrors the TS `validatePath` / `guardPath` containment rule).
pub fn resolve_contained(root: &Path, input: &str) -> Option<PathBuf> {
    let root = trace_core::normalize_abs(root);
    let candidate = if Path::new(input).is_absolute() {
        trace_core::normalize_abs(Path::new(input))
    } else {
        trace_core::normalize_abs(&root.join(input))
    };
    if candidate == root || candidate.starts_with(&root) {
        Some(candidate)
    } else {
        None
    }
}

/// Lexical relative path `from` → `to`, joined with `/` (empty when equal).
pub fn relative_path(from: &Path, to: &Path) -> String {
    let from = trace_core::normalize_abs(from);
    let to = trace_core::normalize_abs(to);
    let from_comps: Vec<Component<'_>> = from.components().collect();
    let to_comps: Vec<Component<'_>> = to.components().collect();
    let mut common = 0;
    while common < from_comps.len()
        && common < to_comps.len()
        && from_comps[common] == to_comps[common]
    {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..from_comps.len() {
        parts.push("..".to_string());
    }
    for comp in &to_comps[common..] {
        parts.push(comp.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("/")
}

/// Percent-encode a URI component the way JS `encodeURIComponent` does.
pub fn encode_uri_component(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
        {
            out.push(ch);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

// ── SQL helpers ────────────────────────────────────────────────────────────

pub fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name = ?1 LIMIT 1",
        [name],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub fn table_row_count(conn: &Connection, name: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {name}"), [], |row| {
        row.get(0)
    })
    .unwrap_or(0)
}

pub fn count_query(conn: &Connection, sql: &str) -> Result<i64> {
    conn.query_row(sql, [], |row| row.get(0))
        .map_err(TraceError::db)
}

/// Path of the SQLite file backing this store (`None` for in-memory DBs).
pub fn database_path(store: &Store) -> Option<PathBuf> {
    let mut stmt = store.connection().prepare("PRAGMA database_list").ok()?;
    let mut rows = stmt.query([]).ok()?;
    while let Ok(Some(row)) = rows.next() {
        let name: String = row.get(1).unwrap_or_default();
        let file: String = row.get(2).unwrap_or_default();
        if name == "main" && !file.is_empty() {
            return Some(PathBuf::from(file));
        }
    }
    None
}

pub fn parse_metadata(raw: Option<&str>) -> Value {
    raw.and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null)
}

/// `IndexStats` payload matching `AnalyticsRepository.getStats()` in TS.
pub fn index_stats(store: &Store) -> Result<Value> {
    let conn = store.connection();
    let count = |sql: &str| -> Result<i64> { count_query(conn, sql) };
    let total_files = count("SELECT COUNT(*) FROM files")?;
    let total_symbols = count("SELECT COUNT(*) FROM symbols")?;
    let total_edges = count("SELECT COUNT(*) FROM edges")?;
    let total_nodes = count("SELECT COUNT(*) FROM nodes")?;
    let http_routes = count(
        "SELECT COUNT(*) FROM routes WHERE method IN ('GET','POST','PUT','DELETE','PATCH','OPTIONS','HEAD')",
    )?;
    let test_routes = count("SELECT COUNT(*) FROM routes WHERE method LIKE 'TEST%'")?;
    let total_routes = count("SELECT COUNT(*) FROM routes")?;
    let resource_routes = (total_routes - http_routes - test_routes).max(0);
    let components = count("SELECT COUNT(*) FROM components")?;
    let migrations = count("SELECT COUNT(*) FROM migrations")?;
    let partial_files = count("SELECT COUNT(*) FROM files WHERE status = 'partial'")?;
    let error_files = count("SELECT COUNT(*) FROM files WHERE status = 'error'")?;
    Ok(json!({
        "totalFiles": total_files,
        "totalSymbols": total_symbols,
        "totalEdges": total_edges,
        "totalNodes": total_nodes,
        "totalRoutes": http_routes,
        "totalResourceRoutes": resource_routes,
        "totalTestFixtureRoutes": test_routes,
        "totalComponents": components,
        "totalMigrations": migrations,
        "partialFiles": partial_files,
        "errorFiles": error_files,
    }))
}

/// Read index truncation stamp from `repo_metadata` (mirrors TS `readIndexTruncation`).
pub fn read_index_truncation(conn: &Connection) -> Option<(i64, i64)> {
    if !table_exists(conn, "repo_metadata") {
        return None;
    }
    let get = |key: &str| -> Option<String> {
        conn.query_row(
            "SELECT value FROM repo_metadata WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    };
    let flag = get("index_truncated")?;
    if flag != "1" && flag != "0" {
        return None;
    }
    let found: i64 = get("index_truncated_found")?.parse().ok()?;
    let limit: i64 = get("index_truncated_limit")?.parse().ok()?;
    if limit > 0 && found > limit {
        Some((found, limit))
    } else {
        None
    }
}

/// Trim a string to `max` characters (used for snippet fields).
pub fn truncate_chars(input: &str, max: usize) -> String {
    if input.chars().count() <= max {
        input.to_string()
    } else {
        input.chars().take(max).collect()
    }
}

/// Confidence level classification shared by dead-code/hotspots tools
/// (`classifyConfidence` in `src/tools/shared/confidence.ts`).
pub fn classify_confidence(signals_fired: i64, max_signals: i64) -> &'static str {
    if signals_fired <= 0 {
        "low"
    } else if signals_fired >= 4 {
        "multi_signal"
    } else if signals_fired == 3 {
        if max_signals <= 3 {
            "multi_signal"
        } else {
            "high"
        }
    } else if signals_fired == 2 {
        "medium"
    } else {
        "low"
    }
}

/// Single numeric confidence bucket (`classifyNumericConfidence`).
pub fn classify_numeric_confidence(value: f64) -> &'static str {
    if value < 0.4 {
        "low"
    } else if value < 0.75 {
        "medium"
    } else {
        "high"
    }
}

/// Word-boundary check for an ASCII-ish symbol name inside a line.
/// Escapes no regex; callers pass identifier names. Used by dead-code intra-file usage.
pub fn word_boundary_match(line: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut start = 0usize;
    while let Some(pos) = line[start..].find(needle) {
        let abs = start + pos;
        let before_ok = line[..abs]
            .chars()
            .next_back()
            .map(|c| !is_word(c))
            .unwrap_or(true);
        let after_abs = abs + needle.len();
        let after_ok = line[after_abs..]
            .chars()
            .next()
            .map(|c| !is_word(c))
            .unwrap_or(true);
        if before_ok && after_ok {
            return Some(abs);
        }
        start = abs + needle.len();
        if start >= line.len() {
            break;
        }
    }
    None
}

/// `isUsedIntraFile` from `src/tools/shared/intra-file-usage.ts`: true when
/// `name` appears outside `[line_start, line_end]` in a non-comment-leading
/// position.
pub fn is_used_intra_file(
    content: &str,
    name: &str,
    line_start: Option<i64>,
    line_end: Option<i64>,
) -> bool {
    if name.is_empty() {
        return false;
    }
    let start_line = line_start.unwrap_or(-1);
    let end_line = line_end.unwrap_or(-1);
    for (idx, line) in content.split('\n').enumerate() {
        let line_no = idx as i64 + 1;
        if start_line == -1 || line_no < start_line || line_no > end_line {
            let mut offset = 0usize;
            while let Some(pos) = word_boundary_match(&line[offset..], name) {
                let abs = offset + pos;
                let prefix = line[..abs].trim_start();
                if prefix.starts_with("//")
                    || prefix.starts_with('*')
                    || prefix.starts_with("/*")
                    || prefix.starts_with('#')
                {
                    offset = abs + name.len();
                    continue;
                }
                return true;
            }
        }
    }
    false
}

/// Structured negative evidence for zero-result audit lookups (mirrors
/// `buildNegativeEvidence` in `src/tools/shared/evidence.ts`). Keeps the
/// compact snake_case shape of the index-negative payload so callers know the
/// scan was exhaustive instead of retrying blindly.
pub fn negative_evidence(store: &Store, verdict: &str, suggestion: &str) -> Value {
    let conn = store.connection();
    let indexed_files = count_query(conn, "SELECT COUNT(*) FROM files").unwrap_or(0);
    let indexed_symbols = count_query(conn, "SELECT COUNT(*) FROM symbols").unwrap_or(0);
    json!({
        "scope": "full_index",
        "indexed_files": indexed_files,
        "indexed_symbols": indexed_symbols,
        "query_expanded": false,
        "verdict": verdict,
        "suggestion": suggestion,
    })
}
