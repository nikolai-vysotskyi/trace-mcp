// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-A store completeness contract tests: v38 schema parity against the TS
//! fixture database, repository reads/writes on the shared fixture, heritage
//! materialization, upgrades, bulk FTS maintenance, stats/verify/repair and
//! the UTF-16 offset convention.

use std::fs;
use std::path::PathBuf;

use rusqlite::Connection;
use serde_json::json;

use trace_core::{EdgeSpec, ExtractedFile, ExtractedSymbol, Language, NodeRef, SCHEMA_VERSION};
use trace_store::offset::{slice_symbol_source, slice_utf16_source, utf8_byte_to_utf16_offset};
use trace_store::repositories::symbol_heritage::FIND_IMPLEMENTORS_SQL;
use trace_store::{
    disable_fts5_triggers, enable_fts5_triggers, ensure_fts5_triggers, repair_index, table_exists,
    verify_index, ActiveEmbedding, EnvVarInput, RawComponent, RawMigration, RawOrmModel, RawRoute,
    RawSymbol, RepairMode, Store, VerifyOptions, VerifyStatus, FTS_REBUILD_PENDING_KEY,
};
use trace_testkit::{fixture_path, TempDir};

fn copy_fixture(name: &str, tag: &str) -> (TempDir, PathBuf) {
    let tmp = TempDir::new(tag);
    let dst = tmp.db_path();
    let src = fixture_path(&format!("store/{name}"));
    fs::copy(&src, &dst)
        .unwrap_or_else(|e| panic!("copy {} to {}: {e}", src.display(), dst.display()));
    (tmp, dst)
}

fn read_expected_contract() -> serde_json::Value {
    let path = fixture_path("store/expected_contract.json");
    let raw = fs::read_to_string(&path).expect("read expected_contract.json");
    serde_json::from_str(&raw).expect("valid expected_contract.json")
}

