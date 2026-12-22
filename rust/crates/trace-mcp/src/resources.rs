// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! MCP resources: 9 static `project://` resources plus the
//! `trace://state/{task_id}` template.
//!
//! Registration order, URIs, descriptions and MIME types mirror
//! `src/tools/register/session.ts` and `src/tools/register/state.ts`.
//! Payload builders use the slice's available tables (`files`, `symbols`,
//! `edges`, `nodes`, `routes`, `components`, `migrations`, `orm_models`,
//! `communities`, `community_members`); analyses that belong to later work
//! packages (dead-code scanning, communities, git churn) return the same
//! empty-but-valid shapes TS returns on a fresh index. See
//! `docs/rust-wp-g.md` for the documented gaps.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};
use trace_store::Store;

use crate::toon::format_js_number;

#[derive(Debug, Clone, Copy)]
pub struct ResourceDescriptor {
    pub name: &'static str,
    pub uri: &'static str,
    pub description: &'static str,
    pub mime_type: &'static str,
}

/// Static resources in registration order (`resources/list`).
pub const STATIC_RESOURCES: [ResourceDescriptor; 9] = [
    ResourceDescriptor {
        name: "project-map",
        uri: "project://map",
        description: "Project map (frameworks, stats, structure)",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-health",
        uri: "project://health",
        description: "Index health status",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-hotspots",
        uri: "project://hotspots",
        description: "Top complexity-and-churn risk hotspots (top 20)",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-god-nodes",
        uri: "project://god-nodes",
        description: "Top files by PageRank — most architecturally central code",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-communities",
        uri: "project://communities",
        description: "File-cluster communities (Leiden). Empty until detect_communities has been run.",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-insights",
        uri: "project://insights",
        description: "Aggregated narrative report: god files, bridges, hotspots, gaps. Markdown included.",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-dead-code",
        uri: "project://dead-code",
        description: "Symbols flagged dead by multi-signal detection (top 50, threshold 0.5)",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-untested",
        uri: "project://untested",
        description: "Public exports with no matching test file",
        mime_type: "application/json",
    },
    ResourceDescriptor {
        name: "project-surprises",
        uri: "project://surprises",
        description: "Cross-module file edges ranked by how unexpected they look (top 20). Empty until detect_communities has been run.",
        mime_type: "application/json",
    },
];

pub const AGENT_STATE_NAME: &str = "agent-state";
pub const AGENT_STATE_URI_TEMPLATE: &str = "trace://state/{task_id}";
pub const AGENT_STATE_DESCRIPTION: &str =
    "Structured execution state for an agent task (arXiv:2608.26263)";
pub const AGENT_STATE_MIME_TYPE: &str = "text/markdown";

/// `resources/list` result payload (9 static resources, no pagination).
pub fn list_resources() -> Value {
    let resources: Vec<Value> = STATIC_RESOURCES
        .iter()
        .map(|r| {
            json!({
                "uri": r.uri,
                "name": r.name,
                "mimeType": r.mime_type,
                "description": r.description,
            })
        })
        .collect();
    json!({ "resources": resources })
}

/// `resources/templates/list` result payload (1 template).
pub fn list_resource_templates() -> Value {
    json!({
        "resourceTemplates": [{
            "name": AGENT_STATE_NAME,
            "uriTemplate": AGENT_STATE_URI_TEMPLATE,
            "mimeType": AGENT_STATE_MIME_TYPE,
            "description": AGENT_STATE_DESCRIPTION,
        }]
    })
}

/// Read one resource and return the MCP `ReadResourceResult` payload:
/// `{ contents: [{ uri, mimeType, text }] }`.
pub fn read_resource(
    store: &Store,
    project_root: &Path,
    db_path: &str,
    uri: &str,
    now: &str,
) -> Result<Value> {
    if STATIC_RESOURCES.iter().any(|r| r.uri == uri) {
        let text = match uri {
            "project://map" => resource_payload_text(&project_map(store, project_root)?)?,
            "project://health" => {
                resource_payload_text(&project_health(store, project_root, db_path)?)?
            }
            "project://hotspots" => resource_payload_text(&project_hotspots(store)?)?,
            "project://god-nodes" => resource_payload_text(&project_god_nodes(store)?)?,
            "project://communities" => resource_payload_text(&project_communities(store)?)?,
            "project://insights" => resource_payload_text(&project_insights(store, now)?)?,
            "project://dead-code" => {
                static CACHE: OnceLock<String> = OnceLock::new();
                CACHE
                    .get_or_init(|| serde_json::to_string(&project_dead_code()).unwrap_or_default())
                    .clone()
            }
            "project://untested" => {
                static CACHE: OnceLock<String> = OnceLock::new();
                CACHE
                    .get_or_init(|| serde_json::to_string(&project_untested()).unwrap_or_default())
                    .clone()
            }
            "project://surprises" => {
                static CACHE: OnceLock<String> = OnceLock::new();
                CACHE
                    .get_or_init(|| serde_json::to_string(&project_surprises()).unwrap_or_default())
                    .clone()
            }
            _ => unreachable!("static resource table and dispatch stay in sync"),
        };
        let mut entry = Map::with_capacity(3);
        entry.insert("uri".into(), Value::String(uri.to_string()));
        entry.insert(
            "mimeType".into(),
            Value::String("application/json".to_string()),
        );
        entry.insert("text".into(), Value::String(text));
        let mut root = Map::with_capacity(1);
        root.insert("contents".into(), Value::Array(vec![Value::Object(entry)]));
        return Ok(Value::Object(root));
    }
    if let Some(raw_task_id) = uri.strip_prefix("trace://state/") {
        if !raw_task_id.is_empty() && !raw_task_id.contains('/') {
            let task_id = percent_decode(raw_task_id);
            let text = format!(
                "# State: {task_id} (not initialized)\nUse `trace_state_init` to start tracking state."
            );
            return Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": AGENT_STATE_MIME_TYPE,
                    "text": text,
                }]
            }));
        }
    }
    Err(TraceError::NotFound(format!("Resource {uri} not found")))
}

