// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Routes repository (HTTP endpoints extracted by framework plugins).

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::repositories::{create_node, execute_cached, query_row_cached};
use crate::store::Store;

const ROUTE_COLS: &str =
    "r.id, r.method, r.uri, r.name, r.handler, r.controller_symbol_id, r.middleware, \
     r.metadata, r.file_id, r.line";

/// Row from the `routes` table (schema v37).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouteRow {
    pub id: i64,
    pub method: String,
    pub uri: String,
    pub name: Option<String>,
    pub handler: Option<String>,
    pub controller_symbol_id: Option<i64>,
    pub middleware: Option<String>,
    pub metadata: Option<String>,
    pub file_id: Option<i64>,
    pub line: Option<i64>,
}

/// Framework-plugin input for `insert_route` (mirrors TS `RawRoute`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RawRoute {
    pub method: String,
    pub uri: String,
    pub name: Option<String>,
    #[serde(
        alias = "controllerSymbolId",
        deserialize_with = "deserialize_opt_string"
    )]
    pub controller_symbol_id: Option<String>,
    pub handler: Option<String>,
    pub middleware: Vec<String>,
    #[serde(alias = "fileId")]
    pub file_id: Option<i64>,
    pub line: Option<i64>,
    pub metadata: Option<serde_json::Value>,
}

impl RawRoute {
    pub fn new(method: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            uri: uri.into(),
            ..Default::default()
        }
    }
}

fn deserialize_opt_string<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::Error;
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s)),
        Some(serde_json::Value::Number(n)) => Ok(Some(n.to_string())),
        Some(other) => Err(D::Error::custom(format!(
            "expected string or number for controller_symbol_id, got {other}"
        ))),
    }
}

fn map_route(row: &Row<'_>) -> rusqlite::Result<RouteRow> {
    Ok(RouteRow {
        id: row.get(0)?,
        method: row.get(1)?,
        uri: row.get(2)?,
        name: row.get(3)?,
        handler: row.get(4)?,
        controller_symbol_id: row.get(5)?,
        middleware: row.get(6)?,
        metadata: row.get(7)?,
        file_id: row.get(8)?,
        line: row.get(9)?,
    })
}

/// Insert a route and its `nodes` row. Mirrors TS `DomainRepository.insertRoute`.
///
/// A numeric `controller_symbol_id` is stored in the FK column; a non-numeric
/// controller reference is preserved in `middleware` JSON as
/// `{"middleware":[...],"controllerRef":"..."}` (the TS convention).
pub fn insert_route(conn: &Connection, file_id: i64, route: &RawRoute) -> Result<i64> {
    let mut resolved_controller: Option<i64> = None;
    let mut controller_ref: Option<String> = None;
    if let Some(raw) = &route.controller_symbol_id {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            match trimmed.parse::<i64>() {
                Ok(id) => resolved_controller = Some(id),
                Err(_) => controller_ref = Some(raw.clone()),
            }
        }
    }

    let middleware_json = if controller_ref.is_some() || !route.middleware.is_empty() {
        let mw_list = serde_json::to_string(&route.middleware)
            .map_err(|e| TraceError::Db(format!("serialize middleware: {e}")))?;
        let mut out = format!("{{\"middleware\":{mw_list}");
        if let Some(reference) = &controller_ref {
            let escaped = serde_json::to_string(reference)
                .map_err(|e| TraceError::Db(format!("serialize controllerRef: {e}")))?;
            out.push_str(",\"controllerRef\":");
            out.push_str(&escaped);
        }
        out.push('}');
        Some(out)
    } else {
        None
    };
    let metadata_json = route.metadata.as_ref().map(|value| value.to_string());

    execute_cached(
        conn,
        "INSERT INTO routes (method, uri, name, controller_symbol_id, middleware, metadata, file_id, line) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            route.method,
            route.uri,
            route.name,
            resolved_controller,
            middleware_json,
            metadata_json,
            file_id,
            route.line,
        ],
    )?;
    let route_id = conn.last_insert_rowid();
    let _ = create_node(conn, "route", route_id)?;
    Ok(route_id)
}

