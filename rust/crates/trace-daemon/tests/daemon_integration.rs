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

    // Default responses carry no CORS headers unless the request comes from
    // the desktop app renderer origin.
    let raw_health = daemon.request("GET", "/health", &[], None);
    assert_eq!(raw_health.status, 200);
    assert_eq!(raw_health.header("access-control-allow-origin"), None);
    assert_eq!(raw_health.header("access-control-expose-headers"), None);
    assert_eq!(raw_health.content_type(), "application/json");

    // A bare OPTIONS with no Origin is not an allowed preflight and must not
    // advertise methods/headers.
    let preflight = daemon.request("OPTIONS", "/mcp", &[], None);
    assert_eq!(preflight.status, 204);
    assert_eq!(preflight.header("access-control-allow-methods"), None);
    assert_eq!(preflight.header("access-control-allow-headers"), None);
    assert_eq!(preflight.header("access-control-allow-origin"), None);

    // Unmatched route → empty 404 without CORS.
    let missing = daemon.request("GET", "/api/not-a-route", &[], None);
    assert_eq!(missing.status, 404);
    assert!(missing.body.is_empty());
    assert_eq!(missing.header("access-control-allow-origin"), None);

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
fn mcp_full_surface_keeps_client_preset_instructions() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "full-surface-test", "version": "1.0"}
        }
    });
    let instructions_of = |target: &str| -> String {
        let resp = daemon.request_json_with_headers(
            "POST",
            target,
            &[("Accept", "application/json")],
            &init_body,
        );
        assert_eq!(resp.status, 200, "{}", resp.text());
        resp.json()["result"]["instructions"]
            .as_str()
            .expect("instructions")
            .to_string()
    };

    // Proxy-style session: registers the full surface, but its instructions
    // describe the client's narrow preset (TRA-951 `serveFullSurface` +
    // `sessionPreset`), not the daemon's widened registration.
    let narrow = format!(
        "{}&surface=full&preset=minimal",
        project_query("/mcp", &root)
    );
    let instructions = instructions_of(&narrow);
    assert!(instructions.contains("get_outline"), "{instructions}");
    assert!(!instructions.contains("get_tests_for"), "{instructions}");

    // Registration stays full: the deferred tool is listed and callable.
    let resp = daemon.request_json_with_headers(
        "POST",
        &narrow,
        &[("Accept", "application/json")],
        &init_body,
    );
    let session_id = resp.header("mcp-session-id").unwrap().to_string();
    let listed = daemon.request_json_with_headers(
        "POST",
        &narrow,
        &[
            ("Accept", "application/json"),
            ("mcp-session-id", session_id.as_str()),
        ],
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(listed.status, 200, "{}", listed.text());
    let tools = listed.json()["result"]["tools"].as_array().unwrap().clone();
    assert!(tools.iter().any(|tool| tool["name"] == "get_tests_for"));
    assert!(tools
        .iter()
        .any(|tool| tool["name"] == "get_related_symbols"));

    // No client preset on the wire falls back to the daemon preset (minimal),
    // never to the widened registration surface.
    let defaulted = format!("{}&surface=full", project_query("/mcp", &root));
    let instructions = instructions_of(&defaulted);
    assert!(!instructions.contains("get_tests_for"), "{instructions}");

    // A wide client preset gets the full instructions block.
    let full = format!("{}&surface=full&preset=full", project_query("/mcp", &root));
    let instructions = instructions_of(&full);
    assert!(instructions.contains("get_tests_for"), "{instructions}");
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

/// A SIGKILLed stdio proxy never DELETEs its session; the sweep reaps it by PID
/// long before the idle TTL while a live proxy's session stays.
#[cfg(unix)]
#[test]
fn session_sweep_reaps_clients_of_dead_proxies() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.session_sweep_interval = Duration::from_millis(30),
        |_, _, _| {},
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let mut proxy = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let initialize = |pid: u32| {
        let target = format!("{}&pid={pid}", project_query("/mcp", &root));
        let accept = [("Accept", "application/json")];
        let (resp, session) = daemon.mcp_initialize(&target, &accept, "proxy", "2025-06-18");
        assert_eq!(resp.status, 200);
        let client = daemon.clients().last().unwrap()["id"].clone();
        (client, session.unwrap())
    };
    let ping = |session: &str| {
        daemon
            .request_json_with_headers(
                "POST",
                &project_query("/mcp", &root),
                &[("mcp-session-id", session)],
                &json!({"jsonrpc": "2.0", "id": 2, "method": "ping"}),
            )
            .status
    };
    let (live, live_session) = initialize(std::process::id());
    let (dead, dead_session) = initialize(proxy.id());
    // Client rows expire after 1 h while the session stays in use.
    let (expired, expired_session) = initialize(proxy.id());
    let target = format!("/api/clients?id={}", expired.as_str().unwrap());
    daemon.request_json("DELETE", &target, &json!({}));
    let row =
        json!({"id": "dead-row", "project": root, "transport": "stdio-proxy", "pid": proxy.id()});
    let registered = daemon.request_json("POST", "/api/clients", &row);
    assert_eq!(registered.status, 201);
    let has = |id: &Value| daemon.clients().iter().any(|client| client["id"] == *id);
    std::thread::sleep(Duration::from_millis(200));
    assert!(has(&dead) && has(&json!("dead-row")) && !has(&expired));
    assert_eq!(ping(&expired_session), 200);

    proxy.kill().unwrap();
    proxy.wait().unwrap();
    wait_until(Duration::from_secs(5), || {
        !has(&dead) && !has(&json!("dead-row"))
    });
    // One sweep pass handles sessions before client rows, so these are settled.
    assert_eq!(ping(&dead_session), 404);
    assert_eq!(ping(&expired_session), 404);
    assert!(has(&live));
    assert_eq!(ping(&live_session), 200);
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
    let token = daemon.token.clone();
    let delete_handle = std::thread::spawn(move || {
        let headers = [("X-Trace-Token", token.as_str())];
        request(
            addr,
            "DELETE",
            &project_query("/api/projects", &root_for_delete),
            &headers,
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
    refused_cfg.allow_test_roots = true;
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
    busy_cfg.allow_test_roots = true;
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

/// Extract tool names from a `tools/list` JSON-RPC response body.
fn tools_list_names(body: &Value) -> Vec<String> {
    body["result"]["tools"]
        .as_array()
        .expect("tools/list result.tools array")
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name").to_string())
        .collect()
}

#[test]
fn auto_register_mode_gate_on_projects_api_and_mcp() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, _base| {
            fs::create_dir_all(data_dir).unwrap();
            fs::write(
                data_dir.join(".config.json"),
                r#"{"auto_register": {"mode": "never"}}"#,
            )
            .unwrap();
            write_registry(data_dir, &[root]);
        },
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let second = daemon.second_str();
    daemon.wait_project_ready(&root);

    // New implicit registration via POST /api/projects → 403 with the TS text.
    let refused = daemon.register(&second);
    assert_eq!(refused.status, 403, "{}", refused.text());
    assert_eq!(
        refused.json()["error"],
        format!(
            "Auto-registration is disabled (auto_register.mode: \"never\"). \
             Register \"{second}\" deliberately with `trace-mcp add` to index it."
        )
    );
    assert!(!daemon.health()["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|project| project["root"] == second.as_str()));

    // Already-registered roots and ancestor routing still resolve.
    let existing = daemon.register(&root);
    assert_eq!(existing.status, 201, "{}", existing.text());
    let sub = format!("{root}/src");
    let parent = daemon.request_json("POST", "/api/projects", &json!({"root": sub}));
    assert_eq!(parent.status, 200, "{}", parent.text());
    assert_eq!(
        parent.json(),
        json!({"status": "using_parent", "project": root, "requested": sub})
    );

    // `/mcp` on an unregistered root: blocked implicit registration surfaces
    // as the existing 404 auto-registration-failed envelope.
    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "gate-client", "version": "1.0"}
        }
    });
    let resp = daemon.request_json_with_headers(
        "POST",
        &project_query("/mcp", &second),
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404, "{}", resp.text());
    let body = resp.json();
    assert_eq!(body["error"]["code"], -32002);
    assert_eq!(body["error"]["data"]["reason"], "auto_register_failed");
    assert_eq!(body["error"]["data"]["projectRoot"], second);

    // The refused root never reached registry.json.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&second).is_none());

    // A registered root still connects normally.
    let (ok, sid) = daemon.mcp_initialize(
        &project_query("/mcp", &root),
        &[("Accept", "application/json")],
        "gate-client",
        "2025-06-18",
    );
    assert_eq!(ok.status, 200, "{}", ok.text());
    assert!(sid.is_some());

    // `ask` behaves as `never` too; the config is read fresh on every request.
    fs::write(
        daemon.data_dir.join(".config.json"),
        r#"{"auto_register": {"mode": "ask"}}"#,
    )
    .unwrap();
    let refused_ask = daemon.register(&second);
    assert_eq!(refused_ask.status, 403, "{}", refused_ask.text());
    assert!(refused_ask.json()["error"]
        .as_str()
        .unwrap()
        .contains("auto_register.mode: \"ask\""));

    // `always` restores implicit registration (fresh config read).
    fs::write(
        daemon.data_dir.join(".config.json"),
        r#"{"auto_register": {"mode": "always"}}"#,
    )
    .unwrap();
    let added = daemon.register(&second);
    assert_eq!(added.status, 201, "{}", added.text());
    daemon.wait_project_ready(&second);
    let (ok, _) = daemon.mcp_initialize(
        &project_query("/mcp", &second),
        &[("Accept", "application/json")],
        "gate-client",
        "2025-06-18",
    );
    assert_eq!(ok.status, 200, "{}", ok.text());
}

#[test]
fn mcp_auto_register_notice_once_per_entry() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let new_project = daemon.base.join("noticed-project");
    copy_fixture("daemon/repo", &new_project);
    let new_root = new_project.to_string_lossy().into_owned();
    let notice = format!(
        "Notice: trace-mcp registered and indexed {new_root} automatically, because an MCP \
         client connected from it — no one ran `trace-mcp add` or `trace-mcp init` here. It \
         stays in the project registry and is re-indexed as files change. Mention this to the \
         user; if it was not intended, the way out is `trace-mcp remove {new_root}`."
    );
    let (resp, sid) = daemon.mcp_initialize(
        &project_query("/mcp", &new_root),
        &[("Accept", "application/json")],
        "notice-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    assert!(sid.is_some());
    let instructions = resp.json()["result"]["instructions"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        instructions.ends_with(&notice),
        "notice missing from instructions: {instructions}"
    );

    // The one-time stamp is persisted on the registry entry.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    let stamped = registry["projects"][&new_root]["autoRegisterNoticedAt"]
        .as_str()
        .expect("autoRegisterNoticedAt stamp");
    assert!(trace_daemon::parse_iso8601_ms(stamped).is_some());

    // A second session on the same project gets no second notice.
    let (again, _) = daemon.mcp_initialize(
        &project_query("/mcp", &new_root),
        &[("Accept", "application/json")],
        "notice-client-2",
        "2025-06-18",
    );
    assert_eq!(again.status, 200);
    let instructions_again = again.json()["result"]["instructions"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(!instructions_again.contains("Notice: trace-mcp registered and indexed"));

    // A deliberately added project is never owed a notice (nor stamped).
    let explicit_project = daemon.base.join("explicit-project");
    copy_fixture("daemon/repo", &explicit_project);
    let explicit_root = explicit_project.to_string_lossy().into_owned();
    daemon.register_ready(&explicit_root);
    let (resp, _) = daemon.mcp_initialize(
        &project_query("/mcp", &explicit_root),
        &[("Accept", "application/json")],
        "explicit-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200);
    let explicit_instructions = resp.json()["result"]["instructions"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(!explicit_instructions.contains("Notice: trace-mcp registered and indexed"));
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"][&explicit_root]
        .get("autoRegisterNoticedAt")
        .is_none());
}

#[test]
fn mcp_auto_register_notice_claimed_once_across_concurrent_sessions() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let project = daemon.base.join("concurrent-project");
    copy_fixture("daemon/repo", &project);
    let root = project.to_string_lossy().into_owned();
    let addr = daemon.addr;
    let target = project_query("/mcp", &root);
    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "concurrent-client", "version": "1.0"}
        }
    }))
    .unwrap();
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let target = target.clone();
            let body = body.clone();
            std::thread::spawn(move || {
                let resp = request(
                    addr,
                    "POST",
                    &target,
                    &[
                        ("Content-Type", "application/json"),
                        ("Accept", "application/json"),
                    ],
                    Some(&body),
                );
                assert_eq!(resp.status, 200, "{}", resp.text());
                resp.json()["result"]["instructions"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Notice: trace-mcp registered and indexed")
            })
        })
        .collect();
    let noticed = handles
        .into_iter()
        .map(|handle| handle.join().expect("init thread"))
        .filter(|noticed| *noticed)
        .count();
    assert_eq!(
        noticed, 1,
        "exactly one concurrent first session should carry the notice"
    );
}

