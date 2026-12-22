// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! WP-E3 backend/framework integrations tests: extraction, persistence,
//! framework detection (incl. Rails fix), Django edge registration fix,
//! anchored pass-2 edges, FastAPI mount prefix composition, idempotence and
//! the golden extraction contract snapshot.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use serde_json::{json, Map, Value};
use trace_index::integrations_backend::{
    detect_repository, extract_file, extract_repository, run_backend_integrations, FrameworkId,
    RawEdge,
};
use trace_index::{index_repository, IndexOptions};
use trace_store::Store;
use trace_testkit::{assert_contract_matches, fixture_path, write_file, TempDir};

fn fixture(name: &str) -> PathBuf {
    fixture_path(&format!("integrations/backend/{name}"))
}

fn fixture_copy(name: &str) -> TempDir {
    TempDir::from_fixture(name, &format!("integrations/backend/{name}"))
}

fn read_fixture(name: &str, rel: &str) -> String {
    fs::read_to_string(fixture(name).join(rel)).expect("read fixture file")
}

fn seed_file_symbols(store: &Store, path: &str, symbols: &[(&str, &str, i64, i64)]) {
    let conn = store.connection();
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM files WHERE path = ?1", [path], |r| r.get(0))
        .ok();
    let file_id = match existing {
        Some(id) => id,
        None => {
            conn.execute(
                "INSERT INTO files (path, language, indexed_at, status) \
                 VALUES (?1, 'python', datetime('now'), 'ok')",
                [path],
            )
            .unwrap();
            conn.last_insert_rowid()
        }
    };
    for (name, kind, line_start, line_end) in symbols {
        let symbol_id = format!("{path}::{name}#{kind}");
        conn.execute(
            "INSERT OR IGNORE INTO symbols (file_id, symbol_id, name, kind, fqn, \
             byte_start, byte_end, line_start, line_end) \
             VALUES (?1, ?2, ?3, ?4, NULL, 0, 0, ?5, ?6)",
            rusqlite::params![file_id, symbol_id, name, kind, line_start, line_end],
        )
        .unwrap();
    }
}

type RouteRow = (String, String, Option<String>, Option<String>, Option<i64>);

