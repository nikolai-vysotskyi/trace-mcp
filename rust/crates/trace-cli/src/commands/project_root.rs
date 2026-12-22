// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Project-root detection, worktree resolution and dangerous-root guard
//! mirroring `src/project-root.ts` and `src/dangerous-root.ts`.

use std::fs;
use std::path::{Path, PathBuf};

use super::paths::{raw_home_dir, resolve_state_home, resolve_user_home, Paths};
use super::registry;

pub const ROOT_MARKERS: &[&str] = &[
    ".git",
    "package.json",
    "go.mod",
    "Cargo.toml",
    "composer.json",
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "Gemfile",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "CMakeLists.txt",
    "meson.build",
    "Directory.Build.props",
    "pubspec.yaml",
    "mix.exs",
    "rebar.config",
    "build.sbt",
    "Package.swift",
    "stack.yaml",
    "cabal.project",
    "dune-project",
    "deps.edn",
    "Project.toml",
    "build.zig",
    "gleam.toml",
    "elm.json",
    "flake.nix",
    "project.godot",
];

const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "vendor",
    ".svn",
    "__pycache__",
    ".tox",
    "dist",
    "build",
    "out",
    "target",
    "coverage",
    ".next",
    ".nuxt",
    ".turbo",
    ".cache",
    "tmp",
    "temp",
    "venv",
    ".venv",
    "Pods",
    "DerivedData",
];

const NON_PROJECT_DIRS: &[&str] = &[
    "src",
    "source",
    "lib",
    "test",
    "tests",
    "spec",
    "specs",
    "docs",
    "doc",
    "documentation",
    "public",
    "static",
    "assets",
    "fixtures",
    "__tests__",
    "__mocks__",
    "site",
];

/// Check whether `dir` itself contains a project root marker.
pub fn has_root_markers(dir: &Path) -> bool {
    let abs = trace_core::normalize_abs(dir);
    ROOT_MARKERS.iter().any(|marker| abs.join(marker).exists())
}

/// Immediate child directories containing a root marker.
pub fn discover_child_projects(parent: &Path) -> Vec<PathBuf> {
    let abs = trace_core::normalize_abs(parent);
    let mut children = Vec::new();
    let Ok(entries) = fs::read_dir(&abs) else {
        return children;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        if NON_PROJECT_DIRS.contains(&name.as_str()) {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let child = entry.path();
        if has_root_markers(&child) {
            children.push(child);
        }
    }
    children.sort();
    children
}

fn expand_env_root(raw: &str) -> PathBuf {
    let home = raw_home_dir();
    let expanded = if raw == "~" {
        home
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    };
    trace_core::normalize_abs(&expanded)
}

/// Resolve the project root by marker walk-up (or `TRACE_MCP_REPO_ROOT`).
/// Mirrors TS `findProjectRoot`; `TRACE_PROJECT_ROOT` is only honored by
/// callers when no explicit path was supplied (index/helper defaults).
pub fn find_project_root(paths: &Paths, from: &Path) -> Result<PathBuf, String> {
    if let Ok(raw) = std::env::var("TRACE_MCP_REPO_ROOT") {
        if !raw.is_empty() {
            return Ok(expand_env_root(&raw));
        }
    }
    let original = from.to_string_lossy().into_owned();
    let mut dir = trace_core::normalize_abs(from);
    loop {
        if has_root_markers(&dir) {
            return Ok(dir);
        }
        if registry::get_project(paths, &dir).is_some() {
            return Ok(dir);
        }
        let Some(parent) = dir.parent() else {
            break;
        };
        if parent == dir {
            break;
        }
        dir = parent.to_path_buf();
    }
    Err(format!(
        "Could not find project root from {original}. Looked for: {}",
        ROOT_MARKERS.join(", ")
    ))
}

/// Linked git worktree info (`main_root`) when `dir` sits inside one.
pub fn detect_git_worktree(dir: &Path) -> Option<PathBuf> {
    let abs = trace_core::normalize_abs(dir);
    let project_dir = find_project_root_fallback(&abs)?;
    let git_entry = project_dir.join(".git");
    let meta = fs::symlink_metadata(&git_entry).ok()?;
    if !meta.is_file() {
        return None;
    }
    let content = fs::read_to_string(&git_entry).ok()?;
    let line = content.trim();
    let gitdir = line.strip_prefix("gitdir:")?.trim();
    if gitdir.is_empty() {
        return None;
    }
    let worktree_admin = {
        let p = Path::new(gitdir);
        if p.is_absolute() {
            trace_core::normalize_abs(p)
        } else {
            trace_core::normalize_abs(&project_dir.join(p))
        }
    };
    if worktree_admin
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        != Some("worktrees")
    {
        return None;
    }
    let main_git_dir = match fs::read_to_string(worktree_admin.join("commondir")) {
        Ok(raw) => trace_core::normalize_abs(&worktree_admin.join(raw.trim())),
        Err(_) => worktree_admin
            .parent()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)?,
    };
    let main_root = main_git_dir.parent()?.to_path_buf();
    if !main_root.join(".git").is_dir() {
        return None;
    }
    Some(main_root)
}

