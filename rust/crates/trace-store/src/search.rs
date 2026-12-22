// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Retrieval primitives for the `search` tool (port of `src/db/fts.ts`,
//! `src/db/fuzzy.ts` and `src/scoring/pagerank.ts`).
//!
//! This module owns the SQL that backs the MCP `search` tool so the tool
//! layer in `trace-mcp` can stay pure ranking/projection logic. It talks to
//! the database through the public `Store::connection()` handle, which keeps
//! the WP-A repository ownership boundaries intact: nothing in `store.rs` or
//! `schema.rs` needs to change to extend retrieval.
//!
//! Parity notes:
//! - `search_fts` mirrors `src/db/fts.ts` exactly: FTS5 `bm25(10, 5, 3, 1)` on
//!   `symbols_fts`, implicit-AND phrase query from `escape_fts_query`, the
//!   markdown (`heading`/`tag`) and synthetic `__module__*` default guards.
//! - `fuzzy_search` mirrors `src/db/fuzzy.ts`: trigram `MATCH` candidates
//!   against `symbols_name_tri` (LIKE fallback for queries shorter than three
//!   chars), Jaccard similarity, Levenshtein re-ranking.
//! - `compute_pagerank` mirrors `src/scoring/pagerank.ts` (20 iterations,
//!   damping 0.85, sink-mass redistribution). `Store::cached_pagerank` adds the
//!   same edge-count-validated memo used by the TS hot path.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OptionalExtension, Row};
use trace_core::{FileRow, Result, SymbolRow, TraceError};

/// Kinds emitted by the markdown plugin, excluded from generic code symbol
/// searches unless the caller explicitly asks for markdown.
pub const MARKDOWN_SYMBOL_KINDS: [&str; 2] = ["heading", "tag"];

const SYMBOL_COLS: &str = "s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
    s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, s.metadata, \
    s.cyclomatic, s.max_nesting, s.param_count";
const FILE_COLS: &str = "f.id, f.path, f.language, f.framework_role, f.status, f.content_hash, \
    f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms";

const IN_CLAUSE_CHUNK: usize = 900;

/// Filters accepted by [`search_fts`] (port of `FtsFilters`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FtsFilters {
    pub kind: Option<String>,
    pub language: Option<String>,
    pub file_pattern: Option<String>,
    /// Exclude markdown `heading`/`tag` symbols unless the query explicitly
    /// asks for markdown via `kind`, `language`, or `file_pattern`.
    pub exclude_markdown: bool,
    /// Exclude synthetic `__module__*` pseudo-symbols unless the query names
    /// `__module__` itself.
    pub exclude_module_bodies: bool,
}

/// One BM25-ranked FTS hit (port of `FtsResult`).
#[derive(Debug, Clone)]
pub struct FtsResult {
    /// `symbols.id` (numeric row id).
    pub symbol_id: i64,
    /// `bm25(symbols_fts, 10, 5, 3, 1)` — negative, lower is better.
    pub rank: f64,
    pub name: String,
    pub fqn: Option<String>,
    pub kind: String,
    pub file_id: i64,
    pub symbol_id_str: String,
}

/// True when `name` is a synthetic module-body pseudo-symbol.
pub fn is_module_body_name(name: &str) -> bool {
    name.starts_with("__module__")
}

/// True when the caller explicitly asked for module bodies by querying for
/// `__module__`.
pub fn query_wants_module_bodies(query: &str) -> bool {
    query.contains("__module__")
}

