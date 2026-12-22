// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Nuxt 3/4 integration — mirrors
//! `src/indexer/plugins/integration/framework/nuxt/index.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Value};
use trace_core::{FileRow, Language, SymbolRow};

use super::model::{Endpoint, FileExtraction, WebEdge, WebRoute};
use super::project::ProjectInfo;
use super::ResolveCtx;

pub fn src_dir(project: &ProjectInfo) -> &'static str {
    if project
        .dep_version("nuxt")
        .map(|v| {
            Regex::new(r"\^4").unwrap().is_match(v)
                || Regex::new(r">=\s*4\.0\.0").unwrap().is_match(v)
        })
        .unwrap_or(false)
    {
        return "app";
    }
    if let Ok(config) = std::fs::read_to_string(project.root.join("nuxt.config.ts")) {
        if Regex::new(r"compatibilityVersion\s*:\s*4")
            .unwrap()
            .is_match(&config)
        {
            return "app";
        }
    }
    if project.root.join("app/pages").is_dir() {
        return "app";
    }
    "."
}

fn prefix(src_dir: &str, dir: &str) -> String {
    if src_dir == "." {
        format!("{dir}/")
    } else {
        format!("{src_dir}/{dir}/")
    }
}

pub fn file_path_to_route(file_path: &str, src_dir: &str) -> String {
    let pages_prefix = prefix(src_dir, "pages");
    let mut route = file_path
        .strip_prefix(&pages_prefix)
        .unwrap_or(file_path)
        .to_string();
    if route.ends_with(".vue") {
        route.truncate(route.len() - 4);
    }
    if let Some(stripped) = route.strip_suffix("/index") {
        route = stripped.to_string();
    } else if route == "index" {
        route.clear();
    }
    if route == "index" {
        route.clear();
    }
    let segments: Vec<String> = route
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            if let Some(cap) = Regex::new(r"^\[\.\.\.(\w+)\]$").unwrap().captures(seg) {
                format!(":{}(.*)*", &cap[1])
            } else if let Some(cap) = Regex::new(r"^\[(\w+)\]$").unwrap().captures(seg) {
                format!(":{}", &cap[1])
            } else {
                seg.to_string()
            }
        })
        .collect();
    format!("/{}", segments.join("/"))
}

fn method_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\.(get|post|put|patch|delete|head|options)\.(ts|js|mjs)$").unwrap()
    })
}
fn ext_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\.(ts|js|mjs)$").unwrap())
}

pub fn server_api_to_route(file_path: &str) -> (String, String) {
    let method_match = method_suffix_re().captures(file_path);
    let mut route = file_path
        .strip_prefix("server/")
        .unwrap_or(file_path)
        .to_string();
    if method_match.is_some() {
        route = Regex::new(r"\.(get|post|put|patch|delete|head|options)\.(ts|js|mjs)$")
            .unwrap()
            .replace(&route, "")
            .to_string();
    } else {
        route = ext_re().replace(&route, "").to_string();
    }
    let method = method_match
        .map(|c| c[1].to_ascii_uppercase())
        .unwrap_or_else(|| "GET".to_string());
    if let Some(stripped) = route.strip_suffix("/index") {
        route = stripped.to_string();
    }
    (method, format!("/{route}"))
}

pub fn server_routes_to_route(file_path: &str) -> (String, String) {
    let method_match = method_suffix_re().captures(file_path);
    let mut route = file_path
        .strip_prefix("server/routes/")
        .unwrap_or(file_path)
        .to_string();
    if method_match.is_some() {
        route = Regex::new(r"\.(get|post|put|patch|delete|head|options)\.(ts|js|mjs)$")
            .unwrap()
            .replace(&route, "")
            .to_string();
    } else {
        route = ext_re().replace(&route, "").to_string();
    }
    let method = method_match
        .map(|c| c[1].to_ascii_uppercase())
        .unwrap_or_else(|| "GET".to_string());
    if let Some(stripped) = route.strip_suffix("/index") {
        route = stripped.to_string();
    }
    if route == "index" {
        route.clear();
    }
    (method, format!("/{route}"))
}

fn is_ts_js_ext(path: &str) -> bool {
    path.ends_with(".ts") || path.ends_with(".js")
}

fn is_ts_js_mjs_ext(path: &str) -> bool {
    path.ends_with(".ts") || path.ends_with(".js") || path.ends_with(".mjs")
}

