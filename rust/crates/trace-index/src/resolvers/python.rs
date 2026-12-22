// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Python import resolution (dotted modules, packages, relative imports).
//!
//! Pure path resolution so it works as soon as a Python language plugin
//! (WP-B1) feeds imports into the pipeline.

use std::collections::HashSet;

use super::ts_js::normalize_relative_path;

/// Resolve a Python import specifier (`app.views`, `.views`, `..pkg.util`)
/// relative to `from_path` to an indexed repo-relative `.py` file.
pub fn resolve_python_import(
    from_path: &str,
    specifier: &str,
    files: &HashSet<String>,
) -> Option<String> {
    let specifier = specifier.trim();
    if specifier.is_empty() {
        return None;
    }
    let leading_dots = specifier.chars().take_while(|c| *c == '.').count();
    let rest = &specifier[leading_dots..];

    let base_dir = if leading_dots > 0 {
        let mut dir = from_path.rfind('/').map(|i| &from_path[..i]).unwrap_or("");
        for _ in 1..leading_dots {
            let i = dir.rfind('/')?;
            dir = &dir[..i];
        }
        dir.to_string()
    } else {
        String::new()
    };

    let mut segments: Vec<String> = Vec::new();
    if !base_dir.is_empty() {
        segments.extend(base_dir.split('/').map(|s| s.to_string()));
    }
    if !rest.is_empty() {
        segments.extend(rest.split('.').map(|s| s.to_string()));
    }

    // `from app.views import index` may produce `app.views.index` as the
    // specifier: try progressively shorter module paths.
    loop {
        if segments.is_empty() {
            return None;
        }
        let base = segments.join("/");
        if let Some(hit) = resolve_module_file(&base, files) {
            return Some(hit);
        }
        if leading_dots > 0
            && segments.len() <= base_dir.split('/').filter(|s| !s.is_empty()).count()
        {
            return None;
        }
        segments.pop();
    }
}

fn resolve_module_file(base: &str, files: &HashSet<String>) -> Option<String> {
    let base = normalize_relative_path(base)?;
    if base.is_empty() {
        return None;
    }
    [format!("{base}.py"), format!("{base}/__init__.py")]
        .into_iter()
        .find(|candidate| files.contains(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn resolves_dotted_and_package_imports() {
        let set = files(&[
            "app/views.py",
            "app/utils/__init__.py",
            "app/models/user.py",
            "app/__init__.py",
        ]);
        assert_eq!(
            resolve_python_import("app/urls.py", "app.views", &set).as_deref(),
            Some("app/views.py")
        );
        assert_eq!(
            resolve_python_import("app/urls.py", "app.utils", &set).as_deref(),
            Some("app/utils/__init__.py")
        );
        assert_eq!(
            resolve_python_import("app/urls.py", "app.models.user.User", &set).as_deref(),
            Some("app/models/user.py")
        );
        // `from . import views` style / relative imports.
        assert_eq!(
            resolve_python_import("app/urls.py", ".views", &set).as_deref(),
            Some("app/views.py")
        );
        assert_eq!(
            resolve_python_import("app/sub/x.py", "..views", &set).as_deref(),
            Some("app/views.py")
        );
        assert_eq!(
            resolve_python_import("app/urls.py", "django.urls", &set),
            None
        );
    }
}
