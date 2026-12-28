// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Indexing pipeline: walk → parse → persist → resolve edges.
//!
//! Pass 1 (per file): read, content-hash, skip unchanged, extract symbols via
//! `trace-parse`, persist file+symbols in one transaction.
//! Pass 2 (cross-file): resolve call sites to symbol edges (`calls`) and
//! relative imports to file edges (`imports`).

use std::collections::{HashMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use rayon::prelude::*;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use trace_core::{
    CallSite, EdgeSpec, ExtractedFile, ExtractedSymbol, ImportRef, Language, NodeRef, Result,
    TraceConfig, TraceError,
};
use trace_parse::integrations::{Endpoint, IntegrationOutput};
use trace_parse::util::sha256_hex;
use trace_parse::ParserRegistry;
use trace_store::store::ExistingFileMeta;
use trace_store::{utf8_to_utf16_offset_map, Store};

/// Existing-file metadata projection used by the indexing gate (content hash,
/// pending-resolution metadata and stat fields only). Aliased to `FileRow` so
/// extraction helpers keep their narrow field access without the full
/// `trace_core::FileRow` payload.
type FileRow = ExistingFileMeta;

use crate::filter::PathFilter;
use crate::integrations::persist;
use crate::integrations::resolve::EdgeIndexes;
use crate::integrations::ProjectIntegrations;
use crate::resolvers;
use crate::walk::{
    cancelled_error, check_cancel, check_rooted_match_at_root, walk_repo_report, CancelToken,
    WalkOptions, WalkReport, WalkedFile,
};

/// Options for `index_repository`.
#[derive(Debug, Clone)]
pub struct IndexOptions {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub ignored_dirs: Vec<String>,
    pub max_file_bytes: u64,
    /// Project include/exclude/ignore filter (TS `collectFiles` parity).
    /// `None` keeps the historical unfiltered walk.
    pub filter: Option<Arc<PathFilter>>,
    /// Re-parse every file even when the content hash is unchanged.
    pub force: bool,
    /// Extraction worker threads. `None` resolves from the environment
    /// (`TRACE_INDEX_THREADS`, then `TRACE_MCP_WORKERS`, then
    /// `RAYON_NUM_THREADS`) and finally `min(available_parallelism, 8)`.
    /// `Some(0)` or env `0` keeps extraction single-threaded.
    pub threads: Option<usize>,
    /// Cooperative cancellation: when set and cancelled, the walk, extraction
    /// and persistence phases stop promptly with a cancellation error.
    pub cancel: Option<CancelToken>,
}

impl IndexOptions {
    pub fn new(root: impl Into<PathBuf>, db_path: impl Into<PathBuf>) -> Self {
        let defaults = WalkOptions::default();
        Self {
            root: root.into(),
            db_path: db_path.into(),
            ignored_dirs: defaults.ignored_dirs,
            max_file_bytes: defaults.max_file_bytes,
            filter: None,
            force: false,
            threads: None,
            cancel: None,
        }
    }

    pub fn from_config(config: TraceConfig) -> Self {
        Self::new(config.project_root, config.db_path)
    }

    pub fn force(mut self, force: bool) -> Self {
        self.force = force;
        self
    }

    /// Explicit worker count (`0` disables the worker pool).
    pub fn threads(mut self, threads: usize) -> Self {
        self.threads = Some(threads);
        self
    }

    pub fn with_threads(self, threads: usize) -> Self {
        self.threads(threads)
    }

    /// Attach a cooperative [`CancelToken`] (daemon removal while indexing).
    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = Some(cancel);
        self
    }
}

fn ensure_not_cancelled(options: &IndexOptions, root: &Path) -> Result<()> {
    match options.cancel.as_ref() {
        Some(token) if token.is_cancelled() => Err(cancelled_error(root)),
        _ => Ok(()),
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
    /// Integration edges attempted (routes/views/ORM resolutions).
    pub edges_integrations: usize,
    pub duration_ms: u64,
    /// Non-fatal per-file failures (path + message).
    pub errors: Vec<String>,
}

/// One parsed file awaiting cross-file edge resolution.
#[derive(Debug, Clone)]
pub struct PendingFile {
    pub path: String,
    pub language: Option<Language>,
    pub symbols: Vec<ExtractedSymbol>,
    pub calls: Vec<CallSite>,
    pub imports: Vec<ImportRef>,
    /// Framework integration facts extracted for this file (WP-E).
    pub integrations: Vec<IntegrationOutput>,
}

/// Index `options.root` into `options.db_path`. Creates the DB and v37 schema
/// on first run; incremental (content-hash) on subsequent runs.
pub fn index_repository(options: &IndexOptions) -> Result<IndexReport> {
    let started = Instant::now();
    let root = trace_core::normalize_abs(&options.root);
    let db_path = trace_core::normalize_abs(&options.db_path);
    ensure_not_cancelled(options, &root)?;

    let store = Store::open(&db_path)?;
    let registry = ParserRegistry::new();
    let walk_options = WalkOptions {
        ignored_dirs: options.ignored_dirs.clone(),
        max_file_bytes: options.max_file_bytes,
        filter: options.filter.clone(),
        cancel: options.cancel.clone(),
    };
    let WalkReport {
        files: walked,
        complete: walk_complete,
        errors: walk_errors,
        oversized: _,
    } = walk_repo_report(&root, &walk_options)?;
    ensure_not_cancelled(options, &root)?;

    let mut report = new_report(&root, &db_path);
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
        #[cfg(test)]
        PRUNE_PATH_PROJECTION_LOADS.with(|loads| loads.set(loads.get() + 1));
        for path in store.list_file_paths()? {
            ensure_not_cancelled(options, &root)?;
            if !walked_paths.contains(path.as_str()) && store.delete_file(&path)? {
                report.files_removed += 1;
            }
        }
    } else {
        report
            .errors
            .push("walk incomplete: skipped pruning of files absent from the walk".to_string());
    }

    let integrations = ProjectIntegrations::detect(&root, &walked);
    let existing = load_existing_files(&store)?;

    let mut had_pending = false;
    if !walked.is_empty() {
        had_pending = index_candidates(
            &store,
            &registry,
            &integrations,
            &root,
            &walked,
            &existing,
            options,
            &mut report,
        )?;
    }
    ensure_not_cancelled(options, &root)?;
    run_web_integrations_if_needed(&store, &root, &mut report, !had_pending, None)?;
    ensure_not_cancelled(options, &root)?;
    stamp_git_freshness(&store, &root);

    if report.files_indexed + report.files_skipped == 0 && store.list_file_paths()?.is_empty() {
        eprintln!(
            "warning: Indexed 0 files in {}: no supported source file matched the project's include/exclude patterns. Check them in the config, or run `trace-mcp add --force` to regenerate them.",
            root.display()
        );
    }

    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

/// Best-effort `index_head_sha` / `indexed_at_ms` stamp (mirrors TS
/// `readGitHeadSha`: safe env, 40-hex validation, silently skipped off-git).
fn stamp_git_freshness(store: &Store, root: &Path) {
    let sha = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|sha| {
            sha.len() == 40
                && sha
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        });
    if let Some(sha) = sha {
        let _ = store.set_repo_metadata("index_head_sha", &sha);
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let _ = store.set_repo_metadata("indexed_at_ms", &now_ms.to_string());
}

/// Incremental dirty-set indexing: process only the supplied paths (absolute
/// or repo-relative) without re-walking or re-hashing the rest of the
/// repository. Missing or ineligible dirty paths remove a prior row for
/// exactly that path; every other indexed file is left untouched.
pub fn index_paths<P: AsRef<str>>(options: &IndexOptions, paths: &[P]) -> Result<IndexReport> {
    let started = Instant::now();
    let root = trace_core::normalize_abs(&options.root);
    let db_path = trace_core::normalize_abs(&options.db_path);
    if !root.exists() {
        return Err(TraceError::NotFound(format!(
            "project root does not exist: {}",
            root.display()
        )));
    }
    if !root.is_dir() {
        return Err(TraceError::InvalidInput(format!(
            "project root is not a directory: {}",
            root.display()
        )));
    }

    ensure_not_cancelled(options, &root)?;
    let store = Store::open(&db_path)?;
    let registry = ParserRegistry::new();
    let walk_options = WalkOptions {
        ignored_dirs: options.ignored_dirs.clone(),
        max_file_bytes: options.max_file_bytes,
        filter: options.filter.clone(),
        cancel: options.cancel.clone(),
    };
    let mut report = new_report(&root, &db_path);

    let mut requested: Vec<String> = paths
        .iter()
        .filter_map(|raw| dirty_relative_path(&root, raw.as_ref()))
        .collect();
    requested.sort();
    requested.dedup();

    let requested_rows = store.get_files_by_paths(&requested)?;
    let mut candidates: Vec<WalkedFile> = Vec::new();
    let mut deep_fallback_enabled: Option<bool> = None;
    for rel in &requested {
        ensure_not_cancelled(options, &root)?;
        if let Some(filter) = walk_options.filter.as_deref() {
            if !filter.allows_file_direct(rel) {
                let allowed = filter.is_deep_candidate(rel)
                    && *deep_fallback_enabled
                        .get_or_insert_with(|| !check_rooted_match_at_root(&root, &walk_options));
                if !allowed {
                    if requested_rows.contains_key(rel) && store.delete_file(rel)? {
                        report.files_removed += 1;
                    }
                    continue;
                }
            }
        }
        match resolve_dirty_file(&root, rel, &walk_options) {
            DirtyResolution::Candidate(file) => candidates.push(file),
            DirtyResolution::Excluded => {
                // Absent, non-regular, symlinked ancestor/file, hidden/ignored
                // or oversize: a full walk would omit (and prune) exactly this
                // path; never prune others.
                if requested_rows.contains_key(rel) && store.delete_file(rel)? {
                    report.files_removed += 1;
                }
            }
            DirtyResolution::StatFailed(message) => {
                // Transient/permission stat failure: preserve the existing row
                // instead of treating it as deleted (walk_complete guard).
                report.files_failed += 1;
                report.errors.push(message);
            }
        }
    }

    // Only the dirty candidate rows are needed by the candidate gate and
    // extraction's content-hash check; never materialize the whole files table.
    let candidate_paths: Vec<String> = candidates
        .iter()
        .map(|file| file.relative_path.clone())
        .collect();
    let existing = store.get_existing_file_meta_by_paths(&candidate_paths)?;

    // Detection flags from the indexed rows (after any pruning above) plus the
    // dirty candidates that are not persisted yet. Avoids cloning every known
    // path just to scan for `.vue` / `.blade.php` / Prisma markers.
    let mut has_vue_file = store.has_file_with_suffix(".vue")?;
    let mut has_blade_file = store.has_file_with_suffix(".blade.php")?;
    let mut has_prisma_schema =
        store.has_file_path("prisma/schema.prisma")? || store.has_file_path("schema.prisma")?;
    for file in &candidates {
        let rel = file.relative_path.as_str();
        if rel.ends_with(".vue") {
            has_vue_file = true;
        }
        if rel.ends_with(".blade.php") {
            has_blade_file = true;
        }
        if rel == "prisma/schema.prisma" || rel == "schema.prisma" {
            has_prisma_schema = true;
        }
    }
    let integrations = ProjectIntegrations::detect_from_flags(
        &root,
        has_vue_file,
        has_blade_file,
        has_prisma_schema,
    );

    let mut had_pending = false;
    if !candidates.is_empty() {
        had_pending = index_candidates(
            &store,
            &registry,
            &integrations,
            &root,
            &candidates,
            &existing,
            options,
            &mut report,
        )?;
    }
    ensure_not_cancelled(options, &root)?;
    run_web_integrations_if_needed(
        &store,
        &root,
        &mut report,
        !had_pending,
        Some(requested.as_slice()),
    )?;
    ensure_not_cancelled(options, &root)?;
    stamp_git_freshness(&store, &root);

    if report.files_indexed == 0 && store.list_file_paths()?.is_empty() {
        eprintln!(
            "warning: Indexed 0 files in {}: no supported source file matched the project's include/exclude patterns. Check them in the config, or run `trace-mcp add --force` to regenerate them.",
            root.display()
        );
    }

    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

fn new_report(root: &Path, db_path: &Path) -> IndexReport {
    IndexReport {
        root: root.display().to_string(),
        db_path: db_path.display().to_string(),
        ..Default::default()
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static EXISTING_FILES_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static EXISTING_META_PROJECTION_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static PRUNE_PATH_PROJECTION_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

fn load_existing_files(store: &Store) -> Result<HashMap<String, FileRow>> {
    #[cfg(test)]
    EXISTING_FILES_LOADS.with(|loads| loads.set(loads.get() + 1));
    #[cfg(test)]
    EXISTING_META_PROJECTION_LOADS.with(|loads| loads.set(loads.get() + 1));
    store.load_existing_file_meta()
}

/// Normalize a dirty-set path to a repo-relative forward-slash path. Absolute
/// paths are accepted when they lie inside `root`; paths escaping `root` are
/// ignored.
fn dirty_relative_path(root: &Path, raw: &str) -> Option<String> {
    let cleaned = if raw.contains('\\') {
        raw.replace('\\', "/")
    } else {
        raw.to_string()
    };
    if cleaned.is_empty() {
        return None;
    }
    let path = Path::new(&cleaned);
    let absolute = if path.is_absolute() {
        trace_core::normalize_abs(path)
    } else {
        trace_core::normalize_abs(&root.join(path))
    };
    let rel = match absolute.strip_prefix(root) {
        Ok(rel) => rel.to_path_buf(),
        Err(_) => {
            // Registry roots are stored canonically, while callers may pass a
            // symlinked spelling (e.g. /var vs /private/var on macOS). Map the
            // raw path relative to the canonical root without canonicalizing
            // components below the root, so symlinked descendant directories
            // remain visible to `resolve_dirty_file` and are rejected there.
            relative_from_canonical_root(root, &absolute)?
        }
    };
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Map an absolute path under a differently-spelled (symlinked) root spelling
/// back to a repo-relative path. Only ancestor prefixes up to the canonical
/// root are canonicalized; descendant components are kept lexical so a
/// symlinked directory inside the repo is not silently rewritten to its target.
fn relative_from_canonical_root(root: &Path, absolute: &Path) -> Option<PathBuf> {
    let canonical_root = std::fs::canonicalize(root).ok()?;
    let mut prefix = PathBuf::new();
    let mut rel = PathBuf::new();
    let mut matched = false;
    for component in absolute.components() {
        if matched {
            match component {
                Component::Normal(part) => rel.push(part),
                Component::CurDir => {}
                _ => return None,
            }
            continue;
        }
        prefix.push(component.as_os_str());
        if std::fs::canonicalize(&prefix).ok().as_deref() == Some(canonical_root.as_path()) {
            matched = true;
        }
    }
    if matched && !rel.as_os_str().is_empty() {
        Some(rel)
    } else {
        None
    }
}

/// Resolution of a dirty-set path against the walker's eligibility rules.
enum DirtyResolution {
    /// Regular, non-symlink file that `walk_repo` would include.
    Candidate(WalkedFile),
    /// Known exclusion or definitive absence: a complete walk would omit this
    /// path, so an existing row for exactly this path may be pruned.
    Excluded,
    /// Non-NotFound stat failure (permissions/transient I/O): keep existing
    /// rows untouched and surface the error, mirroring the incomplete-walk
    /// pruning guard.
    StatFailed(String),
}

/// Materialize one dirty path as a walk-equivalent file candidate. Rejects
/// hidden/ignored paths, oversize files, non-regular entries, and any path
/// traversing a symlinked ancestor directory (matching `walk_repo`, which does
/// not follow directory or file symlinks).
fn resolve_dirty_file(root: &Path, rel: &str, walk_options: &WalkOptions) -> DirtyResolution {
    let parts: Vec<&str> = rel.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return DirtyResolution::Excluded;
    }
    let last = parts.len() - 1;
    for (index, part) in parts.iter().enumerate() {
        if *part == "." || *part == ".." || part.starts_with('.') {
            return DirtyResolution::Excluded;
        }
        if index != last && walk_options.ignored_dirs.iter().any(|dir| dir == part) {
            return DirtyResolution::Excluded;
        }
    }

    let mut current = root.to_path_buf();
    let mut size = 0u64;
    let mut mtime_ms = None;
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        let is_last = index == last;
        let metadata = match std::fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return DirtyResolution::Excluded;
            }
            Err(err) => return DirtyResolution::StatFailed(format!("{rel}: stat failed: {err}")),
        };
        if metadata.file_type().is_symlink() {
            return DirtyResolution::Excluded;
        }
        if is_last {
            if !metadata.file_type().is_file() || metadata.len() > walk_options.max_file_bytes {
                return DirtyResolution::Excluded;
            }
            size = metadata.len();
            mtime_ms = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis() as i64);
        } else if !metadata.file_type().is_dir() {
            return DirtyResolution::Excluded;
        }
    }

    DirtyResolution::Candidate(WalkedFile {
        relative_path: parts.join("/"),
        size,
        mtime_ms,
    })
}

/// Worker-pool extraction outcome for one file. Produced off the main thread
/// (read, hash, UTF-8 check, parse, integration extraction); persistence is
/// applied on the main thread in walk order.
enum FileOutcome {
    /// Extension neither parsed nor handled by an integration.
    UnsupportedExtension,
    /// Unchanged content hash without a pending edge-resolution marker.
    Skipped,
    /// `parse_file_with_meta` returned `Ok(None)` (no plugin handled it).
    UnsupportedParser,
    /// Read, UTF-8 or parse failure (message already formatted for `errors`).
    Failed(String),
    /// File handled by integration-only ingestion (no parser symbols).
    IntegrationOnly {
        language: &'static str,
        content_hash: String,
        byte_length: usize,
        integrations: Vec<IntegrationOutput>,
    },
    /// Parsed file ready for `persist_extracted_file`. Symbol offsets are
    /// already converted to the schema-v37 UTF-16 convention so the full
    /// source text can be dropped immediately after extraction.
    Parsed {
        extracted: Box<ExtractedFile>,
        integrations: Vec<IntegrationOutput>,
    },
}

#[derive(Clone, Copy)]
struct PlannedTask {
    index: usize,
    parse_supported: bool,
    integration_only_lang: Option<&'static str>,
}

