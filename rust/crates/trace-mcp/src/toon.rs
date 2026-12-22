// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Token-Oriented Object Notation (TOON) encoder, matching
//! `@toon-format/toon@4.4.0` defaults (`indentSize: 2`, comma delimiter).
//!
//! Ported from the JavaScript reference encoder (spec v4.1) so
//! `output_format: "toon"` responses round-trip through `@toon-format/toon`'s
//! `decode()` to the identical JSON payload. Only the default delimiter and
//! indentation are exposed: the TS tools call `encode(payload)` without custom
//! options (see `src/tools/_common/output-format.ts`).

use serde_json::{Map, Value};

/// Encode a JSON value into a TOON string.
pub fn encode(input: &Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    match input {
        // TS encodeJsonValue special-cases a BOM-prefixed root string by
        // quoting it, because the BOM is otherwise a legal unquoted token.
        Value::String(s) if s.starts_with('\u{FEFF}') => {
            lines.push(format!("\"{}\"", escape_string(s)));
        }
        _ if is_encodable_primitive(input) => {
            let token = encode_primitive(input);
            if !token.is_empty() {
                lines.push(token);
            }
        }
        Value::Array(items) => encode_array_lines(None, items, 0, &mut lines),
        Value::Object(obj) => {
            if let Some(fields) = extract_keyed_tabular_fields(obj) {
                encode_keyed_object_lines(None, obj, &fields, 0, &mut lines);
            } else {
                encode_object_lines(obj, 0, &mut lines);
            }
        }
        // Unreachable: null/bool/number/string are primitives handled above.
        _ => {}
    }
    lines.join("\n")
}

/// JS `String(number)` for a JSON number (what `encodePrimitive` emits).
pub fn format_json_number(number: &serde_json::Number) -> String {
    if number.is_i64() {
        return number.as_i64().unwrap_or(0).to_string();
    }
    if number.is_u64() {
        return number.as_u64().unwrap_or(0).to_string();
    }
    format_js_number(number.as_f64().unwrap_or(0.0))
}

/// Format an `f64` exactly like ECMAScript `Number.prototype.toString()`
/// (finite values only; non-finite JSON numbers cannot exist).
pub fn format_js_number(value: f64) -> String {
    if !value.is_finite() {
        return "null".to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let negative = value.is_sign_negative();
    let abs = value.abs();
    // Rust's LowerExp uses the shortest round-tripping digit string, the same
    // digit sequence ECMAScript requires before its decimal/exponent layout
    // rules. Example: 1.5 -> "1.5e0", 123.0 -> "1.23e2".
    let exp_repr = format!("{abs:e}");
    let (mantissa, exp_part) = exp_repr.split_once('e').unwrap_or((exp_repr.as_str(), "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exp: i32 = exp_part.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = exp + 1;

    let mut out = if k <= n && n <= 21 {
        let mut s = digits;
        s.push_str(&"0".repeat((n - k) as usize));
        s
    } else if 0 < n && n <= 21 {
        let split = n as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{}", "0".repeat((-n) as usize), digits)
    } else {
        let e = n - 1;
        let sign = if e >= 0 { "+" } else { "-" };
        if k == 1 {
            format!("{}e{}{}", digits, sign, e.abs())
        } else {
            format!("{}.{}e{}{}", &digits[..1], &digits[1..], sign, e.abs())
        }
    };
    if negative {
        out.insert(0, '-');
    }
    out
}

// ── Primitive / string encoding ──────────────────────────────────────────

fn is_encodable_primitive(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

fn encode_primitive(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => format_json_number(n),
        Value::String(s) => encode_string_literal(s),
        _ => String::new(),
    }
}

fn encode_string_literal(value: &str) -> String {
    if is_safe_unquoted(value) {
        value.to_string()
    } else {
        format!("\"{}\"", escape_string(value))
    }
}

fn encode_key(key: &str) -> String {
    if is_valid_unquoted_key(key) {
        key.to_string()
    } else {
        format!("\"{}\"", escape_string(key))
    }
}

fn is_valid_unquoted_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
}

fn is_safe_unquoted(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if value.starts_with([' ', '\t']) || value.ends_with([' ', '\t']) {
        return false;
    }
    if matches!(value, "true" | "false" | "null") {
        return false;
    }
    if is_numeric_like(value) {
        return false;
    }
    if value.contains(':')
        || value.contains('"')
        || value.contains('\\')
        || value.chars().any(|c| matches!(c, '[' | ']' | '{' | '}'))
    {
        return false;
    }
    if value.chars().any(|c| (c as u32) <= 0x1F) {
        return false;
    }
    if value.contains(',') {
        return false;
    }
    if value.starts_with('-') || value.starts_with('#') {
        return false;
    }
    true
}

/// Mirrors TS `NUMERIC_LIKE_PATTERN = /^[+-]?\d+(?:\.\d+)?(?:e[+-]?\d+)?$/i`.
fn is_numeric_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let digits_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return false;
        }
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

fn escape_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) <= 0x1F => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

