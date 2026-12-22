// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Path normalization, file/symbol resolution and source extraction shared by
//! the navigation tools (ports of `resolve.ts`, `security.ts`, the file
//! repository lookup and `source-reader.ts`).

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use trace_core::{FileRow, Result, SymbolRow, TraceError};

use super::common::run_git;
use super::store;

const GITIGNORED_NOTICE: &str = "[content hidden — file is gitignored]";
const MAX_CANDIDATES: usize = 5;

#[derive(Debug, Clone)]
pub struct FoundSymbol {
    pub symbol: SymbolRow,
    pub file: FileRow,
}

#[derive(Debug, Clone)]
pub enum FlexResolution {
    Found(Box<FoundSymbol>),
    Ambiguous { candidates: Vec<String> },
    Miss,
}

pub fn is_absolute_path_like(p: &str) -> bool {
    let bytes = p.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if bytes[0] == b'/' || bytes[0] == b'\\' {
        return true;
    }
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'/' || bytes[2] == b'\\')
}

fn basename(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Map a caller-supplied path to the project-relative spelling the index stores.
pub fn normalize_to_project_relative(file_path: &str, root: &Path) -> String {
    if file_path.is_empty() {
        return String::new();
    }
    let abs_root = trace_core::normalize_abs(root);
    let mut target = file_path.to_string();
    if !is_absolute_path_like(file_path) {
        let base = basename(&abs_root);
        let forward = file_path.replace('\\', "/");
        if !base.is_empty() && forward.starts_with(&format!("{base}/")) {
            let stripped = &forward[base.len() + 1..];
            let original_cand = trace_core::normalize_abs(&abs_root.join(file_path));
            let stripped_cand = trace_core::normalize_abs(&abs_root.join(stripped));
            if !original_cand.exists() && stripped_cand.exists() {
                target = stripped.to_string();
            }
        }
    }
    let joined = if Path::new(&target).is_absolute() {
        PathBuf::from(&target)
    } else {
        abs_root.join(&target)
    };
    let resolved = trace_core::normalize_abs(&joined);
    match resolved.strip_prefix(&abs_root) {
        Ok(rel) => {
            if rel.as_os_str().is_empty() {
                target
            } else {
                rel.to_string_lossy().replace('\\', "/")
            }
        }
        Err(_) => file_path.to_string(),
    }
}

/// Lexical path confinement check (mirrors `validatePath`).
pub fn path_is_confined(file_path: &str, root: &Path) -> bool {
    let root_abs = trace_core::normalize_abs(root);
    let joined = if Path::new(file_path).is_absolute() {
        PathBuf::from(file_path)
    } else {
        root_abs.join(file_path)
    };
    let resolved = trace_core::normalize_abs(&joined);
    resolved == root_abs || resolved.starts_with(&root_abs)
}

/// `Store.resolveFile`: exact, normalized exact, unique suffix, absolute tail.
pub fn resolve_file(conn: &Connection, path: &str) -> Result<Option<FileRow>> {
    let exact = store::get_files_by_paths(conn, &[path.to_string()])?;
    if let Some(row) = exact.into_iter().next() {
        return Ok(Some(row));
    }
    let normalized = if let Some(rest) = path.strip_prefix("./") {
        rest.to_string()
    } else if let Some(rest) = path.strip_prefix('/') {
        rest.to_string()
    } else {
        path.to_string()
    };
    if normalized.is_empty() {
        return Ok(None);
    }
    if normalized != path {
        let rows = store::get_files_by_paths(conn, std::slice::from_ref(&normalized))?;
        if let Some(row) = rows.into_iter().next() {
            return Ok(Some(row));
        }
    }
    if let Some(hit) = resolve_suffix_unique(conn, &normalized)? {
        return Ok(Some(hit));
    }
    if is_absolute_path_like(path) {
        let segs: Vec<&str> = normalized
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .collect();
        for i in 1..segs.len() {
            let tail = segs[i..].join("/");
            let rows = store::get_files_by_paths(conn, std::slice::from_ref(&tail))?;
            if let Some(row) = rows.into_iter().next() {
                return Ok(Some(row));
            }
            if let Some(hit) = resolve_suffix_unique(conn, &tail)? {
                return Ok(Some(hit));
            }
        }
    }
    Ok(None)
}

fn resolve_suffix_unique(conn: &Connection, suffix: &str) -> Result<Option<FileRow>> {
    let pattern = format!("%/{}", store::escape_like(suffix));
    let sql = "SELECT f.id, f.path, f.language, f.framework_role, f.status, f.content_hash, \
        f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms \
        FROM files f WHERE f.path LIKE ?1 ESCAPE '\\' LIMIT 2";
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([pattern], |r| store::map_file(r, 0))
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    if out.len() == 1 {
        Ok(out.into_iter().next())
    } else {
        Ok(None)
    }
}

fn with_file(conn: &Connection, sym: Option<SymbolRow>) -> Result<Option<FoundSymbol>> {
    let Some(symbol) = sym else { return Ok(None) };
    let files = store::get_files_by_ids(conn, &[symbol.file_id])?;
    let Some(file) = files.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some(FoundSymbol { symbol, file }))
}

