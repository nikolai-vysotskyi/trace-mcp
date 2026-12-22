// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! SQLite persistence for backend integration results.
//!
//! Uses `Store::connection()` (the store crate itself is owned by WP-A) and
//! mirrors TS `DomainRepository` / `storeRawEdges` semantics:
//! - routes with non-numeric controller refs store `{middleware, controllerRef}`
//!   in `routes.middleware` JSON;
//! - unified `nodes` rows are created for route / migration / orm_model;
//! - ORM associations resolve `target_model_id` best-effort (NULL when absent);
//! - metadata-only edges are never inserted (TS `storeRawEdges` drops them).

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use trace_core::{EdgeSpec, NodeRef, Result, TraceError};
use trace_store::Store;

use trace_parse::util::sha256_hex;

use super::edge_types::FrameworkId;
use super::fastapi::{join_mount_prefix, MountTarget};
use super::model::{IntegrationResult, RawRoute};
use super::resolve::{ResolvedEdge, SymbolIndex};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntityCounts {
    pub routes: usize,
    pub migrations: usize,
    pub orm_models: usize,
    pub orm_associations: usize,
}

/// Register all declared edge types of the active frameworks (`INSERT OR
/// IGNORE`, returning how many rows were newly created).
pub fn register_edge_types(conn: &Connection, frameworks: &[FrameworkId]) -> Result<usize> {
    let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
    let mut inserted = 0usize;
    {
        let mut stmt = tx
            .prepare(
                "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
                 VALUES (?1, ?2, 1, ?3)",
            )
            .map_err(TraceError::db)?;
        for fw in frameworks {
            for decl in fw.edge_declarations() {
                inserted += stmt
                    .execute(params![decl.name, decl.category, decl.description])
                    .map_err(TraceError::db)?;
            }
        }
    }
    tx.commit().map_err(TraceError::db)?;
    Ok(inserted)
}

/// Ensure a `files` row exists for `rel_path`; returns its id. Existing rows
/// (e.g. PHP files parsed by `trace-parse`) are left untouched.
pub fn ensure_file(
    conn: &Connection,
    rel_path: &str,
    language: Option<&str>,
    source: &str,
    mtime_ms: Option<i64>,
) -> Result<i64> {
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM files WHERE path = ?1", [rel_path], |row| {
            row.get(0)
        })
        .optional()
        .map_err(TraceError::db)?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let hash = sha256_hex(source.as_bytes());
    conn.execute(
        "INSERT INTO files (path, language, content_hash, byte_length, indexed_at, mtime_ms, status) \
         VALUES (?1, ?2, ?3, ?4, datetime('now'), ?5, 'ok')",
        params![rel_path, language, hash, source.len() as i64, mtime_ms],
    )
    .map_err(TraceError::db)?;
    Ok(conn.last_insert_rowid())
}

pub fn set_framework_role(conn: &Connection, file_id: i64, role: &str) -> Result<()> {
    conn.execute(
        "UPDATE files SET framework_role = ?1 WHERE id = ?2",
        params![role, file_id],
    )
    .map_err(TraceError::db)?;
    Ok(())
}

/// Delete previously persisted integration entities for a file (routes,
/// migrations, ORM models + associations and their unified nodes).
pub fn delete_file_entities(conn: &Connection, file_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE orm_associations SET target_model_id = NULL \
         WHERE target_model_id IN (SELECT id FROM orm_models WHERE file_id = ?1)",
        [file_id],
    )
    .map_err(TraceError::db)?;
    for (table, node_type) in [
        ("routes", "route"),
        ("migrations", "migration"),
        ("orm_models", "orm_model"),
    ] {
        conn.execute(
            &format!(
                "DELETE FROM nodes WHERE node_type = ?1 \
                 AND ref_id IN (SELECT id FROM {table} WHERE file_id = ?2)"
            ),
            params![node_type, file_id],
        )
        .map_err(TraceError::db)?;
        conn.execute(
            &format!("DELETE FROM {table} WHERE file_id = ?1"),
            [file_id],
        )
        .map_err(TraceError::db)?;
    }
    conn.execute("DELETE FROM orm_associations WHERE file_id = ?1", [file_id])
        .map_err(TraceError::db)?;
    Ok(())
}

fn json_string(value: &Option<serde_json::Value>) -> Option<String> {
    value.as_ref().map(|v| v.to_string())
}

fn insert_route_node(conn: &Connection, route_id: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES ('route', ?1)",
        [route_id],
    )
    .map_err(TraceError::db)?;
    Ok(())
}

