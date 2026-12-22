// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQL persistence for integration entities (routes, components, ORM models
//! and associations) using the v37 schema tables. Mirrors the TS
//! `domain-repository.ts` / `file-persister.ts` insert and cleanup rules.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use trace_core::{Result, TraceError};
use trace_parse::integrations::IntegrationOutput;
use trace_store::Store;

fn db<E: std::fmt::Display>(err: E) -> TraceError {
    TraceError::db(err)
}

/// Run `f` inside a SQLite transaction when `conn` is not already inside one.
/// Nested transactions are avoided so callers (or the pipeline) may wrap a
/// whole batch in an outer transaction.
fn with_transaction<T>(conn: &Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction().map_err(db)?;
        let value = f(&tx)?;
        tx.commit().map_err(db)?;
        Ok(value)
    } else {
        f(conn)
    }
}

/// Insert or update an integration-only file row (no parser symbols) and
/// return its DB id.
pub fn ensure_integration_file(
    store: &Store,
    path: &str,
    language: &str,
    content_hash: &str,
    byte_length: usize,
    mtime_ms: Option<i64>,
) -> Result<i64> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare_cached(
            "INSERT INTO files (path, language, content_hash, byte_length, indexed_at, mtime_ms, status, metadata) \
             VALUES (?1, ?2, ?3, ?4, datetime('now'), ?5, 'ok', '{\"needsEdgeResolution\":true}') \
             ON CONFLICT(path) DO UPDATE SET \
             language = excluded.language, content_hash = excluded.content_hash, \
             byte_length = excluded.byte_length, indexed_at = excluded.indexed_at, \
             mtime_ms = excluded.mtime_ms, status = 'ok', metadata = excluded.metadata \
             RETURNING id",
        )
        .map_err(db)?;
    stmt.query_row(
        params![path, language, content_hash, byte_length as i64, mtime_ms],
        |row| row.get(0),
    )
    .map_err(db)
}

/// DB id of a file by repo-relative path.
pub fn file_id(store: &Store, path: &str) -> Result<Option<i64>> {
    store
        .connection()
        .query_row("SELECT id FROM files WHERE path = ?1", [path], |row| {
            row.get(0)
        })
        .optional()
        .map_err(db)
}

/// Update `files.framework_role` from integration extraction.
pub fn set_framework_role(store: &Store, file_id: i64, role: Option<&str>) -> Result<()> {
    store
        .connection()
        .execute(
            "UPDATE files SET framework_role = ?1 WHERE id = ?2",
            params![role, file_id],
        )
        .map_err(db)?;
    Ok(())
}

/// Remove existing integration entity rows (and their unified nodes) for a
/// file being re-indexed. Mirrors TS `deleteEntitiesByFile`.
///
/// Runs as one transaction (when not already inside one) and only issues
/// `nodes`/`orm_models` writes for rows the file actually owns, avoiding
/// thousands of empty autocommit DELETEs on cold indexing.
pub fn clear_integration_entities(store: &Store, file_id: i64) -> Result<()> {
    with_transaction(store.connection(), |conn| {
        for (select_sql, node_type, delete_sql) in [
            (
                "SELECT id FROM routes WHERE file_id = ?1",
                "route",
                "DELETE FROM routes WHERE id = ?1",
            ),
            (
                "SELECT id FROM components WHERE file_id = ?1",
                "component",
                "DELETE FROM components WHERE id = ?1",
            ),
            (
                "SELECT id FROM migrations WHERE file_id = ?1",
                "migration",
                "DELETE FROM migrations WHERE id = ?1",
            ),
            (
                "SELECT id FROM orm_models WHERE file_id = ?1",
                "orm_model",
                "DELETE FROM orm_models WHERE id = ?1",
            ),
            (
                "SELECT id FROM rn_screens WHERE file_id = ?1",
                "rn_screen",
                "DELETE FROM rn_screens WHERE id = ?1",
            ),
        ] {
            let ids: Vec<i64> = {
                let mut stmt = conn.prepare_cached(select_sql).map_err(db)?;
                let rows = stmt
                    .query_map([file_id], |row| row.get::<_, i64>(0))
                    .map_err(db)?;
                rows.collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(db)?
            };
            if ids.is_empty() {
                continue;
            }
            if node_type == "orm_model" {
                // `orm_associations.target_model_id` has no ON DELETE action:
                // unresolve references in other files before deleting models.
                let placeholders = vec!["?"; ids.len()].join(",");
                let sql = format!(
                    "UPDATE orm_associations SET target_model_id = NULL \
                     WHERE target_model_id IN ({placeholders})"
                );
                conn.execute(&sql, rusqlite::params_from_iter(ids.iter()))
                    .map_err(db)?;
            }
            {
                let mut stmt = conn
                    .prepare_cached("DELETE FROM nodes WHERE node_type = ?1 AND ref_id = ?2")
                    .map_err(db)?;
                for id in &ids {
                    stmt.execute(params![node_type, id]).map_err(db)?;
                }
            }
            {
                let mut stmt = conn.prepare_cached(delete_sql).map_err(db)?;
                for id in &ids {
                    stmt.execute([id]).map_err(db)?;
                }
            }
        }
        conn.execute("DELETE FROM orm_associations WHERE file_id = ?1", [file_id])
            .map_err(db)?;
        Ok(())
    })
}