fn schema_objects(conn: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut stmt = conn
        .prepare(
            "SELECT type, name, sql FROM sqlite_master \
             WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

#[test]
fn fresh_schema_matches_v38_fixture_and_contract() {
    let expected = read_expected_contract();
    let tmp = TempDir::new("wp-a-fresh-schema");
    let store = Store::open(tmp.db_path()).unwrap();

    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(store.schema_version().unwrap(), 38);

    // Persistent pragmas (fresh file before first table).
    let pragma = |name: &str| -> i64 {
        store
            .connection()
            .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(pragma("page_size"), 4096);
    assert_eq!(pragma("auto_vacuum"), 2);
    assert_eq!(pragma("foreign_keys"), 1);
    assert_eq!(pragma("cache_size"), -16384);
    assert_eq!(pragma("mmap_size"), 67108864);
    let journal_mode: String = store
        .connection()
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_lowercase(), "wal");

    // Object counts and names.
    let mut by_type: Vec<(String, i64)> = Vec::new();
    {
        let mut stmt = store
            .connection()
            .prepare("SELECT type, COUNT(*) FROM sqlite_master GROUP BY type ORDER BY type")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap();
        for row in rows {
            by_type.push(row.unwrap());
        }
    }
    let counts: serde_json::Map<String, serde_json::Value> =
        by_type.into_iter().map(|(k, v)| (k, json!(v))).collect();
    assert_eq!(
        counts,
        expected["schema"]["object_counts"]
            .as_object()
            .unwrap()
            .clone()
    );

    let triggers: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger' ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(json!(triggers), expected["schema"]["triggers"]);

    let virtual_tables: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' \
                 AND name IN ('symbols_fts','symbols_name_tri') ORDER BY name",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(json!(virtual_tables), expected["schema"]["virtual_tables"]);

    // Seed rows + schema_migrations 2..=38 like TS fresh init.
    let count = |sql: &str| -> i64 { store.connection().query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM node_types"), 8);
    assert_eq!(count("SELECT COUNT(*) FROM edge_types"), 201);
    assert_eq!(count("SELECT COUNT(*) FROM indexing_progress"), 3);
    assert_eq!(count("SELECT COUNT(*) FROM schema_migrations"), 37);
    assert_eq!(count("SELECT COUNT(*) FROM schema_meta"), 1);
    let versions: Vec<i64> = store
        .get_schema_migrations()
        .unwrap()
        .into_iter()
        .map(|m| m.version)
        .collect();
    assert_eq!(json!(versions), expected["schema"]["migration_versions"]);
    // Same ISO timestamp for all fresh migration rows.
    let applied: Vec<String> = store
        .get_schema_migrations()
        .unwrap()
        .into_iter()
        .map(|m| m.applied_at)
        .collect();
    assert!(applied.iter().all(|t| t.len() == 24 && t.ends_with('Z')));
    assert!(applied.windows(2).all(|w| w[0] == w[1]));

    // Lazy/optional objects remain absent on fresh init.
    assert!(!table_exists(store.connection(), "named_graph_snapshots").unwrap());
    assert!(!table_exists(store.connection(), "vec_symbol_embeddings").unwrap());
    assert!(!table_exists(store.connection(), "symbol_trigrams").unwrap());

    // Exact sqlite_master definitions match the TS-produced v38 fixture.
    let fixture_copy = {
        let (_tmp2, db) = copy_fixture("index-v38-schema.db", "wp-a-schema-fixture");
        let conn = Connection::open(&db).unwrap();
        let objects = schema_objects(&conn);
        let version: String = conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key='schema_version'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let migration_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |r| r.get(0))
            .unwrap();
        let seed_counts: (i64, i64, i64) = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM node_types), \
                 (SELECT COUNT(*) FROM edge_types), \
                 (SELECT COUNT(*) FROM indexing_progress)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let page_size: i64 = conn
            .query_row("PRAGMA page_size", [], |r| r.get(0))
            .unwrap();
        let auto_vacuum: i64 = conn
            .query_row("PRAGMA auto_vacuum", [], |r| r.get(0))
            .unwrap();
        drop(conn);
        oneshot::KeepAlive {
            objects,
            version,
            migration_rows,
            seed_counts,
            page_size,
            auto_vacuum,
        }
    };
    assert_eq!(fixture_copy.version, "38");
    assert_eq!(fixture_copy.migration_rows, 37);
    assert_eq!(fixture_copy.seed_counts, (8, 201, 3));
    assert_eq!(fixture_copy.page_size, 4096);
    assert_eq!(fixture_copy.auto_vacuum, 2);
    let fresh_objects = schema_objects(store.connection());
    assert_eq!(
        fresh_objects.len(),
        fixture_copy.objects.len(),
        "sqlite_master object count differs from fixture"
    );
    for (fresh, fixture) in fresh_objects.iter().zip(fixture_copy.objects.iter()) {
        assert_eq!(
            fresh, fixture,
            "sqlite_master definition differs for {} {}",
            fixture.0, fixture.1
        );
    }
    assert_eq!(expected["schema"]["pragmas"]["page_size"], json!(4096));
}

// Tiny holder to return fixture data after its TempDir drops inside the block.
mod oneshot {
    pub struct KeepAlive {
        pub objects: Vec<(String, String, Option<String>)>,
        pub version: String,
        pub migration_rows: i64,
        pub seed_counts: (i64, i64, i64),
        pub page_size: i64,
        pub auto_vacuum: i64,
    }
}

#[test]
fn shared_fixture_sample_reads_match_contract() {
    let expected = read_expected_contract();
    let (_tmp, db) = copy_fixture("index-v38-sample.db", "wp-a-sample-fixture");
    let store = Store::open(&db).unwrap();

    assert_eq!(store.schema_version().unwrap(), 38);
    assert_eq!(store.stats().unwrap().files, 2);
    assert_eq!(store.stats().unwrap().symbols, 6);
    assert_eq!(store.stats().unwrap().edges, 2);
    assert_eq!(
        serde_json::to_value(store.index_stats().unwrap()).unwrap(),
        expected["sample"]["index_stats"]
    );

    let routes = serde_json::to_value(store.get_all_routes().unwrap()).unwrap();
    assert_eq!(routes, expected["sample"]["routes"]);
    assert_eq!(
        serde_json::to_value(store.get_all_components().unwrap()).unwrap(),
        expected["sample"]["components"]
    );
    assert_eq!(
        serde_json::to_value(store.get_all_migrations().unwrap()).unwrap(),
        expected["sample"]["migrations"]
    );
    assert_eq!(
        serde_json::to_value(store.get_all_orm_models().unwrap()).unwrap(),
        expected["sample"]["orm_models"]
    );
    assert_eq!(
        serde_json::to_value(store.get_all_orm_associations(None).unwrap()).unwrap(),
        expected["sample"]["orm_associations"]
    );
    assert_eq!(
        serde_json::to_value(store.get_all_env_vars().unwrap()).unwrap(),
        expected["sample"]["env_vars"]
    );
    assert_eq!(
        serde_json::to_value(store.get_symbol_heritage_rows().unwrap()).unwrap(),
        expected["sample"]["symbol_heritage"]
    );

    let route = store
        .get_route_by_uri_and_method("/hello/:name", "GET")
        .unwrap()
        .unwrap();
    assert_eq!(route.name.as_deref(), Some("getHello"));
    let pattern = store
        .find_route_by_pattern("/hello/{name}", "get")
        .unwrap()
        .unwrap();
    assert_eq!(pattern.id, route.id);

    let component = store.get_component_by_name("HelloView").unwrap().unwrap();
    assert_eq!(component.framework, "vue");
    assert_eq!(component.emits.as_deref(), Some("[\"greet\"]"));

    assert_eq!(store.get_migrations_by_table("users").unwrap().len(), 1);
    let user = store.get_orm_model_by_name("User").unwrap().unwrap();
    assert_eq!(user.collection_or_table.as_deref(), Some("users"));
    assert_eq!(store.get_orm_models_by_orm("sequelize").unwrap().len(), 2);
    let assocs = store.get_orm_associations_by_model(user.id).unwrap();
    assert_eq!(assocs.len(), 1);
    assert_eq!(assocs[0].target_model_name.as_deref(), Some("Profile"));
    assert_eq!(store.get_all_orm_associations(Some(&[1])).unwrap().len(), 1);

    assert_eq!(store.get_env_vars_by_file(2).unwrap().len(), 1);
    assert_eq!(store.search_env_vars("API").unwrap().len(), 1);
    assert_eq!(store.search_env_vars("NOPE").unwrap().len(), 0);

    let implementors: Vec<(String, String)> = store
        .find_implementors("BaseGreeter")
        .unwrap()
        .into_iter()
        .map(|s| (s.symbol_id.clone(), s.file_path.clone()))
        .collect();
    assert_eq!(
        implementors,
        vec![(
            "src/sample.ts::Greeter#class".to_string(),
            "src/sample.ts".to_string()
        )]
    );
    assert_eq!(store.find_implementors("Named").unwrap().len(), 1);
    assert_eq!(store.get_symbols_with_heritage(None).unwrap().len(), 1);

    // Upgrade-invariance: opening the fixture must not have rewritten rows.
    assert_eq!(store.get_schema_migrations().unwrap().len(), 37);
}

#[test]
fn repository_writes_create_rows_nodes_and_json() {
    let store = Store::open_in_memory().unwrap();
    let file_id = store
        .insert_file(
            "routes/api.ts",
            Some("typescript"),
            Some("h1"),
            Some(512),
            None,
            Some(1_000),
        )
        .unwrap();
    assert!(store.get_node_id("file", file_id).unwrap().is_some());

    let controller_id = store
        .insert_symbol(
            file_id,
            RawSymbol {
                symbol_id: Some("routes/api.ts::getUser#function".into()),
                name: "getUser".into(),
                kind: "function".into(),
                byte_start: Some(0),
                byte_end: Some(20),
                ..Default::default()
            },
        )
        .unwrap();
    let route = RawRoute {
        method: "GET".into(),
        uri: "/users/{id}".into(),
        name: Some("getUser".into()),
        controller_symbol_id: Some(controller_id.to_string()),
        middleware: vec!["auth".into(), "audit".into()],
        metadata: Some(json!({"framework": "express"})),
        line: Some(10),
        ..Default::default()
    };
    let route_id = store.insert_route(file_id, &route).unwrap();
    let row = store.get_all_routes().unwrap().into_iter().next().unwrap();
    assert_eq!(row.id, route_id);
    assert_eq!(row.controller_symbol_id, Some(controller_id));
    assert_eq!(
        row.middleware.as_deref(),
        Some("{\"middleware\":[\"auth\",\"audit\"]}")
    );
    assert_eq!(row.metadata.as_deref(), Some("{\"framework\":\"express\"}"));
    assert!(store.get_node_id("route", route_id).unwrap().is_some());

    let ref_route = RawRoute {
        method: "POST".into(),
        uri: "/items".into(),
        controller_symbol_id: Some("Controllers\\ItemController@store".into()),
        middleware: vec!["web".into()],
        ..Default::default()
    };
    store.insert_route(file_id, &ref_route).unwrap();
    let stored = store
        .get_route_by_uri_and_method("/items", "POST")
        .unwrap()
        .unwrap();
    assert_eq!(stored.controller_symbol_id, None);
    assert_eq!(
        stored.middleware.as_deref(),
        Some(
            "{\"middleware\":[\"web\"],\"controllerRef\":\"Controllers\\\\ItemController@store\"}"
        )
    );
    store.update_route_uri(route_id, "/users/{userId}").unwrap();
    assert_eq!(
        store
            .find_route_by_pattern("/users/{userId}", "get")
            .unwrap()
            .unwrap()
            .id,
        route_id
    );

    let comp = RawComponent {
        name: "HelloView".into(),
        kind: "sfc".into(),
        props: Some(json!(["name"])),
        emits: Some(vec!["greet".into()]),
        slots: Some(vec!["default".into()]),
        composables: Some(vec![]),
        framework: "vue".into(),
    };
    let comp_id = store.insert_component(file_id, &comp).unwrap();
    let stored_comp = store.get_component_by_name("HelloView").unwrap().unwrap();
    assert_eq!(stored_comp.id, comp_id);
    assert_eq!(stored_comp.props.as_deref(), Some("[\"name\"]"));
    assert_eq!(stored_comp.composables.as_deref(), Some("[]"));
    assert!(store.get_node_id("component", comp_id).unwrap().is_some());
    assert_eq!(
        store.get_component_by_file_id(file_id).unwrap().unwrap().id,
        comp_id
    );

    let mig = RawMigration {
        table_name: "users".into(),
        operation: "create".into(),
        columns: Some(vec![json!({"name": "id", "type": "uuid"})]),
        indices: Some(vec![json!("users_pkey")]),
        timestamp: Some("2026-12-22T00:00:00.000Z".into()),
    };
    let mig_id = store.insert_migration(file_id, &mig).unwrap();
    assert!(store.get_node_id("migration", mig_id).unwrap().is_some());
    assert_eq!(store.get_migrations_by_table("users").unwrap().len(), 1);

    let model = RawOrmModel {
        name: "User".into(),
        orm: "sequelize".into(),
        collection_or_table: Some("users".into()),
        fields: Some(vec![json!({"name": "id", "type": "UUID"})]),
        options: Some(json!({"timestamps": true})),
        metadata: Some(json!({"exported": true})),
    };
    let user_id = store.insert_orm_model(file_id, &model).unwrap();
    let profile_id = store
        .insert_orm_model(file_id, &RawOrmModel::new("Profile", "sequelize"))
        .unwrap();
    assert!(store.get_node_id("orm_model", user_id).unwrap().is_some());
    let assoc_options = json!({"foreignKey": "userId"});
    let assoc_id = store
        .insert_orm_association(
            user_id,
            Some(profile_id),
            "Profile",
            "hasMany",
            Some(&assoc_options),
            Some(file_id),
            Some(20),
        )
        .unwrap();
    assert!(assoc_id > 0);
    let unresolved = store
        .insert_orm_association(profile_id, None, "User", "belongsTo", None, None, None)
        .unwrap();
    assert!(unresolved > 0);
    let assocs = store.get_all_orm_associations(Some(&[file_id])).unwrap();
    assert_eq!(assocs.len(), 2);

    let screen = trace_store::RawRnScreen {
        name: "Profile".into(),
        component_path: Some("ProfileScreen".into()),
        navigator_type: Some("stack".into()),
        deep_link: Some("user/:id".into()),
        metadata: Some(json!({"nativeModules": ["CameraModule"]})),
        ..Default::default()
    };
    let screen_id = store.insert_rn_screen(file_id, &screen).unwrap();
    assert!(store.get_node_id("rn_screen", screen_id).unwrap().is_some());
    assert_eq!(
        store
            .get_rn_screen_by_name("Profile")
            .unwrap()
            .unwrap()
            .component_path
            .as_deref(),
        Some("ProfileScreen")
    );

    let env = EnvVarInput {
        key: "API_URL".into(),
        value_type: "string".into(),
        value_format: Some("url".into()),
        comment: Some("public endpoint".into()),
        quoted: false,
        line: Some(1),
    };
    let env_id = store.insert_env_var(file_id, &env).unwrap();
    assert!(env_id > 0);
    let vars = store.get_env_vars_by_file(file_id).unwrap();
    assert_eq!(vars.len(), 1);
    assert_eq!(vars[0].key, "API_URL");
    assert_eq!(vars[0].quoted, 0);
    assert_eq!(store.search_env_vars("API").unwrap().len(), 1);
    store.delete_env_vars_by_file(file_id).unwrap();
    assert_eq!(store.get_env_vars_by_file(file_id).unwrap().len(), 0);

    // Deleting entities removes rows + polymorphic nodes and unresolves
    // associations pointing at this file's models.
    store.delete_entities_by_file(file_id).unwrap();
    assert_eq!(store.get_all_routes().unwrap().len(), 0);
    assert_eq!(store.get_all_components().unwrap().len(), 0);
    assert_eq!(store.get_all_migrations().unwrap().len(), 0);
    assert_eq!(store.get_all_orm_models().unwrap().len(), 0);
    assert_eq!(store.get_all_rn_screens().unwrap().len(), 0);
    let symbol_nodes: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE node_type IN ('route','component','migration','orm_model','rn_screen')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(symbol_nodes, 0);
}

#[test]
fn heritage_is_materialized_at_write_time_and_backfilled() {
    let store = Store::open_in_memory().unwrap();
    assert!(table_exists(store.connection(), "symbol_heritage").unwrap());

    // Query plan seeks idx_symbol_heritage_parent; no bare symbol scan.
    let plan: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare(&format!("EXPLAIN QUERY PLAN {FIND_IMPLEMENTORS_SQL}"))
            .unwrap();
        let rows = stmt
            .query_map(["Base"], |row| row.get::<_, String>(3))
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    let joined = plan.join(" | ");
    assert!(
        joined.contains("idx_symbol_heritage_parent"),
        "unexpected plan: {joined}"
    );
    assert!(
        !plan.iter().any(|line| line.starts_with("SCAN s")),
        "{joined}"
    );

    let file_id = store
        .insert_file("src/h.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    let insert = |name: &str, metadata: Option<serde_json::Value>| -> i64 {
        store
            .insert_symbol(
                file_id,
                RawSymbol {
                    symbol_id: Some(format!("src/h.ts::{name}#class")),
                    name: name.into(),
                    kind: "class".into(),
                    metadata,
                    ..Default::default()
                },
            )
            .unwrap()
    };
    insert("TsChild", Some(json!({"extends": "Base"})));
    insert(
        "PhpChild",
        Some(json!({"extends": ["Base"], "implements": ["IBase"]})),
    );
    insert("ScalarImpl", Some(json!({"implements": "IBase"})));
    insert("Unrelated", Some(json!({"extends": "Other"})));
    insert("Plain", None);

    let mut base: Vec<String> = store
        .find_implementors("Base")
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    base.sort();
    assert_eq!(base, vec!["PhpChild", "TsChild"]);
    let mut ibase: Vec<String> = store
        .find_implementors("IBase")
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();
    ibase.sort();
    assert_eq!(ibase, vec!["PhpChild", "ScalarImpl"]);
    assert!(store.find_implementors("Nope").unwrap().is_empty());
    assert_eq!(store.get_symbol_heritage_rows().unwrap().len(), 5);
    assert_eq!(store.get_symbols_with_heritage(None).unwrap().len(), 4);

    // Python bases are deliberately not materialized.
    let py_file = store
        .insert_file("src/h.py", Some("python"), None, None, None, None)
        .unwrap();
    store
        .insert_symbol(
            py_file,
            RawSymbol {
                symbol_id: Some("src/h.py::PyChild#class".into()),
                name: "PyChild".into(),
                kind: "class".into(),
                metadata: Some(json!({"bases": ["Base"]})),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store
        .find_implementors("Base")
        .unwrap()
        .iter()
        .all(|s| s.name != "PyChild"));
    assert_eq!(store.get_symbol_heritage_rows().unwrap().len(), 5);

    // Upsert that removes heritage clears stale rows (ON CONFLICT UPDATE path).
    let sym = RawSymbol {
        symbol_id: Some("src/h.ts::U#class".into()),
        name: "U".into(),
        kind: "class".into(),
        metadata: Some(json!({"extends": "Base"})),
        ..Default::default()
    };
    let u_id = store.insert_symbol(file_id, &sym).unwrap();
    assert!(store
        .find_implementors("Base")
        .unwrap()
        .iter()
        .any(|s| s.name == "U"));
    store
        .insert_symbol(
            file_id,
            RawSymbol {
                metadata: None,
                ..sym
            },
        )
        .unwrap();
    assert!(store
        .find_implementors("Base")
        .unwrap()
        .iter()
        .all(|s| s.name != "U"));
    // Row id is stable across the upsert.
    let row = store
        .get_symbol_by_symbol_id("src/h.ts::U#class")
        .unwrap()
        .unwrap();
    assert_eq!(row.id, u_id);

    // File delete cascades heritage rows.
    let delete_file = store
        .insert_file("src/d.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    store
        .insert_symbol(
            delete_file,
            RawSymbol {
                symbol_id: Some("src/d.ts::D#class".into()),
                name: "D".into(),
                kind: "class".into(),
                metadata: Some(json!({"implements": ["IBase"]})),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store
        .find_implementors("IBase")
        .unwrap()
        .iter()
        .any(|s| s.name == "D"));
    store.delete_file_by_id(delete_file).unwrap();
    assert!(store
        .find_implementors("IBase")
        .unwrap()
        .iter()
        .all(|s| s.name != "D"));

    // Batch insert resolves parents and materializes heritage too.
    let batch_file = store
        .insert_file("src/batch.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    let parent = RawSymbol {
        symbol_id: Some("src/batch.ts::Parent#class".into()),
        name: "Parent".into(),
        kind: "class".into(),
        metadata: Some(json!({"implements": ["Target"]})),
        ..Default::default()
    };
    let child = RawSymbol {
        symbol_id: Some("src/batch.ts::Child#method".into()),
        name: "Child".into(),
        kind: "method".into(),
        parent_symbol_id: Some("src/batch.ts::Parent#class".into()),
        ..Default::default()
    };
    let ids = store.insert_symbols(batch_file, &[parent, child]).unwrap();
    assert_eq!(ids.len(), 2);
    let child_row = store
        .get_symbol_by_symbol_id("src/batch.ts::Child#method")
        .unwrap()
        .unwrap();
    assert_eq!(child_row.parent_id, Some(ids[0]));
    assert_eq!(store.find_implementors("Target").unwrap().len(), 1);

    // Backfill from raw SQL rows (migration-34 shape), skipping corrupt JSON.
    let db = Connection::open_in_memory().unwrap();
    trace_store::init_schema(&db).unwrap();
    let raw_file: i64 = db
        .query_row(
            "INSERT INTO files (path, language, indexed_at) VALUES ('src/raw.ts','typescript',datetime('now')) RETURNING id",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let insert_raw = |symbol_id: &str, name: &str, metadata: Option<&str>| {
        db.execute(
            "INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end, metadata) \
             VALUES (?1, ?2, ?3, 'class', 0, 10, ?4)",
            rusqlite::params![raw_file, symbol_id, name, metadata],
        )
        .unwrap();
    };
    insert_raw("src/raw.ts::R1#class", "R1", Some("{\"extends\":\"Base\"}"));
    insert_raw(
        "src/raw.ts::R2#class",
        "R2",
        Some("{\"implements\":[\"IBase\"],\"extends\":[\"Base\"]}"),
    );
    insert_raw("src/raw.ts::R3#class", "R3", None);
    db.execute_batch(
        "DROP INDEX idx_symbols_has_heritage;\
         DROP INDEX idx_symbols_exported;\
         DROP INDEX idx_symbols_call_sites;\
         DROP INDEX idx_symbols_type_refs;\
         DROP INDEX idx_symbols_bases;",
    )
    .unwrap();
    insert_raw("src/raw.ts::R4#class", "R4", Some("{extends: \"Base\", "));
    let rows_before: i64 = db
        .query_row("SELECT COUNT(*) FROM symbol_heritage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows_before, 0);
    let count = trace_store::backfill_symbol_heritage(&db).unwrap();
    assert_eq!(count, 3);
    let total: i64 = db
        .query_row("SELECT COUNT(*) FROM symbol_heritage", [], |r| r.get(0))
        .unwrap();
    assert_eq!(total, 3);
    let corrupt: String = db
        .query_row("SELECT metadata FROM symbols WHERE name = 'R4'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(corrupt, "{extends: \"Base\", ");
}

#[test]
fn upgrade_from_v33_runs_migrations_33_through_38() {
    let tmp = TempDir::new("wp-a-upgrade");
    let db_path = tmp.db_path();
    {
        let store = Store::open(&db_path).unwrap();
        let file_id = store
            .insert_file(
                "src/app.ts",
                Some("typescript"),
                Some("hash"),
                Some(10),
                None,
                None,
            )
            .unwrap();
        store
            .insert_symbol(
                file_id,
                RawSymbol {
                    symbol_id: Some("src/app.ts::Existing#class".into()),
                    name: "Existing".into(),
                    kind: "class".into(),
                    byte_start: Some(0),
                    byte_end: Some(10),
                    ..Default::default()
                },
            )
            .unwrap();
        // Raw symbol with heritage metadata, inserted after dropping heritage
        // table below so migration 34 must backfill it.
        store
            .connection()
            .execute_batch(
                "INSERT INTO symbols (file_id, symbol_id, name, kind, byte_start, byte_end, metadata) \
                 VALUES (1, 'src/app.ts::Legacy#class', 'Legacy', 'class', 11, 20, \
                 '{\"extends\":[\"BaseLegacy\"],\"implements\":[\"ILegacy\"]}');\
                 INSERT INTO graph_snapshots (snapshot_type, data, created_at) \
                 VALUES ('coupling', '{}', datetime('now')), \
                        ('coupling_summary', '{}', datetime('now')), \
                        ('architecture', '{\"ok\":true}', datetime('now'));",
            )
            .unwrap();
        store
            .connection()
            .execute_batch(
                "DROP INDEX IF EXISTS idx_files_language;\
                 DROP INDEX IF EXISTS idx_routes_controller_symbol;\
                 DROP INDEX IF EXISTS idx_components_name;\
                 DROP INDEX IF EXISTS idx_components_file;\
                 DROP INDEX IF EXISTS idx_symbol_heritage_parent;\
                 DROP TABLE IF EXISTS symbol_heritage;\
                 UPDATE schema_meta SET value = '33' WHERE key = 'schema_version';\
                 DELETE FROM schema_migrations WHERE version > 33;",
            )
            .unwrap();
    }

    let store = Store::open(&db_path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 38);
    let versions: Vec<i64> = store
        .get_schema_migrations()
        .unwrap()
        .into_iter()
        .map(|m| m.version)
        .collect();
    assert_eq!(&versions[versions.len() - 5..], &[34, 35, 36, 37, 38]);
    assert_eq!(
        store
            .find_implementors("BaseLegacy")
            .unwrap()
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Legacy"]
    );
    assert_eq!(store.find_implementors("ILegacy").unwrap().len(), 1);
    assert!(table_exists(store.connection(), "symbols_name_tri").unwrap());
    for index in [
        "idx_files_language",
        "idx_routes_controller_symbol",
        "idx_components_name",
        "idx_components_file",
        "idx_symbols_file_line",
        "idx_symbols_parent",
        "idx_edges_resolved",
        "idx_symbols_call_sites",
        "idx_symbols_type_refs",
        "idx_symbols_bases",
    ] {
        let count: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                [index],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "missing index {index}");
    }
    // Migration 37 dropped coupling snapshots and preserved the rest.
    let snapshot_types: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare("SELECT snapshot_type FROM graph_snapshots ORDER BY snapshot_type")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(snapshot_types, vec!["architecture"]);
    // Triggers restored (edges + both FTS trios).
    let triggers: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 7);
}

#[test]
fn bulk_fts_toggle_rebuild_and_pending_repair() {
    let store = Store::open_in_memory().unwrap();
    let file_id = store
        .insert_file("src/a.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    store
        .insert_symbol(
            file_id,
            RawSymbol {
                symbol_id: Some("src/a.ts::firstSymbol#function".into()),
                name: "firstSymbol".into(),
                kind: "function".into(),
                byte_start: Some(0),
                byte_end: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        store
            .search_symbols("firstSymbol", &Default::default(), 10, 0)
            .unwrap()
            .total,
        1
    );

    // Drop both trigger families, bulk-insert a symbol without FTS sync.
    store.disable_fts5_triggers().unwrap();
    let triggers_after_disable: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger' ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(triggers_after_disable, vec!["edges_confidence_from_tier"]);
    store
        .set_repo_metadata(FTS_REBUILD_PENDING_KEY, "1")
        .unwrap();
    store
        .insert_symbol(
            file_id,
            RawSymbol {
                symbol_id: Some("src/a.ts::secondSymbol#function".into()),
                name: "secondSymbol".into(),
                kind: "function".into(),
                byte_start: Some(11),
                byte_end: Some(20),
                ..Default::default()
            },
        )
        .unwrap();
    // FTS search is stale (trigger dropped) and both indexes need rebuild.
    let search_stale = store
        .search_symbols("secondSymbol", &Default::default(), 10, 0)
        .unwrap();
    assert_eq!(search_stale.total, 1);
    assert!(search_stale.hits[0].symbol.name == "secondSymbol"); // LIKE fallback finds row

    // Reopen-style repair path: pending marker triggers rebuild + re-arm.
    assert!(store.repair_pending_fts_rebuild().unwrap());
    assert_eq!(
        store.get_repo_metadata(FTS_REBUILD_PENDING_KEY).unwrap(),
        None
    );
    let triggers: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 7);
    let fts_hit: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'secondSymbol'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_hit, 1);
    let tri_hit: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM symbols_name_tri WHERE symbols_name_tri MATCH 'second'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tri_hit, 1);

    // `with_bulk_fts` disables/builds/arms and clears marker even on error.
    let added = store
        .with_bulk_fts(|s| {
            s.insert_symbol(
                file_id,
                RawSymbol {
                    symbol_id: Some("src/a.ts::thirdSymbol#function".into()),
                    name: "thirdSymbol".into(),
                    kind: "function".into(),
                    byte_start: Some(21),
                    byte_end: Some(30),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    assert!(added > 0);
    assert_eq!(
        store.get_repo_metadata(FTS_REBUILD_PENDING_KEY).unwrap(),
        None
    );
    let fts_hit: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'thirdSymbol'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_hit, 1);

    let err = store
        .with_bulk_fts(|s| -> trace_core::Result<()> {
            s.insert_symbol(
                file_id,
                RawSymbol {
                    symbol_id: Some("src/a.ts::fourthSymbol#function".into()),
                    name: "fourthSymbol".into(),
                    kind: "function".into(),
                    ..Default::default()
                },
            )?;
            Err(trace_core::TraceError::InvalidInput("boom".into()))
        })
        .unwrap_err();
    assert!(err.to_string().contains("boom"));
    assert_eq!(
        store.get_repo_metadata(FTS_REBUILD_PENDING_KEY).unwrap(),
        None
    );
    let triggers: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 7);
    // The row committed inside the closure is searchable after the rebuild.
    let fts_hit: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'fourthSymbol'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_hit, 1);

    // Standalone free functions are usable on a raw connection too.
    assert!(!Store::should_use_bulk_fts(500));
    assert!(Store::should_use_bulk_fts(501));
    disable_fts5_triggers(store.connection()).unwrap();
    ensure_fts5_triggers(store.connection()).unwrap();
    enable_fts5_triggers(store.connection()).unwrap();
    let triggers: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 7);
}

#[test]
fn stats_verify_and_repair_helpers() {
    let store = Store::open_in_memory().unwrap();
    let file_id = store
        .insert_file(
            "src/app.ts",
            Some("typescript"),
            Some("h"),
            Some(100),
            Some("web"),
            Some(5),
        )
        .unwrap();
    let sym_id = store
        .insert_symbol(
            file_id,
            RawSymbol {
                symbol_id: Some("src/app.ts::handler#function".into()),
                name: "handler".into(),
                kind: "function".into(),
                byte_start: Some(0),
                byte_end: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    let _sym2_id = store
        .insert_symbol(
            file_id,
            RawSymbol {
                symbol_id: Some("src/app.ts::caller#function".into()),
                name: "caller".into(),
                kind: "function".into(),
                byte_start: Some(11),
                byte_end: Some(20),
                ..Default::default()
            },
        )
        .unwrap();
    let edge = EdgeSpec::new(
        NodeRef::Symbol("src/app.ts::caller#function".into()),
        NodeRef::Symbol("src/app.ts::handler#function".into()),
        "calls",
    );
    assert!(store.insert_edge(&edge).unwrap());

    store
        .insert_route(file_id, &RawRoute::new("GET", "/api/items"))
        .unwrap();
    store
        .insert_route(file_id, &RawRoute::new("MCP_TOOL", "trace://tool"))
        .unwrap();
    store
        .insert_route(file_id, &RawRoute::new("TEST_ROUTE", "/test"))
        .unwrap();
    store
        .insert_component(file_id, &RawComponent::new("Button", "component", "vue"))
        .unwrap();
    store
        .insert_migration(file_id, &RawMigration::new("users", "create"))
        .unwrap();

    let stats = store.index_stats().unwrap();
    assert_eq!(stats.total_files, 1);
    assert_eq!(stats.total_symbols, 2);
    assert_eq!(stats.total_edges, 1);
    assert_eq!(stats.total_routes, 1);
    assert_eq!(stats.total_resource_routes, 1);
    assert_eq!(stats.total_test_fixture_routes, 1);
    assert_eq!(stats.total_components, 1);
    assert_eq!(stats.total_migrations, 1);
    assert_eq!(stats.partial_files, 0);
    assert_eq!(stats.error_files, 0);

    // Verify clean index.
    let report = store.verify_index().unwrap();
    assert!(report.ok, "unexpected report: {report:?}");
    assert_eq!(report.status, VerifyStatus::Ok);
    let names: Vec<&str> = report.checks.iter().map(|c| c.name.as_str()).collect();
    for expected in [
        "sqlite_integrity",
        "foreign_keys",
        "required_tables",
        "fts_integrity",
        "trigram_fts_integrity",
        "embedding_dim",
        "orphan_embeddings",
        "index_truncation",
    ] {
        assert!(
            names.contains(&expected),
            "missing check {expected}: {names:?}"
        );
    }

    // Wrong-dimension + orphan embeddings => error + warnings.
    let bytes8 = vec![0u8; 8 * 4];
    store
        .connection()
        .execute(
            "INSERT INTO symbol_embeddings (symbol_id, embedding) VALUES (?1, ?2)",
            rusqlite::params![sym_id, bytes8],
        )
        .unwrap();
    store
        .connection()
        .execute(
            "INSERT OR REPLACE INTO embedding_meta (key, value) VALUES ('dim', '4')",
            [],
        )
        .unwrap();
    // Add an orphan with matching dim=4 (and a no-FK-path write) so only
    // orphan + dim-mismatch show.
    store
        .connection()
        .execute_batch("PRAGMA foreign_keys = OFF;")
        .unwrap();
    store
        .connection()
        .execute(
            "INSERT INTO symbol_embeddings (symbol_id, embedding) VALUES (9999, ?1)",
            rusqlite::params![vec![0u8; 4 * 4]],
        )
        .unwrap();
    store
        .connection()
        .execute_batch("PRAGMA foreign_keys = ON;")
        .unwrap();
    let report = verify_index(store.connection(), &VerifyOptions::default()).unwrap();
    assert!(!report.ok);
    assert_eq!(report.status, VerifyStatus::Error);
    let dim = report
        .checks
        .iter()
        .find(|c| c.name == "embedding_dim")
        .unwrap();
    assert_eq!(dim.status, VerifyStatus::Error);
    assert_eq!(dim.suggested_repair.as_deref(), Some("drop-vec"));
    assert_eq!(dim.count, Some(1));
    let orphan = report
        .checks
        .iter()
        .find(|c| c.name == "orphan_embeddings")
        .unwrap();
    assert_eq!(orphan.status, VerifyStatus::Warn);
    assert_eq!(orphan.suggested_repair.as_deref(), Some("drop-orphans"));
    assert_eq!(orphan.count, Some(1));

    // drop-orphans removes only the unreferenced row.
    let repaired = repair_index(store.connection(), RepairMode::DropOrphans).unwrap();
    assert!(repaired.ok);
    assert_eq!(repaired.mode, RepairMode::DropOrphans);
    assert_eq!(repaired.affected, 1);
    let remaining: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM symbol_embeddings", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 1);

    // Provider mismatch warning when active embedding provided.
    let report = verify_index(
        store.connection(),
        &VerifyOptions {
            active_embedding: Some(ActiveEmbedding {
                provider: "openai".into(),
                model: "text-embedding".into(),
            }),
            root: None,
        },
    )
    .unwrap();
    let provider_check = report
        .checks
        .iter()
        .find(|c| c.name == "embedding_provider_match")
        .unwrap();
    assert_eq!(provider_check.status, VerifyStatus::Ok); // no provider stamp -> legacy ok

    // missing_on_disk check.
    let tmp_root = TempDir::new("wp-a-missing-root");
    let report = verify_index(
        store.connection(),
        &VerifyOptions {
            active_embedding: None,
            root: Some(tmp_root.path().to_path_buf()),
        },
    )
    .unwrap();
    let missing = report
        .checks
        .iter()
        .find(|c| c.name == "missing_on_disk")
        .unwrap();
    assert_eq!(missing.status, VerifyStatus::Warn);
    assert_eq!(missing.count, Some(1));
    assert_eq!(missing.suggested_repair.as_deref(), Some("reindex --force"));

    // drop-vec removes both tables.
    let dropped = store.repair_index(RepairMode::DropVec).unwrap();
    assert!(dropped.ok);
    assert_eq!(dropped.affected, 1);
    assert!(!table_exists(store.connection(), "symbol_embeddings").unwrap());
    assert!(!table_exists(store.connection(), "embedding_meta").unwrap());

    // Rebuild-fts restores parity after manual delete-all and keeps columns.
    let before_cols: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare("PRAGMA table_info(symbols_fts)")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    store
        .connection()
        .execute_batch("INSERT INTO symbols_fts(symbols_fts) VALUES('delete-all');")
        .unwrap();
    // Wipe trigram rows too by dropping/recreating through a rebuild.
    let rebuilt = store.repair_index(RepairMode::RebuildFts).unwrap();
    assert!(rebuilt.ok);
    assert_eq!(rebuilt.mode, RepairMode::RebuildFts);
    assert_eq!(rebuilt.affected, 2);
    let after_cols: Vec<String> = {
        let mut stmt = store
            .connection()
            .prepare("PRAGMA table_info(symbols_fts)")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(before_cols, vec!["name", "fqn", "signature", "summary"]);
    assert_eq!(after_cols, before_cols);
    let fts_hit: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH 'handler'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts_hit, 1);
    let triggers: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 7);
    // repair mode parsing.
    assert_eq!(
        "drop-orphans".parse::<RepairMode>().unwrap(),
        RepairMode::DropOrphans
    );
    assert!("bogus".parse::<RepairMode>().is_err());
    assert_eq!(RepairMode::RebuildFts.to_string(), "rebuild-fts");

    // Error classifiers.
    assert!(trace_store::is_corrupt_db_error(
        "database disk image is malformed"
    ));
    assert!(trace_store::is_sqlite_busy_error("database is locked"));
    assert!(trace_store::is_foreign_key_violation(
        "FOREIGN KEY constraint failed"
    ));
    assert!(!trace_store::is_corrupt_db_error("other error"));

    // Free-page reclamation is a safe no-op on a tiny DB.
    assert_eq!(store.reclaim_free_pages(4096).unwrap(), 0);

    // New migration from a real SQLite temp file with existing ids for embedding_dim.
    let store2 = Store::open_in_memory().unwrap();
    let f2 = store2
        .insert_file("a.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    let s2 = store2
        .insert_symbol(
            f2,
            RawSymbol {
                symbol_id: Some("a.ts::foo#function".into()),
                name: "foo".into(),
                kind: "function".into(),
                byte_start: Some(0),
                byte_end: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    store2
        .connection()
        .execute(
            "INSERT INTO symbol_embeddings (symbol_id, embedding) VALUES (?1, ?2)",
            rusqlite::params![s2, vec![0u8; 8 * 4]],
        )
        .unwrap();
    // Insert 2 more distinct symbols for uniform rows, because PK is symbol_id.
    for index in 0..2 {
        let id = store2
            .insert_symbol(
                f2,
                RawSymbol {
                    symbol_id: Some(format!("a.ts::foo{index}#function")),
                    name: format!("foo{index}"),
                    kind: "function".into(),
                    byte_start: Some(0),
                    byte_end: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        store2
            .connection()
            .execute(
                "INSERT INTO symbol_embeddings (symbol_id, embedding) VALUES (?1, ?2)",
                rusqlite::params![id, vec![0u8; 8 * 4]],
            )
            .unwrap();
    }
    let report = store2.verify_index().unwrap();
    let dim = report
        .checks
        .iter()
        .find(|c| c.name == "embedding_dim")
        .unwrap();
    assert_eq!(dim.status, VerifyStatus::Ok);
    assert!(dim.detail.contains("Inferred dim=8"));
    let stored_dim: String = store2
        .connection()
        .query_row(
            "SELECT value FROM embedding_meta WHERE key='dim'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored_dim, "8");
}

#[test]
fn utf16_offset_convention_at_store_boundary_and_migration() {
    let source = "// café 😀\nexport function greet() {\n  return 'héllo';\n}\n";
    let start_byte = source.find("function").unwrap();
    let end_byte = source.find("{\n").unwrap() + 1;
    let expected_start_u16 = utf8_byte_to_utf16_offset(source, start_byte);
    let expected_end_u16 = utf8_byte_to_utf16_offset(source, end_byte);
    assert!(expected_start_u16 < start_byte);

    let store = Store::open_in_memory().unwrap();
    let extracted = ExtractedFile {
        path: "src/unicode.ts".into(),
        language: Language::TypeScript,
        content_hash: "hash-unicode".into(),
        byte_length: source.len(),
        symbols: vec![ExtractedSymbol::new(
            "src/unicode.ts",
            "greet",
            "function",
            Some("greet".into()),
            None,
            Some("function greet()".into()),
            start_byte,
            end_byte,
            2,
            2,
        )],
        calls: vec![],
        imports: vec![],
    };
    let persisted = store
        .persist_extracted_file_with_source(&extracted, source, None)
        .unwrap();
    assert_eq!(persisted.symbol_db_ids.len(), 1);
    let stored = store
        .get_symbol_by_symbol_id("src/unicode.ts::greet#function")
        .unwrap()
        .unwrap();
    assert_eq!(stored.byte_start, expected_start_u16 as i64);
    assert_eq!(stored.byte_end, expected_end_u16 as i64);
    assert!(stored.byte_start < start_byte as i64);
    assert_eq!(
        slice_utf16_source(source, stored.byte_start, stored.byte_end),
        "function greet() {"
    );
    assert_eq!(
        slice_symbol_source(source, stored.byte_start, stored.byte_end),
        "export function greet() {"
    );

    // Plain `persist_extracted_file` treats supplied offsets as UTF-16 already
    // (ASCII identity in all existing fixtures).
    let ascii = "function plain() {}";
    let ext_ascii = ExtractedFile {
        path: "src/plain.ts".into(),
        language: Language::TypeScript,
        content_hash: "hash-plain".into(),
        byte_length: ascii.len(),
        symbols: vec![ExtractedSymbol::new(
            "src/plain.ts",
            "plain",
            "function",
            Some("plain".into()),
            None,
            Some("function plain()".into()),
            0,
            ascii.len(),
            1,
            1,
        )],
        calls: vec![],
        imports: vec![],
    };
    store.persist_extracted_file(&ext_ascii, None).unwrap();
    let plain = store
        .get_symbol_by_symbol_id("src/plain.ts::plain#function")
        .unwrap()
        .unwrap();
    assert_eq!(plain.byte_start, 0);
    assert_eq!(plain.byte_end, ascii.len() as i64);

    // Migration for early Rust DBs that stored raw UTF-8 byte offsets.
    let root = TempDir::new("wp-a-offset-migration");
    fs::create_dir_all(root.path().join("src")).unwrap();
    fs::write(root.path().join("src/unicode.ts"), source).unwrap();
    let legacy = Store::open_in_memory().unwrap();
    let file_id = legacy
        .insert_file(
            "src/unicode.ts",
            Some("typescript"),
            Some("h"),
            None,
            None,
            None,
        )
        .unwrap();
    legacy
        .insert_symbol(
            file_id,
            RawSymbol {
                symbol_id: Some("src/unicode.ts::greet#function".into()),
                name: "greet".into(),
                kind: "function".into(),
                byte_start: Some(start_byte as i64),
                byte_end: Some(end_byte as i64),
                ..Default::default()
            },
        )
        .unwrap();
    let missing_file = legacy
        .insert_file(
            "src/missing.ts",
            Some("typescript"),
            Some("h2"),
            None,
            None,
            None,
        )
        .unwrap();
    legacy
        .insert_symbol(
            missing_file,
            RawSymbol {
                symbol_id: Some("src/missing.ts::x#function".into()),
                name: "x".into(),
                kind: "function".into(),
                byte_start: Some(5),
                byte_end: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    let report = legacy.migrate_utf8_offsets_to_utf16(root.path()).unwrap();
    assert_eq!(report.files_scanned, 2);
    assert_eq!(report.files_updated, 1);
    assert_eq!(report.symbols_updated, 1);
    assert_eq!(report.files_missing, 1);
    assert_eq!(report.errors.len(), 1);
    let migrated = legacy
        .get_symbol_by_symbol_id("src/unicode.ts::greet#function")
        .unwrap()
        .unwrap();
    assert_eq!(migrated.byte_start, expected_start_u16 as i64);
    assert_eq!(migrated.byte_end, expected_end_u16 as i64);
    let converted_marker = format!("{}{}", trace_store::OFFSET_MIGRATION_MARKER_PREFIX, file_id);
    let missing_marker = format!(
        "{}{}",
        trace_store::OFFSET_MIGRATION_MARKER_PREFIX,
        missing_file
    );
    assert_eq!(
        legacy
            .get_repo_metadata(&converted_marker)
            .unwrap()
            .as_deref(),
        Some("1")
    );
    assert!(legacy.get_repo_metadata(&missing_marker).unwrap().is_none());

    // Retrying after a missing-file report skips already-converted files.
    let report2 = legacy.migrate_utf8_offsets_to_utf16(root.path()).unwrap();
    assert_eq!(report2.files_scanned, 1);
    assert_eq!(report2.files_updated, 0);
    assert_eq!(report2.symbols_updated, 0);
    assert_eq!(report2.files_missing, 1);
    assert_eq!(report2.errors.len(), 1);
    let migrated_again = legacy
        .get_symbol_by_symbol_id("src/unicode.ts::greet#function")
        .unwrap()
        .unwrap();
    assert_eq!(migrated_again.byte_start, expected_start_u16 as i64);
    assert_eq!(migrated_again.byte_end, expected_end_u16 as i64);

    // Restoring the missing file lets the retry convert only that file.
    let missing_source = "// 😀😀 abcdefghij\n";
    fs::write(root.path().join("src/missing.ts"), missing_source).unwrap();
    let expected_missing_start = utf8_byte_to_utf16_offset(missing_source, 5) as i64;
    let expected_missing_end = utf8_byte_to_utf16_offset(missing_source, 10) as i64;
    assert_ne!(expected_missing_start, 5);
    assert_ne!(expected_missing_end, 10);
    let report3 = legacy.migrate_utf8_offsets_to_utf16(root.path()).unwrap();
    assert_eq!(report3.files_scanned, 1);
    assert_eq!(report3.files_updated, 1);
    assert_eq!(report3.symbols_updated, 1);
    assert_eq!(report3.files_missing, 0);
    assert!(report3.errors.is_empty());
    let migrated_missing = legacy
        .get_symbol_by_symbol_id("src/missing.ts::x#function")
        .unwrap()
        .unwrap();
    assert_eq!(migrated_missing.byte_start, expected_missing_start);
    assert_eq!(migrated_missing.byte_end, expected_missing_end);
    assert_eq!(
        legacy
            .get_repo_metadata(&missing_marker)
            .unwrap()
            .as_deref(),
        Some("1")
    );

    // Once every file is stamped, repeated runs are complete no-ops.
    let report4 = legacy.migrate_utf8_offsets_to_utf16(root.path()).unwrap();
    assert_eq!(report4.files_scanned, 0);
    assert_eq!(report4.files_updated, 0);
    assert_eq!(report4.symbols_updated, 0);
    assert_eq!(report4.files_missing, 0);
}

#[test]
fn resolve_file_mirrors_ts_normalization_and_absolute_rules() {
    let store = Store::open_in_memory().unwrap();
    let seed = |paths: &[&str]| {
        for path in paths {
            store
                .insert_file(path, Some("php"), None, None, None, None)
                .unwrap();
        }
    };
    let path_of = |path: &str| store.resolve_file(path).unwrap().map(|f| f.path);

    // Exact + normalized exact must win over ambiguous suffix candidates.
    seed(&["app/Models/City.php", "sub/app/Models/City.php"]);
    assert_eq!(
        path_of("app/Models/City.php").as_deref(),
        Some("app/Models/City.php")
    );
    assert_eq!(
        path_of("./app/Models/City.php").as_deref(),
        Some("app/Models/City.php")
    );
    assert_eq!(
        path_of("/app/Models/City.php").as_deref(),
        Some("app/Models/City.php")
    );

    // Unique suffix resolution.
    let unique = Store::open_in_memory().unwrap();
    unique
        .insert_file(
            "thewed-laravel/app/Http/Controllers/SitemapController.php",
            Some("php"),
            None,
            None,
            None,
            None,
        )
        .unwrap();
    unique
        .insert_file("other/Readme.php", Some("php"), None, None, None, None)
        .unwrap();
    assert_eq!(
        unique
            .resolve_file("app/Http/Controllers/SitemapController.php")
            .unwrap()
            .map(|f| f.path),
        Some("thewed-laravel/app/Http/Controllers/SitemapController.php".into())
    );
    assert_eq!(
        unique
            .resolve_file("/work/thewed-laravel/app/Http/Controllers/SitemapController.php")
            .unwrap()
            .map(|f| f.path),
        Some("thewed-laravel/app/Http/Controllers/SitemapController.php".into())
    );

    // Ambiguous suffixes are not guessed.
    let ambiguous = Store::open_in_memory().unwrap();
    for path in ["a/app/Models/City.php", "b/app/Models/City.php"] {
        ambiguous
            .insert_file(path, Some("php"), None, None, None, None)
            .unwrap();
    }
    assert!(ambiguous
        .resolve_file("app/Models/City.php")
        .unwrap()
        .is_none());

    // LIKE wildcards in the query stay literal.
    let wildcard = Store::open_in_memory().unwrap();
    for path in ["app/Models/City.php", "app/Models/Town.php"] {
        wildcard
            .insert_file(path, Some("php"), None, None, None, None)
            .unwrap();
    }
    assert!(wildcard.resolve_file("app/Models/%.php").unwrap().is_none());
    assert!(wildcard
        .resolve_file("app/Models/Cit_.php")
        .unwrap()
        .is_none());

    // Absolute paths walk tails longest-first, and Windows drive spellings
    // count as absolute.
    let absolute = Store::open_in_memory().unwrap();
    for path in ["src/auth.ts", "sub/src/auth.ts"] {
        absolute
            .insert_file(path, Some("typescript"), None, None, None, None)
            .unwrap();
    }
    assert_eq!(
        absolute
            .resolve_file("/proj/src/auth.ts")
            .unwrap()
            .map(|f| f.path),
        Some("src/auth.ts".into())
    );
    assert_eq!(
        absolute
            .resolve_file("/x/sub/src/auth.ts")
            .unwrap()
            .map(|f| f.path),
        Some("sub/src/auth.ts".into())
    );

    let windows = Store::open_in_memory().unwrap();
    windows
        .insert_file("src/foo.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    assert_eq!(
        windows
            .resolve_file("C:\\work\\src\\foo.ts")
            .unwrap()
            .map(|f| f.path),
        Some("src/foo.ts".into())
    );
    assert_eq!(
        windows
            .resolve_file("C:/work/src/foo.ts")
            .unwrap()
            .map(|f| f.path),
        Some("src/foo.ts".into())
    );
    assert_eq!(
        windows
            .resolve_file("\\work\\src\\foo.ts")
            .unwrap()
            .map(|f| f.path),
        Some("src/foo.ts".into())
    );
    assert!(windows
        .resolve_file("/proj/src/ghost.ts")
        .unwrap()
        .is_none());
}

#[test]
fn delete_symbols_by_file_cleans_vec_rows_for_multiple_symbols() {
    let store = Store::open_in_memory().unwrap();
    // Stub of the optional sqlite-vec virtual table (v37 DBs may carry it).
    store
        .connection()
        .execute_batch("CREATE TABLE vec_symbol_embeddings (symbol_id INTEGER PRIMARY KEY)")
        .unwrap();
    let file_a = store
        .insert_file("src/a.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    let file_b = store
        .insert_file("src/b.ts", Some("typescript"), None, None, None, None)
        .unwrap();
    let mut a_ids = Vec::new();
    for index in 0..3 {
        let id = store
            .insert_symbol(
                file_a,
                RawSymbol {
                    symbol_id: Some(format!("src/a.ts::fn{index}#function")),
                    name: format!("fn{index}"),
                    kind: "function".into(),
                    byte_start: Some(0),
                    byte_end: Some(10),
                    ..Default::default()
                },
            )
            .unwrap();
        a_ids.push(id);
    }
    let b_id = store
        .insert_symbol(
            file_b,
            RawSymbol {
                symbol_id: Some("src/b.ts::keep#function".into()),
                name: "keep".into(),
                kind: "function".into(),
                byte_start: Some(0),
                byte_end: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
    for id in a_ids.iter().chain(std::iter::once(&b_id)) {
        store
            .connection()
            .execute(
                "INSERT INTO vec_symbol_embeddings (symbol_id) VALUES (?1)",
                [id],
            )
            .unwrap();
    }

    store.delete_symbols_by_file(file_a).unwrap();

    let remaining: Vec<i64> = {
        let mut stmt = store
            .connection()
            .prepare("SELECT symbol_id FROM vec_symbol_embeddings ORDER BY symbol_id")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get(0)).unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    assert_eq!(remaining, vec![b_id]);
}