fn persist_route(conn: &Connection, file_id: i64, route: &RawRoute) -> Result<i64> {
    let mut controller_symbol_id: Option<i64> = None;
    let mut controller_ref: Option<String> = None;
    if let Some(raw) = &route.controller_symbol_id {
        if let Ok(num) = raw.parse::<i64>() {
            controller_symbol_id = Some(num);
        } else {
            controller_ref = Some(raw.clone());
        }
    }
    let middleware_json = if controller_ref.is_some() || !route.middleware.is_empty() {
        let mut map = serde_json::Map::new();
        map.insert(
            "middleware".into(),
            serde_json::Value::Array(
                route
                    .middleware
                    .iter()
                    .map(|m| serde_json::Value::String(m.clone()))
                    .collect(),
            ),
        );
        if let Some(reference) = &controller_ref {
            map.insert(
                "controllerRef".into(),
                serde_json::Value::String(reference.clone()),
            );
        }
        Some(serde_json::Value::Object(map).to_string())
    } else {
        None
    };
    let metadata = json_string(&route.metadata);
    conn.execute(
        "INSERT INTO routes (method, uri, name, controller_symbol_id, middleware, metadata, file_id, line) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            route.method,
            route.uri,
            route.name,
            controller_symbol_id,
            middleware_json,
            metadata,
            file_id,
            route.line
        ],
    )
    .map_err(TraceError::db)?;
    let route_id = conn.last_insert_rowid();
    insert_route_node(conn, route_id)?;
    Ok(route_id)
}

fn find_orm_model_id_by_name(conn: &Connection, name: &str) -> Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM orm_models WHERE name = ?1 ORDER BY id LIMIT 1",
        [name],
        |row| row.get(0),
    )
    .optional()
    .map_err(TraceError::db)
}

/// Persist one framework result's entities for `file_id`, appending to whatever
/// earlier frameworks already wrote for the file.
pub fn persist_result_entities(
    conn: &Connection,
    file_id: i64,
    result: &IntegrationResult,
) -> Result<EntityCounts> {
    let mut counts = EntityCounts::default();

    for route in &result.routes {
        persist_route(conn, file_id, route)?;
        counts.routes += 1;
    }

    for migration in &result.migrations {
        conn.execute(
            "INSERT INTO migrations (file_id, table_name, operation, columns, indices, timestamp) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                file_id,
                migration.table_name,
                migration.operation,
                json_string(&migration.columns),
                json_string(&migration.indices),
                migration.timestamp
            ],
        )
        .map_err(TraceError::db)?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES ('migration', ?1)",
            [id],
        )
        .map_err(TraceError::db)?;
        counts.migrations += 1;
    }

    let mut model_ids: HashMap<String, i64> = HashMap::new();
    for model in &result.orm_models {
        conn.execute(
            "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, options, metadata) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                file_id,
                model.name,
                model.orm,
                model.collection_or_table,
                json_string(&model.fields),
                json_string(&model.options),
                json_string(&model.metadata)
            ],
        )
        .map_err(TraceError::db)?;
        let id = conn.last_insert_rowid();
        conn.execute(
            "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES ('orm_model', ?1)",
            [id],
        )
        .map_err(TraceError::db)?;
        model_ids.insert(model.name.clone(), id);
        counts.orm_models += 1;
    }

    for assoc in &result.orm_associations {
        let source_id = match model_ids.get(&assoc.source_model_name) {
            Some(id) => Some(*id),
            None => find_orm_model_id_by_name(conn, &assoc.source_model_name)?,
        };
        let Some(source_id) = source_id else {
            continue;
        };
        let target_id = match model_ids.get(&assoc.target_model_name) {
            Some(id) => Some(*id),
            None => find_orm_model_id_by_name(conn, &assoc.target_model_name)?,
        };
        conn.execute(
            "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, kind, options, file_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                source_id,
                target_id,
                assoc.target_model_name,
                assoc.kind,
                json_string(&assoc.options),
                file_id
            ],
        )
        .map_err(TraceError::db)?;
        counts.orm_associations += 1;
    }

    Ok(counts)
}

