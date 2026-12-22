// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Persistence helpers for web integration entities and edges.
//!
//! Mirrors `src/db/repositories/domain-repository.ts`,
//! `src/indexer/file-persister.ts::persistSymbolsAndEntities` and
//! `src/indexer/edge-resolver.ts::storeRawEdges` closely enough to keep the
//! graph contract (routes/components/ORM rows + unified nodes + edge
//! resolution tiers / confidence / metadata).

use std::collections::{HashMap, HashSet};

use rusqlite::{params, OptionalExtension};
use serde_json::{Map, Value};
use trace_core::{ExtractedSymbol, FileRow};
use trace_store::Store;

use super::model::{
    Endpoint, FileExtraction, WebComponent, WebEdge, WebMigration, WebOrmAssociation, WebOrmModel,
    WebRoute, WEB_EDGE_TYPES, WEB_FRAMEWORK_ROLES,
};

/// Edge-type category for each owned edge type (mirrors plugin
/// `registerSchema()` declarations; needed because the Rust schema seeds only
/// the core subset of the TS 201 seed and the TS plugins insert their
/// `registerSchema()` edge types at plugin-registration time).
pub fn edge_type_category(name: &str) -> &'static str {
    match name {
        n if n.starts_with("express_") => "express",
        n if n.starts_with("hono_") => "hono",
        n if n.starts_with("fastify_") => "fastify",
        n if n.starts_with("nest") => "nestjs",
        n if n.starts_with("next_") => "nextjs",
        n if n.starts_with("react_") => "react",
        n if n.starts_with("router_") || n.starts_with("uses_router") => "routing",
        n if n.starts_with("nuxt_") => "nuxt",
        "renders_component"
        | "uses_composable"
        | "provides_slot"
        | "references_component"
        | "nuxt_entry_point"
        | "vue_ssr_entry" => "vue",
        n if n.starts_with("inertia_") || n == "passes_props" => "inertia",
        n if n.starts_with("graphql_") => "graphql",
        n if n.starts_with("prisma_") => "prisma",
        n if n.starts_with("drizzle_") => "drizzle",
        n if n.starts_with("typeorm_") => "typeorm",
        n if n.starts_with("sequelize_") => "sequelize",
        n if n.starts_with("mongoose_") => "mongoose",
        n if n.starts_with("class_validator_") => "class-validator",
        "zod_schema" => "zod",
        "zustand_store" | "redux_slice" | "dispatches_action" | "selects_state" => {
            "state-management"
        }
        _ => "core",
    }
}

/// Insert all web integration declared edge types (idempotent, mirrors TS
/// `registerSchema()` registration). Runs after cleanup and before edge
/// insertion.
pub fn ensure_web_schema(store: &Store) -> trace_core::Result<()> {
    let conn = store.connection();
    for name in WEB_EDGE_TYPES {
        conn.execute(
            "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
             VALUES (?1, ?2, 1, NULL)",
            params![name, edge_type_category(name)],
        )
        .map_err(trace_core::TraceError::db)?;
    }
    Ok(())
}

const META_MARKER: &str = "webIntegrations";
const META_SYMBOLS: &str = "webIntegrationSymbols";

/// File languages our integrations run on (used for cleanup candidates).
pub const WEB_LANGUAGES: &[&str] = &[
    "typescript",
    "javascript",
    "tsx",
    "jsx",
    "vue",
    "graphql",
    "gql",
    "prisma",
];

fn parse_meta(raw: Option<&str>) -> Map<String, Value> {
    raw.and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_meta(
    conn: &rusqlite::Connection,
    file_id: i64,
    map: &Map<String, Value>,
) -> rusqlite::Result<()> {
    if map.is_empty() {
        conn.execute("UPDATE files SET metadata = NULL WHERE id = ?1", [file_id])?;
    } else {
        let text =
            serde_json::to_string(&Value::Object(map.clone())).unwrap_or_else(|_| "{}".into());
        conn.execute(
            "UPDATE files SET metadata = ?1 WHERE id = ?2",
            params![text, file_id],
        )?;
    }
    Ok(())
}

fn create_node(conn: &rusqlite::Connection, node_type: &str, ref_id: i64) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)",
        params![node_type, ref_id],
    )?;
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        params![node_type, ref_id],
        |row| row.get(0),
    )
}

