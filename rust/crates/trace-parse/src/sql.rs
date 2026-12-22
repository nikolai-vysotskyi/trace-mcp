// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQL language plugin (PostgreSQL-oriented).
//!
//! Mirrors `src/indexer/plugins/language/sql/*`:
//! - preprocessing (`{{TEMPLATE}}`, Python `{format}` slots, `:bind` params,
//!   PG `DISTINCT ON`, `AS MATERIALIZED`, `ILIKE`, `AT TIME ZONE`) with a
//!   position map back to the original source
//! - tree-sitter AST extraction of CTEs and relation references (using
//!   `tree-sitter-sequel`, the same grammar family as the TS `sql` WASM)
//! - regex DDL extraction (tables/views/functions/procedures/indexes/schemas/
//!   triggers/types) and fallback path
//! - metadata contract (`sqlKind`, `parseStatus`, `extractor`, preprocessor
//!   slots, `cteCount`, `relationRefs`, …) plus the `__sql` file unit symbol

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::{ExtractedSymbol, Language, ParsedFile, Result};
use tree_sitter::{Language as TsLanguage, Node};

use crate::regex_base::static_regex;
use crate::util;
use crate::LanguagePlugin;

const SQL_PREPROCESSOR_PIPELINE: &[&str] = &[
    "template_mustache",
    "python_format_braces",
    "bind_param",
    "pg_distinct_on_join",
    "pg_materialized_cte",
    "pg_ilike_to_like",
    "pg_at_time_zone_fold",
];

/// SQL plugin (`.sql`).
pub struct SqlPlugin;

impl LanguagePlugin for SqlPlugin {
    fn name(&self) -> &'static str {
        "sql"
    }

    fn languages(&self) -> &'static [Language] {
        &[Language::Sql]
    }

    fn parse(&self, path: &str, source: &str) -> Result<ParsedFile> {
        if std::env::var("TRACE_SQL_AST").ok().as_deref() == Some("0") {
            return Ok(ParsedFile {
                symbols: regex_extract(path, source, true),
                calls: Vec::new(),
                imports: Vec::new(),
            });
        }

        let spike = spike_parse_sql_source(source);
        if spike.status == ParseStatus::Failed {
            let mut symbols = regex_extract(path, source, true);
            let file_meta = build_file_meta(&spike, "regex-fallback", spike.error.clone());
            annotate_with_file_meta(&mut symbols, &file_meta);
            return Ok(ParsedFile {
                symbols,
                calls: Vec::new(),
                imports: Vec::new(),
            });
        }

        let file_meta = build_file_meta(&spike, "tree-sitter-sql", None);
        let mut merged: Vec<ExtractedSymbol> = Vec::new();
        let ddl = regex_extract(path, source, false);
        for mut sym in ddl {
            sym.metadata = Some(merge_meta(&file_meta, sym.metadata.take()));
            merged.push(sym);
        }
        merged.extend(build_cte_symbols(path, &spike, &file_meta));
        if spike.ctes.is_empty() {
            if let Some(unit) = build_file_unit_symbol(path, source, &spike, &file_meta) {
                merged.push(unit);
            }
        }

        let mut seen = HashSet::new();
        merged.retain(|s| seen.insert(s.symbol_id.clone()));

        Ok(ParsedFile {
            symbols: merged,
            calls: Vec::new(),
            imports: Vec::new(),
        })
    }
}

// ── Preprocessing + source map ───────────────────────────────────────────

#[derive(Debug, Clone)]
struct TemplateSlot {
    name: String,
    placeholder: String,
    original: String,
}

#[derive(Debug, Clone)]
struct FormatSlot {
    name: String,
    placeholder: String,
    original: String,
}

#[derive(Debug, Clone)]
struct SourceMap {
    preprocessed: String,
    to_orig: Vec<usize>,
    line_index: util::LineIndex,
}

impl SourceMap {
    fn orig_byte_at(&self, pre_index: usize) -> usize {
        if self.to_orig.is_empty() {
            return 0;
        }
        if pre_index >= self.to_orig.len() {
            return *self.to_orig.last().unwrap_or(&0);
        }
        self.to_orig[pre_index]
    }

