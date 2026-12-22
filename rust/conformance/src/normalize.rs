// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Response normalization and JSON diffing shared by the golden-wire replay
//! and TS-vs-Rust differential runners.
//!
//! Volatile/enrichment fields from the TypeScript server (`_freshness`,
//! `_meta`, `_hints`, timings, ...) and machine-specific absolute paths are
//! stripped before comparison so the diff shows behavioral divergence only.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// Keys stripped recursively before comparison. These are TS-side enrichment
/// or timing fields that are documented as volatile / not part of the Rust
/// slice contract (see `docs/rust-rewrite.md` §6 and §7).
pub const VOLATILE_KEYS: &[&str] = &[
    "_freshness",
    "_meta",
    "_hints",
    "_warnings",
    "_budget_warning",
    "_budget_level",
    "_dedup",
    "_duplicate_warning",
    "_optimization_hint",
    "stale_on_branch",
    "timing_ms",
    "duration_ms",
    "durationMs",
    "elapsed_ms",
];

/// Maximum serialized length of an expected/actual value stored in a diff.
const VALUE_PREVIEW_LIMIT: usize = 160;

/// One JSON difference between `expected` (golden/TS) and `actual` (Rust).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct JsonDiff {
    /// `added` (only actual), `removed` (only expected), `changed`,
    /// `type_changed`, or `length_changed`.
    pub kind: String,
    /// JSON-pointer-like path (`/items/0/fqn`).
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub actual: Option<String>,
}

impl JsonDiff {
    /// Stable baseline signature, e.g. `added:/items/0/fqn`.
    pub fn signature(&self) -> String {
        format!("{}:{}", self.kind, self.path)
    }

    pub fn is_schema_diff(&self) -> bool {
        matches!(self.kind.as_str(), "added" | "removed" | "type_changed")
    }
}

/// Aggregate diff statistics shared by all comparisons.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffSummary {
    pub diffs: Vec<JsonDiff>,
    pub schema_diff_count: usize,
    pub value_diff_count: usize,
    pub diff_paths: Vec<String>,
    pub categories: Vec<String>,
}

impl DiffSummary {
    pub fn is_empty(&self) -> bool {
        self.diffs.is_empty()
    }
}

/// Path replacements applied to every string before comparison (e.g. the
/// temporary project root → `<PROJECT_ROOT>`).
#[derive(Clone, Debug, Default)]
pub struct NormalizeContext {
    replacements: Vec<(String, String)>,
}

impl NormalizeContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, from: impl Into<String>, to: impl Into<String>) -> Self {
        let from = from.into();
        if !from.is_empty() {
            self.replacements.push((from, to.into()));
        }
        self
    }

    pub fn project_root(self, root: &std::path::Path) -> Self {
        let mut ctx = self;
        let raw = root.to_string_lossy().to_string();
        if !raw.is_empty() {
            ctx.replacements
                .push((raw.clone(), "<PROJECT_ROOT>".to_string()));
            if let Ok(canonical) = std::fs::canonicalize(root) {
                let canonical = canonical.to_string_lossy().to_string();
                if canonical != raw {
                    ctx.replacements
                        .push((canonical, "<PROJECT_ROOT>".to_string()));
                }
            }
        }
        ctx
    }

    pub fn db_path(self, db: &std::path::Path) -> Self {
        let raw = db.to_string_lossy().to_string();
        if raw.is_empty() {
            self
        } else {
            self.with(raw, "<DB_PATH>")
        }
    }

    pub fn apply_string(&self, input: &str) -> String {
        let mut out = input.to_string();
        for (from, to) in &self.replacements {
            if out.contains(from) {
                out = out.replace(from, to);
            }
        }
        out
    }

    pub fn normalize(&self, value: &Value) -> Value {
        self.normalize_inner(value, false)
    }

    fn normalize_inner(&self, value: &Value, in_sections: bool) -> Value {
        match value {
            Value::String(s) => Value::String(self.apply_string(s)),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| self.normalize_inner(item, in_sections))
                    .collect(),
            ),
            Value::Object(map) => {
                let mut out = Map::new();
                for (key, val) in map {
                    if VOLATILE_KEYS.contains(&key.as_str()) {
                        continue;
                    }
                    let child_in_sections = in_sections || key == "sections";
                    if child_in_sections
                        && key == "score"
                        && (val.is_f64() || val.is_i64() || val.is_u64())
                    {
                        // `get_task_context` scores blend wall-clock recency;
                        // keep the field/type but drop the time-dependent value.
                        out.insert(key.clone(), Value::from(0.0));
                        continue;
                    }
                    out.insert(key.clone(), self.normalize_inner(val, child_in_sections));
                }
                Value::Object(out)
            }
            Value::Number(n) if !n.is_i64() && !n.is_u64() => {
                // Quantize float noise (e.g. wall-clock recency scores differing
                // in the 8th decimal between runs) so baselines stay stable.
                n.as_f64()
                    .map(|f| (f * 10_000.0).round() / 10_000.0)
                    .filter(|f| f.is_finite())
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or_else(|| value.clone())
            }
            other => other.clone(),
        }
    }
}

