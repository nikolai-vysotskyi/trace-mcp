// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for root quarantine:
//! (a) temp trees are rejected on register and MCP auto-discovery,
//! (b) roots over `security.max_files` are quarantined without indexing or
//!     watcher retries,
//! (c) roots resident at a heap-pressure restart are skipped on the next
//!     startup until explicit reindex/add or a normal restart.

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

use trace_daemon::{Daemon, DaemonConfig};
use trace_testkit::TempDir;

mod common;
use common::{daemon_token, project_query, request, wait_until, write_registry};

fn http_json(
    addr: SocketAddr,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> common::TestResponse {
    let raw = body.map(|value| serde_json::to_vec(value).expect("serialize body"));
    let headers: Vec<(&str, &str)> = if body.is_some() {
        vec![("Content-Type", "application/json")]
    } else {
        Vec::new()
    };
    request(addr, method, target, &headers, raw.as_deref())
}

/// State-changing `/api/*` call carrying the token written in `data_dir`.
fn http_json_auth(
    addr: SocketAddr,
    data_dir: &Path,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> common::TestResponse {
    let raw = body.map(|value| serde_json::to_vec(value).expect("serialize body"));
    let token = daemon_token(data_dir);
    let mut headers: Vec<(&str, &str)> = vec![("X-Trace-Token", token.as_str())];
    if body.is_some() {
        headers.push(("Content-Type", "application/json"));
    }
    request(addr, method, target, &headers, raw.as_deref())
}

fn config_for(data_dir: &Path, allow_test_roots: bool) -> DaemonConfig {
    let mut cfg = DaemonConfig::new(data_dir);
    cfg.port = 0;
    cfg.add_cwd_project = false;
    cfg.allow_test_roots = allow_test_roots;
    cfg.status_sentinels = false;
    cfg.idle_exit_timeout = Duration::ZERO;
    cfg.idle_sweep_interval = Duration::ZERO;
    cfg.vitals_interval = Duration::ZERO;
    cfg.heap_guard_interval = Duration::ZERO;
    cfg.maintenance_tick = Duration::from_millis(15);
    cfg.watch_debounce_ms = 20;
    cfg.watch_poll_interval_ms = 20;
    cfg
}

fn wait_health_ok(addr: SocketAddr) {
    wait_until(Duration::from_secs(8), || {
        http_json(addr, "GET", "/health", None).json()["status"] == "ok"
    });
}

fn project_entry(addr: SocketAddr, root: &str) -> Option<Value> {
    let list = http_json(addr, "GET", "/api/projects", None).json();
    list["projects"].as_array().and_then(|projects| {
        projects
            .iter()
            .find(|project| project["root"] == root)
            .cloned()
    })
}

fn wait_project_status(addr: SocketAddr, root: &str, status: &str) -> Value {
    let mut found = Value::Null;
    wait_until(Duration::from_secs(10), || {
        if let Some(entry) = project_entry(addr, root) {
            if entry["status"] == status {
                found = entry;
                return true;
            }
        }
        false
    });
    found
}

fn quarantine_json(data_dir: &Path) -> Value {
    let raw = fs::read_to_string(data_dir.join("quarantine.json")).expect("quarantine.json");
    serde_json::from_str(&raw).expect("quarantine json")
}

fn db_path_for(data_dir: &Path, root: &str) -> PathBuf {
    trace_daemon::registry::db_path_for(data_dir, root)
}

/// Pin an explicit `security.max_files` in `.config.json` so quarantine tests
/// stay small and fast now that the advisory default is 100k / hard cap 1M.
fn write_max_files_config(data_dir: &Path, max_files: usize) {
    fs::create_dir_all(data_dir).unwrap();
    let doc = json!({ "security": { "max_files": max_files } });
    fs::write(
        data_dir.join(".config.json"),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
}

#[test]
fn temp_roots_are_rejected_on_register_and_auto_project_load() {
    let tmp = TempDir::from_fixture("quarantine-temp", "daemon/repo");
    let base = tmp.db_path().parent().expect("temp base").to_path_buf();
    let root = tmp.path().to_path_buf();
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");

    let mut cfg = config_for(&data_dir, false);
    cfg.watch_enabled = false;
    let daemon = Daemon::start(cfg).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);

    // Explicit register via REST is refused.
    let resp = http_json_auth(
        addr,
        &data_dir,
        "POST",
        "/api/projects",
        Some(&json!({ "root": root_str })),
    );
    assert_eq!(resp.status, 400, "{}", resp.text());
    assert!(
        resp.json()["error"]
            .as_str()
            .unwrap()
            .contains("system directory"),
        "{}",
        resp.text()
    );
    assert!(!data_dir.join("registry.json").exists());

    // MCP auto-discovery hint naming the temp root is ignored and auto-add is
    // never reached.
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "temp-root-client", "version": "0.1.0" },
            "_meta": { "traceMcp/projectRoot": root_str },
        }
    });
    let resp = http_json(addr, "POST", "/mcp", Some(&body));
    assert_eq!(resp.status, 404, "{}", resp.text());
    let error = resp.json();
    assert_eq!(error["error"]["code"], -32002);
    assert_eq!(error["error"]["data"]["reason"], "dangerous_root");
    assert_eq!(error["error"]["data"]["projectRoot"], root_str);
    assert!(!data_dir.join("registry.json").exists());

    // A temp root already present in an existing registry is never auto-loaded
    // by bootstrap.
    let data_dir2 = base.join("data-seeded");
    write_registry(&data_dir2, &[root.as_path()]);
    let mut cfg2 = config_for(&data_dir2, false);
    cfg2.watch_enabled = false;
    let daemon2 = Daemon::start(cfg2).expect("start seeded daemon");
    let addr2 = daemon2.local_addr();
    wait_health_ok(addr2);
    let entry = project_entry(addr2, &root_str).expect("seeded entry listed");
    assert_eq!(entry["resident"], false, "{entry}");
    assert_eq!(entry["status"], "error", "{entry}");
    assert!(
        entry["error"].as_str().unwrap().contains("dangerous"),
        "{entry}"
    );
    assert!(
        !data_dir2.join("quarantine.json").exists(),
        "dangerous roots are skipped by the guard, not loaded"
    );
    daemon2.shutdown("test-cleanup");
    daemon.shutdown("test-cleanup");
}