    fn byte_at_pre_line(&self, pre_line: i64) -> usize {
        if pre_line <= 1 {
            return 0;
        }
        let bytes = self.preprocessed.as_bytes();
        let mut line: i64 = 1;
        for (i, b) in bytes.iter().enumerate() {
            if line == pre_line {
                return i;
            }
            if *b == b'\n' {
                line += 1;
            }
        }
        bytes.len()
    }

    fn map_span(&self, pre_start: usize, pre_end: usize) -> (usize, usize, i64, i64) {
        let byte_start = self.orig_byte_at(pre_start);
        let last_pre = pre_start.max(pre_end.saturating_sub(1));
        let byte_end = if pre_end <= pre_start {
            byte_start
        } else {
            self.orig_byte_at(last_pre.min(self.preprocessed.len().saturating_sub(1))) + 1
        };
        let line_start = self.line_index.line_at(byte_start);
        let line_end = self
            .line_index
            .line_at(byte_start.max(byte_end.saturating_sub(1)));
        (byte_start, byte_end, line_start, line_end)
    }

    fn map_line(&self, pre_line: i64) -> i64 {
        let pre_byte = self.byte_at_pre_line(pre_line);
        let orig_byte = self.orig_byte_at(pre_byte);
        self.line_index.line_at(orig_byte)
    }
}

struct SourceMapBuilder {
    original: String,
    text: String,
    to_orig: Vec<usize>,
}

impl SourceMapBuilder {
    fn new(original: &str) -> Self {
        Self {
            original: original.to_string(),
            text: original.to_string(),
            to_orig: (0..original.len()).collect(),
        }
    }

    /// Apply non-overlapping, ascending replacements in a single pass over
    /// `text` and `to_orig` (the old per-match `splice` rebuilt both on every
    /// match, which is O(source * matches) on files with many slots).
    fn apply_replacements(&mut self, replacements: Vec<(usize, usize, String)>) {
        debug_assert!(replacements.windows(2).all(|w| w[0].1 <= w[1].0));
        let max_index = self.original.len().saturating_sub(1);
        let mut new_len = self.text.len();
        for (start, end, insert) in &replacements {
            new_len = new_len - (end - start) + insert.len();
        }
        let mut text = String::with_capacity(new_len);
        let mut to_orig = Vec::with_capacity(new_len);
        let mut pos = 0usize;
        for (start, end, insert) in replacements {
            if start > pos {
                text.push_str(&self.text[pos..start]);
                to_orig.extend_from_slice(&self.to_orig[pos..start]);
            }
            let anchor = start.min(max_index);
            to_orig.resize(to_orig.len() + insert.len(), anchor);
            text.push_str(&insert);
            pos = end;
        }
        if pos < self.text.len() {
            text.push_str(&self.text[pos..]);
            to_orig.extend_from_slice(&self.to_orig[pos..]);
        }
        self.text = text;
        self.to_orig = to_orig;
    }

    /// Mirror `SqlSourceMapBuilder.replaceAll`: replacer runs for matches in
    /// reverse document order (so slot side-effects are recorded right-to-left,
    /// matching the TS implementation), then replacements are applied in one
    /// ascending rebuild. Returns whether anything matched.
    fn replace_all(
        &mut self,
        re: &Regex,
        mut replacer: impl FnMut(&str, &[Option<&str>]) -> String,
    ) -> bool {
        let group_count = re.captures_len().saturating_sub(1);
        let mut matches: Vec<(usize, usize)> = Vec::new();
        let mut group_offsets: Vec<Option<(usize, usize)>> = Vec::new();
        for caps in re.captures_iter(&self.text) {
            let Some(m0) = caps.get(0) else { continue };
            matches.push((m0.start(), m0.end()));
            for i in 1..caps.len() {
                group_offsets.push(caps.get(i).map(|m| (m.start(), m.end())));
            }
        }
        if matches.is_empty() {
            return false;
        }
        let mut replacements: Vec<(usize, usize, String)> = Vec::with_capacity(matches.len());
        {
            let mut slices: Vec<Option<&str>> = Vec::with_capacity(group_count);
            for idx in (0..matches.len()).rev() {
                let (start, end) = matches[idx];
                slices.clear();
                for g in &group_offsets[idx * group_count..(idx + 1) * group_count] {
                    slices.push(g.map(|(s, e)| &self.text[s..e]));
                }
                let insert = replacer(&self.text[start..end], &slices);
                replacements.push((start, end, insert));
            }
        }
        replacements.reverse();
        self.apply_replacements(replacements);
        true
    }

