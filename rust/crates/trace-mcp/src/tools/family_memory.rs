// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-F2 — memory / knowledge / state / session MCP tools.
//!
//! Ports the tool surface registered by:
//! - `src/tools/register/memory.ts` (20 tools: decisions + session memory)
//! - `src/tools/register/knowledge.ts` (4 tools: code corpora)
//! - `src/tools/register/state.ts` (7 tools: SKILL.state execution state)
//! - `src/tools/register/session.ts` (21 tools: analytics/savings/journal/meta)
//!
//! Tool names, descriptions and input schemas are stored verbatim in
//! `f2_tool_meta.json` (generated from the TS inventory) so `tools/list`
//! stays byte-compatible with the TypeScript server.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use trace_core::{project_hash, Result, TraceError};

use crate::tools::{Tool, ToolContext};

#[path = "family_memory_analytics.rs"]
pub mod analytics;
#[path = "family_memory_db.rs"]
pub mod db;
#[path = "family_memory_state.rs"]
mod state;

use analytics::{
    build_savings_report, corpus_exists, delete_corpus, index_sessions, ingestion_status,
    list_corpora, list_project_sessions, load_corpus_body, load_corpus_manifest, model_pricing,
    no_session_data_warning, optimize_calls, read_savings_json, save_corpus, validate_corpus_name,
    AnalyticsDb,
};
use db::{
    compute_confidence, data_path, get_current_branch, is_content_non_english, load_weights,
    mined_decision_reject_reason, now_iso, now_ms, parse_iso_ms, parse_tags_strict,
    relativize_under_root, sanitize_title, save_weights, strip_nulls, tune_confidence_weights,
    ConfidenceSignals, DecisionDb, DecisionInput, DecisionQuery, TuneEvent,
};
use state::{serialize_state_to_markdown, StateDb};

const DECISION_TYPES: [&str; 7] = [
    "architecture_decision",
    "tech_choice",
    "bug_root_cause",
    "preference",
    "tradeoff",
    "discovery",
    "convention",
];

pub const F2_TOOL_NAMES: &[&str] = &[
    // memory.ts
    "mine_sessions",
    "add_decision",
    "remember_decision",
    "query_decisions",
    "get_decision",
    "export_decisions",
    "invalidate_decision",
    "approve_decision",
    "reject_decision",
    "tune_decision_weights",
    "get_decision_timeline",
    "get_decision_stats",
    "build_decision_clusters",
    "consolidate_decisions",
    "get_decision_clusters",
    "get_cluster_decisions",
    "regenerate_project_memo",
    "index_sessions",
    "search_sessions",
    "get_wake_up",
    // knowledge.ts
    "build_corpus",
    "list_corpora",
    "query_corpus",
    "delete_corpus",
    // state.ts
    "trace_state_init",
    "trace_state_patch",
    "trace_state_get",
    "trace_state_checkpoint",
    "trace_state_rollback",
    "trace_state_add_dead_end",
    "trace_state_list",
    // session.ts
    "search_bundles",
    "list_bundles",
    "get_preset_info",
    "load_tools",
    "get_session_analytics",
    "get_optimization_report",
    "benchmark_project",
    "get_startup_context_audit",
    "apply_startup_recommendations",
    "rollback_startup_recommendations",
    "get_coverage_report",
    "get_real_savings",
    "get_usage_trends",
    "get_session_stats",
    "check_embedding_drift",
    "tune_weights",
    "analyze_perf",
    "get_session_journal",
    "get_session_snapshot",
    "plan_turn",
    "batch",
];

const TOOL_META_JSON: &str = include_str!("f2_tool_meta.json");

fn tool_meta() -> &'static Map<String, Value> {
    static META: OnceLock<Map<String, Value>> = OnceLock::new();
    META.get_or_init(|| {
        serde_json::from_str::<Value>(TOOL_META_JSON)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    })
}

/// One of the 52 WP-F2 tools, backed by shared metadata + a name dispatcher.
pub struct FamilyTool {
    name: &'static str,
}

impl FamilyTool {
    pub fn new(name: &'static str) -> Self {
        Self { name }
    }
}

pub fn builtin_tools() -> Vec<Box<dyn Tool>> {
    F2_TOOL_NAMES
        .iter()
        .map(|name| Box::new(FamilyTool::new(name)) as Box<dyn Tool>)
        .collect()
}

impl Tool for FamilyTool {
    fn name(&self) -> &'static str {
        self.name
    }

    fn description(&self) -> &'static str {
        tool_meta()
            .get(self.name)
            .and_then(|m| m.get("description"))
            .and_then(Value::as_str)
            .unwrap_or("trace-mcp tool")
    }

    fn input_schema(&self) -> Value {
        tool_meta()
            .get(self.name)
            .and_then(|m| m.get("inputSchema"))
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}))
    }

    fn supports_toon(&self) -> bool {
        matches!(self.name, "query_decisions" | "analyze_perf")
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let payload = dispatch(ctx, self.name, args)?;
        Ok(strip_nulls(&payload))
    }
}

// ── Argument helpers ───────────────────────────────────────────────────────

type Args = Map<String, Value>;

fn args_map(args: &Value) -> Result<Args> {
    match args {
        Value::Null => Ok(Map::new()),
        Value::Object(map) => Ok(map.clone()),
        _ => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
    }
}

fn req_str(args: &Args, key: &str) -> Result<String> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.clone()),
        Some(Value::String(_)) => Err(TraceError::InvalidInput(format!("{key} must not be empty"))),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn opt_str(args: &Args, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.is_empty() {
                Ok(None)
            } else {
                Ok(Some(s.clone()))
            }
        }
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

/// Distinguishes omitted (-&gt; None) from explicit `null` (-&gt; Some(None)).
fn opt_nullable_str(args: &Args, key: &str) -> Result<Option<Option<String>>> {
    match args.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be a string or null"
        ))),
    }
}

fn opt_bool(args: &Args, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a boolean"))),
    }
}

fn opt_i64(args: &Args, key: &str) -> Result<Option<i64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .map(Some)
            .ok_or_else(|| TraceError::InvalidInput(format!("{key} must be an integer"))),
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an integer"
        ))),
    }
}

fn req_i64(args: &Args, key: &str) -> Result<i64> {
    opt_i64(args, key)?
        .ok_or_else(|| TraceError::InvalidInput(format!("missing required argument: {key}")))
}

fn opt_f64(args: &Args, key: &str) -> Result<Option<f64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| TraceError::InvalidInput(format!("{key} must be a number"))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a number"))),
    }
}

fn opt_string_array(args: &Args, key: &str) -> Result<Option<Vec<String>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            for item in items {
                match item {
                    Value::String(s) => out.push(s.clone()),
                    _ => {
                        return Err(TraceError::InvalidInput(format!(
                            "{key} must be an array of strings"
                        )))
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an array of strings"
        ))),
    }
}

fn require_enum(value: &str, allowed: &[&str], label: &str) -> Result<()> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(TraceError::InvalidInput(format!(
            "{label}: Invalid enum value \"{value}\""
        )))
    }
}

fn check_len(value: &str, label: &str, min: usize, max: usize) -> Result<()> {
    let len = value.chars().count();
    if len < min {
        return Err(TraceError::InvalidInput(format!(
            "{label} must be at least {min} characters"
        )));
    }
    if len > max {
        return Err(TraceError::InvalidInput(format!(
            "{label} must be at most {max} characters"
        )));
    }
    Ok(())
}

fn check_range(value: i64, label: &str, min: i64, max: i64) -> Result<()> {
    if value < min || value > max {
        return Err(TraceError::InvalidInput(format!(
            "{label} must be between {min} and {max}"
        )));
    }
    Ok(())
}

fn project_root_of(ctx: &ToolContext) -> String {
    ctx.project_root.to_string_lossy().to_string()
}

fn util_nan_to_null(v: f64) -> Value {
    if v.is_finite() {
        json!(v)
    } else {
        Value::Null
    }
}

// ── Dispatch ───────────────────────────────────────────────────────────────

fn dispatch(ctx: &ToolContext, name: &str, raw_args: &Value) -> Result<Value> {
    let args = args_map(raw_args)?;
    match name {
        // ── decisions / memory ─────────────────────────────────────────
        "mine_sessions" => Err(TraceError::Unsupported(
            "mine_sessions is not ported yet (session-log decision mining requires the TS conversation miner)"
                .into(),
        )),
        "add_decision" => tool_add_decision(ctx, &args),
        "remember_decision" => tool_remember_decision(ctx, &args),
        "query_decisions" => tool_query_decisions(ctx, &args),
        "get_decision" => tool_get_decision(ctx, &args),
        "export_decisions" => tool_export_decisions(ctx, &args),
        "invalidate_decision" => tool_invalidate_decision(&args),
        "approve_decision" => tool_review_decision(&args, true),
        "reject_decision" => tool_review_decision(&args, false),
        "tune_decision_weights" => tool_tune_decision_weights(ctx, &args),
        "get_decision_timeline" => tool_get_decision_timeline(ctx, &args),
        "get_decision_stats" => tool_get_decision_stats(ctx),
        "build_decision_clusters" => tool_build_decision_clusters(ctx, &args),
        "consolidate_decisions" => tool_consolidate_decisions(ctx, &args),
        "get_decision_clusters" => tool_get_decision_clusters(ctx, &args),
        "get_cluster_decisions" => tool_get_cluster_decisions(&args),
        "regenerate_project_memo" => tool_regenerate_project_memo(ctx, &args),
        "index_sessions" => tool_index_sessions(ctx, &args),
        "search_sessions" => tool_search_sessions(ctx, &args),
        "get_wake_up" => tool_get_wake_up(ctx, &args),
        // ── knowledge / corpora ────────────────────────────────────────
        "build_corpus" => tool_build_corpus(ctx, &args),
        "list_corpora" => tool_list_corpora(),
        "query_corpus" => tool_query_corpus(&args),
        "delete_corpus" => tool_delete_corpus(&args),
        // ── execution state ────────────────────────────────────────────
        "trace_state_init" => tool_state_init(&args),
        "trace_state_patch" => tool_state_patch(&args),
        "trace_state_get" => tool_state_get(&args),
        "trace_state_checkpoint" => tool_state_checkpoint(&args),
        "trace_state_rollback" => tool_state_rollback(&args),
        "trace_state_add_dead_end" => tool_state_add_dead_end(&args),
        "trace_state_list" => tool_state_list(&args),
        // ── session / analytics / savings ──────────────────────────────
        "search_bundles" => Err(TraceError::Unsupported(
            "search_bundles is not ported yet (bundle store not ported)".into(),
        )),
        "list_bundles" => Err(TraceError::Unsupported(
            "list_bundles is not ported yet (bundle store not ported)".into(),
        )),
        "get_preset_info" => Err(TraceError::Unsupported(
            "get_preset_info is not ported yet (work package: presets/surface)".into(),
        )),
        "load_tools" => Err(TraceError::Unsupported(
            "load_tools is not ported yet (work package: presets/surface)".into(),
        )),
        "get_session_analytics" => tool_get_session_analytics(ctx, &args),
        "get_optimization_report" => tool_get_optimization_report(ctx, &args),
        "benchmark_project" => tool_benchmark_project(ctx, &args),
        "get_startup_context_audit" => Err(TraceError::Unsupported(
            "get_startup_context_audit is not ported yet (startup-context log analysis)".into(),
        )),
        "apply_startup_recommendations" => Err(TraceError::Unsupported(
            "apply_startup_recommendations is not ported yet (startup maintenance)".into(),
        )),
        "rollback_startup_recommendations" => Err(TraceError::Unsupported(
            "rollback_startup_recommendations is not ported yet (startup maintenance)".into(),
        )),
        "get_coverage_report" => Err(TraceError::Unsupported(
            "get_coverage_report is not ported yet (requires the known-packages catalog)".into(),
        )),
        "get_real_savings" => tool_get_real_savings(ctx, &args),
        "get_usage_trends" => tool_get_usage_trends(ctx, &args),
        "get_session_stats" => tool_get_session_stats(),
        "check_embedding_drift" => tool_check_embedding_drift(&args),
        "tune_weights" => tool_tune_weights(&args),
        "analyze_perf" => tool_analyze_perf(&args),
        "get_session_journal" => Err(TraceError::Unsupported(
            "get_session_journal is not ported yet (session journal recording not ported)".into(),
        )),
        "get_session_snapshot" => Err(TraceError::Unsupported(
            "get_session_snapshot is not ported yet (session journal recording not ported)"
                .into(),
        )),
        "plan_turn" => Err(TraceError::Unsupported(
            "plan_turn is not ported yet (depends on navigation search + session journal)".into(),
        )),
        "batch" => Err(TraceError::Unsupported(
            "batch is not ported yet (work package: surface/batch dispatch)".into(),
        )),
        other => Err(TraceError::InvalidInput(format!("unknown tool: {other}"))),
    }
}

// ── Decision helpers ───────────────────────────────────────────────────────

fn decision_tags(row: &Value) -> Vec<String> {
    row.get("tags")
        .and_then(Value::as_str)
        .and_then(parse_tags_strict)
        .unwrap_or_default()
}

/// ISO datetime → date-only (`YYYY-MM-DD`) for compact prompt-facing
/// projections; shorter timestamps save tokens and the time-of-day carries
/// no decision meaning. Non-ISO values pass through unchanged.
fn short_date(s: &str) -> String {
    if s.len() > 10 && s.as_bytes().get(4) == Some(&b'-') && s.as_bytes().get(7) == Some(&b'-') {
        s.get(..10)
            .map(str::to_string)
            .unwrap_or_else(|| s.to_string())
    } else {
        s.to_string()
    }
}

fn compact_decision(d: &Value) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), d.get("id").cloned().unwrap_or(Value::Null));
    m.insert(
        "title".into(),
        d.get("title").cloned().unwrap_or(Value::Null),
    );
    m.insert("type".into(), d.get("type").cloned().unwrap_or(Value::Null));
    let when = match d.get("valid_from") {
        Some(Value::String(s)) => json!(short_date(s)),
        other => other.cloned().unwrap_or(Value::Null),
    };
    m.insert("when".into(), when);
    // Provenance where it matters: only sub-review-threshold confidence
    // (< 0.75, the remember_decision pending threshold) is surfaced;
    // trusted rows pay nothing for it.
    if let Some(confidence) = d.get("confidence").and_then(Value::as_f64) {
        if confidence < 0.75 {
            m.insert("confidence".into(), json!(confidence));
        }
    }
    if let Some(source) = d
        .get("source")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && *s != "manual")
    {
        m.insert("source".into(), json!(source));
    }
    if let Some(symbol) = d
        .get("symbol_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        m.insert("symbol".into(), json!(symbol));
    }
    if let Some(file) = d
        .get("file_path")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        m.insert("file".into(), json!(file));
    }
    if let Some(dup_ids) = d
        .get("dup_ids")
        .filter(|v| v.as_array().map(|a| !a.is_empty()).unwrap_or(false))
    {
        m.insert("dup_ids".into(), dup_ids.clone());
    }
    if d.get("stale").and_then(Value::as_bool) == Some(true) {
        m.insert("stale".into(), json!(true));
        if let Some(verification) = d.get("verification").and_then(Value::as_str) {
            m.insert("verification".into(), json!(verification));
        }
    }
    Value::Object(m)
}

/// Verify a decision's linked symbol against the index; git-backed
/// `code_changed` detection is deferred (fail-open to ok, matching TS when git
/// history is unavailable).
fn verify_decision(ctx: &ToolContext, d: &Value) -> Option<(String, bool)> {
    let symbol_id = d.get("symbol_id").and_then(Value::as_str)?;
    if symbol_id.is_empty() {
        return None;
    }
    match ctx.store.get_symbol_by_symbol_id(symbol_id) {
        Ok(Some(_)) => None,
        Ok(None) => Some(("symbol_missing".into(), true)),
        Err(_) => None,
    }
}

fn decorate_verify(ctx: &ToolContext, row: Value) -> Value {
    if let Value::Object(mut map) = row {
        if let Some((verification, stale)) = verify_decision(ctx, &Value::Object(map.clone())) {
            if stale {
                map.insert("verification".into(), json!(verification));
                map.insert("stale".into(), json!(true));
            }
        }
        Value::Object(map)
    } else {
        row
    }
}

