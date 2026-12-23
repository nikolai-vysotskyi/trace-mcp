// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end differential check of the Rust `trace serve-http` daemon against
//! the TypeScript REST/SSE goldens captured by
//! `scripts/capture-daemon-rest-contracts.ts`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use trace_conformance::daemon_diff::{execute_daemon_rest, DaemonRestOptions, RouteOutcome};
use trace_conformance::paths::{resolve_rust_bin, TempDir};

fn rust_bin() -> PathBuf {
    resolve_rust_bin(None).expect("locate/build trace binary")
}

fn outcome<'a>(routes: &'a [RouteOutcome], id: &str) -> &'a RouteOutcome {
    routes
        .iter()
        .find(|route| route.id == id)
        .unwrap_or_else(|| panic!("missing route outcome {id}"))
}

/// Write a tiny self-contained golden set: one `core` family with `entries`,
/// each `(id, request, expect)` already expressed as manifest-format values.
fn write_synthetic_goldens(dir: &Path, entries: Vec<(&str, Value, Value)>) {
    let requests: Vec<Value> = entries
        .iter()
        .map(|(id, request, expect)| {
            json!({
                "id": id,
                "family": "core",
                "route": format!(
                    "{} {}",
                    request["method"].as_str().unwrap_or("GET"),
                    request["path"].as_str().unwrap_or("/")
                ),
                "request": request,
                "expect": expect,
            })
        })
        .collect();
    let sequence: Vec<Value> = entries
        .iter()
        .enumerate()
        .map(|(index, (id, _, _))| {
            json!({
                "index": index,
                "id": id,
                "family": "core",
                "file": "core.json",
            })
        })
        .collect();
    let manifest = json!({
        "schema": "trace-mcp.daemon-rest-capture.v1",
        "families": [{"family": "core", "file": "core.json", "count": entries.len()}],
        "sequence": sequence,
        "seed": {"files": [], "databases": [], "activity": {}},
    });
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let family = json!({"schema": "trace-mcp.daemon-rest-family.v1", "family": "core", "requests": requests});
    fs::write(
        dir.join("core.json"),
        serde_json::to_string_pretty(&family).unwrap(),
    )
    .unwrap();
}

