// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Token-Oriented Object Notation (TOON) encoder, matching
//! `@toon-format/toon@4.4.0` defaults (`indentSize: 2`, comma delimiter).
//!
//! Ported from the JavaScript reference encoder (spec v4.1) so
//! `output_format: "toon"` responses round-trip through `@toon-format/toon`'s
//! `decode()` to the identical JSON payload. Only the default delimiter and
//! indentation are exposed: the TS tools call `encode(payload)` without custom
//! options (see `src/tools/_common/output-format.ts`).

use std::fmt::Write as _;

use serde_json::{Map, Value};

/// Encode a JSON value into a TOON string.
pub fn encode(input: &Value) -> String {
    let mut out = String::with_capacity(256);
    encode_into(input, &mut out);
    out
}

/// Append TOON encoding of `input` into `out` (clearing any prior contents).
/// Streaming into one caller-owned buffer avoids per-line `String` allocations
/// and intermediate primitive vectors.
pub(crate) fn encode_into(input: &Value, out: &mut String) {
    out.clear();
    match input {
        // TS encodeJsonValue special-cases a BOM-prefixed root string by
        // quoting it, because the BOM is otherwise a legal unquoted token.
        Value::String(s) if s.starts_with('\u{FEFF}') => {
            out.push('"');
            escape_string_into(s, out);
            out.push('"');
        }
        v if is_encodable_primitive(v) => {
            push_primitive(out, input);
        }
        Value::Array(items) => encode_array_lines(None, items, 0, out),
        Value::Object(obj) => {
            if let Some(fields) = extract_keyed_tabular_fields(obj) {
                encode_keyed_object_lines(None, obj, &fields, 0, out);
            } else {
                encode_object_lines(obj, 0, out);
            }
        }
        // Unreachable: null/bool/number/string are primitives handled above.
        _ => {}
    }
}

/// JS `String(number)` for a JSON number (what `encodePrimitive` emits).
pub fn format_json_number(number: &serde_json::Number) -> String {
    let mut out = String::with_capacity(32);
    push_json_number(&mut out, number);
    out
}

/// Format an `f64` exactly like ECMAScript `Number.prototype.toString()`
/// (finite values only; non-finite JSON numbers cannot exist).
pub fn format_js_number(value: f64) -> String {
    let mut out = String::with_capacity(32);
    push_js_number(&mut out, value);
    out
}

// ── Primitive / string encoding ──────────────────────────────────────────

fn is_encodable_primitive(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

fn push_primitive(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => push_json_number(out, n),
        Value::String(s) => push_string_literal(out, s),
        _ => {}
    }
}

fn push_json_number(out: &mut String, number: &serde_json::Number) {
    if number.is_i64() {
        let _ = write!(out, "{}", number.as_i64().unwrap_or(0));
        return;
    }
    if number.is_u64() {
        let _ = write!(out, "{}", number.as_u64().unwrap_or(0));
        return;
    }
    push_js_number(out, number.as_f64().unwrap_or(0.0));
}

/// Small stack-allocated formatting sink so number layout never allocates on
/// the heap per value.
struct StackBuf {
    buf: [u8; 64],
    len: usize,
}