fn decision_index_entry(row: &Value) -> Value {
    let content = row.get("content").and_then(Value::as_str).unwrap_or("");
    let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut summary = flat.clone();
    for (idx, ch) in flat.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let end = idx + ch.len_utf8();
            if flat[end..].starts_with(' ') || end == flat.len() {
                summary = flat[..end].trim().to_string();
                break;
            }
        }
    }
    if summary.chars().count() > 160 {
        let mut truncated: String = summary.chars().take(159).collect();
        truncated = truncated.trim_end().to_string();
        truncated.push('…');
        summary = truncated;
    }
    let mut m = Map::new();
    m.insert("id".into(), row.get("id").cloned().unwrap_or(Value::Null));
    m.insert(
        "title".into(),
        row.get("title").cloned().unwrap_or(Value::Null),
    );
    m.insert(
        "type".into(),
        row.get("type").cloned().unwrap_or(Value::Null),
    );
    m.insert("summary".into(), json!(summary));
    if let Some(valid_from) = row.get("valid_from").and_then(Value::as_str) {
        if !valid_from.is_empty() {
            m.insert("valid_from".into(), json!(short_date(valid_from)));
        }
    }
    for (key, out_key) in [
        ("symbol_id", "symbol_id"),
        ("file_path", "file_path"),
        ("service_name", "service_name"),
        ("review_status", "review_status"),
        ("verification", "verification"),
    ] {
        if let Some(v) = row.get(key).filter(|v| !v.is_null()) {
            if let Some(s) = v.as_str() {
                if !s.is_empty() {
                    m.insert(out_key.into(), json!(s));
                }
            }
        }
    }
    let tags = decision_tags(row);
    if !tags.is_empty() {
        m.insert("tags".into(), json!(tags));
    }
    if row.get("stale").and_then(Value::as_bool) == Some(true) {
        m.insert("stale".into(), json!(true));
    }
    if let Some(confidence) = row.get("confidence").and_then(Value::as_f64) {
        if confidence < 0.75 {
            m.insert("confidence".into(), json!(confidence));
        }
    }
    if let Some(dup_ids) = row
        .get("dup_ids")
        .filter(|v| v.as_array().map(|a| !a.is_empty()).unwrap_or(false))
    {
        m.insert("dup_ids".into(), dup_ids.clone());
    }
    Value::Object(m)
}

// ── Near-duplicate merging + quality signals ───────────────────────────────
//
// Output-side only: storage and supersession semantics are untouched. Rows
// that restate the same decision (normalized title, same type and anchor,
// overlapping content) are merged into the strongest representative —
// manual/approved first, then confidence, then recency — with the merged
// ids preserved in `dup_ids` so nothing is silently lost.

type TokenSet = std::collections::HashSet<String>;

/// Token separator: anything that is not alphanumeric, except `+`/`#`,
/// which are kept inside tokens so `C++` and `C#` stay distinct.
fn is_token_separator(c: char) -> bool {
    !(c.is_alphanumeric() || c == '+' || c == '#')
}

/// Lowercased tokens of length ≥ 2 (single digits kept) — content overlap.
fn token_set(s: &str) -> TokenSet {
    s.to_lowercase()
        .split(is_token_separator)
        .filter(|t| {
            t.chars().count() >= 2
                || t.chars()
                    .next()
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false)
        })
        .map(str::to_string)
        .collect()
}

