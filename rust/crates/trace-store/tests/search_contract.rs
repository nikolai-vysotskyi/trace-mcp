// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Contract tests for `trace_store::search`: FTS5 BM25 parity, markdown and
//! module-body guards, trigram fuzzy search, PageRank, outgoing traversal and
//! the batched lookup helpers used by the `search` tool.

use std::sync::Arc;

use trace_core::{EdgeSpec, ExtractedFile, ExtractedSymbol, Language, NodeRef};
use trace_store::search::{
    compute_pagerank, count_embeddings, escape_fts_query, file_pattern_to_like,
    files_for_text_search, fuzzy_search, get_files_by_ids, get_files_by_paths, get_node_ids_batch,
    get_repo_metadata, get_symbol_by_fqn, get_symbols_by_ids, get_symbols_by_symbol_ids,
    is_module_body_name, levenshtein, query_wants_module_bodies, search_fts, traverse_outgoing,
    FtsFilters, FuzzyFilters, FuzzyOptions,
};
use trace_store::Store;

fn sym(
    path: &str,
    name: &str,
    kind: &str,
    fqn: &str,
    line: i64,
    metadata: Option<&str>,
) -> ExtractedSymbol {
    let mut symbol = ExtractedSymbol::new(
        path,
        name,
        kind,
        Some(fqn.to_string()),
        None,
        Some(format!("{kind} {name}()")),
        (line * 100) as usize,
        (line * 100 + 50) as usize,
        line,
        line,
    );
    symbol.metadata = metadata.map(|m| serde_json::from_str(m).unwrap());
    symbol
}

fn file(path: &str, symbols: Vec<ExtractedSymbol>, hash: &str) -> ExtractedFile {
    ExtractedFile {
        path: path.to_string(),
        language: Language::TypeScript,
        content_hash: hash.to_string(),
        byte_length: 512,
        symbols,
        calls: Vec::new(),
        imports: Vec::new(),
    }
}

