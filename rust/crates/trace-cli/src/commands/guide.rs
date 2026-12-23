// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `trace guide` — read-only project guide for focused context and next steps.
//!
//! Mirrors the TypeScript fallback (`src/cli/guide.ts`) and the idea behind
//! Zodchi's `project guide`: read the existing project state once and return
//! index health, detected languages/frameworks, recent edits and decisions,
//! index-backed next-task suggestions, and concise next-step hints.
//!
//! Read-only contract: opens the index and decision databases with
//! `SQLITE_OPEN_READ_ONLY`, reads manifests as text, and never runs tests,
//! builds, or models.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Map, Value};
use trace_core::{normalize_abs, Result};

use super::paths::{format_iso_ms, parse_iso_ms, Paths};
use super::project_root::find_project_root;
use super::resolve_helper_db;

const MAX_SUGGESTED_TESTS: usize = 5;

/// SQL predicate excluding test files and generated/vendor directories from
/// candidate selection *before* the LIMIT, so a run of recently edited test
/// files cannot crowd source files out of the 120-row window. Mirrors
/// `CANDIDATE_FILTER_SQL` in the TypeScript fallback.
const CANDIDATE_FILTER_SQL: &str = "\
    norm NOT LIKE '%/__tests__/%' \
    AND norm NOT LIKE '__tests__/%' \
    AND norm NOT LIKE 'tests/%' \
    AND norm NOT LIKE '%/tests/%' \
    AND norm NOT LIKE '%.test.%' \
    AND norm NOT LIKE '%.spec.%' \
    AND norm NOT LIKE 'test\\_%' ESCAPE '\\' \
    AND norm NOT LIKE '%/test\\_%' ESCAPE '\\' \
    AND norm NOT LIKE '%\\_test.py' ESCAPE '\\' \
    AND norm NOT LIKE '%\\_spec.rb' ESCAPE '\\' \
    AND norm NOT IN ('conftest.py') \
    AND norm NOT LIKE '%/conftest.py' \
    AND ('/' || norm || '/') NOT LIKE '%/node_modules/%' \
    AND ('/' || norm || '/') NOT LIKE '%/target/%' \
    AND ('/' || norm || '/') NOT LIKE '%/vendor/%' \
    AND ('/' || norm || '/') NOT LIKE '%/dist/%' \
    AND ('/' || norm || '/') NOT LIKE '%/build/%' \
    AND ('/' || norm || '/') NOT LIKE '%/.git/%' \
    AND ('/' || norm || '/') NOT LIKE '%/out/%' \
    AND ('/' || norm || '/') NOT LIKE '%/coverage/%'";

const JS_FRAMEWORKS: &[(&str, &str)] = &[
    ("next", "Next.js"),
    ("nuxt", "Nuxt"),
    ("vue", "Vue"),
    ("react", "React"),
    ("@angular/core", "Angular"),
    ("svelte", "Svelte"),
    ("@sveltejs/kit", "SvelteKit"),
    ("express", "Express"),
    ("fastify", "Fastify"),
    ("hono", "Hono"),
    ("@nestjs/core", "NestJS"),
    ("@remix-run/react", "Remix"),
    ("astro", "Astro"),
    ("vite", "Vite"),
    ("vitest", "Vitest"),
    ("jest", "Jest"),
    ("@playwright/test", "Playwright"),
    ("cypress", "Cypress"),
    ("tailwindcss", "Tailwind CSS"),
    ("prisma", "Prisma"),
    ("@prisma/client", "Prisma"),
    ("drizzle-orm", "Drizzle ORM"),
    ("typeorm", "TypeORM"),
    ("sequelize", "Sequelize"),
    ("mongoose", "Mongoose"),
    ("@inertiajs/vue3", "Inertia"),
    ("@inertiajs/react", "Inertia"),
];

const COMPOSER_FRAMEWORKS: &[(&str, &str)] = &[
    ("laravel/framework", "Laravel"),
    ("livewire/livewire", "Livewire"),
    ("inertiajs/inertia-laravel", "Inertia"),
    ("symfony/framework-bundle", "Symfony"),
    ("phpunit/phpunit", "PHPUnit"),
    ("pestphp/pest", "Pest"),
    ("filament/filament", "Filament"),
];

const PYTHON_FRAMEWORKS: &[(&str, &str)] = &[
    ("django", "Django"),
    ("flask", "Flask"),
    ("fastapi", "FastAPI"),
    ("pytest", "pytest"),
    ("sqlalchemy", "SQLAlchemy"),
    ("pydantic", "Pydantic"),
    ("celery", "Celery"),
];

const CARGO_FRAMEWORKS: &[(&str, &str)] = &[
    ("axum", "Axum"),
    ("actix-web", "Actix Web"),
    ("rocket", "Rocket"),
    ("warp", "Warp"),
    ("tauri", "Tauri"),
    ("leptos", "Leptos"),
    ("dioxus", "Dioxus"),
    ("yew", "Yew"),
    ("salvo", "Salvo"),
    ("poem", "Poem"),
    ("tonic", "Tonic"),
];

const GO_FRAMEWORKS: &[(&str, &str)] = &[
    ("github.com/gin-gonic/gin", "Gin"),
    ("github.com/labstack/echo", "Echo"),
    ("github.com/gofiber/fiber", "Fiber"),
    ("github.com/gorilla/mux", "Gorilla Mux"),
    ("github.com/go-chi/chi", "Chi"),
    ("gorm.io/gorm", "GORM"),
    ("github.com/spf13/cobra", "Cobra"),
];

const GEM_FRAMEWORKS: &[(&str, &str)] = &[
    ("rails", "Rails"),
    ("sinatra", "Sinatra"),
    ("rspec", "RSpec"),
    ("sidekiq", "Sidekiq"),
];

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve the project root: explicit `--root` → `TRACE_PROJECT_ROOT` →
/// marker walk-up from cwd → cwd.
pub fn guide_root(paths: &Paths, root: Option<PathBuf>) -> PathBuf {
    if let Some(root) = root {
        return normalize_abs(&root);
    }
    if let Some(env_root) = std::env::var_os("TRACE_PROJECT_ROOT") {
        if !env_root.is_empty() {
            return normalize_abs(Path::new(&env_root));
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    find_project_root(paths, &cwd).unwrap_or_else(|_| normalize_abs(&cwd))
}

fn open_readonly(db_path: &Path) -> Option<Connection> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(5000));
    Some(conn)
}

fn count_snapshot(conn: &Connection) -> (i64, i64, i64, i64, i64) {
    conn.query_row(
        "SELECT \
           (SELECT COUNT(*) FROM files), \
           (SELECT COUNT(*) FROM symbols), \
           (SELECT COUNT(*) FROM edges), \
           (SELECT COUNT(*) FROM routes), \
           (SELECT COUNT(*) FROM components)",
        [],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        },
    )
    .unwrap_or((0, 0, 0, 0, 0))
}

fn scalar_i64(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get::<_, i64>(0))
        .unwrap_or(0)
}

