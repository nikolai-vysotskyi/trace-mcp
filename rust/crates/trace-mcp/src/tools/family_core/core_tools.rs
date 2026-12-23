// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Core tool family (`src/tools/register/core.ts`): index lifecycle, health,
//! project orientation and env-var inspection.

#![allow(clippy::type_complexity)]

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_index::{index_repository, IndexOptions};
use trace_store::Store;

use crate::tools::{Tool, ToolContext};

use super::helpers::*;
use super::project_info::build_project_info;
use super::schemas;

// ── get_index_health ───────────────────────────────────────────────────────

pub struct GetIndexHealthTool;

fn call_get_index_health(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let _ = require_object(args)?;
    let store = &ctx.store;
    let conn = store.connection();
    let stats = index_stats(store)?;

    let total_files = stats["totalFiles"].as_i64().unwrap_or(0);
    let total_symbols = stats["totalSymbols"].as_i64().unwrap_or(0);
    let total_edges = stats["totalEdges"].as_i64().unwrap_or(0);
    let partial_files = stats["partialFiles"].as_i64().unwrap_or(0);
    let error_files = stats["errorFiles"].as_i64().unwrap_or(0);

    let mut warnings: Vec<String> = Vec::new();
    let mut status = "ok";
    if total_files == 0 {
        status = "empty";
    } else if partial_files > 0 || error_files > 0 {
        status = "degraded";
        if partial_files > 0 {
            warnings.push(format!("{partial_files} files parsed partially"));
        }
        if error_files > 0 {
            warnings.push(format!("{error_files} files failed to parse"));
        }
    }

    if total_symbols > 0 && total_edges == 0 {
        if status == "ok" {
            status = "degraded";
        }
        warnings.push(format!(
            "{total_symbols} symbols indexed but 0 edges linked. Call graph queries (get_call_graph, find_usages, get_change_impact) will return empty results. This usually indicates edge resolution failed — check language plugin support and re-run reindex."
        ));
    } else if total_symbols > 50
        && total_edges > 0
        && total_edges < (total_symbols as f64 * 0.1) as i64
    {
        let ratio = ((total_edges as f64 / total_symbols as f64) * 100.0).round() as i64;
        warnings.push(format!(
            "Low edge density: {total_edges} edges for {total_symbols} symbols ({ratio}% ratio). Some call graph queries may return incomplete results."
        ));
    }

    let truncation = read_index_truncation(conn);
    if let Some((found, limit)) = truncation {
        if status == "ok" {
            status = "degraded";
        }
        warnings.push(format!(
            "File count exceeds security.max_files limit ({found} found, capped at {limit}). The index is partial; some subtrees/files are omitted. Increase security.max_files in config to index more."
        ));
    }

    let mut out = Map::new();
    out.insert("status".into(), json!(status));
    out.insert("stats".into(), stats);

    if total_symbols > 0 {
        // `repair_index drop-vec` removes symbol_embeddings; treat a missing
        // table as zero embeddings instead of failing the whole health report.
        let queued = if table_exists(conn, "symbol_embeddings") {
            count_query(
                conn,
                "SELECT COUNT(*) FROM symbols s LEFT JOIN symbol_embeddings se ON se.symbol_id = s.id WHERE se.symbol_id IS NULL",
            )?
        } else {
            total_symbols
        };
        let embedded = (total_symbols - queued).max(0);
        let coverage_pct = ((embedded as f64 / total_symbols as f64) * 100.0).round() as i64;
        let enabled = false;
        out.insert(
            "embedding".into(),
            json!({
                "enabled": enabled,
                "totalSymbols": total_symbols,
                "embedded": embedded,
                "coveragePct": coverage_pct,
                "queued": queued,
            }),
        );
        if !enabled {
            warnings.push(format!(
                "Semantic search is disabled (ai.enabled=false or ai.features.embedding=false): {embedded}/{total_symbols} symbols have vectors but none are used — search is FTS-only. Enable an AI provider and run embed_repo for hybrid ranking."
            ));
        }
    }

    if let Some((found, limit)) = truncation {
        out.insert(
            "truncated".into(),
            json!({ "found": found, "limit": limit }),
        );
    }

    // Recommendations are derived from the same conditions as the warnings so
    // that warnings which don't change `status` (e.g. low edge density on an
    // otherwise healthy index) still surface actionable guidance.
    let mut recommendations: Vec<String> = Vec::new();
    if partial_files > 0 || error_files > 0 {
        recommendations.push(
            "Run verify_index to inspect parse/integrity findings, then reindex with force=true if files still fail."
                .into(),
        );
    }
    if total_symbols > 0 && total_edges == 0 {
        recommendations.push(
            "Symbols were indexed but zero edges were linked; reindex with force=true and check language plugin support for the indexed files."
                .into(),
        );
    } else if total_symbols > 50
        && total_edges > 0
        && total_edges < (total_symbols as f64 * 0.1) as i64
    {
        recommendations.push(
            "Edge density is low; reindex with force=true and verify the language plugins emit import/call edges for these files."
                .into(),
        );
    }
    if truncation.is_some() {
        recommendations.push(
            "Increase security.max_files in config, then run reindex to include the omitted files."
                .into(),
        );
    }
    if !recommendations.is_empty() {
        out.insert("recommendations".into(), json!(recommendations));
    }

    let project_root = ctx.project_root.display().to_string();
    out.insert("projectRoot".into(), json!(project_root));
    if status == "empty" {
        out.insert(
            "next_steps".into(),
            json!(format!(
                "Session root {project_root} holds 0 indexed files. Run reindex to index it, or list_projects + call_project_tool when the code lives in another registered project."
            )),
        );
    }
    out.insert(
        "schemaVersion".into(),
        json!(store.schema_version().unwrap_or(0)),
    );
    out.insert(
        "config".into(),
        json!({
            "dbPath": database_path(store)
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            "includePatterns": [],
            "excludePatterns": [],
        }),
    );
    out.insert("warnings".into(), json!(warnings));
    Ok(Value::Object(out))
}

impl Tool for GetIndexHealthTool {
    fn name(&self) -> &'static str {
        "get_index_health"
    }
    fn description(&self) -> &'static str {
        schemas::get_index_health_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_index_health_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_index_health_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_index_health(ctx, args)
    }
}

// ── reindex ────────────────────────────────────────────────────────────────

pub struct ReindexTool;

fn call_reindex(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let path = optional_str(args, "path")?;
    let force = optional_bool(args, "force")?.unwrap_or(false);
    let postprocess = optional_enum(args, "postprocess", &["full", "minimal", "none"])?
        .unwrap_or_else(|| "full".to_string());
    if let Some(p) = &path {
        check_max_len(p, "path", 512)?;
        return Err(TraceError::Unsupported(format!(
            "reindex path=\"{p}\" (single-subdirectory reindex) is not ported yet; omit `path` to reindex the project root, or use register_edit for one changed file"
        )));
    }
    if postprocess == "none" {
        return Err(TraceError::Unsupported(
            "reindex postprocess=\"none\" (skip edge resolution) is not ported yet; use \"full\" (default) or \"minimal\", or omit `postprocess`"
                .into(),
        ));
    }
    let db_path = database_path(&ctx.store).ok_or_else(|| {
        TraceError::Unsupported("reindex requires a file-backed SQLite database".into())
    })?;
    let options = IndexOptions::new(&ctx.project_root, db_path).force(force);
    let report = index_repository(&options);
    ctx.store.invalidate_pagerank_cache();
    let report = report?;
    let mut out = Map::new();
    out.insert("status".into(), json!("completed"));
    out.insert("totalFiles".into(), json!(report.files_scanned));
    out.insert("indexed".into(), json!(report.files_indexed));
    out.insert(
        "skipped".into(),
        json!(report.files_skipped + report.files_unsupported),
    );
    out.insert("errors".into(), json!(report.files_failed));
    out.insert("durationMs".into(), json!(report.duration_ms));
    out.insert("postprocess".into(), json!(postprocess));
    if report.files_failed > 0 {
        out.insert(
            "recommendations".into(),
            json!([
                format!(
                    "{} file(s) failed to parse; run verify_index to inspect the index and check language plugin support before retrying with force=true.",
                    report.files_failed
                )
            ]),
        );
    }
    Ok(Value::Object(out))
}

