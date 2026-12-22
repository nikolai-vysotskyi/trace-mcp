// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-E3 — backend/framework integrations batch 3.
//!
//! Ports the following TypeScript framework integration plugins:
//!
//! | Framework | TS source | Edge declarations | Persisted artifacts |
//! |---|---|---|---|
//! | Laravel | `framework/laravel/*` | 49 | routes, migrations, framework_role, anchored Eloquent/FormRequest/event/dispatch/composer edges |
//! | Spring | `framework/spring/index.ts` | 5 | routes, framework_role (edges metadata-only → dropped) |
//! | Django | `framework/django/*` | 7 + 4 fixed | routes, ORM models/associations, framework_role, anchored pass-2 edges |
//! | Flask | `framework/flask/index.ts` | 4 | routes, framework_role (edges dropped) |
//! | FastAPI | `framework/fastapi/index.ts` + `fastapi-mounts.ts` | 5 | routes (+ mount prefix composition), framework_role, anchored Depends edges |
//! | SQLAlchemy | `orm/sqlalchemy/index.ts` | 3 | ORM models/associations, Alembic migrations, framework_role (edges dropped) |
//! | Rails | `framework/rails/index.ts` | 7 | routes, migrations, framework_role (edges dropped) |
//! | Gin / Echo | `framework/{gin,echo}/index.ts` | 3 + 3 | routes, framework_role (no edges) |
//!
//! See `rust/fixtures/integrations/backend/README.md` for the documented
//! decisions and intentional parity fixes.

pub mod common;
pub mod detect;
pub mod django;
pub mod edge_types;
pub mod fastapi;
pub mod flask;
pub mod go_frameworks;
pub mod laravel;
pub mod model;
pub mod persist;
pub mod rails;
pub mod resolve;
pub mod spring;
pub mod sqlalchemy;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use trace_core::{normalize_abs, Result};
use trace_store::Store;

pub use detect::detect_frameworks;
pub use edge_types::FrameworkId;
pub use model::{
    EdgeDeclaration, IntegrationResult, RawEdge, RawMigration, RawOrmAssociation, RawOrmModel,
    RawRoute,
};
pub use resolve::{ResolvedEdge, SourceFile, SymbolIndex};

use crate::walk::{walk_repo_report, WalkOptions, WalkedFile};

/// Aggregate result of one `run_backend_integrations` pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackendIntegrationReport {
    pub frameworks_detected: Vec<String>,
    pub files_processed: usize,
    pub routes_persisted: usize,
    pub migrations_persisted: usize,
    pub orm_models_persisted: usize,
    pub orm_associations_persisted: usize,
    /// Pass-1 edges extracted by plugins (metadata-only in this batch).
    pub extracted_edges: usize,
    /// Extracted edges dropped because they have no resolvable anchor
    /// (documented TS parity behavior).
    pub metadata_only_edges_dropped: usize,
    pub edge_types_registered: usize,
    /// Pass-2 anchored edges resolved against indexed symbols.
    pub resolved_edges: usize,
    pub edges_inserted: usize,
    pub routes_rewritten_by_mounts: usize,
    pub errors: Vec<String>,
}

/// Framework → (file path → serialized extraction result) for a fixture; handy
/// for contract snapshots and tests.
pub type FrameworkResultsMap = BTreeMap<String, BTreeMap<String, IntegrationResult>>;

/// Map a repo-relative path to the `files.language` value TS uses.
pub fn language_for_path(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    if name == "composer.json" {
        return Some("json");
    }
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    match ext.as_str() {
        "php" | "phtml" => Some("php"),
        "py" => Some("python"),
        "java" => Some("java"),
        "kt" | "kts" => Some("kotlin"),
        "rb" => Some("ruby"),
        "go" => Some("go"),
        _ => None,
    }
}

fn framework_applies_to_path(framework: FrameworkId, path: &str) -> bool {
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match framework {
        FrameworkId::Laravel => ext.eq_ignore_ascii_case("php") || path.ends_with("composer.json"),
        FrameworkId::Spring => matches!(ext, "java" | "kt" | "kts"),
        FrameworkId::Django
        | FrameworkId::Flask
        | FrameworkId::FastApi
        | FrameworkId::SqlAlchemy => ext == "py",
        FrameworkId::Rails => ext == "rb",
        FrameworkId::Gin | FrameworkId::Echo => ext == "go",
    }
}

