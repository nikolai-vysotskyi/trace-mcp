// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_task_context` — task-start context engine: intent classification, FTS5
//! seeding, multi-hop graph walk, test coverage discovery, scoring and
//! structured token-budget assembly.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use rusqlite::{Connection, OptionalExtension};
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
/// Per-item body ceiling. A task-context pack is a starting map, not a
/// full-file dump: one central model (`User` on the Laravel benchmark repo is
/// ~3,000 tokens) otherwise eats the whole budget and turns an 8k-token
/// request into a ~27 KB payload. Longer bodies keep a line-aligned prefix and
/// say how much was cut, so the caller knows to `get_symbol` for the rest.
const MAX_ITEM_BODY_TOKENS: i64 = 400;

/// Natural-language query tokens too generic to identify a symbol on their own
/// (HTTP verbs, framework/language names, generic code nouns). Matching `api`
/// or `laravel` against a Laravel repo returns `__external__` framework
/// classes and random `*Api*` properties instead of anything task-related.
const WEAK_QUERY_TOKENS: &[&str] = &[
    "api",
    "app",
    "application",
    "backend",
    "check",
    "class",
    "classes",
    "client",
    "code",
    "codebase",
    "create",
    "css",
    "data",
    "database",
    "db",
    "delete",
    "endpoint",
    "endpoints",
    "field",
    "fields",
    "file",
    "files",
    "fix",
    "frontend",
    "function",
    "functions",
    "get",
    "head",
    "html",
    "http",
    "https",
    "item",
    "items",
    "javascript",
    "json",
    "laravel",
    "list",
    "method",
    "methods",
    "module",
    "modules",
    "node",
    "options",
    "patch",
    "php",
    "post",
    "project",
    "put",
    "react",
    "repo",
    "repository",
    "request",
    "response",
    "server",
    "spec",
    "specs",
    "sql",
    "support",
    "symfony",
    "test",
    "tests",
    "type",
    "types",
    "typescript",
    "unit",
    "update",
    "url",
    "uri",
    "value",
    "values",
    "vue",
    "xml",
    "yaml",
];

/// Seed relevance for entities the task explicitly names (above FTS/overview).
const HINT_ROUTE_SCORE: f64 = 1.0;
const HINT_ROUTE_CLASS_SCORE: f64 = 0.85;
const HINT_FILE_SCORE: f64 = 0.95;
const HINT_IDENTIFIER_SCORE: f64 = 0.9;
/// Normalized FTS seed range; keeps fuzzy matches below explicit entities.
const FTS_SEED_MIN_SCORE: f64 = 0.4;
const FTS_SEED_MAX_SCORE: f64 = 0.75;
const FTS_CANDIDATE_MULTIPLIER: usize = 12;
const FTS_DF_CAP: i64 = 500;

const TEST_DIR_SEGMENTS: &[&str] = &["test", "tests", "__tests__", "spec", "specs", "testing"];

const FILE_PATH_HINT_PATTERN: &str = r"(?i)[A-Za-z0-9_.\\/-]+\.(?:php|phtml|tsx|ts|jsx|js|mjs|cjs|py|rb|go|rs|java|kt|kts|swift|cs|vue|svelte|markdown|md|json|ya?ml|sql|sh|html|css)\b";
const ROUTE_METHOD_HINT_PATTERN: &str =
    r"(?i)\b(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\s+(/[A-Za-z0-9_\-/{}.:]+)";
const ROUTE_PATH_HINT_PATTERN: &str =
    r#"(?:^|[\s(«"'`,;:=])(/[A-Za-z0-9_-]+(?:/[A-Za-z0-9_{}:.\-]+)+)"#;
const IDENTIFIER_HINT_PATTERN: &str = r"\b(?:[A-Za-z_][A-Za-z0-9_]*::[A-Za-z_][A-Za-z0-9_]*|[a-z][a-z0-9]*(?:_[a-z0-9]+)+|[a-z][a-z0-9]*[A-Z][A-Za-z0-9]*|(?:[A-Z][a-z0-9]+){2,})\b";

static FILE_PATH_HINT_RE: OnceLock<Regex> = OnceLock::new();
static ROUTE_METHOD_HINT_RE: OnceLock<Regex> = OnceLock::new();
static ROUTE_PATH_HINT_RE: OnceLock<Regex> = OnceLock::new();
static IDENTIFIER_HINT_RE: OnceLock<Regex> = OnceLock::new();

fn hint_regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("task-hint regex compiles"))
}

fn round_to(value: f64, factor: f64) -> f64 {
    (value * factor).round() / factor
}

fn is_external_path(file_path: &str) -> bool {
    file_path.starts_with("__external__/") || file_path.contains("/__external__/")
}

fn is_test_file_path(file_path: &str) -> bool {
    let lower = file_path.to_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    let base = segments.last().copied().unwrap_or("");
    if segments[..segments.len().saturating_sub(1)]
        .iter()
        .any(|segment| TEST_DIR_SEGMENTS.contains(segment))
    {
        return true;
    }
    base.contains(".test.")
        || base.contains(".spec.")
        || base.contains("_test.")
        || base.starts_with("test_")
}

fn is_weak_query_token(token: &str) -> bool {
    WEAK_QUERY_TOKENS.contains(&token)
}

fn search_tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Truncate a symbol body to `max_tokens`, keeping whole lines where possible.
/// Bodies under the ceiling are returned unchanged.
fn cap_body_tokens(source: &str, max_tokens: i64) -> String {
    let total = estimate_tokens(source);
    if total <= max_tokens {
        return source.to_string();
    }
    let marker =
        format!("\n[body truncated — {total} tokens total; use get_symbol for the full body]");
    let marker_tokens = estimate_tokens(&marker);
    let total_units = utf16_len(source);
    let mut cut = ((((max_tokens - marker_tokens) as f64) / 1.15) * 4.0)
        .floor()
        .max(0.0) as usize;
    cut = cut.min(total_units);
    let prefix = slice_utf16(source, cut);
    if let Some(pos) = prefix.rfind('\n') {
        let line_units = prefix[..pos].encode_utf16().count();
        if line_units > cut / 2 {
            cut = line_units;
        }
    }
    loop {
        let head = slice_utf16(source, cut);
        if cut == 0 || estimate_tokens(&head) + marker_tokens <= max_tokens {
            return format!("{head}{marker}");
        }
        cut = cut.saturating_sub(8);
    }
}

fn slice_utf16(source: &str, units: usize) -> String {
    if units >= utf16_len(source) {
        return source.to_string();
    }
    super::resolve::slice_utf16_source_fast(source, 0, units as i64)
}

fn freshness_multiplier(level: &str) -> f64 {
    match level {
        "edited_uncommitted" => 0.94,
        "stale_index" => 0.82,
        _ => 1.0,
    }
}

pub const GET_TASK_CONTEXT_DESCRIPTION: &str = "All-in-one context for starting a dev task: execution paths, entry points, tests, adapted by task type. Use as your FIRST call on a new task; for narrower feature-code lookup use get_feature_context. `mode:\"pack\"` returns a deterministic patch pack (files, hashes, checks) for verify_patch. Read-only. `token_budget`, `detail_level`, and `output_format: \"markdown\"` supported.";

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
                    COALESCE(f.gitignored, 0), COALESCE(s.line_start, 0), \
                    (SELECT COUNT(*) FROM edges e JOIN nodes n2 ON n2.id = e.target_node_id \
                      WHERE n2.node_type = 'symbol' AND n2.ref_id = s.id) AS indeg \
             FROM symbols s \
             JOIN files f ON f.id = s.file_id \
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
                r.get::<_, i64>(7)?,
            ))
        })
        .map_err(TraceError::db)?;
    // (indeg, kind priority, path, line start, symbol id)
    let mut candidates: Vec<(i64, u8, String, i64, i64)> = Vec::new();
    for row in mapped {
        let (id, name, kind, path, language, gitignored, line_start, indeg) =
            row.map_err(TraceError::db)?;
        if gitignored != 0 || is_synthetic_module_wrapper(&name) {
            continue;
        }
        if is_external_path(&path) || is_test_file_path(&path) {
            continue;
        }
        if is_overview_skipped_language(&language) {
            continue;
        }
        candidates.push((indeg, overview_kind_priority(&kind), path, line_start, id));
    }
    // Rank by graph centrality (incoming edges) rather than alphabetically: on
    // a real repo the first alphabetical classes are console commands nobody
    // looks for, while the most-referenced models/controllers make a useful
    // overview for tasks that match no symbol (e.g. non-English task text).
    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
            .then(a.4.cmp(&b.4))
    });
    Ok(candidates
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(index, (_, _, _, _, symbol_id))| Seed {
            symbol_id,
            score: round_to(OVERVIEW_SEED_SCORE * (1.0 - 0.08 * index as f64), 10_000.0),
        })
        .collect())
}

// ═══════════════════════════════════════════════════════════════════
// ENTITY HINTS — user-named files, routes and identifiers
// ═══════════════════════════════════════════════════════════════════

#[derive(Debug, Clone)]
struct RouteHint {
    method: Option<String>,
    path: String,
}

#[derive(Debug, Clone)]
struct IdentifierHint {
    text: String,
    tokens: Vec<String>,
}

#[derive(Debug, Default)]
struct ExtractedHints {
    file_paths: Vec<String>,
    routes: Vec<RouteHint>,
    identifiers: Vec<IdentifierHint>,
    span_tokens: HashSet<String>,
}

fn normalize_file_hint(raw: &str) -> String {
    let slashed = raw.replace('\\', "/");
    if let Some(rest) = slashed.strip_prefix("./") {
        rest.to_string()
    } else if let Some(rest) = slashed.strip_prefix('/') {
        rest.to_string()
    } else {
        slashed
    }
}

fn normalize_route_path(raw: &str) -> String {
    let mut out = raw.trim().to_string();
    if let Some(pos) = out.find('?') {
        out.truncate(pos);
    }
    if let Some(pos) = out.find('#') {
        out.truncate(pos);
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut prev_slash = false;
    for ch in out.chars() {
        if ch == '\\' {
            // `out.replace(/\\/g, '/')` before collapsing runs of slashes.
            if !prev_slash {
                collapsed.push('/');
                prev_slash = true;
            }
            continue;
        }
        if ch == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        collapsed.push(ch);
    }
    if !collapsed.starts_with('/') {
        collapsed.insert(0, '/');
    }
    while collapsed.len() > 1 && collapsed.ends_with('/') {
        collapsed.pop();
    }
    collapsed.to_lowercase()
}

fn mask_spans(text: &str, spans: &[(usize, usize)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for &(start, end) in spans {
        if start > cursor {
            out.push_str(&text[cursor..start]);
        }
        for _ in text[start..end].chars() {
            out.push(' ');
        }
        cursor = end;
    }
    if cursor < text.len() {
        out.push_str(&text[cursor..]);
    }
    out
}

fn extract_task_hints(task: &str) -> ExtractedHints {
    let mut hints = ExtractedHints::default();
    let mut masked = task.to_string();

    {
        let re = hint_regex(&FILE_PATH_HINT_RE, FILE_PATH_HINT_PATTERN);
        let mut spans = Vec::new();
        for m in re.find_iter(&masked) {
            let matched = m.as_str();
            let normalized = normalize_file_hint(matched);
            if !hints.file_paths.contains(&normalized) {
                hints.file_paths.push(normalized);
            }
            for token in tokenize_description(matched) {
                hints.span_tokens.insert(token);
            }
            spans.push((m.start(), m.end()));
        }
        masked = mask_spans(&masked, &spans);
    }
    {
        let re = hint_regex(&ROUTE_METHOD_HINT_RE, ROUTE_METHOD_HINT_PATTERN);
        let mut spans = Vec::new();
        for caps in re.captures_iter(&masked) {
            let Some(whole) = caps.get(0) else { continue };
            let Some(route_path) = caps.get(1) else {
                continue;
            };
            let method = whole
                .as_str()
                .split_whitespace()
                .next()
                .map(|word| word.to_uppercase());
            let normalized = normalize_route_path(route_path.as_str());
            if !hints
                .routes
                .iter()
                .any(|r| r.method == method && r.path == normalized)
            {
                hints.routes.push(RouteHint {
                    method,
                    path: normalized,
                });
            }
            for token in tokenize_description(whole.as_str()) {
                hints.span_tokens.insert(token);
            }
            spans.push((whole.start(), whole.end()));
        }
        masked = mask_spans(&masked, &spans);
    }
    {
        let re = hint_regex(&ROUTE_PATH_HINT_RE, ROUTE_PATH_HINT_PATTERN);
        let mut spans = Vec::new();
        for caps in re.captures_iter(&masked) {
            let Some(whole) = caps.get(0) else { continue };
            let Some(route_path) = caps.get(1) else {
                continue;
            };
            let normalized = normalize_route_path(route_path.as_str());
            if !hints
                .routes
                .iter()
                .any(|r| r.method.is_none() && r.path == normalized)
            {
                hints.routes.push(RouteHint {
                    method: None,
                    path: normalized,
                });
            }
            for token in tokenize_description(route_path.as_str()) {
                hints.span_tokens.insert(token);
            }
            spans.push((whole.start(), whole.end()));
        }
        masked = mask_spans(&masked, &spans);
    }
    {
        let re = hint_regex(&IDENTIFIER_HINT_RE, IDENTIFIER_HINT_PATTERN);
        let mut spans = Vec::new();
        for m in re.find_iter(&masked) {
            let matched = m.as_str();
            if !hints.identifiers.iter().any(|i| i.text == matched) {
                hints.identifiers.push(IdentifierHint {
                    text: matched.to_string(),
                    tokens: tokenize_description(matched),
                });
            }
            spans.push((m.start(), m.end()));
        }
        let _ = mask_spans(&masked, &spans);
    }

    hints
}

struct RouteHintRow {
    method: String,
    uri: String,
    controller_id: Option<i64>,
    controller_ref: Option<String>,
}

fn load_routes(conn: &Connection) -> Result<Vec<RouteHintRow>> {
    let mut stmt = conn
        .prepare("SELECT method, uri, controller_symbol_id, middleware FROM routes")
        .map_err(TraceError::db)?;
    let mapped = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, rusqlite::types::Value>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in mapped {
        let (method, uri, controller, middleware) = row.map_err(TraceError::db)?;
        let mut controller_id = None;
        let mut controller_ref = None;
        match controller {
            rusqlite::types::Value::Null => {}
            rusqlite::types::Value::Integer(id) => controller_id = Some(id),
            rusqlite::types::Value::Text(text) => {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    match trimmed.parse::<i64>() {
                        Ok(id) => controller_id = Some(id),
                        Err(_) => controller_ref = Some(text.clone()),
                    }
                }
            }
            _ => {}
        }
        if controller_id.is_none() && controller_ref.is_none() {
            if let Some(mw) = middleware.as_deref().filter(|s| !s.is_empty()) {
                if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(mw) {
                    if let Some(Value::String(reference)) = obj.get("controllerRef") {
                        controller_ref = Some(reference.clone());
                    }
                }
            }
        }
        out.push(RouteHintRow {
            method,
            uri,
            controller_id,
            controller_ref,
        });
    }
    Ok(out)
}

fn route_path_variants(raw: &str) -> Vec<String> {
    let base = normalize_route_path(raw);
    let mut variants = vec![base.clone()];
    if let Some(stripped) = base.strip_prefix("/api/") {
        variants.push(format!("/{stripped}"));
    }
    variants
}

fn route_path_matches(route_path: &str, candidate: &str) -> bool {
    if route_path == candidate {
        return true;
    }
    let a: Vec<&str> = route_path.split('/').filter(|s| !s.is_empty()).collect();
    let b: Vec<&str> = candidate.split('/').filter(|s| !s.is_empty()).collect();
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(segment, other)| {
        segment.starts_with('{') || segment.starts_with(':') || *segment == "*" || segment == other
    })
}

