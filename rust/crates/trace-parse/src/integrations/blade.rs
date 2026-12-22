// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of `src/indexer/plugins/integration/view/blade/index.ts`.
//!
//! Blade templates (`.blade.php`) yield a `framework_role` (`blade_layout`
//! when they declare `@yield`, else `blade_view`) and file→file edges for
//! `@extends`, `@include`, `@component`, `<x-…>` and `<script src>` assets,
//! plus `calls` edges from Blade expressions to indexed PHP functions. These
//! match the TS node anchors exactly (file→file / file→symbol).

use std::collections::HashSet;

use serde_json::json;

use super::{line_at, Endpoint, IntegrationEdge, IntegrationOutput};
use crate::regex_base::{cached_regex, static_regex};

/// True for Blade template files.
pub fn is_blade_file(path: &str) -> bool {
    path.ends_with(".blade.php")
}

fn blade_name_to_path(name: &str) -> String {
    format!("resources/views/{}.blade.php", name.replace('.', "/"))
}

fn x_component_to_path(name: &str) -> String {
    format!("resources/views/components/{name}.blade.php")
}

fn builtin_calls() -> HashSet<&'static str> {
    [
        "echo",
        "print",
        "isset",
        "empty",
        "unset",
        "list",
        "require",
        "include",
        "require_once",
        "include_once",
        "exit",
        "die",
        "array",
        "count",
        "array_map",
        "array_filter",
        "array_merge",
        "array_keys",
        "array_values",
        "in_array",
        "implode",
        "explode",
        "str_replace",
        "strtolower",
        "strtoupper",
        "substr",
        "strlen",
        "trim",
        "json_encode",
        "json_decode",
        "sprintf",
        "printf",
        "number_format",
        "date",
        "time",
        "strtotime",
        "htmlspecialchars",
        "nl2br",
        "e",
        "old",
        "request",
        "session",
        "auth",
        "config",
        "env",
        "trans",
        "__",
        "route",
        "url",
        "asset",
        "mix",
        "vite",
        "csrf_token",
        "method_field",
        "view",
        "response",
        "redirect",
        "back",
        "abort",
        "dd",
        "dump",
        "optional",
        "data_get",
        "data_set",
        "tap",
        "with",
        "value",
        "collect",
        "app",
        "resolve",
        "now",
        "today",
        "cache",
        "storage_path",
        "base_path",
        "public_path",
        "resource_path",
        "app_path",
        "config_path",
        "database_path",
        "logger",
        "info",
        "error",
        "throw_if",
        "throw_unless",
        "is_null",
        "is_array",
        "is_string",
        "is_numeric",
        "is_bool",
        "is_object",
        "Str",
        "Arr",
        "Carbon",
        "DB",
        "Log",
        "Cache",
        "Storage",
        "File",
    ]
    .into_iter()
    .collect()
}

