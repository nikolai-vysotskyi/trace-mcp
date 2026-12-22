// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! FastAPI integration (framework plugin `fastapi`, priority 10).
//!
//! Ports `src/indexer/plugins/integration/framework/fastapi/index.ts` plus the
//! Pass-2 `fastapi_depends` symbol resolution and cross-file include_router
//! mount-prefix composition (`edge-resolvers/fastapi-mounts.ts`).

use std::collections::HashMap;

use serde_json::json;

use super::common::{cached_regex, static_regex};
use super::common::{
    collapse_slashes_keep_leading, find_matching_delimiter, first_positional_arg,
    first_string_positional_arg, keyword_value, line_of_index, parse_python_call_decorator,
    parse_python_functions, python_string_literal_value, split_top_level_args,
    top_level_assignment, unquote_python,
};
use super::model::{IntegrationResult, RawEdge, RawRoute};
use super::resolve::{ResolvedEdge, SourceFile, SymbolIndex};

const HTTP_METHODS: &[&str] = &["get", "post", "put", "delete", "patch", "options", "head"];

const BUILTIN_TYPES: &[&str] = &[
    "str",
    "int",
    "float",
    "bool",
    "bytes",
    "list",
    "dict",
    "tuple",
    "set",
    "frozenset",
    "None",
    "Any",
    "Optional",
    "List",
    "Dict",
    "Request",
    "Response",
    "HTTPException",
];

/// Mount call (`*.include_router(router, prefix=...)`) before resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastApiMount {
    pub mount_file: String,
    pub router_expr: String,
    pub prefix: String,
    pub line: i64,
}

/// Result of cross-file mount resolution: rewrite routes of `target_file`
/// whose metadata router == `router_var` by prepending `prefix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountTarget {
    pub target_file: String,
    pub router_var: String,
    pub prefix: String,
}

pub fn extract_fastapi_file(rel_path: &str, source: &str) -> IntegrationResult {
    let mut result = IntegrationResult::default();
    if !source.contains("fastapi")
        && !source.contains("FastAPI")
        && !source.contains("APIRouter")
        && !source.contains("@app.")
        && !source.contains("@router.")
    {
        return result;
    }

    let router_prefixes = build_router_prefix_map(source);
    let functions = parse_python_functions(source);
    for func in &functions {
        for (dec, _dec_line) in &func.decorators {
            let Some((object, attr, args)) = parse_python_call_decorator(dec) else {
                continue;
            };
            if !HTTP_METHODS.contains(&attr.as_str()) {
                continue;
            }
            let Some(raw_uri) = first_string_positional_arg(&args) else {
                continue;
            };
            let uri = match router_prefixes.get(&object) {
                Some(prefix) => join_route_path(prefix, &raw_uri),
                None => raw_uri,
            };
            let response_model = keyword_value(&args, "response_model").map(|v| {
                if v.starts_with('"') || v.starts_with('\'') {
                    unquote_python(&v)
                } else {
                    v
                }
            });
            let method = attr.to_uppercase();
            let line = func.def_line;

            result.routes.push(RawRoute {
                method: method.clone(),
                uri: uri.clone(),
                controller_symbol_id: Some(func.name.clone()),
                line: Some(line),
                metadata: Some(json!({
                    "router": object,
                    "baseUri": uri,
                })),
                ..Default::default()
            });
            result.edges.push(RawEdge::metadata_only(
                "fastapi_route",
                Some(json!({
                    "method": method,
                    "uri": uri,
                    "handler": func.name,
                    "filePath": rel_path,
                    "line": line,
                })),
            ));
            if let Some(response_model) = &response_model {
                result.edges.push(RawEdge::metadata_only(
                    "fastapi_response_model",
                    Some(json!({
                        "handler": func.name,
                        "responseModel": response_model,
                        "filePath": rel_path,
                    })),
                ));
            }

            extract_depends(&func.params, &func.name, rel_path, &mut result);
            extract_request_models(&func.params, &func.name, rel_path, &mut result);
        }
    }

    extract_router_mounts(source, rel_path, &mut result);

    if !result.routes.is_empty() || !result.edges.is_empty() {
        result.framework_role = Some("fastapi_routes".to_string());
    }
    result
}

