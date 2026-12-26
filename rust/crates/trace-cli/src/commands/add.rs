// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace add [dir]` — register a project (single- or multi-root).

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use trace_core::{normalize_abs, Result, TraceError};
use trace_store::Store;

use super::config::{load_config, save_project_config};
use super::index_cmd::build_index_options;
use super::jsonc;
use super::paths::{ensure_global_dirs, Paths};
use super::project_root::{
    dangerous_root_reason, discover_child_projects, find_project_root, has_root_markers,
};
use super::registry::{
    delete_db_family, find_overlap_for_new_root, find_parent_project, get_project,
    register_project, unregister_project, update_last_indexed, RegisterOptions,
};

const BASE_EXCLUDE: &[&str] = &[
    "node_modules/**",
    ".git/**",
    "**/.env",
    "**/.env.*",
    "**/vendor/**",
    "**/dist/**",
    "**/build/**",
    "**/out/**",
    "**/storage/**",
    "**/bootstrap/cache/**",
    "**/.nuxt/**",
    "**/.output/**",
    "**/.next/**",
    "**/.venv/**",
    "**/venv/**",
    "**/__pycache__/**",
];

fn language_include(language: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match language.to_ascii_lowercase().as_str() {
        "typescript" => Some((
            &[
                "src/**/*.{ts,tsx}",
                "lib/**/*.{ts,tsx}",
                "test/**/*.{ts,tsx}",
                "tests/**/*.{ts,tsx}",
            ],
            &["dist/**", "build/**"],
        )),
        "javascript" => Some((
            &[
                "src/**/*.{js,jsx}",
                "lib/**/*.{js,jsx}",
                "test/**/*.{js,jsx}",
            ],
            &["dist/**", "build/**"],
        )),
        "php" => Some((
            &[
                "app/**/*.php",
                "src/**/*.php",
                "routes/**/*.php",
                "resources/**/*.php",
            ],
            &["vendor/**", "storage/**", "bootstrap/cache/**"],
        )),
        "python" => Some((&["**/*.py"], &["venv/**", ".venv/**", "__pycache__/**"])),
        "ruby" => Some((
            &["app/**/*.rb", "lib/**/*.rb", "test/**/*.rb", "spec/**/*.rb"],
            &["tmp/**", "log/**"],
        )),
        "go" => Some((&["**/*.go"], &[])),
        "rust" => Some((&["**/*.rs"], &["target/**"])),
        "java" => Some((
            &["src/**/*.java", "src/**/*.kt"],
            &["target/**", "build/**"],
        )),
        _ => None,
    }
}

fn framework_include(name: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match name {
        "laravel" => Some((
            &[
                "app/**/*.php",
                "routes/**/*.php",
                "database/migrations/**/*.php",
                "config/**/*.php",
            ],
            &["vendor/**", "storage/**", "bootstrap/cache/**"],
        )),
        "nextjs" => Some((
            &[
                "src/**/*.{ts,tsx,js,jsx}",
                "app/**/*.{ts,tsx,js,jsx}",
                "pages/**/*.{ts,tsx,js,jsx}",
                "components/**/*.{ts,tsx,js,jsx}",
            ],
            &[".next/**", "out/**"],
        )),
        "nuxt" => Some((
            &["app/**/*.{vue,ts}", "components/**/*.vue", "pages/**/*.vue"],
            &[".nuxt/**", ".output/**"],
        )),
        "express" | "react" | "nestjs" | "fastify" | "hono" | "trpc" | "socketio" => {
            Some((&["src/**/*.{ts,tsx,js,jsx}"], &["dist/**", "build/**"]))
        }
        "prisma" => Some((&["prisma/**/*.prisma"], &[])),
        _ => None,
    }
}

fn collect_dep_names(map: &Map<String, Value>) -> Vec<String> {
    let mut names = Vec::new();
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(Value::Object(deps)) = map.get(section) {
            for key in deps.keys() {
                names.push(key.clone());
            }
        }
    }
    names
}

