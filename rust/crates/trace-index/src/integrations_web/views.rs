// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! View-layer integrations: React, React Router, Inertia, Vue framework.
//!
//! Matches the declared-vs-emitted gaps of the reference plugins:
//! - React and React Router edges are metadata-only in TS and are dropped at
//!   persistence (no source identity); only React context components, React
//!   directives roles, React Router routes/components/roles are persisted.
//! - Inertia edges are resolved in Pass 2 (controllers → Vue page symbols).
//! - Vue framework renders/uses/dynamic-ref/nuxt-entry edges are resolved in
//!   Pass 2 from Vue component symbol metadata.

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde_json::{json, Value};
use trace_core::{FileRow, Language, SymbolRow};
use trace_parse::integrations::web::scan;

use super::model::{Endpoint, FileExtraction, WebComponent, WebEdge, WebRoute};
use super::ResolveCtx;

fn ts_js(language: Language) -> bool {
    matches!(language, Language::TypeScript | Language::JavaScript)
}

fn react_lang(language: Language) -> bool {
    matches!(
        language,
        Language::TypeScript | Language::JavaScript | Language::Tsx | Language::Jsx
    )
}

// ─────────────────────────────────────────────────────────────────────────
// React
// ─────────────────────────────────────────────────────────────────────────

pub fn extract_react(source: &str, language: Language) -> FileExtraction {
    if !react_lang(language) {
        return FileExtraction::default();
    }
    if source.trim().is_empty() {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();

    // 1. 'use client' / 'use server' directives.
    let directive_re =
        Regex::new(r#"^(?:\s|//[^\n]*\n|/\*[\s\S]*?\*/)*['"]use (client|server)['"]"#).unwrap();
    if let Some(cap) = directive_re.captures(source) {
        if &cap[1] == "client" {
            result.framework_role = Some("client-component".into());
        } else {
            result.framework_role = Some("server-action".into());
        }
        // Metadata-only edge (react_use_client / react_use_server) has no
        // source identity and is dropped at persistence — intentionally not
        // added to `result.edges`.
    }

    // 2. Context creation: createContext(...) / React.createContext(...).
    let var_ctx_re = Regex::new(
        r"(?:const|let|var)\s+(\w+)\s*=\s*(?:React\.)?createContext\s*(?:<[^>]*>)?\s*\(",
    )
    .unwrap();
    let mut assigned: Vec<(usize, usize, String)> = Vec::new();
    for cap in var_ctx_re.captures_iter(source) {
        let whole = cap.get(0).unwrap();
        assigned.push((whole.start(), whole.end(), cap[1].to_string()));
    }
    let call_re = Regex::new(r"(?:React\.)?createContext\s*(?:<[^>]*>)?\s*\(").unwrap();
    for call in call_re.find_iter(source) {
        // Check whether this call is the one recognised in a variable
        // declaration (`const X = createContext(...)`).
        let ctx_name = assigned
            .iter()
            .find(|(start, end, _)| call.start() >= *start && call.start() < *end)
            .map(|(_, _, name)| name.clone())
            .unwrap_or_else(|| "UnnamedContext".to_string());
        result.components.push(WebComponent {
            name: ctx_name,
            kind: "context".into(),
            framework: "react".into(),
            ..Default::default()
        });
    }
    // Dedupe components by name? TS creates one per call expression, even if
    // multiple; keep all. But our assignment matching may duplicate when a
    // variable assignment regex and call regex both match the same call once
    // (they don't add twice — only call_re drives components).
    result
}

// ─────────────────────────────────────────────────────────────────────────
// React Router
// ─────────────────────────────────────────────────────────────────────────

const ROUTER_HOOKS: &[&str] = &[
    "useNavigate",
    "useLocation",
    "useParams",
    "useSearchParams",
    "useMatch",
    "useMatches",
    "useNavigation",
    "useLoaderData",
    "useActionData",
    "useRouteLoaderData",
    "useRouteError",
    "useFetcher",
    "useFetchers",
    "useSubmit",
    "useFormAction",
    "useBlocker",
    "useBeforeUnload",
    "useResolvedPath",
    "useHref",
    "useInRouterContext",
    "useOutlet",
    "useOutletContext",
    "useRevalidator",
];

fn basename_no_ext(path: &str) -> String {
    path.rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '.')
        .to_string()
}

pub fn extract_react_router(file_path: &str, source: &str, language: Language) -> FileExtraction {
    if !react_lang(language) {
        return FileExtraction::default();
    }
    let import_re =
        Regex::new(r#"\bfrom\s+["'](?:react-router(?:-dom|-native)?|@remix-run/react)["']"#)
            .unwrap();
    let create_router_re = Regex::new(r"\bcreate(?:Browser|Hash|Memory)Router\s*\(").unwrap();
    let has_import = import_re.is_match(source);
    let has_create_router = create_router_re.is_match(source);
    if !has_import && !has_create_router {
        return FileExtraction::default();
    }

    let mut result = FileExtraction::default();
    let mut seen_routes: HashSet<String> = HashSet::new();
    let line_of = |idx: usize| scan::line_of_index(source, idx);

    // <Route path="..." element={<Comp/>} />
    let jsx_route_re = Regex::new(r"<Route\b([^>]*?)/?>").unwrap();
    let path_attr_re = Regex::new(r#"\bpath\s*=\s*["']([^"']+)["']"#).unwrap();
    let element_attr_re = Regex::new(r"\belement\s*=\s*\{[^}]*?<\s*(\w+)").unwrap();
    let component_attr_re = Regex::new(r"\bcomponent\s*=\s*\{?\s*(\w+)").unwrap();
    for cap in jsx_route_re.captures_iter(source) {
        let attrs = &cap[1];
        let Some(path_cap) = path_attr_re.captures(attrs) else {
            continue;
        };
        let uri = path_cap[1].to_string();
        let handler = element_attr_re
            .captures(attrs)
            .or_else(|| component_attr_re.captures(attrs))
            .map(|c| c[1].to_string());
        let line = line_of(cap.get(0).unwrap().start());
        let key = format!("{uri}::{}::{line}", handler.clone().unwrap_or_default());
        if !seen_routes.insert(key) {
            continue;
        }
        result.routes.push(WebRoute {
            method: "GET".into(),
            uri,
            handler,
            line: Some(line),
            metadata: Some(json!({ "framework": "react-router", "source": "jsx" })),
            ..Default::default()
        });
    }

    // Object-literal routes.
    let object_route_re = Regex::new(
        r#"\bpath\s*:\s*["']([^"']+)["'][\s\S]{0,200}?\b(?:element|Component|component)\s*:\s*(?:<\s*(\w+)|(\w+))"#,
    )
    .unwrap();
    for cap in object_route_re.captures_iter(source) {
        let uri = cap[1].to_string();
        let handler = cap
            .get(2)
            .or_else(|| cap.get(3))
            .map(|m| m.as_str().to_string());
        let line = line_of(cap.get(0).unwrap().start());
        let key = format!("{uri}::{}::{line}", handler.clone().unwrap_or_default());
        if !seen_routes.insert(key) {
            continue;
        }
        result.routes.push(WebRoute {
            method: "GET".into(),
            uri,
            handler,
            line: Some(line),
            metadata: Some(json!({ "framework": "react-router", "source": "object" })),
            ..Default::default()
        });
    }

    // Navigation / hook / outlet / data-export matches only drive the role and
    // the components result (their edges are metadata-only and dropped).
    let link_re =
        Regex::new(r#"<(?:Link|NavLink)\b[^>]*?\bto\s*=\s*\{?\s*["'`]([^"'`${]+)"#).unwrap();
    let navigate_re = Regex::new(r#"\bnavigate\s*\(\s*["'`]([^"'`${]+)"#).unwrap();
    let redirect_re = Regex::new(r#"\bredirect(?:Document)?\s*\(\s*["'`]([^"'`${]+)"#).unwrap();
    let fetcher_load_re = Regex::new(r#"\b\w+\s*\.\s*load\s*\(\s*["'`]([^"'`${]+)"#).unwrap();
    let fetcher_submit_re = Regex::new(r#"\baction\s*:\s*["'`]([^"'`${]+)"#).unwrap();
    let outlet_re = Regex::new(r"<Outlet\b[^>]*?/?>").unwrap();
    let hooks_pattern = format!(r"\b({})\s*\(", ROUTER_HOOKS.join("|"));
    let hook_call_re = Regex::new(&hooks_pattern).unwrap();
    let data_export_re = Regex::new(
        r"(?m)^\s*export\s+(?:async\s+)?(?:const|let|function)\s+(loader|action|ErrorBoundary|shouldRevalidate|meta|links|headers|handle)\b",
    )
    .unwrap();

    let has_outlet = outlet_re.is_match(source);
    let data_exports: Vec<String> = data_export_re
        .captures_iter(source)
        .map(|c| c[1].to_string())
        .collect();
    let has_edge_activity = link_re.is_match(source)
        || navigate_re.is_match(source)
        || redirect_re.is_match(source)
        || fetcher_load_re.is_match(source)
        || fetcher_submit_re.is_match(source)
        || has_outlet
        || hook_call_re.is_match(source)
        || !data_exports.is_empty();

    if !data_exports.is_empty() || has_outlet {
        result.components.push(WebComponent {
            name: file_path.to_string(),
            kind: if has_outlet { "layout" } else { "page" }.into(),
            props: Some(json!({ "dataExports": data_exports, "hasOutlet": has_outlet })),
            framework: "react-router".into(),
            ..Default::default()
        });
    }

    if !result.routes.is_empty() || has_create_router {
        result.framework_role = Some("router_config".into());
    } else if has_outlet {
        result.framework_role = Some("router_layout".into());
    } else if has_edge_activity {
        result.framework_role = Some("router_consumer".into());
    } else if has_import {
        result.framework_role = Some("router_import".into());
    }
    result
}

// ─────────────────────────────────────────────────────────────────────────
// Inertia
// ─────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct InertiaRender {
    pub page_name: String,
    pub prop_names: Vec<String>,
    pub line: i64,
}

pub fn extract_inertia_renders(source: &str) -> Vec<InertiaRender> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static KEY_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r#"(?:Inertia::render|inertia)\(\s*['"]([\w/.-]+)['"]\s*(?:,\s*\[([^\]]*)\])?\s*\)"#,
        )
        .unwrap()
    });
    let key_re = KEY_RE.get_or_init(|| Regex::new(r#"['"](\w+)['"]\s*=>"#).unwrap());
    let mut calls = Vec::new();
    for cap in re.captures_iter(source) {
        let page_name = cap[1].to_string();
        let mut prop_names = Vec::new();
        if let Some(props) = cap.get(2) {
            for key in key_re.captures_iter(props.as_str()) {
                prop_names.push(key[1].to_string());
            }
        }
        let line = scan::line_of_index(source, cap.get(0).unwrap().start());
        calls.push(InertiaRender {
            page_name,
            prop_names,
            line,
        });
    }
    calls
}

pub fn extract_inertia(source: &str, language: Language) -> FileExtraction {
    if language != Language::Php {
        return FileExtraction::default();
    }
    let renders = extract_inertia_renders(source);
    if renders.is_empty() {
        return FileExtraction::default();
    }
    FileExtraction::with_role("inertia_controller")
}

pub fn resolve_inertia(ctx: &ResolveCtx) -> Vec<WebEdge> {
    resolve_inertia_scoped(ctx, None)
}

pub(crate) fn resolve_inertia_scoped(
    ctx: &ResolveCtx,
    source_scope: Option<&HashSet<i64>>,
) -> Vec<WebEdge> {
    let in_scope = |id: i64| source_scope.map(|s| s.contains(&id)).unwrap_or(true);
    let mut edges = Vec::new();
    let file_by_path: HashMap<&str, &FileRow> =
        ctx.files.iter().map(|f| (f.path.as_str(), f)).collect();

    let php_ids: Vec<i64> = ctx
        .files
        .iter()
        .filter(|f| f.language.as_deref() == Some("php") && in_scope(f.id))
        .map(|f| f.id)
        .collect();
    ctx.preload_symbols(&php_ids);

    for file in ctx.files {
        if file.language.as_deref() != Some("php") || !in_scope(file.id) {
            continue;
        }
        let Some(source) = ctx.read_source(&file.path) else {
            continue;
        };
        let source = source.as_str();
        if !source.contains("nertia") {
            continue;
        }
        let renders = extract_inertia_renders(source);
        if renders.is_empty() {
            continue;
        }
        let symbols = ctx.symbols_for(file.id);
        let Some(controller_class) = symbols.iter().find(|s| s.kind == "class") else {
            continue;
        };
        for render in &renders {
            let page_path = format!("resources/js/Pages/{}.vue", render.page_name);
            let Some(page_file) = file_by_path.get(page_path.as_str()) else {
                continue;
            };
            let page_symbols = ctx.symbols_for(page_file.id);
            let Some(page_component) = page_symbols.iter().find(|s| s.kind == "class") else {
                continue;
            };
            let containing_method = symbols.iter().find(|s| {
                s.kind == "method"
                    && s.line_start
                        .zip(s.line_end)
                        .map(|(a, b)| render.line >= a && render.line <= b)
                        .unwrap_or(false)
            });
            let source_sym = containing_method.unwrap_or(controller_class);
            edges.push(
                WebEdge::new(
                    Endpoint::SymbolId(source_sym.symbol_id.clone()),
                    Some(Endpoint::SymbolId(page_component.symbol_id.clone())),
                    "inertia_renders",
                )
                .with_metadata(json!({
                    "pageName": render.page_name,
                    "propNames": render.prop_names,
                })),
            );
            if !render.prop_names.is_empty() {
                edges.push(
                    WebEdge::new(
                        Endpoint::SymbolId(source_sym.symbol_id.clone()),
                        Some(Endpoint::SymbolId(page_component.symbol_id.clone())),
                        "passes_props",
                    )
                    .with_metadata(json!({
                        "propNames": render.prop_names,
                        "pageName": render.page_name,
                    })),
                );
            }
        }
    }
    edges
}

// ─────────────────────────────────────────────────────────────────────────
// Vue framework
// ─────────────────────────────────────────────────────────────────────────

pub fn extract_vue_framework(source: &str, language: Language) -> FileExtraction {
    static IMPORT_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    static CALL_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    if !matches!(
        language,
        Language::TypeScript | Language::JavaScript | Language::Vue
    ) {
        return FileExtraction::default();
    }
    let import_re = IMPORT_RE.get_or_init(|| {
        Regex::new(r#"(?:from|require\()\s*['"]@vue/server-renderer['"]"#).unwrap()
    });
    let call_re = CALL_RE.get_or_init(|| {
        Regex::new(
            r"\b(?:renderToString|renderToWebStream|renderToNodeStream|renderToSimpleStream|pipeToWebWritable|pipeToNodeWritable)\s*\(",
        )
        .unwrap()
    });
    if import_re.is_match(source) || call_re.is_match(source) {
        return FileExtraction::with_role("vue_ssr_renderer");
    }
    FileExtraction::default()
}

struct NuxtComponentConfig {
    path: String,
    prefix: Option<String>,
    path_prefix: Option<bool>,
}

fn parse_nuxt_components_config(source: &str) -> Vec<NuxtComponentConfig> {
    let config_re = Regex::new(r"(?s)\bcomponents\s*:\s*\[([\s\S]*?)\]\s*,").unwrap();
    let Some(cap) = config_re.captures(source) else {
        return Vec::new();
    };
    let body = &cap[1];
    let obj_re = Regex::new(r"\{([^{}]*)\}").unwrap();
    let path_re = Regex::new(r#"\bpath\s*:\s*['"]([^'"]+)['"]"#).unwrap();
    let prefix_re = Regex::new(r#"\bprefix\s*:\s*['"]([^'"]+)['"]"#).unwrap();
    let path_prefix_re = Regex::new(r"\bpathPrefix\s*:\s*(true|false)").unwrap();
    let mut entries = Vec::new();
    for obj in obj_re.captures_iter(body) {
        let obj_body = &obj[1];
        let Some(path) = path_re.captures(obj_body) else {
            continue;
        };
        let prefix = prefix_re.captures(obj_body).map(|c| c[1].to_string());
        let path_prefix = path_prefix_re.captures(obj_body).map(|c| &c[1] == "true");
        entries.push(NuxtComponentConfig {
            path: path[1].to_string(),
            prefix,
            path_prefix,
        });
    }
    entries
}

fn nuxt_auto_import_aliases(file_path: &str, configs: &[NuxtComponentConfig]) -> Vec<String> {
    let parts: Vec<&str> = file_path.split('/').collect();
    let Some(idx) = parts.iter().rposition(|p| *p == "components") else {
        return Vec::new();
    };
    let after: Vec<&str> = parts[idx + 1..].to_vec();
    let Some(last_raw) = after.last() else {
        return Vec::new();
    };
    let last = last_raw.trim_end_matches(".vue");
    if last.is_empty() {
        return Vec::new();
    }
    let prefix_segments: Vec<&str> = after[..after.len() - 1].to_vec();
    let file_name_pascal = scan::to_pascal_case(last);
    let normalized = if let Some(pos) = file_path.find("/components/") {
        format!("components/{}", &file_path[pos + "/components/".len()..])
    } else {
        file_path.to_string()
    };
    let mut matched: Option<&NuxtComponentConfig> = None;
    let mut matched_len = 0usize;
    for cfg in configs {
        let cfg_path = cfg
            .path
            .trim_start_matches("~/")
            .trim_start_matches("./")
            .to_string();
        if (normalized.starts_with(&format!("{cfg_path}/")) || normalized.starts_with(&cfg_path))
            && cfg_path.len() > matched_len
        {
            matched = Some(cfg);
            matched_len = cfg_path.len();
        }
    }
    let mut aliases: Vec<String> = Vec::new();
    if matched
        .map(|m| m.path_prefix != Some(false))
        .unwrap_or(true)
    {
        let mut path_prefix_segments: Vec<String> = Vec::new();
        for seg in &prefix_segments {
            let pascal = scan::to_pascal_case(seg);
            if !last.starts_with(&pascal) {
                path_prefix_segments.push(pascal);
            }
        }
        if !path_prefix_segments.is_empty() {
            aliases.push(format!(
                "{}{}",
                path_prefix_segments.join(""),
                file_name_pascal
            ));
        }
    }
    if let Some(prefix) = matched.and_then(|m| m.prefix.as_ref()) {
        let custom_prefix = scan::to_pascal_case(prefix);
        if !last.starts_with(&custom_prefix) {
            aliases.push(format!("{custom_prefix}{file_name_pascal}"));
        } else {
            aliases.push(file_name_pascal.clone());
        }
    } else if !prefix_segments.is_empty() {
        let mut singular: Vec<String> = Vec::new();
        for seg in &prefix_segments {
            let pascal = scan::to_pascal_case(seg);
            let singularized = if let Some(stripped) = pascal.strip_suffix('s') {
                stripped.to_string()
            } else {
                pascal
            };
            if !last.starts_with(&singularized) {
                singular.push(singularized);
            }
        }
        if !singular.is_empty() {
            let alias = format!("{}{}", singular.join(""), file_name_pascal);
            if !aliases.contains(&alias) {
                aliases.push(alias);
            }
        }
    }
    aliases
}

const GENERIC_COMPONENT_NAMES: &[&str] = &[
    "Button",
    "Link",
    "Input",
    "Form",
    "Card",
    "Modal",
    "Page",
    "App",
    "Header",
    "Footer",
    "Layout",
    "Section",
    "Container",
    "Wrapper",
    "Item",
    "List",
    "Menu",
    "Tab",
    "Tabs",
    "Icon",
    "Image",
    "Avatar",
    "Badge",
    "Alert",
    "Toast",
    "Spinner",
    "Loader",
    "Table",
    "Row",
    "Cell",
    "Panel",
    "Error",
    "Success",
    "Warning",
    "Info",
    "Dialog",
    "Tooltip",
    "Popover",
    "Index",
    "Main",
    "Default",
    "Root",
    "Home",
];

fn is_distinctive_component_name(name: &str) -> bool {
    if name.len() < 5 || GENERIC_COMPONENT_NAMES.contains(&name) {
        return false;
    }
    if !name.starts_with(|c: char| c.is_ascii_uppercase()) {
        return false;
    }
    let bytes = name.as_bytes();
    let has_camel = bytes
        .windows(2)
        .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase());
    has_camel || name.len() >= 8
}

fn is_nuxt_entry_point(file_path: &str) -> bool {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?:^|/)app/pages/|(?:^|/)app/layouts/|(?:^|/)app/error\.vue$|(?:^|/)app/app\.vue$|(?:^|/)pages/|(?:^|/)layouts/|(?:^|/)error\.vue$|(?:^|/)app\.vue$|(?:^|/)nova-components/[^/]+/resources/js/|(?:^|/)resources/(?:js|assets/js)/components/",
        )
        .unwrap()
    })
    .is_match(file_path)
}

fn classify_nuxt_entry(file_path: &str) -> &'static str {
    if Regex::new(r"(?:^|/)app/pages/|(?:^|/)pages/")
        .unwrap()
        .is_match(file_path)
    {
        return "page";
    }
    if Regex::new(r"(?:^|/)app/layouts/|(?:^|/)layouts/")
        .unwrap()
        .is_match(file_path)
    {
        return "layout";
    }
    if file_path.ends_with("error.vue") {
        return "error";
    }
    if file_path.ends_with("app.vue") {
        return "app_root";
    }
    if file_path.contains("nova-components/") {
        return "nova_component";
    }
    if Regex::new(r"resources/(?:js|assets/js)/components/")
        .unwrap()
        .is_match(file_path)
    {
        return "laravel_component";
    }
    "unknown"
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

pub fn resolve_vue_framework(ctx: &ResolveCtx) -> Vec<WebEdge> {
    resolve_vue_internal(ctx, true, None, None)
}

/// WP-E owns base Vue components/renders; WP-E2 still contributes Nuxt entry
/// point and dynamic component-reference edges on Nuxt projects.
pub fn resolve_vue_extras(ctx: &ResolveCtx) -> Vec<WebEdge> {
    resolve_vue_internal(ctx, false, None, None)
}

/// Scoped Vue resolution: `renders_component`/`uses_composable` (when enabled)
/// are always computed for all `.vue` files from cached symbol metadata; the
/// `references_component` and `nuxt_entry_point` loops honour `ref_scope` and
/// `entry_scope` (`None` = all files).
pub(crate) fn resolve_vue_scoped(
    ctx: &ResolveCtx,
    include_component_edges: bool,
    ref_scope: Option<&HashSet<i64>>,
    entry_scope: Option<&HashSet<i64>>,
) -> Vec<WebEdge> {
    resolve_vue_internal(ctx, include_component_edges, ref_scope, entry_scope)
}

fn resolve_vue_internal(
    ctx: &ResolveCtx,
    include_component_edges: bool,
    ref_scope: Option<&HashSet<i64>>,
    entry_scope: Option<&HashSet<i64>>,
) -> Vec<WebEdge> {
    let files = ctx.files;
    let in_ref_scope = |id: i64| ref_scope.map(|s| s.contains(&id)).unwrap_or(true);
    let in_entry_scope = |id: i64| entry_scope.map(|s| s.contains(&id)).unwrap_or(true);
    let mut edges = Vec::new();

    let vue_files: Vec<&FileRow> = files.iter().filter(|f| f.path.ends_with(".vue")).collect();
    static USE_PATH_RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let use_re = USE_PATH_RE.get_or_init(|| Regex::new(r"/use[A-Z]").unwrap());
    let composable_files: Vec<&FileRow> = files
        .iter()
        .filter(|f| {
            (f.path.ends_with(".ts") || f.path.ends_with(".js")) && use_re.is_match(&f.path)
        })
        .collect();

    let mut preload_ids: Vec<i64> = vue_files.iter().map(|f| f.id).collect();
    preload_ids.extend(composable_files.iter().map(|f| f.id));
    ctx.preload_symbols(&preload_ids);

    // nuxt.config component configs (first config found wins).
    let mut nuxt_configs: Vec<NuxtComponentConfig> = Vec::new();
    for f in files {
        let base = f.path.rsplit('/').next().unwrap_or(&f.path);
        if matches!(
            base,
            "nuxt.config.ts" | "nuxt.config.js" | "nuxt.config.mjs"
        ) {
            if let Some(src) = ctx.read_source(&f.path) {
                let parsed = parse_nuxt_components_config(&src);
                if !parsed.is_empty() {
                    nuxt_configs = parsed;
                    break;
                }
            }
        }
    }

    // Component name → symbolId + file path.
    let mut component_name_to_symbol: HashMap<String, String> = HashMap::new();
    let mut component_name_to_file: HashMap<String, String> = HashMap::new();
    for file in &vue_files {
        let symbols = ctx.symbols_for(file.id);
        let Some(comp_sym) = first_class(&symbols) else {
            continue;
        };
        component_name_to_symbol.insert(comp_sym.name.clone(), comp_sym.symbol_id.clone());
        component_name_to_file.insert(comp_sym.name.clone(), file.path.clone());
        for alias in nuxt_auto_import_aliases(&file.path, &nuxt_configs) {
            if !component_name_to_symbol.contains_key(&alias) {
                component_name_to_symbol.insert(alias.clone(), comp_sym.symbol_id.clone());
                component_name_to_file.insert(alias, file.path.clone());
            }
        }
    }

    // Composable function name → symbolId.
    let mut composable_map: HashMap<String, String> = HashMap::new();
    for file in &composable_files {
        let symbols = ctx.symbols_for(file.id);
        for sym in symbols.iter() {
            if sym.kind == "function" && sym.name.starts_with("use") {
                composable_map.insert(sym.name.clone(), sym.symbol_id.clone());
            }
        }
    }

    // Import candidates (last two distinct paths per name).
    #[derive(Clone)]
    struct Candidates {
        last: String,
        previous: Option<String>,
    }
    let mut import_candidates: HashMap<String, Candidates> = HashMap::new();
    let add_candidate = |map: &mut HashMap<String, Candidates>, name: &str, path: &str| {
        if let Some(current) = map.get_mut(name) {
            if current.last != path {
                let old_last = current.last.clone();
                current.previous = Some(old_last);
                current.last = path.to_string();
            }
        } else {
            map.insert(
                name.to_string(),
                Candidates {
                    last: path.to_string(),
                    previous: None,
                },
            );
        }
    };
    for file in &vue_files {
        let comp_name = file
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&file.path)
            .trim_end_matches(".vue");
        if comp_name.is_empty() {
            continue;
        }
        add_candidate(&mut import_candidates, comp_name, &file.path);
        add_candidate(
            &mut import_candidates,
            &scan::to_kebab_case(comp_name),
            &file.path,
        );
        add_candidate(
            &mut import_candidates,
            &scan::to_pascal_case(comp_name),
            &file.path,
        );
        for alias in nuxt_auto_import_aliases(&file.path, &nuxt_configs) {
            add_candidate(&mut import_candidates, &alias, &file.path);
            add_candidate(
                &mut import_candidates,
                &scan::to_kebab_case(&alias),
                &file.path,
            );
        }
    }
    let get_import = |name: &str, current_path: &str| -> Option<String> {
        import_candidates.get(name).map(|c| {
            if c.last == current_path {
                c.previous.clone().unwrap_or_default()
            } else {
                c.last.clone()
            }
        })
    };

    if include_component_edges {
        for file in &vue_files {
            let symbols = ctx.symbols_for(file.id);
            let Some(comp_sym) = first_class(&symbols) else {
                continue;
            };
            let template_components = metadata_string_array(comp_sym, "templateComponents");
            let composables = metadata_string_array(comp_sym, "composables");

            for tag in &template_components {
                let mut target_symbol_id = component_name_to_symbol
                    .get(tag)
                    .cloned()
                    .or_else(|| {
                        component_name_to_symbol
                            .get(&scan::to_pascal_case(tag))
                            .cloned()
                    })
                    .or_else(|| {
                        component_name_to_symbol
                            .get(&scan::to_kebab_case(tag))
                            .cloned()
                    });
                if target_symbol_id.is_none() {
                    // File-path fallback via imports + auto-registered files.
                    let pascal = scan::to_pascal_case(tag);
                    let kebab = scan::to_kebab_case(tag);
                    let target_path = get_import(tag, &file.path)
                        .filter(|p| !p.is_empty())
                        .or_else(|| get_import(&pascal, &file.path).filter(|p| !p.is_empty()))
                        .or_else(|| get_import(&kebab, &file.path).filter(|p| !p.is_empty()))
                        .or_else(|| component_name_to_file.get(tag).cloned())
                        .or_else(|| component_name_to_file.get(&pascal).cloned())
                        .or_else(|| component_name_to_file.get(&kebab).cloned());
                    if let Some(path) = target_path {
                        if let Some(target_name) = path.rsplit('/').next() {
                            let target_name = target_name.trim_end_matches(".vue");
                            target_symbol_id = component_name_to_symbol.get(target_name).cloned();
                        }
                    }
                }
                if let Some(target_symbol_id) = target_symbol_id {
                    edges.push(
                        WebEdge::new(
                            Endpoint::SymbolId(comp_sym.symbol_id.clone()),
                            Some(Endpoint::SymbolId(target_symbol_id)),
                            "renders_component",
                        )
                        .with_metadata(json!({ "tag": tag })),
                    );
                }
            }
            for composable_name in &composables {
                if let Some(target_id) = composable_map.get(composable_name) {
                    edges.push(
                        WebEdge::new(
                            Endpoint::SymbolId(comp_sym.symbol_id.clone()),
                            Some(Endpoint::SymbolId(target_id.clone())),
                            "uses_composable",
                        )
                        .with_metadata(json!({ "composable": composable_name })),
                    );
                }
            }
        }
    }

    // Dynamic component references from distinctive component names.
    let distinctive: Vec<String> = component_name_to_symbol
        .keys()
        .filter(|name| is_distinctive_component_name(name))
        .cloned()
        .collect();
    if !distinctive.is_empty() {
        let escaped: Vec<String> = distinctive.iter().map(|n| regex::escape(n)).collect();
        if let Ok(re) = Regex::new(&format!(r"\b({})\b", escaped.join("|"))) {
            let mut own_file: HashMap<&str, &str> = HashMap::new();
            for (name, symbol_id) in &component_name_to_symbol {
                if let Some(file) = symbol_id.split("::").next() {
                    own_file.insert(name.as_str(), file);
                }
            }
            for file in files {
                if !matches!(
                    file.language.as_deref(),
                    Some("typescript") | Some("javascript") | Some("vue")
                ) || !in_ref_scope(file.id)
                {
                    continue;
                }
                let Some(source) = ctx.read_source(&file.path) else {
                    continue;
                };
                let source = source.as_str();
                if source.len() > 300_000 || !source.chars().any(|c| c.is_ascii_uppercase()) {
                    continue;
                }
                let mut found: Vec<String> = Vec::new();
                for cap in re.captures_iter(source) {
                    let name = cap[1].to_string();
                    if !found.contains(&name) {
                        found.push(name);
                    }
                }
                for name in found {
                    if own_file.get(name.as_str()) == Some(&file.path.as_str()) {
                        continue;
                    }
                    if let Some(target_id) = component_name_to_symbol.get(&name) {
                        edges.push(
                            WebEdge::new(
                                Endpoint::FileId(file.id),
                                Some(Endpoint::SymbolId(target_id.clone())),
                                "references_component",
                            )
                            .with_metadata(json!({ "name": name, "kind": "dynamic_ref" })),
                        );
                    }
                }
            }
        }
    }

    // Nuxt entry points.
    for file in &vue_files {
        if !in_entry_scope(file.id) || !is_nuxt_entry_point(&file.path) {
            continue;
        }
        let symbols = ctx.symbols_for(file.id);
        let Some(comp_sym) = first_class(&symbols) else {
            continue;
        };
        edges.push(
            WebEdge::new(
                Endpoint::FileId(file.id),
                Some(Endpoint::SymbolId(comp_sym.symbol_id.clone())),
                "nuxt_entry_point",
            )
            .with_metadata(json!({ "entryType": classify_nuxt_entry(&file.path) })),
        );
    }

    edges
}

// Keep unused helpers referenced without warnings.
#[allow(dead_code)]
fn _keep_helpers(language: Language) -> bool {
    ts_js(language) || basename_no_ext("").is_empty()
}