/// Title tokens keep single characters: dropping them would collide
/// distinct titles (`Plan A …` ≡ `Plan B …`, `Use C++` ≡ `Use C#`).
fn title_token_set(s: &str) -> TokenSet {
    s.to_lowercase()
        .split(is_token_separator)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn jaccard(a: &TokenSet, b: &TokenSet) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn str_field<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Case/punctuation-insensitive title identity (token multiset as a key).
fn normalized_title_key(s: &str) -> String {
    let mut tokens: Vec<String> = title_token_set(s).into_iter().collect();
    tokens.sort();
    tokens.join(" ")
}

/// Active rows (`valid_until` unset) never merge with invalidated ones:
/// a superseded historical row must not hide or replace its successor.
fn decision_is_active(row: &Value) -> bool {
    str_field(row, "valid_until").is_empty()
}

fn near_duplicate(a: &Value, b: &Value) -> bool {
    if decision_is_active(a) != decision_is_active(b) {
        return false;
    }
    let type_a = str_field(a, "type");
    let type_b = str_field(b, "type");
    if !type_a.is_empty() && !type_b.is_empty() && type_a != type_b {
        return false;
    }
    let sym_a = str_field(a, "symbol_id");
    let sym_b = str_field(b, "symbol_id");
    let file_a = str_field(a, "file_path");
    let file_b = str_field(b, "file_path");
    if (!sym_a.is_empty() && !sym_b.is_empty() && sym_a != sym_b)
        || (!file_a.is_empty() && !file_b.is_empty() && file_a != file_b)
    {
        return false;
    }
    let anchored = (!sym_a.is_empty() && sym_a == sym_b)
        || (!file_a.is_empty() && file_a == file_b)
        || (sym_a.is_empty() && sym_b.is_empty() && file_a.is_empty() && file_b.is_empty());
    if !anchored {
        return false;
    }
    let title_a = str_field(a, "title");
    let title_b = str_field(b, "title");
    let key_a = normalized_title_key(title_a);
    let key_b = normalized_title_key(title_b);
    // Empty keys (titles without any token characters) must not shortcut
    // to equality — fall through to the content-overlap requirement.
    if !key_a.is_empty() && key_a == key_b {
        return true;
    }
    if jaccard(&title_token_set(title_a), &title_token_set(title_b)) < 0.85 {
        return false;
    }
    let content_head =
        |row: &Value| -> String { str_field(row, "content").chars().take(600).collect() };
    jaccard(&token_set(&content_head(a)), &token_set(&content_head(b))) >= 0.5
}

fn rep_tier(row: &Value) -> u8 {
    if str_field(row, "source") == "manual" || str_field(row, "review_status") == "approved" {
        0
    } else {
        1
    }
}

/// True when `candidate` is a stronger representative than `current`:
/// active before invalidated, then manual/approved provenance, then
/// confidence, then recency, then lowest id.
fn is_better_rep(candidate: &Value, current: &Value) -> bool {
    // bool cmp: true (active) sorts Greater and wins.
    match decision_is_active(candidate).cmp(&decision_is_active(current)) {
        std::cmp::Ordering::Greater => return true,
        std::cmp::Ordering::Less => return false,
        std::cmp::Ordering::Equal => {}
    }
    match rep_tier(candidate).cmp(&rep_tier(current)) {
        std::cmp::Ordering::Less => return true,
        std::cmp::Ordering::Greater => return false,
        std::cmp::Ordering::Equal => {}
    }
    let conf = |r: &Value| r.get("confidence").and_then(Value::as_f64).unwrap_or(1.0);
    match conf(candidate).partial_cmp(&conf(current)) {
        Some(std::cmp::Ordering::Greater) => return true,
        Some(std::cmp::Ordering::Less) => return false,
        _ => {}
    }
    match str_field(candidate, "valid_from").cmp(str_field(current, "valid_from")) {
        std::cmp::Ordering::Greater => return true,
        std::cmp::Ordering::Less => return false,
        std::cmp::Ordering::Equal => {}
    }
    let id = |r: &Value| r.get("id").and_then(Value::as_i64).unwrap_or(i64::MAX);
    id(candidate) < id(current)
}

fn collect_dup_ids(row: &Value, into: &mut Vec<i64>) {
    if let Some(id) = row.get("id").and_then(Value::as_i64) {
        into.push(id);
    }
    if let Some(dups) = row.get("dup_ids").and_then(Value::as_array) {
        into.extend(dups.iter().filter_map(Value::as_i64));
    }
}

/// Merge near-duplicate rows, keeping the first-seen position of each group
/// (rows arrive relevance-ordered). Returns (merged rows, merged count).
fn merge_near_duplicates(rows: Vec<Value>) -> (Vec<Value>, usize) {
    let mut out: Vec<Value> = Vec::with_capacity(rows.len());
    let mut merged = 0usize;
    for row in rows {
        let group = out.iter().position(|rep| near_duplicate(rep, &row));
        match group {
            None => out.push(row),
            Some(idx) => {
                merged += 1;
                let mut dup_ids: Vec<i64> = Vec::new();
                if is_better_rep(&row, &out[idx]) {
                    let old_rep = std::mem::replace(&mut out[idx], row.clone());
                    collect_dup_ids(&old_rep, &mut dup_ids);
                    collect_dup_ids(&row, &mut dup_ids);
                } else {
                    collect_dup_ids(&row, &mut dup_ids);
                    if let Some(existing) = out[idx].get("dup_ids").and_then(Value::as_array) {
                        dup_ids.extend(existing.iter().filter_map(Value::as_i64));
                    }
                }
                dup_ids.sort_unstable();
                dup_ids.dedup();
                // A representative never lists itself as its own duplicate.
                if let Some(rep_id) = out[idx].get("id").and_then(Value::as_i64) {
                    dup_ids.retain(|d| *d != rep_id);
                }
                if let Value::Object(map) = &mut out[idx] {
                    if dup_ids.is_empty() {
                        map.remove("dup_ids");
                    } else {
                        map.insert("dup_ids".into(), json!(dup_ids));
                    }
                }
            }
        }
    }
    (out, merged)
}

fn format_id_list(ids: &[i64]) -> String {
    let shown: Vec<String> = ids.iter().take(5).map(|i| i.to_string()).collect();
    let mut text = shown.join(", ");
    if ids.len() > 5 {
        text.push_str(",…");
    }
    text
}

/// Quality signals over a displayed decision set. Emits only non-zero
/// categories plus one actionable recommendation per category; `None` when
/// the set is clean so clean payloads pay zero tokens for this.
type QualitySignals = (Value, Vec<String>);

fn analyze_quality(rows: &[Value], duplicates_merged: usize) -> Option<QualitySignals> {
    let signals_map = {
        let mut stale_ids: Vec<i64> = Vec::new();
        let mut low_conf_ids: Vec<i64> = Vec::new();
        let mut dup_ids: Vec<i64> = Vec::new();
        // (type, symbol_id) → normalized title → ids. Only symbol-anchored
        // rows can contradict: a file-level anchor is shared by unrelated
        // same-type decisions (logging policy + retry budget in one file),
        // so it must never be reported as a conflict.
        let mut by_symbol: HashMap<(String, String), HashMap<String, Vec<i64>>> = HashMap::new();
        for row in rows {
            let id = row.get("id").and_then(Value::as_i64);
            if row.get("stale").and_then(Value::as_bool) == Some(true) {
                if let Some(id) = id {
                    stale_ids.push(id);
                }
            }
            if let Some(confidence) = row.get("confidence").and_then(Value::as_f64) {
                if confidence < 0.6 {
                    if let Some(id) = id {
                        low_conf_ids.push(id);
                    }
                }
            }
            if let Some(dups) = row.get("dup_ids").and_then(Value::as_array) {
                dup_ids.extend(dups.iter().filter_map(Value::as_i64));
            }
            // compact_decision projections use the `symbol` key.
            let symbol = {
                let explicit = str_field(row, "symbol_id");
                if explicit.is_empty() {
                    str_field(row, "symbol")
                } else {
                    explicit
                }
            };
            if !symbol.is_empty() {
                if let Some(id) = id {
                    by_symbol
                        .entry((str_field(row, "type").to_string(), symbol.to_string()))
                        .or_default()
                        .entry(normalized_title_key(str_field(row, "title")))
                        .or_default()
                        .push(id);
                }
            }
        }
        let mut contradiction_groups: Vec<Vec<i64>> = by_symbol
            .values()
            .filter(|titles| titles.len() > 1)
            .map(|titles| {
                let mut ids: Vec<i64> = titles.values().flatten().copied().collect();
                ids.sort_unstable();
                ids
            })
            .collect();
        contradiction_groups.sort();
        (stale_ids, low_conf_ids, dup_ids, contradiction_groups)
    };
    let (stale_ids, low_conf_ids, dup_ids, contradiction_groups) = signals_map;

    let mut signals = Map::new();
    let mut recommendations: Vec<String> = Vec::new();
    if duplicates_merged > 0 {
        signals.insert("duplicates_merged".into(), json!(duplicates_merged));
        recommendations.push(format!(
            "Near-duplicates merged [{}]: invalidate the extras.",
            format_id_list(&dup_ids)
        ));
    }
    if !stale_ids.is_empty() {
        signals.insert("stale".into(), json!(stale_ids.len()));
        recommendations.push(format!(
            "Stale [{}] (symbol_missing): get_decision, then invalidate if superseded.",
            format_id_list(&stale_ids)
        ));
    }
    if !contradiction_groups.is_empty() {
        signals.insert("contradictions".into(), json!(contradiction_groups.len()));
        recommendations.push(format!(
            "Conflicting [{}] on same type+symbol: review, then invalidate superseded.",
            format_id_list(&contradiction_groups[0])
        ));
    }
    if !low_conf_ids.is_empty() {
        signals.insert("low_confidence".into(), json!(low_conf_ids.len()));
        recommendations.push(format!(
            "Low-confidence [{}] (<0.60): approve or reject after review.",
            format_id_list(&low_conf_ids)
        ));
    }
    if signals.is_empty() {
        None
    } else {
        Some((Value::Object(signals), recommendations))
    }
}

fn branch_filter_for(root: &str, arg: Option<&str>) -> db::BranchFilter {
    match arg.unwrap_or("current") {
        "all" => db::BranchFilter::All,
        "current" => match get_current_branch(Path::new(root)) {
            Some(branch) => db::BranchFilter::Name(branch),
            None => db::BranchFilter::All,
        },
        other => db::BranchFilter::Name(other.to_string()),
    }
}

// ── add_decision ───────────────────────────────────────────────────────────

fn tool_add_decision(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let title = req_str(args, "title")?;
    check_len(&title, "title", 1, 200)?;
    let content = req_str(args, "content")?;
    check_len(&content, "content", 1, 5000)?;
    let decision_type = req_str(args, "type")?;
    require_enum(&decision_type, &DECISION_TYPES, "type")?;
    let service_name = opt_str(args, "service_name")?;
    if let Some(s) = &service_name {
        check_len(s, "service_name", 0, 256)?;
    }
    let symbol_id = opt_str(args, "symbol_id")?;
    if let Some(s) = &symbol_id {
        check_len(s, "symbol_id", 0, 512)?;
    }
    let file_path = opt_str(args, "file_path")?;
    if let Some(s) = &file_path {
        check_len(s, "file_path", 1, 1024)?;
    }
    let tags = opt_string_array(args, "tags")?;
    if let Some(t) = &tags {
        if t.len() > 20 {
            return Err(TraceError::InvalidInput(
                "tags must have at most 20 items".into(),
            ));
        }
        for tag in t {
            check_len(tag, "tags item", 0, 64)?;
        }
    }
    let git_branch_arg = opt_nullable_str(args, "git_branch")?;
    let resolved_branch = match git_branch_arg {
        None => get_current_branch(&ctx.project_root),
        Some(None) => None,
        Some(Some(b)) => {
            check_len(&b, "git_branch", 0, 256)?;
            Some(b)
        }
    };
    let db = DecisionDb::open()?;
    let input = DecisionInput {
        title,
        content,
        r#type: decision_type,
        project_root: project_root_of(ctx),
        service_name,
        symbol_id,
        file_path,
        tags,
        source: Some("manual".into()),
        confidence: Some(1.0),
        git_branch: resolved_branch,
        ..Default::default()
    };
    let (decision, superseded) = db.add_with_supersession(&input)?;
    let mut out = Map::new();
    out.insert("added".into(), decision);
    if !superseded.is_empty() {
        out.insert(
            "superseded".into(),
            Value::Array(superseded.into_iter().map(|id| json!(id)).collect()),
        );
    }
    Ok(Value::Object(out))
}

// ── remember_decision ──────────────────────────────────────────────────────

struct RememberState {
    count: u32,
    first_at: i64,
    hashes: HashMap<String, i64>,
    hash_order: Vec<String>,
    last_touch: i64,
}

const REMEMBER_SESSION_LIMIT: u32 = 30;
const REMEMBER_WINDOW_MS: i64 = 60 * 60 * 1000;
const REMEMBER_HASH_CAP: usize = 200;
const REMEMBER_SESSION_PRUNE_MS: i64 = 24 * 60 * 60 * 1000;

fn remember_states() -> &'static Mutex<HashMap<String, RememberState>> {
    static STATES: OnceLock<Mutex<HashMap<String, RememberState>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn tool_remember_decision(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let title = req_str(args, "title")?;
    check_len(&title, "title", 1, 200)?;
    let content = req_str(args, "content")?;
    check_len(&content, "content", 1, 5000)?;
    let decision_type = req_str(args, "type")?;
    require_enum(&decision_type, &DECISION_TYPES, "type")?;
    let service_name = opt_str(args, "service_name")?;
    if let Some(s) = &service_name {
        check_len(s, "service_name", 0, 256)?;
    }
    let symbol_id = opt_str(args, "symbol_id")?;
    if let Some(s) = &symbol_id {
        check_len(s, "symbol_id", 0, 512)?;
    }
    let file_path = opt_str(args, "file_path")?;
    if let Some(s) = &file_path {
        check_len(s, "file_path", 1, 1024)?;
    }
    let tags = opt_string_array(args, "tags")?;
    if let Some(t) = &tags {
        if t.len() > 20 {
            return Err(TraceError::InvalidInput(
                "tags must have at most 20 items".into(),
            ));
        }
        for tag in t {
            check_len(tag, "tags item", 0, 64)?;
        }
    }
    let session_id_arg = opt_str(args, "session_id")?;
    if let Some(s) = &session_id_arg {
        check_len(s, "session_id", 0, 256)?;
    }
    let git_branch_arg = opt_nullable_str(args, "git_branch")?;
    let resolved_branch = match git_branch_arg {
        None => get_current_branch(&ctx.project_root),
        Some(None) => None,
        Some(Some(b)) => {
            check_len(&b, "git_branch", 0, 256)?;
            Some(b)
        }
    };

    let clean_title = sanitize_title(&title);
    if clean_title.is_none() || is_content_non_english(&content) {
        return Ok(json!({
            "id": null,
            "review_status": "rejected",
            "confidence": 0,
            "reason": "non_english_or_unparseable",
        }));
    }
    let effective_title = clean_title.unwrap_or_default();
    let now = now_ms();
    let sid = session_id_arg.unwrap_or_else(|| "_default".to_string());
    let hash = sha256_hex(&format!(
        "{}\0{}\0{}\0{}\0{}",
        effective_title,
        content,
        decision_type,
        symbol_id.as_deref().unwrap_or(""),
        file_path.as_deref().unwrap_or("")
    ));

    let db = DecisionDb::open()?;
    // Lock the per-session state only for bookkeeping; DB calls happen outside
    // the lock where possible.
    let existing_id = {
        let mut states = remember_states()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        states.retain(|_, st| now - st.last_touch <= REMEMBER_SESSION_PRUNE_MS);
        let state = states.entry(sid.clone()).or_insert_with(|| RememberState {
            count: 0,
            first_at: now,
            hashes: HashMap::new(),
            hash_order: Vec::new(),
            last_touch: now,
        });
        if now - state.first_at > REMEMBER_WINDOW_MS {
            state.count = 0;
            state.first_at = now;
        }
        state.last_touch = now;
        state.hashes.get(&hash).copied()
    };
    if let Some(existing_id) = existing_id {
        let existing = db.get_decision(existing_id)?;
        return Ok(json!({
            "id": existing_id,
            "review_status": existing.as_ref().and_then(|r| r.get("review_status")).and_then(Value::as_str),
            "confidence": existing.as_ref().and_then(|r| r.get("confidence")).and_then(Value::as_f64).unwrap_or(0.0),
            "deduplicated": true,
        }));
    }
    {
        let states = remember_states()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(state) = states.get(&sid) {
            if state.count >= REMEMBER_SESSION_LIMIT {
                let retry = (state.first_at + REMEMBER_WINDOW_MS - now).max(0);
                return Err(TraceError::InvalidInput(format!(
                    "remember_decision: {REMEMBER_SESSION_LIMIT} writes/hour per session reached (retry_after_ms={retry})"
                )));
            }
        }
    }

    let confidence = compute_confidence(
        &decision_type,
        &content,
        symbol_id.as_deref(),
        file_path.as_deref(),
        tags.as_deref().unwrap_or(&[]),
        service_name.as_deref(),
    );
    let review_threshold = 0.75_f64;
    let reject_threshold = 0.45_f64;
    if confidence < reject_threshold {
        return Ok(json!({
            "id": null,
            "review_status": "rejected",
            "confidence": confidence,
        }));
    }
    let review_status = if confidence >= review_threshold {
        None
    } else {
        Some("pending".to_string())
    };
    let input = DecisionInput {
        title: effective_title,
        content,
        r#type: decision_type,
        project_root: project_root_of(ctx),
        service_name,
        symbol_id,
        file_path,
        tags,
        session_id: Some(sid.clone()),
        source: Some("auto".into()),
        confidence: Some(confidence),
        git_branch: resolved_branch,
        review_status: review_status.clone(),
        ..Default::default()
    };
    let (decision, superseded_ids) = if review_status.is_none() {
        let (row, superseded) = db.add_with_supersession(&input)?;
        (row, superseded)
    } else {
        (db.add_decision(&input)?, Vec::new())
    };
    let decision_id = decision.get("id").and_then(Value::as_i64).unwrap_or(0);
    {
        let mut states = remember_states()
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(state) = states.get_mut(&sid) {
            state.count += 1;
            state.hashes.insert(hash.clone(), decision_id);
            state.hash_order.push(hash);
            while state.hash_order.len() > REMEMBER_HASH_CAP {
                let oldest = state.hash_order.remove(0);
                state.hashes.remove(&oldest);
            }
        }
    }
    let mut out = Map::new();
    out.insert("id".into(), json!(decision_id));
    out.insert(
        "review_status".into(),
        json!(review_status.as_deref().unwrap_or("approved")),
    );
    out.insert("confidence".into(), json!(confidence));
    if !superseded_ids.is_empty() {
        out.insert(
            "superseded".into(),
            Value::Array(superseded_ids.into_iter().map(|id| json!(id)).collect()),
        );
    }
    Ok(Value::Object(out))
}

// ── query_decisions ────────────────────────────────────────────────────────

fn tool_query_decisions(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let decision_type = opt_str(args, "type")?;
    if let Some(t) = &decision_type {
        require_enum(t, &DECISION_TYPES, "type")?;
    }
    let service_name = opt_str(args, "service_name")?;
    let symbol_id = opt_str(args, "symbol_id")?;
    let file_path = opt_str(args, "file_path")?;
    let file_path = file_path.map(|p| relativize_under_root(&p, &project_root_of(ctx)));
    let tag = opt_str(args, "tag")?;
    let search = opt_str(args, "search")?;
    let as_of = opt_str(args, "as_of")?;
    let include_invalidated = opt_bool(args, "include_invalidated")?.unwrap_or(false);
    let include_pending = opt_bool(args, "include_pending")?.unwrap_or(false);
    let review_status = opt_str(args, "review_status")?;
    if let Some(s) = &review_status {
        require_enum(s, &["pending", "approved", "rejected"], "review_status")?;
    }
    let git_branch = opt_str(args, "git_branch")?;
    let order_by = opt_str(args, "order_by")?;
    if let Some(o) = &order_by {
        require_enum(o, &["recency", "heat", "created_at"], "order_by")?;
    }
    let limit = opt_i64(args, "limit")?.unwrap_or(50);
    check_range(limit, "limit", 1, 100)?;
    let verify = opt_bool(args, "verify")?;
    let verification = opt_str(args, "verification")?;
    if let Some(v) = &verification {
        require_enum(
            v,
            &["ok", "symbol_missing", "code_changed", "stale"],
            "verification",
        )?;
    }
    let index_only = opt_bool(args, "index_only")?.unwrap_or(false);
    let _output_format = opt_str(args, "output_format")?;
    let root = project_root_of(ctx);
    let db = DecisionDb::open()?;
    let query = DecisionQuery {
        project_root: Some(root.clone()),
        service_name,
        r#type: decision_type,
        symbol_id,
        file_path,
        tag,
        search,
        as_of,
        include_invalidated,
        include_pending,
        review_status,
        git_branch: Some(branch_filter_for(&root, git_branch.as_deref())),
        order_by,
        rank_by_provenance: None,
        limit: Some(limit),
        offset: Some(0),
        heat_half_life_days: None,
        heat_freshness_days: None,
    };
    let verify_requested = verify != Some(false) || verification.is_some();
    let prepare = |row: Value| -> Option<Value> {
        let decorated = if verify_requested {
            decorate_verify(ctx, row)
        } else {
            row
        };
        if let Some(filter) = &verification {
            let is_stale = decorated.get("stale").and_then(Value::as_bool) == Some(true);
            let keep = match filter.as_str() {
                "stale" => is_stale,
                "ok" => !is_stale,
                other => decorated.get("verification").and_then(Value::as_str) == Some(other),
            };
            if !keep {
                return None;
            }
        }
        Some(decorated)
    };
    // Callers asking for invalidated rows get the full history unmerged:
    // collapsing a superseded row into its successor would hide exactly
    // the rows they requested. Otherwise page until `limit` distinct
    // representatives survive merging so duplicates never under-fill.
    let (mut merged_rows, duplicates_merged) = if include_invalidated {
        let rows = db.query_decisions(&query)?;
        let prepared: Vec<Value> = rows.into_iter().filter_map(&prepare).collect();
        (prepared, 0)
    } else {
        query_decisions_paged(&db, &query, limit, prepare)?
    };
    // Cluster membership annotations on the rendered representatives.
    let ids: Vec<i64> = merged_rows
        .iter()
        .filter_map(|r| r.get("id").and_then(Value::as_i64))
        .collect();
    let memberships = db.clusters_for_decisions(&ids)?;
    let mut cluster_by_decision: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut cluster_ids: Vec<i64> = Vec::new();
    for (decision_id, cluster_id) in memberships {
        cluster_by_decision
            .entry(decision_id)
            .or_default()
            .push(cluster_id);
        if !cluster_ids.contains(&cluster_id) {
            cluster_ids.push(cluster_id);
        }
    }
    for row in &mut merged_rows {
        if let Some(id) = row.get("id").and_then(Value::as_i64) {
            if let Some(list) = cluster_by_decision.get_mut(&id) {
                list.sort_unstable();
                if let Value::Object(map) = row {
                    map.insert("cluster_ids".into(), json!(list));
                }
            }
        }
    }
    let mut clusters_summary: BTreeMap<i64, Value> = BTreeMap::new();
    for cid in cluster_ids {
        if let Some(cluster) = db.get_cluster(cid)? {
            let title = cluster
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            clusters_summary.insert(cid, json!({"id": cid, "title": title}));
        }
    }
    let quality = analyze_quality(&merged_rows, duplicates_merged);
    let hit_ids: Vec<i64> = merged_rows
        .iter()
        .filter_map(|r| r.get("id").and_then(Value::as_i64))
        .collect();
    let _ = db.record_hits(&hit_ids);
    let out_decisions: Vec<Value> = if index_only {
        merged_rows.iter().map(decision_index_entry).collect()
    } else {
        merged_rows
    };
    let total_results = out_decisions.len();
    let stats = db.get_stats(Some(&root))?;
    let mut payload = Map::new();
    payload.insert("decisions".into(), Value::Array(out_decisions));
    payload.insert("total_results".into(), json!(total_results));
    payload.insert("store_stats".into(), stats);
    if let Some((signals, recommendations)) = quality {
        payload.insert("signals".into(), signals);
        payload.insert(
            "recommendations".into(),
            Value::Array(recommendations.into_iter().map(Value::String).collect()),
        );
    }
    if index_only {
        payload.insert("index_only".into(), json!(true));
    }
    if !clusters_summary.is_empty() {
        payload.insert(
            "clusters_summary".into(),
            Value::Array(clusters_summary.into_values().collect()),
        );
    }
    // `available_services` comes from the topology store, which is not ported.
    Ok(Value::Object(payload))
}

// ── get_decision ───────────────────────────────────────────────────────────

fn tool_get_decision(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let id = req_i64(args, "id")?;
    check_range(id, "id", 1, i64::MAX)?;
    let verify = opt_bool(args, "verify")?.unwrap_or(true);
    let db = DecisionDb::open()?;
    let decision = db
        .get_decision(id)?
        .ok_or_else(|| TraceError::NotFound(format!("Decision {id} not found")))?;
    let _ = db.record_hits(&[id]);
    let mut out = Map::new();
    if verify && decision.get("symbol_id").and_then(Value::as_str).is_some() {
        out.insert("decision".into(), decorate_verify(ctx, decision));
    } else {
        out.insert("decision".into(), decision);
    }
    Ok(Value::Object(out))
}

// ── export_decisions ───────────────────────────────────────────────────────

const EXPORT_LIMIT_DEFAULT: i64 = 500;
const EXPORT_LIMIT_MAX: i64 = 5000;

fn normalise_export_row(row: &Value) -> Value {
    let mut map = row.as_object().cloned().unwrap_or_default();
    let raw = map.remove("tags").and_then(|v| v.and_then_str());
    match raw {
        None => {
            map.insert("tags".into(), json!([]));
        }
        Some(raw) if raw.is_empty() => {
            map.insert("tags".into(), json!([]));
        }
        Some(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(items)) => {
                let tags: Vec<String> = items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect();
                map.insert("tags".into(), json!(tags));
            }
            _ => {
                map.insert("tags".into(), json!([]));
                map.insert("_tags_raw".into(), json!(raw));
            }
        },
    }
    Value::Object(map)
}

trait ValueExt {
    fn and_then_str(self) -> Option<String>;
}

impl ValueExt for Value {
    fn and_then_str(self) -> Option<String> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
}

