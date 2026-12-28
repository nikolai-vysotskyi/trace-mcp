// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Golden behavior tests for the WP-H CLI surface: env/DB-path resolution,
//! config discovery, registry lifecycle, status/doctor/prune, classify-env,
//! consent, clients, daemon client commands and init.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};

use serde_json::{json, Value};
use trace_testkit::{contract_path, fixture_path, read_contract_json, write_file, TempDir};

fn trace_bin() -> &'static str {
    env!("CARGO_BIN_EXE_trace")
}

fn clean_env(home: &Path) -> Command {
    let mut cmd = Command::new(trace_bin());
    for key in [
        "TRACE_MCP_DATA_DIR",
        "TRACE_MCP_HOME",
        "TRACE_HOME",
        "TRACE_MCP_DB_PATH",
        "TRACE_PROJECT_ROOT",
        "TRACE_MCP_REPO_ROOT",
        "TRACE_MCP_PRESET",
        "TRACE_MCP_CLIENT_PROFILE",
        "TRACE_MCP_AUTO_REGISTER_MODE",
        "TRACE_MCP_AUTO_REGISTER_EXCLUDE",
        "TRACE_SAVINGS_MODEL",
        "TRACE_MODEL",
        "VITEST",
        "CI",
        "TRACE_MCP_TELEMETRY",
    ] {
        cmd.env_remove(key);
    }
    cmd.env("HOME", home);
    cmd.env("TRACE_MCP_DAEMON_PORT", "39990");
    cmd.env("TRACE_MCP_ALLOW_TEST_ROOTS", "1");
    cmd
}

fn run_in(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    clean_env(home)
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn trace")
}

fn run_in_env(home: &Path, cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = clean_env(home);
    cmd.current_dir(cwd).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn trace")
}

fn stdout_json(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid JSON stdout: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn stderr_text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn stdout_text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn make_home(tmp: &TempDir) -> PathBuf {
    let home = tmp.join("home");
    fs::create_dir_all(&home).unwrap();
    home
}

#[cfg(target_os = "macos")]
#[test]
fn isolated_daemon_stop_does_not_call_launchctl() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new("isolated-daemon-stop");
    let home = make_home(&tmp);
    let state = tmp.join("state");
    let plist = home.join("Library/LaunchAgents/com.trace-mcp.server.plist");
    fs::create_dir_all(plist.parent().unwrap()).unwrap();
    fs::write(&plist, "fixture").unwrap();

    let launchctl = tmp.join("launchctl");
    fs::write(
        &launchctl,
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$TRACE_TEST_LAUNCHCTL_LOG\"\n",
    )
    .unwrap();
    fs::set_permissions(&launchctl, fs::Permissions::from_mode(0o755)).unwrap();
    let calls = tmp.join("launchctl.log");
    let search_path = std::env::join_paths(std::iter::once(tmp.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();

    let out = clean_env(&home)
        .current_dir(&home)
        .env("TRACE_MCP_DATA_DIR", &state)
        .env("TRACE_MCP_TEST_NO_DAEMON_SWEEP", "1")
        .env("TRACE_TEST_LAUNCHCTL_LOG", &calls)
        .env("PATH", search_path)
        .args(["daemon", "stop"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr_text(&out));
    assert!(state.join("daemon.disabled").exists());
    assert!(!calls.exists(), "isolated stop called launchctl");
}

/// Minimal project with root markers and one supported source file.
fn make_repo(tmp: &TempDir) -> PathBuf {
    let repo = tmp.join("repo");
    fs::create_dir_all(&repo).unwrap();
    write_file(&repo, "package.json", "{\"name\":\"fixture\"}\n");
    write_file(
        &repo,
        "src/app.ts",
        "export function hello(name: string) {\n  return `hello ${name}`;\n}\n",
    );
    repo
}

fn physical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn now_iso() -> String {
    let out = Command::new("date")
        .args(["-u", "+%Y-%m-%dT%H:%M:%S.000Z"])
        .output()
        .expect("date -u");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn config_discovery_precedence_and_validation() {
    let tmp = TempDir::new("wp-h-config");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);
    // Second file in a nested dir so exclude/max-size tests can distinguish.
    write_file(
        &repo,
        "src/gen/generated.ts",
        "export function generated() { return 2; }\n",
    );
    let repo_arg = repo.to_string_lossy().into_owned();
    let db1 = tmp.join("cfg1.db");
    let db1_str = db1.to_string_lossy().into_owned();

    // Local `.trace.json` beats `.trace-mcp.json` (search-place order).
    write_file(
        &repo,
        ".trace.json",
        "{\"security\":{\"max_file_size_bytes\":1048576}}\n",
    );
    write_file(
        &repo,
        ".trace-mcp.json",
        "{\"security\":{\"max_file_size_bytes\":10}}\n",
    );
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db1_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let report = stdout_json(&out);
    assert_eq!(report["files_indexed"], 2);
    assert_eq!(report["files_unsupported"], 1);

    // Removing `.trace.json` falls back to `.trace-mcp.json` (max size 10).
    fs::remove_file(repo.join(".trace.json")).unwrap();
    let db2 = tmp.join("cfg2.db");
    let db2_str = db2.to_string_lossy().into_owned();
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db2_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let report = stdout_json(&out);
    assert_eq!(report["files_indexed"], 0);
    assert_eq!(report["files_scanned"], 0);

    // Global config `projects[<abs>]` is overridden by local config.
    fs::remove_file(repo.join(".trace-mcp.json")).unwrap();
    fs::create_dir_all(home.join(".trace")).unwrap();
    let global = json!({
        "projects": {
            repo_arg.clone(): { "security": { "max_file_size_bytes": 10 } }
        }
    });
    fs::write(
        home.join(".trace/.config.json"),
        serde_json::to_string_pretty(&global).unwrap(),
    )
    .unwrap();
    let db3 = tmp.join("cfg3.db");
    let db3_str = db3.to_string_lossy().into_owned();
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db3_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["files_indexed"], 0);

    write_file(
        &repo,
        ".trace-mcp.json",
        "{\"security\":{\"max_file_size_bytes\":1048576}}\n",
    );
    let db4 = tmp.join("cfg4.db");
    let db4_str = db4.to_string_lossy().into_owned();
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db4_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["files_indexed"], 2);

    // Invalid config type fails with a validation error (exit 1).
    write_file(&repo, ".trace-mcp.json", "{\"include\":\"nope\"}\n");
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db4_str, "--json"],
    );
    assert_eq!(out.status.code(), Some(1));
    let err = stderr_text(&out);
    assert!(err.contains("Config validation failed"), "{err}");
    assert!(err.contains("include"), "{err}");

    // package.json `trace-mcp` property works as the last search place.
    fs::remove_file(repo.join(".trace-mcp.json")).unwrap();
    write_file(
        &repo,
        "package.json",
        "{\"name\":\"fixture\",\"trace-mcp\":{\"security\":{\"max_file_size_bytes\":10}}}\n",
    );
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db4_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["files_indexed"], 0);

    // security.max_files caps the persisted index (first files by path).
    write_file(
        &repo,
        ".trace-mcp.json",
        "{\"security\":{\"max_file_size_bytes\":1048576,\"max_files\":1}}\n",
    );
    let db5 = tmp.join("cfg5.db");
    let db5_str = db5.to_string_lossy().into_owned();
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db5_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["files_indexed"], 1);
    let out = run_in_env(
        &home,
        &repo,
        &["status", "--json"],
        &[("TRACE_MCP_DB_PATH", &db5_str)],
    );
    assert_eq!(stdout_json(&out)["stats"]["files"], 1);

    // exclude directory globs skip matching directories.
    write_file(
        &repo,
        ".trace-mcp.json",
        "{\"security\":{\"max_file_size_bytes\":1048576},\"exclude\":[\"src/gen/**\"]}\n",
    );
    let db6 = tmp.join("cfg6.db");
    let db6_str = db6.to_string_lossy().into_owned();
    let out = run_in(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &db6_str, "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["files_indexed"], 1);
}

