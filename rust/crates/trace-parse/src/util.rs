// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared helpers for tree-sitter extractors.

use std::cell::RefCell;

use sha2::{Digest, Sha256};
use tree_sitter::{Language as TsLanguage, Node, Parser, Tree, TreeCursor};

use trace_core::{CallSite, ExtractedSymbol, Language, ParsedFile};

thread_local! {
    /// Per-thread tree-sitter parser; `Parser` is not thread-safe, so each
    /// worker thread owns one instance and swaps languages on demand. Keeping
    /// a single slot bounds retained parser memory per thread (instead of one
    /// parser per language touched by a multi-language repository).
    static PARSER_CACHE: RefCell<Option<(TsLanguage, Parser)>> = const { RefCell::new(None) };
}

/// Parse `source` with a cached per-thread tree-sitter parser for `language`.
///
/// `ts_parser_parse` resets the parser on its exit path (and `set_language`
/// resets on language switch), so a full parse with `old_tree = None` never
/// carries recovery state from a previous file. We only reset explicitly when
/// a parse returns no tree. Returns the `set_language` error message on failure
/// and `Ok(None)` when tree-sitter produces no tree.
pub fn parse_tree(language: TsLanguage, source: &str) -> std::result::Result<Option<Tree>, String> {
    PARSER_CACHE.with(|cache| {
        let mut slot = cache.borrow_mut();
        let needs_switch = match slot.as_ref() {
            Some((cached_language, _)) => *cached_language != language,
            None => true,
        };
        if needs_switch {
            let mut parser = match slot.take() {
                Some((_, parser)) => parser,
                None => Parser::new(),
            };
            parser
                .set_language(&language)
                .map_err(|e| format!("set_language: {e}"))?;
            *slot = Some((language, parser));
        }
        let parser = &mut slot.as_mut().expect("parser inserted above").1;
        let tree = parser.parse(source, None);
        if tree.is_none() {
            parser.reset();
        }
        Ok(tree)
    })
}

/// Resolve a tree-sitter field id once so hot loops can call
/// `Node::child_by_field_id` instead of `child_by_field_name` (which linearly
/// scans all grammar field names with `strncmp` on every call).
/// Returns `0` when the field does not exist (`child_by_field_id(0)` is `None`).
#[inline]
pub fn field_id(language: &TsLanguage, name: &str) -> u16 {
    language
        .field_id_for_name(name)
        .map(|id| id.get())
        .unwrap_or(0)
}

