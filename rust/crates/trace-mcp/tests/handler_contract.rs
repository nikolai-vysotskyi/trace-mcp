// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Handler-level contract tests for the Rust MCP server: JSON-RPC envelopes,
//! `initialize`, `tools/list`, `tools/call` payloads against the recorded
//! contract snapshots in `rust/fixtures/contracts/`.

use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, LATEST_PROTOCOL_VERSION};
use trace_testkit::{assert_contract_matches, read_contract_json, TempDir};

fn setup() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("mcp-contract", "sample-repo");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 8);
    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();
    (tmp, server)
}

fn request(server: &Server, id: i64, method: &str, params: Value) -> Value {
    let mut msg = json!({ "jsonrpc": "2.0", "id": id, "method": method });
    if !params.is_null() {
        msg["params"] = params;
    }
    server
        .handle_message(&msg)
        .unwrap_or_else(|| panic!("expected a response for {method}"))
}

fn call_tool(server: &Server, name: &str, args: Value) -> (bool, Value) {
    let response = request(
        server,
        1,
        "tools/call",
        json!({ "name": name, "arguments": args }),
    );
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content");
    let payload: Value = serde_json::from_str(text).expect("tool payload is JSON");
    (is_error, payload)
}

#[test]
fn initialize_matches_contract_snapshot() {
    let (_tmp, server) = setup();
    let response = request(
        &server,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "contract-test", "version": "1.0" }
        }),
    );
    let result = &response["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "trace");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["capabilities"]["tools"].is_object());
    assert_contract_matches("initialize.json", result);
}

#[test]
fn initialize_negotiates_protocol_versions() {
    let (_tmp, server) = setup();
    for supported in ["2025-06-18", "2025-03-26", "2024-11-05"] {
        let response = request(
            &server,
            1,
            "initialize",
            json!({ "protocolVersion": supported }),
        );
        assert_eq!(response["result"]["protocolVersion"], supported);
    }
    // Unknown / missing requested version falls back to the latest.
    for params in [
        json!({ "protocolVersion": "1999-01-01" }),
        json!({}),
        Value::Null,
    ] {
        let response = request(&server, 1, "initialize", params);
        assert_eq!(
            response["result"]["protocolVersion"],
            LATEST_PROTOCOL_VERSION
        );
    }
}

