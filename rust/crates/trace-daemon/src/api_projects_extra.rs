// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Projects extras REST routes: journal, journal stats, subprojects and
//! service project groups.
//!
//! Ports the TS daemon handlers in `src/cli.ts` (along with the
//! `journal-stats-routes.ts` aggregation, the `activity.db` read path from
//! `src/session/activity-store.ts`, and the `topology.db` subproject/service
//! operations) with the same wire shapes:
//!
//! - `GET /api/projects/journal?project=&limit=`
//! - `GET /api/projects/journal/stats?project=&window=&before=`
//! - `GET /api/projects/subprojects?project=`
//! - `PATCH /api/projects/services`
//! - `POST /api/projects/subprojects`
//! - `DELETE /api/projects/subprojects?name=`
//!
//! `activity.db` is opened lazily on the first journal/stats request (the TS
//! daemon constructs `ActivityStore` at startup); the constructor's schema
//! creation and `recording_since` initialization are reproduced on open. A
//! failed open behaves like TS's missing store: the journal falls back to the
//! live journals (empty in Rust) and stats omits `recording_since`.
//!
//! Not ported from `SubprojectManager.add`: filesystem service detection,
//! contract parsing and client-call scanning. `POST /api/projects/subprojects`
//! persists the subproject row and returns the same result shape with
//! `services: 0, clientCalls: 0, linkedCalls: 0` and the real topology
//! `contracts`/`endpoints` counts.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use trace_core::normalize_abs;

use crate::daemon::State;
use crate::http::{HttpRequest, HttpResponse};
use crate::registry::{db_path_for, is_dangerous_root};
use crate::time::now_ms;

// ── Constants ────────────────────────────────────────────────────────────

/// `RETENTION_MS` in `src/session/activity-store.ts`: how far back the store
/// keeps entries.
const RETENTION_MS: f64 = 7.0 * 24.0 * 60.0 * 60.0 * 1000.0;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const DEFAULT_WINDOW_MS: i64 = 3_600_000;
const MAX_WINDOW_MS: i64 = 86_400_000;
const MINUTE_MS: i64 = 60_000;
const BUCKET_EDGES: [i64; 7] = [0, 10, 50, 100, 500, 1000, 5000];

