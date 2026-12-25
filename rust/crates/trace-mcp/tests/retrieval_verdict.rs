// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Uniform retrieval verdict (P0.4): `search`, `find_usages`, `get_symbol`,
//! `get_outline` must each report `_meta.verdict` + `_meta.reasons` and an
//! optional `_meta.coverage` object from real index conditions.

use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_testkit::{write_file, TempDir};

fn full_server(tmp: &TempDir) -> Server {
    let mut options = ServerOptions::from_env();
    options.preset = Some("full".to_string());
    Server::with_options(tmp.path(), tmp.db_path(), options).unwrap()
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

fn meta(payload: &Value) -> &Value {
    payload
        .get("_meta")
        .unwrap_or_else(|| panic!("missing _meta: {payload}"))
}

fn reasons(payload: &Value) -> Vec<String> {
    meta(payload)["reasons"]
        .as_array()
        .unwrap_or_else(|| panic!("missing reasons: {payload}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

fn indexed_fixture(tag: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture(tag, "wp-c");
    index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    let server = full_server(&tmp);
    (tmp, server)
}

fn empty_index_server(tag: &str) -> (TempDir, Server) {
    let tmp = TempDir::new(tag);
    let server = full_server(&tmp);
    (tmp, server)
}

/// Repo with 25 resolved TypeScript call edges plus one isolated symbol and
/// one symbol that only appears in comments (resolver-gap probe).
fn index_calls_repo(tag: &str) -> (TempDir, Server) {
    let tmp = TempDir::new(tag);
    write_file(
        tmp.path(),
        "src/sink.ts",
        "export function sink(): number {\n  return 1;\n}\n",
    );
    for i in 0..25 {
        write_file(
            tmp.path(),
            &format!("src/caller{i}.ts"),
            &format!(
                "import {{ sink }} from './sink';\nexport function caller{i}(): number {{\n  return sink();\n}}\n"
            ),
        );
    }
    write_file(
        tmp.path(),
        "src/lonely.ts",
        "export function lonely(): number {\n  return 2;\n}\n",
    );
    write_file(
        tmp.path(),
        "src/orphan.ts",
        "// orphanFn is called dynamically\n// orphanFn again\n// and orphanFn once more\nexport function orphanFn(): number {\n  return 3;\n}\n",
    );
    index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    let server = full_server(&tmp);
    // Treat the indexed call edges as resolved so the target language has a
    // healthy call-resolution share (the adjacency under test is the verdict).
    server
        .context()
        .store
        .connection()
        .execute(
            "UPDATE edges SET resolution_tier = 'ast_resolved' \
             WHERE edge_type_id IN (SELECT id FROM edge_types WHERE name IN ('calls','references'))",
            [],
        )
        .unwrap();
    (tmp, server)
}

#[test]
fn search_verdict_found_absent_partial_and_minimal() {
    let (_tmp, server) = indexed_fixture("verdict-search");

    let (is_error, found) = call(&server, "search", json!({ "query": "AuthService" }));
    assert!(!is_error, "{found}");
    assert_eq!(meta(&found)["verdict"], "found");
    assert!(reasons(&found).is_empty());
    assert!(meta(&found)["coverage"]["indexed_files"].as_i64().unwrap() >= 6);

    let (is_error, absent) = call(&server, "search", json!({ "query": "zzzNoSuchSymbol999" }));
    assert!(!is_error, "{absent}");
    assert_eq!(meta(&absent)["verdict"], "absent");
    assert_eq!(reasons(&absent), vec!["no_match"]);

    let (is_error, partial) = call(&server, "search", json!({ "query": "number", "limit": 1 }));
    assert!(!is_error, "{partial}");
    assert!(partial["total"].as_u64().unwrap() > 1, "{partial}");
    assert_eq!(meta(&partial)["verdict"], "partial");
    assert_eq!(reasons(&partial), vec!["results_truncated"]);

    let (is_error, named_partial) = call(
        &server,
        "search",
        json!({ "query": "number", "retriever": "lexical", "limit": 1 }),
    );
    assert!(!is_error, "{named_partial}");
    assert_eq!(named_partial["retriever"], "lexical");
    assert_eq!(named_partial["items"].as_array().unwrap().len(), 1);
    assert_eq!(named_partial["total"], 1);
    assert_eq!(meta(&named_partial)["verdict"], "partial");
    assert_eq!(reasons(&named_partial), vec!["results_truncated"]);

    let (is_error, minimal) = call(
        &server,
        "search",
        json!({ "query": "AuthService", "detail_level": "minimal" }),
    );
    assert!(!is_error, "{minimal}");
    assert_eq!(meta(&minimal)["verdict"], "found");
    assert!(meta(&minimal).get("coverage").is_none());
}

#[test]
fn search_verdict_degraded_empty_and_partial_index() {
    // Empty index: zero-index fallback runs and is reported as degraded.
    let (tmp, server) = empty_index_server("verdict-search-empty");
    write_file(
        tmp.path(),
        "src/x.ts",
        "export const needleSearchToken = 1;\n",
    );
    let (is_error, fallback) = call(&server, "search", json!({ "query": "needleSearchToken" }));
    assert!(!is_error, "{fallback}");
    assert_eq!(fallback["search_mode"], "zero_index_fallback");
    assert_eq!(meta(&fallback)["verdict"], "degraded");
    assert_eq!(reasons(&fallback), vec!["index_empty", "fallback_scan"]);
    assert_eq!(meta(&fallback)["coverage"]["indexed_files"], 0);
    assert_eq!(meta(&fallback)["coverage"]["fallback_scan"], true);

    // Partial index: a failed file degrades a zero-result absence claim.
    let (_tmp2, server2) = indexed_fixture("verdict-search-partial");
    server2
        .context()
        .store
        .connection()
        .execute(
            "UPDATE files SET status = 'error' WHERE id = (SELECT id FROM files LIMIT 1)",
            [],
        )
        .unwrap();
    let (is_error, degraded) = call(&server2, "search", json!({ "query": "zzzNoSuchSymbol999" }));
    assert!(!is_error, "{degraded}");
    assert_eq!(meta(&degraded)["verdict"], "degraded");
    assert_eq!(reasons(&degraded), vec!["index_partial"]);
    assert_eq!(meta(&degraded)["coverage"]["error_files"], 1);
}

// ── get_symbol ──────────────────────────────────────────────────────────────

#[test]
fn get_symbol_verdict_found_partial_absent_and_not_indexed() {
    let (tmp, server) = indexed_fixture("verdict-symbol");
    let symbol_id = "src/auth.ts::AuthService::login#method";

    let (is_error, found) = call(&server, "get_symbol", json!({ "symbol_id": symbol_id }));
    assert!(!is_error, "{found}");
    assert_eq!(meta(&found)["verdict"], "found");
    assert!(reasons(&found).is_empty());

    let (is_error, partial) = call(
        &server,
        "get_symbol",
        json!({ "symbol_id": symbol_id, "max_lines": 1 }),
    );
    assert!(!is_error, "{partial}");
    assert_eq!(partial["truncated"], true);
    assert_eq!(meta(&partial)["verdict"], "partial");
    assert_eq!(reasons(&partial), vec!["results_truncated"]);

    let (is_error, absent) = call(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/auth.ts::Missing#function" }),
    );
    assert!(is_error);
    assert_eq!(meta(&absent)["verdict"], "absent");
    assert_eq!(reasons(&absent), vec!["no_match"]);

    // Empty arguments still produce the lookup-error verdict metadata.
    let (is_error, empty_args) = call(&server, "get_symbol", json!({}));
    assert!(is_error, "{empty_args}");
    assert_eq!(meta(&empty_args)["verdict"], "absent");
    assert_eq!(reasons(&empty_args), vec!["no_match"]);

    write_file(tmp.path(), "src/ghost.ts", "export function ghost() {}\n");
    let (is_error, not_indexed) = call(
        &server,
        "get_symbol",
        json!({ "symbol_id": "src/ghost.ts::Ghost#class" }),
    );
    assert!(is_error);
    assert_eq!(meta(&not_indexed)["verdict"], "degraded");
    assert_eq!(reasons(&not_indexed), vec!["not_indexed"]);
}

#[test]
fn get_symbol_verdict_degraded_ambiguous_and_empty_index() {
    let tmp = TempDir::new("verdict-symbol-ambiguous");
    write_file(
        tmp.path(),
        "src/alpha.ts",
        "export class Alpha {\n  run(): number { return 1; }\n}\n",
    );
    write_file(
        tmp.path(),
        "src/beta.ts",
        "export class Beta {\n  run(): number { return 2; }\n}\n",
    );
    index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    let server = full_server(&tmp);
    let (is_error, ambiguous) = call(&server, "get_symbol", json!({ "fqn": "run" }));
    assert!(is_error, "{ambiguous}");
    assert_eq!(meta(&ambiguous)["verdict"], "degraded");
    assert_eq!(reasons(&ambiguous), vec!["symbol_ambiguous"]);

    let (_tmp, empty) = empty_index_server("verdict-symbol-empty");
    let (is_error, payload) = call(&empty, "get_symbol", json!({ "symbol_id": "Foo" }));
    assert!(is_error);
    assert_eq!(meta(&payload)["verdict"], "degraded");
    assert_eq!(reasons(&payload), vec!["index_empty"]);
}

// ── get_outline ─────────────────────────────────────────────────────────────

#[test]
fn get_outline_verdict_found_minimal_absent_and_partial() {
    let (_tmp, server) = indexed_fixture("verdict-outline");
    let (is_error, found) = call(&server, "get_outline", json!({ "path": "src/auth.ts" }));
    assert!(!is_error, "{found}");
    assert_eq!(meta(&found)["verdict"], "found");
    assert!(reasons(&found).is_empty());

    let (is_error, minimal) = call(
        &server,
        "get_outline",
        json!({ "path": "src/auth.ts", "detail_level": "minimal" }),
    );
    assert!(!is_error, "{minimal}");
    assert_eq!(
        meta(&minimal),
        &json!({ "verdict": "found", "reasons": [] })
    );

    // File indexed with no declarations on a healthy index -> confident absent;
    // a failed file with no symbols degrades the empty outline.
    let tmp2 = TempDir::new("verdict-outline-absent");
    write_file(tmp2.path(), "src/blank.ts", "// no declarations here\n");
    write_file(tmp2.path(), "src/broken.ts", "// broken\n");
    index_repository(&IndexOptions::new(tmp2.path(), tmp2.db_path())).unwrap();
    let server2 = full_server(&tmp2);
    let (is_error, absent) = call(&server2, "get_outline", json!({ "path": "src/blank.ts" }));
    assert!(!is_error, "{absent}");
    assert_eq!(absent["symbols"], json!([]));
    assert_eq!(meta(&absent)["verdict"], "absent");
    assert_eq!(reasons(&absent), vec!["no_match"]);

    server2
        .context()
        .store
        .connection()
        .execute(
            "UPDATE files SET status = 'error' WHERE path = 'src/broken.ts'",
            [],
        )
        .unwrap();
    let (is_error, partial_index) =
        call(&server2, "get_outline", json!({ "path": "src/broken.ts" }));
    assert!(!is_error, "{partial_index}");
    assert_eq!(meta(&partial_index)["verdict"], "degraded");
    assert_eq!(reasons(&partial_index), vec!["index_partial"]);
}

#[test]
fn get_outline_verdict_degraded_unsupported_not_indexed_and_empty() {
    // Indexed row whose language is unknown / has no parser support.
    let tmp = TempDir::new("verdict-outline-unsupported");
    write_file(tmp.path(), "src/blob.xyz", "opaque bytes\n");
    let server = full_server(&tmp);
    let mtime_ms = std::fs::metadata(tmp.join("src/blob.xyz"))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    server
        .context()
        .store
        .insert_file("src/blob.xyz", None, None, Some(12), None, Some(mtime_ms))
        .unwrap();
    let (is_error, unsupported) = call(&server, "get_outline", json!({ "path": "src/blob.xyz" }));
    assert!(!is_error, "{unsupported}");
    assert_eq!(meta(&unsupported)["verdict"], "degraded");
    assert_eq!(reasons(&unsupported), vec!["unsupported_language"]);

    // File exists on disk but is not indexed.
    let (tmp2, server2) = indexed_fixture("verdict-outline-not-indexed");
    write_file(tmp2.path(), "src/ghost.ts", "export function ghost() {}\n");
    let (is_error, not_indexed) = call(&server2, "get_outline", json!({ "path": "src/ghost.ts" }));
    assert!(is_error, "{not_indexed}");
    assert_eq!(meta(&not_indexed)["verdict"], "degraded");
    assert_eq!(reasons(&not_indexed), vec!["not_indexed"]);

    // Minimal detail drops coverage from error payloads too.
    let (is_error, minimal_not_indexed) = call(
        &server2,
        "get_outline",
        json!({ "path": "src/ghost.ts", "detail_level": "minimal" }),
    );
    assert!(is_error, "{minimal_not_indexed}");
    assert_eq!(
        meta(&minimal_not_indexed),
        &json!({ "verdict": "degraded", "reasons": ["not_indexed"] })
    );

    let (_tmp3, empty) = empty_index_server("verdict-outline-empty");
    let (is_error, payload) = call(&empty, "get_outline", json!({ "path": "src/whatever.ts" }));
    assert!(is_error);
    assert_eq!(meta(&payload)["verdict"], "degraded");
    assert_eq!(reasons(&payload), vec!["index_empty"]);
}

// ── find_usages ─────────────────────────────────────────────────────────────

#[test]
fn find_usages_verdict_found_partial_absent_resolver_gap_and_minimal() {
    let (_tmp, server) = index_calls_repo("verdict-usages");

    let (is_error, found) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/sink.ts::sink#function" }),
    );
    assert!(!is_error, "{found}");
    assert_eq!(meta(&found)["verdict"], "found");
    assert!(reasons(&found).is_empty());

    let (is_error, partial) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/sink.ts::sink#function", "limit": 1 }),
    );
    assert!(!is_error, "{partial}");
    assert!(partial["total"].as_u64().unwrap() > 1, "{partial}");
    assert_eq!(meta(&partial)["verdict"], "partial");
    assert_eq!(reasons(&partial), vec!["results_truncated"]);

    let (is_error, minimal) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/sink.ts::sink#function", "detail_level": "minimal" }),
    );
    assert!(!is_error, "{minimal}");
    assert_eq!(
        meta(&minimal),
        &json!({ "verdict": "found", "reasons": [] })
    );

    let (is_error, absent) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/lonely.ts::lonely#function" }),
    );
    assert!(!is_error, "{absent}");
    assert_eq!(absent["total"], 0);
    assert_eq!(meta(&absent)["verdict"], "absent", "payload: {absent}");
    assert_eq!(reasons(&absent), vec!["no_match"]);

    let (is_error, gap) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/orphan.ts::orphanFn#function" }),
    );
    assert!(!is_error, "{gap}");
    assert_eq!(gap["evidence"]["verdict"], "resolver_gap_suspected");
    assert_eq!(meta(&gap)["verdict"], "degraded");
    assert_eq!(reasons(&gap), vec!["resolver_gap_suspected"]);
}