pub fn extract_nuxt(file_path: &str, src_dir: &str) -> FileExtraction {
    let mut result = FileExtraction::default();
    let pages_prefix = prefix(src_dir, "pages");
    let composables_prefix = prefix(src_dir, "composables");
    let plugins_prefix = prefix(src_dir, "plugins");
    let middleware_prefix = prefix(src_dir, "middleware");
    let layouts_prefix = prefix(src_dir, "layouts");

    if file_path.starts_with(&pages_prefix) && file_path.ends_with(".vue") {
        let uri = file_path_to_route(file_path, src_dir);
        let name = file_path
            .strip_prefix(&pages_prefix)
            .unwrap_or(file_path)
            .trim_end_matches(".vue")
            .replace('/', "-");
        result.routes.push(WebRoute {
            method: "GET".into(),
            uri,
            name: Some(name),
            ..Default::default()
        });
        result.framework_role = Some("nuxt_page".into());
    }
    if file_path.starts_with(&composables_prefix) && is_ts_js_ext(file_path) {
        result.framework_role = Some("nuxt_composable".into());
    }
    if file_path.starts_with(&plugins_prefix) && is_ts_js_ext(file_path) {
        result.framework_role = Some("nuxt_plugin".into());
    }
    if file_path.starts_with(&middleware_prefix) && is_ts_js_ext(file_path) {
        result.framework_role = Some("nuxt_middleware".into());
    }
    if file_path.starts_with(&layouts_prefix) && file_path.ends_with(".vue") {
        result.framework_role = Some("nuxt_layout".into());
    }
    if file_path.starts_with("server/api/") && is_ts_js_mjs_ext(file_path) {
        let (method, uri) = server_api_to_route(file_path);
        result.routes.push(WebRoute {
            method,
            uri,
            ..Default::default()
        });
        result.framework_role = Some("nuxt_api".into());
    }
    if file_path.starts_with("server/routes/") && is_ts_js_mjs_ext(file_path) {
        let (method, uri) = server_routes_to_route(file_path);
        result.routes.push(WebRoute {
            method,
            uri,
            ..Default::default()
        });
        result.framework_role = Some("nuxt_server_route".into());
    }
    if (file_path.starts_with("shared/utils/") || file_path.starts_with("shared/types/"))
        && is_ts_js_ext(file_path)
    {
        result.framework_role = Some("nuxt_shared".into());
    }
    result
}

fn symbol_endpoint(sym: &SymbolRow) -> Endpoint {
    Endpoint::SymbolId(sym.symbol_id.clone())
}

fn symbol_metadata(sym: &SymbolRow) -> Option<Value> {
    sym.metadata
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
}