/// Run `f` for each named child of `node` in source order using a reusable
/// cursor (O(1) per child, no `Vec` allocation, no O(n²) `named_child(i)` scan).
/// `f` must not move `cursor`; use [`walk_named`] for recursive traversals.
pub fn for_each_named_child<'tree, F>(node: Node<'tree>, cursor: &mut TreeCursor<'tree>, mut f: F)
where
    F: FnMut(Node<'tree>),
{
    cursor.reset(node);
    if cursor.goto_first_child() {
        loop {
            let child = cursor.node();
            if child.is_named() {
                f(child);
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// Same as [`for_each_named_child`] but visits all visible children (including
/// anonymous tokens), matching `node.child(i)` for `0..node.child_count()`.
/// `f` must not move `cursor`.
pub fn for_each_child<'tree, F>(node: Node<'tree>, cursor: &mut TreeCursor<'tree>, mut f: F)
where
    F: FnMut(Node<'tree>),
{
    cursor.reset(node);
    if cursor.goto_first_child() {
        loop {
            f(cursor.node());
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
}

/// Pre-order depth-first traversal over `root` and its named descendants using
/// a single cursor and one reusable ancestor stack. Avoids per-node `Vec` or
/// `TreeCursor` allocations and root-walking `Node::parent()` calls.
///
/// `visit` receives `(node, ancestors)` with `ancestors` ordered root-first
/// (`ancestors.last()` is the immediate parent). Return `true` to descend into
/// `node`'s named children, or `false` to prune its subtree.
pub fn walk_named<'tree, F>(root: Node<'tree>, cursor: &mut TreeCursor<'tree>, mut visit: F)
where
    F: FnMut(Node<'tree>, &[Node<'tree>]) -> bool,
{
    let mut ancestors: Vec<Node<'tree>> = Vec::with_capacity(64);
    cursor.reset(root);
    walk_named_inner(cursor, &mut ancestors, &mut visit);
}

fn walk_named_inner<'tree, F>(
    cursor: &mut TreeCursor<'tree>,
    ancestors: &mut Vec<Node<'tree>>,
    visit: &mut F,
) where
    F: FnMut(Node<'tree>, &[Node<'tree>]) -> bool,
{
    let node = cursor.node();
    if !visit(node, ancestors) {
        return;
    }
    if cursor.goto_first_child() {
        ancestors.push(node);
        loop {
            let child = cursor.node();
            if child.is_named() {
                walk_named_inner(cursor, ancestors, visit);
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
        ancestors.pop();
    }
}

/// Like [`walk_named`], but without ancestor bookkeeping (no stack Vec and no
/// per-node push/pop). Every named node in `root`'s subtree is visited in
/// pre-order; callers that need an ancestor chain can walk `node.parent()` for
/// the rare nodes that require it.
pub fn walk_named_plain<'tree, F>(root: Node<'tree>, cursor: &mut TreeCursor<'tree>, mut visit: F)
where
    F: FnMut(Node<'tree>),
{
    cursor.reset(root);
    walk_named_plain_inner(cursor, &mut visit);
}

fn walk_named_plain_inner<'tree, F>(cursor: &mut TreeCursor<'tree>, visit: &mut F)
where
    F: FnMut(Node<'tree>),
{
    visit(cursor.node());
    if cursor.goto_first_child() {
        loop {
            let child = cursor.node();
            if child.is_named() {
                walk_named_plain_inner(cursor, visit);
            }
            if !cursor.goto_next_sibling() {
                break;
            }
        }
        cursor.goto_parent();
    }
}

/// Allocation-free equivalent of `Language::from_path`.
///
/// Matches the same extension rules (including the `.blade.php` two-part
/// suffix) without allocating a lowercased filename/extension on every parse.
pub fn language_from_path(path: &str) -> Option<Language> {
    let path_ref = std::path::Path::new(path);
    let name = path_ref.file_name()?.to_str()?;
    let name_bytes = name.as_bytes();
    if name_bytes.len() >= 10
        && name_bytes[name_bytes.len() - 10..].eq_ignore_ascii_case(b".blade.php")
    {
        return Some(Language::Blade);
    }
    let ext = path_ref.extension()?.to_str()?;
    let ext_bytes = ext.as_bytes();
    if ext_bytes.is_empty() || ext_bytes.len() > 16 || !ext_bytes.is_ascii() {
        return Language::from_path(path_ref);
    }
    let mut lower = [0u8; 16];
    for (i, byte) in ext_bytes.iter().enumerate() {
        lower[i] = byte.to_ascii_lowercase();
    }
    let ext = std::str::from_utf8(&lower[..ext_bytes.len()]).expect("ASCII extension");
    match ext {
        "ts" | "mts" | "cts" => Some(Language::TypeScript),
        "tsx" => Some(Language::Tsx),
        "js" | "mjs" | "cjs" => Some(Language::JavaScript),
        "jsx" => Some(Language::Jsx),
        "php" | "phtml" => Some(Language::Php),
        "java" => Some(Language::Java),
        "kt" | "kts" => Some(Language::Kotlin),
        "cs" => Some(Language::CSharp),
        "py" | "pyi" => Some(Language::Python),
        "go" => Some(Language::Go),
        "rb" | "rake" => Some(Language::Ruby),
        "vue" => Some(Language::Vue),
        "svelte" => Some(Language::Svelte),
        "html" | "htm" => Some(Language::Html),
        "md" | "mdx" | "markdown" | "qmd" => Some(Language::Markdown),
        "ejs" => Some(Language::Ejs),
        "astro" => Some(Language::Astro),
        "sql" => Some(Language::Sql),
        "swift" => Some(Language::Swift),
        "dart" => Some(Language::Dart),
        "scala" | "sc" => Some(Language::Scala),
        "lua" | "luau" => Some(Language::Lua),
        "ex" | "exs" => Some(Language::Elixir),
        "pl" | "pm" | "t" => Some(Language::Perl),
        "hs" | "lhs" => Some(Language::Haskell),
        "c" | "h" => Some(Language::C),
        "cpp" | "cxx" | "cc" | "hpp" | "hxx" | "hh" | "h++" | "ino" | "pde" => Some(Language::Cpp),
        "rs" => Some(Language::Rust),
        "graphql" | "gql" => Some(Language::GraphQL),
        "prisma" => Some(Language::Prisma),
        _ => None,
    }
}

/// Canonical symbol id built with one exact-capacity allocation (identical to
/// `trace_core::make_symbol_id`, avoiding `format!` growth reallocations).
#[inline]
pub fn symbol_id(path: &str, name: &str, kind: &str) -> String {
    let mut out = String::with_capacity(path.len() + name.len() + kind.len() + 3);
    out.push_str(path);
    out.push_str("::");
    out.push_str(name);
    out.push('#');
    out.push_str(kind);
    out
}

/// Member symbol id built with one exact-capacity allocation (identical to
/// `trace_core::make_member_symbol_id`).
#[inline]
pub fn member_symbol_id(path: &str, parent_name: &str, name: &str, kind: &str) -> String {
    let mut out =
        String::with_capacity(path.len() + parent_name.len() + name.len() + kind.len() + 5);
    out.push_str(path);
    out.push_str("::");
    out.push_str(parent_name);
    out.push_str("::");
    out.push_str(name);
    out.push('#');
    out.push_str(kind);
    out
}

/// Join an optional parent FQN and child name with `sep` in one allocation.
#[inline]
pub fn join_fqn(parent: Option<&str>, name: &str, sep: &str) -> String {
    match parent {
        Some(parent) if !parent.is_empty() => {
            let mut out = String::with_capacity(parent.len() + sep.len() + name.len());
            out.push_str(parent);
            out.push_str(sep);
            out.push_str(name);
            out
        }
        _ => name.to_string(),
    }
}

/// SHA-256 hex digest of file bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = Vec::with_capacity(64);
    for byte in digest.iter() {
        out.push(HEX[(byte >> 4) as usize]);
        out.push(HEX[(byte & 0x0f) as usize]);
    }
    // Every emitted byte is an ASCII hex digit.
    String::from_utf8(out).expect("hex digest is ASCII")
}

/// UTF-8 text of `node` (empty string when the slice is invalid).
///
/// `source` is already a valid `&str`, so when the node range lands on char
/// boundaries (`str::get` checks both in O(1)) the slice can be borrowed
/// directly instead of re-validating the whole node span with `utf8_text`.
#[inline]
pub fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    if let Some(text) = source.get(node.start_byte()..node.end_byte()) {
        return text;
    }
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

/// Stack-allocated iterator over a node's named children in source order.
///
/// Drop-in replacement for the `Vec<Node>` helpers that collected
/// `node.named_children(&mut node.walk())` on every recursive step: this owns
/// one `TSTreeCursor` (no heap allocation) and yields only named children.
pub struct NamedChildren<'tree> {
    cursor: TreeCursor<'tree>,
    started: bool,
    finished: bool,
}

impl<'tree> Iterator for NamedChildren<'tree> {
    type Item = Node<'tree>;

    fn next(&mut self) -> Option<Node<'tree>> {
        if self.finished {
            return None;
        }
        loop {
            let advanced = if self.started {
                self.cursor.goto_next_sibling()
            } else {
                self.started = true;
                self.cursor.goto_first_child()
            };
            if !advanced {
                self.finished = true;
                return None;
            }
            let node = self.cursor.node();
            if node.is_named() {
                return Some(node);
            }
        }
    }
}

/// Iterate the named children of `node` with a stack-allocated cursor.
pub fn named_children<'tree>(node: Node<'tree>) -> NamedChildren<'tree> {
    let mut cursor = node.walk();
    cursor.reset(node);
    NamedChildren {
        cursor,
        started: false,
        finished: false,
    }
}

/// Text of a child field identified by precomputed `field_id`, trimmed.
#[inline]
pub fn field_text_by_id<'a>(node: Node<'_>, field_id: u16, source: &'a str) -> Option<&'a str> {
    node.child_by_field_id(field_id)
        .map(|n| node_text(n, source).trim())
        .filter(|s| !s.is_empty())
}

/// Raw (untrimmed) text of a child field by precomputed `field_id`.
#[inline]
pub fn field_raw_text<'a>(node: Node<'_>, field_id: u16, source: &'a str) -> Option<&'a str> {
    node.child_by_field_id(field_id)
        .map(|n| node_text(n, source))
}

/// Text of a named child field, trimmed.
#[inline]
pub fn field_text<'a>(node: Node<'_>, field: &str, source: &'a str) -> Option<&'a str> {
    node.child_by_field_name(field)
        .map(|n| node_text(n, source).trim())
        .filter(|s| !s.is_empty())
}

/// Declaration name: `name` field, or `default` for anonymous default exports.
pub fn declaration_name<'a>(node: Node<'_>, source: &'a str) -> Option<&'a str> {
    if let Some(name) = node.child_by_field_name("name") {
        let text = node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text);
        }
    }
    // `export default function () {}` → function_declaration without a name.
    let parent_export = node
        .parent()
        .map(|p| p.kind() == "export_statement")
        .unwrap_or(false);
    if parent_export {
        return Some("default");
    }
    None
}

/// Like [`declaration_name`], but with the `name` field id resolved once for
/// the grammar (avoids per-symbol field-name scans).
pub fn declaration_name_by_id<'a>(
    node: Node<'_>,
    name_field_id: u16,
    source: &'a str,
) -> Option<&'a str> {
    if let Some(name) = node.child_by_field_id(name_field_id) {
        let text = node_text(name, source).trim();
        if !text.is_empty() {
            return Some(text);
        }
    }
    let parent_export = node
        .parent()
        .map(|p| p.kind() == "export_statement")
        .unwrap_or(false);
    if parent_export {
        return Some("default");
    }
    None
}

