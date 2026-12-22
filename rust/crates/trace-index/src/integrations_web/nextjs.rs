// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Next.js integration — mirrors
//! `src/indexer/plugins/integration/framework/nextjs/index.ts` (App Router +
//! Pages Router extraction and Pass-2 entry-point/layout/boundary/slot/
//! intercepting/template/data-fetching edge resolution).

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::json;
use trace_core::{FileRow, Language};
use trace_store::Store;

use super::model::{Endpoint, FileExtraction, WebEdge, WebRoute};
use super::ResolveCtx;

const APP_ROUTER_FILES: &[&str] = &[
    "page",
    "layout",
    "loading",
    "error",
    "not-found",
    "route",
    "template",
    "default",
    "forbidden",
    "unauthorized",
    "global-error",
    "global-not-found",
];

const METADATA_FILES: &[&str] = &[
    "sitemap",
    "robots",
    "opengraph-image",
    "twitter-image",
    "icon",
    "apple-icon",
    "manifest",
];

const PAGES_SPECIAL_FILES: &[(&str, &str)] = &[
    ("_app", "next_custom_app"),
    ("_document", "next_custom_document"),
    ("_error", "next_custom_error"),
    ("404", "next_404_page"),
    ("500", "next_500_page"),
];

fn page_ext_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\.(tsx|ts|jsx|js)$").unwrap())
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn dirname(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => ".".to_string(),
    }
}

fn stem(name: &str) -> String {
    page_ext_re().replace(name, "").to_string()
}

pub fn normalize_src_path(file_path: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re =
        RE.get_or_init(|| Regex::new(r"^(.*?)(?:(?:\A|/)(?:src/)?(app|pages)/)(.*)$").unwrap());
    if let Some(cap) = re.captures(file_path) {
        return format!("{}/{}", &cap[2], &cap[3]);
    }
    let parts: Vec<&str> = file_path.split('/').collect();
    let base = parts.last().copied().unwrap_or(file_path);
    let base_stem = stem(base);
    let root_files = [
        "middleware",
        "proxy",
        "instrumentation",
        "instrumentation-client",
        "mdx-components",
        "next.config",
        "next-env",
    ];
    if root_files.contains(&base_stem.as_str()) {
        return base.to_string();
    }
    file_path.to_string()
}

pub fn app_router_path_to_route(file_path: &str) -> String {
    let mut route = file_path
        .strip_prefix("app/")
        .unwrap_or(file_path)
        .to_string();
    let mut parts: Vec<&str> = route.split('/').collect();
    parts.pop();
    route = parts.join("/");
    if route.is_empty() {
        return "/".to_string();
    }
    let segments: Vec<String> = route
        .split('/')
        .filter(|s| !s.is_empty())
        .filter(|s| !s.starts_with('('))
        .filter(|s| !s.starts_with('@'))
        .map(|seg| {
            if let Some(cap) = Regex::new(r"^\[\.\.\.(\w+)\]$").unwrap().captures(seg) {
                return format!(":{}*", &cap[1]);
            }
            if let Some(cap) = Regex::new(r"^\[\[\.\.\.(\w+)\]\]$").unwrap().captures(seg) {
                return format!(":{}*", &cap[1]);
            }
            if let Some(cap) = Regex::new(r"^\[(\w+)\]$").unwrap().captures(seg) {
                return format!(":{}", &cap[1]);
            }
            seg.to_string()
        })
        .collect();
    format!("/{}", segments.join("/"))
}

pub fn pages_router_path_to_route(file_path: &str) -> String {
    let mut route = file_path
        .strip_prefix("pages/")
        .unwrap_or(file_path)
        .to_string();
    route = page_ext_re().replace(&route, "").to_string();
    route = Regex::new(r"/index$")
        .unwrap()
        .replace(&route, "")
        .to_string();
    if route == "index" {
        route.clear();
    }
    let segments: Vec<String> = route
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| {
            if let Some(cap) = Regex::new(r"^\[\[\.\.\.(\w+)\]\]$").unwrap().captures(seg) {
                return format!(":{}*", &cap[1]);
            }
            if let Some(cap) = Regex::new(r"^\[\.\.\.(\w+)\]$").unwrap().captures(seg) {
                return format!(":{}*", &cap[1]);
            }
            if let Some(cap) = Regex::new(r"^\[(\w+)\]$").unwrap().captures(seg) {
                return format!(":{}", &cap[1]);
            }
            seg.to_string()
        })
        .collect();
    format!("/{}", segments.join("/"))
}

