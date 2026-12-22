// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of `extractUrlPatterns` from
//! `src/indexer/plugins/integration/framework/django/urls.ts`.
//!
//! Django `urls.py` files yield `routes` rows (`framework_role = "url_config"`).
//! `include()` edges are metadata-only in TS and dropped at persistence; this
//! pass records routes only, matching persisted TS output.

use super::{collapse_slashes, IntegrationOutput, RawRoute};
use crate::regex_base::static_regex;

/// True for Django URL configuration files.
pub fn is_urls_file(path: &str) -> bool {
    static_regex(r"urls\.py$")
        .expect("valid urls regex")
        .is_match(path)
}

/// Extract URL patterns from a Django `urls.py` source.
pub fn extract_urls(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("django");
    out.framework_role = Some("url_config".to_string());

    extract_path_calls(source, &mut out.routes);
    extract_re_path_calls(source, &mut out.routes);
    extract_legacy_url_calls(source, &mut out.routes);
    extract_drf_router_patterns(source, &mut out.routes);

    out
}

fn extract_path_calls(source: &str, routes: &mut Vec<RawRoute>) {
    let re = static_regex(
        r#"path\s*\(\s*['"]([^'"]*)['"]\s*,\s*([^,]+(?:\([^)]*\))?[^,]*)(?:\s*,\s*([^)]*))?\s*\)"#,
    )
    .expect("valid path regex");
    let include_re = static_regex(r#"include\s*\(\s*['"]([^'"]+)"#).expect("include regex");
    for m in re.captures_iter(source) {
        let uri = &m[1];
        let handler = m[2].trim();
        let extra = m.get(3).map(|x| x.as_str()).unwrap_or("");
        // `path('api/', include('app.urls'))` only produces a metadata edge in
        // TS, dropped at persistence.
        if include_re.is_match(handler) {
            continue;
        }
        let name = extract_route_name(extra);
        let view_name = normalize_view_ref(handler);
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: collapse_slashes(&format!("/{uri}")),
            name,
            controller_ref: Some(view_name),
            middleware: Vec::new(),
            line: None,
            metadata: None,
        });
    }
}

fn extract_re_path_calls(source: &str, routes: &mut Vec<RawRoute>) {
    let re =
        static_regex(r#"re_path\s*\(\s*r?['"]([^'"]+)['"]\s*,\s*([^,)]+)(?:\s*,\s*([^)]*))?\s*\)"#)
            .expect("valid re_path regex");
    for m in re.captures_iter(source) {
        let pattern = &m[1];
        let handler = m[2].trim();
        let extra = m.get(3).map(|x| x.as_str()).unwrap_or("");
        if handler.contains("include(") {
            continue;
        }
        let name = extract_route_name(extra);
        let view_name = normalize_view_ref(handler);
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: regex_pattern_to_uri(pattern),
            name,
            controller_ref: Some(view_name),
            middleware: Vec::new(),
            line: None,
            metadata: None,
        });
    }
}

