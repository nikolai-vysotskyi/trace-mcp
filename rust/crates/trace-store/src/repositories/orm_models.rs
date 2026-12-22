// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! ORM model / association repository (Mongoose, Sequelize, SQLAlchemy,
//! Django, Prisma, TypeORM, Drizzle) plus React Native screens.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::repositories::{create_node, execute_cached, query_row_cached};
use crate::store::Store;

const ORM_MODEL_COLS: &str =
    "m.id, m.file_id, m.name, m.orm, m.collection_or_table, m.fields, m.options, m.metadata";
const ORM_ASSOC_COLS: &str =
    "a.id, a.source_model_id, a.target_model_id, a.target_model_name, a.kind, a.options, \
     a.file_id, a.line";
const RN_SCREEN_COLS: &str =
    "s.id, s.file_id, s.name, s.component_path, s.navigator_type, s.options, s.deep_link, s.metadata";

/// Row from the `orm_models` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrmModelRow {
    pub id: i64,
    pub file_id: i64,
    pub name: String,
    pub orm: String,
    pub collection_or_table: Option<String>,
    pub fields: Option<String>,
    pub options: Option<String>,
    pub metadata: Option<String>,
}

/// Row from the `orm_associations` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OrmAssociationRow {
    pub id: i64,
    pub source_model_id: i64,
    pub target_model_id: Option<i64>,
    pub target_model_name: Option<String>,
    pub kind: String,
    pub options: Option<String>,
    pub file_id: Option<i64>,
    pub line: Option<i64>,
}

/// Row from the `rn_screens` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RnScreenRow {
    pub id: i64,
    pub file_id: i64,
    pub name: String,
    pub component_path: Option<String>,
    pub navigator_type: Option<String>,
    pub options: Option<String>,
    pub deep_link: Option<String>,
    pub metadata: Option<String>,
}

/// Framework-plugin input for `insert_orm_model` (mirrors TS `RawOrmModel`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawOrmModel {
    pub name: String,
    pub orm: String,
    #[serde(alias = "collectionOrTable")]
    pub collection_or_table: Option<String>,
    pub fields: Option<Vec<serde_json::Value>>,
    pub options: Option<serde_json::Value>,
    pub metadata: Option<serde_json::Value>,
}

impl RawOrmModel {
    pub fn new(name: impl Into<String>, orm: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            orm: orm.into(),
            ..Default::default()
        }
    }
}

/// Input for `insert_orm_association` (mirrors TS `RawOrmAssociation`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawOrmAssociation {
    #[serde(alias = "sourceModelName")]
    pub source_model_name: String,
    #[serde(alias = "targetModelName")]
    pub target_model_name: String,
    pub kind: String,
    pub options: Option<serde_json::Value>,
    pub line: Option<i64>,
}

/// Framework-plugin input for `insert_rn_screen` (mirrors TS `RawRnScreen`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawRnScreen {
    pub name: String,
    #[serde(alias = "componentPath")]
    pub component_path: Option<String>,
    #[serde(alias = "navigatorType")]
    pub navigator_type: Option<String>,
    pub options: Option<serde_json::Value>,
    #[serde(alias = "deepLink")]
    pub deep_link: Option<String>,
    pub metadata: Option<serde_json::Value>,
}

fn map_orm_model(row: &Row<'_>) -> rusqlite::Result<OrmModelRow> {
    Ok(OrmModelRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        name: row.get(2)?,
        orm: row.get(3)?,
        collection_or_table: row.get(4)?,
        fields: row.get(5)?,
        options: row.get(6)?,
        metadata: row.get(7)?,
    })
}

fn map_orm_association(row: &Row<'_>) -> rusqlite::Result<OrmAssociationRow> {
    Ok(OrmAssociationRow {
        id: row.get(0)?,
        source_model_id: row.get(1)?,
        target_model_id: row.get(2)?,
        target_model_name: row.get(3)?,
        kind: row.get(4)?,
        options: row.get(5)?,
        file_id: row.get(6)?,
        line: row.get(7)?,
    })
}

fn map_rn_screen(row: &Row<'_>) -> rusqlite::Result<RnScreenRow> {
    Ok(RnScreenRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        name: row.get(2)?,
        component_path: row.get(3)?,
        navigator_type: row.get(4)?,
        options: row.get(5)?,
        deep_link: row.get(6)?,
        metadata: row.get(7)?,
    })
}

