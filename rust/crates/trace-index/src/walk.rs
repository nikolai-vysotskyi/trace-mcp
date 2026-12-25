// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Deterministic repository walker.
//!
//! This is the minimal Rust placeholder for `collectFiles()` in the TS
//! indexer (fast-glob + gitignore + worktree dedup). The CLI/worker port
//! should extend `WalkOptions` with `.gitignore` / `.traceignore` handling
//! without changing this signature.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use trace_core::{Result, TraceError};

use crate::filter::PathFilter;

/// Cooperative cancellation handle shared by the daemon and the indexer.
///
/// Clones share one flag. Setting it ([`CancelToken::cancel`]) makes a running
/// walk or extraction pass stop at its next checkpoint with an error, so a
/// project can be removed while it is still indexing. Reuse a token across
/// runs only after [`CancelToken::reset`].
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation of every in-flight pass holding a clone.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Clear a previous cancellation (explicit reindex on a reused runtime).
    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Error returned when a walk/index pass stops because its [`CancelToken`]
/// was set (e.g. the project was removed while indexing).
pub(crate) fn cancelled_error(root: &Path) -> TraceError {
    TraceError::InvalidInput(format!(
        "index cancelled for {}: project is being removed",
        root.display()
    ))
}

pub(crate) fn check_cancel(token: Option<&CancelToken>, root: &Path) -> Result<()> {
    match token {
        Some(token) if token.is_cancelled() => Err(cancelled_error(root)),
        _ => Ok(()),
    }
}

/// Directories skipped by default (dependency/VCS/build output).
pub const DEFAULT_IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".output",
    ".svelte-kit",
    ".turbo",
    ".cache",
    ".parcel-cache",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
    "coverage",
    ".trace-mcp",
    ".trace",
];

/// Default maximum indexed file size (2 MiB).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Advisory default file threshold per root: a root above this but below the
/// hard ceiling indexes with a warning instead of being quarantined.
pub const DEFAULT_MAX_FILES: usize = 100_000;

/// Advisory default total-byte threshold per root (8 GiB), mirroring
/// `src/shared/limits.ts` and `trace-config::config`.
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Hard ceiling when `security.max_files` is not configured.
pub const HARD_MAX_FILES: usize = 1_000_000;

/// Hard ceiling when `security.max_total_bytes` is not configured (64 GiB).
pub const HARD_MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024 * 1024;

/// Root-level limits checked before a daemon starts indexing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoLimits {
    /// Maximum number of non-hidden regular files (0 disables the check).
    pub max_files: usize,
    /// Maximum sum of bytes for files within `max_file_bytes`
    /// (0 disables the check).
    pub max_total_bytes: u64,
}

impl RepoLimits {
    /// No limits (used for advisory-only variants and tests).
    pub const fn none() -> Self {
        Self {
            max_files: 0,
            max_total_bytes: 0,
        }
    }
}

impl Default for RepoLimits {
    fn default() -> Self {
        Self {
            max_files: HARD_MAX_FILES,
            max_total_bytes: HARD_MAX_TOTAL_BYTES,
        }
    }
}

/// Effective hard caps plus advisory thresholds (0 = advisory disabled).
/// An explicit `security.max_files` / `max_total_bytes` (including 0) sets the
/// hard cap and disables that advisory; unset limits use the hard ceiling and
/// warn above the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepoLimitPolicy {
    pub limits: RepoLimits,
    pub advisory: RepoLimits,
}

impl Default for RepoLimitPolicy {
    fn default() -> Self {
        Self {
            limits: RepoLimits::default(),
            advisory: RepoLimits {
                max_files: DEFAULT_MAX_FILES,
                max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            },
        }
    }
}

/// Non-fatal preflight notice: root above an advisory default but under the
/// hard cap, so indexing proceeds with a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitWarning {
    pub kind: LimitKind,
    pub found: u64,
    pub limit: u64,
}

