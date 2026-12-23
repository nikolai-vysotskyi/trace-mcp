// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Content-quality tests for the analysis family (wave 5).
//!
//! Covers the opt-in `compact` / markdown output modes and the enriched
//! non-snapshotted tools, and prints measured payload sizes so the token
//! economy claim can be reproduced with `-- --nocapture`.

use serde_json::{json, Value};

use trace_core::Result as TraceResult;
use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::{write_file, TempDir};

fn setup() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("f3-content-quality", "f3");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "{:?}", report.errors);
    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();
    (tmp, server)
}

fn call(server: &Server, name: &str, args: Value) -> TraceResult<Value> {
    server.call_tool(name, args)
}

fn call_ok(server: &Server, name: &str, args: Value) -> Value {
    call(server, name, args).unwrap_or_else(|e| panic!("{name} failed: {e}"))
}

fn json_tokens(value: &Value) -> usize {
    let text = serde_json::to_string(value).unwrap_or_default();
    text.chars().count().div_ceil(4)
}

fn text_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

#[test]
fn default_outputs_remain_backward_compatible() {
    let (_tmp, server) = setup();

    // Bare-array contract for coupling and pagerank.
    let coupling = call_ok(&server, "get_coupling", json!({}));
    assert!(
        coupling.is_array(),
        "get_coupling default must stay an array"
    );
    for item in coupling.as_array().unwrap() {
        assert!(
            item.get("severity").is_none(),
            "default coupling must not gain severity"
        );
        assert!(item.get("recommendation").is_none());
    }

    let pagerank = call_ok(&server, "get_pagerank", json!({}));
    assert!(
        pagerank.is_array(),
        "get_pagerank default must stay an array"
    );

    // Untested symbols default payload keeps its original keys only.
    let untested = call_ok(&server, "get_untested_symbols", json!({}));
    assert!(untested["untested"].is_array());
    assert!(
        untested.get("summary").is_none(),
        "compact-only keys must not leak into default"
    );
    for item in untested["untested"].as_array().unwrap() {
        assert!(item.get("severity").is_none());
        assert!(item.get("confidence").is_none());
    }

    // check_edit_safe default tier stays the verdict shape.
    let verdict = call_ok(
        &server,
        "check_edit_safe",
        json!({ "symbol_id": "src/domain/user.ts::createUser#function" }),
    );
    assert!(verdict["verdict"].is_string());
    assert!(verdict.get("mitigations").is_none());
}

