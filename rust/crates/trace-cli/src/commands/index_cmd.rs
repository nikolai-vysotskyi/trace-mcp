// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace index` and `trace index-file` implementations.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use trace_core::{normalize_abs, Result, TraceError};
use trace_index::{index_paths, index_repository, IndexOptions, IndexReport};
use trace_store::Store;

use super::config::{load_config, Config};
use super::http;
use super::lock::{acquire_reindex_lock, LockOutcome};
use super::paths::Paths;
use super::project_root::find_project_root;
use super::registry::{get_project, resolve_registered_ancestor, update_last_indexed};

fn env_db_path() -> Option<PathBuf> {
    std::env::var_os("TRACE_MCP_DB_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Project root for `trace index`: explicit argument → `TRACE_PROJECT_ROOT` →
/// current directory (TS `path.resolve(dir ?? '.')`).
pub fn resolve_index_root(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = explicit {
        return normalize_abs(&dir);
    }
    if let Some(root) = std::env::var_os("TRACE_PROJECT_ROOT") {
        if !root.is_empty() {
            return normalize_abs(Path::new(&root));
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    normalize_abs(&cwd)
}

/// DB path for indexing a root: `--db` → `$TRACE_MCP_DB_PATH` → registry
/// entry → default per-project path.
pub fn resolve_index_db(paths: &Paths, root: &Path, db_override: Option<PathBuf>) -> PathBuf {
    if let Some(db) = db_override {
        return normalize_abs(&db);
    }
    if let Some(db) = env_db_path() {
        return normalize_abs(&db);
    }
    if let Some(entry) = get_project(paths, root) {
        return normalize_abs(Path::new(&entry.db_path));
    }
    paths.db_path_for(root)
}

pub fn build_index_options(root: &Path, db: &Path, force: bool, config: &Config) -> IndexOptions {
    let mut options = IndexOptions::new(root, db).force(force);
    let mut dirs: BTreeSet<String> = options.ignored_dirs.iter().cloned().collect();
    for dir in config.ignored_directory_names() {
        dirs.insert(dir);
    }
    options.ignored_dirs = dirs.into_iter().collect();
    options.max_file_bytes = config.security_max_file_size_bytes;
    options.filter = Some(std::sync::Arc::new(trace_index::PathFilter::new(
        root,
        &trace_index::PathFilterConfig {
            include: config.include.clone(),
            exclude: config.exclude.clone(),
            ignore_directories: config.ignore_directories.clone(),
            ignore_patterns: config.ignore_patterns.clone(),
            ignore_gitignore: config.ignore_gitignore,
            children: config.children.clone(),
            descendant_exclude: Vec::new(),
        },
    )));
    options
}

fn print_report(report: &IndexReport, json: bool) -> Result<()> {
    if json {
        let rendered =
            serde_json::to_string_pretty(report).map_err(|e| TraceError::Parse(e.to_string()))?;
        println!("{rendered}");
    } else {
        println!(
            "Indexed {} file(s) ({} skipped, {} unsupported, {} failed) → {} symbol(s), {} edge(s) in {} ms",
            report.files_indexed,
            report.files_skipped,
            report.files_unsupported,
            report.files_failed,
            report.symbols_indexed,
            report.edges_inserted,
            report.duration_ms
        );
        println!("db: {}", report.db_path);
        for warning in &report.errors {
            eprintln!("warning: {warning}");
        }
    }
    Ok(())
}

/// Enforce `security.max_files` on a completed index pass: keep the first
/// `limit` files (sorted by repo-relative path, matching walk order) and
/// remove extras from the store, adjusting the report accordingly.
pub fn enforce_security_max_files(
    config: &Config,
    db_path: &Path,
    report: &mut IndexReport,
) -> Result<()> {
    // 0 disables the cap (mirrors TS `security.max_files`).
    if config.security_max_files == 0 {
        return Ok(());
    }
    let store = Store::open(db_path)?;
    let files = store.list_files()?;
    if files.len() <= config.security_max_files {
        return Ok(());
    }
    let removed = files.len() - config.security_max_files;
    for file in files.iter().skip(config.security_max_files) {
        store.delete_file(&file.path)?;
    }
    let stats = store.stats()?;
    report.files_indexed = report.files_indexed.saturating_sub(removed);
    report.files_skipped = report.files_skipped.saturating_add(removed);
    report.symbols_indexed = stats.symbols as usize;
    report.edges_inserted = stats.edges as usize;
    Ok(())
}

pub fn run_index(
    paths: &Paths,
    dir: Option<PathBuf>,
    db: Option<PathBuf>,
    force: bool,
    json: bool,
) -> Result<i32> {
    let root = resolve_index_root(dir);
    if !root.exists() {
        return Err(TraceError::NotFound(format!(
            "Directory does not exist: {}",
            root.display()
        )));
    }
    if !root.is_dir() {
        return Err(TraceError::InvalidInput(format!(
            "Not a directory: {}",
            root.display()
        )));
    }
    let config = load_config(paths, Some(&root)).map_err(TraceError::InvalidInput)?;
    let db_path = resolve_index_db(paths, &root, db);
    super::paths::ensure_global_dirs(paths)?;
    let options = build_index_options(&root, &db_path, force, &config);
    let mut report = index_repository(&options)?;
    enforce_security_max_files(&config, &db_path, &mut report)?;
    update_last_indexed(paths, &root);
    print_report(&report, json)?;
    Ok(0)
}

fn nearest_registered_root(paths: &Paths, file: &Path) -> Option<String> {
    let mut dir = normalize_abs(file).parent()?.to_path_buf();
    loop {
        if let Some(entry) = get_project(paths, &dir) {
            return Some(entry.root);
        }
        let parent = dir.parent()?.to_path_buf();
        if parent == dir {
            break;
        }
        dir = parent;
    }
    resolve_registered_ancestor(paths, file).map(|entry| entry.root)
}

/// Mirrors `resolveIndexFileProjectRoot` in `src/cli/index-file.ts`.
pub fn resolve_index_file_project_root(paths: &Paths, file: &Path) -> Option<String> {
    let parent = normalize_abs(file).parent()?.to_path_buf();
    match find_project_root(paths, &parent) {
        Ok(detected) => {
            let detected_str = detected.to_string_lossy().into_owned();
            if std::env::var("TRACE_MCP_REPO_ROOT")
                .ok()
                .is_some_and(|v| !v.is_empty())
            {
                return Some(
                    get_project(paths, &detected)
                        .map(|e| e.root)
                        .unwrap_or(detected_str),
                );
            }
            nearest_registered_root(paths, file).or(Some(detected_str))
        }
        Err(_) => nearest_registered_root(paths, file),
    }
}

pub fn run_index_file(paths: &Paths, file: PathBuf, wait: bool) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let resolved_file = if file.is_absolute() {
        normalize_abs(&file)
    } else {
        normalize_abs(&cwd.join(&file))
    };
    if !resolved_file.exists() {
        return Ok(0);
    }
    let Some(project_root) = resolve_index_file_project_root(paths, &resolved_file) else {
        return Ok(0);
    };
    let file_str = resolved_file.to_string_lossy().into_owned();

    // Daemon-first: let a running serve-http process take the request.
    if http::get_json(paths.default_daemon_port, "/health", 500).is_some() {
        let path = if wait {
            "/api/projects/reindex-file?wait=1"
        } else {
            "/api/projects/reindex-file"
        };
        let body = json!({ "project": project_root, "path": file_str }).to_string();
        let timeout = Duration::from_millis(if wait { 120_000 } else { 2_000 });
        let token = trace_config::paths::read_daemon_token(paths);
        let auth_headers: Vec<(&str, &str)> = token
            .as_deref()
            .map(|token| vec![("X-Trace-Token", token)])
            .unwrap_or_default();
        match http::request_with_headers(
            paths.default_daemon_port,
            "POST",
            path,
            &auth_headers,
            Some(&body),
            timeout,
        ) {
            Ok(res) if res.is_success() => return Ok(0),
            Ok(_) => {}
            Err(http::HttpError::Timeout) => {
                eprintln!(
                    "trace-mcp index-file: daemon did not answer in time; leaving {file_str} to the daemon"
                );
                return Ok(0);
            }
            Err(_) => {}
        }
    }

    let root_path = PathBuf::from(&project_root);
    let _guard = match acquire_reindex_lock(paths, &root_path, "index-file-cli") {
        LockOutcome::Acquired(guard) => guard,
        LockOutcome::Busy => {
            eprintln!(
                "trace-mcp index-file: reindex lock for {project_root} is held by another process; {file_str} was not indexed"
            );
            return Ok(75);
        }
    };

    let Ok(config) = load_config(paths, Some(&root_path)) else {
        return Ok(0);
    };
    let db_path = resolve_index_db(paths, &root_path, None);
    if let Err(err) = super::paths::ensure_global_dirs(paths) {
        return Err(TraceError::Io(err));
    }
    let options = build_index_options(&root_path, &db_path, false, &config);
    index_paths(&options, &[file_str.as_str()])?;
    Ok(0)
}
