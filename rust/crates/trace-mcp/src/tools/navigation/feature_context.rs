// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_feature_context` — port of `src/tools/navigation/context.ts` and its
//! registration in `src/tools/register/navigation/context-tools.ts`.
//!
//! Tokenizes a natural-language description, runs an FTS5 OR query over
//! symbol names/signatures, ranks with the hybrid PageRank/recency/type score,
//! expands the top hits one graph hop, then greedily packs source snippets
//! into the requested token budget.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common;
use super::context_bundle::{assemble_context, CtxItem};
use super::resolve;
use super::store;

pub const GET_FEATURE_CONTEXT_DESCRIPTION: &str = "Search code by keyword/topic → returns ranked source snippets within a token budget. Use when you need to READ actual code for a concept or feature. For structured task context with tests and entry points use get_task_context instead; for symbol metadata without source use search. Read-only. Returns JSON (default) or Markdown: { items: [{ symbol_id, name, file, source, score }], token_usage } | { content: \"...markdown...\" }. Supports `output_format: \"toon\"`. Capped by `memory.recall.timeoutMs` (default 5000ms); on timeout returns `{ items: [], token_usage, degraded: true }`.";

const GITIGNORED_NOTICE: &str = "[content hidden — file is gitignored]";
const PAGERANK_ITERATIONS: usize = 20;
const PAGERANK_DAMPING: f64 = 0.85;

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "be", "been", "being", "have", "has", "had",
    "do", "does", "did", "will", "would", "could", "should", "may", "might", "can", "shall", "to",
    "of", "in", "for", "on", "with", "at", "by", "from", "as", "into", "through", "during", "and",
    "or", "but", "not", "no", "nor", "so", "yet", "both", "either", "neither", "each", "every",
    "all", "any", "few", "more", "most", "other", "some", "such", "than", "too", "very", "just",
    "about", "above", "after", "before", "between", "under", "over", "out", "up", "down", "off",
    "then", "once", "here", "there", "when", "where", "why", "how", "what", "which", "who", "whom",
    "this", "that", "these", "those", "it", "its",
];

pub struct GetFeatureContextTool;

