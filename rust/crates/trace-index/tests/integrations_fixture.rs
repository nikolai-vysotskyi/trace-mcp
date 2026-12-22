// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Graph-parity fixtures for WP-E framework integrations and import resolvers.
//!
//! Each fixture mirrors the corresponding TS integration plugin input shapes
//! (`src/indexer/plugins/integration/**`); the summary snapshot in
//! `fixtures/contracts/integrations_matrix.json` records the persisted routes,
//! components, ORM models/associations, framework roles and graph edges.

use std::collections::HashSet;

use serde_json::{json, Value};

use trace_index::index_repository;
use trace_index::resolvers::{self, parse_go_mod, GoResolver};
use trace_index::{IndexOptions, IndexReport};
use trace_store::Store;
use trace_testkit::{assert_contract_matches, TempDir};

fn run_fixture(name: &str) -> (TempDir, IndexReport, Store) {
    let tmp = TempDir::from_fixture(
        &format!("integrations-{name}"),
        &format!("integrations/{name}"),
    );
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).expect("index fixture");
    assert_eq!(
        report.files_failed, 0,
        "{name}: unexpected failures: {:?}",
        report.errors
    );
    let store = Store::open(tmp.db_path()).expect("open store");
    (tmp, report, store)
}

fn parse_json_opt(raw: Option<String>) -> Value {
    match raw {
        Some(text) => serde_json::from_str(&text).unwrap_or(Value::Null),
        None => Value::Null,
    }
}

