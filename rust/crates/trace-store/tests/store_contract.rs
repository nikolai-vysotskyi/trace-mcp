// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Contract tests for the SQLite store: schema v37 compatibility, WAL, FTS5
//! search, persistence and edge bookkeeping.

use trace_core::{EdgeSpec, ExtractedFile, ExtractedSymbol, Language, NodeRef, SCHEMA_VERSION};
use trace_store::{SearchFilter, Store};

fn symbol(path: &str, name: &str, kind: &str, parent: Option<usize>, line: i64) -> ExtractedSymbol {
    let fqn = match parent {
        Some(_) => format!("AuthService.{name}"),
        None => name.to_string(),
    };
    ExtractedSymbol::new(
        path,
        name,
        kind,
        Some(fqn),
        parent,
        Some(format!("{kind} {name}()")),
        (line * 100) as usize,
        (line * 100 + 50) as usize,
        line,
        line,
    )
}

fn file_with(path: &str, symbols: Vec<ExtractedSymbol>, hash: &str) -> ExtractedFile {
    ExtractedFile {
        path: path.to_string(),
        language: Language::TypeScript,
        content_hash: hash.to_string(),
        byte_length: 1024,
        symbols,
        calls: Vec::new(),
        imports: Vec::new(),
    }
}

#[test]
fn open_creates_wal_database_with_v38_schema() {
    let tmp = trace_testkit::TempDir::new("store-wal");
    let store = Store::open(tmp.db_path()).unwrap();

    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    let journal_mode: String = store
        .connection()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_lowercase(), "wal");
    let foreign_keys: i64 = store
        .connection()
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(foreign_keys, 1);

    let stats = store.stats().unwrap();
    assert_eq!(stats.files, 0);
    assert_eq!(stats.symbols, 0);
    assert_eq!(stats.edges, 0);
    assert_eq!(stats.schema_version, 38);
}

#[test]
fn persists_symbols_and_searches_via_fts_and_fallback() {
    let store = Store::open_in_memory().unwrap();
    let extracted = file_with(
        "src/auth.ts",
        vec![
            symbol("src/auth.ts", "AuthService", "class", None, 1),
            symbol("src/auth.ts", "login", "method", Some(0), 5),
            symbol("src/auth.ts", "formatEmail", "function", None, 20),
        ],
        "hash-1",
    );
    let persisted = store
        .persist_extracted_file(&extracted, Some(1000))
        .unwrap();
    assert_eq!(persisted.symbol_db_ids.len(), 3);

    let file = store.get_file_by_path("src/auth.ts").unwrap().unwrap();
    assert_eq!(file.language.as_deref(), Some("typescript"));
    assert_eq!(file.content_hash.as_deref(), Some("hash-1"));

    // get_outline ordering: line_start ascending, parent_id linked.
    let symbols = store.get_symbols_by_file(file.id).unwrap();
    let names: Vec<&str> = symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["AuthService", "login", "formatEmail"]);
    let login = symbols.iter().find(|s| s.name == "login").unwrap();
    let class = symbols.iter().find(|s| s.name == "AuthService").unwrap();
    assert_eq!(login.parent_id, Some(class.id));

    // FTS5 token match.
    let outcome = store
        .search_symbols("login", &SearchFilter::default(), 20, 0)
        .unwrap();
    assert_eq!(outcome.total, 1);
    assert_eq!(
        outcome.hits[0].symbol.symbol_id,
        "src/auth.ts::login#method"
    );
    assert_eq!(outcome.hits[0].file.path, "src/auth.ts");
    assert!(outcome.hits[0].score > 0.0);

    // Substring that FTS tokenization does not match falls back to LIKE.
    let outcome = store
        .search_symbols("formatE", &SearchFilter::default(), 20, 0)
        .unwrap();
    assert_eq!(outcome.total, 1);
    assert_eq!(outcome.hits[0].symbol.name, "formatEmail");

    // Filters: kind, language, file pattern (LIKE wildcards).
    let filter = SearchFilter {
        kind: Some("method".into()),
        language: Some("typescript".into()),
        file_pattern: Some("src/%.ts".into()),
    };
    let outcome = store.search_symbols("login", &filter, 20, 0).unwrap();
    assert_eq!(outcome.total, 1);
    let filter = SearchFilter {
        kind: Some("class".into()),
        ..Default::default()
    };
    assert_eq!(
        store.search_symbols("login", &filter, 20, 0).unwrap().total,
        0
    );

    // Lookup helpers.
    assert!(store
        .get_symbol_by_symbol_id("src/auth.ts::AuthService#class")
        .unwrap()
        .is_some());
    assert_eq!(
        store
            .find_symbols_by_fqn("AuthService.login")
            .unwrap()
            .len(),
        1
    );
    let by_prefix = store
        .find_symbols_by_symbol_prefix("src/auth.ts::AuthService")
        .unwrap();
    assert_eq!(by_prefix.len(), 1);
    assert_eq!(by_prefix[0].name, "AuthService");

    // Pagination: "AuthService" matches the class (name) and login (fqn).
    let page = store
        .search_symbols("AuthService", &SearchFilter::default(), 1, 1)
        .unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.total, 2);
}