#[test]
fn oversized_root_is_quarantined_without_persisting_registration_or_config() {
    let tmp = TempDir::new("quarantine-oversized");
    let base = tmp.root().to_path_buf();
    let root = base.join("huge");
    fs::create_dir_all(&root).unwrap();
    // 60 files exceeds the explicit security.max_files (50).
    for index in 0..60 {
        fs::write(root.join(format!("f{index:05}.txt")), b"").unwrap();
    }
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");
    write_max_files_config(&data_dir, 50);
    let db_path = db_path_for(&data_dir, &root_str);

    let cfg = config_for(&data_dir, true);
    let daemon = Daemon::start(cfg).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);

    let added = http_json_auth(
        addr,
        &data_dir,
        "POST",
        "/api/projects",
        Some(&json!({ "root": root_str })),
    );
    assert_eq!(added.status, 422, "{}", added.text());
    assert!(
        added.text().contains("max_files"),
        "error must name the breached limit: {}",
        added.text()
    );

    // Deterministically quarantined BEFORE any persisted registration/config.
    let quarantine = quarantine_json(&data_dir);
    assert_eq!(
        quarantine["entries"][&root_str]["reason"], "oversized",
        "{quarantine}"
    );
    assert!(quarantine["entries"][&root_str]["message"]
        .as_str()
        .unwrap()
        .contains("max_files"));
    assert!(!db_path.exists(), "oversized root must not be half-indexed");
    assert!(
        project_entry(addr, &root_str).is_none(),
        "oversized add must not write a registry entry"
    );
    let registry_text = fs::read_to_string(data_dir.join("registry.json")).unwrap_or_default();
    assert!(
        !registry_text.contains(&root_str),
        "registry.json must not mention the rejected root: {registry_text}"
    );
    let config_text = fs::read_to_string(data_dir.join(".config.json")).unwrap_or_default();
    assert!(
        !config_text.contains(&root_str),
        ".config.json must not gain a section for the rejected root: {config_text}"
    );
    fs::write(root.join("later.txt"), b"").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !db_path.exists(),
        "quarantined root must not start a watcher"
    );
    daemon.shutdown("test-restart");
    drop(daemon);

    // Restart: nothing was registered, so the root is not restored, loaded or
    // retried; the persisted quarantine remains until an explicit add.
    let daemon2 = Daemon::start(config_for(&data_dir, true)).expect("restart daemon");
    let addr2 = daemon2.local_addr();
    wait_health_ok(addr2);
    assert!(
        project_entry(addr2, &root_str).is_none(),
        "rejected oversized root must not come back on restart"
    );
    assert_eq!(
        quarantine_json(&data_dir)["entries"][&root_str]["reason"],
        "oversized"
    );
    assert!(!db_path.exists());

    // Fixing the tree and explicitly re-adding clears the quarantine and indexes.
    fs::remove_dir_all(&root).unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("package.json"), "{}").unwrap();
    fs::write(root.join("index.ts"), "export const ok = 1;\n").unwrap();
    let readded = http_json_auth(
        addr2,
        &data_dir,
        "POST",
        "/api/projects",
        Some(&json!({ "root": root_str })),
    );
    assert_eq!(readded.status, 201, "{}", readded.text());
    let ready = wait_project_status(addr2, &root_str, "ready");
    assert_eq!(ready["resident"], true, "{ready}");
    assert!(db_path.exists());
    assert!(
        quarantine_json(&data_dir)["entries"]
            .as_object()
            .unwrap()
            .is_empty(),
        "explicit add must clear the oversized quarantine"
    );
    daemon2.shutdown("test-cleanup");
}