impl Tool for GetFeatureContextTool {
    fn name(&self) -> &'static str {
        "get_feature_context"
    }

    fn description(&self) -> &'static str {
        GET_FEATURE_CONTEXT_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "description": {
                    "description": "Natural language description of the feature to find context for",
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 2000
                },
                "token_budget": {
                    "description": "Max tokens for assembled context (default 4000)",
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 100000
                },
                "detail_level": {
                    "description": "Output verbosity. \"minimal\" saves ~40-60% tokens (drops scores, fqn, signatures, summaries). Use to pick a candidate before get_symbol. Default: \"default\".",
                    "type": "string",
                    "enum": ["minimal", "default", "full"]
                },
                "output_format": {
                    "description": "\"json\" (default, structured items), \"markdown\" (fenced code blocks), \"toon\" (lossless), or \"auto\" (TOON when ≥15% smaller).",
                    "type": "string",
                    "enum": ["json", "markdown", "toon", "auto"]
                }
            },
            "required": ["description"]
        })
    }

    fn supports_toon(&self) -> bool {
        true
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let description = common::require_nonempty_str(args, "description")?;
        if common::exceeds_char_limit(description, 2000) {
            return Err(TraceError::InvalidInput(
                "description must be at most 2000 characters".into(),
            ));
        }
        let token_budget = common::optional_int(args, "token_budget", 100, 100000)?.unwrap_or(4000);
        let detail_level = common::optional_str_raw(args, "detail_level", 64)?;
        if let Some(level) = &detail_level {
            if !matches!(level.as_str(), "minimal" | "default" | "full") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid detail_level: {level}"
                )));
            }
        }
        let output_format = common::optional_str_raw(args, "output_format", 32)?;
        if let Some(fmt) = &output_format {
            if !matches!(fmt.as_str(), "json" | "markdown" | "toon" | "auto") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid output_format: {fmt}"
                )));
            }
        }
        let minimal = detail_level.as_deref() == Some("minimal");

        let context = build_feature_context(ctx, description, token_budget)?;
        // Raw result mirrors TS `FeatureContextResult`.
        let mut items_json: Vec<Value> = context
            .items
            .iter()
            .map(|item| {
                json!({
                    "symbolId": item.symbol_id,
                    "name": item.name,
                    "kind": item.kind,
                    "fqn": item.fqn,
                    "filePath": item.file_path,
                    "score": common::num(item.score),
                    "detail": item.detail,
                    "content": item.content,
                    "tokens": item.tokens,
                })
            })
            .collect();

        if items_json.is_empty() {
            let stats = crate::resources::index_stats(&ctx.store)?;
            let indexed_files = stats.get("totalFiles").and_then(Value::as_i64).unwrap_or(0);
            let indexed_symbols = stats
                .get("totalSymbols")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let evidence = json!({
                "scope": "full_index",
                "indexed_files": indexed_files,
                "indexed_symbols": indexed_symbols,
                "query_expanded": false,
                "verdict": "not_found",
                "suggestion": "No code matched this feature description. Try more specific technical terms or symbol names.",
            });
            let mut payload = Map::new();
            payload.insert("description".into(), json!(description));
            payload.insert("items".into(), Value::Array(items_json));
            payload.insert("totalTokens".into(), json!(context.total_tokens));
            payload.insert("truncated".into(), json!(context.truncated));
            payload.insert("evidence".into(), evidence);
            // TS serializes through `jh`/`j`, which drops null-valued keys.
            return Ok(common::strip_nulls(Value::Object(payload)));
        }

        // Base item projection: add `file` (freshness keys off it); minimal
        // detail compacts to {name, file, content, tokens}.
        let mut base_items: Vec<Value> = Vec::with_capacity(items_json.len());
        for (idx, item) in items_json.iter_mut().enumerate() {
            let _ = idx;
            if let Value::Object(map) = item {
                let file_path = map
                    .get("filePath")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                map.insert("file".into(), json!(file_path));
            }
            base_items.push(item.clone());
        }
        let mut projected: Vec<Value> = if minimal {
            base_items
                .iter()
                .map(|it| {
                    json!({
                        "name": it.get("name").and_then(Value::as_str).unwrap_or(""),
                        "file": it.get("filePath").and_then(Value::as_str).unwrap_or(""),
                        "content": it.get("content").and_then(Value::as_str).unwrap_or(""),
                        "tokens": it.get("tokens").cloned().unwrap_or(Value::Null),
                    })
                })
                .collect()
        } else {
            base_items
        };

        // Enrich with per-item `_freshness` + `_meta`.
        let mut levels: Vec<&'static str> = Vec::new();
        for (idx, item) in projected.iter_mut().enumerate() {
            let level = context.freshness.get(idx).copied().unwrap_or("fresh");
            levels.push(level);
            if let Value::Object(map) = item {
                map.insert("_freshness".into(), json!(level));
            }
        }
        let summary = common::aggregate_freshness(&levels);
        let top = projected.first().cloned().unwrap_or(Value::Null);
        let top_name = top.get("name").and_then(Value::as_str);
        let top_fqn = top.get("fqn").and_then(Value::as_str);
        let scores: Vec<f64> = projected
            .iter()
            .map(|i| i.get("score").and_then(Value::as_f64).unwrap_or(0.0))
            .collect();
        let confidence =
            common::compute_confidence(&scores, top_name, top_fqn, Some(description), &summary);
        let meta = common::meta_block(&summary, confidence.as_ref());

        let mut payload = Map::new();
        payload.insert("description".into(), json!(description));
        payload.insert("items".into(), Value::Array(projected.clone()));
        payload.insert("totalTokens".into(), json!(context.total_tokens));
        payload.insert("truncated".into(), json!(context.truncated));
        payload.insert("_meta".into(), meta.clone());
        if minimal {
            payload.insert("detail_level".into(), json!("minimal"));
        }

        if output_format.as_deref() == Some("markdown") {
            let rendered_items: Vec<Value> = projected
                .iter()
                .map(|i| {
                    json!({
                        "name": i.get("name").and_then(Value::as_str),
                        "file": i.get("file").and_then(Value::as_str),
                        "symbol_id": i.get("symbol_id").and_then(Value::as_str),
                        "source": i.get("source").and_then(Value::as_str),
                    })
                })
                .collect();
            let title = format!("Feature context: {description}");
            let content = common::render_sections_markdown(
                Some(&title),
                None,
                &[("Matches".to_string(), rendered_items)],
            );
            let mut md = Map::new();
            md.insert("content".into(), json!(content));
            md.insert("format".into(), json!("markdown"));
            md.insert("_meta".into(), meta);
            return Ok(common::strip_nulls(Value::Object(md)));
        }

        Ok(common::strip_nulls(Value::Object(payload)))
    }
}

