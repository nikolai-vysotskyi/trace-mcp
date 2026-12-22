// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.
#![allow(clippy::regex_creation_in_loops)]

//! WP-E2 — TS/JS web ecosystem integrations (batch 2).
//!
//! Self-contained integration pass that runs after the core Pass-1 pipeline
//! and adds the framework/ORM/validation/state/routing graph on top of the
//! already-indexed TS/JS/Vue/GraphQL/Prisma files. Supports a project-wide pass
//! (`run_web_integrations`) and a dirty-set-scoped incremental pass
//! (`run_web_integrations_scoped`) that refreshes only affected files and
//! cross-file edge source scopes while producing the same graph.

pub mod graphql;
pub mod model;
pub mod nextjs;
pub mod nuxt;
pub mod orm;
pub mod persist;
pub mod project;
pub mod server;
pub mod state;
pub mod validation;
pub mod views;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use trace_core::{FileRow, Language, Result, SymbolRow, TraceError};
use trace_parse::util::sha256_hex;
use trace_store::Store;

use model::{FileExtraction, WebEdge};
use project::ProjectInfo;

/// Context handed to Pass-2 resolvers. Sources are read lazily per file and
/// dropped after each read; when `cache_paths` is `Some`, only paths in that set
/// (the bounded dirty/Pass-1 scope) are memoized and reused across Pass 1 and
/// Pass 2, so wide cross-file resolver scans never accumulate project text in
/// memory. `symbols_for` caches batched symbol lookups instead of per-file
/// queries.
pub struct ResolveCtx<'a> {
    pub store: &'a Store,
    pub files: &'a [FileRow],
    pub root: &'a Path,
    pub project: &'a ProjectInfo,
    cache_paths: Option<HashSet<String>>,
    sources: RefCell<HashMap<String, Option<String>>>,
    symbols: RefCell<HashMap<i64, Rc<Vec<SymbolRow>>>>,
}

impl<'a> ResolveCtx<'a> {
    pub fn new(
        store: &'a Store,
        files: &'a [FileRow],
        root: &'a Path,
        project: &'a ProjectInfo,
        cache_paths: Option<HashSet<String>>,
    ) -> Self {
        Self {
            store,
            files,
            root,
            project,
            cache_paths,
            sources: RefCell::new(HashMap::new()),
            symbols: RefCell::new(HashMap::new()),
        }
    }

    /// Read one repository-relative source file (memoized only when in `cache_paths`).
    pub fn read_source(&self, rel_path: &str) -> Option<String> {
        let Some(cacheable) = &self.cache_paths else {
            return read_source_disk(self.root, rel_path);
        };
        if !cacheable.contains(rel_path) {
            return read_source_disk(self.root, rel_path);
        }
        if let Some(hit) = self.sources.borrow().get(rel_path) {
            return hit.clone();
        }
        let value = read_source_disk(self.root, rel_path);
        self.sources
            .borrow_mut()
            .insert(rel_path.to_string(), value.clone());
        value
    }

    /// Preload symbols for `file_ids` in a batched query (skips already-cached).
    pub fn preload_symbols(&self, file_ids: &[i64]) {
        let missing: Vec<i64> = {
            let cache = self.symbols.borrow();
            let mut seen = HashSet::new();
            file_ids
                .iter()
                .copied()
                .filter(|id| !cache.contains_key(id) && seen.insert(*id))
                .collect()
        };
        if missing.is_empty() {
            return;
        }
        let mut loaded =
            persist::symbols_for_files(self.store.connection(), &missing).unwrap_or_default();
        let mut cache = self.symbols.borrow_mut();
        for id in missing {
            let syms = loaded.remove(&id).unwrap_or_default();
            cache.entry(id).or_insert_with(|| Rc::new(syms));
        }
    }

    /// Symbols of one file ordered like `Store::get_symbols_by_file`.
    pub fn symbols_for(&self, file_id: i64) -> Rc<Vec<SymbolRow>> {
        if let Some(hit) = self.symbols.borrow().get(&file_id) {
            return Rc::clone(hit);
        }
        self.preload_symbols(&[file_id]);
        self.symbols
            .borrow()
            .get(&file_id)
            .cloned()
            .unwrap_or_else(|| Rc::new(Vec::new()))
    }
}

fn read_source_disk(root: &Path, rel_path: &str) -> Option<String> {
    let bytes = std::fs::read(root.join(rel_path)).ok()?;
    String::from_utf8(bytes).ok()
}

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

/// Plugins already owned by WP-E's integration pass. WP-E2 skips duplicate
/// base Vue extraction in those projects while still contributing Nuxt extras.
#[derive(Debug, Clone, Copy)]
struct WpEOverlap {
    vue: bool,
}

impl WpEOverlap {
    fn detect(project: &ProjectInfo, files: &[FileRow]) -> Self {
        let has_vue_file = files.iter().any(|f| f.path.ends_with(".vue"));
        Self::from_has_vue_file(project, has_vue_file)
    }

