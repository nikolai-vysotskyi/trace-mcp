// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ids::make_symbol_id;
use crate::language::Language;

/// SQLite schema version this workspace targets (mirrors `SCHEMA_VERSION` in
/// `src/db/schema.ts`, v38).
pub const SCHEMA_VERSION: i64 = 38;

/// A symbol as produced by a language parser, before DB row ids exist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtractedSymbol {
    /// Canonical id, e.g. `src/auth.ts::AuthService::login#method`.
    pub symbol_id: String,
    pub name: String,
    /// `class`, `function`, `method`, `interface`, `type`, `enum`, `enum_case`,
    /// `variable`, `namespace`, ...
    pub kind: String,
    pub fqn: Option<String>,
    /// Index into the enclosing `ParsedFile.symbols` for nested symbols.
    #[serde(skip)]
    pub parent_index: Option<usize>,
    pub signature: Option<String>,
    pub byte_start: usize,
    pub byte_end: usize,
    /// 1-based line numbers, matching the TS `symbols` table.
    pub line_start: i64,
    pub line_end: i64,
    pub metadata: Option<serde_json::Value>,
}

impl ExtractedSymbol {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: &str,
        name: impl Into<String>,
        kind: impl Into<String>,
        fqn: Option<String>,
        parent_index: Option<usize>,
        signature: Option<String>,
        byte_start: usize,
        byte_end: usize,
        line_start: i64,
        line_end: i64,
    ) -> Self {
        let name = name.into();
        let kind = kind.into();
        let symbol_id = make_symbol_id(path, &name, &kind);
        Self {
            symbol_id,
            name,
            kind,
            fqn,
            parent_index,
            signature,
            byte_start,
            byte_end,
            line_start,
            line_end,
            metadata: None,
        }
    }
}

/// A call site found inside a file. `caller_index` points at the enclosing
/// symbol in `ParsedFile.symbols` when one could be determined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSite {
    pub caller_index: Option<usize>,
    pub callee: String,
    pub line: i64,
}

/// An import / `use` reference found in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportRef {
    pub specifier: String,
    pub line: i64,
}

/// Parser output for one source file.
#[derive(Debug, Clone, Default)]
pub struct ParsedFile {
    pub symbols: Vec<ExtractedSymbol>,
    pub calls: Vec<CallSite>,
    pub imports: Vec<ImportRef>,
}

/// Full extract result for one source file, ready to persist.
#[derive(Debug, Clone)]
pub struct ExtractedFile {
    /// Repo-relative path (forward slashes).
    pub path: String,
    pub language: Language,
    /// SHA-256 hex of file contents.
    pub content_hash: String,
    pub byte_length: usize,
    pub symbols: Vec<ExtractedSymbol>,
    pub calls: Vec<CallSite>,
    pub imports: Vec<ImportRef>,
}

/// Row from the `files` table (schema v37).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileRow {
    pub id: i64,
    pub path: String,
    pub language: Option<String>,
    pub framework_role: Option<String>,
    pub status: Option<String>,
    pub content_hash: Option<String>,
    pub byte_length: Option<i64>,
    pub indexed_at: String,
    pub metadata: Option<String>,
    pub workspace: Option<String>,
    pub gitignored: i64,
    pub mtime_ms: Option<i64>,
}

/// Row from the `symbols` table (schema v37).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolRow {
    pub id: i64,
    pub file_id: i64,
    pub symbol_id: String,
    pub name: String,
    pub kind: String,
    pub fqn: Option<String>,
    pub parent_id: Option<i64>,
    pub signature: Option<String>,
    pub summary: Option<String>,
    pub byte_start: i64,
    pub byte_end: i64,
    pub line_start: Option<i64>,
    pub line_end: Option<i64>,
    pub metadata: Option<String>,
    pub cyclomatic: Option<i64>,
    pub max_nesting: Option<i64>,
    pub param_count: Option<i64>,
}

/// Address in the unified `nodes` table: (`node_type`, `ref_id`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum NodeRef {
    /// `node_type = 'symbol'`, `ref_id = symbols.id`
    Symbol(String),
    /// `node_type = 'file'`, `ref_id = files.id`
    File(String),
}

/// Edge to insert into the unified `edges` table.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeSpec {
    pub source: NodeRef,
    pub target: NodeRef,
    /// `edge_types.name`, e.g. `calls`, `imports`.
    pub edge_type: String,
    pub resolution_tier: String,
    /// `None` lets the schema trigger derive confidence from `resolution_tier`.
    pub confidence: Option<f64>,
    pub metadata: Option<String>,
}

impl EdgeSpec {
    pub fn new(source: NodeRef, target: NodeRef, edge_type: impl Into<String>) -> Self {
        Self {
            source,
            target,
            edge_type: edge_type.into(),
            resolution_tier: "ast_resolved".to_string(),
            confidence: None,
            metadata: None,
        }
    }

    pub fn with_tier(mut self, tier: impl Into<String>) -> Self {
        self.resolution_tier = tier.into();
        self
    }
}

/// A symbol search hit with its owning file and lexical score.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub symbol: SymbolRow,
    pub file: FileRow,
    pub score: f64,
}

