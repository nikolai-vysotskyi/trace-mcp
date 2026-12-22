// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Byte-offset convention: schema v37 stores **UTF-16 code-unit offsets**.
//!
//! ## Decision (WP-A)
//!
//! The TypeScript implementation indexes with tree-sitter (WASM/JS binding),
//! whose `startIndex`/`endIndex` are UTF-16 code-unit indices, and both TS
//! writers and readers treat `symbols.byte_start` / `byte_end` accordingly
//! (`src/utils/source-reader.ts`: `content.slice(byteStart, byteEnd)`,
//! `src/tools/navigation/navigation.ts` comments: "indexed UTF-16 range").
//! Schema v37 has no offset-unit column, and Rust and TS must be able to open
//! the same SQLite index without reindexing. Rust therefore **stores UTF-16
//! code-unit offsets in the database**, converting tree-sitter Rust's native
//! UTF-8 byte offsets at the persistence boundary (`persist_extracted_file_with_source`)
//! and converting back when slicing source text for display.
//!
//! For ASCII text the two units are identical. For non-ASCII files (emoji,
//! CJK, accented characters) UTF-8 byte offsets drift ahead of UTF-16 units
//! and mixing conventions would corrupt source slices. The schema stays v37
//! byte-for-byte: this is a value-convention rule, not a schema change.
//!
//! ## Migration strategy for Rust-written DBs
//!
//! Early scaffold builds wrote raw tree-sitter UTF-8 byte offsets. A one-shot
//! `Store::migrate_utf8_offsets_to_utf16(root)` walks the indexed files from
//! disk and reinterprets stored offsets as UTF-8 byte positions, rewriting
//! them to UTF-16 code units (only files present on disk can be converted;
//! missing files are reported). Each successfully processed file is stamped in
//! `repo_metadata` inside the same transaction (`OFFSET_MIGRATION_MARKER_PREFIX`
//! followed by the file id), so retrying after a partial/missing-file run
//! skips files that were already converted and only processes the remaining
//! ones. TS-written DBs are already UTF-16 and need no migration.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use trace_core::{ExtractedFile, ExtractedSymbol, Result, TraceError};

use crate::store::Store;
use crate::util::table_exists;

/// `repo_metadata` key prefix marking a file whose symbol offsets have been
/// migrated from legacy Rust UTF-8 byte offsets to schema-v37 UTF-16 units.
pub const OFFSET_MIGRATION_MARKER_PREFIX: &str = "offset_migration.utf8_to_utf16.file:";

/// Convert a UTF-8 byte offset into a UTF-16 code-unit offset.
///
/// Offsets inside a multi-byte character round down to that character's start;
/// offsets past the end clamp to the text length.
pub fn utf8_byte_to_utf16_offset(text: &str, byte_offset: usize) -> usize {
    if byte_offset == 0 {
        return 0;
    }
    let mut utf8_seen = 0usize;
    let mut utf16_units = 0usize;
    for ch in text.chars() {
        if utf8_seen >= byte_offset {
            return utf16_units;
        }
        let next = utf8_seen + ch.len_utf8();
        if next > byte_offset {
            // Inside a character: map to the start of that code point.
            return utf16_units;
        }
        utf8_seen = next;
        utf16_units += ch.len_utf16();
    }
    utf16_units
}

/// Convert a set of UTF-8 byte offsets into UTF-16 code units in one pass over
/// `text`. Offsets are sorted/deduped and mapped while scanning characters
/// once, so persisting a file with thousands of symbols is O(text + symbols)
/// instead of rescanning the prefix per symbol. Offsets inside a multi-byte
/// character map to that character's start; offsets past the end clamp.
pub fn utf8_to_utf16_offset_map<I>(text: &str, offsets: I) -> HashMap<usize, usize>
where
    I: IntoIterator<Item = usize>,
{
    let mut targets: Vec<usize> = offsets.into_iter().collect();
    targets.sort_unstable();
    targets.dedup();
    let mut map = HashMap::with_capacity(targets.len());
    let mut next = 0usize;
    let mut utf8_seen = 0usize;
    let mut utf16_units = 0usize;
    for ch in text.chars() {
        let next_utf8 = utf8_seen + ch.len_utf8();
        while next < targets.len() && targets[next] < next_utf8 {
            map.insert(targets[next], utf16_units);
            next += 1;
        }
        utf8_seen = next_utf8;
        utf16_units += ch.len_utf16();
        if next < targets.len() && targets[next] == utf8_seen {
            map.insert(utf8_seen, utf16_units);
            next += 1;
        }
        if next >= targets.len() {
            break;
        }
    }
    while next < targets.len() {
        map.insert(targets[next], utf16_units);
        next += 1;
    }
    map
}

