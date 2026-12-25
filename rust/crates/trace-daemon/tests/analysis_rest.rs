// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! HTTP integration tests for the project-analysis REST routes:
//! symbols, symbol/edges, graph, graph/html, graph-stats, stats, smells,
//! security, coverage, files, full-stats.

mod common;

use std::fs;
use std::path::Path;

use serde_json::{json, Value};

use common::*;

/// Add an unsafe sink + dependency manifests to the fixture copy before the
/// daemon starts so security/coverage routes have deterministic input.
fn prepare_analysis_fixture(_data_dir: &Path, root: &Path, _base: &Path) {
    fs::write(
        root.join("src/unsafe.ts"),
        "import { formatGreeting } from './app';\n\nexport function render(el: HTMLElement, userInput: string): void {\n  const msg = formatGreeting(userInput);\n  el.innerHTML = msg;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("package.json"),
        r#"{
  "name": "daemon-fixture",
  "version": "0.1.0",
  "private": true,
  "dependencies": {
    "express": "^4.18.0",
    "@radix-ui/react-dialog": "^1.0.0",
    "some-unknown-framework": "1.0.0"
  }
}
"#,
    )
    .unwrap();
}

fn ready_daemon() -> RunningDaemon {
    let daemon = RunningDaemon::start_with(|_| {}, prepare_analysis_fixture);
    daemon.wait_startup();
    daemon.register_ready(&daemon.root_str());
    daemon
}