    fn replace_ranges(
        &mut self,
        matches: Vec<(usize, usize)>,
        mut replacer: impl FnMut(&str) -> String,
    ) {
        if matches.is_empty() {
            return;
        }
        let mut replacements: Vec<(usize, usize, String)> = Vec::with_capacity(matches.len());
        for (start, end) in matches.into_iter().rev() {
            let full = &self.text[start..end];
            let insert = replacer(full);
            replacements.push((start, end, insert));
        }
        replacements.reverse();
        self.apply_replacements(replacements);
    }

    fn finish(self) -> SourceMap {
        let line_index = util::LineIndex::new(&self.original);
        SourceMap {
            preprocessed: self.text,
            to_orig: self.to_orig,
            line_index,
        }
    }
}

struct PreprocessResult {
    source: String,
    templates: Vec<TemplateSlot>,
    bind_params: Vec<String>,
    format_slots: Vec<FormatSlot>,
    position_map: SourceMap,
}

fn template_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{\{([A-Z][A-Z0-9_]*)\}\}").expect("sql template regex"))
}

fn format_brace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{([a-z][a-z0-9_]*)\}").expect("sql format regex"))
}

fn ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn find_format_slots(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let re = format_brace_re();
    let mut out = Vec::new();
    for m in re.find_iter(text) {
        let start = m.start();
        let end = m.end();
        // (?<!\{) and (?!\})
        if start > 0 && bytes[start - 1] == b'{' {
            continue;
        }
        if bytes.get(end) == Some(&b'}') {
            continue;
        }
        out.push((start, end));
    }
    out
}

