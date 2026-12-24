// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! PHP Composer / PSR-4 import resolution.
//!
//! Reads `composer.json` `autoload.psr-4` and `autoload-dev.psr-4` maps and
//! resolves `use App\Models\User;` style specifiers to repo-relative PHP files.
//! PSR-0/classmap/vendor packages are out of scope for the scaffold slice.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::scratch::{normalize_into, with_scratch, Scratch};
use super::ts_js::normalize_relative_path;
use super::FileLookup;

/// One PSR-4 namespace prefix and the directories it maps to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Psr4Prefix {
    /// Namespace prefix, normalised without a leading `\` and with a trailing
    /// `\` unless empty (e.g. `App\`, `App\Http\`, `""`).
    pub prefix: String,
    /// Repo-relative directories.
    pub dirs: Vec<String>,
}

/// Composer resolution map built from one or more `composer.json` files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhpResolver {
    pub psr4: Vec<Psr4Prefix>,
    /// Exact FQN → repo-relative file path from `autoload.classmap` files.
    pub classmap: HashMap<String, String>,
}

/// Parse a `composer.json` document. `package_dir` is the repo-relative
/// directory containing it (empty for the repo root).
pub fn parse_composer_json(json_text: &str, package_dir: &str) -> PhpResolver {
    let mut resolver = PhpResolver::default();
    let Ok(value) = serde_json::from_str::<Value>(json_text) else {
        return resolver;
    };
    for section in ["autoload", "autoload-dev"] {
        let Some(autoload) = value.get(section).and_then(|v| v.as_object()) else {
            continue;
        };
        if let Some(psr4) = autoload.get("psr-4").and_then(|v| v.as_object()) {
            for (namespace, dirs_value) in psr4 {
                let mut dirs = Vec::new();
                match dirs_value {
                    Value::String(dir) => dirs.push(dir.clone()),
                    Value::Array(items) => {
                        for item in items {
                            if let Some(dir) = item.as_str() {
                                dirs.push(dir.to_string());
                            }
                        }
                    }
                    _ => {}
                }
                let normalized_dirs: Vec<String> = dirs
                    .into_iter()
                    .map(|dir| {
                        let joined = if package_dir.trim_matches('/').is_empty() {
                            dir.clone()
                        } else if dir.trim_matches('/').is_empty() {
                            package_dir.trim_matches('/').to_string()
                        } else {
                            format!("{}/{dir}", package_dir.trim_matches('/'))
                        };
                        normalize_relative_path(&joined).unwrap_or_default()
                    })
                    .collect();
                if normalized_dirs.is_empty() {
                    continue;
                }
                let mut prefix = namespace.trim_start_matches('\\').to_string();
                if !prefix.is_empty() && !prefix.ends_with('\\') {
                    prefix.push('\\');
                }
                resolver.psr4.push(Psr4Prefix {
                    prefix,
                    dirs: normalized_dirs,
                });
            }
        }
        if let Some(classmap) = autoload.get("classmap").and_then(|v| v.as_array()) {
            for entry in classmap {
                let Some(entry) = entry.as_str() else {
                    continue;
                };
                let joined = if package_dir.trim_matches('/').is_empty() {
                    entry.to_string()
                } else {
                    format!("{}/{entry}", package_dir.trim_matches('/'))
                };
                if let Some(path) = normalize_relative_path(&joined) {
                    if path.ends_with(".php") {
                        // Class name derived from basename is a best-effort
                        // fallback for single-class classmap files.
                        if let Some(stem) =
                            path.rsplit('/').next().and_then(|f| f.strip_suffix(".php"))
                        {
                            resolver.classmap.insert(stem.to_string(), path.clone());
                        }
                    }
                }
            }
        }
    }
    // Longer (more specific) prefixes first so `App\Http\` wins over `App\`.
    resolver
        .psr4
        .sort_by_key(|a| std::cmp::Reverse(a.prefix.len()));
    resolver
}

impl PhpResolver {
    /// Merge another resolver's entries (e.g. multiple composer.json files).
    pub fn merge(&mut self, other: PhpResolver) {
        self.psr4.extend(other.psr4);
        self.psr4.sort_by_key(|a| std::cmp::Reverse(a.prefix.len()));
        self.classmap.extend(other.classmap);
    }

    /// Resolve a `use` specifier (FQN) to an indexed PHP file.
    pub fn resolve_import(&self, specifier: &str, files: &HashSet<String>) -> Option<String> {
        with_scratch(|scratch| self.resolve_import_with(specifier, files, scratch))
    }

