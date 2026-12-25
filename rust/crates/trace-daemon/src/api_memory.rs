// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Memory Explorer REST routes (matches `src/api/memory-routes.ts` +
//! `src/api/memory-routes-handlers.ts`):
//!
//! - `GET/POST /api/projects/decisions`, `PATCH /api/projects/decisions/:id`,
//!   `POST /api/projects/decisions/:id/invalidate`,
//!   `POST /api/projects/decisions/:id/review`,
//!   `GET /api/projects/decisions/stats`,
//!   `GET /api/projects/decisions/timeline`
//! - `GET /api/projects/corpora`, `POST /api/projects/corpora/:name/query`,
//!   `DELETE /api/projects/corpora/:name`
//! - `GET /api/projects/sessions`
//! - `GET /api/projects/memory/status`, `POST /api/projects/memory/mine`
//!
//! All paths are resolved from `DaemonConfig`, never the process-env
//! `data_dir()`, so a daemon configured with an isolated data directory (or
//! home directory) reads and writes its own stores.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use regex::Regex;
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params, params_from_iter, Connection, OpenFlags, OptionalExtension};
use serde_json::{json, Map, Value};

use trace_core::{normalize_abs, TraceError};
use trace_mcp::tools::family_memory::analytics::validate_corpus_name;
use trace_mcp::tools::family_memory::db::{
    escape_fts_query, get_current_branch, is_content_non_english, is_single_line_ending_with_colon,
    iso_from_ms, now_iso, now_ms, parse_iso_ms, sanitize_title, DecisionDb, DecisionInput,
};

use crate::daemon::State;
use crate::http::{HttpRequest, HttpResponse};

const VALID_DECISION_TYPES: [&str; 7] = [
    "architecture_decision",
    "tech_choice",
    "bug_root_cause",
    "preference",
    "tradeoff",
    "discovery",
    "convention",
];

// ── Dispatcher ───────────────────────────────────────────────────────────

pub(crate) fn dispatch(state: &Arc<State>, request: &HttpRequest) -> Option<HttpResponse> {
    let method = request.method.as_str();
    let path = request.path.as_str();
    match method {
        "POST" => {
            if path == "/api/projects/decisions" {
                return Some(handle_create_decision(state, request));
            }
            if path == "/api/projects/memory/mine" {
                return Some(handle_mine_memory(state, request));
            }
            if let Some(id) = decision_verb_id(path, "/invalidate") {
                return Some(handle_invalidate_decision(state, request, id));
            }
            if let Some(id) = decision_verb_id(path, "/review") {
                return Some(handle_review_decision(state, request, id));
            }
            if let Some(name) = corpus_query_name(path) {
                return Some(handle_corpus_query(state, request, &name));
            }
            None
        }
        "PATCH" => {
            let id = decision_id(path)?;
            Some(handle_update_decision(state, request, id))
        }
        "DELETE" => {
            let name = corpus_name(path)?;
            Some(handle_corpus_delete(state, request, &name))
        }
        "GET" => match path {
            "/api/projects/decisions" => Some(handle_list_decisions(state, request)),
            "/api/projects/decisions/timeline" => Some(handle_decisions_timeline(state, request)),
            "/api/projects/decisions/stats" => Some(handle_decisions_stats(state, request)),
            "/api/projects/corpora" => Some(handle_list_corpora(state, request)),
            "/api/projects/sessions" => Some(handle_list_sessions(state, request)),
            "/api/projects/memory/status" => Some(handle_memory_status(state, request)),
            _ => None,
        },
        _ => None,
    }
}

fn all_digits(s: &str) -> Option<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

fn decision_id(path: &str) -> Option<i64> {
    all_digits(path.strip_prefix("/api/projects/decisions/")?)
}

fn decision_verb_id(path: &str, suffix: &str) -> Option<i64> {
    let rest = path.strip_prefix("/api/projects/decisions/")?;
    let rest = rest.strip_suffix(suffix)?;
    all_digits(rest)
}

fn corpus_query_name(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/api/projects/corpora/")?;
    let name = rest.strip_suffix("/query")?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    Some(name.to_string())
}

fn corpus_name(path: &str) -> Option<String> {
    let name = path.strip_prefix("/api/projects/corpora/")?;
    if name.is_empty() || name.contains('/') {
        return None;
    }
    Some(name.to_string())
}

// ── Shared helpers ───────────────────────────────────────────────────────

fn error_response(status: u16, message: impl Into<String>) -> HttpResponse {
    HttpResponse::json(status, &json!({ "error": message.into() }))
}

fn parse_json_body(request: &HttpRequest) -> Option<Value> {
    serde_json::from_slice::<Value>(&request.body).ok()
}

fn decisions_db_path(state: &State) -> PathBuf {
    state.config.data_dir.join("decisions.db")
}

/// Open `decisions.db` read-only like TS `openDecisionsDb`; `None` when the
/// file is missing or cannot be opened.
fn open_decisions_readonly(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(5000));
    Some(conn)
}

fn open_decisions_rw(path: &Path) -> Result<DecisionDb, TraceError> {
    DecisionDb::open_at(path)
}

fn js_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

fn sql_value_to_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => json!(i),
        ValueRef::Real(f) => js_number(f),
        ValueRef::Text(bytes) => json!(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(_) => Value::Null,
    }
}

fn row_to_json(row: &rusqlite::Row<'_>, cols: &[String]) -> rusqlite::Result<Value> {
    let mut map = Map::new();
    for (idx, name) in cols.iter().enumerate() {
        map.insert(name.clone(), sql_value_to_json(row.get_ref(idx)?));
    }
    Ok(Value::Object(map))
}

fn collect_rows(
    stmt: &mut rusqlite::Statement<'_>,
    params: &[SqlValue],
    cols: &[String],
) -> rusqlite::Result<Vec<Value>> {
    let rows = stmt.query_map(params_from_iter(params.iter()), |row| {
        row_to_json(row, cols)
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn column_names(stmt: &rusqlite::Statement<'_>) -> Vec<String> {
    stmt.column_names().map(|s| s.to_string()).collect()
}

/// JavaScript `parseInt(raw, 10)` prefix parsing: optional whitespace, sign,
/// leading digits; falls back to `default` when no digits are present.
fn js_parse_int(raw: &str, default: i64) -> i64 {
    let trimmed = raw.trim_start();
    let bytes = trimmed.as_bytes();
    let mut idx = 0usize;
    if idx < bytes.len() && (bytes[idx] == b'-' || bytes[idx] == b'+') {
        idx += 1;
    }
    let start_digits = idx;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }
    if idx == start_digits {
        return default;
    }
    trimmed[..idx].parse::<i64>().unwrap_or(default)
}

fn parse_tags_body(body: &Value) -> Option<Vec<String>> {
    match body.get("tags") {
        Some(Value::String(raw)) => Some(
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect(),
        ),
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
        ),
        _ => None,
    }
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        // Objects and arrays are always truthy in JavaScript.
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn json_value_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => json_value_display(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
    }
}

/// `new Date(value).toISOString()` for the coercions the invalidate route
/// accepts: numbers are epoch milliseconds, strings are parsed as dates.
fn js_date_to_iso(value: &Value) -> Option<String> {
    let ms = match value {
        Value::Null => Some(0.0),
        Value::Bool(b) => Some(f64::from(i32::from(*b))),
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.len() == 10 && trimmed.as_bytes().get(4) == Some(&b'-') {
                parse_iso_ms(&format!("{trimmed}T00:00:00.000Z")).map(|ms| ms as f64)
            } else {
                parse_iso_ms(trimmed).map(|ms| ms as f64)
            }
        }
        _ => None,
    }?;
    if !ms.is_finite() {
        return None;
    }
    let truncated = ms.trunc();
    if truncated.abs() > 8_640_000_000_000_000.0 {
        return None;
    }
    Some(iso_from_ms(truncated as i64))
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Effective UTF-16 end index for JS `String.prototype.slice(0, end)` where
/// `end` is `max_tokens * 4`: NaN clamps to 0, negatives count back from the
/// string's end, and values past the end return the whole string.
fn js_slice_end_units(s: &str, end: f64) -> usize {
    let total = utf16_len(s);
    if end.is_nan() {
        return 0;
    }
    if end.is_infinite() {
        return if end > 0.0 { total } else { 0 };
    }
    let truncated = end.trunc();
    if truncated >= 0.0 {
        if truncated >= total as f64 {
            total
        } else {
            truncated as usize
        }
    } else {
        let relative = total as f64 + truncated;
        if relative <= 0.0 {
            0
        } else {
            relative.min(total as f64) as usize
        }
    }
}

fn js_slice_utf16(s: &str, max_units: usize) -> String {
    let mut units = 0usize;
    let mut out = String::new();
    for ch in s.chars() {
        let width = ch.len_utf16();
        if units + width > max_units {
            break;
        }
        out.push(ch);
        units += width;
    }
    out
}

// ── Decisions: POST create ───────────────────────────────────────────────

fn handle_create_decision(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(body) = parse_json_body(request).filter(Value::is_object) else {
        return error_response(400, "project_root, title, and content are required");
    };
    let project_root = body
        .get("project_root")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let content = body
        .get("content")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let (Some(project_root), Some(title), Some(content)) = (project_root, title, content) else {
        return error_response(400, "project_root, title, and content are required");
    };

    let decision_type = match body.get("type") {
        None | Some(Value::Null) => "preference".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            return error_response(400, format!("Invalid type: {}", json_value_display(other)))
        }
    };
    if !VALID_DECISION_TYPES.contains(&decision_type.as_str()) {
        return error_response(400, format!("Invalid type: {decision_type}"));
    }

    let tags = parse_tags_body(&body);
    let db_path = decisions_db_path(state);
    if !db_path.is_file() {
        return error_response(
            503,
            "decisions.db not initialised — run trace-mcp serve first",
        );
    }
    let db = match open_decisions_rw(&db_path) {
        Ok(db) => db,
        Err(err) => return error_response(500, err.to_string()),
    };

    let git_branch = match body.get("git_branch") {
        Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => None,
        None => get_current_branch(Path::new(project_root)),
    };
    let source = body
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("manual")
        .to_string();
    let input = DecisionInput {
        title: title.to_string(),
        content: content.to_string(),
        r#type: decision_type,
        project_root: project_root.to_string(),
        service_name: None,
        symbol_id: body
            .get("symbol_id")
            .and_then(Value::as_str)
            .map(String::from),
        file_path: body
            .get("file_path")
            .and_then(Value::as_str)
            .map(String::from),
        tags,
        valid_from: None,
        session_id: None,
        source: Some(source),
        confidence: None,
        git_branch,
        review_status: None,
    };
    match db.add_decision(&input) {
        Ok(row) => match row.get("id").and_then(Value::as_i64) {
            Some(id) => HttpResponse::json(201, &json!({ "id": id })),
            None => error_response(500, "Failed to create decision"),
        },
        Err(err) => error_response(500, err.to_string()),
    }
}

// ── Decisions: PATCH update ──────────────────────────────────────────────

