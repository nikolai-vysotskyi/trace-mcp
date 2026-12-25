// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for the resident-project runtime ported from the TS
//! daemon: filesystem watcher incremental reindex, eager-load cap, LRU idle
//! unload + lazy reload, pin exemptions, status sentinels, `/debug/memory`,
//! queued reindex-file retry and idle-exit/heap-pressure self-shutdown.

mod common;

use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use common::*;
use trace_daemon::idle;
use trace_daemon::{Daemon, DaemonConfig};
use trace_testkit::TempDir;

fn mcp_init(daemon: &RunningDaemon, root: &str, client_name: &str) -> String {
    let target = format!("/mcp?project={}", urlencode(root));
    let (resp, session_id) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        client_name,
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "mcp initialize: {}", resp.text());
    session_id.expect("mcp session id")
}

fn mcp_call(daemon: &RunningDaemon, session: &str, name: &str, arguments: Value) -> Value {
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("mcp-session-id", session), ("Accept", "application/json")],
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
    );
    assert_eq!(resp.status, 200, "tools/call: {}", resp.text());
    resp.json()
}

fn mcp_search(daemon: &RunningDaemon, session: &str, query: &str) -> Value {
    let body = mcp_call(
        daemon,
        session,
        "search",
        json!({"query": query, "limit": 5}),
    );
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("search content text missing: {body}"));
    serde_json::from_str(text).expect("search payload json")
}

fn search_has_symbol(payload: &Value, name: &str) -> bool {
    payload["items"]
        .as_array()
        .map(|items| items.iter().any(|item| item["name"] == name))
        .unwrap_or(false)
}

fn listener_closed(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_err()
}

#[test]
fn watcher_reindexes_changed_file_and_prunes_deleted_file() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.watch_poll_interval_ms = 30;
            cfg.watch_debounce_ms = 50;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    // Let the watcher capture its initial snapshot before touching files.
    std::thread::sleep(Duration::from_millis(150));
    let session = mcp_init(&daemon, &root, "watcher-client");

    let app = daemon.root.join("src/app.ts");
    let original = fs::read_to_string(&app).unwrap();
    fs::write(
        &app,
        format!("{original}\nexport function freshSymbol(): string {{\n  return 'fresh';\n}}\n"),
    )
    .unwrap();

    wait_until(Duration::from_secs(6), || {
        search_has_symbol(&mcp_search(&daemon, &session, "freshSymbol"), "freshSymbol")
    });

    fs::remove_file(&app).unwrap();
    wait_until(Duration::from_secs(6), || {
        let payload = mcp_search(&daemon, &session, "freshSymbol");
        payload["items"]
            .as_array()
            .map(|items| items.is_empty())
            .unwrap_or(true)
    });
}

#[test]
fn lru_cap_unloads_oldest_resident_project_emits_event_and_lazy_reloads() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.eager_load_projects = 1;
            cfg.project_idle_unload_minutes = 0;
            cfg.idle_sweep_interval = Duration::from_millis(80);
            cfg.maintenance_tick = Duration::from_millis(15);
            cfg.watch_enabled = false;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let second = daemon.second_str();

    let mut events = SseClient::connect(daemon.addr, "/api/events", &[]);
    events.wait_comment(Duration::from_secs(1), "ping");

    daemon.register_ready(&root);
    daemon.register_ready(&second);

    // Cap 1 → the older root (first registered) is unloaded via LRU.
    wait_until(Duration::from_secs(6), || {
        let health = daemon.health();
        let projects = health["projects"].as_array().cloned().unwrap_or_default();
        let root_row = projects.iter().find(|p| p["root"] == root);
        let second_row = projects.iter().find(|p| p["root"] == second);
        root_row
            .map(|row| row["status"] == "unloaded" && row["resident"] == false)
            .unwrap_or(false)
            && second_row
                .map(|row| row["status"] == "ready" && row["resident"] == true)
                .unwrap_or(false)
    });
    let unloaded_event = events.wait_event(Duration::from_secs(3), |event| {
        event["type"] == "project_status"
            && event["project"] == root
            && event["status"] == "unloaded"
    });
    assert_eq!(unloaded_event["project"], root);

    // Registry row survives and /api/projects reports it non-resident/ready.
    let listed = daemon.request("GET", "/api/projects", &[], None).json();
    let entry = listed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["root"] == root)
        .expect("unloaded project stays registered")
        .clone();
    assert_eq!(entry["resident"], false);
    assert_eq!(entry["status"], "ready");

    // Next request lazily reloads it (503 Retry-After 5) → ready again.
    let reload = daemon.request_json(
        "POST",
        &project_query("/api/projects/reindex", &root),
        &json!({}),
    );
    assert_eq!(reload.status, 503, "{}", reload.text());
    assert_eq!(reload.header("retry-after"), Some("5"));
    daemon.wait_project_ready(&root);
}

