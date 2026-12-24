// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Go module import resolution (`go.mod` module path → package directory).

use std::collections::{HashMap, HashSet};

use super::scratch::{normalize_into, with_scratch, Scratch};

/// `go.mod` module path (empty when unavailable).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoResolver {
    pub module_path: Option<String>,
}

/// Per-run package index built once from an indexed file set: directory →
/// chosen direct `.go` file (non-test lexicographically first, else the
/// lexicographically first test file). Bounded by the number of Go package
/// directories and owned by the caller's context, never shared globally.
pub(crate) struct GoFileIndex {
    packages: HashMap<String, String>,
}

impl GoFileIndex {
    pub(crate) fn build(files: &HashSet<String>) -> Self {
        struct Choice {
            best: String,
            non_test: bool,
        }
        let mut choices: HashMap<String, Choice> = HashMap::new();
        for file in files {
            if !file.ends_with(".go") {
                continue;
            }
            let dir = match file.rfind('/') {
                None => "",
                // A leading slash would be skipped by the normalized resolver
                // prefix; never treat it as the repository root package.
                Some(0) => continue,
                Some(index) => &file[..index],
            };
            let is_test = file.ends_with("_test.go");
            if let Some(choice) = choices.get_mut(dir) {
                if !is_test && !choice.non_test {
                    // Any non-test file beats a test file.
                    choice.best.clone_from(file);
                    choice.non_test = true;
                } else if is_test == !choice.non_test && file.as_str() < choice.best.as_str() {
                    // Same class (both test or both non-test): keep the
                    // lexicographically first path, matching sort order.
                    choice.best.clone_from(file);
                }
            } else {
                choices.insert(
                    dir.to_string(),
                    Choice {
                        best: file.clone(),
                        non_test: !is_test,
                    },
                );
            }
        }
        let packages = choices
            .into_iter()
            .map(|(dir, choice)| (dir, choice.best))
            .collect();
        Self { packages }
    }

    fn resolve(&self, dir: &str) -> Option<&str> {
        self.packages.get(dir).map(String::as_str)
    }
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
    /// Normalized package directory for a module-local import (used by scoped
    /// pipeline lookups to load just that directory's files).
    pub(crate) fn import_dir(&self, import_path: &str) -> Option<String> {
        with_scratch(|scratch| {
            let Scratch { path, .. } = scratch;
            self.normalize_import_dir(import_path, path)
                .map(str::to_owned)
        })
    }

    /// Resolve an import path inside the same module to a `.go` file in its
    /// package directory (preferring non-test files, lexicographically first).
    pub fn resolve_import(&self, import_path: &str, files: &HashSet<String>) -> Option<String> {
        with_scratch(|scratch| self.resolve_import_with(import_path, files, scratch))
    }

    pub(crate) fn resolve_import_with(
        &self,
        import_path: &str,
        files: &HashSet<String>,
        scratch: &mut Scratch,
    ) -> Option<String> {
        let Scratch { path, .. } = scratch;
        let dir = self.normalize_import_dir(import_path, path)?;
        if !dir.is_empty() {
            path.push('/');
        }
        let prefix = path.as_str();
        let mut best_any: Option<&str> = None;
        let mut best_non_test: Option<&str> = None;
        for file in files {
            let file = file.as_str();
            if file.starts_with(prefix)
                && file.ends_with(".go")
                && !file[prefix.len()..].contains('/')
            {
                if best_any.is_none_or(|best| file < best) {
                    best_any = Some(file);
                }
                if !file.ends_with("_test.go") && best_non_test.is_none_or(|best| file < best) {
                    best_non_test = Some(file);
                }
            }
        }
        best_non_test.or(best_any).map(str::to_owned)
    }

    pub(crate) fn resolve_import_indexed(
        &self,
        import_path: &str,
        index: &GoFileIndex,
        scratch: &mut Scratch,
    ) -> Option<String> {
        let Scratch { path, .. } = scratch;
        let dir = self.normalize_import_dir(import_path, path)?;
        index.resolve(dir).map(str::to_owned)
    }

    fn normalize_import_dir<'a>(&self, import_path: &str, path: &'a mut String) -> Option<&'a str> {
        let module = self.module_path.as_deref()?;
        let rel = if import_path == module {
            ""
        } else {
            import_path.strip_prefix(module)?.strip_prefix('/')?
        };
        if !normalize_into(path, rel) {
            return None;
        }
        Some(path.as_str())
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

    #[test]
    fn indexed_resolution_matches_full_scan_and_test_preference() {
        let resolver = GoResolver {
            module_path: parse_go_mod("module example.com/app\n"),
        };
        let set: HashSet<String> = [
            "main_test.go",
            "main.go",
            "pkg/a/z.go",
            "pkg/a/a.go",
            "pkg/a/a_test.go",
            "pkg/a/sub/deep.go",
            "pkg/testonly/b_test.go",
            "pkg/testonly/a_test.go",
            "pkg//weird.go",
            "/pkg/lead.go",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let index = GoFileIndex::build(&set);
        for import in [
            "example.com/app",
            "example.com/app/pkg/a",
            "example.com/app/pkg/a/sub",
            "example.com/app/pkg/testonly",
            "example.com/app/pkg/missing",
            "example.com/app/pkg/",
            "example.com/app//pkg/a",
            "example.com/app/pkg/../pkg/a",
            "example.com/other/pkg/a",
        ] {
            let scanned = resolver.resolve_import(import, &set);
            let indexed =
                with_scratch(|scratch| resolver.resolve_import_indexed(import, &index, scratch));
            assert_eq!(
                indexed, scanned,
                "indexed resolution should match scan for {import}"
            );
        }
        assert_eq!(
            resolver.resolve_import("example.com/app", &set).as_deref(),
            Some("main.go")
        );
        assert_eq!(
            resolver
                .resolve_import("example.com/app/pkg/testonly", &set)
                .as_deref(),
            Some("pkg/testonly/a_test.go")
        );
    }
}