// ── Tabular classification ───────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FieldNode {
    name: String,
    children: Option<Vec<FieldNode>>,
}

fn classify_column(name: &str, values: &[&Value]) -> Option<FieldNode> {
    if values.iter().all(|v| is_encodable_primitive(v)) {
        return Some(FieldNode {
            name: name.to_string(),
            children: None,
        });
    }
    let objects: Option<Vec<&Map<String, Value>>> = values
        .iter()
        .map(|v| match v {
            Value::Object(obj) if !obj.is_empty() => Some(obj),
            _ => None,
        })
        .collect();
    let objects = objects?;
    let children = extract_tabular_fields(&objects)?;
    Some(FieldNode {
        name: name.to_string(),
        children: Some(children),
    })
}

/// `extractTabularFields`: returns field nodes when every row has the same
/// field names and each column is primitive or recursively uniform nested
/// objects. The first row's field order defines the column order.
fn extract_tabular_fields(rows: &[&Map<String, Value>]) -> Option<Vec<FieldNode>> {
    let first = rows.first()?;
    if first.is_empty() {
        return None;
    }
    let first_keys: Vec<&String> = first.keys().collect();
    for row in rows {
        if row.len() != first_keys.len() {
            return None;
        }
        for key in &first_keys {
            if !row.contains_key(key.as_str()) {
                return None;
            }
        }
    }
    let mut fields = Vec::with_capacity(first_keys.len());
    for key in &first_keys {
        let values: Vec<&Value> = rows.iter().map(|row| &row[key.as_str()]).collect();
        fields.push(classify_column(key.as_str(), &values)?);
    }
    Some(fields)
}

fn extract_keyed_tabular_fields(value: &Map<String, Value>) -> Option<Vec<FieldNode>> {
    let entry_values: Vec<&Value> = value.values().collect();
    if entry_values.len() < 2 {
        return None;
    }
    let objects: Option<Vec<&Map<String, Value>>> = entry_values
        .iter()
        .map(|v| match v {
            Value::Object(obj) if !obj.is_empty() => Some(obj),
            _ => None,
        })
        .collect();
    let objects = objects?;
    extract_tabular_fields(&objects)
}

fn collect_row_leaves(row: &Map<String, Value>, fields: &[FieldNode], leaves: &mut Vec<Value>) {
    for field in fields {
        let Some(value) = row.get(&field.name) else {
            continue;
        };
        if let Some(children) = &field.children {
            if let Value::Object(obj) = value {
                collect_row_leaves(obj, children, leaves);
            }
        } else {
            leaves.push(value.clone());
        }
    }
}

fn encode_and_join_primitives(values: &[Value]) -> String {
    values
        .iter()
        .map(encode_primitive)
        .collect::<Vec<_>>()
        .join(",")
}

fn collect_row_values(row: &Map<String, Value>, fields: &[FieldNode]) -> Vec<Value> {
    let mut leaves = Vec::new();
    collect_row_leaves(row, fields, &mut leaves);
    leaves
}

// ── Headers / lines ──────────────────────────────────────────────────────

