// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! End-to-end indexing tests against the shared `fixtures/sample-repo`
//! (adjusted copy) — the fixture the vertical slice and contract snapshots
//! are recorded from.

use std::collections::HashMap;
use std::fs;

use trace_index::{index_paths, index_repository, walk_repo, IndexOptions, WalkOptions};
use trace_parse::ParserRegistry;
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

    assert_eq!(report.files_scanned, 8);
    assert_eq!(report.files_indexed, 8);
    assert_eq!(report.files_skipped, 0);
    assert_eq!(
        report.files_unsupported, 0,
        "README.md is indexed as markdown"
    );
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    assert_eq!(report.symbols_indexed, 42);
    assert_eq!(report.edges_calls, 16);
    assert_eq!(report.edges_imports, 3);
    assert_eq!(report.edges_inserted, 19);
    assert_eq!(report.errors, Vec::<String>::new());

    let store = Store::open(&options.db_path).unwrap();
    let stats = store.stats().unwrap();
    assert_eq!(stats.files, 8);
    assert_eq!(stats.symbols, 42);
    assert_eq!(stats.edges, 19);
    assert_eq!(stats.schema_version, 38);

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
    assert_eq!(first.files_indexed, 8);
    assert_eq!(first.edges_inserted, 19);

    let second = index_repository(&options).unwrap();
    assert_eq!(second.files_scanned, 8);
    assert_eq!(second.files_indexed, 0);
    assert_eq!(second.files_skipped, 8);
    assert_eq!(second.files_removed, 0);
    assert_eq!(second.symbols_indexed, 0);
    assert_eq!(second.edges_inserted, 0);
    assert_eq!(second.errors, Vec::<String>::new());

    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(store.stats().unwrap().symbols, 42);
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
    assert_eq!(report.files_scanned, 8);
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.files_skipped, 7);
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
    assert_eq!(report.files_indexed, 8);
    assert_eq!(report.files_skipped, 0);
    assert_eq!(report.symbols_indexed, 42);
    assert_eq!(report.edges_inserted, 19);

    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(store.stats().unwrap().symbols, 42);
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
        filter: None,
        cancel: None,
    };
    let files = walk_repo(tmp.path(), &custom).unwrap();
    assert!(!files.iter().any(|f| f.relative_path.starts_with("src/")));
    assert!(files.iter().all(|f| f.size <= 10));
}

#[test]
fn deleted_files_are_pruned_from_index() {
    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    // Delete src/auth.ts from disk and re-index without --force.
    fs::remove_file(tmp.join("src/auth.ts")).unwrap();
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_removed, 1);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, 7);
    assert_eq!(report.files_failed, 0);

    let store = Store::open(&options.db_path).unwrap();
    assert!(store.get_file_by_path("src/auth.ts").unwrap().is_none());
    assert!(store
        .get_symbol_by_symbol_id("src/auth.ts::AuthService::login#method")
        .unwrap()
        .is_none());
    let auth_symbols: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM symbols WHERE symbol_id LIKE 'src/auth.ts::%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(auth_symbols, 0);
    // auth.ts owned 8 outgoing `calls` edges and 3 `imports` edges.
    assert_eq!(store.stats().unwrap().edges, 19 - 11);
    assert_eq!(
        store
            .search_symbols("login", &Default::default(), 10, 0)
            .unwrap()
            .total,
        0
    );
    // No unified node rows are left dangling for the deleted file/symbols.
    let dangling: i64 = store
        .connection()
        .query_row(
            "SELECT (SELECT COUNT(*) FROM nodes n WHERE n.node_type = 'symbol' \
                      AND NOT EXISTS (SELECT 1 FROM symbols s WHERE s.id = n.ref_id)) \
                  + (SELECT COUNT(*) FROM nodes n WHERE n.node_type = 'file' \
                      AND NOT EXISTS (SELECT 1 FROM files f WHERE f.id = n.ref_id))",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dangling, 0);

    // Re-creating the file brings it back on the next run.
    write_file(
        tmp.path(),
        "src/auth.ts",
        "export function login(): string {\n  return 'ok';\n}\n",
    );
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_removed, 0);
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.files_skipped, 7);
}