pub fn insert_orm_model(conn: &Connection, file_id: i64, model: &RawOrmModel) -> Result<i64> {
    let fields = match &model.fields {
        Some(values) => Some(
            serde_json::to_string(values)
                .map_err(|e| TraceError::Db(format!("serialize ORM fields: {e}")))?,
        ),
        None => None,
    };
    execute_cached(
        conn,
        "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, options, metadata) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            file_id,
            model.name,
            model.orm,
            model.collection_or_table,
            fields,
            model.options.as_ref().map(|v| v.to_string()),
            model.metadata.as_ref().map(|v| v.to_string()),
        ],
    )?;
    let model_id = conn.last_insert_rowid();
    let _ = create_node(conn, "orm_model", model_id)?;
    Ok(model_id)
}

pub fn get_orm_model_by_name(conn: &Connection, name: &str) -> Result<Option<OrmModelRow>> {
    let sql = format!("SELECT {ORM_MODEL_COLS} FROM orm_models m WHERE m.name = ?1 LIMIT 1");
    query_row_cached(conn, &sql, [name], map_orm_model)
        .optional()
        .map_err(TraceError::db)
}

pub fn get_orm_models_by_orm(conn: &Connection, orm: &str) -> Result<Vec<OrmModelRow>> {
    let sql = format!("SELECT {ORM_MODEL_COLS} FROM orm_models m WHERE m.orm = ?1");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([orm], map_orm_model)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_all_orm_models(conn: &Connection) -> Result<Vec<OrmModelRow>> {
    let sql = format!("SELECT {ORM_MODEL_COLS} FROM orm_models m");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt.query_map([], map_orm_model).map_err(TraceError::db)?;
    collect(rows)
}

#[allow(clippy::too_many_arguments)]
pub fn insert_orm_association(
    conn: &Connection,
    source_model_id: i64,
    target_model_id: Option<i64>,
    target_model_name: &str,
    kind: &str,
    options: Option<&serde_json::Value>,
    file_id: Option<i64>,
    line: Option<i64>,
) -> Result<i64> {
    execute_cached(
        conn,
        "INSERT INTO orm_associations \
         (source_model_id, target_model_id, target_model_name, kind, options, file_id, line) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            source_model_id,
            target_model_id,
            target_model_name,
            kind,
            options.map(|v| v.to_string()),
            file_id,
            line,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Associations for a set of files, mirroring TS chunking/dedup:
/// rows declared *in* those files or unresolved rows targeting models in
/// those files are returned; chunked at 500 to stay under SQLite's variable
/// limit with two `IN` lists.
pub fn get_all_orm_associations(
    conn: &Connection,
    file_ids: Option<&[i64]>,
) -> Result<Vec<OrmAssociationRow>> {
    let Some(file_ids) = file_ids else {
        let sql = format!("SELECT {ORM_ASSOC_COLS} FROM orm_associations a");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], map_orm_association)
            .map_err(TraceError::db)?;
        return collect(rows);
    };
    if file_ids.is_empty() {
        let sql = format!("SELECT {ORM_ASSOC_COLS} FROM orm_associations a");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], map_orm_association)
            .map_err(TraceError::db)?;
        return collect(rows);
    }

    let mut out: Vec<OrmAssociationRow> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    const CHUNK: usize = 500;
    for chunk in file_ids.chunks(CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT {ORM_ASSOC_COLS} FROM orm_associations a \
             WHERE a.file_id IN ({placeholders}) \
                OR (a.target_model_id IS NULL \
                    AND a.target_model_name IN \
                        (SELECT name FROM orm_models WHERE file_id IN ({placeholders})))"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let mut values: Vec<i64> = Vec::with_capacity(chunk.len() * 2);
        values.extend_from_slice(chunk);
        values.extend_from_slice(chunk);
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(values.iter()),
                map_orm_association,
            )
            .map_err(TraceError::db)?;
        for row in rows {
            let row = row.map_err(TraceError::db)?;
            if seen.insert(row.id) {
                out.push(row);
            }
        }
    }
    Ok(out)
}

pub fn get_orm_associations_by_model(
    conn: &Connection,
    model_id: i64,
) -> Result<Vec<OrmAssociationRow>> {
    let sql =
        format!("SELECT {ORM_ASSOC_COLS} FROM orm_associations a WHERE a.source_model_id = ?1");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([model_id], map_orm_association)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn insert_rn_screen(conn: &Connection, file_id: i64, screen: &RawRnScreen) -> Result<i64> {
    execute_cached(
        conn,
        "INSERT INTO rn_screens \
         (file_id, name, component_path, navigator_type, options, deep_link, metadata) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            file_id,
            screen.name,
            screen.component_path,
            screen.navigator_type,
            screen.options.as_ref().map(|v| v.to_string()),
            screen.deep_link,
            screen.metadata.as_ref().map(|v| v.to_string()),
        ],
    )?;
    let screen_id = conn.last_insert_rowid();
    let _ = create_node(conn, "rn_screen", screen_id)?;
    Ok(screen_id)
}

