// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F3 contract tests: analysis / quality / refactoring tool families.
//!
//! Runs against `rust/fixtures/f3/` (heritage, cycles, architecture layers,
//! tests, config drift) and snapshots payloads under `fixtures/contracts/`
//! with the `f3_` prefix.

use serde_json::{json, Value};

use trace_core::Result as TraceResult;
use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::{assert_contract_matches, TempDir};

fn setup() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("f3-contract", "f3");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "{:?}", report.errors);
    assert_eq!(report.files_indexed, 9, "{report:?}");
    seed_heritage(&tmp);
    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();
    (tmp, server)
}

/// The Rust scaffold parses classes without heritage metadata; seed the same
/// metadata/symbol_heritage rows the TS indexer writes so the shared WP-C
/// navigation tools (`get_implementations`, `get_type_hierarchy`) can resolve
/// the fixture's extends/implements relations.
fn seed_heritage(tmp: &TempDir) {
    let store = trace_store::Store::open(tmp.db_path()).unwrap();
    let conn = store.connection();
    conn.execute(
        "UPDATE symbols SET metadata = ?1 WHERE symbol_id = ?2",
        rusqlite::params![
            r#"{"exported":true,"implements":["Entity"]}"#,
            "src/domain/entity.ts::BaseEntity#class"
        ],
    )
    .unwrap();
    conn.execute(
        "UPDATE symbols SET metadata = ?1 WHERE symbol_id = ?2",
        rusqlite::params![
            r#"{"exported":true,"extends":"BaseEntity","implements":["Entity"]}"#,
            "src/domain/user.ts::UserEntity#class"
        ],
    )
    .unwrap();
    for (symbol_id, parent, kind) in [
        (
            "src/domain/entity.ts::BaseEntity#class",
            "Entity",
            "implements",
        ),
        (
            "src/domain/user.ts::UserEntity#class",
            "BaseEntity",
            "extends",
        ),
        (
            "src/domain/user.ts::UserEntity#class",
            "Entity",
            "implements",
        ),
    ] {
        conn.execute(
            "INSERT OR IGNORE INTO symbol_heritage (symbol_id, parent_name, kind) \
             SELECT id, ?1, ?2 FROM symbols WHERE symbol_id = ?3",
            rusqlite::params![parent, kind, symbol_id],
        )
        .unwrap();
    }
}

fn call(server: &Server, name: &str, args: Value) -> TraceResult<Value> {
    server.call_tool(name, args)
}

fn call_ok(server: &Server, name: &str, args: Value) -> Value {
    call(server, name, args).unwrap_or_else(|e| panic!("{name} failed: {e}"))
}

const F3_NAMES: &[&str] = &[
    "get_implementations",
    "get_api_surface",
    "get_plugin_registry",
    "get_type_hierarchy",
    "get_import_graph",
    "get_untested_symbols",
    "self_audit",
    "generate_insights_report",
    "get_coupling",
    "get_circular_imports",
    "get_pagerank",
    "get_edge_bottlenecks",
    "get_refactor_candidates",
    "get_project_health",
    "check_architecture",
    "get_code_owners",
    "get_symbol_owners",
    "get_complexity_trend",
    "get_coupling_trend",
    "get_symbol_complexity_trend",
    "check_duplication",
    "pin",
    "unpin",
    "list_pins",
    "get_co_changes",
    "refresh_co_changes",
    "get_changed_symbols",
    "compare_branches",
    "detect_communities",
    "get_communities",
    "get_community",
    "get_surprises",
    "audit_config",
    "check_claudemd_drift",
    "get_control_flow",
    "get_package_deps",
    "verify_docs",
    "generate_docs",
    "pack_context",
    "get_suggested_questions",
    "check_quality_gates",
    "export_security_context",
    "check_edit_safe",
    "get_diagnostics",
    "apply_rename",
    "remove_dead_code",
    "extract_function",
    "apply_codemod",
    "apply_move",
    "change_signature",
    "plan_refactoring",
];