fn add_score(scores: &mut HashMap<i64, f64>, id: i64, score: f64) {
    let entry = scores.entry(id).or_insert(-1.0);
    if score > *entry {
        *entry = score;
    }
}

fn add_controller_symbol(
    conn: &Connection,
    scores: &mut HashMap<i64, f64>,
    id: i64,
    score: f64,
) -> Result<()> {
    let row: Option<(i64, Option<i64>)> = conn
        .query_row(
            "SELECT s.id, s.parent_id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE s.id = ?1 AND instr(f.path, '__external__') = 0 LIMIT 1",
            rusqlite::params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    if let Some((symbol_id, parent_id)) = row {
        add_score(scores, symbol_id, score);
        if let Some(parent) = parent_id {
            add_score(scores, parent, HINT_ROUTE_CLASS_SCORE);
        }
    }
    Ok(())
}

fn resolve_controller_ref(
    conn: &Connection,
    scores: &mut HashMap<i64, f64>,
    reference: &str,
) -> Result<()> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let (class_ref, method_name) = match trimmed.find("::") {
        Some(pos) => (&trimmed[..pos], &trimmed[pos + 2..]),
        None => (trimmed, ""),
    };
    let full_fqn = if method_name.is_empty() {
        class_ref.to_string()
    } else {
        format!("{class_ref}::{method_name}")
    };
    let full_row: Option<(i64, Option<i64>)> = conn
        .query_row(
            "SELECT s.id, s.parent_id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE lower(s.fqn) = lower(?1) AND instr(f.path, '__external__') = 0 \
             ORDER BY s.id LIMIT 1",
            rusqlite::params![full_fqn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(TraceError::db)?;
    if let Some((symbol_id, parent_id)) = full_row {
        add_score(scores, symbol_id, HINT_ROUTE_SCORE);
        if let Some(parent) = parent_id {
            add_score(scores, parent, HINT_ROUTE_CLASS_SCORE);
        }
        return Ok(());
    }
    let short_name = class_ref
        .rsplit(['\\', '/'])
        .find(|s| !s.is_empty())
        .unwrap_or(class_ref);
    let class_row: Option<i64> = conn
        .query_row(
            "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE (lower(s.fqn) = lower(?1) OR lower(s.name) = lower(?2)) \
               AND s.kind IN ('class', 'interface', 'trait', 'enum') \
               AND instr(f.path, '__external__') = 0 \
             ORDER BY s.id LIMIT 1",
            rusqlite::params![class_ref, short_name],
            |r| r.get(0),
        )
        .optional()
        .map_err(TraceError::db)?;
    let Some(class_id) = class_row else {
        return Ok(());
    };
    add_score(
        scores,
        class_id,
        if method_name.is_empty() {
            HINT_ROUTE_SCORE
        } else {
            HINT_ROUTE_CLASS_SCORE
        },
    );
    if !method_name.is_empty() {
        let method_row: Option<i64> = conn
            .query_row(
                "SELECT s.id FROM symbols s \
                 WHERE s.parent_id = ?1 AND lower(s.name) = lower(?2) \
                 ORDER BY s.id LIMIT 1",
                rusqlite::params![class_id, method_name],
                |r| r.get(0),
            )
            .optional()
            .map_err(TraceError::db)?;
        if let Some(method_id) = method_row {
            add_score(scores, method_id, HINT_ROUTE_SCORE);
        }
    }
    Ok(())
}

struct HintResolution {
    seeds: Vec<Seed>,
    file_ids: HashSet<i64>,
    removed_tokens: HashSet<String>,
}

fn resolve_task_hints(
    conn: &Connection,
    task: &str,
    hints: &ExtractedHints,
) -> Result<HintResolution> {
    let mut scores: HashMap<i64, f64> = HashMap::new();
    let mut removed_tokens = hints.span_tokens.clone();
    let routes = load_routes(conn)?;

    // 1. Named source/test files → their top-level definitions.
    for hint in &hints.file_paths {
        let ids = {
            let mut stmt = conn
                .prepare(
                    "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
                     WHERE (lower(f.path) = lower(?1) OR lower(f.path) LIKE '%/' || lower(?2)) \
                       AND instr(f.path, '__external__') = 0 \
                       AND s.name NOT LIKE '__module__%' \
                       AND s.kind IN ('class', 'interface', 'trait', 'enum', 'function', 'constant', 'type') \
                     ORDER BY COALESCE(s.line_start, 0), s.id LIMIT 3",
                )
                .map_err(TraceError::db)?;
            let mapped = stmt
                .query_map(rusqlite::params![hint, hint], |r| r.get::<_, i64>(0))
                .map_err(TraceError::db)?;
            let mut ids = Vec::new();
            for row in mapped {
                ids.push(row.map_err(TraceError::db)?);
            }
            ids
        };
        for id in ids {
            add_score(&mut scores, id, HINT_FILE_SCORE);
        }
    }

    // 2. HTTP routes → controller via the routes table (`controller_symbol_id`
    // or the framework `controllerRef` stored in middleware JSON).
    for hint in &hints.routes {
        let variants = route_path_variants(&hint.path);
        let matched: Vec<&RouteHintRow> = routes
            .iter()
            .filter(|route| {
                let route_path = normalize_route_path(&route.uri);
                variants
                    .iter()
                    .any(|candidate| route_path_matches(&route_path, candidate))
            })
            .collect();
        let chosen: Vec<&RouteHintRow> = match &hint.method {
            Some(method) => {
                let by_method: Vec<&RouteHintRow> = matched
                    .iter()
                    .copied()
                    .filter(|route| {
                        route.method.to_uppercase() == *method
                            || route.method.to_uppercase() == "ANY"
                    })
                    .collect();
                if by_method.is_empty() {
                    matched
                } else {
                    by_method
                }
            }
            None => matched,
        };
        for route in chosen {
            if let Some(id) = route.controller_id {
                add_controller_symbol(conn, &mut scores, id, HINT_ROUTE_SCORE)?;
                continue;
            }
            if let Some(reference) = &route.controller_ref {
                resolve_controller_ref(conn, &mut scores, reference)?;
            }
        }
    }

    // 3. Code identifiers named in the task.
    for ident in &hints.identifiers {
        let mut resolved = false;
        if ident.text.contains("::") {
            let row: Option<i64> = conn
                .query_row(
                    "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
                     WHERE lower(s.fqn) = lower(?1) AND instr(f.path, '__external__') = 0 \
                     ORDER BY s.id LIMIT 1",
                    rusqlite::params![ident.text],
                    |r| r.get(0),
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some(id) = row {
                add_score(&mut scores, id, HINT_IDENTIFIER_SCORE);
                resolved = true;
            }
        } else {
            let ids = {
                let mut stmt = conn
                    .prepare(
                        "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
                         WHERE lower(s.name) = lower(?1) \
                           AND instr(f.path, '__external__') = 0 \
                           AND s.name NOT LIKE '__module__%' \
                         ORDER BY CASE s.kind \
                                    WHEN 'class' THEN 0 WHEN 'interface' THEN 1 WHEN 'trait' THEN 2 \
                                    WHEN 'enum' THEN 3 WHEN 'function' THEN 4 WHEN 'method' THEN 5 \
                                    ELSE 6 END, s.id \
                         LIMIT 3",
                    )
                    .map_err(TraceError::db)?;
                let mapped = stmt
                    .query_map(rusqlite::params![ident.text], |r| r.get::<_, i64>(0))
                    .map_err(TraceError::db)?;
                let mut ids = Vec::new();
                for row in mapped {
                    ids.push(row.map_err(TraceError::db)?);
                }
                ids
            };
            for id in ids {
                add_score(&mut scores, id, HINT_IDENTIFIER_SCORE);
                resolved = true;
            }
        }
        if resolved {
            for token in &ident.tokens {
                removed_tokens.insert(token.clone());
            }
        }
    }

    let drop_wrappers = !query_wants_module_wrappers(task);
    let mut sorted: Vec<(i64, f64)> = scores.into_iter().collect();
    sorted.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    let ids: Vec<i64> = sorted.iter().map(|(id, _)| *id).collect();
    let symbols = store::get_symbols_by_ids(conn, &ids)?;
    let by_id: HashMap<i64, SymbolRow> = symbols.into_iter().map(|s| (s.id, s)).collect();
    let mut seeds = Vec::new();
    let mut file_ids = HashSet::new();
    for (symbol_id, score) in sorted {
        let Some(sym) = by_id.get(&symbol_id) else {
            continue;
        };
        if drop_wrappers && is_synthetic_module_wrapper(&sym.name) {
            continue;
        }
        file_ids.insert(sym.file_id);
        seeds.push(Seed { symbol_id, score });
    }
    Ok(HintResolution {
        seeds,
        file_ids,
        removed_tokens,
    })
}

// ═══════════════════════════════════════════════════════════════════
// FTS SEEDING — IDF-weighted prefix matches, external/test filtered
// ═══════════════════════════════════════════════════════════════════

struct FtsCandidate {
    symbol_id: i64,
    file_id: i64,
    raw_score: f64,
    match_count: usize,
}

fn fts_seeds(
    conn: &Connection,
    tokens: &[String],
    hint_file_ids: &HashSet<i64>,
    has_hints: bool,
    seed_limit: usize,
    drop_module_wrappers: bool,
) -> Result<Vec<Seed>> {
    if tokens.is_empty() || seed_limit == 0 {
        return Ok(Vec::new());
    }
    let total_symbols: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .map_err(TraceError::db)?;
    let mut weighted: Vec<(String, f64)> = Vec::new();
    {
        let mut df_stmt = conn
            .prepare(
                "SELECT COUNT(*) FROM (SELECT 1 FROM symbols_fts WHERE symbols_fts MATCH ?1 LIMIT ?2)",
            )
            .map_err(TraceError::db)?;
        for token in tokens {
            let query = format!("\"{}\"*", token.replace('"', "\"\""));
            let df: i64 = df_stmt
                .query_row(rusqlite::params![query, FTS_DF_CAP], |r| r.get(0))
                .map_err(TraceError::db)?;
            if df <= 0 {
                continue;
            }
            let idf = round_to(
                (1.0 + total_symbols as f64 / (1.0 + df as f64)).ln(),
                10_000.0,
            );
            weighted.push((token.clone(), idf));
        }
    }
    if weighted.is_empty() {
        return Ok(Vec::new());
    }
    let fts_query = weighted
        .iter()
        .map(|(token, _)| format!("\"{}\"*", token.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let mut non_test: Vec<FtsCandidate> = Vec::new();
    let mut test_candidates: Vec<FtsCandidate> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.name, s.kind, s.fqn, s.file_id, COALESCE(s.signature, ''), \
                        COALESCE(s.summary, ''), f.path, COALESCE(f.language, ''), COALESCE(f.gitignored, 0) \
                 FROM symbols_fts fts \
                 JOIN symbols s ON s.id = fts.rowid \
                 JOIN files f ON f.id = s.file_id \
                 WHERE symbols_fts MATCH ?1 \
                 ORDER BY rank \
                 LIMIT ?2",
            )
            .map_err(TraceError::db)?;
        let mapped = stmt
            .query_map(
                rusqlite::params![fts_query, (seed_limit * FTS_CANDIDATE_MULTIPLIER) as i64],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, i64>(9)?,
                    ))
                },
            )
            .map_err(TraceError::db)?;
        for row in mapped {
            let (symbol_id, name, fqn, file_id, signature, summary, path, language, gitignored) =
                row.map_err(TraceError::db)?;
            if drop_module_wrappers && is_synthetic_module_wrapper(&name) {
                continue;
            }
            if gitignored != 0 {
                continue;
            }
            if is_external_path(&path) {
                continue;
            }
            if is_overview_skipped_language(&language) {
                continue;
            }
            let hay = search_tokens(&format!(
                "{name} {} {signature} {summary}",
                fqn.as_deref().unwrap_or("")
            ));
            let mut raw_score = 0.0f64;
            let mut match_count = 0usize;
            for (token, idf) in &weighted {
                if hay
                    .iter()
                    .any(|candidate| candidate.starts_with(token.as_str()))
                {
                    raw_score += *idf;
                    match_count += 1;
                }
            }
            if match_count == 0 {
                continue;
            }
            let candidate = FtsCandidate {
                symbol_id,
                file_id,
                raw_score: round_to(raw_score, 1_000_000.0),
                match_count,
            };
            if is_test_file_path(&path) {
                test_candidates.push(candidate);
            } else {
                non_test.push(candidate);
            }
        }
    }

    let mut pool: Vec<FtsCandidate> = non_test;
    if has_hints {
        // With resolved entities in the task, a single fuzzy token is usually
        // a role value or an enum member (`admin`, `subscription`) that pulls
        // in unrelated services. Accept a lone token only inside a hinted file
        // (e.g. the method named next to its class); otherwise require 2+
        // distinct terms.
        pool.retain(|c| c.match_count >= 2 || hint_file_ids.contains(&c.file_id));
    } else if pool.is_empty() && !test_candidates.is_empty() {
        // Test-only repos: keep recall by falling back to test symbols.
        pool = test_candidates
            .into_iter()
            .map(|mut c| {
                c.raw_score = round_to(c.raw_score * 0.5, 1_000_000.0);
                c
            })
            .collect();
    }
    if pool.is_empty() {
        return Ok(Vec::new());
    }
    pool.sort_by(|a, b| {
        b.raw_score
            .partial_cmp(&a.raw_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.symbol_id.cmp(&b.symbol_id))
    });
    let max_score = {
        let top = pool[0].raw_score;
        if top == 0.0 {
            1.0
        } else {
            top
        }
    };
    Ok(pool
        .into_iter()
        .take(seed_limit)
        .map(|c| Seed {
            symbol_id: c.symbol_id,
            score: round_to(
                FTS_SEED_MIN_SCORE
                    + (FTS_SEED_MAX_SCORE - FTS_SEED_MIN_SCORE) * (c.raw_score / max_score),
                10_000.0,
            ),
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
                    "description": "Max tokens (default 8000; pack mode default 16000 for existing repos, 3000 for new projects)",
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
                "mode": {
                    "description": "\"context\" (default) or \"pack\" (deterministic files+hashes+checks pack for verify_patch)",
                    "type": "string",
                    "enum": ["context", "pack"]
                },
                "files": {
                    "description": "Allowed paths override for pack mode",
                    "type": "array",
                    "items": {"type": "string", "maxLength": 512},
                    "maxItems": 64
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
        let token_budget_raw = common::optional_int(args, "token_budget", 100, 100000)?;
        let mode = common::optional_str_raw(args, "mode", 16)?;
        if let Some(m) = &mode {
            if !matches!(m.as_str(), "context" | "pack") {
                return Err(TraceError::InvalidInput(format!("invalid mode: {m}")));
            }
        }
        let pack_files = common::optional_string_array(args, "files", 64, 512)?;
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
        if mode.as_deref() == Some("pack") {
            // Existing-repo edit/understand packs need room for full file
            // bodies; new projects stay on the small greenfield default.
            let indexed_count = ctx
                .store
                .list_files()
                .unwrap_or_default()
                .iter()
                .filter(|f| !pack_is_external(&f.path))
                .count();
            let pack_mode = pack_mode_for(task, indexed_count);
            let default_budget = if pack_mode == "create" {
                PACK_DEFAULT_TOKEN_BUDGET
            } else {
                PACK_EXISTING_REPO_TOKEN_BUDGET
            };
            let pack_budget = pack_clamp_budget(token_budget_raw.unwrap_or(default_budget));
            let pack = compute_task_pack(ctx, task, pack_budget, pack_files.as_deref(), &pagerank)?;
            return Ok(pack);
        }
        let token_budget = token_budget_raw.unwrap_or(8000) as f64;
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

// ── Task pack producer (`get_task_context` mode: "pack") ────────────────────

const PACK_DEFAULT_TOKEN_BUDGET: i64 = 3000;
const PACK_EXISTING_REPO_TOKEN_BUDGET: i64 = 16_000;
const PACK_MIN_TOKEN_BUDGET: i64 = 100;
const PACK_MAX_TOKEN_BUDGET: i64 = 30_000;
const PACK_DEFAULT_MAX_ATTEMPTS: i64 = 3;
const PACK_MAX_FILES: usize = 20;
const PACK_DEFAULT_CHECK_TIMEOUT_MS: i64 = 60_000;
const PACK_MIN_CHECK_TIMEOUT_MS: i64 = 1000;
const PACK_MAX_CHECK_TIMEOUT_MS: i64 = 180_000;
const PACK_GIT_TIMEOUT_MS: u64 = 5000;
/// Share of the pack budget reserved for full content of top-ranked files.
const PACK_FULL_RESERVE_RATIO: f64 = 0.65;
/// Compact snippets for non-full files stay within these bounds (UTF-16 units).
const PACK_SNIPPET_MIN_CHARS: usize = 160;
const PACK_SNIPPET_MAX_CHARS: usize = 1600;
/// Files larger than this are skipped by the lexical ranker (cost guard).
const PACK_MAX_RANK_FILE_BYTES: u64 = 300_000;

/// Lexical ranking (BM25 over task terms matched to file contents) constants,
/// mirrored from TS `task-pack.ts`.
const LEXICAL_MIN_TOKEN_LEN: usize = 4;
const LEXICAL_PREFIX_LEN: usize = 5;
const LEXICAL_BM25_K1: f64 = 1.2;
const LEXICAL_BM25_B: f64 = 0.75;
const LEXICAL_STEM_BONUS: f64 = 2.0;
const LEXICAL_SCALE: f64 = 10.0;

/// English function words plus stack/toolchain names that only name the stack.
const LEXICAL_EN_STOPWORDS: &[&str] = &[
    "a",
    "an",
    "the",
    "and",
    "or",
    "but",
    "if",
    "then",
    "else",
    "of",
    "to",
    "in",
    "on",
    "at",
    "by",
    "for",
    "with",
    "from",
    "as",
    "is",
    "are",
    "was",
    "were",
    "be",
    "been",
    "being",
    "this",
    "that",
    "these",
    "those",
    "it",
    "its",
    "also",
    "into",
    "over",
    "under",
    "about",
    "after",
    "before",
    "between",
    "during",
    "without",
    "within",
    "via",
    "not",
    "no",
    "nor",
    "so",
    "than",
    "too",
    "very",
    "can",
    "could",
    "should",
    "would",
    "will",
    "just",
    "do",
    "does",
    "did",
    "done",
    "has",
    "have",
    "had",
    "having",
    "i",
    "you",
    "he",
    "she",
    "we",
    "they",
    "them",
    "his",
    "her",
    "our",
    "your",
    "their",
    "what",
    "which",
    "who",
    "whom",
    "whose",
    "when",
    "where",
    "why",
    "how",
    "all",
    "any",
    "each",
    "every",
    "other",
    "some",
    "such",
    "only",
    "own",
    "same",
    "more",
    "most",
    "less",
    "least",
    "many",
    "much",
    "few",
    "both",
    "either",
    "neither",
    "because",
    "while",
    "whether",
    "until",
    "unless",
    "since",
    "although",
    "though",
    "even",
    "still",
    "yet",
    "ever",
    "never",
    "again",
    "once",
    "here",
    "there",
    "out",
    "off",
    "up",
    "down",
    "laravel",
    "php",
    "phpunit",
    "symfony",
    "wordpress",
    "drupal",
    "django",
    "flask",
    "rails",
    "react",
    "angular",
    "vue",
    "svelte",
    "nextjs",
    "nuxt",
    "express",
    "nestjs",
    "composer",
    "npm",
    "pnpm",
    "yarn",
    "webpack",
    "vite",
];

/// Russian function words.
const LEXICAL_RU_STOPWORDS: &[&str] = &[
    "и",
    "в",
    "во",
    "не",
    "что",
    "он",
    "на",
    "я",
    "с",
    "со",
    "как",
    "а",
    "то",
    "все",
    "она",
    "так",
    "его",
    "но",
    "да",
    "ты",
    "к",
    "у",
    "же",
    "вы",
    "за",
    "бы",
    "по",
    "только",
    "ее",
    "мне",
    "было",
    "вот",
    "от",
    "меня",
    "еще",
    "нет",
    "о",
    "из",
    "ему",
    "теперь",
    "когда",
    "даже",
    "ну",
    "вдруг",
    "ли",
    "если",
    "уже",
    "или",
    "ни",
    "быть",
    "был",
    "него",
    "до",
    "вас",
    "нибудь",
    "опять",
    "уж",
    "вам",
    "ведь",
    "там",
    "потом",
    "себя",
    "ничего",
    "ей",
    "может",
    "они",
    "тут",
    "где",
    "есть",
    "надо",
    "ней",
    "для",
    "мы",
    "те",
    "их",
    "чем",
    "была",
    "сам",
    "чтоб",
    "без",
    "будто",
    "чего",
    "раз",
    "тоже",
    "себе",
    "под",
    "будет",
    "ж",
    "тогда",
    "кто",
    "этот",
    "того",
    "потому",
    "этого",
    "какой",
    "совсем",
    "ним",
    "здесь",
    "эту",
    "сказать",
    "всех",
    "никогда",
    "сегодня",
    "можно",
    "при",
    "наконец",
    "два",
    "об",
    "другой",
    "хоть",
    "после",
    "над",
    "больше",
    "тот",
    "через",
    "эти",
    "нас",
    "про",
    "всего",
    "них",
    "какая",
    "много",
    "разве",
    "эту",
    "моя",
    "впрочем",
    "хорошо",
    "свою",
    "этой",
    "перед",
    "иногда",
    "лучше",
    "чуть",
    "том",
    "нельзя",
    "такой",
    "им",
    "более",
    "всегда",
    "конечно",
    "всю",
    "между",
    "это",
    "чтобы",
    "также",
];

/// Russian stems for generic prompt/instruction wording that would otherwise
/// match unrelated files. Domain terms (доступ, лид, контакт, гейт, ...) stay.
const LEXICAL_RU_STOP_ROOTS: &[&str] = &[
    "мероп",
    "орган",
    "конкр",
    "укаж",
    "именн",
    "примен",
    "маршр",
    "ничег",
    "меня",
    "трога",
    "через",
    "измен",
    "синт",
    "файл",
    "контрол",
    "котор",
    "как",
    "поля",
    "поле",
    "класс",
    "услов",
    "откры",
];
const GREENFIELD_FILES: [&str; 3] = ["index.html", "style.css", "app.js"];
const PACK_PATCH_CONTRACT_FILES: &str = "map path -> full new content (new file or full rewrite)";
const PACK_PATCH_CONTRACT_EDITS: &str =
    "array of {file, old, new} exact unique string replacements";

/// Entry-point basenames get a small ranking boost (mirrors TS `ENTRY_BASENAMES`).
const PACK_ENTRY_BASENAMES: &[&str] = &[
    "index.html",
    "style.css",
    "app.js",
    "index.js",
    "index.ts",
    "index.tsx",
    "index.jsx",
    "index.mjs",
    "index.cjs",
    "main.js",
    "main.ts",
    "main.tsx",
    "main.py",
    "main.go",
    "main.rs",
    "main.c",
    "main.cpp",
    "app.ts",
    "app.tsx",
    "server.js",
    "server.ts",
    "cli.js",
    "cli.ts",
    "__init__.py",
    "mod.rs",
];

fn pack_create_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(create|scaffold|bootstrap|from scratch|new project|greenfield)\b")
            .expect("valid pack create regex")
    })
}

fn pack_clamp_budget(value: i64) -> i64 {
    value.clamp(PACK_MIN_TOKEN_BUDGET, PACK_MAX_TOKEN_BUDGET)
}

fn lexical_tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|part| !part.is_empty())
        .map(|part| part.to_string())
        .collect()
}