/// Convert a UTF-16 code-unit offset into a UTF-8 byte offset.
pub fn utf16_offset_to_utf8_byte(text: &str, utf16_offset: usize) -> usize {
    if utf16_offset == 0 {
        return 0;
    }
    let mut utf16_seen = 0usize;
    let mut utf8_bytes = 0usize;
    for ch in text.chars() {
        let len = ch.len_utf16();
        if utf16_seen + len > utf16_offset {
            return utf8_bytes;
        }
        utf16_seen += len;
        utf8_bytes += ch.len_utf8();
        if utf16_seen == utf16_offset {
            return utf8_bytes;
        }
    }
    utf8_bytes
}

/// Collect the UTF-16 code units in `[start, end)` without materializing the
/// whole document's UTF-16 encoding.
fn utf16_range(text: &str, start: usize, end: usize) -> Vec<u16> {
    if end <= start {
        return Vec::new();
    }
    text.encode_utf16().skip(start).take(end - start).collect()
}

/// Slice `text` by UTF-16 code-unit range `[start, end)`, matching JS
/// `string.slice(start, end)` semantics for the valid UTF-16 boundaries the
/// indexer stores.
pub fn utf16_slice(text: &str, start: usize, end: usize) -> String {
    if end <= start {
        return String::new();
    }
    String::from_utf16_lossy(&utf16_range(text, start, end))
}