fn route_rows(store: &Store) -> Vec<RouteRow> {
    let mut stmt = store
        .connection()
        .prepare("SELECT method, uri, name, middleware, line FROM routes ORDER BY id")
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

fn edge_pairs(store: &Store, edge_type: &str) -> Vec<(String, String)> {
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT COALESCE(s1.name, f1.path), COALESCE(s2.name, f2.path) \
             FROM edges e \
             JOIN edge_types et ON et.id = e.edge_type_id \
             JOIN nodes n1 ON n1.id = e.source_node_id \
             JOIN nodes n2 ON n2.id = e.target_node_id \
             LEFT JOIN symbols s1 ON n1.node_type = 'symbol' AND s1.id = n1.ref_id \
             LEFT JOIN symbols s2 ON n2.node_type = 'symbol' AND s2.id = n2.ref_id \
             LEFT JOIN files f1 ON n1.node_type = 'file' AND f1.id = n1.ref_id \
             LEFT JOIN files f2 ON n2.node_type = 'file' AND f2.id = n2.ref_id \
             WHERE et.name = ?1 ORDER BY 1, 2",
        )
        .unwrap();
    let rows = stmt
        .query_map([edge_type], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

// ── Laravel ──────────────────────────────────────────────────────────────

#[test]
fn laravel_routes_migrations_and_eloquent_snapshot() {
    let result = extract_file(
        FrameworkId::Laravel,
        "routes/web.php",
        &read_fixture("laravel", "routes/web.php"),
    );
    let routes: HashMap<String, &trace_index::integrations_backend::RawRoute> = result
        .routes
        .iter()
        .map(|r| (format!("{} {}", r.method, r.uri), r))
        .collect();
    let users = routes.get("GET /users").expect("GET /users");
    assert_eq!(users.name.as_deref(), Some("users.index"));
    assert_eq!(
        users.controller_symbol_id.as_deref(),
        Some("App\\Http\\Controllers\\UserController::index")
    );
    let store_post = routes.get("POST /users").expect("POST /users");
    assert_eq!(store_post.middleware, vec!["auth"]);
    assert_eq!(
        routes.get("GET /users/{user}").unwrap().name.as_deref(),
        Some("users.show")
    );
    // Route::resource generates 7 actions.
    for action in [
        "index", "create", "store", "show", "edit", "update", "destroy",
    ] {
        assert!(
            routes.contains_key(&format!(
                "{} /posts{}",
                if matches!(action, "store") {
                    "POST"
                } else if action == "destroy" {
                    "DELETE"
                } else {
                    "GET"
                },
                match action {
                    "index" | "store" => "",
                    "create" => "/create",
                    "show" | "update" | "destroy" => "/{id}",
                    "edit" => "/{id}/edit",
                    _ => "",
                }
            )),
            "missing posts.{action}"
        );
    }
    // Grouped prefix+middleware.
    let dash = routes.get("GET /admin/dashboard").expect("admin dashboard");
    assert_eq!(dash.middleware, vec!["auth", "verified"]);
    assert_eq!(dash.name.as_deref(), Some("admin.dashboard"));

    let api = extract_file(
        FrameworkId::Laravel,
        "routes/api.php",
        &read_fixture("laravel", "routes/api.php"),
    );
    let api_user = api
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.uri == "/user")
        .expect("/user");
    assert!(api_user.middleware.contains(&"auth:sanctum".to_string()));
    // Inline chained closure route with inline prefix.
    let status = api
        .routes
        .iter()
        .find(|r| r.uri == "/v2/status")
        .expect("/v2/status");
    assert_eq!(status.method, "GET");
    // TS `[^;]*` truncates closure bodies at their first `;`, so a trailing
    // `->name('status')` after a statement body is not captured (parity).
    assert_eq!(status.name, None);
    assert!(status.controller_symbol_id.is_none());

    let migration = extract_file(
        FrameworkId::Laravel,
        "database/migrations/2024_01_01_000000_create_users_table.php",
        &read_fixture(
            "laravel",
            "database/migrations/2024_01_01_000000_create_users_table.php",
        ),
    );
    assert_eq!(migration.migrations.len(), 1);
    let m = &migration.migrations[0];
    assert_eq!(m.table_name, "users");
    assert_eq!(m.operation, "create");
    assert_eq!(m.timestamp.as_deref(), Some("2024_01_01_000000"));
    let cols = m.columns.as_ref().unwrap().as_array().unwrap();
    let find_col = |name: &str| {
        cols.iter()
            .find(|c| c.get("name").and_then(|v| v.as_str()) == Some(name))
            .unwrap_or_else(|| panic!("missing column {name}"))
    };
    assert_eq!(find_col("email").get("unique"), Some(&json!(true)));
    assert_eq!(
        find_col("email_verified_at").get("nullable"),
        Some(&json!(true))
    );
    assert_eq!(find_col("id").get("primary"), Some(&json!(true)));
    assert!(find_col("created_at").get("nullable").is_some());

    let alter = extract_file(
        FrameworkId::Laravel,
        "database/migrations/2024_02_01_000000_add_phone_to_users.php",
        &read_fixture(
            "laravel",
            "database/migrations/2024_02_01_000000_add_phone_to_users.php",
        ),
    );
    assert_eq!(alter.migrations[0].operation, "alter");
    let cols = alter.migrations[0]
        .columns
        .as_ref()
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(cols[0]["name"], "phone");
    assert_eq!(cols[0]["nullable"], true);
    assert_eq!(cols[1]["default"], "true");

    let user_model = extract_file(
        FrameworkId::Laravel,
        "app/Models/User.php",
        &read_fixture("laravel", "app/Models/User.php"),
    );
    assert_eq!(user_model.framework_role.as_deref(), Some("model"));
    let form = extract_file(
        FrameworkId::Laravel,
        "app/Http/Requests/StoreUserRequest.php",
        &read_fixture("laravel", "app/Http/Requests/StoreUserRequest.php"),
    );
    assert_eq!(form.framework_role.as_deref(), Some("form_request"));
}

#[test]
fn laravel_end_to_end_graph_and_idempotence() {
    let tmp = fixture_copy("laravel");
    // Index PHP files first so PHP language symbols exist for pass-2 anchors.
    let index_report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(index_report.files_failed, 0, "{:?}", index_report.errors);

    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["laravel"]);
    assert!(report.files_processed >= 13, "{report:?}");
    assert_eq!(report.routes_persisted, 19, "{report:?}");
    assert_eq!(report.migrations_persisted, 3, "{report:?}");
    assert!(report.edges_inserted >= 7, "{report:?}");

    let routes = route_rows(&store);
    let users_route = routes
        .iter()
        .find(|(m, u, _, _, _)| m == "GET" && u == "/users")
        .expect("GET /users in DB");
    assert_eq!(users_route.2.as_deref(), Some("users.index"));
    let mw = users_route.3.as_deref().expect("middleware JSON");
    assert!(
        mw.contains("App\\\\Http\\\\Controllers\\\\UserController::index"),
        "{mw}"
    );
    let post_route = routes
        .iter()
        .find(|(m, u, _, _, _)| m == "POST" && u == "/users")
        .unwrap();
    let post_mw = post_route.3.as_deref().unwrap();
    assert!(post_mw.contains("auth"));

    // Migrations persisted with JSON columns + unified migration nodes.
    let users_mig: (String, String, Option<String>) = store
        .connection()
        .query_row(
            "SELECT operation, table_name, columns FROM migrations WHERE table_name = 'users' \
             AND operation = 'create'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(users_mig.0, "create");
    assert!(users_mig.2.unwrap().contains("email_verified_at"));
    let migration_nodes: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE node_type = 'migration'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(migration_nodes, 3);

    // Framework roles.
    let role = |path: &str| -> Option<String> {
        store
            .get_file_by_path(path)
            .unwrap()
            .and_then(|f| f.framework_role)
    };
    assert_eq!(role("app/Models/User.php").as_deref(), Some("model"));
    assert_eq!(role("app/Models/Post.php").as_deref(), Some("model"));
    assert_eq!(
        role("app/Http/Requests/StoreUserRequest.php").as_deref(),
        Some("form_request")
    );
    assert_eq!(role("routes/web.php").as_deref(), Some("route"));
    assert_eq!(
        role("database/migrations/2024_01_01_000000_create_users_table.php").as_deref(),
        Some("migration")
    );
    assert_eq!(
        role("app/Providers/EventServiceProvider.php").as_deref(),
        Some("event_provider")
    );

    // Anchored Pass-2 edges.
    assert_eq!(
        edge_pairs(&store, "has_many"),
        vec![("User".into(), "Post".into())]
    );
    assert_eq!(
        edge_pairs(&store, "belongs_to_many"),
        vec![("User".into(), "Role".into())]
    );
    assert_eq!(
        edge_pairs(&store, "belongs_to"),
        vec![("Post".into(), "User".into())]
    );
    assert_eq!(
        edge_pairs(&store, "validates_with"),
        vec![("store".into(), "StoreUserRequest".into())]
    );
    assert_eq!(
        edge_pairs(&store, "listens_to"),
        vec![("SendUserNotification".into(), "UserCreated".into())]
    );
    assert_eq!(
        edge_pairs(&store, "dispatches"),
        vec![("UserController".into(), "UserCreated".into())]
    );
    let refs = edge_pairs(&store, "references");
    assert!(
        refs.contains(&("composer.json".into(), "TestServiceProvider".into())),
        "{refs:?}"
    );
    assert!(
        refs.contains(&("composer.json".into(), "TestFacade".into())),
        "{refs:?}"
    );

    // Idempotent rerun does not duplicate rows/edges.
    let report2 = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report2.routes_persisted, report.routes_persisted);
    assert_eq!(report2.migrations_persisted, report.migrations_persisted);
    assert_eq!(route_rows(&store).len(), routes.len());
    assert_eq!(
        edge_pairs(&store, "has_many"),
        vec![("User".into(), "Post".into())]
    );
}

// ── Spring ───────────────────────────────────────────────────────────────

