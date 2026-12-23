// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Supporting stores for the WP-F2 tool family (`family_memory.rs`).
//!
//! Mirrors the TypeScript data contracts for:
//! - `decisions.db` (`src/memory/decision-store.ts` DDL + query/mutation/review/memo ops)
//! - `state.db` (`src/state/state-engine.ts` + serializer)
//! - `corpora/<name>.json` + `<name>.pack.md` (`src/memory/corpus-store.ts`)
//! - `analytics.db` reads (`src/analytics/analytics-store.ts`)
//! - session-log discovery + indexing (`src/memory/session-indexer.ts`)
//! - confidence weights/tuner (`src/memory/confidence-tuner.ts`)

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};

use trace_core::{data_dir, normalize_abs, Result, TraceError};

// ── Time helpers ───────────────────────────────────────────────────────────

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn now_iso() -> String {
    iso_from_ms(now_ms())
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (if m > 2 { m - 3 } else { m + 9 }) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn iso_from_ms(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let secs = rem / 1000;
    let millis = rem % 1000;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        y,
        m,
        d,
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60,
        millis
    )
}

pub fn parse_iso_ms(iso: &str) -> Option<i64> {
    let s = iso.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    if s.as_bytes().get(10) != Some(&b'T') && s.as_bytes().get(10) != Some(&b' ') {
        return None;
    }
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    let mut rest = &s[19..];
    let mut millis: i64 = 0;
    if let Some(stripped) = rest.strip_prefix('.') {
        let digits: String = stripped
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let take = digits.len().min(3);
        if take > 0 {
            let mut padded = digits[..take].to_string();
            while padded.len() < 3 {
                padded.push('0');
            }
            millis = padded.parse().ok()?;
        }
        rest = &stripped[digits.len()..];
    }
    let mut offset_ms: i64 = 0;
    if rest.starts_with('+') || rest.starts_with('-') {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let oh: i64 = rest.get(1..3)?.parse().ok()?;
        let om: i64 = rest.get(4..6).unwrap_or("00").parse().unwrap_or(0);
        offset_ms = sign * ((oh * 60 + om) * 60_000);
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400_000 + (hour * 3600 + min * 60 + sec) * 1000 + millis - offset_ms)
}

pub fn date_utc(ms: i64) -> String {
    let days = ms.div_euclid(86_400_000);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn strip_nulls(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if v.is_null() {
                    continue;
                }
                out.insert(k.clone(), strip_nulls(v));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(strip_nulls).collect()),
        other => other.clone(),
    }
}

pub fn open_sqlite(path: &Path, wal: bool) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let conn = Connection::open(path).map_err(TraceError::db)?;
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(TraceError::db)?;
    if wal {
        let _: String = conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
            .map_err(TraceError::db)?;
        let _ = conn.execute_batch("PRAGMA synchronous=NORMAL;");
    }
    conn.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(TraceError::db)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            let _ = fs::set_permissions(path, perms);
        }
    }
    Ok(conn)
}

pub fn data_path(name: &str) -> PathBuf {
    data_dir().join(name)
}

/// `relativizeUnderRoot` (`src/utils/path-relativize.ts`): absolute path under
/// root becomes repo-relative POSIX; anything else passes through unchanged.
pub fn relativize_under_root(target: &str, root: &str) -> String {
    let target_path = Path::new(target);
    if !target_path.is_absolute() {
        return target.to_string();
    }
    let abs_root = normalize_abs(Path::new(root));
    let abs_target = normalize_abs(target_path);
    if let Ok(rel) = abs_target.strip_prefix(&abs_root) {
        let rel = rel.to_string_lossy().replace('\\', "/");
        if !rel.is_empty() && !rel.starts_with("..") {
            return rel;
        }
    }
    target.to_string()
}

/// Escape plain user text for FTS5 phrase matching (`escapeFtsQuery`).
pub fn escape_fts_query(query: &str) -> String {
    let mut cleaned = String::with_capacity(query.len());
    for ch in query.chars() {
        if "'\"(){}[]*:^~!@#$%&".contains(ch) {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return String::new();
    }
    let mut terms: Vec<String> = Vec::new();
    for raw in cleaned.split_whitespace() {
        if matches!(raw.to_ascii_uppercase().as_str(), "OR" | "AND" | "NOT") {
            continue;
        }
        terms.push(format!("\"{}\"", raw.replace('"', "")));
    }
    terms.join(" ")
}

// ── Language / title / quality helpers ─────────────────────────────────────

pub fn is_predominantly_non_latin(s: &str) -> bool {
    let mut latin = 0usize;
    let mut non_latin = 0usize;
    for ch in s.chars() {
        let cp = ch as u32;
        if (0x41..=0x5a).contains(&cp)
            || (0x61..=0x7a).contains(&cp)
            || (0x00c0..=0x024f).contains(&cp)
        {
            latin += 1;
        } else if (0x0400..=0x052f).contains(&cp)
            || (0x0370..=0x03ff).contains(&cp)
            || (0x1f00..=0x1fff).contains(&cp)
            || (0x0590..=0x077f).contains(&cp)
            || (0x4e00..=0x9fff).contains(&cp)
            || (0x3040..=0x30ff).contains(&cp)
            || (0xac00..=0xd7af).contains(&cp)
            || (0x1100..=0x11ff).contains(&cp)
            || (0x3130..=0x318f).contains(&cp)
            || (0x0900..=0x097f).contains(&cp)
            || (0x0e00..=0x0e7f).contains(&cp)
            || (0x0980..=0x09ff).contains(&cp)
        {
            non_latin += 1;
        }
    }
    let total = latin + non_latin;
    total > 0 && (non_latin as f64 / total as f64) > 0.3
}

pub fn is_content_non_english(content: &str) -> bool {
    is_predominantly_non_latin(content)
}

fn has_non_latin_letter(s: &str) -> bool {
    let mut out = String::new();
    let mut in_code = false;
    for ch in s.chars() {
        if ch == '`' {
            in_code = !in_code;
            out.push(' ');
            continue;
        }
        if !in_code {
            out.push(ch);
        }
    }
    for ch in out.chars() {
        let cp = ch as u32;
        if (0x0400..=0x052f).contains(&cp)
            || (0x0370..=0x03ff).contains(&cp)
            || (0x1f00..=0x1fff).contains(&cp)
            || (0x0590..=0x077f).contains(&cp)
            || (0x4e00..=0x9fff).contains(&cp)
            || (0x3040..=0x30ff).contains(&cp)
            || (0xac00..=0xd7af).contains(&cp)
            || (0x0900..=0x097f).contains(&cp)
            || (0x0e00..=0x0e7f).contains(&cp)
            || (0x0980..=0x09ff).contains(&cp)
        {
            return true;
        }
    }
    false
}

fn strip_leading_noise(s: &str) -> String {
    let mut s = s;
    loop {
        let trimmed = s.trim_start_matches(['#', '>', '*', '-', ' ']);
        if trimmed.len() != s.len() {
            s = trimmed;
            continue;
        }
        // numbered list prefix "1. "
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest = &s[digits.len()..];
            if let Some(r) = rest.strip_prefix(". ") {
                s = r;
                continue;
            }
        }
        break;
    }
    s.to_string()
}

fn strip_trailing_noise(s: &str) -> String {
    s.trim_end_matches([',', ';', ':', '—', '–', '-', ' '])
        .to_string()
}

fn trim_to_sentence(s: &str, max_len: usize) -> String {
    let char_len = s.chars().count();
    if char_len <= max_len {
        // Still prefer the earliest terminator at index >= 8.
        let bytes: Vec<(usize, char)> = s.char_indices().collect();
        for (byte_idx, ch) in &bytes {
            let prefix_chars = s[..*byte_idx].chars().count();
            if matches!(ch, '.' | '!' | '?' | '。' | '！' | '？') && prefix_chars >= 8 {
                return s[..*byte_idx].to_string();
            }
        }
        return s.to_string();
    }
    let window: String = s.chars().take(max_len).collect();
    let bytes: Vec<(usize, char)> = window.char_indices().collect();
    for (byte_idx, ch) in &bytes {
        let prefix_chars = window[..*byte_idx].chars().count();
        if matches!(ch, '.' | '!' | '?' | '。' | '！' | '？') && prefix_chars >= 8 {
            return window[..*byte_idx].to_string();
        }
    }
    let last_space = window
        .rfind(' ')
        .filter(|i| window[..*i].chars().count() >= 20);
    if let Some(idx) = last_space {
        return window[..idx].to_string();
    }
    window
}

fn trim_to_balanced(s: &str) -> String {
    let mut par: i32 = 0;
    let mut sq: i32 = 0;
    let mut cur: i32 = 0;
    let mut bt: i32 = 0;
    let mut dq: i32 = 0;
    let balanced = |par: i32, sq: i32, cur: i32, bt: i32, dq: i32| {
        par == 0 && sq == 0 && cur == 0 && bt == 0 && dq == 0
    };
    for ch in s.chars() {
        match ch {
            '(' => par += 1,
            ')' => par = (par - 1).max(0),
            '[' => sq += 1,
            ']' => sq = (sq - 1).max(0),
            '{' => cur += 1,
            '}' => cur = (cur - 1).max(0),
            '`' => bt = if bt == 0 { 1 } else { 0 },
            '"' => dq = if dq == 0 { 1 } else { 0 },
            _ => {}
        }
    }
    if balanced(par, sq, cur, bt, dq) {
        return s.to_string();
    }
    par = 0;
    sq = 0;
    cur = 0;
    bt = 0;
    dq = 0;
    let mut last_balanced = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => par += 1,
            ')' => par = (par - 1).max(0),
            '[' => sq += 1,
            ']' => sq = (sq - 1).max(0),
            '{' => cur += 1,
            '}' => cur = (cur - 1).max(0),
            '`' => bt = if bt == 0 { 1 } else { 0 },
            '"' => dq = if dq == 0 { 1 } else { 0 },
            _ => {}
        }
        let end = idx + ch.len_utf8();
        if balanced(par, sq, cur, bt, dq) {
            last_balanced = end;
        }
    }
    if last_balanced == 0 {
        String::new()
    } else {
        s[..last_balanced].to_string()
    }
}