#[test]
fn daemon_rest_contract_gate_passes_on_committed_goldens() {
    let options = DaemonRestOptions::defaults(rust_bin());
    let report = execute_daemon_rest(&options).expect("daemon REST differential should run");

    assert!(
        report.gate.passed,
        "daemon REST gate failed: {:?}",
        report.gate.failures
    );
    assert!(report.gate.failures.is_empty());
    assert_eq!(report.counts.total, 81);
    assert_eq!(report.counts.failed, 0, "no implemented route may diverge");
    assert_eq!(report.routes.len(), 81);
    assert_eq!(
        report.counts.matched
            + report.counts.expected_missing
            + report.counts.expected_gap
            + report.counts.failed,
        81
    );
    for route in &report.routes {
        assert!(
            matches!(
                route.status.as_str(),
                "matched" | "expected_missing" | "expected_gap" | "failed"
            ),
            "{}: unknown status {}",
            route.id,
            route.status
        );
    }

    // Implemented routes match the TS goldens.
    for id in [
        "core.options.preflight",
        "core.health",
        "core.projects.list.initial",
        "core.mcp.get.probe",
        "core.mcp.post.probe",
        "core.mcp.delete.probe",
        "core.clients.create",
        "core.clients.list.after_create",
        "core.clients.update",
        "core.clients.list.after_update",
        "core.clients.delete",
        "core.clients.list.after_delete",
        "core.projects.add.second",
        "core.projects.list.two",
        "core.projects.list.after_remove",
        "core.reindex_file.queued",
        "core.reindex.started",
        // Projects extras: journal reads, services PATCH, subprojects validation.
        "journal.snapshot.recent",
        "journal.stats.fixed_window",
        "services.update.group",
        "subprojects.add.validation",
        // Project analysis routes at golden parity.
        "graph.default",
        "graph.project_merged",
        "graph.html.dark",
        "smells.list",
        "security.scan",
        "coverage.gaps",
        "files.list.by_symbols",
    ] {
        let route = outcome(&report.routes, id);
        assert_eq!(route.status, "matched", "{id}: {:?}", route.reasons);
    }

    // Routes the Rust daemon does not implement yet are classified as
    // expected-missing gaps, never failures — including TS routes whose own
    // golden is a 404 (benchmark export, subproject removal, ...)
    // and routes whose TS golden is a validation error. As routes land in
    // Rust their entries may move from expected_missing to matched/expected_gap;
    // golden statuses stay fixed.
    assert!(report.counts.matched >= 30);
    assert!(report.counts.expected_gap <= 12);
    for (id, golden_status) in [
        ("config.settings.get", 200),
        ("stats.reindex.summary", 200),
        ("project-stats.summary", 200),
        ("graph.default", 200),
        ("worktree.delta.main_checkout", 200),
        ("journal.snapshot.recent", 200),
        ("memory.decisions.list", 200),
        ("ask.sessions.list.initial", 200),
        ("benchmark.arms", 200),
        ("benchmark.export.missing", 404),
        ("ask.ask.validation_no_messages", 400),
        ("subprojects.remove.missing", 404),
        ("config.settings.put.noop", 200),
    ] {
        let route = outcome(&report.routes, id);
        assert_eq!(route.golden_status, golden_status, "{id}");
        assert!(
            matches!(
                route.status.as_str(),
                "matched" | "expected_missing" | "expected_gap"
            ),
            "{id}: {:?}",
            route.reasons
        );
        if route.status == "expected_missing" {
            assert_eq!(route.rust_status, Some(404), "{id}");
        }
    }

    // Implemented routes may diverge from the TS contract only in the
    // documented post-MVP fields, recorded as expected-gap rather than hidden.
    // Once a route reaches full parity it becomes `matched`.
    let events = outcome(&report.routes, "core.events.initial_snapshot");
    match events.status.as_str() {
        "expected_gap" => {
            assert!(events
                .diffs
                .iter()
                .all(|diff| diff.path.starts_with("/0/progress")));
            assert!(
                events
                    .gap_note
                    .as_deref()
                    .unwrap_or_default()
                    .contains("progress"),
                "{:?}",
                events.gap_note
            );
        }
        "matched" => {}
        other => panic!("unexpected core.events.initial_snapshot status {other}"),
    }

    let delete_project = outcome(&report.routes, "core.projects.remove.second");
    match delete_project.status.as_str() {
        "expected_gap" => {
            assert!(delete_project
                .diffs
                .iter()
                .all(|diff| diff.path.starts_with("/deletedFiles")
                    || diff.path.starts_with("/topology")
                    || diff.path.starts_with("/decisions")));
        }
        "matched" => {}
        other => panic!("unexpected core.projects.remove.second status {other}"),
    }

    // /debug/memory stays at golden parity on RSS/heap/caches; the Rust
    // daemon's additive `process.footprint` diagnostic is the documented gap.
    // (needs the SSE teardown wait so sseConnections is 0).
    let memory = outcome(&report.routes, "debug.memory");
    match memory.status.as_str() {
        "expected_gap" => {
            assert!(memory
                .diffs
                .iter()
                .all(|diff| diff.path == "/process/footprint"));
            assert!(
                memory
                    .gap_note
                    .as_deref()
                    .unwrap_or_default()
                    .contains("footprint"),
                "{:?}",
                memory.gap_note
            );
        }
        "matched" => {}
        other => panic!(
            "unexpected debug.memory status {other}: {:?}",
            memory.reasons
        ),
    }

    // Projects extras topology gap: Rust reads topology.db but does not create
    // the TS per-project subproject/monolith-service rows on project add, so
    // GET /api/projects/subprojects lists empty lists until a write creates
    // them, and DELETE answers the missing-store 404. Allowed diffs are the
    // repos/services lists and the error text; once store initialization lands
    // these become `matched`.
    for id in [
        "subprojects.list.initial",
        "subprojects.list.after_store_init",
    ] {
        let route = outcome(&report.routes, id);
        match route.status.as_str() {
            "expected_gap" => {
                assert!(
                    route
                        .diffs
                        .iter()
                        .all(|diff| diff.path.starts_with("/repos")
                            || diff.path.starts_with("/services")),
                    "{id}: {:?}",
                    route.diffs
                );
                assert!(
                    route
                        .gap_note
                        .as_deref()
                        .unwrap_or_default()
                        .contains("topology"),
                    "{id}: {:?}",
                    route.gap_note
                );
            }
            "matched" => {}
            other => panic!("unexpected {id} status {other}: {:?}", route.reasons),
        }
    }

    let delete_subproject = outcome(&report.routes, "subprojects.remove.missing");
    match delete_subproject.status.as_str() {
        "expected_gap" => {
            assert!(delete_subproject
                .diffs
                .iter()
                .all(|diff| diff.path.starts_with("/error")));
        }
        "matched" => {}
        other => panic!("unexpected subprojects.remove.missing status {other}"),
    }

    // Goldens/seed are machine independent: no temp workspace path may leak
    // into the report. `TempDir::new("daemon-rest")` builds
    // `trace-conformance-{pid}-daemon-rest-{counter}-{nanos}` directly under
    // the OS temp dir, so assert on that real absolute prefix and its generic
    // stem (a vacuous pattern would silently pass). Do not assert on the bare
    // temp root: `goldens_dir`/`rust_bin` legitimately derive from the
    // checkout and target dirs, which may themselves live under the temp dir.
    let report_json = serde_json::to_string(&report).unwrap();
    let workspace_dir_prefix = std::env::temp_dir()
        .join(format!(
            "trace-conformance-{}-daemon-rest-",
            std::process::id()
        ))
        .to_string_lossy()
        .into_owned();
    assert!(
        !report_json.contains(&workspace_dir_prefix),
        "temp workspace path leaked into the report: {workspace_dir_prefix}*"
    );
    assert!(
        !report_json.contains("trace-conformance-"),
        "trace-conformance temp path leaked into the report"
    );
}