fn render_export_markdown(rows: &[Value]) -> String {
    let services: std::collections::HashSet<String> = rows
        .iter()
        .map(|r| {
            r.get("service_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        })
        .collect();
    let multi_service = services.len() > 1;
    let mut grouped: Vec<(String, Vec<&Value>)> = Vec::new();
    for row in rows {
        let t = row
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some((_, list)) = grouped.iter_mut().find(|(ty, _)| *ty == t) {
            list.push(row);
        } else {
            grouped.push((t, vec![row]));
        }
    }
    let mut out: Vec<String> = Vec::new();
    let render_decision = |out: &mut Vec<String>, d: &Value| {
        out.push(format!(
            "## {}",
            d.get("title").and_then(Value::as_str).unwrap_or("")
        ));
        out.push(String::new());
        out.push(format!(
            "**Type:** {}  ",
            d.get("type").and_then(Value::as_str).unwrap_or("")
        ));
        out.push(format!(
            "**Created:** {}  ",
            short_date(d.get("created_at").and_then(Value::as_str).unwrap_or(""))
        ));
        if let Some(s) = d
            .get("service_name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(format!("**Service:** {s}  "));
        }
        if let Some(f) = d
            .get("file_path")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(format!("**File:** `{f}`  "));
        }
        if let Some(s) = d
            .get("symbol_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(format!("**Symbol:** `{s}`  "));
        }
        let tags: Vec<&str> = d
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if !tags.is_empty() {
            out.push(format!("**Tags:** {}  ", tags.join(", ")));
        }
        if let Some(confidence) = d.get("confidence").and_then(Value::as_f64) {
            if confidence < 0.999 {
                out.push(format!("**Confidence:** {confidence:.2}  "));
            }
        }
        if let Some(u) = d
            .get("valid_until")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            out.push(format!("**Invalidated:** {u}  "));
        }
        out.push(String::new());
        out.push(
            d.get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        out.push(String::new());
        out.push("---".into());
        out.push(String::new());
    };
    for (ty, decisions) in grouped {
        out.push(format!("# {ty}"));
        out.push(String::new());
        if multi_service {
            let mut by_service: Vec<(String, Vec<&Value>)> = Vec::new();
            for d in decisions {
                let key = d
                    .get("service_name")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| "(no service)".to_string());
                if let Some((_, list)) = by_service.iter_mut().find(|(k, _)| *k == key) {
                    list.push(d);
                } else {
                    by_service.push((key, vec![d]));
                }
            }
            for (service, scoped) in by_service {
                out.push(format!("### Service: {service}"));
                out.push(String::new());
                for d in scoped {
                    render_decision(&mut out, d);
                }
            }
        } else {
            for d in decisions {
                render_decision(&mut out, d);
            }
        }
    }
    let joined = out.join("\n");
    let trimmed = joined.trim_end_matches('\n').to_string();
    format!("{trimmed}\n")
}

fn tool_export_decisions(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let project_root_arg = opt_str(args, "project_root")?;
    if let Some(p) = &project_root_arg {
        check_len(p, "project_root", 0, 1024)?;
    }
    let scope_project = project_root_arg.unwrap_or_else(|| project_root_of(ctx));
    let service_name = opt_str(args, "service_name")?;
    let decision_type = opt_str(args, "type")?;
    if let Some(t) = &decision_type {
        require_enum(t, &DECISION_TYPES, "type")?;
    }
    let git_branch_arg = opt_str(args, "git_branch")?;
    let branch_filter = match git_branch_arg.as_deref() {
        None | Some("all") => db::BranchFilter::All,
        Some(other) => db::BranchFilter::Name(other.to_string()),
    };
    let include_invalidated = opt_bool(args, "include_invalidated")?.unwrap_or(false);
    let format = opt_str(args, "format")?.unwrap_or_else(|| "jsonl".to_string());
    require_enum(&format, &["jsonl", "markdown"], "format")?;
    let limit_arg = opt_i64(args, "limit")?;
    if let Some(l) = limit_arg {
        check_range(l, "limit", 1, EXPORT_LIMIT_MAX)?;
    }
    let limit = limit_arg
        .unwrap_or(EXPORT_LIMIT_DEFAULT)
        .min(EXPORT_LIMIT_MAX);
    let db = DecisionDb::open()?;
    let query = DecisionQuery {
        project_root: Some(scope_project.clone()),
        service_name: service_name.clone(),
        r#type: decision_type.clone(),
        git_branch: Some(branch_filter.clone()),
        include_invalidated,
        limit: Some(limit),
        ..Default::default()
    };
    let rows = db.query_decisions(&query)?;
    let normalised: Vec<Value> = rows.iter().map(normalise_export_row).collect();
    let (content, count) = if format == "markdown" {
        (render_export_markdown(&normalised), normalised.len())
    } else {
        let lines: Vec<String> = normalised
            .iter()
            .map(|r| serde_json::to_string(r).unwrap_or_else(|_| "{}".into()))
            .collect();
        (lines.join("\n"), normalised.len())
    };
    let git_branch_value: Value = match branch_filter {
        db::BranchFilter::All => json!("all"),
        db::BranchFilter::NullOnly => Value::Null,
        db::BranchFilter::Name(n) => json!(n),
    };
    Ok(json!({
        "format": format,
        "content": content,
        "count": count,
        "scope": {
            "project_root": scope_project,
            "service_name": service_name,
            "type": decision_type,
            "git_branch": git_branch_value,
            "include_invalidated": include_invalidated,
            "limit": limit,
        }
    }))
}

// ── invalidate / approve / reject ──────────────────────────────────────────

fn tool_invalidate_decision(args: &Args) -> Result<Value> {
    let id = req_i64(args, "id")?;
    check_range(id, "id", 1, i64::MAX)?;
    let valid_until = opt_str(args, "valid_until")?;
    if let Some(v) = &valid_until {
        check_len(v, "valid_until", 0, 30)?;
    }
    let db = DecisionDb::open()?;
    if !db.invalidate_decision(id, valid_until.as_deref())? {
        return Err(TraceError::NotFound(format!(
            "Decision {id} not found or already invalidated"
        )));
    }
    let updated = db.get_decision(id)?;
    Ok(json!({"invalidated": updated}))
}

fn tool_review_decision(args: &Args, approve: bool) -> Result<Value> {
    let id = req_i64(args, "id")?;
    check_range(id, "id", 1, i64::MAX)?;
    let db = DecisionDb::open()?;
    let status = if approve { "approved" } else { "rejected" };
    if !db.set_review_status(id, status, None)? {
        return Err(TraceError::NotFound(format!("Decision {id} not found")));
    }
    let updated = db.get_decision(id)?;
    if approve {
        Ok(json!({"approved": updated}))
    } else {
        Ok(json!({"rejected": updated}))
    }
}

// ── tune_decision_weights ──────────────────────────────────────────────────

fn tool_tune_decision_weights(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let project_root = opt_str(args, "project_root")?.unwrap_or_else(|| project_root_of(ctx));
    let min_events = opt_i64(args, "min_events")?.unwrap_or(25);
    check_range(min_events, "min_events", 10, 10000)?;
    let dry_run = opt_bool(args, "dry_run")?.unwrap_or(true);
    let db = DecisionDb::open()?;
    let raw_events = db.list_review_events(Some(&project_root))?;
    let mut events = Vec::new();
    for row in raw_events {
        let signals = row.get("signals").cloned().unwrap_or(Value::Null);
        let Some(signal_type) = signals
            .get("type")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let action = row.get("action").and_then(Value::as_str).unwrap_or("");
        events.push(TuneEvent {
            signals: ConfidenceSignals {
                has_code_ref: signals
                    .get("has_code_ref")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                content_length: signals
                    .get("content_length")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
                tag_count: signals
                    .get("tag_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
                r#type: signal_type.to_string(),
                has_service: signals
                    .get("has_service")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            },
            label: if action == "approve" { 1.0 } else { 0.0 },
        });
    }
    let current = load_weights();
    let outcome = tune_confidence_weights(&events, &current, min_events as usize);
    let mut applied = false;
    if outcome.ok && !dry_run {
        if let Some(weights) = &outcome.weights {
            save_weights(weights)?;
            applied = true;
        }
    }
    let mut out = Map::new();
    out.insert("ok".into(), json!(outcome.ok));
    out.insert("reason".into(), json!(outcome.reason));
    out.insert("events_used".into(), json!(outcome.events_used));
    if let Some(w) = &outcome.weights {
        out.insert("weights".into(), w.to_json());
    }
    if let Some(b) = &outcome.before {
        out.insert("before".into(), b.to_json());
    }
    if let Some(v) = outcome.loss_before {
        out.insert("loss_before".into(), util_nan_to_null(v));
    }
    if let Some(v) = outcome.loss_after {
        out.insert("loss_after".into(), util_nan_to_null(v));
    }
    out.insert("applied".into(), json!(applied));
    out.insert("dry_run".into(), json!(dry_run));
    Ok(Value::Object(out))
}

// ── timeline / stats ───────────────────────────────────────────────────────

fn tool_get_decision_timeline(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let symbol_id = opt_str(args, "symbol_id")?;
    if let Some(s) = &symbol_id {
        check_len(s, "symbol_id", 0, 512)?;
    }
    let file_path = opt_str(args, "file_path")?;
    if let Some(f) = &file_path {
        check_len(f, "file_path", 0, 1024)?;
    }
    let limit = opt_i64(args, "limit")?.unwrap_or(100);
    check_range(limit, "limit", 1, 200)?;
    let root = project_root_of(ctx);
    let db = DecisionDb::open()?;
    let timeline = db.get_timeline(&root, symbol_id.as_deref(), file_path.as_deref(), limit)?;
    let ids: Vec<i64> = timeline
        .iter()
        .filter_map(|t| t.get("id").and_then(Value::as_i64))
        .collect();
    let _ = db.record_hits(&ids);
    Ok(json!({"timeline": timeline, "count": timeline.len()}))
}

fn tool_get_decision_stats(ctx: &ToolContext) -> Result<Value> {
    let root = project_root_of(ctx);
    let db = DecisionDb::open()?;
    let stats = db.get_stats(Some(&root))?;
    let mined_count = db.mined_session_count()?;
    let indexed_sessions = db.indexed_session_ids(Some(&root))?;
    let chunk_count = db.session_chunk_count(Some(&root))?;
    let mut out = stats.as_object().cloned().unwrap_or_default();
    out.insert("sessions_mined".into(), json!(mined_count));
    out.insert("sessions_indexed".into(), json!(indexed_sessions.len()));
    out.insert("content_chunks".into(), json!(chunk_count));
    Ok(Value::Object(out))
}

// ── clusters / memo ────────────────────────────────────────────────────────

fn tool_build_decision_clusters(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let scope_root = opt_str(args, "project_root")?.unwrap_or_else(|| project_root_of(ctx));
    let service_name = opt_str(args, "service_name")?;
    let db = DecisionDb::open()?;
    let total_after = db.count_clusters(&scope_root, service_name.as_deref())?;
    Err(TraceError::Unsupported(format!(
        "no_ai_provider: build_decision_clusters requires an active AI provider (total_after={total_after})"
    )))
}

fn tool_consolidate_decisions(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let scope_root = opt_str(args, "project_root")?.unwrap_or_else(|| project_root_of(ctx));
    let service_name = opt_str(args, "service_name")?;
    let dry_run = opt_bool(args, "dry_run")?.unwrap_or(true);
    let purge_low_quality = opt_bool(args, "purge_low_quality")?.unwrap_or(false);
    if !purge_low_quality {
        return Err(TraceError::Unsupported(
            "no_ai_provider: consolidate_decisions requires an active AI provider".into(),
        ));
    }
    let db = DecisionDb::open()?;
    let rows = db.query_decisions(&DecisionQuery {
        project_root: Some(scope_root),
        service_name,
        limit: Some(10_000),
        rank_by_provenance: Some(false),
        ..Default::default()
    })?;
    let scanned = rows.len();
    let mut purged = Vec::new();
    for row in &rows {
        let source = row.get("source").and_then(Value::as_str).unwrap_or("");
        if source == "manual" {
            continue;
        }
        let title = row.get("title").and_then(Value::as_str).unwrap_or("");
        let content = row.get("content").and_then(Value::as_str).unwrap_or("");
        let Some(reason) = mined_decision_reject_reason(title, content) else {
            continue;
        };
        let id = row.get("id").and_then(Value::as_i64).unwrap_or(0);
        if !dry_run {
            let _ = db.invalidate_decision(id, None);
        }
        purged.push(json!({"id": id, "title": title, "reason": reason}));
    }
    Ok(json!({
        "mode": "purge_low_quality",
        "scanned": scanned,
        "purged_count": purged.len(),
        "purged": purged,
        "dry_run": dry_run,
    }))
}

fn tool_get_decision_clusters(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let scope_root = opt_str(args, "project_root")?.unwrap_or_else(|| project_root_of(ctx));
    let service_name = opt_str(args, "service_name")?;
    let search = opt_str(args, "search")?;
    let limit = opt_i64(args, "limit")?.unwrap_or(20);
    check_range(limit, "limit", 1, 100)?;
    let order_by = opt_str(args, "order_by")?.unwrap_or_else(|| "decision_count".into());
    require_enum(
        &order_by,
        &["decision_count", "updated_at", "title"],
        "order_by",
    )?;
    let db = DecisionDb::open()?;
    let clusters = db.list_clusters(
        &scope_root,
        service_name.as_deref(),
        search.as_deref(),
        &order_by,
        limit,
    )?;
    let mut enriched = Vec::new();
    for cluster in clusters {
        let id = cluster.get("id").and_then(Value::as_i64).unwrap_or(0);
        let tags = decision_tags(&cluster);
        let members = db.get_cluster_decisions(id, 5, false)?;
        let preview: Vec<Value> = members
            .iter()
            .filter_map(|m| m.get("title").cloned())
            .collect();
        enriched.push(json!({
            "id": id,
            "title": cluster.get("title"),
            "summary": cluster.get("summary"),
            "tags": tags,
            "primary_type": cluster.get("primary_type"),
            "decision_count": cluster.get("decision_count"),
            "updated_at": cluster.get("updated_at"),
            "decisions_preview": preview,
        }));
    }
    let total = enriched.len();
    Ok(json!({"clusters": enriched, "total": total}))
}

fn tool_get_cluster_decisions(args: &Args) -> Result<Value> {
    let id = req_i64(args, "id")?;
    check_range(id, "id", 1, i64::MAX)?;
    let limit = opt_i64(args, "limit")?.unwrap_or(100);
    check_range(limit, "limit", 1, 500)?;
    let include_invalidated = opt_bool(args, "include_invalidated")?.unwrap_or(false);
    let db = DecisionDb::open()?;
    let Some(cluster) = db.get_cluster(id)? else {
        return Ok(json!({"cluster": null, "decisions": []}));
    };
    let decisions = db.get_cluster_decisions(id, limit, include_invalidated)?;
    let tags = decision_tags(&cluster);
    Ok(json!({
        "cluster": {
            "id": id,
            "title": cluster.get("title"),
            "summary": cluster.get("summary"),
            "tags": tags,
            "primary_type": cluster.get("primary_type"),
            "decision_count": cluster.get("decision_count"),
            "updated_at": cluster.get("updated_at"),
        },
        "decisions": decisions,
    }))
}

fn tool_regenerate_project_memo(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let scope_root = opt_str(args, "project_root")?.unwrap_or_else(|| project_root_of(ctx));
    let service_name = opt_str(args, "service_name")?;
    let force = opt_bool(args, "force")?.unwrap_or(false);
    let db = DecisionDb::open()?;
    let threshold = 50;
    if !force {
        let since_last =
            db.count_decisions_since_last_memo(&scope_root, service_name.as_deref())?;
        if since_last < threshold {
            let existing = db.get_latest_project_memo(&scope_root, service_name.as_deref())?;
            let memo = existing.as_ref().map(|m| {
                json!({
                    "id": m.get("id"),
                    "version": m.get("version"),
                    "memo_md": m.get("memo_md"),
                    "estimated_tokens": m.get("estimated_tokens"),
                    "updated_at": m.get("updated_at"),
                })
            });
            return Ok(json!({
                "regenerated": false,
                "reason": "threshold_not_met",
                "decisions_since_last": since_last,
                "threshold": threshold,
                "memo": memo,
                "decisions_at_generation": existing.as_ref().and_then(|m| m.get("decisions_at_generation")).and_then(Value::as_i64).unwrap_or(0),
                "clusters_at_generation": existing.as_ref().and_then(|m| m.get("clusters_at_generation")).and_then(Value::as_i64).unwrap_or(0),
            }));
        }
    }
    Err(TraceError::Unsupported(
        "no_ai_provider: regenerate_project_memo requires an active AI provider".into(),
    ))
}

// ── session indexing / search ──────────────────────────────────────────────

fn tool_index_sessions(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let project_root_arg = opt_str(args, "project_root")?;
    if let Some(p) = &project_root_arg {
        check_len(p, "project_root", 0, 1024)?;
    }
    let force = opt_bool(args, "force")?.unwrap_or(false);
    let root = project_root_arg.unwrap_or_else(|| project_root_of(ctx));
    let db = DecisionDb::open()?;
    let result = index_sessions(&db, &root, force)?;
    Ok(json!({
        "sessions_scanned": result.sessions_scanned,
        "sessions_indexed": result.sessions_indexed,
        "sessions_skipped": result.sessions_skipped,
        "chunks_added": result.chunks_added,
        "errors": result.errors,
        "duration_ms": result.duration_ms,
    }))
}

fn tool_search_sessions(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let query = req_str(args, "query")?;
    check_len(&query, "query", 1, 500)?;
    let limit = opt_i64(args, "limit")?.unwrap_or(20);
    check_range(limit, "limit", 1, 50)?;
    let root = project_root_of(ctx);
    let db = DecisionDb::open()?;
    let chunk_count = db.session_chunk_count(Some(&root))?;
    if chunk_count == 0 {
        return Ok(json!({
            "message": "No sessions indexed yet. Run index_sessions first to enable cross-session search.",
            "hint": "Call index_sessions to index past conversation content.",
        }));
    }
    let results = db.search_sessions(&query, Some(&root), limit)?;
    let sessions_indexed = db.indexed_session_ids(Some(&root))?.len();
    Ok(json!({
        "results": results,
        "total_results": results.len(),
        "sessions_indexed": sessions_indexed,
    }))
}

// ── get_wake_up ────────────────────────────────────────────────────────────

fn project_basename(root: &str) -> String {
    Path::new(root)
        .file_name()
        .and_then(|s| s.to_str())
        .map(String::from)
        .unwrap_or_else(|| root.to_string())
}

fn load_sessions_file(root: &str) -> Vec<Value> {
    let hash = project_hash(root);
    let path = data_path("sessions").join(format!("{hash}.json"));
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

fn session_resume(root: &str, max_sessions: usize) -> Value {
    let all = load_sessions_file(root);
    if all.is_empty() {
        return json!({
            "project": project_basename(root),
            "sessions_available": 0,
            "recent_sessions": [],
            "hot_files": [],
            "persistent_dead_ends": [],
            "prefetch_candidates": [],
        });
    }
    let recent: Vec<&Value> = all
        .iter()
        .rev()
        .take(max_sessions)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let mut file_counts: HashMap<String, usize> = HashMap::new();
    for session in all.iter().rev().take(10) {
        if let Some(files) = session.get("files_touched").and_then(Value::as_array) {
            for f in files.iter().filter_map(Value::as_str) {
                *file_counts.entry(f.to_string()).or_default() += 1;
            }
        }
    }
    let mut hot: Vec<(String, usize)> = file_counts.into_iter().filter(|(_, c)| *c >= 2).collect();
    hot.sort_by_key(|x| std::cmp::Reverse(x.1));
    hot.truncate(10);
    let mut dead_counts: HashMap<String, usize> = HashMap::new();
    for session in all.iter().rev().take(10) {
        if let Some(dead_ends) = session.get("dead_ends").and_then(Value::as_array) {
            for de in dead_ends.iter().filter_map(Value::as_str) {
                *dead_counts.entry(de.to_string()).or_default() += 1;
            }
        }
    }
    let persistent_dead_ends: Vec<String> = dead_counts
        .into_iter()
        .filter(|(_, c)| *c >= 2)
        .map(|(k, _)| k)
        .collect();
    let mut prefetch: HashMap<String, i64> = HashMap::new();
    for session in all.iter().rev().take(10) {
        if let Some(boosts) = session.get("prefetch_boosts").and_then(Value::as_array) {
            for boost in boosts {
                if let Some(file) = boost.get("file").and_then(Value::as_str) {
                    let freq = boost.get("frequency").and_then(Value::as_i64).unwrap_or(0);
                    *prefetch.entry(file.to_string()).or_default() += freq;
                }
            }
        }
    }
    let mut prefetch_candidates: Vec<(String, i64)> = prefetch.into_iter().collect();
    prefetch_candidates.sort_by_key(|x| std::cmp::Reverse(x.1));
    prefetch_candidates.truncate(10);
    let recent_sessions: Vec<Value> = recent
        .iter()
        .map(|s| {
            let started = s.get("started_at").and_then(Value::as_str).unwrap_or("");
            let ended = s.get("ended_at").and_then(Value::as_str).unwrap_or("");
            let duration = match (parse_iso_ms(started), parse_iso_ms(ended)) {
                (Some(a), Some(b)) => ((b - a) as f64 / 60_000.0).round() as i64,
                _ => 0,
            };
            let files_touched: Vec<Value> = s
                .get("files_touched")
                .and_then(Value::as_array)
                .map(|a| a.iter().take(15).cloned().collect())
                .unwrap_or_default();
            json!({
                "session_id": s.get("session_id"),
                "when": started,
                "duration_min": duration,
                "calls": s.get("total_calls"),
                "files_touched": files_touched,
                "top_tools": s.get("top_tools").cloned().unwrap_or(json!({})),
                "dead_ends": s.get("dead_ends").cloned().unwrap_or(json!([])),
            })
        })
        .collect();
    json!({
        "project": project_basename(root),
        "sessions_available": all.len(),
        "recent_sessions": recent_sessions,
        "hot_files": hot.into_iter().map(|(file, sessions)| json!({"file": file, "sessions": sessions})).collect::<Vec<_>>(),
        "persistent_dead_ends": persistent_dead_ends,
        "prefetch_candidates": prefetch_candidates.into_iter().map(|(file, total_frequency)| json!({"file": file, "total_frequency": total_frequency})).collect::<Vec<_>>(),
    })
}

/// Fetch decision pages until `needed` distinct representatives survive
/// `keep` + near-duplicate merging (or the store is exhausted). A single
/// capped page would starve callers when duplicates cluster at the head
/// of the pool: merging shrinks the page, and rows beyond it never load.
fn fetch_distinct_decisions<F>(
    db: &DecisionDb,
    base: &DecisionQuery,
    page_size: i64,
    needed: usize,
    keep: F,
) -> Result<Vec<Value>>
where
    F: Fn(&Value) -> bool,
{
    let page_size = page_size.max(1);
    let mut raw: Vec<Value> = Vec::new();
    let mut offset: i64 = 0;
    loop {
        let mut page_query = base.clone();
        page_query.limit = Some(page_size);
        page_query.offset = Some(offset);
        let page = db.query_decisions(&page_query)?;
        if page.is_empty() {
            break;
        }
        let exhausted = (page.len() as i64) < page_size;
        raw.extend(page.into_iter().filter(|r| keep(r)));
        let (mut reps, _) = merge_near_duplicates(raw.clone());
        if reps.len() >= needed || exhausted {
            reps.truncate(needed);
            return Ok(reps);
        }
        offset += page_size;
        if offset >= 5000 {
            break;
        }
    }
    let (mut reps, _) = merge_near_duplicates(raw);
    reps.truncate(needed);
    Ok(reps)
}

/// Run `query_decisions` in pages until `limit` rows survive `prepare`
/// (verification decoration + optional verification filter) and
/// near-duplicate merging, or the store is exhausted. Merging after a single
/// SQL LIMIT would under-fill whenever duplicates cluster in the first page.
fn query_decisions_paged<F>(
    db: &DecisionDb,
    base: &DecisionQuery,
    limit: i64,
    prepare: F,
) -> Result<(Vec<Value>, usize)>
where
    F: Fn(Value) -> Option<Value>,
{
    let page_size = limit.max(1);
    let cap = limit.max(1) as usize;
    let mut raw: Vec<Value> = Vec::new();
    let mut offset: i64 = 0;
    loop {
        let mut page_query = base.clone();
        page_query.limit = Some(page_size);
        page_query.offset = Some(offset);
        let page = db.query_decisions(&page_query)?;
        if page.is_empty() {
            break;
        }
        let exhausted = (page.len() as i64) < page_size;
        raw.extend(page.into_iter().filter_map(&prepare));
        let (mut merged, _) = merge_near_duplicates(raw.clone());
        if merged.len() >= cap || exhausted {
            merged.truncate(cap);
            let visible = rendered_dup_count(&merged);
            return Ok((merged, visible));
        }
        offset += page_size;
        if offset >= 5000 {
            break;
        }
    }
    let (mut merged, _) = merge_near_duplicates(raw);
    merged.truncate(cap);
    let visible = rendered_dup_count(&merged);
    Ok((merged, visible))
}

/// Merged-row count actually visible on a rendered set: the sum of
/// surviving representatives' `dup_ids` lengths. Counts merges whose
/// representative was trimmed away are (correctly) not reported.
fn rendered_dup_count(rows: &[Value]) -> usize {
    rows.iter()
        .map(|r| {
            r.get("dup_ids")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0)
        })
        .sum()
}

fn tool_get_wake_up(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let max_decisions = opt_i64(args, "max_decisions")?;
    if let Some(v) = max_decisions {
        check_range(v, "max_decisions", 1, 30)?;
    }
    let _auto_mine = opt_bool(args, "auto_mine")?.unwrap_or(true);
    let cache_split = opt_bool(args, "cache_split")?.unwrap_or(true);
    let service_name = opt_str(args, "service_name")?;
    if let Some(s) = &service_name {
        check_len(s, "service_name", 1, 256)?;
    }
    let scope = opt_str(args, "scope")?;
    let max_sessions = opt_i64(args, "max_sessions")?.unwrap_or(5);
    check_range(max_sessions, "max_sessions", 1, 20)?;
    let include_history = opt_bool(args, "include_history")?.unwrap_or(false);
    let history_limit = opt_i64(args, "history_limit")?.unwrap_or(10);
    check_range(history_limit, "history_limit", 1, 50)?;
    let root = project_root_of(ctx);
    let db = DecisionDb::open()?;

    if scope.as_deref() == Some("resume") {
        let mut resume = session_resume(&root, max_sessions as usize);
        let top = db.query_decisions(&DecisionQuery {
            project_root: Some(root),
            limit: Some(5),
            ..Default::default()
        })?;
        if !top.is_empty() {
            let active: Vec<Value> = top.iter().map(compact_decision).collect();
            if let Some(obj) = resume.as_object_mut() {
                obj.insert("active_decisions".into(), Value::Array(active));
            }
        }
        return Ok(resume);
    }
    if scope.as_deref() == Some("project") {
        let memo = db.get_latest_project_memo(&root, service_name.as_deref())?;
        let mut payload = Map::new();
        payload.insert("memo".into(), memo.unwrap_or(Value::Null));
        if include_history {
            let history = db.list_project_memos(&root, service_name.as_deref(), history_limit)?;
            payload.insert("history".into(), Value::Array(history));
        }
        return Ok(Value::Object(payload));
    }

    let mined_count = db.mined_session_count()?;
    let indexed_count = db.indexed_session_ids(Some(&root))?.len();
    if cache_split {
        let conventions = fetch_distinct_decisions(
            &db,
            &DecisionQuery {
                project_root: Some(root.clone()),
                r#type: Some("convention".into()),
                ..Default::default()
            },
            5,
            5,
            |_| true,
        )?;
        let architecture = fetch_distinct_decisions(
            &db,
            &DecisionQuery {
                project_root: Some(root.clone()),
                r#type: Some("architecture_decision".into()),
                ..Default::default()
            },
            5,
            5,
            |_| true,
        )?;
        // Decorate before projecting so stale (symbol_missing) stable rows
        // are flagged in the entries and counted by analyze_quality.
        let conventions: Vec<Value> = conventions
            .into_iter()
            .map(|r| decorate_verify(ctx, r))
            .collect();
        let architecture: Vec<Value> = architecture
            .into_iter()
            .map(|r| decorate_verify(ctx, r))
            .collect();
        let mut stable_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();
        for d in conventions.iter().chain(architecture.iter()) {
            if let Some(id) = d.get("id").and_then(Value::as_i64) {
                stable_ids.insert(id);
            }
            if let Some(dups) = d.get("dup_ids").and_then(Value::as_array) {
                for dup in dups.iter().filter_map(Value::as_i64) {
                    stable_ids.insert(dup);
                }
            }
        }
        let mut conventions_entries: Vec<Value> =
            conventions.iter().map(compact_decision).collect();
        let architecture_entries: Vec<Value> = architecture.iter().map(compact_decision).collect();
        let topics = {
            let clusters =
                db.list_clusters(&root, service_name.as_deref(), None, "decision_count", 5)?;
            if clusters.is_empty() {
                None
            } else {
                Some(
                    clusters
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.get("id"),
                                "title": c.get("title"),
                                "decision_count": c.get("decision_count"),
                            })
                        })
                        .collect::<Vec<_>>(),
                )
            }
        };
        let memo = db
            .get_latest_project_memo(&root, service_name.as_deref())?
            .and_then(|m| {
                let memo_md = m.get("memo_md").and_then(Value::as_str).unwrap_or("");
                let est = m
                    .get("estimated_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if memo_md.is_empty() || est > 400 {
                    None
                } else {
                    Some(json!({
                        "memo_md": memo_md,
                        "version": m.get("version"),
                        "updated_at": m.get("updated_at"),
                        "estimated_tokens": est,
                    }))
                }
            });
        if memo.is_some() {
            conventions_entries.clear();
        }
        let stable_architecture = if memo.is_some() {
            Vec::new()
        } else {
            architecture_entries
        };
        let stats = db.get_stats(Some(&root))?;
        let build_stable = |convs: &Vec<Value>| {
            let mut m = Map::new();
            m.insert(
                "project".into(),
                json!({"name": project_basename(&root), "root": root.clone()}),
            );
            m.insert("conventions".into(), Value::Array(convs.clone()));
            m.insert(
                "architecture".into(),
                Value::Array(stable_architecture.clone()),
            );
            m.insert(
                "stats".into(),
                json!({
                    "total_active": stats.get("active"),
                    "total_decisions": stats.get("total"),
                    "sessions_mined": mined_count,
                    "sessions_indexed": indexed_count,
                    "by_type": stats.get("by_type"),
                }),
            );
            if let Some(t) = &topics {
                m.insert("topics".into(), Value::Array(t.clone()));
            }
            if let Some(memo_v) = &memo {
                m.insert("memo".into(), memo_v.clone());
            }
            Value::Object(m)
        };
        while {
            let rendered =
                serde_json::to_string(&build_stable(&conventions_entries)).unwrap_or_default();
            rendered.len().div_ceil(4) > 350 && !conventions_entries.is_empty()
        } {
            conventions_entries.pop();
        }
        let stable = build_stable(&conventions_entries);

        let since_iso = db::iso_from_ms(now_ms() - 7 * 86_400_000);
        let mut in_progress_rows: Vec<Value> = Vec::new();
        for t in ["discovery", "tradeoff", "bug_root_cause"] {
            let rows = fetch_distinct_decisions(
                &db,
                &DecisionQuery {
                    project_root: Some(root.clone()),
                    r#type: Some(t.into()),
                    ..Default::default()
                },
                10,
                10,
                |row| {
                    let valid_from = row.get("valid_from").and_then(Value::as_str).unwrap_or("");
                    if valid_from < since_iso.as_str() {
                        return false;
                    }
                    row.get("id")
                        .and_then(Value::as_i64)
                        .map(|id| !stable_ids.contains(&id))
                        .unwrap_or(false)
                },
            )?;
            in_progress_rows.extend(rows);
        }
        in_progress_rows.sort_by(|a, b| {
            let av = a.get("valid_from").and_then(Value::as_str).unwrap_or("");
            let bv = b.get("valid_from").and_then(Value::as_str).unwrap_or("");
            bv.cmp(av)
        });
        let (in_progress_rows, _) = merge_near_duplicates(in_progress_rows);
        let in_progress_rows: Vec<Value> = in_progress_rows
            .into_iter()
            .take(5)
            .map(|r| decorate_verify(ctx, r))
            .collect();
        let mut dynamic_seen = stable_ids.clone();
        for row in &in_progress_rows {
            if let Some(id) = row.get("id").and_then(Value::as_i64) {
                dynamic_seen.insert(id);
            }
            if let Some(dups) = row.get("dup_ids").and_then(Value::as_array) {
                for dup in dups.iter().filter_map(Value::as_i64) {
                    dynamic_seen.insert(dup);
                }
            }
        }
        let in_progress: Vec<Value> = in_progress_rows.iter().map(compact_decision).collect();
        let recent_limit = max_decisions.unwrap_or(5) as usize;
        let pool_limit = (recent_limit + dynamic_seen.len()).max(recent_limit) as i64;
        let recent_merged_rows = fetch_distinct_decisions(
            &db,
            &DecisionQuery {
                project_root: Some(root.clone()),
                ..Default::default()
            },
            pool_limit,
            recent_limit,
            |d| {
                let not_seen = d
                    .get("id")
                    .and_then(Value::as_i64)
                    .map(|id| !dynamic_seen.contains(&id))
                    .unwrap_or(true);
                not_seen && verify_decision(ctx, d).is_none()
            },
        )?;
        let recent_candidates: Vec<Value> =
            recent_merged_rows.into_iter().take(recent_limit).collect();
        let recent_decisions: Vec<Value> = recent_candidates.iter().map(compact_decision).collect();
        // Signals live in `dynamic` (per-turn volatile); `stable` stays
        // byte-stable for prompt caching. Clean sets emit nothing.
        // Rows and the merged count come strictly from what is rendered:
        // post-trim conventions (memo clears them), rendered architecture
        // (suppressed by a memo), and the truncated dynamic lists.
        let mut displayed: Vec<Value> = Vec::new();
        displayed.extend(conventions.iter().take(conventions_entries.len()).cloned());
        if memo.is_none() {
            displayed.extend(architecture.iter().cloned());
        }
        displayed.extend(in_progress_rows.iter().cloned());
        displayed.extend(recent_candidates.iter().cloned());
        let rendered_merged = rendered_dup_count(&displayed);
        let wake_quality = analyze_quality(&displayed, rendered_merged);
        let mut result = Map::new();
        result.insert("stable".into(), stable);
        let mut dynamic = json!({
            "recent_decisions": recent_decisions,
            "in_progress": in_progress,
        });
        if let Some((signals, recommendations)) = wake_quality {
            if let Some(obj) = dynamic.as_object_mut() {
                obj.insert("signals".into(), signals);
                obj.insert(
                    "recommendations".into(),
                    Value::Array(recommendations.into_iter().map(Value::String).collect()),
                );
            }
        }
        result.insert("dynamic".into(), dynamic);
        result.insert("estimated_tokens".into(), json!(0));
        result.insert(
            "_cache_hint".into(),
            json!({
                "inject_stable_into": "system_prompt",
                "inject_dynamic_into": "user_message",
                "rationale": "Stable is provider-cacheable; dynamic is per-turn.",
            }),
        );
        let len = serde_json::to_string(&Value::Object(result.clone()))
            .map(|s| s.len())
            .unwrap_or(0);
        result.insert("estimated_tokens".into(), json!(len.div_ceil(4)));
        return Ok(Value::Object(result));
    }

    // Legacy flat shape.
    let max_dec = max_decisions.unwrap_or(10) as usize;
    let recent_merged_rows = fetch_distinct_decisions(
        &db,
        &DecisionQuery {
            project_root: Some(root.clone()),
            ..Default::default()
        },
        (max_dec * 2) as i64,
        max_dec,
        |d| verify_decision(ctx, d).is_none(),
    )?;
    let recent_rows: Vec<Value> = recent_merged_rows.into_iter().take(max_dec).collect();
    let recent: Vec<Value> = recent_rows.iter().map(compact_decision).collect();
    let stats = db.get_stats(Some(&root))?;
    let mut result = Map::new();
    result.insert(
        "project".into(),
        json!({"name": project_basename(&root), "root": root}),
    );
    result.insert(
        "decisions".into(),
        json!({
            "total_active": stats.get("active"),
            "recent": recent,
        }),
    );
    result.insert(
        "memory".into(),
        json!({
            "total_decisions": stats.get("total"),
            "sessions_mined": mined_count,
            "sessions_indexed": indexed_count,
            "by_type": stats.get("by_type"),
        }),
    );
    if let Some((signals, recommendations)) =
        analyze_quality(&recent_rows, rendered_dup_count(&recent_rows))
    {
        result.insert("signals".into(), signals);
        result.insert(
            "recommendations".into(),
            Value::Array(recommendations.into_iter().map(Value::String).collect()),
        );
    }
    result.insert("estimated_tokens".into(), json!(0));
    let len = serde_json::to_string(&Value::Object(result.clone()))
        .map(|s| s.len())
        .unwrap_or(0);
    result.insert("estimated_tokens".into(), json!(len.div_ceil(4)));
    Ok(Value::Object(result))
}

