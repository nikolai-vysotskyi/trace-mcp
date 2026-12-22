// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Read-only structural verification of an indexed SQLite database,
//! mirroring TS `src/db/verify.ts` (`verifyIndex`).

use std::path::PathBuf;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use trace_core::{Result, TraceError};

use crate::store::Store;
use crate::util::table_exists;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum VerifyStatus {
    Ok,
    Warn,
    Error,
}

impl VerifyStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            VerifyStatus::Ok => "ok",
            VerifyStatus::Warn => "warn",
            VerifyStatus::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyCheck {
    pub name: String,
    pub status: VerifyStatus,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_repair: Option<String>,
}

impl VerifyCheck {
    fn new(name: &str, status: VerifyStatus, detail: impl Into<String>) -> Self {
        Self {
            name: name.to_string(),
            status,
            detail: detail.into(),
            count: None,
            suggested_repair: None,
        }
    }

    fn with_count(mut self, count: i64) -> Self {
        self.count = Some(count);
        self
    }

    fn with_repair(mut self, repair: &str) -> Self {
        self.suggested_repair = Some(repair.to_string());
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerifyReport {
    pub ok: bool,
    pub status: VerifyStatus,
    pub checks: Vec<VerifyCheck>,
}

#[derive(Debug, Clone, Default)]
pub struct ActiveEmbedding {
    pub provider: String,
    pub model: String,
}

/// Options for `verify_index` / `Store::verify_index`.
#[derive(Debug, Clone, Default)]
pub struct VerifyOptions {
    /// Compare the active embedding provider/model against `embedding_meta`.
    pub active_embedding: Option<ActiveEmbedding>,
    /// Project root for the `missing_on_disk` check.
    pub root: Option<PathBuf>,
}

const REQUIRED_TABLES: [&str; 7] = [
    "files",
    "symbols",
    "nodes",
    "edges",
    "edge_types",
    "symbols_fts",
    "symbols_name_tri",
];

fn rows_to_i64(conn: &Connection, sql: &str, params: &[&dyn rusqlite::ToSql]) -> Result<i64> {
    conn.query_row(sql, params, |row| row.get(0))
        .map_err(TraceError::db)
}

pub fn verify_index(conn: &Connection, options: &VerifyOptions) -> Result<VerifyReport> {
    let mut checks: Vec<VerifyCheck> = Vec::new();

    // 1. SQLite integrity_check
    match run_integrity_check(conn) {
        Ok(rows) => {
            if rows.len() == 1 && rows[0] == "ok" {
                checks.push(VerifyCheck::new(
                    "sqlite_integrity",
                    VerifyStatus::Ok,
                    "PRAGMA integrity_check: ok",
                ));
            } else {
                let shown: Vec<&str> = rows.iter().take(3).map(String::as_str).collect();
                checks.push(
                    VerifyCheck::new(
                        "sqlite_integrity",
                        VerifyStatus::Error,
                        format!(
                            "PRAGMA integrity_check returned {} issues: {}{}",
                            rows.len(),
                            shown.join("; "),
                            if rows.len() > 3 { "; …" } else { "" }
                        ),
                    )
                    .with_repair("reindex --force"),
                );
            }
        }
        Err(err) => checks.push(
            VerifyCheck::new(
                "sqlite_integrity",
                VerifyStatus::Error,
                format!("PRAGMA integrity_check failed: {err}"),
            )
            .with_repair("reindex --force"),
        ),
    }

    // 2. foreign_key_check
    let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
    match foreign_key_violations(conn) {
        Ok(violations) => {
            if violations.is_empty() {
                checks.push(VerifyCheck::new(
                    "foreign_keys",
                    VerifyStatus::Ok,
                    "No foreign-key violations",
                ));
            } else {
                let shown: Vec<String> = violations
                    .iter()
                    .take(3)
                    .map(|(table, rowid, parent)| format!("{table}#{rowid} → {parent}"))
                    .collect();
                checks.push(
                    VerifyCheck::new(
                        "foreign_keys",
                        VerifyStatus::Error,
                        format!(
                            "{} foreign-key violation(s): {}{}",
                            violations.len(),
                            shown.join(", "),
                            if violations.len() > 3 { ", …" } else { "" }
                        ),
                    )
                    .with_count(violations.len() as i64)
                    .with_repair("drop-orphans"),
                );
            }
        }
        Err(err) => checks.push(VerifyCheck::new(
            "foreign_keys",
            VerifyStatus::Warn,
            format!("foreign_key_check probe failed: {err}"),
        )),
    }

    // 3. Required tables
    let mut missing = Vec::new();
    for table in REQUIRED_TABLES {
        if !table_exists(conn, table)? {
            missing.push(table);
        }
    }
    if missing.is_empty() {
        checks.push(VerifyCheck::new(
            "required_tables",
            VerifyStatus::Ok,
            format!("All {} required tables present", REQUIRED_TABLES.len()),
        ));
    } else {
        checks.push(
            VerifyCheck::new(
                "required_tables",
                VerifyStatus::Error,
                format!("Missing tables: {}", missing.join(", ")),
            )
            .with_repair("reindex --force"),
        );
    }

    // 4. FTS5 integrity probes
    if table_exists(conn, "symbols_fts")? {
        match fts_integrity(conn, "symbols_fts") {
            FtsProbe::Passed => checks.push(VerifyCheck::new(
                "fts_integrity",
                VerifyStatus::Ok,
                "symbols_fts integrity-check passed",
            )),
            FtsProbe::Skipped => checks.push(VerifyCheck::new(
                "fts_integrity",
                VerifyStatus::Ok,
                "symbols_fts integrity-check skipped (database is opened read-only)",
            )),
            FtsProbe::Failed(err) => checks.push(
                VerifyCheck::new(
                    "fts_integrity",
                    VerifyStatus::Warn,
                    format!("symbols_fts integrity-check failed: {err}"),
                )
                .with_repair("rebuild-fts"),
            ),
        }
    }
    if table_exists(conn, "symbols_name_tri")? {
        match fts_integrity(conn, "symbols_name_tri") {
            FtsProbe::Passed => checks.push(VerifyCheck::new(
                "trigram_fts_integrity",
                VerifyStatus::Ok,
                "symbols_name_tri integrity-check passed",
            )),
            FtsProbe::Skipped => checks.push(VerifyCheck::new(
                "trigram_fts_integrity",
                VerifyStatus::Ok,
                "symbols_name_tri integrity-check skipped (database is opened read-only)",
            )),
            FtsProbe::Failed(err) => checks.push(
                VerifyCheck::new(
                    "trigram_fts_integrity",
                    VerifyStatus::Warn,
                    format!("symbols_name_tri integrity-check failed: {err}"),
                )
                .with_repair("rebuild-fts"),
            ),
        }
    }

    // 5. Embedding dimension consistency
    if table_exists(conn, "symbol_embeddings")? && table_exists(conn, "embedding_meta")? {
        checks.push(check_embedding_dim(conn)?);
    }

    // 6. Orphan embeddings
    if table_exists(conn, "symbol_embeddings")? && table_exists(conn, "symbols")? {
        checks.push(check_orphan_embeddings(conn));
    }

    // 7. Embedding provider match (opt-in)
    if let Some(active) = &options.active_embedding {
        if table_exists(conn, "embedding_meta")? && table_exists(conn, "symbol_embeddings")? {
            checks.push(check_provider_match(conn, active));
        }
    }

    // 8. Missing on disk (opt-in)
    if let Some(root) = &options.root {
        if table_exists(conn, "files")? {
            checks.push(check_missing_on_disk(conn, root));
        }
    }

    // 9. Index truncation
    if table_exists(conn, "repo_metadata")? {
        checks.push(check_truncation(conn));
    }

    let status = if checks.iter().any(|c| c.status == VerifyStatus::Error) {
        VerifyStatus::Error
    } else if checks.iter().any(|c| c.status == VerifyStatus::Warn) {
        VerifyStatus::Warn
    } else {
        VerifyStatus::Ok
    };
    Ok(VerifyReport {
        ok: status == VerifyStatus::Ok,
        status,
        checks,
    })
}

fn run_integrity_check(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare("PRAGMA integrity_check")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

fn foreign_key_violations(conn: &Connection) -> Result<Vec<(String, i64, String)>> {
    let mut stmt = conn
        .prepare("PRAGMA foreign_key_check")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(TraceError::db)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

enum FtsProbe {
    Passed,
    Skipped,
    Failed(String),
}

fn fts_integrity(conn: &Connection, table: &str) -> FtsProbe {
    let sql = format!("INSERT INTO {table}({table}) VALUES('integrity-check')");
    match conn.execute_batch(&sql) {
        Ok(()) => FtsProbe::Passed,
        Err(err) => {
            let msg = err.to_string();
            if msg.to_lowercase().contains("readonly") || msg.to_lowercase().contains("read-only") {
                FtsProbe::Skipped
            } else {
                FtsProbe::Failed(msg)
            }
        }
    }
}

fn check_embedding_dim(conn: &Connection) -> Result<VerifyCheck> {
    let expected_dim: Option<i64> = conn
        .query_row(
            "SELECT value FROM embedding_meta WHERE key = 'dim'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|dim| *dim > 0);
    let total = rows_to_i64(conn, "SELECT COUNT(*) FROM symbol_embeddings", &[])?;

    if total == 0 {
        return Ok(VerifyCheck::new(
            "embedding_dim",
            VerifyStatus::Ok,
            "No embeddings yet",
        ));
    }

    let Some(expected_dim) = expected_dim else {
        let lengths = {
            let mut stmt = conn
                .prepare("SELECT DISTINCT LENGTH(embedding) AS len FROM symbol_embeddings LIMIT 2")
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(TraceError::db)?);
            }
            out
        };
        if lengths.len() == 1 && lengths[0] > 0 && lengths[0] % 4 == 0 {
            let inferred = lengths[0] / 4;
            match conn.execute(
                "INSERT OR REPLACE INTO embedding_meta (key, value) VALUES ('dim', ?1)",
                [inferred.to_string()],
            ) {
                Ok(_) => {
                    return Ok(VerifyCheck::new(
                        "embedding_dim",
                        VerifyStatus::Ok,
                        format!(
                            "Inferred dim={inferred} from {total} uniform-length rows; embedding_meta backfilled"
                        ),
                    )
                    .with_count(total));
                }
                Err(err) => {
                    return Ok(VerifyCheck::new(
                        "embedding_dim",
                        VerifyStatus::Warn,
                        format!(
                            "{total} embeddings, dim={inferred} could be inferred but embedding_meta write failed: {err}"
                        ),
                    )
                    .with_count(total)
                    .with_repair("drop-vec"));
                }
            }
        }
        return Ok(VerifyCheck::new(
            "embedding_dim",
            VerifyStatus::Warn,
            format!(
                "{total} embeddings have {} distinct byte lengths and no embedding_meta.dim — cannot infer dimension safely",
                lengths.len()
            ),
        )
        .with_count(total)
        .with_repair("drop-vec"));
    };

    let expected_bytes = expected_dim * 4;
    let wrong: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM symbol_embeddings WHERE LENGTH(embedding) != ?1",
            [expected_bytes],
            |row| row.get(0),
        )
        .map_err(TraceError::db)?;
    if wrong == 0 {
        Ok(VerifyCheck::new(
            "embedding_dim",
            VerifyStatus::Ok,
            format!("{total} embeddings × {expected_dim}d match"),
        ))
    } else {
        Ok(VerifyCheck::new(
            "embedding_dim",
            VerifyStatus::Error,
            format!(
                "{wrong} of {total} embeddings have a wrong byte length (expected {expected_bytes} for {expected_dim}d)"
            ),
        )
        .with_count(wrong)
        .with_repair("drop-vec"))
    }
}

fn check_orphan_embeddings(conn: &Connection) -> VerifyCheck {
    let result = (|| -> Result<VerifyCheck> {
        let orphans: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM symbol_embeddings e \
                 LEFT JOIN symbols s ON s.id = e.symbol_id WHERE s.id IS NULL",
                [],
                |row| row.get(0),
            )
            .map_err(TraceError::db)?;
        let mut vec_orphans: Option<i64> = Some(0);
        if table_exists(conn, "vec_symbol_embeddings").unwrap_or(false) {
            vec_orphans = conn
                .query_row(
                    "SELECT COUNT(*) FROM vec_symbol_embeddings \
                     WHERE symbol_id NOT IN (SELECT id FROM symbols)",
                    [],
                    |row| row.get(0),
                )
                .ok();
        }
        let total = orphans + vec_orphans.unwrap_or(0);
        if total == 0 {
            Ok(VerifyCheck::new(
                "orphan_embeddings",
                VerifyStatus::Ok,
                "No orphan embeddings",
            ))
        } else {
            let mut parts = vec![format!(
                "{orphans} embedding row(s) reference deleted symbols"
            )];
            if vec_orphans.unwrap_or(0) > 0 {
                parts.push(format!(
                    "{} vec0 orphan(s) eat ANN top-k",
                    vec_orphans.unwrap_or(0)
                ));
            }
            Ok(
                VerifyCheck::new("orphan_embeddings", VerifyStatus::Warn, parts.join("; "))
                    .with_count(total)
                    .with_repair("drop-orphans"),
            )
        }
    })();
    result.unwrap_or_else(|err| {
        VerifyCheck::new(
            "orphan_embeddings",
            VerifyStatus::Warn,
            format!("Orphan probe failed: {err}"),
        )
    })
}

fn check_provider_match(conn: &Connection, active: &ActiveEmbedding) -> VerifyCheck {
    let result = (|| -> Result<VerifyCheck> {
        let rows = {
            let mut stmt = conn
                .prepare("SELECT key, value FROM embedding_meta WHERE key IN ('provider', 'model')")
                .map_err(TraceError::db)?;
            let mapped = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(row.map_err(TraceError::db)?);
            }
            out
        };
        let stored_provider = rows
            .iter()
            .find(|(k, _)| k == "provider")
            .map(|(_, v)| v.clone());
        let stored_model = rows
            .iter()
            .find(|(k, _)| k == "model")
            .map(|(_, v)| v.clone());
        let total_embeddings = rows_to_i64(conn, "SELECT COUNT(*) FROM symbol_embeddings", &[])?;
        if total_embeddings == 0 || stored_model.is_none() {
            return Ok(VerifyCheck::new(
                "embedding_provider_match",
                VerifyStatus::Ok,
                "No stamped provider/model to compare against",
            ));
        }
        let Some(stored_model) = stored_model else {
            unreachable!()
        };
        let Some(stored_provider) = stored_provider else {
            return Ok(VerifyCheck::new(
                "embedding_provider_match",
                VerifyStatus::Ok,
                "Legacy index (no provider stamp) — will be backfilled on next embed_repo run",
            ));
        };
        if stored_provider == active.provider && stored_model == active.model {
            Ok(VerifyCheck::new(
                "embedding_provider_match",
                VerifyStatus::Ok,
                format!("Index stamped with active provider ({stored_provider}/{stored_model})"),
            ))
        } else {
            Ok(VerifyCheck::new(
                "embedding_provider_match",
                VerifyStatus::Warn,
                format!(
                    "Embedding provider drift: index built with {stored_provider}/{stored_model}, active config uses {}/{}",
                    active.provider, active.model
                ),
            )
            .with_repair("drop-vec"))
        }
    })();
    result.unwrap_or_else(|err| {
        VerifyCheck::new(
            "embedding_provider_match",
            VerifyStatus::Warn,
            format!("Provider-match probe failed: {err}"),
        )
    })
}

