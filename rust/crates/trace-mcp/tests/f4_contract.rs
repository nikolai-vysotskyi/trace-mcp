// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F4 contract tests: framework + advanced tool families.
//!
//! Fixtures live in `rust/fixtures/f4-repo/`; snapshots are `f4_*.json` under
//! `rust/fixtures/contracts/`. Volatile timestamps are normalized before the
//! snapshot comparison.

use serde_json::{json, Map, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_testkit::{assert_contract_matches, TempDir};

fn setup() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("f4-contract", "f4-repo");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 7);
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    (tmp, server)
}

fn call(server: &Server, name: &str, args: Value) -> (bool, Value) {
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }))
        .expect("tools/call response");
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content");
    let payload: Value = serde_json::from_str(text).expect("tool payload is JSON");
    (is_error, payload)
}

fn ok(server: &Server, name: &str, args: Value) -> Value {
    let (is_error, payload) = call(server, name, args);
    assert!(!is_error, "{name} failed: {payload}");
    payload
}

fn assert_error(server: &Server, name: &str, args: Value, code: &str) -> Value {
    let (is_error, payload) = call(server, name, args);
    assert!(is_error, "{name} expected error, got {payload}");
    assert_eq!(payload["error"]["code"], code, "{name}: {payload}");
    payload
}

fn normalize_timestamps(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                if matches!(
                    key.as_str(),
                    "captured_at" | "lastActiveMs" | "recorded_at" | "outputPath"
                ) {
                    *child = json!("<timestamp>");
                } else {
                    normalize_timestamps(child);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_timestamps(item);
            }
        }
        _ => {}
    }
}