#[test]
fn find_usages_verdict_degraded_no_call_edges_and_not_indexed() {
    // Language has no call edges at all -> coverage caveat, not absence.
    let tmp = TempDir::new("verdict-usages-no-edges");
    write_file(
        tmp.path(),
        "src/lonely.ts",
        "export function lonely(): number {\n  return 1;\n}\n",
    );
    index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    let server = full_server(&tmp);
    let (is_error, payload) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/lonely.ts::lonely#function" }),
    );
    assert!(!is_error, "{payload}");
    assert!(payload.get("empty_result_note").is_some(), "{payload}");
    assert_eq!(meta(&payload)["verdict"], "degraded");
    assert_eq!(reasons(&payload), vec!["no_call_edges"]);

    // Error path: NOT_FOUND for a file that exists on disk but is not indexed.
    write_file(tmp.path(), "src/ghost.ts", "export function ghost() {}\n");
    let (is_error, not_indexed) = call(
        &server,
        "find_usages",
        json!({ "file_path": "src/ghost.ts" }),
    );
    assert!(is_error, "{not_indexed}");
    assert_eq!(meta(&not_indexed)["verdict"], "degraded");
    assert_eq!(reasons(&not_indexed), vec!["not_indexed"]);

    // Minimal detail drops coverage from find_usages error payloads too.
    let (is_error, minimal_not_indexed) = call(
        &server,
        "find_usages",
        json!({ "file_path": "src/ghost.ts", "detail_level": "minimal" }),
    );
    assert!(is_error, "{minimal_not_indexed}");
    assert_eq!(
        meta(&minimal_not_indexed),
        &json!({ "verdict": "degraded", "reasons": ["not_indexed"] })
    );
}

