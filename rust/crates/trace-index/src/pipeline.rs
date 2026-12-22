// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Indexing pipeline: walk → parse → persist → resolve edges.
//!
//! Pass 1 (per file): read, content-hash, skip unchanged, extract symbols via
//! `trace-parse`, persist file+symbols in one transaction.
//! Pass 2 (cross-file): resolve call sites to symbol edges (`calls`) and
//! relative imports to file edges (`imports`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use trace_core::{
    CallSite, EdgeSpec, ExtractedSymbol, ImportRef, Language, NodeRef, Result, TraceConfig,
    TraceError,
};
use trace_parse::util::sha256_hex;
use trace_parse::ParserRegistry;
use trace_store::Store;

use crate::walk::{walk_repo_report, WalkOptions, WalkReport};

/// Options for `index_repository`.
#[derive(Debug, Clone)]
pub struct IndexOptions {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub ignored_dirs: Vec<String>,
    pub max_file_bytes: u64,
    /// Re-parse every file even when the content hash is unchanged.
    pub force: bool,
}

impl IndexOptions {
    pub fn new(root: impl Into<PathBuf>, db_path: impl Into<PathBuf>) -> Self {
        let defaults = WalkOptions::default();
        Self {
            root: root.into(),
            db_path: db_path.into(),
            ignored_dirs: defaults.ignored_dirs,
            max_file_bytes: defaults.max_file_bytes,
            force: false,
        }
    }

    pub fn from_config(config: TraceConfig) -> Self {
        Self::new(config.project_root, config.db_path)
    }

    pub fn force(mut self, force: bool) -> Self {
        self.force = force;
        self
    }
}

/// Result of one `index_repository` run. JSON-serialisable for `trace index --json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IndexReport {
    pub root: String,
    pub db_path: String,
    pub files_scanned: usize,
    pub files_indexed: usize,
    pub files_skipped: usize,
    /// Files removed from the index because they no longer exist on disk.
    #[serde(default)]
    pub files_removed: usize,
    pub files_unsupported: usize,
    pub files_failed: usize,
    pub symbols_indexed: usize,
    pub edges_inserted: usize,
    pub edges_calls: usize,
    pub edges_imports: usize,
    pub duration_ms: u64,
    /// Non-fatal per-file failures (path + message).
    pub errors: Vec<String>,
}

/// One parsed file awaiting edge resolution.
struct PendingFile {
    path: String,
    #[allow(dead_code)]
    language: Language,
    symbols: Vec<ExtractedSymbol>,
    calls: Vec<CallSite>,
    imports: Vec<ImportRef>,
}

