// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_changed_symbols` — map a git diff to indexed symbols.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};

use crate::tools::{Tool, ToolContext};

use super::common::{self, content_hash_matches, is_safe_git_ref, run_git};
use super::resolve;
use super::store;

const GET_CHANGED_SYMBOLS_DESCRIPTION: &str = "Map a git diff to affected symbols (functions, classes, methods), for PR review. If \"since\" is omitted, auto-detects main/master as the base. Requires git. For full branch comparison with risk assessment use compare_branches instead. Read-only. Returns JSON: { changes: [{ symbol_id, name, kind, file, changeType }], total }. Set `output_format: \"toon\"` for lossless, cheaper tabular encoding.";

pub struct GetChangedSymbolsTool;

impl Tool for GetChangedSymbolsTool {
    fn name(&self) -> &'static str {
        "get_changed_symbols"
    }

    fn description(&self) -> &'static str {
        GET_CHANGED_SYMBOLS_DESCRIPTION
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "since": {
                    "description": "Git ref to compare from (SHA, branch, tag). If omitted, auto-detects main/master merge-base",
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 256
                },
                "until": {
                    "description": "Git ref to compare to (default: HEAD)",
                    "type": "string",
                    "maxLength": 256
                },
                "include_blast_radius": {
                    "description": "Include blast radius for each changed symbol (default false)",
                    "type": "boolean"
                },
                "max_blast_depth": {
                    "description": "Max blast radius traversal depth (default 3)",
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 10
                },
                "output_format": {
                    "description": "Output format: \"json\" (default), \"markdown\" (tool-specific), \"toon\" (30-60% fewer tokens on tabular data), or \"auto\" (TOON when ≥15% smaller).",
                    "type": "string",
                    "enum": ["json", "markdown", "toon", "auto"]
                }
            }
        })
    }

    fn supports_toon(&self) -> bool {
        true
    }

    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        let args = common::require_object(args)?;
        let since = match args.get("since") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => {
                if s.is_empty() {
                    return Err(TraceError::InvalidInput("since must not be empty".into()));
                }
                if s.chars().count() > 256 {
                    return Err(TraceError::InvalidInput(
                        "since must be at most 256 characters".into(),
                    ));
                }
                Some(s.clone())
            }
            Some(_) => return Err(TraceError::InvalidInput("since must be a string".into())),
        };
        let until = common::optional_nonempty_str(args, "until", 256)?;
        let include_blast_radius =
            common::optional_bool(args, "include_blast_radius")?.unwrap_or(false);
        let max_blast_depth = common::optional_int(args, "max_blast_depth", 1, 10)?.unwrap_or(3);
        let output_format = common::optional_str_raw(args, "output_format", 32)?;
        if let Some(fmt) = &output_format {
            if !matches!(fmt.as_str(), "json" | "markdown" | "toon" | "auto") {
                return Err(TraceError::InvalidInput(format!(
                    "invalid output_format: {fmt}"
                )));
            }
        }

        let until_val = until.unwrap_or_else(|| "HEAD".to_string());
        for (name, value) in [
            ("since", since.as_deref()),
            ("until", Some(until_val.as_str())),
        ] {
            if let Some(value) = value {
                if !is_safe_git_ref(value) {
                    let rendered = serde_json::to_string(&Value::String(value.to_string()))
                        .unwrap_or_default();
                    return Err(TraceError::InvalidInput(format!(
                        "Invalid git ref for \"{name}\": {rendered}."
                    )));
                }
            }
        }

        let root = ctx.project_root.clone();
        let since_val = match since {
            Some(s) => s,
            None => detect_base_branch(&root, &until_val)?,
        };
        let range = format!("{since_val}..{until_val}");

        let diff_output = run_git(
            &root,
            &[
                "diff".into(),
                "--raw".into(),
                "--unified=0".into(),
                "--diff-filter=AMRD".into(),
                range.clone(),
            ],
            30_000,
            60 * 1024 * 1024,
        )
        .map_err(|e| TraceError::InvalidInput(format!("git diff failed: {e}")))?;

        // Preserve insertion order while allowing lookup by path.
        let mut file_statuses: Vec<(String, String)> = Vec::new();
        let mut file_status_index: HashMap<String, usize> = HashMap::new();
        let mut hunks_by_file: Vec<(String, Vec<DiffHunk>)> = Vec::new();
        let mut hunks_index: HashMap<String, usize> = HashMap::new();
        let mut current_file = String::new();
        for line in String::from_utf8_lossy(&diff_output).split('\n') {
            if let Some((file_path, status)) = parse_raw_status_line(line) {
                if let Some(idx) = file_status_index.get(&file_path) {
                    file_statuses[*idx].1 = status;
                } else {
                    file_status_index.insert(file_path.clone(), file_statuses.len());
                    file_statuses.push((file_path, status));
                }
            } else if let Some(rest) = line.strip_prefix("+++ b/") {
                current_file = rest.to_string();
            } else if line.starts_with("+++ /dev/null") {
                // Deleted-file hunks have no new-side file; never attribute
                // them to the previous file in the diff stream.
                current_file.clear();
            } else if line.starts_with("@@ ") && !current_file.is_empty() {
                if let Some((new_start, new_count)) = parse_hunk_header(line) {
                    let filter = file_status_index
                        .get(&current_file)
                        .map(|idx| file_statuses[*idx].1.clone())
                        .unwrap_or_else(|| "M".to_string());
                    let hunk = DiffHunk {
                        new_start,
                        new_count,
                        filter,
                    };
                    if let Some(idx) = hunks_index.get(&current_file) {
                        hunks_by_file[*idx].1.push(hunk);
                    } else {
                        hunks_index.insert(current_file.clone(), hunks_by_file.len());
                        hunks_by_file.push((current_file.clone(), vec![hunk]));
                    }
                }
            }
        }
        if file_statuses.is_empty() && hunks_by_file.is_empty() {
            return Ok(zero_result(&since_val, &until_val));
        }

        let conn = ctx.store.connection();
        let mut needed_paths: Vec<String> = Vec::new();
        let mut needed_seen: HashSet<String> = HashSet::new();
        for (file_path, _) in &hunks_by_file {
            if needed_seen.insert(file_path.clone()) {
                needed_paths.push(file_path.clone());
            }
        }
        for (file_path, status) in &file_statuses {
            if (status == "A" || status == "D") && needed_seen.insert(file_path.clone()) {
                needed_paths.push(file_path.clone());
            }
        }
        let mut file_rows: HashMap<String, trace_core::FileRow> = HashMap::new();
        for row in store::get_files_by_paths(conn, &needed_paths)? {
            let path = row.path.clone();
            file_rows.entry(path).or_insert(row);
        }

        // Batch all freshness blob probes for this diff into one `git
        // cat-file --batch` process (falls back to per-file `git show` when
        // the batch process itself fails).
        let mut specs: Vec<String> = Vec::new();
        let mut spec_seen: HashSet<String> = HashSet::new();
        for (file_path, _) in &hunks_by_file {
            if let Some(file) = file_rows.get(file_path) {
                if file.content_hash.as_deref().is_some_and(|h| !h.is_empty()) {
                    push_blob_spec(&until_val, file_path, &mut specs, &mut spec_seen);
                }
            }
        }
        for (file_path, status) in &file_statuses {
            if status != "A" && status != "D" {
                continue;
            }
            if let Some(file) = file_rows.get(file_path) {
                if file.content_hash.as_deref().is_some_and(|h| !h.is_empty()) {
                    let ref_name = if status == "A" {
                        until_val.as_str()
                    } else {
                        since_val.as_str()
                    };
                    push_blob_spec(ref_name, file_path, &mut specs, &mut spec_seen);
                }
            }
        }
        let blobs = if specs.is_empty() {
            Some(HashMap::new())
        } else {
            resolve::git_show_bytes_batch(&root, &specs)
        };

        let mut entries: Vec<ChangedEntry> = Vec::new();
        let mut seen_symbols: HashSet<String> = HashSet::new();
        let mut stale_files: Vec<String> = Vec::new();
        let mut stale_seen: HashSet<String> = HashSet::new();

        for (file_path, file_hunks) in &hunks_by_file {
            let Some(file) = file_rows.get(file_path) else {
                continue;
            };
            if !is_file_fresh(
                &root,
                &until_val,
                file_path,
                file.content_hash.as_deref(),
                &blobs,
            ) {
                if stale_seen.insert(file_path.clone()) {
                    stale_files.push(file_path.clone());
                }
                continue;
            }
            let symbols = store::get_symbols_by_file_byte(conn, file.id)?;
            if symbols.is_empty() {
                continue;
            }
            for hunk in file_hunks {
                let change_kind = status_to_change_kind(&hunk.filter);
                let overlapping: Vec<&trace_core::SymbolRow> = symbols
                    .iter()
                    .filter(|sym| hunk_overlaps_symbol(hunk, sym.line_start, sym.line_end))
                    .collect();
                for sym in most_specific_symbols(&overlapping) {
                    if seen_symbols.contains(&sym.symbol_id) {
                        continue;
                    }
                    seen_symbols.insert(sym.symbol_id.clone());
                    entries.push(ChangedEntry {
                        symbol_db_id: sym.id,
                        symbol_id: sym.symbol_id.clone(),
                        name: sym.name.clone(),
                        kind: sym.kind.clone(),
                        fqn: sym.fqn.clone(),
                        file: file_path.clone(),
                        change_kind: change_kind.to_string(),
                        lines_changed: hunk.new_count,
                        blast_radius: None,
                    });
                }
            }
        }

        // Added / deleted files: all symbols are added / removed.
        for (file_path, status) in &file_statuses {
            if status != "A" && status != "D" {
                continue;
            }
            let Some(file) = file_rows.get(file_path) else {
                continue;
            };
            let ref_name = if status == "A" {
                &until_val
            } else {
                &since_val
            };
            if !is_file_fresh(
                &root,
                ref_name,
                file_path,
                file.content_hash.as_deref(),
                &blobs,
            ) {
                if stale_seen.insert(file_path.clone()) {
                    stale_files.push(file_path.clone());
                }
                continue;
            }
            let symbols = store::get_symbols_by_file_byte(conn, file.id)?;
            let change_kind = if status == "A" { "added" } else { "removed" };
            for sym in without_synthetic_wrappers(&symbols) {
                if seen_symbols.contains(&sym.symbol_id) {
                    continue;
                }
                seen_symbols.insert(sym.symbol_id.clone());
                entries.push(ChangedEntry {
                    symbol_db_id: sym.id,
                    symbol_id: sym.symbol_id.clone(),
                    name: sym.name.clone(),
                    kind: sym.kind.clone(),
                    fqn: sym.fqn.clone(),
                    file: file_path.clone(),
                    change_kind: change_kind.to_string(),
                    lines_changed: sym.line_end.unwrap_or(0) - sym.line_start.unwrap_or(0),
                    blast_radius: None,
                });
            }
        }

        if include_blast_radius {
            let symbol_ids: Vec<i64> = entries.iter().map(|e| e.symbol_db_id).collect();
            let node_map = store::get_node_ids_for_symbols(conn, &symbol_ids)?;
            for entry in &mut entries {
                if let Some(node_id) = node_map.get(&entry.symbol_db_id) {
                    entry.blast_radius = Some(store::traverse_incoming_count(
                        conn,
                        *node_id,
                        max_blast_depth,
                    )?);
                }
            }
        }

        let mut summary = SummaryCounts::default();
        for entry in &entries {
            match entry.change_kind.as_str() {
                "added" => summary.added += 1,
                "modified" => summary.modified += 1,
                "removed" => summary.removed += 1,
                "renamed" => summary.renamed += 1,
                _ => {}
            }
        }

        let changed_symbols: Vec<Value> = entries
            .iter()
            .map(|entry| {
                let mut m = Map::new();
                m.insert("symbolId".into(), json!(entry.symbol_id));
                m.insert("name".into(), json!(entry.name));
                m.insert("kind".into(), json!(entry.kind));
                // encodeResponse(json) does NOT strip nulls for this tool:
                // `fqn` appears as explicit `null` when absent.
                m.insert("fqn".into(), json!(entry.fqn));
                m.insert("file".into(), json!(entry.file));
                m.insert("changeKind".into(), json!(entry.change_kind));
                m.insert("linesChanged".into(), json!(entry.lines_changed));
                if let Some(blast) = entry.blast_radius {
                    m.insert("blastRadius".into(), json!(blast));
                }
                Value::Object(m)
            })
            .collect();

        let payload = json!({
            "since": since_val,
            "until": until_val,
            "changedFiles": file_statuses.len(),
            "changedSymbols": changed_symbols,
            "summary": {
                "added": summary.added,
                "modified": summary.modified,
                "removed": summary.removed,
                "renamed": summary.renamed,
            },
            "staleFiles": stale_files,
        });
        Ok(payload)
    }
}