#[test]
fn interrupted_run_recovers_edges_from_pending_marker() {
    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    // Simulate a process killed right after persisting src/auth.ts and before
    // edge resolution: persist rewrites the hash, removes outgoing symbol
    // edges, and stamps the pending-resolution marker.
    let src = fs::read_to_string(tmp.join("src/auth.ts")).unwrap();
    let parsed = ParserRegistry::new()
        .parse_file("src/auth.ts", &src)
        .unwrap()
        .unwrap();
    {
        let store = Store::open(&options.db_path).unwrap();
        store.persist_extracted_file(&parsed, None).unwrap();
        let file = store.get_file_by_path("src/auth.ts").unwrap().unwrap();
        assert!(file.metadata.unwrap().contains("needsEdgeResolution"));
        // 8 outgoing calls from auth.ts are gone; 3 import edges remain.
        assert_eq!(store.stats().unwrap().edges, 19 - 8);
    }

    // Next run must not skip auth.ts despite the unchanged content hash.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.files_skipped, 7);
    assert_eq!(report.edges_inserted, 11, "8 calls + 3 imports re-resolved");
    assert_eq!(report.edges_calls, 8);
    assert_eq!(report.edges_imports, 3);

    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(store.stats().unwrap().edges, 19);
    let file = store.get_file_by_path("src/auth.ts").unwrap().unwrap();
    assert!(
        !file
            .metadata
            .unwrap_or_default()
            .contains("needsEdgeResolution"),
        "marker cleared only after successful resolution"
    );

    // A subsequent zero-change run is a normal no-op again.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, 8);
}

#[cfg(unix)]
#[test]
fn incomplete_walk_skips_pruning() {
    use std::os::unix::fs::PermissionsExt;
    use trace_index::{walk_repo_report, WalkOptions};

    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    // Make an indexed subdirectory unreadable; a transient permission error
    // must not make its files look deleted.
    let locked = tmp.join("src/utils");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let walk = walk_repo_report(tmp.path(), &WalkOptions::default()).unwrap();
    let complete = walk.complete;
    let report = index_repository(&options).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    if complete {
        // Running with privileges that ignore directory permissions (root):
        // the trigger does not reproduce here.
        eprintln!("skipping incomplete-walk assertions: unreadable dir was still read");
        return;
    }
    assert_eq!(
        report.files_removed, 0,
        "incomplete walk must not prune files: {:?}",
        report.errors
    );
    assert!(
        report.errors.iter().any(|e| e.contains("walk incomplete")),
        "walk-incomplete diagnostics missing: {:?}",
        report.errors
    );
    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_file_by_path("src/utils/format.ts")
        .unwrap()
        .is_some());
    assert!(store
        .get_file_by_path("src/utils/math.js")
        .unwrap()
        .is_some());
    assert_eq!(store.stats().unwrap().files, 8);
    assert_eq!(store.stats().unwrap().edges, 19);

    // Once readable again, everything is unchanged: 0 removed, 8 skipped.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_removed, 0);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, 8);
}

#[test]
fn invalid_utf8_file_fails_cleanly_and_is_not_indexed() {
    let (tmp, options) = setup();
    fs::write(
        tmp.join("src/broken.ts"),
        b"export const bad = '\xff\xfe';\n",
    )
    .unwrap();

    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 1);
    assert_eq!(report.files_indexed, 8);
    assert!(
        report.errors.iter().any(|e| e.contains("invalid UTF-8")),
        "errors: {:?}",
        report.errors
    );
    let store = Store::open(&options.db_path).unwrap();
    assert!(store.get_file_by_path("src/broken.ts").unwrap().is_none());

    // Re-run fails the same file again instead of "indexing" a lossy hash.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 1);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, 8);
}

#[test]
fn missing_root_is_a_clear_error() {
    let tmp = TempDir::new("missing-root");
    let options = IndexOptions::new(tmp.join("nope"), tmp.join("x.db"));
    let err = index_repository(&options).unwrap_err();
    assert!(err.to_string().contains("does not exist"), "{err}");
    let err = index_paths(&options, &["src/app.ts".to_string()]).unwrap_err();
    assert!(err.to_string().contains("does not exist"), "{err}");
}

