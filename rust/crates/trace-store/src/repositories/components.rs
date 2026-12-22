// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Components repository (Vue/React framework components).

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::repositories::{create_node, execute_cached, query_row_cached};
use crate::store::Store;

const COMPONENT_COLS: &str =
    "c.id, c.file_id, c.name, c.kind, c.props, c.emits, c.slots, c.composables, c.framework";

/// Row from the `components` table (schema v37).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ComponentRow {
    pub id: i64,
    pub file_id: i64,
    pub name: String,
    pub kind: String,
    pub props: Option<String>,
    pub emits: Option<String>,
    pub slots: Option<String>,
    pub composables: Option<String>,
    pub framework: String,
}

/// Framework-plugin input for `insert_component` (mirrors TS `RawComponent`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawComponent {
    pub name: String,
    pub kind: String,
    pub props: Option<serde_json::Value>,
    pub emits: Option<Vec<String>>,
    pub slots: Option<Vec<String>>,
    pub composables: Option<Vec<String>>,
    pub framework: String,
}

impl RawComponent {
    pub fn new(
        name: impl Into<String>,
        kind: impl Into<String>,
        framework: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            framework: framework.into(),
            ..Default::default()
        }
    }
}

fn map_component(row: &Row<'_>) -> rusqlite::Result<ComponentRow> {
    Ok(ComponentRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        name: row.get(2)?,
        kind: row.get(3)?,
        props: row.get(4)?,
        emits: row.get(5)?,
        slots: row.get(6)?,
        composables: row.get(7)?,
        framework: row.get(8)?,
    })
}

pub fn insert_component(conn: &Connection, file_id: i64, component: &RawComponent) -> Result<i64> {
    let props = component.props.as_ref().map(|v| v.to_string());
    let emits = serialize_string_list(&component.emits)?;
    let slots = serialize_string_list(&component.slots)?;
    let composables = serialize_string_list(&component.composables)?;

    execute_cached(
        conn,
        "INSERT INTO components (file_id, name, kind, props, emits, slots, composables, framework) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            file_id,
            component.name,
            component.kind,
            props,
            emits,
            slots,
            composables,
            component.framework,
        ],
    )?;
    let component_id = conn.last_insert_rowid();
    let _ = create_node(conn, "component", component_id)?;
    Ok(component_id)
}

fn serialize_string_list(value: &Option<Vec<String>>) -> Result<Option<String>> {
    match value {
        Some(items) => serde_json::to_string(items)
            .map(Some)
            .map_err(|e| TraceError::Db(format!("serialize component list: {e}"))),
        None => Ok(None),
    }
}

pub fn get_component_by_file_id(conn: &Connection, file_id: i64) -> Result<Option<ComponentRow>> {
    let sql = format!("SELECT {COMPONENT_COLS} FROM components c WHERE c.file_id = ?1 LIMIT 1");
    query_row_cached(conn, &sql, [file_id], map_component)
        .optional()
        .map_err(TraceError::db)
}

pub fn get_component_by_name(conn: &Connection, name: &str) -> Result<Option<ComponentRow>> {
    let sql = format!("SELECT {COMPONENT_COLS} FROM components c WHERE c.name = ?1 LIMIT 1");
    query_row_cached(conn, &sql, [name], map_component)
        .optional()
        .map_err(TraceError::db)
}

pub fn get_all_components(conn: &Connection) -> Result<Vec<ComponentRow>> {
    let sql = format!("SELECT {COMPONENT_COLS} FROM components c");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt.query_map([], map_component).map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Lightweight wrapper mirroring TS `DomainRepository`'s component methods.
pub struct ComponentsRepository<'a> {
    conn: &'a Connection,
}

impl<'a> ComponentsRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_component(&self, file_id: i64, component: &RawComponent) -> Result<i64> {
        insert_component(self.conn, file_id, component)
    }

    pub fn get_component_by_file_id(&self, file_id: i64) -> Result<Option<ComponentRow>> {
        get_component_by_file_id(self.conn, file_id)
    }

    pub fn get_component_by_name(&self, name: &str) -> Result<Option<ComponentRow>> {
        get_component_by_name(self.conn, name)
    }

    pub fn get_all_components(&self) -> Result<Vec<ComponentRow>> {
        get_all_components(self.conn)
    }
}

impl Store {
    pub fn insert_component(&self, file_id: i64, component: &RawComponent) -> Result<i64> {
        insert_component(self.connection(), file_id, component)
    }

    pub fn get_component_by_file_id(&self, file_id: i64) -> Result<Option<ComponentRow>> {
        get_component_by_file_id(self.connection(), file_id)
    }

    pub fn get_component_by_name(&self, name: &str) -> Result<Option<ComponentRow>> {
        get_component_by_name(self.connection(), name)
    }

    pub fn get_all_components(&self) -> Result<Vec<ComponentRow>> {
        get_all_components(self.connection())
    }
}