#[derive(Default)]
struct SummaryCounts {
    added: i64,
    modified: i64,
    removed: i64,
    renamed: i64,
}

struct ChangedEntry {
    symbol_db_id: i64,
    symbol_id: String,
    name: String,
    kind: String,
    fqn: Option<String>,
    file: String,
    change_kind: String,
    lines_changed: i64,
    blast_radius: Option<i64>,
}

struct DiffHunk {
    new_start: i64,
    new_count: i64,
    filter: String,
}

fn zero_result(since: &str, until: &str) -> Value {
    json!({
        "since": since,
        "until": until,
        "changedFiles": 0,
        "changedSymbols": [],
        "summary": { "added": 0, "modified": 0, "removed": 0, "renamed": 0 },
        "staleFiles": [],
    })
}

fn status_to_change_kind(status: &str) -> &'static str {
    match status {
        "A" => "added",
        "D" => "removed",
        "R" => "renamed",
        _ => "modified",
    }
}

fn detect_base_branch(root: &Path, until: &str) -> Result<String> {
    if !is_safe_git_ref(until) {
        return Err(TraceError::InvalidInput(format!(
            "Invalid \"until\" ref: {}.",
            serde_json::to_string(&Value::String(until.to_string())).unwrap_or_default()
        )));
    }
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(out) = run_git(
        root,
        &[
            "symbolic-ref".into(),
            "--quiet".into(),
            "--short".into(),
            "refs/remotes/origin/HEAD".into(),
        ],
        5_000,
        1024 * 1024,
    ) {
        let v = String::from_utf8_lossy(&out).trim().to_string();
        if !v.is_empty() {
            candidates.push(v);
        }
    }
    if let Ok(out) = run_git(
        root,
        &[
            "rev-parse".into(),
            "--abbrev-ref".into(),
            "--symbolic-full-name".into(),
            "@{upstream}".into(),
        ],
        5_000,
        1024 * 1024,
    ) {
        let v = String::from_utf8_lossy(&out).trim().to_string();
        if !v.is_empty() {
            candidates.push(v);
        }
    }
    candidates.push("main".to_string());
    candidates.push("master".to_string());

    let mut tried: Vec<String> = Vec::new();
    for candidate in candidates {
        if !is_safe_git_ref(&candidate) || tried.contains(&candidate) {
            continue;
        }
        tried.push(candidate.clone());
        if let Ok(out) = run_git(
            root,
            &["merge-base".into(), candidate, until.to_string()],
            10_000,
            1024 * 1024,
        ) {
            let merge_base = String::from_utf8_lossy(&out).trim().to_string();
            if !merge_base.is_empty() {
                return Ok(merge_base);
            }
        }
    }
    let tried_str = if tried.is_empty() {
        "none".to_string()
    } else {
        tried
            .iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", ")
    };
    Err(TraceError::InvalidInput(format!(
        "Cannot auto-detect base branch (tried {tried_str}). Please provide an explicit \"since\" ref or set git.defaultBaseBranch in config."
    )))
}