// ── Shared helpers ────────────────────────────────────────────────────────

fn resource_payload_text(payload: &Value) -> Result<String> {
    serde_json::to_string(payload)
        .map_err(|e| TraceError::Parse(format!("resource serialization failed: {e}")))
}

fn query_i64(store: &Store, sql: &str) -> Result<i64> {
    store
        .connection()
        .query_row(sql, [], |row| row.get::<_, i64>(0))
        .map_err(TraceError::db)
}

/// JSON-safe JS number: integral floats become JSON integers (JS
/// `JSON.stringify(1.0) === "1"`); non-integral stay f64.
pub fn js_number(value: f64) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }
    if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 {
        return json!(value as i64);
    }
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

/// Exact SQL shape of TS `analytics.getStats()`.
///
/// All eleven `COUNT(*)` aggregates run inside a single prepared statement
/// (scalar subqueries) instead of eleven separate prepare/step round trips.
pub fn index_stats(store: &Store) -> Result<Value> {
    let counts: [i64; 11] = store
        .connection()
        .query_row(
            "SELECT \
               (SELECT COUNT(*) FROM files), \
               (SELECT COUNT(*) FROM symbols), \
               (SELECT COUNT(*) FROM edges), \
               (SELECT COUNT(*) FROM nodes), \
               (SELECT COUNT(*) FROM routes WHERE method IN ('GET','POST','PUT','DELETE','PATCH','OPTIONS','HEAD')), \
               (SELECT COUNT(*) FROM routes WHERE method LIKE 'TEST%'), \
               (SELECT COUNT(*) FROM routes), \
               (SELECT COUNT(*) FROM components), \
               (SELECT COUNT(*) FROM migrations), \
               (SELECT COUNT(*) FROM files WHERE status = 'partial'), \
               (SELECT COUNT(*) FROM files WHERE status = 'error')",
            [],
            |row| {
                Ok([
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                ])
            },
        )
        .map_err(TraceError::db)?;
    let [files, symbols, edges, nodes, http_routes, test_fixture_routes, total_routes, components, migrations, partial_files, error_files] =
        counts;
    let resource_routes = (total_routes - http_routes - test_fixture_routes).max(0);
    let mut out = Map::with_capacity(11);
    out.insert("totalFiles".into(), Value::from(files));
    out.insert("totalSymbols".into(), Value::from(symbols));
    out.insert("totalEdges".into(), Value::from(edges));
    out.insert("totalNodes".into(), Value::from(nodes));
    out.insert("totalRoutes".into(), Value::from(http_routes));
    out.insert("totalResourceRoutes".into(), Value::from(resource_routes));
    out.insert(
        "totalTestFixtureRoutes".into(),
        Value::from(test_fixture_routes),
    );
    out.insert("totalComponents".into(), Value::from(components));
    out.insert("totalMigrations".into(), Value::from(migrations));
    out.insert("partialFiles".into(), Value::from(partial_files));
    out.insert("errorFiles".into(), Value::from(error_files));
    Ok(Value::Object(out))
}

fn languages_json(store: &Store) -> Result<Vec<Value>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT language, COUNT(*) as count FROM files WHERE language IS NOT NULL \
             GROUP BY language ORDER BY count DESC",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let language: String = row.get(0).map_err(TraceError::db)?;
        let count: i64 = row.get(1).map_err(TraceError::db)?;
        out.push(json!({ "language": language, "count": count }));
    }
    Ok(out)
}

