// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Persistence helpers for web integration entities and edges.
//!
//! Mirrors `src/db/repositories/domain-repository.ts`,
//! `src/indexer/file-persister.ts::persistSymbolsAndEntities` and
//! `src/indexer/edge-resolver.ts::storeRawEdges` closely enough to keep the
//! graph contract (routes/components/ORM rows + unified nodes + edge
//! resolution tiers / confidence / metadata).

use std::collections::{HashMap, HashSet};

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde_json::{Map, Value};
use trace_core::{ExtractedSymbol, FileRow, SymbolRow, TraceError};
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
    with_tx(store.connection(), ensure_web_schema_conn)
}

/// Run `f` inside one transaction when `conn` is in autocommit mode; otherwise
/// run `f` directly on the caller's existing transaction.
pub(crate) fn with_tx<T>(
    conn: &Connection,
    f: impl FnOnce(&Connection) -> trace_core::Result<T>,
) -> trace_core::Result<T> {
    if conn.is_autocommit() {
        let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
        let value = f(&tx)?;
        tx.commit().map_err(TraceError::db)?;
        Ok(value)
    } else {
        f(conn)
    }
}

pub(crate) fn ensure_web_schema_conn(conn: &Connection) -> trace_core::Result<()> {
    let mut stmt = conn
        .prepare(
            "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
             VALUES (?1, ?2, 1, NULL)",
        )
        .map_err(TraceError::db)?;
    for name in WEB_EDGE_TYPES {
        stmt.execute(params![name, edge_type_category(name)])
            .map_err(TraceError::db)?;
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
        let mut stmt = conn.prepare_cached("UPDATE files SET metadata = NULL WHERE id = ?1")?;
        stmt.execute([file_id])?;
    } else {
        let text =
            serde_json::to_string(&Value::Object(map.clone())).unwrap_or_else(|_| "{}".into());
        let mut stmt = conn.prepare_cached("UPDATE files SET metadata = ?1 WHERE id = ?2")?;
        stmt.execute(params![text, file_id])?;
    }
    Ok(())
}

fn create_node(conn: &rusqlite::Connection, node_type: &str, ref_id: i64) -> rusqlite::Result<i64> {
    {
        let mut stmt =
            conn.prepare_cached("INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)")?;
        stmt.execute(params![node_type, ref_id])?;
    }
    conn.prepare_cached("SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2")?
        .query_row(params![node_type, ref_id], |row| row.get(0))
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
pub fn cleanup_web(
    store: &Store,
    preserve_vue_components: bool,
    files: &[FileRow],
) -> trace_core::Result<()> {
    with_tx(store.connection(), |conn| {
        cleanup_web_edges_conn(conn, None)?;
        cleanup_web_files_conn(conn, preserve_vue_components, files)
    })
}

/// Delete web-owned edge rows (`WEB_EDGE_TYPES`), preserving WP-E's file-anchored
/// Vue `renders_component`/`uses_composable` edges. When `edge_type_filter` is
/// `Some`, only deletes the named subset.
pub(crate) fn cleanup_web_edges_conn(
    conn: &Connection,
    edge_type_filter: Option<&[&str]>,
) -> trace_core::Result<()> {
    // Resolve `edge_type` name -> id once so each DELETE binds the integer PK
    // directly instead of re-running a subquery per statement.
    let mut name_to_id: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT name, id FROM edge_types")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (name, id) = row.map_err(TraceError::db)?;
            name_to_id.insert(name, id);
        }
    }

    let is_wanted = |name: &str| -> bool {
        edge_type_filter
            .map(|names| names.contains(&name))
            .unwrap_or(true)
    };

    // Batch all plain edge types into a few `IN (...)` DELETEs using `idx_edges_type`.
    let plain_ids: Vec<i64> = WEB_EDGE_TYPES
        .iter()
        .filter(|t| !matches!(**t, "renders_component" | "uses_composable"))
        .filter(|t| is_wanted(t))
        .filter_map(|t| name_to_id.get(*t).copied())
        .collect();
    for chunk in plain_ids.chunks(200) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("DELETE FROM edges WHERE edge_type_id IN ({placeholders})");
        conn.execute(&sql, params_from_iter(chunk.iter()))
            .map_err(TraceError::db)?;
    }

    for special in ["renders_component", "uses_composable"] {
        if !is_wanted(special) {
            continue;
        }
        if let Some(id) = name_to_id.get(special) {
            conn.prepare_cached(
                "DELETE FROM edges WHERE edge_type_id = ?1 \
                 AND NOT (source_node_id IN ( \
                     SELECT n.id FROM nodes n JOIN files f ON f.id = n.ref_id \
                     WHERE n.node_type = 'file' AND f.path LIKE '%.vue'))",
            )
            .map_err(TraceError::db)?
            .execute([id])
            .map_err(TraceError::db)?;
        }
    }
    Ok(())
}