#[test]
fn pinned_project_is_exempt_from_lru_unload() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.eager_load_projects = 1;
            cfg.project_idle_unload_minutes = 0;
            cfg.idle_sweep_interval = Duration::from_millis(80);
            cfg.maintenance_tick = Duration::from_millis(15);
            cfg.watch_enabled = false;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let second = daemon.second_str();

    daemon.register_ready(&root);
    let session = mcp_init(&daemon, &root, "pinned-client");

    daemon.register_ready(&second);
    // Root is pinned by the live MCP session, so the evictable second project
    // is unloaded instead even though root is older.
    wait_until(Duration::from_secs(6), || {
        let health = daemon.health();
        let projects = health["projects"].as_array().cloned().unwrap_or_default();
        let root_row = projects.iter().find(|p| p["root"] == root);
        let second_row = projects.iter().find(|p| p["root"] == second);
        root_row
            .map(|row| row["status"] == "ready" && row["resident"] == true)
            .unwrap_or(false)
            && second_row
                .map(|row| row["status"] == "unloaded" && row["resident"] == false)
                .unwrap_or(false)
    });

    // End the session → root unpins but remains under the cap.
    let closed = daemon.request("DELETE", "/mcp", &[("mcp-session-id", &session)], None);
    assert_eq!(closed.status, 200, "{}", closed.text());
    std::thread::sleep(Duration::from_millis(200));
    let health = daemon.health();
    let row = health["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["root"] == root)
        .cloned()
        .unwrap();
    assert_eq!(row["status"], "ready");
    assert_eq!(row["resident"], true);
}

#[test]
fn eager_load_cap_defers_excess_projects_until_first_request() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.eager_load_projects = 1;
            cfg.watch_enabled = false;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |data_dir, root, base| {
            let second = base.join("second");
            let third = base.join("third");
            copy_fixture("daemon/repo", &third);
            write_registry(data_dir, &[root, &second, &third]);
        },
    );
    daemon.wait_startup();
    let health = daemon.health();
    let projects = health["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 3);
    let resident: Vec<&Value> = projects.iter().filter(|p| p["resident"] == true).collect();
    let deferred: Vec<&Value> = projects.iter().filter(|p| p["resident"] == false).collect();
    assert_eq!(resident.len(), 1, "cap 1 keeps one resident: {health}");
    assert_eq!(resident[0]["status"], "ready");
    assert_eq!(deferred.len(), 2);
    assert!(deferred.iter().all(|p| p["status"] == "unloaded"));

    // A deferred project loads lazily on its first request.
    let target = deferred[0]["root"].as_str().unwrap().to_string();
    let reload = daemon.request_json(
        "POST",
        &project_query("/api/projects/reindex", &target),
        &json!({}),
    );
    assert_eq!(reload.status, 503, "{}", reload.text());
    assert_eq!(reload.header("retry-after"), Some("5"));
    daemon.wait_project_ready(&target);
}

#[test]
fn debug_memory_sentinel_and_project_delete_cleanup() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.watch_enabled = false;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    // /debug/memory contract shape.
    let report = daemon.request("GET", "/debug/memory", &[], None).json();
    assert!(report["process"]["rss"].is_u64());
    assert!(report["process"]["footprint"].is_u64());
    assert!(report["process"]["heapUsed"].is_u64());
    assert!(report["heap"]["used"].is_u64());
    assert_eq!(report["heap"]["limit"], 4096u64 * 1024 * 1024);
    assert!(report["heap"]["usedRatio"].is_number());
    assert!(report["uptime_seconds"].is_number());
    assert_eq!(report["caches"]["registered_projects"], 1);
    assert!(report["sessions_top"].is_array());
    let loaded = report["loaded_projects"].as_array().unwrap();
    assert!(loaded
        .iter()
        .any(|p| p["root"] == root && p["status"] == "ready"));

    // Heartbeat sentinel written under <data_dir>/status.
    let sentinel_path = daemon.data_dir.join("status").join(format!(
        "trace-mcp-status-{}.json",
        idle::sentinel_hash(&root)
    ));
    wait_until(Duration::from_secs(2), || sentinel_path.is_file());
    let sentinel: Value = serde_json::from_slice(&fs::read(&sentinel_path).unwrap()).unwrap();
    assert_eq!(sentinel["schema"], 2);
    assert_eq!(sentinel["transport"], "http");
    assert_eq!(sentinel["pid"], std::process::id());
    assert_eq!(sentinel["tool_calls_total"], 0);

    // A tools/call increments the counter, flushed on the active cadence.
    let session = mcp_init(&daemon, &root, "sentinel-client");
    mcp_search(&daemon, &session, "Greeter");
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let current: Value = serde_json::from_slice(&fs::read(&sentinel_path).unwrap()).unwrap();
        if current["tool_calls_total"] == 1 {
            assert_eq!(current["mcp_sessions_active"], 1);
            assert!(current["last_successful_tool_call_at"].is_string());
            assert_eq!(current["tool_calls_failed"], 0);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "sentinel tool_calls_total never flushed: {current}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Removing the project deletes its sentinel files and health row.
    let removed = daemon.request("DELETE", &project_query("/api/projects", &root), &[], None);
    assert_eq!(removed.status, 200, "{}", removed.text());
    assert!(!sentinel_path.exists());
    assert!(!daemon
        .data_dir
        .join("status")
        .join(format!("trace-mcp-alive-{}", idle::sentinel_hash(&root)))
        .exists());
    let health = daemon.health();
    assert!(health["projects"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["root"] != root));
}