fn app_router_file_type(file_path: &str) -> Option<&'static str> {
    let base = stem(basename(file_path));
    APP_ROUTER_FILES.iter().copied().find(|f| *f == base)
}

fn extract_parallel_slot(file_path: &str) -> Option<String> {
    for seg in file_path.split('/') {
        if let Some(rest) = seg.strip_prefix('@') {
            return Some(rest.to_string());
        }
    }
    None
}

fn map_intercept_segments(segments: &[&str]) -> Vec<String> {
    segments
        .iter()
        .map(|seg| {
            if let Some(cap) = Regex::new(r"^\[\.\.\.(\w+)\]$").unwrap().captures(seg) {
                format!(":{}*", &cap[1])
            } else if let Some(cap) = Regex::new(r"^\[(\w+)\]$").unwrap().captures(seg) {
                format!(":{}", &cap[1])
            } else {
                seg.to_string()
            }
        })
        .collect()
}

fn extract_intercepting_info(file_path: &str) -> Option<(String, String)> {
    let stripped = file_path.strip_prefix("app/").unwrap_or(file_path);
    let mut segments: Vec<&str> = stripped.split('/').collect();
    segments.pop();
    for i in 0..segments.len() {
        if let Some(cap) = Regex::new(r"^\(\.{2}\)\(\.{2}\)(.+)$")
            .unwrap()
            .captures(segments[i])
        {
            let route_name = cap[1].to_string();
            let mut remaining: Vec<&str> = vec![route_name.as_str()];
            remaining.extend_from_slice(&segments[i + 1..]);
            let route_segments = map_intercept_segments(&remaining);
            return Some((
                "(..)(..)".to_string(),
                format!("/{}", route_segments.join("/")),
            ));
        }
        let re = Regex::new(r"^\((\.{1,3})\)(.+)$").unwrap();
        let re2 = Regex::new(r"^\((\.{1,3})([^)]+)\)$").unwrap();
        let cap = re
            .captures(segments[i])
            .or_else(|| re2.captures(segments[i]));
        if let Some(cap) = cap {
            let pattern = cap[1].to_string();
            let route_name = cap[2].to_string();
            let mut remaining: Vec<&str> = vec![route_name.as_str()];
            remaining.extend_from_slice(&segments[i + 1..]);
            let route_segments = map_intercept_segments(&remaining);
            return Some((pattern, format!("/{}", route_segments.join("/"))));
        }
    }
    None
}

fn extract_data_fetching_functions(source: &str) -> Vec<String> {
    Regex::new(r"export\s+async\s+function\s+(getStaticProps|getServerSideProps|getStaticPaths)\b")
        .unwrap()
        .captures_iter(source)
        .map(|c| c[1].to_string())
        .collect()
}

fn static_metadata_basename(normalized: &str) -> Option<String> {
    if !normalized.starts_with("app/") {
        return None;
    }
    Regex::new(r"^(favicon\.ico|icon\.(ico|png|jpg|jpeg|svg)|apple-icon\.(png|jpg|jpeg)|opengraph-image\.(png|jpg|jpeg|gif)|twitter-image\.(png|jpg|jpeg|gif)|sitemap\.xml|robots\.txt|manifest\.(json|webmanifest))$")
        .unwrap()
        .captures(basename(normalized))
        .map(|c| c[1].to_string())
}

fn next_lang(language: Language) -> bool {
    matches!(
        language,
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx
    )
}