/// Index `options.root` into `options.db_path`. Creates the DB and v37 schema
/// on first run; incremental (content-hash) on subsequent runs.
pub fn index_repository(options: &IndexOptions) -> Result<IndexReport> {
    let started = Instant::now();
    let root = trace_core::normalize_abs(&options.root);
    let db_path = trace_core::normalize_abs(&options.db_path);

    let store = Store::open(&db_path)?;
    let registry = ParserRegistry::new();
    let walk_options = WalkOptions {
        ignored_dirs: options.ignored_dirs.clone(),
        max_file_bytes: options.max_file_bytes,
    };
    let WalkReport {
        files: walked,
        complete: walk_complete,
        errors: walk_errors,
        oversized: _,
    } = walk_repo_report(&root, &walk_options)?;

    let mut report = IndexReport {
        root: root.display().to_string(),
        db_path: db_path.display().to_string(),
        ..Default::default()
    };
    report.errors.extend(walk_errors);

    // Prune files that disappeared from disk (deleted, renamed, or now hidden/
    // ignored) so their rows, symbols, nodes and edges are removed. This runs
    // even with `force` and on zero-change runs — but only after a COMPLETE
    // walk: an unreadable directory must not make its files look deleted.
    if walk_complete {
        let walked_paths: HashSet<&str> = walked
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        for indexed in store.list_files()? {
            if !walked_paths.contains(indexed.path.as_str()) && store.delete_file(&indexed.path)? {
                report.files_removed += 1;
            }
        }
    } else {
        report
            .errors
            .push("walk incomplete: skipped pruning of files absent from the walk".to_string());
    }

    let mut pending: Vec<PendingFile> = Vec::new();
    for file in walked {
        let rel = file.relative_path.clone();
        if !registry.supports(&rel) {
            report.files_unsupported += 1;
            continue;
        }
        report.files_scanned += 1;

        let bytes = match std::fs::read(&file.absolute_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                report.files_failed += 1;
                report.errors.push(format!("{rel}: read failed: {err}"));
                continue;
            }
        };
        let content_hash = sha256_hex(&bytes);

        let existing = store.get_file_by_path(&rel)?;
        if !options.force {
            if let Some(existing) = &existing {
                // A file whose previous indexing pass was interrupted between
                // persist and edge resolution carries a pending-resolution
                // marker; re-process it instead of skipping on hash match.
                if existing.content_hash.as_deref() == Some(content_hash.as_str())
                    && !needs_edge_resolution(existing)
                {
                    report.files_skipped += 1;
                    continue;
                }
            }
        }

        // Strict UTF-8: tree-sitter offsets and `get_symbol`'s disk slice are
        // only consistent when the indexed text is the exact file bytes.
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(_) => {
                report.files_failed += 1;
                report.errors.push(format!("{rel}: invalid UTF-8"));
                continue;
            }
        };
        let extracted =
            match registry.parse_file_with_meta(&rel, text, content_hash.clone(), bytes.len()) {
                Ok(Some(extracted)) => extracted,
                Ok(None) => {
                    report.files_unsupported += 1;
                    continue;
                }
                Err(err) => {
                    report.files_failed += 1;
                    report.errors.push(format!("{rel}: parse failed: {err}"));
                    continue;
                }
            };

        match store.persist_extracted_file_with_source(&extracted, text, file.mtime_ms) {
            Ok(_) => {
                report.files_indexed += 1;
                report.symbols_indexed += extracted.symbols.len();
                pending.push(PendingFile {
                    path: extracted.path.clone(),
                    language: extracted.language,
                    symbols: extracted.symbols,
                    calls: extracted.calls,
                    imports: extracted.imports,
                });
            }
            Err(err) => {
                report.files_failed += 1;
                report.errors.push(format!("{rel}: persist failed: {err}"));
            }
        }
    }

    if !pending.is_empty() {
        let resolve = resolve_edges(&store, &pending)?;
        // Only clear the per-file pending-resolution marker after the edge
        // transaction succeeded, so an interrupted run is retried next time.
        let resolved_paths: Vec<String> = pending.iter().map(|p| p.path.clone()).collect();
        store.clear_edge_resolution_markers(&resolved_paths)?;
        report.edges_calls = resolve.calls_attempted;
        report.edges_imports = resolve.imports_attempted;
        report.edges_inserted = resolve.inserted;
    }

    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// True when `files.metadata` carries the pending-edge-resolution marker set
/// by `Store::persist_extracted_file`.
fn needs_edge_resolution(file: &trace_core::FileRow) -> bool {
    file.metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| value.get("needsEdgeResolution")?.as_bool())
        .unwrap_or(false)
}

struct ResolveOutcome {
    calls_attempted: usize,
    imports_attempted: usize,
    inserted: usize,
}

fn resolve_edges(store: &Store, pending: &[PendingFile]) -> Result<ResolveOutcome> {
    // Symbol name → symbol ids (all indexed files, including skipped ones).
    let mut name_index: HashMap<String, Vec<String>> = HashMap::new();
    for (symbol_id, name) in store.all_symbol_refs()? {
        name_index.entry(name).or_default().push(symbol_id);
    }
    for ids in name_index.values_mut() {
        ids.sort();
    }
    let file_paths: HashSet<String> = store.list_files()?.into_iter().map(|f| f.path).collect();

    let mut edges: Vec<EdgeSpec> = Vec::new();
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    let mut calls_attempted = 0usize;
    let mut imports_attempted = 0usize;

    for file in pending {
        // Refresh file-level outgoing edges (imports) for re-indexed files.
        store.clear_file_outgoing_edges(&file.path)?;

        let file_prefix = format!("{}::", file.path);

        for call in &file.calls {
            let Some(caller_idx) = call.caller_index else {
                continue;
            };
            let Some(caller) = file.symbols.get(caller_idx) else {
                continue;
            };
            let Some(candidates) = name_index.get(&call.callee) else {
                continue;
            };
            // Prefer same-file definitions, then a unique global definition.
            let same_file: Vec<&String> = candidates
                .iter()
                .filter(|id| id.starts_with(&file_prefix))
                .collect();
            let target = if let Some(id) = same_file.first() {
                (*id).clone()
            } else if candidates.len() == 1 {
                candidates[0].clone()
            } else {
                continue; // ambiguous across files — left unresolved for later tiers
            };
            if target == caller.symbol_id {
                continue;
            }
            let tier = if same_file.is_empty() {
                "ast_inferred"
            } else {
                "ast_resolved"
            };
            let key = (
                caller.symbol_id.clone(),
                target.clone(),
                "calls".to_string(),
            );
            if !seen.insert(key) {
                continue;
            }
            calls_attempted += 1;
            edges.push(
                EdgeSpec::new(
                    NodeRef::Symbol(caller.symbol_id.clone()),
                    NodeRef::Symbol(target),
                    "calls",
                )
                .with_tier(tier),
            );
        }

        for import in &file.imports {
            if !import.specifier.starts_with('.') {
                continue;
            }
            let Some(target) = resolve_relative_import(&file.path, &import.specifier, &file_paths)
            else {
                continue;
            };
            if target == file.path {
                continue;
            }
            let key = (file.path.clone(), target.clone(), "imports".to_string());
            if !seen.insert(key) {
                continue;
            }
            imports_attempted += 1;
            edges.push(EdgeSpec::new(
                NodeRef::File(file.path.clone()),
                NodeRef::File(target),
                "imports",
            ));
        }
    }

    let inserted = store.insert_edges(&edges)?;
    Ok(ResolveOutcome {
        calls_attempted,
        imports_attempted,
        inserted,
    })
}

