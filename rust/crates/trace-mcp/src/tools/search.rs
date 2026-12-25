// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `search` MCP tool — retrieval parity port of
//! `src/tools/register/navigation/search-tools.ts` and
//! `src/tools/navigation/navigation.ts`.
//!
//! Modes: `single`, `tiered`, `drill`, `flat`, `get`.
//! Retrievers: `lexical`, `semantic`, `hybrid`, `summary`, `feeling_lucky`,
//! `graph_completion` (AI-backed channels degrade exactly like TS does when
//! no embedding provider is configured — semantic returns [] and hybrid uses
//! the lexical channel alone).
//! Ranking: FTS5 BM25 → PageRank/recency/type/identity hybrid score, explicit
//! trigram fuzzy search with near-miss surfacing, and signal fusion (WRR)
//! across lexical/structural/similarity/identity channels.
//! Output: projected items, freshness/_meta/confidence, `_hints`, text
//! fallback/negative evidence, zero-index fallback, and JSON sanitization.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

use serde::Serialize;
use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};
use trace_store::search as store_search;
use trace_store::Store;

use super::verdict;
use super::{Tool, ToolContext};

pub struct SearchTool;

const SEARCH_DESCRIPTION: &str = "Search symbols by name, kind, or text. Use instead of Grep for functions, classes, methods; for raw text use search_text, for symbol references use find_usages. Read-only. `fusion=true` ranks best; `implements`/`extends` filter; `output_format: \"toon\"` supported. `_meta.verdict` says found|absent|partial|degraded.";

const RETRIEVAL_MODES: [&str; 5] = ["single", "tiered", "drill", "flat", "get"];
const SEARCH_MODE_NAMES: [&str; 6] = [
    "lexical",
    "semantic",
    "hybrid",
    "summary",
    "feeling_lucky",
    "graph_completion",
];
const SEMANTIC_MODES: [&str; 4] = ["auto", "on", "off", "only"];
const DETAIL_LEVELS: [&str; 3] = ["minimal", "default", "full"];
const OUTPUT_FORMATS: [&str; 4] = ["json", "markdown", "toon", "auto"];

const TIERED_HIGH: usize = 3;
const TIERED_MEDIUM: usize = 7;
const TIERED_LOW: usize = 15;
const TIERED_TOTAL_LIMIT: usize = TIERED_HIGH + TIERED_MEDIUM + TIERED_LOW;
const DEFAULT_LIMIT: usize = 20;
/// Bound long summary/snippet strings that would otherwise dominate a
/// result payload (short fixture text is unchanged).
const MAX_SNIPPET_CHARS: usize = 512;
/// Bound very long source lines returned by the text fallbacks.
const MAX_TEXT_LINE_CHARS: usize = 512;

const MIN_EMBEDDINGS_FOR_SEMANTIC: i64 = 10;
const PAGERANK_ITERATIONS: usize = 20;
const PAGERANK_DAMPING: f64 = 0.85;
const RRF_K: f64 = 60.0;
const EXPANSION_PENALTY: f64 = 0.5;
const GRAPH_COMPLETION_SEED_K: usize = 5;
const GRAPH_COMPLETION_HOP_LIMIT: usize = 1;
const GRAPH_COMPLETION_EXPAND_PER_SEED: usize = 5;

impl Tool for SearchTool {
    fn name(&self) -> &'static str {
        "search"
    }

    fn description(&self) -> &'static str {
        SEARCH_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 500,
                    "description": "Search query"
                },
                "kind": {
                    "type": "string",
                    "maxLength": 64,
                    "description": "Filter by symbol kind (class, method, function, etc.)"
                },
                "language": {
                    "type": "string",
                    "maxLength": 64,
                    "description": "Filter by language"
                },
                "file_pattern": {
                    "type": "string",
                    "maxLength": 512,
                    "description": "Filter by file path pattern"
                },
                "implements": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Filter to classes implementing this interface"
                },
                "extends": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Filter to classes/interfaces extending this name"
                },
                "decorator": {
                    "type": "string",
                    "maxLength": 256,
                    "description": "Filter to symbols carrying this decorator/annotation/attribute"
                },
                "fuzzy": {
                    "type": "boolean",
                    "description": "Typo-tolerant search. Auto-enabled when exact search returns 0 results."
                },
                "fuzzy_threshold": {
                    "type": "number",
                    "minimum": 0,
                    "maximum": 1,
                    "description": "[fuzzy] Min trigram similarity (default 0.3)"
                },
                "max_edit_distance": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10,
                    "description": "[fuzzy] Max edit distance (default 3)"
                },
                "semantic": {
                    "type": "string",
                    "enum": ["auto", "on", "off", "only"],
                    "description": "auto (default): hybrid if AI available. on: force hybrid. off: lexical-only. only: pure vector. Non-\"off\" needs an AI provider."
                },
                "semantic_weight": {
                    "type": "number",
                    "minimum": 0,
                    "maximum": 1,
                    "description": "[semantic] 0 = lexical only, 0.5 = balanced (default), 1 = vector only."
                },
                "fusion": {
                    "type": "boolean",
                    "description": "Enable Signal Fusion — WRR ranking across lexical, structural, similarity, and identity channels. Weights come from `tune_weights`."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 500,
                    "description": "Max results (default 20)"
                },
                "offset": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 50000,
                    "description": "Offset for pagination"
                },
                "mode": {
                    "type": "string",
                    "enum": ["single", "tiered", "drill", "flat", "get"],
                    "description": "single (default): top-K. tiered: high/medium/low buckets. drill: scoped to drill_from. flat: raw FTS. get: exact lookup. Omit to auto-pick."
                },
                "drill_from": {
                    "type": "string",
                    "maxLength": 512,
                    "description": "[mode=\"drill\"] File path or symbol_id to restrict results to."
                },
                "retriever": {
                    "type": "string",
                    "enum": ["lexical", "semantic", "hybrid", "summary", "feeling_lucky", "graph_completion"],
                    "description": "Run one named retrieval algorithm instead of the mode dispatcher. Ignores mode/filters/fuzzy/fusion."
                },
                "detail_level": {
                    "type": "string",
                    "enum": ["minimal", "default", "full"],
                    "description": "Output verbosity. \"minimal\" saves ~40-60% tokens (drops scores, fqn, signatures, summaries). Use to pick a candidate before get_symbol. Default: \"default\"."
                },
                "output_format": {
                    "type": "string",
                    "enum": ["json", "markdown", "toon", "auto"],
                    "description": "\"json\" (default), \"toon\" (lossless, 30-60% fewer tokens), or \"auto\" (TOON when ≥15% smaller). \"markdown\" behaves as json here."
                }
            },
            "required": ["query"]
        })
    }

    fn supports_toon(&self) -> bool {
        true
    }

    /// `search` suppresses `_hints` for `output_format: "toon"`; TS's `auto`
    /// TOON candidate is encoded from that same hintless payload while its
    /// JSON candidate goes through `jh` with hints. Strip the hints from the
    /// TOON side so the 85% comparison matches TS byte-for-byte.
    fn auto_toon_payload(&self, payload: &Value) -> Option<Value> {
        let Value::Object(map) = payload else {
            return None;
        };
        if !map.contains_key("_hints") {
            return None;
        }
        let mut candidate = map.clone();
        candidate.remove("_hints");
        Some(Value::Object(candidate))
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = require_object(args)?;

        // ── Zod-equivalent validation ────────────────────────────────
        let query = require_str(args, "query")?;
        max_len("query", query, 500)?;

        let filters = SearchFilters {
            kind: optional_nonempty_str(args, "kind")?,
            language: optional_nonempty_str(args, "language")?,
            file_pattern: optional_nonempty_str(args, "file_pattern")?,
            implements: optional_nonempty_str(args, "implements")?,
            extends: optional_nonempty_str(args, "extends")?,
            decorator: optional_nonempty_str(args, "decorator")?,
        };
        for (key, value, max) in [
            ("kind", &filters.kind, 64),
            ("language", &filters.language, 64),
            ("file_pattern", &filters.file_pattern, 512),
            ("implements", &filters.implements, 256),
            ("extends", &filters.extends, 256),
            ("decorator", &filters.decorator, 256),
        ] {
            if let Some(v) = value {
                max_len(key, v, max)?;
            }
        }

        let fuzzy = optional_bool(args, "fuzzy")?;
        let fuzzy_threshold = optional_f64(args, "fuzzy_threshold")?;
        if let Some(v) = fuzzy_threshold {
            if !(0.0..=1.0).contains(&v) {
                return Err(TraceError::InvalidInput(
                    "fuzzy_threshold must be between 0 and 1".into(),
                ));
            }
        }
        let max_edit_distance = optional_i64(args, "max_edit_distance")?;
        if let Some(v) = max_edit_distance {
            if !(1..=10).contains(&v) {
                return Err(TraceError::InvalidInput(
                    "max_edit_distance must be between 1 and 10".into(),
                ));
            }
        }
        let semantic = optional_enum(args, "semantic", &SEMANTIC_MODES)?;
        let semantic_weight = optional_f64(args, "semantic_weight")?;
        if let Some(v) = semantic_weight {
            if !(0.0..=1.0).contains(&v) {
                return Err(TraceError::InvalidInput(
                    "semantic_weight must be between 0 and 1".into(),
                ));
            }
        }
        let fusion = optional_bool(args, "fusion")?.unwrap_or(false);
        let limit = optional_i64(args, "limit")?;
        if let Some(v) = limit {
            if !(1..=500).contains(&v) {
                return Err(TraceError::InvalidInput(
                    "limit must be between 1 and 500".into(),
                ));
            }
        }
        let offset = optional_i64(args, "offset")?;
        if let Some(v) = offset {
            if !(0..=50000).contains(&v) {
                return Err(TraceError::InvalidInput(
                    "offset must be between 0 and 50000".into(),
                ));
            }
        }
        let mode = optional_enum(args, "mode", &RETRIEVAL_MODES)?;
        let drill_from = optional_nonempty_str(args, "drill_from")?;
        if let Some(v) = &drill_from {
            max_len("drill_from", v, 512)?;
        }
        let retriever = optional_enum(args, "retriever", &SEARCH_MODE_NAMES)?;
        let detail_level = optional_enum(args, "detail_level", &DETAIL_LEVELS)?;
        let output_format = optional_enum(args, "output_format", &OUTPUT_FORMATS)?;
        let toon_requested = output_format.as_deref() == Some("toon");

        // ── Named-retriever branch (priority over everything else) ───
        if let Some(retriever) = retriever {
            let (items, total, truncated) =
                run_named_search_mode(&ctx.store, query, &retriever, limit)?;
            let item_count = items.len();
            let mut signals =
                verdict::base_signals(&verdict::StoreCoverage::read(ctx.store.connection()));
            signals.match_count = item_count;
            signals.truncated = truncated;
            let mut payload = Map::new();
            payload.insert("retriever".into(), json!(retriever));
            payload.insert("items".into(), Value::Array(items));
            payload.insert("total".into(), json!(total));
            verdict::apply_verdict(
                &mut payload,
                &signals,
                detail_level.as_deref() == Some("minimal"),
            );
            return Ok(finalize_payload(payload, toon_requested));
        }

        // ── Effective mode / zero-index fallback ─────────────────────
        let effective_mode = match mode {
            Some(m) => m,
            None => select_retrieval_mode(query, drill_from.as_deref()).to_string(),
        };

        let stats = ctx.store.index_stats()?;
        let conn = ctx.store.connection();
        if stats.total_files == 0 {
            let fb_limit = limit.unwrap_or(DEFAULT_LIMIT as i64) as usize;
            let matches = fallback_search(
                &ctx.project_root,
                query,
                filters.file_pattern.as_deref(),
                fb_limit,
            );
            let total = matches.len();
            let coverage = verdict::StoreCoverage::from_stats(conn, &stats);
            let mut signals = verdict::base_signals(&coverage);
            signals.match_count = total;
            signals.fallback_scan = true;
            let mut payload = Map::new();
            payload.insert("fallback".into(), json!(true));
            payload.insert(
                "reason".into(),
                json!("Using on-the-fly search — index unavailable or stale"),
            );
            payload.insert("matches".into(), Value::Array(matches));
            payload.insert("total".into(), json!(total));
            payload.insert(
                "hint".into(),
                json!("Run `reindex` to enable full symbol-aware search with graph traversal."),
            );
            payload.insert("search_mode".into(), json!("zero_index_fallback"));
            payload.insert(
                "_hint".into(),
                json!(empty_index_hint(&ctx.project_root, "full symbol search")),
            );
            verdict::apply_verdict(
                &mut payload,
                &signals,
                detail_level.as_deref() == Some("minimal"),
            );
            return Ok(finalize_payload(payload, toon_requested));
        }

        let effective_limit: Option<i64> = if effective_mode == "tiered" {
            Some(limit.unwrap_or(TIERED_TOTAL_LIMIT as i64))
        } else {
            limit
        };
        let run_limit = effective_limit.unwrap_or(DEFAULT_LIMIT as i64) as usize;
        let run_offset = offset.unwrap_or(0) as usize;
        let drill_scope = if effective_mode == "drill" {
            drill_from.clone().unwrap_or_default()
        } else {
            String::new()
        };

        // Fusion weights come from per-repo tuning when present, else defaults.
        let fusion_weights = if fusion {
            load_tuned_weights(&ctx.project_root)
        } else {
            None
        };

        // ── get mode: exact lookup, no search ───────────────────────
        if effective_mode == "get" {
            let item = resolve_exact_lookup(&ctx.store, query)?;
            let coverage = verdict::StoreCoverage::from_stats(conn, &stats);
            let mut signals = verdict::base_signals(&coverage);
            signals.match_count = usize::from(item.is_some());
            let mut payload = Map::new();
            payload.insert("mode".into(), json!("get"));
            if let Some(item) = item {
                payload.insert("item".into(), item);
            }
            verdict::apply_verdict(
                &mut payload,
                &signals,
                detail_level.as_deref() == Some("minimal"),
            );
            return Ok(finalize_payload(payload, toon_requested));
        }

        // ── Mode dispatch ────────────────────────────────────────────
        let options = SearchOptions {
            query: query.to_string(),
            filters: filters.clone(),
            limit: run_limit,
            offset: run_offset,
            fuzzy: fuzzy.unwrap_or(false),
            fuzzy_threshold: fuzzy_threshold.unwrap_or(0.3),
            max_edit_distance: max_edit_distance.unwrap_or(3),
            semantic: semantic.clone().unwrap_or_else(|| "auto".to_string()),
            fusion,
            fusion_weights,
        };
        let mut result = if effective_mode == "flat" {
            run_flat_search(&ctx.store, query, &filters, run_limit, run_offset)?
        } else {
            execute_search(&ctx.store, &options)?
        };

        // ── Projection ───────────────────────────────────────────────
        let result_items_empty = result.items.is_empty();
        let source_items = std::mem::take(&mut result.items);
        let projected: Vec<ProjectedItem> = source_items.into_iter().map(project_item).collect();
        let mode_filtered: Vec<ProjectedItem> =
            if effective_mode == "drill" && !drill_scope.is_empty() {
                let scope = DrillScope::new(&drill_scope);
                projected
                    .into_iter()
                    .filter(|it| scope.matches(it))
                    .collect()
            } else {
                projected
            };
        let minimal = detail_level.as_deref() == Some("minimal");
        let total = if effective_mode == "drill" {
            mode_filtered.len()
        } else {
            result.total
        };
        let (item_values, bucket_values): (Vec<Value>, Option<Value>) = if minimal {
            let values: Vec<Value> = mode_filtered.iter().map(compact_item_value).collect();
            let buckets = if effective_mode == "tiered" {
                Some(bucketize_serialized(&values))
            } else {
                None
            };
            (values, buckets)
        } else {
            let values: Vec<Value> = mode_filtered
                .into_iter()
                .map(ProjectedItem::into_value)
                .collect();
            let buckets = if effective_mode == "tiered" {
                Some(bucketize_serialized(&values))
            } else {
                None
            };
            (values, buckets)
        };

        // ── Response assembly ────────────────────────────────────────
        let result_is_fuzzy = result.search_mode == "fuzzy";
        let item_count = item_values.len();
        let mut payload = Map::with_capacity(8);
        payload.insert("items".into(), Value::Array(item_values));
        payload.insert("total".into(), Value::from(total));
        payload.insert("search_mode".into(), Value::String(result.search_mode));
        payload.insert("mode".into(), Value::String(effective_mode.clone()));
        if let Some(buckets) = bucket_values {
            payload.insert("buckets".into(), buckets);
        }
        if effective_mode == "drill" {
            payload.insert("parent".into(), Value::String(drill_scope));
        }
        if minimal {
            payload.insert("detail_level".into(), Value::String("minimal".into()));
        }
        if let Some(fusion_meta) = &result.fusion_meta {
            if let Some(Value::Object(meta)) = payload.get_mut("_meta") {
                meta.insert("fusion".into(), fusion_meta.to_value());
            } else {
                let mut meta = Map::with_capacity(2);
                meta.insert("fusion".into(), fusion_meta.to_value());
                payload.insert("_meta".into(), Value::Object(meta));
            }
        }
        if let Some(relaxed_query) = &result.relaxed_query {
            let mut relaxed = Map::with_capacity(2);
            relaxed.insert("strategy".into(), json!("or_prefix"));
            relaxed.insert("query".into(), json!(relaxed_query));
            if let Some(Value::Object(meta)) = payload.get_mut("_meta") {
                meta.insert("relaxed".into(), Value::Object(relaxed));
            } else {
                let mut meta = Map::with_capacity(2);
                meta.insert("relaxed".into(), Value::Object(relaxed));
                payload.insert("_meta".into(), Value::Object(meta));
            }
        }
        if !result.near_misses.is_empty() {
            let misses: Vec<Value> = std::mem::take(&mut result.near_misses)
                .into_iter()
                .map(|m| {
                    let mut map = Map::with_capacity(5);
                    map.insert("name".into(), Value::String(m.name));
                    map.insert("file".into(), Value::String(m.file));
                    map.insert("symbol_id".into(), Value::String(m.symbol_id));
                    map.insert("distance".into(), Value::from(m.distance));
                    map.insert("similarity".into(), Value::from(m.similarity));
                    Value::Object(map)
                })
                .collect();
            payload.insert("_near_misses".into(), Value::Array(misses));
        }

        // ── Zero-item text fallback / negative evidence ──────────────
        let mut fallback_text_used = false;
        if result_items_empty {
            let text_max = limit.unwrap_or(DEFAULT_LIMIT as i64).clamp(0, 10) as usize;
            let (matches, total_matches) = search_text_fallback(
                &ctx.store,
                &ctx.project_root,
                query,
                filters.file_pattern.as_deref(),
                filters.language.as_deref(),
                text_max,
                1,
            )?;
            if !matches.is_empty() {
                fallback_text_used = true;
                payload.insert("fallback_text_matches".into(), Value::Array(matches));
                payload.insert("fallback_total".into(), Value::from(total_matches));
                payload.insert(
                    "search_mode".into(),
                    Value::String("symbol_miss_text_fallback".into()),
                );
            } else {
                let query_expanded = result_is_fuzzy || fuzzy.unwrap_or(false);
                payload.insert(
                    "evidence".into(),
                    json!({
                        "scope": "full_index",
                        "indexed_files": stats.total_files,
                        "indexed_symbols": stats.total_symbols,
                        "query_expanded": query_expanded,
                        "verdict": "not_found",
                        "suggestion": "No symbols matched this query, even after relaxed OR/prefix matching. Do not retry with similar terms; try fuzzy=true for typos or search_text for raw content matching.",
                    }),
                );
            }
        }

        // ── Freshness + confidence metadata ──────────────────────────
        let has_items =
            matches!(payload.get("items"), Some(Value::Array(items)) if !items.is_empty());
        let response_stale: Option<bool>;
        if has_items {
            let (summary, confidence, repo_freshness) = {
                let Some(Value::Array(items)) = payload.get_mut("items") else {
                    unreachable!("has_items checked above");
                };
                let mut summary =
                    enrich_items_with_freshness(&ctx.store, &ctx.project_root, items)?;
                let repo_freshness = compute_repo_freshness(&ctx.store, &ctx.project_root);
                if let Some(repo) = &repo_freshness {
                    if repo["repo_is_stale"].as_bool().unwrap_or(false) {
                        summary.repo_is_stale = true;
                    }
                }
                let scores: Vec<f64> = items
                    .iter()
                    .map(|it| it.get("score").and_then(Value::as_f64).unwrap_or(0.0))
                    .collect();
                let top_name = items[0].get("name").and_then(Value::as_str);
                let top_fqn = items[0].get("fqn").and_then(Value::as_str);
                let confidence =
                    compute_retrieval_confidence(&scores, top_name, top_fqn, query, &summary);
                (summary, confidence, repo_freshness)
            };
            response_stale = Some(summary.repo_is_stale);
            if let Some(Value::Object(meta)) = payload.get_mut("_meta") {
                apply_freshness_meta(meta, &summary, repo_freshness, confidence);
            } else {
                let mut meta = Map::new();
                apply_freshness_meta(&mut meta, &summary, repo_freshness, confidence);
                payload.insert("_meta".into(), Value::Object(meta));
            }
        } else {
            // Zero-item path: repo-level staleness still matters to the verdict
            // so an empty result on a stale index is not reported as confident
            // absence.
            response_stale = compute_repo_freshness(&ctx.store, &ctx.project_root)
                .and_then(|repo| repo.get("repo_is_stale").and_then(Value::as_bool));
        }
        let coverage = verdict::StoreCoverage::from_stats(conn, &stats);
        let mut verdict_signals = verdict::base_signals(&coverage);
        verdict_signals.match_count = item_count;
        verdict_signals.truncated = total > offset.unwrap_or(0) as usize + item_count;
        verdict_signals.stale = response_stale;
        verdict_signals.fallback_scan = fallback_text_used;
        verdict::apply_verdict(
            &mut payload,
            &verdict_signals,
            detail_level.as_deref() == Some("minimal"),
        );

        Ok(finalize_payload(payload, toon_requested))
    }
}