impl LimitWarning {
    pub fn message(&self) -> String {
        match self.kind {
            LimitKind::Files => format!(
                "repository has {} files, above the default security.max_files ({}); indexing continues under the hard ceiling. Set security.max_files for this project in config to tune the cap (0 disables it).",
                self.found, self.limit
            ),
            LimitKind::TotalBytes => format!(
                "repository has {} bytes of indexable files, above the default security.max_total_bytes ({}); indexing continues under the hard ceiling. Set security.max_total_bytes for this project in config to tune the cap (0 disables it).",
                self.found, self.limit
            ),
        }
    }
}

/// Which limit a bounded walk tripped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    Files,
    TotalBytes,
}

/// First limit tripped by a bounded preflight walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitBreach {
    pub kind: LimitKind,
    /// Lower-bound count observed when the walk stopped (exceeds `limit`).
    pub found: u64,
    pub limit: u64,
}

impl LimitBreach {
    /// Human-readable reason stored on the quarantined project.
    pub fn message(&self) -> String {
        match self.kind {
            LimitKind::Files => format!(
                "file count exceeds security.max_files limit (at least {} found, limit {}). Raise security.max_files for this project in config (or set it to 0 to disable the check) and reindex.",
                self.found, self.limit
            ),
            LimitKind::TotalBytes => format!(
                "repository size exceeds the total-bytes cap (at least {} bytes, limit {} = {:.1} GiB). Raise security.max_total_bytes for this project in config (or set it to 0 to disable the check) and reindex.",
                self.found,
                self.limit,
                self.limit as f64 / (1024.0 * 1024.0 * 1024.0)
            ),
        }
    }
}

/// Result of a bounded preflight walk: stops as soon as a limit is exceeded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoLimitCheck {
    pub files: u64,
    pub total_bytes: u64,
    pub oversized_files: u64,
    pub breach: Option<LimitBreach>,
    /// Set when the completed walk exceeded an advisory default but not the
    /// effective hard cap (indexing continues).
    pub warning: Option<LimitWarning>,
    /// False when a directory/entry could not be inspected.
    pub complete: bool,
}

/// Options for `walk_repo`.
#[derive(Debug, Clone)]
pub struct WalkOptions {
    pub ignored_dirs: Vec<String>,
    pub max_file_bytes: u64,
    /// Project include/exclude/ignore filter (TS `collectFiles` parity).
    /// `None` keeps the walker's historical unfiltered behavior for direct
    /// crate callers that do not load project config.
    pub filter: Option<Arc<PathFilter>>,
    /// When set, the walk stops promptly with [`cancelled_error`] once the
    /// token is cancelled (project removed while indexing).
    pub cancel: Option<CancelToken>,
}

impl Default for WalkOptions {
    fn default() -> Self {
        Self {
            ignored_dirs: DEFAULT_IGNORED_DIRS.iter().map(|s| s.to_string()).collect(),
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            filter: None,
            cancel: None,
        }
    }
}

/// One regular file discovered under the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedFile {
    /// Repo-relative path with forward slashes.
    pub relative_path: String,
    pub size: u64,
    pub mtime_ms: Option<i64>,
}

impl WalkedFile {
    /// Absolute path of this file under the walk `root`.
    ///
    /// Reconstructed on demand rather than stored per file: the absolute path
    /// is just `root` + `relative_path`, so keeping a second owned copy in the
    /// walk `Vec` duplicated the root prefix (and its heap allocation) for
    /// every file until the index run finished.
    pub fn absolute(&self, root: &Path) -> PathBuf {
        root.join(&self.relative_path)
    }
}

/// Result of a repository walk.
///
/// `complete == false` means at least one directory/entry could not be
/// inspected (permissions, transient IO error). Callers must not treat
/// absence from `files` as deletion (skip pruning) when the walk is
/// incomplete.
#[derive(Debug, Clone, Default)]
pub struct WalkReport {
    pub files: Vec<WalkedFile>,
    pub complete: bool,
    /// Human-readable reasons for `complete == false`.
    pub errors: Vec<String>,
    /// Files skipped because they exceed `max_file_bytes`.
    pub oversized: usize,
}

