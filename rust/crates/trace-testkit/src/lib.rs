// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared test helpers: locating workspace fixtures/contracts and creating
//! isolated temporary copies of fixture repositories.
//!
//! Used by unit/integration/contract tests across crates so parallel work
//! packages test against one set of fixtures (`rust/fixtures/`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Absolute path to the Cargo workspace root (`rust/`).
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/<name> should live two levels below the workspace root")
        .to_path_buf()
}

/// `rust/fixtures/` directory.
pub fn fixtures_dir() -> PathBuf {
    workspace_root().join("fixtures")
}

/// A named fixture repository/entry under `rust/fixtures/`.
pub fn fixture_path(name: &str) -> PathBuf {
    fixtures_dir().join(name)
}

/// `rust/fixtures/contracts/` — MCP wire snapshots and tool-list contracts.
pub fn contracts_dir() -> PathBuf {
    fixtures_dir().join("contracts")
}

/// A named contract file under `rust/fixtures/contracts/`.
pub fn contract_path(name: &str) -> PathBuf {
    contracts_dir().join(name)
}

/// Read a contract JSON file, panicking with a helpful message when missing.
pub fn read_contract_json(name: &str) -> serde_json::Value {
    let path = contract_path(name);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read contract {}: {e}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|e| panic!("invalid JSON in contract {}: {e}", path.display()))
}

/// Compare `actual` with `fixtures/contracts/<name>`. Set `UPDATE_CONTRACTS=1`
/// to rewrite the snapshot from the current output (used when intentionally
/// evolving a contract).
pub fn assert_contract_matches(name: &str, actual: &serde_json::Value) {
    let path = contract_path(name);
    if std::env::var("UPDATE_CONTRACTS").is_ok() {
        let rendered = serde_json::to_string_pretty(actual).expect("serialize contract");
        fs::write(&path, format!("{rendered}\n"))
            .unwrap_or_else(|e| panic!("failed to write contract {}: {e}", path.display()));
        return;
    }
    let expected = read_contract_json(name);
    assert_eq!(
        actual,
        &expected,
        "contract mismatch for {} (run `UPDATE_CONTRACTS=1 cargo test` to refresh the snapshot)",
        path.display()
    );
}

/// An isolated temporary directory removed on drop.
///
/// Layout when created via `from_fixture`:
/// `<root>/repo/...` (the project root returned by `path()`)
/// `<root>/trace-index.db` (DB returned by `db_path()`, outside the repo so
/// the walker never sees it).
#[derive(Debug)]
pub struct TempDir {
    root: PathBuf,
    repo: PathBuf,
}

impl TempDir {
    /// Create a fresh unique directory under the OS temp dir.
    pub fn new(tag: &str) -> Self {
        let sanitized: String = tag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "trace-mcp-rust-tests-{}-{}-{n}-{nanos}",
            std::process::id(),
            sanitized
        ));
        fs::create_dir_all(&root).expect("create temp dir");
        Self {
            repo: root.clone(),
            root,
        }
    }

    /// Create a temp dir populated with a copy of `fixtures/<fixture>` at
    /// `<root>/repo`; the DB path lives beside it at `<root>/trace-index.db`.
    pub fn from_fixture(tag: &str, fixture: &str) -> Self {
        let mut dir = Self::new(tag);
        let src = fixture_path(fixture);
        assert!(
            src.is_dir(),
            "fixture directory not found: {}",
            src.display()
        );
        dir.repo = dir.root.join("repo");
        copy_dir_recursive(&src, &dir.repo).expect("copy fixture");
        dir
    }

    /// Project root path (the copied fixture repo for `from_fixture`).
    pub fn path(&self) -> &Path {
        &self.repo
    }

    /// Default SQLite path inside the temp dir (outside the repo).
    pub fn db_path(&self) -> PathBuf {
        self.root.join("trace-index.db")
    }

    /// Join a relative path inside the project root.
    pub fn join(&self, rel: &str) -> PathBuf {
        self.repo.join(rel)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Recursively copy `src` into `dst` (creating `dst`).
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Write a file inside a temp dir, creating parent directories.
pub fn write_file(root: &Path, rel: &str, contents: &str) -> PathBuf {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(&path, contents).expect("write fixture file");
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures_and_contracts_exist() {
        assert!(fixture_path("sample-repo").is_dir());
        for name in [
            "tools_list.json",
            "initialize.json",
            "get_outline_auth.json",
            "search_login.json",
            "get_symbol_login.json",
        ] {
            assert!(contract_path(name).is_file(), "missing contract {name}");
        }
    }

    #[test]
    fn temp_dir_copies_fixture_and_cleans_up() {
        let tmp = TempDir::from_fixture("copy-test", "sample-repo");
        assert!(tmp.join("src/auth.ts").is_file());
        let path = tmp.path().to_path_buf();
        drop(tmp);
        assert!(!path.exists());
    }
}
