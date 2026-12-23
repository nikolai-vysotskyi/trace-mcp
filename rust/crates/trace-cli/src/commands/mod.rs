// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! CLI command modules (WP-H). Each subcommand implementation lives in its
//! own module; `main.rs` only declares the clap surface and dispatches.

pub mod add;
pub mod classify_env;
pub mod clients;
pub mod config;
pub mod consent;
pub mod daemon;
pub mod daemon_diagnostics;
pub mod daemon_inventory;
pub mod daemon_lifecycle;
pub mod doctor;
pub mod guide;
pub mod holders;
pub mod http;
pub mod index_cmd;
pub mod init;
pub mod jsonc;
pub mod list;
pub mod lock;
pub mod paths;
pub mod project_root;
pub mod prune;
pub mod registry;
pub mod remove;
pub mod savings;
pub mod status;

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use trace_core::{normalize_abs, Result, TraceError};
use trace_mcp::Server;

use crate::commands::paths::Paths;

/// Root resolution shared by the debug helpers and `serve --stdio`:
/// explicit flag → `TRACE_PROJECT_ROOT` → current directory.
pub fn resolve_helper_root(root: Option<PathBuf>) -> PathBuf {
    if let Some(root) = root {
        return normalize_abs(&root);
    }
    if let Some(env_root) = std::env::var_os("TRACE_PROJECT_ROOT") {
        if !env_root.is_empty() {
            return normalize_abs(Path::new(&env_root));
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    normalize_abs(&cwd)
}

pub fn resolve_helper_db(paths: &Paths, root: &Path, db: Option<PathBuf>) -> PathBuf {
    if let Some(db) = db {
        return normalize_abs(&db);
    }
    if let Some(env_db) = std::env::var_os("TRACE_MCP_DB_PATH") {
        if !env_db.is_empty() {
            return normalize_abs(Path::new(&env_db));
        }
    }
    if let Some(entry) = registry::get_project(paths, root) {
        return normalize_abs(Path::new(&entry.db_path));
    }
    paths.db_path_for(root)
}

fn print_pretty(value: &Value) -> Result<()> {
    let rendered = serde_json::to_string_pretty(value)
        .map_err(|e| TraceError::Parse(format!("serialize failed: {e}")))?;
    println!("{rendered}");
    Ok(())
}

pub fn run_outline(root: Option<PathBuf>, db: Option<PathBuf>, path: String) -> Result<i32> {
    let paths = Paths::resolve();
    let root = resolve_helper_root(root);
    let db = resolve_helper_db(&paths, &root, db);
    let server = Server::new(&root, &db)?;
    let value = server.call_tool("get_outline", json!({ "path": path }))?;
    print_pretty(&value)?;
    Ok(0)
}

pub fn run_search(
    root: Option<PathBuf>,
    db: Option<PathBuf>,
    query: String,
    limit: i64,
    kind: Option<String>,
    language: Option<String>,
    file_pattern: Option<String>,
) -> Result<i32> {
    let paths = Paths::resolve();
    let root = resolve_helper_root(root);
    let db = resolve_helper_db(&paths, &root, db);
    let server = Server::new(&root, &db)?;
    let mut payload = json!({ "query": query, "limit": limit });
    if let Some(kind) = kind {
        payload["kind"] = json!(kind);
    }
    if let Some(language) = language {
        payload["language"] = json!(language);
    }
    if let Some(file_pattern) = file_pattern {
        payload["file_pattern"] = json!(file_pattern);
    }
    let value = server.call_tool("search", payload)?;
    print_pretty(&value)?;
    Ok(0)
}

pub fn run_symbol(root: Option<PathBuf>, db: Option<PathBuf>, id: String) -> Result<i32> {
    let paths = Paths::resolve();
    let root = resolve_helper_root(root);
    let db = resolve_helper_db(&paths, &root, db);
    let server = Server::new(&root, &db)?;
    let value = server.call_tool("get_symbol", json!({ "symbol_id": id }))?;
    print_pretty(&value)?;
    Ok(0)
}

pub fn run_serve_stdio(
    root: Option<PathBuf>,
    db: Option<PathBuf>,
    preset: Option<String>,
) -> Result<i32> {
    let paths = Paths::resolve();
    let root = resolve_helper_root(root);
    let db = resolve_helper_db(&paths, &root, db);
    let mut options = trace_mcp::ServerOptions::from_env();
    if let Some(preset) = preset {
        options = options.with_preset(preset);
    }
    let server = Server::with_options(&root, &db, options)?;
    eprintln!(
        "trace-mcp (rust) {} serving MCP over stdio (root: {}, db: {})",
        env!("CARGO_PKG_VERSION"),
        root.display(),
        db.display()
    );
    server.serve_stdio()?;
    Ok(0)
}