#[test]
fn notifications_and_unknown_notifications_produce_no_response() {
    let (_tmp, server) = setup();
    assert!(server
        .handle_message(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .is_none());
    assert!(server
        .handle_message(
            &json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": {} })
        )
        .is_none());
    assert!(server
        .handle_message(&json!({ "jsonrpc": "2.0", "method": "no/such/notification" }))
        .is_none());
    // handle_line leaves no trailing newline and returns None for notifications.
    assert!(server
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());
}

#[test]
fn tools_list_matches_contract_snapshot() {
    let (_tmp, server) = setup();
    let response = request(&server, 2, "tools/list", Value::Null);
    let result = &response["result"];
    let tools = result["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.starts_with(&[
        "get_outline",
        "get_symbol",
        "search",
        "get_related_symbols",
        "get_change_impact",
        "get_context_bundle",
        "get_task_context",
        "get_changed_symbols",
        "get_type_hierarchy",
        "get_implementations",
    ]));
    // WP-F4 registers the framework + advanced families after the slice and
    // memory/knowledge tool families.
    assert!(names.contains(&"find_usages"));
    assert!(names.contains(&"get_call_graph"));
    assert!(names.contains(&"search_text"));
    for expected in [
        "get_index_health",
        "reindex",
        "embed_repo",
        "verify_index",
        "repair_index",
        "register_edit",
        "get_minimal_context",
        "get_project_map",
        "get_env_vars",
        "list_projects",
        "call_project_tool",
        "get_git_churn",
        "get_risk_hotspots",
        "get_dead_code",
        "scan_security",
        "detect_antipatterns",
        "scan_code_smells",
        "detect_ast_clones",
        "taint_analysis",
        "generate_sbom",
        "get_artifacts",
        "plan_batch_change",
        "get_complexity_report",
        "check_rename",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
    for tool in tools {
        assert!(tool["description"].as_str().unwrap().len() > 40);
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    // The recorded snapshot covers the tools merged before F3 (WP-C + WP-F2);
    // assert it remains the stable prefix of the expanded registry.
    let recorded = read_contract_json("tools_list.json");
    let recorded_tools = recorded["tools"].as_array().unwrap();
    assert_eq!(&tools[..recorded_tools.len()], recorded_tools.as_slice());
}

#[test]
fn get_outline_matches_contract_snapshot_and_details() {
    let (tmp, server) = setup();
    let (is_error, payload) = call_tool(&server, "get_outline", json!({ "path": "src/auth.ts" }));
    assert!(!is_error);
    assert_contract_matches("get_outline_auth.json", &payload);

    // Absolute path folds to the repo-relative spelling.
    let abs = tmp.join("src/auth.ts").display().to_string();
    let (is_error, payload_abs) = call_tool(&server, "get_outline", json!({ "path": abs }));
    assert!(!is_error);
    assert_eq!(payload_abs["path"], "src/auth.ts");
    assert_eq!(payload_abs["symbols"].as_array().unwrap().len(), 13);

    // Unique suffix also resolves (`auth.ts` → `src/auth.ts`).
    let (is_error, payload_suffix) =
        call_tool(&server, "get_outline", json!({ "path": "auth.ts" }));
    assert!(!is_error);
    assert_eq!(payload_suffix["path"], "src/auth.ts");

    // detail_level=minimal compacts rows to { name, kind, line }.
    let (is_error, minimal) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/auth.ts", "detail_level": "minimal" }),
    );
    assert!(!is_error);
    let first = &minimal["symbols"][0];
    assert!(first.get("name").is_some());
    assert!(first.get("line").is_some());
    assert!(first.get("symbolId").is_none());

    // PHP outline carries namespace-qualified fqns and ordered lines.
    let (is_error, php) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "app/Models/User.php" }),
    );
    assert!(!is_error);
    assert_eq!(php["language"], "php");
    let symbols = php["symbols"].as_array().unwrap();
    assert!(symbols
        .iter()
        .any(|s| s["symbolId"] == "app/Models/User.php::User#class"));
    assert!(symbols
        .iter()
        .any(|s| s["symbolId"] == "app/Models/User.php::User::find#method"));
    let lines: Vec<i64> = symbols
        .iter()
        .filter_map(|s| s["lineStart"].as_i64())
        .collect();
    assert!(lines.windows(2).all(|w| w[0] <= w[1]), "{lines:?}");
}

#[test]
fn get_outline_reports_not_found_and_unsupported_options() {
    let (_tmp, server) = setup();

    let (is_error, payload) =
        call_tool(&server, "get_outline", json!({ "path": "src/missing.ts" }));
    assert!(is_error);
    assert_eq!(payload["error"]["code"], "not_found");

    let (is_error, payload) = call_tool(&server, "get_outline", json!({}));
    assert!(is_error);
    assert_eq!(payload["error"]["code"], "invalid_input");

    // `nested: true` is now supported: with no qualifying large symbol the
    // outline keeps the same rows (and still carries freshness metadata).
    let (is_error, payload) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/auth.ts", "nested": true }),
    );
    assert!(!is_error);
    assert_eq!(payload["path"], "src/auth.ts");
    assert_eq!(payload["symbols"].as_array().unwrap().len(), 13);
}

#[test]
fn get_symbol_matches_contract_snapshot_and_flexible_lookup() {
    let (tmp, server) = setup();
    let symbol_id = "src/auth.ts::AuthService::login#method";
    let (is_error, payload) = call_tool(&server, "get_symbol", json!({ "symbol_id": symbol_id }));
    assert!(!is_error);
    assert_contract_matches("get_symbol_login.json", &payload);
    assert!(payload["source"]
        .as_str()
        .unwrap()
        .contains("signToken(user.id)"));

    // FQN lookup resolves to the same symbol.
    let (is_error, by_fqn) =
        call_tool(&server, "get_symbol", json!({ "fqn": "AuthService.login" }));
    assert!(!is_error);
    assert_eq!(by_fqn["symbol_id"], symbol_id);

    // Shorthand `file::Class::method` (no #kind) resolves via prefix.
    let (is_error, shorthand) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::AuthService::login" }),
    );
    assert!(!is_error);
    assert_eq!(shorthand["symbol_id"], symbol_id);

    // PHP fqn lookup.
    let (is_error, php) = call_tool(
        &server,
        "get_symbol",
        json!({ "fqn": "App\\Models\\User::find" }),
    );
    assert!(!is_error);
    assert_eq!(php["kind"], "method");
    assert_eq!(php["file"], "app/Models/User.php");
    assert!(php["source"].as_str().unwrap().contains("$this->hydrate"));

    // max_lines truncation contract.
    let (is_error, truncated) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": symbol_id, "max_lines": 2 }),
    );
    assert!(!is_error);
    assert_eq!(truncated["truncated"], true);
    assert!(truncated["source"]
        .as_str()
        .unwrap()
        .ends_with("\n// ... truncated"));
    assert_eq!(truncated["source"].as_str().unwrap().lines().count(), 3);

    // Absolute path still indexes lookup via symbol id; unknown → not_found.
    let (is_error, missing) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "does/not::exist#function" }),
    );
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");

    // Missing both inputs maps to NOT_FOUND('unknown') like the TS tool.
    let (is_error, invalid) = call_tool(&server, "get_symbol", json!({}));
    assert!(is_error);
    assert_eq!(invalid["error"]["code"], "not_found");

    // Source slice matches the fixture on disk byte-for-byte.
    let file = std::fs::read_to_string(tmp.join("src/auth.ts")).unwrap();
    let source = payload["source"].as_str().unwrap();
    assert!(file.contains(source));
}

