// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Offline differential check: Rust responses on the shared fixture repo are
//! compared against the recorded TS 3.48.1 responses, normalized for volatile
//! fields and checked against the committed baseline.

use trace_conformance::differential::{
    execute_differential, DifferentialOptions, DifferentialOutcome,
};
use trace_conformance::paths::{default_recorded_ts, resolve_rust_bin};

fn rust_bin() -> std::path::PathBuf {
    resolve_rust_bin(None).expect("locate/build trace binary")
}

#[test]
fn differential_recorded_ts_matches_baseline_and_reports_divergences() {
    let mut options = DifferentialOptions::defaults(rust_bin());
    options.recorded = Some(default_recorded_ts());
    options.update_baseline = std::env::var_os("UPDATE_CONTRACTS").is_some();
    let outcome = execute_differential(&options).expect("differential should run");
    let DifferentialOutcome::Completed { report, baseline } = outcome else {
        panic!("recorded differential must not be skipped");
    };

    assert!(
        report.gate.passed,
        "differential gate failed: {:?}",
        report.gate.failures
    );
    assert!(
        report.gate.baseline_drift.is_empty(),
        "baseline drift: {:?}",
        report.gate.baseline_drift
    );
    assert!(report.gate.baseline_checked);
    assert_eq!(report.mode, "recorded");
    assert_eq!(report.fixture, "wp-l/shared-repo");
    assert_eq!(report.ts_version.as_deref(), Some("3.48.1"));
    assert_eq!(
        report.rust_version.as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );

    // WP-G instructions/capabilities now match the recorded TS baseline.
    assert_eq!(report.initialize.status, "pass");
    assert!(report.initialize.categories.is_empty());
    assert_eq!(report.tools_list.status, "gap");
    assert_eq!(report.tools_list.shared_tools.len(), 56);
    for shared in [
        "get_outline",
        "get_symbol",
        "search",
        "find_usages",
        "get_call_graph",
        "get_tests_for",
        "search_text",
        "get_index_health",
        "get_dead_code",
        "check_rename",
        "self_audit",
        "check_quality_gates",
        "apply_codemod",
        "remove_dead_code",
        "get_feature_context",
        "suggest_queries",
    ] {
        assert!(
            report.tools_list.shared_tools.iter().any(|t| t == shared),
            "expected shared tool {shared}"
        );
    }
    assert!(report.tools_list.ts_only_tools.is_empty());
    // WP-G applies the standard preset, so only registered standard-surface
    // tools outside the TS fixture remain Rust-only.
    assert_eq!(report.tools_list.rust_only_tools.len(), 6);
    for rust_only in [
        "get_component_tree",
        "get_event_graph",
        "get_model_context",
        "get_request_flow",
        "get_schema",
        "verify_patch",
    ] {
        assert!(
            report
                .tools_list
                .rust_only_tools
                .iter()
                .any(|t| t == rust_only),
            "expected Rust-only tool {rust_only}"
        );
    }

    // All 8 shared-matrix calls match outcomes (success/error), with payload
    // parity gaps reported for the slice's known divergences.
    assert_eq!(report.summary.total_calls, 8);
    assert_eq!(report.exchanges.len(), 8);
    assert_eq!(report.summary.failures, 0);
    assert!(report.summary.gaps >= 6);
    for exchange in &report.exchanges {
        assert_eq!(
            exchange.golden_outcome, exchange.rust_outcome,
            "outcome mismatch for {}: {}",
            exchange.id, exchange.id
        );
        assert_ne!(
            exchange.status, "fail",
            "failed {}: {:?}",
            exchange.id, exchange.message
        );
    }
    for category in [
        "search_parity_gap",
        "outline_parity_gap",
        "symbol_parity_gap",
        "error_payload_diff",
    ] {
        assert!(
            report
                .summary
                .gap_counts
                .get(category)
                .copied()
                .unwrap_or(0)
                > 0,
            "expected differential gap category {category}"
        );
    }

    assert_eq!(baseline.summary.total_calls, 8);
    assert_eq!(baseline.shared_tools.len(), 56);
    assert!(baseline.ts_only_tools.is_empty());
    assert_eq!(baseline.rust_only_tools.len(), 6);
    let baseline_json = serde_json::to_string(&baseline).unwrap();
    assert!(!baseline_json.contains("/private/var/folders"));
    assert!(!baseline_json.contains("/Users/"));
}