/// Escape an FTS5 query exactly like `escapeFtsQuery` in `src/db/fts.ts`:
/// strip FTS syntax characters, drop whole-word boolean operators, then quote
/// each remaining term so terms combine with implicit AND.
pub fn escape_fts_query(query: &str) -> String {
    // 1. Replace FTS5 syntax characters with spaces and 2. strip whole-word
    //    case-insensitive OR / AND / NOT in one pass. A word boundary in JS
    //    `\b` sits between a word char ([A-Za-z0-9_]) and a non-word char, so
    //    scanning ASCII word runs is equivalent for the patterns we care
    //    about. The TS pipeline maps syntax chars and other non-word chars to
    //    separators too, so treating both as a flush + separator is identical.
    let mut stripped = String::with_capacity(query.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.eq_ignore_ascii_case("OR")
            || word.eq_ignore_ascii_case("AND")
            || word.eq_ignore_ascii_case("NOT")
        {
            out.push(' ');
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for ch in query.chars() {
        if matches!(
            ch,
            '\'' | '"'
                | '('
                | ')'
                | '{'
                | '}'
                | '['
                | ']'
                | '*'
                | ':'
                | '^'
                | '~'
                | '!'
                | '@'
                | '#'
                | '$'
                | '%'
                | '&'
        ) {
            flush(&mut word, &mut stripped);
            stripped.push(' ');
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            word.push(ch);
        } else {
            flush(&mut word, &mut stripped);
            stripped.push(ch);
        }
    }
    flush(&mut word, &mut stripped);

    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    let mut first = true;
    for term in trimmed.split_whitespace() {
        if first {
            first = false;
        } else {
            out.push(' ');
        }
        out.push('"');
        out.push_str(term);
        out.push('"');
    }
    out
}

/// Convert `file_pattern` to a SQL LIKE pattern: plain patterns match as a
/// substring (`%pattern%`), patterns with `*`/`?` map to LIKE wildcards.
pub fn file_pattern_to_like(pattern: &str) -> String {
    if !pattern.contains(['*', '?']) {
        let mut out = String::with_capacity(pattern.len() + 2);
        out.push('%');
        out.push_str(pattern);
        out.push('%');
        return out;
    }
    let mut out = String::with_capacity(pattern.len());
    for ch in pattern.chars() {
        match ch {
            '*' => out.push('%'),
            '?' => out.push('_'),
            other => out.push(other),
        }
    }
    out
}

fn asking_for_markdown_files(file_pattern: &str) -> bool {
    // TS: /\.(md|mdx|markdown|qmd)\b/i.test(filePattern)
    let lower = file_pattern.to_ascii_lowercase();
    for ext in [".md", ".mdx", ".markdown", ".qmd"] {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(ext) {
            let end = from + pos + ext.len();
            let boundary = lower[end..]
                .chars()
                .next()
                .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if boundary {
                return true;
            }
            from = from + pos + 1;
        }
    }
    false
}

/// Port of `searchFts` (`src/db/fts.ts`).
///
/// BM25 column weights: name 10, fqn 5, signature 3, summary 1. Results are
/// ordered by the raw BM25 score ascending (SQLite returns negative scores;
/// lower = better).
pub fn search_fts(
    conn: &Connection,
    query: &str,
    limit: usize,
    offset: usize,
    filters: &FtsFilters,
) -> Result<Vec<FtsResult>> {
    let escaped = escape_fts_query(query);
    if escaped.is_empty() {
        return Ok(Vec::new());
    }

    let mut conditions: Vec<String> = vec!["symbols_fts MATCH ?".to_string()];
    let mut params: Vec<Value> = vec![Value::Text(escaped)];

    if let Some(kind) = &filters.kind {
        conditions.push("s.kind = ?".to_string());
        params.push(Value::Text(kind.clone()));
    }
    if let Some(language) = &filters.language {
        conditions.push("f.language = ?".to_string());
        params.push(Value::Text(language.clone()));
    }
    if let Some(file_pattern) = &filters.file_pattern {
        conditions.push("f.path LIKE ?".to_string());
        params.push(Value::Text(file_pattern_to_like(file_pattern)));
    }

    let asking_for_markdown_kind = filters
        .kind
        .as_deref()
        .map(|k| MARKDOWN_SYMBOL_KINDS.contains(&k))
        .unwrap_or(false);
    let asking_for_markdown_language = filters.language.as_deref() == Some("markdown");
    let asking_for_markdown_files = filters
        .file_pattern
        .as_deref()
        .map(asking_for_markdown_files)
        .unwrap_or(false);
    if filters.exclude_markdown
        && !asking_for_markdown_kind
        && !asking_for_markdown_language
        && !asking_for_markdown_files
    {
        conditions.push("s.kind NOT IN (?,?)".to_string());
        for kind in MARKDOWN_SYMBOL_KINDS {
            params.push(Value::Text(kind.to_string()));
        }
    }

    if filters.exclude_module_bodies && !query_wants_module_bodies(query) {
        conditions.push("s.name NOT GLOB '__module__*'".to_string());
    }

    let needs_file_join = filters.language.is_some() || filters.file_pattern.is_some();
    let file_join = if needs_file_join {
        "JOIN files f ON f.id = s.file_id"
    } else {
        ""
    };

    let sql = format!(
        "SELECT \
           s.id AS symbolId, \
           bm25(symbols_fts, 10.0, 5.0, 3.0, 1.0) AS rank, \
           s.name, s.fqn, s.kind, s.file_id AS fileId, s.symbol_id AS symbolIdStr \
         FROM symbols_fts fts \
         JOIN symbols s ON s.id = fts.rowid \
         {file_join} \
         WHERE {} \
         ORDER BY 2 \
         LIMIT ? OFFSET ?",
        conditions.join(" AND ")
    );
    params.push(Value::Integer(limit as i64));
    params.push(Value::Integer(offset as i64));

    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params_from_iter(params.iter()), |row| {
            Ok(FtsResult {
                symbol_id: row.get(0)?,
                rank: row.get(1)?,
                name: row.get(2)?,
                fqn: row.get(3)?,
                kind: row.get(4)?,
                file_id: row.get(5)?,
                symbol_id_str: row.get(6)?,
            })
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::with_capacity(limit.min(256));
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

// ── Fuzzy search ────────────────────────────────────────────────────────────

/// Filters accepted by [`fuzzy_search`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FuzzyFilters {
    pub kind: Option<String>,
    pub language: Option<String>,
    pub file_pattern: Option<String>,
}

/// Options accepted by [`fuzzy_search`].
#[derive(Debug, Clone)]
pub struct FuzzyOptions {
    pub threshold: f64,
    pub max_edit_distance: i64,
    pub limit: usize,
    pub filters: FuzzyFilters,
}

impl Default for FuzzyOptions {
    fn default() -> Self {
        Self {
            threshold: 0.3,
            max_edit_distance: 3,
            limit: 20,
            filters: FuzzyFilters::default(),
        }
    }
}

/// One fuzzy match with Jaccard similarity and Levenshtein distance.
#[derive(Debug, Clone)]
pub struct FuzzyMatch {
    pub symbol_id: i64,
    pub symbol_id_str: String,
    pub name: String,
    pub fqn: Option<String>,
    pub kind: String,
    pub file_id: i64,
    pub similarity: f64,
    pub edit_distance: i64,
}

/// Generate trigrams from a string. `"User"` → `["use", "ser"]`; strings
/// shorter than three characters yield the lowercased string itself.
pub fn generate_trigrams(text: &str) -> Vec<String> {
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    if lower.len() < 3 {
        return vec![lower.into_iter().collect()];
    }
    let mut out = Vec::with_capacity(lower.len() - 2);
    for i in 0..=lower.len() - 3 {
        out.push(lower[i..i + 3].iter().collect());
    }
    out
}

/// Trigram set of an already-lowercased string, borrowing slices of `lower`
/// so candidate scoring does not allocate a `String` per trigram.
fn trigram_set_lower(lower: &str) -> HashSet<&str> {
    if lower.is_ascii() {
        let bytes = lower.as_bytes();
        if bytes.len() < 3 {
            let mut set = HashSet::with_capacity(1);
            set.insert(lower);
            return set;
        }
        let mut set = HashSet::with_capacity(bytes.len() - 2);
        for i in 0..=bytes.len() - 3 {
            set.insert(&lower[i..i + 3]);
        }
        return set;
    }
    let mut boundaries: Vec<usize> = lower.char_indices().map(|(i, _)| i).collect();
    boundaries.push(lower.len());
    let count = boundaries.len() - 1;
    if count < 3 {
        let mut set = HashSet::with_capacity(1);
        set.insert(lower);
        return set;
    }
    let mut set = HashSet::with_capacity(count - 2);
    for i in 0..=count - 3 {
        set.insert(&lower[boundaries[i]..boundaries[i + 3]]);
    }
    set
}

fn jaccard_similarity(a: &HashSet<&str>, b: &HashSet<&str>) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let intersection = a.iter().filter(|t| b.contains(*t)).count();
    let union = a.len() + b.len() - intersection;
    if union == 0 {
        0.0
    } else {
        intersection as f64 / union as f64
    }
}

fn levenshtein_rows<T: PartialEq>(
    a: &[T],
    b: &[T],
    prev: &mut Vec<i64>,
    curr: &mut Vec<i64>,
) -> i64 {
    if a.is_empty() {
        return b.len() as i64;
    }
    if b.is_empty() {
        return a.len() as i64;
    }
    prev.clear();
    prev.extend(0..=b.len() as i64);
    curr.clear();
    curr.resize(b.len() + 1, 0);
    for (i, ca) in a.iter().enumerate() {
        curr[0] = (i + 1) as i64;
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == cb { 0 } else { 1 };
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(prev, curr);
    }
    prev[b.len()]
}

/// Levenshtein edit distance (port of `fastest-levenshtein` for the ASCII /
/// BMP identifiers search compares).
pub fn levenshtein(a: &str, b: &str) -> i64 {
    let mut prev = Vec::new();
    let mut curr = Vec::new();
    if a.is_ascii() && b.is_ascii() {
        return levenshtein_rows(a.as_bytes(), b.as_bytes(), &mut prev, &mut curr);
    }
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    levenshtein_rows(&a, &b, &mut prev, &mut curr)
}

fn append_quoted_trigram(out: &mut String, trigram: &str) {
    out.push('"');
    for ch in trigram.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
}

/// Port of `fuzzySearch` (`src/db/fuzzy.ts`): trigram candidates + Jaccard +
/// Levenshtein re-ranking. Queries shorter than three characters use a LIKE
/// candidate probe; the similarity and edit-distance gates are unchanged.
pub fn fuzzy_search(
    conn: &Connection,
    query: &str,
    options: &FuzzyOptions,
) -> Result<Vec<FuzzyMatch>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }

    let trigrams = generate_trigrams(query);
    // Preserve insertion order (`Set` in TS) for deterministic MATCH strings.
    let mut seen: HashSet<&str> = HashSet::with_capacity(trigrams.len());
    let mut ordered_trigrams: Vec<&str> = Vec::with_capacity(trigrams.len());
    for t in &trigrams {
        if seen.insert(t.as_str()) {
            ordered_trigrams.push(t.as_str());
        }
    }
    let query_lower = query.to_lowercase();
    let query_trigram_set = trigram_set_lower(&query_lower);

    let filters = &options.filters;
    let mut filter_joins = Vec::new();
    let mut filter_conditions = Vec::new();
    let mut filter_params: Vec<Value> = Vec::new();
    if let Some(kind) = &filters.kind {
        filter_conditions.push("s.kind = ?".to_string());
        filter_params.push(Value::Text(kind.clone()));
    }
    if filters.language.is_some() || filters.file_pattern.is_some() {
        filter_joins.push("JOIN files f ON f.id = s.file_id");
        if let Some(language) = &filters.language {
            filter_conditions.push("f.language = ?".to_string());
            filter_params.push(Value::Text(language.clone()));
        }
        if let Some(file_pattern) = &filters.file_pattern {
            filter_conditions.push("f.path LIKE ?".to_string());
            filter_params.push(Value::Text(file_pattern_to_like(file_pattern)));
        }
    }
    let where_extra = if filter_conditions.is_empty() {
        String::new()
    } else {
        format!("AND {}", filter_conditions.join(" AND "))
    };
    let filter_joins = filter_joins.join(" ");

    let use_like_fallback = query.chars().count() < 3;
    let mut sql_params: Vec<Value> = Vec::new();
    let candidate_sql = if use_like_fallback {
        let mut pattern = String::with_capacity(query.len() + 2);
        pattern.push('%');
        for ch in query.chars() {
            if matches!(ch, '\\' | '%' | '_') {
                pattern.push('\\');
            }
            pattern.push(ch);
        }
        pattern.push('%');
        sql_params.push(Value::Text(pattern));
        sql_params.append(&mut filter_params);
        format!(
            "SELECT s.id, s.symbol_id, s.name, s.fqn, s.kind, s.file_id \
             FROM symbols s \
             {filter_joins} \
             WHERE s.name LIKE ? ESCAPE '\\' \
             {where_extra} \
             ORDER BY s.id \
             LIMIT 200"
        )
    } else {
        let mut match_expr = String::new();
        for (i, t) in ordered_trigrams.iter().enumerate() {
            if i > 0 {
                match_expr.push_str(" OR ");
            }
            append_quoted_trigram(&mut match_expr, t);
        }
        sql_params.push(Value::Text(match_expr));
        sql_params.append(&mut filter_params);
        format!(
            "SELECT s.id, s.symbol_id, s.name, s.fqn, s.kind, s.file_id \
             FROM symbols_name_tri tri \
             JOIN symbols s ON s.id = tri.rowid \
             {filter_joins} \
             WHERE symbols_name_tri MATCH ? \
             {where_extra} \
             ORDER BY rank \
             LIMIT 200"
        )
    };

    let mut stmt = conn
        .prepare_cached(&candidate_sql)
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params_from_iter(sql_params.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .map_err(TraceError::db)?;
    let candidates = collect_rows(rows)?;
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let query_char_count = query_lower.chars().count();
    let mut lev_prev = Vec::new();
    let mut lev_curr = Vec::new();
    let mut results: Vec<FuzzyMatch> = Vec::new();
    for (id, symbol_id_str, name, fqn, kind, file_id) in candidates {
        let name_lower = name.to_lowercase();
        let name_trigrams = trigram_set_lower(&name_lower);
        let similarity = jaccard_similarity(&query_trigram_set, &name_trigrams);
        if similarity < options.threshold {
            continue;
        }
        let name_char_count = name_lower.chars().count();
        if (query_char_count as i64 - name_char_count as i64).abs() > options.max_edit_distance {
            continue;
        }
        let edit_distance = if query_lower.is_ascii() && name_lower.is_ascii() {
            levenshtein_rows(
                query_lower.as_bytes(),
                name_lower.as_bytes(),
                &mut lev_prev,
                &mut lev_curr,
            )
        } else {
            let q_chars: Vec<char> = query_lower.chars().collect();
            let n_chars: Vec<char> = name_lower.chars().collect();
            levenshtein_rows(&q_chars, &n_chars, &mut lev_prev, &mut lev_curr)
        };
        if edit_distance > options.max_edit_distance {
            continue;
        }
        results.push(FuzzyMatch {
            symbol_id: id,
            symbol_id_str,
            name,
            fqn,
            kind,
            file_id,
            similarity,
            edit_distance,
        });
    }

    results.sort_by(|a, b| {
        let sim_diff = b.similarity - a.similarity;
        if sim_diff.abs() > 0.01 {
            sim_diff
                .partial_cmp(&0.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        } else {
            a.edit_distance.cmp(&b.edit_distance)
        }
    });
    results.truncate(options.limit);
    Ok(results)
}

// ── PageRank ────────────────────────────────────────────────────────────────

/// Simple PageRank over the unified `edges` table (only `resolved = 1`),
/// mirroring `computePageRank` in `src/scoring/pagerank.ts`.
pub fn compute_pagerank(
    conn: &Connection,
    iterations: usize,
    damping: f64,
) -> Result<HashMap<i64, f64>> {
    let mut stmt = conn
        .prepare_cached("SELECT source_node_id, target_node_id FROM edges WHERE resolved = 1")
        .map_err(TraceError::db)?;
    let edge_iter = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(TraceError::db)?;
    let edges = collect_rows(edge_iter)?;

    let mut node_seen = HashSet::new();
    let mut nodes: Vec<i64> = Vec::new();
    let mut outgoing: HashMap<i64, Vec<i64>> = HashMap::new();
    for (source, target) in edges {
        if node_seen.insert(source) {
            nodes.push(source);
        }
        if node_seen.insert(target) {
            nodes.push(target);
        }
        outgoing.entry(source).or_default().push(target);
    }
    let n = nodes.len();
    let mut scores: HashMap<i64, f64> = HashMap::with_capacity(n);
    if n == 0 {
        return Ok(scores);
    }
    let initial = 1.0 / n as f64;
    for node in &nodes {
        scores.insert(*node, initial);
    }
    let base = (1.0 - damping) / n as f64;

    for _ in 0..iterations {
        let mut new_scores: HashMap<i64, f64> = HashMap::with_capacity(n);
        for node in &nodes {
            new_scores.insert(*node, base);
        }
        let mut sink_mass = 0.0f64;
        for node in &nodes {
            let score = *scores.get(node).unwrap_or(&0.0);
            match outgoing.get(node) {
                Some(targets) if !targets.is_empty() => {
                    let share = score * damping / targets.len() as f64;
                    for target in targets {
                        *new_scores.entry(*target).or_insert(base) += share;
                    }
                }
                _ => {
                    sink_mass += score * damping;
                }
            }
        }
        if sink_mass > 0.0 {
            let sink_share = sink_mass / n as f64;
            for node in &nodes {
                *new_scores.entry(*node).or_insert(base) += sink_share;
            }
        }
        scores = new_scores;
    }
    Ok(scores)
}

// ── Batched repository helpers ──────────────────────────────────────────────

fn placeholders(count: usize) -> String {
    let mut out = String::new();
    for i in 0..count {
        if i > 0 {
            out.push(',');
        }
        out.push('?');
    }
    out
}

fn map_symbol_offset(row: &Row<'_>, o: usize) -> rusqlite::Result<SymbolRow> {
    Ok(SymbolRow {
        id: row.get(o)?,
        file_id: row.get(o + 1)?,
        symbol_id: row.get(o + 2)?,
        name: row.get(o + 3)?,
        kind: row.get(o + 4)?,
        fqn: row.get(o + 5)?,
        parent_id: row.get(o + 6)?,
        signature: row.get(o + 7)?,
        summary: row.get(o + 8)?,
        byte_start: row.get(o + 9)?,
        byte_end: row.get(o + 10)?,
        line_start: row.get(o + 11)?,
        line_end: row.get(o + 12)?,
        metadata: row.get(o + 13)?,
        cyclomatic: row.get(o + 14)?,
        max_nesting: row.get(o + 15)?,
        param_count: row.get(o + 16)?,
    })
}

fn map_file_offset(row: &Row<'_>, o: usize) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: row.get(o)?,
        path: row.get(o + 1)?,
        language: row.get(o + 2)?,
        framework_role: row.get(o + 3)?,
        status: row.get(o + 4)?,
        content_hash: row.get(o + 5)?,
        byte_length: row.get(o + 6)?,
        indexed_at: row.get(o + 7)?,
        metadata: row.get(o + 8)?,
        workspace: row.get(o + 9)?,
        gitignored: row.get(o + 10)?,
        mtime_ms: row.get(o + 11)?,
    })
}

