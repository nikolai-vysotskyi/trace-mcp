// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Content-quality regression tests for Rust tool outputs.
//!
//! These tests sit next to the snapshot contract tests and pin the properties
//! that make responses trustworthy for an agent:
//!
//! * determinism across repeated calls and freshly built indexes,
//! * evidence citations that resolve to real files, lines and symbols,
//! * stable ordering and gap-free pagination,
//! * compact detail levels and TOON output,
//! * actionable, stable error payloads and protocol behavior.
//!
//! They assert on documented payload shapes rather than byte snapshots, so an
//! intentional payload change updates this file at the same time as the
//! contract fixture without duplicating it.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use trace_core::{EdgeSpec, Language, NodeRef};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_store::Store;
use trace_testkit::{write_file, TempDir};

// ── harness helpers ─────────────────────────────────────────────────────────

fn serve(tmp: &TempDir, preset: &str) -> Server {
    let mut opts = ServerOptions::from_env();
    opts.preset = Some(preset.to_string());
    Server::with_options(tmp.path(), tmp.db_path(), opts).expect("server starts")
}

fn indexed(tag: &str, fixture: &str, preset: &str) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture(tag, fixture);
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).expect("index");
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    assert_eq!(report.files_indexed, report.files_scanned);
    let server = serve(&tmp, preset);
    (tmp, server)
}

fn raw_call(server: &Server, name: &str, args: Value) -> Value {
    server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }))
        .unwrap_or_else(|| panic!("tools/call {name} produced no response"))
}

/// Call a tool and return `(is_error, text)`. Panics on protocol errors.
fn call_text(server: &Server, name: &str, args: Value) -> (bool, String) {
    let response = raw_call(server, name, args);
    let result = response
        .get("result")
        .unwrap_or_else(|| panic!("{name} returned protocol error: {response}"));
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{name} returned no text content: {response}"))
        .to_string();
    (is_error, text)
}

fn ok_json(server: &Server, name: &str, args: Value) -> Value {
    let (is_error, text) = call_text(server, name, args.clone());
    assert!(!is_error, "{name} {args} failed: {text}");
    serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{name} {args} did not return JSON ({e}): {text}"))
}

