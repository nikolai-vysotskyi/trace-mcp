// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Repository modules mirroring the TypeScript `src/db/repositories/*`
//! classes. Each module exposes a lightweight `*Repository` wrapper over a
//! `rusqlite::Connection` plus free functions used by `Store`.

pub mod components;
pub mod env_vars;
pub mod migrations;
pub mod orm_models;
pub mod routes;
pub mod symbol_heritage;

use rusqlite::{params, Connection, OptionalExtension};

use trace_core::{Result, TraceError};

use crate::util::table_exists;

pub use components::{ComponentRow, ComponentsRepository, RawComponent};
pub use env_vars::{EnvVarInput, EnvVarRow, EnvVarWithFilePath, EnvVarsRepository};
pub use migrations::{MigrationRow, MigrationsRepository, RawMigration, SchemaMigrationRow};
pub use orm_models::{
    OrmAssociationRow, OrmModelRow, OrmModelsRepository, RawOrmAssociation, RawOrmModel,
    RawRnScreen, RnScreenRow,
};
pub use routes::{RawRoute, RouteRow, RoutesRepository};
pub use symbol_heritage::{
    HeritageEntry, SymbolHeritageRepository, SymbolHeritageRow, SymbolWithFilePath,
};

/// Execute a parameterized statement through the connection's prepared
/// statement cache (avoids re-parsing the same INSERT/UPDATE/DELETE on every
/// row write).
pub(crate) fn execute_cached<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    params: P,
) -> Result<usize> {
    let mut stmt = conn.prepare_cached(sql).map_err(TraceError::db)?;
    stmt.execute(params).map_err(TraceError::db)
}

/// Insert-or-fetch a unified `nodes` row, mirroring TS `GraphRepository.createNode`.
pub fn create_node(conn: &Connection, node_type: &str, ref_id: i64) -> Result<i64> {
    if let Some(id) = get_node_id(conn, node_type, ref_id)? {
        return Ok(id);
    }
    {
        let mut stmt = conn
            .prepare_cached("INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)")
            .map_err(TraceError::db)?;
        stmt.execute(params![node_type, ref_id])
            .map_err(TraceError::db)?;
    }
    let mut stmt = conn
        .prepare_cached("SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2")
        .map_err(TraceError::db)?;
    stmt.query_row(params![node_type, ref_id], |row| row.get(0))
        .map_err(TraceError::db)
}

/// Look up a unified `nodes.id`, if present.
pub fn get_node_id(conn: &Connection, node_type: &str, ref_id: i64) -> Result<Option<i64>> {
    let mut stmt = conn
        .prepare_cached("SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2")
        .map_err(TraceError::db)?;
    stmt.query_row(params![node_type, ref_id], |row| row.get(0))
        .optional()
        .map_err(TraceError::db)
}

/// Delete every framework/domain entity owned by `file_id`, mirroring
/// TS `FileRepository.deleteEntitiesByFile`:
/// - unresolve ORM associations in other files that target this file's models;
/// - delete matching unified nodes and the rows from `routes`, `components`,
///   `migrations`, `orm_models` and `rn_screens`.
pub fn delete_entities_by_file(conn: &Connection, file_id: i64) -> Result<()> {
    execute_cached(
        conn,
        "UPDATE orm_associations SET target_model_id = NULL \
         WHERE target_model_id IN (SELECT id FROM orm_models WHERE file_id = ?1)",
        [file_id],
    )?;

    for (table, node_type) in [
        ("routes", "route"),
        ("components", "component"),
        ("migrations", "migration"),
        ("orm_models", "orm_model"),
        ("rn_screens", "rn_screen"),
    ] {
        if !table_exists(conn, table)? {
            continue;
        }
        execute_cached(
            conn,
            &format!(
                "DELETE FROM nodes WHERE node_type = ?1 AND ref_id IN \
                 (SELECT id FROM {table} WHERE file_id = ?2)"
            ),
            params![node_type, file_id],
        )?;
        execute_cached(
            conn,
            &format!("DELETE FROM {table} WHERE file_id = ?1"),
            [file_id],
        )?;
    }
    Ok(())
}

pub(crate) fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