impl Tool for ReindexTool {
    fn name(&self) -> &'static str {
        "reindex"
    }
    fn description(&self) -> &'static str {
        schemas::reindex_description()
    }
    fn input_schema(&self) -> Value {
        schemas::reindex_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::reindex_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_reindex(ctx, args)
    }
}

// ── embed_repo (deferred: AI pipeline not ported) ──────────────────────────

pub struct EmbedRepoTool;

impl Tool for EmbedRepoTool {
    fn name(&self) -> &'static str {
        "embed_repo"
    }
    fn description(&self) -> &'static str {
        schemas::embed_repo_description()
    }
    fn input_schema(&self) -> Value {
        schemas::embed_repo_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::embed_repo_annotations())
    }
    fn call(&self, _ctx: &ToolContext, _args: &Value) -> Result<Value> {
        Err(TraceError::Unsupported(
            "embed_repo is not ported yet: the Rust rewrite has no AI/embedding pipeline or vector store (work package: trace-ai). Search and get_outline run on FTS/BM25 without embeddings."
                .into(),
        ))
    }
}

// ── verify_index ───────────────────────────────────────────────────────────

pub struct VerifyIndexTool;

fn push_check(
    checks: &mut Vec<Value>,
    name: &str,
    status: &str,
    detail: impl Into<String>,
    count: Option<i64>,
    suggested_repair: Option<&str>,
) {
    let mut map = Map::new();
    map.insert("name".into(), json!(name));
    map.insert("status".into(), json!(status));
    map.insert("detail".into(), json!(detail.into()));
    if let Some(c) = count {
        map.insert("count".into(), json!(c));
    }
    if let Some(r) = suggested_repair {
        map.insert("suggested_repair".into(), json!(r));
        if status != "ok" {
            let repair = match r {
                "reindex --force" => json!({ "tool": "reindex", "args": { "force": true } }),
                "drop-orphans" | "drop-vec" | "rebuild-fts" => {
                    json!({ "tool": "repair_index", "args": { "mode": r } })
                }
                other => json!({ "tool": "reindex", "args": {}, "note": other }),
            };
            map.insert("repair".into(), repair);
            if r == "drop-orphans" {
                map.insert(
                    "repair_note".into(),
                    json!(
                        "drop-orphans only deletes embedding rows that reference deleted symbols; for general foreign-key violations, run reindex with force=true."
                    ),
                );
            }
        }
    }
    checks.push(Value::Object(map));
}