#[test]
fn synthetic_goldens_match_missing_and_fail_as_documented() {
    let goldens = TempDir::new("daemon-rest-synth").unwrap();
    write_synthetic_goldens(
        goldens.path(),
        vec![
            (
                "synth.clients.empty",
                json!({"method": "GET", "path": "/api/clients"}),
                json!({
                    "status": 200,
                    "contentType": "application/json",
                    "json": {"clients": []},
                }),
            ),
            (
                "synth.dashboard_history.missing",
                json!({"method": "GET", "path": "/api/dashboard/history"}),
                json!({
                    "status": 200,
                    "contentType": "application/json",
                    "json": {"anything": true},
                }),
            ),
            (
                "synth.clients.mismatch",
                json!({
                    "method": "POST",
                    "path": "/api/clients",
                    "headers": {"Content-Type": "application/json"},
                    "body": {"id": "synth", "project": "{{PROJECT_ROOT}}"},
                }),
                json!({
                    "status": 201,
                    "contentType": "application/json",
                    "json": {"status": "registered-typo"},
                }),
            ),
        ],
    );

    let mut options = DaemonRestOptions::defaults(rust_bin());
    options.goldens_dir = goldens.path().to_path_buf();
    let report = execute_daemon_rest(&options).expect("synthetic differential should run");

    assert!(!report.gate.passed, "implemented-route mismatch must fail");
    assert_eq!(report.counts.total, 3);
    assert_eq!(report.counts.matched, 1);
    assert_eq!(report.counts.expected_missing, 1);
    assert_eq!(report.counts.failed, 1);

    let mismatched = outcome(&report.routes, "synth.clients.mismatch");
    assert_eq!(mismatched.status, "failed");
    assert!(!mismatched.diffs.is_empty());

    let missing = outcome(&report.routes, "synth.dashboard_history.missing");
    assert_eq!(missing.status, "expected_missing");
    assert_eq!(missing.rust_status, Some(404));

    assert_eq!(report.gate.failures.len(), 1);
    assert!(
        report.gate.failures[0].contains("synth.clients.mismatch"),
        "{:?}",
        report.gate.failures
    );
}

#[test]
fn fail_on_gaps_fails_only_when_gaps_remain() {
    let goldens = TempDir::new("daemon-rest-gaps").unwrap();
    write_synthetic_goldens(
        goldens.path(),
        vec![(
            "synth.dashboard_history.missing",
            json!({"method": "GET", "path": "/api/dashboard/history"}),
            json!({
                "status": 200,
                "contentType": "application/json",
                "json": {"anything": true},
            }),
        )],
    );

    let mut options = DaemonRestOptions::defaults(rust_bin());
    options.goldens_dir = goldens.path().to_path_buf();
    let report = execute_daemon_rest(&options).expect("run without fail_on_gaps");
    assert!(report.gate.passed, "gaps do not fail by default");
    assert_eq!(report.counts.expected_missing, 1);

    options.fail_on_gaps = true;
    let report = execute_daemon_rest(&options).expect("run with fail_on_gaps");
    assert!(!report.gate.passed, "fail_on_gaps must fail on known gaps");
    assert!(report.gate.fail_on_gaps);
    assert!(
        report
            .gate
            .failures
            .iter()
            .any(|failure| failure.contains("--fail-on-gaps")),
        "{:?}",
        report.gate.failures
    );
    assert_eq!(report.counts.failed, 0);
}