#[test]
fn tools_list_includes_f3_with_exact_metadata() {
    let (_tmp, server) = setup();
    let list = server.registry().tools_list();
    let tools = list["tools"].as_array().expect("tools array");
    // WP-C registers 10 navigation tools first; F3 registers every remaining
    // tool in its 51-tool family, skipping the three names WP-C already owns
    // (`get_changed_symbols`, `get_type_hierarchy`, `get_implementations`).
    let wp_c_names = [
        "get_outline",
        "get_symbol",
        "search",
        "get_related_symbols",
        "get_change_impact",
        "get_context_bundle",
        "get_task_context",
        "get_changed_symbols",
        "get_type_hierarchy",
        "get_implementations",
    ];
    // WP-C registers 10 nav tools, WP-F2 appends its memory/session family,
    // and F3 appends its remaining 48 unique tools.
    assert!(tools.len() >= wp_c_names.len() + F3_NAMES.len() - 3);
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(&names[..wp_c_names.len()], &wp_c_names);
    let unique: std::collections::HashSet<&str> = names.iter().copied().collect();
    assert_eq!(
        unique.len(),
        names.len(),
        "tool registry must not duplicate names"
    );
    for name in F3_NAMES {
        assert!(unique.contains(name), "missing F3 tool {name}");
    }
    let mut f3_tools: Vec<Value> = tools
        .iter()
        .filter(|t| {
            let name = t["name"].as_str().unwrap();
            F3_NAMES.contains(&name)
        })
        .cloned()
        .collect();
    f3_tools.sort_by_key(|t| {
        let name = t["name"].as_str().unwrap();
        F3_NAMES.iter().position(|n| *n == name).unwrap()
    });
    assert_eq!(f3_tools.len(), F3_NAMES.len());
    assert_contract_matches("f3_tools_metadata.json", &json!({ "tools": f3_tools }));
    for tool in &f3_tools {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
}

#[test]
fn analysis_payloads_match_contract_snapshots() {
    let (_tmp, server) = setup();

    let implementations = call_ok(&server, "get_implementations", json!({ "name": "Entity" }));
    assert_eq!(implementations["total"], 2);
    assert_contract_matches("f3_get_implementations.json", &implementations);

    let missing = call_ok(
        &server,
        "get_implementations",
        json!({ "name": "NoSuchInterface" }),
    );
    assert_eq!(missing["total"], 0);
    assert_eq!(missing["evidence"]["verdict"], "not_found");
    assert_contract_matches("f3_get_implementations_missing.json", &missing);

    let api = call_ok(&server, "get_api_surface", json!({}));
    assert!(api["total_symbols"].as_i64().unwrap() >= 5);
    assert_contract_matches("f3_get_api_surface.json", &api);

    let hierarchy = call_ok(
        &server,
        "get_type_hierarchy",
        json!({ "name": "UserEntity" }),
    );
    assert_contract_matches("f3_get_type_hierarchy.json", &hierarchy);

    let import_graph = call_ok(
        &server,
        "get_import_graph",
        json!({ "file_path": "src/domain/user.ts" }),
    );
    assert_eq!(import_graph["imports"].as_array().unwrap().len(), 1);
    assert!(import_graph["imported_by"].as_array().unwrap().len() >= 2);
    assert_contract_matches("f3_get_import_graph.json", &import_graph);

    let plugins = call_ok(&server, "get_plugin_registry", json!({}));
    assert_contract_matches("f3_get_plugin_registry.json", &plugins);

    let coupling = call_ok(&server, "get_coupling", json!({}));
    assert_contract_matches("f3_coupling.json", &coupling);

    let cycles = call_ok(&server, "get_circular_imports", json!({}));
    assert_eq!(cycles["total_cycles"], 1);
    assert_contract_matches("f3_circular_imports.json", &cycles);

    let pagerank = call_ok(&server, "get_pagerank", json!({ "limit": 10 }));
    assert_contract_matches("f3_pagerank.json", &pagerank);

    let bottlenecks = call_ok(&server, "get_edge_bottlenecks", json!({ "top_n": 10 }));
    assert_contract_matches("f3_edge_bottlenecks.json", &bottlenecks);

    let architecture = call_ok(
        &server,
        "check_architecture",
        json!({ "preset": "clean-architecture" }),
    );
    assert!(architecture["total_violations"].as_i64().unwrap() >= 1);
    assert_contract_matches("f3_check_architecture.json", &architecture);

    let dup = call_ok(
        &server,
        "check_duplication",
        json!({
            "symbol_id": "src/domain/user.ts::UserEntity#class",
            "threshold": 0.3
        }),
    );
    assert_contract_matches("f3_check_duplication.json", &dup);

    let untested = call_ok(&server, "get_untested_symbols", json!({}));
    assert_contract_matches("f3_get_untested_symbols.json", &untested);

    let untested_exports = call_ok(
        &server,
        "get_untested_symbols",
        json!({ "scope": "exports_only" }),
    );
    assert_contract_matches("f3_get_untested_exports.json", &untested_exports);

    let audit = call_ok(&server, "self_audit", json!({}));
    assert_contract_matches("f3_self_audit.json", &audit);

    let health = call_ok(&server, "get_project_health", json!({}));
    assert_contract_matches("f3_get_project_health.json", &health);

    let candidates = call_ok(
        &server,
        "get_refactor_candidates",
        json!({ "min_cyclomatic": 1, "min_callers": 1 }),
    );
    assert!(!candidates.as_array().unwrap().is_empty());
    assert_contract_matches("f3_get_refactor_candidates.json", &candidates);
}

#[test]
fn quality_payloads_match_contract_snapshots() {
    let (_tmp, server) = setup();

    let gates_unconfigured = call_ok(&server, "check_quality_gates", json!({}));
    assert_eq!(
        gates_unconfigured["summary"]["result"],
        "NO_GATES_CONFIGURED"
    );
    assert_contract_matches("f3_quality_gates_unconfigured.json", &gates_unconfigured);

    let gates_defaults = call_ok(
        &server,
        "check_quality_gates",
        json!({ "use_default_gates": true }),
    );
    assert_eq!(gates_defaults["_defaults_used"], true);
    assert_contract_matches("f3_quality_gates_defaults.json", &gates_defaults);

    let sarif = call_ok(
        &server,
        "check_quality_gates",
        json!({ "use_default_gates": true, "output_format": "sarif" }),
    );
    assert_eq!(sarif["version"], "2.1.0");
    assert!(sarif["runs"].is_array());

    let drift = call_ok(&server, "check_claudemd_drift", json!({}));
    assert_contract_matches("f3_claudemd_drift.json", &drift);

    let verify = call_ok(&server, "verify_docs", json!({ "path": "docs/guide.md" }));
    assert_contract_matches("f3_verify_docs.json", &verify);

    let docs = call_ok(&server, "generate_docs", json!({}));
    assert!(docs["content"].as_str().unwrap().contains("# Project:"));
    assert!(docs["sections_generated"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s == "overview"));

    let pack = call_ok(
        &server,
        "pack_context",
        json!({
            "scope": "project",
            "format": "markdown",
            "max_tokens": 50000,
            "include_budget_report": true
        }),
    );
    assert_contract_matches("f3_pack_context.json", &pack);

    let control = call_ok(
        &server,
        "get_control_flow",
        json!({
            "symbol_id": "src/domain/user.ts::createUser#function",
            "format": "json"
        }),
    );
    assert_eq!(control["cyclomatic_complexity"], 2);
    assert_contract_matches("f3_control_flow.json", &control);

    let edit_safe = call_ok(
        &server,
        "check_edit_safe",
        json!({ "symbol_id": "src/domain/user.ts::createUser#function" }),
    );
    assert_contract_matches("f3_check_edit_safe.json", &edit_safe);

    let insights = call_ok(&server, "generate_insights_report", json!({}));
    assert!(insights["markdown"]
        .as_str()
        .unwrap()
        .contains("# Project insights"));
    assert!(insights["totals"]["files"].as_i64().unwrap() >= 7);

    let questions = call_ok(&server, "get_suggested_questions", json!({}));
    assert!(questions["total"].as_i64().unwrap() >= 2);

    let security = call_ok(&server, "export_security_context", json!({}));
    assert_eq!(
        security["$schema"],
        "https://skill-scan.dev/schemas/enrichment/v1.json"
    );
    assert!(!security["warnings"].as_array().unwrap().is_empty());

    let package_deps = call_ok(
        &server,
        "get_package_deps",
        json!({ "package": "definitely-not-installed-pkg" }),
    );
    assert_eq!(package_deps["results"], json!([]));
}

#[test]
fn community_and_surprises_are_deterministic() {
    let (_tmp, server) = setup();
    let detected = call_ok(
        &server,
        "detect_communities",
        json!({ "resolution": 1.0, "seed": 0 }),
    );
    assert_contract_matches("f3_detect_communities.json", &detected);

    let communities = call_ok(&server, "get_communities", json!({}));
    assert_contract_matches("f3_get_communities.json", &communities);

    let first_id = communities["communities"][0]["id"].as_i64().unwrap();
    let community = call_ok(&server, "get_community", json!({ "id": first_id }));
    assert_contract_matches("f3_get_community.json", &community);

    let surprises = call_ok(&server, "get_surprises", json!({ "top_n": 5 }));
    assert_contract_matches("f3_get_surprises.json", &surprises);
}

#[test]
fn refactoring_previews_match_contract_snapshots() {
    let (tmp, server) = setup();

    let rename = call_ok(
        &server,
        "plan_refactoring",
        json!({
            "type": "rename",
            "symbol_id": "src/domain/entity.ts::normalizeId#function",
            "new_name": "cleanId"
        }),
    );
    assert_eq!(rename["success"], true);
    assert_eq!(rename["files_modified"].as_array().unwrap().len(), 2);
    assert_contract_matches("f3_plan_rename.json", &rename);

    // Preview must not mutate files on disk.
    let original = std::fs::read_to_string(tmp.join("src/domain/entity.ts")).unwrap();
    assert!(original.contains("normalizeId"));

    let codemod = call_ok(
        &server,
        "apply_codemod",
        json!({
            "pattern": "normalizeId",
            "replacement": "canonicalId",
            "file_pattern": "src/**/*.ts",
            "dry_run": true
        }),
    );
    assert_eq!(codemod["engine_used"], "regex");
    assert_eq!(codemod["dry_run"], true);
    assert!(codemod["total_replacements"].as_i64().unwrap() >= 2);
    assert_contract_matches("f3_apply_codemod_preview.json", &codemod);

    let dead = call_ok(
        &server,
        "remove_dead_code",
        json!({ "symbol_id": "src/domain/entity.ts::unusedHelper#function" }),
    );
    assert_contract_matches("f3_remove_dead_code_preview.json", &dead);

    let move_preview = call_ok(
        &server,
        "plan_refactoring",
        json!({
            "type": "move",
            "source_file": "src/domain/entity.ts",
            "new_path": "src/shared/entity.ts"
        }),
    );
    assert_eq!(move_preview["success"], true);
    assert_eq!(move_preview["tool"], "apply_move");
}

#[test]
fn refactoring_apply_and_rollback_on_temp_copy() {
    let (tmp, server) = setup();
    let renamed = call_ok(
        &server,
        "apply_rename",
        json!({
            "symbol_id": "src/domain/entity.ts::normalizeId#function",
            "new_name": "cleanId",
            "dry_run": false
        }),
    );
    assert_eq!(renamed["success"], true);
    let entity = std::fs::read_to_string(tmp.join("src/domain/entity.ts")).unwrap();
    assert!(entity.contains("cleanId"));
    assert!(!entity.contains("normalizeId"));
    let user = std::fs::read_to_string(tmp.join("src/domain/user.ts")).unwrap();
    assert!(user.contains("cleanId"));
    let _ = std::fs::remove_dir_all(tmp.path());
}

#[test]
fn pins_crud_affects_pagerank() {
    let (_tmp, server) = setup();
    let before = call_ok(&server, "get_pagerank", json!({ "limit": 50 }));
    let score_before = before
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["file"] == "src/domain/user.ts")
        .map(|p| p["score"].as_f64().unwrap_or(0.0))
        .unwrap_or(0.0);

    let pinned = call_ok(
        &server,
        "pin",
        json!({ "file_path": "src/domain/user.ts", "weight": 3.0 }),
    );
    assert_eq!(pinned["ok"], true);
    assert_eq!(pinned["pins"][0]["target_id"], "src/domain/user.ts");

    let listed = call_ok(&server, "list_pins", json!({}));
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["cap"], 50);

    let after = call_ok(&server, "get_pagerank", json!({ "limit": 50 }));
    let score_after = after
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["file"] == "src/domain/user.ts")
        .map(|p| p["score"].as_f64().unwrap_or(0.0))
        .unwrap_or(0.0);
    assert!(
        score_after > score_before || (score_before == 0.0 && score_after == 0.0),
        "pin should boost (or keep) score: {score_before} -> {score_after}"
    );

    let unpinned = call_ok(
        &server,
        "unpin",
        json!({ "file_path": "src/domain/user.ts" }),
    );
    assert_eq!(unpinned, json!({ "ok": true, "deleted": 1 }));
    let listed_after = call_ok(&server, "list_pins", json!({}));
    assert_eq!(listed_after["total"], 0);
}

