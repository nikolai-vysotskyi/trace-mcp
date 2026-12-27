// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Contract tests for the WP-C navigation tool family:
//! `get_outline` (nested + decorators), `get_symbol` (flexible + git verify),
//! `get_related_symbols`, `get_change_impact`, `get_context_bundle`,
//! `get_task_context`, `get_changed_symbols`, `get_type_hierarchy` and
//! `get_implementations`.

use std::path::Path;
use std::process::Command;

use serde_json::{json, Value};

use trace_core::{EdgeSpec, NodeRef};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_store::Store;
use trace_testkit::{assert_contract_matches, write_file, TempDir};

fn index_and_server(tag: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture(tag, "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    assert_eq!(report.files_indexed, 6);
    let server = full_server(&tmp);
    (tmp, server)
}

fn full_server(tmp: &TempDir) -> Server {
    let mut options = ServerOptions::from_env();
    options.preset = Some("full".to_string());
    Server::with_options(tmp.path(), tmp.db_path(), options).unwrap()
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

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.email=test@example.com", "-c", "user.name=Test"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}\n{}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

// ── get_outline ─────────────────────────────────────────────────────────────

#[test]
fn get_outline_projects_decorators_freshness_and_minimal() {
    let (tmp, server) = index_and_server("nav-outline");
    let (is_error, payload) = call_tool(&server, "get_outline", json!({ "path": "src/auth.ts" }));
    assert!(!is_error, "{payload}");
    assert_contract_matches("wp_c_get_outline_auth.json", &payload);

    let symbols = payload["symbols"].as_array().unwrap();
    let class = symbols
        .iter()
        .find(|s| s["symbolId"] == "src/auth.ts::AuthService#class")
        .expect("AuthService");
    assert_eq!(class["decorators"], json!(["Injectable"]));
    let login = symbols
        .iter()
        .find(|s| s["symbolId"] == "src/auth.ts::AuthService::login#method")
        .expect("login");
    assert_eq!(login["decorators"], json!(["Log"]));
    assert_eq!(payload["_freshness"], "fresh");
    assert_eq!(payload["_meta"]["verdict"], "found");
    assert_eq!(payload["_meta"]["reasons"], json!([]));
    assert!(
        payload["_meta"]["coverage"]["indexed_files"]
            .as_i64()
            .unwrap()
            >= 6
    );
    assert!(payload.get("_hints").is_none());

    // Minimal detail drops freshness/meta and compacts rows.
    let (is_error, minimal) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/auth.ts", "detail_level": "minimal" }),
    );
    assert!(!is_error);
    assert_eq!(minimal["detail_level"], "minimal");
    assert!(minimal.get("_freshness").is_none());
    assert_eq!(
        minimal["_meta"],
        json!({ "verdict": "found", "reasons": [] })
    );
    let first = &minimal["symbols"][0];
    assert!(first.get("name").is_some());
    assert!(first.get("line").is_some());
    assert!(first.get("symbolId").is_none());

    // Absolute path folds to relative.
    let abs = tmp.join("src/auth.ts").display().to_string();
    let (is_error, abs_payload) = call_tool(&server, "get_outline", json!({ "path": abs }));
    assert!(!is_error, "{abs_payload}");
    assert_eq!(abs_payload["path"], "src/auth.ts");
}

#[test]
fn get_outline_nested_expansion_and_suffix_resolution() {
    let (_tmp, server) = index_and_server("nav-outline-nested");

    let (is_error, plain) = call_tool(&server, "get_outline", json!({ "path": "src/big.ts" }));
    assert!(!is_error);
    let plain_symbols = plain["symbols"].as_array().unwrap();
    assert_eq!(plain_symbols.len(), 1);
    assert_eq!(
        plain_symbols[0]["symbolId"],
        "src/big.ts::processBatch#function"
    );

    let (is_error, nested) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/big.ts", "nested": true }),
    );
    assert!(!is_error, "{nested}");
    assert_contract_matches("wp_c_get_outline_big_nested.json", &nested);
    let rows = nested["symbols"].as_array().unwrap();
    assert!(rows.len() >= 3, "expected parent + nested rows: {rows:?}");
    let parent_id = "src/big.ts::processBatch#function";
    let map_row = rows
        .iter()
        .find(|r| r["name"] == "mapItem")
        .expect("mapItem nested");
    assert_eq!(map_row["kind"], "arrow_function");
    assert_eq!(map_row["parentId"], parent_id);
    assert_eq!(map_row["depth"], 1);
    assert_eq!(
        map_row["symbolId"],
        "src/big.ts::processBatch#function::nested@3"
    );
    assert!(map_row.get("fqn").is_none());
    assert!(map_row.get("signature").is_none());
    let flush_row = rows
        .iter()
        .find(|r| r["name"] == "flushAll")
        .expect("flushAll nested");
    assert_eq!(flush_row["kind"], "function");
    assert_eq!(flush_row["depth"], 1);

    // Threshold above the parent span disables expansion.
    let (is_error, high) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/big.ts", "nested": true, "min_loc_for_nesting": 1000 }),
    );
    assert!(!is_error);
    assert_eq!(high["symbols"].as_array().unwrap().len(), 1);

    // Unique suffix resolution.
    let (is_error, suffix) = call_tool(&server, "get_outline", json!({ "path": "auth.ts" }));
    assert!(!is_error);
    assert_eq!(suffix["path"], "src/auth.ts");

    // Missing file and invalid args.
    let (is_error, missing) = call_tool(&server, "get_outline", json!({ "path": "src/nope.ts" }));
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");
    let (is_error, invalid) = call_tool(&server, "get_outline", json!({}));
    assert!(is_error);
    assert_eq!(invalid["error"]["code"], "invalid_input");
}

// ── get_symbol ──────────────────────────────────────────────────────────────

#[test]
fn get_outline_nested_expands_python_and_go_functions() {
    let tmp = TempDir::from_fixture("nav-outline-pygo", "wp-c");
    let mut py = String::from(
        "def process_items(items):\n    def inner(x):\n        return x + 1\n    total = 0\n",
    );
    for i in 0..110 {
        py.push_str(&format!("    # padding {i}\n"));
    }
    py.push_str("    return total\n");
    write_file(tmp.path(), "src/batch.py", &py);

    let mut go = String::from(
        "package main\n\nfunc processGo(items []int) int {\n\tinner := func(x int) int {\n\t\treturn x + 1\n\t}\n\ttotal := 0\n",
    );
    for i in 0..110 {
        go.push_str(&format!("\t// padding {i}\n"));
    }
    go.push_str("\treturn total\n}\n");
    write_file(tmp.path(), "src/batch.go", &go);

    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let server = full_server(&tmp);

    let (is_error, py_outline) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/batch.py", "nested": true }),
    );
    assert!(!is_error, "{py_outline}");
    let py_rows = py_outline["symbols"].as_array().unwrap();
    let py_parent = py_rows
        .iter()
        .find(|r| r["name"] == "process_items")
        .expect("python parent");
    let py_parent_id = py_parent["symbolId"].as_str().unwrap();
    assert!(
        py_rows.iter().any(|r| r["name"] == "inner"
            && r["kind"] == "function"
            && r["depth"] == 1
            && r["parentId"] == py_parent_id),
        "missing nested python function: {py_outline}"
    );

    let (is_error, go_outline) = call_tool(
        &server,
        "get_outline",
        json!({ "path": "src/batch.go", "nested": true }),
    );
    assert!(!is_error, "{go_outline}");
    let go_rows = go_outline["symbols"].as_array().unwrap();
    let go_parent = go_rows
        .iter()
        .find(|r| r["name"] == "processGo")
        .expect("go parent");
    let go_parent_id = go_parent["symbolId"].as_str().unwrap();
    assert!(
        go_rows.iter().any(|r| r["kind"] == "function_expression"
            && r["depth"] == 1
            && r["parentId"] == go_parent_id),
        "missing nested go func literal: {go_outline}"
    );
}

#[test]
fn get_symbol_flexible_lookup_and_contract() {
    let (tmp, server) = index_and_server("nav-symbol");
    let symbol_id = "src/auth.ts::AuthService::login#method";
    let (is_error, payload) = call_tool(&server, "get_symbol", json!({ "symbol_id": symbol_id }));
    assert!(!is_error, "{payload}");
    assert_contract_matches("wp_c_get_symbol_login.json", &payload);
    assert!(payload["source"].as_str().unwrap().contains("this.check"));
    assert!(payload.get("_hints").is_none());
    assert_eq!(payload["_meta"]["verdict"], "found");
    assert_eq!(payload["_meta"]["reasons"], json!([]));
    // summary is null in the index and must be omitted from the payload.
    assert!(payload.get("summary").is_none());

    // FQN lookup, shorthand, bare unique name, dotted shorthand.
    let (_, by_fqn) = call_tool(&server, "get_symbol", json!({ "fqn": "AuthService.login" }));
    assert_eq!(by_fqn["symbol_id"], symbol_id);
    let (_, shorthand) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::AuthService::login" }),
    );
    assert_eq!(shorthand["symbol_id"], symbol_id);
    let (_, bare) = call_tool(&server, "get_symbol", json!({ "symbol_id": "normalize" }));
    assert_eq!(bare["symbol_id"], "src/auth.ts::normalize#function");
    let (_, kindless) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::AuthService" }),
    );
    assert_eq!(kindless["symbol_id"], "src/auth.ts::AuthService#class");
    // Absolute file part inside the project folds to the indexed relative id.
    let abs_id = format!("{}/src/auth.ts::AuthService#class", tmp.path().display());
    let (_, from_abs) = call_tool(&server, "get_symbol", json!({ "symbol_id": abs_id }));
    assert_eq!(from_abs["symbol_id"], "src/auth.ts::AuthService#class");

    // max_lines truncation.
    let (_, truncated) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": symbol_id, "max_lines": 2 }),
    );
    assert_eq!(truncated["truncated"], true);
    assert!(truncated["source"]
        .as_str()
        .unwrap()
        .ends_with("\n// ... truncated"));
    assert_eq!(truncated["source"].as_str().unwrap().lines().count(), 3);

    // Unknown and missing input.
    let (is_error, missing) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/nope.ts::Ghost#function" }),
    );
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");
    assert!(missing["error"]["message"]
        .as_str()
        .unwrap()
        .contains("is not in the index"));
    let (is_error, unknown) = call_tool(&server, "get_symbol", json!({}));
    assert!(is_error);
    assert_eq!(unknown["error"]["code"], "not_found");
    assert!(unknown["error"]["message"]
        .as_str()
        .unwrap()
        .contains("'unknown' is not in the index"));
}