fn create_node(conn: &Connection, node_type: &str, ref_id: i64) -> Result<()> {
    let mut stmt = conn
        .prepare_cached("INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)")
        .map_err(db)?;
    stmt.execute(params![node_type, ref_id]).map_err(db)?;
    Ok(())
}

/// Persist all integration entities for one file. Existing rows of the file
/// must be cleared beforehand.
pub fn persist_entities(store: &Store, file_id: i64, outputs: &[IntegrationOutput]) -> Result<()> {
    with_transaction(store.connection(), |conn| {
        for output in outputs {
            for route in &output.routes {
                insert_route(conn, file_id, route)?;
            }
            for component in &output.components {
                conn.prepare_cached(
                    "INSERT INTO components (file_id, name, kind, props, emits, slots, composables, framework) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )
                .map_err(db)?
                .execute(params![
                    file_id,
                    component.name,
                    component.kind,
                    component.props.as_ref().map(|v| v.to_string()),
                    component
                        .emits
                        .as_ref()
                        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into())),
                    component
                        .slots
                        .as_ref()
                        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into())),
                    component
                        .composables
                        .as_ref()
                        .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "[]".into())),
                    component.framework,
                ])
                .map_err(db)?;
                let component_id = conn.last_insert_rowid();
                create_node(conn, "component", component_id)?;
            }
            persist_orm(conn, file_id, output)?;
        }
        Ok(())
    })
}