#[test]
fn deferred_tools_return_explicit_unsupported() {
    let (_tmp, server) = setup();
    for (name, args) in [
        (
            "extract_function",
            json!({
                "file_path": "src/domain/user.ts",
                "start_line": 1,
                "end_line": 1,
                "function_name": "x"
            }),
        ),
        (
            "change_signature",
            json!({
                "symbol_id": "src/domain/user.ts::createUser#function",
                "changes": [{ "add_param": { "name": "x" } }]
            }),
        ),
        (
            "apply_move",
            json!({
                "symbol_id": "src/domain/user.ts::createUser#function",
                "target_file": "src/domain/entity.ts"
            }),
        ),
        ("get_diagnostics", json!({})),
        (
            "plan_refactoring",
            json!({ "type": "signature", "symbol_id": "x", "changes": [] }),
        ),
    ] {
        let err = call(&server, name, args).expect_err(name);
        assert_eq!(err.code(), "unsupported", "{name}: {err}");
    }
}

#[test]
fn argument_validation_errors() {
    let (_tmp, server) = setup();
    for (name, args) in [
        ("get_implementations", json!({})),
        ("get_type_hierarchy", json!({})),
        ("get_import_graph", json!({})),
        ("check_duplication", json!({})),
        ("get_community", json!({})),
        ("verify_docs", json!({})),
        ("plan_refactoring", json!({})),
        ("pack_context", json!({})),
        ("apply_rename", json!({ "symbol_id": "x" })),
    ] {
        let err = call(&server, name, args).expect_err(name);
        assert_eq!(err.code(), "invalid_input", "{name}: {err}");
    }
    let err = call(&server, "get_pagerank", json!({ "limit": 999 })).expect_err("limit range");
    assert_eq!(err.code(), "invalid_input");
}