#[test]
fn f4_tools_list_matches_manifest_contract() {
    let (_tmp, server) = setup();
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    // WP-C navigation + WP-F2 memory tools register first; WP-F4 appends last.
    assert_eq!(
        &tools[..3]
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        &["get_outline", "get_symbol", "search"]
    );
    // WP-C navigation + WP-F2 memory tools register first; WP-F4 follows, then
    // later families (e.g. WP-F1 core/projects/git) append after it. Locate
    // the F4 block by its first tool instead of assuming it is last.
    let f4_start = tools
        .iter()
        .position(|t| t["name"] == "get_component_tree")
        .expect("WP-F4 tool block start");
    let f4: Vec<Value> = tools[f4_start..f4_start + 59].to_vec();
    assert_eq!(f4.len(), 59);
    assert_eq!(f4[0]["name"], "get_component_tree");
    for tool in &f4 {
        assert!(tool["description"].as_str().unwrap().len() > 40);
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    assert_contract_matches("f4_tools_list.json", &Value::Array(f4));
}

#[test]
fn f4_find_usages_contract() {
    let (_tmp, server) = setup();
    let login = "src/auth.ts::AuthService::login#method";
    let payload = ok(&server, "find_usages", json!({ "symbol_id": login }));
    assert_contract_matches("f4_find_usages.json", &payload);
    assert_eq!(payload["target"]["symbol_id"], login);
    assert!(payload["total"].as_i64().unwrap() >= 1);
    let refs = payload["references"].as_array().unwrap();
    assert!(refs.iter().any(|r| r["edge_type"] == "calls"
        && r["symbol"]["symbol_id"] == "src/session.ts::startSession#function"));
    assert_eq!(payload["resolution_tiers"]["ast_inferred"], 1);
    assert_eq!(payload["_meta"]["confidence"], 0.8);
    assert_eq!(payload["_meta"]["confidence_signals"]["top_gap"], 1.0);

    let minimal = ok(
        &server,
        "find_usages",
        json!({ "symbol_id": login, "detail_level": "minimal" }),
    );
    assert_contract_matches("f4_find_usages_minimal.json", &minimal);
    assert_eq!(minimal["detail_level"], "minimal");

    let file_level = ok(
        &server,
        "find_usages",
        json!({ "file_path": "src/auth.ts", "limit": 10 }),
    );
    assert_contract_matches("f4_find_usages_file.json", &file_level);
    assert!(file_level["target"]["file"] == "src/auth.ts");

    assert_error(&server, "find_usages", json!({}), "invalid_input");
    assert_error(
        &server,
        "find_usages",
        json!({ "symbol_id": "nope::missing#function" }),
        "not_found",
    );
    assert_error(
        &server,
        "find_usages",
        json!({ "symbol_id": login, "limit": 0 }),
        "invalid_input",
    );
}

#[test]
fn f4_call_graph_contract() {
    let (_tmp, server) = setup();
    let login = "src/auth.ts::AuthService::login#method";
    let payload = ok(
        &server,
        "get_call_graph",
        json!({ "symbol_id": login, "depth": 2 }),
    );
    assert_contract_matches("f4_call_graph.json", &payload);
    assert_eq!(payload["root"]["name"], "login");
    assert_eq!(payload["max_depth"], 2);
    let calls = payload["root"]["calls"].as_array().unwrap();
    assert!(calls.iter().any(|c| c["name"] == "formatEmail"));
    assert!(calls.iter().any(|c| c["name"] == "signToken"));
    let called_by = payload["root"]["called_by"].as_array().unwrap();
    assert!(called_by.iter().any(|c| c["name"] == "startSession"));

    let shallow = ok(
        &server,
        "get_call_graph",
        json!({ "fqn": "AuthService.login", "depth": 1 }),
    );
    assert_eq!(shallow["max_depth"], 1);
    assert_error(
        &server,
        "get_call_graph",
        json!({ "symbol_id": "nope" }),
        "not_found",
    );
}

#[test]
fn f4_get_tests_for_contract() {
    let (_tmp, server) = setup();
    let payload = ok(
        &server,
        "get_tests_for",
        json!({ "symbol_id": "src/auth.ts::AuthService::login#method" }),
    );
    assert_contract_matches("f4_tests_for.json", &payload);
    assert_eq!(payload["total"], 1);
    assert_eq!(payload["tests"][0]["test_file"], "src/auth.test.ts");
    assert_eq!(payload["tests"][0]["confidence"], "import_and_call");
    assert!(payload.get("fell_back_to_file_level").is_none());

    let file_level = ok(
        &server,
        "get_tests_for",
        json!({ "file_path": "src/auth.ts" }),
    );
    assert_contract_matches("f4_tests_for_file.json", &file_level);
    assert_error(&server, "get_tests_for", json!({}), "invalid_input");
}

#[test]
fn f4_search_text_contract() {
    let (_tmp, server) = setup();
    let payload = ok(&server, "search_text", json!({ "query": "login" }));
    assert_contract_matches("f4_search_text.json", &payload);
    assert!(payload["total_matches"].as_i64().unwrap() >= 2);
    assert!(payload["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["file"] == "src/auth.ts"));

    let flat = ok(
        &server,
        "search_text",
        json!({ "query": "login", "grouping": "flat", "context_lines": 1 }),
    );
    assert_contract_matches("f4_search_text_flat.json", &flat);
    assert!(flat["matches"].is_array());

    let regex = ok(
        &server,
        "search_text",
        json!({ "query": "sign[A-Z]\\w+", "is_regex": true, "language": "typescript" }),
    );
    assert!(regex["total_matches"].as_i64().unwrap() >= 1);

    let empty = ok(
        &server,
        "search_text",
        json!({ "query": "zzz_absent_token_zzz" }),
    );
    assert_contract_matches("f4_search_text_empty.json", &empty);
    assert_eq!(empty["evidence"]["verdict"], "not_found");

    assert_error(
        &server,
        "search_text",
        json!({ "query": "x", "is_regex": true, "timeout_ms": -1 }),
        "invalid_input",
    );
    assert_error(&server, "search_text", json!({}), "invalid_input");
}

#[test]
fn f4_traverse_graph_and_graph_query_contract() {
    let (_tmp, server) = setup();
    let start = "src/auth.ts::AuthService::login#method";
    let traversed = ok(
        &server,
        "traverse_graph",
        json!({
            "start_symbol_id": start,
            "direction": "both",
            "max_depth": 1,
            "max_nodes": 50
        }),
    );
    assert_contract_matches("f4_traverse_graph.json", &traversed);
    let names: Vec<&str> = traversed["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["name"].as_str())
        .collect();
    assert!(names.contains(&"login"));
    assert!(names.contains(&"startSession"));
    assert!(names.contains(&"signToken"));

    let by_file = ok(
        &server,
        "traverse_graph",
        json!({ "start_file_path": "src/session.ts", "direction": "incoming", "max_depth": 1 }),
    );
    assert_eq!(by_file["start"]["kind"], "file");
    assert_eq!(by_file["start"]["id"], "src/session.ts");

    let graph = ok(
        &server,
        "graph_query",
        json!({ "query": "How does startSession flow to signToken?", "depth": 3 }),
    );
    assert_contract_matches("f4_graph_query.json", &graph);
    assert_eq!(graph["intent"], "path");
    assert!(graph["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["name"] == "signToken"));
    assert!(graph["mermaid"].as_str().unwrap().starts_with("graph LR"));

    let sql = assert_error(
        &server,
        "graph_query",
        json!({ "query": "SELECT * FROM symbols WHERE kind = 'method'" }),
        "invalid_input",
    );
    assert!(sql["error"]["message"].as_str().unwrap().contains("SQL"));
    let missing = assert_error(
        &server,
        "graph_query",
        json!({ "query": "what depends on ZzzNotASymbol" }),
        "not_found",
    );
    assert!(missing["error"]["message"]
        .as_str()
        .unwrap()
        .contains("ZzzNotASymbol"));
    assert_error(&server, "traverse_graph", json!({}), "invalid_input");
    assert_error(
        &server,
        "traverse_graph",
        json!({ "start_symbol_id": "missing#function" }),
        "not_found",
    );
}

#[test]
fn f4_snapshots_contract() {
    let (_tmp, server) = setup();
    let conn = server.context().store.connection();
    let base = ok(&server, "snapshot_graph", json!({ "name": "f4-base" }));
    assert_eq!(base["name"], "f4-base");
    assert_eq!(base["summary"]["files"], 7);
    assert_eq!(base["summary"]["symbols"], 16);
    let mut base_snapshot = base.clone();
    normalize_timestamps(&mut base_snapshot);
    assert_contract_matches("f4_snapshot_graph.json", &base_snapshot);

    conn.execute(
        "UPDATE named_graph_snapshots SET captured_at = '2020-01-01T00:00:00.000Z' WHERE name = 'f4-base'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO files (path, language, indexed_at) VALUES ('src/extra.ts', 'typescript', datetime('now'))",
        [],
    )
    .unwrap();
    let head = ok(&server, "snapshot_graph", json!({ "name": "f4-head" }));
    assert_eq!(head["summary"]["files"], 8);

    let mut listed = ok(&server, "list_graph_snapshots", json!({}));
    normalize_timestamps(&mut listed);
    assert_contract_matches("f4_list_graph_snapshots.json", &listed);
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["snapshots"][0]["name"], "f4-head");

    let mut diff = ok(
        &server,
        "diff_graph_snapshots",
        json!({ "base": "f4-base", "head": "f4-head" }),
    );
    normalize_timestamps(&mut diff);
    assert_contract_matches("f4_diff_graph_snapshots.json", &diff);
    assert_eq!(diff["files"]["net"], 1);
    assert_eq!(diff["files"]["added"], 1);

    assert_error(
        &server,
        "diff_graph_snapshots",
        json!({ "base": "f4-base", "head": "no-such" }),
        "not_found",
    );
    assert_error(&server, "snapshot_graph", json!({}), "invalid_input");
}

#[test]
fn f4_export_diagram_visualize_contract() {
    let (tmp, server) = setup();
    let graphml = ok(
        &server,
        "export_graph",
        json!({ "format": "graphml", "max_nodes": 100 }),
    );
    assert_contract_matches("f4_export_graph.json", &graphml);
    assert!(graphml["content"]
        .as_str()
        .unwrap()
        .starts_with("<?xml version=\"1.0\""));
    assert!(graphml["node_count"].as_i64().unwrap() >= 10);
    assert!(graphml["edge_count"].as_i64().unwrap() >= 8);

    let cypher = ok(&server, "export_graph", json!({ "format": "cypher" }));
    assert!(cypher["content"].as_str().unwrap().contains("CREATE (:"));
    let obsidian = ok(&server, "export_graph", json!({ "format": "obsidian" }));
    assert!(obsidian["content"].as_str().unwrap().contains("<!--FILE:"));
    assert_error(
        &server,
        "export_graph",
        json!({ "format": "svg" }),
        "invalid_input",
    );

    let diagram = ok(
        &server,
        "get_dependency_diagram",
        json!({ "scope": "src/", "depth": 1, "max_nodes": 10 }),
    );
    assert_contract_matches("f4_dependency_diagram.json", &diagram);
    assert_eq!(diagram["format"], "mermaid");
    assert!(diagram["nodes"].as_i64().unwrap() > 0);
    let dot = ok(
        &server,
        "get_dependency_diagram",
        json!({ "scope": "src/", "depth": 1, "max_nodes": 10, "format": "dot" }),
    );
    assert_contract_matches("f4_dependency_diagram_dot.json", &dot);
    assert!(dot["diagram"].as_str().unwrap().starts_with("digraph G"));

    let out = tmp.join("viz/f4-graph.html");
    let mut visualized = ok(
        &server,
        "visualize_graph",
        json!({ "scope": "src/", "depth": 1, "output": out.display().to_string() }),
    );
    assert_eq!(visualized["outputPath"], out.display().to_string());
    normalize_timestamps(&mut visualized);
    assert_contract_matches("f4_visualize_graph.json", &visualized);
    assert!(out.is_file());
    assert!(visualized["nodes"].as_i64().unwrap() > 0);
    assert_error(
        &server,
        "visualize_graph",
        json!({ "scope": "does-not-exist/" }),
        "invalid_input",
    );
    assert_error(
        &server,
        "get_dependency_diagram",
        json!({}),
        "invalid_input",
    );

    // Depth expansion: depth=2 reaches files two hops from the seed file.
    let shallow = ok(
        &server,
        "get_dependency_diagram",
        json!({ "scope": "src/session.ts", "depth": 1, "max_nodes": 10 }),
    );
    let deep = ok(
        &server,
        "get_dependency_diagram",
        json!({ "scope": "src/session.ts", "depth": 2, "max_nodes": 10 }),
    );
    assert!(
        deep["nodes"].as_i64().unwrap() > shallow["nodes"].as_i64().unwrap(),
        "shallow={shallow} deep={deep}"
    );
    assert!(deep["diagram"].as_str().unwrap().contains("token.ts"));

    // Symlink output must not be followed or overwritten.
    #[cfg(unix)]
    {
        let target = tmp.join("symlink-target.txt");
        let link = tmp.join("symlink-viz.html");
        std::fs::write(&target, "unchanged").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_error(
            &server,
            "visualize_graph",
            json!({ "scope": "src/", "output": link.display().to_string() }),
            "invalid_input",
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "unchanged");
    }
}

fn symbol_id(conn: &rusqlite::Connection, symbol_id: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM symbols WHERE symbol_id = ?1",
        [symbol_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn file_id(conn: &rusqlite::Connection, path: &str) -> i64 {
    conn.query_row("SELECT id FROM files WHERE path = ?1", [path], |r| r.get(0))
        .unwrap()
}

fn edge_type_id(conn: &rusqlite::Connection, name: &str) -> i64 {
    conn.query_row("SELECT id FROM edge_types WHERE name = ?1", [name], |r| {
        r.get(0)
    })
    .unwrap()
}

fn node_id(conn: &rusqlite::Connection, node_type: &str, ref_id: i64) -> i64 {
    conn.execute(
        "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)",
        rusqlite::params![node_type, ref_id],
    )
    .unwrap();
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        rusqlite::params![node_type, ref_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn seed_framework_metadata(server: &Server) {
    let conn = server.context().store.connection();
    // Components + renders_component edge (AuthService -> Badge).
    let auth_file = file_id(conn, "src/auth.ts");
    let badge_file = file_id(conn, "src/ui/Badge.ts");
    conn.execute(
        "INSERT INTO components (file_id, name, kind, props, emits, framework) \
         VALUES (?1, 'AuthScreen', 'sfc', '{\"email\":\"string\"}', '[\"submit\"]', 'vue')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO components (file_id, name, kind, framework) \
         VALUES (?1, 'Badge', 'sfc', 'vue')",
        [badge_file],
    )
    .unwrap();
    let auth_class = symbol_id(conn, "src/auth.ts::AuthService#class");
    let badge_class = symbol_id(conn, "src/ui/Badge.ts::Badge#class");
    conn.execute(
        "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, resolved, resolution_tier) \
         VALUES (?1, ?2, ?3, 1, 'ast_resolved')",
        rusqlite::params![
            node_id(conn, "symbol", auth_class),
            node_id(conn, "symbol", badge_class),
            edge_type_id(conn, "renders_component")
        ],
    )
    .unwrap();

    // Request route with middleware + controllerRef.
    let login_sym = symbol_id(conn, "src/auth.ts::AuthService::login#method");
    conn.execute(
        "INSERT INTO routes (method, uri, name, controller_symbol_id, middleware, file_id, line) \
         VALUES ('GET', '/api/login', 'auth.login', ?1, '{\"middleware\":[\"auth\",\"throttle\"],\"controllerRef\":\"AuthService::login\"}', ?2, 10)",
        rusqlite::params![login_sym, auth_file],
    )
    .unwrap();
    // Placeholder routes: :param, {param}, <int:param>.
    conn.execute(
        "INSERT INTO routes (method, uri, name, middleware, file_id, line) \
         VALUES ('GET', '/api/users/:id', 'auth.user', '{\"middleware\":[\"auth\"]}', ?1, 11)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, middleware, file_id, line) \
         VALUES ('GET', '/api/orders/{orderId}', 'orders.get', '{\"middleware\":[\"throttle\"]}', ?1, 12)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, middleware, file_id, line) \
         VALUES ('GET', '/api/items/<int:pk>', 'items.get', '{\"middleware\":[\"auth\"]}', ?1, 13)",
        [auth_file],
    )
    .unwrap();
    // Zustand / Redux state stores + dispatch.
    conn.execute(
        "INSERT INTO routes (method, uri, name, handler, metadata, file_id) \
         VALUES ('STORE', 'zustand:authStore', 'useAuthStore', 'useAuthStore', '{\"stateFields\":[\"token\"]}', ?1)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, file_id) \
         VALUES ('DISPATCH', 'action:auth/login', NULL, ?1)",
        [auth_file],
    )
    .unwrap();

    // Migrations + ORM model/association.
    conn.execute(
        "INSERT INTO migrations (file_id, table_name, operation, columns, timestamp) \
         VALUES (?1, 'users', 'create', '[{\"name\":\"id\",\"type\":\"integer\",\"primary\":true},{\"name\":\"email\",\"type\":\"string\",\"nullable\":false}]', '2026-01-01')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, metadata) \
         VALUES (?1, 'User', 'sequelize', 'users', '[{\"name\":\"id\",\"type\":\"integer\"},{\"name\":\"email\",\"type\":\"string\"}]', '{}')",
        [auth_file],
    )
    .unwrap();
    let user_model_id: i64 = conn
        .query_row("SELECT id FROM orm_models WHERE name = 'User'", [], |r| {
            r.get(0)
        })
        .unwrap();
    conn.execute(
        "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, kind, options, file_id) \
         VALUES (?1, NULL, 'Post', 'has_many', '{\"as\":\"posts\"}', ?2)",
        rusqlite::params![user_model_id, auth_file],
    )
    .unwrap();

    // React Native screens + navigation edge.
    conn.execute(
        "INSERT INTO rn_screens (file_id, name, component_path, navigator_type, deep_link, metadata) \
         VALUES (?1, 'ProfileScreen', 'ProfileScreen', 'stack', 'app://profile', '{\"navigationCalls\":[\"SettingsScreen\"],\"platformSpecific\":{\"ios\":\"ProfileScreen.ios\"},\"nativeModules\":[\"Camera\"]}')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO rn_screens (file_id, name, component_path, navigator_type, metadata) \
         VALUES (?1, 'SettingsScreen', 'SettingsScreen', 'stack', '{}')",
        [auth_file],
    )
    .unwrap();
    let profile_id: i64 = conn
        .query_row(
            "SELECT id FROM rn_screens WHERE name = 'ProfileScreen'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let settings_id: i64 = conn
        .query_row(
            "SELECT id FROM rn_screens WHERE name = 'SettingsScreen'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let profile_node = node_id(conn, "rn_screen", profile_id);
    let settings_node = node_id(conn, "rn_screen", settings_id);
    conn.execute(
        "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, resolved, resolution_tier) \
         VALUES (?1, ?2, ?3, 1, 'ast_resolved')",
        rusqlite::params![
            profile_node,
            settings_node,
            edge_type_id(conn, "rn_navigates_to")
        ],
    )
    .unwrap();

    // Event edge: startSession dispatches AuthService.
    let start_session = symbol_id(conn, "src/session.ts::startSession#function");
    let auth_class = symbol_id(conn, "src/auth.ts::AuthService#class");
    conn.execute(
        "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, resolved, resolution_tier) \
         VALUES (?1, ?2, ?3, 1, 'ast_resolved')",
        rusqlite::params![
            node_id(conn, "symbol", start_session),
            node_id(conn, "symbol", auth_class),
            edge_type_id(conn, "dispatches")
        ],
    )
    .unwrap();
}

#[test]
fn f4_framework_metadata_contract() {
    let (_tmp, server) = setup();
    seed_framework_metadata(&server);

    let tree = ok(
        &server,
        "get_component_tree",
        json!({ "component_path": "src/auth.ts", "depth": 3 }),
    );
    assert_contract_matches("f4_component_tree.json", &tree);
    assert_eq!(tree["root"]["name"], "AuthScreen");
    assert_eq!(tree["totalComponents"], 2);
    assert_eq!(tree["root"]["children"][0]["name"], "Badge");

    let flow = ok(
        &server,
        "get_request_flow",
        json!({ "url": "/api/login", "method": "GET" }),
    );
    assert_contract_matches("f4_request_flow.json", &flow);
    assert_eq!(flow["steps"][0]["type"], "route");
    assert!(flow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["type"] == "middleware"));
    assert!(flow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["type"] == "controller"));
    let brace_flow = ok(
        &server,
        "get_request_flow",
        json!({ "url": "/api/orders/{orderId}", "method": "GET" }),
    );
    assert_contract_matches("f4_request_flow_brace.json", &brace_flow);
    assert_eq!(brace_flow["steps"][0]["type"], "route");
    assert_eq!(
        brace_flow["steps"][0]["details"]["uri"],
        "/api/orders/{orderId}"
    );
    assert!(brace_flow["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["type"] == "middleware" && s["name"] == "throttle"));

    assert_error(
        &server,
        "get_request_flow",
        json!({ "url": "/api/missing", "method": "GET" }),
        "not_found",
    );

    let chain = ok(
        &server,
        "get_middleware_chain",
        json!({ "url": "/api/login" }),
    );
    assert_contract_matches("f4_middleware_chain.json", &chain);
    assert_eq!(chain["url"], "/api/login");
    assert_eq!(chain["chain"].as_array().unwrap().len(), 2);

    for (url, expected_route, expected_mw) in [
        ("/api/users/42", "/api/users/:id", "auth"),
        ("/api/orders/99", "/api/orders/{orderId}", "throttle"),
        ("/api/items/7", "/api/items/<int:pk>", "auth"),
    ] {
        let matched = ok(&server, "get_middleware_chain", json!({ "url": url }));
        assert_eq!(matched["chain"][0]["name"], expected_mw, "{url}: {matched}");
        assert_eq!(
            matched["chain"][0]["path"], expected_route,
            "{url}: {matched}"
        );
    }

    let schema = ok(&server, "get_schema", json!({ "table_name": "users" }));
    assert_contract_matches("f4_schema.json", &schema);
    assert_eq!(schema["tables"][0]["tableName"], "users");
    assert_eq!(schema["ormSchemas"][0]["name"], "User");

    let all_schema = ok(&server, "get_schema", json!({}));
    assert_eq!(all_schema["tables"].as_array().unwrap().len(), 1);

    let model = ok(
        &server,
        "get_model_context",
        json!({ "model_name": "User" }),
    );
    assert_contract_matches("f4_model_context.json", &model);
    assert_eq!(model["model"]["name"], "User");
    assert_eq!(model["relationships"][0]["relatedModel"], "Post");

    let nav = ok(&server, "get_navigation_graph", json!({}));
    assert_contract_matches("f4_navigation_graph.json", &nav);
    assert_eq!(nav["totalScreens"], 2);
    assert_eq!(nav["screens"][0]["navigatesTo"][0], "SettingsScreen");

    let screen = ok(
        &server,
        "get_screen_context",
        json!({ "screen_name": "Profile" }),
    );
    assert_contract_matches("f4_screen_context.json", &screen);
    assert_eq!(screen["screen"], "ProfileScreen");
    assert_eq!(screen["nativeModulesUsed"][0], "Camera");

    let events = ok(
        &server,
        "get_event_graph",
        json!({ "event_name": "AuthService" }),
    );
    assert_contract_matches("f4_event_graph.json", &events);
    assert_eq!(events["events"][0]["name"], "AuthService");
    assert_eq!(
        events["events"][0]["dispatchers"][0]["name"],
        "startSession"
    );

    let stores = ok(&server, "get_state_stores", json!({}));
    assert_contract_matches("f4_state_stores.json", &stores);
    assert_eq!(stores["totalStores"], 1);
    assert_eq!(stores["stores"][0]["type"], "zustand");
    assert_eq!(stores["totalDispatches"], 1);

    // Livewire/Nova/Middleware not found paths are clear errors.
    assert_error(
        &server,
        "get_livewire_context",
        json!({ "component_name": "MissingComponent" }),
        "not_found",
    );
    assert_error(
        &server,
        "get_nova_resource",
        json!({ "resource_name": "MissingResource" }),
        "not_found",
    );
    assert_error(
        &server,
        "get_module_graph",
        json!({ "module_name": "AppModule" }),
        "not_found",
    );
    assert_error(
        &server,
        "get_di_tree",
        json!({ "service_name": "MissingService" }),
        "not_found",
    );
}

#[test]
fn f4_workspace_and_intent_contract() {
    let (_tmp, server) = setup();
    {
        let conn = server.context().store.connection();
        conn.execute(
            "UPDATE files SET workspace = 'app' WHERE path IN ('src/auth.ts','src/session.ts')",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE files SET workspace = 'core' WHERE path IN ('src/token.ts','src/utils/format.ts')",
            [],
        )
        .unwrap();
        conn.execute("UPDATE edges SET is_cross_ws = 1", [])
            .unwrap();
    }
    let map = ok(&server, "get_workspace_map", json!({}));
    assert_contract_matches("f4_workspace_map.json", &map);
    assert_eq!(map["workspaces"].as_array().unwrap().len(), 2);
    assert!(map["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["from"] == "app" && d["to"] == "core"));

    let impact = ok(
        &server,
        "get_cross_workspace_impact",
        json!({ "workspace": "core" }),
    );
    assert_contract_matches("f4_cross_workspace_impact.json", &impact);
    assert_eq!(impact["workspace"], "core");
    assert!(!impact["public_api"].as_array().unwrap().is_empty());
    assert_eq!(impact["cross_workspace_edges"], 5);
    assert_eq!(impact["consumed_by"]["app"]["count"], 2);
    assert!(impact["depends_on"].as_object().unwrap().is_empty());

    let no_deps = ok(
        &server,
        "get_workspace_map",
        json!({ "include_dependencies": false }),
    );
    assert!(no_deps.get("dependencies").is_none());

    let domain_map = ok(&server, "get_domain_map", json!({}));
    assert_contract_matches("f4_domain_map.json", &domain_map);
    assert!(domain_map["stats"]["totalDomains"].as_i64().unwrap() >= 1);

    let domain_context = ok(
        &server,
        "get_domain_context",
        json!({ "domain": "authentication" }),
    );
    assert_contract_matches("f4_domain_context.json", &domain_context);
    assert_eq!(domain_context["domain"]["name"], "authentication");

    let cross = ok(&server, "get_cross_domain_deps", json!({}));
    assert_contract_matches("f4_cross_domain_deps.json", &cross);
    assert!(cross["dependencies"].is_array());

    let intent = ok(
        &server,
        "query_by_intent",
        json!({ "query": "AuthService", "limit": 5 }),
    );
    assert_contract_matches("f4_query_by_intent.json", &intent);
    assert!(!intent["symbols"].as_array().unwrap().is_empty());
    assert_error(
        &server,
        "get_domain_context",
        json!({ "domain": "no-such-domain" }),
        "not_found",
    );
    assert_error(&server, "query_by_intent", json!({}), "invalid_input");
}

#[test]
fn f4_health_trends_and_dataflow_contract() {
    let (_tmp, server) = setup();
    {
        let conn = server.context().store.connection();
        for (date, bug, complexity) in [
            ("2026-01-01T00:00:00Z", 0.70, 3.0),
            ("2026-01-02T00:00:00Z", 0.65, 3.0),
            ("2026-01-03T00:00:00Z", 0.60, 3.0),
            ("2026-01-04T00:00:00Z", 0.35, 2.0),
            ("2026-01-05T00:00:00Z", 0.30, 2.0),
            ("2026-01-06T00:00:00Z", 0.25, 2.0),
        ] {
            conn.execute(
                "INSERT INTO pi_health_history (file_path, recorded_at, bug_score, complexity_avg, coupling_ce, churn_per_week, test_coverage) \
                 VALUES ('src/auth.ts', ?1, ?2, ?3, 0.25, 1.5, 0.5)",
                rusqlite::params![date, bug, complexity],
            )
            .unwrap();
        }
    }
    let trends = ok(
        &server,
        "get_health_trends",
        json!({ "file_path": "src/auth.ts" }),
    );
    assert_contract_matches("f4_health_trends.json", &trends);
    assert_eq!(trends["trend"], "improving");
    assert_eq!(trends["data_points"].as_array().unwrap().len(), 6);
    assert_error(&server, "get_health_trends", json!({}), "invalid_input");

    let dataflow = ok(
        &server,
        "get_dataflow",
        json!({ "symbol_id": "src/auth.ts::normalizeEmail#function" }),
    );
    assert_contract_matches("f4_dataflow.json", &dataflow);
    assert_eq!(dataflow["symbol"]["name"], "normalizeEmail");
    assert!(dataflow["parameters"][0]["flows_to"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["target"] == "formatEmail"));
    assert_eq!(dataflow["returns"][0]["sources"][0], "email");
    assert_error(
        &server,
        "get_dataflow",
        json!({ "symbol_id": "src/auth.ts::AuthService#class" }),
        "invalid_input",
    );
    assert_error(&server, "get_dataflow", json!({}), "not_found");
}

#[test]
fn f4_deferred_tools_report_clear_unsupported_errors() {
    let (_tmp, server) = setup();
    let mut out = Map::new();
    for (name, args) in [
        ("get_service_map", json!({})),
        ("get_subproject_graph", json!({})),
        ("subproject_add_repo", json!({ "repo_path": "/tmp/x" })),
        ("get_runtime_profile", json!({ "symbol_id": "x" })),
        ("get_endpoint_analytics", json!({ "uri": "/x" })),
        ("discover_hermes_sessions", json!({})),
        ("predict_bugs", json!({})),
        ("detect_drift", json!({})),
        ("get_tech_debt", json!({})),
        ("assess_change_risk", json!({ "file_path": "src/auth.ts" })),
        ("get_graph_timeline", json!({})),
        (
            "get_file_health_timeline",
            json!({ "file_path": "src/auth.ts" }),
        ),
        (
            "discover_claude_sessions",
            json!({ "add_as_subprojects": true }),
        ),
    ] {
        let payload = assert_error(&server, name, args, "unsupported");
        out.insert(name.to_string(), payload);
    }
    assert_contract_matches("f4_deferred_errors.json", &Value::Object(out));
}

#[test]
fn f4_domain_builder_classifies_beyond_sample_cap() {
    let (_tmp, server) = setup();
    let conn = server.context().store.connection();
    let auth_file: i64 = conn
        .query_row("SELECT id FROM files WHERE path = 'src/auth.ts'", [], |r| {
            r.get(0)
        })
        .unwrap();
    for i in 0..520 {
        conn.execute(
            "INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) \
             VALUES (?1, ?2, ?3, 'function', 0, 0, 1, 1)",
            rusqlite::params![
                auth_file,
                format!("src/auth.ts::payments_{i}#function"),
                format!("payments_{i}")
            ],
        )
        .unwrap();
    }
    let map = ok(&server, "get_domain_map", json!({}));
    assert!(
        map["stats"]["mappedSymbols"].as_i64().unwrap() >= 520,
        "{map}"
    );
    assert!(
        map["domains"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "payments"),
        "{map}"
    );
}

#[test]
fn f4_symbol_prefix_resolution_escapes_like_wildcards() {
    let (_tmp, server) = setup();
    {
        let conn = server.context().store.connection();
        let auth_file: i64 = conn
            .query_row("SELECT id FROM files WHERE path = 'src/auth.ts'", [], |r| {
                r.get(0)
            })
            .unwrap();
        for symbol_id in [
            "src/auth.ts::payments_1#function",
            "src/auth.ts::paymentsX1#function",
        ] {
            conn.execute(
                "INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) \
                 VALUES (?1, ?2, ?3, 'function', 0, 0, 1, 1)",
                rusqlite::params![
                    auth_file,
                    symbol_id,
                    symbol_id.rsplit("::").next().unwrap().split('#').next().unwrap()
                ],
            )
            .unwrap();
        }
    }
    let payload = ok(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/auth.ts::payments_1" }),
    );
    assert_eq!(
        payload["target"]["symbol_id"],
        "src/auth.ts::payments_1#function"
    );
}
