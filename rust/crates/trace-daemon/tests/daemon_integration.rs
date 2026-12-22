// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for `trace-daemon` (WP-I): real HTTP/SSE round trips
//! against an in-process daemon bound on an ephemeral loopback port, isolated
//! in per-test temp dirs with copied fixtures.

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use common::*;
use trace_daemon::{Daemon, DaemonConfig};
use trace_testkit::TempDir;

/// Seed `<data_dir>/registry.json` with explicit `(root, dbPath)` pairs.
fn seed_registry(data_dir: &Path, entries: &[(&str, &str)]) {
    fs::create_dir_all(data_dir).unwrap();
    let mut projects = serde_json::Map::new();
    for (root, db_path) in entries {
        projects.insert(
            (*root).to_string(),
            json!({
                "name": trace_core::project_name(root),
                "root": root,
                "dbPath": db_path,
                "lastIndexed": null,
                "addedAt": "2026-01-01T00:00:00.000Z",
            }),
        );
    }
    fs::write(
        data_dir.join("registry.json"),
        serde_json::to_string_pretty(&json!({"version": 1, "projects": projects})).unwrap(),
    )
    .unwrap();
}

#[test]
fn health_startup_phase_cors_preflight_and_404() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.bootstrap_delay = Some(Duration::from_millis(250)),
        |data_dir, root, _base| write_registry(data_dir, &[root]),
    );

    // Listener answers immediately while bootstrap is delayed.
    let health = daemon.health();
    assert_eq!(health["status"], "starting");
    assert_eq!(health["transport"], "http");
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(health["phase"], "startup_index");
    assert_eq!(health["progress"]["projectsTotal"], 1);
    assert_eq!(health["progress"]["projectsReady"], 0);
    assert!(health["uptime"].is_u64());
    assert!(health["pid"].is_u64());
    let projects = health["projects"].as_array().unwrap();
    let entry = projects
        .iter()
        .find(|p| p["root"] == daemon.root_str())
        .expect("registered project listed while starting");
    assert_eq!(entry["status"], "unloaded");
    assert_eq!(entry["resident"], false);

    // CORS headers on every response.
    let raw_health = daemon.request("GET", "/health", &[], None);
    assert_eq!(raw_health.status, 200);
    assert_eq!(raw_health.header("access-control-allow-origin"), Some("*"));
    assert_eq!(
        raw_health.header("access-control-expose-headers"),
        Some("X-Graph-Nodes, X-Graph-Edges, X-Graph-Communities")
    );
    assert_eq!(raw_health.content_type(), "application/json");

    // OPTIONS preflight matches TS allow-methods/allow-headers.
    let preflight = daemon.request("OPTIONS", "/mcp", &[], None);
    assert_eq!(preflight.status, 204);
    assert_eq!(
        preflight.header("access-control-allow-methods"),
        Some("GET, POST, DELETE, OPTIONS")
    );
    assert_eq!(
        preflight.header("access-control-allow-headers"),
        Some("Content-Type")
    );
    assert_eq!(preflight.header("access-control-allow-origin"), Some("*"));

    // Unmatched route → empty 404 with CORS.
    let missing = daemon.request("GET", "/api/not-a-route", &[], None);
    assert_eq!(missing.status, 404);
    assert!(missing.body.is_empty());
    assert_eq!(missing.header("access-control-allow-origin"), Some("*"));

    // Bootstrap completes: status flips to ok, project ready/resident.
    daemon.wait_startup();
    daemon.wait_project_ready(&daemon.root_str());
    let health = daemon.health();
    assert_eq!(health["status"], "ok");
    assert!(health.get("phase").is_none());
    assert!(health.get("progress").is_none());
    let entry = health["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["root"] == daemon.root_str())
        .unwrap()
        .clone();
    assert_eq!(entry["status"], "ready");
    assert_eq!(entry["resident"], true);

    // /api/projects reports index-readiness with the shared resident flag.
    let projects = daemon.request("GET", "/api/projects", &[], None).json();
    let list = projects["projects"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["root"], daemon.root_str());
    assert_eq!(list[0]["status"], "ready");
    assert_eq!(list[0]["resident"], true);

    // Root vanished on disk → /health overlays status "missing".
    fs::remove_dir_all(&daemon.root).unwrap();
    let health = daemon.health();
    let entry = health["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["root"] == daemon.root_str())
        .unwrap()
        .clone();
    assert_eq!(entry["status"], "missing");
    assert_eq!(entry["resident"], true);
}

#[test]
fn project_workflow_registry_persistence_reindex_and_delete() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let projects = daemon.request("GET", "/api/projects", &[], None).json();
    assert_eq!(projects["projects"].as_array().unwrap().len(), 0);

    // Validation errors.
    let missing_root = daemon.request_json("POST", "/api/projects", &json!({}));
    assert_eq!(missing_root.status, 400);
    assert_eq!(missing_root.json()["error"], "Invalid or missing root path");
    let nonexistent = daemon.register("/definitely/not/here");
    assert_eq!(nonexistent.status, 400);
    assert_eq!(nonexistent.json()["error"], "Invalid or missing root path");
    let dangerous = daemon.register("/");
    assert_eq!(dangerous.status, 400);
    let dangerous_error = dangerous.json()["error"].as_str().unwrap().to_string();
    assert!(
        dangerous_error.contains("Refusing to register"),
        "{dangerous_error}"
    );
    assert!(
        dangerous_error.contains("filesystem root"),
        "{dangerous_error}"
    );
    assert!(!daemon.data_dir.join("registry.json").exists());

    // Register the fixture project.
    let root = daemon.root_str();
    let added = daemon.register(&root);
    assert_eq!(added.status, 201, "{}", added.text());
    assert_eq!(added.json(), json!({"status": "added", "project": root}));
    daemon.wait_project_ready(&root);

    // Registry persisted with the TS entry schema.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert_eq!(registry["version"], 1);
    let entry = &registry["projects"][&root];
    assert_eq!(entry["name"], "repo");
    assert_eq!(entry["root"], root);
    let db_path = PathBuf::from(entry["dbPath"].as_str().unwrap());
    assert_eq!(
        db_path,
        trace_daemon::registry::db_path_for(&daemon.data_dir, &root)
    );
    assert!(db_path.is_file());
    assert!(trace_daemon::parse_iso8601_ms(entry["lastIndexed"].as_str().unwrap()).is_some());
    assert!(trace_daemon::parse_iso8601_ms(entry["addedAt"].as_str().unwrap()).is_some());

    // /api/projects shows ready/resident.
    let projects = daemon.request("GET", "/api/projects", &[], None).json();
    let list = projects["projects"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["status"], "ready");
    assert_eq!(list[0]["resident"], true);

    // Subdirectory registration routes to the parent project.
    let sub = format!("{root}/src");
    let parent = daemon.register(&sub);
    assert_eq!(parent.status, 200);
    assert_eq!(
        parent.json(),
        json!({"status": "using_parent", "project": root, "requested": sub})
    );

    // Reindex validation + accept.
    let missing_q = daemon.request("POST", "/api/projects/reindex", &[], None);
    assert_eq!(missing_q.status, 400);
    assert_eq!(missing_q.json()["error"], "Missing ?project= query param");
    let unknown = daemon.request(
        "POST",
        &project_query("/api/projects/reindex", "/no/such/project"),
        &[],
        None,
    );
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.json()["reason"], "not_registered");
    assert!(unknown.json()["error"]
        .as_str()
        .unwrap()
        .contains("isn't registered"));

    let before_last_indexed = entry["lastIndexed"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(10));
    let reindex = daemon.request(
        "POST",
        &project_query("/api/projects/reindex", &root),
        &[],
        None,
    );
    assert_eq!(reindex.status, 202);
    assert_eq!(
        reindex.json(),
        json!({"status": "reindex_started", "project": root})
    );
    wait_until(Duration::from_secs(5), || {
        let reg: Value = serde_json::from_str(
            &fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap(),
        )
        .unwrap();
        reg["projects"][&root]["lastIndexed"].as_str() != Some(before_last_indexed.as_str())
    });

    // Seed per-connection session/task-cache DBs to verify artifact cleanup.
    let db_file_name = db_path.file_name().unwrap().to_str().unwrap().to_string();
    let stem = db_file_name.strip_suffix(".db").unwrap();
    let (name, hash) = stem.rsplit_once('-').expect("dbPath <name>-<hash>.db");
    let index_dir = daemon.data_dir.join("index");
    let session_db = index_dir.join(format!("{name}-{hash}-session-test123.db"));
    fs::write(&session_db, b"session-cache").unwrap();
    fs::write(
        index_dir.join(format!("{name}-{hash}-session-test123.db-wal")),
        b"wal",
    )
    .unwrap();
    let task_cache = index_dir.join(format!("daemon-task-cache-xyz-{hash}.db"));
    fs::write(&task_cache, b"task-cache").unwrap();

    // DELETE requires ?project=.
    let delete_missing = daemon.request("DELETE", "/api/projects", &[], None);
    assert_eq!(delete_missing.status, 400);
    assert_eq!(
        delete_missing.json()["error"],
        "Missing ?project= query param"
    );

    // DELETE removes the project, DB family and per-connection caches.
    let removed = daemon.request("DELETE", &project_query("/api/projects", &root), &[], None);
    assert_eq!(removed.status, 200, "{}", removed.text());
    let body = removed.json();
    assert_eq!(body["status"], "removed");
    assert_eq!(body["project"], root);
    assert!(body["deletedFiles"].as_u64().unwrap() >= 4, "{body}");
    assert_eq!(body["keptFiles"], 0);
    assert_eq!(body["kept"], json!([]));
    assert!(body["freedBytes"].as_u64().unwrap() > 0);
    assert_eq!(body["topology"], json!({"subprojects": 0, "services": 0}));
    assert_eq!(
        body["decisions"],
        json!({"decisions": 0, "chunks": 0, "clusters": 0, "memos": 0})
    );
    assert_eq!(body["failures"], json!([]));
    assert_eq!(body["watcherUnsubscribed"], true);
    assert!(!db_path.exists());
    assert!(!session_db.exists());
    assert!(!task_cache.exists());
    assert!(!trace_daemon::locks::holders_dir(&db_path).exists());

    // Registry + listings are clean.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert_eq!(registry["projects"], json!({}));
    let projects = daemon.request("GET", "/api/projects", &[], None).json();
    assert!(projects["projects"].as_array().unwrap().is_empty());
    let health = daemon.health();
    assert!(health["projects"].as_array().unwrap().is_empty());
}