#[test]
fn non_git_projects_report_graceful_git_fallbacks() {
    let (_tmp, server) = setup();
    let refresh = call_ok(&server, "refresh_co_changes", json!({}));
    assert_eq!(refresh["status"], "completed");
    assert_eq!(refresh["pairs_stored"], 0);

    let co_changes = call_ok(
        &server,
        "get_co_changes",
        json!({ "file": "src/domain/user.ts" }),
    );
    assert_eq!(co_changes["coChanges"], json!([]));
    assert!(co_changes["_warnings"].is_array());

    let owners = call_ok(
        &server,
        "get_code_owners",
        json!({ "file_paths": ["src/domain/user.ts"] }),
    );
    assert!(owners["message"].as_str().is_some());

    let symbol_owners = call_ok(
        &server,
        "get_symbol_owners",
        json!({ "symbol_id": "src/domain/user.ts::createUser#function" }),
    );
    assert!(symbol_owners["message"].as_str().is_some());

    let trend = call_ok(
        &server,
        "get_complexity_trend",
        json!({ "file_path": "src/domain/user.ts" }),
    );
    assert!(trend["message"].as_str().is_some());

    let coupling_trend = call_ok(
        &server,
        "get_coupling_trend",
        json!({ "file_path": "src/domain/user.ts" }),
    );
    assert!(coupling_trend["message"].as_str().is_some());

    let symbol_trend = call_ok(
        &server,
        "get_symbol_complexity_trend",
        json!({ "symbol_id": "src/domain/user.ts::createUser#function" }),
    );
    assert!(symbol_trend["message"].as_str().is_some());

    let changed = call(&server, "get_changed_symbols", json!({ "since": "HEAD" }))
        .expect_err("not a git repo");
    assert_eq!(changed.code(), "invalid_input");

    let branches = call(&server, "compare_branches", json!({ "branch": "feature" }))
        .expect_err("not a git repo");
    assert_eq!(branches.code(), "invalid_input");
}