#[test]
fn index_paths_scans_only_the_dirty_file_and_matches_incremental_semantics() {
    let (tmp, options) = setup();
    let first = index_repository(&options).unwrap();
    assert_eq!(first.files_indexed, 8);

    // Unchanged dirty file: only that single path is hashed; the other 7 are
    // never read or scanned.
    let report = index_paths(&options, &["src/auth.ts".to_string()]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_skipped, 1);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_removed, 0);
    assert_eq!(report.errors, Vec::<String>::new());

    // Edit one file and pass its absolute path: only that file re-indexes,
    // matching the full-incremental edit result (and preserves incoming edges).
    let path = tmp.join("src/utils/format.ts");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        format!(
            "{original}\nexport function shortenEmail(email: string): string {{\n  return truncate(formatEmail(email), 12);\n}}\n"
        ),
    )
    .unwrap();
    let report = index_paths(&options, &[path.to_string_lossy().to_string()]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.files_skipped, 0);
    assert_eq!(report.symbols_indexed, 3);
    assert_eq!(report.edges_calls, 2);
    assert_eq!(report.edges_imports, 0);

    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_symbol_by_symbol_id("src/utils/format.ts::shortenEmail#function")
        .unwrap()
        .is_some());
    let incoming: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN symbols s2 ON s2.id = n2.ref_id \
             WHERE et.name = 'calls' AND s2.symbol_id = 'src/utils/format.ts::formatEmail#function'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(incoming, 3);
    assert_eq!(store.stats().unwrap().files, 8);

    // Repeat with no change: the dirty path is scanned and skipped.
    let report = index_paths(&options, &["src/utils/format.ts".to_string()]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_skipped, 1);
    assert_eq!(report.files_indexed, 0);
}

#[test]
fn index_paths_removes_only_missing_dirty_paths_and_ignores_escapes() {
    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    fs::remove_file(tmp.join("src/auth.ts")).unwrap();
    let report = index_paths(
        &options,
        &[
            "src/auth.ts".to_string(),
            "../escape.ts".to_string(),
            "src/never-indexed.ts".to_string(),
        ],
    )
    .unwrap();
    assert_eq!(report.files_removed, 1);
    assert_eq!(report.files_scanned, 0);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_failed, 0);

    let store = Store::open(&options.db_path).unwrap();
    assert!(store.get_file_by_path("src/auth.ts").unwrap().is_none());
    assert_eq!(store.stats().unwrap().files, 7);
    assert!(store
        .get_file_by_path("src/utils/format.ts")
        .unwrap()
        .is_some());

    // Dirty set with one deleted and one edited path in a single call.
    fs::remove_file(tmp.join("src/token.ts")).unwrap();
    let format_path = tmp.join("src/utils/format.ts");
    let original = fs::read_to_string(&format_path).unwrap();
    fs::write(
        &format_path,
        format!("{original}\nexport const extra = 1;\n"),
    )
    .unwrap();
    let report = index_paths(
        &options,
        &[
            "src/token.ts".to_string(),
            "src/utils/format.ts".to_string(),
        ],
    )
    .unwrap();
    assert_eq!(report.files_removed, 1);
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_indexed, 1);
    assert_eq!(
        Store::open(&options.db_path)
            .unwrap()
            .stats()
            .unwrap()
            .files,
        6
    );
}

fn comparable_report(report: &trace_index::IndexReport) -> serde_json::Value {
    let mut value = serde_json::to_value(report).unwrap();
    let object = value.as_object_mut().unwrap();
    object.remove("root");
    object.remove("db_path");
    object.remove("duration_ms");
    value
}