fn detect_languages_and_frameworks(dir: &Path) -> (Vec<String>, Vec<String>) {
    let mut languages = Vec::new();
    let mut frameworks = Vec::new();
    let mut add_lang = |l: &str| {
        if !languages.iter().any(|x| x == l) {
            languages.push(l.to_string());
        }
    };
    let mut add_fw = |f: &str| {
        if !frameworks.iter().any(|x| x == f) {
            frameworks.push(f.to_string());
        }
    };

    let pkg_path = dir.join("package.json");
    if pkg_path.is_file() {
        add_lang("TypeScript");
        if let Ok(text) = fs::read_to_string(&pkg_path) {
            if let Ok(Value::Object(obj)) = jsonc::parse_value(&text) {
                for dep in collect_dep_names(&obj) {
                    match dep.as_str() {
                        "next" => add_fw("nextjs"),
                        "nuxt" => add_fw("nuxt"),
                        "vue" => add_fw("vue"),
                        "react" => add_fw("react"),
                        "express" => add_fw("express"),
                        "fastify" => add_fw("fastify"),
                        "hono" => add_fw("hono"),
                        "@nestjs/core" => add_fw("nestjs"),
                        "prisma" | "@prisma/client" => add_fw("prisma"),
                        "typeorm" => add_fw("typeorm"),
                        "drizzle-orm" => add_fw("drizzle"),
                        "mongoose" => add_fw("mongoose"),
                        "sequelize" => add_fw("sequelize"),
                        "graphql" => add_fw("graphql"),
                        "socket.io" => add_fw("socketio"),
                        "@trpc/server" => add_fw("trpc"),
                        _ => {}
                    }
                }
            }
        }
    }

    let composer_path = dir.join("composer.json");
    if composer_path.is_file() {
        add_lang("PHP");
        if let Ok(text) = fs::read_to_string(&composer_path) {
            if let Ok(Value::Object(obj)) = jsonc::parse_value(&text) {
                for section in ["require", "require-dev"] {
                    if let Some(Value::Object(deps)) = obj.get(section) {
                        for key in deps.keys() {
                            if key == "laravel/framework" || key.starts_with("laravel/") {
                                add_fw("laravel");
                            }
                        }
                    }
                }
            }
        }
    }

    for (file, lang) in [
        ("pyproject.toml", "Python"),
        ("requirements.txt", "Python"),
        ("setup.py", "Python"),
        ("Gemfile", "Ruby"),
        ("go.mod", "Go"),
        ("Cargo.toml", "Rust"),
        ("pom.xml", "Java"),
        ("build.gradle", "Java"),
        ("build.gradle.kts", "Java"),
    ] {
        if dir.join(file).exists() {
            add_lang(lang);
        }
    }
    if dir.join("rust/Cargo.toml").exists() {
        add_lang("Rust");
    }
    (languages, frameworks)
}

fn generated_section(
    dir: &Path,
    languages: &[String],
    frameworks: &[String],
    children: Option<Vec<String>>,
) -> Value {
    let mut include: Vec<String> = Vec::new();
    let mut exclude: Vec<String> = BASE_EXCLUDE.iter().map(|s| s.to_string()).collect();
    for fw in frameworks {
        if let Some((inc, exc)) = framework_include(fw) {
            include.extend(inc.iter().map(|s| s.to_string()));
            exclude.extend(exc.iter().map(|s| s.to_string()));
        }
    }
    if include.is_empty() {
        for lang in languages {
            if let Some((inc, exc)) = language_include(lang) {
                include.extend(inc.iter().map(|s| s.to_string()));
                exclude.extend(exc.iter().map(|s| s.to_string()));
            }
        }
    }
    include.sort();
    include.dedup();
    exclude.sort();
    exclude.dedup();
    let mut section = Map::new();
    section.insert("root".into(), Value::String(".".into()));
    if !include.is_empty() {
        section.insert(
            "include".into(),
            Value::Array(include.into_iter().map(Value::String).collect()),
        );
    }
    section.insert(
        "exclude".into(),
        Value::Array(exclude.into_iter().map(Value::String).collect()),
    );
    if let Some(children) = children {
        section.insert(
            "children".into(),
            Value::Array(children.into_iter().map(Value::String).collect()),
        );
    }
    let _ = dir;
    Value::Object(section)
}

/// Register and index a project for `init --index` without printing.
/// Returns `(entry, existed_before, indexing_report)`.
pub fn setup_project_for_init(
    paths: &Paths,
    root: &Path,
    force: bool,
) -> std::result::Result<(crate::commands::registry::RegistryEntry, bool), String> {
    let abs = normalize_abs(root);
    let abs_str = abs.to_string_lossy().into_owned();
    if let Some(reason) = dangerous_root_reason(&abs_str) {
        return Err(format!(
            "Refusing to register \"{abs_str}\" as a trace-mcp project: {reason}. Projects must point to a specific source directory, not a system or root path."
        ));
    }
    let existed = get_project(paths, &abs).is_some();
    if existed && !force {
        let entry = get_project(paths, &abs).unwrap();
        return Ok((entry, true));
    }
    ensure_global_dirs(paths).map_err(|e| e.to_string())?;
    let (languages, frameworks) = detect_languages_and_frameworks(&abs);
    let section = generated_section(&abs, &languages, &frameworks, None);
    let section_map = section.as_object().cloned().unwrap_or_default();
    save_project_config(paths, &abs.to_string_lossy(), &section_map)?;
    let db_path = paths.db_path_for(&abs);
    Store::open(&db_path).map_err(|e| e.to_string())?;
    let entry = register_project(
        paths,
        &abs,
        &RegisterOptions {
            explicit: true,
            ..Default::default()
        },
    )?;
    Ok((entry, existed))
}

