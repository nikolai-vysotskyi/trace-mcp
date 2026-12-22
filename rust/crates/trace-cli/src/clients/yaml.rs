// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Hermes Agent `config.yaml` writer/remover using `yaml-edit`'s lossless CST
//! (comments and neighboring keys are preserved, matching the TS Document API
//! behavior).

use std::str::FromStr;

use serde_json::{Map, Value};
use yaml_edit::YamlNode;
use yaml_edit::{Document, Mapping, Sequence};

use super::entry::McpServerEntry;
use super::{LEGACY_MCP_KEY, MCP_KEY};

/// Parse YAML text into a `serde_json::Value` for matching/status checks.
pub fn parse_yaml_value(text: &str) -> Result<Value, String> {
    let doc = Document::from_str(text)
        .map_err(|err| format!("Hermes config.yaml has parse errors: {err}"))?;
    let Some(root) = doc.as_mapping() else {
        return Ok(Value::Null);
    };
    Ok(mapping_to_value(&root))
}

fn scalar_to_value(node: &YamlNode) -> Value {
    let Some(scalar) = node.as_scalar() else {
        return Value::Null;
    };
    if scalar.is_null() {
        return Value::Null;
    }
    if let Some(b) = scalar.as_bool() {
        return Value::Bool(b);
    }
    // Integer parsing must come before float: `as_f64` accepts integer text.
    if let Some(i) = scalar.as_i64() {
        return Value::Number(i.into());
    }
    if let Some(f) = scalar.as_f64() {
        if let Some(n) = serde_json::Number::from_f64(f) {
            return Value::Number(n);
        }
    }
    Value::String(scalar.as_string())
}

fn node_to_value(node: &YamlNode) -> Value {
    if node.as_scalar().is_some() {
        return scalar_to_value(node);
    }
    if let Some(mapping) = node.as_mapping() {
        return mapping_to_value(mapping);
    }
    if let Some(sequence) = node.as_sequence() {
        return Value::Array(sequence.values().map(|v| node_to_value(&v)).collect());
    }
    Value::Null
}

fn mapping_to_value(mapping: &Mapping) -> Value {
    let mut map = Map::new();
    for (key, value) in mapping {
        let key_string = match key.as_scalar() {
            Some(scalar) => scalar.as_string(),
            None => continue,
        };
        map.insert(key_string, node_to_value(&value));
    }
    Value::Object(map)
}

/// Render a string as a YAML scalar, quoting when raw punctuation would
/// change meaning (Windows paths with `:`, values with `#`, etc.).
fn yaml_scalar(value: &str) -> String {
    let needs_quote = value.is_empty()
        || value.trim() != value
        || value.contains([
            ':', '#', '{', '}', '[', ']', ',', '&', '*', '?', '|', '>', '!', '%', '@', '`', '"',
            '\'', '\n', '\r', '\t',
        ]);
    if needs_quote {
        serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
    } else {
        value.to_string()
    }
}

/// Lines for a block-style `mcp_servers.trace` entry using flow syntax for
/// args (matching the inline-style merges in the WP-H flow tests).
fn flow_style_trace_lines(
    entry: &McpServerEntry,
    timeout: i64,
    connect_timeout: i64,
    indent: &str,
) -> Vec<String> {
    let mut out = vec![format!("{indent}trace:")];
    out.push(format!(
        "{indent}  command: {}",
        yaml_scalar(&entry.command)
    ));
    if let Some(cwd) = &entry.cwd {
        out.push(format!("{indent}  cwd: {}", yaml_scalar(cwd)));
    }
    let args: Vec<String> = entry
        .args
        .iter()
        .map(|a| serde_json::to_string(a).unwrap_or_else(|_| format!("\"{a}\"")))
        .collect();
    out.push(format!("{indent}  args: [{}]", args.join(", ")));
    out.push(format!("{indent}  timeout: {timeout}"));
    out.push(format!("{indent}  connect_timeout: {connect_timeout}"));
    out
}