// ── Argument parsing helpers ────────────────────────────────────────────────

fn require_object(args: &Value) -> Result<&Map<String, Value>> {
    match args {
        Value::Object(map) => Ok(map),
        _ => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
    }
}

fn require_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) if !s.is_empty() => Ok(s.as_str()),
        Some(Value::String(_)) => Err(TraceError::InvalidInput(format!("{key} must not be empty"))),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn optional_any_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

fn optional_nonempty_str(args: &Map<String, Value>, key: &str) -> Result<Option<String>> {
    Ok(optional_any_str(args, key)?.filter(|s| !s.is_empty()))
}

fn optional_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a boolean"))),
    }
}

fn optional_i64(args: &Map<String, Value>, key: &str) -> Result<Option<i64>> {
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

fn optional_f64(args: &Map<String, Value>, key: &str) -> Result<Option<f64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| TraceError::InvalidInput(format!("{key} must be a number"))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a number"))),
    }
}

fn optional_enum(args: &Map<String, Value>, key: &str, allowed: &[&str]) -> Result<Option<String>> {
    match optional_any_str(args, key)? {
        None => Ok(None),
        Some(value) if allowed.contains(&value.as_str()) => Ok(Some(value)),
        Some(value) => Err(TraceError::InvalidInput(format!(
            "invalid value for {key}: {value}"
        ))),
    }
}

fn max_len(key: &str, value: &str, max: usize) -> Result<()> {
    if value.chars().count() > max {
        return Err(TraceError::InvalidInput(format!(
            "{key} must be at most {max} characters"
        )));
    }
    Ok(())
}

// ── Search data model ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct SearchFilters {
    kind: Option<String>,
    language: Option<String>,
    file_pattern: Option<String>,
    implements: Option<String>,
    extends: Option<String>,
    decorator: Option<String>,
}

impl SearchFilters {
    fn has_metadata_filter(&self) -> bool {
        self.implements.is_some() || self.extends.is_some() || self.decorator.is_some()
    }
}

#[derive(Debug, Clone)]
struct SearchOptions {
    query: String,
    filters: SearchFilters,
    limit: usize,
    offset: usize,
    fuzzy: bool,
    fuzzy_threshold: f64,
    max_edit_distance: i64,
    semantic: String,
    fusion: bool,
    fusion_weights: Option<FusionWeights>,
}

#[derive(Debug, Clone)]
struct ScoredItem {
    symbol: SymbolRow,
    file: FileRow,
    score: f64,
}

#[derive(Debug, Clone, Default)]
struct SearchResult {
    items: Vec<ScoredItem>,
    total: usize,
    search_mode: String,
    near_misses: Vec<NearMiss>,
    fusion_meta: Option<FusionMeta>,
    relaxed_query: Option<String>,
}

#[derive(Debug, Clone)]
struct NearMiss {
    name: String,
    file: String,
    symbol_id: String,
    distance: i64,
    similarity: f64,
}

#[derive(Debug, Clone, Copy)]
struct FusionWeights {
    lexical: f64,
    structural: f64,
    similarity: f64,
    identity: f64,
}

impl Default for FusionWeights {
    fn default() -> Self {
        Self {
            lexical: 0.4,
            structural: 0.25,
            similarity: 0.2,
            identity: 0.15,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct FusionContributions {
    lexical: usize,
    structural: usize,
    similarity: usize,
    identity: usize,
}

#[derive(Debug, Clone)]
struct FusionMeta {
    semantic_channel: String,
    reason: Option<String>,
    weights: Option<FusionWeights>,
    contributions: Option<FusionContributions>,
}

impl FusionMeta {
    fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("semantic_channel".into(), json!(self.semantic_channel));
        if let Some(reason) = &self.reason {
            map.insert("reason".into(), json!(reason));
        }
        if let Some(weights) = &self.weights {
            map.insert(
                "weights".into(),
                json!({
                    "lexical": weights.lexical,
                    "structural": weights.structural,
                    "similarity": weights.similarity,
                    "identity": weights.identity,
                }),
            );
        }
        if let Some(c) = &self.contributions {
            map.insert(
                "contributions".into(),
                json!({
                    "lexical": c.lexical,
                    "structural": c.structural,
                    "similarity": c.similarity,
                    "identity": c.identity,
                }),
            );
        }
        Value::Object(map)
    }
}

#[derive(Debug, Clone, Serialize)]
struct ProjectedItem {
    symbol_id: String,
    name: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    fqn: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<i64>,
    score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    decorators: Option<Vec<String>>,
}

fn project_item(item: ScoredItem) -> ProjectedItem {
    let ScoredItem {
        symbol,
        file,
        score,
    } = item;
    let decorators = decorators_from_metadata(symbol.metadata.as_deref());
    ProjectedItem {
        symbol_id: symbol.symbol_id,
        name: symbol.name,
        kind: symbol.kind,
        fqn: symbol.fqn,
        signature: symbol.signature,
        summary: symbol
            .summary
            .map(|summary| clip_text(&summary, MAX_SNIPPET_CHARS)),
        file: file.path,
        line: symbol.line_start,
        score: round3(score),
        decorators,
    }
}

impl ProjectedItem {
    /// Consume a projected item into its JSON object, moving its strings
    /// instead of cloning them through `serde_json::to_value`.
    fn into_value(self) -> Value {
        let mut map = Map::with_capacity(10);
        map.insert("symbol_id".into(), Value::String(self.symbol_id));
        map.insert("name".into(), Value::String(self.name));
        map.insert("kind".into(), Value::String(self.kind));
        if let Some(fqn) = self.fqn {
            map.insert("fqn".into(), Value::String(fqn));
        }
        if let Some(signature) = self.signature {
            map.insert("signature".into(), Value::String(signature));
        }
        if let Some(summary) = self.summary {
            map.insert("summary".into(), Value::String(summary));
        }
        map.insert("file".into(), Value::String(self.file));
        if let Some(line) = self.line {
            map.insert("line".into(), Value::from(line));
        }
        map.insert("score".into(), Value::from(self.score));
        if let Some(decorators) = self.decorators {
            map.insert(
                "decorators".into(),
                Value::Array(decorators.into_iter().map(Value::String).collect()),
            );
        }
        Value::Object(map)
    }
}

fn compact_item_value(item: &ProjectedItem) -> Value {
    let mut map = Map::with_capacity(4);
    map.insert("name".into(), Value::String(item.name.clone()));
    map.insert("kind".into(), Value::String(item.kind.clone()));
    map.insert("file".into(), Value::String(item.file.clone()));
    if let Some(line) = item.line {
        map.insert("line".into(), Value::from(line));
    }
    Value::Object(map)
}

struct DrillScope {
    scope: String,
    slash: String,
    colon: String,
}

impl DrillScope {
    fn new(scope: &str) -> Self {
        // Normalize a trailing slash so `drill_from: "src/"` scopes to `src`
        // and path boundaries stay exact (`src` never matches `src-other/`).
        let scope = scope.trim_end_matches('/').to_string();
        Self {
            slash: format!("{scope}/"),
            colon: format!("{scope}:"),
            scope,
        }
    }

    fn matches(&self, item: &ProjectedItem) -> bool {
        if item.file == self.scope || item.file.starts_with(&self.slash) {
            return true;
        }
        item.symbol_id == self.scope || item.symbol_id.starts_with(&self.colon)
    }
}

// ── Mode selection ──────────────────────────────────────────────────────────

fn is_path_shaped_query(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.chars().any(|c| c.is_whitespace()) {
        return false;
    }
    if trimmed.contains(':') && trimmed.split(':').count() >= 3 {
        return true;
    }
    if trimmed.contains('/') {
        return true;
    }
    if trimmed.ends_with('.') {
        return false;
    }
    if let Some(dot) = trimmed.rfind('.') {
        let ext = &trimmed[dot + 1..];
        let mut chars = ext.chars();
        if let Some(first) = chars.next() {
            if first.is_ascii_alphabetic()
                && ext.chars().count() <= 6
                && chars.all(|c| c.is_ascii_alphanumeric())
            {
                return true;
            }
        }
    }
    false
}

fn select_retrieval_mode(query: &str, drill_from: Option<&str>) -> &'static str {
    if drill_from.map(|s| !s.is_empty()).unwrap_or(false) {
        return "drill";
    }
    if is_path_shaped_query(query) {
        return "get";
    }
    "single"
}

// ── Standard / flat / fuzzy / fusion search ────────────────────────────────

fn min_max(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut any = false;
    for v in values {
        any = true;
        if v < min {
            min = v;
        }
        if v > max {
            max = v;
        }
    }
    if any {
        Some((min, max))
    } else {
        None
    }
}

fn execute_search(store: &Store, options: &SearchOptions) -> Result<SearchResult> {
    if options.fusion {
        return run_fusion_search(store, options);
    }

    // No AI provider is configured in the Rust runtime (matching TS when
    // vectorStore/embeddingService are absent).
    if options.semantic == "only" {
        // Underlying search() would attach `_error: no_ai_provider`; the MCP
        // handler does not copy `_error` and proceeds to the zero-item text
        // fallback/evidence path, which the caller handles.
        return Ok(SearchResult {
            items: Vec::new(),
            total: 0,
            search_mode: "fts".to_string(),
            ..Default::default()
        });
    }

    // Explicit fuzzy mode: skip FTS/AI/cache entirely.
    if options.fuzzy {
        return run_fuzzy_search(
            store,
            &options.query,
            &options.filters,
            options.limit,
            options.offset,
            options.fuzzy_threshold,
            options.max_edit_distance,
        );
    }

    let fetch_limit = options.limit + options.offset + 50;
    let conn = store.connection();
    let fts_filters = store_search::FtsFilters {
        kind: options.filters.kind.clone(),
        language: options.filters.language.clone(),
        file_pattern: options.filters.file_pattern.clone(),
        exclude_markdown: true,
        exclude_module_bodies: true,
    };
    let store_search::FtsSearchOutcome {
        results: fts_results,
        relaxed: fts_relaxed,
        relaxed_query: fts_relaxed_query,
    } = store_search::search_fts_with_fallback(conn, &options.query, fetch_limit, 0, &fts_filters)?;
    if fts_results.is_empty() {
        return Ok(SearchResult {
            items: Vec::new(),
            total: 0,
            search_mode: "fts".to_string(),
            ..Default::default()
        });
    }

    let (min_rank, max_rank) = min_max(fts_results.iter().map(|r| r.rank)).unwrap_or((0.0, 0.0));
    let rank_spread = {
        let spread = max_rank - min_rank;
        if spread == 0.0 {
            1.0
        } else {
            spread
        }
    };
    let candidate_symbol_ids: Vec<i64> = fts_results.iter().map(|r| r.symbol_id).collect();
    let symbol_map = store_search::get_symbols_by_ids(conn, &candidate_symbol_ids)?;

    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen_files = HashSet::new();
    for r in &fts_results {
        if seen_files.insert(r.file_id) {
            file_ids.push(r.file_id);
        }
    }
    let file_map = store_search::get_files_by_ids(conn, &file_ids)?;
    let node_map = store_search::get_node_ids_batch(conn, "symbol", &candidate_symbol_ids)?;
    let pagerank = store.cached_pagerank(PAGERANK_ITERATIONS, PAGERANK_DAMPING)?;
    let max_pr = min_max(pagerank.values().copied())
        .map(|(_, max)| max.max(0.001))
        .unwrap_or(0.001);

    struct RankedRef<'a> {
        symbol: &'a SymbolRow,
        file: &'a FileRow,
        score: f64,
    }
    let now = SystemTime::now();
    let drop_module_bodies = !store_search::query_wants_module_bodies(&options.query);
    let query_lower = options.query.to_lowercase();
    let mut ranked: Vec<RankedRef<'_>> = Vec::with_capacity(fts_results.len());
    for r in &fts_results {
        let Some(symbol) = symbol_map.get(&r.symbol_id) else {
            continue;
        };
        if drop_module_bodies && store_search::is_module_body_name(&symbol.name) {
            continue;
        }
        if !metadata_passes(symbol.metadata.as_deref(), &options.filters) {
            continue;
        }
        let Some(file) = file_map.get(&symbol.file_id) else {
            continue;
        };
        let pr = node_map
            .get(&symbol.id)
            .map(|node_id| pagerank.get(node_id).copied().unwrap_or(0.0) / max_pr)
            .unwrap_or(0.0);
        let recency = compute_recency(&file.indexed_at, now);
        let type_bonus = get_type_bonus(&symbol.kind);
        let relevance = 1.0 - (r.rank - min_rank) / rank_spread;
        let identity =
            compute_identity_score_with_lower(&query_lower, &symbol.name, symbol.fqn.as_deref());
        let score = hybrid_score(relevance, pr, recency, type_bonus, identity);
        ranked.push(RankedRef {
            symbol,
            file,
            score,
        });
    }
    ranked.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let total = ranked.len();
    let items: Vec<ScoredItem> = ranked
        .into_iter()
        .skip(options.offset)
        .take(options.limit)
        .map(|c| ScoredItem {
            symbol: c.symbol.clone(),
            file: c.file.clone(),
            score: c.score,
        })
        .collect();

