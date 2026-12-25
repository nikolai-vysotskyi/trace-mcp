// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for missing-root auto-pruning: startup, project-list
//! requests, unmounted-volume preservation, and the config kill switch.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use common::*;
use trace_daemon::registry::db_path_for;

fn read_registry(data_dir: &Path) -> Value {
    let raw = fs::read_to_string(data_dir.join("registry.json")).expect("registry.json");
    serde_json::from_str(&raw).expect("valid registry json")
}

fn seed_db_files(db: &Path) {
    fs::create_dir_all(db.parent().unwrap()).unwrap();
    fs::write(db, b"fake-db").unwrap();
    fs::write(format!("{}-wal", db.display()), b"fake-wal").unwrap();
}

#[test]
fn startup_prunes_missing_root_and_removes_registry_and_index_files() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |data_dir, root, base| {
            let missing = base.join("gone-container").join("nested").join("project");
            write_registry(data_dir, &[root, missing.as_path()]);
            let db = db_path_for(data_dir, missing.to_string_lossy().as_ref());
            seed_db_files(&db);
        },
    );
    daemon.wait_startup();

    let missing = daemon
        .base
        .join("gone-container")
        .join("nested")
        .join("project");
    let missing_str = missing.to_string_lossy().into_owned();
    let db = db_path_for(&daemon.data_dir, &missing_str);

    let registry = read_registry(&daemon.data_dir);
    assert!(
        registry["projects"].get(&missing_str).is_none(),
        "missing root must be removed from registry.json"
    );
    assert!(
        registry["projects"].get(daemon.root_str()).is_some(),
        "existing root must stay registered"
    );
    assert!(!db.exists(), "index DB must be deleted");
    assert!(
        !PathBuf::from(format!("{}-wal", db.display())).exists(),
        "index DB -wal must be deleted"
    );
    assert!(
        daemon.root.is_dir(),
        "project folder itself must be untouched"
    );

    let list = daemon.request("GET", "/api/projects", &[], None).json();
    let roots: Vec<&str> = list["projects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["root"].as_str())
        .collect();
    assert!(!roots.contains(&missing_str.as_str()));
    assert!(roots.contains(&daemon.root_str().as_str()));
}

#[test]
fn list_projects_prunes_root_deleted_while_running() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.watch_enabled = false;
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |data_dir, root, _base| write_registry(data_dir, &[root]),
    );
    daemon.wait_startup();
    let root = daemon.root_str();
    daemon.wait_project_ready(&root);

    fs::remove_dir_all(&daemon.root).unwrap();
    assert!(!daemon.root.exists());

    let resp = daemon.request("GET", "/api/projects", &[], None);
    assert_eq!(resp.status, 200);
    let body = resp.json();
    let roots: Vec<&str> = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["root"].as_str())
        .collect();
    assert!(!roots.contains(&root.as_str()));

    let registry = read_registry(&daemon.data_dir);
    assert!(registry["projects"].get(&root).is_none());
}

#[test]
fn unmounted_volume_root_is_preserved() {
    let volume = format!(
        "/Volumes/trace-mcp-unmounted-test-{}-{}",
        std::process::id(),
        trace_daemon::now_ms()
    );
    if Path::new(&volume).exists() {
        return; // a real volume by that name on this machine — cannot simulate
    }
    let missing = format!("{volume}/project");
    let missing_for_seed = missing.clone();
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        move |data_dir, root, _base| {
            let missing_path = PathBuf::from(&missing_for_seed);
            write_registry(data_dir, &[root, missing_path.as_path()]);
        },
    );
    daemon.wait_startup();
    let _ = daemon.request("GET", "/api/projects", &[], None);

    let registry = read_registry(&daemon.data_dir);
    assert!(
        registry["projects"].get(&missing).is_some(),
        "unmounted /Volumes root must be preserved"
    );
    assert!(registry["projects"].get(daemon.root_str()).is_some());
}

#[test]
fn config_disable_keeps_missing_root_registered() {
    let daemon = RunningDaemon::start_with(
        |cfg| {
            cfg.vitals_interval = Duration::ZERO;
            cfg.heap_guard_interval = Duration::ZERO;
        },
        |data_dir, root, base| {
            let missing = base.join("gone-disabled");
            write_registry(data_dir, &[root, missing.as_path()]);
            fs::write(
                data_dir.join(".config.json"),
                r#"{"prune_missing_projects": false}"#,
            )
            .unwrap();
            let db = db_path_for(data_dir, missing.to_string_lossy().as_ref());
            seed_db_files(&db);
        },
    );
    daemon.wait_startup();
    let _ = daemon.request("GET", "/api/projects", &[], None);

    let missing = daemon.base.join("gone-disabled");
    let missing_str = missing.to_string_lossy().into_owned();
    let db = db_path_for(&daemon.data_dir, &missing_str);
    let registry = read_registry(&daemon.data_dir);
    assert!(
        registry["projects"].get(&missing_str).is_some(),
        "prune_missing_projects: false must preserve the missing row"
    );
    assert!(
        db.exists(),
        "index DB must be left in place when pruning is disabled"
    );
}
