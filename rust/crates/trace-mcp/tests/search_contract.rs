// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Retrieval parity contract tests for the `search` MCP tool (WP-D).
//!
//! Fixture: `rust/fixtures/wp-d/search-repo/` (TypeScript + PHP, decorators,
//! inheritance, a literal fallback marker). Metadata filters (`implements` /
//! `extends` / `decorator`) are seeded via SQL on top of the indexed symbols
//! because the current parser slice does not yet emit heritage metadata.
//! Snapshots live in `rust/fixtures/contracts/search_wp_d_*.json`.

use serde_json::{json, Value};

use trace_core::{ExtractedFile, ExtractedSymbol, Language};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::{assert_contract_matches, TempDir};

fn sql_escape(value: &str) -> String {
    value.replace('\'', "''")
}

fn set_metadata(server: &Server, symbol_id: &str, metadata: &str) {
    let sql = format!(
        "UPDATE symbols SET metadata = '{}' WHERE symbol_id = '{}'",
        sql_escape(metadata),
        sql_escape(symbol_id)
    );
    server
        .context()
        .store
        .connection()
        .execute_batch(&sql)
        .expect("update symbol metadata");
}

fn setup() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("wp-d-search", "wp-d/search-repo");
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_indexed, 4, "wp-d fixture files indexed");
    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();

    // Heritage / decorator metadata (TS plugin emits decorators; implements /
    // extends are seeded explicitly so the filter contract is exercised).
    set_metadata(
        &server,
        "src/auth.ts::AuthService#class",
        r#"{"exported":true,"decorators":["Injectable"],"implements":["TokenSource"]}"#,
    );
    set_metadata(
        &server,
        "src/auth.ts::AuthService::login#method",
        r#"{"decorators":["Log"]}"#,
    );
    set_metadata(
        &server,
        "src/auth.ts::AuthService::issue#method",
        r#"{"decorators":["Log"]}"#,
    );
    set_metadata(
        &server,
        "src/billing.ts::BillingService#class",
        r#"{"exported":true,"extends":["BaseService"]}"#,
    );
    set_metadata(
        &server,
        "app/UserController.php::UserController#class",
        r#"{"decorators":["Route"]}"#,
    );
    set_metadata(
        &server,
        "app/UserController.php::UserController::show#method",
        r#"{"decorators":["Get"]}"#,
    );
    (tmp, server)
}

fn call_search(server: &Server, args: Value) -> (bool, Value) {
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "search", "arguments": args }
        }))
        .expect("search response");
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content");
    let payload: Value = serde_json::from_str(text).expect("search payload JSON");
    (is_error, payload)
}

fn assert_ok(server: &Server, args: Value) -> Value {
    let (is_error, payload) = call_search(server, args.clone());
    assert!(!is_error, "search failed for {args}: {payload}");
    payload
}

#[test]
fn single_mode_matches_contract_snapshot() {
    let (_tmp, server) = setup();
    let payload = assert_ok(&server, json!({ "query": "user" }));
    assert_eq!(payload["mode"], "single");
    assert_eq!(payload["search_mode"], "fts");
    assert_eq!(payload["items"].as_array().unwrap().len(), 4);
    assert_eq!(
        payload["items"][0]["symbol_id"],
        "src/auth.ts::User#interface"
    );
    assert!(payload["items"][0]["_freshness"].is_string());
    assert!(payload["_meta"]["freshness"]["fresh"].as_u64().unwrap() >= 2);
    assert!(payload["_meta"]["confidence"].is_number());
    assert_contract_matches("search_wp_d_single.json", &payload);
}

#[test]
fn tiered_mode_buckets_match_contract_snapshot() {
    let (_tmp, server) = setup();
    let payload = assert_ok(&server, json!({ "query": "user", "mode": "tiered" }));
    assert_eq!(payload["mode"], "tiered");
    assert_eq!(payload["items"].as_array().unwrap().len(), 4);
    assert_eq!(payload["buckets"]["high"].as_array().unwrap().len(), 3);
    assert_eq!(payload["buckets"]["medium"].as_array().unwrap().len(), 1);
    assert!(payload["buckets"]["low"].as_array().unwrap().is_empty());
    assert_contract_matches("search_wp_d_tiered.json", &payload);
}