#[test]
fn env_home_precedence_db_path_and_legacy_migration() {
    let tmp = TempDir::new("wp-h-env");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);
    let repo_arg = repo.to_string_lossy().into_owned();
    let expected_db_name = format!(
        "{}-{}.db",
        trace_core::project_name(&repo_arg),
        trace_core::project_hash(&repo_arg)
    );

    // HOME -> ~/.trace/index/<name>-<hash>.db and seeded config.
    let out = run_in(&home, &repo, &["index", &repo_arg, "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let report = stdout_json(&out);
    let expected_db = home.join(".trace/index").join(&expected_db_name);
    assert_eq!(
        report["db_path"].as_str().unwrap(),
        expected_db.to_string_lossy()
    );
    assert!(expected_db.is_file());
    assert!(home.join(".trace/.config.json").is_file());

    // TRACE_MCP_HOME redirects state home.
    let mcp_home = tmp.join("mcp-home");
    fs::create_dir_all(&mcp_home).unwrap();
    let out = run_in_env(
        &home,
        &repo,
        &["index", &repo_arg, "--json"],
        &[("TRACE_MCP_HOME", mcp_home.to_str().unwrap())],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert!(mcp_home.join("index").join(&expected_db_name).is_file());
    assert!(mcp_home.join(".config.json").is_file());

    // TRACE_MCP_DATA_DIR beats TRACE_MCP_HOME.
    let data_dir = tmp.join("data-dir");
    let out = run_in_env(
        &home,
        &repo,
        &["index", &repo_arg, "--json"],
        &[
            ("TRACE_MCP_DATA_DIR", data_dir.to_str().unwrap()),
            ("TRACE_MCP_HOME", mcp_home.to_str().unwrap()),
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert!(data_dir.join("index").join(&expected_db_name).is_file());

    // TRACE_HOME is lowest-priority override.
    let trace_home = tmp.join("trace-home");
    let out = run_in_env(
        &home,
        &repo,
        &["index", &repo_arg, "--json"],
        &[("TRACE_HOME", trace_home.to_str().unwrap())],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert!(trace_home.join("index").join(&expected_db_name).is_file());

    // TRACE_MCP_DB_PATH overrides the computed DB path (index + status).
    let custom_db = tmp.join("custom.db");
    let custom_str = custom_db.to_string_lossy().into_owned();
    let out = run_in_env(
        &home,
        &repo,
        &["index", &repo_arg, "--json"],
        &[("TRACE_MCP_DB_PATH", &custom_str)],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["db_path"].as_str().unwrap(), custom_str);
    assert!(custom_db.is_file());
    let out = run_in_env(
        &home,
        &repo,
        &["status", "--json"],
        &[("TRACE_MCP_DB_PATH", &custom_str)],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["stats"]["files"], 1);

    // `--db` wins over the env override.
    let cli_db = tmp.join("cli.db");
    let cli_db_str = cli_db.to_string_lossy().into_owned();
    let out = run_in_env(
        &home,
        &repo,
        &["index", &repo_arg, "--db", &cli_db_str, "--json"],
        &[("TRACE_MCP_DB_PATH", &custom_str)],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["db_path"].as_str().unwrap(), cli_db_str);

    // Legacy ~/.trace-mcp migrates once to ~/.trace with the marker file.
    let legacy_home = tmp.join("legacy-home");
    fs::create_dir_all(legacy_home.join(".trace-mcp")).unwrap();
    fs::write(legacy_home.join(".trace-mcp/legacy.txt"), "legacy").unwrap();
    let out = run_in(&legacy_home, &repo, &["list", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out), json!([]));
    assert!(legacy_home.join(".trace/legacy.txt").is_file());
    assert!(legacy_home
        .join(".trace/.migrated-from-trace-mcp")
        .is_file());
    assert!(!legacy_home.join(".trace-mcp").exists());
}

#[test]
fn classify_env_matches_contract_snapshot() {
    let contract = read_contract_json("wp_h_classify_env.json");
    let fixtures = fixture_path("wp-h/env-fixtures");
    let home = TempDir::new("wp-h-classify-home");
    let home = make_home(&home);
    let cases = [
        (".env.managed", "managed"),
        (".env.example", "template"),
        (".env", "user_secret"),
        (".env.untrusted", "user_secret"),
        ("README.md", "not_env"),
    ];
    for (file, key) in cases {
        let path = fixtures.join(file).to_string_lossy().into_owned();
        let out = run_in(&home, &home, &["classify-env", &path]);
        assert!(out.status.success(), "stderr: {}", stderr_text(&out));
        let value = stdout_json(&out);
        assert_eq!(value, contract[key], "classification mismatch for {file}");
    }
    // Missing file classifies by filename only (template vs user-secret).
    let missing = fixtures
        .join("missing.env.example")
        .to_string_lossy()
        .into_owned();
    let out = run_in(&home, &home, &["classify-env", &missing]);
    assert_eq!(stdout_json(&out)["tier"], "template");

    // Invalid UTF-8 / multibyte bytes around the 512-byte scan boundary must
    // still produce JSON (no char-boundary panic).
    let tmp = TempDir::new("wp-h-classify-bin");
    let bin_home = make_home(&tmp);
    let env_path = tmp.join(".env");
    let mut bytes = vec![b'a'; 600];
    bytes[511] = 0xff;
    bytes[512] = 0xff;
    bytes[513] = 0xc3;
    fs::write(&env_path, bytes).unwrap();
    let out = run_in(
        &bin_home,
        &bin_home,
        &["classify-env", &env_path.to_string_lossy()],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_json(&out)["tier"], "user-secret");
    assert_eq!(
        contract_path("wp_h_classify_env.json").file_name().unwrap(),
        "wp_h_classify_env.json"
    );
}

#[test]
fn consent_lifecycle_and_json() {
    let tmp = TempDir::new("wp-h-consent");
    let home = make_home(&tmp);

    let out = run_in(&home, &home, &["consent", "grant", "openai"]);
    assert!(out.status.success());
    assert!(stdout_text(&out).contains("Granted consent for openai at "));
    let consent_path = home.join(".trace/consent.json");
    let stored: Value = serde_json::from_str(&fs::read_to_string(&consent_path).unwrap()).unwrap();
    assert_eq!(stored["version"], 1);
    assert_eq!(stored["providers"]["openai"]["granted_by"], "cli");

    let out = run_in(&home, &home, &["consent", "list", "--json"]);
    assert!(out.status.success());
    let listed = stdout_json(&out);
    assert_eq!(listed["openai"]["granted_by"], "cli");
    assert!(listed["openai"]["granted_at"]
        .as_str()
        .unwrap()
        .ends_with('Z'));

    // Unknown provider warns but still records.
    let out = run_in(&home, &home, &["consent", "grant", "custom-llm"]);
    assert!(out.status.success());
    assert!(stderr_text(&out).contains("is not in the known-providers list"));
    assert!(stdout_text(&out).contains("Granted consent for custom-llm"));

    let out = run_in(&home, &home, &["consent", "revoke", "openai"]);
    assert!(out.status.success());
    assert!(stdout_text(&out).contains("Revoked consent for openai"));
    let out = run_in(&home, &home, &["consent", "revoke", "openai"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_text(&out).contains("No consent record for openai"));

    // Fresh home lists an empty object in JSON mode.
    let home2 = tmp.join("home2");
    fs::create_dir_all(&home2).unwrap();
    let out = run_in(&home2, &home2, &["consent", "list", "--json"]);
    assert!(out.status.success());
    assert_eq!(stdout_json(&out), json!({}));
}

#[test]
fn express_app_outside_src_is_indexed_and_zero_files_warns() {
    let tmp = TempDir::new("express-coverage");
    let home = make_home(&tmp);
    let repo = tmp.join("app");
    fs::create_dir_all(&repo).unwrap();
    write_file(
        &repo,
        "package.json",
        "{\"name\":\"app\",\"dependencies\":{\"express\":\"^5.0.0\"}}\n",
    );
    write_file(&repo, "server.js", "function start() {}\n");
    write_file(&repo, "controllers/a.js", "function a() {}\n");
    write_file(&repo, "lib/b.js", "function b() {}\n");

    let out = run_in(&home, &repo, &["add", ".", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let added = stdout_json(&out);
    assert_eq!(added["detection"]["frameworks"], json!(["express"]));
    assert_eq!(added["indexing"]["indexed"], 3);
    assert!(!stderr_text(&out).contains("Indexed 0 files"));

    let empty = tmp.join("empty");
    fs::create_dir_all(&empty).unwrap();
    write_file(&empty, "package.json", "{\"name\":\"empty\"}\n");
    let out = run_in(&home, &empty, &["add", ".", "--json"]);
    assert_eq!(stdout_json(&out)["indexing"]["indexed"], 0);
    assert!(
        stderr_text(&out).contains("Indexed 0 files"),
        "stderr: {}",
        stderr_text(&out)
    );
}

#[test]
fn add_list_status_remove_lifecycle() {
    let tmp = TempDir::new("wp-h-registry");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);
    let phys_root = physical(&repo).to_string_lossy().into_owned();

    // status before any index exits 1 with the documented message.
    let out = run_in(&home, &repo, &["status", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout_text(&out).contains("No index found for"));

    // add --json registers and indexes with detection/indexing payloads.
    let out = run_in(&home, &repo, &["add", ".", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let added = stdout_json(&out);
    assert_eq!(added["status"], "registered");
    assert_eq!(added["migrated"], false);
    assert_eq!(added["project"]["explicit"], true);
    assert_eq!(added["project"]["root"].as_str().unwrap(), phys_root);
    assert_eq!(added["project"]["lastIndexed"], Value::Null);
    assert_eq!(added["detection"]["languages"], json!(["TypeScript"]));
    assert_eq!(added["detection"]["frameworks"], json!([]));
    assert_eq!(added["indexing"]["indexed"], 1);
    assert_eq!(added["indexing"]["skipped"], 0);
    assert_eq!(added["indexing"]["errors"], 0);
    assert_eq!(added["indexing"]["skippedDirs"], json!([]));
    let db_path = PathBuf::from(added["project"]["dbPath"].as_str().unwrap());
    assert!(db_path.is_file());

    // add again -> already_registered compact JSON with hint.
    let out = run_in(&home, &repo, &["add", ".", "--json"]);
    assert!(out.status.success());
    let already = stdout_json(&out);
    assert_eq!(already["status"], "already_registered");
    assert!(already["hint"].as_str().unwrap().contains("--force"));

    // Registry list JSON + human table.
    let out = run_in(&home, &repo, &["list", "--json"]);
    assert!(out.status.success());
    let projects = stdout_json(&out);
    assert_eq!(projects.as_array().unwrap().len(), 1);
    assert_eq!(projects[0]["root"], phys_root);
    assert!(projects[0]["lastIndexed"].is_string());
    assert_eq!(projects[0]["explicit"], true);
    let out = run_in(&home, &repo, &["list"]);
    let human = stdout_text(&out);
    assert!(human.contains("Registered projects:"));
    assert!(human.contains("Root: "));

    // Config section was merged into `.config.json` preserving comments.
    let config_text = fs::read_to_string(home.join(".trace/.config.json")).unwrap();
    assert!(config_text.contains("// ── AI / Embeddings"));
    assert!(config_text.contains(&phys_root));
    assert!(config_text.contains("\"root\": \".\""));

    // status --json shape + human output.
    let out = run_in(&home, &repo, &["status", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let status = stdout_json(&out);
    assert_eq!(status["projectRoot"], phys_root);
    assert_eq!(
        status["stats"],
        json!({ "files": 1, "symbols": 1, "edges": 0 })
    );
    assert_eq!(status["serverRunning"], false);
    assert_eq!(status["progress"]["indexing"]["phase"], "idle");
    assert_eq!(status["progress"]["indexing"]["percentage"], Value::Null);
    let out = run_in(&home, &repo, &["status"]);
    let human = stdout_text(&out);
    assert!(human.contains("trace-mcp status — "));
    assert!(human.contains("Stats: 1 files · 1 symbols · 0 edges"));

    // remove --json reports deleted DB, registry emptied and config section gone.
    let out = run_in(&home, &repo, &["remove", ".", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let removed = stdout_json(&out);
    assert_eq!(removed["status"], "removed");
    assert_eq!(removed["project"], "repo");
    assert_eq!(removed["root"], phys_root);
    assert_eq!(removed["dbDeleted"], true);
    assert_eq!(removed["dbKept"], false);
    assert_eq!(removed["dbShared"], false);
    assert_eq!(removed["topologyCleaned"], false);
    assert!(!db_path.exists());
    let out = run_in(&home, &repo, &["list", "--json"]);
    assert_eq!(stdout_json(&out), json!([]));
    let config_text = fs::read_to_string(home.join(".trace/.config.json")).unwrap();
    assert!(!config_text.contains(&phys_root));
    assert!(config_text.contains("// ── AI / Embeddings"));

    // remove again -> not_registered (exit 0).
    let out = run_in(&home, &repo, &["remove", ".", "--json"]);
    assert!(out.status.success());
    assert_eq!(stdout_json(&out)["status"], "not_registered");

    // --keep-db keeps the database while unregistering.
    let out = run_in(&home, &repo, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success());
    let added = stdout_json(&out);
    let kept_db = PathBuf::from(added["project"]["dbPath"].as_str().unwrap());
    assert!(kept_db.is_file());
    let out = run_in(&home, &repo, &["remove", ".", "--keep-db", "--json"]);
    assert!(out.status.success());
    let removed = stdout_json(&out);
    assert_eq!(removed["dbDeleted"], false);
    assert_eq!(removed["dbKept"], true);
    assert!(kept_db.is_file());

    // A live holder for another root keeps the DB even without sibling sharing.
    let out = run_in(&home, &repo, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success());
    let added = stdout_json(&out);
    let holder_db = PathBuf::from(added["project"]["dbPath"].as_str().unwrap());
    let holders = PathBuf::from(format!("{}.holders", holder_db.to_string_lossy()));
    fs::create_dir_all(&holders).unwrap();
    fs::write(
        holders.join("other.json"),
        json!({
            "pid": std::process::id(),
            "root": "/tmp/another-root",
            "startedAt": now_iso()
        })
        .to_string(),
    )
    .unwrap();
    let out = run_in(&home, &repo, &["remove", ".", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let removed = stdout_json(&out);
    assert_eq!(removed["status"], "removed");
    assert_eq!(removed["dbDeleted"], false);
    assert_eq!(removed["dbKept"], true);
    assert_eq!(removed["dbShared"], true);
    assert_eq!(removed["dbSharedReason"], "holder");
    assert!(holder_db.is_file());
}

#[test]
fn prune_dry_run_and_apply() {
    let tmp = TempDir::new("wp-h-prune");
    let home = make_home(&tmp);
    let index_dir = home.join(".trace/index");
    fs::create_dir_all(&index_dir).unwrap();
    fs::write(
        home.join(".trace/registry.json"),
        "{\"version\":1,\"projects\":{}}\n",
    )
    .unwrap();

    // Orphan DB (not in registry) + orphan sidecar with a missing stem.
    let orphan = index_dir.join("orphan-abcdef123456.db");
    fs::write(&orphan, b"abcdef").unwrap();
    let sidecar = index_dir.join("gone-0123456789ab.db-wal");
    fs::write(&sidecar, b"wal").unwrap();

    // A DB held by a live holder marker for another root must be classified
    // live and survive prune --apply.
    let held = index_dir.join("held-111111111111.db");
    fs::write(&held, b"helddb").unwrap();
    let held_holders = index_dir.join("held-111111111111.db.holders");
    fs::create_dir_all(&held_holders).unwrap();
    fs::write(
        held_holders.join("other.json"),
        json!({
            "pid": std::process::id(),
            "root": "/tmp/other-root",
            "startedAt": now_iso()
        })
        .to_string(),
    )
    .unwrap();

    // Holders-only orphan dirs: dead holder is collectable, live holder protects.
    let stale_holders = index_dir.join("stale-222222222222.db.holders");
    fs::create_dir_all(&stale_holders).unwrap();
    fs::write(
        stale_holders.join("dead.json"),
        json!({
            "pid": 999999999999i64,
            "root": "/tmp/dead-root",
            "startedAt": now_iso()
        })
        .to_string(),
    )
    .unwrap();
    let live_holders = index_dir.join("live-333333333333.db.holders");
    fs::create_dir_all(&live_holders).unwrap();
    fs::write(
        live_holders.join("live.json"),
        json!({
            "pid": std::process::id(),
            "root": "/tmp/live-root",
            "startedAt": now_iso()
        })
        .to_string(),
    )
    .unwrap();

    let out = run_in(&home, &home, &["prune", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let dry = stdout_json(&out);
    assert_eq!(dry["apply"], false);
    assert_eq!(
        dry["indexDir"].as_str().unwrap(),
        index_dir.to_string_lossy()
    );
    let candidates = dry["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    let orphan_candidate = candidates
        .iter()
        .find(|c| c["basename"] == "orphan-abcdef123456.db")
        .expect("orphan candidate");
    assert_eq!(orphan_candidate["category"], "orphan_unregistered");
    let held_candidate = candidates
        .iter()
        .find(|c| c["basename"] == "held-111111111111.db")
        .expect("held candidate");
    assert_eq!(held_candidate["category"], "live");
    assert_eq!(dry["totals"]["orphan_unregistered"]["count"], 1);
    assert_eq!(dry["totals"]["live"]["count"], 1);
    assert_eq!(dry["deleted"], json!([]));
    assert_eq!(dry["orphanSidecars"]["count"], 1);
    let holder_dirs = dry["orphanHolderDirs"]["dirs"].as_array().unwrap();
    assert_eq!(holder_dirs.len(), 1);
    assert_eq!(
        holder_dirs[0].as_str().unwrap(),
        stale_holders.to_string_lossy()
    );
    assert!(orphan.is_file(), "dry-run must not delete");
    assert!(sidecar.is_file(), "dry-run must not delete sidecars");
    assert!(held.is_file());
    assert!(held_holders.is_dir());
    for key in [
        "staleRegistryRoots",
        "removedRegistryRoots",
        "staleEphemeralRoots",
        "removedEphemeralRoots",
        "topology",
        "decisions",
        "sessions",
        "config",
        "tmpFiles",
        "orphanSidecars",
        "orphanHolderDirs",
        "orphanStatusSentinels",
    ] {
        assert!(dry.get(key).is_some(), "missing prune key {key}");
    }

    // Apply deletes both the orphan DB family and the orphan sidecar.
    let out = run_in(&home, &home, &["prune", "--apply", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let applied = stdout_json(&out);
    assert_eq!(applied["apply"], true);
    let deleted: Vec<&str> = applied["deleted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(deleted.contains(&orphan.to_string_lossy().as_ref()));
    assert!(applied["freedBytes"].as_u64().unwrap() >= 6);
    assert!(!orphan.exists());
    assert!(!sidecar.exists());
    assert_eq!(
        applied["orphanSidecars"]["deleted"],
        json!([sidecar.to_string_lossy()])
    );
    assert!(held.is_file(), "live holder must protect the DB");
    assert!(held_holders.is_dir(), "live holder dir must survive");
    assert!(
        !stale_holders.exists(),
        "dead-holder orphan dir must be removed"
    );
    assert!(live_holders.is_dir(), "live-holder orphan dir must survive");

    // Stale registry roots are reported dry-run and removed with --apply.
    let repo = make_repo(&tmp);
    let out = run_in(&home, &repo, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let added = stdout_json(&out);
    let root = added["project"]["root"].as_str().unwrap().to_string();
    let db_path = PathBuf::from(added["project"]["dbPath"].as_str().unwrap());
    fs::remove_dir_all(&repo).unwrap();
    let out = run_in(&home, &home, &["prune", "--json"]);
    let dry = stdout_json(&out);
    assert_eq!(dry["staleRegistryRoots"], json!([root.clone()]));
    assert_eq!(dry["removedRegistryRoots"], json!([]));
    assert!(
        dry["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["category"] == "orphan_missing_root"),
        "registered-but-missing-root DB must be classified as orphan_missing_root"
    );
    let out = run_in(&home, &home, &["prune", "--apply", "--json"]);
    let applied = stdout_json(&out);
    assert_eq!(applied["removedRegistryRoots"], json!([root.clone()]));
    assert!(!db_path.exists());
    let out = run_in(&home, &home, &["list", "--json"]);
    assert_eq!(stdout_json(&out), json!([]));
}

#[test]
fn doctor_reports_conflicts_and_fixes_them() {
    let tmp = TempDir::new("wp-h-doctor");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);
    let phys = physical(&repo).to_string_lossy().into_owned();

    // Competing MCP server + wrong trace entry in project config; dead config section.
    write_file(
        &repo,
        ".mcp.json",
        r#"{
  "mcpServers": {
    "trace": { "command": "/wrong", "args": ["serve"] },
    "jcodemunch": { "command": "jcodemunch-mcp" }
  }
}
"#,
    );
    fs::create_dir_all(home.join(".trace")).unwrap();
    fs::write(
        home.join(".trace/.config.json"),
        serde_json::to_string_pretty(&json!({
            "projects": {
                "/definitely/missing/root": { "root": "." }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let out = run_in(&home, &repo, &["doctor", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let report = stdout_json(&out);
    assert_eq!(report["serveRoot"]["status"], "will-register");
    assert_eq!(report["serveRoot"]["registered"], false);
    assert_eq!(report["serveRoot"]["indexRoot"], phys);
    assert_eq!(report["serveRoot"]["dangerReason"], Value::Null);
    assert_eq!(report["serveRoot"]["envOverride"], Value::Null);
    assert_eq!(report["registry"]["staleCount"], 0);
    assert_eq!(report["registry"]["registryCorrupt"], false);
    assert_eq!(
        report["registry"]["registryPath"].as_str().unwrap(),
        home.join(".trace/registry.json").to_string_lossy()
    );
    assert_eq!(
        report["stateHygiene"]["prunableConfigSections"],
        json!(["/definitely/missing/root"])
    );
    assert_eq!(report["stateHygiene"]["staleCount"], 1);
    assert_eq!(report["savings"]["enough_data"], false);
    assert_eq!(report["savings"]["calls"], 0);
    assert_eq!(report["savings"]["min_measured_calls"], 25);
    assert_eq!(report["projectRoot"], phys);
    assert!(report["scannedAt"].as_str().unwrap().ends_with('Z'));
    let conflicts = report["conflicts"].as_array().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0]["category"], "mcp_server");
    assert_eq!(conflicts[0]["severity"], "critical");
    assert_eq!(conflicts[0]["competitor"], "jcodemunch-mcp");
    assert_eq!(conflicts[0]["fixable"], true);
    assert_eq!(
        conflicts[0]["target"].as_str().unwrap(),
        physical(&repo).join(".mcp.json").to_string_lossy()
    );
    assert!(conflicts[0]["id"]
        .as_str()
        .unwrap()
        .starts_with("mcp:jcodemunch:claude-code:"));

    // --dry-run reports what --fix would do without modifying anything.
    let before = fs::read_to_string(repo.join(".mcp.json")).unwrap();
    let out = run_in(&home, &repo, &["doctor", "--dry-run", "--json"]);
    assert!(out.status.success());
    let dry = stdout_json(&out);
    assert_eq!(dry["fixes"][0]["action"], "disabled");
    assert!(dry["fixes"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Would comment out"));
    assert_eq!(dry["registryFix"]["removedMissingRoots"], json!([]));
    assert_eq!(
        dry["stateHygieneFix"]["removedConfigSections"],
        json!(["/definitely/missing/root"])
    );
    assert_eq!(fs::read_to_string(repo.join(".mcp.json")).unwrap(), before);

    // --fix disables the competitor, keeps trace, removes dead config section.
    let out = run_in(&home, &repo, &["doctor", "--fix", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let fixed = stdout_json(&out);
    assert_eq!(fixed["fixes"][0]["action"], "disabled");
    assert!(fixed["fixes"][0]["detail"]
        .as_str()
        .unwrap()
        .contains("Commented out"));
    let mcp_after = fs::read_to_string(repo.join(".mcp.json")).unwrap();
    assert!(
        mcp_after
            .lines()
            .any(|l| l.trim_start().starts_with("// ") && l.contains("\"jcodemunch\"")),
        "competing server should be commented out: {mcp_after}"
    );
    assert!(mcp_after.contains("\"trace\""));
    assert!(mcp_after.contains("/wrong"));
    let config_after = fs::read_to_string(home.join(".trace/.config.json")).unwrap();
    assert!(!config_after.contains("/definitely/missing/root"));
}

#[test]
fn doctor_fixes_stale_registry_and_launcher_report() {
    let tmp = TempDir::new("wp-h-doctor-stale");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);
    let out = run_in(&home, &repo, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success());
    let root = stdout_json(&out)["project"]["root"]
        .as_str()
        .unwrap()
        .to_string();
    fs::remove_dir_all(&repo).unwrap();

    let out = run_in(&home, tmp.path(), &["doctor", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let report = stdout_json(&out);
    assert_eq!(report["registry"]["staleCount"], 1);
    assert_eq!(report["registry"]["entries"][0]["status"], "missing_root");
    assert_eq!(report["serveRoot"]["status"], "not-a-project");

    let out = run_in(&home, tmp.path(), &["doctor", "--fix", "--json"]);
    assert!(out.status.success());
    let fixed = stdout_json(&out);
    assert_eq!(fixed["registryFix"]["removedMissingRoots"], json!([root]));
    assert_eq!(
        fixed["registry"]["staleCount"], 1,
        "pre-fix scan is reported"
    );
    let out = run_in(&home, tmp.path(), &["list", "--json"]);
    assert_eq!(stdout_json(&out), json!([]));

    // Launcher diagnosis without an installed shim exits 1 with JSON report.
    let out = run_in(&home, tmp.path(), &["doctor", "--launcher", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let launcher = stdout_json(&out);
    assert_eq!(launcher["ok"], false);
    assert_eq!(launcher["installedVersion"], Value::Null);
    assert_eq!(launcher["configExists"], false);
    assert_eq!(launcher["shippedVersion"], "0.6.18");
    assert_eq!(launcher["executionCheck"]["ok"], false);
    assert_eq!(
        launcher["executionCheck"]["detail"],
        "launcher not installed"
    );
}

#[test]
fn clients_status_update_disconnect_and_prompts() {
    let tmp = TempDir::new("wp-h-clients");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);
    let repo_str = repo.to_string_lossy().into_owned();
    let mcp_path = repo.join(".mcp.json");

    let out = run_in(
        &home,
        &repo,
        &[
            "clients",
            "status",
            "--json",
            "--scope",
            "project",
            "--project",
            &repo_str,
            "--client",
            "claude-code",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let status = stdout_json(&out);
    assert_eq!(status["scope"], "project");
    assert_eq!(status["projectRoot"], repo_str);
    let row = &status["statuses"][0];
    assert_eq!(row["client"], "claude-code");
    assert_eq!(row["status"], "missing");
    assert_eq!(row["configPath"], mcp_path.to_string_lossy().to_string());
    assert_eq!(row["configExists"], false);
    assert_eq!(row["hook"], "missing");
    assert_eq!(row["pickup"], "restart-session");
    assert_eq!(row["level"], Value::Null);
    assert!(row.get("staleReason").is_none());

    let out = run_in(
        &home,
        &repo,
        &[
            "clients",
            "update",
            "--json",
            "--scope",
            "project",
            "--project",
            &repo_str,
            "claude-code",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let updated = stdout_json(&out);
    assert_eq!(updated["clients"], json!(["claude-code"]));
    assert_eq!(updated["steps"][0]["action"], "created");
    let written: Value = serde_json::from_str(&fs::read_to_string(&mcp_path).unwrap()).unwrap();
    assert_eq!(written["mcpServers"]["trace"]["args"], json!(["serve"]));
    assert_eq!(
        written["mcpServers"]["trace"]["command"],
        home.join(".trace/bin/trace").to_string_lossy().to_string()
    );
    assert!(written["mcpServers"]["trace"].get("cwd").is_none());

    let out = run_in(
        &home,
        &repo,
        &[
            "clients",
            "status",
            "--json",
            "--scope",
            "project",
            "--project",
            &repo_str,
            "--client",
            "claude-code",
        ],
    );
    let row = &stdout_json(&out)["statuses"][0];
    assert_eq!(row["status"], "up_to_date");
    assert_eq!(row["configExists"], true);
    assert_eq!(row["level"], "base");

    // Drift in args -> stale with staleReason "args".
    let mut drifted = written.clone();
    drifted["mcpServers"]["trace"]["args"] = json!(["wrong"]);
    fs::write(&mcp_path, serde_json::to_string_pretty(&drifted).unwrap()).unwrap();
    let out = run_in(
        &home,
        &repo,
        &[
            "clients",
            "status",
            "--json",
            "--scope",
            "project",
            "--project",
            &repo_str,
            "--client",
            "claude-code",
        ],
    );
    let row = &stdout_json(&out)["statuses"][0];
    assert_eq!(row["status"], "stale");
    assert_eq!(row["staleReason"], "args");

    // Update with no client args repairs drifted clients.
    let out = run_in(
        &home,
        &repo,
        &[
            "clients",
            "update",
            "--json",
            "--scope",
            "project",
            "--project",
            &repo_str,
        ],
    );
    let repaired = stdout_json(&out);
    assert_eq!(repaired["clients"], json!(["claude-code"]));
    assert_eq!(repaired["steps"][0]["action"], "updated");

    // Disconnect removes the trace entry; omitted names target configured clients.
    let out = run_in(
        &home,
        &repo,
        &[
            "clients",
            "disconnect",
            "--json",
            "--scope",
            "project",
            "--project",
            &repo_str,
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let disconnected = stdout_json(&out);
    assert_eq!(disconnected["clients"], json!(["claude-code"]));
    assert_eq!(disconnected["steps"][0]["action"], "removed");
    let after: Value = serde_json::from_str(&fs::read_to_string(&mcp_path).unwrap()).unwrap();
    assert!(after["mcpServers"].get("trace").is_none());

    // Project prompts status (read-only).
    write_file(&repo, "CLAUDE.md", "<!-- trace:start -->\nblock\n");
    write_file(
        &repo,
        ".claude/settings.local.json",
        r#"{"hooks":{"PreToolUse":[{"hooks":[{"command":"trace-mcp-guard"}]}]}}"#,
    );
    let out = run_in(
        &home,
        &repo,
        &["clients", "prompts", "--json", "--project", &repo_str],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let prompts = stdout_json(&out);
    assert_eq!(prompts["projectRoot"], repo_str);
    assert_eq!(prompts["claudeMdExists"], true);
    assert_eq!(prompts["claudeMdHasTraceBlock"], true);
    assert_eq!(prompts["agentsMdExists"], false);
    assert_eq!(prompts["projectHook"], "active");
    assert_eq!(
        prompts["projectHookPath"],
        repo.join(".claude/settings.local.json")
            .to_string_lossy()
            .to_string()
    );
    assert_eq!(prompts["tweakccPrompts"], false);
}

#[test]
fn daemon_client_commands_and_serve_http_guards() {
    let tmp = TempDir::new("wp-h-daemon");
    let home = make_home(&tmp);
    let state = home.join(".trace");
    fs::create_dir_all(&state).unwrap();

    let out = run_in(&home, &home, &["daemon", "status", "-p", "39991"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout_text(&out).contains("Daemon is not reachable on port 39991."));
    assert!(stdout_text(&out).contains("Auto-spawn: enabled"));

    // Invalid --since is a usage error (exit 2), no output on stdout.
    let out = run_in(
        &home,
        &home,
        &["daemon", "stats", "--since", "bogus", "--json"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_text(&out).contains("Invalid --since value: bogus"));
    assert!(stdout_text(&out).is_empty());

    // Stats aggregates hook-stats.jsonl within the requested window.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let hook_lines = format!(
        "{}\n{}\n{}\n",
        json!({"ts": now - 1000, "path": "daemon", "reason": "ok", "wallclock_ms": 12}),
        json!({"ts": now - 2000, "path": "cli", "reason": "timeout", "wallclock_ms": 400}),
        json!({"ts": now - 2 * 3600 * 1000, "path": "daemon", "reason": "ok", "wallclock_ms": 999}),
    );
    fs::write(state.join("hook-stats.jsonl"), hook_lines).unwrap();
    let out = run_in(
        &home,
        &home,
        &["daemon", "stats", "--since", "1h", "--json", "-p", "39991"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let stats = stdout_json(&out);
    assert_eq!(stats["window"], "1h");
    assert_eq!(stats["hook"]["total"], 2);
    assert_eq!(stats["hook"]["daemon"]["count"], 1);
    assert_eq!(stats["hook"]["cli"]["count"], 1);
    assert_eq!(stats["hook"]["reasons"]["timeout"], 1);
    assert_eq!(stats["daemon"], Value::Null);
    assert_eq!(stats["sessionFallbacks"]["total"], 0);

    // Logs tail the home daemon.log; missing log exits 1.
    let log_path = state.join("daemon.log");
    fs::write(&log_path, "line1\nline2\nline3\n").unwrap();
    let out = run_in(&home, &home, &["daemon", "logs", "--local", "-n", "2"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert_eq!(stdout_text(&out), "line2\nline3\n");
    fs::remove_file(&log_path).unwrap();
    let out = run_in(&home, &home, &["daemon", "logs", "--local"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stdout_text(&out).contains("No log file found at "));

    // daemon stop writes the opt-out sentinel. The daemon stop calls below
    // disable the machine-wide stale-daemon sweep so they cannot kill a
    // serve-http daemon spawned by a concurrently running nextest test.
    let out = run_in_env(
        &home,
        &home,
        &["daemon", "stop"],
        &[("TRACE_MCP_TEST_NO_DAEMON_SWEEP", "1")],
    );
    assert!(out.status.success());
    assert!(state.join("daemon.disabled").is_file());

    // serve-http refuses non-loopback without --allow-remote, and rejects
    // port 0 (WP-I provides the HTTP daemon transport).
    let out = run_in(&home, &home, &["serve-http", "--host", "0.0.0.0"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_text(&out).contains("Refusing to bind --host 0.0.0.0"));
    let out = run_in(
        &home,
        &home,
        &["serve-http", "--host", "127.0.0.1", "--port", "0"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_text(&out).contains("Invalid --port"));

    // daemon stop verifies daemon.pid ownership (liveness + start token).
    let make_sleeper = || {
        Command::new("sleep")
            .arg("30")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn sleep")
    };
    // Wrong token -> PID reused by an unrelated process, must NOT be killed;
    // the stale pid file is discarded.
    let mut child = make_sleeper();
    let pid_file = state.join("daemon.pid");
    fs::write(
        &pid_file,
        format!("{}\nposix:definitely-wrong\n", child.id()),
    )
    .unwrap();
    let out = run_in_env(
        &home,
        &home,
        &["daemon", "stop"],
        &[("TRACE_MCP_TEST_NO_DAEMON_SWEEP", "1")],
    );
    assert!(out.status.success());
    assert!(!pid_file.exists(), "stale daemon.pid must be unlinked");
    assert!(
        child.try_wait().unwrap().is_none(),
        "unrelated reused PID must not be signalled"
    );
    let _ = child.kill();
    let _ = child.wait();

    // Out-of-range PID in daemon.pid is ignored and cleaned up.
    fs::write(&pid_file, "999999999999\n").unwrap();
    let out = run_in_env(
        &home,
        &home,
        &["daemon", "stop"],
        &[("TRACE_MCP_TEST_NO_DAEMON_SWEEP", "1")],
    );
    assert!(out.status.success());
    assert!(!pid_file.exists());

    // Legacy token-less pid file is accepted by liveness and the process is
    // signalled + daemon.pid removed.
    let mut child = make_sleeper();
    fs::write(&pid_file, format!("{}\n", child.id())).unwrap();
    let out = run_in_env(
        &home,
        &home,
        &["daemon", "stop"],
        &[("TRACE_MCP_TEST_NO_DAEMON_SWEEP", "1")],
    );
    assert!(out.status.success());
    assert!(!pid_file.exists());
    let mut exited = false;
    for _ in 0..100 {
        if child.try_wait().unwrap().is_some() {
            exited = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(exited, "legacy daemon.pid process should receive SIGTERM");
}

#[test]
fn init_dry_run_and_config_migration() {
    let tmp = TempDir::new("wp-h-init");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);

    // Dry-run creates nothing and reports skipped steps.
    let out = run_in(
        &home,
        &repo,
        &[
            "init",
            "--dry-run",
            "--json",
            "--skip-hooks",
            "--skip-app",
            "--skip-claude-md",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let dry = stdout_json(&out);
    let steps = dry["steps"].as_array().unwrap();
    assert!(!steps.is_empty());
    assert!(steps.iter().all(|s| s["action"] == "skipped"));
    assert!(!home.join(".trace").exists());
    assert!(!home.join(".claude.json").exists());

    // Real non-interactive init seeds state, configures claude-code, stamps version.
    let out = run_in(
        &home,
        &repo,
        &[
            "init",
            "--yes",
            "--json",
            "--skip-hooks",
            "--skip-app",
            "--skip-claude-md",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let ran = stdout_json(&out);
    let steps = ran["steps"].as_array().unwrap();
    assert!(steps.iter().any(|s| {
        s["target"] == home.join(".trace/bin/trace").to_string_lossy().to_string()
            && s["action"] == "skipped"
    }));
    assert!(steps.iter().any(|s| {
        s["target"] == home.join(".claude.json").to_string_lossy().to_string()
            && s["action"] == "created"
    }));
    assert!(steps.iter().any(|s| {
        s["target"]
            == home
                .join(".trace/.config.json")
                .to_string_lossy()
                .to_string()
            && s["action"] == "already_configured"
            && s["detail"] == "tools.agent_behavior = \"off\""
    }));
    assert!(home.join(".trace/.config.json").is_file());
    assert_eq!(
        fs::read_to_string(home.join(".trace/last_init_version.txt"))
            .unwrap()
            .trim(),
        env!("CARGO_PKG_VERSION")
    );
    let claude: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
    assert_eq!(claude["mcpServers"]["trace"]["args"], json!(["serve"]));

    // Global config migration adds missing top-level keys and reports the step.
    fs::write(home.join(".trace/.config.json"), "{\"projects\":{}}\n").unwrap();
    let out = run_in(
        &home,
        &repo,
        &[
            "init",
            "--yes",
            "--json",
            "--skip-mcp-client",
            "--skip-hooks",
            "--skip-app",
            "--skip-claude-md",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let migrated = stdout_json(&out);
    let steps = migrated["steps"].as_array().unwrap();
    let migration_step = steps
        .iter()
        .find(|s| s["target"] == "~/.trace/.config.json")
        .expect("migration step");
    assert_eq!(migration_step["action"], "updated");
    let detail = migration_step["detail"].as_str().unwrap();
    assert!(detail.contains("Config migrated — added: "));
    assert!(detail.contains("watch"));
    let config: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".trace/.config.json")).unwrap())
            .unwrap();
    assert!(config.get("watch").is_some());
    assert!(config.get("projects").is_some());

    // Invalid --scope exits 1.
    let out = run_in(&home, &repo, &["init", "--yes", "--scope", "bogus"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr_text(&out).contains("Invalid --scope \"bogus\""));

    // --index registers and indexes the current project (plus auto-upgrade pass).
    let tmp2 = TempDir::new("wp-h-init-index");
    let home2 = make_home(&tmp2);
    let repo2 = make_repo(&tmp2);
    let phys2 = physical(&repo2).to_string_lossy().into_owned();
    let out = run_in(
        &home2,
        &repo2,
        &[
            "init",
            "--yes",
            "--json",
            "--skip-mcp-client",
            "--skip-hooks",
            "--skip-app",
            "--skip-claude-md",
            "--index",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let ran = stdout_json(&out);
    let steps = ran["steps"].as_array().unwrap();
    assert!(
        steps.iter().any(|s| s["target"] == phys2
            && s["action"] == "created"
            && s["detail"]
                .as_str()
                .unwrap()
                .contains("Registered and indexed")),
        "missing --index step: {steps:?}"
    );
    let out = run_in(&home2, &repo2, &["list", "--json"]);
    let listed = stdout_json(&out);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["root"], phys2);

    // --index refuses a dangerous root (home directory with a .git marker).
    let tmp3 = TempDir::new("wp-h-init-danger");
    let home3 = make_home(&tmp3);
    fs::create_dir_all(home3.join(".git")).unwrap();
    let out = run_in(
        &home3,
        &home3,
        &[
            "init",
            "--yes",
            "--json",
            "--skip-mcp-client",
            "--skip-hooks",
            "--skip-app",
            "--skip-claude-md",
            "--index",
        ],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let ran = stdout_json(&out);
    let steps = ran["steps"].as_array().unwrap();
    let index_step = steps
        .iter()
        .find(|s| {
            s["detail"]
                .as_str()
                .is_some_and(|d| d.contains("Refusing to register"))
        })
        .expect("dangerous root refusal step");
    assert_eq!(index_step["action"], "skipped");
    let out = run_in(&home3, &home3, &["list", "--json"]);
    assert_eq!(stdout_json(&out), json!([]));
}

#[test]
fn index_file_local_update_and_lock_busy() {
    let tmp = TempDir::new("wp-h-index-file");
    let home = make_home(&tmp);
    let repo = make_repo(&tmp);

    let out = run_in(&home, &repo, &["add", ".", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let added = stdout_json(&out);
    let root = added["project"]["root"].as_str().unwrap().to_string();
    assert_eq!(added["indexing"]["indexed"], 1);

    // Edit the file to add a second symbol, then run index-file.
    fs::write(
        repo.join("src/app.ts"),
        "export function hello(name: string) {\n  return `hello ${name}`;\n}\nexport function bye() {\n  return 0;\n}\n",
    )
    .unwrap();
    let file_arg = repo.join("src/app.ts");
    let file_str = file_arg.to_string_lossy().into_owned();
    let out = run_in(&home, &repo, &["index-file", &file_str]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert!(
        stdout_text(&out).is_empty(),
        "index-file must not write stdout"
    );
    let out = run_in(&home, &repo, &["status", "--json"]);
    let status = stdout_json(&out);
    assert_eq!(status["stats"]["files"], 1);
    assert_eq!(status["stats"]["symbols"], 2);

    // Missing file exits 0 silently.
    let out = run_in(&home, &repo, &["index-file", "/no/such/file.ts"]);
    assert!(out.status.success());
    assert!(stdout_text(&out).is_empty());

    // A live PID holding the reindex lock yields EX_TEMPFAIL (75).
    let locks = home.join(".trace/locks");
    fs::create_dir_all(&locks).unwrap();
    let hash = trace_core::project_hash(&root);
    let lock_path = locks.join(format!("{hash}-reindex.pid"));
    fs::write(
        &lock_path,
        json!({
            "pid": std::process::id(),
            "hostname": "",
            "op": "test",
            "started_at": 0
        })
        .to_string(),
    )
    .unwrap();
    let out = run_in(&home, &repo, &["index-file", &file_str]);
    assert_eq!(out.status.code(), Some(75));
    assert!(stderr_text(&out).contains("reindex lock for "));
    assert!(stdout_text(&out).is_empty());
    fs::remove_file(&lock_path).unwrap();
    let out = run_in(&home, &repo, &["index-file", &file_str]);
    assert!(out.status.success());
}

#[test]
fn savings_report_json_and_human() {
    let tmp = TempDir::new("wp-h-savings");
    let home = make_home(&tmp);
    let state = home.join(".trace");
    fs::create_dir_all(&state).unwrap();

    let out = run_in(&home, &home, &["savings", "--json"]);
    assert!(out.status.success());
    let empty = stdout_json(&out);
    assert_eq!(empty["enough_data"], false);
    assert_eq!(empty["calls"], 0);
    assert_eq!(empty["unmeasured_calls"], 0);
    assert_eq!(empty["min_measured_calls"], 25);
    assert_eq!(empty["price_model"], "claude-opus-5-5");
    assert_eq!(empty["price_per_mtok_usd"], 4.0);
    assert_eq!(empty["model_source"], "reference");
    assert_eq!(
        empty["methodology_url"],
        "https://trace-mcp.com/perf/response-tokens/"
    );
    assert_eq!(empty["periods"].as_array().unwrap().len(), 4);
    assert_eq!(empty["daily"], json!([]));
    let reason = empty["reason"].as_str().unwrap();
    assert!(reason.contains("Not enough measured calls yet (0 of 25)"));
    let human = stdout_text(&run_in(&home, &home, &["savings"]));
    assert!(human.contains("Token savings: not enough data yet."));

    let savings = json!({
        "version": 1,
        "total_tokens_saved": 100,
        "total_raw_tokens": 1000,
        "total_calls": 30,
        "sessions": 1,
        "first_session": "2026-01-02T03:04:05.000Z",
        "last_session": "2026-01-02T03:04:05.000Z",
        "measured": { "calls": 30, "tokens_saved": 60000, "raw_tokens": 100000, "actual_tokens": 40000 },
        "measured_daily": {},
        "per_project": {},
        "per_tool": {}
    });
    fs::write(
        state.join("savings.json"),
        serde_json::to_string_pretty(&savings).unwrap(),
    )
    .unwrap();
    let out = run_in(&home, &home, &["savings", "--json"]);
    let report = stdout_json(&out);
    assert_eq!(report["enough_data"], true);
    assert_eq!(report["calls"], 30);
    assert_eq!(report["baseline_tokens"], 100000);
    assert_eq!(report["response_tokens"], 40000);
    assert_eq!(report["tokens_saved"], 60000);
    assert_eq!(report["reduction_pct"], 60.0);
    assert_eq!(report["usd_saved"], 0.24);
    assert_eq!(report["since"], "2026-01-02T03:04:05.000Z");
    let all = report["periods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "all")
        .unwrap();
    assert_eq!(all["enough_data"], true);
    assert_eq!(all["calls"], 30);
    let week = report["periods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "7d")
        .unwrap();
    assert_eq!(week["tracked"], false);
    assert_eq!(week["enough_data"], false);
    let human = stdout_text(&run_in(&home, &home, &["savings"]));
    assert!(human.contains("Token savings since 2026-01-02"));
    assert!(human.contains("60% fewer input tokens"));
}

#[test]
fn env_repo_root_does_not_hijack_explicit_directory() {
    let tmp = TempDir::new("wp-h-env-scope");
    let home = make_home(&tmp);
    let repo_a = tmp.join("repo-a");
    let repo_b = tmp.join("repo-b");
    for (repo, name) in [(&repo_a, "a"), (&repo_b, "b")] {
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(
            repo.join("package.json"),
            format!("{{\"name\":\"{name}\"}}\n"),
        )
        .unwrap();
        fs::write(
            repo.join("src/app.ts"),
            "export function f() { return 1; }\n",
        )
        .unwrap();
    }
    let out = run_in(&home, &repo_a, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let out = run_in(&home, &repo_b, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let phys_a = physical(&repo_a).to_string_lossy().into_owned();
    let phys_b = physical(&repo_b).to_string_lossy().into_owned();

    // TRACE_PROJECT_ROOT is only a default for path-less invocations, never
    // an override for an explicit directory (remove must target repo B).
    let out = run_in_env(
        &home,
        &repo_b,
        &["remove", ".", "--json"],
        &[("TRACE_PROJECT_ROOT", &phys_a)],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let removed = stdout_json(&out);
    assert_eq!(removed["status"], "removed");
    assert_eq!(removed["root"], phys_b);
    let out = run_in(&home, &repo_a, &["list", "--json"]);
    let listed = stdout_json(&out);
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["root"], phys_a);
}

#[test]
fn doctor_fix_blocks_overlap_container_with_unregistered_nested_repo() {
    let tmp = TempDir::new("wp-h-doctor-overlap");
    let home = make_home(&tmp);
    let container = tmp.join("container");
    let child = container.join("child");
    let nested = container.join("nested");
    for (dir, name) in [
        (&container, "container"),
        (&child, "child"),
        (&nested, "nested"),
    ] {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("package.json"),
            format!("{{\"name\":\"{name}\"}}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("src/app.ts"),
            "export function f() { return 1; }\n",
        )
        .unwrap();
    }
    let out = run_in(&home, &container, &["add", ".", "--no-index", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let out = run_in(
        &home,
        &child,
        &["add", ".", "--no-index", "--allow-overlap", "--json"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let container_root = physical(&container).to_string_lossy().into_owned();
    let nested_root = physical(&nested).to_string_lossy().into_owned();

    let out = run_in(&home, tmp.path(), &["doctor", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let report = stdout_json(&out);
    assert!(!report["registry"]["overlaps"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(report["registry"]["unregisteredNestedRepos"]
        .as_array()
        .unwrap()
        .iter()
        .any(|nr| nr["nestedRepoRoot"] == nested_root));

    let out = run_in(&home, tmp.path(), &["doctor", "--fix", "--json"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let fixed = stdout_json(&out);
    let fix = &fixed["registryFix"];
    assert_eq!(fix["removedOverlapContainers"], json!([]));
    let blocked = fix["blockedOverlapContainers"].as_array().unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0]["root"], container_root);
    assert_eq!(blocked[0]["name"], "container");
    assert_eq!(blocked[0]["orphanedPaths"], json!([nested_root]));
    // The container must remain registered (coverage preserved).
    let out = run_in(&home, tmp.path(), &["list", "--json"]);
    let listed = stdout_json(&out);
    assert!(listed
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["root"] == container_root));
}

#[test]
fn clients_hermes_merges_yaml_section_and_detects_entry() {
    let tmp = TempDir::new("wp-h-hermes");
    let home = make_home(&tmp);
    let hermes_dir = home.join(".hermes");
    fs::create_dir_all(&hermes_dir).unwrap();
    let config_path = hermes_dir.join("config.yaml");
    fs::write(
        &config_path,
        "model: test\nmcp_servers:\n  other:\n    command: \"other-server\"\n    args:\n      - \"x\"\n  trace-mcp:\n    command: \"/old/bin/trace\"\n    args:\n      - \"serve\"\n",
    )
    .unwrap();

    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let row = &stdout_json(&out)["statuses"][0];
    assert_eq!(row["client"], "hermes");
    assert_eq!(row["status"], "stale");
    assert_eq!(row["staleReason"], "fields");
    assert_eq!(row["configPath"], config_path.to_string_lossy().to_string());
    assert_eq!(row["pickup"], "restart-session");

    let out = run_in(&home, &home, &["clients", "update", "--json", "hermes"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let updated = stdout_json(&out);
    assert_eq!(updated["steps"][0]["action"], "updated");
    let text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(
        text.lines().filter(|l| l.trim() == "mcp_servers:").count(),
        1,
        "single mcp_servers section expected:\n{text}"
    );
    assert!(text.contains("other:"), "existing server kept:\n{text}");
    assert!(text.contains("other-server"), "{text}");
    assert!(
        !text.contains("/old/bin/trace"),
        "legacy block removed whole:\n{text}"
    );
    assert!(!text.contains("trace-mcp:"), "legacy key removed:\n{text}");
    assert!(text.contains("trace:"), "{text}");
    assert!(text.contains("timeout: 180"), "{text}");
    assert!(text.contains("connect_timeout: 120"), "{text}");
    assert!(
        text.contains("model: test"),
        "other top-level keys kept:\n{text}"
    );

    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    let row = &stdout_json(&out)["statuses"][0];
    assert_eq!(row["status"], "up_to_date");
    assert_eq!(row["configExists"], true);

    // Disconnect removes trace and leaves other servers valid under one header.
    let out = run_in(&home, &home, &["clients", "disconnect", "--json", "hermes"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let removed = stdout_json(&out);
    assert_eq!(removed["steps"][0]["action"], "removed");
    let text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(
        text.lines().filter(|l| l.trim() == "mcp_servers:").count(),
        1,
        "{text}"
    );
    assert!(text.contains("other:"), "{text}");
    assert!(!text.contains("trace:"), "{text}");
    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert_eq!(stdout_json(&out)["statuses"][0]["status"], "missing");

    // Update on a config without mcp_servers creates one section at EOF.
    fs::write(&config_path, "model: solo\n").unwrap();
    let out = run_in(&home, &home, &["clients", "update", "--json", "hermes"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(
        text.lines().filter(|l| l.trim() == "mcp_servers:").count(),
        1,
        "{text}"
    );
    assert!(text.contains("trace:"), "{text}");
    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert_eq!(stdout_json(&out)["statuses"][0]["status"], "up_to_date");

    // Flow-style mcp_servers mapping is merged, not replaced.
    fs::write(
        &config_path,
        "model: flow\nmcp_servers: {other: {command: \"other-server\", args: [x]}}\n",
    )
    .unwrap();
    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert_eq!(stdout_json(&out)["statuses"][0]["status"], "missing");
    let out = run_in(&home, &home, &["clients", "update", "--json", "hermes"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let text = fs::read_to_string(&config_path).unwrap();
    assert_eq!(
        text.lines()
            .filter(|l| l.trim_start().starts_with("mcp_servers:"))
            .count(),
        1,
        "single mcp_servers key expected:\n{text}"
    );
    assert!(text.contains("model: flow"), "{text}");
    assert!(
        text.contains("other-server"),
        "existing flow servers kept:\n{text}"
    );
    assert!(text.contains("trace:"), "flow trace entry added:\n{text}");
    assert!(text.contains("args: [\"serve\"]"), "{text}");
    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert_eq!(
        stdout_json(&out)["statuses"][0]["status"],
        "up_to_date",
        "flow trace entry should be parsed for detection"
    );
    let out = run_in(&home, &home, &["clients", "disconnect", "--json", "hermes"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let removed = stdout_json(&out);
    assert_eq!(removed["steps"][0]["action"], "removed");
    let text = fs::read_to_string(&config_path).unwrap();
    assert!(
        text.contains("other-server"),
        "flow other server kept:\n{text}"
    );
    assert!(
        !text.contains("trace:"),
        "flow trace entry removed:\n{text}"
    );
    assert_eq!(
        text.lines()
            .filter(|l| l.trim_start().starts_with("mcp_servers:"))
            .count(),
        1,
        "{text}"
    );
    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert_eq!(stdout_json(&out)["statuses"][0]["status"], "missing");

    // Empty flow mapping ({}) can be safely upgraded to block style.
    fs::write(&config_path, "model: empty\nmcp_servers: {}\n").unwrap();
    let out = run_in(&home, &home, &["clients", "update", "--json", "hermes"]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let text = fs::read_to_string(&config_path).unwrap();
    assert!(text.contains("mcp_servers:\n  trace:"), "{text}");
    let out = run_in(
        &home,
        &home,
        &["clients", "status", "--json", "--client", "hermes"],
    );
    assert_eq!(stdout_json(&out)["statuses"][0]["status"], "up_to_date");

    // Unparseable inline value is refused without touching the file.
    let bad = "model: bad\nmcp_servers: {other: {command: x}\n";
    fs::write(&config_path, bad).unwrap();
    let out = run_in(&home, &home, &["clients", "update", "--json", "hermes"]);
    assert_eq!(out.status.code(), Some(1));
    let steps = stdout_json(&out)["steps"].as_array().unwrap().clone();
    assert_eq!(steps[0]["action"], "skipped");
    assert!(steps[0]["detail"].as_str().unwrap().starts_with("Error:"));
    assert_eq!(fs::read_to_string(&config_path).unwrap(), bad);
}

fn free_loopback_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().unwrap().port()
}

fn wait_health(port: u16, child: &mut Child) -> Result<(), String> {
    use std::io::{Read, Write};
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "serve-http exited before becoming healthy: {status}"
            ));
        }
        if let Ok(mut stream) = std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_millis(200),
        ) {
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(500)));
            let _ = stream
                .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
            let mut body = String::new();
            let _ = stream.read_to_string(&mut body);
            if body.contains("\"status\":\"ok\"") || body.contains("\"status\": \"ok\"") {
                return Ok(());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    Err("timed out waiting for /health status ok".to_string())
}

#[test]
fn daemon_lifecycle_status_logs_and_serve_http_breadcrumbs() {
    let tmp = TempDir::new("daemon-parity");
    let home = make_home(&tmp);
    let state = home.join(".trace");
    fs::create_dir_all(&state).unwrap();

    let log_path = state.join("daemon.log");
    let mut attempt = 0;
    let (port, mut child, pid) = loop {
        attempt += 1;
        let port = free_loopback_port();
        let log_file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .unwrap();
        let mut cmd = Command::new(trace_bin());
        cmd.args(["serve-http", "--port", &port.to_string()])
            .env_remove("TRACE_MCP_DATA_DIR")
            .env_remove("TRACE_MCP_HOME")
            .env_remove("TRACE_HOME")
            .env_remove("CI")
            .env_remove("TRACE_MCP_TELEMETRY")
            .env("HOME", &home)
            .current_dir(&home)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(log_file.try_clone().unwrap()))
            .stderr(std::process::Stdio::from(log_file));
        let mut child = cmd.spawn().expect("spawn serve-http");
        let pid = child.id();
        match wait_health(port, &mut child) {
            Ok(()) => break (port, child, pid),
            Err(err) => {
                let early = child.try_wait().ok().flatten();
                // An ephemeral port reserved by free_loopback_port() can be
                // taken before the child binds; EADDRINUSE exits with code 2.
                if attempt < 3 && early.and_then(|status| status.code()) == Some(2) {
                    eprintln!("serve-http bind race on port {port} (attempt {attempt}); retrying");
                    continue;
                }
                let _ = child.kill();
                let _ = child.wait();
                let log = fs::read_to_string(&log_path).unwrap_or_default();
                panic!(
                    "serve-http did not become healthy (attempt {attempt}): {err}; status={early:?}; daemon log:\n{log}"
                );
            }
        }
    };

    // daemon.pid is registered by the serving process with an identity token.
    let pid_raw = fs::read_to_string(state.join("daemon.pid")).expect("daemon.pid written");
    let mut pid_lines = pid_raw.lines();
    assert_eq!(pid_lines.next().unwrap().trim(), pid.to_string());

    // daemon status sees the running instance.
    let out = run_in(&home, &home, &["daemon", "status", "-p", &port.to_string()]);
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    let text = stdout_text(&out);
    assert!(text.contains(&format!("Daemon is running on port {port}.")));
    assert!(text.contains(&format!("  PID: {pid}")));
    assert!(text.contains("  Version:"));

    // daemon logs finds the daemon.log held open by the serving PID (lsof /
    // /proc fd scan), not just the profile default.
    let out = run_in(
        &home,
        &home,
        &["daemon", "logs", "-p", &port.to_string(), "-n", "5"],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));

    // Graceful SIGTERM: exit 0, clean stop recorded, pid removed, breadcrumb
    // and shutdown lines in daemon.log.
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "serve-http did not exit"
        );
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    assert!(status.success(), "expected exit 0, got {status:?}");
    assert!(
        !state.join("daemon.pid").exists(),
        "daemon.pid removed on clean stop"
    );
    let log = fs::read_to_string(&log_path).unwrap();
    assert!(log.contains("Daemon shutting down"), "log: {log}");
    assert!(log.contains("Daemon shutdown complete"), "log: {log}");
    assert!(log.contains("Daemon exit (sync breadcrumb)"), "log: {log}");
    assert!(log.contains("Daemon vitals"), "log: {log}");
    let telemetry: Value =
        serde_json::from_str(&fs::read_to_string(state.join("telemetry-state.json")).unwrap())
            .unwrap();
    assert_eq!(telemetry["daemonRunning"], false);
    assert!(telemetry["daemonStarts"].as_i64().unwrap_or(0) >= 1);
}

#[test]
fn daemon_restart_is_throttled_for_live_recently_restarted_daemon() {
    let tmp = TempDir::new("daemon-throttle");
    let home = make_home(&tmp);
    let state = home.join(".trace");
    fs::create_dir_all(&state).unwrap();
    let port = free_loopback_port();

    // Legacy token-less daemon.pid naming a live process (our sleep helper).
    let mut sleeper = Command::new("sleep")
        .arg("30")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn sleep");
    fs::write(state.join("daemon.pid"), format!("{}\n", sleeper.id())).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    fs::write(
        state.join("daemon-restart.marker"),
        serde_json::to_string(
            &json!({"restartedAt": now, "iso": "2026-01-01T00:00:00.000Z", "pid": 1}),
        )
        .unwrap(),
    )
    .unwrap();

    let out = run_in(
        &home,
        &home,
        &["daemon", "restart", "-p", &port.to_string()],
    );
    assert!(out.status.success(), "stderr: {}", stderr_text(&out));
    assert!(stdout_text(&out).contains("Daemon restart was throttled"));
    assert!(
        sleeper.try_wait().unwrap().is_none(),
        "throttled restart must not kill the live daemon"
    );
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    assert!(
        !state.join("daemon-spawn.lock").exists(),
        "spawn lock released"
    );
}

#[test]
fn daemon_status_down_lists_launchd_post_mortems_and_stall_alerts() {
    let tmp = TempDir::new("daemon-down");
    let home = make_home(&tmp);
    let state = home.join(".trace");
    fs::create_dir_all(state.join("index")).unwrap();
    fs::write(
        state.join("index/stall-alerts.jsonl"),
        format!(
            "{}\n",
            json!({"time":"2026-01-01T00:00:00.000Z","pid":42,"kind":"fatal","stallMs":180000})
        ),
    )
    .unwrap();
    let port = free_loopback_port();
    let out = run_in(&home, &home, &["daemon", "status", "-p", &port.to_string()]);
    assert_eq!(out.status.code(), Some(1));
    let text = stdout_text(&out);
    assert!(text.contains(&format!("Daemon is not reachable on port {port}.")));
    if cfg!(target_os = "macos") {
        assert!(text.contains("  launchd plist:"));
        assert!(text.contains("  Plist path:"));
        assert!(text.contains("  Stall watchdog: previous run SIGKILLed after a hard stall"));
    }
    assert!(text.contains("  Auto-spawn: enabled"));
}