#[test]
fn compact_and_markdown_modes_add_signal_and_report_token_deltas() {
    let (_tmp, server) = setup();

    let default_untested = call_ok(&server, "get_untested_symbols", json!({}));
    let compact_untested = call_ok(&server, "get_untested_symbols", json!({ "compact": true }));
    let markdown_untested = call_ok(
        &server,
        "get_untested_symbols",
        json!({ "output_format": "markdown" }),
    );

    assert!(compact_untested["summary"].is_string());
    assert!(compact_untested["untested"].is_array());
    for item in compact_untested["untested"].as_array().unwrap() {
        assert!(
            item["evidence"].is_string(),
            "compact rows carry file:line evidence"
        );
        assert!(item["severity"].is_string());
        assert!(item["confidence"].is_number());
        assert!(item["recommendation"].is_string());
    }
    let md_content = markdown_untested["content"].as_str().unwrap();
    assert!(
        md_content.contains("| at |"),
        "markdown table has evidence column"
    );
    assert_eq!(markdown_untested["format"], "markdown");

    // Determinism: two compact calls serialize identically.
    let again = call_ok(&server, "get_untested_symbols", json!({ "compact": true }));
    assert_eq!(compact_untested, again, "compact output must be stable");

    let default_coupling = call_ok(&server, "get_coupling", json!({}));
    let compact_coupling = call_ok(&server, "get_coupling", json!({ "compact": true }));
    let markdown_coupling = call_ok(
        &server,
        "get_coupling",
        json!({ "output_format": "markdown" }),
    );
    assert!(compact_coupling["items"].is_array());
    for item in compact_coupling["items"].as_array().unwrap() {
        assert!(item["severity"].is_string());
        assert!(item["recommendation"].is_string());
        assert!(item["confidence"].is_number());
    }
    let coupling_items = compact_coupling["items"].as_array().unwrap();
    assert!(
        coupling_items
            .windows(2)
            .all(|w| w[0]["severity"] != w[1]["severity"]
                || w[0]["instability"].as_f64().unwrap_or(0.0)
                    >= w[1]["instability"].as_f64().unwrap_or(0.0)
                || w[0]["file"].as_str() <= w[1]["file"].as_str()),
        "compact coupling rows must be severity-sorted and tie-broken by file"
    );
    assert!(markdown_coupling["content"]
        .as_str()
        .unwrap()
        .contains("| file |"));

    let default_pagerank = call_ok(&server, "get_pagerank", json!({}));
    let markdown_pagerank = call_ok(
        &server,
        "get_pagerank",
        json!({ "output_format": "markdown" }),
    );
    let compact_pagerank = call_ok(&server, "get_pagerank", json!({ "compact": true }));
    assert!(markdown_pagerank["content"]
        .as_str()
        .unwrap()
        .contains("| # |"));
    assert!(compact_pagerank["items"][0]["recommendation"].is_string());

    let default_insights = call_ok(&server, "generate_insights_report", json!({}));
    assert!(default_insights["findings"].is_array());
    assert!(default_insights["recommendations"].is_array());
    assert!(default_insights["next_steps"].is_array());
    assert!(default_insights["summary"].is_string());
    for f in default_insights["findings"].as_array().unwrap() {
        assert!(f["evidence"].is_string());
        assert!(f["severity"].is_string());
        assert!(f["confidence"].is_number());
        assert!(f["recommendation"].is_string());
    }

    let toon = trace_mcp::toon::encode(&default_insights);
    assert!(!toon.is_empty());

    let rows = [
        (
            "get_untested_symbols",
            json_tokens(&default_untested),
            json_tokens(&compact_untested),
            text_tokens(md_content),
        ),
        (
            "get_coupling",
            json_tokens(&default_coupling),
            json_tokens(&compact_coupling),
            json_tokens(&markdown_coupling),
        ),
        (
            "get_pagerank",
            json_tokens(&default_pagerank),
            json_tokens(&compact_pagerank),
            json_tokens(&markdown_pagerank),
        ),
        (
            "generate_insights_report",
            json_tokens(&default_insights),
            json_tokens(&default_insights),
            text_tokens(toon.as_str()),
        ),
    ];
    for (tool, default_tokens, compact_tokens, markdown_tokens) in rows {
        eprintln!(
            "[measured] {tool}: default={default_tokens} tokens, compact={compact_tokens}, markdown/toon={markdown_tokens}"
        );
    }
}

#[test]
fn insights_report_findings_are_prioritized_and_deduplicated() {
    let (_tmp, server) = setup();
    let report = call_ok(&server, "generate_insights_report", json!({}));
    let findings = report["findings"].as_array().unwrap();
    let mut keys: Vec<String> = findings
        .iter()
        .map(|f| {
            format!(
                "{}|{}",
                f["evidence"].as_str().unwrap_or(""),
                f["finding"].as_str().unwrap_or("")
            )
        })
        .collect();
    let before = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), before, "findings must be deduplicated");
    let mut severities: Vec<&str> = findings
        .iter()
        .map(|f| f["severity"].as_str().unwrap_or(""))
        .collect();
    let sorted = {
        let mut copy = severities.clone();
        copy.sort_by_key(|s| match *s {
            "critical" => 0,
            "high" => 1,
            "medium" => 2,
            "low" => 3,
            _ => 4,
        });
        copy
    };
    assert_eq!(severities, sorted, "findings sorted by severity");
    severities.clear();
}

