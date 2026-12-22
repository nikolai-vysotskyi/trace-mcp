// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! JSONC helpers built on `jsonc-parser`'s lossless CST.
//!
//! Used for:
//! - reading JSONC files (`parse_value` accepts comments/trailing commas);
//! - comment- and formatting-preserving edits for AMP, Zed and OpenCode
//!   (`set_property` / `remove_properties`), matching the JSONC behavior TS
//!   gets from `jsonc-parser`'s `modify()`/`applyEdits()` for AMP/Zed and
//!   intentionally extending that preservation to OpenCode (TS currently
//!   normalizes it away; documented deviation).
//! - value-level helpers shared by several client formats.

use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use jsonc_parser::ParseOptions;
use serde_json::{Map, Number, Value};

/// Parse JSON or JSONC text into a `serde_json::Value`.
pub fn parse_value(text: &str) -> Result<Value, String> {
    jsonc_parser::parse_to_serde_value::<Value>(text, &ParseOptions::default())
        .map_err(|err| err.to_string())
}

/// Convert a `serde_json::Value` to the CST input representation.
pub fn to_cst_input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(b) => CstInputValue::Bool(*b),
        Value::Number(n) => CstInputValue::Number(number_literal(n)),
        Value::String(s) => CstInputValue::String(s.clone()),
        Value::Array(arr) => CstInputValue::Array(arr.iter().map(to_cst_input).collect()),
        Value::Object(map) => CstInputValue::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), to_cst_input(v)))
                .collect(),
        ),
    }
}

/// JSON number literal text (preserves `1.0` style when serde kept it).
fn number_literal(number: &Number) -> String {
    // serde_json's Display prints finite numbers; non-finite is impossible in
    // a JSON value created through parsing/direct construction.
    number.to_string()
}

/// Serialize an object/mapping for a JSONC property value in deterministic
/// field order (node order for `Value::Object` is serde_json's map order).
pub fn value_to_cst_input(value: &Value) -> CstInputValue {
    to_cst_input(value)
}

fn object_at_path(root: &CstRootNode, path: &[&str]) -> Result<Option<CstObject>, String> {
    let mut current = root.object_value_or_set();
    if path.is_empty() {
        return Ok(Some(current));
    }
    for (idx, segment) in path.iter().enumerate() {
        if idx == path.len() - 1 {
            return Ok(Some(current));
        }
        current = match current.get(segment) {
            Some(prop) => prop.object_value_or_set(),
            None => current.object_value_or_set(segment),
        };
    }
    Ok(Some(current))
}

/// Set a nested property under an object path, preserving comments and
/// formatting around untouched regions. Creates intermediate objects when
/// missing (or replaces a non-object intermediate, mirroring `jsonc-parser`
/// modify's create behavior).
pub fn set_property(content: &str, path: &[&str], value: &Value) -> Result<String, String> {
    if path.is_empty() {
        return Err("JSONC property path must not be empty".to_string());
    }
    let source = if content.trim().is_empty() {
        "{}"
    } else {
        content
    };
    let root = CstRootNode::parse(source, &ParseOptions::default())
        .map_err(|err| format!("JSONC parse error: {err}"))?;
    let parent = object_at_path(&root, path)?.expect("object path");
    let key = path[path.len() - 1];
    let input = to_cst_input(value);
    match parent.get(key) {
        Some(prop) => prop.set_value(input),
        None => {
            parent.append(key, input);
        }
    }
    let rendered = root.to_string();
    Ok(rendered)
}

/// Remove any of `keys` directly under `top_key` (or at the root when
/// `top_key` is `None`), preserving comments/formatting around remaining
/// content. Returns the updated text and the keys that were present.
pub fn remove_properties(
    content: &str,
    top_key: Option<&str>,
    keys: &[&str],
) -> Result<(String, Vec<String>), String> {
    if content.trim().is_empty() {
        return Ok((content.to_string(), Vec::new()));
    }
    let root = CstRootNode::parse(content, &ParseOptions::default())
        .map_err(|err| format!("JSONC parse error: {err}"))?;
    let Some(root_obj) = root.object_value() else {
        return Ok((content.to_string(), Vec::new()));
    };
    let Some(parent) = (match top_key {
        Some(top) => root_obj.object_value(top),
        None => Some(root_obj),
    }) else {
        return Ok((content.to_string(), Vec::new()));
    };
    let mut removed = Vec::new();
    for key in keys {
        if let Some(prop) = parent.get(key) {
            prop.remove();
            removed.push((*key).to_string());
        }
    }
    if removed.is_empty() {
        return Ok((content.to_string(), Vec::new()));
    }
    Ok((root.to_string(), removed))
}