fn find_bind_params(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b':' && (i == 0 || bytes[i - 1] != b':') {
            let next = i + 1;
            if next < bytes.len() && (bytes[next].is_ascii_alphabetic() || bytes[next] == b'_') {
                let mut j = next + 1;
                while j < bytes.len() && ident_continue(bytes[j]) {
                    j += 1;
                }
                out.push((i, j));
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn preprocess_sql(original: &str) -> PreprocessResult {
    let mut templates: Vec<TemplateSlot> = Vec::new();
    let mut format_slots: Vec<FormatSlot> = Vec::new();
    let mut bind_params: Vec<String> = Vec::new();
    let mut builder = SourceMapBuilder::new(original);

    // applyTemplateMustache
    builder.replace_all(template_re(), |full, groups| {
        let name = groups.first().and_then(|g| *g).unwrap_or_default();
        let placeholder = format!("__tpl_{}__", name.to_lowercase());
        templates.push(TemplateSlot {
            name: name.to_string(),
            placeholder: placeholder.clone(),
            original: full.to_string(),
        });
        placeholder
    });

    // applyFormatBraces
    let format_matches = find_format_slots(&builder.text);
    builder.replace_ranges(format_matches, |full| {
        let name = &full[1..full.len() - 1];
        let placeholder = format!("/* __fmt_{name}__ */");
        format_slots.push(FormatSlot {
            name: name.to_string(),
            placeholder: placeholder.clone(),
            original: full.to_string(),
        });
        placeholder
    });

    // applyBindParams
    let bind_matches = find_bind_params(&builder.text);
    builder.replace_ranges(bind_matches, |full| {
        let name = &full[1..];
        if !bind_params.iter().any(|p| p == name) {
            bind_params.push(name.to_string());
        }
        format!("__bind_{name}__")
    });

    // normalizePgDistinctOn
    let distinct_on_re =
        static_regex(r"(?i)\bDISTINCT(?:\s*\n\s*|\s+)ON\s*\(").expect("distinct on");
    builder.replace_all(distinct_on_re, |_full, _groups| "DISTINCT ON (".to_string());

    // normalizePgMaterializedCte
    let materialized_re = static_regex(r"(?i)\bAS\s+MATERIALIZED\s*\(").expect("materialized cte");
    builder.replace_all(materialized_re, |_full, _groups| "AS (".to_string());

    // normalizePgIlike
    let ilike_re = static_regex(r"(?i)\bILIKE\b").expect("ilike");
    builder.replace_all(ilike_re, |_full, _groups| "LIKE".to_string());

    // normalizePgAtTimeZone
    let chained_re = static_regex(
        r"(?i)\(\s*([^()]+?)\s+AT\s+TIME\s+ZONE\s+'[^']*'\s*\)\s+AT\s+TIME\s+ZONE\s+'[^']*'",
    )
    .expect("chained at time zone");
    let at_tz_re = static_regex(r"(?i)\s+AT\s+TIME\s+ZONE\s+'[^']*'").expect("at time zone");
    for _ in 0..32 {
        if !builder.replace_all(chained_re, |_full, groups| {
            let inner = groups.first().and_then(|g| *g).unwrap_or_default();
            format!("({inner})")
        }) {
            break;
        }
    }
    builder.replace_all(at_tz_re, |_full, _groups| String::new());

    let position_map = builder.finish();
    let source = position_map.preprocessed.clone();
    PreprocessResult {
        source,
        templates,
        bind_params,
        format_slots,
        position_map,
    }
}

// ── AST spike (CTEs + relation refs) ─────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParseStatus {
    Ok,
    Partial,
    Failed,
}

impl ParseStatus {
    fn as_str(&self) -> &'static str {
        match self {
            ParseStatus::Ok => "ok",
            ParseStatus::Partial => "partial",
            ParseStatus::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
struct ExtractedCte {
    name: String,
    line_start: i64,
    line_end: i64,
    byte_start: usize,
    byte_end: usize,
    references_ctes: Vec<String>,
    def_index: usize,
}

#[derive(Debug, Clone)]
struct RelationRef {
    text: String,
    line_start: i64,
}

struct SpikeResult {
    status: ParseStatus,
    has_error: bool,
    preprocess: PreprocessResult,
    ctes: Vec<ExtractedCte>,
    relation_refs: Vec<RelationRef>,
    error: Option<String>,
}

fn spike_parse_sql_source(original: &str) -> SpikeResult {
    let preprocess = preprocess_sql(original);
    let language: TsLanguage = tree_sitter_sequel::LANGUAGE.into();
    let tree = match util::parse_tree(language, &preprocess.source) {
        Err(e) => {
            return SpikeResult {
                status: ParseStatus::Failed,
                has_error: true,
                preprocess,
                ctes: Vec::new(),
                relation_refs: Vec::new(),
                error: Some(e),
            }
        }
        Ok(None) => {
            return SpikeResult {
                status: ParseStatus::Failed,
                has_error: true,
                preprocess,
                ctes: Vec::new(),
                relation_refs: Vec::new(),
                error: Some("tree-sitter returned null tree".to_string()),
            }
        }
        Ok(Some(tree)) => tree,
    };
    let root = tree.root_node();

    let (mut raw_ctes, cte_nodes, raw_refs) = extract_tree_data(root, &preprocess.source);
    attach_cte_references(&cte_nodes, &mut raw_ctes, &preprocess.source);

    // Remap spans back to the original source.
    for cte in &mut raw_ctes {
        let (byte_start, byte_end, line_start, line_end) = preprocess
            .position_map
            .map_span(cte.byte_start, cte.byte_end);
        cte.byte_start = byte_start;
        cte.byte_end = byte_end;
        cte.line_start = line_start;
        cte.line_end = line_end;
    }
    let relation_refs: Vec<RelationRef> = raw_refs
        .into_iter()
        .map(|r| RelationRef {
            text: r.text,
            line_start: preprocess.position_map.map_line(r.line_start),
        })
        .collect();

    let root_kind = root.kind();
    let root_ok = root_kind == "program" || root_kind == "statement";
    let has_error = root.has_error() || root_kind == "ERROR";
    if !root_ok && raw_ctes.is_empty() {
        return SpikeResult {
            status: ParseStatus::Failed,
            has_error: true,
            preprocess,
            ctes: Vec::new(),
            relation_refs: Vec::new(),
            error: Some(format!("unexpected root node type: {root_kind}")),
        };
    }
    let status = if !root_ok || has_error {
        ParseStatus::Partial
    } else {
        ParseStatus::Ok
    };
    SpikeResult {
        status,
        has_error,
        preprocess,
        ctes: raw_ctes,
        relation_refs,
        error: None,
    }
}

/// Single preorder walk collecting CTEs, their nodes, and relation refs.
/// Keeping `cte_nodes` avoids a second root walk in `attach_cte_references`.
fn extract_tree_data<'tree>(
    root: Node<'tree>,
    source: &str,
) -> (Vec<ExtractedCte>, Vec<Node<'tree>>, Vec<RelationRef>) {
    let mut out_ctes = Vec::new();
    let mut cte_nodes = Vec::new();
    let mut relation_refs = Vec::new();
    let mut name_counts: HashMap<String, usize> = HashMap::new();
    let mut cursor = root.walk();
    util::walk_named(root, &mut cursor, |node, _ancestors| {
        match node.kind() {
            "cte" => {
                let id = {
                    let mut cur = node.walk();
                    let mut found = None;
                    for child in node.children(&mut cur) {
                        if child.kind() == "identifier" {
                            found = Some(child);
                            break;
                        }
                    }
                    found
                };
                if let Some(id) = id {
                    cte_nodes.push(node);
                    let name = util::node_text(id, source).to_string();
                    let prev = *name_counts.get(&name).unwrap_or(&0);
                    name_counts.insert(name.clone(), prev + 1);
                    out_ctes.push(ExtractedCte {
                        name,
                        line_start: id.start_position().row as i64 + 1,
                        line_end: node.end_position().row as i64 + 1,
                        byte_start: id.start_byte(),
                        byte_end: node.end_byte(),
                        references_ctes: Vec::new(),
                        def_index: prev,
                    });
                }
            }
            "object_reference" => {
                let text = util::node_text(node, source);
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    relation_refs.push(RelationRef {
                        text: trimmed.to_string(),
                        line_start: node.start_position().row as i64 + 1,
                    });
                }
            }
            _ => {}
        }
        true
    });
    (out_ctes, cte_nodes, relation_refs)
}

fn attach_cte_references(cte_nodes: &[Node], ctes: &mut [ExtractedCte], source: &str) {
    if ctes.is_empty() {
        return;
    }
    let names: HashSet<String> = ctes.iter().map(|c| c.name.clone()).collect();

    fn walk_refs(
        node: Node,
        source: &str,
        names: &HashSet<String>,
        cte_name: &str,
        refs: &mut BTreeSet<String>,
    ) {
        if node.kind() == "object_reference" {
            let text = util::node_text(node, source);
            let trimmed = text.trim();
            if !trimmed.is_empty()
                && !trimmed.contains('.')
                && names.contains(trimmed)
                && trimmed != cte_name
            {
                refs.insert(trimmed.to_string());
            }
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            walk_refs(child, source, names, cte_name, refs);
        }
    }

    for (i, cte) in ctes.iter_mut().enumerate() {
        let Some(node) = cte_nodes.get(i).copied() else {
            continue;
        };
        let mut refs: BTreeSet<String> = BTreeSet::new();
        {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "identifier" {
                    continue;
                }
                walk_refs(child, source, &names, &cte.name, &mut refs);
            }
        }
        cte.references_ctes = refs.into_iter().collect();
    }
}

// ── SQL symbol patterns (DDL + CTE fallback) ─────────────────────────────

struct SqlPattern {
    kind: &'static str,
    re: &'static Regex,
    sql_kind: &'static str,
    cte: bool,
}

macro_rules! sql_re {
    ($fn_name:ident, $re:literal) => {
        fn $fn_name() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| Regex::new(concat!("(?im)", $re)).expect("sql symbol regex"))
        }
    };
}