/// `NPM_TOOL_RUNTIMES` table from `src/indexer/project-context.ts` (order matters:
/// this order is the emitted `detectedVersions` order).
const NPM_TOOL_RUNTIMES: [(&str, &str); 35] = [
    ("typescript", "typescript"),
    ("sass", "sass"),
    ("node-sass", "sass"),
    ("less", "less"),
    ("stylus", "stylus"),
    ("tailwindcss", "tailwindcss"),
    ("postcss", "postcss"),
    ("autoprefixer", "autoprefixer"),
    ("webpack", "webpack"),
    ("vite", "vite"),
    ("esbuild", "esbuild"),
    ("tsup", "tsup"),
    ("rollup", "rollup"),
    ("babel-core", "babel"),
    ("@babel/core", "babel"),
    ("eslint", "eslint"),
    ("prettier", "prettier"),
    ("jest", "jest"),
    ("vitest", "vitest"),
    ("mocha", "mocha"),
    ("react", "react"),
    ("react-dom", "react"),
    ("vue", "vue"),
    ("svelte", "svelte"),
    ("next", "nextjs"),
    ("nuxt", "nuxt"),
    ("@angular/core", "angular"),
    ("express", "express"),
    ("fastify", "fastify"),
    ("hono", "hono"),
    ("prisma", "prisma"),
    ("@prisma/client", "prisma"),
    ("drizzle-orm", "drizzle"),
    ("electron", "electron"),
    ("react-native", "react-native"),
];

/// Minimal `package.json` detection mirroring TS `buildProjectContext`:
/// emits `engines.node` / `engines.npm` and only notable tool runtimes from
/// `NPM_TOOL_RUNTIMES` (not every dependency). `dependencySummary` counts
/// dependencies, devDependencies and peerDependencies (peer deps are non-dev).
/// Other manifests/languages are not scanned in this slice.
fn package_json_info(project_root: &Path) -> Option<(Vec<Value>, Value)> {
    let raw = std::fs::read_to_string(project_root.join("package.json")).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    let obj = parsed.as_object()?;
    let mut detected: Vec<Value> = Vec::new();
    if let Some(engines) = obj.get("engines").and_then(Value::as_object) {
        if let Some(version) = engines.get("node").and_then(Value::as_str) {
            detected.push(json!({
                "runtime": "node",
                "version": version,
                "source": "package.json#engines.node",
            }));
        }
        if let Some(version) = engines.get("npm").and_then(Value::as_str) {
            detected.push(json!({
                "runtime": "npm",
                "version": version,
                "source": "package.json#engines.npm",
            }));
        }
    }

    let mut all_deps: HashSet<(&str, &str, bool)> = HashSet::new();
    let mut pkg_versions: HashMap<&str, &str> = HashMap::new();
    for (section, dev) in [
        ("dependencies", false),
        ("devDependencies", true),
        ("peerDependencies", false),
    ] {
        if let Some(deps) = obj.get(section).and_then(Value::as_object) {
            for (name, version) in deps {
                let Some(version) = version.as_str() else {
                    continue;
                };
                all_deps.insert((name.as_str(), version, dev));
                // Later sections win, matching TS `allPkgDeps[name] = version`.
                pkg_versions.insert(name.as_str(), version);
            }
        }
    }

    for (pkg, runtime) in NPM_TOOL_RUNTIMES {
        if let Some(version) = pkg_versions.get(pkg) {
            detected.push(json!({
                "runtime": runtime,
                "version": version,
                "source": format!("package.json#{pkg}"),
            }));
        }
    }

    if detected.is_empty() && all_deps.is_empty() {
        return None;
    }
    let total = all_deps.len();
    let dev = all_deps.iter().filter(|(_, _, dev)| *dev).count();
    let summary = if total > 0 {
        json!({
            "total": total,
            "dev": dev,
            "byEcosystem": { "npm": total },
        })
    } else {
        Value::Null
    };
    Some((detected, summary))
}

fn artifact_diagnostics(store: &Store, frameworks: &[String]) -> Result<Option<Vec<String>>> {
    if !frameworks.is_empty() {
        return Ok(None);
    }
    let (r, c, m, o): (i64, i64, i64, i64) = store
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM routes), (SELECT COUNT(*) FROM components), \
             (SELECT COUNT(*) FROM migrations), (SELECT COUNT(*) FROM orm_models)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(TraceError::db)?;
    let mut counts: Vec<String> = Vec::new();
    if r > 0 {
        counts.push(format!("{r} routes"));
    }
    if c > 0 {
        counts.push(format!("{c} components"));
    }
    if m > 0 {
        counts.push(format!("{m} migrations"));
    }
    if o > 0 {
        counts.push(format!("{o} orm_models"));
    }
    if counts.is_empty() {
        return Ok(None);
    }
    Ok(Some(vec![format!(
        "Indexed artifacts found ({}), but no frameworks were detected. Manifest files (package.json, composer.json, etc.) may be missing or located in unindexed directories.",
        counts.join(", ")
    )]))
}

