// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared regex/table extraction helpers — the Rust counterpart of
//! `src/indexer/plugins/language/regex-base.ts`.
//!
//! The Rust `regex` crate has no backreferences/lookaround; every template
//! plugin uses only simple capture patterns (or filters matches in code where
//! the TS pattern used lookbehind).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;
use serde_json::Value;
use trace_core::{ExtractedSymbol, ImportRef, Result, TraceError};

/// Cache of compiled regexes for dynamically constructed patterns.
///
/// Stored behind an `Arc` so cache hits only bump a refcount: cloning a
/// `regex::Regex` itself rebuilds its internal search pool, which made every
/// cached lookup pay a fresh first-search cache build.
static DYNAMIC_REGEX_CACHE: LazyLock<Mutex<HashMap<String, Arc<Regex>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Cache of compiled regexes for literal patterns, keyed by pattern text.
static STATIC_REGEX_CACHE: LazyLock<Mutex<HashMap<&'static str, &'static Regex>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Compile a literal pattern once per process and return a leaked static
/// handle. The returned `Result` keeps the same `.expect/.unwrap/.ok()?`
/// call-site contract as `Regex::new`.
pub(crate) fn static_regex(
    pattern: &'static str,
) -> std::result::Result<&'static Regex, regex::Error> {
    let mut cache = STATIC_REGEX_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(re) = cache.get(pattern) {
        return Ok(*re);
    }
    let re: &'static Regex = Box::leak(Box::new(Regex::new(pattern)?));
    cache.insert(pattern, re);
    Ok(re)
}

/// Compile (or reuse) a regex for a dynamically constructed pattern.
pub(crate) fn cached_regex(pattern: &str) -> std::result::Result<Arc<Regex>, regex::Error> {
    // Bound retained regex programs for dynamically built patterns: the cache
    // is process-global and long-lived daemons keep it after indexing.
    const MAX_CACHED_PATTERNS: usize = 256;
    let mut cache = DYNAMIC_REGEX_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(re) = cache.get(pattern) {
        return Ok(Arc::clone(re));
    }
    let re = Arc::new(Regex::new(pattern)?);
    if cache.len() >= MAX_CACHED_PATTERNS {
        // Patterns from input-derived names must not grow the cache forever;
        // clearing only drops cached compiled programs, never behavior.
        cache.clear();
        cache.shrink_to_fit();
    }
    cache.insert(pattern.to_string(), Arc::clone(&re));
    Ok(re)
}

/// One declarative symbol pattern (`kind` + regex + optional metadata).
///
/// Capture group 1 is the symbol name, matching `SymbolPattern.nameGroup`
/// default in the TS `regex-base`.
pub struct SymbolPattern<'a> {
    pub kind: &'a str,
    pub pattern: &'a str,
    pub meta: Option<Value>,
}

/// One declarative import pattern (capture group 1 is the specifier).
pub struct ImportPattern<'a> {
    pub pattern: &'a str,
}

/// Byte offsets where each line starts (`[0]` always present).
pub fn line_index(source: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (i, b) in source.bytes().enumerate() {
        if b == b'\n' {
            starts.push(i + 1);
        }
    }
    starts
}

/// 1-based line number for a byte offset (binary search, mirrors `lineAtFast`).
pub fn line_at(line_starts: &[usize], offset: usize) -> i64 {
    line_starts.partition_point(|&start| start <= offset) as i64
}

/// First line of a match, cut at a trailing body opener and truncated to
/// `max_len` chars with an ellipsis (mirrors `extractSignature`).
pub fn extract_signature(text: &str, max_len: usize) -> String {
    let first_line = text.lines().next().unwrap_or("").trim();
    let sig = match first_line.rfind('{') {
        Some(idx) if idx > 0 => first_line[..idx].trim(),
        _ => first_line,
    };
    if sig.chars().count() > max_len {
        let truncated: String = sig.chars().take(max_len).collect();
        format!("{truncated}…")
    } else {
        sig.to_string()
    }
}

