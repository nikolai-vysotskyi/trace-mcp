// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end indexing tests against the shared `fixtures/sample-repo`
//! (adjusted copy) — the fixture the vertical slice and contract snapshots
//! are recorded from.

use std::collections::HashMap;
use std::fs;

use trace_index::{index_repository, walk_repo, IndexOptions, WalkOptions};
use trace_store::Store;
use trace_testkit::{write_file, TempDir};

fn setup() -> (TempDir, IndexOptions) {
    let tmp = TempDir::from_fixture("index-fixture", "sample-repo");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    (tmp, options)
}

#[test]
fn cold_index_populates_files_symbols_edges_and_ignores_node_modules() {
    let (_tmp, options) = setup();
    let report = index_repository(&options).unwrap();

    assert_eq!(report.files_scanned, 7);
    assert_eq!(report.files_indexed, 7);
    assert_eq!(report.files_skipped, 0);
    assert_eq!(report.files_unsupported, 1, "README.md is unsupported");
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    assert_eq!(report.symbols_indexed, 39);
    assert_eq!(report.edges_calls, 16);
    assert_eq!(report.edges_imports, 3);
    assert_eq!(report.edges_inserted, 19);
    assert_eq!(report.errors, Vec::<String>::new());

    let store = Store::open(&options.db_path).unwrap();
    let stats = store.stats().unwrap();
    assert_eq!(stats.files, 7);
    assert_eq!(stats.symbols, 39);
    assert_eq!(stats.edges, 19);
    assert_eq!(stats.schema_version, 37);

    // Ignored dependency directory was not indexed.
    assert!(store
        .get_file_by_path("node_modules/dep/index.ts")
        .unwrap()
        .is_none());
    // PHP + TS + TSX + JS all indexed with canonical language values.
    let by_path: HashMap<String, String> = store
        .list_files()
        .unwrap()
        .into_iter()
        .map(|f| (f.path, f.language.unwrap_or_default()))
        .collect();
    assert_eq!(by_path["src/auth.ts"], "typescript");
    assert_eq!(by_path["src/utils/math.js"], "javascript");
    assert_eq!(by_path["src/ui/Button.tsx"], "tsx");
    assert_eq!(by_path["app/Models/User.php"], "php");

    // Edge types stored in the unified graph.
    let edge_counts = store.edge_counts_by_type().unwrap();
    assert_eq!(
        edge_counts,
        vec![("calls".to_string(), 16), ("imports".to_string(), 3),]
    );

    // Same-file call is ast_resolved; cross-file call is ast_inferred.
    let tiers: Vec<(String, String, String)> = store
        .connection()
        .prepare(
            "SELECT s1.symbol_id, s2.symbol_id, e.resolution_tier \
             FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN symbols s1 ON s1.id = n1.ref_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN symbols s2 ON s2.id = n2.ref_id \
             WHERE et.name = 'calls' ORDER BY s1.symbol_id, s2.symbol_id",
        )
        .unwrap()
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    let cross = tiers
        .iter()
        .find(|(a, b, _)| {
            a == "src/auth.ts::AuthService::login#method" && b == "src/token.ts::signToken#function"
        })
        .expect("login → signToken edge");
    assert_eq!(cross.2, "ast_inferred");

    let same = tiers
        .iter()
        .find(|(a, b, _)| {
            a == "src/token.ts::signToken#function" && b == "src/token.ts::createDigest#function"
        })
        .expect("signToken → createDigest edge");
    assert_eq!(same.2, "ast_resolved");

    // Relative import edges resolve to indexed files.
    let import_pairs: Vec<(String, String)> = store
        .connection()
        .prepare(
            "SELECT f1.path, f2.path FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN files f1 ON f1.id = n1.ref_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN files f2 ON f2.id = n2.ref_id \
             WHERE et.name = 'imports' ORDER BY f1.path, f2.path",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        import_pairs,
        vec![
            ("src/auth.ts".to_string(), "src/token.ts".to_string()),
            ("src/auth.ts".to_string(), "src/ui/Button.tsx".to_string()),
            ("src/auth.ts".to_string(), "src/utils/format.ts".to_string()),
        ]
    );

    // FTS5 search is populated by triggers during persist.
    let hits = store
        .search_symbols("login", &Default::default(), 10, 0)
        .unwrap();
    assert_eq!(hits.total, 1);
    assert_eq!(
        hits.hits[0].symbol.symbol_id,
        "src/auth.ts::AuthService::login#method"
    );
}

#[test]
fn second_run_is_a_zero_change_noop() {
    let (_tmp, options) = setup();
    let first = index_repository(&options).unwrap();
    assert_eq!(first.files_indexed, 7);
    assert_eq!(first.edges_inserted, 19);

    let second = index_repository(&options).unwrap();
    assert_eq!(second.files_scanned, 7);
    assert_eq!(second.files_indexed, 0);
    assert_eq!(second.files_skipped, 7);
    assert_eq!(second.symbols_indexed, 0);
    assert_eq!(second.edges_inserted, 0);
    assert_eq!(second.errors, Vec::<String>::new());

    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(store.stats().unwrap().symbols, 39);
    assert_eq!(store.stats().unwrap().edges, 19);
}