#[test]
fn registered_oversized_root_is_quarantined_on_boot_without_db() {
    // A root already in registry.json from before the preflight existed must
    // still be quarantined on load instead of half-indexed.
    let tmp = TempDir::new("quarantine-oversized-registered");
    let base = tmp.root().to_path_buf();
    let root = base.join("huge");
    fs::create_dir_all(&root).unwrap();
    for index in 0..60 {
        fs::write(root.join(format!("f{index:05}.txt")), b"").unwrap();
    }
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");
    write_max_files_config(&data_dir, 50);
    let db_path = db_path_for(&data_dir, &root_str);
    write_registry(&data_dir, &[root.as_path()]);

    let daemon = Daemon::start(config_for(&data_dir, true)).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);
    let entry = wait_project_status(addr, &root_str, "error");
    assert!(
        entry["error"].as_str().unwrap().contains("max_files"),
        "{entry}"
    );
    assert_eq!(
        quarantine_json(&data_dir)["entries"][&root_str]["reason"],
        "oversized"
    );
    assert!(
        !db_path.exists(),
        "preflight must stop before opening the DB"
    );
    daemon.shutdown("test-cleanup");
}

#[test]
fn raise_limit_recovers_registered_quarantined_project() {
    let tmp = TempDir::new("quarantine-raise-limit");
    let base = tmp.root().to_path_buf();
    let root = base.join("big");
    fs::create_dir_all(&root).unwrap();
    for index in 0..60 {
        fs::write(root.join(format!("f{index:05}.txt")), b"x").unwrap();
    }
    // A project-local override wins over the global section; raise-limit must
    // update it too or the quarantine would immediately come back.
    fs::write(
        root.join(".trace.json"),
        json!({ "security": { "max_files": 50 } }).to_string(),
    )
    .unwrap();
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");
    write_registry(&data_dir, &[root.as_path()]);

    let daemon = Daemon::start(config_for(&data_dir, true)).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);

    let quarantined = wait_project_status(addr, &root_str, "error");
    assert!(
        quarantined["error"].as_str().unwrap().contains("max_files"),
        "{quarantined}"
    );
    assert_eq!(
        quarantine_json(&data_dir)["entries"][&root_str]["reason"],
        "oversized"
    );

    let target = project_query("/api/projects/raise-limit", &root_str);
    let raised = http_json_auth(addr, &data_dir, "POST", &target, None);
    assert_eq!(raised.status, 202, "{}", raised.text());
    let body = raised.json();
    assert_eq!(body["status"], "reindex_started", "{body}");
    assert_eq!(body["limits"]["max_files"], 100_000, "{body}");

    let mut ready = Value::Null;
    wait_until(Duration::from_secs(10), || {
        if let Some(entry) = project_entry(addr, &root_str) {
            if entry["status"] == "ready" && entry["resident"] == true {
                ready = entry;
                return true;
            }
        }
        false
    });
    assert_eq!(ready["resident"], true, "{ready}");
    assert!(ready.get("error").is_none(), "{ready}");

    let local: Value = serde_json::from_str(
        &fs::read_to_string(root.join(".trace.json")).expect("local .trace.json"),
    )
    .expect("local json");
    assert_eq!(local["security"]["max_files"], 100_000, "{local}");
    assert!(
        local["security"].get("max_total_bytes").is_none(),
        "unbreached byte cap must stay unset: {local}"
    );
    let global: Value = trace_config::jsonc::parse_value(
        &fs::read_to_string(data_dir.join(".config.json")).expect("global config"),
    )
    .expect("global jsonc");
    assert_eq!(
        global["projects"][&root_str]["security"]["max_files"], 100_000,
        "{global}"
    );
    assert!(
        quarantine_json(&data_dir)["entries"]
            .as_object()
            .unwrap()
            .is_empty(),
        "raise-limit must clear the quarantine"
    );
    daemon.shutdown("test-cleanup");
}