#[test]
fn drill_mode_scopes_parent_and_items() {
    let (_tmp, server) = setup();
    let payload = assert_ok(
        &server,
        json!({ "query": "user", "mode": "drill", "drill_from": "src" }),
    );
    assert_eq!(payload["mode"], "drill");
    assert_eq!(payload["parent"], "src");
    // `user` matched four symbols; only the three in src/ survive the drill.
    assert_eq!(payload["items"].as_array().unwrap().len(), 3);
    assert_eq!(payload["total"], 3);
    assert_eq!(
        payload["items"][0]["symbol_id"],
        "src/auth.ts::User#interface"
    );
    assert_eq!(payload["parent"], "src");

    // Drill mode is auto-selected when drill_from is supplied without mode.
    let auto = assert_ok(&server, json!({ "query": "user", "drill_from": "src" }));
    assert_eq!(auto["mode"], "drill");
    assert_eq!(auto["parent"], "src");
    assert_eq!(auto["total"], 3);
}

#[test]
fn flat_mode_matches_contract_snapshot() {
    let (_tmp, server) = setup();
    let payload = assert_ok(&server, json!({ "query": "user", "mode": "flat" }));
    assert_eq!(payload["mode"], "flat");
    assert_eq!(payload["search_mode"], "flat");
    assert_eq!(payload["items"].as_array().unwrap().len(), 4);
    // Flat mode normalizes BM25 rank into 0..1 (top hit = 1).
    assert_eq!(payload["items"][0]["score"], 1.0);
    assert_contract_matches("search_wp_d_flat.json", &payload);
}

#[test]
fn get_mode_matches_contract_snapshot_and_path_auto_selection() {
    let (_tmp, server) = setup();
    let payload = assert_ok(
        &server,
        json!({ "query": "src/auth.ts::AuthService::login#method", "mode": "get" }),
    );
    assert_eq!(payload.get("items"), None);
    assert_eq!(payload["mode"], "get");
    assert_eq!(
        payload["item"]["symbol_id"],
        "src/auth.ts::AuthService::login#method"
    );
    assert_contract_matches("search_wp_d_get.json", &payload);

    // Path-shaped queries auto-select get mode.
    let auto = assert_ok(&server, json!({ "query": "src/auth.ts" }));
    assert_eq!(auto["mode"], "get");
    assert!(auto["item"].is_object());

    // Unknown exact lookup yields `{mode:"get"}` + verdict metadata.
    let missing = assert_ok(
        &server,
        json!({ "query": "does/not/exist.ts", "mode": "get" }),
    );
    assert_eq!(missing["mode"], "get");
    assert!(missing.get("item").is_none());
    assert_eq!(missing["_meta"]["verdict"], "absent");
    assert_eq!(missing["_meta"]["reasons"], json!(["no_match"]));
}

#[test]
fn fuzzy_search_finds_typos_and_surfaces_near_misses() {
    let (_tmp, server) = setup();
    let payload = assert_ok(&server, json!({ "query": "AuthServce", "fuzzy": true }));
    assert_eq!(payload["search_mode"], "fuzzy");
    assert_eq!(payload["total"], 1);
    assert_eq!(
        payload["items"][0]["symbol_id"],
        "src/auth.ts::AuthService#class"
    );
    assert_contract_matches("search_wp_d_fuzzy.json", &payload);

    // Tightening the fuzzy gates yields a zero-hit result with near misses.
    let miss = assert_ok(
        &server,
        json!({
            "query": "AuthServce",
            "fuzzy": true,
            "fuzzy_threshold": 0.9,
            "max_edit_distance": 1
        }),
    );
    assert_eq!(miss["search_mode"], "fuzzy");
    assert_eq!(miss["total"], 0);
    assert!(miss["items"].as_array().unwrap().is_empty());
    assert!(miss["_near_misses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["name"] == "AuthService"
            && m["symbol_id"] == "src/auth.ts::AuthService#class"
            && m["distance"] == 1));
    assert_eq!(miss["evidence"]["verdict"], "not_found");
    assert_eq!(miss["evidence"]["query_expanded"], true);
    assert_contract_matches("search_wp_d_fuzzy_near_miss.json", &miss);
}

