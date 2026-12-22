// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.
#![allow(clippy::regex_creation_in_loops)]

//! WP-E2 — TS/JS web ecosystem integrations (batch 2).
//!
//! Self-contained integration pass that runs after the core Pass-1 pipeline
//! and adds the framework/ORM/validation/state/routing graph on top of the
//! already-indexed TS/JS/Vue/GraphQL/Prisma files. It is intentionally kept
//! out of `trace-index/src/resolvers*` / `pipeline`'s existing modules so the
//! WP-E worker can land its own resolvers independently; the only shared
//! edit points are the module declaration and the single call in
//! `pipeline::index_repository`.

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

use std::collections::HashSet;
use std::path::Path;

use rusqlite::OptionalExtension;
use serde_json::Value;
use trace_core::{FileRow, Language, Result};
use trace_parse::util::sha256_hex;
use trace_parse::ParserRegistry;
use trace_store::Store;

use model::{FileExtraction, WebEdge};
use project::ProjectInfo;

/// Context handed to Pass-2 resolvers. Sources are read lazily per file (and
/// dropped after the resolver finishes with them) rather than keeping every
/// indexed file's text in memory for the whole pass.
pub struct ResolveCtx<'a> {
    pub store: &'a Store,
    pub files: &'a [FileRow],
    pub root: &'a Path,
    pub project: &'a ProjectInfo,
}

impl ResolveCtx<'_> {
    /// Read one repository-relative source file on demand.
    pub fn read_source(&self, rel_path: &str) -> Option<String> {
        let bytes = std::fs::read(self.root.join(rel_path)).ok()?;
        String::from_utf8(bytes).ok()
    }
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
struct WpEOverlap {
    vue: bool,
}

impl WpEOverlap {
    fn detect(project: &ProjectInfo, files: &[FileRow]) -> Self {
        let has_vue_file = files.iter().any(|f| f.path.ends_with(".vue"));
        let vue = project.any_runtime_dep(VUE_RUNTIME_PKGS)
            || (has_vue_file
                && (project.any_dep(VUE_RUNTIME_PKGS) || project.any_dep(VUE_TOOLING_PKGS)));
        Self { vue }
    }
}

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
    fn detect(project: &ProjectInfo) -> Self {
        let vue_dep_signal = project.any_runtime_dep(VUE_RUNTIME_PKGS)
            || project.any_dep(VUE_RUNTIME_PKGS)
            || project.any_dep(VUE_TOOLING_PKGS);
        let vue = project.any_runtime_dep(VUE_RUNTIME_PKGS)
            || (vue_dep_signal && project.has_vue_source_file())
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

/// Stable hash of every project input that affects framework detection
/// (`package.json`/`composer.json` contents, root entries, config/schema file
/// contents, structural directories and whether any `.vue` source exists).
/// Manifest-only edits therefore invalidate an otherwise unchanged index.
fn detection_fingerprint(root: &Path, project: &ProjectInfo) -> String {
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
    buf.push(if project.has_vue_source_file() { 1 } else { 0 });
    sha256_hex(&buf)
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
        .map_err(trace_core::TraceError::db)
}

fn write_fingerprint(store: &Store, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => {
            store
                .connection()
                .execute(
                    "INSERT OR REPLACE INTO repo_metadata (key, value) VALUES (?1, ?2)",
                    rusqlite::params![FINGERPRINT_KEY, value],
                )
                .map_err(trace_core::TraceError::db)?;
        }
        None => {
            store
                .connection()
                .execute(
                    "DELETE FROM repo_metadata WHERE key = ?1",
                    [FINGERPRINT_KEY],
                )
                .map_err(trace_core::TraceError::db)?;
        }
    }
    Ok(())
}

/// True when detection inputs changed since the last successful integration
/// pass (or when no successful pass is recorded). Lets the pipeline trigger the
/// pass for manifest-only edits that produce no indexed-file changes.
pub fn detection_inputs_changed(root: &Path, store: &Store) -> Result<bool> {
    let project = ProjectInfo::load(root);
    let current = detection_fingerprint(root, &project);
    Ok(read_fingerprint(store)?.as_deref() != Some(current.as_str()))
}