#[test]
fn raise_limit_keeps_explicit_per_project_limit_for_project_under_home() {
    let tmp = TempDir::new("quarantine-raise-home");
    let base = tmp.root().to_path_buf();
    let home = base.join("home");
    let data_dir = home.join(".trace");
    let root = home.join("big");
    fs::create_dir_all(&root).unwrap();
    for index in 0..60 {
        fs::write(root.join(format!("f{index:05}.txt")), b"x").unwrap();
    }
    let root_str = root.to_string_lossy().into_owned();
    fs::create_dir_all(&data_dir).unwrap();
    // Reproduces the rc.11 bug: the global config lives at $HOME/.trace and
    // the project is under $HOME, so its top-level `security: {}` must not be
    // mistaken for a project-local override that clobbers the 50 max_files.
    let global = json!({
        "security": {},
        "projects": { root_str.clone(): { "security": { "max_files": 50 } } }
    });
    fs::write(
        data_dir.join(".config.json"),
        serde_json::to_string_pretty(&global).unwrap(),
    )
    .unwrap();
    write_registry(&data_dir, &[root.as_path()]);

    let mut cfg = config_for(&data_dir, true);
    cfg.home_dir = home.clone();
    let daemon = Daemon::start(cfg).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);
    let quarantined = wait_project_status(addr, &root_str, "error");
    assert!(
        quarantined["error"].as_str().unwrap().contains("max_files"),
        "{quarantined}"
    );

    let target = project_query("/api/projects/raise-limit", &root_str);
    let raised = http_json_auth(addr, &data_dir, "POST", &target, None);
    assert_eq!(raised.status, 202, "{}", raised.text());
    let body = raised.json();
    assert_eq!(
        body["limits"]["max_files"], 100_000,
        "raise-limit must raise from the explicit 50 override: {body}"
    );
    let global_after: Value = trace_config::jsonc::parse_value(
        &fs::read_to_string(data_dir.join(".config.json")).expect("global config"),
    )
    .expect("global jsonc");
    assert_eq!(
        global_after["projects"][&root_str]["security"]["max_files"], 100_000,
        "{global_after}"
    );
    assert_eq!(
        global_after["security"],
        json!({}),
        "top-level global security must stay untouched: {global_after}"
    );
    daemon.shutdown("test-cleanup");
}