fn call_verify_index(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let _ = require_object(args)?;
    let conn = ctx.store.connection();
    let mut checks: Vec<Value> = Vec::new();

    // 1. sqlite integrity_check
    match conn.prepare("PRAGMA integrity_check") {
        Ok(mut stmt) => {
            let rows: std::result::Result<Vec<String>, _> = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map(|mapped| mapped.filter_map(|r| r.ok()).collect());
            match rows {
                Ok(list) if list.len() == 1 && list[0] == "ok" => push_check(
                    &mut checks,
                    "sqlite_integrity",
                    "ok",
                    "PRAGMA integrity_check: ok",
                    None,
                    None,
                ),
                Ok(list) => {
                    let shown = list.iter().take(3).cloned().collect::<Vec<_>>().join("; ");
                    let suffix = if list.len() > 3 { "; …" } else { "" };
                    push_check(
                        &mut checks,
                        "sqlite_integrity",
                        "error",
                        format!(
                            "PRAGMA integrity_check returned {} issues: {shown}{suffix}",
                            list.len()
                        ),
                        Some(list.len() as i64),
                        Some("reindex --force"),
                    );
                }
                Err(err) => push_check(
                    &mut checks,
                    "sqlite_integrity",
                    "error",
                    format!("PRAGMA integrity_check failed: {err}"),
                    None,
                    Some("reindex --force"),
                ),
            }
        }
        Err(err) => push_check(
            &mut checks,
            "sqlite_integrity",
            "error",
            format!("PRAGMA integrity_check failed: {err}"),
            None,
            Some("reindex --force"),
        ),
    }

    // 2. foreign_key_check
    match conn.prepare("PRAGMA foreign_key_check") {
        Ok(mut stmt) => {
            let mapped = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0).unwrap_or_default(),
                    row.get::<_, i64>(1).unwrap_or(0),
                    row.get::<_, String>(2).unwrap_or_default(),
                ))
            });
            match mapped {
                Ok(rows) => {
                    let mut violations: Vec<(String, i64, String)> =
                        rows.filter_map(|r| r.ok()).collect();
                    violations.sort();
                    if violations.is_empty() {
                        push_check(
                            &mut checks,
                            "foreign_keys",
                            "ok",
                            "No foreign-key violations",
                            None,
                            None,
                        );
                    } else {
                        let shown = violations
                            .iter()
                            .take(3)
                            .map(|(table, rowid, parent)| format!("{table}#{rowid} → {parent}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        let suffix = if violations.len() > 3 { ", …" } else { "" };
                        push_check(
                            &mut checks,
                            "foreign_keys",
                            "error",
                            format!(
                                "{} foreign-key violation(s): {shown}{suffix}",
                                violations.len()
                            ),
                            Some(violations.len() as i64),
                            Some("drop-orphans"),
                        );
                    }
                }
                Err(err) => push_check(
                    &mut checks,
                    "foreign_keys",
                    "warn",
                    format!("foreign_key_check probe failed: {err}"),
                    None,
                    None,
                ),
            }
        }
        Err(err) => push_check(
            &mut checks,
            "foreign_keys",
            "warn",
            format!("foreign_key_check probe failed: {err}"),
            None,
            None,
        ),
    }

    // 3. required tables
    let required = [
        "files",
        "symbols",
        "nodes",
        "edges",
        "edge_types",
        "symbols_fts",
        "symbols_name_tri",
    ];
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|t| !table_exists(conn, t))
        .collect();
    if missing.is_empty() {
        push_check(
            &mut checks,
            "required_tables",
            "ok",
            format!("All {} required tables present", required.len()),
            None,
            None,
        );
    } else {
        push_check(
            &mut checks,
            "required_tables",
            "error",
            format!("Missing tables: {}", missing.join(", ")),
            Some(missing.len() as i64),
            Some("reindex --force"),
        );
    }

    // 4. FTS5 integrity probes
    for (table, check_name) in [
        ("symbols_fts", "fts_integrity"),
        ("symbols_name_tri", "trigram_fts_integrity"),
    ] {
        if table_exists(conn, table) {
            let sql = format!("INSERT INTO {table}({table}) VALUES ('integrity-check')");
            match conn.execute_batch(&sql) {
                Ok(()) => push_check(
                    &mut checks,
                    check_name,
                    "ok",
                    format!("{table} integrity-check passed"),
                    None,
                    None,
                ),
                Err(err) => push_check(
                    &mut checks,
                    check_name,
                    "warn",
                    format!("{table} integrity-check failed: {err}"),
                    None,
                    Some("rebuild-fts"),
                ),
            }
        }
    }

    // 5. embedding dimension consistency
    if table_exists(conn, "symbol_embeddings") && table_exists(conn, "embedding_meta") {
        let expected_dim: Option<i64> = conn
            .query_row(
                "SELECT value FROM embedding_meta WHERE key = 'dim'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|d| *d > 0);
        let total = table_row_count(conn, "symbol_embeddings");
        if total == 0 {
            push_check(
                &mut checks,
                "embedding_dim",
                "ok",
                "No embeddings yet",
                None,
                None,
            );
        } else if let Some(dim) = expected_dim {
            let expected_bytes = dim * 4;
            let wrong: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM symbol_embeddings WHERE LENGTH(embedding) != ?1",
                    [expected_bytes],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if wrong == 0 {
                push_check(
                    &mut checks,
                    "embedding_dim",
                    "ok",
                    format!("{total} embeddings × {dim}d match"),
                    None,
                    None,
                );
            } else {
                push_check(
                    &mut checks,
                    "embedding_dim",
                    "error",
                    format!(
                        "{wrong} of {total} embeddings have a wrong byte length (expected {expected_bytes} for {dim}d)"
                    ),
                    Some(wrong),
                    Some("drop-vec"),
                );
            }
        } else {
            let mut stmt = conn
                .prepare("SELECT DISTINCT LENGTH(embedding) AS len FROM symbol_embeddings LIMIT 2")
                .map_err(TraceError::db)?;
            let lengths: Vec<i64> = stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .map_err(TraceError::db)?
                .filter_map(|r| r.ok())
                .collect();
            if lengths.len() == 1 && lengths[0] > 0 && lengths[0] % 4 == 0 {
                let inferred = lengths[0] / 4;
                let write = conn.execute(
                    "INSERT OR REPLACE INTO embedding_meta (key, value) VALUES ('dim', ?1)",
                    [inferred.to_string()],
                );
                match write {
                    Ok(_) => push_check(
                        &mut checks,
                        "embedding_dim",
                        "ok",
                        format!(
                            "Inferred dim={inferred} from {total} uniform-length rows; embedding_meta backfilled"
                        ),
                        Some(total),
                        None,
                    ),
                    Err(err) => push_check(
                        &mut checks,
                        "embedding_dim",
                        "warn",
                        format!(
                            "{total} embeddings, dim={inferred} could be inferred but embedding_meta write failed: {err}"
                        ),
                        Some(total),
                        Some("drop-vec"),
                    ),
                }
            } else {
                push_check(
                    &mut checks,
                    "embedding_dim",
                    "warn",
                    format!(
                        "{total} embeddings have {} distinct byte lengths and no embedding_meta.dim — cannot infer dimension safely",
                        lengths.len()
                    ),
                    Some(total),
                    Some("drop-vec"),
                );
            }
        }
    }

    // 6. orphan embeddings
    if table_exists(conn, "symbol_embeddings") && table_exists(conn, "symbols") {
        let orphans: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM symbol_embeddings e LEFT JOIN symbols s ON s.id = e.symbol_id WHERE s.id IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let vec_orphans: i64 = if table_exists(conn, "vec_symbol_embeddings") {
            conn.query_row(
                "SELECT COUNT(*) FROM vec_symbol_embeddings WHERE symbol_id NOT IN (SELECT id FROM symbols)",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0)
        } else {
            0
        };
        let total = orphans + vec_orphans;
        if total == 0 {
            push_check(
                &mut checks,
                "orphan_embeddings",
                "ok",
                "No orphan embeddings",
                None,
                None,
            );
        } else {
            let mut parts = vec![format!(
                "{orphans} embedding row(s) reference deleted symbols"
            )];
            if vec_orphans > 0 {
                parts.push(format!("{vec_orphans} vec0 orphan(s) eat ANN top-k"));
            }
            push_check(
                &mut checks,
                "orphan_embeddings",
                "warn",
                parts.join("; "),
                Some(total),
                Some("drop-orphans"),
            );
        }
    }

    // 7. missing on disk
    if table_exists(conn, "files") {
        let paths: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT path FROM files WHERE path NOT GLOB '__external__/*' AND path != '__external__' ORDER BY path",
                )
                .map_err(TraceError::db)?;
            let paths: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(TraceError::db)?
                .filter_map(|r| r.ok())
                .collect();
            paths
        };
        let mut missing = Vec::new();
        for rel in &paths {
            if rel.starts_with("__external__/") || rel == "__external__" {
                continue;
            }
            let resolved = if Path::new(rel).is_absolute() {
                std::path::PathBuf::from(rel)
            } else {
                ctx.project_root.join(rel)
            };
            if !resolved.exists() {
                missing.push(rel.clone());
            }
        }
        if missing.is_empty() {
            push_check(
                &mut checks,
                "missing_on_disk",
                "ok",
                format!("All {} indexed files exist on disk", paths.len()),
                None,
                None,
            );
        } else {
            let shown = missing
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if missing.len() > 3 { "; …" } else { "" };
            push_check(
                &mut checks,
                "missing_on_disk",
                "warn",
                format!(
                    "{} indexed file(s) missing on disk: {shown}{suffix}",
                    missing.len()
                ),
                Some(missing.len() as i64),
                Some("reindex --force"),
            );
        }
    }

    // 8. index truncation
    if table_exists(conn, "repo_metadata") {
        let get = |key: &str| -> Option<String> {
            conn.query_row(
                "SELECT value FROM repo_metadata WHERE key = ?1",
                [key],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
        };
        let flag = get("index_truncated");
        let found_raw = get("index_truncated_found");
        let limit_raw = get("index_truncated_limit");
        let found = found_raw.as_deref().and_then(|v| v.parse::<i64>().ok());
        let limit = limit_raw.as_deref().and_then(|v| v.parse::<i64>().ok());
        let pair_proven = matches!((found, limit), (Some(f), Some(l)) if l > 0 && f > l);
        if flag.as_deref() == Some("1") || pair_proven {
            push_check(
                &mut checks,
                "index_truncation",
                "warn",
                format!(
                    "Index is truncated by security.max_files: {} file(s) found on disk, capped at {}",
                    found_raw.unwrap_or_else(|| "unknown".into()),
                    limit_raw.unwrap_or_else(|| "unknown".into())
                ),
                found,
                Some("increase security.max_files in config and run reindex"),
            );
            if let (Some(limit), Some(Value::Object(map))) = (limit, checks.last_mut()) {
                map.insert("limit".into(), json!(limit));
            }
        } else {
            push_check(
                &mut checks,
                "index_truncation",
                "ok",
                "Index is complete (not truncated by security.max_files)",
                None,
                None,
            );
        }
    }

    let has_error = checks.iter().any(|c| c["status"] == "error");
    let has_warn = checks.iter().any(|c| c["status"] == "warn");
    let status = if has_error {
        "error"
    } else if has_warn {
        "warn"
    } else {
        "ok"
    };
    let mut out = Map::new();
    out.insert("ok".into(), json!(status == "ok"));
    out.insert("status".into(), json!(status));
    if status != "ok" {
        let ok_count = checks.iter().filter(|c| c["status"] == "ok").count();
        let warn_count = checks.iter().filter(|c| c["status"] == "warn").count();
        let error_count = checks.iter().filter(|c| c["status"] == "error").count();
        out.insert(
            "summary".into(),
            json!({ "ok": ok_count, "warn": warn_count, "error": error_count }),
        );
        let mut recommendations: Vec<String> = Vec::new();
        for c in &checks {
            if c["status"] == "ok" {
                continue;
            }
            if let Some(repair) = c.get("repair") {
                let tool = repair["tool"].as_str().unwrap_or("");
                let args = repair.get("args").cloned().unwrap_or(json!({}));
                let mut msg = format!(
                    "{} check `{}`: call `{}` with {}",
                    c["status"].as_str().unwrap_or(""),
                    c["name"].as_str().unwrap_or(""),
                    tool,
                    args
                );
                if let Some(note) = repair.get("note").and_then(Value::as_str) {
                    msg.push_str(&format!(" ({note})"));
                }
                if c.get("suggested_repair").and_then(Value::as_str) == Some("drop-orphans") {
                    msg.push_str(
                        " — note: drop-orphans only prunes embedding rows; general FK violations need reindex with force=true",
                    );
                }
                msg.push('.');
                recommendations.push(msg);
            }
        }
        if !recommendations.is_empty() {
            out.insert("recommendations".into(), json!(recommendations));
        }
    }
    let mut notes: Vec<String> = Vec::new();
    if !table_exists(conn, "symbol_embeddings") {
        notes.push(
            "symbol_embeddings/embedding_meta tables are absent — embedding_dim and orphan_embeddings checks were skipped (FTS/BM25 search is unaffected).".into(),
        );
    }
    if !notes.is_empty() {
        out.insert("_notes".into(), json!(notes));
    }
    out.insert("checks".into(), json!(checks));
    Ok(Value::Object(out))
}

