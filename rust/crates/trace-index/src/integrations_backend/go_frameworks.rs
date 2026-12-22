// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Go web framework integrations: Gin and Echo (priority 25).
//!
//! Ports `src/indexer/plugins/integration/framework/{gin,echo}/index.ts`.
//! Both are regex-only route extractors: no symbols, no edges, no handlers —
//! groups and middleware become pseudo-routes (`method: "USE"`), matching the
//! TS behavior (including the documented gap that handlers/middleware names are
//! never recorded).

use std::path::Path;

use super::common::{cached_regex, static_regex};
use super::model::{IntegrationResult, RawRoute};

fn detect_go_dependency(root: &Path, needle: &str) -> bool {
    if let Ok(content) = std::fs::read_to_string(root.join("go.mod")) {
        if content.contains(needle) {
            return true;
        }
    }
    std::fs::read_to_string(root.join("go.sum"))
        .map(|content| content.contains(needle))
        .unwrap_or(false)
}

pub fn detect_gin(root: &Path) -> bool {
    detect_go_dependency(root, "github.com/gin-gonic/gin")
}

pub fn detect_echo(root: &Path) -> bool {
    detect_go_dependency(root, "github.com/labstack/echo")
}

struct GoRouterSpec {
    /// Regex method alternation.
    methods: &'static str,
    /// Whether middleware calls include `Pre(...)` in addition to `Use(...)`.
    include_pre: bool,
    route_role: &'static str,
    group_role: &'static str,
    middleware_role: &'static str,
}

const GIN_SPEC: GoRouterSpec = GoRouterSpec {
    methods: "GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS|Any",
    include_pre: false,
    route_role: "gin_route",
    group_role: "gin_group",
    middleware_role: "gin_middleware",
};

const ECHO_SPEC: GoRouterSpec = GoRouterSpec {
    methods: "GET|POST|PUT|DELETE|PATCH|HEAD|OPTIONS|CONNECT|TRACE",
    include_pre: true,
    route_role: "echo_route",
    group_role: "echo_group",
    middleware_role: "echo_middleware",
};

pub fn extract_gin_file(rel_path: &str, source: &str) -> IntegrationResult {
    let _ = rel_path;
    extract_go_router_file(source, &GIN_SPEC)
}

pub fn extract_echo_file(rel_path: &str, source: &str) -> IntegrationResult {
    let _ = rel_path;
    extract_go_router_file(source, &ECHO_SPEC)
}

fn extract_go_router_file(source: &str, spec: &GoRouterSpec) -> IntegrationResult {
    let mut result = IntegrationResult::default();

    // Route calls: r.GET("/path", handler)
    let route_re = cached_regex(&format!(
        r#"\b(\w+)\s*\.\s*({})\s*\(\s*"([^"]+)""#,
        spec.methods
    ))
    .expect("go route regex");
    let mut routes: Vec<RawRoute> = route_re
        .captures_iter(source)
        .map(|cap| RawRoute {
            method: cap
                .get(2)
                .map(|m| m.as_str().to_uppercase())
                .unwrap_or_default(),
            uri: cap
                .get(3)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            ..Default::default()
        })
        .collect();

    // Static serving: r.Static("/assets", "./public") -> GET /assets
    let static_re = static_regex(r#"\b(\w+)\s*\.\s*Static\s*\(\s*"([^"]+)"\s*,\s*"([^"]+)""#)
        .expect("go static regex");
    for cap in static_re.captures_iter(source) {
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: cap
                .get(2)
                .map(|m| m.as_str().to_string())
                .unwrap_or_default(),
            ..Default::default()
        });
    }

    if !routes.is_empty() {
        result.framework_role = Some(spec.route_role.to_string());
        result.routes.extend(routes);
    }

    // Groups: r.Group("/api") -> USE /api
    let group_re =
        static_regex(r#"\b(\w+)\s*\.\s*Group\s*\(\s*"([^"]+)""#).expect("go group regex");
    let groups: Vec<String> = group_re
        .captures_iter(source)
        .filter_map(|cap| cap.get(2).map(|m| m.as_str().to_string()))
        .collect();
    if !groups.is_empty() {
        result.set_role_if_none(spec.group_role);
        for prefix in groups {
            result.routes.push(RawRoute {
                method: "USE".to_string(),
                uri: prefix,
                ..Default::default()
            });
        }
    }

    // Middleware: r.Use(mw) / e.Pre(mw) -> USE / (one per match, name lost)
    let middleware_pattern = if spec.include_pre {
        r"\b(\w+)\s*\.\s*(?:Use|Pre)\s*\(\s*(\w[\w.]*)"
    } else {
        r"\b(\w+)\s*\.\s*Use\s*\(\s*(\w[\w.]*)"
    };
    let middleware_re = cached_regex(middleware_pattern).expect("go middleware regex");
    let middleware_count = middleware_re.captures_iter(source).count();
    if middleware_count > 0 {
        result.set_role_if_none(spec.middleware_role);
        for _ in 0..middleware_count {
            result.routes.push(RawRoute {
                method: "USE".to_string(),
                uri: "/".to_string(),
                ..Default::default()
            });
        }
    }

    result
}