#[test]
fn get_symbol_verify_against_git_detects_mismatch_and_skips_without_git() {
    let tmp = TempDir::from_fixture("nav-symbol-git", "wp-c");
    // No git repo yet: verify is silently skipped.
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let server = full_server(&tmp);
    let (_, no_git) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::normalize#function", "verify_against_git": true }),
    );
    assert!(no_git.get("git_mismatch").is_none());

    // Turn the fixture into a git repo, commit, re-index, then edit on disk.
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "init"]);
    let options = IndexOptions::new(tmp.path(), tmp.db_path()).force(true);
    index_repository(&options).unwrap();
    let server = full_server(&tmp);

    let (_, matching) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::normalize#function", "verify_against_git": true }),
    );
    assert!(matching.get("git_mismatch").is_none());

    let path = tmp.join("src/auth.ts");
    let original = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        original.replace("return value.trim();", "return value.trim().toLowerCase();"),
    )
    .unwrap();
    let (_, mismatched) = call_tool(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::normalize#function", "verify_against_git": true }),
    );
    assert_eq!(mismatched["git_mismatch"], true);
}

// ── get_related_symbols ─────────────────────────────────────────────────────

fn seed_shared_importer_edges(store: &Store) {
    store
        .insert_edges(&[
            EdgeSpec::new(
                NodeRef::File("src/api.ts".into()),
                NodeRef::File("src/orders.ts".into()),
                "esm_imports",
            ),
            EdgeSpec::new(
                NodeRef::File("src/api.ts".into()),
                NodeRef::File("src/utils/format.ts".into()),
                "esm_imports",
            ),
        ])
        .unwrap();
}

#[test]
fn get_related_symbols_scores_colocation_and_shared_importers() {
    let tmp = TempDir::from_fixture("nav-related", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    {
        let store = Store::open(tmp.db_path()).unwrap();
        seed_shared_importer_edges(&store);
    }
    let server = full_server(&tmp);
    let (is_error, payload) = call_tool(
        &server,
        "get_related_symbols",
        json!({ "symbol_id": "src/orders.ts::applyDiscount#function" }),
    );
    assert!(!is_error, "{payload}");
    assert_contract_matches("wp_c_get_related_symbols.json", &payload);
    assert_eq!(payload["target"]["name"], "applyDiscount");
    let related = payload["related"].as_array().unwrap();
    assert!(!related.is_empty());
    let money = related
        .iter()
        .find(|r| r["name"] == "formatMoney")
        .expect("formatMoney related via shared importer");
    assert_eq!(money["signals"]["shared_importers"], json!(1));
    assert_eq!(money["score"], json!(0.5));
    let sibling = related
        .iter()
        .find(|r| r["name"] == "OrderService")
        .expect("co-located sibling");
    assert_eq!(sibling["signals"]["co_location"], json!(1));
    assert_eq!(sibling["score"], json!(0.3));
    // Sorted desc by score.
    let scores: Vec<f64> = related
        .iter()
        .map(|r| r["score"].as_f64().unwrap())
        .collect();
    assert!(scores.windows(2).all(|w| w[0] >= w[1]), "{scores:?}");

    // max_results caps.
    let (_, capped) = call_tool(
        &server,
        "get_related_symbols",
        json!({ "symbol_id": "src/orders.ts::applyDiscount#function", "max_results": 1 }),
    );
    assert_eq!(capped["related"].as_array().unwrap().len(), 1);

    let (is_error, missing) = call_tool(
        &server,
        "get_related_symbols",
        json!({ "symbol_id": "nope#x" }),
    );
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");
}

// ── get_change_impact ───────────────────────────────────────────────────────

#[test]
fn get_change_impact_dependents_risk_and_modes() {
    let tmp = TempDir::from_fixture("nav-impact", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    {
        let store = Store::open(tmp.db_path()).unwrap();
        // Mark checkout as covered by a test file so hasTests/affectedTests
        // enrich like the TS contract expects.
        store
            .insert_edges(&[
                EdgeSpec::new(
                    NodeRef::File("src/utils/format.ts".into()),
                    NodeRef::Symbol("src/orders.ts::OrderService::checkout#method".into()),
                    "test_covers",
                ),
                EdgeSpec::new(
                    NodeRef::File("src/utils/format.ts".into()),
                    NodeRef::File("src/orders.ts".into()),
                    "test_covers",
                ),
            ])
            .unwrap();
    }
    let server = full_server(&tmp);
    let symbol_id = "src/orders.ts::OrderService::checkout#method";
    let (is_error, payload) = call_tool(
        &server,
        "get_change_impact",
        json!({ "symbol_id": symbol_id }),
    );
    assert!(!is_error, "{payload}");
    assert_contract_matches("wp_c_get_change_impact_checkout.json", &payload);
    assert_eq!(payload["target"]["symbolId"], symbol_id);
    assert_eq!(payload["target"]["symbolName"], "checkout");
    assert_eq!(payload["target"]["kind"], "method");
    assert_eq!(
        payload["totalAffected"],
        payload["dependents"].as_array().unwrap().len()
    );
    let dep_paths: Vec<&str> = payload["dependents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert!(dep_paths.contains(&"src/api.ts"), "{dep_paths:?}");
    assert_eq!(payload["affectedTests"]["total"], 1);
    assert_eq!(payload["affectedTests"]["files"][0], "src/utils/format.ts");
    assert!(!payload["_hints"].as_array().unwrap().is_empty());

    // Diff-aware symbol_ids mode echoes scopedToSymbols.
    let (is_error, scoped) = call_tool(
        &server,
        "get_change_impact",
        json!({ "symbol_ids": [symbol_id] }),
    );
    assert!(!is_error);
    assert_eq!(scoped["scopedToSymbols"], json!([symbol_id]));

    // File mode starts from every symbol + file node; target class is the
    // primary symbol.
    let (is_error, file_mode) = call_tool(
        &server,
        "get_change_impact",
        json!({ "file_path": "src/orders.ts" }),
    );
    assert!(!is_error);
    assert_eq!(file_mode["target"]["path"], "src/orders.ts");
    assert_eq!(file_mode["target"]["kind"], "class");

    // Isolated target: empty result plus methodology + empty note.
    let (is_error, isolated) = call_tool(
        &server,
        "get_change_impact",
        json!({ "symbol_id": "src/utils/format.ts::clamp#function" }),
    );
    assert!(!is_error);
    assert_eq!(isolated["totalAffected"], 0);
    assert_eq!(isolated["dependents"], json!([]));
    assert_eq!(isolated["risk"]["level"], "low");
    assert!(isolated.get("_methodology").is_some());
    assert_contract_matches("wp_c_get_change_impact_isolated.json", &isolated);

    // decorator_filter excludes undecorated dependents.
    let (_, filtered) = call_tool(
        &server,
        "get_change_impact",
        json!({ "symbol_id": symbol_id, "decorator_filter": "Log" }),
    );
    assert_eq!(filtered["totalAffected"], 0);

    // depth / max_dependents limits.
    let (_, depth1) = call_tool(
        &server,
        "get_change_impact",
        json!({ "symbol_id": symbol_id, "depth": 1, "max_dependents": 1 }),
    );
    assert!(depth1["totalAffected"].as_i64().unwrap() <= 1);

    // Error cases.
    let (is_error, missing) = call_tool(
        &server,
        "get_change_impact",
        json!({ "symbol_id": "no::such::symbol#x" }),
    );
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");
    let (is_error, empty) = call_tool(&server, "get_change_impact", json!({}));
    assert!(is_error);
    assert_eq!(empty["error"]["code"], "invalid_input");
    assert!(empty["error"]["message"]
        .as_str()
        .unwrap()
        .contains("No file_path, symbol_id, fqn, or symbol_ids provided"));
    let (is_error, traversal) = call_tool(
        &server,
        "get_change_impact",
        json!({ "file_path": "../outside.ts" }),
    );
    assert!(is_error);
    assert_eq!(traversal["error"]["code"], "invalid_input");
    let (is_error, bad_bundle) = call_tool(
        &server,
        "get_change_impact",
        json!({ "bundle": "not-a-handle" }),
    );
    assert!(is_error);
    assert_eq!(bad_bundle["error"]["code"], "invalid_input");
    assert!(bad_bundle["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown observation id"));
}

// ── get_context_bundle ──────────────────────────────────────────────────────

#[test]
fn get_context_bundle_metadata_only_json_and_markdown_content() {
    let tmp = TempDir::from_fixture("nav-bundle", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    {
        // Symbol-level import edge so the dependency collection path runs.
        let store = Store::open(tmp.db_path()).unwrap();
        store
            .insert_edge(&EdgeSpec::new(
                NodeRef::Symbol("src/orders.ts::applyDiscount#function".into()),
                NodeRef::Symbol("src/utils/format.ts::formatMoney#function".into()),
                "imports",
            ))
            .unwrap();
    }
    let server = full_server(&tmp);

    let (is_error, payload) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::applyDiscount#function",
            "include_callers": true,
            "token_budget": 4000
        }),
    );
    assert!(!is_error, "{payload}");
    assert_contract_matches("wp_c_get_context_bundle.json", &payload);
    let primary = &payload["primary"][0];
    assert_eq!(
        primary["symbol_id"],
        "src/orders.ts::applyDiscount#function"
    );
    assert_eq!(primary["detail"], "full");
    assert_eq!(primary["_freshness"], "fresh");
    assert!(
        primary.get("source").is_none(),
        "JSON output has no source bodies"
    );
    let dependencies = payload["dependencies"].as_array().unwrap();
    assert!(dependencies
        .iter()
        .any(|d| d["symbol_id"] == "src/utils/format.ts::formatMoney#function"));
    assert!(dependencies[0].get("source").is_none());
    let callers = payload["callers"].as_array().unwrap();
    assert!(callers
        .iter()
        .any(|c| c["symbol_id"] == "src/orders.ts::OrderService::checkout#method"));
    assert_eq!(payload["_meta"]["confidence"], json!(0.97));
    assert!(payload["totalTokens"].as_i64().unwrap() <= 4000);
    assert_eq!(payload["coverage"]["primary"]["requested"], 1);
    assert_eq!(payload["coverage"]["primary"]["full"], 1);
    assert_eq!(payload["coverage"]["primary"]["degraded"], 0);
    assert_eq!(payload["coverage"]["primary"]["dropped"], 0);
    assert_eq!(payload["coverage"]["primary"]["omitted"], json!([]));
    assert_eq!(payload["coverage"]["dependencies"]["requested"], 1);
    assert_eq!(payload["coverage"]["dependencies"]["full"], 1);
    assert_eq!(payload["coverage"]["callers"]["requested"], 1);
    assert_eq!(payload["coverage"]["callers"]["full"], 1);

    // Markdown output adds `content` with actual source bodies.
    let (is_error, md) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::applyDiscount#function",
            "include_callers": true,
            "token_budget": 4000,
            "output_format": "markdown"
        }),
    );
    assert!(!is_error);
    let content = md["content"].as_str().expect("markdown content");
    assert!(content.contains("=== Primary Symbol ==="));
    assert!(content.contains("return total - (total * percent) / 100;"));
    assert!(content.contains("=== Dependencies ==="));
    assert!(content.contains("toFixed(2)"));
    assert!(content.contains("=== Callers ==="));
    assert!(md["primary"][0].get("source").is_none());

    // Batch inputs deduplicate and containment drops inner bodies.
    let (is_error, batch) = call_tool(
        &server,
        "get_context_bundle",
        json!({ "symbol_ids": [
            "src/orders.ts::OrderService#class",
            "src/orders.ts::OrderService::checkout#method"
        ] }),
    );
    assert!(!is_error);
    assert_eq!(batch["primary"].as_array().unwrap().len(), 2);
    let class_item = batch["primary"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["symbol_id"] == "src/orders.ts::OrderService#class")
        .unwrap();
    assert_eq!(class_item["detail"], "full");

    // Small budget still fits signatures / truncates.
    let (is_error, tiny) = call_tool(
        &server,
        "get_context_bundle",
        json!({ "symbol_id": "src/orders.ts::OrderService#class", "token_budget": 100 }),
    );
    assert!(!is_error);
    assert!(tiny["totalTokens"].as_i64().unwrap() <= 100);

    // Errors.
    let (is_error, empty) = call_tool(&server, "get_context_bundle", json!({}));
    assert!(is_error);
    assert_eq!(empty["error"]["code"], "invalid_input");
    assert!(empty["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Provide symbol_id, symbol_ids, or fqn"));
    let (is_error, missing) = call_tool(
        &server,
        "get_context_bundle",
        json!({ "symbol_id": "src/nope.ts::Ghost#function" }),
    );
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "not_found");
}