pub fn get_route_by_uri_and_method(
    conn: &Connection,
    uri: &str,
    method: &str,
) -> Result<Option<RouteRow>> {
    let sql = format!("SELECT {ROUTE_COLS} FROM routes r WHERE r.uri = ?1 AND r.method = ?2");
    query_row_cached(conn, &sql, params![uri, method], map_route)
        .optional()
        .map_err(TraceError::db)
}

pub fn get_all_routes(conn: &Connection) -> Result<Vec<RouteRow>> {
    let sql = format!("SELECT {ROUTE_COLS} FROM routes r");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt.query_map([], map_route).map_err(TraceError::db)?;
    collect(rows)
}

pub fn update_route_uri(conn: &Connection, id: i64, uri: &str) -> Result<()> {
    execute_cached(
        conn,
        "UPDATE routes SET uri = ?1 WHERE id = ?2",
        params![uri, id],
    )?;
    Ok(())
}

/// `method` + pattern lookup where `{param}` path segments become SQL `%`
/// wildcards; an exact URI match wins over the first wildcard hit.
pub fn find_route_by_pattern(
    conn: &Connection,
    uri: &str,
    method: &str,
) -> Result<Option<RouteRow>> {
    let like_pattern = replace_path_params(uri);
    let sql = format!("SELECT {ROUTE_COLS} FROM routes r WHERE r.method = ?1 AND r.uri LIKE ?2");
    let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
    let rows = stmt
        .query_map(params![method.to_uppercase(), like_pattern], map_route)
        .map_err(TraceError::db)?;
    let routes = collect(rows)?;
    if let Some(exact) = routes.iter().find(|r| r.uri == uri) {
        return Ok(Some(exact.clone()));
    }
    Ok(routes.into_iter().next())
}

fn replace_path_params(uri: &str) -> String {
    let mut out = String::with_capacity(uri.len());
    let mut rest = uri;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 1..].find('}') {
            let end = start + 1 + end;
            if end > start + 1 {
                out.push('%');
                rest = &rest[end + 1..];
                continue;
            }
            // Empty `{}` is not a path parameter; keep it literal.
            out.push_str(&rest[start..=end]);
            rest = &rest[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
        }
    }
    out.push_str(rest);
    out
}

fn collect<T>(rows: impl Iterator<Item = rusqlite::Result<T>>) -> Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Lightweight wrapper mirroring TS `DomainRepository`'s route methods.
pub struct RoutesRepository<'a> {
    conn: &'a Connection,
}

impl<'a> RoutesRepository<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_route(&self, file_id: i64, route: &RawRoute) -> Result<i64> {
        insert_route(self.conn, file_id, route)
    }

    pub fn get_route_by_uri_and_method(&self, uri: &str, method: &str) -> Result<Option<RouteRow>> {
        get_route_by_uri_and_method(self.conn, uri, method)
    }

    pub fn get_all_routes(&self) -> Result<Vec<RouteRow>> {
        get_all_routes(self.conn)
    }

    pub fn update_route_uri(&self, id: i64, uri: &str) -> Result<()> {
        update_route_uri(self.conn, id, uri)
    }

    pub fn find_route_by_pattern(&self, uri: &str, method: &str) -> Result<Option<RouteRow>> {
        find_route_by_pattern(self.conn, uri, method)
    }
}

impl Store {
    pub fn insert_route(&self, file_id: i64, route: &RawRoute) -> Result<i64> {
        insert_route(self.connection(), file_id, route)
    }

    pub fn get_route_by_uri_and_method(&self, uri: &str, method: &str) -> Result<Option<RouteRow>> {
        get_route_by_uri_and_method(self.connection(), uri, method)
    }

    pub fn get_all_routes(&self) -> Result<Vec<RouteRow>> {
        get_all_routes(self.connection())
    }

    pub fn update_route_uri(&self, id: i64, uri: &str) -> Result<()> {
        update_route_uri(self.connection(), id, uri)
    }

    pub fn find_route_by_pattern(&self, uri: &str, method: &str) -> Result<Option<RouteRow>> {
        find_route_by_pattern(self.connection(), uri, method)
    }
}
