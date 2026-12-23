// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Lightweight project manifest scan used by `get_project_map` and
//! `get_minimal_context`. Mirrors the relevant parts of TS
//! `src/indexer/project-context.ts` (dependency versions, ecosystems) and the
//! framework detection signals from `src/indexer/plugins/integration/framework`.

#![allow(clippy::regex_creation_in_loops)]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "vendor",
    ".git",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".output",
    "target",
    "bin",
    "obj",
    "coverage",
    ".turbo",
    ".cache",
    ".pytest_cache",
    "__pycache__",
    ".venv",
    "venv",
    ".idea",
    ".vscode",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Dependency {
    pub name: String,
    pub version: Option<String>,
    pub dev: bool,
    pub ecosystem: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DetectedVersion {
    pub runtime: String,
    pub version: String,
    pub source: String,
}

#[derive(Debug, Default)]
pub struct ProjectInfo {
    pub package_name: Option<String>,
    pub dependencies: Vec<Dependency>,
    pub detected_versions: Vec<DetectedVersion>,
    pub frameworks: Vec<String>,
}

impl ProjectInfo {
    fn add_dependency(&mut self, dep: Dependency) {
        if dep.name.is_empty() {
            return;
        }
        if !self
            .dependencies
            .iter()
            .any(|d| d.name == dep.name && d.dev == dep.dev && d.version == dep.version)
        {
            self.dependencies.push(dep);
        }
    }

    fn add_version(&mut self, runtime: &str, version: &str, source: String) {
        if version.is_empty() {
            return;
        }
        if !self
            .detected_versions
            .iter()
            .any(|v| v.runtime == runtime && v.version == version && v.source == source)
        {
            self.detected_versions.push(DetectedVersion {
                runtime: runtime.to_string(),
                version: version.to_string(),
                source,
            });
        }
    }
}

fn scan_dirs(root: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    let Ok(entries) = fs::read_dir(root) else {
        return dirs;
    };
    let mut top: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    top.sort();
    for path in top {
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        if !path.is_dir() || path.is_symlink() {
            continue;
        }
        dirs.push(path.clone());
        if let Ok(children) = fs::read_dir(&path) {
            let mut kids: Vec<PathBuf> = children.flatten().map(|c| c.path()).collect();
            kids.sort();
            for cpath in kids {
                let cname = cpath
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if cname.starts_with('.') || SKIP_DIRS.contains(&cname.as_str()) {
                    continue;
                }
                if cpath.is_dir() && !cpath.is_symlink() {
                    dirs.push(cpath);
                }
            }
        }
    }
    dirs
}

fn read_opt(dir: &Path, file: &str) -> Option<String> {
    let path = dir.join(file);
    if !path.is_file() {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// Build project info by scanning root + depth-2 child directories.
pub fn build_project_info(root: &Path) -> ProjectInfo {
    let mut info = ProjectInfo::default();
    let mut flags: HashSet<&'static str> = HashSet::new();
    let root = trace_core::normalize_abs(root);

    for dir in scan_dirs(&root) {
        let is_root = dir == root;
        let rel_dir = crate::tools::family_core::helpers::relative_path(&root, &dir);
        let rel = |file: &str| -> String {
            if rel_dir.is_empty() {
                file.to_string()
            } else {
                format!("{rel_dir}/{file}")
            }
        };

        // package.json
        if let Some(raw) = read_opt(&dir, "package.json") {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                flags.insert("npm");
                if is_root {
                    if let Some(name) = parsed.get("name").and_then(Value::as_str) {
                        if !name.trim().is_empty() {
                            info.package_name = Some(name.trim().to_string());
                        }
                    }
                }
                if let Some(engines) = parsed.get("engines").and_then(Value::as_object) {
                    for (key, runtime) in [("node", "node"), ("npm", "npm")] {
                        if let Some(v) = engines.get(key).and_then(Value::as_str) {
                            info.add_version(
                                runtime,
                                v,
                                format!("{}#engines.{key}", rel("package.json")),
                            );
                        }
                    }
                }
                for (section, dev) in [
                    ("dependencies", false),
                    ("devDependencies", true),
                    ("peerDependencies", false),
                ] {
                    if let Some(deps) = parsed.get(section).and_then(Value::as_object) {
                        for (name, ver) in deps {
                            info.add_dependency(Dependency {
                                name: name.clone(),
                                version: ver.as_str().map(String::from),
                                dev,
                                ecosystem: "npm".into(),
                            });
                        }
                    }
                }
            }
        }

        // .nvmrc / .node-version
        for file in [".nvmrc", ".node-version"] {
            if let Some(content) = read_opt(&dir, file) {
                let ver = content.trim().trim_start_matches(['v', 'V']).to_string();
                if !ver.is_empty() {
                    info.add_version("node", &ver, rel(file));
                    break;
                }
            }
        }

        // composer.json
        if let Some(raw) = read_opt(&dir, "composer.json") {
            if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
                flags.insert("composer");
                for (section, dev) in [("require", false), ("require-dev", true)] {
                    if let Some(deps) = parsed.get(section).and_then(Value::as_object) {
                        for (name, ver) in deps {
                            if name == "php" {
                                if let Some(v) = ver.as_str() {
                                    info.add_version(
                                        "php",
                                        v,
                                        format!("{}#require.php", rel("composer.json")),
                                    );
                                }
                                continue;
                            }
                            info.add_dependency(Dependency {
                                name: name.clone(),
                                version: ver.as_str().map(String::from),
                                dev,
                                ecosystem: "composer".into(),
                            });
                        }
                    }
                }
            }
        }

        // pyproject.toml
        if let Some(raw) = read_opt(&dir, "pyproject.toml") {
            flags.insert("pypi");
            let block_re =
                Regex::new(r"(?s)\[(?:project|tool\.poetry)\.?dependencies\]([^\[]*)").unwrap();
            let line_re = Regex::new(r#"(?m)^\s*([a-zA-Z0-9_-]+)\s*=\s*["']?([^"'\n]*)"#).unwrap();
            for cap in block_re.captures_iter(&raw) {
                for lc in line_re.captures_iter(&cap[1]) {
                    let name = lc[1].to_ascii_lowercase();
                    if name == "python" {
                        continue;
                    }
                    info.add_dependency(Dependency {
                        name,
                        version: Some(lc[2].trim().to_string()).filter(|s| !s.is_empty()),
                        dev: false,
                        ecosystem: "pypi".into(),
                    });
                }
            }
            let inline_re = Regex::new(r#"dependencies\s*=\s*\[([^\]]*)\]"#).unwrap();
            let item_re = Regex::new(r#"["']([a-zA-Z0-9_-]+)([^"']*)["']"#).unwrap();
            if let Some(cap) = inline_re.captures(&raw) {
                for ic in item_re.captures_iter(&cap[1]) {
                    info.add_dependency(Dependency {
                        name: ic[1].to_ascii_lowercase(),
                        version: Some(ic[2].trim().to_string()).filter(|s| !s.is_empty()),
                        dev: false,
                        ecosystem: "pypi".into(),
                    });
                }
            }
            if let Some(cap) = Regex::new(r#"requires-python\s*=\s*["']([^"']+)["']"#)
                .unwrap()
                .captures(&raw)
            {
                info.add_version(
                    "python",
                    &cap[1],
                    format!("{}#requires-python", rel("pyproject.toml")),
                );
            }
        }

        if let Some(content) = read_opt(&dir, ".python-version") {
            let v = content.trim();
            if !v.is_empty() {
                info.add_version("python", v, rel(".python-version"));
            }
        }

        // requirements.txt
        if let Some(raw) = read_opt(&dir, "requirements.txt") {
            flags.insert("pypi");
            let re = Regex::new(r"^([a-zA-Z0-9_.-]+)\s*(.*)").unwrap();
            for line in raw.lines() {
                let cleaned = line.split('#').next().unwrap_or("").trim();
                if cleaned.is_empty() || cleaned.starts_with('-') {
                    continue;
                }
                let head = cleaned
                    .split(['>', '=', '<', '!', '[', ';'])
                    .next()
                    .unwrap_or("")
                    .trim();
                if head.is_empty() {
                    continue;
                }
                let version = if cleaned.len() > head.len() {
                    let rest = cleaned[head.len()..]
                        .trim()
                        .trim_start_matches(['>', '<', '=', '!', '~'])
                        .trim();
                    (!rest.is_empty()).then(|| rest.to_string())
                } else {
                    None
                };
                let _ = re; // regex kept for parity of leading token shape
                info.add_dependency(Dependency {
                    name: head.to_ascii_lowercase(),
                    version,
                    dev: false,
                    ecosystem: "pypi".into(),
                });
            }
        }

        // go.mod
        if let Some(raw) = read_opt(&dir, "go.mod") {
            flags.insert("go");
            if let Some(cap) = Regex::new(r"(?m)^go\s+([\d.]+)").unwrap().captures(&raw) {
                info.add_version("go", &cap[1], rel("go.mod"));
            }
            let req_re = Regex::new(r"require\s*\(([\s\S]*?)\)").unwrap();
            let dep_re = Regex::new(r"^\s*([^\s/]+(?:/[^\s/]+)*)\s+(v[\d.]+\S*)").unwrap();
            if let Some(block) = req_re.captures(&raw) {
                for line in block[1].lines() {
                    if let Some(c) = dep_re.captures(line) {
                        info.add_dependency(Dependency {
                            name: c[1].to_string(),
                            version: Some(c[2].to_string()),
                            dev: false,
                            ecosystem: "go".into(),
                        });
                    }
                }
            }
            if let Ok(single) = Regex::new(r"(?m)^require\s+([^\s(]+)\s+(v[\d.]+\S*)") {
                for c in single.captures_iter(&raw) {
                    info.add_dependency(Dependency {
                        name: c[1].to_string(),
                        version: Some(c[2].to_string()),
                        dev: false,
                        ecosystem: "go".into(),
                    });
                }
            }
        }

        // Cargo.toml
        if let Some(raw) = read_opt(&dir, "Cargo.toml") {
            flags.insert("cargo");
            let section_re = Regex::new(r"(?s)\[(dev-)?dependencies\]([^\[]*)").unwrap();
            let dep_re = Regex::new(
                r#"(?m)^\s*([a-zA-Z0-9_-]+)\s*=\s*(?:"([^"]+)"|.*version\s*=\s*"([^"]+)")"#,
            )
            .unwrap();
            for cap in section_re.captures_iter(&raw) {
                let dev = cap.get(1).is_some();
                for dc in dep_re.captures_iter(&cap[2]) {
                    let version = dc
                        .get(2)
                        .or_else(|| dc.get(3))
                        .map(|m| m.as_str().to_string());
                    info.add_dependency(Dependency {
                        name: dc[1].to_string(),
                        version,
                        dev,
                        ecosystem: "cargo".into(),
                    });
                }
            }
            if let Some(c) = Regex::new(r#"edition\s*=\s*"(\d{4})""#)
                .unwrap()
                .captures(&raw)
            {
                info.add_version(
                    "rust",
                    &format!("edition-{}", &c[1]),
                    format!("{}#edition", rel("Cargo.toml")),
                );
            }
            if let Some(c) = Regex::new(r#"rust-version\s*=\s*"([^"]+)""#)
                .unwrap()
                .captures(&raw)
            {
                info.add_version("rust", &c[1], format!("{}#rust-version", rel("Cargo.toml")));
            }
        }

        // Gemfile
        if let Some(raw) = read_opt(&dir, "Gemfile") {
            flags.insert("rubygems");
            let re = Regex::new(r#"(?m)^\s*gem\s+['"]([^'"]+)['"]\s*(?:,\s*['"]([^'"]*)['"]\s*)?"#)
                .unwrap();
            for c in re.captures_iter(&raw) {
                info.add_dependency(Dependency {
                    name: c[1].to_string(),
                    version: c
                        .get(2)
                        .map(|m| m.as_str().to_string())
                        .filter(|s| !s.is_empty()),
                    dev: false,
                    ecosystem: "rubygems".into(),
                });
            }
        }

        if let Some(content) = read_opt(&dir, ".ruby-version") {
            let v = content.trim().trim_start_matches("ruby-");
            if !v.is_empty() {
                info.add_version("ruby", v, rel(".ruby-version"));
            }
        }

        // pom.xml
        if let Some(raw) = read_opt(&dir, "pom.xml") {
            flags.insert("maven");
            let re = Regex::new(
                r"(?s)<dependency>\s*<groupId>([^<]+)</groupId>\s*<artifactId>([^<]+)</artifactId>(?:\s*<version>([^<]+)</version>)?",
            )
            .unwrap();
            for c in re.captures_iter(&raw) {
                info.add_dependency(Dependency {
                    name: format!("{}:{}", &c[1], &c[2]),
                    version: c.get(3).map(|m| m.as_str().to_string()),
                    dev: false,
                    ecosystem: "maven".into(),
                });
            }
            for pattern in [
                r"<maven\.compiler\.source>([^<]+)</maven\.compiler\.source>",
                r"<java\.version>([^<]+)</java\.version>",
                r"<release>([^<]+)</release>",
            ] {
                if let Some(c) = Regex::new(pattern).unwrap().captures(&raw) {
                    info.add_version("java", &c[1], rel("pom.xml"));
                    break;
                }
            }
        }

        // build.gradle / build.gradle.kts
        if let Some(raw) =
            read_opt(&dir, "build.gradle").or_else(|| read_opt(&dir, "build.gradle.kts"))
        {
            flags.insert("maven");
            for c in Regex::new(r#"(?:implementation|api|compileOnly|runtimeOnly|testImplementation)\s*[(\"']([^)'\"]+)[)'\"]"#)
                .unwrap()
                .captures_iter(&raw)
            {
                let parts: Vec<&str> = c[1].split(':').collect();
                if parts.len() >= 2 {
                    info.add_dependency(Dependency {
                        name: format!("{}:{}", parts[0], parts[1]),
                        version: parts.get(2).map(|s| s.to_string()),
                        dev: false,
                        ecosystem: "maven".into(),
                    });
                }
            }
            for pattern in [
                r#"sourceCompatibility\s*=\s*['"]?([^'"\s\n]+)"#,
                r"JavaVersion\.VERSION_(\d+)",
            ] {
                if let Some(c) = Regex::new(pattern).unwrap().captures(&raw) {
                    info.add_version("java", &c[1], rel("build.gradle"));
                    break;
                }
            }
        }

        // .tool-versions
        if let Some(raw) = read_opt(&dir, ".tool-versions") {
            for line in raw.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    let runtime = match parts[0] {
                        "nodejs" => "node",
                        "golang" => "go",
                        other => other,
                    };
                    info.add_version(runtime, parts[1], rel(".tool-versions"));
                }
            }
        }
    }

    info.frameworks = detect_frameworks(&root, &info, &flags);
    info
}

fn deps_contain(info: &ProjectInfo, name: &str) -> bool {
    info.dependencies
        .iter()
        .any(|d| d.name.eq_ignore_ascii_case(name))
}

fn detect_frameworks(
    root: &Path,
    info: &ProjectInfo,
    flags: &HashSet<&'static str>,
) -> Vec<String> {
    let mut found: Vec<&'static str> = Vec::new();
    let mut push = |name: &'static str| {
        if !found.contains(&name) {
            found.push(name);
        }
    };

    // PHP
    if flags.contains(&"composer") {
        if deps_contain(info, "laravel/framework") {
            push("laravel");
        }
        if deps_contain(info, "symfony/framework-bundle") || deps_contain(info, "symfony/symfony") {
            push("symfony");
        }
        if deps_contain(info, "filament/filament") {
            push("filament");
        }
    }
    // Python
    if deps_contain(info, "django") || root.join("manage.py").is_file() {
        push("django");
    }
    if deps_contain(info, "flask") {
        push("flask");
    }
    if deps_contain(info, "fastapi") {
        push("fastapi");
    }
    // Ruby
    if deps_contain(info, "rails") || root.join("config/application.rb").is_file() {
        push("rails");
    }
    // Java / Kotlin
    if deps_contain(info, "org.springframework.boot:spring-boot-starter")
        || info
            .dependencies
            .iter()
            .any(|d| d.name.starts_with("org.springframework"))
    {
        push("spring");
    }
    // JS / TS
    if deps_contain(info, "@nestjs/core") {
        push("nestjs");
    }
    if deps_contain(info, "next") {
        push("nextjs");
    }
    if deps_contain(info, "nuxt") {
        push("nuxt");
    }
    if deps_contain(info, "express") {
        push("express");
    }
    if deps_contain(info, "fastify") {
        push("fastify");
    }
    if deps_contain(info, "hono") {
        push("hono");
    }
    if deps_contain(info, "react-router") || deps_contain(info, "react-router-dom") {
        push("react-router");
    }
    if deps_contain(info, "passport") {
        push("passport");
    }
    if deps_contain(info, "react") {
        push("react");
    }
    if deps_contain(info, "vue") {
        push("vue");
    }
    if deps_contain(info, "react-native") {
        push("react-native");
    }
    if deps_contain(info, "@angular/core") {
        push("angular");
    }
    if deps_contain(info, "svelte") {
        push("svelte");
    }
    if deps_contain(info, "tailwindcss") {
        push("tailwind");
    }
    if deps_contain(info, "prisma") || deps_contain(info, "@prisma/client") {
        push("prisma");
    }
    if deps_contain(info, "typeorm") {
        push("typeorm");
    }
    if deps_contain(info, "sequelize") {
        push("sequelize");
    }
    if deps_contain(info, "mongoose") {
        push("mongoose");
    }
    if deps_contain(info, "drizzle-orm") {
        push("drizzle");
    }
    if deps_contain(info, "sqlalchemy") {
        push("sqlalchemy");
    }
    if deps_contain(info, "polars") {
        push("polars");
    }
    // Go
    if deps_contain(info, "github.com/gin-gonic/gin") {
        push("gin");
    }
    if deps_contain(info, "github.com/labstack/echo/v4")
        || deps_contain(info, "github.com/labstack/echo")
    {
        push("echo");
    }
    found.into_iter().map(String::from).collect()
}