/// Recursively list regular files under `root`, sorted by relative path.
/// Hidden directories/files and `ignored_dirs` are skipped; symlinks are not
/// followed. Files larger than `max_file_bytes` are skipped.
pub fn walk_repo(root: &Path, options: &WalkOptions) -> Result<Vec<WalkedFile>> {
    Ok(walk_repo_report(root, options)?.files)
}

/// Like [`walk_repo`], but reports whether the walk was complete and why it
/// was not, so the indexer can avoid pruning files when the filesystem could
/// not be read reliably.
pub fn walk_repo_report(root: &Path, options: &WalkOptions) -> Result<WalkReport> {
    check_cancel(options.cancel.as_ref(), root)?;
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
    let (report, rooted_seen) = walk_once(root, options, false)?;
    let needs_deep = options
        .filter
        .as_deref()
        .is_some_and(PathFilter::has_rooted_include);
    if needs_deep && !rooted_seen {
        let (deep_report, _) = walk_once(root, options, true)?;
        Ok(deep_report)
    } else {
        Ok(report)
    }
}

fn walk_once(root: &Path, options: &WalkOptions, include_deep: bool) -> Result<(WalkReport, bool)> {
    let mut report = WalkReport {
        files: Vec::new(),
        complete: true,
        errors: Vec::new(),
        oversized: 0,
    };
    let mut rooted_seen = false;
    walk_dir(
        root,
        root,
        "",
        options,
        include_deep,
        &mut report,
        &mut rooted_seen,
    )?;
    report
        .files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok((report, rooted_seen))
}

fn record_walk_error(report: &mut WalkReport, message: String) {
    report.complete = false;
    report.errors.push(format!("walk incomplete: {message}"));
}

/// Build one repo-relative path segment with `/` separators.
fn join_rel(rel_dir: &str, name: &str) -> String {
    if rel_dir.is_empty() {
        name.to_string()
    } else {
        let mut out = String::with_capacity(rel_dir.len() + 1 + name.len());
        out.push_str(rel_dir);
        out.push('/');
        out.push_str(name);
        out
    }
}

fn walk_dir(
    root: &Path,
    dir: &Path,
    rel_dir: &str,
    options: &WalkOptions,
    include_deep: bool,
    report: &mut WalkReport,
    rooted_seen: &mut bool,
) -> Result<()> {
    check_cancel(options.cancel.as_ref(), root)?;
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            // An unreadable root is a hard error; an unreadable subdirectory
            // marks the walk incomplete so pruning is skipped.
            if dir == root {
                return Err(TraceError::Io(err));
            }
            record_walk_error(
                report,
                format!("cannot read directory {}: {err}", dir.display()),
            );
            return Ok(());
        }
    };

    let mut children = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => children.push(entry),
            Err(err) => {
                record_walk_error(
                    report,
                    format!("cannot read entry in {}: {err}", dir.display()),
                );
            }
        }
    }
    children.sort_by_key(|entry| entry.file_name());

    for entry in children {
        check_cancel(options.cancel.as_ref(), root)?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(err) => {
                record_walk_error(report, format!("cannot stat {}: {err}", path.display()));
                continue;
            }
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if options.ignored_dirs.iter().any(|d| d == &name) {
                continue;
            }
            let rel = join_rel(rel_dir, &name);
            if options
                .filter
                .as_deref()
                .is_some_and(|filter| filter.should_prune_dir(&rel))
            {
                continue;
            }
            walk_dir(
                root,
                &path,
                &rel,
                options,
                include_deep,
                report,
                rooted_seen,
            )?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let relative_path = join_rel(rel_dir, &name);
        if let Some(filter) = options.filter.as_deref() {
            if filter.rooted_matched_before_postfilters(&relative_path) {
                *rooted_seen = true;
            }
            if !filter.allows_file_mode(&relative_path, include_deep) {
                continue;
            }
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(err) => {
                record_walk_error(
                    report,
                    format!("cannot read metadata of {}: {err}", path.display()),
                );
                continue;
            }
        };
        if metadata.len() > options.max_file_bytes {
            report.oversized += 1;
            continue;
        }
        let mtime_ms = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        report.files.push(WalkedFile {
            relative_path,
            size: metadata.len(),
            mtime_ms,
        });
    }
    Ok(())
}