// ── get_task_context ────────────────────────────────────────────────────────

#[test]
fn get_task_context_intents_sections_and_quirks() {
    let (_tmp, server) = index_and_server("nav-task");
    let (is_error, payload) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "understand authentication login flow", "token_budget": 4000 }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["intent"], "understand");
    assert_eq!(payload["task"], "understand authentication login flow");
    let sections = payload["sections"].as_object().unwrap();
    for key in ["primary", "dependencies", "callers", "tests", "types"] {
        assert!(sections.contains_key(key), "missing section {key}");
    }
    let primary = payload["sections"]["primary"].as_array().unwrap();
    assert!(!primary.is_empty());
    assert!(payload["seedCount"].as_i64().unwrap() >= 1);
    assert!(
        payload["graphNodesExplored"].as_i64().unwrap() >= payload["seedCount"].as_i64().unwrap()
    );
    let first = &primary[0];
    for key in [
        "symbolId", "name", "kind", "filePath", "score", "detail", "content", "tokens",
    ] {
        assert!(first.get(key).is_some(), "missing item key {key}");
    }
    assert!(matches!(
        first["detail"].as_str().unwrap(),
        "full" | "no_source" | "signature_only"
    ));
    assert!(payload["totalTokens"].as_i64().unwrap() <= 4000);
    // No `_meta` in the current TS flow (handler checks output.symbols).
    assert!(payload.get("_meta").is_none());

    // Intent classification.
    let (_, bugfix) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix bug in login" }),
    );
    assert_eq!(bugfix["intent"], "bugfix");
    let (_, feature) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "add discount feature to checkout" }),
    );
    assert_eq!(feature["intent"], "new_feature");
    let (_, refactor) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "refactor OrderService checkout" }),
    );
    assert_eq!(refactor["intent"], "refactor");

    // include_tests=false empties the tests section.
    let (_, no_tests) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix login bug", "include_tests": false }),
    );
    assert_eq!(no_tests["sections"]["tests"], json!([]));

    // Focus changes seed count only.
    let (_, minimal_focus) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "login authentication", "focus": "minimal" }),
    );
    let (_, broad_focus) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "login authentication", "focus": "broad" }),
    );
    assert!(
        minimal_focus["seedCount"].as_i64().unwrap() <= broad_focus["seedCount"].as_i64().unwrap()
    );

    // Small budget respected.
    let (_, small) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "login authentication flow", "token_budget": 300 }),
    );
    assert!(small["totalTokens"].as_i64().unwrap() <= 300);

    // Stopword-only task => empty result.
    let (_, empty) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "the of and it" }),
    );
    assert_eq!(empty["intent"], "understand");
    assert_eq!(empty["totalTokens"], 0);
    assert_eq!(empty["seedCount"], 0);
    assert_eq!(empty["graphNodesExplored"], 0);
    for key in ["primary", "dependencies", "callers", "tests", "types"] {
        assert_eq!(empty["sections"][key], json!([]));
    }

    // detail_level minimal compacts section items.
    let (_, minimal) = call_tool(
        &server,
        "get_task_context",
        json!({
            "task": "authentication login flow",
            "detail_level": "minimal"
        }),
    );
    assert_eq!(minimal["detail_level"], "minimal");
    let item = &minimal["sections"]["primary"][0];
    let mut keys: Vec<&String> = item.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(keys, vec!["content", "file", "name", "tokens"]);

    // output_format markdown renders the assembled sections + code fences.
    let (_, md) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix login bug", "output_format": "markdown" }),
    );
    assert_eq!(md["format"], "markdown");
    let md_content = md["content"].as_str().unwrap().to_string();
    assert!(
        md_content.starts_with("# Task context: fix login bug"),
        "{md_content}"
    );
    assert!(md_content.contains("_Intent: bugfix_"), "{md_content}");
    assert!(md_content.contains("\n## "), "{md_content}");
    assert!(md_content.contains("```"), "{md_content}");
    assert!(md_content.contains("login"), "{md_content}");
    assert!(
        md_content.len() < 20_000,
        "markdown payload grew to {} chars",
        md_content.len()
    );

    // An unmatched natural-language task still yields a budgeted overview pack
    // instead of the old empty section stub.
    let (_, fallback) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "добавь уровни сложности и сохрани рекорд", "token_budget": 1200 }),
    );
    assert!(!fallback["sections"]["primary"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(fallback["totalTokens"].as_i64().unwrap() > 0);
    assert!(fallback["totalTokens"].as_i64().unwrap() <= 1200);
    assert!(fallback["seedCount"].as_i64().unwrap() <= 5);

    // Validation.
    let (is_error, invalid) = call_tool(&server, "get_task_context", json!({}));
    assert!(is_error);
    assert_eq!(invalid["error"]["code"], "invalid_input");
}

// ── get_task_context: Scenario C regressions (ticket-gate fixture) ────────────

/// Vocabulary the Laravel "ticket gate" fixture is built around (PR #2146):
/// `TicketController::index` + `userHasTicketAccess` + `access_source`, reached via
/// `GET /api/my/tickets` (routes-table `controllerRef`, not a direct edge), plus
/// two test files — one named by the task, one off-target suite whose method
/// names all match the literal `subscription` in the task.
fn ticket_gate_server(tag: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture(tag, "ticket-gate");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    assert!(report.files_indexed >= 7, "fixture not indexed: {report:?}");
    let server = full_server(&tmp);
    (tmp, server)
}

/// Repository-relative paths + names of every item across all sections.
fn task_context_items(payload: &Value) -> Vec<(String, String, String, i64)> {
    let mut out = Vec::new();
    for section in payload["sections"].as_object().unwrap().values() {
        for item in section.as_array().unwrap() {
            out.push((
                item["name"].as_str().unwrap().to_string(),
                item["filePath"].as_str().unwrap().to_string(),
                item["content"].as_str().unwrap().to_string(),
                item["tokens"].as_i64().unwrap(),
            ));
        }
    }
    out
}

#[test]
fn get_task_context_understand_task_with_only_generic_tokens_gets_compact_overview() {
    let (_tmp, server) = ticket_gate_server("nav-task-cy-russian");
    // Russian "understand" task (the Scenario C prompt 1 shape): the only Latin
    // tokens are `Laravel` and `API` (both weak), so nothing matches FTS/entities.
    // The pack must still be a useful, compact overview — not the old empty stub
    // and not the 26 KB caller storm that walking out of a hub model produces.
    let task = "В Laravel-бэкенде мероприятия собирают тикеты, но доступ организатора к контактам \
                тикета ограничен. Найти гейт доступа к контактам тикета: файлы, классы, методы, \
                условия открытия доступа, какие поля ответа API маскируются без доступа.";
    let (is_error, payload) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": task, "token_budget": 8000 }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["intent"], "understand", "{payload}");
    assert_eq!(payload["truncated"], false, "{payload}");
    let primary = payload["sections"]["primary"].as_array().unwrap();
    assert!(
        !primary.is_empty(),
        "understand task returned an empty overview: {payload}"
    );
    let seed_count = payload["seedCount"].as_i64().unwrap();
    assert!((1..=5).contains(&seed_count), "{payload}");
    // Overview fallback is primary-only: no graph walk, so no caller storm.
    assert_eq!(
        payload["graphNodesExplored"].as_i64().unwrap(),
        seed_count,
        "overview fallback must not walk the graph: {payload}"
    );
    let sections = payload["sections"].as_object().unwrap();
    for key in ["dependencies", "callers", "tests", "types"] {
        assert_eq!(
            sections[key].as_array().unwrap().len(),
            0,
            "overview fallback leaked items into {key}: {payload}"
        );
    }
    for item in primary {
        let name = item["name"].as_str().unwrap();
        let kind = item["kind"].as_str().unwrap();
        assert!(
            matches!(kind, "class" | "interface" | "trait" | "enum"),
            "overview should list top-level types, got {kind} {name}: {payload}"
        );
        assert!(!name.starts_with("__module__"), "{payload}");
        let content = item["content"].as_str().unwrap();
        assert!(!content.is_empty(), "empty content for {name}");
        assert!(
            !item["filePath"]
                .as_str()
                .unwrap()
                .contains("PaymentNotificationServiceTest"),
            "off-target test leaked into overview: {payload}"
        );
    }
    let total_tokens = payload["totalTokens"].as_i64().unwrap();
    assert!(total_tokens > 0 && total_tokens <= 8000, "{payload}");
    let sum: i64 = task_context_items(&payload).iter().map(|i| i.3).sum();
    assert_eq!(total_tokens, sum, "totalTokens must match section sums");
    let chars = payload.to_string().chars().count();
    assert!(
        chars <= 9_000,
        "understand overview grew to {chars} chars: {payload}"
    );
}

#[test]
fn get_task_context_named_entities_outrank_off_target_subscription_tests() {
    let (_tmp, server) = ticket_gate_server("nav-task-cy-entities");
    // Scenario C prompt 2: names a route (`GET /api/my/tickets`), a field
    // (`access_source`), a file (`tests/Feature/TicketContactGateTest.php`) and
    // the literal value `subscription` — which every method in the off-target
    // `PaymentNotificationServiceTest` also contains. Before the fix those
    // test bodies filled a 26.7 KB pack with zero `TicketController` items.
    let task = "Расширь гейт доступа к контактам тикетов в бэкенде: доступ должен открываться также \
                администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле access_source \
                со значениями subscription, vip, admin или none. Обнови или добавь feature-тест в \
                tests/Feature/TicketContactGateTest.php";
    let (is_error, payload) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": task, "token_budget": 8000 }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["intent"], "new_feature", "{payload}");
    assert_eq!(payload["truncated"], false, "{payload}");
    assert!(
        payload["seedCount"].as_i64().unwrap() >= 2,
        "expected route/file/identifier seeds: {payload}"
    );

    let primary = payload["sections"]["primary"].as_array().unwrap();
    let primary_names: Vec<&str> = primary
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert!(
        primary_names.contains(&"index"),
        "route hint did not resolve TicketController::index: {primary:?}"
    );
    assert!(
        primary_names.contains(&"TicketController"),
        "controller class missing from primary: {primary:?}"
    );
    let index_item = primary.iter().find(|item| item["name"] == "index").unwrap();
    assert_eq!(
        index_item["filePath"], "app/Http/Controllers/TicketController.php",
        "{index_item}"
    );
    // The hinted test file resolves to its class, so it is allowed in primary;
    // the off-target suite is not, in any section.
    assert!(
        primary_names.contains(&"TicketContactGateTest"),
        "named test file was not resolved: {primary:?}"
    );
    let all = task_context_items(&payload);
    for (name, file, _, _) in &all {
        assert!(
            !file.contains("PaymentNotificationServiceTest"),
            "off-target test `{name}` dominated the pack: {file}"
        );
        assert!(
            !name.starts_with("testSubscription"),
            "off-target test method `{name}` leaked into the pack"
        );
    }
    // Gate logic is reached through the controller's call edges.
    let dependency_names: Vec<&str> = payload["sections"]["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert!(
        dependency_names.contains(&"userHasTicketAccess"),
        "gate method missing from dependencies: {dependency_names:?}"
    );

    // Strict payload budget: the old pack was ~27 KB / 4.6k tokens of one test
    // suite. No item body may exceed the 400-token cap (plus its header).
    for (name, _, content, tokens) in &all {
        assert!(
            *tokens <= 450,
            "item `{name}` is {tokens} tokens — body cap not applied"
        );
        assert!(!content.is_empty(), "empty content for {name}");
    }
    let total_tokens = payload["totalTokens"].as_i64().unwrap();
    assert!(total_tokens > 0 && total_tokens <= 8000, "{payload}");
    let sum: i64 = all.iter().map(|i| i.3).sum();
    assert_eq!(total_tokens, sum, "totalTokens must match section sums");
    let chars = payload.to_string().chars().count();
    assert!(
        chars <= 12_000,
        "named-entity pack grew to {chars} chars: {payload}"
    );
}

#[test]
fn get_task_context_pads_sparse_fts_hits_with_the_overview_supplement() {
    let (_tmp, server) = ticket_gate_server("nav-task-cy-sparse");
    // A single-word task that is not a named entity (`access` is neither a
    // route, file path nor identifier hint) but prefix-matches `accessSource`
    // in FTS. With only a few FTS seeds and no hints, the pack must still be
    // padded to OVERVIEW_MIN_SEEDS (5) with central top-level definitions —
    // not skipped because the combined seed list is non-empty.
    let (is_error, payload) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "access", "token_budget": 8000 }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["intent"], "understand", "{payload}");
    let seed_count = payload["seedCount"].as_i64().unwrap();
    assert!(
        seed_count >= 5,
        "sparse FTS hit was not padded to the overview minimum: {payload}"
    );
    let primary = payload["sections"]["primary"].as_array().unwrap();
    let names: Vec<&str> = primary
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"accessSource"),
        "the FTS match must survive the supplement: {names:?}"
    );
    // Matches the TS engine (`hintSeeds.length === 0 && seeds.length <
    // supplementTarget`): without entity hints the supplement is applied even
    // when FTS already seeded something.
    assert!(
        primary.len() >= 5,
        "expected FTS hit + overview types in primary: {payload}"
    );
}

