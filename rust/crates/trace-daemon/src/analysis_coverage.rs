// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Technology coverage detector — Rust port of `src/analytics/tech-detector.ts`
//! plus the recursive project discovery from `src/project-root.ts`.
//!
//! Powers `GET /api/projects/coverage`: parses package manifests (npm,
//! Composer, pip, Go, Bundler) in the project root and recursively discovered
//! child projects, then reports plugin coverage, gaps and unknown packages.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Serialize;

use crate::analysis_packages;

/// Root markers mirroring `ROOT_MARKERS` in `src/project-root.ts`.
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoverageSummary {
    pub total_significant: usize,
    pub covered: usize,
    pub coverage_pct: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CoverageGap {
    pub name: String,
    pub version: String,
    pub category: String,
    pub priority: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnknownPackage {
    pub name: String,
    pub version: String,
    pub ecosystem: String,
    pub language_fallback: bool,
    pub needs_plugin: String,
    pub reason: String,
}

/// Route-level merged payload (deduplicated + priority-sorted).
#[derive(Debug, Clone)]
pub struct MergedCoverage {
    pub coverage: CoverageSummary,
    pub gaps: Vec<CoverageGap>,
    pub unknown: Vec<UnknownPackage>,
}

#[derive(Debug, Clone)]
struct RawDep {
    name: String,
    version: String,
    is_dev: bool,
}

#[derive(Debug, Clone)]
struct DependencyInfo {
    name: String,
    version: String,
    category: String,
    covered_by_plugin: Option<String>,
    priority: String,
    ecosystem: &'static str,
}

#[derive(Debug, Clone)]
struct CoverageReport {
    manifests_analyzed: Vec<&'static str>,
    dependencies: Vec<DependencyInfo>,
    gaps: Vec<CoverageGap>,
    unknown: Vec<UnknownPackage>,
}

fn priority_rank(p: &str) -> u8 {
    match p {
        "high" => 0,
        "medium" => 1,
        "low" => 2,
        _ => 3,
    }
}

fn need_rank(n: &str) -> u8 {
    match n {
        "likely" => 0,
        "maybe" => 1,
        "no" => 2,
        _ => 3,
    }
}

fn read_file(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn parse_package_json(path: &Path) -> Vec<RawDep> {
    let Some(content) = read_file(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    for (key, is_dev) in [("dependencies", false), ("devDependencies", true)] {
        if let Some(map) = value.get(key).and_then(|v| v.as_object()) {
            for (name, version) in map {
                let version = match version {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                deps.push(RawDep {
                    name: name.clone(),
                    version,
                    is_dev,
                });
            }
        }
    }
    deps
}

fn parse_composer_json(path: &Path) -> Vec<RawDep> {
    let Some(content) = read_file(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    for (key, is_dev) in [("require", false), ("require-dev", true)] {
        if let Some(map) = value.get(key).and_then(|v| v.as_object()) {
            for (name, version) in map {
                if !is_dev && (name == "php" || name.starts_with("ext-")) {
                    continue;
                }
                let version = match version {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                deps.push(RawDep {
                    name: name.clone(),
                    version,
                    is_dev,
                });
            }
        }
    }
    deps
}

fn parse_requirements_txt(path: &Path) -> Vec<RawDep> {
    let Some(content) = read_file(path) else {
        return Vec::new();
    };
    let re = Regex::new(r"^([a-zA-Z0-9_.-]+)\s*([><=!~]+\s*[\d.]+)?").unwrap();
    let mut deps = Vec::new();
    for line in content.split('\n') {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
            continue;
        }
        if let Some(caps) = re.captures(trimmed) {
            let name = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_lowercase();
            let version = caps
                .get(2)
                .map(|m| m.as_str().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "*".to_string());
            deps.push(RawDep {
                name,
                version,
                is_dev: false,
            });
        }
    }
    deps
}

fn parse_pyproject_toml(path: &Path) -> Vec<RawDep> {
    let Some(content) = read_file(path) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    let section_re = Regex::new(r"(?s)\[project\].*?dependencies\s*=\s*\[(.*?)\]").unwrap();
    let Some(section) = section_re.captures(&content) else {
        return deps;
    };
    let body = section.get(1).map(|m| m.as_str()).unwrap_or("");
    let item_re = Regex::new(r#""([a-zA-Z0-9_.-]+)([^"]*)?""#).unwrap();
    for caps in item_re.captures_iter(body) {
        let name = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_lowercase();
        let version = caps
            .get(2)
            .map(|m| m.as_str().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "*".to_string());
        deps.push(RawDep {
            name,
            version,
            is_dev: false,
        });
    }
    deps
}

fn parse_go_mod(path: &Path) -> Vec<RawDep> {
    let Some(content) = read_file(path) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    let block_re = Regex::new(r"(?s)require\s*\(([^)]*?)\)").unwrap();
    let line_re = Regex::new(r"^(\S+)\s+(v[\d.]+)").unwrap();
    if let Some(block) = block_re.captures(&content) {
        let body = block.get(1).map(|m| m.as_str()).unwrap_or("");
        for line in body.split('\n') {
            if let Some(caps) = line_re.captures(line.trim()) {
                deps.push(RawDep {
                    name: caps.get(1).map(|m| m.as_str()).unwrap_or("").to_string(),
                    version: caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string(),
                    is_dev: false,
                });
            }
        }
    }
    let single_re = Regex::new(r"require\s+(\S+)\s+(v[\d.]+)").unwrap();
    for caps in single_re.captures_iter(&content) {
        deps.push(RawDep {
            name: caps.get(1).map(|m| m.as_str()).unwrap_or("").to_string(),
            version: caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string(),
            is_dev: false,
        });
    }
    deps
}

fn parse_gemfile(path: &Path) -> Vec<RawDep> {
    let Some(content) = read_file(path) else {
        return Vec::new();
    };
    let re = Regex::new(r#"gem\s+['"]([^'"]+)['"]\s*(?:,\s*['"]([^'"]*)['"])?"#).unwrap();
    let mut deps = Vec::new();
    for line in content.split('\n') {
        if let Some(caps) = re.captures(line) {
            let is_dev = line.contains(":development") || line.contains(":test");
            let version = caps
                .get(2)
                .map(|m| m.as_str().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "*".to_string());
            deps.push(RawDep {
                name: caps.get(1).map(|m| m.as_str()).unwrap_or("").to_string(),
                version,
                is_dev,
            });
        }
    }
    deps
}

type ManifestParser = fn(&Path) -> Vec<RawDep>;

fn manifest_parsers() -> [(&'static str, &'static str, ManifestParser); 6] {
    [
        ("package.json", "npm", parse_package_json),
        ("composer.json", "composer", parse_composer_json),
        ("requirements.txt", "pip", parse_requirements_txt),
        ("pyproject.toml", "pip", parse_pyproject_toml),
        ("go.mod", "go", parse_go_mod),
        ("Gemfile", "gem", parse_gemfile),
    ]
}

fn assess_needs_plugin(name: &str, ecosystem: &str) -> (String, String) {
    let prefixes: &[&str] = match ecosystem {
        "npm" => &[
            "@nestjs/",
            "@angular/",
            "@vue/",
            "@nuxt/",
            "@trpc/",
            "@apollo/",
            "@prisma/",
            "@tanstack/",
            "@hono/",
        ],
        "composer" => &["laravel/", "symfony/", "livewire/", "spatie/", "filament/"],
        "pip" => &["django-", "flask-", "fastapi-", "celery-", "starlette-"],
        "go" => &[
            "github.com/gin-",
            "github.com/labstack/",
            "github.com/gofiber/",
            "gorm.io/",
        ],
        "gem" => &["rails-", "devise-", "pundit-", "sidekiq-"],
        "maven" => &["org.springframework"],
        _ => &[],
    };
    for prefix in prefixes {
        if name.starts_with(prefix) {
            let trimmed = prefix.trim_end_matches(['-', '/']);
            return (
                "likely".to_string(),
                format!("extends known framework ({trimmed})"),
            );
        }
    }
    let framework_signal = [
        Regex::new(r"^@?\w+/(?:framework|core|server|client|app)$").unwrap(),
        Regex::new(r"-(?:framework|engine|server|middleware|router|orm|queue|worker|sdk)$")
            .unwrap(),
        Regex::new(r"^(?:django|flask|fastapi|rails|spring|express|nestjs|nuxt|next)-").unwrap(),
    ];
    let lower = name.to_ascii_lowercase();
    if framework_signal.iter().any(|re| re.is_match(&lower)) {
        return (
            "maybe".to_string(),
            "name suggests framework-level semantics".to_string(),
        );
    }
    let no_plugin = [
        Regex::new(r"^@types/").unwrap(),
        Regex::new(r"^eslint").unwrap(),
        Regex::new(r"^prettier").unwrap(),
        Regex::new(r"^stylelint").unwrap(),
        Regex::new(r"-(?:types|typings|polyfill|shim|loader|preset|config)$").unwrap(),
        Regex::new(r"^babel-").unwrap(),
        Regex::new(r"^postcss-").unwrap(),
        Regex::new(r"^autoprefixer$").unwrap(),
    ];
    if no_plugin.iter().any(|re| re.is_match(&lower)) {
        return (
            "no".to_string(),
            "tooling/types — language fallback sufficient".to_string(),
        );
    }
    (
        "maybe".to_string(),
        "not in catalog — review needed".to_string(),
    )
}

fn detect_coverage(project_root: &Path) -> CoverageReport {
    let mut manifests_found = Vec::new();
    let mut all_deps: Vec<DependencyInfo> = Vec::new();

    for (file, ecosystem, parser) in manifest_parsers() {
        let file_path = project_root.join(file);
        if !file_path.exists() {
            continue;
        }
        manifests_found.push(file);
        for raw in parser(&file_path) {
            // Route calls detectCoverageRecursive with default includeDev=false.
            if raw.is_dev {
                continue;
            }
            let known = analysis_packages::lookup(&raw.name);
            all_deps.push(DependencyInfo {
                name: raw.name,
                version: raw.version,
                category: known
                    .map(|meta| meta.category)
                    .unwrap_or("utility")
                    .to_string(),
                covered_by_plugin: known.and_then(|meta| meta.plugin).map(str::to_string),
                priority: known
                    .map(|meta| meta.priority)
                    .unwrap_or("none")
                    .to_string(),
                ecosystem,
            });
        }
    }

    let significant: Vec<&DependencyInfo> = all_deps
        .iter()
        .filter(|dep| dep.priority != "none")
        .collect();
    let mut gaps: Vec<CoverageGap> = significant
        .iter()
        .filter(|dep| dep.covered_by_plugin.is_none())
        .map(|dep| CoverageGap {
            name: dep.name.clone(),
            version: dep.version.clone(),
            category: dep.category.clone(),
            priority: dep.priority.clone(),
        })
        .collect();
    gaps.sort_by_key(|gap| priority_rank(&gap.priority));

    let mut unknown: Vec<UnknownPackage> = all_deps
        .iter()
        .filter(|dep| analysis_packages::lookup(&dep.name).is_none() && dep.priority == "none")
        .map(|dep| {
            let (needs_plugin, reason) = assess_needs_plugin(&dep.name, dep.ecosystem);
            UnknownPackage {
                name: dep.name.clone(),
                version: dep.version.clone(),
                ecosystem: dep.ecosystem.to_string(),
                language_fallback: true,
                needs_plugin,
                reason,
            }
        })
        .collect();
    unknown.sort_by_key(|item| need_rank(&item.needs_plugin));

    CoverageReport {
        manifests_analyzed: manifests_found,
        dependencies: all_deps,
        gaps,
        unknown,
    }
}

fn has_root_marker(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            if ROOT_MARKERS.contains(&name) {
                return true;
            }
        }
    }
    false
}

fn walk_child_projects(
    dir: &Path,
    abs_parent: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let entries: Vec<fs::DirEntry> = entries.flatten().collect();

    if dir != abs_parent {
        if has_root_marker(dir) {
            out.push(dir.to_path_buf());
        }
        if depth >= max_depth {
            return;
        }
    }

    for entry in entries {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.')
            || SKIP_DIRS.contains(&name.as_str())
            || NON_PROJECT_DIRS.contains(&name.as_str())
        {
            continue;
        }
        walk_child_projects(&entry.path(), abs_parent, depth + 1, max_depth, out);
    }
}

fn discover_child_projects_recursive(parent: &Path, max_depth: usize) -> Vec<PathBuf> {
    if !parent.exists() {
        return Vec::new();
    }
    let mut out = Vec::new();
    walk_child_projects(parent, parent, 0, max_depth, &mut out);
    out.sort();
    out
}

/// Merge root + recursively discovered child-project coverage the same way the
/// `/api/projects/coverage` route does: dedupe gaps by package name keeping
/// the highest priority and unknown packages by name keeping the strongest
/// `needs_plugin` signal, then sort by priority.
pub fn detect_coverage_recursive(project_root: &Path) -> MergedCoverage {
    let root_report = detect_coverage(project_root);
    let child_roots = discover_child_projects_recursive(project_root, 10);
    let child_reports: Vec<CoverageReport> = child_roots
        .iter()
        .map(|child| detect_coverage(child))
        .collect();

    let mut reports: Vec<CoverageReport> = Vec::new();
    if !root_report.manifests_analyzed.is_empty() {
        reports.push(root_report);
    }
    reports.extend(child_reports);

    // Aggregate significant dependencies deduped by name across all projects.
    let mut significant_set: Vec<DependencyInfo> = Vec::new();
    let mut index_by_name: HashMap<String, usize> = HashMap::new();
    for report in &reports {
        for dep in &report.dependencies {
            if dep.priority == "none" {
                continue;
            }
            match index_by_name.get(&dep.name).copied() {
                Some(idx) => {
                    let existing = &mut significant_set[idx];
                    if existing.covered_by_plugin.is_none() && dep.covered_by_plugin.is_some() {
                        *existing = dep.clone();
                    }
                }
                None => {
                    index_by_name.insert(dep.name.clone(), significant_set.len());
                    significant_set.push(dep.clone());
                }
            }
        }
    }
    let total_significant = significant_set.len();
    let covered = significant_set
        .iter()
        .filter(|dep| dep.covered_by_plugin.is_some())
        .count();
    let coverage_pct = if total_significant > 0 {
        ((covered as f64 / total_significant as f64) * 100.0).round() as i64
    } else {
        100
    };

    // Deduplicate gaps across sub-projects by package name, keeping highest priority.
    let mut gap_order: Vec<String> = Vec::new();
    let mut gap_map: HashMap<String, CoverageGap> = HashMap::new();
    for report in &reports {
        for gap in &report.gaps {
            match gap_map.get(&gap.name) {
                Some(existing)
                    if priority_rank(&existing.priority) <= priority_rank(&gap.priority) => {}
                _ => {
                    if !gap_map.contains_key(&gap.name) {
                        gap_order.push(gap.name.clone());
                    }
                    gap_map.insert(gap.name.clone(), gap.clone());
                }
            }
        }
    }
    let mut gaps: Vec<CoverageGap> = gap_order
        .into_iter()
        .filter_map(|name| gap_map.remove(&name))
        .collect();
    gaps.sort_by_key(|gap| priority_rank(&gap.priority));

    // Deduplicate unknown packages by name, keeping strongest need signal.
    let mut unknown_order: Vec<String> = Vec::new();
    let mut unknown_map: HashMap<String, UnknownPackage> = HashMap::new();
    for report in &reports {
        for item in &report.unknown {
            match unknown_map.get(&item.name) {
                Some(existing)
                    if need_rank(&existing.needs_plugin) <= need_rank(&item.needs_plugin) => {}
                _ => {
                    if !unknown_map.contains_key(&item.name) {
                        unknown_order.push(item.name.clone());
                    }
                    unknown_map.insert(item.name.clone(), item.clone());
                }
            }
        }
    }
    let mut unknown: Vec<UnknownPackage> = unknown_order
        .into_iter()
        .filter_map(|name| unknown_map.remove(&name))
        .collect();
    unknown.sort_by_key(|item| need_rank(&item.needs_plugin));

    MergedCoverage {
        coverage: CoverageSummary {
            total_significant,
            covered,
            coverage_pct,
        },
        gaps,
        unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_nested_child_projects_skipping_artifact_dirs() {
        let tmp =
            std::env::temp_dir().join(format!("trace-coverage-discover-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("packages/front/src")).unwrap();
        fs::create_dir_all(tmp.join("packages/front")).unwrap();
        fs::create_dir_all(tmp.join("node_modules/dep")).unwrap();
        fs::write(tmp.join("package.json"), "{}").unwrap();
        fs::write(tmp.join("packages/front/package.json"), "{}").unwrap();
        fs::write(tmp.join("node_modules/dep/package.json"), "{}").unwrap();
        fs::write(tmp.join("packages/front/src/package.json"), "{}").unwrap();
        let found = discover_child_projects_recursive(&tmp, 10);
        assert_eq!(found, vec![tmp.join("packages/front")]);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn detects_gaps_and_unknown_packages_from_package_json() {
        let tmp =
            std::env::temp_dir().join(format!("trace-coverage-detect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::write(
            tmp.join("package.json"),
            r#"{
                "dependencies": {
                    "express": "^4.18.0",
                    "@radix-ui/react-dialog": "^1.0.0",
                    "some-unknown-framework": "1.0.0",
                    "@types/node": "20.0.0"
                },
                "devDependencies": {"vitest": "^1.0.0"}
            }"#,
        )
        .unwrap();
        let merged = detect_coverage_recursive(&tmp);
        // express is covered by the express plugin; the radix dialog is a
        // known package without a plugin, so it becomes a gap.
        assert_eq!(merged.coverage.total_significant, 2);
        assert_eq!(merged.coverage.covered, 1);
        assert_eq!(merged.coverage.coverage_pct, 50);
        assert!(merged
            .gaps
            .iter()
            .any(|g| g.name == "@radix-ui/react-dialog"));
        assert!(!merged.gaps.iter().any(|g| g.name == "express"));
        assert!(!merged.gaps.iter().any(|g| g.name == "vitest"));
        assert!(!merged
            .gaps
            .iter()
            .any(|g| g.name == "some-unknown-framework"));
        let unknown = merged
            .unknown
            .iter()
            .find(|u| u.name == "some-unknown-framework")
            .expect("unknown package listed");
        assert_eq!(unknown.needs_plugin, "maybe");
        let types_unknown = merged
            .unknown
            .iter()
            .find(|u| u.name == "@types/node")
            .expect("@types listed as unknown");
        assert_eq!(types_unknown.needs_plugin, "no");
        let _ = fs::remove_dir_all(&tmp);
    }
}
