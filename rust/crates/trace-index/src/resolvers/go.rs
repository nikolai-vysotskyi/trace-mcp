// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Go module import resolution (`go.mod` module path → package directory).

use std::collections::HashSet;

use super::ts_js::normalize_relative_path;

/// `go.mod` module path (empty when unavailable).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoResolver {
    pub module_path: Option<String>,
}

/// Extract the `module <path>` line from a `go.mod` file.
pub fn parse_go_mod(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("module ") {
            let module = rest.split_whitespace().next().unwrap_or("").trim();
            if !module.is_empty() {
                return Some(module.to_string());
            }
        }
    }
    None
}

impl GoResolver {
    /// Resolve an import path inside the same module to a `.go` file in its
    /// package directory (preferring non-test files, lexicographically first).
    pub fn resolve_import(&self, import_path: &str, files: &HashSet<String>) -> Option<String> {
        let module = self.module_path.as_deref()?;
        let rel = if import_path == module {
            String::new()
        } else {
            import_path.strip_prefix(&format!("{module}/"))?.to_string()
        };
        let dir = normalize_relative_path(&rel)?;
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut candidates: Vec<&String> = files
            .iter()
            .filter(|f| {
                f.starts_with(&prefix) && f.ends_with(".go") && !f[prefix.len()..].contains('/')
            })
            .collect();
        candidates.sort();
        candidates
            .iter()
            .find(|f| !f.ends_with("_test.go"))
            .or_else(|| candidates.first())
            .map(|s| (*s).clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_go_mod_and_resolves_package_dir() {
        let module = parse_go_mod("module github.com/acme/app\n\ngo 1.22\n");
        assert_eq!(module.as_deref(), Some("github.com/acme/app"));
        let resolver = GoResolver {
            module_path: module,
        };
        let set: HashSet<String> = [
            "cmd/server/main.go",
            "internal/handler/users.go",
            "internal/handler/users_test.go",
            "internal/model/user.go",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(
            resolver
                .resolve_import("github.com/acme/app/internal/handler", &set)
                .as_deref(),
            Some("internal/handler/users.go")
        );
        assert_eq!(
            resolver
                .resolve_import("github.com/acme/app/internal/model", &set)
                .as_deref(),
            Some("internal/model/user.go")
        );
        assert_eq!(resolver.resolve_import("github.com/acme/app", &set), None);
        assert_eq!(resolver.resolve_import("github.com/other/pkg", &set), None);
    }
}