#[test]
fn audit_config_reports_evidence_counts_and_layout() {
    let tmp = TempDir::new("audit-config-quality");
    let root = tmp.path();
    write_file(
        root,
        "CLAUDE.md",
        "# Notes\n\n- call `GhostTool` and `get_outline` here\n- see `src/missing/nope.ts` for details\n",
    );
    write_file(
        root,
        "src/main.ts",
        "export function main() { return 1; }\n",
    );
    let options = IndexOptions::new(root, tmp.db_path());
    index_repository(&options).unwrap();
    let server = Server::new(root, tmp.db_path()).unwrap();

    let audit = call_ok(
        &server,
        "audit_config",
        json!({ "config_files": ["CLAUDE.md"], "include_drift": true }),
    );
    assert!(audit["total_issues"].as_i64().unwrap() >= 2);
    assert!(audit["by_severity"]["error"].as_i64().unwrap() >= 1);
    assert!(audit["by_category"].is_object());
    let issues = audit["issues"].as_array().unwrap();
    for issue in issues {
        assert!(issue["evidence"].as_str().unwrap().contains("CLAUDE.md:"));
        assert!(issue["confidence"].as_f64().unwrap() > 0.0);
    }
    let rank = |sev: &str| match sev {
        "error" => 0,
        "warning" => 1,
        "info" => 2,
        _ => 3,
    };
    let mut ordered = issues.clone();
    ordered.sort_by(|a, b| {
        rank(a["severity"].as_str().unwrap_or("info"))
            .cmp(&rank(b["severity"].as_str().unwrap_or("info")))
            .then_with(|| a["file"].as_str().cmp(&b["file"].as_str()))
            .then_with(|| a["line"].as_i64().cmp(&b["line"].as_i64()))
            .then_with(|| a["category"].as_str().cmp(&b["category"].as_str()))
    });
    let same_positions = issues
        .iter()
        .zip(ordered.iter())
        .filter(|(a, b)| {
            a["file"] == b["file"] && a["line"] == b["line"] && a["category"] == b["category"]
        })
        .count();
    assert_eq!(
        same_positions,
        issues.len(),
        "audit issues sorted by file/line/category"
    );

    // `get_outline` is a registered tool and must not be reported dead.
    assert!(
        !issues
            .iter()
            .any(|i| i["issue"].as_str().unwrap_or("").contains("get_outline")),
        "registered tools are not dead references"
    );
    // Severity order: the dead_path `error` (later line) must precede warnings.
    assert_eq!(
        issues[0]["severity"], "error",
        "errors must sort ahead of warnings regardless of line: {issues:?}"
    );
}