const ACTIVITY_DDL: &str = "
CREATE TABLE IF NOT EXISTS journal_entries (
  ts INTEGER NOT NULL,
  project TEXT NOT NULL,
  session_id TEXT NOT NULL,
  tool TEXT NOT NULL,
  params_summary TEXT NOT NULL DEFAULT '',
  result_count INTEGER NOT NULL DEFAULT 0,
  result_tokens INTEGER,
  latency_ms INTEGER,
  is_error INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_je_project_ts ON journal_entries(project, ts);

CREATE TABLE IF NOT EXISTS meta (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
";

/// Mirrors `TOPOLOGY_DDL` in `src/topology/topology-db.ts`.
const TOPOLOGY_DDL: &str = "
CREATE TABLE IF NOT EXISTS services (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL UNIQUE,
    repo_root       TEXT NOT NULL,
    db_path         TEXT NOT NULL,
    service_type    TEXT,
    detection_source TEXT,
    project_group   TEXT,
    metadata        TEXT,
    indexed_at      TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS api_contracts (
    id              INTEGER PRIMARY KEY,
    service_id      INTEGER NOT NULL REFERENCES services(id) ON DELETE CASCADE,
    contract_type   TEXT NOT NULL,
    spec_path       TEXT NOT NULL,
    version         TEXT,
    content_hash    TEXT,
    parsed_spec     TEXT NOT NULL,
    indexed_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_contracts_service ON api_contracts(service_id);

CREATE TABLE IF NOT EXISTS api_endpoints (
    id              INTEGER PRIMARY KEY,
    contract_id     INTEGER NOT NULL REFERENCES api_contracts(id) ON DELETE CASCADE,
    service_id      INTEGER NOT NULL REFERENCES services(id) ON DELETE CASCADE,
    method          TEXT,
    path            TEXT NOT NULL,
    operation_id    TEXT,
    request_schema  TEXT,
    response_schema TEXT,
    metadata        TEXT
);
CREATE INDEX IF NOT EXISTS idx_endpoints_service ON api_endpoints(service_id);
CREATE INDEX IF NOT EXISTS idx_endpoints_path ON api_endpoints(path);

CREATE TABLE IF NOT EXISTS event_channels (
    id              INTEGER PRIMARY KEY,
    contract_id     INTEGER REFERENCES api_contracts(id) ON DELETE CASCADE,
    service_id      INTEGER NOT NULL REFERENCES services(id) ON DELETE CASCADE,
    channel_name    TEXT NOT NULL,
    direction       TEXT NOT NULL,
    payload_schema  TEXT,
    metadata        TEXT
);
CREATE INDEX IF NOT EXISTS idx_events_service ON event_channels(service_id);
CREATE INDEX IF NOT EXISTS idx_events_channel ON event_channels(channel_name);

CREATE TABLE IF NOT EXISTS cross_service_edges (
    id              INTEGER PRIMARY KEY,
    source_service_id   INTEGER NOT NULL REFERENCES services(id) ON DELETE CASCADE,
    target_service_id   INTEGER NOT NULL REFERENCES services(id) ON DELETE CASCADE,
    edge_type       TEXT NOT NULL,
    source_ref      TEXT,
    target_ref      TEXT,
    confidence      REAL NOT NULL DEFAULT 1.0,
    metadata        TEXT,
    UNIQUE(source_service_id, target_service_id, edge_type, source_ref, target_ref)
);
CREATE INDEX IF NOT EXISTS idx_xedges_source ON cross_service_edges(source_service_id);
CREATE INDEX IF NOT EXISTS idx_xedges_target ON cross_service_edges(target_service_id);

CREATE TABLE IF NOT EXISTS topology_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS subprojects (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    repo_root       TEXT NOT NULL,
    project_root    TEXT NOT NULL,
    db_path         TEXT,
    contract_paths  TEXT,
    added_at        TEXT NOT NULL,
    last_synced     TEXT,
    metadata        TEXT,
    UNIQUE(repo_root, project_root)
);
CREATE INDEX IF NOT EXISTS idx_subprojects_project ON subprojects(project_root);

CREATE TABLE IF NOT EXISTS client_calls (
    id              INTEGER PRIMARY KEY,
    source_repo_id  INTEGER NOT NULL REFERENCES subprojects(id) ON DELETE CASCADE,
    target_repo_id  INTEGER REFERENCES subprojects(id),
    file_path       TEXT NOT NULL,
    line            INTEGER,
    call_type       TEXT NOT NULL,
    method          TEXT,
    url_pattern     TEXT NOT NULL,
    matched_endpoint_id INTEGER REFERENCES api_endpoints(id),
    confidence      REAL NOT NULL DEFAULT 0.5,
    metadata        TEXT
);
CREATE INDEX IF NOT EXISTS idx_client_calls_source ON client_calls(source_repo_id);
CREATE INDEX IF NOT EXISTS idx_client_calls_target ON client_calls(target_repo_id);
CREATE INDEX IF NOT EXISTS idx_client_calls_endpoint ON client_calls(matched_endpoint_id);

CREATE TABLE IF NOT EXISTS contract_snapshots (
    id              INTEGER PRIMARY KEY,
    contract_id     INTEGER NOT NULL REFERENCES api_contracts(id) ON DELETE CASCADE,
    service_id      INTEGER NOT NULL REFERENCES services(id) ON DELETE CASCADE,
    version         TEXT,
    spec_path       TEXT NOT NULL,
    content_hash    TEXT NOT NULL,
    endpoints_json  TEXT NOT NULL,
    events_json     TEXT NOT NULL,
    snapshot_at     TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_snapshots_contract ON contract_snapshots(contract_id);
CREATE INDEX IF NOT EXISTS idx_snapshots_service ON contract_snapshots(service_id);
";

// ── Dispatch ─────────────────────────────────────────────────────────────

/// Dispatch the projects-extras routes. Returns `None` for anything else so
/// `api::route` falls through to its own match / 404.
pub(crate) fn route(state: &State, request: &HttpRequest) -> Option<HttpResponse> {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/projects/journal") => Some(handle_journal(state, request)),
        ("GET", "/api/projects/journal/stats") => Some(handle_journal_stats(state, request)),
        ("GET", "/api/projects/subprojects") => Some(handle_list_subprojects(state, request)),
        ("PATCH", "/api/projects/services") => Some(handle_update_service(state, request)),
        ("POST", "/api/projects/subprojects") => Some(handle_add_subproject(state, request)),
        ("DELETE", "/api/projects/subprojects") => Some(handle_delete_subproject(state, request)),
        _ => None,
    }
}

// ── JS-compatible primitive helpers ──────────────────────────────────────

/// JSON number matching JavaScript `JSON.stringify`: integral finite values
/// serialize without a decimal point; non-finite values become `null`.
fn js_number_json(value: f64) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// Approximates JavaScript `Number(raw)` for query parameters.
fn js_number_from_str(raw: &str) -> f64 {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return 0.0;
    }
    if trimmed == "Infinity" || trimmed == "+Infinity" {
        return f64::INFINITY;
    }
    if trimmed == "-Infinity" {
        return f64::NEG_INFINITY;
    }
    let lower = trimmed.to_ascii_lowercase();
    for (prefix, radix) in [("0x", 16u32), ("0b", 2), ("0o", 8)] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            return u128::from_str_radix(rest, radix)
                .map(|v| v as f64)
                .unwrap_or(f64::NAN);
        }
    }
    if trimmed
        .chars()
        .any(|c| c.is_ascii_alphabetic() && c != 'e' && c != 'E')
    {
        return f64::NAN;
    }
    trimmed.parse::<f64>().unwrap_or(f64::NAN)
}

/// Approximates JavaScript `parseInt(raw, 10)` (returns `None` for `NaN`).
fn parse_js_int(raw: &str) -> Option<i64> {
    let trimmed = raw.trim_start();
    let bytes = trimmed.as_bytes();
    let mut idx = 0usize;
    let mut negative = false;
    if idx < bytes.len() && (bytes[idx] == b'+' || bytes[idx] == b'-') {
        negative = bytes[idx] == b'-';
        idx += 1;
    }
    let start = idx;
    while idx < bytes.len() && bytes[idx].is_ascii_digit() {
        idx += 1;
    }
    if idx == start {
        return None;
    }
    let magnitude = trimmed[start..idx].parse::<i64>().unwrap_or(i64::MAX);
    Some(if negative { -magnitude } else { magnitude })
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// Bind a JSON value the way `better-sqlite3` does for the service-group
/// update: only numbers, strings and null are bindable.
fn json_to_sql(value: Option<&Value>) -> Result<SqlValue, ()> {
    match value {
        None | Some(Value::Null) => Ok(SqlValue::Null),
        Some(Value::Bool(_)) => Err(()),
        Some(Value::Number(number)) => {
            if let Some(int) = number.as_i64() {
                Ok(SqlValue::Integer(int))
            } else if let Some(real) = number.as_f64() {
                Ok(SqlValue::Real(real))
            } else {
                Err(())
            }
        }
        Some(Value::String(text)) => Ok(SqlValue::Text(text.clone())),
        Some(Value::Array(_)) | Some(Value::Object(_)) => Err(()),
    }
}

fn error_response(status: u16, message: impl Into<String>) -> HttpResponse {
    HttpResponse::json(status, &json!({"error": message.into()}))
}

// ── Activity DB ──────────────────────────────────────────────────────────

struct ActivityDb {
    conn: Connection,
    recording_since: f64,
}

fn open_activity(state: &State) -> Option<ActivityDb> {
    let data_dir = &state.config.data_dir;
    fs::create_dir_all(data_dir).ok()?;
    let path = data_dir.join("activity.db");
    let conn = Connection::open(&path).ok()?;
    conn.busy_timeout(Duration::from_millis(5000)).ok()?;
    let _: String = conn
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .ok()?;
    conn.execute_batch("PRAGMA synchronous=NORMAL;").ok()?;
    conn.execute_batch(ACTIVITY_DDL).ok()?;

    let now = now_ms();
    let existing: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'recording_since'",
            [],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    let recording_since = match existing {
        Some(value) => {
            let parsed = js_number_from_str(&value);
            if parsed.is_nan() || parsed == 0.0 {
                now as f64
            } else {
                parsed
            }
        }
        None => {
            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('recording_since', ?1)",
                params![now.to_string()],
            )
            .ok()?;
            now as f64
        }
    };
    Some(ActivityDb {
        conn,
        recording_since,
    })
}

struct JournalRow {
    ts: i64,
    session_id: String,
    tool: String,
    params_summary: Option<String>,
    result_count: i64,
    result_tokens: Option<i64>,
    latency_ms: Option<i64>,
    is_error: i64,
}

fn query_journal_rows(
    conn: &Connection,
    project: &str,
    since: i64,
    until: i64,
) -> rusqlite::Result<Vec<JournalRow>> {
    let mut stmt = conn.prepare(
        "SELECT ts, session_id, tool, params_summary, result_count, result_tokens, latency_ms, is_error
           FROM journal_entries
          WHERE project = ?1 AND ts >= ?2 AND ts <= ?3
          ORDER BY ts ASC",
    )?;
    let rows = stmt.query_map(params![project, since, until], |row| {
        Ok(JournalRow {
            ts: row.get(0)?,
            session_id: row.get(1)?,
            tool: row.get(2)?,
            params_summary: row.get(3)?,
            result_count: row.get(4)?,
            result_tokens: row.get(5)?,
            latency_ms: row.get(6)?,
            is_error: row.get(7)?,
        })
    })?;
    rows.collect()
}

#[derive(Serialize)]
struct JournalEntryJson<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    project: &'a str,
    ts: i64,
    tool: &'a str,
    params_summary: Option<&'a str>,
    result_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    result_tokens: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency_ms: Option<i64>,
    is_error: bool,
    session_id: &'a str,
}

fn handle_journal(state: &State, request: &HttpRequest) -> HttpResponse {
    let Some(project) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "project query param is required");
    };
    let parsed_limit = match request.query_param("limit") {
        Some(raw) => parse_js_int(raw).unwrap_or(0),
        None => 200,
    };
    let limit = if parsed_limit == 0 { 200 } else { parsed_limit };
    let limit = limit.clamp(1, 1000) as usize;

    let Some(activity) = open_activity(state) else {
        return HttpResponse::json(200, &json!([]));
    };
    let now = now_ms() as i64;
    let mut rows = match query_journal_rows(&activity.conn, project, now - DAY_MS, now) {
        Ok(rows) => rows,
        Err(err) => return error_response(500, err.to_string()),
    };
    if rows.len() > limit {
        let keep_from = rows.len() - limit;
        rows = rows.split_off(keep_from);
    }
    rows.reverse();
    let entries: Vec<JournalEntryJson<'_>> = rows
        .iter()
        .map(|row| JournalEntryJson {
            kind: "journal_entry",
            project,
            ts: row.ts,
            tool: &row.tool,
            params_summary: row.params_summary.as_deref(),
            result_count: row.result_count,
            result_tokens: row.result_tokens,
            latency_ms: row.latency_ms,
            is_error: row.is_error == 1,
            session_id: &row.session_id,
        })
        .collect();
    HttpResponse::json_serialize(200, &entries)
}