sql_re!(
    table_re,
    r"^\s*CREATE\s+(?:OR\s+REPLACE\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[a-zA-Z_][A-Za-z0-9_]*\.)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    view_re,
    r"^\s*CREATE\s+(?:OR\s+REPLACE\s+)?(?:MATERIALIZED\s+)?VIEW\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[a-zA-Z_][A-Za-z0-9_]*\.)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    function_re,
    r"^\s*CREATE\s+(?:OR\s+REPLACE\s+)?FUNCTION\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[a-zA-Z_][A-Za-z0-9_]*\.)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    procedure_re,
    r"^\s*CREATE\s+(?:OR\s+REPLACE\s+)?PROCEDURE\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[a-zA-Z_][A-Za-z0-9_]*\.)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    index_re,
    r"^\s*CREATE\s+(?:UNIQUE\s+)?INDEX\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:CONCURRENTLY\s+)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    schema_re,
    r"^\s*CREATE\s+SCHEMA\s+(?:IF\s+NOT\s+EXISTS\s+)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    trigger_re,
    r"^\s*CREATE\s+(?:OR\s+REPLACE\s+)?TRIGGER\s+(?:IF\s+NOT\s+EXISTS\s+)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    type_re,
    r"^\s*CREATE\s+(?:OR\s+REPLACE\s+)?TYPE\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[a-zA-Z_][A-Za-z0-9_]*\.)?([a-zA-Z_][A-Za-z0-9_]*)"
);
sql_re!(
    cte_re,
    r"\bWITH\s+(?:RECURSIVE\s+)?([a-zA-Z_][A-Za-z0-9_]*)\s+AS\s*\("
);
sql_re!(
    temp_table_re,
    r"^\s*CREATE\s+(?:TEMP(?:ORARY)?\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[a-zA-Z_][A-Za-z0-9_]*\.)?([a-zA-Z_][A-Za-z0-9_]*)"
);