#[test]
fn metadata_filters_implements_extends_decorator() {
    let (_tmp, server) = setup();

    let implements = assert_ok(
        &server,
        json!({ "query": "AuthService", "implements": "TokenSource" }),
    );
    assert_eq!(implements["total"], 1);
    assert_eq!(
        implements["items"][0]["symbol_id"],
        "src/auth.ts::AuthService#class"
    );
    // When the metadata filter drops every candidate, search() falls back to
    // fuzzy matching, which does not apply implements/extends/decorator
    // filters (TS parity quirk).
    let wrong_implements = assert_ok(
        &server,
        json!({ "query": "AuthService", "implements": "Serializable" }),
    );
    assert_eq!(wrong_implements["search_mode"], "fuzzy");
    assert_eq!(wrong_implements["total"], 1);
    assert_eq!(
        wrong_implements["items"][0]["symbol_id"],
        "src/auth.ts::AuthService#class"
    );

    let extends = assert_ok(
        &server,
        json!({ "query": "BillingService", "extends": "BaseService" }),
    );
    assert_eq!(extends["total"], 1);
    assert_eq!(
        extends["items"][0]["symbol_id"],
        "src/billing.ts::BillingService#class"
    );
    let wrong_extends = assert_ok(
        &server,
        json!({ "query": "BillingService", "extends": "MissingBase" }),
    );
    assert_eq!(wrong_extends["search_mode"], "fuzzy");
    assert_eq!(wrong_extends["total"], 1);

    let decorator = assert_ok(&server, json!({ "query": "login", "decorator": "Log" }));
    assert_eq!(decorator["total"], 1);
    assert_eq!(
        decorator["items"][0]["symbol_id"],
        "src/auth.ts::AuthService::login#method"
    );
    assert_eq!(decorator["items"][0]["decorators"], json!(["Log"]));
    assert_contract_matches("search_wp_d_decorator.json", &decorator);

    let class_decorator = assert_ok(
        &server,
        json!({ "query": "AuthService", "decorator": "Injectable" }),
    );
    assert_eq!(class_decorator["total"], 1);
    // Qualified decorator suffix matching (`foo.Injectable`) is supported.
    set_metadata(
        &server,
        "src/auth.ts::AuthService#class",
        r#"{"decorators":["nest.Injectable"]}"#,
    );
    let suffix = assert_ok(
        &server,
        json!({ "query": "AuthService", "decorator": "Injectable" }),
    );
    assert_eq!(suffix["total"], 1);
    let missing_metadata = assert_ok(
        &server,
        json!({ "query": "formatEmail", "decorator": "Log" }),
    );
    assert_eq!(missing_metadata["search_mode"], "fuzzy");
    assert_eq!(missing_metadata["total"], 1);
}

#[test]
fn fusion_mode_reports_meta_and_matches_contract_snapshot() {
    let (_tmp, server) = setup();
    let payload = assert_ok(&server, json!({ "query": "login", "fusion": true }));
    assert_eq!(payload["mode"], "single");
    assert_eq!(payload["search_mode"], "fusion");
    assert_eq!(payload["_meta"]["fusion"]["semantic_channel"], "skipped");
    assert!(payload["_meta"]["fusion"]["reason"]
        .as_str()
        .unwrap()
        .contains("AI provider"));
    assert_eq!(payload["_meta"]["fusion"]["contributions"]["similarity"], 0);
    assert_contract_matches("search_wp_d_fusion.json", &payload);
}

#[test]
fn semantic_degradation_matches_ts_without_ai() {
    let (_tmp, server) = setup();

    // semantic=auto/off/on behave like lexical FTS when no AI is configured.
    for semantic in ["auto", "off", "on"] {
        let payload = assert_ok(&server, json!({ "query": "login", "semantic": semantic }));
        assert_eq!(payload["search_mode"], "fts", "{semantic}");
        assert_eq!(payload["total"], 1, "{semantic}");
        assert_eq!(payload["items"][0]["name"], "login", "{semantic}");
    }

    // semantic=only without AI yields no symbol items; TS's handler does not
    // copy _error and proceeds to the text fallback/evidence path.
    let only = assert_ok(&server, json!({ "query": "login", "semantic": "only" }));
    assert!(only["items"].as_array().unwrap().is_empty());
    assert_eq!(only["total"], 0);
    assert_eq!(only["search_mode"], "symbol_miss_text_fallback");
    assert!(!only["fallback_text_matches"].as_array().unwrap().is_empty());
}

