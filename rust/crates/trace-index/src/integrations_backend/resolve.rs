// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Symbol index and resolved-edge representation used by Pass-2 integration
//! resolvers (Eloquent relations, Django model relations, FastAPI Depends,
//! composer package discovery, ...).

use std::collections::HashMap;
use std::path::PathBuf;

use rusqlite::Connection;

use trace_core::{NodeRef, Result, TraceError};

use crate::integrations_backend::model::RawEdge;

/// One symbol row loaded into the in-memory index for Pass-2 resolution.
#[derive(Debug, Clone)]
pub struct SymbolRecord {
    pub id: i64,
    pub file_id: i64,
    pub symbol_id: String,
    pub name: String,
    pub kind: String,
    pub fqn: Option<String>,
    pub line_start: Option<i64>,
    pub line_end: Option<i64>,
}

/// One source file available to Pass-2 resolvers, with its DB file id.
///
/// Pass 2 reads `absolute_path` lazily per resolver instead of keeping every
/// relevant file's full source text in memory for the whole resolution pass.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub file_id: i64,
    pub path: String,
    pub language: String,
    pub absolute_path: PathBuf,
}

impl SourceFile {
    /// Read this file's UTF-8 source on demand for Pass-2 resolution.
    pub fn read_source(&self) -> Option<String> {
        std::fs::read_to_string(&self.absolute_path).ok()
    }
}

/// In-memory snapshot of the `symbols` table.
#[derive(Debug, Clone, Default)]
pub struct SymbolIndex {
    records: Vec<SymbolRecord>,
    by_id: HashMap<i64, usize>,
    by_symbol_id: HashMap<String, usize>,
    by_name: HashMap<String, Vec<usize>>,
    by_fqn: HashMap<String, Vec<usize>>,
    by_file: HashMap<i64, Vec<usize>>,
}

impl SymbolIndex {
    pub fn load(conn: &Connection) -> Result<Self> {
        let mut stmt = conn
            .prepare(
                "SELECT id, file_id, symbol_id, name, kind, fqn, line_start, line_end \
                 FROM symbols ORDER BY file_id, COALESCE(line_start, 0), id",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(SymbolRecord {
                    id: row.get(0)?,
                    file_id: row.get(1)?,
                    symbol_id: row.get(2)?,
                    name: row.get(3)?,
                    kind: row.get(4)?,
                    fqn: row.get(5)?,
                    line_start: row.get(6)?,
                    line_end: row.get(7)?,
                })
            })
            .map_err(TraceError::db)?;
        let records = rows
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(TraceError::db)?;
        Ok(Self::from_records(records))
    }

    pub fn from_records(records: Vec<SymbolRecord>) -> Self {
        let mut index = Self {
            records,
            ..Default::default()
        };
        let Self {
            records,
            by_id,
            by_symbol_id,
            by_name,
            by_fqn,
            by_file,
        } = &mut index;
        for (idx, rec) in records.iter().enumerate() {
            by_id.insert(rec.id, idx);
            by_symbol_id.entry(rec.symbol_id.clone()).or_insert(idx);
            by_name.entry(rec.name.clone()).or_default().push(idx);
            if let Some(fqn) = &rec.fqn {
                by_fqn.entry(fqn.clone()).or_default().push(idx);
            }
            by_file.entry(rec.file_id).or_default().push(idx);
        }
        index
    }

    pub fn by_id(&self, id: i64) -> Option<&SymbolRecord> {
        self.by_id.get(&id).map(|idx| &self.records[*idx])
    }

    pub fn by_symbol_id(&self, symbol_id: &str) -> Option<&SymbolRecord> {
        self.by_symbol_id
            .get(symbol_id)
            .map(|idx| &self.records[*idx])
    }

    /// First symbol matching an exact FQN (TS `getSymbolByFqn` returns one).
    pub fn find_by_fqn(&self, fqn: &str) -> Option<&SymbolRecord> {
        self.by_fqn
            .get(fqn)
            .and_then(|list| list.first())
            .map(|idx| &self.records[*idx])
    }

    pub fn symbols_by_file(&self, file_id: i64) -> Vec<&SymbolRecord> {
        self.by_file
            .get(&file_id)
            .map(|list| list.iter().map(|idx| &self.records[*idx]).collect())
            .unwrap_or_default()
    }

    /// Top-level functions/classes by name (FastAPI Depends resolution).
    pub fn top_level_functions_and_classes(&self) -> HashMap<String, Vec<&SymbolRecord>> {
        let mut out: HashMap<String, Vec<&SymbolRecord>> = HashMap::new();
        for rec in &self.records {
            if rec.kind != "function" && rec.kind != "class" {
                continue;
            }
            if rec.symbol_id.matches("::").count() != 1 {
                continue;
            }
            out.entry(rec.name.clone()).or_default().push(rec);
        }
        out
    }

    /// Find a Django-style model class by unqualified name, optionally
    /// restricted to Python files (mirrors `findModelSymbol`).
    pub fn find_model_symbol(
        &self,
        model_name: &str,
        python_file_ids: &[i64],
    ) -> Option<&SymbolRecord> {
        if let Some(direct) = self.find_by_fqn(model_name) {
            return Some(direct);
        }
        for file_id in python_file_ids {
            if let Some(list) = self.by_file.get(file_id) {
                for idx in list {
                    let rec = &self.records[*idx];
                    if rec.kind == "class" && rec.name == model_name {
                        return Some(rec);
                    }
                }
            }
        }
        None
    }

    /// One symbol in a file by kind + name (TS `symbols.find(...)`).
    pub fn find_in_file(&self, file_id: i64, kind: &str, name: &str) -> Option<&SymbolRecord> {
        self.by_file.get(&file_id).and_then(|list| {
            list.iter()
                .map(|idx| &self.records[*idx])
                .find(|rec| rec.kind == kind && rec.name == name)
        })
    }
}