pub fn sanitize_title(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let stripped = strip_leading_noise(&collapsed);
    if stripped.is_empty() {
        return None;
    }
    if is_predominantly_non_latin(&stripped) {
        return None;
    }
    let mut s = trim_to_sentence(&stripped, 150);
    s = trim_to_balanced(&s);
    s = strip_trailing_noise(&s).trim().to_string();
    if s.is_empty() || is_predominantly_non_latin(&s) {
        return None;
    }
    if s.chars().count() > 150 {
        s = trim_to_sentence(&s, 150);
        s = strip_trailing_noise(&s).trim().to_string();
    }
    if s.chars().count() < 3 {
        return None;
    }
    if s.chars().count() > 80 {
        let last = s.chars().last().unwrap_or(' ');
        if !matches!(last, '.' | '!' | '?') {
            s.push_str("...");
        }
    }
    Some(s)
}

fn has_unbalanced_markers(s: &str) -> bool {
    let backticks = s.matches('`').count();
    if !backticks.is_multiple_of(2) {
        return true;
    }
    let bold = s.matches("**").count();
    if !bold.is_multiple_of(2) {
        return true;
    }
    let mut stack: Vec<char> = Vec::new();
    for ch in s.chars() {
        match ch {
            '(' | '[' | '{' => stack.push(ch),
            ')' if stack.pop() != Some('(') => return true,
            ']' if stack.pop() != Some('[') => return true,
            '}' if stack.pop() != Some('{') => return true,
            _ => {}
        }
    }
    !stack.is_empty()
}

fn has_short_ellipsis(t: &str) -> bool {
    (t.contains("...") || t.contains('…')) && t.chars().count() <= 83
}

fn count_words(s: &str) -> usize {
    s.split_whitespace().count()
}

pub fn is_single_line_ending_with_colon(content: &str) -> bool {
    let trimmed = content.trim();
    let lines: Vec<&str> = trimmed
        .split('\n')
        .filter(|l| !l.trim().is_empty())
        .collect();
    lines.len() == 1 && trimmed.ends_with(':')
}

pub fn mined_decision_reject_reason(title: &str, content: &str) -> Option<String> {
    let t = title.trim();
    let c = content.trim();
    if t.chars().count() < 8 {
        return Some("title_too_short".into());
    }
    if t.contains('\u{FFFD}') || c.contains('\u{FFFD}') {
        return Some("broken_encoding".into());
    }
    if has_non_latin_letter(t) || has_non_latin_letter(c) {
        return Some("non_english".into());
    }
    if is_predominantly_non_latin(t) || (!c.is_empty() && is_predominantly_non_latin(c)) {
        return Some("non_english".into());
    }
    if has_short_ellipsis(t)
        || has_unbalanced_markers(t)
        || matches!(t.chars().last(), Some(':' | ';' | '—' | '–' | '-'))
    {
        return Some("title_truncated".into());
    }
    if c.chars().count() < 16 || count_words(c) < 4 {
        return Some("content_too_short".into());
    }
    if c.contains("...") || c.contains('…') {
        return Some("content_truncated".into());
    }
    if has_unbalanced_markers(c) {
        return Some("content_truncated".into());
    }
    None
}

pub fn get_current_branch(repo_path: &Path) -> Option<String> {
    if !repo_path.exists() {
        return None;
    }
    let output = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(repo_path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if branch.is_empty() || branch == "HEAD" {
        None
    } else {
        Some(branch)
    }
}

// ── Confidence scoring / tuner ─────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ConfidenceSignals {
    pub has_code_ref: bool,
    pub content_length: usize,
    pub tag_count: usize,
    pub r#type: String,
    pub has_service: bool,
}

#[derive(Debug, Clone)]
pub struct LearnedWeights {
    pub base: f64,
    pub code_ref: f64,
    pub length: f64,
    pub tags: f64,
    pub type_high_signal: f64,
    pub service: f64,
    pub fitted_at: Option<String>,
    pub events_used: Option<u64>,
    pub per_type: std::collections::HashMap<String, f64>,
}

impl Default for LearnedWeights {
    fn default() -> Self {
        Self {
            base: 0.4,
            code_ref: 0.2,
            length: 0.15,
            tags: 0.1,
            type_high_signal: 0.1,
            service: 0.05,
            fitted_at: None,
            events_used: None,
            per_type: std::collections::HashMap::new(),
        }
    }
}

impl LearnedWeights {
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("base".into(), json!(self.base));
        map.insert("codeRef".into(), json!(self.code_ref));
        map.insert("length".into(), json!(self.length));
        map.insert("tags".into(), json!(self.tags));
        map.insert("typeHighSignal".into(), json!(self.type_high_signal));
        map.insert("service".into(), json!(self.service));
        map.insert("version".into(), json!(1));
        if !self.per_type.is_empty() {
            map.insert("perType".into(), json!(self.per_type));
        }
        if let Some(f) = &self.fitted_at {
            map.insert("fitted_at".into(), json!(f));
        }
        if let Some(e) = self.events_used {
            map.insert("events_used".into(), json!(e));
        }
        Value::Object(map)
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        if v.get("version").and_then(Value::as_i64) != Some(1) {
            return None;
        }
        let num = |k: &str| v.get(k).and_then(Value::as_f64).filter(|n| n.is_finite());
        let mut per_type = std::collections::HashMap::new();
        if let Some(map) = v.get("perType").and_then(Value::as_object) {
            for (k, val) in map {
                if let Some(n) = val.as_f64() {
                    per_type.insert(k.clone(), n);
                }
            }
        }
        Some(Self {
            base: num("base")?,
            code_ref: num("codeRef")?,
            length: num("length")?,
            tags: num("tags")?,
            type_high_signal: num("typeHighSignal")?,
            service: num("service")?,
            fitted_at: v.get("fitted_at").and_then(Value::as_str).map(String::from),
            events_used: v.get("events_used").and_then(Value::as_u64),
            per_type,
        })
    }
}

pub fn weights_path() -> PathBuf {
    data_path("confidence_weights.json")
}

pub fn load_weights() -> LearnedWeights {
    let path = weights_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return LearnedWeights::default();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
        return LearnedWeights::default();
    };
    LearnedWeights::from_json(&parsed).unwrap_or_default()
}