fn build_router_prefix_map(source: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(re) = static_regex(r"(?m)^\s*(\w+)\s*=\s*(?:[\w.]+\.)?APIRouter\s*\(") else {
        return map;
    };
    for cap in re.captures_iter(source) {
        let name = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let open_idx = cap.get(0).map(|m| m.end()).unwrap_or(0).saturating_sub(1);
        let Some(close) = find_matching_delimiter(source, open_idx, '(', ')') else {
            continue;
        };
        let args = &source[open_idx + 1..close];
        if let Some(prefix_raw) = keyword_value(args, "prefix") {
            if let Some(prefix) = python_string_literal_value(&prefix_raw) {
                map.insert(name, prefix);
            }
        }
    }
    map
}

fn scan_attr_calls(source: &str, attr: &str) -> Vec<(String, String, i64)> {
    let pattern = format!(r"\b([\w.]+)\.{attr}\s*\(");
    let Ok(re) = cached_regex(&pattern) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for cap in re.captures_iter(source) {
        let full = cap.get(0).expect("full match");
        let open_idx = full.end() - 1;
        let Some(close_idx) = find_matching_delimiter(source, open_idx, '(', ')') else {
            continue;
        };
        let object = cap
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        out.push((
            object,
            source[open_idx + 1..close_idx].to_string(),
            line_of_index(source, full.start()),
        ));
    }
    out
}

fn extract_router_mounts(source: &str, rel_path: &str, result: &mut IntegrationResult) {
    for (_object, args, line) in scan_attr_calls(source, "include_router") {
        let Some(router_name) = first_positional_arg(&args) else {
            continue;
        };
        let prefix = keyword_value(&args, "prefix")
            .map(|v| {
                if v.starts_with('"') || v.starts_with('\'') {
                    unquote_python(&v)
                } else {
                    v
                }
            })
            .unwrap_or_default();
        let tags = keyword_value(&args, "tags")
            .map(|v| {
                if v.starts_with('"') || v.starts_with('\'') {
                    unquote_python(&v)
                } else {
                    v
                }
            })
            .unwrap_or_default();
        result.edges.push(RawEdge::metadata_only(
            "fastapi_router_mounts",
            Some(json!({
                "router": router_name,
                "prefix": prefix,
                "tags": tags,
                "filePath": rel_path,
                "line": line,
            })),
        ));
    }
}

fn extract_depends(params: &str, handler: &str, rel_path: &str, result: &mut IntegrationResult) {
    for segment in split_top_level_args(params) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let Some(eq) = top_level_assignment(segment) else {
            continue;
        };
        let default = segment[eq + 1..].trim();
        if !default.starts_with("Depends") {
            continue;
        }
        let Some(open) = default.find('(') else {
            continue;
        };
        if default[..open].trim() != "Depends" {
            continue;
        }
        let Some(close) = find_matching_delimiter(default, open, '(', ')') else {
            continue;
        };
        let call_args = &default[open + 1..close];
        let Some(dependency) = first_positional_arg(call_args) else {
            continue;
        };
        result.edges.push(RawEdge::metadata_only(
            "fastapi_depends",
            Some(json!({
                "handler": handler,
                "dependency": dependency,
                "filePath": rel_path,
            })),
        ));
    }
}

