use std::path::{Component, Path, PathBuf};

/// Resolve the trace-mcp data directory using the same env precedence as the
/// TypeScript runtime (`TRACE_MCP_DATA_DIR`, then `TRACE_MCP_HOME`, then
/// `~/.trace`).
pub fn data_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("TRACE_MCP_DATA_DIR") {
        let p = PathBuf::from(v);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    if let Some(v) = std::env::var_os("TRACE_MCP_HOME") {
        let p = PathBuf::from(v);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".trace")
}

/// Per-project index DB directory: `<data_dir>/index`.
pub fn index_dir() -> PathBuf {
    data_dir().join("index")
}

/// Lexically normalise a path to an absolute path (does not resolve symlinks,
/// matching Node's `path.resolve` for the common cases).
pub fn normalize_abs(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// First 12 hex chars of SHA-256(absPath), matching `projectHash()` in `src/global.ts`.
pub fn project_hash(abs_path: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(abs_path.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(12);
    for byte in digest.iter().take(6) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Sanitised basename, matching `projectName()` in `src/global.ts`.
pub fn project_name(abs_path: &str) -> String {
    Path::new(abs_path)
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| {
            s.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                        c
                    } else {
                        '_'
                    }
                })
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "project".to_string())
}

/// Default per-project SQLite path:
/// `<data_dir>/index/<projectName>-<projectHash>.db`.
pub fn default_db_path(project_root: &Path) -> PathBuf {
    let abs = normalize_abs(project_root);
    let abs_str = abs.to_string_lossy();
    let name = project_name(&abs_str);
    let hash = project_hash(&abs_str);
    index_dir().join(format!("{name}-{hash}.db"))
}

/// Resolved workspace configuration for one indexed project.
#[derive(Debug, Clone)]
pub struct TraceConfig {
    pub project_root: PathBuf,
    pub db_path: PathBuf,
}

impl TraceConfig {
    /// Build a config for `project_root` using the default DB location.
    pub fn for_project(project_root: impl Into<PathBuf>) -> Self {
        let project_root = normalize_abs(&project_root.into());
        let db_path = default_db_path(&project_root);
        Self {
            project_root,
            db_path,
        }
    }

    /// Override the database path (used by tests and `--db`).
    pub fn with_db(mut self, db_path: impl Into<PathBuf>) -> Self {
        self.db_path = normalize_abs(&db_path.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_hash_and_name_match_ts_rules() {
        assert_eq!(project_hash("/tmp/my-app").len(), 12);
        assert_eq!(project_name("/tmp/my app!"), "my_app_");
        let p = default_db_path(Path::new("/tmp/my-app"));
        assert!(p.to_string_lossy().contains("my-app-"));
        assert!(p.extension().and_then(|e| e.to_str()) == Some("db"));
    }

    #[test]
    fn normalize_removes_dot_segments() {
        let p = normalize_abs(Path::new("/tmp/a/./b/../c"));
        assert_eq!(p, PathBuf::from("/tmp/a/c"));
    }
}
