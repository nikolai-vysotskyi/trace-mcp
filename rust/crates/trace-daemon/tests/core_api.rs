// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for the core/config/dashboard REST surface:
//! `/api/settings` GET/PUT, `/api/stats`, `/api/savings`, `/debug/memory`,
//! `/api/dashboard/projects`, `/api/dashboard/refresh` and
//! `/api/ai/activity`, matching the TypeScript daemon wire contracts.

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use common::*;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn write_json(path: &Path, value: &Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

#[test]
fn settings_get_put_merge_null_removal_validation_and_stale_paths() {
    let stale_holder: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let stale_holder_ref = &stale_holder;
    let daemon = RunningDaemon::start_with(
        |_| {},
        move |data_dir, root, base| {
            let stale = base.join("gone-project");
            *stale_holder_ref.borrow_mut() = Some(stale.to_string_lossy().into_owned());
            write_registry(data_dir, &[root]);
            let root_str = root.to_string_lossy();
            let stale_str = stale.to_string_lossy();
            let config = format!(
                r#"{{
  // keep this comment
  "ai": {{ "enabled": false, "provider": "onnx" }},
  "watch": {{ "enabled": true, "debounceMs": 2000 }},
  "projects": {{
    "{root_str}": {{ "tools": {{ "preset": "minimal" }} }},
    "{stale_str}": {{ "tools": {{ "preset": "minimal" }} }}
  }}
}}
"#
            );
            fs::write(data_dir.join(".config.json"), config).unwrap();
        },
    );
    daemon.wait_startup();

    let got = daemon.request("GET", "/api/settings", &[], None);
    assert_eq!(got.status, 200, "{}", got.text());
    let body = got.json();
    assert_eq!(body["settings"]["ai"]["enabled"], false);
    assert_eq!(body["settings"]["ai"]["provider"], "onnx");
    assert_eq!(
        body["path"].as_str().unwrap(),
        daemon.data_dir.join(".config.json").to_string_lossy()
    );
    let stale = stale_holder.borrow().clone().unwrap();
    let stale_list = body["staleProjectPaths"].as_array().unwrap();
    assert_eq!(stale_list, &vec![Value::String(stale)]);
    assert_eq!(body["daemon"]["port"], daemon.addr.port());
    assert_eq!(body["daemon"]["host"], "127.0.0.1");
    assert!(body["daemon"]["log_path"]
        .as_str()
        .unwrap()
        .ends_with("daemon.log"));
    assert!(body["daemon"]["uptime"].is_u64() || body["daemon"]["uptime"].is_i64());
    assert_eq!(body["daemon"]["pid"], std::process::id());

    // Deep merge: nested siblings survive, arrays replace wholesale, unknown
    // keys are allowed through (Zod strips unknown keys on parse but the
    // raw payload is merged into the JSONC document).
    let put = daemon.request_json(
        "PUT",
        "/api/settings",
        &json!({
            "watch": { "debounceMs": 1234 },
            "ai": { "provider": "ollama" },
            "ignore": { "directories": ["dist", "vendor"] },
            "unknown_section": { "x": 1 }
        }),
    );
    assert_eq!(put.status, 200, "{}", put.text());
    let updated = put.json();
    assert_eq!(updated["status"], "updated");
    assert_eq!(updated["settings"]["watch"]["debounceMs"], 1234);
    assert_eq!(updated["settings"]["watch"]["enabled"], true);
    assert_eq!(updated["settings"]["ai"]["enabled"], false);
    assert_eq!(updated["settings"]["ai"]["provider"], "ollama");
    assert_eq!(
        updated["settings"]["ignore"]["directories"],
        json!(["dist", "vendor"])
    );
    assert_eq!(updated["settings"]["unknown_section"]["x"], 1);
    let on_disk = fs::read_to_string(daemon.data_dir.join(".config.json")).unwrap();
    assert!(on_disk.contains("// keep this comment"), "comment lost");

    // Explicit null at a section key removes that key entirely (validation
    // skips null section keys, matching `incoming[key] != null`).
    let removed = daemon.request_json("PUT", "/api/settings", &json!({ "ai": null }));
    assert_eq!(removed.status, 200, "{}", removed.text());
    let removed_body = removed.json();
    assert!(removed_body["settings"].get("ai").is_none());
    assert_eq!(removed_body["settings"]["watch"]["debounceMs"], 1234);

    // Nested null for a typed field fails Zod validation just like TS.
    let nested_null = daemon.request_json(
        "PUT",
        "/api/settings",
        &json!({ "watch": { "enabled": null } }),
    );
    assert_eq!(nested_null.status, 422, "{}", nested_null.text());
    assert!(nested_null.json()["details"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d.as_str().unwrap().starts_with("watch.enabled: ")));

    // Missing Zod-required fields are rejected instead of persisting partial
    // entries (record values and array items are validated recursively).
    let required_cases = [
        (
            json!({ "lsp": { "servers": { "ts": {} } } }),
            "lsp.servers.ts.command: Invalid input: expected string, received undefined",
        ),
        (
            json!({ "scip": { "indexers": { "ts": {} } } }),
            "scip.indexers.ts.command: Invalid input: expected string, received undefined",
        ),
        (
            json!({ "intent": { "custom_domains": [{}] } }),
            "intent.custom_domains.0.name: Invalid input: expected string, received undefined",
        ),
        (
            json!({ "intent": { "custom_domains": [{}] } }),
            "intent.custom_domains.0.path_patterns: Invalid input: expected array, received undefined",
        ),
        (
            json!({ "quality_gates": { "rules": { "max_cyclomatic_complexity": {} } } }),
            "quality_gates.rules.max_cyclomatic_complexity.threshold: Invalid input",
        ),
    ];
    for (payload, expected_detail) in required_cases {
        let missing = daemon.request_json("PUT", "/api/settings", &payload);
        assert_eq!(missing.status, 422, "{}", missing.text());
        let details = missing.json()["details"].as_array().unwrap().clone();
        assert!(
            details
                .iter()
                .any(|detail| detail.as_str() == Some(expected_detail)),
            "missing {expected_detail:?} in {details:?}"
        );
    }

    // Zod-shaped 422 validation errors, section and root key formatting.
    let invalid = daemon.request_json(
        "PUT",
        "/api/settings",
        &json!({
            "watch": { "debounceMs": 50 },
            "auto_update_check_interval_hours": -2,
            "logLevel": "verbose"
        }),
    );
    assert_eq!(invalid.status, 422, "{}", invalid.text());
    let invalid_body = invalid.json();
    assert_eq!(invalid_body["error"], "Validation failed");
    let details = invalid_body["details"].as_array().unwrap();
    assert!(
        details
            .iter()
            .any(|d| d.as_str().unwrap().starts_with("watch.debounceMs: ")
                && d.as_str().unwrap().contains("Too small")),
        "details: {details:?}"
    );
    assert!(
        details.iter().any(|d| d
            .as_str()
            .unwrap()
            .starts_with("auto_update_check_interval_hours: ")),
        "details: {details:?}"
    );
    assert!(
        details
            .iter()
            .any(|d| d.as_str().unwrap().starts_with("logLevel: ")),
        "details: {details:?}"
    );

    // Bad JSON and non-object JSON bodies are 400s.
    let bad = daemon.request(
        "PUT",
        "/api/settings",
        &[("Content-Type", "application/json")],
        Some(b"{not json"),
    );
    assert_eq!(bad.status, 400, "{}", bad.text());
    assert!(bad.json()["error"].is_string());
    let array_body = daemon.request(
        "PUT",
        "/api/settings",
        &[("Content-Type", "application/json")],
        Some(b"[]"),
    );
    assert_eq!(array_body.status, 400, "{}", array_body.text());
    assert!(array_body.json()["error"].is_string());
}

