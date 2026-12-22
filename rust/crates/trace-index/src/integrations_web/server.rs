// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Server-framework integrations: Express, Hono, Fastify and NestJS.
//!
//! Faithful scans of the text-based plugins under
//! `src/indexer/plugins/integration/framework/` including the NestJS Pass-2
//! module / DI / gateway / microservice edge resolution and its declared-vs-
//! emitted gaps (guards/pipes/interceptors are declared but never emitted).

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::Language;

use super::model::{Endpoint, FileExtraction, WebEdge, WebRoute};
use super::ResolveCtx;

fn lang_is(language: Language, allowed: &[Language]) -> bool {
    allowed.contains(&language)
}

fn ts_or_js(language: Language) -> bool {
    lang_is(language, &[Language::TypeScript, Language::JavaScript])
}

// ─────────────────────────────────────────────────────────────────────────
// Express
// ─────────────────────────────────────────────────────────────────────────

fn express_route_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:app|router)\s*\.\s*(get|post|put|delete|patch|head|options)\s*\(\s*['"`]([^'"`]+)['"`]"#)
            .unwrap()
    })
}
fn express_middleware_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?:app|router)\s*\.\s*use\s*\(\s*(?:['"`]|[A-Za-z])"#).unwrap())
}
fn express_error_func_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:app|router)\s*\.\s*use\s*\([^;]*?function\s*\(\s*\w+\s*,\s*\w+\s*,\s*\w+\s*,\s*\w+\s*\)"#,
        )
        .unwrap()
    })
}
fn express_error_arrow_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:app|router)\s*\.\s*use\s*\([^;]*?\(\s*(?:err|error)\s*,\s*\w+\s*,\s*\w+\s*,\s*\w+\s*\)\s*=>"#,
        )
        .unwrap()
    })
}
fn express_param_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:app|router)\s*\.\s*param\s*\(\s*['"`]([^'"`]+)['"`]"#).unwrap()
    })
}

pub fn extract_express(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();

    let routes: Vec<WebRoute> = express_route_re()
        .captures_iter(source)
        .map(|cap| WebRoute {
            method: cap[1].to_ascii_uppercase(),
            uri: cap[2].to_string(),
            ..Default::default()
        })
        .collect();
    if !routes.is_empty() {
        result.framework_role = Some("express_router".into());
        result.routes = routes;
    }

    let has_middleware = express_middleware_re().is_match(source);
    if has_middleware && result.framework_role.is_none() {
        result.framework_role = Some("express_middleware".into());
    }
    let has_error =
        express_error_func_re().is_match(source) || express_error_arrow_re().is_match(source);
    if has_error && result.framework_role.is_none() {
        result.framework_role = Some("express_error_handler".into());
    }
    let has_param = express_param_re().is_match(source);
    if has_param && result.framework_role.is_none() {
        result.framework_role = Some("express_param_handler".into());
    }
    result
}

// ─────────────────────────────────────────────────────────────────────────
// Hono
// ─────────────────────────────────────────────────────────────────────────

fn hono_route_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:app|router|hono)\s*\.\s*(get|post|put|delete|patch|head|options|all)\s*\(\s*['"`]([^'"`]+)['"`]"#)
            .unwrap()
    })
}
fn hono_on_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:app|router|hono)\s*\.\s*on\s*\(\s*['"`]([^'"`]+)['"`]\s*,\s*['"`]([^'"`]+)['"`]"#,
        )
        .unwrap()
    })
}
fn hono_group_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:app|router|hono)\s*\.\s*route\s*\(\s*['"`]([^'"`]+)['"`]\s*,\s*([A-Za-z][\w]*)"#,
        )
        .unwrap()
    })
}
fn hono_mw_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:app|router|hono)\s*\.\s*use\s*\(\s*['"`]([^'"`]+)['"`]\s*,\s*([A-Za-z][\w.]*(?:\s*\(\s*[^)]*\))?)"#,
        )
        .unwrap()
    })
}
fn hono_mw_global_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?:app|router|hono)\s*\.\s*use\s*\(\s*([A-Za-z][\w.]*(?:\s*\(\s*[^)]*\))?)\s*[,)]"#,
        )
        .unwrap()
    })
}