fn collect_rows<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Batch-fetch symbols by numeric `symbols.id` (chunked at 900 variables).
pub fn get_symbols_by_ids(conn: &Connection, ids: &[i64]) -> Result<HashMap<i64, SymbolRow>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(IN_CLAUSE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.id IN ({})",
            placeholders(chunk.len())
        );
        let values: Vec<Value> = chunk.iter().map(|id| Value::Integer(*id)).collect();
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                map_symbol_offset(row, 0)
            })
            .map_err(TraceError::db)?;
        for row in collect_rows(rows)? {
            out.insert(row.id, row);
        }
    }
    Ok(out)
}

/// Batch-fetch symbols by string `symbols.symbol_id`.
pub fn get_symbols_by_symbol_ids(
    conn: &Connection,
    symbol_ids: &[String],
) -> Result<HashMap<String, SymbolRow>> {
    let mut out = HashMap::new();
    for chunk in symbol_ids.chunks(IN_CLAUSE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.symbol_id IN ({})",
            placeholders(chunk.len())
        );
        let values: Vec<Value> = chunk.iter().map(|id| Value::Text(id.clone())).collect();
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                map_symbol_offset(row, 0)
            })
            .map_err(TraceError::db)?;
        for row in collect_rows(rows)? {
            out.insert(row.symbol_id.clone(), row);
        }
    }
    Ok(out)
}