fn is_file_fresh(
    root: &Path,
    ref_name: &str,
    file_path: &str,
    stored: Option<&str>,
    blobs: &Option<HashMap<String, Option<Vec<u8>>>>,
) -> bool {
    let Some(stored) = stored else { return true };
    if stored.is_empty() {
        return true;
    }
    let spec = format!("{ref_name}:{file_path}");
    if let Some(map) = blobs {
        if let Some(entry) = map.get(&spec) {
            return match entry {
                Some(bytes) => content_hash_matches(stored, bytes),
                None => false,
            };
        }
    }
    let Some(blob) = resolve::git_show_bytes(root, ref_name, file_path) else {
        return false;
    };
    content_hash_matches(stored, &blob)
}

fn push_blob_spec(
    ref_name: &str,
    file_path: &str,
    specs: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    let spec = format!("{ref_name}:{file_path}");
    if seen.insert(spec.clone()) {
        specs.push(spec);
    }
}

/// Parse one `git diff --raw` status header:
/// `:<old-mode> <new-mode> <old-sha> <new-sha> <status>\t<path>[\t<new-path>]`.
fn parse_raw_status_line(line: &str) -> Option<(String, String)> {
    if !line.starts_with(':') {
        return None;
    }
    let mut parts = line.split('\t');
    let meta = parts.next()?;
    let status_token = meta.rsplit(' ').next()?;
    let status = status_token.chars().next()?.to_string();
    let path = if status == "R" || status == "C" {
        parts.nth(1)?
    } else {
        parts.next()?
    };
    Some((path.to_string(), status))
}