fn insert_route(
    conn: &Connection,
    file_id: i64,
    route: &trace_parse::integrations::RawRoute,
) -> Result<()> {
    let mut controller_symbol_id: Option<i64> = None;
    let mut controller_ref: Option<&str> = None;
    if let Some(reference) = route.controller_ref.as_deref() {
        match reference.parse::<i64>() {
            Ok(id) => controller_symbol_id = Some(id),
            Err(_) => controller_ref = Some(reference),
        }
    }
    let middleware_json = if controller_ref.is_some() || !route.middleware.is_empty() {
        let mut obj = serde_json::Map::new();
        obj.insert("middleware".into(), json!(route.middleware));
        if let Some(reference) = controller_ref {
            obj.insert("controllerRef".into(), json!(reference));
        }
        Some(Value::Object(obj).to_string())
    } else {
        None
    };
    conn.prepare_cached(
        "INSERT INTO routes (method, uri, name, controller_symbol_id, middleware, metadata, file_id, line) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .map_err(db)?
    .execute(params![
        route.method,
        route.uri,
        route.name,
        controller_symbol_id,
        middleware_json,
        route.metadata.as_ref().map(|v| v.to_string()),
        file_id,
        route.line,
    ])
    .map_err(db)?;
    let route_id = conn.last_insert_rowid();
    create_node(conn, "route", route_id)?;
    Ok(())
}

fn persist_orm(conn: &Connection, file_id: i64, output: &IntegrationOutput) -> Result<()> {
    if output.orm_models.is_empty() && output.orm_associations.is_empty() {
        return Ok(());
    }
    let mut model_ids: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for model in &output.orm_models {
        conn.prepare_cached(
            "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, options, metadata) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(db)?
        .execute(params![
            file_id,
            model.name,
            model.orm,
            model.collection_or_table,
            model.fields.as_ref().map(|v| v.to_string()),
            model.options.as_ref().map(|v| v.to_string()),
            model.metadata.as_ref().map(|v| v.to_string()),
        ])
        .map_err(db)?;
        let model_id = conn.last_insert_rowid();
        create_node(conn, "orm_model", model_id)?;
        model_ids.insert(model.name.clone(), model_id);
    }
    for assoc in &output.orm_associations {
        let source_id = match model_ids.get(&assoc.source_model_name) {
            Some(id) => Some(*id),
            None => find_orm_model_id(conn, &assoc.source_model_name)?,
        };
        let Some(source_id) = source_id else {
            continue;
        };
        let target_id = match model_ids.get(&assoc.target_model_name) {
            Some(id) => Some(*id),
            None => find_orm_model_id(conn, &assoc.target_model_name)?,
        };
        conn.prepare_cached(
            "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, kind, options, file_id, line) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(db)?
        .execute(params![
            source_id,
            target_id,
            assoc.target_model_name,
            assoc.kind,
            assoc.options.as_ref().map(|v| v.to_string()),
            file_id,
            assoc.line,
        ])
        .map_err(db)?;
    }
    Ok(())
}

fn find_orm_model_id(conn: &Connection, name: &str) -> Result<Option<i64>> {
    conn.prepare_cached("SELECT id FROM orm_models WHERE name = ?1 ORDER BY id LIMIT 1")
        .map_err(db)?
        .query_row([name], |row| row.get(0))
        .optional()
        .map_err(db)
}

/// Link associations whose target model was persisted after the association
/// row (cross-file TypeORM entities / Prisma models in different files).
pub fn link_orm_associations(store: &Store) -> Result<usize> {
    let conn = store.connection();
    let changed = conn
        .execute(
            "UPDATE orm_associations \
             SET target_model_id = (SELECT id FROM orm_models WHERE name = orm_associations.target_model_name ORDER BY id LIMIT 1) \
             WHERE target_model_id IS NULL \
               AND EXISTS (SELECT 1 FROM orm_models WHERE name = orm_associations.target_model_name)",
            [],
        )
        .map_err(db)?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_store::Store;

    fn demo_output() -> IntegrationOutput {
        let mut out = IntegrationOutput::new("demo");
        out.routes.push(trace_parse::integrations::RawRoute {
            method: "GET".into(),
            uri: "/users".into(),
            name: Some("users.index".into()),
            controller_ref: Some("App\\Http\\Controllers\\UserController::index".into()),
            middleware: vec!["auth".into()],
            line: None,
            metadata: None,
        });
        out
    }

    #[test]
    fn persists_routes_with_controller_ref_and_node() {
        let store = Store::open_in_memory().unwrap();
        let file_id =
            ensure_integration_file(&store, "routes/web.php", "php", "hash", 10, None).unwrap();
        let outputs = vec![demo_output()];
        persist_entities(&store, file_id, &outputs).unwrap();

        let (method, uri, name, middleware): (String, String, Option<String>, Option<String>) =
            store
                .connection()
                .query_row(
                    "SELECT method, uri, name, middleware FROM routes WHERE file_id = ?1",
                    [file_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .unwrap();
        assert_eq!(method, "GET");
        assert_eq!(uri, "/users");
        assert_eq!(name.as_deref(), Some("users.index"));
        let mw: Value = serde_json::from_str(middleware.as_deref().unwrap()).unwrap();
        assert_eq!(mw["middleware"], json!(["auth"]));
        assert_eq!(
            mw["controllerRef"],
            json!("App\\Http\\Controllers\\UserController::index")
        );

        let route_nodes: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM nodes WHERE node_type = 'route'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(route_nodes, 1);

        // Re-persisting clears old entities and creates fresh ones.
        clear_integration_entities(&store, file_id).unwrap();
        assert_eq!(
            store
                .connection()
                .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM nodes WHERE node_type = 'route'",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
    }
}
