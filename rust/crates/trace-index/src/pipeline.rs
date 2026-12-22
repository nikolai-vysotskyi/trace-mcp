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
use serde::{Deserialize, Serialize};

use trace_core::{
    CallSite, EdgeSpec, ExtractedFile, ExtractedSymbol, FileRow, ImportRef, Language, NodeRef,
    Result, TraceConfig, TraceError,
};
use trace_parse::integrations::IntegrationOutput;
use trace_parse::util::sha256_hex;
use trace_parse::ParserRegistry;
use trace_store::{utf8_to_utf16_offset_map, Store};

use crate::integrations::persist;
use crate::integrations::resolve::{node_key, EdgeIndexes};
use crate::integrations::ProjectIntegrations;
use crate::resolvers;
use crate::walk::{walk_repo_report, WalkOptions, WalkReport, WalkedFile};

/// Options for `index_repository`.
#[derive(Debug, Clone)]
pub struct IndexOptions {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub ignored_dirs: Vec<String>,
    pub max_file_bytes: u64,
    /// Re-parse every file even when the content hash is unchanged.
    pub force: bool,
    /// Extraction worker threads. `None` resolves from the environment
    /// (`TRACE_INDEX_THREADS`, then `TRACE_MCP_WORKERS`, then
    /// `RAYON_NUM_THREADS`) and finally `min(available_parallelism, 8)`.
    /// `Some(0)` or env `0` keeps extraction single-threaded.
    pub threads: Option<usize>,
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
            threads: None,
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
    run_web_integrations_if_needed(&store, &root, &mut report, !had_pending)?;

    report.duration_ms = started.elapsed().as_millis() as u64;
    Ok(report)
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

    let store = Store::open(&db_path)?;
    let registry = ParserRegistry::new();
    let walk_options = WalkOptions {
        ignored_dirs: options.ignored_dirs.clone(),
        max_file_bytes: options.max_file_bytes,
    };
    let mut report = new_report(&root, &db_path);

    let mut requested: Vec<String> = paths
        .iter()
        .filter_map(|raw| dirty_relative_path(&root, raw.as_ref()))
        .collect();
    requested.sort();
    requested.dedup();

