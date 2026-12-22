// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Flask integration (framework plugin `flask`, priority 10).
//!
//! Ports `src/indexer/plugins/integration/framework/flask/index.ts`. The TS
//! plugin parses Python with tree-sitter; here the decorator/function scanning
//! is done by the line-based helpers in `common.rs` (same extracted shapes).
//! All edges are metadata-only and therefore dropped by parity persistence;
//! routes persist.

use serde_json::json;

use super::common::{cached_regex, static_regex};
use super::common::{
    first_positional_arg, first_string_positional_arg, keyword_value, line_of_index,
    parse_python_attr_decorator, parse_python_call_decorator, parse_python_functions,
    unquote_python, PythonFunction,
};
use super::model::{IntegrationResult, RawEdge, RawRoute};

const DEFAULT_METHODS: &[&str] = &["GET"];

pub fn extract_flask_file(rel_path: &str, source: &str) -> IntegrationResult {
    let mut result = IntegrationResult::default();
    if !source.contains("flask")
        && !source.contains("Flask")
        && !source.contains("Blueprint")
        && !source.contains("@app.")
        && !source.contains("@bp.")
        && !source.contains(".route(")
    {
        return result;
    }
    let functions = parse_python_functions(source);
    extract_routes(&functions, rel_path, &mut result);
    extract_blueprint_mounts(source, rel_path, &mut result);
    extract_before_request_hooks(&functions, rel_path, &mut result);
    extract_error_handlers(&functions, rel_path, &mut result);

    if !result.routes.is_empty() || !result.edges.is_empty() {
        result.framework_role = Some("flask_routes".to_string());
    }
    result
}

fn extract_methods_arg(args: &str) -> Option<Vec<String>> {
    let raw = keyword_value(args, "methods")?;
    let trimmed = raw.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    let items: Vec<String> = static_regex(r#"['"]([^'"]+)['"]"#)
        .map(|re| {
            re.captures_iter(trimmed)
                .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}

fn extract_routes(functions: &[PythonFunction], rel_path: &str, result: &mut IntegrationResult) {
    for func in functions {
        for (dec, _dec_line) in &func.decorators {
            let Some((_obj, attr, args)) = parse_python_call_decorator(dec) else {
                continue;
            };
            if attr != "route" {
                continue;
            }
            let Some(uri) = first_string_positional_arg(&args) else {
                continue;
            };
            let methods = extract_methods_arg(&args)
                .unwrap_or_else(|| DEFAULT_METHODS.iter().map(|m| (*m).to_string()).collect());
            for method in methods {
                let method = method.to_uppercase();
                let line = func.def_line;
                result.routes.push(RawRoute {
                    method: method.clone(),
                    uri: uri.clone(),
                    controller_symbol_id: Some(func.name.clone()),
                    line: Some(line),
                    ..Default::default()
                });
                result.edges.push(RawEdge::metadata_only(
                    "flask_route",
                    Some(json!({
                        "method": method,
                        "uri": uri,
                        "handler": func.name,
                        "filePath": rel_path,
                        "line": line,
                    })),
                ));
            }
        }
    }
}

fn scan_attr_calls(source: &str, attr: &str) -> Vec<(String, String, i64)> {
    // (object, args, line) for `<obj>.<attr>(...)` calls.
    let pattern = format!(r"\b([\w.]+)\.{attr}\s*\(");
    let Ok(re) = cached_regex(&pattern) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        let full = cap.get(0).expect("full match");
        let open_idx = full.end() - 1;
        let Some(close_idx) = super::common::find_matching_delimiter(source, open_idx, '(', ')')
        else {
            continue;
        };
        let object = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let args = source[open_idx + 1..close_idx].to_string();
        let line = line_of_index(source, full.start());
        out.push((object, args, line));
    }
    out
}

fn extract_blueprint_mounts(source: &str, rel_path: &str, result: &mut IntegrationResult) {
    for (_object, args, line) in scan_attr_calls(source, "register_blueprint") {
        let Some(blueprint) = first_positional_arg(&args) else {
            continue;
        };
        let url_prefix = keyword_value(&args, "url_prefix")
            .map(|v| {
                if v.starts_with('"') || v.starts_with('\'') {
                    unquote_python(&v)
                } else {
                    v
                }
            })
            .unwrap_or_default();
        result.edges.push(RawEdge::metadata_only(
            "flask_blueprint_mounts",
            Some(json!({
                "blueprint": blueprint,
                "urlPrefix": url_prefix,
                "filePath": rel_path,
                "line": line,
            })),
        ));
    }
}

fn extract_before_request_hooks(
    functions: &[PythonFunction],
    rel_path: &str,
    result: &mut IntegrationResult,
) {
    for func in functions {
        for (dec, _dec_line) in &func.decorators {
            let Some((_obj, attr)) = parse_python_attr_decorator(dec) else {
                continue;
            };
            if attr != "before_request" && attr != "before_app_request" {
                continue;
            }
            result.edges.push(RawEdge::metadata_only(
                "flask_before_request",
                Some(json!({
                    "handler": func.name,
                    "hookType": attr,
                    "filePath": rel_path,
                    "line": func.def_line,
                })),
            ));
        }
    }
}

fn extract_error_handlers(
    functions: &[PythonFunction],
    rel_path: &str,
    result: &mut IntegrationResult,
) {
    for func in functions {
        for (dec, _dec_line) in &func.decorators {
            let Some((_obj, attr, args)) = parse_python_call_decorator(dec) else {
                continue;
            };
            if attr != "errorhandler" {
                continue;
            }
            let error_code = first_positional_arg(&args).unwrap_or_else(|| "unknown".to_string());
            result.edges.push(RawEdge::metadata_only(
                "flask_error_handler",
                Some(json!({
                    "handler": func.name,
                    "errorCode": error_code,
                    "filePath": rel_path,
                    "line": func.def_line,
                })),
            ));
        }
    }
}