#[test]
fn get_task_context_resolves_route_and_file_hints_alone() {
    let (_tmp, server) = ticket_gate_server("nav-task-cy-hints");

    // Route hint alone (no class name in the task) → controller + method.
    let (_, route) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "GET /api/my/tickets — где проверяется доступ?", "token_budget": 8000 }),
    );
    let route_names: Vec<&str> = route["sections"]["primary"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert!(
        route_names.contains(&"index") && route_names.contains(&"TicketController"),
        "route hint did not resolve controller: {route}"
    );
    let route_deps: Vec<&str> = route["sections"]["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert!(
        route_deps.contains(&"userHasTicketAccess"),
        "route walk missed the gate method: {route_deps:?}"
    );

    // File hint alone → that file's top-level class, nothing off-target.
    let (_, file) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "tests/Feature/TicketContactGateTest.php", "token_budget": 8000 }),
    );
    let file_items = task_context_items(&file);
    assert!(
        file_items
            .iter()
            .any(|(name, path, ..)| name == "TicketContactGateTest"
                && path == "tests/Feature/TicketContactGateTest.php"),
        "file hint did not resolve the test class: {file}"
    );
    assert!(
        file_items
            .iter()
            .all(|(_, path, ..)| path != "app/Services/PaymentNotificationService.php"),
        "file hint pulled in unrelated service: {file}"
    );
}

// ── get_changed_symbols ─────────────────────────────────────────────────────

