// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_task_context` — task-start context engine: intent classification, FTS5
//! seeding, multi-hop graph walk, test coverage discovery, scoring and
//! structured token-budget assembly.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common::{
    self, compute_file_freshness, estimate_tokens, is_synthetic_module_wrapper,
    query_wants_module_wrappers, strip_nulls, tokens_for_units, utf16_len,
};
use super::context_bundle::AssembledItem;
use super::store::{self, EdgeWithPivot};

const PAGERANK_ITERATIONS: usize = 20;
const PAGERANK_DAMPING: f64 = 0.85;

/// Small ranking boost for symbols reached by a `test_covers` edge. Golden and
/// fixture graphs without test edges are unaffected.
const TEST_COVERAGE_BOOST: f64 = 0.08;
/// Discovered test symbols inherit a fraction of the score of the strongest
/// symbol they cover, so tests for core targets rank ahead of tangential ones.
const TEST_LINK_WEIGHT: f64 = 0.4;
/// Minimum seed count before the top-level overview supplement kicks in.
/// Natural-language tasks rarely mention exact symbol names, so a sparse FTS
/// pass (including a single prefix hit like `SnakeGame`) is padded with the
/// repo's top-level definitions to produce a usable pack.
const OVERVIEW_MIN_SEEDS: usize = 5;
/// Relevance assigned to top-level overview seeds; kept below normalized FTS
/// scores so task-matched symbols still rank first.
const OVERVIEW_SEED_SCORE: f64 = 0.35;

fn freshness_multiplier(level: &str) -> f64 {
    match level {
        "edited_uncommitted" => 0.94,
        "stale_index" => 0.82,
        _ => 1.0,
    }
}

pub const GET_TASK_CONTEXT_DESCRIPTION: &str = "All-in-one context for starting a dev task: execution paths, tests, entry points, adapted by task type. Use as your FIRST call when beginning any new task — replaces manual chaining of search → get_symbol → Read. For narrower feature-code lookup use get_feature_context instead. Read-only. Returns JSON (default) or Markdown.";

const TYPE_EDGES: &[&str] = &["extends", "implements", "type_references"];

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

struct IntentConfig {
    graph_depth: i64,
    seed_count: (usize, usize, usize), // minimal, broad, deep
    weights: (f64, f64, f64, f64),
    priority_edges: &'static [&'static str],
}

const BUGFIX_PRIORITY: &[&str] = &[
    "calls",
    "references",
    "dispatches",
    "renders",
    "uses",
    "esm_imports",
    "imports",
    "py_imports",
    "py_reexports",
    "go_imports",
    "java_imports",
    "ruby_requires",
    "test_covers",
    "extends",
    "implements",
    "type_references",
];

const NEW_FEATURE_PRIORITY: &[&str] = &[
    "esm_imports",
    "imports",
    "py_imports",
    "py_reexports",
    "go_imports",
    "java_imports",
    "ruby_requires",
    "extends",
    "implements",
    "type_references",
    "calls",
    "references",
    "dispatches",
    "renders",
    "uses",
    "routes_to",
    "middleware_applied",
];

const REFACTOR_PRIORITY: &[&str] = &[
    "esm_imports",
    "imports",
    "py_imports",
    "py_reexports",
    "go_imports",
    "java_imports",
    "ruby_requires",
    "calls",
    "references",
    "dispatches",
    "renders",
    "uses",
    "extends",
    "implements",
    "type_references",
];

const UNDERSTAND_PRIORITY: &[&str] = REFACTOR_PRIORITY;

fn classify_intent(task: &str) -> &'static str {
    let words: HashSet<String> = task
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();
    let bugfix = [
        "fix",
        "bug",
        "error",
        "crash",
        "crashes",
        "crashed",
        "crashing",
        "broken",
        "issue",
        "fail",
        "failing",
        "fails",
        "failed",
        "wrong",
        "regression",
        "debug",
        "patch",
        "hotfix",
    ];
    if bugfix.iter().any(|w| words.contains(*w)) {
        return "bugfix";
    }
    let new_feature = [
        "add",
        "create",
        "new",
        "implement",
        "build",
        "introduce",
        "feature",
        "setup",
        "integrate",
        "wire",
        "connect",
    ];
    if new_feature.iter().any(|w| words.contains(*w)) {
        return "new_feature";
    }
    let refactor = [
        "refactor",
        "extract",
        "move",
        "rename",
        "split",
        "merge",
        "clean",
        "simplify",
        "reorganize",
        "decouple",
        "inline",
        "consolidate",
    ];
    if refactor.iter().any(|w| words.contains(*w)) {
        return "refactor";
    }
    "understand"
}

fn config_for(intent: &str) -> IntentConfig {
    match intent {
        "bugfix" => IntentConfig {
            graph_depth: 3,
            seed_count: (5, 10, 15),
            weights: (0.25, 0.2, 0.25, 0.1),
            priority_edges: BUGFIX_PRIORITY,
        },
        "new_feature" => IntentConfig {
            graph_depth: 2,
            seed_count: (5, 15, 20),
            weights: (0.35, 0.3, 0.1, 0.1),
            priority_edges: NEW_FEATURE_PRIORITY,
        },
        "refactor" => IntentConfig {
            graph_depth: 2,
            seed_count: (5, 10, 15),
            weights: (0.3, 0.25, 0.25, 0.1),
            priority_edges: REFACTOR_PRIORITY,
        },
        _ => IntentConfig {
            graph_depth: 1,
            seed_count: (5, 15, 20),
            weights: (0.4, 0.25, 0.15, 0.1),
            priority_edges: UNDERSTAND_PRIORITY,
        },
    }
}

fn tokenize_description(description: &str) -> Vec<String> {
    // camelCase split (lower -> upper), snake_case split, strip non-alphanumeric.
    let mut normalized = String::with_capacity(description.len() + 8);
    let mut prev_lower = false;
    for ch in description.chars() {
        if prev_lower && ch.is_uppercase() {
            normalized.push(' ');
        }
        if ch == '_' {
            normalized.push(' ');
        } else if ch.is_alphanumeric() {
            normalized.push(ch);
        } else {
            normalized.push(' ');
        }
        prev_lower = ch.is_lowercase();
    }
    let lower = normalized.to_lowercase();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in lower.split_whitespace() {
        if raw.chars().count() <= 1 {
            continue;
        }
        if STOPWORDS.contains(&raw) {
            continue;
        }
        if seen.insert(raw.to_string()) {
            out.push(raw.to_string());
        }
    }
    out
}