/// `project://map` payload.
pub fn project_map(store: &Store, project_root: &Path) -> Result<Value> {
    let frameworks: Vec<String> = Vec::new();
    let stats = index_stats(store)?;
    let languages = languages_json(store)?;
    let mut map = Map::new();
    map.insert("frameworks".into(), json!(frameworks));
    map.insert("stats".into(), stats);
    map.insert("languages".into(), Value::Array(languages));
    if let Some((detected, dependency_summary)) = package_json_info(project_root) {
        map.insert("detectedVersions".into(), Value::Array(detected));
        if !dependency_summary.is_null() {
            map.insert("dependencySummary".into(), dependency_summary);
        }
    }
    if let Some(diagnostics) = artifact_diagnostics(store, &frameworks)? {
        map.insert("diagnostics".into(), json!(diagnostics));
    }
    Ok(Value::Object(map))
}

/// `project://health` payload.
pub fn project_health(store: &Store, project_root: &Path, db_path: &str) -> Result<Value> {
    let stats = index_stats(store)?;
    let total_files = stats["totalFiles"].as_i64().unwrap_or(0);
    let total_symbols = stats["totalSymbols"].as_i64().unwrap_or(0);
    let total_edges = stats["totalEdges"].as_i64().unwrap_or(0);
    let partial = stats["partialFiles"].as_i64().unwrap_or(0);
    let errors = stats["errorFiles"].as_i64().unwrap_or(0);

    let mut warnings: Vec<String> = Vec::new();
    let mut status = if total_files == 0 { "empty" } else { "ok" };
    if status != "empty" && (partial > 0 || errors > 0) {
        status = "degraded";
        if partial > 0 {
            warnings.push(format!("{partial} files parsed partially"));
        }
        if errors > 0 {
            warnings.push(format!("{errors} files failed to parse"));
        }
    }
    if total_symbols > 0 && total_edges == 0 {
        if status == "ok" {
            status = "degraded";
        }
        warnings.push(format!(
            "{total_symbols} symbols indexed but 0 edges linked. Call graph queries (get_call_graph, find_usages, get_change_impact) will return empty results. This usually indicates edge resolution failed — check language plugin support and re-run reindex."
        ));
    } else if total_symbols > 50
        && total_edges > 0
        && (total_edges as f64) < (total_symbols as f64) * 0.1
    {
        warnings.push(format!(
            "Low edge density: {total_edges} edges for {total_symbols} symbols ({}% ratio). Some call graph queries may return incomplete results.",
            ((total_edges as f64 / total_symbols as f64) * 100.0).round() as i64
        ));
    }

    let mut embedding: Option<Value> = None;
    if total_symbols > 0 {
        let queued = query_i64(
            store,
            "SELECT COUNT(*) FROM symbols s LEFT JOIN symbol_embeddings se ON se.symbol_id = s.id WHERE se.symbol_id IS NULL",
        )?;
        let embedded = (total_symbols - queued).max(0);
        let coverage_pct = if total_symbols > 0 {
            ((embedded as f64 / total_symbols as f64) * 100.0).round() as i64
        } else {
            100
        };
        embedding = Some(json!({
            "enabled": false,
            "totalSymbols": total_symbols,
            "embedded": embedded,
            "coveragePct": coverage_pct,
            "queued": queued,
        }));
        warnings.push(format!(
            "Semantic search is disabled (ai.enabled=false or ai.features.embedding=false): {embedded}/{total_symbols} symbols have vectors but none are used — search is FTS-only. Enable an AI provider and run embed_repo for hybrid ranking."
        ));
    }

    let mut out = Map::new();
    out.insert("status".into(), json!(status));
    out.insert("stats".into(), stats);
    if let Some(embedding) = embedding {
        out.insert("embedding".into(), embedding);
    }
    out.insert(
        "projectRoot".into(),
        json!(project_root.to_string_lossy().to_string()),
    );
    if status == "empty" {
        out.insert("next_steps".into(), json!(format!(
            "Session root {} holds 0 indexed files. Run reindex to index it, or list_projects + call_project_tool when the code lives in another registered project.",
            project_root.to_string_lossy()
        )));
    }
    out.insert(
        "schemaVersion".into(),
        json!(store.schema_version().unwrap_or(0)),
    );
    out.insert(
        "config".into(),
        json!({
            "dbPath": db_path,
            "includePatterns": ["**/*"],
            "excludePatterns": [],
        }),
    );
    out.insert("warnings".into(), json!(warnings));
    Ok(Value::Object(out))
}

// ── Hotspots ─────────────────────────────────────────────────────────────

const HOTSPOT_COMPLEXITY_FIRE: i64 = 10;

fn complexity_hotspots(store: &Store, limit: usize) -> Result<Vec<Value>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT f.path, MAX(s.cyclomatic) as max_cyclomatic \
             FROM symbols s JOIN files f ON s.file_id = f.id \
             WHERE s.cyclomatic IS NOT NULL \
             GROUP BY f.path",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut entries: Vec<(String, i64)> = Vec::new();
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let file: String = row.get(0).map_err(TraceError::db)?;
        let max_cyclomatic: i64 = row.get(1).map_err(TraceError::db)?;
        if max_cyclomatic < 3 {
            continue;
        }
        entries.push((file, max_cyclomatic));
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let out: Vec<Value> = entries
        .into_iter()
        .take(limit)
        .map(|(file, max_cyclomatic)| {
            let assessment = if max_cyclomatic <= 3 {
                "low"
            } else if max_cyclomatic <= 10 {
                "medium"
            } else {
                "high"
            };
            json!({
                "file": file,
                "max_cyclomatic": max_cyclomatic,
                "score": max_cyclomatic,
                "assessment": assessment,
                "confidence_level": "low",
                "signals_fired": if max_cyclomatic > HOTSPOT_COMPLEXITY_FIRE { 1 } else { 0 },
            })
        })
        .collect();
    Ok(out)
}

