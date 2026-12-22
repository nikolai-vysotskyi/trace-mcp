// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

<<<<<<< HEAD
//! Framework integration extractors for the Rust rewrite.
//!
//! Each submodule is a faithful port of the corresponding TypeScript
//! `src/indexer/plugins/integration/**` extractor, operating on raw file text
//! and returning framework-neutral facts (routes, components, ORM models,
//! associations, edges and the file `framework_role`). Cross-file resolution
//! and persistence live in `trace-index::integrations`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod blade;
pub mod django;
pub mod express;
pub mod flask;
pub mod laravel;
pub mod prisma;
pub mod typeorm;
pub mod vue;
pub mod web;

/// One extracted HTTP route (mirrors TS `RawRoute`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RawRoute {
    pub method: String,
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Controller reference string exactly like TS `RawRoute.controllerSymbolId`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub middleware: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// One extracted UI component (mirrors TS `RawComponent`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawComponent {
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub props: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emits: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composables: Option<Vec<String>>,
    pub framework: String,
}

/// One extracted ORM model (mirrors TS `RawOrmModel`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawOrmModel {
    pub name: String,
    pub orm: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_or_table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fields: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// One extracted ORM association (mirrors TS `RawOrmAssociation`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RawOrmAssociation {
    pub source_model_name: String,
    pub target_model_name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
}

/// Where an integration edge endpoint lives. Resolved to a `NodeRef` in
/// `trace-index::integrations`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// The file currently being extracted.
    CurrentFile,
    /// A repo-relative file path.
    FilePath(String),
    /// Candidate repo-relative paths, first existing one wins.
    FileCandidates(Vec<String>),
    /// A symbol identified by its exact FQN (`App\Models\User`).
    SymbolFqn(String),
    /// A symbol looked up by name (optionally kind), preferring the current file.
    SymbolName { name: String, kind: Option<String> },
    /// A Vue component looked up by component name.
    ComponentName(String),
}

/// One integration edge prior to cross-file resolution.
#[derive(Debug, Clone)]
pub struct IntegrationEdge {
    pub source: Endpoint,
    pub target: Endpoint,
    pub edge_type: String,
    pub metadata: Option<Value>,
}

/// Facts extracted from one file by one integration pass.
#[derive(Debug, Clone, Default)]
pub struct IntegrationOutput {
    /// Integration plugin name (`express`, `laravel`, `django`, `flask`,
    /// `prisma`, `typeorm`, `vue`, `blade`).
    pub plugin: &'static str,
    pub framework_role: Option<String>,
    pub routes: Vec<RawRoute>,
    pub components: Vec<RawComponent>,
    pub orm_models: Vec<RawOrmModel>,
    pub orm_associations: Vec<RawOrmAssociation>,
    pub edges: Vec<IntegrationEdge>,
}

impl IntegrationOutput {
    pub fn new(plugin: &'static str) -> Self {
        Self {
            plugin,
            ..Default::default()
        }
    }

    /// True when this pass extracted nothing worth persisting.
    pub fn is_empty(&self) -> bool {
        self.framework_role.is_none()
            && self.routes.is_empty()
            && self.components.is_empty()
            && self.orm_models.is_empty()
            && self.orm_associations.is_empty()
            && self.edges.is_empty()
    }
}

/// 1-based line number of a byte offset in `source`.
pub(crate) fn line_at(source: &str, byte_index: usize) -> i64 {
    let end = byte_index.min(source.len());
    source.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as i64
        + 1
}

/// Collapse repeated `/` characters (JS `.replace(/\/+/g, '/')`).
pub(crate) fn collapse_slashes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_slash = false;
    for ch in input.chars() {
        if ch == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(ch);
    }
    out
}

/// Parse the first PHP/JS-like quoted string starting at the beginning of
/// `input` (after optional whitespace). Returns `(value, bytes_consumed)`.
pub(crate) fn first_quoted_string(input: &str) -> Option<(String, usize)> {
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    let quote = bytes[i] as char;
    if quote != '\'' && quote != '"' && quote != '`' {
        return None;
    }
    let start = i + 1;
    let mut j = start;
    while j < bytes.len() {
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += 2;
            continue;
        }
        if bytes[j] as char == quote {
            return Some((input[start..j].to_string(), j + 1));
        }
        j += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_line_numbers() {
        let src = "a\nbb\nccc";
        assert_eq!(line_at(src, 0), 1);
        assert_eq!(line_at(src, 2), 2);
        assert_eq!(line_at(src, 5), 3);
    }

    #[test]
    fn collapses_and_reads_quotes() {
        assert_eq!(collapse_slashes("//a//b/"), "/a/b/");
        assert_eq!(
            first_quoted_string("  '/api/users' ,").map(|(s, _)| s),
            Some("/api/users".to_string())
        );
        assert_eq!(first_quoted_string("nope"), None);
    }
}