fn has_web_meta_key(raw: Option<&str>) -> bool {
    // Both `webIntegrations` and `webIntegrationSymbols` contain this prefix.
    raw.map(|s| s.contains("webIntegration")).unwrap_or(false)
}

/// Set-based cleanup of web Pass-1 entities, tracked extra symbols, roles and
/// metadata markers for `files` (any subset of indexed files). Applies the exact
/// per-file `is_candidate` / `had_marker` predicate as project-wide cleanup but
/// issues a handful of batched SQL statements instead of ~12 per candidate file.
pub(crate) fn cleanup_web_files_conn(
    conn: &Connection,
    preserve_vue_components: bool,
    files: &[FileRow],
) -> trace_core::Result<()> {
    const CHUNK: usize = 400;

    let mut clean_ids: Vec<i64> = Vec::new();
    let mut non_vue_clean_ids: Vec<i64> = Vec::new();
    let mut role_ids: Vec<i64> = Vec::new();
    // `(file_id, meta)` for files carrying our metadata markers.
    let mut marked_metas: Vec<(i64, Map<String, Value>)> = Vec::new();

    for file in files {
        let quick_marker = has_web_meta_key(file.metadata.as_deref());
        if !quick_marker && !is_candidate(file) {
            continue;
        }
        let meta = parse_meta(file.metadata.as_deref());
        let had_marker = meta.contains_key(META_MARKER) || meta.contains_key(META_SYMBOLS);
        if !is_candidate(file) && !had_marker {
            continue;
        }
        clean_ids.push(file.id);
        if !file.path.ends_with(".vue") {
            non_vue_clean_ids.push(file.id);
        }
        if file
            .framework_role
            .as_deref()
            .map(|r| WEB_FRAMEWORK_ROLES.contains(&r))
            .unwrap_or(false)
        {
            role_ids.push(file.id);
        }
        if had_marker {
            marked_metas.push((file.id, meta));
        }
    }

    // 1. Tracked extra symbols and their unified nodes.
    if !marked_metas.is_empty() {
        let mut extra_symbol_ids: Vec<String> = Vec::new();
        for (_, meta) in &marked_metas {
            if let Some(Value::Array(ids)) = meta.get(META_SYMBOLS) {
                for id in ids.iter().filter_map(|v| v.as_str()) {
                    extra_symbol_ids.push(id.to_string());
                }
            }
        }
        extra_symbol_ids.sort_unstable();
        extra_symbol_ids.dedup();
        for chunk in extra_symbol_ids.chunks(CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let subquery = format!("SELECT id FROM symbols WHERE symbol_id IN ({placeholders})");
            conn.prepare_cached(&format!(
                "DELETE FROM nodes WHERE node_type = 'symbol' AND ref_id IN ({subquery})"
            ))
            .map_err(TraceError::db)?
            .execute(params_from_iter(chunk.iter()))
            .map_err(TraceError::db)?;
            // Symbols can parent other symbols (GraphQL SDL fields point at
            // their container): detach children before the delete so the
            // self-FK stays valid regardless of order.
            conn.prepare_cached(&format!(
                "UPDATE symbols SET parent_id = NULL WHERE parent_id IN ({subquery})"
            ))
            .map_err(TraceError::db)?
            .execute(params_from_iter(chunk.iter()))
            .map_err(TraceError::db)?;
            conn.prepare_cached(&format!(
                "DELETE FROM symbols WHERE symbol_id IN ({placeholders})"
            ))
            .map_err(TraceError::db)?
            .execute(params_from_iter(chunk.iter()))
            .map_err(TraceError::db)?;
        }
    }

    if clean_ids.is_empty() {
        return Ok(());
    }

    // 2. Null out associations in other files that point at these models, and
    //    drop associations owned by these files (skip entirely when table empty).
    let has_orm_associations: bool = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM orm_associations)")
        .map_err(TraceError::db)?
        .query_row([], |row| row.get::<_, i64>(0))
        .map_err(TraceError::db)?
        != 0;
    if has_orm_associations {
        for chunk in clean_ids.chunks(CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            conn.execute(
                &format!(
                    "UPDATE orm_associations SET target_model_id = NULL \
                     WHERE target_model_id IN (SELECT id FROM orm_models WHERE file_id IN ({placeholders}))"
                ),
                params_from_iter(chunk.iter()),
            )
            .map_err(TraceError::db)?;
            conn.execute(
                &format!("DELETE FROM orm_associations WHERE file_id IN ({placeholders})"),
                params_from_iter(chunk.iter()),
            )
            .map_err(TraceError::db)?;
        }
    }

    // 3. Entity rows and their unified nodes. Pre-compute which files actually
    //    own rows per table so we never scan for files with nothing to delete.
    let clean_set: HashSet<i64> = clean_ids.iter().copied().collect();
    let non_vue_clean_set: HashSet<i64> = non_vue_clean_ids.iter().copied().collect();

    for (table, node_type) in [
        ("routes", "route"),
        ("components", "component"),
        ("migrations", "migration"),
        ("orm_models", "orm_model"),
    ] {
        // WP-E owns Vue component rows when its Vue integration is active.
        let skip_vue = preserve_vue_components && table == "components";
        let target_set = if skip_vue {
            &non_vue_clean_set
        } else {
            &clean_set
        };
        let owner_ids: Vec<i64> = {
            let mut stmt = conn
                .prepare(&format!("SELECT DISTINCT file_id FROM {table}"))
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, Option<i64>>(0))
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in rows {
                if let Some(id) = row.map_err(TraceError::db)? {
                    if target_set.contains(&id) {
                        out.push(id);
                    }
                }
            }
            out
        };
        if owner_ids.is_empty() {
            continue;
        }
        for chunk in owner_ids.chunks(CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql_nodes = format!(
                "DELETE FROM nodes WHERE node_type = ?1 AND ref_id IN \
                 (SELECT id FROM {table} WHERE file_id IN ({placeholders}))"
            );
            let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 1);
            params.push(&node_type);
            for id in chunk {
                params.push(id);
            }
            conn.execute(&sql_nodes, &*params).map_err(TraceError::db)?;
            let sql_table = format!("DELETE FROM {table} WHERE file_id IN ({placeholders})");
            conn.execute(&sql_table, params_from_iter(chunk.iter()))
                .map_err(TraceError::db)?;
        }
    }

    // 4. Framework role reset.
    for chunk in role_ids.chunks(CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        conn.prepare_cached(&format!(
            "UPDATE files SET framework_role = NULL WHERE id IN ({placeholders})"
        ))
        .map_err(TraceError::db)?
        .execute(params_from_iter(chunk.iter()))
        .map_err(TraceError::db)?;
    }

    // 5. Metadata marker removal (only files that carried a marker).
    for (file_id, mut meta) in marked_metas {
        meta.remove(META_MARKER);
        meta.remove(META_SYMBOLS);
        write_meta(conn, file_id, &meta).map_err(TraceError::db)?;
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
    with_tx(store.connection(), |conn| {
        persist_file_conn(conn, file, extraction, base_symbol_ids, source)
    })
}