/// Batch-fetch files by numeric `files.id`.
pub fn get_files_by_ids(conn: &Connection, ids: &[i64]) -> Result<HashMap<i64, FileRow>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(IN_CLAUSE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {FILE_COLS} FROM files f WHERE f.id IN ({})",
            placeholders(chunk.len())
        );
        let values: Vec<Value> = chunk.iter().map(|id| Value::Integer(*id)).collect();
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                map_file_offset(row, 0)
            })
            .map_err(TraceError::db)?;
        for row in collect_rows(rows)? {
            out.insert(row.id, row);
        }
    }
    Ok(out)
}

/// Batch-fetch files by exact `files.path`.
pub fn get_files_by_paths(conn: &Connection, paths: &[String]) -> Result<HashMap<String, FileRow>> {
    let mut out = HashMap::new();
    for chunk in paths.chunks(IN_CLAUSE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT {FILE_COLS} FROM files f WHERE f.path IN ({})",
            placeholders(chunk.len())
        );
        let values: Vec<Value> = chunk.iter().map(|p| Value::Text(p.clone())).collect();
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                map_file_offset(row, 0)
            })
            .map_err(TraceError::db)?;
        for row in collect_rows(rows)? {
            out.insert(row.path.clone(), row);
        }
    }
    Ok(out)
}