fn handle_update_decision(state: &Arc<State>, request: &HttpRequest, id: i64) -> HttpResponse {
    let parsed = parse_json_body(request);
    let body = match parsed {
        None => return error_response(400, "Invalid JSON body"),
        Some(value) if !js_truthy(&value) => return error_response(400, "Invalid JSON body"),
        Some(Value::Object(map)) => Value::Object(map),
        // Truthy non-object bodies have no own fields in JS (`body.type` etc.
        // read as undefined), so treat them as an empty patch.
        Some(_) => Value::Object(Map::new()),
    };

    if let Some(type_val) = body.get("type") {
        if js_truthy(type_val)
            && !type_val
                .as_str()
                .is_some_and(|t| VALID_DECISION_TYPES.contains(&t))
        {
            return error_response(
                400,
                format!("Invalid type: {}", json_value_display(type_val)),
            );
        }
    }

    let db_path = decisions_db_path(state);
    if !db_path.is_file() {
        return error_response(404, "decisions.db not found");
    }
    let db = match open_decisions_rw(&db_path) {
        Ok(db) => db,
        Err(err) => return error_response(500, err.to_string()),
    };

    let mut set_clauses: Vec<String> = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();
    for key in [
        "title",
        "content",
        "type",
        "symbol_id",
        "file_path",
        "tags",
        "source",
        "confidence",
    ] {
        if key == "tags" {
            if let Some(tags) = parse_tags_body(&body) {
                let encoded = serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into());
                set_clauses.push("tags = ?".into());
                values.push(SqlValue::Text(encoded));
            }
            continue;
        }
        let Some(value) = body.get(key) else {
            continue;
        };
        let sql_value = match value {
            Value::Null => SqlValue::Null,
            Value::Bool(b) => SqlValue::Integer(i64::from(*b)),
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    SqlValue::Integer(i)
                } else {
                    SqlValue::Real(n.as_f64().unwrap_or(0.0))
                }
            }
            Value::String(s) => SqlValue::Text(s.clone()),
            other => SqlValue::Text(other.to_string()),
        };
        set_clauses.push(format!("{key} = ?"));
        values.push(sql_value);
    }

    if !set_clauses.is_empty() {
        values.push(SqlValue::Integer(id));
        let sql = format!(
            "UPDATE decisions SET {}, updated_at = strftime('%s','now')*1000 WHERE id = ?",
            set_clauses.join(", ")
        );
        if let Err(err) = db.conn.execute(&sql, params_from_iter(values.iter())) {
            return error_response(500, err.to_string());
        }
    }
    let exists: bool = db
        .conn
        .query_row("SELECT 1 FROM decisions WHERE id = ?1", [id], |_| Ok(()))
        .optional()
        .map(|row| row.is_some())
        .unwrap_or(false);
    if exists {
        HttpResponse::json(200, &json!({ "ok": true }))
    } else {
        error_response(404, format!("Decision {id} not found"))
    }
}

// ── Decisions: invalidate / review ───────────────────────────────────────

fn handle_invalidate_decision(state: &Arc<State>, request: &HttpRequest, id: i64) -> HttpResponse {
    let body = parse_json_body(request)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let mut valid_until_iso: Option<String> = None;
    if let Some(raw) = body.get("valid_until") {
        valid_until_iso = js_date_to_iso(raw);
    }

    let db_path = decisions_db_path(state);
    if !db_path.is_file() {
        return error_response(404, "decisions.db not found");
    }
    let db = match open_decisions_rw(&db_path) {
        Ok(db) => db,
        Err(err) => return error_response(500, err.to_string()),
    };
    match db.invalidate_decision(id, valid_until_iso.as_deref()) {
        Ok(true) => HttpResponse::json(200, &json!({ "ok": true })),
        Ok(false) => error_response(
            404,
            format!("Decision {id} not found or already invalidated"),
        ),
        Err(err) => error_response(500, err.to_string()),
    }
}

fn handle_review_decision(state: &Arc<State>, request: &HttpRequest, id: i64) -> HttpResponse {
    let body = parse_json_body(request)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let status = body.get("status").and_then(Value::as_str).unwrap_or("");
    if !matches!(status, "pending" | "approved" | "rejected") {
        return error_response(
            400,
            "status must be one of: \"pending\", \"approved\", \"rejected\"",
        );
    }
    let db_path = decisions_db_path(state);
    if !db_path.is_file() {
        return error_response(404, "decisions.db not found");
    }
    let db = match open_decisions_rw(&db_path) {
        Ok(db) => db,
        Err(err) => return error_response(500, err.to_string()),
    };
    match db.set_review_status(id, status, None) {
        Ok(true) => HttpResponse::json(
            200,
            &json!({ "ok": true, "id": id, "review_status": status }),
        ),
        Ok(false) => error_response(404, format!("Decision {id} not found")),
        Err(err) => error_response(500, err.to_string()),
    }
}

// ── Decisions: GET list / timeline / stats ───────────────────────────────

fn empty_decisions_page(limit: i64, offset: i64) -> HttpResponse {
    HttpResponse::json(
        200,
        &json!({ "decisions": [], "total": 0, "limit": limit, "offset": offset }),
    )
}

fn handle_list_decisions(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project_root) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "Missing ?project= query param");
    };
    let q = request.query_param("q").unwrap_or("");
    let type_filter = request.query_param("type").unwrap_or("");
    let symbol_id = request.query_param("symbol_id").unwrap_or("");
    let file_path = request.query_param("file_path").unwrap_or("");
    let branch_param = request.query_param("branch").unwrap_or("current");
    let review_status_param = request.query_param("review_status").unwrap_or("");
    let include_pending = matches!(
        request.query_param("include_pending"),
        Some("1") | Some("true")
    );
    let limit = js_parse_int(request.query_param("limit").unwrap_or("50"), 50).clamp(1, 200);
    let offset = js_parse_int(request.query_param("offset").unwrap_or("0"), 0).max(0);

    let db_path = decisions_db_path(state);
    let Some(conn) = open_decisions_readonly(&db_path) else {
        return empty_decisions_page(limit, offset);
    };

    let mut conditions: Vec<String> = vec!["project_root = ?".into()];
    let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
    if !type_filter.is_empty() {
        conditions.push("type = ?".into());
        params_vec.push(SqlValue::Text(type_filter.to_string()));
    }
    if !symbol_id.is_empty() {
        conditions.push("symbol_id = ?".into());
        params_vec.push(SqlValue::Text(symbol_id.to_string()));
    }
    if !file_path.is_empty() {
        conditions.push("file_path = ?".into());
        params_vec.push(SqlValue::Text(file_path.to_string()));
    }
    if !q.is_empty() {
        let safe = escape_fts_query(q);
        if safe.is_empty() {
            return empty_decisions_page(limit, offset);
        }
        conditions
            .push("id IN (SELECT rowid FROM decisions_fts WHERE decisions_fts MATCH ?)".into());
        params_vec.push(SqlValue::Text(safe));
    }
    if branch_param != "all" {
        let resolved = if branch_param == "current" {
            get_current_branch(Path::new(project_root))
        } else {
            Some(branch_param.to_string())
        };
        if let Some(resolved) = resolved {
            conditions.push("(git_branch = ? OR git_branch IS NULL)".into());
            params_vec.push(SqlValue::Text(resolved));
        }
    }
    if matches!(review_status_param, "pending" | "approved" | "rejected") {
        conditions.push("review_status = ?".into());
        params_vec.push(SqlValue::Text(review_status_param.to_string()));
    } else if include_pending {
        conditions
            .push("(review_status IS NULL OR review_status IN ('approved','pending'))".into());
    } else {
        conditions.push("(review_status IS NULL OR review_status = 'approved')".into());
    }
    let where_clause = format!("WHERE {}", conditions.join(" AND "));

    let total: i64 = match conn.query_row(
        &format!("SELECT COUNT(*) FROM decisions {where_clause}"),
        params_from_iter(params_vec.iter()),
        |row| row.get(0),
    ) {
        Ok(total) => total,
        Err(err) => return error_response(500, err.to_string()),
    };

    let sql =
        format!("SELECT * FROM decisions {where_clause} ORDER BY valid_from DESC LIMIT ? OFFSET ?");
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return error_response(500, "Query failed");
    };
    let cols = column_names(&stmt);
    let mut list_params = params_vec;
    list_params.push(SqlValue::Integer(limit));
    list_params.push(SqlValue::Integer(offset));
    let decisions = match collect_rows(&mut stmt, &list_params, &cols) {
        Ok(rows) => rows,
        Err(err) => return error_response(500, err.to_string()),
    };
    HttpResponse::json(
        200,
        &json!({
            "decisions": decisions,
            "total": total,
            "limit": limit,
            "offset": offset,
        }),
    )
}

fn handle_decisions_timeline(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project_root) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "Missing ?project= query param");
    };
    let symbol_id = request.query_param("symbol_id").unwrap_or("");
    let file_path = request.query_param("file_path").unwrap_or("");
    let db_path = decisions_db_path(state);
    let Some(conn) = open_decisions_readonly(&db_path) else {
        return HttpResponse::json(200, &json!({ "entries": [] }));
    };
    let mut conditions: Vec<String> = vec!["project_root = ?".into()];
    let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
    if !symbol_id.is_empty() {
        conditions.push("symbol_id = ?".into());
        params_vec.push(SqlValue::Text(symbol_id.to_string()));
    }
    if !file_path.is_empty() {
        conditions.push("file_path = ?".into());
        params_vec.push(SqlValue::Text(file_path.to_string()));
    }
    let where_clause = format!("WHERE {}", conditions.join(" AND "));
    let sql = format!(
        "SELECT id, title, type, valid_from, valid_until, \
         CASE WHEN valid_until IS NULL THEN 1 ELSE 0 END as is_active \
         FROM decisions {where_clause} ORDER BY valid_from ASC LIMIT 200"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return error_response(500, "Query failed");
    };
    let cols = column_names(&stmt);
    match collect_rows(&mut stmt, &params_vec, &cols) {
        Ok(entries) => HttpResponse::json(200, &json!({ "entries": entries })),
        Err(err) => error_response(500, err.to_string()),
    }
}

fn handle_decisions_stats(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project_root) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "Missing ?project= query param");
    };
    let db_path = decisions_db_path(state);
    let Some(conn) = open_decisions_readonly(&db_path) else {
        return HttpResponse::json(
            200,
            &json!({
                "total": 0,
                "active": 0,
                "by_type": {},
                "by_source": {},
                "pending_reviews": 0,
            }),
        );
    };
    let project = SqlValue::Text(project_root.to_string());
    let total: i64 = match conn.query_row(
        "SELECT COUNT(*) FROM decisions WHERE project_root = ?1",
        [&project],
        |row| row.get(0),
    ) {
        Ok(value) => value,
        Err(err) => return error_response(500, err.to_string()),
    };
    let active: i64 = match conn.query_row(
        "SELECT COUNT(*) FROM decisions WHERE project_root = ?1 AND valid_until IS NULL",
        [&project],
        |row| row.get(0),
    ) {
        Ok(value) => value,
        Err(err) => return error_response(500, err.to_string()),
    };
    let pending_reviews: i64 = match conn.query_row(
        "SELECT COUNT(*) FROM decisions WHERE project_root = ?1 AND review_status = 'pending' AND valid_until IS NULL",
        [&project],
        |row| row.get(0),
    ) {
        Ok(value) => value,
        Err(err) => return error_response(500, err.to_string()),
    };
    let mut by_type = Map::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT type, COUNT(*) FROM decisions WHERE project_root = ?1 GROUP BY type")
    {
        let rows: rusqlite::Result<Vec<(String, i64)>> = stmt
            .query_map([&project], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(|rows| rows.collect());
        if let Ok(rows) = rows {
            for (key, count) in rows {
                by_type.insert(key, json!(count));
            }
        }
    }
    let mut by_source = Map::new();
    if let Ok(mut stmt) = conn
        .prepare("SELECT source, COUNT(*) FROM decisions WHERE project_root = ?1 GROUP BY source")
    {
        let rows: rusqlite::Result<Vec<(String, i64)>> = stmt
            .query_map([&project], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(|rows| rows.collect());
        if let Ok(rows) = rows {
            for (key, count) in rows {
                by_source.insert(key, json!(count));
            }
        }
    }
    HttpResponse::json(
        200,
        &json!({
            "total": total,
            "active": active,
            "by_type": Value::Object(by_type),
            "by_source": Value::Object(by_source),
            "pending_reviews": pending_reviews,
        }),
    )
}

// ── Corpora ──────────────────────────────────────────────────────────────

fn corpora_dir(state: &State) -> PathBuf {
    state.config.data_dir.join("corpora")
}

fn validate_corpus_name_message(name: &str) -> Result<(), String> {
    validate_corpus_name(name).map_err(|err| match err {
        TraceError::InvalidInput(msg) => msg,
        other => other.to_string(),
    })
}

fn load_corpus_manifest_in(dir: &Path, name: &str) -> Option<Value> {
    let path = dir.join(format!("{name}.json"));
    let raw = fs::read_to_string(path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    if parsed.get("name").and_then(Value::as_str) != Some(name) {
        return None;
    }
    Some(parsed)
}

fn handle_list_corpora(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project_root) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "Missing ?project= query param");
    };
    let dir = corpora_dir(state);
    if !dir.is_dir() {
        return HttpResponse::json(200, &json!({ "corpora": [] }));
    }
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) => return error_response(500, err.to_string()),
    };
    let name_pattern = Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$").expect("corpus pattern");
    let mut corpora: Vec<Value> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(name) = file_name.strip_suffix(".json") else {
            continue;
        };
        if !name_pattern.is_match(name) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if manifest.get("projectRoot").and_then(Value::as_str) != Some(project_root) {
            continue;
        }
        let mut item = Map::new();
        for field in [
            "name",
            "scope",
            "modulePath",
            "featureQuery",
            "tokenBudget",
            "createdAt",
            "updatedAt",
            "description",
            "symbolCount",
            "fileCount",
            "estimatedTokens",
        ] {
            if let Some(value) = manifest.get(field) {
                item.insert(field.to_string(), value.clone());
            }
        }
        let size_kb = match fs::metadata(dir.join(format!("{name}.pack.md"))) {
            Ok(meta) => js_number((meta.len() as f64 / 1024.0 * 10.0).round() / 10.0),
            Err(_) => Value::Null,
        };
        item.insert("sizeKB".into(), size_kb);
        corpora.push(Value::Object(item));
    }
    corpora.sort_by(|a, b| {
        let an = a.get("name").and_then(Value::as_str).unwrap_or("");
        let bn = b.get("name").and_then(Value::as_str).unwrap_or("");
        an.to_lowercase()
            .cmp(&bn.to_lowercase())
            .then_with(|| an.cmp(bn))
    });
    HttpResponse::json(200, &json!({ "corpora": corpora }))
}