#[test]
fn raise_limit_recovers_rejected_add_and_registers_it() {
    let tmp = TempDir::new("quarantine-raise-rejected");
    let base = tmp.root().to_path_buf();
    let root = base.join("big");
    fs::create_dir_all(&root).unwrap();
    for index in 0..60 {
        fs::write(root.join(format!("f{index:05}.txt")), b"x").unwrap();
    }
    fs::write(
        root.join(".trace.json"),
        json!({ "security": { "max_files": 50 } }).to_string(),
    )
    .unwrap();
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");

    let daemon = Daemon::start(config_for(&data_dir, true)).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);

    // An add attempt is rejected and quarantined without persisting a row.
    let added = http_json_auth(
        addr,
        &data_dir,
        "POST",
        "/api/projects",
        Some(&json!({ "root": root_str })),
    );
    assert_eq!(added.status, 422, "{}", added.text());
    assert!(project_entry(addr, &root_str).is_none());
    assert_eq!(
        quarantine_json(&data_dir)["entries"][&root_str]["reason"],
        "oversized"
    );

    // One-click recovery adopts the root, registers it and loads it.
    let target = project_query("/api/projects/raise-limit", &root_str);
    let raised = http_json_auth(addr, &data_dir, "POST", &target, None);
    assert_eq!(raised.status, 202, "{}", raised.text());
    assert_eq!(raised.json()["limits"]["max_files"], 100_000);

    let mut ready = Value::Null;
    wait_until(Duration::from_secs(10), || {
        if let Some(entry) = project_entry(addr, &root_str) {
            if entry["status"] == "ready" && entry["resident"] == true {
                ready = entry;
                return true;
            }
        }
        false
    });
    assert_eq!(ready["resident"], true, "{ready}");
    let registry = fs::read_to_string(data_dir.join("registry.json")).unwrap_or_default();
    assert!(
        registry.contains(&root_str),
        "raise-limit must register an adopted root: {registry}"
    );
    let local: Value = serde_json::from_str(&fs::read_to_string(root.join(".trace.json")).unwrap())
        .expect("local json");
    assert_eq!(local["security"]["max_files"], 100_000, "{local}");
    assert!(
        quarantine_json(&data_dir)["entries"]
            .as_object()
            .unwrap()
            .is_empty(),
        "raise-limit must clear the quarantine"
    );
    daemon.shutdown("test-cleanup");
}