pub fn get_rn_screen_by_name(conn: &Connection, name: &str) -> Result<Option<RnScreenRow>> {
    let sql = format!("SELECT {RN_SCREEN_COLS} FROM rn_screens s WHERE s.name = ?1 LIMIT 1");
    query_row_cached(conn, &sql, [name], map_rn_screen)
        .optional()
        .map_err(TraceError::db)
}

pub fn get_all_rn_screens(conn: &Connection) -> Result<Vec<RnScreenRow>> {
    let sql = format!("SELECT {RN_SCREEN_COLS} FROM rn_screens s");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt.query_map([], map_rn_screen).map_err(TraceError::db)?;
    collect(rows)
}

fn collect<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Lightweight wrapper mirroring TS `DomainRepository`'s ORM/screen methods.
pub struct OrmModelsRepository<'a> {
    conn: &'a Connection,
}

impl<'a> OrmModelsRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_orm_model(&self, file_id: i64, model: &RawOrmModel) -> Result<i64> {
        insert_orm_model(self.conn, file_id, model)
    }

    pub fn get_orm_model_by_name(&self, name: &str) -> Result<Option<OrmModelRow>> {
        get_orm_model_by_name(self.conn, name)
    }

    pub fn get_orm_models_by_orm(&self, orm: &str) -> Result<Vec<OrmModelRow>> {
        get_orm_models_by_orm(self.conn, orm)
    }

    pub fn get_all_orm_models(&self) -> Result<Vec<OrmModelRow>> {
        get_all_orm_models(self.conn)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_orm_association(
        &self,
        source_model_id: i64,
        target_model_id: Option<i64>,
        target_model_name: &str,
        kind: &str,
        options: Option<&serde_json::Value>,
        file_id: Option<i64>,
        line: Option<i64>,
    ) -> Result<i64> {
        insert_orm_association(
            self.conn,
            source_model_id,
            target_model_id,
            target_model_name,
            kind,
            options,
            file_id,
            line,
        )
    }

    pub fn get_all_orm_associations(
        &self,
        file_ids: Option<&[i64]>,
    ) -> Result<Vec<OrmAssociationRow>> {
        get_all_orm_associations(self.conn, file_ids)
    }

    pub fn get_orm_associations_by_model(&self, model_id: i64) -> Result<Vec<OrmAssociationRow>> {
        get_orm_associations_by_model(self.conn, model_id)
    }
}

impl Store {
    pub fn insert_orm_model(&self, file_id: i64, model: &RawOrmModel) -> Result<i64> {
        insert_orm_model(self.connection(), file_id, model)
    }

    pub fn get_orm_model_by_name(&self, name: &str) -> Result<Option<OrmModelRow>> {
        get_orm_model_by_name(self.connection(), name)
    }

    pub fn get_orm_models_by_orm(&self, orm: &str) -> Result<Vec<OrmModelRow>> {
        get_orm_models_by_orm(self.connection(), orm)
    }

    pub fn get_all_orm_models(&self) -> Result<Vec<OrmModelRow>> {
        get_all_orm_models(self.connection())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_orm_association(
        &self,
        source_model_id: i64,
        target_model_id: Option<i64>,
        target_model_name: &str,
        kind: &str,
        options: Option<&serde_json::Value>,
        file_id: Option<i64>,
        line: Option<i64>,
    ) -> Result<i64> {
        insert_orm_association(
            self.connection(),
            source_model_id,
            target_model_id,
            target_model_name,
            kind,
            options,
            file_id,
            line,
        )
    }

    pub fn get_all_orm_associations(
        &self,
        file_ids: Option<&[i64]>,
    ) -> Result<Vec<OrmAssociationRow>> {
        get_all_orm_associations(self.connection(), file_ids)
    }

    pub fn get_orm_associations_by_model(&self, model_id: i64) -> Result<Vec<OrmAssociationRow>> {
        get_orm_associations_by_model(self.connection(), model_id)
    }

    pub fn insert_rn_screen(&self, file_id: i64, screen: &RawRnScreen) -> Result<i64> {
        insert_rn_screen(self.connection(), file_id, screen)
    }

    pub fn get_rn_screen_by_name(&self, name: &str) -> Result<Option<RnScreenRow>> {
        get_rn_screen_by_name(self.connection(), name)
    }

    pub fn get_all_rn_screens(&self) -> Result<Vec<RnScreenRow>> {
        get_all_rn_screens(self.connection())
    }
}
