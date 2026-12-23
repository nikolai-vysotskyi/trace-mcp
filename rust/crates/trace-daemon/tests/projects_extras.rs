// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for the "projects extras" REST routes:
//! `GET /api/projects/journal`, `GET /api/projects/journal/stats`,
//! `GET/POST/DELETE /api/projects/subprojects` and
//! `PATCH /api/projects/services`.

mod common;

use std::fs;
use std::path::Path;

use common::*;
use rusqlite::{params, Connection};
use serde_json::json;

use trace_daemon::now_ms;

const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;

const ACTIVITY_SEED_DDL: &str = "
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

/// Subset of `TOPOLOGY_DDL` needed to seed rows before the daemon opens the
/// DB; `init_topology` adds the remaining tables (`IF NOT EXISTS`).
const TOPOLOGY_SEED_DDL: &str = "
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
";

/// Legacy topology schema still seen in the wild: `subprojects` without
/// `project_root` and `client_calls` referencing the removed `federated_repos`
/// table (mirrors the TS `preMigrate()` inputs).
const LEGACY_TOPOLOGY_SEED_DDL: &str = "
CREATE TABLE services (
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
CREATE TABLE federated_repos (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    repo_root       TEXT NOT NULL,
    added_at        TEXT NOT NULL
);
CREATE TABLE subprojects (
    id              INTEGER PRIMARY KEY,
    name            TEXT NOT NULL,
    repo_root       TEXT NOT NULL,
    db_path         TEXT,
    added_at        TEXT NOT NULL,
    last_synced     TEXT,
    metadata        TEXT
);
CREATE TABLE client_calls (
    id              INTEGER PRIMARY KEY,
    source_repo_id  INTEGER NOT NULL REFERENCES federated_repos(id) ON DELETE CASCADE,
    target_repo_id  INTEGER REFERENCES federated_repos(id),
    file_path       TEXT NOT NULL,
    line            INTEGER,
    call_type       TEXT NOT NULL,
    method          TEXT,
    url_pattern     TEXT NOT NULL,
    matched_endpoint_id INTEGER,
    confidence      REAL NOT NULL DEFAULT 0.5,
    metadata        TEXT
);
";

struct ActivitySeed<'a> {
    ts: i64,
    project: &'a str,
    session_id: &'a str,
    tool: &'a str,
    params_summary: &'a str,
    result_count: i64,
    result_tokens: Option<i64>,
    latency_ms: Option<i64>,
    is_error: bool,
}

fn seed_activity_db(data_dir: &Path, recording_since: Option<&str>, rows: &[ActivitySeed<'_>]) {
    fs::create_dir_all(data_dir).expect("create data dir");
    let conn = Connection::open(data_dir.join("activity.db")).expect("open activity seed db");
    conn.execute_batch(ACTIVITY_SEED_DDL)
        .expect("create activity seed schema");
    if let Some(value) = recording_since {
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('recording_since', ?1)",
            [value],
        )
        .expect("seed recording_since");
    }
    for row in rows {
        conn.execute(
            "INSERT INTO journal_entries
               (ts, project, session_id, tool, params_summary, result_count, result_tokens, latency_ms, is_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                row.ts,
                row.project,
                row.session_id,
                row.tool,
                row.params_summary,
                row.result_count,
                row.result_tokens,
                row.latency_ms,
                if row.is_error { 1 } else { 0 },
            ],
        )
        .expect("insert journal seed row");
    }
}

fn seed_topology_db(data_dir: &Path) -> Connection {
    fs::create_dir_all(data_dir).expect("create data dir");
    let conn = Connection::open(data_dir.join("topology.db")).expect("open topology seed db");
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .expect("enable foreign keys");
    conn.execute_batch(TOPOLOGY_SEED_DDL)
        .expect("create topology seed schema");
    conn
}

fn seed_legacy_topology_db(data_dir: &Path) -> Connection {
    fs::create_dir_all(data_dir).expect("create data dir");
    let conn =
        Connection::open(data_dir.join("topology.db")).expect("open legacy topology seed db");
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .expect("enable foreign keys");
    conn.execute_batch(LEGACY_TOPOLOGY_SEED_DDL)
        .expect("create legacy topology schema");
    conn
}

fn table_present(conn: &Connection, table: &str) -> bool {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .expect("sqlite_master query");
    n > 0
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("table_info");
    let mut rows = stmt.query([]).expect("table_info rows");
    while let Some(row) = rows.next().expect("table_info next") {
        let name: String = row.get(1).expect("column name");
        if name == column {
            return true;
        }
    }
    false
}

fn insert_subproject(
    conn: &Connection,
    name: &str,
    repo_root: &str,
    project_root: &str,
    last_synced: Option<&str>,
) -> i64 {
    conn.execute(
        "INSERT INTO subprojects (name, repo_root, project_root, added_at, last_synced)
         VALUES (?1, ?2, ?3, '2026-01-01 00:00:00', ?4)",
        params![name, repo_root, project_root, last_synced],
    )
    .expect("insert subproject");
    conn.last_insert_rowid()
}

fn insert_service(
    conn: &Connection,
    name: &str,
    repo_root: &str,
    service_type: Option<&str>,
    project_group: Option<&str>,
) -> i64 {
    conn.execute(
        "INSERT INTO services
           (name, repo_root, db_path, service_type, detection_source, project_group, indexed_at)
         VALUES (?1, ?2, '/fake/index.db', ?3, 'manual', ?4, '2026-01-01 00:00:00')",
        params![name, repo_root, service_type, project_group],
    )
    .expect("insert service");
    conn.last_insert_rowid()
}

fn insert_contract_with_endpoints(
    conn: &Connection,
    service_id: i64,
    endpoints: &[(&str, &str)],
) -> i64 {
    conn.execute(
        "INSERT INTO api_contracts (service_id, contract_type, spec_path, parsed_spec, indexed_at)
         VALUES (?1, 'openapi', '/spec.json', '{}', '2026-01-01 00:00:00')",
        [service_id],
    )
    .expect("insert contract");
    let contract_id = conn.last_insert_rowid();
    for (method, path) in endpoints {
        conn.execute(
            "INSERT INTO api_endpoints (contract_id, service_id, method, path)
             VALUES (?1, ?2, ?3, ?4)",
            params![contract_id, service_id, method, path],
        )
        .expect("insert endpoint");
    }
    contract_id
}

