// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared text/scanning helpers for the regex-based backend integrations.
//!
//! Several TS helpers rely on JavaScript regex constructs that Rust's `regex`
//! crate does not support (lookahead, backreferences). Those spots are rewritten
//! with the line/indent scanners in this module and documented in
//! `rust/fixtures/integrations/backend/README.md`.

use std::collections::HashMap;

use regex::Regex;

/// 1-based line number for a byte offset in `source`.
pub fn line_of_index(source: &str, idx: usize) -> i64 {
    let end = idx.min(source.len());
    let mut line = 1i64;
    for byte in source.as_bytes()[..end].iter() {
        if *byte == b'\n' {
            line += 1;
        }
    }
    line
}

/// Strip a leading Python string prefix (`f`, `b`, `r`, `u`) and quotes.
pub fn unquote_python(raw: &str) -> String {
    let text = raw.trim();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len()
        && matches!(
            bytes[i],
            b'f' | b'F' | b'b' | b'B' | b'r' | b'R' | b'u' | b'U'
        )
    {
        i += 1;
    }
    let text = &text[i..];
    if text.starts_with("\"\"\"") || text.starts_with("'''") {
        if text.len() >= 6 {
            return text[3..text.len() - 3].to_string();
        }
        return text.to_string();
    }
    if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        return text[1..text.len() - 1].to_string();
    }
    text.to_string()
}

/// Strip surrounding single/double quotes (no prefix handling).
pub fn unquote_simple(raw: &str) -> String {
    let text = raw.trim();
    if text.len() >= 2 {
        let bytes = text.as_bytes();
        let first = bytes[0] as char;
        let last = bytes[bytes.len() - 1] as char;
        if (first == '\'' && last == '\'') || (first == '"' && last == '"') {
            return text[1..text.len() - 1].to_string();
        }
    }
    text.to_string()
}

/// Build `short class name -> FQN` from PHP `use` statements.
pub fn build_php_use_map(source: &str) -> HashMap<String, String> {
    let re = regex::Regex::new(r"use\s+([\w\\]+?)(?:\s+as\s+(\w+))?;").expect("use regex");
    let mut map = HashMap::new();
    for cap in re.captures_iter(source) {
        let fqn = cap
            .get(1)
            .map(|m| m.as_str().trim_start_matches('\\').to_string())
            .unwrap_or_default();
        if fqn.is_empty() {
            continue;
        }
        let alias = cap
            .get(2)
            .map(|m| m.as_str().to_string())
            .or_else(|| fqn.rsplit('\\').next().map(|s| s.to_string()))
            .unwrap_or_else(|| fqn.clone());
        map.insert(alias, fqn);
    }
    map
}

/// A function call located by [`scan_python_calls`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PythonCall {
    pub name: String,
    pub args: String,
    pub start: usize,
}

/// Find calls to any of `names` with balanced parentheses (`name(...)`).
/// Returns raw argument strings and byte offsets. Used by Django URL/regex
/// extraction and similar regex-rewritten helpers.
pub fn scan_python_calls(source: &str, names: &[&str]) -> Vec<PythonCall> {
    if names.is_empty() {
        return Vec::new();
    }
    // Longest names first so `re_path` wins over `path`.
    let mut sorted: Vec<&str> = names.to_vec();
    sorted.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let pattern = format!(r"\b({})\s*\(", sorted.join("|"));
    let Ok(re) = Regex::new(&pattern) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        let name = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let full = cap.get(0).expect("full match");
        let open_idx = full.end() - 1;
        let Some(close_idx) = find_matching_delimiter(source, open_idx, '(', ')') else {
            continue;
        };
        out.push(PythonCall {
            name,
            args: source[open_idx + 1..close_idx].to_string(),
            start: full.start(),
        });
    }
    out
}

