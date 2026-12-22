// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of the core Laravel extractors:
//! - `src/indexer/plugins/integration/framework/laravel/routes.ts`
//! - `src/indexer/plugins/integration/framework/laravel/eloquent.ts`
//!
//! Routes become `routes` rows (`framework_role = "route"`); Eloquent models
//! produce FQN-resolved `has_many` / `belongs_to` / ... symbol→symbol edges
//! (`framework_role = "model"`). Like TS, `routes_to` / `middleware_guards`
//! edges are never emitted (they live in the `routes` table).

use std::collections::HashMap;
use std::sync::Arc;

use super::{Endpoint, IntegrationEdge, IntegrationOutput, RawRoute};
use crate::regex_base::{cached_regex, static_regex};
use regex::Regex;

/// True for Laravel route files (`routes/*.php`), matching TS `isRouteFile`.
pub fn is_route_file(path: &str) -> bool {
    static_regex(r"routes/[\w-]+\.php$")
        .expect("valid route file regex")
        .is_match(path)
}

/// True when the PHP source declares an Eloquent model class.
pub fn is_eloquent_model(source: &str) -> bool {
    eloquent_class_re().is_match(source)
}

fn eloquent_class_re() -> &'static Regex {
    static_regex(r"class\s+(\w+)\s+extends\s+(?:\\?(?:Illuminate\\Database\\Eloquent\\)?)?Model\b")
        .expect("valid eloquent class regex")
}

#[derive(Clone, Default, PartialEq, Debug)]
struct GroupContext {
    namespace: Option<String>,
    prefix: Option<String>,
    middleware: Vec<String>,
    controller: Option<String>,
}

enum GroupKind {
    Chain,
    Array,
}

struct GroupHeader {
    start: usize,
    body_start: usize,
    kind: GroupKind,
    spec: String,
}

const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "options", "any"];

const RESOURCE_METHODS: &[(&str, &str, &str)] = &[
    ("GET", "", "index"),
    ("GET", "/create", "create"),
    ("POST", "", "store"),
    ("GET", "/{id}", "show"),
    ("GET", "/{id}/edit", "edit"),
    ("PUT", "/{id}", "update"),
    ("DELETE", "/{id}", "destroy"),
];

const API_RESOURCE_METHODS: &[(&str, &str, &str)] = &[
    ("GET", "", "index"),
    ("POST", "", "store"),
    ("GET", "/{id}", "show"),
    ("PUT", "/{id}", "update"),
    ("DELETE", "/{id}", "destroy"),
];

fn method_pattern() -> String {
    HTTP_METHODS.join("|")
}

/// Extract all routes from a PHP route file source (Laravel 6–13 patterns).
pub fn extract_routes(source: &str) -> Vec<RawRoute> {
    let use_map = build_use_map(source);
    let mut routes: Vec<RawRoute> = Vec::new();
    walk_scope(source, &use_map, &mut routes, &GroupContext::default());
    dedupe_routes(routes)
}

fn build_use_map(source: &str) -> HashMap<String, String> {
    let re = static_regex(r"use\s+([\w\\]+?)(?:\s+as\s+(\w+))?;").expect("valid use regex");
    let mut map = HashMap::new();
    for caps in re.captures_iter(source) {
        let fqn = caps[1].to_string();
        let alias = caps
            .get(2)
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| fqn.split('\\').next_back().unwrap_or(&fqn).to_string());
        map.insert(alias, fqn);
    }
    map
}

fn resolve_class(
    reference: &str,
    use_map: &HashMap<String, String>,
    namespace: Option<&str>,
) -> String {
    let reference = reference.trim();
    if let Some(inner) = reference.strip_suffix("::class") {
        let inner = inner.trim_start_matches('\\');
        if inner.contains('\\') {
            return inner.to_string();
        }
        return use_map
            .get(inner)
            .cloned()
            .unwrap_or_else(|| inner.to_string());
    }
    if !reference.contains("::") && !reference.contains('@') {
        if reference.contains('\\') {
            return reference.trim_start_matches('\\').to_string();
        }
        if let Some(ns) = namespace {
            return format!("{ns}\\{reference}");
        }
        return use_map
            .get(reference)
            .cloned()
            .unwrap_or_else(|| reference.to_string());
    }
    reference.to_string()
}