#[test]
fn delete_keeps_db_while_another_root_holds_it() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    let db_path = PathBuf::from(registry["projects"][&root]["dbPath"].as_str().unwrap());
    assert!(db_path.is_file());

    // A sibling root currently holds the same DB.
    let other_root = daemon.base.join("other-holder");
    fs::create_dir_all(&other_root).unwrap();
    let other_str = other_root.to_string_lossy().into_owned();
    let _holder = trace_daemon::locks::announce_db_holder(&db_path, &other_str).unwrap();

    let removed = daemon.request("DELETE", &project_query("/api/projects", &root), &[], None);
    assert_eq!(removed.status, 200, "{}", removed.text());
    let body = removed.json();
    assert_eq!(body["status"], "removed");
    assert!(body["keptFiles"].as_u64().unwrap() >= 1, "{body}");
    let kept: Vec<&str> = body["kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        kept.contains(&db_path.to_string_lossy().as_ref()),
        "{kept:?}"
    );
    assert_eq!(body["deletedFiles"], 0);
    assert_eq!(body["freedBytes"], 0);
    assert!(db_path.is_file(), "held DB must survive project deletion");
    // The registry row is removed even though the DB stays.
    let projects = daemon.request("GET", "/api/projects", &[], None).json();
    assert!(projects["projects"].as_array().unwrap().is_empty());
}

#[test]
fn rest_lazy_loading_returns_503_with_retry_after() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.bootstrap_delay = Some(Duration::from_millis(400)),
        |data_dir, root, _base| write_registry(data_dir, &[root]),
    );
    let root = daemon.root_str();
    let response = daemon.request(
        "POST",
        &project_query("/api/projects/reindex", &root),
        &[],
        None,
    );
    assert_eq!(response.status, 503, "{}", response.text());
    assert_eq!(response.header("retry-after"), Some("5"));
    let body = response.json();
    assert_eq!(body["reason"], "loading");
    assert!(body["error"].as_str().unwrap().contains("Loading"));

    // The lazy reload + bootstrap converge on the same resident project.
    daemon.wait_startup();
    daemon.wait_project_ready(&root);
}

