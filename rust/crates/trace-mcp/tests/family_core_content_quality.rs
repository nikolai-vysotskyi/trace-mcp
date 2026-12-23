// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Content-quality and token-economy tests for the core/projects/git family:
//! TOON encoding + size measurements, truncation metadata, empty-result
//! guidance, actionable errors, deterministic ordering and branch coverage
//! that the exact-equality F1 snapshots cannot exercise.

use std::collections::HashSet;
use std::process::Command;
use std::sync::Mutex;

use rusqlite::Connection;
use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::{write_file, TempDir};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn setup_repo() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("cq-mcp", "sample-repo");
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_indexed, 8);
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();
    (tmp, server)
}

fn setup_fixture(fixture: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("cq-fixture", fixture);
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert!(report.files_indexed >= 1, "fixture {fixture} should index");
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();
    (tmp, server)
}

fn call_tool_raw(server: &Server, name: &str, args: Value) -> (bool, String) {
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args },
        }))
        .expect("response for tools/call");
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content")
        .to_string();
    (is_error, text)
}

fn call_tool_json(server: &Server, name: &str, args: Value) -> (bool, Value) {
    let (is_error, text) = call_tool_raw(server, name, args);
    let payload: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("tool {name} payload is not JSON ({e}): {text}"));
    (is_error, payload)
}

fn exec_sql(db_path: &std::path::Path, sql: &str) {
    let conn = Connection::open(db_path).unwrap();
    conn.execute_batch(sql).unwrap();
}

