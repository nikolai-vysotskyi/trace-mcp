// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Deterministic repository walker.
//!
//! This is the minimal Rust placeholder for `collectFiles()` in the TS
//! indexer (fast-glob + gitignore + worktree dedup). The CLI/worker port
//! should extend `WalkOptions` with `.gitignore` / `.traceignore` handling
//! without changing this signature.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use trace_core::{Result, TraceError};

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

/// Options for `walk_repo`.
#[derive(Debug, Clone)]
pub struct WalkOptions {
    pub ignored_dirs: Vec<String>,
    pub max_file_bytes: u64,
}

impl Default for WalkOptions {
    fn default() -> Self {
        Self {
            ignored_dirs: DEFAULT_IGNORED_DIRS.iter().map(|s| s.to_string()).collect(),
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        }
    }
}

/// One regular file discovered under the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkedFile {
    /// Repo-relative path with forward slashes.
    pub relative_path: String,
    pub absolute_path: PathBuf,
    pub size: u64,
    pub mtime_ms: Option<i64>,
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
    let mut report = WalkReport {
        files: Vec::new(),
        complete: true,
        errors: Vec::new(),
        oversized: 0,
    };
    walk_dir(root, root, options, &mut report)?;
    report
        .files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(report)
}

fn record_walk_error(report: &mut WalkReport, message: String) {
    report.complete = false;
    report.errors.push(format!("walk incomplete: {message}"));
}

fn walk_dir(root: &Path, dir: &Path, options: &WalkOptions, report: &mut WalkReport) -> Result<()> {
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
            walk_dir(root, &path, options, report)?;
            continue;
        }
        if !file_type.is_file() {
            continue;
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
        let Ok(relative) = path.strip_prefix(root) else {
            record_walk_error(
                report,
                format!("path {} is outside {}", path.display(), root.display()),
            );
            continue;
        };
        let relative_path = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect::<Vec<_>>()
            .join("/");
        let mtime_ms = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        report.files.push(WalkedFile {
            relative_path,
            absolute_path: path,
            size: metadata.len(),
            mtime_ms,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