impl Tool for VerifyIndexTool {
    fn name(&self) -> &'static str {
        "verify_index"
    }
    fn description(&self) -> &'static str {
        schemas::verify_index_description()
    }
    fn input_schema(&self) -> Value {
        schemas::verify_index_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::verify_index_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_verify_index(ctx, args)
    }
}

// ── repair_index ───────────────────────────────────────────────────────────

pub struct RepairIndexTool;

const SYMBOLS_FTS_DDL: &str = "CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(name, fqn, signature, summary, content=symbols, content_rowid=id);
CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name, fqn, signature, summary) VALUES (new.id, new.name, new.fqn, new.signature, new.summary);
END;
CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary) VALUES ('delete', old.id, old.name, old.fqn, old.signature, old.summary);
END;
CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary) VALUES ('delete', old.id, old.name, old.fqn, old.signature, old.summary);
    INSERT INTO symbols_fts(rowid, name, fqn, signature, summary) VALUES (new.id, new.name, new.fqn, new.signature, new.summary);
END;";

const SYMBOLS_TRI_DDL: &str = "CREATE VIRTUAL TABLE IF NOT EXISTS symbols_name_tri USING fts5(name, content=symbols, content_rowid=id, tokenize='trigram');
CREATE TRIGGER IF NOT EXISTS symbols_tri_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_name_tri(rowid, name) VALUES (new.id, new.name);
END;
CREATE TRIGGER IF NOT EXISTS symbols_tri_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_name_tri(symbols_name_tri, rowid, name) VALUES ('delete', old.id, old.name);
END;
CREATE TRIGGER IF NOT EXISTS symbols_tri_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_name_tri(symbols_name_tri, rowid, name) VALUES ('delete', old.id, old.name);
    INSERT INTO symbols_name_tri(rowid, name) VALUES (new.id, new.name);
END;";

fn call_repair_index(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let mode = required_enum(args, "mode", &["drop-orphans", "drop-vec", "rebuild-fts"])?;
    let conn = ctx.store.connection();
    match mode.as_str() {
        "drop-orphans" => {
            if !table_exists(conn, "symbol_embeddings") {
                return Ok(json!({
                    "mode": "drop-orphans",
                    "ok": true,
                    "detail": "No symbol_embeddings table — nothing to drop (FTS/BM25 search is unaffected)",
                    "affected": 0,
                }));
            }
            let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
            let affected = tx
                .execute(
                    "DELETE FROM symbol_embeddings WHERE symbol_id NOT IN (SELECT id FROM symbols)",
                    [],
                )
                .map_err(TraceError::db)?;
            let mut vec_pruned = 0usize;
            if table_exists(&tx, "vec_symbol_embeddings") {
                if let Ok(n) = tx.execute(
                    "DELETE FROM vec_symbol_embeddings WHERE symbol_id NOT IN (SELECT id FROM symbols)",
                    [],
                ) {
                    vec_pruned = n;
                }
            }
            tx.commit().map_err(TraceError::db)?;
            let detail = if vec_pruned > 0 {
                format!("Deleted {affected} orphan embedding row(s) + {vec_pruned} vec0 orphan(s)")
            } else {
                format!("Deleted {affected} orphan embedding row(s)")
            };
            Ok(json!({
                "mode": "drop-orphans",
                "ok": true,
                "detail": detail,
                "affected": affected + vec_pruned,
            }))
        }
        "drop-vec" => {
            let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
            let had_store = table_exists(&tx, "symbol_embeddings");
            let mut affected = 0i64;
            if had_store {
                affected = table_row_count(&tx, "symbol_embeddings");
                tx.execute_batch("DROP TABLE symbol_embeddings")
                    .map_err(TraceError::db)?;
            }
            if table_exists(&tx, "embedding_meta") {
                tx.execute_batch("DROP TABLE embedding_meta")
                    .map_err(TraceError::db)?;
            }
            tx.commit().map_err(TraceError::db)?;
            let detail = if had_store {
                format!(
                    "Dropped vector store ({affected} embeddings discarded). Semantic embeddings are unavailable in this build; search/get_outline continue on FTS/BM25."
                )
            } else {
                "No vector store tables present — nothing to drop (FTS/BM25 search is unaffected)."
                    .to_string()
            };
            Ok(json!({
                "mode": "drop-vec",
                "ok": true,
                "detail": detail,
                "affected": affected,
            }))
        }
        "rebuild-fts" => {
            if !table_exists(conn, "symbols") {
                return Ok(json!({
                    "mode": "rebuild-fts",
                    "ok": false,
                    "detail": "symbols table missing — nothing to rebuild from",
                    "affected": 0,
                }));
            }
            let tx = conn.unchecked_transaction().map_err(TraceError::db)?;
            if table_exists(&tx, "symbols_fts") {
                tx.execute_batch("DROP TABLE symbols_fts")
                    .map_err(TraceError::db)?;
            }
            tx.execute_batch(SYMBOLS_FTS_DDL).map_err(TraceError::db)?;
            let affected = tx
                .execute(
                    "INSERT INTO symbols_fts (rowid, name, fqn, signature, summary) SELECT id, name, fqn, signature, summary FROM symbols",
                    [],
                )
                .map_err(TraceError::db)?;
            if table_exists(&tx, "symbols_name_tri") {
                tx.execute_batch("DROP TABLE symbols_name_tri")
                    .map_err(TraceError::db)?;
            }
            tx.execute_batch(SYMBOLS_TRI_DDL).map_err(TraceError::db)?;
            tx.execute_batch("INSERT INTO symbols_name_tri(symbols_name_tri) VALUES('rebuild')")
                .map_err(TraceError::db)?;
            tx.commit().map_err(TraceError::db)?;
            Ok(json!({
                "mode": "rebuild-fts",
                "ok": true,
                "detail": format!("Rebuilt symbols_fts + symbols_name_tri ({affected} rows reloaded)"),
                "affected": affected,
            }))
        }
        _ => unreachable!(),
    }
}

impl Tool for RepairIndexTool {
    fn name(&self) -> &'static str {
        "repair_index"
    }
    fn description(&self) -> &'static str {
        schemas::repair_index_description()
    }
    fn input_schema(&self) -> Value {
        schemas::repair_index_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::repair_index_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_repair_index(ctx, args)
    }
}

// ── register_edit ──────────────────────────────────────────────────────────

pub struct RegisterEditTool;