fn find_project_root_fallback(dir: &Path) -> Option<PathBuf> {
    let mut cur = trace_core::normalize_abs(dir);
    loop {
        if has_root_markers(&cur) {
            return Some(cur);
        }
        let parent = cur.parent()?.to_path_buf();
        if parent == cur {
            return None;
        }
        cur = parent;
    }
}

/// What `trace serve` would index from a directory (shared with `doctor`).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ServeRoots {
    pub cwd: PathBuf,
    pub env_override: Option<String>,
    pub worktree_main_root: Option<String>,
    pub project_root: PathBuf,
    pub index_root: PathBuf,
}

pub fn resolve_serve_roots(paths: &Paths, from: Option<&Path>) -> ServeRoots {
    let cwd = trace_core::normalize_abs(from.unwrap_or_else(|| Path::new(".")));
    let env_override = std::env::var("TRACE_MCP_REPO_ROOT")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|_| find_project_root(paths, &cwd))
        .transpose()
        .ok()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned());
    let project_root = env_override
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.clone());
    let worktree_main_root =
        detect_git_worktree(&project_root).map(|p| p.to_string_lossy().into_owned());
    let index_root = worktree_main_root
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| project_root.clone());
    ServeRoots {
        cwd,
        env_override,
        worktree_main_root,
        project_root,
        index_root,
    }
}

const SYSTEM_DIRS: &[&str] = &[
    "/Users",
    "/home",
    "/root",
    "/System",
    "/Library",
    "/private",
    "/tmp",
    "/private/tmp",
    "/var",
    "/etc",
    "/bin",
    "/sbin",
    "/usr",
    "/opt",
    "/dev",
    "/Volumes",
    "/Applications",
    "/Network",
    "/cores",
    "/proc",
    "/sys",
];

fn strip_private(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("/private/") {
        PathBuf::from(format!("/{rest}"))
    } else {
        path.to_path_buf()
    }
}

fn same_path_or_alias(a: &Path, b: &Path) -> bool {
    let ca = trace_core::normalize_abs(a);
    let cb = trace_core::normalize_abs(b);
    ca == cb
        || strip_private(&ca) == cb
        || ca == strip_private(&cb)
        || strip_private(&ca) == strip_private(&cb)
}

fn is_inside_or_equal(candidate: &Path, root: &Path) -> bool {
    let variants = |p: &Path| {
        let norm = trace_core::normalize_abs(p);
        let alt = strip_private(&norm);
        if alt != norm {
            vec![norm, alt]
        } else {
            vec![norm]
        }
    };
    let cs = variants(candidate);
    let rs = variants(root);
    cs.iter()
        .any(|c| rs.iter().any(|r| c == r || c.starts_with(r)))
}

/// Reason a root must not be indexed, or `None` when acceptable.
pub fn dangerous_root_reason(root: &str) -> Option<String> {
    let abs = trace_core::normalize_abs(Path::new(root));
    let abs_str = abs.to_string_lossy().into_owned();
    if abs.parent().is_none() {
        return Some("filesystem root".to_string());
    }
    let user_home = trace_core::normalize_abs(&resolve_user_home());
    if same_path_or_alias(&abs, &user_home) {
        return Some("home directory".to_string());
    }
    let sys_tmp = trace_core::normalize_abs(&std::env::temp_dir());
    if same_path_or_alias(&abs, &sys_tmp) {
        return Some("system directory".to_string());
    }
    if SYSTEM_DIRS.contains(&abs_str.as_str()) {
        return Some("system directory".to_string());
    }
    // Trace state directory itself / state subdirs.
    let homes = [
        resolve_state_home(),
        user_home.join(".trace"),
        user_home.join(".trace-mcp"),
    ];
    for h in homes {
        if is_inside_or_equal(&abs, &h) {
            return Some("trace state directory".to_string());
        }
    }
    for var in ["TRACE_MCP_DATA_DIR", "TRACE_MCP_HOME", "TRACE_HOME"] {
        if let Ok(raw) = std::env::var(var) {
            if !raw.is_empty() {
                let norm = expand_env_root(&raw);
                if is_inside_or_equal(&abs, &norm) {
                    return Some("trace state directory".to_string());
                }
            }
        }
    }
    if abs
        .components()
        .any(|c| matches!(c.as_os_str().to_str(), Some(".trace") | Some(".trace-mcp")))
    {
        return Some("trace state directory".to_string());
    }
    None
}