/// First-line declaration signature with the body opener stripped, trimmed to
/// `max_chars` characters (mirrors `extractSignature()` in the TS plugins).
pub fn header_signature(node: Node<'_>, source: &str, max_chars: usize) -> Option<String> {
    // Only inspect the first line: `node` often spans a whole function or
    // class body (thousands of bytes), while the signature uses line one.
    // When the node range lands on char boundaries, `source.get` borrows the
    // line without re-validating UTF-8; otherwise keep the byte-slice fallback.
    let start = node.start_byte();
    let end = node.end_byte();
    if let Some(raw) = source.get(start..end) {
        let line = match raw.find('\n') {
            Some(idx) => &raw[..idx],
            None => raw,
        };
        return header_signature_from_line(line, max_chars);
    }
    let raw = source.as_bytes().get(start..end).unwrap_or(&[]);
    let line_bytes = match raw.iter().position(|&b| b == b'\n') {
        Some(idx) => &raw[..idx],
        None => raw,
    };
    match std::str::from_utf8(line_bytes) {
        Ok(line) => header_signature_from_line(line, max_chars),
        Err(_) => {
            let text = node_text(node, source);
            header_signature_from_line(text.lines().next().unwrap_or(""), max_chars)
        }
    }
}

fn header_signature_from_line(raw_line: &str, max_chars: usize) -> Option<String> {
    // `trim()` removes any trailing `\r` from a `\r\n` line ending, matching
    // `str::lines().next().map(str::trim)`.
    let first_line = raw_line.trim();
    let without_body = match first_line.find('{') {
        Some(idx) if idx > 0 => &first_line[..idx],
        _ => first_line,
    };
    let cleaned = without_body
        .trim_end_matches(';')
        .trim_end_matches('{')
        .trim();
    if cleaned.is_empty() {
        return None;
    }
    match cleaned.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => {
            let mut out = String::with_capacity(byte_idx + '…'.len_utf8());
            out.push_str(&cleaned[..byte_idx]);
            out.push('…');
            Some(out)
        }
        None => Some(cleaned.to_string()),
    }
}