pub(crate) fn persist_file_conn(
    conn: &Connection,
    file: &FileRow,
    extraction: &FileExtraction,
    base_symbol_ids: &HashSet<String>,
    source: &str,
) -> trace_core::Result<()> {
    let mut meta = parse_meta(file.metadata.as_deref());
    // cleanup_web already removed any previously tracked extras; discard the
    // stale tracking keys from the (pre-cleanup) file snapshot.
    meta.remove(META_MARKER);
    meta.remove(META_SYMBOLS);

    // ── Extra symbols ────────────────────────────────────────────────
    let mut extra_ids: Vec<String> = Vec::new();
    let mut symbol_id_to_db: HashMap<String, i64> = HashMap::new();
    if !extraction.symbols.is_empty() {
        let mut distinct_ids: Vec<&str> = Vec::with_capacity(extraction.symbols.len());
        for sym in &extraction.symbols {
            distinct_ids.push(sym.symbol_id.as_str());
        }
        distinct_ids.sort_unstable();
        distinct_ids.dedup();
        for chunk in distinct_ids.chunks(400) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql =
                format!("SELECT symbol_id, id FROM symbols WHERE symbol_id IN ({placeholders})");
            let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(params_from_iter(chunk.iter()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let (symbol_id, id) = row.map_err(TraceError::db)?;
                symbol_id_to_db.insert(symbol_id, id);
            }
        }
    }

    let offset_map = if extraction.symbols.is_empty() {
        HashMap::new()
    } else {
        trace_store::utf8_to_utf16_offset_map(
            source,
            extraction
                .symbols
                .iter()
                .flat_map(|s| [s.byte_start, s.byte_end]),
        )
    };

    let mut insert_symbol_stmt = if extraction.symbols.is_empty() {
        None
    } else {
        Some(
            conn.prepare(
                "INSERT OR IGNORE INTO symbols (file_id, symbol_id, name, kind, fqn, parent_id, \
                 signature, byte_start, byte_end, line_start, line_end, metadata) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )
            .map_err(TraceError::db)?,
        )
    };

    for sym in &extraction.symbols {
        if base_symbol_ids.contains(&sym.symbol_id) {
            continue;
        }
        if symbol_id_to_db.contains_key(&sym.symbol_id) {
            extra_ids.push(sym.symbol_id.clone());
            continue;
        }
        let parent_id = sym
            .parent_index
            .and_then(|p| extraction.symbols.get(p))
            .and_then(|parent| symbol_id_to_db.get(&parent.symbol_id).copied());
        let metadata = sym.metadata.as_ref().map(|v| v.to_string());
        // Schema v37 stores UTF-16 code-unit offsets (TS convention); extra
        // symbols carry parser UTF-8 byte offsets, so convert at persistence.
        let byte_start = *offset_map.get(&sym.byte_start).unwrap_or(&sym.byte_start) as i64;
        let byte_end = *offset_map.get(&sym.byte_end).unwrap_or(&sym.byte_end) as i64;
        let changed = insert_symbol_stmt
            .as_mut()
            .expect("insert statement prepared when symbols exist")
            .execute(params![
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
            ])
            .map_err(TraceError::db)?;
        let db_id: i64 = if changed > 0 {
            conn.last_insert_rowid()
        } else {
            conn.prepare_cached("SELECT id FROM symbols WHERE symbol_id = ?1")
                .map_err(TraceError::db)?
                .query_row([&sym.symbol_id], |row| row.get(0))
                .map_err(TraceError::db)?
        };
        create_node(conn, "symbol", db_id).map_err(TraceError::db)?;
        symbol_id_to_db.insert(sym.symbol_id.clone(), db_id);
        extra_ids.push(sym.symbol_id.clone());
    }
    drop(insert_symbol_stmt);

    // ── Role ─────────────────────────────────────────────────────────
    if let Some(role) = &extraction.framework_role {
        conn.prepare_cached("UPDATE files SET framework_role = ?1 WHERE id = ?2")
            .map_err(TraceError::db)?
            .execute(params![role, file.id])
            .map_err(TraceError::db)?;
    }

    // ── Entities ─────────────────────────────────────────────────────
    for route in &extraction.routes {
        insert_route(conn, file.id, route).map_err(TraceError::db)?;
    }
    for comp in &extraction.components {
        insert_component(conn, file.id, comp).map_err(TraceError::db)?;
    }
    for mig in &extraction.migrations {
        insert_migration(conn, file.id, mig).map_err(TraceError::db)?;
    }

    let mut model_ids: HashMap<String, i64> = HashMap::new();
    for model in &extraction.orm_models {
        let id = insert_orm_model(conn, file.id, model).map_err(TraceError::db)?;
        model_ids.insert(model.name.clone(), id);
    }
    for assoc in &extraction.orm_associations {
        insert_orm_association(conn, file.id, assoc, &model_ids).map_err(TraceError::db)?;
    }

    // ── Bookkeeping marker ───────────────────────────────────────────
    if !extra_ids.is_empty() {
        extra_ids.sort_unstable();
        extra_ids.dedup();
        meta.insert(
            META_SYMBOLS.into(),
            Value::Array(extra_ids.into_iter().map(Value::String).collect()),
        );
    } else {
        meta.remove(META_SYMBOLS);
    }
    meta.insert(META_MARKER.into(), Value::Bool(true));
    write_meta(conn, file.id, &meta).map_err(TraceError::db)?;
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
    conn.prepare_cached(
        "INSERT INTO routes (method, uri, name, handler, controller_symbol_id, middleware, metadata, file_id, line) \
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        route.method,
        route.uri,
        name,
        handler,
        middleware_json,
        metadata,
        file_id,
        route.line
    ])?;
    let id = conn.last_insert_rowid();
    create_node(conn, "route", id)?;
    Ok(())
}

