// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared helpers for the navigation tool family: argument validation,
//! TS-compatible JSON payload shaping, freshness/confidence enrichment,
//! token estimation, git subprocess execution and hashing.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use trace_core::{FileRow, Result, TraceError};

// ── Arithmetic helpers ──────────────────────────────────────────────────────

pub fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// JSON number matching JS `JSON.stringify`: whole floats serialize without a
/// fractional part (`1` not `1.0`).
pub fn num(v: f64) -> Value {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

pub fn clamp01(v: f64, ceiling: f64) -> f64 {
    if ceiling <= 0.0 {
        return 0.0;
    }
    (v / ceiling).min(1.0)
}

/// JS `string.length` (UTF-16 code-unit count). ASCII short-circuits in O(1).
pub fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

/// `Math.ceil((units / 4) * 1.15)` for a known UTF-16 unit count.
pub fn tokens_for_units(units: usize) -> i64 {
    ((units as f64 / 4.0) * 1.15).ceil() as i64
}

/// `Math.ceil((text.length / 4) * 1.15)` using JS UTF-16 length semantics.
pub fn estimate_tokens(text: &str) -> i64 {
    tokens_for_units(utf16_len(text))
}

// ── Calibrated BPE-style token estimator (mirrors TS token-counter.ts) ────

/// Measured per-character token count for words of length L (leading space
/// absorbed). Index 0..24; tail beyond 24.
const CAL_WORD_C: [f64; 25] = [
    0.0, 1.0, 1.007, 1.262, 1.262, 1.262, 1.262, 1.262, 1.278, 1.366, 1.447, 1.718, 1.982, 2.148,
    2.425, 3.009, 3.122, 3.531, 3.531, 3.667, 3.725, 3.725, 4.306, 4.306, 4.625,
];
const CAL_WORD_TAIL: f64 = 0.188;

/// Measured token count for punctuation runs of length L (index 0..20).
const CAL_PUNCT_C: [f64; 21] = [
    0.0, 1.0, 1.155, 1.543, 1.88, 2.208, 2.656, 3.111, 3.111, 5.0, 5.0, 5.0, 5.0, 7.0, 7.0, 7.0,
    7.0, 9.0, 10.0, 10.0, 12.0,
];
const CAL_PUNCT_TAIL: f64 = 0.875;
const CAL_CONSERVATIVE_MARGIN: f64 = 1.08;

fn cal_lookup_curve(curve: &[f64], tail: f64, len: usize) -> f64 {
    if len == 0 {
        return 0.0;
    }
    if len < curve.len() {
        curve[len]
    } else {
        curve[curve.len() - 1] + (len - (curve.len() - 1)) as f64 * tail
    }
}

fn cal_is_digit(c: u16) -> bool {
    (48..=57).contains(&c)
}
fn cal_is_hex(c: u16) -> bool {
    cal_is_digit(c) || (65..=70).contains(&c) || (97..=102).contains(&c)
}
fn cal_is_ascii_letter(c: u16) -> bool {
    (65..=90).contains(&c) || (97..=122).contains(&c)
}
fn cal_is_latin_accent(c: u16) -> bool {
    ((0x00c0..=0x024f).contains(&c) && c != 0x00d7 && c != 0x00f7) || (0x1e00..=0x1eff).contains(&c)
}
fn cal_is_word(c: u16) -> bool {
    cal_is_ascii_letter(c) || cal_is_latin_accent(c)
}
fn cal_is_punct(c: u16) -> bool {
    (33..=47).contains(&c)
        || (58..=64).contains(&c)
        || (91..=96).contains(&c)
        || (123..=126).contains(&c)
}

fn raw_physical_tokens(text: &str, conservative: bool) -> f64 {
    let units: Vec<u16> = text.encode_utf16().collect();
    let n = units.len();
    let w_digit = if conservative { 1.05 } else { 0.95 };
    let w_newline = if conservative { 0.75 } else { 0.55 };
    let w_space_run = if conservative { 0.14 } else { 0.1 };
    let w_accent = if conservative { 0.7 } else { 0.5 };
    let w_han = if conservative { 1.1 } else { 0.89 };
    let w_kana = if conservative { 1.25 } else { 1.05 };
    let w_hangul = if conservative { 1.25 } else { 1.0 };
    let w_cyrillic = if conservative { 0.5 } else { 0.43 };
    let w_arabic = if conservative { 0.82 } else { 0.63 };
    let w_other = if conservative { 1.0 } else { 0.75 };
    let w_comb = if conservative { 0.6 } else { 0.35 };
    let w_astral = if conservative { 2.95 } else { 2.45 };
    let w_symbmp = if conservative { 1.5 } else { 1.2 };
    let w_hash = if conservative { 1.05 } else { 1.0 };

    let mut sum = 0.0_f64;
    let mut i = 0usize;
    while i < n {
        let c = units[i];
        if c < 128 {
            // Hash-like hex run (sha, digest).
            if cal_is_hex(c) {
                let mut j = i;
                let mut has_digit = false;
                while j < n && cal_is_hex(units[j]) {
                    if cal_is_digit(units[j]) {
                        has_digit = true;
                    }
                    j += 1;
                }
                if j - i >= 16 && has_digit {
                    sum += ((j - i) as f64 / 1.85) * w_hash;
                    i = j;
                    continue;
                }
            }
            // Mixed alphanumeric run (base64, opaque ids).
            if cal_is_ascii_letter(c) || cal_is_digit(c) {
                let mut j = i;
                let mut has_letter = false;
                let mut has_digit = false;
                while j < n && (cal_is_ascii_letter(units[j]) || cal_is_digit(units[j])) {
                    if cal_is_ascii_letter(units[j]) {
                        has_letter = true;
                    } else {
                        has_digit = true;
                    }
                    j += 1;
                }
                if j - i >= 24 && has_letter && has_digit {
                    sum += ((j - i) as f64 / 1.55) * w_hash;
                    i = j;
                    continue;
                }
            }
            // Word: ASCII letters and Latin accents as one word.
            if cal_is_word(c) {
                let start = i;
                let mut accents = 0usize;
                while i < n && cal_is_word(units[i]) {
                    if units[i] >= 128 {
                        accents += 1;
                    }
                    i += 1;
                }
                sum += cal_lookup_curve(&CAL_WORD_C, CAL_WORD_TAIL, i - start)
                    + accents as f64 * w_accent;
                continue;
            }
            // Digit run: ~1 token per 3 digits.
            if cal_is_digit(c) {
                let start = i;
                while i < n && cal_is_digit(units[i]) {
                    i += 1;
                }
                sum += ((i - start).div_ceil(3) as f64) * w_digit;
                continue;
            }
            // Spaces.
            if c == 32 {
                let start = i;
                while i < n && units[i] == 32 {
                    i += 1;
                }
                let run = i - start;
                let next_c = if i < n { units[i] as i32 } else { -1 };
                if next_c == 10 || next_c == 13 || next_c == -1 {
                    sum += (run.saturating_sub(4) as f64) * 0.08;
                } else if run == 1
                    && (cal_is_punct(next_c as u16)
                        || cal_is_word(next_c as u16)
                        || cal_is_digit(next_c as u16))
                {
                    continue;
                } else if run == 1 {
                    sum += 0.2;
                } else {
                    sum += run as f64 * w_space_run;
                }
                continue;
            }
            if c == 10 {
                sum += w_newline;
                i += 1;
                continue;
            }
            if c == 13 {
                let step = if i + 1 < n && units[i + 1] == 10 {
                    2
                } else {
                    1
                };
                i += step;
                sum += w_newline;
                continue;
            }
            if cal_is_punct(c) {
                let start = i;
                while i < n && cal_is_punct(units[i]) {
                    i += 1;
                }
                let len = i - start;
                if len == 1 && i < n && cal_is_word(units[i]) {
                    continue;
                }
                let mut all_same = true;
                for &unit in &units[start + 1..i] {
                    if unit != c {
                        all_same = false;
                        break;
                    }
                }
                if all_same && len >= 4 {
                    let is_ascii_p = c < 128;
                    let per_token = if c == 45 || c == 61 {
                        40usize
                    } else if is_ascii_p && c == 124 {
                        4usize
                    } else {
                        8usize
                    };
                    sum += (len.div_ceil(per_token).max(1)) as f64;
                } else {
                    sum += cal_lookup_curve(&CAL_PUNCT_C, CAL_PUNCT_TAIL, len);
                }
                continue;
            }
            sum += if conservative { 0.6 } else { 0.4 };
            i += 1;
            continue;
        }

        // ── Non-ASCII ──
        if cal_is_latin_accent(c) {
            let mut len = 0usize;
            let mut accents = 0usize;
            while i < n && cal_is_word(units[i]) {
                if units[i] >= 128 {
                    accents += 1;
                }
                len += 1;
                i += 1;
            }
            sum += cal_lookup_curve(&CAL_WORD_C, CAL_WORD_TAIL, len) + accents as f64 * w_accent;
            continue;
        }
        i += 1;
        // Astral code point (surrogate pair).
        if (0xd800..=0xdbff).contains(&c) && i < n {
            let low = units[i];
            if (0xdc00..=0xdfff).contains(&low) {
                i += 1;
                let cp = (u32::from(c) - 0xd800) * 0x400 + (u32::from(low) - 0xdc00) + 0x10000;
                if (0x20000..=0x3134f).contains(&cp) {
                    sum += w_han;
                } else {
                    sum += w_astral;
                }
                continue;
            }
        }
        if (0x4e00..=0x9fff).contains(&c)
            || (0x3400..=0x4dbf).contains(&c)
            || (0xf900..=0xfaff).contains(&c)
        {
            sum += w_han;
        } else if (0x3040..=0x30ff).contains(&c) || (0x31f0..=0x31ff).contains(&c) {
            sum += w_kana;
        } else if (0xac00..=0xd7a3).contains(&c)
            || (0x1100..=0x11ff).contains(&c)
            || (0x3130..=0x318f).contains(&c)
        {
            sum += w_hangul;
        } else if (0x0400..=0x04ff).contains(&c) {
            sum += w_cyrillic;
        } else if (0x0600..=0x06ff).contains(&c) {
            sum += w_arabic;
        } else if (0x0300..=0x036f).contains(&c)
            || (0x1ab0..=0x1aff).contains(&c)
            || (0x20d0..=0x20ff).contains(&c)
            || (0xfe20..=0xfe2f).contains(&c)
        {
            sum += w_comb;
        } else if (0x2000..=0x2bff).contains(&c) || c == 0xfe0f || (0x3000..=0x303f).contains(&c) {
            let mut j = i;
            let mut cnt = 1usize;
            while j < n && units[j] == c {
                j += 1;
                cnt += 1;
            }
            sum += if cnt >= 8 {
                (cnt.div_ceil(8) as f64) * 1.5
            } else {
                w_symbmp * cnt as f64
            };
            i = j;
        } else {
            sum += w_other;
        }
    }
    sum
}

/// Calibrated conservative BPE-style estimator matching TS
/// `estimateTokensCalibrated(text, 'conservative')`. Used for pack budget
/// fitting and the persisted `estimatedTokens`.
pub fn estimate_tokens_calibrated_conservative(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    let raw = raw_physical_tokens(text, true);
    (raw * CAL_CONSERVATIVE_MARGIN).ceil() as i64
}

/// Calibrated accurate (mean) estimate matching TS
/// `estimateTokensCalibrated(text, 'accurate')`.
pub fn estimate_tokens_calibrated_accurate(text: &str) -> i64 {
    if text.is_empty() {
        return 0;
    }
    let raw = raw_physical_tokens(text, false);
    raw.ceil() as i64
}

/// True for synthetic whole-file module wrappers emitted by the indexer
/// (`__module__*` for Vue/Astro and `<module>` for Python module-level code).
pub fn is_synthetic_module_wrapper(name: &str) -> bool {
    name.starts_with("__module__") || name == "<module>"
}

/// True when the user's query explicitly asks for synthetic module wrappers.
pub fn query_wants_module_wrappers(query: &str) -> bool {
    query.contains("__module__") || query.contains("<module>")
}

/// True when `text` has more than `max_len` characters. Since UTF-8 bytes are
/// always >= characters, short byte strings skip the scalar scan entirely.
pub fn exceeds_char_limit(text: &str, max_len: usize) -> bool {
    text.len() > max_len && text.chars().count() > max_len
}

// ── Argument helpers ────────────────────────────────────────────────────────

pub fn require_object(args: &Value) -> Result<&Map<String, Value>> {
    match args {
        Value::Object(map) => Ok(map),
        _ => Err(TraceError::InvalidInput(
            "tool arguments must be a JSON object".into(),
        )),
    }
}

pub fn require_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(Value::Null) | None => Err(TraceError::InvalidInput(format!(
            "missing required argument: {key}"
        ))),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

/// Required string with `min(1)` semantics (empty rejected).
pub fn require_nonempty_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    let s = require_str(args, key)?;
    if s.is_empty() {
        return Err(TraceError::InvalidInput(format!("{key} must not be empty")));
    }
    Ok(s)
}

