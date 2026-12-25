// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Uniform retrieval verdict for the four retrieval tools (`search`,
//! `find_usages`, `get_symbol`, `get_outline`).
//!
//! Every retrieval response carries the same additive `_meta` fields:
//!
//! ```json
//! "_meta": {
//!   "verdict": "found | absent | partial | degraded",
//!   "reasons": ["no_match"],
//!   "coverage": {
//!     "indexed_files": 12, "indexed_symbols": 34,
//!     "stale": false, "partial_files": 0, "error_files": 0,
//!     "index_truncated": { "found": 0, "limit": 0 },
//!     "fallback_scan": false
//!   }
//! }
//! ```
//!
//! The derivation is a direct port of the TypeScript helper in
//! `src/tools/_common/result-verdict.ts`; changing the enum or the precedence
//! rules requires updating both. `detail_level: "minimal"` responses keep
//! `{ verdict, reasons }` only (coverage is dropped).

use std::path::Path;

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use trace_core::TraceError;
use trace_store::{IndexStats, Store};

use crate::tools::family_core::helpers::read_index_truncation;
use crate::tools::navigation::{common as nav_common, resolve as nav_resolve};

pub(crate) const NO_MATCH: &str = "no_match";
pub(crate) const INDEX_EMPTY: &str = "index_empty";
pub(crate) const INDEX_PARTIAL: &str = "index_partial";
pub(crate) const INDEX_STALE: &str = "index_stale";
pub(crate) const NOT_INDEXED: &str = "not_indexed";
pub(crate) const UNSUPPORTED_LANGUAGE: &str = "unsupported_language";
pub(crate) const SYMBOL_AMBIGUOUS: &str = "symbol_ambiguous";
pub(crate) const NO_CALL_EDGES: &str = "no_call_edges";
pub(crate) const SPARSE_CALL_EDGES: &str = "sparse_call_edges";
pub(crate) const LOW_EDGE_RESOLUTION: &str = "low_edge_resolution";
pub(crate) const RESOLVER_GAP_SUSPECTED: &str = "resolver_gap_suspected";
pub(crate) const FALLBACK_SCAN: &str = "fallback_scan";
pub(crate) const RESULTS_TRUNCATED: &str = "results_truncated";

/// Canonical reason-code order shared with TypeScript.
pub(crate) const REASON_ORDER: [&str; 13] = [
    NO_MATCH,
    INDEX_EMPTY,
    INDEX_PARTIAL,
    INDEX_STALE,
    NOT_INDEXED,
    UNSUPPORTED_LANGUAGE,
    SYMBOL_AMBIGUOUS,
    NO_CALL_EDGES,
    SPARSE_CALL_EDGES,
    LOW_EDGE_RESOLUTION,
    RESOLVER_GAP_SUSPECTED,
    FALLBACK_SCAN,
    RESULTS_TRUNCATED,
];

/// Index coverage shared by every retrieval response (matches TS
/// `StoreCoverage`).
#[derive(Debug, Clone, Default)]
pub(crate) struct StoreCoverage {
    pub indexed_files: i64,
    pub indexed_symbols: i64,
    pub partial_files: i64,
    pub error_files: i64,
    pub index_truncated: Option<(i64, i64)>,
}

impl StoreCoverage {
    pub(crate) fn from_stats(conn: &Connection, stats: &IndexStats) -> Self {
        Self {
            indexed_files: stats.total_files,
            indexed_symbols: stats.total_symbols,
            partial_files: stats.partial_files,
            error_files: stats.error_files,
            index_truncated: read_index_truncation(conn),
        }
    }

    /// Snapshot the store-wide counters (infallible: a stats failure degrades
    /// to zero coverage, which reads as `index_empty` rather than lying).
    pub(crate) fn read(conn: &Connection) -> Self {
        let stats = trace_store::index_stats(conn).unwrap_or_default();
        Self::from_stats(conn, &stats)
    }
}

/// Observed signals that drive the verdict. Mirrors TS `VerdictSignals`.
#[derive(Debug, Clone, Default)]
pub(crate) struct VerdictSignals {
    pub match_count: usize,
    pub indexed_files: i64,
    pub indexed_symbols: i64,
    pub partial_files: i64,
    pub error_files: i64,
    pub index_truncated: Option<(i64, i64)>,
    /// `Some(true)` stale, `Some(false)` fresh, `None` unknown (omitted).
    pub stale: Option<bool>,
    pub truncated: bool,
    pub fallback_scan: bool,
    pub not_indexed: bool,
    pub unsupported_language: bool,
    pub ambiguous: bool,
    pub resolver_gap: bool,
    pub edge_caveat: Option<&'static str>,
}