/// Cascading flexible symbol resolution (exact id → exact fqn → bare unique
/// name → dotted fqn → `file::Name#kind` → kind-less `file::Name`).
pub fn resolve_symbol_flexible(
    conn: &Connection,
    root: Option<&Path>,
    input: &str,
) -> Result<FlexResolution> {
    if let Some(hit) = with_file(conn, store::get_symbol_by_symbol_id(conn, input)?)? {
        return Ok(FlexResolution::Found(Box::new(hit)));
    }
    if let Some(hit) = with_file(conn, store::get_symbol_by_fqn_one(conn, input)?)? {
        return Ok(FlexResolution::Found(Box::new(hit)));
    }

    let Some(sep) = input.find("::") else {
        // Bare name path.
        let matches = store::get_symbols_by_name(conn, input, MAX_CANDIDATES + 1)?;
        if matches.len() == 1 {
            return Ok(match with_file(conn, matches.into_iter().next())? {
                Some(hit) => FlexResolution::Found(Box::new(hit)),
                None => FlexResolution::Miss,
            });
        }
        if matches.len() > 1 {
            return Ok(FlexResolution::Ambiguous {
                candidates: matches
                    .iter()
                    .take(MAX_CANDIDATES)
                    .map(|m| m.symbol_id.clone())
                    .collect(),
            });
        }
        if input.contains('.') {
            let method_name = input.rsplit('.').next().unwrap_or(input);
            let sub = store::get_symbols_by_name(conn, method_name, MAX_CANDIDATES + 1)?;
            let dotted_to_cc = input.replace('.', "::");
            let filtered: Vec<SymbolRow> = sub
                .into_iter()
                .filter(|m| {
                    m.fqn.as_deref() == Some(input)
                        || m.fqn
                            .as_deref()
                            .map(|fqn| input.ends_with(&format!(".{fqn}")))
                            .unwrap_or(false)
                        || m.symbol_id.contains(&format!("::{dotted_to_cc}"))
                })
                .collect();
            if filtered.len() == 1 {
                if let Some(hit) = with_file(conn, filtered.into_iter().next())? {
                    return Ok(FlexResolution::Found(Box::new(hit)));
                }
            } else if filtered.len() > 1 {
                return Ok(FlexResolution::Ambiguous {
                    candidates: filtered
                        .iter()
                        .take(MAX_CANDIDATES)
                        .map(|m| m.symbol_id.clone())
                        .collect(),
                });
            }
        }
        return Ok(FlexResolution::Miss);
    };

    let raw_file_part = &input[..sep];
    let rest = &input[sep + 2..];
    let file_part = match root {
        Some(root) => {
            let folded = normalize_to_project_relative(raw_file_part, root);
            if folded != raw_file_part {
                folded
            } else {
                raw_file_part.to_string()
            }
        }
        None => raw_file_part.to_string(),
    };

    if let Some((name_part, kind_part)) = rest.split_once('#') {
        let mut name_variants = vec![name_part.to_string()];
        if name_part.contains('.') {
            name_variants.push(name_part.replace('.', "::"));
        }
        let mut test_files = vec![file_part.clone()];
        if file_part != raw_file_part {
            test_files.push(raw_file_part.to_string());
        }
        let file_row = match resolve_file(conn, &file_part)? {
            Some(r) => Some(r),
            None if file_part != raw_file_part => resolve_file(conn, raw_file_part)?,
            None => None,
        };
        if let Some(row) = file_row {
            if !test_files.contains(&row.path) {
                test_files.push(row.path);
            }
        }
        for f in &test_files {
            for n in &name_variants {
                let candidate_id = format!("{f}::{n}#{kind_part}");
                if let Some(hit) =
                    with_file(conn, store::get_symbol_by_symbol_id(conn, &candidate_id)?)?
                {
                    return Ok(FlexResolution::Found(Box::new(hit)));
                }
            }
        }
        return Ok(FlexResolution::Miss);
    }

    // Kind-less `file::Name`.
    let file_row = match resolve_file(conn, &file_part)? {
        Some(r) => Some(r),
        None if file_part != raw_file_part => resolve_file(conn, raw_file_part)?,
        None => None,
    };
    let effective_file = file_row.map(|r| r.path).unwrap_or(file_part);
    let mut rest_variants = vec![rest.to_string()];
    if rest.contains('.') {
        rest_variants.push(rest.replace('.', "::"));
    }
    for r in &rest_variants {
        let prefix = format!("{effective_file}::{r}");
        let candidates = store::get_symbols_by_id_prefix(conn, &prefix, MAX_CANDIDATES + 1)?;
        if candidates.len() == 1 {
            if let Some(hit) = with_file(conn, candidates.into_iter().next())? {
                return Ok(FlexResolution::Found(Box::new(hit)));
            }
        } else if candidates.len() > 1 {
            return Ok(FlexResolution::Ambiguous {
                candidates: candidates
                    .iter()
                    .take(MAX_CANDIDATES)
                    .map(|m| m.symbol_id.clone())
                    .collect(),
            });
        }
    }
    Ok(FlexResolution::Miss)
}