/// Strip surrounding single/double quotes from a string literal (borrowed).
#[inline]
pub fn strip_quotes_str(raw: &str) -> &str {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0];
        let last = bytes[bytes.len() - 1];
        if (first == b'\'' && last == b'\'')
            || (first == b'"' && last == b'"')
            || (first == b'`' && last == b'`')
        {
            return &trimmed[1..trimmed.len() - 1];
        }
    }
    trimmed
}

/// Strip surrounding single/double quotes from a string literal node.
pub fn strip_quotes(raw: &str) -> String {
    strip_quotes_str(raw).to_string()
}

/// True when `name` looks like a plain identifier (calls to expressions like
/// `(factory())()` or `obj[expr]()` are filtered out).
#[inline]
pub fn is_identifier_like(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_ascii() {
        let Some(&first) = bytes.first() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == b'_' || first == b'$') {
            return false;
        }
        return bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$');
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' || c == '$' || (c as u32) >= 0x80 => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$' || (c as u32) >= 0x80)
}

/// Index of the innermost function-like symbol whose byte range covers `byte`.
pub fn enclosing_symbol(
    symbols: &[ExtractedSymbol],
    byte: usize,
    function_kinds: &[&str],
) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None; // (index, span)
    for (idx, sym) in symbols.iter().enumerate() {
        if !function_kinds.contains(&sym.kind.as_str()) {
            continue;
        }
        if sym.byte_start <= byte && byte < sym.byte_end {
            let span = sym.byte_end - sym.byte_start;
            if best.map(|(_, s)| span < s).unwrap_or(true) {
                best = Some((idx, span));
            }
        }
    }
    best.map(|(idx, _)| idx)
}