fn scalar_opt_string(conn: &Connection, sql: &str) -> Option<String> {
    conn.query_row(sql, [], |row| row.get::<_, Option<String>>(0))
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
}

fn read_progress(conn: &Connection) -> Option<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT pipeline, phase, processed, total, COALESCE(error, '') \
             FROM indexing_progress \
             ORDER BY CASE WHEN phase = 'running' THEN 0 WHEN phase = 'error' THEN 1 ELSE 2 END, pipeline \
             LIMIT 5",
        )
        .ok()?;
    let rows: Vec<(String, String, i64, i64, String)> = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .ok()?
        .filter_map(std::result::Result::ok)
        .collect();
    let (pipeline, phase, processed, total, error) = rows
        .iter()
        .find(|(_, phase, _, _, _)| phase == "running" || phase == "error")?;
    let mut obj = Map::new();
    obj.insert("pipeline".into(), json!(pipeline));
    obj.insert("phase".into(), json!(phase));
    obj.insert("processed".into(), json!(processed));
    obj.insert("total".into(), json!(total));
    if phase == "error" && !error.is_empty() {
        obj.insert("error".into(), json!(error));
    }
    Some(Value::Object(obj))
}

fn read_languages(conn: &Connection) -> Vec<(String, i64)> {
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT COALESCE(NULLIF(language, ''), 'unknown') AS lang, COUNT(*) AS n \
         FROM files GROUP BY lang ORDER BY n DESC, lang ASC LIMIT 12",
    ) else {
        return out;
    };
    if let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    }) {
        for row in rows.flatten() {
            out.push(row);
        }
    }
    out
}

fn push_framework(list: &mut Vec<(String, String)>, display: &str, via: &str) {
    if display.is_empty() {
        return;
    }
    if list
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(display))
    {
        return;
    }
    list.push((display.to_string(), via.to_string()));
}

fn display_framework(raw: &str) -> String {
    let key = raw.trim().to_ascii_lowercase();
    let mapped: String = match key.as_str() {
        "vue" => "Vue".into(),
        "react" => "React".into(),
        "svelte" => "Svelte".into(),
        "angular" => "Angular".into(),
        "nuxt" => "Nuxt".into(),
        "next" | "nextjs" => "Next.js".into(),
        "laravel" => "Laravel".into(),
        "inertia" => "Inertia".into(),
        "blade" => "Blade".into(),
        "livewire" => "Livewire".into(),
        "django" => "Django".into(),
        "flask" => "Flask".into(),
        "fastapi" => "FastAPI".into(),
        "nestjs" => "NestJS".into(),
        "express" => "Express".into(),
        "spring" => "Spring".into(),
        "rails" => "Rails".into(),
        "eloquent" => "Eloquent".into(),
        "mongoose" => "Mongoose".into(),
        "sequelize" => "Sequelize".into(),
        "prisma" => "Prisma".into(),
        "typeorm" => "TypeORM".into(),
        "drizzle" | "drizzle-orm" => "Drizzle".into(),
        "sqlalchemy" => "SQLAlchemy".into(),
        _ => {
            let mut chars = key.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => return String::new(),
            }
        }
    };
    mapped
}

fn index_frameworks(conn: &Connection) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT framework FROM components \
         WHERE framework IS NOT NULL AND TRIM(framework) != '' ORDER BY framework LIMIT 10",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
            for raw in rows.flatten() {
                push_framework(&mut out, &display_framework(&raw), "index.components");
            }
        }
    }
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT orm FROM orm_models \
         WHERE orm IS NOT NULL AND TRIM(orm) != '' ORDER BY orm LIMIT 10",
    ) {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
            for raw in rows.flatten() {
                push_framework(&mut out, &display_framework(&raw), "index.orm_models");
            }
        }
    }
    out
}

struct ManifestFacts {
    frameworks: Vec<(String, String)>,
    manifests: Vec<String>,
    languages: Vec<String>,
}

fn collect_json_deps(value: &Value, sections: &[&str]) -> Vec<String> {
    let mut deps = Vec::new();
    for section in sections {
        if let Some(obj) = value.get(*section).and_then(Value::as_object) {
            for name in obj.keys() {
                deps.push(name.clone());
            }
        }
    }
    deps
}

fn detect_manifest_facts(root: &Path) -> ManifestFacts {
    let mut facts = ManifestFacts {
        frameworks: Vec::new(),
        manifests: Vec::new(),
        languages: Vec::new(),
    };

    if root.join("package.json").is_file() {
        facts.manifests.push("package.json".into());
        if let Ok(text) = fs::read_to_string(root.join("package.json")) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                for dep in collect_json_deps(&value, &["dependencies", "devDependencies"]) {
                    if let Some((_, display)) =
                        JS_FRAMEWORKS.iter().find(|(pkg, _)| *pkg == dep.as_str())
                    {
                        push_framework(&mut facts.frameworks, display, "package.json");
                    }
                }
            }
        }
        if root.join("tsconfig.json").is_file() {
            facts.languages.push("typescript".into());
        } else {
            facts.languages.push("javascript".into());
        }
    }

    if root.join("composer.json").is_file() {
        facts.manifests.push("composer.json".into());
        if let Ok(text) = fs::read_to_string(root.join("composer.json")) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                for dep in collect_json_deps(&value, &["require", "require-dev"]) {
                    if let Some((_, display)) = COMPOSER_FRAMEWORKS
                        .iter()
                        .find(|(pkg, _)| *pkg == dep.as_str())
                    {
                        push_framework(&mut facts.frameworks, display, "composer.json");
                    }
                }
            }
        }
        facts.languages.push("php".into());
    }

    let python_text = ["pyproject.toml", "requirements.txt"]
        .iter()
        .find_map(|name| {
            let path = root.join(name);
            if path.is_file() {
                facts.manifests.push((*name).to_string());
                fs::read_to_string(path).ok()
            } else {
                None
            }
        });
    if let Some(text) = python_text {
        let lower = text.to_ascii_lowercase();
        for (needle, display) in PYTHON_FRAMEWORKS {
            if lower.contains(needle) {
                push_framework(&mut facts.frameworks, display, "python manifest");
            }
        }
        facts.languages.push("python".into());
    }

    if root.join("Cargo.toml").is_file() {
        facts.manifests.push("Cargo.toml".into());
        if let Ok(text) = fs::read_to_string(root.join("Cargo.toml")) {
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                let Some((left, _)) = trimmed.split_once('=') else {
                    continue;
                };
                let crate_name = left
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if let Some((_, display)) = CARGO_FRAMEWORKS
                    .iter()
                    .find(|(pkg, _)| *pkg == crate_name.as_str())
                {
                    push_framework(&mut facts.frameworks, display, "Cargo.toml");
                }
            }
        }
        facts.languages.push("rust".into());
    }

    if root.join("go.mod").is_file() {
        facts.manifests.push("go.mod".into());
        if let Ok(text) = fs::read_to_string(root.join("go.mod")) {
            let lower = text.to_ascii_lowercase();
            for (module, display) in GO_FRAMEWORKS {
                if lower.contains(module) {
                    push_framework(&mut facts.frameworks, display, "go.mod");
                }
            }
        }
        facts.languages.push("go".into());
    }

    if root.join("Gemfile").is_file() {
        facts.manifests.push("Gemfile".into());
        if let Ok(text) = fs::read_to_string(root.join("Gemfile")) {
            let lower = text.to_ascii_lowercase();
            for (gem, display) in GEM_FRAMEWORKS {
                let quoted = format!("'{gem}'");
                let double = format!("\"{gem}\"");
                if lower.contains(&quoted) || lower.contains(&double) {
                    push_framework(&mut facts.frameworks, display, "Gemfile");
                }
            }
        }
        facts.languages.push("ruby".into());
    }

    let extra_languages: &[(&str, &str)] = &[
        ("mix.exs", "elixir"),
        ("Package.swift", "swift"),
        ("pom.xml", "java"),
        ("build.gradle", "java"),
        ("build.gradle.kts", "kotlin"),
        ("build.zig", "zig"),
        ("elm.json", "elm"),
    ];
    for (marker, lang) in extra_languages {
        if root.join(marker).is_file() && !facts.languages.iter().any(|l| l == lang) {
            facts.languages.push((*lang).to_string());
        }
    }

    facts
}

