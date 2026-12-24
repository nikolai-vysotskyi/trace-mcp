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
    if f.ends_with(&format!(".{q}"))
        || f.ends_with(&format!("/{q}"))
        || f.ends_with(&format!("::{q}"))
    {
        return 0.7;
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
    let confidence =
        (0.4 * top1_strength + 0.25 * top_gap + 0.2 * identity + 0.15 * freshness).clamp(0.0, 1.0);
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
}
