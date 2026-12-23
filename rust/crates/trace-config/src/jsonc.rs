// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! JSONC (JSON with comments and trailing commas) parser with source spans and
//! comment-preserving edits for `.config.json` / `.trace-mcp.json`.

use std::ops::Range;

use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct Doc {
    pub root: Node,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Object(Vec<Prop>),
    Array(Vec<Node>),
    Scalar(Value),
}

#[derive(Debug, Clone)]
pub struct Prop {
    pub key: String,
    pub value: Node,
    /// From the opening quote of the key to the end of its value.
    pub span: Range<usize>,
}

impl Node {
    pub fn to_value(&self) -> Value {
        match &self.kind {
            Kind::Object(props) => {
                let mut map = Map::new();
                for prop in props {
                    map.insert(prop.key.clone(), prop.value.to_value());
                }
                Value::Object(map)
            }
            Kind::Array(items) => Value::Array(items.iter().map(Node::to_value).collect()),
            Kind::Scalar(v) => v.clone(),
        }
    }

    pub fn as_object_props(&self) -> Option<&[Prop]> {
        match &self.kind {
            Kind::Object(props) => Some(props),
            _ => None,
        }
    }
}

struct Parser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, String> {
        Err(format!("{} at byte {}", msg.into(), self.pos))
    }

    fn skip_ws_and_comments(&mut self) -> Result<(), String> {
        loop {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'/'
            {
                self.pos += 2;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            if self.pos + 1 < self.bytes.len()
                && self.bytes[self.pos] == b'/'
                && self.bytes[self.pos + 1] == b'*'
            {
                self.pos += 2;
                let start = self.pos;
                while self.pos + 1 < self.bytes.len()
                    && !(self.bytes[self.pos] == b'*' && self.bytes[self.pos + 1] == b'/')
                {
                    self.pos += 1;
                }
                if self.pos + 1 >= self.bytes.len() {
                    self.pos = start;
                    return self.err("unterminated block comment");
                }
                self.pos += 2;
                continue;
            }
            return Ok(());
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Node, String> {
        self.skip_ws_and_comments()?;
        let start = self.pos;
        let Some(ch) = self.peek() else {
            return self.err("unexpected end of input");
        };
        match ch {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => {
                let s = self.parse_string_raw()?;
                let end = self.pos;
                Ok(Node {
                    kind: Kind::Scalar(Value::String(s)),
                    span: start..end,
                })
            }
            b't' | b'f' | b'n' => self.parse_literal(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => self.err(format!("unexpected character {:?}", ch as char)),
        }
    }

    fn parse_string_raw(&mut self) -> Result<String, String> {
        let start = self.pos;
        if self.peek() != Some(b'"') {
            return self.err("expected string");
        }
        self.pos += 1;
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b'\\' => {
                    self.pos += 2;
                }
                b'"' => {
                    self.pos += 1;
                    let slice = &self.src[start..self.pos];
                    let decoded: String = serde_json::from_str(slice)
                        .map_err(|e| format!("invalid string {slice:?}: {e}"))?;
                    return Ok(decoded);
                }
                _ => self.pos += 1,
            }
        }
        self.err("unterminated string")
    }

    fn parse_literal(&mut self) -> Result<Node, String> {
        let start = self.pos;
        let rest = &self.src[self.pos..];
        for (lit, val) in [
            ("true", Value::Bool(true)),
            ("false", Value::Bool(false)),
            ("null", Value::Null),
        ] {
            if rest.starts_with(lit) {
                self.pos += lit.len();
                return Ok(Node {
                    kind: Kind::Scalar(val),
                    span: start..self.pos,
                });
            }
        }
        self.err("invalid literal")
    }

    fn parse_number(&mut self) -> Result<Node, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let slice = &self.src[start..self.pos];
        let value: Value =
            serde_json::from_str(slice).map_err(|e| format!("invalid number {slice:?}: {e}"))?;
        Ok(Node {
            kind: Kind::Scalar(value),
            span: start..self.pos,
        })
    }

    fn parse_object(&mut self) -> Result<Node, String> {
        let start = self.pos;
        self.pos += 1; // {
        let mut props = Vec::new();
        loop {
            self.skip_ws_and_comments()?;
            match self.peek() {
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Node {
                        kind: Kind::Object(props),
                        span: start..self.pos,
                    });
                }
                None => return self.err("unterminated object"),
                _ => {}
            }
            let key_start = self.pos;
            let key = self.parse_string_raw()?;
            self.skip_ws_and_comments()?;
            if self.peek() != Some(b':') {
                return self.err("expected ':' after object key");
            }
            self.pos += 1;
            let value = self.parse_value()?;
            let value_end = value.span.end;
            props.push(Prop {
                key,
                value,
                span: key_start..value_end,
            });
            self.skip_ws_and_comments()?;
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    // Trailing comma allowed before '}'.
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Node {
                        kind: Kind::Object(props),
                        span: start..self.pos,
                    });
                }
                None => return self.err("unterminated object"),
                Some(c) => return self.err(format!("expected ',' or '}}', got {:?}", c as char)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<Node, String> {
        let start = self.pos;
        self.pos += 1; // [
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments()?;
            match self.peek() {
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Node {
                        kind: Kind::Array(items),
                        span: start..self.pos,
                    });
                }
                None => return self.err("unterminated array"),
                _ => {}
            }
            let item = self.parse_value()?;
            items.push(item);
            self.skip_ws_and_comments()?;
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Node {
                        kind: Kind::Array(items),
                        span: start..self.pos,
                    });
                }
                None => return self.err("unterminated array"),
                Some(c) => return self.err(format!("expected ',' or ']', got {:?}", c as char)),
            }
        }
    }
}