fn is_lexical_stopword(token: &str) -> bool {
    if LEXICAL_EN_STOPWORDS.contains(&token) || LEXICAL_RU_STOPWORDS.contains(&token) {
        return true;
    }
    LEXICAL_RU_STOP_ROOTS
        .iter()
        .any(|root| token.starts_with(root))
}

fn lexical_terms(text: &str) -> Vec<String> {
    lexical_tokenize(text)
        .into_iter()
        .filter(|term| term.chars().count() >= LEXICAL_MIN_TOKEN_LEN && !is_lexical_stopword(term))
        .collect()
}

fn lexical_prefix(token: &str) -> String {
    token.chars().take(LEXICAL_PREFIX_LEN).collect()
}

fn pack_clamp_timeout_ms(value: i64) -> i64 {
    value.clamp(PACK_MIN_CHECK_TIMEOUT_MS, PACK_MAX_CHECK_TIMEOUT_MS)
}

/// Normalize a pack path to a forward-slash relative path, or null when unsafe.
/// Mirrors TS `normalizePackRelPath`.
fn normalize_pack_rel_path(raw: &str) -> Option<String> {
    if raw.is_empty() || utf16_len(raw) > 1024 {
        return None;
    }
    if raw.contains('\0') {
        return None;
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return None;
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    let slashed = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in slashed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn pack_is_external(file_path: &str) -> bool {
    is_external_path(file_path)
}

/// Well-known credential basename patterns (mirrors TS `isSensitiveFile`).
const PACK_SENSITIVE_BASENAME_PATTERNS: &[&str] = &[
    ".env",
    ".env.*",
    "*.env",
    "*.pem",
    "*.key",
    "*.p12",
    "*.pfx",
    "*.crt",
    "*.cer",
    "*.keystore",
    "*.jks",
    "*.credentials",
    "*.token",
    "*.secrets",
    "credentials.json",
    "service-account*.json",
    "id_rsa",
    "id_rsa.*",
    "id_ed25519",
    "id_ed25519.*",
    "id_dsa",
    "id_ecdsa",
    ".htpasswd",
    ".netrc",
    ".npmrc",
    ".pypirc",
];

const PACK_SECRET_STORE_DATA_EXTENSIONS: &[&str] = &[
    ".yaml",
    ".yml",
    ".json",
    ".toml",
    ".env",
    ".pem",
    ".key",
    ".crt",
    ".cer",
    ".p12",
    ".pfx",
    ".jks",
    ".keystore",
    ".credentials",
    ".token",
    ".secrets",
    ".tfvars",
    ".tfstate",
    ".ini",
    ".conf",
    ".config",
    ".properties",
];

fn pack_match_glob(name: &str, pattern: &str) -> bool {
    if name == pattern {
        return true;
    }
    if pattern == ".env.*" && name.starts_with(".env.") && name.len() > 5 {
        return true;
    }
    if pattern.ends_with(".*") && !pattern.starts_with('*') {
        let prefix = &pattern[..pattern.len() - 2];
        if name == prefix {
            return true;
        }
        if name.starts_with(prefix)
            && name[prefix.len()..].starts_with('.')
            && name.len() > prefix.len() + 1
        {
            return true;
        }
    }
    if pattern.starts_with("*.") && !pattern[1..].contains('*') {
        let ext = &pattern[1..];
        if name.ends_with(ext) {
            return true;
        }
    }
    if pattern.starts_with('*') && pattern.ends_with('*') && pattern.len() > 2 {
        let sub = &pattern[1..pattern.len() - 1];
        if name.contains(sub) {
            return true;
        }
    }
    if pattern.contains('*') && !pattern.starts_with('*') && !pattern.ends_with('*') {
        if let Some(idx) = pattern.find('*') {
            let prefix = &pattern[..idx];
            let suffix = &pattern[idx + 1..];
            if name.starts_with(prefix) && name.ends_with(suffix) {
                return true;
            }
        }
    }
    false
}

fn pack_extname_lower(basename: &str) -> &str {
    match basename.rfind('.') {
        Some(idx) if idx > 0 => &basename[idx..],
        _ => "",
    }
}

/// Sensitive credential path check ported from TS `src/utils/security.ts`.
fn pack_is_sensitive_file(file_path: &str) -> bool {
    let base = pack_basename_lower(file_path);
    let ext = pack_extname_lower(&base);
    for pattern in PACK_SENSITIVE_BASENAME_PATTERNS {
        if pack_match_glob(&base, pattern) {
            return true;
        }
    }
    if base.contains("secret") && PACK_SECRET_STORE_DATA_EXTENSIONS.contains(&ext) {
        return true;
    }
    if PACK_SECRET_STORE_DATA_EXTENSIONS.contains(&ext) {
        let dir = match file_path.rfind('/') {
            Some(idx) => &file_path[..idx],
            None => "",
        };
        if dir
            .split(['/', '\\'])
            .filter(|seg| !seg.is_empty())
            .any(|seg| {
                let lower = seg.to_ascii_lowercase();
                lower == "secret" || lower == "secrets"
            })
        {
            return true;
        }
    }
    false
}

fn pack_is_env_path(rel_path: &str) -> bool {
    let base = pack_basename_lower(rel_path);
    base == ".env" || base.starts_with(".env.") || base.ends_with(".env")
}

fn pack_is_unsafe_path(rel_path: &str) -> bool {
    pack_is_sensitive_file(rel_path) || pack_is_env_path(rel_path)
}

/// Reject sensitive/env paths and gitignored, env or external indexed rows.
fn pack_is_rejected_path(rel_path: &str, row: Option<&FileRow>) -> bool {
    if pack_is_external(rel_path) || pack_is_unsafe_path(rel_path) {
        return true;
    }
    match row {
        Some(row) => {
            row.gitignored != 0
                || row
                    .language
                    .as_deref()
                    .is_some_and(|lang| lang.eq_ignore_ascii_case("env"))
        }
        None => false,
    }
}

fn pack_path_present_on_disk(root: &Path, rel_path: &str) -> bool {
    fs::symlink_metadata(root.join(rel_path)).is_ok()
}

/// Absolute path for a readable existing pack file. Only a tracked,
/// non-gitignored, non-sensitive indexed regular file whose realpath stays
/// inside `root` may be read from disk.
fn pack_readable_existing_abs(
    root: &Path,
    rel_path: &str,
    row: Option<&FileRow>,
) -> Option<std::path::PathBuf> {
    let row = row?;
    if pack_is_rejected_path(rel_path, Some(row)) {
        return None;
    }
    let abs = root.join(rel_path);
    let meta = fs::symlink_metadata(&abs).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let real_root = fs::canonicalize(root).ok()?;
    let real_abs = fs::canonicalize(&abs).ok()?;
    if !real_abs.starts_with(&real_root) {
        return None;
    }
    Some(abs)
}

fn pack_file_state(
    root: &Path,
    rel_path: &str,
    row: Option<&FileRow>,
    snippet_base: String,
) -> Option<PackFileState> {
    if pack_is_rejected_path(rel_path, row) {
        return None;
    }
    if let Some(abs) = pack_readable_existing_abs(root, rel_path, row) {
        let bytes = fs::read(&abs).ok()?;
        let full_content = String::from_utf8_lossy(&bytes).into_owned();
        let sha = common::sha256_hex(full_content.as_bytes());
        return Some(PackFileState {
            path: rel_path.to_string(),
            status: "existing",
            sha256: Some(sha),
            full_content,
            snippet_base,
            content: String::new(),
            truncated: false,
        });
    }
    // Never label a path that already exists on disk (untracked/gitignored,
    // symlink, directory, ...) as `new`: verify_patch treats that as drift and
    // the file cannot be safely read.
    if pack_path_present_on_disk(root, rel_path) {
        return None;
    }
    Some(PackFileState {
        path: rel_path.to_string(),
        status: "new",
        sha256: None,
        full_content: String::new(),
        snippet_base: String::new(),
        content: String::new(),
        truncated: false,
    })
}

fn pack_basename_lower(file_path: &str) -> String {
    file_path
        .rsplit('/')
        .next()
        .unwrap_or(file_path)
        .to_lowercase()
}

fn pack_git_head(root: &Path) -> Option<String> {
    let args = vec!["rev-parse".to_string(), "HEAD".to_string()];
    let bytes = common::run_git(root, &args, PACK_GIT_TIMEOUT_MS, 4096).ok()?;
    let text = String::from_utf8_lossy(&bytes).trim().to_string();
    if text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(text.to_ascii_lowercase())
    } else {
        None
    }
}

fn pack_mode_for(task: &str, indexed_count: usize) -> &'static str {
    let intent = classify_intent(task);
    if indexed_count == 0 {
        return "create";
    }
    if intent == "bugfix" || intent == "refactor" {
        return "edit";
    }
    if pack_create_regex().is_match(task) {
        return "create";
    }
    if intent == "understand" {
        return "understand";
    }
    "edit"
}

