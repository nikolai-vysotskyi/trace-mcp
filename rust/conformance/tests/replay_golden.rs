// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end replay of the recorded golden wire fixture against the real Rust
//! binary, checked against the committed baseline snapshot.

use std::collections::BTreeMap;

use trace_conformance::paths::resolve_rust_bin;
use trace_conformance::replay::{execute_replay, ReplayOptions};

fn rust_bin() -> std::path::PathBuf {
    resolve_rust_bin(None).expect("locate/build trace binary")
}

#[test]
fn golden_wire_replay_matches_baseline_and_reports_gaps() {
    let mut options = ReplayOptions::defaults(rust_bin());
    options.update_baseline = std::env::var_os("UPDATE_CONTRACTS").is_some();
    let outcome = execute_replay(&options).expect("replay should run");
    let report = &outcome.report;

    assert!(
        report.gate.passed,
        "replay gate failed: {:?}",
        report.gate.failures
    );
    assert!(
        report.gate.baseline_drift.is_empty(),
        "baseline drift: {:?}",
        report.gate.baseline_drift
    );
    assert!(report.gate.baseline_checked);

    // Fixture + golden contract validation ran.
    assert_eq!(report.golden.records, 66);
    assert_eq!(report.golden.sessions.len(), 6);
    assert!(report
        .golden
        .contract_checks
        .iter()
        .any(|check| check.contains("server-contract.server_identity")));
    assert!(report
        .golden
        .contract_checks
        .iter()
        .any(|check| check.contains("golden-mcp-schemas.presets.standard")));
    // WP-B1 added Python and WP-B4 added PHP extras: all 15 TS/PHP/Python
    // files index; only package.json remains unsupported.
    assert_eq!(report.fixture.files_indexed, 15);
    assert_eq!(report.fixture.files_unsupported, 1);
    assert_eq!(report.fixture.symbols_indexed, 56);

    // Navigation + memory + framework/advanced + core/projects/git +
    // analysis/quality/refactoring families are advertised.
    assert_eq!(report.summary.rust_tools.len(), 193);
    assert_eq!(
        report
            .summary
            .rust_tools
            .iter()
            .take(3)
            .map(String::as_str)
            .collect::<Vec<_>>(),
        vec!["get_outline", "get_symbol", "search"]
    );
    for tool in [
        "get_related_symbols",
        "get_wake_up",
        "find_usages",
        "get_component_tree",
        "search_text",
        "get_index_health",
        "call_project_tool",
        "check_rename",
        "self_audit",
        "check_quality_gates",
        "apply_codemod",
    ] {
        assert!(
            report.summary.rust_tools.iter().any(|name| name == tool),
            "expected {tool} to be advertised"
        );
    }
    assert_eq!(report.rust_version.as_deref(), Some("3.48.1"));

    // Unported tools in the golden surface remain explicitly unsupported.
    let unsupported = &report.summary.unsupported_tools;
    assert_eq!(unsupported.len(), 3);
    for tool in ["batch", "get_feature_context", "suggest_queries"] {
        assert!(
            unsupported.iter().any(|name| name == tool),
            "expected {tool} to be listed as unsupported"
        );
    }
    for tool in [
        "get_outline",
        "get_symbol",
        "search",
        "get_wake_up",
        "find_usages",
        "get_component_tree",
        "get_env_vars",
        "get_dead_code",
        "check_rename",
        "self_audit",
        "check_quality_gates",
        "apply_codemod",
    ] {
        assert!(!unsupported.iter().any(|name| name == tool));
    }

    // No hard failures; known gaps are categorized.
    assert_eq!(report.summary.failures, 0);
    assert_eq!(report.summary.total_exchanges, 66);
    assert!(report.summary.gaps > 40);
    let gaps: &BTreeMap<String, usize> = &report.summary.gap_counts;
    for category in [
        "initialize_capabilities_diff",
        "initialize_instructions_diff",
        "tool_schema_diff",
        "unsupported_tool",
        "unsupported_tools",
        "preset_not_implemented",
        "search_parity_gap",
        "outline_parity_gap",
        "symbol_parity_gap",
        "error_payload_diff",
    ] {
        assert!(
            gaps.get(category).copied().unwrap_or(0) > 0,
            "expected gap category {category} in {gaps:?}"
        );
    }
    assert_eq!(gaps.get("unsupported_tools"), Some(&5));

    // Baseline snapshot records the same unsupported surface and exchange
    // count, and is free of machine-specific paths.
    assert_eq!(
        outcome.baseline.unsupported_tools,
        report.summary.unsupported_tools
    );
    assert_eq!(outcome.baseline.golden_records, 66);
    let baseline_json = serde_json::to_string(&outcome.baseline).unwrap();
    assert!(!baseline_json.contains("/private/var/folders"));
    assert!(!baseline_json.contains("/Users/"));
}
