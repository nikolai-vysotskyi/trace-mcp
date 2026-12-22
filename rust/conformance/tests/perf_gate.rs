// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Smoke test for the perf gate on a tiny generated corpus without the TS CLI:
//! absolute budgets and skipped ratio checks are verified.

use trace_conformance::paths::resolve_rust_bin;
use trace_conformance::perf::{execute_perf, PerfOptions};

#[test]
fn perf_gate_smoke_runs_without_ts_baseline() {
    let mut options = PerfOptions::defaults(resolve_rust_bin(None).expect("locate/build trace"));
    options.runs = Some(1);
    options.corpus_copies = Some(2);
    options.ts_cli = None;
    let report = execute_perf(&options).expect("perf gate should run");
    assert!(
        report.gate.passed,
        "perf gate failed: {:?}",
        report.gate.failures
    );
    assert!(!report.gate.ts_available);
    assert!(report.ts.is_none());
    assert!(report.rust.cold_index_median_ms.is_some());
    assert!(report.rust.incremental_index_median_ms.is_some());
    assert!(report.rust.query_p50_ms.is_some());
    assert!(report.rust.cold_index_rss_bytes.is_some());
    assert!(report.rust.server_rss_bytes.is_some());
    #[cfg(unix)]
    {
        assert!(report.rust.incremental_index_rss_bytes.is_some());
        assert!(report.rust.server_peak_rss_bytes.is_some());
    }
    assert_eq!(report.rust.query_samples_ms.len(), 12);
    assert!(report.corpus_files >= 14);
    assert_eq!(
        report
            .checks
            .iter()
            .filter(|check| check.status == "skipped")
            .count(),
        5
    );
    assert!(report.checks.iter().all(|check| check.status != "fail"));
}
