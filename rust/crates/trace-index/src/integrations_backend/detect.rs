// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Framework detection for the backend integration batch.

use std::path::Path;

use crate::walk::WalkedFile;

use super::common::{cached_regex, static_regex};
use super::edge_types::FrameworkId;
use super::go_frameworks::{detect_echo, detect_gin};
use super::laravel::detect_laravel;
use super::rails::detect_rails;
use super::spring::is_spring_config_file;

/// Detect all active backend frameworks, ordered by plugin priority then name.
pub fn detect_frameworks(root: &Path, walked: &[WalkedFile]) -> Vec<FrameworkId> {
    let mut active = Vec::new();
    if detect_laravel(root).is_some() {
        active.push(FrameworkId::Laravel);
    }
    if detect_django(root, walked) {
        active.push(FrameworkId::Django);
    }
    if has_python_dep(root, "flask") {
        active.push(FrameworkId::Flask);
    }
    if has_python_dep(root, "fastapi") {
        active.push(FrameworkId::FastApi);
    }
    if has_python_dep(root, "sqlalchemy") {
        active.push(FrameworkId::SqlAlchemy);
    }
    if walked
        .iter()
        .any(|f| is_spring_config_file(&f.relative_path))
    {
        active.push(FrameworkId::Spring);
    }
    if detect_rails(root) {
        active.push(FrameworkId::Rails);
    }
    if detect_gin(root) {
        active.push(FrameworkId::Gin);
    }
    if detect_echo(root) {
        active.push(FrameworkId::Echo);
    }
    active.sort_by(|a, b| {
        a.priority()
            .cmp(&b.priority())
            .then_with(|| a.name().cmp(b.name()))
    });
    active
}

/// Django detection: manage.py (config/list/disk), pyproject.toml, requirements.txt, setup.py.
pub fn detect_django(root: &Path, walked: &[WalkedFile]) -> bool {
    if walked.iter().any(|f| {
        Path::new(&f.relative_path)
            .file_name()
            .and_then(|n| n.to_str())
            == Some("manage.py")
    }) || root.join("manage.py").is_file()
    {
        return true;
    }
    if let Ok(content) = std::fs::read_to_string(root.join("pyproject.toml")) {
        let has_django = static_regex(r"(?i)django")
            .map(|re| re.is_match(&content))
            .unwrap_or(false);
        let has_deps = static_regex(r"(?i)dependencies|requires")
            .map(|re| re.is_match(&content))
            .unwrap_or(false);
        if has_django && has_deps {
            return true;
        }
    }
    if let Ok(content) = std::fs::read_to_string(root.join("requirements.txt")) {
        if static_regex(r"(?im)^django(?:==|>=|<=|~=|!=|\[|\s|$)")
            .map(|re| re.is_match(&content))
            .unwrap_or(false)
        {
            return true;
        }
    }
    if let Ok(content) = std::fs::read_to_string(root.join("setup.py")) {
        if static_regex(r#"(?i)['"]django['"]"#)
            .map(|re| re.is_match(&content))
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

/// Shared `hasPythonDep(ctx, pkg)` check for Flask / FastAPI / SQLAlchemy.
pub fn has_python_dep(root: &Path, pkg: &str) -> bool {
    let pkg = pkg.to_ascii_lowercase();
    if let Ok(content) = std::fs::read_to_string(root.join("pyproject.toml")) {
        let pattern = format!(r#"(?i)["']{}[>=<\[!~\s"']"#, regex::escape(&pkg));
        if cached_regex(&pattern)
            .map(|re| re.is_match(&content))
            .unwrap_or(false)
        {
            return true;
        }
    }
    if let Ok(content) = std::fs::read_to_string(root.join("requirements.txt")) {
        let pattern = format!("(?im)^{}\\b", regex::escape(&pkg));
        if cached_regex(&pattern)
            .map(|re| re.is_match(&content))
            .unwrap_or(false)
        {
            return true;
        }
    }
    false
}