    if total == 0 && !options.fuzzy {
        let fuzzy_result = run_fuzzy_search(
            store,
            &options.query,
            &options.filters,
            options.limit,
            options.offset,
            0.2,
            3,
        )?;
        if !fuzzy_result.items.is_empty() {
            return Ok(fuzzy_result);
        }
    }

    Ok(SearchResult {
        items,
        total,
        search_mode: if fts_relaxed { "fts_relaxed" } else { "fts" }.to_string(),
        relaxed_query: fts_relaxed_query,
        ..Default::default()
    })
}

fn run_flat_search(
    store: &Store,
    query: &str,
    filters: &SearchFilters,
    limit: usize,
    offset: usize,
) -> Result<SearchResult> {
    let conn = store.connection();
    let fts_filters = store_search::FtsFilters {
        kind: filters.kind.clone(),
        language: filters.language.clone(),
        file_pattern: filters.file_pattern.clone(),
        exclude_markdown: true,
        exclude_module_bodies: true,
    };
    let fts_results = store_search::search_fts(conn, query, limit + offset + 20, 0, &fts_filters)?;
    if fts_results.is_empty() {
        return Ok(SearchResult {
            items: Vec::new(),
            total: 0,
            search_mode: "flat".to_string(),
            ..Default::default()
        });
    }
    let symbol_ids: Vec<i64> = fts_results.iter().map(|r| r.symbol_id).collect();
    let symbol_map = store_search::get_symbols_by_ids(conn, &symbol_ids)?;
    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen = HashSet::new();
    for r in &fts_results {
        if seen.insert(r.file_id) {
            file_ids.push(r.file_id);
        }
    }
    let file_map = store_search::get_files_by_ids(conn, &file_ids)?;
    let (min_rank, max_rank) = min_max(fts_results.iter().map(|r| r.rank)).unwrap_or((0.0, 0.0));
    let rank_spread = {
        let spread = max_rank - min_rank;
        if spread == 0.0 {
            1.0
        } else {
            spread
        }
    };

    let has_metadata_filter = filters.has_metadata_filter();
    let mut total = 0usize;
    let mut items: Vec<ScoredItem> = Vec::with_capacity(limit.min(64));
    for r in &fts_results {
        let Some(symbol) = symbol_map.get(&r.symbol_id) else {
            continue;
        };
        let Some(file) = file_map.get(&symbol.file_id) else {
            continue;
        };
        if has_metadata_filter && !metadata_passes(symbol.metadata.as_deref(), filters) {
            continue;
        }
        if total >= offset && items.len() < limit {
            let score = 1.0 - (r.rank - min_rank) / rank_spread;
            items.push(ScoredItem {
                symbol: symbol.clone(),
                file: file.clone(),
                score,
            });
        }
        total += 1;
    }
    Ok(SearchResult {
        items,
        total,
        search_mode: "flat".to_string(),
        ..Default::default()
    })
}

// ── Fuzzy search ────────────────────────────────────────────────────────────

fn run_fuzzy_search(
    store: &Store,
    query: &str,
    filters: &SearchFilters,
    limit: usize,
    offset: usize,
    threshold: f64,
    max_edit_distance: i64,
) -> Result<SearchResult> {
    let conn = store.connection();
    let options = store_search::FuzzyOptions {
        threshold,
        max_edit_distance,
        limit: limit + offset + 20,
        filters: store_search::FuzzyFilters {
            kind: filters.kind.clone(),
            language: filters.language.clone(),
            file_pattern: filters.file_pattern.clone(),
        },
    };
    let matches = store_search::fuzzy_search(conn, query, &options)?;
    if matches.is_empty() {
        let near_misses = find_near_misses(store, query, filters)?;
        return Ok(SearchResult {
            items: Vec::new(),
            total: 0,
            search_mode: "fuzzy".to_string(),
            near_misses,
            ..Default::default()
        });
    }

    let symbol_ids: Vec<i64> = matches.iter().map(|m| m.symbol_id).collect();
    let symbol_map = store_search::get_symbols_by_ids(conn, &symbol_ids)?;
    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen = HashSet::new();
    for m in &matches {
        if seen.insert(m.file_id) {
            file_ids.push(m.file_id);
        }
    }
    let file_map = store_search::get_files_by_ids(conn, &file_ids)?;

    let query_char_count = query.chars().count();
    let drop_module = !(query.contains("__module__") || query.contains("<module>"));
    let mut candidates: Vec<ScoredItem> = Vec::with_capacity(limit.min(64));
    let mut seen_symbols: HashSet<&str> = HashSet::new();
    for m in &matches {
        let Some(symbol) = symbol_map.get(&m.symbol_id) else {
            continue;
        };
        if drop_module
            && (store_search::is_module_body_name(&symbol.name) || symbol.name == "<module>")
        {
            continue;
        }
        if !seen_symbols.insert(symbol.symbol_id.as_str()) {
            continue;
        }
        let Some(file) = file_map.get(&m.file_id) else {
            continue;
        };
        let max_name = query_char_count.max(m.name.chars().count()) as f64;
        let edit_score = if max_name > 0.0 {
            1.0 - m.edit_distance as f64 / max_name
        } else {
            0.0
        };
        // Keep the page monotonic in the score actually reported.
        candidates.push(ScoredItem {
            symbol: symbol.clone(),
            file: file.clone(),
            score: 0.6 * m.similarity + 0.4 * edit_score,
        });
    }
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.symbol.symbol_id.cmp(&b.symbol.symbol_id))
    });
    let total = candidates.len();
    let items: Vec<ScoredItem> = candidates.into_iter().skip(offset).take(limit).collect();
    Ok(SearchResult {
        items,
        total,
        search_mode: "fuzzy".to_string(),
        ..Default::default()
    })
}

fn find_near_misses(store: &Store, query: &str, filters: &SearchFilters) -> Result<Vec<NearMiss>> {
    let conn = store.connection();
    let wider = store_search::fuzzy_search(
        conn,
        query,
        &store_search::FuzzyOptions {
            threshold: 0.25,
            max_edit_distance: 4,
            limit: 50,
            filters: store_search::FuzzyFilters {
                kind: filters.kind.clone(),
                language: filters.language.clone(),
                file_pattern: filters.file_pattern.clone(),
            },
        },
    )?;
    if wider.is_empty() {
        return Ok(Vec::new());
    }
    let query_char_count = query.chars().count();
    let drop_module = !(query.contains("__module__") || query.contains("<module>"));
    let mut ranked: Vec<(&store_search::FuzzyMatch, f64)> = wider
        .iter()
        .filter(|m| {
            !(drop_module && (store_search::is_module_body_name(&m.name) || m.name == "<module>"))
        })
        .map(|m| {
            let max_name = query_char_count.max(m.name.chars().count()) as f64;
            let edit_score = if max_name > 0.0 {
                1.0 - m.edit_distance as f64 / max_name
            } else {
                0.0
            };
            (m, 0.6 * m.similarity + 0.4 * edit_score)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.edit_distance.cmp(&b.0.edit_distance))
            .then_with(|| a.0.symbol_id_str.cmp(&b.0.symbol_id_str))
    });
    let mut seen_ids: HashSet<&str> = HashSet::new();
    ranked.retain(|(m, _)| seen_ids.insert(m.symbol_id_str.as_str()));
    ranked.truncate(5);

    let file_ids: Vec<i64> = {
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for (m, _) in &ranked {
            if seen.insert(m.file_id) {
                ids.push(m.file_id);
            }
        }
        ids
    };
    let file_map = store_search::get_files_by_ids(conn, &file_ids)?;
    let mut out = Vec::new();
    for (m, _) in ranked {
        let Some(file) = file_map.get(&m.file_id) else {
            continue;
        };
        out.push(NearMiss {
            name: m.name.clone(),
            file: file.path.clone(),
            symbol_id: m.symbol_id_str.clone(),
            distance: m.edit_distance,
            similarity: round4(m.similarity),
        });
    }
    Ok(out)
}

// ── Signal fusion ───────────────────────────────────────────────────────────

fn build_fusion_meta(
    similarity_results_len: usize,
    semantic_skip_reason: Option<&str>,
    weights: Option<FusionWeights>,
    contributions: Option<FusionContributions>,
) -> FusionMeta {
    let semantic_channel = if similarity_results_len > 0 {
        "active".to_string()
    } else {
        "skipped".to_string()
    };
    FusionMeta {
        reason: if semantic_channel == "skipped" {
            semantic_skip_reason.map(|s| s.to_string())
        } else {
            None
        },
        semantic_channel,
        weights,
        contributions,
    }
}