// ── Journal stats ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct StatsEntry {
    ts: i64,
    tool: String,
    params_summary: Option<String>,
    latency_ms: Option<i64>,
    is_error: bool,
}

#[derive(Debug, Serialize, PartialEq)]
struct HotToolJson {
    tool: String,
    count: u64,
    avg_latency_ms: i64,
    error_count: u64,
}

#[derive(Debug, Serialize, PartialEq)]
struct HotFileJson {
    file: String,
    count: u64,
}

#[derive(Debug, Serialize, PartialEq)]
struct LatencyBucketJson {
    bucket_ms: i64,
    count: u64,
}

#[derive(Debug, Serialize, PartialEq)]
struct ErrorGroupJson {
    tool: String,
    sample_summary: Option<String>,
    count: u64,
}

#[derive(Debug, Serialize, PartialEq)]
struct ByMinuteJson {
    ts: i64,
    count: u64,
    error_count: u64,
}

#[derive(Debug, Serialize)]
struct JournalStatsResponse {
    window_ms: i64,
    window_end: Value,
    total_calls: usize,
    error_rate: Value,
    hot_tools: Vec<HotToolJson>,
    hot_files: Vec<HotFileJson>,
    latency_buckets: Vec<LatencyBucketJson>,
    error_groups: Vec<ErrorGroupJson>,
    by_minute: Vec<ByMinuteJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording_since: Option<Value>,
}

fn extract_files_from_summary(summary: &str) -> Vec<String> {
    static FILE_EXTS_RE: OnceLock<Regex> = OnceLock::new();
    let re = FILE_EXTS_RE.get_or_init(|| {
        Regex::new(
            r"(?-u)\b([A-Za-z0-9_.\-/@]+\.(ts|tsx|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|rb|php|cs|cpp|c|h|hpp|swift|vue|svelte|astro))\b",
        )
        .expect("valid hot-file regex")
    });
    re.captures_iter(summary)
        .filter_map(|caps| caps.get(1).map(|m| m.as_str().to_string()))
        .collect()
}

fn minute_floor_int(ts: i64) -> i64 {
    ts.div_euclid(MINUTE_MS) * MINUTE_MS
}

fn minute_floor_f64(value: f64) -> i64 {
    let floored = (value / MINUTE_MS as f64).floor() * MINUTE_MS as f64;
    if !floored.is_finite() {
        return if floored.is_sign_positive() {
            i64::MAX
        } else {
            i64::MIN
        };
    }
    floored as i64
}

fn round_half_up(value: f64) -> i64 {
    if !value.is_finite() {
        return 0;
    }
    (value + 0.5).floor() as i64
}

/// Pure aggregation mirroring `aggregate` in
/// `src/api/journal-stats-routes.ts`.
fn aggregate(entries: &[StatsEntry], window_ms: i64, before: f64) -> JournalStatsResponse {
    let end = before;
    let start = before - window_ms as f64;
    let windowed: Vec<&StatsEntry> = entries
        .iter()
        .filter(|entry| {
            let ts = entry.ts as f64;
            ts >= start && ts <= end
        })
        .collect();

    let total_calls = windowed.len();
    let error_count = windowed.iter().filter(|entry| entry.is_error).count();
    let error_rate = if total_calls > 0 {
        error_count as f64 / total_calls as f64
    } else {
        0.0
    };

    // Hot tools (stable count-desc sort keeps first-seen order on ties).
    struct ToolAcc {
        tool: String,
        count: u64,
        latency_sum: f64,
        latency_count: u64,
        errors: u64,
    }
    let mut tools: Vec<ToolAcc> = Vec::new();
    let mut tool_index: HashMap<String, usize> = HashMap::new();
    for entry in &windowed {
        let idx = match tool_index.get(&entry.tool) {
            Some(&idx) => idx,
            None => {
                let idx = tools.len();
                tool_index.insert(entry.tool.clone(), idx);
                tools.push(ToolAcc {
                    tool: entry.tool.clone(),
                    count: 0,
                    latency_sum: 0.0,
                    latency_count: 0,
                    errors: 0,
                });
                idx
            }
        };
        let stats = &mut tools[idx];
        stats.count += 1;
        if let Some(latency) = entry.latency_ms {
            if latency >= 0 {
                stats.latency_sum += latency as f64;
                stats.latency_count += 1;
            }
        }
        if entry.is_error {
            stats.errors += 1;
        }
    }
    tools.sort_by_key(|a| std::cmp::Reverse(a.count));
    let hot_tools: Vec<HotToolJson> = tools
        .into_iter()
        .take(10)
        .map(|stats| HotToolJson {
            tool: stats.tool,
            count: stats.count,
            avg_latency_ms: if stats.latency_count > 0 {
                round_half_up(stats.latency_sum / stats.latency_count as f64)
            } else {
                0
            },
            error_count: stats.errors,
        })
        .collect();

    // Hot files.
    let mut files: Vec<(String, u64)> = Vec::new();
    let mut file_index: HashMap<String, usize> = HashMap::new();
    for entry in &windowed {
        let summary = entry.params_summary.as_deref().unwrap_or("");
        for file in extract_files_from_summary(summary) {
            match file_index.get(&file) {
                Some(&idx) => files[idx].1 += 1,
                None => {
                    let idx = files.len();
                    file_index.insert(file.clone(), idx);
                    files.push((file, 1));
                }
            }
        }
    }
    files.sort_by_key(|a| std::cmp::Reverse(a.1));
    let hot_files: Vec<HotFileJson> = files
        .into_iter()
        .take(10)
        .map(|(file, count)| HotFileJson { file, count })
        .collect();

    // Latency histogram (last bucket is open-ended, reported as -1).
    let mut bucket_counts = [0u64; 8];
    for entry in &windowed {
        let Some(latency) = entry.latency_ms else {
            continue;
        };
        if latency < 0 {
            continue;
        }
        if latency >= 5000 {
            bucket_counts[7] += 1;
            continue;
        }
        let mut bucket = 0usize;
        for idx in (0..BUCKET_EDGES.len()).rev() {
            if latency >= BUCKET_EDGES[idx] {
                bucket = idx;
                break;
            }
        }
        bucket_counts[bucket] += 1;
    }
    let mut latency_buckets: Vec<LatencyBucketJson> = BUCKET_EDGES
        .iter()
        .enumerate()
        .map(|(idx, edge)| LatencyBucketJson {
            bucket_ms: *edge,
            count: bucket_counts[idx],
        })
        .collect();
    latency_buckets.push(LatencyBucketJson {
        bucket_ms: -1,
        count: bucket_counts[7],
    });

    // Error groups by tool (first error summary is the sample).
    struct GroupAcc {
        tool: String,
        sample: Option<String>,
        count: u64,
    }
    let mut groups: Vec<GroupAcc> = Vec::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    for entry in &windowed {
        if !entry.is_error {
            continue;
        }
        match group_index.get(&entry.tool) {
            Some(&idx) => groups[idx].count += 1,
            None => {
                let idx = groups.len();
                group_index.insert(entry.tool.clone(), idx);
                groups.push(GroupAcc {
                    tool: entry.tool.clone(),
                    sample: entry.params_summary.clone(),
                    count: 1,
                });
            }
        }
    }
    groups.sort_by_key(|a| std::cmp::Reverse(a.count));
    let error_groups: Vec<ErrorGroupJson> = groups
        .into_iter()
        .map(|group| ErrorGroupJson {
            tool: group.tool,
            sample_summary: group.sample,
            count: group.count,
        })
        .collect();

    // By-minute sparkline across [start, end].
    let end_floor = minute_floor_f64(end);
    let start_floor = minute_floor_f64(start);
    let mut minutes: Vec<ByMinuteJson> = Vec::new();
    let mut minute_index: HashMap<i64, usize> = HashMap::new();
    let mut t = start_floor;
    loop {
        if t > end_floor {
            break;
        }
        let idx = minutes.len();
        minutes.push(ByMinuteJson {
            ts: t,
            count: 0,
            error_count: 0,
        });
        minute_index.insert(t, idx);
        match t.checked_add(MINUTE_MS) {
            Some(next) => t = next,
            None => break,
        }
    }
    for entry in &windowed {
        let minute_ts = minute_floor_int(entry.ts);
        if let Some(&idx) = minute_index.get(&minute_ts) {
            minutes[idx].count += 1;
            if entry.is_error {
                minutes[idx].error_count += 1;
            }
        }
    }

    JournalStatsResponse {
        window_ms,
        window_end: js_number_json(end),
        total_calls,
        error_rate: js_number_json(error_rate),
        hot_tools,
        hot_files,
        latency_buckets,
        error_groups,
        by_minute: minutes,
        recording_since: None,
    }
}