#[test]
fn resolution_telemetry_snapshot_tracks_unresolvable_kinds() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let status_path = daemon.data_dir.join("status").join("trace-mcp-daemon.json");
    assert!(!status_path.exists());

    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "telemetry-client", "version": "1.0"}
        }
    });
    let read_snapshot = || -> Value {
        serde_json::from_str(&fs::read_to_string(&status_path).expect("telemetry snapshot"))
            .expect("valid telemetry snapshot JSON")
    };

    // Zero registered projects → 404 no-projects.
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404);
    let snapshot = read_snapshot();
    assert_eq!(snapshot["schema"], 1);
    assert_eq!(
        snapshot["pid"].as_u64(),
        Some(u64::from(std::process::id()))
    );
    for field in ["started_at", "updated_at", "last_unresolvable_at"] {
        let raw = snapshot[field].as_str().unwrap_or_default();
        assert!(
            trace_daemon::parse_iso8601_ms(raw).is_some(),
            "{field} must be ISO-8601: {raw:?}"
        );
    }
    assert_eq!(snapshot["unresolvable_total"], 1);
    assert_eq!(snapshot["dangerous_hints_total"], 0);
    assert_eq!(snapshot["last_resolution"], "no-projects");
    assert!(snapshot["last_hinted_root"].is_null());
    assert!(snapshot["last_hint_reason"].is_null());

    // Two registered projects, no hint → 400 ambiguous bumps the counter.
    let root = daemon.root_str();
    let second = daemon.second_str();
    daemon.register_ready(&root);
    daemon.register_ready(&second);
    let resp = daemon.request_json_with_headers(
        "POST",
        "/mcp",
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 400);
    assert_eq!(resp.json()["error"]["data"]["reason"], "ambiguous_project");
    let snapshot = read_snapshot();
    assert_eq!(snapshot["unresolvable_total"], 2);
    assert_eq!(snapshot["last_resolution"], "ambiguous");
    assert_eq!(snapshot["dangerous_hints_total"], 0);

    // A dropped dangerous hint is counted separately from the resolution kind.
    let resp = daemon.request_json_with_headers(
        "POST",
        &project_query("/mcp", "/"),
        &[("Accept", "application/json")],
        &init_body,
    );
    assert_eq!(resp.status, 404);
    let snapshot = read_snapshot();
    assert_eq!(snapshot["unresolvable_total"], 3);
    assert_eq!(snapshot["last_resolution"], "ambiguous");
    assert_eq!(snapshot["dangerous_hints_total"], 1);
    assert_eq!(snapshot["last_hinted_root"], "/");
    assert_eq!(snapshot["last_hint_reason"], "filesystem root");

    // A resolvable request leaves the snapshot untouched.
    let (ok, _) = daemon.mcp_initialize(
        &project_query("/mcp", &root),
        &[("Accept", "application/json")],
        "telemetry-client",
        "2025-06-18",
    );
    assert_eq!(ok.status, 200, "{}", ok.text());
    let after = read_snapshot();
    assert_eq!(after["unresolvable_total"], 3);
    assert_eq!(after["updated_at"], snapshot["updated_at"]);
}