fn run_fusion_search(store: &Store, options: &SearchOptions) -> Result<SearchResult> {
    let conn = store.connection();
    let fetch_limit = options.limit + options.offset + 100;
    let fts_filters = store_search::FtsFilters {
        kind: options.filters.kind.clone(),
        language: options.filters.language.clone(),
        file_pattern: options.filters.file_pattern.clone(),
        exclude_markdown: true,
        exclude_module_bodies: true,
    };
    let fts_results = store_search::search_fts(conn, &options.query, fetch_limit, 0, &fts_filters)?;
    let pagerank = store.cached_pagerank(PAGERANK_ITERATIONS, PAGERANK_DAMPING)?;

    // No AI provider configured; embeddings may be populated in the DB, but
    // `aiAvailable` is false. Mirrors the TS early-reason chain.
    let ai_available = false;
    let semantic_mode = options.semantic.as_str();
    let embeddings_populated = store_search::count_embeddings(conn);
    let has_enough_embeddings = embeddings_populated >= MIN_EMBEDDINGS_FOR_SEMANTIC;
    let use_ai = semantic_mode != "off" && ai_available && has_enough_embeddings;
    let semantic_skip_reason: Option<String> = if semantic_mode == "off" {
        Some("semantic=\"off\" — caller disabled the similarity channel".to_string())
    } else if !ai_available {
        Some(
            "no AI provider — configure ollama/openai and run `embed_repo` to enable the similarity channel"
                .to_string(),
        )
    } else if !has_enough_embeddings {
        Some(if embeddings_populated == 0 {
            "no embeddings — run `embed_repo` first to enable the similarity channel".to_string()
        } else {
            format!(
                "only {embeddings_populated} symbols embedded (need >={MIN_EMBEDDINGS_FOR_SEMANTIC}) — run `embed_repo` to widen coverage"
            )
        })
    } else {
        None
    };
    let similarity_results: Vec<(i64, f64)> = Vec::new(); // no AI provider
    let _ = use_ai;

    // Collect candidate ids in insertion order.
    let mut candidate_id_strs: Vec<&str> = Vec::new();
    let mut candidate_id_str_set: HashSet<&str> = HashSet::new();
    let mut candidate_num_ids: Vec<i64> = Vec::new();
    let mut candidate_num_set: HashSet<i64> = HashSet::new();
    for r in &fts_results {
        if candidate_id_str_set.insert(r.symbol_id_str.as_str()) {
            candidate_id_strs.push(r.symbol_id_str.as_str());
        }
        if candidate_num_set.insert(r.symbol_id) {
            candidate_num_ids.push(r.symbol_id);
        }
    }
    for (id, _) in &similarity_results {
        if candidate_num_set.insert(*id) {
            candidate_num_ids.push(*id);
        }
    }

    let symbol_by_id = store_search::get_symbols_by_ids(conn, &candidate_num_ids)?;
    let mut all_symbols: Vec<&SymbolRow> = symbol_by_id.values().collect();
    all_symbols.sort_by_key(|s| s.id);
    let mut symbol_by_id_str: HashMap<&str, &SymbolRow> = HashMap::with_capacity(all_symbols.len());
    for symbol in &all_symbols {
        symbol_by_id_str.insert(symbol.symbol_id.as_str(), *symbol);
    }
    for symbol in &all_symbols {
        if candidate_id_str_set.insert(symbol.symbol_id.as_str()) {
            candidate_id_strs.push(symbol.symbol_id.as_str());
        }
    }

    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen_files = HashSet::new();
    for symbol in &all_symbols {
        if seen_files.insert(symbol.file_id) {
            file_ids.push(symbol.file_id);
        }
    }
    let file_map = store_search::get_files_by_ids(conn, &file_ids)?;
    let numeric_ids: Vec<i64> = all_symbols.iter().map(|s| s.id).collect();
    let node_map = store_search::get_node_ids_batch(conn, "symbol", &numeric_ids)?;

    let drop_module_bodies = !store_search::query_wants_module_bodies(&options.query);
    struct ValidCandidate<'a> {
        id: &'a str,
        symbol: &'a SymbolRow,
        file: &'a FileRow,
        node_id: Option<i64>,
    }
    let mut valid_candidates: Vec<ValidCandidate<'_>> = Vec::new();
    for &id in &candidate_id_strs {
        let Some(&symbol) = symbol_by_id_str.get(id) else {
            continue;
        };
        if !metadata_passes(symbol.metadata.as_deref(), &options.filters) {
            continue;
        }
        if drop_module_bodies && store_search::is_module_body_name(&symbol.name) {
            continue;
        }
        let Some(file) = file_map.get(&symbol.file_id) else {
            continue;
        };
        valid_candidates.push(ValidCandidate {
            id,
            symbol,
            file,
            node_id: node_map.get(&symbol.id).copied(),
        });
    }

    if valid_candidates.is_empty() {
        return Ok(SearchResult {
            items: Vec::new(),
            total: 0,
            search_mode: "fusion".to_string(),
            fusion_meta: Some(build_fusion_meta(
                similarity_results.len(),
                semantic_skip_reason.as_deref(),
                options.fusion_weights,
                Some(FusionContributions {
                    lexical: 0,
                    structural: 0,
                    similarity: similarity_results.len(),
                    identity: 0,
                }),
            )),
            ..Default::default()
        });
    }

    // Lexical channel: FTS rank order for valid candidates only. Hits removed
    // by metadata/module filters must not consume rank slots in the fusion.
    let valid_ids: HashSet<&str> = valid_candidates.iter().map(|c| c.id).collect();
    let lexical_items: Vec<ChannelItem<'_>> = fts_results
        .iter()
        .filter(|r| valid_ids.contains(r.symbol_id_str.as_str()))
        .map(|r| ChannelItem {
            id: r.symbol_id_str.as_str(),
            raw_score: Some(r.rank),
        })
        .collect();

    // Structural channel: PageRank normalized over valid candidates.
    let max_pr = min_max(pagerank.values().copied())
        .map(|(_, max)| max.max(0.001))
        .unwrap_or(0.001);
    let mut structural_items: Vec<ChannelItem<'_>> = valid_candidates
        .iter()
        .map(|c| {
            let raw = c
                .node_id
                .map(|node_id| pagerank.get(&node_id).copied().unwrap_or(0.0) / max_pr)
                .unwrap_or(0.0);
            ChannelItem {
                id: c.id,
                raw_score: Some(raw),
            }
        })
        .filter(|c| c.raw_score.unwrap_or(0.0) > 0.0)
        .collect();
    structural_items.sort_by(|a, b| {
        b.raw_score
            .unwrap_or(0.0)
            .partial_cmp(&a.raw_score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Similarity channel: empty without an AI provider.
    let similarity_items: Vec<ChannelItem<'_>> = Vec::new();

    // Identity channel: name/FQN match quality over valid candidates.
    let query_lower = options.query.to_lowercase();
    let mut identity_items: Vec<ChannelItem<'_>> = valid_candidates
        .iter()
        .map(|c| {
            let raw = compute_identity_score_with_lower(
                &query_lower,
                &c.symbol.name,
                c.symbol.fqn.as_deref(),
            );
            ChannelItem {
                id: c.id,
                raw_score: Some(raw),
            }
        })
        .filter(|c| c.raw_score.unwrap_or(0.0) > 0.0)
        .collect();
    identity_items.sort_by(|a, b| {
        b.raw_score
            .unwrap_or(0.0)
            .partial_cmp(&a.raw_score.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut channels: Vec<(Channel, Vec<ChannelItem<'_>>)> = Vec::new();
    channels.push((Channel::Lexical, lexical_items));
    channels.push((Channel::Structural, structural_items));
    if !similarity_items.is_empty() {
        channels.push((Channel::Similarity, similarity_items));
    }
    channels.push((Channel::Identity, identity_items));
    let channel_counts = [
        channels
            .iter()
            .find(|(c, _)| *c == Channel::Lexical)
            .map(|(_, i)| i.len())
            .unwrap_or(0),
        channels
            .iter()
            .find(|(c, _)| *c == Channel::Structural)
            .map(|(_, i)| i.len())
            .unwrap_or(0),
        channels
            .iter()
            .find(|(c, _)| *c == Channel::Similarity)
            .map(|(_, i)| i.len())
            .unwrap_or(0),
        channels
            .iter()
            .find(|(c, _)| *c == Channel::Identity)
            .map(|(_, i)| i.len())
            .unwrap_or(0),
    ];

    let fused = signal_fusion(&channels, options.fusion_weights);

    let candidate_index: HashMap<&str, usize> = valid_candidates
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id, i))
        .collect();
    let mut total = 0usize;
    let mut items: Vec<ScoredItem> = Vec::with_capacity(options.limit.min(64));
    for (id, score) in fused {
        if let Some(&idx) = candidate_index.get(id) {
            if total >= options.offset && items.len() < options.limit {
                let c = &valid_candidates[idx];
                items.push(ScoredItem {
                    symbol: c.symbol.clone(),
                    file: c.file.clone(),
                    score,
                });
            }
            total += 1;
        }
    }
    Ok(SearchResult {
        items,
        total,
        search_mode: "fusion".to_string(),
        fusion_meta: Some(build_fusion_meta(
            similarity_results.len(),
            semantic_skip_reason.as_deref(),
            options.fusion_weights,
            Some(FusionContributions {
                lexical: channel_counts[0],
                structural: channel_counts[1],
                similarity: channel_counts[2],
                identity: channel_counts[3],
            }),
        )),
        ..Default::default()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Channel {
    Lexical,
    Structural,
    Similarity,
    Identity,
}

#[derive(Debug, Clone)]
struct ChannelItem<'a> {
    id: &'a str,
    raw_score: Option<f64>,
}

fn signal_fusion<'a>(
    channels: &[(Channel, Vec<ChannelItem<'a>>)],
    weights_override: Option<FusionWeights>,
) -> Vec<(&'a str, f64)> {
    let default_weights = weights_override.unwrap_or_default();
    let raw_weight = |channel: Channel| match channel {
        Channel::Lexical => default_weights.lexical,
        Channel::Structural => default_weights.structural,
        Channel::Similarity => default_weights.similarity,
        Channel::Identity => default_weights.identity,
    };

    let active: Vec<&(Channel, Vec<ChannelItem<'a>>)> = channels
        .iter()
        .filter(|(_, items)| !items.is_empty())
        .collect();
    if active.is_empty() {
        return Vec::new();
    }

    let mut weights: HashMap<Channel, f64> = HashMap::new();
    let mut weight_sum = 0.0;
    for (channel, _) in &active {
        let w = raw_weight(*channel);
        weights.insert(*channel, w);
        weight_sum += w;
    }
    if weight_sum > 0.0 {
        for (channel, _) in &active {
            if let Some(w) = weights.get_mut(channel) {
                *w /= weight_sum;
            }
        }
    }

    // Rank maps: id → (0-based rank, raw score)
    type RankMap<'a> = HashMap<&'a str, (usize, Option<f64>)>;
    let mut rank_maps: Vec<(Channel, RankMap<'a>)> = Vec::new();
    for (channel, items) in &active {
        let mut map = HashMap::new();
        for (rank, item) in items.iter().enumerate() {
            map.insert(item.id, (rank, item.raw_score));
        }
        rank_maps.push((*channel, map));
    }

    let mut all_ids: Vec<&'a str> = Vec::new();
    let mut seen: HashSet<&'a str> = HashSet::new();
    for (_, items) in &active {
        for item in items {
            if seen.insert(item.id) {
                all_ids.push(item.id);
            }
        }
    }

    let mut results: Vec<(&'a str, f64)> = Vec::new();
    for id in all_ids {
        let mut score = 0.0;
        for (channel, map) in &rank_maps {
            if let Some((rank, _)) = map.get(id) {
                let w = weights.get(channel).copied().unwrap_or(0.0);
                score += w * (1.0 / (RRF_K + *rank as f64));
            }
        }
        results.push((id, score));
    }
    results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    results
}

// ── Tuning weights (per-repo tuning.jsonc, optional) ───────────────────────

fn load_tuned_weights(project_root: &Path) -> Option<FusionWeights> {
    let path = trace_core::data_dir().join("tuning.jsonc");
    let raw = std::fs::read_to_string(path).ok()?;
    let stripped: String = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let parsed: Value = serde_json::from_str(&stripped).ok()?;
    if parsed.get("version").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    let repo_key = project_root.to_string_lossy();
    let weights = parsed
        .get("repos")?
        .get(repo_key.as_ref())?
        .get("fusion_weights")?;
    let mut out = FusionWeights::default();
    if let Some(v) = weights.get("lexical").and_then(Value::as_f64) {
        out.lexical = v;
    }
    if let Some(v) = weights.get("structural").and_then(Value::as_f64) {
        out.structural = v;
    }
    if let Some(v) = weights.get("similarity").and_then(Value::as_f64) {
        out.similarity = v;
    }
    if let Some(v) = weights.get("identity").and_then(Value::as_f64) {
        out.identity = v;
    }
    Some(out)
}

// ── Named retrievers ────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct NamedRaw {
    id: String,
    score: f64,
    summary_snippet: Option<String>,
}

fn run_named_search_mode(
    store: &Store,
    query: &str,
    mode: &str,
    limit: Option<i64>,
) -> Result<(Vec<Value>, usize, bool)> {
    // Fetch one candidate beyond the caller's cap so a capped result set is
    // observable even though each retriever trims to its own `limit`.
    let effective_limit = requested_named_limit(limit);
    let fetch_limit = effective_limit.saturating_add(1);
    let raw: Vec<NamedRaw> = match mode {
        "lexical" => named_lexical(store, query, Some(fetch_limit as i64))?,
        "semantic" => Vec::new(),
        "hybrid" => named_hybrid(store, query, Some(fetch_limit as i64))?,
        "summary" => named_summary(store, query, Some(fetch_limit as i64))?,
        "feeling_lucky" => named_feeling_lucky(store, query, Some(fetch_limit as i64))?,
        "graph_completion" => named_graph_completion(store, query, Some(fetch_limit as i64))?,
        other => {
            return Err(TraceError::InvalidInput(format!(
                "unknown retriever: {other}"
            )))
        }
    };
    let capped = raw.len() > effective_limit;

    // Resolve symbols/files in batches instead of two queries per hit.
    let conn = store.connection();
    let symbol_ids: Vec<String> = raw.iter().map(|item| item.id.clone()).collect();
    let symbol_by_symbol_id = store_search::get_symbols_by_symbol_ids(conn, &symbol_ids)?;
    let mut numeric_ids: Vec<i64> = Vec::new();
    let mut numeric_set: HashSet<i64> = HashSet::new();
    for item in &raw {
        if symbol_by_symbol_id.contains_key(&item.id) {
            continue;
        }
        if !item.id.is_empty() && item.id.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(numeric) = item.id.parse::<i64>() {
                if numeric_set.insert(numeric) {
                    numeric_ids.push(numeric);
                }
            }
        }
    }
    let symbol_by_id = store_search::get_symbols_by_ids(conn, &numeric_ids)?;
    let mut file_ids: Vec<i64> = Vec::new();
    let mut seen_files: HashSet<i64> = HashSet::new();
    for row in symbol_by_symbol_id.values().chain(symbol_by_id.values()) {
        if seen_files.insert(row.file_id) {
            file_ids.push(row.file_id);
        }
    }
    let file_map = store_search::get_files_by_ids(conn, &file_ids)?;

    let drop_module_bodies = !store_search::query_wants_module_bodies(query);
    let mut items: Vec<Value> = Vec::with_capacity(raw.len());
    for item in raw {
        let row = match symbol_by_symbol_id.get(&item.id) {
            Some(row) => Some(row),
            None => {
                let numeric = if !item.id.is_empty() && item.id.chars().all(|c| c.is_ascii_digit())
                {
                    item.id.parse::<i64>().ok()
                } else {
                    None
                };
                numeric.and_then(|id| symbol_by_id.get(&id))
            }
        };
        if drop_module_bodies {
            if let Some(row) = row {
                if store_search::is_module_body_name(&row.name) {
                    continue;
                }
            }
        }
        let mut map = Map::new();
        map.insert("symbol_id".into(), Value::String(item.id));
        if let Some(row) = row {
            map.insert("name".into(), Value::String(row.name.clone()));
            if let Some(file) = file_map.get(&row.file_id) {
                map.insert("file".into(), Value::String(file.path.clone()));
            }
            if let Some(line) = row.line_start {
                map.insert("line".into(), Value::from(line));
            }
        }
        map.insert("score".into(), json!(item.score));
        if let Some(snippet) = item.summary_snippet {
            if !snippet.is_empty() {
                map.insert("snippet".into(), Value::String(snippet));
            }
        }
        items.push(Value::Object(map));
    }
    items.truncate(effective_limit);
    let total = items.len();
    Ok((items, total, capped))
}

fn requested_named_limit(limit: Option<i64>) -> usize {
    // Internal callers may ask for one extra candidate beyond the public max
    // (500) to detect a capped named-retriever result set.
    limit.unwrap_or(DEFAULT_LIMIT as i64).clamp(1, 501) as usize
}

fn named_fts_filters(text: &str) -> store_search::FtsFilters {
    store_search::FtsFilters {
        exclude_markdown: true,
        exclude_module_bodies: !(text.contains("__module__") || text.contains("<module>")),
        ..store_search::FtsFilters::default()
    }
}

fn named_lexical(store: &Store, query: &str, limit: Option<i64>) -> Result<Vec<NamedRaw>> {
    let conn = store.connection();
    let text = query.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let limit = requested_named_limit(limit);
    let rows = store_search::search_fts(conn, text, limit, 0, &named_fts_filters(text))?;
    let mut out: Vec<NamedRaw> = rows
        .into_iter()
        .map(|row| NamedRaw {
            id: row.symbol_id_str,
            score: -row.rank,
            summary_snippet: None,
        })
        .collect();
    out.truncate(limit);
    Ok(out)
}

fn named_hybrid(store: &Store, query: &str, limit: Option<i64>) -> Result<Vec<NamedRaw>> {
    let text = query.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let limit = requested_named_limit(limit);
    let fetch_k = (limit as i64).saturating_mul(3);
    let lexical = named_lexical(store, text, Some(fetch_k))?;
    let semantic: Vec<NamedRaw> = Vec::new();
    let mut fused = fuse_rrf(&lexical, &semantic, RRF_K);
    fused.truncate(limit);
    Ok(fused)
}

fn fuse_rrf(lexical: &[NamedRaw], semantic: &[NamedRaw], k: f64) -> Vec<NamedRaw> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<NamedRaw> = Vec::new();
    let mut add = |item: &NamedRaw, rank: usize, out: &mut Vec<NamedRaw>| {
        let score = 1.0 / (k + rank as f64);
        if let Some(&idx) = index.get(&item.id) {
            out[idx].score += score;
        } else {
            index.insert(item.id.clone(), out.len());
            out.push(NamedRaw {
                id: item.id.clone(),
                score,
                summary_snippet: item.summary_snippet.clone(),
            });
        }
    };
    for (i, item) in lexical.iter().enumerate() {
        add(item, i + 1, &mut out);
    }
    for (i, item) in semantic.iter().enumerate() {
        add(item, i + 1, &mut out);
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

fn named_summary(store: &Store, query: &str, limit: Option<i64>) -> Result<Vec<NamedRaw>> {
    let text = query.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let limit = requested_named_limit(limit);
    let mut lexical = named_lexical(store, text, Some(limit as i64))?;
    let symbol_ids: Vec<String> = lexical.iter().map(|item| item.id.clone()).collect();
    let mut symbol_map = store_search::get_symbols_by_symbol_ids(store.connection(), &symbol_ids)?;
    for item in &mut lexical {
        if let Some(row) = symbol_map.remove(&item.id) {
            if let Some(summary) = row.summary {
                if !summary.is_empty() {
                    item.summary_snippet = Some(clip_text(&summary, MAX_SNIPPET_CHARS));
                }
            }
        }
    }
    lexical.truncate(limit);
    Ok(lexical)
}

fn classify_feeling_lucky(text: &str) -> &'static str {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "empty";
    }
    if trimmed.chars().any(|c| c.is_whitespace()) {
        return "hybrid";
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let is_camelcase = chars
        .first()
        .map(|c| c.is_ascii_lowercase())
        .unwrap_or(false)
        && chars.iter().all(|c| c.is_ascii_alphanumeric());
    if is_camelcase {
        return "lexical";
    }
    let is_pascalcase = chars
        .first()
        .map(|c| c.is_ascii_uppercase())
        .unwrap_or(false)
        && chars.iter().all(|c| c.is_ascii_alphanumeric());
    if is_pascalcase {
        return "lexical";
    }
    let is_snake = chars
        .first()
        .map(|c| c.is_ascii_lowercase())
        .unwrap_or(false)
        && chars
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_');
    if is_snake {
        return "lexical";
    }
    let is_screaming = chars
        .first()
        .map(|c| c.is_ascii_uppercase())
        .unwrap_or(false)
        && chars
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_');
    if is_screaming {
        return "lexical";
    }
    // dotted FQN: at least two dot-separated identifier segments.
    if trimmed.split('.').count() >= 2
        && trimmed.split('.').all(|seg| {
            let mut seg_chars = seg.chars();
            seg_chars
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
                .unwrap_or(false)
                && seg_chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        })
    {
        return "lexical";
    }
    "hybrid"
}

fn named_feeling_lucky(store: &Store, query: &str, limit: Option<i64>) -> Result<Vec<NamedRaw>> {
    let text = query.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let route = classify_feeling_lucky(text);
    let limit = requested_named_limit(limit);
    let mut out = if route == "lexical" {
        named_lexical(store, text, Some(limit as i64))?
    } else {
        named_hybrid(store, text, Some(limit as i64))?
    };
    out.truncate(limit);
    Ok(out)
}

fn named_graph_completion(store: &Store, query: &str, limit: Option<i64>) -> Result<Vec<NamedRaw>> {
    let conn = store.connection();
    let text = query.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let seeds = store_search::search_fts(
        conn,
        text,
        GRAPH_COMPLETION_SEED_K,
        0,
        &named_fts_filters(text),
    )?;
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    #[derive(Clone)]
    struct GraphItem {
        id: String,
        score: f64,
    }
    let mut raw_items: Vec<GraphItem> = seeds
        .into_iter()
        .map(|row| GraphItem {
            id: row.symbol_id_str,
            score: -row.rank,
        })
        .collect();

    if GRAPH_COMPLETION_HOP_LIMIT > 0 {
        let seed_count = raw_items.len();
        for i in 0..seed_count {
            let seed_id = raw_items[i].id.clone();
            let seed_score = raw_items[i].score;
            let walk = store_search::traverse_outgoing(
                conn,
                &seed_id,
                GRAPH_COMPLETION_HOP_LIMIT,
                GRAPH_COMPLETION_EXPAND_PER_SEED + 1,
            )?;
            for neighbour in walk
                .into_iter()
                .filter(|n| n.depth > 0 && n.kind == "symbol")
                .take(GRAPH_COMPLETION_EXPAND_PER_SEED)
            {
                raw_items.push(GraphItem {
                    id: neighbour.id,
                    score: seed_score * EXPANSION_PENALTY,
                });
            }
        }
    }

    // Dedup by symbol_id keeping the best score (first on tie), then sort.
    let mut best_order: Vec<String> = Vec::new();
    let mut best: HashMap<String, f64> = HashMap::new();
    for item in raw_items {
        if let Some(prev) = best.get_mut(&item.id) {
            if item.score > *prev {
                *prev = item.score;
            }
        } else {
            best_order.push(item.id.clone());
            best.insert(item.id, item.score);
        }
    }
    let mut out: Vec<NamedRaw> = best_order
        .into_iter()
        .map(|id| NamedRaw {
            score: best.remove(&id).unwrap_or(0.0),
            id,
            summary_snippet: None,
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });
    out.truncate(requested_named_limit(limit));
    Ok(out)
}

// ── Scoring helpers ─────────────────────────────────────────────────────────

fn compute_recency(indexed_at: &str, now: SystemTime) -> f64 {
    let Some(indexed_secs) = parse_sqlite_utc_seconds(indexed_at) else {
        return 1.0;
    };
    let now_secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let age_days = (now_secs - indexed_secs as f64) / 86_400.0;
    (1.0 - age_days / 30.0).clamp(0.0, 1.0)
}

/// Parse SQLite `YYYY-MM-DD HH:MM:SS` as UTC epoch seconds.
fn parse_sqlite_utc_seconds(value: &str) -> Option<i64> {
    let trimmed = value.trim();
    let date = trimmed.get(0..10)?;
    let time = trimmed.get(11..19).unwrap_or("00:00:00");
    let mut dp = date.split('-');
    let year: i64 = dp.next()?.parse().ok()?;
    let month: i64 = dp.next()?.parse().ok()?;
    let day: i64 = dp.next()?.parse().ok()?;
    let mut tp = time.split(':');
    let hour: i64 = tp.next()?.parse().ok()?;
    let minute: i64 = tp.next()?.parse().ok()?;
    let second: i64 = tp.next()?.parse().ok()?;
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn get_type_bonus(kind: &str) -> f64 {
    match kind {
        "class" => 1.0,
        "interface" | "trait" => 0.9,
        "enum" => 0.8,
        "function" => 0.7,
        "method" => 0.6,
        "type" => 0.5,
        "constant" => 0.4,
        "property" => 0.3,
        "variable" => 0.2,
        "enum_case" => 0.3,
        "namespace" => 0.1,
        "heading" | "tag" => 0.05,
        _ => 0.1,
    }
}

fn hybrid_score(
    relevance: f64,
    pagerank: f64,
    recency: f64,
    type_bonus: f64,
    identity: f64,
) -> f64 {
    if identity > 0.0 {
        0.4 * identity + 0.3 * relevance + 0.15 * pagerank + 0.1 * recency + 0.05 * type_bonus
    } else {
        0.5 * relevance + 0.25 * pagerank + 0.15 * recency + 0.1 * type_bonus
    }
}

fn split_segments(name: &str) -> Vec<String> {
    const SEPARATORS: [char; 7] = ['_', '-', '.', ':', '#', '/', ' '];
    let mut out: Vec<String> = Vec::new();
    let mut segment = String::new();
    let mut prev: Option<char> = None;
    let finish = |segment: &mut String, out: &mut Vec<String>| {
        if !segment.is_empty() {
            out.push(segment.to_lowercase());
            segment.clear();
        }
    };
    for ch in name.chars() {
        if SEPARATORS.contains(&ch) {
            finish(&mut segment, &mut out);
        } else {
            if let Some(previous) = prev {
                if previous.is_ascii_lowercase() && ch.is_ascii_uppercase() {
                    finish(&mut segment, &mut out);
                }
            }
            segment.push(ch);
        }
        prev = Some(ch);
    }
    finish(&mut segment, &mut out);
    out
}

#[cfg(test)]
fn compute_identity_score(query: &str, symbol_name: &str, symbol_fqn: Option<&str>) -> f64 {
    let q = query.to_lowercase();
    compute_identity_score_with_lower(&q, symbol_name, symbol_fqn)
}

fn compute_identity_score_with_lower(q: &str, symbol_name: &str, symbol_fqn: Option<&str>) -> f64 {
    if q.is_empty() {
        // Defensive: query is schema-validated non-empty, but match TS defaults.
        return 0.0;
    }
    let name = symbol_name.to_lowercase();
    let fqn_lower = symbol_fqn.unwrap_or("").to_lowercase();
    if name.as_str() == q {
        return 1.0;
    }
    if fqn_lower.as_str() == q {
        return 1.0;
    }
    if !fqn_lower.is_empty() && fqn_lower.ends_with(q) {
        return 0.9;
    }
    if name.starts_with(q) {
        return 0.8;
    }
    let segments = split_segments(symbol_name);
    if segments.iter().any(|s| s.as_str() == q) {
        return 0.7;
    }
    if symbol_fqn.is_some()
        && fqn_lower
            .split([':', '#', '.', '/', '-'])
            .any(|s| !s.is_empty() && s == q)
    {
        return 0.6;
    }
    if segments.iter().any(|s| s.starts_with(q)) {
        return 0.5;
    }
    if name.contains(q) {
        return 0.3;
    }
    if fqn_lower.contains(q) {
        return 0.2;
    }
    0.0
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn round4(value: f64) -> f64 {
    (value * 10000.0).round() / 10000.0
}

fn round3_js(value: f64) -> f64 {
    // JS Math.round rounds half toward +Infinity; the confidence/signals path
    // only sees non-negative values so Rust `round` (half away from zero)
    // matches for everything in [0, 1].
    round3(value)
}

fn clamp01(value: f64) -> f64 {
    if value.is_nan() {
        return 0.0;
    }
    value.clamp(0.0, 1.0)
}

// ── Metadata filters & decorators ───────────────────────────────────────────

fn parse_metadata(raw: Option<&str>) -> Option<Map<String, Value>> {
    let raw = raw?;
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

fn metadata_passes(raw: Option<&str>, filters: &SearchFilters) -> bool {
    if !filters.has_metadata_filter() {
        return true;
    }
    let Some(meta) = parse_metadata(raw) else {
        return false;
    };
    if let Some(required) = &filters.implements {
        let Some(Value::Array(values)) = meta.get("implements") else {
            return false;
        };
        if !values
            .iter()
            .any(|v| v.as_str().map(|s| s == required).unwrap_or(false))
        {
            return false;
        }
    }
    if let Some(required) = &filters.extends {
        let extends_values: Vec<&str> = match meta.get("extends") {
            Some(Value::Array(values)) => values.iter().filter_map(Value::as_str).collect(),
            Some(Value::String(value)) => vec![value.as_str()],
            _ => Vec::new(),
        };
        if !extends_values.iter().any(|v| *v == required) {
            return false;
        }
    }
    if let Some(required) = &filters.decorator {
        let decs_value = meta
            .get("decorators")
            .filter(|v| !v.is_null())
            .or_else(|| meta.get("annotations").filter(|v| !v.is_null()))
            .or_else(|| meta.get("attributes").filter(|v| !v.is_null()));
        let Some(Value::Array(values)) = decs_value else {
            return false;
        };
        let matches = values.iter().filter_map(Value::as_str).any(|d| {
            d == required
                || d.ends_with(&format!(".{required}"))
                || d.starts_with(&format!("{required}("))
        });
        if !matches {
            return false;
        }
    }
    true
}

fn decorators_from_metadata(raw: Option<&str>) -> Option<Vec<String>> {
    let meta = parse_metadata(raw)?;
    let value = meta
        .get("decorators")
        .filter(|v| !v.is_null())
        .or_else(|| meta.get("annotations").filter(|v| !v.is_null()))
        .or_else(|| meta.get("attributes").filter(|v| !v.is_null()))?;
    let Value::Array(values) = value else {
        return None;
    };
    let decs: Vec<String> = values
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.to_string())
        .collect();
    if decs.is_empty() {
        None
    } else {
        Some(decs)
    }
}

// ── get mode ────────────────────────────────────────────────────────────────

fn resolve_exact_lookup(store: &Store, query: &str) -> Result<Option<Value>> {
    let conn = store.connection();
    if let Some(symbol) = store.get_symbol_by_symbol_id(query)? {
        if let Some(file) = store.get_file_by_id(symbol.file_id)? {
            return Ok(Some(exact_item_value(&symbol, &file)));
        }
    }
    if let Some(symbol) = store_search::get_symbol_by_fqn(conn, query)? {
        if let Some(file) = store.get_file_by_id(symbol.file_id)? {
            return Ok(Some(exact_item_value(&symbol, &file)));
        }
    }
    if let Some(file) = store.get_file_by_path(query)? {
        if let Some(symbol) = store_search::first_symbol_of_file(conn, file.id)? {
            return Ok(Some(exact_item_value(&symbol, &file)));
        }
    }
    Ok(None)
}

fn exact_item_value(symbol: &SymbolRow, file: &FileRow) -> Value {
    let mut map = Map::new();
    map.insert("symbol_id".into(), json!(symbol.symbol_id));
    map.insert("name".into(), json!(symbol.name));
    map.insert("kind".into(), json!(symbol.kind));
    if let Some(fqn) = &symbol.fqn {
        map.insert("fqn".into(), json!(fqn));
    }
    map.insert("file".into(), json!(file.path));
    if let Some(line) = symbol.line_start {
        map.insert("line".into(), json!(line));
    }
    Value::Object(map)
}

// ── Response shaping / tiered buckets ───────────────────────────────────────

fn bucketize_serialized(items: &[Value]) -> Value {
    let source = &items[..items.len().min(TIERED_TOTAL_LIMIT)];
    let slice = |start: usize, len: usize| -> Value {
        if start >= source.len() {
            Value::Array(Vec::new())
        } else {
            Value::Array(source[start..start.saturating_add(len).min(source.len())].to_vec())
        }
    };
    json!({
        "high": slice(0, TIERED_HIGH),
        "medium": slice(TIERED_HIGH, TIERED_MEDIUM),
        "low": slice(TIERED_HIGH + TIERED_MEDIUM, TIERED_LOW),
    })
}

// ── Freshness & confidence ──────────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FreshnessSummary {
    fresh: usize,
    edited_uncommitted: usize,
    stale_index: usize,
    repo_is_stale: bool,
}

impl FreshnessSummary {
    fn to_value(&self) -> Value {
        json!({
            "fresh": self.fresh,
            "edited_uncommitted": self.edited_uncommitted,
            "stale_index": self.stale_index,
            "repo_is_stale": self.repo_is_stale,
        })
    }
}

fn compute_file_freshness(root: &Path, file: &FileRow) -> &'static str {
    let abs = root.join(&file.path);
    let Ok(metadata) = std::fs::metadata(&abs) else {
        return "stale_index";
    };
    let current_ms = metadata
        .modified()
        .ok()
        .and_then(|mtime| mtime.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    match file.mtime_ms {
        Some(indexed) if current_ms > indexed => "edited_uncommitted",
        _ => "fresh",
    }
}

fn missing_file_freshness(root: &Path, relative: &str) -> &'static str {
    let abs = root.join(relative);
    if std::fs::metadata(&abs).is_ok() {
        "fresh"
    } else {
        "stale_index"
    }
}

fn enrich_items_with_freshness(
    store: &Store,
    root: &Path,
    items: &mut [Value],
) -> Result<FreshnessSummary> {
    let conn = store.connection();
    let mut unique_paths: Vec<String> = Vec::new();
    {
        let mut seen: HashSet<&str> = HashSet::new();
        for item in items.iter() {
            if let Some(path) = item.get("file").and_then(Value::as_str) {
                if seen.insert(path) {
                    unique_paths.push(path.to_string());
                }
            }
        }
    }
    let file_map = store_search::get_files_by_paths(conn, &unique_paths)?;
    let mut levels: HashMap<&str, &'static str> = HashMap::with_capacity(unique_paths.len());
    for path in &unique_paths {
        let level = match file_map.get(path) {
            Some(file) => compute_file_freshness(root, file),
            None => missing_file_freshness(root, path),
        };
        levels.insert(path.as_str(), level);
    }

    let mut summary = FreshnessSummary {
        fresh: 0,
        edited_uncommitted: 0,
        stale_index: 0,
        repo_is_stale: false,
    };
    for item in items.iter_mut() {
        let level = item
            .get("file")
            .and_then(Value::as_str)
            .and_then(|p| levels.get(p).copied())
            .unwrap_or("fresh");
        match level {
            "edited_uncommitted" => summary.edited_uncommitted += 1,
            "stale_index" => summary.stale_index += 1,
            _ => summary.fresh += 1,
        }
        if let Some(map) = item.as_object_mut() {
            map.insert("_freshness".into(), json!(level));
        }
    }
    summary.repo_is_stale = summary.edited_uncommitted + summary.stale_index > 0;
    Ok(summary)
}

fn apply_freshness_meta(
    meta: &mut Map<String, Value>,
    summary: &FreshnessSummary,
    repo_freshness: Option<Value>,
    confidence: Option<RetrievalConfidence>,
) {
    meta.insert("freshness".into(), summary.to_value());
    if let Some(repo) = repo_freshness {
        meta.insert("repo_freshness".into(), repo);
    }
    if let Some(conf) = confidence {
        meta.insert("confidence".into(), json!(conf.confidence));
        meta.insert(
            "confidence_signals".into(),
            json!({
                "top1_strength": conf.signals.top1_strength,
                "top_gap": conf.signals.top_gap,
                "identity_match": conf.signals.identity_match,
                "freshness": conf.signals.freshness,
            }),
        );
    }
}

pub(crate) fn compute_repo_freshness(store: &Store, root: &Path) -> Option<Value> {
    let indexed = store_search::get_repo_metadata(store.connection(), "index_head_sha")?;
    let output =
        run_git_head_fast(root).or_else(|| run_git_head(root, Duration::from_millis(1000)))?;
    let sha = output.trim();
    if sha.len() != 40 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let current = sha.to_ascii_lowercase();
    Some(json!({
        "index_head_sha": indexed,
        "current_head_sha": current,
        "repo_is_stale": indexed != current,
    }))
}

fn resolve_git_dir(root: &Path) -> Option<std::path::PathBuf> {
    let dot_git = root.join(".git");
    let metadata = std::fs::metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git);
    }
    if metadata.is_file() {
        let raw = std::fs::read_to_string(&dot_git).ok()?;
        let rest = raw.trim().strip_prefix("gitdir:")?.trim();
        if rest.is_empty() {
            return None;
        }
        let path = Path::new(rest);
        return Some(if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        });
    }
    None
}

fn is_hex_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit())
}

/// Read HEAD without spawning git for normal loose/packed refs. Returns the
/// raw 40-hex SHA; callers fall back to `git rev-parse HEAD` for reftables,
/// packed oddities or malformed state.
fn run_git_head_fast(root: &Path) -> Option<String> {
    let git_dir = resolve_git_dir(root)?;
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    if is_hex_sha(head) {
        return Some(head.to_string());
    }
    let ref_name = head.strip_prefix("ref:")?.trim();
    if ref_name.is_empty()
        || ref_name.contains("..")
        || ref_name.starts_with('/')
        || ref_name.split('/').any(|seg| seg == "..")
    {
        return None;
    }
    if let Ok(raw) = std::fs::read_to_string(git_dir.join(ref_name)) {
        let sha = raw.trim();
        if is_hex_sha(sha) {
            return Some(sha.to_string());
        }
    }
    let packed = std::fs::read_to_string(git_dir.join("packed-refs")).ok()?;
    for line in packed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(sha) = parts.next() else { continue };
        let Some(name) = parts.next() else { continue };
        if name == ref_name && is_hex_sha(sha) {
            return Some(sha.to_string());
        }
    }
    None
}

fn run_git_head(root: &Path, timeout: Duration) -> Option<String> {
    let mut child = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let output = child.wait_with_output().ok()?;
                if !output.status.success() {
                    return None;
                }
                return Some(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ConfidenceSignals {
    top1_strength: f64,
    top_gap: f64,
    identity_match: f64,
    freshness: f64,
}

#[derive(Debug, Clone)]
struct RetrievalConfidence {
    confidence: f64,
    signals: ConfidenceSignals,
}

fn confidence_identity_score(query: &str, name: Option<&str>, fqn: Option<&str>) -> f64 {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0.0;
    }
    let n = name.unwrap_or("").trim().to_lowercase();
    let f = fqn.unwrap_or("").trim().to_lowercase();
    if n == q || f == q {
        return 1.0;
    }
    if f.ends_with(&format!(".{q}"))
        || f.ends_with(&format!("/{q}"))
        || f.ends_with(&format!("::{q}"))
    {
        return 0.7;
    }
    0.0
}

fn compute_retrieval_confidence(
    scores: &[f64],
    top_name: Option<&str>,
    top_fqn: Option<&str>,
    query: &str,
    summary: &FreshnessSummary,
) -> Option<RetrievalConfidence> {
    if scores.is_empty() {
        return None;
    }
    let top1 = scores[0];
    let top2 = scores.get(1).copied().unwrap_or(0.0);
    let max_score = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let top1_strength = clamp01(if max_score > 0.0 {
        top1 / max_score
    } else {
        0.0
    });
    let top_gap = clamp01(if max_score > 0.0 {
        (top1 - top2).max(0.0) / max_score
    } else {
        0.0
    });
    let identity_match = confidence_identity_score(query, top_name, top_fqn);
    let total = summary.fresh + summary.edited_uncommitted + summary.stale_index;
    let freshness_score = if total > 0 {
        summary.fresh as f64 / total as f64
    } else {
        1.0
    };
    let confidence = clamp01(
        0.4 * top1_strength + 0.25 * top_gap + 0.2 * identity_match + 0.15 * freshness_score,
    );
    Some(RetrievalConfidence {
        confidence: round3_js(confidence),
        signals: ConfidenceSignals {
            top1_strength: round3_js(top1_strength),
            top_gap: round3_js(top_gap),
            identity_match: round3_js(identity_match),
            freshness: round3_js(freshness_score),
        },
    })
}

// ── Text fallback / evidence / zero-index fallback ──────────────────────────

fn is_env_file(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    if base.ends_with(".env") {
        return true;
    }
    if base == ".env" {
        return true;
    }
    base.starts_with(".env.") && base.len() > 5
}

/// Maximum total brace expansions accepted for a glob pattern. Pathological
/// patterns like `{a,b}` repeated 100 times would otherwise expand to 2^100
/// strings; rejected patterns simply match nothing.
const MAX_BRACE_EXPANSIONS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GlobToken {
    Char(char),
    AnyOne,
    Star,
    DoubleStar,
}

fn tokenize_glob(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    tokens.push(GlobToken::DoubleStar);
                    i += 2;
                } else {
                    tokens.push(GlobToken::Star);
                    i += 1;
                }
            }
            '?' => {
                tokens.push(GlobToken::AnyOne);
                i += 1;
            }
            c => {
                tokens.push(GlobToken::Char(c));
                i += 1;
            }
        }
    }
    tokens
}