fn fixture_summary(report: &IndexReport, store: &Store) -> Value {
    let conn = store.connection();

    let files: Vec<Value> = {
        let mut stmt = conn
            .prepare("SELECT path, language, framework_role FROM files ORDER BY path")
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .unwrap();
        rows.map(|r| {
            let (path, language, role) = r.unwrap();
            json!({ "path": path, "language": language, "framework_role": role })
        })
        .collect()
    };

    let routes: Vec<Value> = {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, r.method, r.uri, r.name, r.middleware, r.metadata, r.line \
                 FROM routes r JOIN files f ON f.id = r.file_id \
                 ORDER BY f.path, r.method, r.uri, r.name",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                ))
            })
            .unwrap();
        rows.map(|r| {
            let (file, method, uri, name, middleware, metadata, line) = r.unwrap();
            let parsed_mw = parse_json_opt(middleware);
            json!({
                "file": file,
                "method": method,
                "uri": uri,
                "name": name,
                "controller_ref": parsed_mw.get("controllerRef").cloned().unwrap_or(Value::Null),
                "middleware": parsed_mw.get("middleware").cloned().unwrap_or(json!([])),
                "metadata": parse_json_opt(metadata),
                "line": line,
            })
        })
        .collect()
    };

    let components: Vec<Value> = {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, c.name, c.kind, c.framework, c.props, c.emits, c.slots, c.composables \
                 FROM components c JOIN files f ON f.id = c.file_id \
                 ORDER BY f.path, c.name",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })
            .unwrap();
        rows.map(|r| {
            let (file, name, kind, framework, props, emits, slots, composables) = r.unwrap();
            json!({
                "file": file,
                "name": name,
                "kind": kind,
                "framework": framework,
                "props": parse_json_opt(props),
                "emits": parse_json_opt(emits),
                "slots": parse_json_opt(slots),
                "composables": parse_json_opt(composables),
            })
        })
        .collect()
    };

    let orm_models: Vec<Value> = {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, m.name, m.orm, m.collection_or_table, m.fields, m.options, m.metadata \
                 FROM orm_models m JOIN files f ON f.id = m.file_id \
                 ORDER BY f.path, m.name",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .unwrap();
        rows.map(|r| {
            let (file, name, orm, table, fields, options, metadata) = r.unwrap();
            json!({
                "file": file,
                "name": name,
                "orm": orm,
                "collection_or_table": table,
                "fields": parse_json_opt(fields),
                "options": parse_json_opt(options),
                "metadata": parse_json_opt(metadata),
            })
        })
        .collect()
    };

    let orm_associations: Vec<Value> = {
        let mut stmt = conn
            .prepare(
                "SELECT sm.name, tm.name, a.target_model_name, a.kind, a.options \
                 FROM orm_associations a \
                 JOIN orm_models sm ON sm.id = a.source_model_id \
                 LEFT JOIN orm_models tm ON tm.id = a.target_model_id \
                 ORDER BY sm.name, a.target_model_name, a.kind",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .unwrap();
        rows.map(|r| {
            let (source, target, target_name, kind, options) = r.unwrap();
            json!({
                "source": source,
                "target": target,
                "target_model_name": target_name,
                "kind": kind,
                "options": parse_json_opt(options),
            })
        })
        .collect()
    };

    let mut edges: Vec<(String, String, Value)> = {
        let mut stmt = conn
            .prepare(
                "SELECT et.name, n1.node_type, \
                        COALESCE(f1.path, s1.symbol_id), \
                        n2.node_type, COALESCE(f2.path, s2.symbol_id), \
                        e.metadata \
                 FROM edges e \
                 JOIN edge_types et ON et.id = e.edge_type_id \
                 JOIN nodes n1 ON n1.id = e.source_node_id \
                 JOIN nodes n2 ON n2.id = e.target_node_id \
                 LEFT JOIN files f1 ON n1.node_type = 'file' AND f1.id = n1.ref_id \
                 LEFT JOIN symbols s1 ON n1.node_type = 'symbol' AND s1.id = n1.ref_id \
                 LEFT JOIN files f2 ON n2.node_type = 'file' AND f2.id = n2.ref_id \
                 LEFT JOIN symbols s2 ON n2.node_type = 'symbol' AND s2.id = n2.ref_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .unwrap();
        rows.map(|r| {
            let (edge_type, st, source, tt, target, metadata) = r.unwrap();
            let source = format!("{st}:{}", source.unwrap_or_default());
            let target = format!("{tt}:{}", target.unwrap_or_default());
            (
                edge_type,
                format!("{source}->{target}"),
                parse_json_opt(metadata),
            )
        })
        .collect()
    };
    edges.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let edges: Vec<Value> = edges
        .into_iter()
        .map(|(edge_type, pair, metadata)| {
            json!({ "edge_type": edge_type, "nodes": pair, "metadata": metadata })
        })
        .collect();

    json!({
        "report": {
            "files_scanned": report.files_scanned,
            "files_indexed": report.files_indexed,
            "files_skipped": report.files_skipped,
            "files_unsupported": report.files_unsupported,
            "files_failed": report.files_failed,
            "symbols_indexed": report.symbols_indexed,
            "edges_calls": report.edges_calls,
            "edges_imports": report.edges_imports,
            "edges_integrations": report.edges_integrations,
            "edges_inserted": report.edges_inserted,
        },
        "files": files,
        "routes": routes,
        "components": components,
        "orm_models": orm_models,
        "orm_associations": orm_associations,
        "edges": edges,
    })
}

#[test]
fn express_routes_and_roles_match_ts_extraction() {
    let (_tmp, report, store) = run_fixture("express-app");
    assert_eq!(report.files_scanned, 4);
    assert_eq!(report.files_indexed, 4);
    assert_eq!(report.files_unsupported, 1, "package.json unsupported");
    assert_eq!(report.edges_integrations, 0, "express emits no edges in TS");

    let mut stmt = store
        .connection()
        .prepare(
            "SELECT r.method, r.uri FROM routes r JOIN files f ON f.id = r.file_id \
             WHERE f.path = 'server.js' ORDER BY r.method, r.uri",
        )
        .unwrap();
    let server_routes: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        server_routes,
        vec![
            ("GET".to_string(), "/health".to_string()),
            ("POST".to_string(), "/users".to_string()),
        ]
    );

    let roles: Vec<(String, Option<String>)> = {
        let mut stmt = store
            .connection()
            .prepare("SELECT path, framework_role FROM files ORDER BY path")
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(
        roles,
        vec![
            ("handlers/users.js".to_string(), None),
            (
                "middleware.js".to_string(),
                Some("express_middleware".to_string())
            ),
            (
                "routes/users.js".to_string(),
                Some("express_router".to_string())
            ),
            ("server.js".to_string(), Some("express_router".to_string())),
        ]
    );
}

#[test]
fn laravel_routes_eloquent_imports_and_blade_edges() {
    let (_tmp, report, store) = run_fixture("laravel-app");
    assert_eq!(report.files_failed, 0);

    let route_count: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(route_count, 11, "3 simple + 7 resource + 1 grouped");

    let edge_counts: Vec<(String, i64)> = store.edge_counts_by_type().unwrap();
    let counts: std::collections::HashMap<String, i64> = edge_counts.into_iter().collect();
    assert_eq!(counts.get("has_many"), Some(&1));
    assert_eq!(counts.get("has_one"), Some(&1));
    assert_eq!(counts.get("belongs_to"), Some(&2));
    assert_eq!(counts.get("belongs_to_many"), Some(&1));
    assert_eq!(counts.get("blade_extends"), Some(&1));
    assert_eq!(counts.get("blade_includes"), Some(&1));
    assert_eq!(counts.get("blade_component"), Some(&2));
    assert_eq!(counts.get("uses_asset"), Some(&1));
    assert_eq!(counts.get("imports"), Some(&4), "PSR-4 imports resolved");
    assert_eq!(counts.get("calls"), Some(&1), "blade helper call");

    // Blade helper call resolves to the PHP function symbol.
    let call_target: String = store
        .connection()
        .query_row(
            "SELECT s2.symbol_id FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN symbols s2 ON s2.id = n2.ref_id \
             WHERE et.name = 'calls' LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        call_target,
        "app/Support/helpers.php::format_money#function"
    );

    // PSR-4 import edges.
    let imports: Vec<(String, String)> = store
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
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        imports,
        vec![
            (
                "app/Models/Post.php".to_string(),
                "app/Models/User.php".to_string()
            ),
            (
                "routes/web.php".to_string(),
                "app/Http/Controllers/PostController.php".to_string()
            ),
            (
                "routes/web.php".to_string(),
                "app/Http/Controllers/UserController.php".to_string()
            ),
            (
                "routes/web.php".to_string(),
                "app/Support/helpers.php".to_string()
            ),
        ]
    );

    // Eloquent symbol→symbol edges resolved by FQN.
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT s1.fqn, et.name, s2.fqn FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN symbols s1 ON s1.id = n1.ref_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN symbols s2 ON s2.id = n2.ref_id \
             WHERE et.category = 'laravel' ORDER BY s1.fqn, et.name, s2.fqn",
        )
        .unwrap();
    let eloquent: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        eloquent,
        vec![
            (
                "App\\Models\\Post".to_string(),
                "belongs_to".to_string(),
                "App\\Models\\User".to_string()
            ),
            (
                "App\\Models\\Post".to_string(),
                "belongs_to_many".to_string(),
                "App\\Models\\Tag".to_string()
            ),
            (
                "App\\Models\\Profile".to_string(),
                "belongs_to".to_string(),
                "App\\Models\\User".to_string()
            ),
            (
                "App\\Models\\User".to_string(),
                "has_many".to_string(),
                "App\\Models\\Post".to_string()
            ),
            (
                "App\\Models\\User".to_string(),
                "has_one".to_string(),
                "App\\Models\\Profile".to_string()
            ),
        ]
    );

    // Route rows carry controller refs/middleware like TS insertRoute.
    let (middleware, controller_ref): (Option<String>, Option<String>) = store
        .connection()
        .query_row(
            "SELECT middleware, middleware FROM routes WHERE method = 'POST' AND uri = '/users'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let mw = parse_json_opt(middleware);
    assert!(controller_ref.is_some());
    assert_eq!(mw["middleware"], json!(["auth"]));
    assert_eq!(
        mw["controllerRef"],
        json!("App\\Http\\Controllers\\UserController::store")
    );

    // Blade roles.
    let layout_role: String = store
        .connection()
        .query_row(
            "SELECT framework_role FROM files WHERE path = 'resources/views/layouts/app.blade.php'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(layout_role, "blade_layout");
}

#[test]
fn python_django_and_flask_routes() {
    let (_tmp, report, store) = run_fixture("python-web");
    assert_eq!(
        report.files_scanned, 4,
        "manage.py + urls.py files + views.py"
    );
    assert_eq!(report.files_indexed, 4);
    assert_eq!(report.files_unsupported, 1, "requirements.txt");
    assert_eq!(
        report.edges_inserted, 0,
        "python metadata-only edges dropped in TS"
    );

    let mut stmt = store
        .connection()
        .prepare(
            "SELECT f.path, r.method, r.uri, r.middleware FROM routes r \
             JOIN files f ON f.id = r.file_id ORDER BY f.path, r.method, r.uri",
        )
        .unwrap();
    let rows: Vec<(String, String, String, Option<String>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    let django_urls: Vec<(&str, &str)> = rows
        .iter()
        .filter(|(f, _, _, _)| f == "app/urls.py")
        .map(|(_, m, u, _)| (m.as_str(), u.as_str()))
        .collect();
    assert_eq!(
        django_urls,
        vec![
            ("GET", "/"),
            ("GET", "/articles/<int:year>/"),
            ("GET", "/reports/{pk}/"),
            ("GET", "/users/<int:pk>/"),
        ]
    );

    let drf_routes = rows
        .iter()
        .filter(|(f, _, _, _)| f == "api/urls.py")
        .count();
    assert_eq!(drf_routes, 6, "DRF router generates 6 ViewSet routes");

    let flask_routes: Vec<(&str, &str)> = rows
        .iter()
        .filter(|(f, _, _, _)| f == "app/views.py")
        .map(|(_, m, u, _)| (m.as_str(), u.as_str()))
        .collect();
    assert_eq!(
        flask_routes,
        vec![
            ("DELETE", "/users/<int:user_id>"),
            ("GET", "/health"),
            ("GET", "/users"),
            ("POST", "/blueprint"),
            ("POST", "/users"),
        ]
    );

    // Django route controller ref stored as controllerRef in middleware JSON.
    let django_view = rows
        .iter()
        .find(|(_, _, uri, _)| uri == "/users/<int:pk>/")
        .and_then(|(_, _, _, mw)| mw.clone())
        .expect("middleware json");
    assert_eq!(
        parse_json_opt(Some(django_view))["controllerRef"],
        json!("views.UserView")
    );

    let flask_mw = rows
        .iter()
        .find(|(_, method, uri, _)| method == "POST" && uri == "/blueprint")
        .and_then(|(_, _, _, mw)| mw.clone())
        .expect("flask middleware json");
    assert_eq!(
        parse_json_opt(Some(flask_mw))["controllerRef"],
        json!("blueprint_route")
    );

    let roles: Vec<(String, String)> = {
        let mut stmt = store
            .connection()
            .prepare(
                "SELECT path, framework_role FROM files WHERE framework_role IS NOT NULL ORDER BY path",
            )
            .unwrap();
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(
        roles,
        vec![
            ("api/urls.py".to_string(), "url_config".to_string()),
            ("app/urls.py".to_string(), "url_config".to_string()),
            ("app/views.py".to_string(), "flask_routes".to_string()),
        ]
    );
}

#[test]
fn orm_prisma_and_typeorm_models_with_tsconfig_imports() {
    let (_tmp, report, store) = run_fixture("orm-app");
    assert_eq!(report.files_failed, 0);

    let prisma_models: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM orm_models WHERE orm = 'prisma'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(prisma_models, 4);
    let typeorm_models: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM orm_models WHERE orm = 'typeorm'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(typeorm_models, 2);

    let unresolved_targets: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM orm_associations WHERE target_model_id IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        unresolved_targets, 0,
        "cross-file TypeORM/Prisma association targets linked"
    );

    // 2 Prisma association (only fields: side) + 2 TypeORM relation decorators.
    let assoc_count: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM orm_associations", [], |r| r.get(0))
        .unwrap();
    assert_eq!(assoc_count, 4);

    // tsconfig `@/*` path alias + relative imports resolve to files.
    let imports: Vec<(String, String)> = store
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
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        imports,
        vec![
            (
                "src/entities/Post.ts".to_string(),
                "src/entities/User.ts".to_string()
            ),
            (
                "src/entities/User.ts".to_string(),
                "src/entities/Post.ts".to_string()
            ),
            (
                "src/index.ts".to_string(),
                "src/entities/Post.ts".to_string()
            ),
            (
                "src/index.ts".to_string(),
                "src/entities/User.ts".to_string()
            ),
        ]
    );

    let role: String = store
        .connection()
        .query_row(
            "SELECT framework_role FROM files WHERE path = 'prisma/schema.prisma'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(role, "prisma_schema");
}

#[test]
fn vue_components_render_and_composable_edges() {
    let (_tmp, report, store) = run_fixture("vue-app");
    assert_eq!(report.files_scanned, 5);
    assert_eq!(report.files_unsupported, 1, "package.json");

    let components: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM components", [], |r| r.get(0))
        .unwrap();
    assert_eq!(components, 3);

    let vue_languages: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM files WHERE language = 'vue'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(vue_languages, 3, "integration-only vue files persisted");

    let counts: std::collections::HashMap<String, i64> =
        store.edge_counts_by_type().unwrap().into_iter().collect();
    assert_eq!(counts.get("renders_component"), Some(&2));
    assert_eq!(counts.get("uses_composable"), Some(&2));

    let render_edges: Vec<(String, String)> = store
        .connection()
        .prepare(
            "SELECT f1.path, f2.path FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN files f1 ON f1.id = n1.ref_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN files f2 ON f2.id = n2.ref_id \
             WHERE et.name = 'renders_component' ORDER BY f1.path, f2.path",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        render_edges,
        vec![
            (
                "src/App.vue".to_string(),
                "src/components/UserCard.vue".to_string()
            ),
            (
                "src/components/UserCard.vue".to_string(),
                "src/components/UserBadge.vue".to_string()
            ),
        ]
    );

    let composable_targets: Vec<String> = store
        .connection()
        .prepare(
            "SELECT s2.symbol_id FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             JOIN symbols s2 ON s2.id = n2.ref_id \
             WHERE et.name = 'uses_composable' ORDER BY s2.symbol_id",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        composable_targets,
        vec![
            "src/composables/useI18n.ts::useI18n#function".to_string(),
            "src/composables/useUser.ts::useUser#function".to_string(),
        ]
    );
}

#[test]
fn resolver_fixture_tsconfig_psr4_python_go() {
    let (_tmp, report, store) = run_fixture("resolvers-app");
    assert_eq!(
        report.files_scanned, 9,
        "3 TS + 2 PHP + 2 Python + 2 Go (WP-B1 parsers active)"
    );

    let imports: Vec<(String, String)> = store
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
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(
        imports,
        vec![
            ("app/views.py".to_string(), "app/utils.py".to_string()),
            (
                "cmd/main.go".to_string(),
                "internal/handler/handler.go".to_string()
            ),
            (
                "src/Acme/Domain/Order.php".to_string(),
                "src/Acme/Domain/Money.php".to_string()
            ),
            ("src/main.ts".to_string(), "src/lib/format.ts".to_string()),
            (
                "src/main.ts".to_string(),
                "src/shared/helper.ts".to_string()
            ),
        ]
    );
    assert_eq!(report.edges_calls, 1, "Python home -> slugify call");

    // Resolver APIs against the fixture's walked file set.
    let walked = trace_index::walk_repo(_tmp.path(), &trace_index::WalkOptions::default()).unwrap();
    let file_set: HashSet<String> = walked.into_iter().map(|f| f.relative_path).collect();
    let (ts_config, php, go) = resolvers::load_project_resolvers(_tmp.path());
    assert_eq!(go.module_path.as_deref(), Some("example.com/app"));
    assert_eq!(
        resolvers::resolve_import(
            "src/main.ts",
            Some("typescript"),
            "@shared/helper",
            &file_set,
            &ts_config,
            &php,
            &go
        )
        .as_deref(),
        Some("src/shared/helper.ts")
    );
    assert_eq!(
        resolvers::resolve_import(
            "src/Acme/Domain/Order.php",
            Some("php"),
            "Acme\\Domain\\Money",
            &file_set,
            &ts_config,
            &php,
            &go
        )
        .as_deref(),
        Some("src/Acme/Domain/Money.php")
    );
    assert_eq!(
        resolvers::resolve_import(
            "app/views.py",
            Some("python"),
            "app.utils",
            &file_set,
            &ts_config,
            &php,
            &go
        )
        .as_deref(),
        Some("app/utils.py")
    );
    assert_eq!(
        resolvers::resolve_import(
            "cmd/main.go",
            Some("go"),
            "example.com/app/internal/handler",
            &file_set,
            &ts_config,
            &php,
            &go
        )
        .as_deref(),
        Some("internal/handler/handler.go")
    );
    // go.mod parsing helper.
    assert_eq!(
        parse_go_mod("module example.com/app\n").as_deref(),
        Some("example.com/app")
    );
    let _ = GoResolver::default();
}

#[test]
fn reindex_of_integration_fixture_is_idempotent() {
    let tmp = TempDir::from_fixture("integrations-reindex", "integrations/laravel-app");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let first = index_repository(&options).unwrap();
    assert_eq!(first.files_failed, 0, "errors: {:?}", first.errors);
    assert_eq!(first.edges_inserted, 15);

    let second = index_repository(&options).unwrap();
    assert_eq!(second.files_indexed, 0);
    assert_eq!(second.files_skipped, first.files_scanned);
    assert_eq!(second.edges_inserted, 0);
    assert_eq!(second.files_failed, 0, "errors: {:?}", second.errors);

    let store = Store::open(tmp.db_path()).unwrap();
    let routes: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(routes, 11, "routes preserved across no-op reindex");
    assert_eq!(store.stats().unwrap().edges, 15);
}

#[test]
fn integration_matrix_contract_snapshot() {
    let mut matrix = serde_json::Map::new();
    for name in [
        "express-app",
        "laravel-app",
        "python-web",
        "orm-app",
        "vue-app",
        "resolvers-app",
    ] {
        let (_tmp, report, store) = run_fixture(name);
        matrix.insert(name.to_string(), fixture_summary(&report, &store));
    }
    assert_contract_matches("integrations_matrix.json", &Value::Object(matrix));
}