/// Parse JSONC text into a span-preserving document.
pub fn parse_doc(text: &str) -> Result<Doc, String> {
    let mut parser = Parser::new(text);
    parser.skip_ws_and_comments()?;
    let root = parser.parse_value()?;
    parser.skip_ws_and_comments()?;
    if parser.pos != parser.bytes.len() {
        return Err(format!(
            "unexpected trailing content at byte {}",
            parser.pos
        ));
    }
    Ok(Doc { root })
}

/// Parse JSONC text into a `serde_json::Value`.
pub fn parse_value(text: &str) -> Result<Value, String> {
    Ok(parse_doc(text)?.root.to_value())
}

/// Parse JSONC text and require an object at the root.
#[allow(dead_code)]
pub fn parse_object(text: &str) -> Result<Map<String, Value>, String> {
    match parse_value(text)? {
        Value::Object(map) => Ok(map),
        _ => Err("expected a JSON object".to_string()),
    }
}

/// Strip `//` line comments and trailing commas (compat helper; the parser
/// above accepts these natively).
#[allow(dead_code)]
pub fn strip_json_comments(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_string {
            result.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        if c == '"' {
            in_string = true;
            result.push(c);
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            while let Some(&next) = chars.peek() {
                if next == '\n' {
                    break;
                }
                chars.next();
            }
            continue;
        }
        result.push(c);
    }
    // Remove trailing commas before } or ]
    let bytes = result.as_bytes();
    let mut out = String::with_capacity(result.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_string = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'}' || bytes[j] == b']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn line_indent(text: &str, pos: usize) -> String {
    let line_start = text[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    text[line_start..pos]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn indent_multiline(value: &Value, indent: &str) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_string());
    let mut lines = pretty.split('\n');
    let mut out = String::new();
    if let Some(first) = lines.next() {
        out.push_str(first);
    }
    for line in lines {
        out.push('\n');
        out.push_str(indent);
        out.push_str(line);
    }
    out
}

fn skip_ws_comments_from(text: &str, mut pos: usize, limit: usize) -> usize {
    let bytes = text.as_bytes();
    loop {
        while pos < limit && bytes.get(pos).is_some_and(|b| b.is_ascii_whitespace()) {
            pos += 1;
        }
        if pos + 1 < limit && bytes[pos] == b'/' && bytes[pos + 1] == b'/' {
            pos += 2;
            while pos < limit && bytes[pos] != b'\n' {
                pos += 1;
            }
            continue;
        }
        if pos + 1 < limit && bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
            pos += 2;
            while pos + 1 < limit && !(bytes[pos] == b'*' && bytes[pos + 1] == b'/') {
                pos += 1;
            }
            pos = (pos + 2).min(limit);
            continue;
        }
        return pos;
    }
}

fn replace_range(text: &str, range: Range<usize>, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len() + replacement.len());
    out.push_str(&text[..range.start]);
    out.push_str(replacement);
    out.push_str(&text[range.end..]);
    out
}