fn query_i64(db_path: &std::path::Path, sql: &str) -> i64 {
    let conn = Connection::open(db_path).unwrap();
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn git(repo: &std::path::Path, args: &[&str], date: Option<&str>) {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args);
    if let Some(date) = date {
        cmd.env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
    }
    let out = cmd.output().expect("spawn git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

struct EnvGuard {
    key: &'static str,
    prev: Option<String>,
}

impl EnvGuard {
    fn set(key: &'static str, value: &str) -> Self {
        let prev = std::env::var(key).ok();
        std::env::set_var(key, value);
        Self { key, prev }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

fn setup_git_fixture() -> TempDir {
    let tmp = TempDir::from_fixture("cq-git", "sample-repo");
    git(tmp.path(), &["init", "-q"], None);
    git(tmp.path(), &["add", "-A"], None);
    git(
        tmp.path(),
        &["commit", "-q", "-m", "initial"],
        Some("2026-01-01T00:00:00+00:00"),
    );
    let auth_path = tmp.join("src/auth.ts");
    let mut content = std::fs::read_to_string(&auth_path).unwrap();
    content.push_str("\n// touched in second commit\n");
    std::fs::write(&auth_path, content).unwrap();
    git(tmp.path(), &["add", "-A"], None);
    git(
        tmp.path(),
        &["commit", "-q", "-m", "touch auth"],
        Some("2026-01-08T00:00:00+00:00"),
    );
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_indexed, 8);
    exec_sql(
        &tmp.db_path(),
        "UPDATE symbols SET cyclomatic = 12, max_nesting = 6, param_count = 4 \
         WHERE symbol_id = 'src/auth.ts::AuthService::login#method';\
         UPDATE symbols SET cyclomatic = 7, max_nesting = 3, param_count = 2 \
         WHERE symbol_id = 'src/utils/math.js::add#function';",
    );
    tmp
}

// ── TOON output + measured token/size savings ──────────────────────────────

#[test]
fn toon_output_for_tabular_git_tools_and_measurements() {
    let tmp = setup_git_fixture();
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();

    let cases: [(&str, Value, &str); 3] = [
        ("get_git_churn", json!({ "limit": 50 }), "results"),
        (
            "get_risk_hotspots",
            json!({ "since_days": 3650 }),
            "hotspots",
        ),
        ("get_complexity_report", json!({}), "symbols"),
    ];

    let mut total_json_bytes = 0usize;
    let mut total_toon_bytes = 0usize;
    for (tool, base_args, array_key) in cases {
        let (is_error, json_text) = call_tool_raw(&server, tool, base_args.clone());
        assert!(!is_error, "{tool} default JSON failed: {json_text}");
        let json_value: Value = serde_json::from_str(&json_text).expect("default JSON parses");
        assert!(
            json_value[array_key].is_array(),
            "{tool}: expected array key {array_key}"
        );

        // markdown keeps the JSON passthrough contract.
        let mut md_args = base_args.clone();
        md_args["output_format"] = json!("markdown");
        let (md_err, md_text) = call_tool_raw(&server, tool, md_args);
        assert!(!md_err, "{tool} markdown failed: {md_text}");
        let md_value: Value = serde_json::from_str(&md_text).expect("markdown is JSON");
        assert_eq!(md_value, json_value, "{tool} markdown must equal JSON");

        // toon returns real TOON text matching the encoder.
        let mut toon_args = base_args.clone();
        toon_args["output_format"] = json!("toon");
        let (toon_err, toon_text) = call_tool_raw(&server, tool, toon_args);
        assert!(!toon_err, "{tool} toon failed: {toon_text}");
        let expected = trace_mcp::toon::encode(&json_value);
        assert_eq!(toon_text, expected, "{tool} TOON must match encoder");
        assert_ne!(toon_text, json_text, "{tool} TOON must differ from JSON");
        assert!(
            serde_json::from_str::<Value>(&toon_text).is_err(),
            "{tool} TOON should not be valid JSON"
        );

        let json_bytes = json_text.len();
        let toon_bytes = toon_text.len();
        let json_tokens = json_bytes.div_ceil(4);
        let toon_tokens = toon_bytes.div_ceil(4);
        let saved_pct = (json_bytes.saturating_sub(toon_bytes) as f64) * 100.0 / json_bytes as f64;
        eprintln!(
            "MEASURE {tool}: json_bytes={json_bytes} toon_bytes={toon_bytes} json_tokens~{json_tokens} toon_tokens~{toon_tokens} saved={saved_pct:.1}%"
        );
        total_json_bytes += json_bytes;
        total_toon_bytes += toon_bytes;
    }
    let total_saved = (total_json_bytes.saturating_sub(total_toon_bytes) as f64) * 100.0
        / total_json_bytes as f64;
    eprintln!(
        "MEASURE TOTAL(3 tools): json_bytes={total_json_bytes} toon_bytes={total_toon_bytes} saved={total_saved:.1}%"
    );
    assert!(
        total_toon_bytes < total_json_bytes,
        "TOON should reduce payload size for tabular git tools"
    );
}

// ── truncation flags, empty envelopes and recommendations ──────────────────

#[test]
fn truncation_flags_and_empty_guidance() {
    let (tmp, server) = setup_repo();

    // Non-git project: shape-complete empty envelopes with guidance.
    let (is_error, churn) = call_tool_json(&server, "get_git_churn", json!({}));
    assert!(!is_error);
    assert_eq!(
        churn["message"],
        "No git history available or no matching files"
    );
    assert_eq!(churn["results"], json!([]));
    assert_eq!(churn["total"], 0);
    assert!(churn["recommendations"]
        .as_array()
        .is_some_and(|a| !a.is_empty()));
    assert!(!churn.as_object().unwrap().contains_key("truncated"));

    let (is_error, hotspots) = call_tool_json(&server, "get_risk_hotspots", json!({}));
    assert!(!is_error);
    assert_eq!(hotspots["hotspots"], json!([]));
    assert_eq!(hotspots["total"], 0);
    assert!(hotspots["_warnings"].is_array());
    assert!(hotspots["recommendations"]
        .as_array()
        .is_some_and(|a| !a.is_empty()));

    // Complexity: truncation metadata when page hits limit, empty guidance otherwise.
    exec_sql(
        &tmp.db_path(),
        "UPDATE symbols SET cyclomatic = 10, max_nesting = 4, param_count = 3 \
         WHERE symbol_id = 'src/auth.ts::AuthService::login#method';\
         UPDATE symbols SET cyclomatic = 6, max_nesting = 2, param_count = 0 \
         WHERE symbol_id = 'src/auth.ts::AuthService#class';",
    );
    let (is_error, truncated) =
        call_tool_json(&server, "get_complexity_report", json!({ "limit": 1 }));
    assert!(!is_error);
    assert_eq!(truncated["total"], 1);
    assert_eq!(truncated["truncated"], true);
    assert_eq!(truncated["total_matching"], 2);
    assert_eq!(truncated["symbols"].as_array().unwrap().len(), 1);

    let (_, empty) = call_tool_json(
        &server,
        "get_complexity_report",
        json!({ "min_cyclomatic": 999 }),
    );
    assert_eq!(empty["total"], 0);
    assert!(empty["symbols"].as_array().is_some_and(|a| a.is_empty()));
    assert!(!empty.as_object().unwrap().contains_key("truncated"));
    let recs = empty["recommendations"].as_array().unwrap();
    assert!(recs[0].as_str().unwrap().contains("min_cyclomatic"));

    // Absolute / "./" file_path normalizes to the repo-relative path.
    let abs_auth = tmp.join("src/auth.ts").display().to_string();
    let (_, by_abs) = call_tool_json(
        &server,
        "get_complexity_report",
        json!({ "file_path": abs_auth, "min_cyclomatic": 7 }),
    );
    let (_, by_rel) = call_tool_json(
        &server,
        "get_complexity_report",
        json!({ "file_path": "./src/auth.ts", "min_cyclomatic": 7 }),
    );
    assert_eq!(by_abs["total"], 1);
    assert_eq!(by_abs, by_rel);

    // Artifacts: seeded details omit nulls/duplication; limit sets total_matching.
    let model_file_id = query_i64(
        &tmp.db_path(),
        "SELECT id FROM files WHERE path = 'app/Models/User.php'",
    );
    let auth_file_id = query_i64(
        &tmp.db_path(),
        "SELECT id FROM files WHERE path = 'src/auth.ts'",
    );
    exec_sql(
        &tmp.db_path(),
        &format!(
            "INSERT INTO orm_models (file_id, name, orm, collection_or_table) VALUES ({model_file_id}, 'User', 'eloquent', 'users');\
             INSERT INTO migrations (file_id, table_name, operation) VALUES ({model_file_id}, 'users', 'create');\
             INSERT INTO routes (method, uri, handler, file_id, line) VALUES ('GET', '/users', 'UserController@index', {auth_file_id}, 10);\
             INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) VALUES ({auth_file_id}, 'DB_HOST', 'string', NULL, 'primary', 0, 2);"
        ),
    );
    let (is_error, arts) = call_tool_json(&server, "get_artifacts", json!({ "limit": 1 }));
    assert!(!is_error);
    assert_eq!(arts["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(arts["truncated"], true);
    assert_eq!(arts["total_matching"], 4);
    let (_, all_arts) = call_tool_json(&server, "get_artifacts", json!({ "limit": 10 }));
    assert!(!all_arts.as_object().unwrap().contains_key("truncated"));
    for art in all_arts["artifacts"].as_array().unwrap() {
        if let Some(details) = art.get("details").and_then(Value::as_object) {
            for (k, v) in details {
                assert!(!v.is_null(), "details must omit null value: {k}={v}");
                assert_ne!(k, "yamlKind", "details must not duplicate yamlKind");
            }
        }
    }

    // plan_batch_change with no matches carries guidance.
    let (is_error, plan) = call_tool_json(
        &server,
        "plan_batch_change",
        json!({
            "package": "no_such_package_zzz",
            "from_version": "1.0.0",
            "to_version": "2.0.0",
            "breaking_changes": ["none"]
        }),
    );
    assert!(!is_error);
    assert_eq!(plan["affected_count"], 0);
    assert!(plan["recommendations"]
        .as_array()
        .is_some_and(|a| !a.is_empty()));
}

// ── index health recommendations match warning conditions ───────────────────

#[test]
fn index_health_low_edge_density_emits_recommendation_while_ok() {
    let (tmp, server) = setup_repo();
    // Sample repo indexes 42 symbols / 19 edges. Add synthetic symbols so
    // edge density falls under 10% while status remains "ok" (no partial or
    // error files, no truncation).
    exec_sql(
        &tmp.db_path(),
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < 200) \
         INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) \
         SELECT (SELECT id FROM files WHERE path = 'src/auth.ts' LIMIT 1), \
                'synthetic::fn' || n, 'fn' || n, 'function', 0, 0, 1, 1 \
         FROM seq;",
    );
    let (is_error, health) = call_tool_json(&server, "get_index_health", json!({}));
    assert!(!is_error);
    assert_eq!(health["status"], "ok");
    assert!(health["stats"]["totalSymbols"].as_i64().unwrap() > 50);
    let edges = health["stats"]["totalEdges"].as_i64().unwrap();
    let symbols = health["stats"]["totalSymbols"].as_i64().unwrap();
    assert!(edges > 0 && edges * 10 < symbols);

    let warnings = health["warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("Low edge density")),
        "expected low edge density warning: {warnings:?}"
    );
    let recs = health["recommendations"].as_array().unwrap();
    assert!(
        recs.iter()
            .any(|r| r.as_str().unwrap().contains("Edge density is low")),
        "low edge density recommendation must not depend on status=degraded: {recs:?}"
    );
}

// ── verify_index non-ok guidance ────────────────────────────────────────────

#[test]
fn verify_index_repair_guidance_and_drop_vec_notes() {
    // missing file on disk -> warn + repair target
    let (tmp, server) = setup_repo();
    std::fs::remove_file(tmp.join("src/auth.ts")).unwrap();
    let (is_error, report) = call_tool_json(&server, "verify_index", json!({}));
    assert!(!is_error);
    assert_eq!(report["status"], "warn");
    assert_eq!(report["ok"], false);
    assert_eq!(report["summary"]["warn"], 1);
    assert_eq!(report["summary"]["error"], 0);
    let missing = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "missing_on_disk")
        .expect("missing_on_disk check");
    assert_eq!(missing["status"], "warn");
    assert_eq!(missing["count"], 1);
    assert_eq!(missing["repair"]["tool"], "reindex");
    assert_eq!(missing["repair"]["args"]["force"], true);
    let recs = report["recommendations"].as_array().unwrap();
    assert!(recs.iter().any(|r| r.as_str().unwrap().contains("reindex")));

    // missing required table -> error with count + repair target
    let (tmp2, server2) = setup_repo();
    exec_sql(&tmp2.db_path(), "DROP TABLE symbols_fts;");
    let (_, report2) = call_tool_json(&server2, "verify_index", json!({}));
    assert_eq!(report2["status"], "error");
    let req = report2["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "required_tables")
        .expect("required_tables check");
    assert_eq!(req["status"], "error");
    assert_eq!(req["count"], 1);
    assert!(req["detail"].as_str().unwrap().contains("symbols_fts"));
    assert_eq!(req["repair"]["tool"], "reindex");
    assert_eq!(report2["summary"]["error"], 1);

    // drop-vec detail no longer routes to unimplemented embed_repo; verify notes skip.
    let (_tmp3, server3) = setup_repo();
    let (is_error, dropped) =
        call_tool_json(&server3, "repair_index", json!({ "mode": "drop-vec" }));
    assert!(!is_error);
    assert_eq!(dropped["ok"], true);
    let detail = dropped["detail"].as_str().unwrap();
    assert!(detail.contains("FTS/BM25"), "detail: {detail}");
    assert!(!detail.contains("embed_repo"), "detail: {detail}");

    let (_, after) = call_tool_json(&server3, "verify_index", json!({}));
    assert_eq!(after["status"], "ok");
    assert!(after.get("summary").is_none());
    let notes = after["_notes"].as_array().unwrap();
    assert!(notes[0].as_str().unwrap().contains("embedding_dim"));
}

// ── antipatterns & code smells ──────────────────────────────────────────────

#[test]
fn antipattern_explicit_categories_truncation_and_smell_guards() {
    let (tmp, server) = setup_repo();
    exec_sql(
        &tmp.db_path(),
        "UPDATE symbols SET line_end = line_start + 80 \
         WHERE id IN (SELECT id FROM symbols \
                      WHERE kind IN ('method','function','constructor') \
                        AND line_start IS NOT NULL AND line_end IS NOT NULL \
                      ORDER BY id LIMIT 2);",
    );

    let (is_error, first) = call_tool_json(
        &server,
        "detect_antipatterns",
        json!({ "category": ["long_method"], "limit": 1 }),
    );
    assert!(!is_error);
    assert_eq!(first["findings"].as_array().unwrap().len(), 1);
    assert_eq!(first["findings"][0]["category"], "long_method");
    let total = first["total"].as_i64().expect("total pre-truncate");
    assert!(total >= 2, "expected at least 2 long methods, got {total}");
    assert_eq!(first["truncated"], true);
    let summary = first["summary"].as_object().unwrap();
    let summary_sum: i64 = summary.values().map(|v| v.as_i64().unwrap_or(0)).sum();
    assert_eq!(summary_sum, total, "summary is pre-truncate");
    let signals = first["_methodology"]["signals"].as_array().unwrap();
    assert_eq!(signals.len(), 1, "explicit category filters methodology");
    assert!(signals[0].as_str().unwrap().starts_with("long_method:"));

    // Determinism across repeated calls.
    let (_, second) = call_tool_json(
        &server,
        "detect_antipatterns",
        json!({ "category": ["long_method"], "limit": 10 }),
    );
    assert_eq!(second["findings"].as_array().unwrap().len() as i64, total);
    assert_eq!(first["findings"][0], second["findings"][0]);

    // Explicit unimplemented category is surfaced instead of pretending coverage.
    let (_, unimpl) = call_tool_json(
        &server,
        "detect_antipatterns",
        json!({ "category": ["n_plus_one_risk"] }),
    );
    assert_eq!(
        unimpl["unimplemented_categories"],
        json!(["n_plus_one_risk"])
    );
    assert_eq!(
        unimpl["scope_by_category"]["n_plus_one_risk"]["status"],
        "not_implemented"
    );
    assert_eq!(unimpl["files_analyzed"], 0);
    assert!(unimpl["_warnings"].is_array());
    assert_eq!(unimpl["findings"], json!([]));

    let (is_err, bad_cat) = call_tool_json(
        &server,
        "detect_antipatterns",
        json!({ "category": ["nope"] }),
    );
    assert!(is_err);
    assert_eq!(bad_cat["error"]["code"], "invalid_input");
    assert!(bad_cat["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Allowed values"));

    // scan_code_smells: truncation flag only when true, hint on empty, tags scoped.
    let (_ftmp, f1server) = setup_fixture("f1");
    let (is_error, smells) = call_tool_json(&f1server, "scan_code_smells", json!({}));
    assert!(!is_error);
    assert_eq!(smells["total"], 3);
    assert!(!smells.as_object().unwrap().contains_key("truncated"));

    let (_, limited) = call_tool_json(&f1server, "scan_code_smells", json!({ "limit": 1 }));
    assert_eq!(limited["total"], 3);
    assert_eq!(limited["truncated"], true);
    assert_eq!(limited["findings"].as_array().unwrap().len(), 1);

    let (_, high) = call_tool_json(
        &f1server,
        "scan_code_smells",
        json!({ "priority_threshold": "high" }),
    );
    assert_eq!(high["total"], 0);
    assert!(high["hint"]
        .as_str()
        .unwrap()
        .contains("priority_threshold"));

    let (_, tagged) = call_tool_json(&f1server, "scan_code_smells", json!({ "tags": ["FIXME"] }));
    let cats: Vec<&str> = tagged["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["category"].as_str())
        .collect();
    assert!(
        cats.contains(&"debug_artifact"),
        "tags filter must only apply to todo_comment, got {cats:?}"
    );
    assert!(!cats.contains(&"todo_comment"), "tag mismatch filters TODO");

    let (is_err, bad_smell) = call_tool_json(
        &f1server,
        "scan_code_smells",
        json!({ "category": ["nope"] }),
    );
    assert!(is_err);
    assert!(bad_smell["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Allowed values"));
}

// ── minimal context next steps ──────────────────────────────────────────────

#[test]
fn minimal_context_next_steps_use_registered_tools() {
    let (_tmp, server) = setup_repo();
    let response = server
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .unwrap();
    let registered: HashSet<String> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();

    let forbidden = [
        "scan_security",
        "assess_change_risk",
        "plan_turn",
        "get_feature_context",
    ];
    for (intent, expected) in [
        ("review", "scan_code_smells"),
        ("refactor", "get_complexity_report"),
        ("add_feature", "get_task_context"),
    ] {
        let (is_error, ctx) =
            call_tool_json(&server, "get_minimal_context", json!({ "intent": intent }));
        assert!(!is_error);
        let steps = ctx["next_steps"].as_array().unwrap();
        let names: Vec<&str> = steps.iter().filter_map(|s| s["tool"].as_str()).collect();
        assert!(
            names.contains(&expected),
            "{intent}: missing {expected} in {names:?}"
        );
        for bad in forbidden {
            assert!(!names.contains(&bad), "{intent}: dead-end tool {bad}");
        }
        for name in &names {
            assert!(
                registered.contains(*name),
                "{intent}: next_step tool {name} is not registered"
            );
        }
        if intent == "add_feature" {
            let dup = steps
                .iter()
                .find(|s| s["tool"] == "check_duplication")
                .unwrap();
            assert!(dup["args"]["name"].as_str().is_some());
            let search = steps.iter().find(|s| s["tool"] == "search").unwrap();
            assert!(search["args"]["query"].as_str().is_some());
        }
    }

    // Real task replaces the placeholder get_task_context exactly once.
    let raw_task = "how does auth work";
    let (_, task_ctx) = call_tool_json(&server, "get_minimal_context", json!({ "task": raw_task }));
    let steps = task_ctx["next_steps"].as_array().unwrap();
    let gtc: Vec<&Value> = steps
        .iter()
        .filter(|s| s["tool"] == "get_task_context")
        .collect();
    assert_eq!(gtc.len(), 1, "get_task_context must appear once");
    assert_eq!(gtc[0]["args"]["task"], raw_task);
    for step in steps {
        let serialized = step.to_string();
        assert!(
            !serialized.contains("<paste") && !serialized.contains("<one-line"),
            "placeholder args leaked: {serialized}"
        );
    }

    // Module hint only points at paths that exist in the index/disk.
    let (_, lsp_ctx) = call_tool_json(
        &server,
        "get_minimal_context",
        json!({ "task": "add support for lsp enrichment" }),
    );
    for step in lsp_ctx["next_steps"].as_array().unwrap() {
        if let Some(path) = step["args"]["path"].as_str() {
            assert!(
                !path.contains("src/lsp"),
                "non-existent module hint emitted: {step}"
            );
        }
    }
}

// ── actionable error messages & registry guidance ───────────────────────────

#[test]
fn error_messages_surface_working_alternatives() {
    let (_tmp, server) = setup_repo();
    for (tool, args, needle) in [
        ("scan_security", json!({}), "scan_code_smells"),
        ("detect_ast_clones", json!({}), "check_duplication"),
        ("taint_analysis", json!({}), "get_call_graph"),
        ("embed_repo", json!({}), "FTS"),
        ("reindex", json!({ "path": "src" }), "register_edit"),
        (
            "detect_antipatterns",
            json!({ "output_format": "sarif" }),
            "json",
        ),
        (
            "register_edit",
            json!({ "file_path": "../escape.ts" }),
            "project root",
        ),
    ] {
        let (is_error, payload) = call_tool_json(&server, tool, args);
        assert!(is_error, "{tool} should error");
        let code = payload["error"]["code"].as_str().unwrap_or("");
        assert!(
            code == "unsupported" || code == "invalid_input",
            "{tool} unexpected code {code}"
        );
        let msg = payload["error"]["message"].as_str().unwrap_or("");
        assert!(
            msg.contains(needle),
            "{tool} message should mention {needle}: {msg}"
        );
        assert!(
            !msg.contains("embed_repo to rebuild"),
            "{tool} must not route to embed_repo: {msg}"
        );
    }

    // list_projects empty registry + opt-in subprojects + call_project_tool errors.
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data_dir = TempDir::new("cq-data");
    let _guard = EnvGuard::set("TRACE_MCP_DATA_DIR", &data_dir.path().display().to_string());

    let (is_error, listed) = call_tool_json(&server, "list_projects", json!({}));
    assert!(!is_error);
    assert_eq!(listed["total"], 0);
    assert!(listed["hint"].as_str().unwrap().contains("registry"));
    let (_, with_sub) = call_tool_json(
        &server,
        "list_projects",
        json!({ "include_subprojects": true }),
    );
    assert_eq!(with_sub["subprojects"], json!([]));
    assert!(with_sub["_warnings"].is_array());

    let (is_error, no_proj) = call_tool_json(
        &server,
        "call_project_tool",
        json!({ "project": "/tmp/cq-not-registered-xyz", "tool": "search" }),
    );
    assert!(is_error);
    assert_eq!(no_proj["error"]["code"], "not_found");
    assert!(no_proj["error"]["message"]
        .as_str()
        .unwrap()
        .contains("list_projects"));

    std::fs::write(
        data_dir.path().join("registry.json"),
        serde_json::to_string(&json!({
            "version": 1,
            "projects": {
                "/tmp/cq-unindexed-project": {
                    "name": "unindexed",
                    "root": "/tmp/cq-unindexed-project",
                    "type": "single"
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let (is_error, unindexed) = call_tool_json(
        &server,
        "call_project_tool",
        json!({ "project": "/tmp/cq-unindexed-project", "tool": "search" }),
    );
    assert!(is_error);
    assert_eq!(unindexed["error"]["code"], "not_found");
    assert!(unindexed["error"]["message"]
        .as_str()
        .unwrap()
        .contains("never been indexed"));
}

// ── SBOM determinism + standard fields ──────────────────────────────────────

#[test]
fn sbom_is_deterministic_with_standard_fields() {
    let tmp = TempDir::new("cq-sbom");
    write_file(
        tmp.path(),
        "package.json",
        r#"{"name":"demo","version":"1.0.0","dependencies":{"react":"^18.0.0","a-pkg":"^1.0.0"},"devDependencies":{"typescript":"^5.0.0"}}"#,
    );
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();

    let (is_error, plain) = call_tool_json(&server, "generate_sbom", json!({}));
    assert!(!is_error);
    let names: Vec<&str> = plain["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec!["a-pkg", "react"],
        "components sorted deterministically"
    );

    let (_, cdx) = call_tool_json(
        &server,
        "generate_sbom",
        json!({ "format": "cyclonedx", "include_dev": true }),
    );
    assert_eq!(cdx["formatted"]["bomFormat"], "CycloneDX");
    assert!(!cdx["formatted"]["metadata"]["tools"]
        .as_array()
        .unwrap()
        .is_empty());
    for comp in cdx["formatted"]["components"].as_array().unwrap() {
        assert_eq!(comp["bom-ref"], comp["purl"]);
        assert!(comp["purl"].as_str().unwrap().starts_with("pkg:npm/"));
    }
    let (_, cdx_again) = call_tool_json(
        &server,
        "generate_sbom",
        json!({ "format": "cyclonedx", "include_dev": true }),
    );
    assert_eq!(cdx, cdx_again, "SBOM output is deterministic");

    let (_, spdx) = call_tool_json(&server, "generate_sbom", json!({ "format": "spdx" }));
    assert_eq!(spdx["formatted"]["spdxVersion"], "SPDX-2.3");
    assert!(spdx["formatted"]["name"].is_string());
    assert!(spdx["formatted"]["documentNamespace"]
        .as_str()
        .unwrap()
        .contains("spdx"));
    for pkg in spdx["formatted"]["packages"].as_array().unwrap() {
        assert!(pkg["externalRefs"][0]["referenceLocator"]
            .as_str()
            .unwrap()
            .starts_with("pkg:npm/"));
    }

    // Composer without lockfile: deterministic (sorted) names.
    let composer_tmp = TempDir::new("cq-composer");
    write_file(
        composer_tmp.path(),
        "composer.json",
        r#"{"require":{"z/zeta":"^1.0","a/alpha":"^1.0"}}"#,
    );
    let composer_server =
        Server::with_preset(composer_tmp.path(), composer_tmp.db_path(), "full").unwrap();
    let (_, composer) = call_tool_json(&composer_server, "generate_sbom", json!({}));
    let composer_names: Vec<&str> = composer["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(composer_names, vec!["a/alpha", "z/zeta"]);

    // Nested npm lockfile packages use the innermost package name.
    let npm_tmp = TempDir::new("cq-npm-lock");
    write_file(
        npm_tmp.path(),
        "package.json",
        r#"{"name":"demo","version":"1.0.0","dependencies":{"a":"^1.0.0"}}"#,
    );
    write_file(
        npm_tmp.path(),
        "package-lock.json",
        r#"{"lockfileVersion":3,"packages":{"":{"name":"demo","version":"1.0.0"},"node_modules/a":{"version":"1.0.0"},"node_modules/a/node_modules/b":{"version":"2.0.0"}}}"#,
    );
    let npm_server = Server::with_preset(npm_tmp.path(), npm_tmp.db_path(), "full").unwrap();
    let (_, npm) = call_tool_json(
        &npm_server,
        "generate_sbom",
        json!({ "include_transitive": true }),
    );
    let npm_comps = npm["components"].as_array().unwrap();
    let npm_names: Vec<&str> = npm_comps
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(npm_names, vec!["a", "b"]);
    let a = npm_comps.iter().find(|c| c["name"] == "a").unwrap();
    let b = npm_comps.iter().find(|c| c["name"] == "b").unwrap();
    assert_eq!(a["direct"], true);
    assert_eq!(b["direct"], false);

    // No manifest error names the checked root.
    let empty_tmp = TempDir::new("cq-sbom-empty");
    let empty_server = Server::with_preset(empty_tmp.path(), empty_tmp.db_path(), "full").unwrap();
    let (is_err, none) = call_tool_json(&empty_server, "generate_sbom", json!({}));
    assert!(is_err);
    assert_eq!(none["error"]["code"], "invalid_input");
    let msg = none["error"]["message"].as_str().unwrap();
    assert!(msg.contains("package.json") && msg.contains("composer.json"));
    assert!(msg.contains(&empty_tmp.path().display().to_string()));
}

// ── env-var file boundary + dead-code warnings ──────────────────────────────

#[test]
fn env_vars_file_matching_and_dead_code_warning_branches() {
    let (tmp, server) = setup_repo();
    exec_sql(
        &tmp.db_path(),
        "INSERT INTO files (path, language, indexed_at) VALUES \
            ('src/env', 'dotenv', datetime('now')), \
            ('src/myenv', 'dotenv', datetime('now'));\
         INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) \
            SELECT id, 'KEY_ENV', 'string', NULL, NULL, 0, 1 FROM files WHERE path = 'src/env';\
         INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) \
            SELECT id, 'KEY_MYENV', 'string', NULL, NULL, 0, 1 FROM files WHERE path = 'src/myenv';",
    );
    let (is_error, grouped) = call_tool_json(&server, "get_env_vars", json!({ "file": "env" }));
    assert!(!is_error);
    let keys: Vec<&String> = grouped.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        vec!["src/env"],
        "file filter must match path boundary"
    );
    assert_eq!(grouped["src/env"][0]["key"], "KEY_ENV");

    let (_, dotted) = call_tool_json(&server, "get_env_vars", json!({ "file": "./src/env" }));
    assert_eq!(dotted.as_object().unwrap().len(), 1);
    assert_eq!(dotted["src/env"][0]["key"], "KEY_ENV");
    let (_, by_suffix) = call_tool_json(&server, "get_env_vars", json!({ "file": "myenv" }));
    assert!(by_suffix["src/myenv"][0]["key"] == "KEY_MYENV");
    assert!(by_suffix.get("src/env").is_none());

    // Dead code: truncation flag, empty negative evidence, unmatched/ignored entry_points.
    let (is_error, limited) = call_tool_json(&server, "get_dead_code", json!({ "limit": 1 }));
    assert!(!is_error);
    assert!(limited["total_dead"].as_i64().unwrap() > 1);
    assert_eq!(limited["dead_symbols"].as_array().unwrap().len(), 1);
    assert_eq!(limited["truncated"], true);

    let (is_error, empty) = call_tool_json(
        &server,
        "get_dead_code",
        json!({ "file_pattern": "no_such_file%" }),
    );
    assert!(!is_error);
    assert_eq!(empty["total_dead"], 0);
    assert!(!empty.as_object().unwrap().contains_key("truncated"));
    assert!(empty["hint"].as_str().unwrap().contains("threshold"));
    assert_eq!(empty["evidence"]["verdict"], "not_found");
    assert_eq!(empty["evidence"]["indexed_files"], 10);

    let (_, reach) = call_tool_json(
        &server,
        "get_dead_code",
        json!({ "mode": "reachability", "entry_points": ["no/such/file.ts"] }),
    );
    let warnings = reach["_warnings"].as_array().unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().unwrap().contains("no/such/file.ts")
                && w.as_str()
                    .unwrap()
                    .contains("did not match any indexed file")),
        "unmatched entry point warning missing: {warnings:?}"
    );

    let (_, multi_ignored) = call_tool_json(
        &server,
        "get_dead_code",
        json!({ "entry_points": ["src/auth.ts"] }),
    );
    assert!(multi_ignored["_warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("only used in mode")));
}