#[test]
fn search_matches_contract_snapshot_and_supports_filters() {
    let (_tmp, server) = setup();
    let (is_error, payload) = call_tool(&server, "search", json!({ "query": "login" }));
    assert!(!is_error);
    assert_contract_matches("search_login.json", &payload);
    assert_eq!(payload["total"], 1);
    assert_eq!(payload["search_mode"], "fts");
    assert_eq!(payload["mode"], "single");
    assert_eq!(
        payload["items"][0]["symbol_id"],
        "src/auth.ts::AuthService::login#method"
    );

    // kind / language / file_pattern filters.
    let (_, by_kind) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "kind": "method" }),
    );
    assert_eq!(by_kind["total"], 1);
    let (_, wrong_kind) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "kind": "function" }),
    );
    assert_eq!(wrong_kind["total"], 0);

    let (_, by_lang) = call_tool(
        &server,
        "search",
        json!({ "query": "find", "language": "php" }),
    );
    assert!(by_lang["total"].as_i64().unwrap() >= 1);
    let (_, wrong_lang) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "language": "php" }),
    );
    assert_eq!(wrong_lang["total"], 0);

    let (_, by_glob) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "file_pattern": "src/*.ts" }),
    );
    assert_eq!(by_glob["total"], 1);
    let (_, no_glob) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "file_pattern": "app/**" }),
    );
    assert_eq!(no_glob["total"], 0);

    // A plain filename without wildcards matches anywhere in the path
    // (mirrors TS filePatternToLike); wildcard patterns keep their semantics.
    let (_, by_basename) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "file_pattern": "auth.ts" }),
    );
    assert_eq!(by_basename["total"], 1);

    // Pagination and minimal detail level.
    let (_, all_users) = call_tool(&server, "search", json!({ "query": "User", "limit": 50 }));
    assert!(all_users["total"].as_i64().unwrap() >= 2);
    let (_, page) = call_tool(
        &server,
        "search",
        json!({ "query": "User", "limit": 1, "offset": 1 }),
    );
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["total"], all_users["total"]);

    let (_, minimal) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "detail_level": "minimal" }),
    );
    let item = &minimal["items"][0];
    assert_eq!(item["name"], "login");
    assert!(item.get("symbol_id").is_none());

    // mode=flat returns raw BM25 hits normalized to 0..1.
    let (is_error, flat) = call_tool(
        &server,
        "search",
        json!({ "query": "login", "mode": "flat", "semantic": "off" }),
    );
    assert!(!is_error);
    assert_eq!(flat["total"], 1);
    assert_eq!(flat["mode"], "flat");
    assert_eq!(flat["search_mode"], "flat");
    assert_eq!(flat["items"][0]["score"], 1.0);
}