pub fn run_add_indexing(paths: &Paths, root: &Path) -> Option<Value> {
    let config = load_config(paths, Some(root)).ok()?;
    let db_path = super::index_cmd::resolve_index_db(paths, root, None);
    let options = build_index_options(root, &db_path, true, &config);
    let mut report = trace_index::index_repository(&options).ok()?;
    let _ = super::index_cmd::enforce_security_max_files(&config, &db_path, &mut report);
    update_last_indexed(paths, root);
    Some(json!({
        "indexed": report.files_indexed,
        "skipped": report.files_skipped,
        "errors": report.files_failed,
        "durationMs": report.duration_ms,
        "skippedDirs": [],
    }))
}

fn short_path_str(path: &Path) -> String {
    super::paths::short_path(path)
}

#[allow(clippy::too_many_arguments)]
fn handle_multi_root(
    paths: &Paths,
    parent_dir: &Path,
    child_roots: &[PathBuf],
    force: bool,
    do_index: bool,
    json_output: bool,
) -> Result<i32> {
    let abs_parent = normalize_abs(parent_dir);
    let parent_str = abs_parent.to_string_lossy().into_owned();
    // Guard the synthesized container root before anything is persisted: a
    // dangerous parent (temp/system/state ancestor) must never get a config
    // section or registry row just because its children were discovered.
    if let Some(reason) = super::project_root::dangerous_root_reason(&parent_str) {
        return Err(TraceError::InvalidInput(format!(
            "Refusing to register \"{parent_str}\" as a multi-root project: {reason}"
        )));
    }
    let existed = get_project(paths, &abs_parent).is_some();
    if let Some(existing) = get_project(paths, &abs_parent) {
        if !force {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string(&json!({
                        "status": "already_registered",
                        "project": existing,
                    }))
                    .map_err(|e| TraceError::Parse(e.to_string()))?
                );
            } else {
                println!("Already registered as multi-root: {}", existing.name);
                println!("Use --force to re-register.");
            }
            return Ok(0);
        }
    }

    let mut merged_include: Vec<String> = Vec::new();
    let mut merged_exclude: Vec<String> = Vec::new();
    let mut all_languages: Vec<String> = Vec::new();
    let mut all_frameworks: Vec<String> = Vec::new();
    for child in child_roots {
        let rel = child
            .strip_prefix(&abs_parent)
            .unwrap_or(child)
            .to_string_lossy()
            .replace('\\', "/");
        let (languages, frameworks) = detect_languages_and_frameworks(child);
        for l in &languages {
            if !all_languages.contains(l) {
                all_languages.push(l.clone());
            }
        }
        for f in &frameworks {
            if !all_frameworks.contains(f) {
                all_frameworks.push(f.clone());
            }
        }
        let section = generated_section(child, &languages, &frameworks, None);
        if let Some(include) = section.get("include").and_then(Value::as_array) {
            for p in include {
                if let Some(p) = p.as_str() {
                    merged_include.push(format!("{rel}/{p}"));
                }
            }
        }
        if let Some(exclude) = section.get("exclude").and_then(Value::as_array) {
            for p in exclude {
                if let Some(p) = p.as_str() {
                    merged_exclude.push(format!("{rel}/{p}"));
                }
            }
        }
    }

    // Cleanup individually registered children.
    let mut cleaned = Vec::new();
    let children_strings: Vec<String> = child_roots
        .iter()
        .map(|c| c.to_string_lossy().into_owned())
        .collect();
    for entry in super::registry::list_projects(paths) {
        let is_descendant =
            Path::new(&entry.root).starts_with(&abs_parent) && entry.root != parent_str;
        if is_descendant {
            if Path::new(&entry.db_path).exists() {
                delete_db_family(Path::new(&entry.db_path));
            }
            unregister_project(paths, Path::new(&entry.root));
            let _ = super::config::remove_project_config(paths, &entry.root);
            cleaned.push(
                Path::new(&entry.root)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| entry.root.clone()),
            );
        }
    }

    ensure_global_dirs(paths)?;
    let mut section = Map::new();
    section.insert("root".into(), Value::String(".".into()));
    merged_include.sort();
    merged_include.dedup();
    merged_exclude.sort();
    merged_exclude.dedup();
    section.insert(
        "include".into(),
        Value::Array(merged_include.into_iter().map(Value::String).collect()),
    );
    section.insert(
        "exclude".into(),
        Value::Array(merged_exclude.into_iter().map(Value::String).collect()),
    );
    section.insert(
        "children".into(),
        Value::Array(
            children_strings
                .iter()
                .cloned()
                .map(Value::String)
                .collect(),
        ),
    );
    save_project_config(paths, &parent_str, &section).map_err(TraceError::InvalidInput)?;

    let db_path = paths.db_path_for(&abs_parent);
    Store::open(&db_path)?;
    let entry = register_project(
        paths,
        &abs_parent,
        &RegisterOptions {
            entry_type: Some("multi-root".to_string()),
            children: Some(children_strings.clone()),
            explicit: true,
        },
    )
    .map_err(TraceError::InvalidInput)?;

    let indexing = if do_index {
        run_add_indexing(paths, &abs_parent)
    } else {
        None
    };

    let child_basenames: Vec<String> = child_roots
        .iter()
        .map(|c| {
            c.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();

    if json_output {
        let mut out = Map::new();
        out.insert(
            "status".into(),
            Value::String(
                if existed {
                    "re-registered"
                } else {
                    "registered"
                }
                .into(),
            ),
        );
        out.insert("type".into(), Value::String("multi-root".into()));
        out.insert(
            "project".into(),
            serde_json::to_value(&entry).unwrap_or(Value::Null),
        );
        out.insert(
            "children".into(),
            Value::Array(child_basenames.iter().cloned().map(Value::String).collect()),
        );
        out.insert(
            "cleaned".into(),
            Value::Array(cleaned.into_iter().map(Value::String).collect()),
        );
        if let Some(indexing) = &indexing {
            out.insert("indexing".into(), indexing.clone());
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(out))
                .map_err(|e| TraceError::Parse(e.to_string()))?
        );
    } else {
        println!("Project: {} (multi-root)", entry.name);
        println!("Root: {parent_str}");
        println!("DB: {}", short_path_str(&db_path));
        println!("Children: {}", child_basenames.join(", "));
        if let Some(indexing) = &indexing {
            println!(
                "Indexed: {} files ({} skipped, {} errors)",
                indexing["indexed"], indexing["skipped"], indexing["errors"]
            );
            println!("Duration: {}ms", indexing["durationMs"]);
        }
        if indexing.is_some() {
            println!("Multi-root project registered and indexed.");
        } else {
            println!("Multi-root project registered. Run `trace-mcp index` to index it.");
        }
    }
    Ok(0)
}