fn metadata_string_array(sym: &SymbolRow, key: &str) -> Vec<String> {
    symbol_metadata(sym)
        .and_then(|v| v.get(key).cloned())
        .and_then(|v| v.as_array().cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn first_class(symbols: &[SymbolRow]) -> Option<&SymbolRow> {
    symbols.iter().find(|s| s.kind == "class")
}

fn server_route_prefixes(src_dir: &str) -> Vec<String> {
    if src_dir == "." {
        vec!["server/api/".into(), "server/routes/".into()]
    } else {
        vec![
            "server/api/".into(),
            "server/routes/".into(),
            format!("{src_dir}/server/api/"),
            format!("{src_dir}/server/routes/"),
        ]
    }
}

fn is_fetch_caller_path(path: &str) -> bool {
    !path.contains("/server/")
        && [".ts", ".tsx", ".js", ".jsx", ".vue"]
            .iter()
            .any(|ext| path.ends_with(ext))
}

/// Source scopes for `resolve_nuxt_scoped`. `None` in a source-set field means
/// "all candidates of that kind" (full-pass behavior).
#[derive(Debug, Clone)]
pub(crate) struct NuxtScope {
    pub auto_sources: Option<HashSet<i64>>,
    pub meta_pages: Option<HashSet<i64>>,
    pub global_mw: bool,
    pub plugins: bool,
    pub api_callers: Option<HashSet<i64>>,
    pub touch_server_edges: bool,
}

impl NuxtScope {
    pub fn all() -> Self {
        Self {
            auto_sources: None,
            meta_pages: None,
            global_mw: true,
            plugins: true,
            api_callers: None,
            touch_server_edges: true,
        }
    }
}

/// Compute Nuxt source scopes and which edge groups must be deleted+recomputed
/// for the given dirty set. Path-map changes (middleware/layout/composable/
/// server routes) widen the corresponding source set to all dependents so new
/// references from non-dirty files are never missed.
pub(crate) fn nuxt_scope_plan(
    files: &[FileRow],
    src_dir: &str,
    dirty_paths: &[String],
    dirty_ids: &HashSet<i64>,
) -> NuxtScope {
    let composables_prefix = prefix(src_dir, "composables");
    let middleware_prefix = prefix(src_dir, "middleware");
    let layouts_prefix = prefix(src_dir, "layouts");
    let plugins_prefix = prefix(src_dir, "plugins");
    let pages_prefix = prefix(src_dir, "pages");

    let auto_dirty = dirty_paths.iter().any(|rel| {
        (rel.starts_with(&composables_prefix)
            || rel.starts_with("shared/utils/")
            || rel.starts_with("shared/types/"))
            && is_ts_js_ext(rel)
    });
    let auto_sources = if auto_dirty {
        None
    } else {
        Some(
            files
                .iter()
                .filter(|f| f.path.ends_with(".vue") && dirty_ids.contains(&f.id))
                .map(|f| f.id)
                .collect(),
        )
    };

    let meta_dirty = dirty_paths
        .iter()
        .any(|rel| rel.starts_with(&middleware_prefix) || rel.starts_with(&layouts_prefix));
    let meta_pages = if meta_dirty {
        None
    } else {
        Some(
            files
                .iter()
                .filter(|f| {
                    f.path.starts_with(&pages_prefix)
                        && f.path.ends_with(".vue")
                        && dirty_ids.contains(&f.id)
                })
                .map(|f| f.id)
                .collect(),
        )
    };

    let global_mw = dirty_paths
        .iter()
        .any(|rel| rel.starts_with(&pages_prefix) || rel.starts_with(&middleware_prefix));
    let plugins = dirty_paths
        .iter()
        .any(|rel| rel.starts_with(&pages_prefix) || rel.starts_with(&plugins_prefix));

    let server_prefixes = server_route_prefixes(src_dir);
    let server_routes_dirty = dirty_paths
        .iter()
        .any(|rel| server_prefixes.iter().any(|p| rel.starts_with(p)));
    let server_active = files.iter().any(|f| {
        server_prefixes.iter().any(|p| f.path.starts_with(p)) && is_ts_js_mjs_ext(&f.path)
    });

    let api_callers = if server_routes_dirty {
        None
    } else {
        Some(
            files
                .iter()
                .filter(|f| is_fetch_caller_path(&f.path) && dirty_ids.contains(&f.id))
                .map(|f| f.id)
                .collect(),
        )
    };

    NuxtScope {
        auto_sources,
        meta_pages,
        global_mw,
        plugins,
        api_callers,
        touch_server_edges: server_active || server_routes_dirty,
    }
}

pub fn resolve_nuxt(ctx: &ResolveCtx, src_dir: &str, emit_renders: bool) -> Vec<WebEdge> {
    resolve_nuxt_scoped(ctx, src_dir, emit_renders, &NuxtScope::all(), None)
}

pub(crate) fn resolve_nuxt_scoped(
    ctx: &ResolveCtx,
    src_dir: &str,
    emit_renders: bool,
    scope: &NuxtScope,
    extra_api_hits: Option<&HashSet<i64>>,
) -> Vec<WebEdge> {
    let files: &[FileRow] = ctx.files;
    let mut edges = Vec::new();

    let in_auto = |id: i64| {
        scope
            .auto_sources
            .as_ref()
            .map(|s| s.contains(&id))
            .unwrap_or(true)
    };
    let in_meta = |id: i64| {
        scope
            .meta_pages
            .as_ref()
            .map(|s| s.contains(&id))
            .unwrap_or(true)
    };
    let in_api = |id: i64| {
        scope
            .api_callers
            .as_ref()
            .map(|s| s.contains(&id))
            .unwrap_or(true)
    };

    let composables_prefix = prefix(src_dir, "composables");
    let components_prefix = prefix(src_dir, "components");
    let middleware_prefix = prefix(src_dir, "middleware");
    let layouts_prefix = prefix(src_dir, "layouts");
    let plugins_prefix = prefix(src_dir, "plugins");
    let pages_prefix = prefix(src_dir, "pages");

    let preload_ids: Vec<i64> = files
        .iter()
        .filter(|f| {
            f.path.ends_with(".vue")
                || ((f.path.starts_with(&composables_prefix)
                    || f.path.starts_with("shared/utils/")
                    || f.path.starts_with("shared/types/"))
                    && is_ts_js_ext(&f.path))
        })
        .map(|f| f.id)
        .collect();
    ctx.preload_symbols(&preload_ids);

    // composableMap: function names starting with "use" in composables/.
    let mut composable_map: HashMap<String, SymbolRow> = HashMap::new();
    for file in files {
        if file.path.starts_with(&composables_prefix) && is_ts_js_ext(&file.path) {
            for sym in ctx.symbols_for(file.id).iter() {
                if sym.kind == "function" && sym.name.starts_with("use") {
                    composable_map.insert(sym.name.clone(), sym.clone());
                }
            }
        }
    }
    // sharedMap.
    let mut shared_map: HashMap<String, SymbolRow> = HashMap::new();
    for file in files {
        if (file.path.starts_with("shared/utils/") || file.path.starts_with("shared/types/"))
            && is_ts_js_ext(&file.path)
        {
            for sym in ctx.symbols_for(file.id).iter() {
                if matches!(
                    sym.kind.as_str(),
                    "function" | "interface" | "type" | "variable"
                ) {
                    shared_map.insert(sym.name.clone(), sym.clone());
                }
            }
        }
    }

    // componentMap: all .vue files by basename, plus path-prefixed alias for
    // files under components/.
    let mut component_map: HashMap<String, SymbolRow> = HashMap::new();
    for file in files {
        if !file.path.ends_with(".vue") {
            continue;
        }
        let symbols = ctx.symbols_for(file.id);
        let Some(comp_sym) = first_class(&symbols) else {
            continue;
        };
        let base_name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .trim_end_matches(".vue")
            .to_string();
        component_map
            .entry(base_name)
            .or_insert_with(|| comp_sym.clone());
        if let Some(rel) = file.path.strip_prefix(&components_prefix) {
            let rel = rel.trim_end_matches(".vue");
            let segments: Vec<&str> = rel.split('/').collect();
            if segments.len() > 1 {
                let prefixed: String = segments
                    .iter()
                    .map(|s| {
                        let mut chars = s.chars();
                        match chars.next() {
                            Some(first) => {
                                first.to_uppercase().collect::<String>() + chars.as_str()
                            }
                            None => String::new(),
                        }
                    })
                    .collect();
                component_map
                    .entry(prefixed)
                    .or_insert_with(|| comp_sym.clone());
            }
        }
    }

    // Vue files: template edge resolution + auto-imports.
    for file in files {
        if !file.path.ends_with(".vue") {
            continue;
        }
        let symbols = ctx.symbols_for(file.id);
        let Some(comp_sym) = first_class(&symbols) else {
            continue;
        };
        if emit_renders {
            let template_components = metadata_string_array(comp_sym, "templateComponents");
            for tag in template_components {
                if let Some(target) = component_map.get(&tag) {
                    if target.id != comp_sym.id {
                        edges.push(
                            WebEdge::new(
                                symbol_endpoint(comp_sym),
                                Some(symbol_endpoint(target)),
                                "renders_component",
                            )
                            .with_metadata(json!({ "component": tag })),
                        );
                    }
                }
            }
        }
        if in_auto(file.id) && (!composable_map.is_empty() || !shared_map.is_empty()) {
            if let Some(source) = ctx.read_source(&file.path) {
                let source = source.as_str();
                for (name, target) in &composable_map {
                    if source.contains(name.as_str()) {
                        edges.push(
                            WebEdge::new(
                                symbol_endpoint(comp_sym),
                                Some(symbol_endpoint(target)),
                                "nuxt_auto_imports",
                            )
                            .with_metadata(json!({ "composable": name })),
                        );
                    }
                }
                for (name, target) in &shared_map {
                    if source.contains(name.as_str()) {
                        edges.push(
                            WebEdge::new(
                                symbol_endpoint(comp_sym),
                                Some(symbol_endpoint(target)),
                                "nuxt_shared_import",
                            )
                            .with_metadata(json!({ "shared": name })),
                        );
                    }
                }
            }
        }
    }

    // middleware / layout / plugin / pages maps.
    let mut middleware_by_name: HashMap<String, (i64, bool)> = HashMap::new();
    let mut global_middleware_files: Vec<(i64, String)> = Vec::new();
    for file in files {
        if !file.path.starts_with(&middleware_prefix) || !is_ts_js_mjs_ext(&file.path) {
            continue;
        }
        let base = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .trim_end_matches(".ts")
            .trim_end_matches(".js")
            .trim_end_matches(".mjs")
            .to_string();
        let is_global = base.ends_with(".global");
        let name = if is_global {
            base.trim_end_matches(".global").to_string()
        } else {
            base
        };
        middleware_by_name.insert(name, (file.id, is_global));
        if is_global {
            global_middleware_files.push((file.id, file.path.clone()));
        }
    }
    let mut layout_by_name: HashMap<String, i64> = HashMap::new();
    for file in files {
        if !file.path.starts_with(&layouts_prefix) || !file.path.ends_with(".vue") {
            continue;
        }
        let base = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .trim_end_matches(".vue")
            .to_string();
        layout_by_name.insert(base, file.id);
    }
    let server_prefixes = server_route_prefixes(src_dir);
    let mut plugin_files: Vec<i64> = Vec::new();
    let mut server_route_files: Vec<(i64, String)> = Vec::new();
    for file in files {
        if file.path.starts_with(&plugins_prefix) && is_ts_js_mjs_ext(&file.path) {
            plugin_files.push(file.id);
        }
        if server_prefixes.iter().any(|p| file.path.starts_with(p)) && is_ts_js_mjs_ext(&file.path)
        {
            server_route_files.push((file.id, file.path.clone()));
        }
    }
    let page_files: Vec<(i64, String)> = files
        .iter()
        .filter(|f| f.path.starts_with(&pages_prefix) && f.path.ends_with(".vue"))
        .map(|f| (f.id, f.path.clone()))
        .collect();

    let middleware_block_re = Regex::new(
        r#"(?s)definePageMeta\s*\(\s*\{[\s\S]*?\bmiddleware\s*:\s*(\[[^\]]*\]|['"][^'"]+['"])"#,
    )
    .unwrap();
    let layout_block_re =
        Regex::new(r#"(?s)definePageMeta\s*\(\s*\{[\s\S]*?\blayout\s*:\s*(['"][^'"]+['"]|false)"#)
            .unwrap();

    for (page_id, page_path) in &page_files {
        if !in_meta(*page_id) {
            continue;
        }
        let Some(source) = ctx.read_source(page_path) else {
            continue;
        };
        let source = source.as_str();
        if let Some(cap) = middleware_block_re.captures(source) {
            let raw = &cap[1];
            let mut names = Vec::new();
            if raw.starts_with('[') {
                let inner = &raw[1..raw.len().saturating_sub(1)];
                for part in inner.split(',') {
                    if let Some(m) = Regex::new(r#"['"]([^'"]+)['"]"#).unwrap().captures(part) {
                        names.push(m[1].to_string());
                    }
                }
            } else if let Some(m) = Regex::new(r#"['"]([^'"]+)['"]"#).unwrap().captures(raw) {
                names.push(m[1].to_string());
            }
            for name in names {
                if let Some((target_id, _)) = middleware_by_name.get(&name) {
                    edges.push(
                        WebEdge::new(
                            Endpoint::FileId(*page_id),
                            Some(Endpoint::FileId(*target_id)),
                            "nuxt_uses_middleware",
                        )
                        .with_metadata(json!({ "middleware": name })),
                    );
                }
            }
        }

        if let Some(cap) = layout_block_re.captures(source) {
            let raw = &cap[1];
            if !raw.starts_with("false") {
                if let Some(m) = Regex::new(r#"['"]([^'"]+)['"]"#).unwrap().captures(raw) {
                    let name = m[1].to_string();
                    if let Some(target_id) = layout_by_name.get(&name) {
                        edges.push(
                            WebEdge::new(
                                Endpoint::FileId(*page_id),
                                Some(Endpoint::FileId(*target_id)),
                                "nuxt_uses_layout",
                            )
                            .with_metadata(json!({ "layout": name })),
                        );
                    }
                }
            }
        }
    }

    if let Some(default_layout_id) = layout_by_name.get("default") {
        for (page_id, page_path) in &page_files {
            if !in_meta(*page_id) {
                continue;
            }
            if let Some(source) = ctx.read_source(page_path) {
                if layout_block_re.is_match(&source) {
                    continue;
                }
            } else {
                continue;
            }
            edges.push(
                WebEdge::new(
                    Endpoint::FileId(*page_id),
                    Some(Endpoint::FileId(*default_layout_id)),
                    "nuxt_uses_layout",
                )
                .with_metadata(json!({ "layout": "default", "implicit": true })),
            );
        }
    }

    if scope.global_mw {
        for (gm_id, gm_path) in &global_middleware_files {
            for (page_id, _) in &page_files {
                edges.push(
                    WebEdge::new(
                        Endpoint::FileId(*page_id),
                        Some(Endpoint::FileId(*gm_id)),
                        "nuxt_global_middleware",
                    )
                    .with_metadata(json!({ "path": gm_path })),
                );
            }
        }
    }

    if scope.plugins {
        for plugin_id in &plugin_files {
            for (page_id, _) in &page_files {
                edges.push(
                    WebEdge::new(
                        Endpoint::FileId(*page_id),
                        Some(Endpoint::FileId(*plugin_id)),
                        "nuxt_plugin_registered",
                    )
                    .with_metadata(json!({ "plugin": "boot" })),
                );
            }
        }
    }

    // Server routes.
    if !server_route_files.is_empty() {
        let mut route_by_uri: HashMap<String, i64> = HashMap::new();
        let mut route_file_uri: HashMap<i64, String> = HashMap::new();
        for (id, path) in &server_route_files {
            let stripped = if src_dir != "." && path.starts_with(&format!("{src_dir}/")) {
                path[src_dir.len() + 1..].to_string()
            } else {
                path.clone()
            };
            let uri = if stripped.starts_with("server/api/") {
                Some(server_api_to_route(&stripped).1)
            } else if stripped.starts_with("server/routes/") {
                Some(server_routes_to_route(&stripped).1)
            } else {
                None
            };
            if let Some(uri) = uri {
                route_by_uri.insert(uri.clone(), *id);
                route_file_uri.insert(*id, uri);
            }
        }

        let mut hit_server_routes: HashSet<i64> = extra_api_hits
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        let fetch_call_re = Regex::new(
            r#"\b(?:\$fetch|useFetch|useLazyFetch|useAsyncData|\$api)\s*[<(]?\s*[^,)]*?['"`]([^'"`]+)['"`]"#,
        )
        .unwrap();
        for file in files {
            if !in_api(file.id) || !is_fetch_caller_path(&file.path) {
                continue;
            }
            let Some(source) = ctx.read_source(&file.path) else {
                continue;
            };
            for cap in fetch_call_re.captures_iter(&source) {
                let uri = cap[1].to_string();
                let clean_uri = uri
                    .split('?')
                    .next()
                    .unwrap_or("")
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .to_string();
                let mut target = route_by_uri.get(&clean_uri).copied();
                if target.is_none() && clean_uri.ends_with('/') {
                    target = route_by_uri.get(clean_uri.trim_end_matches('/')).copied();
                }
                if target.is_none() {
                    for (rut_uri, rut_target) in &route_by_uri {
                        if !rut_uri.contains('[') {
                            continue;
                        }
                        let pattern = Regex::new(r"\[[^\]]+\]")
                            .unwrap()
                            .replace_all(rut_uri, "[^/]+")
                            .to_string();
                        let pattern = format!("^{pattern}$");
                        if let Ok(re) = Regex::new(&pattern) {
                            if re.is_match(&clean_uri) {
                                target = Some(*rut_target);
                                break;
                            }
                        }
                    }
                }
                let Some(target) = target else {
                    continue;
                };
                hit_server_routes.insert(target);
                edges.push(
                    WebEdge::new(
                        Endpoint::FileId(file.id),
                        Some(Endpoint::FileId(target)),
                        "api_calls",
                    )
                    .with_metadata(json!({ "uri": clean_uri })),
                );
            }
        }

        if let Some((anchor_id, _)) = page_files.first() {
            for (srf_id, _) in &server_route_files {
                if hit_server_routes.contains(srf_id) {
                    continue;
                }
                let uri = route_file_uri.get(srf_id).cloned().unwrap_or_default();
                edges.push(
                    WebEdge::new(
                        Endpoint::FileId(*anchor_id),
                        Some(Endpoint::FileId(*srf_id)),
                        "nuxt_server_route",
                    )
                    .with_metadata(json!({ "uri": uri, "anchor": "implicit" })),
                );
            }
        }
    }

    edges
}

// Keep Language import used for future signature extensions.
#[allow(dead_code)]
fn _lang(_l: Language) {}