/// Bounded preflight walk: count regular non-hidden, non-ignored files and the
/// bytes the indexer would read, stopping as soon as `limits` is exceeded.
///
/// Mirrors the walker's skip rules (hidden entries, symlinks, ignored dirs,
/// files larger than `max_file_bytes`). Oversized files count toward
/// `max_files` but not toward `max_total_bytes` because the indexer skips
/// them. The daemon uses this before opening/indexing a root so an oversized
/// tree is quarantined instead of half-indexed.
pub fn check_repo_limits(
    root: &Path,
    ignored_dirs: &[String],
    max_file_bytes: u64,
    limits: RepoLimits,
) -> Result<RepoLimitCheck> {
    check_repo_limits_with_cancel(root, ignored_dirs, max_file_bytes, limits, None)
}

/// Like [`check_repo_limits`] with a cooperative [`CancelToken`] so a removal
/// can abort a preflight walk over a huge root promptly.
pub fn check_repo_limits_with_cancel(
    root: &Path,
    ignored_dirs: &[String],
    max_file_bytes: u64,
    limits: RepoLimits,
    cancel: Option<&CancelToken>,
) -> Result<RepoLimitCheck> {
    check_repo_limits_with_filter_cancel(root, ignored_dirs, max_file_bytes, limits, None, cancel)
}

/// Like [`check_repo_limits_with_cancel`], applying the same project include/
/// exclude/ignore filter stack as the indexer so quarantined preflight counts
/// match what indexing would actually read. The matcher is compiled once by
/// the caller; no extra per-file stats are performed beyond the walk's own
/// metadata read for counted files.
pub fn check_repo_limits_with_filter_cancel(
    root: &Path,
    ignored_dirs: &[String],
    max_file_bytes: u64,
    limits: RepoLimits,
    filter: Option<&PathFilter>,
    cancel: Option<&CancelToken>,
) -> Result<RepoLimitCheck> {
    check_repo_limits_with_filter_policy_cancel(
        root,
        ignored_dirs,
        max_file_bytes,
        RepoLimitPolicy {
            limits,
            advisory: RepoLimits::none(),
        },
        filter,
        cancel,
    )
}

/// Like [`check_repo_limits_with_filter_cancel`], with an advisory policy:
/// a completed walk above `policy.advisory` but under `policy.limits` fills
/// `RepoLimitCheck::warning` instead of quarantining.
pub fn check_repo_limits_with_filter_policy_cancel(
    root: &Path,
    ignored_dirs: &[String],
    max_file_bytes: u64,
    policy: RepoLimitPolicy,
    filter: Option<&PathFilter>,
    cancel: Option<&CancelToken>,
) -> Result<RepoLimitCheck> {
    check_cancel(cancel, root)?;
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
    let (mut check, rooted_seen) = measure_pass(
        root,
        ignored_dirs,
        max_file_bytes,
        policy,
        filter,
        false,
        cancel,
    )?;
    let needs_deep = filter.is_some_and(PathFilter::has_rooted_include);
    if check.breach.is_none() && needs_deep && !rooted_seen {
        let (deep_check, _) = measure_pass(
            root,
            ignored_dirs,
            max_file_bytes,
            policy,
            filter,
            true,
            cancel,
        )?;
        check = deep_check;
    }
    if check.breach.is_none() {
        if policy.advisory.max_files > 0 && check.files > policy.advisory.max_files as u64 {
            check.warning = Some(LimitWarning {
                kind: LimitKind::Files,
                found: check.files,
                limit: policy.advisory.max_files as u64,
            });
        } else if policy.advisory.max_total_bytes > 0
            && check.total_bytes > policy.advisory.max_total_bytes
        {
            check.warning = Some(LimitWarning {
                kind: LimitKind::TotalBytes,
                found: check.total_bytes,
                limit: policy.advisory.max_total_bytes,
            });
        }
    }
    Ok(check)
}