#[test]
fn stats_savings_memory_and_ai_activity_contracts() {
    let daemon = RunningDaemon::start_with(
        |_| {},
        |data_dir, root, _base| {
            write_registry(data_dir, &[root]);
            let now = now_ms();
            let fallbacks = format!(
                "{}\n{}\n{}\n",
                json!({"ts": now - 500, "reason": "daemon-disappeared"}),
                json!({"ts": now - 400, "reason": "proxy-send-transient"}),
                json!({"ts": now - 300, "reason": "proxy-initialize-timeout"}),
            );
            fs::write(data_dir.join("session-fallbacks.jsonl"), fallbacks).unwrap();
            write_json(
                &data_dir.join("savings.json"),
                &json!({
                    "version": 1,
                    "total_calls": 25,
                    "first_session": "2026-01-01T00:00:00.000Z",
                    "measured": {
                        "calls": 25,
                        "tokens_saved": 1000,
                        "raw_tokens": 5000,
                        "actual_tokens": 4000
                    },
                    "measured_daily": {
                        "2020-01-01": {
                            "calls": 5,
                            "tokens_saved": 200,
                            "raw_tokens": 1000,
                            "actual_tokens": 800
                        }
                    }
                }),
            );
        },
    );
    daemon.wait_startup();
    daemon.wait_project_ready(&daemon.root_str());

    let stats = daemon.request("GET", "/api/stats", &[], None);
    assert_eq!(stats.status, 200, "{}", stats.text());
    let stats_body = stats.json();
    for key in [
        "total",
        "fast_skipped_recent",
        "fast_skipped_hash",
        "fast_skipped_churn",
        "indexed",
        "errors",
        "p50_ms",
        "p95_ms",
        "p95_queued_ms",
        "session_fallbacks",
    ] {
        assert!(stats_body.get(key).is_some(), "missing stats key {key}");
    }
    let fb = &stats_body["session_fallbacks"];
    assert_eq!(fb["total"], 2);
    assert_eq!(fb["byReason"]["daemon-disappeared"], 1);
    assert_eq!(fb["byReason"]["proxy-send-transient"], 1);
    assert_eq!(fb["byReason"]["proxy-initialize-timeout"], 1);
    assert_eq!(fb["excludedFromTotal"]["proxy-send-transient"], 1);
    assert!(fb["perMin"].is_number());
    assert!(fb["windowMs"].is_number());

    let windowed = daemon.request("GET", "/api/stats?since=1h", &[], None);
    assert_eq!(windowed.status, 200);
    assert_eq!(windowed.json()["session_fallbacks"]["windowMs"], 3_600_000);

    let bad_since = daemon.request("GET", "/api/stats?since=1x", &[], None);
    assert_eq!(bad_since.status, 400);
    assert_eq!(
        bad_since.json()["error"],
        "invalid 'since' duration: 1x. Use s/m/h/d suffix (e.g. 1h, 24h, 7d)."
    );

    // A synchronous reindex-file records one telemetry event into the ring.
    let app_file = daemon.root.join("src/app.ts");
    let mut content = fs::read_to_string(&app_file).unwrap();
    content.push_str("\n// stats telemetry\n");
    fs::write(&app_file, content).unwrap();
    let reindexed = daemon.request_json(
        "POST",
        "/api/projects/reindex-file?wait=1",
        &json!({ "project": daemon.root_str(), "path": "src/app.ts" }),
    );
    assert_eq!(reindexed.status, 204, "{}", reindexed.text());
    let after_reindex = daemon.request("GET", "/api/stats", &[], None).json();
    assert!(after_reindex["total"].as_i64().unwrap() >= 1);
    assert!(after_reindex["indexed"].as_i64().unwrap() >= 1);
    assert_eq!(after_reindex["errors"], 0);
    assert!(after_reindex["p50_ms"].is_number());
    assert!(after_reindex["p95_ms"].is_number());
    assert!(after_reindex["p95_queued_ms"].is_number());

    let savings = daemon.request("GET", "/api/savings", &[], None);
    assert_eq!(savings.status, 200, "{}", savings.text());
    let savings_body = savings.json();
    assert_eq!(savings_body["calls"], 25);
    assert_eq!(savings_body["daily_since"], "2020-01-01");
    let daily = savings_body["daily"].as_array().unwrap();
    assert_eq!(daily.len(), 1);
    assert_eq!(daily[0]["date"], "2020-01-01");
    assert_eq!(daily[0]["calls"], 5);
    assert_eq!(daily[0]["baseline_tokens"], 1000);
    assert_eq!(daily[0]["response_tokens"], 800);
    assert_eq!(daily[0]["tokens_saved"], 200);
    assert!(daily[0]["reduction_pct"].is_number());
    assert!(savings_body["periods"].is_array());

    let memory = daemon.request("GET", "/debug/memory", &[], None);
    assert_eq!(memory.status, 200, "{}", memory.text());
    let memory_body = memory.json();
    for key in [
        "rss",
        "footprint",
        "heapUsed",
        "heapTotal",
        "external",
        "arrayBuffers",
    ] {
        assert!(memory_body["process"].get(key).is_some(), "process.{key}");
    }
    for key in [
        "used",
        "total",
        "limit",
        "malloced",
        "peakMalloced",
        "usedRatio",
    ] {
        assert!(memory_body["heap"].get(key).is_some(), "heap.{key}");
    }
    assert!(memory_body["uptime_seconds"].is_number());
    assert_eq!(memory_body["caches"]["registered_projects"], 1);
    assert!(memory_body["caches"]["rateBuckets"].is_u64());
    assert!(memory_body["caches"]["clients"].is_u64());
    assert!(memory_body["caches"]["resource_pool_entries"].is_u64());
    assert!(memory_body["sessions_top"].is_array());
    assert!(memory_body["loaded_projects"].is_array());

    let ai = daemon.request("GET", "/api/ai/activity", &[], None);
    assert_eq!(ai.status, 200, "{}", ai.text());
    let ai_body = ai.json();
    assert_eq!(ai_body["entries"], json!([]));
    assert_eq!(
        ai_body["stats"],
        json!({
            "total_requests": 0,
            "total_errors": 0,
            "total_duration_ms": 0,
            "by_type": {}
        })
    );
    for query in ["?limit=500", "?limit=abc", "?limit=-5"] {
        let clamped = daemon.request("GET", &format!("/api/ai/activity{query}"), &[], None);
        assert_eq!(clamped.status, 200);
        assert!(clamped.json()["entries"].is_array());
    }
}