/// Map symbol row ids (or other ref ids) to unified `nodes.id` for a node type.
pub fn get_node_ids_batch(
    conn: &Connection,
    node_type: &str,
    ref_ids: &[i64],
) -> Result<HashMap<i64, i64>> {
    let mut out = HashMap::new();
    for chunk in ref_ids.chunks(IN_CLAUSE_CHUNK) {
        if chunk.is_empty() {
            continue;
        }
        let sql = format!(
            "SELECT ref_id, id FROM nodes WHERE node_type = ? AND ref_id IN ({})",
            placeholders(chunk.len())
        );
        let mut values: Vec<Value> = Vec::with_capacity(chunk.len() + 1);
        values.push(Value::Text(node_type.to_string()));
        values.extend(chunk.iter().map(|id| Value::Integer(*id)));
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(values.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for (ref_id, node_id) in collect_rows(rows)? {
            out.insert(ref_id, node_id);
        }
    }
    Ok(out)
}

/// `SELECT * FROM symbols WHERE fqn = ?` (first row), matching the prepared
/// statement used by `resolveExactLookup`.
pub fn get_symbol_by_fqn(conn: &Connection, fqn: &str) -> Result<Option<SymbolRow>> {
    let sql = format!("SELECT {SYMBOL_COLS} FROM symbols s WHERE s.fqn = ?1 LIMIT 1");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    stmt.query_row([fqn], |row| map_symbol_offset(row, 0))
        .optional()
        .map_err(TraceError::db)
}

/// Count populated rows in `symbol_embeddings` (fusion similarity gate).
pub fn count_embeddings(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) AS cnt FROM symbol_embeddings", [], |row| {
        row.get::<_, i64>(0)
    })
    .unwrap_or(0)
}