#[cfg(test)]
thread_local! {
    /// Test-only counters proving the stat gate skips file reads and SHA-256
    /// hashing. Thread-local so each serial test observes its own extraction
    /// (tests that assert them run with `threads(1)`).
    pub(crate) static EXTRACT_READS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static EXTRACT_HASHES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_extract_io_counters() {
    EXTRACT_READS.with(|count| count.set(0));
    EXTRACT_HASHES.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn extract_io_counts() -> (usize, usize) {
    (
        EXTRACT_READS.with(std::cell::Cell::get),
        EXTRACT_HASHES.with(std::cell::Cell::get),
    )
}

#[cfg(test)]
fn bump_extract_reads() {
    EXTRACT_READS.with(|count| count.set(count.get() + 1));
}

#[cfg(test)]
fn bump_extract_hashes() {
    EXTRACT_HASHES.with(|count| count.set(count.get() + 1));
}

/// Resolve the extraction worker count: explicit option, then env
/// (`TRACE_INDEX_THREADS`, `TRACE_MCP_WORKERS`, `RAYON_NUM_THREADS`), then
/// `min(available_parallelism, 8)`. `0` from option/`TRACE_*` keeps the
/// pipeline single-threaded.
fn resolve_thread_count(options: &IndexOptions) -> usize {
    if let Some(threads) = options.threads {
        return threads.max(1);
    }
    for key in ["TRACE_INDEX_THREADS", "TRACE_MCP_WORKERS"] {
        if let Ok(raw) = std::env::var(key) {
            if let Ok(parsed) = raw.trim().parse::<usize>() {
                return parsed.max(1);
            }
        }
    }
    if let Ok(raw) = std::env::var("RAYON_NUM_THREADS") {
        if let Ok(parsed) = raw.trim().parse::<usize>() {
            if parsed > 0 {
                return parsed;
            }
        }
    }
    std::thread::available_parallelism()
        .map(|threads| threads.get())
        .unwrap_or(1)
        .clamp(1, 8)
}

#[allow(clippy::too_many_arguments)]
fn extract_file_outcome(
    file: &WalkedFile,
    root: &Path,
    parse_supported: bool,
    integration_only_lang: Option<&'static str>,
    existing: Option<&FileRow>,
    force: bool,
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
) -> FileOutcome {
    let rel = file.relative_path.as_str();
    if !parse_supported && integration_only_lang.is_none() {
        return FileOutcome::UnsupportedExtension;
    }

    // Stat gate: the stored mtime+size matching the walk metadata (and a
    // present content hash, no pending edge-resolution marker) proves the
    // file is unchanged, so skip it without reading or SHA-256 hashing it.
    // Anything else — missing row, missing metadata, stat drift, force,
    // pending resolution — falls through to read+hash below, which keeps its
    // own hash comparison for the mtime-drifted-but-identical case.
    if !force {
        if let Some(existing) = existing {
            if stat_proves_unchanged(file, existing) {
                return FileOutcome::Skipped;
            }
        }
    }

    #[cfg(test)]
    bump_extract_reads();
    let bytes = match std::fs::read(file.absolute(root)) {
        Ok(bytes) => bytes,
        Err(err) => return FileOutcome::Failed(format!("{rel}: read failed: {err}")),
    };
    #[cfg(test)]
    bump_extract_hashes();
    let content_hash = sha256_hex(&bytes);
    let byte_length = bytes.len();

    if !force {
        if let Some(existing) = existing {
            // A file whose previous indexing pass was interrupted between
            // persist and edge resolution carries a pending-resolution
            // marker; re-process it instead of skipping on hash match.
            if existing.content_hash.as_deref() == Some(content_hash.as_str())
                && !needs_edge_resolution(existing)
            {
                return FileOutcome::Skipped;
            }
        }
    }

    // Strict UTF-8: tree-sitter offsets and `get_symbol`'s disk slice are
    // only consistent when the indexed text is the exact file bytes.
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return FileOutcome::Failed(format!("{rel}: invalid UTF-8")),
    };
    let parsed_language = trace_parse::util::language_from_path(rel);
    let language_name = parsed_language
        .map(|language| language.as_str())
        .or(integration_only_lang);
    let integration_outputs = integrations.extract_file(rel, language_name, &text);

    if !parse_supported {
        return FileOutcome::IntegrationOnly {
            language: integration_only_lang.unwrap_or("unknown"),
            content_hash,
            byte_length,
            integrations: integration_outputs,
        };
    }

    match registry.parse_file_with_meta(rel, &text, content_hash.clone(), byte_length) {
        Ok(Some(mut extracted)) => {
            // Convert tree-sitter UTF-8 byte offsets to UTF-16 here (on the
            // extraction worker, single sorted scan) so `text` can be dropped
            // immediately and bulk persistence never needs the source.
            // ASCII text has identical UTF-8 and UTF-16 offsets, so skip the
            // map (and its Vec/HashMap allocations) unless non-ASCII exists.
            if !text.is_ascii() {
                let offset_map = utf8_to_utf16_offset_map(
                    &text,
                    extracted
                        .symbols
                        .iter()
                        .flat_map(|sym| [sym.byte_start, sym.byte_end]),
                );
                for sym in &mut extracted.symbols {
                    sym.byte_start = *offset_map.get(&sym.byte_start).unwrap_or(&sym.byte_start);
                    sym.byte_end = *offset_map.get(&sym.byte_end).unwrap_or(&sym.byte_end);
                }
            }
            FileOutcome::Parsed {
                extracted: Box::new(extracted),
                integrations: integration_outputs,
            }
        }
        Ok(None) => FileOutcome::UnsupportedParser,
        Err(err) => {
            // A parser failure on a file handled by an integration (e.g. Blade
            // templates parsed as PHP) still persists integration facts via
            // integration-only ingestion; other parse failures stay failures.
            let fallback_language = integration_only_lang.or(if integration_outputs.is_empty() {
                None
            } else {
                language_name
            });
            if let Some(language) = fallback_language {
                FileOutcome::IntegrationOnly {
                    language,
                    content_hash,
                    byte_length,
                    integrations: integration_outputs,
                }
            } else {
                FileOutcome::Failed(format!("{rel}: parse failed: {err}"))
            }
        }
    }
}

/// Files committed per chunk transaction by [`persist_planned`] (mirrors TS
/// `PERSIST_WRITE_CHUNK`). Individual files remain isolated by savepoints so a
/// failing file rolls back alone and its error lands in `IndexReport.errors`
/// in input order, exactly as with per-file transactions.
const PERSIST_WRITE_CHUNK: usize = 50;

/// True when the on-disk stat fields stored in `files` prove the file is
/// unchanged (mirrors TS `isUnchangedByStat`; conservative — anything
/// unexpected counts as a candidate).
///
/// Caveat (shared with the TS prefilter): `mtime_ms` is truncated to
/// milliseconds, so a rewrite within the same millisecond that also keeps the
/// byte size is indistinguishable from "unchanged" without reading. A
/// same-millisecond rewrite that changes the size is still caught.
fn unchanged_by_stat(file: &WalkedFile, existing: &FileRow) -> bool {
    let Some(stored_mtime) = existing.mtime_ms else {
        return false;
    };
    if file.mtime_ms != Some(stored_mtime) {
        return false;
    }
    match existing.byte_length {
        Some(len) => len == file.size as i64,
        None => true,
    }
}

/// True when the indexing gate can emit [`FileOutcome::Skipped`] without
/// reading or hashing: stat matches, a content hash is stored (legacy rows
/// without one are re-hashed/re-extracted), and no interrupted edge-resolution
/// marker forces reprocessing.
fn stat_proves_unchanged(file: &WalkedFile, existing: &FileRow) -> bool {
    existing.content_hash.is_some()
        && unchanged_by_stat(file, existing)
        && !needs_edge_resolution(existing)
}

/// Count files the incremental gate will actually send through extraction,
/// mirroring TS TRA-1536/TRA-1541 (`useFtsRebuild` sized by candidates, not
/// the whole walk). Unsupported extensions (neither parser- nor
/// integration-supported) are never extracted and do not count; `force` keeps
/// every indexable walked file a candidate.
fn candidate_count(
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    planned: &[PlannedTask],
    force: bool,
) -> usize {
    planned
        .iter()
        .filter(|task| {
            if !task.parse_supported && task.integration_only_lang.is_none() {
                return false;
            }
            if force {
                return true;
            }
            let file = &files[task.index];
            match existing.get(&file.relative_path) {
                None => true,
                Some(row) => !stat_proves_unchanged(file, row),
            }
        })
        .count()
}

fn apply_outcome(
    store: &Store,
    file: &WalkedFile,
    outcome: FileOutcome,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
) {
    if let FileOutcome::UnsupportedExtension = &outcome {
        report.files_unsupported += 1;
        return;
    }
    let rel = file.relative_path.as_str();
    report.files_scanned += 1;
    match outcome {
        FileOutcome::UnsupportedExtension => {}
        FileOutcome::Skipped => report.files_skipped += 1,
        FileOutcome::UnsupportedParser => report.files_unsupported += 1,
        FileOutcome::Failed(message) => {
            report.files_failed += 1;
            report.errors.push(message);
        }
        FileOutcome::IntegrationOnly {
            language,
            content_hash,
            byte_length,
            integrations,
        } => {
            let persisted = store.with_savepoint(|s| {
                persist::ensure_integration_file(
                    s,
                    rel,
                    language,
                    &content_hash,
                    byte_length,
                    file.mtime_ms,
                )
            });
            match persisted {
                Ok(_) => {
                    report.files_indexed += 1;
                    pending.push(PendingFile {
                        path: rel.to_string(),
                        language: None,
                        symbols: Vec::new(),
                        calls: Vec::new(),
                        imports: Vec::new(),
                        integrations,
                    });
                }
                Err(err) => {
                    report.files_failed += 1;
                    report.errors.push(format!("{rel}: persist failed: {err}"));
                }
            }
        }
        FileOutcome::Parsed {
            extracted,
            integrations,
        } => {
            let persisted =
                store.with_savepoint(|s| s.persist_extracted_file(&extracted, file.mtime_ms));
            match persisted {
                Ok(_) => {
                    report.files_indexed += 1;
                    let ExtractedFile {
                        path,
                        language,
                        mut symbols,
                        calls,
                        imports,
                        ..
                    } = *extracted;
                    report.symbols_indexed += symbols.len();
                    // Edge resolution only needs each caller symbol's id (valid
                    // `caller_index` probes and `symbol_id`). Drop names, kinds,
                    // signatures and metadata now so pending files stay small.
                    strip_symbol_payload(&mut symbols);
                    pending.push(PendingFile {
                        path,
                        language: Some(language),
                        symbols,
                        calls,
                        imports,
                        integrations,
                    });
                }
                Err(err) => {
                    report.files_failed += 1;
                    report.errors.push(format!("{rel}: persist failed: {err}"));
                }
            }
        }
    }
}

/// Clear the parsed metadata of symbols already persisted to SQLite while
/// keeping each symbol's `symbol_id` and the vector's index alignment with
/// `CallSite::caller_index` for edge resolution.
fn strip_symbol_payload(symbols: &mut [ExtractedSymbol]) {
    for symbol in symbols {
        symbol.name = String::new();
        symbol.kind = String::new();
        symbol.fqn = None;
        symbol.parent_index = None;
        symbol.signature = None;
        symbol.metadata = None;
    }
}

/// Apply buffered outcomes in input order. Consecutive persistable files share
/// one `BEGIN IMMEDIATE` transaction (each isolated by a savepoint in
/// `apply_outcome`); parse/skip outcomes update the report in place and never
/// open a transaction on their own.
fn flush_outcomes(
    store: &Store,
    files: &[WalkedFile],
    buffered: &mut Vec<(usize, FileOutcome)>,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
) -> Result<()> {
    if buffered.is_empty() {
        return Ok(());
    }
    let items = std::mem::take(buffered);
    let needs_transaction = items.iter().any(|(_, outcome)| {
        matches!(
            outcome,
            FileOutcome::Parsed { .. } | FileOutcome::IntegrationOnly { .. }
        )
    });
    if needs_transaction {
        store.with_transaction(|s| {
            for (index, outcome) in items {
                apply_outcome(s, &files[index], outcome, report, pending);
            }
            Ok(())
        })
    } else {
        for (index, outcome) in items {
            apply_outcome(store, &files[index], outcome, report, pending);
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn persist_planned(
    store: &Store,
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    planned: &[PlannedTask],
    root: &Path,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
) -> Result<()> {
    let threads = resolve_thread_count(options);
    let mut buffered: Vec<(usize, FileOutcome)> =
        Vec::with_capacity(PERSIST_WRITE_CHUNK.min(planned.len()));
    if threads <= 1 || planned.len() <= 1 {
        for task in planned {
            ensure_not_cancelled(options, root)?;
            let file = &files[task.index];
            let outcome = extract_file_outcome(
                file,
                root,
                task.parse_supported,
                task.integration_only_lang,
                existing.get(&file.relative_path),
                options.force,
                registry,
                integrations,
            );
            buffered.push((task.index, outcome));
            if buffered.len() >= PERSIST_WRITE_CHUNK {
                flush_outcomes(store, files, &mut buffered, report, pending)?;
            }
        }
    } else {
        run_parallel_extraction(
            store,
            registry,
            integrations,
            files,
            existing,
            options,
            planned,
            root,
            report,
            pending,
            &mut buffered,
            threads,
        )?;
    }
    ensure_not_cancelled(options, root)?;
    flush_outcomes(store, files, &mut buffered, report, pending)
}

type PanicPayload = Box<dyn std::any::Any + Send + 'static>;

#[cfg(test)]
thread_local! {
    /// Test hook fired after the first bulk-path extraction batch and before
    /// the write transaction opens (used to prove the write lock is not held
    /// while files are read/parsed).
    static AFTER_BULK_EXTRACTION_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
    /// Test hook fired on the consumer side while a batch is marked in flight
    /// and before it is applied (used to observe overlap with the producer).
    static BEFORE_BULK_APPLY_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_before_bulk_apply_hook() {
    BEFORE_BULK_APPLY_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}

#[cfg(test)]
fn run_after_bulk_extraction_hook() {
    AFTER_BULK_EXTRACTION_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}

#[cfg(test)]
static BULK_PIPELINE_IN_FLIGHT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static BULK_PIPELINE_MAX_IN_FLIGHT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
fn reset_bulk_pipeline_gauge() {
    use std::sync::atomic::Ordering;
    BULK_PIPELINE_IN_FLIGHT.store(0, Ordering::SeqCst);
    BULK_PIPELINE_MAX_IN_FLIGHT.store(0, Ordering::SeqCst);
}

#[cfg(test)]
fn bulk_pipeline_max_in_flight() -> usize {
    use std::sync::atomic::Ordering;
    BULK_PIPELINE_MAX_IN_FLIGHT.load(Ordering::SeqCst)
}

#[cfg(test)]
struct BulkBatchGuard;

#[cfg(test)]
impl BulkBatchGuard {
    fn enter() -> Self {
        use std::sync::atomic::Ordering;
        let current = BULK_PIPELINE_IN_FLIGHT.fetch_add(1, Ordering::SeqCst) + 1;
        BULK_PIPELINE_MAX_IN_FLIGHT.fetch_max(current, Ordering::SeqCst);
        Self
    }
}

#[cfg(test)]
impl Drop for BulkBatchGuard {
    fn drop(&mut self) {
        BULK_PIPELINE_IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(not(test))]
struct BulkBatchGuard;

#[cfg(not(test))]
impl BulkBatchGuard {
    fn enter() -> Self {
        Self
    }
}

/// Extract one bounded batch of planned files (parallel reads/hashing/parsing
/// when `threads > 1`) without touching the database. Parsed outcomes keep
/// UTF-16 offsets and drop full source text, bounding retained memory.
#[allow(clippy::too_many_arguments)]
fn extract_batch(
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    tasks: &[PlannedTask],
    root: &Path,
    threads: usize,
) -> Result<Vec<(usize, std::result::Result<FileOutcome, PanicPayload>)>> {
    let mut outcomes = Vec::with_capacity(tasks.len());
    if threads <= 1 || tasks.len() <= 1 {
        for task in tasks {
            ensure_not_cancelled(options, root)?;
            let file = &files[task.index];
            let outcome = extract_file_outcome(
                file,
                root,
                task.parse_supported,
                task.integration_only_lang,
                existing.get(&file.relative_path),
                options.force,
                registry,
                integrations,
            );
            outcomes.push((task.index, Ok(outcome)));
        }
        return Ok(outcomes);
    }
    let force = options.force;
    let pool = shared_thread_pool(threads)?;
    let raw: Vec<_> = pool.install(|| {
        tasks
            .par_iter()
            .map(|task| {
                let file = &files[task.index];
                let existing_row = existing.get(&file.relative_path);
                catch_unwind(AssertUnwindSafe(|| {
                    extract_file_outcome(
                        file,
                        root,
                        task.parse_supported,
                        task.integration_only_lang,
                        existing_row,
                        force,
                        registry,
                        integrations,
                    )
                }))
            })
            .collect()
    });
    for (task, outcome) in tasks.iter().zip(raw) {
        outcomes.push((task.index, outcome));
    }
    Ok(outcomes)
}

/// Apply one extracted batch in input order, buffering up to
/// `PERSIST_WRITE_CHUNK` outcomes before persisting them.
#[allow(clippy::too_many_arguments)]
fn apply_extracted_batch(
    store: &Store,
    files: &[WalkedFile],
    options: &IndexOptions,
    root: &Path,
    outcomes: Vec<(usize, std::result::Result<FileOutcome, PanicPayload>)>,
    buffered: &mut Vec<(usize, FileOutcome)>,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
) -> Result<()> {
    for (index, outcome) in outcomes {
        ensure_not_cancelled(options, root)?;
        match outcome {
            Ok(outcome) => {
                buffered.push((index, outcome));
                if buffered.len() >= PERSIST_WRITE_CHUNK {
                    flush_outcomes(store, files, buffered, report, pending)?;
                }
            }
            Err(payload) => {
                // Persist outcomes that completed before the panic (same
                // progress as the prior per-outcome apply loop), then resume
                // unwinding.
                flush_outcomes(store, files, buffered, report, pending)?;
                std::panic::resume_unwind(payload);
            }
        }
    }
    Ok(())
}

type ExtractedBatch = Vec<(usize, std::result::Result<FileOutcome, PanicPayload>)>;

fn has_persistable_outcomes(outcomes: &ExtractedBatch) -> bool {
    outcomes.iter().any(|(_, outcome)| {
        matches!(
            outcome,
            Ok(FileOutcome::Parsed { .. } | FileOutcome::IntegrationOnly { .. })
        )
    })
}

/// Chunked bulk-FTS indexing: extract and persist one bounded batch at a time
/// inside a single `with_bulk_fts` transaction. The first batch is extracted
/// before the transaction opens (so the common lock-free extraction contract
/// holds for read/parse work); subsequent batches stream through a bounded
/// one-batch look-ahead pipeline so extraction of batch `k+1` overlaps the
/// persistence of batch `k` without accumulating the whole tree.
///
/// Accepted trade-off: after the first batch, extraction for the remaining
/// batches runs while `with_bulk_fts` holds its `BEGIN IMMEDIATE` write lock.
/// Pre-extracting the entire tree was what caused the O(tree) memory spike, so
/// streaming extraction trades a longer write-lock window on very large repos
/// for bounded memory; other writers rely on the normal `busy_timeout`/retry.
#[allow(clippy::too_many_arguments)]
fn index_bulk_candidates(
    store: &Store,
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    planned: &[PlannedTask],
    root: &Path,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
) -> Result<()> {
    let threads = resolve_thread_count(options);
    let batch_size = threads.saturating_mul(8).max(1);
    let mut buffered: Vec<(usize, FileOutcome)> =
        Vec::with_capacity(PERSIST_WRITE_CHUNK.min(planned.len()));
    let mut batches = planned.chunks(batch_size);
    let mut first_batch = true;
    while let Some(batch) = batches.next() {
        ensure_not_cancelled(options, root)?;
        let outcomes = extract_batch(
            registry,
            integrations,
            files,
            existing,
            options,
            batch,
            root,
            threads,
        )?;
        if first_batch {
            #[cfg(test)]
            run_after_bulk_extraction_hook();
            first_batch = false;
        }
        if !has_persistable_outcomes(&outcomes) {
            // Report-only outcomes (skip/failure/unsupported) need no write
            // transaction; preserving input order keeps error ordering exact.
            apply_extracted_batch(
                store,
                files,
                options,
                root,
                outcomes,
                &mut buffered,
                report,
                pending,
            )?;
            // Report-only outcomes never enter `with_bulk_fts`; flush them
            // now so skipped/failed entries cannot accumulate across batches.
            flush_outcomes(store, files, &mut buffered, report, pending)?;
            continue;
        }
        return store.with_bulk_fts(|s| {
            run_bulk_batch_pipeline(
                s,
                registry,
                integrations,
                files,
                existing,
                options,
                root,
                report,
                pending,
                &mut buffered,
                outcomes,
                batches,
                threads,
            )
        });
    }
    flush_outcomes(store, files, &mut buffered, report, pending)
}

/// Bounded one-batch look-ahead after the first persistable batch: a producer
/// thread extracts remaining batches (through the shared rayon pool) while the
/// calling thread persists the previous batch in input order.
///
/// The rendezvous channel (capacity 0) bounds memory to two batches: the one
/// being persisted and the one being extracted/waited on. `send` only returns
/// once the consumer receives, so the producer starts batch `k+2` only after
/// persistence of batch `k` has finished and batch `k+1` is handed over.
#[allow(clippy::too_many_arguments)]
fn run_bulk_batch_pipeline(
    store: &Store,
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    root: &Path,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
    buffered: &mut Vec<(usize, FileOutcome)>,
    first_outcomes: ExtractedBatch,
    remaining_batches: std::slice::Chunks<'_, PlannedTask>,
    threads: usize,
) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<ExtractedBatch>(0);
    std::thread::scope(|scope| {
        let producer = scope.spawn(move || -> Result<()> {
            for batch in remaining_batches {
                let _gauge = BulkBatchGuard::enter();
                ensure_not_cancelled(options, root)?;
                let outcomes = extract_batch(
                    registry,
                    integrations,
                    files,
                    existing,
                    options,
                    batch,
                    root,
                    threads,
                )?;
                if tx.send(outcomes).is_err() {
                    break;
                }
            }
            Ok(())
        });

        let mut consumer_result: Result<()> = Ok(());
        let mut current_outcomes = Some(first_outcomes);
        loop {
            let outcomes = match current_outcomes.take() {
                Some(outcomes) => outcomes,
                None => match rx.recv() {
                    Ok(outcomes) => outcomes,
                    Err(_) => break,
                },
            };
            let applied = {
                let _gauge = BulkBatchGuard::enter();
                #[cfg(test)]
                run_before_bulk_apply_hook();
                apply_extracted_batch(
                    store, files, options, root, outcomes, buffered, report, pending,
                )
            };
            if let Err(err) = applied {
                consumer_result = Err(err);
                break;
            }
        }
        // Dropping the receiver wakes a producer blocked on `send` so it exits
        // without starting another extraction after a consumer error.
        drop(rx);
        let producer_result = producer
            .join()
            .unwrap_or_else(|payload| std::panic::resume_unwind(payload));
        consumer_result?;
        producer_result?;
        ensure_not_cancelled(options, root)?;
        flush_outcomes(store, files, buffered, report, pending)
    })
}

#[allow(clippy::too_many_arguments)]
fn index_candidates(
    store: &Store,
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    root: &Path,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    report: &mut IndexReport,
) -> Result<bool> {
    ensure_not_cancelled(options, root)?;
    let mut planned = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let parse_supported = registry.supports(&file.relative_path);
        let integration_only_lang = if parse_supported {
            None
        } else {
            integrations.integration_only_language(&file.relative_path)
        };
        planned.push(PlannedTask {
            index,
            parse_supported,
            integration_only_lang,
        });
    }
    ensure_not_cancelled(options, root)?;

    let mut pending: Vec<PendingFile> = Vec::new();
    let use_bulk_fts =
        Store::should_use_bulk_fts(candidate_count(files, existing, &planned, options.force));
    if use_bulk_fts {
        index_bulk_candidates(
            store,
            registry,
            integrations,
            files,
            existing,
            options,
            &planned,
            root,
            report,
            &mut pending,
        )?;
    } else {
        persist_planned(
            store,
            registry,
            integrations,
            files,
            existing,
            options,
            &planned,
            root,
            report,
            &mut pending,
        )?;
    }

    ensure_not_cancelled(options, root)?;
    let had_pending = !pending.is_empty();
    finish_edges(
        store,
        pending,
        root,
        report,
        resolve_thread_count(options),
        options.cancel.as_ref(),
    )?;
    Ok(had_pending)
}

/// Long-lived rayon pool reused across index runs. At most one pool is kept
/// resident (rebuilt only when a different worker count is requested) so
/// changing thread counts cannot accumulate idle worker stacks.
fn shared_thread_pool(threads: usize) -> Result<Arc<rayon::ThreadPool>> {
    type CachedPool = (usize, Arc<rayon::ThreadPool>);
    static POOL: OnceLock<Mutex<Option<CachedPool>>> = OnceLock::new();
    let slot = POOL.get_or_init(|| Mutex::new(None));
    let mut slot = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((cached_threads, pool)) = slot.as_ref() {
        if *cached_threads == threads {
            return Ok(Arc::clone(pool));
        }
    }
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|index| format!("trace-index-{index}"))
            .build()
            .map_err(|err| TraceError::Io(std::io::Error::other(err.to_string())))?,
    );
    let previous = slot.replace((threads, Arc::clone(&pool)));
    drop(slot);
    drop(previous);
    Ok(pool)
}

/// Bounded, ordered extraction pipeline: rayon workers read/hash/parse/
/// integrate one bounded batch of files at a time while the main thread
/// persists each batch strictly in input order (deterministic DB rows, error
/// order and per-file semantics).
///
/// The coordination loop must stay on the calling thread: blocking a rayon
/// worker inside `ThreadPool::scope` prevents its local-deque tasks from being
/// stolen (sleeping workers never pick them up), which deadlocks. Standard
/// parallel iterators use rayon's join/steal machinery instead.
#[allow(clippy::too_many_arguments)]
fn run_parallel_extraction(
    store: &Store,
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    planned: &[PlannedTask],
    root: &Path,
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
    buffered: &mut Vec<(usize, FileOutcome)>,
    threads: usize,
) -> Result<()> {
    let batch_size = threads.saturating_mul(4).max(1);
    let force = options.force;
    let pool = shared_thread_pool(threads)?;

    for batch in planned.chunks(batch_size) {
        ensure_not_cancelled(options, root)?;
        let outcomes: Vec<_> = pool.install(|| {
            batch
                .par_iter()
                .map(|task| {
                    let file = &files[task.index];
                    let existing_row = existing.get(&file.relative_path);
                    catch_unwind(AssertUnwindSafe(|| {
                        extract_file_outcome(
                            file,
                            root,
                            task.parse_supported,
                            task.integration_only_lang,
                            existing_row,
                            force,
                            registry,
                            integrations,
                        )
                    }))
                })
                .collect()
        });
        for (task, outcome) in batch.iter().zip(outcomes) {
            ensure_not_cancelled(options, root)?;
            match outcome {
                Ok(outcome) => {
                    buffered.push((task.index, outcome));
                    if buffered.len() >= PERSIST_WRITE_CHUNK {
                        flush_outcomes(store, files, buffered, report, pending)?;
                    }
                }
                Err(payload) => {
                    // Persist outcomes that completed before the panic (same
                    // progress as the prior per-outcome apply loop), then
                    // resume unwinding.
                    flush_outcomes(store, files, buffered, report, pending)?;
                    std::panic::resume_unwind(payload);
                }
            }
        }
    }
    Ok(())
}

fn finish_edges(
    store: &Store,
    pending: Vec<PendingFile>,
    root: &Path,
    report: &mut IndexReport,
    threads: usize,
    cancel: Option<&CancelToken>,
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    check_cancel(cancel, root)?;
    let (resolve, resolved_paths) = resolve_edges_owned(store, pending, root, threads, cancel)?;
    // Only clear the per-file pending-resolution marker after the edge
    // transaction succeeded, so an interrupted run is retried next time.
    store.clear_edge_resolution_markers(&resolved_paths)?;
    report.edges_calls = resolve.calls_attempted;
    report.edges_imports = resolve.imports_attempted;
    report.edges_integrations = resolve.integrations_attempted;
    report.edges_inserted = resolve.inserted;
    Ok(())
}

/// Web/framework integrations (WP-E2): Pass 1 entities + Pass 2 edges over
/// all indexed files. Runs on source changes (cold index, re-indexed or
/// pruned files) and on detection-input changes (manifest-only edits such
/// as package.json/composer.json, or a failed prior pass whose completion
/// marker was invalidated), while staying a no-op when both are unchanged.
fn run_web_integrations_if_needed(
    store: &Store,
    root: &Path,
    report: &mut IndexReport,
    pending_empty: bool,
    dirty_paths: Option<&[String]>,
) -> Result<()> {
    let web_detection_changed = if pending_empty && report.files_removed == 0 {
        crate::integrations_web::detection_inputs_changed(root, store)?
    } else {
        false
    };
    if !pending_empty || report.files_removed > 0 || web_detection_changed {
        let integration_edges = match dirty_paths {
            Some(paths) if !web_detection_changed => {
                crate::integrations_web::run_web_integrations_scoped(root, store, paths)?
            }
            _ => crate::integrations_web::run_web_integrations(root, store)?,
        };
        report.edges_inserted += integration_edges;
    }
    Ok(())
}

/// True when `files.metadata` carries the pending-edge-resolution marker set
/// by `Store::persist_extracted_file`.
fn needs_edge_resolution(file: &FileRow) -> bool {
    file.metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
        .and_then(|value| value.get("needsEdgeResolution")?.as_bool())
        .unwrap_or(false)
}

/// Edge-resolution counters for one [`resolve_edges`] pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveOutcome {
    pub calls_attempted: usize,
    pub imports_attempted: usize,
    pub integrations_attempted: usize,
    pub inserted: usize,
}

/// Cap retained ResolveScratch capacities after each resolve pass.
/// Normal incremental edits reuse small buffers; one huge project must not pin
/// its whole symbol/file index capacities on a worker thread forever.
const RESOLVE_RETAIN_BUCKETS: usize = 256;
const RESOLVE_RETAIN_BUCKET_ENTRIES: usize = 256;
const RESOLVE_RETAIN_EDGES: usize = 1024;
const RESOLVE_RETAIN_FILE_PATHS: usize = 1024;

/// Per-thread reusable buffers for [`resolve_edges`].
///
/// Every collection is cleared before use, and string-bearing buffers are
/// cleared again before returning so no project data survives across calls.
/// Capacities are capped by [`ResolveScratch::trim_retained`] after every pass
/// so a single large project cannot retain unbounded heap on this thread.
#[derive(Default)]
struct ResolveScratch {
    /// Pooled candidate buckets holding indices into the symbol table snapshot.
    buckets: Vec<Vec<usize>>,
    file_paths: HashSet<String>,
    edges: Vec<EdgeSpec>,
}

impl ResolveScratch {
    /// Clear contents and bound retained capacities after a resolve pass
    /// (including early errors/panics caught by the caller).
    fn trim_retained(&mut self) {
        for bucket in &mut self.buckets {
            bucket.clear();
            if bucket.capacity() > RESOLVE_RETAIN_BUCKET_ENTRIES {
                bucket.shrink_to(RESOLVE_RETAIN_BUCKET_ENTRIES);
            }
        }
        if self.buckets.len() > RESOLVE_RETAIN_BUCKETS {
            self.buckets.truncate(RESOLVE_RETAIN_BUCKETS);
        }
        if self.buckets.capacity() > RESOLVE_RETAIN_BUCKETS {
            self.buckets.shrink_to(RESOLVE_RETAIN_BUCKETS);
        }
        self.file_paths.clear();
        if self.file_paths.capacity() > RESOLVE_RETAIN_FILE_PATHS {
            // `HashSet::shrink_to` rounds up to a bucket count; once empty,
            // releasing is the deterministic way to honor the retention cap.
            self.file_paths.shrink_to_fit();
        }
        self.edges.clear();
        if self.edges.capacity() > RESOLVE_RETAIN_EDGES {
            self.edges.shrink_to(RESOLVE_RETAIN_EDGES);
        }
    }
}

thread_local! {
    static RESOLVE_SCRATCH: std::cell::RefCell<ResolveScratch> =
        std::cell::RefCell::new(ResolveScratch::default());
}

/// Resolve cross-file `calls`/`imports`/integration edges for `pending` files
/// already persisted in `store`, loading resolver config (`tsconfig.json` /
/// `jsconfig.json`, `composer.json`, `go.mod`) from `root`.
pub fn resolve_edges(
    store: &Store,
    pending: &[PendingFile],
    root: &Path,
) -> Result<ResolveOutcome> {
    resolve_edges_with_threads(store, pending, root, resolve_edge_threads())
}

fn resolve_edge_threads() -> usize {
    for key in ["TRACE_INDEX_THREADS", "TRACE_MCP_WORKERS"] {
        if let Ok(raw) = std::env::var(key) {
            if let Ok(parsed) = raw.trim().parse::<usize>() {
                return parsed.max(1);
            }
        }
    }
    if let Ok(raw) = std::env::var("RAYON_NUM_THREADS") {
        if let Ok(parsed) = raw.trim().parse::<usize>() {
            if parsed > 0 {
                return parsed;
            }
        }
    }
    std::thread::available_parallelism()
        .map(|threads| threads.get())
        .unwrap_or(1)
        .clamp(1, 8)
}

fn resolve_edges_with_threads(
    store: &Store,
    pending: &[PendingFile],
    root: &Path,
    threads: usize,
) -> Result<ResolveOutcome> {
    resolve_edges_with_threads_cancel(store, pending, root, threads, None)
}

fn resolve_edges_with_threads_cancel(
    store: &Store,
    pending: &[PendingFile],
    root: &Path,
    threads: usize,
    cancel: Option<&CancelToken>,
) -> Result<ResolveOutcome> {
    RESOLVE_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut scratch) => {
            let result =
                resolve_edges_with_scratch(store, pending, root, threads, &mut scratch, cancel);
            scratch.trim_retained();
            result
        }
        // Fallback to fresh local buffers if ever re-entered on this thread.
        Err(_) => resolve_edges_with_scratch(
            store,
            pending,
            root,
            threads,
            &mut ResolveScratch::default(),
            cancel,
        ),
    })
}