fn setup_git_repo(tag: &str, commit_change: bool) -> (TempDir, Store) {
    let tmp = TempDir::from_fixture(tag, "wp-c");
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "initial"]);
    git(tmp.path(), &["checkout", "-q", "-b", "feature"]);

    if commit_change {
        let auth = tmp.join("src/auth.ts");
        let content = std::fs::read_to_string(&auth).unwrap();
        std::fs::write(
            &auth,
            content.replace("return value.trim();", "return value.trim().toLowerCase();"),
        )
        .unwrap();
        write_file(
            tmp.path(),
            "src/extra.ts",
            "export function brandNew(x: number): number {\n  return x + 1;\n}\n",
        );
        git(tmp.path(), &["add", "-A"]);
        git(tmp.path(), &["commit", "-q", "-m", "feature change"]);
    }
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let store = Store::open(tmp.db_path()).unwrap();
    (tmp, store)
}

#[test]
fn get_changed_symbols_maps_diff_to_symbols_and_blast_radius() {
    let (tmp, store) = setup_git_repo("nav-changed", true);
    drop(store);
    let server = full_server(&tmp);

    let (is_error, payload) = call_tool(&server, "get_changed_symbols", json!({ "since": "main" }));
    assert!(!is_error, "{payload}");
    assert_contract_matches("wp_c_get_changed_symbols.json", &payload);
    assert_eq!(payload["since"], "main");
    assert_eq!(payload["until"], "HEAD");
    assert_eq!(payload["changedFiles"], 2);
    assert_eq!(payload["staleFiles"], json!([]));
    let symbols = payload["changedSymbols"].as_array().unwrap();
    assert!(symbols.iter().any(
        |s| s["symbolId"] == "src/auth.ts::normalize#function" && s["changeKind"] == "modified"
    ));
    assert!(symbols
        .iter()
        .any(|s| s["symbolId"] == "src/extra.ts::brandNew#function" && s["changeKind"] == "added"));
    // camelCase keys and explicit null fqn (encodeResponse does not strip nulls).
    let first = &symbols[0];
    assert!(first.get("symbolId").is_some());
    assert!(first.get("changeKind").is_some());
    assert!(first.get("linesChanged").is_some());
    assert!(first.get("fqn").is_some());
    assert_eq!(payload["summary"]["added"], 1);
    assert_eq!(payload["summary"]["modified"], 1);
    assert_eq!(payload["summary"]["removed"], 0);
    assert_eq!(payload["summary"]["renamed"], 0);

    // Blast radius computed for changed symbols with incoming edges.
    let (is_error, with_blast) = call_tool(
        &server,
        "get_changed_symbols",
        json!({
            "since": "main",
            "include_blast_radius": true,
            "max_blast_depth": 2
        }),
    );
    assert!(!is_error);
    let normalize = with_blast["changedSymbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["symbolId"] == "src/auth.ts::normalize#function")
        .unwrap();
    assert!(normalize["blastRadius"].as_i64().unwrap() >= 1);

    // Omitted `since` auto-detects the merge-base against main.
    let (is_error, auto) = call_tool(&server, "get_changed_symbols", json!({}));
    assert!(!is_error);
    assert_eq!(auto["until"], "HEAD");
    assert_eq!(auto["since"].as_str().unwrap().len(), 40);
    assert_eq!(auto["changedFiles"], 2);

    // Empty diff (since == until) yields the zero envelope.
    let (is_error, empty) = call_tool(
        &server,
        "get_changed_symbols",
        json!({ "since": "HEAD", "until": "HEAD" }),
    );
    assert!(!is_error);
    assert_eq!(empty["changedFiles"], 0);
    assert_eq!(empty["changedSymbols"], json!([]));
    assert_eq!(empty["staleFiles"], json!([]));

    // Markdown falls back to JSON envelope.
    let (_, md) = call_tool(
        &server,
        "get_changed_symbols",
        json!({ "since": "main", "output_format": "markdown" }),
    );
    assert!(md.get("changedSymbols").is_some());
}

#[test]
fn get_changed_symbols_reports_most_specific_symbol_for_method_hunk() {
    let tmp = TempDir::from_fixture("nav-changed-method", "wp-c");
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "initial"]);
    git(tmp.path(), &["checkout", "-q", "-b", "feature"]);
    let auth = tmp.join("src/auth.ts");
    let content = std::fs::read_to_string(&auth).unwrap();
    let edited = content.replace(
        "return this.check(email, password);",
        "return this.check(email, password) && true;",
    );
    assert_ne!(edited, content, "fixture line must exist");
    std::fs::write(&auth, edited).unwrap();
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "tweak login"]);
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let server = full_server(&tmp);

    let (is_error, payload) = call_tool(&server, "get_changed_symbols", json!({ "since": "main" }));
    assert!(!is_error, "{payload}");
    let symbols = payload["changedSymbols"].as_array().unwrap();
    let ids: Vec<&str> = symbols
        .iter()
        .map(|s| s["symbolId"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec!["src/auth.ts::AuthService::login#method"],
        "{payload}"
    );
    assert!(symbols
        .iter()
        .all(|s| s["symbolId"] != "src/auth.ts::AuthService#class"));
    assert_eq!(payload["summary"]["modified"], 1);
    assert_eq!(payload["changedFiles"], 1);
}

#[test]
fn get_changed_symbols_handles_renamed_deleted_and_added_files() {
    let tmp = TempDir::from_fixture("nav-changed-rename", "wp-c");
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "initial"]);
    git(tmp.path(), &["checkout", "-q", "-b", "feature"]);

    git(tmp.path(), &["mv", "src/api.ts", "src/checkout.ts"]);
    let renamed = tmp.join("src/checkout.ts");
    let content = std::fs::read_to_string(&renamed).unwrap();
    let edited = content.replace(
        "service.checkout(orderId)",
        "service.checkout(orderId, true)",
    );
    assert_ne!(edited, content, "rename must also modify content");
    std::fs::write(&renamed, edited).unwrap();
    write_file(
        tmp.path(),
        "src/extra.ts",
        "export function brandNew(x: number): number {\n  return x + 1;\n}\n",
    );
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "rename and add"]);

    // Index before the deletion so the deleted file's symbols still exist in
    // the index and can be reported as removed.
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    git(tmp.path(), &["rm", "-q", "src/utils/format.ts"]);
    git(tmp.path(), &["commit", "-q", "-m", "delete format"]);
    let server = full_server(&tmp);
    let (is_error, payload) = call_tool(&server, "get_changed_symbols", json!({ "since": "main" }));
    assert!(!is_error, "{payload}");
    assert_eq!(payload["staleFiles"], json!([]));
    assert_eq!(payload["changedFiles"], 3);
    let symbols = payload["changedSymbols"].as_array().unwrap();
    let by_id = |id: &str| {
        symbols
            .iter()
            .find(|s| s["symbolId"] == id)
            .unwrap_or_else(|| panic!("missing {id}: {payload}"))
    };
    assert_eq!(
        by_id("src/checkout.ts::handleCheckout#function")["changeKind"],
        "renamed"
    );
    assert_eq!(
        by_id("src/utils/format.ts::formatMoney#function")["changeKind"],
        "removed"
    );
    assert_eq!(
        by_id("src/extra.ts::brandNew#function")["changeKind"],
        "added"
    );
    assert_eq!(payload["summary"]["added"], 1);
    assert_eq!(payload["summary"]["removed"], 2);
    assert_eq!(payload["summary"]["renamed"], 1);
}

#[test]
fn get_changed_symbols_reports_stale_files_and_validates_refs() {
    // Index the base commit, then advance the branch: the indexed content hash
    // no longer matches HEAD, so the changed file is reported stale.
    let (tmp, store) = setup_git_repo("nav-changed-stale", false);
    drop(store);
    let auth = tmp.join("src/auth.ts");
    let content = std::fs::read_to_string(&auth).unwrap();
    std::fs::write(
        &auth,
        content.replace("return value.trim();", "return value.trim().toLowerCase();"),
    )
    .unwrap();
    write_file(
        tmp.path(),
        "src/extra.ts",
        "export function brandNew(x: number): number {\n  return x + 1;\n}\n",
    );
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-q", "-m", "feature change"]);
    let server = full_server(&tmp);
    let (is_error, stale) = call_tool(&server, "get_changed_symbols", json!({ "since": "main" }));
    assert!(!is_error);
    assert_eq!(stale["staleFiles"], json!(["src/auth.ts"]));
    assert!(stale["changedSymbols"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["symbolId"] != "src/auth.ts::normalize#function"));

    // Hostile/invalid refs are rejected before any git subprocess.
    for args in [
        json!({ "since": "-c=core.sshCommand=evil" }),
        json!({ "since": "HEAD; rm -rf /" }),
        json!({ "since": "main..other" }),
        json!({ "since": "main", "until": "HEAD; id" }),
        json!({ "since": "" }),
    ] {
        let (is_error, err) = call_tool(&server, "get_changed_symbols", args);
        assert!(is_error);
        assert_eq!(err["error"]["code"], "invalid_input", "{err}");
    }

    // Unknown ref fails at `git diff`.
    let (is_error, bad) = call_tool(
        &server,
        "get_changed_symbols",
        json!({ "since": "does-not-exist-ref" }),
    );
    assert!(is_error);
    assert_eq!(bad["error"]["code"], "invalid_input");
}

// ── get_type_hierarchy / get_implementations ────────────────────────────────

