// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Raw integration artifacts emitted by backend framework plugins.
//!
//! Shapes mirror the TypeScript `RawRoute` / `RawMigration` / `RawOrmModel` /
//! `RawOrmAssociation` / `RawEdge` plugin API (camelCase JSON) so snapshots can
//! be compared side by side with the TS implementation.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// One declared edge type (mirrors `EdgeTypeDeclaration`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeDeclaration {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
}

/// Route extracted by a framework integration plugin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawRoute {
    pub method: String,
    pub uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub controller_symbol_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handler: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub middleware: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

impl RawRoute {
    pub fn new(method: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            uri: uri.into(),
            ..Default::default()
        }
    }
}

/// Migration extracted by a framework integration plugin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawMigration {
    pub table_name: String,
    /// `create` | `alter` | `drop`.
    pub operation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub columns: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indices: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
}

/// ORM model extracted by a framework integration plugin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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

/// ORM association extracted by a framework integration plugin.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawOrmAssociation {
    pub source_model_name: String,
    pub target_model_name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
}

/// Edge emitted by a framework plugin before persistence / anchor resolution.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawEdge {
    pub edge_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_symbol_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_node_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ref_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_symbol_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_node_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_ref_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

impl RawEdge {
    /// Metadata-only edge (no source anchor). These are dropped by
    /// `storeRawEdges` in TS and therefore by our parity persistence path.
    pub fn metadata_only(edge_type: impl Into<String>, metadata: Option<Value>) -> Self {
        Self {
            edge_type: edge_type.into(),
            metadata,
            ..Default::default()
        }
    }

    pub fn anchored_symbols(
        edge_type: impl Into<String>,
        source_symbol_id: impl Into<String>,
        target_symbol_id: impl Into<String>,
        metadata: Option<Value>,
    ) -> Self {
        Self {
            edge_type: edge_type.into(),
            source_symbol_id: Some(source_symbol_id.into()),
            target_symbol_id: Some(target_symbol_id.into()),
            resolution: Some("ast_resolved".to_string()),
            metadata,
            ..Default::default()
        }
    }

    pub fn anchored_file_symbol(
        edge_type: impl Into<String>,
        source_node_type: &str,
        source_ref_id: i64,
        target_symbol_id: impl Into<String>,
        metadata: Option<Value>,
    ) -> Self {
        Self {
            edge_type: edge_type.into(),
            source_node_type: Some(source_node_type.to_string()),
            source_ref_id: Some(source_ref_id),
            target_symbol_id: Some(target_symbol_id.into()),
            resolution: Some("ast_resolved".to_string()),
            metadata,
            ..Default::default()
        }
    }

    pub fn anchored_symbols_raw_ids(
        edge_type: impl Into<String>,
        source_node_type: &str,
        source_ref_id: i64,
        target_node_type: &str,
        target_ref_id: i64,
        metadata: Option<Value>,
    ) -> Self {
        Self {
            edge_type: edge_type.into(),
            source_node_type: Some(source_node_type.to_string()),
            source_ref_id: Some(source_ref_id),
            target_node_type: Some(target_node_type.to_string()),
            target_ref_id: Some(target_ref_id),
            resolution: Some("ast_resolved".to_string()),
            metadata,
            ..Default::default()
        }
    }
}

/// Everything one framework plugin extracted from one file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub framework_role: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<RawRoute>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrations: Vec<RawMigration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orm_models: Vec<RawOrmModel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orm_associations: Vec<RawOrmAssociation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<RawEdge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl IntegrationResult {
    pub fn has_output(&self) -> bool {
        self.framework_role.is_some()
            || !self.routes.is_empty()
            || !self.migrations.is_empty()
            || !self.orm_models.is_empty()
            || !self.orm_associations.is_empty()
            || !self.edges.is_empty()
    }

    pub fn set_role_if_none(&mut self, role: &str) {
        if self.framework_role.is_none() {
            self.framework_role = Some(role.to_string());
        }
    }

    pub fn set_role(&mut self, role: &str) {
        self.framework_role = Some(role.to_string());
    }
}

/// Helper: build a metadata object, skipping absent optional fields (matching
/// how JS `JSON.stringify` drops `undefined` properties).
pub fn metadata(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        if !value.is_null() {
            map.insert(key.to_string(), value);
        }
    }
    Value::Object(map)
}

/// Helper: like [`metadata`] but keeps explicit `null` values (TS plugins that
/// assign `null` properties serialize them).
pub fn metadata_keep_nulls(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}
