// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `get_dead_code` — port of `src/tools/analysis/introspect.ts` (`getDeadExports`)
//! and `src/tools/refactoring/dead-code.ts` (`getDeadCodeV2` multi-signal,
//! `getDeadCodeReachability`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use rusqlite::OptionalExtension;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::tools::{Tool, ToolContext};

use super::helpers::*;
use super::project_info::build_project_info;
use super::schemas;

#[derive(Debug, Clone)]
struct ExportedSymbol {
    id: i64,
    symbol_id: String,
    name: String,
    kind: String,
    file_path: String,
    line_start: Option<i64>,
    line_end: Option<i64>,
    metadata: Option<String>,
}

fn query_exported_symbols(
    store: &Store,
    file_pattern: Option<&str>,
) -> Result<Vec<ExportedSymbol>> {
    let conn = store.connection();
    let to_like = |p: &str| p.replace('*', "%").replace('?', "_");
    let sql = match file_pattern {
        Some(_) => "SELECT s.id, s.symbol_id, s.name, s.kind, f.path, s.line_start, s.line_end, s.metadata \
                    FROM symbols s JOIN files f ON s.file_id = f.id \
                    WHERE json_extract(s.metadata, '$.exported') = 1 AND f.path LIKE ?1 ORDER BY s.id",
        None => "SELECT s.id, s.symbol_id, s.name, s.kind, f.path, s.line_start, s.line_end, s.metadata \
                 FROM symbols s JOIN files f ON s.file_id = f.id \
                 WHERE json_extract(s.metadata, '$.exported') = 1 ORDER BY s.id",
    };
    let mut stmt = conn.prepare(sql).map_err(TraceError::db)?;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<ExportedSymbol> {
        Ok(ExportedSymbol {
            id: row.get(0)?,
            symbol_id: row.get(1)?,
            name: row.get(2)?,
            kind: row.get(3)?,
            file_path: row.get(4)?,
            line_start: row.get(5)?,
            line_end: row.get(6)?,
            metadata: row.get(7)?,
        })
    };
    let rows: Vec<ExportedSymbol> = match file_pattern {
        Some(pattern) => {
            let mapped = stmt
                .query_map([to_like(pattern)], map_row)
                .map_err(TraceError::db)?;
            mapped.filter_map(|r| r.ok()).collect()
        }
        None => {
            let mapped = stmt.query_map([], map_row).map_err(TraceError::db)?;
            mapped.filter_map(|r| r.ok()).collect()
        }
    };
    Ok(rows)
}

fn test_fixture_path(path: &str) -> bool {
    Regex::new(r"(?:^|/)(?:tests?|__tests__|spec)/fixtures?/")
        .unwrap()
        .is_match(path)
}

fn test_file_path(path: &str) -> bool {
    Regex::new(r"(?:^|/)(?:tests?|__tests__|spec)/|\.(?:test|spec)\.[jt]sx?$")
        .unwrap()
        .is_match(path)
}

// ── intra-file content reader ──────────────────────────────────────────────

struct IntraFileReader<'a> {
    root: &'a Path,
    cache: HashMap<String, Option<String>>,
}

impl<'a> IntraFileReader<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            cache: HashMap::new(),
        }
    }

    fn read(&mut self, rel: &str) -> Option<&str> {
        if !self.cache.contains_key(rel) {
            let content = self.load(rel);
            self.cache.insert(rel.to_string(), content);
        }
        self.cache.get(rel).and_then(|v| v.as_deref())
    }

    fn load(&self, rel: &str) -> Option<String> {
        let root = trace_core::normalize_abs(self.root);
        let candidate = if Path::new(rel).is_absolute() {
            trace_core::normalize_abs(Path::new(rel))
        } else {
            trace_core::normalize_abs(&root.join(rel))
        };
        if candidate != root && !candidate.starts_with(&root) {
            return None;
        }
        let meta = fs::metadata(&candidate).ok()?;
        if meta.len() > 2 * 1024 * 1024 {
            return None;
        }
        fs::read_to_string(candidate).ok()
    }
}

// ── framework entry-point helpers ──────────────────────────────────────────

const FRAMEWORK_ENTRY_POINT_DECORATORS: &[&str] = &[
    "Controller",
    "RestController",
    "Service",
    "Repository",
    "Component",
    "Configuration",
    "Bean",
    "Endpoint",
    "Injectable",
    "Module",
    "Catch",
    "WebSocketGateway",
    "Get",
    "Post",
    "Put",
    "Delete",
    "Patch",
    "GetMapping",
    "PostMapping",
    "PutMapping",
    "DeleteMapping",
    "PatchMapping",
    "RequestMapping",
    "KafkaListener",
    "EventListener",
    "Scheduled",
    "Route",
    "Middleware",
    "api_view",
    "login_required",
    "csrf_exempt",
    "router",
    "app_route",
    "Listener",
];

const FRAMEWORK_ENTRY_POINT_ROLES: &[&str] = &[
    "controller",
    "service",
    "repository",
    "component",
    "configuration",
    "route",
    "handler",
    "middleware",
    "guard",
    "pipe",
    "interceptor",
    "gateway",
    "listener",
    "consumer",
    "producer",
    "job",
    "task",
    "view",
    "page",
    "layout",
];

fn is_framework_entry_point(metadata: Option<&str>) -> bool {
    let Some(raw) = metadata else {
        return false;
    };
    let Ok(meta) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    if let Some(role) = meta.get("frameworkRole").and_then(Value::as_str) {
        if FRAMEWORK_ENTRY_POINT_ROLES.contains(&role.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    for key in ["decorators", "annotations", "attributes"] {
        let Some(items) = meta.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let Some(text) = item.as_str() else { continue };
            let bare = text
                .trim_start_matches('@')
                .split('(')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if FRAMEWORK_ENTRY_POINT_DECORATORS
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&bare))
            {
                return true;
            }
        }
    }
    false
}