fn json_to_sql(value: &Option<Value>) -> Option<String> {
    match value {
        Some(v) if !v.is_null() => Some(serde_json::to_string(v).unwrap_or_else(|_| "null".into())),
        _ => None,
    }
}

/// True when a file is a cleanup candidate (previously touched by us, has one
/// of our framework roles, or is in a language our plugins own).
fn is_candidate(file: &FileRow) -> bool {
    if let Some(role) = &file.framework_role {
        if WEB_FRAMEWORK_ROLES.contains(&role.as_str()) {
            return true;
        }
    }
    if let Some(lang) = &file.language {
        if WEB_LANGUAGES.contains(&lang.as_str()) {
            return true;
        }
    }
    parse_meta(file.metadata.as_deref()).contains_key(META_MARKER)
}

/// Remove all web integration entities, tracked extra symbols, roles and owned
/// edges before a project-wide recompute.
pub fn cleanup_web(store: &Store, preserve_vue_components: bool) -> trace_core::Result<()> {
    let conn = store.connection();
    for edge_type in WEB_EDGE_TYPES {
        if matches!(*edge_type, "renders_component" | "uses_composable") {
            // WP-E owns the Vue framework's file-anchored render/composable
            // edges. Only remove WP-E2's rows (symbol-anchored, or non-Vue
            // file-anchored) so both passes coexist.
            conn.execute(
                "DELETE FROM edges WHERE edge_type_id IN \
                 (SELECT id FROM edge_types WHERE name = ?1) \
                 AND NOT (source_node_id IN ( \
                     SELECT n.id FROM nodes n JOIN files f ON f.id = n.ref_id \
                     WHERE n.node_type = 'file' AND f.path LIKE '%.vue'))",
                [edge_type],
            )
            .map_err(trace_core::TraceError::db)?;
            continue;
        }
        conn.execute(
            "DELETE FROM edges WHERE edge_type_id IN \
             (SELECT id FROM edge_types WHERE name = ?1)",
            [edge_type],
        )
        .map_err(trace_core::TraceError::db)?;
    }

    let files = store.list_files()?;
    for file in files {
        let mut meta = parse_meta(file.metadata.as_deref());
        let had_marker = meta.contains_key(META_MARKER) || meta.contains_key(META_SYMBOLS);
        if !is_candidate(&file) && !had_marker {
            continue;
        }

        // Delete tracked extra symbols (and their unified nodes).
        if let Some(Value::Array(ids)) = meta.get(META_SYMBOLS).cloned() {
            for id in ids.iter().filter_map(|v| v.as_str()) {
                conn.execute(
                    "DELETE FROM nodes WHERE node_type = 'symbol' AND ref_id IN \
                     (SELECT id FROM symbols WHERE symbol_id = ?1)",
                    [id],
                )
                .map_err(trace_core::TraceError::db)?;
                // Symbols can parent other symbols (GraphQL SDL fields point
                // at their container): detach children before the delete so
                // the self-FK stays valid regardless of order.
                conn.execute(
                    "UPDATE symbols SET parent_id = NULL WHERE parent_id IN \
                     (SELECT id FROM symbols WHERE symbol_id = ?1)",
                    [id],
                )
                .map_err(trace_core::TraceError::db)?;
                conn.execute("DELETE FROM symbols WHERE symbol_id = ?1", [id])
                    .map_err(trace_core::TraceError::db)?;
            }
        }

        // Null out associations in other files that point at our models.
        conn.execute(
            "UPDATE orm_associations SET target_model_id = NULL \
             WHERE target_model_id IN (SELECT id FROM orm_models WHERE file_id = ?1)",
            [file.id],
        )
        .map_err(trace_core::TraceError::db)?;

        for (table, node_type) in [
            ("routes", "route"),
            ("components", "component"),
            ("migrations", "migration"),
            ("orm_models", "orm_model"),
        ] {
            // WP-E owns Vue component rows when its Vue integration is active;
            // WP-E2 contributes only Nuxt extras there and preserves them.
            if preserve_vue_components && table == "components" && file.path.ends_with(".vue") {
                continue;
            }
            conn.execute(
                &format!(
                    "DELETE FROM nodes WHERE node_type = '{}' AND ref_id IN \
                     (SELECT id FROM {} WHERE file_id = ?1)",
                    node_type, table
                ),
                [file.id],
            )
            .map_err(trace_core::TraceError::db)?;
            conn.execute(
                &format!("DELETE FROM {} WHERE file_id = ?1", table),
                [file.id],
            )
            .map_err(trace_core::TraceError::db)?;
        }
        conn.execute("DELETE FROM orm_associations WHERE file_id = ?1", [file.id])
            .map_err(trace_core::TraceError::db)?;

        // Clear our role (framework_role is owned by the integration plugins).
        if file
            .framework_role
            .as_deref()
            .map(|r| WEB_FRAMEWORK_ROLES.contains(&r))
            .unwrap_or(false)
        {
            conn.execute(
                "UPDATE files SET framework_role = NULL WHERE id = ?1",
                [file.id],
            )
            .map_err(trace_core::TraceError::db)?;
        }

        if had_marker {
            meta.remove(META_MARKER);
            meta.remove(META_SYMBOLS);
            write_meta(conn, file.id, &meta).map_err(trace_core::TraceError::db)?;
        }
    }
    Ok(())
}