/// Find the matching close delimiter for `open_idx` (which points at `open`).
/// Respects single/double quoted strings and backslash escapes.
pub fn find_matching_delimiter(
    source: &str,
    open_idx: usize,
    open: char,
    close: char,
) -> Option<usize> {
    let bytes = source.as_bytes();
    if open_idx >= bytes.len() || bytes[open_idx] as char != open {
        return None;
    }
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for (offset, &byte) in bytes[open_idx..].iter().enumerate() {
        let ch = byte as char;
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            quote = Some(byte);
            continue;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return Some(open_idx + offset);
            }
        }
    }
    None
}

/// Extract a `{ ... }` body starting right after the `{` at `body_start`.
/// Returns `(body, index_of_closing_brace)`.
pub fn find_brace_body(source: &str, body_start: usize) -> Option<(String, usize)> {
    let bytes = source.as_bytes();
    let mut depth = 1i32;
    let mut pos = body_start;
    while pos < bytes.len() && depth > 0 {
        match bytes[pos] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        pos += 1;
    }
    if depth != 0 {
        return None;
    }
    let close_idx = pos - 1;
    Some((source[body_start..close_idx].to_string(), close_idx))
}

/// Split a call-argument string by top-level commas (respecting nested
/// parens/brackets/braces and quotes).
pub fn split_top_level_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for &byte in args.as_bytes() {
        let ch = byte as char;
        if let Some(q) = quote {
            current.push(ch);
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            quote = Some(byte);
            current.push(ch);
            continue;
        }
        match ch {
            '(' | '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            ')' | ']' | '}' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                out.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() || !args.trim().is_empty() {
        out.push(current);
    }
    out
}