fn measure_pass(
    root: &Path,
    ignored_dirs: &[String],
    max_file_bytes: u64,
    policy: RepoLimitPolicy,
    filter: Option<&PathFilter>,
    include_deep: bool,
    cancel: Option<&CancelToken>,
) -> Result<(RepoLimitCheck, bool)> {
    let mut check = RepoLimitCheck {
        complete: true,
        ..Default::default()
    };
    let mut rooted_seen = false;
    measure_dir(
        root,
        root,
        "",
        ignored_dirs,
        max_file_bytes,
        policy,
        filter,
        include_deep,
        cancel,
        &mut check,
        &mut rooted_seen,
    )?;
    Ok((check, rooted_seen))
}

/// Probe whether any file at the root matches a rooted include pattern before
/// post-collection ignore rules, mirroring TS `resolveDeepFallback`'s
/// `fg.stream(rootedPatterns)` existence check for incremental paths.
pub fn check_rooted_match_at_root(root: &Path, options: &WalkOptions) -> bool {
    let Some(filter) = options.filter.as_deref() else {
        return false;
    };
    if !filter.has_rooted_include() {
        return false;
    }
    probe_rooted_dir(root, root, "", options, filter)
}

fn probe_rooted_dir(
    root: &Path,
    dir: &Path,
    rel_dir: &str,
    options: &WalkOptions,
    filter: &PathFilter,
) -> bool {
    if check_cancel(options.cancel.as_ref(), root).is_err() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut children: Vec<_> = entries.flatten().collect();
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let rel = join_rel(rel_dir, &name);
        if file_type.is_dir() {
            if options.ignored_dirs.iter().any(|ignored| ignored == &name) {
                continue;
            }
            if filter.should_prune_dir_for_rooted_probe(&rel) {
                continue;
            }
            if probe_rooted_dir(root, &entry.path(), &rel, options, filter) {
                return true;
            }
            continue;
        }
        if file_type.is_file() && filter.rooted_matched_at_root_before_postfilters(&rel) {
            return true;
        }
    }
    false
}

fn record_limit(check: &mut RepoLimitCheck, kind: LimitKind, found: u64, limit: u64) {
    if check.breach.is_none() {
        check.breach = Some(LimitBreach { kind, found, limit });
    }
}