/// Extract one file's artifacts for a framework (language guards from the TS
/// plugins apply: only matching extensions produce output).
pub fn extract_file(framework: FrameworkId, rel_path: &str, source: &str) -> IntegrationResult {
    match framework {
        FrameworkId::Laravel => {
            if rel_path.ends_with(".php") {
                laravel::extract_laravel_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::Spring => {
            if rel_path.ends_with(".java")
                || rel_path.ends_with(".kt")
                || rel_path.ends_with(".kts")
            {
                spring::extract_spring_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::Django => {
            if rel_path.ends_with(".py") {
                django::extract_django_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::Flask => {
            if rel_path.ends_with(".py") {
                flask::extract_flask_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::FastApi => {
            if rel_path.ends_with(".py") {
                fastapi::extract_fastapi_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::SqlAlchemy => {
            if rel_path.ends_with(".py") {
                sqlalchemy::extract_sqlalchemy_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::Rails => {
            if rel_path.ends_with(".rb") {
                rails::extract_rails_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::Gin => {
            if rel_path.ends_with(".go") {
                go_frameworks::extract_gin_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
        FrameworkId::Echo => {
            if rel_path.ends_with(".go") {
                go_frameworks::extract_echo_file(rel_path, source)
            } else {
                IntegrationResult::default()
            }
        }
    }
}

/// Detect frameworks in `root` (walking the repo with defaults).
pub fn detect_repository(root: &Path) -> Result<Vec<FrameworkId>> {
    let root = normalize_abs(root);
    let walked = walk_repo_report(&root, &WalkOptions::default())?;
    Ok(detect_frameworks(&root, &walked.files))
}

/// Run backend integration extraction + persistence for `root` into `store`.
pub fn run_backend_integrations(root: &Path, store: &Store) -> Result<BackendIntegrationReport> {
    let root = normalize_abs(root);
    let walked_report = walk_repo_report(&root, &WalkOptions::default())?;
    let detected = detect_frameworks(&root, &walked_report.files);
    run_with_frameworks(
        &root,
        store,
        &walked_report.files,
        &detected,
        walked_report.errors,
    )
}

/// Like [`run_backend_integrations`] but with an explicit framework list
/// (useful for tests and for callers that already ran plugin detection).
pub fn run_backend_integrations_with_frameworks(
    root: &Path,
    store: &Store,
    frameworks: &[FrameworkId],
) -> Result<BackendIntegrationReport> {
    let root = normalize_abs(root);
    let walked_report = walk_repo_report(&root, &WalkOptions::default())?;
    run_with_frameworks(
        &root,
        store,
        &walked_report.files,
        frameworks,
        walked_report.errors,
    )
}

fn run_with_frameworks(
    _root: &Path,
    store: &Store,
    walked: &[WalkedFile],
    frameworks: &[FrameworkId],
    walk_errors: Vec<String>,
) -> Result<BackendIntegrationReport> {
    let conn = store.connection();
    let mut report = BackendIntegrationReport {
        frameworks_detected: frameworks.iter().map(|f| f.name().to_string()).collect(),
        errors: walk_errors,
        ..Default::default()
    };
    if frameworks.is_empty() {
        return Ok(report);
    }

    report.edge_types_registered = persist::register_edge_types(conn, frameworks)?;

    // Files relevant to any active framework, in deterministic walk order.
    let relevant: Vec<&WalkedFile> = walked
        .iter()
        .filter(|file| {
            frameworks
                .iter()
                .any(|fw| framework_applies_to_path(*fw, &file.relative_path))
        })
        .collect();

    let mut source_files: Vec<SourceFile> = Vec::new();
    let mut per_file_frameworks: HashMap<String, Vec<String>> = HashMap::new();

    for file in relevant {
        let bytes = match std::fs::read(&file.absolute_path) {
            Ok(bytes) => bytes,
            Err(err) => {
                report
                    .errors
                    .push(format!("{}: read failed: {err}", file.relative_path));
                continue;
            }
        };
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(_) => {
                report
                    .errors
                    .push(format!("{}: invalid UTF-8", file.relative_path));
                continue;
            }
        };

        let language = language_for_path(&file.relative_path);
        let file_id =
            persist::ensure_file(conn, &file.relative_path, language, &source, file.mtime_ms)?;

        // Clear entities once per file before appending results from all
        // active framework plugins (TS deletes entities by file once, then
        // persists each framework result in sequence).
        persist::delete_file_entities(conn, file_id)?;

        let mut file_results: Vec<(FrameworkId, IntegrationResult)> = Vec::new();
        for framework in frameworks {
            if !framework_applies_to_path(*framework, &file.relative_path) {
                continue;
            }
            let result = extract_file(*framework, &file.relative_path, &source);
            if result.has_output() {
                per_file_frameworks
                    .entry(file.relative_path.clone())
                    .or_default()
                    .push(framework.name().to_string());
            }
            report.extracted_edges += result.edges.len();
            report.metadata_only_edges_dropped += result
                .edges
                .iter()
                .filter(|e| e.source_symbol_id.is_none() && e.source_node_type.is_none())
                .count();
            if let Some(role) = &result.framework_role {
                persist::set_framework_role(conn, file_id, role)?;
            }
            let counts = persist::persist_result_entities(conn, file_id, &result)?;
            report.routes_persisted += counts.routes;
            report.migrations_persisted += counts.migrations;
            report.orm_models_persisted += counts.orm_models;
            report.orm_associations_persisted += counts.orm_associations;
            file_results.push((*framework, result));
        }

        // Every relevant code file participates in pass-2 symbol resolution
        // (including files that produced no entities, e.g. dependency modules).
        // Pass 2 re-reads the source lazily, so drop this file's text with the
        // loop iteration instead of retaining it all.
        source_files.push(SourceFile {
            file_id,
            path: file.relative_path.clone(),
            language: language.unwrap_or("").to_string(),
            absolute_path: file.absolute_path.clone(),
        });
        report.files_processed += 1;
    }

    // Pass-2 anchored edge resolution.
    let symbols = SymbolIndex::load(conn)?;
    let mut resolved: Vec<ResolvedEdge> = Vec::new();
    if frameworks.contains(&FrameworkId::Laravel) {
        resolved.extend(laravel::resolve_laravel_edges(&source_files, &symbols));
    }
    if frameworks.contains(&FrameworkId::Django) {
        resolved.extend(django::resolve_django_edges(&source_files, &symbols));
    }
    if frameworks.contains(&FrameworkId::FastApi) {
        resolved.extend(fastapi::resolve_fastapi_depends(&source_files, &symbols));
    }
    report.resolved_edges = resolved.len();
    let known_paths: HashSet<String> = source_files.iter().map(|f| f.path.clone()).collect();
    report.edges_inserted =
        persist::insert_resolved_edges(store, &resolved, &symbols, &known_paths)?;

    // FastAPI cross-file include_router mount prefix composition.
    if frameworks.contains(&FrameworkId::FastApi) {
        let mounts = fastapi::resolve_mount_targets(&source_files);
        report.routes_rewritten_by_mounts = persist::apply_fastapi_mounts(conn, &mounts)?;
    }

    Ok(report)
}

/// Collect per-file extraction results for all active frameworks without
/// touching a database. Used for golden contract snapshots.
pub fn extract_repository(root: &Path, frameworks: &[FrameworkId]) -> Result<FrameworkResultsMap> {
    let root = normalize_abs(root);
    let walked = walk_repo_report(&root, &WalkOptions::default())?;
    let mut map: FrameworkResultsMap = BTreeMap::new();
    for framework in frameworks {
        let mut per_file = BTreeMap::new();
        for file in &walked.files {
            if !framework_applies_to_path(*framework, &file.relative_path) {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&file.absolute_path) else {
                continue;
            };
            let result = extract_file(*framework, &file.relative_path, &source);
            if result.has_output() {
                per_file.insert(file.relative_path.clone(), result);
            }
        }
        if !per_file.is_empty() {
            map.insert(framework.name().to_string(), per_file);
        }
    }
    Ok(map)
}
