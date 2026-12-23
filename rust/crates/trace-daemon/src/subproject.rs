// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Read-only subproject resolution from the shared `topology.db`
//! (`src/subproject/resolve.ts`).
//!
//! `/mcp` uses this to route a request inside a registered subproject to the
//! deeper repository root instead of its container ancestor (#209). It only
//! reads `subprojects.repo_root`; the topology store itself is maintained by
//! the TypeScript CLI. Missing/unreadable topology files answer `None`
//! (best-effort), exactly like the TS helpers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use trace_core::normalize_abs;

/// Path of the shared topology DB (`TOPOLOGY_DB_PATH` in `src/global.ts`).
pub fn topology_db_path(data_dir: &Path) -> PathBuf {
    normalize_abs(data_dir).join("topology.db")
}

/// `toPosixAbsolute`: normalize separators; already-absolute paths keep their
/// spelling, relative ones resolve against the current directory.
fn posix_absolute(path: &str) -> String {
    let normalized = normalize_abs(Path::new(path));
    let mut text = normalized.to_string_lossy().replace('\\', "/");
    while text.len() > 1 && text.ends_with('/') {
        text.pop();
    }
    text
}

fn is_ancestor_or_self(ancestor: &str, path: &str) -> bool {
    if ancestor == "/" {
        return path.starts_with('/');
    }
    path == ancestor
        || (path.starts_with(ancestor)
            && path.as_bytes().get(ancestor.len()).copied() == Some(b'/'))
}

fn read_subproject_roots(db_path: &Path) -> Vec<String> {
    if !db_path.is_file() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_millis(50));
    let Ok(mut stmt) = conn.prepare("SELECT DISTINCT repo_root FROM subprojects") else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok).collect()
}

/// Deepest registered subproject (`topology.db` `subprojects.repo_root`) that
/// is an ancestor-or-self of `cwd`. Read-only, best-effort: returns `None`
/// when `topology.db` is missing/unreadable or nothing matches.
pub fn find_subproject_root_for_path(cwd: &str, data_dir: &Path) -> Option<String> {
    let abs = posix_absolute(cwd);
    let mut best: Option<String> = None;
    for root in read_subproject_roots(&topology_db_path(data_dir)) {
        let candidate = posix_absolute(&root);
        // A filesystem-root row is always bad data (#273).
        if candidate == "/" {
            continue;
        }
        // Among ancestors-of-`abs`, the longest path is the deepest ancestor.
        if is_ancestor_or_self(&candidate, &abs)
            && best
                .as_ref()
                .map(|current| candidate.len() > current.len())
                .unwrap_or(true)
        {
            best = Some(candidate);
        }
    }
    best
}

/// True when `root` is ITSELF a registered subproject `repo_root` (not merely
/// living under one).
pub fn is_known_subproject(root: &str, data_dir: &Path) -> bool {
    find_subproject_root_for_path(root, data_dir).as_deref() == Some(posix_absolute(root).as_str())
}

/// Resolve the most-specific KNOWN project root for a session: the deeper of
/// the registered-project ancestor and the registered *subproject* repo_root.
/// Falls back to `None` when neither covers the path.
pub fn resolve_deepest_known_root(
    root: &str,
    registry_ancestor: Option<String>,
    data_dir: &Path,
) -> Option<String> {
    let subproject = find_subproject_root_for_path(root, data_dir);
    match (registry_ancestor, subproject) {
        (Some(registry), Some(sub)) => Some(if sub.len() > registry.len() {
            sub
        } else {
            registry
        }),
        (Some(registry), None) => Some(registry),
        (None, Some(sub)) => Some(sub),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_topology(data_dir: &Path, roots: &[&str]) {
        let path = topology_db_path(data_dir);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE subprojects (id INTEGER PRIMARY KEY, repo_root TEXT NOT NULL);",
        )
        .unwrap();
        for root in roots {
            conn.execute("INSERT INTO subprojects (repo_root) VALUES (?1)", [root])
                .unwrap();
        }
    }

    #[test]
    fn missing_or_empty_topology_resolves_nothing() {
        let tmp = trace_testkit::TempDir::new("subproject-missing");
        assert_eq!(
            find_subproject_root_for_path("/repos/the", tmp.path()),
            None
        );
        assert!(!is_known_subproject("/repos/the", tmp.path()));
        seed_topology(tmp.path(), &[]);
        assert_eq!(
            find_subproject_root_for_path("/repos/the", tmp.path()),
            None
        );
    }

    #[test]
    fn deepest_subproject_root_wins_and_root_rows_are_ignored() {
        let tmp = trace_testkit::TempDir::new("subproject-deepest");
        seed_topology(
            tmp.path(),
            &[
                "/",
                "/repos/the",
                "/repos/the/fair/fair-front",
                "/repos/other",
            ],
        );
        assert_eq!(
            find_subproject_root_for_path("/repos/the/fair/fair-front/src", tmp.path()).as_deref(),
            Some("/repos/the/fair/fair-front")
        );
        assert_eq!(
            find_subproject_root_for_path("/repos/the/thewed/thewed-laravel", tmp.path())
                .as_deref(),
            Some("/repos/the")
        );
        assert!(is_known_subproject(
            "/repos/the/fair/fair-front",
            tmp.path()
        ));
        assert!(!is_known_subproject(
            "/repos/the/fair/fair-front/src",
            tmp.path()
        ));
        assert!(is_known_subproject("/repos/the", tmp.path()));
        assert_eq!(
            find_subproject_root_for_path("/elsewhere", tmp.path()),
            None
        );
    }

    #[test]
    fn deepest_known_root_compares_registry_and_subproject_depths() {
        let tmp = trace_testkit::TempDir::new("subproject-compare");
        seed_topology(tmp.path(), &["/repos/the/fair/fair-front"]);
        assert_eq!(
            resolve_deepest_known_root(
                "/repos/the/fair/fair-front/src",
                Some("/repos/the".to_string()),
                tmp.path()
            )
            .as_deref(),
            Some("/repos/the/fair/fair-front")
        );
        assert_eq!(
            resolve_deepest_known_root(
                "/repos/the/other",
                Some("/repos/the/other".to_string()),
                tmp.path()
            )
            .as_deref(),
            Some("/repos/the/other")
        );
        assert_eq!(
            resolve_deepest_known_root("/repos/unrelated", None, tmp.path()),
            None
        );
    }
}