#[allow(clippy::too_many_arguments)]
fn measure_dir(
    root: &Path,
    dir: &Path,
    rel_dir: &str,
    ignored_dirs: &[String],
    max_file_bytes: u64,
    policy: RepoLimitPolicy,
    filter: Option<&PathFilter>,
    include_deep: bool,
    cancel: Option<&CancelToken>,
    check: &mut RepoLimitCheck,
    rooted_seen: &mut bool,
) -> Result<()> {
    check_cancel(cancel, root)?;
    if check.breach.is_some() {
        return Ok(());
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => {
            if dir == root {
                return Err(TraceError::Io(err));
            }
            check.complete = false;
            return Ok(());
        }
    };
    let mut children = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => children.push(entry),
            Err(_) => check.complete = false,
        }
    }
    children.sort_by_key(|entry| entry.file_name());

    for entry in children {
        check_cancel(cancel, root)?;
        if check.breach.is_some() {
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => {
                check.complete = false;
                continue;
            }
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            if ignored_dirs.iter().any(|ignored| ignored == &name) {
                continue;
            }
            let rel = join_rel(rel_dir, &name);
            if filter.is_some_and(|filter| filter.should_prune_dir(&rel)) {
                continue;
            }
            measure_dir(
                root,
                &path,
                &rel,
                ignored_dirs,
                max_file_bytes,
                policy,
                filter,
                include_deep,
                cancel,
                check,
                rooted_seen,
            )?;
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let rel = join_rel(rel_dir, &name);
        if let Some(filter) = filter {
            if filter.rooted_matched_before_postfilters(&rel) {
                *rooted_seen = true;
            }
            if !filter.allows_file_mode(&rel, include_deep) {
                continue;
            }
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => {
                check.complete = false;
                continue;
            }
        };
        check.files = check.files.saturating_add(1);
        if policy.limits.max_files > 0 && check.files > policy.limits.max_files as u64 {
            record_limit(
                check,
                LimitKind::Files,
                check.files,
                policy.limits.max_files as u64,
            );
            break;
        }
        if metadata.len() > max_file_bytes {
            check.oversized_files = check.oversized_files.saturating_add(1);
            continue;
        }
        check.total_bytes = check.total_bytes.saturating_add(metadata.len());
        if policy.limits.max_total_bytes > 0 && check.total_bytes > policy.limits.max_total_bytes {
            record_limit(
                check,
                LimitKind::TotalBytes,
                check.total_bytes,
                policy.limits.max_total_bytes,
            );
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walks_only_regular_non_hidden_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/sample-repo");
        let files = walk_repo(&root, &WalkOptions::default()).unwrap();
        let rels: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
        assert!(rels.contains(&"src/auth.ts"), "{rels:?}");
        assert!(rels.contains(&"src/utils/math.js"), "{rels:?}");
        assert!(rels.contains(&"app/Models/User.php"), "{rels:?}");
        // sorted deterministically
        let mut sorted = rels.clone();
        sorted.sort();
        assert_eq!(rels, sorted);
        // hidden dirs excluded
        assert!(!rels.iter().any(|p| p.starts_with(".git/")));
        assert!(!rels.iter().any(|p| p.starts_with("node_modules/")));
    }

    #[test]
    fn walked_absolute_reconstructs_root_join_and_report_sorts() {
        let tmp = trace_testkit::TempDir::new("walk-absolute");
        let root = tmp.path();
        fs::create_dir_all(root.join("src/z")).unwrap();
        fs::create_dir_all(root.join("src/a")).unwrap();
        fs::write(root.join("src/z/last.ts"), "export const z = 1;\n").unwrap();
        fs::write(root.join("src/a/first.ts"), "export const a = 1;\n").unwrap();
        fs::write(root.join("top.ts"), "export const t = 1;\n").unwrap();
        fs::write(root.join("oversized.ts"), vec![b'x'; 64]).unwrap();

        let options = WalkOptions {
            max_file_bytes: 32,
            ..WalkOptions::default()
        };
        let report = walk_repo_report(root, &options).unwrap();
        assert!(report.complete);
        assert_eq!(report.oversized, 1);
        let rels: Vec<&str> = report
            .files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        assert_eq!(rels, vec!["src/a/first.ts", "src/z/last.ts", "top.ts"]);

        for file in &report.files {
            let absolute = file.absolute(root);
            assert_eq!(absolute, root.join(&file.relative_path));
            assert!(absolute.is_file(), "{}", absolute.display());
            assert_eq!(fs::metadata(&absolute).unwrap().len(), file.size);
            assert_eq!(file.size, fs::read(&absolute).unwrap().len() as u64);
        }
    }

    #[test]
    fn walked_relative_paths_keep_unicode_components_with_forward_slashes() {
        let tmp = trace_testkit::TempDir::new("walk-unicode");
        let root = tmp.path();
        fs::create_dir_all(root.join("src/café")).unwrap();
        fs::write(root.join("src/café/naïve.ts"), "export const x = 1;\n").unwrap();

        let files = walk_repo(root, &WalkOptions::default()).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_path, "src/café/naïve.ts");
        assert!(files[0].absolute(root).is_file());
    }

    #[test]
    fn check_repo_limits_breaches_file_count_and_total_bytes() {
        let tmp = trace_testkit::TempDir::new("walk-limits");
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        for i in 0..4 {
            fs::write(root.join("src").join(format!("f{i}.ts")), "x").unwrap();
        }
        fs::write(root.join("node_modules").join("ignored.ts"), "x").unwrap();
        fs::write(root.join(".git").join("hidden.ts"), "x").unwrap();
        fs::write(root.join("big.bin"), vec![b'x'; 64]).unwrap();

        // Everything within limits: 4 source files, big.bin skipped as oversized.
        let check = check_repo_limits(
            root,
            &DEFAULT_IGNORED_DIRS
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            32,
            RepoLimits {
                max_files: 10,
                max_total_bytes: 1024,
            },
        )
        .unwrap();
        assert_eq!(check.files, 5);
        assert_eq!(check.oversized_files, 1);
        assert_eq!(check.total_bytes, 4);
        assert!(check.breach.is_none());
        assert!(check.complete);

        // File-count cap: stops right after exceeding the limit.
        let check = check_repo_limits(
            root,
            &DEFAULT_IGNORED_DIRS
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            32,
            RepoLimits {
                max_files: 2,
                max_total_bytes: 0,
            },
        )
        .unwrap();
        assert_eq!(check.files, 3);
        let breach = check.breach.expect("file-count breach");
        assert_eq!(breach.kind, LimitKind::Files);
        assert_eq!(breach.found, 3);
        assert_eq!(breach.limit, 2);
        assert!(breach.message().contains("max_files"));

        // Total-bytes cap: oversized files do not contribute to total bytes.
        let check = check_repo_limits(
            root,
            &DEFAULT_IGNORED_DIRS
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            32,
            RepoLimits {
                max_files: 0,
                max_total_bytes: 2,
            },
        )
        .unwrap();
        let breach = check.breach.expect("total-bytes breach");
        assert_eq!(breach.kind, LimitKind::TotalBytes);
        assert_eq!(breach.found, 3);
        assert_eq!(breach.limit, 2);
        assert!(breach.message().contains("total-bytes"));
    }

    #[test]
    fn check_repo_limits_reports_advisory_warning_under_hard_ceiling() {
        let tmp = trace_testkit::TempDir::new("walk-limit-warning");
        let root = tmp.path();
        fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..5 {
            fs::write(root.join("src").join(format!("f{i}.ts")), "x").unwrap();
        }
        let ignored: Vec<String> = DEFAULT_IGNORED_DIRS.iter().map(|s| s.to_string()).collect();

        let check = check_repo_limits_with_filter_policy_cancel(
            root,
            &ignored,
            DEFAULT_MAX_FILE_BYTES,
            RepoLimitPolicy {
                limits: RepoLimits {
                    max_files: 100,
                    max_total_bytes: 0,
                },
                advisory: RepoLimits {
                    max_files: 2,
                    max_total_bytes: 0,
                },
            },
            None,
            None,
        )
        .unwrap();
        assert!(check.breach.is_none());
        assert_eq!(check.files, 5);
        let warning = check.warning.expect("advisory warning");
        assert_eq!(warning.kind, LimitKind::Files);
        assert_eq!(warning.found, 5);
        assert_eq!(warning.limit, 2);
        assert!(warning.message().contains("hard ceiling"));

        // A root within the advisory threshold carries no warning.
        let within = check_repo_limits_with_filter_policy_cancel(
            root,
            &ignored,
            DEFAULT_MAX_FILE_BYTES,
            RepoLimitPolicy {
                limits: RepoLimits {
                    max_files: 100,
                    max_total_bytes: 0,
                },
                advisory: RepoLimits {
                    max_files: 10,
                    max_total_bytes: 0,
                },
            },
            None,
            None,
        )
        .unwrap();
        assert!(within.breach.is_none());
        assert!(within.warning.is_none());
    }
}