fn sql_patterns() -> Vec<SqlPattern> {
    vec![
        SqlPattern {
            kind: "class",
            re: table_re(),
            sql_kind: "table",
            cte: false,
        },
        SqlPattern {
            kind: "class",
            re: view_re(),
            sql_kind: "view",
            cte: false,
        },
        SqlPattern {
            kind: "function",
            re: function_re(),
            sql_kind: "function",
            cte: false,
        },
        SqlPattern {
            kind: "function",
            re: procedure_re(),
            sql_kind: "procedure",
            cte: false,
        },
        SqlPattern {
            kind: "variable",
            re: index_re(),
            sql_kind: "index",
            cte: false,
        },
        SqlPattern {
            kind: "namespace",
            re: schema_re(),
            sql_kind: "schema",
            cte: false,
        },
        SqlPattern {
            kind: "function",
            re: trigger_re(),
            sql_kind: "trigger",
            cte: false,
        },
        SqlPattern {
            kind: "type",
            re: type_re(),
            sql_kind: "type",
            cte: false,
        },
        SqlPattern {
            kind: "variable",
            re: cte_re(),
            sql_kind: "cte",
            cte: true,
        },
        SqlPattern {
            kind: "class",
            re: temp_table_re(),
            sql_kind: "temp_table",
            cte: false,
        },
    ]
}

fn regex_extract(path: &str, source: &str, include_cte: bool) -> Vec<ExtractedSymbol> {
    let lines = util::LineIndex::new(source);
    let mut symbols = Vec::new();
    let mut seen = HashSet::new();
    for pattern in sql_patterns() {
        if pattern.cte && !include_cte {
            continue;
        }
        for caps in pattern.re.captures_iter(source) {
            let Some(name) = caps.get(1).map(|m| m.as_str()) else {
                continue;
            };
            let full = caps.get(0).expect("full match");
            let symbol_id = trace_core::make_symbol_id(path, name, pattern.kind);
            if !seen.insert(symbol_id.clone()) {
                continue;
            }
            let mut sym = ExtractedSymbol::new(
                path,
                name,
                pattern.kind,
                Some(name.to_string()),
                None,
                util::regex_signature(full.as_str(), 120),
                full.start(),
                full.end(),
                lines.line_at(full.start()),
                lines.line_at(full.end()),
            );
            sym.symbol_id = symbol_id;
            sym.metadata = Some(json!({ "sqlKind": pattern.sql_kind }));
            symbols.push(sym);
        }
    }
    symbols
}

fn merge_meta(base: &Value, extra: Option<Value>) -> Value {
    let mut map = base.as_object().cloned().unwrap_or_default();
    if let Some(Value::Object(extra_map)) = extra {
        for (k, v) in extra_map {
            map.insert(k, v);
        }
    }
    Value::Object(map)
}

fn annotate_with_file_meta(symbols: &mut [ExtractedSymbol], file_meta: &Value) {
    for sym in symbols {
        sym.metadata = Some(merge_meta(file_meta, sym.metadata.take()));
    }
}