#[test]
fn mcp_http_sse_tools_sessions_and_limits() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let target = project_query("/mcp", &root);

    // initialize over Accept: application/json, text/event-stream → SSE frame.
    let (init, session_id) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json, text/event-stream")],
        "daemon-test",
        "2024-11-05",
    );
    assert_eq!(init.status, 200, "{}", init.text());
    assert_eq!(init.content_type(), "text/event-stream");
    assert!(init.text().starts_with("event: message\n"));
    let session_id = session_id.expect("mcp-session-id header on initialize");
    assert_eq!(session_id.len(), 36);
    let frames = parse_sse_json(&init.text());
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["id"], 1);
    assert_eq!(frames[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(frames[0]["result"]["serverInfo"]["name"], "trace");
    assert_eq!(
        frames[0]["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert!(frames[0]["result"]["capabilities"]["tools"].is_object());

    // HTTP sessions appear in /api/clients as transport "http".
    let clients = daemon.clients();
    let http_client = clients
        .iter()
        .find(|c| c["project"] == root && c["transport"] == "http")
        .expect("tracked HTTP client");
    let http_client_id = http_client["id"].as_str().unwrap().to_string();
    assert!(trace_daemon::parse_iso8601_ms(http_client["connectedAt"].as_str().unwrap()).is_some());
    assert!(trace_daemon::parse_iso8601_ms(http_client["lastSeen"].as_str().unwrap()).is_some());

    // notifications/initialized → 202 with empty body.
    let note = daemon.request_json_with_headers(
        "POST",
        &target,
        &[
            ("mcp-session-id", session_id.as_str()),
            ("Accept", "application/json, text/event-stream"),
        ],
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}),
    );
    assert_eq!(note.status, 202);
    assert!(note.body.is_empty());

    // tools/list over SSE.
    let list_resp = daemon.request_json_with_headers(
        "POST",
        &target,
        &[
            ("mcp-session-id", session_id.as_str()),
            ("Accept", "application/json, text/event-stream"),
        ],
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(list_resp.status, 200);
    let frames = parse_sse_json(&list_resp.text());
    assert_eq!(frames.len(), 1);
    let names: Vec<&str> = frames[0]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"get_outline"));
    assert!(names.contains(&"get_symbol"));
    assert!(names.contains(&"search"));

    // tools/call get_symbol returns the payload JSON in content[0].text.
    let sym_resp = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", session_id.as_str())],
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "get_symbol",
                "arguments": {"symbol_id": "src/app.ts::formatGreeting#function"}
            }
        }),
    );
    assert_eq!(sym_resp.status, 200);
    // Accept omitted → application/json response.
    assert_eq!(sym_resp.content_type(), "application/json");
    let sym_payload = sym_resp.json();
    assert_eq!(sym_payload["result"]["isError"], false);
    let text = sym_payload["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let symbol: Value = serde_json::from_str(text).unwrap();
    assert_eq!(symbol["name"], "formatGreeting");
    assert_eq!(symbol["file"], "src/app.ts");
    assert!(symbol["source"].as_str().unwrap().contains("Hello"));

    // tools/call search.
    let search_resp = daemon.request_json_with_headers(
        "POST",
        &target,
        &[
            ("mcp-session-id", session_id.as_str()),
            ("Accept", "application/json, text/event-stream"),
        ],
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {"name": "search", "arguments": {"query": "Greeter", "limit": 5}}
        }),
    );
    assert_eq!(search_resp.content_type(), "text/event-stream");
    let frames = parse_sse_json(&search_resp.text());
    let search_text = frames[0]["result"]["content"][0]["text"].as_str().unwrap();
    let search_payload: Value = serde_json::from_str(search_text).unwrap();
    assert!(search_payload["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == "Greeter"));

    // Accept: application/json → plain JSON-RPC response for initialize.
    let init_json = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("Accept", "application/json")],
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "json-client", "version": "1.0"}
            }
        }),
    );
    assert_eq!(init_json.status, 200);
    assert_eq!(init_json.content_type(), "application/json");
    assert_eq!(init_json.json()["result"]["protocolVersion"], "2025-06-18");
    let second_session = init_json.header("mcp-session-id").unwrap().to_string();

    // Session errors.
    let expired = daemon.request_json(
        "POST",
        &target,
        &json!({"jsonrpc": "2.0", "id": 9, "method": "ping"}),
    );
    assert_eq!(expired.status, 404);
    assert_eq!(expired.json()["error"]["code"], -32000);
    assert_eq!(
        expired.json()["error"]["message"],
        "Session expired, reinitialize required"
    );

    let unknown = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", "no-such-session")],
        &json!({"jsonrpc": "2.0", "id": 9, "method": "ping"}),
    );
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.json()["error"]["message"], "Session not found");

    // Invalid JSON with a valid session → JSON-RPC parse error.
    let invalid = daemon.request(
        "POST",
        &target,
        &[
            ("mcp-session-id", session_id.as_str()),
            ("Content-Type", "application/json"),
        ],
        Some(b"{not json"),
    );
    assert_eq!(invalid.status, 400);
    assert_eq!(invalid.json()["error"]["code"], -32700);

    // Oversize body (Content-Length > 5 MiB) → 413 without uploading it.
    let mut oversized_stream = TcpStream::connect(daemon.addr).unwrap();
    let head = format!(
        "POST {target} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        daemon.addr,
        trace_daemon::http::MAX_BODY_SIZE + 1
    );
    oversized_stream.write_all(head.as_bytes()).unwrap();
    oversized_stream.flush().unwrap();
    oversized_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut raw = Vec::new();
    oversized_stream.read_to_end(&mut raw).unwrap();
    let too_large = parse_response(&raw);
    assert_eq!(too_large.status, 413);
    assert_eq!(too_large.json()["error"], "Request body too large");

    // GET /mcp SSE stream: initial comment, then keep-alive pings.
    {
        let mut stream = SseClient::connect(
            daemon.addr,
            &target,
            &[("mcp-session-id", second_session.as_str())],
        );
        stream.wait_comment(
            Duration::from_millis(500),
            "trace-mcp streamable-http session",
        );
        stream.wait_comment(Duration::from_secs(1), "ping");
    }
    // Closing the SSE stream does not invalidate the session.
    let ping = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", second_session.as_str())],
        &json!({"jsonrpc": "2.0", "id": 10, "method": "ping"}),
    );
    assert_eq!(ping.status, 200);
    assert_eq!(ping.json()["result"], json!({}));

    // GET /mcp checks Accept.
    let not_acceptable = daemon.request(
        "GET",
        &target,
        &[
            ("mcp-session-id", second_session.as_str()),
            ("Accept", "application/json"),
        ],
        None,
    );
    assert_eq!(not_acceptable.status, 406);
    assert_eq!(not_acceptable.json()["error"]["code"], -32000);

    // DELETE /mcp terminates the session + tracked client.
    let deleted = daemon.request(
        "DELETE",
        &target,
        &[("mcp-session-id", session_id.as_str())],
        None,
    );
    assert_eq!(deleted.status, 200);
    assert!(deleted.body.is_empty());
    let after_delete = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", session_id.as_str())],
        &json!({"jsonrpc": "2.0", "id": 11, "method": "ping"}),
    );
    assert_eq!(after_delete.status, 404);
    assert_eq!(after_delete.json()["error"]["message"], "Session not found");
    let clients = daemon.clients();
    assert!(!clients
        .iter()
        .any(|client| client["id"] == http_client_id.as_str()));
    // The second session's client is still tracked.
    assert!(clients
        .iter()
        .any(|client| client["id"] != http_client_id.as_str() && client["transport"] == "http"));

    // Unsupported HTTP method on /mcp → 405.
    let method_not_allowed = daemon.request("PUT", &target, &[], Some(b"{}"));
    assert_eq!(method_not_allowed.status, 405);
}