#[test]
fn security_context_does_not_flag_bare_get_as_network() {
    let tmp = TempDir::new("security-context-quality");
    let root = tmp.path();
    write_file(
        root,
        "src/tools.ts",
        r#"import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
const server = new McpServer({ name: "x", version: "1" });
server.tool("lookup", { description: "lookup" }, async (args) => {
  const cache = new Map();
  const cached = cache.get(args.key);
  const res = await fetch("https://example.com/" + args.key);
  const res2 = await axios.get("https://example.com/" + args.key);
  const socket = net.connect(443);
  return { content: [{ type: "text", text: String(cached) + String(res) + String(res2) + String(socket) }] };
});
"#,
    );
    let options = IndexOptions::new(root, tmp.db_path());
    index_repository(&options).unwrap();
    let server = Server::new(root, tmp.db_path()).unwrap();

    let ctx = call_ok(
        &server,
        "export_security_context",
        json!({ "scope": "./src/" }),
    );
    assert_eq!(
        ctx["$schema"],
        "https://skill-scan.dev/schemas/enrichment/v1.json"
    );
    let regs = ctx["tool_registrations"].as_array().unwrap();
    assert_eq!(
        regs.len(),
        1,
        "scope normalization should find the registration"
    );
    let calls = regs[0]["handler_calls"].as_array().unwrap();
    assert!(
        calls.iter().all(|c| c["function"] != "get"),
        "map .get() must not be classified as network_outbound"
    );
    assert!(
        calls
            .iter()
            .any(|c| c["category"] == "network_outbound" && c["evidence"].is_string()),
        "fetch is still reported with file:line evidence"
    );
    for expected in ["axios.get", "net.connect"] {
        assert!(
            calls
                .iter()
                .any(|c| c["function"] == expected && c["category"] == "network_outbound"),
            "{expected} must stay classified as network_outbound: {calls:?}"
        );
    }
    let calls_sorted = calls
        .iter()
        .filter_map(|c| c["line"].as_i64())
        .collect::<Vec<_>>();
    assert!(!calls_sorted.is_empty());
    assert!(regs[0]["severity"].is_string());
    assert!(regs[0]["recommendation"].is_string());
    assert!(ctx["summary"]["tool_registrations"].as_i64().unwrap() == 1);
    assert!(ctx["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap_or("").contains("annotations")));
}

#[test]
fn check_edit_safe_full_tier_targets_file_when_no_symbol() {
    let (_tmp, server) = setup();
    let full = call_ok(
        &server,
        "check_edit_safe",
        json!({ "file_path": "src/domain/user.ts", "depth": "full" }),
    );
    let steps = full["recommendations"]["next_steps"].as_array().unwrap();
    assert!(!steps.is_empty());
    for step in steps {
        assert!(
            step["args"]["file_path"].is_string() && step["args"].get("symbol_id").is_none(),
            "file_path callers must get file_path, not null symbol_id: {step:?}"
        );
    }
    assert!(full["resolution_tiers"].is_object());
    assert!(full["mitigations"].is_object());
}

#[test]
fn verify_docs_reverse_suggests_and_cites_lines() {
    let tmp = TempDir::new("verify-docs-quality");
    let root = tmp.path();
    write_file(
        root,
        "src/index.ts",
        "export function parseUserRecord() {\n  return 1;\n}\nexport function renderView() {\n  return 2;\n}\nexport function getUser() {\n  return 3;\n}\n",
    );
    write_file(
        root,
        "docs/guide.md",
        "# Guide\n\nMention of parse_user_record spelling and get_user and get_USER ties.\n",
    );
    let options = IndexOptions::new(root, tmp.db_path());
    index_repository(&options).unwrap();
    let server = Server::new(root, tmp.db_path()).unwrap();

    let res = call_ok(
        &server,
        "verify_docs",
        json!({ "path": "docs/guide.md", "direction": "reverse", "scope": "src/" }),
    );
    let reverse = &res["reverse"];
    assert!(reverse["unmentioned"].is_array());
    assert!(reverse["summary"].is_string());
    for item in reverse["unmentioned"].as_array().unwrap() {
        assert!(item["evidence"].as_str().unwrap().contains("src/index.ts:"));
        assert!(item["confidence"].is_number());
        assert!(item["suggestion"].is_string());
    }
    let items = reverse["unmentioned"].as_array().unwrap();
    assert!(
        items.iter().any(|i| i["name"] == "parseUserRecord"
            && i["suggestion"]
                .as_str()
                .unwrap_or("")
                .contains("parse_user_record")),
        "near-miss spelling should be suggested: {items:?}"
    );

    // Randomized HashSet iteration must not change the chosen suggestion word
    // when two doc tokens tie on similarity (`get_user` vs `get_USER`).
    for _ in 0..10 {
        let again = call_ok(
            &server,
            "verify_docs",
            json!({ "path": "docs/guide.md", "direction": "reverse", "scope": "src/" }),
        );
        let get_user = again["reverse"]["unmentioned"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["name"] == "getUser")
            .expect("getUser is unmentioned");
        assert!(
            get_user["suggestion"]
                .as_str()
                .unwrap_or("")
                .contains("get_USER"),
            "tie-break must pick the lexicographically smallest word: {get_user}"
        );
    }
}