fn read_recent_edits(conn: &Connection) -> Vec<(i64, String, String, String)> {
    let mut edits = Vec::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT path, COALESCE(language, ''), COALESCE(mtime_ms, 0), COALESCE(indexed_at, '') \
         FROM files ORDER BY COALESCE(mtime_ms, 0) DESC, indexed_at DESC, path ASC LIMIT 10",
    ) else {
        return edits;
    };
    let rows: Vec<(String, String, i64, String)> = match stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
        ))
    }) {
        Ok(rows) => rows.flatten().collect(),
        Err(_) => Vec::new(),
    };
    for (path, language, mtime, indexed_at) in rows {
        let epoch = if mtime > 0 {
            mtime
        } else {
            parse_iso_ms(&indexed_at).unwrap_or(0)
        };
        let iso = if epoch > 0 {
            format_iso_ms(epoch)
        } else {
            indexed_at
        };
        edits.push((epoch, path, language, iso));
    }
    edits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    edits.truncate(5);
    edits
}

fn read_recent_decisions(
    paths: &Paths,
    root: &Path,
    now_iso: &str,
) -> (Vec<Value>, Option<String>) {
    let db_path = &paths.decisions_db_path;
    if !db_path.exists() {
        return (Vec::new(), None);
    }
    let receipt = Some(db_path.to_string_lossy().into_owned());
    let Some(conn) = open_readonly(db_path) else {
        return (Vec::new(), receipt);
    };
    let root_str = root.to_string_lossy().into_owned();
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT title, COALESCE(type, ''), created_at, file_path, symbol_id \
         FROM decisions \
         WHERE project_root = ?1 \
           AND (valid_until IS NULL OR valid_until = '' OR valid_until > ?2) \
         ORDER BY created_at DESC, id DESC LIMIT 5",
    ) else {
        return (out, receipt);
    };
    if let Ok(rows) = stmt.query_map(params![root_str, now_iso], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    }) {
        for (title, kind, created, file, symbol) in rows.flatten() {
            let mut obj = Map::new();
            obj.insert("title".into(), json!(title));
            if !kind.is_empty() {
                obj.insert("type".into(), json!(kind));
            }
            obj.insert("createdAt".into(), json!(created));
            if let Some(file) = file.filter(|s| !s.is_empty()) {
                obj.insert("file".into(), json!(file));
            }
            if let Some(symbol) = symbol.filter(|s| !s.is_empty()) {
                obj.insert("symbol".into(), json!(symbol));
            }
            out.push(Value::Object(obj));
        }
    }
    (out, receipt)
}

fn is_test_path(path: &str) -> bool {
    let p = path.replace('\\', "/").to_ascii_lowercase();
    let base = p.rsplit('/').next().unwrap_or(&p);
    p.contains("/__tests__/")
        || p.starts_with("__tests__/")
        || p.starts_with("tests/")
        || p.contains("/tests/")
        || p.contains(".test.")
        || p.contains(".spec.")
        || base.starts_with("test_")
        || base.ends_with("_test.py")
        || base.ends_with("_spec.rb")
        || base == "conftest.py"
}

fn is_excluded_source_path(path: &str) -> bool {
    path.replace('\\', "/").split('/').any(|seg| {
        matches!(
            seg,
            "node_modules" | "target" | "vendor" | "dist" | "build" | ".git" | "out" | "coverage"
        )
    })
}

fn file_stem_lower(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    let lower = name.to_ascii_lowercase();
    match lower.rsplit_once('.') {
        Some((stem, _)) => stem.to_string(),
        None => lower,
    }
}

fn strip_test_suffix(name: &str) -> String {
    let suffixes = [
        ".test.ts",
        ".test.tsx",
        ".test.js",
        ".test.jsx",
        ".test.mjs",
        ".test.cjs",
        ".spec.ts",
        ".spec.tsx",
        ".spec.js",
        ".spec.jsx",
        ".spec.mjs",
        ".spec.cjs",
        ".ts",
        ".tsx",
        ".js",
        ".jsx",
        ".mjs",
        ".cjs",
        ".py",
        ".rb",
        ".php",
    ];
    let mut core = name.to_string();
    for suffix in suffixes {
        if let Some(stripped) = core.strip_suffix(suffix) {
            core = stripped.to_string();
            break;
        }
    }
    if let Some(rest) = core.strip_prefix("test_") {
        core = rest.to_string();
    }
    if let Some(rest) = core
        .strip_suffix("_test")
        .or_else(|| core.strip_suffix("_spec"))
    {
        core = rest.to_string();
    }
    core
}

fn test_matches_source(source_path: &str, test_path: &str) -> bool {
    let stem = file_stem_lower(source_path);
    if stem.is_empty() {
        return false;
    }
    let normalized = test_path.replace('\\', "/");
    let base = normalized
        .rsplit('/')
        .next()
        .unwrap_or(&normalized)
        .to_ascii_lowercase();
    let core = strip_test_suffix(&base);
    let alt_stem = stem.replace('.', "_");
    core == stem
        || core == alt_stem
        || base.starts_with(&format!("{stem}."))
        || base.starts_with(&format!("{alt_stem}."))
        || base.starts_with(&format!("{stem}_"))
        || base.starts_with(&format!("{alt_stem}_"))
}

fn list_test_files(conn: &Connection) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT path FROM files \
         WHERE lower(path) LIKE '%.test.%' OR lower(path) LIKE '%.spec.%' \
            OR lower(path) LIKE '%/__tests__/%' OR lower(path) LIKE '__tests__/%' \
            OR lower(path) LIKE 'tests/%' OR lower(path) LIKE '%/tests/%' \
            OR lower(path) LIKE 'test\\_%' ESCAPE '\\' \
            OR lower(path) LIKE '%/test\\_%' ESCAPE '\\' \
            OR lower(path) LIKE '%\\_test.%' ESCAPE '\\' \
            OR lower(path) LIKE '%\\_spec.%' ESCAPE '\\' \
         ORDER BY path ASC LIMIT 2000",
    ) else {
        return out;
    };
    if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
        for path in rows.flatten() {
            if is_test_path(&path) {
                out.push(path);
            }
        }
    }
    out
}