/// `project://hotspots` payload (complexity-only fallback: git churn not ported).
pub fn project_hotspots(store: &Store) -> Result<Value> {
    let hotspots = complexity_hotspots(store, 20)?;
    Ok(json!({ "hotspots": hotspots }))
}

/// Hotspot entries for prompts (complexity-only fallback, same shape as TS).
pub fn hotspots(store: &Store, limit: usize) -> Result<Vec<Value>> {
    complexity_hotspots(store, limit)
}

// ── PageRank / god nodes ─────────────────────────────────────────────────

fn is_markdown_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".md", ".mdx", ".markdown", ".qmd"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn is_external_synthetic_path(path: &str) -> bool {
    path.starts_with("__external__/") || path.contains("/__external__/")
}

fn file_paths(store: &Store) -> Result<HashMap<i64, String>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare("SELECT id, path FROM files")
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut map = HashMap::new();
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let id: i64 = row.get(0).map_err(TraceError::db)?;
        let path: String = row.get(1).map_err(TraceError::db)?;
        map.insert(id, path);
    }
    Ok(map)
}

/// File-level import graph + PageRank, mirroring `buildFileGraph` and
/// `getPageRank` defaults (damping 0.85, 100 iterations, tolerance 1e-6).
pub fn page_rank(store: &Store) -> Result<Vec<Value>> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare(
            "SELECT \
               CASE WHEN n1.node_type = 'file' THEN n1.ref_id ELSE s1.file_id END as src_file_id, \
               CASE WHEN n2.node_type = 'file' THEN n2.ref_id ELSE s2.file_id END as tgt_file_id \
             FROM edges e \
             JOIN edge_types et ON e.edge_type_id = et.id \
             JOIN nodes n1 ON e.source_node_id = n1.id \
             JOIN nodes n2 ON e.target_node_id = n2.id \
             LEFT JOIN symbols s1 ON n1.node_type = 'symbol' AND n1.ref_id = s1.id \
             LEFT JOIN symbols s2 ON n2.node_type = 'symbol' AND n2.ref_id = s2.id \
             WHERE et.name IN ('esm_imports', 'imports', 'py_imports', 'py_reexports') \
             ORDER BY e.id",
        )
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut forward: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut reverse: HashMap<i64, HashSet<i64>> = HashMap::new();
    let mut nodes: Vec<i64> = Vec::new();
    let mut node_set: HashSet<i64> = HashSet::new();
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let src: Option<i64> = row.get(0).map_err(TraceError::db)?;
        let tgt: Option<i64> = row.get(1).map_err(TraceError::db)?;
        let (Some(src), Some(tgt)) = (src, tgt) else {
            continue;
        };
        if src == tgt {
            continue;
        }
        forward.entry(src).or_default().insert(tgt);
        reverse.entry(tgt).or_default().insert(src);
        if node_set.insert(src) {
            nodes.push(src);
        }
        if node_set.insert(tgt) {
            nodes.push(tgt);
        }
    }
    let n = nodes.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let paths = file_paths(store)?;
    let index: HashMap<i64, usize> = nodes.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let damping = 0.85_f64;
    let mut scores = vec![1.0_f64 / n as f64; n];
    let mut new_scores = vec![0.0_f64; n];
    for _ in 0..100 {
        let mut dangling_mass = 0.0_f64;
        for (i, id) in nodes.iter().enumerate() {
            let out_degree = forward.get(id).map(HashSet::len).unwrap_or(0);
            if out_degree == 0 {
                dangling_mass += scores[i];
            }
        }
        let base = (1.0 - damping) / n as f64 + (damping * dangling_mass) / n as f64;
        for slot in new_scores.iter_mut() {
            *slot = base;
        }
        for (i, id) in nodes.iter().enumerate() {
            let Some(neighbors) = forward.get(id) else {
                continue;
            };
            if neighbors.is_empty() {
                continue;
            }
            let share = (damping * scores[i]) / neighbors.len() as f64;
            for neighbor in neighbors {
                if let Some(j) = index.get(neighbor) {
                    new_scores[*j] += share;
                }
            }
        }
        let mut diff = 0.0_f64;
        for i in 0..n {
            diff += (new_scores[i] - scores[i]).abs();
        }
        std::mem::swap(&mut scores, &mut new_scores);
        if diff < 1e-6 {
            break;
        }
    }
    let mut results: Vec<(String, i64, f64, usize, usize)> = Vec::new();
    for (i, id) in nodes.iter().enumerate() {
        let path = paths
            .get(id)
            .cloned()
            .unwrap_or_else(|| format!("[file:{id}]"));
        if is_markdown_path(&path) || is_external_synthetic_path(&path) {
            continue;
        }
        let score = (scores[i] * 1e6).round() / 1e6;
        let in_degree = reverse.get(id).map(HashSet::len).unwrap_or(0);
        let out_degree = forward.get(id).map(HashSet::len).unwrap_or(0);
        results.push((path, *id, score, in_degree, out_degree));
    }
    results.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
    Ok(results
        .into_iter()
        .map(|(file, file_id, score, in_degree, out_degree)| {
            json!({
                "file": file,
                "file_id": file_id,
                "score": js_number(score),
                "in_degree": in_degree,
                "out_degree": out_degree,
            })
        })
        .collect())
}