fn call_register_edit(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let file_path = require_str(args, "file_path")?;
    check_max_len(file_path, "file_path", 512)?;
    if resolve_contained(&ctx.project_root, file_path).is_none() {
        return Err(TraceError::InvalidInput(format!(
            "path escapes project root: {file_path}. Pass a path relative to {}",
            ctx.project_root.display()
        )));
    }
    let db_path = database_path(&ctx.store).ok_or_else(|| {
        TraceError::Unsupported("register_edit requires a file-backed SQLite database".into())
    })?;
    let options = IndexOptions::new(&ctx.project_root, db_path).force(false);
    let report = index_repository(&options);
    ctx.store.invalidate_pagerank_cache();
    let report = report?;
    let mut out = Map::new();
    out.insert("status".into(), json!("reindexed"));
    out.insert("file".into(), json!(file_path));
    out.insert("totalFiles".into(), json!(report.files_scanned));
    out.insert("indexed".into(), json!(report.files_indexed));
    out.insert(
        "skipped".into(),
        json!(report.files_skipped + report.files_unsupported),
    );
    out.insert("errors".into(), json!(report.files_failed));
    out.insert("durationMs".into(), json!(report.duration_ms));
    out.insert("postprocess".into(), json!("minimal"));
    if report.files_failed > 0 || report.files_indexed == 0 {
        let hint = if report.files_failed > 0 {
            format!(
                "{} file(s) failed to parse — run verify_index to inspect the index and confirm the file extension is supported.",
                report.files_failed
            )
        } else {
            format!(
                "No files were indexed (0 parsed) — confirm {file_path} is a regular file inside {} with a supported language extension, or run reindex for a full refresh.",
                ctx.project_root.display()
            )
        };
        out.insert("hint".into(), json!(hint));
    }
    Ok(Value::Object(out))
}

impl Tool for RegisterEditTool {
    fn name(&self) -> &'static str {
        "register_edit"
    }
    fn description(&self) -> &'static str {
        schemas::register_edit_description()
    }
    fn input_schema(&self) -> Value {
        schemas::register_edit_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::register_edit_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_register_edit(ctx, args)
    }
}

// ── get_project_map ────────────────────────────────────────────────────────

pub struct GetProjectMapTool;

fn artifact_diagnostics(store: &Store, frameworks: &[String]) -> Option<Vec<String>> {
    if !frameworks.is_empty() {
        return None;
    }
    let conn = store.connection();
    let mut counts = Vec::new();
    for (table, label) in [
        ("routes", "routes"),
        ("components", "components"),
        ("migrations", "migrations"),
        ("orm_models", "orm_models"),
    ] {
        if table_exists(conn, table) {
            let n = table_row_count(conn, table);
            if n > 0 {
                counts.push(format!("{n} {label}"));
            }
        }
    }
    if counts.is_empty() {
        return None;
    }
    Some(vec![format!(
        "Indexed artifacts found ({}), but no frameworks were detected. Manifest files (package.json, composer.json, etc.) may be missing or located in unindexed directories.",
        counts.join(", ")
    )])
}

fn detected_versions_json(info: &super::project_info::ProjectInfo) -> Option<Vec<Value>> {
    if info.detected_versions.is_empty() {
        return None;
    }
    Some(
        info.detected_versions
            .iter()
            .map(|v| json!({ "runtime": v.runtime, "version": v.version, "source": v.source }))
            .collect(),
    )
}

fn call_get_project_map(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let summary_only = optional_bool(args, "summary_only")?.unwrap_or(false);
    let store = &ctx.store;
    let conn = store.connection();
    let stats = index_stats(store)?;
    let info = build_project_info(&ctx.project_root);
    let frameworks = info.frameworks.clone();

    let truncation = read_index_truncation(conn);
    let mut diagnostics = artifact_diagnostics(store, &frameworks).unwrap_or_default();
    if let Some((found, limit)) = truncation {
        diagnostics.push(format!(
            "File count exceeds security.max_files limit ({found} found, capped at {limit}). The index is partial; some subtrees/files are omitted. Increase security.max_files in config to index more."
        ));
    }
    let diagnostics = if diagnostics.is_empty() {
        None
    } else {
        Some(diagnostics)
    };

    if summary_only {
        let mut stmt = conn
            .prepare("SELECT language FROM files WHERE language IS NOT NULL GROUP BY language ORDER BY COUNT(*) DESC, language ASC")
            .map_err(TraceError::db)?;
        let languages: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(TraceError::db)?
            .filter_map(|r| r.ok())
            .collect();
        let mut out = Map::new();
        out.insert("frameworks".into(), json!(frameworks));
        out.insert("fileCount".into(), json!(stats["totalFiles"]));
        out.insert("symbolCount".into(), json!(stats["totalSymbols"]));
        out.insert("languages".into(), json!(languages));
        if let Some(versions) = detected_versions_json(&info) {
            out.insert("detectedVersions".into(), json!(versions));
        }
        if let Some(d) = diagnostics {
            out.insert("diagnostics".into(), json!(d));
        }
        if let Some((found, limit)) = truncation {
            out.insert(
                "truncated".into(),
                json!({ "found": found, "limit": limit }),
            );
        }
        return Ok(Value::Object(out));
    }

    let mut stmt = conn
        .prepare("SELECT language, COUNT(*) as count FROM files WHERE language IS NOT NULL GROUP BY language ORDER BY count DESC, language ASC")
        .map_err(TraceError::db)?;
    let languages: Vec<Value> = stmt
        .query_map([], |row| {
            Ok(json!({
                "language": row.get::<_, String>(0)?,
                "count": row.get::<_, i64>(1)?,
            }))
        })
        .map_err(TraceError::db)?
        .filter_map(|r| r.ok())
        .collect();

    let mut out = Map::new();
    out.insert("frameworks".into(), json!(frameworks));
    out.insert("stats".into(), stats);
    out.insert("languages".into(), json!(languages));
    if let Some(versions) = detected_versions_json(&info) {
        out.insert("detectedVersions".into(), json!(versions));
    }
    if !info.dependencies.is_empty() {
        let mut by_ecosystem: Map<String, Value> = Map::new();
        for dep in &info.dependencies {
            let entry = by_ecosystem
                .entry(dep.ecosystem.clone())
                .or_insert_with(|| json!(0));
            if let Some(n) = entry.as_i64() {
                *entry = json!(n + 1);
            }
        }
        let dev = info.dependencies.iter().filter(|d| d.dev).count();
        out.insert(
            "dependencySummary".into(),
            json!({
                "total": info.dependencies.len(),
                "dev": dev,
                "byEcosystem": by_ecosystem,
            }),
        );
    }
    if let Some(d) = diagnostics {
        out.insert("diagnostics".into(), json!(d));
    }
    if let Some((found, limit)) = truncation {
        out.insert(
            "truncated".into(),
            json!({ "found": found, "limit": limit }),
        );
    }
    Ok(Value::Object(out))
}

impl Tool for GetProjectMapTool {
    fn name(&self) -> &'static str {
        "get_project_map"
    }
    fn description(&self) -> &'static str {
        schemas::get_project_map_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_project_map_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_project_map_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_project_map(ctx, args)
    }
}

// ── get_minimal_context ────────────────────────────────────────────────────

pub struct GetMinimalContextTool;

fn infer_task(query: Option<&str>) -> Option<&'static str> {
    let text = query?;
    let patterns: [(&'static str, &str); 4] = [
        ("review", r"(?i)\b(review|pr|pull request|approve|merge)\b"),
        (
            "refactor",
            r"(?i)\b(refactor|rename|extract|move|cleanup|deduplicate)\b",
        ),
        (
            "debug",
            r"(?i)\b(bug|fix|broken|error|crash|fail|regression|investigate)\b",
        ),
        (
            "add_feature",
            r"(?i)\b(add|implement|create|new feature|wire up|introduce)\b",
        ),
    ];
    for (task, pattern) in patterns {
        if let Ok(re) = Regex::new(pattern) {
            if re.is_match(text) {
                return Some(task);
            }
        }
    }
    None
}