#[test]
fn queued_reindex_file_retries_lock_and_indexes_changed_path() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.watch_enabled = false;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let session = mcp_init(&daemon, &root, "queued-client");

    let locks_dir = daemon.data_dir.join("locks");
    let lock_name = format!("{}-reindex", trace_core::project_hash(&root));
    let held = trace_daemon::locks::acquire_lock(&locks_dir, &lock_name, "external-hold").unwrap();

    let app = daemon.root.join("src/app.ts");
    let original = fs::read_to_string(&app).unwrap();
    fs::write(
        &app,
        format!("{original}\nexport function queuedSymbol(): string {{ return 'q'; }}\n"),
    )
    .unwrap();

    // Deduplicated queue accepts all three requests as 202 queued.
    for _ in 0..3 {
        let queued = daemon.request_json(
            "POST",
            "/api/projects/reindex-file",
            &json!({"project": root, "path": "src/app.ts"}),
        );
        assert_eq!(queued.status, 202, "{}", queued.text());
        assert_eq!(
            queued.json(),
            json!({"status": "queued", "path": "src/app.ts"})
        );
    }

    // While the lock is held the batch waits with backoff (no index yet).
    std::thread::sleep(Duration::from_millis(400));
    assert!(!search_has_symbol(
        &mcp_search(&daemon, &session, "queuedSymbol"),
        "queuedSymbol"
    ));

    drop(held);
    wait_until(Duration::from_secs(6), || {
        search_has_symbol(
            &mcp_search(&daemon, &session, "queuedSymbol"),
            "queuedSymbol",
        )
    });
}

#[test]
fn idle_exit_waits_for_clients_then_shuts_down() {
    let tmp = TempDir::from_fixture("idle-exit", "daemon/repo");
    let base = tmp.db_path().parent().expect("temp base").to_path_buf();
    let data_dir = base.join("data");
    let root = tmp.path().to_string_lossy().into_owned();
    let mut cfg = DaemonConfig::new(&data_dir);
    cfg.allow_test_roots = true;
    cfg.port = 0;
    cfg.add_cwd_project = false;
    cfg.watch_enabled = false;
    cfg.idle_exit_timeout = Duration::from_millis(200);
    cfg.idle_sweep_interval = Duration::ZERO;
    cfg.vitals_interval = Duration::ZERO;
    cfg.heap_guard_interval = Duration::ZERO;
    cfg.maintenance_tick = Duration::from_millis(15);
    let daemon = Daemon::start(cfg).expect("start daemon");
    let addr = daemon.local_addr();
    let token = daemon_token(&data_dir);

    wait_until(Duration::from_secs(3), || {
        request(addr, "GET", "/health", &[], None).status == 200
    });
    // A registered client keeps the daemon busy past the idle timeout.
    let body = serde_json::to_vec(&json!({
        "id": "idle-client",
        "project": root,
        "transport": "http",
    }))
    .unwrap();
    let registered = request(
        addr,
        "POST",
        "/api/clients",
        &[
            ("Content-Type", "application/json"),
            ("X-Trace-Token", token.as_str()),
        ],
        Some(&body),
    );
    assert_eq!(registered.status, 201);
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(request(addr, "GET", "/health", &[], None).status, 200);

    // Unregistering the last client lets the idle timer fire.
    let removed = request(
        addr,
        "DELETE",
        "/api/clients?id=idle-client",
        &[("X-Trace-Token", token.as_str())],
        None,
    );
    assert_eq!(removed.status, 200);
    wait_until(Duration::from_secs(3), || listener_closed(addr));
    daemon.shutdown("test-cleanup");
}

