// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Contract tests for WP-F1 (core + projects + git tool family).

use std::process::Command;
use std::sync::Mutex;

use rusqlite::Connection;
use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::{assert_contract_matches, read_contract_json, write_file, TempDir};

static ENV_LOCK: Mutex<()> = Mutex::new(());

const FAMILY_NAMES: &[&str] = &[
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
];

fn setup_repo() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("f1-mcp-contract", "sample-repo");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 8);
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();
    (tmp, server)
}

fn setup_fixture(fixture: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("f1-fixture", fixture);
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert!(report.files_indexed >= 1, "fixture {fixture} should index");
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();
    (tmp, server)
}

fn call_tool(server: &Server, name: &str, args: Value) -> (bool, Value) {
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
        .expect("tools/call text content");
    let payload: Value = serde_json::from_str(text).expect("tool payload is JSON");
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

// ── tests ──────────────────────────────────────────────────────────────────

#[test]
fn f1_tools_list_matches_contract() {
    let (_tmp, server) = setup_repo();
    let response = server
        .handle_message(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .unwrap();
    let tools = response["result"]["tools"].as_array().unwrap();
    let family: Vec<Value> = tools
        .iter()
        .filter(|t| FAMILY_NAMES.contains(&t["name"].as_str().unwrap()))
        .cloned()
        .collect();
    assert_eq!(family.len(), FAMILY_NAMES.len());
    for tool in &family {
        assert_eq!(tool["inputSchema"]["type"], "object");
        assert!(
            tool["annotations"].is_object(),
            "missing annotations: {tool}"
        );
        assert!(tool["description"].as_str().unwrap().len() > 40);
    }
    assert_contract_matches("f1_tools_list.json", &json!({ "tools": family }));
}

#[test]
fn f1_get_index_health() {
    let (tmp, server) = setup_repo();
    let (is_error, payload) = call_tool(&server, "get_index_health", json!({}));
    assert!(!is_error);
    assert_eq!(payload["status"], "ok");
    assert_eq!(payload["stats"]["totalFiles"], 8);
    assert_eq!(payload["stats"]["totalSymbols"], 42);
    assert_eq!(payload["schemaVersion"], 38);
    assert!(payload["config"]["dbPath"]
        .as_str()
        .unwrap()
        .ends_with("trace-index.db"));
    assert_eq!(payload["embedding"]["enabled"], false);
    assert_eq!(payload["embedding"]["totalSymbols"], 42);
    assert_eq!(payload["embedding"]["queued"], 42);
    assert_eq!(payload["embedding"]["coveragePct"], 0);

    let root = tmp.path().display().to_string();
    let db = tmp.db_path().display().to_string();
    let mut sanitized = payload;
    sanitized["projectRoot"] = json!("<ROOT>");
    sanitized["config"]["dbPath"] = json!("<DB>");
    let mut text = sanitized.to_string();
    text = text.replace(&root, "<ROOT>").replace(&db, "<DB>");
    let sanitized: Value = serde_json::from_str(&text).unwrap();
    assert_contract_matches("f1_get_index_health.json", &sanitized);
}

#[test]
fn f1_verify_and_repair_index() {
    let (tmp, server) = setup_repo();
    let (is_error, report) = call_tool(&server, "verify_index", json!({}));
    assert!(!is_error);
    assert_eq!(report["ok"], true);
    assert_eq!(report["status"], "ok");
    assert_contract_matches("f1_verify_index.json", &report);

    let (is_error, rebuilt) = call_tool(&server, "repair_index", json!({ "mode": "rebuild-fts" }));
    assert!(!is_error);
    assert_eq!(rebuilt["ok"], true);
    assert_eq!(rebuilt["affected"], 42);
    assert_contract_matches("f1_repair_rebuild_fts.json", &rebuilt);

    let (is_error, dropped) = call_tool(&server, "repair_index", json!({ "mode": "drop-vec" }));
    assert!(!is_error);
    assert_eq!(dropped["ok"], true);
    assert_eq!(dropped["affected"], 0);

    let (is_error, orphans) = call_tool(&server, "repair_index", json!({ "mode": "drop-orphans" }));
    assert!(!is_error);
    assert_eq!(orphans["ok"], true);
    assert_eq!(orphans["affected"], 0);

    let (is_error, invalid) = call_tool(&server, "repair_index", json!({ "mode": "nope" }));
    assert!(is_error);
    assert_eq!(invalid["error"]["code"], "invalid_input");

    // After drop-vec the embedding tables are gone; verify_index and
    // get_index_health should still succeed (embedding coverage reads 0%).
    let (is_error, report_after) = call_tool(&server, "verify_index", json!({}));
    assert!(!is_error);
    assert_eq!(report_after["status"], "ok");
    let (is_error, health_after) = call_tool(&server, "get_index_health", json!({}));
    assert!(!is_error, "health failed after drop-vec: {health_after}");
    assert_eq!(health_after["status"], "ok");
    assert_eq!(health_after["embedding"]["enabled"], false);
    assert_eq!(health_after["embedding"]["totalSymbols"], 42);
    assert_eq!(health_after["embedding"]["embedded"], 0);
    assert_eq!(health_after["embedding"]["queued"], 42);
    assert_eq!(health_after["embedding"]["coveragePct"], 0);
    let _ = tmp;
}

#[test]
fn f1_reindex_and_register_edit() {
    let (tmp, server) = setup_repo();
    write_file(
        tmp.path(),
        "src/token.ts",
        "export function signToken(userId: string): string {\n  return 't' + userId;\n}\nexport function rotateToken(): string {\n  return 'r';\n}\n",
    );

    let (is_error, edited) = call_tool(
        &server,
        "register_edit",
        json!({ "file_path": "src/token.ts" }),
    );
    assert!(!is_error);
    assert_eq!(edited["status"], "reindexed");
    assert_eq!(edited["file"], "src/token.ts");
    assert_eq!(edited["indexed"], 1);
    let mut sanitized = edited.clone();
    sanitized["durationMs"] = json!(0);
    assert_contract_matches("f1_register_edit.json", &sanitized);

    write_file(
        tmp.path(),
        "src/token.ts",
        "export function signToken(userId: string): string {\n  return 't' + userId;\n}\nexport function rotateToken(): string {\n  return 'r';\n}\nexport function expireToken(): boolean {\n  return true;\n}\n",
    );
    let (is_error, reindexed) = call_tool(&server, "reindex", json!({}));
    assert!(!is_error);
    assert_eq!(reindexed["status"], "completed");
    assert_eq!(reindexed["indexed"], 1);
    let mut sanitized = reindexed.clone();
    sanitized["durationMs"] = json!(0);
    assert_contract_matches("f1_reindex.json", &sanitized);

    let (is_error, path_err) = call_tool(&server, "reindex", json!({ "path": "src" }));
    assert!(is_error);
    assert_eq!(path_err["error"]["code"], "unsupported");
    let (is_error, none_err) = call_tool(&server, "reindex", json!({ "postprocess": "none" }));
    assert!(is_error);
    assert_eq!(none_err["error"]["code"], "unsupported");

    let (is_error, traversal) = call_tool(
        &server,
        "register_edit",
        json!({ "file_path": "../outside.ts" }),
    );
    assert!(is_error);
    assert_eq!(traversal["error"]["code"], "invalid_input");
}

#[test]
fn f1_project_map_and_minimal_context() {
    let (_tmp, server) = setup_repo();
    let (is_error, summary) =
        call_tool(&server, "get_project_map", json!({ "summary_only": true }));
    assert!(!is_error);
    assert_eq!(summary["fileCount"], 8);
    assert_eq!(summary["symbolCount"], 42);
    assert_eq!(summary["frameworks"], json!([]));
    assert_contract_matches("f1_project_map_summary.json", &summary);

    let (is_error, full) = call_tool(&server, "get_project_map", json!({}));
    assert!(!is_error);
    assert_eq!(full["stats"]["totalFiles"], 8);
    assert_contract_matches("f1_project_map.json", &full);

    let (is_error, minimal) = call_tool(&server, "get_minimal_context", json!({}));
    assert!(!is_error);
    assert_eq!(minimal["project"]["name"], "repo");
    assert_eq!(minimal["project"]["fileCount"], 8);
    assert_eq!(minimal["_meta"]["intent_inferred"], false);
    assert_contract_matches("f1_minimal_context.json", &minimal);

    let (is_error, debug_ctx) = call_tool(
        &server,
        "get_minimal_context",
        json!({ "task": "investigate why login is broken", "intent": "debug" }),
    );
    assert!(!is_error);
    assert_eq!(debug_ctx["_meta"]["task"], "debug");
    assert_eq!(debug_ctx["_meta"]["intent_inferred"], false);
    let tools: Vec<&str> = debug_ctx["next_steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["tool"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"predict_bugs"));
    assert!(tools.contains(&"get_task_context"));
    assert_contract_matches("f1_minimal_context_task.json", &debug_ctx);
}

#[test]
fn f1_get_env_vars() {
    let (tmp, server) = setup_repo();
    let (is_error, empty) = call_tool(&server, "get_env_vars", json!({}));
    assert!(!is_error);
    assert_eq!(
        empty,
        json!("No env vars found. Run indexing first or adjust the filter.")
    );

    let file_id = query_i64(
        &tmp.db_path(),
        "SELECT id FROM files WHERE path = 'src/auth.ts'",
    );
    exec_sql(
        &tmp.db_path(),
        &format!(
            "INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) VALUES \
             ({file_id}, 'DB_HOST', 'string', 'host:port', 'primary db', 0, 2), \
             ({file_id}, 'API_TOKEN', 'string', NULL, NULL, 1, 3);"
        ),
    );
    let (is_error, grouped) = call_tool(&server, "get_env_vars", json!({}));
    assert!(!is_error);
    assert_contract_matches("f1_get_env_vars.json", &grouped);

    let (_, filtered) = call_tool(&server, "get_env_vars", json!({ "pattern": "DB_" }));
    let items = filtered["src/auth.ts"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["key"], "DB_HOST");

    // Redacted view requires an indexed .env file.
    write_file(
        tmp.path(),
        ".env",
        "# Database config\nDB_HOST=postgres://user:secret@localhost:5432/db\nAPI_KEY=\"abc123\"\n",
    );
    exec_sql(
        &tmp.db_path(),
        "INSERT INTO files (path, language, indexed_at) VALUES ('.env', 'dotenv', datetime('now'));",
    );
    let env_file_id = query_i64(&tmp.db_path(), "SELECT id FROM files WHERE path = '.env'");
    exec_sql(
        &tmp.db_path(),
        &format!(
            "INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) \
             VALUES ({env_file_id}, 'API_KEY', 'string', NULL, NULL, 0, 3);"
        ),
    );
    let (is_error, redacted) = call_tool(
        &server,
        "get_env_vars",
        json!({ "file": ".env", "redacted": true }),
    );
    assert!(!is_error);
    let text = redacted
        .as_str()
        .expect("redacted payload is a JSON string");
    assert!(text.contains("# Database config"));
    assert!(text.contains("DB_HOST=<string:url>"));
    assert!(text.contains("API_KEY=<string>"));
    assert!(!text.contains("secret"));
    assert!(!text.contains("abc123"));
    assert_contract_matches("f1_get_env_vars_redacted.json", &redacted);

    let (is_error, no_file) = call_tool(&server, "get_env_vars", json!({ "redacted": true }));
    assert!(is_error);
    assert_eq!(no_file["error"]["code"], "invalid_input");
    let (is_error, escape) = call_tool(
        &server,
        "get_env_vars",
        json!({ "file": "../secret.env", "redacted": true }),
    );
    assert!(is_error);
    assert_eq!(escape["error"]["code"], "invalid_input");
    let (is_error, unindexed) = call_tool(
        &server,
        "get_env_vars",
        json!({ "file": ".env.local", "redacted": true }),
    );
    assert!(is_error);
    assert_eq!(unindexed["error"]["code"], "not_found");
}

#[test]
fn f1_projects_list_and_relay() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data_dir = TempDir::new("f1-data");
    let _guard = EnvGuard::set("TRACE_MCP_DATA_DIR", &data_dir.path().display().to_string());

    let target = TempDir::from_fixture("f1-target", "sample-repo");
    let target_report =
        index_repository(&IndexOptions::new(target.path(), target.db_path())).unwrap();
    assert_eq!(target_report.files_indexed, 8);
    let (_caller_tmp, caller) = setup_repo();

    let registry = json!({
        "version": 1,
        "projects": {
            target.path().display().to_string(): {
                "name": "target",
                "root": target.path().display().to_string(),
                "dbPath": target.db_path().display().to_string(),
                "lastIndexed": "2026-01-01T00:00:00.000Z",
                "addedAt": "2026-01-01T00:00:00.000Z",
                "type": "single"
            }
        }
    });
    std::fs::write(
        data_dir.path().join("registry.json"),
        serde_json::to_string(&registry).unwrap(),
    )
    .unwrap();

    let (is_error, listed) = call_tool(&caller, "list_projects", json!({}));
    assert!(!is_error);
    let target_root = target.path().display().to_string();
    let mut sanitized = listed.clone();
    sanitized["projects"][0]["root"] = json!("<TARGET>");
    assert_eq!(sanitized["total"], 1);
    assert_eq!(
        sanitized,
        json!({
            "projects": [{
                "root": "<TARGET>",
                "name": "target",
                "type": "single",
                "lastIndexed": "2026-01-01T00:00:00.000Z"
            }],
            "total": 1
        })
    );
    let _ = target_root;

    let (is_error, relayed) = call_tool(
        &caller,
        "call_project_tool",
        json!({
            "project": target.path().display().to_string(),
            "tool": "get_outline",
            "args": { "path": "src/auth.ts" }
        }),
    );
    assert!(!is_error);
    assert_eq!(relayed, read_contract_json("get_outline_auth.json"));

    let (is_error, unknown_project) = call_tool(
        &caller,
        "call_project_tool",
        json!({ "project": "/tmp/not-registered", "tool": "search" }),
    );
    assert!(is_error);
    assert_eq!(unknown_project["error"]["code"], "not_found");

    let (is_error, unknown_tool) = call_tool(
        &caller,
        "call_project_tool",
        json!({
            "project": target.path().display().to_string(),
            "tool": "no_such_tool"
        }),
    );
    assert!(is_error);
    assert_eq!(unknown_tool["error"]["code"], "not_found");
}

#[test]
fn f1_artifacts_and_complexity() {
    let (tmp, server) = setup_repo();
    let (is_error, empty) = call_tool(&server, "get_artifacts", json!({}));
    assert!(!is_error);
    assert_contract_matches("f1_artifacts_empty.json", &empty);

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
             INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) VALUES ({auth_file_id}, 'DB_HOST', 'string', 'host:port', 'primary', 0, 2);"
        ),
    );
    let (is_error, seeded) = call_tool(&server, "get_artifacts", json!({}));
    assert!(!is_error);
    assert_contract_matches("f1_artifacts_seeded.json", &seeded);

    let (_, filtered) = call_tool(&server, "get_artifacts", json!({ "category": "api" }));
    assert_eq!(filtered["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["summary"], json!({ "api": 1 }));

    exec_sql(
        &tmp.db_path(),
        "UPDATE symbols SET cyclomatic = 10, max_nesting = 4, param_count = 3 \
         WHERE symbol_id = 'src/auth.ts::AuthService::login#method';\
         UPDATE symbols SET cyclomatic = 6, max_nesting = 2, param_count = 0 \
         WHERE symbol_id = 'src/auth.ts::AuthService#class';",
    );
    let (is_error, report) = call_tool(&server, "get_complexity_report", json!({}));
    assert!(!is_error);
    assert_eq!(report["total"], 2);
    assert_contract_matches("f1_complexity_report.json", &report);

    let (_, by_nesting) = call_tool(
        &server,
        "get_complexity_report",
        json!({ "sort_by": "nesting", "limit": 1 }),
    );
    assert_eq!(by_nesting["symbols"][0]["name"], "login");
    let (_, file_scoped) = call_tool(
        &server,
        "get_complexity_report",
        json!({ "file_path": "src/auth.ts", "min_cyclomatic": 7 }),
    );
    assert_eq!(file_scoped["total"], 1);
    let (is_error, bad_sort) = call_tool(
        &server,
        "get_complexity_report",
        json!({ "sort_by": "nope" }),
    );
    assert!(is_error);
    assert_eq!(bad_sort["error"]["code"], "invalid_input");
}

#[test]
fn f1_plan_batch_change_and_check_rename() {
    let (_tmp, server) = setup_repo();
    let (is_error, plan) = call_tool(
        &server,
        "plan_batch_change",
        json!({
            "package": "auth",
            "from_version": "1.0.0",
            "to_version": "2.0.0",
            "breaking_changes": ["auth API changed"]
        }),
    );
    assert!(!is_error);
    assert_eq!(plan["affected_count"], 1);
    assert_contract_matches("f1_plan_batch_change.json", &plan);

    let (is_error, missing) = call_tool(&server, "plan_batch_change", json!({}));
    assert!(is_error);
    assert_eq!(missing["error"]["code"], "invalid_input");

    let (is_error, safe) = call_tool(
        &server,
        "check_rename",
        json!({
            "symbol_id": "src/auth.ts::AuthService::login#method",
            "target_name": "signIn"
        }),
    );
    assert!(!is_error);
    assert_eq!(safe["safe"], true);
    assert_contract_matches("f1_check_rename_safe.json", &safe);

    let (is_error, conflict) = call_tool(
        &server,
        "check_rename",
        json!({
            "symbol_id": "src/auth.ts::AuthService::login#method",
            "target_name": "logout"
        }),
    );
    assert!(!is_error);
    assert_eq!(conflict["safe"], false);
    let conflicts = conflict["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["reason"], "same_file");
    assert_eq!(conflicts[0]["existing_name"], "logout");

    let (_, not_found) = call_tool(
        &server,
        "check_rename",
        json!({ "symbol_id": "missing::Sym#class", "target_name": "NewName" }),
    );
    assert_eq!(not_found["safe"], false);
    assert_eq!(not_found["current_name"], "");
}

#[test]
fn f1_dead_code_modes() {
    let (_tmp, server) = setup_repo();
    let (is_error, exports) =
        call_tool(&server, "get_dead_code", json!({ "mode": "exports_only" }));
    assert!(!is_error);
    assert_contract_matches("f1_dead_code_exports.json", &exports);

    let (is_error, multi) = call_tool(&server, "get_dead_code", json!({}));
    assert!(!is_error);
    assert!(multi["total_dead"].as_i64().unwrap() > 0);
    assert_contract_matches("f1_dead_code_multi.json", &multi);

    let (is_error, reach) = call_tool(&server, "get_dead_code", json!({ "mode": "reachability" }));
    assert!(!is_error);
    assert_eq!(reach["mode"], "reachability");
    assert_contract_matches("f1_dead_code_reachability.json", &reach);

    let (is_error, bad_mode) = call_tool(&server, "get_dead_code", json!({ "mode": "nope" }));
    assert!(is_error);
    assert_eq!(bad_mode["error"]["code"], "invalid_input");
}

#[test]
fn f1_generate_sbom() {
    let tmp = TempDir::new("f1-sbom");
    write_file(
        tmp.path(),
        "package.json",
        r#"{"name":"demo","version":"1.0.0","dependencies":{"react":"^18.0.0"},"devDependencies":{"typescript":"^5.0.0"}}"#,
    );
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();
    let (is_error, sbom) = call_tool(&server, "generate_sbom", json!({}));
    assert!(!is_error);
    assert_contract_matches("f1_generate_sbom_json.json", &sbom);

    let (is_error, cdx) = call_tool(
        &server,
        "generate_sbom",
        json!({ "format": "cyclonedx", "include_dev": true }),
    );
    assert!(!is_error);
    assert_eq!(cdx["formatted"]["bomFormat"], "CycloneDX");
    assert_eq!(cdx["direct_count"], 2);

    let (_, spdx) = call_tool(&server, "generate_sbom", json!({ "format": "spdx" }));
    assert_eq!(spdx["formatted"]["spdxVersion"], "SPDX-2.3");

    let empty = TempDir::new("f1-sbom-empty");
    let empty_server = Server::with_preset(empty.path(), empty.db_path(), "full").unwrap();
    let (is_error, none) = call_tool(&empty_server, "generate_sbom", json!({}));
    assert!(is_error);
    assert_eq!(none["error"]["code"], "invalid_input");
}

#[test]
fn f1_scan_code_smells_tolerates_stale_multibyte_offsets() {
    let tmp = TempDir::new("f1-utf8");
    // Byte 7 falls inside the 2-byte `é` of "café" — a direct `&content[start..end]`
    // slice would panic if stored offsets went stale after an edit.
    write_file(
        tmp.path(),
        "src/multi.ts",
        "// café comment éé\n\nexport function emptyFn(): void {}\n",
    );
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_indexed, 1);
    exec_sql(
        &tmp.db_path(),
        "UPDATE symbols SET byte_start = 7, byte_end = 10 WHERE name = 'emptyFn';",
    );
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();
    let (is_error, payload) = call_tool(
        &server,
        "scan_code_smells",
        json!({ "category": ["empty_function"] }),
    );
    assert!(!is_error, "stale offsets must not panic/error: {payload}");
    assert_eq!(payload["files_scanned"], 1);
    assert_eq!(payload["total"], 0);
}

#[test]
fn f1_scan_code_smells_and_antipatterns() {
    let (_tmp, server) = setup_fixture("f1");
    let (is_error, smells) = call_tool(&server, "scan_code_smells", json!({}));
    assert!(!is_error);
    assert_eq!(smells["total"], 3);
    assert_contract_matches("f1_scan_code_smells.json", &smells);

    let (_, high_only) = call_tool(
        &server,
        "scan_code_smells",
        json!({ "priority_threshold": "high" }),
    );
    assert_eq!(high_only["total"], 0);

    let (_, todos) = call_tool(
        &server,
        "scan_code_smells",
        json!({ "category": ["todo_comment"], "tags": ["TODO"] }),
    );
    assert_eq!(todos["total"], 1);
    assert_eq!(todos["summary"]["todo_comment"], 1);

    let (_repo_tmp, repo_server) = setup_repo();
    let (is_error, antipatterns) = call_tool(&repo_server, "detect_antipatterns", json!({}));
    assert!(!is_error);
    assert_eq!(antipatterns["findings"], json!([]));
    assert_eq!(antipatterns["files_analyzed"], 8);
    assert_contract_matches("f1_detect_antipatterns.json", &antipatterns);

    let (is_error, sarif) = call_tool(
        &repo_server,
        "detect_antipatterns",
        json!({ "output_format": "sarif" }),
    );
    assert!(is_error);
    assert_eq!(sarif["error"]["code"], "unsupported");
}

#[test]
fn f1_git_churn_and_risk_hotspots() {
    let tmp = TempDir::from_fixture("f1-git", "sample-repo");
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
        "UPDATE symbols SET cyclomatic = 12 WHERE symbol_id = 'src/auth.ts::AuthService::login#method';\
         UPDATE symbols SET cyclomatic = 7 WHERE symbol_id = 'src/utils/math.js::add#function';",
    );
    let server = Server::with_preset(tmp.path(), tmp.db_path(), "full").unwrap();

    let (is_error, churn) = call_tool(&server, "get_git_churn", json!({ "limit": 1 }));
    assert!(!is_error);
    assert_eq!(churn["results"][0]["file"], "src/auth.ts");
    assert_eq!(churn["results"][0]["commits"], 2);
    assert_eq!(churn["results"][0]["unique_authors"], 1);
    assert_contract_matches("f1_git_churn.json", &churn);

    let (_, all_churn) = call_tool(&server, "get_git_churn", json!({ "limit": 50 }));
    assert_eq!(all_churn["total"], 9);
    let (_, filtered) = call_tool(
        &server,
        "get_git_churn",
        json!({ "file_pattern": "src/utils" }),
    );
    assert_eq!(filtered["total"], 2);

    let (is_error, hotspots) =
        call_tool(&server, "get_risk_hotspots", json!({ "since_days": 3650 }));
    assert!(!is_error);
    assert_eq!(hotspots["hotspots"][0]["file"], "src/auth.ts");
    assert_eq!(hotspots["hotspots"][0]["max_cyclomatic"], 12);
    assert_eq!(hotspots["hotspots"][0]["commits"], 2);
    assert_contract_matches("f1_risk_hotspots.json", &hotspots);

    // Non-git project returns the friendly fallback payload.
    let (nogit_tmp, nogit_server) = setup_repo();
    let (is_error, no_churn) = call_tool(&nogit_server, "get_git_churn", json!({}));
    assert!(!is_error);
    assert_eq!(
        no_churn["message"],
        "No git history available or no matching files"
    );
    let (_, no_hotspots) = call_tool(&nogit_server, "get_risk_hotspots", json!({}));
    assert!(no_hotspots["_warnings"].is_array());
    let _ = nogit_tmp;
}

#[test]
fn f1_deferred_tools_report_unsupported() {
    let (_tmp, server) = setup_repo();
    for args in [
        ("embed_repo", json!({})),
        ("scan_security", json!({ "rules": ["all"] })),
        ("detect_ast_clones", json!({})),
        ("taint_analysis", json!({})),
    ] {
        let (is_error, payload) = call_tool(&server, args.0, args.1);
        assert!(is_error, "{} should be unsupported", args.0);
        assert_eq!(payload["error"]["code"], "unsupported", "{payload}");
    }
}