// ── Core pipeline ──────────────────────────────────────────────────────────

pub(crate) struct FeatureItem {
    pub(crate) symbol_id: String,
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) fqn: Option<String>,
    pub(crate) file_path: String,
    pub(crate) score: f64,
    pub(crate) detail: String,
    pub(crate) content: String,
    pub(crate) tokens: i64,
}

struct FeatureContext {
    items: Vec<FeatureItem>,
    total_tokens: i64,
    truncated: bool,
    freshness: Vec<&'static str>,
}

struct FtsRow {
    symbol_id: i64,
    symbol_id_str: String,
    rank: f64,
    name: String,
    fqn: Option<String>,
    kind: String,
    byte_start: i64,
    byte_end: i64,
    signature: Option<String>,
    file_id: i64,
    file_path: String,
    indexed_at: String,
    gitignored: i64,
}

#[derive(Clone)]
struct ScoredEntry {
    symbol_id: i64,
    symbol_id_str: String,
    name: String,
    kind: String,
    fqn: Option<String>,
    byte_start: i64,
    byte_end: i64,
    signature: Option<String>,
    file_id: i64,
    file_path: String,
    gitignored: i64,
    score: f64,
}

/// Tokenize a feature description exactly like TS `tokenizeDescription`.
pub(crate) fn tokenize_description(description: &str) -> Vec<String> {
    // Split camelCase: lower→upper gets a space between.
    let mut spaced = String::with_capacity(description.len() + 8);
    let mut prev: Option<char> = None;
    for ch in description.chars() {
        if let Some(p) = prev {
            if p.is_ascii_lowercase() && ch.is_ascii_uppercase() {
                spaced.push(' ');
            }
        }
        spaced.push(ch);
        prev = Some(ch);
    }
    // snake_case and non-alphanumeric separators.
    let mut raw_tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in spaced.chars() {
        if ch == '_' {
            if !current.is_empty() {
                raw_tokens.push(std::mem::take(&mut current));
            }
        } else if ch.is_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            raw_tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        raw_tokens.push(current);
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for token in raw_tokens {
        let lower = token.to_lowercase();
        if common::utf16_len(&lower) <= 1 {
            continue;
        }
        if STOPWORDS.contains(&lower.as_str()) {
            continue;
        }
        if seen.insert(lower.clone()) {
            out.push(lower);
        }
    }
    out
}

fn compute_recency(indexed_at: &str, now_secs: f64) -> f64 {
    let Some(indexed_secs) = parse_sqlite_utc_seconds(indexed_at) else {
        return 0.0;
    };
    let age_days = (now_secs - indexed_secs as f64) / 86_400.0;
    (1.0 - age_days / 30.0).clamp(0.0, 1.0)
}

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

fn type_bonus(kind: &str) -> f64 {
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
        "module" => 0.2,
        "decorator" => 0.25,
        "heading" | "tag" => 0.05,
        _ => 0.1,
    }
}