fn extract_request_models(
    params: &str,
    handler: &str,
    rel_path: &str,
    result: &mut IntegrationResult,
) {
    for segment in split_top_level_args(params) {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let before_eq = match top_level_assignment(segment) {
            Some(eq) => &segment[..eq],
            None => segment,
        };
        // Find a top-level `:` annotation.
        let Some(colon) = find_top_level_colon(before_eq) else {
            continue;
        };
        let annotation = before_eq[colon + 1..].trim();
        if annotation.is_empty()
            || BUILTIN_TYPES.contains(&annotation)
            || annotation
                .chars()
                .next()
                .map(|c| c.is_lowercase())
                .unwrap_or(true)
            || annotation.contains('[')
        {
            continue;
        }
        result.edges.push(RawEdge::metadata_only(
            "fastapi_request_model",
            Some(json!({
                "handler": handler,
                "requestModel": annotation,
                "filePath": rel_path,
            })),
        ));
    }
}

fn find_top_level_colon(segment: &str) -> Option<usize> {
    let bytes = segment.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for (i, &byte) in bytes.iter().enumerate() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == q {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b':' if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

fn join_route_path(prefix: &str, path: &str) -> String {
    let joined = collapse_slashes_keep_leading(&format!("{prefix}{path}"));
    if joined.is_empty() {
        "/".to_string()
    } else {
        joined
    }
}

/// Extract include_router calls with explicit `prefix` from a Python source.
pub fn extract_fastapi_mounts(rel_path: &str, source: &str) -> Vec<FastApiMount> {
    let mut mounts = Vec::new();
    for (_object, args, line) in scan_attr_calls(source, "include_router") {
        // Only compose quoted literal prefixes; keeping raw expressions such as
        // `settings.api_prefix` would corrupt persisted route URIs.
        let Some(prefix_raw) = keyword_value(&args, "prefix") else {
            continue;
        };
        let Some(prefix) = python_string_literal_value(&prefix_raw) else {
            continue;
        };
        if prefix.is_empty() {
            continue;
        }
        let Some(router_expr) = first_positional_arg(&args) else {
            continue;
        };
        let local = router_expr.split('.').next().unwrap_or("");
        if local.is_empty() {
            continue;
        }
        mounts.push(FastApiMount {
            mount_file: rel_path.to_string(),
            router_expr,
            prefix,
            line,
        });
    }
    mounts
}

type ImportBindings = HashMap<String, (String, Option<String>)>;

fn parse_import_bindings(source: &str) -> ImportBindings {
    let mut bindings: ImportBindings = HashMap::new();
    let from_re = static_regex(r"(?s)\bfrom\s+([.\w]+)\s+import\s+(\(.*?\)|[^\n]+)")
        .expect("from import regex");
    let as_re = static_regex(r"^(\w+)\s+as\s+(\w+)$").unwrap();
    for cap in from_re.captures_iter(source) {
        let module = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let mut names = cap
            .get(2)
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        if names.starts_with('(') && names.ends_with(')') {
            names = names[1..names.len() - 1].to_string();
        }
        for raw in names.split(',') {
            let piece = raw.trim();
            if piece.is_empty() || piece == "*" {
                continue;
            }
            if let Some(cap) = as_re.captures(piece) {
                let original = cap
                    .get(1)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
                let alias = cap
                    .get(2)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
                bindings.insert(alias, (module.clone(), Some(original)));
            } else {
                let nm = piece.split_whitespace().next().unwrap_or("");
                if !nm.is_empty() && nm.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    bindings.insert(nm.to_string(), (module.clone(), Some(nm.to_string())));
                }
            }
        }
    }
    let import_re =
        static_regex(r"(?m)^[ \t]*import\s+([.\w]+)(?:\s+as\s+(\w+))?").expect("import regex");
    for cap in import_re.captures_iter(source) {
        let module = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let alias = cap.get(2).map(|m| m.as_str().to_string());
        let local = alias.unwrap_or_else(|| module.split('.').next().unwrap_or("").to_string());
        bindings.entry(local).or_insert((module, None));
    }
    bindings
}

/// Resolve Python module specifier to an indexed file path.
fn resolve_module_to_file(
    mount_file: &str,
    module: &str,
    file_paths: &HashMap<String, i64>,
) -> Option<String> {
    let mount_dir = mount_file
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");
    let mut base_parts: Vec<String> = if mount_dir.is_empty() {
        Vec::new()
    } else {
        mount_dir.split('/').map(|s| s.to_string()).collect()
    };
    let module = module.trim();
    let is_relative = module.starts_with('.');
    if is_relative {
        let dots = module.chars().take_while(|c| *c == '.').count();
        for _ in 1..dots {
            base_parts.pop();
        }
        let rest = &module[dots..];
        if !rest.is_empty() {
            base_parts.extend(rest.split('.').map(|s| s.to_string()));
        }
    } else {
        base_parts = module.split('.').map(|s| s.to_string()).collect();
    }
    if !base_parts.is_empty() {
        let joined = base_parts.join("/");
        let mut candidates = vec![format!("{joined}.py"), format!("{joined}/__init__.py")];
        if !is_relative {
            // src-layout projects put packages under `src/` while importing
            // them as top-level modules.
            candidates.push(format!("src/{joined}.py"));
            candidates.push(format!("src/{joined}/__init__.py"));
        }
        if let Some(found) = candidates
            .into_iter()
            .find(|candidate| file_paths.contains_key(candidate))
        {
            return Some(found);
        }
    }
    if !is_relative && !module.is_empty() {
        // Conservative unique path-suffix fallback (covers nested `backend/src`
        // layouts without guessing between ambiguous modules).
        let suffix = module.replace('.', "/");
        let flat = format!("{suffix}.py");
        let init = format!("{suffix}/__init__.py");
        let flat_suffix = format!("/{flat}");
        let init_suffix = format!("/{init}");
        let mut matches: Vec<&String> = file_paths
            .keys()
            .filter(|path| {
                *path == &flat
                    || *path == &init
                    || path.ends_with(&flat_suffix)
                    || path.ends_with(&init_suffix)
            })
            .collect();
        matches.sort();
        matches.dedup();
        if matches.len() == 1 {
            return Some(matches[0].clone());
        }
    }
    None
}

/// Resolve cross-file include_router mounts to (target file, router var, prefix).
pub fn resolve_mount_targets(files: &[SourceFile]) -> Vec<MountTarget> {
    let python_files: Vec<&SourceFile> = files.iter().filter(|f| f.language == "python").collect();
    let file_ids: HashMap<String, i64> = python_files
        .iter()
        .map(|f| (f.path.clone(), f.file_id))
        .collect();

    // Router metadata per file, parsed from extraction results on demand.
    let mut routers_by_file: HashMap<String, Vec<(String, String)>> = HashMap::new(); // path -> [(router var, baseUri)]
    for file in &python_files {
        let Some(source) = file.read_source() else {
            continue;
        };
        let result = extract_fastapi_file(&file.path, &source);
        for route in result.routes {
            if let Some(meta) = &route.metadata {
                let router = meta.get("router").and_then(|v| v.as_str()).unwrap_or("");
                let base_uri = meta
                    .get("baseUri")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&route.uri);
                if router.is_empty() || router == "app" {
                    continue;
                }
                routers_by_file
                    .entry(file.path.clone())
                    .or_default()
                    .push((router.to_string(), base_uri.to_string()));
            }
        }
    }

    let mut out = Vec::new();
    for file in &python_files {
        let Some(source) = file.read_source() else {
            continue;
        };
        let mounts = extract_fastapi_mounts(&file.path, &source);
        if mounts.is_empty() {
            continue;
        }
        let bindings = parse_import_bindings(&source);
        for mount in mounts {
            let parts: Vec<&str> = mount.router_expr.split('.').collect();
            let local = parts.first().copied().unwrap_or("");
            let Some((module, original)) = bindings.get(local) else {
                continue;
            };
            let Some(target_path) = resolve_module_to_file(&file.path, module, &file_ids) else {
                continue;
            };
            let Some(routes) = routers_by_file.get(&target_path) else {
                continue;
            };
            let mut distinct: Vec<String> = routes.iter().map(|(r, _)| r.clone()).collect();
            distinct.sort();
            distinct.dedup();
            if distinct.is_empty() {
                continue;
            }
            let target_router = if parts.len() > 1 {
                if distinct.iter().any(|r| r == parts[1]) {
                    Some(parts[1].to_string())
                } else if distinct.len() == 1 {
                    Some(distinct[0].clone())
                } else {
                    None
                }
            } else if let Some(original) = original {
                if distinct.iter().any(|r| r == original) {
                    Some(original.clone())
                } else if distinct.len() == 1 {
                    Some(distinct[0].clone())
                } else {
                    None
                }
            } else if distinct.len() == 1 {
                Some(distinct[0].clone())
            } else {
                None
            };
            if let Some(router_var) = target_router {
                out.push(MountTarget {
                    target_file: target_path,
                    router_var,
                    prefix: mount.prefix,
                });
            }
        }
    }
    out
}