/// `project://god-nodes` payload.
pub fn project_god_nodes(store: &Store) -> Result<Value> {
    let ranks = page_rank(store)?;
    Ok(json!({ "files": ranks.into_iter().take(20).collect::<Vec<_>>() }))
}

// ── Communities ──────────────────────────────────────────────────────────

/// `project://communities` payload; empty-but-valid until `detect_communities`
/// (not ported) populates the `communities` tables.
pub fn project_communities(store: &Store) -> Result<Value> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare("SELECT id, label, file_count, cohesion, internal_edges, external_edges FROM communities ORDER BY file_count DESC")
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut communities: Vec<Value> = Vec::new();
    let mut members_stmt: Option<rusqlite::Statement<'_>> = None;
    let mut total_files = 0i64;
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let id: i64 = row.get(0).map_err(TraceError::db)?;
        let label: Option<String> = row.get(1).map_err(TraceError::db)?;
        let file_count: Option<i64> = row.get(2).map_err(TraceError::db)?;
        let cohesion: Option<f64> = row.get(3).map_err(TraceError::db)?;
        let internal_edges: Option<i64> = row.get(4).map_err(TraceError::db)?;
        let external_edges: Option<i64> = row.get(5).map_err(TraceError::db)?;
        let file_count = file_count.unwrap_or(0);
        total_files += file_count;
        if members_stmt.is_none() {
            members_stmt = Some(
                conn.prepare(
                    "SELECT file_path FROM community_members WHERE community_id = ?1 LIMIT 5",
                )
                .map_err(TraceError::db)?,
            );
        }
        let key_files: Vec<String> = members_stmt
            .as_mut()
            .expect("members statement initialized above")
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(TraceError::db)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(TraceError::db)?;
        communities.push(json!({
            "id": id,
            "label": label.unwrap_or_default(),
            "fileCount": file_count,
            "cohesion": js_number(cohesion.unwrap_or(0.0)),
            "internalEdges": internal_edges.unwrap_or(0),
            "externalEdges": external_edges.unwrap_or(0),
            "keyFiles": key_files,
        }));
    }
    if communities.is_empty() {
        return Ok(json!({
            "communities": [],
            "totalFiles": 0,
            "resolution": 1,
            "seed": 0,
        }));
    }
    Ok(json!({
        "communities": communities,
        "totalFiles": total_files,
        "resolution": 1,
        "seed": 0,
    }))
}

// ── Insights ─────────────────────────────────────────────────────────────

fn resolution_tiers(store: &Store) -> Result<(Value, f64)> {
    let conn = store.connection();
    let mut stmt = conn
        .prepare("SELECT resolution_tier, COUNT(*) AS cnt FROM edges GROUP BY resolution_tier")
        .map_err(TraceError::db)?;
    let mut rows = stmt.query([]).map_err(TraceError::db)?;
    let mut scip = 0i64;
    let mut lsp = 0i64;
    let mut ast_resolved = 0i64;
    let mut ast_inferred = 0i64;
    let mut text_matched = 0i64;
    let mut total = 0i64;
    while let Some(row) = rows.next().map_err(TraceError::db)? {
        let tier: String = row.get(0).map_err(TraceError::db)?;
        let cnt: i64 = row.get(1).map_err(TraceError::db)?;
        match tier.as_str() {
            "scip_resolved" => scip = cnt,
            "lsp_resolved" => lsp = cnt,
            "ast_resolved" => ast_resolved = cnt,
            "ast_inferred" => ast_inferred = cnt,
            "text_matched" => text_matched = cnt,
            _ => {}
        }
        total += cnt;
    }
    let pct = if total > 0 {
        ((text_matched as f64 / total as f64) * 1000.0).round() / 10.0
    } else {
        0.0
    };
    Ok((
        json!({
            "scip_resolved": scip,
            "lsp_resolved": lsp,
            "ast_resolved": ast_resolved,
            "ast_inferred": ast_inferred,
            "text_matched": text_matched,
            "text_matched_pct": js_number(pct),
        }),
        pct,
    ))
}