pub fn run(
    paths: &Paths,
    dir: Option<PathBuf>,
    force: bool,
    do_index: bool,
    json_output: bool,
    allow_overlap: bool,
) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let resolved_dir = normalize_abs(&cwd.join(dir.clone().unwrap_or_else(|| PathBuf::from("."))));
    if !resolved_dir.exists() {
        eprintln!("Directory does not exist: {}", resolved_dir.display());
        return Ok(1);
    }

    let mut project_root: Option<PathBuf> = None;
    if has_root_markers(&resolved_dir) {
        project_root = Some(resolved_dir.clone());
    } else if let Ok(parent_root) = find_project_root(paths, &resolved_dir) {
        if get_project(paths, &parent_root).is_some() {
            project_root = Some(parent_root);
        }
    }

    let Some(project_root) = project_root else {
        let children = discover_child_projects(&resolved_dir);
        if !children.is_empty() {
            return handle_multi_root(
                paths,
                &resolved_dir,
                &children,
                force,
                do_index,
                json_output,
            );
        }
        eprintln!(
            "Could not find project root from {}. No root markers (package.json, .git, composer.json, etc.) found in this directory, and no child projects discovered in subdirectories.",
            resolved_dir.display()
        );
        return Ok(1);
    };

    // Refuse before the existing-entry early-return: a dangerous root that is
    // already on disk gets no free pass.
    let project_root_str = project_root.to_string_lossy().into_owned();
    if let Some(reason) = dangerous_root_reason(&project_root_str) {
        eprintln!(
            "Refusing to register \"{project_root_str}\" as a trace-mcp project: {reason}. Projects must point to a specific source directory, not a system or root path."
        );
        return Ok(1);
    }

    if let Some(parent) = find_parent_project(paths, &project_root) {
        if !force {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string(&json!({
                        "status": "child_of_multi_root",
                        "parent": parent,
                    }))
                    .map_err(|e| TraceError::Parse(e.to_string()))?
                );
            } else {
                println!(
                    "This project is already part of multi-root index: {}",
                    parent.name
                );
                println!("Use --force to register it separately.");
            }
            return Ok(0);
        }
    }

    let project_root_str = project_root.to_string_lossy().into_owned();
    let existing = get_project(paths, &project_root);
    if let Some(existing) = &existing {
        if !force {
            let project = existing.clone();
            if !project.is_explicit() {
                if let Ok(promoted) = register_project(
                    paths,
                    &project_root,
                    &RegisterOptions {
                        explicit: true,
                        ..Default::default()
                    },
                ) {
                    // TS prints the row read before promotion; keep it stable.
                    let _ = promoted;
                }
            }
            let hint = format!(
                "Run `trace-mcp index {}` to reindex, or --force to re-register.",
                dir.as_ref()
                    .map(|d| d.to_string_lossy().into_owned())
                    .unwrap_or_else(|| ".".to_string())
            );
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string(&json!({
                        "status": "already_registered",
                        "project": project,
                        "hint": hint,
                    }))
                    .map_err(|e| TraceError::Parse(e.to_string()))?
                );
            } else {
                println!("Already registered: {}", existing.name);
                println!("DB: {}", short_path_str(Path::new(&existing.db_path)));
                println!("{hint}");
            }
            return Ok(0);
        }
    }

    if !allow_overlap {
        if let Some(overlap) = find_overlap_for_new_root(paths, &project_root) {
            if json_output {
                println!(
                    "{}",
                    serde_json::to_string(&json!({
                        "status": "overlap_detected",
                        "existing": overlap.existing,
                        "relation": overlap.relation,
                    }))
                    .map_err(|e| TraceError::Parse(e.to_string()))?
                );
            } else {
                println!(
                    "Overlapping roots detected with existing project \"{}\" ({}). Use --allow-overlap to register anyway, or `trace-mcp remove` one of them first.",
                    overlap.existing.name, overlap.existing.root
                );
            }
            return Ok(0);
        }
    }

    ensure_global_dirs(paths)?;
    let (languages, frameworks) = detect_languages_and_frameworks(&project_root);
    let section = generated_section(&project_root, &languages, &frameworks, None);
    let section_map = section.as_object().cloned().unwrap_or_default();
    save_project_config(paths, &project_root_str, &section_map)
        .map_err(TraceError::InvalidInput)?;

    let db_path = paths.db_path_for(&project_root);
    let mut migrated = false;
    let old_db = project_root.join(".trace-mcp").join("index.db");
    if old_db.is_file() && !db_path.exists() {
        if let Ok(meta) = fs::metadata(&old_db) {
            if meta.len() > 0 && fs::copy(&old_db, &db_path).is_ok() {
                migrated = true;
            }
        }
    }
    Store::open(&db_path)?;
    let entry = register_project(
        paths,
        &project_root,
        &RegisterOptions {
            explicit: true,
            ..Default::default()
        },
    )
    .map_err(TraceError::InvalidInput)?;

    let indexing = if do_index {
        run_add_indexing(paths, &project_root)
    } else {
        None
    };

    if json_output {
        let mut out = Map::new();
        out.insert(
            "status".into(),
            Value::String(
                if existing.is_some() {
                    "re-registered"
                } else {
                    "registered"
                }
                .into(),
            ),
        );
        out.insert(
            "project".into(),
            serde_json::to_value(&entry).unwrap_or(Value::Null),
        );
        out.insert("migrated".into(), Value::Bool(migrated));
        out.insert(
            "detection".into(),
            json!({
                "languages": languages,
                "frameworks": frameworks,
            }),
        );
        if let Some(indexing) = &indexing {
            out.insert("indexing".into(), indexing.clone());
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&Value::Object(out))
                .map_err(|e| TraceError::Parse(e.to_string()))?
        );
    } else {
        println!("Project: {}", entry.name);
        println!("Root: {project_root_str}");
        println!("DB: {}", short_path_str(&db_path));
        if migrated {
            println!("Migrated existing index from .trace-mcp/index.db");
        }
        if let Some(indexing) = &indexing {
            println!(
                "Indexed: {} files ({} skipped, {} errors)",
                indexing["indexed"], indexing["skipped"], indexing["errors"]
            );
            println!("Duration: {}ms", indexing["durationMs"]);
        }
        if indexing.is_some() {
            println!("Project registered and indexed.");
        } else {
            println!("Project registered. Run `trace-mcp index` to index it.");
        }
    }
    Ok(0)
}
