// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration passes for the indexing pipeline (WP-E).
//!
//! Project-level framework detection (mirrors the TS `detect(ctx)` hooks),
//! per-file extraction dispatch into `trace-parse::integrations`, and
//! persistence/resolution helpers for routes, components, ORM models and
//! integration graph edges.

pub mod persist;
pub mod resolve;

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde_json::Value;

use trace_parse::integrations::{self, IntegrationOutput};

use crate::walk::WalkedFile;

#[cfg(test)]
thread_local! {
    pub(crate) static DETECT_FROM_PATHS_CALLS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

const LARAVEL_DEPENDENCY_HINTS: &[&str] = &[
    "laravel/framework",
    "laravel/nova",
    "filament/filament",
    "filament/support",
    "livewire/livewire",
    "spatie/laravel-data",
    "laravel/horizon",
    "laravel/cashier",
    "laravel/cashier-stripe",
    "laravel/scout",
    "laravel/socialite",
    "laravel/reverb",
    "pusher/pusher-php-server",
    "laravel/pennant",
    "spatie/laravel-medialibrary",
    "spatie/eloquent-sortable",
    "overtrue/laravel-favorite",
    "unisharp/laravel-filemanager",
];

const VUE_RUNTIME_PKGS: &[&str] = &[
    "vue",
    "nuxt",
    "nuxt3",
    "@nuxt/core",
    "vite-plugin-vue",
    "quasar",
    "@quasar/app",
    "vitepress",
    "vuepress",
    "@vuepress/core",
    "laravel-nova",
    "laravel-mix",
];

const VUE_TOOLING_PKGS: &[&str] = &["@vue/compiler-sfc", "@vue/server-renderer"];

/// Framework integrations enabled for one project (TS `detect()` parity).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectIntegrations {
    pub express: bool,
    pub laravel: bool,
    pub django: bool,
    pub flask: bool,
    pub prisma: bool,
    pub typeorm: bool,
    pub vue: bool,
    pub blade: bool,
}

impl ProjectIntegrations {
    /// Detect active integrations from project manifests and walked files.
    pub fn detect(root: &Path, walked: &[WalkedFile]) -> Self {
        Self::detect_from_paths(root, walked.iter().map(|f| f.relative_path.as_str()))
    }

