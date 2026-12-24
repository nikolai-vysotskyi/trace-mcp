// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Python import resolution (dotted modules, packages, relative imports).
//!
//! Pure path resolution so it works as soon as a Python language plugin
//! (WP-B1) feeds imports into the pipeline.

use std::collections::HashSet;

use super::scratch::{normalize_into, with_scratch, Scratch};
use super::FileLookup;

/// Resolve a Python import specifier (`app.views`, `.views`, `..pkg.util`)
/// relative to `from_path` to an indexed repo-relative `.py` file.
pub fn resolve_python_import(
    from_path: &str,
    specifier: &str,
    files: &HashSet<String>,
) -> Option<String> {
    with_scratch(|scratch| resolve_python_import_with(from_path, specifier, files, scratch))
}

pub(crate) fn resolve_python_import_with<F: FileLookup + ?Sized>(
    from_path: &str,
    specifier: &str,
    files: &F,
    scratch: &mut Scratch,
) -> Option<String> {
    let specifier = specifier.trim();
    if specifier.is_empty() {
        return None;
    }
    let leading_dots = specifier.bytes().take_while(|byte| *byte == b'.').count();
    let rest = &specifier[leading_dots..];

    let base_dir = if leading_dots > 0 {
        let mut dir = from_path.rfind('/').map(|i| &from_path[..i]).unwrap_or("");
        for _ in 1..leading_dots {
            let i = dir.rfind('/')?;
            dir = &dir[..i];
        }
        dir
    } else {
        ""
    };

    // Join base directory segments and specifier segments in-place using the
    // exact `split('/')` / `split('.')` sequence from the original resolver,
    // then pop one segment per loop iteration instead of rebuilding a Vec of
    // owned Strings and re-joining it every time.
    let Scratch {
        raw,
        path,
        candidate,
        boundaries,
        ..
    } = scratch;
    raw.clear();
    boundaries.clear();
    let mut base_nonempty = 0usize;
    if !base_dir.is_empty() {
        for segment in base_dir.split('/') {
            push_raw_segment(raw, boundaries, segment);
            if !segment.is_empty() {
                base_nonempty += 1;
            }
        }
    }
    if !rest.is_empty() {
        for segment in rest.split('.') {
            push_raw_segment(raw, boundaries, segment);
        }
    }

    loop {
        if boundaries.is_empty() {
            return None;
        }
        // `resolve_module_file`: normalize the joined base, then try
        // `<base>.py` and `<base>/__init__.py` in that order.
        if normalize_into(path, raw) && !path.is_empty() {
            candidate.clear();
            candidate.push_str(path);
            candidate.push_str(".py");
            if files.contains(candidate.as_str()) {
                return Some(candidate.clone());
            }
            candidate.clear();
            candidate.push_str(path);
            candidate.push_str("/__init__.py");
            if files.contains(candidate.as_str()) {
                return Some(candidate.clone());
            }
        }
        if leading_dots > 0 && boundaries.len() <= base_nonempty {
            return None;
        }
        // Pop the last segment (including any `/` inside that segment text).
        let start = boundaries.pop().expect("checked non-empty above");
        if start == 0 {
            raw.clear();
        } else {
            raw.truncate(start - 1);
        }
    }
}

fn push_raw_segment(raw: &mut String, boundaries: &mut Vec<usize>, segment: &str) {
    if !boundaries.is_empty() {
        raw.push('/');
    }
    boundaries.push(raw.len());
    raw.push_str(segment);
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

    #[test]
    fn relative_imports_that_escape_or_repeat_dots_resolve_safely() {
        let set = files(&["app/views.py", "views.py", "app/utils.py"]);
        assert_eq!(
            resolve_python_import("app/urls.py", "....views", &set),
            None
        );
        assert_eq!(
            resolve_python_import("urls.py", ".views", &set).as_deref(),
            Some("views.py")
        );
        assert_eq!(resolve_python_import("app/urls.py", "....", &set), None);
        assert_eq!(
            resolve_python_import("app/urls.py", "  .views  ", &set).as_deref(),
            Some("app/views.py")
        );
        assert_eq!(
            resolve_python_import("app/sub/deep/x.py", "..utils", &set).as_deref(),
            None
        );
        assert_eq!(
            resolve_python_import("app/urls.py", "app..utils", &set).as_deref(),
            Some("app/utils.py")
        );
        // A dot-separated segment containing `/` must be popped as one unit.
        let slash_set = files(&["x.py", "x/foo.py"]);
        assert_eq!(
            resolve_python_import("app/urls.py", "x.foo/bar", &slash_set).as_deref(),
            Some("x.py")
        );
    }
}