impl std::fmt::Write for StackBuf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() > self.buf.len() {
            return Err(std::fmt::Error);
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

fn push_js_number(out: &mut String, value: f64) {
    if !value.is_finite() {
        out.push_str("null");
        return;
    }
    if value == 0.0 {
        out.push('0');
        return;
    }
    let negative = value.is_sign_negative();
    let abs = value.abs();
    // Rust's LowerExp uses the shortest round-tripping digit string, the same
    // digit sequence ECMAScript requires before its decimal/exponent layout
    // rules. Example: 1.5 -> "1.5e0", 123.0 -> "1.23e2".
    let mut exp_buf = StackBuf {
        buf: [0; 64],
        len: 0,
    };
    if write!(&mut exp_buf, "{abs:e}").is_err() {
        out.push_str("null");
        return;
    }
    let exp_repr = match std::str::from_utf8(&exp_buf.buf[..exp_buf.len]) {
        Ok(s) => s,
        Err(_) => return,
    };
    let (mantissa, exp_part) = exp_repr.split_once('e').unwrap_or((exp_repr, "0"));
    let mut digits_buf = [0u8; 32];
    let mut k = 0usize;
    for b in mantissa.bytes() {
        if b != b'.' && k < digits_buf.len() {
            digits_buf[k] = b;
            k += 1;
        }
    }
    let exp: i32 = exp_part.parse().unwrap_or(0);
    let k_i32 = k as i32;
    let n = exp + 1;

    if negative {
        out.push('-');
    }
    const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    let digits = &digits_buf[..k];
    // Digits are ASCII '0'..'9' produced by LowerExp.
    let push_digits = |out: &mut String, slice: &[u8]| {
        if let Ok(s) = std::str::from_utf8(slice) {
            out.push_str(s);
        }
    };

    if k_i32 <= n && n <= 21 {
        push_digits(out, digits);
        out.push_str(&ZEROS[..(n - k_i32) as usize]);
    } else if 0 < n && n <= 21 {
        let split = n as usize;
        push_digits(out, &digits[..split]);
        out.push('.');
        push_digits(out, &digits[split..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.push_str(&ZEROS[..(-n) as usize]);
        push_digits(out, digits);
    } else {
        let e = n - 1;
        if k == 1 {
            push_digits(out, digits);
        } else {
            push_digits(out, &digits[..1]);
            out.push('.');
            push_digits(out, &digits[1..]);
        }
        out.push('e');
        if e >= 0 {
            out.push('+');
        } else {
            out.push('-');
        }
        let _ = write!(out, "{}", e.abs());
    }
}

fn push_string_literal(out: &mut String, value: &str) {
    if is_safe_unquoted(value) {
        out.push_str(value);
    } else {
        out.push('"');
        escape_string_into(value, out);
        out.push('"');
    }
}

fn push_key(out: &mut String, key: &str) {
    if is_valid_unquoted_key(key) {
        out.push_str(key);
    } else {
        out.push('"');
        escape_string_into(key, out);
        out.push('"');
    }
}

fn is_valid_unquoted_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.')
}

fn is_safe_unquoted(value: &str) -> bool {
    let bytes = value.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first == b' ' || first == b'\t' || first == b'-' || first == b'#' {
        return false;
    }
    let last = bytes[bytes.len() - 1];
    if last == b' ' || last == b'\t' {
        return false;
    }
    if matches!(value, "true" | "false" | "null") {
        return false;
    }
    if is_numeric_like(value) {
        return false;
    }
    // ASCII punctuation and C0 control bytes never appear inside UTF-8
    // multi-byte sequences, so a single byte pass is exact and branch-light.
    for &b in bytes {
        if matches!(b, b':' | b'"' | b'\\' | b'[' | b']' | b'{' | b'}' | b',') || b <= 0x1F {
            return false;
        }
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

fn escape_string_into(value: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = value.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' || b == b'"' || b < 0x20 {
            if start < i {
                out.push_str(&value[start..i]);
            }
            match b {
                b'\\' => out.push_str("\\\\"),
                b'"' => out.push_str("\\\""),
                b'\n' => out.push_str("\\n"),
                b'\r' => out.push_str("\\r"),
                b'\t' => out.push_str("\\t"),
                _ => {
                    out.push_str("\\u00");
                    out.push(HEX[(b >> 4) as usize] as char);
                    out.push(HEX[(b & 0x0F) as usize] as char);
                }
            }
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        out.push_str(&value[start..]);
    }
}

// ── Tabular classification ───────────────────────────────────────────────

#[derive(Debug, Clone)]
struct FieldNode<'a> {
    name: &'a str,
    children: Option<Vec<FieldNode<'a>>>,
}

fn classify_column<'a>(name: &'a str, rows: &[&'a Map<String, Value>]) -> Option<FieldNode<'a>> {
    if rows.iter().all(|row| is_encodable_primitive(&row[name])) {
        return Some(FieldNode {
            name,
            children: None,
        });
    }
    let mut objects: Vec<&'a Map<String, Value>> = Vec::with_capacity(rows.len());
    for row in rows {
        match &row[name] {
            Value::Object(obj) if !obj.is_empty() => objects.push(obj),
            _ => return None,
        }
    }
    let children = extract_tabular_fields(&objects)?;
    Some(FieldNode {
        name,
        children: Some(children),
    })
}

/// `extractTabularFields`: returns field nodes when every row has the same
/// field names and each column is primitive or recursively uniform nested
/// objects. The first row's field order defines the column order.
fn extract_tabular_fields<'a>(rows: &[&'a Map<String, Value>]) -> Option<Vec<FieldNode<'a>>> {
    let first: &'a Map<String, Value> = *rows.first()?;
    if first.is_empty() {
        return None;
    }
    for row in rows {
        if row.len() != first.len() {
            return None;
        }
        for key in first.keys() {
            if !row.contains_key(key.as_str()) {
                return None;
            }
        }
    }
    let mut fields = Vec::with_capacity(first.len());
    for key in first.keys() {
        fields.push(classify_column(key.as_str(), rows)?);
    }
    Some(fields)
}