#[test]
fn find_usages_reports_repo_stale_with_references_and_minimal() {
    let (tmp, server) = index_calls_repo("verdict-usages-repo-stale");
    std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
    std::fs::write(
        tmp.path().join(".git/HEAD"),
        format!("{}\n", "a".repeat(40)),
    )
    .unwrap();
    server
        .context()
        .store
        .set_repo_metadata("index_head_sha", &"b".repeat(40))
        .unwrap();

    let (is_error, payload) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/sink.ts::sink#function" }),
    );
    assert!(!is_error, "{payload}");
    assert_eq!(meta(&payload)["verdict"], "found");
    assert_eq!(reasons(&payload), vec!["index_stale"]);
    assert_eq!(meta(&payload)["coverage"]["stale"], true);
    assert_eq!(payload["_meta"]["freshness"]["repo_is_stale"], true);

    let (is_error, minimal) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/sink.ts::sink#function", "detail_level": "minimal" }),
    );
    assert!(!is_error, "{minimal}");
    assert_eq!(
        meta(&minimal),
        &json!({ "verdict": "found", "reasons": ["index_stale"] })
    );
}

#[test]
fn find_usages_verdict_error_path_confident_absent_and_empty_index() {
    let (_tmp, server) = index_calls_repo("verdict-usages-absent");
    let (is_error, absent) = call(
        &server,
        "find_usages",
        json!({ "symbol_id": "src/lonely.ts::missing#function" }),
    );
    assert!(is_error, "{absent}");
    assert_eq!(meta(&absent)["verdict"], "absent");
    assert_eq!(reasons(&absent), vec!["no_match"]);

    let (_tmp2, empty) = empty_index_server("verdict-usages-empty");
    let (is_error, payload) = call(&empty, "find_usages", json!({ "symbol_id": "Foo" }));
    assert!(is_error);
    assert_eq!(meta(&payload)["verdict"], "degraded");
    assert_eq!(reasons(&payload), vec!["index_empty"]);
}