/// `project://insights` payload (renderer ported; bridges/gaps analyses
/// return zero/empty until later work packages).
pub fn project_insights(store: &Store, now: &str) -> Result<Value> {
    let stats = index_stats(store)?;
    let files = stats["totalFiles"].as_i64().unwrap_or(0);
    let symbols = stats["totalSymbols"].as_i64().unwrap_or(0);
    let edges = stats["totalEdges"].as_i64().unwrap_or(0);
    let (tiers, pct) = resolution_tiers(store)?;

    let god_files: Vec<Value> = page_rank(store)?
        .into_iter()
        .take(5)
        .map(|rank| {
            json!({
                "file": rank["file"],
                "score": rank["score"],
                "in_degree": rank["in_degree"],
                "out_degree": rank["out_degree"],
            })
        })
        .collect();
    let bridges: Vec<Value> = Vec::new();
    let hotspots: Vec<Value> = complexity_hotspots(store, 5)?
        .into_iter()
        .map(|hotspot| {
            let mut entry = Map::new();
            entry.insert("file".into(), hotspot["file"].clone());
            entry.insert("score".into(), hotspot["score"].clone());
            entry.insert("max_cyclomatic".into(), hotspot["max_cyclomatic"].clone());
            Value::Object(entry)
        })
        .collect();
    let gaps = json!({
        "dead_exports": 0,
        "untested_exports": 0,
        "dependency_cycles": 0,
        "unstable_modules": 0,
        "dead_exports_examples": [],
        "untested_examples": [],
    });

    let markdown = render_insights_markdown(
        now,
        (files, symbols, edges),
        &tiers,
        pct,
        &god_files,
        &bridges,
        &hotspots,
    );
    Ok(json!({
        "generated_at": now,
        "totals": { "files": files, "symbols": symbols, "edges": edges },
        "resolution_tiers": tiers,
        "god_files": god_files,
        "bridges": bridges,
        "hotspots": hotspots,
        "gaps": gaps,
        "markdown": markdown,
    }))
}

fn render_insights_markdown(
    generated_at: &str,
    (files, symbols, edges): (i64, i64, i64),
    tiers: &Value,
    pct: f64,
    god_files: &[Value],
    bridges: &[Value],
    hotspots: &[Value],
) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("# Project insights — {generated_at}"));
    lines.push(String::new());
    lines.push(format!(
        "**Totals:** {files} files · {symbols} symbols · {edges} edges"
    ));
    lines.push(String::new());
    lines.push("## Edge resolution".to_string());
    lines.push(format!(
        "- scip_resolved: {} · lsp_resolved: {} · ast_resolved: {} · ast_inferred: {} · text_matched: {}",
        tiers["scip_resolved"], tiers["lsp_resolved"], tiers["ast_resolved"], tiers["ast_inferred"], tiers["text_matched"]
    ));
    if pct >= 5.0 {
        lines.push(format!(
            "- ⚠ {}% of edges are text_matched (fuzzy). Treat raw counts in find_usages / get_change_impact with care; prefer high-tier results.",
            format_js_number(pct)
        ));
    } else {
        lines.push(format!(
            "- ✓ text_matched share is low ({}%) — graph is mostly resolved.",
            format_js_number(pct)
        ));
    }
    lines.push(String::new());

    lines.push("## God files (PageRank)".to_string());
    if god_files.is_empty() {
        lines.push("- (no files ranked)".to_string());
    } else {
        for g in god_files {
            let score = g["score"].as_f64().unwrap_or(0.0);
            lines.push(format!(
                "- `{}` — score {:.4} (in:{} out:{})",
                g["file"].as_str().unwrap_or(""),
                score,
                g["in_degree"],
                g["out_degree"]
            ));
        }
    }
    lines.push(String::new());

    lines.push("## Architectural bridges".to_string());
    if bridges.is_empty() {
        lines.push("- (no bottleneck edges found)".to_string());
    } else {
        for b in bridges {
            let badge = if b["is_bridge"].as_bool().unwrap_or(false) {
                " **[bridge]**"
            } else {
                ""
            };
            lines.push(format!(
                "- `{}` → `{}`{} — score {:.3}, co-change {:.2}",
                b["source"].as_str().unwrap_or(""),
                b["target"].as_str().unwrap_or(""),
                badge,
                b["bottleneck_score"].as_f64().unwrap_or(0.0),
                b["co_change_weight"].as_f64().unwrap_or(0.0)
            ));
        }
    }
    lines.push(String::new());

    lines.push("## Risk hotspots (complexity × churn)".to_string());
    if hotspots.is_empty() {
        lines.push("- (no hotspots — git unavailable or no high-complexity files)".to_string());
    } else {
        for h in hotspots {
            let score = h["score"].as_f64().unwrap_or(0.0);
            let commits = h
                .get("commits")
                .and_then(Value::as_i64)
                .map(|c| c.to_string())
                .unwrap_or_else(|| "n/a".to_string());
            lines.push(format!(
                "- `{}` — score {:.2} (cyclomatic {}, {} commits)",
                h["file"].as_str().unwrap_or(""),
                score,
                h["max_cyclomatic"],
                commits
            ));
        }
    }
    lines.push(String::new());

    lines.push("## Gaps".to_string());
    lines.push(
        "- dead exports: 0 · untested exports: 0 · cycles: 0 · unstable modules: 0".to_string(),
    );
    lines.push(String::new());
    lines.join("\n")
}