/// Run the web integration pass: Pass 1 extraction/persistence for every
/// indexed file, then Pass 2 cross-file edge resolution.
///
/// Returns the number of newly-inserted integration edges.
pub fn run_web_integrations(root: &Path, store: &Store) -> Result<usize> {
    let project = ProjectInfo::load(root);
    let detection = Detection::detect(&project);
    let current_fingerprint = detection_fingerprint(root, &project);
    let files = store.list_files()?;
    let wp_e = WpEOverlap::detect(&project, &files);

    // Invalidate the completion marker before any mutation so a failed pass
    // (or an interrupted cleanup) is always retried by the next index run.
    write_fingerprint(store, None)?;

    // Remove stale web-owned entities/edges/extra symbols before recompute.
    // Cleanup and schema registration are database-only and need no sources.
    persist::cleanup_web(store, wp_e.vue, &files)?;
    persist::ensure_web_schema(store)?;

    let mut edges: Vec<WebEdge> = Vec::new();
    let needs_extraction =
        detection.any() || files.iter().any(|f| f.language.as_deref() == Some("vue"));

    if needs_extraction {
        let nuxt_src = nuxt::src_dir(&project);
        let registry = ParserRegistry::new();

        // Pass 1: read each file lazily, extract, persist, then drop its text.
        for file in &files {
            let Ok(bytes) = std::fs::read(root.join(&file.path)) else {
                continue;
            };
            let Ok(source) = String::from_utf8(bytes) else {
                continue;
            };
            let source = source.as_str();
            let Some(language) = file.language.as_deref().and_then(Language::from_name) else {
                continue;
            };

            let mut extraction = FileExtraction::default();
            let mut touch = false;

            // Vue SFC language-plugin component rows (the TS VueLanguagePlugin
            // returns a `RawComponent` alongside its symbols; the Rust parse
            // contract only carries symbols, so emit the component row here).
            if language == Language::Vue && !wp_e.vue {
                if let Ok(Some(extracted)) = registry.parse_file(&file.path, source) {
                    if let Some(comp_sym) = extracted.symbols.iter().find(|s| s.kind == "class") {
                        let meta = comp_sym.metadata.clone().unwrap_or(Value::Null);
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
                                    map.insert(
                                        name.to_string(),
                                        serde_json::json!({ "type": "unknown" }),
                                    );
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

            if !touch {
                continue;
            }

            let base_ids: HashSet<String> = if extraction.symbols.is_empty() {
                HashSet::new()
            } else {
                registry
                    .parse_file(&file.path, source)
                    .ok()
                    .flatten()
                    .map(|extracted| extracted.symbols.into_iter().map(|s| s.symbol_id).collect())
                    .unwrap_or_default()
            };

            persist::persist_file(store, file, &extraction, &base_ids, source)?;
            edges.extend(extraction.edges);
        }

        // Pass 2: cross-file resolvers. Only detected plugins run, mirroring
        // the active framework plugin list in the TS pipeline. Each resolver
        // reads the sources it needs lazily via `ResolveCtx::read_source`.
        let ctx = ResolveCtx {
            store,
            files: &files,
            root,
            project: &project,
        };
        // Priority order mirrors the TS manifest priorities so duplicate edges
        // (e.g. Vue framework + Nuxt `renders_component`) keep the earlier
        // plugin's metadata under `INSERT OR IGNORE`.
        if detection.vue {
            if !wp_e.vue {
                edges.extend(views::resolve_vue_framework(&ctx));
            } else if detection.nuxt {
                edges.extend(views::resolve_vue_extras(&ctx));
            }
        }
        if detection.nextjs {
            edges.extend(nextjs::resolve_nextjs(&ctx));
        }
        if detection.nuxt {
            edges.extend(nuxt::resolve_nuxt(&ctx, nuxt_src, !wp_e.vue));
        }
        if detection.inertia {
            edges.extend(views::resolve_inertia(&ctx));
        }
        if detection.nestjs {
            edges.extend(server::resolve_nestjs(&ctx));
        }
        if detection.class_validator {
            edges.extend(validation::resolve_class_validator(&ctx));
        }
    }

    // ORM association edges are always derived from the database rows (the TS
    // pipeline runs this resolver unconditionally in Pass 2b); no sources are
    // needed here.
    edges.extend(persist::orm_association_edges(store)?);

    let inserted = persist::insert_edges(store, &edges)?;
    write_fingerprint(store, Some(&current_fingerprint))?;
    Ok(inserted)
}

/// Semantic version of the integration module for diagnostics.
pub fn module_version() -> &'static str {
    "web-integrations-1.0.0"
}