fn hybrid_score(relevance: f64, pagerank: f64, recency: f64, bonus: f64) -> f64 {
    0.5 * relevance + 0.25 * pagerank + 0.15 * recency + 0.1 * bonus
}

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
    any.then_some((min, max))
}

fn is_env_file(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    base == ".env" || base.starts_with(".env.") || base.ends_with(".env")
}

fn read_source(
    root: &std::path::Path,
    file_path: &str,
    byte_start: i64,
    byte_end: i64,
    gitignored: bool,
) -> Option<String> {
    if gitignored && !is_env_file(file_path) {
        return Some(GITIGNORED_NOTICE.to_string());
    }
    if byte_end <= byte_start || byte_start < 0 {
        return Some(String::new());
    }
    let text = std::fs::read_to_string(root.join(file_path)).ok()?;
    Some(resolve::utf16_slice_fast(
        &text,
        byte_start as usize,
        byte_end as usize,
    ))
}

fn build_feature_context(
    ctx: &ToolContext,
    description: &str,
    token_budget: i64,
) -> Result<FeatureContext> {
    let tokens = tokenize_description(description);
    if tokens.is_empty() {
        return Ok(FeatureContext {
            items: Vec::new(),
            total_tokens: 0,
            truncated: false,
            freshness: Vec::new(),
        });
    }
    let fts_query = tokens
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(" OR ");

    let conn = ctx.store.connection();
    let fts_rows: Vec<FtsRow> = {
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.symbol_id, rank, s.name, s.fqn, s.kind, \
                        s.byte_start, s.byte_end, s.signature, \
                        f.id, f.path, f.indexed_at, f.gitignored \
                 FROM symbols_fts fts \
                 JOIN symbols s ON s.id = fts.rowid \
                 JOIN files f ON f.id = s.file_id \
                 WHERE symbols_fts MATCH ?1 \
                 ORDER BY rank \
                 LIMIT 100",
            )
            .map_err(TraceError::db)?;
        let mapped = stmt
            .query_map([&fts_query], |row| {
                Ok(FtsRow {
                    symbol_id: row.get(0)?,
                    symbol_id_str: row.get(1)?,
                    rank: row.get(2)?,
                    name: row.get(3)?,
                    fqn: row.get(4)?,
                    kind: row.get(5)?,
                    byte_start: row.get(6)?,
                    byte_end: row.get(7)?,
                    signature: row.get(8)?,
                    file_id: row.get(9)?,
                    file_path: row.get(10)?,
                    indexed_at: row.get(11)?,
                    gitignored: row.get(12)?,
                })
            })
            .map_err(TraceError::db)?;
        mapped
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(TraceError::db)?
    };
    if fts_rows.is_empty() {
        return Ok(FeatureContext {
            items: Vec::new(),
            total_tokens: 0,
            truncated: false,
            freshness: Vec::new(),
        });
    }

    let pagerank = ctx
        .store
        .cached_pagerank(PAGERANK_ITERATIONS, PAGERANK_DAMPING)?;
    let max_pr = min_max(pagerank.values().copied())
        .map(|(_, max)| max.max(0.001))
        .unwrap_or(0.001);
    let min_rank = fts_rows
        .iter()
        .map(|r| r.rank)
        .fold(f64::INFINITY, f64::min);
    let max_rank = fts_rows
        .iter()
        .map(|r| r.rank)
        .fold(f64::NEG_INFINITY, f64::max);
    let rank_spread = {
        let spread = max_rank - min_rank;
        if spread == 0.0 {
            1.0
        } else {
            spread
        }
    };
    let now = SystemTime::now();
    let now_secs = now
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    let fts_sym_ids: Vec<i64> = fts_rows.iter().map(|r| r.symbol_id).collect();
    let node_map = store::get_node_ids_for_symbols(conn, &fts_sym_ids)?;

    let mut scored: Vec<ScoredEntry> = Vec::with_capacity(fts_rows.len());
    let mut scored_by_id: HashMap<String, ScoredEntry> = HashMap::new();
    let mut seen_ids: HashSet<i64> = HashSet::new();
    for fts in fts_rows {
        seen_ids.insert(fts.symbol_id);
        let relevance = 1.0 - (fts.rank - min_rank) / rank_spread;
        let pr = node_map
            .get(&fts.symbol_id)
            .map(|node_id| pagerank.get(node_id).copied().unwrap_or(0.0) / max_pr)
            .unwrap_or(0.0);
        let recency = compute_recency(&fts.indexed_at, now_secs);
        let bonus = type_bonus(&fts.kind);
        let score = hybrid_score(relevance, pr, recency, bonus);
        let entry = ScoredEntry {
            symbol_id: fts.symbol_id,
            symbol_id_str: fts.symbol_id_str.clone(),
            name: fts.name,
            kind: fts.kind,
            fqn: fts.fqn,
            byte_start: fts.byte_start,
            byte_end: fts.byte_end,
            signature: fts.signature,
            file_id: fts.file_id,
            file_path: fts.file_path,
            gitignored: fts.gitignored,
            score,
        };
        scored.push(entry.clone());
        scored_by_id.insert(fts.symbol_id_str, entry);
    }

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Graph expansion: one hop from the top 10 hits.
    let top_symbol_ids: Vec<i64> = scored.iter().take(10).map(|e| e.symbol_id).collect();
    let top_node_map = store::get_node_ids_for_symbols(conn, &top_symbol_ids)?;
    let top_node_ids: Vec<i64> = top_symbol_ids
        .iter()
        .filter_map(|id| top_node_map.get(id).copied())
        .collect();
    let all_edges = store::get_edges_for_nodes_batch(conn, &top_node_ids)?;
    let mut other_node_ids: Vec<i64> = Vec::new();
    let mut other_seen: HashSet<i64> = HashSet::new();
    for ewp in &all_edges {
        let edge = &ewp.edge;
        let other = if ewp.pivot_node_id == edge.source_node_id {
            edge.target_node_id
        } else {
            edge.source_node_id
        };
        if other_seen.insert(other) {
            other_node_ids.push(other);
        }
    }
    let node_refs = store::get_node_refs_rows(conn, &other_node_ids)?;
    let ref_map: HashMap<i64, store::NodeRefRow> =
        node_refs.into_iter().map(|r| (r.id, r)).collect();
    let symbol_ref_ids: Vec<i64> = ref_map
        .values()
        .filter(|r| r.node_type == "symbol")
        .map(|r| r.ref_id)
        .collect();
    let symbol_rows = store::get_symbols_by_ids(conn, &symbol_ref_ids)?;
    let symbol_map: HashMap<i64, SymbolRow> = symbol_rows.into_iter().map(|s| (s.id, s)).collect();
    let mut file_ids: Vec<i64> = Vec::new();
    let mut file_seen: HashSet<i64> = HashSet::new();
    for sym in symbol_map.values() {
        if file_seen.insert(sym.file_id) {
            file_ids.push(sym.file_id);
        }
    }
    let file_rows = store::get_files_by_ids(conn, &file_ids)?;
    let file_map: HashMap<i64, FileRow> = file_rows.into_iter().map(|f| (f.id, f)).collect();

    for ewp in &all_edges {
        let edge = &ewp.edge;
        let other = if ewp.pivot_node_id == edge.source_node_id {
            edge.target_node_id
        } else {
            edge.source_node_id
        };
        let Some(node_ref) = ref_map.get(&other) else {
            continue;
        };
        if node_ref.node_type != "symbol" {
            continue;
        }
        let Some(sym) = symbol_map.get(&node_ref.ref_id) else {
            continue;
        };
        if seen_ids.contains(&sym.id) {
            continue;
        }
        seen_ids.insert(sym.id);
        let Some(file) = file_map.get(&sym.file_id) else {
            continue;
        };
        let pr = pagerank.get(&other).copied().unwrap_or(0.0) / max_pr;
        let recency = compute_recency(&file.indexed_at, now_secs);
        let bonus = type_bonus(&sym.kind);
        let score = hybrid_score(0.3, pr, recency, bonus);
        let entry = ScoredEntry {
            symbol_id: sym.id,
            symbol_id_str: sym.symbol_id.clone(),
            name: sym.name.clone(),
            kind: sym.kind.clone(),
            fqn: sym.fqn.clone(),
            byte_start: sym.byte_start,
            byte_end: sym.byte_end,
            signature: sym.signature.clone(),
            file_id: sym.file_id,
            file_path: file.path.clone(),
            gitignored: file.gitignored,
            score,
        };
        scored.push(entry.clone());
        scored_by_id.insert(sym.symbol_id.clone(), entry);
    }

    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Build assembly inputs.
    let mut ctx_items: Vec<CtxItem> = Vec::with_capacity(scored.len());
    for entry in &scored {
        let meta = format!(
            "[{}] {} ({})",
            entry.kind,
            entry.fqn.as_deref().unwrap_or(&entry.name),
            entry.file_path
        );
        let source = read_source(
            &ctx.project_root,
            &entry.file_path,
            entry.byte_start,
            entry.byte_end,
            entry.gitignored != 0,
        );
        ctx_items.push(CtxItem {
            id: entry.symbol_id_str.clone(),
            score: entry.score,
            source,
            signature: entry.signature.clone(),
            metadata: meta,
        });
    }
    let refs: Vec<&CtxItem> = ctx_items.iter().collect();
    let assembled = assemble_context(refs, token_budget, false, true);

    // Enrich freshness from the real `files` rows (the FTS projection carries
    // no `mtime_ms`, which `compute_file_freshness` compares against disk).
    let all_file_ids: Vec<i64> = scored
        .iter()
        .map(|e| e.file_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let all_files = store::get_files_by_ids(conn, &all_file_ids)?;
    let all_files_map: HashMap<i64, FileRow> = all_files.into_iter().map(|f| (f.id, f)).collect();

    let mut items: Vec<FeatureItem> = Vec::with_capacity(assembled.items.len());
    let mut freshness: Vec<&'static str> = Vec::with_capacity(assembled.items.len());
    for ai in assembled.items {
        let Some(entry) = scored_by_id.get(&ai.id) else {
            continue;
        };
        let level = all_files_map
            .get(&entry.file_id)
            .map(|f| common::compute_file_freshness(&ctx.project_root, f))
            .unwrap_or("fresh");
        freshness.push(level);
        items.push(FeatureItem {
            symbol_id: ai.id,
            name: entry.name.clone(),
            kind: entry.kind.clone(),
            fqn: entry.fqn.clone(),
            file_path: entry.file_path.clone(),
            score: ai.score,
            detail: ai.detail.clone(),
            content: ai.content.clone(),
            tokens: ai.tokens,
        });
    }

    Ok(FeatureContext {
        items,
        total_tokens: assembled.total_tokens,
        truncated: assembled.truncated,
        freshness,
    })
}

#[cfg(test)]
mod tests {
    use super::tokenize_description;

    #[test]
    fn tokenize_description_splits_camel_snake_and_drops_stopwords() {
        assert_eq!(
            tokenize_description("AuthService login"),
            vec!["auth", "service", "login"]
        );
        assert_eq!(
            tokenize_description("snake_case_name"),
            vec!["snake", "case", "name"]
        );
        assert_eq!(
            tokenize_description("the and of a an"),
            Vec::<String>::new()
        );
        assert_eq!(tokenize_description("token token TOKEN"), vec!["token"]);
    }

    #[test]
    fn tokenize_description_keeps_unicode_terms() {
        assert_eq!(
            tokenize_description("пользователь авторизация"),
            vec!["пользователь", "авторизация"]
        );
    }
}