fn seeded_store() -> Store {
    let store = Store::open_in_memory().unwrap();
    store
        .persist_extracted_file(
            &file(
                "src/auth.ts",
                vec![
                    sym(
                        "src/auth.ts",
                        "AuthService",
                        "class",
                        "AuthService",
                        1,
                        Some(r#"{"implements":["TokenSource"],"decorators":["Injectable"]}"#),
                    ),
                    sym(
                        "src/auth.ts",
                        "login",
                        "method",
                        "AuthService.login",
                        5,
                        None,
                    ),
                    sym(
                        "src/auth.ts",
                        "formatEmail",
                        "function",
                        "formatEmail",
                        12,
                        None,
                    ),
                    sym(
                        "src/auth.ts",
                        "__module__auth",
                        "function",
                        "__module__auth",
                        20,
                        None,
                    ),
                ],
                "hash-auth",
            ),
            None,
        )
        .unwrap();
    store
        .persist_extracted_file(
            &file(
                "src/wrapper.ts",
                vec![sym(
                    "src/wrapper.ts",
                    "Wrapper",
                    "function",
                    "formatEmail",
                    1,
                    None,
                )],
                "hash-wrapper",
            ),
            None,
        )
        .unwrap();
    store
        .persist_extracted_file(
            &file(
                "docs/guide.md",
                vec![sym(
                    "docs/guide.md",
                    "Configuration",
                    "heading",
                    "Configuration",
                    1,
                    None,
                )],
                "hash-docs",
            ),
            None,
        )
        .unwrap();
    store
        .connection()
        .execute(
            "UPDATE files SET language = 'markdown' WHERE path = 'docs/guide.md'",
            [],
        )
        .unwrap();
    store
}

#[test]
fn escape_and_like_helpers_match_ts() {
    assert_eq!(escape_fts_query("login"), "\"login\"");
    assert_eq!(escape_fts_query("foo OR bar"), "\"foo\" \"bar\"");
    assert_eq!(escape_fts_query("  and  NOT  "), "");
    assert_eq!(escape_fts_query("a-b:c*d"), "\"a-b\" \"c\" \"d\"");
    assert_eq!(escape_fts_query(""), "");
    assert_eq!(file_pattern_to_like("src/auth.ts"), "%src/auth.ts%");
    assert_eq!(file_pattern_to_like("src/*.ts"), "src/%.ts");
    assert_eq!(file_pattern_to_like("src/?uth.ts"), "src/_uth.ts");
    assert!(is_module_body_name("__module__x"));
    assert!(!is_module_body_name("module"));
    assert!(query_wants_module_bodies("__module__ auth"));
    assert!(!query_wants_module_bodies("auth"));
}

#[test]
fn search_fts_matches_name_and_filters_and_guards() {
    let store = seeded_store();
    let conn = store.connection();

    // Exact token match.
    let results = search_fts(conn, "login", 20, 0, &FtsFilters::default()).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].symbol_id_str, "src/auth.ts::login#method");
    assert_eq!(results[0].kind, "method");
    assert!(results[0].rank < 0.0);

    // Name column (weight 10) outranks an FQN-only match (weight 5).
    let results = search_fts(conn, "formatEmail", 20, 0, &FtsFilters::default()).unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0].symbol_id_str,
        "src/auth.ts::formatEmail#function"
    );
    assert!(results[0].rank < results[1].rank);

    // Implicit AND after escaping `OR` (both terms must occur in the row).
    let results = search_fts(conn, "login OR AuthService", 20, 0, &FtsFilters::default()).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "login");

    // Filters: kind, language, plain and glob file_pattern.
    let results = search_fts(
        conn,
        "login",
        20,
        0,
        &FtsFilters {
            kind: Some("method".into()),
            language: Some("typescript".into()),
            file_pattern: Some("src/*.ts".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(results.len(), 1);
    let filtered = search_fts(
        conn,
        "login",
        20,
        0,
        &FtsFilters {
            kind: Some("function".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(filtered.is_empty());

    // Markdown guard: excluded by default, returned for markdown language/kind.
    let no_guard = search_fts(conn, "Configuration", 20, 0, &FtsFilters::default()).unwrap();
    assert_eq!(no_guard.len(), 1);
    let guarded = search_fts(
        conn,
        "Configuration",
        20,
        0,
        &FtsFilters {
            exclude_markdown: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(guarded.is_empty());
    let markdown_language = search_fts(
        conn,
        "Configuration",
        20,
        0,
        &FtsFilters {
            language: Some("markdown".into()),
            exclude_markdown: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(markdown_language.len(), 1);

    // Module-body guard.
    let module_query = search_fts(
        conn,
        "__module__",
        20,
        0,
        &FtsFilters {
            exclude_module_bodies: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(module_query.len(), 1);
    assert_eq!(module_query[0].name, "__module__auth");
    let excluded_module = search_fts(
        conn,
        "auth",
        20,
        0,
        &FtsFilters {
            exclude_module_bodies: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(excluded_module
        .iter()
        .all(|r| !r.name.starts_with("__module__")));
}

#[test]
fn fuzzy_search_uses_trigrams_levenshtein_and_short_query_fallback() {
    let store = Store::open_in_memory().unwrap();
    store
        .persist_extracted_file(
            &file(
                "src/tools.ts",
                vec![
                    sym(
                        "src/tools.ts",
                        "registerTool",
                        "function",
                        "registerTool",
                        1,
                        None,
                    ),
                    sym(
                        "src/tools.ts",
                        "ReportTool",
                        "function",
                        "ReportTool",
                        2,
                        None,
                    ),
                    sym("src/tools.ts", "sleep", "function", "sleep", 3, None),
                ],
                "hash-tools",
            ),
            None,
        )
        .unwrap();
    let conn = store.connection();

    assert_eq!(levenshtein("authservce", "authservice"), 1);
    assert_eq!(levenshtein("abc", "abc"), 0);

    // Trigram path catches a typo'd camelCase name.
    let matches = fuzzy_search(
        conn,
        "registTool",
        &FuzzyOptions {
            threshold: 0.3,
            max_edit_distance: 3,
            limit: 20,
            filters: FuzzyFilters::default(),
        },
    )
    .unwrap();
    assert!(matches.iter().any(|m| m.name == "registerTool"));
    let register = matches.iter().find(|m| m.name == "registerTool").unwrap();
    assert_eq!(
        register.symbol_id_str,
        "src/tools.ts::registerTool#function"
    );
    assert!(register.similarity > 0.0);
    assert!(register.edit_distance <= 3);

    // Tight threshold/edit distance pushes the hit out (near-miss territory).
    let strict = fuzzy_search(
        conn,
        "registTool",
        &FuzzyOptions {
            threshold: 0.9,
            max_edit_distance: 1,
            limit: 20,
            filters: FuzzyFilters::default(),
        },
    )
    .unwrap();
    assert!(strict.is_empty());

    // Queries shorter than 3 chars use the LIKE candidate probe.
    let short = fuzzy_search(
        conn,
        "sl",
        &FuzzyOptions {
            threshold: 0.0,
            max_edit_distance: 5,
            limit: 20,
            filters: FuzzyFilters::default(),
        },
    )
    .unwrap();
    assert!(short.iter().any(|m| m.name == "sleep"));

    // kind filter applies to the candidate query.
    let filtered = fuzzy_search(
        conn,
        "registTool",
        &FuzzyOptions {
            threshold: 0.0,
            max_edit_distance: 5,
            limit: 20,
            filters: FuzzyFilters {
                kind: Some("class".into()),
                ..Default::default()
            },
        },
    )
    .unwrap();
    assert!(filtered.is_empty());
}

#[test]
fn pagerank_and_outgoing_traversal_follow_edges() {
    let store = Store::open_in_memory().unwrap();
    store
        .persist_extracted_file(
            &file(
                "src/graph.ts",
                vec![
                    sym("src/graph.ts", "alpha", "function", "alpha", 1, None),
                    sym("src/graph.ts", "beta", "function", "beta", 2, None),
                    sym("src/graph.ts", "gamma", "function", "gamma", 3, None),
                ],
                "hash-graph",
            ),
            None,
        )
        .unwrap();
    store
        .insert_edge(&EdgeSpec::new(
            NodeRef::Symbol("src/graph.ts::alpha#function".into()),
            NodeRef::Symbol("src/graph.ts::beta#function".into()),
            "calls",
        ))
        .unwrap();
    store
        .insert_edge(&EdgeSpec::new(
            NodeRef::Symbol("src/graph.ts::beta#function".into()),
            NodeRef::Symbol("src/graph.ts::gamma#function".into()),
            "calls",
        ))
        .unwrap();
    let conn = store.connection();
    let ranks = compute_pagerank(conn, 20, 0.85).unwrap();
    assert_eq!(ranks.len(), 3);
    let sum: f64 = ranks.values().sum();
    assert!((sum - 1.0).abs() < 1e-6, "pagerank mass conserved: {sum}");
    assert!(ranks.values().all(|v| *v > 0.0));

    let nodes = traverse_outgoing(conn, "src/graph.ts::alpha#function", 1, 6).unwrap();
    let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    assert!(ids.contains(&"src/graph.ts::alpha#function"));
    assert!(ids.contains(&"src/graph.ts::beta#function"));
    assert!(!ids.contains(&"src/graph.ts::gamma#function"));
    let root = nodes.iter().find(|n| n.depth == 0).unwrap();
    assert_eq!(root.kind, "symbol");
    let child = nodes.iter().find(|n| n.depth == 1).unwrap();
    assert_eq!(child.name, "beta");
}

#[test]
fn pagerank_cache_is_validated_by_edge_count_and_parameters() {
    let store = Store::open_in_memory().unwrap();
    store
        .persist_extracted_file(
            &file(
                "src/graph.ts",
                vec![
                    sym("src/graph.ts", "alpha", "function", "alpha", 1, None),
                    sym("src/graph.ts", "beta", "function", "beta", 2, None),
                ],
                "hash-graph",
            ),
            None,
        )
        .unwrap();

    let first = store.cached_pagerank(20, 0.85).unwrap();
    let second = store.cached_pagerank(20, 0.85).unwrap();
    assert!(Arc::ptr_eq(&first, &second), "same edge count reuses cache");

    let different_iterations = store.cached_pagerank(10, 0.85).unwrap();
    assert!(!Arc::ptr_eq(&first, &different_iterations));
    let different_damping = store.cached_pagerank(20, 0.5).unwrap();
    assert!(!Arc::ptr_eq(&first, &different_damping));

    // Edge mutation changes the count and invalidates the memo.
    store
        .insert_edge(&EdgeSpec::new(
            NodeRef::Symbol("src/graph.ts::alpha#function".into()),
            NodeRef::Symbol("src/graph.ts::beta#function".into()),
            "calls",
        ))
        .unwrap();
    let after_edge = store.cached_pagerank(20, 0.85).unwrap();
    assert!(!Arc::ptr_eq(&first, &after_edge));
    assert!(after_edge.len() == 2);
    let after_edge_hit = store.cached_pagerank(20, 0.85).unwrap();
    assert!(Arc::ptr_eq(&after_edge, &after_edge_hit));

    store.invalidate_pagerank_cache();
    let after_invalidate = store.cached_pagerank(20, 0.85).unwrap();
    assert!(!Arc::ptr_eq(&after_edge, &after_invalidate));
}

#[test]
fn batched_helpers_resolve_rows_and_metadata() {
    let store = seeded_store();
    let conn = store.connection();

    let symbols = get_symbols_by_symbol_ids(
        conn,
        &[
            "src/auth.ts::AuthService#class".to_string(),
            "src/auth.ts::login#method".to_string(),
        ],
    )
    .unwrap();
    assert_eq!(symbols.len(), 2);
    let ids: Vec<i64> = symbols.values().map(|s| s.id).collect();
    let by_id = get_symbols_by_ids(conn, &ids).unwrap();
    assert_eq!(by_id.len(), 2);

    let files = get_files_by_ids(conn, &ids.iter().map(|_| 1).collect::<Vec<_>>()).unwrap();
    assert!(files.contains_key(&1));
    let by_path = get_files_by_paths(conn, &["src/auth.ts".to_string()]).unwrap();
    assert_eq!(by_path.len(), 1);

    // Unified nodes are created for symbols that participate in edges.
    store
        .insert_edge(&EdgeSpec::new(
            NodeRef::Symbol("src/auth.ts::login#method".into()),
            NodeRef::Symbol("src/auth.ts::AuthService#class".into()),
            "calls",
        ))
        .unwrap();
    let node_ids = get_node_ids_batch(conn, "symbol", &ids).unwrap();
    assert_eq!(node_ids.len(), 2);

    let auth = get_symbol_by_fqn(conn, "AuthService").unwrap().unwrap();
    assert_eq!(auth.symbol_id, "src/auth.ts::AuthService#class");
    assert!(auth.metadata.unwrap().contains("Injectable"));

    assert_eq!(count_embeddings(conn), 0);
    assert!(get_repo_metadata(conn, "index_head_sha").is_none());

    let text_files = files_for_text_search(conn, Some("typescript")).unwrap();
    assert!(text_files.iter().any(|f| f.path == "src/auth.ts"));
}

#[test]
fn pagerank_cache_invalidates_on_cross_connection_change_with_same_edge_count() {
    let tmp = trace_testkit::TempDir::new("pagerank-cross-conn");
    let db_path = tmp.db_path();
    let graph_file = || {
        file(
            "src/graph.ts",
            vec![
                sym("src/graph.ts", "alpha", "function", "alpha", 1, None),
                sym("src/graph.ts", "beta", "function", "beta", 2, None),
                sym("src/graph.ts", "gamma", "function", "gamma", 3, None),
            ],
            "hash-graph",
        )
    };

    let store = Store::open(&db_path).unwrap();
    store.persist_extracted_file(&graph_file(), None).unwrap();
    store
        .insert_edge(&EdgeSpec::new(
            NodeRef::Symbol("src/graph.ts::alpha#function".into()),
            NodeRef::Symbol("src/graph.ts::beta#function".into()),
            "calls",
        ))
        .unwrap();
    let warm = store.cached_pagerank(20, 0.85).unwrap();
    let warm_hit = store.cached_pagerank(20, 0.85).unwrap();
    assert!(Arc::ptr_eq(&warm, &warm_hit));

    // A second connection (like an in-process reindex/register_edit) replaces
    // the outgoing edge with one pointing at a different target. Total edge
    // count stays at one.
    let writer = Store::open(&db_path).unwrap();
    writer.persist_extracted_file(&graph_file(), None).unwrap();
    writer
        .insert_edge(&EdgeSpec::new(
            NodeRef::Symbol("src/graph.ts::alpha#function".into()),
            NodeRef::Symbol("src/graph.ts::gamma#function".into()),
            "calls",
        ))
        .unwrap();
    let edge_count: i64 = writer
        .connection()
        .query_row("SELECT COUNT(*) FROM edges", [], |row| row.get(0))
        .unwrap();
    assert_eq!(edge_count, 1);

    let refreshed = store.cached_pagerank(20, 0.85).unwrap();
    assert!(!Arc::ptr_eq(&warm, &refreshed));
    let expected = compute_pagerank(store.connection(), 20, 0.85).unwrap();
    assert_eq!(*refreshed, expected);
    assert_ne!(*refreshed, *warm);
}