fn insert_component(
    conn: &rusqlite::Connection,
    file_id: i64,
    comp: &WebComponent,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO components (file_id, name, kind, props, emits, slots, composables, framework) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        file_id,
        comp.name,
        comp.kind,
        json_to_sql(&comp.props),
        json_to_sql(&comp.emits),
        json_to_sql(&comp.slots),
        json_to_sql(&comp.composables),
        comp.framework
    ])?;
    let id = conn.last_insert_rowid();
    create_node(conn, "component", id)?;
    Ok(())
}

fn insert_migration(
    conn: &rusqlite::Connection,
    file_id: i64,
    mig: &WebMigration,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO migrations (file_id, table_name, operation, columns, indices, timestamp) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute(params![
        file_id,
        mig.table_name,
        mig.operation,
        json_to_sql(&mig.columns),
        json_to_sql(&mig.indices),
        mig.timestamp
    ])?;
    let id = conn.last_insert_rowid();
    create_node(conn, "migration", id)?;
    Ok(())
}

fn insert_orm_model(
    conn: &rusqlite::Connection,
    file_id: i64,
    model: &WebOrmModel,
) -> rusqlite::Result<i64> {
    conn.prepare_cached(
        "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, options, metadata) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        file_id,
        model.name,
        model.orm,
        model.collection_or_table,
        json_to_sql(&model.fields),
        json_to_sql(&model.options),
        json_to_sql(&model.metadata)
    ])?;
    let id = conn.last_insert_rowid();
    create_node(conn, "orm_model", id)?;
    Ok(id)
}