fn insert_client_call(
    conn: &Connection,
    source_repo_id: i64,
    target_repo_id: Option<i64>,
    file_path: &str,
    matched_endpoint_id: Option<i64>,
) -> i64 {
    conn.execute(
        "INSERT INTO client_calls
           (source_repo_id, target_repo_id, file_path, line, call_type, method, url_pattern, matched_endpoint_id)
         VALUES (?1, ?2, ?3, 10, 'fetch', 'GET', '/api/x', ?4)",
        params![source_repo_id, target_repo_id, file_path, matched_endpoint_id],
    )
    .expect("insert client call");
    conn.last_insert_rowid()
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0))
        .expect("count query")
}

fn key_positions_ascending(haystack: &str, keys: &[&str]) {
    let mut previous = 0usize;
    for key in keys {
        let pattern = format!("\"{key}\"");
        let pos = haystack
            .find(&pattern)
            .unwrap_or_else(|| panic!("missing key {key} in {haystack}"));
        assert!(pos >= previous, "key {key} out of order in {haystack}");
        previous = pos;
    }
}

// ── GET /api/projects/journal ────────────────────────────────────────────

#[test]
fn journal_serves_recent_entries_with_limit_and_validation() {
    let base_now = now_ms() as i64;
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, _base| {
            let project = root.to_string_lossy().into_owned();
            let other = "/some/other/project".to_string();
            let rows = [
                ActivitySeed {
                    ts: base_now - 25 * 60 * 60 * 1000,
                    project: &project,
                    session_id: "old",
                    tool: "search",
                    params_summary: "old.ts",
                    result_count: 1,
                    result_tokens: None,
                    latency_ms: None,
                    is_error: false,
                },
                ActivitySeed {
                    ts: base_now - 5000,
                    project: &project,
                    session_id: "s1",
                    tool: "search",
                    params_summary: "src/a.ts query=foo",
                    result_count: 3,
                    result_tokens: Some(100),
                    latency_ms: Some(12),
                    is_error: false,
                },
                ActivitySeed {
                    ts: base_now - 3000,
                    project: &other,
                    session_id: "x1",
                    tool: "search",
                    params_summary: "other.ts",
                    result_count: 1,
                    result_tokens: None,
                    latency_ms: None,
                    is_error: false,
                },
                ActivitySeed {
                    ts: base_now - 1000,
                    project: &project,
                    session_id: "s2",
                    tool: "edit",
                    params_summary: "src/b.py",
                    result_count: 2,
                    result_tokens: None,
                    latency_ms: None,
                    is_error: true,
                },
                ActivitySeed {
                    ts: base_now + 60_000,
                    project: &project,
                    session_id: "future",
                    tool: "search",
                    params_summary: "future.ts",
                    result_count: 1,
                    result_tokens: None,
                    latency_ms: None,
                    is_error: false,
                },
            ];
            // Leave `recording_since` unseeded so the lazy open initializes it.
            seed_activity_db(data_dir, None, &rows);
        },
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let root_query = urlencode(&root);

    // Missing or empty project → 400 with the TS error body.
    for target in [
        "/api/projects/journal".to_string(),
        "/api/projects/journal?project=".to_string(),
    ] {
        let response = daemon.request("GET", &target, &[], None);
        assert_eq!(response.status, 400, "{target}");
        assert_eq!(
            response.json(),
            json!({"error": "project query param is required"})
        );
    }

    // Newest-first, 24h window, both null columns omitted on the wire.
    let response = daemon.request(
        "GET",
        &format!("/api/projects/journal?project={root_query}"),
        &[],
        None,
    );
    assert_eq!(response.status, 200);
    let body = response.json();
    let entries = body.as_array().expect("journal array");
    assert_eq!(entries.len(), 2, "{body}");
    assert_eq!(
        entries[0],
        json!({
            "type": "journal_entry",
            "project": root,
            "ts": base_now - 1000,
            "tool": "edit",
            "params_summary": "src/b.py",
            "result_count": 2,
            "is_error": true,
            "session_id": "s2",
        })
    );
    assert_eq!(
        entries[1],
        json!({
            "type": "journal_entry",
            "project": root,
            "ts": base_now - 5000,
            "tool": "search",
            "params_summary": "src/a.ts query=foo",
            "result_count": 3,
            "result_tokens": 100,
            "latency_ms": 12,
            "is_error": false,
            "session_id": "s1",
        })
    );

    // Omitted nulls and the TS key order (recording row `type` first, then
    // project, ts, tool, params_summary, result_count, ..., is_error, session_id).
    let raw = response.text();
    let first_entry = raw
        .trim_start_matches('[')
        .split("},{")
        .next()
        .expect("first entry");
    assert!(!first_entry.contains("result_tokens"), "{first_entry}");
    assert!(!first_entry.contains("latency_ms"), "{first_entry}");
    key_positions_ascending(
        first_entry,
        &[
            "type",
            "project",
            "ts",
            "tool",
            "params_summary",
            "result_count",
            "is_error",
            "session_id",
        ],
    );

    // Other project sees only its own row.
    let other = daemon
        .request(
            "GET",
            &format!(
                "/api/projects/journal?project={}",
                urlencode("/some/other/project")
            ),
            &[],
            None,
        )
        .json();
    let other_entries = other.as_array().unwrap();
    assert_eq!(other_entries.len(), 1);
    assert_eq!(other_entries[0]["session_id"], "x1");

    // Limit parsing mirrors `Math.max(1, parseInt(limit) || 200)` capped at 1000.
    let limit_one = daemon
        .request(
            "GET",
            &format!("/api/projects/journal?project={root_query}&limit=1"),
            &[],
            None,
        )
        .json();
    assert_eq!(limit_one.as_array().unwrap().len(), 1);
    assert_eq!(limit_one[0]["tool"], "edit");
    for raw_limit in ["0", "abc", ""] {
        let body = daemon
            .request(
                "GET",
                &format!("/api/projects/journal?project={root_query}&limit={raw_limit}"),
                &[],
                None,
            )
            .json();
        assert_eq!(body.as_array().unwrap().len(), 2, "limit={raw_limit}");
    }
    let clamped = daemon
        .request(
            "GET",
            &format!("/api/projects/journal?project={root_query}&limit=-3"),
            &[],
            None,
        )
        .json();
    assert_eq!(clamped.as_array().unwrap().len(), 1);
    let above_cap = daemon
        .request(
            "GET",
            &format!("/api/projects/journal?project={root_query}&limit=5000"),
            &[],
            None,
        )
        .json();
    assert_eq!(above_cap.as_array().unwrap().len(), 2);

    // A fresh activity.db got its `recording_since` initialized on first open.
    let conn = Connection::open(daemon.data_dir.join("activity.db")).unwrap();
    let stored: String = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'recording_since'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let stored_ms: i64 = stored.parse().expect("numeric recording_since");
    let now_after = now_ms() as i64;
    assert!(
        stored_ms >= base_now && stored_ms <= now_after + 5000,
        "recording_since {stored_ms} not between {base_now} and {now_after}"
    );
}