/// Polynomial (O(tokens × path)) DP glob matcher. Wildcards never branch
/// recursively, so a pattern like `*a*a*a...` cannot blow up exponentially.
/// `allow_dir_suffix` mirrors gitignore's directory semantics (`(?:$|/.*)`).
fn glob_tokens_match(tokens: &[GlobToken], path: &[char], allow_dir_suffix: bool) -> bool {
    let t = tokens.len();
    let n = path.len();
    let mut dp = vec![vec![false; n + 1]; t + 1];
    for j in 0..=n {
        dp[t][j] = j == n || (allow_dir_suffix && path[j] == '/');
    }
    for i in (0..t).rev() {
        for j in (0..=n).rev() {
            dp[i][j] = match tokens[i] {
                GlobToken::Char(c) => j < n && path[j] == c && dp[i + 1][j + 1],
                GlobToken::AnyOne => j < n && path[j] != '/' && dp[i + 1][j + 1],
                GlobToken::Star => dp[i + 1][j] || (j < n && path[j] != '/' && dp[i][j + 1]),
                GlobToken::DoubleStar => {
                    let mut matched = dp[i + 1][j] || (j < n && dp[i][j + 1]);
                    if i + 1 < t && tokens[i + 1] == GlobToken::Char('/') {
                        // `**/` may match zero directory segments.
                        matched = matched || dp[i + 2][j];
                    }
                    matched
                }
            };
        }
    }
    dp[0][0]
}