/// A fully anchored edge ready for persistence.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedEdge {
    pub edge_type: String,
    pub source: NodeRef,
    pub target: NodeRef,
    pub metadata: Option<serde_json::Value>,
    pub resolution: String,
}

impl ResolvedEdge {
    pub fn new(
        edge_type: impl Into<String>,
        source: NodeRef,
        target: NodeRef,
        metadata: Option<serde_json::Value>,
    ) -> Self {
        Self {
            edge_type: edge_type.into(),
            source,
            target,
            metadata,
            resolution: "ast_resolved".to_string(),
        }
    }

    pub fn between_symbols(
        edge_type: impl Into<String>,
        source_symbol_id: &str,
        target_symbol_id: &str,
        metadata: Option<serde_json::Value>,
    ) -> Self {
        Self::new(
            edge_type,
            NodeRef::Symbol(source_symbol_id.to_string()),
            NodeRef::Symbol(target_symbol_id.to_string()),
            metadata,
        )
    }

    pub fn from_symbol_to_file(
        edge_type: impl Into<String>,
        source_symbol_id: &str,
        target_path: &str,
        metadata: Option<serde_json::Value>,
    ) -> Self {
        Self::new(
            edge_type,
            NodeRef::Symbol(source_symbol_id.to_string()),
            NodeRef::File(target_path.to_string()),
            metadata,
        )
    }

    pub fn from_file_to_symbol(
        edge_type: impl Into<String>,
        source_path: &str,
        target_symbol_id: &str,
        metadata: Option<serde_json::Value>,
    ) -> Self {
        Self::new(
            edge_type,
            NodeRef::File(source_path.to_string()),
            NodeRef::Symbol(target_symbol_id.to_string()),
            metadata,
        )
    }

    pub fn with_resolution(mut self, resolution: &str) -> Self {
        self.resolution = resolution.to_string();
        self
    }

    pub fn from_raw(raw: &RawEdge, symbols: &SymbolIndex) -> Option<Self> {
        let source = anchor_from_raw(
            raw.source_symbol_id.as_deref(),
            raw.source_node_type.as_deref(),
            raw.source_ref_id,
            symbols,
        )?;
        let target = anchor_from_raw(
            raw.target_symbol_id.as_deref(),
            raw.target_node_type.as_deref(),
            raw.target_ref_id,
            symbols,
        )?;
        Some(Self {
            edge_type: raw.edge_type.clone(),
            source,
            target,
            metadata: raw.metadata.clone(),
            resolution: raw
                .resolution
                .clone()
                .unwrap_or_else(|| "ast_resolved".to_string()),
        })
    }
}

fn anchor_from_raw(
    symbol_id: Option<&str>,
    node_type: Option<&str>,
    ref_id: Option<i64>,
    symbols: &SymbolIndex,
) -> Option<NodeRef> {
    if let Some(symbol_id) = symbol_id {
        if symbols.by_symbol_id(symbol_id).is_some() {
            return Some(NodeRef::Symbol(symbol_id.to_string()));
        }
        return None;
    }
    match (node_type, ref_id) {
        (Some("symbol"), Some(id)) => symbols
            .by_id(id)
            .map(|rec| NodeRef::Symbol(rec.symbol_id.clone())),
        // File-node raw edges need a file path (callers resolve them directly).
        (Some("file"), Some(_)) => None,
        _ => None,
    }
}