    /// Like [`detect`](Self::detect), but from an iterator of repo-relative
    /// paths.
    pub(crate) fn detect_from_paths<'a>(root: &Path, paths: impl Iterator<Item = &'a str>) -> Self {
        #[cfg(test)]
        DETECT_FROM_PATHS_CALLS.with(|calls| calls.set(calls.get() + 1));
        let mut has_vue_file = false;
        let mut has_blade_file = false;
        let mut has_prisma_schema = false;
        for rel in paths {
            if rel.ends_with(".vue") {
                has_vue_file = true;
            }
            if rel.ends_with(".blade.php") {
                has_blade_file = true;
            }
            if rel == "prisma/schema.prisma" || rel == "schema.prisma" {
                has_prisma_schema = true;
            }
        }
        Self::detect_from_flags(root, has_vue_file, has_blade_file, has_prisma_schema)
    }

    /// Like [`detect_from_paths`](Self::detect_from_paths), but with the three
    /// path-dependent detection flags already established by the caller (the
    /// scoped dirty-set pipeline queries them with indexed `EXISTS` probes
    /// instead of scanning every known path).
    pub(crate) fn detect_from_flags(
        root: &Path,
        has_vue_file: bool,
        has_blade_file: bool,
        has_prisma_schema: bool,
    ) -> Self {
        let package_json = read_json(&root.join("package.json"));
        let (deps, all_deps) = package_deps(package_json.as_ref());
        let composer_json = read_json(&root.join("composer.json"));
        let composer_deps = composer_deps(composer_json.as_ref());

        let express = all_deps.contains("express");
        let typeorm = all_deps.contains("typeorm");
        let prisma = deps.contains("@prisma/client")
            || deps.contains("prisma")
            || all_deps.contains("@prisma/client")
            || all_deps.contains("prisma")
            || has_prisma_schema;

        let laravel = composer_deps
            .iter()
            .any(|d| LARAVEL_DEPENDENCY_HINTS.contains(&d.as_str()) || d.starts_with("laravel/"));

        let django = detect_django(root);
        let flask = detect_flask(root);

        let vue = VUE_RUNTIME_PKGS.iter().any(|p| deps.contains(*p))
            || (has_vue_file
                && (VUE_RUNTIME_PKGS.iter().any(|p| all_deps.contains(*p))
                    || VUE_TOOLING_PKGS.iter().any(|p| all_deps.contains(*p))));

        let blade = has_blade_file;

        Self {
            express,
            laravel,
            django,
            flask,
            prisma,
            typeorm,
            vue,
            blade,
        }
    }

    /// For files the parser registry cannot parse, return the synthetic
    /// language name used when persisting them (or `None` when no enabled
    /// integration handles the file).
    pub fn integration_only_language(&self, rel_path: &str) -> Option<&'static str> {
        if rel_path.ends_with(".py") && (self.django || self.flask) {
            return Some("python");
        }
        if rel_path.ends_with(".prisma") && self.prisma {
            return Some("prisma");
        }
        if rel_path.ends_with(".vue") && self.vue {
            return Some("vue");
        }
        None
    }

    /// Run all enabled integration extractors for one file.
    ///
    /// `language` is the canonical language name (`typescript`, `php`,
    /// `python`, `prisma`, `vue`, ...). Guards mirror the TS plugins.
    pub fn extract_file(
        &self,
        rel_path: &str,
        language: Option<&str>,
        source: &str,
    ) -> Vec<IntegrationOutput> {
        let lang_str = language.unwrap_or("");
        let is_js = is_js_language(lang_str);
        let is_php = is_php_language(lang_str);
        let is_python = is_python_language(lang_str) || rel_path.ends_with(".py");

        let mut outputs: Vec<IntegrationOutput> = Vec::new();

        if self.express && is_js && may_have_express(source) {
            let out = integrations::express::extract(source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        if self.laravel && is_php {
            let route_file = may_be_laravel_route_file(rel_path)
                && integrations::laravel::is_route_file(rel_path);
            let model_candidate = may_be_eloquent_model(source);
            if route_file || model_candidate {
                let mut out = IntegrationOutput::new("laravel");
                if route_file {
                    out.framework_role = Some("route".to_string());
                    out.routes = integrations::laravel::extract_routes(source);
                }
                if model_candidate && integrations::laravel::is_eloquent_model(source) {
                    out.framework_role = Some("model".to_string());
                    if let Some(model) = integrations::laravel::extract_eloquent(source) {
                        out.edges
                            .extend(integrations::laravel::eloquent_edges(&model));
                    }
                }
                if !out.is_empty() {
                    outputs.push(out);
                }
            }
        }

        if self.django
            && is_python
            && rel_path.ends_with("urls.py")
            && integrations::django::is_urls_file(rel_path)
        {
            let out = integrations::django::extract_urls(source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        if self.flask && rel_path.ends_with(".py") && is_python {
            let out = integrations::flask::extract(source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        if self.prisma && rel_path.ends_with(".prisma") {
            let out = integrations::prisma::extract(source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        if self.typeorm && is_js && may_have_typeorm(source) {
            let out = integrations::typeorm::extract(source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        if self.blade && integrations::blade::is_blade_file(rel_path) {
            let out = integrations::blade::extract(rel_path, source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        if self.vue && integrations::vue::is_vue_file(rel_path) {
            let out = integrations::vue::extract(rel_path, source);
            if !out.is_empty() {
                outputs.push(out);
            }
        }

        outputs
    }
}

fn is_js_language(language: &str) -> bool {
    language.eq_ignore_ascii_case("typescript")
        || language.eq_ignore_ascii_case("javascript")
        || language.eq_ignore_ascii_case("tsx")
        || language.eq_ignore_ascii_case("jsx")
}

fn is_php_language(language: &str) -> bool {
    language.eq_ignore_ascii_case("php")
}

fn is_python_language(language: &str) -> bool {
    language.eq_ignore_ascii_case("python")
}

/// Cheap necessary-condition prefilter for `express::extract`: every regex in
/// the Express extractor requires the literal `app` or `router`.
fn may_have_express(source: &str) -> bool {
    source.contains("app") || source.contains("router")
}

/// Cheap necessary-condition prefilter for `typeorm::extract`: entities must
/// carry an `@Entity` decorator.
fn may_have_typeorm(source: &str) -> bool {
    source.contains("@Entity")
}

/// Cheap path prefilter for `laravel::is_route_file`: the (start-unanchored)
/// route-file regex requires a `routes/` segment and a `.php` suffix.
fn may_be_laravel_route_file(path: &str) -> bool {
    path.contains("routes/") && path.ends_with(".php")
}

/// Cheap necessary-condition prefilter for `laravel::is_eloquent_model`: the
/// class regex requires both `extends` and `Model`.
fn may_be_eloquent_model(source: &str) -> bool {
    source.contains("extends") && source.contains("Model")
}

fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn read_json(path: &Path) -> Option<Value> {
    let text = read_text(path)?;
    serde_json::from_str(&text).ok()
}

fn dep_names(object: Option<&Value>) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some(obj) = object.and_then(|v| v.as_object()) {
        for key in obj.keys() {
            out.insert(key.clone());
        }
    }
    out
}

fn package_deps(package_json: Option<&Value>) -> (HashSet<String>, HashSet<String>) {
    let Some(pkg) = package_json else {
        return (HashSet::new(), HashSet::new());
    };
    let deps = dep_names(pkg.get("dependencies"));
    let mut all = deps.clone();
    all.extend(dep_names(pkg.get("devDependencies")));
    (deps, all)
}

fn composer_deps(composer_json: Option<&Value>) -> HashSet<String> {
    let Some(json) = composer_json else {
        return HashSet::new();
    };
    let mut deps = dep_names(json.get("require"));
    deps.extend(dep_names(json.get("require-dev")));
    deps
}

fn detect_django(root: &Path) -> bool {
    if root.join("manage.py").is_file() {
        return true;
    }
    if let Some(text) = read_text(&root.join("pyproject.toml")) {
        let lower = text.to_ascii_lowercase();
        if lower.contains("django")
            && (lower.contains("dependencies") || lower.contains("requires"))
        {
            return true;
        }
    }
    if let Some(text) = read_text(&root.join("requirements.txt")) {
        for line in text.lines() {
            let lower = line.trim().to_ascii_lowercase();
            if lower.starts_with("django")
                && lower
                    .chars()
                    .nth("django".len())
                    .map(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .unwrap_or(true)
            {
                return true;
            }
        }
    }
    if let Some(text) = read_text(&root.join("setup.py")) {
        let lower = text.to_ascii_lowercase();
        if lower.contains("'django'") || lower.contains("\"django\"") {
            return true;
        }
    }
    false
}

fn python_has_dep(root: &Path, pkg: &str) -> bool {
    let pkg = pkg.to_ascii_lowercase();
    if let Some(text) = read_text(&root.join("pyproject.toml")) {
        let lower = text.to_ascii_lowercase();
        for quote in ['\'', '"'] {
            let needle = format!("{quote}{pkg}");
            if let Some(idx) = lower.find(&needle) {
                let after = &lower[idx + needle.len()..];
                if after.is_empty()
                    || after
                        .chars()
                        .next()
                        .map(|c| "><=!~[ \t\"',".contains(c))
                        .unwrap_or(false)
                {
                    return true;
                }
            }
        }
    }
    if let Some(text) = read_text(&root.join("requirements.txt")) {
        for line in text.lines() {
            let lower = line.trim().to_ascii_lowercase();
            if lower.starts_with(&pkg)
                && lower
                    .chars()
                    .nth(pkg.len())
                    .map(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    .unwrap_or(true)
            {
                return true;
            }
        }
    }
    false
}

fn detect_flask(root: &Path) -> bool {
    python_has_dep(root, "flask")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walk::{walk_repo, WalkOptions};

    #[test]
    fn detects_integrations_from_manifests_and_report() {
        let tmp = trace_testkit::TempDir::new("integration-detect");
        trace_testkit::write_file(
            tmp.path(),
            "package.json",
            r#"{"dependencies":{"express":"^4","vue":"^3","typeorm":"^0.3"}}"#,
        );
        trace_testkit::write_file(
            tmp.path(),
            "composer.json",
            r#"{"require":{"laravel/framework":"^11.0"}}"#,
        );
        trace_testkit::write_file(tmp.path(), "manage.py", "print('hi')\n");
        trace_testkit::write_file(tmp.path(), "requirements.txt", "flask==3.0\n");
        trace_testkit::write_file(
            tmp.path(),
            "prisma/schema.prisma",
            "model A { id Int @id }\n",
        );
        trace_testkit::write_file(
            tmp.path(),
            "resources/views/home.blade.php",
            "@extends('layouts.app')\n",
        );
        trace_testkit::write_file(tmp.path(), "src/App.vue", "<template><div/></template>\n");

        let walked = walk_repo(tmp.path(), &WalkOptions::default()).unwrap();
        let plan = ProjectIntegrations::detect(tmp.path(), &walked);
        assert!(plan.express);
        assert!(plan.laravel);
        assert!(plan.django);
        assert!(plan.flask);
        assert!(plan.prisma);
        assert!(plan.typeorm);
        assert!(plan.vue);
        assert!(plan.blade);
        assert_eq!(
            plan.integration_only_language("app/views.py"),
            Some("python")
        );
        assert_eq!(
            plan.integration_only_language("prisma/schema.prisma"),
            Some("prisma")
        );
        assert_eq!(plan.integration_only_language("src/App.vue"), Some("vue"));
        assert_eq!(plan.integration_only_language("README.md"), None);
    }

    #[test]
    fn empty_project_enables_nothing() {
        let tmp = trace_testkit::TempDir::new("integration-empty");
        let walked = walk_repo(tmp.path(), &WalkOptions::default()).unwrap();
        let plan = ProjectIntegrations::detect(tmp.path(), &walked);
        assert_eq!(plan, ProjectIntegrations::default());
        assert!(plan
            .extract_file("src/app.ts", Some("typescript"), "app.get('/x', fn)")
            .is_empty());
    }

    #[test]
    fn detects_dev_dependency_integrations() {
        let tmp = trace_testkit::TempDir::new("integration-dev-deps");
        trace_testkit::write_file(
            tmp.path(),
            "package.json",
            r#"{"devDependencies":{"express":"^4","typeorm":"^0.3"}}"#,
        );
        let walked = walk_repo(tmp.path(), &WalkOptions::default()).unwrap();
        let plan = ProjectIntegrations::detect(tmp.path(), &walked);
        assert!(plan.express);
        assert!(plan.typeorm);
    }

    #[test]
    fn tsx_and_jsx_labels_run_js_integrations() {
        let plan = ProjectIntegrations {
            express: true,
            typeorm: true,
            ..ProjectIntegrations::default()
        };
        let express_path = "routes/routes.jsx";
        let express_src = "app.get('/jsx-route', handler);";
        let express_out = plan.extract_file(express_path, Some("jsx"), express_src);
        assert!(express_out.iter().any(|o| !o.routes.is_empty()));

        let tsx_path = "src/entities/User.tsx";
        let tsx_src = "@Entity('users')\nclass User {\n  @Column()\n  email: string;\n}\n";
        let tsx_out = plan.extract_file(tsx_path, Some("tsx"), tsx_src);
        assert!(tsx_out.iter().any(|o| !o.orm_models.is_empty()));
    }

    #[test]
    fn prefilters_keep_meaningful_laravel_and_express_sources() {
        let plan = ProjectIntegrations {
            express: true,
            typeorm: true,
            laravel: true,
            ..ProjectIntegrations::default()
        };

        // Express middleware-only role requires `app.use`/`router.use`.
        let middleware = plan.extract_file("src/server.ts", Some("typescript"), "app.use(logger);");
        assert!(middleware
            .iter()
            .any(|o| o.framework_role.as_deref() == Some("express_middleware")));

        // Laravel Eloquent model detection keeps working behind the
        // `extends`+`Model` prefilter.
        let model_src = "<?php\nnamespace App\\Models;\nclass User extends Model {\n  public function posts() { return $this->hasMany(Post::class); }\n}\n";
        let model = plan.extract_file("app/Models/User.php", Some("php"), model_src);
        assert!(model
            .iter()
            .any(|o| o.framework_role.as_deref() == Some("model")));

        // Laravel route files still produce routes (path contains routes/).
        let route_src = "<?php\nRoute::get('/users', [UserController::class, 'index']);\n";
        let routes = plan.extract_file("routes/web.php", Some("php"), route_src);
        assert!(routes.iter().any(|o| !o.routes.is_empty()));
        // `is_route_file` is not start-anchored, so a nested `routes/` segment
        // matched before the prefilter as well.
        let nested_routes = plan.extract_file("app/routes/api.php", Some("php"), route_src);
        assert!(nested_routes.iter().any(|o| !o.routes.is_empty()));

        // A nested file that merely starts with `routes/` is still rejected
        // by the real Laravel route-file check.
        let nested = plan.extract_file("routes/sub/web.php", Some("php"), route_src);
        assert!(nested.is_empty());
    }

    #[test]
    fn prefilters_skip_unrelated_sources_and_languages_match_case_insensitively() {
        let plan = ProjectIntegrations {
            express: true,
            typeorm: true,
            laravel: true,
            ..ProjectIntegrations::default()
        };

        // Common JS/TS source without candidates runs no integration regexes.
        let unrelated = plan.extract_file(
            "src/components/Widget.tsx",
            Some("tsx"),
            "export function Widget() { return <div>happily mapped</div>; }",
        );
        assert!(unrelated.is_empty());

        // PHP files without `extends` + `Model` do not scan as Eloquent models.
        let unrelated_php = plan.extract_file(
            "app/Services/Billing.php",
            Some("php"),
            "<?php\nclass Billing { public function total() { return 1; } }\n",
        );
        assert!(unrelated_php.is_empty());

        // Canonical labels are matched case-insensitively without allocating a
        // lowercased copy; still runs integrations.
        let upper = plan.extract_file(
            "routes/web.php",
            Some("PHP"),
            "<?php\nRoute::get('/upper', 'HomeController@index');\n",
        );
        assert!(upper.iter().any(|o| !o.routes.is_empty()));
        let mixed = plan.extract_file(
            "src/server.js",
            Some("TypeScript"),
            "router.get('/mixed', handler);",
        );
        assert!(mixed.iter().any(|o| !o.routes.is_empty()));
    }

    #[test]
    fn prefilter_predicates_match_required_literals() {
        assert!(may_have_express("app.get('/x', fn)"));
        assert!(may_have_express("const router = express.Router()"));
        assert!(!may_have_express("const x = 1;"));
        assert!(may_have_typeorm("@Entity()\nclass User {}"));
        assert!(!may_have_typeorm("@entity() class user {}"));
        assert!(may_be_laravel_route_file("routes/web.php"));
        assert!(may_be_laravel_route_file("app/routes/web.php"));
        assert!(!may_be_laravel_route_file("routes/web.js"));
        assert!(may_be_eloquent_model("class User extends Model {}"));
        assert!(!may_be_eloquent_model("class User extends Base {}"));
    }
}