fn pack_timeout_from_f64(n: f64) -> i64 {
    if !n.is_finite() {
        return PACK_DEFAULT_CHECK_TIMEOUT_MS;
    }
    n.clamp(
        PACK_MIN_CHECK_TIMEOUT_MS as f64,
        PACK_MAX_CHECK_TIMEOUT_MS as f64,
    )
    .round() as i64
}

#[derive(Default)]
struct PackVerifyCheck {
    name: Option<String>,
    command: Option<String>,
    timeout_ms: Option<f64>,
}

struct PackVerifyConfig {
    enabled: bool,
    run_detected: bool,
    timeout_ms: i64,
    checks: Vec<PackVerifyCheck>,
}

impl Default for PackVerifyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            run_detected: true,
            timeout_ms: PACK_DEFAULT_CHECK_TIMEOUT_MS,
            checks: Vec::new(),
        }
    }
}

/// Read the `verify` section from the merged raw config (project override wins).
fn load_pack_verify_config(root: &Path) -> PackVerifyConfig {
    let paths = trace_config::paths::Paths::resolve();
    let cfg = match trace_config::config::load_config(&paths, Some(root)) {
        Ok(cfg) => cfg,
        Err(_) => return PackVerifyConfig::default(),
    };
    let Some(obj) = cfg.raw.get("verify").and_then(Value::as_object) else {
        return PackVerifyConfig::default();
    };
    let mut out = PackVerifyConfig::default();
    if let Some(b) = obj.get("enabled").and_then(Value::as_bool) {
        out.enabled = b;
    }
    if let Some(b) = obj.get("run_detected").and_then(Value::as_bool) {
        out.run_detected = b;
    }
    if let Some(n) = obj.get("timeout_ms").and_then(Value::as_f64) {
        out.timeout_ms = pack_timeout_from_f64(n);
    }
    if let Some(checks) = obj.get("checks").and_then(Value::as_array) {
        for check in checks {
            let Some(map) = check.as_object() else {
                continue;
            };
            out.checks.push(PackVerifyCheck {
                name: map.get("name").and_then(Value::as_str).map(str::to_string),
                command: map
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                timeout_ms: map
                    .get("timeout_ms")
                    .and_then(Value::as_f64)
                    .filter(|n| n.is_finite()),
            });
        }
    }
    out
}

fn push_pack_check(
    out: &mut Vec<Value>,
    seen: &mut HashSet<String>,
    name: String,
    command: Value,
    timeout_ms: i64,
) {
    if !seen.insert(name.clone()) {
        return;
    }
    out.push(json!({
        "name": name,
        "command": command,
        "timeoutMs": timeout_ms,
    }));
}

fn pack_package_script_checks(root: &Path) -> Vec<(String, String)> {
    if !root.join("node_modules").exists() {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(root.join("package.json")) else {
        return Vec::new();
    };
    let Ok(pkg) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let Some(scripts) = pkg.get("scripts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let pm = if root.join("pnpm-lock.yaml").exists() {
        "pnpm"
    } else if root.join("yarn.lock").exists() {
        "yarn"
    } else if root.join("bun.lock").exists() || root.join("bun.lockb").exists() {
        "bun"
    } else {
        "npm"
    };
    let mut out = Vec::new();
    for script in ["test", "lint", "typecheck", "build", "check"] {
        let Some(value) = scripts.get(script).and_then(Value::as_str) else {
            continue;
        };
        if value.trim().is_empty() {
            continue;
        }
        out.push((format!("{pm}-{script}"), format!("{pm} run {script}")));
    }
    out
}

fn build_pack_checks(mode: &str, root: &Path, cfg: &PackVerifyConfig) -> Vec<Value> {
    if mode == "understand" {
        return Vec::new();
    }
    if !cfg.enabled {
        return Vec::new();
    }
    let default_timeout = pack_clamp_timeout_ms(cfg.timeout_ms);
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (i, check) in cfg.checks.iter().enumerate() {
        let Some(command) = check
            .command
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        else {
            continue;
        };
        let name = check
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("check-{}", i + 1));
        let timeout = check
            .timeout_ms
            .map(pack_timeout_from_f64)
            .unwrap_or(default_timeout);
        push_pack_check(&mut out, &mut seen, name, json!(command), timeout);
    }

    if cfg.run_detected {
        // Per-file syntax checks are NOT baked into the pack: verify_patch
        // auto-detects them for the files a patch actually changes.
        for (name, command) in pack_package_script_checks(root) {
            push_pack_check(&mut out, &mut seen, name, json!(command), default_timeout);
        }
    }

    out.sort_by(|a, b| {
        let an = a.get("name").and_then(Value::as_str).unwrap_or("");
        let bn = b.get("name").and_then(Value::as_str).unwrap_or("");
        an.cmp(bn)
    });
    out
}