// ── GET /api/projects/journal/stats ──────────────────────────────────────

const STATS_BEFORE: i64 = 1_700_000_000_000;

fn stats_seed_rows<'a>(project: &'a str) -> [ActivitySeed<'a>; 6] {
    [
        ActivitySeed {
            ts: STATS_BEFORE - 3_600_000,
            project,
            session_id: "s1",
            tool: "search",
            params_summary: "path=src/a.ts query=foo",
            result_count: 1,
            result_tokens: None,
            latency_ms: Some(0),
            is_error: false,
        },
        ActivitySeed {
            ts: STATS_BEFORE - 2000,
            project,
            session_id: "s1",
            tool: "edit",
            params_summary: "src/a.ts src/b.py",
            result_count: 2,
            result_tokens: None,
            latency_ms: None,
            is_error: true,
        },
        ActivitySeed {
            ts: STATS_BEFORE - 1000,
            project,
            session_id: "s1",
            tool: "search",
            params_summary: "path=src/a.ts",
            result_count: 3,
            result_tokens: None,
            latency_ms: Some(20),
            is_error: false,
        },
        ActivitySeed {
            ts: STATS_BEFORE,
            project,
            session_id: "s2",
            tool: "search",
            params_summary: "foo.ts",
            result_count: 1,
            result_tokens: None,
            latency_ms: Some(5000),
            is_error: true,
        },
        ActivitySeed {
            ts: STATS_BEFORE - 3_600_001,
            project,
            session_id: "old",
            tool: "search",
            params_summary: "old.ts",
            result_count: 1,
            result_tokens: None,
            latency_ms: Some(5),
            is_error: false,
        },
        ActivitySeed {
            ts: STATS_BEFORE + 1,
            project,
            session_id: "future",
            tool: "search",
            params_summary: "future.ts",
            result_count: 1,
            result_tokens: None,
            latency_ms: Some(5),
            is_error: false,
        },
    ]
}

#[test]
fn journal_stats_aggregates_window_and_validates_params() {
    let before_request = now_ms() as i64;
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, _base| {
            let project = root.to_string_lossy().into_owned();
            let rows = stats_seed_rows(&project);
            // `1` is older than the 7-day retention floor, so recording_since
            // must come back as `now - RETENTION_MS`.
            seed_activity_db(data_dir, Some("1"), &rows);
        },
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let root_query = urlencode(&root);

    // Missing project.
    let missing = daemon.request("GET", "/api/projects/journal/stats", &[], None);
    assert_eq!(missing.status, 400);
    assert_eq!(
        missing.json(),
        json!({"error": "project query param is required"})
    );

    // `window` no longer accepts unit suffixes or negatives (TRA-1071).
    for (raw, got) in [
        ("24h", "24h"),
        ("", ""),
        ("1.5", "1.5"),
        ("-10", "-10"),
        (" 24h", " 24h"),
    ] {
        let response = daemon.request(
            "GET",
            &format!(
                "/api/projects/journal/stats?project={root_query}&window={}",
                urlencode(raw)
            ),
            &[],
            None,
        );
        assert_eq!(response.status, 400, "window={raw:?}");
        assert_eq!(
            response.json(),
            json!({
                "error": "window must be a positive integer number of milliseconds",
                "got": got,
            }),
            "window={raw:?}"
        );
    }

    let target = format!(
        "/api/projects/journal/stats?project={root_query}&window=3600000&before={STATS_BEFORE}"
    );
    let before_request_done = now_ms() as i64;
    let response = daemon.request("GET", &target, &[], None);
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.content_type(), "application/json");
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body = response.json();

    assert_eq!(body["window_ms"], 3_600_000);
    assert_eq!(body["window_end"], STATS_BEFORE);
    assert_eq!(body["total_calls"], 4);
    assert_eq!(body["error_rate"], 0.5);
    assert_eq!(
        body["hot_tools"],
        json!([
            {"tool": "search", "count": 3, "avg_latency_ms": 1673, "error_count": 1},
            {"tool": "edit", "count": 1, "avg_latency_ms": 0, "error_count": 1},
        ])
    );
    assert_eq!(
        body["hot_files"],
        json!([
            {"file": "src/a.ts", "count": 3},
            {"file": "src/b.py", "count": 1},
            {"file": "foo.ts", "count": 1},
        ])
    );
    assert_eq!(
        body["latency_buckets"],
        json!([
            {"bucket_ms": 0, "count": 1},
            {"bucket_ms": 10, "count": 1},
            {"bucket_ms": 50, "count": 0},
            {"bucket_ms": 100, "count": 0},
            {"bucket_ms": 500, "count": 0},
            {"bucket_ms": 1000, "count": 0},
            {"bucket_ms": 5000, "count": 0},
            {"bucket_ms": -1, "count": 1},
        ])
    );
    assert_eq!(
        body["error_groups"],
        json!([
            {"tool": "edit", "sample_summary": "src/a.ts src/b.py", "count": 1},
            {"tool": "search", "sample_summary": "foo.ts", "count": 1},
        ])
    );

    let minute_ms = 60_000i64;
    let start_floor = ((STATS_BEFORE - 3_600_000) / minute_ms) * minute_ms;
    let end_floor = (STATS_BEFORE / minute_ms) * minute_ms;
    let by_minute = body["by_minute"].as_array().expect("by_minute array");
    assert_eq!(by_minute.len(), 61);
    assert_eq!(by_minute[0]["ts"], start_floor);
    assert_eq!(by_minute.last().unwrap()["ts"], end_floor);
    let minute_calls: u64 = by_minute
        .iter()
        .map(|bucket| bucket["count"].as_u64().unwrap())
        .sum();
    let minute_errors: u64 = by_minute
        .iter()
        .map(|bucket| bucket["error_count"].as_u64().unwrap())
        .sum();
    assert_eq!(minute_calls, 4);
    assert_eq!(minute_errors, 2);

    // `recording_since` clamps to now - 7d and is serialized LAST (assigned
    // after the object literal in TS).
    let recorded = body["recording_since"]
        .as_i64()
        .expect("numeric recording_since");
    assert!(
        recorded >= before_request - RETENTION_MS - 2000
            && recorded <= before_request_done - RETENTION_MS + 2000,
        "recording_since {recorded} not near now - 7d"
    );
    let raw = response.text();
    key_positions_ascending(
        &raw,
        &[
            "window_ms",
            "window_end",
            "total_calls",
            "error_rate",
            "hot_tools",
            "hot_files",
            "latency_buckets",
            "error_groups",
            "by_minute",
            "recording_since",
        ],
    );

    // `window=0` falls back to the 1h default; huge values clamp to 24h.
    let defaulted = daemon
        .request(
            "GET",
            &format!(
                "/api/projects/journal/stats?project={root_query}&window=0&before={STATS_BEFORE}"
            ),
            &[],
            None,
        )
        .json();
    assert_eq!(defaulted["window_ms"], 3_600_000);
    assert_eq!(defaulted["total_calls"], 4);
    let omitted_window = daemon
        .request(
            "GET",
            &format!("/api/projects/journal/stats?project={root_query}&before={STATS_BEFORE}"),
            &[],
            None,
        )
        .json();
    assert_eq!(omitted_window["window_ms"], 3_600_000);
    let clamped = daemon
        .request(
            "GET",
            &format!("/api/projects/journal/stats?project={root_query}&window=99999999999&before={STATS_BEFORE}"),
            &[],
            None,
        )
        .json();
    assert_eq!(clamped["window_ms"], 86_400_000);
    // 24h window spans 24*60 + 1 minute buckets; the `-3_600_001` row is
    // inside 24h, while the future row stays excluded.
    assert_eq!(clamped["by_minute"].as_array().unwrap().len(), 1441);
    assert_eq!(clamped["total_calls"], 5);

    // Invalid/absent `before` falls back to "now".
    let fallback = daemon
        .request(
            "GET",
            &format!("/api/projects/journal/stats?project={root_query}&window=3600000&before=abc"),
            &[],
            None,
        )
        .json();
    let window_end = fallback["window_end"].as_i64().expect("window_end");
    let now_after = now_ms() as i64;
    assert!(
        window_end >= before_request_done && window_end <= now_after + 5000,
        "window_end {window_end} not near now"
    );
    assert_eq!(fallback["total_calls"], 0);
}