#[test]
fn vanishing_root_unloads_project_via_watcher_rescan() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.watch_poll_interval_ms = 30;
            cfg.watch_debounce_ms = 40;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let mut events = SseClient::connect(daemon.addr, "/api/events", &[]);
    events.wait_comment(Duration::from_secs(1), "ping");
    daemon.register_ready(&root);
    // Let the watcher capture its baseline before removing the whole root.
    std::thread::sleep(Duration::from_millis(150));

    fs::remove_dir_all(&daemon.root).unwrap();

    // The missing root must not be treated as an empty tick: the watcher
    // triggers the reconcile/unload path, emits an error+unloaded status,
    // and the project stays registered as non-resident.
    wait_until(Duration::from_secs(6), || {
        let health = daemon.health();
        health["projects"]
            .as_array()
            .map(|projects| {
                projects.iter().any(|p| {
                    p["root"] == root && p["status"] == "unloaded" && p["resident"] == false
                })
            })
            .unwrap_or(false)
    });
    let event = events.wait_event(Duration::from_secs(3), |event| {
        event["type"] == "project_status"
            && event["project"] == root
            && event["status"] == "unloaded"
    });
    assert_eq!(event["project"], root);
}

#[test]
fn idle_exit_rearms_after_unpoked_sse_subscriber_disconnects() {
    let tmp = TempDir::from_fixture("idle-sse", "daemon/repo");
    let base = tmp.db_path().parent().expect("temp base").to_path_buf();
    let data_dir = base.join("data");
    let mut cfg = DaemonConfig::new(&data_dir);
    cfg.allow_test_roots = true;
    cfg.port = 0;
    cfg.add_cwd_project = false;
    cfg.watch_enabled = false;
    cfg.status_sentinels = false;
    cfg.idle_exit_timeout = Duration::from_millis(250);
    cfg.idle_sweep_interval = Duration::ZERO;
    cfg.vitals_interval = Duration::ZERO;
    cfg.heap_guard_interval = Duration::ZERO;
    cfg.maintenance_tick = Duration::from_millis(15);
    cfg.sse_ping_interval = Duration::from_millis(40);
    let daemon = Daemon::start(cfg).expect("start daemon");
    let addr = daemon.local_addr();
    wait_until(Duration::from_secs(3), || {
        request(addr, "GET", "/health", &[], None).status == 200
    });

    // An SSE subscriber keeps the daemon busy without poking activity.
    let mut sse = SseClient::connect(addr, "/api/events", &[]);
    sse.wait_comment(Duration::from_secs(1), "ping");
    // Stay connected well past the idle timeout: any armed deadline must clear.
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(request(addr, "GET", "/health", &[], None).status, 200);

    drop(sse);
    // After the last subscriber leaves, the daemon must stay up for the full
    // idle timeout rather than firing a stale deadline on the next tick.
    std::thread::sleep(Duration::from_millis(90));
    assert!(
        TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok(),
        "daemon exited immediately after an unpoked SSE subscriber left"
    );
    // ...and still self-exit once the idle timeout actually elapses.
    wait_until(Duration::from_secs(3), || listener_closed(addr));
    daemon.shutdown("test-cleanup");
}

#[test]
fn heap_guard_requests_restart_above_override_threshold() {
    let tmp = TempDir::from_fixture("heap-guard", "daemon/repo");
    let base = tmp.db_path().parent().expect("temp base").to_path_buf();
    let data_dir = base.join("data");
    let mut cfg = DaemonConfig::new(&data_dir);
    cfg.allow_test_roots = true;
    cfg.port = 0;
    cfg.add_cwd_project = false;
    cfg.watch_enabled = false;
    cfg.status_sentinels = false;
    cfg.idle_exit_timeout = Duration::ZERO;
    cfg.idle_sweep_interval = Duration::ZERO;
    cfg.vitals_interval = Duration::ZERO;
    cfg.heap_guard_enabled = true;
    cfg.heap_guard_interval = Duration::from_millis(25);
    cfg.heap_guard_startup_grace = Duration::ZERO;
    cfg.heap_warn_mb = 1;
    cfg.heap_restart_mb = 2;
    cfg.maintenance_tick = Duration::from_millis(10);
    let daemon = Daemon::start(cfg).expect("start daemon");
    let addr = daemon.local_addr();
    // Process RSS is well above 2 MB → the guard requests graceful shutdown.
    wait_until(Duration::from_secs(3), || listener_closed(addr));
    daemon.shutdown("test-cleanup");
}