fn preview(value: &Value) -> String {
    let rendered = match value {
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    };
    if rendered.chars().count() <= VALUE_PREVIEW_LIMIT {
        rendered
    } else {
        let truncated: String = rendered.chars().take(VALUE_PREVIEW_LIMIT).collect();
        format!("{truncated}…")
    }
}

fn join_path(path: &str, segment: &str) -> String {
    if path.is_empty() {
        format!("/{segment}")
    } else {
        format!("{path}/{segment}")
    }
}

/// Recursively diff `expected` against `actual`, emitting at most `limit`
/// diffs (the counters are still computed from the full diff).
pub fn diff_values(expected: &Value, actual: &Value, limit: usize) -> (Vec<JsonDiff>, usize) {
    let mut diffs = Vec::new();
    let mut total = 0usize;
    diff_into(expected, actual, "", limit, &mut diffs, &mut total);
    (diffs, total)
}

fn diff_into(
    expected: &Value,
    actual: &Value,
    path: &str,
    limit: usize,
    out: &mut Vec<JsonDiff>,
    total: &mut usize,
) {
    match (expected, actual) {
        (Value::Object(exp), Value::Object(act)) => {
            let mut keys: Vec<&String> = exp.keys().chain(act.keys()).collect();
            keys.sort();
            keys.dedup();
            for key in keys {
                let child_path = join_path(path, key);
                match (exp.get(key), act.get(key)) {
                    (Some(e), Some(a)) => diff_into(e, a, &child_path, limit, out, total),
                    (Some(e), None) => push_diff(
                        out,
                        total,
                        limit,
                        JsonDiff {
                            kind: "removed".into(),
                            path: child_path,
                            expected: Some(preview(e)),
                            actual: None,
                        },
                    ),
                    (None, Some(a)) => push_diff(
                        out,
                        total,
                        limit,
                        JsonDiff {
                            kind: "added".into(),
                            path: child_path,
                            expected: None,
                            actual: Some(preview(a)),
                        },
                    ),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(exp), Value::Array(act)) => {
            if exp.len() != act.len() {
                push_diff(
                    out,
                    total,
                    limit,
                    JsonDiff {
                        kind: "length_changed".into(),
                        path: path.to_string(),
                        expected: Some(exp.len().to_string()),
                        actual: Some(act.len().to_string()),
                    },
                );
            }
            for (index, (expected_item, actual_item)) in exp.iter().zip(act.iter()).enumerate() {
                diff_into(
                    expected_item,
                    actual_item,
                    &join_path(path, &index.to_string()),
                    limit,
                    out,
                    total,
                );
            }
            for (index, expected_item) in exp.iter().enumerate().skip(act.len()) {
                push_diff(
                    out,
                    total,
                    limit,
                    JsonDiff {
                        kind: "removed".into(),
                        path: join_path(path, &index.to_string()),
                        expected: Some(preview(expected_item)),
                        actual: None,
                    },
                );
            }
            for (index, actual_item) in act.iter().enumerate().skip(exp.len()) {
                push_diff(
                    out,
                    total,
                    limit,
                    JsonDiff {
                        kind: "added".into(),
                        path: join_path(path, &index.to_string()),
                        expected: None,
                        actual: Some(preview(actual_item)),
                    },
                );
            }
        }
        (Value::Object(_), _)
        | (Value::Array(_), _)
        | (_, Value::Object(_))
        | (_, Value::Array(_))
            if std::mem::discriminant(expected) != std::mem::discriminant(actual) =>
        {
            push_diff(
                out,
                total,
                limit,
                JsonDiff {
                    kind: "type_changed".into(),
                    path: path.to_string(),
                    expected: Some(preview(expected)),
                    actual: Some(preview(actual)),
                },
            );
        }
        _ if expected != actual => {
            push_diff(
                out,
                total,
                limit,
                JsonDiff {
                    kind: "changed".into(),
                    path: path.to_string(),
                    expected: Some(preview(expected)),
                    actual: Some(preview(actual)),
                },
            );
        }
        _ => {}
    }
}

fn push_diff(out: &mut Vec<JsonDiff>, total: &mut usize, limit: usize, diff: JsonDiff) {
    *total += 1;
    if out.len() < limit {
        out.push(diff);
    }
}

/// Normalize both values, diff them, and summarize schema/value counts,
/// stable paths and coarse categories.
pub fn compare_values(
    expected: &Value,
    actual: &Value,
    ctx: &NormalizeContext,
    max_diffs: usize,
) -> DiffSummary {
    let expected = ctx.normalize(expected);
    let actual = ctx.normalize(actual);
    let (all_diffs, _total) = diff_values(&expected, &actual, usize::MAX);
    let mut summary = DiffSummary {
        diffs: all_diffs.iter().take(max_diffs).cloned().collect(),
        ..Default::default()
    };
    let mut paths = Vec::new();
    let mut has_added = false;
    let mut has_removed = false;
    let mut has_type = false;
    let mut has_length = false;
    let mut has_changed = false;
    for diff in &all_diffs {
        if diff.is_schema_diff() {
            summary.schema_diff_count += 1;
        } else {
            summary.value_diff_count += 1;
        }
        match diff.kind.as_str() {
            "added" => has_added = true,
            "removed" => has_removed = true,
            "type_changed" => has_type = true,
            "length_changed" => has_length = true,
            "changed" => has_changed = true,
            _ => {}
        }
        paths.push(diff.signature());
    }
    paths.sort();
    paths.dedup();
    summary.diff_paths = paths;
    if has_added {
        summary.categories.push("additive_fields".into());
    }
    if has_removed {
        summary.categories.push("missing_fields".into());
    }
    if has_type {
        summary.categories.push("type_mismatch".into());
    }
    if has_length {
        summary.categories.push("array_length_divergence".into());
    }
    if has_changed {
        summary.categories.push("value_divergence".into());
    }
    summary.categories.sort();
    summary
}

/// Canonical compact JSON with object keys sorted recursively.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                out.push_str(&canonical_json(&map[*key]));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let mut out = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json(item));
            }
            out.push(']');
            out
        }
        other => other.to_string(),
    }
}