fn handle_corpus_query(state: &Arc<State>, request: &HttpRequest, name: &str) -> HttpResponse {
    let Some(body) = parse_json_body(request).filter(Value::is_object) else {
        return error_response(400, "project_root and query are required");
    };
    let project_root = body
        .get("project_root")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let query = body
        .get("query")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let (Some(project_root), Some(query)) = (project_root, query) else {
        return error_response(400, "project_root and query are required");
    };
    if let Err(message) = validate_corpus_name_message(name) {
        return error_response(400, message);
    }
    let dir = corpora_dir(state);
    let Some(manifest) = load_corpus_manifest_in(&dir, name) else {
        return error_response(404, format!("Corpus \"{name}\" not found"));
    };
    if manifest.get("projectRoot").and_then(Value::as_str) != Some(project_root) {
        return error_response(403, "Corpus does not belong to the specified project");
    }
    let pack_body = match fs::read_to_string(dir.join(format!("{name}.pack.md"))) {
        Ok(body) => body,
        Err(_) => {
            return error_response(404, format!("Corpus pack file for \"{name}\" not found"));
        }
    };
    let max_tokens = match body.get("max_tokens") {
        None | Some(Value::Null) => 4000.0,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN).min(16000.0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<f64>()
            .map(|n| n.min(16000.0))
            .unwrap_or(f64::NAN),
        Some(Value::Bool(b)) => f64::from(i32::from(*b)).min(16000.0),
        Some(_) => f64::NAN,
    };
    let query_terms: Vec<String> = query
        .to_lowercase()
        .split(char::is_whitespace)
        .filter(|term| !term.is_empty())
        .map(String::from)
        .collect();
    let splitter = Regex::new(r"\n#{1,3} ").expect("section splitter");
    let sections: Vec<&str> = splitter.split(&pack_body).collect();
    let matched: Vec<&str> = sections
        .iter()
        .copied()
        .filter(|section| {
            let lower = section.to_lowercase();
            query_terms.iter().any(|term| lower.contains(term))
        })
        .collect();
    let chosen: &[&str] = if matched.is_empty() {
        &sections
    } else {
        &matched
    };
    let joined = chosen.join("\n\n");
    let cap_units = js_slice_end_units(&joined, max_tokens * 4.0);
    let excerpt = js_slice_utf16(&joined, cap_units);
    let tokens_used = utf16_len(&excerpt).div_ceil(4);
    HttpResponse::json(
        200,
        &json!({
            "excerpt": excerpt,
            "tokens_used": tokens_used,
            "corpus_name": name,
        }),
    )
}

fn handle_corpus_delete(state: &Arc<State>, request: &HttpRequest, name: &str) -> HttpResponse {
    let Some(project_root) = request
        .query_param("project_root")
        .filter(|p| !p.is_empty())
    else {
        return error_response(400, "Missing ?project_root= query param");
    };
    if let Err(message) = validate_corpus_name_message(name) {
        return error_response(400, message);
    }
    let dir = corpora_dir(state);
    let Some(manifest) = load_corpus_manifest_in(&dir, name) else {
        return error_response(404, format!("Corpus \"{name}\" not found"));
    };
    if manifest.get("projectRoot").and_then(Value::as_str) != Some(project_root) {
        return error_response(403, "Corpus does not belong to the specified project");
    }
    let _ = fs::remove_file(dir.join(format!("{name}.json")));
    let _ = fs::remove_file(dir.join(format!("{name}.pack.md")));
    HttpResponse::json(200, &json!({ "ok": true }))
}

// ── Sessions ─────────────────────────────────────────────────────────────

fn claude_projects_dir(home: &Path) -> PathBuf {
    home.join(".claude").join("projects")
}

/// `encodeDirName` (`src/analytics/log-parser.ts`): collapse runs of
/// `/`, `\`, `:` into one `-`.
fn encode_dir_name(project_path: &str) -> String {
    let mut out = String::with_capacity(project_path.len());
    let mut in_sep = false;
    for ch in project_path.chars() {
        if matches!(ch, '/' | '\\' | ':') {
            if !in_sep {
                out.push('-');
                in_sep = true;
            }
        } else {
            out.push(ch);
            in_sep = false;
        }
    }
    out
}

fn list_git_worktrees(root: &Path) -> Vec<String> {
    let output = Command::new("git")
        .args(["worktree", "list", "--porcelain"])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            line.strip_prefix("worktree ")
                .map(|rest| rest.trim().to_string())
        })
        .filter(|line| !line.is_empty())
        .collect()
}

fn session_candidates(project_root: &str) -> Vec<String> {
    let resolved = normalize_abs(Path::new(project_root))
        .to_string_lossy()
        .into_owned();
    let mut candidates: Vec<String> = vec![resolved.clone()];
    for worktree in list_git_worktrees(Path::new(&resolved)) {
        if !candidates.iter().any(|c| c == &worktree) {
            candidates.push(worktree);
        }
    }
    candidates
}

fn list_jsonl_paths(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(".jsonl"))
        })
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// `listSessionsForProject`: Claude Code + Claw Code session files for the
/// project root and its linked git worktrees.
fn list_project_session_paths(home: &Path, project_root: &str) -> HashSet<String> {
    let claude_dir = claude_projects_dir(home);
    let mut out = HashSet::new();
    for candidate in session_candidates(project_root) {
        for path in list_jsonl_paths(&claude_dir.join(encode_dir_name(&candidate))) {
            out.insert(path);
        }
        for path in list_jsonl_paths(&Path::new(&candidate).join(".claw").join("sessions")) {
            out.insert(path);
        }
    }
    out
}

fn read_session_cwd(session_path: &str) -> Option<String> {
    let file = fs::File::open(session_path).ok()?;
    let mut buf = Vec::new();
    file.take(64 * 1024).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    for line in text.split('\n') {
        let trimmed = line.trim();
        if !trimmed.starts_with('{') {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if let Some(cwd) = value.get("cwd").and_then(Value::as_str) {
            if !cwd.is_empty() {
                return Some(cwd.to_string());
            }
        }
    }
    None
}

fn is_claude_session_path(home: &Path, session_path: &str) -> bool {
    let path = Path::new(session_path);
    let Some(grandparent) = path.parent().and_then(|parent| parent.parent()) else {
        return false;
    };
    grandparent == claude_projects_dir(home)
}

fn session_id_from_path(session_path: &str) -> String {
    Path::new(session_path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.strip_suffix(".jsonl").unwrap_or(name).to_string())
        .unwrap_or_else(|| session_path.to_string())
}

fn owners_of(conn: &Connection, session_path: &str) -> Vec<String> {
    let basename = session_id_from_path(session_path);
    let Ok(mut stmt) =
        conn.prepare("SELECT DISTINCT project_root FROM decisions WHERE session_id IN (?1, ?2)")
    else {
        return Vec::new();
    };
    let rows: rusqlite::Result<Vec<String>> = stmt
        .query_map(params![basename, session_path], |row| row.get(0))
        .and_then(|rows| rows.collect());
    rows.unwrap_or_default()
}

fn meta_mtime_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn file_mtime_ms(path: &str) -> f64 {
    fs::metadata(path)
        .map(|meta| meta_mtime_ms(&meta))
        .unwrap_or(0.0)
}

fn handle_list_sessions(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project_root) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "Missing ?project= query param");
    };
    let limit = js_parse_int(request.query_param("limit").unwrap_or("100"), 100).clamp(1, 500);
    let db_path = decisions_db_path(state);
    let Some(conn) = open_decisions_readonly(&db_path) else {
        return HttpResponse::json(200, &json!({ "sessions": [] }));
    };
    let home = state.config.home_dir.as_path();
    let project_paths = list_project_session_paths(home, project_root);
    let resolved_root = normalize_abs(Path::new(project_root));
    let resolved_root_str = resolved_root.to_string_lossy().into_owned();
    let mut related: HashSet<String> = HashSet::new();
    related.insert(project_root.to_string());
    related.insert(resolved_root_str.clone());
    for worktree in list_git_worktrees(&resolved_root) {
        let resolved = normalize_abs(Path::new(&worktree))
            .to_string_lossy()
            .into_owned();
        related.insert(worktree);
        related.insert(resolved);
    }
    let mut claw_prefix = resolved_root
        .join(".claw")
        .join("sessions")
        .to_string_lossy()
        .into_owned();
    if !claw_prefix.ends_with('/') {
        claw_prefix.push('/');
    }

    let Ok(mut stmt) = conn.prepare(
        "SELECT session_path, mined_at, decisions_found FROM mined_sessions ORDER BY mined_at DESC",
    ) else {
        return error_response(500, "Query failed");
    };
    let rows: rusqlite::Result<Vec<(String, String, i64)>> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?.unwrap_or(0),
            ))
        })
        .and_then(|rows| rows.collect());
    let rows = match rows {
        Ok(rows) => rows,
        Err(err) => return error_response(500, err.to_string()),
    };

    let mut sessions: Vec<Value> = Vec::new();
    for (session_path, mined_at, decisions_found) in rows {
        let owners = owners_of(&conn, &session_path);
        let belongs = if !owners.is_empty() {
            owners.iter().any(|owner| related.contains(owner))
        } else if !project_paths.contains(&session_path) {
            session_path.starts_with(&claw_prefix)
        } else if !is_claude_session_path(home, &session_path) {
            true
        } else {
            match read_session_cwd(&session_path) {
                Some(cwd) => {
                    let resolved_cwd = normalize_abs(Path::new(&cwd))
                        .to_string_lossy()
                        .into_owned();
                    related.contains(&resolved_cwd)
                }
                None => false,
            }
        };
        if !belongs {
            continue;
        }
        sessions.push(json!({
            "session_path": session_path,
            "mined_at": mined_at,
            "decisions_found": decisions_found,
            "session_id": session_id_from_path(&session_path),
            "session_mtime_ms": js_number(file_mtime_ms(&session_path)),
        }));
        if sessions.len() >= limit as usize {
            break;
        }
    }
    HttpResponse::json(200, &json!({ "sessions": sessions }))
}

// ── Memory status ────────────────────────────────────────────────────────

/// Mirror `stripJsonComments` (`src/global.ts`): drop `//` line comments
/// outside string literals, then remove trailing commas before `}` / `]`.
fn strip_json_comments(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '"' {
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            out.extend(&chars[start..i]);
            continue;
        }
        if chars[i] == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    static TRAILING_COMMA: OnceLock<Regex> = OnceLock::new();
    static_regex(&TRAILING_COMMA, r",(\s*[}\]])")
        .replace_all(&out, "$1")
        .into_owned()
}

fn read_json_config(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&strip_json_comments(&raw)).ok()
}

fn load_local_config(
    home: &Path,
    global_config_path: &Path,
    project_root: &str,
) -> Option<Map<String, Value>> {
    const SEARCH_PLACES: [&str; 8] = [
        ".trace/.config.json",
        ".trace.json",
        ".trace-mcp/.config.json",
        ".trace-mcp.json",
        ".trace-mcp",
        ".config/trace.json",
        ".config/trace-mcp.json",
        "package.json",
    ];
    let stop_dir = trace_config::paths::canonical_compare_path(home);
    let global_configs = trace_config::paths::global_config_documents(home, global_config_path);
    let mut dir = trace_config::paths::canonical_compare_path(Path::new(project_root));
    loop {
        if dir == stop_dir {
            break;
        }
        for place in SEARCH_PLACES {
            let path = dir.join(place);
            if !path.is_file() {
                continue;
            }
            if trace_config::paths::is_global_config_candidate(&path, &global_configs) {
                continue;
            }
            let Some(parsed) = read_json_config(&path) else {
                continue;
            };
            if place == "package.json" {
                let Some(section) = parsed.get("trace-mcp") else {
                    continue;
                };
                return Some(section.as_object().cloned().unwrap_or_default());
            }
            return Some(parsed.as_object().cloned().unwrap_or_default());
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => break,
        }
    }
    None
}