    fn from_has_vue_file(project: &ProjectInfo, has_vue_file: bool) -> Self {
        let vue = project.any_runtime_dep(VUE_RUNTIME_PKGS)
            || (has_vue_file
                && (project.any_dep(VUE_RUNTIME_PKGS) || project.any_dep(VUE_TOOLING_PKGS)));
        Self { vue }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Detection {
    vue: bool,
    nextjs: bool,
    nuxt: bool,
    react: bool,
    inertia: bool,
    express: bool,
    hono: bool,
    fastify: bool,
    nestjs: bool,
    prisma: bool,
    drizzle: bool,
    typeorm: bool,
    sequelize: bool,
    mongoose: bool,
    graphql: bool,
    zod: bool,
    class_validator: bool,
    zustand_redux: bool,
    react_router: bool,
}

impl Detection {
    fn detect_with_vue(project: &ProjectInfo, has_vue_source_file: Option<bool>) -> Self {
        let vue_dep_signal = project.any_runtime_dep(VUE_RUNTIME_PKGS)
            || project.any_dep(VUE_RUNTIME_PKGS)
            || project.any_dep(VUE_TOOLING_PKGS);
        let has_vue_fs = || match has_vue_source_file {
            Some(v) => v,
            None => project.has_vue_source_file(),
        };
        let vue = project.any_runtime_dep(VUE_RUNTIME_PKGS)
            || (vue_dep_signal && has_vue_fs())
            || project.has_nova_components_dir();
        let gql_deps = [
            "graphql",
            "apollo-server",
            "@apollo/server",
            "type-graphql",
            "nexus",
            "pothos",
            "@pothos/core",
            "mercurius",
            "graphql-yoga",
        ];
        Self {
            vue,
            nextjs: project.dep("next"),
            nuxt: project.dep("nuxt") || project.exists("nuxt.config.ts"),
            react: project.dep("react") && !project.dep("next") && !project.dep("react-native"),
            inertia: project
                .composer_require
                .contains("inertiajs/inertia-laravel")
                || project.dep("@inertiajs/vue3")
                || project.dep("@inertiajs/react"),
            express: project.dep("express"),
            hono: project.dep("hono"),
            fastify: project.dep("fastify"),
            nestjs: project.dep("@nestjs/core"),
            prisma: project.dep("@prisma/client")
                || project.dep("prisma")
                || project.has_prisma_schema(),
            drizzle: project.dep("drizzle-orm"),
            typeorm: project.dep("typeorm"),
            sequelize: project.dep("sequelize") || project.dep("sequelize-typescript"),
            mongoose: project.dep("mongoose"),
            graphql: project.any_dep(&gql_deps) || project.has_top_level_graphql(),
            zod: project.dep("zod"),
            class_validator: project.dep("class-validator"),
            zustand_redux: project.dep("zustand")
                || project.dep("@reduxjs/toolkit")
                || project.dep("redux-toolkit"),
            react_router: project.any_dep(&[
                "react-router",
                "react-router-dom",
                "react-router-native",
                "@remix-run/react",
            ]),
        }
    }

    fn any(&self) -> bool {
        self.vue
            || self.nextjs
            || self.nuxt
            || self.react
            || self.inertia
            || self.express
            || self.hono
            || self.fastify
            || self.nestjs
            || self.prisma
            || self.drizzle
            || self.typeorm
            || self.sequelize
            || self.mongoose
            || self.graphql
            || self.zod
            || self.class_validator
            || self.zustand_redux
            || self.react_router
    }

    fn needs_pass2_resolvers(&self, wp_e: WpEOverlap) -> bool {
        (self.vue && (!wp_e.vue || self.nuxt))
            || self.nextjs
            || self.nuxt
            || self.inertia
            || self.nestjs
            || self.class_validator
    }
}

fn vue_component_name(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".vue")
        .to_string()
}

fn has_content(extraction: &FileExtraction) -> bool {
    extraction.framework_role.is_some()
        || !extraction.routes.is_empty()
        || !extraction.components.is_empty()
        || !extraction.migrations.is_empty()
        || !extraction.orm_models.is_empty()
        || !extraction.orm_associations.is_empty()
        || !extraction.symbols.is_empty()
        || !extraction.edges.is_empty()
}

const FINGERPRINT_KEY: &str = "web_integrations_fingerprint";
const SCOPE_CTX_KEY: &str = "web_integrations_scope_ctx";

/// Static portion of `detection_fingerprint` (everything except the
/// filesystem-walked `has_vue_source_file` flag). Editing non-config source
/// files leaves this unchanged and is cheap to verify without walking `.vue`s.
fn static_fingerprint_buf(root: &Path, project: &ProjectInfo) -> Vec<u8> {
    let mut buf: Vec<u8> = Vec::new();
    for rel in [
        "package.json",
        "composer.json",
        "nuxt.config.ts",
        "prisma/schema.prisma",
        "schema.prisma",
    ] {
        buf.extend_from_slice(rel.as_bytes());
        buf.push(0);
        match std::fs::read(root.join(rel)) {
            Ok(bytes) => {
                buf.push(1);
                buf.extend_from_slice(&bytes);
            }
            Err(_) => buf.push(0),
        }
        buf.push(0xff);
    }
    let mut entries: Vec<String> = project.root_entries.iter().cloned().collect();
    entries.sort();
    for entry in entries {
        buf.extend_from_slice(entry.as_bytes());
        buf.push(0);
    }
    buf.push(0xff);
    for rel in ["app/pages", "nova-components"] {
        buf.extend_from_slice(rel.as_bytes());
        buf.push(if root.join(rel).is_dir() { 1 } else { 0 });
    }
    buf
}

fn static_fingerprint(root: &Path, project: &ProjectInfo) -> String {
    sha256_hex(&static_fingerprint_buf(root, project))
}

fn detection_fingerprint_with_vue(
    root: &Path,
    project: &ProjectInfo,
    has_vue_source_file: bool,
) -> String {
    let mut buf = static_fingerprint_buf(root, project);
    buf.push(if has_vue_source_file { 1 } else { 0 });
    sha256_hex(&buf)
}

/// Stable hash of every project input that affects framework detection
/// (`package.json`/`composer.json` contents, root entries, config/schema file
/// contents, structural directories and whether any `.vue` source exists).
/// Manifest-only edits therefore invalidate an otherwise unchanged index.
fn detection_fingerprint(root: &Path, project: &ProjectInfo) -> String {
    detection_fingerprint_with_vue(root, project, project.has_vue_source_file())
}

fn read_fingerprint(store: &Store) -> Result<Option<String>> {
    store
        .connection()
        .query_row(
            "SELECT value FROM repo_metadata WHERE key = ?1",
            [FINGERPRINT_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(TraceError::db)
}

fn write_fingerprint_conn(conn: &Connection, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => {
            conn.execute(
                "INSERT OR REPLACE INTO repo_metadata (key, value) VALUES (?1, ?2)",
                params![FINGERPRINT_KEY, value],
            )
            .map_err(TraceError::db)?;
        }
        None => {
            conn.execute(
                "DELETE FROM repo_metadata WHERE key = ?1",
                [FINGERPRINT_KEY],
            )
            .map_err(TraceError::db)?;
        }
    }
    Ok(())
}

fn write_kv_conn(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO repo_metadata (key, value) VALUES (?1, ?2)",
        params![key, value],
    )
    .map_err(TraceError::db)?;
    Ok(())
}

fn delete_kv_conn(conn: &Connection, key: &str) -> Result<()> {
    conn.execute("DELETE FROM repo_metadata WHERE key = ?1", [key])
        .map_err(TraceError::db)?;
    Ok(())
}

fn read_scope_ctx(store: &Store) -> Result<Option<ScopeContext>> {
    let raw: Option<String> = store
        .connection()
        .query_row(
            "SELECT value FROM repo_metadata WHERE key = ?1",
            [SCOPE_CTX_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(TraceError::db)?;
    Ok(raw.and_then(|s| serde_json::from_str::<ScopeContext>(&s).ok()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScopeContext {
    static_fingerprint: String,
    has_vue_source_file: bool,
    wp_e_vue: bool,
    nuxt_src: String,
    detection: Detection,
}

/// True when detection inputs changed since the last successful integration
/// pass (or when no successful pass is recorded). Lets the pipeline trigger the
/// pass for manifest-only edits that produce no indexed-file changes.
pub fn detection_inputs_changed(root: &Path, store: &Store) -> Result<bool> {
    let project = ProjectInfo::load(root);
    let current = detection_fingerprint(root, &project);
    Ok(read_fingerprint(store)?.as_deref() != Some(current.as_str()))
}

/// Extract Pass-1 web facts for one file. `vue_class_meta` is the metadata JSON
/// of the file's first `class` symbol (from the already-persisted parser
/// symbols), used for the Vue SFC language-plugin component row.
fn extract_pass1_file(
    file: &FileRow,
    source: &str,
    nuxt_src: &str,
    detection: &Detection,
    wp_e: WpEOverlap,
    vue_class_meta: Option<&Value>,
) -> (FileExtraction, bool) {
    let Some(language) = file.language.as_deref().and_then(Language::from_name) else {
        return (FileExtraction::default(), false);
    };

    let mut extraction = FileExtraction::default();
    let mut touch = false;

    // Vue SFC language-plugin component rows (the TS VueLanguagePlugin
    // returns a `RawComponent` alongside its symbols; the Rust parse
    // contract only carries symbols, so emit the component row here).
    if language == Language::Vue && !wp_e.vue {
        if let Some(meta_val) = vue_class_meta {
            let meta = meta_val;
            let array_of = |key: &str| -> Vec<Value> {
                meta.get(key)
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default()
            };
            let props = array_of("props");
            let emits = array_of("emits");
            let composables = array_of("composables");
            let props_obj = if props.is_empty() {
                None
            } else {
                let mut map = serde_json::Map::new();
                for p in &props {
                    if let Some(name) = p.as_str() {
                        map.insert(name.to_string(), serde_json::json!({ "type": "unknown" }));
                    }
                }
                Some(Value::Object(map))
            };
            extraction.components.push(model::WebComponent {
                name: vue_component_name(&file.path),
                kind: "component".into(),
                props: props_obj,
                emits: if emits.is_empty() {
                    None
                } else {
                    Some(Value::Array(emits))
                },
                slots: None,
                composables: if composables.is_empty() {
                    None
                } else {
                    Some(Value::Array(composables))
                },
                framework: "vue".into(),
            });
            touch = true;
        }
    }

    // Priority order mirrors the TS manifest priorities (lower first).
    if detection.vue && !wp_e.vue {
        let e = views::extract_vue_framework(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.nextjs {
        let e = nextjs::extract_nextjs(&file.path, source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.nuxt {
        let e = nuxt::extract_nuxt(&file.path, nuxt_src);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.react {
        let e = views::extract_react(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.inertia {
        let e = views::extract_inertia(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.express {
        let e = server::extract_express(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.hono {
        let e = server::extract_hono(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.fastify {
        let e = server::extract_fastify(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.nestjs {
        let e = server::extract_nestjs(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.prisma {
        let e = orm::extract_prisma(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.drizzle {
        let e = orm::extract_drizzle(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.typeorm {
        let e = orm::extract_typeorm(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.sequelize {
        let e = orm::extract_sequelize(source, &file.path, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.mongoose {
        let e = orm::extract_mongoose(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.class_validator {
        let e = validation::extract_class_validator(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.zod {
        let e = validation::extract_zod(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.zustand_redux {
        let e = state::extract_zustand_redux(source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.graphql {
        let e = graphql::extract_graphql(&file.path, source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }
    if detection.react_router {
        let e = views::extract_react_router(&file.path, source, language);
        touch |= has_content(&e);
        extraction.merge(e);
    }

    (extraction, touch)
}

/// First `kind = 'class'` symbol metadata per file id (insertion `id` order
/// matches parser symbol order), for Vue SFC component rows.
fn first_class_meta_by_file(conn: &Connection, file_ids: &[i64]) -> Result<HashMap<i64, Value>> {
    let mut out: HashMap<i64, Value> = HashMap::new();
    for chunk in file_ids.chunks(900) {
        if chunk.is_empty() {
            continue;
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT s.file_id, s.metadata FROM symbols s \
             WHERE s.kind = 'class' AND s.file_id IN ({placeholders}) \
             ORDER BY s.id"
        );
        let mut stmt = conn.prepare(&sql).map_err(TraceError::db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(TraceError::db)?;
        for row in rows {
            let (fid, raw_meta) = row.map_err(TraceError::db)?;
            if out.contains_key(&fid) {
                continue;
            }
            let val = raw_meta
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or(Value::Null);
            out.insert(fid, val);
        }
    }
    Ok(out)
}

fn base_symbol_ids_for_file(conn: &Connection, file_id: i64) -> Result<HashSet<String>> {
    let mut stmt = conn
        .prepare_cached("SELECT symbol_id FROM symbols WHERE file_id = ?1")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([file_id], |row| row.get::<_, String>(0))
        .map_err(TraceError::db)?;
    let mut out = HashSet::new();
    for row in rows {
        out.insert(row.map_err(TraceError::db)?);
    }
    Ok(out)
}

/// Pass 1 over `pass1_files` (must be sorted by repo-relative path): read,
/// extract, persist if touched, and return the Pass-1 `WebEdge`s.
#[allow(clippy::too_many_arguments)]
fn run_pass1_for_files(
    conn: &Connection,
    ctx: &ResolveCtx<'_>,
    pass1_files: &[FileRow],
    nuxt_src: &str,
    detection: &Detection,
    wp_e: WpEOverlap,
) -> Result<Vec<WebEdge>> {
    let needs_extraction = detection.any()
        || pass1_files
            .iter()
            .any(|f| f.language.as_deref() == Some("vue"));
    if !needs_extraction {
        return Ok(Vec::new());
    }

    let vue_meta = if !wp_e.vue {
        let ids: Vec<i64> = pass1_files
            .iter()
            .filter(|f| f.language.as_deref() == Some("vue"))
            .map(|f| f.id)
            .collect();
        first_class_meta_by_file(conn, &ids)?
    } else {
        HashMap::new()
    };

    let mut edges = Vec::new();
    for file in pass1_files {
        let Some(source) = ctx.read_source(&file.path) else {
            continue;
        };
        let source_str = source.as_str();
        let (extraction, touch) = extract_pass1_file(
            file,
            source_str,
            nuxt_src,
            detection,
            wp_e,
            vue_meta.get(&file.id),
        );
        if !touch {
            continue;
        }
        let base_ids = if extraction.symbols.is_empty() {
            HashSet::new()
        } else {
            base_symbol_ids_for_file(conn, file.id)?
        };
        persist::persist_file_conn(conn, file, &extraction, &base_ids, source_str)?;
        edges.extend(extraction.edges);
    }
    Ok(edges)
}

/// Run the web integration pass: Pass 1 extraction/persistence for every
/// indexed file, then Pass 2 cross-file edge resolution.
///
/// Runs inside one SQLite transaction; the completion fingerprint is
/// invalidated beforehand so an interrupted or failed pass is always retried.
///
/// Returns the number of newly-inserted integration edges.
pub fn run_web_integrations(root: &Path, store: &Store) -> Result<usize> {
    let project = ProjectInfo::load(root);
    let has_vue_source_file = project.has_vue_source_file();
    let detection = Detection::detect_with_vue(&project, Some(has_vue_source_file));
    let current_fingerprint = detection_fingerprint_with_vue(root, &project, has_vue_source_file);
    let files = store.list_files()?;
    let wp_e = WpEOverlap::detect(&project, &files);

    // Invalidate the completion markers before any mutation so a failed pass
    // (or an interrupted cleanup) is always retried by the next index run.
    {
        let conn = store.connection();
        write_fingerprint_conn(conn, None)?;
        delete_kv_conn(conn, SCOPE_CTX_KEY)?;
    }

    let nuxt_src = nuxt::src_dir(&project);
    let needs_pass2_files = detection.needs_pass2_resolvers(wp_e);
    let empty_files: Vec<FileRow> = Vec::new();
    let ctx_files: &[FileRow] = if needs_pass2_files {
        &files
    } else {
        &empty_files
    };
    let ctx = ResolveCtx::new(store, ctx_files, root, &project, None);

    let conn = store.connection();
    let tx = conn.unchecked_transaction().map_err(TraceError::db)?;

    persist::ensure_web_schema_conn(&tx)?;
    persist::cleanup_web_edges_conn(&tx, None)?;
    persist::cleanup_web_files_conn(&tx, wp_e.vue, &files)?;

    let mut edges: Vec<WebEdge> =
        run_pass1_for_files(&tx, &ctx, &files, nuxt_src, &detection, wp_e)?;

    if needs_pass2_files {
        // Priority order mirrors the TS manifest priorities so duplicate edges
        // (e.g. Vue framework + Nuxt `renders_component`) keep the earlier
        // plugin's metadata under `INSERT OR IGNORE`.
        if detection.vue {
            if !wp_e.vue {
                edges.extend(views::resolve_vue_scoped(&ctx, true, None, None));
            } else if detection.nuxt {
                edges.extend(views::resolve_vue_scoped(&ctx, false, None, None));
            }
        }
        if detection.nextjs {
            edges.extend(nextjs::resolve_nextjs_scoped(&ctx, None));
        }
        if detection.nuxt {
            edges.extend(nuxt::resolve_nuxt_scoped(
                &ctx,
                nuxt_src,
                !wp_e.vue,
                &nuxt::NuxtScope::all(),
                None,
            ));
        }
        if detection.inertia {
            edges.extend(views::resolve_inertia_scoped(&ctx, None));
        }
        if detection.nestjs {
            edges.extend(server::resolve_nestjs_scoped(&ctx, None, None));
        }
        if detection.class_validator {
            edges.extend(validation::resolve_class_validator_scoped(&ctx, None, None));
        }
    }

    // ORM association edges are always derived from the database rows (the TS
    // pipeline runs this resolver unconditionally in Pass 2b); no sources are
    // needed here.
    edges.extend(persist::orm_association_edges_conn(&tx)?);

    let inserted = persist::insert_edges_conn(&tx, &edges)?;

    let ctx_json = serde_json::to_string(&ScopeContext {
        static_fingerprint: static_fingerprint(root, &project),
        has_vue_source_file,
        wp_e_vue: wp_e.vue,
        nuxt_src: nuxt_src.to_string(),
        detection: detection.clone(),
    })
    .map_err(|e| TraceError::InvalidInput(e.to_string()))?;
    write_kv_conn(&tx, SCOPE_CTX_KEY, &ctx_json)?;
    write_fingerprint_conn(&tx, Some(&current_fingerprint))?;

    tx.commit().map_err(TraceError::db)?;
    Ok(inserted)
}

enum EdgeDelete {
    Types(Vec<&'static str>),
    WebTypes(Vec<&'static str>),
    FileSources(Vec<&'static str>, Vec<i64>),
    SymbolSources(Vec<&'static str>, Vec<i64>),
}

fn apply_edge_deletes(conn: &Connection, deletes: &[EdgeDelete]) -> Result<()> {
    for d in deletes {
        match d {
            EdgeDelete::Types(names) => persist::delete_edge_types_named_conn(conn, names)?,
            EdgeDelete::WebTypes(names) => persist::cleanup_web_edges_conn(conn, Some(names))?,
            EdgeDelete::FileSources(names, ids) => persist::delete_edges_by_source_files_conn(
                conn,
                names,
                persist::SourceNodeKind::File,
                ids,
            )?,
            EdgeDelete::SymbolSources(names, ids) => persist::delete_edges_by_source_files_conn(
                conn,
                names,
                persist::SourceNodeKind::Symbol,
                ids,
            )?,
        }
    }
    Ok(())
}

const NEXT_SYMBOL_EDGE_TYPES: &[&str] = &[
    "next_renders_page",
    "next_renders_loading",
    "next_renders_error",
    "next_renders_not_found",
    "next_parallel_slot",
    "next_intercepting",
    "next_template",
    "next_data_fetching",
];

/// Dirty-set-scoped web integration pass for `index_paths`.
///
/// When project detection inputs (`package.json`, config/schema files, root
/// entries, `.vue` presence, WP-E Vue overlap) are unchanged since the last
/// successful pass, refreshes Pass-1 facts only for dirty files and current ORM
/// owner files and recomputes only affected Pass-2 source scopes. Falls back to
/// the full pass whenever the gate cannot prove equivalence.
pub fn run_web_integrations_scoped(
    root: &Path,
    store: &Store,
    dirty_paths: &[String],
) -> Result<usize> {
    let Some(prev_ctx) = read_scope_ctx(store)? else {
        return run_web_integrations(root, store);
    };
    if read_fingerprint(store)?.is_none() {
        return run_web_integrations(root, store);
    }

    let project = ProjectInfo::load(root);
    let current_static = static_fingerprint(root, &project);
    if current_static != prev_ctx.static_fingerprint {
        return run_web_integrations(root, store);
    }
    let nuxt_src = nuxt::src_dir(&project);
    if nuxt_src != prev_ctx.nuxt_src {
        return run_web_integrations(root, store);
    }

    let vue_dirty = dirty_paths.iter().any(|p| p.ends_with(".vue"));
    let has_vue_source_file = if vue_dirty {
        project.has_vue_source_file()
    } else {
        prev_ctx.has_vue_source_file
    };
    let detection = Detection::detect_with_vue(&project, Some(has_vue_source_file));
    if detection != prev_ctx.detection {
        return run_web_integrations(root, store);
    }

    let conn = store.connection();
    let wp_e_vue = if vue_dirty {
        let has_indexed_vue: bool = conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM files WHERE substr(path, -4) = '.vue')")
            .map_err(TraceError::db)?
            .query_row([], |row| row.get::<_, i64>(0))
            .map_err(TraceError::db)?
            != 0;
        WpEOverlap::from_has_vue_file(&project, has_indexed_vue).vue
    } else {
        prev_ctx.wp_e_vue
    };
    if wp_e_vue != prev_ctx.wp_e_vue {
        return run_web_integrations(root, store);
    }
    let wp_e = WpEOverlap { vue: wp_e_vue };

    let dirty_paths_vec: Vec<String> = dirty_paths.to_vec();
    let mut dirty_map = store.get_files_by_paths(&dirty_paths_vec)?;
    let mut dirty_files: Vec<FileRow> = dirty_map.drain().map(|(_, f)| f).collect();
    dirty_files.sort_by(|a, b| a.path.cmp(&b.path));
    let dirty_ids: HashSet<i64> = dirty_files.iter().map(|f| f.id).collect();

    let orm_owner_ids = persist::orm_owner_file_ids(conn)?;
    let mut c_id_set = dirty_ids.clone();
    c_id_set.extend(orm_owner_ids.iter().copied());

    // Bounded scope guard: very large dirty sets or ORM-wide churn run the full pass.
    if dirty_paths.len() > 256 || c_id_set.len() > 512 {
        return run_web_integrations(root, store);
    }

    let c_ids_vec: Vec<i64> = c_id_set.iter().copied().collect();
    let mut c_files: Vec<FileRow> = store.get_files_by_ids(&c_ids_vec)?.into_values().collect();
    c_files.sort_by(|a, b| a.path.cmp(&b.path));

    let needs_pass2_files = detection.needs_pass2_resolvers(wp_e);
    let files: Vec<FileRow> = if needs_pass2_files {
        store.list_files()?
    } else {
        Vec::new()
    };

    // Invalidate completion markers in autocommit BEFORE any mutation: if this
    // transaction fails and rolls back, core `index_paths` changes to dirty
    // files are already committed without their web repair, so the next run
    // must fall back to a full rebuild (both `index_repository` and scoped
    // `index_paths` check `FINGERPRINT_KEY` and rebuild when it is missing).
    write_fingerprint_conn(conn, None)?;
    delete_kv_conn(conn, SCOPE_CTX_KEY)?;

    let tx = conn.unchecked_transaction().map_err(TraceError::db)?;

    persist::ensure_web_schema_conn(&tx)?;
    // Clean Pass-1 entities for C before any Pass-1 insertion (mirrors
    // project-wide cleanup followed by Pass 1, keeping ORM lookup order exact).
    persist::cleanup_web_files_conn(&tx, wp_e.vue, &c_files)?;

    let cache_paths: HashSet<String> = c_files.iter().map(|f| f.path.clone()).collect();
    let ctx = ResolveCtx::new(store, &files, root, &project, Some(cache_paths));
    let pass1_edges = run_pass1_for_files(&tx, &ctx, &c_files, nuxt_src, &detection, wp_e)?;

    let mut pass2_edges: Vec<WebEdge> = Vec::new();
    let mut deletes: Vec<EdgeDelete> = Vec::new();

    // 1. Vue framework / extras.
    if detection.vue && (!wp_e.vue || detection.nuxt) {
        let include_component_edges = !wp_e.vue;
        if include_component_edges {
            deletes.push(EdgeDelete::WebTypes(vec!["uses_composable"]));
        }

        // `references_component` depends on global distinctive component maps
        // (recompute all sources when `.vue` files or Nuxt component config
        // changed), otherwise only on the dirty sources' own text.
        let ref_all = dirty_paths.iter().any(|rel| {
            rel.ends_with(".vue")
                || matches!(
                    rel.rsplit('/').next().unwrap_or(rel.as_str()),
                    "nuxt.config.ts" | "nuxt.config.js" | "nuxt.config.mjs"
                )
        });
        let ref_scope_set: Option<HashSet<i64>> = if ref_all {
            deletes.push(EdgeDelete::Types(vec!["references_component"]));
            None
        } else {
            let ids: Vec<i64> = dirty_files
                .iter()
                .filter(|f| {
                    matches!(
                        f.language.as_deref(),
                        Some("typescript") | Some("javascript") | Some("vue")
                    )
                })
                .map(|f| f.id)
                .collect();
            deletes.push(EdgeDelete::FileSources(
                vec!["references_component"],
                ids.clone(),
            ));
            Some(ids.into_iter().collect())
        };

        // `nuxt_entry_point` sources are `.vue` file nodes (self-contained).
        let entry_ids: Vec<i64> = dirty_files
            .iter()
            .filter(|f| f.path.ends_with(".vue"))
            .map(|f| f.id)
            .collect();
        deletes.push(EdgeDelete::FileSources(
            vec!["nuxt_entry_point"],
            entry_ids.clone(),
        ));
        let entry_set: HashSet<i64> = entry_ids.into_iter().collect();

        pass2_edges.extend(views::resolve_vue_scoped(
            &ctx,
            include_component_edges,
            ref_scope_set.as_ref(),
            Some(&entry_set),
        ));
    }

    // Shared `renders_component`: emit all `.vue` sources from each active
    // emitter in baseline priority order and replace all non-WP-E rows once.
    if !wp_e.vue && (detection.vue || detection.nuxt) {
        deletes.push(EdgeDelete::WebTypes(vec!["renders_component"]));
    }

    // 2. Next.js.
    if detection.nextjs {
        match nextjs::nextjs_source_scope(&files, dirty_paths, &dirty_ids) {
            None => {
                // App Router layout add/remove/change can re-route parallel-slot
                // and layout/page edges globally; recompute all Next.js edges.
                let mut all_next: Vec<&'static str> = vec!["next_entry_point"];
                all_next.extend_from_slice(NEXT_SYMBOL_EDGE_TYPES);
                deletes.push(EdgeDelete::Types(all_next));
                pass2_edges.extend(nextjs::resolve_nextjs_scoped(&ctx, None));
            }
            Some(next_scope) => {
                let mut next_ids: Vec<i64> = next_scope.iter().copied().collect();
                next_ids.sort_unstable();
                deletes.push(EdgeDelete::FileSources(
                    vec!["next_entry_point"],
                    next_ids.clone(),
                ));
                deletes.push(EdgeDelete::SymbolSources(
                    NEXT_SYMBOL_EDGE_TYPES.to_vec(),
                    next_ids,
                ));
                pass2_edges.extend(nextjs::resolve_nextjs_scoped(&ctx, Some(&next_scope)));
            }
        }
    }

    // 3. Nuxt.
    if detection.nuxt {
        let nuxt_scope = nuxt::nuxt_scope_plan(&files, nuxt_src, dirty_paths, &dirty_ids);

        match &nuxt_scope.auto_sources {
            None => deletes.push(EdgeDelete::Types(vec![
                "nuxt_auto_imports",
                "nuxt_shared_import",
            ])),
            Some(ids) => {
                let mut v: Vec<i64> = ids.iter().copied().collect();
                v.sort_unstable();
                deletes.push(EdgeDelete::SymbolSources(
                    vec!["nuxt_auto_imports", "nuxt_shared_import"],
                    v,
                ));
            }
        }
        match &nuxt_scope.meta_pages {
            None => deletes.push(EdgeDelete::Types(vec![
                "nuxt_uses_middleware",
                "nuxt_uses_layout",
            ])),
            Some(ids) => {
                let mut v: Vec<i64> = ids.iter().copied().collect();
                v.sort_unstable();
                deletes.push(EdgeDelete::FileSources(
                    vec!["nuxt_uses_middleware", "nuxt_uses_layout"],
                    v,
                ));
            }
        }
        if nuxt_scope.global_mw {
            deletes.push(EdgeDelete::Types(vec!["nuxt_global_middleware"]));
        }
        if nuxt_scope.plugins {
            deletes.push(EdgeDelete::Types(vec!["nuxt_plugin_registered"]));
        }

        let mut extra_api_hits: Option<HashSet<i64>> = None;
        if nuxt_scope.touch_server_edges {
            match &nuxt_scope.api_callers {
                None => {
                    deletes.push(EdgeDelete::Types(vec!["api_calls", "nuxt_server_route"]));
                }
                Some(caller_ids) => {
                    let mut v: Vec<i64> = caller_ids.iter().copied().collect();
                    v.sort_unstable();
                    // Read surviving `api_calls` outside our caller scope before
                    // applying deletions below.
                    extra_api_hits = Some(persist::api_call_target_file_ids_except(&tx, &v)?);
                    deletes.push(EdgeDelete::FileSources(vec!["api_calls"], v));
                    deletes.push(EdgeDelete::Types(vec!["nuxt_server_route"]));
                }
            }
        }

        pass2_edges.extend(nuxt::resolve_nuxt_scoped(
            &ctx,
            nuxt_src,
            !wp_e.vue,
            &nuxt_scope,
            extra_api_hits.as_ref(),
        ));
    }

    // 4. Inertia (sources are PHP symbols; page targets from `.vue` files).
    if detection.inertia {
        let any_vue_dirty = dirty_paths.iter().any(|rel| rel.ends_with(".vue"));
        let php_source_ids: Vec<i64> = if any_vue_dirty {
            files
                .iter()
                .filter(|f| f.language.as_deref() == Some("php"))
                .map(|f| f.id)
                .collect()
        } else {
            dirty_files
                .iter()
                .filter(|f| f.language.as_deref() == Some("php"))
                .map(|f| f.id)
                .collect()
        };
        let php_scope: HashSet<i64> = php_source_ids.iter().copied().collect();
        deletes.push(EdgeDelete::SymbolSources(
            vec!["inertia_renders", "passes_props"],
            php_source_ids,
        ));
        pass2_edges.extend(views::resolve_inertia_scoped(&ctx, Some(&php_scope)));
    }

    // 5. NestJS (cross-file DI/module targets are global; self-loops per file).
    if detection.nestjs {
        let self_ids: Vec<i64> = dirty_files
            .iter()
            .filter(|f| f.language.as_deref() == Some("typescript"))
            .map(|f| f.id)
            .collect();
        let self_scope: HashSet<i64> = self_ids.iter().copied().collect();
        deletes.push(EdgeDelete::Types(vec![
            "nest_module_imports",
            "nest_provides",
            "nest_injects",
        ]));
        deletes.push(EdgeDelete::SymbolSources(
            vec![
                "nest_gateway_event",
                "nest_message_pattern",
                "nest_event_pattern",
            ],
            self_ids,
        ));
        pass2_edges.extend(server::resolve_nestjs_scoped(&ctx, None, Some(&self_scope)));
    }

    // 6. class-validator (only TS/JS files participate in sources and targets).
    if detection.class_validator {
        let dirty_tsjs: Vec<i64> = dirty_files
            .iter()
            .filter(|f| {
                matches!(
                    f.language.as_deref(),
                    Some("typescript") | Some("javascript")
                )
            })
            .map(|f| f.id)
            .collect();
        if !dirty_tsjs.is_empty() {
            let all_tsjs: Vec<i64> = files
                .iter()
                .filter(|f| {
                    matches!(
                        f.language.as_deref(),
                        Some("typescript") | Some("javascript")
                    )
                })
                .map(|f| f.id)
                .collect();
            let cross_set: HashSet<i64> = all_tsjs.into_iter().collect();
            let field_set: HashSet<i64> = dirty_tsjs.iter().copied().collect();
            deletes.push(EdgeDelete::Types(vec!["class_validator_nested"]));
            deletes.push(EdgeDelete::SymbolSources(
                vec!["class_validator_field"],
                dirty_tsjs,
            ));
            pass2_edges.extend(validation::resolve_class_validator_scoped(
                &ctx,
                Some(&cross_set),
                Some(&field_set),
            ));
        }
    }

    // Apply all scoped Pass-2 deletions before inserting fresh edges so
    // `INSERT OR IGNORE` priority order in `edges` matches a full pass.
    apply_edge_deletes(&tx, &deletes)?;

    // ORM association graph edges (derived from stored associations).
    {
        // Remove previously emitted ORM relation edges so model-id remaps or
        // cross-file `stored_target_id` changes cannot leave stale edges.
        let mut orm_edge_type_names: Vec<String> = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT DISTINCT sm.orm, a.kind FROM orm_associations a \
                     JOIN orm_models sm ON sm.id = a.source_model_id",
                )
                .map_err(TraceError::db)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(TraceError::db)?;
            for row in rows {
                let (orm, kind) = row.map_err(TraceError::db)?;
                orm_edge_type_names.push(persist::orm_edge_type(&orm, &kind));
            }
        }
        orm_edge_type_names.sort_unstable();
        orm_edge_type_names.dedup();
        if !orm_edge_type_names.is_empty() {
            let names_ref: Vec<&str> = orm_edge_type_names.iter().map(String::as_str).collect();
            persist::delete_edge_types_named_conn(&tx, &names_ref)?;
        }
    }
    pass2_edges.extend(persist::orm_association_edges_conn(&tx)?);

    let mut all_edges = pass1_edges;
    all_edges.extend(pass2_edges);
    let inserted = persist::insert_edges_conn(&tx, &all_edges)?;

    // Persist updated scope context; refresh the full fingerprint only when
    // `.vue` or top-level entries could have changed its non-static inputs.
    let ctx_json = serde_json::to_string(&ScopeContext {
        static_fingerprint: current_static,
        has_vue_source_file,
        wp_e_vue,
        nuxt_src: nuxt_src.to_string(),
        detection: detection.clone(),
    })
    .map_err(|e| TraceError::InvalidInput(e.to_string()))?;
    write_kv_conn(&tx, SCOPE_CTX_KEY, &ctx_json)?;

    // Always restore `FINGERPRINT_KEY` inside the transaction (it was cleared
    // in autocommit before BEGIN); equals the prior fingerprint when inputs
    // were unchanged and refreshes it on `.vue` / top-level entry changes.
    let fp = detection_fingerprint_with_vue(root, &project, has_vue_source_file);
    write_fingerprint_conn(&tx, Some(&fp))?;

    tx.commit().map_err(TraceError::db)?;
    Ok(inserted)
}

/// Semantic version of the integration module for diagnostics.
pub fn module_version() -> &'static str {
    "web-integrations-1.0.0"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_source_cache_only_memoizes_allowlisted_paths() {
        let tmp = trace_testkit::TempDir::new("web-ctx-cache-test");
        trace_testkit::write_file(tmp.path(), "a.ts", "export const a = 1;\n");
        trace_testkit::write_file(tmp.path(), "b.ts", "export const b = 2;\n");
        let store = Store::open_in_memory().unwrap();
        let project = ProjectInfo::load(tmp.path());

        let allow: HashSet<String> = ["a.ts".to_string()].into_iter().collect();
        let ctx = ResolveCtx::new(&store, &[], tmp.path(), &project, Some(allow));
        for _ in 0..3 {
            assert!(ctx.read_source("b.ts").is_some());
        }
        assert!(
            ctx.sources.borrow().is_empty(),
            "non-allowlisted sources must never be cached"
        );
        assert!(ctx.read_source("a.ts").is_some());
        assert_eq!(ctx.sources.borrow().len(), 1);

        let uncached = ResolveCtx::new(&store, &[], tmp.path(), &project, None);
        assert!(uncached.read_source("a.ts").is_some());
        assert!(uncached.sources.borrow().is_empty());
    }
}