fn overview_kind_priority(kind: &str) -> u8 {
    match kind {
        "class" => 0,
        "interface" | "trait" => 1,
        "enum" => 2,
        "function" => 3,
        "type" => 4,
        "constant" => 5,
        "variable" => 6,
        _ => 7,
    }
}

fn is_overview_skipped_language(language: &str) -> bool {
    matches!(
        language.to_ascii_lowercase().as_str(),
        "markdown" | "json" | "yaml" | "toml" | "xml" | "html" | "css" | "csv" | "text" | "ini"
    )
}

/// Top-level definitions (classes, functions, constants) as a repo-overview
/// fallback when the task text matches nothing (or too little) in the FTS
/// index — e.g. tasks written in another language or about concepts that are
/// not named verbatim in the code.
fn overview_seeds(conn: &Connection, limit: usize) -> Result<Vec<Seed>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.name, s.kind, f.path, COALESCE(f.language, ''), \
                    COALESCE(f.gitignored, 0), COALESCE(s.line_start, 0) \
             FROM symbols s \
             JOIN files f ON f.id = s.file_id \
             JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id \
             WHERE s.parent_id IS NULL AND s.symbol_id NOT LIKE '%::%::%' \
             ORDER BY f.path, s.line_start, s.id",
        )
        .map_err(TraceError::db)?;
    let mapped = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
            ))
        })
        .map_err(TraceError::db)?;
    let mut candidates: Vec<(u8, String, i64, i64)> = Vec::new();
    for row in mapped {
        let (id, name, kind, path, language, gitignored, line_start) =
            row.map_err(TraceError::db)?;
        if gitignored != 0 || is_synthetic_module_wrapper(&name) {
            continue;
        }
        if path.starts_with("__external__/") || path.contains("/__external__/") {
            continue;
        }
        if is_overview_skipped_language(&language) {
            continue;
        }
        candidates.push((overview_kind_priority(&kind), path, line_start, id));
    }
    candidates.sort();
    Ok(candidates
        .into_iter()
        .take(limit)
        .map(|(_, _, _, symbol_id)| Seed {
            symbol_id,
            score: OVERVIEW_SEED_SCORE,
        })
        .collect())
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
        "variable" | "enum_case" => 0.2,
        "namespace" => 0.1,
        "heading" | "tag" => 0.05,
        _ => 0.1,
    }
}