fn memory_background_enabled(data_dir: &Path, home: &Path, project_root: &str) -> bool {
    let mut merged: Map<String, Value> = Map::new();
    if let Some(Value::Object(map)) = read_json_config(&data_dir.join(".config.json")) {
        let project_section = map
            .get("projects")
            .and_then(Value::as_object)
            .and_then(|projects| projects.get(project_root))
            .and_then(Value::as_object)
            .cloned();
        for (key, value) in map {
            if key != "projects" {
                merged.insert(key, value);
            }
        }
        if let Some(section) = project_section {
            for (key, value) in section {
                merged.insert(key, value);
            }
        }
    }
    if let Some(local) = load_local_config(home, &data_dir.join(".config.json"), project_root) {
        for (key, value) in local {
            merged.insert(key, value);
        }
    }
    merged
        .get("memory")
        .and_then(Value::as_object)
        .and_then(|memory| memory.get("background"))
        .and_then(Value::as_object)
        .and_then(|background| background.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn handle_memory_status(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let Some(project_root) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "Missing ?project= query param");
    };
    let enabled =
        memory_background_enabled(&state.config.data_dir, &state.config.home_dir, project_root);
    HttpResponse::json(200, &json!({ "backgroundEnabled": enabled }))
}

// ── Memory mine (one-shot regex pass) ────────────────────────────────────

fn mine_in_flight() -> &'static Mutex<HashSet<String>> {
    static SET: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HashSet::new()))
}

struct MineGuard(String);

impl Drop for MineGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = mine_in_flight().lock() {
            set.remove(&self.0);
        }
    }
}

fn handle_mine_memory(state: &Arc<State>, request: &HttpRequest) -> HttpResponse {
    let body = parse_json_body(request);
    let project_root = body
        .as_ref()
        .and_then(|b| b.get("project_root"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if project_root.is_empty() {
        return error_response(400, "Missing project_root in request body");
    }
    {
        let mut set = mine_in_flight().lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(project_root.to_string()) {
            return error_response(409, "A mining run for this project is already in progress");
        }
    }
    let _guard = MineGuard(project_root.to_string());
    let start = now_ms();
    if let Err(err) = fs::create_dir_all(&state.config.data_dir) {
        return error_response(500, err.to_string());
    }
    let db_path = decisions_db_path(state);
    let db = match open_decisions_rw(&db_path) {
        Ok(db) => db,
        Err(err) => return error_response(500, err.to_string()),
    };
    match run_regex_mine(&db, &state.config.home_dir, project_root) {
        Ok(stats) => HttpResponse::json(
            200,
            &json!({
                "scanned": stats.scanned,
                "mined": stats.mined,
                "added": stats.added,
                "durationMs": now_ms() - start,
            }),
        ),
        Err(err) => error_response(500, err),
    }
}

struct MineStats {
    scanned: i64,
    mined: i64,
    added: i64,
}

struct SessionFileEntry {
    path: String,
    project_path: String,
}

struct ConversationTurn {
    role: String,
    text: String,
    timestamp: String,
    referenced_files: Vec<String>,
    referenced_symbols: Vec<String>,
}

struct ExtractedDecision {
    title: String,
    content: String,
    r#type: &'static str,
    confidence: f64,
    file_path: Option<String>,
    symbol_id: Option<String>,
    tags: Vec<String>,
    timestamp: String,
}

struct DecisionPattern {
    regex: Regex,
    r#type: &'static str,
    confidence: f64,
    kind: PatternKind,
}

#[derive(Clone, Copy)]
enum PatternKind {
    FirstGroup,
    TechChoice,
    Comparison,
}

fn find_git_project_dir(raw: &Path) -> Option<PathBuf> {
    let mut dir = normalize_abs(raw);
    loop {
        if dir.join(".git").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn resolve_against(base: &Path, target: &str) -> PathBuf {
    let target_path = Path::new(target);
    if target_path.is_absolute() {
        normalize_abs(target_path)
    } else {
        normalize_abs(&base.join(target_path))
    }
}

fn detect_git_worktree_main_root(raw_project_path: &Path) -> Option<String> {
    let project_dir = find_git_project_dir(raw_project_path)?;
    let git_entry = project_dir.join(".git");
    let meta = fs::metadata(&git_entry).ok()?;
    if !meta.is_file() {
        return None;
    }
    let content = fs::read_to_string(&git_entry).ok()?;
    let trimmed = content.trim();
    let target = trimmed.strip_prefix("gitdir:")?.trim();
    let admin_dir = resolve_against(&project_dir, target);
    if admin_dir
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        != Some("worktrees")
    {
        return None;
    }
    let main_git_dir = match fs::read_to_string(admin_dir.join("commondir")) {
        Ok(raw) => resolve_against(&admin_dir, raw.trim()),
        Err(_) => normalize_abs(&admin_dir.join("..").join("..")),
    };
    let main_root = main_git_dir.parent()?.to_path_buf();
    match fs::metadata(main_root.join(".git")) {
        Ok(meta) if meta.is_dir() => {}
        _ => return None,
    }
    Some(main_root.to_string_lossy().into_owned())
}

fn adopt_worktree_root(raw_project_path: &str) -> String {
    match detect_git_worktree_main_root(Path::new(raw_project_path)) {
        Some(main) if main != raw_project_path => main,
        _ => raw_project_path.to_string(),
    }
}

fn discover_sessions(home: &Path, project_root: &str) -> Vec<SessionFileEntry> {
    let claude_dir = claude_projects_dir(home);
    let mut out = Vec::new();
    for candidate in session_candidates(project_root) {
        for path in list_jsonl_paths(&claude_dir.join(encode_dir_name(&candidate))) {
            out.push(SessionFileEntry {
                path,
                project_path: candidate.clone(),
            });
        }
        for path in list_jsonl_paths(&Path::new(&candidate).join(".claw").join("sessions")) {
            out.push(SessionFileEntry {
                path,
                project_path: candidate.clone(),
            });
        }
    }
    out
}

fn privacy_patterns() -> &'static [(Regex, Regex)] {
    static PATTERNS: OnceLock<Vec<(Regex, Regex)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        const TAGS: [&str; 6] = [
            "private",
            "persisted-output",
            "system-reminder",
            "ide_selection",
            "task-notification",
            "local-command-stdout",
        ];
        TAGS.iter()
            .map(|tag| {
                (
                    Regex::new(&format!(r"(?is)<{tag}\b[^>]*>.*?</{tag}>")).expect("privacy tag"),
                    Regex::new(&format!(r"(?is)<{tag}\b[^>]*>.*$")).expect("privacy tag open"),
                )
            })
            .collect()
    })
}

fn strip_privacy_tags(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = text.to_string();
    if text.len() > 256 * 1024 {
        for (_, open) in privacy_patterns() {
            out = open.replace_all(&out, "").into_owned();
        }
        return out;
    }
    for (paired, _) in privacy_patterns() {
        out = paired.replace_all(&out, "").into_owned();
    }
    out
}

fn is_internal_protocol_payload(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    strip_privacy_tags(text).trim().is_empty()
}

fn extract_turn_content(message: &Value, role: &str, timestamp: &str) -> Option<ConversationTurn> {
    let mut text_parts: Vec<String> = Vec::new();
    let mut referenced_files: Vec<String> = Vec::new();
    let mut referenced_symbols: Vec<String> = Vec::new();
    match message.get("content") {
        Some(Value::String(s)) => text_parts.push(s.clone()),
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::String(s) => text_parts.push(s.clone()),
                    Value::Object(obj) => {
                        if obj.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                                text_parts.push(text.to_string());
                            }
                        }
                        if obj.get("type").and_then(Value::as_str) == Some("tool_use") {
                            if let Some(input) = obj.get("input").and_then(Value::as_object) {
                                if let Some(file) = input.get("file_path").and_then(Value::as_str) {
                                    referenced_files.push(file.to_string());
                                }
                                if let Some(path) = input.get("path").and_then(Value::as_str) {
                                    referenced_files.push(path.to_string());
                                }
                                if let Some(symbol) = input.get("symbol_id").and_then(Value::as_str)
                                {
                                    referenced_symbols.push(symbol.to_string());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let raw_text = text_parts.join("\n");
    if is_internal_protocol_payload(&raw_text) {
        return None;
    }
    let text = strip_privacy_tags(&raw_text).trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some(ConversationTurn {
        role: role.to_string(),
        text,
        timestamp: timestamp.to_string(),
        referenced_files,
        referenced_symbols,
    })
}

/// Read exactly the `size - start_offset` bytes captured from metadata.
/// Bounds the read with `take` so lines appended while mining are left for
/// the next pass (cursor advances to `size`, never past or short of it).
fn read_session_chunk(
    file: &mut fs::File,
    start_offset: usize,
    size: usize,
) -> std::io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(start_offset as u64))?;
    let length = size.saturating_sub(start_offset);
    let mut bytes = Vec::with_capacity(length);
    file.by_ref().take(length as u64).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn parse_conversation_turns(
    path: &str,
    start_offset: usize,
) -> Result<(Vec<ConversationTurn>, usize, f64), String> {
    let meta = fs::metadata(path).map_err(|err| err.to_string())?;
    let size = meta.len() as usize;
    let modified_ms = meta_mtime_ms(&meta);
    if start_offset >= size {
        return Ok((Vec::new(), size, modified_ms));
    }
    let mut file = fs::File::open(path).map_err(|err| err.to_string())?;
    let prev_is_newline = if start_offset > 0 {
        let mut byte = [0u8; 1];
        file.seek(SeekFrom::Start((start_offset - 1) as u64))
            .map_err(|err| err.to_string())?;
        file.read_exact(&mut byte).map_err(|err| err.to_string())?;
        byte[0] == b'\n'
    } else {
        true
    };
    let bytes = read_session_chunk(&mut file, start_offset, size).map_err(|err| err.to_string())?;
    let mut content = String::from_utf8_lossy(&bytes).into_owned();
    if start_offset > 0 && !prev_is_newline {
        match content.find('\n') {
            Some(idx) => content = content[idx + 1..].to_string(),
            None => return Ok((Vec::new(), size, modified_ms)),
        }
    }
    let mut turns: Vec<ConversationTurn> = Vec::new();
    for line in content.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let timestamp = record
            .get("timestamp")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let record_type = record.get("type").and_then(Value::as_str).unwrap_or("");
        if record_type == "assistant" || record_type == "user" {
            let Some(message) = record.get("message") else {
                continue;
            };
            if let Some(turn) = extract_turn_content(message, record_type, &timestamp) {
                if utf16_len(&turn.text) > 20 {
                    turns.push(turn);
                }
            }
        }
        if record_type == "message" {
            let Some(message) = record.get("message") else {
                continue;
            };
            let role = match message.get("role").and_then(Value::as_str) {
                Some("assistant") => "assistant",
                Some("user") => "user",
                _ => continue,
            };
            if let Some(turn) = extract_turn_content(message, role, &timestamp) {
                if utf16_len(&turn.text) > 20 {
                    turns.push(turn);
                }
            }
        }
    }
    Ok((turns, size, modified_ms))
}

fn static_regex<'a>(cell: &'a OnceLock<Regex>, pattern: &str) -> &'a Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("invalid static regex"))
}

fn word_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    static_regex(&RE, r"[\p{L}\p{N}]+(?:['-][\p{L}\p{N}]+)*")
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.contains(&haystack)
}

const MID_CLAUSE_OPENERS: &[&str] = &[
    "so",
    "and",
    "but",
    "or",
    "nor",
    "yet",
    "because",
    "then",
    "thus",
    "hence",
    "also",
    "however",
    "therefore",
    "now",
    "it",
    "its",
    "it's",
    "this",
    "these",
    "those",
    "they",
    "them",
    "their",
    "he",
    "she",
    "we",
    "us",
];

