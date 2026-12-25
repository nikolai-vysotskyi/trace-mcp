// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Path normalization, file/symbol resolution and source extraction shared by
//! the navigation tools (ports of `resolve.ts`, `security.ts`, the file
//! repository lookup and `source-reader.ts`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use trace_core::{FileRow, Result, SymbolRow, TraceError};

use super::common::{self, run_git};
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
    if let Some(row) = store::get_file_exact(conn, path)? {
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
        if let Some(row) = store::get_file_exact(conn, &normalized)? {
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
            if let Some(row) = store::get_file_exact(conn, &tail)? {
                return Ok(Some(row));
            }
            if let Some(hit) = resolve_suffix_unique(conn, &tail)? {
                return Ok(Some(hit));
            }
        }
    }
    Ok(None)
}

const SQL_SUFFIX_UNIQUE: &str = "SELECT f.id, f.path, f.language, f.framework_role, f.status, \
    f.content_hash, f.byte_length, f.indexed_at, f.metadata, f.workspace, f.gitignored, f.mtime_ms \
    FROM files f WHERE f.path LIKE ?1 ESCAPE '\\' LIMIT 2";

fn resolve_suffix_unique(conn: &Connection, suffix: &str) -> Result<Option<FileRow>> {
    let pattern = format!("%/{}", store::escape_like(suffix));
    let mut stmt = conn
        .prepare_cached(SQL_SUFFIX_UNIQUE)
        .map_err(TraceError::db)?;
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
    let Some(file) = store::get_file_by_id(conn, symbol.file_id)? else {
        return Ok(None);
    };
    Ok(Some(FoundSymbol { symbol, file }))
}

fn found(pair: (SymbolRow, FileRow)) -> FlexResolution {
    FlexResolution::Found(Box::new(FoundSymbol {
        symbol: pair.0,
        file: pair.1,
    }))
}