fn apply_prefix(uri: &str, prefix: Option<&str>) -> String {
    match prefix {
        None => uri.to_string(),
        Some(prefix) => {
            let normalized_prefix = if prefix.starts_with('/') {
                prefix.to_string()
            } else {
                format!("/{prefix}")
            };
            let normalized_uri = if uri.starts_with('/') {
                uri.to_string()
            } else {
                format!("/{uri}")
            };
            format!("{normalized_prefix}{normalized_uri}")
        }
    }
}

fn merge_middleware(parent: &[String], local: &[String]) -> Vec<String> {
    let mut result = parent.to_vec();
    for item in local {
        if !result.contains(item) {
            result.push(item.clone());
        }
    }
    result
}

fn dedupe_routes(routes: Vec<RawRoute>) -> Vec<RawRoute> {
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<RawRoute> = Vec::new();
    for route in routes {
        let key = format!("{} {}", route.method, route.uri);
        match by_key.get(&key) {
            None => {
                by_key.insert(key, out.len());
                out.push(route);
            }
            Some(&idx) => {
                let existing = &mut out[idx];
                if existing.controller_ref.is_none() && route.controller_ref.is_some() {
                    existing.controller_ref = route.controller_ref.clone();
                }
                if existing.name.is_none() && route.name.is_some() {
                    existing.name = route.name.clone();
                }
                let merged = merge_middleware(&existing.middleware, &route.middleware);
                if !merged.is_empty() {
                    existing.middleware = merged;
                }
            }
        }
    }
    out
}

fn walk_scope(
    scope: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    let masked = mask_and_recurse_groups(scope, use_map, routes, ctx);
    if let Some(controller) = &ctx.controller {
        extract_controller_group_routes(&masked, controller, ctx, routes);
    }
    extract_simple_routes(&masked, use_map, routes, ctx);
    extract_resource_routes(&masked, use_map, routes, ctx);
    extract_inline_routes(&masked, use_map, routes, ctx);
}

fn find_next_group_header(scope: &str) -> Option<GroupHeader> {
    let chain_re = static_regex(
        r"Route::((?:(?:namespace|prefix|middleware|controller|name|domain|scopeBindings|withoutMiddleware|as|where|whereNumber|whereUuid)\s*\([^)]*\)\s*->\s*)+)group\s*\(\s*(?:function\s*\([^)]*\)\s*(?:use\s*\([^)]*\)\s*)?|\([^)]*\)\s*=>\s*)\{",
    )
    .expect("valid group chain regex");
    let array_re = static_regex(
        r"Route::group\s*\(\s*(\[(?:[^\[\]]|\[[^\]]*\])*\])\s*,\s*(?:function\s*\([^)]*\)\s*(?:use\s*\([^)]*\)\s*)?|\([^)]*\)\s*=>\s*)\{",
    )
    .expect("valid group array regex");

    let mut best: Option<GroupHeader> = None;
    for (re, kind) in [(&chain_re, GroupKind::Chain), (&array_re, GroupKind::Array)] {
        if let Some(m) = re.captures(scope) {
            let whole = m.get(0).unwrap();
            let start = whole.start();
            if best.as_ref().map(|b| start < b.start).unwrap_or(true) {
                best = Some(GroupHeader {
                    start,
                    body_start: whole.end(),
                    kind,
                    spec: m.get(1).map(|g| g.as_str().to_string()).unwrap_or_default(),
                });
            }
        }
    }
    best
}

fn blank_span(source: &str, start: usize, end: usize) -> String {
    let mut out = String::with_capacity(source.len());
    out.push_str(&source[..start]);
    out.push_str(&" ".repeat(end.saturating_sub(start)));
    out.push_str(&source[end..]);
    out
}