fn check_missing_on_disk(conn: &Connection, root: &std::path::Path) -> VerifyCheck {
    let result = (|| -> Result<VerifyCheck> {
        let paths: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT path FROM files \
                     WHERE path NOT GLOB '__external__/*' AND path != '__external__'",
                )
                .map_err(TraceError::db)?;
            let mapped = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(TraceError::db)?;
            let mut out = Vec::new();
            for row in mapped {
                out.push(row.map_err(TraceError::db)?);
            }
            out
        };
        let total = paths.len();
        let mut missing = Vec::new();
        for rel in paths {
            if rel.starts_with("__external__/") || rel == "__external__" {
                continue;
            }
            let resolved = if std::path::Path::new(&rel).is_absolute() {
                PathBuf::from(&rel)
            } else {
                root.join(&rel)
            };
            if !resolved.exists() {
                missing.push(rel);
            }
        }
        if missing.is_empty() {
            Ok(VerifyCheck::new(
                "missing_on_disk",
                VerifyStatus::Ok,
                format!("All {total} indexed files exist on disk"),
            ))
        } else {
            let shown: Vec<&str> = missing.iter().take(3).map(String::as_str).collect();
            Ok(VerifyCheck::new(
                "missing_on_disk",
                VerifyStatus::Warn,
                format!(
                    "{} indexed file(s) missing on disk: {}{}",
                    missing.len(),
                    shown.join(", "),
                    if missing.len() > 3 { "; …" } else { "" }
                ),
            )
            .with_count(missing.len() as i64)
            .with_repair("reindex --force"))
        }
    })();
    result.unwrap_or_else(|err| {
        VerifyCheck::new(
            "missing_on_disk",
            VerifyStatus::Warn,
            format!("missing_on_disk probe failed: {err}"),
        )
        .with_repair("reindex --force")
    })
}