pub fn extract_hono(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();
    let mut routes: Vec<WebRoute> = Vec::new();
    for cap in hono_route_re().captures_iter(source) {
        routes.push(WebRoute {
            method: cap[1].to_ascii_uppercase(),
            uri: cap[2].to_string(),
            ..Default::default()
        });
    }
    for cap in hono_on_re().captures_iter(source) {
        routes.push(WebRoute {
            method: cap[1].to_ascii_uppercase(),
            uri: cap[2].to_string(),
            ..Default::default()
        });
    }
    for cap in hono_group_re().captures_iter(source) {
        routes.push(WebRoute {
            method: "USE".into(),
            uri: cap[1].to_string(),
            ..Default::default()
        });
    }
    if !routes.is_empty() {
        result.framework_role = Some("hono_route".into());
        result.routes.extend(routes);
    }

    let mut middleware_paths: Vec<Option<String>> = Vec::new();
    for cap in hono_mw_path_re().captures_iter(source) {
        middleware_paths.push(Some(cap[1].to_string()));
    }
    for cap in hono_mw_global_re().captures_iter(source) {
        let name = cap[1].trim();
        if name.starts_with('\'') || name.starts_with('"') || name.starts_with('`') {
            continue;
        }
        middleware_paths.push(None);
    }
    if !middleware_paths.is_empty() {
        if result.framework_role.is_none() {
            result.framework_role = Some("hono_middleware".into());
        }
        for path in middleware_paths {
            result.routes.push(WebRoute {
                method: "USE".into(),
                uri: path.unwrap_or_else(|| "/".into()),
                ..Default::default()
            });
        }
    }
    result
}

// ─────────────────────────────────────────────────────────────────────────
// Fastify
// ─────────────────────────────────────────────────────────────────────────

fn fastify_route_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:fastify|app|server|instance)\s*\.\s*(get|post|put|delete|patch|head|options)\s*\(\s*['"`]([^'"`]+)['"`]"#)
            .unwrap()
    })
}
fn fastify_route_obj_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"\.route\s*\(\s*\{[^}]*?method\s*:\s*['"`]([^'"`]+)['"`][^}]*?url\s*:\s*['"`]([^'"`]+)['"`]"#)
            .unwrap()
    })
}
fn fastify_hook_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\.addHook\s*\(\s*['"`]([^'"`]+)['"`]"#).unwrap())
}
fn fastify_register_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"\.register\s*\(\s*([A-Za-z][\w.]*)"#).unwrap())
}

pub fn extract_fastify(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();
    let mut routes: Vec<WebRoute> = Vec::new();
    for cap in fastify_route_re().captures_iter(source) {
        routes.push(WebRoute {
            method: cap[1].to_ascii_uppercase(),
            uri: cap[2].to_string(),
            ..Default::default()
        });
    }
    for cap in fastify_route_obj_re().captures_iter(source) {
        routes.push(WebRoute {
            method: cap[1].to_ascii_uppercase(),
            uri: cap[2].to_string(),
            ..Default::default()
        });
    }
    if !routes.is_empty() {
        result.framework_role = Some("fastify_route".into());
        result.routes = routes;
    }
    if fastify_hook_re().is_match(source) && result.framework_role.is_none() {
        result.framework_role = Some("fastify_hook".into());
    }
    if fastify_register_re().is_match(source) && result.framework_role.is_none() {
        result.framework_role = Some("fastify_plugin".into());
    }
    result
}

// ─────────────────────────────────────────────────────────────────────────
// NestJS
// ─────────────────────────────────────────────────────────────────────────

fn nest_controller_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"@Controller\(\s*['"`]([^'"`]*)['"`]\s*\)"#).unwrap())
}
fn nest_module_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)@Module\(\s*\{([^}]*(?:\{[^}]*\}[^}]*)*)\}\s*\)").unwrap())
}
fn nest_injectable_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@Injectable\(\)").unwrap())
}
fn nest_constructor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?s)constructor\s*\(([^)]*)\)").unwrap())
}
fn nest_constructor_dep_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:private|protected|public|readonly)\s+\w+\s*:\s*(\w+)").unwrap()
    })
}
fn nest_gateway_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@WebSocketGateway\b").unwrap())
}
fn nest_gateway_port_only_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@WebSocketGateway\s*\(\s*(\d+)\s*[,)]").unwrap())
}
fn nest_gateway_head_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@WebSocketGateway\s*\(\s*(?:(\d+)\s*,\s*)?\{").unwrap())
}
fn nest_gateway_ns_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"namespace\s*:\s*['"`]([^'"`]+)['"`]"#).unwrap())
}
fn nest_gateway_cors_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:^|[\s,{])cors\s*:").unwrap())
}
fn nest_websocket_server_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@WebSocketServer\s*\(\s*\)").unwrap())
}
fn nest_subscribe_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"@SubscribeMessage\s*\(\s*['"`]([^'"`]+)['"`]\s*\)"#).unwrap())
}
fn nest_microservice_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"@(MessagePattern|EventPattern)\s*\(").unwrap())
}
fn nest_event_pattern_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"@EventPattern\s*\(\s*['"`]([^'"`]+)['"`]\s*\)"#).unwrap())
}
fn nest_message_string_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"@MessagePattern\s*\(\s*['"`]([^'"`]+)['"`]\s*\)"#).unwrap())
}
fn nest_message_object_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"@MessagePattern\s*\(\s*\{[^}]*cmd\s*:\s*['"`]([^'"`]+)['"`]"#).unwrap()
    })
}