#[test]
fn mcp_project_resolution_auto_register_and_hints() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    let second = daemon.second_str();
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "resolver-test", "version": "1.0"}
        }
    });

    // Zero registered projects → 404 JSON-RPC -32002.
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404);
    let body = resp.json();
    assert_eq!(body["error"]["code"], -32002);
    assert_eq!(body["error"]["data"]["reason"], "no_projects_registered");
    assert_eq!(body["id"], 1);

    daemon.register_ready(&root);
    daemon.register_ready(&second);

    // Multiple registered, no hint → 400 ambiguous listing roots.
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 400);
    let body = resp.json();
    assert_eq!(body["error"]["code"], -32602);
    assert_eq!(body["error"]["data"]["reason"], "ambiguous_project");
    let registered: Vec<&str> = body["error"]["data"]["registered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(registered.contains(&root.as_str()));
    assert!(registered.contains(&second.as_str()));

    // X-Trace-Project header selects a project.
    let (resp, sid) = daemon.mcp_initialize(
        "/mcp",
        &[
            ("Accept", "application/json"),
            ("X-Trace-Project", second.as_str()),
        ],
        "resolver-test",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert!(sid.is_some());
    assert_eq!(daemon.clients().last().unwrap()["project"], second);

    // Query param beats the header.
    let (resp, _) = daemon.mcp_initialize(
        &project_query("/mcp", &root),
        &[
            ("Accept", "application/json"),
            ("X-Trace-Project", second.as_str()),
        ],
        "resolver-test",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200);
    assert_eq!(daemon.clients().last().unwrap()["project"], root);

    // Body _meta["traceMcp/projectRoot"] selects a project.
    let init_meta = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "meta-client", "version": "1.0"},
            "_meta": {"traceMcp/projectRoot": second}
        }
    });
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("Accept", "application/json")],
        &init_meta,
    );
    assert_eq!(resp.status, 200);
    assert_eq!(daemon.clients().last().unwrap()["project"], second);

    // Tracked client clientInfo.name recovers a project (unique match).
    let registered_client = daemon.request_json(
        "POST",
        "/api/clients",
        &json!({"id": "stdio-1", "project": second, "transport": "stdio", "name": "tracked-ide"}),
    );
    assert_eq!(registered_client.status, 201);
    let tracked_init = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "tracked-ide", "version": "1.0"}
        }
    });
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("Accept", "application/json")],
        &tracked_init,
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert_eq!(daemon.clients().last().unwrap()["project"], second);

    // Dangerous hint is dropped; with no fallback the 404 names the root.
    let resp = daemon.request_json_with_headers(
        "POST",
        &project_query("/mcp", "/"),
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404);
    let body = resp.json();
    assert_eq!(body["error"]["code"], -32002);
    assert_eq!(body["error"]["data"]["reason"], "dangerous_root");
    assert_eq!(body["error"]["data"]["projectRoot"], "/");

    // Subdirectory of a registered project routes to the deepest known root.
    let sub = format!("{root}/src");
    let (resp, _) = daemon.mcp_initialize(
        &project_query("/mcp", &sub),
        &[("Accept", "application/json")],
        "resolver-test",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200);
    assert_eq!(daemon.clients().last().unwrap()["project"], root);

    // Auto-register an unregistered project with root markers on first connect.
    let new_project = daemon.base.join("new-project");
    copy_fixture("daemon/repo", &new_project);
    let new_root = new_project.to_string_lossy().into_owned();
    let (resp, sid) = daemon.mcp_initialize(
        &project_query("/mcp", &new_root),
        &[("Accept", "application/json")],
        "auto-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert!(sid.is_some());
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&new_root).is_some());
    wait_until(Duration::from_secs(5), || {
        daemon.health()["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["root"] == new_root && p["status"] == "ready")
    });

    // Auto-register failures explain why.
    let plain_dir = daemon.base.join("plain-dir");
    fs::create_dir_all(&plain_dir).unwrap();
    let plain_str = plain_dir.to_string_lossy().into_owned();
    let resp = daemon.request_json_with_headers(
        "POST",
        &project_query("/mcp", &plain_str),
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404);
    let body = resp.json();
    assert_eq!(body["error"]["code"], -32002);
    assert_eq!(body["error"]["data"]["reason"], "no_project_markers");
    assert_eq!(body["error"]["data"]["projectRoot"], plain_str);

    let missing_dir = daemon.base.join("missing-project");
    let missing_str = missing_dir.to_string_lossy().into_owned();
    let resp = daemon.request_json_with_headers(
        "POST",
        &project_query("/mcp", &missing_str),
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404);
    let body = resp.json();
    assert_eq!(body["error"]["data"]["reason"], "folder_missing");
    assert_eq!(body["error"]["data"]["projectRoot"], missing_str);
}