#[test]
fn remove_while_indexing_clears_registry_config_and_db_across_restart() {
    let tmp = TempDir::from_fixture("quarantine-remove-busy", "daemon/repo");
    let base = tmp.db_path().parent().expect("temp base").to_path_buf();
    let root = tmp.path().to_path_buf();
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");
    let db_path = db_path_for(&data_dir, &root_str);

    let daemon = Daemon::start(config_for(&data_dir, true)).expect("start daemon");
    let addr = daemon.local_addr();
    wait_health_ok(addr);
    let added = http_json_auth(
        addr,
        &data_dir,
        "POST",
        "/api/projects",
        Some(&json!({ "root": root_str })),
    );
    assert_eq!(added.status, 201, "{}", added.text());
    wait_project_status(addr, &root_str, "ready");
    assert!(
        fs::read_to_string(data_dir.join(".config.json"))
            .unwrap_or_default()
            .contains(&root_str),
        "registration writes a .config.json section"
    );

    // Kick off a background reindex and remove immediately while it runs.
    let reindex_target = project_query("/api/projects/reindex", &root_str);
    let reindex = http_json_auth(addr, &data_dir, "POST", &reindex_target, None);
    assert!(
        reindex.status == 202 || reindex.status == 503,
        "unexpected reindex status {}: {}",
        reindex.status,
        reindex.text()
    );
    let removed_target = project_query("/api/projects", &root_str);
    let removed = http_json_auth(addr, &data_dir, "DELETE", &removed_target, None);
    assert_eq!(
        removed.status,
        200,
        "removal must make progress while indexing: {}",
        removed.text()
    );

    // Every persistent store forgets the root.
    assert!(
        project_entry(addr, &root_str).is_none(),
        "removed root must not be listed"
    );
    let registry_text = fs::read_to_string(data_dir.join("registry.json")).unwrap_or_default();
    assert!(
        !registry_text.contains(&root_str),
        "registry.json must not keep the removed root: {registry_text}"
    );
    let config_text = fs::read_to_string(data_dir.join(".config.json")).unwrap_or_default();
    assert!(
        !config_text.contains(&root_str),
        ".config.json must not keep the removed root section: {config_text}"
    );
    assert!(!db_path.exists(), "removal must delete the index DB");
    daemon.shutdown("test-restart");
    drop(daemon);

    let daemon2 = Daemon::start(config_for(&data_dir, true)).expect("restart daemon");
    let addr2 = daemon2.local_addr();
    wait_health_ok(addr2);
    assert!(
        project_entry(addr2, &root_str).is_none(),
        "removal must stick across restarts"
    );
    assert!(!db_path.exists(), "restart must not recreate the DB");
    daemon2.shutdown("test-cleanup");
}

#[test]
fn bootstrap_prunes_dangerous_project_config_sections() {
    let tmp = TempDir::new("quarantine-config-prune");
    let base = tmp.root().to_path_buf();
    let data_dir = base.join("data");
    fs::create_dir_all(&data_dir).unwrap();
    let temp_key = std::env::temp_dir()
        .join("trace-mcp-prune-evil")
        .to_string_lossy()
        .into_owned();
    let keep_key = "/Users/someone/real-project".to_string();
    let mut projects = serde_json::Map::new();
    projects.insert(
        temp_key.clone(),
        json!({ "root": ".", "include": [], "exclude": [] }),
    );
    projects.insert(
        keep_key.clone(),
        json!({ "root": ".", "include": [], "exclude": [] }),
    );
    let mut root_doc = serde_json::Map::new();
    root_doc.insert("projects".into(), Value::Object(projects));
    fs::write(
        data_dir.join(".config.json"),
        serde_json::to_string_pretty(&Value::Object(root_doc)).unwrap(),
    )
    .unwrap();

    // A live daemon policy (allow_test_roots=false) treats the temp key as
    // dangerous and must prune its stale section on startup while leaving
    // legitimate project sections alone.
    let daemon = Daemon::start(config_for(&data_dir, false)).expect("start daemon");
    wait_health_ok(daemon.local_addr());
    let text = fs::read_to_string(data_dir.join(".config.json")).unwrap();
    assert!(
        !text.contains(&temp_key),
        "dangerous section must be pruned on boot: {text}"
    );
    assert!(
        text.contains(&keep_key),
        "legitimate section must be preserved: {text}"
    );
    daemon.shutdown("test-cleanup");
}

