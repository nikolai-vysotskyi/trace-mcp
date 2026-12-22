// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Core value types, identifiers, configuration and errors shared by every
//! trace-mcp Rust crate.
//!
//! This crate is intentionally dependency-light: it must stay usable from the
//! store, parsers, indexer, MCP server and CLI without pulling in `rusqlite`
//! or `tree-sitter`.

pub mod config;
pub mod error;
pub mod ids;
pub mod language;
pub mod types;

pub use config::{
    data_dir, default_db_path, index_dir, normalize_abs, project_hash, project_name, TraceConfig,
};
pub use error::{Result, TraceError};
pub use ids::{make_member_symbol_id, make_symbol_id, nested_symbol_id};
pub use language::Language;
pub use types::{
    build_file_outline, CallSite, EdgeSpec, ExtractedFile, ExtractedSymbol, FileOutline, FileRow,
    ImportRef, NodeRef, OutlineSymbol, ParsedFile, SearchHit, SymbolRow, SCHEMA_VERSION,
};