#[test]
fn sse_events_project_client_reindex_and_disconnect() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();

    // Connect SSE before registering a project; keep-alive pings arrive.
    let mut sse = SseClient::connect(daemon.addr, "/api/events", &[]);
    sse.wait_comment(Duration::from_secs(1), "ping");

    // Registration emits indexing → ready project_status events.
    let added = daemon.register(&root);
    assert_eq!(added.status, 201);
    let indexing = sse.wait_event(Duration::from_secs(3), |event| {
        event["type"] == "project_status"
            && event["project"] == root
            && event["status"] == "indexing"
    });
    assert!(indexing.get("progress").is_none());
    let ready = sse.wait_event(Duration::from_secs(3), |event| {
        event["type"] == "project_status" && event["project"] == root && event["status"] == "ready"
    });
    assert_eq!(ready["project"], root);

    // A fresh subscriber receives the initial snapshot with progress.
    let mut snapshot = SseClient::connect(daemon.addr, "/api/events", &[]);
    let snapshot_event = snapshot.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "project_status" && event["project"] == root
    });
    assert_eq!(snapshot_event["status"], "ready");
    assert!(snapshot_event["progress"].is_object());
    drop(snapshot);

    // Client CRUD events.
    let reg = daemon.request_json(
        "POST",
        "/api/clients",
        &json!({"id": "stdio-1", "project": root, "transport": "stdio", "name": "cli"}),
    );
    assert_eq!(reg.status, 201);
    let connect = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "client_connect" && event["clientId"] == "stdio-1"
    });
    assert_eq!(connect["transport"], "stdio");
    assert_eq!(connect["name"], "cli");
    let patched = daemon.request_json(
        "PATCH",
        "/api/clients",
        &json!({"id": "stdio-1", "name": "cli2"}),
    );
    assert_eq!(patched.status, 200);
    let update = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "client_update" && event["clientId"] == "stdio-1"
    });
    assert_eq!(update["name"], "cli2");
    let deleted_client = daemon.request("DELETE", "/api/clients?id=stdio-1", &[], None);
    assert_eq!(deleted_client.status, 200);
    let disconnect = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "client_disconnect" && event["clientId"] == "stdio-1"
    });
    assert_eq!(disconnect["project"], root);

    // HTTP session connect/disconnect events.
    let target = project_query("/mcp", &root);
    let (init_resp, session_id) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "sse-client",
        "2025-06-18",
    );
    assert_eq!(init_resp.status, 200);
    let session_id = session_id.unwrap();
    let http_connect = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "client_connect"
            && event["project"] == root
            && event["clientId"] != "stdio-1"
    });
    let http_client_id = http_connect["clientId"].as_str().unwrap().to_string();
    let deleted_session = daemon.request(
        "DELETE",
        &target,
        &[("mcp-session-id", session_id.as_str())],
        None,
    );
    assert_eq!(deleted_session.status, 200);
    let http_disconnect = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "client_disconnect" && event["clientId"] == http_client_id
    });
    assert_eq!(http_disconnect["project"], root);

    // Reindex lifecycle events include a summary.
    let reindex = daemon.request(
        "POST",
        &project_query("/api/projects/reindex", &root),
        &[],
        None,
    );
    assert_eq!(reindex.status, 202);
    let started = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "reindex_started" && event["project"] == root
    });
    assert_eq!(started["pipeline"], "index");
    let completed = sse.wait_event(Duration::from_secs(5), |event| {
        event["type"] == "reindex_completed" && event["project"] == root
    });
    assert_eq!(completed["pipeline"], "index");
    assert!(completed["duration_ms"].is_u64());
    assert!(completed["summary"]["files_indexed"].is_u64());

    // Project removal event.
    let removed = daemon.request("DELETE", &project_query("/api/projects", &root), &[], None);
    assert_eq!(removed.status, 200);
    let removed_event = sse.wait_event(Duration::from_secs(2), |event| {
        event["type"] == "project_status"
            && event["project"] == root
            && event["status"] == "removed"
    });
    assert_eq!(removed_event["status"], "removed");
}

#[test]
fn clients_api_crud() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    assert!(daemon.clients().is_empty());

    let bad_json = daemon.request(
        "POST",
        "/api/clients",
        &[("Content-Type", "application/json")],
        Some(b"{bad"),
    );
    assert_eq!(bad_json.status, 400);
    assert!(bad_json.json()["error"]
        .as_str()
        .unwrap()
        .contains("invalid JSON body"));

    let missing_id = daemon.request_json("POST", "/api/clients", &json!({"project": "/p"}));
    assert_eq!(missing_id.status, 400);
    assert_eq!(missing_id.json()["error"], "id is required");
    let missing_project = daemon.request_json("POST", "/api/clients", &json!({"id": "c1"}));
    assert_eq!(missing_project.status, 400);
    assert_eq!(missing_project.json()["error"], "project is required");

    let registered = daemon.request_json(
        "POST",
        "/api/clients",
        &json!({"id": "c1", "project": "/work/p", "name": "claude"}),
    );
    assert_eq!(registered.status, 201);
    assert_eq!(registered.json(), json!({"status": "registered"}));
    let clients = daemon.clients();
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0]["id"], "c1");
    assert_eq!(clients[0]["name"], "claude");
    assert_eq!(clients[0]["project"], "/work/p");
    assert_eq!(clients[0]["transport"], "stdio");
    assert!(trace_daemon::parse_iso8601_ms(clients[0]["connectedAt"].as_str().unwrap()).is_some());
    assert!(trace_daemon::parse_iso8601_ms(clients[0]["lastSeen"].as_str().unwrap()).is_some());

    let updated = daemon.request_json(
        "PATCH",
        "/api/clients",
        &json!({"id": "c1", "name": "renamed"}),
    );
    assert_eq!(updated.status, 200);
    assert_eq!(updated.json(), json!({"status": "updated"}));
    assert_eq!(daemon.clients()[0]["name"], "renamed");
    let absent = daemon.request_json("PATCH", "/api/clients", &json!({"id": "nope", "name": "x"}));
    assert_eq!(absent.status, 200);
    assert_eq!(absent.json()["status"], "updated");

    let removed = daemon.request("DELETE", "/api/clients?id=c1", &[], None);
    assert_eq!(removed.status, 200);
    assert_eq!(removed.json(), json!({"status": "removed"}));
    assert!(daemon.clients().is_empty());
    // Idempotent removal / missing id.
    let removed_again = daemon.request("DELETE", "/api/clients?id=c1", &[], None);
    assert_eq!(removed_again.status, 200);
    let no_id = daemon.request("DELETE", "/api/clients", &[], None);
    assert_eq!(no_id.status, 200);
}