const DANGLING_TAIL_TOKENS: &[&str] = &[
    "and", "or", "but", "nor", "so", "yet", "because", "since", "while", "if", "when", "that",
    "than", "then", "to", "of", "in", "on", "at", "by", "for", "with", "from", "into", "onto",
    "over", "under", "via", "as", "per", "is", "are", "was", "were", "be", "been", "being", "will",
    "would", "should", "could", "can", "may", "might", "must", "do", "does", "did", "has", "have",
    "had", "the", "a", "an", "this", "these", "those", "its", "their", "our", "your", "make",
    "add", "use", "set", "let", "keep", "move", "drop", "ship", "switch", "ensure", "prefer",
    "avoid", "wrap", "defer", "apply",
];

const BARE_PRONOUNS: &[&str] = &["it", "them", "this", "that"];

const TRUNCATED_CONTRACTION_STEMS: &[&str] = &[
    "i", "you", "he", "she", "we", "they", "it", "that", "there", "here", "what", "who", "let",
    "isn", "aren", "wasn", "weren", "don", "doesn", "didn", "won", "wouldn", "couldn", "shouldn",
    "can", "haven", "hasn", "hadn", "mustn", "needn", "ain",
];

const SEVERED_PREPOSITIONS: &[&str] = &[
    "from", "into", "onto", "out of", "per", "via", "above", "under", "during", "against",
    "between", "through",
];

const GENERIC_TITLE_STOPLIST: &[&str] = &[
    "investigation",
    "analysis",
    "debugging",
    "summary",
    "root cause",
    "the bug",
    "the fix",
    "the issue",
    "the problem",
    "confirmed",
    "verified",
    "found it",
];

const COMMON_VERBS: &[&str] = &[
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "being",
    "have",
    "has",
    "had",
    "having",
    "do",
    "does",
    "did",
    "doing",
    "can",
    "could",
    "will",
    "would",
    "shall",
    "should",
    "may",
    "might",
    "must",
    "use",
    "uses",
    "used",
    "using",
    "prefer",
    "prefers",
    "preferred",
    "preferring",
    "choose",
    "chooses",
    "chose",
    "chosen",
    "choosing",
    "select",
    "selects",
    "selected",
    "selecting",
    "opt",
    "opts",
    "opted",
    "opting",
    "switch",
    "switches",
    "switched",
    "switching",
    "migrate",
    "migrates",
    "migrated",
    "migrating",
    "adopt",
    "adopts",
    "adopted",
    "adopting",
    "pick",
    "picks",
    "picked",
    "picking",
    "keep",
    "keeps",
    "kept",
    "keeping",
    "leave",
    "leaves",
    "left",
    "leaving",
    "move",
    "moves",
    "moved",
    "moving",
    "set",
    "sets",
    "setting",
    "make",
    "makes",
    "made",
    "making",
    "drop",
    "drops",
    "dropped",
    "dropping",
    "add",
    "adds",
    "added",
    "adding",
    "remove",
    "removes",
    "removed",
    "removing",
    "replace",
    "replaces",
    "replaced",
    "replacing",
    "deploy",
    "deploys",
    "deployed",
    "deploying",
    "implement",
    "implements",
    "implemented",
    "implementing",
    "enable",
    "enables",
    "enabled",
    "enabling",
    "disable",
    "disables",
    "disabled",
    "disabling",
    "change",
    "changes",
    "changed",
    "changing",
    "split",
    "splits",
    "splitting",
    "merge",
    "merges",
    "merged",
    "merging",
    "avoid",
    "avoids",
    "avoided",
    "avoiding",
    "defer",
    "defers",
    "deferred",
    "deferring",
    "guard",
    "guards",
    "guarded",
    "guarding",
    "prevent",
    "prevents",
    "prevented",
    "preventing",
    "run",
    "runs",
    "ran",
    "running",
    "build",
    "builds",
    "built",
    "building",
    "write",
    "writes",
    "wrote",
    "written",
    "writing",
    "read",
    "reads",
    "reading",
    "find",
    "finds",
    "found",
    "finding",
    "fix",
    "fixes",
    "fixed",
    "fixing",
    "solve",
    "solves",
    "solved",
    "solving",
    "flip",
    "flips",
    "flipped",
    "flipping",
    "route",
    "routes",
    "routed",
    "routing",
    "wrap",
    "wraps",
    "wrapped",
    "wrapping",
    "handle",
    "handles",
    "handled",
    "handling",
    "support",
    "supports",
    "supported",
    "supporting",
    "draw",
    "draws",
    "drew",
    "drawn",
    "drawing",
    "stick",
    "sticks",
    "stuck",
    "sticking",
    "take",
    "takes",
    "took",
    "taken",
    "taking",
    "give",
    "gives",
    "gave",
    "given",
    "giving",
    "put",
    "puts",
    "putting",
    "cut",
    "cuts",
    "cutting",
    "stop",
    "stops",
    "stopped",
    "stopping",
    "start",
    "starts",
    "started",
    "starting",
    "need",
    "needs",
    "needed",
    "needing",
    "require",
    "requires",
    "required",
    "requiring",
    "allow",
    "allows",
    "allowed",
    "allowing",
    "ensure",
    "ensures",
    "ensured",
    "ensuring",
    "store",
    "stores",
    "stored",
    "storing",
    "load",
    "loads",
    "loaded",
    "loading",
    "save",
    "saves",
    "saved",
    "saving",
    "serve",
    "serves",
    "served",
    "serving",
    "send",
    "sends",
    "sent",
    "sending",
    "emit",
    "emits",
    "emitted",
    "emitting",
    "pass",
    "passes",
    "passed",
    "passing",
    "fail",
    "fails",
    "failed",
    "failing",
    "check",
    "checks",
    "checked",
    "checking",
    "verify",
    "verifies",
    "verified",
    "verifying",
    "test",
    "tests",
    "tested",
    "testing",
    "monitor",
    "monitors",
    "monitored",
    "monitoring",
    "track",
    "tracks",
    "tracked",
    "tracking",
    "ship",
    "ships",
    "shipped",
    "shipping",
];

fn has_verb(s: &str) -> bool {
    for m in word_regex().find_iter(s) {
        let lower = m.as_str().to_lowercase();
        if contains_any(&lower, COMMON_VERBS) {
            return true;
        }
        if lower.chars().count() >= 4
            && (lower.ends_with("ed")
                || lower.ends_with("ing")
                || lower.ends_with("ize")
                || lower.ends_with("ized")
                || lower.ends_with("ise")
                || lower.ends_with("ised"))
        {
            return true;
        }
    }
    false
}

fn starts_mid_clause(s: &str) -> bool {
    let trimmed = s.trim_start();
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    let word: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || *c == '\'' || *c == '-')
        .collect();
    !word.is_empty() && contains_any(&word, MID_CLAUSE_OPENERS)
}

fn starts_severed_preposition(s: &str) -> bool {
    let trimmed = s.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    if lower.starts_with("out of ") || lower == "out of" {
        return true;
    }
    let first: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if first.is_empty() {
        return false;
    }
    contains_any(&first.to_ascii_lowercase(), SEVERED_PREPOSITIONS)
}

fn starts_amputated_subject(s: &str) -> bool {
    let trimmed = s.trim_start();
    if trimmed.is_empty() {
        return false;
    }
    static AMPUTATED: OnceLock<Regex> = OnceLock::new();
    static COMPANION: OnceLock<Regex> = OnceLock::new();
    let amp = static_regex(
        &AMPUTATED,
        r"(?i)^(?:the|a|an)\s+[a-zA-Z0-9_-]+\s+(?:in|of|for|with|at|on|from|about)\b",
    );
    if !amp.is_match(trimmed) {
        return false;
    }
    let companion = static_regex(&COMPANION, r"(?i)\b(?:instead of|rather than|over)\b");
    if let Some(m) = companion.find(trimmed) {
        let before = &trimmed[..m.start()];
        if !has_verb(before) {
            return true;
        }
    }
    false
}

fn ends_mid_clause(s: &str) -> bool {
    let mut pre_quote = s.trim_end();
    loop {
        if let Some(stripped) = pre_quote.strip_suffix("...") {
            pre_quote = stripped;
        } else if let Some(stripped) = pre_quote.strip_suffix('…') {
            pre_quote = stripped;
        } else {
            break;
        }
    }
    if let Some(rest) = pre_quote.strip_suffix('\'') {
        let stem: String = rest
            .chars()
            .rev()
            .take_while(|ch| ch.is_ascii_alphabetic())
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
            .to_ascii_lowercase();
        if !stem.is_empty() && contains_any(&stem, TRUNCATED_CONTRACTION_STEMS) {
            static BALANCED_QUOTE: OnceLock<Regex> = OnceLock::new();
            let balanced = static_regex(&BALANCED_QUOTE, r"(?:^|[\s([{])'[a-zA-Z]+'$");
            if !balanced.is_match(pre_quote) {
                return true;
            }
        }
    }
    let trimmed = pre_quote.trim_end_matches(&[')', ']', '}', '"', '\'', '`'][..]);
    if trimmed.is_empty() {
        return false;
    }
    if matches!(trimmed.chars().last(), Some('.' | '!' | '?' | ':' | ';')) {
        return false;
    }
    let words: Vec<String> = word_regex()
        .find_iter(trimmed)
        .map(|m| m.as_str().to_lowercase())
        .collect();
    let Some(last) = words.last() else {
        return false;
    };
    if contains_any(last, DANGLING_TAIL_TOKENS) {
        return true;
    }
    if words.len() >= 2 && contains_any(last, BARE_PRONOUNS) {
        let prev = &words[words.len() - 2];
        if contains_any(prev, DANGLING_TAIL_TOKENS) {
            return true;
        }
    }
    false
}

fn has_short_ellipsis(t: &str) -> bool {
    utf16_len(t) <= 83 && (t.contains("...") || t.contains('…'))
}

fn has_unbalanced_markers(s: &str) -> bool {
    if !s.matches('`').count().is_multiple_of(2) {
        return true;
    }
    if !s.matches("**").count().is_multiple_of(2) {
        return true;
    }
    let mut stack: Vec<char> = Vec::new();
    for ch in s.chars() {
        match ch {
            '(' | '[' | '{' => stack.push(ch),
            ')' if stack.pop() != Some('(') => return true,
            ']' if stack.pop() != Some('[') => return true,
            '}' if stack.pop() != Some('{') => return true,
            _ => {}
        }
    }
    !stack.is_empty()
}

fn has_table_remnant(s: &str) -> bool {
    static DOUBLE_PIPE: OnceLock<Regex> = OnceLock::new();
    static TRAIL_CELL: OnceLock<Regex> = OnceLock::new();
    if static_regex(&DOUBLE_PIPE, r"\|\s*\|").is_match(s) {
        return true;
    }
    if s.matches('|').count() >= 2 {
        return true;
    }
    static_regex(&TRAIL_CELL, r"\|\s*[A-Za-z]\d{1,3}\s*$").is_match(s)
}

fn has_grounding_signal(s: &str) -> bool {
    static LEAD: OnceLock<Regex> = OnceLock::new();
    static CODE: OnceLock<Regex> = OnceLock::new();
    static ACRONYM: OnceLock<Regex> = OnceLock::new();
    static CAP_TERM: OnceLock<Regex> = OnceLock::new();
    static SNAKE: OnceLock<Regex> = OnceLock::new();
    static PATH: OnceLock<Regex> = OnceLock::new();
    static IDENT: OnceLock<Regex> = OnceLock::new();
    let lead = static_regex(
        &LEAD,
        r"(?i)^(?:i|me|my|mine|we|us|our|ours|you|your|yours)\b",
    );
    let rest = lead.replace(s, "");
    if static_regex(&CODE, r"`[^`]+`").is_match(&rest) {
        return true;
    }
    if static_regex(&ACRONYM, r"\b[A-Z]{2,}\b").is_match(&rest) {
        return true;
    }
    if static_regex(&CAP_TERM, r"\b[A-Z][a-zA-Z0-9]{2,}\b").is_match(&rest) {
        return true;
    }
    if rest.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    if static_regex(&SNAKE, r"(?i)[a-z]+_[a-z_]+").is_match(&rest) {
        return true;
    }
    if static_regex(&PATH, r"(?i)[a-z]+/[a-z]+").is_match(&rest) {
        return true;
    }
    static_regex(&IDENT, r"(?i)[a-z0-9]{2,}[._-][a-z0-9]{2,}").is_match(&rest)
}

