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
    run_web_integrations_if_needed(&store, &root, &mut report, !had_pending, None)?;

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
    run_web_integrations_if_needed(
        &store,
        &root,
        &mut report,
        !had_pending,
        Some(requested.as_slice()),
    )?;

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

/// Per-thread reusable buffers for [`resolve_edges`].
///
/// Every collection is cleared before use, and string-bearing buffers are
/// cleared again before returning so no project data survives across calls.
/// Heap/table capacities are retained to avoid repeated allocations in
/// incremental indexing and repeated `resolve_edges` calls on one thread.
#[derive(Default)]
struct ResolveScratch {
    /// Pooled candidate buckets holding indices into `all_symbol_refs` rows.
    buckets: Vec<Vec<usize>>,
    file_paths: HashSet<String>,
    entity_files: HashSet<i64>,
    edges: Vec<EdgeSpec>,
    file_prefix: String,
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
    RESOLVE_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut scratch) => resolve_edges_with_scratch(store, pending, root, &mut scratch),
        // Fallback to fresh local buffers if ever re-entered on this thread.
        Err(_) => resolve_edges_with_scratch(store, pending, root, &mut ResolveScratch::default()),
    })
}

fn resolve_edges_with_scratch(
    store: &Store,
    pending: &[PendingFile],
    root: &Path,
    scratch: &mut ResolveScratch,
) -> Result<ResolveOutcome> {
    let symbol_refs = store.all_symbol_refs()?;
    let file_rows = store.list_files()?;

    for bucket in scratch.buckets.iter_mut() {
        bucket.clear();
    }
    scratch.file_paths.clear();
    scratch.entity_files.clear();
    scratch.edges.clear();
    scratch.file_prefix.clear();

    // Symbol name → bucket slot of sorted `symbol_refs` indices (all indexed
    // files, including skipped ones). Indices avoid cloning symbol-id strings
    // and per-name `Vec<String>` allocations; sorting `usize` indices by
    // `symbol_id` yields the exact same candidate order as sorting the strings.
    let mut name_index: HashMap<&str, usize> = HashMap::with_capacity(symbol_refs.len());
    let mut used_buckets = 0usize;
    for (index, (_, name)) in symbol_refs.iter().enumerate() {
        match name_index.entry(name.as_str()) {
            std::collections::hash_map::Entry::Occupied(entry) => {
                scratch.buckets[*entry.get()].push(index);
            }
            std::collections::hash_map::Entry::Vacant(entry) => {
                let slot = used_buckets;
                used_buckets += 1;
                if slot == scratch.buckets.len() {
                    scratch.buckets.push(Vec::new());
                }
                scratch.buckets[slot].push(index);
                entry.insert(slot);
            }
        }
    }
    for bucket in &mut scratch.buckets[..used_buckets] {
        bucket.sort_unstable_by(|a, b| symbol_refs[*a].0.cmp(&symbol_refs[*b].0));
    }

    scratch.file_paths.reserve(file_rows.len());
    let mut file_lookup: HashMap<&str, (i64, Option<&str>)> =
        HashMap::with_capacity(file_rows.len());
    for row in &file_rows {
        scratch.file_paths.insert(row.path.clone());
        file_lookup.insert(row.path.as_str(), (row.id, row.framework_role.as_deref()));
    }

    // Only files that currently own rows in at least one integration entity
    // table can have rows (or their nodes/ORM links) removed by
    // `clear_integration_entities`; for every other file that call is a
    // 12-statement no-op. Files persisted below with new entities are added to
    // `entity_files` so later duplicate entries in `pending` still clear them.
    // `routes.file_id` and `orm_associations.file_id` are nullable in v37;
    // NULL-file rows belong to no file and must not enter `entity_files`.
    {
        let mut stmt = store
            .connection()
            .prepare_cached(
                "SELECT file_id FROM routes WHERE file_id IS NOT NULL \
                 UNION SELECT file_id FROM components WHERE file_id IS NOT NULL \
                 UNION SELECT file_id FROM migrations WHERE file_id IS NOT NULL \
                 UNION SELECT file_id FROM orm_models WHERE file_id IS NOT NULL \
                 UNION SELECT file_id FROM rn_screens WHERE file_id IS NOT NULL \
                 UNION SELECT file_id FROM orm_associations WHERE file_id IS NOT NULL",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, i64>(0))
            .map_err(TraceError::db)?;
        for row in rows {
            scratch.entity_files.insert(row.map_err(TraceError::db)?);
        }
    }

    let (ts_config, php_resolver, go_resolver) = resolvers::load_project_resolvers(root);

    let has_integrations = pending.iter().any(|f| !f.integrations.is_empty());
    let has_integration_edges = pending
        .iter()
        .any(|f| f.integrations.iter().any(|o| !o.edges.is_empty()));

    let mut calls_attempted = 0usize;
    let mut imports_attempted = 0usize;
    let mut integrations_attempted = 0usize;

    let mut seen_calls: HashSet<(&str, &str)> = HashSet::new();
    let mut import_targets: HashMap<&str, HashSet<String>> = HashMap::new();

    for file in pending {
        // Refresh file-level outgoing edges (imports) for re-indexed files.
        store.clear_file_outgoing_edges(&file.path)?;

        scratch.file_prefix.clear();
        scratch.file_prefix.push_str(&file.path);
        scratch.file_prefix.push_str("::");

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
            // Prefer same-file definitions, then a unique global definition.
            // Short-circuit on the first sorted same-file match instead of
            // collecting every match into an intermediate Vec.
            let (target, tier) = {
                let candidates = &scratch.buckets[slot];
                let same_file = candidates
                    .iter()
                    .map(|&index| symbol_refs[index].0.as_str())
                    .find(|id| id.starts_with(scratch.file_prefix.as_str()));
                if let Some(id) = same_file {
                    (id, "ast_resolved")
                } else if candidates.len() == 1 {
                    (symbol_refs[candidates[0]].0.as_str(), "ast_inferred")
                } else {
                    continue; // ambiguous across files — left unresolved for later tiers
                }
            };
            if target == caller.symbol_id.as_str() {
                continue;
            }
            if !seen_calls.insert((caller.symbol_id.as_str(), target)) {
                continue;
            }
            calls_attempted += 1;
            scratch.edges.push(
                EdgeSpec::new(
                    NodeRef::Symbol(caller.symbol_id.clone()),
                    NodeRef::Symbol(target.to_owned()),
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
                &scratch.file_paths,
                &ts_config,
                &php_resolver,
                &go_resolver,
            ) else {
                continue;
            };
            if target == file.path {
                continue;
            }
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

        // Framework integration entities (routes/components/ORM) and role.
        if let Some(&(file_id, current_role)) = file_lookup.get(file.path.as_str()) {
            if scratch.entity_files.contains(&file_id) {
                persist::clear_integration_entities(store, file_id)?;
            }
            if !file.integrations.is_empty() {
                let has_new_entities = file.integrations.iter().any(|output| {
                    !output.routes.is_empty()
                        || !output.components.is_empty()
                        || !output.orm_models.is_empty()
                        || !output.orm_associations.is_empty()
                });
                persist::persist_entities(store, file_id, &file.integrations)?;
                if has_new_entities {
                    scratch.entity_files.insert(file_id);
                }
            }
            let role = file
                .integrations
                .iter()
                .find_map(|output| output.framework_role.as_deref());
            if role != current_role {
                persist::set_framework_role(store, file_id, role)?;
                file_lookup.insert(file.path.as_str(), (file_id, role));
            }
        }
    }

    if has_integrations {
        persist::link_orm_associations(store)?;
    }

    // Integration edges resolve after entities are persisted (component
    // targets come from the `components` table, which is populated above).
    if has_integration_edges {
        let edge_indexes = EdgeIndexes::load(store, scratch.file_paths.clone())?;
        let mut seen_integrations: HashSet<(String, String, String)> = HashSet::new();
        for file in pending {
            for spec in crate::integrations::resolve::resolve_output_edges(
                &file.path,
                &file.integrations,
                &edge_indexes,
            ) {
                // `node_key` is injective over `NodeRef`, so equality on
                // `(node_key(source), node_key(target), edge_type)` matches
                // equality on the original 3-string dedupe tuple.
                let key = (
                    node_key(&spec.source),
                    node_key(&spec.target),
                    spec.edge_type.clone(),
                );
                if !seen_integrations.insert(key) {
                    continue;
                }
                integrations_attempted += 1;
                scratch.edges.push(spec);
            }
        }
    }

    let inserted = store.insert_edges(&scratch.edges)?;

    // Release per-project strings while keeping buffer capacities for reuse.
    scratch.edges.clear();
    scratch.file_paths.clear();
    scratch.entity_files.clear();
    scratch.file_prefix.clear();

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

    use trace_parse::integrations::{
        Endpoint, IntegrationEdge, RawComponent, RawOrmAssociation, RawOrmModel, RawRoute,
    };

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