fn extract_legacy_url_calls(source: &str, routes: &mut Vec<RawRoute>) {
    let re =
        static_regex(r#"\burl\s*\(\s*r?['"]([^'"]+)['"]\s*,\s*([^,)]+)(?:\s*,\s*([^)]*))?\s*\)"#)
            .expect("valid legacy url regex");
    let include_re = static_regex(r#"include\s*\(\s*['"]([^'"]+)"#).expect("include regex");
    for m in re.captures_iter(source) {
        let pattern = &m[1];
        let handler = m[2].trim();
        let extra = m.get(3).map(|x| x.as_str()).unwrap_or("");
        if include_re.is_match(handler) {
            continue;
        }
        let name = extract_route_name(extra);
        let view_name = normalize_view_ref(handler);
        routes.push(RawRoute {
            method: "GET".to_string(),
            uri: regex_pattern_to_uri(pattern),
            name,
            controller_ref: Some(view_name),
            middleware: Vec::new(),
            line: None,
            metadata: None,
        });
    }
}

fn extract_drf_router_patterns(source: &str, routes: &mut Vec<RawRoute>) {
    let re = static_regex(
        r#"(\w+)\.register\s*\(\s*r?['"]([^'"]+)['"]\s*,\s*(\w+)(?:\s*,\s*([^)]*))?\s*\)"#,
    )
    .expect("valid router regex");
    let basename_re = static_regex(r#"basename\s*=\s*['"]([^'"]+)['"]"#).expect("basename regex");
    let view_set_routes: &[(&str, &str, &str)] = &[
        ("GET", "/", "list"),
        ("POST", "/", "create"),
        ("GET", "/{pk}/", "retrieve"),
        ("PUT", "/{pk}/", "update"),
        ("PATCH", "/{pk}/", "partial_update"),
        ("DELETE", "/{pk}/", "destroy"),
    ];
    for m in re.captures_iter(source) {
        let prefix = &m[2];
        let view_set_name = &m[3];
        let extra = m.get(4).map(|x| x.as_str()).unwrap_or("");
        let basename = basename_re
            .captures(extra)
            .map(|c| c[1].to_string())
            .unwrap_or_else(|| prefix.to_string());
        for (method, suffix, action) in view_set_routes {
            routes.push(RawRoute {
                method: (*method).to_string(),
                uri: collapse_slashes(&format!("/{prefix}{suffix}")),
                name: Some(format!("{basename}-{action}")),
                controller_ref: Some(format!("{view_set_name}.{action}")),
                middleware: Vec::new(),
                line: None,
                metadata: None,
            });
        }
    }
}

fn extract_route_name(extra_args: &str) -> Option<String> {
    static_regex(r#"name\s*=\s*['"]([^'"]+)['"]"#)
        .expect("name regex")
        .captures(extra_args)
        .map(|c| c[1].to_string())
}

fn normalize_view_ref(handler: &str) -> String {
    let as_view = static_regex(r"\.as_view\s*\(\s*\)").expect("as_view regex");
    as_view.replace(handler.trim(), "").trim().to_string()
}

fn regex_pattern_to_uri(pattern: &str) -> String {
    let mut uri = pattern.to_string();
    if let Some(stripped) = uri.strip_prefix('^') {
        uri = stripped.to_string();
    }
    if let Some(stripped) = uri.strip_suffix('$') {
        uri = stripped.to_string();
    }
    let named = static_regex(r"\(\?P<(\w+)>[^)]+\)").expect("named group regex");
    uri = named.replace_all(&uri, "{${1}}").to_string();
    let unnamed = static_regex(r"\([^)]+\)").expect("unnamed group regex");
    uri = unnamed.replace_all(&uri, "{param}").to_string();
    if !uri.starts_with('/') {
        uri = format!("/{uri}");
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_path_re_path_and_router_routes() {
        let src = r#"
from django.urls import path, re_path, include
from . import views
from rest_framework import routers

router = routers.DefaultRouter()
router.register(r'users', UserViewSet, basename='user')

urlpatterns = [
    path('', views.home, name='home'),
    path('articles/<int:year>/', views.year_archive, name='archive'),
    path('users/', include('users.urls')),
    re_path(r'^reports/(?P<pk>\d+)/$', views.report),
    path('cbv/', UserView.as_view(), name='cbv'),
]
"#;
        let out = extract_urls(src);
        assert_eq!(out.framework_role.as_deref(), Some("url_config"));
        let find = |method: &str, uri: &str| {
            out.routes
                .iter()
                .find(|r| r.method == method && r.uri == uri)
                .unwrap_or_else(|| panic!("missing {method} {uri}: {:?}", out.routes))
        };
        let home = find("GET", "/");
        assert_eq!(home.name.as_deref(), Some("home"));
        assert_eq!(home.controller_ref.as_deref(), Some("views.home"));

        let archive = find("GET", "/articles/<int:year>/");
        assert_eq!(archive.name.as_deref(), Some("archive"));

        let cbv = find("GET", "/cbv/");
        assert_eq!(cbv.controller_ref.as_deref(), Some("UserView"));

        let report = find("GET", "/reports/{pk}/");
        assert_eq!(report.controller_ref.as_deref(), Some("views.report"));

        // include() does not become a route (its metadata edge is dropped in TS).
        assert!(!out.routes.iter().any(|r| r
            .controller_ref
            .as_deref()
            .unwrap_or("")
            .contains("include")));

        let retrieve = find("GET", "/users/{pk}/");
        assert_eq!(retrieve.name.as_deref(), Some("user-retrieve"));
        assert_eq!(
            retrieve.controller_ref.as_deref(),
            Some("UserViewSet.retrieve")
        );
        assert_eq!(
            out.routes
                .iter()
                .filter(|r| r.uri.starts_with("/users"))
                .count(),
            6
        );
    }

    #[test]
    fn handles_legacy_url_patterns() {
        let src = "url(r'^legacy/(?P<id>\\d+)/$', 'app.views.legacy', name='legacy')";
        let out = extract_urls(src);
        assert!(out
            .routes
            .iter()
            .any(|r| r.uri == "/legacy/{id}/" && r.name.as_deref() == Some("legacy")));
    }

    #[test]
    fn matches_only_urls_files() {
        assert!(is_urls_file("app/urls.py"));
        assert!(!is_urls_file("app/views.py"));
    }
}