fn is_synthetic_wrapper(sym: &trace_core::SymbolRow) -> bool {
    if sym.symbol_id.contains("::__module__#") || sym.symbol_id.contains("::<module>#") {
        return true;
    }
    sym.metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|v| v.get("synthetic").and_then(Value::as_bool))
        == Some(true)
}

/// Overlap between a hunk's new-side range and a symbol's inclusive lines.
///
/// The endpoint is `new_start + new_count` (one past the last new-side line),
/// matching the TS reference and the conformance replay baseline. For pure
/// deletions (`new_count == 0`) this reduces to a point overlap at
/// `new_start`, so deleting lines inside a symbol still reports that symbol.
fn hunk_overlaps_symbol(hunk: &DiffHunk, sym_start: Option<i64>, sym_end: Option<i64>) -> bool {
    let sym_start = sym_start.unwrap_or(0);
    let sym_end = sym_end.unwrap_or(sym_start);
    let hunk_end = hunk.new_start + hunk.new_count;
    sym_start <= hunk_end && sym_end >= hunk.new_start
}

/// Drop symbols that enclose another overlapping symbol: a hunk inside a
/// method overlaps the method, its class and any module wrapper, but only the
/// method actually changed. Equal spans prefer the non-wrapper, then input
/// order (mirrors `mostSpecificSymbols` in changed-symbols.ts).
fn most_specific_symbols<'a>(
    symbols: &[&'a trace_core::SymbolRow],
) -> Vec<&'a trace_core::SymbolRow> {
    // Precompute spans + synthetic-wrapper flags once instead of re-parsing
    // metadata inside the O(n^2) containment scan.
    let spans: Vec<(i64, i64, bool)> = symbols
        .iter()
        .map(|sym| {
            let start = sym.line_start.unwrap_or(0);
            let end = sym.line_end.unwrap_or(start);
            (start, end, is_synthetic_wrapper(sym))
        })
        .collect();
    symbols
        .iter()
        .enumerate()
        .filter(|(idx, _)| {
            let (start, end, wrapper) = spans[*idx];
            !symbols.iter().enumerate().any(|(oi, _)| {
                if oi == *idx {
                    return false;
                }
                let (o_start, o_end, other_wrapper) = spans[oi];
                if !(start <= o_start && end >= o_end) {
                    return false;
                }
                if start < o_start || end > o_end {
                    return true;
                }
                if other_wrapper != wrapper {
                    return !other_wrapper;
                }
                oi < *idx
            })
        })
        .map(|(_, sym)| *sym)
        .collect()
}

