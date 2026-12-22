// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared lexical helpers for the web/framework integrations (WP-E2).
//!
//! The TypeScript plugins are overwhelmingly regex/scanner based. These
//! helpers mirror the small utility functions from
//! `src/indexer/plugins/integration/_shared/` and the plugin-local brace /
//! paren / comment scanners so the Rust ports can keep the same semantics.

/// 1-based line number of a byte offset in `source`.
pub fn line_of_index(source: &str, byte_index: usize) -> i64 {
    let end = byte_index.min(source.len());
    source[..end].bytes().filter(|b| *b == b'\n').count() as i64 + 1
}

/// Number of lines in `source` (same as JS `source.split('\n').length`).
pub fn line_count(source: &str) -> i64 {
    source.bytes().filter(|b| *b == b'\n').count() as i64 + 1
}

/// Byte offset of the start of each line (matches TS `buildByteOffsets`).
pub fn line_byte_offsets(source: &str) -> Vec<usize> {
    let mut offsets = vec![0usize];
    for (idx, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            offsets.push(idx + 1);
        }
    }
    offsets
}

/// Remove `//` line comments and `/* ... */` block comments while preserving
/// string literals verbatim (same single-pass algorithm as TS
/// `stripJsComments`). Newlines inside block comments are preserved so line
/// numbers stay stable.
pub fn strip_js_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0usize;
    let n = bytes.len();
    while i < n {
        let ch = bytes[i];
        if ch == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
            match source[i + 2..].find('\n') {
                Some(rel) => {
                    i = i + 2 + rel;
                }
                None => break,
            }
            continue;
        }
        if ch == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
            match source[i + 2..].find("*/") {
                Some(rel) => {
                    let end = i + 2 + rel + 2;
                    // Preserve newlines so line numbers match the original.
                    let skipped = &source[i..end];
                    for b in skipped.bytes() {
                        if b == b'\n' {
                            out.push('\n');
                        } else if b == b'\r' {
                            out.push('\r');
                        }
                    }
                    i = end;
                }
                None => break,
            }
            continue;
        }
        if ch == b'"' || ch == b'\'' || ch == b'`' {
            let quote = ch;
            out.push(ch as char);
            i += 1;
            while i < n {
                let c = bytes[i];
                // Copy UTF-8 sequences byte-wise; push the full char at `i`.
                if c < 0x80 {
                    out.push(c as char);
                    i += 1;
                } else {
                    let rest = &source[i..];
                    let ch = rest.chars().next().unwrap_or('\u{FFFD}');
                    out.push(ch);
                    i += ch.len_utf8();
                }
                if c == b'\\' {
                    if i < n {
                        let rest = &source[i..];
                        let ch = rest.chars().next().unwrap_or('\u{FFFD}');
                        out.push(ch);
                        i += ch.len_utf8();
                    }
                    continue;
                }
                if c == quote {
                    break;
                }
            }
            continue;
        }
        if ch < 0x80 {
            out.push(ch as char);
            i += 1;
        } else {
            let ch = source[i..].chars().next().unwrap_or('\u{FFFD}');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Return the substring between the opening bracket at `open_idx` and its
/// balanced closing bracket. `open` and `close` must be the bracket pair
/// (e.g. `('{', '}')`). Returns `(inner, end_exclusive)`; `end_exclusive`
/// includes the closing bracket. String literals are skipped so brackets
/// inside quotes don't affect nesting.
pub fn take_balanced(
    source: &str,
    open_idx: usize,
    open: u8,
    close: u8,
) -> Option<(String, usize)> {
    if source.as_bytes().get(open_idx).copied() != Some(open) {
        return None;
    }
    let bytes = source.as_bytes();
    let mut depth = 0i32;
    let mut i = open_idx;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'"' || ch == b'\'' || ch == b'`' {
            // skip string literal
            let quote = ch;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    break;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some((source[open_idx + 1..i].to_string(), i + 1));
            }
        }
        i += 1;
    }
    None
}

