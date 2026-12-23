// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Index statistics helpers mirroring TS `AnalyticsRepository.getStats()`.

use rusqlite::{params_from_iter, Connection};
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::repair::{RepairMode, RepairResult};
use crate::store::Store;
use crate::verify::VerifyReport;

/// Aggregate index counters (TS `IndexStats`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexStats {
    pub total_files: i64,
    pub total_symbols: i64,
    pub total_edges: i64,
    pub total_nodes: i64,
    /// HTTP method routes only (GET/POST/PUT/DELETE/PATCH/OPTIONS/HEAD).
    pub total_routes: i64,
    /// Non-HTTP synthetic routes (MCP TOOL/RESOURCE/PROMPT/JOB, SCHEMA, CLI).
    pub total_resource_routes: i64,
    /// Test-fixture routes (`method LIKE 'TEST%'`).
    pub total_test_fixture_routes: i64,
    pub total_components: i64,
    pub total_migrations: i64,
    pub partial_files: i64,
    pub error_files: i64,
}

const HTTP_METHODS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "OPTIONS", "HEAD"];

fn count(conn: &Connection, sql: &str) -> Result<i64> {
    let mut stmt = conn.prepare_cached(sql).map_err(TraceError::db)?;
    stmt.query_row([], |row| row.get(0)).map_err(TraceError::db)
}

pub fn index_stats(conn: &Connection) -> Result<IndexStats> {
    let total_files = count(conn, "SELECT COUNT(*) FROM files")?;
    let total_symbols = count(conn, "SELECT COUNT(*) FROM symbols")?;
    let total_edges = count(conn, "SELECT COUNT(*) FROM edges")?;
    let total_nodes = count(conn, "SELECT COUNT(*) FROM nodes")?;

    let placeholders = vec!["?"; HTTP_METHODS.len()].join(",");
    let mut http_stmt = conn
        .prepare_cached(&format!(
            "SELECT COUNT(*) FROM routes WHERE method IN ({placeholders})"
        ))
        .map_err(TraceError::db)?;
    let http_route_count: i64 = http_stmt
        .query_row(params_from_iter(HTTP_METHODS.iter()), |row| row.get(0))
        .map_err(TraceError::db)?;
    drop(http_stmt);
    let test_fixture_route_count = count(
        conn,
        "SELECT COUNT(*) FROM routes WHERE method LIKE 'TEST%'",
    )?;
    let total_route_count = count(conn, "SELECT COUNT(*) FROM routes")?;
    let resource_route_count =
        (total_route_count - http_route_count - test_fixture_route_count).max(0);

    let total_components = count(conn, "SELECT COUNT(*) FROM components")?;
    let total_migrations = count(conn, "SELECT COUNT(*) FROM migrations")?;
    let partial_files = count(conn, "SELECT COUNT(*) FROM files WHERE status = 'partial'")?;
    let error_files = count(conn, "SELECT COUNT(*) FROM files WHERE status = 'error'")?;

    Ok(IndexStats {
        total_files,
        total_symbols,
        total_edges,
        total_nodes,
        total_routes: http_route_count,
        total_resource_routes: resource_route_count,
        total_test_fixture_routes: test_fixture_route_count,
        total_components,
        total_migrations,
        partial_files,
        error_files,
    })
}

impl Store {
    /// Alias matching TS `Store.getStats()`.
    pub fn get_stats(&self) -> Result<IndexStats> {
        self.index_stats()
    }

    /// Alias matching TS `verifyIndex(store.db)`.
    pub fn verify(&self) -> Result<VerifyReport> {
        self.verify_index()
    }

    /// Alias for `repair_index`.
    pub fn repair(&self, mode: RepairMode) -> Result<RepairResult> {
        self.repair_index(mode)
    }
}

impl Store {
    /// Extended index counters (TS `Store.getStats()`).
    pub fn index_stats(&self) -> Result<IndexStats> {
        index_stats(self.connection())
    }
}