    pub(crate) fn resolve_import_with<F: FileLookup + ?Sized>(
        &self,
        specifier: &str,
        files: &F,
        scratch: &mut Scratch,
    ) -> Option<String> {
        let fqn = specifier.trim().trim_start_matches('\\');
        if fqn.is_empty() {
            return None;
        }
        if let Some(class_path) = self.classmap.get(fqn) {
            if files.contains(class_path) {
                return Some(class_path.clone());
            }
        }
        let Scratch {
            raw, path, text, ..
        } = scratch;
        for entry in &self.psr4 {
            let Some(rest) = fqn.strip_prefix(&entry.prefix) else {
                continue;
            };
            if rest.is_empty() {
                continue;
            }
            // `rest.replace('\\', "/") + ".php"`, built once per PSR-4 prefix.
            text.clear();
            for ch in rest.chars() {
                if ch == '\\' {
                    text.push('/');
                } else {
                    text.push(ch);
                }
            }
            text.push_str(".php");
            let relative = text.as_str();
            for dir in &entry.dirs {
                raw.clear();
                raw.push_str(dir);
                if !dir.is_empty() {
                    raw.push('/');
                }
                raw.push_str(relative);
                if normalize_into(path, raw) && files.contains(path.as_str()) {
                    return Some(path.clone());
                }
            }
        }
        // Classmap entries are keyed by file basename (no PHP parsing here),
        // so namespaced FQNs fall back to their last segment after exact and
        // PSR-4 lookups miss.
        if let Some(short) = fqn.rsplit('\\').next() {
            if let Some(class_path) = self.classmap.get(short) {
                if files.contains(class_path) {
                    return Some(class_path.clone());
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> HashSet<String> {
        paths.iter().map(|p| p.to_string()).collect()
    }

    const COMPOSER: &str = r#"{
        "name": "acme/laravel-app",
        "require": { "laravel/framework": "^11.0" },
        "autoload": {
            "psr-4": {
                "App\\": "app/",
                "Database\\Factories\\": "database/factories/"
            }
        },
        "autoload-dev": {
            "psr-4": { "Tests\\": "tests/" }
        }
    }"#;

    #[test]
    fn resolves_psr4_namespace_imports() {
        let resolver = parse_composer_json(COMPOSER, "");
        assert_eq!(resolver.psr4.len(), 3);
        let set = files(&[
            "app/Models/User.php",
            "app/Http/Controllers/UserController.php",
            "app/Support/helpers.php",
            "database/factories/UserFactory.php",
            "tests/TestCase.php",
        ]);
        assert_eq!(
            resolver
                .resolve_import("App\\Models\\User", &set)
                .as_deref(),
            Some("app/Models/User.php")
        );
        assert_eq!(
            resolver
                .resolve_import("\\App\\Http\\Controllers\\UserController", &set)
                .as_deref(),
            Some("app/Http/Controllers/UserController.php")
        );
        assert_eq!(
            resolver
                .resolve_import("Database\\Factories\\UserFactory", &set)
                .as_deref(),
            Some("database/factories/UserFactory.php")
        );
        assert_eq!(
            resolver.resolve_import("Tests\\TestCase", &set).as_deref(),
            Some("tests/TestCase.php")
        );
        // Vendor / unresolved classes do not resolve.
        assert_eq!(
            resolver.resolve_import("Illuminate\\Database\\Eloquent\\Model", &set),
            None
        );
    }

    #[test]
    fn resolves_root_directory_mapping() {
        let resolver =
            parse_composer_json(r#"{"autoload":{"psr-4":{"Acme\\":"","Src\\":"src/"}}}"#, "");
        let set = files(&["Thing.php", "src/App/Thing.php"]);
        assert_eq!(
            resolver.resolve_import("Acme\\Thing", &set).as_deref(),
            Some("Thing.php")
        );
        assert_eq!(
            resolver.resolve_import("Src\\App\\Thing", &set).as_deref(),
            Some("src/App/Thing.php")
        );
    }

    #[test]
    fn resolves_package_relative_dirs() {
        let resolver = parse_composer_json(COMPOSER, "packages/blog");
        let set = files(&["packages/blog/app/Models/Post.php"]);
        assert_eq!(
            resolver
                .resolve_import("App\\Models\\Post", &set)
                .as_deref(),
            Some("packages/blog/app/Models/Post.php")
        );
    }

    #[test]
    fn falls_back_to_classmap_basename_for_namespaced_fqn() {
        let resolver = parse_composer_json(
            r#"{"autoload":{"classmap":["src/legacy/OldUser.php"]}}"#,
            "",
        );
        let set = files(&["src/legacy/OldUser.php"]);
        assert_eq!(
            resolver.resolve_import("Legacy\\OldUser", &set).as_deref(),
            Some("src/legacy/OldUser.php")
        );
        assert_eq!(resolver.resolve_import("Legacy\\Missing", &set), None);
    }

    #[test]
    fn normalizes_dot_segments_and_escapes_during_psr4_lookup() {
        let resolver = parse_composer_json(r#"{"autoload":{"psr-4":{"App\\":"app/"}}}"#, "");
        let set = files(&["Thing.php", "app/Models/User.php"]);
        assert_eq!(
            resolver.resolve_import("App\\..\\Thing", &set).as_deref(),
            Some("Thing.php")
        );
        assert_eq!(
            resolver.resolve_import("App\\Models\\..\\..\\..\\Thing", &set),
            None
        );
        assert_eq!(
            resolver
                .resolve_import("App\\Models\\User", &set)
                .as_deref(),
            Some("app/Models/User.php")
        );
    }
}