/// Push a call site unless the callee is empty / unusable.
pub fn push_call(
    calls: &mut Vec<CallSite>,
    symbols: &[ExtractedSymbol],
    function_kinds: &[&str],
    caller_byte: usize,
    line: i64,
    callee: Option<&str>,
) {
    let Some(callee) = callee else { return };
    let callee = callee.trim();
    if callee.is_empty() || !is_identifier_like(callee) {
        return;
    }
    calls.push(CallSite {
        caller_index: enclosing_symbol(symbols, caller_byte, function_kinds),
        callee: callee.to_string(),
        line,
    });
}

/// Convenience: sort/keep presence metadata object only if non-empty.
pub fn metadata_object(
    exported: Option<bool>,
    decorators: &[String],
    extra: Option<(&str, serde_json::Value)>,
) -> Option<serde_json::Value> {
    let mut map = serde_json::Map::new();
    if let Some(true) = exported {
        map.insert("exported".into(), serde_json::Value::Bool(true));
    } else if let Some(false) = exported {
        map.insert("exported".into(), serde_json::Value::Bool(false));
    }
    if !decorators.is_empty() {
        map.insert(
            "decorators".into(),
            serde_json::Value::Array(
                decorators
                    .iter()
                    .map(|d| serde_json::Value::String(d.clone()))
                    .collect(),
            ),
        );
    }
    if let Some((key, value)) = extra {
        map.insert(key.to_string(), value);
    }
    if map.is_empty() {
        None
    } else {
        Some(serde_json::Value::Object(map))
    }
}

/// Empty `ParsedFile` helper.
pub fn empty_parsed() -> ParsedFile {
    ParsedFile::default()
}

/// Precomputed line starts for a source string, with O(log n) line lookup
/// (mirrors `buildLineIndex()` / `lineAtFast()` in `regex-base.ts`).
///
/// Build once per parse and reuse; rescanning the source per match is
/// quadratic on large files.
#[derive(Debug, Clone)]
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    /// Build the line-start offset table for `source`.
    pub fn new(source: &str) -> Self {
        let mut starts = vec![0usize];
        for (i, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(i + 1);
            }
        }
        Self { starts }
    }

    /// 1-based line number containing `byte_offset`.
    pub fn line_at(&self, byte_offset: usize) -> i64 {
        self.starts.partition_point(|&start| start <= byte_offset) as i64
    }
}

/// Take at most `max_chars` Unicode scalar values from `text`.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => text[..byte_idx].to_string(),
        None => text.to_string(),
    }
}

/// Precomputed compact index over function-like symbol spans so call-site
/// attribution does not rescan every `ExtractedSymbol` (and compare `kind`
/// strings) for each call site in the file.
pub struct EnclosingSymbolIndex {
    /// `(byte_start, byte_end, symbol_index)` sorted by `byte_start`.
    entries: Vec<(usize, usize, usize)>,
}