// ── Knowledge / corpora ────────────────────────────────────────────────────

fn tool_list_corpora() -> Result<Value> {
    let items = list_corpora()?;
    let total = items.len();
    Ok(json!({"corpora": items, "total": total}))
}

fn tool_delete_corpus(args: &Args) -> Result<Value> {
    let name = req_str(args, "name")?;
    validate_corpus_name(&name)?;
    let removed = delete_corpus(&name)?;
    Ok(json!({"deleted": removed, "name": name}))
}

fn tool_query_corpus(args: &Args) -> Result<Value> {
    let name = req_str(args, "name")?;
    check_len(&name, "name", 1, 64)?;
    validate_corpus_name(&name)?;
    let question = req_str(args, "question")?;
    check_len(&question, "question", 1, 2000)?;
    let mode = opt_str(args, "mode")?.unwrap_or_else(|| "answer".into());
    require_enum(&mode, &["answer", "prompt-only"], "mode")?;
    let max_tokens = opt_i64(args, "max_tokens")?;
    if let Some(v) = max_tokens {
        check_range(v, "max_tokens", 64, 8192)?;
    }
    let temperature = opt_f64(args, "temperature")?;
    if let Some(t) = temperature {
        if !(0.0..=2.0).contains(&t) {
            return Err(TraceError::InvalidInput(
                "temperature must be between 0 and 2".into(),
            ));
        }
    }
    let manifest = load_corpus_manifest(&name)?
        .ok_or_else(|| TraceError::NotFound(format!("Corpus \"{name}\" not found")))?;
    let body = load_corpus_body(&name)?
        .ok_or_else(|| TraceError::NotFound(format!("Corpus \"{name}\" not found")))?;
    let project_root = manifest
        .get("projectRoot")
        .and_then(Value::as_str)
        .unwrap_or("");
    let scope = manifest.get("scope").and_then(Value::as_str).unwrap_or("");
    let system_prompt = format!(
        "You are answering questions about a specific code corpus. Use ONLY the \
         provided context to answer; if the answer is not in the context, say so \
         plainly. Cite file paths from the context when referencing code.\n\n\
         --- BEGIN CORPUS {name} (project: {project_root}, scope: \
         {scope}) ---\n{body}\n--- END CORPUS ---"
    );
    let composed_prompt = format!("{system_prompt}\n\nQuestion: {question}\n\nAnswer:");
    if mode == "prompt-only" {
        let approx_tokens = composed_prompt.len().div_ceil(4);
        return Ok(json!({
            "corpus": name,
            "prompt": composed_prompt,
            "approx_tokens": approx_tokens,
        }));
    }
    Err(TraceError::Unsupported(
        "No AI provider available; configure one or pass mode=\"prompt-only\"".into(),
    ))
}