/// Find the first `{` at/after `pos` and return its balanced inner body plus
/// the index just past the closing `}` (matches TS `extractBracedBody` /
/// `sliceBalancedBraces`-style helpers).
pub fn braced_body_from(source: &str, pos: usize) -> Option<(String, usize)> {
    let rel = source.get(pos..)?.find('{')?;
    take_balanced(source, pos + rel, b'{', b'}')
}

/// Find the first `(` at/after `pos` and return its balanced inner body plus
/// the index just past the closing `)`.
pub fn paren_body_from(source: &str, pos: usize) -> Option<(String, usize)> {
    let rel = source.get(pos..)?.find('(')?;
    take_balanced(source, pos + rel, b'(', b')')
}

/// First balanced `{...}` inner body starting at the first `{` in `source`.
pub fn first_braced_body(source: &str) -> Option<(String, usize)> {
    braced_body_from(source, 0)
}

/// First balanced `(...)` inner body starting at the first `(` in `source`.
pub fn first_paren_body(source: &str) -> Option<(String, usize)> {
    paren_body_from(source, 0)
}

/// Slice a brace-balanced `{...}` block from the first `{` in `source`
/// including the braces (TS `extractBracedBody` returns inner only). This
/// returns the inner body to match TS callers.
pub fn extract_braced_body(source: &str, pos: usize) -> String {
    braced_body_from(source, pos)
        .map(|(body, _)| body)
        .unwrap_or_default()
}

/// Convert `UserCard` → `user-card` (mirrors `toKebabCase`).
pub fn to_kebab_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &ch) in chars.iter().enumerate() {
        if i > 0 && ch.is_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).map(|c| c.is_lowercase()).unwrap_or(false);
            if prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower) {
                out.push('-');
            }
        }
        out.extend(ch.to_lowercase());
    }
    out
}

/// Convert `user-card` / `USER_CARD` → `UserCard` (mirrors `toPascalCase`).
pub fn to_pascal_case(name: &str) -> String {
    let mut out = String::new();
    for seg in name.split(['-', '_']) {
        let mut chars = seg.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// Escape a literal for embedding in a Rust `regex::Regex` pattern.
pub fn escape_regex(lit: &str) -> String {
    regex::escape(lit)
}

/// Split top-level comma-separated items (respecting nested (), [], {}, and
/// string literals). Used by NestJS module arrays and similar scanners.
pub fn split_top_level_commas(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'"' || ch == b'\'' || ch == b'`' {
            let quote = ch;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            current.push_str(&input[start..i.min(input.len())]);
            continue;
        }
        match ch {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                let item = current.trim();
                if !item.is_empty() {
                    out.push(item.to_string());
                }
                current.clear();
                i += 1;
                continue;
            }
            _ => {}
        }
        let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
        current.push(ch);
        i += ch.len_utf8();
    }
    let item = current.trim();
    if !item.is_empty() {
        out.push(item.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_are_stripped_but_strings_kept() {
        let src = "const a = 1; // hi\nconst b = '// not';\n/* block\ncomment */ const c = 2;";
        let out = strip_js_comments(src);
        assert!(!out.contains("hi"));
        assert!(out.contains("'// not'"));
        assert!(out.contains("const c = 2;"));
        assert_eq!(line_count(&out), line_count(src));
    }

    #[test]
    fn balanced_helpers_handle_nesting_and_strings() {
        let src = "const x = { a: { b: '}' }, c: 2 };";
        let (body, end) = first_braced_body(src).unwrap();
        assert!(body.contains("'}'"));
        assert_eq!(&src[end..], ";");
    }

    #[test]
    fn case_conversions_match_vue_resolver() {
        assert_eq!(to_kebab_case("UserCard"), "user-card");
        assert_eq!(to_kebab_case("XMLHttp"), "xml-http");
        assert_eq!(to_pascal_case("user-card"), "UserCard");
    }
}