#[test]
fn git_backed_quality_and_trend_tools() {
    use std::process::Command;
    use trace_testkit::write_file;

    let tmp = TempDir::new("f3-git");
    let repo = tmp.path().join("repo");
    write_file(
        &repo,
        "src/a.ts",
        "export function alpha(value: string): string {\n  return value.trim();\n}\n",
    );
    write_file(
        &repo,
        "src/b.ts",
        "import { alpha } from './a';\n\nexport function beta(value: string): string {\n  return alpha(value);\n}\n",
    );
    let options = IndexOptions::new(&repo, tmp.db_path());
    index_repository(&options).unwrap();

    let git = |args: &[&str]| {
        let status = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test User")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test User")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    let git_out = |args: &[&str]| -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .expect("run git");
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "initial"]);
    let first = git_out(&["rev-parse", "HEAD"]);

    write_file(
        &repo,
        "src/a.ts",
        "export function alpha(value: string): string {\n  if (!value) {\n    return '';\n  }\n  return value.trim();\n}\n",
    );
    write_file(
        &repo,
        "src/b.ts",
        "import { alpha } from './a';\n\nexport function beta(value: string): string {\n  return alpha(value).toUpperCase();\n}\n",
    );
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "change both"]);
    let second = git_out(&["rev-parse", "HEAD"]);

    // Reindex so symbol spans reflect the second commit.
    index_repository(&options).unwrap();
    let server = Server::new(&repo, tmp.db_path()).unwrap();

    let refresh = call_ok(&server, "refresh_co_changes", json!({}));
    assert_eq!(refresh["status"], "completed");
    assert!(refresh["pairs_stored"].as_i64().unwrap() >= 1);

    let co = call_ok(
        &server,
        "get_co_changes",
        json!({ "file": "src/a.ts", "min_count": 1 }),
    );
    let co_changes = co["coChanges"].as_array().unwrap();
    assert!(co_changes.iter().any(|c| c["file"] == "src/b.ts"));

    let changed = call_ok(
        &server,
        "get_changed_symbols",
        json!({ "since": second, "until": second }),
    );
    assert_eq!(changed["changedFiles"], 0);

    let changed = call_ok(
        &server,
        "get_changed_symbols",
        json!({ "since": first, "until": "HEAD" }),
    );
    assert!(changed["changedFiles"].as_i64().unwrap() >= 2);
    let symbols = changed["changedSymbols"].as_array().unwrap();
    assert!(symbols
        .iter()
        .any(|s| s["symbolId"] == "src/a.ts::alpha#function"));

    let owners = call_ok(
        &server,
        "get_code_owners",
        json!({ "file_paths": ["src/a.ts"] }),
    );
    assert!(owners[0]["owners"]
        .as_array()
        .unwrap()
        .iter()
        .any(|o| o["author"] == "Test User"));

    let symbol_owners = call_ok(
        &server,
        "get_symbol_owners",
        json!({ "symbol_id": "src/a.ts::alpha#function" }),
    );
    assert!(!symbol_owners["owners"].as_array().unwrap().is_empty());
    assert!(symbol_owners["total_lines"].as_i64().unwrap() >= 1);

    let complexity_trend = call_ok(
        &server,
        "get_complexity_trend",
        json!({ "file_path": "src/a.ts", "snapshots": 3 }),
    );
    assert!(
        complexity_trend["current"]["max_cyclomatic"]
            .as_i64()
            .unwrap()
            >= 2
    );
    assert!(!complexity_trend["historical"]
        .as_array()
        .unwrap()
        .is_empty());

    let symbol_trend = call_ok(
        &server,
        "get_symbol_complexity_trend",
        json!({ "symbol_id": "src/a.ts::alpha#function", "snapshots": 3 }),
    );
    assert!(symbol_trend["current"]["cyclomatic"].as_i64().unwrap() >= 2);
    assert!(!symbol_trend["historical"].as_array().unwrap().is_empty());

    let coupling_trend = call_ok(
        &server,
        "get_coupling_trend",
        json!({ "file_path": "src/a.ts", "snapshots": 3 }),
    );
    assert!(coupling_trend["current"]["ca"].as_i64().unwrap() >= 1);
}