#[test]
fn dashboard_projects_serves_cache_and_refresh_drops_stale_missing_grades() {
    let missing_slot: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
    let missing_ref = &missing_slot;
    let seeded_computed_at = now_ms();
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.prune_missing_projects = false,
        move |data_dir, root, base| {
            let missing = base.join("deleted-project");
            *missing_ref.borrow_mut() = Some(missing.to_string_lossy().into_owned());
            write_registry(data_dir, &[root, missing.as_path()]);
            let missing_str = missing.to_string_lossy();
            let db_path = trace_daemon::registry::db_path_for(data_dir, &missing_str);
            write_json(
                &data_dir.join("dashboard-cache.json"),
                &json!({
                    "version": 2,
                    "computedAt": seeded_computed_at,
                    "projects": [{
                        "root": missing_str,
                        "name": "deleted-project",
                        "status": "ok",
                        "lastIndexed": null,
                        "totalFiles": 3,
                        "totalSymbols": 50,
                        "totalEdges": 9,
                        "deadExports": 7,
                        "untestedSymbols": 4,
                        "techDebtGrade": "B",
                        "securityFindings": 2
                    }],
                    "enrichedAt": [[missing_str, 0]]
                }),
            );
            let _ = db_path;
        },
    );
    daemon.wait_startup();
    daemon.wait_project_ready(&daemon.root_str());

    // Within TTL and with a version-2 disk cache: the cache is served as-is
    // (no auto refresh) so the seeded missing row still carries its old grade.
    let initial = daemon.request("GET", "/api/dashboard/projects", &[], None);
    assert_eq!(initial.status, 200, "{}", initial.text());
    let initial_body = initial.json();
    assert_eq!(initial_body["computing"], false);
    assert_eq!(initial_body["computedAt"], seeded_computed_at);
    let missing = missing_slot.borrow().clone().unwrap();
    let projects = initial_body["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 2);
    let seeded = projects.iter().find(|p| p["root"] == missing).unwrap();
    assert_eq!(seeded["techDebtGrade"], "B");
    assert_eq!(seeded["deadExports"], 7);
    let root_row = projects
        .iter()
        .find(|p| p["root"] == daemon.root_str())
        .unwrap();
    assert_eq!(root_row["status"], "computing");
    assert_eq!(root_row["totalFiles"], 0);

    // Explicit refresh recomputes in the background; poll until it settles.
    let refresh = daemon.request("POST", "/api/dashboard/refresh", &[], None);
    assert_eq!(refresh.status, 200, "{}", refresh.text());
    assert_eq!(refresh.json(), json!({"ok": true}));

    let mut settled = Value::Null;
    wait_until(Duration::from_secs(10), || {
        let body = daemon
            .request("GET", "/api/dashboard/projects", &[], None)
            .json();
        let missing_row = body["projects"]
            .as_array()
            .and_then(|list| list.iter().find(|p| p["root"] == missing))
            .cloned()
            .unwrap_or(Value::Null);
        let root_ok = body["projects"]
            .as_array()
            .and_then(|list| list.iter().find(|p| p["root"] == daemon.root_str()))
            .map(|p| p["status"] == "ok")
            .unwrap_or(false);
        if body["computing"] == false && missing_row["status"] == "missing" && root_ok {
            settled = body;
            true
        } else {
            false
        }
    });

    // `missing` carries forward nothing: dead/untested/security zeroed and
    // techDebtGrade dropped (TRA-1054/TRA-1057).
    let missing_row = settled["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["root"] == missing)
        .unwrap()
        .clone();
    assert_eq!(missing_row["status"], "missing");
    assert_eq!(missing_row["deadExports"], 0);
    assert_eq!(missing_row["untestedSymbols"], 0);
    assert_eq!(missing_row["securityFindings"], 0);
    assert!(missing_row.get("techDebtGrade").is_none());
    assert!(settled["computedAt"].as_i64().unwrap() > seeded_computed_at);

    let root_row = settled["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["root"] == daemon.root_str())
        .unwrap()
        .clone();
    assert_eq!(root_row["status"], "ok");
    assert!(
        root_row["totalFiles"].as_i64().unwrap() > 0,
        "root row: {root_row}"
    );
    assert!(root_row["totalSymbols"].as_i64().unwrap() > 0);
    assert!(root_row["totalEdges"].is_i64());
    assert!(root_row["deadExports"].is_i64());
    assert!(root_row["untestedSymbols"].is_i64());
    assert!(root_row["securityFindings"].is_i64());

    // Disk cache was rewritten with version 2 and the settled rows.
    let disk: Value = serde_json::from_str(
        &fs::read_to_string(daemon.data_dir.join("dashboard-cache.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(disk["version"], 2);
    assert_eq!(disk["projects"].as_array().unwrap().len(), 2);
    assert!(disk["computedAt"].as_i64().unwrap() > seeded_computed_at);

    // `/api/dashboard/history` is not part of the TS contract.
    let history = daemon.request("GET", "/api/dashboard/history", &[], None);
    assert_eq!(history.status, 404);
    assert!(history.body.is_empty());
}

#[test]
fn dashboard_discards_old_cache_version() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.prune_missing_projects = false,
        |data_dir, root, base| {
            let stale = base.join("removed-root");
            write_registry(data_dir, &[root, stale.as_path()]);
            let stale_str = stale.to_string_lossy();
            write_json(
                &data_dir.join("dashboard-cache.json"),
                &json!({
                    "version": 1,
                    "computedAt": now_ms(),
                    "projects": [{
                        "root": stale_str,
                        "name": "removed-root",
                        "status": "ok",
                        "lastIndexed": null,
                        "totalFiles": 2,
                        "totalSymbols": 40,
                        "totalEdges": 5,
                        "deadExports": 3,
                        "untestedSymbols": 2,
                        "techDebtGrade": "A",
                        "securityFindings": 1
                    }],
                    "enrichedAt": [[stale_str, 1]]
                }),
            );
        },
    );
    daemon.wait_startup();

    let initial = daemon.request("GET", "/api/dashboard/projects", &[], None);
    assert_eq!(initial.status, 200, "{}", initial.text());
    let body = initial.json();
    let projects = body["projects"].as_array().unwrap();
    let stale_row = projects
        .iter()
        .find(|p| p["name"] == "removed-root")
        .unwrap();
    // Version 1 cache is discarded → placeholder, no stale grade carried.
    assert_eq!(stale_row["status"], "computing");
    assert!(stale_row.get("techDebtGrade").is_none());
    assert_eq!(stale_row["deadExports"], 0);
}