#[test]
fn spring_routes_di_and_metadata_only_edges() {
    let source = read_fixture(
        "spring",
        "src/main/java/com/example/demo/UserController.java",
    );
    let result = extract_file(FrameworkId::Spring, "UserController.java", &source);
    assert_eq!(result.framework_role.as_deref(), Some("controller"));
    let uris: Vec<String> = result
        .routes
        .iter()
        .map(|r| format!("{} {}", r.method, r.uri))
        .collect();
    assert!(
        uris.contains(&"GET /api/users/{id}".to_string()),
        "{uris:?}"
    );
    assert!(uris.contains(&"POST /api/users".to_string()), "{uris:?}");
    assert!(
        uris.contains(&"GET /api/users/search".to_string()),
        "{uris:?}"
    );

    let service = extract_file(
        FrameworkId::Spring,
        "OrderService.java",
        &read_fixture("spring", "src/main/java/com/example/demo/OrderService.java"),
    );
    assert_eq!(service.framework_role.as_deref(), Some("service"));
    let injects: Vec<&trace_index::integrations_backend::RawEdge> = service
        .edges
        .iter()
        .filter(|e| e.edge_type == "spring_injects")
        .collect();
    assert!(!injects.is_empty());
    let meta = injects[0].metadata.as_ref().unwrap();
    assert_eq!(meta["targetType"], "UserRepository");
    assert_eq!(meta["fieldName"], "userRepo");
    assert_eq!(meta["style"], "field");
    assert_eq!(meta["ownerClass"], "OrderService");
    let hints = meta["methodHints"].as_array().unwrap();
    assert!(hints.contains(&json!("findById")));
    assert!(hints.contains(&json!("isActive")));
    let values: Vec<&RawEdge> = service
        .edges
        .iter()
        .filter(|e| e.edge_type == "spring_config_value")
        .collect();
    assert!(!values.is_empty());
    assert_eq!(
        values[0].metadata.as_ref().unwrap()["expression"],
        "${orders.max}"
    );

    let entity = extract_file(
        FrameworkId::Spring,
        "Order.java",
        &read_fixture("spring", "src/main/java/com/example/demo/Order.java"),
    );
    assert_eq!(entity.framework_role.as_deref(), Some("entity"));
    let rels: Vec<&RawEdge> = entity
        .edges
        .iter()
        .filter(|e| e.edge_type == "spring_entity_relation")
        .collect();
    assert_eq!(rels.len(), 2);
    let kinds: Vec<&str> = rels
        .iter()
        .map(|e| e.metadata.as_ref().unwrap()["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"OneToMany") && kinds.contains(&"ManyToOne"));
    let many_to_one = rels
        .iter()
        .find(|e| e.metadata.as_ref().unwrap()["kind"] == "ManyToOne")
        .unwrap();
    assert_eq!(many_to_one.metadata.as_ref().unwrap()["fieldName"], "user");

    // Persistence: routes + role persist, metadata-only edges are dropped.
    let tmp = fixture_copy("spring");
    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["spring"]);
    assert_eq!(report.files_processed, 3);
    assert_eq!(report.routes_persisted, 3);
    assert_eq!(report.extracted_edges, 4, "{report:?}");
    assert_eq!(report.metadata_only_edges_dropped, report.extracted_edges);
    assert_eq!(report.edges_inserted, 0, "Spring edges are metadata-only");
    assert_eq!(
        edge_pairs(&store, "spring_injects"),
        Vec::<(String, String)>::new()
    );
    assert_eq!(
        store
            .get_file_by_path("src/main/java/com/example/demo/UserController.java")
            .unwrap()
            .unwrap()
            .framework_role
            .as_deref(),
        Some("controller")
    );
    // Spring edge types registered even though none are emitted.
    let spring_edge_types: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edge_types WHERE name IN \
             ('spring_route','spring_injects','spring_entity_relation','spring_component_scan','spring_config_value')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(spring_edge_types, 5);
}

// ── Django ───────────────────────────────────────────────────────────────

#[test]
fn django_extraction_models_urls_admin_signals_forms_views() {
    let models = extract_file(
        FrameworkId::Django,
        "myapp/models.py",
        &read_fixture("django", "myapp/models.py"),
    );
    assert_eq!(models.framework_role.as_deref(), Some("model"));
    let model_names: Vec<&str> = models.orm_models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(model_names, vec!["User", "Profile", "Role", "Tag"]);
    let user = models.orm_models.iter().find(|m| m.name == "User").unwrap();
    assert_eq!(user.orm, "django");
    assert_eq!(user.collection_or_table.as_deref(), Some("users"));
    let meta = user.metadata.as_ref().unwrap();
    assert_eq!(meta["framework"], "django");
    assert_eq!(meta["ordering"], json!(["-created_at"]));
    let fields = user.fields.as_ref().unwrap().as_array().unwrap();
    let email = fields.iter().find(|f| f["name"] == "email").unwrap();
    assert_eq!(email["type"], "EmailField");
    assert_eq!(email["unique"], true);
    let name = fields.iter().find(|f| f["name"] == "name").unwrap();
    assert_eq!(name["maxLength"], 100);
    let fk_fields: Vec<&str> = models
        .orm_associations
        .iter()
        .map(|a| a.kind.as_str())
        .collect();
    assert_eq!(fk_fields, vec!["foreign_key", "many_to_many", "one_to_one"]);
    let fk = models
        .orm_associations
        .iter()
        .find(|a| a.kind == "foreign_key")
        .unwrap();
    assert_eq!(fk.source_model_name, "User");
    assert_eq!(fk.target_model_name, "Role");
    assert_eq!(fk.options.as_ref().unwrap()["fieldName"], "role");
    let o2o = models
        .orm_associations
        .iter()
        .find(|a| a.kind == "one_to_one")
        .unwrap();
    assert_eq!(o2o.source_model_name, "Profile");
    assert_eq!(o2o.target_model_name, "User");

    let urls = extract_file(
        FrameworkId::Django,
        "myapp/urls.py",
        &read_fixture("django", "myapp/urls.py"),
    );
    assert_eq!(urls.framework_role.as_deref(), Some("url_config"));
    let user_list = urls
        .routes
        .iter()
        .find(|r| r.name.as_deref() == Some("user-list"))
        .expect("user-list route");
    assert_eq!(user_list.uri, "/users/");
    assert_eq!(
        user_list.controller_symbol_id.as_deref(),
        Some("views.UserListView")
    );
    let detail = urls
        .routes
        .iter()
        .find(|r| r.name.as_deref() == Some("user-detail"))
        .unwrap();
    assert!(detail.uri.contains("pk"));
    let report_route = urls
        .routes
        .iter()
        .find(|r| r.name.as_deref() == Some("report"))
        .unwrap();
    assert_eq!(report_route.uri, "/reports/{pk}/");
    let includes: Vec<&RawEdge> = urls
        .edges
        .iter()
        .filter(|e| e.edge_type == "django_includes_urls")
        .collect();
    assert_eq!(includes.len(), 2, "{:?}", urls.edges);
    // F13 fix: no full source text in include metadata.
    assert!(includes[0]
        .metadata
        .as_ref()
        .unwrap()
        .get("sourceFile")
        .is_none());
    assert_eq!(
        includes[0].metadata.as_ref().unwrap()["includedModule"],
        "myapp.api.urls"
    );
    assert_eq!(includes[1].metadata.as_ref().unwrap()["namespace"], "myapp");

    let admin = extract_file(
        FrameworkId::Django,
        "myapp/admin.py",
        &read_fixture("django", "myapp/admin.py"),
    );
    assert_eq!(admin.framework_role.as_deref(), Some("admin"));
    let admins: Vec<&RawEdge> = admin
        .edges
        .iter()
        .filter(|e| e.edge_type == "django_admin_registers")
        .collect();
    assert_eq!(admins.len(), 4, "{:?}", admin.edges);
    assert_eq!(
        admins[0].metadata.as_ref().unwrap()["adminClass"],
        "UserAdmin"
    );
    assert!(admins
        .iter()
        .any(|e| e.metadata.as_ref().unwrap()["modelName"] == "Post"));

    let signals = extract_file(
        FrameworkId::Django,
        "myapp/signals.py",
        &read_fixture("django", "myapp/signals.py"),
    );
    assert_eq!(signals.framework_role.as_deref(), Some("signals"));
    let recvs: Vec<&RawEdge> = signals
        .edges
        .iter()
        .filter(|e| e.edge_type == "django_signal_receiver")
        .collect();
    assert_eq!(recvs.len(), 4, "{:?}", signals.edges);
    assert!(recvs.iter().any(
        |e| e.metadata.as_ref().unwrap()["handler"] == "send_welcome_email"
            && e.metadata.as_ref().unwrap()["sender"] == "User"
    ));
    assert!(recvs.iter().any(
        |e| e.metadata.as_ref().unwrap()["handler"] == "audit_profile"
            && e.metadata.as_ref().unwrap()["sender"] == "Profile"
    ));
    assert!(recvs.iter().any(
        |e| e.metadata.as_ref().unwrap()["handler"] == "handle_role_change"
            && e.metadata.as_ref().unwrap()["sender"] == "Role"
    ));

    let views = extract_file(
        FrameworkId::Django,
        "myapp/views.py",
        &read_fixture("django", "myapp/views.py"),
    );
    assert_eq!(views.framework_role.as_deref(), Some("view"));
    assert!(views
        .edges
        .iter()
        .any(|e| e.edge_type == "django_view_uses_model"
            && e.metadata.as_ref().unwrap()["modelName"] == "User"));
    assert!(views
        .edges
        .iter()
        .any(|e| e.edge_type == "django_view_uses_model"
            && e.metadata.as_ref().unwrap()["via"] == "queryset"
            && e.metadata.as_ref().unwrap()["modelName"] == "Profile"));
    assert!(views
        .edges
        .iter()
        .any(|e| e.edge_type == "django_view_uses_model"
            && e.metadata.as_ref().unwrap()["via"] == "serializer"));
    assert!(views
        .edges
        .iter()
        .any(|e| e.edge_type == "django_view_template"
            && e.metadata.as_ref().unwrap()["templateName"] == "users/list.html"));

    let forms = extract_file(
        FrameworkId::Django,
        "myapp/forms.py",
        &read_fixture("django", "myapp/forms.py"),
    );
    assert_eq!(forms.framework_role.as_deref(), Some("form"));
    assert_eq!(forms.edges.len(), 1);
    assert_eq!(forms.edges[0].edge_type, "django_form_meta_model");
    assert_eq!(
        forms.edges[0].metadata.as_ref().unwrap()["formClass"],
        "UserForm"
    );
    assert_eq!(
        forms.edges[0].metadata.as_ref().unwrap()["modelName"],
        "User"
    );
}

#[test]
fn django_persists_dynamic_relation_edges_and_anchored_pass2() {
    let tmp = fixture_copy("django");
    let store = Store::open(tmp.db_path()).unwrap();
    seed_file_symbols(
        &store,
        "myapp/models.py",
        &[
            ("User", "class", 4, 13),
            ("Profile", "class", 16, 19),
            ("Role", "class", 22, 23),
            ("Tag", "class", 26, 27),
        ],
    );
    seed_file_symbols(
        &store,
        "myapp/admin.py",
        &[("UserAdmin", "class", 6, 8), ("TagAdmin", "class", 12, 13)],
    );
    seed_file_symbols(
        &store,
        "myapp/signals.py",
        &[
            ("send_welcome_email", "function", 6, 9),
            ("audit_profile", "function", 13, 14),
            ("handle_role_change", "function", 17, 17),
        ],
    );
    seed_file_symbols(&store, "myapp/forms.py", &[("UserForm", "class", 4, 7)]);
    seed_file_symbols(
        &store,
        "myapp/views.py",
        &[
            ("UserListView", "class", 4, 6),
            ("UserDetailView", "class", 9, 11),
            ("UserViewSet", "class", 14, 15),
        ],
    );

    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["django"]);
    assert_eq!(report.orm_models_persisted, 4, "{report:?}");
    assert_eq!(report.orm_associations_persisted, 3, "{report:?}");
    assert_eq!(report.routes_persisted, 3, "{report:?}");
    assert!(report.metadata_only_edges_dropped > 0);

    // F5 fix: dynamic django relation edge types are registered and edges persist.
    let dynamic_types: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edge_types WHERE name IN \
             ('django_foreign_key','django_many_to_many','django_one_to_one','django_generic_foreign_key')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(dynamic_types, 4);
    assert_eq!(
        edge_pairs(&store, "django_foreign_key"),
        vec![("User".into(), "Role".into())]
    );
    assert_eq!(
        edge_pairs(&store, "django_many_to_many"),
        vec![("User".into(), "Tag".into())]
    );
    assert_eq!(
        edge_pairs(&store, "django_one_to_one"),
        vec![("Profile".into(), "User".into())]
    );
    assert_eq!(
        edge_pairs(&store, "django_admin_registers"),
        vec![
            ("TagAdmin".into(), "Role".into()),
            ("TagAdmin".into(), "Tag".into()),
            ("UserAdmin".into(), "User".into()),
        ]
    );
    assert_eq!(
        edge_pairs(&store, "django_signal_receiver"),
        vec![
            ("audit_profile".into(), "Profile".into()),
            ("handle_role_change".into(), "Role".into()),
            ("send_welcome_email".into(), "User".into()),
        ]
    );
    assert_eq!(
        edge_pairs(&store, "django_form_meta_model"),
        vec![("UserForm".into(), "User".into())]
    );
    let view_pairs = edge_pairs(&store, "django_view_uses_model");
    assert!(
        view_pairs.contains(&("UserListView".into(), "User".into())),
        "{view_pairs:?}"
    );
    assert!(
        view_pairs.contains(&("UserDetailView".into(), "Profile".into())),
        "{view_pairs:?}"
    );
    // Metadata-only include edge stays dropped.
    assert_eq!(
        edge_pairs(&store, "django_includes_urls"),
        Vec::<(String, String)>::new()
    );

    // ORM associations resolve target_model_id across files.
    let linked: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM orm_associations WHERE target_model_id IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(linked >= 2, "linked associations: {linked}");
}