/// Extract Blade directives, expression calls, and asset references.
pub fn extract(path: &str, source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("blade");

    let yield_re = static_regex(r#"@yield\(\s*['"]([\w.-]+)['"]"#).expect("yield regex");
    out.framework_role = Some(if yield_re.is_match(source) {
        "blade_layout".to_string()
    } else {
        "blade_view".to_string()
    });

    // Directives, grouped by type in the same order as TS `extractBladeDirectives`.
    let directive_res: [(&str, &str, &str); 4] = [
        (
            "extends",
            r#"@extends\(\s*['"]([\w.-]+)['"]\s*\)"#,
            "blade_extends",
        ),
        (
            "include",
            r#"@include(?:If|When|Unless|First)?\(\s*['"]([\w.-]+)['"]"#,
            "blade_includes",
        ),
        (
            "component",
            r#"@component\(\s*['"]([\w.-]+)['"]"#,
            "blade_component",
        ),
        ("x-component", r"<x-([\w.-]+)", "blade_component"),
    ];
    for (directive, pattern, edge_type) in directive_res {
        let re = cached_regex(pattern).expect("directive regex");
        for m in re.captures_iter(source) {
            let name = m[1].to_string();
            let line = line_at(source, m.get(0).unwrap().start());
            let target_path = if directive == "x-component" {
                x_component_to_path(&name)
            } else {
                blade_name_to_path(&name)
            };
            out.edges.push(IntegrationEdge {
                source: Endpoint::CurrentFile,
                target: Endpoint::FilePath(target_path),
                edge_type: edge_type.to_string(),
                metadata: Some(json!({
                    "directive": directive,
                    "name": name,
                    "line": line,
                })),
            });
        }
    }

    // Function calls inside Blade expressions → PHP function symbols.
    for call in extract_function_calls(source) {
        out.edges.push(IntegrationEdge {
            source: Endpoint::CurrentFile,
            target: Endpoint::SymbolName {
                name: call.name.clone(),
                kind: Some("function".to_string()),
            },
            edge_type: "calls".to_string(),
            metadata: Some(json!({
                "callee": call.name,
                "line": call.line,
                "kind": "blade_expr",
            })),
        });
    }

    // `<script src="...">` asset references.
    let script_re = static_regex(r#"(?i)<script\b[^>]*\bsrc\s*=\s*(?:"([^"]+)"|'([^']+)')"#)
        .expect("script src regex");
    for m in script_re.captures_iter(source) {
        let raw = m
            .get(1)
            .or_else(|| m.get(2))
            .map(|g| g.as_str().trim().to_string())
            .unwrap_or_default();
        if raw.is_empty() {
            continue;
        }
        let line = line_at(source, m.get(0).unwrap().start());
        if let Some(candidates) = script_candidates(&raw, path) {
            out.edges.push(IntegrationEdge {
                source: Endpoint::CurrentFile,
                target: Endpoint::FileCandidates(candidates),
                edge_type: "uses_asset".to_string(),
                metadata: Some(json!({
                    "src": raw,
                    "line": line,
                    "kind": "script",
                })),
            });
        }
    }

    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BladeFunctionCall {
    name: String,
    line: i64,
}

fn extract_function_calls(source: &str) -> Vec<BladeFunctionCall> {
    let builtins = builtin_calls();
    let region_res = [
        static_regex(r"\{\{([\s\S]*?)\}\}").expect("expr regex"),
        static_regex(r"\{!!([\s\S]*?)!!\}").expect("raw expr regex"),
        static_regex(r"@php\b([\s\S]*?)@endphp").expect("php block regex"),
        static_regex(
            r"@(?:if|elseif|while|for|foreach|switch|unless|isset|empty)\s*\(([\s\S]*?)\)",
        )
        .expect("directive expr regex"),
    ];
    let call_re = static_regex(r"([a-z_][a-zA-Z0-9_]*)\s*\(").expect("function call regex");

    let mut calls = Vec::new();
    let mut seen: HashSet<(String, i64)> = HashSet::new();

    for region_re in region_res {
        for region in region_re.captures_iter(source) {
            let expr = match region.get(1) {
                Some(g) => g.as_str(),
                None => continue,
            };
            if expr.is_empty() {
                continue;
            }
            let region_start = region.get(0).unwrap().start();
            let base_line = line_at(source, region_start);
            for cm in call_re.captures_iter(expr) {
                let name_match = cm.get(1).unwrap();
                let name = name_match.as_str();
                if builtins.contains(name) {
                    continue;
                }
                // Skip slightly more than static (`::`) and method (`->`) calls
                // and variable/placeholder prefixes, matching the TS lookbehind
                // `(?<![:>$\w])`.
                if let Some(prev) = expr[..name_match.start()].chars().last() {
                    if prev == ':'
                        || prev == '>'
                        || prev == '$'
                        || prev == '_'
                        || prev.is_alphanumeric()
                    {
                        continue;
                    }
                }
                let line_offset = expr[..name_match.start()].matches('\n').count() as i64;
                let line = base_line + line_offset;
                let key = (name.to_string(), line);
                if seen.insert(key) {
                    calls.push(BladeFunctionCall {
                        name: name.to_string(),
                        line,
                    });
                }
            }
        }
    }
    calls
}

/// Candidate paths for a `<script src>` value (port of
/// `resolveBladeScriptSrc` without the final existence check).
pub fn script_candidates(raw: &str, blade_path: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//") {
        return None;
    }
    let helper_re =
        static_regex(r#"(?:mix|asset|secure_asset|url|Vite::asset)\(\s*['"]([^'"]+)['"]\s*\)"#)
            .expect("helper regex");
    let inner_path = if let Some(m) = helper_re.captures(trimmed) {
        m[1].to_string()
    } else {
        let clean = trimmed
            .trim_start_matches("{{")
            .trim()
            .trim_end_matches("}}")
            .trim()
            .to_string();
        if clean.contains("{{")
            || clean.contains("${")
            || static_regex(r"\$[a-zA-Z_]")
                .expect("dynamic regex")
                .is_match(&clean)
        {
            return None;
        }
        clean
    };
    if inner_path.is_empty() {
        return None;
    }

    let vite_prefix = inner_path
        .strip_prefix("resources/")
        .or_else(|| inner_path.strip_prefix("/resources/"))
        .map(|rest| format!("resources/{rest}"));
    let public_path = inner_path.trim_start_matches('/');

    let blade_segments: Vec<&str> = blade_path.split('/').collect();
    let mut candidates = Vec::new();
    for i in (0..blade_segments.len()).rev() {
        let prefix = blade_segments[..i].join("/");
        let with_slash = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        if let Some(vite) = &vite_prefix {
            candidates.push(format!("{with_slash}{vite}"));
        }
        candidates.push(format!("{with_slash}public/{public_path}"));
        candidates.push(format!("{with_slash}resources/{public_path}"));
        if prefix.is_empty() {
            break;
        }
    }
    Some(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_directive_edges_and_layout_role() {
        let src = r#"@extends('layouts.app')
@section('content')
    @include('partials.header')
    <x-user-card name="Nik" />
    @component('components.alert')@endcomponent
@endsection
"#;
        let out = extract("resources/views/home.blade.php", src);
        assert_eq!(out.framework_role.as_deref(), Some("blade_view"));
        let types: Vec<&str> = out.edges.iter().map(|e| e.edge_type.as_str()).collect();
        assert_eq!(
            types,
            vec![
                "blade_extends",
                "blade_includes",
                "blade_component",
                "blade_component"
            ]
        );
        assert_eq!(
            out.edges[0].target,
            Endpoint::FilePath("resources/views/layouts/app.blade.php".to_string())
        );
        assert_eq!(
            out.edges[2].target,
            Endpoint::FilePath("resources/views/components/alert.blade.php".to_string())
        );
        assert_eq!(
            out.edges[3].target,
            Endpoint::FilePath("resources/views/components/user-card.blade.php".to_string())
        );
    }

    #[test]
    fn layout_role_and_asset_resolution() {
        let src = r#"<html><head>
<link rel="stylesheet" href="/css/app.css">
<script src="{{ mix('/js/app.js') }}"></script>
</head><body>@yield('content')</body></html>"#;
        let out = extract("resources/views/layouts/app.blade.php", src);
        assert_eq!(out.framework_role.as_deref(), Some("blade_layout"));
        let asset = out
            .edges
            .iter()
            .find(|e| e.edge_type == "uses_asset")
            .expect("asset edge");
        match &asset.target {
            Endpoint::FileCandidates(candidates) => {
                assert!(candidates.contains(&"public/js/app.js".to_string()));
            }
            other => panic!("unexpected target: {other:?}"),
        }
    }

    #[test]
    fn extracts_php_function_calls_and_filters_builtins() {
        let src = "{{ format_money($price) }} {{ count($items) }}";
        let out = extract("resources/views/show.blade.php", src);
        let calls: Vec<&IntegrationEdge> = out
            .edges
            .iter()
            .filter(|e| e.edge_type == "calls")
            .collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].target,
            Endpoint::SymbolName {
                name: "format_money".to_string(),
                kind: Some("function".to_string())
            }
        );
    }
}