fn extract_keyed_tabular_fields(value: &Map<String, Value>) -> Option<Vec<FieldNode<'_>>> {
    if value.len() < 2 {
        return None;
    }
    let mut objects: Vec<&Map<String, Value>> = Vec::with_capacity(value.len());
    for v in value.values() {
        match v {
            Value::Object(obj) if !obj.is_empty() => objects.push(obj),
            _ => return None,
        }
    }
    extract_tabular_fields(&objects)
}

// ── Headers / lines ──────────────────────────────────────────────────────

fn line_start(out: &mut String, depth: usize) {
    if !out.is_empty() {
        out.push('\n');
    }
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_field_segment(out: &mut String, fields: &[FieldNode<'_>]) {
    for (i, field) in fields.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_key(out, field.name);
        if let Some(children) = &field.children {
            out.push('{');
            write_field_segment(out, children);
            out.push('}');
        }
    }
}

fn write_header(
    out: &mut String,
    length: usize,
    key: Option<&str>,
    fields: Option<&[FieldNode<'_>]>,
    keyed: bool,
) {
    if let Some(key) = key {
        push_key(out, key);
    }
    out.push('[');
    let _ = write!(out, "{length}");
    if keyed {
        out.push(':');
    }
    out.push(']');
    if let Some(fields) = fields {
        out.push('{');
        write_field_segment(out, fields);
        out.push('}');
    }
    out.push(':');
}

fn write_joined_primitives(out: &mut String, values: &[Value]) {
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_primitive(out, value);
    }
}

fn write_inline_array_line(out: &mut String, values: &[Value], prefix: Option<&str>) {
    write_header(out, values.len(), prefix, None, false);
    if !values.is_empty() {
        out.push(' ');
        write_joined_primitives(out, values);
    }
}

/// Writes primitive leaves directly, emitting commas strictly between emitted
/// values (matching `collect_row_leaves` + `join(",")`).
fn write_row_leaves(
    out: &mut String,
    row: &Map<String, Value>,
    fields: &[FieldNode<'_>],
    wrote_any: &mut bool,
) {
    for field in fields {
        let Some(value) = row.get(field.name) else {
            continue;
        };
        if let Some(children) = &field.children {
            if let Value::Object(obj) = value {
                write_row_leaves(out, obj, children, wrote_any);
            }
        } else {
            if *wrote_any {
                out.push(',');
            }
            *wrote_any = true;
            push_primitive(out, value);
        }
    }
}

// ── Encoders (mirror src/encode/encoders.ts) ─────────────────────────────

fn encode_object_lines(value: &Map<String, Value>, depth: usize, out: &mut String) {
    for (key, val) in value {
        encode_key_value_pair_lines(key, val, depth, out);
    }
}

fn encode_key_value_pair_lines(key: &str, value: &Value, depth: usize, out: &mut String) {
    match value {
        v if is_encodable_primitive(v) => {
            line_start(out, depth);
            push_key(out, key);
            out.push_str(": ");
            push_primitive(out, v);
        }
        Value::Array(items) => encode_array_lines(Some(key), items, depth, out),
        Value::Object(obj) => {
            if let Some(fields) = extract_keyed_tabular_fields(obj) {
                encode_keyed_object_lines(Some(key), obj, &fields, depth, out);
                return;
            }
            line_start(out, depth);
            push_key(out, key);
            out.push(':');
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
    fields: &[FieldNode<'_>],
    depth: usize,
    out: &mut String,
) {
    line_start(out, depth);
    write_header(out, value.len(), key, Some(fields), true);
    encode_keyed_entry_rows_lines(value, fields, depth + 1, out);
}

fn encode_keyed_entry_rows_lines(
    entries: &Map<String, Value>,
    fields: &[FieldNode<'_>],
    depth: usize,
    out: &mut String,
) {
    for (entry_key, entry_value) in entries {
        line_start(out, depth);
        push_key(out, entry_key);
        out.push_str(": ");
        if let Value::Object(obj) = entry_value {
            let mut wrote_any = false;
            write_row_leaves(out, obj, fields, &mut wrote_any);
        }
    }
}

fn encode_array_lines(key: Option<&str>, value: &[Value], depth: usize, out: &mut String) {
    if value.is_empty() {
        line_start(out, depth);
        match key {
            Some(key) => {
                push_key(out, key);
                out.push_str(": []");
            }
            None => out.push_str("[]"),
        }
        return;
    }
    if value.iter().all(is_encodable_primitive) {
        line_start(out, depth);
        write_inline_array_line(out, value, key);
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
    out: &mut String,
) {
    line_start(out, depth);
    write_header(out, values.len(), prefix, None, false);
    for item in values {
        if let Some(arr) = item.as_array() {
            if arr.iter().all(is_encodable_primitive) {
                line_start(out, depth + 1);
                out.push_str("- ");
                write_inline_array_line(out, arr, None);
            }
        }
    }
}

fn encode_array_of_objects_as_tabular_lines(
    prefix: Option<&str>,
    rows: &[&Map<String, Value>],
    fields: &[FieldNode<'_>],
    depth: usize,
    out: &mut String,
) {
    line_start(out, depth);
    write_header(out, rows.len(), prefix, Some(fields), false);
    write_tabular_rows_lines(rows, fields, depth + 1, out);
}

fn write_tabular_rows_lines(
    rows: &[&Map<String, Value>],
    fields: &[FieldNode<'_>],
    depth: usize,
    out: &mut String,
) {
    for row in rows {
        line_start(out, depth);
        let mut wrote_any = false;
        write_row_leaves(out, row, fields, &mut wrote_any);
    }
}

fn encode_mixed_array_as_list_items_lines(
    prefix: Option<&str>,
    items: &[Value],
    depth: usize,
    out: &mut String,
) {
    line_start(out, depth);
    write_header(out, items.len(), prefix, None, false);
    for item in items {
        encode_list_item_value_lines(item, depth + 1, out);
    }
}

fn encode_list_item_value_lines(value: &Value, depth: usize, out: &mut String) {
    match value {
        v if is_encodable_primitive(v) => {
            line_start(out, depth);
            out.push_str("- ");
            push_primitive(out, v);
        }
        Value::Array(items) => {
            if items.iter().all(is_encodable_primitive) {
                line_start(out, depth);
                out.push_str("- ");
                write_inline_array_line(out, items, None);
            } else {
                line_start(out, depth);
                out.push_str("- ");
                write_header(out, items.len(), None, None, false);
                for item in items {
                    encode_list_item_value_lines(item, depth + 1, out);
                }
            }
        }
        Value::Object(obj) => encode_object_as_list_item_lines(obj, depth, out),
        _ => {}
    }
}

fn encode_rest_entries<'a, I: Iterator<Item = (&'a String, &'a Value)>>(
    rest: I,
    depth: usize,
    out: &mut String,
) {
    for (key, val) in rest {
        encode_key_value_pair_lines(key, val, depth, out);
    }
}

fn encode_object_as_list_item_lines(obj: &Map<String, Value>, depth: usize, out: &mut String) {
    if obj.is_empty() {
        line_start(out, depth);
        out.push('-');
        return;
    }
    let mut entries = obj.iter();
    let Some((first_key, first_value)) = entries.next() else {
        return;
    };
    let has_rest = entries.len() > 0;

    if let Value::Array(items) = first_value {
        if items.iter().all(Value::is_object) {
            let rows: Vec<&Map<String, Value>> =
                items.iter().filter_map(Value::as_object).collect();
            if let Some(fields) = extract_tabular_fields(&rows) {
                line_start(out, depth);
                out.push_str("- ");
                write_header(out, items.len(), Some(first_key), Some(&fields), false);
                write_tabular_rows_lines(&rows, &fields, depth + 2, out);
                if has_rest {
                    encode_rest_entries(obj.iter().skip(1), depth + 1, out);
                }
                return;
            }
        }
    }

    if let Value::Object(first_obj) = first_value {
        if let Some(fields) = extract_keyed_tabular_fields(first_obj) {
            line_start(out, depth);
            out.push_str("- ");
            write_header(out, first_obj.len(), Some(first_key), Some(&fields), true);
            encode_keyed_entry_rows_lines(first_obj, &fields, depth + 2, out);
            if has_rest {
                encode_rest_entries(obj.iter().skip(1), depth + 1, out);
            }
            return;
        }
    }

    match first_value {
        v if is_encodable_primitive(v) => {
            line_start(out, depth);
            out.push_str("- ");
            push_key(out, first_key);
            out.push_str(": ");
            push_primitive(out, v);
        }
        Value::Array(items) => {
            line_start(out, depth);
            out.push_str("- ");
            push_key(out, first_key);
            if items.is_empty() {
                out.push_str(": []");
            } else if items.iter().all(is_encodable_primitive) {
                // No colon before the inline array header, matching TS.
                write_inline_array_line(out, items, None);
            } else {
                write_header(out, items.len(), None, None, false);
                for item in items {
                    encode_list_item_value_lines(item, depth + 2, out);
                }
            }
        }
        Value::Object(first_obj) => {
            line_start(out, depth);
            out.push_str("- ");
            push_key(out, first_key);
            out.push(':');
            if !first_obj.is_empty() {
                encode_object_lines(first_obj, depth + 2, out);
            }
        }
        _ => {}
    }

    if has_rest {
        encode_rest_entries(obj.iter().skip(1), depth + 1, out);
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

#[cfg(test)]
mod extra_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn list_item_no_colon_inline_array_matches_ts_quirk() {
        let payload = json!([{ "tags": ["a", "b"], "k": 1 }]);
        assert_eq!(encode(&payload), "[1]:\n  - tags[2]: a,b\n    k: 1");
    }

    #[test]
    fn empty_nested_array_in_list_item_uses_inline_empty_header_quirk() {
        // `encode_list_item_value_lines` on an empty array checks
        // `all(is_encodable_primitive)` (true on empty) before empty-header
        // special-casing, matching the reference encoder.
        let payload = json!({ "arr": [[1, [2]], []] });
        let out = encode(&payload);
        assert!(out.starts_with("arr[2]:"), "{out}");
        assert!(out.contains("- [0]:"), "{out}");
    }

    #[test]
    fn nested_tabular_fields_borrowed_and_written() {
        let payload = json!([
            { "meta": { "a": 1, "b": "x" }, "id": 10 },
            { "meta": { "a": 2, "b": "y" }, "id": 20 }
        ]);
        assert_eq!(encode(&payload), "[2]{meta{a,b},id}:\n  1,x,10\n  2,y,20");
    }

    #[test]
    fn control_chars_and_unicode_escape_exact() {
        let mut s = String::new();
        for c in 0u32..0x20 {
            s.push(char::from_u32(c).unwrap());
        }
        s.push_str("ü✓\"\\");
        let payload = json!({ "v": s });
        let out = encode(&payload);
        assert!(out.contains("\\u0000\\u0001"), "{out}");
        assert!(out.contains("\\n"), "{out}");
        assert!(out.contains("\\u001f"), "{out}");
        assert!(out.ends_with(r#"ü✓\"\\""#), "{out}");
    }
}
