// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end tests that launch the real `trace` binary: CLI `--version`,
//! `trace index`, and an MCP JSON-RPC conversation over stdio
//! (`trace serve --stdio`).

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{json, Value};

use trace_testkit::{assert_contract_matches, read_contract_json, TempDir};

fn trace_bin() -> &'static str {
    env!("CARGO_BIN_EXE_trace")
}

fn run_trace(args: &[&str]) -> std::process::Output {
    Command::new(trace_bin())
        .args(args)
        .output()
        .expect("spawn trace binary")
}

fn send(stdin: &mut ChildStdin, message: &Value) {
    writeln!(stdin, "{message}").expect("write request");
    stdin.flush().expect("flush request");
}

fn read_message(reader: &mut BufReader<ChildStdout>) -> Value {
    let mut line = String::new();
    let read = reader.read_line(&mut line).expect("read response line");
    assert!(read > 0, "server closed stdout unexpectedly");
    serde_json::from_str(&line).unwrap_or_else(|e| panic!("invalid JSON response {line:?}: {e}"))
}

fn tool_payload(response: &Value) -> Value {
    let result = &response["result"];
    assert!(
        result["isError"].as_bool() != Some(true),
        "tool failed: {result}"
    );
    let text = result["content"][0]["text"]
        .as_str()
        .expect("content[0].text");
    serde_json::from_str(text).expect("tool payload JSON")
}

struct ChildGuard {
    child: Child,
    stderr: Option<std::process::ChildStderr>,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn version_flag_prints_bare_semver() {
    let expected = env!("CARGO_PKG_VERSION");
    for flag in ["--version", "-v"] {
        let out = run_trace(&[flag]);
        assert!(out.status.success(), "{flag} failed: {:?}", out);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    }
    // --help lists the subcommands and does not fail.
    let help = run_trace(&["--help"]);
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    for sub in ["index", "serve", "outline", "search", "symbol"] {
        assert!(text.contains(sub), "--help missing {sub}: {text}");
    }
}

#[test]
fn index_is_incremental_and_helpful_helpers_work() {
    let tmp = TempDir::from_fixture("cli-index", "sample-repo");
    let db = tmp.db_path();
    let root = tmp.path().to_string_lossy().to_string();
    let db_str = db.to_string_lossy().to_string();

    // Cold index with --json.
    let out = run_trace(&["index", &root, "--db", &db_str, "--json"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["files_indexed"], 8);
    assert_eq!(report["files_skipped"], 0);
    assert_eq!(report["symbols_indexed"], 42);
    assert_eq!(report["edges_inserted"], 19);
    assert_eq!(report["files_failed"], 0);
    assert!(db.is_file());

    // Second run is a no-op.
    let out = run_trace(&["index", &root, "--db", &db_str, "--json"]);
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["files_indexed"], 0);
    assert_eq!(report["files_skipped"], 8);
    assert_eq!(report["edges_inserted"], 0);

    // Human-readable output.
    let out = run_trace(&["index", &root, "--db", &db_str]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Indexed 0 file(s)"), "{text}");
    assert!(text.contains("8 skipped"), "{text}");
    assert!(text.contains("db:"), "{text}");

    // Debug helper subcommands go through the same tool implementations.
    let outline = run_trace(&["outline", "src/auth.ts", "--root", &root, "--db", &db_str]);
    assert!(outline.status.success());
    let outline: Value = serde_json::from_slice(&outline.stdout).unwrap();
    assert_eq!(outline["path"], "src/auth.ts");
    assert!(outline["symbols"].as_array().unwrap().len() >= 13);

    let search = run_trace(&["search", "login", "--root", &root, "--db", &db_str]);
    assert!(search.status.success());
    let search: Value = serde_json::from_slice(&search.stdout).unwrap();
    assert_eq!(search["total"], 1);

    let symbol = run_trace(&[
        "symbol",
        "src/auth.ts::AuthService::login#method",
        "--root",
        &root,
        "--db",
        &db_str,
    ]);
    assert!(symbol.status.success());
    let symbol: Value = serde_json::from_slice(&symbol.stdout).unwrap();
    assert_eq!(symbol["name"], "login");
    assert!(symbol["source"].as_str().unwrap().contains("signToken"));
}

#[test]
fn index_without_path_uses_trace_project_root() {
    let tmp = TempDir::from_fixture("cli-project-root", "sample-repo");
    let cwd = TempDir::new("cli-cwd");
    let db = tmp.db_path();
    let db_str = db.to_string_lossy().to_string();

    // No path argument: project root comes from TRACE_PROJECT_ROOT, not cwd
    // (cwd is an empty temp dir, so ignoring the env var would index 0 files).
    let out = Command::new(trace_bin())
        .args(["index", "--db", &db_str, "--json"])
        .current_dir(cwd.path())
        .env("TRACE_PROJECT_ROOT", tmp.path())
        .output()
        .expect("spawn trace index");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["files_indexed"], 8);
    assert_eq!(report["symbols_indexed"], 42);
    assert_eq!(report["files_removed"], 0);
    assert_eq!(
        report["root"].as_str().unwrap(),
        tmp.path().to_string_lossy()
    );

    // Explicit path argument still wins over the env var.
    let other = TempDir::from_fixture("cli-project-root-explicit", "sample-repo");
    let out = Command::new(trace_bin())
        .args([
            "index",
            other.path().to_str().unwrap(),
            "--db",
            &db_str,
            "--json",
        ])
        .current_dir(cwd.path())
        .env("TRACE_PROJECT_ROOT", tmp.path())
        .output()
        .expect("spawn trace index with explicit path");
    assert!(out.status.success());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        report["root"].as_str().unwrap(),
        other.path().to_string_lossy()
    );
}

