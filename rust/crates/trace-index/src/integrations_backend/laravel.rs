// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Laravel integration (framework plugin `laravel`, priority 0).
//!
//! Ports the core P0 surface of `src/indexer/plugins/integration/framework/laravel/`:
//! route extraction (`routes.ts`), migrations (`migrations.ts`), Eloquent models
//! (`eloquent.ts`), FormRequest usage (`requests.ts`), events/listeners
//! (`events.ts`) and composer package discovery (`edges.ts`).
//!
//! Ecosystem modules (Nova/Filament/Livewire/Pennant/Broadcasting/Laravel Data/
//! Horizon/Cashier/Scout/Socialite/MediaLibrary/eloquent-sortable/favorite/
//! filemanager) are declared in `registerSchema` (all 49 edge types) but their
//! extraction is intentionally out of scope for WP-E3; see the fixture README.

use std::collections::HashMap;
use std::path::Path;

use regex::Regex;
use serde_json::{json, Map, Value};

use super::common::{build_php_use_map, find_brace_body};
use super::common::{cached_regex, static_regex};
use super::model::{metadata, IntegrationResult, RawMigration, RawRoute};
use super::resolve::{ResolvedEdge, SourceFile, SymbolIndex};

const HTTP_METHODS: &str = "get|post|put|patch|delete|options|any";

const COLUMN_TYPES: &[(&str, &str)] = &[
    ("id", "bigint"),
    ("bigIncrements", "bigint"),
    ("increments", "integer"),
    ("string", "varchar"),
    ("text", "text"),
    ("longText", "longtext"),
    ("mediumText", "mediumtext"),
    ("integer", "integer"),
    ("bigInteger", "bigint"),
    ("smallInteger", "smallint"),
    ("tinyInteger", "tinyint"),
    ("float", "float"),
    ("double", "double"),
    ("decimal", "decimal"),
    ("boolean", "boolean"),
    ("date", "date"),
    ("dateTime", "datetime"),
    ("timestamp", "timestamp"),
    ("time", "time"),
    ("json", "json"),
    ("jsonb", "jsonb"),
    ("binary", "blob"),
    ("uuid", "uuid"),
    ("foreignId", "bigint"),
    ("unsignedBigInteger", "bigint"),
    ("unsignedInteger", "integer"),
    ("enum", "enum"),
    ("timestamps", "timestamps"),
    ("softDeletes", "timestamp"),
    ("rememberToken", "varchar"),
    ("nullableTimestamps", "timestamps"),
    ("morphs", "morphs"),
    ("nullableMorphs", "morphs"),
    ("uuidMorphs", "morphs"),
];

const RELATIONSHIP_MAP: &[(&str, &str)] = &[
    ("hasMany", "has_many"),
    ("belongsTo", "belongs_to"),
    ("belongsToMany", "belongs_to_many"),
    ("hasOne", "has_one"),
    ("morphTo", "morphs_to"),
    ("morphMany", "has_many"),
    ("morphOne", "has_one"),
    ("hasOneThrough", "has_one"),
    ("hasManyThrough", "has_many"),
];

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

/// Detection result + ecosystem flags (`detect()` in LaravelPlugin).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaravelContext {
    pub has_nova: bool,
    pub has_filament: bool,
    pub has_livewire: bool,
    pub has_laravel_data: bool,
    pub has_horizon: bool,
    pub has_cashier: bool,
    pub has_scout: bool,
    pub has_socialite: bool,
    pub has_broadcasting: bool,
    pub has_pennant: bool,
    pub has_media_library: bool,
    pub has_eloquent_sortable: bool,
    pub has_favorite: bool,
    pub has_filemanager: bool,
}

/// Detect Laravel from `composer.json` (require + require-dev). The TS plugin
/// falls back to reading `composer.json` from disk when the context lacks a
/// parsed copy, so reading the file directly matches production behavior.
pub fn detect_laravel(root: &Path) -> Option<LaravelContext> {
    let path = root.join("composer.json");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    let mut deps: HashMap<String, String> = HashMap::new();
    for key in ["require", "require-dev"] {
        if let Some(obj) = json.get(key).and_then(|v| v.as_object()) {
            for (name, ver) in obj {
                deps.insert(name.clone(), ver.as_str().unwrap_or_default().to_string());
            }
        }
    }
    if !deps.contains_key("laravel/framework") {
        return None;
    }
    let ctx = LaravelContext {
        has_nova: deps.contains_key("laravel/nova"),
        has_filament: deps.contains_key("filament/filament")
            || deps.contains_key("filament/support"),
        has_livewire: deps.contains_key("livewire/livewire"),
        has_laravel_data: deps.contains_key("spatie/laravel-data"),
        has_horizon: deps.contains_key("laravel/horizon"),
        has_cashier: deps.contains_key("laravel/cashier")
            || deps.contains_key("laravel/cashier-stripe"),
        has_scout: deps.contains_key("laravel/scout"),
        has_socialite: deps.contains_key("laravel/socialite"),
        has_broadcasting: deps.contains_key("laravel/reverb")
            || deps.contains_key("pusher/pusher-php-server"),
        has_pennant: deps.contains_key("laravel/pennant"),
        has_media_library: deps.contains_key("spatie/laravel-medialibrary"),
        has_eloquent_sortable: deps.contains_key("spatie/eloquent-sortable"),
        has_favorite: deps.contains_key("overtrue/laravel-favorite"),
        has_filemanager: deps.contains_key("unisharp/laravel-filemanager"),
    };
    Some(ctx)
}

// ── File-type gates ──────────────────────────────────────────────────────