/// Resolve a relative import specifier (`.`, `..`) from `from_path` to an
/// indexed repo-relative file path. Tries the exact path, common language
/// extensions, TypeScript ESM `.js → .ts` remaps, and `/index.*` files.
fn resolve_relative_import(
    from_path: &str,
    specifier: &str,
    files: &HashSet<String>,
) -> Option<String> {
    let dir = from_path.rfind('/').map(|i| &from_path[..i]).unwrap_or("");
    let joined = if dir.is_empty() {
        specifier.to_string()
    } else {
        format!("{dir}/{specifier}")
    };
    let base = normalize_relative_path(&joined)?;
    if base.is_empty() {
        return None;
    }

    let exts = ["", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".php"];
    for ext in exts {
        let candidate = if ext.is_empty() {
            base.clone()
        } else {
            format!("{base}{ext}")
        };
        if files.contains(&candidate) {
            return Some(candidate);
        }
    }

    // TypeScript ESM style: `import './foo.js'` resolves to `foo.ts`.
    for suffix in [".js", ".jsx", ".mjs", ".cjs"] {
        if let Some(stripped) = base.strip_suffix(suffix) {
            for ext in [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"] {
                let candidate = format!("{stripped}{ext}");
                if files.contains(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    for suffix in [
        "/index.ts",
        "/index.tsx",
        "/index.js",
        "/index.jsx",
        "/index.mjs",
        "/index.cjs",
    ] {
        let candidate = format!("{base}{suffix}");
        if files.contains(&candidate) {
            return Some(candidate);
        }
    }
    None
}

/// Normalise a repo-relative path, resolving `.` and `..`. Returns `None`
/// when the path escapes above the repository root.
fn normalize_relative_path(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// Convenience wrapper: index with default options.
pub fn index_project(root: impl AsRef<Path>) -> Result<(IndexReport, PathBuf)> {
    let config = TraceConfig::for_project(root.as_ref());
    let options = IndexOptions::from_config(config.clone());
    let report = index_repository(&options)?;
    if report.files_indexed == 0 && report.files_skipped == 0 && report.files_failed > 0 {
        return Err(TraceError::Db(format!(
            "indexing failed for all files: {}",
            report.errors.join("; ")
        )));
    }
    Ok((report, config.db_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_relative_paths() {
        assert_eq!(
            normalize_relative_path("src/utils/../auth").as_deref(),
            Some("src/auth")
        );
        assert_eq!(
            normalize_relative_path("./src/./a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(normalize_relative_path("../escape"), None);
    }

    #[test]
    fn resolves_relative_import_variants() {
        let files: HashSet<String> = [
            "src/auth.ts",
            "src/utils/index.ts",
            "src/helper.ts",
            "src/component.tsx",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            resolve_relative_import("src/app.ts", "./auth", &files).as_deref(),
            Some("src/auth.ts")
        );
        assert_eq!(
            resolve_relative_import("src/app.ts", "./utils", &files).as_deref(),
            Some("src/utils/index.ts")
        );
        assert_eq!(
            resolve_relative_import("src/app.ts", "./helper.js", &files).as_deref(),
            Some("src/helper.ts")
        );
        assert_eq!(
            resolve_relative_import("src/nested/deep.ts", "../component", &files).as_deref(),
            Some("src/component.tsx")
        );
        assert_eq!(resolve_relative_import("src/app.ts", "react", &files), None);
    }
}
