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

pub mod go;
pub mod php;
pub mod python;
pub mod ts_js;

pub use go::{parse_go_mod, GoResolver};
pub use php::{parse_composer_json, PhpResolver, Psr4Prefix};
pub use ts_js::{
    normalize_relative_path, parse_tsconfig, resolve_relative_import, resolve_ts_import, TsConfig,
};

/// Load resolver configuration from the project root: `tsconfig.json` /
/// `jsconfig.json`, `composer.json` (PSR-4) and `go.mod`.
pub fn load_project_resolvers(root: &std::path::Path) -> (TsConfig, PhpResolver, GoResolver) {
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

/// Resolve an import specifier for a file based on its extension.
///
/// Dispatch used by the pipeline so resolvers compose independently of the
/// `Language` enum (Python/Go resolvers become active as soon as WP-B
/// language plugins supply imports for their files).
pub fn resolve_import(
    from_path: &str,
    language: Option<&str>,
    specifier: &str,
    files: &std::collections::HashSet<String>,
    ts_config: &TsConfig,
    php: &PhpResolver,
    go: &GoResolver,
) -> Option<String> {
    let lang = language
        .map(|l| l.to_ascii_lowercase())
        .or_else(|| {
            from_path
                .rsplit('.')
                .next()
                .map(|ext| ext.to_ascii_lowercase())
        })
        .unwrap_or_default();
    match lang.as_str() {
        "typescript" | "javascript" | "tsx" | "jsx" | "ts" | "js" | "mts" | "cts" | "mjs"
        | "cjs" | "vue" | "svelte" | "astro" => {
            resolve_ts_import(from_path, specifier, files, ts_config)
        }
        "php" | "phtml" => php.resolve_import(specifier, files),
        "python" | "py" => python::resolve_python_import(from_path, specifier, files),
        "go" => go.resolve_import(specifier, files),
        // Languages without a dedicated resolver (e.g. Ruby `require_relative`)
        // keep the base pipeline behavior for dot-relative specifiers.
        _ => {
            if specifier.starts_with('.') {
                resolve_relative_import(from_path, specifier, files)
            } else {
                None
            }
        }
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
}