/// Legacy single-result resolver used by get_change_impact.
pub fn resolve_symbol_input(
    conn: &Connection,
    root: Option<&Path>,
    symbol_id: Option<&str>,
    fqn: Option<&str>,
) -> Result<Option<FoundSymbol>> {
    let input = symbol_id.or(fqn);
    let Some(input) = input else { return Ok(None) };
    if input.is_empty() {
        return Ok(None);
    }
    match resolve_symbol_flexible(conn, root, input)? {
        FlexResolution::Found(hit) => Ok(Some(*hit)),
        _ => Ok(None),
    }
}

// ── Source extraction ───────────────────────────────────────────────────────

pub fn is_env_file(file_path: &str) -> bool {
    let base = file_path.rsplit('/').next().unwrap_or(file_path);
    base == ".env" || base.starts_with(".env.") || base.ends_with(".env")
}

const MODIFIERS: &[&str] = &[
    "export",
    "default",
    "async",
    "public",
    "private",
    "protected",
    "static",
    "abstract",
    "readonly",
    "declare",
];

/// Slice raw source bytes at `[byte_start, byte_end)` (whole-file fallback is
/// handled by callers).
pub fn slice_symbol_source(content: &str, byte_start: i64, byte_end: i64) -> String {
    if byte_end <= byte_start || byte_start < 0 {
        return String::new();
    }
    let bytes = content.as_bytes();
    let len = bytes.len() as i64;
    let start_i = byte_start.min(len);
    let end_i = byte_end.min(len);
    if end_i <= start_i {
        return String::new();
    }
    let mut start = start_i as usize;
    let end = end_i as usize;
    // Keep slice on UTF-8 char boundaries (best effort).
    while start > 0 && !content.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = end;
    while end < bytes.len() && !content.is_char_boundary(end) {
        end += 1;
    }
    let mut extended_start = start;
    let peek_start = start.saturating_sub(64);
    if start > peek_start {
        let mut ps = peek_start;
        while ps < start && !content.is_char_boundary(ps) {
            ps += 1;
        }
        let peek = &content[ps..start];
        let line_head_in_peek = match peek.rfind('\n') {
            Some(idx) => idx + 1,
            None => 0,
        };
        let line_head = &peek[line_head_in_peek..];
        let stripped = line_head.trim_start_matches([' ', '\t']);
        let ends_ws = stripped
            .chars()
            .last()
            .map(|c| c.is_whitespace())
            .unwrap_or(false);
        let tokens: Vec<&str> = stripped.split_whitespace().collect();
        if !stripped.is_empty()
            && ends_ws
            && !tokens.is_empty()
            && tokens.iter().all(|t| MODIFIERS.contains(t))
        {
            extended_start = ps + line_head_in_peek;
        }
    }
    let slice = &content[extended_start..end.min(content.len())];
    slice.to_string()
}

/// Read a symbol's source range from disk (handles gitignored redaction).
pub fn read_symbol_source_bytes(root: &Path, file: &FileRow, sym: &SymbolRow) -> Result<String> {
    if file.gitignored != 0 && !is_env_file(&file.path) {
        return Ok(GITIGNORED_NOTICE.to_string());
    }
    let abs = root.join(&file.path);
    let bytes = std::fs::read(abs)?;
    if sym.byte_end <= sym.byte_start || sym.byte_start < 0 {
        return Ok(String::new());
    }
    let content = String::from_utf8_lossy(&bytes);
    Ok(slice_symbol_source(&content, sym.byte_start, sym.byte_end))
}

/// `git show HEAD:<relPath>` sliced with the same offsets (None on any error).
pub fn read_git_head_slice(
    root: &Path,
    rel_path: &str,
    byte_start: i64,
    byte_end: i64,
) -> Option<String> {
    let out = run_git(
        root,
        &["show".into(), format!("HEAD:{rel_path}")],
        3000,
        20 * 1024 * 1024,
    )
    .ok()?;
    let text = String::from_utf8_lossy(&out);
    Some(slice_symbol_source(&text, byte_start, byte_end))
}

/// `git show <ref>:<path>` raw bytes.
pub fn git_show_bytes(root: &Path, git_ref: &str, rel_path: &str) -> Option<Vec<u8>> {
    run_git(
        root,
        &["show".into(), format!("{git_ref}:{rel_path}")],
        15_000,
        20 * 1024 * 1024,
    )
    .ok()
}

pub fn not_found_symbol(input: &str, ambiguous: Option<&[String]>) -> TraceError {
    match ambiguous {
        Some(cands) if !cands.is_empty() => TraceError::NotFound(format!(
            "'{input}' is not in the index (suggestions: {})",
            cands.join(", ")
        )),
        _ => TraceError::NotFound(format!("'{input}' is not in the index")),
    }
}