fn has_narration_marker(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_lowercase();
    if contains_any(&lower, GENERIC_TITLE_STOPLIST) {
        return true;
    }
    static LEAD_VERB: OnceLock<Regex> = OnceLock::new();
    static FILLER: OnceLock<Regex> = OnceLock::new();
    static PHRASES: OnceLock<Regex> = OnceLock::new();
    if static_regex(
        &LEAD_VERB,
        r"(?i)^(?:nailed|confirmed|found|verified|fixed|solved|spotted|discovered)\b(?:$|\s*[—–,.:])",
    )
    .is_match(trimmed)
    {
        return true;
    }
    if static_regex(
        &FILLER,
        r"(?i)^(?:confirmed|verified)\s+with\s+(?:the\s+)?(?:hard\s+numbers|numbers|logs|data)$",
    )
    .is_match(trimmed)
    {
        return true;
    }
    if static_regex(
        &PHRASES,
        r"(?i)\b(?:let me|let's|i'll|i will|we'll|going to)\b",
    )
    .is_match(trimmed)
    {
        return true;
    }
    static FIRST_PERSON: OnceLock<Regex> = OnceLock::new();
    static_regex(
        &FIRST_PERSON,
        r"(?i)^(?:i|me|my|mine|we|us|our|ours|you|your|yours)\b",
    )
    .is_match(trimmed)
        && !has_grounding_signal(trimmed)
}

fn is_complete_statement(title: &str) -> bool {
    let t = title.trim();
    if utf16_len(t) < 8 {
        return false;
    }
    if starts_mid_clause(t)
        || starts_severed_preposition(t)
        || starts_amputated_subject(t)
        || ends_mid_clause(t)
    {
        return false;
    }
    if matches!(t.chars().last(), Some(':' | ';' | '—' | '–' | '-')) {
        return false;
    }
    if has_short_ellipsis(t)
        || has_unbalanced_markers(t)
        || has_table_remnant(t)
        || has_narration_marker(t)
    {
        return false;
    }
    static ENTITY_COMPARISON: OnceLock<Regex> = OnceLock::new();
    static SPECIAL_PREFIX: OnceLock<Regex> = OnceLock::new();
    let entity_comparison = static_regex(
        &ENTITY_COMPARISON,
        r"(?i)^`?[A-Za-z0-9_.-]+`?\s+(?:instead of|rather than|over)\s+`?[A-Za-z0-9_.-]+`?$",
    )
    .is_match(t);
    let special_prefix = static_regex(
        &SPECIAL_PREFIX,
        r"(?i)^(?:root cause|decision|the fix|the bug|the issue|the problem)\s*[:—–]",
    )
    .is_match(t);
    has_verb(t) || entity_comparison || special_prefix
}

fn decision_patterns() -> &'static Vec<DecisionPattern> {
    static PATTERNS: OnceLock<Vec<DecisionPattern>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let mk = |pattern: &str, r#type: &'static str, confidence: f64, kind: PatternKind| {
            DecisionPattern {
                regex: Regex::new(pattern).expect("decision pattern"),
                r#type,
                confidence,
                kind,
            }
        };
        vec![
            mk(
                r"(?i)(?:decided|choose|chose|going with|we(?:'ll| will) use|opting for|switching to|migrating to)\s+(.{10,120}?)(?:\.|$|\n)",
                "architecture_decision",
                0.85,
                PatternKind::FirstGroup,
            ),
            mk(
                r"(?i)(?:using|picked|selected|adopted)\s+(\S+(?:\s+\S+){0,4})\s+(?:because|since|for|due to|as it)\s+(.{10,120}?)(?:\.|$|\n)",
                "tech_choice",
                0.8,
                PatternKind::TechChoice,
            ),
            mk(
                // Rust's regex engine has no lookahead; capture the boundary
                // lookahead's terminator as group 4 and exclude it from the
                // bounded context window (the title only reads groups 1–3).
                r"(?i)([^.\n!?—–;]{2,100}?)\s+\b(instead of|rather than)\b\s+([^.\n!?—–;]{2,80}?)([.!?,;—–\n]|\s+(?:because|since|due to|as it)\b|\z)",
                "tech_choice",
                0.75,
                PatternKind::Comparison,
            ),
            mk(
                r"(?i)(?:the (?:bug|issue|problem|error) (?:was|is)|root cause|caused by|the fix (?:was|is))\s+(.{10,150}?)(?:\.|$|\n)",
                "bug_root_cause",
                0.85,
                PatternKind::FirstGroup,
            ),
            mk(
                r"(?i)(?:(?:I |we |you should )prefer|always (?:use|do)|never (?:use|do)|convention is|standard is)\s+(.{10,120}?)(?:\.|$|\n)",
                "preference",
                0.7,
                PatternKind::FirstGroup,
            ),
            mk(
                r"(?i)(?:trade-?off|downside (?:is|was)|the cost of|drawback)\s+(.{10,150}?)(?:\.|$|\n)",
                "tradeoff",
                0.75,
                PatternKind::FirstGroup,
            ),
            mk(
                r"(?i)(?:discovered that|found out (?:that)?|turns out|TIL|it appears that|realized that)\s+(.{10,150}?)(?:\.|$|\n)",
                "discovery",
                0.8,
                PatternKind::FirstGroup,
            ),
            mk(
                r"(?i)(?:from now on|going forward|the rule is|naming convention|our convention)\s+(.{10,120}?)(?:\.|$|\n)",
                "convention",
                0.8,
                PatternKind::FirstGroup,
            ),
        ]
    })
}

fn context_boosters() -> &'static Vec<Regex> {
    static BOOSTERS: OnceLock<Vec<Regex>> = OnceLock::new();
    BOOSTERS.get_or_init(|| {
        [
            r"(?i)\bbecause\b",
            r"(?i)\breason(?:ing)?\b",
            r"(?i)\bwhy\b",
            r"(?i)\bpros?\s+(?:and|&)\s+cons?\b",
            r"(?i)\balternative",
            r"(?i)\barchitecture\b",
            r"(?i)\bdesign decision\b",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("booster"))
        .collect()
    })
}

fn tag_patterns() -> &'static [(Regex, &'static str)] {
    static TAGS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    TAGS.get_or_init(|| {
        [
            (r"(?i)\bauth(?:entication|orization)?\b", "auth"),
            (
                r"(?i)\bdatabase|db|sql|postgres|mysql|sqlite|mongo",
                "database",
            ),
            (r"(?i)\bapi\b|endpoint|route|REST|GraphQL", "api"),
            (r"(?i)\btest(?:ing|s)?\b|jest|vitest|mocha", "testing"),
            (
                r"(?i)\bperformance|optimization|cache|latency",
                "performance",
            ),
            (r"(?i)\bsecurity|vulnerability|CVE|OWASP", "security"),
            (r"(?i)\bdeploy|CI|CD|pipeline|docker|k8s", "devops"),
            (r"(?i)\btype(?:script)?|typing|generic", "typescript"),
            (r"(?i)\brefactor|clean.?up|tech.?debt", "refactoring"),
            (r"(?i)\bmigrat(?:e|ion)", "migration"),
        ]
        .iter()
        .map(|(pattern, tag)| (Regex::new(pattern).expect("tag pattern"), *tag))
        .collect()
    })
}

fn infer_tags(content: &str) -> Vec<String> {
    tag_patterns()
        .iter()
        .filter(|(regex, _)| regex.is_match(content))
        .map(|(_, tag)| tag.to_string())
        .collect()
}

fn clean_comparison_prefix(prefix: &str) -> String {
    let mut s = prefix.trim().to_string();
    loop {
        let chars: Vec<char> = s.chars().collect();
        let mut idx = 0usize;
        while idx < chars.len() && matches!(chars[idx], '#' | '>' | '*' | '-') {
            idx += 1;
        }
        if idx > 0 && idx < chars.len() && chars[idx].is_whitespace() {
            while idx < chars.len() && chars[idx].is_whitespace() {
                idx += 1;
            }
            s = chars[idx..].iter().collect();
            continue;
        }
        let digits: String = chars.iter().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest_idx = digits.chars().count();
            if chars.get(rest_idx) == Some(&'.') {
                let mut after = rest_idx + 1;
                if after < chars.len() && chars[after].is_whitespace() {
                    while after < chars.len() && chars[after].is_whitespace() {
                        after += 1;
                    }
                    s = chars[after..].iter().collect();
                    continue;
                }
            }
        }
        break;
    }
    if let Some(last_comma) = s.rfind(',') {
        let after = s[last_comma + 1..].trim();
        if utf16_len(after) >= 10 {
            s = after.to_string();
        }
    }
    if utf16_len(&s) > 80 {
        let chars: Vec<char> = s.chars().collect();
        let start = chars.len().saturating_sub(80);
        if let Some(pos) = chars[start..].iter().position(|c| *c == ' ') {
            s = chars[start + pos + 1..]
                .iter()
                .collect::<String>()
                .trim()
                .to_string();
        }
    }
    s
}

fn clean_comparison_suffix(suffix: &str) -> String {
    let mut s = suffix.trim().to_string();
    if let Some(idx) = s.find([':', ';', '—', '–']) {
        s = s[..idx].trim().to_string();
    }
    static CUT: OnceLock<Regex> = OnceLock::new();
    let cut = static_regex(&CUT, r"(?i)\s+(?:because|since|due to|as it|as we)\b.*$");
    if cut.is_match(&s) {
        s = cut.replace(&s, "").trim().to_string();
    }
    s = s
        .trim_end_matches(&[' ', ',', ';', ':', '—', '–', '-'][..])
        .trim()
        .to_string();
    if utf16_len(&s) > 60 {
        let chars: Vec<char> = s.chars().collect();
        let upto = 60.min(chars.len().saturating_sub(1));
        if let Some(idx) = chars[..=upto].iter().rposition(|c| *c == ' ') {
            s = chars[..idx].iter().collect::<String>().trim().to_string();
        }
    }
    s
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric()
        || ch == '_'
        || matches!(
            ch as u32,
            0x0300..=0x036f
                | 0x1ab0..=0x1aff
                | 0x1dc0..=0x1dff
                | 0x20d0..=0x20ff
                | 0xfe20..=0xfe2f
        )
}

fn bounded_decision_context(text: &str, byte_start: usize, byte_end: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let match_start = text[..byte_start].chars().count();
    let match_end = match_start + text[byte_start..byte_end].chars().count();
    let len = chars.len();
    let mut start = match_start.saturating_sub(200);
    let mut end = (match_end + 200).min(len);
    let mut guard = 0usize;
    while start > 0 && start < match_start && guard < 400 {
        if is_word_char(chars[start - 1]) && is_word_char(chars[start]) {
            start += 1;
            guard += 1;
        } else {
            break;
        }
    }
    let mut guard = 0usize;
    while end > match_end && end < len && guard < 400 {
        if is_word_char(chars[end - 1]) && is_word_char(chars[end]) {
            end -= 1;
            guard += 1;
        } else {
            break;
        }
    }
    chars[start..end]
        .iter()
        .collect::<String>()
        .trim()
        .to_string()
}

// ── Mined-decision quality gate (`src/memory/decision-quality.ts`) ────────

fn count_words(s: &str) -> usize {
    word_regex().find_iter(s).count()
}

/// `hasNonLatinLetter`: strip code spans then trip on any Cyrillic/Greek/CJK/
/// Hebrew/Arabic/Hangul/Indic letter (the hard non-English tripwire).
fn has_non_latin_letter(s: &str) -> bool {
    static BALANCED_SPAN: OnceLock<Regex> = OnceLock::new();
    let mut prose = static_regex(&BALANCED_SPAN, r"`[^`]*`")
        .replace_all(s, " ")
        .into_owned();
    if let Some(tick) = prose.find('`') {
        prose.truncate(tick);
    }
    prose.chars().any(|ch| {
        let cp = ch as u32;
        (0x0400..=0x052f).contains(&cp)
            || (0x0370..=0x03ff).contains(&cp)
            || (0x1f00..=0x1fff).contains(&cp)
            || (0x0590..=0x05ff).contains(&cp)
            || (0x0600..=0x06ff).contains(&cp)
            || (0x0750..=0x077f).contains(&cp)
            || (0x4e00..=0x9fff).contains(&cp)
            || (0x3040..=0x30ff).contains(&cp)
            || (0xac00..=0xd7af).contains(&cp)
            || (0x0900..=0x097f).contains(&cp)
            || (0x0e00..=0x0e7f).contains(&cp)
            || (0x0980..=0x09ff).contains(&cp)
    })
}