fn compile(pattern: &str) -> Result<Arc<Regex>> {
    cached_regex(pattern).map_err(|e| TraceError::Parse(format!("invalid regex {pattern:?}: {e}")))
}

/// Append symbols for every `SymbolPattern`, deduplicated by `symbol_id`
/// across patterns and any symbols already in `symbols`.
pub fn collect_symbols(
    path: &str,
    source: &str,
    line_starts: &[usize],
    patterns: &[SymbolPattern<'_>],
    symbols: &mut Vec<ExtractedSymbol>,
) -> Result<()> {
    let mut seen: HashSet<String> = symbols.iter().map(|s| s.symbol_id.clone()).collect();
    for pat in patterns {
        let re = compile(pat.pattern)?;
        for caps in re.captures_iter(source) {
            let Some(name) = caps.get(1) else { continue };
            let name = name.as_str();
            if name.is_empty() {
                continue;
            }
            let whole = caps.get(0).expect("capture 0 always exists");
            let symbol_id = trace_core::make_symbol_id(path, name, pat.kind);
            if !seen.insert(symbol_id.clone()) {
                continue;
            }
            let metadata = pat.meta.as_ref().map(|meta| {
                let mut map = serde_json::Map::new();
                if let Value::Object(extra) = meta {
                    for (k, v) in extra {
                        map.insert(k.clone(), v.clone());
                    }
                }
                Value::Object(map)
            });
            symbols.push(ExtractedSymbol {
                symbol_id,
                name: name.to_string(),
                kind: pat.kind.to_string(),
                fqn: Some(name.to_string()),
                parent_index: None,
                signature: Some(extract_signature(whole.as_str(), 120)),
                byte_start: whole.start(),
                byte_end: whole.end(),
                line_start: line_at(line_starts, whole.start()),
                line_end: line_at(line_starts, whole.end()),
                metadata,
            });
        }
    }
    Ok(())
}

/// Append `ImportRef`s for every `ImportPattern` (capture group 1).
pub fn collect_imports(
    source: &str,
    line_starts: &[usize],
    patterns: &[ImportPattern<'_>],
    imports: &mut Vec<ImportRef>,
) -> Result<()> {
    for pat in patterns {
        let re = compile(pat.pattern)?;
        for caps in re.captures_iter(source) {
            let Some(module) = caps.get(1) else { continue };
            let specifier = module.as_str().trim();
            if specifier.is_empty() {
                continue;
            }
            let whole = caps.get(0).expect("capture 0 always exists");
            imports.push(ImportRef {
                specifier: specifier.to_string(),
                line: line_at(line_starts, whole.start()),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_numbers_match_ts_line_at() {
        let source = "a\nbb\nccc";
        let starts = line_index(source);
        assert_eq!(line_at(&starts, 0), 1);
        assert_eq!(line_at(&starts, 1), 1);
        assert_eq!(line_at(&starts, 2), 2);
        assert_eq!(line_at(&starts, 5), 3);
        assert_eq!(line_at(&starts, source.len()), 3);
    }

    #[test]
    fn signature_strips_body_opener_and_truncates() {
        assert_eq!(extract_signature("fn foo() { body", 120), "fn foo()");
        assert_eq!(extract_signature("  short  \nnext", 120), "short");
        let long = "x".repeat(150);
        assert_eq!(
            extract_signature(&long, 120),
            format!("{}…", "x".repeat(120))
        );
    }

    #[test]
    fn regex_caches_reuse_compiled_programs() {
        let first = static_regex(r"foo\d+").expect("valid literal regex");
        let second = static_regex(r"foo\d+").expect("valid literal regex");
        assert!(std::ptr::eq(first, second));
        assert!(first.is_match("foo42"));
        assert!(static_regex(r"(").is_err());

        let dynamic = format!("{}{}", "bar", r"\d+");
        let a = cached_regex(&dynamic).expect("valid dynamic regex");
        let b = cached_regex(&dynamic).expect("valid dynamic regex");
        assert!(Arc::ptr_eq(&a, &b));
        assert!(a.is_match("bar7"));
        assert!(b.is_match("bar7"));
        assert!(cached_regex(r"(").is_err());
    }
}