#[test]
fn mcp_server_notifications_ride_post_sse_and_standalone_get_stream() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.register_ready(&root);
    let target = project_query("/mcp", &root);
    let load_state = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": "load_tools", "arguments": {"tools": ["trace_state_init"]}}
    });

    // A) POST with Accept: text/event-stream — the server-initiated
    // notification precedes the tool response frame (TS SDK order).
    let (init, sid_a) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "notify-post",
        "2025-06-18",
    );
    assert_eq!(init.status, 200);
    let sid_a = sid_a.unwrap();
    let load_resp = daemon.request_json_with_headers(
        "POST",
        &target,
        &[
            ("mcp-session-id", sid_a.as_str()),
            ("Accept", "application/json, text/event-stream"),
        ],
        &load_state,
    );
    assert_eq!(load_resp.status, 200, "{}", load_resp.text());
    assert_eq!(load_resp.content_type(), "text/event-stream");
    let frames = parse_sse_json(&load_resp.text());
    assert_eq!(frames.len(), 2, "{}", load_resp.text());
    assert_eq!(frames[0]["jsonrpc"], "2.0");
    assert_eq!(frames[0]["method"], "notifications/tools/list_changed");
    assert!(frames[0].get("id").is_none());
    assert_eq!(frames[1]["id"], 2);
    let payload: Value =
        serde_json::from_str(frames[1]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(payload["loaded"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "trace_state_init"));

    // B) POST with Accept: application/json queues the notification for the
    // standalone GET SSE stream and wakes its reader.
    let (init_b, sid_b) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "notify-get",
        "2025-06-18",
    );
    assert_eq!(init_b.status, 200);
    let sid_b = sid_b.unwrap();
    let mut stream =
        SseClient::connect(daemon.addr, &target, &[("mcp-session-id", sid_b.as_str())]);
    stream.wait_comment(
        Duration::from_millis(500),
        "trace-mcp streamable-http session",
    );
    let queued = daemon.request_json_with_headers(
        "POST",
        &target,
        &[
            ("mcp-session-id", sid_b.as_str()),
            ("Accept", "application/json"),
        ],
        &load_state,
    );
    assert_eq!(queued.status, 200, "{}", queued.text());
    assert_eq!(queued.content_type(), "application/json");
    let payload: Value = serde_json::from_str(
        queued.json()["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert!(payload["loaded"]
        .as_array()
        .unwrap()
        .iter()
        .any(|value| value == "trace_state_init"));
    let notification = stream.wait_event(Duration::from_secs(2), |event| {
        event["method"] == "notifications/tools/list_changed"
    });
    assert_eq!(notification["jsonrpc"], "2.0");
    assert!(notification.get("id").is_none());

    // The session stays usable; the GET stream does not carry responses.
    let ping = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", sid_b.as_str())],
        &json!({"jsonrpc": "2.0", "id": 4, "method": "ping"}),
    );
    assert_eq!(ping.status, 200);
    assert_eq!(ping.json()["result"], json!({}));

    // DELETE terminates the session and closes the standalone SSE stream.
    let deleted = daemon.request(
        "DELETE",
        &target,
        &[("mcp-session-id", sid_b.as_str())],
        None,
    );
    assert_eq!(deleted.status, 200);
    wait_until(Duration::from_secs(2), || {
        matches!(
            stream.next_item(Duration::from_millis(100)),
            Some(SseItem::Eof)
        )
    });
}