#[test]
fn named_retrievers_return_normalized_shape() {
    let (_tmp, server) = setup();
    let lexical = assert_ok(&server, json!({ "query": "user", "retriever": "lexical" }));
    assert_eq!(lexical["retriever"], "lexical");
    assert!(lexical["mode"].is_null());
    assert!(lexical["search_mode"].is_null());
    assert_eq!(
        lexical["total"].as_u64().unwrap() as usize,
        lexical["items"].as_array().unwrap().len()
    );
    assert_eq!(
        lexical["items"][0]["symbol_id"],
        "src/auth.ts::User#interface"
    );
    assert!(lexical["items"][0]["name"].is_string());
    assert!(lexical["items"][0]["file"].is_string());
    assert!(lexical["items"][0]["line"].is_number());
    assert!(lexical["_hints"].is_array());
    assert_contract_matches("search_wp_d_named_lexical.json", &lexical);

    // No AI: semantic returns an empty normalized list.
    let semantic = assert_ok(&server, json!({ "query": "user", "retriever": "semantic" }));
    assert_eq!(semantic["retriever"], "semantic");
    assert_eq!(semantic["total"], 0);
    assert!(semantic["items"].as_array().unwrap().is_empty());

    // feeling_lucky routes single-token identifiers to lexical.
    let lucky = assert_ok(
        &server,
        json!({ "query": "User", "retriever": "feeling_lucky" }),
    );
    assert_eq!(lucky["retriever"], "feeling_lucky");
    assert!(lucky["total"].as_u64().unwrap() >= 1);

    // hybrid without AI degrades to lexical RRF ranking.
    let hybrid = assert_ok(&server, json!({ "query": "user", "retriever": "hybrid" }));
    assert_eq!(hybrid["retriever"], "hybrid");
    assert!(!hybrid["items"].as_array().unwrap().is_empty());

    // summary enriches non-empty summaries (none in the fixture -> no snippet).
    let summary = assert_ok(&server, json!({ "query": "user", "retriever": "summary" }));
    assert_eq!(summary["retriever"], "summary");
    assert!(summary["items"][0].get("snippet").is_none());

    // graph_completion seeds one lexical hit and expands one hop via calls.
    let graph = assert_ok(
        &server,
        json!({ "query": "login", "retriever": "graph_completion" }),
    );
    assert_eq!(graph["retriever"], "graph_completion");
    assert!(!graph["items"].as_array().unwrap().is_empty());
    assert_eq!(graph["total"], graph["items"].as_array().unwrap().len());
}

#[test]
fn minimal_detail_and_text_fallback_contracts() {
    let (_tmp, server) = setup();
    let minimal = assert_ok(
        &server,
        json!({ "query": "user", "detail_level": "minimal" }),
    );
    assert_eq!(minimal["detail_level"], "minimal");
    let first = &minimal["items"][0];
    assert!(first.get("symbol_id").is_none());
    assert!(first.get("score").is_none());
    assert!(first.get("fqn").is_none());
    assert_eq!(first["name"], "User");
    assert!(first["_freshness"].is_string());
    assert_contract_matches("search_wp_d_minimal.json", &minimal);

    // Zero symbol hits fall back to literal text search over indexed files.
    let text = assert_ok(&server, json!({ "query": "API_FALLBACK_MARKER" }));
    assert_eq!(text["total"], 0);
    assert!(text["items"].as_array().unwrap().is_empty());
    assert_eq!(text["search_mode"], "symbol_miss_text_fallback");
    assert_eq!(text["fallback_total"], 1);
    let first_match = &text["fallback_text_matches"][0];
    assert_eq!(first_match["file"], "src/auth.ts");
    assert_eq!(first_match["line"], 1);
    assert_eq!(first_match["match"], "API_FALLBACK_MARKER");
    assert_contract_matches("search_wp_d_text_fallback.json", &text);

    // No symbol or text hits -> structured negative evidence.
    let evidence = assert_ok(&server, json!({ "query": "zzz_nonexistent_zzz" }));
    assert_eq!(evidence["total"], 0);
    assert_eq!(evidence["evidence"]["verdict"], "not_found");
    assert_eq!(evidence["evidence"]["query_expanded"], false);
    assert_eq!(evidence["evidence"]["scope"], "full_index");
    assert_contract_matches("search_wp_d_evidence.json", &evidence);
}