/// Persist one file's integration extraction (extra symbols, entities, role).
/// `base_symbol_ids` are the symbol ids produced by the language parser; any
/// extra symbol whose id is already in that set is left to the base parser.
pub fn persist_file(
    store: &Store,
    file: &FileRow,
    extraction: &FileExtraction,
    base_symbol_ids: &HashSet<String>,
    source: &str,
) -> trace_core::Result<()> {
    let conn = store.connection();
    let mut meta = parse_meta(file.metadata.as_deref());
    // cleanup_web already removed any previously tracked extras; discard the
    // stale tracking keys from the (pre-cleanup) file snapshot.
    meta.remove(META_MARKER);
    meta.remove(META_SYMBOLS);

    // ── Extra symbols ────────────────────────────────────────────────
    let mut extra_ids: Vec<Value> = Vec::new();

    let mut symbol_id_to_db: HashMap<String, i64> = HashMap::new();
    // Pre-populate ids for symbols already present (base parser or earlier).
    for sym in &extraction.symbols {
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM symbols WHERE symbol_id = ?1",
                [&sym.symbol_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(trace_core::TraceError::db)?;
        if let Some(id) = existing {
            symbol_id_to_db.insert(sym.symbol_id.clone(), id);
        }
    }

    for (idx, sym) in extraction.symbols.iter().enumerate() {
        if base_symbol_ids.contains(&sym.symbol_id) {
            continue;
        }
        if symbol_id_to_db.contains_key(&sym.symbol_id) {
            if !extra_ids
                .iter()
                .any(|v| v.as_str() == Some(sym.symbol_id.as_str()))
            {
                extra_ids.push(Value::String(sym.symbol_id.clone()));
            }
            continue;
        }
        let parent_id = sym
            .parent_index
            .and_then(|p| extraction.symbols.get(p))
            .and_then(|parent| symbol_id_to_db.get(&parent.symbol_id).copied());
        let metadata = sym.metadata.as_ref().map(|v| v.to_string());
        // Schema v37 stores UTF-16 code-unit offsets (TS convention); extra
        // symbols carry parser UTF-8 byte offsets, so convert at persistence.
        let byte_start = trace_store::utf8_byte_to_utf16_offset(source, sym.byte_start) as i64;
        let byte_end = trace_store::utf8_byte_to_utf16_offset(source, sym.byte_end) as i64;
        conn.execute(
            "INSERT OR IGNORE INTO symbols (file_id, symbol_id, name, kind, fqn, parent_id, \
             signature, byte_start, byte_end, line_start, line_end, metadata) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                file.id,
                sym.symbol_id,
                sym.name,
                sym.kind,
                sym.fqn,
                parent_id,
                sym.signature,
                byte_start,
                byte_end,
                sym.line_start,
                sym.line_end,
                metadata,
            ],
        )
        .map_err(trace_core::TraceError::db)?;
        let db_id: i64 = conn
            .query_row(
                "SELECT id FROM symbols WHERE symbol_id = ?1",
                [&sym.symbol_id],
                |row| row.get(0),
            )
            .map_err(trace_core::TraceError::db)?;
        create_node(conn, "symbol", db_id).map_err(trace_core::TraceError::db)?;
        symbol_id_to_db.insert(sym.symbol_id.clone(), db_id);
        let _ = idx;
        extra_ids.push(Value::String(sym.symbol_id.clone()));
    }

    // ── Role ─────────────────────────────────────────────────────────
    if let Some(role) = &extraction.framework_role {
        conn.execute(
            "UPDATE files SET framework_role = ?1 WHERE id = ?2",
            params![role, file.id],
        )
        .map_err(trace_core::TraceError::db)?;
    }

    // ── Entities ─────────────────────────────────────────────────────
    for route in &extraction.routes {
        insert_route(conn, file.id, route).map_err(trace_core::TraceError::db)?;
    }
    for comp in &extraction.components {
        insert_component(conn, file.id, comp).map_err(trace_core::TraceError::db)?;
    }
    for mig in &extraction.migrations {
        insert_migration(conn, file.id, mig).map_err(trace_core::TraceError::db)?;
    }

    let mut model_ids: HashMap<String, i64> = HashMap::new();
    for model in &extraction.orm_models {
        let id = insert_orm_model(conn, file.id, model).map_err(trace_core::TraceError::db)?;
        model_ids.insert(model.name.clone(), id);
    }
    for assoc in &extraction.orm_associations {
        insert_orm_association(conn, file.id, assoc, &model_ids)
            .map_err(trace_core::TraceError::db)?;
    }

    // ── Bookkeeping marker ───────────────────────────────────────────
    if !extra_ids.is_empty() {
        extra_ids.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        extra_ids.dedup();
        meta.insert(META_SYMBOLS.into(), Value::Array(extra_ids));
    } else {
        meta.remove(META_SYMBOLS);
    }
    meta.insert(META_MARKER.into(), Value::Bool(true));
    write_meta(conn, file.id, &meta).map_err(trace_core::TraceError::db)?;
    Ok(())
}