fn relation_ref_confidence(text: &str) -> &'static str {
    if text.contains("__tpl_") || text.contains("{{") {
        return "template-dependent";
    }
    let bytes = text.as_bytes();
    if !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.')
    {
        return "deterministic";
    }
    "heuristic"
}

fn build_file_meta(spike: &SpikeResult, extractor: &str, notes: Option<String>) -> Value {
    let mut map = Map::new();
    map.insert("dialect".into(), json!("postgresql"));
    map.insert("parseStatus".into(), json!(spike.status.as_str()));
    map.insert("hasError".into(), json!(spike.has_error));
    map.insert("extractor".into(), json!(extractor));
    map.insert(
        "preprocessorApplied".into(),
        json!(SQL_PREPROCESSOR_PIPELINE),
    );
    map.insert(
        "templates".into(),
        Value::Array(
            spike
                .preprocess
                .templates
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "placeholder": t.placeholder,
                        "original": t.original,
                    })
                })
                .collect(),
        ),
    );
    map.insert("bindParams".into(), json!(spike.preprocess.bind_params));
    map.insert(
        "formatSlots".into(),
        Value::Array(
            spike
                .preprocess
                .format_slots
                .iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "placeholder": s.placeholder,
                        "original": s.original,
                    })
                })
                .collect(),
        ),
    );
    map.insert("cteCount".into(), json!(spike.ctes.len()));

    let mut seen = HashSet::new();
    let mut refs = Vec::new();
    for r in &spike.relation_refs {
        let key = format!("{}:{}", r.line_start, r.text);
        if !seen.insert(key) {
            continue;
        }
        refs.push(json!({
            "text": r.text,
            "lineStart": r.line_start,
            "confidence": relation_ref_confidence(&r.text),
        }));
    }
    map.insert("relationRefs".into(), Value::Array(refs));
    map.insert("aliases".into(), json!([]));
    if let Some(notes) = notes {
        map.insert("notes".into(), json!(notes));
    }
    Value::Object(map)
}

fn sql_cte_symbol_id(path: &str, name: &str, line_start: i64, def_index: usize) -> String {
    if def_index > 0 {
        format!("{path}::{name}@{line_start}#variable")
    } else {
        format!("{path}::{name}#variable")
    }
}

fn build_cte_symbols(path: &str, spike: &SpikeResult, file_meta: &Value) -> Vec<ExtractedSymbol> {
    let mut out = Vec::new();
    for cte in &spike.ctes {
        let cte_meta = json!({
            "sqlKind": "cte",
            "name": cte.name,
            "lineStart": cte.line_start,
            "lineEnd": cte.line_end,
            "referencesCtes": cte.references_ctes,
            "defIndex": cte.def_index,
        });
        let mut sym = ExtractedSymbol::new(
            path,
            &cte.name,
            "variable",
            Some(cte.name.clone()),
            None,
            None,
            cte.byte_start,
            cte.byte_end,
            cte.line_start,
            cte.line_end,
        );
        sym.symbol_id = sql_cte_symbol_id(path, &cte.name, cte.line_start, cte.def_index);
        sym.metadata = Some(merge_meta(file_meta, Some(cte_meta)));
        out.push(sym);
    }
    out
}