// ── Flask ────────────────────────────────────────────────────────────────

#[test]
fn flask_routes_blueprints_hooks_and_error_handlers() {
    let source = read_fixture("flask", "app.py");
    let result = extract_file(FrameworkId::Flask, "app.py", &source);
    assert_eq!(result.framework_role.as_deref(), Some("flask_routes"));
    let routes: Vec<String> = result
        .routes
        .iter()
        .map(|r| format!("{} {}", r.method, r.uri))
        .collect();
    assert!(routes.contains(&"GET /health".to_string()), "{routes:?}");
    assert!(routes.contains(&"GET /users".to_string()), "{routes:?}");
    assert!(routes.contains(&"POST /users".to_string()), "{routes:?}");
    assert!(
        routes.contains(&"GET /items/<int:item_id>".to_string()),
        "{routes:?}"
    );
    let users_route = result
        .routes
        .iter()
        .find(|r| r.uri == "/users" && r.method == "POST")
        .unwrap();
    assert_eq!(users_route.controller_symbol_id.as_deref(), Some("users"));
    assert_eq!(users_route.line, Some(13));

    let edges: Vec<&RawEdge> = result.edges.iter().collect();
    assert!(edges
        .iter()
        .any(|e| e.edge_type == "flask_route" && e.metadata.as_ref().unwrap()["method"] == "POST"));
    let mount = edges
        .iter()
        .find(|e| e.edge_type == "flask_blueprint_mounts")
        .unwrap();
    assert_eq!(mount.metadata.as_ref().unwrap()["blueprint"], "bp");
    assert_eq!(mount.metadata.as_ref().unwrap()["urlPrefix"], "/api");
    let hooks: Vec<_> = edges
        .iter()
        .filter(|e| e.edge_type == "flask_before_request")
        .collect();
    assert_eq!(hooks.len(), 2);
    assert!(hooks
        .iter()
        .any(|e| e.metadata.as_ref().unwrap()["hookType"] == "before_request"));
    assert!(hooks
        .iter()
        .any(|e| e.metadata.as_ref().unwrap()["hookType"] == "before_app_request"));
    let err = edges
        .iter()
        .find(|e| e.edge_type == "flask_error_handler")
        .unwrap();
    assert_eq!(err.metadata.as_ref().unwrap()["errorCode"], "404");

    let tmp = fixture_copy("flask");
    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["flask"]);
    assert_eq!(report.routes_persisted, 4, "{report:?}");
    assert_eq!(report.edges_inserted, 0);
    assert!(report.metadata_only_edges_dropped >= 6);
    assert_eq!(
        store
            .get_file_by_path("app.py")
            .unwrap()
            .unwrap()
            .framework_role
            .as_deref(),
        Some("flask_routes")
    );
}