fn insert_route(
    conn: &rusqlite::Connection,
    file_id: i64,
    route: &WebRoute,
) -> rusqlite::Result<()> {
    let middleware_json = if route.middleware.is_empty() {
        None
    } else {
        Some(serde_json::json!({ "middleware": route.middleware.clone() }).to_string())
    };
    let metadata = json_to_sql(&route.metadata);
    let name = route.name.as_deref();
    let handler = route.handler.as_deref();
    conn.execute(
        "INSERT INTO routes (method, uri, name, handler, controller_symbol_id, middleware, metadata, file_id, line) \
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8)",
        params![
            route.method,
            route.uri,
            name,
            handler,
            middleware_json,
            metadata,
            file_id,
            route.line
        ],
    )?;
    let id = conn.last_insert_rowid();
    create_node(conn, "route", id)?;
    Ok(())
}

fn insert_component(
    conn: &rusqlite::Connection,
    file_id: i64,
    comp: &WebComponent,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO components (file_id, name, kind, props, emits, slots, composables, framework) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            file_id,
            comp.name,
            comp.kind,
            json_to_sql(&comp.props),
            json_to_sql(&comp.emits),
            json_to_sql(&comp.slots),
            json_to_sql(&comp.composables),
            comp.framework
        ],
    )?;
    let id = conn.last_insert_rowid();
    create_node(conn, "component", id)?;
    Ok(())
}

fn insert_migration(
    conn: &rusqlite::Connection,
    file_id: i64,
    mig: &WebMigration,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO migrations (file_id, table_name, operation, columns, indices, timestamp) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            file_id,
            mig.table_name,
            mig.operation,
            json_to_sql(&mig.columns),
            json_to_sql(&mig.indices),
            mig.timestamp
        ],
    )?;
    let id = conn.last_insert_rowid();
    create_node(conn, "migration", id)?;
    Ok(())
}

fn insert_orm_model(
    conn: &rusqlite::Connection,
    file_id: i64,
    model: &WebOrmModel,
) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, options, metadata) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            file_id,
            model.name,
            model.orm,
            model.collection_or_table,
            json_to_sql(&model.fields),
            json_to_sql(&model.options),
            json_to_sql(&model.metadata)
        ],
    )?;
    let id = conn.last_insert_rowid();
    create_node(conn, "orm_model", id)?;
    Ok(id)
}