fn model_id_by_name(conn: &rusqlite::Connection, name: &str) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT id FROM orm_models WHERE name = ?1 ORDER BY id LIMIT 1")?
        .query_row([name], |row| row.get(0))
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
    conn.prepare_cached(
        "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, \
         kind, options, file_id, line) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?
    .execute(params![
        source_id,
        target_id,
        assoc.target_model_name,
        assoc.kind,
        json_to_sql(&assoc.options),
        file_id,
        assoc.line
    ])?;
    Ok(())
}

fn resolve_node_id_cached(
    conn: &Connection,
    endpoint: &Endpoint,
    symbol_node_cache: &mut HashMap<String, Option<i64>>,
    file_node_cache: &mut HashMap<i64, Option<i64>>,
) -> rusqlite::Result<Option<i64>> {
    match endpoint {
        Endpoint::NodeId(id) => Ok(Some(*id)),
        Endpoint::FileId(file_id) => {
            if let Some(cached) = file_node_cache.get(file_id) {
                return Ok(*cached);
            }
            let exists: Option<i64> = conn
                .prepare_cached("SELECT id FROM files WHERE id = ?1")?
                .query_row([file_id], |r| r.get(0))
                .optional()?;
            let node = match exists {
                Some(_) => Some(create_node(conn, "file", *file_id)?),
                None => None,
            };
            file_node_cache.insert(*file_id, node);
            Ok(node)
        }
        Endpoint::SymbolId(symbol_id) => {
            if let Some(cached) = symbol_node_cache.get(symbol_id.as_str()) {
                return Ok(*cached);
            }
            let symbol_db: Option<i64> = conn
                .prepare_cached("SELECT id FROM symbols WHERE symbol_id = ?1")?
                .query_row([symbol_id], |r| r.get(0))
                .optional()?;
            let node = match symbol_db {
                Some(id) => Some(create_node(conn, "symbol", id)?),
                None => None,
            };
            symbol_node_cache.insert(symbol_id.clone(), node);
            Ok(node)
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
    with_tx(store.connection(), |conn| insert_edges_conn(conn, edges))
}

pub(crate) fn insert_edges_conn(conn: &Connection, edges: &[WebEdge]) -> trace_core::Result<usize> {
    if edges.is_empty() {
        return Ok(0);
    }
    let mut edge_type_ids: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT name, id FROM edge_types")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (name, id) = row.map_err(TraceError::db)?;
            edge_type_ids.insert(name, id);
        }
    }

    let mut symbol_node_cache: HashMap<String, Option<i64>> = HashMap::new();
    let mut file_node_cache: HashMap<i64, Option<i64>> = HashMap::new();
    let mut stmt = conn
        .prepare(
            "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, \
             resolved, metadata, is_cross_ws, resolution_tier, confidence) \
             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, 0.95)",
        )
        .map_err(TraceError::db)?;

    let mut inserted = 0usize;
    for edge in edges {
        let Some(source_endpoint) = &edge.source else {
            continue;
        };
        let Some(edge_type_id) = edge_type_ids.get(&edge.edge_type).copied() else {
            continue;
        };
        let Some(source_id) = resolve_node_id_cached(
            conn,
            source_endpoint,
            &mut symbol_node_cache,
            &mut file_node_cache,
        )
        .map_err(TraceError::db)?
        else {
            continue;
        };
        let target_id = match &edge.target {
            Some(endpoint) => {
                resolve_node_id_cached(conn, endpoint, &mut symbol_node_cache, &mut file_node_cache)
                    .map_err(TraceError::db)?
                    .unwrap_or(source_id)
            }
            None => source_id,
        };
        let tier = edge.resolution_tier.as_deref().unwrap_or("ast_resolved");
        let metadata = edge.metadata.as_ref().map(|v| v.to_string());
        let changed = stmt
            .execute(params![
                source_id,
                target_id,
                edge_type_id,
                if edge.resolved { 1 } else { 0 },
                metadata,
                tier
            ])
            .map_err(TraceError::db)?;
        if changed > 0 {
            inserted += 1;
        }
    }
    Ok(inserted)
}