#[test]
fn mcp_stdio_session_against_real_binary() {
    let tmp = TempDir::from_fixture("cli-mcp-e2e", "sample-repo");
    let db = tmp.db_path();
    let root = tmp.path().to_string_lossy().to_string();
    let db_str = db.to_string_lossy().to_string();

    // Index first (via the binary itself).
    let out = run_trace(&["index", &root, "--db", &db_str]);
    assert!(
        out.status.success(),
        "index failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let mut child = Command::new(trace_bin())
        .args(["serve", "--stdio", "--root", &root, "--db", &db_str])
        // Isolate from any live daemon (and the developer's state home) so this
        // test deterministically exercises the in-process local backend: a dead
        // daemon port makes the session start local, and a temp data dir keeps
        // config/registry reads off the real home.
        .env(
            "TRACE_MCP_DATA_DIR",
            tmp.db_path()
                .parent()
                .expect("temp base")
                .join("mcp-stdio-data"),
        )
        .env("TRACE_MCP_DAEMON_PORT", {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
            listener.local_addr().expect("addr").port().to_string()
        })
        .env_remove("TRACE_MCP_PRESET")
        .env_remove("TRACE_MCP_CLIENT_PROFILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn trace serve --stdio");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let mut reader = BufReader::new(stdout);
    let mut guard = ChildGuard {
        child,
        stderr: Some(stderr),
    };

    // 1. initialize
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "stdio-e2e", "version": "1.0" }
            }
        }),
    );
    let init = read_message(&mut reader);
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "trace");
    assert_eq!(
        init["result"]["serverInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(init["result"], read_contract_json("initialize.json"));

    // 2. initialized notification — server must not answer it; next response
    //    belongs to tools/list.
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );

    // 3. tools/list
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    );
    let tools = read_message(&mut reader);
    assert_eq!(tools["id"], 2);
    let listed = tools["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = listed.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.starts_with(&["get_outline", "get_symbol", "search"]));
    assert!(names.contains(&"get_change_impact"));
    assert!(names.contains(&"get_task_context"));
    assert!(names.contains(&"find_usages"));
    assert!(names.contains(&"search_text"));
    assert!(names.contains(&"load_tools"));
    // Default preset (minimal) advertises its members plus the ungated meta tools.
    for expected in [
        "verify_patch",
        "get_project_map",
        "batch",
        "plan_turn",
        "get_preset_info",
    ] {
        assert!(names.contains(&expected), "missing tool {expected}");
    }
    // Default preset (minimal) defers tools outside its membership.
    for deferred in [
        "register_edit",
        "get_related_symbols",
        "get_changed_symbols",
        "get_type_hierarchy",
        "get_implementations",
        "get_context_bundle",
        "get_call_graph",
        "get_feature_context",
        "suggest_queries",
        "get_index_health",
        "get_diagnostics",
        "remember_decision",
        "query_decisions",
        "invalidate_decision",
        "mine_sessions",
    ] {
        assert!(
            !names.contains(&deferred),
            "default surface leaks {deferred}"
        );
    }
    assert_eq!(tools["result"], read_contract_json("tools_list.json"));

    // 4. tools/call get_outline → matches contract snapshot.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "get_outline", "arguments": { "path": "src/auth.ts" } }
        }),
    );
    let outline_resp = read_message(&mut reader);
    assert_eq!(outline_resp["id"], 3);
    let outline = tool_payload(&outline_resp);
    assert_contract_matches("get_outline_auth.json", &outline);

    // 5. tools/call search → matches contract snapshot.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "search", "arguments": { "query": "login" } }
        }),
    );
    let search_resp = read_message(&mut reader);
    assert_eq!(search_resp["id"], 4);
    let search = tool_payload(&search_resp);
    assert_contract_matches("search_login.json", &search);

    // 6. tools/call get_symbol → matches contract snapshot; chained on the
    //    symbol_id returned by search (proves round-trip usability).
    let symbol_id = search["items"][0]["symbol_id"].as_str().unwrap();
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "get_symbol", "arguments": { "symbol_id": symbol_id } }
        }),
    );
    let symbol_resp = read_message(&mut reader);
    assert_eq!(symbol_resp["id"], 5);
    let symbol = tool_payload(&symbol_resp);
    assert_contract_matches("get_symbol_login.json", &symbol);
    assert!(symbol["source"]
        .as_str()
        .unwrap()
        .contains("signToken(user.id)"));

    // 7. Tool-level error (unknown file) is an isError result, not a protocol error.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "get_outline", "arguments": { "path": "nope.ts" } }
        }),
    );
    let error_resp = read_message(&mut reader);
    assert_eq!(error_resp["result"]["isError"], true);
    let err_payload: Value =
        serde_json::from_str(error_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(err_payload["error"]["code"], "not_found");

    // 8. Unknown tool is a JSON-RPC error.
    send(
        &mut stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "missing_tool", "arguments": {} }
        }),
    );
    let unknown_resp = read_message(&mut reader);
    assert_eq!(unknown_resp["error"]["code"], -32602);

    // 9. ping still works after the session traffic.
    send(
        &mut stdin,
        &json!({ "jsonrpc": "2.0", "id": 8, "method": "ping" }),
    );
    let pong = read_message(&mut reader);
    assert_eq!(pong["result"], json!({}));

    // Closing stdin ends the session cleanly.
    drop(stdin);
    let status = guard.child.wait().expect("wait for server");
    assert!(status.success(), "server exited with {status}");

    let mut stderr_text = String::new();
    if let Some(mut stderr) = guard.stderr.take() {
        stderr.read_to_string(&mut stderr_text).unwrap();
    }
    assert!(
        stderr_text.contains("serving MCP over stdio"),
        "startup log missing: {stderr_text:?}"
    );
}
