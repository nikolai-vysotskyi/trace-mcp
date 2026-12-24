// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Module/import resolvers for the indexing pipeline (WP-E).
//!
//! Each resolver maps an import specifier plus the importing file to an
//! indexed repo-relative file path:
//! - [`ts_js`]: relative ESM/CJS imports, TypeScript ESM `.js → .ts`
//!   remapping, directory `index.*` files and `tsconfig.json`/`jsconfig.json`
//!   `baseUrl` + `paths` aliases.
//! - [`php`]: Composer `autoload.psr-4` / `autoload-dev.psr-4` namespace →
//!   directory mapping.
//! - [`python`]: dotted module imports and `__init__.py` packages.
//! - [`go`]: `go.mod` module-path imports resolved to a package directory file.
//!
//! Unresolved or external (node_modules/vendor/stdlib) specifiers return
//! `None`; the pipeline leaves them out of the `imports` graph (phantom
//! package nodes are not part of the scaffold store contract yet).

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

pub mod go;
pub mod php;
pub mod python;
mod scratch;
pub mod ts_js;

pub use go::{parse_go_mod, GoResolver};
pub use php::{parse_composer_json, PhpResolver, Psr4Prefix};
pub use ts_js::{
    normalize_relative_path, parse_tsconfig, resolve_relative_import, resolve_ts_import, TsConfig,
};

use scratch::with_scratch;

/// Load resolver configuration from the project root: `tsconfig.json` /
/// `jsconfig.json`, `composer.json` (PSR-4) and `go.mod`.
pub fn load_project_resolvers(root: &Path) -> (TsConfig, PhpResolver, GoResolver) {
    let mut ts_config = TsConfig::default();
    for name in ["tsconfig.json", "jsconfig.json"] {
        if let Ok(text) = std::fs::read_to_string(root.join(name)) {
            ts_config = parse_tsconfig(&text, "");
            break;
        }
    }
    let php = match std::fs::read_to_string(root.join("composer.json")) {
        Ok(text) => parse_composer_json(&text, ""),
        Err(_) => PhpResolver::default(),
    };
    let go = match std::fs::read_to_string(root.join("go.mod")) {
        Ok(text) => GoResolver {
            module_path: parse_go_mod(&text),
        },
        Err(_) => GoResolver::default(),
    };
    (ts_config, php, go)
}