/// Snapshot of one indexed symbol needed for call resolution and edge insert.
struct SymbolEntry {
    symbol_id: String,
    name: String,
    node_id: Option<i64>,
}

/// Minimal file row used by edge resolution (full `FileRow` blobs are not
/// needed and would materialize content hashes/metadata on every run).
struct FileEntry {
    id: i64,
    path: String,
    framework_role: Option<String>,
    node_id: Option<i64>,
}

/// Existing integration entity row ids preloaded per file in one table scan,
/// so re-indexing N entity-bearing files does not rescan each entity table N
/// times (the entity tables have no `file_id` index).
#[derive(Default)]
struct EntityRows {
    routes: Vec<i64>,
    components: Vec<i64>,
    migrations: Vec<i64>,
    orm_models: Vec<i64>,
    rn_screens: Vec<i64>,
    associations: bool,
}

/// Small call-resolution snapshots query only the referenced callee names;
/// larger batches fall back to one full scan (cheaper than many `IN` probes).
const SYMBOL_NAME_QUERY_LIMIT: usize = 400;
const LOOKUP_CHUNK: usize = 500;
const EDGE_CLEAR_CHUNK: usize = 400;
const EDGE_INSERT_ROWS: usize = 200;
const PARALLEL_RESOLVE_MIN_WORK: usize = 128;

/// Pending batches up to this size resolve imports and integration edges with
/// scoped lookups (only referenced rows); larger batches keep one full scan
/// per table, which is cheaper for cold/full indexes than many `IN` probes.
const SCOPED_LOOKUP_MAX_PENDING: usize = LOOKUP_CHUNK;

/// Files consumed per resolve/insert chunk on the owned production path.
/// Bounds live symbol snapshots, pending edges and endpoint node maps so peak
/// memory stays flat while the pending batch is drained in input order.
const RESOLVE_CHUNK_FILES: usize = 1000;

#[cfg(test)]
thread_local! {
    pub(crate) static FULL_FILE_ENTRY_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static FULL_SYMBOL_ENTRY_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(crate) static RESOLVE_CHUNK_FILES_OVERRIDE: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    /// `(max chunk files seen, chunk count)` recorded on the owned path.
    pub(crate) static RESOLVE_CHUNK_STATS: std::cell::Cell<(usize, usize)> =
        const { std::cell::Cell::new((0, 0)) };
}

fn resolve_chunk_file_limit() -> usize {
    #[cfg(test)]
    if let Some(limit) = RESOLVE_CHUNK_FILES_OVERRIDE.with(std::cell::Cell::get) {
        return limit.max(1);
    }
    RESOLVE_CHUNK_FILES
}

fn record_resolve_chunk(chunk_len: usize) {
    #[cfg(test)]
    {
        let (max, count) = RESOLVE_CHUNK_STATS.with(std::cell::Cell::get);
        RESOLVE_CHUNK_STATS.with(|stats| stats.set((max.max(chunk_len), count + 1)));
    }
    #[cfg(not(test))]
    let _ = chunk_len;
}

fn load_symbol_entries(
    conn: &rusqlite::Connection,
    pending: &[PendingFile],
) -> Result<Vec<SymbolEntry>> {
    let mut names: HashSet<&str> = HashSet::new();
    for file in pending {
        for call in &file.calls {
            let Some(caller_idx) = call.caller_index else {
                continue;
            };
            if file.symbols.get(caller_idx).is_none() {
                continue;
            }
            names.insert(call.callee.as_str());
        }
    }
    if names.is_empty() {
        return Ok(Vec::new());
    }

    const SELECT: &str = "SELECT s.symbol_id, s.name, n.id FROM symbols s \
        LEFT JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id";
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<SymbolEntry> {
        Ok(SymbolEntry {
            symbol_id: row.get(0)?,
            name: row.get(1)?,
            node_id: row.get(2)?,
        })
    };
    let mut out = Vec::new();
    if names.len() <= SYMBOL_NAME_QUERY_LIMIT {
        let mut name_vec: Vec<&str> = names.into_iter().collect();
        name_vec.sort_unstable();
        for chunk in name_vec.chunks(SYMBOL_NAME_QUERY_LIMIT) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("{SELECT} WHERE s.name IN ({placeholders})");
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), map_row)
                .map_err(TraceError::db)?;
            for row in rows {
                out.push(row.map_err(TraceError::db)?);
            }
        }
    } else {
        #[cfg(test)]
        FULL_SYMBOL_ENTRY_LOADS.with(|loads| loads.set(loads.get() + 1));
        let mut stmt = conn.prepare_cached(SELECT).map_err(TraceError::db)?;
        let rows = stmt.query_map([], map_row).map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
    }
    Ok(out)
}

fn load_file_entries(
    conn: &rusqlite::Connection,
    paths: Option<&[&str]>,
) -> Result<Vec<FileEntry>> {
    const SELECT: &str = "SELECT f.id, f.path, f.framework_role, n.id FROM files f \
        LEFT JOIN nodes n ON n.node_type = 'file' AND n.ref_id = f.id";
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<FileEntry> {
        Ok(FileEntry {
            id: row.get(0)?,
            path: row.get(1)?,
            framework_role: row.get(2)?,
            node_id: row.get(3)?,
        })
    };
    let mut out = Vec::new();
    match paths {
        Some(paths) => {
            for chunk in paths.chunks(LOOKUP_CHUNK) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let sql = format!("{SELECT} WHERE f.path IN ({placeholders})");
                let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(chunk.iter().copied()), map_row)
                    .map_err(TraceError::db)?;
                for row in rows {
                    out.push(row.map_err(TraceError::db)?);
                }
            }
        }
        None => {
            #[cfg(test)]
            FULL_FILE_ENTRY_LOADS.with(|loads| loads.set(loads.get() + 1));
            let mut stmt = conn.prepare_cached(SELECT).map_err(TraceError::db)?;
            let rows = stmt.query_map([], map_row).map_err(TraceError::db)?;
            for row in rows {
                out.push(row.map_err(TraceError::db)?);
            }
        }
    }
    Ok(out)
}

/// Existing `files.path` values among `candidates` using chunked indexed
/// `IN` probes on the unique `files(path)` index.
fn query_existing_paths(
    conn: &rusqlite::Connection,
    candidates: &HashSet<String>,
) -> Result<HashSet<String>> {
    let mut out = HashSet::new();
    if candidates.is_empty() {
        return Ok(out);
    }
    let mut sorted: Vec<&str> = candidates.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    for chunk in sorted.chunks(LOOKUP_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT path FROM files WHERE path IN ({placeholders})");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                row.get::<_, String>(0)
            })
            .map_err(TraceError::db)?;
        for row in rows {
            out.insert(row.map_err(TraceError::db)?);
        }
    }
    Ok(out)
}

/// Existing Go files under the referenced package directories. Directory
/// prefixes use the unique `files(path)` index range `[dir/, dir0)`; the
/// root package (`""`) falls back to a top-level scan.
fn query_go_package_paths(
    conn: &rusqlite::Connection,
    dirs: &HashSet<String>,
) -> Result<HashSet<String>> {
    let mut out = HashSet::new();
    if dirs.is_empty() {
        return Ok(out);
    }
    let mut sorted: Vec<&str> = dirs.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    for dir in sorted {
        if dir.is_empty() {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT path FROM files WHERE path LIKE '%.go' AND path NOT LIKE '%/%'",
                )
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(TraceError::db)?;
            for row in rows {
                out.insert(row.map_err(TraceError::db)?);
            }
            continue;
        }
        // `'0'` directly follows `'/'` in ASCII, so `[dir/, dir0)` covers
        // every path under the directory on the `files(path)` index.
        let lower = format!("{dir}/");
        let upper = format!("{dir}0");
        let mut stmt = conn
            .prepare_cached("SELECT path FROM files WHERE path >= ?1 AND path < ?2")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params![lower, upper], |row| {
                row.get::<_, String>(0)
            })
            .map_err(TraceError::db)?;
        for row in rows {
            out.insert(row.map_err(TraceError::db)?);
        }
    }
    Ok(out)
}

/// Lookups referenced by integration edge endpoints in one pending batch.
#[derive(Default)]
struct IntegrationKeys<'a> {
    fqns: HashSet<&'a str>,
    names: HashSet<&'a str>,
    component_tags: HashSet<&'a str>,
    file_paths: HashSet<&'a str>,
}

fn collect_integration_keys_from<'a>(
    outputs: impl Iterator<Item = &'a IntegrationOutput>,
) -> IntegrationKeys<'a> {
    let mut keys = IntegrationKeys::default();
    for output in outputs {
        for edge in &output.edges {
            for endpoint in [&edge.source, &edge.target] {
                match endpoint {
                    Endpoint::SymbolFqn(fqn) => {
                        keys.fqns.insert(fqn.as_str());
                    }
                    Endpoint::SymbolName { name, .. } => {
                        keys.names.insert(name.as_str());
                    }
                    Endpoint::ComponentName(tag) => {
                        keys.component_tags.insert(tag.as_str());
                    }
                    Endpoint::FilePath(path) => {
                        keys.file_paths.insert(path.as_str());
                    }
                    Endpoint::FileCandidates(paths) => {
                        for path in paths {
                            keys.file_paths.insert(path.as_str());
                        }
                    }
                    Endpoint::CurrentFile => {}
                }
            }
        }
    }
    keys
}

fn collect_integration_keys(pending: &[PendingFile]) -> IntegrationKeys<'_> {
    collect_integration_keys_from(pending.iter().flat_map(|file| file.integrations.iter()))
}

/// Compact dedupe for integration edges: interns source/target `NodeRef`s and
/// edge types once per batch, then compares `(source, target, edge_type)` ids
/// instead of allocating two `node_key` strings plus an edge-type clone per
/// candidate edge.
#[derive(Default)]
struct IntegrationDeduper {
    nodes: HashMap<NodeRef, u32>,
    edge_types: HashMap<String, u32>,
    seen: HashSet<(u32, u32, u32)>,
}

impl IntegrationDeduper {
    fn intern_node(&mut self, node: &NodeRef) -> u32 {
        if let Some(&id) = self.nodes.get(node) {
            return id;
        }
        let id = self.nodes.len() as u32;
        self.nodes.insert(node.clone(), id);
        id
    }

    fn intern_edge_type(&mut self, edge_type: &str) -> u32 {
        if let Some(&id) = self.edge_types.get(edge_type) {
            return id;
        }
        let id = self.edge_types.len() as u32;
        self.edge_types.insert(edge_type.to_string(), id);
        id
    }

    /// Returns `true` when the `(source, target, edge_type)` triple is new.
    fn insert(&mut self, spec: &EdgeSpec) -> bool {
        let source = self.intern_node(&spec.source);
        let target = self.intern_node(&spec.target);
        let edge_type = self.intern_edge_type(&spec.edge_type);
        self.seen.insert((source, target, edge_type))
    }
}

fn entity_rows_mut<'a>(
    map: &'a mut HashMap<i64, EntityRows>,
    fid: i64,
    table: &str,
) -> &'a mut Vec<i64> {
    let entry = map.entry(fid).or_default();
    match table {
        "routes" => &mut entry.routes,
        "components" => &mut entry.components,
        "migrations" => &mut entry.migrations,
        "orm_models" => &mut entry.orm_models,
        "rn_screens" => &mut entry.rn_screens,
        _ => unreachable!("unknown entity table"),
    }
}

fn load_preloaded_entities(
    conn: &rusqlite::Connection,
    file_ids: &HashSet<i64>,
) -> Result<HashMap<i64, EntityRows>> {
    let mut out: HashMap<i64, EntityRows> = HashMap::new();
    if file_ids.is_empty() {
        return Ok(out);
    }
    let load_all = file_ids.len() > LOOKUP_CHUNK;
    let ids: Vec<i64> = if load_all {
        Vec::new()
    } else {
        let mut ids: Vec<i64> = file_ids.iter().copied().collect();
        ids.sort_unstable();
        ids
    };
    for table in [
        "routes",
        "components",
        "migrations",
        "orm_models",
        "rn_screens",
    ] {
        if load_all {
            let sql =
                format!("SELECT file_id, id FROM {table} WHERE file_id IS NOT NULL ORDER BY id");
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
                .map_err(TraceError::db)?;
            for row in rows {
                let (fid, id) = row.map_err(TraceError::db)?;
                if file_ids.contains(&fid) {
                    entity_rows_mut(&mut out, fid, table).push(id);
                }
            }
        } else {
            for chunk in ids.chunks(LOOKUP_CHUNK) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let sql = format!(
                    "SELECT file_id, id FROM {table} WHERE file_id IN ({placeholders}) ORDER BY id"
                );
                let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
                let rows = stmt
                    .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                    })
                    .map_err(TraceError::db)?;
                for row in rows {
                    let (fid, id) = row.map_err(TraceError::db)?;
                    entity_rows_mut(&mut out, fid, table).push(id);
                }
            }
        }
    }
    if load_all {
        let mut stmt = conn
            .prepare_cached(
                "SELECT DISTINCT file_id FROM orm_associations WHERE file_id IS NOT NULL ORDER BY file_id",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(TraceError::db)?;
        for row in rows {
            let fid = row.map_err(TraceError::db)?;
            if file_ids.contains(&fid) {
                out.entry(fid).or_default().associations = true;
            }
        }
    } else {
        for chunk in ids.chunks(LOOKUP_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT DISTINCT file_id FROM orm_associations WHERE file_id IN ({placeholders}) ORDER BY file_id"
            );
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let fid = row.map_err(TraceError::db)?;
                out.entry(fid).or_default().associations = true;
            }
        }
    }
    Ok(out)
}

/// Clear one file's integration entity rows using ids preloaded in a single
/// table scan. Mirrors [`persist::clear_integration_entities`] statement order
/// and cascade rules, without re-scanning every entity table per file.
fn clear_preloaded_entities(
    conn: &rusqlite::Connection,
    file_id: i64,
    state: &EntityRows,
) -> Result<()> {
    fn delete_nodes_and_rows(
        conn: &rusqlite::Connection,
        ids: &[i64],
        node_type: &str,
        delete_sql: &str,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut delete_nodes = conn
            .prepare_cached("DELETE FROM nodes WHERE node_type = ?1 AND ref_id = ?2")
            .map_err(TraceError::db)?;
        for id in ids {
            delete_nodes
                .execute(rusqlite::params![node_type, id])
                .map_err(TraceError::db)?;
        }
        let mut delete_rows = conn.prepare_cached(delete_sql).map_err(TraceError::db)?;
        for id in ids {
            delete_rows.execute([id]).map_err(TraceError::db)?;
        }
        Ok(())
    }

    delete_nodes_and_rows(
        conn,
        &state.routes,
        "route",
        "DELETE FROM routes WHERE id = ?1",
    )?;
    delete_nodes_and_rows(
        conn,
        &state.components,
        "component",
        "DELETE FROM components WHERE id = ?1",
    )?;
    delete_nodes_and_rows(
        conn,
        &state.migrations,
        "migration",
        "DELETE FROM migrations WHERE id = ?1",
    )?;
    if !state.orm_models.is_empty() {
        let placeholders = vec!["?"; state.orm_models.len()].join(",");
        let sql = format!(
            "UPDATE orm_associations SET target_model_id = NULL \
             WHERE target_model_id IN ({placeholders})"
        );
        conn.execute(&sql, rusqlite::params_from_iter(state.orm_models.iter()))
            .map_err(TraceError::db)?;
        delete_nodes_and_rows(
            conn,
            &state.orm_models,
            "orm_model",
            "DELETE FROM orm_models WHERE id = ?1",
        )?;
    }
    delete_nodes_and_rows(
        conn,
        &state.rn_screens,
        "rn_screen",
        "DELETE FROM rn_screens WHERE id = ?1",
    )?;
    if state.associations {
        conn.prepare_cached("DELETE FROM orm_associations WHERE file_id = ?1")
            .map_err(TraceError::db)?
            .execute([file_id])
            .map_err(TraceError::db)?;
    }
    Ok(())
}

fn clear_pending_file_edges(conn: &rusqlite::Connection, paths: &[&str]) -> Result<usize> {
    if paths.is_empty() {
        return Ok(0);
    }
    let has_edges: i64 = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM edges)", [], |row| row.get(0))
        .map_err(TraceError::db)?;
    if has_edges == 0 {
        return Ok(0);
    }
    let mut deleted = 0usize;
    for chunk in paths.chunks(EDGE_CLEAR_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "DELETE FROM edges WHERE source_node_id IN ( \
               SELECT n.id FROM nodes n JOIN files f ON f.id = n.ref_id \
               WHERE n.node_type = 'file' AND f.path IN ({placeholders}))"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        deleted += stmt
            .execute(rusqlite::params_from_iter(chunk.iter().copied()))
            .map_err(TraceError::db)?;
    }
    Ok(deleted)
}

fn resolve_calls_for_file<'a>(
    file: &'a PendingFile,
    symbol_refs: &'a [SymbolEntry],
    name_index: &HashMap<&str, usize>,
    buckets: &[Vec<usize>],
) -> Vec<(&'a str, &'a str, &'static str)> {
    if file.calls.is_empty() || symbol_refs.is_empty() {
        return Vec::new();
    }
    let mut file_prefix = String::with_capacity(file.path.len() + 2);
    file_prefix.push_str(&file.path);
    file_prefix.push_str("::");
    let mut out = Vec::new();
    for call in &file.calls {
        let Some(caller_idx) = call.caller_index else {
            continue;
        };
        let Some(caller) = file.symbols.get(caller_idx) else {
            continue;
        };
        let Some(&slot) = name_index.get(call.callee.as_str()) else {
            continue;
        };
        let candidates = &buckets[slot];
        let pos = candidates
            .partition_point(|&index| symbol_refs[index].symbol_id.as_str() < file_prefix.as_str());
        let same_file = candidates.get(pos).copied().filter(|&index| {
            symbol_refs[index]
                .symbol_id
                .starts_with(file_prefix.as_str())
        });
        let (target_index, tier) = if let Some(index) = same_file {
            (index, "ast_resolved")
        } else if candidates.len() == 1 {
            (candidates[0], "ast_inferred")
        } else {
            continue;
        };
        let target = symbol_refs[target_index].symbol_id.as_str();
        if target == caller.symbol_id.as_str() {
            continue;
        }
        out.push((caller.symbol_id.as_str(), target, tier));
    }
    out
}