#[test]
fn review_fixes_pack_context_redacts_env_when_uncompressed() {
    let (tmp, server) = setup();
    trace_testkit::write_file(
        tmp.path(),
        ".env",
        "API_KEY=supersecretvalue\nDATABASE_URL=postgres://user:pass@host/db\nEMPTY=\n# comment\nBAD LINE WITHOUT EQUALS\n",
    );
    server
        .context()
        .store
        .connection()
        .execute(
            "INSERT INTO files (path, language, indexed_at, gitignored) VALUES (?1, 'env', datetime('now'), 0)",
            [".env"],
        )
        .unwrap();
    let packed = call_ok(
        &server,
        "pack_context",
        json!({
            "scope": "project",
            "format": "markdown",
            "include": ["source"],
            "compress": false,
            "max_tokens": 50000
        }),
    );
    let content = packed["content"].as_str().unwrap();
    assert!(content.contains("API_KEY=<string>"), "{content}");
    assert!(content.contains("DATABASE_URL=<string:url>"), "{content}");
    assert!(content.contains("EMPTY=<empty>"), "{content}");
    assert!(!content.contains("supersecretvalue"), "{content}");
    assert!(!content.contains("user:pass"), "{content}");
    assert!(content.contains("# <redacted>"), "{content}");
}