impl EnclosingSymbolIndex {
    pub fn new(symbols: &[ExtractedSymbol], function_kinds: &[&str]) -> Self {
        let mut entries: Vec<(usize, usize, usize)> = symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| function_kinds.contains(&s.kind.as_str()))
            .map(|(idx, s)| (s.byte_start, s.byte_end, idx))
            .collect();
        entries.sort_unstable_by_key(|e| e.0);
        Self { entries }
    }

    /// Index of the innermost enclosing function symbol containing `byte`
    /// (smallest span, ties broken by lowest symbol index — identical to
    /// [`enclosing_symbol`]).
    pub fn enclosing(&self, byte: usize) -> Option<usize> {
        let limit = self.entries.partition_point(|e| e.0 <= byte);
        let mut best: Option<(usize, usize)> = None; // (span, symbol_index)
        for &(start, end, idx) in &self.entries[..limit] {
            if byte < end {
                let key = (end - start, idx);
                if best.map(|b| key < b).unwrap_or(true) {
                    best = Some(key);
                }
            }
        }
        best.map(|(_, idx)| idx)
    }
}

/// Like [`push_call`], but uses a precomputed [`EnclosingSymbolIndex`].
pub fn push_call_indexed(
    calls: &mut Vec<CallSite>,
    index: &EnclosingSymbolIndex,
    caller_byte: usize,
    line: i64,
    callee: Option<&str>,
) {
    let Some(callee) = callee else { return };
    let callee = callee.trim();
    if callee.is_empty() || !is_identifier_like(callee) {
        return;
    }
    calls.push(CallSite {
        caller_index: index.enclosing(caller_byte),
        callee: callee.to_string(),
        line,
    });
}

/// Like [`push_call_indexed`], but builds the enclosing-symbol index lazily on
/// the first accepted call. Files with no valid calls (JSX-only components,
/// declarations) skip the symbol scan/sort entirely.
pub fn push_call_lazy(
    calls: &mut Vec<CallSite>,
    symbol_index: &mut Option<EnclosingSymbolIndex>,
    symbols: &[ExtractedSymbol],
    function_kinds: &[&str],
    caller_byte: usize,
    line: i64,
    callee: Option<&str>,
) {
    let Some(callee) = callee else { return };
    let callee = callee.trim();
    if callee.is_empty() || !is_identifier_like(callee) {
        return;
    }
    let index =
        symbol_index.get_or_insert_with(|| EnclosingSymbolIndex::new(symbols, function_kinds));
    calls.push(CallSite {
        caller_index: index.enclosing(caller_byte),
        callee: callee.to_string(),
        line,
    });
}