fn seed_heritage(tmp: &TempDir) {
    let store = Store::open(tmp.db_path()).unwrap();
    let conn = store.connection();
    conn.execute(
        "UPDATE symbols SET metadata = ?1 WHERE symbol_id = ?2",
        rusqlite::params![
            r#"{"exported":true,"implements":["TokenSource"]}"#,
            "src/auth.ts::AuthService#class"
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE symbols SET metadata = ?1 WHERE symbol_id = ?2",
        rusqlite::params![
            r#"{"extends":"OrderService"}"#,
            "app/Models/Item.php::Item#class"
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO symbol_heritage (symbol_id, parent_name, kind) \
         SELECT id, 'TokenSource', 'implements' FROM symbols WHERE symbol_id = ?1",
        ["src/auth.ts::AuthService#class"],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO symbol_heritage (symbol_id, parent_name, kind) \
         SELECT id, 'OrderService', 'extends' FROM symbols WHERE symbol_id = ?1",
        ["app/Models/Item.php::Item#class"],
    )
    .unwrap();
}

#[test]
fn get_implementations_and_type_hierarchy_contracts() {
    let tmp = TempDir::from_fixture("nav-heritage", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    seed_heritage(&tmp);
    let server = full_server(&tmp);

    // get_implementations — implements relation.
    let (is_error, impls) = call_tool(
        &server,
        "get_implementations",
        json!({ "name": "TokenSource" }),
    );
    assert!(!is_error, "{impls}");
    assert_contract_matches("wp_c_get_implementations.json", &impls);
    assert_eq!(impls["target"], "TokenSource");
    assert_eq!(impls["total"], 1);
    assert_eq!(impls["implementors"][0]["name"], "AuthService");
    assert_eq!(impls["implementors"][0]["relation"], "implements");
    assert_eq!(impls["implementors"][0]["via"], json!(["TokenSource"]));

    // extends relation, across languages.
    let (_, ext) = call_tool(
        &server,
        "get_implementations",
        json!({ "name": "OrderService" }),
    );
    assert_eq!(ext["total"], 1);
    assert_eq!(ext["implementors"][0]["name"], "Item");
    assert_eq!(ext["implementors"][0]["relation"], "extends");
    assert_eq!(ext["implementors"][0]["via"], "OrderService");

    // Unknown name adds negative evidence.
    let (is_error, zero) = call_tool(
        &server,
        "get_implementations",
        json!({ "name": "NoSuchIface" }),
    );
    assert!(!is_error);
    assert_eq!(zero["total"], 0);
    assert_eq!(zero["implementors"], json!([]));
    assert_eq!(zero["evidence"]["verdict"], "not_found");
    assert!(zero["evidence"]["suggestion"]
        .as_str()
        .unwrap()
        .contains("implement or extend"));
    assert!(zero["evidence"]["indexed_files"].as_i64().unwrap() > 0);

    // get_type_hierarchy — ancestors via metadata.
    let (is_error, hierarchy) = call_tool(
        &server,
        "get_type_hierarchy",
        json!({ "name": "AuthService" }),
    );
    assert!(!is_error, "{hierarchy}");
    assert_contract_matches("wp_c_get_type_hierarchy_authservice.json", &hierarchy);
    assert_eq!(hierarchy["root"], "AuthService");
    let ancestor = &hierarchy["ancestors"][0];
    assert_eq!(ancestor["name"], "TokenSource");
    assert_eq!(ancestor["kind"], "interface");
    assert_eq!(ancestor["relation"], "implements");
    assert_eq!(ancestor["file"], "src/auth.ts");
    assert_eq!(ancestor["children"], json!([]));
    assert_eq!(hierarchy["descendants"], json!([]));

    // Descendants walk (TokenSource -> AuthService), plus cross-language extends.
    let (_, token_hierarchy) = call_tool(
        &server,
        "get_type_hierarchy",
        json!({ "name": "TokenSource" }),
    );
    assert_eq!(token_hierarchy["ancestors"], json!([]));
    assert_eq!(token_hierarchy["descendants"][0]["name"], "AuthService");
    assert_eq!(token_hierarchy["descendants"][0]["relation"], "implements");

    let (_, item_hierarchy) = call_tool(&server, "get_type_hierarchy", json!({ "name": "Item" }));
    assert_eq!(item_hierarchy["ancestors"][0]["name"], "OrderService");
    assert_eq!(item_hierarchy["ancestors"][0]["kind"], "class");
    assert_eq!(item_hierarchy["ancestors"][0]["relation"], "extends");

    // max_depth=1 works.
    let (_, shallow) = call_tool(
        &server,
        "get_type_hierarchy",
        json!({ "name": "AuthService", "max_depth": 1 }),
    );
    assert_eq!(shallow["ancestors"].as_array().unwrap().len(), 1);

    // Metadata fallback: even with symbol_heritage emptied, implementors and
    // descendants are recovered from metadata (restricted index-friendly scan).
    {
        let store = Store::open(tmp.db_path()).unwrap();
        store
            .connection()
            .execute("DELETE FROM symbol_heritage", [])
            .unwrap();
    }
    let (_, meta_impls) = call_tool(
        &server,
        "get_implementations",
        json!({ "name": "TokenSource" }),
    );
    assert_eq!(meta_impls["total"], 1, "{meta_impls}");
    assert_eq!(meta_impls["implementors"][0]["name"], "AuthService");
    assert_eq!(meta_impls["implementors"][0]["relation"], "implements");
    let (_, meta_token) = call_tool(
        &server,
        "get_type_hierarchy",
        json!({ "name": "TokenSource" }),
    );
    assert_eq!(meta_token["descendants"][0]["name"], "AuthService");

    // Unknown name: empty arrays + negative evidence.
    let (is_error, unknown) = call_tool(
        &server,
        "get_type_hierarchy",
        json!({ "name": "NotARealType" }),
    );
    assert!(!is_error);
    assert_eq!(unknown["root"], "NotARealType");
    assert_eq!(unknown["ancestors"], json!([]));
    assert_eq!(unknown["descendants"], json!([]));
    assert_eq!(unknown["evidence"]["verdict"], "not_found");
    assert!(unknown["evidence"]["suggestion"]
        .as_str()
        .unwrap()
        .contains("parents"));
}

#[test]
fn get_context_bundle_focus_include_bodies_and_coverage_reasons() {
    let tmp = TempDir::from_fixture("nav-bundle-options", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    {
        let store = Store::open(tmp.db_path()).unwrap();
        store
            .insert_edges(&[
                // dependency of OrderService
                EdgeSpec::new(
                    NodeRef::Symbol("src/orders.ts::OrderService#class".into()),
                    NodeRef::Symbol("src/utils/format.ts::formatMoney#function".into()),
                    "imports",
                ),
                // caller of OrderService
                EdgeSpec::new(
                    NodeRef::Symbol("src/api.ts::handleCheckout#function".into()),
                    NodeRef::Symbol("src/orders.ts::OrderService#class".into()),
                    "calls",
                ),
            ])
            .unwrap();
    }
    let server = full_server(&tmp);

    // Default focus=symbols uses priority + full-first: the primary body gets
    // first claim on the total budget, even when a weighted split would cap it.
    let (is_error, priority) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::OrderService#class",
            "include_callers": true,
            "max_tokens": 250
        }),
    );
    assert!(!is_error, "{priority}");
    assert_eq!(priority["primary"][0]["detail"], "full");
    assert!(priority["totalTokens"].as_i64().unwrap() <= 250);
    assert_eq!(priority["coverage"]["dependencies"]["requested"], 1);
    assert_eq!(priority["coverage"]["callers"]["requested"], 1);

    // max_tokens wins over token_budget.
    let (_, alias) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::OrderService#class",
            "include_callers": true,
            "token_budget": 4000,
            "max_tokens": 250
        }),
    );
    assert!(alias["totalTokens"].as_i64().unwrap() <= 250);

    // focus=balanced keeps the weighted split, so the same budget degrades
    // the primary body that priority mode shipped in full.
    let (is_error, balanced) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::OrderService#class",
            "include_callers": true,
            "focus": "balanced",
            "max_tokens": 250
        }),
    );
    assert!(!is_error, "{balanced}");
    assert_ne!(balanced["primary"][0]["detail"], "full");
    let omitted = balanced["coverage"]["primary"]["omitted"]
        .as_array()
        .unwrap();
    assert_eq!(omitted[0]["reason"], "budget");
    assert!(omitted[0]["body_tokens"].as_i64().unwrap() > 0);

    // include_bodies=false returns metadata/signature pointers only and reports
    // the reason without body_tokens.
    let (is_error, no_bodies) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::applyDiscount#function",
            "include_bodies": false
        }),
    );
    assert!(!is_error, "{no_bodies}");
    assert_ne!(no_bodies["primary"][0]["detail"], "full");
    let omitted = no_bodies["coverage"]["primary"]["omitted"]
        .as_array()
        .unwrap();
    assert_eq!(
        omitted[0]["symbol_id"],
        "src/orders.ts::applyDiscount#function"
    );
    assert_eq!(omitted[0]["reason"], "include_bodies_disabled");
    assert!(omitted[0].get("body_tokens").is_none());

    // Tight budget: OrderService body does not fit; omitted entry carries the
    // degraded detail, reason=budget and the would-be body token count.
    let (_, tight) = call_tool(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::OrderService#class",
            "token_budget": 100
        }),
    );
    assert!(tight["totalTokens"].as_i64().unwrap() <= 100);
    assert_ne!(tight["primary"][0]["detail"], "full");
    let omitted = tight["coverage"]["primary"]["omitted"].as_array().unwrap();
    assert_eq!(omitted[0]["reason"], "budget");
    assert!(omitted[0]["body_tokens"].as_i64().unwrap() > 0);
    assert_eq!(tight["truncated"], true);
}