#[test]
fn search_accepts_former_unsupported_params_and_rejects_invalid_input() {
    let (_tmp, server) = setup();
    // Every search parameter that used to return `unsupported` now answers a
    // normal payload (see trace-mcp/tests/search_contract.rs for full parity).
    for (args, needle) in [
        (json!({ "query": "login", "mode": "tiered" }), "tiered"),
        (json!({ "query": "login", "fuzzy": true }), "fuzzy"),
        (json!({ "query": "login", "semantic": "on" }), "semantic on"),
        (
            json!({ "query": "login", "semantic": "only" }),
            "semantic only",
        ),
        (json!({ "query": "login", "fusion": true }), "fusion"),
        (
            json!({ "query": "login", "retriever": "lexical" }),
            "retriever",
        ),
        (
            json!({ "query": "login", "decorator": "Injectable" }),
            "decorator",
        ),
    ] {
        let (is_error, payload) = call_tool(&server, "search", args);
        assert!(!is_error, "expected success for {needle}: {payload}");
        assert!(payload.is_object(), "expected JSON object for {needle}");
    }

    // Validation errors (including invalid enum values).
    for args in [
        json!({}),
        json!({ "query": "" }),
        json!({ "query": "x", "limit": 0 }),
        json!({ "query": "x", "limit": 9999 }),
        json!({ "query": "x", "offset": -1 }),
        json!({ "query": "x", "kind": 5 }),
        json!({ "query": "x", "mode": "grep" }),
        json!({ "query": "x", "retriever": "bm25" }),
        json!({ "query": "x", "semantic": "bogus" }),
        json!({ "query": "x", "fuzzy_threshold": 2.0 }),
        json!({ "query": "x", "max_edit_distance": 0 }),
        json!({ "query": "x", "detail_level": "medium" }),
    ] {
        let label = args.clone();
        let (is_error, payload) = call_tool(&server, "search", args);
        assert!(is_error, "expected invalid_input for {label}");
        assert_eq!(payload["error"]["code"], "invalid_input", "{payload}");
    }
}

#[test]
fn jsonrpc_protocol_errors_and_misc_methods() {
    let (_tmp, server) = setup();

    // Parse error (invalid JSON line).
    let parse_err: Value =
        serde_json::from_str(&server.handle_line("not json at all").unwrap()).unwrap();
    assert_eq!(parse_err["error"]["code"], -32700);
    assert!(parse_err["id"].is_null());

    // Unknown method → -32601; ping → {}.
    let unknown = request(&server, 7, "does/not/exist", Value::Null);
    assert_eq!(unknown["error"]["code"], -32601);
    assert_eq!(unknown["id"], 7);
    let pong = request(&server, 8, "ping", Value::Null);
    assert_eq!(pong["result"], json!({}));

    // Unknown tool → JSON-RPC -32602 with available list.
    let response = request(
        &server,
        9,
        "tools/call",
        json!({ "name": "nope_tool", "arguments": {} }),
    );
    assert_eq!(response["error"]["code"], -32602);
    assert!(response["error"]["data"]["available"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "get_outline"));

    // Missing tool name → -32602.
    let response = request(&server, 10, "tools/call", json!({}));
    assert_eq!(response["error"]["code"], -32602);

    // Non-object arguments → tool error result (isError), not a protocol error.
    let response = request(
        &server,
        11,
        "tools/call",
        json!({ "name": "get_outline", "arguments": [1, 2] }),
    );
    assert_eq!(response["result"]["isError"], true);

    // Resources and prompts are served from the real registries (WP-G).
    let resources = request(&server, 12, "resources/list", Value::Null);
    assert_eq!(
        resources["result"],
        read_contract_json("g_resources_list.json")
    );
    let templates = request(&server, 13, "resources/templates/list", Value::Null);
    assert_eq!(
        templates["result"],
        read_contract_json("g_resource_templates_list.json")
    );
    let prompts = request(&server, 14, "prompts/list", Value::Null);
    assert_eq!(prompts["result"]["prompts"].as_array().unwrap().len(), 6);

    // Request without method → -32600.
    let invalid = server
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 15 }))
        .unwrap();
    assert_eq!(invalid["error"]["code"], -32600);
}

#[test]
fn handler_round_trip_line_is_single_line_json() {
    let (_tmp, server) = setup();
    let line = server
        .handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
        .unwrap();
    assert!(
        !line.contains('\n'),
        "stdio framing requires single-line JSON"
    );
    let value: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(value["jsonrpc"], "2.0");
    assert_eq!(value["id"], 1);
    let contract = read_contract_json("tools_list.json");
    let recorded_tools = contract["tools"].as_array().unwrap();
    let listed_tools = value["result"]["tools"].as_array().unwrap();
    assert_eq!(
        &listed_tools[..recorded_tools.len()],
        recorded_tools.as_slice()
    );
}