/// Split flow-mapping entries at top-level commas, respecting nested
/// braces/brackets and single/double-quoted strings. Returns None on
/// unbalanced delimiters.
fn split_flow_entries(inner: &str) -> Option<Vec<String>> {
    let mut entries = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in inner.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if q == '"' && !escaped && ch == '\\' {
                escaped = true;
                continue;
            }
            if !escaped && ch == q {
                quote = None;
            }
            escaped = false;
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            '{' | '[' => {
                depth += 1;
                current.push(ch);
            }
            '}' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
                current.push(ch);
            }
            ',' if depth == 0 => {
                let trimmed = current.trim();
                if !trimmed.is_empty() {
                    entries.push(trimmed.to_string());
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if quote.is_some() || depth != 0 {
        return None;
    }
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        entries.push(trimmed.to_string());
    }
    Some(entries)
}

/// Extract the key of a flow-mapping entry (before the first top-level `:`).
fn flow_entry_key(entry: &str) -> Option<String> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut depth = 0i32;
    for (idx, ch) in entry.char_indices() {
        if let Some(q) = quote {
            if q == '"' && !escaped && ch == '\\' {
                escaped = true;
                continue;
            }
            if !escaped && ch == q {
                quote = None;
            }
            escaped = false;
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' | '[' => depth += 1,
            '}' | ']' => depth -= 1,
            ':' if depth == 0 => {
                let raw = entry[..idx].trim();
                let unquoted = raw
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(raw);
                return Some(unquoted.to_string());
            }
            _ => {}
        }
    }
    None
}

/// Merge an inline/flow `mcp_servers: { ... }` mapping into block style plus
/// the new trace entry. Returns None when the file has no top-level flow
/// `mcp_servers` line.
fn try_render_flow_mcp_servers(
    raw: &str,
    entry: &McpServerEntry,
    timeout: i64,
    connect_timeout: i64,
) -> Option<Result<String, String>> {
    let lines: Vec<&str> = raw.split('\n').collect();
    let line_idx = lines.iter().position(|line| {
        let trimmed = line.trim_start();
        trimmed
            .strip_prefix("mcp_servers:")
            .is_some_and(|rest| rest.trim_start().starts_with('{'))
    })?;
    let line = lines[line_idx];
    let had_trailing_newline = raw.ends_with('\n');
    let rest = line.trim_start().strip_prefix("mcp_servers:")?.trim();
    if !rest.starts_with('{') {
        return None;
    }
    // Find the matching closing brace for this flow mapping, respecting
    // nested collections and quoted strings. Only handle a mapping that closes
    // on this line and is followed by end-of-line or a comment; a multiline
    // flow mapping (or any other shape yaml-edit parses) must fall through to
    // the Document API path instead of being rejected here.
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut close_idx: Option<usize> = None;
    for (idx, ch) in rest.char_indices() {
        if let Some(q) = quote {
            if q == '"' && !escaped && ch == '\\' {
                escaped = true;
                continue;
            }
            if !escaped && ch == q {
                quote = None;
            }
            escaped = false;
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close_idx = Some(idx);
                    break;
                }
                if depth < 0 {
                    return None;
                }
            }
            _ => {}
        }
    }
    let close_idx = close_idx?;
    let inner = &rest[1..close_idx];
    let tail = rest[close_idx + 1..].trim();
    if !tail.is_empty() && !tail.starts_with('#') {
        return None;
    }
    let trailing_comment = if tail.starts_with('#') {
        Some(tail.to_string())
    } else {
        None
    };
    let entries = split_flow_entries(inner.trim())?;

    let mut out: Vec<String> = lines[..line_idx].iter().map(|l| (*l).to_string()).collect();
    out.push("mcp_servers:".to_string());
    if let Some(comment) = trailing_comment {
        out.push(format!("  {comment}"));
    }
    for entry_raw in entries {
        let key = flow_entry_key(&entry_raw).unwrap_or_default();
        if key == MCP_KEY || key == LEGACY_MCP_KEY {
            continue;
        }
        out.push(format!("  {entry_raw}"));
    }
    out.extend(flow_style_trace_lines(
        entry,
        timeout,
        connect_timeout,
        "  ",
    ));
    out.extend(lines[line_idx + 1..].iter().map(|l| (*l).to_string()));
    if !had_trailing_newline && out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Some(Ok(rendered))
}
/// Render the Hermes YAML config with `mcp_servers.trace` set to the expected
/// entry (command, args, optional cwd, Hermes boot defaults) and any legacy
/// `trace-mcp` entry removed. Preserves comments and surrounding content.
pub fn render_hermes_yaml(
    existing: Option<&str>,
    entry: &McpServerEntry,
    timeout: i64,
    connect_timeout: i64,
) -> Result<String, String> {
    if let Some(raw) = existing {
        // Validate first so malformed inline YAML is refused with the same
        // parse-error message as the block path (never silently rewritten).
        if let Err(err) = Document::from_str(raw) {
            return Err(format!("Hermes config.yaml has parse errors: {err}"));
        }
        if let Some(result) = try_render_flow_mcp_servers(raw, entry, timeout, connect_timeout) {
            return result;
        }
    }
    let doc = match existing {
        None => Document::new_mapping(),
        Some(raw) if raw.trim().is_empty() => Document::new_mapping(),
        Some(raw) => {
            let doc = Document::from_str(raw)
                .map_err(|err| format!("Hermes config.yaml has parse errors: {err}"))?;
            if doc.as_mapping().is_none() {
                return Err("Hermes config.yaml root is not a mapping".to_string());
            }
            doc
        }
    };
    let root = doc.as_mapping().expect("mapping checked/created");
    let has_mcp_servers = root.get("mcp_servers").is_some_and(|n| n.is_mapping());
    if !has_mcp_servers {
        root.set("mcp_servers", Mapping::new());
    }
    let servers = root
        .get_mapping("mcp_servers")
        .ok_or_else(|| "Hermes config.yaml mcp_servers is not a mapping".to_string())?;

    if servers.contains_key(LEGACY_MCP_KEY) {
        servers.remove(LEGACY_MCP_KEY);
    }

    let child = Mapping::new();
    child.set("command", entry.command.as_str());
    let args = Sequence::new();
    for arg in &entry.args {
        args.push(arg.as_str());
    }
    child.set("args", args);
    if let Some(cwd) = &entry.cwd {
        child.set("cwd", cwd.as_str());
    }
    child.set("timeout", timeout);
    child.set("connect_timeout", connect_timeout);
    servers.set(MCP_KEY, child);

    let rendered = doc.to_string();
    Ok(if rendered.ends_with('\n') {
        rendered
    } else {
        format!("{rendered}\n")
    })
}