/// Cascading flexible symbol resolution (exact id → exact fqn → bare unique
/// name → dotted fqn → `file::Name#kind` → kind-less `file::Name`).
pub fn resolve_symbol_flexible(
    conn: &Connection,
    root: Option<&Path>,
    input: &str,
) -> Result<FlexResolution> {
    if let Some(pair) = store::get_symbol_with_file_by_symbol_id(conn, input)? {
        return Ok(found(pair));
    }
    if let Some(pair) = store::get_symbol_with_file_by_fqn(conn, input)? {
        return Ok(found(pair));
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
                if let Some(pair) = store::get_symbol_with_file_by_symbol_id(conn, &candidate_id)? {
                    return Ok(found(pair));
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

/// Slice a UTF-16 code-unit range without materializing the whole document's
/// UTF-16 encoding (ASCII slices are a direct byte copy). Matches JS
/// `string.slice(start, end)` lossy semantics for lone surrogates.
pub fn slice_utf16_source_fast(text: &str, start: i64, end: i64) -> String {
    if start < 0 || end <= start {
        return String::new();
    }
    utf16_slice_fast(text, start as usize, end as usize)
}

pub(crate) fn utf16_slice_fast(text: &str, start: usize, end: usize) -> String {
    if end <= start {
        return String::new();
    }
    if text.is_ascii() {
        let len = text.len();
        if start >= len {
            return String::new();
        }
        let stop = end.min(len);
        if stop <= start {
            return String::new();
        }
        return text[start..stop].to_string();
    }
    let mut out = String::new();
    let mut unit = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        let next = unit + len;
        if next <= start {
            unit = next;
            continue;
        }
        if unit >= end {
            break;
        }
        if unit >= start && next <= end {
            out.push(ch);
        } else if len == 2 {
            out.push('\u{FFFD}');
        }
        unit = next;
    }
    out
}

const PREFIX_PEEK: usize = 64;
const MODIFIER_WORDS: &[&str] = &[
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

fn is_modifiers_only(stripped: &str) -> bool {
    if !stripped.ends_with(char::is_whitespace) {
        return false;
    }
    let mut saw = false;
    for token in stripped.split_whitespace() {
        saw = true;
        if !MODIFIER_WORDS.contains(&token) {
            return false;
        }
    }
    saw
}

/// Fast variant of `trace_store::offset::slice_symbol_source` (same backward
/// modifier extension, same clamping and lossy decoding).
pub fn slice_symbol_source_fast(text: &str, byte_start: i64, byte_end: i64) -> String {
    if byte_end <= byte_start || byte_start < 0 {
        return String::new();
    }
    if text.is_ascii() {
        let total = text.len();
        let start = byte_start as usize;
        let end = (byte_end as usize).min(total);
        if start >= total || end <= start {
            return String::new();
        }
        let peek_start = start.saturating_sub(PREFIX_PEEK);
        let mut extended_start = start;
        if peek_start < start {
            let peek = &text[peek_start..start];
            let line_head_in_peek = match peek.rfind('\n') {
                Some(index) => index + 1,
                None => 0,
            };
            let line_head = &peek[line_head_in_peek..];
            let stripped = line_head.trim_start_matches([' ', '\t']);
            if !stripped.is_empty() && is_modifiers_only(stripped) {
                extended_start = peek_start + line_head_in_peek;
            }
        }
        return text[extended_start..end].to_string();
    }
    let total_units = common::utf16_len(text);
    let start = byte_start as usize;
    let end = (byte_end as usize).min(total_units);
    if start >= total_units || end <= start {
        return String::new();
    }
    let peek_start = start.saturating_sub(PREFIX_PEEK);
    let mut extended_start = start;
    if peek_start < start {
        let peek = utf16_slice_fast(text, peek_start, start);
        let line_head_in_peek = match peek.rfind('\n') {
            Some(index) => index + 1,
            None => 0,
        };
        let line_head = &peek[line_head_in_peek..];
        let stripped = line_head.trim_start_matches([' ', '\t']);
        if !stripped.is_empty() && is_modifiers_only(stripped) {
            let head_utf16 = common::utf16_len(&peek[..line_head_in_peek]);
            extended_start = peek_start + head_utf16;
        }
    }
    utf16_slice_fast(text, extended_start, end)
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
    Ok(slice_symbol_source_fast(
        &content,
        sym.byte_start,
        sym.byte_end,
    ))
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
    Some(slice_symbol_source_fast(&text, byte_start, byte_end))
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

/// Fetch several `git show <ref>:<path>` blobs in one `git cat-file --batch`
/// subprocess. Returns None only when the batch invocation itself fails
/// (callers fall back to per-file `git_show_bytes`).
pub fn git_show_bytes_batch(
    root: &Path,
    specs: &[String],
) -> Option<HashMap<String, Option<Vec<u8>>>> {
    if specs.is_empty() {
        return Some(HashMap::new());
    }
    let mut input = String::new();
    for spec in specs {
        input.push_str(spec);
        input.push('\n');
    }
    let out = common::run_git_with_input(
        root,
        &["cat-file".into(), "--batch".into()],
        input.as_bytes(),
        30_000,
        64 * 1024 * 1024,
    )
    .ok()?;
    let mut map: HashMap<String, Option<Vec<u8>>> = HashMap::with_capacity(specs.len());
    let mut pos = 0usize;
    for spec in specs {
        if pos >= out.len() {
            return None;
        }
        let nl = out[pos..].iter().position(|b| *b == b'\n')?;
        let header = std::str::from_utf8(&out[pos..pos + nl]).ok()?;
        pos += nl + 1;
        if header.ends_with(" missing") || header.ends_with(" ambiguous") {
            map.insert(spec.clone(), None);
            continue;
        }
        let size: usize = header.rsplit(' ').next()?.parse().ok()?;
        if pos + size > out.len() {
            return None;
        }
        let content = out[pos..pos + size].to_vec();
        pos += size;
        if pos < out.len() && out[pos] == b'\n' {
            pos += 1;
        }
        map.insert(spec.clone(), Some(content));
    }
    Some(map)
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

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLES: &[&str] = &[
        "",
        "plain ascii source\nfunction f() {}\n",
        "export async function greet() {\n  // café 😀 中文\n  return 'héllo 🌍';\n}\n",
        "    export   async\nfunction x() {}",
        "const a = 1;\n  \tpublic static readonly x = 2;\n",
        "😀😀a😀",
    ];

    #[test]
    fn slice_utf16_fast_matches_reference_for_every_boundary() {
        for text in SAMPLES {
            let units = common::utf16_len(text) as i64;
            for start in -1..=units + 2 {
                for end in -1..=units + 2 {
                    assert_eq!(
                        slice_utf16_source_fast(text, start, end),
                        trace_store::offset::slice_utf16_source(text, start, end),
                        "slice({start}, {end}) of {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn slice_symbol_source_fast_matches_reference_with_modifiers() {
        for text in SAMPLES {
            let units = common::utf16_len(text) as i64;
            for start in -1..=units + 2 {
                for end in -1..=units + 2 {
                    assert_eq!(
                        slice_symbol_source_fast(text, start, end),
                        trace_store::offset::slice_symbol_source(text, start, end),
                        "slice({start}, {end}) of {text:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn slice_symbol_source_extension_keeps_export_prefix() {
        let text = "export async function greet() {\n  return 1;\n}\n";
        let name_at = text.find("function").unwrap();
        let (start, end) = (
            common::utf16_len(&text[..name_at]) as i64,
            common::utf16_len(text) as i64,
        );
        assert_eq!(
            slice_symbol_source_fast(text, start, end - 1),
            "export async function greet() {\n  return 1;\n}"
        );
    }
}