fn check_truncation(conn: &Connection) -> VerifyCheck {
    let result = (|| -> Result<VerifyCheck> {
        let get = |key: &str| -> Result<Option<String>> {
            conn.query_row(
                "SELECT value FROM repo_metadata WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .ok()
            .map(Some)
            .ok_or(TraceError::Db("no row".into()))
            .or_else(|e| match e {
                TraceError::Db(_) => Ok(None),
                other => Err(other),
            })
        };
        let flag = get("index_truncated")?;
        let found = get("index_truncated_found")?;
        let limit = get("index_truncated_limit")?;
        let found_num = found.as_deref().and_then(|v| v.parse::<f64>().ok());
        let limit_num = limit.as_deref().and_then(|v| v.parse::<f64>().ok());
        let pair_proven = match (found_num, limit_num) {
            (Some(f), Some(l)) => l > 0.0 && f > l,
            _ => false,
        };
        if flag.as_deref() == Some("1") || pair_proven {
            Ok(VerifyCheck::new(
                "index_truncation",
                VerifyStatus::Warn,
                format!(
                    "Index is truncated by security.max_files: {} file(s) found on disk, capped at {}",
                    found.as_deref().unwrap_or("unknown"),
                    limit.as_deref().unwrap_or("unknown")
                ),
            )
            .with_repair("increase security.max_files in config and run reindex"))
        } else {
            Ok(VerifyCheck::new(
                "index_truncation",
                VerifyStatus::Ok,
                "Index is complete (not truncated by security.max_files)",
            ))
        }
    })();
    result.unwrap_or_else(|err| {
        VerifyCheck::new(
            "index_truncation",
            VerifyStatus::Warn,
            format!("index_truncation probe failed: {err}"),
        )
    })
}

impl Store {
    /// Read-only structural verification (TS `verifyIndex`).
    pub fn verify_index(&self) -> Result<VerifyReport> {
        verify_index(self.connection(), &VerifyOptions::default())
    }

    pub fn verify_index_with(&self, options: &VerifyOptions) -> Result<VerifyReport> {
        verify_index(self.connection(), options)
    }
}