pub fn save_weights(weights: &LearnedWeights) -> Result<()> {
    let path = weights_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let contents = serde_json::to_string_pretty(&weights.to_json())
        .map_err(|e| TraceError::Parse(e.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, contents)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

fn score_with_weights(signals: &ConfidenceSignals, w: &LearnedWeights) -> f64 {
    let mut c = w.base;
    if signals.has_code_ref {
        c += w.code_ref;
    }
    if signals.content_length >= 200 {
        c += w.length;
    }
    if signals.tag_count > 0 {
        c += w.tags;
    }
    if matches!(
        signals.r#type.as_str(),
        "architecture_decision" | "bug_root_cause"
    ) {
        c += w.type_high_signal;
    }
    if signals.has_service {
        c += w.service;
    }
    if let Some(bonus) = w.per_type.get(&signals.r#type) {
        c += *bonus;
    }
    clamp(c, 0.0, 1.0)
}

pub fn compute_confidence(
    input_type: &str,
    content: &str,
    symbol_id: Option<&str>,
    file_path: Option<&str>,
    tags: &[String],
    service_name: Option<&str>,
) -> f64 {
    let signals = ConfidenceSignals {
        has_code_ref: symbol_id.is_some_and(|s| !s.is_empty())
            || file_path.is_some_and(|s| !s.is_empty()),
        content_length: content.chars().count(),
        tag_count: tags.len(),
        r#type: input_type.to_string(),
        has_service: service_name.is_some_and(|s| !s.is_empty()),
    };
    let weights = load_weights();
    let mut score = score_with_weights(&signals, &weights);
    if is_single_line_ending_with_colon(content) {
        score = score.min(0.45);
    }
    score
}

#[derive(Debug, Clone)]
pub struct TuneEvent {
    pub signals: ConfidenceSignals,
    pub label: f64,
}

pub struct TuneOutcome {
    pub ok: bool,
    pub reason: &'static str,
    pub events_used: usize,
    pub weights: Option<LearnedWeights>,
    pub before: Option<LearnedWeights>,
    pub loss_before: Option<f64>,
    pub loss_after: Option<f64>,
}

fn sigmoid(z: f64) -> f64 {
    1.0 / (1.0 + (-z).exp())
}

fn feature_vector(s: &ConfidenceSignals) -> [f64; 6] {
    [
        1.0,
        if s.has_code_ref { 1.0 } else { 0.0 },
        if s.content_length >= 200 { 1.0 } else { 0.0 },
        if s.tag_count > 0 { 1.0 } else { 0.0 },
        if matches!(
            s.r#type.as_str(),
            "architecture_decision" | "bug_root_cause"
        ) {
            1.0
        } else {
            0.0
        },
        if s.has_service { 1.0 } else { 0.0 },
    ]
}

fn weights_vec(w: &LearnedWeights) -> [f64; 6] {
    [
        w.base,
        w.code_ref,
        w.length,
        w.tags,
        w.type_high_signal,
        w.service,
    ]
}

fn logistic_loss(events: &[TuneEvent], w: &[f64; 6]) -> f64 {
    if events.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0;
    for ev in events {
        let x = feature_vector(&ev.signals);
        let z: f64 = (0..6).map(|i| w[i] * x[i]).sum();
        let p = sigmoid(z).clamp(1e-12, 1.0 - 1e-12);
        sum += -(ev.label * p.ln() + (1.0 - ev.label) * (1.0 - p).ln());
    }
    sum / events.len() as f64
}

pub fn tune_confidence_weights(
    events: &[TuneEvent],
    current: &LearnedWeights,
    min_events: usize,
) -> TuneOutcome {
    if events.len() < min_events {
        return TuneOutcome {
            ok: false,
            reason: "insufficient_events",
            events_used: events.len(),
            weights: None,
            before: None,
            loss_before: None,
            loss_after: None,
        };
    }
    let any_approve = events.iter().any(|e| e.label == 1.0);
    let any_reject = events.iter().any(|e| e.label == 0.0);
    if !any_approve || !any_reject {
        return TuneOutcome {
            ok: false,
            reason: "all_same_label",
            events_used: events.len(),
            weights: None,
            before: None,
            loss_before: None,
            loss_after: None,
        };
    }
    let iterations = 200usize;
    let lr = 0.1_f64;
    let lambda = 0.01_f64;
    let start = weights_vec(current);
    let mut w = start;
    let n = events.len() as f64;
    for _ in 0..iterations {
        let mut grad = [0.0_f64; 6];
        for ev in events {
            let x = feature_vector(&ev.signals);
            let z: f64 = (0..6).map(|i| w[i] * x[i]).sum();
            let err = sigmoid(z) - ev.label;
            for i in 0..6 {
                grad[i] += err * x[i];
            }
        }
        for i in 0..6 {
            let reg = if i == 0 { 0.0 } else { lambda * w[i] };
            grad[i] = grad[i] / n + reg;
            w[i] -= lr * grad[i];
        }
    }
    for slot in w.iter_mut() {
        *slot = clamp(*slot, -1.0, 1.5);
    }
    let loss_before = logistic_loss(events, &start);
    let loss_after = logistic_loss(events, &w);
    let fitted = LearnedWeights {
        base: w[0],
        code_ref: w[1],
        length: w[2],
        tags: w[3],
        type_high_signal: w[4],
        service: w[5],
        fitted_at: Some(now_iso()),
        events_used: Some(events.len() as u64),
        per_type: current.per_type.clone(),
    };
    TuneOutcome {
        ok: true,
        reason: "fitted",
        events_used: events.len(),
        weights: Some(fitted),
        before: Some(current.clone()),
        loss_before: Some(loss_before),
        loss_after: Some(loss_after),
    }
}

// ── Heat scoring ───────────────────────────────────────────────────────────

pub fn compute_heat(
    hit_count: i64,
    last_hit_at: Option<&str>,
    created_at: &str,
    now_ms_val: i64,
    half_life_days: Option<f64>,
    freshness_days: Option<f64>,
) -> f64 {
    let half_life = half_life_days.unwrap_or(14.0).max(1e-6);
    let freshness = freshness_days.unwrap_or(7.0).max(1e-6);
    const DAY_MS: f64 = 86_400_000.0;
    let mut hit_term = 0.0;
    if let Some(last) = last_hit_at.and_then(parse_iso_ms) {
        if hit_count > 0 {
            let age_days = ((now_ms_val - last) as f64 / DAY_MS).max(0.0);
            hit_term = hit_count as f64 * (-age_days / half_life).exp();
        }
    }
    let mut floor = 0.0;
    if let Some(created) = parse_iso_ms(created_at) {
        let age_days = ((now_ms_val - created) as f64 / DAY_MS).max(0.0);
        floor = (-age_days / freshness).exp();
    }
    let heat = hit_term + floor;
    if heat <= 0.0 {
        0.0
    } else {
        heat.min(1000.0)
    }
}

fn heat_decay_multiplier(created_at: &str, last_hit_at: Option<&str>, now_ms_val: i64) -> f64 {
    const DAY_MS: f64 = 86_400_000.0;
    let created = parse_iso_ms(created_at);
    let hit = last_hit_at.and_then(parse_iso_ms);
    let activity = match (created, hit) {
        (Some(c), Some(h)) => Some(c.max(h)),
        (Some(c), None) => Some(c),
        (None, Some(h)) => Some(h),
        (None, None) => None,
    };
    let Some(activity) = activity else {
        return 1.0;
    };
    let age_days = (now_ms_val - activity) as f64 / DAY_MS;
    if age_days <= 7.0 {
        1.5
    } else if age_days > 90.0 {
        0.3
    } else {
        1.0
    }
}

// ── Decisions DB ───────────────────────────────────────────────────────────

const DECISIONS_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS decisions (
    id              INTEGER PRIMARY KEY,
    title           TEXT NOT NULL,
    content         TEXT NOT NULL,
    type            TEXT NOT NULL,
    project_root    TEXT NOT NULL,
    service_name    TEXT,
    symbol_id       TEXT,
    file_path       TEXT,
    tags            TEXT,
    valid_from      TEXT NOT NULL,
    valid_until     TEXT,
    session_id      TEXT,
    source          TEXT NOT NULL DEFAULT 'manual',
    confidence      REAL NOT NULL DEFAULT 1.0,
    git_branch      TEXT,
    review_status   TEXT,
    created_at      TEXT NOT NULL,
    hit_count       INTEGER NOT NULL DEFAULT 0,
    last_hit_at     TEXT,
    updated_at      INTEGER
);
CREATE INDEX IF NOT EXISTS idx_decisions_project ON decisions(project_root);
CREATE INDEX IF NOT EXISTS idx_decisions_service ON decisions(service_name);
CREATE INDEX IF NOT EXISTS idx_decisions_type ON decisions(type);
CREATE INDEX IF NOT EXISTS idx_decisions_symbol ON decisions(symbol_id);
CREATE INDEX IF NOT EXISTS idx_decisions_file ON decisions(file_path);
CREATE INDEX IF NOT EXISTS idx_decisions_valid ON decisions(valid_from, valid_until);
CREATE INDEX IF NOT EXISTS idx_decisions_branch ON decisions(git_branch);
CREATE INDEX IF NOT EXISTS idx_decisions_file_branch ON decisions(file_path, git_branch);
CREATE INDEX IF NOT EXISTS idx_decisions_review_status ON decisions(review_status);

CREATE VIRTUAL TABLE IF NOT EXISTS decisions_fts USING fts5(
    title,
    content,
    tags,
    content=decisions,
    content_rowid=id,
    tokenize='porter unicode61'
);

CREATE TRIGGER IF NOT EXISTS decisions_ai AFTER INSERT ON decisions BEGIN
    INSERT INTO decisions_fts(rowid, title, content, tags)
    VALUES (new.id, new.title, new.content, new.tags);
END;

CREATE TRIGGER IF NOT EXISTS decisions_ad AFTER DELETE ON decisions BEGIN
    INSERT INTO decisions_fts(decisions_fts, rowid, title, content, tags)
    VALUES ('delete', old.id, old.title, old.content, old.tags);
END;

CREATE TRIGGER IF NOT EXISTS decisions_au AFTER UPDATE ON decisions BEGIN
    INSERT INTO decisions_fts(decisions_fts, rowid, title, content, tags)
    VALUES ('delete', old.id, old.title, old.content, old.tags);
    INSERT INTO decisions_fts(rowid, title, content, tags)
    VALUES (new.id, new.title, new.content, new.tags);
END;

CREATE TABLE IF NOT EXISTS mined_sessions (
    session_path     TEXT PRIMARY KEY,
    mined_at         TEXT NOT NULL,
    decisions_found  INTEGER NOT NULL DEFAULT 0,
    cursor_offset    INTEGER NOT NULL DEFAULT 0,
    last_size        INTEGER NOT NULL DEFAULT 0,
    last_modified_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS mined_provider_sessions (
    session_key          TEXT PRIMARY KEY,
    mined_at             TEXT NOT NULL,
    decisions_found      INTEGER NOT NULL DEFAULT 0,
    last_timestamp_ms    INTEGER NOT NULL DEFAULT 0,
    last_message_id      TEXT NOT NULL DEFAULT '',
    last_seen_size       INTEGER NOT NULL DEFAULT 0,
    last_seen_modified_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS llm_extraction_cache (
    session_id      TEXT NOT NULL,
    content_sha     TEXT NOT NULL,
    extracted_json  TEXT NOT NULL,
    model           TEXT NOT NULL,
    created_at      TEXT NOT NULL,
    PRIMARY KEY (session_id, content_sha, model)
);

CREATE TABLE IF NOT EXISTS session_chunks (
    id              INTEGER PRIMARY KEY,
    session_id      TEXT NOT NULL,
    project_root    TEXT NOT NULL,
    chunk_index     INTEGER NOT NULL,
    role            TEXT NOT NULL,
    content         TEXT NOT NULL,
    timestamp       TEXT NOT NULL,
    referenced_files TEXT,
    UNIQUE(session_id, chunk_index)
);
CREATE INDEX IF NOT EXISTS idx_chunks_project ON session_chunks(project_root);
CREATE INDEX IF NOT EXISTS idx_chunks_session ON session_chunks(session_id);

CREATE VIRTUAL TABLE IF NOT EXISTS session_chunks_fts USING fts5(
    content,
    content=session_chunks,
    content_rowid=id,
    tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS chunks_ai AFTER INSERT ON session_chunks BEGIN
    INSERT INTO session_chunks_fts(rowid, content)
    VALUES (new.id, new.content);
END;
CREATE TRIGGER IF NOT EXISTS chunks_ad AFTER DELETE ON session_chunks BEGIN
    INSERT INTO session_chunks_fts(session_chunks_fts, rowid, content)
    VALUES ('delete', old.id, old.content);
END;

CREATE TABLE IF NOT EXISTS decision_clusters (
    id              INTEGER PRIMARY KEY,
    project_root    TEXT NOT NULL,
    service_name    TEXT,
    title           TEXT NOT NULL,
    summary         TEXT NOT NULL,
    tags            TEXT,
    primary_type    TEXT,
    decision_count  INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_clusters_project ON decision_clusters(project_root);
CREATE INDEX IF NOT EXISTS idx_clusters_service ON decision_clusters(service_name);
CREATE INDEX IF NOT EXISTS idx_clusters_updated ON decision_clusters(updated_at);

CREATE TABLE IF NOT EXISTS decision_cluster_members (
    cluster_id      INTEGER NOT NULL REFERENCES decision_clusters(id) ON DELETE CASCADE,
    decision_id     INTEGER NOT NULL REFERENCES decisions(id) ON DELETE CASCADE,
    PRIMARY KEY (cluster_id, decision_id)
);
CREATE INDEX IF NOT EXISTS idx_cluster_members_decision ON decision_cluster_members(decision_id);

CREATE VIRTUAL TABLE IF NOT EXISTS decision_clusters_fts USING fts5(
    title,
    summary,
    tags,
    content=decision_clusters,
    content_rowid=id,
    tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS decision_clusters_ai AFTER INSERT ON decision_clusters BEGIN
    INSERT INTO decision_clusters_fts(rowid, title, summary, tags)
    VALUES (new.id, new.title, new.summary, new.tags);
END;
CREATE TRIGGER IF NOT EXISTS decision_clusters_ad AFTER DELETE ON decision_clusters BEGIN
    INSERT INTO decision_clusters_fts(decision_clusters_fts, rowid, title, summary, tags)
    VALUES ('delete', old.id, old.title, old.summary, old.tags);
END;
CREATE TRIGGER IF NOT EXISTS decision_clusters_au AFTER UPDATE ON decision_clusters BEGIN
    INSERT INTO decision_clusters_fts(decision_clusters_fts, rowid, title, summary, tags)
    VALUES ('delete', old.id, old.title, old.summary, old.tags);
    INSERT INTO decision_clusters_fts(rowid, title, summary, tags)
    VALUES (new.id, new.title, new.summary, new.tags);
END;

CREATE TABLE IF NOT EXISTS project_memos (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    project_root            TEXT NOT NULL,
    service_name            TEXT,
    memo_md                 TEXT NOT NULL,
    version                 INTEGER NOT NULL DEFAULT 1,
    model                   TEXT,
    created_at              TEXT NOT NULL,
    updated_at              TEXT NOT NULL,
    last_decision_id        INTEGER,
    decisions_at_generation INTEGER NOT NULL DEFAULT 0,
    clusters_at_generation  INTEGER NOT NULL DEFAULT 0,
    estimated_tokens        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_project_memos_scope
    ON project_memos(project_root, service_name);

CREATE TABLE IF NOT EXISTS decision_reviews (
    id                       INTEGER PRIMARY KEY AUTOINCREMENT,
    decision_id              INTEGER NOT NULL REFERENCES decisions(id) ON DELETE CASCADE,
    action                   TEXT NOT NULL CHECK(action IN ('approve','reject')),
    signals_at_decision      TEXT NOT NULL,
    confidence_at_decision   REAL NOT NULL,
    reviewed_at              TEXT NOT NULL,
    reviewer                 TEXT
);
CREATE INDEX IF NOT EXISTS idx_decision_reviews_action ON decision_reviews(action);
CREATE INDEX IF NOT EXISTS idx_decision_reviews_decision ON decision_reviews(decision_id);

CREATE TABLE IF NOT EXISTS scheduler_state (
    project_root            TEXT NOT NULL,
    last_mine_at            INTEGER,
    last_cluster_at         INTEGER,
    last_memo_at            INTEGER,
    last_tune_at            INTEGER,
    last_tune_event_count   INTEGER,
    consecutive_failures    INTEGER NOT NULL DEFAULT 0,
    updated_at              TEXT NOT NULL,
    PRIMARY KEY (project_root)
);
"#;

const DECISION_COLS: &str = "id, title, content, type, project_root, service_name, symbol_id, \
    file_path, tags, valid_from, valid_until, session_id, source, confidence, git_branch, \
    review_status, created_at, updated_at, hit_count, last_hit_at";

#[derive(Debug, Clone, Default)]
pub struct DecisionInput {
    pub title: String,
    pub content: String,
    pub r#type: String,
    pub project_root: String,
    pub service_name: Option<String>,
    pub symbol_id: Option<String>,
    pub file_path: Option<String>,
    pub tags: Option<Vec<String>>,
    pub valid_from: Option<String>,
    pub session_id: Option<String>,
    pub source: Option<String>,
    pub confidence: Option<f64>,
    pub git_branch: Option<String>,
    pub review_status: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct DecisionQuery {
    pub project_root: Option<String>,
    pub service_name: Option<String>,
    pub r#type: Option<String>,
    pub symbol_id: Option<String>,
    pub file_path: Option<String>,
    pub tag: Option<String>,
    pub search: Option<String>,
    pub as_of: Option<String>,
    pub include_invalidated: bool,
    pub include_pending: bool,
    pub review_status: Option<String>,
    pub git_branch: Option<BranchFilter>,
    pub order_by: Option<String>,
    pub rank_by_provenance: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub heat_half_life_days: Option<f64>,
    pub heat_freshness_days: Option<f64>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum BranchFilter {
    All,
    NullOnly,
    Name(String),
}

pub struct DecisionDb {
    pub conn: Connection,
}

fn row_to_decision(row: &Row<'_>) -> rusqlite::Result<Value> {
    let mut map = Map::new();
    map.insert("id".into(), json!(row.get::<_, i64>(0)?));
    map.insert("title".into(), json!(row.get::<_, String>(1)?));
    map.insert("content".into(), json!(row.get::<_, String>(2)?));
    map.insert("type".into(), json!(row.get::<_, String>(3)?));
    map.insert("project_root".into(), json!(row.get::<_, String>(4)?));
    map.insert(
        "service_name".into(),
        json!(row.get::<_, Option<String>>(5)?),
    );
    map.insert("symbol_id".into(), json!(row.get::<_, Option<String>>(6)?));
    map.insert("file_path".into(), json!(row.get::<_, Option<String>>(7)?));
    map.insert("tags".into(), json!(row.get::<_, Option<String>>(8)?));
    map.insert("valid_from".into(), json!(row.get::<_, String>(9)?));
    map.insert(
        "valid_until".into(),
        json!(row.get::<_, Option<String>>(10)?),
    );
    map.insert(
        "session_id".into(),
        json!(row.get::<_, Option<String>>(11)?),
    );
    map.insert("source".into(), json!(row.get::<_, String>(12)?));
    map.insert("confidence".into(), json!(row.get::<_, f64>(13)?));
    map.insert(
        "git_branch".into(),
        json!(row.get::<_, Option<String>>(14)?),
    );
    map.insert(
        "review_status".into(),
        json!(row.get::<_, Option<String>>(15)?),
    );
    map.insert("created_at".into(), json!(row.get::<_, String>(16)?));
    map.insert("updated_at".into(), json!(row.get::<_, Option<i64>>(17)?));
    map.insert("hit_count".into(), json!(row.get::<_, i64>(18)?));
    map.insert(
        "last_hit_at".into(),
        json!(row.get::<_, Option<String>>(19)?),
    );
    Ok(Value::Object(map))
}

fn row_to_cluster(row: &Row<'_>) -> rusqlite::Result<Value> {
    let mut map = Map::new();
    map.insert("id".into(), json!(row.get::<_, i64>(0)?));
    map.insert("project_root".into(), json!(row.get::<_, String>(1)?));
    map.insert(
        "service_name".into(),
        json!(row.get::<_, Option<String>>(2)?),
    );
    map.insert("title".into(), json!(row.get::<_, String>(3)?));
    map.insert("summary".into(), json!(row.get::<_, String>(4)?));
    map.insert("tags".into(), json!(row.get::<_, Option<String>>(5)?));
    map.insert(
        "primary_type".into(),
        json!(row.get::<_, Option<String>>(6)?),
    );
    map.insert("decision_count".into(), json!(row.get::<_, i64>(7)?));
    map.insert("created_at".into(), json!(row.get::<_, String>(8)?));
    map.insert("updated_at".into(), json!(row.get::<_, i64>(9)?));
    Ok(Value::Object(map))
}

fn row_to_memo(row: &Row<'_>) -> rusqlite::Result<Value> {
    let mut map = Map::new();
    map.insert("id".into(), json!(row.get::<_, i64>(0)?));
    map.insert("project_root".into(), json!(row.get::<_, String>(1)?));
    map.insert(
        "service_name".into(),
        json!(row.get::<_, Option<String>>(2)?),
    );
    map.insert("memo_md".into(), json!(row.get::<_, String>(3)?));
    map.insert("version".into(), json!(row.get::<_, i64>(4)?));
    map.insert("model".into(), json!(row.get::<_, Option<String>>(5)?));
    map.insert("created_at".into(), json!(row.get::<_, String>(6)?));
    map.insert("updated_at".into(), json!(row.get::<_, String>(7)?));
    map.insert(
        "last_decision_id".into(),
        json!(row.get::<_, Option<i64>>(8)?),
    );
    map.insert(
        "decisions_at_generation".into(),
        json!(row.get::<_, i64>(9)?),
    );
    map.insert(
        "clusters_at_generation".into(),
        json!(row.get::<_, i64>(10)?),
    );
    map.insert("estimated_tokens".into(), json!(row.get::<_, i64>(11)?));
    Ok(Value::Object(map))
}

const MEMO_COLS: &str = "id, project_root, service_name, memo_md, version, model, created_at, \
    updated_at, last_decision_id, decisions_at_generation, clusters_at_generation, estimated_tokens";

fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |_| Ok(()),
    )
    .optional()
    .map(|row| row.is_some())
}

fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut cols = Vec::new();
    for row in rows {
        cols.push(row?);
    }
    Ok(cols)
}

impl DecisionDb {
    /// Bring legacy TS-era `decisions.db` tables up to the current column set
    /// before running the DDL/index creation (mirrors `DecisionStore.preMigrate`
    /// + `migrate` in `src/memory/decision-store.ts`).
    fn pre_migrate(conn: &Connection) -> rusqlite::Result<()> {
        if table_exists(conn, "decisions")? {
            let cols = table_columns(conn, "decisions")?;
            for (name, ddl) in [
                ("service_name", "service_name TEXT"),
                ("git_branch", "git_branch TEXT"),
                ("review_status", "review_status TEXT"),
                ("hit_count", "hit_count INTEGER NOT NULL DEFAULT 0"),
                ("last_hit_at", "last_hit_at TEXT"),
            ] {
                if !cols.iter().any(|c| c == name) {
                    conn.execute_batch(&format!("ALTER TABLE decisions ADD COLUMN {ddl}"))?;
                }
            }
        }
        if table_exists(conn, "mined_sessions")? {
            let cols = table_columns(conn, "mined_sessions")?;
            for (name, ddl) in [
                ("cursor_offset", "cursor_offset INTEGER NOT NULL DEFAULT 0"),
                ("last_size", "last_size INTEGER NOT NULL DEFAULT 0"),
                (
                    "last_modified_ms",
                    "last_modified_ms INTEGER NOT NULL DEFAULT 0",
                ),
            ] {
                if !cols.iter().any(|c| c == name) {
                    conn.execute_batch(&format!("ALTER TABLE mined_sessions ADD COLUMN {ddl}"))?;
                }
            }
        }
        Ok(())
    }

    fn migrate(conn: &Connection) -> Result<()> {
        if table_exists(conn, "decisions").map_err(TraceError::db)? {
            let cols = table_columns(conn, "decisions").map_err(TraceError::db)?;
            if !cols.iter().any(|c| c == "updated_at") {
                conn.execute_batch("ALTER TABLE decisions ADD COLUMN updated_at INTEGER;")
                    .map_err(|e| TraceError::Db(format!("decisions add updated_at failed: {e}")))?;
                // Drop the FTS update trigger around the backfill: a legacy DB
                // may have had rows but no FTS index yet, and an external-content
                // FTS 'delete' of an unindexed row corrupts the virtual table.
                conn.execute_batch("DROP TRIGGER IF EXISTS decisions_au;")
                    .map_err(TraceError::db)?;
                conn.execute(
                    "UPDATE decisions SET updated_at = strftime('%s','now')*1000 \
                     WHERE updated_at IS NULL",
                    [],
                )
                .map_err(|e| {
                    TraceError::Db(format!("decisions backfill updated_at failed: {e}"))
                })?;
                conn.execute_batch("INSERT INTO decisions_fts(decisions_fts) VALUES('rebuild');")
                    .map_err(|e| TraceError::Db(format!("decisions FTS rebuild failed: {e}")))?;
                conn.execute_batch(DECISIONS_DDL).map_err(|e| {
                    TraceError::Db(format!("decisions trigger restore failed: {e}"))
                })?;
            }
        }
        Ok(())
    }

    pub fn open() -> Result<Self> {
        let path = data_path("decisions.db");
        Self::open_at(&path)
    }

    /// Open (or create) a `decisions.db` at an explicit path — the HTTP
    /// daemon's `data_dir` can differ from the process-env `data_dir()`.
    pub fn open_at(path: &Path) -> Result<Self> {
        let conn = open_sqlite(path, true)?;
        Self::pre_migrate(&conn)
            .map_err(|e| TraceError::Db(format!("decisions pre-migrate failed: {e}")))?;
        conn.execute_batch(DECISIONS_DDL)
            .map_err(|e| TraceError::Db(format!("decisions DDL failed: {e}")))?;
        Self::migrate(&conn)?;
        Ok(Self { conn })
    }

    pub fn get_decision(&self, id: i64) -> Result<Option<Value>> {
        let sql = format!("SELECT {DECISION_COLS} FROM decisions WHERE id = ?1");
        self.conn
            .query_row(&sql, [id], row_to_decision)
            .optional()
            .map_err(TraceError::db)
    }

    pub fn find_supersedable(&self, input: &DecisionInput) -> Result<Vec<i64>> {
        if input.project_root.is_empty() {
            return Ok(Vec::new());
        }
        let canon_file = input
            .file_path
            .as_ref()
            .map(|p| relativize_under_root(p, &input.project_root));
        let mut conditions: Vec<String> = vec![
            "project_root = ?".into(),
            "type = ?".into(),
            "valid_until IS NULL".into(),
        ];
        let mut params_vec: Vec<SqlValue> = vec![
            SqlValue::Text(input.project_root.clone()),
            SqlValue::Text(input.r#type.clone()),
        ];
        if let Some(symbol) = input.symbol_id.as_ref().filter(|s| !s.is_empty()) {
            conditions.push("symbol_id = ?".into());
            params_vec.push(SqlValue::Text(symbol.clone()));
        } else if let Some(file) = canon_file.as_ref().filter(|s| !s.is_empty()) {
            conditions.push("symbol_id IS NULL".into());
            conditions.push("file_path = ?".into());
            params_vec.push(SqlValue::Text(file.clone()));
        } else {
            conditions.push("symbol_id IS NULL".into());
            conditions.push("file_path IS NULL".into());
            conditions.push("title = ?".into());
            params_vec.push(SqlValue::Text(input.title.clone()));
        }
        let sql = format!(
            "SELECT id FROM decisions WHERE {}",
            conditions.join(" AND ")
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), |row| {
                row.get::<_, i64>(0)
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn add_decision(&self, input: &DecisionInput) -> Result<Value> {
        let now = now_iso();
        let canon_file = input
            .file_path
            .as_ref()
            .map(|p| relativize_under_root(p, &input.project_root));
        // Mined/auto dedup without anchors.
        if matches!(input.source.as_deref(), Some("mined") | Some("auto"))
            && input.symbol_id.as_deref().unwrap_or("").is_empty()
            && canon_file.as_deref().unwrap_or("").is_empty()
        {
            let existing: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM decisions WHERE project_root = ?1 AND type = ?2 AND title = ?3 \
                     AND symbol_id IS NULL AND file_path IS NULL AND source IN ('mined','auto') \
                     AND valid_until IS NULL ORDER BY id LIMIT 1",
                    params![input.project_root, input.r#type, input.title],
                    |row| row.get(0),
                )
                .optional()
                .map_err(TraceError::db)?;
            if let Some(id) = existing {
                self.conn
                    .execute(
                        "UPDATE decisions SET updated_at = ?1 WHERE id = ?2",
                        params![now_ms(), id],
                    )
                    .map_err(TraceError::db)?;
                return self.get_decision(id).map(|d| d.unwrap_or(Value::Null));
            }
        }
        let tags_json = input
            .tags
            .as_ref()
            .filter(|t| !t.is_empty())
            .map(|t| serde_json::to_string(t).unwrap_or_else(|_| "[]".into()));
        self.conn
            .execute(
                "INSERT INTO decisions (title, content, type, project_root, service_name, \
                 symbol_id, file_path, tags, valid_from, session_id, source, confidence, \
                 git_branch, review_status, created_at, hit_count, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, ?)",
                params![
                    input.title,
                    input.content,
                    input.r#type,
                    input.project_root,
                    input.service_name,
                    input.symbol_id,
                    canon_file,
                    tags_json,
                    input.valid_from.clone().unwrap_or_else(|| now.clone()),
                    input.session_id,
                    input.source.clone().unwrap_or_else(|| "manual".into()),
                    input.confidence.unwrap_or(1.0),
                    input.git_branch,
                    input.review_status,
                    now,
                    now_ms(),
                ],
            )
            .map_err(TraceError::db)?;
        let id = self.conn.last_insert_rowid();
        self.get_decision(id).map(|d| d.unwrap_or(Value::Null))
    }

    pub fn add_with_supersession(&self, input: &DecisionInput) -> Result<(Value, Vec<i64>)> {
        let superseded = self.find_supersedable(input)?;
        for id in &superseded {
            let _ = self.invalidate_decision(*id, None)?;
        }
        let decision = self.add_decision(input)?;
        Ok((decision, superseded))
    }

    pub fn invalidate_decision(&self, id: i64, valid_until: Option<&str>) -> Result<bool> {
        let until = valid_until.map(str::to_string).unwrap_or_else(now_iso);
        let changes = self
            .conn
            .execute(
                "UPDATE decisions SET valid_until = ?1, updated_at = ?2 \
                 WHERE id = ?3 AND valid_until IS NULL",
                params![until, now_ms(), id],
            )
            .map_err(TraceError::db)?;
        Ok(changes > 0)
    }

    pub fn set_review_status(&self, id: i64, status: &str, reviewer: Option<&str>) -> Result<bool> {
        let changes = self
            .conn
            .execute(
                "UPDATE decisions SET review_status = ?1, updated_at = ?2 WHERE id = ?3",
                params![status, now_ms(), id],
            )
            .map_err(TraceError::db)?;
        if changes > 0 && (status == "approved" || status == "rejected") {
            if let Some(decision) = self.get_decision(id)? {
                let tags = decision
                    .get("tags")
                    .and_then(Value::as_str)
                    .and_then(parse_tags_json)
                    .unwrap_or_default();
                let signals = json!({
                    "has_code_ref": decision.get("symbol_id").is_some_and(|v| !v.is_null())
                        || decision.get("file_path").is_some_and(|v| !v.is_null()),
                    "content_length": decision.get("content").and_then(Value::as_str).map(|s| s.chars().count()).unwrap_or(0),
                    "tag_count": tags.len(),
                    "type": decision.get("type").and_then(Value::as_str).unwrap_or(""),
                    "has_service": decision.get("service_name").is_some_and(|v| !v.is_null()),
                });
                let confidence = compute_confidence(
                    decision.get("type").and_then(Value::as_str).unwrap_or(""),
                    decision
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    decision.get("symbol_id").and_then(Value::as_str),
                    decision.get("file_path").and_then(Value::as_str),
                    &tags,
                    decision.get("service_name").and_then(Value::as_str),
                );
                let action = if status == "approved" {
                    "approve"
                } else {
                    "reject"
                };
                let _ = self.conn.execute(
                    "INSERT INTO decision_reviews (decision_id, action, signals_at_decision, \
                     confidence_at_decision, reviewed_at, reviewer) VALUES (?, ?, ?, ?, ?, ?)",
                    params![
                        id,
                        action,
                        signals.to_string(),
                        confidence,
                        now_iso(),
                        reviewer,
                    ],
                );
            }
        }
        Ok(changes > 0)
    }

    pub fn record_hits(&self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let now = now_iso();
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        {
            let mut stmt = tx
                .prepare("UPDATE decisions SET hit_count = hit_count + 1, last_hit_at = ?1 WHERE id = ?2")
                .map_err(TraceError::db)?;
            for id in ids {
                stmt.execute(params![now, id]).map_err(TraceError::db)?;
            }
        }
        tx.commit().map_err(TraceError::db)?;
        Ok(())
    }

    pub fn query_decisions(&self, q: &DecisionQuery) -> Result<Vec<Value>> {
        let mut conditions: Vec<String> = Vec::new();
        let mut params_vec: Vec<SqlValue> = Vec::new();
        if let Some(root) = &q.project_root {
            conditions.push("d.project_root = ?".into());
            params_vec.push(SqlValue::Text(root.clone()));
        }
        if let Some(service) = &q.service_name {
            conditions.push("d.service_name = ?".into());
            params_vec.push(SqlValue::Text(service.clone()));
        }
        if let Some(t) = &q.r#type {
            conditions.push("d.type = ?".into());
            params_vec.push(SqlValue::Text(t.clone()));
        }
        if let Some(s) = &q.symbol_id {
            conditions.push("d.symbol_id = ?".into());
            params_vec.push(SqlValue::Text(s.clone()));
        }
        if let Some(f) = &q.file_path {
            conditions.push("d.file_path = ?".into());
            params_vec.push(SqlValue::Text(f.clone()));
        }
        if let Some(tag) = &q.tag {
            conditions.push("d.tags LIKE '%' || ? || '%'".into());
            params_vec.push(SqlValue::Text(tag.clone()));
        }
        if let Some(branch) = &q.git_branch {
            match branch {
                BranchFilter::All => {}
                BranchFilter::NullOnly => conditions.push("d.git_branch IS NULL".into()),
                BranchFilter::Name(name) => {
                    conditions.push("(d.git_branch = ? OR d.git_branch IS NULL)".into());
                    params_vec.push(SqlValue::Text(name.clone()));
                }
            }
        }
        if !q.include_invalidated {
            if let Some(as_of) = &q.as_of {
                conditions.push(
                    "d.valid_from <= ? AND (d.valid_until IS NULL OR d.valid_until > ?)".into(),
                );
                params_vec.push(SqlValue::Text(as_of.clone()));
                params_vec.push(SqlValue::Text(as_of.clone()));
            } else {
                conditions.push("d.valid_until IS NULL".into());
            }
        }
        if let Some(status) = &q.review_status {
            conditions.push("d.review_status = ?".into());
            params_vec.push(SqlValue::Text(status.clone()));
        } else if q.include_pending {
            conditions.push(
                "(d.review_status IS NULL OR d.review_status IN ('approved','pending'))".into(),
            );
        } else {
            conditions.push("(d.review_status IS NULL OR d.review_status = 'approved')".into());
        }
        // Search relevance: on the non-heat path the FTS5 query is applied
        // via a JOIN so results can be ordered by bm25 `rank` (see below);
        // the heat path keeps the plain IN filter and its own scoring.
        let mut search_safe: Option<String> = None;
        if let Some(search) = &q.search {
            let safe = escape_fts_query(search);
            if safe.is_empty() {
                return Ok(Vec::new());
            }
            if q.order_by.as_deref() == Some("heat") {
                conditions.push(
                    "d.id IN (SELECT rowid FROM decisions_fts WHERE decisions_fts MATCH ?)".into(),
                );
                params_vec.push(SqlValue::Text(safe));
            } else {
                search_safe = Some(safe);
            }
        }
        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };
        let limit = q.limit.unwrap_or(50);
        let offset = q.offset.unwrap_or(0);
        let order_by = q.order_by.as_deref().unwrap_or("recency");
        if order_by == "heat" {
            let fetch_count = (limit * 3).max(limit).min(500);
            let sql = format!(
                "SELECT {DECISION_COLS} FROM decisions d {where_clause} \
                 ORDER BY d.valid_from DESC LIMIT ?"
            );
            params_vec.push(SqlValue::Integer(fetch_count));
            let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params_from_iter(params_vec.iter()), row_to_decision)
                .map_err(TraceError::db)?;
            let mut fetched: Vec<Value> = Vec::new();
            for r in rows {
                fetched.push(r.map_err(TraceError::db)?);
            }
            let now = now_ms();
            let mut scored: Vec<(f64, Value)> = fetched
                .into_iter()
                .map(|row| {
                    let hits = row.get("hit_count").and_then(Value::as_i64).unwrap_or(0);
                    let last = row.get("last_hit_at").and_then(Value::as_str);
                    let created = row.get("created_at").and_then(Value::as_str).unwrap_or("");
                    let heat = compute_heat(
                        hits,
                        last,
                        created,
                        now,
                        q.heat_half_life_days,
                        q.heat_freshness_days,
                    ) * heat_decay_multiplier(created, last, now);
                    (heat, row)
                })
                .collect();
            scored.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| {
                        let av = a.1.get("valid_from").and_then(Value::as_str).unwrap_or("");
                        let bv = b.1.get("valid_from").and_then(Value::as_str).unwrap_or("");
                        bv.cmp(av)
                    })
            });
            let out: Vec<Value> = scored
                .into_iter()
                .skip(offset.max(0) as usize)
                .take(limit.max(0) as usize)
                .map(|(_, v)| v)
                .collect();
            return Ok(out);
        }
        let provenance = if q.rank_by_provenance == Some(false) {
            ""
        } else {
            "CASE WHEN d.source = 'manual' OR d.review_status = 'approved' THEN 0 ELSE 1 END ASC, "
        };
        let recency = if order_by == "created_at" {
            "d.created_at DESC"
        } else {
            "d.valid_from DESC"
        };
        // With a search term, FTS5 bm25 rank is the primary relevance key
        // (lower is better), then the provenance tier, then recency.
        let (sql, mut final_params) = if let Some(safe) = &search_safe {
            let sql = format!(
                "SELECT {DECISION_COLS} FROM decisions d \
                 JOIN (SELECT rowid AS rid, rank AS fts_rank FROM decisions_fts \
                       WHERE decisions_fts MATCH ?) fr ON fr.rid = d.id \
                 {where_clause} \
                 ORDER BY fr.fts_rank ASC, {provenance}{recency} LIMIT ? OFFSET ?"
            );
            let mut merged = vec![SqlValue::Text(safe.clone())];
            merged.extend(params_vec.iter().cloned());
            (sql, merged)
        } else {
            let sql = format!(
                "SELECT {DECISION_COLS} FROM decisions d {where_clause} \
                 ORDER BY {provenance}{recency} LIMIT ? OFFSET ?"
            );
            (sql, std::mem::take(&mut params_vec))
        };
        final_params.push(SqlValue::Integer(limit));
        final_params.push(SqlValue::Integer(offset));
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(final_params.iter()), row_to_decision)
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn get_timeline(
        &self,
        project_root: &str,
        symbol_id: Option<&str>,
        file_path: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        let mut conditions: Vec<&str> = vec!["project_root = ?"];
        let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
        if let Some(s) = symbol_id {
            conditions.push("symbol_id = ?");
            params_vec.push(SqlValue::Text(s.to_string()));
        }
        if let Some(f) = file_path {
            conditions.push("file_path = ?");
            params_vec.push(SqlValue::Text(f.to_string()));
        }
        let sql = format!(
            "SELECT id, title, type, valid_from, valid_until, \
             CASE WHEN valid_until IS NULL THEN 1 ELSE 0 END AS is_active \
             FROM decisions WHERE {} ORDER BY valid_from ASC LIMIT ?",
            conditions.join(" AND ")
        );
        params_vec.push(SqlValue::Integer(limit));
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), |row| {
                let mut map = Map::new();
                map.insert("id".into(), json!(row.get::<_, i64>(0)?));
                map.insert("title".into(), json!(row.get::<_, String>(1)?));
                map.insert("type".into(), json!(row.get::<_, String>(2)?));
                map.insert("valid_from".into(), json!(row.get::<_, String>(3)?));
                map.insert(
                    "valid_until".into(),
                    json!(row.get::<_, Option<String>>(4)?),
                );
                map.insert("is_active".into(), json!(row.get::<_, i64>(5)? == 1));
                Ok(Value::Object(map))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn get_stats(&self, project_root: Option<&str>) -> Result<Value> {
        let filter = if project_root.is_some() {
            " WHERE project_root = ?"
        } else {
            ""
        };
        let root_val: Vec<SqlValue> = project_root
            .map(|r| vec![SqlValue::Text(r.to_string())])
            .unwrap_or_default();
        let total: i64 = self
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM decisions{filter}"),
                params_from_iter(root_val.iter()),
                |r| r.get(0),
            )
            .map_err(TraceError::db)?;
        let active_filter = if filter.is_empty() {
            " WHERE valid_until IS NULL".to_string()
        } else {
            " WHERE project_root = ? AND valid_until IS NULL".to_string()
        };
        let active: i64 = self
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM decisions{active_filter}"),
                params_from_iter(root_val.iter()),
                |r| r.get(0),
            )
            .map_err(TraceError::db)?;
        let mut by_type = Map::new();
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT type, COUNT(*) FROM decisions{filter} GROUP BY type"
            ))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(root_val.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for r in rows {
            let (k, v) = r.map_err(TraceError::db)?;
            by_type.insert(k, json!(v));
        }
        let mut by_source = Map::new();
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT source, COUNT(*) FROM decisions{filter} GROUP BY source"
            ))
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(root_val.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for r in rows {
            let (k, v) = r.map_err(TraceError::db)?;
            by_source.insert(k, json!(v));
        }
        Ok(json!({
            "total": total,
            "active": active,
            "invalidated": total - active,
            "by_type": Value::Object(by_type),
            "by_source": Value::Object(by_source),
        }))
    }

    pub fn list_review_events(&self, project_root: Option<&str>) -> Result<Vec<Value>> {
        let where_clause = if project_root.is_some() {
            "WHERE d.project_root = ?"
        } else {
            ""
        };
        let params_vec: Vec<SqlValue> = project_root
            .map(|r| vec![SqlValue::Text(r.to_string())])
            .unwrap_or_default();
        let sql = format!(
            "SELECT r.id, r.decision_id, r.action, r.signals_at_decision, \
             r.confidence_at_decision, r.reviewed_at, r.reviewer \
             FROM decision_reviews r JOIN decisions d ON d.id = r.decision_id \
             {where_clause} ORDER BY r.id ASC LIMIT 10000"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), |row| {
                let raw_signals: String = row.get(3)?;
                let signals: Value = serde_json::from_str(&raw_signals).unwrap_or_else(|_| {
                    json!({
                        "has_code_ref": false,
                        "content_length": 0,
                        "tag_count": 0,
                        "type": "",
                        "has_service": false,
                    })
                });
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "decision_id": row.get::<_, i64>(1)?,
                    "action": row.get::<_, String>(2)?,
                    "signals": signals,
                    "confidence_at_decision": row.get::<_, f64>(4)?,
                    "reviewed_at": row.get::<_, String>(5)?,
                    "reviewer": row.get::<_, Option<String>>(6)?,
                }))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    // ── Clusters ───────────────────────────────────────────────────────

    pub fn list_clusters(
        &self,
        project_root: &str,
        service_name: Option<&str>,
        search: Option<&str>,
        order_by: &str,
        limit: i64,
    ) -> Result<Vec<Value>> {
        let mut conditions: Vec<String> = vec!["project_root = ?".into()];
        let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
        if let Some(s) = service_name {
            conditions.push("service_name = ?".into());
            params_vec.push(SqlValue::Text(s.to_string()));
        }
        if let Some(search) = search {
            let safe = escape_fts_query(search);
            if safe.is_empty() {
                return Ok(Vec::new());
            }
            conditions.push(
                "id IN (SELECT rowid FROM decision_clusters_fts WHERE decision_clusters_fts MATCH ?)"
                    .into(),
            );
            params_vec.push(SqlValue::Text(safe));
        }
        let order = match order_by {
            "title" => "ORDER BY title ASC",
            "updated_at" => "ORDER BY updated_at DESC",
            _ => "ORDER BY decision_count DESC, updated_at DESC",
        };
        let sql = format!(
            "SELECT id, project_root, service_name, title, summary, tags, primary_type, \
             decision_count, created_at, updated_at FROM decision_clusters WHERE {} {order} LIMIT ? OFFSET 0",
            conditions.join(" AND ")
        );
        params_vec.push(SqlValue::Integer(limit));
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), row_to_cluster)
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn get_cluster(&self, id: i64) -> Result<Option<Value>> {
        let sql = "SELECT id, project_root, service_name, title, summary, tags, primary_type, \
                   decision_count, created_at, updated_at FROM decision_clusters WHERE id = ?1";
        self.conn
            .query_row(sql, [id], row_to_cluster)
            .optional()
            .map_err(TraceError::db)
    }

    pub fn get_cluster_decisions(
        &self,
        cluster_id: i64,
        limit: i64,
        include_invalidated: bool,
    ) -> Result<Vec<Value>> {
        let extra = if include_invalidated {
            ""
        } else {
            "AND d.valid_until IS NULL"
        };
        let sql = format!(
            "SELECT {DECISION_COLS} FROM decisions d \
             INNER JOIN decision_cluster_members m ON m.decision_id = d.id \
             WHERE m.cluster_id = ?1 {extra} ORDER BY d.valid_from DESC LIMIT ?2"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params![cluster_id, limit], row_to_decision)
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn clusters_for_decisions(&self, decision_ids: &[i64]) -> Result<Vec<(i64, i64)>> {
        if decision_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; decision_ids.len()].join(",");
        let sql = format!(
            "SELECT decision_id, cluster_id FROM decision_cluster_members WHERE decision_id IN ({placeholders})"
        );
        let params_vec: Vec<SqlValue> = decision_ids
            .iter()
            .map(|id| SqlValue::Integer(*id))
            .collect();
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn count_clusters(&self, project_root: &str, service_name: Option<&str>) -> Result<i64> {
        let mut conditions = vec!["project_root = ?".to_string()];
        let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
        if let Some(s) = service_name {
            conditions.push("service_name = ?".into());
            params_vec.push(SqlValue::Text(s.to_string()));
        }
        let sql = format!(
            "SELECT COUNT(*) FROM decision_clusters WHERE {}",
            conditions.join(" AND ")
        );
        self.conn
            .query_row(&sql, params_from_iter(params_vec.iter()), |r| r.get(0))
            .map_err(TraceError::db)
    }

    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    pub fn create_cluster(
        &self,
        project_root: &str,
        service_name: Option<&str>,
        title: &str,
        summary: &str,
        tags: Option<&[String]>,
        primary_type: Option<&str>,
        decision_ids: &[i64],
    ) -> Result<Value> {
        let now = now_iso();
        let tags_json = tags.and_then(|t| {
            if t.is_empty() {
                None
            } else {
                serde_json::to_string(t).ok()
            }
        });
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        tx.execute(
            "INSERT INTO decision_clusters (project_root, service_name, title, summary, tags, \
             primary_type, decision_count, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                project_root,
                service_name,
                title,
                summary,
                tags_json,
                primary_type,
                decision_ids.len() as i64,
                now,
                now_ms()
            ],
        )
        .map_err(TraceError::db)?;
        let id = tx.last_insert_rowid();
        for did in decision_ids {
            tx.execute(
                "INSERT OR IGNORE INTO decision_cluster_members (cluster_id, decision_id) VALUES (?, ?)",
                params![id, did],
            )
            .map_err(TraceError::db)?;
        }
        tx.commit().map_err(TraceError::db)?;
        self.get_cluster(id).map(|c| c.unwrap_or(Value::Null))
    }

    // ── Project memos ─────────────────────────────────────────────────

    pub fn get_latest_project_memo(
        &self,
        project_root: &str,
        service_name: Option<&str>,
    ) -> Result<Option<Value>> {
        let (sql, params_vec): (String, Vec<SqlValue>) = match service_name {
            None => (
                format!(
                    "SELECT {MEMO_COLS} FROM project_memos WHERE project_root = ?1 \
                     AND service_name IS NULL ORDER BY version DESC, id DESC LIMIT 1"
                ),
                vec![SqlValue::Text(project_root.to_string())],
            ),
            Some(service) => (
                format!(
                    "SELECT {MEMO_COLS} FROM project_memos WHERE project_root = ?1 \
                     AND service_name = ?2 ORDER BY version DESC, id DESC LIMIT 1"
                ),
                vec![
                    SqlValue::Text(project_root.to_string()),
                    SqlValue::Text(service.to_string()),
                ],
            ),
        };
        self.conn
            .query_row(&sql, params_from_iter(params_vec.iter()), row_to_memo)
            .optional()
            .map_err(TraceError::db)
    }

    pub fn list_project_memos(
        &self,
        project_root: &str,
        service_name: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        let limit = limit.clamp(1, 100);
        let (sql, mut params_vec): (String, Vec<SqlValue>) = match service_name {
            None => (
                format!(
                    "SELECT {MEMO_COLS} FROM project_memos WHERE project_root = ?1 \
                     AND service_name IS NULL ORDER BY version DESC, id DESC LIMIT ?2"
                ),
                vec![SqlValue::Text(project_root.to_string())],
            ),
            Some(service) => (
                format!(
                    "SELECT {MEMO_COLS} FROM project_memos WHERE project_root = ?1 \
                     AND service_name = ?2 ORDER BY version DESC, id DESC LIMIT ?3"
                ),
                vec![
                    SqlValue::Text(project_root.to_string()),
                    SqlValue::Text(service.to_string()),
                ],
            ),
        };
        params_vec.push(SqlValue::Integer(limit));
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), row_to_memo)
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    pub fn count_decisions_since_last_memo(
        &self,
        project_root: &str,
        service_name: Option<&str>,
    ) -> Result<i64> {
        let prev = self.get_latest_project_memo(project_root, service_name)?;
        let last_id = prev
            .as_ref()
            .and_then(|m| m.get("last_decision_id"))
            .and_then(Value::as_i64);
        let mut conditions = vec!["project_root = ?".to_string(), "valid_until IS NULL".into()];
        let mut params_vec: Vec<SqlValue> = vec![SqlValue::Text(project_root.to_string())];
        if let Some(service) = service_name {
            conditions.push("service_name = ?".into());
            params_vec.push(SqlValue::Text(service.to_string()));
        }
        if let Some(last) = last_id {
            conditions.push("id > ?".into());
            params_vec.push(SqlValue::Integer(last));
        }
        let sql = format!(
            "SELECT COUNT(*) FROM decisions WHERE {}",
            conditions.join(" AND ")
        );
        self.conn
            .query_row(&sql, params_from_iter(params_vec.iter()), |r| r.get(0))
            .map_err(TraceError::db)
    }

    #[allow(dead_code)]
    #[allow(clippy::too_many_arguments)]
    pub fn save_project_memo(
        &self,
        project_root: &str,
        service_name: Option<&str>,
        memo_md: &str,
        model: Option<&str>,
        last_decision_id: Option<i64>,
        decisions_at_generation: i64,
        clusters_at_generation: i64,
        estimated_tokens: i64,
    ) -> Result<(i64, i64)> {
        let now = now_iso();
        let prev = self.get_latest_project_memo(project_root, service_name)?;
        let version = prev
            .as_ref()
            .and_then(|m| m.get("version"))
            .and_then(Value::as_i64)
            .map(|v| v + 1)
            .unwrap_or(1);
        self.conn
            .execute(
                "INSERT INTO project_memos (project_root, service_name, memo_md, version, model, \
                 created_at, updated_at, last_decision_id, decisions_at_generation, \
                 clusters_at_generation, estimated_tokens) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    project_root,
                    service_name,
                    memo_md,
                    version,
                    model,
                    now,
                    now,
                    last_decision_id,
                    decisions_at_generation,
                    clusters_at_generation,
                    estimated_tokens
                ],
            )
            .map_err(TraceError::db)?;
        let id = self.conn.last_insert_rowid();
        let service_key = service_name.unwrap_or("");
        self.conn
            .execute(
                "DELETE FROM project_memos WHERE project_root = ?1 \
                 AND COALESCE(service_name,'') = ?2 AND id NOT IN (\
                   SELECT id FROM project_memos WHERE project_root = ?1 \
                   AND COALESCE(service_name,'') = ?2 ORDER BY version DESC, id DESC LIMIT 10)",
                params![project_root, service_key],
            )
            .map_err(TraceError::db)?;
        Ok((id, version))
    }

    // ── Session mining / chunks ───────────────────────────────────────

    pub fn mined_session_count(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM mined_sessions", [], |r| r.get(0))
            .map_err(TraceError::db)
    }

    pub fn session_chunk_count(&self, project_root: Option<&str>) -> Result<i64> {
        match project_root {
            Some(root) => self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM session_chunks WHERE project_root = ?",
                    [root],
                    |r| r.get(0),
                )
                .map_err(TraceError::db),
            None => self
                .conn
                .query_row("SELECT COUNT(*) FROM session_chunks", [], |r| r.get(0))
                .map_err(TraceError::db),
        }
    }

    pub fn indexed_session_ids(&self, project_root: Option<&str>) -> Result<Vec<String>> {
        let sql = match project_root {
            Some(_) => "SELECT DISTINCT session_id FROM session_chunks WHERE project_root = ?",
            None => "SELECT DISTINCT session_id FROM session_chunks",
        };
        let mut stmt = self.conn.prepare(sql).map_err(TraceError::db)?;
        let mut out = Vec::new();
        if let Some(root) = project_root {
            let rows = stmt
                .query_map([root], |r| r.get::<_, String>(0))
                .map_err(TraceError::db)?;
            for r in rows {
                out.push(r.map_err(TraceError::db)?);
            }
        } else {
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(TraceError::db)?;
            for r in rows {
                out.push(r.map_err(TraceError::db)?);
            }
        }
        Ok(out)
    }

    pub fn is_session_indexed(&self, session_id: &str) -> Result<bool> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM session_chunks WHERE session_id = ? LIMIT 1",
                [session_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(TraceError::db)?;
        Ok(exists.is_some())
    }

    pub fn add_session_chunks(&self, chunks: &[SessionChunk]) -> Result<usize> {
        let tx = self.conn.unchecked_transaction().map_err(TraceError::db)?;
        let mut count = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR IGNORE INTO session_chunks (session_id, project_root, chunk_index, \
                     role, content, timestamp, referenced_files) VALUES (?, ?, ?, ?, ?, ?, ?)",
                )
                .map_err(TraceError::db)?;
            for c in chunks {
                let files = if c.referenced_files.is_empty() {
                    None
                } else {
                    Some(c.referenced_files.join(","))
                };
                let changes = stmt
                    .execute(params![
                        c.session_id,
                        c.project_root,
                        c.chunk_index,
                        c.role,
                        c.content,
                        c.timestamp,
                        files
                    ])
                    .map_err(TraceError::db)?;
                if changes > 0 {
                    count += 1;
                }
            }
        }
        tx.commit().map_err(TraceError::db)?;
        Ok(count)
    }

    pub fn search_sessions(
        &self,
        query: &str,
        project_root: Option<&str>,
        limit: i64,
    ) -> Result<Vec<Value>> {
        let safe = escape_fts_query(query);
        if safe.is_empty() {
            return Ok(Vec::new());
        }
        let (sql, params_vec): (String, Vec<SqlValue>) = match project_root {
            Some(root) => (
                "SELECT sc.id, sc.session_id, sc.role, sc.content, sc.timestamp, \
                 sc.referenced_files, rank FROM session_chunks_fts fts \
                 JOIN session_chunks sc ON sc.id = fts.rowid \
                 WHERE session_chunks_fts MATCH ?1 AND sc.project_root = ?2 \
                 ORDER BY rank LIMIT ?3"
                    .to_string(),
                vec![
                    SqlValue::Text(safe),
                    SqlValue::Text(root.to_string()),
                    SqlValue::Integer(limit),
                ],
            ),
            None => (
                "SELECT sc.id, sc.session_id, sc.role, sc.content, sc.timestamp, \
                 sc.referenced_files, rank FROM session_chunks_fts fts \
                 JOIN session_chunks sc ON sc.id = fts.rowid \
                 WHERE session_chunks_fts MATCH ?1 ORDER BY rank LIMIT ?2"
                    .to_string(),
                vec![SqlValue::Text(safe), SqlValue::Integer(limit)],
            ),
        };
        let mut stmt = self.conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(params_vec.iter()), |row| {
                Ok(json!({
                    "chunk_id": row.get::<_, i64>(0)?,
                    "session_id": row.get::<_, String>(1)?,
                    "role": row.get::<_, String>(2)?,
                    "content": row.get::<_, String>(3)?,
                    "timestamp": row.get::<_, String>(4)?,
                    "referenced_files": row.get::<_, Option<String>>(5)?,
                    "rank": row.get::<_, f64>(6)?,
                }))
            })
            .map_err(TraceError::db)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(TraceError::db)?);
        }
        Ok(out)
    }

    #[allow(dead_code)]
    pub fn update_session_cursor(
        &self,
        session_path: &str,
        cursor: i64,
        size: i64,
        modified_ms: i64,
        decisions_found: i64,
    ) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO mined_sessions (session_path, mined_at, decisions_found, \
                 cursor_offset, last_size, last_modified_ms) VALUES (?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(session_path) DO UPDATE SET mined_at = excluded.mined_at, \
                 decisions_found = mined_sessions.decisions_found + excluded.decisions_found, \
                 cursor_offset = excluded.cursor_offset, last_size = excluded.last_size, \
                 last_modified_ms = excluded.last_modified_ms",
                params![
                    session_path,
                    now_iso(),
                    decisions_found,
                    cursor,
                    size,
                    modified_ms
                ],
            )
            .map_err(TraceError::db)?;
        Ok(())
    }
}

pub struct SessionChunk {
    pub session_id: String,
    pub project_root: String,
    pub chunk_index: i64,
    pub role: String,
    pub content: String,
    pub timestamp: String,
    pub referenced_files: Vec<String>,
}

pub fn parse_tags_json(raw: &str) -> Option<Vec<String>> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let arr = parsed.as_array()?;
    Some(
        arr.iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
    )
}

pub fn parse_tags_strict(raw: &str) -> Option<Vec<String>> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    if !parsed.is_array() {
        return None;
    }
    Some(
        parsed
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
    )
}