pub fn extract_nextjs(file_path: &str, source: &str, language: Language) -> FileExtraction {
    let normalized = normalize_src_path(file_path);
    if static_metadata_basename(&normalized).is_some() {
        return FileExtraction::with_role("next_static_metadata");
    }
    if !next_lang(language) {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();

    // ── App Router ────────────────────────────────────────────────────
    if normalized.starts_with("app/") {
        let file_type = app_router_file_type(&normalized);
        let parallel_slot = extract_parallel_slot(&normalized);
        let intercepting = extract_intercepting_info(&normalized);

        match file_type {
            Some("page") => {
                let uri = app_router_path_to_route(&normalized);
                result.routes.push(WebRoute {
                    method: "GET".into(),
                    uri,
                    ..Default::default()
                });
                result.framework_role = Some("next_page".into());
            }
            Some("layout") => result.framework_role = Some("next_layout".into()),
            Some("loading") => result.framework_role = Some("next_loading".into()),
            Some("error") => result.framework_role = Some("next_error".into()),
            Some("template") => result.framework_role = Some("next_template".into()),
            Some("default") => result.framework_role = Some("next_default".into()),
            Some("route") => {
                let re = Regex::new(
                    r"export\s+(?:async\s+)?function\s+(GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS)\b",
                )
                .unwrap();
                let uri = app_router_path_to_route(&normalized);
                for cap in re.captures_iter(source) {
                    result.routes.push(WebRoute {
                        method: cap[1].to_string(),
                        uri: uri.clone(),
                        ..Default::default()
                    });
                }
                result.framework_role = Some("next_api_route".into());
            }
            Some("forbidden") => result.framework_role = Some("next_forbidden".into()),
            Some("unauthorized") => result.framework_role = Some("next_unauthorized".into()),
            Some("global-error") => result.framework_role = Some("next_global_error".into()),
            Some("global-not-found") => {
                result.framework_role = Some("next_global_not_found".into())
            }
            _ => {}
        }
        if result.framework_role.is_none() {
            let meta_base = stem(basename(&normalized));
            if METADATA_FILES.contains(&meta_base.as_str()) {
                result.framework_role = Some("next_metadata".into());
            }
        }
        let _ = (parallel_slot, intercepting); // metadata only (not persisted)
    }

    // ── Pages Router ──────────────────────────────────────────────────
    if normalized.starts_with("pages/") && page_ext_re().is_match(&normalized) {
        let pages_base = stem(basename(&normalized));
        let pages_dir = dirname(&normalized);
        let is_top_level = pages_dir == "pages";
        let special = if is_top_level {
            PAGES_SPECIAL_FILES
                .iter()
                .find(|(name, _)| *name == pages_base)
                .map(|(_, role)| *role)
        } else {
            None
        };
        if let Some(role) = special {
            result.framework_role = Some(role.into());
        } else if normalized.starts_with("pages/api/") {
            result.routes.push(WebRoute {
                method: "ALL".into(),
                uri: pages_router_path_to_route(&normalized),
                ..Default::default()
            });
            result.framework_role = Some("next_api_page".into());
        } else {
            result.routes.push(WebRoute {
                method: "GET".into(),
                uri: pages_router_path_to_route(&normalized),
                ..Default::default()
            });
            result.framework_role = Some("next_page".into());
            let _data_fns = extract_data_fetching_functions(source);
        }
    }

    // ── Directives ────────────────────────────────────────────────────
    if Regex::new(r#"['"]use server['"]"#)
        .unwrap()
        .is_match(source)
        && result.framework_role.is_none()
    {
        result.framework_role = Some("next_server_action".into());
    }

    // ── Root-level conventions ────────────────────────────────────────
    if matches!(
        normalized.as_str(),
        "middleware.ts" | "middleware.js" | "proxy.ts" | "proxy.js"
    ) {
        result.framework_role = Some("next_middleware".into());
    }
    if matches!(
        normalized.as_str(),
        "instrumentation.ts" | "instrumentation.js"
    ) {
        result.framework_role = Some("next_instrumentation".into());
    }
    if matches!(
        normalized.as_str(),
        "instrumentation-client.ts" | "instrumentation-client.js"
    ) {
        result.framework_role = Some("next_instrumentation_client".into());
    }
    if matches!(
        normalized.as_str(),
        "mdx-components.tsx" | "mdx-components.ts" | "mdx-components.jsx" | "mdx-components.js"
    ) {
        result.framework_role = Some("next_mdx_components".into());
    }
    if Regex::new(r"^next\.config\.(js|mjs|ts)$")
        .unwrap()
        .is_match(&normalized)
    {
        result.framework_role = Some("next_config".into());
    }
    result
}

fn symbol_endpoint(sym: &trace_core::SymbolRow) -> Endpoint {
    Endpoint::SymbolId(sym.symbol_id.clone())
}

fn first_symbol(symbols: &[trace_core::SymbolRow]) -> Option<&trace_core::SymbolRow> {
    symbols
        .iter()
        .find(|s| s.kind == "function" || s.kind == "class")
}

pub fn resolve_nextjs(ctx: &ResolveCtx) -> Vec<WebEdge> {
    let store: &Store = ctx.store;
    let files: &[FileRow] = ctx.files;
    let mut edges = Vec::new();

    // Entry points.
    for file in files {
        let Some(entry_type) = classify_next_entry_point(&file.path) else {
            continue;
        };
        let symbols = store.get_symbols_by_file(file.id).unwrap_or_default();
        for sym in symbols {
            if sym.kind != "function" && sym.kind != "class" {
                continue;
            }
            if sym.name.starts_with("__module__") {
                continue;
            }
            edges.push(
                WebEdge::new(
                    Endpoint::FileId(file.id),
                    Some(symbol_endpoint(&sym)),
                    "next_entry_point",
                )
                .with_metadata(json!({ "entryType": entry_type })),
            );
        }
    }

    let layouts: Vec<&FileRow> = files
        .iter()
        .filter(|f| {
            let np = normalize_src_path(&f.path);
            np.starts_with("app/") && stem(basename(&np)) == "layout"
        })
        .collect();
    let pages: Vec<&FileRow> = files
        .iter()
        .filter(|f| {
            let np = normalize_src_path(&f.path);
            np.starts_with("app/") && stem(basename(&np)) == "page"
        })
        .collect();

    let boundary_types = [
        ("loading", "next_renders_loading"),
        ("error", "next_renders_error"),
        ("not-found", "next_renders_not_found"),
    ];
    let mut boundary_files: Vec<Vec<&FileRow>> = Vec::new();
    for (base, _) in &boundary_types {
        boundary_files.push(
            files
                .iter()
                .filter(|f| {
                    let np = normalize_src_path(&f.path);
                    np.starts_with("app/") && stem(basename(&np)) == *base
                })
                .collect(),
        );
    }

    for layout in &layouts {
        let layout_dir = dirname(&layout.path);
        let layout_symbols = store.get_symbols_by_file(layout.id).unwrap_or_default();
        let Some(layout_sym) = first_symbol(&layout_symbols) else {
            continue;
        };

        for page in &pages {
            if page.path.starts_with(&format!("{layout_dir}/")) || layout_dir == "app" {
                let page_symbols = store.get_symbols_by_file(page.id).unwrap_or_default();
                let Some(page_sym) = first_symbol(&page_symbols) else {
                    continue;
                };
                edges.push(WebEdge::new(
                    symbol_endpoint(layout_sym),
                    Some(symbol_endpoint(page_sym)),
                    "next_renders_page",
                ));
            }
        }

        for (idx, (_, edge_type)) in boundary_types.iter().enumerate() {
            for file in &boundary_files[idx] {
                if dirname(&file.path) == layout_dir
                    || (file.path.starts_with(&format!("{layout_dir}/")) && layout_dir == "app")
                {
                    let file_symbols = store.get_symbols_by_file(file.id).unwrap_or_default();
                    let Some(file_sym) = first_symbol(&file_symbols) else {
                        continue;
                    };
                    edges.push(WebEdge::new(
                        symbol_endpoint(layout_sym),
                        Some(symbol_endpoint(file_sym)),
                        edge_type,
                    ));
                }
            }
        }
    }

    // Parallel route slots.
    let parallel_pages: Vec<&FileRow> = files
        .iter()
        .filter(|f| {
            let np = normalize_src_path(&f.path);
            np.starts_with("app/") && extract_parallel_slot(&np).is_some()
        })
        .collect();
    for file in parallel_pages {
        let Some(slot) = extract_parallel_slot(&file.path) else {
            continue;
        };
        let segments: Vec<&str> = file.path.split('/').collect();
        let Some(slot_idx) = segments.iter().position(|s| s.starts_with('@')) else {
            continue;
        };
        if slot_idx < 1 {
            continue;
        }
        let parent_dir = segments[..slot_idx].join("/");
        let parent_layout = files.iter().find(|f| {
            f.path.starts_with(&format!("{parent_dir}/"))
                && !f.path.contains('@')
                && Regex::new(r"^layout\.(tsx|ts|jsx|js)$")
                    .unwrap()
                    .is_match(basename(&f.path))
        });
        if let Some(parent_layout) = parent_layout {
            let layout_symbols = store
                .get_symbols_by_file(parent_layout.id)
                .unwrap_or_default();
            let layout_sym = first_symbol(&layout_symbols);
            let file_symbols = store.get_symbols_by_file(file.id).unwrap_or_default();
            let file_sym = first_symbol(&file_symbols);
            if let (Some(layout_sym), Some(file_sym)) = (layout_sym, file_sym) {
                edges.push(
                    WebEdge::new(
                        symbol_endpoint(layout_sym),
                        Some(symbol_endpoint(file_sym)),
                        "next_parallel_slot",
                    )
                    .with_metadata(json!({ "slot": slot })),
                );
            }
        }
    }

    // Intercepting routes.
    for file in files {
        let np = normalize_src_path(&file.path);
        if !np.starts_with("app/") {
            continue;
        }
        let Some((pattern, intercepted_route)) = extract_intercepting_info(&file.path) else {
            continue;
        };
        let file_symbols = store.get_symbols_by_file(file.id).unwrap_or_default();
        let Some(file_sym) = first_symbol(&file_symbols) else {
            continue;
        };
        let target_page = pages
            .iter()
            .find(|p| app_router_path_to_route(&p.path) == intercepted_route);
        if let Some(target_page) = target_page {
            let target_symbols = store
                .get_symbols_by_file(target_page.id)
                .unwrap_or_default();
            if let Some(target_sym) = first_symbol(&target_symbols) {
                edges.push(
                    WebEdge::new(
                        symbol_endpoint(file_sym),
                        Some(symbol_endpoint(target_sym)),
                        "next_intercepting",
                    )
                    .with_metadata(json!({
                        "pattern": pattern,
                        "interceptedRoute": intercepted_route,
                    })),
                );
            }
        }
    }

    // Templates.
    let templates: Vec<&FileRow> = files
        .iter()
        .filter(|f| {
            let np = normalize_src_path(&f.path);
            np.starts_with("app/") && stem(basename(&np)) == "template"
        })
        .collect();
    for template in templates {
        let template_dir = dirname(&template.path);
        let template_symbols = store.get_symbols_by_file(template.id).unwrap_or_default();
        let Some(template_sym) = first_symbol(&template_symbols) else {
            continue;
        };
        for page in &pages {
            if page.path.starts_with(&format!("{template_dir}/")) || template_dir == "app" {
                let page_symbols = store.get_symbols_by_file(page.id).unwrap_or_default();
                let Some(page_sym) = first_symbol(&page_symbols) else {
                    continue;
                };
                edges.push(WebEdge::new(
                    symbol_endpoint(template_sym),
                    Some(symbol_endpoint(page_sym)),
                    "next_template",
                ));
            }
        }
    }

    // Pages Router data fetching.
    for file in files {
        let np = normalize_src_path(&file.path);
        if !(np.starts_with("pages/")
            && !np.starts_with("pages/api/")
            && page_ext_re().is_match(&np))
        {
            continue;
        }
        let Some(source) = ctx.read_source(&file.path) else {
            continue;
        };
        let source = source.as_str();
        let data_fns = extract_data_fetching_functions(source);
        if data_fns.is_empty() {
            continue;
        }
        let file_symbols = store.get_symbols_by_file(file.id).unwrap_or_default();
        let Some(page_sym) = first_symbol(&file_symbols) else {
            continue;
        };
        for fn_name in data_fns {
            let fn_sym = file_symbols
                .iter()
                .find(|s| s.kind == "function" && s.name == fn_name);
            if let Some(fn_sym) = fn_sym {
                edges.push(
                    WebEdge::new(
                        symbol_endpoint(page_sym),
                        Some(symbol_endpoint(fn_sym)),
                        "next_data_fetching",
                    )
                    .with_metadata(json!({ "function": fn_name })),
                );
            }
        }
    }

    edges
}

fn classify_next_entry_point(file_path: &str) -> Option<String> {
    let np = normalize_src_path(file_path);
    let base = stem(basename(&np));

    if np.starts_with("app/") {
        if APP_ROUTER_FILES.contains(&base.as_str()) {
            return Some(base);
        }
        if METADATA_FILES.contains(&base.as_str()) {
            return Some(format!("metadata:{base}"));
        }
        for mf in METADATA_FILES {
            if Regex::new(&format!("^{mf}-\\d+$")).unwrap().is_match(&base) {
                return Some(format!("metadata:{mf}"));
            }
        }
    }

    if np.starts_with("pages/") {
        if let Some((_, role)) = PAGES_SPECIAL_FILES.iter().find(|(name, _)| *name == base) {
            return Some(role.to_string());
        }
        if page_ext_re().is_match(basename(&np)) {
            return Some("page".to_string());
        }
    }

    let depth = np.split('/').count();
    if base == "middleware" && depth <= 2 {
        return Some("middleware".into());
    }
    if base == "instrumentation" && depth <= 2 {
        return Some("instrumentation".into());
    }
    if base == "instrumentation-client" && depth <= 2 {
        return Some("instrumentation-client".into());
    }
    if base == "mdx-components" && depth <= 2 {
        return Some("mdx-components".into());
    }
    let _ = Path::new("");
    None
}