/// Base signals carrying store-wide coverage; callers add per-response facts.
pub(crate) fn base_signals(coverage: &StoreCoverage) -> VerdictSignals {
    VerdictSignals {
        match_count: 0,
        indexed_files: coverage.indexed_files,
        indexed_symbols: coverage.indexed_symbols,
        partial_files: coverage.partial_files,
        error_files: coverage.error_files,
        index_truncated: coverage.index_truncated,
        ..VerdictSignals::default()
    }
}

/// Dedupe and order reasons by the canonical enum order.
fn sort_reasons(reasons: Vec<&'static str>) -> Vec<&'static str> {
    REASON_ORDER
        .iter()
        .copied()
        .filter(|code| reasons.contains(code))
        .collect()
}

/// Derive the verdict + reasons from the observed signals.
///
/// Precedence: degraded > partial > found / absent.
/// - Hard degradation conditions always yield `degraded` (even with results):
///   empty index, unindexed target, unsupported language, ambiguous symbol,
///   resolver gap, call-edge coverage caveat, fallback scan.
/// - `index_partial` and `index_stale` are caveats: with results the verdict is
///   still `found`/`partial` and the code is listed in `reasons`; with zero
///   results they degrade the absence claim (`degraded`, no `no_match`).
/// - `results_truncated` yields `partial` unless already degraded.
/// - Otherwise: results -> `found`, zero results -> `absent` + `no_match`.
pub(crate) fn derive_verdict(signals: &VerdictSignals) -> (&'static str, Vec<&'static str>) {
    let mut hard: Vec<&'static str> = Vec::new();
    if signals.indexed_files == 0 {
        hard.push(INDEX_EMPTY);
    }
    if signals.not_indexed {
        hard.push(NOT_INDEXED);
    }
    if signals.unsupported_language {
        hard.push(UNSUPPORTED_LANGUAGE);
    }
    if signals.ambiguous {
        hard.push(SYMBOL_AMBIGUOUS);
    }
    if let Some(code) = signals.edge_caveat {
        hard.push(code);
    }
    if signals.resolver_gap {
        hard.push(RESOLVER_GAP_SUSPECTED);
    }
    if signals.fallback_scan {
        hard.push(FALLBACK_SCAN);
    }

    let mut caveats: Vec<&'static str> = Vec::new();
    let partial_index =
        signals.partial_files > 0 || signals.error_files > 0 || signals.index_truncated.is_some();
    if partial_index {
        caveats.push(INDEX_PARTIAL);
    }
    if signals.stale == Some(true) {
        caveats.push(INDEX_STALE);
    }

    let zero = signals.match_count == 0;

    if !hard.is_empty() {
        let mut all = hard;
        all.extend(caveats);
        if signals.truncated {
            all.push(RESULTS_TRUNCATED);
        }
        return ("degraded", sort_reasons(all));
    }

    if zero && !caveats.is_empty() {
        return ("degraded", sort_reasons(caveats));
    }

    // Zero results from a capped scan are not evidence of absence.
    if zero && signals.truncated {
        return ("degraded", sort_reasons(vec![RESULTS_TRUNCATED]));
    }

    if signals.truncated {
        let mut all = caveats;
        all.push(RESULTS_TRUNCATED);
        return ("partial", sort_reasons(all));
    }

    if !zero {
        return ("found", sort_reasons(caveats));
    }

    ("absent", vec![NO_MATCH])
}

fn coverage_value(signals: &VerdictSignals) -> Value {
    let mut cov = Map::new();
    cov.insert("indexed_files".into(), json!(signals.indexed_files));
    cov.insert("indexed_symbols".into(), json!(signals.indexed_symbols));
    if let Some(stale) = signals.stale {
        cov.insert("stale".into(), json!(stale));
    }
    if signals.partial_files > 0 {
        cov.insert("partial_files".into(), json!(signals.partial_files));
    }
    if signals.error_files > 0 {
        cov.insert("error_files".into(), json!(signals.error_files));
    }
    if let Some((found, limit)) = signals.index_truncated {
        cov.insert(
            "index_truncated".into(),
            json!({ "found": found, "limit": limit }),
        );
    }
    if signals.fallback_scan {
        cov.insert("fallback_scan".into(), json!(true));
    }
    Value::Object(cov)
}

/// Build the additive verdict fields (`verdict`, `reasons`, optional
/// `coverage`). Under `minimal` the coverage object is omitted.
pub(crate) fn verdict_meta(signals: &VerdictSignals, minimal: bool) -> Map<String, Value> {
    let (verdict, reasons) = derive_verdict(signals);
    let mut meta = Map::new();
    meta.insert("verdict".into(), json!(verdict));
    meta.insert("reasons".into(), json!(reasons));
    if !minimal {
        meta.insert("coverage".into(), coverage_value(signals));
    }
    meta
}

/// Merge the verdict fields into an existing `_meta` value, preserving any
/// existing keys (freshness, confidence, fusion, ...).
pub(crate) fn merge_meta(
    existing: Option<&Value>,
    signals: &VerdictSignals,
    minimal: bool,
) -> Value {
    let mut meta = match existing {
        Some(Value::Object(map)) => map.clone(),
        _ => Map::new(),
    };
    for (key, value) in verdict_meta(signals, minimal) {
        meta.insert(key, value);
    }
    Value::Object(meta)
}

/// Merge the verdict fields into `payload._meta`, preserving existing `_meta`
/// keys and all top-level keys.
pub(crate) fn apply_verdict(
    payload: &mut Map<String, Value>,
    signals: &VerdictSignals,
    minimal: bool,
) {
    let existing = payload.get("_meta").cloned();
    payload.insert(
        "_meta".into(),
        merge_meta(existing.as_ref(), signals, minimal),
    );
}

/// Error payload carrying the same `{"error":{"code","message"}}` shape as
/// `write_tool_error_text`, plus the additive `_meta` verdict block.
pub(crate) fn error_payload(err: &TraceError, signals: &VerdictSignals, minimal: bool) -> Value {
    let mut root = Map::new();
    let mut err_obj = Map::new();
    err_obj.insert("code".into(), json!(err.code()));
    err_obj.insert("message".into(), json!(err.to_string()));
    root.insert("error".into(), Value::Object(err_obj));
    root.insert("_meta".into(), merge_meta(None, signals, minimal));
    Value::Object(root)
}

/// Signals for a lookup that did not resolve (NOT_FOUND error payload).
/// Mirrors TS `lookupErrorSignals`: an unindexed-but-present file degrades the
/// answer; an ambiguous lookup degrades it with `symbol_ambiguous`; an indexed
/// target contributes its per-file staleness; a healthy index yields
/// confident `absent`.
pub(crate) fn lookup_error_signals(
    conn: &Connection,
    root: &Path,
    ambiguous: bool,
    raw_file: Option<&str>,
) -> VerdictSignals {
    let coverage = StoreCoverage::read(conn);
    let mut signals = base_signals(&coverage);
    signals.ambiguous = ambiguous;
    if let Some(raw) = raw_file {
        let candidate = nav_resolve::normalize_to_project_relative(raw, root);
        let indexed = nav_resolve::resolve_file(conn, &candidate)
            .ok()
            .flatten()
            .or_else(|| nav_resolve::resolve_file(conn, raw).ok().flatten());
        match indexed {
            None => {
                let abs = if Path::new(raw).is_absolute() {
                    std::path::PathBuf::from(raw)
                } else {
                    root.join(raw)
                };
                if abs.is_file() {
                    signals.not_indexed = true;
                }
            }
            Some(file) => {
                signals.stale = Some(nav_common::compute_file_freshness(root, &file) != "fresh");
            }
        }
    }
    signals
}

/// Index truncation + coverage for tools that only hold a `Store`.
#[allow(dead_code)]
pub(crate) fn read_store_coverage(store: &Store) -> StoreCoverage {
    StoreCoverage::read(store.connection())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signals(partial: impl FnOnce(&mut VerdictSignals)) -> VerdictSignals {
        let mut s = VerdictSignals {
            match_count: 0,
            indexed_files: 10,
            indexed_symbols: 20,
            ..VerdictSignals::default()
        };
        partial(&mut s);
        s
    }

    #[test]
    fn found_and_confident_absent() {
        assert_eq!(
            derive_verdict(&signals(|s| s.match_count = 2)),
            ("found", vec![])
        );
        assert_eq!(derive_verdict(&signals(|_| {})), ("absent", vec![NO_MATCH]));
    }

    #[test]
    fn degrades_empty_index_even_with_fallback_matches() {
        let result = derive_verdict(&signals(|s| {
            s.indexed_files = 0;
            s.match_count = 1;
            s.fallback_scan = true;
        }));
        assert_eq!(result.0, "degraded");
        assert_eq!(result.1, vec![INDEX_EMPTY, FALLBACK_SCAN]);
    }

    #[test]
    fn degrades_unindexed_unsupported_and_ambiguous() {
        assert_eq!(
            derive_verdict(&signals(|s| s.not_indexed = true)),
            ("degraded", vec![NOT_INDEXED])
        );
        assert_eq!(
            derive_verdict(&signals(|s| s.unsupported_language = true)),
            ("degraded", vec![UNSUPPORTED_LANGUAGE])
        );
        assert_eq!(
            derive_verdict(&signals(|s| s.ambiguous = true)),
            ("degraded", vec![SYMBOL_AMBIGUOUS])
        );
    }

    #[test]
    fn partial_and_stale_are_caveats() {
        assert_eq!(
            derive_verdict(&signals(|s| s.partial_files = 1)),
            ("degraded", vec![INDEX_PARTIAL])
        );
        assert_eq!(
            derive_verdict(&signals(|s| s.index_truncated = Some((100, 10)))),
            ("degraded", vec![INDEX_PARTIAL])
        );
        assert_eq!(
            derive_verdict(&signals(|s| s.stale = Some(true))),
            ("degraded", vec![INDEX_STALE])
        );
        assert_eq!(
            derive_verdict(&signals(|s| {
                s.stale = Some(true);
                s.match_count = 1;
            })),
            ("found", vec![INDEX_STALE])
        );
    }

    #[test]
    fn truncation_partial_and_zero() {
        assert_eq!(
            derive_verdict(&signals(|s| {
                s.match_count = 2;
                s.truncated = true;
            })),
            ("partial", vec![RESULTS_TRUNCATED])
        );
        assert_eq!(
            derive_verdict(&signals(|s| s.truncated = true)),
            ("degraded", vec![RESULTS_TRUNCATED])
        );
    }

    #[test]
    fn resolver_and_edge_caveats_degrade() {
        assert_eq!(
            derive_verdict(&signals(|s| {
                s.match_count = 1;
                s.edge_caveat = Some(LOW_EDGE_RESOLUTION);
                s.fallback_scan = true;
            })),
            ("degraded", vec![LOW_EDGE_RESOLUTION, FALLBACK_SCAN])
        );
        assert_eq!(
            derive_verdict(&signals(|s| s.resolver_gap = true)),
            ("degraded", vec![RESOLVER_GAP_SUSPECTED])
        );
    }

    #[test]
    fn reason_order_is_canonical() {
        assert_eq!(
            REASON_ORDER,
            [
                NO_MATCH,
                INDEX_EMPTY,
                INDEX_PARTIAL,
                INDEX_STALE,
                NOT_INDEXED,
                UNSUPPORTED_LANGUAGE,
                SYMBOL_AMBIGUOUS,
                NO_CALL_EDGES,
                SPARSE_CALL_EDGES,
                LOW_EDGE_RESOLUTION,
                RESOLVER_GAP_SUSPECTED,
                FALLBACK_SCAN,
                RESULTS_TRUNCATED,
            ]
        );
    }

    #[test]
    fn coverage_present_by_default_and_dropped_under_minimal() {
        let s = signals(|s| {
            s.match_count = 1;
            s.indexed_files = 12;
            s.indexed_symbols = 34;
            s.partial_files = 2;
            s.error_files = 1;
            s.stale = Some(false);
        });
        let full = verdict_meta(&s, false);
        assert_eq!(full["verdict"], "found");
        assert_eq!(full["reasons"], json!([INDEX_PARTIAL]));
        assert_eq!(
            full["coverage"],
            json!({
                "indexed_files": 12,
                "indexed_symbols": 34,
                "stale": false,
                "partial_files": 2,
                "error_files": 1,
            })
        );
        let minimal = verdict_meta(&s, true);
        assert!(minimal.get("coverage").is_none());
        assert_eq!(minimal["verdict"], "found");
        assert_eq!(minimal["reasons"], json!([INDEX_PARTIAL]));
    }

    #[test]
    fn merge_preserves_existing_meta_keys() {
        let existing = json!({ "freshness": { "fresh": 1 }, "confidence": 0.9 });
        let merged = merge_meta(Some(&existing), &signals(|s| s.match_count = 1), false);
        assert_eq!(merged["freshness"], json!({ "fresh": 1 }));
        assert_eq!(merged["confidence"], json!(0.9));
        assert_eq!(merged["verdict"], "found");
        assert!(merged.get("coverage").is_some());
    }
}