const TS_LANGUAGES: &[&str] = &[
    "typescript",
    "javascript",
    "tsx",
    "jsx",
    "ts",
    "js",
    "mts",
    "cts",
    "mjs",
    "cjs",
    "vue",
    "svelte",
    "astro",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResolverKind {
    TsJs,
    Php,
    Python,
    Go,
    Fallback,
}

/// Classify a language name or file extension case-insensitively without
/// allocating a lowercased copy per import.
fn classify_language(raw: &str) -> ResolverKind {
    if TS_LANGUAGES
        .iter()
        .any(|name| raw.eq_ignore_ascii_case(name))
    {
        ResolverKind::TsJs
    } else if raw.eq_ignore_ascii_case("php") || raw.eq_ignore_ascii_case("phtml") {
        ResolverKind::Php
    } else if raw.eq_ignore_ascii_case("python") || raw.eq_ignore_ascii_case("py") {
        ResolverKind::Python
    } else if raw.eq_ignore_ascii_case("go") {
        ResolverKind::Go
    } else {
        ResolverKind::Fallback
    }
}

fn resolver_kind(language: Option<&str>, from_path: &str) -> ResolverKind {
    match language {
        Some(raw) => classify_language(raw),
        None => {
            let extension = from_path.rsplit('.').next().unwrap_or("");
            classify_language(extension)
        }
    }
}

/// Resolve an import specifier for a file based on its extension.
///
/// Path-existence probe used by the import resolvers.
///
/// Production resolution passes the indexed file set (`HashSet<String>`);
/// scoped lookups first run the resolver against a [`CandidateRecorder`] to
/// discover the exact candidate paths it would probe, load only those that
/// exist, and then resolve against that scoped set.
pub trait FileLookup {
    fn contains(&self, path: &str) -> bool;
}

impl FileLookup for HashSet<String> {
    fn contains(&self, path: &str) -> bool {
        HashSet::contains(self, path)
    }
}

/// Always-false probe that records every candidate path a resolver tests.
/// Running a resolver against it explores the complete candidate universe.
#[derive(Default)]
struct CandidateRecorder {
    paths: RefCell<HashSet<String>>,
}

impl CandidateRecorder {
    fn into_paths(self) -> HashSet<String> {
        self.paths.into_inner()
    }
}

impl FileLookup for CandidateRecorder {
    fn contains(&self, path: &str) -> bool {
        self.paths.borrow_mut().insert(path.to_string());
        false
    }
}

/// Collect the path candidates (and Go package directory) an import lookup
/// needs, without materializing the full indexed file set.
///
/// Path-based resolvers run unchanged against a recording probe, so scoped
/// lookups can never drift from the candidate order used at resolution time.
/// Go resolution picks a file from a package directory, so it yields the
/// normalized directory instead of concrete paths.
#[allow(clippy::too_many_arguments)]
pub fn collect_import_lookup(
    from_path: &str,
    language: Option<&str>,
    specifier: &str,
    ts_config: &TsConfig,
    php: &PhpResolver,
    go: &GoResolver,
    paths: &mut HashSet<String>,
    go_dirs: &mut HashSet<String>,
) {
    let kind = resolver_kind(language, from_path);
    if kind == ResolverKind::Go {
        if let Some(dir) = go.import_dir(specifier) {
            go_dirs.insert(dir);
        }
        return;
    }
    let recorder = CandidateRecorder::default();
    with_scratch(|scratch| match kind {
        ResolverKind::TsJs => {
            let _ =
                ts_js::resolve_ts_import_with(from_path, specifier, &recorder, ts_config, scratch);
        }
        ResolverKind::Php => {
            let _ = php.resolve_import_with(specifier, &recorder, scratch);
        }
        ResolverKind::Python => {
            let _ = python::resolve_python_import_with(from_path, specifier, &recorder, scratch);
        }
        ResolverKind::Fallback => {
            if specifier.starts_with('.') {
                let _ =
                    ts_js::resolve_relative_import_with(from_path, specifier, &recorder, scratch);
            }
        }
        ResolverKind::Go => unreachable!("handled above"),
    });
    paths.extend(recorder.into_paths());
}

/// Dispatch used by the pipeline so resolvers compose independently of the
/// `Language` enum (Python/Go resolvers become active as soon as WP-B
/// language plugins supply imports for their files).
pub fn resolve_import(
    from_path: &str,
    language: Option<&str>,
    specifier: &str,
    files: &HashSet<String>,
    ts_config: &TsConfig,
    php: &PhpResolver,
    go: &GoResolver,
) -> Option<String> {
    let kind = resolver_kind(language, from_path);
    with_scratch(|scratch| match kind {
        ResolverKind::TsJs => {
            ts_js::resolve_ts_import_with(from_path, specifier, files, ts_config, scratch)
        }
        ResolverKind::Php => php.resolve_import_with(specifier, files, scratch),
        ResolverKind::Python => {
            python::resolve_python_import_with(from_path, specifier, files, scratch)
        }
        ResolverKind::Go => go.resolve_import_with(specifier, files, scratch),
        // Languages without a dedicated resolver (e.g. Ruby `require_relative`)
        // keep the base pipeline behavior for dot-relative specifiers.
        ResolverKind::Fallback => {
            if specifier.starts_with('.') {
                ts_js::resolve_relative_import_with(from_path, specifier, files, scratch)
            } else {
                None
            }
        }
    })
}

/// Per-run reusable resolver context: borrows one indexed file set and the
/// loaded resolver configuration for the duration of an indexing pass.
///
/// The context is immutable after construction, `Send + Sync`, and builds
/// lazy indexes (currently the Go package directory map) at most once per
/// context. Dropping the context releases those indexes, so no cache state is
/// shared across projects or survives beyond the run that created it.
pub struct ResolverContext<'a> {
    files: &'a HashSet<String>,
    ts_config: &'a TsConfig,
    php: &'a PhpResolver,
    go: &'a GoResolver,
    go_packages: OnceLock<go::GoFileIndex>,
}

impl<'a> ResolverContext<'a> {
    pub fn new(
        files: &'a HashSet<String>,
        ts_config: &'a TsConfig,
        php: &'a PhpResolver,
        go: &'a GoResolver,
    ) -> Self {
        Self {
            files,
            ts_config,
            php,
            go,
            go_packages: OnceLock::new(),
        }
    }