fn resolve_imports_for_file(
    file: &PendingFile,
    resolvers: &resolvers::ResolverContext<'_>,
) -> Vec<String> {
    if file.imports.is_empty() {
        return Vec::new();
    }
    let language = file.language.map(|language| language.as_str());
    let mut out = Vec::new();
    for import in &file.imports {
        let Some(target) = resolvers.resolve_import(&file.path, language, &import.specifier) else {
            continue;
        };
        if target == file.path {
            continue;
        }
        out.push(target);
    }
    out
}

struct FileResolved<'a> {
    calls: Vec<(&'a str, &'a str, &'static str)>,
    imports: Vec<String>,
}

struct EdgeWriteStmts<'conn> {
    conn: &'conn rusqlite::Connection,
    symbol_row: rusqlite::CachedStatement<'conn>,
    file_row: rusqlite::CachedStatement<'conn>,
    insert_node: rusqlite::CachedStatement<'conn>,
    select_node: rusqlite::CachedStatement<'conn>,
    edge_type_select: rusqlite::CachedStatement<'conn>,
    edge_type_insert: rusqlite::CachedStatement<'conn>,
}

impl<'conn> EdgeWriteStmts<'conn> {
    fn new(conn: &'conn rusqlite::Connection) -> Result<Self> {
        let prep = |sql: &str| conn.prepare_cached(sql).map_err(TraceError::db);
        Ok(Self {
            conn,
            symbol_row: prep(
                "SELECT s.id, n.id FROM symbols s \
                 LEFT JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id \
                 WHERE s.symbol_id = ?1 LIMIT 1",
            )?,
            file_row: prep(
                "SELECT f.id, n.id FROM files f \
                 LEFT JOIN nodes n ON n.node_type = 'file' AND n.ref_id = f.id \
                 WHERE f.path = ?1 LIMIT 1",
            )?,
            insert_node: prep("INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)")?,
            select_node: prep("SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2")?,
            edge_type_select: prep("SELECT id FROM edge_types WHERE name = ?1")?,
            edge_type_insert: prep(
                "INSERT OR IGNORE INTO edge_types (name, category, directed, description) \
                 VALUES (?1, 'core', 1, NULL)",
            )?,
        })
    }

    fn ensure_node(&mut self, node_type: &str, ref_id: i64) -> Result<i64> {
        let changed = self
            .insert_node
            .execute(rusqlite::params![node_type, ref_id])
            .map_err(TraceError::db)?;
        if changed > 0 {
            return Ok(self.conn.last_insert_rowid());
        }
        self.select_node
            .query_row(rusqlite::params![node_type, ref_id], |row| row.get(0))
            .map_err(TraceError::db)
    }

    fn resolve_node<'e, FS, FF>(
        &mut self,
        node: &'e NodeRef,
        lookup_symbol: &FS,
        lookup_file: &FF,
        symbol_cache: &mut HashMap<&'e str, i64>,
        file_cache: &mut HashMap<&'e str, i64>,
    ) -> Result<i64>
    where
        FS: Fn(&str) -> Option<i64>,
        FF: Fn(&str) -> Option<i64>,
    {
        match node {
            NodeRef::Symbol(symbol_id) => {
                let key = symbol_id.as_str();
                if let Some(id) = lookup_symbol(key) {
                    return Ok(id);
                }
                if let Some(id) = symbol_cache.get(key) {
                    return Ok(*id);
                }
                let row: Option<(i64, Option<i64>)> = self
                    .symbol_row
                    .query_row([key], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .map_err(TraceError::db)?;
                let (ref_id, existing) =
                    row.ok_or_else(|| TraceError::NotFound(format!("symbol {symbol_id}")))?;
                let id = match existing {
                    Some(id) => id,
                    None => self.ensure_node("symbol", ref_id)?,
                };
                symbol_cache.insert(key, id);
                Ok(id)
            }
            NodeRef::File(path) => {
                let key = path.as_str();
                if let Some(id) = lookup_file(key) {
                    return Ok(id);
                }
                if let Some(id) = file_cache.get(key) {
                    return Ok(*id);
                }
                let row: Option<(i64, Option<i64>)> = self
                    .file_row
                    .query_row([key], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .map_err(TraceError::db)?;
                let (ref_id, existing) =
                    row.ok_or_else(|| TraceError::NotFound(format!("file {path}")))?;
                let id = match existing {
                    Some(id) => id,
                    None => self.ensure_node("file", ref_id)?,
                };
                file_cache.insert(key, id);
                Ok(id)
            }
        }
    }

    fn edge_type_id<'e>(
        &mut self,
        name: &'e str,
        cache: &mut HashMap<&'e str, i64>,
    ) -> Result<i64> {
        if let Some(id) = cache.get(name) {
            return Ok(*id);
        }
        let existing: Option<i64> = self
            .edge_type_select
            .query_row([name], |row| row.get(0))
            .optional()
            .map_err(TraceError::db)?;
        let id = match existing {
            Some(id) => id,
            None => {
                self.edge_type_insert
                    .execute([name])
                    .map_err(TraceError::db)?;
                self.edge_type_select
                    .query_row([name], |row| row.get(0))
                    .map_err(TraceError::db)?
            }
        };
        cache.insert(name, id);
        Ok(id)
    }
}

fn edge_insert_sql(rows: usize) -> String {
    let mut sql = String::from(
        "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, \
         resolved, metadata, is_cross_ws, resolution_tier, confidence) VALUES ",
    );
    for row in 0..rows {
        if row > 0 {
            sql.push(',');
        }
        sql.push_str("(?,?,?,1,?,0,?,?)");
    }
    sql
}

/// Batched edge insert: resolves node/type ids through snapshots built once for
/// the resolve pass and inserts rows in multi-row `INSERT OR IGNORE` chunks in
/// the same input order as `Store::insert_edges`, preserving ids and counts.
fn insert_edges_batched<FS, FF>(
    store: &Store,
    edges: &[EdgeSpec],
    lookup_symbol: FS,
    lookup_file: FF,
) -> Result<usize>
where
    FS: Fn(&str) -> Option<i64>,
    FF: Fn(&str) -> Option<i64>,
{
    if edges.is_empty() {
        return Ok(0);
    }
    struct ResolvedEdge<'e> {
        source: i64,
        target: i64,
        edge_type: i64,
        metadata: Option<&'e str>,
        tier: &'e str,
        confidence: f64,
    }
    let inserted = store.with_transaction(|s| {
        let conn = s.connection();
        let mut stmts = EdgeWriteStmts::new(conn)?;
        let mut symbol_cache: HashMap<&str, i64> = HashMap::new();
        let mut file_cache: HashMap<&str, i64> = HashMap::new();
        let mut type_cache: HashMap<&str, i64> = HashMap::new();
        let mut rows: Vec<ResolvedEdge<'_>> = Vec::with_capacity(edges.len());
        for edge in edges {
            let source = stmts.resolve_node(
                &edge.source,
                &lookup_symbol,
                &lookup_file,
                &mut symbol_cache,
                &mut file_cache,
            )?;
            let target = stmts.resolve_node(
                &edge.target,
                &lookup_symbol,
                &lookup_file,
                &mut symbol_cache,
                &mut file_cache,
            )?;
            let edge_type = stmts.edge_type_id(edge.edge_type.as_str(), &mut type_cache)?;
            rows.push(ResolvedEdge {
                source,
                target,
                edge_type,
                metadata: edge.metadata.as_deref(),
                tier: edge.resolution_tier.as_str(),
                confidence: edge.confidence.unwrap_or(0.95),
            });
        }
        let mut inserted = 0usize;
        for chunk in rows.chunks(EDGE_INSERT_ROWS) {
            let sql = edge_insert_sql(chunk.len());
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() * 6);
            for row in chunk {
                params.push(&row.source);
                params.push(&row.target);
                params.push(&row.edge_type);
                params.push(&row.metadata);
                params.push(&row.tier);
                params.push(&row.confidence);
            }
            inserted += stmt.execute(params.as_slice()).map_err(TraceError::db)?;
        }
        Ok(inserted)
    })?;
    if inserted > 0 {
        store.invalidate_pagerank_cache();
    }
    Ok(inserted)
}

fn resolve_pending_file_edges<'a>(
    file: &'a PendingFile,
    symbol_entries: &'a [SymbolEntry],
    name_index: &HashMap<&str, usize>,
    buckets: &[Vec<usize>],
    resolver_context: Option<&resolvers::ResolverContext<'_>>,
) -> FileResolved<'a> {
    FileResolved {
        calls: resolve_calls_for_file(file, symbol_entries, name_index, buckets),
        imports: resolver_context
            .map_or_else(Vec::new, |context| resolve_imports_for_file(file, context)),
    }
}

/// Existing `files.id` rows for `paths` using chunked unique-index probes.
fn query_file_ids(conn: &rusqlite::Connection, paths: &[&str]) -> Result<HashSet<i64>> {
    let mut out = HashSet::new();
    for chunk in paths.chunks(LOOKUP_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT id FROM files WHERE path IN ({placeholders})");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                row.get::<_, i64>(0)
            })
            .map_err(TraceError::db)?;
        for row in rows {
            out.insert(row.map_err(TraceError::db)?);
        }
    }
    Ok(out)
}

/// File ids and current framework roles for one pending chunk (no node join:
/// edge endpoints resolve their nodes separately via [`load_edge_endpoint_nodes`]).
fn load_file_roles(conn: &rusqlite::Connection, paths: &[&str]) -> Result<Vec<FileEntry>> {
    let mut out = Vec::new();
    for chunk in paths.chunks(LOOKUP_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT f.id, f.path, f.framework_role FROM files f WHERE f.path IN ({placeholders})"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                Ok(FileEntry {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    framework_role: row.get(2)?,
                    node_id: None,
                })
            })
            .map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
    }
    Ok(out)
}

/// Scoped symbol lookup for one pending chunk: load only symbols whose name
/// is a callee of a call in this chunk. `node_id` stays `None`; endpoint node
/// ids are batch-loaded once the chunk's edge list is final.
fn load_symbol_names_scoped(
    conn: &rusqlite::Connection,
    pending: &[PendingFile],
) -> Result<Vec<SymbolEntry>> {
    let mut names: HashSet<&str> = HashSet::new();
    for file in pending {
        for call in &file.calls {
            let Some(caller_idx) = call.caller_index else {
                continue;
            };
            if file.symbols.get(caller_idx).is_none() {
                continue;
            }
            names.insert(call.callee.as_str());
        }
    }
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut name_vec: Vec<&str> = names.into_iter().collect();
    name_vec.sort_unstable();
    let mut out = Vec::new();
    for chunk in name_vec.chunks(LOOKUP_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql =
            format!("SELECT s.symbol_id, s.name FROM symbols s WHERE s.name IN ({placeholders})");
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                Ok(SymbolEntry {
                    symbol_id: row.get(0)?,
                    name: row.get(1)?,
                    node_id: None,
                })
            })
            .map_err(TraceError::db)?;
        for row in rows {
            out.push(row.map_err(TraceError::db)?);
        }
    }
    Ok(out)
}

/// Graph node ids for every `NodeRef` endpoint referenced by `edges`, loaded
/// in bounded batch queries. Missing rows are absent from the maps so
/// [`insert_edges_batched`] preserves its per-edge error/node-create fallback.
struct EdgeNodeSnapshot<'a> {
    symbols: HashMap<&'a str, Option<i64>>,
    files: HashMap<&'a str, Option<i64>>,
}

fn load_edge_endpoint_nodes<'a>(
    conn: &rusqlite::Connection,
    edges: &'a [EdgeSpec],
) -> Result<EdgeNodeSnapshot<'a>> {
    let mut symbol_ids: HashSet<&'a str> = HashSet::new();
    let mut file_paths: HashSet<&'a str> = HashSet::new();
    for edge in edges {
        for node in [&edge.source, &edge.target] {
            match node {
                NodeRef::Symbol(id) => {
                    symbol_ids.insert(id.as_str());
                }
                NodeRef::File(path) => {
                    file_paths.insert(path.as_str());
                }
            }
        }
    }
    let mut symbols: HashMap<&'a str, Option<i64>> = HashMap::with_capacity(symbol_ids.len());
    if !symbol_ids.is_empty() {
        let mut sorted: Vec<&str> = symbol_ids.iter().copied().collect();
        sorted.sort_unstable();
        for chunk in sorted.chunks(LOOKUP_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT s.symbol_id, n.id FROM symbols s \
                 LEFT JOIN nodes n ON n.node_type = 'symbol' AND n.ref_id = s.id \
                 WHERE s.symbol_id IN ({placeholders})"
            );
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let (symbol_id, node_id) = row.map_err(TraceError::db)?;
                if let Some(key) = symbol_ids.get(symbol_id.as_str()) {
                    symbols.insert(*key, node_id);
                }
            }
        }
    }
    let mut files: HashMap<&'a str, Option<i64>> = HashMap::with_capacity(file_paths.len());
    if !file_paths.is_empty() {
        let mut sorted: Vec<&str> = file_paths.iter().copied().collect();
        sorted.sort_unstable();
        for chunk in sorted.chunks(LOOKUP_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT f.path, n.id FROM files f \
                 LEFT JOIN nodes n ON n.node_type = 'file' AND n.ref_id = f.id \
                 WHERE f.path IN ({placeholders})"
            );
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let (path, node_id) = row.map_err(TraceError::db)?;
                if let Some(key) = file_paths.get(path.as_str()) {
                    files.insert(*key, node_id);
                }
            }
        }
    }
    Ok(EdgeNodeSnapshot { symbols, files })
}

fn insert_resolved_edges(
    store: &Store,
    conn: &rusqlite::Connection,
    edges: &[EdgeSpec],
) -> Result<usize> {
    if edges.is_empty() {
        return Ok(0);
    }
    let snapshot = load_edge_endpoint_nodes(conn, edges)?;
    insert_edges_batched(
        store,
        edges,
        |id| snapshot.symbols.get(id).copied().flatten(),
        |path| snapshot.files.get(path).copied().flatten(),
    )
}

/// Consuming chunked edge resolver used by the production pipeline.
///
/// Processes `pending` in input-order chunks: all entity/role mutations run
/// first (matching the old global transaction order), then each chunk resolves
/// only its own callee/import lookups, inserts its calls/imports edges, and
/// drops the chunk. Integration edges are deferred and inserted last in pending
/// order, so graph ids, edge order, dedupe and counters match the reference
/// resolver exactly while peak memory no longer scales with the full batch.
fn resolve_edges_owned(
    store: &Store,
    pending: Vec<PendingFile>,
    root: &Path,
    threads: usize,
    cancel: Option<&CancelToken>,
) -> Result<(ResolveOutcome, Vec<String>)> {
    check_cancel(cancel, root)?;
    if pending.is_empty() {
        return Ok((ResolveOutcome::default(), Vec::new()));
    }
    let conn = store.connection();

    let mut has_imports = false;
    let mut has_integrations = false;
    let mut has_integration_edges = false;
    let mut unique_paths: Vec<&str> = Vec::with_capacity(pending.len());
    let mut ambiguous_paths = false;
    for file in &pending {
        unique_paths.push(file.path.as_str());
        if file.path.contains("::") {
            ambiguous_paths = true;
        }
        has_imports |= !file.imports.is_empty();
        has_integrations |= !file.integrations.is_empty();
        has_integration_edges |= file
            .integrations
            .iter()
            .any(|output| !output.edges.is_empty());
    }
    unique_paths.sort_unstable();
    let mut write = 0usize;
    let mut has_duplicate_paths = false;
    for read in 0..unique_paths.len() {
        if read > 0 && unique_paths[read] == unique_paths[read - 1] {
            has_duplicate_paths = true;
            continue;
        }
        unique_paths[write] = unique_paths[read];
        write += 1;
    }
    unique_paths.truncate(write);

    // Unique paths without `::` give every file a disjoint symbol_id prefix,
    // so call/import dedupe keys cannot collide across chunks. Keep the global
    // dedupe path for duplicate or ambiguous pending paths.
    if has_duplicate_paths || ambiguous_paths {
        let outcome = resolve_edges_with_threads_cancel(store, &pending, root, threads, cancel)?;
        let resolved_paths = pending.into_iter().map(|file| file.path).collect();
        return Ok((outcome, resolved_paths));
    }

    let resolver_configs = if has_imports {
        Some(resolvers::load_project_resolvers(root))
    } else {
        None
    };

    // Existing entity rows for all pending files, loaded once per table (the
    // entity tables lack a `file_id` index on most tables).
    let pending_file_ids = query_file_ids(conn, &unique_paths)?;
    let mut preloaded_entities = load_preloaded_entities(conn, &pending_file_ids)?;
    drop(pending_file_ids);
    let mut entity_files: HashSet<i64> = preloaded_entities.keys().copied().collect();

    // Clear outgoing file-sourced edges and replace entities/roles for every
    // pending file in one transaction (as the previous all-at-once pass did).
    let chunk_limit = resolve_chunk_file_limit();
    let mut cleared_outgoing_edges = 0usize;
    store.with_transaction(|s| {
        cleared_outgoing_edges = clear_pending_file_edges(s.connection(), &unique_paths)?;
        for entity_chunk in pending.chunks(chunk_limit) {
            check_cancel(cancel, root)?;
            let chunk_paths: Vec<&str> =
                entity_chunk.iter().map(|file| file.path.as_str()).collect();
            let file_entries = load_file_roles(s.connection(), &chunk_paths)?;
            let mut file_lookup: HashMap<&str, (i64, Option<&str>)> =
                HashMap::with_capacity(file_entries.len());
            for entry in &file_entries {
                file_lookup.insert(
                    entry.path.as_str(),
                    (entry.id, entry.framework_role.as_deref()),
                );
            }
            for file in entity_chunk {
                if let Some(&(file_id, current_role)) = file_lookup.get(file.path.as_str()) {
                    if entity_files.contains(&file_id) {
                        if let Some(state) = preloaded_entities.remove(&file_id) {
                            clear_preloaded_entities(s.connection(), file_id, &state)?;
                        } else {
                            persist::clear_integration_entities(s, file_id)?;
                        }
                    }
                    if !file.integrations.is_empty() {
                        let has_new_entities = file.integrations.iter().any(|output| {
                            !output.routes.is_empty()
                                || !output.components.is_empty()
                                || !output.orm_models.is_empty()
                                || !output.orm_associations.is_empty()
                        });
                        persist::persist_entities(s, file_id, &file.integrations)?;
                        if has_new_entities {
                            entity_files.insert(file_id);
                        }
                    }
                    let role = file
                        .integrations
                        .iter()
                        .find_map(|output| output.framework_role.as_deref());
                    if role != current_role {
                        persist::set_framework_role(s, file_id, role)?;
                    }
                }
            }
        }
        Ok(())
    })?;
    if cleared_outgoing_edges > 0 {
        store.invalidate_pagerank_cache();
    }
    drop(unique_paths);
    drop(preloaded_entities);
    drop(entity_files);

    if has_integrations {
        persist::link_orm_associations(store)?;
    }

    let mut calls_attempted = 0usize;
    let mut imports_attempted = 0usize;
    let mut integrations_attempted = 0usize;
    let mut inserted = 0usize;
    let mut resolved_paths: Vec<String> = Vec::with_capacity(pending.len());
    let mut deferred_integrations: Vec<(String, Vec<IntegrationOutput>)> = Vec::new();

    let mut pending_iter = pending.into_iter();
    loop {
        check_cancel(cancel, root)?;
        let chunk: Vec<PendingFile> = pending_iter.by_ref().take(chunk_limit).collect();
        if chunk.is_empty() {
            break;
        }
        record_resolve_chunk(chunk.len());

        let symbol_entries = load_symbol_names_scoped(conn, &chunk)?;
        let mut name_index: HashMap<&str, usize> = HashMap::with_capacity(symbol_entries.len());
        let mut buckets: Vec<Vec<usize>> = Vec::new();
        let mut used_buckets = 0usize;
        for (index, entry) in symbol_entries.iter().enumerate() {
            match name_index.entry(entry.name.as_str()) {
                std::collections::hash_map::Entry::Occupied(occupied) => {
                    buckets[*occupied.get()].push(index);
                }
                std::collections::hash_map::Entry::Vacant(vacant) => {
                    let slot = used_buckets;
                    used_buckets += 1;
                    if slot == buckets.len() {
                        buckets.push(Vec::new());
                    }
                    buckets[slot].push(index);
                    vacant.insert(slot);
                }
            }
        }
        for bucket in &mut buckets[..used_buckets] {
            if bucket.len() > 1 {
                bucket.sort_unstable_by(|a, b| {
                    symbol_entries[*a]
                        .symbol_id
                        .cmp(&symbol_entries[*b].symbol_id)
                });
            }
        }

        // Chunk-local import file set: only candidate paths probed by this
        // chunk's imports are queried, giving identical existence answers to
        // the full indexed file set for every import in the chunk.
        let chunk_has_imports = chunk.iter().any(|file| !file.imports.is_empty());
        let chunk_file_set = if chunk_has_imports {
            let mut candidate_paths: HashSet<String> = HashSet::new();
            let mut go_dirs: HashSet<String> = HashSet::new();
            if let Some((ts, php, go)) = resolver_configs.as_ref() {
                for file in &chunk {
                    if file.imports.is_empty() {
                        continue;
                    }
                    let language = file.language.map(|language| language.as_str());
                    for import in &file.imports {
                        resolvers::collect_import_lookup(
                            &file.path,
                            language,
                            &import.specifier,
                            ts,
                            php,
                            go,
                            &mut candidate_paths,
                            &mut go_dirs,
                        );
                    }
                }
            }
            let mut existing = query_existing_paths(conn, &candidate_paths)?;
            existing.extend(query_go_package_paths(conn, &go_dirs)?);
            Some(existing)
        } else {
            None
        };
        let resolver_context = match (&chunk_file_set, resolver_configs.as_ref()) {
            (Some(files), Some((ts, php, go))) => {
                Some(resolvers::ResolverContext::new(files, ts, php, go))
            }
            _ => None,
        };

        let work_items: usize = chunk
            .iter()
            .map(|file| file.calls.len() + file.imports.len())
            .sum();
        let parallel = threads > 1 && chunk.len() > 1 && work_items >= PARALLEL_RESOLVE_MIN_WORK;
        let results: Vec<FileResolved<'_>> = if parallel {
            let pool = shared_thread_pool(threads)?;
            pool.install(|| {
                chunk
                    .par_iter()
                    .map(|file| {
                        resolve_pending_file_edges(
                            file,
                            &symbol_entries,
                            &name_index,
                            &buckets,
                            resolver_context.as_ref(),
                        )
                    })
                    .collect()
            })
        } else {
            chunk
                .iter()
                .map(|file| {
                    resolve_pending_file_edges(
                        file,
                        &symbol_entries,
                        &name_index,
                        &buckets,
                        resolver_context.as_ref(),
                    )
                })
                .collect()
        };
        check_cancel(cancel, root)?;

        let mut edges: Vec<EdgeSpec> = Vec::new();
        let mut seen_calls: HashSet<(&str, &str)> = HashSet::new();
        let mut seen_imports: HashSet<(&str, &str)> = HashSet::new();
        for (file, resolved) in chunk.iter().zip(results.iter()) {
            for &(caller, target, tier) in &resolved.calls {
                if !seen_calls.insert((caller, target)) {
                    continue;
                }
                calls_attempted += 1;
                let mut edge = EdgeSpec::new(
                    NodeRef::Symbol(caller.to_owned()),
                    NodeRef::Symbol(target.to_owned()),
                    "calls",
                )
                .with_tier(tier);
                if tier == "ast_inferred" {
                    edge.confidence = Some(0.7);
                }
                edges.push(edge);
            }
            for target in &resolved.imports {
                if !seen_imports.insert((file.path.as_str(), target.as_str())) {
                    continue;
                }
                imports_attempted += 1;
                edges.push(EdgeSpec::new(
                    NodeRef::File(file.path.clone()),
                    NodeRef::File(target.clone()),
                    "imports",
                ));
            }
        }
        inserted += insert_resolved_edges(store, conn, &edges)?;

        for file in chunk {
            let PendingFile {
                path, integrations, ..
            } = file;
            if integrations.iter().any(|output| !output.edges.is_empty()) {
                deferred_integrations.push((path.clone(), integrations));
            }
            resolved_paths.push(path);
        }
    }

    if has_integration_edges {
        let keys = collect_integration_keys_from(
            deferred_integrations
                .iter()
                .flat_map(|(_, integrations)| integrations.iter()),
        );
        let integration_paths: HashSet<String> = keys
            .file_paths
            .iter()
            .map(|path| (*path).to_string())
            .collect();
        let existing_paths = query_existing_paths(conn, &integration_paths)?;
        let edge_indexes = EdgeIndexes::load_for(
            store,
            &existing_paths,
            &keys.fqns,
            &keys.names,
            &keys.component_tags,
        )?;
        let mut seen_integrations = IntegrationDeduper::default();
        for batch in deferred_integrations.chunks(chunk_limit) {
            check_cancel(cancel, root)?;
            let mut edges: Vec<EdgeSpec> = Vec::new();
            for (path, integrations) in batch {
                for spec in crate::integrations::resolve::resolve_output_edges(
                    path,
                    integrations,
                    &edge_indexes,
                ) {
                    if !seen_integrations.insert(&spec) {
                        continue;
                    }
                    integrations_attempted += 1;
                    edges.push(spec);
                }
            }
            inserted += insert_resolved_edges(store, conn, &edges)?;
        }
    }

    Ok((
        ResolveOutcome {
            calls_attempted,
            imports_attempted,
            integrations_attempted,
            inserted,
        },
        resolved_paths,
    ))
}