/// First-line signature used by the regex-based plugins: mirror
/// `extractSignature()` (`regex-base.ts`): trim the first line, strip a body
/// opener, truncate to `max_chars` with an ellipsis, and return `None` when
/// empty.
pub fn regex_signature(text: &str, max_chars: usize) -> Option<String> {
    let first_line = text.lines().next().unwrap_or("").trim();
    let without_body = match first_line.rfind('{') {
        Some(idx) if idx > 0 => first_line[..idx].trim(),
        _ => first_line,
    };
    if without_body.is_empty() {
        return None;
    }
    match without_body.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => {
            let mut out = String::with_capacity(byte_idx + '…'.len_utf8());
            out.push_str(&without_body[..byte_idx]);
            out.push('…');
            Some(out)
        }
        None => Some(without_body.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_sha256() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let hex = sha256_hex(&[0x00, 0x0f, 0x7f, 0x80, 0xff]);
        assert_eq!(hex.len(), 64);
        assert!(hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    }

    #[test]
    fn cached_parser_is_reused_and_swaps_language_between_files() {
        PARSER_CACHE.with(|cache| *cache.borrow_mut() = None);

        let js = || -> TsLanguage { tree_sitter_javascript::LANGUAGE.into() };
        let tsx = || -> TsLanguage { tree_sitter_typescript::LANGUAGE_TSX.into() };

        let first = parse_tree(js(), "function a() {}").unwrap().unwrap();
        assert!(!first.root_node().has_error());
        let broken = parse_tree(js(), "function ( {").unwrap().unwrap();
        assert!(broken.root_node().has_error());
        let next = parse_tree(js(), "const b = 1;").unwrap().unwrap();
        assert!(!next.root_node().has_error());
        assert_eq!(next.root_node().named_child_count(), 1);

        let tsx_tree = parse_tree(tsx(), "const App = () => <div />;")
            .unwrap()
            .unwrap();
        assert!(!tsx_tree.root_node().has_error());
        let js_again = parse_tree(js(), "let c = 2;").unwrap().unwrap();
        assert!(!js_again.root_node().has_error());

        // One reusable parser per thread: switching to TSX and back keeps a
        // single slot rather than retaining a parser per language.
        let cached = PARSER_CACHE.with(|cache| {
            cache
                .borrow()
                .as_ref()
                .map(|(language, _)| language.clone())
        });
        assert_eq!(cached, Some(js()));
    }

    #[test]
    fn node_text_borrows_source_and_handles_unicode_boundaries() {
        let src = "const café = \"→\";\n/* ok */";
        let ts: TsLanguage = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        let tree = parse_tree(ts, src).unwrap().unwrap();
        fn check(node: Node<'_>, source: &str) {
            let expected = node.utf8_text(source.as_bytes()).unwrap_or("");
            assert_eq!(node_text(node, source), expected);
            if !expected.is_empty() {
                let start = expected.as_ptr() as usize - source.as_ptr() as usize;
                assert_eq!(&source[start..start + expected.len()], expected);
            }
            for child in named_children(node) {
                check(child, source);
            }
        }
        check(tree.root_node(), src);
    }

    #[test]
    fn strip_quotes_handles_variants() {
        assert_eq!(strip_quotes("'./auth'"), "./auth");
        assert_eq!(strip_quotes("\"react\""), "react");
        assert_eq!(strip_quotes("plain"), "plain");
    }

    #[test]
    fn line_index_maps_offsets() {
        let src = "one\ntwo\n\nfour";
        let index = LineIndex::new(src);
        assert_eq!(index.line_at(0), 1);
        assert_eq!(index.line_at(3), 1);
        assert_eq!(index.line_at(4), 2);
        assert_eq!(index.line_at(7), 2);
        assert_eq!(index.line_at(8), 3);
        assert_eq!(index.line_at(9), 4);
        assert_eq!(index.line_at(100), 4);
        assert_eq!(LineIndex::new("").line_at(0), 1);
    }

    #[test]
    fn identifier_filter() {
        assert!(is_identifier_like("fooBar"));
        assert!(is_identifier_like("$axios"));
        assert!(is_identifier_like("_private"));
        assert!(!is_identifier_like("a.b"));
        assert!(!is_identifier_like(""));
        assert!(!is_identifier_like("123"));
    }

    #[test]
    fn identifier_filter_non_ascii_matches_char_rules() {
        assert!(is_identifier_like("café"));
        assert!(is_identifier_like("«weird»")); // non-ASCII accepted by char rule
        assert!(!is_identifier_like("1café"));
        assert!(is_identifier_like("Δelta"));
        // Original char rule accepts any code point >= 0x80 as start char.
        assert!(is_identifier_like("→arrow"));
        assert!(is_identifier_like("→"));
        assert!(!is_identifier_like(""));
        assert!(is_identifier_like("_"));
    }

    #[test]
    fn cursor_helpers_match_indexed_named_child() {
        let src = r#"
// leading comment
export class Foo { // inner comment
  a = 1;
  b(x: string) { return (x + "s").trim(); }
}
const f = () => ({ k: 1 });
"#;
        let ts: TsLanguage = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        let tree = parse_tree(ts, src).unwrap().unwrap();
        let root = tree.root_node();

        let mut expected_pre = Vec::new();
        // Build reference pre-order over root + named descendants.
        fn ref_walk(node: Node<'_>, out: &mut Vec<(usize, usize, String)>) {
            out.push((node.start_byte(), node.end_byte(), node.kind().to_string()));
            for i in 0..node.named_child_count() {
                if let Some(c) = node.named_child(i as u32) {
                    ref_walk(c, out);
                }
            }
        }
        ref_walk(root, &mut expected_pre);

        let mut cursor = root.walk();
        let mut got_pre = Vec::new();
        walk_named(root, &mut cursor, |n, ancestors| {
            // ancestors must match parent chain root..parent.
            let anc: Vec<_> = ancestors.iter().map(|p| p.id()).collect();
            let mut cur = n.parent();
            let mut expected_anc = Vec::new();
            while let Some(p) = cur {
                expected_anc.push(p.id());
                cur = p.parent();
            }
            expected_anc.reverse();
            assert_eq!(anc, expected_anc);
            got_pre.push((n.start_byte(), n.end_byte(), n.kind().to_string()));
            true
        });
        assert_eq!(got_pre, expected_pre);

        // Immediate children of every node match child(i) / named_child(i).
        fn check_children<'tree>(node: Node<'tree>, cursor: &mut TreeCursor<'tree>) {
            let mut via_index = Vec::new();
            for i in 0..node.named_child_count() {
                if let Some(c) = node.named_child(i as u32) {
                    via_index.push(c.id());
                }
            }
            let mut via_cursor = Vec::new();
            for_each_named_child(node, cursor, |c| via_cursor.push(c.id()));
            assert_eq!(
                via_cursor,
                via_index,
                "children mismatch on {}",
                node.kind()
            );

            let mut all_index = Vec::new();
            for i in 0..node.child_count() {
                if let Some(c) = node.child(i) {
                    all_index.push(c.id());
                }
            }
            let mut all_cursor = Vec::new();
            for_each_child(node, cursor, |c| all_cursor.push(c.id()));
            assert_eq!(
                all_cursor,
                all_index,
                "all children mismatch on {}",
                node.kind()
            );

            for i in 0..node.named_child_count() {
                if let Some(c) = node.named_child(i as u32) {
                    check_children(c, cursor);
                }
            }
        }
        check_children(root, &mut cursor);
    }

    #[test]
    fn enclosing_index_matches_linear_reference() {
        let mut symbols = Vec::new();
        let specs = [
            (0usize, 1000usize, "class"),
            (10, 900, "function"),
            (50, 300, "method"),
            (50, 300, "function"), // tie span with method -> first index wins among function kinds
            (60, 70, "function"),
            (200, 250, "function"),
            (1200, 1500, "function"),
        ];
        for (i, (s, e, kind)) in specs.iter().enumerate() {
            let mut sym = ExtractedSymbol::new(
                "a.ts",
                format!("f{i}"),
                *kind,
                None,
                None,
                None,
                *s,
                *e,
                1,
                1,
            );
            sym.symbol_id = format!("s{i}");
            symbols.push(sym);
        }
        let kinds = ["function", "method"];
        let idx = EnclosingSymbolIndex::new(&symbols, &kinds);
        for byte in 0..1600 {
            assert_eq!(
                idx.enclosing(byte),
                enclosing_symbol(&symbols, byte, &kinds),
                "mismatch at byte {byte}"
            );
        }
    }

    #[test]
    fn header_signature_matches_reference_on_edge_cases() {
        let long_unicode = "é".repeat(300);
        let cases = [
            "function foo(a: string) {\n  return a;\n}\n",
            "  class Café   \r\n {\r\n}\r\n",
            "  { weird }",
            "{}",
            "foo;   { body }",
            "foo { bar {",
            "\n  second_line_only_ignored()",
            long_unicode.as_str(),
            "  // comment { with brace",
        ];
        let ts: TsLanguage = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        for src in cases {
            let tree = parse_tree(ts.clone(), src).unwrap().unwrap();
            let root = tree.root_node();
            // Check signature on every named node in tree.
            fn check(node: Node<'_>, source: &str) {
                for max_chars in [0usize, 1, 5, 240] {
                    let text = node_text(node, source);
                    let first_line = text.lines().next().unwrap_or("").trim();
                    let without_body = match first_line.find('{') {
                        Some(idx) if idx > 0 => &first_line[..idx],
                        _ => first_line,
                    };
                    let cleaned = without_body
                        .trim_end_matches(';')
                        .trim_end_matches('{')
                        .trim();
                    let expected = if cleaned.is_empty() {
                        None
                    } else if cleaned.chars().count() > max_chars {
                        Some(format!(
                            "{}…",
                            cleaned.chars().take(max_chars).collect::<String>()
                        ))
                    } else {
                        Some(cleaned.to_string())
                    };
                    assert_eq!(
                        header_signature(node, source, max_chars),
                        expected,
                        "mismatch on {:?} max={max_chars}",
                        node.kind()
                    );
                }
                for i in 0..node.named_child_count() {
                    if let Some(c) = node.named_child(i as u32) {
                        check(c, source);
                    }
                }
            }
            check(root, src);
        }
    }

    #[test]
    fn strip_quotes_str_matches_allocating_version() {
        for s in [
            "'a'", "\"b\"", "`c`", "plain", " 'x' ", "'", "", "''", "“d”",
        ] {
            assert_eq!(strip_quotes_str(s), strip_quotes(s));
        }
    }
}