/// Optional string; empty string is coerced to `None` (TS `optionalNonEmptyString`).
pub fn optional_nonempty_str(
    args: &Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(Value::String(s)) => {
            if exceeds_char_limit(s, max_len) {
                return Err(TraceError::InvalidInput(format!(
                    "{key} must be at most {max_len} characters"
                )));
            }
            Ok(Some(s.clone()))
        }
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

/// Raw optional string (empty preserved, like plain `z.string().max(n).optional()`).
pub fn optional_str_raw(
    args: &Map<String, Value>,
    key: &str,
    max_len: usize,
) -> Result<Option<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if exceeds_char_limit(s, max_len) {
                return Err(TraceError::InvalidInput(format!(
                    "{key} must be at most {max_len} characters"
                )));
            }
            Ok(Some(s.clone()))
        }
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a string"))),
    }
}

pub fn optional_bool(args: &Map<String, Value>, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(TraceError::InvalidInput(format!("{key} must be a boolean"))),
    }
}

pub fn optional_int(
    args: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
) -> Result<Option<i64>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            let Some(v) = n.as_i64() else {
                return Err(TraceError::InvalidInput(format!(
                    "{key} must be an integer"
                )));
            };
            if v < min || v > max {
                return Err(TraceError::InvalidInput(format!(
                    "{key} must be between {min} and {max}"
                )));
            }
            Ok(Some(v))
        }
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an integer"
        ))),
    }
}