fn pack_snippets_by_file(context_result: Option<&Value>) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    let Some(result) = context_result else {
        return out;
    };
    for key in ["primary", "dependencies", "callers", "tests", "types"] {
        let Some(items) = result
            .get("sections")
            .and_then(|s| s.get(key))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for item in items {
            let Some(file) = item.get("filePath").and_then(Value::as_str) else {
                continue;
            };
            let Some(content) = item.get("content").and_then(Value::as_str) else {
                continue;
            };
            if file.is_empty() || content.is_empty() {
                continue;
            }
            match out.get(file) {
                None => {
                    out.insert(file.to_string(), content.to_string());
                }
                Some(existing) => {
                    if !existing.split("\n\n").any(|part| part == content) {
                        let joined = format!("{existing}\n\n{content}");
                        out.insert(file.to_string(), joined);
                    }
                }
            }
        }
    }
    out
}

fn pack_add_score(scores: &mut HashMap<String, i64>, path: &str, delta: i64) {
    *scores.entry(path.to_string()).or_insert(0) += delta;
}

/// Add BM25 lexical scores from task terms over eligible indexed file
/// contents. Mirrors TS `addLexicalRanking`.
fn pack_add_lexical_scores(
    root: &Path,
    rows: &[&FileRow],
    task: &str,
    scores: &mut HashMap<String, i64>,
) {
    let mut query_seen: HashSet<String> = HashSet::new();
    let mut query: Vec<String> = Vec::new();
    for term in lexical_terms(task) {
        let prefix = lexical_prefix(&term);
        if query_seen.insert(prefix.clone()) {
            query.push(prefix);
        }
    }
    if query.is_empty() {
        return;
    }

    struct LexicalDoc {
        tf: HashMap<String, i64>,
        len: i64,
    }
    let mut docs: HashMap<String, LexicalDoc> = HashMap::new();
    for row in rows {
        let Some(abs) = pack_readable_existing_abs(root, &row.path, Some(row)) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&abs) else {
            continue;
        };
        if meta.len() > PACK_MAX_RANK_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&abs) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let terms = lexical_terms(&text);
        if terms.is_empty() {
            continue;
        }
        let mut tf: HashMap<String, i64> = HashMap::new();
        for term in &terms {
            *tf.entry(lexical_prefix(term)).or_insert(0) += 1;
        }
        docs.insert(
            row.path.clone(),
            LexicalDoc {
                tf,
                len: terms.len() as i64,
            },
        );
    }
    if docs.is_empty() {
        return;
    }

    let n = docs.len() as f64;
    let total_len: i64 = docs.values().map(|doc| doc.len).sum();
    let avgdl = total_len as f64 / n;
    let mut df: HashMap<&str, i64> = HashMap::new();
    for q in &query {
        let count = docs.values().filter(|doc| doc.tf.contains_key(q)).count() as i64;
        df.insert(q.as_str(), count);
    }

    for (file_path, doc) in &docs {
        let mut score = 0.0_f64;
        for q in &query {
            let dfq = df.get(q.as_str()).copied().unwrap_or(0) as f64;
            if dfq == 0.0 {
                continue;
            }
            let tf = doc.tf.get(q).copied().unwrap_or(0) as f64;
            if tf == 0.0 {
                continue;
            }
            let idf = (1.0 + (n - dfq + 0.5) / (dfq + 0.5)).ln();
            let denom = tf
                + LEXICAL_BM25_K1
                    * (1.0 - LEXICAL_BM25_B + LEXICAL_BM25_B * doc.len as f64 / avgdl);
            score += idf * (tf * (LEXICAL_BM25_K1 + 1.0)) / denom;
        }
        if score <= 0.0 {
            continue;
        }
        let base = pack_basename_lower(file_path);
        let stem = match base.rfind('.') {
            Some(i) => base[..i].to_string(),
            None => base.clone(),
        };
        let stem_spaced = stem.replace(['_', '.', '-'], " ");
        for stem_term in lexical_terms(&stem_spaced) {
            if query.contains(&lexical_prefix(&stem_term)) {
                score += LEXICAL_STEM_BONUS;
            }
        }
        let scaled = (score * LEXICAL_SCALE).round() as i64;
        pack_add_score(scores, file_path, scaled);
    }
}

fn pack_rank_candidates(
    root: &Path,
    task: &str,
    hints: &[String],
    indexed: &[FileRow],
    context_result: Option<&Value>,
) -> Vec<String> {
    let rejected_paths: HashSet<&str> = indexed
        .iter()
        .filter(|f| pack_is_rejected_path(&f.path, Some(f)))
        .map(|f| f.path.as_str())
        .collect();
    let eligible: Vec<&FileRow> = indexed
        .iter()
        .filter(|f| !pack_is_rejected_path(&f.path, Some(f)))
        .collect();
    let indexed_paths: Vec<&str> = eligible.iter().map(|f| f.path.as_str()).collect();
    let indexed_set: HashSet<&str> = indexed_paths.iter().copied().collect();
    let mut scores: HashMap<String, i64> = HashMap::new();

    for hint in hints {
        if pack_is_rejected_path(hint, None) || rejected_paths.contains(hint.as_str()) {
            continue;
        }
        if indexed_set.contains(hint.as_str()) {
            pack_add_score(&mut scores, hint, 1000);
            continue;
        }
        let suffix = format!("/{hint}");
        let suffix_matches: Vec<&str> = indexed_paths
            .iter()
            .copied()
            .filter(|p| p.ends_with(&suffix))
            .collect();
        if suffix_matches.len() == 1 {
            pack_add_score(&mut scores, suffix_matches[0], 1000);
            continue;
        }
        if suffix_matches.len() > 1 {
            for matched in suffix_matches {
                pack_add_score(&mut scores, matched, 900);
            }
            continue;
        }
        let hint_row = eligible.iter().find(|f| f.path == *hint).copied();
        let exists = pack_readable_existing_abs(root, hint, hint_row).is_some();
        pack_add_score(&mut scores, hint, if exists { 1000 } else { 800 });
    }

    let task_lower = task.to_lowercase();
    let task_tokens: HashSet<&str> = task_lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|s| !s.is_empty())
        .collect();
    for entry in &eligible {
        let base = pack_basename_lower(&entry.path);
        let stem = match base.rfind('.') {
            Some(i) => base[..i].to_string(),
            None => base.clone(),
        };
        if !base.is_empty() && task_lower.contains(&base) {
            pack_add_score(&mut scores, &entry.path, 500);
        } else if stem.chars().count() >= 4 && task_tokens.contains(stem.as_str()) {
            pack_add_score(&mut scores, &entry.path, 300);
        }
        if PACK_ENTRY_BASENAMES.contains(&base.as_str()) {
            pack_add_score(&mut scores, &entry.path, 20);
        }
    }

    pack_add_lexical_scores(root, &eligible, task, &mut scores);

    if let Some(result) = context_result {
        let mut scored_sections: HashSet<(i64, String)> = HashSet::new();
        for (key, weight) in [
            ("primary", 120i64),
            ("dependencies", 60),
            ("callers", 50),
            ("tests", 40),
            ("types", 40),
        ] {
            let Some(items) = result
                .get("sections")
                .and_then(|s| s.get(key))
                .and_then(Value::as_array)
            else {
                continue;
            };
            for item in items {
                let Some(file) = item.get("filePath").and_then(Value::as_str) else {
                    continue;
                };
                if file.is_empty() || pack_is_external(file) {
                    continue;
                }
                if pack_is_rejected_path(file, None) || rejected_paths.contains(file) {
                    continue;
                }
                if scored_sections.insert((weight, file.to_string())) {
                    pack_add_score(&mut scores, file, weight);
                }
            }
        }
    }

    let mut ranked: Vec<(String, i64)> =
        scores.into_iter().filter(|(_, score)| *score > 0).collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let selected: Vec<String> = ranked
        .into_iter()
        .take(PACK_MAX_FILES)
        .map(|(path, _)| path)
        .collect();
    if !selected.is_empty() {
        return selected;
    }

    let mut fallback: Vec<&FileRow> = eligible.clone();
    fallback.sort_by(|a, b| {
        let a_entry = if PACK_ENTRY_BASENAMES.contains(&pack_basename_lower(&a.path).as_str()) {
            0
        } else {
            1
        };
        let b_entry = if PACK_ENTRY_BASENAMES.contains(&pack_basename_lower(&b.path).as_str()) {
            0
        } else {
            1
        };
        a_entry.cmp(&b_entry).then_with(|| a.path.cmp(&b.path))
    });
    fallback
        .into_iter()
        .take(3)
        .map(|f| f.path.clone())
        .collect()
}

struct PackFileState {
    path: String,
    status: &'static str,
    sha256: Option<String>,
    full_content: String,
    snippet_base: String,
    content: String,
    truncated: bool,
}

fn assemble_pack(ctx: &PackFitContext, states: &[PackFileState]) -> Value {
    let mut sorted: Vec<&PackFileState> = states.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    let files: Vec<Value> = sorted
        .iter()
        .map(|state| {
            let mut map = Map::new();
            map.insert("path".into(), json!(state.path));
            if state.status == "new" {
                map.insert("status".into(), json!("new"));
                map.insert("content".into(), json!(""));
            } else {
                map.insert("status".into(), json!("existing"));
                let sha = state
                    .sha256
                    .clone()
                    .unwrap_or_else(|| common::sha256_hex(state.full_content.as_bytes()));
                map.insert("sha256".into(), json!(sha));
                map.insert("content".into(), json!(state.content));
                if state.truncated {
                    map.insert("truncated".into(), json!(true));
                }
            }
            Value::Object(map)
        })
        .collect();
    let allowed: Vec<String> = sorted.iter().map(|state| state.path.clone()).collect();
    let mut obj = Map::new();
    obj.insert("packId".into(), json!(ctx.pack_id));
    obj.insert("task".into(), json!(ctx.task));
    obj.insert("mode".into(), json!(ctx.mode));
    obj.insert("root".into(), json!(ctx.root));
    obj.insert(
        "base".into(),
        match ctx.base {
            Some(sha) => json!(sha),
            None => Value::Null,
        },
    );
    obj.insert("files".into(), Value::Array(files));
    obj.insert("checks".into(), Value::Array(ctx.checks.to_vec()));
    obj.insert("maxAttempts".into(), json!(PACK_DEFAULT_MAX_ATTEMPTS));
    obj.insert(
        "patchContract".into(),
        json!({
            "files": PACK_PATCH_CONTRACT_FILES,
            "edits": PACK_PATCH_CONTRACT_EDITS,
        }),
    );
    obj.insert("tokenBudget".into(), json!(ctx.token_budget));
    obj.insert("estimatedTokens".into(), json!(0));
    obj.insert("allowedPaths".into(), json!(allowed));
    obj.insert("attempts".into(), json!(0));
    Value::Object(obj)
}

fn estimate_pack_tokens(pack: &Value) -> i64 {
    match serde_json::to_string(pack) {
        Ok(text) => estimate_tokens(&text),
        Err(_) => 0,
    }
}

fn finalize_pack_estimated_tokens(pack: &mut Value) {
    let mut previous: i64 = -1;
    for _ in 0..8 {
        let current = estimate_pack_tokens(pack);
        if current == previous {
            break;
        }
        if let Some(obj) = pack.as_object_mut() {
            obj.insert("estimatedTokens".into(), json!(current));
        }
        previous = current;
    }
}

/// UTF-16 prefix of `text` up to `cut`, line-aligned when a late newline exists.
fn pack_snippet_prefix(text: &str, cut: usize) -> String {
    let len = utf16_len(text);
    if cut >= len {
        return text.to_string();
    }
    let mut c = cut;
    let probe = slice_utf16(text, (c + 1).min(len));
    if let Some(pos) = probe.rfind('\n') {
        let last_newline = utf16_len(&probe[..pos]);
        if last_newline > c / 2 {
            c = last_newline;
        }
    }
    slice_utf16(text, c)
}

struct PackFitContext<'a> {
    pack_id: &'a str,
    task: &'a str,
    mode: &'a str,
    root: &'a str,
    base: Option<&'a str>,
    checks: &'a [Value],
    token_budget: i64,
    fit_limit: i64,
}