fn query_stats_entries(
    conn: &Connection,
    project: &str,
    start: f64,
    end: f64,
) -> rusqlite::Result<Vec<StatsEntry>> {
    let mut stmt = conn.prepare(
        "SELECT ts, tool, params_summary, latency_ms, is_error
           FROM journal_entries
          WHERE project = ?1 AND ts >= ?2 AND ts <= ?3
          ORDER BY ts ASC",
    )?;
    let rows = stmt.query_map(params![project, start, end], |row| {
        let is_error: i64 = row.get(4)?;
        Ok(StatsEntry {
            ts: row.get(0)?,
            tool: row.get(1)?,
            params_summary: row.get(2)?,
            latency_ms: row.get(3)?,
            is_error: is_error == 1,
        })
    })?;
    rows.collect()
}

fn handle_journal_stats(state: &State, request: &HttpRequest) -> HttpResponse {
    let Some(project) = request.query_param("project").filter(|p| !p.is_empty()) else {
        return error_response(400, "project query param is required");
    };

    let raw_window = request.query_param("window");
    if let Some(raw) = raw_window {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
            return HttpResponse::json(
                400,
                &json!({
                    "error": "window must be a positive integer number of milliseconds",
                    "got": raw,
                }),
            );
        }
    }
    let window_ms = match raw_window {
        Some(raw) if !raw.is_empty() => {
            let parsed = parse_js_int(raw).unwrap_or(0);
            if parsed == 0 {
                DEFAULT_WINDOW_MS
            } else {
                parsed.clamp(1, MAX_WINDOW_MS)
            }
        }
        _ => DEFAULT_WINDOW_MS,
    };

    let before = match request.query_param("before") {
        Some(raw) if !raw.is_empty() => {
            let parsed = js_number_from_str(raw);
            if parsed.is_finite() && parsed > 0.0 {
                parsed
            } else {
                now_ms() as f64
            }
        }
        _ => now_ms() as f64,
    };

    let activity = open_activity(state);
    let (entries, recording_since) = match activity {
        Some(activity) => {
            let start = before - window_ms as f64;
            let entries = match query_stats_entries(&activity.conn, project, start, before) {
                Ok(entries) => entries,
                Err(err) => return error_response(500, err.to_string()),
            };
            let since = activity.recording_since.max(now_ms() as f64 - RETENTION_MS);
            (entries, Some(since))
        }
        None => (Vec::new(), None),
    };

    let mut stats = aggregate(&entries, window_ms, before);
    stats.recording_since = recording_since.map(js_number_json);
    let mut response = HttpResponse::json_serialize(200, &stats);
    response.set_header("Cache-Control", "no-store");
    response
}

// ── Topology DB ──────────────────────────────────────────────────────────

fn topology_db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("topology.db")
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn clear_client_calls_if_present(conn: &Connection) -> rusqlite::Result<()> {
    if table_exists(conn, "client_calls")? {
        conn.execute_batch("DELETE FROM client_calls;")?;
    }
    Ok(())
}

fn table_sql_contains(conn: &Connection, table: &str, needle: &str) -> rusqlite::Result<bool> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .optional()?;
    Ok(sql.is_some_and(|s| s.contains(needle)))
}

/// Mirrors `preMigrate()` in `src/topology/topology-db.ts`: fix legacy schemas
/// BEFORE `TOPOLOGY_DDL` runs so `CREATE INDEX` never references a column an
/// old table lacks (notably `idx_subprojects_project` on a `subprojects` table
/// without `project_root`).
fn pre_migrate_topology(conn: &Connection) -> rusqlite::Result<()> {
    // Migrate legacy federated_repos → subprojects.
    if table_exists(conn, "federated_repos")? {
        clear_client_calls_if_present(conn)?;
        // Legacy `client_calls` carries an FK to `federated_repos`; dropping
        // the parent would leave that FK dangling. Drop the child too so
        // `TOPOLOGY_DDL` recreates it with the `subprojects` FK (TS does the
        // same rebuild in `migrate()` → `fix_client_calls_fk_v1`).
        if table_sql_contains(conn, "client_calls", "federated_repos")? {
            conn.execute_batch("DROP TABLE IF EXISTS client_calls;")?;
        }
        conn.execute_batch("DROP TABLE IF EXISTS federated_repos;")?;
    }
    // Legacy subprojects predate `project_root`; clear client calls and drop
    // the table so the DDL recreates the current shape.
    if table_exists(conn, "subprojects")? && !table_has_column(conn, "subprojects", "project_root")?
    {
        clear_client_calls_if_present(conn)?;
        conn.execute_batch("DROP TABLE IF EXISTS subprojects;")?;
    }
    Ok(())
}

fn init_topology(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_millis(5000))?;
    let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    conn.execute_batch(
        "PRAGMA foreign_keys=ON;\
         PRAGMA journal_size_limit=104857600;",
    )?;
    pre_migrate_topology(conn)?;
    conn.execute_batch(TOPOLOGY_DDL)?;
    // Mirrors `migrate()` in `topology-db.ts` for legacy services tables.
    if !table_has_column(conn, "services", "project_group")? {
        conn.execute_batch("ALTER TABLE services ADD COLUMN project_group TEXT;")?;
    }
    Ok(())
}

fn open_topology_existing(state: &State) -> Option<Connection> {
    let path = topology_db_path(&state.config.data_dir);
    if !path.exists() {
        return None;
    }
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).ok()?;
    init_topology(&conn).ok()?;
    Some(conn)
}

fn open_topology_create(state: &State) -> Result<Connection, String> {
    fs::create_dir_all(&state.config.data_dir).map_err(|err| err.to_string())?;
    let path = topology_db_path(&state.config.data_dir);
    let conn = Connection::open(&path).map_err(|err| err.to_string())?;
    init_topology(&conn).map_err(|err| err.to_string())?;
    Ok(conn)
}

// ── GET /api/projects/subprojects ────────────────────────────────────────

#[derive(Serialize)]
struct SubprojectRepoJson {
    name: String,
    #[serde(rename = "repoRoot")]
    repo_root: String,
    services: i64,
    endpoints: i64,
    #[serde(rename = "clientCalls")]
    client_calls: i64,
    #[serde(rename = "lastSynced")]
    last_synced: Option<String>,
}

#[derive(Serialize)]
struct SubprojectServiceJson {
    id: i64,
    name: String,
    #[serde(rename = "repoRoot")]
    repo_root: String,
    #[serde(rename = "serviceType")]
    service_type: Option<String>,
    #[serde(rename = "projectGroup")]
    project_group: Option<String>,
    #[serde(rename = "endpointCount")]
    endpoint_count: i64,
}

#[derive(Serialize)]
struct SubprojectsPayload {
    repos: Vec<SubprojectRepoJson>,
    services: Vec<SubprojectServiceJson>,
}