/// Read a `repo_metadata` value; missing table/key → `None`.
pub fn get_repo_metadata(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM repo_metadata WHERE key = ?1",
        [key],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// File row information needed by `search_text` fallback.
#[derive(Debug, Clone)]
pub struct TextSearchFile {
    pub path: String,
    pub language: Option<String>,
}

/// File list for `searchText` (`status != 'error'`, optional language).
pub fn files_for_text_search(
    conn: &Connection,
    language: Option<&str>,
) -> Result<Vec<TextSearchFile>> {
    let (sql, params): (&str, Vec<Value>) = match language {
        Some(language) => (
            "SELECT f.path, f.language FROM files f WHERE f.language = ? AND f.status != 'error'",
            vec![Value::Text(language.to_string())],
        ),
        None => (
            "SELECT f.path, f.language FROM files f WHERE f.status != 'error'",
            Vec::new(),
        ),
    };
    let mut stmt = conn.prepare_cached(sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params_from_iter(params.iter()), |row| {
            Ok(TextSearchFile {
                path: row.get(0)?,
                language: row.get(1)?,
            })
        })
        .map_err(TraceError::db)?;
    collect_rows(rows)
}

// ── Graph traversal (graph_completion named retriever) ──────────────────────

/// One node visited by [`traverse_outgoing`].
#[derive(Debug, Clone)]
pub struct TraverseNode {
    /// `symbol_id` for symbol nodes, file path for file nodes.
    pub id: String,
    /// `"symbol"` or `"file"`.
    pub kind: String,
    pub name: String,
    pub depth: usize,
}

fn start_symbol_node_id(conn: &Connection, symbol_id: &str) -> Option<i64> {
    let symbol_row: Option<i64> = conn
        .query_row(
            "SELECT id FROM symbols WHERE symbol_id = ?1",
            [symbol_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let symbol_row = symbol_row?;
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = 'symbol' AND ref_id = ?1",
        [symbol_row],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

fn describe_node(conn: &Connection, node_id: i64) -> Option<TraverseNode> {
    let (node_type, ref_id): (String, i64) = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [node_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    match node_type.as_str() {
        "symbol" => {
            let (symbol_id, name): (String, String) = conn
                .query_row(
                    "SELECT symbol_id, name FROM symbols WHERE id = ?1",
                    [ref_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .ok()
                .flatten()?;
            Some(TraverseNode {
                id: symbol_id,
                kind: "symbol".to_string(),
                name,
                depth: 0,
            })
        }
        "file" => {
            let path: String = conn
                .query_row("SELECT path FROM files WHERE id = ?1", [ref_id], |row| {
                    row.get(0)
                })
                .optional()
                .ok()
                .flatten()?;
            let base = path.rsplit('/').next().unwrap_or(&path).to_string();
            Some(TraverseNode {
                id: path,
                kind: "file".to_string(),
                name: base,
                depth: 0,
            })
        }
        _ => None,
    }
}

fn fetch_outgoing_neighbors(conn: &Connection, node_id: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare_cached(
        "SELECT e.target_node_id \
         FROM edges e \
         JOIN edge_types et ON e.edge_type_id = et.id \
         WHERE e.source_node_id = ?1",
    ) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([node_id], |row| row.get::<_, i64>(0)) else {
        return out;
    };
    out.extend(rows.flatten());
    out
}

/// BFS over outgoing edges from `start_symbol_id`, mirroring the subset of
/// `traverseGraph` used by the `graph_completion` named retriever.
pub fn traverse_outgoing(
    conn: &Connection,
    start_symbol_id: &str,
    max_depth: usize,
    max_nodes: usize,
) -> Result<Vec<TraverseNode>> {
    let Some(root) = start_symbol_node_id(conn, start_symbol_id) else {
        return Ok(Vec::new());
    };
    let mut visited: HashMap<i64, TraverseNode> = HashMap::new();
    let mut order: Vec<i64> = Vec::new();
    let mut queue: VecDeque<(i64, usize)> = VecDeque::new();
    queue.push_back((root, 0));
    let mut token_sum = 0usize;

    while let Some((node_id, depth)) = queue.pop_front() {
        if visited.contains_key(&node_id) {
            continue;
        }
        let Some(mut desc) = describe_node(conn, node_id) else {
            continue;
        };
        let cost = (desc.id.chars().count() + desc.name.chars().count() + 50).div_ceil(4);
        if token_sum + cost > 4000 {
            break;
        }
        token_sum += cost;
        desc.depth = depth;
        visited.insert(node_id, desc);
        order.push(node_id);
        if visited.len() >= max_nodes {
            break;
        }
        if depth >= max_depth {
            continue;
        }
        for neighbor in fetch_outgoing_neighbors(conn, node_id) {
            if !visited.contains_key(&neighbor) {
                queue.push_back((neighbor, depth + 1));
            }
        }
    }

    let mut nodes: Vec<TraverseNode> = order
        .into_iter()
        .filter_map(|id| visited.get(&id).cloned())
        .collect();
    nodes.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.name.cmp(&b.name)));
    Ok(nodes)
}

/// Build the `files`/`symbols` lookup needed by the `search` tool's
/// `get`-mode first-symbol helper. Returns the first symbol of a file ordered
/// by `line_start` (same as `Store::get_symbols_by_file`).
pub fn first_symbol_of_file(conn: &Connection, file_id: i64) -> Result<Option<SymbolRow>> {
    let sql = format!(
        "SELECT {SYMBOL_COLS} FROM symbols s WHERE s.file_id = ?1 \
         ORDER BY (s.line_start IS NULL), s.line_start, s.id LIMIT 1"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    stmt.query_row([file_id], |row| map_symbol_offset(row, 0))
        .optional()
        .map_err(TraceError::db)
}