fn graph_dump(db_path: &std::path::Path) -> Vec<String> {
    let store = Store::open(db_path).unwrap();
    let conn = store.connection();
    let mut out = Vec::new();
    let queries = [
        "SELECT CAST(id AS TEXT) || '|' || path || '|' || COALESCE(language,'') || '|' || \
                COALESCE(content_hash,'') || '|' || COALESCE(CAST(byte_length AS TEXT),'') || '|' || \
                COALESCE(metadata,'') FROM files ORDER BY id",
        "SELECT CAST(s.id AS TEXT) || '|' || f.path || '|' || s.symbol_id || '|' || s.name || '|' || \
                s.kind || '|' || COALESCE(s.fqn,'') || '|' || COALESCE(s.signature,'') || '|' || \
                CAST(s.byte_start AS TEXT) || '|' || CAST(s.byte_end AS TEXT) || '|' || \
                COALESCE(CAST(s.line_start AS TEXT),'') || '|' || COALESCE(CAST(s.line_end AS TEXT),'') || '|' || \
                COALESCE(s.metadata,'') FROM symbols s JOIN files f ON f.id = s.file_id ORDER BY s.id",
        "SELECT CAST(n.id AS TEXT) || '|' || n.node_type || '|' || \
                COALESCE(f.path, s.symbol_id, '') FROM nodes n \
                LEFT JOIN files f ON n.node_type = 'file' AND f.id = n.ref_id \
                LEFT JOIN symbols s ON n.node_type = 'symbol' AND s.id = n.ref_id ORDER BY n.id",
        "SELECT CAST(e.id AS TEXT) || '|' || et.name || '|' || sn.node_type || '|' || \
                COALESCE(sf.path, ss.symbol_id, '') || '|' || tn.node_type || '|' || \
                COALESCE(tf.path, ts.symbol_id, '') || '|' || e.resolution_tier || '|' || \
                CAST(e.confidence AS TEXT) || '|' || COALESCE(e.metadata,'') FROM edges e \
                JOIN edge_types et ON et.id = e.edge_type_id \
                JOIN nodes sn ON sn.id = e.source_node_id \
                JOIN nodes tn ON tn.id = e.target_node_id \
                LEFT JOIN files sf ON sn.node_type = 'file' AND sf.id = sn.ref_id \
                LEFT JOIN symbols ss ON sn.node_type = 'symbol' AND ss.id = sn.ref_id \
                LEFT JOIN files tf ON tn.node_type = 'file' AND tf.id = tn.ref_id \
                LEFT JOIN symbols ts ON tn.node_type = 'symbol' AND ts.id = tn.ref_id ORDER BY e.id",
    ];
    for sql in queries {
        let mut stmt = conn.prepare(sql).unwrap();
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        out.extend(rows);
    }
    out
}

#[cfg(unix)]
#[test]
fn index_paths_accepts_symlinked_absolute_spelling() {
    use std::os::unix::fs::symlink;

    let (tmp, mut options) = setup();
    options.root = fs::canonicalize(tmp.path()).unwrap();
    index_repository(&options).unwrap();

    let holder = TempDir::new("symlink-holder");
    let alias = holder.path().join("repo-alias");
    symlink(tmp.path(), &alias).unwrap();

    let path = tmp.join("src/utils/format.ts");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{original}\nexport const viaAlias = 1;\n")).unwrap();

    let report = index_paths(
        &options,
        &[alias
            .join("src/utils/format.ts")
            .to_string_lossy()
            .to_string()],
    )
    .unwrap();
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_indexed, 1);
    assert_eq!(report.files_skipped, 0);
    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_symbol_by_symbol_id("src/utils/format.ts::viaAlias#variable")
        .unwrap()
        .is_some());
}

#[cfg(unix)]
#[test]
fn index_paths_rejects_symlinked_ancestor_directories() {
    use std::os::unix::fs::symlink;

    let (tmp, options) = setup();
    index_repository(&options).unwrap();

    // Symlinked directory pointing at another indexed directory inside root:
    // the aliased path must not create a duplicate file row.
    symlink(tmp.join("src/utils"), tmp.join("src/alias")).unwrap();
    let report = index_paths(&options, &["src/alias/format.ts".to_string()]).unwrap();
    assert_eq!(report.files_scanned, 0);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_removed, 0);
    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_file_by_path("src/alias/format.ts")
        .unwrap()
        .is_none());
    assert!(store
        .get_file_by_path("src/utils/format.ts")
        .unwrap()
        .is_some());

    // Symlinked directory pointing outside the project root must not let a
    // dirty path index external files.
    let external = TempDir::new("external-symlink-target");
    write_file(external.path(), "secret.ts", "export const secret = 1;\n");
    symlink(external.path(), tmp.join("src/external")).unwrap();
    let report = index_paths(&options, &["src/external/secret.ts".to_string()]).unwrap();
    assert_eq!(report.files_scanned, 0);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_removed, 0);
    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_file_by_path("src/external/secret.ts")
        .unwrap()
        .is_none());
    assert!(!store
        .list_files()
        .unwrap()
        .iter()
        .any(|file| file.path.ends_with("secret.ts")));
}