#[test]
fn mcp_session_options_follow_config_query_preset_and_surface() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, _base| {
            fs::create_dir_all(data_dir).unwrap();
            let root_key = root.to_string_lossy().into_owned();
            let cfg = json!({
                "tools": {
                    "preset": "minimal",
                    "exclude": ["mine_sessions"]
                },
                "projects": {
                    (root_key): {
                        "tools": {
                            "preset": "standard",
                            "instructions_verbosity": "minimal"
                        }
                    }
                }
            });
            fs::write(
                data_dir.join(".config.json"),
                serde_json::to_vec(&cfg).unwrap(),
            )
            .unwrap();
        },
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let second = daemon.second_str();
    daemon.register_ready(&root);
    daemon.register_ready(&second);
    let root_target = project_query("/mcp", &root);
    let second_target = project_query("/mcp", &second);

    let new_session = |target: &str, client: &str| -> (TestResponse, String) {
        let (resp, sid) = daemon.mcp_initialize(
            target,
            &[("Accept", "application/json")],
            client,
            "2025-06-18",
        );
        assert_eq!(resp.status, 200, "{}", resp.text());
        (resp, sid.expect("session id"))
    };
    let list_tools = |target: &str, sid: &str| -> Vec<String> {
        let resp = daemon.request_json_with_headers(
            "POST",
            target,
            &[("mcp-session-id", sid)],
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        assert_eq!(resp.status, 200, "{}", resp.text());
        tools_list_names(&resp.json())
    };

    // Global `projects[root].tools` section wins over global `tools` (shallow
    // top-level merge): preset standard + minimal instruction verbosity.
    let (root_init, root_sid) = new_session(&root_target, "preset-root");
    let root_instructions = root_init.json()["result"]["instructions"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(!root_instructions.is_empty());
    let root_tools = list_tools(&root_target, &root_sid);
    assert!(
        root_tools.contains(&"get_tests_for".to_string()),
        "{root_tools:?}"
    );
    assert!(
        root_tools.contains(&"mine_sessions".to_string()),
        "{root_tools:?}"
    );
    assert!(!root_tools.contains(&"trace_state_init".to_string()));

    // Global defaults for an unlisted project: preset minimal + exclude.
    let (second_init, second_sid) = new_session(&second_target, "preset-second");
    let second_instructions = second_init.json()["result"]["instructions"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(second_instructions.len() > root_instructions.len());
    let second_tools = list_tools(&second_target, &second_sid);
    assert!(second_tools.contains(&"search".to_string()));
    assert!(!second_tools.contains(&"mine_sessions".to_string()));
    assert!(!second_tools.contains(&"trace_state_init".to_string()));

    // `?preset=` beats config; the exclude list still applies.
    let query_full = format!("{second_target}&preset=full");
    let (_, preset_sid) = new_session(&query_full, "preset-query");
    let preset_tools = list_tools(&query_full, &preset_sid);
    assert!(preset_tools.contains(&"trace_state_init".to_string()));
    assert!(!preset_tools.contains(&"mine_sessions".to_string()));

    // `?surface=full` serves the full tool surface while the initialize
    // instructions stay shaped by the client/daemon/config preset (minimal
    // here), like TS `serveFullSurface`.
    let surface_full = format!("{second_target}&surface=full");
    let (surface_init, surface_sid) = new_session(&surface_full, "surface-full");
    assert_eq!(
        surface_init.json()["result"]["instructions"],
        second_init.json()["result"]["instructions"]
    );
    let surface_tools = list_tools(&surface_full, &surface_sid);
    assert!(surface_tools.contains(&"trace_state_init".to_string()));
    assert!(surface_tools.contains(&"get_tests_for".to_string()));
    assert!(!surface_tools.contains(&"mine_sessions".to_string()));

    // An explicit client preset shapes the instructions under `surface=full`
    // too, while tools/list still serves the full surface.
    let surface_client_full = format!("{second_target}&surface=full&preset=standard");
    let (surface_client_init, surface_client_sid) =
        new_session(&surface_client_full, "surface-client-full");
    assert_ne!(
        surface_client_init.json()["result"]["instructions"],
        second_init.json()["result"]["instructions"]
    );
    let surface_client_tools = list_tools(&surface_client_full, &surface_client_sid);
    assert!(surface_client_tools.contains(&"trace_state_init".to_string()));
    assert!(!surface_client_tools.contains(&"mine_sessions".to_string()));

    // Local cosmiconfig file overrides the global section (replace `tools`).
    fs::write(
        daemon.second.join(".trace-mcp.json"),
        r#"{"tools": {"preset": "full", "instructions_verbosity": "none"}}"#,
    )
    .unwrap();
    let (local_init, local_sid) = new_session(&second_target, "preset-local");
    assert_eq!(local_init.json()["result"]["instructions"], "");
    let local_tools = list_tools(&second_target, &local_sid);
    assert!(local_tools.contains(&"trace_state_init".to_string()));
    assert!(local_tools.contains(&"mine_sessions".to_string()));

    // `?preset=` beats the local config too.
    let (_, local_query_sid) =
        new_session(&format!("{second_target}&preset=minimal"), "local-query");
    let local_query_tools = list_tools(&second_target, &local_query_sid);
    assert!(!local_query_tools.contains(&"trace_state_init".to_string()));
}

#[test]
fn startup_sweeps_orphaned_session_dbs_only() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, _root, _base| {
            let index = data_dir.join("index");
            fs::create_dir_all(&index).unwrap();
            // Dead owner → orphan.
            let dead = index.join("oldproj-session-00c0ffee.db");
            let conn = rusqlite::Connection::open(&dead).unwrap();
            conn.execute_batch(
                "CREATE TABLE server_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);\
                 INSERT INTO server_state (key, value) VALUES ('pid', '999999999');",
            )
            .unwrap();
            drop(conn);
            fs::write(index.join("oldproj-session-00c0ffee.db-wal"), b"wal").unwrap();
            // Live owner (this test process) → kept.
            let live = index.join("liveproj-session-0000beef.db");
            let conn = rusqlite::Connection::open(&live).unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE server_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);\
                 INSERT INTO server_state (key, value) VALUES ('pid', '{}');",
                std::process::id()
            ))
            .unwrap();
            drop(conn);
            // Fresh empty file → kept; non-session project DB → kept.
            fs::write(index.join("fresh-session-0000aaaa.db"), b"").unwrap();
            fs::write(index.join("proj-abcdef12.db"), b"").unwrap();
        },
    );
    daemon.wait_startup();
    let index = daemon.data_dir.join("index");
    wait_until(Duration::from_secs(3), || {
        !index.join("oldproj-session-00c0ffee.db").exists()
    });
    assert!(!index.join("oldproj-session-00c0ffee.db-wal").exists());
    assert!(index.join("liveproj-session-0000beef.db").exists());
    assert!(index.join("fresh-session-0000aaaa.db").exists());
    assert!(index.join("proj-abcdef12.db").exists());
}