// ── FastAPI ──────────────────────────────────────────────────────────────

#[test]
fn fastapi_routes_depends_mount_prefix_and_persistence() {
    let users = extract_file(
        FrameworkId::FastApi,
        "routers/users.py",
        &read_fixture("fastapi", "routers/users.py"),
    );
    assert_eq!(users.framework_role.as_deref(), Some("fastapi_routes"));
    let get_items = users
        .routes
        .iter()
        .find(|r| r.method == "GET" && r.uri == "/items")
        .expect("GET /items");
    assert_eq!(
        get_items.controller_symbol_id.as_deref(),
        Some("list_items")
    );
    assert_eq!(get_items.metadata.as_ref().unwrap()["router"], "router");
    assert_eq!(get_items.metadata.as_ref().unwrap()["baseUri"], "/items");
    let post_items = users.routes.iter().find(|r| r.method == "POST").unwrap();
    assert_eq!(post_items.metadata.as_ref().unwrap()["router"], "router");
    assert!(users
        .edges
        .iter()
        .any(|e| e.edge_type == "fastapi_response_model"
            && e.metadata.as_ref().unwrap()["responseModel"] == "UserResponse"));
    let depends: Vec<_> = users
        .edges
        .iter()
        .filter(|e| e.edge_type == "fastapi_depends")
        .collect();
    assert_eq!(depends.len(), 3, "{:?}", users.edges);
    let request_models: Vec<_> = users
        .edges
        .iter()
        .filter(|e| e.edge_type == "fastapi_request_model")
        .collect();
    assert!(request_models
        .iter()
        .any(|e| e.metadata.as_ref().unwrap()["requestModel"] == "UserCreate"));

    let orders = extract_file(
        FrameworkId::FastApi,
        "routers/orders.py",
        &read_fixture("fastapi", "routers/orders.py"),
    );
    let order_get = orders
        .routes
        .iter()
        .find(|r| r.method == "GET")
        .expect("GET order");
    assert_eq!(
        order_get.uri, "/orders/{order_id}",
        "within-file APIRouter prefix composed"
    );
    assert_eq!(
        order_get.metadata.as_ref().unwrap()["baseUri"],
        "/orders/{order_id}"
    );

    // Cross-file mount resolution + Depends anchors.
    let tmp = fixture_copy("fastapi");
    let store = Store::open(tmp.db_path()).unwrap();
    seed_file_symbols(
        &store,
        "db.py",
        &[
            ("get_session", "function", 1, 2),
            ("get_current_user", "function", 5, 6),
        ],
    );
    seed_file_symbols(
        &store,
        "routers/users.py",
        &[
            ("list_items", "function", 7, 8),
            ("create_item", "function", 12, 13),
            ("get_item", "function", 17, 18),
        ],
    );
    seed_file_symbols(
        &store,
        "routers/orders.py",
        &[
            ("get_order", "function", 6, 7),
            ("update_order", "function", 11, 12),
        ],
    );

    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["fastapi"]);
    assert_eq!(report.routes_persisted, 6, "{report:?}");
    assert!(report.routes_rewritten_by_mounts >= 4, "{report:?}");
    assert!(report.edges_inserted >= 2, "{report:?}");

    let routes = route_rows(&store);
    let route_keys: Vec<String> = routes
        .iter()
        .map(|(m, u, _, _, _)| format!("{m} {u}"))
        .collect();
    assert!(
        route_keys.contains(&"GET /api/v1/items".to_string()),
        "{route_keys:?}"
    );
    assert!(
        route_keys.contains(&"POST /api/v1/items".to_string()),
        "{route_keys:?}"
    );
    assert!(
        route_keys.contains(&"GET /api/v1/orders/{order_id}".to_string()),
        "{route_keys:?}"
    );
    assert!(
        route_keys.contains(&"GET /health".to_string()),
        "{route_keys:?}"
    );
    assert!(
        !route_keys.contains(&"GET /items".to_string()),
        "bare mounted route must be gone"
    );
    assert!(
        !route_keys.contains(&"GET /orders/{order_id}".to_string()),
        "bare prefixed route must be gone"
    );

    let depends_edges = edge_pairs(&store, "fastapi_depends");
    assert!(
        depends_edges.contains(&("list_items".into(), "get_session".into())),
        "{depends_edges:?}"
    );
    assert!(
        depends_edges.contains(&("create_item".into(), "get_session".into())),
        "{depends_edges:?}"
    );

    // Rerun stays idempotent (mount prefix recomputed from baseUri).
    let report2 = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report2.routes_persisted, report.routes_persisted);
    let route_keys2: Vec<String> = route_rows(&store)
        .iter()
        .map(|(m, u, _, _, _)| format!("{m} {u}"))
        .collect();
    assert_eq!(route_keys2, route_keys);
    assert_eq!(edge_pairs(&store, "fastapi_depends"), depends_edges);
}