#[test]
fn replaces_symbols_and_preserves_edges_on_retained_nodes() {
    let store = Store::open_in_memory().unwrap();

    let file_a = file_with(
        "src/a.ts",
        vec![
            symbol("src/a.ts", "alpha", "function", None, 1),
            symbol("src/a.ts", "beta", "function", None, 5),
        ],
        "hash-a1",
    );
    store.persist_extracted_file(&file_a, None).unwrap();

    let file_b = file_with(
        "src/b.ts",
        vec![symbol("src/b.ts", "caller", "function", None, 1)],
        "hash-b1",
    );
    store.persist_extracted_file(&file_b, None).unwrap();

    // caller → alpha and caller → beta.
    let alpha = EdgeSpec::new(
        NodeRef::Symbol("src/b.ts::caller#function".into()),
        NodeRef::Symbol("src/a.ts::alpha#function".into()),
        "calls",
    );
    let beta = EdgeSpec::new(
        NodeRef::Symbol("src/b.ts::caller#function".into()),
        NodeRef::Symbol("src/a.ts::beta#function".into()),
        "calls",
    );
    assert!(store.insert_edge(&alpha).unwrap());
    assert!(!store.insert_edge(&alpha).unwrap(), "duplicate ignored");
    assert!(store.insert_edge(&beta).unwrap());
    assert_eq!(store.stats().unwrap().edges, 2);

    // Re-persist a.ts: alpha retained, beta removed, gamma added.
    let file_a2 = file_with(
        "src/a.ts",
        vec![
            symbol("src/a.ts", "alpha", "function", None, 1),
            symbol("src/a.ts", "gamma", "function", None, 9),
        ],
        "hash-a2",
    );
    store.persist_extracted_file(&file_a2, None).unwrap();

    // Edge to retained alpha survives (node id preserved); edge to removed
    // beta cascades away with its node.
    assert_eq!(store.stats().unwrap().edges, 1);
    assert_eq!(
        store.edge_counts_by_type().unwrap(),
        vec![("calls".to_string(), 1)]
    );
    assert!(store
        .get_symbol_by_symbol_id("src/a.ts::beta#function")
        .unwrap()
        .is_none());
    assert!(store
        .get_symbol_by_symbol_id("src/a.ts::gamma#function")
        .unwrap()
        .is_some());

    // Retained symbol re-linked to its new DB id.
    let alpha_row = store
        .get_symbol_by_symbol_id("src/a.ts::alpha#function")
        .unwrap()
        .unwrap();
    let node_ref_symbol: String = store
        .connection()
        .query_row(
            "SELECT s.symbol_id FROM nodes n JOIN symbols s ON s.id = n.ref_id \
             WHERE n.node_type = 'symbol' AND n.ref_id = ?1",
            [alpha_row.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(node_ref_symbol, "src/a.ts::alpha#function");
}

#[test]
fn delete_file_removes_rows_nodes_and_edges() {
    let store = Store::open_in_memory().unwrap();
    let file_a = file_with(
        "src/a.ts",
        vec![symbol("src/a.ts", "alpha", "function", None, 1)],
        "hash-a",
    );
    let file_b = file_with(
        "src/b.ts",
        vec![symbol("src/b.ts", "caller", "function", None, 1)],
        "hash-b",
    );
    store.persist_extracted_file(&file_a, None).unwrap();
    store.persist_extracted_file(&file_b, None).unwrap();
    let edge = EdgeSpec::new(
        NodeRef::Symbol("src/b.ts::caller#function".into()),
        NodeRef::Symbol("src/a.ts::alpha#function".into()),
        "calls",
    );
    assert!(store.insert_edge(&edge).unwrap());
    assert_eq!(store.stats().unwrap().edges, 1);

    assert!(store.delete_file("src/a.ts").unwrap());
    assert!(
        !store.delete_file("src/a.ts").unwrap(),
        "second delete is a no-op"
    );

    assert!(store.get_file_by_path("src/a.ts").unwrap().is_none());
    assert!(store
        .get_symbol_by_symbol_id("src/a.ts::alpha#function")
        .unwrap()
        .is_none());
    assert_eq!(store.stats().unwrap().edges, 0, "incident edge cascaded");
    let dangling_symbol_nodes: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM nodes n WHERE n.node_type = 'symbol' \
             AND NOT EXISTS (SELECT 1 FROM symbols s WHERE s.id = n.ref_id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dangling_symbol_nodes, 0);
    let dangling_file_nodes: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM nodes n WHERE n.node_type = 'file' \
             AND NOT EXISTS (SELECT 1 FROM files f WHERE f.id = n.ref_id)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dangling_file_nodes, 0);
    // Surviving file's symbol still resolves.
    assert!(store
        .get_symbol_by_symbol_id("src/b.ts::caller#function")
        .unwrap()
        .is_some());
}

#[test]
fn delete_file_cleans_ts_entities_routes_and_associations_fk_safely() {
    // Simulates a DB populated by the TS indexer: entity tables, route rows
    // pointing at a controller symbol in another file, and ORM associations
    // whose target_model_id (no ON DELETE action) points at this file's model.
    let store = Store::open_in_memory().unwrap();
    let file_a = file_with(
        "src/a.ts",
        vec![symbol("src/a.ts", "controllerIndex", "function", None, 1)],
        "hash-a",
    );
    let file_b = file_with(
        "src/b.ts",
        vec![symbol("src/b.ts", "helper", "function", None, 1)],
        "hash-b",
    );
    store.persist_extracted_file(&file_a, None).unwrap();
    store.persist_extracted_file(&file_b, None).unwrap();
    let file_a_row = store.get_file_by_path("src/a.ts").unwrap().unwrap();
    let file_b_row = store.get_file_by_path("src/b.ts").unwrap().unwrap();
    let sym_a = store
        .get_symbol_by_symbol_id("src/a.ts::controllerIndex#function")
        .unwrap()
        .unwrap();
    let sym_b = store
        .get_symbol_by_symbol_id("src/b.ts::helper#function")
        .unwrap()
        .unwrap();

    let (model_a, model_b, route_cross, comp, mig, rn) = {
        let conn = store.connection();
        conn.execute(
            "INSERT INTO orm_models (file_id, name, orm) VALUES (?1, 'User', 'sequelize')",
            [file_a_row.id],
        )
        .unwrap();
        let model_a = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO orm_models (file_id, name, orm) VALUES (?1, 'Post', 'sequelize')",
            [file_b_row.id],
        )
        .unwrap();
        let model_b = conn.last_insert_rowid();
        // Association in B pointing at A's model (target_model_id must be nulled).
        conn.execute(
            "INSERT INTO orm_associations (source_model_id, target_model_id, kind, file_id) \
             VALUES (?1, ?2, 'belongsTo', ?3)",
            rusqlite::params![model_b, model_a, file_b_row.id],
        )
        .unwrap();
        // Association owned by file A (file_id FK, no cascade).
        conn.execute(
            "INSERT INTO orm_associations (source_model_id, target_model_id, kind, file_id) \
             VALUES (?1, ?2, 'hasMany', ?3)",
            rusqlite::params![model_a, model_b, file_a_row.id],
        )
        .unwrap();
        // Route lives in file B but its controller symbol is in file A.
        conn.execute(
            "INSERT INTO routes (method, uri, handler, controller_symbol_id, file_id) \
             VALUES ('GET', '/a', 'c@index', ?1, ?2)",
            rusqlite::params![sym_a.id, file_b_row.id],
        )
        .unwrap();
        let route_cross = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO routes (method, uri, handler, file_id) VALUES ('GET', '/owned', 'h', ?1)",
            [file_a_row.id],
        )
        .unwrap();
        // Entity rows owned by file A (cascade from files, nodes must be cleaned).
        conn.execute(
            "INSERT INTO components (file_id, name, kind, framework) \
             VALUES (?1, 'Button', 'component', 'vue')",
            [file_a_row.id],
        )
        .unwrap();
        let comp = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO migrations (file_id, table_name, operation) \
             VALUES (?1, 'users', 'create')",
            [file_a_row.id],
        )
        .unwrap();
        let mig = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO rn_screens (file_id, name) VALUES (?1, 'Home')",
            [file_a_row.id],
        )
        .unwrap();
        let rn = conn.last_insert_rowid();
        for (node_type, ref_id) in [
            ("symbol", sym_a.id),
            ("symbol", sym_b.id),
            ("file", file_a_row.id),
            ("file", file_b_row.id),
            ("route", route_cross),
            ("component", comp),
            ("migration", mig),
            ("orm_model", model_a),
            ("orm_model", model_b),
            ("rn_screen", rn),
        ] {
            conn.execute(
                "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)",
                rusqlite::params![node_type, ref_id],
            )
            .unwrap();
        }
        (model_a, model_b, route_cross, comp, mig, rn)
    };
    let _ = (route_cross, comp, mig, rn);

    // Must not raise FK violations on routes.controller_symbol_id /
    // orm_associations.target_model_id, and must clean entity nodes.
    assert!(store.delete_file("src/a.ts").unwrap());

    let count = |sql: &str| -> i64 { store.connection().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM files"), 1);
    assert!(store.get_file_by_path("src/a.ts").unwrap().is_none());
    assert!(store.get_file_by_path("src/b.ts").unwrap().is_some());

    // Routes: both the A-owned route and the cross-file controller route are gone.
    assert_eq!(count("SELECT COUNT(*) FROM routes"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM components"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM migrations"), 0);
    assert_eq!(count("SELECT COUNT(*) FROM rn_screens"), 0);

    // B's model survives; B's association survives with target_model_id NULL;
    // A-owned association is gone.
    assert_eq!(count("SELECT COUNT(*) FROM orm_models"), 1);
    let (source, target): (i64, Option<i64>) = store
        .connection()
        .query_row(
            "SELECT source_model_id, target_model_id FROM orm_associations",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(source, model_b);
    assert_eq!(target, None);
    assert_ne!(model_a, model_b);

    // Unified nodes: only B's file node, symbol node and orm_model node
    // remain; every node created for file A's symbols/entities is gone.
    assert_eq!(count("SELECT COUNT(*) FROM nodes"), 3);
    assert_eq!(
        count("SELECT COUNT(*) FROM nodes WHERE node_type IN ('route','component','migration','rn_screen')"),
        0
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM nodes WHERE node_type = 'orm_model'"),
        1
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM nodes WHERE node_type = 'symbol'"),
        1
    );
    assert_eq!(
        count("SELECT COUNT(*) FROM nodes WHERE node_type = 'file'"),
        1
    );
    assert_eq!(
        count(&format!(
            "SELECT COUNT(*) FROM nodes WHERE node_type = 'file' AND ref_id = {}",
            file_b_row.id
        )),
        1
    );
    assert_eq!(
        count(&format!(
            "SELECT COUNT(*) FROM nodes WHERE node_type = 'symbol' AND ref_id = {}",
            sym_b.id
        )),
        1
    );
    assert!(store
        .get_symbol_by_symbol_id("src/b.ts::helper#function")
        .unwrap()
        .is_some());
}

#[test]
fn persist_marks_pending_edge_resolution_and_clear_preserves_metadata() {
    let store = Store::open_in_memory().unwrap();
    let file = file_with(
        "src/a.ts",
        vec![symbol("src/a.ts", "alpha", "function", None, 1)],
        "hash-a",
    );
    store.persist_extracted_file(&file, None).unwrap();
    let row = store.get_file_by_path("src/a.ts").unwrap().unwrap();
    assert_eq!(
        row.metadata.as_deref(),
        Some("{\"needsEdgeResolution\":true}"),
        "persist must mark the file pending resolution in the same transaction"
    );

    // Other metadata keys written later must survive clearing the marker.
    store
        .connection()
        .execute(
            "UPDATE files SET metadata = json_set(metadata, '$.other', 'keep') \
             WHERE path = 'src/a.ts'",
            [],
        )
        .unwrap();
    assert_eq!(
        store
            .clear_edge_resolution_markers(&["src/a.ts".to_string()])
            .unwrap(),
        1
    );
    let row = store.get_file_by_path("src/a.ts").unwrap().unwrap();
    let meta = row.metadata.unwrap();
    assert!(!meta.contains("needsEdgeResolution"), "{meta}");
    assert!(meta.contains("keep"), "{meta}");
    // Clearing again is a no-op; a marker-only row becomes NULL.
    assert_eq!(
        store
            .clear_edge_resolution_markers(&["src/a.ts".to_string()])
            .unwrap(),
        0
    );
    let file2 = file_with(
        "src/b.ts",
        vec![symbol("src/b.ts", "beta", "function", None, 1)],
        "hash-b",
    );
    store.persist_extracted_file(&file2, None).unwrap();
    assert_eq!(
        store
            .clear_edge_resolution_markers(&["src/b.ts".to_string()])
            .unwrap(),
        1
    );
    assert!(store
        .get_file_by_path("src/b.ts")
        .unwrap()
        .unwrap()
        .metadata
        .is_none());
}

#[test]
fn rebuild_fts_recovers_index_after_manual_wipe() {
    let store = Store::open_in_memory().unwrap();
    let extracted = file_with(
        "src/a.ts",
        vec![symbol("src/a.ts", "needle", "function", None, 1)],
        "hash",
    );
    store.persist_extracted_file(&extracted, None).unwrap();
    assert_eq!(
        store
            .search_symbols("needle", &SearchFilter::default(), 10, 0)
            .unwrap()
            .total,
        1
    );
    store
        .connection()
        .execute_batch("INSERT INTO symbols_fts(symbols_fts) VALUES('delete-all');")
        .unwrap();
    let fts_count = |store: &Store| -> i64 {
        store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'needle'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(fts_count(&store), 0);
    store.rebuild_fts().unwrap();
    assert_eq!(fts_count(&store), 1);
    assert_eq!(
        store
            .search_symbols("needle", &SearchFilter::default(), 10, 0)
            .unwrap()
            .total,
        1
    );
}