fn has_ellipsis(s: &str) -> bool {
    s.contains("...") || s.contains('…')
}

fn mined_reject_reason(title: &str, content: &str) -> Option<&'static str> {
    let t = title.trim();
    let c = content.trim();
    if t.is_empty() {
        return Some("title_too_short");
    }
    if utf16_len(t) < 8 {
        return Some("title_too_short");
    }
    if t.contains('\u{FFFD}') || c.contains('\u{FFFD}') {
        return Some("broken_encoding");
    }
    if has_non_latin_letter(t) || has_non_latin_letter(c) {
        return Some("non_english");
    }
    if is_content_non_english(t) || (!c.is_empty() && is_content_non_english(c)) {
        return Some("non_english");
    }
    if starts_mid_clause(t) || starts_severed_preposition(t) {
        return Some("title_mid_clause");
    }
    if starts_amputated_subject(t) {
        return Some("title_incomplete");
    }
    if has_narration_marker(t) {
        return Some("title_narration");
    }
    if ends_mid_clause(t)
        || has_short_ellipsis(t)
        || has_unbalanced_markers(t)
        || has_table_remnant(t)
        || matches!(t.chars().last(), Some(':' | ';' | '—' | '–' | '-'))
    {
        return Some("title_truncated");
    }
    if !is_complete_statement(t) {
        return Some("title_incomplete");
    }
    if utf16_len(c) < 16 || count_words(c) < 4 {
        return Some("content_too_short");
    }
    if has_ellipsis(c) {
        return Some("content_truncated");
    }
    if ends_mid_clause(c) || has_unbalanced_markers(c) {
        return Some("content_truncated");
    }
    None
}

fn extract_decisions(turns: &[ConversationTurn]) -> Vec<ExtractedDecision> {
    let mut decisions: Vec<ExtractedDecision> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (turn_index, turn) in turns.iter().enumerate() {
        if turn.role != "assistant" {
            continue;
        }
        let context_text = if turn_index > 0 && turns[turn_index - 1].role == "user" {
            format!("{}\n---\n{}", turns[turn_index - 1].text, turn.text)
        } else {
            turn.text.clone()
        };
        let booster_count = context_boosters()
            .iter()
            .filter(|regex| regex.is_match(&context_text))
            .count();
        let booster_multiplier = 1.0 + booster_count as f64 * 0.05;
        let mut nearby_files: Vec<String> = Vec::new();
        let mut nearby_symbols: Vec<String> = Vec::new();
        let start_turn = turn_index.saturating_sub(1);
        let end_turn = (turn_index + 1).min(turns.len() - 1);
        for nearby in &turns[start_turn..=end_turn] {
            for file in &nearby.referenced_files {
                if !nearby_files.contains(file) {
                    nearby_files.push(file.clone());
                }
            }
            for symbol in &nearby.referenced_symbols {
                if !nearby_symbols.contains(symbol) {
                    nearby_symbols.push(symbol.clone());
                }
            }
        }
        for pattern in decision_patterns() {
            for captures in pattern.regex.captures_iter(&turn.text) {
                let Some(whole) = captures.get(0) else {
                    continue;
                };
                let mut title = match pattern.kind {
                    PatternKind::FirstGroup => captures
                        .get(1)
                        .and_then(|m| sanitize_title(m.as_str().trim())),
                    PatternKind::TechChoice => match (captures.get(1), captures.get(2)) {
                        (Some(first), Some(second)) => sanitize_title(&format!(
                            "Use {}: {}",
                            first.as_str().trim(),
                            second.as_str().trim()
                        )),
                        _ => None,
                    },
                    PatternKind::Comparison => {
                        let prefix = captures
                            .get(1)
                            .map(|m| clean_comparison_prefix(m.as_str()))
                            .unwrap_or_default();
                        let connector = captures
                            .get(2)
                            .map(|m| m.as_str().trim().to_string())
                            .unwrap_or_default();
                        let suffix = captures
                            .get(3)
                            .map(|m| clean_comparison_suffix(m.as_str()))
                            .unwrap_or_default();
                        if prefix.is_empty() || suffix.is_empty() {
                            None
                        } else {
                            sanitize_title(&format!("{prefix} {connector} {suffix}"))
                        }
                    }
                };
                let match_end = match pattern.kind {
                    PatternKind::Comparison => captures
                        .get(4)
                        .map_or(whole.end(), |boundary| boundary.start()),
                    _ => whole.end(),
                };
                let content = bounded_decision_context(&turn.text, whole.start(), match_end);
                if title.as_deref().is_none_or(|t| !is_complete_statement(t)) {
                    let match_line_start = turn.text[..whole.start()]
                        .rfind('\n')
                        .map_or(0, |idx| idx + 1);
                    let match_line_end = turn.text[whole.start()..]
                        .find('\n')
                        .map_or(turn.text.len(), |idx| whole.start() + idx);
                    let match_line = turn.text[match_line_start..match_line_end].trim();
                    let first_line = content.split('\n').next().unwrap_or("").trim();
                    let from_match = sanitize_title(match_line);
                    let from_content = sanitize_title(first_line);
                    if let Some(candidate) = from_match.filter(|c| is_complete_statement(c)) {
                        title = Some(candidate);
                    } else if let Some(candidate) =
                        from_content.filter(|c| is_complete_statement(c))
                    {
                        title = Some(candidate);
                    } else {
                        continue;
                    }
                }
                let Some(title) = title else {
                    continue;
                };
                let title_key = title
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase();
                if !seen.insert(title_key) {
                    continue;
                }
                if is_content_non_english(&content) {
                    continue;
                }
                if mined_reject_reason(&title, &content).is_some() {
                    continue;
                }
                let mut confidence = (pattern.confidence * booster_multiplier).min(0.99);
                if is_single_line_ending_with_colon(&content) {
                    confidence = confidence.min(0.45);
                }
                let tags = infer_tags(&content);
                decisions.push(ExtractedDecision {
                    title,
                    content,
                    r#type: pattern.r#type,
                    confidence,
                    file_path: nearby_files.first().cloned(),
                    symbol_id: nearby_symbols.first().cloned(),
                    tags,
                    timestamp: if turn.timestamp.is_empty() {
                        now_iso()
                    } else {
                        turn.timestamp.clone()
                    },
                });
            }
        }
    }
    decisions.retain(|decision| decision.confidence >= 0.4);
    decisions
}

fn get_session_cursor(
    conn: &Connection,
    session_path: &str,
    current_size: i64,
    current_modified_ms: f64,
) -> Option<usize> {
    let row: Option<(i64, f64, f64)> = conn
        .query_row(
            "SELECT cursor_offset, last_size, last_modified_ms FROM mined_sessions WHERE session_path = ?1",
            [session_path],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?, row.get::<_, f64>(2)?)),
        )
        .optional()
        .ok()?;
    let Some((cursor_offset, last_size, last_modified_ms)) = row else {
        return Some(0);
    };
    if (current_size as f64) < last_size {
        return Some(0);
    }
    if (current_size as f64) == last_size && current_modified_ms == last_modified_ms {
        return None;
    }
    Some(cursor_offset.max(0) as usize)
}

fn update_session_cursor(
    conn: &Connection,
    session_path: &str,
    cursor: i64,
    size: i64,
    modified_ms: f64,
    decisions_found: i64,
) {
    let _ = conn.execute(
        "INSERT INTO mined_sessions (session_path, mined_at, decisions_found, \
         cursor_offset, last_size, last_modified_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(session_path) DO UPDATE SET \
           mined_at = excluded.mined_at, \
           decisions_found = mined_sessions.decisions_found + excluded.decisions_found, \
           cursor_offset = excluded.cursor_offset, \
           last_size = excluded.last_size, \
           last_modified_ms = excluded.last_modified_ms",
        params![
            session_path,
            now_iso(),
            decisions_found,
            cursor,
            size,
            modified_ms
        ],
    );
}

fn classify_confidence(confidence: f64) -> &'static str {
    if confidence >= 0.75 {
        "auto"
    } else if confidence >= 0.45 {
        "pending"
    } else {
        "drop"
    }
}

struct MinedSession {
    added: usize,
}