#[test]
fn reindex_file_validation_and_lock_busy() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    let bad = daemon.request(
        "POST",
        "/api/projects/reindex-file",
        &[("Content-Type", "application/json")],
        Some(b"{bad"),
    );
    assert_eq!(bad.status, 400);
    assert!(bad.json()["error"]
        .as_str()
        .unwrap()
        .starts_with("invalid JSON body:"));
    let missing_project = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"path": "src/app.ts"}),
    );
    assert_eq!(missing_project.status, 400);
    assert_eq!(missing_project.json()["error"], "project is required");
    let missing_path = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": root}),
    );
    assert_eq!(missing_path.status, 400);
    assert_eq!(missing_path.json()["error"], "path is required");
    let unknown = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": "/no/such", "path": "x.ts"}),
    );
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.json()["error"], "project not registered: /no/such");

    // Path confinement.
    let outside = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": "../escape.ts"}),
    );
    assert_eq!(outside.status, 400);
    assert_eq!(outside.json()["error"], "path is outside project root");
    let outside_abs = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": "/etc/passwd"}),
    );
    assert_eq!(outside_abs.status, 400);
    assert_eq!(outside_abs.json()["error"], "path is outside project root");
    let dot = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": "."}),
    );
    assert_eq!(dot.status, 400);

    // Absolute path inside the project is accepted.
    let abs_inside = format!("{root}/src/app.ts");
    let ok_abs = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": abs_inside}),
    );
    assert_eq!(ok_abs.status, 204, "{}", ok_abs.text());

    // External live reindex lock → 503 Retry-After 5.
    let locks_dir = daemon.data_dir.join("locks");
    let lock_name = format!("{}-reindex", trace_core::project_hash(&root));
    let external =
        trace_daemon::locks::acquire_lock(&locks_dir, &lock_name, "external-test").unwrap();
    let busy = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    assert_eq!(busy.status, 503, "{}", busy.text());
    assert_eq!(busy.header("retry-after"), Some("5"));
    assert!(busy.json()["error"]
        .as_str()
        .unwrap()
        .starts_with("reindex_in_progress: "));
    drop(external);

    // Lock released → wait=1 returns 204.
    let ok = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    assert_eq!(ok.status, 204);
    assert!(ok.body.is_empty());

    // Default answers 202 before the queued work runs.
    let queued = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    assert_eq!(queued.status, 202);
    assert_eq!(
        queued.json(),
        json!({"status": "queued", "path": "src/app.ts"})
    );
    wait_until(Duration::from_secs(5), || {
        !locks_dir.join(format!("{lock_name}.pid")).exists()
    });
}

#[test]
fn stale_session_sweep_reaps_session_and_client() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.session_idle_ttl = Duration::from_millis(150);
            cfg.session_sweep_interval = Duration::from_millis(30);
        },
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let target = project_query("/mcp", &root);
    let (resp, session_id) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "sweep-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200);
    let session_id = session_id.unwrap();
    let client_id = daemon.clients().last().unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    wait_until(Duration::from_secs(3), || {
        !daemon
            .clients()
            .iter()
            .any(|client| client["id"] == client_id.as_str())
    });
    let after = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", session_id.as_str())],
        &json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
    );
    assert_eq!(after.status, 404);
    assert_eq!(after.json()["error"]["message"], "Session not found");
}

#[test]
fn graceful_shutdown_closes_listener_sse_and_releases_claims() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    // daemon.pid written while serving.
    let pid_path = daemon.data_dir.join("daemon.pid");
    let pid_raw = fs::read_to_string(&pid_path).unwrap();
    assert_eq!(
        pid_raw.lines().next().unwrap().parse::<u32>().unwrap(),
        std::process::id()
    );

    // DB holder marker announced by the resident runtime.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    let db_path = PathBuf::from(registry["projects"][&root]["dbPath"].as_str().unwrap());
    let holders = trace_daemon::locks::holders_dir(&db_path);
    assert!(holders.is_dir());
    assert!(fs::read_dir(&holders).unwrap().next().is_some());

    // Open the SSE stream, then shut down.
    let mut events = SseClient::connect(daemon.addr, "/api/events", &[]);
    events.wait_comment(Duration::from_secs(1), "ping");

    daemon.shutdown("test");

    assert!(!pid_path.exists(), "daemon.pid removed on shutdown");
    assert!(!trace_daemon::locks::has_live_holder(&db_path, None));
    assert!(!holders.exists() || fs::read_dir(&holders).unwrap().next().is_none());

    // SSE stream observes the close.
    let mut saw_eof = false;
    for _ in 0..20 {
        if let Some(SseItem::Eof) = events.next_item(Duration::from_millis(100)) {
            saw_eof = true;
            break;
        }
    }
    assert!(saw_eof, "SSE stream should close on graceful shutdown");

    // Listener no longer accepts connections.
    let connect_after = TcpStream::connect_timeout(&daemon.addr, Duration::from_millis(200));
    assert!(
        connect_after.is_err(),
        "listener should be closed after shutdown"
    );
}

#[test]
fn auto_register_registry_failure_returns_404_and_rolls_back() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();

    // A directory at registry.json makes every persistence write fail.
    fs::create_dir_all(daemon.data_dir.join("registry.json")).unwrap();

    // POST /api/projects surfaces the persistence failure as 500 and rolls back.
    let direct_project = daemon.base.join("direct-project");
    copy_fixture("daemon/repo", &direct_project);
    let direct_root = direct_project.to_string_lossy().into_owned();
    let added = daemon.register(&direct_root);
    assert_eq!(added.status, 500, "{}", added.text());
    assert!(added.json()["error"]
        .as_str()
        .unwrap()
        .starts_with("Failed to add project:"));
    let health = daemon.health();
    assert!(health["projects"].as_array().unwrap().is_empty());
    assert!(!trace_daemon::registry::db_path_for(&daemon.data_dir, &direct_root).exists());

    // MCP auto-register fails hard with the documented auto_register_failed 404
    // instead of logging and proceeding to load/index/create a session.
    let new_project = daemon.base.join("new-project");
    copy_fixture("daemon/repo", &new_project);
    let new_root = new_project.to_string_lossy().into_owned();
    let (resp, session_id) = daemon.mcp_initialize(
        &project_query("/mcp", &new_root),
        &[("Accept", "application/json")],
        "auto-fail",
        "2025-06-18",
    );
    assert_eq!(resp.status, 404, "{}", resp.text());
    assert!(session_id.is_none());
    let body = resp.json();
    assert_eq!(body["error"]["code"], -32002);
    assert_eq!(body["error"]["data"]["reason"], "auto_register_failed");
    assert_eq!(body["error"]["data"]["projectRoot"], new_root);
    assert!(daemon.clients().is_empty());
    let health = daemon.health();
    assert!(health["projects"].as_array().unwrap().is_empty());
    assert!(!trace_daemon::registry::db_path_for(&daemon.data_dir, &new_root).exists());

    // Once the cause is fixed, registration succeeds with no stale in-memory row.
    fs::remove_dir(daemon.data_dir.join("registry.json")).unwrap();
    let added = daemon.register(&new_root);
    assert_eq!(added.status, 201, "{}", added.text());
    daemon.wait_project_ready(&new_root);
}