fn infer_module_from_task(task: &str) -> Option<&'static str> {
    let patterns: [(&str, &str); 11] = [
        (r"(?i)\blsp( enrichment| bridge| client)?\b", "src/lsp/"),
        (r"(?i)\bindex(er|ing)?\b", "src/indexer/"),
        (r"(?i)\bplugin(s| api| registry)?\b", "src/plugin-api/"),
        (r"(?i)\bdecision(s| store)?\b", "src/memory/"),
        (r"(?i)\bmemory\b", "src/memory/"),
        (r"(?i)\bcli\b", "src/cli/"),
        (r"(?i)\bdaemon\b", "src/daemon/"),
        (r"(?i)\bconfig(uration)?\b", "src/config.ts"),
        (r"(?i)\b(search|fts|bm25)\b", "src/search/"),
        (r"(?i)\bembed(ding)?s?\b", "src/embeddings/"),
        (r"(?i)\bgit( churn| analysis)?\b", "src/tools/git/"),
    ];
    for (pattern, module) in patterns {
        if let Ok(re) = Regex::new(pattern) {
            if re.is_match(task) {
                return Some(module);
            }
        }
    }
    None
}

fn suggestions_for_task(task: &str) -> Vec<Value> {
    match task {
        "review" => vec![
            json!({ "tool": "compare_branches", "hint": "Symbol-level diff for the current branch vs main" }),
            json!({ "tool": "get_changed_symbols", "hint": "List of changed functions/classes/methods since the merge-base" }),
            json!({ "tool": "check_quality_gates", "args": { "scope": "changed" }, "hint": "CI-grade quality check on just the changed surface" }),
            json!({ "tool": "scan_code_smells", "args": { "priority_threshold": "medium" }, "hint": "Sweep for hardcoded values, empty functions, debug artifacts and TODOs before requesting review" }),
        ],
        "refactor" => vec![
            json!({ "tool": "get_complexity_report", "hint": "High cyclomatic / nesting / parameter-count symbols worth simplifying first" }),
            json!({ "tool": "get_change_impact", "hint": "Reverse dependency report — what breaks if you change X" }),
            json!({ "tool": "get_refactor_candidates", "hint": "High-complexity, multi-caller functions worth extracting" }),
            json!({ "tool": "plan_refactoring", "hint": "Preview rename/move/extract/signature changes before applying" }),
        ],
        "debug" => vec![
            json!({ "tool": "predict_bugs", "hint": "Multi-signal prediction of which files are likely to contain a bug" }),
            json!({ "tool": "get_risk_hotspots", "hint": "Files with both high cyclomatic complexity and high git churn" }),
            json!({ "tool": "taint_analysis", "hint": "Data-flow trace from untrusted sources to dangerous sinks" }),
            json!({ "tool": "get_call_graph", "hint": "Bidirectional view of what reaches the suspect symbol" }),
        ],
        "add_feature" => vec![
            json!({ "tool": "get_task_context", "args": { "task": "<one-line description of the feature>" }, "hint": "One-call execution context (relevant files, symbols, tests) for the planned feature" }),
            json!({ "tool": "check_duplication", "args": { "name": "<planned symbol name>" }, "hint": "Before creating new functions, check no equivalent already exists" }),
            json!({ "tool": "search", "args": { "query": "<feature keyword>", "detail_level": "minimal" }, "hint": "Locate existing symbols near the planned feature area" }),
        ],
        _ => vec![
            json!({ "tool": "get_task_context", "args": { "task": "<paste the user request verbatim>", "focus": "broad" }, "hint": "One-call execution context for an unfamiliar task" }),
            json!({ "tool": "get_outline", "hint": "Read a file by path — signatures only, ~80% cheaper than Read" }),
            json!({ "tool": "search", "args": { "fusion": true, "detail_level": "minimal" }, "hint": "Locate a symbol by name; minimal mode keeps the response under 100 tokens" }),
        ],
    }
}