fn hybrid_score(relevance: f64, pagerank: f64, recency: f64, bonus: f64) -> f64 {
    0.5 * relevance + 0.25 * pagerank + 0.15 * recency + 0.1 * bonus
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_sqlite_datetime_secs(raw: &str) -> Option<f64> {
    let date_part = raw.split([' ', 'T']).next()?;
    let mut dp = date_part.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: i64 = dp.next()?.parse().ok()?;
    let d: i64 = dp.next()?.parse().ok()?;
    let time_part = raw
        .split([' ', 'T'])
        .nth(1)
        .unwrap_or("00:00:00")
        .trim_end_matches('Z');
    let mut tp = time_part.split(':');
    let hh: i64 = tp.next().unwrap_or("0").parse().ok()?;
    let mm: i64 = tp.next().unwrap_or("0").parse().ok()?;
    let ss: f64 = tp.next().unwrap_or("0").parse().unwrap_or(0.0);
    let days = days_from_civil(y, m, d);
    Some((days * 86_400 + hh * 3600 + mm * 60) as f64 + ss)
}

fn compute_recency(indexed_at: &str, now_secs: f64) -> f64 {
    let Some(then) = parse_sqlite_datetime_secs(indexed_at) else {
        return 0.0;
    };
    let age_days = (now_secs - then) / 86_400.0;
    (1.0 - age_days / 30.0).clamp(0.0, 1.0)
}

struct WalkInfo {
    depth: i64,
    edge_type: String,
    direction: &'static str,
}

struct Seed {
    symbol_id: i64,
    score: f64,
}

struct ScoredEntry {
    symbol: SymbolRow,
    file: FileRow,
    score: f64,
    section: &'static str,
}

pub struct GetTaskContextTool;

impl Tool for GetTaskContextTool {
    fn name(&self) -> &'static str {
        "get_task_context"
    }

    fn description(&self) -> &'static str {
        GET_TASK_CONTEXT_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 2000,
                    "description": "Natural language description of the task"
                },
                "token_budget": {
                    "description": "Max tokens (default 8000)",
                    "type": "integer",
                    "minimum": 100,
                    "maximum": 100000
                },
                "focus": {
                    "description": "Context strategy: minimal (fast, essential only), broad (default, wide net), deep (follow full execution chains)",
                    "type": "string",
                    "enum": ["minimal", "broad", "deep"]
                },
                "include_tests": {
                    "description": "Include relevant test files (default true)",
                    "type": "boolean"
                },
                "detail_level": {
                    "description": "Output verbosity. \"minimal\" saves ~40-60% tokens (drops scores, fqn, signatures, summaries). Use to pick a candidate before get_symbol. Default: \"default\".",
                    "type": "string",
                    "enum": ["minimal", "default", "full"]
                },
                "output_format": {
                    "description": "\"json\" (default, structured fields) or \"markdown\" (single LLM-optimized document with code fences, ~15-20% cheaper).",
                    "type": "string",
                    "enum": ["json", "markdown"]
                }
            },
            "required": ["task"]
        })
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let task = common::require_nonempty_str(args, "task")?;
        if task.chars().count() > 2000 {
            return Err(TraceError::InvalidInput(
                "task must be at most 2000 characters".into(),
            ));
        }
        let token_budget =
            common::optional_int(args, "token_budget", 100, 100000)?.unwrap_or(8000) as f64;
        let focus = common::optional_str_raw(args, "focus", 16)?;
        if let Some(f) = &focus {
            if !matches!(f.as_str(), "minimal" | "broad" | "deep") {
                return Err(TraceError::InvalidInput(format!("invalid focus: {f}")));
            }
        }
        let include_tests = common::optional_bool(args, "include_tests")?.unwrap_or(true);
        let detail_level = common::optional_str_raw(args, "detail_level", 16)?;
        if let Some(level) = &detail_level {
            if !matches!(level.as_str(), "minimal" | "default" | "full") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid detail_level: {level}"
                )));
            }
        }
        let output_format = common::optional_str_raw(args, "output_format", 16)?;
        if let Some(fmt) = &output_format {
            if !matches!(fmt.as_str(), "json" | "markdown") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid output_format: {fmt}"
                )));
            }
        }

        let focus = focus.unwrap_or_else(|| "broad".to_string());
        let conn = ctx.store.connection();
        let pagerank = ctx
            .store
            .cached_pagerank(PAGERANK_ITERATIONS, PAGERANK_DAMPING)?;
        let mut output = compute_task_context(
            conn,
            &pagerank,
            &ctx.project_root,
            task,
            token_budget,
            &focus,
            include_tests,
        )?;

        if matches!(detail_level.as_deref(), Some("minimal")) {
            if let Some(sections) = output.get_mut("sections").and_then(Value::as_object_mut) {
                for (_key, value) in sections.iter_mut() {
                    if let Some(items) = value.as_array() {
                        let compact: Vec<Value> = items
                            .iter()
                            .map(|item| {
                                let name = item.get("name").and_then(Value::as_str).unwrap_or("");
                                let file = item
                                    .get("filePath")
                                    .and_then(Value::as_str)
                                    .or_else(|| item.get("file").and_then(Value::as_str))
                                    .unwrap_or("");
                                let content =
                                    item.get("content").and_then(Value::as_str).unwrap_or("");
                                let tokens = item.get("tokens").cloned().unwrap_or(Value::Null);
                                json!({
                                    "name": name,
                                    "file": file,
                                    "content": content,
                                    "tokens": tokens,
                                })
                            })
                            .collect();
                        *value = Value::Array(compact);
                    }
                }
            }
            if let Value::Object(map) = &mut output {
                map.insert("detail_level".into(), json!("minimal"));
            }
        }

        if output_format.as_deref() == Some("markdown") {
            // Render the assembled sections (not a header-only stub): markdown
            // is the benchmark's requested format, so dropping the pack here
            // made the flagship tool useless for every task.
            let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
            for (key, title) in [
                ("primary", "Primary Symbols"),
                ("dependencies", "Dependencies"),
                ("callers", "Callers"),
                ("tests", "Tests"),
                ("types", "Types"),
            ] {
                let items = output
                    .get("sections")
                    .and_then(|s| s.get(key))
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .map(|item| {
                                let name = item.get("name").cloned().unwrap_or(Value::Null);
                                let file = item
                                    .get("file")
                                    .or_else(|| item.get("filePath"))
                                    .cloned()
                                    .unwrap_or(Value::Null);
                                let symbol_id = item
                                    .get("symbol_id")
                                    .or_else(|| item.get("symbolId"))
                                    .cloned()
                                    .unwrap_or(Value::Null);
                                let source = item
                                    .get("source")
                                    .or_else(|| item.get("content"))
                                    .cloned()
                                    .unwrap_or(Value::Null);
                                json!({
                                    "name": name,
                                    "file": file,
                                    "symbol_id": symbol_id,
                                    "source": source,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                groups.push((title.to_string(), items));
            }
            let intent = output
                .get("intent")
                .and_then(Value::as_str)
                .unwrap_or("understand");
            let subtitle = format!("_Intent: {intent}_");
            let md = common::render_sections_markdown(
                Some(&format!("Task context: {task}")),
                Some(&subtitle),
                &groups,
            );
            let md_output = json!({
                "content": md,
                "format": "markdown",
            });
            return Ok(strip_nulls(md_output));
        }

        Ok(strip_nulls(output))
    }
}

fn empty_result(task: &str, intent: &str) -> Value {
    json!({
        "task": task,
        "intent": intent,
        "sections": {
            "primary": [],
            "dependencies": [],
            "callers": [],
            "tests": [],
            "types": [],
        },
        "totalTokens": 0,
        "truncated": false,
        "seedCount": 0,
        "graphNodesExplored": 0,
    })
}

fn compute_task_context(
    conn: &Connection,
    pagerank: &HashMap<i64, f64>,
    root: &Path,
    task: &str,
    token_budget: f64,
    focus: &str,
    include_tests: bool,
) -> Result<Value> {
    let intent = classify_intent(task);
    let cfg = config_for(intent);
    let seed_limit = match focus {
        "minimal" => cfg.seed_count.0,
        "deep" => cfg.seed_count.2,
        _ => cfg.seed_count.1,
    };

    // Step 1: FTS-only seeding (no AI provider in the Rust server).
    let tokens = tokenize_description(task);
    if tokens.is_empty() {
        return Ok(empty_result(task, intent));
    }
    // Prefix-match each token and OR the terms: the FTS tokenizer keeps
    // camelCase / snake_case symbols as single tokens (`SnakeGame` ->
    // `snakegame`), so exact quoted queries for natural-language words like
    // `snake`, `game` or `handleKey` match nothing.
    let fts_query = tokens
        .iter()
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let drop_module_wrappers = !query_wants_module_wrappers(task);
    let fts_rows: Vec<(i64, String, f64)> = {
        let sql = "SELECT s.id AS symbolId, s.name AS name, rank FROM symbols_fts fts \
            JOIN symbols s ON s.id = fts.rowid \
            WHERE symbols_fts MATCH ? ORDER BY rank LIMIT ?";
        let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
        let mapped = stmt
            .query_map(rusqlite::params![fts_query, (seed_limit * 3) as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(2)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for row in mapped {
            let row = row.map_err(TraceError::db)?;
            if drop_module_wrappers && is_synthetic_module_wrapper(&row.1) {
                continue;
            }
            out.push(row);
        }
        out
    };
    let mut seeds: Vec<Seed> = if fts_rows.is_empty() {
        Vec::new()
    } else {
        let min_rank = fts_rows.iter().map(|r| r.2).fold(f64::INFINITY, f64::min);
        let max_rank = fts_rows
            .iter()
            .map(|r| r.2)
            .fold(f64::NEG_INFINITY, f64::max);
        let spread = if max_rank - min_rank == 0.0 {
            1.0
        } else {
            max_rank - min_rank
        };
        fts_rows
            .into_iter()
            .take(seed_limit)
            .map(|(symbol_id, _name, rank)| Seed {
                symbol_id,
                score: 1.0 - (rank - min_rank) / spread,
            })
            .collect()
    };
    // Sparse-hit supplement / zero-hit fallback: add top-level definitions from
    // code files so natural-language tasks (multi-word, non-English, or naming
    // concepts rather than symbols) still get a compact repo overview instead
    // of an empty stub.
    let supplement_target = seed_limit.min(OVERVIEW_MIN_SEEDS);
    if seeds.len() < supplement_target {
        let existing: HashSet<i64> = seeds.iter().map(|s| s.symbol_id).collect();
        for seed in overview_seeds(conn, seed_limit)? {
            if seeds.len() >= supplement_target {
                break;
            }
            if existing.contains(&seed.symbol_id) {
                continue;
            }
            seeds.push(seed);
        }
    }
    if seeds.is_empty() {
        return Ok(empty_result(task, intent));
    }

    // Step 2: resolve node ids for seeds.
    let seed_sym_ids: Vec<i64> = seeds.iter().map(|s| s.symbol_id).collect();
    let seed_node_map = store::get_node_ids_for_symbols(conn, &seed_sym_ids)?;
    let seed_node_ids: Vec<i64> = seeds
        .iter()
        .filter_map(|s| seed_node_map.get(&s.symbol_id).copied())
        .collect();

    // Step 3: multi-hop graph walk.
    let (walked_order, visited) =
        walk_graph(conn, &seed_node_ids, cfg.graph_depth, cfg.priority_edges)?;

    // Step 4: resolve walked nodes to symbols + files.
    let node_refs_rows = store::get_node_refs_rows(conn, &walked_order)?;
    let symbol_ref_ids: Vec<i64> = node_refs_rows
        .iter()
        .filter(|r| r.node_type == "symbol")
        .map(|r| r.ref_id)
        .collect();
    let mut symbol_node_ids: HashMap<i64, i64> = HashMap::new();
    let node_refs: HashMap<i64, (String, i64)> = node_refs_rows
        .into_iter()
        .map(|r| {
            if r.node_type == "symbol" {
                symbol_node_ids.insert(r.ref_id, r.id);
            }
            (r.id, (r.node_type, r.ref_id))
        })
        .collect();
    let symbol_rows = store::get_symbols_by_ids(conn, &symbol_ref_ids)?;
    let file_ids: Vec<i64> = symbol_rows
        .iter()
        .map(|s| s.file_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let symbol_map: HashMap<i64, SymbolRow> = symbol_rows.into_iter().map(|s| (s.id, s)).collect();
    let file_map: HashMap<i64, FileRow> = store::get_files_by_ids(conn, &file_ids)?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();

    // Step 5: PageRank (edge-count-cached on the store).
    let max_pr = pagerank.values().copied().fold(0.001f64, f64::max);
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);

    // Step 6: classify + score.
    let mut entries: Vec<ScoredEntry> = Vec::new();
    let mut seen_sym_ids: HashSet<i64> = HashSet::new();
    let seed_score_by_id: HashMap<i64, f64> =
        seeds.iter().map(|s| (s.symbol_id, s.score)).collect();
    let non_code_languages: HashSet<&str> = [
        "markdown", "yaml", "json", "toml", "xml", "html", "csv", "text", "ini",
    ]
    .into_iter()
    .collect();

    for node_id in &walked_order {
        let Some(info) = visited.get(node_id) else {
            continue;
        };
        let Some((node_type, ref_id)) = node_refs.get(node_id) else {
            continue;
        };
        if node_type != "symbol" {
            continue;
        }
        let Some(sym) = symbol_map.get(ref_id) else {
            continue;
        };
        if drop_module_wrappers && is_synthetic_module_wrapper(&sym.name) {
            continue;
        }
        if !seen_sym_ids.insert(sym.id) {
            continue;
        }
        let Some(file) = file_map.get(&sym.file_id) else {
            continue;
        };
        let section = if info.depth == 0 {
            "primary"
        } else if info.edge_type == "test_covers" {
            "tests"
        } else if TYPE_EDGES.contains(&info.edge_type.as_str()) {
            "types"
        } else if info.direction == "outgoing" {
            "dependencies"
        } else {
            "callers"
        };
        let relevance = seed_score_by_id.get(&sym.id).copied().unwrap_or(0.3);
        let pr = pagerank.get(node_id).copied().unwrap_or(0.0) / max_pr;
        let recency = compute_recency(&file.indexed_at, now_secs);
        let bonus = type_bonus(&sym.kind);
        let mut score = hybrid_score(relevance, pr, recency, bonus);
        if let Some(lang) = file.language.as_deref() {
            if non_code_languages.contains(lang.to_lowercase().as_str()) {
                score *= 0.2;
            }
        }
        if info.depth > 0 {
            score *= 1.0 / (1.0 + 0.3 * info.depth as f64);
        }
        entries.push(ScoredEntry {
            symbol: sym.clone(),
            file: file.clone(),
            score,
            section,
        });
    }

    // Freshness signal: stale/edited indexed sources rank slightly below
    // fresh ones. Files are stat'ed at most once per unique file id.
    let mut freshness_by_file: HashMap<i64, &'static str> = HashMap::new();
    for entry in &mut entries {
        let level = *freshness_by_file
            .entry(entry.file.id)
            .or_insert_with(|| compute_file_freshness(root, &entry.file));
        entry.score *= freshness_multiplier(level);
    }

    // Step 7: test coverage discovery and signals. Only incoming test_covers
    // edges targeting primary/dependency nodes are queried, so call/import
    // edge volume does not affect this step.
    if include_tests {
        let node_ids: Vec<i64> = entries
            .iter()
            .filter(|e| e.section == "primary" || e.section == "dependencies")
            .filter_map(|e| symbol_node_ids.get(&e.symbol.id).copied())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if !node_ids.is_empty() {
            let mut test_pairs = store::get_incoming_test_cover_pairs(conn, &node_ids)?;
            if !test_pairs.is_empty() {
                test_pairs.sort_unstable();
                let covered_targets: HashSet<i64> =
                    test_pairs.iter().map(|(_, target)| *target).collect();

                // Covered symbols get a modest relevance boost.
                let boost = 1.0 + TEST_COVERAGE_BOOST;
                for entry in &mut entries {
                    if entry.section != "tests"
                        && symbol_node_ids
                            .get(&entry.symbol.id)
                            .is_some_and(|node| covered_targets.contains(node))
                    {
                        entry.score *= boost;
                    }
                }

                let mut best_target_by_node: HashMap<i64, f64> = HashMap::new();
                for entry in &entries {
                    if let Some(node) = symbol_node_ids.get(&entry.symbol.id) {
                        if covered_targets.contains(node) {
                            best_target_by_node
                                .entry(*node)
                                .and_modify(|best| *best = best.max(entry.score))
                                .or_insert(entry.score);
                        }
                    }
                }
                let mut source_best_by_node: HashMap<i64, f64> = HashMap::new();
                for (source, target) in &test_pairs {
                    if let Some(target_score) = best_target_by_node.get(target) {
                        source_best_by_node
                            .entry(*source)
                            .and_modify(|best| *best = best.max(*target_score))
                            .or_insert(*target_score);
                    }
                }
                let mut test_node_ids: Vec<i64> = source_best_by_node.keys().copied().collect();
                test_node_ids.sort_unstable();
                if !test_node_ids.is_empty() {
                    let test_refs_rows = store::get_node_refs_rows(conn, &test_node_ids)?;
                    let mut source_node_by_symbol: HashMap<i64, i64> = HashMap::new();
                    for row in &test_refs_rows {
                        if row.node_type == "symbol" {
                            source_node_by_symbol.entry(row.ref_id).or_insert(row.id);
                        }
                    }
                    let test_sym_ids: Vec<i64> = source_node_by_symbol.keys().copied().collect();
                    let mut test_syms_rows = store::get_symbols_by_ids(conn, &test_sym_ids)?;
                    test_syms_rows.sort_by(|a, b| a.symbol_id.cmp(&b.symbol_id));
                    let test_file_ids: Vec<i64> = test_syms_rows
                        .iter()
                        .map(|s| s.file_id)
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .collect();
                    let test_files: HashMap<i64, FileRow> =
                        store::get_files_by_ids(conn, &test_file_ids)?
                            .into_iter()
                            .map(|f| (f.id, f))
                            .collect();
                    for sym in test_syms_rows {
                        if !seen_sym_ids.insert(sym.id) {
                            continue;
                        }
                        let Some(file) = test_files.get(&sym.file_id) else {
                            continue;
                        };
                        let recency = compute_recency(&file.indexed_at, now_secs);
                        let base_score = hybrid_score(0.2, 0.0, recency, 0.5) * 0.8;
                        let linked_score = source_node_by_symbol
                            .get(&sym.id)
                            .and_then(|node| source_best_by_node.get(node))
                            .map(|best| best * TEST_LINK_WEIGHT)
                            .unwrap_or(0.0);
                        let score = base_score.max(linked_score)
                            * freshness_multiplier(compute_file_freshness(root, file));
                        entries.push(ScoredEntry {
                            symbol: sym,
                            file: file.clone(),
                            score,
                            section: "tests",
                        });
                    }
                }
            }
        }
    }

    // Step 8: split entries into sections in walk order (no source reads yet).
    let mut section_primary: Vec<usize> = Vec::new();
    let mut section_dependencies: Vec<usize> = Vec::new();
    let mut section_callers: Vec<usize> = Vec::new();
    let mut section_tests: Vec<usize> = Vec::new();
    let mut section_types: Vec<usize> = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        match entry.section {
            "primary" => section_primary.push(idx),
            "dependencies" => section_dependencies.push(idx),
            "callers" => section_callers.push(idx),
            "tests" => section_tests.push(idx),
            _ => section_types.push(idx),
        }
    }

    // Step 9: budget split + lazy source assembly. Sources are opened, read
    // and UTF-16-sliced only when the budgeted packer actually visits an entry.
    let weight_sum = cfg.weights.0 + cfg.weights.1 + cfg.weights.2 + cfg.weights.3;
    let test_ratio = if include_tests {
        (1.0 - weight_sum).max(0.0)
    } else {
        0.0
    };
    let main_budget = (token_budget * (1.0 - test_ratio)).floor();
    let test_budget = token_budget - main_budget;
    let counts = [
        section_primary.len(),
        section_dependencies.len(),
        section_callers.len(),
        section_types.len(),
    ];
    let budgets = section_budgets(counts, cfg.weights, main_budget);
    let mut reader = SourceReader::new(root);
    let primary_outcome = assemble_section(&entries, section_primary, budgets[0], &mut reader);
    let dependencies_outcome =
        assemble_section(&entries, section_dependencies, budgets[1], &mut reader);
    let callers_outcome = assemble_section(&entries, section_callers, budgets[2], &mut reader);
    let types_outcome = assemble_section(&entries, section_types, budgets[3], &mut reader);
    let tests_outcome = assemble_section(
        &entries,
        section_tests,
        (test_budget * 1.0).floor() as i64,
        &mut reader,
    );
    let total_tokens = primary_outcome.total_tokens
        + dependencies_outcome.total_tokens
        + callers_outcome.total_tokens
        + types_outcome.total_tokens
        + tests_outcome.total_tokens;
    let truncated = primary_outcome.truncated
        || dependencies_outcome.truncated
        || callers_outcome.truncated
        || types_outcome.truncated
        || tests_outcome.truncated;

    // Step 10: build result.
    let mut entry_by_symbol_id: HashMap<String, usize> = HashMap::new();
    for (idx, e) in entries.iter().enumerate() {
        entry_by_symbol_id
            .entry(e.symbol.symbol_id.clone())
            .or_insert(idx);
    }
    let map_items = |items: &[AssembledItem]| -> Vec<Value> {
        items
            .iter()
            .map(|ai| {
                let entry = entry_by_symbol_id
                    .get(&ai.id)
                    .and_then(|idx| entries.get(*idx));
                let mut m = Map::new();
                m.insert("symbolId".into(), json!(ai.id));
                m.insert(
                    "name".into(),
                    json!(entry
                        .map(|e| e.symbol.name.clone())
                        .unwrap_or_else(|| ai.id.clone())),
                );
                m.insert(
                    "kind".into(),
                    json!(entry
                        .map(|e| e.symbol.kind.clone())
                        .unwrap_or_else(|| "unknown".to_string())),
                );
                m.insert(
                    "fqn".into(),
                    json!(entry.and_then(|e| e.symbol.fqn.clone())),
                );
                m.insert(
                    "filePath".into(),
                    json!(entry.map(|e| e.file.path.clone()).unwrap_or_default()),
                );
                m.insert("score".into(), common::num(ai.score));
                m.insert("detail".into(), json!(ai.detail));
                m.insert("content".into(), json!(ai.content));
                m.insert("tokens".into(), json!(ai.tokens));
                Value::Object(m)
            })
            .collect()
    };

    let payload = json!({
        "task": task,
        "intent": intent,
        "sections": {
            "primary": map_items(&primary_outcome.items),
            "dependencies": map_items(&dependencies_outcome.items),
            "callers": map_items(&callers_outcome.items),
            "tests": map_items(&tests_outcome.items),
            "types": map_items(&types_outcome.items),
        },
        "totalTokens": total_tokens,
        "truncated": truncated,
        "seedCount": seeds.len(),
        "graphNodesExplored": visited.len(),
    });
    Ok(payload)
}

fn walk_graph(
    conn: &Connection,
    seed_node_ids: &[i64],
    max_depth: i64,
    priority_edges: &[&str],
) -> Result<(Vec<i64>, HashMap<i64, WalkInfo>)> {
    let mut order: Vec<i64> = Vec::new();
    let mut visited: HashMap<i64, WalkInfo> = HashMap::new();
    for id in seed_node_ids {
        if !visited.contains_key(id) {
            order.push(*id);
            visited.insert(
                *id,
                WalkInfo {
                    depth: 0,
                    edge_type: "seed".to_string(),
                    direction: "outgoing",
                },
            );
        }
    }
    let mut frontier: Vec<i64> = seed_node_ids.to_vec();
    for depth in 1..=max_depth {
        if frontier.is_empty() {
            break;
        }
        let edges: Vec<EdgeWithPivot> = store::get_edges_for_nodes_batch(conn, &frontier)?;
        let mut next_frontier: Vec<i64> = Vec::new();
        for ewp in edges {
            if !priority_edges.contains(&ewp.edge.edge_type_name.as_str()) {
                continue;
            }
            let pivot = ewp.pivot_node_id;
            let outgoing = pivot == ewp.edge.source_node_id;
            let other = if outgoing {
                ewp.edge.target_node_id
            } else {
                ewp.edge.source_node_id
            };
            if visited.contains_key(&other) {
                continue;
            }
            order.push(other);
            visited.insert(
                other,
                WalkInfo {
                    depth,
                    edge_type: ewp.edge.edge_type_name.clone(),
                    direction: if outgoing { "outgoing" } else { "incoming" },
                },
            );
            next_frontier.push(other);
        }
        frontier = next_frontier;
    }
    Ok((order, visited))
}

fn section_budgets(
    counts: [usize; 4],
    weights: (f64, f64, f64, f64),
    total_budget: f64,
) -> [i64; 4] {
    let weights = [weights.0, weights.1, weights.2, weights.3];
    let mut surplus_weight = 0.0;
    let mut active_weight = 0.0;
    for i in 0..4 {
        if counts[i] == 0 {
            surplus_weight += weights[i];
        } else {
            active_weight += weights[i];
        }
    }
    let mut effective = [0.0f64; 4];
    for i in 0..4 {
        if counts[i] == 0 {
            effective[i] = 0.0;
        } else if active_weight > 0.0 {
            effective[i] = weights[i] + surplus_weight * (weights[i] / active_weight);
        }
    }
    let mut budgets = [0i64; 4];
    for i in 0..4 {
        budgets[i] = (total_budget * effective[i]).floor() as i64;
    }
    budgets
}

struct SectionOutcome {
    items: Vec<AssembledItem>,
    total_tokens: i64,
    truncated: bool,
}

fn assemble_section(
    entries: &[ScoredEntry],
    mut indices: Vec<usize>,
    token_budget: i64,
    reader: &mut SourceReader<'_>,
) -> SectionOutcome {
    indices.sort_by(|a, b| {
        entries[*b]
            .score
            .partial_cmp(&entries[*a].score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut items = Vec::new();
    let mut total_tokens = 0i64;
    let mut truncated = false;
    for idx in indices {
        let remaining = token_budget - total_tokens;
        if remaining <= 0 {
            truncated = true;
            break;
        }
        if let Some(assembled) = try_assemble_entry(&entries[idx], remaining, reader) {
            total_tokens += assembled.tokens;
            items.push(assembled);
        } else {
            truncated = true;
        }
    }
    SectionOutcome {
        items,
        total_tokens,
        truncated,
    }
}

fn entry_metadata(entry: &ScoredEntry, name: &str) -> String {
    format!("[{}] {} ({})", entry.symbol.kind, name, entry.file.path)
}

fn try_assemble_entry(
    entry: &ScoredEntry,
    remaining: i64,
    reader: &mut SourceReader<'_>,
) -> Option<AssembledItem> {
    let name = entry.symbol.fqn.as_deref().unwrap_or(&entry.symbol.name);
    // `[kind] name (path)` = kind + name + path + 6 punctuation units.
    let metadata_units =
        utf16_len(&entry.symbol.kind) + utf16_len(name) + utf16_len(&entry.file.path) + 6;
    let signature = entry.symbol.signature.as_deref().filter(|s| !s.is_empty());
    let signature_units = signature.map(utf16_len);
    // Lower bounds ignore the body/omission suffix and keep only the minimal
    // content each detail level can produce. If even the minimum exceeds the
    // remaining budget the source file never needs to be opened.
    let full_may_fit = tokens_for_units(metadata_units + 1 + 1) <= remaining;
    let degraded_may_fit = signature_units
        .is_some_and(|units| tokens_for_units(metadata_units + 1 + units) <= remaining);

    let mut source: Option<Option<String>> = None;
    if full_may_fit || degraded_may_fit {
        source = Some(reader.read_symbol(&entry.symbol, &entry.file));
    }

    if full_may_fit {
        if let Some(source) = source
            .as_ref()
            .and_then(|s| s.as_deref())
            .filter(|s| !s.is_empty())
        {
            let tokens = tokens_for_units(metadata_units + 1 + utf16_len(source));
            if tokens <= remaining {
                let metadata = entry_metadata(entry, name);
                let content = format!("{metadata}\n{source}");
                return Some(AssembledItem {
                    id: entry.symbol.symbol_id.clone(),
                    score: entry.score,
                    detail: "full".into(),
                    content,
                    tokens,
                });
            }
        }
    }
    if degraded_may_fit {
        if let Some(signature) = signature {
            let omitted = match source
                .as_ref()
                .and_then(|s| s.as_deref())
                .filter(|s| !s.is_empty())
            {
                Some(source) => format!(
                    "\n[body omitted — {} tokens, over this section's budget]",
                    estimate_tokens(source)
                ),
                None => String::new(),
            };
            let tokens = tokens_for_units(
                metadata_units + 1 + signature_units.unwrap_or(0) + utf16_len(&omitted),
            );
            if tokens <= remaining {
                let metadata = entry_metadata(entry, name);
                let content = format!("{metadata}\n{signature}{omitted}");
                return Some(AssembledItem {
                    id: entry.symbol.symbol_id.clone(),
                    score: entry.score,
                    detail: "no_source".into(),
                    content,
                    tokens,
                });
            }
        }
    }
    if let Some(signature) = signature {
        let tokens = tokens_for_units(signature_units.unwrap_or(0));
        if tokens <= remaining {
            return Some(AssembledItem {
                id: entry.symbol.symbol_id.clone(),
                score: entry.score,
                detail: "signature_only".into(),
                content: signature.to_string(),
                tokens,
            });
        }
    }
    None
}

struct SourceReader<'a> {
    root: &'a Path,
    files: HashMap<i64, Option<String>>,
}

impl<'a> SourceReader<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            files: HashMap::new(),
        }
    }

    fn read_symbol(&mut self, symbol: &SymbolRow, file: &FileRow) -> Option<String> {
        if file.gitignored != 0 && !super::resolve::is_env_file(&file.path) {
            return Some("[content hidden — file is gitignored]".to_string());
        }
        if symbol.byte_end <= symbol.byte_start || symbol.byte_start < 0 {
            return Some(String::new());
        }
        let root = self.root;
        let content = self
            .files
            .entry(file.id)
            .or_insert_with(|| {
                std::fs::read(root.join(&file.path))
                    .ok()
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            })
            .as_deref()?;
        Some(super::resolve::slice_utf16_source_fast(
            content,
            symbol.byte_start,
            symbol.byte_end,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::navigation::context_bundle::{assemble_structured, CtxItem};
    use crate::tools::navigation::resolve::slice_utf16_source_fast;
    use trace_testkit::TempDir;

    fn file_row(id: i64, path: &str, gitignored: i64) -> FileRow {
        FileRow {
            id,
            path: path.to_string(),
            language: Some("typescript".to_string()),
            framework_role: None,
            status: None,
            content_hash: None,
            byte_length: None,
            indexed_at: "2026-01-01 00:00:00".to_string(),
            metadata: None,
            workspace: None,
            gitignored,
            mtime_ms: None,
        }
    }

    fn symbol_row(
        id: i64,
        file_id: i64,
        symbol_id: &str,
        start: i64,
        end: i64,
        signature: Option<&str>,
    ) -> SymbolRow {
        let name = symbol_id
            .rsplit("::")
            .next()
            .unwrap_or(symbol_id)
            .split('#')
            .next()
            .unwrap_or(symbol_id)
            .to_string();
        SymbolRow {
            id,
            file_id,
            symbol_id: symbol_id.to_string(),
            name: name.clone(),
            kind: "function".to_string(),
            fqn: Some(format!("mod::{name}")),
            parent_id: None,
            signature: signature.map(str::to_string),
            summary: None,
            byte_start: start,
            byte_end: end,
            line_start: Some(1),
            line_end: Some(2),
            metadata: None,
            cyclomatic: None,
            max_nesting: None,
            param_count: None,
        }
    }

    fn unit_span(text: &str, needle: &str) -> (i64, i64) {
        let byte_start = text.find(needle).expect("needle present");
        let byte_end = byte_start + needle.len();
        (
            trace_store::offset::utf8_byte_to_utf16_offset(text, byte_start) as i64,
            trace_store::offset::utf8_byte_to_utf16_offset(text, byte_end) as i64,
        )
    }

    fn eager_read(root: &Path, symbol: &SymbolRow, file: &FileRow) -> Option<String> {
        if file.gitignored != 0 && !super::super::resolve::is_env_file(&file.path) {
            return Some("[content hidden — file is gitignored]".to_string());
        }
        if symbol.byte_end <= symbol.byte_start || symbol.byte_start < 0 {
            return Some(String::new());
        }
        let bytes = std::fs::read(root.join(&file.path)).ok()?;
        let content = String::from_utf8_lossy(&bytes);
        Some(trace_store::offset::slice_utf16_source(
            &content,
            symbol.byte_start,
            symbol.byte_end,
        ))
    }

    fn eager_assemble_section(
        root: &Path,
        entries: &[ScoredEntry],
        indices: &[usize],
        budget: i64,
    ) -> (Vec<AssembledItem>, i64, bool) {
        let items: Vec<CtxItem> = indices
            .iter()
            .map(|&idx| {
                let entry = &entries[idx];
                let metadata = format!(
                    "[{}] {} ({})",
                    entry.symbol.kind,
                    entry.symbol.fqn.as_deref().unwrap_or(&entry.symbol.name),
                    entry.file.path
                );
                CtxItem {
                    id: entry.symbol.symbol_id.clone(),
                    score: entry.score,
                    source: eager_read(root, &entry.symbol, &entry.file),
                    signature: entry.symbol.signature.clone(),
                    metadata,
                }
            })
            .collect();
        let outcome = assemble_structured(
            items,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            budget as f64,
            Some((1.0, 0.0, 0.0, 0.0)),
            false,
            false,
        );
        (outcome.primary, outcome.total_tokens, outcome.truncated)
    }

    fn assert_same_outcome(
        label: &str,
        lazy: &SectionOutcome,
        eager: &(Vec<AssembledItem>, i64, bool),
    ) {
        assert_eq!(lazy.total_tokens, eager.1, "{label}: total tokens");
        assert_eq!(lazy.truncated, eager.2, "{label}: truncated");
        assert_eq!(lazy.items.len(), eager.0.len(), "{label}: item count");
        for (l, e) in lazy.items.iter().zip(eager.0.iter()) {
            assert_eq!(l.id, e.id, "{label}: id");
            assert_eq!(l.detail, e.detail, "{label}: detail for {}", e.id);
            assert_eq!(l.content, e.content, "{label}: content for {}", e.id);
            assert_eq!(l.tokens, e.tokens, "{label}: tokens for {}", e.id);
            assert_eq!(l.score.to_bits(), e.score.to_bits(), "{label}: score");
        }
    }

    fn build_fixture_entries(tmp: &TempDir) -> Vec<ScoredEntry> {
        let unicode = "// café 😀\nexport function alpha() { return 1; }\nexport function beta() { return 2; }\n";
        let ascii = "export function gamma() {\n  return 3;\n}\nexport function delta() {\n  return 4;\n}\n";
        let small = "export const tiny = 1;\n";
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/uni.ts"), unicode).unwrap();
        std::fs::write(tmp.path().join("src/ascii.ts"), ascii).unwrap();
        std::fs::write(tmp.path().join("src/tiny.ts"), small).unwrap();
        std::fs::write(
            tmp.path().join("src/secret.ts"),
            "export function secret() {}\n",
        )
        .unwrap();
        // File row exists but the file is absent from disk.
        let (a_start, a_end) = unit_span(unicode, "export function alpha() { return 1; }");
        let (b_start, b_end) = unit_span(unicode, "export function beta() { return 2; }");
        let (g_start, g_end) = unit_span(ascii, "export function gamma() {\n  return 3;\n}");
        let (d_start, d_end) = unit_span(ascii, "export function delta() {\n  return 4;\n}");
        let (t_start, t_end) = unit_span(small, "export const tiny = 1;");
        let rows = vec![
            (
                file_row(1, "src/uni.ts", 0),
                symbol_row(
                    1,
                    1,
                    "src/uni.ts::alpha#function",
                    a_start,
                    a_end,
                    Some("function alpha(): number"),
                ),
                0.95,
            ),
            (
                file_row(1, "src/uni.ts", 0),
                symbol_row(
                    2,
                    1,
                    "src/uni.ts::beta#function",
                    b_start,
                    b_end,
                    Some("function beta(): number"),
                ),
                0.95,
            ),
            (
                file_row(2, "src/ascii.ts", 0),
                symbol_row(
                    3,
                    2,
                    "src/ascii.ts::gamma#function",
                    g_start,
                    g_end,
                    Some("function gamma(): number"),
                ),
                0.9,
            ),
            (
                file_row(2, "src/ascii.ts", 0),
                symbol_row(4, 2, "src/ascii.ts::delta#function", d_start, d_end, None),
                0.8,
            ),
            (
                file_row(3, "src/tiny.ts", 0),
                symbol_row(
                    5,
                    3,
                    "src/tiny.ts::tiny#const",
                    t_start,
                    t_end,
                    Some("const tiny = 1"),
                ),
                0.7,
            ),
            (
                file_row(4, "src/missing.ts", 0),
                symbol_row(
                    6,
                    4,
                    "src/missing.ts::ghost#function",
                    0,
                    10,
                    Some("function ghost()"),
                ),
                0.6,
            ),
            (
                file_row(5, "src/secret.ts", 1),
                symbol_row(
                    7,
                    5,
                    "src/secret.ts::secret#function",
                    0,
                    30,
                    Some("function secret()"),
                ),
                0.5,
            ),
            (
                file_row(3, "src/tiny.ts", 0),
                symbol_row(8, 3, "src/tiny.ts::empty_span#function", 5, 5, Some("x")),
                0.4,
            ),
            (
                file_row(2, "src/ascii.ts", 0),
                symbol_row(
                    9,
                    2,
                    "src/ascii.ts::empty_sig#function",
                    g_start,
                    g_end,
                    Some(""),
                ),
                0.3,
            ),
        ];
        rows.into_iter()
            .map(|(file, symbol, score)| ScoredEntry {
                symbol,
                file,
                score,
                section: "primary",
            })
            .collect()
    }

    #[test]
    fn slice_utf16_fast_matches_reference_for_every_boundary() {
        let samples = [
            "",
            "plain ascii source\nfunction f() {}\n",
            "export async function greet() {\n  // café 😀 中文\n  return 'héllo 🌍';\n}\n",
            "😀😀a😀",
        ];
        for text in samples {
            let units = text.encode_utf16().count() as i64;
            for start in -1..=units + 2 {
                for end in -1..=units + 2 {
                    assert_eq!(
                        slice_utf16_source_fast(text, start, end),
                        trace_store::offset::slice_utf16_source(text, start, end),
                        "slice({start}, {end}) of {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn lazy_budgeted_assembly_matches_eager_reference() {
        let tmp = TempDir::new("task-context-lazy-parity");
        let entries = build_fixture_entries(&tmp);
        let indices: Vec<usize> = (0..entries.len()).collect();
        for budget in [
            0i64, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 300, 800, 5000, 100_000,
        ] {
            let mut reader = SourceReader::new(tmp.path());
            let lazy = assemble_section(&entries, indices.clone(), budget, &mut reader);
            let eager = eager_assemble_section(tmp.path(), &entries, &indices, budget);
            assert_same_outcome(&format!("budget={budget}"), &lazy, &eager);
        }
    }

    #[test]
    fn exact_budget_exhaustion_skips_further_file_reads() {
        let tmp = TempDir::new("task-context-lazy-reads");
        let entries = build_fixture_entries(&tmp);
        let indices: Vec<usize> = (0..entries.len()).collect();
        let top = entries
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                a.score
                    .partial_cmp(&b.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(idx, _)| idx)
            .unwrap();
        let entry = &entries[top];
        let metadata = format!(
            "[{}] {} ({})",
            entry.symbol.kind,
            entry.symbol.fqn.as_deref().unwrap_or(&entry.symbol.name),
            entry.file.path
        );
        let source = eager_read(tmp.path(), &entry.symbol, &entry.file).unwrap();
        let budget = estimate_tokens(&format!("{metadata}\n{source}"));
        let mut reader = SourceReader::new(tmp.path());
        let lazy = assemble_section(&entries, indices, budget, &mut reader);
        assert_eq!(lazy.total_tokens, budget);
        assert_eq!(lazy.items.len(), 1);
        assert_eq!(lazy.items[0].detail, "full");
        assert!(lazy.truncated);
        // Every remaining entry belongs to a file that must not have been opened.
        assert_eq!(reader.files.len(), 1, "opened {:?}", reader.files.keys());
    }

    #[test]
    fn recency_is_unit_clamped_and_freshness_penalizes_stale_files() {
        let now = 1_800_000_000.0f64;
        assert_eq!(compute_recency("2999-01-01 00:00:00", now), 1.0);
        assert_eq!(compute_recency("2000-01-01 00:00:00", now), 0.0);
        assert_eq!(freshness_multiplier("fresh"), 1.0);
        assert!(freshness_multiplier("edited_uncommitted") < 1.0);
        assert!(freshness_multiplier("stale_index") < freshness_multiplier("edited_uncommitted"));
    }

    #[test]
    fn synthetic_module_wrapper_is_filtered_but_contained_symbol_kept() {
        let tmp = TempDir::from_fixture("task-context-py-module", "wp-c");
        trace_testkit::write_file(
            tmp.path(),
            "src/checkout_flow.py",
            "from orders import apply_discount\n\ndef checkout_total(cents):\n    return apply_discount(cents, 10)\n\ncheckout_total(100)\n",
        );
        trace_index::index_repository(&trace_index::IndexOptions::new(tmp.path(), tmp.db_path()))
            .unwrap();
        let mut options = crate::ServerOptions::from_env();
        options.preset = Some("full".to_string());
        let server = crate::Server::with_options(tmp.path(), tmp.db_path(), options).unwrap();
        let payload = server
            .call_tool(
                "get_task_context",
                serde_json::json!({
                    "task": "fix checkout discount total flow",
                    "token_budget": 1500
                }),
            )
            .unwrap();
        let rendered = payload.to_string();
        assert!(
            !rendered.contains("<module>"),
            "synthetic module wrapper leaked into context: {rendered}"
        );
        assert!(
            rendered.contains("checkout_total"),
            "contained function missing: {rendered}"
        );
    }
}