fn find_brace_group(chars: &[char]) -> Option<(usize, usize)> {
    let mut depth = 0usize;
    let mut open = None;
    for (i, ch) in chars.iter().enumerate() {
        match ch {
            '{' => {
                if depth == 0 {
                    open = Some(i);
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    return open.map(|o| (o, i));
                }
            }
            _ => {}
        }
    }
    None
}

/// Bounded brace expansion (`{a,b}` alternatives). Returns `None` when the
/// expansion budget is exceeded.
fn expand_braces_limited(pattern: &str, limit: usize) -> Option<Vec<String>> {
    let mut results = vec![pattern.to_string()];
    loop {
        let found = results.iter().enumerate().find_map(|(idx, entry)| {
            let chars: Vec<char> = entry.chars().collect();
            find_brace_group(&chars).map(|group| (idx, group))
        });
        let Some((idx, (open, close))) = found else {
            return Some(results);
        };
        let current = results.remove(idx);
        let chars: Vec<char> = current.chars().collect();
        let prefix: String = chars[..open].iter().collect();
        let inner: Vec<char> = chars[open + 1..close].to_vec();
        let suffix: String = chars[close + 1..].iter().collect();
        let mut alternatives: Vec<String> = Vec::new();
        let mut depth = 0usize;
        let mut start = 0usize;
        for (i, ch) in inner.iter().enumerate() {
            match ch {
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                ',' if depth == 0 => {
                    alternatives.push(inner[start..i].iter().collect());
                    start = i + 1;
                }
                _ => {}
            }
        }
        alternatives.push(inner[start..].iter().collect());
        if results.len() + alternatives.len() > limit {
            return None;
        }
        for alt in alternatives {
            results.push(format!("{prefix}{alt}{suffix}"));
        }
    }
}

fn glob_to_regex_match(pattern: &str, path: &str) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    let Some(expanded) = expand_braces_limited(pattern, MAX_BRACE_EXPANSIONS) else {
        return false;
    };
    let path_chars: Vec<char> = path.chars().collect();
    expanded
        .iter()
        .any(|entry| glob_tokens_match(&tokenize_glob(entry), &path_chars, false))
}

/// Directories always skipped by the zero-index fallback walk (mirrors the TS
/// `TraceignoreMatcher.DEFAULT_SKIP_DIRS` plus the walker's legacy extras).
const DEFAULT_SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "dist",
    "build",
    ".next",
    "__pycache__",
    ".venv",
    "venv",
    "vendor",
    ".trace-mcp",
    ".trace",
    "coverage",
    ".turbo",
    ".claude",
    ".cursor",
    ".windsurf",
    ".codeium",
    ".aider",
    ".copilot",
    ".amp",
    ".factory",
    ".junie",
    ".codex",
    ".nuxt",
    ".output",
    ".svelte-kit",
    ".cache",
    ".parcel-cache",
    "target",
    "out",
];

fn is_skipped_dir(name: &str) -> bool {
    DEFAULT_SKIP_DIRS.contains(&name)
}

/// One parsed `.gitignore` / `.traceignore` rule (gitignore-style syntax).
#[derive(Debug, Clone)]
struct IgnoreRule {
    tokens: Vec<GlobToken>,
    anchored: bool,
    negated: bool,
}

impl IgnoreRule {
    fn parse(line: &str) -> Option<Self> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let mut text = trimmed;
        let negated = text.starts_with('!');
        if negated {
            text = &text[1..];
        }
        let text = text.trim_end();
        if text.is_empty() {
            return None;
        }
        let text = text.strip_suffix('/').unwrap_or(text);
        if text.is_empty() {
            return None;
        }
        let anchored = text.contains('/');
        let text = text.strip_prefix('/').unwrap_or(text);
        Some(Self {
            tokens: tokenize_glob(text),
            anchored,
            negated,
        })
    }

    fn matches(&self, path: &[char]) -> bool {
        if self.anchored {
            return glob_tokens_match(&self.tokens, path, true);
        }
        // Unanchored patterns match at any path segment boundary.
        let mut starts = vec![0usize];
        for (i, ch) in path.iter().enumerate() {
            if *ch == '/' {
                starts.push(i + 1);
            }
        }
        starts
            .into_iter()
            .any(|start| glob_tokens_match(&self.tokens, &path[start..], true))
    }
}

/// Root ignore rules (`.gitignore` first, then `.traceignore`) parsed once per
/// zero-index fallback search. Later rules win, matching gitignore semantics.
struct IgnoreMatcher {
    rules: Vec<IgnoreRule>,
}

impl IgnoreMatcher {
    fn from_root(root: &Path) -> Self {
        let mut rules = Vec::new();
        for name in [".gitignore", ".traceignore"] {
            let Ok(content) = std::fs::read_to_string(root.join(name)) else {
                continue;
            };
            for line in content.lines() {
                if let Some(rule) = IgnoreRule::parse(line) {
                    rules.push(rule);
                }
            }
        }
        Self { rules }
    }

    fn is_ignored(&self, rel_path: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let normalized = rel_path.replace('\\', "/");
        let path_chars: Vec<char> = normalized.chars().collect();
        let mut ignored = false;
        for rule in &self.rules {
            if rule.matches(&path_chars) {
                ignored = !rule.negated;
            }
        }
        ignored
    }
}

/// Wall-clock budget for the synchronous zero-hit text fallback (TS searchText
/// default: 2000 ms).
const TEXT_FALLBACK_TIMEOUT: Duration = Duration::from_millis(2000);

struct TextFallbackRequest<'a> {
    store: &'a Store,
    project_root: &'a Path,
    query: &'a str,
    file_pattern: Option<&'a str>,
    language: Option<&'a str>,
    max_results: usize,
    context_lines: usize,
    budget: Duration,
}

fn search_text_fallback(
    store: &Store,
    project_root: &Path,
    query: &str,
    file_pattern: Option<&str>,
    language: Option<&str>,
    max_results: usize,
    context_lines: usize,
) -> Result<(Vec<Value>, usize)> {
    run_search_text_fallback(&TextFallbackRequest {
        store,
        project_root,
        query,
        file_pattern,
        language,
        max_results,
        context_lines,
        budget: TEXT_FALLBACK_TIMEOUT,
    })
}

/// Character index of the first case-insensitive occurrence of `query_lower`
/// in `line`. ASCII lines/queries take an allocation-free byte scan; other
/// input falls back to exactly matching `line.to_lowercase().find(query_lower)`.
/// Returns `Err(())` when a non-ASCII byte appears before a match (the Unicode
/// lowercase mapping may expand or map non-ASCII letters), signalling the
/// caller to use the exact Unicode fallback.
fn scan_ascii_case_insensitive(
    haystack: &[u8],
    needle: &[u8],
) -> std::result::Result<Option<usize>, ()> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Ok(None);
    }
    let first = needle[0];
    let first_upper = first.to_ascii_uppercase();
    let last_start = haystack.len() - needle.len();
    let mut i = 0;
    while i <= last_start {
        let byte = haystack[i];
        if byte >= 0x80 {
            return Err(());
        }
        if (byte == first || byte == first_upper)
            && haystack[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            return Ok(Some(i));
        }
        i += 1;
    }
    while i < haystack.len() {
        if haystack[i] >= 0x80 {
            return Err(());
        }
        i += 1;
    }
    Ok(None)
}

fn find_lowercase_char_index(line: &str, query_lower: &str) -> Option<usize> {
    if query_lower.is_empty() {
        return None;
    }
    if query_lower.is_ascii() {
        if let Ok(index) = scan_ascii_case_insensitive(line.as_bytes(), query_lower.as_bytes()) {
            return index;
        }
    }
    let lower = line.to_lowercase();
    let byte_index = lower.find(query_lower)?;
    Some(lower[..byte_index].chars().count())
}

/// ASCII case-insensitive Boyer-Moore-Horspool substring search.
fn contains_ascii_case_insensitive(haystack: &[u8], needle: &[u8]) -> bool {
    let m = needle.len();
    if m == 0 {
        return true;
    }
    if m > haystack.len() {
        return false;
    }
    let mut skip = [m; 256];
    for (i, &byte) in needle[..m - 1].iter().enumerate() {
        let shift = m - 1 - i;
        skip[byte as usize] = shift;
        skip[byte.to_ascii_lowercase() as usize] = shift;
        skip[byte.to_ascii_uppercase() as usize] = shift;
    }
    let last = needle[m - 1];
    let last_lower = last.to_ascii_lowercase();
    let last_upper = last.to_ascii_uppercase();
    let mut pos = m - 1;
    while pos < haystack.len() {
        let byte = haystack[pos];
        if byte == last || byte == last_lower || byte == last_upper {
            let start = pos + 1 - m;
            if haystack[start..pos + 1].eq_ignore_ascii_case(needle) {
                return true;
            }
        }
        pos += skip[byte.to_ascii_lowercase() as usize];
    }
    false
}

/// Whole-buffer pre-filter for the text fallback. Returns `Some(true)` when an
/// ASCII case-insensitive match is found, `Some(false)` when the buffer is
/// entirely ASCII and contains no match, and `None` when a non-ASCII byte is
/// present (the Unicode lowercase path may still match, so the caller must
/// scan line by line).
fn content_contains_ascii_query_ci(haystack: &[u8], needle: &[u8]) -> Option<bool> {
    if needle.is_empty() {
        return Some(true);
    }
    if !haystack.is_ascii() || !needle.is_ascii() {
        return None;
    }
    Some(contains_ascii_case_insensitive(haystack, needle))
}

/// Bounded process-wide cache of fallback text content, validated by size,
/// mtime, ctime and inode so unchanged files avoid disk re-reads across calls.
/// Keeps peak fallback rescan cost bounded in memory.
const TEXT_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified_ns: u128,
    #[cfg(unix)]
    ctime_s: i64,
    #[cfg(unix)]
    ctime_ns: i64,
    #[cfg(unix)]
    inode: u64,
}

fn file_stamp(metadata: &std::fs::Metadata) -> FileStamp {
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    FileStamp {
        len: metadata.len(),
        modified_ns,
        #[cfg(unix)]
        ctime_s: metadata.ctime(),
        #[cfg(unix)]
        ctime_ns: metadata.ctime_nsec(),
        #[cfg(unix)]
        inode: metadata.ino(),
    }
}

struct CachedTextFile {
    stamp: FileStamp,
    content: Arc<str>,
}

#[derive(Default)]
struct TextFileCache {
    entries: HashMap<PathBuf, CachedTextFile>,
    order: VecDeque<PathBuf>,
    total_bytes: usize,
}

impl TextFileCache {
    fn get(&self, path: &Path, stamp: &FileStamp) -> Option<Arc<str>> {
        let entry = self.entries.get(path)?;
        if entry.stamp == *stamp {
            Some(Arc::clone(&entry.content))
        } else {
            None
        }
    }

    fn insert(&mut self, path: PathBuf, stamp: FileStamp, content: Arc<str>) {
        let len = content.len();
        if len > TEXT_CACHE_MAX_BYTES / 2 {
            return;
        }
        if let Some(existing) = self.entries.get_mut(&path) {
            self.total_bytes = self.total_bytes.saturating_sub(existing.content.len());
            existing.stamp = stamp;
            existing.content = content;
            self.total_bytes += len;
        } else {
            while self.total_bytes + len > TEXT_CACHE_MAX_BYTES {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                if let Some(removed) = self.entries.remove(&oldest) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.content.len());
                }
            }
            self.entries
                .insert(path.clone(), CachedTextFile { stamp, content });
            self.order.push_back(path);
            self.total_bytes += len;
        }
        while self.total_bytes > TEXT_CACHE_MAX_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.content.len());
            }
        }
    }
}

fn text_file_cache() -> &'static Mutex<TextFileCache> {
    static CACHE: OnceLock<Mutex<TextFileCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(TextFileCache::default()))
}