/// Build ORM association graph edges from stored `orm_associations` rows
/// (mirrors `src/indexer/edge-resolvers/orm.ts`).
pub fn orm_association_edges(store: &Store) -> trace_core::Result<Vec<WebEdge>> {
    orm_association_edges_conn(store.connection())
}

pub(crate) fn orm_association_edges_conn(conn: &Connection) -> trace_core::Result<Vec<WebEdge>> {
    let mut associations = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT a.source_model_id, a.target_model_id, a.target_model_name, a.kind, \
                        sm.orm, sm.name \
                 FROM orm_associations a \
                 JOIN orm_models sm ON sm.id = a.source_model_id \
                 ORDER BY a.id",
            )
            .map_err(TraceError::db)?;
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
            .map_err(TraceError::db)?;
        for row in rows {
            associations.push(row.map_err(TraceError::db)?);
        }
    }
    if associations.is_empty() {
        return Ok(Vec::new());
    }

    // model name → id (last id wins like TS Map.set insertion order).
    let mut model_name_map: HashMap<String, i64> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, name FROM orm_models ORDER BY id")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (id, name) = row.map_err(TraceError::db)?;
            model_name_map.insert(name, id);
        }
    }

    let mut node_cache: HashMap<(String, i64), i64> = HashMap::new();
    let mut model_node = |node_type: &str, ref_id: i64| -> trace_core::Result<i64> {
        let key = (node_type.to_string(), ref_id);
        if let Some(id) = node_cache.get(&key) {
            return Ok(*id);
        }
        let id = create_node(conn, node_type, ref_id).map_err(TraceError::db)?;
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

/// Load symbols for the given file ids in the exact `get_symbols_by_file` order
/// (`byte_start, id`), batching SQL `IN` clauses instead of one query per file.
pub(crate) fn symbols_for_files(
    conn: &Connection,
    file_ids: &[i64],
) -> trace_core::Result<HashMap<i64, Vec<SymbolRow>>> {
    let mut out: HashMap<i64, Vec<SymbolRow>> = HashMap::new();
    for chunk in file_ids.chunks(900) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT s.id, s.file_id, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, \
             s.signature, s.summary, s.byte_start, s.byte_end, s.line_start, s.line_end, \
             s.metadata, s.cyclomatic, s.max_nesting, s.param_count \
             FROM symbols s WHERE s.file_id IN ({placeholders}) \
             ORDER BY s.file_id, s.byte_start, s.id"
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                    row.get::<_, Option<i64>>(11)?,
                    row.get::<_, Option<i64>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, Option<i64>>(14)?,
                    row.get::<_, Option<i64>>(15)?,
                    row.get::<_, Option<i64>>(16)?,
                ))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (
                id,
                file_id,
                symbol_id,
                name,
                kind,
                fqn,
                parent_id,
                signature,
                summary,
                byte_start,
                byte_end,
                line_start,
                line_end,
                metadata,
                cyclomatic,
                max_nesting,
                param_count,
            ) = row.map_err(TraceError::db)?;
            out.entry(file_id).or_default().push(SymbolRow {
                id,
                file_id,
                symbol_id,
                name,
                kind,
                fqn,
                parent_id,
                signature,
                summary,
                byte_start,
                byte_end,
                line_start,
                line_end,
                metadata,
                cyclomatic,
                max_nesting,
                param_count,
            });
        }
    }
    Ok(out)
}