fn tool_build_corpus(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let name = req_str(args, "name")?;
    check_len(&name, "name", 1, 64)?;
    validate_corpus_name(&name)?;
    let scope = req_str(args, "scope")?;
    require_enum(&scope, &["project", "module", "feature"], "scope")?;
    let module_path = opt_str(args, "module_path")?;
    if let Some(m) = &module_path {
        check_len(m, "module_path", 0, 512)?;
    }
    let feature_query = opt_str(args, "feature_query")?;
    if let Some(q) = &feature_query {
        check_len(q, "feature_query", 0, 500)?;
    }
    let token_budget = opt_i64(args, "token_budget")?.unwrap_or(50_000);
    check_range(token_budget, "token_budget", 1000, 200_000)?;
    let pack_strategy = opt_str(args, "pack_strategy")?.unwrap_or_else(|| "most_relevant".into());
    require_enum(
        &pack_strategy,
        &["most_relevant", "core_first", "compact"],
        "pack_strategy",
    )?;
    let description = opt_str(args, "description")?;
    if let Some(d) = &description {
        check_len(d, "description", 0, 500)?;
    }
    let overwrite = opt_bool(args, "overwrite")?.unwrap_or(false);
    let root = project_root_of(ctx);
    if !overwrite && corpus_exists(&name)? {
        return Err(TraceError::InvalidInput(format!(
            "Corpus \"{name}\" already exists; pass {{ overwrite: true }} to replace."
        )));
    }
    if scope == "module" && module_path.is_none() {
        return Err(TraceError::InvalidInput(
            "scope=module requires modulePath".into(),
        ));
    }
    if scope == "feature" && feature_query.is_none() {
        return Err(TraceError::InvalidInput(
            "scope=feature requires featureQuery".into(),
        ));
    }
    let files = ctx.store.list_files()?;
    let query_terms: Vec<String> = feature_query
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .map(|t| t.to_lowercase())
        .filter(|t| !t.is_empty())
        .collect();
    let mut selected: Vec<(i64, String, Option<i64>)> = Vec::new();
    for file in &files {
        if scope == "module" {
            if let Some(m) = module_path.as_deref() {
                let prefix = m.trim_matches('/');
                if !file.path.starts_with(prefix) {
                    continue;
                }
            }
        }
        if scope == "feature" {
            let haystack = file.path.to_lowercase();
            let score = query_terms.iter().filter(|t| haystack.contains(*t)).count();
            if score == 0 {
                continue;
            }
        }
        selected.push((file.id, file.path.clone(), file.byte_length));
    }
    if scope == "feature" && selected.is_empty() {
        // fall back to all files ranked by symbol text match
        for file in &files {
            let symbols = ctx.store.get_symbols_by_file(file.id)?;
            let haystack = format!(
                "{}\n{}",
                file.path.to_lowercase(),
                symbols
                    .iter()
                    .map(|s| format!("{} {}", s.name, s.fqn.clone().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
            );
            if query_terms.iter().any(|t| haystack.contains(t)) {
                selected.push((file.id, file.path.clone(), file.byte_length));
            }
        }
    }
    // Rough token budget ~4 chars/token; keep adding files until budget reached.
    let budget_chars = (token_budget as usize) * 4;
    let mut body = format!("# Corpus: {name}\n\n");
    let mut file_count = 0usize;
    let mut included_files = Vec::new();
    for (file_id, path, _) in &selected {
        if body.len() >= budget_chars {
            break;
        }
        let symbols = ctx.store.get_symbols_by_file(*file_id)?;
        let mut section = format!("## {path}\n\n");
        if pack_strategy == "compact" {
            for s in &symbols {
                let sig = s.signature.clone().unwrap_or_default();
                section.push_str(&format!("- `{}` ({}) `{}`\n", s.name, s.kind, sig));
            }
        } else {
            for s in &symbols {
                section.push_str(&format!(
                    "- `{}` ({}) lines {}-{}\n",
                    s.name,
                    s.kind,
                    s.line_start.unwrap_or(0),
                    s.line_end.unwrap_or(0)
                ));
            }
        }
        if body.len() + section.len() > budget_chars {
            let remaining = budget_chars.saturating_sub(body.len());
            let truncated: String = section.chars().take(remaining).collect();
            body.push_str(&truncated);
            included_files.push(path.clone());
            file_count += 1;
            break;
        }
        body.push_str(&section);
        body.push('\n');
        included_files.push(path.clone());
        file_count += 1;
    }
    if body.trim().is_empty() || selected.is_empty() {
        return Err(TraceError::InvalidInput(format!(
            "Pack produced no content for {scope}"
        )));
    }
    let previous = load_corpus_manifest(&name)?;
    let now = now_iso();
    let created_at = previous
        .as_ref()
        .and_then(|m| m.get("createdAt"))
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| now.clone());
    let estimated_tokens = body.len().div_ceil(4);
    let mut manifest = Map::new();
    manifest.insert("name".into(), json!(name));
    manifest.insert("projectRoot".into(), json!(root));
    manifest.insert("scope".into(), json!(scope));
    if let Some(m) = &module_path {
        manifest.insert("modulePath".into(), json!(m));
    }
    if let Some(q) = &feature_query {
        manifest.insert("featureQuery".into(), json!(q));
    }
    manifest.insert("tokenBudget".into(), json!(token_budget));
    manifest.insert("symbolCount".into(), json!(0));
    manifest.insert("fileCount".into(), json!(file_count));
    manifest.insert("estimatedTokens".into(), json!(estimated_tokens));
    manifest.insert("packStrategy".into(), json!(pack_strategy));
    manifest.insert("createdAt".into(), json!(created_at));
    manifest.insert("updatedAt".into(), json!(now));
    if let Some(d) = &description {
        manifest.insert("description".into(), json!(d));
    }
    let saved = save_corpus(&Value::Object(manifest), &body)?;
    let _ = included_files;
    Ok(json!({"saved": saved}))
}

// ── Execution state tools ──────────────────────────────────────────────────

fn tool_state_init(args: &Args) -> Result<Value> {
    let task_id = req_str(args, "task_id")?;
    let goal = req_str(args, "goal")?;
    let initial_plan = opt_string_array(args, "initial_plan")?;
    let format = opt_str(args, "format")?.unwrap_or_else(|| "compact".into());
    require_enum(&format, &["compact", "json"], "format")?;
    let db = StateDb::open()?;
    let state = db.init_state(&task_id, &goal, initial_plan.as_deref())?;
    if format == "json" {
        Ok(state)
    } else {
        Ok(Value::String(serialize_state_to_markdown(&state, 1)))
    }
}

fn tool_state_patch(args: &Args) -> Result<Value> {
    let task_id = req_str(args, "task_id")?;
    let patch = args
        .get("patch")
        .cloned()
        .ok_or_else(|| TraceError::InvalidInput("missing required argument: patch".into()))?;
    if !patch.is_object() {
        return Err(TraceError::InvalidInput("patch must be an object".into()));
    }
    let format = opt_str(args, "format")?.unwrap_or_else(|| "compact".into());
    require_enum(&format, &["compact", "json"], "format")?;
    let db = StateDb::open()?;
    let (version, state) = db.patch_state(&task_id, &patch)?;
    if format == "json" {
        Ok(state)
    } else {
        Ok(json!({
            "success": true,
            "version": version,
            "active_step_id": state.pointer("/plan/active_step_id").cloned().unwrap_or(Value::Null),
            "status": state.get("status").cloned().unwrap_or(Value::Null),
        }))
    }
}

fn tool_state_get(args: &Args) -> Result<Value> {
    let task_id = req_str(args, "task_id")?;
    let format = opt_str(args, "format")?.unwrap_or_else(|| "compact".into());
    require_enum(&format, &["compact", "json", "markdown"], "format")?;
    let db = StateDb::open()?;
    let Some(entry) = db.get_state(&task_id)? else {
        return Err(TraceError::NotFound(format!(
            "Task state not found for task_id \"{task_id}\". Use trace_state_init first."
        )));
    };
    if format == "json" {
        Ok(entry.state)
    } else {
        Ok(Value::String(serialize_state_to_markdown(
            &entry.state,
            entry.version,
        )))
    }
}

fn tool_state_checkpoint(args: &Args) -> Result<Value> {
    let task_id = req_str(args, "task_id")?;
    let label = req_str(args, "label")?;
    let db = StateDb::open()?;
    let cp = db.create_checkpoint(&task_id, &label)?;
    Ok(json!({
        "success": true,
        "checkpoint_id": cp.id,
        "label": cp.label,
        "version": cp.version,
    }))
}

fn tool_state_rollback(args: &Args) -> Result<Value> {
    let task_id = req_str(args, "task_id")?;
    let checkpoint = match args.get("checkpoint") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => {
            return Err(TraceError::InvalidInput(
                "missing required argument: checkpoint".into(),
            ))
        }
    };
    let format = opt_str(args, "format")?.unwrap_or_else(|| "compact".into());
    require_enum(&format, &["compact", "json"], "format")?;
    let db = StateDb::open()?;
    let info = db.rollback_to_checkpoint(&task_id, &checkpoint)?;
    if format == "json" {
        Ok(info.state)
    } else {
        Ok(json!({
            "success": true,
            "version": info.version,
            "rolled_back_to": info.rolled_back_to,
            "active_step_id": info.state.pointer("/plan/active_step_id").cloned().unwrap_or(Value::Null),
            "status": info.state.get("status").cloned().unwrap_or(Value::Null),
        }))
    }
}

fn tool_state_add_dead_end(args: &Args) -> Result<Value> {
    let task_id = req_str(args, "task_id")?;
    let reason = req_str(args, "reason")?;
    let approach = opt_str(args, "approach")?;
    let db = StateDb::open()?;
    let (version, state) = db.add_dead_end(&task_id, &reason, approach.as_deref())?;
    let count = state
        .pointer("/blockers_and_dead_ends/dead_ends")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0);
    Ok(json!({
        "success": true,
        "version": version,
        "dead_ends_count": count,
    }))
}

fn tool_state_list(args: &Args) -> Result<Value> {
    let limit = opt_i64(args, "limit")?.unwrap_or(30);
    if limit < 1 {
        return Err(TraceError::InvalidInput("limit must be positive".into()));
    }
    let db = StateDb::open()?;
    let states = db.list_states(limit)?;
    let total = states.len();
    Ok(json!({"states": states, "total": total}))
}

// ── Session / analytics / savings tools ────────────────────────────────────

fn newest_session_mtime(root: &str) -> Option<i64> {
    list_project_sessions(root).iter().map(|s| s.mtime_ms).max()
}