pub fn optional_string_array(
    args: &Map<String, Value>,
    key: &str,
    max_items: usize,
    max_item_len: usize,
) -> Result<Option<Vec<String>>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            if items.len() > max_items {
                return Err(TraceError::InvalidInput(format!(
                    "{key} must contain at most {max_items} items"
                )));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(s) => {
                        if exceeds_char_limit(s, max_item_len) {
                            return Err(TraceError::InvalidInput(format!(
                                "{key} elements must be at most {max_item_len} characters"
                            )));
                        }
                        out.push(s.clone());
                    }
                    _ => {
                        return Err(TraceError::InvalidInput(format!(
                            "{key} elements must be strings"
                        )))
                    }
                }
            }
            Ok(Some(out))
        }
        Some(_) => Err(TraceError::InvalidInput(format!(
            "{key} must be an array of strings"
        ))),
    }
}

// ── JSON shaping ────────────────────────────────────────────────────────────

/// Recursively drop `null` object fields (mirrors the TS `j()` JSON.stringify
/// replacer that omits null/undefined object properties).
pub fn strip_nulls(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter_map(|(k, v)| {
                    if v.is_null() {
                        None
                    } else {
                        Some((k, strip_nulls(v)))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(strip_nulls).collect()),
        other => other,
    }
}

// ── Batch output shaping ──────────────────────────────────────────────────

/// Compact `get_outline` rows for batch context: keep identity/name/signature
/// and line range (plus nesting markers/decorators); drop `kind` (encoded in
/// `symbolId`), `fqn`, and echoed fields plus per-call freshness/confidence
/// metadata. `signature` stays because it is not derivable from `symbolId` and
/// is what an outline ("signatures only, no bodies") exists to deliver.
fn compact_outline_row(row: &Map<String, Value>) -> Value {
    // `detail_level: "minimal"` rows are `{ name, kind, line }` and already
    // compact — pass them through untouched.
    let Some(Value::String(symbol_id)) = row.get("symbolId") else {
        return Value::Object(row.clone());
    };
    let mut out = Map::with_capacity(7);
    out.insert("symbolId".into(), Value::String(symbol_id.clone()));
    if let Some(name) = row.get("name") {
        out.insert("name".into(), name.clone());
    }
    if let Some(Value::String(signature)) = row.get("signature") {
        if !signature.is_empty() {
            out.insert("signature".into(), Value::String(signature.clone()));
        }
    }
    for key in ["lineStart", "lineEnd", "parentId", "depth"] {
        if let Some(value) = row.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    if let Some(Value::Array(decorators)) = row.get("decorators") {
        if !decorators.is_empty() {
            out.insert("decorators".into(), Value::Array(decorators.clone()));
        }
    }
    Value::Object(out)
}

/// Batch projection mirroring TS `compactBatchResult`:
/// - `get_outline`: `{ path, language, symbols: [{ symbolId, name, signature?,
///   lineStart, lineEnd, parentId?, depth?, decorators? }] }` (+ `detail_level`
///   / `_auto_indexed` / `_warnings` / `stale_on_branch` when present).
/// - `get_symbol`: `{ symbol_id, name, line_start, line_end, source }`
///   (+ `truncated` / `git_mismatch` / `_warnings` / `stale_on_branch` when
///   present; `file` is the prefix of `symbol_id`, so it is omitted).
///
/// Everything dropped is duplicated advisory metadata or echoed in the ids,
/// so edits still have exact file/line/source information.
pub fn compact_batch_result(tool: &str, payload: Value) -> Value {
    let Value::Object(map) = payload else {
        return payload;
    };
    match tool {
        "get_outline" => {
            let Some(Value::Array(symbols)) = map.get("symbols") else {
                return Value::Object(map);
            };
            let rows: Vec<Value> = symbols
                .iter()
                .map(|row| match row {
                    Value::Object(row_map) => compact_outline_row(row_map),
                    other => other.clone(),
                })
                .collect();
            let mut out = Map::with_capacity(7);
            for key in ["path", "language"] {
                if let Some(value) = map.get(key) {
                    out.insert(key.into(), value.clone());
                }
            }
            out.insert("symbols".into(), Value::Array(rows));
            for key in [
                "detail_level",
                "_auto_indexed",
                "_warnings",
                "stale_on_branch",
            ] {
                if let Some(value) = map.get(key) {
                    out.insert(key.into(), value.clone());
                }
            }
            Value::Object(out)
        }
        "get_symbol" => {
            if !matches!(map.get("symbol_id"), Some(Value::String(_))) {
                return Value::Object(map);
            }
            let mut out = Map::with_capacity(9);
            // `file` is the prefix of `symbol_id` before `::`, so it is omitted
            // like `kind`/`fqn`/`signature`; `name` stays for readability.
            for key in [
                "symbol_id",
                "name",
                "line_start",
                "line_end",
                "source",
                "truncated",
                "git_mismatch",
                "_warnings",
                "stale_on_branch",
            ] {
                if let Some(value) = map.get(key) {
                    out.insert(key.into(), value.clone());
                }
            }
            Value::Object(out)
        }
        _ => Value::Object(map),
    }
}

/// Kept in sync with the MCP batch dispatcher: compact navigation sub-results
/// and drop per-call advisory metadata that is noise inside a batch.
pub fn strip_batch_advisory_keys(payload: &mut Value) {
    if let Value::Object(map) = payload {
        for key in [
            "_hints",
            "_optimization_hint",
            "_budget_warning",
            "_budget_level",
        ] {
            map.remove(key);
        }
    }
}

// ── Freshness / confidence ──────────────────────────────────────────────────

/// Compute per-file freshness by comparing on-disk mtime to the mtime captured
/// at index time. Returns `fresh`, `edited_uncommitted` or `stale_index`.
pub fn compute_file_freshness(root: &Path, file: &FileRow) -> &'static str {
    let abs = root.join(&file.path);
    let Ok(meta) = std::fs::metadata(&abs) else {
        return "stale_index";
    };
    let Ok(modified) = meta.modified() else {
        return "stale_index";
    };
    let Ok(age) = modified.duration_since(std::time::UNIX_EPOCH) else {
        return "stale_index";
    };
    let current_ms = age.as_millis() as i64;
    match file.mtime_ms {
        None => "fresh",
        Some(indexed) if current_ms > indexed => "edited_uncommitted",
        Some(_) => "fresh",
    }
}

pub fn aggregate_freshness(levels: &[&str]) -> Value {
    let mut fresh = 0i64;
    let mut edited = 0i64;
    let mut stale = 0i64;
    for level in levels {
        match *level {
            "fresh" => fresh += 1,
            "edited_uncommitted" => edited += 1,
            "stale_index" => stale += 1,
            _ => {}
        }
    }
    json!({
        "fresh": fresh,
        "edited_uncommitted": edited,
        "stale_index": stale,
        "repo_is_stale": edited + stale > 0,
    })
}

/// Lowercase ASCII-alphanumeric-only form, mirroring TS `normalizeIdentifier`.
fn normalize_identifier(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// Query tokens normalized for natural-language symbol mention detection.
fn normalized_query_tokens(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// True when a normalized symbol name appears as one query token or as the
/// concatenation of 2-3 adjacent query tokens (e.g. "get user profile" →
/// `getuserprofile` matching `getUserProfile`). Mirrors TS `queryMentionsName`.
fn query_mentions_name(query: &str, normalized_name: &str) -> bool {
    if normalized_name.len() < 3 {
        return false;
    }
    let tokens = normalized_query_tokens(query);
    if tokens.is_empty() {
        return false;
    }
    for i in 0..tokens.len() {
        let mut joined = String::new();
        for token in tokens.iter().skip(i).take(3) {
            joined.push_str(token);
            if joined.len() > normalized_name.len() {
                break;
            }
            if joined == normalized_name {
                return true;
            }
        }
    }
    false
}

fn identity_score(query: &str, name: Option<&str>, fqn: Option<&str>) -> f64 {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return 0.0;
    }
    let n = name.unwrap_or("").trim().to_lowercase();
    let f = fqn.unwrap_or("").trim().to_lowercase();
    if n == q || f == q {
        return 1.0;
    }
    // Separator-insensitive exact match: `auth_service` vs `AuthService`.
    let q_norm = normalize_identifier(&q);
    let n_norm = normalize_identifier(&n);
    let f_norm = normalize_identifier(&f);
    if !q_norm.is_empty() && (q_norm == n_norm || q_norm == f_norm) {
        return 1.0;
    }
    if f.ends_with(&format!(".{q}"))
        || f.ends_with(&format!("/{q}"))
        || f.ends_with(&format!("::{q}"))
    {
        return 0.7;
    }
    // Normalized trailing FQN segment (e.g. `foo_bar` vs `pkg.FooBar`).
    if !f.is_empty() && !q_norm.is_empty() {
        if let Some(last) = f
            .split([':', '#', '.', '/', '\\'])
            .rfind(|segment| !segment.is_empty())
        {
            if normalize_identifier(last) == q_norm {
                return 0.7;
            }
        }
    }
    // Natural-language query that names the top symbol.
    if !n_norm.is_empty() && query_mentions_name(query, &n_norm) {
        return 0.85;
    }
    0.0
}

/// Calibrated retrieval confidence (mirrors `computeRetrievalConfidence`).
/// Returns `None` when `scores` is empty.
pub fn compute_confidence(
    scores: &[f64],
    top_name: Option<&str>,
    top_fqn: Option<&str>,
    query: Option<&str>,
    freshness_summary: &Value,
) -> Option<Value> {
    if scores.is_empty() {
        return None;
    }
    let top1 = *scores.first().unwrap_or(&0.0);
    let top2 = *scores.get(1).unwrap_or(&0.0);
    let max_score = scores.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let top1_strength = if max_score > 0.0 {
        (top1 / max_score).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let top_gap = if max_score > 0.0 {
        ((top1 - top2).max(0.0) / max_score).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let identity = match query {
        Some(q) if !q.is_empty() => identity_score(q, top_name, top_fqn),
        _ => 0.0,
    };
    let fresh = freshness_summary
        .get("fresh")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let edited = freshness_summary
        .get("edited_uncommitted")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let stale = freshness_summary
        .get("stale_index")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let total = fresh + edited + stale;
    let freshness = if total > 0.0 { fresh / total } else { 1.0 };
    // Competitive-tie damping: only when scores actually vary (synthetic
    // all-ones lists are not ranked and must not shrink as they grow).
    let mut tie_count = 1usize;
    for score in scores.iter().skip(1) {
        if score.is_finite() && (score - top1).abs() <= 1e-9 {
            tie_count += 1;
        } else {
            break;
        }
    }
    let has_score_variation = scores
        .iter()
        .any(|score| score.is_finite() && (score - top1).abs() > 1e-9);
    let tie_penalty = if has_score_variation {
        (0.025 * tie_count.saturating_sub(1) as f64).min(0.2)
    } else {
        0.0
    };
    let confidence = (0.4 * top1_strength + 0.25 * top_gap + 0.2 * identity + 0.15 * freshness
        - tie_penalty)
        .clamp(0.0, 1.0);
    Some(json!({
        "confidence": num(round3(confidence)),
        "confidence_signals": {
            "top1_strength": num(round3(top1_strength)),
            "top_gap": num(round3(top_gap)),
            "identity_match": num(round3(identity)),
            "freshness": num(round3(freshness)),
        }
    }))
}

/// Build the `_meta` block shared by get_symbol/get_context_bundle.
pub fn meta_block(freshness_summary: &Value, confidence: Option<&Value>) -> Value {
    let mut meta = Map::new();
    meta.insert("freshness".into(), freshness_summary.clone());
    if let Some(conf) = confidence {
        if let Some(c) = conf.get("confidence") {
            meta.insert("confidence".into(), c.clone());
        }
        if let Some(s) = conf.get("confidence_signals") {
            meta.insert("confidence_signals".into(), s.clone());
        }
    }
    Value::Object(meta)
}

// ── Hints ───────────────────────────────────────────────────────────────────

pub fn change_impact_hints(has_dependents: bool) -> Value {
    let mut hints = Vec::new();
    if has_dependents {
        hints.push(json!({
            "tool": "get_tests_for",
            "args": { "symbol_id": "<affected_symbol>" },
            "why": "Find tests for affected dependents"
        }));
    }
    hints.push(json!({
        "tool": "check_rename",
        "args": { "symbol_id": "<symbol>" },
        "why": "Verify rename is safe across all usages"
    }));
    Value::Array(hints)
}

// ── Markdown rendering ──────────────────────────────────────────────────────

pub fn render_sections_markdown(
    title: Option<&str>,
    subtitle: Option<&str>,
    groups: &[(String, Vec<Value>)],
) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(t) = title {
        lines.push(format!("# {t}"));
    }
    if let Some(s) = subtitle {
        lines.push(s.to_string());
    }
    if !lines.is_empty() {
        lines.push(String::new());
    }
    for (group_title, items) in groups {
        if items.is_empty() {
            continue;
        }
        let rendered = render_items_markdown(items, Some(group_title));
        lines.push(rendered);
        lines.push(String::new());
    }
    lines.join("\n").trim_end().to_string()
}

fn render_items_markdown(items: &[Value], section_title: Option<&str>) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(section) = section_title {
        lines.push(format!("## {section}"));
        lines.push(String::new());
    }
    for item in items {
        let name = item.get("name").and_then(Value::as_str);
        let file = item.get("file").and_then(Value::as_str);
        let symbol_id = item.get("symbol_id").and_then(Value::as_str);
        let source = item.get("source").and_then(Value::as_str);
        let mut heading_parts: Vec<String> = Vec::new();
        if let Some(n) = name {
            heading_parts.push(format!("`{n}`"));
        }
        if let Some(f) = file {
            heading_parts.push(format!("— {f}"));
        }
        let heading = if heading_parts.is_empty() {
            "###".to_string()
        } else {
            format!("### {}", heading_parts.join(" "))
        };
        lines.push(heading);
        if let Some(src) = source {
            let lang = guess_language_from_path(file);
            lines.push(String::new());
            lines.push(format!("```{lang}"));
            lines.push(src.trim_end().to_string());
            lines.push("```".to_string());
        } else if let Some(sid) = symbol_id {
            lines.push(format!("_{sid}_"));
        }
        lines.push(String::new());
    }
    lines.join("\n").trim_end().to_string()
}

fn guess_language_from_path(file: Option<&str>) -> &'static str {
    let Some(path) = file else { return "" };
    let lower = path.to_lowercase();
    if lower.ends_with(".ts") || lower.ends_with(".tsx") {
        "typescript"
    } else if lower.ends_with(".js") || lower.ends_with(".jsx") {
        "javascript"
    } else if lower.ends_with(".py") {
        "python"
    } else if lower.ends_with(".php") {
        "php"
    } else if lower.ends_with(".json") {
        "json"
    } else if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        "yaml"
    } else {
        ""
    }
}