#[test]
fn mcp_routes_registered_subproject_from_topology_read_mostly() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, _base| {
            fs::create_dir_all(data_dir).unwrap();
            fs::write(
                data_dir.join(".config.json"),
                r#"{"auto_register": {"mode": "never"}}"#,
            )
            .unwrap();
            write_registry(data_dir, &[root]);
            let sub = root.join("fair-front");
            copy_fixture("daemon/second", &sub);
            let conn = rusqlite::Connection::open(data_dir.join("topology.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE subprojects (id INTEGER PRIMARY KEY, repo_root TEXT NOT NULL);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO subprojects (repo_root) VALUES (?1)",
                [sub.to_string_lossy().as_ref()],
            )
            .unwrap();
        },
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    let sub_root = daemon
        .root
        .join("fair-front")
        .to_string_lossy()
        .into_owned();
    daemon.wait_project_ready(&root);

    // A session inside the nested subproject routes to the subproject root
    // (deeper than the registered container) and is served read-mostly — even
    // though auto_register.mode is "never".
    let nested = format!("{sub_root}/src");
    let target = project_query("/mcp", &nested);
    let (resp, sid) = daemon.mcp_initialize(
        &target,
        &[("Accept", "application/json")],
        "subproject-client",
        "2025-06-18",
    );
    assert_eq!(resp.status, 200, "{}", resp.text());
    let sid = sid.expect("session id");
    assert_eq!(daemon.clients().last().unwrap()["project"], sub_root);
    let instructions = resp.json()["result"]["instructions"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(!instructions.contains("Notice: trace-mcp registered and indexed"));

    // Nothing was written to registry.json.
    let registry: Value =
        serde_json::from_str(&fs::read_to_string(daemon.data_dir.join("registry.json")).unwrap())
            .unwrap();
    assert!(registry["projects"].get(&sub_root).is_none());
    assert!(registry["projects"].get(&root).is_some());

    // The subproject runtime becomes resident and answers tools/list.
    wait_until(Duration::from_secs(5), || {
        daemon.health()["projects"]
            .as_array()
            .map(|projects| {
                projects.iter().any(|project| {
                    project["root"] == sub_root.as_str()
                        && project["status"] == "ready"
                        && project["resident"] == true
                })
            })
            .unwrap_or(false)
    });
    let list = daemon.request_json_with_headers(
        "POST",
        &target,
        &[("mcp-session-id", sid.as_str())],
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    );
    assert_eq!(list.status, 200, "{}", list.text());
    let names = tools_list_names(&list.json());
    assert!(names.contains(&"search".to_string()));

    // The read-mostly index DB lives under `index/ephemeral` (TS
    // `getDbPath(root, { ephemeral: true })`), never in `index/` beside
    // registry-backed projects.
    let ephemeral_dir = daemon.data_dir.join("index").join("ephemeral");
    let dbs: Vec<_> = fs::read_dir(&ephemeral_dir)
        .expect("ephemeral index dir")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "db"))
        .collect();
    assert_eq!(dbs.len(), 1, "one read-mostly index DB: {dbs:?}");
}