fn attach_analytics_meta(
    payload: &mut Value,
    db: &AnalyticsDb,
    root: &str,
    calls_empty: bool,
) -> Result<()> {
    let sessions = list_project_sessions(root);
    let no_files = sessions.is_empty();
    if calls_empty && no_files {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "_warnings".into(),
                json!([no_session_data_warning(Some(root))]),
            );
        }
    }
    let newest = sessions.iter().map(|s| s.mtime_ms).max();
    if let Some(status) = ingestion_status(db, newest)? {
        let stale = status
            .get("stale")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let warning = if stale {
            let ingested = status
                .get("ingested_through")
                .and_then(Value::as_str)
                .unwrap_or("never");
            let newest_iso = status
                .get("newest_session_log_at")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let behind = status
                .get("behind_hours")
                .and_then(Value::as_f64)
                .map(|v| format!("{v}h"))
                .unwrap_or_else(|| "unknown".into());
            Some(format!(
                "Analytics DB is STALE: last ingested {ingested}, newest session log on disk is {newest_iso} ({behind} newer). These numbers do not cover the most recent sessions — run `trace-mcp analytics sync`."
            ))
        } else {
            None
        };
        if let Some(obj) = payload.as_object_mut() {
            if let Some(w) = warning {
                let mut warnings: Vec<Value> = obj
                    .get("_warnings")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                warnings.push(json!(w));
                obj.insert("_warnings".into(), Value::Array(warnings));
            }
            obj.insert("_ingestion".into(), status);
        }
    }
    Ok(())
}

fn tool_get_session_analytics(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let period = opt_str(args, "period")?.unwrap_or_else(|| "week".into());
    require_enum(&period, &["today", "week", "month", "all"], "period")?;
    let session_id = opt_str(args, "session_id")?;
    if let Some(s) = &session_id {
        check_len(s, "session_id", 1, 128)?;
    }
    let root = project_root_of(ctx);
    let db = AnalyticsDb::open()?;
    let mut payload = db.session_analytics(Some(&root), Some(&period), session_id.as_deref())?;
    let empty = payload
        .get("sessionsCount")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        == 0;
    attach_analytics_meta(&mut payload, &db, &root, empty)?;
    Ok(payload)
}

fn tool_get_optimization_report(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let period = opt_str(args, "period")?.unwrap_or_else(|| "week".into());
    require_enum(&period, &["today", "week", "month", "all"], "period")?;
    let root = project_root_of(ctx);
    let db = AnalyticsDb::open()?;
    let calls = db.tool_calls(Some(&root), Some(&period), None)?;
    let mut payload = optimize_calls(&calls, &period);
    attach_analytics_meta(&mut payload, &db, &root, calls.is_empty())?;
    Ok(payload)
}

fn tool_get_usage_trends(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let days = opt_i64(args, "days")?.unwrap_or(30);
    check_range(days, "days", 1, 365)?;
    let root = project_root_of(ctx);
    let db = AnalyticsDb::open()?;
    let trends = db.usage_trends(days)?;
    let mut sessions = 0i64;
    let mut tokens = 0i64;
    let mut cost_usd = 0.0f64;
    let mut tool_calls = 0i64;
    for day in &trends {
        sessions += day.get("sessions").and_then(Value::as_i64).unwrap_or(0);
        tokens += day.get("tokens").and_then(Value::as_i64).unwrap_or(0);
        cost_usd += day.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
        tool_calls += day.get("tool_calls").and_then(Value::as_i64).unwrap_or(0);
    }
    let mut payload = json!({
        "days": days,
        "daily": trends,
        "totals": {
            "sessions": sessions,
            "tokens": tokens,
            "cost_usd": cost_usd,
            "tool_calls": tool_calls,
        }
    });
    let newest = newest_session_mtime(&root);
    if let Some(status) = ingestion_status(&db, newest)? {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("_ingestion".into(), status);
        }
    }
    Ok(payload)
}

fn tool_get_session_stats() -> Result<Value> {
    let saved = read_savings_json();
    let cumulative = saved.as_ref().map(|v| {
        let mut map = v.as_object().cloned().unwrap_or_default();
        map.remove("measured_daily");
        Value::Object(map)
    });
    let report = build_savings_report(saved.as_ref());
    let mut out = Map::new();
    // Per-session counters are not recorded by the Rust dispatcher yet; mark
    // them explicitly unavailable instead of reporting fabricated zeros.
    out.insert(
        "session".into(),
        json!({
            "unavailable": true,
            "reason": "Session savings/latency recording is not ported into the Rust dispatcher yet",
        }),
    );
    if let Some(c) = cumulative {
        out.insert("cumulative".into(), c);
    }
    out.insert("report".into(), report);
    Ok(Value::Object(out))
}

fn tool_check_embedding_drift(args: &Args) -> Result<Value> {
    let _capture = opt_bool(args, "capture")?;
    if let Some(t) = opt_f64(args, "threshold")? {
        if !(0.0..=2.0).contains(&t) {
            return Err(TraceError::InvalidInput(
                "threshold must be between 0 and 2".into(),
            ));
        }
    }
    Ok(json!({
        "status": "no_provider",
        "message": "No embedding service available. Configure ai.enabled = true and a provider with embedding support.",
    }))
}

fn tool_tune_weights(args: &Args) -> Result<Value> {
    let _dry_run = opt_bool(args, "dry_run")?;
    if let Some(min_events) = opt_i64(args, "min_events")? {
        check_range(min_events, "min_events", 5, 10000)?;
    }
    Ok(json!({
        "applied": false,
        "reason": "Ranking ledger is disabled. Set telemetry.enabled = true in config.jsonc and run a few search queries first.",
    }))
}

fn tool_analyze_perf(args: &Args) -> Result<Value> {
    let top = opt_i64(args, "top")?.unwrap_or(20);
    check_range(top, "top", 1, 200)?;
    let _tool = opt_str(args, "tool")?;
    let window = opt_str(args, "window")?.unwrap_or_else(|| "session".into());
    require_enum(&window, &["session", "1h", "24h", "7d", "all"], "window")?;
    let _output_format = opt_str(args, "output_format")?;
    if window != "session" {
        return Ok(json!({
            "tools": [],
            "total_tools": 0,
            "source": "persistent",
            "error": "Persistent telemetry is disabled. Set telemetry.enabled = true in config.jsonc and restart the server to enable cross-session analysis.",
        }));
    }
    Err(TraceError::Unsupported(
        "analyze_perf session window is not ported yet (session latency ring not ported)".into(),
    ))
}

fn tool_get_real_savings(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let period = opt_str(args, "period")?.unwrap_or_else(|| "week".into());
    require_enum(&period, &["today", "week", "month", "all"], "period")?;
    let root = project_root_of(ctx);
    let db = AnalyticsDb::open()?;
    let calls = db.tool_calls(Some(&root), Some(&period), None)?;
    let mut payload = analyze_real_savings(ctx, &calls, &period);
    attach_analytics_meta(&mut payload, &db, &root, calls.is_empty())?;
    Ok(payload)
}

struct FileAlt {
    tokens: i64,
    tool: &'static str,
}

fn alternative_tokens(ctx: &ToolContext, file_path: &str) -> Option<FileAlt> {
    let normalized = if file_path.matches('/').count() >= 5 {
        file_path.splitn(5, '/').nth(4).unwrap_or(file_path)
    } else {
        file_path
    };
    let file = ctx
        .store
        .get_file_by_path(normalized)
        .ok()
        .flatten()
        .or_else(|| ctx.store.get_file_by_path(file_path).ok().flatten())
        .or_else(|| {
            ctx.store
                .list_files()
                .ok()?
                .into_iter()
                .find(|f| file_path.ends_with(&f.path))
        })?;
    let file_bytes = file.byte_length.unwrap_or(0);
    if file_bytes == 0 {
        return None;
    }
    let symbols = ctx.store.get_symbols_by_file(file.id).ok()?;
    if symbols.is_empty() {
        return Some(FileAlt {
            tokens: ((file_bytes as f64 * 0.15) / 3.5).ceil() as i64,
            tool: "get_outline",
        });
    }
    let signature_bytes: i64 = symbols
        .iter()
        .map(|s| s.signature.as_ref().map(|x| x.len() as i64).unwrap_or(0))
        .sum();
    let avg_symbol_bytes = symbols
        .iter()
        .map(|s| (s.byte_end - s.byte_start).max(0))
        .sum::<i64>()
        / symbols.len().max(1) as i64;
    let outline_tokens = if signature_bytes > 0 {
        (signature_bytes as f64 / 3.5).ceil() as i64
    } else {
        ((file_bytes as f64 * 0.1) / 3.5).ceil() as i64
    };
    let one_symbol_tokens = (avg_symbol_bytes as f64 / 3.5).ceil() as i64;
    Some(FileAlt {
        tokens: outline_tokens + one_symbol_tokens,
        tool: "get_outline + get_symbol",
    })
}

fn is_read_tool(name: &str) -> bool {
    matches!(
        name,
        "Read" | "mcp__phpstorm__read_file" | "mcp__phpstorm__get_file_text_by_path"
    )
}

fn analyze_real_savings(
    ctx: &ToolContext,
    calls: &[analytics::AnalyticsToolCall],
    period: &str,
) -> Value {
    let mut file_groups: BTreeMap<String, (i64, i64, String)> = BTreeMap::new();
    let mut all_read_count = 0i64;
    let mut read_session_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for tc in calls {
        let is_read = is_read_tool(&tc.tool_name) && tc.target_file.is_some();
        let is_bash_cat = (tc.tool_short_name == "Bash" || tc.tool_short_name == "bash")
            && tc.input_snippet.as_deref().is_some_and(|s| {
                ["cat", "head", "tail"].iter().any(|w| {
                    s.split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|tok| tok == *w)
                })
            })
            && tc.target_file.is_some();
        if !is_read && !is_bash_cat {
            continue;
        }
        all_read_count += 1;
        read_session_ids.insert(tc.session_id.clone());
        let file = tc.target_file.clone().unwrap_or_default();
        let entry = file_groups
            .entry(file)
            .or_insert((0, 0, tc.tool_name.clone()));
        entry.0 += 1;
        entry.1 += tc.output_tokens_estimate;
    }
    let mut files_in_index = 0i64;
    let mut files_not_indexed = 0i64;
    let mut replaceable_tokens = 0i64;
    let mut achievable_tokens = 0i64;
    let mut by_file: Vec<Value> = Vec::new();
    let mut tool_replacements: BTreeMap<String, (String, i64, i64, i64, i64, i64)> =
        BTreeMap::new();
    for (file, (reads, tokens, tool_name)) in &file_groups {
        let alt = alternative_tokens(ctx, file);
        let tool_key = if is_read_tool(tool_name) {
            tool_name.clone()
        } else {
            "Bash (cat/head/tail)".to_string()
        };
        let tr = tool_replacements
            .entry(tool_key.clone())
            .or_insert((tool_key, 0, 0, 0, 0, 0));
        tr.1 += reads;
        tr.2 += tokens;
        match alt {
            Some(alt) => {
                files_in_index += 1;
                let alt_total = (alt.tokens * reads).min(*tokens);
                replaceable_tokens += tokens;
                achievable_tokens += alt_total;
                by_file.push(json!({
                    "file": file,
                    "reads": reads,
                    "totalReadTokens": tokens,
                    "bestAlternative": alt.tool,
                    "alternativeTokens": alt_total,
                    "savingsPct": if *tokens > 0 { ((1.0 - alt_total as f64 / *tokens as f64) * 100.0).round() as i64 } else { 0 },
                }));
                tr.3 += reads;
                tr.4 += tokens;
                tr.5 += tokens - alt_total;
            }
            None => files_not_indexed += 1,
        }
    }
    by_file.sort_by(|a, b| {
        let asave = a
            .get("totalReadTokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            - a.get("alternativeTokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
        let bsave = b
            .get("totalReadTokens")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            - b.get("alternativeTokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
        bsave.cmp(&asave)
    });
    by_file.truncate(20);
    let savings_tokens = replaceable_tokens - achievable_tokens;
    let mut cost_savings = Map::new();
    for (model, price) in model_pricing() {
        cost_savings.insert(
            model.to_string(),
            json!(format!("${:.2}", savings_tokens as f64 * price)),
        );
    }
    let mut tool_replaced = Map::new();
    for (key, (original, calls, tokens, replaceable_calls, replaceable_tokens, savings)) in
        tool_replacements
    {
        tool_replaced.insert(
            key,
            json!({
                "originalTool": original,
                "calls": calls,
                "tokens": tokens,
                "replaceableCalls": replaceable_calls,
                "replaceableTokens": replaceable_tokens,
                "savingsTokens": savings,
            }),
        );
    }
    // A/B comparison
    let mut session_map: BTreeMap<String, (bool, i64, i64)> = BTreeMap::new();
    for tc in calls {
        let entry = session_map
            .entry(tc.session_id.clone())
            .or_insert((false, 0, 0));
        entry.1 += tc.output_tokens_estimate;
        entry.2 += 1;
        if analytics::is_trace_tool_server(&tc.tool_server) {
            entry.0 = true;
        }
    }
    let with_trace: Vec<(bool, i64, i64)> = session_map
        .values()
        .filter(|(has, _, _)| *has)
        .cloned()
        .collect();
    let without_trace: Vec<(bool, i64, i64)> = session_map
        .values()
        .filter(|(has, _, _)| !*has)
        .cloned()
        .collect();
    let ab_comparison = if with_trace.len() >= 2 && without_trace.len() >= 2 {
        let avg = |v: &[(bool, i64, i64)]| -> (i64, i64) {
            let n = v.len() as f64;
            (
                (v.iter().map(|x| x.1).sum::<i64>() as f64 / n).round() as i64,
                (v.iter().map(|x| x.2).sum::<i64>() as f64 / n).round() as i64,
            )
        };
        let (wt_tokens, wt_calls) = avg(&with_trace);
        let (wo_tokens, wo_calls) = avg(&without_trace);
        Some(json!({
            "sessionsWithTraceMcp": {"count": with_trace.len(), "avgTokensPerSession": wt_tokens, "avgToolCalls": wt_calls},
            "sessionsWithoutTraceMcp": {"count": without_trace.len(), "avgTokensPerSession": wo_tokens, "avgToolCalls": wo_calls},
            "difference": {
                "tokensSavedPct": if wo_tokens > 0 { ((1.0 - wt_tokens as f64 / wo_tokens as f64) * 100.0).round() as i64 } else { 0 },
                "fewerToolCallsPct": if wo_calls > 0 { ((1.0 - wt_calls as f64 / wo_calls as f64) * 100.0).round() as i64 } else { 0 },
            },
        }))
    } else {
        None
    };
    let mut payload = Map::new();
    payload.insert("period".into(), json!(period));
    payload.insert("sessionsAnalyzed".into(), json!(read_session_ids.len()));
    payload.insert("fileReadsAnalyzed".into(), json!(all_read_count));
    payload.insert("filesInIndex".into(), json!(files_in_index));
    payload.insert("filesNotIndexed".into(), json!(files_not_indexed));
    payload.insert(
        "summary".into(),
        json!({
            "totalReadTokens": replaceable_tokens,
            "achievableWithTraceMcp": achievable_tokens,
            "potentialSavingsTokens": savings_tokens,
            "potentialSavingsPct": if replaceable_tokens > 0 { ((savings_tokens as f64 / replaceable_tokens as f64) * 100.0).round() as i64 } else { 0 },
            "potentialCostSavings": Value::Object(cost_savings),
        }),
    );
    payload.insert("byFile".into(), Value::Array(by_file));
    payload.insert("byToolReplaced".into(), Value::Object(tool_replaced));
    if let Some(ab) = ab_comparison {
        payload.insert("abComparison".into(), ab);
    }
    Value::Object(payload)
}

// ── benchmark_project ──────────────────────────────────────────────────────

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = (self.0.wrapping_mul(1664525).wrapping_add(1013904223)) & 0x7fff_ffff;
        self.0 as f64 / 0x7fff_ffff as f64
    }
}

fn reduction_pct(baseline: i64, compact: i64) -> f64 {
    if baseline > 0 {
        ((1.0 - compact as f64 / baseline as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    }
}

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        0.0
    } else {
        xs.iter().sum::<f64>() / xs.len() as f64
    }
}