fn resolve_edges_with_scratch(
    store: &Store,
    pending: &[PendingFile],
    root: &Path,
    threads: usize,
    scratch: &mut ResolveScratch,
    cancel: Option<&CancelToken>,
) -> Result<ResolveOutcome> {
    check_cancel(cancel, root)?;
    if pending.is_empty() {
        return Ok(ResolveOutcome::default());
    }
    let conn = store.connection();

    for bucket in scratch.buckets.iter_mut() {
        bucket.clear();
    }
    scratch.file_paths.clear();
    scratch.edges.clear();

    // Symbol/name index built once per resolve pass. Only callee names present
    // in this pending batch are loaded for small batches; all symbols load for
    // large batches where a full scan is cheaper than many indexed IN probes.
    let symbol_entries = load_symbol_entries(conn, pending)?;
    let mut name_index: HashMap<&str, usize> = HashMap::with_capacity(symbol_entries.len());
    let mut used_buckets = 0usize;
    for (index, entry) in symbol_entries.iter().enumerate() {
        match name_index.entry(entry.name.as_str()) {
            std::collections::hash_map::Entry::Occupied(occupied) => {
                scratch.buckets[*occupied.get()].push(index);
            }
            std::collections::hash_map::Entry::Vacant(vacant) => {
                let slot = used_buckets;
                used_buckets += 1;
                if slot == scratch.buckets.len() {
                    scratch.buckets.push(Vec::new());
                }
                scratch.buckets[slot].push(index);
                vacant.insert(slot);
            }
        }
    }
    for bucket in &mut scratch.buckets[..used_buckets] {
        if bucket.len() > 1 {
            bucket.sort_unstable_by(|a, b| {
                symbol_entries[*a]
                    .symbol_id
                    .cmp(&symbol_entries[*b].symbol_id)
            });
        }
    }
    let mut symbol_nodes: HashMap<&str, Option<i64>> = HashMap::with_capacity(symbol_entries.len());
    for entry in &symbol_entries {
        symbol_nodes.insert(entry.symbol_id.as_str(), entry.node_id);
    }

    let has_imports = pending.iter().any(|file| !file.imports.is_empty());
    let has_integrations = pending.iter().any(|file| !file.integrations.is_empty());
    let has_integration_edges = pending.iter().any(|file| {
        file.integrations
            .iter()
            .any(|output| !output.edges.is_empty())
    });
    let needs_all_file_paths = has_imports || has_integration_edges;
    // Ordinary watcher edits hit the scoped path; a large pending batch
    // (cold/full index) keeps the single full scan per table.
    let scoped_lookups = pending.len() <= SCOPED_LOOKUP_MAX_PENDING;

    let resolver_configs = if has_imports {
        Some(resolvers::load_project_resolvers(root))
    } else {
        None
    };
    let integration_keys = if has_integration_edges {
        collect_integration_keys(pending)
    } else {
        IntegrationKeys::default()
    };

    // File metadata: scoped batches query only pending files, referenced
    // integration paths and the path candidates of pending imports; large
    // batches keep the single full `files` scan. Batches without imports or
    // integration edges query only the pending paths.
    let mut scoped_files = false;
    let file_entries = if needs_all_file_paths && !scoped_lookups {
        load_file_entries(conn, None)?
    } else if needs_all_file_paths {
        scoped_files = true;
        let mut candidate_paths: HashSet<String> =
            pending.iter().map(|file| file.path.clone()).collect();
        candidate_paths.extend(integration_keys.file_paths.iter().map(|p| (*p).to_string()));
        let mut go_dirs: HashSet<String> = HashSet::new();
        if let Some((ts, php, go)) = resolver_configs.as_ref() {
            for file in pending {
                let language = file.language.map(|l| l.as_str());
                for import in &file.imports {
                    resolvers::collect_import_lookup(
                        &file.path,
                        language,
                        &import.specifier,
                        ts,
                        php,
                        go,
                        &mut candidate_paths,
                        &mut go_dirs,
                    );
                }
            }
        }
        let mut existing = query_existing_paths(conn, &candidate_paths)?;
        existing.extend(query_go_package_paths(conn, &go_dirs)?);
        let mut existing_paths: Vec<String> = existing.into_iter().collect();
        existing_paths.sort_unstable();
        let path_refs: Vec<&str> = existing_paths.iter().map(String::as_str).collect();
        let entries = load_file_entries(conn, Some(&path_refs))?;
        scratch.file_paths.clear();
        scratch.file_paths.extend(existing_paths);
        entries
    } else {
        let mut paths: Vec<&str> = pending.iter().map(|file| file.path.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        load_file_entries(conn, Some(&paths))?
    };
    let mut file_lookup: HashMap<&str, (i64, Option<&str>)> =
        HashMap::with_capacity(file_entries.len());
    let mut file_nodes: HashMap<&str, Option<i64>> = HashMap::with_capacity(file_entries.len());
    if needs_all_file_paths && !scoped_files {
        scratch.file_paths.reserve(file_entries.len());
        for entry in &file_entries {
            scratch.file_paths.insert(entry.path.clone());
        }
    }
    for entry in &file_entries {
        file_lookup.insert(
            entry.path.as_str(),
            (entry.id, entry.framework_role.as_deref()),
        );
        file_nodes.insert(entry.path.as_str(), entry.node_id);
    }

    // Preload existing entity rows for pending files in one scan per table.
    let mut pending_file_ids: HashSet<i64> = HashSet::new();
    for file in pending {
        if let Some(&(file_id, _)) = file_lookup.get(file.path.as_str()) {
            pending_file_ids.insert(file_id);
        }
    }
    let mut preloaded_entities = load_preloaded_entities(conn, &pending_file_ids)?;
    let mut entity_files: HashSet<i64> = preloaded_entities.keys().copied().collect();

    // Resolve all call/import edges before touching the DB. Per-file work is
    // independent and pure, so large pending batches fan out over rayon; the
    // caller thread then applies global dedupe and edge ordering in pending
    // order, producing the exact same edge sequence as the serial path.
    let work_items: usize = pending
        .iter()
        .map(|file| file.calls.len() + file.imports.len())
        .sum();
    let parallel = threads > 1 && pending.len() > 1 && work_items >= PARALLEL_RESOLVE_MIN_WORK;
    let results: Vec<FileResolved<'_>> = if parallel {
        let pool = shared_thread_pool(threads)?;
        pool.install(|| {
            let resolver_context = resolver_configs.as_ref().map(|(ts, php, go)| {
                resolvers::ResolverContext::new(&scratch.file_paths, ts, php, go)
            });
            pending
                .par_iter()
                .map(|file| FileResolved {
                    calls: resolve_calls_for_file(
                        file,
                        &symbol_entries,
                        &name_index,
                        &scratch.buckets,
                    ),
                    imports: resolver_context
                        .as_ref()
                        .map_or_else(Vec::new, |context| resolve_imports_for_file(file, context)),
                })
                .collect()
        })
    } else {
        let resolver_context = resolver_configs
            .as_ref()
            .map(|(ts, php, go)| resolvers::ResolverContext::new(&scratch.file_paths, ts, php, go));
        pending
            .iter()
            .map(|file| FileResolved {
                calls: resolve_calls_for_file(file, &symbol_entries, &name_index, &scratch.buckets),
                imports: resolver_context
                    .as_ref()
                    .map_or_else(Vec::new, |context| resolve_imports_for_file(file, context)),
            })
            .collect()
    };

    check_cancel(cancel, root)?;
    let mut calls_attempted = 0usize;
    let mut imports_attempted = 0usize;
    let mut integrations_attempted = 0usize;
    let mut seen_calls: HashSet<(&str, &str)> = HashSet::new();
    let mut import_targets: HashMap<&str, HashSet<String>> = HashMap::new();
    for (file, resolved) in pending.iter().zip(results) {
        check_cancel(cancel, root)?;
        for (caller, target, tier) in resolved.calls {
            if !seen_calls.insert((caller, target)) {
                continue;
            }
            calls_attempted += 1;
            let mut edge = EdgeSpec::new(
                NodeRef::Symbol(caller.to_owned()),
                NodeRef::Symbol(target.to_owned()),
                "calls",
            )
            .with_tier(tier);
            // Match the `edges_confidence_from_tier` trigger result up front
            // so ast_inferred rows skip the follow-up UPDATE trigger.
            if tier == "ast_inferred" {
                edge.confidence = Some(0.7);
            }
            scratch.edges.push(edge);
        }
        for target in resolved.imports {
            let targets = import_targets.entry(file.path.as_str()).or_default();
            if !targets.insert(target.clone()) {
                continue;
            }
            imports_attempted += 1;
            scratch.edges.push(EdgeSpec::new(
                NodeRef::File(file.path.clone()),
                NodeRef::File(target),
                "imports",
            ));
        }
    }

    let mut pending_paths: Vec<&str> = pending.iter().map(|file| file.path.as_str()).collect();
    pending_paths.sort_unstable();
    pending_paths.dedup();

    // Edge clearing, entity cleanup/persistence and role updates all share one
    // transaction (nested persist calls join it), committed before edge insert
    // so a failed edge insert preserves the same prepared entity state as the
    // per-file transaction path.
    let mut cleared_outgoing_edges = 0usize;
    store.with_transaction(|s| {
        cleared_outgoing_edges = clear_pending_file_edges(s.connection(), &pending_paths)?;
        for file in pending {
            if let Some(&(file_id, current_role)) = file_lookup.get(file.path.as_str()) {
                if entity_files.contains(&file_id) {
                    if let Some(state) = preloaded_entities.remove(&file_id) {
                        clear_preloaded_entities(s.connection(), file_id, &state)?;
                    } else {
                        persist::clear_integration_entities(s, file_id)?;
                    }
                }
                if !file.integrations.is_empty() {
                    let has_new_entities = file.integrations.iter().any(|output| {
                        !output.routes.is_empty()
                            || !output.components.is_empty()
                            || !output.orm_models.is_empty()
                            || !output.orm_associations.is_empty()
                    });
                    persist::persist_entities(s, file_id, &file.integrations)?;
                    if has_new_entities {
                        entity_files.insert(file_id);
                    }
                }
                let role = file
                    .integrations
                    .iter()
                    .find_map(|output| output.framework_role.as_deref());
                if role != current_role {
                    persist::set_framework_role(s, file_id, role)?;
                    file_lookup.insert(file.path.as_str(), (file_id, role));
                }
            }
        }
        Ok(())
    })?;
    if cleared_outgoing_edges > 0 {
        store.invalidate_pagerank_cache();
    }

    if has_integrations {
        persist::link_orm_associations(store)?;
    }

    // Integration edges resolve after entities are persisted (component
    // targets come from the `components` table, which is populated above).
    if has_integration_edges {
        let edge_indexes = if scoped_lookups {
            EdgeIndexes::load_for(
                store,
                &scratch.file_paths,
                &integration_keys.fqns,
                &integration_keys.names,
                &integration_keys.component_tags,
            )?
        } else {
            EdgeIndexes::load(store, &scratch.file_paths)?
        };
        let mut seen_integrations = IntegrationDeduper::default();
        for file in pending {
            for spec in crate::integrations::resolve::resolve_output_edges(
                &file.path,
                &file.integrations,
                &edge_indexes,
            ) {
                if !seen_integrations.insert(&spec) {
                    continue;
                }
                integrations_attempted += 1;
                scratch.edges.push(spec);
            }
        }
    }

    check_cancel(cancel, root)?;
    let inserted = insert_edges_batched(
        store,
        &scratch.edges,
        |id| symbol_nodes.get(id).copied().flatten(),
        |path| file_nodes.get(path).copied().flatten(),
    )?;

    // Release per-project strings while keeping buffer capacities for reuse.
    scratch.edges.clear();
    scratch.file_paths.clear();

    Ok(ResolveOutcome {
        calls_attempted,
        imports_attempted,
        integrations_attempted,
        inserted,
    })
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
    use crate::integrations::resolve::node_key;
    use crate::resolvers::ts_js::{normalize_relative_path, resolve_relative_import};

    use trace_parse::integrations::{
        Endpoint, IntegrationEdge, RawComponent, RawOrmAssociation, RawOrmModel, RawRoute,
    };

    /// Serializes tests that exercise the bulk pipeline's global in-flight
    /// gauge/statics.
    fn lock_bulk_pipeline_tests() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Pre-optimization `resolve_edges` kept verbatim for differential tests.
    fn reference_resolve_edges(
        store: &Store,
        pending: &[PendingFile],
        root: &Path,
    ) -> Result<ResolveOutcome> {
        let mut name_index: HashMap<String, Vec<String>> = HashMap::new();
        for (symbol_id, name) in store.all_symbol_refs()? {
            name_index.entry(name).or_default().push(symbol_id);
        }
        for ids in name_index.values_mut() {
            ids.sort();
        }
        let file_paths: HashSet<String> = store.list_files()?.into_iter().map(|f| f.path).collect();
        let (ts_config, php_resolver, go_resolver) = resolvers::load_project_resolvers(root);

        let has_integrations = pending.iter().any(|f| !f.integrations.is_empty());
        let has_integration_edges = pending
            .iter()
            .any(|f| f.integrations.iter().any(|o| !o.edges.is_empty()));

        let mut edges: Vec<EdgeSpec> = Vec::new();
        let mut seen: HashSet<(String, String, String)> = HashSet::new();
        let mut calls_attempted = 0usize;
        let mut imports_attempted = 0usize;
        let mut integrations_attempted = 0usize;

        for file in pending {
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
                let same_file: Vec<&String> = candidates
                    .iter()
                    .filter(|id| id.starts_with(&file_prefix))
                    .collect();
                let target = if let Some(id) = same_file.first() {
                    (*id).clone()
                } else if candidates.len() == 1 {
                    candidates[0].clone()
                } else {
                    continue;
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
                let Some(target) = resolvers::resolve_import(
                    &file.path,
                    file.language.map(|l| l.as_str()),
                    &import.specifier,
                    &file_paths,
                    &ts_config,
                    &php_resolver,
                    &go_resolver,
                ) else {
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

            if let Some(file_id) = persist::file_id(store, &file.path)? {
                persist::clear_integration_entities(store, file_id)?;
                persist::persist_entities(store, file_id, &file.integrations)?;
                let role = file
                    .integrations
                    .iter()
                    .find_map(|output| output.framework_role.as_deref());
                persist::set_framework_role(store, file_id, role)?;
            }
        }

        if has_integrations {
            persist::link_orm_associations(store)?;
        }

        if has_integration_edges {
            let edge_indexes = EdgeIndexes::load(store, &file_paths)?;
            for file in pending {
                for spec in crate::integrations::resolve::resolve_output_edges(
                    &file.path,
                    &file.integrations,
                    &edge_indexes,
                ) {
                    let key = (
                        node_key(&spec.source),
                        node_key(&spec.target),
                        spec.edge_type.clone(),
                    );
                    if !seen.insert(key) {
                        continue;
                    }
                    integrations_attempted += 1;
                    edges.push(spec);
                }
            }
        }

        let inserted = store.insert_edges(&edges)?;
        Ok(ResolveOutcome {
            calls_attempted,
            imports_attempted,
            integrations_attempted,
            inserted,
        })
    }

    fn sym(path: &str, name: &str, kind: &str) -> ExtractedSymbol {
        ExtractedSymbol::new(path, name, kind, None, None, None, 0, 16, 1, 2)
    }

    fn call(caller_index: Option<usize>, callee: &str) -> CallSite {
        CallSite {
            caller_index,
            callee: callee.to_string(),
            line: 1,
        }
    }

    fn imp(specifier: &str) -> ImportRef {
        ImportRef {
            specifier: specifier.to_string(),
            line: 1,
        }
    }

    fn add_file(
        store: &Store,
        path: &str,
        language: Language,
        symbols: Vec<ExtractedSymbol>,
        calls: Vec<CallSite>,
        imports: Vec<ImportRef>,
    ) -> PendingFile {
        let extracted = ExtractedFile {
            path: path.to_string(),
            language,
            content_hash: sha256_hex(path.as_bytes()),
            byte_length: 64,
            symbols: symbols.clone(),
            calls: calls.clone(),
            imports: imports.clone(),
        };
        store.persist_extracted_file(&extracted, Some(1)).unwrap();
        PendingFile {
            path: path.to_string(),
            language: Some(language),
            symbols,
            calls,
            imports,
            integrations: Vec::new(),
        }
    }

    fn route(uri: &str) -> RawRoute {
        RawRoute {
            method: "GET".to_string(),
            uri: uri.to_string(),
            name: None,
            controller_ref: None,
            middleware: Vec::new(),
            line: Some(1),
            metadata: None,
        }
    }

    fn component(name: &str) -> RawComponent {
        RawComponent {
            name: name.to_string(),
            kind: "component".to_string(),
            props: None,
            emits: None,
            slots: None,
            composables: None,
            framework: "vue".to_string(),
        }
    }

    fn model(name: &str) -> RawOrmModel {
        RawOrmModel {
            name: name.to_string(),
            orm: "typeorm".to_string(),
            collection_or_table: None,
            fields: None,
            options: None,
            metadata: None,
        }
    }

    fn assoc(source: &str, target: &str) -> RawOrmAssociation {
        RawOrmAssociation {
            source_model_name: source.to_string(),
            target_model_name: target.to_string(),
            kind: "many-to-one".to_string(),
            options: None,
            line: Some(3),
        }
    }

    fn integration_output(role: Option<&str>) -> IntegrationOutput {
        let mut out = IntegrationOutput::new("test");
        out.framework_role = role.map(str::to_string);
        out
    }

    fn dump_sql(conn: &rusqlite::Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
        let mut stmt = conn.prepare(sql).unwrap();
        let ncols = stmt.column_count();
        let rows = stmt
            .query_map([], |row| {
                let mut values = Vec::with_capacity(ncols);
                for i in 0..ncols {
                    values.push(row.get::<_, rusqlite::types::Value>(i)?);
                }
                Ok(values)
            })
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    /// Full graph/entity/role snapshot ordered by insertion ids, so any change
    /// in edge counts, insertion order, node creation or cleanup fails equality.
    fn dump_state(store: &Store) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
        let conn = store.connection();
        [
            "SELECT id, name, category, directed, COALESCE(description, '') FROM edge_types ORDER BY id",
            "SELECT id, node_type, ref_id FROM nodes ORDER BY id",
            "SELECT id, source_node_id, target_node_id, edge_type_id, resolved, COALESCE(metadata, ''), is_cross_ws, resolution_tier, confidence FROM edges ORDER BY id",
            "SELECT id, file_id, method, uri, COALESCE(name,''), COALESCE(controller_symbol_id,-1), COALESCE(middleware,''), COALESCE(metadata,''), COALESCE(line,-1) FROM routes ORDER BY id",
            "SELECT id, file_id, name, kind, COALESCE(props,''), COALESCE(emits,''), COALESCE(slots,''), COALESCE(composables,''), framework FROM components ORDER BY id",
            "SELECT id, file_id, name, orm, COALESCE(collection_or_table,''), COALESCE(fields,''), COALESCE(options,''), COALESCE(metadata,'') FROM orm_models ORDER BY id",
            "SELECT id, source_model_id, COALESCE(target_model_id,-1), COALESCE(target_model_name,''), kind, COALESCE(options,''), COALESCE(file_id,-1), COALESCE(line,-1) FROM orm_associations ORDER BY id",
            "SELECT id, path, COALESCE(framework_role, '<NULL>') FROM files ORDER BY id",
        ]
        .into_iter()
        .map(|sql| dump_sql(conn, sql))
        .collect()
    }

    /// Rich multi-language pending fixture with symbol/import collisions and
    /// ORM/component/route integration facts. Returns `(pending, untouched)`
    /// where `untouched` is persisted by `seed_store` but excluded from later
    /// `pending` batches.
    fn build_rich_pending(store: &Store) -> (Vec<PendingFile>, PendingFile) {
        let mut a = add_file(
            store,
            "src/a.ts",
            Language::TypeScript,
            vec![
                sym("src/a.ts", "a_entry", "function"),
                sym("src/a.ts", "alpha", "function"),
                sym("src/a.ts", "dup", "function"),
                sym("src/a.ts", "multi", "function"),
                sym("src/a.ts", "multi", "method"),
            ],
            vec![
                call(Some(0), "alpha"),
                call(Some(0), "zeta"),
                call(Some(1), "dup"),
                call(Some(2), "dup"),
                call(Some(0), "dup"),
                call(None, "alpha"),
                call(Some(99), "alpha"),
                call(Some(0), "ambiguous"),
                call(Some(0), "multi"),
                call(Some(0), "missing_fn"),
            ],
            vec![imp("./b"), imp("./b"), imp("./a"), imp("@/c"), imp("react")],
        );
        a.integrations = Vec::new();

        let mut b = add_file(
            store,
            "src/b.ts",
            Language::TypeScript,
            vec![
                sym("src/b.ts", "b_entry", "function"),
                sym("src/b.ts", "alpha", "function"),
                sym("src/b.ts", "zeta", "function"),
                sym("src/b.ts", "dup", "function"),
            ],
            vec![call(Some(0), "alpha"), call(Some(0), "zeta")],
            vec![imp("./a"), imp("./c"), imp("./b"), imp("./a")],
        );
        b.integrations = Vec::new();

        let mut c = add_file(
            store,
            "src/c.ts",
            Language::TypeScript,
            vec![
                sym("src/c.ts", "ambiguous", "function"),
                sym("src/c.ts", "c_entry", "function"),
                sym("src/c.ts", "helper_c", "function"),
            ],
            vec![call(Some(1), "helper_c"), call(Some(1), "zeta")],
            vec![imp("./a"), imp("./b"), imp("./c")],
        );
        c.integrations = Vec::new();

        let d = add_file(
            store,
            "src/d_ambig.ts",
            Language::TypeScript,
            vec![sym("src/d_ambig.ts", "ambiguous", "function")],
            Vec::new(),
            Vec::new(),
        );

        let mut untouched = add_file(
            store,
            "src/untouched.ts",
            Language::TypeScript,
            vec![sym("src/untouched.ts", "keep_me", "function")],
            Vec::new(),
            Vec::new(),
        );
        let mut untouched_out = integration_output(Some("keep_role"));
        untouched_out.routes.push(route("/untouched"));
        untouched.integrations = vec![untouched_out];

        let mut user = add_file(
            store,
            "app/Models/User.php",
            Language::Php,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let mut user_out = integration_output(Some("eloquent_model"));
        user_out.orm_models.push(model("User"));
        user_out.orm_associations.push(assoc("User", "Post"));
        user_out
            .orm_associations
            .push(assoc("User", "MissingModel"));
        user_out.routes.push(route("/users"));
        user_out.edges.push(IntegrationEdge {
            source: Endpoint::SymbolName {
                name: "a_entry".to_string(),
                kind: Some("function".to_string()),
            },
            target: Endpoint::SymbolName {
                name: "b_entry".to_string(),
                kind: Some("function".to_string()),
            },
            edge_type: "links_symbol".to_string(),
            metadata: Some(serde_json::json!({"via": "test"})),
        });
        user_out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::FilePath("app/Models/Post.php".to_string()),
            edge_type: "uses_file".to_string(),
            metadata: None,
        });
        user.integrations = vec![user_out];

        let mut post = add_file(
            store,
            "app/Models/Post.php",
            Language::Php,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let mut post_out = integration_output(Some("eloquent_model"));
        post_out.orm_models.push(model("Post"));
        post_out.orm_associations.push(assoc("Post", "User"));
        post.integrations = vec![post_out];

        let mut card = add_file(
            store,
            "src/Card.vue",
            Language::Vue,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let mut card_out = integration_output(Some("vue_component"));
        card_out.components.push(component("UserCard"));
        card_out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::ComponentName("UserCard".to_string()),
            edge_type: "renders_component".to_string(),
            metadata: Some(serde_json::json!({"tag": "UserCard"})),
        });
        card.integrations = vec![card_out];

        (vec![a, b, c, d, user, post, card], untouched)
    }

    fn seed_store(path: &Path, prepopulate: bool) -> (Store, Vec<PendingFile>) {
        let root = path.parent().unwrap();
        let store = Store::open(path).unwrap();
        let (mut all, untouched) = build_rich_pending(&store);
        reference_resolve_edges(&store, std::slice::from_ref(&untouched), root).unwrap();

        if prepopulate {
            // Prior pass populated stale entities/roles for `src/a.ts` and
            // `src/Card.vue`; the next pass must clear stale rows on `a.ts`
            // (whose outputs are now empty) and replace rows on `Card.vue`.
            let mut prior = all.clone();
            for file in &mut prior {
                match file.path.as_str() {
                    "src/a.ts" => {
                        let mut out = integration_output(Some("stale_role"));
                        out.routes.push(route("/stale-a"));
                        out.components.push(component("StaleComp"));
                        file.integrations = vec![out];
                    }
                    "src/Card.vue" => {
                        let mut out = integration_output(Some("old_vue_role"));
                        out.components.push(component("OldCard"));
                        out.routes.push(route("/old-card"));
                        file.integrations = vec![out];
                    }
                    _ => {}
                }
            }
            reference_resolve_edges(&store, &prior, root).unwrap();

            for file in &mut all {
                if file.path == "src/Card.vue" {
                    let mut out = integration_output(Some("vue_component_new"));
                    out.components.push(component("FreshCard"));
                    out.edges.push(IntegrationEdge {
                        source: Endpoint::CurrentFile,
                        target: Endpoint::ComponentName("UserCard".to_string()),
                        edge_type: "renders_component".to_string(),
                        metadata: None,
                    });
                    file.integrations = vec![out];
                }
            }
        }

        store
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        (store, all)
    }

    fn open_clones(seed_path: &Path, dir: &Path) -> (Store, Store) {
        std::fs::create_dir_all(dir).unwrap();
        let ref_path = dir.join("ref.db");
        let opt_path = dir.join("opt.db");
        std::fs::copy(seed_path, &ref_path).unwrap();
        std::fs::copy(seed_path, &opt_path).unwrap();
        (
            Store::open(ref_path).unwrap(),
            Store::open(opt_path).unwrap(),
        )
    }

    #[test]
    fn resolve_edges_matches_reference_cold_and_repersisted() {
        for prepopulate in [false, true] {
            let tmp = trace_testkit::TempDir::new("resolve-diff");
            let root = tmp.path().to_path_buf();
            std::fs::write(
                root.join("tsconfig.json"),
                r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
            )
            .unwrap();
            let seed_dir = tmp.path().join("seed");
            std::fs::create_dir_all(&seed_dir).unwrap();
            let seed_path = seed_dir.join("seed.db");
            let (seed_store, pending) = seed_store(&seed_path, prepopulate);
            drop(seed_store);

            let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));

            let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
            let out_opt = resolve_edges(&opt_store, &pending, &root).unwrap();
            assert_eq!(
                out_opt, out_ref,
                "outcome mismatch prepopulate={prepopulate}"
            );
            assert_eq!(
                dump_state(&opt_store),
                dump_state(&ref_store),
                "state mismatch prepopulate={prepopulate}"
            );

            // Untouched non-pending file's entities/role survive on both.
            let routes = dump_sql(
                opt_store.connection(),
                "SELECT uri FROM routes WHERE file_id IN (SELECT id FROM files WHERE path = 'src/untouched.ts')",
            );
            assert_eq!(routes.len(), 1);

            // Repeat on the same stores (re-clear + idempotent entity/role handling).
            let out_ref2 = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
            let out_opt2 = resolve_edges(&opt_store, &pending, &root).unwrap();
            assert_eq!(out_opt2, out_ref2);
            assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
        }
    }

    #[test]
    fn resolve_edges_exact_counts_tiers_and_dedup() {
        let tmp = trace_testkit::TempDir::new("resolve-exact");
        let root = tmp.path().to_path_buf();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
        )
        .unwrap();
        let store = Store::open(root.join("test.db")).unwrap();
        let (pending, _) = build_rich_pending(&store);
        let outcome = resolve_edges(&store, &pending, &root).unwrap();

        let calls: Vec<(String, String, String)> = {
            let conn = store.connection();
            let mut stmt = conn
                .prepare(
                    "SELECT s1.symbol_id, s2.symbol_id, e.resolution_tier \
                     FROM edges e \
                     JOIN symbols s1 ON s1.id = (SELECT ref_id FROM nodes WHERE id = e.source_node_id) \
                     JOIN symbols s2 ON s2.id = (SELECT ref_id FROM nodes WHERE id = e.target_node_id) \
                     JOIN edge_types et ON et.id = e.edge_type_id \
                     WHERE et.name = 'calls' ORDER BY e.id",
                )
                .unwrap();
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert_eq!(calls.len(), outcome.calls_attempted);
        assert_eq!(
            calls,
            vec![
                (
                    "src/a.ts::a_entry#function",
                    "src/a.ts::alpha#function",
                    "ast_resolved"
                ),
                (
                    "src/a.ts::a_entry#function",
                    "src/b.ts::zeta#function",
                    "ast_inferred"
                ),
                (
                    "src/a.ts::alpha#function",
                    "src/a.ts::dup#function",
                    "ast_resolved"
                ),
                (
                    "src/a.ts::a_entry#function",
                    "src/a.ts::dup#function",
                    "ast_resolved"
                ),
                (
                    "src/a.ts::a_entry#function",
                    "src/a.ts::multi#function",
                    "ast_resolved"
                ),
                (
                    "src/b.ts::b_entry#function",
                    "src/b.ts::alpha#function",
                    "ast_resolved"
                ),
                (
                    "src/b.ts::b_entry#function",
                    "src/b.ts::zeta#function",
                    "ast_resolved"
                ),
                (
                    "src/c.ts::c_entry#function",
                    "src/c.ts::helper_c#function",
                    "ast_resolved"
                ),
                (
                    "src/c.ts::c_entry#function",
                    "src/b.ts::zeta#function",
                    "ast_inferred"
                ),
            ]
            .into_iter()
            .map(|(s, t, tier)| (s.to_string(), t.to_string(), tier.to_string()))
            .collect::<Vec<_>>()
        );
        assert_eq!(outcome.calls_attempted, 9);
        assert_eq!(outcome.imports_attempted, 6);
        assert_eq!(outcome.integrations_attempted, 3);
        assert_eq!(outcome.inserted, 18);
    }

    #[test]
    fn resolve_edges_matches_reference_duplicate_and_missing_paths() {
        let tmp = trace_testkit::TempDir::new("resolve-dups");
        let root = tmp.path().to_path_buf();
        let seed_dir = tmp.path().join("seed");
        std::fs::create_dir_all(&seed_dir).unwrap();
        let seed_path = seed_dir.join("seed.db");
        let (_seed_store, mut pending) = seed_store(&seed_path, true);

        // Duplicate `pending` entries for `src/Card.vue` with different entity
        // sets and roles: the later entry must still clear rows inserted for
        // the same file earlier in THIS pass.
        let card_base = pending
            .iter()
            .find(|p| p.path == "src/Card.vue")
            .unwrap()
            .clone();
        let mut card_second = card_base.clone();
        let mut out2 = integration_output(Some("second_pass_role"));
        out2.components.push(component("SecondOnlyCard"));
        card_second.integrations = vec![out2];
        pending.push(card_base);
        pending.push(card_second);

        // Entry for a path that has no `files` row: skipped in entity block.
        pending.push(PendingFile {
            path: "src/ghost_not_indexed.ts".to_string(),
            language: Some(Language::TypeScript),
            symbols: Vec::new(),
            calls: Vec::new(),
            imports: Vec::new(),
            integrations: vec![integration_output(Some("ghost"))],
        });

        let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));

        let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        let out_opt = resolve_edges(&opt_store, &pending, &root).unwrap();
        assert_eq!(out_opt, out_ref);
        assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
    }

    #[test]
    fn resolve_edges_ignores_null_file_id_entity_rows() {
        let tmp = trace_testkit::TempDir::new("resolve-null-file-id");
        let root = tmp.path().to_path_buf();
        let seed_dir = tmp.path().join("seed");
        std::fs::create_dir_all(&seed_dir).unwrap();
        let seed_path = seed_dir.join("seed.db");
        let (seed_store, pending) = seed_store(&seed_path, true);

        // Source model owned by a non-pending file so FK ON DELETE CASCADE does
        // not remove the association when pending files are re-persisted.
        seed_store
            .connection()
            .execute(
                "INSERT INTO orm_models (file_id, name, orm) \
                 SELECT id, 'UntouchedModel', 'typeorm' FROM files \
                 WHERE path = 'src/untouched.ts'",
                [],
            )
            .unwrap();
        let source_model_id: i64 = seed_store.connection().last_insert_rowid();
        // Nullable file_id columns (schema v37): Store::insert_orm_association
        // supports file_id = None and routes.file_id is also nullable.
        seed_store
            .insert_orm_association(
                source_model_id,
                None,
                "NullFileAssocTarget",
                "many-to-one",
                None,
                None,
                Some(12),
            )
            .unwrap();
        seed_store
            .connection()
            .execute(
                "INSERT INTO routes (method, uri, file_id) VALUES ('GET', '/null-file-route', NULL)",
                [],
            )
            .unwrap();
        seed_store
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        drop(seed_store);

        let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));
        for store in [&opt_store, &ref_store] {
            let null_assocs: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM orm_associations WHERE file_id IS NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(null_assocs, 1, "precondition: NULL file_id row seeded");
        }

        // Non-empty pending batch against a DB holding NULL file_id entity rows
        // must succeed and leave those NULL rows untouched, matching reference.
        let out_opt = resolve_edges(&opt_store, &pending, &root).unwrap();
        let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        assert_eq!(out_opt, out_ref);
        assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
        for store in [&opt_store, &ref_store] {
            let null_assocs: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM orm_associations WHERE file_id IS NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(null_assocs, 1);
            let null_routes: i64 = store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM routes WHERE file_id IS NULL",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(null_routes, 1);
        }
    }

    #[test]
    fn resolve_edges_scratch_recovers_after_error_and_interleaved_stores() {
        let tmp = trace_testkit::TempDir::new("resolve-err");
        let root = tmp.path().to_path_buf();
        let seed_dir = tmp.path().join("seed");
        std::fs::create_dir_all(&seed_dir).unwrap();
        let seed_path = seed_dir.join("seed.db");
        let (_seed_store, pending) = seed_store(&seed_path, false);

        let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));

        // Poisoned caller symbol: present in `PendingFile.symbols` with an edge
        // to a real symbol so an EdgeSpec is built, but absent from `symbols`
        // table -> `insert_edges` fails with NotFound after entity/edge prep ran.
        let mut poisoned = pending.clone();
        poisoned[0].symbols.push(ExtractedSymbol {
            symbol_id: "src/a.ts::ghost_unpersisted#function".to_string(),
            name: "ghost_unpersisted".to_string(),
            kind: "function".to_string(),
            fqn: None,
            parent_index: None,
            signature: None,
            byte_start: 0,
            byte_end: 5,
            line_start: 1,
            line_end: 1,
            metadata: None,
        });
        let ghost_idx = poisoned[0].symbols.len() - 1;
        poisoned[0].calls.push(CallSite {
            caller_index: Some(ghost_idx),
            callee: "zeta".to_string(),
            line: 9,
        });

        let err_ref = reference_resolve_edges(&ref_store, &poisoned, &root);
        let err_opt = resolve_edges(&opt_store, &poisoned, &root);
        assert!(
            err_ref.is_err(),
            "reference should fail on missing caller symbol"
        );
        assert!(
            err_opt.is_err(),
            "optimized should fail on missing caller symbol"
        );
        assert_eq!(
            dump_state(&opt_store),
            dump_state(&ref_store),
            "post-error DB state must match reference"
        );

        // Immediately reuse the same thread-local scratch after the early Err
        // return, interleaved between two independent stores on this thread.
        let (ref_store_b, opt_store_b) = open_clones(&seed_path, &tmp.path().join("clone-b"));
        let mut pending_b = pending.clone();
        pending_b.reverse();
        for round in 0..3 {
            let out_opt_a = resolve_edges(&opt_store, &pending, &root).unwrap();
            let out_opt_b = resolve_edges(&opt_store_b, &pending_b, &root).unwrap();
            let out_ref_a = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
            let out_ref_b = reference_resolve_edges(&ref_store_b, &pending_b, &root).unwrap();
            assert_eq!(out_opt_a, out_ref_a, "round {round} store a");
            assert_eq!(out_opt_b, out_ref_b, "round {round} store b");
            assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
            assert_eq!(dump_state(&opt_store_b), dump_state(&ref_store_b));
        }
    }

    #[test]
    fn resolve_edges_parallel_batched_matches_reference() {
        let tmp = trace_testkit::TempDir::new("resolve-parallel");
        let root = tmp.path().to_path_buf();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
        )
        .unwrap();
        let seed_path = root.join("seed.db");
        let store = Store::open(&seed_path).unwrap();
        let mut pending = vec![add_file(
            &store,
            "src/shared.ts",
            Language::TypeScript,
            vec![sym("src/shared.ts", "shared", "function")],
            vec![call(Some(0), "shared")],
            Vec::new(),
        )];
        for i in 0..80usize {
            let path = format!("src/f_{i}.ts");
            let fn_name = format!("fn_{i}");
            let next = format!("./f_{}", (i + 1) % 80);
            pending.push(add_file(
                &store,
                &path,
                Language::TypeScript,
                vec![
                    sym(&path, &fn_name, "function"),
                    sym(&path, "helper", "function"),
                ],
                vec![
                    call(Some(0), "helper"),
                    call(Some(0), "shared"),
                    call(Some(1), "fn_0"),
                ],
                vec![imp("./shared"), imp("@/shared"), imp(&next)],
            ));
        }
        store
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        drop(store);

        let clone_dir = root.join("clone");
        std::fs::create_dir_all(&clone_dir).unwrap();
        for name in ["ref", "seq", "par"] {
            std::fs::copy(&seed_path, clone_dir.join(format!("{name}.db"))).unwrap();
        }
        let ref_store = Store::open(clone_dir.join("ref.db")).unwrap();
        let seq_store = Store::open(clone_dir.join("seq.db")).unwrap();
        let par_store = Store::open(clone_dir.join("par.db")).unwrap();

        let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        let out_seq = resolve_edges_with_threads(&seq_store, &pending, &root, 1).unwrap();
        let out_par = resolve_edges_with_threads(&par_store, &pending, &root, 4).unwrap();
        assert!(
            out_ref.inserted > EDGE_INSERT_ROWS,
            "expected multi-chunk batch"
        );
        assert_eq!(out_seq, out_ref);
        assert_eq!(out_par, out_ref);
        assert_eq!(dump_state(&seq_store), dump_state(&ref_store));
        assert_eq!(dump_state(&par_store), dump_state(&ref_store));

        // Repeat on stores that already own edges: exercises batched outgoing
        // edge clearing and duplicate `INSERT OR IGNORE` handling.
        let out_ref2 = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        let out_seq2 = resolve_edges_with_threads(&seq_store, &pending, &root, 1).unwrap();
        let out_par2 = resolve_edges_with_threads(&par_store, &pending, &root, 4).unwrap();
        assert_eq!(out_seq2, out_ref2);
        assert_eq!(out_par2, out_ref2);
        assert_eq!(dump_state(&seq_store), dump_state(&ref_store));
        assert_eq!(dump_state(&par_store), dump_state(&ref_store));
    }

    #[test]
    fn resolve_edges_scoped_lookups_match_reference_and_full_indexes() {
        let tmp = trace_testkit::TempDir::new("resolve-scoped-variants");
        let root = tmp.path().to_path_buf();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
        )
        .unwrap();
        let seed_path = root.join("seed.db");
        let store = Store::open(&seed_path).unwrap();

        // Non-pending files carrying components in different stored spellings.
        let seed_component = |path: &str, name: &str| {
            let _ = add_file(
                &store,
                path,
                Language::Vue,
                Vec::new(),
                Vec::new(),
                Vec::new(),
            );
            let file_id: i64 = store
                .connection()
                .query_row("SELECT id FROM files WHERE path = ?1", [path], |r| r.get(0))
                .unwrap();
            store
                .connection()
                .execute(
                    "INSERT INTO components (file_id, name, kind, framework) \
                     VALUES (?1, ?2, 'component', 'vue')",
                    rusqlite::params![file_id, name],
                )
                .unwrap();
        };
        seed_component("src/UserCard.vue", "UserCard");
        seed_component("src/user-badge.vue", "user-badge");
        seed_component("src/User-Profile.vue", "User-Profile");
        seed_component("src/snake_card.vue", "snake_card");
        // Hyphenated segments starting with digits/underscores capitalize to
        // the same forms (`icon-2x` -> `Icon2x`, `col-12` -> `Col12`,
        // `icon-_2x` -> `Icon_2x`).
        seed_component("src/icon-2x.vue", "icon-2x");
        seed_component("src/col-12.vue", "col-12");
        seed_component("src/icon-_2x.vue", "icon-_2x");

        // Unrelated files for import resolution and duplicate symbol names.
        let _ = add_file(
            &store,
            "src/aa.ts",
            Language::TypeScript,
            vec![sym("src/aa.ts", "Dup", "function")],
            Vec::new(),
            Vec::new(),
        );
        let _ = add_file(
            &store,
            "src/utils/index.ts",
            Language::TypeScript,
            vec![sym("src/utils/index.ts", "util", "function")],
            Vec::new(),
            Vec::new(),
        );
        store
            .connection()
            .execute_batch("UPDATE symbols SET fqn = 'Acme\\Dup' WHERE name = 'Dup';")
            .unwrap();

        // Single pending file: has imports, duplicate-name symbol, and
        // integration edges covering every endpoint kind and naming variant.
        let mut pending_file = add_file(
            &store,
            "src/zz.ts",
            Language::TypeScript,
            vec![sym("src/zz.ts", "Dup", "function")],
            Vec::new(),
            vec![
                imp("./UserCard.vue"),
                imp("@/user-badge"),
                imp("./utils"),
                imp("./missing"),
            ],
        );
        store
            .connection()
            .execute_batch("UPDATE symbols SET fqn = 'Acme\\Dup' WHERE name = 'Dup';")
            .unwrap();
        let mut out = integration_output(None);
        let mut edge = |target: Endpoint, edge_type: &str| {
            out.edges.push(IntegrationEdge {
                source: Endpoint::CurrentFile,
                target,
                edge_type: edge_type.to_string(),
                metadata: None,
            });
        };
        edge(Endpoint::ComponentName("user-card".into()), "renders_a");
        edge(Endpoint::ComponentName("UserBadge".into()), "renders_b");
        edge(Endpoint::ComponentName("user-profile".into()), "renders_c");
        edge(Endpoint::ComponentName("snake_card".into()), "renders_d");
        edge(
            Endpoint::ComponentName("Icon2x".into()),
            "renders_digit_upper",
        );
        edge(
            Endpoint::ComponentName("Col12".into()),
            "renders_digit_lower",
        );
        edge(
            Endpoint::ComponentName("Icon_2x".into()),
            "renders_underscore",
        );
        edge(Endpoint::ComponentName("missing-comp".into()), "renders_e");
        edge(Endpoint::SymbolFqn("Acme\\Dup".into()), "links_fqn");
        edge(
            Endpoint::SymbolName {
                name: "Dup".into(),
                kind: Some("function".into()),
            },
            "links_name",
        );
        edge(
            Endpoint::SymbolName {
                name: "Dup".into(),
                kind: Some("method".into()),
            },
            "links_name_miss",
        );
        edge(Endpoint::FilePath("src/UserCard.vue".into()), "uses_file");
        edge(Endpoint::FilePath("src/nope.vue".into()), "uses_missing");
        edge(
            Endpoint::FileCandidates(vec!["src/nope.vue".into(), "src/user-badge.vue".into()]),
            "uses_candidate",
        );
        pending_file.integrations = vec![out];
        let pending = vec![pending_file];

        // Scoped indexes for the referenced keys resolve identically to the
        // full-table indexes for every endpoint.
        let file_set: HashSet<String> = {
            let mut stmt = store
                .connection()
                .prepare("SELECT path FROM files")
                .unwrap();
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            rows
        };
        let keys = collect_integration_keys(&pending);
        let full = EdgeIndexes::load(&store, &file_set).unwrap();
        let scoped = EdgeIndexes::load_for(
            &store,
            &file_set,
            &keys.fqns,
            &keys.names,
            &keys.component_tags,
        )
        .unwrap();
        let full_specs = crate::integrations::resolve::resolve_output_edges(
            &pending[0].path,
            &pending[0].integrations,
            &full,
        );
        let scoped_specs = crate::integrations::resolve::resolve_output_edges(
            &pending[0].path,
            &pending[0].integrations,
            &scoped,
        );
        assert_eq!(scoped_specs, full_specs);
        assert_eq!(
            scoped_specs.len(),
            11,
            "expected 11 resolved integration edges"
        );
        let targets: HashSet<String> = scoped_specs
            .iter()
            .map(|spec| node_key(&spec.target))
            .collect();
        for expected in [
            "file:src/UserCard.vue",
            "file:src/user-badge.vue",
            "file:src/User-Profile.vue",
            "file:src/snake_card.vue",
            "file:src/icon-2x.vue",
            "file:src/col-12.vue",
            "file:src/icon-_2x.vue",
            "symbol:src/aa.ts::Dup#function",
            "symbol:src/zz.ts::Dup#function",
        ] {
            assert!(targets.contains(expected), "missing target {expected}");
        }

        // Whole-pipeline differential on a single-file pending batch (scoped
        // path) against the pre-optimization reference.
        store
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        drop(store);
        let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));
        let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        let out_opt = resolve_edges(&opt_store, &pending, &root).unwrap();
        assert_eq!(out_opt, out_ref);
        assert_eq!(out_opt.imports_attempted, 3);
        assert_eq!(out_opt.integrations_attempted, 11);
        assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
    }

    #[test]
    fn single_file_edit_uses_scoped_lookups_without_full_scans() {
        let tmp = trace_testkit::TempDir::new("resolve-scoped-counters");
        let root = tmp.path().to_path_buf();
        let store = Store::open(tmp.db_path()).unwrap();

        // Seed unrelated rows so a full scan would be observable.
        for i in 0..10 {
            let path = format!("src/seed_{i}.ts");
            let _ = add_file(
                &store,
                &path,
                Language::TypeScript,
                vec![sym(&path, &format!("seed_{i}"), "function")],
                Vec::new(),
                Vec::new(),
            );
        }
        let _ = add_file(
            &store,
            "src/Card.vue",
            Language::Vue,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let card_id: i64 = store
            .connection()
            .query_row(
                "SELECT id FROM files WHERE path = 'src/Card.vue'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        store
            .connection()
            .execute(
                "INSERT INTO components (file_id, name, kind, framework) \
                 VALUES (?1, 'SeedComp', 'component', 'vue')",
                [card_id],
            )
            .unwrap();

        let mut pending_file = add_file(
            &store,
            "src/edit.ts",
            Language::TypeScript,
            vec![sym("src/edit.ts", "edit", "function")],
            Vec::new(),
            vec![imp("./seed_0")],
        );
        let mut out = integration_output(None);
        out.components.push(component("EditComp"));
        out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::ComponentName("edit-comp".into()),
            edge_type: "renders_component".into(),
            metadata: None,
        });
        out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::SymbolName {
                name: "seed_0".into(),
                kind: Some("function".into()),
            },
            edge_type: "links_symbol".into(),
            metadata: None,
        });
        pending_file.integrations = vec![out];

        FULL_FILE_ENTRY_LOADS.with(|loads| loads.set(0));
        FULL_SYMBOL_ENTRY_LOADS.with(|loads| loads.set(0));
        crate::integrations::resolve::FULL_SYMBOL_LOADS.with(|loads| loads.set(0));
        crate::integrations::resolve::FULL_COMPONENT_LOADS.with(|loads| loads.set(0));

        let outcome = resolve_edges(&store, std::slice::from_ref(&pending_file), &root).unwrap();
        assert_eq!(outcome.imports_attempted, 1);
        assert_eq!(outcome.integrations_attempted, 2);
        assert_eq!(
            FULL_FILE_ENTRY_LOADS.with(std::cell::Cell::get),
            0,
            "single-file edit must not full-scan files"
        );
        assert_eq!(
            FULL_SYMBOL_ENTRY_LOADS.with(std::cell::Cell::get),
            0,
            "single-file edit must not full-scan symbols for calls"
        );
        assert_eq!(
            crate::integrations::resolve::FULL_SYMBOL_LOADS.with(std::cell::Cell::get),
            0,
            "single-file edit must not full-scan symbols for integrations"
        );
        assert_eq!(
            crate::integrations::resolve::FULL_COMPONENT_LOADS.with(std::cell::Cell::get),
            0,
            "single-file edit must not full-scan components"
        );
    }

    struct ChunkLimitGuard;

    impl ChunkLimitGuard {
        fn new(limit: usize) -> Self {
            RESOLVE_CHUNK_FILES_OVERRIDE.with(|slot| slot.set(Some(limit)));
            RESOLVE_CHUNK_STATS.with(|slot| slot.set((0, 0)));
            Self
        }
    }

    impl Drop for ChunkLimitGuard {
        fn drop(&mut self) {
            RESOLVE_CHUNK_FILES_OVERRIDE.with(|slot| slot.set(None));
            RESOLVE_CHUNK_STATS.with(|slot| slot.set((0, 0)));
        }
    }

    fn rich_root(tmp: &trace_testkit::TempDir) -> std::path::PathBuf {
        let root = tmp.path().to_path_buf();
        std::fs::write(
            root.join("tsconfig.json"),
            r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
        )
        .unwrap();
        root
    }

    #[test]
    fn resolve_edges_owned_chunked_matches_reference_and_bounds_chunks() {
        for prepopulate in [false, true] {
            let tmp = trace_testkit::TempDir::new("resolve-owned-diff");
            let root = rich_root(&tmp);
            let seed_dir = tmp.path().join("seed");
            std::fs::create_dir_all(&seed_dir).unwrap();
            let seed_path = seed_dir.join("seed.db");
            let (seed_store, pending) = seed_store(&seed_path, prepopulate);
            drop(seed_store);

            let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));
            let _guard = ChunkLimitGuard::new(2);

            let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
            let (out_opt, resolved_paths) =
                resolve_edges_owned(&opt_store, pending.clone(), &root, 2, None).unwrap();
            assert_eq!(
                out_opt, out_ref,
                "outcome mismatch prepopulate={prepopulate}"
            );
            assert_eq!(
                dump_state(&opt_store),
                dump_state(&ref_store),
                "state mismatch prepopulate={prepopulate}"
            );
            let expected_paths: Vec<String> =
                pending.iter().map(|file| file.path.clone()).collect();
            assert_eq!(resolved_paths, expected_paths);
            let (max_chunk, chunk_count) = RESOLVE_CHUNK_STATS.with(std::cell::Cell::get);
            assert_eq!(max_chunk, 2, "chunk size must stay bounded");
            assert_eq!(chunk_count, 4, "7 files at chunk size 2 = 4 chunks");

            // Repeat on the populated stores (re-clear + idempotent inserts).
            let out_ref2 = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
            let (out_opt2, _) =
                resolve_edges_owned(&opt_store, pending.clone(), &root, 4, None).unwrap();
            assert_eq!(out_opt2, out_ref2);
            assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
        }
    }

    #[test]
    fn resolve_edges_owned_duplicate_pending_paths_matches_reference() {
        let tmp = trace_testkit::TempDir::new("resolve-owned-dup-paths");
        let root = rich_root(&tmp);
        let seed_dir = tmp.path().join("seed");
        std::fs::create_dir_all(&seed_dir).unwrap();
        let seed_path = seed_dir.join("seed.db");
        let (seed_store, mut pending) = seed_store(&seed_path, true);
        drop(seed_store);
        pending.push(pending[0].clone());
        pending.push(pending[6].clone());
        pending.push(pending[3].clone());

        let (ref_store, opt_store) = open_clones(&seed_path, &tmp.path().join("clone"));
        let _guard = ChunkLimitGuard::new(2);
        let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        let (out_opt, resolved_paths) =
            resolve_edges_owned(&opt_store, pending.clone(), &root, 2, None).unwrap();
        assert_eq!(out_opt, out_ref);
        assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
        let expected_paths: Vec<String> = pending.iter().map(|file| file.path.clone()).collect();
        assert_eq!(resolved_paths, expected_paths);
    }

    #[test]
    fn resolve_edges_owned_uses_scoped_lookups_without_full_scans() {
        let tmp = trace_testkit::TempDir::new("resolve-owned-scoped");
        let root = rich_root(&tmp);
        let seed_dir = tmp.path().join("seed");
        std::fs::create_dir_all(&seed_dir).unwrap();
        let seed_path = seed_dir.join("seed.db");
        let (store, pending) = seed_store(&seed_path, true);

        FULL_FILE_ENTRY_LOADS.with(|loads| loads.set(0));
        FULL_SYMBOL_ENTRY_LOADS.with(|loads| loads.set(0));
        crate::integrations::resolve::FULL_SYMBOL_LOADS.with(|loads| loads.set(0));
        crate::integrations::resolve::FULL_COMPONENT_LOADS.with(|loads| loads.set(0));
        let _guard = ChunkLimitGuard::new(2);
        let (outcome, _) = resolve_edges_owned(&store, pending, &root, 2, None).unwrap();
        assert!(outcome.inserted > 0);
        assert_eq!(
            FULL_FILE_ENTRY_LOADS.with(std::cell::Cell::get),
            0,
            "chunked resolve must not full-scan files"
        );
        assert_eq!(
            FULL_SYMBOL_ENTRY_LOADS.with(std::cell::Cell::get),
            0,
            "chunked resolve must not full-scan symbols for calls"
        );
        assert_eq!(
            crate::integrations::resolve::FULL_SYMBOL_LOADS.with(std::cell::Cell::get),
            0,
            "chunked resolve must not full-scan symbols for integrations"
        );
        assert_eq!(
            crate::integrations::resolve::FULL_COMPONENT_LOADS.with(std::cell::Cell::get),
            0,
            "chunked resolve must not full-scan components"
        );
    }

    #[test]
    fn resolve_edges_preloaded_entity_clear_handles_all_tables() {
        let tmp = trace_testkit::TempDir::new("resolve-entities-all");
        let root = tmp.path().to_path_buf();
        let seed_path = root.join("seed.db");
        let store = Store::open(&seed_path).unwrap();
        let pending = vec![add_file(
            &store,
            "src/a.ts",
            Language::TypeScript,
            vec![sym("src/a.ts", "a", "function")],
            Vec::new(),
            Vec::new(),
        )];
        let file_id: i64 = store
            .connection()
            .query_row("SELECT id FROM files WHERE path = 'src/a.ts'", [], |row| {
                row.get(0)
            })
            .unwrap();
        {
            let conn = store.connection();
            for sql in [
                "INSERT INTO routes (method, uri, file_id) VALUES ('GET', '/a', ?1)",
                "INSERT INTO components (file_id, name, kind, framework) VALUES (?1, 'A', 'component', 'vue')",
                "INSERT INTO migrations (file_id, table_name, operation) VALUES (?1, 'users', 'create')",
                "INSERT INTO orm_models (file_id, name, orm) VALUES (?1, 'User', 'typeorm')",
                "INSERT INTO rn_screens (file_id, name) VALUES (?1, 'AScreen')",
            ] {
                conn.execute(sql, [file_id]).unwrap();
            }
            let model_id: i64 = conn
                .query_row(
                    "SELECT id FROM orm_models WHERE file_id = ?1",
                    [file_id],
                    |row| row.get(0),
                )
                .unwrap();
            conn.execute(
                "INSERT INTO orm_associations \
                 (source_model_id, target_model_id, target_model_name, kind, file_id, line) \
                 VALUES (?1, ?1, 'Self', 'many-to-one', ?2, 3)",
                rusqlite::params![model_id, file_id],
            )
            .unwrap();
            // An association owned by a non-pending file targeting the model:
            // clearing the model must null its target_model_id, as in persist.
            conn.execute(
                "INSERT INTO files (path, indexed_at) VALUES ('src/other.ts', datetime('now'))",
                [],
            )
            .unwrap();
            let other_id: i64 = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO orm_associations \
                 (source_model_id, target_model_id, target_model_name, kind, file_id, line) \
                 VALUES (?1, ?1, 'Other', 'many-to-one', ?2, 4)",
                rusqlite::params![model_id, other_id],
            )
            .unwrap();
        }
        store
            .connection()
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
        drop(store);

        let clone_dir = root.join("clone");
        std::fs::create_dir_all(&clone_dir).unwrap();
        let ref_path = clone_dir.join("ref.db");
        let opt_path = clone_dir.join("opt.db");
        std::fs::copy(&seed_path, &ref_path).unwrap();
        std::fs::copy(&seed_path, &opt_path).unwrap();
        let ref_store = Store::open(ref_path).unwrap();
        let opt_store = Store::open(opt_path).unwrap();

        let out_ref = reference_resolve_edges(&ref_store, &pending, &root).unwrap();
        let out_opt = resolve_edges(&opt_store, &pending, &root).unwrap();
        assert_eq!(out_opt, out_ref);
        assert_eq!(dump_state(&opt_store), dump_state(&ref_store));
    }

    #[test]
    fn resolve_edges_empty_pending_is_noop() {
        let tmp = trace_testkit::TempDir::new("resolve-empty");
        let root = tmp.path().to_path_buf();
        let store = Store::open(root.join("empty.db")).unwrap();
        let outcome = resolve_edges(&store, &[], &root).unwrap();
        assert_eq!(outcome, ResolveOutcome::default());
        let edges: i64 = store
            .connection()
            .query_row("SELECT COUNT(*) FROM edges", [], |row| row.get(0))
            .unwrap();
        assert_eq!(edges, 0);
    }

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

    #[test]
    fn bulk_fts_chunked_index_rearms_triggers_and_stays_searchable() {
        let _bulk_guard = lock_bulk_pipeline_tests();
        let files = 505usize;
        let tmp = trace_testkit::TempDir::new("pipeline-bulk-fts");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..files {
            std::fs::write(
                root.join(format!("src/f_{i:03}.ts")),
                format!("export function fn_{i}() {{ return {i}; }}\n"),
            )
            .unwrap();
        }
        let options = IndexOptions::new(root, tmp.db_path()).threads(4);
        let hook_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let lock_free = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        {
            let hook_ran = std::sync::Arc::clone(&hook_ran);
            let lock_free = std::sync::Arc::clone(&lock_free);
            let db_path = options.db_path.clone();
            AFTER_BULK_EXTRACTION_HOOK.with(|slot| {
                *slot.borrow_mut() = Some(Box::new(move || {
                    hook_ran.store(true, std::sync::atomic::Ordering::SeqCst);
                    let conn = rusqlite::Connection::open(&db_path).unwrap();
                    conn.busy_timeout(std::time::Duration::from_millis(100))
                        .unwrap();
                    let wrote = conn.execute_batch(
                        "BEGIN IMMEDIATE;\
                         INSERT OR REPLACE INTO repo_metadata (key, value) \
                         VALUES ('lock_probe', 'ok');\
                         COMMIT;",
                    );
                    assert!(
                        wrote.is_ok(),
                        "bulk extraction must not hold a write lock: {wrote:?}"
                    );
                    lock_free.store(true, std::sync::atomic::Ordering::SeqCst);
                }));
            });
        }
        let report = index_repository(&options).unwrap();
        assert!(hook_ran.load(std::sync::atomic::Ordering::SeqCst));
        assert!(lock_free.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(report.files_indexed, files);
        assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
        assert_eq!(report.symbols_indexed, files);

        let store = Store::open(&options.db_path).unwrap();
        assert_eq!(
            store.get_repo_metadata("lock_probe").unwrap().as_deref(),
            Some("ok")
        );
        assert_eq!(
            store
                .get_repo_metadata(trace_store::FTS_REBUILD_PENDING_KEY)
                .unwrap(),
            None
        );
        let triggers: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 7);
        let hits = store
            .search_symbols("fn_504", &trace_store::SearchFilter::default(), 5, 0)
            .unwrap();
        assert_eq!(hits.total, 1);
        assert_eq!(hits.hits[0].symbol.name, "fn_504");

        // Triggers remain armed for the next incremental edit.
        std::fs::write(
            root.join("src/f_504.ts"),
            "export function renamed_504() { return 1; }\n",
        )
        .unwrap();
        let report = index_repository(&options).unwrap();
        assert_eq!(report.files_indexed, 1);
        assert_eq!(report.files_skipped, files - 1);
        let store = Store::open(&options.db_path).unwrap();
        let hits = store
            .search_symbols("renamed_504", &trace_store::SearchFilter::default(), 5, 0)
            .unwrap();
        assert_eq!(hits.total, 1);
        assert_eq!(hits.hits[0].symbol.name, "renamed_504");
    }

    #[test]
    fn bulk_chunked_index_matches_non_bulk_graph_over_500_candidates() {
        let _bulk_guard = lock_bulk_pipeline_tests();
        let files = 505usize;
        let tmp = trace_testkit::TempDir::new("pipeline-bulk-parity");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        let mut rel_paths = Vec::with_capacity(files);
        for i in 0..files {
            let rel = format!("src/f_{i:03}.ts");
            let mut src = String::new();
            if i > 0 {
                src.push_str(&format!(
                    "import {{ fn_{prev} }} from \"./f_{prev:03}\";\n",
                    prev = i - 1
                ));
            }
            src.push_str(&format!(
                "export function helper_{i}() {{ return {i}; }}\n\
                 export function fn_{i}() {{ return helper_{i}(); }}\n",
            ));
            if i > 0 {
                src.push_str(&format!(
                    "export function call_prev_{i}() {{ return fn_{prev}(); }}\n",
                    prev = i - 1
                ));
            }
            std::fs::write(root.join(&rel), src).unwrap();
            rel_paths.push(rel);
        }

        // Bulk path: >500 candidates, single bulk FTS rebuild.
        let bulk_options = IndexOptions::new(root, tmp.db_path()).threads(4);
        assert!(Store::should_use_bulk_fts(files));
        let bulk_report = index_repository(&bulk_options).unwrap();
        assert_eq!(bulk_report.files_indexed, files);
        assert_eq!(bulk_report.files_failed, 0, "{:?}", bulk_report.errors);
        assert_eq!(bulk_report.edges_calls, files + (files - 1));
        assert_eq!(bulk_report.edges_imports, files - 1);
        let bulk_store = Store::open(&bulk_options.db_path).unwrap();
        let markers: i64 = bulk_store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM files WHERE metadata LIKE '%needsEdgeResolution%'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(markers, 0, "all pending markers cleared after resolution");

        // Non-bulk path: two dirty batches <=500 candidates. Every import/call
        // points to an earlier or same-batch file, so final graph must match.
        let inc_db = tmp.path().join("incremental.db");
        let inc_options = IndexOptions::new(root, &inc_db).threads(4);
        let mut inc_calls = 0usize;
        let mut inc_imports = 0usize;
        for batch in [&rel_paths[..250], &rel_paths[250..]] {
            let report = index_paths(&inc_options, batch).unwrap();
            assert_eq!(report.files_failed, 0, "{:?}", report.errors);
            inc_calls += report.edges_calls;
            inc_imports += report.edges_imports;
        }
        assert_eq!(inc_calls, bulk_report.edges_calls);
        assert_eq!(inc_imports, bulk_report.edges_imports);

        let inc_store = Store::open(&inc_db).unwrap();
        let bulk_state = dump_state(&bulk_store);
        let inc_state = dump_state(&inc_store);
        // Node/edge row ids depend on batch interleaving (bulk creates every
        // file node before resolving edges; incremental creates symbol nodes
        // during each batch's resolve), so those two tables are compared by
        // their logical identity below. The remaining tables keep exact ids.
        for (name, bulk_rows, inc_rows) in [
            ("edge_types", &bulk_state[0], &inc_state[0]),
            ("routes", &bulk_state[3], &inc_state[3]),
            ("components", &bulk_state[4], &inc_state[4]),
            ("orm_models", &bulk_state[5], &inc_state[5]),
            ("orm_associations", &bulk_state[6], &inc_state[6]),
            ("files", &bulk_state[7], &inc_state[7]),
        ] {
            assert_eq!(bulk_rows, inc_rows, "table {name} differs");
        }
        let nodes_sql = "SELECT node_type, ref_id FROM nodes ORDER BY node_type, ref_id";
        assert_eq!(
            dump_sql(bulk_store.connection(), nodes_sql),
            dump_sql(inc_store.connection(), nodes_sql),
            "node identity sets differ"
        );
        let edges_sql = "SELECT sn.node_type, sn.ref_id, tn.node_type, tn.ref_id, \
                                et.name, e.resolved, COALESCE(e.metadata, ''), \
                                e.is_cross_ws, e.resolution_tier, e.confidence \
                         FROM edges e \
                         JOIN nodes sn ON sn.id = e.source_node_id \
                         JOIN nodes tn ON tn.id = e.target_node_id \
                         JOIN edge_types et ON et.id = e.edge_type_id \
                         ORDER BY 1, 2, 3, 4, 5, 6, 7, 8, 9, 10";
        assert_eq!(
            dump_sql(bulk_store.connection(), edges_sql),
            dump_sql(inc_store.connection(), edges_sql),
            "logical edge sets differ"
        );
        let symbols_sql = "SELECT id, file_id, symbol_id, name, kind, COALESCE(fqn, ''), \
                           COALESCE(signature, ''), byte_start, byte_end, line_start, line_end \
                           FROM symbols ORDER BY id";
        assert_eq!(
            dump_sql(bulk_store.connection(), symbols_sql),
            dump_sql(inc_store.connection(), symbols_sql)
        );
        assert_eq!(bulk_store.stats().unwrap().files, files as i64);
        assert_eq!(bulk_store.stats().unwrap().edges, 1513);
    }

    #[test]
    fn extract_file_outcome_converts_offsets_only_for_non_ascii() {
        let tmp = trace_testkit::TempDir::new("pipeline-offsets");
        let root = tmp.path();
        let registry = ParserRegistry::new();
        let integrations = ProjectIntegrations::default();
        let cases = [
            (
                "src/ascii.ts",
                "export function greet(name: string) {\n  return 'hello ' + name;\n}\n",
            ),
            (
                "src/unicode.ts",
                "// café 😀 привет\nexport function greet(name: string) {\n  return 'héllo ' + name;\n}\n",
            ),
        ];
        for (rel, source) in cases {
            trace_testkit::write_file(root, rel, source);
            let file = WalkedFile {
                relative_path: rel.to_string(),
                size: source.len() as u64,
                mtime_ms: None,
            };
            let outcome = extract_file_outcome(
                &file,
                root,
                true,
                None,
                None,
                true,
                &registry,
                &integrations,
            );
            let FileOutcome::Parsed { extracted, .. } = outcome else {
                panic!("expected parsed outcome for {rel}");
            };
            assert_eq!(extracted.path, rel);
            let raw = registry.parse_file(rel, source).unwrap().unwrap();
            assert_eq!(extracted.symbols.len(), raw.symbols.len());
            for (actual, raw_symbol) in extracted.symbols.iter().zip(raw.symbols.iter()) {
                assert_eq!(
                    actual.byte_start,
                    trace_store::utf8_byte_to_utf16_offset(source, raw_symbol.byte_start),
                    "{rel}: start for {}",
                    actual.symbol_id
                );
                assert_eq!(
                    actual.byte_end,
                    trace_store::utf8_byte_to_utf16_offset(source, raw_symbol.byte_end),
                    "{rel}: end for {}",
                    actual.symbol_id
                );
            }
            if source.is_ascii() {
                for (actual, raw_symbol) in extracted.symbols.iter().zip(raw.symbols.iter()) {
                    assert_eq!(actual.byte_start, raw_symbol.byte_start);
                    assert_eq!(actual.byte_end, raw_symbol.byte_end);
                }
            } else {
                let greet = extracted
                    .symbols
                    .iter()
                    .find(|s| s.name == "greet")
                    .expect("greet symbol");
                let sliced = trace_store::slice_utf16_source(
                    source,
                    greet.byte_start as i64,
                    greet.byte_end as i64,
                );
                assert!(sliced.contains("function greet"), "sliced: {sliced}");
            }
        }
    }

    #[test]
    #[cfg(debug_assertions)]
    fn full_reindex_projects_paths_and_existing_meta_without_full_file_loads() {
        let tmp = trace_testkit::TempDir::new("pipeline-f1-projections");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "export function a() { return 1; }\n").unwrap();
        std::fs::write(root.join("src/b.ts"), "export function b() { return 2; }\n").unwrap();
        std::fs::write(root.join("src/c.ts"), "export function c() { return 3; }\n").unwrap();
        let options = IndexOptions::new(&root, tmp.path().join("index.db")).threads(2);
        let first = index_repository(&options).unwrap();
        assert_eq!(first.files_indexed, 3);
        assert!(first.errors.is_empty(), "{:?}", first.errors);

        // Deleting a file exercises prune through the path-only projection.
        // This run also refreshes web integrations (which may load files), so
        // reset the counters before the warm no-change run below.
        std::fs::remove_file(root.join("src/b.ts")).unwrap();
        let pruned = index_repository(&options).unwrap();
        assert_eq!(pruned.files_removed, 1);
        assert!(pruned.errors.is_empty(), "{:?}", pruned.errors);

        trace_store::store::reset_index_load_counters();
        EXISTING_FILES_LOADS.with(|loads| loads.set(0));
        EXISTING_META_PROJECTION_LOADS.with(|loads| loads.set(0));
        PRUNE_PATH_PROJECTION_LOADS.with(|loads| loads.set(0));
        let warm = index_repository(&options).unwrap();
        assert_eq!(warm.files_indexed, 0);
        assert_eq!(warm.files_skipped, 2);
        assert_eq!(warm.files_removed, 0);
        assert!(warm.errors.is_empty(), "{:?}", warm.errors);

        let counters = trace_store::store::index_load_counters();
        assert_eq!(
            counters.list_files, 0,
            "production index_repository must not call Store::list_files"
        );
        assert_eq!(
            counters.full_file_row_decodes, 0,
            "production index_repository must not decode full FileRow rows"
        );
        assert_eq!(
            counters.list_file_paths, 1,
            "prune must use the path-only projection"
        );
        assert_eq!(
            counters.load_existing_file_meta, 1,
            "existing-file gate must use the metadata projection"
        );
        assert_eq!(counters.get_existing_file_meta_by_paths, 0);
        assert_eq!(EXISTING_FILES_LOADS.with(std::cell::Cell::get), 1);
        assert_eq!(EXISTING_META_PROJECTION_LOADS.with(std::cell::Cell::get), 1);
        assert_eq!(PRUNE_PATH_PROJECTION_LOADS.with(std::cell::Cell::get), 1);
    }

    #[test]
    fn bulk_pipeline_mixed_outcomes_and_errors_match_serial_path() {
        let _bulk_guard = lock_bulk_pipeline_tests();
        let files = 505usize;
        let tmp = trace_testkit::TempDir::new("pipeline-bulk-mixed");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let mut paths = Vec::with_capacity(files);
        for i in 0..files {
            let rel = format!("src/f_{i:03}.ts");
            std::fs::write(root.join(&rel), format!("export const v_{i} = {i};\n")).unwrap();
            paths.push(rel);
        }
        let bulk_db = tmp.path().join("bulk.db");
        let reference_db = tmp.path().join("reference.db");
        let bulk_options = IndexOptions::new(&root, &bulk_db).threads(4);
        let reference_options = IndexOptions::new(&root, &reference_db).threads(4);
        index_repository(&bulk_options).unwrap();
        index_repository(&reference_options).unwrap();

        // Bump mtimes so every file is a candidate, while producing a mix of
        // Ok (changed content), Failed (invalid UTF-8) and Skipped (same hash).
        std::thread::sleep(std::time::Duration::from_millis(25));
        let invalid = [7usize, 123, 255, 333, 504];
        let changed = [0usize, 64, 128, 256, 400];
        for (i, rel) in paths.iter().enumerate() {
            let path = root.join(rel);
            if invalid.contains(&i) {
                std::fs::write(&path, [0xffu8, 0xfe, 0x00, 0x80]).unwrap();
            } else if changed.contains(&i) {
                std::fs::write(&path, format!("export const changed_{i} = {i};\n")).unwrap();
            } else {
                std::fs::write(&path, format!("export const v_{i} = {i};\n")).unwrap();
            }
        }

        let walk_report = walk_repo_report(&root, &WalkOptions::default()).unwrap();
        let walked = walk_report.files;
        assert_eq!(walked.len(), files);

        let store_bulk = Store::open(&bulk_db).unwrap();
        let store_reference = Store::open(&reference_db).unwrap();
        let existing = store_bulk.load_existing_file_meta().unwrap();
        let registry = ParserRegistry::new();
        let integrations = ProjectIntegrations::detect(&root, &walked);
        let mut planned = Vec::with_capacity(walked.len());
        for (index, file) in walked.iter().enumerate() {
            let parse_supported = registry.supports(&file.relative_path);
            let integration_only_lang = if parse_supported {
                None
            } else {
                integrations.integration_only_language(&file.relative_path)
            };
            planned.push(PlannedTask {
                index,
                parse_supported,
                integration_only_lang,
            });
        }

        let mut bulk_report = new_report(&root, &bulk_db);
        let mut reference_report = new_report(&root, &reference_db);
        let mut bulk_pending = Vec::new();
        let mut reference_pending = Vec::new();
        index_bulk_candidates(
            &store_bulk,
            &registry,
            &integrations,
            &walked,
            &existing,
            &bulk_options,
            &planned,
            &root,
            &mut bulk_report,
            &mut bulk_pending,
        )
        .unwrap();
        persist_planned(
            &store_reference,
            &registry,
            &integrations,
            &walked,
            &existing,
            &reference_options,
            &planned,
            &root,
            &mut reference_report,
            &mut reference_pending,
        )
        .unwrap();
        finish_edges(
            &store_bulk,
            bulk_pending,
            &root,
            &mut bulk_report,
            resolve_thread_count(&bulk_options),
            None,
        )
        .unwrap();
        finish_edges(
            &store_reference,
            reference_pending,
            &root,
            &mut reference_report,
            resolve_thread_count(&reference_options),
            None,
        )
        .unwrap();

        let expected_errors: Vec<String> = [
            "src/f_007.ts",
            "src/f_123.ts",
            "src/f_255.ts",
            "src/f_333.ts",
            "src/f_504.ts",
        ]
        .iter()
        .map(|rel| format!("{rel}: invalid UTF-8"))
        .collect();
        assert_eq!(bulk_report.errors, expected_errors);
        assert_eq!(bulk_report.errors, reference_report.errors);
        assert_eq!(bulk_report.files_indexed, 5);
        assert_eq!(bulk_report.files_failed, 5);
        assert_eq!(bulk_report.files_skipped, files - 10);
        assert_eq!(bulk_report.files_indexed, reference_report.files_indexed);
        assert_eq!(bulk_report.files_failed, reference_report.files_failed);
        assert_eq!(bulk_report.files_skipped, reference_report.files_skipped);
        assert_eq!(
            bulk_report.symbols_indexed,
            reference_report.symbols_indexed
        );
        assert_eq!(bulk_report.edges_calls, reference_report.edges_calls);
        assert_eq!(bulk_report.edges_imports, reference_report.edges_imports);
        assert_eq!(
            dump_state(&store_bulk),
            dump_state(&store_reference),
            "bulk overlap pipeline must match the non-bulk serial path"
        );
    }

    #[test]
    fn bulk_pipeline_bounds_in_flight_batches_to_two() {
        let _bulk_guard = lock_bulk_pipeline_tests();
        let files = 505usize;
        let tmp = trace_testkit::TempDir::new("pipeline-bulk-bounded");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..files {
            std::fs::write(
                root.join(format!("src/f_{i:03}.ts")),
                format!("export function fn_{i}() {{ return {i}; }}\n"),
            )
            .unwrap();
        }
        let options = IndexOptions::new(&root, tmp.path().join("index.db")).threads(4);
        reset_bulk_pipeline_gauge();
        BEFORE_BULK_APPLY_HOOK.with(|slot| {
            *slot.borrow_mut() = Some(Box::new(|| {
                // Wait until the producer also marks a batch in flight so the
                // consumer applies while the next batch is being extracted.
                let deadline = Instant::now() + std::time::Duration::from_secs(5);
                while BULK_PIPELINE_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst) < 2
                    && Instant::now() < deadline
                {
                    std::thread::yield_now();
                }
            }));
        });
        let report = index_repository(&options).unwrap();
        assert_eq!(report.files_indexed, files);
        assert_eq!(report.files_failed, 0, "{:?}", report.errors);
        assert_eq!(
            bulk_pipeline_max_in_flight(),
            2,
            "expected one batch being persisted and one being extracted"
        );
        assert_eq!(
            BULK_PIPELINE_IN_FLIGHT.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    #[test]
    fn strip_symbol_payload_keeps_ids_and_drops_names() {
        let mut symbols = vec![sym("src/a.ts", "kept", "function")];
        symbols[0].fqn = Some("A.kept".to_string());
        symbols[0].signature = Some("function kept()".to_string());
        symbols[0].metadata = Some(serde_json::json!({"cyclomatic": 3}));
        let id = symbols[0].symbol_id.clone();
        strip_symbol_payload(&mut symbols);
        assert_eq!(symbols.len(), 1);
        assert_eq!(symbols[0].symbol_id, id);
        assert!(symbols[0].name.is_empty());
        assert!(symbols[0].kind.is_empty());
        assert!(symbols[0].fqn.is_none());
        assert!(symbols[0].signature.is_none());
        assert!(symbols[0].metadata.is_none());
    }

    #[test]
    fn resolve_scratch_trim_caps_retained_capacities() {
        let mut scratch = ResolveScratch {
            buckets: (0..(RESOLVE_RETAIN_BUCKETS * 2))
                .map(|i| vec![i; RESOLVE_RETAIN_BUCKET_ENTRIES * 2])
                .collect(),
            file_paths: (0..(RESOLVE_RETAIN_FILE_PATHS * 2))
                .map(|i| format!("src/f_{i}.ts"))
                .collect(),
            edges: (0..(RESOLVE_RETAIN_EDGES * 2))
                .map(|i| {
                    EdgeSpec::new(
                        NodeRef::Symbol(format!("src/a.ts::a{i}#function")),
                        NodeRef::Symbol(format!("src/b.ts::b{i}#function")),
                        "calls",
                    )
                })
                .collect(),
        };
        let before_edges = scratch.edges.capacity();
        let before_files = scratch.file_paths.capacity();
        assert!(scratch.buckets.len() > RESOLVE_RETAIN_BUCKETS);
        assert!(before_edges > RESOLVE_RETAIN_EDGES);
        assert!(before_files > RESOLVE_RETAIN_FILE_PATHS);

        scratch.trim_retained();
        assert!(scratch.buckets.len() <= RESOLVE_RETAIN_BUCKETS);
        assert!(scratch.buckets.capacity() <= RESOLVE_RETAIN_BUCKETS);
        assert!(scratch
            .buckets
            .iter()
            .all(|bucket| bucket.is_empty() && bucket.capacity() <= RESOLVE_RETAIN_BUCKET_ENTRIES));
        assert!(scratch.file_paths.is_empty());
        assert!(scratch.file_paths.capacity() <= RESOLVE_RETAIN_FILE_PATHS);
        assert!(scratch.file_paths.capacity() < before_files);
        assert!(scratch.edges.is_empty());
        assert!(scratch.edges.capacity() <= RESOLVE_RETAIN_EDGES);
        assert!(scratch.edges.capacity() < before_edges);
    }

    #[test]
    fn index_paths_scoped_queries_skip_full_file_load_and_path_scan() {
        let tmp = trace_testkit::TempDir::new("pipeline-scoped-index");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"devDependencies":{"vue":"^3"}}"#,
        )
        .unwrap();
        std::fs::write(root.join("src/App.vue"), "<template><div/></template>\n").unwrap();
        std::fs::write(root.join("src/app.ts"), "export const app = 1;\n").unwrap();
        let options = IndexOptions::new(root, tmp.db_path());
        index_repository(&options).unwrap();

        EXISTING_FILES_LOADS.with(|loads| loads.set(0));
        crate::integrations::DETECT_FROM_PATHS_CALLS.with(|calls| calls.set(0));
        std::fs::write(root.join("src/app.ts"), "export const app = 2;\n").unwrap();
        let report = index_paths(&options, &["src/app.ts".to_string()]).unwrap();
        assert_eq!(report.files_indexed, 1);
        assert_eq!(report.files_removed, 0);
        assert_eq!(
            EXISTING_FILES_LOADS.with(std::cell::Cell::get),
            0,
            "index_paths must not load the whole files table"
        );
        assert_eq!(
            crate::integrations::DETECT_FROM_PATHS_CALLS.with(std::cell::Cell::get),
            0,
            "index_paths must not scan all known paths for detection"
        );

        let store = Store::open(&options.db_path).unwrap();
        assert!(store.get_file_by_path("src/App.vue").unwrap().is_some());
        assert!(store.get_file_by_path("src/app.ts").unwrap().is_some());

        // Prune only the deleted dirty .vue path (and detection then sees the
        // remaining DB flags through the scoped EXISTS probes).
        std::fs::remove_file(root.join("src/App.vue")).unwrap();
        let report = index_paths(&options, &["src/App.vue".to_string()]).unwrap();
        assert_eq!(report.files_removed, 1);
        assert_eq!(report.files_scanned, 0);
        let store = Store::open(&options.db_path).unwrap();
        assert!(store.get_file_by_path("src/App.vue").unwrap().is_none());
        assert!(store.get_file_by_path("src/app.ts").unwrap().is_some());
        assert_eq!(EXISTING_FILES_LOADS.with(std::cell::Cell::get), 0);
        assert_eq!(
            crate::integrations::DETECT_FROM_PATHS_CALLS.with(std::cell::Cell::get),
            0
        );
    }

    fn planned_tasks_for(
        files: &[WalkedFile],
        registry: &ParserRegistry,
        integrations: &ProjectIntegrations,
    ) -> Vec<PlannedTask> {
        files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let parse_supported = registry.supports(&file.relative_path);
                let integration_only_lang = if parse_supported {
                    None
                } else {
                    integrations.integration_only_language(&file.relative_path)
                };
                PlannedTask {
                    index,
                    parse_supported,
                    integration_only_lang,
                }
            })
            .collect()
    }

    #[test]
    fn warm_reindex_skips_unchanged_files_without_reads_or_hashes() {
        let tmp = trace_testkit::TempDir::new("pipeline-stat-gate-warm");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "export function a() { return 1; }\n").unwrap();
        std::fs::write(root.join("src/b.ts"), "export function b() { return 2; }\n").unwrap();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/blob.bin"), [0u8, 1, 2, 3]).unwrap();
        let options = IndexOptions::new(&root, tmp.db_path()).threads(1);
        let cold = index_repository(&options).unwrap();
        assert_eq!(cold.files_indexed, 2);
        assert_eq!(cold.files_unsupported, 1);
        assert!(cold.errors.is_empty(), "{:?}", cold.errors);

        reset_extract_io_counters();
        let warm = index_repository(&options).unwrap();
        assert_eq!(warm.files_indexed, 0);
        assert_eq!(warm.files_skipped, 2);
        assert_eq!(warm.files_scanned, 2);
        assert_eq!(warm.files_unsupported, 1);
        assert!(warm.errors.is_empty(), "{:?}", warm.errors);
        assert_eq!(
            extract_io_counts(),
            (0, 0),
            "stat-unchanged files must skip before read+hash"
        );
    }

    #[test]
    fn stat_gate_reindexes_changed_files_and_keeps_hash_skip() {
        let tmp = trace_testkit::TempDir::new("pipeline-stat-gate-change");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let a_rel = "src/a.ts";
        let b_rel = "src/b.ts";
        let c_rel = "src/c.ts";
        std::fs::write(root.join(a_rel), "export function a() { return 1; }\n").unwrap();
        std::fs::write(root.join(b_rel), "export function b() { return 2; }\n").unwrap();
        std::fs::write(root.join(c_rel), "export function c() { return 3; }\n").unwrap();
        let options = IndexOptions::new(&root, tmp.db_path()).threads(1);
        let cold = index_repository(&options).unwrap();
        assert_eq!(cold.files_indexed, 3);
        assert!(cold.errors.is_empty(), "{:?}", cold.errors);

        // Sleep so rewritten files get a different millisecond mtime.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let a_new = "export function a() { return 10; } // longer\n";
        let b_new = "export function b() { return 9; }\n";
        assert_eq!(
            b_new.len(),
            "export function b() { return 2; }\n".len(),
            "same-size content swap"
        );
        std::fs::write(root.join(a_rel), a_new).unwrap();
        std::fs::write(root.join(b_rel), b_new).unwrap();
        // c.ts: mtime drifts, content is byte-identical -> must be read+hashed
        // (stat gate falls through) and then skipped by the hash check.
        std::fs::OpenOptions::new()
            .write(true)
            .open(root.join(c_rel))
            .unwrap()
            .set_modified(std::time::SystemTime::now())
            .unwrap();

        reset_extract_io_counters();
        let warm = index_repository(&options).unwrap();
        assert_eq!(warm.files_indexed, 2, "a.ts and b.ts must be reindexed");
        assert_eq!(warm.files_skipped, 1, "c.ts matches by hash after re-read");
        assert_eq!(warm.errors.len(), 0, "{:?}", warm.errors);
        assert_eq!(
            extract_io_counts(),
            (3, 3),
            "changed stat must read+hash; unchanged stat must not"
        );
        let store = Store::open(&options.db_path).unwrap();
        let a_row = store.get_file_by_path(a_rel).unwrap().unwrap();
        assert_eq!(
            a_row.content_hash.as_deref(),
            Some(sha256_hex(a_new.as_bytes()).as_str())
        );
        let b_row = store.get_file_by_path(b_rel).unwrap().unwrap();
        assert_eq!(
            b_row.content_hash.as_deref(),
            Some(sha256_hex(b_new.as_bytes()).as_str())
        );
    }

    #[test]
    fn force_reindex_bypasses_stat_gate() {
        let tmp = trace_testkit::TempDir::new("pipeline-stat-gate-force");
        let root = tmp.path().join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.ts"), "export function a() { return 1; }\n").unwrap();
        std::fs::write(root.join("src/b.ts"), "export function b() { return 2; }\n").unwrap();
        let options = IndexOptions::new(&root, tmp.db_path()).threads(1);
        assert_eq!(index_repository(&options).unwrap().files_indexed, 2);

        reset_extract_io_counters();
        let forced = IndexOptions::new(&root, tmp.db_path())
            .threads(1)
            .force(true);
        let report = index_repository(&forced).unwrap();
        assert_eq!(report.files_indexed, 2);
        assert_eq!(report.files_skipped, 0);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            extract_io_counts(),
            (2, 2),
            "force must read+hash even with matching stat"
        );
    }

    #[test]
    fn candidate_count_excludes_unsupported_files() {
        let files = vec![
            WalkedFile {
                relative_path: "src/a.ts".to_string(),
                size: 10,
                mtime_ms: Some(1_000),
            },
            WalkedFile {
                relative_path: "assets/logo.bin".to_string(),
                size: 20,
                mtime_ms: Some(1_000),
            },
            WalkedFile {
                relative_path: "assets/data.bin".to_string(),
                size: 30,
                mtime_ms: Some(1_000),
            },
        ];
        let registry = ParserRegistry::new();
        let integrations = ProjectIntegrations::default();
        let planned = planned_tasks_for(&files, &registry, &integrations);
        let mut existing = HashMap::new();

        // New files: only the supported one is a candidate.
        assert_eq!(candidate_count(&files, &existing, &planned, false), 1);
        assert_eq!(candidate_count(&files, &existing, &planned, true), 1);

        existing.insert(
            "src/a.ts".to_string(),
            FileRow {
                content_hash: Some("hash".to_string()),
                metadata: None,
                byte_length: Some(10),
                mtime_ms: Some(1_000),
            },
        );
        assert_eq!(
            candidate_count(&files, &existing, &planned, false),
            0,
            "stat-unchanged supported file is not a candidate"
        );
        assert_eq!(
            candidate_count(&files, &existing, &planned, true),
            1,
            "force keeps supported files as candidates (unsupported still excluded)"
        );

        // Size drift -> candidate.
        existing.get_mut("src/a.ts").unwrap().byte_length = Some(11);
        assert_eq!(candidate_count(&files, &existing, &planned, false), 1);
        // Missing content hash -> must re-read to populate it.
        let row = existing.get_mut("src/a.ts").unwrap();
        row.byte_length = Some(10);
        row.content_hash = None;
        assert_eq!(candidate_count(&files, &existing, &planned, false), 1);
        // Pending edge-resolution marker -> candidate even with matching stat.
        let row = existing.get_mut("src/a.ts").unwrap();
        row.content_hash = Some("hash".to_string());
        row.metadata = Some(r#"{"needsEdgeResolution":true}"#.to_string());
        assert_eq!(candidate_count(&files, &existing, &planned, false), 1);
    }

    #[test]
    fn bulk_fts_selection_ignores_unsupported_files() {
        let registry = ParserRegistry::new();
        let integrations = ProjectIntegrations::default();
        let make_files = |supported: usize, unsupported: usize| -> Vec<WalkedFile> {
            let mut files = Vec::with_capacity(supported + unsupported);
            for i in 0..supported {
                files.push(WalkedFile {
                    relative_path: format!("src/f_{i:05}.ts"),
                    size: 10,
                    mtime_ms: Some(1_000),
                });
            }
            for i in 0..unsupported {
                files.push(WalkedFile {
                    relative_path: format!("assets/blob_{i:05}.bin"),
                    size: 20,
                    mtime_ms: Some(1_000),
                });
            }
            files
        };

        // thewed-like warm: supported files are stat-unchanged rows; the
        // thousands of unsupported files are absent from `files` and must not
        // count toward the bulk-FTS threshold.
        let files = make_files(100, 1_500);
        let planned = planned_tasks_for(&files, &registry, &integrations);
        let mut existing = HashMap::new();
        for i in 0..100 {
            existing.insert(
                format!("src/f_{i:05}.ts"),
                FileRow {
                    content_hash: Some(format!("hash-{i}")),
                    metadata: None,
                    byte_length: Some(10),
                    mtime_ms: Some(1_000),
                },
            );
        }
        let warm_candidates = candidate_count(&files, &existing, &planned, false);
        assert_eq!(warm_candidates, 0);
        assert!(!Store::should_use_bulk_fts(warm_candidates));

        // Cold-like small supported set plus many unsupported files must stay
        // on the incremental path (old count: 1,600 -> bulk=true).
        let cold_candidates = candidate_count(&files, &HashMap::new(), &planned, false);
        assert_eq!(cold_candidates, 100);
        assert!(!Store::should_use_bulk_fts(cold_candidates));

        // Above-threshold supported set still selects bulk FTS.
        let big = make_files(505, 1_500);
        let big_planned = planned_tasks_for(&big, &registry, &integrations);
        let big_candidates = candidate_count(&big, &HashMap::new(), &big_planned, false);
        assert_eq!(big_candidates, 505);
        assert!(Store::should_use_bulk_fts(big_candidates));
    }
}