fn compute_pagerank_top(store: &Store, top_n: usize) -> Vec<(String, f64)> {
    let conn = store.connection();
    let sql = "SELECT CASE WHEN n1.node_type = 'file' THEN n1.ref_id ELSE s1.file_id END AS src, \
               CASE WHEN n2.node_type = 'file' THEN n2.ref_id ELSE s2.file_id END AS tgt \
               FROM edges e \
               JOIN edge_types et ON e.edge_type_id = et.id \
               JOIN nodes n1 ON e.source_node_id = n1.id \
               JOIN nodes n2 ON e.target_node_id = n2.id \
               LEFT JOIN symbols s1 ON n1.node_type = 'symbol' AND n1.ref_id = s1.id \
               LEFT JOIN symbols s2 ON n2.node_type = 'symbol' AND n2.ref_id = s2.id \
               WHERE et.name IN ('esm_imports', 'imports', 'py_imports', 'py_reexports')";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let Ok(mapped) = stmt.query_map([], |row| {
        Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?))
    }) else {
        return Vec::new();
    };
    let mut forward: HashMap<i64, BTreeSet<i64>> = HashMap::new();
    let mut all_ids: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    for row in mapped.flatten() {
        let (Some(src), Some(tgt)) = row else {
            continue;
        };
        if src == tgt {
            continue;
        }
        forward.entry(src).or_default().insert(tgt);
        for id in [src, tgt] {
            if seen.insert(id) {
                all_ids.push(id);
            }
        }
    }
    if all_ids.is_empty() {
        return Vec::new();
    }
    all_ids.sort_unstable();
    // path map
    let mut paths: HashMap<i64, String> = HashMap::new();
    for id in &all_ids {
        if let Ok(path) = conn.query_row("SELECT path FROM files WHERE id = ?1", [id], |r| {
            r.get::<_, String>(0)
        }) {
            paths.insert(*id, path);
        }
    }
    let n = all_ids.len();
    let index: HashMap<i64, usize> = all_ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut scores = vec![1.0 / n as f64; n];
    let mut next = vec![0.0f64; n];
    let damping = 0.85f64;
    for _ in 0..100 {
        let dangling: f64 = all_ids
            .iter()
            .enumerate()
            .filter(|(_i, id)| forward.get(id).map(|s| s.is_empty()).unwrap_or(true))
            .map(|(i, _)| scores[i])
            .sum();
        let base = (1.0 - damping) / n as f64 + damping * dangling / n as f64;
        for v in next.iter_mut() {
            *v = base;
        }
        for (i, id) in all_ids.iter().enumerate() {
            if let Some(neighbors) = forward.get(id) {
                if neighbors.is_empty() {
                    continue;
                }
                let share = damping * scores[i] / neighbors.len() as f64;
                for neighbor in neighbors {
                    if let Some(&j) = index.get(neighbor) {
                        next[j] += share;
                    }
                }
            }
        }
        let diff: f64 = next
            .iter()
            .zip(scores.iter())
            .map(|(a, b)| (a - b).abs())
            .sum();
        std::mem::swap(&mut scores, &mut next);
        if diff < 1e-6 {
            break;
        }
    }
    let mut ranked: Vec<(String, f64)> = all_ids
        .iter()
        .enumerate()
        .filter_map(|(i, id)| {
            let path = paths.get(id)?;
            if path.ends_with(".md")
                || path.ends_with(".mdx")
                || path.ends_with(".markdown")
                || path.starts_with("__external__/")
                || path.contains("/__external__/")
            {
                return None;
            }
            Some((path.clone(), scores[i]))
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.truncate(top_n);
    ranked
}

fn call_get_minimal_context(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let task = optional_str(args, "task")?;
    if let Some(t) = &task {
        check_max_len(t, "task", 500)?;
    }
    let intent = optional_enum(
        args,
        "intent",
        &["understand", "review", "refactor", "debug", "add_feature"],
    )?;

    let info = build_project_info(&ctx.project_root);
    let store = &ctx.store;
    let conn = store.connection();
    let truncated = read_index_truncation(conn);

    let file_count = count_query(conn, "SELECT COUNT(*) FROM files")?;
    let symbol_count = count_query(conn, "SELECT COUNT(*) FROM symbols")?;
    let frameworks: Vec<String> = info.frameworks.iter().take(10).cloned().collect();

    let hotspots: Vec<Value> =
        super::git_tools::compute_hotspot_entries(store, &ctx.project_root, None, 3, 3)
            .unwrap_or_default()
            .into_iter()
            .take(3)
            .map(|h| {
                let score = h["score"].as_f64().unwrap_or(0.0);
                json!({ "file": h["file"], "score": (score * 100.0).round() / 100.0 })
            })
            .collect();

    let top_central: Vec<Value> = compute_pagerank_top(store, 3)
        .into_iter()
        .map(|(file, score)| {
            json!({ "file": file, "pagerank": (score * 10000.0).round() / 10000.0 })
        })
        .collect();

    let mut community_total = 0usize;
    let mut community_top: Vec<Value> = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT label, file_count, cohesion FROM communities ORDER BY file_count DESC, label ASC",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<f64>>(2)?,
            ))
        }) {
            let list: Vec<_> = rows.filter_map(|r| r.ok()).collect();
            community_total = list.len();
            for (label, count, cohesion) in list.into_iter().take(3) {
                community_top.push(json!({
                    "label": label,
                    "fileCount": count.unwrap_or(0),
                    "cohesion": cohesion.unwrap_or(0.0),
                }));
            }
        }
    }
    let communities = if community_total == 0 {
        json!({
            "total": 0,
            "top": [],
            "_hints": [{ "tool": "detect_communities", "why": "Community detection hasn't been run yet — call detect_communities to populate this section." }],
        })
    } else {
        json!({ "total": community_total, "top": community_top })
    };

    let inferred = match &intent {
        Some(i) => Some(i.as_str()),
        None => infer_task(task.as_deref()),
    };
    let task_key = inferred.unwrap_or("understand");
    let mut next_steps = suggestions_for_task(task_key);

    if let Some((found, limit)) = truncated {
        next_steps.push(json!({
            "tool": "get_index_health",
            "hint": format!("Index is partial: capped at {limit} of {found} files on disk. Increase security.max_files in config to index more."),
        }));
    }

    if let Some(raw_task) = task.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let mut task_aware: Vec<Value> = Vec::new();
        if let Some(module_hint) = infer_module_from_task(raw_task) {
            let rel = module_hint.trim_end_matches('/');
            let on_disk = ctx.project_root.join(rel).exists();
            let indexed = conn
                .query_row(
                    "SELECT 1 FROM files WHERE path = ?1 OR path LIKE ?1 || '/%' LIMIT 1",
                    [rel],
                    |_| Ok(()),
                )
                .optional()
                .ok()
                .flatten()
                .is_some();
            if on_disk || indexed {
                task_aware.push(json!({
                    "tool": "get_outline",
                    "args": { "path": module_hint },
                    "hint": format!("Likely-relevant module for \"{raw_task}\" — start here for structure"),
                }));
            }
        }
        task_aware.push(json!({
            "tool": "get_task_context",
            "args": { "task": raw_task },
            "hint": "Full execution context for the supplied task (tests + entry points)",
        }));
        next_steps.retain(|s| s["tool"] != "get_task_context");
        task_aware.extend(next_steps);
        next_steps = task_aware;
    }

    let project_name = info
        .package_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| {
            let root = ctx.project_root.to_string_lossy();
            if root == "/" || root.is_empty() {
                None
            } else {
                ctx.project_root
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
            }
        })
        .unwrap_or_else(|| "<unknown>".to_string());

    let mut project = Map::new();
    project.insert("name".into(), json!(project_name));
    project.insert("fileCount".into(), json!(file_count));
    project.insert("symbolCount".into(), json!(symbol_count));
    project.insert("frameworks".into(), json!(frameworks));
    if let Some((found, limit)) = truncated {
        project.insert(
            "truncated".into(),
            json!({ "found": found, "limit": limit }),
        );
    }

    let mut meta = Map::new();
    if let Some(t) = inferred {
        meta.insert("task".into(), json!(t));
    }
    meta.insert(
        "intent_inferred".into(),
        json!(intent.is_none() && inferred.is_some()),
    );

    Ok(json!({
        "project": project,
        "health": {
            "top_hotspots": hotspots,
            "top_central": top_central,
        },
        "communities": communities,
        "next_steps": next_steps,
        "_meta": meta,
    }))
}

impl Tool for GetMinimalContextTool {
    fn name(&self) -> &'static str {
        "get_minimal_context"
    }
    fn description(&self) -> &'static str {
        schemas::get_minimal_context_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_minimal_context_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_minimal_context_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_minimal_context(ctx, args)
    }
}

// ── get_env_vars ───────────────────────────────────────────────────────────

pub struct GetEnvVarsTool;

#[derive(Debug, Clone)]
struct EnvEntry {
    key: String,
    value_type: &'static str,
    value_format: Option<&'static str>,
    line: usize,
}

fn infer_env_type(value: &str) -> (&'static str, Option<&'static str>) {
    if value.is_empty() {
        return ("empty", None);
    }
    if Regex::new(r"(?i)^(?:true|false|yes|no|on|off|1|0)$")
        .unwrap()
        .is_match(value)
    {
        return ("boolean", None);
    }
    if Regex::new(r"^-?\d+$").unwrap().is_match(value) {
        return ("number", Some("integer"));
    }
    if Regex::new(r"^-?\d+\.\d+$").unwrap().is_match(value) {
        return ("number", Some("float"));
    }
    // Ordered checks mirroring FORMAT_DETECTORS in env-parser.ts.
    let is = |pat: &str| Regex::new(pat).map(|r| r.is_match(value)).unwrap_or(false);
    if is(r"(?i)^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$") {
        return ("string", Some("uuid"));
    }
    if is(r"(?i)^https?://.+")
        || is(
            r"(?i)^(?:redis|amqp|mqtt|ftp|ftps|ssh|wss?|mongodb(?:\+srv)?|postgres(?:ql)?|mysql|sqlite)://.+",
        )
    {
        return ("string", Some("url"));
    }
    if is(r"(?i)^[a-z][a-z0-9+.-]*://.+") {
        return ("string", Some("dsn"));
    }
    if is(r"^[^@\s]+@[^@\s]+\.[^@\s]+$") {
        return ("string", Some("email"));
    }
    if is(r"^v?\d+\.\d+\.\d+(?:-[\w.]+)?(?:\+[\w.]+)?$") {
        return ("string", Some("semver"));
    }
    if is(r"^\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}$") {
        return ("string", Some("ip"));
    }
    if is(r"^[\w.-]+:\d{1,5}$") {
        return ("string", Some("host:port"));
    }
    if is(r"^(?:\S+\s+){4,5}\S+$") && value.contains(['*', '/', ',', '-']) {
        return ("string", Some("cron"));
    }
    if (value.starts_with('{') && value.ends_with('}'))
        || (value.starts_with('[') && value.ends_with(']'))
    {
        return ("string", Some("json"));
    }
    if value.contains(',') && !value.starts_with('{') && !value.starts_with('[') {
        return ("string", Some("csv"));
    }
    if is(r"(?i)^\d+(?:ms|s|m|h|d)$") {
        return ("string", Some("duration"));
    }
    if is(r"(?i)^(?:0x)?[0-9a-f]{8,}$") && !is(r"^\d+$") {
        return ("string", Some("hex"));
    }
    if value.len() >= 16
        && Regex::new(r"^[A-Za-z0-9+/]+=*$").unwrap().is_match(value)
        && value.chars().any(|c| c.is_ascii_uppercase())
        && value.chars().any(|c| c.is_ascii_lowercase())
    {
        return ("string", Some("base64"));
    }
    if is(r"^(?:/[\w.-]+)+/?$")
        || value.starts_with(|c: char| c.is_ascii_uppercase()) && value[1..].starts_with(":\\")
    {
        return ("string", Some("path"));
    }
    ("string", None)
}