#[test]
fn analysis_routes_require_project_and_resolve_errors() {
    let daemon = RunningDaemon::start();
    daemon.wait_startup();

    let json_routes = [
        "/api/projects/symbols",
        "/api/projects/graph",
        "/api/projects/graph-stats",
        "/api/projects/stats",
        "/api/projects/smells",
        "/api/projects/security",
        "/api/projects/files",
    ];
    for path in json_routes {
        let response = daemon.request("GET", path, &[], None);
        assert_eq!(response.status, 400, "{path}: {}", response.text());
        assert_eq!(
            response.json(),
            json!({"error": "Missing ?project= query param"}),
            "{path}"
        );
    }
    // symbol/edges validates both params with one message.
    let response = daemon.request("GET", "/api/projects/symbol/edges", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(
        response.json(),
        json!({"error": "Missing ?project= or ?id= query param"})
    );
    // Coverage checks ?project= inside its parser.
    let response = daemon.request("GET", "/api/projects/coverage", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(
        response.json(),
        json!({"error": "Missing ?project= query param"})
    );
    // full-stats uses its own message.
    let response = daemon.request("GET", "/api/projects/full-stats", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(
        response.json(),
        json!({"error": "project query param is required"})
    );
    // graph/html is text/plain on every error branch.
    let response = daemon.request("GET", "/api/projects/graph/html", &[], None);
    assert_eq!(response.status, 400);
    assert_eq!(response.content_type(), "text/plain");
    assert_eq!(response.text(), "Missing ?project= query param");

    // Unknown projects: 404 not_registered JSON, text/plain for graph/html.
    let ghost = "/definitely/not/registered/trace-analysis-test";
    let response = daemon.request(
        "GET",
        &project_query("/api/projects/stats", ghost),
        &[],
        None,
    );
    assert_eq!(response.status, 404);
    let body = response.json();
    assert_eq!(body["reason"], "not_registered");
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("isn't registered with this daemon. Add it from the app's project list."));

    let response = daemon.request(
        "GET",
        &project_query("/api/projects/graph", ghost),
        &[],
        None,
    );
    assert_eq!(response.status, 404);
    assert_eq!(response.content_type(), "application/json");
    assert_eq!(response.json()["reason"], "not_registered");

    let response = daemon.request(
        "GET",
        &project_query("/api/projects/graph/html", ghost),
        &[],
        None,
    );
    assert_eq!(response.status, 404);
    assert_eq!(response.content_type(), "text/plain");
    assert!(response
        .text()
        .contains("isn't registered with this daemon. Add it from the app's project list."));
}

#[test]
fn registered_but_unloaded_project_returns_503_loading() {
    let daemon = RunningDaemon::start_with(
        |cfg| cfg.bootstrap_delay = Some(std::time::Duration::from_millis(400)),
        |data_dir, root, _base| write_registry(data_dir, &[root]),
    );
    let root = daemon.root_str();
    let response = daemon.request(
        "GET",
        &project_query("/api/projects/stats", &root),
        &[],
        None,
    );
    assert_eq!(response.status, 503, "{}", response.text());
    assert_eq!(response.json()["reason"], "loading");
    assert_eq!(response.header("retry-after"), Some("5"));

    // graph/html keeps text/plain for resolution failures too.
    let response = daemon.request(
        "GET",
        &project_query("/api/projects/graph/html", &root),
        &[],
        None,
    );
    // The first request triggered a background load; either it finished
    // (200) or the route still reports loading as text/plain.
    assert!(
        response.status == 503 || response.status == 200,
        "{}",
        response.text()
    );
    if response.status == 503 {
        assert_eq!(response.content_type(), "text/plain");
        assert_eq!(response.header("retry-after"), Some("5"));
        assert!(response.text().starts_with("Loading \""));
    }
}

#[test]
fn stats_graph_stats_symbols_and_files_match_contract() {
    let daemon = ready_daemon();
    let root = daemon.root_str();

    // ── /stats ──
    let stats = daemon.request(
        "GET",
        &project_query("/api/projects/stats", &root),
        &[],
        None,
    );
    assert_eq!(stats.status, 200, "{}", stats.text());
    let body = stats.json();
    let files = body["files"].as_i64().unwrap();
    let symbols = body["symbols"].as_i64().unwrap();
    let edges = body["edges"].as_i64().unwrap();
    assert!(files >= 2, "files={files}");
    assert!(symbols >= 4, "symbols={symbols}");
    assert!(edges >= 0, "edges={edges}");
    assert!(body["lastIndexed"].as_str().unwrap().ends_with('Z'));
    assert!(body.get("truncated").is_none(), "{body}");

    // ── /graph-stats ──
    let graph_stats = daemon.request(
        "GET",
        &project_query("/api/projects/graph-stats", &root),
        &[],
        None,
    );
    assert_eq!(graph_stats.status, 200, "{}", graph_stats.text());
    let gs = graph_stats.json();
    assert_eq!(gs["totalSymbols"].as_i64().unwrap(), symbols);
    assert_eq!(gs["totalEdges"].as_i64().unwrap(), edges);
    assert!(gs["isolatedCount"].as_i64().unwrap() >= 0);
    let kinds = gs["kindBreakdown"].as_array().unwrap();
    assert!(!kinds.is_empty());
    assert!(kinds[0].get("kind").is_some());
    assert!(kinds[0].get("count").is_some());
    assert!(gs["edgeBreakdown"].is_array());

    // ── /symbols ──
    let search = daemon.request(
        "GET",
        &format!(
            "/api/projects/symbols?project={}&q=Greeter",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(search.status, 200, "{}", search.text());
    let payload = search.json();
    let list = payload["symbols"].as_array().unwrap();
    assert!(!list.is_empty(), "{payload}");
    assert_eq!(payload["count"].as_i64().unwrap(), list.len() as i64);
    let greeter = list.iter().find(|s| s["name"] == "Greeter").unwrap();
    assert!(greeter["id"].is_i64());
    assert_eq!(greeter["kind"], "class");
    assert_eq!(greeter["file_path"], "src/app.ts");
    assert!(greeter["line_start"].is_i64());

    let limited = daemon.request(
        "GET",
        &format!("/api/projects/symbols?project={}&limit=1", urlencode(&root)),
        &[],
        None,
    );
    assert_eq!(limited.json()["count"], 1);

    let isolated = daemon.request(
        "GET",
        &format!(
            "/api/projects/symbols?project={}&isolated=true",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(isolated.status, 200);
    assert!(isolated.json()["symbols"].is_array());

    // ── /symbol/edges ──
    let symbol_id = greeter["id"].as_i64().unwrap();
    let edges_resp = daemon.request(
        "GET",
        &format!(
            "/api/projects/symbol/edges?project={}&id={}",
            urlencode(&root),
            symbol_id
        ),
        &[],
        None,
    );
    assert_eq!(edges_resp.status, 200, "{}", edges_resp.text());
    let edges_body = edges_resp.json();
    assert_eq!(edges_body["symbol"]["id"], symbol_id);
    assert_eq!(edges_body["symbol"]["fqn"], greeter["fqn"]);
    assert!(edges_body.get("nodeId").is_some());
    assert!(edges_body["outgoing"].is_array());
    assert!(edges_body["incoming"].is_array());

    let missing_symbol = daemon.request(
        "GET",
        &format!(
            "/api/projects/symbol/edges?project={}&id=99999999",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(missing_symbol.status, 200);
    let missing_body = missing_symbol.json();
    assert!(
        missing_body.get("symbol").is_none(),
        "undefined symbol key must be omitted: {missing_body}"
    );
    assert_eq!(missing_body["nodeId"], Value::Null);
    assert_eq!(missing_body["outgoing"], json!([]));
    assert_eq!(missing_body["incoming"], json!([]));

    let missing_id = daemon.request(
        "GET",
        &format!("/api/projects/symbol/edges?project={}", urlencode(&root)),
        &[],
        None,
    );
    assert_eq!(missing_id.status, 400);
    assert_eq!(
        missing_id.json(),
        json!({"error": "Missing ?project= or ?id= query param"})
    );

    // ── /files ──
    let files_resp = daemon.request(
        "GET",
        &project_query("/api/projects/files", &root),
        &[],
        None,
    );
    assert_eq!(files_resp.status, 200, "{}", files_resp.text());
    let files_body = files_resp.json();
    assert_eq!(files_body["sort"], "symbols");
    let file_list = files_body["files"].as_array().unwrap();
    assert!(!file_list.is_empty());
    assert!(file_list[0].get("path").is_some());
    assert!(file_list[0].get("symbols").is_some());
    assert!(file_list[0].get("edges").is_some());
    // Non-code files are filtered out.
    assert!(file_list.iter().all(|f| f["path"] != "package.json"));

    let by_scope = daemon.request(
        "GET",
        &format!(
            "/api/projects/files?project={}&scope={}&sort=edges&limit=2",
            urlencode(&root),
            urlencode("src")
        ),
        &[],
        None,
    );
    assert_eq!(by_scope.status, 200, "{}", by_scope.text());
    let scoped = by_scope.json();
    assert_eq!(scoped["sort"], "edges");
    let scoped_files = scoped["files"].as_array().unwrap();
    assert!(scoped_files.len() <= 2);
    assert!(scoped_files
        .iter()
        .all(|f| f["path"].as_str().unwrap().contains("src")));

    let recent = daemon.request(
        "GET",
        &format!(
            "/api/projects/files?project={}&sort=recent",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(recent.status, 200, "{}", recent.text());
    assert_eq!(recent.json()["sort"], "recent");
}

#[test]
fn graph_json_cache_etag_pagination_and_headers() {
    let daemon = ready_daemon();
    let root = daemon.root_str();

    let first = daemon.request(
        "GET",
        &project_query("/api/projects/graph", &root),
        &[("Origin", "trace-app://app")],
        None,
    );
    assert_eq!(first.status, 200, "{}", first.text());
    assert_eq!(first.content_type(), "application/json");
    assert_eq!(
        first.header("cache-control"),
        Some("private, max-age=0, must-revalidate")
    );
    assert_eq!(first.header("x-cache"), Some("MISS"));
    let etag = first.header("etag").expect("etag").to_string();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    assert!(etag.len() <= 41, "expected short strong etag, got {etag}");
    let expose = first.header("access-control-expose-headers").unwrap();
    for name in [
        "X-Cache",
        "ETag",
        "X-Total-Count",
        "X-Graph-Nodes",
        "X-Graph-Edges",
        "X-Graph-Communities",
    ] {
        assert!(expose.contains(name), "missing {name} in {expose}");
    }

    let body = first.json();
    let nodes = body["nodes"].as_array().unwrap();
    let edges = body["edges"].as_array().unwrap();
    assert!(!nodes.is_empty(), "{body}");
    assert!(body["communities"].is_array());
    assert!(
        body.get("page").is_none(),
        "unpaginated response must not carry page"
    );
    let node = &nodes[0];
    for key in [
        "id",
        "label",
        "type",
        "language",
        "framework_role",
        "community",
        "importance",
    ] {
        assert!(node.get(key).is_some(), "node missing {key}: {node}");
    }
    if let Some(edge) = edges.first() {
        for key in ["source", "target", "type", "weight"] {
            assert!(edge.get(key).is_some(), "edge missing {key}: {edge}");
        }
        assert!(edge.get("bottleneckScore").is_none());
    }

    // Cache hit with identical bytes.
    let second = daemon.request(
        "GET",
        &project_query("/api/projects/graph", &root),
        &[],
        None,
    );
    assert_eq!(second.status, 200);
    assert_eq!(second.header("x-cache"), Some("HIT"));
    assert_eq!(second.body, first.body);
    assert_eq!(second.header("etag"), Some(etag.as_str()));

    // Conditional GET → 304 without a body.
    let not_modified = daemon.request(
        "GET",
        &project_query("/api/projects/graph", &root),
        &[("If-None-Match", &etag)],
        None,
    );
    assert_eq!(not_modified.status, 304);
    assert!(not_modified.body.is_empty());
    assert_eq!(not_modified.header("etag"), Some(etag.as_str()));
    assert_eq!(not_modified.header("x-cache"), Some("HIT"));

    // A weak validator and comma lists also match.
    let weak = format!("W/{etag}");
    let not_modified = daemon.request(
        "GET",
        &project_query("/api/projects/graph", &root),
        &[("If-None-Match", &weak)],
        None,
    );
    assert_eq!(not_modified.status, 304);

    let mismatch = daemon.request(
        "GET",
        &project_query("/api/projects/graph", &root),
        &[("If-None-Match", "\"other\"")],
        None,
    );
    assert_eq!(mismatch.status, 200);

    // Opt-in pagination: nodes sliced, edges only within the page, page meta.
    let paged = daemon.request(
        "GET",
        &format!("/api/projects/graph?project={}&limit=1", urlencode(&root)),
        &[],
        None,
    );
    assert_eq!(paged.status, 200, "{}", paged.text());
    let paged_body = paged.json();
    let page = &paged_body["page"];
    assert_eq!(page["offset"], 0);
    assert_eq!(page["limit"], 1);
    assert_eq!(page["total_nodes"].as_i64().unwrap(), nodes.len() as i64);
    assert_eq!(page["total_edges"].as_i64().unwrap(), edges.len() as i64);
    assert_eq!(page["has_more"], Value::Bool(nodes.len() > 1));
    let paged_nodes = paged_body["nodes"].as_array().unwrap();
    assert_eq!(paged_nodes.len(), 1);
    let paged_edges = paged_body["edges"].as_array().unwrap();
    assert!(
        paged_edges.is_empty()
            || paged_edges.iter().all(|e| {
                e["source"] == paged_nodes[0]["id"] && e["target"] == paged_nodes[0]["id"]
            })
    );

    // Paginating across every page yields the same node multiset as the full body.
    let mut paged_ids = Vec::new();
    let mut page_offset = 0i64;
    loop {
        let response = daemon.request(
            "GET",
            &format!(
                "/api/projects/graph?project={}&offset={page_offset}&limit=1",
                urlencode(&root)
            ),
            &[],
            None,
        );
        assert_eq!(response.status, 200, "{}", response.text());
        let page_body = response.json();
        for node in page_body["nodes"].as_array().unwrap() {
            paged_ids.push(node["id"].as_str().unwrap().to_string());
        }
        assert_eq!(page_body["page"]["offset"].as_i64(), Some(page_offset));
        assert_eq!(
            page_body["page"]["total_nodes"].as_i64().unwrap(),
            nodes.len() as i64
        );
        let has_more = page_body["page"]["has_more"].as_bool().unwrap();
        page_offset += 1;
        if !has_more {
            break;
        }
    }
    let mut full_ids: Vec<String> = nodes
        .iter()
        .map(|node| node["id"].as_str().unwrap().to_string())
        .collect();
    full_ids.sort();
    paged_ids.sort();
    assert_eq!(paged_ids, full_ids);

    // Invalid pagination params are strict 400s.
    for (query, message) in [
        ("offset=-1", "Invalid offset (non-negative integer)"),
        ("offset=abc", "Invalid offset (non-negative integer)"),
        ("offset=1000001", "Invalid offset (maximum 1000000)"),
        ("limit=1000001", "Invalid limit (maximum 1000000)"),
        ("limit=1.5", "Invalid limit (non-negative integer)"),
    ] {
        let response = daemon.request(
            "GET",
            &format!("/api/projects/graph?project={}&{query}", urlencode(&root)),
            &[],
            None,
        );
        assert_eq!(response.status, 400, "{query}: {}", response.text());
        assert_eq!(response.json(), json!({"error": message}), "{query}");
    }

    // includeBottlenecks annotates edges/nodes when the graph has edges.
    let bottlenecks = daemon.request(
        "GET",
        &format!(
            "/api/projects/graph?project={}&includeBottlenecks=true",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(bottlenecks.status, 200, "{}", bottlenecks.text());
    let bb = bottlenecks.json();
    let bb_edges = bb["edges"].as_array().unwrap();
    if !bb_edges.is_empty() {
        assert!(bb_edges[0].get("bottleneckScore").is_some(), "{bb_edges:?}");
    }

    // Symbol granularity.
    let symbols_graph = daemon.request(
        "GET",
        &format!(
            "/api/projects/graph?project={}&granularity=symbol",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(symbols_graph.status, 200, "{}", symbols_graph.text());
    let sg = symbols_graph.json();
    assert!(sg["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|n| n["type"] == "symbol"));
}

#[test]
fn graph_html_returns_standalone_page_with_headers_and_embedded_css() {
    let daemon = ready_daemon();
    let root = daemon.root_str();

    let response = daemon.request(
        "GET",
        &project_query("/api/projects/graph/html", &root),
        &[],
        None,
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.content_type(), "text/html");
    assert_eq!(
        response.header("cache-control"),
        Some("private, max-age=0, must-revalidate")
    );
    assert_eq!(response.header("x-cache"), Some("MISS"));
    let etag = response.header("etag").expect("etag").to_string();
    let node_count: usize = response
        .header("x-graph-nodes")
        .expect("nodes header")
        .parse()
        .unwrap();
    let edge_count: usize = response
        .header("x-graph-edges")
        .expect("edges header")
        .parse()
        .unwrap();
    let community_count: usize = response
        .header("x-graph-communities")
        .expect("communities header")
        .parse()
        .unwrap();
    assert!(node_count >= 1);
    assert!(edge_count >= 1, "fixture should expose a cross-file edge");
    assert!(community_count >= 1);
    let html = response.text();
    assert!(html.starts_with("<!DOCTYPE html>"), "{}", &html[..80]);
    assert!(html.contains("<title>trace-mcp Graph</title>"));
    assert!(html.contains("const DATA = {"));
    assert!(html.contains("const LAYOUT = \"force\";"));
    assert!(html.contains("let highlightDepth = 1;"));
    assert!(html.contains("if (evt.source !== window.parent) return;"));
    assert!(!html.contains("#f0f0f0 !important"));
    assert!(!html.contains("background: #1c1c1e !important"));

    // Cache HIT + ETag 304.
    let hit = daemon.request(
        "GET",
        &project_query("/api/projects/graph/html", &root),
        &[],
        None,
    );
    assert_eq!(hit.status, 200);
    assert_eq!(hit.header("x-cache"), Some("HIT"));
    assert_eq!(hit.body, response.body);

    let not_modified = daemon.request(
        "GET",
        &project_query("/api/projects/graph/html", &root),
        &[("If-None-Match", &etag)],
        None,
    );
    assert_eq!(not_modified.status, 304);

    // Embedded + light theme injects CSS right before </head>.
    let embedded = daemon.request(
        "GET",
        &format!(
            "/api/projects/graph/html?project={}&embedded=true&theme=light&highlightDepth=3",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(embedded.status, 200, "{}", embedded.text());
    let embedded_html = embedded.text();
    assert!(embedded_html.contains("background: #f0f0f0 !important"));
    assert!(embedded_html.contains("fill: #333 !important"));
    assert!(embedded_html.contains("#controls { display: none !important; }"));
    assert!(embedded_html.contains("let highlightDepth = 3;"));
    let head_end = embedded_html.find("</head>").unwrap();
    let style_start = embedded_html.find("<style>\n                body").unwrap();
    assert!(style_start < head_end);
    assert!(embedded_html[style_start..head_end].contains("#controls"));

    // Error branches are text/plain.
    let bad = daemon.request(
        "GET",
        &format!(
            "/api/projects/graph/html?project={}&offset=-1",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(bad.status, 400);
    assert_eq!(bad.content_type(), "text/plain");
    assert_eq!(bad.text(), "Invalid offset (non-negative integer)");

    // Layout and symbolKinds propagate.
    let radial = daemon.request(
        "GET",
        &format!(
            "/api/projects/graph/html?project={}&layout=radial",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(radial.status, 200);
    assert!(radial.text().contains("const LAYOUT = \"radial\";"));
}

#[test]
fn smells_security_and_coverage_routes_follow_contract() {
    let daemon = ready_daemon();
    let root = daemon.root_str();

    // ── /smells ──
    let smells = daemon.request(
        "GET",
        &project_query("/api/projects/smells", &root),
        &[],
        None,
    );
    assert_eq!(smells.status, 200, "{}", smells.text());
    assert_eq!(smells.content_type(), "application/json");
    assert_eq!(smells.header("x-cache"), Some("MISS"));
    let etag = smells.header("etag").expect("smells etag").to_string();
    let body = smells.json();
    assert!(body["files_scanned"].as_i64().unwrap() >= 1);
    assert!(body["findings"].is_array());
    let summary = body["summary"].as_object().unwrap();
    for key in [
        "todo_comment",
        "empty_function",
        "hardcoded_value",
        "debug_artifact",
    ] {
        assert!(summary.get(key).is_some(), "summary missing {key}: {body}");
    }
    let total = body["total"].as_i64().unwrap();
    assert_eq!(
        smells.header("x-total-count"),
        Some(total.to_string().as_str())
    );
    assert!(body.get("offset").is_none());
    assert!(body.get("limit").is_none());
    assert!(body.get("has_more").is_none());

    // Cache hit.
    let smells_hit = daemon.request(
        "GET",
        &project_query("/api/projects/smells", &root),
        &[],
        None,
    );
    assert_eq!(smells_hit.header("x-cache"), Some("HIT"));
    assert_eq!(smells_hit.header("etag"), Some(etag.as_str()));

    // Offset adds pagination metadata.
    let offset = daemon.request(
        "GET",
        &format!(
            "/api/projects/smells?project={}&offset=1&limit=2",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(offset.status, 200, "{}", offset.text());
    let off_body = offset.json();
    assert_eq!(off_body["offset"], 1);
    assert_eq!(off_body["limit"], 2);
    assert!(off_body["has_more"].is_boolean());
    assert_eq!(off_body["total"].as_i64().unwrap(), total);

    // Invalid params.
    let bad_priority = daemon.request(
        "GET",
        &format!(
            "/api/projects/smells?project={}&priority_threshold=urgent",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(bad_priority.status, 400);
    assert_eq!(
        bad_priority.json(),
        json!({"error": "Invalid priority_threshold (high|medium|low)"})
    );
    let bad_offset = daemon.request(
        "GET",
        &format!(
            "/api/projects/smells?project={}&offset=nope",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(bad_offset.status, 400);
    assert_eq!(
        bad_offset.json(),
        json!({"error": "Invalid offset (non-negative integer)"})
    );

    // ── /security ──
    let security = daemon.request(
        "GET",
        &project_query("/api/projects/security", &root),
        &[],
        None,
    );
    assert_eq!(security.status, 200, "{}", security.text());
    let sec = security.json();
    assert!(sec["files_scanned"].as_i64().unwrap() >= 1);
    let findings = sec["findings"].as_array().unwrap();
    let xss = findings
        .iter()
        .find(|f| f["rule_id"] == "CWE-79")
        .unwrap_or_else(|| panic!("expected an XSS finding in {sec}"));
    assert_eq!(xss["file"], "src/unsafe.ts");
    assert_eq!(xss["line"], 5);
    assert_eq!(xss["severity"], "high");
    assert_eq!(xss["confidence"], "high");
    assert_eq!(xss["column"], 5);
    assert!(xss["snippet"].as_str().unwrap().contains("innerHTML"));
    assert!(xss["fix"].as_str().unwrap().contains("DOMPurify"));
    assert!(sec["summary"]["high"].as_i64().unwrap() >= 1);
    assert!(sec["suppressed_low_confidence"].is_i64());
    assert!(
        findings
            .iter()
            .all(|f| f["rule_id"] != "CWE-79" || f["rule_name"].is_string()),
        "{findings:?}"
    );

    // Rule filter + limit.
    let xss_only = daemon.request(
        "GET",
        &format!(
            "/api/projects/security?project={}&rules=xss&limit=1",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(xss_only.status, 200, "{}", xss_only.text());
    let xss_body = xss_only.json();
    assert!(xss_body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["rule_id"] == "CWE-79"));
    assert!(xss_body["findings"].as_array().unwrap().len() <= 1);

    let unknown_rule = daemon.request(
        "GET",
        &format!(
            "/api/projects/security?project={}&rules=not_a_rule",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(unknown_rule.status, 500);
    assert_eq!(unknown_rule.json(), json!({"error": "[object Object]"}));

    let bad_severity = daemon.request(
        "GET",
        &format!(
            "/api/projects/security?project={}&severity_threshold=urgent",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(bad_severity.status, 400);
    assert_eq!(
        bad_severity.json(),
        json!({"error": "Invalid severity_threshold (critical|high|medium|low)"})
    );

    // ── /coverage ──
    let coverage = daemon.request(
        "GET",
        &project_query("/api/projects/coverage", &root),
        &[],
        None,
    );
    assert_eq!(coverage.status, 200, "{}", coverage.text());
    let cov = coverage.json();
    assert_eq!(cov["coverage"]["total_significant"], 2);
    assert_eq!(cov["coverage"]["covered"], 1);
    assert_eq!(cov["coverage"]["coverage_pct"], 50);
    let gaps = cov["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1, "{cov}");
    assert_eq!(gaps[0]["name"], "@radix-ui/react-dialog");
    assert_eq!(gaps[0]["priority"], "low");
    assert_eq!(gaps[0]["category"], "ui");
    assert!(gaps[0]["version"].is_string());
    let unknown = cov["unknown"].as_array().unwrap();
    let unknown_pkg = unknown
        .iter()
        .find(|u| u["name"] == "some-unknown-framework")
        .unwrap_or_else(|| panic!("unknown package missing: {cov}"));
    assert_eq!(unknown_pkg["language_fallback"], true);
    assert!(unknown_pkg["needs_plugin"].is_string());
    assert!(unknown_pkg["reason"].is_string());

    // limit slices gaps and unknown; a cached result is reused.
    let limited = daemon.request(
        "GET",
        &format!(
            "/api/projects/coverage?project={}&limit=0",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(limited.status, 200, "{}", limited.text());
    let limited_body = limited.json();
    assert_eq!(limited_body["gaps"], json!([]));
    assert_eq!(limited_body["unknown"], json!([]));
    assert_eq!(limited_body["coverage"]["total_significant"], 2);

    // Invalid limit falls back to the default rather than failing.
    let bad_limit = daemon.request(
        "GET",
        &format!(
            "/api/projects/coverage?project={}&limit=abc",
            urlencode(&root)
        ),
        &[],
        None,
    );
    assert_eq!(bad_limit.status, 200, "{}", bad_limit.text());
    assert_eq!(bad_limit.json()["gaps"].as_array().unwrap().len(), 1);

    // Coverage never requires project registration.
    let ghost = daemon.request(
        "GET",
        "/api/projects/coverage?project=/definitely/not/here",
        &[],
        None,
    );
    assert_eq!(ghost.status, 200, "{}", ghost.text());
    let ghost_body = ghost.json();
    assert_eq!(ghost_body["coverage"]["total_significant"], 0);
    assert_eq!(ghost_body["coverage"]["coverage_pct"], 100);
    assert_eq!(ghost_body["gaps"], json!([]));
    assert_eq!(ghost_body["unknown"], json!([]));
}

#[test]
fn full_stats_returns_sections_with_cache_control_no_store() {
    let daemon = ready_daemon();
    let root = daemon.root_str();

    let response = daemon.request(
        "GET",
        &project_query("/api/projects/full-stats", &root),
        &[],
        None,
    );
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(response.content_type(), "application/json");
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let body = response.json();
    assert_eq!(body["project"], root);
    assert!(body["generated_at"].as_str().unwrap().ends_with('Z'));

    let index = &body["index"];
    assert!(index["files"].as_i64().unwrap() >= 2);
    assert!(index["symbols"].as_i64().unwrap() >= 4);
    assert!(index["edges"].is_number());
    assert!(index["resolution_tiers"].is_object());
    assert!(index["last_indexed"].as_str().unwrap().ends_with('Z'));
    assert!(
        index["dependency_coverage_pct"].is_number() || index["dependency_coverage_pct"].is_null()
    );

    assert_eq!(body["tools"]["window_ms"], 86_400_000);
    assert_eq!(body["tools"]["total_calls"], 0);
    assert_eq!(body["tools"]["per_tool"], json!([]));

    assert_eq!(body["decisions"]["total"], 0);
    assert_eq!(body["decisions"]["by_type"], json!({}));
    assert_eq!(body["decisions"]["confidence_histogram"], Value::Null);
    assert_eq!(body["decisions"]["top_linked"], json!([]));

    let perf = &body["performance"];
    assert_eq!(perf["embedding_cache_hit_rate"], Value::Null);
    assert_eq!(perf["search_latency_p50_ms"], Value::Null);
    assert_eq!(perf["search_latency_p95_ms"], Value::Null);
    assert!(perf["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|note| note == "embedding_cache_hit_rate is not recorded yet (TODO)"));
    assert!(
        perf["indexer_throughput_files_per_sec"].is_number()
            || perf["indexer_throughput_files_per_sec"].is_null()
    );

    assert_eq!(body["subprojects"]["count"], 0);
    assert_eq!(body["subprojects"]["items"], json!([]));

    let quality = &body["quality"];
    assert!(quality["dead_exports"].is_number() || quality["dead_exports"].is_null());
    assert!(quality["untested_symbols"].is_number() || quality["untested_symbols"].is_null());
    assert!(quality["complexity_hotspots"].is_array());

    let content = &body["content"];
    let languages = content["languages"].as_array().unwrap();
    assert!(!languages.is_empty());
    assert!(languages
        .iter()
        .any(|lang| lang["language"] == "typescript" && lang["files"].as_i64().unwrap() >= 2));
    assert!(!content["largest_files"].as_array().unwrap().is_empty());
    assert!(content["frameworks"].is_array());

    // Second call inside the 30s cache window returns the same generated_at.
    let cached = daemon.request(
        "GET",
        &project_query("/api/projects/full-stats", &root),
        &[],
        None,
    );
    assert_eq!(cached.status, 200);
    let cached_body = cached.json();
    assert_eq!(cached_body["generated_at"], body["generated_at"]);
}

#[test]
fn analysis_routes_reject_non_get_methods_and_unknown_paths() {
    let daemon = ready_daemon();
    let root = daemon.root_str();
    let target = project_query("/api/projects/stats", &root);
    let response = daemon.request("POST", &target, &[], Some(b"{}"));
    assert_eq!(response.status, 404, "{}", response.text());
    let response = daemon.request("DELETE", &target, &[], None);
    assert_eq!(response.status, 404);
}
