// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared helpers for tree-sitter extractors.

use std::cell::RefCell;

use sha2::{Digest, Sha256};
use tree_sitter::{Language as TsLanguage, Node, Parser, Tree};

use trace_core::{CallSite, ExtractedSymbol, ParsedFile};

thread_local! {
    /// Per-thread tree-sitter parser; `Parser` is not thread-safe, so each
    /// worker thread owns one instance and swaps languages on demand. Keeping
    /// a single slot bounds retained parser memory per thread (instead of one
    /// parser per language touched by a multi-language repository).
    static PARSER_CACHE: RefCell<Option<(TsLanguage, Parser)>> = const { RefCell::new(None) };
}

/// Parse `source` with a cached per-thread tree-sitter parser for `language`.
///
/// The parser is reset before every parse so error-recovery state from a
/// previous file can never leak into the next one. Returns the `set_language`
/// error message on failure and `Ok(None)` when tree-sitter produces no tree.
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
        parser.reset();
        Ok(parser.parse(source, None))
    })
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
pub fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

/// Text of a named child field, trimmed.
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

/// First-line declaration signature with the body opener stripped, trimmed to
/// `max_chars` characters (mirrors `extractSignature()` in the TS plugins).
pub fn header_signature(node: Node<'_>, source: &str, max_chars: usize) -> Option<String> {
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
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.chars().count() > max_chars {
        let truncated: String = cleaned.chars().take(max_chars).collect();
        Some(format!("{truncated}…"))
    } else {
        Some(cleaned.to_string())
    }
}

/// Strip surrounding single/double quotes from a string literal node.
pub fn strip_quotes(raw: &str) -> String {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 {
        let first = bytes[0] as char;
        let last = bytes[bytes.len() - 1] as char;
        if (first == '\'' && last == '\'')
            || (first == '"' && last == '"')
            || (first == '`' && last == '`')
        {
            return trimmed[1..trimmed.len() - 1].to_string();
        }
    }
    trimmed.to_string()
}

/// True when `name` looks like a plain identifier (calls to expressions like
/// `(factory())()` or `obj[expr]()` are filtered out).
pub fn is_identifier_like(name: &str) -> bool {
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
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect()
    }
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
    if without_body.chars().count() > max_chars {
        Some(format!("{}…", truncate_chars(without_body, max_chars)))
    } else {
        Some(without_body.to_string())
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
}