impl PackFitContext<'_> {
    fn estimate(
        &self,
        states: &mut [PackFileState],
        idx: usize,
        content: &str,
        truncated: bool,
    ) -> i64 {
        let prev_content = std::mem::replace(&mut states[idx].content, content.to_string());
        let prev_truncated = std::mem::replace(&mut states[idx].truncated, truncated);
        let pack = assemble_pack(self, states);
        let estimate = estimate_pack_tokens(&pack);
        states[idx].content = prev_content;
        states[idx].truncated = prev_truncated;
        estimate
    }
}

fn fit_pack_content(
    ctx: &PackFitContext<'_>,
    states: &mut [PackFileState],
    ranked_order: &[String],
) -> Value {
    for state in states.iter_mut() {
        state.content.clear();
        state.truncated = false;
    }
    let index_by_path: HashMap<String, usize> = states
        .iter()
        .enumerate()
        .map(|(i, s)| (s.path.clone(), i))
        .collect();

    let mut ordered_idx: Vec<usize> = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    for path in ranked_order {
        if let Some(&idx) = index_by_path.get(path) {
            if seen.insert(idx) {
                ordered_idx.push(idx);
            }
        }
    }
    for idx in 0..states.len() {
        if seen.insert(idx) {
            ordered_idx.push(idx);
        }
    }
    let existing_ordered: Vec<usize> = ordered_idx
        .into_iter()
        .filter(|&idx| states[idx].status == "existing")
        .collect();

    // Phase 1: give top-ranked files their FULL content while staying within
    // the reserved share of the budget, so lower-ranked files get snippets.
    let reserve_limit = ((ctx.fit_limit as f64) * PACK_FULL_RESERVE_RATIO).floor() as i64;
    let mut full: HashSet<usize> = HashSet::new();
    for &idx in &existing_ordered {
        if states[idx].full_content.is_empty() {
            continue;
        }
        let full_content = states[idx].full_content.clone();
        let est = ctx.estimate(states, idx, &full_content, false);
        if est <= ctx.fit_limit && est <= reserve_limit {
            states[idx].content = full_content;
            states[idx].truncated = false;
            full.insert(idx);
        }
    }

    // Phase 2: compact head/outline snippets for every remaining existing
    // file. Never leave a truncated file with empty content: fall back to a
    // minimal (still meaningful) head snippet when the budget cannot hold more.
    let remaining: Vec<usize> = existing_ordered
        .iter()
        .copied()
        .filter(|idx| !full.contains(idx))
        .collect();
    let mut remaining_count = remaining.len();
    for &idx in &remaining {
        let desired: String = if ctx.mode == "understand" && !states[idx].snippet_base.is_empty() {
            states[idx].snippet_base.clone()
        } else {
            states[idx].full_content.clone()
        };
        remaining_count -= 1;
        if desired.is_empty() {
            continue;
        }
        let current = estimate_pack_tokens(&assemble_pack(ctx, states));
        let available = ctx.fit_limit - current;
        let share_tokens = if remaining_count > 0 {
            available.max(0) as f64 / (remaining_count + 1) as f64
        } else {
            available.max(0) as f64
        };
        let share_chars = ((share_tokens * 4.0) / 1.15).floor() as usize;
        let cap_chars = PACK_SNIPPET_MAX_CHARS.min(PACK_SNIPPET_MIN_CHARS.max(share_chars));
        let desired_len = utf16_len(&desired);
        let max_cut = desired_len.min(cap_chars);
        let mut lo: usize = 0;
        let mut hi: usize = max_cut;
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            let snippet = pack_snippet_prefix(&desired, mid);
            if ctx.estimate(states, idx, &snippet, true) <= ctx.fit_limit {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        if lo > 0 {
            states[idx].content = pack_snippet_prefix(&desired, lo);
            states[idx].truncated = true;
        } else {
            // Even the smallest fitting prefix is impossible (budget below
            // envelope): still emit a non-empty head; estimatedTokens reflects it.
            states[idx].content =
                pack_snippet_prefix(&desired, desired_len.min(PACK_SNIPPET_MIN_CHARS));
            states[idx].truncated = true;
        }
    }

    let mut pack = assemble_pack(ctx, states);
    finalize_pack_estimated_tokens(&mut pack);
    pack
}

fn write_task_pack(pack_id: &str, pack: &Value, data_dir: &Path) -> Result<()> {
    let path = data_dir.join("task_packs").join(format!("{pack_id}.json"));
    trace_config::paths::atomic_write_json(&path, pack, None)?;
    Ok(())
}

fn compute_task_pack(
    ctx: &ToolContext,
    task: &str,
    token_budget: i64,
    explicit_files: Option<&[String]>,
    pagerank: &HashMap<i64, f64>,
) -> Result<Value> {
    let verify_cfg = load_pack_verify_config(ctx.project_root.as_path());
    let data_dir = trace_core::data_dir();
    compute_task_pack_with(
        ctx,
        task,
        token_budget,
        explicit_files,
        pagerank,
        &verify_cfg,
        &data_dir,
    )
}

fn compute_task_pack_with(
    ctx: &ToolContext,
    task: &str,
    token_budget: i64,
    explicit_files: Option<&[String]>,
    pagerank: &HashMap<i64, f64>,
    verify_cfg: &PackVerifyConfig,
    data_dir: &Path,
) -> Result<Value> {
    let root_path = ctx.project_root.as_path();
    let root = root_path.to_string_lossy().into_owned();
    let indexed: Vec<FileRow> = ctx
        .store
        .list_files()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| !pack_is_external(&f.path))
        .collect();
    let mode = pack_mode_for(task, indexed.len());

    let hints: Vec<String> = extract_task_hints(task)
        .file_paths
        .iter()
        .filter_map(|p| normalize_pack_rel_path(p))
        .collect();

    let mut explicit: Vec<String> = Vec::new();
    if let Some(files) = explicit_files {
        if !files.is_empty() {
            let mut unique = std::collections::BTreeSet::new();
            for raw in files {
                let Some(normalized) = normalize_pack_rel_path(raw) else {
                    return Err(TraceError::InvalidInput(format!(
                        "invalid files entry: {raw}"
                    )));
                };
                unique.insert(normalized);
            }
            explicit = unique.into_iter().collect();
        }
    }

    let rows_by_path: HashMap<&str, &FileRow> =
        indexed.iter().map(|f| (f.path.as_str(), f)).collect();
    let mut states: Vec<PackFileState> = Vec::new();
    if mode == "create" {
        let mut chosen: Vec<String> = if !explicit.is_empty() {
            explicit.clone()
        } else if !hints.is_empty() {
            let unique: std::collections::BTreeSet<String> = hints.iter().cloned().collect();
            unique.into_iter().collect()
        } else {
            GREENFIELD_FILES
                .iter()
                .map(|name| (*name).to_string())
                .collect()
        };
        if explicit.is_empty() {
            chosen.truncate(PACK_MAX_FILES);
        }
        for path in chosen {
            let row = rows_by_path.get(path.as_str()).copied();
            if let Some(state) = pack_file_state(root_path, &path, row, String::new()) {
                states.push(state);
            }
        }
    } else {
        let conn = ctx.store.connection();
        let context_result = if explicit.is_empty() || mode == "understand" {
            compute_task_context(conn, pagerank, root_path, task, 8000.0, "broad", true).ok()
        } else {
            None
        };
        let snippets = if mode == "understand" {
            pack_snippets_by_file(context_result.as_ref())
        } else {
            HashMap::new()
        };
        let candidates: Vec<String> = if !explicit.is_empty() {
            explicit.clone()
        } else {
            pack_rank_candidates(root_path, task, &hints, &indexed, context_result.as_ref())
        };
        for path in candidates {
            let row = rows_by_path.get(path.as_str()).copied();
            let snippet = snippets.get(&path).cloned().unwrap_or_default();
            if let Some(state) = pack_file_state(root_path, &path, row, snippet) {
                states.push(state);
            }
        }
    }

    let checks = build_pack_checks(mode, root_path, verify_cfg);

    let base = pack_git_head(root_path);
    let mut sha_source: Vec<(String, String, String)> = states
        .iter()
        .map(|s| {
            (
                s.path.clone(),
                s.status.to_string(),
                if s.status == "new" {
                    String::new()
                } else {
                    s.sha256.clone().unwrap_or_default()
                },
            )
        })
        .collect();
    sha_source.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical = serde_json::to_string(&json!([
        task,
        root,
        base.clone().unwrap_or_default(),
        sha_source
            .iter()
            .map(|(path, status, sha)| json!([path, status, sha]))
            .collect::<Vec<_>>(),
    ]))
    .unwrap_or_default();
    let digest = common::sha256_hex(canonical.as_bytes());
    let pack_id = digest[..16.min(digest.len())].to_string();

    let ranked_order: Vec<String> = states.iter().map(|s| s.path.clone()).collect();
    let fit_ctx = PackFitContext {
        pack_id: &pack_id,
        task,
        mode,
        root: &root,
        base: base.as_deref(),
        checks: &checks,
        token_budget,
        fit_limit: (token_budget - 2).max(0),
    };
    let pack = fit_pack_content(&fit_ctx, &mut states, &ranked_order);
    write_task_pack(&pack_id, &pack, data_dir)?;
    Ok(pack)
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

    // Step 1: seeding — named entities first, then IDF-weighted FTS, then a
    // centrality-ranked top-level overview fallback.
    let drop_module_wrappers = !query_wants_module_wrappers(task);
    let hints = extract_task_hints(task);
    let hint_resolution = resolve_task_hints(conn, task, &hints)?;
    let hint_seeds = hint_resolution.seeds;
    let hint_file_ids = hint_resolution.file_ids;
    let removed_tokens = hint_resolution.removed_tokens;
    let tokens = tokenize_description(task);
    if hint_seeds.is_empty() && tokens.is_empty() {
        return Ok(empty_result(task, intent));
    }
    // Prefix-match each remaining token and OR the terms: the FTS tokenizer
    // keeps camelCase / snake_case symbols as single tokens (`SnakeGame` ->
    // `snakegame`), so exact quoted queries for natural-language words like
    // `snake`, `game` or `handleKey` match nothing. Tokens that came from an
    // explicit file path / route / resolved identifier are dropped (the entity
    // hint already pins those), and generic words (`api`, `laravel`, `get`,
    // `test`) are dropped so they stop seeding unrelated symbols.
    let effective_tokens: Vec<String> = tokens
        .iter()
        .filter(|token| !removed_tokens.contains(*token) && !is_weak_query_token(token))
        .cloned()
        .collect();
    // Remember whether entity hints resolved *before* hint_seeds is moved into
    // `seeds`: the overview supplement below depends on "no named entities",
    // not on whether the combined seed list is empty after FTS seeding.
    let has_hint_seeds = !hint_seeds.is_empty();
    let fts_seeded = fts_seeds(
        conn,
        &effective_tokens,
        &hint_file_ids,
        has_hint_seeds,
        seed_limit,
        drop_module_wrappers,
    )?;

    let overview_fallback = !has_hint_seeds && fts_seeded.is_empty();
    let mut existing_seed_ids: HashSet<i64> = hint_seeds.iter().map(|s| s.symbol_id).collect();
    let mut seeds: Vec<Seed> = hint_seeds;
    for seed in fts_seeded {
        if existing_seed_ids.insert(seed.symbol_id) {
            seeds.push(seed);
        }
    }
    // Sparse-hit / zero-hit fallback for tasks without named entities: add the
    // repo's most central top-level definitions so natural-language tasks
    // (multi-word, Russian/English, or naming concepts instead of symbols)
    // still return a useful overview instead of an empty stub or a pack with
    // only 1-4 narrow hits. When the task already named entities, the graph
    // walk from those seeds is the pack. Matches the TS engine's
    // `hintSeeds.length === 0 && seeds.length < supplementTarget`.
    let supplement_target = seed_limit.min(OVERVIEW_MIN_SEEDS);
    if !has_hint_seeds && seeds.len() < supplement_target {
        for seed in overview_seeds(conn, seed_limit)? {
            if seeds.len() >= supplement_target {
                break;
            }
            if existing_seed_ids.insert(seed.symbol_id) {
                seeds.push(seed);
            }
        }
    }
    seeds.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.symbol_id.cmp(&b.symbol_id))
    });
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

    // Step 3: multi-hop graph walk. A fallback overview is the answer itself:
    // walking one hop out of a hub model like `User` reaches hundreds of
    // unrelated policy/sitemap callers and turns a 2.5k-token overview into a
    // 27 KB payload. Report the central definitions only; a task that matched
    // something real still walks.
    let walk_depth = if overview_fallback {
        0
    } else {
        cfg.graph_depth
    };
    let (walked_order, visited) = walk_graph(conn, &seed_node_ids, walk_depth, cfg.priority_edges)?;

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
        // Synthetic framework stubs (`__external__/...`) are not editable
        // project code; never spend context budget on them, even when graph
        // edges point at them.
        if is_external_path(&file.path) {
            continue;
        }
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

    // The Rust indexer only creates `nodes` rows for symbols that participate
    // in an edge, so class declarations (and many other seeds) have no node and
    // cannot be reached through `walk_graph`. Add any seed the walk did not
    // visit directly as a depth-0 primary entry — named entities and overview
    // classes must never be silently dropped.
    let mut node_less_seeds = 0i64;
    let missing_seed_ids: Vec<i64> = seeds
        .iter()
        .map(|s| s.symbol_id)
        .filter(|id| !seen_sym_ids.contains(id))
        .collect();
    if !missing_seed_ids.is_empty() {
        let extra_symbols = store::get_symbols_by_ids(conn, &missing_seed_ids)?;
        let extra_file_ids: Vec<i64> = extra_symbols
            .iter()
            .map(|s| s.file_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let extra_files: HashMap<i64, FileRow> = store::get_files_by_ids(conn, &extra_file_ids)?
            .into_iter()
            .map(|f| (f.id, f))
            .collect();
        for sym in extra_symbols {
            if drop_module_wrappers && is_synthetic_module_wrapper(&sym.name) {
                continue;
            }
            let Some(file) = extra_files.get(&sym.file_id) else {
                continue;
            };
            if is_external_path(&file.path) {
                continue;
            }
            if !seen_sym_ids.insert(sym.id) {
                continue;
            }
            let relevance = seed_score_by_id.get(&sym.id).copied().unwrap_or(0.3);
            let recency = compute_recency(&file.indexed_at, now_secs);
            let bonus = type_bonus(&sym.kind);
            let mut score = hybrid_score(relevance, 0.0, recency, bonus);
            if let Some(lang) = file.language.as_deref() {
                if non_code_languages.contains(lang.to_lowercase().as_str()) {
                    score *= 0.2;
                }
            }
            entries.push(ScoredEntry {
                symbol: sym,
                file: file.clone(),
                score,
                section: "primary",
            });
            node_less_seeds += 1;
        }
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
        "graphNodesExplored": visited.len() + node_less_seeds as usize,
    });
    Ok(enforce_payload_budget(payload, token_budget))
}