/// Make sure a JSON/JSONC document ends with exactly one trailing newline
/// (atomic writers in TS add one if missing; never strip user newlines).
pub fn with_trailing_newline(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_string()
    } else {
        format!("{text}\n")
    }
}

/// Ordered object builder that preserves field insertion order on serialization
/// (serde_json's default `Map` is a `BTreeMap`, which re-orders keys). We use
/// `serde_json::to_value` for matching, but write JSONC values from this
/// ordered construction.
pub fn ordered_object(fields: Vec<(&str, Value)>) -> CstInputValue {
    CstInputValue::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), to_cst_input(&v)))
            .collect(),
    )
}

/// Set a property from a pre-built `CstInputValue` (preserves caller field order).
pub fn set_property_cst(
    content: &str,
    path: &[&str],
    value: CstInputValue,
) -> Result<String, String> {
    if path.is_empty() {
        return Err("JSONC property path must not be empty".to_string());
    }
    let source = if content.trim().is_empty() {
        "{}"
    } else {
        content
    };
    let root = CstRootNode::parse(source, &ParseOptions::default())
        .map_err(|err| format!("JSONC parse error: {err}"))?;
    let parent = object_at_path(&root, path)?.expect("object path");
    let key = path[path.len() - 1];
    match parent.get(key) {
        Some(prop) => prop.set_value(value),
        None => {
            parent.append(key, value);
        }
    }
    Ok(root.to_string())
}

/// Convert a `Value::Object` into an ordered CST input following the order of
/// an explicit key list (used to emit stable entry field order matching TS).
pub fn object_from_ordered_fields(fields: Vec<(&str, Value)>) -> CstInputValue {
    ordered_object(fields)
}

#[allow(dead_code)]
fn _map_type_check(_: &Map<String, Value>) {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn set_property_preserves_comments_and_neighbours() {
        let input = "{\n  // keep me\n  \"theme\": \"dark\",\n  \"amp.mcpServers\": {\n    // legacy\n    \"trace-mcp\": { \"command\": \"old\" }\n  }\n}\n";
        let updated = set_property(
            input,
            &["amp.mcpServers", "trace"],
            &json!({"command": "/bin/trace", "args": ["serve"]}),
        )
        .unwrap();
        assert!(updated.contains("// keep me"), "{updated}");
        assert!(updated.contains("\"theme\": \"dark\""), "{updated}");
        assert!(updated.contains("\"trace\""), "{updated}");
        assert!(updated.contains("/bin/trace"), "{updated}");
    }

    #[test]
    fn remove_properties_keeps_comments_elsewhere() {
        let input = "{\n  // keep me\n  \"context_servers\": {\n    \"trace\": { \"command\": \"x\" },\n    \"trace-mcp\": { \"command\": \"y\" }\n  }\n}\n";
        let (updated, removed) =
            remove_properties(input, Some("context_servers"), &["trace", "trace-mcp"]).unwrap();
        assert_eq!(removed, vec!["trace".to_string(), "trace-mcp".to_string()]);
        assert!(updated.contains("// keep me"), "{updated}");
        assert!(!updated.contains("\"trace\""), "{updated}");
        // Parseable result.
        let parsed = parse_value(&updated).unwrap();
        assert!(parsed["context_servers"].as_object().unwrap().is_empty());
    }

    #[test]
    fn parse_value_accepts_comments_and_trailing_commas() {
        let parsed = parse_value("{ // c\n \"a\": 1, \n}").unwrap();
        assert_eq!(parsed["a"], 1);
    }
}