#[derive(Debug, Clone, Default)]
struct GatewayMeta {
    namespace: Option<String>,
    port: Option<u32>,
    cors: bool,
    has_server_injection: bool,
}

fn extract_gateway_meta(source: &str) -> GatewayMeta {
    let mut meta = GatewayMeta {
        has_server_injection: nest_websocket_server_re().is_match(source),
        ..Default::default()
    };
    if let Some(cap) = nest_gateway_port_only_re().captures(source) {
        meta.port = cap[1].parse::<u32>().ok();
    }
    if let Some(head) = nest_gateway_head_re().find(source) {
        // The match ends at the opening `{`.
        let open_brace = head.end() - 1;
        // Slice the balanced braces starting at open_brace.
        let bytes = source.as_bytes();
        let mut depth = 0i32;
        let mut end = None;
        for (offset, byte) in bytes.iter().enumerate().skip(open_brace) {
            match byte {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(offset);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(end) = end {
            let body = &source[open_brace + 1..end];
            if let Some(ns_cap) = nest_gateway_ns_re().captures(body) {
                meta.namespace = Some(ns_cap[1].to_string());
            }
            if nest_gateway_cors_re().is_match(body) {
                meta.cors = true;
            }
        }
        // If the head also captured a positional port, it overrides the
        // port-only match (TS does this after portOnly).
        if let Some(cap) = nest_gateway_head_re().captures(source) {
            if let Some(port) = cap.get(1) {
                meta.port = port.as_str().parse::<u32>().ok();
            }
        }
    }
    meta
}

fn extract_controller_routes(source: &str) -> Vec<WebRoute> {
    let base_path = nest_controller_re()
        .captures(source)
        .map(|c| c[1].to_string())
        .unwrap_or_default();
    let mut routes = Vec::new();
    for method in ["Get", "Post", "Put", "Delete", "Patch", "Head", "Options"] {
        let re = Regex::new(&format!(r#"@{}\(\s*(?:['"`]([^'"`]*)['"`])?\s*\)"#, method)).unwrap();
        for cap in re.captures_iter(source) {
            let method_path = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let mut segments: Vec<&str> = Vec::new();
            if !base_path.is_empty() {
                segments.push(&base_path);
            }
            if !method_path.is_empty() {
                segments.push(method_path);
            }
            let joined = segments.join("/");
            let mut uri = format!("/{}", joined);
            while uri.contains("//") {
                uri = uri.replace("//", "/");
            }
            let uri = if uri.is_empty() { "/".to_string() } else { uri };
            routes.push(WebRoute {
                method: method.to_ascii_uppercase(),
                uri,
                ..Default::default()
            });
        }
    }
    routes
}

fn extract_module_array(body: &str, prop: &str) -> Vec<String> {
    let pattern = format!(r"(?s){}\s*:\s*\[([^\]]*?)\]", regex::escape(prop));
    let Ok(re) = Regex::new(&pattern) else {
        return Vec::new();
    };
    let Some(cap) = re.captures(body) else {
        return Vec::new();
    };
    cap[1]
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

#[derive(Debug, Clone, Default)]
struct ModuleInfo {
    imports: Vec<String>,
    providers: Vec<String>,
}

fn extract_module_info(source: &str) -> Option<ModuleInfo> {
    let cap = nest_module_re().captures(source)?;
    let body = &cap[1];
    Some(ModuleInfo {
        imports: extract_module_array(body, "imports"),
        providers: extract_module_array(body, "providers"),
    })
}

fn extract_constructor_deps(source: &str) -> Vec<String> {
    let Some(cap) = nest_constructor_re().captures(source) else {
        return Vec::new();
    };
    nest_constructor_dep_re()
        .captures_iter(&cap[1])
        .map(|c| c[1].to_string())
        .collect()
}

fn extract_gateway_events(source: &str) -> Vec<String> {
    nest_subscribe_re()
        .captures_iter(source)
        .map(|c| c[1].to_string())
        .collect()
}

fn extract_microservice_patterns(source: &str) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    for cap in nest_event_pattern_re().captures_iter(source) {
        out.push(("event", cap[1].to_string()));
    }
    for cap in nest_message_string_re().captures_iter(source) {
        out.push(("message", cap[1].to_string()));
    }
    for cap in nest_message_object_re().captures_iter(source) {
        out.push(("message", cap[1].to_string()));
    }
    out
}

pub fn extract_nestjs(source: &str, language: Language) -> FileExtraction {
    if language != Language::TypeScript {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();

    if source.contains("@Controller") {
        result.routes = extract_controller_routes(source);
        result.framework_role = Some("nest_controller".into());
    }
    if source.contains("@Module") && extract_module_info(source).is_some() {
        result.framework_role = Some("nest_module".into());
    }
    if nest_injectable_re().is_match(source) && result.framework_role.is_none() {
        result.framework_role = Some("nest_injectable".into());
    }
    if nest_gateway_re().is_match(source) {
        result.framework_role = Some("nest_gateway".into());
        let meta = extract_gateway_meta(source);
        let events = extract_gateway_events(source);
        if let Some(ns) = &meta.namespace {
            let mut obj = Map::new();
            if let Some(port) = meta.port {
                obj.insert("port".into(), json!(port));
            }
            obj.insert("cors".into(), json!(meta.cors));
            obj.insert(
                "hasServerInjection".into(),
                json!(meta.has_server_injection),
            );
            result.routes.push(WebRoute {
                method: "NAMESPACE".into(),
                uri: ns.clone(),
                metadata: Some(Value::Object(obj)),
                ..Default::default()
            });
        }
        for evt in events {
            let mut obj = Map::new();
            if let Some(ns) = &meta.namespace {
                obj.insert("namespace".into(), json!(ns));
            }
            if let Some(port) = meta.port {
                obj.insert("port".into(), json!(port));
            }
            result.routes.push(WebRoute {
                method: "WS".into(),
                uri: evt,
                metadata: if obj.is_empty() {
                    None
                } else {
                    Some(Value::Object(obj))
                },
                ..Default::default()
            });
        }
    }
    if nest_microservice_re().is_match(source) {
        if result.framework_role.is_none() {
            result.framework_role = Some("nest_microservice".into());
        }
        let patterns = extract_microservice_patterns(source);
        for (kind, pattern) in patterns {
            result.routes.push(WebRoute {
                method: if kind == "message" { "MSG" } else { "EVT" }.into(),
                uri: pattern,
                ..Default::default()
            });
        }
    }
    result
}

fn symbol_endpoint(sym: &trace_core::SymbolRow) -> Endpoint {
    Endpoint::SymbolId(sym.symbol_id.clone())
}

pub fn resolve_nestjs(ctx: &ResolveCtx) -> Vec<WebEdge> {
    resolve_nestjs_scoped(ctx, None, None)
}

/// Scoped NestJS resolution: `cross_scope` gates module/DI edges (whose targets
/// come from global FQN/class maps) and `self_scope` gates gateway/microservice
/// self-loops (`None` = all TypeScript files).
pub(crate) fn resolve_nestjs_scoped(
    ctx: &ResolveCtx,
    cross_scope: Option<&HashSet<i64>>,
    self_scope: Option<&HashSet<i64>>,
) -> Vec<WebEdge> {
    let store = ctx.store;
    let mut edges = Vec::new();

    let ts_ids: Vec<i64> = ctx
        .files
        .iter()
        .filter(|f| f.language.as_deref() == Some("typescript"))
        .map(|f| f.id)
        .collect();
    ctx.preload_symbols(&ts_ids);

    // class name → symbol (last wins over all TS files, matching TS map).
    let mut class_by_name: HashMap<String, trace_core::SymbolRow> = HashMap::new();
    for file in ctx.files {
        if file.language.as_deref() != Some("typescript") {
            continue;
        }
        for sym in ctx.symbols_for(file.id).iter() {
            if sym.kind == "class" {
                class_by_name.insert(sym.name.clone(), sym.clone());
            }
        }
    }

    let mut fqn_cache: HashMap<String, Option<trace_core::SymbolRow>> = HashMap::new();
    let mut resolve = |name: &str| -> Option<trace_core::SymbolRow> {
        if let Some(cached) = fqn_cache.get(name) {
            return cached.clone();
        }
        let found = store
            .find_symbols_by_fqn(name)
            .ok()
            .and_then(|mut found| found.drain(..).next())
            .or_else(|| class_by_name.get(name).cloned());
        fqn_cache.insert(name.to_string(), found.clone());
        found
    };

    for file in ctx.files {
        if file.language.as_deref() != Some("typescript") {
            continue;
        }
        let in_cross = cross_scope.map(|s| s.contains(&file.id)).unwrap_or(true);
        let in_self = self_scope.map(|s| s.contains(&file.id)).unwrap_or(true);
        if !in_cross && !in_self {
            continue;
        }
        let Some(source) = ctx.read_source(&file.path) else {
            continue;
        };
        let source = source.as_str();
        let symbols = ctx.symbols_for(file.id);
        let first_class = symbols.iter().find(|s| s.kind == "class");

        if in_cross {
            if let Some(info) = extract_module_info(source) {
                if let Some(module_class) = first_class {
                    for imp in &info.imports {
                        if let Some(target) = resolve(imp) {
                            edges.push(WebEdge::new(
                                symbol_endpoint(module_class),
                                Some(symbol_endpoint(&target)),
                                "nest_module_imports",
                            ));
                        }
                    }
                    for prov in &info.providers {
                        if let Some(target) = resolve(prov) {
                            edges.push(WebEdge::new(
                                symbol_endpoint(module_class),
                                Some(symbol_endpoint(&target)),
                                "nest_provides",
                            ));
                        }
                    }
                }
            }

            let deps = extract_constructor_deps(source);
            if !deps.is_empty() {
                if let Some(cls) = first_class {
                    for dep in deps {
                        if let Some(target) = resolve(&dep) {
                            edges.push(
                                WebEdge::new(
                                    symbol_endpoint(cls),
                                    Some(symbol_endpoint(&target)),
                                    "nest_injects",
                                )
                                .with_metadata(json!({ "dependency": dep })),
                            );
                        }
                    }
                }
            }
        }

        if !in_self {
            continue;
        }

        if nest_gateway_re().is_match(source) {
            let events = extract_gateway_events(source);
            if !events.is_empty() {
                if let Some(cls) = first_class {
                    let meta = extract_gateway_meta(source);
                    let mut obj = Map::new();
                    obj.insert("count".into(), json!(events.len()));
                    obj.insert("events".into(), json!(events));
                    if let Some(ns) = &meta.namespace {
                        obj.insert("namespace".into(), json!(ns));
                    }
                    if let Some(port) = meta.port {
                        obj.insert("port".into(), json!(port));
                    }
                    edges.push(
                        WebEdge::new(
                            symbol_endpoint(cls),
                            Some(symbol_endpoint(cls)),
                            "nest_gateway_event",
                        )
                        .with_tier("ast_inferred")
                        .with_metadata(Value::Object(obj)),
                    );
                }
            }
        }

        if nest_microservice_re().is_match(source) {
            let patterns = extract_microservice_patterns(source);
            let messages: Vec<String> = patterns
                .iter()
                .filter(|(k, _)| *k == "message")
                .map(|(_, p)| p.clone())
                .collect();
            let events: Vec<String> = patterns
                .iter()
                .filter(|(k, _)| *k == "event")
                .map(|(_, p)| p.clone())
                .collect();
            if !messages.is_empty() || !events.is_empty() {
                if let Some(cls) = first_class {
                    if !messages.is_empty() {
                        edges.push(
                            WebEdge::new(
                                symbol_endpoint(cls),
                                Some(symbol_endpoint(cls)),
                                "nest_message_pattern",
                            )
                            .with_tier("ast_inferred")
                            .with_metadata(json!({
                                "count": messages.len(),
                                "patterns": messages,
                            })),
                        );
                    }
                    if !events.is_empty() {
                        edges.push(
                            WebEdge::new(
                                symbol_endpoint(cls),
                                Some(symbol_endpoint(cls)),
                                "nest_event_pattern",
                            )
                            .with_tier("ast_inferred")
                            .with_metadata(json!({
                                "count": events.len(),
                                "patterns": events,
                            })),
                        );
                    }
                }
            }
        }
    }

    edges
}