fn edge_type_ids_for_names(conn: &Connection, names: &[&str]) -> trace_core::Result<Vec<i64>> {
    let mut stmt = conn
        .prepare_cached("SELECT id FROM edge_types WHERE name = ?1")
        .map_err(TraceError::db)?;
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        if let Some(id) = stmt
            .query_row([name], |row| row.get::<_, i64>(0))
            .optional()
            .map_err(TraceError::db)?
        {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Delete all edges whose `edge_type` is in `names`.
pub(crate) fn delete_edge_types_named_conn(
    conn: &Connection,
    names: &[&str],
) -> trace_core::Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    let ids = edge_type_ids_for_names(conn, names)?;
    for chunk in ids.chunks(200) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        conn.execute(
            &format!("DELETE FROM edges WHERE edge_type_id IN ({placeholders})"),
            params_from_iter(chunk.iter()),
        )
        .map_err(TraceError::db)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum SourceNodeKind {
    File,
    Symbol,
}

/// Delete edges of `names` whose source node belongs to `file_ids` (either the
/// files' file nodes or symbol nodes of symbols owned by those files).
pub(crate) fn delete_edges_by_source_files_conn(
    conn: &Connection,
    names: &[&str],
    kind: SourceNodeKind,
    file_ids: &[i64],
) -> trace_core::Result<()> {
    if names.is_empty() || file_ids.is_empty() {
        return Ok(());
    }
    let type_ids = edge_type_ids_for_names(conn, names)?;
    if type_ids.is_empty() {
        return Ok(());
    }
    for t_chunk in type_ids.chunks(100) {
        let t_placeholders = vec!["?"; t_chunk.len()].join(",");
        for f_chunk in file_ids.chunks(400) {
            let f_placeholders = vec!["?"; f_chunk.len()].join(",");
            let sql = match kind {
                SourceNodeKind::File => format!(
                    "DELETE FROM edges WHERE edge_type_id IN ({t_placeholders}) \
                     AND source_node_id IN (SELECT id FROM nodes WHERE node_type = 'file' AND ref_id IN ({f_placeholders}))"
                ),
                SourceNodeKind::Symbol => format!(
                    "DELETE FROM edges WHERE edge_type_id IN ({t_placeholders}) \
                     AND source_node_id IN (SELECT n.id FROM nodes n WHERE n.node_type = 'symbol' \
                     AND n.ref_id IN (SELECT s.id FROM symbols s WHERE s.file_id IN ({f_placeholders})))"
                ),
            };
            let params = t_chunk
                .iter()
                .chain(f_chunk.iter())
                .copied()
                .collect::<Vec<i64>>();
            conn.execute(&sql, params_from_iter(params.iter()))
                .map_err(TraceError::db)?;
        }
    }
    Ok(())
}

/// Target `ref_id` (file id) values of existing `api_calls` edges (file-node
/// targets), excluding edges sourced at file nodes of `exclude_source_file_ids`.
pub(crate) fn api_call_target_file_ids_except(
    conn: &Connection,
    exclude_source_file_ids: &[i64],
) -> trace_core::Result<HashSet<i64>> {
    let mut stmt = conn
        .prepare_cached("SELECT id FROM edge_types WHERE name = 'api_calls'")
        .map_err(TraceError::db)?;
    let type_id: Option<i64> = stmt
        .query_row([], |row| row.get(0))
        .optional()
        .map_err(TraceError::db)?;
    drop(stmt);
    let Some(type_id) = type_id else {
        return Ok(HashSet::new());
    };
    let mut sql = String::from(
        "SELECT DISTINCT tn.ref_id FROM edges e \
         JOIN nodes tn ON tn.id = e.target_node_id \
         WHERE e.edge_type_id = ?1 AND tn.node_type = 'file'",
    );
    let mut bind: Vec<i64> = vec![type_id];
    for chunk in exclude_source_file_ids.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        sql.push_str(&format!(
            " AND e.source_node_id NOT IN (SELECT id FROM nodes WHERE node_type = 'file' AND ref_id IN ({placeholders}))"
        ));
        bind.extend_from_slice(chunk);
    }
    let mut query = conn.prepare(&sql).map_err(TraceError::db)?;
    let rows = query
        .query_map(params_from_iter(bind.iter()), |row| row.get::<_, i64>(0))
        .map_err(TraceError::db)?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// File ids that currently own `orm_models` or `orm_associations` rows.
pub(crate) fn orm_owner_file_ids(conn: &Connection) -> trace_core::Result<HashSet<i64>> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT file_id FROM orm_models WHERE file_id IS NOT NULL \
             UNION SELECT DISTINCT file_id FROM orm_associations WHERE file_id IS NOT NULL",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, i64>(0))
        .map_err(TraceError::db)?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

pub(crate) fn orm_edge_type(orm: &str, kind: &str) -> String {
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