#[test]
fn fastapi_rejects_nonliteral_prefixes_and_resolves_src_layout_mounts() {
    // Non-literal include_router prefixes must be skipped (TS parity).
    let mounts = trace_index::integrations_backend::fastapi::extract_fastapi_mounts(
        "main.py",
        "app.include_router(router, prefix=settings.api_prefix)\n\
         app.include_router(frouter, prefix=f\"/api/{version}\")\n\
         app.include_router(other, prefix='/api')\n",
    );
    assert_eq!(mounts.len(), 1, "{mounts:?}");
    assert_eq!(mounts[0].prefix, "/api");

    // Non-literal within-file APIRouter prefix is not joined as raw text,
    // including interpolated f-strings.
    let router_src = "from fastapi import APIRouter\n\
        router = APIRouter(prefix=settings.api_prefix)\n\
        @router.get('/items')\n\
        def items():\n    pass\n";
    let result = extract_file(FrameworkId::FastApi, "r.py", router_src);
    assert_eq!(result.routes.len(), 1);
    assert_eq!(result.routes[0].uri, "/items");

    let fstring_router_src = "from fastapi import APIRouter\n\
        router = APIRouter(prefix=f\"/api/{version}\")\n\
        @router.get('/items')\n\
        def items():\n    pass\n";
    let fresult = extract_file(FrameworkId::FastApi, "r.py", fstring_router_src);
    assert_eq!(fresult.routes.len(), 1);
    assert_eq!(fresult.routes[0].uri, "/items");

    // src-layout mount (`src/main.py` importing `routers.users`), plus a
    // unique nested suffix match for `routers.orders` under backend/src.
    let tmp = TempDir::new("fastapi-src-layout");
    write_file(
        tmp.path(),
        "pyproject.toml",
        "[project]\ndependencies = [\"fastapi\"]\n",
    );
    write_file(
        tmp.path(),
        "src/main.py",
        "from fastapi import FastAPI\n\
         from routers.users import router as users_router\n\
         from routers.orders import router as orders_router\n\
         app = FastAPI()\n\
         app.include_router(users_router, prefix='/api')\n\
         app.include_router(orders_router, prefix='/api')\n",
    );
    write_file(
        tmp.path(),
        "src/routers/users.py",
        "from fastapi import APIRouter\n\
         router = APIRouter()\n\
         @router.get('/items')\n\
         def list_items():\n    pass\n",
    );
    write_file(
        tmp.path(),
        "backend/src/routers/orders.py",
        "from fastapi import APIRouter\n\
         router = APIRouter()\n\
         @router.get('/orders')\n\
         def list_orders():\n    pass\n",
    );
    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["fastapi"]);
    assert!(report.routes_rewritten_by_mounts >= 2, "{report:?}");
    let keys: Vec<String> = route_rows(&store)
        .iter()
        .map(|(m, u, _, _, _)| format!("{m} {u}"))
        .collect();
    assert!(keys.contains(&"GET /api/items".to_string()), "{keys:?}");
    assert!(keys.contains(&"GET /api/orders".to_string()), "{keys:?}");
}

// ── SQLAlchemy ───────────────────────────────────────────────────────────