#[test]
fn pack_context_feature_markdown_uses_ts_file_sections() {
    let (_tmp, server) = setup();
    let packed = call_ok(
        &server,
        "pack_context",
        json!({
            "scope": "feature",
            "query": "createUser",
            "format": "markdown",
            "max_tokens": 8000,
            "include": ["outlines", "source"],
            "compress": false
        }),
    );
    assert_eq!(packed["sections"], json!(["header", "outlines", "source"]));
    assert_eq!(packed["files_included"], 1);
    let content = packed["content"].as_str().unwrap();
    assert!(
        content.starts_with(
            "# Context Pack: feature — \"createUser\"\n\n## Outlines\n### src/domain/user.ts\n"
        ),
        "{content}"
    );
    assert!(
        content.contains("  function createUser(email: string): UserEntity"),
        "{content}"
    );
    assert!(
        content.contains("## Source Code\n### src/domain/user.ts\n```\n"),
        "{content}"
    );
    assert!(content.contains("export function createUser"), "{content}");
    assert!(!content.contains("\n## src/domain/user.ts"), "{content}");
}

#[test]
fn pack_context_section_order_matches_ts() {
    let (_tmp, server) = setup();
    let packed = call_ok(
        &server,
        "pack_context",
        json!({
            "scope": "project",
            "format": "markdown",
            "max_tokens": 50000,
            "include": ["outlines", "source", "routes", "models", "dependencies", "tests"],
            "compress": false
        }),
    );
    assert_eq!(
        packed["sections"],
        json!([
            "header",
            "outlines",
            "source",
            "models",
            "dependencies",
            "tests"
        ])
    );
    let content = packed["content"].as_str().unwrap();
    let models = content.find("## Data Models").expect("models section");
    let dependencies = content
        .find("## Key Dependencies (by importance)")
        .expect("dependencies section");
    let tests = content.find("## Test Files").expect("tests section");
    assert!(
        models < dependencies && dependencies < tests,
        "TS order is models -> dependencies -> tests: {content}"
    );
}