#[cfg(unix)]
#[test]
fn index_paths_preserves_rows_on_non_notfound_stat_errors() {
    use std::os::unix::fs::PermissionsExt;

    let (tmp, options) = setup();
    index_repository(&options).unwrap();
    let locked = tmp.join("src/utils");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let still_readable = fs::symlink_metadata(tmp.join("src/utils/format.ts")).is_ok();
    if still_readable {
        // Privileged run ignores directory permissions; the trigger cannot be
        // reproduced here (same guard as incomplete_walk_skips_pruning).
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let before = Store::open(&options.db_path).unwrap().stats().unwrap();
    let report = index_paths(&options, &["src/utils/format.ts".to_string()]).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(report.files_removed, 0);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_failed, 1);
    assert!(
        report.errors.iter().any(|e| e.contains("stat failed")),
        "errors: {:?}",
        report.errors
    );
    let store = Store::open(&options.db_path).unwrap();
    assert!(store
        .get_file_by_path("src/utils/format.ts")
        .unwrap()
        .is_some());
    let after = store.stats().unwrap();
    assert_eq!(after.files, before.files);
    assert_eq!(after.symbols, before.symbols);
    assert_eq!(after.edges, before.edges);

    // Once readable again, the unchanged file is a normal skipped dirty path.
    let report = index_paths(&options, &["src/utils/format.ts".to_string()]).unwrap();
    assert_eq!(report.files_scanned, 1);
    assert_eq!(report.files_skipped, 1);
    assert_eq!(report.files_failed, 0);
}

#[test]
fn parallel_index_many_files_matches_single_threaded() {
    let single = TempDir::new("parallel-many-single");
    let parallel = TempDir::new("parallel-many-multi");
    for tmp in [&single, &parallel] {
        write_file(tmp.path(), "package.json", "{\"name\":\"many\"}\n");
        for i in 0..64 {
            write_file(
                tmp.path(),
                &format!("src/mod_{i}.ts"),
                &format!(
                    "export function fn_{i}(value: number): number {{\n  return value + {i};\n}}\n"
                ),
            );
        }
    }
    let single_options = IndexOptions::new(single.path(), single.db_path()).threads(1);
    let parallel_options = IndexOptions::new(parallel.path(), parallel.db_path()).threads(4);
    let single_report = index_repository(&single_options).unwrap();
    let parallel_report = index_repository(&parallel_options).unwrap();
    assert_eq!(parallel_report.files_indexed, 64);
    assert_eq!(parallel_report.files_failed, 0);
    assert_eq!(
        comparable_report(&single_report),
        comparable_report(&parallel_report)
    );
    assert_eq!(
        graph_dump(&single.db_path()),
        graph_dump(&parallel.db_path())
    );
}

#[test]
fn parallel_and_single_threaded_index_produce_identical_reports_and_graphs() {
    let single = TempDir::from_fixture("parallel-single", "sample-repo");
    let parallel = TempDir::from_fixture("parallel-many", "sample-repo");
    let single_options = IndexOptions::new(single.path(), single.db_path()).threads(1);
    let parallel_options = IndexOptions::new(parallel.path(), parallel.db_path()).threads(4);

    let single_report = index_repository(&single_options).unwrap();
    let parallel_report = index_repository(&parallel_options).unwrap();
    assert_eq!(
        comparable_report(&single_report),
        comparable_report(&parallel_report)
    );
    assert_eq!(
        graph_dump(&single.db_path()),
        graph_dump(&parallel.db_path())
    );

    // Force reindex path too: deterministic DB and report under parallelism.
    let single_force = index_repository(&single_options.clone().force(true)).unwrap();
    let parallel_force = index_repository(&parallel_options.clone().force(true)).unwrap();
    assert_eq!(
        comparable_report(&single_force),
        comparable_report(&parallel_force)
    );
    assert_eq!(
        graph_dump(&single.db_path()),
        graph_dump(&parallel.db_path())
    );
}