/// Slice a symbol's recorded UTF-16 source range from `text`.
pub fn slice_utf16_source(text: &str, start: i64, end: i64) -> String {
    if start < 0 || end <= start {
        return String::new();
    }
    utf16_slice(text, start as usize, end as usize)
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

/// Mirrors TS `sliceSymbolSource`: read the indexed UTF-16 range and extend
/// backward on the same line over leading modifier keywords (`export`,
/// `async`, visibility modifiers, ...) that tree-sitter excludes from the
/// symbol's own range.
pub fn slice_symbol_source(text: &str, byte_start: i64, byte_end: i64) -> String {
    if byte_end <= byte_start || byte_start < 0 {
        return String::new();
    }
    let total_units = text.encode_utf16().count();
    let start = byte_start as usize;
    let end = (byte_end as usize).min(total_units);
    if start >= total_units || end <= start {
        return String::new();
    }
    let peek_start = start.saturating_sub(PREFIX_PEEK);
    let mut extended_start = start;
    if peek_start < start {
        let peek = String::from_utf16_lossy(&utf16_range(text, peek_start, start));
        let line_head_in_peek = match peek.rfind('\n') {
            Some(index) => index + 1,
            None => 0,
        };
        let line_head = &peek[line_head_in_peek..];
        let stripped = line_head.trim_start_matches([' ', '\t']);
        if !stripped.is_empty() && is_modifiers_only(stripped) {
            // Convert the line-head byte offset inside `peek` back to UTF-16.
            let head_utf16 = peek[..line_head_in_peek].encode_utf16().count();
            extended_start = peek_start + head_utf16;
        }
    }
    String::from_utf16_lossy(&utf16_range(text, extended_start, end))
}

fn is_modifiers_only(stripped: &str) -> bool {
    // Must end with whitespace separating modifiers from the declaration, and
    // each whitespace-separated token must be a known modifier keyword.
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

/// Convert one symbol's tree-sitter UTF-8 offsets to UTF-16 in place.
pub fn convert_symbol_offsets_to_utf16(symbol: &mut ExtractedSymbol, source: &str) {
    symbol.byte_start = utf8_byte_to_utf16_offset(source, symbol.byte_start);
    symbol.byte_end = utf8_byte_to_utf16_offset(source, symbol.byte_end);
}

/// Convert every symbol's tree-sitter UTF-8 offsets to UTF-16 in place.
pub fn convert_extracted_offsets_to_utf16(extracted: &mut ExtractedFile, source: &str) {
    for symbol in &mut extracted.symbols {
        convert_symbol_offsets_to_utf16(symbol, source);
    }
}

/// Report from a one-shot UTF-8 -> UTF-16 offset migration.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OffsetMigrationReport {
    pub files_scanned: usize,
    /// Files where at least one symbol offset changed.
    pub files_updated: usize,
    pub symbols_updated: usize,
    /// Indexed files missing from disk (could not be converted).
    pub files_missing: usize,
    pub errors: Vec<String>,
}

impl Store {
    /// One-shot migration for databases written by early Rust builds that
    /// stored raw tree-sitter UTF-8 byte offsets. Reinterprets each stored
    /// offset as a UTF-8 byte position in the current file on disk and
    /// rewrites it as a UTF-16 code unit. TS-written DBs are already UTF-16
    /// and must NOT be run through this twice.
    pub fn migrate_utf8_offsets_to_utf16(
        &self,
        root: impl AsRef<Path>,
    ) -> Result<OffsetMigrationReport> {
        let root: PathBuf = root.as_ref().to_path_buf();
        if !table_exists(self.connection(), "symbols")? {
            return Ok(OffsetMigrationReport::default());
        }
        if !table_exists(self.connection(), "repo_metadata")? {
            self.connection()
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS repo_metadata (\
                     key TEXT PRIMARY KEY, value TEXT NOT NULL)",
                )
                .map_err(TraceError::db)?;
        }
        let files: Vec<(i64, String)> = {
            let mut stmt = self
                .connection()
                .prepare("SELECT id, path FROM files ORDER BY id")
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(TraceError::db)?);
            }
            out
        };

        let mut report = OffsetMigrationReport::default();
        let tx = self
            .connection()
            .unchecked_transaction()
            .map_err(TraceError::db)?;
        for (file_id, rel_path) in files {
            let marker_key = format!("{OFFSET_MIGRATION_MARKER_PREFIX}{file_id}");
            let already_converted: Option<String> = tx
                .query_row(
                    "SELECT value FROM repo_metadata WHERE key = ?1",
                    [&marker_key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(TraceError::db)?;
            if already_converted.is_some() {
                continue;
            }
            report.files_scanned += 1;
            let abs = root.join(&rel_path);
            let text = match std::fs::read_to_string(&abs) {
                Ok(text) => text,
                Err(err) => {
                    report.files_missing += 1;
                    report.errors.push(format!("{rel_path}: {err}"));
                    continue;
                }
            };
            let symbols: Vec<(i64, i64, i64)> = {
                let mut stmt = tx
                    .prepare("SELECT id, byte_start, byte_end FROM symbols WHERE file_id = ?1")
                    .map_err(TraceError::db)?;
                let rows = stmt
                    .query_map([file_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .map_err(TraceError::db)?;
                let mut out = Vec::new();
                for row in rows {
                    out.push(row.map_err(TraceError::db)?);
                }
                out
            };
            let offset_map = utf8_to_utf16_offset_map(
                &text,
                symbols
                    .iter()
                    .flat_map(|&(_, start, end)| [start.max(0) as usize, end.max(0) as usize]),
            );
            let mut file_changed = false;
            for (symbol_db_id, start, end) in symbols {
                let old_start = start.max(0) as usize;
                let old_end = end.max(0) as usize;
                let new_start = *offset_map.get(&old_start).unwrap_or(&old_start) as i64;
                let new_end = *offset_map.get(&old_end).unwrap_or(&old_end) as i64;
                if new_start != start || new_end != end {
                    tx.execute(
                        "UPDATE symbols SET byte_start = ?1, byte_end = ?2 WHERE id = ?3",
                        rusqlite::params![new_start, new_end, symbol_db_id],
                    )
                    .map_err(TraceError::db)?;
                    report.symbols_updated += 1;
                    file_changed = true;
                }
            }
            if file_changed {
                report.files_updated += 1;
            }
            // Stamp the file inside the same transaction as its offset rewrite
            // so retries never reinterpret already-converted UTF-16 values.
            tx.execute(
                "INSERT OR REPLACE INTO repo_metadata (key, value) VALUES (?1, '1')",
                [&marker_key],
            )
            .map_err(TraceError::db)?;
        }
        tx.commit().map_err(TraceError::db)?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_offsets_are_identity() {
        let text = "function hello() {}\n";
        for offset in 0..text.len() {
            assert_eq!(utf8_byte_to_utf16_offset(text, offset), offset);
            assert_eq!(utf16_offset_to_utf8_byte(text, offset), offset);
        }
    }

    #[test]
    fn non_ascii_utf8_bytes_convert_to_utf16_units() {
        // "// café 😀\nexport function greet() {}"
        let text = "// café 😀\nexport function greet() {}";
        // 'é' is 2 bytes/1 UTF-16 unit; '😀' is 4 bytes/2 UTF-16 units.
        let start = text.find("export").unwrap();
        assert_eq!(start, 14);
        // Compute the expected UTF-16 offset using the prefix string directly.
        let prefix = &text[..start];
        let expected = prefix.encode_utf16().count();
        assert_eq!(utf8_byte_to_utf16_offset(text, start), expected);
        assert_eq!(utf16_offset_to_utf8_byte(text, expected), start);
        assert!(
            expected < start,
            "UTF-16 offset is smaller for astral chars"
        );
    }

    #[test]
    fn utf16_slice_and_symbol_source_match_js_semantics() {
        let text = "export async function greet() {\n  return 'héllo 😀';\n}\n";
        let start_byte = text.find("function").unwrap();
        let end_byte = text.find("{\n  return").unwrap() + 1;
        let start_u16 = utf8_byte_to_utf16_offset(text, start_byte);
        let end_u16 = utf8_byte_to_utf16_offset(text, end_byte);
        let sliced = slice_utf16_source(text, start_u16 as i64, end_u16 as i64);
        assert_eq!(sliced, "function greet() {");
        let extended = slice_symbol_source(text, start_u16 as i64, end_u16 as i64);
        assert!(extended.starts_with("export async function greet()"));
    }

    #[test]
    fn offset_map_matches_scalar_and_handles_unsorted_duplicates() {
        let text = "aé😀b中文c\nfunction f() {}\n";
        let mut offsets: Vec<usize> = (0..=text.len()).rev().collect();
        offsets.extend([0, text.len(), 2, 2, 3, 7]);
        let map = utf8_to_utf16_offset_map(text, offsets);
        for offset in 0..=text.len() {
            assert_eq!(
                map.get(&offset).copied(),
                Some(utf8_byte_to_utf16_offset(text, offset)),
                "offset {offset}"
            );
        }
    }

    #[test]
    fn slices_multibyte_source_exactly() {
        let text = "const x = 'привет 😀';\nfunction f() {}\n";
        let start = text.find("function").unwrap();
        let end = start + "function f() {}".len();
        let s = utf8_byte_to_utf16_offset(text, start);
        let e = utf8_byte_to_utf16_offset(text, end);
        assert_eq!(utf16_slice(text, s, e), "function f() {}");
    }

    fn reference_utf16_slice(text: &str, start: usize, end: usize) -> String {
        let units: Vec<u16> = text.encode_utf16().collect();
        if end <= start || start >= units.len() {
            return String::new();
        }
        let end = end.min(units.len());
        String::from_utf16_lossy(&units[start..end])
    }

    fn reference_slice_symbol_source(text: &str, byte_start: i64, byte_end: i64) -> String {
        if byte_end <= byte_start || byte_start < 0 {
            return String::new();
        }
        let units: Vec<u16> = text.encode_utf16().collect();
        let start = byte_start as usize;
        let end = (byte_end as usize).min(units.len());
        if start >= units.len() || end <= start {
            return String::new();
        }
        let peek_start = start.saturating_sub(PREFIX_PEEK);
        let mut extended_start = start;
        if peek_start < start {
            let peek = String::from_utf16_lossy(&units[peek_start..start]);
            let line_head_in_peek = match peek.rfind('\n') {
                Some(index) => index + 1,
                None => 0,
            };
            let line_head = &peek[line_head_in_peek..];
            let stripped = line_head.trim_start_matches([' ', '\t']);
            if !stripped.is_empty() && is_modifiers_only(stripped) {
                let head_utf16 = peek[..line_head_in_peek].encode_utf16().count();
                extended_start = peek_start + head_utf16;
            }
        }
        String::from_utf16_lossy(&units[extended_start..end])
    }

    #[test]
    fn utf16_slicing_matches_reference_for_every_boundary() {
        let text = "export async function greet() {\n  // café 😀 中文\n  return 'héllo 🌍';\n}\n";
        let len = text.encode_utf16().count();
        for start in 0..=len + 2 {
            for end in 0..=len + 2 {
                assert_eq!(
                    utf16_slice(text, start, end),
                    reference_utf16_slice(text, start, end),
                    "utf16_slice({start}, {end})"
                );
            }
        }
        let end = len as i64;
        for start in -1..=end + 2 {
            for stop in -1..=end + 2 {
                assert_eq!(
                    slice_symbol_source(text, start, stop),
                    reference_slice_symbol_source(text, start, stop),
                    "slice_symbol_source({start}, {stop})"
                );
            }
        }
    }
}