fn mine_one_session(
    db: &DecisionDb,
    session_path: &str,
    canonical: &str,
    start_offset: usize,
    branch_cache: &mut HashMap<String, Option<String>>,
) -> Result<Option<MinedSession>, String> {
    let (turns, end_offset, modified_ms) = parse_conversation_turns(session_path, start_offset)?;
    if turns.is_empty() {
        update_session_cursor(
            &db.conn,
            session_path,
            end_offset as i64,
            end_offset as i64,
            modified_ms,
            0,
        );
        return Ok(None);
    }
    let session_id = session_id_from_path(session_path);
    let tiered: Vec<(ExtractedDecision, &'static str)> = extract_decisions(&turns)
        .into_iter()
        .map(|decision| {
            let tier = classify_confidence(decision.confidence);
            (decision, tier)
        })
        .filter(|(_, tier)| *tier != "drop")
        .collect();
    let mut added = 0usize;
    if !tiered.is_empty() {
        let branch = branch_cache
            .entry(canonical.to_string())
            .or_insert_with(|| get_current_branch(Path::new(canonical)))
            .clone();
        // TS `addDecisions` wraps the whole batch in one sqlite transaction:
        // a mid-batch failure leaves no partial rows and no cursor advance.
        let tx = db
            .conn
            .unchecked_transaction()
            .map_err(|err| err.to_string())?;
        for (decision, tier) in &tiered {
            let input = DecisionInput {
                title: decision.title.clone(),
                content: decision.content.clone(),
                r#type: decision.r#type.to_string(),
                project_root: canonical.to_string(),
                service_name: None,
                symbol_id: decision.symbol_id.clone(),
                file_path: decision.file_path.clone(),
                tags: Some(decision.tags.clone()),
                valid_from: Some(decision.timestamp.clone()),
                session_id: Some(session_id.clone()),
                source: Some("mined".into()),
                confidence: Some(decision.confidence),
                git_branch: branch.clone(),
                review_status: if *tier == "pending" {
                    Some("pending".into())
                } else {
                    None
                },
            };
            db.add_decision(&input).map_err(|err| err.to_string())?;
            added += 1;
        }
        tx.commit().map_err(|err| err.to_string())?;
    }
    update_session_cursor(
        &db.conn,
        session_path,
        end_offset as i64,
        end_offset as i64,
        modified_ms,
        tiered.len() as i64,
    );
    Ok(Some(MinedSession { added }))
}

fn run_regex_mine(db: &DecisionDb, home: &Path, project_root: &str) -> Result<MineStats, String> {
    let sessions = discover_sessions(home, project_root);
    let filter_root = adopt_worktree_root(project_root);
    let mut scanned = 0i64;
    let mut mined = 0i64;
    let mut added = 0i64;
    let mut branch_cache: HashMap<String, Option<String>> = HashMap::new();
    for session in &sessions {
        scanned += 1;
        let canonical = adopt_worktree_root(&session.project_path);
        if canonical != filter_root {
            continue;
        }
        let Ok(meta) = fs::metadata(&session.path) else {
            continue;
        };
        let current_size = meta.len() as i64;
        let current_mtime = meta_mtime_ms(&meta);
        let Some(start_offset) =
            get_session_cursor(&db.conn, &session.path, current_size, current_mtime)
        else {
            continue;
        };
        match mine_one_session(
            db,
            &session.path,
            &canonical,
            start_offset,
            &mut branch_cache,
        ) {
            Ok(Some(outcome)) => {
                mined += 1;
                added += outcome.added as i64;
            }
            Ok(None) => {}
            Err(_) => {
                // TS catches per-session mining errors and continues.
            }
        }
    }
    Ok(MineStats {
        scanned,
        mined,
        added,
    })
}

// ── Tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> trace_testkit::TempDir {
        trace_testkit::TempDir::new(tag)
    }

    #[test]
    fn decision_paths_match_numeric_ids_and_verbs() {
        assert_eq!(decision_id("/api/projects/decisions/42"), Some(42));
        assert_eq!(decision_id("/api/projects/decisions/abc"), None);
        assert_eq!(decision_id("/api/projects/decisions/"), None);
        assert_eq!(
            decision_verb_id("/api/projects/decisions/7/invalidate", "/invalidate"),
            Some(7)
        );
        assert_eq!(
            decision_verb_id("/api/projects/decisions/7/review", "/review"),
            Some(7)
        );
        assert_eq!(
            decision_verb_id("/api/projects/decisions/7/review", "/invalidate"),
            None
        );
        assert_eq!(
            corpus_query_name("/api/projects/corpora/my-corpus_1/query"),
            Some("my-corpus_1".into())
        );
        assert_eq!(corpus_query_name("/api/projects/corpora/a/b/query"), None);
        assert_eq!(
            corpus_name("/api/projects/corpora/demo"),
            Some("demo".into())
        );
        assert_eq!(corpus_name("/api/projects/corpora/"), None);
    }

    #[test]
    fn encode_dir_name_collapses_separator_runs() {
        assert_eq!(encode_dir_name("/Users/me/repo"), "-Users-me-repo");
        assert_eq!(encode_dir_name("/a-b"), "-a-b");
        assert_eq!(encode_dir_name("/a/b"), "-a-b");
        assert_eq!(encode_dir_name("/a//b"), "-a-b");
        assert_eq!(encode_dir_name("C:\\work\\app"), "C-work-app");
    }

    #[test]
    fn parses_tags_from_string_or_array() {
        assert_eq!(
            parse_tags_body(&json!({"tags": "a, b ,, c"})),
            Some(vec!["a".to_string(), "b".to_string(), "c".to_string()])
        );
        assert_eq!(
            parse_tags_body(&json!({"tags": ["a", "b"]})),
            Some(vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(parse_tags_body(&json!({"tags": 5})), None);
        assert_eq!(parse_tags_body(&json!({})), None);
    }

    #[test]
    fn js_parse_int_matches_prefix_parsing() {
        assert_eq!(js_parse_int("50", 50), 50);
        assert_eq!(js_parse_int(" 12abc", 0), 12);
        assert_eq!(js_parse_int("abc", 7), 7);
        assert_eq!(js_parse_int("-5", 0), -5);
        assert_eq!(js_parse_int("+9", 0), 9);
    }

    #[test]
    fn utf16_slicing_matches_js_length() {
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("a😀b"), 4);
        assert_eq!(js_slice_utf16("abcde", 3), "abc");
        assert_eq!(js_slice_utf16("a😀b", 2), "a");
    }

    #[test]
    fn strips_json_comments_and_trailing_commas_like_ts() {
        let raw = r#"{
            // a line comment
            "memory": {"background": {"enabled": true,},},
            "url": "http://x", "note": "keep // inside strings",
        }"#;
        let cleaned = strip_json_comments(raw);
        let parsed: Value = serde_json::from_str(&cleaned).unwrap();
        assert_eq!(parsed["memory"]["background"]["enabled"], true);
        assert_eq!(parsed["url"], "http://x");
        assert_eq!(parsed["note"], "keep // inside strings");
        // Block comments are NOT stripped by the TS implementation; JSON
        // parsing then fails, which `memory/status` reads as disabled.
        assert!(serde_json::from_str::<Value>(&strip_json_comments("/* x */ {}")).is_err());
    }

    #[test]
    fn privacy_tags_are_stripped_for_protocol_detection() {
        assert!(is_internal_protocol_payload(
            "<system-reminder>todo</system-reminder>"
        ));
        assert!(!is_internal_protocol_payload("real user text"));
        assert_eq!(strip_privacy_tags("a<private>secret</private>b"), "ab");
    }

    #[test]
    fn classifies_confidence_tiers() {
        assert_eq!(classify_confidence(0.9), "auto");
        assert_eq!(classify_confidence(0.75), "auto");
        assert_eq!(classify_confidence(0.6), "pending");
        assert_eq!(classify_confidence(0.45), "pending");
        assert_eq!(classify_confidence(0.4), "drop");
    }

    #[test]
    fn complete_statement_gate_matches_ts_rules() {
        assert!(is_complete_statement("Use SQLite instead of Postgres"));
        assert!(is_complete_statement(
            "to adopt SQLite for the local cache because it avoids running a server"
        ));
        assert!(!is_complete_statement("so let's monitor it over the rest"));
        assert!(!is_complete_statement("and then we"));
        assert!(!is_complete_statement("Migrate the store to"));
        assert!(!is_complete_statement("Use `atomicWriteJson(path"));
        assert!(!is_complete_statement("investigation"));
        assert!(!is_complete_statement("Let me verify the tests"));
        assert!(!is_complete_statement("my changes"));
        assert!(!is_complete_statement("Make it"));
        assert!(!is_complete_statement("The PostgreSQL database"));
        assert!(is_complete_statement(
            "We are using PostgreSQL instead of MySQL"
        ));
    }

    #[test]
    fn ends_mid_clause_detects_dangling_tokens() {
        assert!(ends_mid_clause("The store writes to"));
        assert!(ends_mid_clause("Wrap all writes with"));
        assert!(!ends_mid_clause("The store writes to disk."));
        assert!(!ends_mid_clause("Use SQLite rather than Postgres"));
    }

    #[test]
    fn memory_status_reads_global_config_and_local_override() {
        let temp = temp_dir("memory-status");
        let base = temp.path();
        let data_dir = base.join("data");
        let home = base.join("home");
        let project = base.join("repo");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();

        let project_str = project.to_string_lossy().into_owned();
        assert!(!memory_background_enabled(&data_dir, &home, &project_str));

        fs::write(
            data_dir.join(".config.json"),
            format!(
                r#"{{"memory":{{"background":{{"enabled":true}}}},"projects":{{"{project_str}":{{"memory":{{"background":{{"enabled":false}}}}}}}}}}"#
            ),
        )
        .unwrap();
        assert!(!memory_background_enabled(&data_dir, &home, &project_str));

        fs::write(
            project.join(".trace-mcp.json"),
            r#"{"memory":{"background":{"enabled":true}}}"#,
        )
        .unwrap();
        assert!(memory_background_enabled(&data_dir, &home, &project_str));
    }

    #[test]
    fn adopts_linked_git_worktree_root() {
        let temp = temp_dir("worktree-adopt");
        let base = temp.path();
        let main = base.join("main");
        let worktree = base.join("worktree");
        fs::create_dir_all(main.join(".git").join("worktrees").join("wt")).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", main.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        fs::write(main.join(".git/worktrees/wt/commondir"), "../..\n").unwrap();

        let raw = worktree.to_string_lossy().into_owned();
        assert_eq!(
            adopt_worktree_root(&raw),
            main.to_string_lossy().into_owned()
        );
        let plain = base.join("plain");
        fs::create_dir_all(&plain).unwrap();
        let plain_str = plain.to_string_lossy().into_owned();
        assert_eq!(adopt_worktree_root(&plain_str), plain_str);
    }

    #[test]
    fn extracts_regex_decision_from_turns() {
        let turns = vec![
            ConversationTurn {
                role: "user".to_string(),
                text: "Which local database should the cache use?".to_string(),
                timestamp: "2026-08-01T12:00:00.000Z".to_string(),
                referenced_files: Vec::new(),
                referenced_symbols: Vec::new(),
            },
            ConversationTurn {
                role: "assistant".to_string(),
                text: "We decided to adopt SQLite for the local cache because it avoids running a separate database server.".to_string(),
                timestamp: "2026-08-01T12:00:05.000Z".to_string(),
                referenced_files: vec!["src/cache.rs".to_string()],
                referenced_symbols: vec!["CacheStore".to_string()],
            },
        ];
        let decisions = extract_decisions(&turns);
        assert!(!decisions.is_empty(), "expected at least one decision");
        let first = &decisions[0];
        assert!(first.title.to_lowercase().contains("sqlite"));
        assert_eq!(first.file_path.as_deref(), Some("src/cache.rs"));
        assert_eq!(first.symbol_id.as_deref(), Some("CacheStore"));
        assert_eq!(first.timestamp, "2026-08-01T12:00:05.000Z");
        assert!(first.tags.iter().any(|t| t == "database"));
        assert!(first.confidence >= 0.75);
    }

    fn open_test_decision_db(base: &Path) -> DecisionDb {
        DecisionDb::open_at(&base.join("decisions.db")).expect("open decisions db")
    }

    fn mined_session_row_count(db: &DecisionDb) -> i64 {
        db.conn
            .query_row("SELECT COUNT(*) FROM mined_sessions", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn parse_conversation_turns_propagates_io_errors_without_advancing_cursor() {
        let temp = temp_dir("mine-io-error");
        let base = temp.path();
        let db = open_test_decision_db(base);

        let missing = base.join("missing.jsonl");
        let missing_str = missing.to_string_lossy().into_owned();
        assert!(
            parse_conversation_turns(&missing_str, 0).is_err(),
            "missing session file must be an error"
        );

        // Metadata succeeds for a directory, but opening/reading it fails.
        let directory = base.join("session-dir");
        fs::create_dir_all(&directory).unwrap();
        let directory_str = directory.to_string_lossy().into_owned();
        assert!(
            parse_conversation_turns(&directory_str, 0).is_err(),
            "IO failure after metadata must be an error, not an empty turn list"
        );

        let mut cache = HashMap::new();
        let result = mine_one_session(&db, &missing_str, &base.to_string_lossy(), 0, &mut cache);
        assert!(result.is_err(), "mining must surface the parse error");
        assert_eq!(mined_session_row_count(&db), 0);
    }

    #[test]
    fn read_session_chunk_reads_exactly_the_metadata_slice() {
        let temp = temp_dir("bounded-chunk");
        let path = temp.path().join("session.jsonl");
        let first = "{\"type\":\"user\"}\n";
        let second = "{\"type\":\"assistant\"}\n";
        fs::write(&path, format!("{first}{second}")).unwrap();

        // Simulate a stale metadata size: the read must stop at `size` and
        // leave bytes appended afterwards for the next pass.
        let stale_size = first.len();
        let mut file = fs::File::open(&path).unwrap();
        let bytes = read_session_chunk(&mut file, 0, stale_size).unwrap();
        assert_eq!(bytes, first.as_bytes());

        let mut file = fs::File::open(&path).unwrap();
        assert!(read_session_chunk(&mut file, stale_size, stale_size)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn mine_one_session_rolls_back_batch_when_an_insert_fails() {
        let temp = temp_dir("mine-tx-rollback");
        let base = temp.path();
        let db = open_test_decision_db(base);
        let canonical = base.to_string_lossy().into_owned();
        let session = base.join("session.jsonl");
        let lines = [
            json!({
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "content": [
                        {
                            "type": "text",
                            "text": "We decided to use SQLite for the local cache because it runs in-process."
                        },
                        {
                            "type": "tool_use",
                            "name": "get_symbol",
                            "input": {"file_path": "src/cache.rs", "symbol_id": "CacheStore"}
                        }
                    ]
                },
                "timestamp": "2026-08-01T12:00:05.000Z"
            }),
            json!({
                "type": "assistant",
                "message": {
                    "role": "assistant",
                    "content": "We decided to enable a write-ahead log for the local database because it improves concurrency."
                },
                "timestamp": "2026-08-01T12:01:00.000Z"
            }),
        ];
        let body = lines
            .iter()
            .map(|line| format!("{}\n", serde_json::to_string(line).unwrap()))
            .collect::<String>();
        fs::write(&session, body).unwrap();

        db.conn
            .execute_batch(
                "CREATE TRIGGER fail_second_mined_insert \
                 BEFORE INSERT ON decisions \
                 WHEN NEW.content LIKE '%write-ahead%' \
                 BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
            )
            .unwrap();

        let session_str = session.to_string_lossy().into_owned();
        let mut cache = HashMap::new();
        let result = mine_one_session(&db, &session_str, &canonical, 0, &mut cache);
        assert!(result.is_err(), "second insert must fail the batch");

        // The first decision must roll back and the cursor must not move.
        let decisions: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM decisions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(decisions, 0);
        assert_eq!(mined_session_row_count(&db), 0);

        // Dropping the failing trigger lets a retry mine and advance.
        db.conn
            .execute_batch("DROP TRIGGER fail_second_mined_insert;")
            .unwrap();
        let retry = mine_one_session(&db, &session_str, &canonical, 0, &mut cache)
            .expect("retry succeeds")
            .expect("mined session");
        assert!(
            retry.added >= 2,
            "expected both decisions after retry, got {}",
            retry.added
        );
        assert_eq!(mined_session_row_count(&db), 1);
    }
}