fn build_file_unit_symbol(
    path: &str,
    source: &str,
    spike: &SpikeResult,
    file_meta: &Value,
) -> Option<ExtractedSymbol> {
    if !spike.ctes.is_empty() {
        return None;
    }
    if spike.relation_refs.is_empty() && spike.status == ParseStatus::Failed {
        return None;
    }
    let line_end = source.split('\n').count() as i64;
    let mut sym = ExtractedSymbol::new(
        path,
        "__sql",
        "module",
        Some(path.to_string()),
        None,
        None,
        0,
        source.len(),
        1,
        line_end,
    );
    sym.symbol_id = format!("{path}::__sql#module");
    sym.metadata = Some(merge_meta(file_meta, Some(json!({ "sqlKind": "file" }))));
    Some(sym)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preprocesses_slots_bind_params_and_pg_syntax() {
        let sql = "WITH base AS (SELECT * FROM {{SCHEMA_NAME}}.records WHERE {pool_date_filter} AND :run_mode = :run_mode AND name ILIKE 'x' AND created_at AT TIME ZONE 'UTC') SELECT * FROM base";
        let result = preprocess_sql(sql);
        assert!(result.source.contains("__tpl_schema_name__"));
        assert!(result.source.contains("/* __fmt_pool_date_filter__ */"));
        assert!(result.source.contains("__bind_run_mode__"));
        assert!(result.source.contains("LIKE 'x'"));
        assert!(!result.source.contains("AT TIME ZONE"));
        assert_eq!(result.bind_params, vec!["run_mode"]);
        assert_eq!(result.templates[0].name, "SCHEMA_NAME");
        assert_eq!(result.templates[0].original, "{{SCHEMA_NAME}}");
        assert_eq!(result.format_slots[0].name, "pool_date_filter");
        assert_eq!(result.format_slots[0].original, "{pool_date_filter}");
    }

    #[test]
    fn maps_preprocessed_span_back_to_original() {
        let sql = "WITH base AS (\n  SELECT * FROM {{SCHEMA_NAME}}.records\n)\nSELECT * FROM base";
        let result = preprocess_sql(sql);
        let pre_base = result.source.find("base").unwrap();
        let (byte_start, _byte_end, line_start, _line_end) =
            result.position_map.map_span(pre_base, pre_base + 4);
        assert_eq!(byte_start, sql.find("base").unwrap());
        assert_eq!(line_start, 1);
    }

    #[test]
    fn extracts_ctes_and_metadata_from_corpus_shape() {
        let sql = "WITH\n  scoped AS (\n    SELECT 1\n  ),\n  emp_age AS (\n    SELECT * FROM scoped\n  )\nSELECT * FROM scoped s JOIN emp_age e ON TRUE";
        let parsed = SqlPlugin.parse("etl/sample.sql", sql).unwrap();
        let scoped = parsed
            .symbols
            .iter()
            .find(|s| s.name == "scoped")
            .expect("scoped");
        assert_eq!(scoped.kind, "variable");
        assert_eq!(scoped.line_start, 2);
        let meta = scoped.metadata.as_ref().unwrap();
        assert_eq!(meta["sqlKind"], "cte");
        assert_eq!(meta["parseStatus"], "ok");
        assert_eq!(meta["extractor"], "tree-sitter-sql");
        assert_eq!(meta["cteCount"], 2);
        let emp = parsed
            .symbols
            .iter()
            .find(|s| s.name == "emp_age")
            .expect("emp_age");
        assert_eq!(
            emp.metadata.as_ref().unwrap()["referencesCtes"],
            json!(["scoped"])
        );
    }

    #[test]
    fn extracts_ddl_regex_symbols_with_file_meta() {
        let sql = "CREATE TABLE users (\n  id INT PRIMARY KEY\n);\nCREATE VIEW user_summary AS SELECT * FROM users;\nCREATE FUNCTION get_user(uid INT) RETURNS INT AS $$ SELECT 1 $$ LANGUAGE sql;";
        let parsed = SqlPlugin.parse("schema.sql", sql).unwrap();
        let by_id = |id: &str| parsed.symbols.iter().find(|s| s.symbol_id == id);
        let table = by_id("schema.sql::users#class").expect("table");
        let meta = table.metadata.as_ref().unwrap();
        assert_eq!(meta["sqlKind"], "table");
        assert_eq!(meta["extractor"], "tree-sitter-sql");
        assert!(meta.get("preprocessorApplied").is_some());
        assert!(by_id("schema.sql::user_summary#class").is_some());
        assert!(by_id("schema.sql::get_user#function").is_some());
        assert!(by_id("schema.sql::__sql#module").is_some());
    }

    #[test]
    fn regex_fallback_extracts_cte_and_table() {
        let sql = "CREATE TABLE users (id INT PRIMARY KEY);";
        let parsed = SqlPlugin.parse("schema.sql", sql).unwrap();
        assert!(parsed.symbols.iter().any(|s| s.name == "users"));
        let cte = regex_extract(
            "a.sql",
            "WITH active_users AS (SELECT 1) SELECT * FROM active_users;",
            true,
        );
        assert!(cte
            .iter()
            .any(|s| s.name == "active_users" && s.kind == "variable"));
    }
}