fn extract_group_body(source: &str, start: usize) -> Option<&str> {
    let bytes = source.as_bytes();
    let mut depth = 1i32;
    let mut i = start;
    while i < bytes.len() && depth > 0 {
        if bytes[i] == b'{' {
            depth += 1;
        } else if bytes[i] == b'}' {
            depth -= 1;
        }
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    Some(&source[start..i - 1])
}

fn mask_and_recurse_groups(
    scope: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) -> String {
    let mut working = scope.to_string();
    for _ in 0..10_000 {
        let Some(header) = find_next_group_header(&working) else {
            break;
        };
        let Some(body) = extract_group_body(&working, header.body_start).map(str::to_string) else {
            working = blank_span(&working, header.start, header.body_start);
            continue;
        };
        let span_end = header.body_start + body.len() + 1;
        let merged = merge_group_context(ctx, &header, use_map);
        walk_scope(&body, use_map, routes, &merged);
        working = blank_span(&working, header.start, span_end);
    }
    working
}

fn merge_group_context(
    parent: &GroupContext,
    header: &GroupHeader,
    use_map: &HashMap<String, String>,
) -> GroupContext {
    let mut ctx = parent.clone();
    let (prefix, namespace, controller, middleware): (
        Option<String>,
        Option<String>,
        Option<String>,
        Vec<String>,
    ) = match header.kind {
        GroupKind::Array => {
            let a = &header.spec;
            let prefix = capture_first(&field_regex("prefix").expect("prefix regex"), a);
            let namespace = capture_first(&field_regex("namespace").expect("ns regex"), a);
            let controller = static_regex(r#"['"]controller['"]\s*=>\s*([\w\\]+::class)"#)
                .expect("controller regex")
                .captures(a)
                .map(|c| c[1].to_string());
            let mw_re = static_regex(r#"['"]middleware['"]\s*=>\s*(\[[^\]]*\]|['"][^'"]+['"])"#)
                .expect("middleware regex");
            let middleware = mw_re
                .captures(a)
                .map(|mw| parse_middleware_arg(&mw[1]))
                .unwrap_or_default();
            (prefix, namespace, controller, middleware)
        }
        GroupKind::Chain => {
            let chain = &header.spec;
            let prefix = capture_first(
                static_regex(r#"prefix\s*\(\s*['"]([^'"]+)['"]\s*\)"#).expect("prefix regex"),
                chain,
            );
            let namespace = capture_first(
                static_regex(r#"namespace\s*\(\s*['"]([^'"]+)['"]\s*\)"#).expect("ns regex"),
                chain,
            );
            let controller = static_regex(r"controller\s*\(\s*([\w\\]+::class)\s*\)")
                .expect("controller regex")
                .captures(chain)
                .map(|c| c[1].to_string());
            let middleware = parse_lead_middleware(chain);
            (prefix, namespace, controller, middleware)
        }
    };

    if let Some(prefix) = prefix {
        let p = prefix.trim_matches('/');
        if !p.is_empty() {
            ctx.prefix = Some(match &parent.prefix {
                Some(parent_prefix) => format!("{parent_prefix}/{p}"),
                None => p.to_string(),
            });
        }
    }
    if let Some(namespace) = namespace {
        ctx.namespace = Some(match &parent.namespace {
            Some(parent_ns) => format!("{parent_ns}\\{namespace}"),
            None => namespace,
        });
    }
    if !middleware.is_empty() {
        ctx.middleware = merge_middleware(&parent.middleware, &middleware);
    }
    if let Some(controller) = controller {
        let resolved = resolve_class(&controller, use_map, ctx.namespace.as_deref());
        ctx.controller = Some(resolved);
    }

    ctx
}

fn field_regex(field: &str) -> Result<Arc<Regex>, regex::Error> {
    cached_regex(&format!(r#"['"]{field}['"]\s*=>\s*['"]([^'"]+)['"]"#))
}

fn capture_first(re: &Regex, input: &str) -> Option<String> {
    re.captures(input).map(|c| c[1].to_string())
}

fn parse_middleware_arg(arg: &str) -> Vec<String> {
    let trimmed = arg.trim();
    if trimmed.starts_with('[') {
        let string_re = static_regex(r#"['"]([^'"]+)['"]"#).expect("string regex");
        return string_re
            .captures_iter(trimmed)
            .map(|c| c[1].to_string())
            .collect();
    }
    static_regex(r#"['"]([^'"]+)['"]"#)
        .expect("string regex")
        .captures(trimmed)
        .map(|c| vec![c[1].to_string()])
        .unwrap_or_default()
}

fn parse_lead_middleware(lead: &str) -> Vec<String> {
    let re = static_regex(r#"middleware\s*\(\s*(['"\[][^)]*)\)"#).expect("lead middleware regex");
    match re.captures(lead) {
        Some(m) => parse_middleware_arg(&m[1]),
        None => Vec::new(),
    }
}

fn parse_lead_name(lead: &str) -> Option<String> {
    capture_first(
        static_regex(r#"(?:name|as)\s*\(\s*['"]([^'"]+)['"]\s*\)"#).expect("lead name regex"),
        lead,
    )
}

fn extract_chained_name(chain: &str) -> Option<String> {
    capture_first(
        static_regex(r#"->name\s*\(\s*['"]([^'"]+)['"]\s*\)"#).expect("chained name regex"),
        chain,
    )
}

fn extract_chained_middleware(chain: &str) -> Vec<String> {
    let re = static_regex(r#"->middleware\s*\(\s*(['"\[].*?)\s*\)"#).expect("chained mw regex");
    match re.captures(chain) {
        Some(m) => parse_middleware_arg(&m[1]),
        None => Vec::new(),
    }
}

fn extract_target_controller(
    rest: &str,
    use_map: &HashMap<String, String>,
    ctx: &GroupContext,
) -> Option<String> {
    // [Controller::class, 'method']
    if let Some(m) = static_regex(r#"^\s*,\s*\[\s*([\w\\]+::class)\s*,\s*['"]([^'"]+)['"]\s*\]"#)
        .expect("array target regex")
        .captures(rest)
    {
        return Some(format!(
            "{}::{}",
            resolve_class(&m[1], use_map, ctx.namespace.as_deref()),
            &m[2]
        ));
    }
    // 'Controller@method'
    if let Some(m) = static_regex(r#"^\s*,\s*['"]([^'"]+@[^'"]+)['"]"#)
        .expect("string target regex")
        .captures(rest)
    {
        let parts: Vec<&str> = m[1].splitn(2, '@').collect();
        return Some(format!(
            "{}::{}",
            resolve_class(parts[0], use_map, ctx.namespace.as_deref()),
            parts.get(1).copied().unwrap_or("")
        ));
    }
    // Invokable: Controller::class
    if let Some(m) = static_regex(r"^\s*,\s*([\w\\]+::class)\s*\)")
        .expect("invokable target regex")
        .captures(rest)
    {
        return Some(format!(
            "{}::__invoke",
            resolve_class(&m[1], use_map, ctx.namespace.as_deref())
        ));
    }
    // Short action string inside a Route::controller() group
    if let Some(m) = static_regex(r#"^\s*,\s*['"]([^'"@/]+)['"]"#)
        .expect("short action regex")
        .captures(rest)
    {
        if let Some(controller) = &ctx.controller {
            return Some(format!("{controller}::{}", &m[1]));
        }
    }
    None
}

fn extract_controller_group_routes(
    body: &str,
    controller_fqn: &str,
    ctx: &GroupContext,
    routes: &mut Vec<RawRoute>,
) {
    let pattern = format!(
        r#"Route::({})\s*\(\s*['"]([^'"]+)['"]\s*,\s*['"]([^'"]+)['"]\s*\)([^;]*);"#,
        method_pattern()
    );
    let re = cached_regex(&pattern).expect("valid controller group regex");
    for m in re.captures_iter(body) {
        let method = m[1].to_ascii_uppercase();
        let uri = apply_prefix(&m[2], ctx.prefix.as_deref());
        let action = &m[3];
        let chain = &m[4];
        let name = extract_chained_name(chain);
        let chain_middleware = extract_chained_middleware(chain);
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_ref: Some(format!("{controller_fqn}::{action}")),
            middleware,
            line: None,
            metadata: None,
        });
    }
}

fn extract_simple_routes(
    source: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    let mp = method_pattern();

    // 1. Array syntax: Route::get('/path', [Controller::class, 'method'])
    let array_pattern = format!(
        r#"Route::({mp})\s*\(\s*['"]([^'"]+)['"]\s*,\s*\[\s*([\w\\]+::class)\s*,\s*['"]([^'"]+)['"]\s*\]\s*\)([^;]*);"#
    );
    let array_re = cached_regex(&array_pattern).expect("array route regex");
    for m in array_re.captures_iter(source) {
        let method = m[1].to_ascii_uppercase();
        let uri = apply_prefix(&m[2], ctx.prefix.as_deref());
        let controller_fqn = resolve_class(&m[3], use_map, ctx.namespace.as_deref());
        let action = &m[4];
        let chain = &m[5];
        let name = extract_chained_name(chain);
        let chain_middleware = extract_chained_middleware(chain);
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_ref: Some(format!("{controller_fqn}::{action}")),
            middleware,
            line: None,
            metadata: None,
        });
    }

    // 2. String syntax: Route::get('/path', 'Controller@method')
    let string_pattern =
        format!(r#"Route::({mp})\s*\(\s*['"]([^'"]+)['"]\s*,\s*'([^']+@[^']+)'\s*\)([^;]*);"#);
    push_string_routes(source, &string_pattern, use_map, routes, ctx);

    // 3. Double-quoted string syntax
    let string_dq_pattern =
        format!(r#"Route::({mp})\s*\(\s*['"]([^'"]+)['"]\s*,\s*"([^"]+@[^"]+)"\s*\)([^;]*);"#);
    push_string_routes(source, &string_dq_pattern, use_map, routes, ctx);

    // 4. Invokable controller: Route::get('/path', Controller::class)
    let invokable_pattern =
        format!(r#"Route::({mp})\s*\(\s*['\"]([^'\"]+)['\"]\s*,\s*([\w\\]+::class)\s*\)([^;]*);"#);
    let invokable_re = cached_regex(&invokable_pattern).expect("invokable route regex");
    for m in invokable_re.captures_iter(source) {
        let method = m[1].to_ascii_uppercase();
        let uri = apply_prefix(&m[2], ctx.prefix.as_deref());
        let controller_fqn = resolve_class(&m[3], use_map, ctx.namespace.as_deref());
        let chain = &m[4];
        let name = extract_chained_name(chain);
        let chain_middleware = extract_chained_middleware(chain);
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_ref: Some(format!("{controller_fqn}::__invoke")),
            middleware,
            line: None,
            metadata: None,
        });
    }
}

fn push_string_routes(
    source: &str,
    pattern: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    let re = cached_regex(pattern).expect("string route regex");
    for m in re.captures_iter(source) {
        let method = m[1].to_ascii_uppercase();
        let uri = apply_prefix(&m[2], ctx.prefix.as_deref());
        let controller_action = &m[3];
        let parts: Vec<&str> = controller_action.splitn(2, '@').collect();
        let controller_fqn = resolve_class(parts[0], use_map, ctx.namespace.as_deref());
        let action = parts.get(1).copied().unwrap_or("");
        let chain = &m[4];
        let name = extract_chained_name(chain);
        let chain_middleware = extract_chained_middleware(chain);
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_ref: Some(format!("{controller_fqn}::{action}")),
            middleware,
            line: None,
            metadata: None,
        });
    }
}

fn extract_resource_routes(
    source: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    let class_re = static_regex(
        r#"Route::(resource|apiResource)\s*\(\s*['\"]([^'\"]+)['\"]\s*,\s*([\w\\]+::class)\s*\)([^;]*);"#,
    )
    .expect("resource class regex");
    for m in class_re.captures_iter(source) {
        let is_api = &m[1] == "apiResource";
        let prefix = &m[2];
        let controller_fqn = resolve_class(&m[3], use_map, ctx.namespace.as_deref());
        let chain = &m[4];
        let chain_middleware = extract_chained_middleware(chain);
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        let methods = if is_api {
            API_RESOURCE_METHODS
        } else {
            RESOURCE_METHODS
        };
        for (http_method, suffix, action) in methods {
            let uri = apply_prefix(&format!("/{prefix}{suffix}"), ctx.prefix.as_deref());
            routes.push(RawRoute {
                method: (*http_method).to_string(),
                uri,
                name: Some(format!("{prefix}.{action}")),
                controller_ref: Some(format!("{controller_fqn}::{action}")),
                middleware: middleware.clone(),
                line: None,
                metadata: None,
            });
        }
    }

    let string_re = static_regex(
        r#"Route::(resource|apiResource)\s*\(\s*['\"]([^'\"]+)['\"]\s*,\s*['\"]([^'\"]+)['\"]\s*\)([^;]*);"#,
    )
    .expect("resource string regex");
    for m in string_re.captures_iter(source) {
        let is_api = &m[1] == "apiResource";
        let prefix = &m[2];
        let controller_name = &m[3];
        if controller_name.contains("::") {
            continue;
        }
        let chain = &m[4];
        let controller_fqn = resolve_class(controller_name, use_map, ctx.namespace.as_deref());
        let chain_middleware = extract_chained_middleware(chain);
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        let methods = if is_api {
            API_RESOURCE_METHODS
        } else {
            RESOURCE_METHODS
        };
        for (http_method, suffix, action) in methods {
            let uri = apply_prefix(&format!("/{prefix}{suffix}"), ctx.prefix.as_deref());
            routes.push(RawRoute {
                method: (*http_method).to_string(),
                uri,
                name: Some(format!("{prefix}.{action}")),
                controller_ref: Some(format!("{controller_fqn}::{action}")),
                middleware: middleware.clone(),
                line: None,
                metadata: None,
            });
        }
    }
}

fn extract_inline_routes(
    source: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    let mp = method_pattern();
    let pattern = format!(
        r#"Route::((?:(?:middleware|prefix|name|domain|scopeBindings|withoutMiddleware|as|where|whereNumber|whereUuid)\s*\([^)]*\)\s*->\s*)*)({mp})\s*\(\s*['\"]([^'\"]+)['\"]([^;]*);"#
    );
    let re = cached_regex(&pattern).expect("inline route regex");
    let prefix_re = static_regex(r#"prefix\s*\(\s*['"]([^'"]+)['"]"#).expect("inline prefix regex");
    for m in re.captures_iter(source) {
        let lead = m.get(1).map(|x| x.as_str()).unwrap_or("");
        let method = m[2].to_ascii_uppercase();
        let mut uri = m[3].to_string();
        let rest = m.get(4).map(|x| x.as_str()).unwrap_or("");

        let inline_prefix = capture_first(prefix_re, lead);
        let mut prefix = ctx.prefix.clone();
        if let Some(inline_prefix) = inline_prefix {
            prefix = Some(match &prefix {
                Some(existing) => format!("{existing}/{inline_prefix}"),
                None => inline_prefix,
            });
        }
        uri = apply_prefix(&uri, prefix.as_deref());

        let controller_ref = extract_target_controller(rest, use_map, ctx);
        let lead_mw = parse_lead_middleware(lead);
        let chain_mw = extract_chained_middleware(rest);
        let mut combined = lead_mw;
        combined.extend(chain_mw);
        let middleware = merge_middleware(&ctx.middleware, &combined);
        let name = parse_lead_name(lead).or_else(|| extract_chained_name(rest));

        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_ref,
            middleware,
            line: None,
            metadata: None,
        });
    }
}

// ── Eloquent models ────────────────────────────────────────────────────────

/// Relationship discovered on an Eloquent model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EloquentRelationship {
    pub method_name: String,
    pub relation_type: String,
    pub related_class: String,
    pub edge_type: String,
}

/// Eloquent model summary (only data needed for graph edges).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EloquentModel {
    pub class_name: String,
    pub namespace: Option<String>,
    pub fqn: String,
    pub relationships: Vec<EloquentRelationship>,
}

/// Extract an Eloquent model class and its relationship declarations.
pub fn extract_eloquent(source: &str) -> Option<EloquentModel> {
    let class_re = eloquent_class_re();
    let class_match = class_re.captures(source)?;
    let class_name = class_match[1].to_string();

    let namespace = static_regex(r"namespace\s+([\w\\]+)\s*;")
        .expect("namespace regex")
        .captures(source)
        .map(|m| m[1].to_string());
    let fqn = match &namespace {
        Some(ns) => format!("{ns}\\{class_name}"),
        None => class_name.clone(),
    };
    let use_map = build_use_map(source);

    Some(EloquentModel {
        class_name,
        namespace: namespace.clone(),
        fqn,
        relationships: extract_relationships(source, &use_map, namespace.as_deref()),
    })
}

fn relation_edge_type(rel_type: &str) -> Option<&'static str> {
    match rel_type {
        "hasMany" => Some("has_many"),
        "belongsTo" => Some("belongs_to"),
        "belongsToMany" => Some("belongs_to_many"),
        "hasOne" => Some("has_one"),
        "morphTo" => Some("morphs_to"),
        "morphMany" => Some("has_many"),
        "morphOne" => Some("has_one"),
        "hasOneThrough" => Some("has_one"),
        "hasManyThrough" => Some("has_many"),
        _ => None,
    }
}

fn extract_relationships(
    source: &str,
    use_map: &HashMap<String, String>,
    namespace: Option<&str>,
) -> Vec<EloquentRelationship> {
    let re = static_regex(
        r"public\s+function\s+(\w+)\s*\([^)]*\)(?:\s*:\s*\w+)?\s*\{[^}]*\$this->(hasMany|belongsTo|belongsToMany|hasOne|morphTo|morphMany|morphOne|hasOneThrough|hasManyThrough)\s*\(\s*([\w\\]+::class)",
    )
    .expect("valid relationship regex");
    let mut out = Vec::new();
    for m in re.captures_iter(source) {
        let Some(edge_type) = relation_edge_type(&m[2]) else {
            continue;
        };
        out.push(EloquentRelationship {
            method_name: m[1].to_string(),
            relation_type: m[2].to_string(),
            related_class: resolve_class_ref(&m[3], use_map, namespace),
            edge_type: edge_type.to_string(),
        });
    }
    out
}

fn resolve_class_ref(
    reference: &str,
    use_map: &HashMap<String, String>,
    namespace: Option<&str>,
) -> String {
    if let Some(inner) = reference.trim().strip_suffix("::class") {
        let trimmed = inner.trim_start_matches('\\');
        if trimmed.contains('\\') {
            return trimmed.to_string();
        }
        if let Some(fqn) = use_map.get(trimmed) {
            return fqn.clone();
        }
        if let Some(ns) = namespace {
            return format!("{ns}\\{trimmed}");
        }
        return trimmed.to_string();
    }
    reference.to_string()
}

/// Build symbol→symbol relationship edges for an Eloquent model.
pub fn eloquent_edges(model: &EloquentModel) -> Vec<IntegrationEdge> {
    model
        .relationships
        .iter()
        .map(|rel| IntegrationEdge {
            source: Endpoint::SymbolFqn(model.fqn.clone()),
            target: Endpoint::SymbolFqn(rel.related_class.clone()),
            edge_type: rel.edge_type.clone(),
            metadata: Some(serde_json::json!({
                "method": rel.method_name,
                "relationType": rel.relation_type,
            })),
        })
        .collect()
}

/// Convenience: build an [`IntegrationOutput`] for an Eloquent model.
pub fn extract_model(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("laravel");
    if let Some(model) = extract_eloquent(source) {
        out.framework_role = Some("model".to_string());
        out.edges = eloquent_edges(&model);
    }
    out
}

/// Convenience: build an [`IntegrationOutput`] for a route file.
pub fn extract_route_file(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("laravel");
    out.framework_role = Some("route".to_string());
    out.routes = extract_routes(source);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_route_files() {
        assert!(is_route_file("routes/web.php"));
        assert!(is_route_file("routes/api-v2.php"));
        assert!(!is_route_file("app/Http/Controllers/HomeController.php"));
    }

    #[test]
    fn extracts_simple_array_and_string_routes() {
        let src = r#"<?php
use App\Http\Controllers\UserController;
use App\Http\Controllers\Admin\PostController;

Route::get('/users', [UserController::class, 'index'])->name('users.index');
Route::post('/users', [UserController::class, 'store'])->middleware(['auth', 'verified']);
Route::get('/legacy', 'UserController@show');
Route::delete('/posts/{post}', [PostController::class, 'destroy']);
Route::get('/invokable', UserController::class);
Route::any('/ping', function () { return 'pong'; });
"#;
        let routes = extract_routes(src);
        let find = |method: &str, uri: &str| {
            routes
                .iter()
                .find(|r| r.method == method && r.uri == uri)
                .unwrap_or_else(|| panic!("missing {method} {uri}: {routes:?}"))
        };
        let users = find("GET", "/users");
        assert_eq!(users.name.as_deref(), Some("users.index"));
        assert_eq!(
            users.controller_ref.as_deref(),
            Some("App\\Http\\Controllers\\UserController::index")
        );
        let store = find("POST", "/users");
        assert_eq!(store.middleware, vec!["auth", "verified"]);
        let legacy = find("GET", "/legacy");
        assert_eq!(
            legacy.controller_ref.as_deref(),
            Some("App\\Http\\Controllers\\UserController::show")
        );
        let invokable = find("GET", "/invokable");
        assert_eq!(
            invokable.controller_ref.as_deref(),
            Some("App\\Http\\Controllers\\UserController::__invoke")
        );
        let ping = find("ANY", "/ping");
        assert!(ping.controller_ref.is_none());
    }

    #[test]
    fn extracts_chained_group_prefix_and_middleware() {
        let src = r#"<?php
use App\Http\Controllers\PostController;

Route::prefix('api')->middleware(['auth'])->group(function () {
    Route::get('/posts', [PostController::class, 'index']);
    Route::post('/posts', [PostController::class, 'store'])->name('posts.store');
});
"#;
        let routes = extract_routes(src);
        assert_eq!(routes.len(), 2);
        let index = routes
            .iter()
            .find(|r| r.method == "GET")
            .expect("GET route");
        assert_eq!(index.uri, "/api/posts");
        assert_eq!(index.middleware, vec!["auth"]);
        assert_eq!(
            index.controller_ref.as_deref(),
            Some("App\\Http\\Controllers\\PostController::index")
        );
        let store = routes
            .iter()
            .find(|r| r.method == "POST")
            .expect("POST route");
        assert_eq!(store.name.as_deref(), Some("posts.store"));
    }

    #[test]
    fn extracts_array_group_and_controller_group() {
        let src = r#"<?php
Route::group(['prefix' => 'admin', 'middleware' => 'auth', 'namespace' => 'App\Http\Controllers\Admin'], function () {
    Route::get('/panel', 'DashboardController@index');
});

Route::controller(OrderController::class)->group(function () {
    Route::get('/orders', 'index');
    Route::post('/orders', 'store');
});
"#;
        let routes = extract_routes(src);
        let panel = routes
            .iter()
            .find(|r| r.uri == "/admin/panel")
            .unwrap_or_else(|| panic!("missing panel: {routes:?}"));
        assert_eq!(
            panel.controller_ref.as_deref(),
            Some("App\\Http\\Controllers\\Admin\\DashboardController::index")
        );
        assert_eq!(panel.middleware, vec!["auth"]);
        let orders = routes
            .iter()
            .find(|r| r.method == "GET" && r.uri == "/orders")
            .unwrap();
        assert_eq!(
            orders.controller_ref.as_deref(),
            Some("OrderController::index")
        );
    }

    #[test]
    fn expands_resource_routes() {
        let src = r#"<?php
Route::resource('posts', PostController::class);
Route::apiResource('tags', 'TagController');
"#;
        let routes = extract_routes(src);
        let post_methods: Vec<&str> = routes
            .iter()
            .filter(|r| r.uri.starts_with("/posts"))
            .map(|r| r.method.as_str())
            .collect();
        assert_eq!(post_methods.len(), 7);
        assert!(routes
            .iter()
            .any(|r| r.uri == "/posts/{id}/edit" && r.name.as_deref() == Some("posts.edit")));
        let tag_routes: Vec<&RawRoute> = routes
            .iter()
            .filter(|r| r.uri.starts_with("/tags"))
            .collect();
        assert_eq!(tag_routes.len(), 5);
        assert!(tag_routes
            .iter()
            .any(|r| r.controller_ref.as_deref() == Some("TagController::store")));
    }

    #[test]
    fn extracts_eloquent_relationships_by_fqn() {
        let src = r#"<?php
namespace App\Models;

use Illuminate\Database\Eloquent\Model;
use App\Models\User;

class Post extends Model
{
    public function author()
    {
        return $this->belongsTo(User::class);
    }

    public function comments(): HasMany
    {
        return $this->hasMany(Comment::class, 'post_id');
    }
}
"#;
        assert!(is_eloquent_model(src));
        let model = extract_eloquent(src).expect("eloquent model");
        assert_eq!(model.fqn, "App\\Models\\Post");
        assert_eq!(model.relationships.len(), 2);
        let author = &model.relationships[0];
        assert_eq!(author.edge_type, "belongs_to");
        assert_eq!(author.related_class, "App\\Models\\User");
        let comments = &model.relationships[1];
        assert_eq!(comments.edge_type, "has_many");
        assert_eq!(comments.related_class, "App\\Models\\Comment");

        let out = extract_model(src);
        assert_eq!(out.framework_role.as_deref(), Some("model"));
        assert_eq!(out.edges.len(), 2);
        assert_eq!(out.edges[0].edge_type, "belongs_to");
        assert_eq!(
            out.edges[0].metadata.as_ref().unwrap()["method"],
            json!("author")
        );
    }

    #[test]
    fn ignores_non_model_classes() {
        assert!(!is_eloquent_model("<?php class Plain { }"));
        assert!(extract_eloquent("<?php class Plain { }").is_none());
    }
}