fn direct_tests_for_file(conn: &Connection, file_id: i64) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT tf.path \
         FROM edges e \
         JOIN edge_types et ON et.id = e.edge_type_id AND et.name = 'test_covers' \
         JOIN nodes src ON src.id = e.source_node_id AND src.node_type = 'file' \
         JOIN files tf ON tf.id = src.ref_id \
         JOIN nodes tgt ON tgt.id = e.target_node_id \
         LEFT JOIN symbols ts ON tgt.node_type = 'symbol' AND ts.id = tgt.ref_id \
         WHERE (tgt.node_type = 'file' AND tgt.ref_id = ?1) \
            OR (tgt.node_type = 'symbol' AND ts.file_id = ?1) \
         ORDER BY tf.path ASC LIMIT 5",
    ) else {
        return out;
    };
    if let Ok(rows) = stmt.query_map([file_id], |row| row.get::<_, String>(0)) {
        for path in rows.flatten() {
            out.push(path);
        }
    }
    out
}

struct Candidate {
    id: i64,
    path: String,
    language: String,
    mtime_ms: i64,
    symbols: i64,
    tests: Vec<(String, String)>,
}

fn query_candidates(conn: &Connection) -> Vec<Candidate> {
    let mut raw: Vec<(i64, String, String, i64, i64)> = Vec::new();
    let with_symbols = format!(
        "SELECT id, path, language, mtime_ms, symbols FROM ( \
           SELECT f.id AS id, f.path AS path, COALESCE(f.language, '') AS language, \
                  COALESCE(f.mtime_ms, 0) AS mtime_ms, COUNT(s.id) AS symbols, \
                  f.indexed_at AS indexed_at, \
                  replace(lower(f.path), '\\', '/') AS norm \
             FROM files f JOIN symbols s ON s.file_id = f.id \
            GROUP BY f.id, f.path, f.language, f.mtime_ms, f.indexed_at \
         ) WHERE {CANDIDATE_FILTER_SQL} \
         ORDER BY mtime_ms DESC, indexed_at DESC, path ASC LIMIT 120"
    );
    let without_symbols = format!(
        "SELECT id, path, language, mtime_ms, 0 AS symbols FROM ( \
           SELECT f.id AS id, f.path AS path, COALESCE(f.language, '') AS language, \
                  COALESCE(f.mtime_ms, 0) AS mtime_ms, f.indexed_at AS indexed_at, \
                  replace(lower(f.path), '\\', '/') AS norm \
             FROM files f \
         ) WHERE {CANDIDATE_FILTER_SQL} \
         ORDER BY mtime_ms DESC, indexed_at DESC, path ASC LIMIT 120"
    );
    for sql in [with_symbols, without_symbols] {
        let Ok(mut stmt) = conn.prepare(&sql) else {
            continue;
        };
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        }) {
            raw = rows.flatten().collect();
        }
        if !raw.is_empty() {
            break;
        }
    }
    raw.into_iter()
        .filter(|(_, path, _, _, _)| !is_test_path(path) && !is_excluded_source_path(path))
        .take(6)
        .map(|(id, path, language, mtime_ms, symbols)| Candidate {
            id,
            path,
            language,
            mtime_ms,
            symbols,
            tests: Vec::new(),
        })
        .collect()
}

fn build_suggestions(conn: Option<&Connection>) -> Value {
    let Some(conn) = conn else {
        return json!({ "task": Value::Null, "files": [], "tests": [] });
    };
    let mut candidates = query_candidates(conn);
    if candidates.is_empty() {
        return json!({ "task": Value::Null, "files": [], "tests": [] });
    }
    let test_files = list_test_files(conn);
    for candidate in &mut candidates {
        let direct = direct_tests_for_file(conn, candidate.id);
        let mut seen: Vec<String> = Vec::new();
        for path in direct {
            if candidate.tests.len() >= MAX_SUGGESTED_TESTS {
                break;
            }
            if !seen.contains(&path) {
                seen.push(path.clone());
                candidate.tests.push((
                    path.clone(),
                    format!("test_covers edge covers {}", candidate.path),
                ));
            }
        }
        for test_path in &test_files {
            if candidate.tests.len() >= MAX_SUGGESTED_TESTS {
                break;
            }
            if seen.contains(test_path) || test_path == &candidate.path {
                continue;
            }
            if test_matches_source(&candidate.path, test_path) {
                seen.push(test_path.clone());
                candidate.tests.push((
                    test_path.clone(),
                    format!("filename matches {}", candidate.path),
                ));
            }
        }
        candidate.tests.sort_by(|a, b| a.0.cmp(&b.0));
    }

    let files: Vec<Value> = candidates
        .iter()
        .take(3)
        .map(|c| {
            let why = if c.mtime_ms > 0 {
                "recent edit"
            } else {
                "indexed"
            };
            let mut obj = Map::new();
            obj.insert("path".into(), json!(c.path));
            obj.insert("why".into(), json!(why));
            obj.insert("symbols".into(), json!(c.symbols));
            obj.insert("tests".into(), json!(c.tests.len()));
            Value::Object(obj)
        })
        .collect();

    let mut global_tests: Vec<(String, String)> = Vec::new();
    for candidate in candidates.iter().take(3) {
        for (path, why) in &candidate.tests {
            if global_tests.len() >= 5 {
                break;
            }
            if !global_tests.iter().any(|(p, _)| p == path) {
                global_tests.push((path.clone(), why.clone()));
            }
        }
    }
    let tests: Vec<Value> = global_tests
        .iter()
        .map(|(path, why)| json!({ "path": path, "why": why }))
        .collect();

    let primary = &candidates[0];
    let test_paths: Vec<&str> = primary.tests.iter().map(|(p, _)| p.as_str()).collect();
    let (title, why) = if test_paths.is_empty() {
        (
            format!("Add tests for {}", primary.path),
            format!(
                "{} ({} symbol{}); no covering test found in index.",
                if primary.mtime_ms > 0 {
                    "Most recently edited source file"
                } else {
                    "Top indexed source file"
                },
                primary.symbols,
                if primary.symbols == 1 { "" } else { "s" }
            ),
        )
    } else {
        (
            format!(
                "Review recent changes in {} and update its tests",
                primary.path
            ),
            format!(
                "{} ({} symbol{}); {} covering test{} found in index.",
                if primary.mtime_ms > 0 {
                    "Most recently edited source file"
                } else {
                    "Top indexed source file"
                },
                primary.symbols,
                if primary.symbols == 1 { "" } else { "s" },
                test_paths.len(),
                if test_paths.len() == 1 { "" } else { "s" }
            ),
        )
    };
    let task = json!({
        "title": title,
        "why": why,
        "files": [primary.path],
        "tests": test_paths,
    });
    let _ = &primary.language;
    json!({ "task": task, "files": files, "tests": tests })
}