// ── import / graph helpers ─────────────────────────────────────────────────

fn imported_names(store: &Store) -> Result<HashSet<String>> {
    let conn = store.connection();
    let mut names: HashSet<String> = HashSet::new();
    let mut stmt = conn
        .prepare(
            "SELECT e.metadata FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
             WHERE et.name IN ('imports', 'esm_imports', 'py_imports')",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, Option<String>>(0))
        .map_err(TraceError::db)?;
    for row in rows.flatten() {
        let Some(raw) = row else { continue };
        let Ok(meta) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(specifiers) = meta.get("specifiers").and_then(Value::as_array) {
            for spec in specifiers {
                if let Some(text) = spec.as_str() {
                    let clean = text.strip_prefix("* as ").unwrap_or(text);
                    names.insert(clean.to_string());
                }
            }
        }
    }
    Ok(names)
}

fn referenced_node_ids(store: &Store) -> Result<HashSet<i64>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT e.target_node_id FROM edges e JOIN edge_types et ON e.edge_type_id = et.id \
             WHERE et.name IN ('calls', 'references')",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, i64>(0))
        .map_err(TraceError::db)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn symbol_node_ids(store: &Store) -> Result<HashMap<i64, i64>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare("SELECT ref_id, id FROM nodes WHERE node_type = 'symbol'")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(TraceError::db)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn file_node_ids(store: &Store) -> Result<HashMap<i64, i64>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare("SELECT ref_id, id FROM nodes WHERE node_type = 'file'")
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(TraceError::db)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn is_barrel_path(path: &str) -> bool {
    let base = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    Regex::new(r"^(?:index\.[jt]sx?|mod\.rs|__init__\.py|main\.[jt]sx?)$")
        .unwrap()
        .is_match(&base)
}

fn barrel_exported_names(store: &Store) -> Result<HashSet<String>> {
    let conn = store.connection();
    let files = store.list_files()?;
    let barrel_ids: Vec<i64> = files
        .iter()
        .filter(|f| is_barrel_path(&f.path))
        .map(|f| f.id)
        .collect();
    let mut names: HashSet<String> = HashSet::new();
    if barrel_ids.is_empty() {
        return Ok(names);
    }
    let file_nodes = file_node_ids(store)?;
    let barrel_nodes: HashSet<i64> = barrel_ids
        .iter()
        .filter_map(|id| file_nodes.get(id).copied())
        .collect();
    if barrel_nodes.is_empty() {
        return Ok(names);
    }
    let mut stmt = conn
        .prepare(
            "SELECT e.source_node_id, e.metadata FROM edges e \
             JOIN edge_types et ON e.edge_type_id = et.id \
             WHERE et.name IN ('esm_imports', 'imports', 'py_imports', 'py_reexports')",
        )
        .map_err(TraceError::db)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(TraceError::db)?;
    for row in rows.flatten() {
        let (source_node_id, metadata) = row;
        if !barrel_nodes.contains(&source_node_id) {
            continue;
        }
        let Some(raw) = metadata else { continue };
        let Ok(meta) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if let Some(specifiers) = meta.get("specifiers").and_then(Value::as_array) {
            for spec in specifiers {
                if let Some(text) = spec.as_str() {
                    let clean = text.strip_prefix("* as ").unwrap_or(text);
                    names.insert(clean.to_string());
                }
            }
        }
    }
    Ok(names)
}

// ── package.json entry helpers ─────────────────────────────────────────────

fn normalize_pkg_rel(rel: &str) -> String {
    let normalized = rel.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for seg in normalized.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

pub(super) fn collect_exports_targets(node: &Value) -> Vec<String> {
    let mut out = Vec::new();
    fn visit(node: &Value, out: &mut Vec<String>) {
        match node {
            Value::String(s) => {
                if s.starts_with("./") || s.starts_with('/') {
                    out.push(s.clone());
                }
            }
            Value::Array(items) => {
                for item in items {
                    visit(item, out);
                }
            }
            Value::Object(map) => {
                let is_subpath = map.keys().any(|k| k == "." || k.starts_with("./"));
                for (k, v) in map {
                    if is_subpath && k.contains('*') {
                        continue;
                    }
                    visit(v, out);
                }
            }
            _ => {}
        }
    }
    visit(node, &mut out);
    out
}

fn read_package_json(root: &Path) -> Option<Value> {
    let raw = fs::read_to_string(root.join("package.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

fn package_entry_files(root: &Path) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(pkg) = read_package_json(root) else {
        return out;
    };
    let mut add = |rel: &str| {
        if rel.contains('*') {
            return;
        }
        out.insert(normalize_pkg_rel(rel));
    };
    if let Some(s) = pkg.get("main").and_then(Value::as_str) {
        add(s);
    }
    if let Some(s) = pkg.get("module").and_then(Value::as_str) {
        add(s);
    }
    match pkg.get("bin") {
        Some(Value::String(s)) => add(s),
        Some(Value::Object(map)) => {
            for v in map.values() {
                if let Some(s) = v.as_str() {
                    add(s);
                }
            }
        }
        _ => {}
    }
    if let Some(exports) = pkg.get("exports") {
        for target in collect_exports_targets(exports) {
            add(&target);
        }
    }
    out
}

struct EntryPattern {
    re: Regex,
    reason: &'static str,
    multiplier: f64,
}

fn entry_patterns() -> Vec<EntryPattern> {
    let raw: [(&str, &str, f64); 10] = [
        (
            r"(?i)(?:^|/)packages/[^/]*vscode[^/]*/src/extension\.[jt]sx?$",
            "vscode_extension_entry",
            0.3,
        ),
        (
            r"(?i)(?:^|/)src/extension\.[jt]sx?$",
            "vscode_extension_entry",
            0.3,
        ),
        (
            r"(?i)(?:^|/)(?:electron|main)/(?:main|index)\.[jt]sx?$",
            "electron_main",
            0.35,
        ),
        (
            r"(?i)(?:^|/)(?:renderer|app)/(?:App|Root|main|index)\.[jt]sx?$",
            "app_root",
            0.35,
        ),
        (
            r"(?i)(?:^|/)(?:lambdas?|functions|handlers)/[^/]+\.[jt]sx?$",
            "serverless_handler",
            0.35,
        ),
        (
            r"(?i)(?:^|/)(?:app|src)/api/.+\.[jt]sx?$",
            "nextjs_api_route",
            0.35,
        ),
        (r"(?i)(?:^|/)pages/.+\.[jt]sx?$", "nextjs_pages_route", 0.4),
        (
            r"(?i)(?:^|/)app/(?:[^/]+/)*(?:page|layout|loading|error|not-found|template|default|route|head|middleware)\.[jt]sx?$",
            "nextjs_app_router",
            0.35,
        ),
        (r"(?i)(?:^|/)routes/.+\.[jt]sx?$", "routes_directory", 0.4),
        (r"(?i)(?:^|/)(?:main|bootstrap)\.[jt]sx?$", "main_file", 0.4),
    ];
    let mut out: Vec<EntryPattern> = raw
        .iter()
        .map(|(pat, reason, mult)| EntryPattern {
            re: Regex::new(pat).unwrap(),
            reason,
            multiplier: *mult,
        })
        .collect();
    out.push(EntryPattern {
        re: Regex::new(r"App\.[jt]sx?$").unwrap(),
        reason: "react_app_root",
        multiplier: 0.4,
    });
    out.push(EntryPattern {
        re: Regex::new(r"(?i)\.figma\.[jt]sx?$").unwrap(),
        reason: "figma_code_connect",
        multiplier: 0.4,
    });
    out.push(EntryPattern {
        re: Regex::new(r"(?i)(?:^|/)bin/[^/]+\.[jt]sx?$").unwrap(),
        reason: "bin_script",
        multiplier: 0.4,
    });
    out
}

const ENTRY_POINT_NAMES_EXACT: &[&str] = &[
    "activate",
    "deactivate",
    "main",
    "init",
    "bootstrap",
    "handler",
    "loader",
    "action",
    "meta",
    "links",
    "headers",
    "shouldRevalidate",
    "ErrorBoundary",
    "HydrateFallback",
    "getServerSideProps",
    "getStaticProps",
    "getStaticPaths",
    "getInitialProps",
    "generateMetadata",
    "generateStaticParams",
    "revalidate",
    "dynamic",
    "Page",
    "Layout",
    "Loading",
    "Error",
    "NotFound",
    "Template",
    "Default",
    "setup",
    "onload",
    "appRouter",
    "load",
    "prerender",
    "ssr",
    "csr",
];

const ENTRY_POINT_DEFAULT_EXPORT_NAMES: &[&str] = &[
    "App",
    "Root",
    "Application",
    "default",
    "middleware",
    "config",
];

fn entry_point_downgrade(
    name: &str,
    file: &str,
    package_files: &HashSet<String>,
    metadata: Option<&str>,
    patterns: &[EntryPattern],
) -> (f64, Option<String>) {
    let norm_file = file.replace('\\', "/");
    for pkg_file in package_files {
        if norm_file == *pkg_file || norm_file.ends_with(&format!("/{pkg_file}")) {
            return (0.3, Some("package_json_entry".into()));
        }
    }
    for pattern in patterns {
        if pattern.re.is_match(&norm_file) {
            return (pattern.multiplier, Some(pattern.reason.into()));
        }
    }
    if ENTRY_POINT_NAMES_EXACT.contains(&name) {
        return (0.4, Some(format!("entry_point_name:{name}")));
    }
    if ENTRY_POINT_DEFAULT_EXPORT_NAMES.contains(&name) {
        let meta = parse_metadata(metadata);
        let is_default = meta.get("default").and_then(Value::as_bool) == Some(true)
            || meta.get("isDefaultExport").and_then(Value::as_bool) == Some(true);
        return (
            if is_default { 0.35 } else { 0.5 },
            Some(format!("entry_point_name:{name}")),
        );
    }
    (1.0, None)
}

fn unsupported_languages(store: &Store) -> Result<Vec<String>> {
    const EXPORT_SUPPORTED: &[&str] = &[
        "typescript",
        "javascript",
        "tsx",
        "jsx",
        "python",
        "go",
        "rust",
        "zig",
        "bash",
        "makefile",
        "assembly",
        "erlang",
    ];
    let files = store.list_files()?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for file in files {
        if let Some(lang) = file.language {
            if !EXPORT_SUPPORTED.contains(&lang.as_str()) && seen.insert(lang.clone()) {
                out.push(lang);
            }
        }
    }
    out.sort();
    Ok(out)
}

fn specifier_gap_languages(store: &Store, file_pattern: Option<&str>) -> Result<Vec<String>> {
    const TRACKED: &[&str] = &[
        "typescript",
        "javascript",
        "tsx",
        "jsx",
        "python",
        "java",
        "kotlin",
        "scala",
        "swift",
        "csharp",
    ];
    const DATA_ONLY: &[&str] = &[
        "json",
        "yaml",
        "toml",
        "xml",
        "html",
        "css",
        "markdown",
        "sql",
        "ini",
        "dockerfile",
        "makefile",
    ];
    let files = store.list_files()?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for file in files {
        if let Some(pattern) = file_pattern {
            if !file.path.contains(pattern) {
                continue;
            }
        }
        let Some(lang) = file.language else { continue };
        let lang = lang.to_ascii_lowercase();
        if TRACKED.contains(&lang.as_str()) || DATA_ONLY.contains(&lang.as_str()) {
            continue;
        }
        if seen.insert(lang.clone()) {
            out.push(lang);
        }
    }
    out.sort();
    Ok(out)
}

// ── get_dead_code tool ─────────────────────────────────────────────────────

/// `project://dead-code` payload: multi-signal analysis with the resource's
/// fixed options (`threshold: 0.5`, `limit: 50`, no file pattern). Mirrors
/// TS `getDeadCodeV2(store, { threshold: 0.5, limit: 50, projectRoot })`,
/// including its `j()` null stripping and absence of the tool-only
/// `truncated`/`hint`/`evidence` fields.
pub fn resource_dead_code(store: &Store, root: &Path) -> Result<Value> {
    use crate::tools::navigation::common::strip_nulls;

    let mut value = multi_signal_dead_code(store, root, None, 0.5, 50, &[])?;
    if let Value::Object(ref mut map) = value {
        map.remove("truncated");
        map.remove("hint");
        map.remove("evidence");
    }
    Ok(strip_nulls(value))
}

/// `project://untested` `exports` sub-payload: `getDeadExports(store)` with no
/// `projectRoot` (no intra-file source read) and no limit, excluding the
/// tool-only `evidence` field and nulls so the resource shape matches the TS
/// `j(getDeadExports(store))` return.
pub fn resource_dead_exports(store: &Store) -> Result<Value> {
    use crate::tools::navigation::common::strip_nulls;

    let mut value = dead_exports(store, None, None, i64::MAX)?;
    if let Value::Object(ref mut map) = value {
        map.remove("evidence");
    }
    Ok(strip_nulls(value))
}

pub struct GetDeadCodeTool;

fn dead_exports(
    store: &Store,
    root: Option<&Path>,
    file_pattern: Option<&str>,
    limit: i64,
) -> Result<Value> {
    let exported: Vec<ExportedSymbol> = query_exported_symbols(store, file_pattern)?
        .into_iter()
        .filter(|s| !test_fixture_path(&s.file_path) && !test_file_path(&s.file_path))
        .collect();
    let imported = imported_names(store)?;
    let mut reader = root.map(IntraFileReader::new);
    let mut dead: Vec<Value> = Vec::new();

    for sym in &exported {
        if sym.kind == "method" {
            continue;
        }
        let meta = parse_metadata(sym.metadata.as_deref());
        if meta.get("is_entry_point").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if !imported.contains(&sym.name) {
            let mut signals = vec!["not_imported"];
            let mut recommendation = "delete_symbol";
            if let Some(content) = reader.as_mut().and_then(|r| r.read(&sym.file_path)) {
                if is_used_intra_file(content, &sym.name, sym.line_start, sym.line_end) {
                    signals.push("intra_file_usage");
                    recommendation = "remove_export_keyword";
                }
            }
            dead.push(json!({
                "symbol_id": sym.symbol_id,
                "name": sym.name,
                "kind": sym.kind,
                "file": sym.file_path,
                "line": sym.line_start,
                "signals": signals,
                "recommendation": recommendation,
            }));
        }
    }

    let total_exports = exported.iter().filter(|s| s.kind != "method").count();
    let total_dead = dead.len();
    let sliced: Vec<Value> = dead.into_iter().take(limit.max(0) as usize).collect();
    let truncated = sliced.len() < total_dead;
    let unsupported = unsupported_languages(store)?;

    let mut out = Map::new();
    out.insert(
        "file_pattern".into(),
        match file_pattern {
            Some(p) => json!(p),
            None => Value::Null,
        },
    );
    out.insert("dead_exports".into(), json!(sliced));
    out.insert("total_exports".into(), json!(total_exports));
    out.insert("total_dead".into(), json!(total_dead));
    if truncated {
        out.insert("truncated".into(), json!(true));
    }
    if total_dead == 0 {
        out.insert(
            "evidence".into(),
            negative_evidence(
                store,
                "not_found",
                "No dead exports detected — every exported symbol is imported, an entry point, or used intra-file.",
            ),
        );
    }
    if !unsupported.is_empty() {
        out.insert("unsupported_languages".into(), json!(unsupported));
    }
    Ok(Value::Object(out))
}

fn multi_signal_dead_code(
    store: &Store,
    root: &Path,
    file_pattern: Option<&str>,
    threshold: f64,
    limit: i64,
    detected_frameworks: &[String],
) -> Result<Value> {
    let mut framework_skipped = 0usize;
    let exported: Vec<ExportedSymbol> = query_exported_symbols(store, file_pattern)?
        .into_iter()
        .filter(|s| s.kind != "method")
        .filter(|s| !test_fixture_path(&s.file_path) && !test_file_path(&s.file_path))
        .filter(|s| {
            if is_framework_entry_point(s.metadata.as_deref()) {
                framework_skipped += 1;
                false
            } else {
                true
            }
        })
        .collect();

    let imported = imported_names(store)?;
    let referenced = referenced_node_ids(store)?;
    let barrel = barrel_exported_names(store)?;
    let node_map = symbol_node_ids(store)?;
    let package_files = package_entry_files(root);
    let patterns = entry_patterns();
    let mut reader = IntraFileReader::new(root);

    let mut dead: Vec<Value> = Vec::new();
    let mut entry_point_downgraded = 0usize;
    let mut intra_file_rescued = 0usize;

    for sym in &exported {
        let not_imported = !imported.contains(&sym.name);
        let sym_node_id = node_map.get(&sym.id).copied();
        let not_referenced = sym_node_id
            .map(|node| !referenced.contains(&node))
            .unwrap_or(true);
        if !not_referenced {
            continue;
        }
        let not_in_barrel = !barrel.contains(&sym.name);
        let not_intra_file_used = true;
        let mut intra_file_evaluated = false;
        if let Some(content) = reader.read(&sym.file_path) {
            intra_file_evaluated = true;
            if is_used_intra_file(content, &sym.name, sym.line_start, sym.line_end) {
                intra_file_rescued += 1;
                continue;
            }
        }
        let total_signals = if intra_file_evaluated { 4 } else { 3 };
        let signal_count = (if not_imported { 1 } else { 0 })
            + (if not_referenced { 1 } else { 0 })
            + (if not_in_barrel { 1 } else { 0 })
            + (if intra_file_evaluated && not_intra_file_used {
                1
            } else {
                0
            });
        let raw_confidence = signal_count as f64 / total_signals as f64;
        let (multiplier, reason) = entry_point_downgrade(
            &sym.name,
            &sym.file_path,
            &package_files,
            sym.metadata.as_deref(),
            &patterns,
        );
        if multiplier < 1.0 {
            entry_point_downgraded += 1;
        }
        let confidence = round2_pct(raw_confidence * multiplier);
        if confidence >= threshold {
            dead.push(json!({
                "symbol_id": sym.symbol_id,
                "name": sym.name,
                "kind": sym.kind,
                "file": sym.file_path,
                "line": sym.line_start,
                "confidence": confidence,
                "confidence_level": classify_confidence(signal_count as i64, total_signals as i64),
                "signals": {
                    "import_graph": not_imported,
                    "call_graph": not_referenced,
                    "barrel_exports": not_in_barrel,
                    "intra_file_usage": not_intra_file_used,
                    "entry_point_multiplier": multiplier,
                    "entry_point_reason": reason,
                },
            }));
        }
    }

    dead.sort_by(|a, b| {
        let ca = a["confidence"].as_f64().unwrap_or(0.0);
        let cb = b["confidence"].as_f64().unwrap_or(0.0);
        cb.partial_cmp(&ca)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a["name"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["name"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["file"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["file"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["symbol_id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["symbol_id"].as_str().unwrap_or(""))
            })
    });

    let mut warnings: Vec<String> = Vec::new();
    let decorator_driven = [
        "nestjs", "laravel", "django", "rails", "spring", "fastapi", "flask", "nextjs", "nuxt",
        "drf", "blade", "inertia", "n8n",
    ];
    let flagged: Vec<String> = detected_frameworks
        .iter()
        .filter(|f| decorator_driven.contains(&f.to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    if !flagged.is_empty() {
        warnings.push(format!(
            "Detected framework(s) [{}] use decorators, file-system routing, or convention-based entry points that this detector does not trace. Symbols reachable only via routes/handlers/controllers may be reported as dead. Verify low/medium-confidence results before removal.",
            flagged.join(", ")
        ));
    }
    if imported.is_empty() && !exported.is_empty() {
        warnings.push(
            "Zero import specifiers indexed across the project. The import_graph signal cannot distinguish live from dead — all results rely on call_graph and barrel_exports only. Treat results as low confidence regardless of score.".into(),
        );
    }
    let gap_languages = specifier_gap_languages(store, file_pattern)?;
    if !gap_languages.is_empty() {
        warnings.push(format!(
            "Language(s) [{}] do not emit import specifiers. The import_graph signal will always fire \"not imported\" for symbols in these files, raising confidence scores regardless of actual usage. Reachability mode (mode=\"reachability\") is more reliable for these languages.",
            gap_languages.join(", ")
        ));
    }
    if framework_skipped > 0 {
        warnings.push(format!(
            "Framework-aware filter skipped {framework_skipped} symbol(s) carrying entry-point decorators/annotations (Spring stereotypes, NestJS @Injectable/@Controller, Laravel/Django route handlers, etc.). These are invoked by the framework runtime, not via import — counting them as dead is a known false-positive pattern. See _methodology.limitations and FRAMEWORK_ENTRY_POINT_DECORATORS in src/tools/refactoring/dead-code.ts if a real entry point is being missed."
        ));
    }
    if entry_point_downgraded > 0 {
        warnings.push(format!(
            "Framework entry points (vscode activate, React App, Next.js route loaders, electron main, package.json bin/main targets, ...) had their confidence downgraded on {entry_point_downgraded} symbol(s) so they no longer surface at confidence 1.0. The dead-code detector cannot see convention-based discovery, so prefer the entries above 0.7 first; see signals.entry_point_reason on each row for the trigger."
        ));
    }
    if intra_file_rescued > 0 {
        warnings.push(format!(
            "Intra-file usage signal rescued {intra_file_rescued} symbol(s) that the edge graph missed (default args, closure captures, file-local helpers without a calls/references edge)."
        ));
    }

    let methodology = json!({
        "algorithm": "multi_signal_export_analysis",
        "signals": [
            "import_graph: symbol name absent from all import specifiers across the project",
            "call_graph: symbol node has no incoming calls/references edges",
            "barrel_exports: symbol name not re-exported from any barrel file (index.ts, __init__.py, mod.rs)",
            "intra_file_usage: symbol name not referenced elsewhere in its own file (word-boundary match outside the declaration range)",
            "entry_point_multiplier: post-hoc downgrade in [0.3, 1.0] for symbols matching a known framework entry-point file pattern or name (vscode activate, React App, Next.js route loader, package.json bin/main targets, ...)"
        ],
        "confidence_formula": "(signals_fired / signals_evaluated) * entry_point_multiplier — signals_evaluated = 4 when the symbol file is readable for intra_file_usage, else 3 (1=low, 2=medium, 3+=multi_signal)",
        "limitations": [
            "dynamic dispatch and reflection are not tracked",
            "framework-aware filter drops symbols carrying stereotype decorators (@Controller, @Service, @Injectable, etc.) — see _warnings for the count and FRAMEWORK_ENTRY_POINT_DECORATORS for the full list",
            "file-system routing (Next.js pages, Nuxt) is not traced, but matching files get a confidence multiplier <1.0 instead of being hard-skipped",
            "string-based references (e.g. dynamic imports with computed paths) are missed",
            "methods are excluded — only top-level exports are evaluated",
            "import_graph signal is blind for Go, Ruby, PHP, Rust, C, C++ and other languages that emit import edges without named specifiers — see _warnings for affected languages",
            "intra_file_usage signal only runs when projectRoot is provided and the file is under 2 MB; otherwise the symbol falls through to edge-only evidence"
        ]
    });

    let total_dead = dead.len();
    let sliced: Vec<Value> = dead.into_iter().take(limit.max(0) as usize).collect();
    let mut out = Map::new();
    out.insert(
        "file_pattern".into(),
        match file_pattern {
            Some(p) => json!(p),
            None => Value::Null,
        },
    );
    out.insert("dead_symbols".into(), json!(sliced));
    out.insert("total_exports".into(), json!(exported.len()));
    out.insert("total_dead".into(), json!(total_dead));
    out.insert("threshold".into(), json!(threshold));
    if total_dead > limit.max(0) as usize {
        out.insert("truncated".into(), json!(true));
    }
    if total_dead == 0 {
        out.insert(
            "hint".into(),
            json!(format!(
                "No symbols met threshold={threshold}. Lower `threshold` (e.g. 0.5) to surface lower-confidence candidates, or try mode=\"reachability\"."
            )),
        );
        out.insert(
            "evidence".into(),
            negative_evidence(
                store,
                "not_found",
                "No exported symbols crossed the dead-code confidence threshold — they are imported, referenced, used intra-file, or downgraded entry points.",
            ),
        );
    }
    out.insert("_methodology".into(), methodology);
    if !warnings.is_empty() {
        out.insert("_warnings".into(), json!(warnings));
    }
    Ok(Value::Object(out))
}

fn round2_pct(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

const REACHABILITY_EDGE_TYPES: &[&str] = &[
    "calls",
    "references",
    "esm_imports",
    "imports",
    "py_imports",
    "py_reexports",
    "renders",
    "dispatches",
];

const ENTRY_FRAMEWORK_ROLES: &[&str] = &[
    "controller",
    "route",
    "route_handler",
    "request_handler",
    "middleware",
    "page",
    "layout",
    "api_route",
    "job",
    "task",
    "event_handler",
    "listener",
    "cli_command",
    "mcp_tool",
    "next_middleware",
    "next_forbidden",
    "next_unauthorized",
    "next_global_error",
    "next_metadata",
    "next_instrumentation",
    "next_loading",
    "next_error",
    "next_template",
    "next_default",
    "next_server_action",
];

fn reachability_dead_code(
    store: &Store,
    root: &Path,
    file_pattern: Option<&str>,
    limit: i64,
    entry_points: Option<&[String]>,
    detected_frameworks: &[String],
) -> Result<Value> {
    let mut framework_skipped = 0usize;
    let exported: Vec<ExportedSymbol> = query_exported_symbols(store, file_pattern)?
        .into_iter()
        .filter(|s| s.kind != "method")
        .filter(|s| !test_fixture_path(&s.file_path) && !test_file_path(&s.file_path))
        .filter(|s| {
            if is_framework_entry_point(s.metadata.as_deref()) {
                framework_skipped += 1;
                false
            } else {
                true
            }
        })
        .collect();

    let conn = store.connection();
    let files = store.list_files()?;
    let file_nodes = file_node_ids(store)?;
    let sym_nodes = symbol_node_ids(store)?;
    let mut sources: Map<String, Value> = Map::new();
    let mut bump = |source: &str| {
        let entry = sources
            .entry(source.to_string())
            .or_insert_with(|| json!(0));
        if let Some(n) = entry.as_i64() {
            *entry = json!(n + 1);
        }
    };

    let mut matched_file_ids: HashSet<i64> = HashSet::new();
    let test_re =
        Regex::new(r"(?:^|/)(?:tests?|__tests__|spec)/|\.(?:test|spec)\.[jt]sx?$").unwrap();
    let main_re = Regex::new(r"(?:^|/)src/(?:cli|main|index)\.[jt]sx?$").unwrap();
    let bin_re = Regex::new(r"(?:^|/)bin/[^/]+\.[jt]sx?$").unwrap();
    let mut files_by_path: HashMap<String, i64> = HashMap::new();
    for file in &files {
        let norm = file.path.replace('\\', "/");
        files_by_path.insert(norm.clone(), file.id);
        if test_re.is_match(&norm) {
            matched_file_ids.insert(file.id);
            bump("test_file");
        } else if main_re.is_match(&norm) {
            matched_file_ids.insert(file.id);
            bump("main_file");
        } else if bin_re.is_match(&norm) {
            matched_file_ids.insert(file.id);
            bump("bin_file");
        }
    }

    // package.json entries
    if let Some(pkg) = read_package_json(root) {
        let mut add = |rel: &str, source: &str| {
            if rel.contains('*') {
                return;
            }
            let norm = normalize_pkg_rel(rel);
            let stripped = norm.trim_start_matches("./").trim_start_matches('/');
            if let Some(id) = files_by_path
                .get(&norm)
                .or_else(|| files_by_path.get(stripped))
            {
                if matched_file_ids.insert(*id) {
                    bump(source);
                }
            }
        };
        if let Some(s) = pkg.get("main").and_then(Value::as_str) {
            add(s, "package_main");
        }
        if let Some(s) = pkg.get("module").and_then(Value::as_str) {
            add(s, "package_module");
        }
        match pkg.get("bin") {
            Some(Value::String(s)) => add(s, "package_bin"),
            Some(Value::Object(map)) => {
                for v in map.values() {
                    if let Some(s) = v.as_str() {
                        add(s, "package_bin");
                    }
                }
            }
            _ => {}
        }
        if let Some(exports) = pkg.get("exports") {
            for target in collect_exports_targets(exports) {
                add(&target, "package_exports");
            }
        }
    }
    let mut unmatched_entry_points: Vec<String> = Vec::new();
    if let Some(manual) = entry_points {
        for ep in manual {
            let norm = ep.replace('\\', "/");
            let stripped = norm.trim_start_matches("./").trim_start_matches('/');
            if let Some(id) = files_by_path
                .get(&norm)
                .or_else(|| files_by_path.get(stripped))
            {
                if matched_file_ids.insert(*id) {
                    bump("manual");
                }
            } else {
                unmatched_entry_points.push(ep.clone());
            }
        }
    }

    let file_node_ids_set: HashSet<i64> = matched_file_ids
        .iter()
        .filter_map(|id| file_nodes.get(id).copied())
        .collect();
    let mut symbol_node_ids_set: HashSet<i64> = HashSet::new();

    // routes
    if let Ok(mut stmt) = conn
        .prepare("SELECT controller_symbol_id FROM routes WHERE controller_symbol_id IS NOT NULL")
    {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
            for controller_symbol_id in rows.flatten() {
                if let Some(sym) = store.get_symbol_by_symbol_id(&controller_symbol_id)? {
                    if let Some(node) = sym_nodes.get(&sym.id) {
                        symbol_node_ids_set.insert(*node);
                        bump("route");
                    }
                }
            }
        }
    }
    // framework roles on exported symbols
    for sym in &exported {
        let meta = parse_metadata(sym.metadata.as_deref());
        let role = meta
            .get("frameworkRole")
            .or_else(|| meta.get("role"))
            .and_then(Value::as_str)
            .map(|s| s.to_ascii_lowercase());
        if let Some(role) = role {
            if ENTRY_FRAMEWORK_ROLES.contains(&role.as_str()) {
                if let Some(node) = sym_nodes.get(&sym.id) {
                    symbol_node_ids_set.insert(*node);
                    bump(&format!("framework:{role}"));
                }
            }
        }
    }

    let total_entry_nodes = symbol_node_ids_set.len() + file_node_ids_set.len();
    let mut reached: HashSet<i64> = symbol_node_ids_set.clone();
    let mut worklist: Vec<i64> = symbol_node_ids_set.iter().copied().collect();

    let file_symbol_nodes = |file_id: i64| -> Vec<i64> {
        let mut out = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT n.id FROM nodes n JOIN symbols s ON n.node_type = 'symbol' AND n.ref_id = s.id WHERE s.file_id = ?1",
        ) {
            if let Ok(rows) = stmt.query_map([file_id], |row| row.get::<_, i64>(0)) {
                out.extend(rows.flatten());
            }
        }
        out
    };

    for file_node_id in file_node_ids_set.clone() {
        let file_ref: Option<i64> = conn
            .query_row(
                "SELECT ref_id FROM nodes WHERE id = ?1 AND node_type = 'file'",
                [file_node_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(file_id) = file_ref {
            for sym_node in file_symbol_nodes(file_id) {
                if reached.insert(sym_node) {
                    worklist.push(sym_node);
                }
            }
        }
        if reached.insert(file_node_id) {
            worklist.push(file_node_id);
        }
    }
    worklist.sort_unstable();

    let mut iterations = 0usize;
    while let Some(node_id) = worklist.pop() {
        iterations += 1;
        if iterations > 200_000 {
            break;
        }
        let mut stmt = match conn.prepare(
            "SELECT e.target_node_id, et.name FROM edges e \
             JOIN edge_types et ON e.edge_type_id = et.id WHERE e.source_node_id = ?1 \
             ORDER BY e.target_node_id, et.name",
        ) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let out: Vec<(i64, String)> = stmt
            .query_map([node_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map(|r| r.filter_map(|x| x.ok()).collect())
            .unwrap_or_default();
        for (target, edge_type) in out {
            if !REACHABILITY_EDGE_TYPES.contains(&edge_type.as_str()) {
                continue;
            }
            if !reached.insert(target) {
                continue;
            }
            worklist.push(target);
            if let Ok(Some((node_type, ref_id))) = conn
                .query_row(
                    "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
                    [target],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )
                .optional()
            {
                if node_type == "file" {
                    for sym_node in file_symbol_nodes(ref_id) {
                        if reached.insert(sym_node) {
                            worklist.push(sym_node);
                        }
                    }
                }
            }
        }
    }

    let mut dead: Vec<Value> = Vec::new();
    let mut reached_exported = 0usize;
    for sym in &exported {
        if let Some(node) = sym_nodes.get(&sym.id) {
            if reached.contains(node) {
                reached_exported += 1;
                continue;
            }
        }
        dead.push(json!({
            "symbol_id": sym.symbol_id,
            "name": sym.name,
            "kind": sym.kind,
            "file": sym.file_path,
            "line": sym.line_start,
            "reason": "unreachable_from_entry_points",
        }));
    }
    dead.sort_by(|a, b| {
        let fa = a["file"].as_str().unwrap_or("");
        let fb = b["file"].as_str().unwrap_or("");
        fa.cmp(fb)
            .then_with(|| {
                a["name"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["name"].as_str().unwrap_or(""))
            })
            .then_with(|| {
                a["symbol_id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["symbol_id"].as_str().unwrap_or(""))
            })
    });

    let mut warnings: Vec<String> = Vec::new();
    if total_entry_nodes == 0 {
        warnings.push(
            "No entry points were detected. Reachability analysis is meaningless without entry points — every exported symbol will be reported as dead. Pass `entryPoints` explicitly or ensure tests/main/bin/routes exist.".into(),
        );
    }
    if !unmatched_entry_points.is_empty() {
        let shown = unmatched_entry_points
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if unmatched_entry_points.len() > 5 {
            format!(" (+{} more)", unmatched_entry_points.len() - 5)
        } else {
            String::new()
        };
        warnings.push(format!(
            "{} entry_points value(s) did not match any indexed file: {shown}{suffix}. Use repo-relative paths as listed by get_project_map/search.",
            unmatched_entry_points.len()
        ));
    }
    if framework_skipped > 0 {
        warnings.push(format!(
            "Framework-aware filter skipped {framework_skipped} symbol(s) carrying entry-point decorators/annotations. See FRAMEWORK_ENTRY_POINT_DECORATORS in src/tools/refactoring/dead-code.ts for the full list."
        ));
    }
    let decorator_driven = [
        "nestjs", "laravel", "django", "rails", "spring", "fastapi", "flask", "nextjs", "nuxt",
        "drf", "blade", "inertia", "n8n",
    ];
    let flagged: Vec<String> = detected_frameworks
        .iter()
        .filter(|f| decorator_driven.contains(&f.to_ascii_lowercase().as_str()))
        .cloned()
        .collect();
    if !flagged.is_empty() {
        warnings.push(format!(
            "Detected framework(s) [{}] use decorator/convention-based entry points. Reachability mode auto-promotes routes and symbols with framework metadata.frameworkRole, but anything discovered purely by string lookup or runtime DI may still appear dead.",
            flagged.join(", ")
        ));
    }
    let gap = specifier_gap_languages(store, file_pattern)?;
    if !gap.is_empty() {
        warnings.push(format!(
            "Language(s) [{}] have limited call/import edge extraction. Symbols in these files may appear unreachable simply because the indexer did not trace their edges. Review dead symbols in these languages manually.",
            gap.join(", ")
        ));
    }

    let methodology = json!({
        "algorithm": "forward_reachability_bfs",
        "signals": [
            "BFS from entry points through calls/references/imports/renders/dispatches edges",
            format!("entry points: tests, package.json main/bin, src/{{cli,main,index}}, routes, symbols with frameworkRole metadata{}", if entry_points.is_some() { ", user-provided" } else { "" }),
            "reaching a file node propagates to all its symbol nodes"
        ],
        "confidence_formula": "binary: reached or unreached (no probabilistic score)",
        "limitations": [
            "dynamic dispatch and reflection are not tracked",
            "string-based references (dynamic imports, runtime require) are missed",
            "manual entry points must be provided for non-standard layouts",
            "methods are excluded — only top-level exports are evaluated",
            "edges only as good as the indexer — missing call edges yield false positives"
        ]
    });

    let total_dead = dead.len();
    let sliced: Vec<Value> = dead.into_iter().take(limit.max(0) as usize).collect();
    let mut out = Map::new();
    out.insert("mode".into(), json!("reachability"));
    out.insert(
        "file_pattern".into(),
        match file_pattern {
            Some(p) => json!(p),
            None => Value::Null,
        },
    );
    out.insert("dead_symbols".into(), json!(sliced));
    out.insert("total_exports".into(), json!(exported.len()));
    out.insert("total_dead".into(), json!(total_dead));
    out.insert(
        "entry_points".into(),
        json!({ "total": total_entry_nodes, "sources": sources }),
    );
    out.insert("reached_symbols".into(), json!(reached_exported));
    if total_dead > limit.max(0) as usize {
        out.insert("truncated".into(), json!(true));
    }
    if total_dead == 0 {
        out.insert(
            "evidence".into(),
            negative_evidence(
                store,
                "not_found",
                "No dead code detected — every exported symbol is reachable from an entry point.",
            ),
        );
    }
    out.insert("_methodology".into(), methodology);
    if !warnings.is_empty() {
        out.insert("_warnings".into(), json!(warnings));
    }
    Ok(Value::Object(out))
}

fn call_get_dead_code(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let file_pattern = optional_str(args, "file_pattern")?;
    if let Some(p) = &file_pattern {
        check_max_len(p, "file_pattern", 512)?;
    }
    let threshold = optional_f64(args, "threshold")?.unwrap_or(0.5);
    if !(0.0..=1.0).contains(&threshold) {
        return Err(TraceError::InvalidInput(
            "threshold must be between 0 and 1".into(),
        ));
    }
    let mode = optional_enum(
        args,
        "mode",
        &["multi-signal", "reachability", "exports_only"],
    )?
    .unwrap_or_else(|| "multi-signal".into());
    let limit =
        optional_i64(args, "limit")?.unwrap_or(if mode == "exports_only" { 100 } else { 25 });
    check_range(limit, "limit", 1, 500)?;
    let entry_points = optional_str_array(args, "entry_points")?;
    if let Some(list) = &entry_points {
        if list.len() > 200 {
            return Err(TraceError::InvalidInput(
                "entry_points must have at most 200 items".into(),
            ));
        }
        for ep in list {
            check_max_len(ep, "entry_points", 512)?;
        }
    }

    let mut result = match mode.as_str() {
        "exports_only" => dead_exports(
            &ctx.store,
            Some(&ctx.project_root),
            file_pattern.as_deref(),
            limit,
        ),
        "reachability" => {
            let info = build_project_info(&ctx.project_root);
            reachability_dead_code(
                &ctx.store,
                &ctx.project_root,
                file_pattern.as_deref(),
                limit,
                entry_points.as_deref(),
                &info.frameworks,
            )
        }
        _ => {
            let info = build_project_info(&ctx.project_root);
            multi_signal_dead_code(
                &ctx.store,
                &ctx.project_root,
                file_pattern.as_deref(),
                threshold,
                limit,
                &info.frameworks,
            )
        }
    }?;
    if entry_points.is_some() && mode != "reachability" {
        if let Value::Object(ref mut map) = result {
            let warning = "`entry_points` is only used in mode=\"reachability\"; it was ignored for this mode.".to_string();
            match map.get_mut("_warnings") {
                Some(Value::Array(arr)) => arr.push(json!(warning)),
                _ => {
                    map.insert("_warnings".into(), json!([warning]));
                }
            }
        }
    }
    Ok(result)
}

impl Tool for GetDeadCodeTool {
    fn name(&self) -> &'static str {
        "get_dead_code"
    }
    fn description(&self) -> &'static str {
        schemas::get_dead_code_description()
    }
    fn input_schema(&self) -> Value {
        schemas::get_dead_code_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::get_dead_code_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_get_dead_code(ctx, args)
    }
}

// keep `same_file` helper from warning as dead (no-op placeholder for future)