#[test]
fn sqlalchemy_models_relationships_and_alembic_migrations() {
    let source = read_fixture("sqlalchemy", "models.py");
    let result = extract_file(FrameworkId::SqlAlchemy, "models.py", &source);
    assert_eq!(result.framework_role.as_deref(), Some("sqlalchemy_model"));
    let names: Vec<&str> = result.orm_models.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, vec!["User", "Role", "Profile", "Post"]);
    let user = result.orm_models.iter().find(|m| m.name == "User").unwrap();
    assert_eq!(user.orm, "sqlalchemy");
    assert_eq!(user.collection_or_table.as_deref(), Some("users"));
    let fields = user.fields.as_ref().unwrap().as_array().unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f["name"].as_str().unwrap()).collect();
    // Annotated mapped_column assignments are included (F11 fix) plus plain Column fields.
    assert_eq!(names, vec!["id", "name", "role_id"]);
    assert!(fields[2]["definition"]
        .as_str()
        .unwrap()
        .contains("ForeignKey"));

    let assoc_kinds: Vec<(&str, &str)> = result
        .orm_associations
        .iter()
        .map(|a| (a.source_model_name.as_str(), a.kind.as_str()))
        .collect();
    assert!(assoc_kinds.contains(&("User", "one_to_many")));
    assert!(assoc_kinds.contains(&("User", "one_to_one")));
    assert!(assoc_kinds.contains(&("Role", "one_to_many")));
    assert!(assoc_kinds.contains(&("Post", "one_to_many")));

    let fk_edges: Vec<&RawEdge> = result
        .edges
        .iter()
        .filter(|e| e.edge_type == "sqla_fk")
        .collect();
    assert_eq!(fk_edges.len(), 3, "{:?}", result.edges);
    assert_eq!(
        fk_edges[0].metadata.as_ref().unwrap()["sourceModel"],
        "User"
    );
    assert_eq!(
        fk_edges[0].metadata.as_ref().unwrap()["targetTable"],
        "roles"
    );
    let rel_edges: Vec<_> = result
        .edges
        .iter()
        .filter(|e| e.edge_type == "sqla_relationship")
        .collect();
    assert_eq!(rel_edges.len(), 5);

    let alembic = extract_file(
        FrameworkId::SqlAlchemy,
        "alembic/versions/001_init.py",
        &read_fixture("sqlalchemy", "alembic/versions/001_init.py"),
    );
    assert_eq!(alembic.framework_role.as_deref(), Some("alembic_migration"));
    let ops: Vec<(&str, &str)> = alembic
        .migrations
        .iter()
        .map(|m| (m.table_name.as_str(), m.operation.as_str()))
        .collect();
    assert_eq!(
        ops,
        vec![
            ("users", "create"),
            ("users", "alter"),
            ("legacy_users", "drop"),
            ("users", "drop")
        ]
    );
    assert!(alembic
        .migrations
        .iter()
        .all(|m| m.timestamp.as_deref() == Some("001")));
    assert_eq!(
        alembic
            .edges
            .iter()
            .filter(|e| e.edge_type == "sqla_migrates")
            .count(),
        4
    );

    let tmp = fixture_copy("sqlalchemy");
    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["sqlalchemy"]);
    assert_eq!(report.orm_models_persisted, 4);
    assert_eq!(report.orm_associations_persisted, 5);
    assert_eq!(report.migrations_persisted, 4);
    assert_eq!(
        report.edges_inserted, 0,
        "SQLAlchemy edges are metadata-only"
    );
    assert!(report.metadata_only_edges_dropped >= 7);
}

// ── Rails ────────────────────────────────────────────────────────────────

#[test]
fn rails_detection_fix_routes_models_callbacks_migrations() {
    let tmp = fixture_copy("rails");
    assert!(trace_index::integrations_backend::rails::detect_rails(
        tmp.path()
    ));
    let detected = detect_repository(tmp.path()).unwrap();
    assert_eq!(detected, vec![FrameworkId::Rails]);

    let routes = extract_file(
        FrameworkId::Rails,
        "config/routes.rb",
        &read_fixture("rails", "config/routes.rb"),
    );
    assert_eq!(
        routes.framework_role, None,
        "TS route files do not set a frameworkRole"
    );
    let keys: Vec<String> = routes
        .routes
        .iter()
        .map(|r| format!("{} {}", r.method, r.uri))
        .collect();
    assert!(keys.contains(&"GET /".to_string()), "{keys:?}");
    assert!(keys.contains(&"GET /api/posts".to_string()));
    assert!(keys.contains(&"DELETE /api/posts/:id".to_string()));
    assert!(keys.contains(&"GET /v1/about".to_string()));
    assert!(keys.contains(&"GET /users".to_string()));
    assert!(keys.contains(&"GET /profile".to_string()));
    let about = routes.routes.iter().find(|r| r.uri == "/v1/about").unwrap();
    assert_eq!(about.name.as_deref(), Some("pages#about"));
    let root = routes.routes.iter().find(|r| r.uri == "/").unwrap();
    assert_eq!(root.name.as_deref(), Some("home#index"));
    assert_eq!(keys.len(), 20, "{keys:?}");

    let model = extract_file(
        FrameworkId::Rails,
        "app/models/user.rb",
        &read_fixture("rails", "app/models/user.rb"),
    );
    assert_eq!(model.framework_role.as_deref(), Some("model"));
    let edge_types: Vec<&str> = model.edges.iter().map(|e| e.edge_type.as_str()).collect();
    assert_eq!(
        edge_types,
        vec![
            "rails_has_many",
            "rails_belongs_to",
            "rails_has_one",
            "rails_habtm",
            "rails_validates",
            "rails_validates"
        ]
    );
    assert_eq!(model.edges[0].metadata.as_ref().unwrap()["target"], "posts");
    assert_eq!(model.edges[4].metadata.as_ref().unwrap()["field"], "email");
    assert_eq!(
        model.edges[4].metadata.as_ref().unwrap()["rules"],
        "presence: true, uniqueness: true"
    );
    assert!(model.edges[5]
        .metadata
        .as_ref()
        .unwrap()
        .get("rules")
        .is_none());

    let controller = extract_file(
        FrameworkId::Rails,
        "app/controllers/users_controller.rb",
        &read_fixture("rails", "app/controllers/users_controller.rb"),
    );
    assert_eq!(controller.framework_role.as_deref(), Some("controller"));
    let callbacks = edge_pairs_from_extract(&controller, "rails_before_action");
    // TS scans each callback pattern separately; before_action also matches
    // inside skip_before_action when present. Here: 2 before_action + 1 after_action.
    assert_eq!(callbacks.len(), 3, "{callbacks:?}");

    let migration = extract_file(
        FrameworkId::Rails,
        "db/migrate/20230101000000_create_users.rb",
        &read_fixture("rails", "db/migrate/20230101000000_create_users.rb"),
    );
    assert_eq!(migration.framework_role.as_deref(), Some("migration"));
    assert_eq!(migration.migrations.len(), 1);
    assert_eq!(migration.migrations[0].table_name, "users");
    assert_eq!(migration.migrations[0].operation, "create");
    assert_eq!(
        migration.migrations[0].timestamp.as_deref(),
        Some("20230101000000")
    );
    let cols = migration.migrations[0]
        .columns
        .as_ref()
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(cols.len(), 2);
    assert_eq!(cols[0]["name"], "name");
    assert_eq!(cols[0]["type"], "string");

    let alter = extract_file(
        FrameworkId::Rails,
        "db/migrate/20230202000000_add_age_to_users.rb",
        &read_fixture("rails", "db/migrate/20230202000000_add_age_to_users.rb"),
    );
    let ops: Vec<(&str, &str)> = alter
        .migrations
        .iter()
        .map(|m| (m.table_name.as_str(), m.operation.as_str()))
        .collect();
    assert_eq!(ops, vec![("users", "alter"), ("legacy_users", "drop")]);

    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["rails"]);
    assert_eq!(report.routes_persisted, 20);
    assert_eq!(report.migrations_persisted, 3);
    assert_eq!(report.edges_inserted, 0);
    assert!(report.metadata_only_edges_dropped >= 5);
    assert_eq!(
        store
            .get_file_by_path("app/models/user.rb")
            .unwrap()
            .unwrap()
            .framework_role
            .as_deref(),
        Some("model")
    );
    let roles: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edge_types WHERE name IN \
             ('rails_route','rails_has_many','rails_belongs_to','rails_has_one','rails_habtm','rails_before_action','rails_validates')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(roles, 7);
}