/// SHA-256 of the canonical JSON representation (stable across runs/machines).
pub fn canonical_sha256(value: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical_json(value).as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Recursively remove `score` keys before hashing. Ranking scores embed a
/// recency term computed from the current clock (with seconds-level
/// `indexed_at`), so they drift at sub-microsecond precision between runs even
/// though the exchange structure and diff categories are stable.
fn strip_score_keys(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("score");
            for item in map.values_mut() {
                strip_score_keys(item);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_score_keys(item);
            }
        }
        _ => {}
    }
}

/// Baseline hash of a normalized payload with clock-dependent scores stripped.
pub fn stable_sha256(value: &Value) -> String {
    let mut copy = value.clone();
    strip_score_keys(&mut copy);
    canonical_sha256(&copy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalize_strips_volatile_keys_and_replaces_paths() {
        let ctx = NormalizeContext::new()
            .with("/tmp/project-123", "<PROJECT_ROOT>")
            .with("/tmp/project-123.db", "<DB_PATH>");
        let input = json!({
            "_meta": {"confidence": 1},
            "_freshness": "fresh",
            "items": [{
                "file": "/tmp/project-123/src/a.ts",
                "score": 1.5,
                "_hints": [{"tool": "get_symbol"}],
                "duration_ms": 12
            }],
            "summary": null
        });
        let normalized = ctx.normalize(&input);
        assert_eq!(
            normalized,
            json!({
                "items": [{
                    "file": "<PROJECT_ROOT>/src/a.ts",
                    "score": 1.5
                }],
                "summary": null
            })
        );
    }

    #[test]
    fn diff_reports_paths_and_counts() {
        let expected = json!({
            "items": [{"name": "UserService", "score": 0.9}],
            "total": 1,
            "mode": "single"
        });
        let actual = json!({
            "items": [{"name": "UserService", "score": 2.4, "fqn": "UserService"}],
            "total": 2,
            "search_mode": "single"
        });
        let summary = compare_values(&expected, &actual, &NormalizeContext::new(), 50);
        assert_eq!(summary.schema_diff_count, 3); // fqn added, mode removed, search_mode added
        assert_eq!(summary.value_diff_count, 2); // total changed, score changed
        assert!(summary
            .diff_paths
            .contains(&"added:/items/0/fqn".to_string()));
        assert!(summary.diff_paths.contains(&"removed:/mode".to_string()));
        assert!(summary.diff_paths.contains(&"changed:/total".to_string()));
        assert!(summary.categories.contains(&"additive_fields".to_string()));
        assert!(summary.categories.contains(&"missing_fields".to_string()));
        // search_mode -> added on object level; total changed
    }

    #[test]
    fn diff_truncates_but_keeps_full_counts() {
        let expected = json!([]);
        let actual = json!([1, 2, 3, 4, 5, 6]);
        let (diffs, total) = diff_values(&expected, &actual, 2);
        assert_eq!(total, 7); // 1 length_changed + 6 added
        assert_eq!(diffs.len(), 2);
    }

    #[test]
    fn diff_detects_length_and_type_changes() {
        let summary = compare_values(
            &json!({"a": [1, 2]}),
            &json!({"a": "x"}),
            &NormalizeContext::new(),
            20,
        );
        assert_eq!(summary.schema_diff_count, 1);
        assert_eq!(summary.diff_paths, vec!["type_changed:/a".to_string()]);
        let summary = compare_values(
            &json!({"a": [1]}),
            &json!({"a": [1, 2]}),
            &NormalizeContext::new(),
            20,
        );
        assert_eq!(summary.schema_diff_count, 1); // added index 1
        assert_eq!(summary.value_diff_count, 1); // length_changed at /a
    }

    #[test]
    fn canonical_hash_is_key_order_independent() {
        let a = json!({"b": 1, "a": [2, {"z": 1, "y": 2}]});
        let b = json!({"a": [2, {"y": 2, "z": 1}], "b": 1});
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(canonical_sha256(&a), canonical_sha256(&b));
        let c = json!({"b": 2, "a": [2, {"z": 1, "y": 2}]});
        assert_ne!(canonical_sha256(&a), canonical_sha256(&c));
    }
}
