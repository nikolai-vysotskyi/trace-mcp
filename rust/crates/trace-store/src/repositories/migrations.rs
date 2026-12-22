// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Application migrations repository plus read access to the schema
//! migration bookkeeping table (`schema_migrations`).

use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::repositories::{create_node, execute_cached};
use crate::store::Store;

const MIGRATION_COLS: &str =
    "m.id, m.file_id, m.table_name, m.operation, m.columns, m.indices, m.timestamp";

/// Row from the `migrations` table (ORM/schema migration files).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MigrationRow {
    pub id: i64,
    pub file_id: i64,
    pub table_name: String,
    pub operation: String,
    pub columns: Option<String>,
    pub indices: Option<String>,
    pub timestamp: Option<String>,
}

/// Row from the schema bookkeeping table `schema_migrations`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchemaMigrationRow {
    pub version: i64,
    pub applied_at: String,
}

/// Framework-plugin input for `insert_migration` (mirrors TS `RawMigration`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawMigration {
    #[serde(alias = "tableName")]
    pub table_name: String,
    pub operation: String,
    pub columns: Option<Vec<serde_json::Value>>,
    pub indices: Option<Vec<serde_json::Value>>,
    pub timestamp: Option<String>,
}

impl RawMigration {
    pub fn new(table_name: impl Into<String>, operation: impl Into<String>) -> Self {
        Self {
            table_name: table_name.into(),
            operation: operation.into(),
            ..Default::default()
        }
    }
}

fn map_migration(row: &Row<'_>) -> rusqlite::Result<MigrationRow> {
    Ok(MigrationRow {
        id: row.get(0)?,
        file_id: row.get(1)?,
        table_name: row.get(2)?,
        operation: row.get(3)?,
        columns: row.get(4)?,
        indices: row.get(5)?,
        timestamp: row.get(6)?,
    })
}

pub fn insert_migration(conn: &Connection, file_id: i64, migration: &RawMigration) -> Result<i64> {
    let columns = match &migration.columns {
        Some(values) => Some(
            serde_json::to_string(values)
                .map_err(|e| TraceError::Db(format!("serialize migration columns: {e}")))?,
        ),
        None => None,
    };
    let indices = match &migration.indices {
        Some(values) => Some(
            serde_json::to_string(values)
                .map_err(|e| TraceError::Db(format!("serialize migration indices: {e}")))?,
        ),
        None => None,
    };
    execute_cached(
        conn,
        "INSERT INTO migrations (file_id, table_name, operation, columns, indices, timestamp) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            file_id,
            migration.table_name,
            migration.operation,
            columns,
            indices,
            migration.timestamp,
        ],
    )?;
    let migration_id = conn.last_insert_rowid();
    let _ = create_node(conn, "migration", migration_id)?;
    Ok(migration_id)
}

pub fn get_migrations_by_table(conn: &Connection, table_name: &str) -> Result<Vec<MigrationRow>> {
    let sql = format!(
        "SELECT {MIGRATION_COLS} FROM migrations m WHERE m.table_name = ?1 ORDER BY m.timestamp ASC"
    );
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map([table_name], map_migration)
        .map_err(TraceError::db)?;
    collect(rows)
}

pub fn get_all_migrations(conn: &Connection) -> Result<Vec<MigrationRow>> {
    let sql = format!("SELECT {MIGRATION_COLS} FROM migrations m ORDER BY m.timestamp ASC");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt.query_map([], map_migration).map_err(TraceError::db)?;
    collect(rows)
}

/// All applied/marked schema migrations ordered by version.
pub fn get_schema_migrations(conn: &Connection) -> Result<Vec<SchemaMigrationRow>> {
    let mut stmt = conn
        .prepare_cached("SELECT version, applied_at FROM schema_migrations ORDER BY version")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(SchemaMigrationRow {
                version: row.get(0)?,
                applied_at: row.get(1)?,
            })
        })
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

/// Lightweight wrapper mirroring TS `DomainRepository`'s migration methods.
pub struct MigrationsRepository<'a> {
    conn: &'a Connection,
}

impl<'a> MigrationsRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_migration(&self, file_id: i64, migration: &RawMigration) -> Result<i64> {
        insert_migration(self.conn, file_id, migration)
    }

    pub fn get_migrations_by_table(&self, table_name: &str) -> Result<Vec<MigrationRow>> {
        get_migrations_by_table(self.conn, table_name)
    }

    pub fn get_all_migrations(&self) -> Result<Vec<MigrationRow>> {
        get_all_migrations(self.conn)
    }

    pub fn get_schema_migrations(&self) -> Result<Vec<SchemaMigrationRow>> {
        get_schema_migrations(self.conn)
    }
}

impl Store {
    pub fn insert_migration(&self, file_id: i64, migration: &RawMigration) -> Result<i64> {
        insert_migration(self.connection(), file_id, migration)
    }

    pub fn get_migrations_by_table(&self, table_name: &str) -> Result<Vec<MigrationRow>> {
        get_migrations_by_table(self.connection(), table_name)
    }

    pub fn get_all_migrations(&self) -> Result<Vec<MigrationRow>> {
        get_all_migrations(self.connection())
    }

    pub fn get_schema_migrations(&self) -> Result<Vec<SchemaMigrationRow>> {
        get_schema_migrations(self.connection())
    }

    pub fn schema_migrations(&self) -> Result<Vec<SchemaMigrationRow>> {
        get_schema_migrations(self.connection())
    }
}
