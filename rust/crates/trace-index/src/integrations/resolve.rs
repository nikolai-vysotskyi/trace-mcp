// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Cross-file resolution of integration edges to unified graph nodes.
//!
//! Endpoints are resolved against indexed files, symbols (FQN / name) and
//! extracted components, producing `EdgeSpec`s inserted by the pipeline.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use trace_core::{EdgeSpec, NodeRef, Result, TraceError};
use trace_parse::integrations::{vue, Endpoint, IntegrationOutput};
use trace_store::Store;

use crate::integrations::persist;

#[derive(Debug, Clone)]
struct SymbolRef {
    symbol_id: String,
    kind: String,
}

/// In-memory symbol lookup built from the `symbols` table.
#[derive(Debug, Default)]
pub struct SymbolIndex {
    by_fqn: HashMap<String, Vec<String>>,
    by_name: HashMap<String, Vec<SymbolRef>>,
}

impl SymbolIndex {
    pub fn load(store: &Store) -> Result<Self> {
        let mut stmt = store
            .connection()
            .prepare("SELECT symbol_id, name, kind, fqn FROM symbols ORDER BY symbol_id")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut index = SymbolIndex::default();
        for row in rows {
            let (symbol_id, name, kind, fqn) = row.map_err(TraceError::db)?;
            if let Some(fqn) = fqn.filter(|f| !f.is_empty()) {
                index.by_fqn.entry(fqn).or_default().push(symbol_id.clone());
            }
            index.by_name.entry(name).or_default().push(SymbolRef {
                symbol_id,
                kind: kind.unwrap_or_default(),
            });
        }
        Ok(index)
    }

    fn resolve_fqn(&self, fqn: &str) -> Option<String> {
        self.by_fqn.get(fqn).and_then(|ids| ids.first()).cloned()
    }

    fn resolve_name(&self, name: &str, kind: Option<&str>, current_file: &str) -> Option<String> {
        let candidates = self.by_name.get(name)?;
        let matching: Vec<&SymbolRef> = candidates
            .iter()
            .filter(|c| kind.map(|k| c.kind == k).unwrap_or(true))
            .collect();
        let prefix = format!("{current_file}::");
        matching
            .iter()
            .find(|c| c.symbol_id.starts_with(&prefix))
            .or_else(|| matching.first())
            .map(|c| c.symbol_id.clone())
    }
}

/// Component name (Pascal + kebab variants) → repo-relative file path.
#[derive(Debug, Default)]
pub struct ComponentIndex {
    by_name: HashMap<String, String>,
}

impl ComponentIndex {
    pub fn load(store: &Store) -> Result<Self> {
        let mut stmt = store
            .connection()
            .prepare(
                "SELECT c.name, f.path FROM components c \
                 JOIN files f ON f.id = c.file_id ORDER BY c.id",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        let mut index = ComponentIndex::default();
        for row in rows {
            let (name, path) = row.map_err(TraceError::db)?;
            for variant in [
                name.clone(),
                vue::to_pascal_case(&name),
                vue::to_kebab_case(&name),
            ] {
                index.by_name.entry(variant).or_insert_with(|| path.clone());
            }
        }
        Ok(index)
    }

    fn resolve(&self, tag: &str) -> Option<String> {
        for variant in [
            tag.to_string(),
            vue::to_pascal_case(tag),
            vue::to_kebab_case(tag),
        ] {
            if let Some(path) = self.by_name.get(&variant) {
                return Some(path.clone());
            }
        }
        None
    }
}

/// Indexes shared by all integration edge resolutions in one pipeline run.
pub struct EdgeIndexes {
    pub symbols: SymbolIndex,
    pub components: ComponentIndex,
    pub files: HashSet<String>,
}

impl EdgeIndexes {
    pub fn load(store: &Store, files: HashSet<String>) -> Result<Self> {
        Ok(Self {
            symbols: SymbolIndex::load(store)?,
            components: ComponentIndex::load(store)?,
            files,
        })
    }
}

/// Resolve every integration edge of one file into graph `EdgeSpec`s.
/// Unresolved endpoints are skipped (matching TS, which drops edges without a
/// resolvable source/target).
pub fn resolve_output_edges(
    current_file: &str,
    outputs: &[IntegrationOutput],
    indexes: &EdgeIndexes,
) -> Vec<EdgeSpec> {
    let mut specs = Vec::new();
    for output in outputs {
        for edge in &output.edges {
            let Some(source) = resolve_endpoint(&edge.source, current_file, indexes) else {
                continue;
            };
            let Some(target) = resolve_endpoint(&edge.target, current_file, indexes) else {
                continue;
            };
            let mut metadata = edge.metadata.clone();
            // Blade `<script src>` asset candidates resolve to the first
            // existing file; TS stores the resolved path in edge metadata.
            if matches!(edge.target, Endpoint::FileCandidates(_)) {
                if let (NodeRef::File(path), Some(Value::Object(obj))) =
                    (&target, metadata.as_mut())
                {
                    obj.insert("resolved".to_string(), Value::String(path.clone()));
                }
            }
            let mut spec = EdgeSpec::new(source, target, edge.edge_type.clone());
            if let Some(metadata) = metadata {
                spec.metadata = Some(metadata.to_string());
            }
            specs.push(spec);
        }
    }
    specs
}

fn resolve_endpoint(ep: &Endpoint, current_file: &str, indexes: &EdgeIndexes) -> Option<NodeRef> {
    match ep {
        Endpoint::CurrentFile => Some(NodeRef::File(current_file.to_string())),
        Endpoint::FilePath(path) => indexes
            .files
            .contains(path)
            .then(|| NodeRef::File(path.clone())),
        Endpoint::FileCandidates(paths) => paths
            .iter()
            .find(|p| indexes.files.contains(*p))
            .map(|p| NodeRef::File(p.clone())),
        Endpoint::SymbolFqn(fqn) => indexes.symbols.resolve_fqn(fqn).map(NodeRef::Symbol),
        Endpoint::SymbolName { name, kind } => indexes
            .symbols
            .resolve_name(name, kind.as_deref(), current_file)
            .map(NodeRef::Symbol),
        Endpoint::ComponentName(tag) => indexes.components.resolve(tag).map(NodeRef::File),
    }
}

/// Stable dedupe key for a `NodeRef`.
pub fn node_key(node: &NodeRef) -> String {
    match node {
        NodeRef::File(path) => format!("file:{path}"),
        NodeRef::Symbol(symbol_id) => format!("symbol:{symbol_id}"),
    }
}

/// Link ORM associations left unresolved by persistence ordering.
pub fn link_orm_associations(store: &Store) -> Result<usize> {
    persist::link_orm_associations(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_variants_resolve_both_cases() {
        let mut idx = ComponentIndex::default();
        for variant in [
            "UserCard".to_string(),
            "UserCard".to_string(),
            "user-card".to_string(),
        ] {
            idx.by_name
                .entry(variant)
                .or_insert_with(|| "src/UserCard.vue".to_string());
        }
        assert_eq!(
            idx.resolve("user-card").as_deref(),
            Some("src/UserCard.vue")
        );
        assert_eq!(idx.resolve("UserCard").as_deref(), Some("src/UserCard.vue"));
        assert_eq!(idx.resolve("missing"), None);
    }
}