#[test]
fn heap_pressure_marker_skips_root_until_explicit_reindex_or_normal_restart() {
    let tmp = TempDir::from_fixture("quarantine-heap", "daemon/repo");
    let base = tmp.db_path().parent().expect("temp base").to_path_buf();
    let root = tmp.path().to_path_buf();
    let root_str = root.to_string_lossy().into_owned();
    let data_dir = base.join("data");

    // First boot: load and index the project.
    let daemon1 = Daemon::start(config_for(&data_dir, true)).expect("start daemon1");
    let addr1 = daemon1.local_addr();
    wait_health_ok(addr1);
    let added = http_json_auth(
        addr1,
        &data_dir,
        "POST",
        "/api/projects",
        Some(&json!({ "root": root_str })),
    );
    assert_eq!(added.status, 201, "{}", added.text());
    wait_project_status(addr1, &root_str, "ready");

    // Heap-pressure restart records the resident root.
    daemon1.shutdown("heap-pressure");
    drop(daemon1);
    let quarantine = quarantine_json(&data_dir);
    assert_eq!(
        quarantine["entries"][&root_str]["reason"], "heap_pressure",
        "{quarantine}"
    );
    assert!(quarantine["entries"][&root_str]["message"]
        .as_str()
        .unwrap()
        .contains("heap-pressure"));

    // Next startup skips it: no runtime, error status, explanation surfaced.
    let daemon2 = Daemon::start(config_for(&data_dir, true)).expect("start daemon2");
    let addr2 = daemon2.local_addr();
    wait_health_ok(addr2);
    let entry2 = project_entry(addr2, &root_str).expect("registered root listed");
    assert_eq!(entry2["resident"], false, "{entry2}");
    assert_eq!(entry2["status"], "error", "{entry2}");
    assert!(
        entry2["error"].as_str().unwrap().contains("heap-pressure"),
        "{entry2}"
    );

    // A normal (non-pressure) shutdown resets the cooldown; the following boot
    // eagerly loads the root again.
    daemon2.shutdown("normal-restart");
    drop(daemon2);
    assert!(
        quarantine_json(&data_dir)["entries"]
            .as_object()
            .unwrap()
            .is_empty(),
        "normal restart must reset heap-pressure cooldowns"
    );
    let daemon3 = Daemon::start(config_for(&data_dir, true)).expect("start daemon3");
    let addr3 = daemon3.local_addr();
    wait_health_ok(addr3);
    let ready3 = wait_project_status(addr3, &root_str, "ready");
    assert_eq!(ready3["resident"], true, "{ready3}");

    // Trigger heap pressure again, then verify explicit reindex clears the
    // cooldown and loads the project on the same daemon.
    daemon3.shutdown("heap-pressure");
    drop(daemon3);
    assert_eq!(
        quarantine_json(&data_dir)["entries"][&root_str]["reason"],
        "heap_pressure"
    );
    let daemon4 = Daemon::start(config_for(&data_dir, true)).expect("start daemon4");
    let addr4 = daemon4.local_addr();
    wait_health_ok(addr4);
    let entry4 = project_entry(addr4, &root_str).expect("registered root listed");
    assert_eq!(entry4["resident"], false, "{entry4}");
    assert_eq!(entry4["status"], "error", "{entry4}");

    let reindex_target = project_query("/api/projects/reindex", &root_str);
    let response = http_json_auth(addr4, &data_dir, "POST", &reindex_target, None);
    assert!(
        response.status == 202 || response.status == 503,
        "unexpected reindex status {}: {}",
        response.status,
        response.text()
    );
    // A registered project that is not resident yet also reports `ready`
    // (TRA-1052), so wait for the resident runtime created by the explicit
    // reindex/load path rather than the first `ready` status.
    let mut ready4 = Value::Null;
    wait_until(Duration::from_secs(10), || {
        if let Some(entry) = project_entry(addr4, &root_str) {
            if entry["status"] == "ready" && entry["resident"] == true {
                ready4 = entry;
                return true;
            }
        }
        false
    });
    assert_eq!(ready4["resident"], true, "{ready4}");
    assert!(
        quarantine_json(&data_dir)["entries"]
            .as_object()
            .unwrap()
            .is_empty(),
        "explicit reindex must clear the heap-pressure cooldown"
    );
    daemon4.shutdown("test-cleanup");
}