/// Added/deleted files changed in full; drop only the synthetic whole-file
/// wrapper (falling back to all symbols when only wrappers exist).
fn without_synthetic_wrappers(symbols: &[trace_core::SymbolRow]) -> Vec<&trace_core::SymbolRow> {
    let real: Vec<&trace_core::SymbolRow> = symbols
        .iter()
        .filter(|sym| !is_synthetic_wrapper(sym))
        .collect();
    if real.is_empty() {
        symbols.iter().collect()
    } else {
        real
    }
}

/// Parse `@@ -a[,b] +c[,d] @@ ...` → (c, d or 1).
fn parse_hunk_header(line: &str) -> Option<(i64, i64)> {
    let rest = line.strip_prefix("@@ -")?;
    let plus = rest.find(" +")?;
    let tail = &rest[plus + 2..];
    let chars: Vec<char> = tail.chars().collect();
    let mut i = 0;
    let mut start_str = String::new();
    while i < chars.len() && chars[i].is_ascii_digit() {
        start_str.push(chars[i]);
        i += 1;
    }
    if start_str.is_empty() {
        return None;
    }
    let new_start: i64 = start_str.parse().ok()?;
    let mut new_count = 1i64;
    if i < chars.len() && chars[i] == ',' {
        i += 1;
        let mut count_str = String::new();
        while i < chars.len() && chars[i].is_ascii_digit() {
            count_str.push(chars[i]);
            i += 1;
        }
        if !count_str.is_empty() {
            new_count = count_str.parse().ok()?;
        }
    }
    Some((new_start, new_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn sym(
        symbol_id: &str,
        name: &str,
        kind: &str,
        line_start: i64,
        line_end: i64,
        metadata: Option<&str>,
    ) -> trace_core::SymbolRow {
        trace_core::SymbolRow {
            id: 1,
            file_id: 1,
            symbol_id: symbol_id.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
            fqn: None,
            parent_id: None,
            signature: None,
            summary: None,
            byte_start: 0,
            byte_end: 0,
            line_start: Some(line_start),
            line_end: Some(line_end),
            metadata: metadata.map(str::to_string),
            cyclomatic: None,
            max_nesting: None,
            param_count: None,
        }
    }

    #[test]
    fn most_specific_drops_enclosing_symbols_and_prefers_non_wrapper_on_equal_span() {
        let wrapper = sym(
            "src/a.ts::__module__#namespace",
            "__module__:a",
            "namespace",
            1,
            50,
            Some(r#"{"synthetic":true}"#),
        );
        let class = sym("src/a.ts::Auth#class", "Auth", "class", 5, 30, None);
        let method = sym(
            "src/a.ts::Auth::login#method",
            "login",
            "method",
            10,
            14,
            None,
        );
        let rows = [&wrapper, &class, &method];
        let specific = most_specific_symbols(&rows);
        assert_eq!(specific.len(), 1);
        assert_eq!(specific[0].symbol_id, "src/a.ts::Auth::login#method");

        // Equal span: the non-wrapper wins even when listed later.
        let wrapper_same = sym(
            "src/b.ts::__module__#namespace",
            "__module__:b",
            "namespace",
            1,
            3,
            None,
        );
        let real = sym("src/b.ts::only#function", "only", "function", 1, 3, None);
        let rows = [&wrapper_same, &real];
        let specific = most_specific_symbols(&rows);
        assert_eq!(specific.len(), 1);
        assert_eq!(specific[0].symbol_id, "src/b.ts::only#function");
    }

    #[test]
    fn raw_status_lines_parse_added_deleted_modified_and_renamed() {
        assert_eq!(
            parse_raw_status_line(":000000 100644 0000000 d5f7fc3 A\tadd.txt"),
            Some(("add.txt".to_string(), "A".to_string()))
        );
        assert_eq!(
            parse_raw_status_line(":100644 000000 286c5f5 0000000 D\tdel.txt"),
            Some(("del.txt".to_string(), "D".to_string()))
        );
        assert_eq!(
            parse_raw_status_line(":100644 100644 422c2b7 422c2b7 R100\told.txt\tnew.txt"),
            Some(("new.txt".to_string(), "R".to_string()))
        );
        assert_eq!(
            parse_raw_status_line(":100644 100644 abcdef1 abcdef2 M\tpath with space.ts"),
            Some(("path with space.ts".to_string(), "M".to_string()))
        );
        assert_eq!(parse_raw_status_line("+++ b/src/auth.ts"), None);
        assert_eq!(parse_raw_status_line("@@ -1 +1 @@"), None);
    }

    #[test]
    fn without_synthetic_wrappers_filters_wrappers_but_falls_back_when_only_wrappers() {
        let wrapper = sym(
            "src/a.ts::__module__#namespace",
            "__module__:a",
            "namespace",
            1,
            50,
            None,
        );
        let synthetic = sym(
            "src/a.ts::Note#namespace",
            "Note",
            "namespace",
            1,
            50,
            Some(r#"{"synthetic":true}"#),
        );
        let real = sym("src/a.ts::real#function", "real", "function", 2, 5, None);
        let rows = [wrapper.clone(), synthetic.clone(), real.clone()];
        let kept = without_synthetic_wrappers(&rows);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].symbol_id, "src/a.ts::real#function");

        let only_wrappers = [wrapper, synthetic];
        let kept = without_synthetic_wrappers(&only_wrappers);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn hunk_overlap_keeps_point_overlap_for_pure_deletions_and_legacy_endpoint() {
        // Pure deletion: `@@ -10 +9,0 @@` marks a point at new line 9.
        let pure_delete = DiffHunk {
            new_start: 9,
            new_count: 0,
            filter: "M".to_string(),
        };
        assert!(hunk_overlaps_symbol(&pure_delete, Some(5), Some(19)));
        assert!(hunk_overlaps_symbol(&pure_delete, Some(9), Some(9)));
        assert!(!hunk_overlaps_symbol(&pure_delete, Some(10), Some(19)));

        // Positive count keeps the TS/replay-pinned endpoint `new_start + new_count`.
        let hunk = DiffHunk {
            new_start: 10,
            new_count: 2,
            filter: "M".to_string(),
        };
        assert!(hunk_overlaps_symbol(&hunk, Some(5), Some(10)));
        assert!(hunk_overlaps_symbol(&hunk, Some(11), Some(15)));
        assert!(hunk_overlaps_symbol(&hunk, Some(12), Some(15)));
        assert!(!hunk_overlaps_symbol(&hunk, Some(13), Some(15)));
    }
}