    let existing = load_existing_files(&store)?;
    let mut candidates: Vec<WalkedFile> = Vec::new();
    let mut removed: HashSet<String> = HashSet::new();
    for rel in &requested {
        match resolve_dirty_file(&root, rel, &walk_options) {
            DirtyResolution::Candidate(file) => candidates.push(file),
            DirtyResolution::Excluded => {
                // Absent, non-regular, symlinked ancestor/file, hidden/ignored
                // or oversize: a full walk would omit (and prune) exactly this
                // path; never prune others.
                if existing.contains_key(rel) && store.delete_file(rel)? {
                    report.files_removed += 1;
                    removed.insert(rel.clone());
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

    let known_paths: Vec<String> = existing
        .keys()
        .filter(|path| !removed.contains(*path))
        .cloned()
        .chain(candidates.iter().map(|file| file.relative_path.clone()))
        .collect();
    let integrations =
        ProjectIntegrations::detect_from_paths(&root, known_paths.iter().map(String::as_str));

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
    run_web_integrations_if_needed(&store, &root, &mut report, !had_pending)?;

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

fn load_existing_files(store: &Store) -> Result<HashMap<String, FileRow>> {
    Ok(store
        .list_files()?
        .into_iter()
        .map(|file| (file.path.clone(), file))
        .collect())
}

/// Normalize a dirty-set path to a repo-relative forward-slash path. Absolute
/// paths are accepted when they lie inside `root`; paths escaping `root` are
/// ignored.
fn dirty_relative_path(root: &Path, raw: &str) -> Option<String> {
    let cleaned = raw.replace('\\', "/");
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
        absolute_path: current,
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

fn extract_file_outcome(
    file: &WalkedFile,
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

    let bytes = match std::fs::read(&file.absolute_path) {
        Ok(bytes) => bytes,
        Err(err) => return FileOutcome::Failed(format!("{rel}: read failed: {err}")),
    };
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
    let parsed_language = Language::from_path(Path::new(rel));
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

/// Count files the incremental gate will actually send through extraction,
/// mirroring TS TRA-1536/TRA-1541 (`useFtsRebuild` sized by candidates, not
/// the whole walk). `force` keeps every walked file a candidate.
fn candidate_count(
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    force: bool,
) -> usize {
    if force {
        return files.len();
    }
    files
        .iter()
        .filter(|file| match existing.get(&file.relative_path) {
            None => true,
            Some(row) => needs_edge_resolution(row) || !unchanged_by_stat(file, row),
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
                        symbols,
                        calls,
                        imports,
                        ..
                    } = *extracted;
                    report.symbols_indexed += symbols.len();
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
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
) -> Result<()> {
    let threads = resolve_thread_count(options);
    let mut buffered: Vec<(usize, FileOutcome)> =
        Vec::with_capacity(PERSIST_WRITE_CHUNK.min(planned.len()));
    if threads <= 1 || planned.len() <= 1 {
        for task in planned {
            let file = &files[task.index];
            let outcome = extract_file_outcome(
                file,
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
            report,
            pending,
            &mut buffered,
            threads,
        )?;
    }
    flush_outcomes(store, files, &mut buffered, report, pending)
}

#[cfg(test)]
thread_local! {
    /// Test hook fired after bulk-path extraction and before the write
    /// transaction opens (used to prove the write lock is not held while
    /// files are read/parsed).
    static AFTER_BULK_EXTRACTION_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn run_after_bulk_extraction_hook() {
    AFTER_BULK_EXTRACTION_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}

/// Extract all planned files upfront (parallel reads/hashing/parsing) without
/// holding any write transaction. Used by the bulk-FTS path so the write lock
/// is acquired only for persistence + FTS rebuild, never across extraction.
/// Parsed outcomes keep UTF-16 offsets and drop full source text, bounding the
/// memory retained between extraction and persistence.
fn extract_all_planned(
    registry: &ParserRegistry,
    integrations: &ProjectIntegrations,
    files: &[WalkedFile],
    existing: &HashMap<String, FileRow>,
    options: &IndexOptions,
    planned: &[PlannedTask],
) -> Result<Vec<(usize, FileOutcome)>> {
    let threads = resolve_thread_count(options);
    let mut outcomes: Vec<(usize, FileOutcome)> = Vec::with_capacity(planned.len());
    if threads <= 1 || planned.len() <= 1 {
        for task in planned {
            let file = &files[task.index];
            let outcome = extract_file_outcome(
                file,
                task.parse_supported,
                task.integration_only_lang,
                existing.get(&file.relative_path),
                options.force,
                registry,
                integrations,
            );
            outcomes.push((task.index, outcome));
        }
    } else {
        let batch_size = threads.saturating_mul(4).max(1);
        let force = options.force;
        let pool = shared_thread_pool(threads)?;
        for batch in planned.chunks(batch_size) {
            let batch_outcomes: Vec<_> = pool.install(|| {
                batch
                    .par_iter()
                    .map(|task| {
                        let file = &files[task.index];
                        let existing_row = existing.get(&file.relative_path);
                        catch_unwind(AssertUnwindSafe(|| {
                            extract_file_outcome(
                                file,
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
            for (task, outcome) in batch.iter().zip(batch_outcomes) {
                match outcome {
                    Ok(outcome) => outcomes.push((task.index, outcome)),
                    Err(payload) => std::panic::resume_unwind(payload),
                }
            }
        }
    }
    Ok(outcomes)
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

    let mut pending: Vec<PendingFile> = Vec::new();
    let use_bulk_fts = Store::should_use_bulk_fts(candidate_count(files, existing, options.force));
    if use_bulk_fts {
        // Extraction (file I/O, hashing, parsing, integration extraction) runs
        // BEFORE any write transaction so concurrent writers are not blocked
        // behind a long bulk-index lock. Only persistence + FTS rebuild run
        // inside `with_bulk_fts`; parsed offsets are already UTF-16 and source
        // text is dropped, keeping buffered outcomes memory-bounded.
        let mut outcomes =
            extract_all_planned(registry, integrations, files, existing, options, &planned)?;
        #[cfg(test)]
        run_after_bulk_extraction_hook();
        let has_persistable = outcomes.iter().any(|(_, outcome)| {
            matches!(
                outcome,
                FileOutcome::Parsed { .. } | FileOutcome::IntegrationOnly { .. }
            )
        });
        if has_persistable {
            store
                .with_bulk_fts(|s| flush_outcomes(s, files, &mut outcomes, report, &mut pending))?;
        } else {
            flush_outcomes(store, files, &mut outcomes, report, &mut pending)?;
        }
    } else {
        persist_planned(
            store,
            registry,
            integrations,
            files,
            existing,
            options,
            &planned,
            report,
            &mut pending,
        )?;
    }

    let had_pending = !pending.is_empty();
    finish_edges(store, pending, root, report)?;
    Ok(had_pending)
}

/// Long-lived rayon pool reused across index runs for a given worker count
/// (one shared pool per distinct resolved thread count).
fn shared_thread_pool(threads: usize) -> Result<Arc<rayon::ThreadPool>> {
    static POOLS: OnceLock<Mutex<HashMap<usize, Arc<rayon::ThreadPool>>>> = OnceLock::new();
    let pools = POOLS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut pools = pools
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(pool) = pools.get(&threads) {
        return Ok(Arc::clone(pool));
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|index| format!("trace-index-{index}"))
        .build()
        .map_err(|err| TraceError::Io(std::io::Error::other(err.to_string())))?;
    let pool = Arc::new(pool);
    pools.insert(threads, Arc::clone(&pool));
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
    report: &mut IndexReport,
    pending: &mut Vec<PendingFile>,
    buffered: &mut Vec<(usize, FileOutcome)>,
    threads: usize,
) -> Result<()> {
    let batch_size = threads.saturating_mul(4).max(1);
    let force = options.force;
    let pool = shared_thread_pool(threads)?;

    for batch in planned.chunks(batch_size) {
        let outcomes: Vec<_> = pool.install(|| {
            batch
                .par_iter()
                .map(|task| {
                    let file = &files[task.index];
                    let existing_row = existing.get(&file.relative_path);
                    catch_unwind(AssertUnwindSafe(|| {
                        extract_file_outcome(
                            file,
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
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let resolve = resolve_edges(store, &pending, root)?;
    // Only clear the per-file pending-resolution marker after the edge
    // transaction succeeded, so an interrupted run is retried next time.
    let resolved_paths: Vec<String> = pending.iter().map(|p| p.path.clone()).collect();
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
) -> Result<()> {
    let web_detection_changed = if pending_empty && report.files_removed == 0 {
        crate::integrations_web::detection_inputs_changed(root, store)?
    } else {
        false
    };
    if !pending_empty || report.files_removed > 0 || web_detection_changed {
        let integration_edges = crate::integrations_web::run_web_integrations(root, store)?;
        report.edges_inserted += integration_edges;
    }
    Ok(())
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

/// Edge-resolution counters for one [`resolve_edges`] pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolveOutcome {
    pub calls_attempted: usize,
    pub imports_attempted: usize,
    pub integrations_attempted: usize,
    pub inserted: usize,
}

/// Resolve cross-file `calls`/`imports`/integration edges for `pending` files
/// already persisted in `store`, loading resolver config (`tsconfig.json` /
/// `jsconfig.json`, `composer.json`, `go.mod`) from `root`.
pub fn resolve_edges(
    store: &Store,
    pending: &[PendingFile],
    root: &Path,
) -> Result<ResolveOutcome> {
    // Symbol name → symbol ids (all indexed files, including skipped ones).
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

        // Framework integration entities (routes/components/ORM) and role.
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

    // Integration edges resolve after entities are persisted (component
    // targets come from the `components` table, which is populated above).
    if has_integration_edges {
        let edge_indexes = EdgeIndexes::load(store, file_paths.clone())?;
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
    use crate::resolvers::ts_js::{normalize_relative_path, resolve_relative_import};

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
}