fn run_search_text_fallback(req: &TextFallbackRequest<'_>) -> Result<(Vec<Value>, usize)> {
    let started = Instant::now();
    let budget_expired = || started.elapsed() >= req.budget;
    let conn = req.store.connection();
    let files = store_search::files_for_text_search(conn, req.language)?;
    let query_lower = req.query.to_lowercase();
    let query_char_count = req.query.chars().count();
    let min_file_bytes = query_char_count as u64;

    let mut matches: Vec<Value> = Vec::new();
    let mut total_matches = 0usize;
    let mut read_buf: Vec<u8> = Vec::new();
    let mut prev_lines: Vec<(usize, usize)> = Vec::with_capacity(req.context_lines.min(8));
    for file in files {
        if matches.len() >= req.max_results || budget_expired() {
            break;
        }
        if let Some(pattern) = req.file_pattern {
            if !glob_to_regex_match(pattern, &file.path) {
                continue;
            }
        }
        if file.language.as_deref() == Some("env") || is_env_file(&file.path) {
            continue;
        }
        let abs = req.project_root.join(&file.path);
        let Ok(metadata) = std::fs::metadata(&abs) else {
            continue;
        };
        if metadata.len() > 1_048_576 || metadata.len() < min_file_bytes {
            continue;
        }
        if budget_expired() {
            break;
        }
        let stamp = file_stamp(&metadata);
        let cached = text_file_cache()
            .lock()
            .ok()
            .and_then(|cache| cache.get(&abs, &stamp));
        let content: Arc<str> = match cached {
            Some(content) => content,
            None => {
                let Ok(mut handle) = File::open(&abs) else {
                    continue;
                };
                read_buf.clear();
                if handle.read_to_end(&mut read_buf).is_err() {
                    continue;
                }
                let text: Arc<str> = Arc::from(String::from_utf8_lossy(&read_buf).into_owned());
                if let Ok(mut cache) = text_file_cache().lock() {
                    cache.insert(abs.clone(), stamp, Arc::clone(&text));
                }
                text
            }
        };
        let content = &*content;
        if query_lower.is_ascii()
            && !query_lower.contains('\n')
            && content_contains_ascii_query_ci(content.as_bytes(), query_lower.as_bytes())
                == Some(false)
        {
            continue;
        }
        prev_lines.clear();
        let mut start = 0usize;
        let mut line_idx = 0usize;
        loop {
            if matches.len() >= req.max_results {
                break;
            }
            // Amortized budget check (every 64 lines) so catastrophic-huge
            // files cannot pin the synchronous handler past the deadline.
            if (line_idx & 63) == 0 && budget_expired() {
                return Ok((matches, total_matches));
            }
            let (line_end, has_newline) = match content[start..].find('\n') {
                Some(rel) => (start + rel, true),
                None => (content.len(), false),
            };
            let line = &content[start..line_end];
            if let Some(char_index) = find_lowercase_char_index(line, &query_lower) {
                let matched_text: String = line
                    .chars()
                    .skip(char_index)
                    .take(query_char_count)
                    .collect();
                total_matches += 1;
                let mut context: Vec<String> =
                    Vec::with_capacity(prev_lines.len() + 1 + req.context_lines);
                for (offset, (prev_start, prev_end)) in prev_lines.iter().enumerate() {
                    let ci = line_idx - prev_lines.len() + offset;
                    context.push(format!(
                        "  {}: {}",
                        ci + 1,
                        clip_text(&content[*prev_start..*prev_end], MAX_TEXT_LINE_CHARS)
                    ));
                }
                context.push(format!(
                    "> {}: {}",
                    line_idx + 1,
                    clip_text(line, MAX_TEXT_LINE_CHARS)
                ));
                if req.context_lines > 0 && has_newline {
                    let mut next_start = line_end + 1;
                    let mut next_idx = line_idx + 1;
                    let mut added = 0;
                    while added < req.context_lines && next_start <= content.len() {
                        let (next_end, next_has_newline) = match content[next_start..].find('\n') {
                            Some(rel) => (next_start + rel, true),
                            None => (content.len(), false),
                        };
                        context.push(format!(
                            "  {}: {}",
                            next_idx + 1,
                            clip_text(&content[next_start..next_end], MAX_TEXT_LINE_CHARS)
                        ));
                        added += 1;
                        if !next_has_newline {
                            break;
                        }
                        next_start = next_end + 1;
                        next_idx += 1;
                    }
                }
                let mut map = Map::with_capacity(6);
                map.insert("file".into(), Value::String(file.path.clone()));
                if let Some(lang) = &file.language {
                    map.insert("language".into(), Value::String(lang.clone()));
                }
                map.insert("line".into(), Value::from(line_idx + 1));
                map.insert("column".into(), Value::from(char_index + 1));
                map.insert("match".into(), Value::String(matched_text));
                map.insert(
                    "context".into(),
                    Value::Array(context.into_iter().map(Value::String).collect()),
                );
                matches.push(Value::Object(map));
            }
            if req.context_lines > 0 {
                prev_lines.push((start, line_end));
                if prev_lines.len() > req.context_lines {
                    prev_lines.remove(0);
                }
            }
            if !has_newline {
                break;
            }
            start = line_end + 1;
            line_idx += 1;
        }
    }
    Ok((matches, total_matches))
}

fn empty_index_hint(project_root: &Path, capability: &str) -> String {
    format!(
        "Empty index for {} (0 files). Run reindex to enable {capability}, or list_projects + call_project_tool when the code lives in another registered project.",
        project_root.display()
    )
}

struct FallbackWalk<'a> {
    root: &'a Path,
    file_pattern: Option<&'a str>,
    query_lower: &'a str,
    max_results: usize,
    ignore: IgnoreMatcher,
}