    /// Resolve an import specifier using the indexed file set.
    pub fn resolve_import(
        &self,
        from_path: &str,
        language: Option<&str>,
        specifier: &str,
    ) -> Option<String> {
        let kind = resolver_kind(language, from_path);
        with_scratch(|scratch| match kind {
            ResolverKind::TsJs => ts_js::resolve_ts_import_with(
                from_path,
                specifier,
                self.files,
                self.ts_config,
                scratch,
            ),
            ResolverKind::Php => self.php.resolve_import_with(specifier, self.files, scratch),
            ResolverKind::Python => {
                python::resolve_python_import_with(from_path, specifier, self.files, scratch)
            }
            ResolverKind::Go => {
                let index = self
                    .go_packages
                    .get_or_init(|| go::GoFileIndex::build(self.files));
                self.go.resolve_import_indexed(specifier, index, scratch)
            }
            ResolverKind::Fallback => {
                if specifier.starts_with('.') {
                    ts_js::resolve_relative_import_with(from_path, specifier, self.files, scratch)
                } else {
                    None
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn files(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    #[test]
    fn dispatch_routes_by_language_and_extension() {
        let set = files(&["web/src/app.ts", "web/src/util.ts", "app/Models/User.php"]);
        let ts = TsConfig {
            base_url: Some("web/src".into()),
            paths: vec![("@/*".into(), vec!["web/src/*".into()])],
        };
        let php = PhpResolver {
            psr4: vec![Psr4Prefix {
                prefix: "App\\".into(),
                dirs: vec!["app".into()],
            }],
            classmap: Default::default(),
        };
        let go = GoResolver::default();
        assert_eq!(
            resolve_import(
                "web/src/app.ts",
                Some("typescript"),
                "@/util",
                &set,
                &ts,
                &php,
                &go
            )
            .as_deref(),
            Some("web/src/util.ts")
        );
        assert_eq!(
            resolve_import(
                "app/Models/User.php",
                Some("php"),
                "App\\Support\\helpers",
                &set,
                &ts,
                &php,
                &go
            ),
            None
        );
    }

    #[test]
    fn vite_framework_scripts_use_ts_alias_resolution() {
        let set = files(&[
            "web/src/App.vue",
            "web/src/Page.svelte",
            "web/src/Layout.astro",
            "web/src/composables/useUser.ts",
        ]);
        let ts = TsConfig {
            base_url: Some("web/src".into()),
            paths: vec![("@/*".into(), vec!["web/src/*".into()])],
        };
        let php = PhpResolver::default();
        let go = GoResolver::default();
        for (path, lang) in [
            ("web/src/App.vue", "vue"),
            ("web/src/Page.svelte", "svelte"),
            ("web/src/Layout.astro", "astro"),
        ] {
            assert_eq!(
                resolve_import(
                    path,
                    Some(lang),
                    "@/composables/useUser",
                    &set,
                    &ts,
                    &php,
                    &go
                )
                .as_deref(),
                Some("web/src/composables/useUser.ts"),
                "{lang} script alias should resolve"
            );
        }
    }

    #[test]
    fn default_arm_resolves_dot_relative_imports_for_other_languages() {
        let set = files(&["app/main.rb", "lib/foo.rb"]);
        let ts = TsConfig::default();
        let php = PhpResolver::default();
        let go = GoResolver::default();
        assert_eq!(
            resolve_import(
                "app/main.rb",
                Some("ruby"),
                "../lib/foo.rb",
                &set,
                &ts,
                &php,
                &go
            )
            .as_deref(),
            Some("lib/foo.rb")
        );
        assert_eq!(
            resolve_import(
                "app/main.rb",
                Some("ruby"),
                "some_gem",
                &set,
                &ts,
                &php,
                &go
            ),
            None
        );
    }

    #[test]
    fn language_dispatch_is_case_insensitive_without_lowercase_buffers() {
        let set = files(&[
            "web/src/util.ts",
            "app/Models/User.php",
            "app/views.py",
            "internal/handler/users.go",
        ]);
        let ts = TsConfig {
            base_url: Some("web/src".into()),
            paths: vec![("@/*".into(), vec!["web/src/*".into()])],
        };
        let php = PhpResolver {
            psr4: vec![Psr4Prefix {
                prefix: "App\\".into(),
                dirs: vec!["app".into()],
            }],
            classmap: Default::default(),
        };
        let go = GoResolver {
            module_path: Some("example.com/app".into()),
        };
        for language in ["TypeScript", "TYPeScript", "TYPESCRIPT"] {
            assert_eq!(
                resolve_import(
                    "web/src/main.ts",
                    Some(language),
                    "@/util",
                    &set,
                    &ts,
                    &php,
                    &go
                )
                .as_deref(),
                Some("web/src/util.ts")
            );
        }
        assert_eq!(
            resolve_import(
                "app/Models/User.php",
                Some("PHP"),
                "App\\Models\\User",
                &set,
                &ts,
                &php,
                &go
            )
            .as_deref(),
            Some("app/Models/User.php")
        );
        assert_eq!(
            resolve_import(
                "app/views.py",
                Some("PY"),
                "app.views",
                &set,
                &ts,
                &php,
                &go
            )
            .as_deref(),
            Some("app/views.py")
        );
        assert_eq!(
            resolve_import(
                "cmd/main.go",
                Some("GO"),
                "example.com/app/internal/handler",
                &set,
                &ts,
                &php,
                &go
            )
            .as_deref(),
            Some("internal/handler/users.go")
        );
        // Extension fallback (language == None) uses the same case-insensitive
        // classification.
        assert_eq!(
            resolve_import("web/src/main.TS", None, "@/util", &set, &ts, &php, &go).as_deref(),
            Some("web/src/util.ts")
        );
    }

    #[test]
    fn resolver_context_matches_free_function_across_languages() {
        let set = files(&[
            "web/src/util.ts",
            "web/src/util.spec.ts",
            "app/Models/User.php",
            "app/views.py",
            "internal/handler/users.go",
        ]);
        let ts = TsConfig {
            base_url: Some("web/src".into()),
            paths: vec![("@/*".into(), vec!["web/src/*".into()])],
        };
        let php = PhpResolver {
            psr4: vec![Psr4Prefix {
                prefix: "App\\".into(),
                dirs: vec!["app".into()],
            }],
            classmap: Default::default(),
        };
        let go = GoResolver {
            module_path: Some("example.com/app".into()),
        };
        let context = ResolverContext::new(&set, &ts, &php, &go);
        let cases = [
            (
                "web/src/main.ts",
                Some("typescript"),
                "@/util",
                Some("web/src/util.ts"),
            ),
            (
                "app/Models/User.php",
                Some("php"),
                "App\\Models\\User",
                Some("app/Models/User.php"),
            ),
            (
                "app/views.py",
                Some("python"),
                "app.views",
                Some("app/views.py"),
            ),
            (
                "cmd/main.go",
                Some("go"),
                "example.com/app/internal/handler",
                Some("internal/handler/users.go"),
            ),
            (
                "app/main.rb",
                Some("ruby"),
                "../app/views.py",
                Some("app/views.py"),
            ),
            ("web/src/main.ts", Some("typescript"), "react", None),
        ];
        for (from_path, language, specifier, expected) in cases {
            assert_eq!(
                context
                    .resolve_import(from_path, language, specifier)
                    .as_deref(),
                expected,
                "context result for {from_path} -> {specifier}"
            );
            assert_eq!(
                resolve_import(from_path, language, specifier, &set, &ts, &php, &go).as_deref(),
                expected,
                "free result for {from_path} -> {specifier}"
            );
        }
    }

    #[test]
    fn context_caches_are_isolated_per_run_and_rebuilt_for_new_file_sets() {
        let ts = TsConfig::default();
        let php = PhpResolver::default();
        let go = GoResolver {
            module_path: Some("example.com/cache".into()),
        };
        // Alternate two file sets that answer the same Go import differently.
        // Repeated create/drop cycles also exercise allocation reuse: a stale
        // pointer- or thread-keyed cache would leak the wrong answer.
        for iteration in 0..64 {
            let (set, expected_go, expected_ts) = if iteration % 2 == 0 {
                (
                    files(&["pkg/x/a.go", "pkg/x/a_test.go", "src/a.ts"]),
                    Some("pkg/x/a.go"),
                    Some("src/a.ts"),
                )
            } else {
                (
                    files(&["pkg/x/b.go", "pkg/x/z_test.go", "src/b.ts"]),
                    Some("pkg/x/b.go"),
                    None,
                )
            };
            let context = ResolverContext::new(&set, &ts, &php, &go);
            assert_eq!(
                context
                    .resolve_import("cmd/main.go", Some("go"), "example.com/cache/pkg/x")
                    .as_deref(),
                expected_go,
                "go cache isolation at iteration {iteration}"
            );
            assert_eq!(
                context
                    .resolve_import("src/main.ts", Some("typescript"), "./a")
                    .as_deref(),
                expected_ts,
                "file-set isolation at iteration {iteration}"
            );
        }
        // Updating a file set only affects a new context (contexts borrow an
        // immutable set); the old context keeps the snapshot it was built on.
        let set_old = files(&["pkg/x/b.go"]);
        let context_old = ResolverContext::new(&set_old, &ts, &php, &go);
        let set_new = files(&["pkg/x/a.go"]);
        let context_new = ResolverContext::new(&set_new, &ts, &php, &go);
        assert_eq!(
            context_old
                .resolve_import("cmd/main.go", Some("go"), "example.com/cache/pkg/x")
                .as_deref(),
            Some("pkg/x/b.go")
        );
        assert_eq!(
            context_new
                .resolve_import("cmd/main.go", Some("go"), "example.com/cache/pkg/x")
                .as_deref(),
            Some("pkg/x/a.go")
        );
    }

    #[test]
    fn resolver_context_parallel_batches_match_sequential() {
        use rayon::prelude::*;

        let set = files(&[
            "web/src/util.ts",
            "web/src/spec.test.ts",
            "app/Models/User.php",
            "app/views.py",
            "internal/handler/users.go",
        ]);
        let ts = TsConfig {
            base_url: Some("web/src".into()),
            paths: vec![("@/*".into(), vec!["web/src/*".into()])],
        };
        let php = PhpResolver {
            psr4: vec![Psr4Prefix {
                prefix: "App\\".into(),
                dirs: vec!["app".into()],
            }],
            classmap: Default::default(),
        };
        let go = GoResolver {
            module_path: Some("example.com/app".into()),
        };
        let context = ResolverContext::new(&set, &ts, &php, &go);
        let cases = [
            ("web/src/main.ts", Some("typescript"), "@/util"),
            ("web/src/main.ts", Some("typescript"), "./util"),
            ("app/Models/User.php", Some("php"), "App\\Models\\User"),
            ("app/views.py", Some("python"), "app.views"),
            (
                "cmd/main.go",
                Some("go"),
                "example.com/app/internal/handler",
            ),
            ("web/src/main.ts", Some("typescript"), "react"),
        ];
        let queries: Vec<_> = (0..64).flat_map(|_| cases.iter().copied()).collect();
        let sequential: Vec<Option<String>> = queries
            .iter()
            .map(|(from, language, specifier)| context.resolve_import(from, *language, specifier))
            .collect();
        let parallel: Vec<Option<String>> = queries
            .par_iter()
            .map(|(from, language, specifier)| context.resolve_import(from, *language, specifier))
            .collect();
        assert_eq!(parallel, sequential);
    }

    #[test]
    fn resolver_context_is_send_sync_and_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ResolverContext<'static>>();

        let set = files(&[
            "web/src/util.ts",
            "app/views.py",
            "internal/handler/users.go",
            "pkg/x/a_test.go",
        ]);
        let ts = TsConfig {
            base_url: Some("web/src".into()),
            paths: vec![("@/*".into(), vec!["web/src/*".into()])],
        };
        let php = PhpResolver::default();
        let go = GoResolver {
            module_path: Some("example.com/app".into()),
        };
        let context = ResolverContext::new(&set, &ts, &php, &go);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..64 {
                        assert_eq!(
                            context
                                .resolve_import("web/src/main.ts", Some("typescript"), "@/util")
                                .as_deref(),
                            Some("web/src/util.ts")
                        );
                        assert_eq!(
                            context
                                .resolve_import("app/urls.py", Some("python"), "app.views")
                                .as_deref(),
                            Some("app/views.py")
                        );
                        assert_eq!(
                            context
                                .resolve_import(
                                    "cmd/main.go",
                                    Some("go"),
                                    "example.com/app/internal/handler"
                                )
                                .as_deref(),
                            Some("internal/handler/users.go")
                        );
                    }
                });
            }
        });
    }
}