fn parse_env_file(content: &str) -> Vec<EnvEntry> {
    let assign = Regex::new(r"^(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*)$").unwrap();
    let mut entries = Vec::new();
    let mut pending_comment: Option<String> = None;
    for (i, raw_line) in content.split('\n').enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            pending_comment = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix('#') {
            let text = rest.trim();
            pending_comment = Some(match pending_comment {
                Some(prev) => format!("{prev} {text}"),
                None => text.to_string(),
            });
            continue;
        }
        let Some(caps) = assign.captures(line) else {
            pending_comment = None;
            continue;
        };
        let key = caps[1].to_string();
        let raw_value = caps[2].trim().to_string();
        let mut effective = raw_value.clone();
        if !raw_value.starts_with('"') && !raw_value.starts_with('\'') {
            if let Some(idx) = raw_value.find(" #") {
                effective = raw_value[..idx].trim().to_string();
            }
        }
        let (value, quoted) = if effective.len() >= 2
            && ((effective.starts_with('"') && effective.ends_with('"'))
                || (effective.starts_with('\'') && effective.ends_with('\'')))
        {
            (effective[1..effective.len() - 1].to_string(), true)
        } else {
            (effective, false)
        };
        let _ = quoted;
        let (value_type, value_format) = infer_env_type(&value);
        entries.push(EnvEntry {
            key,
            value_type,
            value_format,
            line: i + 1,
        });
        pending_comment = None;
    }
    entries
}

fn format_type_hint(entry: &EnvEntry) -> String {
    match (entry.value_type, entry.value_format) {
        ("empty", _) => "<empty>".to_string(),
        (t, Some(f)) => format!("<{t}:{f}>"),
        (t, None) => format!("<{t}>"),
    }
}

fn redact_env_file(content: &str) -> String {
    let entries = parse_env_file(content);
    let lines: Vec<&str> = content.split('\n').collect();
    let entry_by_line: HashMap<usize, &EnvEntry> = entries.iter().map(|e| (e.line, e)).collect();
    enum Blob {
        Pem,
        Quote(char),
    }
    let mut blob: Option<Blob> = None;
    let begin_re = Regex::new(r"-----BEGIN [^-]+-----").unwrap();
    let end_re = Regex::new(r"-----END [^-]+-----").unwrap();
    let mut out: Vec<String> = Vec::new();
    for (i, raw_line) in lines.iter().enumerate() {
        if let Some(current) = &blob {
            out.push("# <redacted>".to_string());
            match current {
                Blob::Pem if end_re.is_match(raw_line) => blob = None,
                Blob::Quote(q) if raw_line.contains(*q) => blob = None,
                _ => {}
            }
            continue;
        }
        if let Some(entry) = entry_by_line.get(&(i + 1)) {
            out.push(format!("{}={}", entry.key, format_type_hint(entry)));
            // detect blob open
            if let Some(eq) = raw_line.find('=') {
                let value_part = &raw_line[eq + 1..];
                if begin_re.is_match(value_part) && !end_re.is_match(value_part) {
                    blob = Some(Blob::Pem);
                } else {
                    let trimmed = value_part.trim_start();
                    if let Some(first) = trimmed.chars().next() {
                        if first == '"' || first == '\'' {
                            let count = value_part.chars().filter(|c| *c == first).count();
                            if count == 1 {
                                blob = Some(Blob::Quote(first));
                            }
                        }
                    }
                }
            }
        } else if raw_line.trim().is_empty() || raw_line.trim().starts_with('#') {
            out.push((*raw_line).to_string());
        } else {
            out.push("# <redacted>".to_string());
        }
    }
    out.join("\n")
}

fn call_get_env_vars(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let pattern = optional_str(args, "pattern")?;
    if let Some(p) = &pattern {
        check_max_len(p, "pattern", 256)?;
    }
    let file = optional_str(args, "file")?;
    if let Some(f) = &file {
        check_max_len(f, "file", 512)?;
    }
    let redacted = optional_bool(args, "redacted")?.unwrap_or(false);

    if redacted {
        let Some(file_rel) = file.clone() else {
            return Err(TraceError::InvalidInput(
                "`redacted: true` requires `file`. Pass the .env path to redact, e.g. { file: \".env\", redacted: true }.".into(),
            ));
        };
        let Some(safe_path) = resolve_contained(&ctx.project_root, &file_rel) else {
            return Err(TraceError::InvalidInput(format!(
                "Refusing to read \"{file_rel}\": path escapes the project root."
            )));
        };
        // Allowlist: resolved path must match an indexed env-vars file path.
        let conn = ctx.store.connection();
        let mut stmt = conn
            .prepare("SELECT DISTINCT f.path FROM env_vars ev JOIN files f ON ev.file_id = f.id")
            .map_err(TraceError::db)?;
        let indexed: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(TraceError::db)?
            .filter_map(|r| r.ok())
            .collect();
        let matched = indexed.iter().any(|p| {
            let abs = if Path::new(p).is_absolute() {
                trace_core::normalize_abs(Path::new(p))
            } else {
                trace_core::normalize_abs(&ctx.project_root.join(p))
            };
            abs == safe_path
        });
        if !matched {
            return Err(TraceError::NotFound(format!(
                "No indexed .env file matches \"{file_rel}\". Use get_env_vars without `redacted` to list known files, or run indexing."
            )));
        }
        let content = std::fs::read_to_string(&safe_path)?;
        return Ok(Value::String(redact_env_file(&content)));
    }

    let conn = ctx.store.connection();
    let sql = "SELECT ev.key, ev.value_type, ev.value_format, ev.comment, f.path \
               FROM env_vars ev JOIN files f ON ev.file_id = f.id \
               ORDER BY f.path, ev.line";
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let rows: Vec<(String, String, Option<String>, Option<String>, String)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(TraceError::db)?
        .filter_map(|r| r.ok())
        .collect();

    let pattern_lower = pattern.as_ref().map(|p| p.to_ascii_lowercase());
    let mut grouped: Map<String, Value> = Map::new();
    for (key, value_type, value_format, comment, file_path) in rows {
        if let Some(p) = &pattern_lower {
            if !key.to_ascii_lowercase().contains(p) {
                continue;
            }
        }
        if let Some(f) = &file {
            let norm = f.trim_start_matches("./").trim_start_matches('/');
            let matches =
                file_path == *f || file_path == norm || file_path.ends_with(&format!("/{norm}"));
            if !matches {
                continue;
            }
        }
        let list = grouped
            .entry(file_path)
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(arr) = list.as_array_mut() {
            arr.push(json!({
                "key": key,
                "type": value_type,
                "format": value_format,
                "comment": comment,
            }));
        }
    }
    if grouped.is_empty() {
        return Ok(Value::String(
            "No env vars found. Run indexing first or adjust the filter.".into(),
        ));
    }
    Ok(Value::Object(grouped))
}

impl Tool for GetEnvVarsTool {
    fn name(&self) -> &'static str {
        "get_env_vars"
    }
    fn description(&self) -> &'static str {
        schemas::get_env_vars_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_env_vars_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_env_vars_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_env_vars(ctx, args)
    }
}