#[test]
fn review_fixes_export_security_context_utf8_boundary_is_safe() {
    let tmp = TempDir::new("f3-utf8");
    let repo = tmp.path().join("repo");
    let mut content = String::from(".tool('x')");
    // Make byte offset 8000 land inside a 4-byte emoji.
    while content.len() < 7999 {
        content.push('a');
    }
    content.push('😀');
    content.push_str("bbbb");
    trace_testkit::write_file(&repo, "src/server.ts", &content);
    let options = IndexOptions::new(&repo, tmp.db_path());
    index_repository(&options).unwrap();
    let server = Server::new(&repo, tmp.db_path()).unwrap();
    let result = call_ok(&server, "export_security_context", json!({}));
    let registrations = result["tool_registrations"].as_array().unwrap();
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0]["name"], "x");
}

#[test]
fn review_fixes_generate_docs_html_escapes_repo_names() {
    let tmp = TempDir::new("f3-html");
    let repo = tmp.path().join("evil<script>x");
    trace_testkit::write_file(
        &repo,
        "src/app.ts",
        "export function hello(): string {\n  return 'hi';\n}\n",
    );
    let options = IndexOptions::new(&repo, tmp.db_path());
    index_repository(&options).unwrap();
    let server = Server::new(&repo, tmp.db_path()).unwrap();
    let docs = call_ok(
        &server,
        "generate_docs",
        json!({ "format": "html", "sections": ["overview"] }),
    );
    let content = docs["content"].as_str().unwrap();
    assert!(content.contains("&lt;script&gt;"), "{content}");
    assert!(!content.contains("<script>"), "{content}");
}

#[test]
fn review_fixes_file_move_failure_leaves_importers_untouched() {
    let (tmp, server) = setup();
    trace_testkit::write_file(tmp.path(), "src/blocker", "not a directory\n");
    let before = std::fs::read_to_string(tmp.join("src/domain/user.ts")).unwrap();
    let err = call(
        &server,
        "apply_move",
        json!({
            "source_file": "src/domain/entity.ts",
            "new_path": "src/blocker/entity.ts",
            "dry_run": false
        }),
    )
    .expect_err("target parent is a regular file");
    assert_eq!(err.code(), "io_error");
    let after = std::fs::read_to_string(tmp.join("src/domain/user.ts")).unwrap();
    assert_eq!(
        before, after,
        "importer must not be rewritten before the move"
    );
    assert!(tmp.join("src/domain/entity.ts").exists());
    assert!(!tmp.join("src/blocker/entity.ts").exists());
}

#[test]
fn review_fixes_env_lone_quote_does_not_panic() {
    let (tmp, server) = setup();
    trace_testkit::write_file(tmp.path(), ".env", "API_KEY=abc\nLONE=\"\nAFTER=value\n");
    server
        .context()
        .store
        .connection()
        .execute(
            "INSERT INTO files (path, language, indexed_at, gitignored) VALUES (?1, 'env', datetime('now'), 0)",
            [".env"],
        )
        .unwrap();
    let packed = call_ok(
        &server,
        "pack_context",
        json!({
            "scope": "project",
            "format": "markdown",
            "include": ["source"],
            "compress": false,
            "max_tokens": 50000
        }),
    );
    let content = packed["content"].as_str().unwrap();
    assert!(content.contains("API_KEY=<string>"), "{content}");
    assert!(content.contains("LONE=<empty>"), "{content}");
    assert!(!content.contains("AFTER=value"), "{content}");
}