/// Insert a property into an object node in the original text. Returns the new
/// text; only valid for the text the node was parsed from.
fn insert_prop_into_object(
    text: &str,
    object: &Node,
    key: &str,
    value: &Value,
) -> Result<String, String> {
    let props = object
        .as_object_props()
        .ok_or_else(|| "target is not a JSON object".to_string())?;
    let close = object.span.end.saturating_sub(1);
    let parent_indent = line_indent(text, object.span.start);
    let prop_indent = if let Some(first) = props.first() {
        line_indent(text, first.span.start)
    } else {
        format!("{parent_indent}  ")
    };
    let key_json = serde_json::to_string(key).map_err(|e| e.to_string())?;
    let pretty = indent_multiline(value, &prop_indent);

    if props.is_empty() {
        let replacement = format!("\n{prop_indent}{key_json}: {pretty}\n{parent_indent}");
        return Ok(replace_range(
            text,
            (object.span.start + 1)..close,
            &replacement,
        ));
    }

    let last = props.last().unwrap();
    let after_last = skip_ws_comments_from(text, last.value.span.end, close);
    let has_trailing_comma = text.as_bytes().get(after_last) == Some(&b',');
    if has_trailing_comma {
        // Insert after the existing comma.
        let insert_at = after_last + 1;
        let replacement = format!("\n{prop_indent}{key_json}: {pretty}");
        return Ok(replace_range(text, insert_at..insert_at, &replacement));
    }
    // Insert comma right after the last value, then the new property before
    // any trailing comments/whitespace and the closing brace.
    let insertion = format!(",\n{prop_indent}{key_json}: {pretty}");
    let mut out = String::with_capacity(text.len() + insertion.len());
    out.push_str(&text[..last.value.span.end]);
    out.push_str(&insertion);
    out.push_str(&text[last.value.span.end..]);
    Ok(out)
}

/// Set/replace `projects[<root>]` in a JSONC config document, preserving the
/// rest of the file (including comments).
pub fn set_project_section(text: &str, root: &str, section: &Value) -> Result<String, String> {
    let doc = parse_doc(text)?;
    let props = doc
        .root
        .as_object_props()
        .ok_or_else(|| "config root must be an object".to_string())?;
    let projects_prop = props.iter().find(|p| p.key == "projects");
    let Some(projects_prop) = projects_prop else {
        let mut projects = Map::new();
        projects.insert(root.to_string(), section.clone());
        return insert_prop_into_object(text, &doc.root, "projects", &Value::Object(projects));
    };

    match &projects_prop.value.kind {
        Kind::Object(entries) => {
            if let Some(existing) = entries.iter().find(|p| p.key == root) {
                let indent = line_indent(text, existing.span.start);
                let replacement = indent_multiline(section, &indent);
                return Ok(replace_range(
                    text,
                    existing.value.span.clone(),
                    &replacement,
                ));
            }
            let new_projects = insert_prop_into_object(text, &projects_prop.value, root, section)?;
            // `insert_prop_into_object` returned a full document text; we need
            // to swap only the projects value span in the original text.
            let new_doc = parse_doc(&new_projects)?;
            let new_props = new_doc.root.as_object_props().unwrap();
            let new_projects_prop = new_props
                .iter()
                .find(|p| p.key == "projects")
                .ok_or_else(|| "projects property vanished".to_string())?;
            let new_value_text = &new_projects[new_projects_prop.value.span.clone()];
            Ok(replace_range(
                text,
                projects_prop.value.span.clone(),
                new_value_text,
            ))
        }
        _ => {
            let mut projects = Map::new();
            projects.insert(root.to_string(), section.clone());
            let indent = line_indent(text, projects_prop.span.start);
            let replacement = indent_multiline(&Value::Object(projects), &indent);
            Ok(replace_range(
                text,
                projects_prop.value.span.clone(),
                &replacement,
            ))
        }
    }
}

/// Remove `projects[<root>]` while preserving comments and sibling sections.
/// Returns `(new_text, removed)`.
pub fn remove_project_section(text: &str, root: &str) -> Result<(String, bool), String> {
    let doc = parse_doc(text)?;
    let Some(props) = doc.root.as_object_props() else {
        return Err("config root must be an object".to_string());
    };
    let Some(projects_prop) = props.iter().find(|p| p.key == "projects") else {
        return Ok((text.to_string(), false));
    };
    let Kind::Object(entries) = &projects_prop.value.kind else {
        return Ok((text.to_string(), false));
    };
    let Some(idx) = entries.iter().position(|p| p.key == root) else {
        return Ok((text.to_string(), false));
    };
    let removed = entries[idx].span.clone();
    let new_text = if entries.len() == 1 {
        // Keep an empty object: replace inner content with nothing.
        let close = projects_prop.value.span.end.saturating_sub(1);
        let open = projects_prop.value.span.start + 1;
        replace_range(text, open..close, "")
    } else if idx + 1 < entries.len() {
        // Remove from this key through the start of the next key.
        let next_start = entries[idx + 1].span.start;
        replace_range(text, removed.start..next_start, "")
    } else {
        // Last entry: remove back through the previous entry's trailing comma.
        let prev = &entries[idx - 1];
        let cutoff = skip_ws_comments_from(text, prev.value.span.end, removed.start);
        let start = if text.as_bytes().get(cutoff) == Some(&b',') {
            cutoff
        } else {
            prev.value.span.end
        };
        replace_range(text, start..removed.end, "")
    };
    Ok((new_text, true))
}