fn estimated_payload_tokens(payload: &Value) -> i64 {
    let text = serde_json::to_string(payload).unwrap_or_default();
    tokens_for_units(utf16_len(&text))
}

/// The token budget so far accounted for symbol content only; the serialized
/// JSON envelope (keys, escaping, per-item metadata) adds ~40% more tokens, so
/// an 8k-token request could return 30k+ characters. Trim the tail of the
/// lowest-value sections first (the arrays are already score-sorted) until the
/// estimated serialized payload — same estimator as search/token counters —
/// fits the requested budget. `totalTokens` is kept equal to the sum of the
/// remaining item tokens.
fn enforce_payload_budget(mut payload: Value, token_budget: f64) -> Value {
    const DROP_ORDER: [&str; 5] = ["tests", "types", "callers", "dependencies", "primary"];
    let mut estimated = estimated_payload_tokens(&payload);
    if estimated as f64 <= token_budget {
        return payload;
    }
    loop {
        let mut dropped = false;
        for section in DROP_ORDER {
            let removed = payload
                .get_mut("sections")
                .and_then(Value::as_object_mut)
                .and_then(|sections| sections.get_mut(section))
                .and_then(Value::as_array_mut)
                .and_then(|items| items.pop());
            let Some(removed) = removed else { continue };
            let removed_tokens = removed
                .get("tokens")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0);
            if let Some(total) = payload.get_mut("totalTokens") {
                let remaining = total.as_i64().unwrap_or(0).saturating_sub(removed_tokens);
                *total = json!(remaining.max(0));
            }
            if let Some(flag) = payload.get_mut("truncated") {
                *flag = json!(true);
            }
            dropped = true;
            break;
        }
        if !dropped {
            break;
        }
        estimated = estimated_payload_tokens(&payload);
        if estimated as f64 <= token_budget {
            break;
        }
    }
    payload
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
            // Type edges are directional: follow a class to its base/implemented
            // types, but do not fan out to every subclass/sibling when a shared
            // base (`Controller`, `TestCase`) is reached — on a large repo that
            // pulls in every controller and test class into the `types` section.
            if !outgoing && TYPE_EDGES.contains(&ewp.edge.edge_type_name.as_str()) {
                continue;
            }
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
        // Same per-item ceiling as the TS engine: an oversized body keeps a
        // line-aligned prefix plus a truncation marker.
        source = Some(
            reader
                .read_symbol(&entry.symbol, &entry.file)
                .map(|body| cap_body_tokens(&body, MAX_ITEM_BODY_TOKENS)),
        );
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

    // ── Task pack producer tests (mirror tests/tools/task-pack.test.ts) ────

    fn pack_test_store(files: &[(&str, &str)]) -> trace_store::Store {
        let store = trace_store::Store::open_in_memory().expect("open in-memory store");
        for (path, content) in files {
            store
                .insert_file(
                    path,
                    Some("javascript"),
                    None,
                    Some(content.len() as i64),
                    None,
                    None,
                )
                .expect("insert file");
        }
        store
    }

    fn pack_check(name: &str, command: &str, timeout_ms: Option<f64>) -> PackVerifyCheck {
        PackVerifyCheck {
            name: Some(name.to_string()),
            command: Some(command.to_string()),
            timeout_ms,
        }
    }

    fn pack_file_paths(pack: &Value) -> Vec<String> {
        pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn task_pack_edit_mode_is_deterministic_and_persisted() {
        let root = TempDir::new("task-pack-edit");
        let app_source = "const answer = 41;\nconsole.log(answer);\n";
        let util_source = "export const add = (a, b) => a + b;\n";
        trace_testkit::write_file(root.path(), "app.js", app_source);
        trace_testkit::write_file(root.path(), "src/util.js", util_source);
        let store = pack_test_store(&[("app.js", app_source), ("src/util.js", util_source)]);
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-data");
        let cfg = PackVerifyConfig::default();
        let task = "fix the bug in app.js where the answer is wrong";
        let budget = pack_clamp_budget(PACK_EXISTING_REPO_TOKEN_BUDGET);

        let pack =
            compute_task_pack_with(&ctx, task, budget, None, &HashMap::new(), &cfg, data.path())
                .unwrap();

        let pack_id = pack["packId"].as_str().unwrap();
        assert_eq!(pack_id.len(), 16, "packId: {pack_id}");
        assert!(
            pack_id
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "packId must be lowercase hex: {pack_id}"
        );
        assert_eq!(pack["task"], task);
        assert_eq!(pack["mode"], "edit");
        assert_eq!(
            pack["root"].as_str().unwrap(),
            ctx.project_root.to_string_lossy()
        );
        let base_ok = pack["base"].is_null()
            || pack["base"]
                .as_str()
                .map(|s| {
                    s.len() == 40
                        && s.chars()
                            .all(|c| c.is_ascii_hexdigit() && c.is_ascii_lowercase())
                })
                .unwrap_or(false);
        assert!(base_ok, "unexpected base: {}", pack["base"]);
        assert_eq!(pack["maxAttempts"], 3);
        assert_eq!(pack["attempts"], 0);
        assert_eq!(pack["tokenBudget"], 16_000);
        assert_eq!(pack["patchContract"]["files"], PACK_PATCH_CONTRACT_FILES);
        assert_eq!(pack["patchContract"]["edits"], PACK_PATCH_CONTRACT_EDITS);
        assert!(pack["estimatedTokens"].as_i64().unwrap() > 0);

        let files = pack["files"].as_array().unwrap();
        assert_eq!(pack_file_paths(&pack), vec!["app.js"]);
        assert_eq!(pack["allowedPaths"], json!(["app.js"]));
        assert_eq!(files[0]["status"], "existing");
        assert_eq!(
            files[0]["sha256"],
            common::sha256_hex(app_source.as_bytes())
        );
        assert_eq!(files[0]["content"], app_source);
        assert!(files[0].get("truncated").is_none());
        // Per-file syntax checks are NOT baked into the pack: verify_patch
        // auto-detects them for changed files only.
        assert_eq!(pack["checks"], json!([]));

        // Persisted under <data_dir>/task_packs/<packId>.json, identical.
        let pack_file = data
            .path()
            .join("task_packs")
            .join(format!("{pack_id}.json"));
        let persisted: Value =
            serde_json::from_str(&fs::read_to_string(&pack_file).unwrap()).unwrap();
        assert_eq!(persisted, pack);

        // Determinism: same inputs -> identical pack (including packId).
        let again =
            compute_task_pack_with(&ctx, task, budget, None, &HashMap::new(), &cfg, data.path())
                .unwrap();
        assert_eq!(again, pack);

        // Different task -> different packId and includes the mentioned file.
        let other = compute_task_pack_with(
            &ctx,
            "fix the bug in src/util.js",
            budget,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_ne!(other["packId"], pack["packId"]);
        assert!(pack_file_paths(&other).contains(&"src/util.js".to_string()));
    }

    #[test]
    fn task_pack_truncates_within_budget_and_clamps() {
        let root = TempDir::new("task-pack-budget");
        let big_lines: Vec<String> = (0..500)
            .map(|i| format!("const value{i} = {i}; // filler line"))
            .collect();
        let big_source = format!("{}\n", big_lines.join("\n"));
        trace_testkit::write_file(root.path(), "big.js", &big_source);
        let store = pack_test_store(&[("big.js", &big_source)]);
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-budget-data");
        let cfg = PackVerifyConfig::default();

        let pack = compute_task_pack_with(
            &ctx,
            "fix the bug in big.js",
            400,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(pack["tokenBudget"], 400);
        assert!(pack["estimatedTokens"].as_i64().unwrap() <= 400);
        let big = &pack["files"][0];
        assert_eq!(big["path"], "big.js");
        assert_eq!(big["status"], "existing");
        assert_eq!(big["sha256"], common::sha256_hex(big_source.as_bytes()));
        assert_eq!(big["truncated"], true);
        let content = big["content"].as_str().unwrap();
        assert!(!content.is_empty());
        assert!(content.len() < big_source.len());
        assert!(big_source.starts_with(content), "not a line-aligned prefix");

        // Out-of-range budgets are clamped to [100, 30000]; default is 3000.
        assert_eq!(pack_clamp_budget(999_999), 30_000);
        assert_eq!(pack_clamp_budget(1), 100);
        assert_eq!(pack_clamp_budget(PACK_DEFAULT_TOKEN_BUDGET), 3000);
        assert_eq!(pack_clamp_budget(PACK_EXISTING_REPO_TOKEN_BUDGET), 16_000);
        assert_eq!(pack_clamp_budget(-5), 100);

        let low = compute_task_pack_with(
            &ctx,
            "fix the bug in big.js",
            pack_clamp_budget(1),
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(low["tokenBudget"], 100);
        let low_file = &low["files"][0];
        assert_eq!(low_file["truncated"], true);
        assert!(!low_file["content"].as_str().unwrap().is_empty());
        assert!(low_file["content"].as_str().unwrap().len() < big_source.len());
        assert_eq!(
            low_file["sha256"],
            common::sha256_hex(big_source.as_bytes())
        );

        // Timeouts use the same clamp + round semantics as TS `clampTimeoutMs`.
        assert_eq!(pack_timeout_from_f64(999.4), 1000);
        assert_eq!(pack_timeout_from_f64(30_000.6), 30_001);
        assert_eq!(pack_timeout_from_f64(180_000.4), 180_000);
    }

    #[test]
    fn task_pack_greenfield_defaults_create_files() {
        let root = TempDir::new("task-pack-create");
        let ctx = ToolContext::new(root.path(), pack_test_store(&[]));
        let data = TempDir::new("task-pack-create-data");
        let cfg = PackVerifyConfig::default();

        let pack = compute_task_pack_with(
            &ctx,
            "create a landing page for a todo app",
            3000,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();

        assert_eq!(pack["mode"], "create");
        assert!(pack["base"].is_null());
        assert_eq!(
            pack["files"],
            json!([
                {"path": "app.js", "status": "new", "content": ""},
                {"path": "index.html", "status": "new", "content": ""},
                {"path": "style.css", "status": "new", "content": ""}
            ])
        );
        assert_eq!(
            pack["allowedPaths"],
            json!(["app.js", "index.html", "style.css"])
        );
        assert_eq!(pack["checks"], json!([]));
        assert!(pack["estimatedTokens"].as_i64().unwrap() > 0);
        assert_eq!(pack["tokenBudget"], 3000);
        let pack_id = pack["packId"].as_str().unwrap();
        let persisted: Value = serde_json::from_str(
            &fs::read_to_string(
                data.path()
                    .join("task_packs")
                    .join(format!("{pack_id}.json")),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(persisted, pack);
    }

    #[test]
    fn task_pack_create_derives_task_filenames_and_honours_explicit_files() {
        let root = TempDir::new("task-pack-create-hints");
        let ctx = ToolContext::new(root.path(), pack_test_store(&[]));
        let data = TempDir::new("task-pack-create-hints-data");
        let cfg = PackVerifyConfig::default();

        let hinted = compute_task_pack_with(
            &ctx,
            "create a greenfield page about.html that loads script.js",
            3000,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(hinted["mode"], "create");
        assert_eq!(pack_file_paths(&hinted), vec!["about.html", "script.js"]);
        for file in hinted["files"].as_array().unwrap() {
            assert_eq!(file["status"], "new");
            assert_eq!(file["content"], "");
        }
        assert_eq!(hinted["checks"], json!([]));

        let explicit = compute_task_pack_with(
            &ctx,
            "create a greenfield page about.html",
            3000,
            Some(&["lib/main.js".to_string()]),
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(
            explicit["files"],
            json!([{"path": "lib/main.js", "status": "new", "content": ""}])
        );
        assert_eq!(explicit["allowedPaths"], json!(["lib/main.js"]));
        assert_eq!(explicit["checks"], json!([]));
    }

    #[test]
    fn task_pack_understand_mode_has_snippets_and_no_checks() {
        let root = TempDir::new("task-pack-understand");
        let source = concat!(
            "export class PaymentService {\n",
            "  charge(amount: number): Promise<Receipt> {\n",
            "    return processCharge(amount);\n",
            "  }\n",
            "}\n"
        );
        trace_testkit::write_file(root.path(), "src/payment.service.ts", source);
        let store = trace_store::Store::open_in_memory().unwrap();
        let file_id = store
            .insert_file(
                "src/payment.service.ts",
                Some("typescript"),
                None,
                Some(source.len() as i64),
                None,
                None,
            )
            .unwrap();
        store
            .insert_symbol(
                file_id,
                trace_store::store::RawSymbol {
                    symbol_id: Some("src/payment.service.ts::PaymentService#class".to_string()),
                    name: "PaymentService".to_string(),
                    kind: "class".to_string(),
                    fqn: Some("PaymentService".to_string()),
                    byte_start: Some(0),
                    byte_end: Some(source.len() as i64),
                    line_start: Some(1),
                    line_end: Some(5),
                    signature: Some("class PaymentService".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-understand-data");
        let cfg = PackVerifyConfig {
            enabled: true,
            run_detected: true,
            timeout_ms: PACK_DEFAULT_CHECK_TIMEOUT_MS,
            checks: vec![pack_check("tests", "npm test", None)],
        };

        let pack = compute_task_pack_with(
            &ctx,
            "how does the PaymentService charge flow work",
            3000,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();

        assert_eq!(pack["mode"], "understand");
        assert_eq!(pack["checks"], json!([]));
        let file = pack["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "src/payment.service.ts")
            .expect("payment service file in pack");
        assert_eq!(file["status"], "existing");
        assert_eq!(file["sha256"], common::sha256_hex(source.as_bytes()));
        let content = file["content"].as_str().unwrap();
        assert!(!content.is_empty());
        assert!(content.contains("PaymentService"), "content: {content}");
    }

    #[test]
    fn task_pack_merges_configured_and_detected_checks() {
        let root = TempDir::new("task-pack-checks");
        let app_source = "console.log(1);\n";
        trace_testkit::write_file(root.path(), "app.js", app_source);
        fs::create_dir_all(root.path().join("node_modules")).unwrap();
        trace_testkit::write_file(root.path(), "pnpm-lock.yaml", "lockfileVersion: 9\n");
        trace_testkit::write_file(
            root.path(),
            "package.json",
            r#"{"scripts":{"test":"node --test","lint":"eslint ."}}"#,
        );
        let ctx = ToolContext::new(root.path(), pack_test_store(&[("app.js", app_source)]));
        let data = TempDir::new("task-pack-checks-data");

        let cfg = PackVerifyConfig {
            enabled: true,
            run_detected: true,
            timeout_ms: 120_000,
            checks: vec![
                pack_check("unit tests", "npm test", Some(30_000.0)),
                pack_check("node-check-app.js", "custom-check", None),
            ],
        };
        let pack = compute_task_pack_with(
            &ctx,
            "fix the bug in app.js",
            3000,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(
            pack["checks"],
            json!([
                {"name": "node-check-app.js", "command": "custom-check", "timeoutMs": 120000},
                {"name": "pnpm-lint", "command": "pnpm run lint", "timeoutMs": 120000},
                {"name": "pnpm-test", "command": "pnpm run test", "timeoutMs": 120000},
                {"name": "unit tests", "command": "npm test", "timeoutMs": 30000}
            ])
        );

        let no_detected = PackVerifyConfig {
            enabled: true,
            run_detected: false,
            timeout_ms: PACK_DEFAULT_CHECK_TIMEOUT_MS,
            checks: vec![pack_check("unit tests", "npm test", None)],
        };
        let pack = compute_task_pack_with(
            &ctx,
            "fix the bug in app.js",
            3000,
            None,
            &HashMap::new(),
            &no_detected,
            data.path(),
        )
        .unwrap();
        assert_eq!(
            pack["checks"],
            json!([{"name": "unit tests", "command": "npm test", "timeoutMs": 60000}])
        );

        let disabled = PackVerifyConfig {
            enabled: false,
            run_detected: true,
            timeout_ms: PACK_DEFAULT_CHECK_TIMEOUT_MS,
            checks: vec![pack_check("unit tests", "npm test", None)],
        };
        let pack = compute_task_pack_with(
            &ctx,
            "fix the bug in app.js",
            3000,
            None,
            &HashMap::new(),
            &disabled,
            data.path(),
        )
        .unwrap();
        assert_eq!(pack["checks"], json!([]));
    }

    #[test]
    fn task_pack_rejects_unsafe_explicit_files() {
        let root = TempDir::new("task-pack-unsafe");
        let ctx = ToolContext::new(root.path(), pack_test_store(&[]));
        let data = TempDir::new("task-pack-unsafe-data");
        let cfg = PackVerifyConfig::default();
        let err = compute_task_pack_with(
            &ctx,
            "create a page",
            3000,
            Some(&["../evil.js".to_string()]),
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("invalid files entry: ../evil.js"),
            "{message}"
        );
        assert!(normalize_pack_rel_path("../evil.js").is_none());
        assert!(normalize_pack_rel_path("/etc/passwd").is_none());
        assert!(normalize_pack_rel_path("C:\\Windows\\system32").is_none());
        assert_eq!(
            normalize_pack_rel_path("./src//a.js"),
            Some("src/a.js".to_string())
        );
    }

    #[test]
    fn task_pack_sensitive_path_port_matches_ts_matrix() {
        for excluded in [
            ".env",
            ".env.local",
            "config/.env",
            "app.env",
            "server.pem",
            "certs/server.pem",
            "private.key",
            "certs/id_rsa.pub",
            "credentials.json",
            "service-account-prod.json",
            "app.credentials",
            "auth.token",
            "config.secrets",
            ".htpasswd",
            ".npmrc",
            "config/secrets/database.yaml",
            "k8s/secrets/db.yml",
            "infra/secrets/terraform.tfvars",
            "project/secrets/subdir/config.yaml",
            "config/SECRETS/database.yaml",
            "app-secret.yaml",
        ] {
            assert!(
                pack_is_sensitive_file(excluded),
                "{excluded} should be sensitive"
            );
        }
        for indexed in [
            "src/index.ts",
            "src/secret-utils.ts",
            "secretManager.py",
            "secrets.rs",
            "internal/secrets/router.go",
            "config/secrets/validator.py",
            "src/secrets/README.md",
            "services/secrets-manager/config.yaml",
            "my-secret-store/config.yaml",
            "package.json",
            "tsconfig.json",
            "docs/secrets-handling.md",
        ] {
            assert!(
                !pack_is_sensitive_file(indexed),
                "{indexed} should not be sensitive"
            );
        }
    }

    #[test]
    fn task_pack_rejects_sensitive_env_gitignored_and_escaping_paths() {
        let root = TempDir::new("task-pack-safe");
        let outside = TempDir::new("task-pack-outside");
        let app_source = "console.log(1);\n";
        trace_testkit::write_file(root.path(), "app.js", app_source);
        trace_testkit::write_file(root.path(), ".env", "API_TOKEN=super-secret-env\n");
        trace_testkit::write_file(
            root.path(),
            "credentials.json",
            "{\"password\":\"super-secret-cred\"}\n",
        );
        trace_testkit::write_file(
            root.path(),
            "secrets/db.yaml",
            "password: super-secret-yaml\n",
        );
        trace_testkit::write_file(root.path(), "ignored.js", "const v = \"secret-ignored\";\n");
        trace_testkit::write_file(
            root.path(),
            "untracked.js",
            "const v = \"secret-untracked\";\n",
        );
        trace_testkit::write_file(
            outside.path(),
            "outside.js",
            "const v = \"outside-secret\";\n",
        );

        let store = pack_test_store(&[
            ("app.js", app_source),
            ("ignored.js", "const v = \"secret-ignored\";\n"),
        ]);
        store
            .insert_file(".env", Some("env"), None, Some(27), None, None)
            .unwrap();
        let ignored_id = store
            .get_file("ignored.js")
            .unwrap()
            .expect("ignored row")
            .id;
        store.update_file_gitignored(ignored_id, true).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                outside.path().join("outside.js"),
                root.path().join("link.js"),
            )
            .unwrap();
            store
                .insert_file("link.js", Some("javascript"), None, None, None, None)
                .unwrap();
        }
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-safe-data");
        let cfg = PackVerifyConfig::default();
        let task = "fix the bug in app.js and update .env credentials.json secrets/db.yaml ignored.js untracked.js link.js";
        let explicit: Vec<String> = [
            ".env",
            "credentials.json",
            "secrets/db.yaml",
            "ignored.js",
            "untracked.js",
            "link.js",
            "app.js",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();

        let pack = compute_task_pack_with(
            &ctx,
            task,
            3000,
            Some(&explicit),
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(pack_file_paths(&pack), vec!["app.js"]);
        assert_eq!(pack["allowedPaths"], json!(["app.js"]));
        let rendered = pack.to_string();
        for secret in [
            "super-secret-env",
            "super-secret-cred",
            "super-secret-yaml",
            "secret-ignored",
            "secret-untracked",
            "outside-secret",
        ] {
            assert!(!rendered.contains(secret), "leaked {secret}: {rendered}");
        }

        let hinted =
            compute_task_pack_with(&ctx, task, 3000, None, &HashMap::new(), &cfg, data.path())
                .unwrap();
        assert_eq!(pack_file_paths(&hinted), vec!["app.js"]);
        assert!(!hinted.to_string().contains("super-secret"));
    }

    #[test]
    fn task_pack_create_mode_marks_existing_files_and_skips_disk_collisions() {
        let root = TempDir::new("task-pack-create-existing");
        let server_source = "function route() { return 1; }\n";
        let html_source = "<!doctype html>\n";
        trace_testkit::write_file(root.path(), "src/server.js", server_source);
        trace_testkit::write_file(root.path(), "index.html", html_source);
        trace_testkit::write_file(root.path(), "untracked.js", "console.log(1);\n");
        trace_testkit::write_file(root.path(), "ignored.js", "console.log(2);\n");

        let store = pack_test_store(&[
            ("src/server.js", server_source),
            ("index.html", html_source),
            ("ignored.js", "console.log(2);\n"),
        ]);
        let ignored_id = store
            .get_file("ignored.js")
            .unwrap()
            .expect("ignored row")
            .id;
        store.update_file_gitignored(ignored_id, true).unwrap();
        let ctx = ToolContext::new(root.path(), store);
        let data = TempDir::new("task-pack-create-existing-data");
        let cfg = PackVerifyConfig::default();
        let explicit: Vec<String> = [
            "src/server.js",
            "index.html",
            "app.js",
            "untracked.js",
            "ignored.js",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();

        let pack = compute_task_pack_with(
            &ctx,
            "create a new route in src/server.js",
            3000,
            Some(&explicit),
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(pack["mode"], "create");
        assert_eq!(
            pack["allowedPaths"],
            json!(["app.js", "index.html", "src/server.js"])
        );
        let files = pack["files"].as_array().unwrap();
        let server = files.iter().find(|f| f["path"] == "src/server.js").unwrap();
        assert_eq!(server["status"], "existing");
        assert_eq!(
            server["sha256"],
            common::sha256_hex(server_source.as_bytes())
        );
        assert_eq!(server["content"], server_source);
        let html = files.iter().find(|f| f["path"] == "index.html").unwrap();
        assert_eq!(html["status"], "existing");
        assert_eq!(html["sha256"], common::sha256_hex(html_source.as_bytes()));
        assert_eq!(
            files.iter().find(|f| f["path"] == "app.js").unwrap(),
            &json!({"path": "app.js", "status": "new", "content": ""})
        );
        assert!(files.iter().all(|f| f["path"] != "untracked.js"));
        assert!(files.iter().all(|f| f["path"] != "ignored.js"));

        let green = compute_task_pack_with(
            &ctx,
            "create a landing page",
            3000,
            None,
            &HashMap::new(),
            &cfg,
            data.path(),
        )
        .unwrap();
        assert_eq!(
            pack_file_paths(&green),
            vec!["app.js", "index.html", "style.css"]
        );
        let green_files = green["files"].as_array().unwrap();
        assert_eq!(
            green_files
                .iter()
                .find(|f| f["path"] == "index.html")
                .unwrap()["status"],
            "existing"
        );
        assert_eq!(
            green_files.iter().find(|f| f["path"] == "app.js").unwrap()["status"],
            "new"
        );
    }
}