fn tool_names(server: &Server) -> Vec<String> {
    let response = server
        .handle_message(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .expect("tools/list response");
    response["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("tool name").to_string())
        .collect()
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
        .lines()
        .map(str::to_string)
        .collect()
}

fn file_of_symbol(symbol_id: &str) -> &str {
    symbol_id
        .split_once("::")
        .unwrap_or_else(|| panic!("malformed symbol_id: {symbol_id}"))
        .0
}

fn check_line_in_file(root: &Path, rel: &str, line: u64, ctx: &str) {
    let path = root.join(rel);
    let lines = read_lines(&path);
    assert!(
        line >= 1 && line <= lines.len() as u64,
        "{ctx}: line {line} outside {rel} ({} lines)",
        lines.len()
    );
}

fn keys_sorted(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap_or_else(|| panic!("expected object, got {value}"))
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

// ── determinism ─────────────────────────────────────────────────────────────

#[test]
fn tool_outputs_are_deterministic_across_calls_and_fresh_indexes() {
    let (tmp, server) = indexed("quality-determinism", "wp-c", "full");
    let cases: Vec<(&str, Value)> = vec![
        ("get_outline", json!({"path": "src/auth.ts"})),
        (
            "get_outline",
            json!({"path": "src/auth.ts", "detail_level": "minimal"}),
        ),
        ("get_outline", json!({"path": "src/big.ts", "nested": true})),
        ("get_symbol", json!({"fqn": "AuthService.login"})),
        ("search", json!({"query": "login"})),
        (
            "search",
            json!({"query": "login", "detail_level": "minimal"}),
        ),
        ("search", json!({"query": "login", "output_format": "toon"})),
        ("search_text", json!({"query": "login"})),
        ("search_text", json!({"query": "login", "grouping": "flat"})),
        (
            "find_usages",
            json!({"symbol_id": "src/auth.ts::AuthService::login#method"}),
        ),
        (
            "get_related_symbols",
            json!({"symbol_id": "src/auth.ts::AuthService::login#method"}),
        ),
        (
            "get_call_graph",
            json!({"symbol_id": "src/auth.ts::AuthService::login#method", "depth": 2}),
        ),
        (
            "get_tests_for",
            json!({"symbol_id": "src/auth.ts::AuthService::login#method"}),
        ),
        (
            "get_context_bundle",
            json!({"symbol_id": "src/orders.ts::applyDiscount#function"}),
        ),
        (
            "get_change_impact",
            json!({"symbol_id": "src/orders.ts::applyDiscount#function"}),
        ),
        ("get_project_map", json!({})),
        ("get_project_map", json!({"summary_only": true})),
        ("get_minimal_context", json!({})),
        ("get_complexity_report", json!({})),
        ("get_dead_code", json!({})),
        ("get_dead_code", json!({"mode": "exports_only"})),
        ("scan_code_smells", json!({})),
        ("get_artifacts", json!({})),
        ("get_implementations", json!({"name": "TokenSource"})),
        ("get_type_hierarchy", json!({"name": "AuthService"})),
    ];

    // `get_task_context` is intentionally excluded from byte equality: its
    // `score` blends wall-clock recency (known finding in the quality audit).
    // Structural determinism for it is asserted in the task-context test.
    let root = tmp.path().to_string_lossy().into_owned();
    let db = tmp.db_path().to_string_lossy().into_owned();
    for (name, args) in &cases {
        let (e1, t1) = call_text(&server, name, args.clone());
        let (e2, t2) = call_text(&server, name, args.clone());
        assert!(!e1 && !e2, "{name} {args} errored: {t1}");
        assert_eq!(t1, t2, "{name} {args} repeated output differs");
        assert!(
            !t1.contains(&root) && !t1.contains(&db),
            "{name} {args} leaks an absolute temp path: {t1}"
        );
    }

    // Freshly indexing the same fixture must produce the same answers.
    let (_tmp2, server2) = indexed("quality-determinism-2", "wp-c", "full");
    for (name, args) in &cases {
        let (_, t1) = call_text(&server, name, args.clone());
        let (_, t2) = call_text(&server2, name, args.clone());
        assert_eq!(t1, t2, "{name} {args} differs across fresh indexes");
    }
}

// ── ordering and pagination ─────────────────────────────────────────────────

#[test]
fn search_orders_by_score_and_paginates_without_gaps() {
    let (tmp, server) = indexed("quality-search", "wp-d/search-repo", "full");
    let full = ok_json(&server, "search", json!({"query": "user", "limit": 20}));
    let items = full["items"].as_array().expect("items");
    assert_eq!(items.len(), 4, "fixture query should return four hits");
    assert_eq!(full["total"], json!(items.len()));
    assert_eq!(full["mode"], "single");
    assert_eq!(full["search_mode"], "fts");

    // Rank order is pinned: exact-ish name match first, then lower scores.
    let ids: Vec<&str> = items
        .iter()
        .map(|i| i["symbol_id"].as_str().expect("symbol_id"))
        .collect();
    assert_eq!(
        ids,
        vec![
            "src/auth.ts::User#interface",
            "app/UserController.php::normalize_user#function",
            "src/auth.ts::AuthService::login#method",
            "src/billing.ts::BillingService::constructor#method",
        ]
    );
    let scores: Vec<f64> = items
        .iter()
        .map(|i| i["score"].as_f64().expect("score"))
        .collect();
    for pair in scores.windows(2) {
        assert!(pair[0] >= pair[1], "scores not non-increasing: {scores:?}");
    }
    for item in items {
        let file = item["file"].as_str().expect("file");
        check_line_in_file(
            tmp.path(),
            file,
            item["line"].as_u64().expect("line"),
            "search",
        );
        assert_eq!(item["_freshness"], "fresh");
        assert!(!item["name"].as_str().unwrap_or("").is_empty());
        assert!(!item["kind"].as_str().unwrap_or("").is_empty());
        assert!(!item["fqn"].as_str().unwrap_or("").is_empty());
    }

    // Pagination slices the same ranking with no gaps or overlap.
    let page1 = ok_json(&server, "search", json!({"query": "user", "limit": 2}));
    let page2 = ok_json(
        &server,
        "search",
        json!({"query": "user", "limit": 2, "offset": 2}),
    );
    let beyond = ok_json(
        &server,
        "search",
        json!({"query": "user", "limit": 2, "offset": 100}),
    );
    assert_eq!(page1["items"], Value::Array(items[..2].to_vec()));
    assert_eq!(page2["items"], Value::Array(items[2..4].to_vec()));
    assert_eq!(page1["total"], full["total"]);
    assert_eq!(page2["total"], full["total"]);
    assert_eq!(beyond["items"], json!([]));
    assert_eq!(beyond["total"], full["total"]);

    // Tiered mode preserves the exact FTS ordering for this query.
    let tiered = ok_json(
        &server,
        "search",
        json!({"query": "user", "mode": "tiered"}),
    );
    assert_eq!(tiered["mode"], "tiered");
    let tiered_ids: Vec<&str> = tiered["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["symbol_id"].as_str().unwrap())
        .collect();
    assert_eq!(tiered_ids, ids);

    // Fuzzy search narrows to name matches and labels the search mode.
    let fuzzy = ok_json(
        &server,
        "search",
        json!({"query": "user", "limit": 20, "fuzzy": true}),
    );
    assert_eq!(fuzzy["search_mode"], "fuzzy");
    assert_eq!(fuzzy["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        fuzzy["items"][0]["symbol_id"],
        "src/auth.ts::User#interface"
    );
    assert_eq!(fuzzy["items"][0]["score"], json!(1.0));

    // Minimal detail keeps the exact paging order but drops heavy fields.
    let minimal = ok_json(
        &server,
        "search",
        json!({"query": "user", "limit": 20, "detail_level": "minimal"}),
    );
    assert_eq!(minimal["detail_level"], "minimal");
    let minimal_items = minimal["items"].as_array().unwrap();
    assert_eq!(minimal_items.len(), items.len());
    for (full_item, min_item) in items.iter().zip(minimal_items) {
        assert_eq!(min_item["name"], full_item["name"]);
        assert_eq!(min_item["kind"], full_item["kind"]);
        assert_eq!(min_item["file"], full_item["file"]);
        assert_eq!(min_item["line"], full_item["line"]);
        assert_eq!(
            keys_sorted(min_item),
            vec!["_freshness", "file", "kind", "line", "name"]
        );
        assert!(min_item.get("symbol_id").is_none());
        assert!(min_item.get("score").is_none());
    }

    // mode=get returns the exact symbol or a bare miss without erroring.
    let get = ok_json(
        &server,
        "search",
        json!({"query": "src/auth.ts::AuthService::login#method", "mode": "get"}),
    );
    assert_eq!(get["mode"], "get");
    assert_eq!(
        get["item"]["symbol_id"],
        "src/auth.ts::AuthService::login#method"
    );
    assert_eq!(get["item"]["file"], "src/auth.ts");
    assert_eq!(get["item"]["line"], json!(18));
    let miss = ok_json(
        &server,
        "search",
        json!({"query": "nope-xyz", "mode": "get"}),
    );
    assert_eq!(miss["mode"], "get");
    assert!(miss.get("item").is_none());
    assert_eq!(miss["_meta"]["verdict"], "absent");
    assert_eq!(miss["_meta"]["reasons"], json!(["no_match"]));
}

#[test]
fn outlines_preserve_source_order_and_nesting_metadata() {
    let (tmp, server) = indexed("quality-outline", "wp-c", "full");
    let outline = ok_json(&server, "get_outline", json!({"path": "src/auth.ts"}));
    assert_eq!(outline["path"], "src/auth.ts");
    assert_eq!(outline["language"], "typescript");
    let symbols = outline["symbols"].as_array().expect("symbols");
    let names: Vec<&str> = symbols
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "BaseUser",
            "TokenSource",
            "AuthService",
            "login",
            "check",
            "issue",
            "sign",
            "normalize",
        ]
    );
    let src = read_lines(&tmp.path().join("src/auth.ts"));
    let mut previous_start = 0;
    for symbol in symbols {
        let start = symbol["lineStart"].as_u64().unwrap();
        let end = symbol["lineEnd"].as_u64().unwrap();
        assert!(
            start > previous_start,
            "outline not in source order: {symbols:?}"
        );
        previous_start = start;
        assert!(
            start >= 1 && start <= end && end <= src.len() as u64,
            "{symbol}"
        );
        let symbol_id = symbol["symbolId"].as_str().unwrap();
        let kind = symbol["kind"].as_str().unwrap();
        assert!(symbol_id.starts_with("src/auth.ts::"), "{symbol_id}");
        assert!(symbol_id.ends_with(&format!("#{kind}")), "{symbol_id}");
        assert!(
            symbol_id.contains(symbol["name"].as_str().unwrap()),
            "name {} not in {symbol_id}",
            symbol["name"]
        );
        let line = &src[(start - 1) as usize];
        assert!(
            line.contains(symbol["name"].as_str().unwrap()),
            "name {} not on line {start}: {line:?}",
            symbol["name"]
        );
        assert!(!symbol["signature"].as_str().unwrap().is_empty());
        // `fqn` is redundant with `symbolId` and omitted to keep rows compact.
        assert!(symbol.get("fqn").is_none(), "outline row: {symbol}");
    }

    // Minimal outlines keep the same names/lines, drop citations details and
    // mark the requested detail level.
    let minimal = ok_json(
        &server,
        "get_outline",
        json!({"path": "src/auth.ts", "detail_level": "minimal"}),
    );
    assert_eq!(minimal["detail_level"], "minimal");
    let min_symbols = minimal["symbols"].as_array().unwrap();
    assert_eq!(min_symbols.len(), symbols.len());
    for (full_symbol, min_symbol) in symbols.iter().zip(min_symbols) {
        assert_eq!(min_symbol["name"], full_symbol["name"]);
        assert_eq!(min_symbol["kind"], full_symbol["kind"]);
        assert_eq!(min_symbol["line"], full_symbol["lineStart"]);
        assert_eq!(keys_sorted(min_symbol), vec!["kind", "line", "name"]);
    }

    // Nested outlines expose parentId/depth and stay within parent bounds.
    let nested = ok_json(
        &server,
        "get_outline",
        json!({"path": "src/big.ts", "nested": true}),
    );
    let nested_symbols = nested["symbols"].as_array().unwrap();
    let top = nested_symbols
        .iter()
        .find(|s| s["symbolId"] == "src/big.ts::processBatch#function")
        .expect("top-level symbol present");
    assert_eq!(top["lineStart"], json!(1));
    assert_eq!(top["lineEnd"], json!(127));
    assert!(top.get("parentId").is_none());
    assert!(top.get("depth").is_none());
    let ids: BTreeSet<&str> = nested_symbols
        .iter()
        .map(|s| s["symbolId"].as_str().unwrap())
        .collect();
    // Known gap (audit): nested ids are `parent::nested@{line_start}`, so two
    // nested nodes starting on the same line collide. `big.ts` line 7 holds
    // both `flushAll` (depth 1) and its anonymous function expression
    // (depth 2). Pin the collision so a fix updates the contract fixture and
    // this expectation together.
    assert_eq!(ids.len(), nested_symbols.len() - 1);
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for symbol in nested_symbols {
        *counts
            .entry(symbol["symbolId"].as_str().unwrap())
            .or_default() += 1;
    }
    let collisions: Vec<&str> = counts
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(
        collisions,
        vec!["src/big.ts::processBatch#function::nested@7"]
    );
    let mut nested_count = 0;
    let mut last_child_line: HashMap<&str, u64> = HashMap::new();
    for symbol in nested_symbols {
        let Some(depth) = symbol["depth"].as_u64() else {
            continue; // top-level declarations
        };
        nested_count += 1;
        assert!(
            (1..=3).contains(&depth),
            "nested depth out of range: {symbol}"
        );
        let parent_id = symbol["parentId"].as_str().expect("parentId");
        assert!(ids.contains(parent_id), "dangling parentId {parent_id}");
        let start = symbol["lineStart"].as_u64().unwrap();
        assert_eq!(
            symbol["symbolId"].as_str().unwrap(),
            format!("{parent_id}::nested@{start}")
        );
        let parent = nested_symbols
            .iter()
            .find(|s| s["symbolId"] == parent_id)
            .unwrap();
        let end = symbol["lineEnd"].as_u64().unwrap();
        assert!(
            start >= parent["lineStart"].as_u64().unwrap()
                && end <= parent["lineEnd"].as_u64().unwrap(),
            "child {symbol} escapes parent {parent}"
        );
        if let Some(prev) = last_child_line.insert(parent_id, start) {
            assert!(start >= prev, "children of {parent_id} not in source order");
        }
        assert!(symbol["lineEnd"].as_u64().unwrap() >= start);
    }
    assert!(nested_count > 0, "big.ts should contain nested symbols");
}

#[test]
fn index_reports_complexity_dead_code_and_smells_in_stable_order() {
    let (tmp, server) = indexed("quality-order", "wp-c", "full");

    // Seed complexity metrics directly so the ranking has real values and a
    // deterministic tie (same cyclomatic/nesting/params -> line order).
    server
        .context()
        .store
        .connection()
        .execute_batch(
            "UPDATE symbols SET cyclomatic = 10, max_nesting = 4, param_count = 3 \
               WHERE symbol_id = 'src/auth.ts::AuthService::login#method';\
             UPDATE symbols SET cyclomatic = 10, max_nesting = 4, param_count = 3 \
               WHERE symbol_id = 'src/auth.ts::AuthService::check#method';\
             UPDATE symbols SET cyclomatic = 2, max_nesting = 1, param_count = 1 \
               WHERE symbol_id = 'src/orders.ts::applyDiscount#function';",
        )
        .expect("seed complexity metrics");
    for sort_by in [None, Some("cyclomatic"), Some("nesting"), Some("params")] {
        let args = match sort_by {
            Some(key) => json!({"sort_by": key}),
            None => json!({}),
        };
        let report = ok_json(&server, "get_complexity_report", args.clone());
        let rows = report["symbols"].as_array().unwrap();
        assert_eq!(report["total"], json!(rows.len()));
        let key = match sort_by {
            Some("nesting") => "max_nesting",
            Some("params") => "param_count",
            _ => "cyclomatic",
        };
        let values: Vec<i64> = rows.iter().map(|r| r[key].as_i64().unwrap()).collect();
        for pair in values.windows(2) {
            assert!(pair[0] >= pair[1], "{key} not descending: {values:?}");
        }
        for row in rows {
            let file = row["file"].as_str().unwrap();
            check_line_in_file(
                tmp.path(),
                file,
                row["line"].as_u64().unwrap(),
                "complexity",
            );
            assert!(row["symbol_id"].as_str().unwrap().starts_with(file));
        }
        // Ties keep source order: login (line 12) before check (line 16).
        let tied: Vec<&str> = rows
            .iter()
            .filter(|r| r["cyclomatic"] == 10)
            .map(|r| r["symbol_id"].as_str().unwrap())
            .collect();
        assert_eq!(
            tied,
            vec![
                "src/auth.ts::AuthService::login#method",
                "src/auth.ts::AuthService::check#method"
            ],
            "tie order changed for sort_by {sort_by:?}"
        );
    }

    // Dead-code exports are ordered by file then line and cite outline symbols.
    let exports = ok_json(&server, "get_dead_code", json!({"mode": "exports_only"}));
    let dead_exports = exports["dead_exports"].as_array().unwrap();
    assert!(!dead_exports.is_empty());
    let mut outlines: HashMap<String, Value> = HashMap::new();
    let mut last_key: Option<(String, u64)> = None;
    for entry in dead_exports {
        let file = entry["file"].as_str().unwrap().to_string();
        let line = entry["line"].as_u64().unwrap();
        let key = (file.clone(), line);
        if let Some(prev) = &last_key {
            assert!(
                *prev <= key,
                "dead exports not sorted by (file, line): {prev:?} > {key:?}"
            );
        }
        last_key = Some(key);
        let outline = outlines
            .entry(file.clone())
            .or_insert_with(|| ok_json(&server, "get_outline", json!({"path": file})));
        let symbol_id = entry["symbol_id"].as_str().unwrap();
        let cited = outline["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["symbolId"] == symbol_id)
            .unwrap_or_else(|| panic!("dead export {symbol_id} missing from outline of {file}"));
        assert_eq!(cited["name"], entry["name"]);
        assert_eq!(cited["kind"], entry["kind"]);
        assert_eq!(cited["lineStart"], json!(line));
        assert!(!entry["signals"].as_array().unwrap().is_empty());
        assert!(!entry["recommendation"].as_str().unwrap().is_empty());
        check_line_in_file(tmp.path(), &file, line, "dead_exports");
    }

    // Multi-signal dead symbols also resolve to indexed symbols/lines.
    let dead = ok_json(&server, "get_dead_code", json!({}));
    let dead_symbols = dead["dead_symbols"].as_array().unwrap();
    assert!(!dead_symbols.is_empty());
    for entry in dead_symbols {
        let file = entry["file"].as_str().unwrap().to_string();
        let line = entry["line"].as_u64().unwrap();
        let confidence = entry["confidence"].as_f64().unwrap();
        assert!(
            (0.0..=1.0).contains(&confidence),
            "confidence out of range: {entry}"
        );
        assert!(!entry["confidence_level"].as_str().unwrap().is_empty());
        assert!(entry["signals"].is_object());
        let outline = outlines
            .entry(file.clone())
            .or_insert_with(|| ok_json(&server, "get_outline", json!({"path": file})));
        let symbol_id = entry["symbol_id"].as_str().unwrap();
        let cited = outline["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["symbolId"] == symbol_id)
            .unwrap_or_else(|| panic!("dead symbol {symbol_id} missing from outline of {file}"));
        assert_eq!(cited["lineStart"], json!(line));
        assert_eq!(cited["name"], entry["name"]);
        check_line_in_file(tmp.path(), &file, line, "dead_symbols");
    }
}

// ── evidence citations ──────────────────────────────────────────────────────

#[test]
fn evidence_fields_resolve_to_indexed_files_and_lines() {
    let (tmp, server) = indexed("quality-evidence", "f4-repo", "full");
    let root = tmp.path();

    // Project map, index health and the on-disk fixture must agree.
    let map = ok_json(&server, "get_project_map", json!({}));
    let health = ok_json(&server, "get_index_health", json!({}));
    assert_eq!(health["status"], "ok");
    assert_eq!(map["stats"], health["stats"]);
    let total_files = health["stats"]["totalFiles"].as_u64().unwrap();
    assert_eq!(total_files, 7);
    assert_eq!(health["stats"]["errorFiles"], 0);
    assert_eq!(health["stats"]["partialFiles"], 0);
    assert_eq!(
        fs::canonicalize(health["projectRoot"].as_str().unwrap()).unwrap(),
        fs::canonicalize(root).unwrap()
    );
    assert!(Path::new(health["config"]["dbPath"].as_str().unwrap()).exists());

    let languages = map["languages"].as_array().unwrap();
    let mut language_total = 0;
    let mut previous_count = u64::MAX;
    for language in languages {
        let name = language["language"].as_str().unwrap();
        let parsed: Language = name
            .parse()
            .unwrap_or_else(|e| panic!("reported language {name} rejected by core: {e}"));
        assert_eq!(parsed.as_str(), name);
        let count = language["count"].as_u64().unwrap();
        assert!(count > 0);
        assert!(
            count <= previous_count,
            "languages not sorted by count desc"
        );
        previous_count = count;
        language_total += count;
    }
    assert_eq!(
        language_total, total_files,
        "language counts must sum to totalFiles"
    );

    // The compact project map is a faithful subset of the full one.
    let summary = ok_json(&server, "get_project_map", json!({"summary_only": true}));
    assert_eq!(summary["fileCount"], json!(total_files));
    assert_eq!(summary["symbolCount"], health["stats"]["totalSymbols"]);
    assert_eq!(summary["frameworks"], map["frameworks"]);
    assert_eq!(
        summary["languages"].as_array().unwrap().len(),
        languages.len()
    );
    assert!(summary.get("stats").is_none());

    // Every default outline cites lines that exist and matches project totals.
    let mut symbol_total = 0;
    let fixture_files = [
        "README.md",
        "src/auth.test.ts",
        "src/auth.ts",
        "src/session.ts",
        "src/token.ts",
        "src/ui/Badge.ts",
        "src/utils/format.ts",
    ];
    for rel in fixture_files {
        let outline = ok_json(&server, "get_outline", json!({"path": rel}));
        assert_eq!(outline["path"], rel);
        assert!(!outline["language"].as_str().unwrap().is_empty());
        let source = fs::read_to_string(root.join(rel)).unwrap();
        let content_lines = source.lines().count() as u64;
        // A trailing newline leaves a zero-width EOF line; markdown section
        // symbols may use it as `lineEnd` (minor note in the audit doc).
        let max_end = if source.ends_with('\n') {
            content_lines + 1
        } else {
            content_lines
        };
        for symbol in outline["symbols"].as_array().unwrap() {
            let start = symbol["lineStart"].as_u64().unwrap();
            let end = symbol["lineEnd"].as_u64().unwrap();
            assert!(
                start >= 1 && start <= content_lines && start <= end && end <= max_end,
                "outline out of bounds for {rel}: start {start}, end {end}, lines {content_lines}"
            );
            let symbol_id = symbol["symbolId"].as_str().unwrap();
            assert!(symbol_id.starts_with(&format!("{rel}::")), "{symbol_id}");
            assert!(!symbol["name"].as_str().unwrap().is_empty());
            assert!(!symbol["kind"].as_str().unwrap().is_empty());
            assert!(symbol.get("fqn").is_none(), "outline row: {symbol}");
            symbol_total += 1;
        }
    }
    assert_eq!(
        symbol_total, health["stats"]["totalSymbols"],
        "outline symbol count should match indexed totalSymbols"
    );

    // get_symbol cites file/line and returns the exact trimmed source slice.
    let symbol = ok_json(&server, "get_symbol", json!({"fqn": "AuthService.login"}));
    assert_eq!(
        symbol["symbol_id"],
        "src/auth.ts::AuthService::login#method"
    );
    assert_eq!(symbol["name"], "login");
    assert_eq!(symbol["kind"], "method");
    assert_eq!(symbol["fqn"], "AuthService.login");
    assert_eq!(symbol["file"], "src/auth.ts");
    assert_eq!(symbol["_freshness"], "fresh");
    let lines = read_lines(&root.join("src/auth.ts"));
    let start = symbol["line_start"].as_u64().unwrap() as usize;
    let end = symbol["line_end"].as_u64().unwrap() as usize;
    assert!(start >= 1 && start <= end && end <= lines.len());
    assert_eq!(
        symbol["source"].as_str().unwrap(),
        lines[start - 1..end].join("\n").trim()
    );
    // Retrieval verdict metadata is additive; the core fields above (identity,
    // exact line range, source) are everything needed to edit.
    assert_eq!(symbol["_meta"]["verdict"], "found");
    assert_eq!(symbol["_meta"]["reasons"], json!([]));
    assert!(symbol.get("_hints").is_none());

    // find_usages: each reference cites its file, symbol line and resolution.
    let usages = ok_json(
        &server,
        "find_usages",
        json!({"symbol_id": "src/utils/format.ts::formatEmail#function"}),
    );
    assert_eq!(
        usages["target"]["symbol_id"],
        "src/utils/format.ts::formatEmail#function"
    );
    assert_eq!(usages["target"]["file"], "src/utils/format.ts");
    assert_eq!(usages["target"]["fqn"], "formatEmail");
    let references = usages["references"].as_array().unwrap();
    assert_eq!(references.len(), 2);
    assert_eq!(usages["total"], json!(references.len()));
    let mut tier_sum = 0;
    for reference in references {
        let file = reference["file"].as_str().unwrap();
        let symbol_id = reference["symbol"]["symbol_id"].as_str().unwrap();
        assert_eq!(file_of_symbol(symbol_id), file);
        assert_eq!(reference["edge_type"], "calls");
        assert_eq!(reference["resolution_tier"], "ast_inferred");
        assert_eq!(reference["_freshness"], "fresh");
        let line = reference["symbol"]["line_start"].as_u64().unwrap();
        check_line_in_file(root, file, line, "find_usages reference");
        let source_line = &read_lines(&root.join(file))[(line - 1) as usize];
        assert!(
            source_line.contains(reference["symbol"]["name"].as_str().unwrap()),
            "reference line {line} in {file} does not mention the symbol: {source_line:?}"
        );
        assert!(!reference["symbol"]["signature"]
            .as_str()
            .unwrap()
            .is_empty());
        assert!(!reference["symbol"]["kind"].as_str().unwrap().is_empty());
        tier_sum += 1;
    }
    assert_eq!(usages["resolution_tiers"]["ast_inferred"], json!(tier_sum));
    let tier_total: usize = usages["resolution_tiers"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_u64().unwrap())
        .sum::<u64>() as usize;
    assert_eq!(tier_total, references.len());
    assert_eq!(
        usages["_meta"]["freshness"]["fresh"],
        json!(references.len())
    );
    assert_eq!(usages["_meta"]["freshness"]["repo_is_stale"], json!(false));

    // Minimal usages keep the same citations at a smaller shape.
    let minimal_usages = ok_json(
        &server,
        "find_usages",
        json!({
            "symbol_id": "src/utils/format.ts::formatEmail#function",
            "detail_level": "minimal"
        }),
    );
    assert_eq!(minimal_usages["total"], usages["total"]);
    let minimal_refs = minimal_usages["references"].as_array().unwrap();
    assert_eq!(minimal_refs.len(), references.len());
    for (full_ref, min_ref) in references.iter().zip(minimal_refs) {
        assert_eq!(keys_sorted(min_ref), vec!["file", "line", "name"]);
        assert_eq!(min_ref["file"], full_ref["file"]);
        assert_eq!(min_ref["line"], full_ref["symbol"]["line_start"]);
        assert_eq!(min_ref["name"], full_ref["symbol"]["name"]);
    }

    // File-level usage edges cite importing files and preserve tier counts.
    let file_usages = ok_json(&server, "find_usages", json!({"file_path": "src/auth.ts"}));
    let file_refs = file_usages["references"].as_array().unwrap();
    assert_eq!(file_refs.len(), 2);
    assert_eq!(file_usages["total"], json!(file_refs.len()));
    let mut files: Vec<&str> = Vec::new();
    for reference in file_refs {
        let file = reference["file"].as_str().unwrap();
        files.push(file);
        assert!(root.join(file).exists(), "missing file {file}");
        assert_eq!(reference["edge_type"], "imports");
        assert_eq!(reference["resolution_tier"], "ast_resolved");
        assert_eq!(reference["_freshness"], "fresh");
        assert!(reference["symbol"].is_null());
    }
    assert_eq!(files, vec!["src/auth.test.ts", "src/session.ts"]);
    assert_eq!(file_usages["resolution_tiers"]["ast_resolved"], json!(2));

    // Tests-for cites real test files and lines.
    let tests = ok_json(
        &server,
        "get_tests_for",
        json!({"symbol_id": "src/auth.ts::AuthService::login#method"}),
    );
    assert_eq!(tests["total"], json!(1));
    let test = &tests["tests"][0];
    assert_eq!(test["test_file"], "src/auth.test.ts");
    assert_eq!(test["edge_type"], "heuristic_path");
    assert_eq!(test["confidence"], "import_and_call");
    let test_line = test["line"].as_u64().unwrap();
    check_line_in_file(root, "src/auth.test.ts", test_line, "get_tests_for");
    assert!(read_lines(&root.join("src/auth.test.ts"))[(test_line - 1) as usize].contains("login"));

    // Call graph nodes cite files, lines and edge provenance.
    let graph = ok_json(
        &server,
        "get_call_graph",
        json!({"symbol_id": "src/auth.ts::AuthService::login#method", "depth": 2}),
    );
    assert_eq!(graph["max_depth"], json!(2));
    assert_eq!(graph["edge_types_used"], json!(["calls"]));
    let root_node = &graph["root"];
    assert_eq!(
        root_node["symbol_id"],
        "src/auth.ts::AuthService::login#method"
    );
    assert_eq!(root_node["file"], "src/auth.ts");
    check_line_in_file(
        root,
        "src/auth.ts",
        root_node["line"].as_u64().unwrap(),
        "call graph root",
    );
    let calls = root_node["calls"].as_array().unwrap();
    assert!(!calls.is_empty());
    for call in calls {
        let file = call["file"].as_str().unwrap();
        check_line_in_file(
            root,
            file,
            call["line"].as_u64().unwrap(),
            "call graph edge",
        );
        assert!(call["symbol_id"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{file}::")));
        assert_eq!(call["edge"]["edge_type"], "calls");
        assert!(!call["edge"]["resolution"].as_str().unwrap().is_empty());
        assert_eq!(
            call["name"],
            call["symbol_id"]
                .as_str()
                .unwrap()
                .split("::")
                .last()
                .unwrap()
                .split('#')
                .next()
                .unwrap()
        );
    }
    assert!(graph["resolution_tiers"]
        .as_object()
        .unwrap()
        .values()
        .any(|v| v.as_u64().unwrap() > 0));
}

#[test]
fn change_impact_and_related_symbols_are_evidence_grounded() {
    let (tmp, server) = indexed("quality-impact", "wp-c", "full");
    let root = tmp.path();

    // Change impact: summary, grouping maps and tiers must agree numerically.
    let impact = ok_json(
        &server,
        "get_change_impact",
        json!({"symbol_id": "src/orders.ts::applyDiscount#function"}),
    );
    assert_eq!(impact["target"]["path"], "src/orders.ts");
    assert_eq!(
        impact["target"]["symbolId"],
        "src/orders.ts::applyDiscount#function"
    );
    assert_eq!(impact["target"]["symbolName"], "applyDiscount");
    assert_eq!(impact["target"]["kind"], "function");
    let dependents = impact["dependents"].as_array().unwrap();
    let total_affected = impact["totalAffected"].as_u64().unwrap() as usize;
    assert_eq!(total_affected, dependents.len());
    assert!(total_affected > 0);
    let summary = &impact["summary"];
    let mut files = BTreeSet::new();
    let mut symbol_count = 0;
    let mut public_api = 0;
    let mut untested = 0;
    let mut max_depth = 0;
    for dependent in dependents {
        let path = dependent["path"].as_str().unwrap();
        files.insert(path);
        assert!(root.join(path).exists(), "impact cites missing file {path}");
        assert!(!dependent["edgeTypes"].as_array().unwrap().is_empty());
        let depth = dependent["depth"].as_u64().unwrap();
        max_depth = max_depth.max(depth);
        if dependent["hasTests"] == json!(false) {
            untested += 1;
        }
        let symbols = dependent["symbols"].as_array().unwrap();
        assert!(!symbols.is_empty());
        for symbol in symbols {
            symbol_count += 1;
            let id = symbol["symbolId"].as_str().unwrap();
            assert!(id.starts_with(&format!("{path}::")), "{id} not in {path}");
            assert!(!symbol["symbolName"].as_str().unwrap().is_empty());
            if symbol["isExported"] == json!(true) {
                public_api += 1;
            }
            assert!(!symbol["resolutionTier"].as_str().unwrap().is_empty());
        }
    }
    assert_eq!(summary["totalFiles"], json!(files.len()));
    assert_eq!(summary["totalSymbols"], json!(symbol_count));
    assert_eq!(summary["maxDepth"], json!(max_depth));
    assert_eq!(summary["publicApiAffected"], json!(public_api));
    assert_eq!(summary["untestedDependents"], json!(untested));
    assert_eq!(summary["crossBoundary"], json!(false));
    assert!(summary["sentence"].as_str().unwrap().starts_with("Impact:"));
    assert_eq!(
        impact["byDepth"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_u64().unwrap())
            .sum::<u64>() as usize,
        total_affected
    );
    assert_eq!(
        impact["byEdgeType"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_u64().unwrap())
            .sum::<u64>() as usize,
        total_affected
    );
    assert_eq!(
        impact["resolution_tiers"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_u64().unwrap())
            .sum::<u64>() as usize,
        total_affected
    );
    let modules = impact["byModule"].as_array().unwrap();
    assert_eq!(
        modules
            .iter()
            .map(|m| m["count"].as_u64().unwrap())
            .sum::<u64>() as usize,
        total_affected
    );
    for module in modules {
        assert_eq!(
            module["count"].as_u64().unwrap() as usize,
            module["files"].as_array().unwrap().len()
        );
    }
    let risk = &impact["risk"];
    let score = risk["score"].as_f64().unwrap();
    assert!((0.0..=1.0).contains(&score));
    assert!(["low", "medium", "high", "critical"].contains(&risk["level"].as_str().unwrap()));
    assert_eq!(risk["publicApiBreaking"], json!(public_api > 0));
    assert!(!risk["mitigations"].as_array().unwrap().is_empty());
    assert_eq!(impact["affectedTests"]["total"], json!(0));
    assert_eq!(impact["affectedTests"]["truncated"], json!(false));

    // Related symbols rank by score, cite lines and never repeat the target.
    let related = ok_json(
        &server,
        "get_related_symbols",
        json!({"symbol_id": "src/auth.ts::AuthService::login#method"}),
    );
    let related_items = related["related"].as_array().unwrap();
    assert!(!related_items.is_empty());
    let mut previous_score = f64::INFINITY;
    let mut seen_ids = BTreeSet::new();
    let outline = ok_json(&server, "get_outline", json!({"path": "src/auth.ts"}));
    let outline_symbols = outline["symbols"].as_array().unwrap();
    for item in related_items {
        let id = item["symbol_id"].as_str().unwrap();
        assert_ne!(id, "src/auth.ts::AuthService::login#method");
        assert!(seen_ids.insert(id), "duplicate related symbol {id}");
        let score = item["score"].as_f64().unwrap();
        assert!(score <= previous_score, "related scores not descending");
        previous_score = score;
        let file = item["file"].as_str().unwrap();
        let line = item["line"].as_u64().unwrap();
        check_line_in_file(root, file, line, "related symbol");
        let cited = outline_symbols
            .iter()
            .find(|s| s["symbolId"] == id)
            .unwrap_or_else(|| panic!("related symbol {id} missing from outline"));
        assert_eq!(cited["lineStart"], json!(line));
        assert_eq!(cited["name"], item["name"]);
        assert_eq!(cited["kind"], item["kind"]);
        assert!(item["signals"].is_object());
    }
}

#[test]
fn empty_results_carry_evidence_instead_of_bare_zeroes() {
    let (tmp, server) = indexed("quality-empty-evidence", "wp-c", "full");
    let project = ok_json(&server, "get_project_map", json!({}));
    let indexed_files = project["stats"]["totalFiles"].as_u64().unwrap();
    let indexed_symbols = project["stats"]["totalSymbols"].as_u64().unwrap();
    assert_eq!(indexed_files, 6);
    assert_eq!(indexed_symbols, 25);
    let login = "src/auth.ts::AuthService::login#method";

    // Empty find_usages explains the zero and points at the indexed corpus.
    let usages = ok_json(&server, "find_usages", json!({"symbol_id": login}));
    assert_eq!(usages["target"]["symbol_id"], login);
    assert_eq!(usages["references"], json!([]));
    assert_eq!(usages["total"], json!(0));
    assert_eq!(
        usages["resolution_tiers"],
        json!({
            "scip_resolved": 0,
            "lsp_resolved": 0,
            "ast_resolved": 0,
            "ast_inferred": 0,
            "text_matched": 0
        })
    );
    let evidence = &usages["evidence"];
    assert_eq!(evidence["scope"], "full_index");
    assert_eq!(evidence["indexed_files"], json!(indexed_files));
    assert_eq!(evidence["indexed_symbols"], json!(indexed_symbols));
    assert_eq!(evidence["query_expanded"], json!(false));
    assert_eq!(evidence["verdict"], "indexed_no_edges");
    assert_eq!(evidence["symbol"], login);
    assert!(evidence["suggestion"]
        .as_str()
        .unwrap()
        .contains("search_text"));
    assert!(usages["empty_result_note"]
        .as_str()
        .unwrap()
        .contains("edges indexed"));

    // Tests-for and implementation/type queries carry the same evidence frame.
    let tests = ok_json(&server, "get_tests_for", json!({"symbol_id": login}));
    assert_eq!(tests["total"], json!(0));
    assert_eq!(tests["tests"], json!([]));
    assert_eq!(tests["evidence"]["indexed_files"], json!(indexed_files));
    assert_eq!(tests["evidence"]["indexed_symbols"], json!(indexed_symbols));
    assert_eq!(tests["evidence"]["verdict"], "indexed_no_edges");
    assert_eq!(tests["evidence"]["symbol"], login);
    assert!(tests["evidence"]["suggestion"].as_str().is_some());

    let implementations = ok_json(
        &server,
        "get_implementations",
        json!({"name": "TokenSource"}),
    );
    assert_eq!(implementations["target"], "TokenSource");
    assert_eq!(implementations["total"], json!(0));
    assert_eq!(implementations["implementors"], json!([]));
    assert_eq!(
        implementations["evidence"]["indexed_files"],
        json!(indexed_files)
    );
    assert_eq!(implementations["evidence"]["verdict"], "indexed_no_edges");
    assert_eq!(implementations["evidence"]["symbol"], "TokenSource");
    assert!(implementations["evidence"]["suggestion"].as_str().is_some());

    let hierarchy = ok_json(
        &server,
        "get_type_hierarchy",
        json!({"name": "AuthService"}),
    );
    assert_eq!(hierarchy["root"], "AuthService");
    assert_eq!(hierarchy["ancestors"], json!([]));
    assert_eq!(hierarchy["descendants"], json!([]));
    assert_eq!(hierarchy["evidence"]["indexed_files"], json!(indexed_files));
    assert_eq!(hierarchy["evidence"]["verdict"], "indexed_no_edges");
    assert!(hierarchy["evidence"]["suggestion"].as_str().is_some());

    // The source *does* declare `class AuthService implements TokenSource`,
    // so these empty answers are pinned here as a known evidence gap rather
    // than silently accepted (see docs/quality/rust-quality-audit.md).
    let source = fs::read_to_string(tmp.path().join("src/auth.ts")).unwrap();
    assert!(source.contains("class AuthService implements TokenSource"));
}

#[test]
fn task_context_and_bundle_cite_content_with_budget_coverage() {
    let (tmp, server) = indexed("quality-context", "wp-c", "full");
    let root = tmp.path();

    let task = ok_json(
        &server,
        "get_task_context",
        json!({"task": "change login validation", "focus": "broad"}),
    );
    assert_eq!(task["task"], "change login validation");
    assert!(!task["intent"].as_str().unwrap().is_empty());
    let sections = task["sections"].as_object().unwrap();
    for name in ["primary", "dependencies", "callers", "tests", "types"] {
        assert!(sections[name].is_array(), "missing section {name}");
    }
    let primary = sections["primary"].as_array().unwrap();
    assert!(!primary.is_empty());
    let mut token_sum = 0;
    for (section_name, section) in sections {
        for item in section.as_array().unwrap() {
            assert!(!item["name"].as_str().unwrap().is_empty());
            // Default detail cites `filePath`; minimal renames it to `file`.
            let file = item["filePath"]
                .as_str()
                .unwrap_or_else(|| panic!("{section_name} item lacks filePath: {item}"));
            assert!(
                item.get("file").is_none(),
                "default item should not use `file`: {item}"
            );
            assert!(
                root.join(file).exists(),
                "task context cites missing file {file}"
            );
            let content = item["content"].as_str().unwrap();
            assert!(content.contains(item["name"].as_str().unwrap()));
            assert!(
                content.contains(file),
                "content lacks file citation: {content}"
            );
            let tokens = item["tokens"].as_u64().unwrap();
            assert!(tokens > 0);
            token_sum += tokens;
        }
    }
    assert_eq!(task["totalTokens"], json!(token_sum));
    assert_eq!(task["truncated"], json!(false));
    assert!(task["seedCount"].as_u64().unwrap() >= 1);
    assert!(task["graphNodesExplored"].as_u64().unwrap() as usize >= primary.len());
    let top = &primary[0];
    let top_score = top["score"].as_f64().unwrap();
    assert!(
        (0.0..=1.0).contains(&top_score),
        "score out of range: {top_score}"
    );
    for key in [
        "symbolId", "name", "kind", "fqn", "filePath", "score", "detail", "content", "tokens",
    ] {
        assert!(top.get(key).is_some(), "primary item missing {key}: {top}");
    }
    let content = top["content"].as_str().unwrap();
    assert!(content.starts_with('['));
    assert!(content.contains("src/auth.ts"));
    assert!(content.contains("login"));

    // Minimal task context keeps the same bodies but trims metadata.
    let minimal = ok_json(
        &server,
        "get_task_context",
        json!({
            "task": "change login validation",
            "focus": "broad",
            "detail_level": "minimal"
        }),
    );
    assert_eq!(minimal["detail_level"], "minimal");
    assert_eq!(minimal["totalTokens"], task["totalTokens"]);
    assert_eq!(
        minimal["sections"]["primary"].as_array().unwrap().len(),
        primary.len()
    );
    let min_top = &minimal["sections"]["primary"][0];
    assert_eq!(
        keys_sorted(min_top),
        vec!["content", "file", "name", "tokens"]
    );
    assert_eq!(min_top["content"].as_str().unwrap(), content);
    assert_eq!(min_top["file"], top["filePath"]);
    assert_eq!(min_top["name"], top["name"]);

    // Structural determinism: `score` mixes wall-clock recency (see the audit
    // doc), so scores may drift in the last bits between calls. Everything
    // else — selection, order, citations, bodies, token totals — must match.
    let again = ok_json(
        &server,
        "get_task_context",
        json!({"task": "change login validation", "focus": "broad"}),
    );
    assert_eq!(again["intent"], task["intent"]);
    assert_eq!(again["totalTokens"], task["totalTokens"]);
    assert_eq!(again["seedCount"], task["seedCount"]);
    assert_eq!(again["graphNodesExplored"], task["graphNodesExplored"]);
    let layout = |payload: &Value| -> Vec<(String, String, String, String, u64)> {
        let mut out = Vec::new();
        for section_name in ["primary", "dependencies", "callers", "tests", "types"] {
            for item in payload["sections"][section_name].as_array().unwrap() {
                out.push((
                    section_name.to_string(),
                    item["symbolId"].as_str().unwrap_or("").to_string(),
                    item["name"].as_str().unwrap().to_string(),
                    item["content"].as_str().unwrap().to_string(),
                    item["tokens"].as_u64().unwrap(),
                ));
            }
        }
        out
    };
    assert_eq!(layout(&again), layout(&task));
    let again_score = again["sections"]["primary"][0]["score"].as_f64().unwrap();
    assert!(
        (again_score - top_score).abs() < 1e-5,
        "score drift should be tiny: {top_score} vs {again_score}"
    );

    // Context bundles: JSON stays metadata-only, coverage matches the arrays,
    // and markdown adds the cited source bodies within the token budget.
    {
        let store = Store::open(tmp.db_path()).expect("open store for edge seed");
        store
            .insert_edge(&EdgeSpec::new(
                NodeRef::Symbol("src/orders.ts::applyDiscount#function".into()),
                NodeRef::Symbol("src/utils/format.ts::formatMoney#function".into()),
                "imports",
            ))
            .expect("seed import edge");
    }
    let bundle = ok_json(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::applyDiscount#function",
            "include_callers": true,
            "token_budget": 4000
        }),
    );
    let primary = bundle["primary"].as_array().unwrap();
    assert_eq!(primary.len(), 1);
    assert_eq!(
        primary[0]["symbol_id"],
        "src/orders.ts::applyDiscount#function"
    );
    assert_eq!(primary[0]["detail"], "full");
    assert_eq!(primary[0]["_freshness"], "fresh");
    assert!(
        primary[0].get("source").is_none(),
        "JSON bundle must not embed source"
    );
    assert_eq!(primary[0]["file"], "src/orders.ts");
    check_line_in_file(
        root,
        "src/orders.ts",
        primary[0]["line"].as_u64().unwrap(),
        "bundle primary",
    );
    let dependencies = bundle["dependencies"].as_array().unwrap();
    assert!(dependencies
        .iter()
        .any(|d| d["symbol_id"] == "src/utils/format.ts::formatMoney#function"));
    for dep in dependencies {
        assert!(dep.get("source").is_none());
        check_line_in_file(
            root,
            dep["file"].as_str().unwrap(),
            dep["line"].as_u64().unwrap(),
            "bundle dependency",
        );
    }
    let callers = bundle["callers"].as_array().unwrap();
    assert!(callers
        .iter()
        .any(|c| c["symbol_id"] == "src/orders.ts::OrderService::checkout#method"));
    for caller in callers {
        check_line_in_file(
            root,
            caller["file"].as_str().unwrap(),
            caller["line"].as_u64().unwrap(),
            "bundle caller",
        );
    }
    assert!(bundle["totalTokens"].as_u64().unwrap() > 0);
    assert!(bundle["totalTokens"].as_u64().unwrap() <= 4000);
    assert_eq!(bundle["truncated"], json!(false));
    let coverage = &bundle["coverage"];
    assert_eq!(coverage["primary"]["requested"], json!(1));
    assert_eq!(coverage["primary"]["full"], json!(primary.len()));
    assert_eq!(coverage["primary"]["omitted"], json!([]));
    assert_eq!(
        coverage["dependencies"]["requested"],
        json!(dependencies.len())
    );
    assert_eq!(coverage["dependencies"]["full"], json!(dependencies.len()));
    assert_eq!(coverage["callers"]["requested"], json!(callers.len()));
    assert_eq!(coverage["callers"]["full"], json!(callers.len()));
    assert_eq!(bundle["_meta"]["freshness"]["fresh"], json!(1));
    assert_eq!(bundle["_meta"]["freshness"]["repo_is_stale"], json!(false));
    assert!(bundle["_meta"]["confidence"].as_f64().unwrap() >= 0.0);
    assert!(bundle["_meta"]["confidence"].as_f64().unwrap() <= 1.0);

    let markdown = ok_json(
        &server,
        "get_context_bundle",
        json!({
            "symbol_id": "src/orders.ts::applyDiscount#function",
            "include_callers": true,
            "token_budget": 4000,
            "output_format": "markdown"
        }),
    );
    let md = markdown["content"].as_str().expect("markdown bodies");
    assert!(md.contains("=== Primary Symbol ==="));
    assert!(md.contains("=== Dependencies ==="));
    assert!(md.contains("=== Callers ==="));
    assert!(md.contains("return total - (total * percent) / 100;"));
    assert!(md.contains("toFixed(2)"));
    assert!(markdown["primary"][0].get("source").is_none());
}

#[test]
fn search_text_hits_match_file_contents_and_flat_grouping() {
    let (tmp, server) = indexed("quality-search-text", "f4-repo", "full");
    let root = tmp.path();

    let grouped = ok_json(&server, "search_text", json!({"query": "login"}));
    assert_eq!(grouped["truncated"], json!(false));
    assert_eq!(grouped["timed_out"], json!(false));
    let files = grouped["files"].as_array().unwrap();
    assert!(!files.is_empty());
    assert_eq!(grouped["files_matched"], json!(files.len()));
    assert!(grouped["files_searched"].as_u64().unwrap() >= files.len() as u64);
    let mut total_hits = 0;
    let mut flat_expected: Vec<(String, u64, u64, String)> = Vec::new();
    let mut file_names: Vec<&str> = Vec::new();
    for file in files {
        let rel = file["file"].as_str().unwrap();
        file_names.push(rel);
        assert!(
            root.join(rel).exists(),
            "search_text cites missing file {rel}"
        );
        assert!(!file["language"].as_str().unwrap().is_empty());
        let lines = read_lines(&root.join(rel));
        let hits = file["hits"].as_array().unwrap();
        assert!(!hits.is_empty());
        let mut previous_line = 0;
        for hit in hits {
            let line = hit["line"].as_u64().unwrap();
            assert!(line > previous_line, "hits in {rel} not ascending by line");
            previous_line = line;
            assert!(line >= 1 && line <= lines.len() as u64);
            let matched = hit["match"].as_str().unwrap();
            assert!(
                lines[(line - 1) as usize].contains(matched),
                "match {matched:?} not on line {line} of {rel}"
            );
            assert!(hit["column"].as_u64().unwrap() >= 1);
            assert!(hit["context"].as_array().is_some());
            total_hits += 1;
            flat_expected.push((
                rel.to_string(),
                line,
                hit["column"].as_u64().unwrap(),
                matched.to_string(),
            ));
        }
    }
    assert_eq!(grouped["total_matches"], json!(total_hits));
    let mut sorted_files = file_names.clone();
    sorted_files.sort_unstable();
    assert_eq!(
        file_names, sorted_files,
        "grouped search_text files not sorted"
    );

    let flat = ok_json(
        &server,
        "search_text",
        json!({"query": "login", "grouping": "flat"}),
    );
    assert!(flat.get("files").is_none());
    let matches = flat["matches"].as_array().unwrap();
    assert_eq!(flat["total_matches"], json!(matches.len()));
    assert_eq!(matches.len(), total_hits);
    let flat_actual: Vec<(String, u64, u64, String)> = matches
        .iter()
        .map(|m| {
            (
                m["file"].as_str().unwrap().to_string(),
                m["line"].as_u64().unwrap(),
                m["column"].as_u64().unwrap(),
                m["match"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(flat_actual, flat_expected);
    assert_eq!(flat["files_matched"], grouped["files_matched"]);
    assert_eq!(flat["files_searched"], grouped["files_searched"]);

    // Context lines include the marked match line and stay bounded.
    let with_context = ok_json(
        &server,
        "search_text",
        json!({"query": "login", "context_lines": 1}),
    );
    for file in with_context["files"].as_array().unwrap() {
        for hit in file["hits"].as_array().unwrap() {
            let context = hit["context"].as_array().unwrap();
            assert!(!context.is_empty() && context.len() <= 3);
            let marked: Vec<&str> = context
                .iter()
                .map(|c| c.as_str().unwrap())
                .filter(|line| line.starts_with('>'))
                .collect();
            assert_eq!(marked.len(), 1, "expected one marked line: {context:?}");
            assert!(marked[0].contains(hit["match"].as_str().unwrap()));
        }
    }

    // max_results truncates deterministically and flags the truncation.
    let limited = ok_json(
        &server,
        "search_text",
        json!({"query": "login", "max_results": 1}),
    );
    assert_eq!(limited["truncated"], json!(true));
    let limited_files = limited["files"].as_array().unwrap();
    let limited_hits: usize = limited_files
        .iter()
        .map(|f| f["hits"].as_array().unwrap().len())
        .sum();
    assert_eq!(limited_hits, 1);
    let same = ok_json(
        &server,
        "search_text",
        json!({"query": "login", "max_results": 1}),
    );
    assert_eq!(limited, same, "truncated search_text output must be stable");
}

// ── compactness ─────────────────────────────────────────────────────────────

#[test]
fn detail_levels_and_toon_keep_outputs_compact() {
    let (tmp, server) = indexed("quality-compact", "wp-c", "full");
    let root = tmp.path().to_string_lossy().into_owned();

    // Outline: minimal is substantially smaller and drops citation metadata.
    let (_, outline_json) = call_text(&server, "get_outline", json!({"path": "src/auth.ts"}));
    let (_, outline_min) = call_text(
        &server,
        "get_outline",
        json!({"path": "src/auth.ts", "detail_level": "minimal"}),
    );
    assert!(outline_min.len() < outline_json.len());
    assert!(!outline_min.contains(&root));
    let min_payload: Value = serde_json::from_str(&outline_min).unwrap();
    assert!(min_payload["symbols"][0].get("symbolId").is_none());
    assert!(min_payload["symbols"][0].get("signature").is_none());
    assert!(min_payload["symbols"][0].get("lineEnd").is_none());

    // Outline TOON is deterministic and still cites the file and symbols.
    let (_, outline_toon) = call_text(
        &server,
        "get_outline",
        json!({"path": "src/auth.ts", "output_format": "toon"}),
    );
    let (_, outline_toon_again) = call_text(
        &server,
        "get_outline",
        json!({"path": "src/auth.ts", "output_format": "toon"}),
    );
    assert_eq!(outline_toon, outline_toon_again);
    assert!(outline_toon.contains("path: src/auth.ts"));
    assert!(outline_toon.contains("BaseUser"));
    assert!(outline_toon.contains("src/auth.ts::AuthService::login#method"));

    // Search: minimal < JSON default, TOON < JSON, TOON minimal < TOON default.
    let (_, search_json) = call_text(&server, "search", json!({"query": "login"}));
    let (_, search_min) = call_text(
        &server,
        "search",
        json!({"query": "login", "detail_level": "minimal"}),
    );
    let (_, search_toon) = call_text(
        &server,
        "search",
        json!({"query": "login", "output_format": "toon"}),
    );
    let (_, search_toon_min) = call_text(
        &server,
        "search",
        json!({"query": "login", "output_format": "toon", "detail_level": "minimal"}),
    );
    assert!(
        search_min.len() < search_json.len(),
        "minimal search not smaller"
    );
    assert!(
        search_toon.len() < search_json.len(),
        "TOON search not smaller than JSON"
    );
    assert!(
        search_toon_min.len() < search_toon.len(),
        "TOON minimal search not smaller than TOON default"
    );
    assert!(search_toon.starts_with("items["));
    assert!(search_toon.contains("login"));
    let min_payload: Value = serde_json::from_str(&search_min).unwrap();
    assert_eq!(min_payload["detail_level"], "minimal");
    assert_eq!(min_payload["total"], json!(1));
    assert!(min_payload["items"][0].get("score").is_none());
    assert!(min_payload["items"][0].get("symbol_id").is_none());
    assert!(!search_min.contains(&root));
    assert!(!search_json.contains(&root));

    // Task context: minimal drops score/fqn/detail but keeps content/tokens.
    let (_, task_default) = call_text(
        &server,
        "get_task_context",
        json!({"task": "change login validation", "focus": "broad"}),
    );
    let (_, task_min) = call_text(
        &server,
        "get_task_context",
        json!({"task": "change login validation", "focus": "broad", "detail_level": "minimal"}),
    );
    assert!(task_min.len() < task_default.len());
    assert!(!task_default.contains(&root));
    assert!(!task_min.contains(&root));
    let default_payload: Value = serde_json::from_str(&task_default).unwrap();
    assert!(default_payload["sections"]["primary"][0]
        .get("score")
        .is_some());

    // find_usages on a fixture with references: minimal trims each ref.
    let (_tmp_f4, f4) = indexed("quality-compact-f4", "f4-repo", "full");
    let (_, usages_default) = call_text(
        &f4,
        "find_usages",
        json!({"symbol_id": "src/utils/format.ts::formatEmail#function"}),
    );
    let (_, usages_min) = call_text(
        &f4,
        "find_usages",
        json!({
            "symbol_id": "src/utils/format.ts::formatEmail#function",
            "detail_level": "minimal"
        }),
    );
    assert!(usages_min.len() < usages_default.len());
    assert!(!usages_min.contains("\"signature\""));
    assert!(!usages_min.contains("\"edge_type\""));
    let min_usages: Value = serde_json::from_str(&usages_min).unwrap();
    assert_eq!(min_usages["references"].as_array().unwrap().len(), 2);

    // Project map summary and minimal context stay tiny.
    let (_, map_full) = call_text(&server, "get_project_map", json!({}));
    let (_, map_summary) = call_text(&server, "get_project_map", json!({"summary_only": true}));
    assert!(map_summary.len() < map_full.len());
    assert!(map_summary.len() < 256);
    assert!(!map_summary.contains(&root));
    let (_, minimal_context) = call_text(&server, "get_minimal_context", json!({}));
    assert!(
        minimal_context.len() < 1024,
        "minimal context too large: {}",
        minimal_context.len()
    );
    assert!(!minimal_context.contains(&root));
    let context: Value = serde_json::from_str(&minimal_context).unwrap();
    assert_eq!(context["project"]["name"], "repo");
    assert_eq!(context["project"]["fileCount"], json!(6));
    assert_eq!(context["project"]["symbolCount"], json!(25));
    assert!(context.get("stats").is_none());
    let central = context["health"]["top_central"].as_array().unwrap();
    assert!(!central.is_empty());
    let mut previous = f64::INFINITY;
    for entry in central {
        let pagerank = entry["pagerank"].as_f64().unwrap();
        assert!(pagerank <= previous, "top_central not sorted by pagerank");
        previous = pagerank;
        assert!(tmp.path().join(entry["file"].as_str().unwrap()).exists());
    }
    assert_eq!(context["communities"]["total"], json!(0));
    assert!(!context["next_steps"].as_array().unwrap().is_empty());
    assert!(context["next_steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["tool"].is_string() && s["hint"].is_string()));
}

// ── error quality ───────────────────────────────────────────────────────────

const ERROR_CODES: [&str; 6] = [
    "not_found",
    "invalid_input",
    "unsupported",
    "io_error",
    "db_error",
    "parse_error",
];

fn error_payload(server: &Server, name: &str, args: Value) -> (String, String) {
    let (is_error, text) = call_text(server, name, args.clone());
    assert!(is_error, "{name} {args} unexpectedly succeeded: {text}");
    let payload: Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("{name} error is not JSON ({e}): {text}"));
    assert_eq!(
        serde_json::to_string(&payload).unwrap(),
        text,
        "{name} error is not compact JSON"
    );
    let object = payload
        .as_object()
        .unwrap_or_else(|| panic!("{name} error payload not an object: {text}"));
    let unexpected: Vec<&String> = object
        .keys()
        .filter(|key| key.as_str() != "error" && key.as_str() != "_meta")
        .collect();
    assert!(
        unexpected.is_empty(),
        "unexpected top-level keys {unexpected:?}: {text}"
    );
    let error = object["error"].as_object().expect("error object");
    let code = error["code"].as_str().expect("error code").to_string();
    let message = error["message"]
        .as_str()
        .expect("error message")
        .to_string();
    assert!(ERROR_CODES.contains(&code.as_str()), "unknown code {code}");
    assert!(!message.is_empty(), "{name} error message is empty");
    assert!(
        !message.contains('\n'),
        "{name} error message spans lines: {message}"
    );
    assert!(
        message.len() < 512,
        "{name} error message too long: {message}"
    );
    assert!(text.len() < 1024, "{name} error payload too large: {text}");
    assert!(
        !message.contains("invalid input: invalid input"),
        "error context duplicated: {message}"
    );
    let (_, text_again) = call_text(server, name, args);
    assert_eq!(text, text_again, "{name} error is not stable");
    (code, message)
}

#[test]
fn error_payloads_are_actionable_and_stable() {
    let (tmp, server) = indexed("quality-errors", "wp-c", "full");
    let root = tmp.path().to_string_lossy().into_owned();

    // Argument validation errors name the argument, expected type/value and
    // (where useful) the accepted range or options.
    let cases: Vec<(&str, Value, &str, &[&str])> = vec![
        (
            "get_outline",
            json!({}),
            "invalid_input",
            &["path", "missing required argument"],
        ),
        (
            "get_outline",
            json!({"path": 42}),
            "invalid_input",
            &["path", "string"],
        ),
        (
            "get_outline",
            json!({"path": "src/auth.ts", "detail_level": "bogus"}),
            "invalid_input",
            &["detail_level", "bogus"],
        ),
        (
            "get_outline",
            json!({"path": "src/auth.ts", "output_format": "yaml"}),
            "invalid_input",
            &["output_format", "yaml"],
        ),
        (
            "get_outline",
            json!({"path": "src/auth.ts", "nested": "yes"}),
            "invalid_input",
            &["nested", "boolean"],
        ),
        (
            "get_outline",
            json!({"path": "src/auth.ts", "min_loc_for_nesting": 5}),
            "invalid_input",
            &["min_loc_for_nesting", "10", "10000"],
        ),
        (
            "get_outline",
            json!({"path": "../../etc/passwd"}),
            "invalid_input",
            &["traversal", "../../etc/passwd"],
        ),
        (
            "search",
            json!({"query": "login", "limit": 0}),
            "invalid_input",
            &["limit", "1", "500"],
        ),
        (
            "search",
            json!({"query": "login", "limit": 501}),
            "invalid_input",
            &["limit", "1", "500"],
        ),
        (
            "search",
            json!({"query": "login", "offset": -1}),
            "invalid_input",
            &["offset", "0"],
        ),
        (
            "search",
            json!({"query": "login", "semantic_weight": 2.0}),
            "invalid_input",
            &["semantic_weight", "0", "1"],
        ),
        (
            "search",
            json!({"query": "login", "mode": "bogus"}),
            "invalid_input",
            &["mode", "bogus"],
        ),
        (
            "search",
            json!({"query": "login", "detail_level": "bogus"}),
            "invalid_input",
            &["detail_level", "bogus"],
        ),
        (
            "search",
            json!({"query": ""}),
            "invalid_input",
            &["query", "empty"],
        ),
        (
            "search_text",
            json!({"query": "x", "is_regex": true, "timeout_ms": -1}),
            "invalid_input",
            &["timeout_ms", "0"],
        ),
        (
            "find_usages",
            json!({}),
            "invalid_input",
            &["symbol_id", "fqn", "file_path", "search()"],
        ),
        (
            "get_tests_for",
            json!({}),
            "invalid_input",
            &["symbol_id", "fqn", "file_path", "search()"],
        ),
        (
            "get_related_symbols",
            json!({}),
            "invalid_input",
            &["symbol_id", "missing"],
        ),
        (
            "get_change_impact",
            json!({}),
            "invalid_input",
            &["file_path", "symbol_id", "at least one"],
        ),
        (
            "get_context_bundle",
            json!({}),
            "invalid_input",
            &["symbol_id"],
        ),
        (
            "get_dead_code",
            json!({"mode": "nope"}),
            "invalid_input",
            &["mode", "multi-signal", "reachability", "exports_only"],
        ),
        (
            "get_outline",
            json!({"path": "src/nope.ts"}),
            "not_found",
            &["src/nope.ts", "index"],
        ),
        (
            "get_symbol",
            json!({"symbol_id": "does/not/exist"}),
            "not_found",
            &["does/not/exist"],
        ),
        (
            "get_symbol",
            json!({"symbol_id": "src/auth.ts::nope#function"}),
            "not_found",
            &["src/auth.ts::nope#function"],
        ),
        (
            "find_usages",
            json!({"symbol_id": "nope"}),
            "not_found",
            &["nope"],
        ),
        (
            "get_call_graph",
            json!({"symbol_id": "nope"}),
            "not_found",
            &["nope"],
        ),
    ];
    for (name, args, expected_code, needles) in cases {
        let (code, message) = error_payload(&server, name, args.clone());
        assert_eq!(code, expected_code, "{name} {args}: {message}");
        for needle in needles {
            assert!(
                message.contains(needle),
                "{name} {args}: message {message:?} missing {needle:?}"
            );
        }
        assert!(
            !message.contains(&root),
            "{name} error leaks absolute path: {message}"
        );
    }

    // Validation that needs index rows still rejects a bad enum with options.
    server
        .context()
        .store
        .connection()
        .execute_batch(
            "UPDATE symbols SET cyclomatic = 10 WHERE symbol_id = 'src/auth.ts::AuthService::login#method';",
        )
        .unwrap();
    let (code, message) =
        error_payload(&server, "get_complexity_report", json!({"sort_by": "nope"}));
    assert_eq!(code, "invalid_input");
    for needle in ["sort_by", "cyclomatic", "nesting", "params"] {
        assert!(
            message.contains(needle),
            "sort_by error missing {needle}: {message}"
        );
    }

    // Missing arguments on tools that accept several inputs report a missing
    // required argument naming the field.
    let (code, message) = error_payload(&server, "search_text", json!({}));
    assert_eq!(code, "invalid_input");
    assert!(message.contains("query") && message.contains("missing required argument"));
    let (code, message) = error_payload(&server, "search", json!({}));
    assert_eq!(code, "invalid_input");
    assert!(message.contains("query") && message.contains("missing required argument"));

    // Non-object arguments are rejected with a clear message.
    let response = raw_call(&server, "get_outline", json!("nope"));
    let result = &response["result"];
    assert_eq!(result["isError"], json!(true));
    let payload: Value =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["error"]["code"], "invalid_input");
    assert!(payload["error"]["message"]
        .as_str()
        .unwrap()
        .contains("JSON object"));
}

#[test]
fn ambiguous_symbol_errors_suggest_sorted_candidates() {
    let tmp = TempDir::from_fixture("quality-ambiguity", "sample-repo");
    write_file(
        tmp.path(),
        "src/amb_a.ts",
        "export class Alpha {\n  describe(): string { return 'a'; }\n}\n",
    );
    write_file(
        tmp.path(),
        "src/amb_b.ts",
        "export class Beta {\n  describe(): string { return 'b'; }\n}\n",
    );
    index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).expect("index");
    let server = serve(&tmp, "full");

    let (code, message) = error_payload(&server, "get_symbol", json!({"symbol_id": "describe"}));
    assert_eq!(code, "not_found");
    assert!(message.contains("suggestions:"), "{message}");
    let a = "src/amb_a.ts::Alpha::describe#method";
    let b = "src/amb_b.ts::Beta::describe#method";
    let pos_a = message
        .find(a)
        .unwrap_or_else(|| panic!("missing {a}: {message}"));
    let pos_b = message
        .find(b)
        .unwrap_or_else(|| panic!("missing {b}: {message}"));
    assert!(
        pos_a < pos_b,
        "suggestions not sorted deterministically: {message}"
    );

    // Supplying the class-qualified FQN resolves unambiguously.
    let resolved = ok_json(&server, "get_symbol", json!({"fqn": "Alpha.describe"}));
    assert_eq!(resolved["symbol_id"], a);
    assert_eq!(resolved["name"], "describe");
    assert!(resolved["source"].as_str().unwrap().contains("return 'a'"));
}

// ── tool catalog and protocol behavior ──────────────────────────────────────

#[test]
fn tool_catalog_is_self_consistent_and_hints_reference_real_tools() {
    let (_tmp, server) = indexed("quality-catalog", "wp-c", "full");
    let response = server
        .handle_message(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .expect("tools/list");
    let response_again = server
        .handle_message(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
        .expect("tools/list again");
    assert_eq!(response["result"], response_again["result"]);
    let tools = response["result"]["tools"].as_array().unwrap();
    assert!(tools.len() >= 20);
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = tool["name"].as_str().expect("tool name");
        assert!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()),
            "unexpected tool name {name:?}"
        );
        assert!(names.insert(name), "duplicate tool name {name}");
        assert!(
            tool["description"].as_str().unwrap_or("").len() >= 20,
            "{name} description too short"
        );
        let schema = &tool["inputSchema"];
        assert_eq!(
            schema["type"], "object",
            "{name} inputSchema must be an object schema"
        );
        let properties = schema["properties"].as_object();
        if let Some(required) = schema["required"].as_array() {
            for field in required {
                let field = field.as_str().expect("required field is string");
                assert!(
                    properties.map(|p| p.contains_key(field)).unwrap_or(false),
                    "{name} requires unknown field {field}"
                );
            }
        }
        for (prop, def) in properties.into_iter().flatten() {
            assert!(def.is_object(), "{name}.{prop} schema is not an object");
            let typed = def.get("type").is_some()
                || def.get("anyOf").is_some()
                || def.get("oneOf").is_some()
                || def.get("enum").is_some()
                || def.get("$ref").is_some();
            assert!(typed, "{name}.{prop} declares no type/enum/ref");
        }
        assert!(
            tool["annotations"].is_object(),
            "{name} missing annotations"
        );
    }
    let catalog: BTreeSet<&str> = names.clone();

    // Every hint emitted by a tool must point at a catalogued tool.
    let search = ok_json(&server, "search", json!({"query": "login"}));
    let hints = search["_hints"].as_array().expect("search hints");
    assert!(!hints.is_empty());
    for hint in hints {
        let tool = hint["tool"].as_str().expect("hint tool");
        assert!(
            catalog.contains(tool),
            "hint references unknown tool {tool}"
        );
        assert!(hint["why"].as_str().is_some_and(|w| !w.is_empty()));
        if let Some(args) = hint.get("args") {
            assert!(args.is_object(), "hint args must be an object: {hint}");
        }
    }
    let top = &search["items"][0];
    let top_hint = hints
        .iter()
        .find(|h| h["tool"] == "get_symbol")
        .expect("search suggests get_symbol for the top hit");
    assert_eq!(top_hint["args"]["symbol_id"], top["symbol_id"]);

    let impact = ok_json(
        &server,
        "get_change_impact",
        json!({"symbol_id": "src/orders.ts::applyDiscount#function"}),
    );
    for hint in impact["_hints"].as_array().unwrap() {
        let tool = hint["tool"].as_str().unwrap();
        assert!(catalog.contains(tool), "impact hints unknown tool {tool}");
    }
    let minimal_context = ok_json(&server, "get_minimal_context", json!({}));
    for step in minimal_context["next_steps"].as_array().unwrap() {
        let tool = step["tool"].as_str().unwrap();
        assert!(
            catalog.contains(tool),
            "next_steps references unknown tool {tool}"
        );
        if let Some(args) = step.get("args") {
            assert!(args.is_object());
        }
    }
    for hint in minimal_context["communities"]["_hints"].as_array().unwrap() {
        let tool = hint["tool"].as_str().unwrap();
        assert!(
            catalog.contains(tool),
            "communities hint unknown tool {tool}"
        );
    }

    // Presets: minimal is a strict, deterministic subset of full.
    let (_tmp_min, minimal) = indexed("quality-catalog-min", "wp-c", "minimal");
    let min_names = tool_names(&minimal);
    let min_set: BTreeSet<&str> = min_names.iter().map(String::as_str).collect();
    assert_eq!(
        min_set.len(),
        min_names.len(),
        "duplicate names in minimal preset"
    );
    assert!(min_names.len() < tools.len());
    for name in &min_names {
        assert!(
            catalog.contains(name.as_str()),
            "minimal preset lists unknown tool {name}"
        );
    }
    assert!(!min_set.contains("get_dead_code"));
    assert!(min_set.contains("get_outline"));
    assert_eq!(
        min_names,
        tool_names(&minimal),
        "minimal tools/list is not stable"
    );
}

#[test]
fn protocol_and_disabled_tool_errors_are_clear() {
    let (tmp, server) = indexed("quality-protocol", "wp-c", "full");

    // Unknown JSON-RPC method is a protocol error naming the method.
    let unknown_method = server
        .handle_message(&json!({"jsonrpc": "2.0", "id": 1, "method": "no/such/method"}))
        .expect("response");
    assert_eq!(unknown_method["error"]["code"], json!(-32601));
    assert!(unknown_method["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no/such/method"));
    assert!(unknown_method.get("result").is_none());

    // tools/call without a name reports invalid params.
    let missing_name = server
        .handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {}
        }))
        .expect("response");
    assert_eq!(missing_name["error"]["code"], json!(-32602));
    assert!(missing_name["error"]["message"]
        .as_str()
        .unwrap()
        .contains("`name` is required"));

    // Unknown tool: protocol error with the typo and the available tool list.
    let unknown_tool = server
        .handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "no_such_tool", "arguments": {}}
        }))
        .expect("response");
    assert_eq!(unknown_tool["error"]["code"], json!(-32602));
    assert!(unknown_tool["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown tool: no_such_tool"));
    let available: Vec<String> = unknown_tool["error"]["data"]["available"]
        .as_array()
        .expect("available list")
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let available_set: BTreeSet<String> = available.iter().cloned().collect();
    assert_eq!(
        available_set.len(),
        available.len(),
        "duplicate tools in available list"
    );
    let tool_set: BTreeSet<String> = tool_names(&server).into_iter().collect();
    assert_eq!(
        available_set, tool_set,
        "available list diverges from tools/list"
    );
    assert!(available_set.contains("get_outline"));
    assert!(available_set.contains("get_symbol"));
    assert!(available_set.contains("search"));

    // Non-object arguments stay tool-level errors with actionable messages.
    for args in [json!("nope"), json!([])] {
        let response = raw_call(&server, "get_outline", args);
        let result = &response["result"];
        assert_eq!(result["isError"], json!(true));
        let payload: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["error"]["code"], "invalid_input");
        assert!(payload["error"]["message"]
            .as_str()
            .unwrap()
            .contains("JSON object"));
    }
    // Omitting `arguments` defaults to {} and reports the missing field.
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "get_outline"}
        }))
        .expect("response");
    let payload: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["error"]["code"], "invalid_input");
    assert!(payload["error"]["message"]
        .as_str()
        .unwrap()
        .contains("path"));

    // Disabled tools: tool-level error naming the tool, stable across calls.
    let (_tmp_min, minimal) = indexed("quality-protocol-min", "wp-c", "minimal");
    let (is_error, text) = call_text(&minimal, "get_dead_code", json!({}));
    assert!(is_error);
    assert!(
        text.contains("get_dead_code") && text.contains("disabled"),
        "{text}"
    );
    let (_, text_again) = call_text(&minimal, "get_dead_code", json!({}));
    assert_eq!(text, text_again);
    let min_available = minimal
        .handle_message(&json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "no_such_tool", "arguments": {}}
        }))
        .expect("response")["error"]["data"]["available"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect::<BTreeSet<_>>();
    let enabled_tools: BTreeSet<String> = tool_names(&minimal).into_iter().collect();
    let full_catalog: BTreeSet<String> = tool_names(&server).into_iter().collect();
    // Known gap (audit): the unknown-tool `available` list ignores the active
    // preset and advertises disabled tools too. Pin the current shape so the
    // fix (filtering by preset) updates this assertion visibly.
    assert_eq!(min_available, full_catalog);
    assert_ne!(min_available, enabled_tools);
    assert!(min_available.contains("get_dead_code"));
    assert!(!enabled_tools.contains("get_dead_code"));

    // Batch keeps going after failures and isolates per-entry errors.
    let direct = ok_json(
        &server,
        "get_outline",
        json!({"path": "src/auth.ts", "detail_level": "minimal"}),
    );
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": {"name": "batch", "arguments": {"calls": [
                {"tool": "get_outline", "args": {"path": "src/auth.ts", "detail_level": "minimal"}},
                {"tool": "get_outline", "args": {"path": "src/nope.ts"}},
                {"tool": "no_such_tool", "args": {}},
                {"tool": "get_symbol", "args": {}}
            ]}}
        }))
        .expect("batch response");
    let batch_result = &response["result"];
    assert_eq!(
        batch_result["isError"],
        json!(false),
        "batch must not fail as a whole"
    );
    let payload: Value =
        serde_json::from_str(batch_result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["total"], json!(4));
    let entries = payload["batch_results"].as_array().unwrap();
    assert_eq!(entries.len(), 4);
    for entry in entries {
        assert!(entry["tool"].is_string());
        let has_result = entry.get("result").is_some();
        let has_error = entry.get("error").is_some();
        assert!(
            has_result ^ has_error,
            "entry must be exactly result or error: {entry}"
        );
        if has_error {
            let message = entry["error"].as_str().expect("batch error is a string");
            assert!(!message.is_empty());
        }
    }
    assert_eq!(entries[0]["tool"], "get_outline");
    // Batch compaction drops the verdict metadata (no `_meta` in batch sub-results).
    let mut direct_cmp = direct.clone();
    direct_cmp.as_object_mut().unwrap().remove("_meta");
    assert_eq!(entries[0]["result"], direct_cmp);
    assert!(entries[1]["error"]
        .as_str()
        .unwrap()
        .contains("src/nope.ts"));
    assert!(entries[2]["error"]
        .as_str()
        .unwrap()
        .contains("no_such_tool"));
    assert!(entries[3]["error"].as_str().unwrap().contains("unknown"));
    // `_meta`/paths never leak into compact responses.
    let root = tmp.path().to_string_lossy().into_owned();
    assert!(!payload.to_string().contains(&root));
}