#[test]
fn module_body_symbols_are_filtered_unless_requested() {
    let (_tmp, server) = setup();
    let mut extracted = ExtractedFile {
        path: "src/generated.ts".to_string(),
        language: Language::TypeScript,
        content_hash: "hash-generated".to_string(),
        byte_length: 128,
        symbols: Vec::new(),
        calls: Vec::new(),
        imports: Vec::new(),
    };
    let symbol = ExtractedSymbol::new(
        "src/generated.ts",
        "__module__generated",
        "function",
        Some("__module__generated".to_string()),
        None,
        Some("(module body) src/generated.ts".to_string()),
        0,
        20,
        1,
        1,
    );
    extracted.symbols.push(symbol);
    server
        .context()
        .store
        .persist_extracted_file(&extracted, None)
        .unwrap();

    let hidden = assert_ok(&server, json!({ "query": "generated" }));
    assert!(hidden["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|it| !it["name"].as_str().unwrap_or("").starts_with("__module__")));

    let asked = assert_ok(&server, json!({ "query": "__module__" }));
    assert!(asked["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|it| it["name"] == "__module__generated"));
}

#[test]
fn zero_index_fallback_scans_the_project_root() {
    let tmp = TempDir::from_fixture("wp-d-zero", "wp-d/search-repo");
    // Root ignore rules: .traceignore must win over .gitignore content; both
    // skip files before their contents are scanned.
    std::fs::write(tmp.join(".traceignore"), "secret.txt\n").unwrap();
    std::fs::write(tmp.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(tmp.join("secret.txt"), "AuthService SECRET_MARKER\n").unwrap();
    std::fs::write(tmp.join("ignored.txt"), "AuthService IGNORED_MARKER\n").unwrap();
    // Hidden names and env files must never be read by the fallback walk.
    std::fs::write(tmp.join(".env"), "AuthService ENV_SECRET_MARKER\n").unwrap();
    std::fs::write(tmp.join("prod.env"), "AuthService PROD_ENV_MARKER\n").unwrap();
    std::fs::write(tmp.join(".npmrc"), "AuthService NPMRC_SECRET_MARKER\n").unwrap();
    std::fs::create_dir_all(tmp.join(".config")).unwrap();
    std::fs::write(
        tmp.join(".config/config.ts"),
        "AuthService HIDDEN_CONFIG_MARKER\n",
    )
    .unwrap();

    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();
    let payload = assert_ok(&server, json!({ "query": "AuthService" }));
    assert_eq!(payload["fallback"], true);
    assert_eq!(payload["search_mode"], "zero_index_fallback");
    assert!(payload["total"].as_u64().unwrap() >= 1);
    assert_eq!(
        payload["reason"],
        "Using on-the-fly search — index unavailable or stale"
    );
    assert!(payload["hint"].as_str().unwrap().contains("reindex"));
    assert!(payload["_hint"]
        .as_str()
        .unwrap()
        .starts_with("Empty index for "));
    let matches = payload["matches"].as_array().unwrap();
    for skipped in [
        "secret.txt",
        "ignored.txt",
        ".env",
        "prod.env",
        ".npmrc",
        ".config/config.ts",
    ] {
        assert!(matches.iter().all(|m| m["file"] != skipped), "{skipped}");
    }
    assert!(matches.iter().all(|m| {
        let text = m["text"].as_str().unwrap_or("");
        !text.contains("SECRET_MARKER")
            && !text.contains("IGNORED_MARKER")
            && !text.contains("PROD_ENV_MARKER")
            && !text.contains("HIDDEN_CONFIG_MARKER")
    }));
    let first = &matches[0];
    assert_eq!(first["file"], "src/auth.ts");
    assert!(first["line"].is_number());
    assert!(first["text"].as_str().unwrap().contains("AuthService"));
}

#[test]
fn validation_and_former_unsupported_params_are_rejected_or_accpted() {
    let (_tmp, server) = setup();
    for args in [
        json!({}),
        json!({ "query": "" }),
        json!({ "query": "x", "limit": 0 }),
        json!({ "query": "x", "limit": 501 }),
        json!({ "query": "x", "offset": -1 }),
        json!({ "query": "x", "fuzzy_threshold": 1.5 }),
        json!({ "query": "x", "max_edit_distance": 0 }),
        json!({ "query": "x", "semantic": "bogus" }),
        json!({ "query": "x", "mode": "grep" }),
        json!({ "query": "x", "retriever": "bogus" }),
        json!({ "query": "x", "detail_level": "medium" }),
        json!({ "query": "x", "output_format": "yaml" }),
        json!({ "query": "x".repeat(501) }),
    ] {
        let (is_error, payload) = call_search(&server, args.clone());
        assert!(is_error, "expected invalid_input for {args}");
        assert_eq!(payload["error"]["code"], "invalid_input", "{args}");
    }

    // Every formerly-unsupported search parameter now answers normally.
    for args in [
        json!({ "query": "user", "mode": "tiered" }),
        json!({ "query": "user", "fuzzy": true }),
        json!({ "query": "user", "semantic": "on" }),
        json!({ "query": "login", "fusion": true }),
        json!({ "query": "user", "retriever": "lexical" }),
        json!({ "query": "user", "decorator": "Missing" }),
    ] {
        let payload = assert_ok(&server, args.clone());
        assert!(payload.is_object(), "{args}");
    }
}