fn format_field_segment(fields: &[FieldNode]) -> String {
    fields
        .iter()
        .map(|field| {
            let mut part = encode_key(&field.name);
            if let Some(children) = &field.children {
                part.push('{');
                part.push_str(&format_field_segment(children));
                part.push('}');
            }
            part
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn format_header(
    length: usize,
    key: Option<&str>,
    fields: Option<&[FieldNode]>,
    keyed: bool,
) -> String {
    let mut header = String::new();
    if let Some(key) = key {
        header.push_str(&encode_key(key));
    }
    header.push('[');
    header.push_str(&length.to_string());
    if keyed {
        header.push(':');
    }
    header.push(']');
    if let Some(fields) = fields {
        header.push('{');
        header.push_str(&format_field_segment(fields));
        header.push('}');
    }
    header.push(':');
    header
}

fn indented_line(depth: usize, content: &str) -> String {
    format!("{}{}", "  ".repeat(depth), content)
}

fn indented_list_item(depth: usize, content: &str) -> String {
    indented_line(depth, &format!("- {content}"))
}

// ── Encoders (mirror src/encode/encoders.ts) ─────────────────────────────

fn encode_object_lines(value: &Map<String, Value>, depth: usize, out: &mut Vec<String>) {
    for (key, val) in value {
        encode_key_value_pair_lines(key, val, depth, out);
    }
}

fn encode_key_value_pair_lines(key: &str, value: &Value, depth: usize, out: &mut Vec<String>) {
    let encoded_key = encode_key(key);
    match value {
        v if is_encodable_primitive(v) => {
            out.push(indented_line(
                depth,
                &format!("{encoded_key}: {}", encode_primitive(v)),
            ));
        }
        Value::Array(items) => encode_array_lines(Some(key), items, depth, out),
        Value::Object(obj) => {
            if let Some(fields) = extract_keyed_tabular_fields(obj) {
                encode_keyed_object_lines(Some(key), obj, &fields, depth, out);
                return;
            }
            out.push(indented_line(depth, &format!("{encoded_key}:")));
            if !obj.is_empty() {
                encode_object_lines(obj, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn encode_keyed_object_lines(
    key: Option<&str>,
    value: &Map<String, Value>,
    fields: &[FieldNode],
    depth: usize,
    out: &mut Vec<String>,
) {
    out.push(indented_line(
        depth,
        &format_header(value.len(), key, Some(fields), true),
    ));
    encode_keyed_entry_rows_lines(value, fields, depth + 1, out);
}

fn encode_keyed_entry_rows_lines(
    entries: &Map<String, Value>,
    fields: &[FieldNode],
    depth: usize,
    out: &mut Vec<String>,
) {
    for (entry_key, entry_value) in entries {
        let leaves = match entry_value {
            Value::Object(obj) => collect_row_values(obj, fields),
            _ => Vec::new(),
        };
        out.push(indented_line(
            depth,
            &format!(
                "{}: {}",
                encode_key(entry_key),
                encode_and_join_primitives(&leaves)
            ),
        ));
    }
}

fn encode_array_lines(key: Option<&str>, value: &[Value], depth: usize, out: &mut Vec<String>) {
    if value.is_empty() {
        out.push(indented_line(
            depth,
            &match key {
                Some(key) => format!("{}: []", encode_key(key)),
                None => "[]".to_string(),
            },
        ));
        return;
    }
    if value.iter().all(is_encodable_primitive) {
        out.push(indented_line(depth, &encode_inline_array_line(value, key)));
        return;
    }
    if value.iter().all(Value::is_array)
        && value.iter().all(|v| {
            v.as_array()
                .map(|arr| arr.iter().all(is_encodable_primitive))
                .unwrap_or(false)
        })
    {
        encode_array_of_arrays_as_list_items_lines(key, value, depth, out);
        return;
    }
    if value.iter().all(Value::is_object) {
        let rows: Vec<&Map<String, Value>> = value.iter().filter_map(Value::as_object).collect();
        if let Some(fields) = extract_tabular_fields(&rows) {
            encode_array_of_objects_as_tabular_lines(key, &rows, &fields, depth, out);
            return;
        }
        encode_mixed_array_as_list_items_lines(key, value, depth, out);
        return;
    }
    encode_mixed_array_as_list_items_lines(key, value, depth, out);
}

fn encode_array_of_arrays_as_list_items_lines(
    prefix: Option<&str>,
    values: &[Value],
    depth: usize,
    out: &mut Vec<String>,
) {
    out.push(indented_line(
        depth,
        &format_header(values.len(), prefix, None, false),
    ));
    for item in values {
        if let Some(arr) = item.as_array() {
            if arr.iter().all(is_encodable_primitive) {
                out.push(indented_list_item(
                    depth + 1,
                    &encode_inline_array_line(arr, None),
                ));
            }
        }
    }
}

fn encode_inline_array_line(values: &[Value], prefix: Option<&str>) -> String {
    let header = format_header(values.len(), prefix, None, false);
    let joined = encode_and_join_primitives(values);
    if values.is_empty() {
        header
    } else {
        format!("{header} {joined}")
    }
}

fn encode_array_of_objects_as_tabular_lines(
    prefix: Option<&str>,
    rows: &[&Map<String, Value>],
    fields: &[FieldNode],
    depth: usize,
    out: &mut Vec<String>,
) {
    out.push(indented_line(
        depth,
        &format_header(rows.len(), prefix, Some(fields), false),
    ));
    write_tabular_rows_lines(rows, fields, depth + 1, out);
}

fn write_tabular_rows_lines(
    rows: &[&Map<String, Value>],
    fields: &[FieldNode],
    depth: usize,
    out: &mut Vec<String>,
) {
    for row in rows {
        let leaves = collect_row_values(row, fields);
        out.push(indented_line(depth, &encode_and_join_primitives(&leaves)));
    }
}

fn encode_mixed_array_as_list_items_lines(
    prefix: Option<&str>,
    items: &[Value],
    depth: usize,
    out: &mut Vec<String>,
) {
    out.push(indented_line(
        depth,
        &format_header(items.len(), prefix, None, false),
    ));
    for item in items {
        encode_list_item_value_lines(item, depth + 1, out);
    }
}

fn encode_list_item_value_lines(value: &Value, depth: usize, out: &mut Vec<String>) {
    match value {
        v if is_encodable_primitive(v) => {
            out.push(indented_list_item(depth, &encode_primitive(v)));
        }
        Value::Array(items) => {
            if items.iter().all(is_encodable_primitive) {
                out.push(indented_list_item(
                    depth,
                    &encode_inline_array_line(items, None),
                ));
            } else {
                out.push(indented_list_item(
                    depth,
                    &format_header(items.len(), None, None, false),
                ));
                for item in items {
                    encode_list_item_value_lines(item, depth + 1, out);
                }
            }
        }
        Value::Object(obj) => encode_object_as_list_item_lines(obj, depth, out),
        _ => {}
    }
}

fn encode_object_as_list_item_lines(obj: &Map<String, Value>, depth: usize, out: &mut Vec<String>) {
    if obj.is_empty() {
        out.push(indented_line(depth, "-"));
        return;
    }
    let entries: Vec<(&String, &Value)> = obj.iter().collect();
    let (first_key, first_value) = entries[0];
    let rest_entries = &entries[1..];

    if let Value::Array(items) = first_value {
        if items.iter().all(Value::is_object) {
            let rows: Vec<&Map<String, Value>> =
                items.iter().filter_map(Value::as_object).collect();
            if let Some(fields) = extract_tabular_fields(&rows) {
                out.push(indented_list_item(
                    depth,
                    &format_header(items.len(), Some(first_key), Some(&fields), false),
                ));
                write_tabular_rows_lines(&rows, &fields, depth + 2, out);
                if !rest_entries.is_empty() {
                    let rest: Map<String, Value> = rest_entries
                        .iter()
                        .map(|(k, v)| ((*k).clone(), (*v).clone()))
                        .collect();
                    encode_object_lines(&rest, depth + 1, out);
                }
                return;
            }
        }
    }

    if let Value::Object(first_obj) = first_value {
        if let Some(fields) = extract_keyed_tabular_fields(first_obj) {
            out.push(indented_list_item(
                depth,
                &format_header(first_obj.len(), Some(first_key), Some(&fields), true),
            ));
            encode_keyed_entry_rows_lines(first_obj, &fields, depth + 2, out);
            if !rest_entries.is_empty() {
                let rest: Map<String, Value> = rest_entries
                    .iter()
                    .map(|(k, v)| ((*k).clone(), (*v).clone()))
                    .collect();
                encode_object_lines(&rest, depth + 1, out);
            }
            return;
        }
    }

    let encoded_key = encode_key(first_key);
    match first_value {
        v if is_encodable_primitive(v) => {
            out.push(indented_list_item(
                depth,
                &format!("{encoded_key}: {}", encode_primitive(v)),
            ));
        }
        Value::Array(items) => {
            if items.is_empty() {
                out.push(indented_list_item(depth, &format!("{encoded_key}: []")));
            } else if items.iter().all(is_encodable_primitive) {
                out.push(indented_list_item(
                    depth,
                    &format!("{encoded_key}{}", encode_inline_array_line(items, None)),
                ));
            } else {
                out.push(indented_list_item(
                    depth,
                    &format!(
                        "{encoded_key}{}",
                        format_header(items.len(), None, None, false)
                    ),
                ));
                for item in items {
                    encode_list_item_value_lines(item, depth + 2, out);
                }
            }
        }
        Value::Object(first_obj) => {
            out.push(indented_list_item(depth, &format!("{encoded_key}:")));
            if !first_obj.is_empty() {
                encode_object_lines(first_obj, depth + 2, out);
            }
        }
        _ => {}
    }

    if !rest_entries.is_empty() {
        let rest: Map<String, Value> = rest_entries
            .iter()
            .map(|(k, v)| ((*k).clone(), (*v).clone()))
            .collect();
        encode_object_lines(&rest, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tabular_array_matches_reference() {
        let payload = json!([{ "a": 1, "b": "x" }, { "a": 2, "b": "y" }]);
        assert_eq!(encode(&payload), "[2]{a,b}:\n  1,x\n  2,y");
    }

    #[test]
    fn nested_object_round_shape() {
        let payload = json!({
            "items": [{ "id": 1, "name": "foo" }, { "id": 2, "name": "bar" }],
            "total": 2
        });
        assert_eq!(
            encode(&payload),
            "items[2]{id,name}:\n  1,foo\n  2,bar\ntotal: 2"
        );
    }

    #[test]
    fn primitive_array_is_inline() {
        let payload = json!({ "alerts": ["frost", "wind"] });
        assert_eq!(encode(&payload), "alerts[2]: frost,wind");
    }

    #[test]
    fn empty_containers() {
        assert_eq!(encode(&json!({ "tags": [] })), "tags: []");
        assert_eq!(encode(&json!([])), "[]");
        assert_eq!(encode(&json!({ "a": {} })), "a:");
    }

    #[test]
    fn keyed_tabular_object() {
        let payload = json!({
            "environments": {
                "production": { "region": "eu-central-1", "replicas": 6, "debug": false },
                "staging": { "region": "eu-central-1", "replicas": 2, "debug": true }
            }
        });
        assert_eq!(
            encode(&payload),
            "environments[2:]{region,replicas,debug}:\n  production: eu-central-1,6,false\n  staging: eu-central-1,2,true"
        );
    }

    #[test]
    fn quoting_rules() {
        let payload = json!({
            "a": "true",
            "b": "007",
            "c": "has space ",
            "d": "with,comma",
            "e": "a:b",
            "f": "line\nbreak",
            "g": "x\"q",
            "good key": 1
        });
        let out = encode(&payload);
        assert!(out.contains("a: \"true\""), "{out}");
        assert!(out.contains("b: \"007\""), "{out}");
        assert!(out.contains("c: \"has space \""), "{out}");
        assert!(out.contains("d: \"with,comma\""), "{out}");
        assert!(out.contains("e: \"a:b\""), "{out}");
        assert!(out.contains("f: \"line\\nbreak\""), "{out}");
        assert!(out.contains("g: \"x\\\"q\""), "{out}");
        assert!(out.contains("\"good key\": 1"), "{out}");
    }

    #[test]
    fn number_formatting_matches_js_thresholds() {
        assert_eq!(format_js_number(1.0), "1");
        assert_eq!(format_js_number(1.5), "1.5");
        assert_eq!(format_js_number(1e21), "1e+21");
        assert_eq!(format_js_number(1e-7), "1e-7");
        assert_eq!(format_js_number(0.000001), "0.000001");
        assert_eq!(
            format_js_number(100000000000000000000.0),
            "100000000000000000000"
        );
        assert_eq!(format_js_number(-2.5), "-2.5");
        assert_eq!(format_js_number(0.0), "0");
        assert_eq!(format_js_number(-0.0), "0");
        assert_eq!(format_js_number(123456789.12345679), "123456789.12345679");
    }
}