/// One row of `get_outline` output. Field names are camelCase to match the TS
/// MCP contract: `{ path, language, symbols: [{ symbolId, name, kind, fqn,
/// signature, lineStart, lineEnd }] }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineSymbol {
    #[serde(rename = "symbolId")]
    pub symbol_id: String,
    pub name: String,
    pub kind: String,
    pub fqn: Option<String>,
    pub signature: Option<String>,
    #[serde(rename = "lineStart")]
    pub line_start: Option<i64>,
    #[serde(rename = "lineEnd")]
    pub line_end: Option<i64>,
}

/// `get_outline` payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileOutline {
    pub path: String,
    pub language: Option<String>,
    pub symbols: Vec<OutlineSymbol>,
}

/// Helper: build a `FileOutline` from a file row and ordered symbol rows.
pub fn build_file_outline(file: &FileRow, symbols: &[SymbolRow]) -> FileOutline {
    FileOutline {
        path: file.path.clone(),
        language: file.language.clone(),
        symbols: symbols
            .iter()
            .map(|s| OutlineSymbol {
                symbol_id: s.symbol_id.clone(),
                name: s.name.clone(),
                kind: s.kind.clone(),
                fqn: s.fqn.clone(),
                signature: s.signature.clone(),
                line_start: s.line_start,
                line_end: s.line_end,
            })
            .collect(),
    }
}

/// Helper: guess language from a repo-relative path.
pub fn language_str_for_path(path: &str) -> Option<&'static str> {
    Language::from_path(Path::new(path)).map(|l| l.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracted_symbol_builds_canonical_id() {
        let s = ExtractedSymbol::new(
            "src/a.ts",
            "foo",
            "function",
            Some("foo".into()),
            None,
            Some("function foo()".into()),
            0,
            10,
            1,
            1,
        );
        assert_eq!(s.symbol_id, "src/a.ts::foo#function");
    }

    #[test]
    fn outline_serialises_camel_case() {
        let outline = FileOutline {
            path: "a.ts".into(),
            language: Some("typescript".into()),
            symbols: vec![OutlineSymbol {
                symbol_id: "a.ts::x#function".into(),
                name: "x".into(),
                kind: "function".into(),
                fqn: None,
                signature: None,
                line_start: Some(1),
                line_end: Some(2),
            }],
        };
        let json = serde_json::to_value(&outline).unwrap();
        assert_eq!(json["symbols"][0]["symbolId"], "a.ts::x#function");
        assert_eq!(json["symbols"][0]["lineStart"], 1);
        assert!(json["symbols"][0].get("line_start").is_none());
        // Round-trips through serde using the same camelCase wire shape.
        let round_tripped: FileOutline = serde_json::from_value(json).unwrap();
        assert_eq!(round_tripped, outline);
    }

    #[test]
    fn build_file_outline_preserves_row_order_and_omits_unset_fields() {
        let file = FileRow {
            id: 7,
            path: "src/a.ts".into(),
            language: Some("typescript".into()),
            framework_role: None,
            status: None,
            content_hash: None,
            byte_length: None,
            indexed_at: "2026-01-01T00:00:00Z".into(),
            metadata: None,
            workspace: None,
            gitignored: 0,
            mtime_ms: None,
        };
        let row = |id: i64, symbol_id: &str, name: &str, line: i64| SymbolRow {
            id,
            file_id: 7,
            symbol_id: symbol_id.into(),
            name: name.into(),
            kind: "function".into(),
            fqn: Some(name.into()),
            parent_id: None,
            signature: Some(format!("function {name}()")),
            summary: None,
            byte_start: 0,
            byte_end: 1,
            line_start: Some(line),
            line_end: Some(line + 1),
            metadata: None,
            cyclomatic: None,
            max_nesting: None,
            param_count: None,
        };
        let rows = vec![
            row(1, "src/a.ts::b#function", "b", 20),
            row(2, "src/a.ts::a#function", "a", 1),
        ];
        let outline = build_file_outline(&file, &rows);
        assert_eq!(outline.path, "src/a.ts");
        assert_eq!(outline.language.as_deref(), Some("typescript"));
        let names: Vec<&str> = outline.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["b", "a"], "input row order is preserved verbatim");
        let json = serde_json::to_value(&outline).unwrap();
        assert!(json["symbols"][0].get("summary").is_none());
        assert_eq!(json["symbols"][1]["lineEnd"], 2);
    }

    #[test]
    fn edge_spec_defaults_and_language_lookup() {
        let edge = EdgeSpec::new(
            NodeRef::Symbol("a.ts::f#function".into()),
            NodeRef::File("a.ts".into()),
            "calls",
        );
        assert_eq!(edge.resolution_tier, "ast_resolved");
        assert!(edge.confidence.is_none());
        let edge = edge.with_tier("ast_inferred");
        assert_eq!(edge.resolution_tier, "ast_inferred");
        assert_eq!(language_str_for_path("src/a.ts"), Some("typescript"));
        assert_eq!(language_str_for_path("src/a.unknown"), None);
    }
}
