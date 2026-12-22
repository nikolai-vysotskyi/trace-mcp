// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `.env` key metadata repository (keys only — values are never stored).

use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::repositories::execute_cached;
use crate::store::Store;

const ENV_VAR_COLS: &str =
    "ev.id, ev.file_id, ev.key, ev.value_type, ev.value_format, ev.comment, ev.quoted, ev.line";

/// Row from the `env_vars` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvVarRow {
    pub id: i64,
    pub file_id: i64,
    pub key: String,
    pub value_type: String,
    pub value_format: Option<String>,
    pub comment: Option<String>,
    pub quoted: i64,
    pub line: Option<i64>,
}

/// Row joined with the owning file path (`getAllEnvVars` / `searchEnvVars`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvVarWithFilePath {
    pub id: i64,
    pub file_id: i64,
    pub key: String,
    pub value_type: String,
    pub value_format: Option<String>,
    pub comment: Option<String>,
    pub quoted: i64,
    pub line: Option<i64>,
    pub file_path: String,
}

/// Input for `insert_env_var` (keys + type metadata, never the value).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct EnvVarInput {
    pub key: String,
    #[serde(alias = "valueType")]
    pub value_type: String,
    #[serde(alias = "valueFormat")]
    pub value_format: Option<String>,
    pub comment: Option<String>,
    pub quoted: bool,
    pub line: Option<i64>,
}

impl EnvVarInput {
    pub fn new(key: impl Into<String>, value_type: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value_type: value_type.into(),
            ..Default::default()
        }
    }
}

fn map_env_var(row: &Row<'_>) -> rusqlite::Result<EnvVarRow> {
    Ok(EnvVarRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        key: row.get(2)?,
        value_type: row.get(3)?,
        value_format: row.get(4)?,
        comment: row.get(5)?,
        quoted: row.get(6)?,
        line: row.get(7)?,
    })
}

fn map_env_var_with_file(row: &Row<'_>) -> rusqlite::Result<EnvVarWithFilePath> {
    Ok(EnvVarWithFilePath {
        id: row.get(0)?,
        file_id: row.get(1)?,
        key: row.get(2)?,
        value_type: row.get(3)?,
        value_format: row.get(4)?,
        comment: row.get(5)?,
        quoted: row.get(6)?,
        line: row.get(7)?,
        file_path: row.get(8)?,
    })
}

pub fn insert_env_var(conn: &Connection, file_id: i64, entry: &EnvVarInput) -> Result<i64> {
    execute_cached(
        conn,
        "INSERT INTO env_vars (file_id, key, value_type, value_format, comment, quoted, line) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            file_id,
            entry.key,
            entry.value_type,
            entry.value_format,
            entry.comment,
            if entry.quoted { 1 } else { 0 },
            entry.line,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn delete_env_vars_by_file(conn: &Connection, file_id: i64) -> Result<()> {
    execute_cached(conn, "DELETE FROM env_vars WHERE file_id = ?1", [file_id])?;
    Ok(())
}

pub fn get_env_vars_by_file(conn: &Connection, file_id: i64) -> Result<Vec<EnvVarRow>> {
    let sql =
        format!("SELECT {ENV_VAR_COLS} FROM env_vars ev WHERE ev.file_id = ?1 ORDER BY ev.line");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], map_env_var)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_all_env_vars(conn: &Connection) -> Result<Vec<EnvVarWithFilePath>> {
    let sql = format!(
        "SELECT {ENV_VAR_COLS}, f.path AS file_path FROM env_vars ev \
         JOIN files f ON ev.file_id = f.id ORDER BY f.path, ev.line"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], map_env_var_with_file)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn search_env_vars(conn: &Connection, pattern: &str) -> Result<Vec<EnvVarWithFilePath>> {
    let sql = format!(
        "SELECT {ENV_VAR_COLS}, f.path AS file_path FROM env_vars ev \
         JOIN files f ON ev.file_id = f.id \
         WHERE ev.key LIKE ?1 ORDER BY f.path, ev.line"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([format!("%{pattern}%")], map_env_var_with_file)
        .map_err(TraceError::db)?;
    collect(rows)
}

fn collect<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Lightweight wrapper mirroring TS `AnalyticsRepository`'s env-var methods.
pub struct EnvVarsRepository<'a> {
    conn: &'a Connection,
}

impl<'a> EnvVarsRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_env_var(&self, file_id: i64, entry: &EnvVarInput) -> Result<i64> {
        insert_env_var(self.conn, file_id, entry)
    }

    pub fn delete_env_vars_by_file(&self, file_id: i64) -> Result<()> {
        delete_env_vars_by_file(self.conn, file_id)
    }

    pub fn get_env_vars_by_file(&self, file_id: i64) -> Result<Vec<EnvVarRow>> {
        get_env_vars_by_file(self.conn, file_id)
    }

    pub fn get_all_env_vars(&self) -> Result<Vec<EnvVarWithFilePath>> {
        get_all_env_vars(self.conn)
    }

    pub fn search_env_vars(&self, pattern: &str) -> Result<Vec<EnvVarWithFilePath>> {
        search_env_vars(self.conn, pattern)
    }
}

impl Store {
    pub fn insert_env_var(&self, file_id: i64, entry: &EnvVarInput) -> Result<i64> {
        insert_env_var(self.connection(), file_id, entry)
    }

    pub fn delete_env_vars_by_file(&self, file_id: i64) -> Result<()> {
        delete_env_vars_by_file(self.connection(), file_id)
    }

    pub fn get_env_vars_by_file(&self, file_id: i64) -> Result<Vec<EnvVarRow>> {
        get_env_vars_by_file(self.connection(), file_id)
    }

    pub fn get_all_env_vars(&self) -> Result<Vec<EnvVarWithFilePath>> {
        get_all_env_vars(self.connection())
    }

    pub fn search_env_vars(&self, pattern: &str) -> Result<Vec<EnvVarWithFilePath>> {
        search_env_vars(self.connection(), pattern)
    }
}