fn is_route_file(path: &str) -> bool {
    static_regex(r"routes/[\w-]+\.php$")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

fn is_migration_file(path: &str) -> bool {
    path.contains("database/migrations/")
}

fn is_kernel_file(path: &str) -> bool {
    static_regex(r"app/Http/Kernel\.php$")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

fn is_bootstrap_app_file(path: &str) -> bool {
    static_regex(r"bootstrap/app\.php$")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

fn is_route_service_provider(path: &str) -> bool {
    static_regex(r"Providers/RouteServiceProvider\.php$")
        .map(|re| re.is_match(path))
        .unwrap_or(false)
}

// ── Route extraction (`routes.ts`) ───────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct GroupContext {
    namespace: Option<String>,
    prefix: Option<String>,
    middleware: Vec<String>,
    controller: Option<String>,
}

struct GroupHeader {
    start: usize,
    body_start: usize,
    kind: GroupKind,
    spec: String,
}

enum GroupKind {
    Chain,
    Array,
}

/// Extract Laravel routes from a PHP route file. Mirrors `extractRoutes()` in
/// `routes.ts` including recursive group masking and dedupe.
pub fn extract_laravel_routes(source: &str) -> Vec<RawRoute> {
    let use_map = build_php_use_map(source);
    let mut routes: Vec<RawRoute> = Vec::new();
    walk_scope(source, &use_map, &mut routes, &GroupContext::default());
    dedupe_routes(routes)
}

fn walk_scope(
    scope: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    let masked = mask_and_recurse_groups(scope, use_map, routes, ctx);
    if let Some(controller) = ctx.controller.as_deref() {
        extract_controller_group_routes(&masked, controller, ctx, routes);
    }
    extract_simple_routes(&masked, use_map, routes, ctx);
    extract_resource_routes(&masked, use_map, routes, ctx);
    extract_inline_routes(&masked, use_map, routes, ctx);
}

fn mask_and_recurse_groups(
    scope: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) -> String {
    let chain_re = static_regex(
        r"Route::((?:(?:namespace|prefix|middleware|controller|name|domain|scopeBindings|withoutMiddleware|as|where|whereNumber|whereUuid)\s*\([^)]*\)\s*->\s*)+)group\s*\(\s*(?:function\s*\([^)]*\)\s*(?:use\s*\([^)]*\)\s*)?|\([^)]*\)\s*=>\s*)\{",
    )
    .expect("group chain regex");
    let array_re = static_regex(
        r"Route::group\s*\(\s*(\[(?:[^\[\]]|\[[^\[\]]*\])*\])\s*,\s*(?:function\s*\([^)]*\)\s*(?:use\s*\([^)]*\)\s*)?|\([^)]*\)\s*=>\s*)\{",
    )
    .expect("group array regex");

    let mut working = scope.to_string();
    for _ in 0..10_000 {
        let chain_match = chain_re.captures(&working).and_then(|cap| {
            cap.get(0).map(|m| {
                let start = m.start();
                let spec = cap
                    .get(1)
                    .map(|g| g.as_str().to_string())
                    .unwrap_or_default();
                (start, m.end(), spec)
            })
        });
        let array_match = array_re.captures(&working).and_then(|cap| {
            cap.get(0).map(|m| {
                let start = m.start();
                let spec = cap
                    .get(1)
                    .map(|g| g.as_str().to_string())
                    .unwrap_or_default();
                (start, m.end(), spec)
            })
        });
        let header = match (chain_match, array_match) {
            (None, None) => None,
            (Some((s, e, spec)), None) => Some(GroupHeader {
                start: s,
                body_start: e,
                kind: GroupKind::Chain,
                spec,
            }),
            (None, Some((s, e, spec))) => Some(GroupHeader {
                start: s,
                body_start: e,
                kind: GroupKind::Array,
                spec,
            }),
            (Some((sc, ec, specc)), Some((sa, ea, speca))) => {
                if sc <= sa {
                    Some(GroupHeader {
                        start: sc,
                        body_start: ec,
                        kind: GroupKind::Chain,
                        spec: specc,
                    })
                } else {
                    Some(GroupHeader {
                        start: sa,
                        body_start: ea,
                        kind: GroupKind::Array,
                        spec: speca,
                    })
                }
            }
        };
        let Some(header) = header else { break };

        let Some((body, close_idx)) = find_brace_body(&working, header.body_start) else {
            // Unbalanced braces: blank just the header so we make progress.
            working = blank_span(&working, header.start, header.body_start);
            continue;
        };
        let child_ctx = merge_group_context(ctx, &header, use_map);
        walk_scope(&body, use_map, routes, &child_ctx);
        working = blank_span(&working, header.start, close_idx + 1);
    }
    working
}

fn blank_span(source: &str, start: usize, end: usize) -> String {
    let end = end.min(source.len());
    let mut bytes = source.as_bytes().to_vec();
    if start < end {
        for byte in &mut bytes[start..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    }
    String::from_utf8(bytes).unwrap_or_default()
}

fn merge_group_context(
    parent: &GroupContext,
    header: &GroupHeader,
    use_map: &HashMap<String, String>,
) -> GroupContext {
    let mut ctx = parent.clone();
    let (prefix, namespace, controller, middleware) = match header.kind {
        GroupKind::Array => {
            let a = &header.spec;
            let prefix = regex_first(r#"['"]prefix['"]\s*=>\s*['"]([^'"]+)['"]"#, a);
            let namespace = regex_first(r#"['"]namespace['"]\s*=>\s*['"]([^'"]+)['"]"#, a);
            let controller = regex_first(r#"['"]controller['"]\s*=>\s*([\w\\]+::class)"#, a);
            let middleware = regex_first(
                r#"['"]middleware['"]\s*=>\s*(\[[^\]]*\]|['"][^'"]+['"])"#,
                a,
            )
            .map(|mw| parse_middleware_arg(&mw))
            .unwrap_or_default();
            (prefix, namespace, controller, middleware)
        }
        GroupKind::Chain => {
            let chain = &header.spec;
            let prefix = regex_first(r#"prefix\s*\(\s*['"]([^'"]+)['"]\s*\)"#, chain);
            let namespace = regex_first(r#"namespace\s*\(\s*['"]([^'"]+)['"]\s*\)"#, chain);
            let controller = regex_first(r"controller\s*\(\s*([\w\\]+::class)\s*\)", chain);
            let middleware = parse_lead_middleware(chain);
            (prefix, namespace, controller, middleware)
        }
    };

    if let Some(p) = prefix {
        let p = p.trim_matches('/').to_string();
        if !p.is_empty() {
            ctx.prefix = Some(match parent.prefix.as_deref() {
                Some(parent_prefix) if !parent_prefix.is_empty() => format!("{parent_prefix}/{p}"),
                _ => p,
            });
        }
    }
    if let Some(ns) = namespace {
        ctx.namespace = Some(match parent.namespace.as_deref() {
            Some(parent_ns) if !parent_ns.is_empty() => format!("{parent_ns}\\{ns}"),
            _ => ns,
        });
    }
    if !middleware.is_empty() {
        ctx.middleware = merge_middleware(&parent.middleware, &middleware);
    }
    if let Some(c) = controller {
        ctx.controller = Some(resolve_class(&c, use_map, ctx.namespace.as_deref()));
    }
    ctx
}

fn regex_first(pattern: &str, text: &str) -> Option<String> {
    let re = cached_regex(pattern).ok()?;
    let cap = re.captures(text)?;
    cap.get(1).map(|m| m.as_str().to_string())
}

fn extract_controller_group_routes(
    body: &str,
    controller_fqn: &str,
    ctx: &GroupContext,
    routes: &mut Vec<RawRoute>,
) {
    let pattern = format!(
        r#"Route::({HTTP_METHODS})\s*\(\s*['"]([^'"]+)['"]\s*,\s*['"]([^'"]+)['"]\s*\)([^;]*);"#
    );
    let Ok(re) = cached_regex(&pattern) else {
        return;
    };
    for cap in re.captures_iter(body) {
        let method = cap
            .get(1)
            .map(|m| m.as_str().to_uppercase())
            .unwrap_or_default();
        let uri = apply_prefix(
            cap.get(2).map(|m| m.as_str()).unwrap_or(""),
            ctx.prefix.as_deref(),
        );
        let action = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let chain = cap.get(4).map(|m| m.as_str()).unwrap_or("");
        let name = extract_chained_name(chain);
        let middleware = merge_middleware(&ctx.middleware, &extract_chained_middleware(chain));
        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_symbol_id: Some(format!("{controller_fqn}::{action}")),
            middleware,
            ..Default::default()
        });
    }
}

fn extract_simple_routes(
    source: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    // 1. Array syntax: Route::get('/path', [Controller::class, 'method'])
    let array_pattern = format!(
        r#"Route::({HTTP_METHODS})\s*\(\s*['"]([^'"]+)['"]\s*,\s*\[\s*([\w\\]+::class)\s*,\s*['"]([^'"]+)['"]\s*\]\s*\)([^;]*);"#
    );
    if let Ok(re) = cached_regex(&array_pattern) {
        for cap in re.captures_iter(source) {
            let method = cap
                .get(1)
                .map(|m| m.as_str().to_uppercase())
                .unwrap_or_default();
            let uri = apply_prefix(
                cap.get(2).map(|m| m.as_str()).unwrap_or(""),
                ctx.prefix.as_deref(),
            );
            let controller = resolve_class(
                cap.get(3).map(|m| m.as_str()).unwrap_or(""),
                use_map,
                ctx.namespace.as_deref(),
            );
            let action = cap.get(4).map(|m| m.as_str()).unwrap_or("");
            let chain = cap.get(5).map(|m| m.as_str()).unwrap_or("");
            routes.push(RawRoute {
                method,
                uri,
                name: extract_chained_name(chain),
                controller_symbol_id: Some(format!("{controller}::{action}")),
                middleware: merge_middleware(&ctx.middleware, &extract_chained_middleware(chain)),
                ..Default::default()
            });
        }
    }

    // 2 + 3. String syntax with single / double quotes: 'Controller@method'
    for quote in ['\'', '"'] {
        let pattern = format!(
            r#"Route::({HTTP_METHODS})\s*\(\s*['"]([^'"]+)['"]\s*,\s*{quote}([^{quote}]+@[^{quote}]+){quote}\s*\)([^;]*);"#
        );
        if let Ok(re) = cached_regex(&pattern) {
            for cap in re.captures_iter(source) {
                let method = cap
                    .get(1)
                    .map(|m| m.as_str().to_uppercase())
                    .unwrap_or_default();
                let uri = apply_prefix(
                    cap.get(2).map(|m| m.as_str()).unwrap_or(""),
                    ctx.prefix.as_deref(),
                );
                let controller_action = cap.get(3).map(|m| m.as_str()).unwrap_or("");
                let chain = cap.get(4).map(|m| m.as_str()).unwrap_or("");
                let (controller_name, action) = controller_action
                    .split_once('@')
                    .unwrap_or((controller_action, ""));
                let controller = resolve_class(controller_name, use_map, ctx.namespace.as_deref());
                routes.push(RawRoute {
                    method,
                    uri,
                    name: extract_chained_name(chain),
                    controller_symbol_id: Some(format!("{controller}::{action}")),
                    middleware: merge_middleware(
                        &ctx.middleware,
                        &extract_chained_middleware(chain),
                    ),
                    ..Default::default()
                });
            }
        }
    }

    // 4. Invokable controller: Route::get('/path', Controller::class)
    let invokable_pattern = format!(
        r#"Route::({HTTP_METHODS})\s*\(\s*['"]([^'"]+)['"]\s*,\s*([\w\\]+::class)\s*\)([^;]*);"#
    );
    if let Ok(re) = cached_regex(&invokable_pattern) {
        for cap in re.captures_iter(source) {
            let method = cap
                .get(1)
                .map(|m| m.as_str().to_uppercase())
                .unwrap_or_default();
            let uri = apply_prefix(
                cap.get(2).map(|m| m.as_str()).unwrap_or(""),
                ctx.prefix.as_deref(),
            );
            let controller = resolve_class(
                cap.get(3).map(|m| m.as_str()).unwrap_or(""),
                use_map,
                ctx.namespace.as_deref(),
            );
            let chain = cap.get(4).map(|m| m.as_str()).unwrap_or("");
            routes.push(RawRoute {
                method,
                uri,
                name: extract_chained_name(chain),
                controller_symbol_id: Some(format!("{controller}::__invoke")),
                middleware: merge_middleware(&ctx.middleware, &extract_chained_middleware(chain)),
                ..Default::default()
            });
        }
    }
}

fn extract_resource_routes(
    source: &str,
    use_map: &HashMap<String, String>,
    routes: &mut Vec<RawRoute>,
    ctx: &GroupContext,
) {
    // Class-based: Route::resource('posts', PostController::class)
    let class_re = static_regex(
        r#"Route::(resource|apiResource)\s*\(\s*['"]([^'"]+)['"]\s*,\s*([\w\\]+::class)\s*\)([^;]*);"#,
    )
    .expect("resource class regex");
    for cap in class_re.captures_iter(source) {
        let kind = cap.get(1).map(|m| m.as_str()).unwrap_or("resource");
        let prefix = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let controller = resolve_class(
            cap.get(3).map(|m| m.as_str()).unwrap_or(""),
            use_map,
            ctx.namespace.as_deref(),
        );
        let chain = cap.get(4).map(|m| m.as_str()).unwrap_or("");
        let middleware = merge_middleware(&ctx.middleware, &extract_chained_middleware(chain));
        let methods = if kind == "apiResource" {
            API_RESOURCE_METHODS
        } else {
            RESOURCE_METHODS
        };
        for (method, suffix, action) in methods {
            routes.push(RawRoute {
                method: (*method).to_string(),
                uri: apply_prefix(&format!("/{prefix}{suffix}"), ctx.prefix.as_deref()),
                name: Some(format!("{prefix}.{action}")),
                controller_symbol_id: Some(format!("{controller}::{action}")),
                middleware: middleware.clone(),
                ..Default::default()
            });
        }
    }

    // String-based: Route::resource('posts', 'PostController')
    let string_re = static_regex(
        r#"Route::(resource|apiResource)\s*\(\s*['"]([^'"]+)['"]\s*,\s*['"]([^'"]+)['"]\s*\)([^;]*);"#,
    )
    .expect("resource string regex");
    for cap in string_re.captures_iter(source) {
        let kind = cap.get(1).map(|m| m.as_str()).unwrap_or("resource");
        let prefix = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let controller_name = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        if controller_name.contains("::") {
            continue;
        }
        let controller = resolve_class(controller_name, use_map, ctx.namespace.as_deref());
        let chain = cap.get(4).map(|m| m.as_str()).unwrap_or("");
        let middleware = merge_middleware(&ctx.middleware, &extract_chained_middleware(chain));
        let methods = if kind == "apiResource" {
            API_RESOURCE_METHODS
        } else {
            RESOURCE_METHODS
        };
        for (method, suffix, action) in methods {
            routes.push(RawRoute {
                method: (*method).to_string(),
                uri: apply_prefix(&format!("/{prefix}{suffix}"), ctx.prefix.as_deref()),
                name: Some(format!("{prefix}.{action}")),
                controller_symbol_id: Some(format!("{controller}::{action}")),
                middleware: middleware.clone(),
                ..Default::default()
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
    let pattern = format!(
        r#"Route::((?:(?:middleware|prefix|name|domain|scopeBindings|withoutMiddleware|as|where|whereNumber|whereUuid)\s*\([^)]*\)\s*->\s*)*)({HTTP_METHODS})\s*\(\s*['"]([^'"]+)['"]([^;]*);"#
    );
    let Ok(re) = cached_regex(&pattern) else {
        return;
    };
    for cap in re.captures_iter(source) {
        let lead = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let method = cap
            .get(2)
            .map(|m| m.as_str().to_uppercase())
            .unwrap_or_default();
        let raw_uri = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let rest = cap.get(4).map(|m| m.as_str()).unwrap_or("");

        let inline_prefix = regex_first(r#"prefix\s*\(\s*['"]([^'"]+)['"]"#, lead);
        let mut prefix = ctx.prefix.clone();
        if let Some(inline) = inline_prefix {
            prefix = Some(match prefix {
                Some(existing) if !existing.is_empty() => format!("{existing}/{inline}"),
                _ => inline,
            });
        }
        let uri = apply_prefix(raw_uri, prefix.as_deref());
        let controller_symbol_id = resolve_target_controller(rest, use_map, ctx);

        let mut chain_middleware = parse_lead_middleware(lead);
        chain_middleware.extend(extract_chained_middleware(rest));
        let middleware = merge_middleware(&ctx.middleware, &chain_middleware);
        let name = parse_lead_name(lead).or_else(|| extract_chained_name(rest));

        routes.push(RawRoute {
            method,
            uri,
            name,
            controller_symbol_id,
            middleware,
            ..Default::default()
        });
    }
}

fn resolve_target_controller(
    rest: &str,
    use_map: &HashMap<String, String>,
    ctx: &GroupContext,
) -> Option<String> {
    if let Some(cap) = static_regex(r#"^\s*,\s*\[\s*([\w\\]+::class)\s*,\s*['"]([^'"]+)['"]\s*\]"#)
        .ok()?
        .captures(rest)
    {
        let class = resolve_class(cap.get(1)?.as_str(), use_map, ctx.namespace.as_deref());
        let method = cap.get(2)?.as_str();
        return Some(format!("{class}::{method}"));
    }
    if let Some(cap) = static_regex(r#"^\s*,\s*['"]([^'"]+@[^'"]+)['"]"#)
        .ok()?
        .captures(rest)
    {
        let raw = cap.get(1)?.as_str();
        let (controller, action) = raw.split_once('@').unwrap_or((raw, ""));
        let class = resolve_class(controller, use_map, ctx.namespace.as_deref());
        return Some(format!("{class}::{action}"));
    }
    if let Some(cap) = static_regex(r"^\s*,\s*([\w\\]+::class)\s*\)")
        .ok()?
        .captures(rest)
    {
        let class = resolve_class(cap.get(1)?.as_str(), use_map, ctx.namespace.as_deref());
        return Some(format!("{class}::__invoke"));
    }
    if ctx.controller.is_some() {
        if let Some(cap) = static_regex(r#"^\s*,\s*['"]([^'"@/]+)['"]"#)
            .ok()?
            .captures(rest)
        {
            return Some(format!(
                "{}::{}",
                ctx.controller.as_deref().unwrap_or(""),
                cap.get(1)?.as_str()
            ));
        }
    }
    None
}

fn parse_lead_middleware(lead: &str) -> Vec<String> {
    let Ok(re) = static_regex(r#"middleware\s*\(\s*(['"\[][^)]*)\)"#) else {
        return Vec::new();
    };
    match re.captures(lead) {
        Some(cap) => parse_middleware_arg(cap.get(1).map(|m| m.as_str()).unwrap_or("")),
        None => Vec::new(),
    }
}

fn parse_lead_name(lead: &str) -> Option<String> {
    regex_first(r#"(?:name|as)\s*\(\s*['"]([^'"]+)['"]\s*\)"#, lead)
}

fn extract_chained_name(chain: &str) -> Option<String> {
    regex_first(r#"->name\s*\(\s*['"]([^'"]+)['"]\s*\)"#, chain)
}

fn extract_chained_middleware(chain: &str) -> Vec<String> {
    let Ok(re) = static_regex(r#"->middleware\s*\(\s*(['"\[].*?)\s*\)"#) else {
        return Vec::new();
    };
    match re.captures(chain) {
        Some(cap) => parse_middleware_arg(cap.get(1).map(|m| m.as_str()).unwrap_or("")),
        None => Vec::new(),
    }
}

fn parse_middleware_arg(arg: &str) -> Vec<String> {
    let trimmed = arg.trim();
    if trimmed.starts_with('[') {
        let re = static_regex(r#"['"]([^'"]+)['"]"#).expect("quoted regex");
        return re
            .captures_iter(trimmed)
            .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
            .collect();
    }
    regex_first(r#"['"]([^'"]+)['"]"#, trimmed)
        .map(|s| vec![s])
        .unwrap_or_default()
}

fn merge_middleware(parent: &[String], local: &[String]) -> Vec<String> {
    let mut out = parent.to_vec();
    for item in local {
        if !out.contains(item) {
            out.push(item.clone());
        }
    }
    out
}

fn apply_prefix(uri: &str, prefix: Option<&str>) -> String {
    let Some(prefix) = prefix.filter(|p| !p.is_empty()) else {
        return uri.to_string();
    };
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

fn resolve_class(
    reference: &str,
    use_map: &HashMap<String, String>,
    namespace: Option<&str>,
) -> String {
    let reference = reference.trim();
    if let Some(stripped) = reference.strip_suffix("::class") {
        let stripped = stripped.trim();
        if let Some(short) = stripped.strip_prefix('\\') {
            return short.to_string();
        }
        if stripped.contains('\\') {
            return stripped.to_string();
        }
        return use_map
            .get(stripped)
            .cloned()
            .unwrap_or_else(|| stripped.to_string());
    }
    if !reference.contains("::") && !reference.contains('@') {
        if reference.contains('\\') {
            return reference.trim_start_matches('\\').to_string();
        }
        if let Some(ns) = namespace.filter(|ns| !ns.is_empty()) {
            return format!("{ns}\\{reference}");
        }
        return use_map
            .get(reference)
            .cloned()
            .unwrap_or_else(|| reference.to_string());
    }
    reference.to_string()
}

fn dedupe_routes(routes: Vec<RawRoute>) -> Vec<RawRoute> {
    let mut order: Vec<String> = Vec::new();
    let mut by_key: HashMap<String, RawRoute> = HashMap::new();
    for route in routes {
        let key = format!("{} {}", route.method, route.uri);
        if let Some(existing) = by_key.get_mut(&key) {
            if existing.controller_symbol_id.is_none() && route.controller_symbol_id.is_some() {
                existing.controller_symbol_id = route.controller_symbol_id;
            }
            if existing.name.is_none() && route.name.is_some() {
                existing.name = route.name;
            }
            existing.middleware = merge_middleware(&existing.middleware, &route.middleware);
        } else {
            order.push(key.clone());
            by_key.insert(key, route);
        }
    }
    order
        .into_iter()
        .filter_map(|key| by_key.remove(&key))
        .collect()
}

// ── Migrations (`migrations.ts`) ─────────────────────────────────────────

/// Extract the timestamp from a migration filename (`YYYY_MM_DD_HHMMSS`).
pub fn extract_migration_timestamp(file_path: &str) -> Option<String> {
    regex_first(r"(\d{4}_\d{2}_\d{2}_\d{6})", file_path)
}

/// Extract Laravel migrations (`extractMigrations()`).
pub fn extract_laravel_migrations(source: &str, file_path: &str) -> Vec<RawMigration> {
    let timestamp = extract_migration_timestamp(file_path);
    let up_body = extract_up_method_body(source).unwrap_or_else(|| source.to_string());
    let mut migrations = Vec::new();

    // Schema::create(...)
    extract_schema_calls(
        &up_body,
        "create",
        &regex_schema_fn("create"),
        &timestamp,
        &mut migrations,
    );
    // Schema::table(...) alter
    extract_schema_calls(
        &up_body,
        "alter",
        &regex_schema_fn("table"),
        &timestamp,
        &mut migrations,
    );
    // Schema::drop / dropIfExists
    let drop_re = static_regex(r#"Schema::(?:drop|dropIfExists)\s*\(\s*['"]([^'"]+)['"]\s*\)"#)
        .expect("drop regex");
    for cap in drop_re.captures_iter(&up_body) {
        migrations.push(RawMigration {
            table_name: cap
                .get(1)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            operation: "drop".to_string(),
            columns: None,
            indices: None,
            timestamp: timestamp.clone(),
        });
    }
    migrations
}

fn regex_schema_fn(kind: &str) -> Regex {
    let pattern = format!(
        r#"(?s)Schema::{kind}\s*\(\s*['"]([^'"]+)['"]\s*,\s*(?:static\s+)?function\s*\([^)]*\)\s*(?::\s*[^{{]+?)?\{{(.*?)\}}\s*\)"#
    );
    cached_regex(&pattern).expect("schema regex")
}

fn extract_schema_calls(
    source: &str,
    operation: &str,
    re: &Regex,
    timestamp: &Option<String>,
    migrations: &mut Vec<RawMigration>,
) {
    for cap in re.captures_iter(source) {
        let table_name = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let body = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let columns = extract_blueprint_columns(body);
        migrations.push(RawMigration {
            table_name,
            operation: operation.to_string(),
            columns: Some(Value::Array(columns)),
            indices: None,
            timestamp: timestamp.clone(),
        });
    }
}

fn extract_up_method_body(source: &str) -> Option<String> {
    let re =
        static_regex(r"public\s+function\s+up\s*\([^)]*\)(?:\s*:\s*\w+)?\s*\{").expect("up regex");
    let m = re.find(source)?;
    let body_start = m.end();
    let (body, _) = find_brace_body(source, body_start)?;
    Some(body)
}

fn extract_blueprint_columns(body: &str) -> Vec<Value> {
    let method_names: Vec<&str> = COLUMN_TYPES.iter().map(|(m, _)| *m).collect();
    let template = r#"\$table->(__METHODS__)\s*\(\s*(?:['"]([^'"]*)['"'])?[^)]*\)([^;]*);"#;
    let pattern = template.replace("__METHODS__", &method_names.join("|"));
    let Ok(re) = cached_regex(&pattern) else {
        return Vec::new();
    };
    let default_re = static_regex(r#"->default\s*\(\s*['"]?([^'")\s]+)['"]?\s*\)"#).unwrap();
    let mut columns = Vec::new();
    for cap in re.captures_iter(body) {
        let method = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let column_name = cap.get(2).map(|m| m.as_str()).filter(|s| !s.is_empty());
        let chain = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let col_type = COLUMN_TYPES
            .iter()
            .find(|(m, _)| *m == method)
            .map(|(_, t)| *t)
            .unwrap_or(method);

        match (column_name, method) {
            (None, "timestamps" | "nullableTimestamps") => {
                columns.push(json!({"name": "created_at", "type": "timestamp", "nullable": true}));
                columns.push(json!({"name": "updated_at", "type": "timestamp", "nullable": true}));
                continue;
            }
            (None, "softDeletes") => {
                columns.push(json!({"name": "deleted_at", "type": "timestamp", "nullable": true}));
                continue;
            }
            (None, "rememberToken") => {
                columns
                    .push(json!({"name": "remember_token", "type": "varchar", "nullable": true}));
                continue;
            }
            (None, "id") => {
                columns.push(
                    json!({"name": "id", "type": "bigint", "autoIncrement": true, "primary": true}),
                );
                continue;
            }
            (None, _) => continue,
            (Some(name), _) => {
                let mut col = Map::new();
                col.insert("name".into(), Value::String(name.to_string()));
                col.insert("type".into(), Value::String(col_type.to_string()));
                if chain.contains("->nullable()") {
                    col.insert("nullable".into(), Value::Bool(true));
                }
                if chain.contains("->unique()") {
                    col.insert("unique".into(), Value::Bool(true));
                }
                if chain.contains("->constrained()") {
                    col.insert("foreign".into(), Value::Bool(true));
                }
                if let Some(cap) = default_re.captures(chain) {
                    col.insert(
                        "default".into(),
                        Value::String(cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string()),
                    );
                }
                columns.push(Value::Object(col));
            }
        }
    }
    columns
}

// ── Eloquent models (`eloquent.ts`) ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EloquentRelationship {
    pub method_name: String,
    pub rel_type: String,
    pub related_class: String,
    pub edge_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EloquentModelInfo {
    pub class_name: String,
    pub namespace: Option<String>,
    pub fqn: String,
    pub fillable: Vec<String>,
    pub casts: Vec<(String, String)>,
    pub scopes: Vec<String>,
    pub relationships: Vec<EloquentRelationship>,
}

/// Extract Eloquent model metadata (`extractEloquentModel()`).
pub fn extract_eloquent_model(source: &str) -> Option<EloquentModelInfo> {
    let class_re = static_regex(
        r"class\s+(\w+)\s+extends\s+(?:\\?(?:Illuminate\\Database\\Eloquent\\)?)?Model\b",
    )
    .expect("eloquent class regex");
    let cap = class_re.captures(source)?;
    let class_name = cap.get(1)?.as_str().to_string();
    let namespace = regex_first(r"namespace\s+([\w\\]+)\s*;", source);
    let fqn = match namespace.as_deref() {
        Some(ns) if !ns.is_empty() => format!("{ns}\\{class_name}"),
        _ => class_name.clone(),
    };
    let use_map = build_php_use_map(source);
    let fillable = extract_php_string_list(source, r"(?s)\$fillable\s*=\s*\[(.*?)\]");
    let casts = extract_php_casts(source);
    let scopes = extract_php_scopes(source);
    let relationships = extract_eloquent_relationships(source, &use_map, namespace.as_deref());

    Some(EloquentModelInfo {
        class_name,
        namespace,
        fqn,
        fillable,
        casts,
        scopes,
        relationships,
    })
}

fn extract_php_string_list(source: &str, pattern: &str) -> Vec<String> {
    let Ok(re) = cached_regex(pattern) else {
        return Vec::new();
    };
    let Some(cap) = re.captures(source) else {
        return Vec::new();
    };
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    static_regex(r#"['"]([^'"]+)['"]"#)
        .map(|qre| {
            qre.captures_iter(body)
                .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
                .collect()
        })
        .unwrap_or_default()
}

fn extract_php_casts(source: &str) -> Vec<(String, String)> {
    let Ok(re) = static_regex(r"(?s)\$casts\s*=\s*\[(.*?)\]") else {
        return Vec::new();
    };
    let Some(cap) = re.captures(source) else {
        return Vec::new();
    };
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    let Ok(pair_re) = static_regex(r#"['"]([^'"]+)['"]\s*=>\s*['"]([^'"]+)['"]"#) else {
        return Vec::new();
    };
    pair_re
        .captures_iter(body)
        .filter_map(|c| {
            Some((
                c.get(1)?.as_str().to_string(),
                c.get(2)?.as_str().to_string(),
            ))
        })
        .collect()
}

fn extract_php_scopes(source: &str) -> Vec<String> {
    let Ok(re) = static_regex(r"public\s+function\s+scope(\w+)\s*\(") else {
        return Vec::new();
    };
    re.captures_iter(source)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
        .map(|raw| {
            let mut chars = raw.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_lowercase(), chars.as_str()),
                None => raw,
            }
        })
        .collect()
}

fn extract_eloquent_relationships(
    source: &str,
    use_map: &HashMap<String, String>,
    namespace: Option<&str>,
) -> Vec<EloquentRelationship> {
    let rel_alt = RELATIONSHIP_MAP
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join("|");
    let template = r"public\s+function\s+(\w+)\s*\([^)]*\)(?:\s*:\s*\w+)?\s*\{[^}]*\$this->(__REL__)\s*\(\s*([\w\\]+::class)";
    let pattern = template.replace("__REL__", &rel_alt);
    let Ok(re) = cached_regex(&pattern) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        let method_name = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let rel_type = cap.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
        let class_ref = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let related_class = resolve_eloquent_class(class_ref, use_map, namespace);
        let edge_type = RELATIONSHIP_MAP
            .iter()
            .find(|(r, _)| *r == rel_type)
            .map(|(_, e)| *e)
            .unwrap_or("")
            .to_string();
        out.push(EloquentRelationship {
            method_name,
            rel_type,
            related_class,
            edge_type,
        });
    }
    out
}

fn resolve_eloquent_class(
    reference: &str,
    use_map: &HashMap<String, String>,
    namespace: Option<&str>,
) -> String {
    if let Some(stripped) = reference.strip_suffix("::class") {
        let stripped = stripped.trim_start_matches('\\');
        if stripped.contains('\\') {
            return stripped.to_string();
        }
        if let Some(fqn) = use_map.get(stripped) {
            return fqn.clone();
        }
        if let Some(ns) = namespace.filter(|ns| !ns.is_empty()) {
            return format!("{ns}\\{stripped}");
        }
        return stripped.to_string();
    }
    reference.to_string()
}

// ── FormRequest (`requests.ts`) ──────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormRequestInfo {
    pub class_name: String,
    pub fqn: String,
    pub rules: Vec<(String, String)>,
}

pub fn extract_form_request(source: &str) -> Option<FormRequestInfo> {
    let re = static_regex(
        r"class\s+(\w+)\s+extends\s+(?:\\?(?:Illuminate\\Foundation\\Http\\)?)?FormRequest\b",
    )
    .expect("form request regex");
    let cap = re.captures(source)?;
    let class_name = cap.get(1)?.as_str().to_string();
    let namespace = regex_first(r"namespace\s+([\w\\]+)\s*;", source);
    let fqn = match namespace.as_deref() {
        Some(ns) if !ns.is_empty() => format!("{ns}\\{class_name}"),
        _ => class_name.clone(),
    };
    let rules = extract_form_rules(source);
    Some(FormRequestInfo {
        class_name,
        fqn,
        rules,
    })
}

fn extract_form_rules(source: &str) -> Vec<(String, String)> {
    let re = static_regex(
        r"(?s)function\s+rules\s*\(\s*\)(?:\s*:\s*array)?\s*\{.*?\breturn\s*\[(.*?)\]\s*;",
    )
    .expect("rules regex");
    let Some(cap) = re.captures(source) else {
        return Vec::new();
    };
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    let pair_re =
        static_regex(r#"['"]([^'"]+)['"]\s*=>\s*['"]([^'"]+)['"]"#).expect("rule pair regex");
    pair_re
        .captures_iter(body)
        .filter_map(|c| {
            Some((
                c.get(1)?.as_str().to_string(),
                c.get(2)?.as_str().to_string(),
            ))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormRequestUsage {
    pub method_name: String,
    pub request_class: String,
}

pub fn detect_form_request_usage(source: &str) -> Vec<FormRequestUsage> {
    let use_map = build_php_use_map(source);
    let re = static_regex(r"public\s+function\s+(\w+)\s*\(\s*(\w+)\s+\$\w+").expect("usage regex");
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        let method_name = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let type_hint = cap.get(2).map(|m| m.as_str()).unwrap_or("");
        let fqn = use_map
            .get(type_hint)
            .cloned()
            .unwrap_or_else(|| type_hint.to_string());
        if type_hint.ends_with("Request") || fqn.contains("Request") {
            out.push(FormRequestUsage {
                method_name,
                request_class: fqn,
            });
        }
    }
    out
}

// ── Events (`events.ts`) ─────────────────────────────────────────────────

pub fn extract_event_listeners(source: &str) -> Vec<(String, Vec<String>)> {
    let use_map = build_php_use_map(source);
    let Ok(listen_re) = static_regex(r"(?s)\$listen\s*=\s*\[(.*?)\]\s*;") else {
        return Vec::new();
    };
    let Some(cap) = listen_re.captures(source) else {
        return Vec::new();
    };
    let body = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    let pair_re = static_regex(r"(?s)([\w\\]+)::class\s*=>\s*\[(.*?)\]").expect("pair regex");
    let listener_re = static_regex(r"([\w\\]+)::class").expect("listener regex");
    let mut out = Vec::new();
    for pair in pair_re.captures_iter(body) {
        let event_ref = pair.get(1).map(|m| m.as_str()).unwrap_or("");
        let event_class = resolve_event_class(event_ref, &use_map);
        let listeners_block = pair.get(2).map(|m| m.as_str()).unwrap_or("");
        let listeners = listener_re
            .captures_iter(listeners_block)
            .filter_map(|c| c.get(1).map(|m| m.as_str()))
            .map(|name| resolve_event_class(name, &use_map))
            .collect();
        out.push((event_class, listeners));
    }
    out
}

pub fn detect_event_dispatches(source: &str) -> Vec<String> {
    let use_map = build_php_use_map(source);
    let mut out = Vec::new();
    let event_re = static_regex(r"\bevent\s*\(\s*new\s+(\w+)\s*\(").expect("event regex");
    for cap in event_re.captures_iter(source) {
        if let Some(name) = cap.get(1) {
            out.push(resolve_event_class(name.as_str(), &use_map));
        }
    }
    let dispatch_re = static_regex(r"(\w+)::dispatch\s*\(").expect("dispatch regex");
    for cap in dispatch_re.captures_iter(source) {
        let cls = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        if matches!(cls, "Route" | "Bus" | "Queue") {
            continue;
        }
        out.push(resolve_event_class(cls, &use_map));
    }
    out
}

fn resolve_event_class(reference: &str, use_map: &HashMap<String, String>) -> String {
    if reference.contains('\\') {
        return reference.trim_start_matches('\\').to_string();
    }
    use_map
        .get(reference)
        .cloned()
        .unwrap_or_else(|| reference.to_string())
}

// ── Composer discovery (`edges.ts`) ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerLaravelRef {
    pub fqn: String,
    pub kind: &'static str,
}

/// Parse `extra.laravel.providers` / `extra.laravel.aliases` from composer.json.
pub fn extract_composer_laravel_refs(source: &str) -> Vec<ComposerLaravelRef> {
    let Ok(json) = serde_json::from_str::<Value>(source) else {
        return Vec::new();
    };
    let Some(extra) = json
        .get("extra")
        .and_then(|v| v.get("laravel"))
        .and_then(|v| v.as_object())
    else {
        return Vec::new();
    };
    let mut refs = Vec::new();
    if let Some(providers) = extra.get("providers").and_then(|v| v.as_array()) {
        for provider in providers {
            if let Some(fqn) = provider.as_str() {
                refs.push(ComposerLaravelRef {
                    fqn: normalize_fqn(fqn),
                    kind: "provider",
                });
            }
        }
    }
    if let Some(aliases) = extra.get("aliases").and_then(|v| v.as_object()) {
        for alias in aliases.values() {
            if let Some(fqn) = alias.as_str() {
                refs.push(ComposerLaravelRef {
                    fqn: normalize_fqn(fqn),
                    kind: "alias",
                });
            }
        }
    }
    refs
}

fn normalize_fqn(raw: &str) -> String {
    raw.replace("\\\\", "\\")
        .trim_start_matches('\\')
        .to_string()
}

// ── Per-file extraction ──────────────────────────────────────────────────

/// Extract Laravel artifacts from one PHP file (`extractNodes()`).
pub fn extract_laravel_file(rel_path: &str, source: &str) -> IntegrationResult {
    let mut result = IntegrationResult::default();

    // Config roles (parsed config itself is not persisted in TS either).
    if is_kernel_file(rel_path) {
        result.framework_role = Some("middleware_config".to_string());
    }
    if is_bootstrap_app_file(rel_path) {
        result.framework_role = Some("bootstrap_config".to_string());
    }
    if is_route_service_provider(rel_path) {
        result.framework_role = Some("route_provider".to_string());
    }

    if is_route_file(rel_path) {
        result.routes = extract_laravel_routes(source);
        result.framework_role = Some("route".to_string());
    }
    if is_migration_file(rel_path) {
        result.migrations = extract_laravel_migrations(source, rel_path);
        result.framework_role = Some("migration".to_string());
    }
    if extract_eloquent_model(source).is_some() {
        result.framework_role = Some("model".to_string());
    }
    if extract_form_request(source).is_some() {
        result.framework_role = Some("form_request".to_string());
    }
    if rel_path.contains("EventServiceProvider") {
        result.framework_role = Some("event_provider".to_string());
    }

    result
}

/// Tokenize a PHP `route file` into only routes (exported helper for tests).
pub fn extract_laravel_route_result(rel_path: &str, source: &str) -> IntegrationResult {
    if !rel_path.ends_with(".php") {
        return IntegrationResult::default();
    }
    extract_laravel_file(rel_path, source)
}

/// Pass-2 anchored edge resolution for Laravel: Eloquent relations, FormRequest
/// usage, event listeners/dispatches, and composer package discovery.
pub fn resolve_laravel_edges(files: &[SourceFile], symbols: &SymbolIndex) -> Vec<ResolvedEdge> {
    let mut edges = Vec::new();

    for file in files.iter().filter(|f| f.language == "php") {
        let Some(source) = file.read_source() else {
            continue;
        };
        let source = source.as_str();
        let file_symbols = symbols.symbols_by_file(file.file_id);

        if source.contains("Model") {
            if let Some(model) = extract_eloquent_model(source) {
                if let Some(source_symbol) = symbols.find_by_fqn(&model.fqn) {
                    for rel in &model.relationships {
                        let Some(target_symbol) = symbols.find_by_fqn(&rel.related_class) else {
                            continue;
                        };
                        edges.push(ResolvedEdge::between_symbols(
                            &rel.edge_type,
                            &source_symbol.symbol_id,
                            &target_symbol.symbol_id,
                            Some(metadata(vec![
                                ("method", Value::String(rel.method_name.clone())),
                                ("relationType", Value::String(rel.rel_type.clone())),
                            ])),
                        ));
                    }
                }
            }
        }

        if source.contains("Request") {
            let usages = detect_form_request_usage(source);
            if !usages.is_empty() {
                if let Some(controller_class) = file_symbols.iter().find(|s| s.kind == "class") {
                    let _ = controller_class;
                    for usage in usages {
                        let Some(method_symbol) = file_symbols
                            .iter()
                            .find(|s| s.kind == "method" && s.name == usage.method_name)
                        else {
                            continue;
                        };
                        let Some(request_symbol) = symbols.find_by_fqn(&usage.request_class) else {
                            continue;
                        };
                        edges.push(ResolvedEdge::between_symbols(
                            "validates_with",
                            &method_symbol.symbol_id,
                            &request_symbol.symbol_id,
                            Some(metadata(vec![("method", Value::String(usage.method_name))])),
                        ));
                    }
                }
            }
        }

        if source.contains("$listen") {
            for (event_class, listeners) in extract_event_listeners(source) {
                let Some(event_symbol) = symbols.find_by_fqn(&event_class) else {
                    continue;
                };
                for listener_fqn in listeners {
                    let Some(listener_symbol) = symbols.find_by_fqn(&listener_fqn) else {
                        continue;
                    };
                    edges.push(ResolvedEdge::between_symbols(
                        "listens_to",
                        &listener_symbol.symbol_id,
                        &event_symbol.symbol_id,
                        None,
                    ));
                }
            }
        }

        if source.contains("dispatch") || source.contains("event(") {
            let dispatches = detect_event_dispatches(source);
            if !dispatches.is_empty() {
                if let Some(cls) = file_symbols.iter().find(|s| s.kind == "class") {
                    for event_fqn in dispatches {
                        let Some(event_symbol) = symbols.find_by_fqn(&event_fqn) else {
                            continue;
                        };
                        edges.push(ResolvedEdge::between_symbols(
                            "dispatches",
                            &cls.symbol_id,
                            &event_symbol.symbol_id,
                            None,
                        ));
                    }
                }
            }
        }
    }

    // Composer auto-registered providers / aliases (file -> symbol references).
    for file in files.iter().filter(|f| f.path.ends_with("composer.json")) {
        let Some(source) = file.read_source() else {
            continue;
        };
        let refs = extract_composer_laravel_refs(&source);
        if refs.is_empty() {
            continue;
        }
        let package_prefix = match file.path.strip_suffix("/composer.json") {
            Some(prefix) => format!("{prefix}/"),
            None => file.path.clone(),
        };
        for reg in refs {
            let scoped = files
                .iter()
                .filter(|f| f.path.starts_with(&package_prefix))
                .find_map(|f| {
                    symbols
                        .symbols_by_file(f.file_id)
                        .into_iter()
                        .find(|s| s.fqn.as_deref() == Some(reg.fqn.as_str()))
                        .cloned()
                });
            let target = scoped.or_else(|| symbols.find_by_fqn(&reg.fqn).cloned());
            let Some(target) = target else {
                continue;
            };
            edges.push(ResolvedEdge::from_file_to_symbol(
                "references",
                &file.path,
                &target.symbol_id,
                Some(json!({
                    "registration": reg.kind,
                    "via": "composer_laravel_discovery",
                    "fqn": reg.fqn,
                })),
            ));
        }
    }

    edges
}
