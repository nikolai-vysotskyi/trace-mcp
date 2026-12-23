// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

use std::path::{Component, Path, PathBuf};

/// Resolve the canonical user home directory (`HOME`, then `USERPROFILE`).
fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Expand a leading `~` against the user home directory (mirrors TS
/// `override.startsWith('~') ? path.join(os.homedir(), override.slice(1))`).
fn expand_tilde(value: &str, home: &Path) -> PathBuf {
    match value.strip_prefix('~') {
        Some(rest) => {
            let rest = rest.trim_start_matches(['/', '\\']);
            if rest.is_empty() {
                home.to_path_buf()
            } else {
                home.join(rest)
            }
        }
        None => PathBuf::from(value),
    }
}

/// Pure env-resolution core for [`data_dir`], mirroring TS `src/global.ts`:
/// `TRACE_MCP_DATA_DIR` → `TRACE_MCP_HOME` → `TRACE_HOME`, `~` expanded
/// against the home dir, relative overrides resolved against the cwd,
/// otherwise `<home>/.trace`.
fn resolve_data_dir(get: &dyn Fn(&str) -> Option<String>, home: &Path, cwd: &Path) -> PathBuf {
    for key in ["TRACE_MCP_DATA_DIR", "TRACE_MCP_HOME", "TRACE_HOME"] {
        let Some(raw) = get(key) else { continue };
        if raw.is_empty() {
            continue;
        }
        let expanded = expand_tilde(&raw, home);
        let absolute = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        return normalize_abs(&absolute);
    }
    home.join(".trace")
}

/// Resolve the trace-mcp data directory using the same env precedence as the
/// TypeScript runtime (`TRACE_MCP_DATA_DIR`, then `TRACE_MCP_HOME`, then
/// `TRACE_HOME`, then `~/.trace`), expanding a leading `~` in the override.
pub fn data_dir() -> PathBuf {
    let home = home_dir();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    resolve_data_dir(&|key| std::env::var(key).ok(), &home, &cwd)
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
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hasher = Sha256::new();
    hasher.update(abs_path.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(12);
    // Lowercase hex without the intermediate `format!("{byte:02x}")`
    // allocation per byte.
    for byte in digest.iter().take(6) {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Sanitised basename, matching `projectName()` in `src/global.ts`.
pub fn project_name(abs_path: &str) -> String {
    Path::new(abs_path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(|s| {
            // One allocation sized for the filename instead of letting
            // `chars().map(..).collect()` grow from a lower-bound hint.
            let mut out = String::with_capacity(s.len());
            for c in s.chars() {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    out.push(c);
                } else {
                    out.push('_');
                }
            }
            out
        })
        .unwrap_or_else(|| "project".to_string())
}

/// Default DB path for an already-normalised absolute project root.
fn default_db_path_for(abs: &Path) -> PathBuf {
    let abs_str = abs.to_string_lossy();
    let name = project_name(&abs_str);
    let hash = project_hash(&abs_str);
    index_dir().join(format!("{name}-{hash}.db"))
}

/// Default per-project SQLite path:
/// `<data_dir>/index/<projectName>-<projectHash>.db`.
pub fn default_db_path(project_root: &Path) -> PathBuf {
    let abs = normalize_abs(project_root);
    default_db_path_for(&abs)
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
        // `project_root` is already absolute; avoid a second component walk.
        let db_path = default_db_path_for(&project_root);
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
        assert_eq!(project_hash("/tmp/my-app"), "1bcbc5ebe844");
        assert_eq!(project_hash("/tmp/my-app").len(), 12);
        assert!(project_hash("/tmp/my-app")
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(project_name("/tmp/my app!"), "my_app_");
        // Basename sanitisation keeps `.`, `_` and `-`; replaces others.
        assert_eq!(project_name("/work/café.v2"), "caf_.v2");
        // Missing/empty basename falls back to the stable default.
        assert_eq!(project_name("/"), "project");
        assert_eq!(project_name(""), "project");
        let p = default_db_path(Path::new("/tmp/my-app"));
        let rendered = p.to_string_lossy();
        assert!(rendered.contains("my-app-1bcbc5ebe844.db"), "{rendered}");
        assert_eq!(p.extension().and_then(|e| e.to_str()), Some("db"));
        // `for_project` normalises once and produces the same DB filename.
        let config = TraceConfig::for_project("/tmp/my-app/");
        assert_eq!(config.project_root, PathBuf::from("/tmp/my-app"));
        assert_eq!(config.db_path, p);
    }

    #[test]
    fn expand_tilde_handles_unix_and_windows_separators() {
        let home = Path::new("/Users/tester");
        assert_eq!(
            expand_tilde("~/trace-dev", home),
            PathBuf::from("/Users/tester/trace-dev")
        );
        assert_eq!(
            expand_tilde("~\\trace-dev", home),
            PathBuf::from("/Users/tester/trace-dev")
        );
        assert_eq!(expand_tilde("~", home), PathBuf::from("/Users/tester"));
        assert_eq!(
            expand_tilde("~user/x", home),
            PathBuf::from("/Users/tester/user/x")
        );
        assert_eq!(expand_tilde("/abs/path", home), PathBuf::from("/abs/path"));
        assert_eq!(
            expand_tilde("relative/path", home),
            PathBuf::from("relative/path")
        );
    }

    #[test]
    fn with_db_normalises_override_path() {
        let config =
            TraceConfig::for_project("/tmp/my-app").with_db("/tmp/other/./nested/../index.db");
        assert_eq!(config.db_path, PathBuf::from("/tmp/other/index.db"));
    }

    #[test]
    fn data_dir_matches_ts_env_contract() {
        let resolve_with = |vars: &[(&str, &str)]| {
            let home = Path::new("/Users/tester");
            let cwd = Path::new("/work");
            resolve_data_dir(
                &|key| {
                    vars.iter()
                        .find(|(k, _)| *k == key)
                        .map(|(_, v)| v.to_string())
                },
                home,
                cwd,
            )
        };
        // Default: ~/.trace
        assert_eq!(resolve_with(&[]), PathBuf::from("/Users/tester/.trace"));
        // Precedence: TRACE_MCP_DATA_DIR > TRACE_MCP_HOME > TRACE_HOME.
        assert_eq!(
            resolve_with(&[
                ("TRACE_MCP_DATA_DIR", "/data"),
                ("TRACE_MCP_HOME", "/home"),
                ("TRACE_HOME", "/third"),
            ]),
            PathBuf::from("/data")
        );
        assert_eq!(
            resolve_with(&[("TRACE_MCP_HOME", "/home"), ("TRACE_HOME", "/third")]),
            PathBuf::from("/home")
        );
        assert_eq!(
            resolve_with(&[("TRACE_HOME", "/third")]),
            PathBuf::from("/third")
        );
        // Empty overrides fall through.
        assert_eq!(
            resolve_with(&[("TRACE_MCP_DATA_DIR", ""), ("TRACE_MCP_HOME", "/x")]),
            PathBuf::from("/x")
        );
        // Leading tilde expands against home (no shell expansion in MCP configs).
        assert_eq!(
            resolve_with(&[("TRACE_MCP_DATA_DIR", "~/trace-dev")]),
            PathBuf::from("/Users/tester/trace-dev")
        );
        assert_eq!(
            resolve_with(&[("TRACE_MCP_DATA_DIR", "~")]),
            PathBuf::from("/Users/tester")
        );
        // Relative overrides resolve against cwd (like path.resolve).
        assert_eq!(
            resolve_with(&[("TRACE_HOME", "rel/home")]),
            PathBuf::from("/work/rel/home")
        );
    }

    #[test]
    fn normalize_removes_dot_segments_and_trailing_slashes() {
        let p = normalize_abs(Path::new("/tmp/a/./b/../c"));
        assert_eq!(p, PathBuf::from("/tmp/a/c"));
        assert_eq!(
            normalize_abs(Path::new("/tmp/a/../../etc")),
            PathBuf::from("/etc")
        );
        assert_eq!(normalize_abs(Path::new("/tmp/x/")), PathBuf::from("/tmp/x"));
    }
}