fn stddev(xs: &[f64]) -> f64 {
    if xs.len() < 2 {
        return 0.0;
    }
    let m = mean(xs);
    let var = xs.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (xs.len() - 1) as f64;
    var.sqrt()
}

fn percentile(xs: &[f64], p: f64) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let mut sorted = xs.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = (((p / 100.0) * sorted.len() as f64).ceil() as isize - 1)
        .min(sorted.len() as isize - 1)
        .max(0) as usize;
    sorted[idx]
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn stats_json(values: &[f64]) -> Value {
    json!({
        "mean": round2(mean(values)),
        "stddev": round2(stddev(values)),
        "p95": round2(percentile(values, 95.0)),
        "samples": values.len(),
    })
}

fn sample_indices(len: usize, count: usize, rand: &mut Lcg) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    if len <= count {
        return (0..len).collect();
    }
    let mut idx: Vec<usize> = (0..len).collect();
    for i in (0..idx.len()).rev() {
        let j = (rand.next() * (i + 1) as f64).floor() as usize;
        idx.swap(i, j.min(i));
    }
    idx.truncate(count);
    idx
}

struct BenchSymbol {
    name: String,
    file_path: String,
    file_byte_length: i64,
    source_bytes: i64,
}

struct BenchFile {
    path: String,
    byte_length: i64,
    symbol_count: i64,
    signature_total: i64,
}

struct BenchOutcome {
    result: Value,
}

fn run_benchmark(ctx: &ToolContext, queries: i64, seed: i64) -> BenchOutcome {
    let files_raw = ctx.store.list_files().unwrap_or_default();
    let mut files: Vec<BenchFile> = Vec::new();
    let mut symbols: Vec<BenchSymbol> = Vec::new();
    for file in &files_raw {
        let byte_length = file.byte_length.unwrap_or(0);
        if byte_length <= 100 || file.language.is_none() {
            continue;
        }
        let file_symbols = ctx.store.get_symbols_by_file(file.id).unwrap_or_default();
        let signature_total: i64 = file_symbols
            .iter()
            .map(|s| s.signature.as_ref().map(|x| x.len() as i64).unwrap_or(0))
            .sum();
        for sym in &file_symbols {
            if matches!(
                sym.kind.as_str(),
                "function" | "class" | "method" | "interface" | "type"
            ) {
                symbols.push(BenchSymbol {
                    name: sym.name.clone(),
                    file_path: file.path.clone(),
                    file_byte_length: byte_length,
                    source_bytes: (sym.byte_end - sym.byte_start).max(0),
                });
            }
        }
        files.push(BenchFile {
            path: file.path.clone(),
            byte_length,
            symbol_count: file_symbols.len() as i64,
            signature_total,
        });
    }
    let estimate = |chars: i64| -> i64 { ((chars as f64) / 4.0).ceil() as i64 };

    let scenario = |name: &str,
                    description: &str,
                    details: Vec<(String, String, i64, i64)>,
                    rand: &mut Lcg,
                    samples_extra: &mut Vec<Vec<f64>>|
     -> Value {
        let _ = rand;
        let queries_n = details.len() as i64;
        let baseline: i64 = details.iter().map(|d| d.2).sum();
        let compact: i64 = details.iter().map(|d| d.3).sum();
        let details_json: Vec<Value> = details
            .iter()
            .map(|(q, f, bl, tm)| {
                json!({
                    "query": q,
                    "file": f,
                    "baseline_tokens": bl,
                    "trace_mcp_tokens": tm,
                    "reduction_pct": reduction_pct(*bl, *tm),
                })
            })
            .collect();
        let _ = samples_extra;
        json!({
            "name": name,
            "description": description,
            "queries": queries_n,
            "baseline_tokens": baseline,
            "trace_mcp_tokens": compact,
            "reduction_pct": reduction_pct(baseline, compact),
            "reduction_stats": stats_json(&[]),
            "details": details_json,
        })
    };

    let build_scenarios = |seed_value: i64| -> Vec<Value> {
        let mut rand = Lcg(seed_value as u64 & 0x7fff_ffff);
        let n = queries as usize;
        let mut scenarios = Vec::new();
        // symbol_lookup
        let sampled = sample_indices(symbols.len(), n, &mut rand);
        let details = sampled
            .iter()
            .map(|i| {
                let s = &symbols[*i];
                let bl = estimate(s.file_byte_length);
                let tm = estimate(if s.source_bytes > 0 {
                    s.source_bytes
                } else {
                    (s.file_byte_length as f64 * 0.08).round() as i64
                });
                (s.name.clone(), s.file_path.clone(), bl, tm)
            })
            .collect();
        scenarios.push(scenario(
            "symbol_lookup",
            "Find symbol by name + read source (baseline: read entire file)",
            details,
            &mut rand,
            &mut Vec::new(),
        ));
        // file_exploration
        let files_with_symbols: Vec<usize> = files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.symbol_count > 0)
            .map(|(i, _)| i)
            .collect();
        let picked = if files_with_symbols.len() <= n {
            files_with_symbols
        } else {
            let mut picked = Vec::new();
            let mut pool = files_with_symbols.clone();
            for _ in 0..n {
                let j = (rand.next() * pool.len() as f64).floor() as usize;
                picked.push(pool.remove(j.min(pool.len().saturating_sub(1))));
            }
            picked
        };
        let details = picked
            .iter()
            .map(|i| {
                let f = &files[*i];
                let bl = estimate(f.byte_length);
                let tm = estimate(if f.signature_total > 0 {
                    f.signature_total
                } else {
                    (f.byte_length as f64 * 0.1).round() as i64
                });
                (f.path.clone(), f.path.clone(), bl, tm)
            })
            .collect();
        scenarios.push(scenario(
            "file_exploration",
            "Understand file structure (baseline: read entire file)",
            details,
            &mut rand,
            &mut Vec::new(),
        ));
        // search
        let sampled = sample_indices(symbols.len(), n, &mut rand);
        let details = sampled
            .iter()
            .map(|i| {
                let s = &symbols[*i];
                let bl = estimate(5 * 20 * 80);
                let tm = (bl as f64 * 0.35).round() as i64;
                (s.name.clone(), s.file_path.clone(), bl, tm)
            })
            .collect();
        scenarios.push(scenario(
            "search",
            "Find code by text query (baseline: grep output with context)",
            details,
            &mut rand,
            &mut Vec::new(),
        ));
        // find_usages / context_bundle / batch_overhead / impact_analysis / call_graph / type_hierarchy / tests_for / task_context
        let names: [(&str, &str); 8] = [
            (
                "find_usages",
                "Find usages of a symbol (baseline: read all referencing files)",
            ),
            (
                "context_bundle",
                "Pull a bundle of symbols (baseline: read every file touched)",
            ),
            (
                "batch_overhead",
                "Batch several lookups (baseline: separate full reads)",
            ),
            (
                "impact_analysis",
                "What breaks if I change X (baseline: read all dependent files)",
            ),
            (
                "call_graph",
                "Trace callers/callees (baseline: read related files)",
            ),
            (
                "type_hierarchy",
                "Understand an interface hierarchy (baseline: read implementors)",
            ),
            (
                "tests_for",
                "Find tests for a symbol (baseline: read test files)",
            ),
            (
                "task_context",
                "Gather task context (baseline: read whole feature surface)",
            ),
        ];
        let base_pool: Vec<usize> = if !symbols.is_empty() {
            sample_indices(symbols.len(), n, &mut rand)
        } else {
            Vec::new()
        };
        for (name, description) in names {
            let mut details = Vec::new();
            for idx in &base_pool {
                let s = &symbols[*idx];
                let mult = match name {
                    "impact_analysis" => 3.0,
                    "task_context" => 4.0,
                    "batch_overhead" => 2.0,
                    _ => 2.0,
                };
                let bl = estimate((s.file_byte_length as f64 * mult).round() as i64);
                let tm = estimate(((s.file_byte_length as f64 * mult) * 0.05).round() as i64);
                details.push((s.name.clone(), s.file_path.clone(), bl, tm));
            }
            scenarios.push(scenario(
                name,
                description,
                details,
                &mut rand,
                &mut Vec::new(),
            ));
        }
        scenarios
    };

    let primary = build_scenarios(seed);
    let samples = 5usize;
    let mut per_scenario: Vec<Vec<f64>> = vec![Vec::new(); primary.len()];
    for i in 0..samples {
        let reroll = build_scenarios(seed + (i as i64) * 1_000_003);
        for (idx, sc) in reroll.iter().enumerate() {
            if let Some(v) = sc.get("reduction_pct").and_then(Value::as_f64) {
                per_scenario[idx].push(v);
            }
        }
    }
    let scenarios: Vec<Value> = primary
        .into_iter()
        .enumerate()
        .map(|(idx, mut sc)| {
            if let Some(obj) = sc.as_object_mut() {
                obj.insert("reduction_stats".into(), stats_json(&per_scenario[idx]));
            }
            sc
        })
        .collect();
    let total_queries: i64 = scenarios
        .iter()
        .map(|s| s.get("queries").and_then(Value::as_i64).unwrap_or(0))
        .sum();
    let total_baseline: i64 = scenarios
        .iter()
        .map(|s| {
            s.get("baseline_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        })
        .sum();
    let total_compact: i64 = scenarios
        .iter()
        .map(|s| {
            s.get("trace_mcp_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        })
        .sum();
    let saved_per_query = if total_queries > 0 {
        (total_baseline - total_compact) as f64 / total_queries as f64
    } else {
        0.0
    };
    let mut cost_saved = Map::new();
    for (model, price) in model_pricing() {
        cost_saved.insert(
            model.to_string(),
            json!(format!("${:.4}", saved_per_query * price)),
        );
    }
    let all_reductions: Vec<f64> = scenarios
        .iter()
        .filter_map(|s| s.get("reduction_pct").and_then(Value::as_f64))
        .collect();
    let project = project_root_of(ctx);
    let result = json!({
        "project": project,
        "index_stats": {
            "files": files.len(),
            "symbols": symbols.len(),
            "frameworks": [],
        },
        "scenarios": scenarios,
        "totals": {
            "total_queries": total_queries,
            "baseline_tokens": total_baseline,
            "trace_mcp_tokens": total_compact,
            "reduction_pct": reduction_pct(total_baseline, total_compact),
            "reduction_stats": stats_json(&all_reductions),
            "estimated_cost_saved_per_query": Value::Object(cost_saved),
        },
        "methodology": format!(
            "SYNTHETIC ESTIMATOR. Baseline = file byte_length from index. trace-mcp side = fixed per-scenario multipliers (NOT real tool calls). Token estimate: chars/4.00 (default heuristic; install gpt-tokenizer for calibration). Samples: {samples}. Seed: {seed}."
        ),
        "accuracy": {
            "kind": "synthetic-estimator",
            "chars_per_token": 4.0,
            "tokenizer_calibrated": false,
            "samples": samples,
            "caveats": [
                "Baseline is computed from file byte_length stored in the index, not a fresh disk read.",
                "trace-mcp side uses fixed per-scenario multipliers, not real tool invocations.",
                "Token counts are estimates; calibrated against cl100k_base when gpt-tokenizer is available.",
                "reduction_pct is a single-run figure; see reduction_stats for cross-sample dispersion.",
            ],
        },
    });
    BenchOutcome { result }
}

fn format_int_with_commas(n: i64) -> String {
    let s = n.to_string();
    let (sign, digits) = match s.strip_prefix('-') {
        Some(rest) => ("-", rest.to_string()),
        None => ("", s),
    };
    let mut out = String::new();
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let reversed: String = out.chars().rev().collect();
    format!("{sign}{reversed}")
}

fn format_benchmark_markdown(result: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push("## trace-mcp Token Efficiency Benchmark".into());
    lines.push(String::new());
    let project = result
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let files = result
        .pointer("/index_stats/files")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let symbols = result
        .pointer("/index_stats/symbols")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    lines.push(format!(
        "Project: {project} ({} files, {} symbols)",
        format_int_with_commas(files),
        format_int_with_commas(symbols)
    ));
    lines.push(String::new());
    let accuracy = result.get("accuracy").cloned().unwrap_or(Value::Null);
    let cpt = accuracy
        .get("chars_per_token")
        .and_then(Value::as_f64)
        .unwrap_or(4.0);
    let calibrated = accuracy
        .get("tokenizer_calibrated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let samples = accuracy.get("samples").and_then(Value::as_i64).unwrap_or(5);
    lines.push(format!(
        "> Synthetic estimator. Tokens via chars/{cpt:.2} {} {samples} samples per scenario.",
        if calibrated {
            "(calibrated)"
        } else {
            "(uncalibrated heuristic)"
        }
    ));
    lines.push(String::new());
    lines.push(
        "| Scenario | Queries | Baseline tokens | trace-mcp tokens | Reduction | ± stddev | p95 |"
            .into(),
    );
    lines.push(
        "|----------|---------|-----------------|------------------|-----------|----------|-----|"
            .into(),
    );
    if let Some(scenarios) = result.get("scenarios").and_then(Value::as_array) {
        for s in scenarios {
            let name = s.get("name").and_then(Value::as_str).unwrap_or("");
            let queries = s.get("queries").and_then(Value::as_i64).unwrap_or(0);
            let bl = s
                .get("baseline_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let tm = s
                .get("trace_mcp_tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let red = s
                .get("reduction_pct")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            let stddev_v = s.pointer("/reduction_stats/stddev").and_then(Value::as_f64);
            let p95_v = s.pointer("/reduction_stats/p95").and_then(Value::as_f64);
            let stddev_part = stddev_v
                .map(|v| format!("±{v:.1}%"))
                .unwrap_or_else(|| "n/a".into());
            let p95_part = p95_v
                .map(|v| format!("{v:.1}%"))
                .unwrap_or_else(|| "n/a".into());
            lines.push(format!(
                "| {name} | {queries} | {} | {} | {red}% | {stddev_part} | {p95_part} |",
                format_int_with_commas(bl),
                format_int_with_commas(tm)
            ));
        }
    }
    let totals = result.get("totals").cloned().unwrap_or(Value::Null);
    let tq = totals
        .get("total_queries")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let tbl = totals
        .get("baseline_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let ttm = totals
        .get("trace_mcp_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let tred = totals
        .get("reduction_pct")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let tot_stddev = totals
        .pointer("/reduction_stats/stddev")
        .and_then(Value::as_f64)
        .map(|v| format!("±{v:.1}%"))
        .unwrap_or_else(|| "n/a".into());
    let tot_p95 = totals
        .pointer("/reduction_stats/p95")
        .and_then(Value::as_f64)
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "n/a".into());
    lines.push(format!(
        "| **Total** | **{tq}** | **{}** | **{}** | **{tred}%** | **{tot_stddev}** | **{tot_p95}** |",
        format_int_with_commas(tbl),
        format_int_with_commas(ttm)
    ));
    lines.push(String::new());
    if let Some(models) = totals
        .get("estimated_cost_saved_per_query")
        .and_then(Value::as_object)
    {
        if !models.is_empty() {
            let parts: Vec<String> = models
                .iter()
                .map(|(m, v)| format!("{} ({m})", v.as_str().unwrap_or("")))
                .collect();
            lines.push(format!("Estimated savings per query: {}", parts.join(", ")));
            lines.push(String::new());
        }
    }
    lines.push("Caveats:".into());
    if let Some(caveats) = accuracy.get("caveats").and_then(Value::as_array) {
        for c in caveats.iter().filter_map(Value::as_str) {
            lines.push(format!("- {c}"));
        }
    }
    lines.join("\n")
}

fn tool_benchmark_project(ctx: &ToolContext, args: &Args) -> Result<Value> {
    let queries = opt_i64(args, "queries")?.unwrap_or(10);
    check_range(queries, "queries", 1, 50)?;
    let seed = opt_i64(args, "seed")?.unwrap_or(42);
    let format = opt_str(args, "format")?.unwrap_or_else(|| "json".into());
    require_enum(&format, &["json", "markdown"], "format")?;
    let outcome = run_benchmark(ctx, queries, seed);
    if format == "markdown" {
        Ok(Value::String(format_benchmark_markdown(&outcome.result)))
    } else {
        Ok(outcome.result)
    }
}