#[test]
fn incremental_change_reindexes_one_file_and_preserves_incoming_edges() {
    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    // Edit src/utils/format.ts: keep formatEmail, add a new function.
    let path = tmp.join("src/utils/format.ts");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        format!(
            "{original}\nexport function shortenEmail(email: string): string {{\n  return truncate(formatEmail(email), 12);\n}}\n"
        ),
    )
    .unwrap();

    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_scanned, 7);
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.files_skipped, 6);
    assert_eq!(report.symbols_indexed, 3);
    // New file has outgoing calls shortenEmail → truncate + formatEmail (2).
    assert_eq!(report.edges_calls, 2);
    assert_eq!(report.edges_imports, 0);

    let store = Store::open(&options.db_path).unwrap();
    let new_sym = store
        .get_symbol_by_symbol_id("src/utils/format.ts::shortenEmail#function")
        .unwrap()
        .expect("new symbol indexed");
    assert_eq!(new_sym.name, "shortenEmail");

    // Incoming edges from the unchanged src/auth.ts are preserved: both
    // normalizeEmail → formatEmail and login → formatEmail.
    let incoming: Vec<(String, String)> = store
        .connection()
        .prepare(
            "SELECT s1.symbol_id, s2.symbol_id FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN symbols s1 ON s1.id = n1.ref_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN symbols s2 ON s2.id = n2.ref_id \
             WHERE et.name = 'calls' AND s2.symbol_id = 'src/utils/format.ts::formatEmail#function' \
             ORDER BY s1.symbol_id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        incoming,
        vec![
            (
                "src/auth.ts::AuthService::login#method".to_string(),
                "src/utils/format.ts::formatEmail#function".to_string()
            ),
            (
                "src/auth.ts::normalizeEmail#function".to_string(),
                "src/utils/format.ts::formatEmail#function".to_string()
            ),
            (
                "src/utils/format.ts::shortenEmail#function".to_string(),
                "src/utils/format.ts::formatEmail#function".to_string()
            ),
        ]
    );

    // Import edge auth.ts → format.ts survived too (file node is stable).
    let import_exists: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN files f1 ON f1.id = n1.ref_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN files f2 ON f2.id = n2.ref_id \
             WHERE et.name = 'imports' AND f1.path = 'src/auth.ts' AND f2.path = 'src/utils/format.ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(import_exists, 1);
}

#[test]
fn removed_symbol_drops_its_edges() {
    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    // Remove the local `alpha` function from a small file and verify its node
    // and edges disappear on re-index.
    let path = tmp.join("src/utils/math.js");
    write_file(
        tmp.path(),
        "src/utils/math.js",
        "export function add(a, b) {\n  return a + b;\n}\n",
    );
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 1);

    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_symbol_by_symbol_id("src/utils/math.js::double#function")
        .unwrap()
        .is_none());
    // sumAll → add and double → add edges were deleted with the removed nodes.
    let math_edges: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN symbols s1 ON s1.id = n1.ref_id \
             WHERE et.name = 'calls' AND s1.symbol_id LIKE 'src/utils/math.js::%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(math_edges, 0);
    assert!(path.exists());
}

#[test]
fn force_reindex_rebuilds_all_files_and_edges() {
    let (_tmp, mut options) = setup();
    index_repository(&options).unwrap();

    options.force = true;
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 7);
    assert_eq!(report.files_skipped, 0);
    assert_eq!(report.symbols_indexed, 39);
    assert_eq!(report.edges_inserted, 19);

    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(store.stats().unwrap().symbols, 39);
    assert_eq!(store.stats().unwrap().edges, 19);
    // FTS not duplicated by force re-index (trigger delete/insert).
    assert_eq!(
        store
            .search_symbols("login", &Default::default(), 10, 0)
            .unwrap()
            .total,
        1
    );
}

#[test]
fn walker_respects_ignored_dirs_and_hidden_files() {
    let tmp = TempDir::from_fixture("walk-fixture", "sample-repo");
    write_file(
        tmp.path(),
        ".hidden/secret.ts",
        "export const secret = 1;\n",
    );
    write_file(tmp.path(), "target/debug/gen.ts", "export const gen = 1;\n");
    write_file(tmp.path(), "src/.dotfile.ts", "export const dot = 1;\n");

    let files = walk_repo(tmp.path(), &WalkOptions::default()).unwrap();
    let rels: Vec<&str> = files.iter().map(|f| f.relative_path.as_str()).collect();
    assert!(rels.contains(&"src/auth.ts"));
    assert!(!rels.iter().any(|p| p.starts_with(".hidden/")));
    assert!(!rels.iter().any(|p| p.starts_with("target/")));
    assert!(!rels.iter().any(|p| p.starts_with("node_modules/")));
    assert!(!rels.contains(&"src/.dotfile.ts"));

    // Options: extra ignored dir and size cap.
    let custom = WalkOptions {
        ignored_dirs: vec!["src".to_string()],
        max_file_bytes: 10,
    };
    let files = walk_repo(tmp.path(), &custom).unwrap();
    assert!(!files.iter().any(|f| f.relative_path.starts_with("src/")));
    assert!(files.iter().all(|f| f.size <= 10));
}

#[test]
fn missing_root_is_a_clear_error() {
    let tmp = TempDir::new("missing-root");
    let options = IndexOptions::new(tmp.join("nope"), tmp.join("x.db"));
    let err = index_repository(&options).unwrap_err();
    assert!(err.to_string().contains("does not exist"), "{err}");
}