fn build_next_steps(health: &Value, suggestions: &Value) -> Vec<String> {
    let status = health["status"].as_str().unwrap_or("unknown");
    let mut next = Vec::new();
    match status {
        "missing" => {
            next.push("Run `trace index <root>` to build the project index (or `trace add <root>` to register and index).".to_string());
            next.push(
                "Re-run `trace guide` after indexing to get targeted suggestions.".to_string(),
            );
        }
        "empty" => {
            next.push("Run `trace index <root>` or start `trace serve` to index files, then re-run `trace guide`.".to_string());
        }
        "indexing" => {
            next.push(
                "Indexing is running; wait for it to finish, then re-run `trace guide`."
                    .to_string(),
            );
        }
        "error" => {
            let detail = health["progress"]["error"]
                .as_str()
                .unwrap_or("unknown error");
            next.push(format!(
                "Fix the indexing error ({detail}), then re-run `trace index --force` and `trace guide`."
            ));
        }
        _ => {
            if let Some(file) = suggestions["task"]["files"]
                .as_array()
                .and_then(|files| files.first())
                .and_then(Value::as_str)
            {
                next.push(format!(
                    "Inspect `{file}` with `trace outline {file}` (or MCP `get_outline`) before editing."
                ));
                let tests: Vec<&str> = suggestions["task"]["tests"]
                    .as_array()
                    .map(|tests| tests.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                if tests.is_empty() {
                    next.push(format!(
                        "Add focused tests for `{file}`, then run your project's test command."
                    ));
                } else {
                    next.push(format!(
                        "Verify or update its tests: {}, then run your project's test command.",
                        tests.join(", ")
                    ));
                }
            } else {
                next.push(
                    "Use `trace search` or MCP `get_project_map` to pick a target, then re-run `trace guide`."
                        .to_string(),
                );
            }
        }
    }
    next
}

/// Build the full guide payload from the index, manifests and decision memory.
pub fn build_guide(paths: &Paths, root: &Path, db_path: &Path, now_ms_value: i64) -> Value {
    let generated_at = format_iso_ms(now_ms_value);
    let root_str = root.to_string_lossy().into_owned();
    let name = root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| root_str.clone());
    let db_exists = db_path.exists();
    let conn = if db_exists {
        open_readonly(db_path)
    } else {
        None
    };

    let open_failed = db_exists && conn.is_none();
    let (mut files, mut symbols, mut edges, mut routes, mut components) = (0, 0, 0, 0, 0);
    let mut test_files = 0;
    let mut last_indexed: Option<String> = None;
    let mut schema_version: Option<i64> = None;
    let mut progress: Option<Value> = None;
    let mut languages: Vec<(String, i64)> = Vec::new();
    let mut index_fws: Vec<(String, String)> = Vec::new();
    let mut edits: Vec<(i64, String, String, String)> = Vec::new();

    if let Some(conn) = &conn {
        let counts = count_snapshot(conn);
        files = counts.0;
        symbols = counts.1;
        edges = counts.2;
        routes = counts.3;
        components = counts.4;
        test_files = scalar_i64(
            conn,
            "SELECT COUNT(*) FROM files \
             WHERE lower(path) LIKE '%.test.%' OR lower(path) LIKE '%.spec.%' \
                OR lower(path) LIKE '%/__tests__/%' OR lower(path) LIKE '__tests__/%' \
                OR lower(path) LIKE 'tests/%' OR lower(path) LIKE '%/tests/%' \
                OR lower(path) LIKE 'test\\_%' ESCAPE '\\' \
                OR lower(path) LIKE '%/test\\_%' ESCAPE '\\' \
                OR lower(path) LIKE '%\\_test.%' ESCAPE '\\' \
                OR lower(path) LIKE '%\\_spec.%' ESCAPE '\\'",
        );
        last_indexed = scalar_opt_string(conn, "SELECT MAX(indexed_at) FROM files");
        let schema = scalar_i64(
            conn,
            "SELECT CAST(value AS INTEGER) FROM schema_meta WHERE key = 'schema_version'",
        );
        if schema > 0 {
            schema_version = Some(schema);
        }
        progress = read_progress(conn);
        languages = read_languages(conn);
        index_fws = index_frameworks(conn);
        edits = read_recent_edits(conn);
    }

    let status = if !db_exists {
        "missing"
    } else if open_failed {
        "error"
    } else if progress
        .as_ref()
        .and_then(|p| p.get("phase"))
        .and_then(Value::as_str)
        == Some("running")
    {
        "indexing"
    } else if progress
        .as_ref()
        .and_then(|p| p.get("phase"))
        .and_then(Value::as_str)
        == Some("error")
    {
        "error"
    } else if files == 0 {
        "empty"
    } else {
        "ready"
    };

    let manifests = detect_manifest_facts(root);
    let mut frameworks = index_fws;
    for (name, via) in manifests.frameworks {
        push_framework(&mut frameworks, &name, &via);
    }
    frameworks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then(a.0.cmp(&b.0))
    });
    frameworks.truncate(16);

    let languages_json: Vec<Value> = if languages.is_empty() {
        let mut inferred = manifests.languages.clone();
        inferred.sort();
        inferred.dedup();
        inferred
            .into_iter()
            .map(|lang| json!({ "name": lang, "files": 0, "inferred": true }))
            .collect()
    } else {
        languages
            .iter()
            .map(|(lang, count)| json!({ "name": lang, "files": count }))
            .collect()
    };
    let frameworks_json: Vec<Value> = frameworks
        .iter()
        .map(|(name, via)| json!({ "name": name, "via": via }))
        .collect();
    let edits_json: Vec<Value> = edits
        .iter()
        .map(|(_, path, language, iso)| {
            let mut obj = Map::new();
            obj.insert("path".into(), json!(path));
            if !language.is_empty() {
                obj.insert("language".into(), json!(language));
            }
            obj.insert("mtime".into(), json!(iso));
            Value::Object(obj)
        })
        .collect();

    let (decisions, decisions_receipt) = read_recent_decisions(paths, root, &generated_at);
    let suggestions = build_suggestions(conn.as_ref());

    let mut health = Map::new();
    health.insert("status".into(), json!(status));
    health.insert("files".into(), json!(files));
    health.insert("symbols".into(), json!(symbols));
    health.insert("edges".into(), json!(edges));
    health.insert("routes".into(), json!(routes));
    health.insert("components".into(), json!(components));
    health.insert("testFiles".into(), json!(test_files));
    health.insert(
        "lastIndexedAt".into(),
        last_indexed.map(Value::String).unwrap_or(Value::Null),
    );
    if let Some(version) = schema_version {
        health.insert("schemaVersion".into(), json!(version));
    }
    health.insert("progress".into(), progress.unwrap_or(Value::Null));
    let health_value = Value::Object(health);

    let next = build_next_steps(&health_value, &suggestions);
    let next_json: Vec<Value> = next.into_iter().map(Value::String).collect();

    let mut receipts = Map::new();
    receipts.insert(
        "indexDb".into(),
        if conn.is_some() {
            json!(db_path.to_string_lossy())
        } else {
            Value::Null
        },
    );
    receipts.insert(
        "decisionsDb".into(),
        decisions_receipt.map(Value::String).unwrap_or(Value::Null),
    );
    receipts.insert("manifests".into(), json!(manifests.manifests));
    receipts.insert("readOnly".into(), json!(true));
    receipts.insert("testsRun".into(), json!(false));
    receipts.insert("modelsRun".into(), json!(false));

    let mut project = Map::new();
    project.insert("name".into(), json!(name));
    project.insert("root".into(), json!(root_str));
    project.insert("dbPath".into(), json!(db_path.to_string_lossy()));
    project.insert("indexed".into(), json!(conn.is_some()));

    json!({
        "schemaVersion": 1,
        "generatedAt": generated_at,
        "project": Value::Object(project),
        "health": health_value,
        "languages": languages_json,
        "frameworks": frameworks_json,
        "recent": {
            "edits": edits_json,
            "decisions": decisions,
        },
        "suggest": suggestions,
        "next": next_json,
        "limits": [
            "Read-only: reads the index DB, project manifests, and decision memory; runs no tests or models.",
            "Recent edits come from indexed mtimes, not a live git status."
        ],
        "receipts": Value::Object(receipts),
    })
}