#[test]
fn journal_stats_keeps_future_recording_since_and_omits_when_store_missing() {
    // Explicitly stored future-ish `recording_since` wins over the retention floor.
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            seed_activity_db(data_dir, Some("9999999999999"), &[]);
        },
    );
    daemon.wait_startup();
    let root_query = urlencode(&daemon.root_str());
    let body = daemon
        .request(
            "GET",
            &format!("/api/projects/journal/stats?project={root_query}&before={STATS_BEFORE}"),
            &[],
            None,
        )
        .json();
    assert_eq!(body["recording_since"], 9_999_999_999_999i64);
    assert_eq!(body["total_calls"], 0);

    // When activity.db cannot be opened (here: a directory squatting on the
    // path), the journal falls back to an empty list and stats omits
    // `recording_since` — matching the TS missing-ActivityStore fallback.
    let broken = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            fs::create_dir_all(data_dir.join("activity.db")).expect("squat activity.db path");
        },
    );
    broken.wait_startup();
    let root_query = urlencode(&broken.root_str());
    let journal = broken.request(
        "GET",
        &format!("/api/projects/journal?project={root_query}"),
        &[],
        None,
    );
    assert_eq!(journal.status, 200);
    assert_eq!(journal.json(), json!([]));
    let stats = broken.request(
        "GET",
        &format!("/api/projects/journal/stats?project={root_query}&before={STATS_BEFORE}"),
        &[],
        None,
    );
    assert_eq!(stats.status, 200, "{}", stats.text());
    let body = stats.json();
    assert_eq!(body["total_calls"], 0);
    assert_eq!(body["window_end"], STATS_BEFORE);
    assert!(
        body.get("recording_since").is_none(),
        "recording_since must be omitted: {body}"
    );
}

// ── GET /api/projects/subprojects ────────────────────────────────────────