#[test]
fn initial_load_errors_recover_via_mcp_retry_and_full_reindex() {
    let a_dir = |base: &Path| base.join("recover-a");
    let b_dir = |base: &Path| base.join("recover-b");
    let daemon = RunningDaemon::start_with(
        |_cfg| {},
        |data_dir, _root, base| {
            for dir in [a_dir(base), b_dir(base)] {
                copy_fixture("daemon/repo", &dir);
            }
            fs::create_dir_all(data_dir).unwrap();
            // Block each DB path's parent directory with a regular file so the
            // initial load fails (Store::open cannot create the parent dir).
            let blocker_a = data_dir.join("blocker-a");
            let blocker_b = data_dir.join("blocker-b");
            fs::write(&blocker_a, b"not a directory").unwrap();
            fs::write(&blocker_b, b"not a directory").unwrap();
            let root_a = a_dir(base).to_string_lossy().into_owned();
            let root_b = b_dir(base).to_string_lossy().into_owned();
            let db_a = blocker_a.join("project.db").to_string_lossy().into_owned();
            let db_b = blocker_b.join("project.db").to_string_lossy().into_owned();
            seed_registry(data_dir, &[(&root_a, &db_a), (&root_b, &db_b)]);
        },
    );
    let root_a = a_dir(&daemon.base).to_string_lossy().into_owned();
    let root_b = b_dir(&daemon.base).to_string_lossy().into_owned();
    daemon.wait_startup();

    let status_of = |root: &str| -> String {
        let projects = daemon.request("GET", "/api/projects", &[], None).json();
        projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|project| project["root"] == root)
            .and_then(|project| project["status"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(status_of(&root_a), "error");
    assert_eq!(status_of(&root_b), "error");

    // Fix the cause: replace blockers with directories.
    for blocker in ["blocker-a", "blocker-b"] {
        let path = daemon.data_dir.join(blocker);
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(&path).unwrap();
    }

    // 1) MCP initialize re-attempts the settled-Error runtime (load_project).
    let (resp, session_id) = daemon.mcp_initialize(
        &project_query("/mcp", &root_a),
        &[("Accept", "application/json")],
        "recovery-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert!(session_id.is_some());
    assert_eq!(status_of(&root_a), "ready");
    assert!(daemon
        .data_dir
        .join("blocker-a")
        .join("project.db")
        .is_file());

    // 2) A successful full reindex clears the Error status for the other project.
    let reindex = daemon.request(
        "POST",
        &project_query("/api/projects/reindex", &root_b),
        &[],
        None,
    );
    assert_eq!(reindex.status, 202, "{}", reindex.text());
    wait_until(Duration::from_secs(5), || status_of(&root_b) == "ready");
    assert!(daemon
        .data_dir
        .join("blocker-b")
        .join("project.db")
        .is_file());
}

#[test]
fn delete_returns_503_while_a_load_or_reindex_holds_the_gate() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.reindex_drain_timeout = Duration::from_millis(120),
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    let db_path = PathBuf::from(registry["projects"][&root]["dbPath"].as_str().unwrap());

    // Hold the external reindex PID lock; a queued reindex-file job then takes
    // the in-process reindex gate and waits for that lock.
    let locks_dir = daemon.data_dir.join("locks");
    let lock_name = format!("{}-reindex", trace_core::project_hash(&root));
    let external =
        trace_daemon::locks::acquire_lock(&locks_dir, &lock_name, "external-test").unwrap();
    let queued = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    assert_eq!(queued.status, 202);
    std::thread::sleep(Duration::from_millis(120));

    // DELETE must answer 503 + Retry-After instead of deleting under the writer.
    let busy = daemon.request("DELETE", &project_query("/api/projects", &root), &[], None);
    assert_eq!(busy.status, 503, "{}", busy.text());
    assert_eq!(busy.header("retry-after"), Some("5"));
    assert_eq!(busy.json()["retryAfterSec"], 5);
    assert!(busy.json()["error"]
        .as_str()
        .unwrap()
        .contains("reindex in progress"));
    // Nothing was torn down: registry row, resident status and DB survive.
    assert!(db_path.is_file());
    let projects = daemon.request("GET", "/api/projects", &[], None).json();
    assert!(projects["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|project| project["root"] == root && project["status"] == "ready"));
    assert!(daemon.health()["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|project| project["root"] == root && project["resident"] == true));

    // Release the external lock; the queued job finishes and DELETE succeeds.
    drop(external);
    let deadline = Instant::now() + Duration::from_secs(5);
    let removed = loop {
        let response = daemon.request("DELETE", &project_query("/api/projects", &root), &[], None);
        if response.status == 200 {
            break response;
        }
        assert_eq!(response.status, 503, "{}", response.text());
        assert!(
            Instant::now() < deadline,
            "DELETE did not succeed after drain"
        );
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(removed.json()["status"], "removed");
    assert!(!db_path.exists());
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&root).is_none());
}

#[test]
fn reindex_file_wait_returns_503_immediately_for_in_flight_reindex() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    let locks_dir = daemon.data_dir.join("locks");
    let lock_name = format!("{}-reindex", trace_core::project_hash(&root));
    let external =
        trace_daemon::locks::acquire_lock(&locks_dir, &lock_name, "external-test").unwrap();
    let queued = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    assert_eq!(queued.status, 202);
    // Let the queued job acquire the in-process gate and block on the pid lock.
    std::thread::sleep(Duration::from_millis(150));

    let started = Instant::now();
    let busy = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    let elapsed = started.elapsed();
    assert_eq!(busy.status, 503, "{}", busy.text());
    assert!(
        elapsed < Duration::from_millis(500),
        "wait=1 blocked on the gate for {elapsed:?}"
    );
    assert_eq!(busy.header("retry-after"), Some("5"));
    assert!(busy.json()["error"]
        .as_str()
        .unwrap()
        .starts_with("reindex_in_progress: "));
    assert!(busy.json()["error"]
        .as_str()
        .unwrap()
        .contains("already running"));

    // After the external lock releases, the queued job drains and wait=1 works.
    drop(external);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let response = daemon.request_json(
            "POST",
            "/api/projects/reindex-file?wait=1",
            &json!({"project": root, "path": "src/app.ts"}),
        );
        if response.status == 204 {
            break;
        }
        assert_eq!(response.status, 503, "{}", response.text());
        assert!(Instant::now() < deadline, "wait=1 never drained");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn shutdown_does_not_wait_for_delayed_bootstrap() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.bootstrap_delay = Some(Duration::from_secs(5)),
        |_, _, _| {},
    );
    let started = Instant::now();
    daemon.shutdown("test");
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "shutdown blocked on delayed bootstrap for {elapsed:?}"
    );
    assert!(!daemon.data_dir.join("daemon.pid").exists());
}

#[test]
fn failed_auto_register_load_rolls_back_runtime_and_recovers() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let new_project = daemon.base.join("retry-project");
    copy_fixture("daemon/repo", &new_project);
    let new_root = new_project.to_string_lossy().into_owned();
    let target = project_query("/mcp", &new_root);

    // A live pid lock makes the initial load fail after registration succeeds.
    let locks_dir = daemon.data_dir.join("locks");
    let lock_name = format!("{}-reindex", trace_core::project_hash(&new_root));
    let external =
        trace_daemon::locks::acquire_lock(&locks_dir, &lock_name, "external-test").unwrap();
    let (resp, session_id) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "retry-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 404, "{}", resp.text());
    assert!(session_id.is_none());
    assert_eq!(
        resp.json()["error"]["data"]["reason"],
        "auto_register_failed"
    );
    assert!(daemon.clients().is_empty());
    // Both the registry row and the rolled-back runtime were evicted.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&new_root).is_none());
    assert!(daemon.health()["projects"].as_array().unwrap().is_empty());
    assert!(
        daemon.request("GET", "/api/projects", &[], None).json()["projects"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!trace_daemon::registry::db_path_for(&daemon.data_dir, &new_root).exists());

    // Clearing the cause lets the very next MCP connect register and load.
    drop(external);
    let (resp, session_id) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "retry-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert!(session_id.is_some());
    daemon.wait_project_ready(&new_root);
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&new_root).is_some());
}