/// Insert a top-level property into an object document if absent.
pub fn insert_root_prop_if_missing(
    text: &str,
    key: &str,
    value: &Value,
) -> Result<Option<String>, String> {
    let doc = parse_doc(text)?;
    let props = doc
        .root
        .as_object_props()
        .ok_or_else(|| "config root must be an object".to_string())?;
    if props.iter().any(|p| p.key == key) {
        return Ok(None);
    }
    Ok(Some(insert_prop_into_object(text, &doc.root, key, value)?))
}

/// Set `parent.key = value` in a JSONC document, preserving surrounding
/// comments/formatting. Adds the property when missing.
pub fn set_nested_prop(
    text: &str,
    parent: &str,
    key: &str,
    value: &Value,
) -> Result<String, String> {
    let doc = parse_doc(text)?;
    let Some(props) = doc.root.as_object_props() else {
        return Err("config root must be an object".to_string());
    };
    let Some(parent_prop) = props.iter().find(|p| p.key == parent) else {
        return Err(format!("missing config section {parent}"));
    };
    let Some(children) = parent_prop.value.as_object_props() else {
        return Err(format!("config section {parent} is not an object"));
    };
    if let Some(child) = children.iter().find(|p| p.key == key) {
        let indent = line_indent(text, child.span.start);
        let replacement = indent_multiline(value, &indent);
        return Ok(replace_range(text, child.value.span.clone(), &replacement));
    }
    let updated_child = insert_prop_into_object(text, &parent_prop.value, key, value)?;
    let updated_doc = parse_doc(&updated_child)?;
    let updated_root = updated_doc.root.as_object_props().unwrap();
    let updated_parent = updated_root.iter().find(|p| p.key == parent).unwrap();
    let child_text = &updated_child[updated_parent.value.span.clone()];
    Ok(replace_range(
        text,
        parent_prop.value.span.clone(),
        child_text,
    ))
}

/// Insert a nested property `parent.key` into an object document if missing.
pub fn insert_nested_prop_if_missing(
    text: &str,
    parent: &str,
    key: &str,
    value: &Value,
) -> Result<Option<String>, String> {
    let doc = parse_doc(text)?;
    let Some(props) = doc.root.as_object_props() else {
        return Ok(None);
    };
    let Some(parent_prop) = props.iter().find(|p| p.key == parent) else {
        return Ok(None);
    };
    let Some(child_props) = parent_prop.value.as_object_props() else {
        return Ok(None);
    };
    if child_props.iter().any(|p| p.key == key) {
        return Ok(None);
    }
    let updated_child = insert_prop_into_object(text, &parent_prop.value, key, value)?;
    let updated_doc = parse_doc(&updated_child)?;
    let updated_root = updated_doc.root.as_object_props().unwrap();
    let updated_parent = updated_root.iter().find(|p| p.key == parent).unwrap();
    let child_text = &updated_child[updated_parent.value.span.clone()];
    Ok(Some(replace_range(
        text,
        parent_prop.value.span.clone(),
        child_text,
    )))
}

fn build_nested_value(keys: &[&str], value: &Value) -> Value {
    let mut out = value.clone();
    for key in keys.iter().rev() {
        let mut map = Map::new();
        map.insert((*key).to_string(), out);
        out = Value::Object(map);
    }
    out
}

