// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_task_context` — task-start context engine: intent classification, FTS5
//! seeding, multi-hop graph walk, test coverage discovery, scoring and
//! structured token-budget assembly.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{json, Map, Value};

use trace_core::{FileRow, Result, SymbolRow, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common::{self, strip_nulls};
use super::context_bundle::{assemble_structured, AssembledItem, CtxItem};
use super::store::{self, EdgeWithPivot};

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
    (1.0 - age_days / 30.0).max(0.0)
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
        let mut output = compute_task_context(
            conn,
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
            let md =
                common::render_sections_markdown(Some(&format!("Task context: {task}")), None, &[]);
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
    root: &std::path::Path,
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
    let fts_query = tokens
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let fts_rows: Vec<(i64, f64)> = {
        let sql = "SELECT s.id AS symbolId, rank FROM symbols_fts fts \
            JOIN symbols s ON s.id = fts.rowid \
            WHERE symbols_fts MATCH ? ORDER BY rank LIMIT ?";
        let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
        let mapped = stmt
            .query_map(rusqlite::params![fts_query, (seed_limit * 3) as i64], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for row in mapped {
            out.push(row.map_err(TraceError::db)?);
        }
        out
    };
    if fts_rows.is_empty() {
        return Ok(empty_result(task, intent));
    }
    let min_rank = fts_rows.iter().map(|r| r.1).fold(f64::INFINITY, f64::min);
    let max_rank = fts_rows
        .iter()
        .map(|r| r.1)
        .fold(f64::NEG_INFINITY, f64::max);
    let spread = if max_rank - min_rank == 0.0 {
        1.0
    } else {
        max_rank - min_rank
    };
    let seeds: Vec<Seed> = fts_rows
        .into_iter()
        .take(seed_limit)
        .map(|(symbol_id, rank)| Seed {
            symbol_id,
            score: 1.0 - (rank - min_rank) / spread,
        })
        .collect();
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
    let node_refs: HashMap<i64, (String, i64)> = node_refs_rows
        .into_iter()
        .map(|r| (r.id, (r.node_type, r.ref_id)))
        .collect();
    let symbol_rows = store::get_symbols_by_ids(conn, &symbol_ref_ids)?;
    let symbol_map: HashMap<i64, SymbolRow> =
        symbol_rows.iter().map(|s| (s.id, s.clone())).collect();
    let file_ids: Vec<i64> = symbol_rows
        .iter()
        .map(|s| s.file_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let file_map: HashMap<i64, FileRow> = store::get_files_by_ids(conn, &file_ids)?
        .into_iter()
        .map(|f| (f.id, f))
        .collect();

    // Step 5: PageRank.
    let pagerank = store::compute_pagerank(conn)?;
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

    // Step 7: test coverage discovery.
    if include_tests {
        let primary_and_dep: Vec<&ScoredEntry> = entries
            .iter()
            .filter(|e| e.section == "primary" || e.section == "dependencies")
            .collect();
        let unresolved: Vec<i64> = primary_and_dep
            .iter()
            .filter(|e| !seed_node_map.contains_key(&e.symbol.id))
            .map(|e| e.symbol.id)
            .collect();
        let extra_map = if unresolved.is_empty() {
            HashMap::new()
        } else {
            store::get_node_ids_for_symbols(conn, &unresolved)?
        };
        let node_ids: Vec<i64> = primary_and_dep
            .iter()
            .filter_map(|e| {
                seed_node_map
                    .get(&e.symbol.id)
                    .or_else(|| extra_map.get(&e.symbol.id))
                    .copied()
            })
            .collect();
        if !node_ids.is_empty() {
            let test_edges = store::get_edges_for_nodes_batch(conn, &node_ids)?;
            let mut test_node_ids: Vec<i64> = Vec::new();
            let mut test_node_seen: HashSet<i64> = HashSet::new();
            for ewp in &test_edges {
                if ewp.edge.edge_type_name != "test_covers" {
                    continue;
                }
                let test_node_id = ewp.edge.source_node_id;
                if !seen_sym_ids.contains(&test_node_id) && test_node_seen.insert(test_node_id) {
                    test_node_ids.push(test_node_id);
                }
            }
            if !test_node_ids.is_empty() {
                let test_refs_rows = store::get_node_refs_rows(conn, &test_node_ids)?;
                let test_sym_ids: Vec<i64> = test_refs_rows
                    .iter()
                    .filter(|r| r.node_type == "symbol")
                    .map(|r| r.ref_id)
                    .collect();
                let test_syms_rows = store::get_symbols_by_ids(conn, &test_sym_ids)?;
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
                    let score = hybrid_score(0.2, 0.0, recency, 0.5) * 0.8;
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

    // Step 8: build context items per section.
    let mut section_primary: Vec<CtxItem> = Vec::new();
    let mut section_dependencies: Vec<CtxItem> = Vec::new();
    let mut section_callers: Vec<CtxItem> = Vec::new();
    let mut section_tests: Vec<CtxItem> = Vec::new();
    let mut section_types: Vec<CtxItem> = Vec::new();
    for entry in &entries {
        let metadata = format!(
            "[{}] {} ({})",
            entry.symbol.kind,
            entry.symbol.fqn.as_deref().unwrap_or(&entry.symbol.name),
            entry.file.path
        );
        let source = read_byte_range(root, &entry.symbol, &entry.file);
        let item = CtxItem {
            id: entry.symbol.symbol_id.clone(),
            score: entry.score,
            source,
            signature: entry.symbol.signature.clone(),
            metadata,
        };
        match entry.section {
            "primary" => section_primary.push(item),
            "dependencies" => section_dependencies.push(item),
            "callers" => section_callers.push(item),
            "tests" => section_tests.push(item),
            _ => section_types.push(item),
        }
    }

    // Step 9: budget split + structured assembly.
    let weight_sum = cfg.weights.0 + cfg.weights.1 + cfg.weights.2 + cfg.weights.3;
    let test_ratio = if include_tests {
        (1.0 - weight_sum).max(0.0)
    } else {
        0.0
    };
    let main_budget = (token_budget * (1.0 - test_ratio)).floor();
    let test_budget = token_budget - main_budget;
    let assembled = assemble_structured(
        section_primary,
        section_dependencies,
        section_callers,
        section_types,
        main_budget,
        Some(cfg.weights),
        false,
        false,
    );
    let test_assembled = assemble_structured(
        section_tests,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        test_budget,
        Some((1.0, 0.0, 0.0, 0.0)),
        false,
        false,
    );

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
            "primary": map_items(&assembled.primary),
            "dependencies": map_items(&assembled.dependencies),
            "callers": map_items(&assembled.callers),
            "tests": map_items(&test_assembled.primary),
            "types": map_items(&assembled.type_context),
        },
        "totalTokens": assembled.total_tokens + test_assembled.total_tokens,
        "truncated": assembled.truncated || test_assembled.truncated,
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

fn read_byte_range(root: &std::path::Path, symbol: &SymbolRow, file: &FileRow) -> Option<String> {
    if file.gitignored != 0 && !super::resolve::is_env_file(&file.path) {
        return Some("[content hidden — file is gitignored]".to_string());
    }
    if symbol.byte_end <= symbol.byte_start || symbol.byte_start < 0 {
        return Some(String::new());
    }
    let bytes = std::fs::read(root.join(&file.path)).ok()?;
    let content = String::from_utf8_lossy(&bytes);
    let len = content.len() as i64;
    let start = symbol.byte_start.clamp(0, len) as usize;
    let end = symbol.byte_end.clamp(0, len) as usize;
    if end <= start {
        return Some(String::new());
    }
    let mut s = start;
    let mut e = end;
    while s < content.len() && !content.is_char_boundary(s) {
        s += 1;
    }
    while e > s && !content.is_char_boundary(e) {
        e -= 1;
    }
    Some(content[s..e].to_string())
}