// ── Dead code / untested / surprises ─────────────────────────────────────

/// `project://dead-code` payload. Multi-signal dead-code analysis is not
/// ported yet; the response keeps the TS methodology block and empty result.
pub fn project_dead_code() -> Value {
    json!({
        "dead_symbols": [],
        "total_exports": 0,
        "total_dead": 0,
        "threshold": 0.5,
        "_methodology": {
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
        }
    })
}

/// `project://untested` payload (export analysis not ported; empty TS shape).
pub fn project_untested() -> Value {
    json!({
        "exports": {
            "dead_exports": [],
            "total_exports": 0,
            "total_dead": 0,
        },
        "untested": {
            "untested": [],
            "total_exports": 0,
            "total_untested": 0,
        },
    })
}

/// `project://surprises` payload (empty until `detect_communities` runs).
pub fn project_surprises() -> Value {
    json!({
        "edges": [],
        "totalCommunities": 0,
        "inspectedEdgePairs": 0,
        "unavailable": "detect_communities has not been run. Run it first to populate the community index.",
    })
}

// ── Time / URI helpers ───────────────────────────────────────────────────

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

/// Current UTC time as ISO-8601 with milliseconds (`2026-12-22T13:50:00.782Z`).
pub fn now_rfc3339() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs() as i64;
    let millis = duration.subsec_millis();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn percent_decode(input: &str) -> String {
    if !input.as_bytes().contains(&b'%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    match String::from_utf8(out) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_resources_list_matches_artifact_metadata() {
        let list = list_resources();
        let resources = list["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 9);
        assert_eq!(resources[0]["uri"], "project://map");
        assert_eq!(resources[0]["name"], "project-map");
        assert_eq!(resources[0]["mimeType"], "application/json");
        assert_eq!(resources[8]["uri"], "project://surprises");
        assert!(resources[0].get("description").is_some());

        let templates = list_resource_templates();
        let templates = templates["resourceTemplates"].as_array().unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0]["name"], "agent-state");
        assert_eq!(templates[0]["uriTemplate"], "trace://state/{task_id}");
        assert_eq!(templates[0]["mimeType"], "text/markdown");
    }

    #[test]
    fn unknown_resource_is_not_found() {
        let store = Store::open_in_memory().unwrap();
        let root = Path::new("/tmp/nope");
        let err = read_resource(
            &store,
            root,
            ":memory:",
            "project://nope",
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap_err();
        assert!(err
            .to_string()
            .contains("Resource project://nope not found"));
    }

    #[test]
    fn agent_state_reads_not_initialized_markdown() {
        let store = Store::open_in_memory().unwrap();
        let root = Path::new("/tmp/nope");
        let result = read_resource(
            &store,
            root,
            ":memory:",
            "trace://state/demo-task",
            "2026-01-01T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(result["contents"][0]["mimeType"], "text/markdown");
        assert_eq!(
            result["contents"][0]["text"],
            "# State: demo-task (not initialized)\nUse `trace_state_init` to start tracking state."
        );
    }

    #[test]
    fn package_json_info_dedups_triples_and_last_section_wins() {
        // Overlapping sections exercise exact `(name, version, dev)` dedup
        // semantics and `allPkgDeps[name] = version` later-section precedence.
        let dir = std::env::temp_dir().join(format!(
            "trace-mcp-pkg-json-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{
                "engines": { "node": ">=20", "npm": ">=10" },
                "dependencies": { "typescript": "5.0.0", "react": "18.0.0" },
                "devDependencies": { "typescript": "5.1.0", "jest": "29.0.0" },
                "peerDependencies": { "react": "18.0.0", "typescript": "5.0.0" }
            }"#,
        )
        .unwrap();

        let (detected, summary) = package_json_info(&dir).unwrap();
        let detected_names: Vec<(&str, &str)> = detected
            .iter()
            .map(|v| {
                (
                    v["runtime"].as_str().unwrap(),
                    v["version"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            detected_names,
            vec![
                ("node", ">=20"),
                ("npm", ">=10"),
                ("typescript", "5.0.0"),
                ("jest", "29.0.0"),
                ("react", "18.0.0"),
            ]
        );
        assert_eq!(summary["total"], 4);
        assert_eq!(summary["dev"], 2);
        assert_eq!(summary["byEcosystem"]["npm"], 4);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn civil_date_conversion() {
        // 1970-01-01 is day 0; 2026-12-22 is day 20809.
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_809), (2026, 12, 22));
    }
}