pub fn format_guide_markdown(guide: &Value) -> String {
    let project = &guide["project"];
    let health = &guide["health"];
    let status = health["status"].as_str().unwrap_or("unknown");
    let mut lines = Vec::new();
    lines.push(format!(
        "# Project guide — {}",
        project["name"].as_str().unwrap_or("project")
    ));
    lines.push(format!("Root: {}", project["root"].as_str().unwrap_or("")));
    if status == "missing" || status == "empty" || status == "error" {
        lines.push(format!("Index: {status}"));
    } else {
        lines.push(format!(
            "Index: {status} · {} files · {} symbols · {} edges · {} test files",
            health["files"].as_i64().unwrap_or(0),
            health["symbols"].as_i64().unwrap_or(0),
            health["edges"].as_i64().unwrap_or(0),
            health["testFiles"].as_i64().unwrap_or(0),
        ));
    }
    if let Some(last) = health["lastIndexedAt"].as_str() {
        if !last.is_empty() && status != "missing" {
            lines.push(format!("Last indexed: {last}"));
        }
    }
    let languages: Vec<String> = guide["languages"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let name = item["name"].as_str().unwrap_or("?");
                    if item["inferred"].as_bool() == Some(true) {
                        format!("{name} (manifest)")
                    } else {
                        format!("{name} {}", item["files"].as_i64().unwrap_or(0))
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    lines.push(format!(
        "Languages: {}",
        if languages.is_empty() {
            "(none)".to_string()
        } else {
            languages.join(", ")
        }
    ));
    let frameworks: Vec<String> = guide["frameworks"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    let name = item["name"].as_str().unwrap_or("?");
                    match item["via"].as_str() {
                        Some(via) if !via.is_empty() => format!("{name} ({via})"),
                        _ => name.to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    lines.push(format!(
        "Frameworks: {}",
        if frameworks.is_empty() {
            "(none)".to_string()
        } else {
            frameworks.join(", ")
        }
    ));

    lines.push("Recent edits:".to_string());
    let edits = guide["recent"]["edits"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if edits.is_empty() {
        lines.push("- (none in index)".to_string());
    } else {
        for edit in edits {
            let path = edit["path"].as_str().unwrap_or("?");
            let language = edit["language"].as_str().unwrap_or("");
            let mtime = edit["mtime"].as_str().unwrap_or("");
            if language.is_empty() {
                lines.push(format!("- {path} ({mtime})"));
            } else {
                lines.push(format!("- {path} ({language}, {mtime})"));
            }
        }
    }

    lines.push("Recent decisions:".to_string());
    let decisions = guide["recent"]["decisions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if decisions.is_empty() {
        lines.push("- (none)".to_string());
    } else {
        for decision in decisions {
            let title = decision["title"].as_str().unwrap_or("?");
            let kind = decision["type"].as_str().unwrap_or("");
            let created = decision["createdAt"].as_str().unwrap_or("");
            let mut meta = Vec::new();
            if !kind.is_empty() {
                meta.push(kind.to_string());
            }
            if !created.is_empty() {
                meta.push(created.to_string());
            }
            if let Some(file) = decision["file"].as_str() {
                if !file.is_empty() {
                    meta.push(file.to_string());
                }
            }
            if meta.is_empty() {
                lines.push(format!("- {title}"));
            } else {
                lines.push(format!("- {title} ({})", meta.join(", ")));
            }
        }
    }

    if let Some(task) = guide["suggest"]["task"].as_object() {
        lines.push(format!(
            "Suggested task: {}",
            task.get("title").and_then(Value::as_str).unwrap_or("")
        ));
        if let Some(why) = task.get("why").and_then(Value::as_str) {
            lines.push(format!("  why: {why}"));
        }
        let files: Vec<&str> = task
            .get("files")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        lines.push(format!(
            "  files: {}",
            if files.is_empty() {
                "(none)".to_string()
            } else {
                files.join(", ")
            }
        ));
        let tests: Vec<&str> = task
            .get("tests")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        lines.push(format!(
            "  tests: {}",
            if tests.is_empty() {
                "(none in index)".to_string()
            } else {
                tests.join(", ")
            }
        ));
    } else {
        lines.push("Suggested task: (none)".to_string());
    }

    lines.push("Next steps:".to_string());
    let next = guide["next"].as_array().cloned().unwrap_or_default();
    if next.is_empty() {
        lines.push("- (none)".to_string());
    } else {
        for step in next {
            if let Some(text) = step.as_str() {
                lines.push(format!("- {text}"));
            }
        }
    }
    lines.push("Read-only guide — no tests or models were run.".to_string());
    lines.join("\n")
}

/// Render the guide as markdown, pretty JSON, or minified JSON.
pub fn render_guide(value: &Value, json_output: bool, compact: bool) -> String {
    if compact {
        serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
    } else if json_output {
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
    } else {
        format_guide_markdown(value)
    }
}

pub fn run(
    paths: &Paths,
    root: Option<PathBuf>,
    db: Option<PathBuf>,
    json_output: bool,
    compact: bool,
) -> Result<i32> {
    let root = guide_root(paths, root);
    let db_path = resolve_helper_db(paths, &root, db);
    let payload = build_guide(paths, &root, &db_path, now_ms());
    let rendered = render_guide(&payload, json_output, compact);
    println!("{rendered}");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trace_store::Store;
    use trace_testkit::{write_file, TempDir};

    fn seed_decisions(home: &Path, project_root: &str) {
        fs::create_dir_all(home).unwrap();
        let conn = Connection::open(home.join("decisions.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE decisions (\
               id INTEGER PRIMARY KEY,\
               title TEXT NOT NULL,\
               content TEXT NOT NULL DEFAULT '',\
               type TEXT NOT NULL DEFAULT '',\
               project_root TEXT NOT NULL,\
               symbol_id TEXT,\
               file_path TEXT,\
               valid_from TEXT NOT NULL DEFAULT '',\
               valid_until TEXT,\
               created_at TEXT NOT NULL\
             );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO decisions (title, type, project_root, file_path, symbol_id, valid_from, created_at) \
             VALUES (?1, 'architecture', ?2, 'src/guide.ts', 'function:src/guide.ts:hello', '2026-12-21T00:00:00.000Z', '2026-12-21T00:00:00.000Z')",
            params!["Guide decisions are read-only", project_root],
        )
        .unwrap();
    }

    fn fixture() -> (TempDir, PathBuf, PathBuf, Paths) {
        let tmp = TempDir::new("guide-unit");
        let root = tmp.path().to_path_buf();
        write_file(
            &root,
            "package.json",
            r#"{"dependencies":{"vue":"^3","express":"^4"},"devDependencies":{"vitest":"^1"}}"#,
        );
        write_file(&root, "tsconfig.json", "{}");
        write_file(
            &root,
            "src/guide.ts",
            "export function hello(name: string) { return `hi ${name}`; }\n",
        );
        write_file(
            &root,
            "src/guide.test.ts",
            "import { hello } from './guide';\nhello('x');\n",
        );
        write_file(&root, "src/other.ts", "export const answer = 42;\n");

        let db = root.join("guide-test.db");
        let store = Store::open(&db).unwrap();
        {
            let conn = store.connection();
            conn.execute_batch(
                "INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES \
                   (1, 'src/guide.ts', 'typescript', '2026-12-20T00:00:00.000Z', 1797940800000), \
                   (2, 'src/guide.test.ts', 'typescript', '2026-12-20T00:00:00.000Z', 1797926400000), \
                   (3, 'src/other.ts', 'typescript', '2026-01-01T00:00:00.000Z', 1797588000000); \
                 INSERT INTO symbols (id, file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) VALUES \
                   (1, 1, 'function:src/guide.ts:hello', 'hello', 'function', 0, 10, 1, 1), \
                   (2, 2, 'function:src/guide.test.ts:test', 'test', 'function', 0, 10, 1, 1), \
                   (3, 3, 'variable:src/other.ts:answer', 'answer', 'variable', 0, 10, 1, 1); \
                 INSERT INTO nodes (id, node_type, ref_id) VALUES \
                   (1, 'file', 1), (2, 'file', 2), (3, 'symbol', 1); \
                 INSERT INTO components (file_id, name, kind, framework) VALUES \
                   (1, 'HelloCard', 'component', 'vue'); \
                 INSERT INTO orm_models (file_id, name, orm) VALUES \
                   (3, 'Answer', 'mongoose');",
            )
            .unwrap();
            conn.execute(
                "UPDATE indexing_progress SET phase='completed', processed=3, total=3 WHERE pipeline='indexing'",
                [],
            )
            .unwrap();
            let et: i64 = conn
                .query_row(
                    "SELECT id FROM edge_types WHERE name = 'test_covers'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            conn.execute(
                "INSERT INTO edges (source_node_id, target_node_id, edge_type_id, resolved) \
                 VALUES (2, 1, ?1, 1), (2, 3, ?1, 1)",
                params![et],
            )
            .unwrap();
        }
        drop(store);

        let home = tmp.join("home");
        seed_decisions(&home, &root.to_string_lossy());
        let paths = Paths::with_home(home);
        (tmp, root, db, paths)
    }

    #[test]
    fn guide_reports_health_languages_frameworks_recent_and_suggestions() {
        let (_tmp, root, db, paths) = fixture();
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);

        assert_eq!(guide["schemaVersion"], 1);
        assert_eq!(guide["health"]["status"], "ready");
        assert_eq!(guide["health"]["files"], 3);
        assert_eq!(guide["health"]["symbols"], 3);
        assert_eq!(guide["health"]["testFiles"], 1);
        assert_eq!(guide["health"]["lastIndexedAt"], "2026-12-20T00:00:00.000Z");
        assert_eq!(guide["languages"][0]["name"], "typescript");
        assert_eq!(guide["languages"][0]["files"], 3);

        let fw_names: Vec<&str> = guide["frameworks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["name"].as_str())
            .collect();
        for expected in ["Vue", "Express", "Vitest", "Mongoose"] {
            assert!(
                fw_names.contains(&expected),
                "missing {expected}: {fw_names:?}"
            );
        }
        let vue_count = fw_names.iter().filter(|name| **name == "Vue").count();
        assert_eq!(vue_count, 1, "frameworks should dedupe: {fw_names:?}");

        assert_eq!(guide["recent"]["edits"][0]["path"], "src/guide.ts");
        assert_eq!(
            guide["recent"]["decisions"][0]["title"],
            "Guide decisions are read-only"
        );

        let task = &guide["suggest"]["task"];
        assert_eq!(task["files"][0], "src/guide.ts");
        assert!(task["title"].as_str().unwrap().contains("src/guide.ts"));
        let task_tests: Vec<&str> = task["tests"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(task_tests.contains(&"src/guide.test.ts"), "{task_tests:?}");
        assert_eq!(guide["suggest"]["files"][0]["path"], "src/guide.ts");
        assert_eq!(guide["suggest"]["tests"][0]["path"], "src/guide.test.ts");
        assert!(!guide["next"].as_array().unwrap().is_empty());
        assert_eq!(guide["receipts"]["readOnly"], true);
        assert_eq!(guide["receipts"]["testsRun"], false);
        assert_eq!(guide["receipts"]["modelsRun"], false);
        assert_eq!(guide["receipts"]["manifests"][0], "package.json");
        assert!(guide["receipts"]["indexDb"]
            .as_str()
            .unwrap()
            .ends_with("guide-test.db"));
    }

    #[test]
    fn guide_missing_index_still_guides_and_is_explicit() {
        let tmp = TempDir::new("guide-missing");
        let root = tmp.path().to_path_buf();
        write_file(&root, "package.json", r#"{"dependencies":{"vue":"^3"}}"#);
        let home = tmp.join("home");
        let paths = Paths::with_home(home);
        let db = tmp.join("missing.db");
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);

        assert_eq!(guide["health"]["status"], "missing");
        assert_eq!(guide["health"]["files"], 0);
        assert_eq!(guide["project"]["indexed"], false);
        assert!(guide["suggest"]["task"].is_null());
        assert!(guide["receipts"]["indexDb"].is_null());
        assert_eq!(guide["languages"][0]["inferred"], true);
        let next = guide["next"].as_array().unwrap();
        assert!(next
            .iter()
            .any(|s| s.as_str().unwrap().contains("trace index")));
        let fw_names: Vec<&str> = guide["frameworks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["name"].as_str())
            .collect();
        assert!(fw_names.contains(&"Vue"));
    }

    #[test]
    fn guide_markdown_is_compact_and_contains_sections() {
        let (_tmp, root, db, paths) = fixture();
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);
        let markdown = render_guide(&guide, false, false);

        for needle in [
            "# Project guide —",
            "Root:",
            "Index: ready",
            "Languages: typescript 3",
            "Frameworks:",
            "Recent edits:",
            "- src/guide.ts",
            "Recent decisions:",
            "Guide decisions are read-only",
            "Suggested task:",
            "Next steps:",
            "Read-only guide",
        ] {
            assert!(
                markdown.contains(needle),
                "missing {needle:?} in:\n{markdown}"
            );
        }
    }

    #[test]
    fn guide_compact_json_is_minified_and_token_bounded() {
        let (_tmp, root, db, paths) = fixture();
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);
        let pretty = render_guide(&guide, true, false);
        let compact = render_guide(&guide, true, true);
        let markdown = render_guide(&guide, false, false);

        assert!(compact.len() < pretty.len());
        assert!(!compact.contains('\n'));
        let parsed: Value = serde_json::from_str(&compact).unwrap();
        assert_eq!(parsed["health"]["status"], "ready");

        let compact_tokens = compact.len().div_ceil(4);
        let markdown_tokens = markdown.len().div_ceil(4);
        assert!(
            compact_tokens <= 800,
            "compact JSON grew to {compact_tokens} tokens"
        );
        assert!(
            markdown_tokens <= 400,
            "markdown grew to {markdown_tokens} tokens"
        );
    }

    #[test]
    fn test_path_helpers_match_common_conventions() {
        assert!(is_test_path("src/foo.test.ts"));
        assert!(is_test_path("src/foo.spec.ts"));
        assert!(is_test_path("src/__tests__/foo.ts"));
        assert!(is_test_path("tests/cli/foo.ts"));
        assert!(is_test_path("pkg/test_app.py"));
        assert!(is_test_path("pkg/app_test.py"));
        assert!(!is_test_path("src/guide.ts"));
        assert!(!is_test_path("src/contest/foo.ts"));
        assert!(test_matches_source("src/guide.ts", "src/guide.test.ts"));
        assert!(test_matches_source(
            "src/cli/guide.ts",
            "tests/cli/guide.test.ts"
        ));
        assert!(test_matches_source("pkg/app.py", "pkg/test_app.py"));
        assert!(test_matches_source(
            "src/user.service.ts",
            "src/user.service.test.ts"
        ));
        assert!(!test_matches_source(
            "src/guide.ts",
            "src/unrelated.test.ts"
        ));
    }

    fn seed_source_candidate(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES \
               (1, 'src/core.ts', 'typescript', '2026-01-01T00:00:00.000Z', 1000); \
             INSERT INTO symbols (id, file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) VALUES \
               (1, 1, 'function:src/core.ts:core', 'core', 'function', 0, 10, 1, 1);",
        )
        .unwrap();
    }

    #[test]
    fn guide_filters_test_and_excluded_files_before_candidate_cap() {
        let tmp = TempDir::new("guide-candidates");
        let root = tmp.path().to_path_buf();
        write_file(&root, "package.json", "{}");
        let db = root.join("crowded.db");
        let store = Store::open(&db).unwrap();
        {
            let conn = store.connection();
            seed_source_candidate(conn);
            for i in 0..130i64 {
                let id = i + 2;
                let path = if i % 3 == 0 {
                    format!("node_modules/pkg{i}/index.ts")
                } else {
                    format!("src/recent{i}.test.ts")
                };
                conn.execute(
                    "INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES \
                     (?1, ?2, 'typescript', '2026-12-20T00:00:00.000Z', ?3)",
                    params![id, path, 100_000 + i],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO symbols (id, file_id, symbol_id, name, kind, byte_start, byte_end, line_start, line_end) VALUES \
                     (?1, ?2, ?3, 'run', 'function', 0, 10, 1, 1)",
                    params![id, id, format!("function:{path}:run")],
                )
                .unwrap();
            }
        }
        drop(store);

        let paths = Paths::with_home(tmp.join("home"));
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);
        assert_eq!(guide["suggest"]["task"]["files"][0], "src/core.ts");
    }

    #[test]
    fn guide_caps_direct_edge_suggested_tests_at_five() {
        let tmp = TempDir::new("guide-cap-edges");
        let root = tmp.path().to_path_buf();
        write_file(&root, "package.json", "{}");
        let db = root.join("cap-edges.db");
        let store = Store::open(&db).unwrap();
        {
            let conn = store.connection();
            seed_source_candidate(conn);
            conn.execute(
                "INSERT INTO nodes (id, node_type, ref_id) VALUES (1, 'symbol', 1)",
                [],
            )
            .unwrap();
            let et: i64 = conn
                .query_row(
                    "SELECT id FROM edge_types WHERE name = 'test_covers'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            for i in 0..10i64 {
                let file_id = i + 2;
                conn.execute(
                    "INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES \
                     (?1, ?2, 'typescript', '2026-12-20T00:00:00.000Z', ?3)",
                    params![file_id, format!("tests/edge_{i}.test.ts"), 200_000 - i],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO nodes (id, node_type, ref_id) VALUES (?1, 'file', ?2)",
                    params![file_id, file_id],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO edges (source_node_id, target_node_id, edge_type_id, resolved) \
                     VALUES (?1, 1, ?2, 1)",
                    params![file_id, et],
                )
                .unwrap();
            }
        }
        drop(store);

        let paths = Paths::with_home(tmp.join("home"));
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);
        let task_tests = guide["suggest"]["task"]["tests"].as_array().unwrap();
        assert_eq!(task_tests.len(), MAX_SUGGESTED_TESTS);
        assert_eq!(guide["suggest"]["files"][0]["tests"], MAX_SUGGESTED_TESTS);
        assert!(guide["suggest"]["tests"].as_array().unwrap().len() <= MAX_SUGGESTED_TESTS);
    }

    #[test]
    fn guide_caps_filename_matched_suggested_tests_at_five() {
        let tmp = TempDir::new("guide-cap-names");
        let root = tmp.path().to_path_buf();
        write_file(&root, "package.json", "{}");
        let db = root.join("cap-names.db");
        let store = Store::open(&db).unwrap();
        {
            let conn = store.connection();
            seed_source_candidate(conn);
            for i in 0..7i64 {
                conn.execute(
                    "INSERT INTO files (id, path, language, indexed_at, mtime_ms) VALUES \
                     (?1, ?2, 'typescript', '2026-12-20T00:00:00.000Z', ?3)",
                    params![i + 2, format!("src/core.{i}.test.ts"), 5000 - i],
                )
                .unwrap();
            }
        }
        drop(store);

        let paths = Paths::with_home(tmp.join("home"));
        let now = parse_iso_ms("2026-12-23T00:00:00.000Z").unwrap();
        let guide = build_guide(&paths, &root, &db, now);
        let task_tests = guide["suggest"]["task"]["tests"].as_array().unwrap();
        assert_eq!(task_tests.len(), MAX_SUGGESTED_TESTS);
        assert_eq!(guide["suggest"]["files"][0]["tests"], MAX_SUGGESTED_TESTS);
    }
}