struct RepoRow {
    id: i64,
    name: String,
    repo_root: String,
    last_synced: Option<String>,
}

fn map_service_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SubprojectServiceJson> {
    Ok(SubprojectServiceJson {
        id: row.get(0)?,
        name: row.get(1)?,
        repo_root: row.get(2)?,
        service_type: row.get(3)?,
        project_group: row.get(4)?,
        endpoint_count: row.get(5)?,
    })
}

fn list_subprojects(
    conn: &Connection,
    project_filter: Option<&str>,
) -> rusqlite::Result<SubprojectsPayload> {
    let repo_rows: Vec<RepoRow> = if let Some(project_root) = project_filter {
        let mut stmt = conn.prepare(
            "SELECT id, name, repo_root, last_synced FROM subprojects
              WHERE project_root = ?1 ORDER BY name",
        )?;
        let rows = stmt.query_map([project_root], |row| {
            Ok(RepoRow {
                id: row.get(0)?,
                name: row.get(1)?,
                repo_root: row.get(2)?,
                last_synced: row.get(3)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let mut stmt =
            conn.prepare("SELECT id, name, repo_root, last_synced FROM subprojects ORDER BY name")?;
        let rows = stmt.query_map([], |row| {
            Ok(RepoRow {
                id: row.get(0)?,
                name: row.get(1)?,
                repo_root: row.get(2)?,
                last_synced: row.get(3)?,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut repos: Vec<SubprojectRepoJson> = Vec::with_capacity(repo_rows.len());
    for repo in repo_rows {
        let services: i64 = conn.query_row(
            "SELECT COUNT(*) FROM services WHERE repo_root = ?1",
            [&repo.repo_root],
            |row| row.get(0),
        )?;
        let endpoints: i64 = conn.query_row(
            "SELECT COUNT(*) FROM api_endpoints
              WHERE service_id IN (SELECT id FROM services WHERE repo_root = ?1)",
            [&repo.repo_root],
            |row| row.get(0),
        )?;
        let client_calls: i64 = conn.query_row(
            "SELECT COUNT(*) FROM client_calls WHERE source_repo_id = ?1",
            [repo.id],
            |row| row.get(0),
        )?;
        repos.push(SubprojectRepoJson {
            name: repo.name,
            repo_root: repo.repo_root,
            services,
            endpoints,
            client_calls,
            last_synced: repo.last_synced,
        });
    }

    let services: Vec<SubprojectServiceJson> = if let Some(project_root) = project_filter {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, s.repo_root, s.service_type, s.project_group,
                    (SELECT COUNT(*) FROM api_endpoints WHERE service_id = s.id) AS endpoint_count
               FROM services s
              WHERE s.repo_root IN (SELECT repo_root FROM subprojects WHERE project_root = ?1)
              ORDER BY s.project_group NULLS LAST, s.name",
        )?;
        let rows = stmt.query_map([project_root], map_service_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, s.repo_root, s.service_type, s.project_group,
                    (SELECT COUNT(*) FROM api_endpoints WHERE service_id = s.id) AS endpoint_count
               FROM services s
              ORDER BY s.project_group NULLS LAST, s.name",
        )?;
        let rows = stmt.query_map([], map_service_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    Ok(SubprojectsPayload { repos, services })
}

fn handle_list_subprojects(state: &State, request: &HttpRequest) -> HttpResponse {
    let project_filter = request.query_param("project").filter(|p| !p.is_empty());
    let Some(conn) = open_topology_existing(state) else {
        return HttpResponse::json(200, &json!({"repos": [], "services": []}));
    };
    match list_subprojects(&conn, project_filter) {
        Ok(payload) => HttpResponse::json_serialize(200, &payload),
        Err(err) => error_response(500, err.to_string()),
    }
}

// ── PATCH /api/projects/services ─────────────────────────────────────────

fn handle_update_service(state: &State, request: &HttpRequest) -> HttpResponse {
    let body: Value = match serde_json::from_slice::<Value>(&request.body) {
        Ok(value) if !value.is_null() => value,
        _ => return error_response(400, "Invalid JSON body"),
    };
    let service_id = body.get("serviceId");
    if !matches!(service_id, Some(value) if !value.is_null()) {
        return error_response(400, "serviceId is required");
    }
    let project_group = body.get("projectGroup");

    let conn = match open_topology_create(state) {
        Ok(conn) => conn,
        Err(err) => return error_response(500, err),
    };
    let service_id_bind = match json_to_sql(service_id) {
        Ok(value) => value,
        Err(()) => return error_response(400, "Invalid JSON body"),
    };
    let project_group_bind = match json_to_sql(project_group) {
        Ok(value) => value,
        Err(()) => return error_response(400, "Invalid JSON body"),
    };
    match conn.execute(
        "UPDATE services SET project_group = ?1 WHERE id = ?2",
        params![project_group_bind, service_id_bind],
    ) {
        Ok(_) => HttpResponse::json(200, &json!({"ok": true})),
        Err(_) => error_response(400, "Invalid JSON body"),
    }
}

// ── POST /api/projects/subprojects ───────────────────────────────────────

#[derive(Serialize)]
struct SubprojectAddResult {
    repo: String,
    name: String,
    services: i64,
    contracts: i64,
    endpoints: i64,
    #[serde(rename = "clientCalls")]
    client_calls: i64,
    #[serde(rename = "linkedCalls")]
    linked_calls: i64,
}

fn add_subproject(
    state: &State,
    conn: &Connection,
    repo_root: &str,
    project_root: &str,
) -> Result<SubprojectAddResult, String> {
    let data_dir = &state.config.data_dir;
    let abs_root = normalize_abs(Path::new(repo_root));
    let abs_root_str = abs_root.to_string_lossy().into_owned();
    let abs_project = normalize_abs(Path::new(project_root));
    let abs_project_str = abs_project.to_string_lossy().into_owned();

    if !abs_root.exists() {
        return Err(format!("Repository path does not exist: {abs_root_str}"));
    }
    if let Some(reason) = is_dangerous_root(&abs_root_str, data_dir) {
        return Err(format!(
            "Refusing to use \"{abs_root_str}\" as a subproject repo root: {reason}. \
             Point it at a specific source directory, not a system or root path."
        ));
    }
    if let Some(reason) = is_dangerous_root(&abs_project_str, data_dir) {
        return Err(format!(
            "Refusing to use \"{abs_project_str}\" as a subproject project root: {reason}. \
             Point it at a specific source directory, not a system or root path."
        ));
    }

    let repo_name = Path::new(&abs_root_str)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_string();
    let db_path_candidate = db_path_for(data_dir, &abs_root_str);
    let db_path_opt = if db_path_candidate.exists() {
        Some(db_path_candidate.to_string_lossy().into_owned())
    } else {
        None
    };
    let db_path_ref = db_path_opt.as_deref();

    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM subprojects WHERE repo_root = ?1 AND project_root = ?2",
            params![abs_root_str.as_str(), abs_project_str.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|err| err.to_string())?;

    let repo_id = if let Some(id) = existing {
        conn.execute(
            "UPDATE subprojects SET name = ?1, db_path = COALESCE(?2, db_path),
               contract_paths = COALESCE(?3, contract_paths),
               metadata = COALESCE(?4, metadata), last_synced = datetime('now')
             WHERE id = ?5",
            params![
                repo_name.as_str(),
                db_path_ref,
                Option::<&str>::None,
                Option::<&str>::None,
                id
            ],
        )
        .map_err(|err| err.to_string())?;
        id
    } else {
        conn.execute(
            "INSERT INTO subprojects (name, repo_root, project_root, db_path, contract_paths, metadata, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, datetime('now'))",
            params![
                repo_name.as_str(),
                abs_root_str.as_str(),
                abs_project_str.as_str(),
                db_path_ref,
                Option::<&str>::None,
                Option::<&str>::None
            ],
        )
        .map_err(|err| err.to_string())?;
        conn.last_insert_rowid()
    };

    conn.execute(
        "UPDATE subprojects SET last_synced = datetime('now') WHERE id = ?1",
        [repo_id],
    )
    .map_err(|err| err.to_string())?;

    let contracts: i64 = conn
        .query_row("SELECT COUNT(*) FROM api_contracts", [], |row| row.get(0))
        .map_err(|err| err.to_string())?;
    let endpoints: i64 = conn
        .query_row("SELECT COUNT(*) FROM api_endpoints", [], |row| row.get(0))
        .map_err(|err| err.to_string())?;

    Ok(SubprojectAddResult {
        repo: abs_root_str,
        name: repo_name,
        services: 0,
        contracts,
        endpoints,
        client_calls: 0,
        linked_calls: 0,
    })
}

fn handle_add_subproject(state: &State, request: &HttpRequest) -> HttpResponse {
    let body: Value = match serde_json::from_slice::<Value>(&request.body) {
        Ok(value) if !value.is_null() => value,
        _ => return error_response(400, "Invalid JSON body"),
    };
    let repo_path_value = body.get("repoPath");
    let project_value = body.get("project");
    let repo_present = repo_path_value.is_some_and(js_truthy);
    let project_present = project_value.is_some_and(js_truthy);
    if !repo_present || !project_present {
        return error_response(400, "repoPath and project are required");
    }

    let conn = match open_topology_create(state) {
        Ok(conn) => conn,
        Err(err) => return error_response(500, err),
    };
    let (Some(repo_root), Some(project_root)) = (
        repo_path_value.and_then(Value::as_str),
        project_value.and_then(Value::as_str),
    ) else {
        return error_response(400, "repoPath and project must be strings");
    };
    match add_subproject(state, &conn, repo_root, project_root) {
        Ok(result) => HttpResponse::json_serialize(200, &result),
        Err(message) => error_response(400, message),
    }
}

// ── DELETE /api/projects/subprojects ─────────────────────────────────────

struct SubprojectMatch {
    repo_root: String,
}

fn find_subproject_for_remove(
    conn: &Connection,
    name_or_root: &str,
) -> rusqlite::Result<Option<SubprojectMatch>> {
    let direct = conn
        .query_row(
            "SELECT repo_root FROM subprojects WHERE name = ?1 OR repo_root = ?2",
            params![name_or_root, name_or_root],
            |row| {
                Ok(SubprojectMatch {
                    repo_root: row.get(0)?,
                })
            },
        )
        .optional()?;
    if direct.is_some() {
        return Ok(direct);
    }
    if let Ok(real) = fs::canonicalize(Path::new(name_or_root)) {
        let real_str = real.to_string_lossy();
        if real_str.as_ref() != name_or_root {
            let via_real = conn
                .query_row(
                    "SELECT repo_root FROM subprojects WHERE name = ?1 OR repo_root = ?2",
                    params![real_str.as_ref(), real_str.as_ref()],
                    |row| {
                        Ok(SubprojectMatch {
                            repo_root: row.get(0)?,
                        })
                    },
                )
                .optional()?;
            return Ok(via_real);
        }
    }
    Ok(None)
}

fn add_candidate(list: &mut Vec<String>, value: String) {
    if !list.iter().any(|existing| existing == &value) {
        list.push(value);
    }
}

fn add_alias_candidates(candidates: &mut Vec<String>) {
    let snapshot = candidates.clone();
    for root in snapshot {
        if let Some(stripped) = root.strip_prefix("/private/") {
            add_candidate(candidates, format!("/{stripped}"));
        } else if root.starts_with("/tmp/") || root.starts_with("/var/") {
            add_candidate(candidates, format!("/private{root}"));
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RemovalCounts {
    subprojects: usize,
    services: usize,
}

/// Port of `SubprojectOperations.removeByRepoRoot` (including its symlink
/// aliases, TRA-2782 project-root discovery, FK detaches and single tx).
fn remove_by_repo_root(
    conn: &Connection,
    repo_root: &str,
    project_root: Option<&str>,
) -> rusqlite::Result<RemovalCounts> {
    let abs_root = normalize_abs(Path::new(repo_root));
    let abs_root_str = abs_root.to_string_lossy().into_owned();

    let mut candidate_repo_roots: Vec<String> = Vec::new();
    add_candidate(&mut candidate_repo_roots, repo_root.to_string());
    add_candidate(&mut candidate_repo_roots, abs_root_str);
    if let Ok(real) = fs::canonicalize(&abs_root) {
        add_candidate(
            &mut candidate_repo_roots,
            real.to_string_lossy().into_owned(),
        );
    }
    add_alias_candidates(&mut candidate_repo_roots);

    let effective_project_root = project_root.unwrap_or(repo_root);
    let abs_project_str = normalize_abs(Path::new(effective_project_root))
        .to_string_lossy()
        .into_owned();
    let mut candidate_project_roots: Vec<String> = Vec::new();
    add_candidate(
        &mut candidate_project_roots,
        effective_project_root.to_string(),
    );
    add_candidate(&mut candidate_project_roots, abs_project_str.clone());
    let real_project = fs::canonicalize(&abs_project_str).ok();
    if let Some(real) = &real_project {
        add_candidate(
            &mut candidate_project_roots,
            real.to_string_lossy().into_owned(),
        );
    }
    add_alias_candidates(&mut candidate_project_roots);

    // TRA-2782: include project_root aliases whose canonical path matches the
    // canonical path of the project being removed.
    if let Some(real_project) = &real_project {
        let distinct = {
            let mut stmt = conn.prepare("SELECT DISTINCT project_root FROM subprojects")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        };
        if let Ok(distinct) = distinct {
            for row_project_root in distinct {
                if candidate_project_roots
                    .iter()
                    .any(|candidate| candidate == &row_project_root)
                {
                    continue;
                }
                if let Ok(real) = fs::canonicalize(&row_project_root) {
                    if &real == real_project {
                        add_candidate(&mut candidate_project_roots, row_project_root);
                    }
                }
            }
        }
    }

    // Collect subprojects scoped to candidate project roots.
    struct ScopedRow {
        id: i64,
        repo_root: String,
        project_root: String,
    }
    let mut subprojects: Vec<i64> = Vec::new();
    let mut seen_sub_ids: HashSet<i64> = HashSet::new();
    let project_snapshot = candidate_project_roots.clone();
    for proj_candidate in &project_snapshot {
        let rows = {
            let mut stmt = conn.prepare(
                "SELECT id, repo_root, project_root FROM subprojects WHERE project_root = ?1",
            )?;
            let rows = stmt.query_map([proj_candidate], |row| {
                Ok(ScopedRow {
                    id: row.get(0)?,
                    repo_root: row.get(1)?,
                    project_root: row.get(2)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for row in rows {
            if seen_sub_ids.insert(row.id) {
                subprojects.push(row.id);
            }
            add_candidate(&mut candidate_project_roots, row.project_root);
            if project_root.is_none() || project_root == Some(repo_root) {
                add_candidate(&mut candidate_repo_roots, row.repo_root);
            }
        }
    }

    // Removing a standalone subproject (repoRoot != projectRoot) also deletes
    // that specific row (and only rows matching both roots).
    if project_root.is_some() && project_root != Some(repo_root) {
        for repo_candidate in &candidate_repo_roots {
            for proj_candidate in &candidate_project_roots {
                let ids = {
                    let mut stmt = conn.prepare(
                        "SELECT id FROM subprojects WHERE repo_root = ?1 AND project_root = ?2",
                    )?;
                    let rows = stmt.query_map(params![repo_candidate, proj_candidate], |row| {
                        row.get::<_, i64>(0)
                    })?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                for id in ids {
                    if seen_sub_ids.insert(id) {
                        subprojects.push(id);
                    }
                }
            }
        }
    }

    let mut services: Vec<i64> = Vec::new();
    let mut seen_service_ids: HashSet<i64> = HashSet::new();
    for root in &candidate_repo_roots {
        let ids = {
            let mut stmt = conn.prepare("SELECT id FROM services WHERE repo_root = ?1")?;
            let rows = stmt.query_map([root], |row| row.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in ids {
            if seen_service_ids.insert(id) {
                services.push(id);
            }
        }
    }

    let mut counts = RemovalCounts::default();
    let tx = conn.unchecked_transaction()?;
    if !services.is_empty() {
        let placeholders = vec!["?"; services.len()].join(",");
        tx.execute(
            &format!(
                "UPDATE client_calls SET matched_endpoint_id = NULL
                  WHERE matched_endpoint_id IN (
                    SELECT id FROM api_endpoints WHERE service_id IN ({placeholders})
                  )"
            ),
            rusqlite::params_from_iter(services.iter()),
        )?;
        for id in &services {
            tx.execute("DELETE FROM services WHERE id = ?1", [id])?;
        }
        counts.services = services.len();
    }
    if !subprojects.is_empty() {
        for id in &subprojects {
            tx.execute(
                "UPDATE client_calls SET target_repo_id = NULL WHERE target_repo_id = ?1",
                [id],
            )?;
            tx.execute("DELETE FROM subprojects WHERE id = ?1", [id])?;
        }
        counts.subprojects = subprojects.len();
    }
    tx.commit()?;
    Ok(counts)
}

fn remove_subproject_by_name(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    let Some(row) = find_subproject_for_remove(conn, name)? else {
        return Ok(false);
    };
    remove_by_repo_root(conn, &row.repo_root, None)?;
    Ok(true)
}

fn handle_delete_subproject(state: &State, request: &HttpRequest) -> HttpResponse {
    let Some(name) = request.query_param("name").filter(|n| !n.is_empty()) else {
        return error_response(400, "name parameter is required");
    };
    let Some(conn) = open_topology_existing(state) else {
        return error_response(404, "No subproject data");
    };
    match remove_subproject_by_name(&conn, name) {
        Ok(true) => HttpResponse::json(200, &json!({"ok": true})),
        Ok(false) => error_response(404, format!("Subproject '{name}' not found")),
        Err(err) => error_response(500, err.to_string()),
    }
}

// ── Unit tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_number_json_matches_json_stringify() {
        assert_eq!(js_number_json(0.0), json!(0));
        assert_eq!(js_number_json(-0.0), json!(0));
        assert_eq!(js_number_json(3.0), json!(3));
        assert_eq!(js_number_json(0.25), json!(0.25));
        assert_eq!(js_number_json(f64::NAN), Value::Null);
        assert_eq!(js_number_json(f64::INFINITY), Value::Null);
    }

    #[test]
    fn parse_js_int_matches_parse_int_prefix() {
        assert_eq!(parse_js_int("200"), Some(200));
        assert_eq!(parse_js_int(" 42abc"), Some(42));
        assert_eq!(parse_js_int("+7"), Some(7));
        assert_eq!(parse_js_int("-5"), Some(-5));
        assert_eq!(parse_js_int("0"), Some(0));
        assert_eq!(parse_js_int("1e3"), Some(1));
        assert_eq!(parse_js_int(""), None);
        assert_eq!(parse_js_int("abc"), None);
        assert_eq!(parse_js_int("999999999999999999999999"), Some(i64::MAX));
    }

    #[test]
    fn js_number_from_str_handles_common_forms() {
        assert_eq!(js_number_from_str("123"), 123.0);
        assert_eq!(js_number_from_str(" 12.5 "), 12.5);
        assert_eq!(js_number_from_str(""), 0.0);
        assert_eq!(js_number_from_str("0x10"), 16.0);
        assert!(js_number_from_str("abc").is_nan());
        assert_eq!(js_number_from_str("Infinity"), f64::INFINITY);
        assert_eq!(js_number_from_str("-Infinity"), f64::NEG_INFINITY);
    }

    #[test]
    fn extract_files_pulls_path_tokens() {
        let files = extract_files_from_summary(
            "search path=src/foo.ts file=packages/bar.tsx b.py a/b.go query=x",
        );
        assert_eq!(
            files,
            vec!["src/foo.ts", "packages/bar.tsx", "b.py", "a/b.go"]
        );
    }

    fn entry(
        ts: i64,
        tool: &str,
        params_summary: Option<&str>,
        latency_ms: Option<i64>,
        is_error: bool,
    ) -> StatsEntry {
        StatsEntry {
            ts,
            tool: tool.to_string(),
            params_summary: params_summary.map(str::to_string),
            latency_ms,
            is_error,
        }
    }

    #[test]
    fn aggregate_honors_before_window_boundaries() {
        let window_ms = 3_600_000;
        let before = 10_000_000_000_000i64;
        let start = before - window_ms;
        let entries = vec![
            entry(start, "search", Some("q"), Some(5), false),
            entry(before, "search", Some("q"), Some(5), false),
            entry(start - 1, "search", Some("q"), Some(5), false),
            entry(before + 1, "search", Some("q"), Some(5), false),
        ];
        let stats = aggregate(&entries, window_ms, before as f64);
        assert_eq!(stats.total_calls, 2);
        assert_eq!(stats.window_end, json!(before));
        assert_eq!(stats.error_rate, json!(0));
    }

    #[test]
    fn aggregate_builds_tools_files_buckets_errors_and_minutes() {
        let before = 1_700_000_000_000i64;
        let window_ms = 3_600_000;
        let entries = vec![
            // Inside the window, oldest first (matching SQL ORDER BY ts ASC).
            entry(before - 3_600_000, "search", Some(""), Some(0), false),
            entry(before - 2000, "edit", Some("src/a.ts src/b.py"), None, true),
            entry(
                before - 1000,
                "search",
                Some("path=src/a.ts query=foo"),
                Some(20),
                false,
            ),
            entry(before, "search", Some("foo.ts"), Some(5000), true),
            // Outside the window.
            entry(before - 3_600_001, "search", Some("old.ts"), Some(1), false),
            entry(before + 1, "search", Some("future.ts"), Some(1), false),
        ];
        let stats = aggregate(&entries, window_ms, before as f64);
        assert_eq!(stats.total_calls, 4);
        assert_eq!(stats.error_rate, json!(0.5));
        assert_eq!(
            stats.hot_tools,
            vec![
                HotToolJson {
                    tool: "search".into(),
                    count: 3,
                    avg_latency_ms: 1673, // round((5000 + 20 + 0) / 3)
                    error_count: 1,
                },
                HotToolJson {
                    tool: "edit".into(),
                    count: 1,
                    avg_latency_ms: 0,
                    error_count: 1,
                },
            ]
        );
        assert_eq!(
            stats.hot_files,
            vec![
                HotFileJson {
                    file: "src/a.ts".into(),
                    count: 2,
                },
                HotFileJson {
                    file: "src/b.py".into(),
                    count: 1,
                },
                HotFileJson {
                    file: "foo.ts".into(),
                    count: 1,
                },
            ]
        );
        let buckets: Vec<(i64, u64)> = stats
            .latency_buckets
            .iter()
            .map(|bucket| (bucket.bucket_ms, bucket.count))
            .collect();
        assert_eq!(
            buckets,
            vec![
                (0, 1),
                (10, 1),
                (50, 0),
                (100, 0),
                (500, 0),
                (1000, 0),
                (5000, 0),
                (-1, 1),
            ]
        );
        assert_eq!(
            stats.error_groups,
            vec![
                ErrorGroupJson {
                    tool: "edit".into(),
                    sample_summary: Some("src/a.ts src/b.py".into()),
                    count: 1,
                },
                ErrorGroupJson {
                    tool: "search".into(),
                    sample_summary: Some("foo.ts".into()),
                    count: 1,
                },
            ]
        );
        let minute_ms = 60_000i64;
        let start_floor = ((before - window_ms) / minute_ms) * minute_ms;
        let end_floor = (before / minute_ms) * minute_ms;
        assert_eq!(stats.by_minute[0].ts, start_floor);
        assert_eq!(stats.by_minute.last().unwrap().ts, end_floor);
        assert_eq!(stats.by_minute.len(), 61);
        assert_eq!(stats.by_minute.iter().map(|m| m.count).sum::<u64>(), 4);
        assert_eq!(
            stats.by_minute.iter().map(|m| m.error_count).sum::<u64>(),
            2
        );
    }

    #[test]
    fn aggregate_handles_empty_window() {
        let before = 1_000_000_000_000i64;
        let stats = aggregate(&[], 3_600_000, before as f64);
        assert_eq!(stats.total_calls, 0);
        assert_eq!(stats.error_rate, json!(0));
        assert!(stats.hot_tools.is_empty());
        assert!(stats.hot_files.is_empty());
        assert!(stats.error_groups.is_empty());
        assert_eq!(stats.by_minute.len(), 61);
        assert_eq!(stats.latency_buckets.len(), 8);
        assert!(stats.latency_buckets.iter().all(|bucket| bucket.count == 0));
    }

    fn test_topology_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("open in-memory sqlite");
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        conn.execute_batch(TOPOLOGY_DDL).unwrap();
        conn
    }

    fn insert_subproject(
        conn: &Connection,
        name: &str,
        repo_root: &str,
        project_root: &str,
    ) -> i64 {
        conn.execute(
            "INSERT INTO subprojects (name, repo_root, project_root, added_at)
             VALUES (?1, ?2, ?3, datetime('now'))",
            params![name, repo_root, project_root],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_service(conn: &Connection, name: &str, repo_root: &str) -> i64 {
        conn.execute(
            "INSERT INTO services (name, repo_root, db_path, service_type, detection_source, project_group, indexed_at)
             VALUES (?1, ?2, '/tmp/x.db', 'http', 'manual', NULL, datetime('now'))",
            params![name, repo_root],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_endpoint(conn: &Connection, service_id: i64, path: &str) -> i64 {
        conn.execute(
            "INSERT INTO api_contracts (service_id, contract_type, spec_path, parsed_spec, indexed_at)
             VALUES (?1, 'openapi', '/spec', '{}', datetime('now'))",
            [service_id],
        )
        .unwrap();
        let contract_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO api_endpoints (contract_id, service_id, method, path)
             VALUES (?1, ?2, 'GET', ?3)",
            params![contract_id, service_id, path],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn remove_by_repo_root_deletes_scoped_project_and_detaches_fks() {
        let conn = test_topology_conn();
        let repo1 = insert_subproject(&conn, "svc-a", "/fake/repo1", "/fake/proj");
        insert_subproject(&conn, "svc-b", "/fake/repo2", "/fake/proj");
        let other_repo = insert_subproject(&conn, "other", "/fake/repo3", "/fake/other");

        let svc1 = insert_service(&conn, "svc-a-svc", "/fake/repo1");
        insert_service(&conn, "svc-b-svc", "/fake/repo2");
        let other_svc = insert_service(&conn, "other-svc", "/fake/repo3");
        let endpoint = insert_endpoint(&conn, svc1, "/a");
        let other_endpoint = insert_endpoint(&conn, other_svc, "/b");

        // Call from another repo matched to svc1's endpoint, with target repo1.
        conn.execute(
            "INSERT INTO client_calls (source_repo_id, target_repo_id, file_path, call_type, url_pattern, matched_endpoint_id)
             VALUES (?1, ?2, '/c.ts', 'fetch', '/a', ?3)",
            params![other_repo, repo1, endpoint],
        )
        .unwrap();
        let call_id = conn.last_insert_rowid();
        // Call from svc-b's repo targeting other_repo's endpoint (must not be
        // touched: it neither matches a deleted endpoint nor targets a deleted
        // subproject).
        conn.execute(
            "INSERT INTO client_calls (source_repo_id, target_repo_id, file_path, call_type, url_pattern, matched_endpoint_id)
             VALUES (?1, ?2, '/d.ts', 'fetch', '/b', ?3)",
            params![other_repo, other_repo, other_endpoint],
        )
        .unwrap();
        let call_to_survive = conn.last_insert_rowid();

        // projectRoot omitted: effective project root is the passed repo_root
        // ("/fake/proj"), which scopes both rows in that project.
        let counts = remove_by_repo_root(&conn, "/fake/proj", None).unwrap();
        assert_eq!(
            counts,
            RemovalCounts {
                subprojects: 2,
                services: 2
            }
        );

        let remaining_subs: Vec<String> = conn
            .prepare("SELECT name FROM subprojects ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(remaining_subs, vec!["other"]);
        let remaining_services: Vec<String> = conn
            .prepare("SELECT name FROM services ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(remaining_services, vec!["other-svc"]);
        let remaining_endpoints: i64 = conn
            .query_row("SELECT COUNT(*) FROM api_endpoints", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining_endpoints, 1);
        let remaining_contracts: i64 = conn
            .query_row("SELECT COUNT(*) FROM api_contracts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(remaining_contracts, 1);

        let (matched, target): (Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT matched_endpoint_id, target_repo_id FROM client_calls WHERE id = ?1",
                [call_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(matched, None);
        assert_eq!(target, None);
        // The unrelated call survived with its target/endpoint intact.
        let surviving_calls: i64 = conn
            .query_row("SELECT COUNT(*) FROM client_calls", [], |row| row.get(0))
            .unwrap();
        assert_eq!(surviving_calls, 2);
        let (kept_matched, kept_target): (Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT matched_endpoint_id, target_repo_id FROM client_calls WHERE id = ?1",
                [call_to_survive],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(kept_matched, Some(other_endpoint));
        assert_eq!(kept_target, Some(other_repo));
    }

    #[test]
    fn remove_by_repo_root_matches_ts_scope_when_project_differs() {
        // Port-faithfulness note: when `projectRoot` is omitted, the TS code
        // scopes candidate project roots from the passed repo root; a row whose
        // project_root differs is not selected, while its services are deleted.
        let conn = test_topology_conn();
        insert_subproject(&conn, "standalone", "/fake/repo", "/fake/proj");
        insert_service(&conn, "standalone-svc", "/fake/repo");
        let counts = remove_by_repo_root(&conn, "/fake/repo", None).unwrap();
        assert_eq!(
            counts,
            RemovalCounts {
                subprojects: 0,
                services: 1
            }
        );
        let sub_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM subprojects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(sub_count, 1);
        let svc_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM services", [], |row| row.get(0))
            .unwrap();
        assert_eq!(svc_count, 0);
    }

    #[test]
    fn remove_by_repo_root_with_project_root_deletes_matching_rows() {
        let conn = test_topology_conn();
        insert_subproject(&conn, "standalone", "/fake/repo", "/fake/proj");
        insert_service(&conn, "standalone-svc", "/fake/repo");
        let counts = remove_by_repo_root(&conn, "/fake/repo", Some("/fake/proj")).unwrap();
        assert_eq!(
            counts,
            RemovalCounts {
                subprojects: 1,
                services: 1
            }
        );
        let sub_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM subprojects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(sub_count, 0);
    }
}