fn edge_pairs_from_extract<'a>(
    result: &'a trace_index::integrations_backend::IntegrationResult,
    edge_type: &str,
) -> Vec<&'a RawEdge> {
    result
        .edges
        .iter()
        .filter(|e| e.edge_type == edge_type)
        .collect()
}

// ── Gin / Echo ───────────────────────────────────────────────────────────

#[test]
fn gin_and_echo_route_extraction_and_persistence() {
    let tmp = fixture_copy("gin");
    assert_eq!(
        detect_repository(tmp.path()).unwrap(),
        vec![FrameworkId::Gin]
    );
    let gin = extract_file(FrameworkId::Gin, "main.go", &read_fixture("gin", "main.go"));
    assert_eq!(gin.framework_role.as_deref(), Some("gin_route"));
    assert_eq!(
        gin.routes
            .iter()
            .map(|r| format!("{} {}", r.method, r.uri))
            .collect::<Vec<_>>(),
        vec![
            "GET /ping",
            "POST /users",
            "GET /items",
            "GET /assets",
            "USE /api",
            "USE /"
        ]
    );
    assert!(gin.edges.is_empty());
    let store = Store::open(tmp.db_path()).unwrap();
    let report = run_backend_integrations(tmp.path(), &store).unwrap();
    assert_eq!(report.frameworks_detected, vec!["gin"]);
    assert_eq!(report.routes_persisted, 6);
    assert_eq!(report.edges_inserted, 0);
    let gin_edges: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM edge_types WHERE name IN ('gin_route','gin_middleware','gin_group')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(gin_edges, 3);

    let tmp2 = fixture_copy("echo");
    assert_eq!(
        detect_repository(tmp2.path()).unwrap(),
        vec![FrameworkId::Echo]
    );
    let echo = extract_file(
        FrameworkId::Echo,
        "main.go",
        &read_fixture("echo", "main.go"),
    );
    assert_eq!(echo.framework_role.as_deref(), Some("echo_route"));
    assert_eq!(
        echo.routes
            .iter()
            .map(|r| format!("{} {}", r.method, r.uri))
            .collect::<Vec<_>>(),
        vec![
            "GET /ping",
            "CONNECT /tunnel",
            "POST /items",
            "GET /assets",
            "USE /v1",
            "USE /",
            "USE /"
        ]
    );
}

#[test]
fn rails_detection_works_without_prepopulated_config_files() {
    // Empty project → not Rails.
    let empty = TempDir::new("rails-detection-empty");
    assert!(!trace_index::integrations_backend::rails::detect_rails(
        empty.path()
    ));

    // Gemfile marker alone is detected (matches the fixed contract).
    let gemfile = TempDir::new("rails-detection-gemfile");
    write_file(
        gemfile.path(),
        "Gemfile",
        "source 'https://rubygems.org'\ngem 'rails'\n",
    );
    assert!(trace_index::integrations_backend::rails::detect_rails(
        gemfile.path()
    ));

    // config/routes.rb marker without a Gemfile is also detected.
    let routes_only = TempDir::new("rails-detection-routes");
    write_file(
        routes_only.path(),
        "config/routes.rb",
        "Rails.application.routes.draw do\nend\n",
    );
    assert!(trace_index::integrations_backend::rails::detect_rails(
        routes_only.path()
    ));

    // A Rails-like directory does not false-positive for unrelated markers.
    let other = TempDir::new("rails-detection-other");
    write_file(other.path(), "package.json", "{}");
    assert!(!trace_index::integrations_backend::rails::detect_rails(
        other.path()
    ));
}

// ── Contract snapshot ────────────────────────────────────────────────────

#[test]
fn backend_integration_extraction_contract_snapshot() {
    let cases = [
        ("laravel", FrameworkId::Laravel),
        ("spring", FrameworkId::Spring),
        ("django", FrameworkId::Django),
        ("flask", FrameworkId::Flask),
        ("fastapi", FrameworkId::FastApi),
        ("sqlalchemy", FrameworkId::SqlAlchemy),
        ("rails", FrameworkId::Rails),
        ("gin", FrameworkId::Gin),
        ("echo", FrameworkId::Echo),
    ];
    let mut snapshot = Map::new();
    for (fixture_name, framework) in cases {
        let root = fixture(fixture_name);
        let detected: Vec<String> = detect_repository(&root)
            .unwrap()
            .into_iter()
            .map(|f| f.name().to_string())
            .collect();
        let extraction = extract_repository(&root, &[framework]).unwrap();
        snapshot.insert(
            fixture_name.to_string(),
            json!({
                "detected": detected,
                "extraction": extraction,
            }),
        );
    }
    assert_contract_matches("backend_integrations.json", &Value::Object(snapshot));
}