#[test]
fn delete_tombstones_project_and_leaves_no_replacement_runtime() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.reindex_drain_timeout = Duration::from_millis(900),
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);

    let locks_dir = daemon.data_dir.join("locks");
    let lock_name = format!("{}-reindex", trace_core::project_hash(&root));
    let external =
        trace_daemon::locks::acquire_lock(&locks_dir, &lock_name, "external-test").unwrap();
    let queued = daemon.request_json(
        "POST",
        "/api/projects/reindex-file",
        &json!({"project": root, "path": "src/app.ts"}),
    );
    assert_eq!(queued.status, 202);
    // Let the queued job take the in-process gate and block on the pid lock.
    std::thread::sleep(Duration::from_millis(120));

    // DELETE waits on the gate; the tombstone is active for the whole handler.
    let addr = daemon.addr;
    let root_for_delete = root.clone();
    let delete_handle = std::thread::spawn(move || {
        request(
            addr,
            "DELETE",
            &project_query("/api/projects", &root_for_delete),
            &[],
            None,
        )
    });

    // Probe until the tombstone is visible: POST /api/projects answers 503.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let probe = daemon.register(&root);
        if probe.status == 503 {
            assert_eq!(probe.header("retry-after"), Some("5"));
            assert!(probe.json()["error"]
                .as_str()
                .unwrap()
                .contains("project is stopping"));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "DELETE tombstone did not become visible"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // MCP initialize during deletion is refused, not allowed to create a session.
    let (mcp_probe, session_id) = daemon.mcp_initialize(
        &project_query("/mcp", &root),
        &[("Accept", "application/json")],
        "race-client",
        "2025-06-18",
    );
    assert_eq!(mcp_probe.status, 503, "{}", mcp_probe.text());
    assert!(session_id.is_none());
    assert_eq!(mcp_probe.json()["error"], "project is stopping");

    // Release the external lock; the queued job drains, DELETE completes.
    drop(external);
    let removed = delete_handle.join().expect("DELETE thread");
    assert_eq!(removed.status, 200, "{}", removed.text());
    assert_eq!(removed.json()["status"], "removed");

    // No resident runtime or registry row survives the deletion.
    assert!(daemon.health()["projects"].as_array().unwrap().is_empty());
    assert!(
        daemon.request("GET", "/api/projects", &[], None).json()["projects"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&root).is_none());

    // After DELETE returns, re-adding the project is a clean fresh operation.
    let again = daemon.register(&root);
    assert_eq!(again.status, 201, "{}", again.text());
    daemon.wait_project_ready(&root);
}

#[test]
fn bind_errors_and_exit_codes() {
    let tmp = TempDir::new("daemon-bind");
    let data_dir = tmp.path().join("data");

    // Non-loopback host refused without --allow-remote.
    let mut refused_cfg = DaemonConfig::new(&data_dir);
    refused_cfg.host = "0.0.0.0".to_string();
    refused_cfg.port = 0;
    refused_cfg.add_cwd_project = false;
    let err = match Daemon::start(refused_cfg) {
        Ok(_) => panic!("expected bind refusal"),
        Err(err) => err,
    };
    assert!(matches!(err, trace_daemon::DaemonError::BindRefused(_)));
    assert!(err.to_string().contains("Refusing to bind --host 0.0.0.0"));
    assert_eq!(err.exit_code(), 1);

    // Occupied port → BindAddrInUse with CLI exit code 2.
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port();
    let mut busy_cfg = DaemonConfig::new(&data_dir);
    busy_cfg.port = port;
    busy_cfg.add_cwd_project = false;
    let err = match Daemon::start(busy_cfg) {
        Ok(_) => panic!("expected addr-in-use error"),
        Err(err) => err,
    };
    assert!(matches!(err, trace_daemon::DaemonError::BindAddrInUse(_)));
    assert_eq!(err.exit_code(), 2);
    drop(occupied);
}