/// Delete edges that a re-run would replace: (edge_type, source file path)
/// pairs derived from the newly resolved edges.
fn clear_edges_for_sources(
    conn: &Connection,
    edges: &[ResolvedEdge],
    symbols: &SymbolIndex,
    file_path_by_id: &HashMap<i64, String>,
) -> Result<()> {
    let mut keys: HashSet<(String, String)> = HashSet::new();
    for edge in edges {
        let source_path = match &edge.source {
            NodeRef::File(path) => Some(path.clone()),
            NodeRef::Symbol(symbol_id) => symbols
                .by_symbol_id(symbol_id)
                .and_then(|rec| file_path_by_id.get(&rec.file_id).cloned()),
        };
        if let Some(path) = source_path {
            keys.insert((edge.edge_type.clone(), path));
        }
    }
    if keys.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
    {
        let mut stmt = tx
            .prepare(
                "DELETE FROM edges WHERE edge_type_id = (SELECT id FROM edge_types WHERE name = ?1) \
                 AND source_node_id IN ( \
                   SELECT n.id FROM nodes n \
                   LEFT JOIN files f ON n.node_type = 'file' AND f.id = n.ref_id \
                   LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id \
                   WHERE (n.node_type = 'file' AND f.path = ?2) \
                      OR (n.node_type = 'symbol' AND s.file_id = (SELECT id FROM files WHERE path = ?2)) \
                 )",
            )
            .map_err(TraceError::db)?;
        for (edge_type, path) in keys {
            stmt.execute(params![edge_type, path])
                .map_err(TraceError::db)?;
        }
    }
    tx.commit().map_err(TraceError::db)?;
    Ok(())
}

/// Insert resolved (anchored) pass-2 edges. Returns newly inserted count.
pub fn insert_resolved_edges(
    store: &Store,
    edges: &[ResolvedEdge],
    symbols: &SymbolIndex,
    file_paths: &HashSet<String>,
) -> Result<usize> {
    if edges.is_empty() {
        return Ok(0);
    }
    let conn = store.connection();
    let all_files = store.list_files()?;
    let file_path_by_id: HashMap<i64, String> =
        all_files.iter().map(|f| (f.id, f.path.clone())).collect();

    clear_edges_for_sources(conn, edges, symbols, &file_path_by_id)?;

    let mut specs: Vec<EdgeSpec> = Vec::new();
    for edge in edges {
        // Drop anchors that do not resolve to an indexed symbol/file.
        if let NodeRef::Symbol(symbol_id) = &edge.source {
            if symbols.by_symbol_id(symbol_id).is_none() {
                continue;
            }
        }
        if let NodeRef::Symbol(symbol_id) = &edge.target {
            if symbols.by_symbol_id(symbol_id).is_none() {
                continue;
            }
        }
        if let NodeRef::File(path) = &edge.source {
            if !file_paths.contains(path) && !file_path_by_id.values().any(|p| p == path) {
                continue;
            }
        }
        if let NodeRef::File(path) = &edge.target {
            if !file_paths.contains(path) && !file_path_by_id.values().any(|p| p == path) {
                continue;
            }
        }
        let mut spec = EdgeSpec::new(
            edge.source.clone(),
            edge.target.clone(),
            edge.edge_type.clone(),
        )
        .with_tier(edge.resolution.clone());
        spec.metadata = json_string(&edge.metadata);
        specs.push(spec);
    }
    store.insert_edges(&specs)
}

/// Apply FastAPI cross-file mount prefixes to persisted route rows.
pub fn apply_fastapi_mounts(conn: &Connection, targets: &[MountTarget]) -> Result<usize> {
    if targets.is_empty() {
        return Ok(0);
    }
    let mut rewritten = 0usize;
    for target in targets {
        let file_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM files WHERE path = ?1",
                [&target.target_file],
                |row| row.get(0),
            )
            .optional()
            .map_err(TraceError::db)?;
        let Some(file_id) = file_id else {
            continue;
        };
        let mut rows: Vec<(i64, String, Option<String>)> = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT id, uri, metadata FROM routes WHERE file_id = ?1")
                .map_err(TraceError::db)?;
            let mapped = stmt
                .query_map([file_id], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                    ))
                })
                .map_err(TraceError::db)?;
            for row in mapped {
                rows.push(row.map_err(TraceError::db)?);
            }
        }
        for (route_id, uri, metadata) in rows {
            let Some(metadata) = metadata else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&metadata) else {
                continue;
            };
            let router = value.get("router").and_then(|v| v.as_str()).unwrap_or("");
            if router != target.router_var {
                continue;
            }
            let base_uri = value
                .get("baseUri")
                .and_then(|v| v.as_str())
                .unwrap_or(&uri);
            let new_uri = join_mount_prefix(&target.prefix, base_uri);
            conn.execute(
                "UPDATE routes SET uri = ?1 WHERE id = ?2",
                params![new_uri, route_id],
            )
            .map_err(TraceError::db)?;
            rewritten += 1;
        }
    }
    Ok(rewritten)
}