/// Find the top-level `=` assignment separator in an argument/parameter
/// segment (ignores `==`, `!=`, `<=`, `>=`, `=>` and nested delimiters/quotes).
pub fn top_level_assignment(segment: &str) -> Option<usize> {
    let bytes = segment.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        let ch = byte as char;
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            quote = Some(byte);
            i += 1;
            continue;
        }
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '=' if depth == 0 => {
                let prev = if i > 0 { bytes[i - 1] } else { 0 };
                let next = bytes.get(i + 1).copied().unwrap_or(0);
                if next != b'=' && next != b'>' && !matches!(prev, b'!' | b'<' | b'>' | b'=') {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Value text for a keyword argument (`name=value`) or `None`.
pub fn keyword_value(args: &str, name: &str) -> Option<String> {
    for segment in split_top_level_args(args) {
        let Some(eq) = top_level_assignment(&segment) else {
            continue;
        };
        let key = segment[..eq].trim();
        if key == name {
            return Some(segment[eq + 1..].trim().to_string());
        }
    }
    None
}

/// Keyword argument value with Python string unquoting if it is a literal.
pub fn keyword_value_unquoted(args: &str, name: &str) -> Option<String> {
    let raw = keyword_value(args, name)?;
    if raw.starts_with('"')
        || raw.starts_with('\'')
        || raw.starts_with("f\"")
        || raw.starts_with("r\"")
    {
        Some(unquote_python(&raw))
    } else {
        Some(raw)
    }
}

/// First positional (non-keyword) argument's raw text.
pub fn first_positional_arg(args: &str) -> Option<String> {
    for segment in split_top_level_args(args) {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        if top_level_assignment(trimmed).is_some() {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

/// First positional string literal (or concatenated string) argument.
pub fn first_string_positional_arg(args: &str) -> Option<String> {
    for segment in split_top_level_args(args) {
        let trimmed = segment.trim();
        if trimmed.is_empty() || top_level_assignment(trimmed).is_some() {
            continue;
        }
        let bytes = trimmed.as_bytes();
        let starts_quote_or_prefix = trimmed.starts_with('"')
            || trimmed.starts_with('\'')
            || matches!(
                bytes.first(),
                Some(b'f' | b'F' | b'b' | b'B' | b'r' | b'R' | b'u' | b'U')
            );
        if starts_quote_or_prefix {
            // Verify the whole token looks like a single string literal (or take
            // first token for concatenated strings).
            let first = trimmed.split_whitespace().next().unwrap_or(trimmed);
            return Some(unquote_python(first));
        }
    }
    None
}

/// Extract an indented Python class/def body starting at `start_index`.
/// Mirrors `extractIndentedBody` / `extractClassBody` in the TS Django plugin.
pub fn extract_indented_body(source: &str, start_index: usize) -> Option<String> {
    let sub = source.get(start_index..)?;
    let mut body_lines: Vec<String> = Vec::new();
    let mut base_indent: Option<usize> = None;
    for (i, line) in sub.split('\n').enumerate() {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() {
            body_lines.push(String::new());
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        match base_indent {
            None => {
                if indent == 0 && i > 0 {
                    break;
                }
                base_indent = Some(indent);
            }
            Some(base) => {
                if indent < base {
                    break;
                }
            }
        }
        body_lines.push(trimmed_end.to_string());
    }
    let joined = body_lines.join("\n");
    let trimmed = joined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// A Python function decorated with zero or more decorators.
#[derive(Debug, Clone)]
pub struct PythonFunction {
    pub name: String,
    /// Raw parameter list text (inside the parentheses).
    pub params: String,
    /// 1-based line number of the `def` keyword.
    pub def_line: i64,
    /// Decorator lines (trimmed start, joined over continuation lines) paired
    /// with their 1-based start line.
    pub decorators: Vec<(String, i64)>,
}

fn paren_delta(text: &str) -> i32 {
    let mut delta = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for &byte in text.as_bytes() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'(' | b'[' | b'{' => delta += 1,
            b')' | b']' | b'}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

/// Scan Python source for function definitions and their immediately preceding
/// decorators. A simplified replacement for tree-sitter `decorated_definition`
/// nodes (enough for Flask/FastAPI decorator extraction).
pub fn parse_python_functions(source: &str) -> Vec<PythonFunction> {
    let lines: Vec<&str> = source.lines().collect();
    let def_re =
        regex::Regex::new(r"^[ \t]*(?:async[ \t]+)?def[ \t]+(\w+)[ \t]*\(").expect("def regex");
    let mut functions = Vec::new();
    let mut pending: Vec<(String, i64)> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();
        if trimmed.starts_with('@') {
            let start_line = (i + 1) as i64;
            let mut dec = trimmed.to_string();
            let mut j = i;
            while paren_delta(&dec) > 0 && j + 1 < lines.len() {
                j += 1;
                dec.push('\n');
                dec.push_str(lines[j].trim());
            }
            pending.push((dec, start_line));
            i = j + 1;
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if let Some(cap) = def_re.captures(raw) {
            let name = cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default();
            let line_start_byte = lines[..i].iter().map(|l| l.len() + 1).sum::<usize>();
            let paren_idx = source[line_start_byte..]
                .find('(')
                .map(|off| line_start_byte + off)
                .unwrap_or(line_start_byte);
            let params = match find_matching_delimiter(source, paren_idx, '(', ')') {
                Some(close) => source[paren_idx + 1..close].to_string(),
                None => String::new(),
            };
            let multiline = params.contains('\n');
            let def_line = (i + 1) as i64;
            functions.push(PythonFunction {
                name,
                params,
                def_line,
                decorators: std::mem::take(&mut pending),
            });
            // Skip continuation lines of a multi-line parameter list.
            if !multiline {
                i += 1;
                continue;
            }
            i += 1;
            while i < lines.len() {
                i += 1;
                if paren_delta(lines[i - 1]) <= 0 && lines[i - 1].contains(')') {
                    break;
                }
            }
            continue;
        }
        pending.clear();
        i += 1;
    }
    functions
}

/// Parse one decorator expression like `@app.route('/x', methods=['POST'])`.
/// Returns `(object, attribute, args)` for call decorators and `None` for bare
/// attribute decorators (`@app.before_request`).
pub fn parse_python_call_decorator(dec: &str) -> Option<(String, String, String)> {
    // Call form only (TS `call` node child of decorator).
    let re = regex::Regex::new(r"^@\s*([\w.]+)\s*\((.*)\)\s*$").expect("decorator regex");
    if let Some(cap) = re.captures(dec) {
        let func = cap.get(1)?.as_str();
        let args = cap.get(2)?.as_str().to_string();
        let (object, attr) = split_attribute(func)?;
        return Some((object, attr, args));
    }
    None
}

/// Parse a bare attribute decorator like `@app.before_request` into
/// `(object, attribute)`.
pub fn parse_python_attr_decorator(dec: &str) -> Option<(String, String)> {
    let re = regex::Regex::new(r"^@\s*([\w.]+)\s*$").expect("attr decorator regex");
    let cap = re.captures(dec)?;
    let func = cap.get(1)?.as_str();
    if func.contains('(') {
        return None;
    }
    split_attribute(func)
}

fn split_attribute(func: &str) -> Option<(String, String)> {
    let idx = func.rfind('.')?;
    let object = func[..idx].trim();
    let attr = func[idx + 1..].trim();
    if object.is_empty() || attr.is_empty() {
        return None;
    }
    Some((object.to_string(), attr.to_string()))
}

/// Normalize a URL/path by collapsing duplicate slashes and trimming a single
/// leading/trailing slash as requested by Spring's `normalizePath`.
pub fn normalize_path(path: &str) -> String {
    let collapsed = regex::Regex::new(r"/+")
        .expect("slash regex")
        .replace_all(path, "/");
    let trimmed = collapsed.trim_matches('/');
    format!("/{trimmed}")
}

/// Collapse duplicate `/` and strip a lone trailing slash (Laravel/Django/FastAPI).
pub fn collapse_slashes_keep_leading(path: &str) -> String {
    let collapsed = regex::Regex::new(r"/+")
        .expect("slash regex")
        .replace_all(path, "/");
    let mut out = collapsed.to_string();
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_args_and_finds_keywords() {
        let args = " '/users', methods=['GET', 'POST'], endpoint=foo(bar, baz)";
        assert_eq!(first_string_positional_arg(args).as_deref(), Some("/users"));
        let methods = keyword_value(args, "methods").unwrap();
        assert_eq!(methods, "['GET', 'POST']");
        let parts = split_top_level_args(args);
        assert_eq!(parts.len(), 3);
    }

    #[test]
    fn finds_brace_and_paren_bodies() {
        let src = "f(a, g(b)) { x { y } }";
        let open = src.find('(').unwrap();
        let close = find_matching_delimiter(src, open, '(', ')').unwrap();
        assert_eq!(&src[open + 1..close], "a, g(b)");
        let brace = src.find('{').unwrap();
        assert_eq!(find_brace_body(src, brace + 1).unwrap().0, " x { y } ");
    }

    #[test]
    fn scans_python_functions_with_decorators() {
        let src = "from flask import Flask\napp = Flask(__name__)\n\n@app.route('/health', methods=['GET'])\ndef health():\n    return 'ok'\n";
        let funcs = parse_python_functions(src);
        assert_eq!(funcs.len(), 1);
        assert_eq!(funcs[0].name, "health");
        assert_eq!(funcs[0].def_line, 5);
        assert_eq!(funcs[0].decorators.len(), 1);
        let (obj, attr, args) = parse_python_call_decorator(&funcs[0].decorators[0].0).unwrap();
        assert_eq!((obj.as_str(), attr.as_str()), ("app", "route"));
        assert_eq!(
            first_string_positional_arg(&args).as_deref(),
            Some("/health")
        );
    }

    #[test]
    fn extracts_indented_bodies() {
        let src = "class A:\n    x = 1\n    y = 2\n\nclass B:\n    z = 3\n";
        let start = src.find("A:").unwrap() + 2;
        assert_eq!(
            extract_indented_body(src, start).unwrap(),
            "x = 1\n    y = 2".trim()
        );
    }
}