// ── Git subprocess runner ───────────────────────────────────────────────────

pub const GIT_CONFIG_GLOBAL_NULL: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

/// Run `git` with hardened env + timeout + stdout byte cap.
/// Returns stdout bytes on exit 0, otherwise an error description.
pub fn run_git(
    cwd: &Path,
    args: &[String],
    timeout_ms: u64,
    max_stdout_bytes: usize,
) -> std::result::Result<Vec<u8>, String> {
    run_git_stdin(cwd, args, None, timeout_ms, max_stdout_bytes)
}

/// Like [`run_git`] but feeds `input` to the child's stdin.
pub fn run_git_with_input(
    cwd: &Path,
    args: &[String],
    input: &[u8],
    timeout_ms: u64,
    max_stdout_bytes: usize,
) -> std::result::Result<Vec<u8>, String> {
    run_git_stdin(cwd, args, Some(input), timeout_ms, max_stdout_bytes)
}

fn run_git_stdin(
    cwd: &Path,
    args: &[String],
    input: Option<&[u8]>,
    timeout_ms: u64,
    max_stdout_bytes: usize,
) -> std::result::Result<Vec<u8>, String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", GIT_CONFIG_GLOBAL_NULL)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_ADVICE", "0");
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdin_handle = match (input, child.stdin.take()) {
        (Some(bytes), Some(mut stdin)) => {
            let bytes = bytes.to_vec();
            Some(std::thread::spawn(move || {
                use std::io::Write;
                let _ = stdin.write_all(&bytes);
            }))
        }
        _ => None,
    };
    let mut stdout = child.stdout.take().ok_or_else(|| "no stdout".to_string())?;
    let mut stderr = child.stderr.take().ok_or_else(|| "no stderr".to_string())?;
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut over = false;
        let mut chunk = [0u8; 8192];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if buf.len() + n > max_stdout_bytes {
                        over = true;
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                Err(_) => break,
            }
        }
        (buf, over)
    });
    let err_handle = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() > Duration::from_millis(timeout_ms) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => break None,
        }
    };
    let (out, over) = out_handle.join().unwrap_or((Vec::new(), false));
    let err = err_handle.join().unwrap_or_default();
    if let Some(handle) = stdin_handle {
        let _ = handle.join();
    }
    if over {
        return Err("stdout exceeded max buffer".into());
    }
    match status {
        Some(s) if s.success() => Ok(out),
        Some(s) => {
            let trimmed = err.trim();
            if trimmed.is_empty() {
                Err(format!("git exited with status {s}"))
            } else {
                Err(trimmed.to_string())
            }
        }
        None => Err("git timed out".into()),
    }
}