#[test]
fn subprojects_get_lists_repos_and_services_with_filtering_and_counts() {
    // Missing project db entirely → empty 200 payload.
    let empty = RunningDaemon::start();
    empty.wait_startup();
    let no_db = empty.request("GET", "/api/projects/subprojects", &[], None);
    assert_eq!(no_db.status, 200);
    assert_eq!(no_db.json(), json!({"repos": [], "services": []}));

    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, base| {
            let project_a = root.to_string_lossy().into_owned();
            let project_b = base.join("project-b").to_string_lossy().into_owned();
            let conn = seed_topology_db(data_dir);
            let alpha = insert_subproject(
                &conn,
                "alpha",
                "/fake/alpha",
                &project_a,
                Some("2026-01-02 03:04:05"),
            );
            insert_subproject(&conn, "beta", "/fake/beta", &project_a, None);
            insert_subproject(
                &conn,
                "gamma",
                "/fake/gamma",
                &project_b,
                Some("2026-02-03 04:05:06"),
            );

            insert_service(&conn, "alpha-svc", "/fake/alpha", None, None);
            insert_service(
                &conn,
                "alpha2-svc",
                "/fake/alpha",
                Some("graphql"),
                Some("core"),
            );
            let beta_svc =
                insert_service(&conn, "beta-svc", "/fake/beta", Some("http"), Some("web"));
            insert_service(&conn, "gamma-svc", "/fake/gamma", Some("grpc"), None);

            // alpha has 1 endpoint across 1 contract; beta has 2 endpoints.
            let alpha_svc_id: i64 = conn
                .query_row(
                    "SELECT id FROM services WHERE name = 'alpha-svc'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            insert_contract_with_endpoints(&conn, alpha_svc_id, &[("GET", "/a")]);
            insert_contract_with_endpoints(&conn, beta_svc, &[("GET", "/b"), ("POST", "/b")]);

            insert_client_call(&conn, alpha, Some(alpha), "/calls/a.ts", None);
            insert_client_call(&conn, alpha, None, "/calls/b.ts", None);
            insert_client_call(&conn, alpha, None, "/calls/c.ts", None);
        },
    );
    daemon.wait_startup();
    let project_a = daemon.root_str();
    let project_b = daemon.base.join("project-b").to_string_lossy().into_owned();
    let a_query = urlencode(&project_a);

    let response = daemon.request(
        "GET",
        &format!("/api/projects/subprojects?project={a_query}"),
        &[],
        None,
    );
    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    assert_eq!(
        body["repos"],
        json!([
            {
                "name": "alpha",
                "repoRoot": "/fake/alpha",
                "services": 2,
                "endpoints": 1,
                "clientCalls": 3,
                "lastSynced": "2026-01-02 03:04:05",
            },
            {
                "name": "beta",
                "repoRoot": "/fake/beta",
                "services": 1,
                "endpoints": 2,
                "clientCalls": 0,
                "lastSynced": null,
            },
        ])
    );
    // ORDER BY project_group NULLS LAST, name: core → web → NULL.
    assert_eq!(
        body["services"],
        json!([
            {
                "id": 2,
                "name": "alpha2-svc",
                "repoRoot": "/fake/alpha",
                "serviceType": "graphql",
                "projectGroup": "core",
                "endpointCount": 0,
            },
            {
                "id": 3,
                "name": "beta-svc",
                "repoRoot": "/fake/beta",
                "serviceType": "http",
                "projectGroup": "web",
                "endpointCount": 2,
            },
            {
                "id": 1,
                "name": "alpha-svc",
                "repoRoot": "/fake/alpha",
                "serviceType": null,
                "projectGroup": null,
                "endpointCount": 1,
            },
        ])
    );

    // Raw wire key order for repo/service objects.
    let raw = response.text();
    key_positions_ascending(
        &raw,
        &[
            "repos",
            "name",
            "repoRoot",
            "services",
            "endpoints",
            "clientCalls",
            "lastSynced",
        ],
    );

    // Unfiltered (or empty `project=`) lists every subproject and service.
    for target in [
        "/api/projects/subprojects".to_string(),
        "/api/projects/subprojects?project=".to_string(),
    ] {
        let all = daemon.request("GET", &target, &[], None).json();
        let repo_names: Vec<&str> = all["repos"]
            .as_array()
            .unwrap()
            .iter()
            .map(|repo| repo["name"].as_str().unwrap())
            .collect();
        assert_eq!(repo_names, vec!["alpha", "beta", "gamma"], "{target}");
        let service_names: Vec<&str> = all["services"]
            .as_array()
            .unwrap()
            .iter()
            .map(|svc| svc["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            service_names,
            vec!["alpha2-svc", "beta-svc", "alpha-svc", "gamma-svc"],
            "{target}"
        );
    }

    // Other project filter only returns gamma.
    let other = daemon
        .request(
            "GET",
            &format!(
                "/api/projects/subprojects?project={}",
                urlencode(&project_b)
            ),
            &[],
            None,
        )
        .json();
    assert_eq!(other["repos"].as_array().unwrap().len(), 1);
    assert_eq!(other["repos"][0]["name"], "gamma");
    assert_eq!(other["services"].as_array().unwrap().len(), 1);
    assert_eq!(other["services"][0]["name"], "gamma-svc");
}

// ── PATCH /api/projects/services ─────────────────────────────────────────

#[test]
fn patch_services_updates_group_and_matches_error_contract() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            let conn = seed_topology_db(data_dir);
            insert_service(&conn, "svc-a", "/fake/a", Some("http"), None);
        },
    );
    daemon.wait_startup();

    // Malformed JSON and JSON `null` → Invalid JSON body.
    for raw in [&b"not json"[..], &b"null"[..], &b""[..]] {
        let response = daemon.request(
            "PATCH",
            "/api/projects/services",
            &[("Content-Type", "application/json")],
            Some(raw),
        );
        assert_eq!(response.status, 400);
        assert_eq!(response.json(), json!({"error": "Invalid JSON body"}));
    }

    // Missing / null serviceId.
    for body in [json!({}), json!({"serviceId": null, "projectGroup": "x"})] {
        let response = daemon.request_json("PATCH", "/api/projects/services", &body);
        assert_eq!(response.status, 400);
        assert_eq!(response.json(), json!({"error": "serviceId is required"}));
    }

    // Unbindable values fail inside the store and map to Invalid JSON body.
    for body in [
        json!({"serviceId": true, "projectGroup": "x"}),
        json!({"serviceId": 1, "projectGroup": {"nested": true}}),
        json!({"serviceId": 1, "projectGroup": ["a"]}),
    ] {
        let response = daemon.request_json("PATCH", "/api/projects/services", &body);
        assert_eq!(response.status, 400, "{body}");
        assert_eq!(response.json(), json!({"error": "Invalid JSON body"}));
    }

    // Valid update persists; response is `{ "ok": true }`.
    let updated = daemon.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": 1, "projectGroup": "payments"}),
    );
    assert_eq!(updated.status, 200);
    assert_eq!(updated.text(), r#"{"ok":true}"#);
    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    let group: Option<String> = conn
        .query_row(
            "SELECT project_group FROM services WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(group.as_deref(), Some("payments"));

    let listed = daemon
        .request("GET", "/api/projects/subprojects", &[], None)
        .json();
    assert_eq!(listed["services"][0]["projectGroup"], "payments");

    // String ids bind through SQLite affinity just like better-sqlite3.
    let string_id = daemon.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": "1", "projectGroup": "text-id"}),
    );
    assert_eq!(string_id.status, 200);
    let group: Option<String> = conn
        .query_row(
            "SELECT project_group FROM services WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(group.as_deref(), Some("text-id"));

    // Omitted projectGroup and explicit null both clear the column.
    let omitted = daemon.request_json("PATCH", "/api/projects/services", &json!({"serviceId": 1}));
    assert_eq!(omitted.status, 200);
    assert_eq!(omitted.text(), r#"{"ok":true}"#);
    let group: Option<String> = conn
        .query_row(
            "SELECT project_group FROM services WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(group, None);

    daemon.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": 1, "projectGroup": "billing"}),
    );
    daemon.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": 1, "projectGroup": null}),
    );
    let group: Option<String> = conn
        .query_row(
            "SELECT project_group FROM services WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(group, None);

    // Unknown id still updates 0 rows and returns ok.
    let unknown = daemon.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": 999, "projectGroup": "x"}),
    );
    assert_eq!(unknown.status, 200);
    assert_eq!(unknown.text(), r#"{"ok":true}"#);

    // Opening when topology.db does not exist creates it (TS ensureGlobalDirs
    // + new TopologyStore).
    let fresh = RunningDaemon::start();
    fresh.wait_startup();
    let created = fresh.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": 7, "projectGroup": "payments"}),
    );
    assert_eq!(created.status, 200);
    assert_eq!(created.text(), r#"{"ok":true}"#);
    assert!(fresh.data_dir.join("topology.db").exists());
    let fresh_conn = Connection::open(fresh.data_dir.join("topology.db")).unwrap();
    assert_eq!(count(&fresh_conn, "SELECT COUNT(*) FROM services"), 0);
    assert_eq!(count(&fresh_conn, "SELECT COUNT(*) FROM subprojects"), 0);
}

// ── POST /api/projects/subprojects ───────────────────────────────────────

#[test]
fn post_subproject_validates_and_persists() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, base| {
            fs::create_dir_all(base.join("subrepo")).expect("create subrepo dir");
            fs::create_dir_all(base.join("project")).expect("create project dir");
            let conn = seed_topology_db(data_dir);
            let existing =
                insert_service(&conn, "existing-svc", "/fake/existing", Some("http"), None);
            insert_contract_with_endpoints(&conn, existing, &[("GET", "/existing")]);
        },
    );
    daemon.wait_startup();
    let repo = daemon.base.join("subrepo");
    let repo_str = repo.to_string_lossy().into_owned();
    let proj = daemon.base.join("project");
    let proj_str = proj.to_string_lossy().into_owned();

    // Malformed / null / missing fields.
    for raw in [&b"not json"[..], &b"null"[..]] {
        let response = daemon.request(
            "POST",
            "/api/projects/subprojects",
            &[("Content-Type", "application/json")],
            Some(raw),
        );
        assert_eq!(response.status, 400);
        assert_eq!(response.json(), json!({"error": "Invalid JSON body"}));
    }
    for body in [
        json!({}),
        json!({"repoPath": "", "project": proj_str}),
        json!({"repoPath": repo_str, "project": ""}),
        json!({"repoPath": repo_str, "project": null}),
    ] {
        let response = daemon.request_json("POST", "/api/projects/subprojects", &body);
        assert_eq!(response.status, 400, "{body}");
        assert_eq!(
            response.json(),
            json!({"error": "repoPath and project are required"})
        );
    }

    // Missing repo directory.
    let missing = daemon.base.join("definitely-missing");
    let missing_response = daemon.request_json(
        "POST",
        "/api/projects/subprojects",
        &json!({"repoPath": missing.to_string_lossy(), "project": proj_str}),
    );
    assert_eq!(missing_response.status, 400);
    assert_eq!(
        missing_response.json(),
        json!({"error": format!("Repository path does not exist: {}", missing.to_string_lossy())})
    );

    // Dangerous repo root.
    let dangerous_repo = daemon.request_json(
        "POST",
        "/api/projects/subprojects",
        &json!({"repoPath": "/", "project": proj_str}),
    );
    assert_eq!(dangerous_repo.status, 400);
    assert_eq!(
        dangerous_repo.json(),
        json!({
            "error": "Refusing to use \"/\" as a subproject repo root: filesystem root. \
                      Point it at a specific source directory, not a system or root path."
        })
    );

    // Dangerous project root.
    let dangerous_project = daemon.request_json(
        "POST",
        "/api/projects/subprojects",
        &json!({"repoPath": repo_str, "project": "/"}),
    );
    assert_eq!(dangerous_project.status, 400);
    assert_eq!(
        dangerous_project.json(),
        json!({
            "error": "Refusing to use \"/\" as a subproject project root: filesystem root. \
                      Point it at a specific source directory, not a system or root path."
        })
    );

    // Successful add persists the row. `services`/`clientCalls`/`linkedCalls`
    // stay 0 because service detection/client-call scanning are not ported;
    // `contracts`/`endpoints` are the real global topology counts.
    let response = daemon.request_json(
        "POST",
        "/api/projects/subprojects",
        &json!({"repoPath": repo_str, "project": proj_str}),
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        response.json(),
        json!({
            "repo": repo_str,
            "name": "subrepo",
            "services": 0,
            "contracts": 1,
            "endpoints": 1,
            "clientCalls": 0,
            "linkedCalls": 0,
        })
    );
    key_positions_ascending(
        &response.text(),
        &[
            "repo",
            "name",
            "services",
            "contracts",
            "endpoints",
            "clientCalls",
            "linkedCalls",
        ],
    );

    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM subprojects"), 1);
    let (name, repo_root, project_root, db_path, last_synced, added_at): (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        String,
    ) = conn
        .query_row(
            "SELECT name, repo_root, project_root, db_path, last_synced, added_at FROM subprojects",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(name, "subrepo");
    assert_eq!(repo_root, repo_str);
    assert_eq!(project_root, proj_str);
    let expected_db_path = trace_daemon::registry::db_path_for(&daemon.data_dir, &repo_str);
    assert_eq!(
        db_path,
        if expected_db_path.exists() {
            Some(expected_db_path.to_string_lossy().into_owned())
        } else {
            None
        }
    );
    assert!(last_synced.is_some(), "last_synced must be set");
    assert!(!added_at.is_empty());

    // Re-adding upserts the same (repo_root, project_root) row; a trailing
    // slash resolves to the same absolute root.
    let readded = daemon.request_json(
        "POST",
        "/api/projects/subprojects",
        &json!({"repoPath": format!("{repo_str}/"), "project": proj_str}),
    );
    assert_eq!(readded.status, 200, "{}", readded.text());
    assert_eq!(readded.json()["repo"], repo_str);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM subprojects"), 1);

    // The persisted row is visible through the list route.
    let listed = daemon
        .request(
            "GET",
            &format!("/api/projects/subprojects?project={}", urlencode(&proj_str)),
            &[],
            None,
        )
        .json();
    assert_eq!(listed["repos"].as_array().unwrap().len(), 1);
    assert_eq!(listed["repos"][0]["name"], "subrepo");
    assert_eq!(listed["repos"][0]["repoRoot"], repo_str);
    assert_eq!(listed["repos"][0]["services"], 0);
    assert_eq!(listed["repos"][0]["endpoints"], 0);
    assert_eq!(listed["repos"][0]["clientCalls"], 0);
    assert!(listed["repos"][0]["lastSynced"].is_string());
    assert_eq!(listed["services"], json!([]));
}

// ── DELETE /api/projects/subprojects ─────────────────────────────────────

#[test]
fn delete_subproject_errors_and_cascade_deletes_roots() {
    // No topology.db at all: name validation first, then 404 No subproject data.
    let empty = RunningDaemon::start();
    empty.wait_startup();
    for target in [
        "/api/projects/subprojects",
        "/api/projects/subprojects?name=",
    ] {
        let response = empty.request("DELETE", target, &[], None);
        assert_eq!(response.status, 400, "{target}");
        assert_eq!(
            response.json(),
            json!({"error": "name parameter is required"})
        );
    }
    let no_data = empty.request("DELETE", "/api/projects/subprojects?name=app", &[], None);
    assert_eq!(no_data.status, 404);
    assert_eq!(no_data.json(), json!({"error": "No subproject data"}));
    assert!(!empty.data_dir.join("topology.db").exists());

    // Seed app + other (project_root == repo_root so the TS manager.remove
    // path removes the row), with services, endpoints and cross-repo calls.
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            let conn = seed_topology_db(data_dir);
            let app = insert_subproject(&conn, "app", "/fake/app", "/fake/app", None);
            let other = insert_subproject(&conn, "other", "/fake/other", "/fake/other", None);
            let keeper = insert_subproject(&conn, "keeper", "/fake/keeper", "/fake/keeper", None);
            let app_svc = insert_service(&conn, "app-svc", "/fake/app", Some("http"), None);
            let other_svc = insert_service(&conn, "other-svc", "/fake/other", Some("http"), None);
            insert_contract_with_endpoints(&conn, app_svc, &[("GET", "/app")]);
            insert_contract_with_endpoints(&conn, other_svc, &[("GET", "/other")]);
            let app_endpoint: i64 = conn
                .query_row(
                    "SELECT id FROM api_endpoints WHERE path = '/app'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            let other_endpoint: i64 = conn
                .query_row(
                    "SELECT id FROM api_endpoints WHERE path = '/other'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            // callA: other → app (survives with both FKs detached).
            insert_client_call(&conn, other, Some(app), "/calls/a.ts", Some(app_endpoint));
            // callB: app → other (cascades with its source subproject).
            insert_client_call(&conn, app, Some(other), "/calls/b.ts", Some(other_endpoint));
            // callC: other → other (cascades when `other` is deleted later).
            insert_client_call(
                &conn,
                other,
                Some(other),
                "/calls/c.ts",
                Some(other_endpoint),
            );
            // callD: keeper → other (survives detach when `other` is deleted).
            insert_client_call(
                &conn,
                keeper,
                Some(other),
                "/calls/d.ts",
                Some(other_endpoint),
            );
        },
    );
    daemon.wait_startup();

    let deleted = daemon.request("DELETE", "/api/projects/subprojects?name=app", &[], None);
    assert_eq!(deleted.status, 200, "{}", deleted.text());
    assert_eq!(deleted.text(), r#"{"ok":true}"#);

    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    let repo_names: Vec<String> = conn
        .prepare("SELECT name FROM subprojects ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(repo_names, vec!["keeper", "other"]);
    let service_names: Vec<String> = conn
        .prepare("SELECT name FROM services ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(service_names, vec!["other-svc"]);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM api_contracts"), 1);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM api_endpoints"), 1);
    assert_eq!(
        conn.query_row("SELECT path FROM api_endpoints", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "/other"
    );

    let remaining_calls: Vec<(String, Option<i64>, Option<i64>)> = conn
        .prepare("SELECT file_path, target_repo_id, matched_endpoint_id FROM client_calls ORDER BY file_path")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        remaining_calls,
        vec![
            ("/calls/a.ts".to_string(), None, None),
            ("/calls/c.ts".to_string(), Some(2), Some(2)),
            ("/calls/d.ts".to_string(), Some(2), Some(2)),
        ]
    );

    // Second delete: the row is gone → 404 with the missing-name message.
    let again = daemon.request("DELETE", "/api/projects/subprojects?name=app", &[], None);
    assert_eq!(again.status, 404);
    assert_eq!(again.json(), json!({"error": "Subproject 'app' not found"}));

    // Deleting by repo_root (the same lookup accepts name or repo_root) also works.
    let by_root = daemon.request(
        "DELETE",
        "/api/projects/subprojects?name=/fake/other",
        &[],
        None,
    );
    assert_eq!(by_root.status, 200);
    assert_eq!(by_root.text(), r#"{"ok":true}"#);
    let remaining_repos: Vec<String> = conn
        .prepare("SELECT name FROM subprojects ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(remaining_repos, vec!["keeper"]);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM services"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM api_endpoints"), 0);
    // callA and callC cascaded with `other`; callD survives with detached FKs.
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM client_calls"), 1);
    let survivor: (String, Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT file_path, target_repo_id, matched_endpoint_id FROM client_calls",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(survivor, ("/calls/d.ts".to_string(), None, None));
}

/// Port-faithfulness note: TS `SubprojectManager.remove(name)` calls
/// `removeByRepoRoot(repo.repo_root)` WITHOUT a `projectRoot`, so candidates are
/// scoped to `project_root = repo_root`. A subproject registered for a separate
/// project root (`POST` with `project` != `repoPath`) has its services removed
/// but its `subprojects` row stays — the route still answers `{ "ok": true }`.
/// The Rust daemon mirrors that wire behavior.
#[test]
fn delete_subproject_matches_ts_scope_for_separate_project_root() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            let conn = seed_topology_db(data_dir);
            insert_subproject(&conn, "standalone", "/fake/standalone", "/fake/proj", None);
            insert_subproject(&conn, "keeper", "/fake/keeper", "/fake/keeper", None);
            insert_service(&conn, "standalone-svc", "/fake/standalone", None, None);
            insert_service(&conn, "keeper-svc", "/fake/keeper", None, None);
        },
    );
    daemon.wait_startup();
    let response = daemon.request(
        "DELETE",
        "/api/projects/subprojects?name=standalone",
        &[],
        None,
    );
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), r#"{"ok":true}"#);

    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    let repo_names: Vec<String> = conn
        .prepare("SELECT name FROM subprojects ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(repo_names, vec!["keeper", "standalone"]);
    let service_names: Vec<String> = conn
        .prepare("SELECT name FROM services ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(service_names, vec!["keeper-svc"]);
}

/// `getSubproject` probes `realpathSync` on a direct miss (TRA-2032), so a
/// symlink path resolves to the stored canonical repo root.
#[cfg(unix)]
#[test]
fn delete_subproject_resolves_symlink_alias() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, base| {
            let real_repo = base.join("real-repo");
            fs::create_dir_all(&real_repo).expect("create real repo dir");
            let real_canonical = fs::canonicalize(&real_repo)
                .expect("canonicalize real repo")
                .to_string_lossy()
                .into_owned();
            let link = base.join("link-repo");
            std::os::unix::fs::symlink(&real_repo, &link).expect("create symlink");
            let conn = seed_topology_db(data_dir);
            insert_subproject(&conn, "real-repo", &real_canonical, &real_canonical, None);
            let svc = insert_service(&conn, "real-repo-svc", &real_canonical, None, None);
            insert_contract_with_endpoints(&conn, svc, &[("GET", "/x")]);
        },
    );
    daemon.wait_startup();
    let link = daemon.base.join("link-repo");
    let target = format!(
        "/api/projects/subprojects?name={}",
        urlencode(&link.to_string_lossy())
    );
    let response = daemon.request("DELETE", &target, &[], None);
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.text(), r#"{"ok":true}"#);
    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM subprojects"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM services"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM api_endpoints"), 0);
}

// ── Legacy topology schema (preMigrate) ──────────────────────────────────

/// Port-faithfulness note: TS `TopologyStore` runs `preMigrate()` before
/// `TOPOLOGY_DDL` so legacy schemas cannot break the DDL (e.g. `CREATE INDEX
/// idx_subprojects_project` on a `subprojects` table without `project_root`).
/// Without the pre-migration step every route would treat the DB as
/// unopenable: GET reports empty, DELETE says "No subproject data", and
/// POST/PATCH return 500.
#[test]
fn legacy_topology_without_project_root_is_premigrated() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, base| {
            fs::create_dir_all(base.join("new-repo")).expect("create new repo dir");
            fs::create_dir_all(base.join("new-project")).expect("create new project dir");
            let conn = seed_legacy_topology_db(data_dir);
            conn.execute(
                "INSERT INTO federated_repos (id, name, repo_root, added_at)
                 VALUES (1, 'legacy', '/fake/legacy', '2025-01-01 00:00:00')",
                [],
            )
            .expect("seed federated repo");
            conn.execute(
                "INSERT INTO subprojects (id, name, repo_root, db_path, added_at)
                 VALUES (1, 'legacy', '/fake/legacy', '/fake/index.db', '2025-01-01 00:00:00')",
                [],
            )
            .expect("seed legacy subproject");
            conn.execute(
                "INSERT INTO client_calls (source_repo_id, file_path, call_type, url_pattern)
                 VALUES (1, '/fake/call.ts', 'fetch', '/x')",
                [],
            )
            .expect("seed legacy client call");
            insert_service(
                &conn,
                "legacy-svc",
                "/fake/legacy",
                Some("http"),
                Some("old"),
            );
        },
    );
    daemon.wait_startup();

    // GET opens the legacy DB and reports the preserved service instead of an
    // empty fallback.
    let listed = daemon.request("GET", "/api/projects/subprojects", &[], None);
    assert_eq!(listed.status, 200, "{}", listed.text());
    let body = listed.json();
    assert_eq!(body["repos"], json!([]), "{body}");
    assert_eq!(body["services"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["services"][0]["name"], "legacy-svc");
    assert_eq!(body["services"][0]["projectGroup"], "old");

    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    assert!(!table_present(&conn, "federated_repos"));
    assert!(has_column(&conn, "subprojects", "project_root"));
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM subprojects"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM client_calls"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM services"), 1);

    // DELETE resolves against the rebuilt table → not-found (not the
    // "No subproject data" fallback for an unopenable DB).
    let deleted = daemon.request("DELETE", "/api/projects/subprojects?name=legacy", &[], None);
    assert_eq!(deleted.status, 404);
    assert_eq!(
        deleted.json(),
        json!({"error": "Subproject 'legacy' not found"})
    );

    // PATCH works on the legacy-derived DB and persists the group.
    let patched = daemon.request_json(
        "PATCH",
        "/api/projects/services",
        &json!({"serviceId": 1, "projectGroup": "core"}),
    );
    assert_eq!(patched.status, 200, "{}", patched.text());
    assert_eq!(patched.text(), r#"{"ok":true}"#);
    let group: Option<String> = conn
        .query_row(
            "SELECT project_group FROM services WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(group.as_deref(), Some("core"));

    // POST persists a row into the rebuilt subprojects table.
    let repo = daemon.base.join("new-repo");
    let proj = daemon.base.join("new-project");
    let created = daemon.request_json(
        "POST",
        "/api/projects/subprojects",
        &json!({
            "repoPath": repo.to_string_lossy(),
            "project": proj.to_string_lossy(),
        }),
    );
    assert_eq!(created.status, 200, "{}", created.text());
    assert_eq!(created.json()["name"], "new-repo");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM subprojects"), 1);
}

/// A legacy `federated_repos` table is dropped and `client_calls` cleared even
/// when `subprojects` is already modern (kept intact).
#[test]
fn legacy_federated_repos_dropped_and_client_calls_cleared_keeping_subprojects() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            let conn = seed_topology_db(data_dir);
            conn.execute_batch(
                "CREATE TABLE federated_repos (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL,
                    repo_root TEXT NOT NULL,
                    added_at TEXT NOT NULL
                 );
                 INSERT INTO federated_repos (id, name, repo_root, added_at)
                 VALUES (1, 'old', '/fake/old', '2025-01-01 00:00:00');",
            )
            .expect("seed legacy federated_repos");
            let sub = insert_subproject(&conn, "modern", "/fake/modern", "/fake/modern", None);
            let svc = insert_service(&conn, "modern-svc", "/fake/modern", Some("http"), None);
            insert_contract_with_endpoints(&conn, svc, &[("GET", "/m")]);
            insert_client_call(&conn, sub, None, "/calls/modern.ts", None);
        },
    );
    daemon.wait_startup();

    let listed = daemon.request("GET", "/api/projects/subprojects", &[], None);
    assert_eq!(listed.status, 200, "{}", listed.text());
    let body = listed.json();
    assert_eq!(body["repos"][0]["name"], "modern", "{body}");
    assert_eq!(body["repos"][0]["clientCalls"], 0);
    assert_eq!(body["services"][0]["name"], "modern-svc");

    let conn = Connection::open(daemon.data_dir.join("topology.db")).unwrap();
    assert!(!table_present(&conn, "federated_repos"));
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM client_calls"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM subprojects"), 1);
}