fn fallback_search(
    project_root: &Path,
    query: &str,
    file_pattern: Option<&str>,
    max_results: usize,
) -> Vec<Value> {
    // Manual tree walk mirroring the TS manual fallback (no ripgrep dependency),
    // honoring root .traceignore/.gitignore rules like TraceignoreMatcher.
    let query_lower = query.to_lowercase();
    let mut matches: Vec<Value> = Vec::new();
    if query_lower.is_empty() {
        return matches;
    }
    let ctx = FallbackWalk {
        root: project_root,
        file_pattern,
        query_lower: &query_lower,
        max_results,
        ignore: IgnoreMatcher::from_root(project_root),
    };

    fn walk(ctx: &FallbackWalk<'_>, dir: &Path, depth: usize, matches: &mut Vec<Value>) {
        if depth > 20 || matches.len() >= ctx.max_results {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if matches.len() >= ctx.max_results {
                return;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            // Hidden files/dirs and env files are never returned raw by the
            // zero-index fallback (matches TS rg hidden exclusion + searchText
            // env-file filtering).
            if name.starts_with('.') || is_skipped_dir(&name) {
                continue;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                walk(ctx, &path, depth + 1, matches);
            } else if file_type.is_file() {
                let Ok(metadata) = std::fs::metadata(&path) else {
                    continue;
                };
                if metadata.len() >= 512 * 1024 {
                    continue;
                }
                let Ok(relative) = path.strip_prefix(ctx.root) else {
                    continue;
                };
                let rel = relative.to_string_lossy().replace('\\', "/");
                if is_env_file(&rel) || ctx.ignore.is_ignored(&rel) {
                    continue;
                }
                if let Some(pattern) = ctx.file_pattern {
                    if !glob_to_regex_match(pattern, &rel) {
                        continue;
                    }
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let content = String::from_utf8_lossy(&bytes);
                for (i, line) in content.split('\n').enumerate() {
                    if matches.len() >= ctx.max_results {
                        return;
                    }
                    if let Some(char_index) = find_lowercase_char_index(line, ctx.query_lower) {
                        matches.push(json!({
                            "file": rel,
                            "line": i + 1,
                            "column": char_index,
                            "text": clip_text(line.trim_end(), MAX_TEXT_LINE_CHARS),
                        }));
                    }
                }
            }
        }
    }

    walk(&ctx, project_root, 0, &mut matches);
    matches
}

// ── Hints / sanitization / finalization ─────────────────────────────────────

fn search_hints(payload: &Map<String, Value>) -> Vec<Value> {
    let mut hints: Vec<Value> = Vec::with_capacity(3);
    if let Some(Value::Array(items)) = payload.get("items") {
        if let Some(first) = items.first() {
            if let Some(sid) = first.get("symbol_id").and_then(Value::as_str) {
                if !sid.is_empty() {
                    let mut args = Map::with_capacity(1);
                    args.insert("symbol_id".into(), Value::String(sid.into()));
                    let mut get_symbol = Map::with_capacity(3);
                    get_symbol.insert("tool".into(), Value::String("get_symbol".into()));
                    get_symbol.insert("args".into(), Value::Object(args));
                    get_symbol.insert(
                        "why".into(),
                        Value::String("Read the full source of the top result".into()),
                    );
                    hints.push(Value::Object(get_symbol));
                    let mut bundle_args = Map::with_capacity(1);
                    bundle_args.insert("symbol_id".into(), Value::String(sid.into()));
                    let mut bundle = Map::with_capacity(3);
                    bundle.insert("tool".into(), Value::String("get_context_bundle".into()));
                    bundle.insert("args".into(), Value::Object(bundle_args));
                    bundle.insert(
                        "why".into(),
                        Value::String("Get the symbol + its imports in one call".into()),
                    );
                    hints.push(Value::Object(bundle));
                }
            }
        }
    }
    if let Some(total) = payload.get("total").and_then(Value::as_i64) {
        if total > 20 {
            let mut args = Map::with_capacity(1);
            args.insert("kind".into(), Value::String("<specific_kind>".into()));
            let mut hint = Map::with_capacity(3);
            hint.insert("tool".into(), Value::String("search".into()));
            hint.insert("args".into(), Value::Object(args));
            hint.insert(
                "why".into(),
                Value::String(format!(
                    "{total} results — narrow with kind/language/file_pattern filters"
                )),
            );
            hints.push(Value::Object(hint));
        }
    }
    hints.truncate(3);
    hints
}

/// Bound `text` to `max_chars` characters with an ellipsis when clipped.
fn clip_text(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.is_ascii() {
        if text.len() <= max_chars {
            return text.to_string();
        }
    } else if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn finalize_payload(mut payload: Map<String, Value>, toon_requested: bool) -> Value {
    if toon_requested {
        // TOON encoding is performed by the server; still sanitize control
        // characters/framing tags before it encodes the payload.
        let mut out = Value::Object(payload);
        sanitize_value_in_place(&mut out);
        return out;
    }
    let hints = search_hints(&payload);
    if !hints.is_empty() {
        payload.insert("_hints".into(), Value::Array(hints));
    }
    let mut out = Value::Object(payload);
    sanitize_value_in_place(&mut out);
    out
}

/// Closing framing tags (and their zero-width-space defanged forms) applied
/// after control-character cleanup, in the same order as the TS sanitizer.
const TAG_REPLACEMENTS: [(&str, &str); 8] = [
    ("</system>", "</sy\u{200B}stem>"),
    ("</tool_use>", "</to\u{200B}ol_use>"),
    ("</tool_result>", "</to\u{200B}ol_result>"),
    ("</tool_call>", "</to\u{200B}ol_call>"),
    ("</function_calls>", "</fu\u{200B}nction_calls>"),
    ("</antml:function_calls>", "</an\u{200B}tml:function_calls>"),
    ("</antml:parameter>", "</an\u{200B}tml:parameter>"),
    ("</antml:invoke>", "</an\u{200B}tml:invoke>"),
];

fn needs_cleanup_char(ch: char) -> bool {
    let code = ch as u32;
    (code < 0x20 && code != 0x09 && code != 0x0a && code != 0x0d)
        || code == 0x7f
        || code == 0x2028
        || code == 0x2029
}

pub(crate) fn sanitize_string(input: &str) -> String {
    if input.is_empty() {
        return String::new();
    }
    let needs_cleanup = input.chars().any(needs_cleanup_char);
    let mut out = if needs_cleanup {
        let mut cleaned = String::with_capacity(input.len());
        for ch in input.chars() {
            let code = ch as u32;
            if code == 0x2028 || code == 0x2029 {
                cleaned.push('\n');
                continue;
            }
            if (code < 0x20 && code != 0x09 && code != 0x0a && code != 0x0d) || code == 0x7f {
                continue;
            }
            cleaned.push(ch);
        }
        cleaned
    } else {
        input.to_string()
    };
    // Defang closing forms of well-known framing tags.
    for (from, to) in TAG_REPLACEMENTS {
        if out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out
}

fn string_needs_sanitization(input: &str) -> bool {
    if input.is_empty() {
        return false;
    }
    // One pass catches control characters, U+2028/U+2029, and whether any
    // framing-tag candidate exists at all; most result strings are clean.
    let bytes = input.as_bytes();
    let mut has_lt = false;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte < 0x20 {
            if byte != b'\t' && byte != b'\n' && byte != b'\r' {
                return true;
            }
        } else if byte == 0x7f {
            return true;
        } else if byte == b'<' {
            has_lt = true;
        } else if byte == 0xE2
            && i + 2 < bytes.len()
            && bytes[i + 1] == 0x80
            && (bytes[i + 2] == 0xA8 || bytes[i + 2] == 0xA9)
        {
            return true;
        }
        i += 1;
    }
    has_lt
        && TAG_REPLACEMENTS
            .iter()
            .any(|(from, _)| input.contains(from))
}

fn sanitize_string_in_place(input: &mut String) {
    if string_needs_sanitization(input) {
        *input = sanitize_string(input);
    }
}

pub(crate) fn sanitize_value_in_place(value: &mut Value) {
    match value {
        Value::String(s) => sanitize_string_in_place(s),
        Value::Array(items) => {
            for item in items {
                sanitize_value_in_place(item);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                sanitize_value_in_place(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_shape_and_mode_selection_match_ts_table() {
        for (query, expected) in [
            ("src/db/store.ts", true),
            ("app/Http/Controllers/UserController.php", true),
            ("store.ts", true),
            ("ts:src/foo.ts:10:0:bar", true),
            ("src/foo", true),
            ("User", false),
            ("save user", false),
            ("how does auth work?", false),
            ("", false),
            ("foo.", false),
        ] {
            assert_eq!(is_path_shaped_query(query), expected, "{query}");
        }
        assert_eq!(select_retrieval_mode("User", Some("src/")), "drill");
        assert_eq!(select_retrieval_mode("User", Some("")), "single");
        assert_eq!(select_retrieval_mode("src/db/store.ts", None), "get");
        assert_eq!(select_retrieval_mode("store.ts", None), "get");
        assert_eq!(select_retrieval_mode("how does auth work", None), "single");
    }

    #[test]
    fn feeling_lucky_routes_symbol_shapes_to_lexical() {
        for text in [
            "AuthService",
            "authService",
            "validate_input",
            "MAX_RETRIES",
            "Foo.bar.baz",
            "user",
        ] {
            assert_eq!(classify_feeling_lucky(text), "lexical", "{text}");
        }
        for text in [
            "where does auth fail",
            "how to validate input",
            "foo!",
            "a b",
        ] {
            assert_eq!(classify_feeling_lucky(text), "hybrid", "{text}");
        }
        assert_eq!(classify_feeling_lucky("  "), "empty");
    }

    #[test]
    fn identity_type_bonus_and_hybrid_score_match_ts() {
        assert_eq!(get_type_bonus("class"), 1.0);
        assert_eq!(get_type_bonus("interface"), 0.9);
        assert_eq!(get_type_bonus("method"), 0.6);
        assert_eq!(get_type_bonus("enum_case"), 0.3);
        assert_eq!(get_type_bonus("mystery"), 0.1);

        assert_eq!(
            compute_identity_score("login", "login", Some("AuthService.login")),
            1.0
        );
        assert_eq!(
            compute_identity_score("AuthService.login", "login", Some("AuthService.login")),
            1.0
        );
        assert_eq!(compute_identity_score("login", "loginUser", None), 0.8);
        assert_eq!(
            compute_identity_score("validate", "validate_input", None),
            0.8
        );
        assert_eq!(compute_identity_score("input", "validate_input", None), 0.7);
        assert_eq!(
            compute_identity_score("authservice", "login", Some("AuthService.login")),
            0.6
        );
        assert_eq!(compute_identity_score("inp", "validate_input", None), 0.5);
        assert_eq!(compute_identity_score("date", "validate_input", None), 0.3);
        assert_eq!(
            compute_identity_score("service", "login", Some("AuthService.login")),
            0.2
        );
        assert_eq!(compute_identity_score("zzz", "login", None), 0.0);

        assert!((hybrid_score(1.0, 0.0, 1.0, 0.0, 1.0) - 0.8).abs() < 1e-12);
        let expected = 0.4 * 1.0 + 0.3 * 0.8 + 0.15 * 0.5 + 0.1 * 0.25 + 0.05 * 0.6;
        let got = hybrid_score(0.8, 0.5, 0.25, 0.6, 1.0);
        assert!((got - expected).abs() < 1e-12);
        let no_identity = 0.5 * 0.8 + 0.25 * 0.5 + 0.15 * 0.25 + 0.1 * 0.6;
        assert!((hybrid_score(0.8, 0.5, 0.25, 0.6, 0.0) - no_identity).abs() < 1e-12);
    }

    #[test]
    fn signal_fusion_weighted_rrf_and_overrides() {
        let channels = vec![
            (
                Channel::Lexical,
                vec![
                    ChannelItem {
                        id: "a",
                        raw_score: Some(-1.0),
                    },
                    ChannelItem {
                        id: "b",
                        raw_score: Some(-2.0),
                    },
                ],
            ),
            (
                Channel::Structural,
                vec![ChannelItem {
                    id: "b",
                    raw_score: Some(1.0),
                }],
            ),
            (
                Channel::Identity,
                vec![ChannelItem {
                    id: "a",
                    raw_score: Some(1.0),
                }],
            ),
        ];
        let fused = signal_fusion(&channels, None);
        // Active weights lexical .4, structural .25, identity .15 (sum .8)
        // normalized: .5, .3125, .1875.
        let score_a = 0.5 / 60.0 + 0.1875 / 60.0;
        let score_b = 0.5 / 61.0 + 0.3125 / 60.0;
        assert_eq!(fused[0].0, "b");
        assert!((fused[0].1 - score_b).abs() < 1e-12);
        assert_eq!(fused[1].0, "a");
        assert!((fused[1].1 - score_a).abs() < 1e-12);

        let custom = signal_fusion(
            &channels,
            Some(FusionWeights {
                lexical: 0.0,
                structural: 1.0,
                similarity: 0.0,
                identity: 0.0,
            }),
        );
        assert_eq!(custom[0].0, "b");
        assert!((custom[0].1 - 1.0 / 60.0).abs() < 1e-12);
    }

    #[test]
    fn confidence_and_glob_helpers() {
        let summary = FreshnessSummary {
            fresh: 1,
            edited_uncommitted: 1,
            stale_index: 0,
            repo_is_stale: true,
        };
        let conf = compute_retrieval_confidence(
            &[1.0, 0.5],
            Some("login"),
            Some("AuthService.login"),
            "login",
            &summary,
        )
        .unwrap();
        // top1_strength 1, top_gap .5, identity 1, freshness .5
        assert!((conf.confidence - (0.4 + 0.25 * 0.5 + 0.2 + 0.15 * 0.5)).abs() < 1e-3);
        assert_eq!(conf.signals.top1_strength, 1.0);
        assert_eq!(conf.signals.top_gap, 0.5);
        assert_eq!(conf.signals.identity_match, 1.0);
        assert_eq!(conf.signals.freshness, 0.5);

        assert!(glob_to_regex_match("src/*.ts", "src/auth.ts"));
        assert!(!glob_to_regex_match("src/*.ts", "app/auth.ts"));
        assert!(glob_to_regex_match("**/*.ts", "src/auth.ts"));
        assert!(glob_to_regex_match("src/**.ts", "src/nested/auth.ts"));
        assert!(!glob_to_regex_match("src/?.ts", "src/auth.ts"));
        assert!(sanitize_string("</tool_use>").contains('\u{200b}'));
        assert_eq!(sanitize_string("a\u{2028}b"), "a\nb");
    }

    #[test]
    fn glob_matching_is_polynomial_and_brace_expansion_bounded() {
        assert!(glob_to_regex_match("src/*.{ts,tsx}", "src/app.tsx"));
        assert!(glob_to_regex_match("**/*.{ts,js}", "a.ts"));
        assert!(glob_to_regex_match("**/payment*", "payment.ts"));
        assert!(glob_to_regex_match("**/payment*", "src/nested/payment.ts"));
        assert!(glob_to_regex_match("src/**.ts", "src/nested/auth.ts"));

        // 2^40 brace expansions must be rejected, never materialized.
        let pathological = "{a,b}".repeat(40);
        assert!(expand_braces_limited(&pathological, MAX_BRACE_EXPANSIONS).is_none());
        assert!(!glob_to_regex_match(&pathological, "aaaa"));

        // Hundreds of stars use the polynomial DP table, not recursive branching.
        let stars = format!("{}x", "*".repeat(400));
        let path = "a".repeat(2000);
        assert!(!glob_to_regex_match(&stars, &path));
        assert!(glob_to_regex_match(
            &stars,
            &format!("{}x", "a".repeat(500))
        ));
    }

    #[test]
    fn ignore_rules_match_gitignore_semantics() {
        let tmp = trace_testkit::TempDir::new("ignore-rules");
        std::fs::write(
            tmp.path().join(".gitignore"),
            "*.log\nbuild-output/\n!keep.log\n",
        )
        .unwrap();
        std::fs::write(tmp.path().join(".traceignore"), "secret.txt\n").unwrap();
        let ignore = IgnoreMatcher::from_root(tmp.path());
        assert!(ignore.is_ignored("debug.log"));
        assert!(ignore.is_ignored("nested/debug.log"));
        assert!(!ignore.is_ignored("keep.log"));
        assert!(ignore.is_ignored("build-output/generated.ts"));
        assert!(ignore.is_ignored("secret.txt"));
        assert!(ignore.is_ignored("nested/secret.txt"));
        assert!(!ignore.is_ignored("src/auth.ts"));
        assert!(!IgnoreMatcher::from_root(&tmp.path().join("missing")).is_ignored("a.ts"));
    }

    #[test]
    fn text_fallback_respects_time_budget_and_finds_matches() {
        let tmp = trace_testkit::TempDir::new("text-budget");
        let store = Store::open_in_memory().unwrap();
        let body = format!("{}NEEDLE_TOKEN line\n", "no match here\n".repeat(2000));
        for name in ["a.txt", "b.txt"] {
            std::fs::write(tmp.path().join(name), &body).unwrap();
            let extracted = trace_core::ExtractedFile {
                path: name.to_string(),
                language: trace_core::Language::TypeScript,
                content_hash: format!("hash-{name}"),
                byte_length: body.len(),
                symbols: Vec::new(),
                calls: Vec::new(),
                imports: Vec::new(),
            };
            store.persist_extracted_file(&extracted, None).unwrap();
        }
        let generous = TextFallbackRequest {
            store: &store,
            project_root: tmp.path(),
            query: "NEEDLE_TOKEN",
            file_pattern: None,
            language: None,
            max_results: 10,
            context_lines: 0,
            budget: Duration::from_secs(5),
        };
        let (matches, total) = run_search_text_fallback(&generous).unwrap();
        assert_eq!(total, 2);
        assert_eq!(matches.len(), 2);

        let expired = TextFallbackRequest {
            budget: Duration::ZERO,
            ..generous
        };
        let (matches, total) = run_search_text_fallback(&expired).unwrap();
        assert!(matches.is_empty());
        assert_eq!(total, 0);
    }

    #[test]
    fn text_fallback_context_unicode_and_cache_invalidation() {
        let tmp = trace_testkit::TempDir::new("text-context");
        let store = Store::open_in_memory().unwrap();
        let ctx_body = "first line\nhello WORLD\nthird line\n";
        std::fs::write(tmp.path().join("ctx.txt"), ctx_body).unwrap();
        store
            .insert_file("ctx.txt", Some("text"), None, None, None, None)
            .unwrap();
        fn request<'a>(
            store: &'a Store,
            project_root: &'a Path,
            query: &'a str,
        ) -> TextFallbackRequest<'a> {
            TextFallbackRequest {
                store,
                project_root,
                query,
                file_pattern: None,
                language: None,
                max_results: 10,
                context_lines: 1,
                budget: Duration::from_secs(5),
            }
        }
        let (matches, total) =
            run_search_text_fallback(&request(&store, tmp.path(), "world")).unwrap();
        assert_eq!((matches.len(), total), (1, 1));
        let first = &matches[0];
        assert_eq!(first["file"], "ctx.txt");
        assert_eq!(first["line"], 2);
        assert_eq!(first["column"], 7);
        assert_eq!(first["match"], "WORLD");
        assert_eq!(
            first["context"],
            json!(["  1: first line", "> 2: hello WORLD", "  3: third line",])
        );

        // Trailing newline yields an empty final line that is still valid context.
        let (last_matches, _) =
            run_search_text_fallback(&request(&store, tmp.path(), "third")).unwrap();
        assert_eq!(
            last_matches[0]["context"],
            json!(["  2: hello WORLD", "> 3: third line", "  4: ",])
        );

        // Non-ASCII lines use the exact Unicode lowercase path.
        std::fs::write(tmp.path().join("unicode.txt"), "Café\n").unwrap();
        store
            .insert_file("unicode.txt", Some("text"), None, None, None, None)
            .unwrap();
        let (unicode, _) = run_search_text_fallback(&request(&store, tmp.path(), "CAFÉ")).unwrap();
        assert_eq!(unicode.len(), 1);
        assert_eq!(unicode[0]["match"], "Café");
        assert_eq!(unicode[0]["column"], 1);

        // Same-length rewrite must invalidate the validated content cache.
        std::thread::sleep(Duration::from_millis(5));
        std::fs::write(
            tmp.path().join("ctx.txt"),
            "first line\nhello EARTH\nthird line\n",
        )
        .unwrap();
        let (stale, stale_total) =
            run_search_text_fallback(&request(&store, tmp.path(), "world")).unwrap();
        assert!(stale.is_empty());
        assert_eq!(stale_total, 0);
        let (fresh, _) = run_search_text_fallback(&request(&store, tmp.path(), "earth")).unwrap();
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0]["match"], "EARTH");
    }

    #[test]
    fn sanitize_precheck_agrees_with_sanitize_string() {
        for input in [
            "",
            "clean ascii",
            "Café",
            "tab\tnewline\n",
            "line\u{2028}sep",
            "bell\u{0007}char",
            "del\u{007f}char",
            "tag </tool_use> here",
            "nested </antml:function_calls>",
            "less < than",
            "closing </system>",
        ] {
            let sanitized = sanitize_string(input);
            assert_eq!(
                string_needs_sanitization(input),
                sanitized != input,
                "mismatch for {input:?}"
            );
        }
    }

    #[test]
    fn ascii_case_insensitive_search_matches_naive_semantics() {
        let haystacks = [
            "",
            "a",
            "hello world",
            "Hello WORLD\nsecond line",
            "abcabcabcabd",
            "aaaaaaaaab",
        ];
        let needles = ["a", "ab", "hello", "WORLD", "abcabd", "aaab", "zzz", "d"];
        for hay in haystacks {
            for needle in needles {
                let expected = hay
                    .to_ascii_lowercase()
                    .contains(&needle.to_ascii_lowercase());
                assert_eq!(
                    contains_ascii_case_insensitive(hay.as_bytes(), needle.as_bytes()),
                    expected,
                    "haystack={hay:?} needle={needle:?}"
                );
                assert_eq!(
                    content_contains_ascii_query_ci(hay.as_bytes(), needle.as_bytes()),
                    Some(expected)
                );
            }
        }
        assert_eq!(
            content_contains_ascii_query_ci("Café".as_bytes(), b"cafe"),
            None
        );
    }

    #[test]
    fn recency_is_clamped_and_drill_scope_uses_path_boundaries() {
        let now = SystemTime::now();
        assert_eq!(compute_recency("2999-01-01 00:00:00", now), 1.0);
        assert_eq!(compute_recency("2000-01-01 00:00:00", now), 0.0);

        let projected = |file: &str, symbol_id: &str| ProjectedItem {
            symbol_id: symbol_id.to_string(),
            name: "n".to_string(),
            kind: "function".to_string(),
            fqn: None,
            signature: None,
            summary: None,
            file: file.to_string(),
            line: None,
            score: 1.0,
            decorators: None,
        };
        let scope = DrillScope::new("src/a/");
        assert!(scope.matches(&projected("src/a/file.ts", "x")));
        assert!(scope.matches(&projected("src/a", "x")));
        assert!(!scope.matches(&projected("src/ab/file.ts", "x")));
        assert!(!scope.matches(&projected("other/src/a/file.ts", "x")));
        let symbol_scope = DrillScope::new("src/a.ts::Widget#class");
        assert!(symbol_scope.matches(&projected(
            "elsewhere.ts",
            "src/a.ts::Widget#class::run#method"
        )));
        assert!(!symbol_scope.matches(&projected(
            "elsewhere.ts",
            "src/a.ts::Widget#classroom#class"
        )));
    }

    #[test]
    fn fast_git_head_reads_loose_packed_and_detached_refs() {
        let tmp = trace_testkit::TempDir::new("search-fast-head");
        let git = tmp.path().join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).unwrap();
        let sha = "0123456789abcdef0123456789abcdef01234567";
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(git.join("refs/heads/main"), format!("{sha}\n")).unwrap();
        assert_eq!(run_git_head_fast(tmp.path()).as_deref(), Some(sha));

        std::fs::remove_file(git.join("refs/heads/main")).unwrap();
        std::fs::write(
            git.join("packed-refs"),
            format!("# pack-refs with: peeled fully-peeled\n{sha} refs/heads/main\n"),
        )
        .unwrap();
        assert_eq!(run_git_head_fast(tmp.path()).as_deref(), Some(sha));

        let detached = "fedcba9876543210fedcba9876543210fedcba98";
        std::fs::write(git.join("HEAD"), format!("{detached}\n")).unwrap();
        assert_eq!(run_git_head_fast(tmp.path()).as_deref(), Some(detached));

        std::fs::write(git.join("HEAD"), "ref: ../../outside\n").unwrap();
        assert_eq!(run_git_head_fast(tmp.path()), None);
    }

    #[test]
    fn clip_text_bounds_long_lines_and_preserves_unicode() {
        assert_eq!(clip_text("short", 10), "short");
        assert_eq!(clip_text("", 10), "");
        let clipped = clip_text(&"a".repeat(2000), 64);
        assert_eq!(clipped.chars().count(), 64);
        assert!(clipped.ends_with('…'));
        let unicode = clip_text(&"é".repeat(100), 10);
        assert_eq!(unicode.chars().count(), 10);
        assert!(unicode.ends_with('…'));
        assert_eq!(clip_text("anything", 0), "");
    }

    #[test]
    fn toon_finalize_still_sanitizes_framing_tags() {
        let value = json!({ "items": [{ "name": "</tool_use>" }] });
        let Value::Object(map) = value else {
            unreachable!()
        };
        let out = finalize_payload(map, true);
        let rendered = out.to_string();
        assert!(!rendered.contains("</tool_use>"), "{rendered}");
        assert!(rendered.contains('\u{200b}'), "{rendered}");
    }

    #[test]
    fn minimal_tiered_buckets_compact_and_named_retrievers_honor_limit() {
        let tmp = trace_testkit::TempDir::from_fixture("search-quality-tiered", "wp-d/search-repo");
        trace_index::index_repository(&trace_index::IndexOptions::new(tmp.path(), tmp.db_path()))
            .unwrap();
        let mut options = crate::ServerOptions::from_env();
        options.preset = Some("full".to_string());
        let server = crate::Server::with_options(tmp.path(), tmp.db_path(), options).unwrap();

        let tiered = server
            .call_tool(
                "search",
                json!({
                    "query": "user",
                    "mode": "tiered",
                    "detail_level": "minimal",
                    "limit": 25
                }),
            )
            .unwrap();
        assert_eq!(tiered["items"].as_array().unwrap().len(), 4);
        let mut compact_rows = tiered["items"].as_array().unwrap().clone();
        for bucket in ["high", "medium", "low"] {
            compact_rows.extend(tiered["buckets"][bucket].as_array().unwrap().clone());
        }
        assert!(!compact_rows.is_empty());
        for row in &compact_rows {
            assert!(row.get("name").is_some(), "missing name: {row}");
            assert!(row.get("symbol_id").is_none(), "leaked symbol_id: {row}");
            assert!(row.get("score").is_none(), "leaked score: {row}");
            assert!(row.get("fqn").is_none(), "leaked fqn: {row}");
        }

        let limited = server
            .call_tool(
                "search",
                json!({ "query": "user", "mode": "tiered", "limit": 2 }),
            )
            .unwrap();
        assert_eq!(limited["items"].as_array().unwrap().len(), 2);
        assert_eq!(limited["buckets"]["high"].as_array().unwrap().len(), 2);
        assert!(limited["buckets"]["medium"].as_array().unwrap().is_empty());

        let named = server
            .call_tool(
                "search",
                json!({ "query": "user", "retriever": "lexical", "limit": 2 }),
            )
            .unwrap();
        assert_eq!(named["items"].as_array().unwrap().len(), 2);
        assert_eq!(named["total"], 2);
    }
}