/// Set `path` (nested object keys) in a JSONC document to `value`,
/// preserving comments and untouched formatting. Creates missing nested
/// objects when an intermediate key is absent.
pub fn set_path_value(text: &str, path: &[&str], value: &Value) -> Result<String, String> {
    if path.is_empty() {
        return Err("empty path".to_string());
    }
    let doc = parse_doc(text)?;
    let mut node: &Node = &doc.root;
    for (i, key) in path.iter().enumerate() {
        let props = node
            .as_object_props()
            .ok_or_else(|| format!("path parent is not an object at {key}"))?;
        let last = i + 1 == path.len();
        if last {
            if let Some(prop) = props.iter().find(|p| p.key == *key) {
                let indent = line_indent(text, prop.span.start);
                let replacement = indent_multiline(value, &indent);
                return Ok(replace_range(text, prop.value.span.clone(), &replacement));
            }
            return insert_prop_into_object(text, node, key, value);
        }
        match props.iter().find(|p| p.key == *key) {
            Some(prop) if prop.value.as_object_props().is_some() => {
                node = &prop.value;
            }
            Some(prop) => {
                let nested = build_nested_value(&path[i + 1..], value);
                let indent = line_indent(text, prop.span.start);
                let replacement = indent_multiline(&nested, &indent);
                return Ok(replace_range(text, prop.value.span.clone(), &replacement));
            }
            None => {
                let nested = build_nested_value(&path[i + 1..], value);
                return insert_prop_into_object(text, node, key, &nested);
            }
        }
    }
    unreachable!()
}

fn remove_prop_from_object(text: &str, object: &Node, idx: usize) -> Result<String, String> {
    let entries = object
        .as_object_props()
        .ok_or_else(|| "target is not a JSON object".to_string())?;
    let removed = entries[idx].span.clone();
    if entries.len() == 1 {
        let close = object.span.end.saturating_sub(1);
        let open = object.span.start + 1;
        return Ok(replace_range(text, open..close, ""));
    }
    if idx + 1 < entries.len() {
        let next_start = entries[idx + 1].span.start;
        Ok(replace_range(text, removed.start..next_start, ""))
    } else {
        let prev = &entries[idx - 1];
        let cutoff = skip_ws_comments_from(text, prev.value.span.end, removed.start);
        let start = if text.as_bytes().get(cutoff) == Some(&b',') {
            cutoff
        } else {
            prev.value.span.end
        };
        Ok(replace_range(text, start..removed.end, ""))
    }
}

/// Remove `path` (nested object keys) from a JSONC document. Returns `None`
/// when any segment is missing (no edit needed).
pub fn remove_path_key(text: &str, path: &[&str]) -> Result<Option<String>, String> {
    if path.is_empty() {
        return Ok(None);
    }
    let doc = parse_doc(text)?;
    let mut node: &Node = &doc.root;
    for (i, key) in path.iter().enumerate() {
        let Some(props) = node.as_object_props() else {
            return Ok(None);
        };
        let Some(prop) = props.iter().find(|p| p.key == *key) else {
            return Ok(None);
        };
        if i + 1 == path.len() {
            let idx = props
                .iter()
                .position(|p| p.key == *key)
                .expect("property present");
            return Ok(Some(remove_prop_from_object(text, node, idx)?));
        }
        if prop.value.as_object_props().is_none() {
            return Ok(None);
        }
        node = &prop.value;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_comments_and_trailing_commas() {
        let text = r#"{
          // comment
          "a": 1,
          "b": [1, 2,], /* block */
          "c": "http://x//y", // tail
        }"#;
        let v = parse_value(text).unwrap();
        assert_eq!(v, json!({"a":1,"b":[1,2],"c":"http://x//y"}));
    }

    #[test]
    fn sets_and_removes_project_section_preserving_comments() {
        let text = "{\n  // keep me\n  \"projects\": {\n    \"/a\": {\"root\": \".\"}\n  },\n  \"watch\": {\"enabled\": true}\n}\n";
        let updated =
            set_project_section(text, "/b", &json!({"root":".","include":["src/**"]})).unwrap();
        assert!(updated.contains("// keep me"));
        let parsed = parse_object(&updated).unwrap();
        assert_eq!(parsed["projects"]["/a"]["root"], ".");
        assert_eq!(parsed["projects"]["/b"]["root"], ".");
        let (removed, changed) = remove_project_section(&updated, "/a").unwrap();
        assert!(changed);
        let parsed = parse_object(&removed).unwrap();
        assert!(parsed["projects"].get("/a").is_none());
        assert_eq!(parsed["projects"]["/b"]["root"], ".");
        assert_eq!(parsed["watch"]["enabled"], true);
    }

    #[test]
    fn adds_projects_key_when_missing() {
        let text = "{\n  // hello\n  \"watch\": {}\n}\n";
        let updated = set_project_section(text, "/x", &json!({"root": "."})).unwrap();
        assert!(updated.contains("// hello"));
        let parsed = parse_object(&updated).unwrap();
        assert_eq!(parsed["projects"]["/x"]["root"], ".");
    }
}