pub fn is_safe_git_ref(value: &str) -> bool {
    if value.is_empty() || value.len() > 256 {
        return false;
    }
    if value.starts_with('-') || value.contains("..") {
        return false;
    }
    value.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'.' | b'/' | b'@' | b'^' | b'~' | b'+' | b'-')
    })
}

// ── Hashing ─────────────────────────────────────────────────────────────────

pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// XXH64 (seed 0) hex, 16 lowercase chars — matches xxhash-wasm `h64Raw` used
/// by the TypeScript indexer's `content_hash`.
pub fn xxh64_hex(bytes: &[u8]) -> String {
    const P1: u64 = 11400714785074694791;
    const P2: u64 = 14029467366897019727;
    const P3: u64 = 1609587929392839161;
    const P4: u64 = 9650029242287828579;
    const P5: u64 = 2870177450012600261;

    fn round(acc: u64, input: u64) -> u64 {
        acc.wrapping_add(input.wrapping_mul(P2))
            .rotate_left(31)
            .wrapping_mul(P1)
    }
    fn merge_round(acc: u64, val: u64) -> u64 {
        let val = round(0, val);
        (acc ^ val).wrapping_mul(P1).wrapping_add(P4)
    }
    fn read_u64(data: &[u8]) -> u64 {
        u64::from_le_bytes(data[..8].try_into().unwrap())
    }
    fn read_u32(data: &[u8]) -> u32 {
        u32::from_le_bytes(data[..4].try_into().unwrap())
    }

    let len = bytes.len();
    let mut pos = 0usize;
    let mut h: u64;
    if len >= 32 {
        let mut v1 = 0u64.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = 0u64.wrapping_add(P2);
        let mut v3 = 0u64;
        let mut v4 = 0u64.wrapping_sub(P1);
        while pos + 32 <= len {
            v1 = round(v1, read_u64(&bytes[pos..]));
            v2 = round(v2, read_u64(&bytes[pos + 8..]));
            v3 = round(v3, read_u64(&bytes[pos + 16..]));
            v4 = round(v4, read_u64(&bytes[pos + 24..]));
            pos += 32;
        }
        h = v1
            .rotate_left(1)
            .wrapping_add(v2.rotate_left(7))
            .wrapping_add(v3.rotate_left(12))
            .wrapping_add(v4.rotate_left(18));
        h = merge_round(h, v1);
        h = merge_round(h, v2);
        h = merge_round(h, v3);
        h = merge_round(h, v4);
    } else {
        h = P5;
    }
    h = h.wrapping_add(len as u64);
    while pos + 8 <= len {
        let k = round(0, read_u64(&bytes[pos..]));
        h ^= k;
        h = h.rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        pos += 8;
    }
    if pos + 4 <= len {
        h ^= (read_u32(&bytes[pos..]) as u64).wrapping_mul(P1);
        h = h.rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
        pos += 4;
    }
    while pos < len {
        h ^= (bytes[pos] as u64).wrapping_mul(P5);
        h = h.rotate_left(11).wrapping_mul(P1);
        pos += 1;
    }
    h ^= h >> 33;
    h = h.wrapping_mul(P2);
    h ^= h >> 29;
    h = h.wrapping_mul(P3);
    h ^= h >> 32;
    format!("{h:016x}")
}