fn model_id_by_name(conn: &rusqlite::Connection, name: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM orm_models WHERE name = ?1 ORDER BY id LIMIT 1",
        [name],
        |row| row.get(0),
    )
    .optional()
}

fn insert_orm_association(
    conn: &rusqlite::Connection,
    file_id: i64,
    assoc: &WebOrmAssociation,
    model_ids: &HashMap<String, i64>,
) -> rusqlite::Result<()> {
    let source_id = match model_ids.get(&assoc.source_model_name) {
        Some(id) => Some(*id),
        None => model_id_by_name(conn, &assoc.source_model_name)?,
    };
    let Some(source_id) = source_id else {
        return Ok(());
    };
    let target_id = match model_ids.get(&assoc.target_model_name) {
        Some(id) => Some(*id),
        None => model_id_by_name(conn, &assoc.target_model_name)?,
    };
    conn.execute(
        "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, \
         kind, options, file_id, line) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            source_id,
            target_id,
            assoc.target_model_name,
            assoc.kind,
            json_to_sql(&assoc.options),
            file_id,
            assoc.line
        ],
    )?;
    Ok(())
}

fn resolve_node_id(
    conn: &rusqlite::Connection,
    endpoint: &Endpoint,
) -> rusqlite::Result<Option<i64>> {
    match endpoint {
        Endpoint::NodeId(id) => Ok(Some(*id)),
        Endpoint::FileId(file_id) => {
            let exists: Option<i64> = conn
                .query_row("SELECT id FROM files WHERE id = ?1", [file_id], |r| {
                    r.get(0)
                })
                .optional()?;
            if exists.is_none() {
                return Ok(None);
            }
            create_node(conn, "file", *file_id).map(Some)
        }
        Endpoint::SymbolId(symbol_id) => {
            let symbol_db: Option<i64> = conn
                .query_row(
                    "SELECT id FROM symbols WHERE symbol_id = ?1",
                    [symbol_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(symbol_db) = symbol_db else {
                return Ok(None);
            };
            create_node(conn, "symbol", symbol_db).map(Some)
        }
    }
}

/// Insert raw edges following TS `storeRawEdges` identity rules:
/// - no source ⇒ dropped;
/// - unresolved/absent target ⇒ source→source self-loop;
/// - `resolution_tier` defaults to `ast_resolved`, confidence left at the
///   schema default `0.95` so the `edges_confidence_from_tier` trigger derives
///   the tier-specific score (ast_inferred → 0.7, text_matched → 0.4, ...);
/// - unknown edge types are skipped (exact TS behavior — no auto-create).
///
/// Returns the number of newly-inserted edges.
pub fn insert_edges(store: &Store, edges: &[WebEdge]) -> trace_core::Result<usize> {
    let conn = store.connection();
    let mut inserted = 0usize;
    for edge in edges {
        let Some(source_endpoint) = &edge.source else {
            continue;
        };
        let Some(source_id) =
            resolve_node_id(conn, source_endpoint).map_err(trace_core::TraceError::db)?
        else {
            continue;
        };
        let target_id = match &edge.target {
            Some(endpoint) => resolve_node_id(conn, endpoint)
                .map_err(trace_core::TraceError::db)?
                .unwrap_or(source_id),
            None => source_id,
        };
        let edge_type_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM edge_types WHERE name = ?1",
                [&edge.edge_type],
                |row| row.get(0),
            )
            .optional()
            .map_err(trace_core::TraceError::db)?;
        let Some(edge_type_id) = edge_type_id else {
            continue;
        };
        let tier = edge.resolution_tier.as_deref().unwrap_or("ast_resolved");
        let metadata = edge.metadata.as_ref().map(|v| v.to_string());
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, \
                 resolved, metadata, is_cross_ws, resolution_tier, confidence) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, 0.95)",
                params![
                    source_id,
                    target_id,
                    edge_type_id,
                    if edge.resolved { 1 } else { 0 },
                    metadata,
                    tier
                ],
            )
            .map_err(trace_core::TraceError::db)?;
        if changed > 0 {
            inserted += 1;
        }
    }
    Ok(inserted)
}