#[test]
fn get_context_bundle_elides_large_whole_file_wrapper() {
    let tmp = TempDir::from_fixture("nav-bundle-wrapper", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    {
        let store = Store::open(tmp.db_path()).unwrap();
        let conn = store.connection();
        let file_len: i64 = conn
            .query_row(
                "SELECT byte_length FROM files WHERE path = 'src/orders.ts'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO symbols (file_id, symbol_id, name, kind, fqn, signature, \
             byte_start, byte_end, line_start, line_end, metadata) \
             SELECT id, 'src/orders.ts::__module__#namespace', '__module__:orders', \
             'namespace', NULL, '(module body) src/orders.ts', 0, ?1, 1, 33, \
             '{\"synthetic\":true}' FROM files WHERE path = 'src/orders.ts'",
            [file_len],
        )
        .unwrap();
    }
    let server = full_server(&tmp);
    let wrapper_id = "src/orders.ts::__module__#namespace";
    let checkout_id = "src/orders.ts::OrderService::checkout#method";
    let (is_error, payload) = call_tool(
        &server,
        "get_context_bundle",
        json!({ "symbol_ids": [wrapper_id, checkout_id] }),
    );
    assert!(!is_error, "{payload}");
    let primary = payload["primary"].as_array().unwrap();
    assert_eq!(primary.len(), 2);
    let wrapper = primary
        .iter()
        .find(|p| p["symbol_id"] == wrapper_id)
        .expect("wrapper row");
    assert_ne!(
        wrapper["detail"], "full",
        "wrapper must be demoted: {payload}"
    );
    let checkout = primary
        .iter()
        .find(|p| p["symbol_id"] == checkout_id)
        .expect("checkout row");
    assert_eq!(checkout["detail"], "full");
    let omitted = payload["coverage"]["primary"]["omitted"]
        .as_array()
        .unwrap();
    let wrapper_omitted = omitted
        .iter()
        .find(|o| o["symbol_id"] == wrapper_id)
        .expect("wrapper omitted entry");
    assert_eq!(wrapper_omitted["reason"], "container_elided");
    assert!(wrapper_omitted["body_tokens"].as_i64().unwrap() > 0);
    assert_eq!(payload["coverage"]["primary"]["requested"], 2);
    assert_eq!(payload["coverage"]["primary"]["full"], 1);
    assert_eq!(payload["coverage"]["primary"]["degraded"], 1);
}

#[test]
fn navigation_tool_schemas_match_golden_shape() {
    let (_tmp, server) = index_and_server("nav-schemas");
    let response = request(&server, 2, "tools/list", Value::Null);
    let tools = response["result"]["tools"].as_array().unwrap();
    let by_name = |name: &str| {
        tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("missing tool {name}"))
    };
    let get_symbol = by_name("get_symbol");
    assert!(get_symbol["inputSchema"]["properties"]["symbol_id"].is_object());
    assert!(get_symbol["inputSchema"].get("required").is_none());
    let outline = by_name("get_outline");
    assert_eq!(
        outline["inputSchema"]["properties"]["detail_level"]["enum"],
        json!(["minimal", "default", "full"])
    );
    assert_eq!(outline["inputSchema"]["required"], json!(["path"]));
    assert_eq!(
        by_name("get_related_symbols")["inputSchema"]["required"],
        json!(["symbol_id"])
    );
    assert!(
        by_name("get_change_impact")["inputSchema"]["properties"]["symbol_ids"]["maxItems"] == 50
    );
    assert_eq!(
        by_name("get_task_context")["inputSchema"]["required"],
        json!(["task"])
    );
    let bundle = by_name("get_context_bundle");
    assert!(bundle["inputSchema"]["properties"]["max_tokens"].is_object());
    assert_eq!(
        bundle["inputSchema"]["properties"]["focus"]["enum"],
        json!(["symbols", "balanced"])
    );
    assert!(bundle["inputSchema"]["properties"]["include_bodies"].is_object());
    assert_eq!(
        by_name("get_implementations")["inputSchema"]["required"],
        json!(["name"])
    );
    assert_eq!(
        by_name("get_type_hierarchy")["inputSchema"]["required"],
        json!(["name"])
    );
}

#[test]
fn get_task_context_refreshes_pagerank_after_register_edit_with_same_edge_count() {
    let tmp = TempDir::from_fixture("nav-task-pagerank-refresh", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let server = full_server(&tmp);

    // Warm the session Store's PageRank cache through the normal tool path.
    let (is_error, before_ctx) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix normalize order" }),
    );
    assert!(!is_error, "{before_ctx}");
    let before_ranks = server.context().store.cached_pagerank(20, 0.85).unwrap();
    let node_id = |symbol_id: &str| -> i64 {
        server
            .context()
            .store
            .connection()
            .query_row(
                "SELECT n.id FROM nodes n JOIN symbols s ON s.id = n.ref_id                  WHERE n.node_type = 'symbol' AND s.symbol_id = ?1",
                [symbol_id],
                |r| r.get(0),
            )
            .unwrap()
    };
    let edge_count = |server: &Server| -> i64 {
        server
            .context()
            .store
            .connection()
            .query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))
            .unwrap()
    };
    let apply_id = node_id("src/orders.ts::applyDiscount#function");
    let checkout_id = node_id("src/orders.ts::OrderService::checkout#method");
    let before_edge_count = edge_count(&server);
    assert!(
        before_ranks[&apply_id] < before_ranks[&checkout_id],
        "fixture precondition: applyDiscount ranks below checkout before edit"
    );

    // Reindex src/orders.ts after replacing describe's normalize call with
    // applyDiscount: one resolved edge is swapped for another, edge count stays.
    let orders_path = tmp.path().join("src/orders.ts");
    let source = std::fs::read_to_string(&orders_path).unwrap();
    let edited = source.replace(
        "return normalize(sign(order.id)) + order.total;",
        "return applyDiscount(order.total, 10) + sign(order.id);",
    );
    assert_ne!(source, edited);
    write_file(tmp.path(), "src/orders.ts", &edited);
    let (is_error, edit_result) = call_tool(
        &server,
        "register_edit",
        json!({ "file_path": "src/orders.ts" }),
    );
    assert!(!is_error, "{edit_result}");
    assert_eq!(edit_result["status"], "reindexed");
    assert_eq!(edge_count(&server), before_edge_count);

    // The session Store cache must not return the old scores.
    let after_ranks = server.context().store.cached_pagerank(20, 0.85).unwrap();
    assert_ne!(*before_ranks, *after_ranks);
    let fresh_ranks = Store::open(tmp.db_path())
        .unwrap()
        .cached_pagerank(20, 0.85)
        .unwrap();
    assert_eq!(*after_ranks, *fresh_ranks);

    // Ranking order reflects the new edge: applyDiscount now outranks checkout.
    let apply_id = node_id("src/orders.ts::applyDiscount#function");
    let checkout_id = node_id("src/orders.ts::OrderService::checkout#method");
    assert!(
        after_ranks[&apply_id] > after_ranks[&checkout_id],
        "fresh pagerank order should move applyDiscount above checkout"
    );

    // A subsequent task-context call uses the refreshed graph/scores.
    let (is_error, after_ctx) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix normalize order" }),
    );
    assert!(!is_error, "{after_ctx}");
    assert_eq!(after_ctx["intent"], "bugfix");
}