/// Remove `mcp_servers.trace` and `mcp_servers.trace-mcp` from Hermes YAML.
/// Returns `(updated_text, removed_any)`. A parse error mirrors TS: throws.
pub fn remove_hermes_yaml_entries(existing: &str) -> Result<(String, bool), String> {
    if existing.trim().is_empty() {
        return Ok((existing.to_string(), false));
    }
    let doc = Document::from_str(existing)
        .map_err(|err| format!("Hermes config.yaml has parse errors: {err}"))?;
    let Some(root) = doc.as_mapping() else {
        return Ok((existing.to_string(), false));
    };
    let Some(servers) = root.get_mapping("mcp_servers") else {
        return Ok((existing.to_string(), false));
    };
    let mut removed = false;
    for key in [MCP_KEY, LEGACY_MCP_KEY] {
        if servers.contains_key(key) {
            servers.remove(key);
            removed = true;
        }
    }
    if !removed {
        return Ok((existing.to_string(), false));
    }
    Ok((doc.to_string(), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> McpServerEntry {
        McpServerEntry {
            kind: None,
            command: "/Users/tester/.trace/bin/trace".into(),
            args: vec!["serve".into()],
            cwd: None,
            env: None,
            always_load: None,
        }
    }

    #[test]
    fn creates_hermes_yaml_with_defaults() {
        let rendered = render_hermes_yaml(None, &entry(), 180, 120).unwrap();
        assert!(rendered.contains("mcp_servers:"), "{rendered}");
        assert!(rendered.contains("trace:"), "{rendered}");
        assert!(
            rendered.contains("command: /Users/tester/.trace/bin/trace"),
            "{rendered}"
        );
        assert!(rendered.contains("- serve"), "{rendered}");
        assert!(rendered.contains("timeout: 180"), "{rendered}");
        assert!(rendered.contains("connect_timeout: 120"), "{rendered}");
        let parsed = parse_yaml_value(&rendered).unwrap();
        assert_eq!(parsed["mcp_servers"]["trace"]["timeout"], 180);
        assert_eq!(parsed["mcp_servers"]["trace"]["args"][0], "serve");
    }

    #[test]
    fn preserves_comments_and_removes_legacy_key() {
        let existing = "# my hermes config\nmodel: claude\nmcp_servers:\n  # legacy entry\n  trace-mcp:\n    command: old\n  other:\n    command: x\nhooks:\n  pre_tool_call: []\n";
        let rendered = render_hermes_yaml(Some(existing), &entry(), 180, 120).unwrap();
        assert!(rendered.contains("# my hermes config"), "{rendered}");
        assert!(
            rendered.contains("# legacy entry") || !rendered.contains("trace-mcp"),
            "{rendered}"
        );
        assert!(!rendered.contains("trace-mcp"), "{rendered}");
        assert!(rendered.contains("other:"), "{rendered}");
        assert!(rendered.contains("hooks:"), "{rendered}");
        assert!(rendered.contains("timeout: 180"), "{rendered}");
        let parsed = parse_yaml_value(&rendered).unwrap();
        assert_eq!(
            parsed["mcp_servers"]["trace"]["command"],
            "/Users/tester/.trace/bin/trace"
        );
        assert_eq!(parsed["mcp_servers"]["other"]["command"], "x");
        assert_eq!(parsed["model"], "claude");
    }

    #[test]
    fn reports_malformed_yaml_parse_errors() {
        let err =
            render_hermes_yaml(Some("mcp_servers: [unclosed\n"), &entry(), 180, 120).unwrap_err();
        assert!(err.contains("parse errors"), "{err}");
    }

    #[test]
    fn removes_trace_keys_preserving_neighbours() {
        let existing = "model: claude\nmcp_servers:\n  trace:\n    command: a\n  trace-mcp:\n    command: b\n  other:\n    command: c\n";
        let (updated, removed) = remove_hermes_yaml_entries(existing).unwrap();
        assert!(removed);
        assert!(!updated.contains("trace-mcp"), "{updated}");
        let parsed = parse_yaml_value(&updated).unwrap();
        assert!(parsed["mcp_servers"].get("trace").is_none());
        assert_eq!(parsed["mcp_servers"]["other"]["command"], "c");
    }

    #[test]
    fn removal_reports_absent() {
        let (updated, removed) =
            remove_hermes_yaml_entries("model: claude\nmcp_servers:\n  other:\n    command: c\n")
                .unwrap();
        assert!(!removed);
        assert!(updated.contains("mcp_servers"));
    }
    #[test]
    fn flow_mapping_spanning_multiple_lines_falls_through_to_document_path() {
        let existing =
            "model: multi\nmcp_servers: {\n  other: {command: \"other-server\", args: [x]}\n}\n";
        let rendered = render_hermes_yaml(Some(existing), &entry(), 180, 120)
            .expect("multiline flow YAML must remain updatable");
        let parsed = parse_yaml_value(&rendered).unwrap();
        assert_eq!(parsed["model"], "multi");
        assert_eq!(parsed["mcp_servers"]["other"]["command"], "other-server");
        assert_eq!(
            parsed["mcp_servers"]["trace"]["command"],
            "/Users/tester/.trace/bin/trace"
        );
        assert_eq!(parsed["mcp_servers"]["trace"]["timeout"], 180);
    }

    #[test]
    fn single_line_flow_mapping_with_trailing_comment_is_accepted_and_preserved() {
        let existing = "model: comment\nmcp_servers: {other: {command: \"other-server\", args: [x]}} # keep me\n";
        let rendered = render_hermes_yaml(Some(existing), &entry(), 180, 120).unwrap();
        assert!(rendered.contains("# keep me"), "{rendered}");
        let parsed = parse_yaml_value(&rendered).unwrap();
        assert_eq!(parsed["model"], "comment");
        assert_eq!(parsed["mcp_servers"]["other"]["command"], "other-server");
        assert_eq!(
            parsed["mcp_servers"]["trace"]["command"],
            "/Users/tester/.trace/bin/trace"
        );
        // Single-line mapping with a neighboring key after the flow closes on
        // the same line is not our fast path; yaml-edit handles or errors.
        let multiline_flow_with_comment =
            "model: multi\nmcp_servers: { # comment\n  other: {command: x}\n}\n";
        let rendered = render_hermes_yaml(Some(multiline_flow_with_comment), &entry(), 180, 120);
        assert!(rendered.is_ok(), "{rendered:?}");
    }
}