/// Build ORM association graph edges from stored `orm_associations` rows
/// (mirrors `src/indexer/edge-resolvers/orm.ts`).
pub fn orm_association_edges(store: &Store) -> trace_core::Result<Vec<WebEdge>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT a.source_model_id, a.target_model_id, a.target_model_name, a.kind, \
                    sm.orm, sm.name \
             FROM orm_associations a \
             JOIN orm_models sm ON sm.id = a.source_model_id \
             ORDER BY a.id",
        )
        .map_err(trace_core::TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(trace_core::TraceError::db)?;
    let mut associations = Vec::new();
    for row in rows {
        associations.push(row.map_err(trace_core::TraceError::db)?);
    }

    // model name → id (first/lowest id wins like Map insertion order).
    let mut model_name_map: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, name FROM orm_models ORDER BY id")
            .map_err(trace_core::TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(trace_core::TraceError::db)?;
        for row in rows {
            let (id, name) = row.map_err(trace_core::TraceError::db)?;
            // TS builds a Map with `set`, so the last id for a duplicate name wins.
            model_name_map.insert(name, id);
        }
    }

    let mut node_cache: HashMap<(String, i64), i64> = HashMap::new();
    let mut model_node = |node_type: &str, ref_id: i64| -> trace_core::Result<i64> {
        let key = (node_type.to_string(), ref_id);
        if let Some(id) = node_cache.get(&key) {
            return Ok(*id);
        }
        let id = create_node(conn, node_type, ref_id).map_err(trace_core::TraceError::db)?;
        node_cache.insert(key, id);
        Ok(id)
    };

    let mut edges = Vec::new();
    for (source_id, stored_target_id, target_name, kind, orm, _source_name) in associations {
        let target_id = match stored_target_id {
            Some(id) => Some(id),
            None => model_name_map.get(&target_name).copied(),
        };
        let Some(target_id) = target_id else {
            continue;
        };
        let edge_type = orm_edge_type(&orm, &kind);
        let source_node = model_node("orm_model", source_id)?;
        let target_node = model_node("orm_model", target_id)?;
        edges.push(WebEdge::new(
            Endpoint::NodeId(source_node),
            Some(Endpoint::NodeId(target_node)),
            &edge_type,
        ));
    }
    Ok(edges)
}

fn orm_edge_type(orm: &str, kind: &str) -> String {
    let mapped = match orm {
        "mongoose" => match kind {
            "ref" => Some("mongoose_references"),
            "discriminator" => Some("mongoose_discriminates"),
            _ => None,
        },
        "sequelize" => match kind {
            "hasMany" => Some("sequelize_has_many"),
            "belongsTo" => Some("sequelize_belongs_to"),
            "belongsToMany" => Some("sequelize_belongs_to_many"),
            "hasOne" => Some("sequelize_has_one"),
            _ => None,
        },
        "typeorm" => match kind {
            "OneToMany" => Some("typeorm_one_to_many"),
            "ManyToOne" => Some("typeorm_many_to_one"),
            "OneToOne" => Some("typeorm_one_to_one"),
            "ManyToMany" => Some("typeorm_many_to_many"),
            _ => None,
        },
        "prisma" => match kind {
            "hasMany" | "belongsTo" => Some("prisma_relation"),
            _ => None,
        },
        "drizzle" => match kind {
            "hasMany" | "belongsTo" => Some("drizzle_relation"),
            _ => None,
        },
        _ => None,
    };
    mapped
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("orm_{kind}"))
}

/// Helper for entity extraction: build an `ExtractedSymbol` from JS-like
/// metadata.
#[allow(clippy::too_many_arguments)]
pub fn make_symbol(
    path: &str,
    name: &str,
    kind: &str,
    fqn: Option<String>,
    parent_index: Option<usize>,
    signature: Option<String>,
    byte_start: usize,
    byte_end: usize,
    line_start: i64,
    line_end: i64,
    metadata: Option<Value>,
) -> ExtractedSymbol {
    let mut sym = ExtractedSymbol::new(
        path,
        name,
        kind,
        fqn,
        parent_index,
        signature,
        byte_start,
        byte_end,
        line_start,
        line_end,
    );
    sym.metadata = metadata;
    sym
}