/// Pass-2 anchored `fastapi_depends` edges across all Python files.
pub fn resolve_fastapi_depends(files: &[SourceFile], symbols: &SymbolIndex) -> Vec<ResolvedEdge> {
    let python_files: Vec<&SourceFile> = files.iter().filter(|f| f.language == "python").collect();
    if python_files.is_empty() {
        return Vec::new();
    }
    let by_name = symbols.top_level_functions_and_classes();
    let depends_re = static_regex(r"\bDepends\(\s*([A-Za-z_]\w*)\s*\)").expect("Depends regex");
    let mut edges = Vec::new();

    for file in python_files {
        let Some(source) = file.read_source() else {
            continue;
        };
        if !source.contains("Depends") && !source.contains("depends") {
            continue;
        }
        let file_symbols = symbols.symbols_by_file(file.file_id);
        for cap in depends_re.captures_iter(&source) {
            let dep_name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
            let line = line_of_index(&source, cap.get(0).map(|m| m.start()).unwrap_or(0));
            let Some(handler) = find_enclosing_symbol(&file_symbols, line) else {
                continue;
            };
            let Some(candidates) = by_name.get(dep_name) else {
                continue;
            };
            if candidates.is_empty() {
                continue;
            }
            let same_file = candidates
                .iter()
                .copied()
                .find(|cand| file_symbols.iter().any(|s| s.id == cand.id));
            let target = match same_file {
                Some(t) => t,
                None if candidates.len() == 1 => candidates[0],
                None => continue,
            };
            if target.id == handler.id {
                continue;
            }
            edges.push(ResolvedEdge::between_symbols(
                "fastapi_depends",
                &handler.symbol_id,
                &target.symbol_id,
                Some(json!({
                    "dependency": dep_name,
                    "handler": handler.name,
                    "file": file.path,
                    "line": line,
                })),
            ));
        }
    }
    edges
}

fn find_enclosing_symbol<'a>(
    symbols: &[&'a super::resolve::SymbolRecord],
    line: i64,
) -> Option<&'a super::resolve::SymbolRecord> {
    let mut best: Option<(&super::resolve::SymbolRecord, i64)> = None;
    for sym in symbols {
        let (Some(start), Some(end)) = (sym.line_start, sym.line_end) else {
            continue;
        };
        if line < start || line > end {
            continue;
        }
        let size = end - start;
        if best.map(|(_, best_size)| size < best_size).unwrap_or(true) {
            best = Some((sym, size));
        }
    }
    best.map(|(sym, _)| sym)
}

/// Apply cross-file mount rewrites to a route URI (exposed for persistence).
pub fn join_mount_prefix(prefix: &str, base_uri: &str) -> String {
    join_route_path(prefix, base_uri)
}
