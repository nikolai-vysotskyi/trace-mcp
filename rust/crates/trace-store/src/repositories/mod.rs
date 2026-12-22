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

/// Single-row query through the prepared-statement cache (`Connection::query_row`
/// re-prepares on every call).
pub(crate) fn query_row_cached<T, P, F>(
    conn: &Connection,
    sql: &str,
    params: P,
    f: F,
) -> rusqlite::Result<T>
where
    P: rusqlite::Params,
    F: FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
{
    let mut stmt = conn.prepare_cached(sql)?;
    stmt.query_row(params, f)
}

/// Insert-or-fetch a unified `nodes` row, mirroring TS `GraphRepository.createNode`.
/// Fresh rows resolve in one plain `INSERT OR IGNORE` (avoiding `RETURNING`
/// row-queuing overhead); an existing `(node_type, ref_id)` conflict falls back
/// to `SELECT id`.
pub fn create_node(conn: &Connection, node_type: &str, ref_id: i64) -> Result<i64> {
    let changed = execute_cached(
        conn,
        "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)",
        params![node_type, ref_id],
    )?;
    if changed > 0 {
        return Ok(conn.last_insert_rowid());
    }
    query_row_cached(
        conn,
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        params![node_type, ref_id],
        |row| row.get(0),
    )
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
    crate::util::run_write_tx(conn, |conn| {
        execute_cached(
            conn,
            "UPDATE orm_associations SET target_model_id = NULL \
             WHERE target_model_id IN (SELECT id FROM orm_models WHERE file_id = ?1)",
            [file_id],
        )?;

        const CLEANUP: [(&str, &str, &str); 5] = [
            (
                "routes",
                "DELETE FROM nodes WHERE node_type = 'route' AND ref_id IN \
                 (SELECT id FROM routes WHERE file_id = ?1)",
                "DELETE FROM routes WHERE file_id = ?1",
            ),
            (
                "components",
                "DELETE FROM nodes WHERE node_type = 'component' AND ref_id IN \
                 (SELECT id FROM components WHERE file_id = ?1)",
                "DELETE FROM components WHERE file_id = ?1",
            ),
            (
                "migrations",
                "DELETE FROM nodes WHERE node_type = 'migration' AND ref_id IN \
                 (SELECT id FROM migrations WHERE file_id = ?1)",
                "DELETE FROM migrations WHERE file_id = ?1",
            ),
            (
                "orm_models",
                "DELETE FROM nodes WHERE node_type = 'orm_model' AND ref_id IN \
                 (SELECT id FROM orm_models WHERE file_id = ?1)",
                "DELETE FROM orm_models WHERE file_id = ?1",
            ),
            (
                "rn_screens",
                "DELETE FROM nodes WHERE node_type = 'rn_screen' AND ref_id IN \
                 (SELECT id FROM rn_screens WHERE file_id = ?1)",
                "DELETE FROM rn_screens WHERE file_id = ?1",
            ),
        ];
        for (table, delete_nodes, delete_rows) in CLEANUP {
            if !table_exists(conn, table)? {
                continue;
            }
            execute_cached(conn, delete_nodes, [file_id])?;
            execute_cached(conn, delete_rows, [file_id])?;
        }
        Ok(())
    })
}

pub(crate) fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