#[test]
fn get_task_context_discovers_tests_from_test_covers_edges() {
    let tmp = TempDir::from_fixture("nav-task-tests", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    {
        let store = Store::open(tmp.db_path()).unwrap();
        store
            .insert_edge(&EdgeSpec::new(
                NodeRef::Symbol("src/utils/format.ts::formatMoney#function".into()),
                NodeRef::Symbol("src/orders.ts::OrderService::checkout#method".into()),
                "test_covers",
            ))
            .unwrap();
    }
    let server = full_server(&tmp);
    let (is_error, payload) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix checkout order service total" }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["intent"], "bugfix");
    let tests = payload["sections"]["tests"].as_array().unwrap();
    assert!(!tests.is_empty(), "expected discovered tests: {payload}");
    assert!(tests
        .iter()
        .any(|t| t["symbolId"] == "src/utils/format.ts::formatMoney#function"));

    let (_, no_tests) = call_tool(
        &server,
        "get_task_context",
        json!({ "task": "fix checkout order service total", "include_tests": false }),
    );
    assert_eq!(no_tests["sections"]["tests"], json!([]));
}

#[test]
fn get_change_impact_bundle_recalls_observation_pages() {
    let tmp = TempDir::from_fixture("nav-bundle-recall", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let server = full_server(&tmp);

    let session_dir = TempDir::new("nav-obs-home");
    let previous = std::env::var_os("TRACE_MCP_DATA_DIR");
    std::env::set_var("TRACE_MCP_DATA_DIR", session_dir.path());
    struct Restore(Option<std::ffi::OsString>);
    impl Drop for Restore {
        fn drop(&mut self) {
            match &self.0 {
                Some(v) => std::env::set_var("TRACE_MCP_DATA_DIR", v),
                None => std::env::remove_var("TRACE_MCP_DATA_DIR"),
            }
        }
    }
    let _restore = Restore(previous);

    let objects = session_dir.path().join("observation-pack").join("objects");
    std::fs::create_dir_all(&objects).unwrap();
    let id = "obs_0123456789abcdef01234567";
    let archive = json!({
        "tool": "get_change_impact",
        "queryKey": "q",
        "dependents": [
            { "path": "a.ts", "edgeTypes": ["calls"], "depth": 1 },
            { "path": "b.ts", "edgeTypes": ["calls"], "depth": 1 },
            { "path": "c.ts", "edgeTypes": ["calls"], "depth": 1 }
        ]
    });
    std::fs::write(
        objects.join(format!("{id}.json")),
        serde_json::to_string(&archive).unwrap(),
    )
    .unwrap();

    let (is_error, first) = call_tool(&server, "get_change_impact", json!({ "bundle": id }));
    assert!(!is_error, "{first}");
    assert_eq!(first["bundle"], id);
    assert_eq!(first["bundle_offset"], 0);
    assert_eq!(first["next_offset"], 3);
    assert_eq!(first["eof"], true);
    assert_eq!(first["total_dependents"], 3);
    assert_eq!(first["dependents"].as_array().unwrap().len(), 3);

    let (is_error, second) = call_tool(
        &server,
        "get_change_impact",
        json!({ "bundle": format!("{id}@1") }),
    );
    assert!(!is_error);
    assert_eq!(second["bundle_offset"], 1);
    assert_eq!(second["dependents"].as_array().unwrap().len(), 2);
    assert_eq!(second["dependents"][0]["path"], "b.ts");

    let (is_error, out_of_range) = call_tool(
        &server,
        "get_change_impact",
        json!({ "bundle": format!("{id}@5") }),
    );
    assert!(is_error);
    assert_eq!(out_of_range["error"]["code"], "invalid_input");
    assert!(out_of_range["error"]["message"]
        .as_str()
        .unwrap()
        .contains("exceeds observation size 3"));
}

// ── suggest_queries / get_feature_context ──────────────────────────────────

#[test]
fn suggest_queries_reports_stats_languages_pagerank_and_examples() {
    let (_tmp, server) = index_and_server("nav-suggest");
    let (is_error, payload) = call_tool(&server, "suggest_queries", json!({}));
    assert!(!is_error, "{payload}");
    assert_eq!(payload["stats"]["files"], 6);
    assert!(payload["stats"]["symbols"].as_i64().unwrap() > 0);
    for key in [
        "files",
        "symbols",
        "edges",
        "routes",
        "resource_routes",
        "test_fixture_routes",
        "components",
    ] {
        assert!(
            payload["stats"].get(key).is_some_and(Value::is_number),
            "stats.{key} must be numeric: {payload}"
        );
    }
    let languages = payload["languages"].as_array().unwrap();
    assert!(languages.iter().any(|l| l["language"] == "typescript"));
    assert!(languages.iter().any(|l| l["language"] == "php"));
    let kinds = payload["symbol_kinds"].as_array().unwrap();
    assert!(kinds.iter().any(|k| k["kind"] == "class"));
    assert!(kinds.iter().all(|k| k["count"].as_i64().unwrap() > 0));
    let top_files = payload["top_imported_files"].as_array().unwrap();
    let orders = top_files
        .iter()
        .find(|f| f["path"] == "src/orders.ts")
        .expect("src/orders.ts is imported by src/api.ts");
    assert_eq!(orders["importers"], 1);
    let top_syms = payload["top_symbols"].as_array().unwrap();
    assert!(!top_syms.is_empty(), "pagerank should surface symbols");
    for sym in top_syms {
        assert!(sym["symbol_id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(sym["name"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(sym["kind"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(!sym["file"].as_str().unwrap().is_empty());
        assert!(sym["pagerank"].as_f64().unwrap() > 0.0);
    }
    let examples = payload["example_queries"].as_array().unwrap();
    let tools: Vec<&str> = examples
        .iter()
        .map(|e| e["tool"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"get_symbol"));
    assert!(tools.contains(&"get_change_impact"));
    assert!(tools.contains(&"get_outline"));
    assert!(tools.contains(&"get_feature_context"));
    assert!(tools.contains(&"search"));
}

#[test]
fn get_feature_context_ranks_assembles_and_degrades_with_evidence() {
    let (tmp, server) = index_and_server("nav-feature-context");

    let (is_error, payload) = call_tool(
        &server,
        "get_feature_context",
        json!({ "description": "login password" }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(payload["description"], "login password");
    let items = payload["items"].as_array().unwrap();
    assert!(!items.is_empty());
    let top = &items[0];
    assert_eq!(top["symbolId"], "src/auth.ts::AuthService::login#method");
    assert_eq!(top["name"], "login");
    assert_eq!(top["kind"], "method");
    assert_eq!(top["filePath"], "src/auth.ts");
    assert_eq!(top["file"], "src/auth.ts");
    assert_eq!(top["_freshness"], "fresh");
    assert!(top["fqn"].as_str().unwrap().ends_with("AuthService.login"));
    assert!(top["content"]
        .as_str()
        .unwrap()
        .contains("login(email: string, password: string): boolean"));
    assert!(top["score"].as_f64().unwrap() > 0.0);
    assert!(payload["totalTokens"].as_i64().unwrap() > 0);
    assert_eq!(payload["truncated"], false);
    assert_eq!(
        payload["_meta"]["freshness"]["fresh"].as_i64().unwrap(),
        items.len() as i64
    );
    assert!(payload["_meta"]["confidence"].as_f64().is_some());
    assert!(payload["_meta"]["confidence_signals"]["freshness"].is_number());
    // TS `queryMentionsName`: the description mentions the top symbol `login`.
    assert_eq!(
        payload["_meta"]["confidence_signals"]["identity_match"],
        json!(0.85)
    );

    // detail_level=minimal compacts items to {name, file, content, tokens}.
    let (is_error, minimal) = call_tool(
        &server,
        "get_feature_context",
        json!({ "description": "login password", "detail_level": "minimal" }),
    );
    assert!(!is_error, "{minimal}");
    assert_eq!(minimal["detail_level"], "minimal");
    let m0 = &minimal["items"][0];
    assert_eq!(m0["name"], "login");
    assert_eq!(m0["file"], "src/auth.ts");
    assert!(m0.get("symbolId").is_none());
    assert!(m0.get("score").is_none());
    assert!(m0.get("fqn").is_none());
    assert!(m0.get("filePath").is_none());
    assert!(m0.get("signature").is_none());
    assert!(m0["_freshness"].is_string());
    assert!(minimal.get("_freshness").is_none());

    // A tight budget caps totalTokens and reports truncation.
    let (is_error, tight) = call_tool(
        &server,
        "get_feature_context",
        json!({
            "description": "auth sign normalize order checkout discount format money clamp password login",
            "token_budget": 100
        }),
    );
    assert!(!is_error, "{tight}");
    assert!(tight["totalTokens"].as_i64().unwrap() <= 100);
    assert_eq!(tight["truncated"], true);

    // Empty result carries verdict evidence instead of _meta.
    let (is_error, empty) = call_tool(
        &server,
        "get_feature_context",
        json!({ "description": "zzzznonexistentqqq" }),
    );
    assert!(!is_error, "{empty}");
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["totalTokens"], 0);
    assert_eq!(empty["truncated"], false);
    assert_eq!(empty["evidence"]["scope"], "full_index");
    assert_eq!(empty["evidence"]["indexed_files"], 6);
    assert!(empty["evidence"]["indexed_symbols"].as_i64().unwrap() > 0);
    assert_eq!(empty["evidence"]["query_expanded"], false);
    assert_eq!(empty["evidence"]["verdict"], "not_found");
    assert_eq!(
        empty["evidence"]["suggestion"],
        "No code matched this feature description. Try more specific technical terms or symbol names."
    );
    assert!(empty.get("_meta").is_none());

    // Stopword-only descriptions yield the same negative evidence.
    let (is_error, stopwords) = call_tool(
        &server,
        "get_feature_context",
        json!({ "description": "the and of" }),
    );
    assert!(!is_error, "{stopwords}");
    assert_eq!(stopwords["items"], json!([]));
    assert_eq!(stopwords["evidence"]["verdict"], "not_found");

    // Markdown drops structured items and renders headings (TS parity maps
    // none of the current keys, so bodies stay empty).
    let (is_error, md) = call_tool(
        &server,
        "get_feature_context",
        json!({ "description": "login password", "output_format": "markdown" }),
    );
    assert!(!is_error, "{md}");
    assert_eq!(md["format"], "markdown");
    assert!(md.get("items").is_none());
    assert!(md["_meta"]["freshness"]["fresh"].as_i64().is_some());
    let content = md["content"].as_str().unwrap();
    assert!(content.starts_with("# Feature context: login password"));
    assert!(content.contains("## Matches"));
    assert!(content.contains("### `login` — src/auth.ts"));
    assert!(!content.contains("```"));

    // TS serializes via `jh`/`j`, which drops null-valued keys: a symbol
    // without an FQN must omit `fqn` instead of emitting `fqn: null`.
    {
        let store = Store::open(tmp.db_path()).unwrap();
        store
            .connection()
            .execute(
                "UPDATE symbols SET fqn = NULL WHERE symbol_id = 'src/auth.ts::AuthService::login#method'",
                [],
            )
            .unwrap();
    }
    let (is_error, stripped) = call_tool(
        &server,
        "get_feature_context",
        json!({ "description": "login password" }),
    );
    assert!(!is_error, "{stripped}");
    let top = &stripped["items"][0];
    assert_eq!(top["name"], "login");
    assert!(
        top.get("fqn").is_none(),
        "null fqn must be stripped from feature-context items: {top}"
    );
}