/// Content hash matching whichever convention the indexed row carries:
/// 16-hex = xxh64 (TS indexer), otherwise SHA-256 (Rust indexer).
pub fn content_hash_matches(stored: &str, bytes: &[u8]) -> bool {
    if stored.len() == 16 {
        xxh64_hex(bytes) == stored
    } else {
        sha256_hex(bytes) == stored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xxh64_known_vectors() {
        assert_eq!(xxh64_hex(b""), "ef46db3751d8e999");
        assert_eq!(xxh64_hex(b"hello"), "26c7827d889f6da3");
    }

    #[test]
    fn identity_score_mirrors_ts_branches() {
        // Separator-insensitive exact matches (camelCase vs snake_case).
        assert_eq!(
            identity_score("auth_service", Some("AuthService"), None),
            1.0
        );
        assert_eq!(
            identity_score("authservice", Some("auth_service"), None),
            1.0
        );
        // Normalized trailing FQN segment.
        assert_eq!(
            identity_score("authservice", Some("x"), Some("pkg.AuthService")),
            0.7
        );
        assert_eq!(
            identity_score("foo_bar", Some("x"), Some("pkg.FooBar")),
            0.7
        );
        // Natural-language mention of the top symbol.
        assert_eq!(identity_score("login password", Some("login"), None), 0.85);
        assert_eq!(
            identity_score(
                "how does get user profile work",
                Some("getUserProfile"),
                None
            ),
            0.85
        );
        // Short names do not trigger mention detection.
        assert_eq!(identity_score("go to io", Some("io"), None), 0.0);
        assert_eq!(identity_score("zzz", Some("login"), None), 0.0);
    }

    #[test]
    fn compute_confidence_applies_tie_penalty_only_with_score_variation() {
        let summary = json!({
            "fresh": 1,
            "edited_uncommitted": 0,
            "stale_index": 0,
            "repo_is_stale": false,
        });
        // Distinct top scores: no penalty, identity mention = 0.85.
        let distinct = compute_confidence(
            &[1.0, 0.5, 0.2],
            Some("login"),
            None,
            Some("login password"),
            &summary,
        )
        .unwrap();
        assert_eq!(
            distinct["confidence_signals"]["identity_match"],
            json!(0.85)
        );
        assert!((distinct["confidence"].as_f64().unwrap() - 0.845).abs() < 1e-9);

        // Two-way tie at top with variation below: 0.025 penalty.
        let tied = compute_confidence(
            &[1.0, 1.0, 0.5],
            Some("other"),
            None,
            Some("login password"),
            &summary,
        )
        .unwrap();
        assert_eq!(tied["confidence_signals"]["identity_match"], json!(0));
        assert!((tied["confidence"].as_f64().unwrap() - 0.525).abs() < 1e-9);

        // Large tie pile-up caps the penalty at 0.2.
        let mut pile = vec![1.0; 12];
        pile.push(0.5);
        let capped = compute_confidence(&pile, Some("other"), None, None, &summary).unwrap();
        assert!((capped["confidence"].as_f64().unwrap() - 0.35).abs() < 1e-9);

        // Synthetic all-ones lists are not ranked and never get damped.
        let synthetic = compute_confidence(&[1.0, 1.0, 1.0], None, None, None, &summary).unwrap();
        assert!((synthetic["confidence"].as_f64().unwrap() - 0.55).abs() < 1e-9);
    }

    #[test]
    fn token_estimate_matches_js_formula() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 2); // ceil(1 * 1.15) = 2
        assert_eq!(estimate_tokens("12345678"), 3); // ceil(2 * 1.15) = 3
    }

    #[test]
    fn token_and_utf16_fast_paths_match_reference_for_unicode() {
        for text in [
            "",
            "plain ascii source",
            "café 😀 中文",
            "a😀b😀c",
            "export async function greet() { return 'héllo 🌍'; }",
        ] {
            let units = text.encode_utf16().count();
            assert_eq!(utf16_len(text), units);
            let expected = ((units as f64 / 4.0) * 1.15).ceil() as i64;
            assert_eq!(estimate_tokens(text), expected);
            assert_eq!(tokens_for_units(units), expected);
        }
        assert!(!exceeds_char_limit("abc", 3));
        assert!(exceeds_char_limit("abcd", 3));
        assert!(!exceeds_char_limit("café", 4));
        assert!(exceeds_char_limit("café", 3));
    }

    #[test]
    fn git_ref_whitelist() {
        assert!(is_safe_git_ref("main"));
        assert!(is_safe_git_ref("origin/feature-1"));
        assert!(is_safe_git_ref("HEAD~1"));
        assert!(!is_safe_git_ref("-c=core.sshCommand=evil"));
        assert!(!is_safe_git_ref("main; rm -rf /"));
        assert!(!is_safe_git_ref("a..b"));
        assert!(!is_safe_git_ref(""));
    }

    #[test]
    fn synthetic_module_wrapper_helpers_classify_indexer_wrappers() {
        assert!(is_synthetic_module_wrapper("__module__orders"));
        assert!(is_synthetic_module_wrapper("__module___setup"));
        assert!(is_synthetic_module_wrapper("<module>"));
        assert!(!is_synthetic_module_wrapper("formatMoney"));
        assert!(!is_synthetic_module_wrapper("module"));

        assert!(query_wants_module_wrappers("find __module__orders"));
        assert!(query_wants_module_wrappers("look at <module> calls"));
        assert!(!query_wants_module_wrappers("fix checkout totals"));
    }

    #[test]
    fn calibrated_token_estimator_matches_ts_reference() {
        let cases: &[(&str, i64, i64)] = &[
            ("", 0, 0),
            ("hello world", 3, 3),
            ("{\"a\":1,\"b\":\"hello\"}", 11, 12),
            ("export function f(x) { return x + 1; }", 13, 14),
            ("Привет мир", 5, 6),
            ("日本語テスト", 6, 8),
            ("────────────────────", 5, 5),
            ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 19, 21),
            ("select * from users where id = 42;\n", 11, 12),
            ("const x = \"😀🚀\"; // note", 13, 15),
            ("0123456789abcdef0123456789abcdef", 18, 20),
            ("MixedCaseIdentifier_with_underscores and camelCase.", 11, 12),
            ("/* comment */\n  // hash?\n#include <stdio.h>\nint main() { return 0; }\n", 23, 26),
        ];
        for (text, accurate, conservative) in cases {
            assert_eq!(
                estimate_tokens_calibrated_accurate(text),
                *accurate,
                "accurate mismatch for {text:?}"
            );
            assert_eq!(
                estimate_tokens_calibrated_conservative(text),
                *conservative,
                "conservative mismatch for {text:?}"
            );
        }
    }
}
