// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Wave 5 content-quality tests for framework integration tool output.
//!
//! Complements `f4_contract.rs` (which locks the original wire snapshots):
//! exercises the previously uncovered success paths (Livewire, Nova, NestJS
//! modules/DI, framework middleware chains) plus deterministic ordering,
//! deduplication, file:line citations, compact fields and clear errors.

use serde_json::{json, Value};

use trace_index::{index_repository, IndexOptions};
use trace_mcp::{Server, ServerOptions};
use trace_testkit::{write_file, TempDir};

const APP_MODULE: &str = r#"import { Module } from '@nestjs/common';

@Module({
  imports: [UsersModule, UsersModule, forwardRef(() => AuthModule)],
  controllers: [UsersController, UsersController],
  providers: [UsersService, UsersService],
  exports: [UsersService],
})
export class AppModule {}
"#;

const USERS_MODULE: &str = r#"import { Module } from '@nestjs/common';

@Module({
  imports: [AuthModule],
  controllers: [UsersController],
  providers: [UsersService],
})
export class UsersModule {}
"#;

const AUTH_MODULE: &str = r#"import { Module } from '@nestjs/common';

@Module({
  imports: [],
  controllers: [],
  providers: [AuthService],
  exports: [AuthService],
})
export class AuthModule {}
"#;

const USERS_CONTROLLER: &str = r#"import { Controller, Get, UseGuards, UseInterceptors } from '@nestjs/common';

@Controller('users')
export class UsersController {
  @UseGuards(AuthGuard, RolesGuard('admin'))
  @UseInterceptors(LogInterceptor)
  @Get()
  findAll() {}
}
"#;

const OTHER_CONTROLLER: &str = r#"import { Controller, UseGuards } from '@nestjs/common';

@Controller('other')
@UseGuards(OtherGuard)
export class OtherController {}
"#;

const POST_MODEL: &str = r#"export class Post {
  id: number;
}
"#;

const REPO_MODEL: &str = r#"export class Repo {
  id: number;
}
"#;

fn setup_main() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("framework-quality", "f4-repo");
    write_file(tmp.path(), "src/app.module.ts", APP_MODULE);
    write_file(tmp.path(), "src/users.module.ts", USERS_MODULE);
    write_file(tmp.path(), "src/auth.module.ts", AUTH_MODULE);
    write_file(tmp.path(), "src/users.controller.ts", USERS_CONTROLLER);
    write_file(tmp.path(), "src/other.controller.ts", OTHER_CONTROLLER);
    write_file(tmp.path(), "src/post.model.ts", POST_MODEL);
    write_file(tmp.path(), "src/repo.model.ts", REPO_MODEL);
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    seed_main(&server);
    (tmp, server)
}

fn call(server: &Server, name: &str, args: Value) -> (bool, Value) {
    let response = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }))
        .expect("tools/call response");
    let result = &response["result"];
    let is_error = result["isError"].as_bool().unwrap_or(false);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tools/call text content");
    let payload: Value = serde_json::from_str(text).expect("tool payload is JSON");
    (is_error, payload)
}

fn ok(server: &Server, name: &str, args: Value) -> Value {
    let (is_error, payload) = call(server, name, args);
    assert!(!is_error, "{name} failed: {payload}");
    payload
}

fn file_id(conn: &rusqlite::Connection, path: &str) -> i64 {
    conn.query_row("SELECT id FROM files WHERE path = ?1", [path], |r| r.get(0))
        .unwrap()
}

fn symbol_id(conn: &rusqlite::Connection, id: &str) -> i64 {
    conn.query_row("SELECT id FROM symbols WHERE symbol_id = ?1", [id], |r| {
        r.get(0)
    })
    .unwrap()
}

fn edge_type_id(conn: &rusqlite::Connection, name: &str) -> i64 {
    conn.query_row("SELECT id FROM edge_types WHERE name = ?1", [name], |r| {
        r.get(0)
    })
    .unwrap()
}

fn ensure_node(conn: &rusqlite::Connection, node_type: &str, ref_id: i64) -> i64 {
    conn.execute(
        "INSERT OR IGNORE INTO nodes (node_type, ref_id) VALUES (?1, ?2)",
        rusqlite::params![node_type, ref_id],
    )
    .unwrap();
    conn.query_row(
        "SELECT id FROM nodes WHERE node_type = ?1 AND ref_id = ?2",
        rusqlite::params![node_type, ref_id],
        |r| r.get(0),
    )
    .unwrap()
}

fn add_edge(
    conn: &rusqlite::Connection,
    source: (i64, &str),
    target: (i64, &str),
    edge_name: &str,
    metadata: Option<Value>,
) {
    let src = ensure_node(conn, source.1, source.0);
    let dst = ensure_node(conn, target.1, target.0);
    conn.execute(
        "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, resolved, resolution_tier, metadata) \
         VALUES (?1, ?2, ?3, 1, 'ast_resolved', ?4)",
        rusqlite::params![
            src,
            dst,
            edge_type_id(conn, edge_name),
            metadata.map(|m| m.to_string())
        ],
    )
    .unwrap();
}

fn seed_main(server: &Server) {
    let conn = server.context().store.connection();
    for path in [
        "src/app.module.ts",
        "src/users.module.ts",
        "src/auth.module.ts",
    ] {
        conn.execute(
            "UPDATE files SET framework_role = 'nest_module' WHERE path = ?1",
            [path],
        )
        .unwrap();
    }
    for path in ["src/users.controller.ts", "src/other.controller.ts"] {
        conn.execute(
            "UPDATE files SET framework_role = 'nest_controller' WHERE path = ?1",
            [path],
        )
        .unwrap();
    }

    let auth_file = file_id(conn, "src/auth.ts");
    let badge_file = file_id(conn, "src/ui/Badge.ts");
    let post_file = file_id(conn, "src/post.model.ts");
    let repo_file = file_id(conn, "src/repo.model.ts");

    // Base fixture metadata (mirrors f4_contract::seed_framework_metadata).
    conn.execute(
        "INSERT INTO components (file_id, name, kind, props, emits, framework) \
         VALUES (?1, 'AuthScreen', 'sfc', '{\"email\":\"string\"}', '[\"submit\"]', 'vue')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO components (file_id, name, kind, framework) \
         VALUES (?1, 'Badge', 'sfc', 'vue')",
        [badge_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO migrations (file_id, table_name, operation, columns, timestamp) \
         VALUES (?1, 'users', 'create', '[{\"name\":\"id\",\"type\":\"integer\",\"primary\":true},{\"name\":\"email\",\"type\":\"string\",\"nullable\":false}]', '2026-01-01')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO migrations (file_id, table_name, operation, columns, timestamp) \
         VALUES (?1, 'users', 'add_index', NULL, '2026-01-02')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, metadata) \
         VALUES (?1, 'User', 'sequelize', 'users', '[{\"name\":\"id\",\"type\":\"integer\"},{\"name\":\"email\",\"type\":\"string\"}]', '{}')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO orm_models (file_id, name, orm, collection_or_table, fields, metadata) \
         VALUES (?1, 'User', 'sequelize', 'users', '[{\"name\":\"id\",\"type\":\"integer\"},{\"name\":\"email\",\"type\":\"string\"}]', '{}')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, kind, options, file_id) \
         VALUES ((SELECT id FROM orm_models WHERE name = 'User' LIMIT 1), NULL, 'Post', 'has_many', '{\"as\":\"posts\"}', ?1)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO rn_screens (file_id, name, component_path, navigator_type, deep_link, metadata) \
         VALUES (?1, 'ProfileScreen', 'ProfileScreen', 'stack', 'app://profile', '{\"navigationCalls\":[\"SettingsScreen\"],\"platformSpecific\":{\"ios\":\"ProfileScreen.ios\"},\"nativeModules\":[\"Camera\"]}')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO rn_screens (file_id, name, component_path, navigator_type, metadata) \
         VALUES (?1, 'SettingsScreen', 'SettingsScreen', 'stack', '{}')",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, middleware, file_id, line) \
         VALUES ('GET', '/api/login', 'auth.login', '{\"middleware\":[\"auth\",\"throttle\"]}', ?1, 10)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, controller_symbol_id, middleware, file_id, line) \
         VALUES ('GET', '/api/orders/{orderId}', 'orders.get', NULL, '{\"middleware\":[\"throttle\"]}', ?1, 12)",
        [auth_file],
    )
    .unwrap();

    // Livewire component seeded on AuthService + duplicate edge evidence.
    let auth_class = symbol_id(conn, "src/auth.ts::AuthService#class");
    let login_sym = symbol_id(conn, "src/auth.ts::AuthService::login#method");
    let format_sym = symbol_id(conn, "src/utils/format.ts::formatEmail#function");
    let sign_sym = symbol_id(conn, "src/token.ts::signToken#function");
    let badge_class = symbol_id(conn, "src/ui/Badge.ts::Badge#class");
    let post_class = symbol_id(conn, "src/post.model.ts::Post#class");
    let repo_class = symbol_id(conn, "src/repo.model.ts::Repo#class");
    let start_sym = symbol_id(conn, "src/session.ts::startSession#function");

    let livewire_meta = json!({
        "properties": [
            {"name": "count", "type": "integer"},
            {"name": "count", "type": "integer"},
            {"name": "label"}
        ],
        "actions": [{"name": "increment"}, {"name": "increment"}],
        "version": "v3"
    });
    conn.execute(
        "UPDATE symbols SET metadata = ?1 WHERE id = ?2",
        rusqlite::params![livewire_meta.to_string(), auth_class],
    )
    .unwrap();
    add_edge(
        conn,
        (auth_class, "symbol"),
        (badge_file, "file"),
        "livewire_renders",
        None,
    );
    add_edge(
        conn,
        (auth_class, "symbol"),
        (format_sym, "symbol"),
        "livewire_dispatches",
        Some(json!({"event": "saved"})),
    );
    add_edge(
        conn,
        (auth_class, "symbol"),
        (sign_sym, "symbol"),
        "livewire_dispatches",
        Some(json!({"event": "saved"})),
    );
    add_edge(
        conn,
        (format_sym, "symbol"),
        (auth_class, "symbol"),
        "livewire_listens",
        Some(json!({"event": "refresh"})),
    );
    add_edge(
        conn,
        (sign_sym, "symbol"),
        (auth_class, "symbol"),
        "livewire_listens",
        Some(json!({"event": "refresh"})),
    );
    add_edge(
        conn,
        (auth_class, "symbol"),
        (badge_class, "symbol"),
        "livewire_child_of",
        None,
    );
    add_edge(
        conn,
        (auth_class, "symbol"),
        (badge_class, "symbol"),
        "livewire_uses_model",
        None,
    );

    // Nova resource seeded on Badge with one non-empty collection so the
    // baseline metadata fallback gate hides the others.
    add_edge(
        conn,
        (badge_class, "symbol"),
        (post_class, "symbol"),
        "nova_resource_for",
        None,
    );
    add_edge(
        conn,
        (badge_class, "symbol"),
        (post_class, "symbol"),
        "nova_field_relationship",
        Some(json!({
            "fieldType": "BelongsTo",
            "label": "Post",
            "attribute": "post",
            "targetFqn": "Post"
        })),
    );
    let nova_meta = json!({
        "actions": ["archive", "archive", "publish"],
        "filters": ["active", "active"],
        "lenses": ["recent"],
        "metrics": ["total", "total"],
        "modelFqn": "Post",
        "fieldRelationships": [
            {"fieldType": "HasMany", "label": "Comments", "attribute": "comments"}
        ]
    });
    conn.execute(
        "UPDATE symbols SET metadata = ?1 WHERE id = ?2",
        rusqlite::params![nova_meta.to_string(), badge_class],
    )
    .unwrap();

    // NestJS DI: AuthService injects Post + Repo (with a duplicate name pair).
    add_edge(
        conn,
        (auth_class, "symbol"),
        (post_class, "symbol"),
        "nest_injects",
        Some(json!({"dependency": "Post"})),
    );
    add_edge(
        conn,
        (auth_class, "symbol"),
        (repo_class, "symbol"),
        "nest_injects",
        Some(json!({"dependency": "Repo"})),
    );
    add_edge(
        conn,
        (start_sym, "symbol"),
        (auth_class, "symbol"),
        "nest_injects",
        Some(json!({"dependency": "AuthService"})),
    );

    // Route for request flow + matching edge-based screen navigation.
    conn.execute(
        "INSERT INTO routes (method, uri, name, handler, controller_symbol_id, middleware, file_id, line) \
         VALUES ('GET', '/api/numeric', 'auth.numeric', 'AuthService::login', ?1, '[\"auth\"]', ?2, 21)",
        rusqlite::params![login_sym, auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, middleware, file_id, line) \
         VALUES ('POST', '/api/users/:id', 'users.update', '{\"middleware\":[\"auth\",\"auth\"]}', ?1, 14)",
        [auth_file],
    )
    .unwrap();

    // State stores with duplicate rows (dedup expected, counts must stay honest).
    conn.execute(
        "INSERT INTO routes (method, uri, name, handler, metadata, file_id, line) \
         VALUES ('STORE', 'zustand:authStore', 'useAuthStore', 'useAuthStore', '{\"stateFields\":[\"token\"]}', ?1, 30)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, name, handler, metadata, file_id, line) \
         VALUES ('STORE', 'zustand:authStore', 'useAuthStore', 'useAuthStore', '{\"stateFields\":[\"token\"]}', ?1, 31)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, file_id, line) \
         VALUES ('DISPATCH', 'action:auth/login', ?1, 32)",
        [auth_file],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO routes (method, uri, file_id, line) \
         VALUES ('DISPATCH', 'action:auth/login', ?1, 33)",
        [auth_file],
    )
    .unwrap();

    // ORM duplicate association for User -> Post.
    let user_model_id: i64 = conn
        .query_row("SELECT id FROM orm_models WHERE name = 'User'", [], |r| {
            r.get(0)
        })
        .unwrap();
    conn.execute(
        "INSERT INTO orm_associations (source_model_id, target_model_id, target_model_name, kind, options, file_id, line) \
         VALUES (?1, NULL, 'Post', 'has_many', '{\"as\":\"posts\"}', ?2, 12)",
        rusqlite::params![user_model_id, auth_file],
    )
    .unwrap();

    // Screen context: edge-only navigation from ProfileScreen -> SettingsScreen.
    let profile_row: i64 = conn
        .query_row(
            "SELECT id FROM rn_screens WHERE name = 'ProfileScreen'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let settings_row: i64 = conn
        .query_row(
            "SELECT id FROM rn_screens WHERE name = 'SettingsScreen'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let profile_meta: String = conn
        .query_row(
            "SELECT metadata FROM rn_screens WHERE id = ?1",
            [profile_row],
            |r| r.get(0),
        )
        .unwrap();
    let mut meta: Value = serde_json::from_str(&profile_meta).unwrap();
    meta["navigationCalls"] = json!(["SettingsScreen", "SettingsScreen"]);
    conn.execute(
        "UPDATE rn_screens SET metadata = ?1 WHERE id = ?2",
        rusqlite::params![meta.to_string(), profile_row],
    )
    .unwrap();
    let profile_node = ensure_node(conn, "rn_screen", profile_row);
    let settings_node = ensure_node(conn, "rn_screen", settings_row);
    conn.execute(
        "INSERT OR IGNORE INTO edges (source_node_id, target_node_id, edge_type_id, resolved, resolution_tier) \
         VALUES (?1, ?2, ?3, 1, 'ast_resolved')",
        rusqlite::params![
            profile_node,
            settings_node,
            edge_type_id(conn, "rn_navigates_to")
        ],
    )
    .unwrap();

    let _ = (post_file, repo_file);
}

fn json_len(server: &Server, name: &str, args: Value) -> usize {
    let (is_error, value) = call(server, name, args);
    if is_error {
        eprintln!("{name} -> error: {value}");
    }
    if std::env::var_os("DUMP_PAYLOADS").is_some() {
        println!(
            "PAYLOAD {name} {}",
            serde_json::to_string(&value).unwrap_or_default()
        );
    }
    serde_json::to_string(&value).map(|s| s.len()).unwrap_or(0)
}

fn measure(label: &str, server: &Server, name: &str, args: Value) -> usize {
    let bytes = json_len(server, name, args);
    println!(
        "MEASURE {label} {name} bytes={bytes} approx_tokens={}",
        bytes / 4
    );
    bytes
}

#[test]
fn measure_baseline_framework_outputs() {
    let (_tmp, server) = setup_main();
    let cases: Vec<(&str, &str, Value)> = vec![
        (
            "app_module",
            "get_module_graph",
            json!({"module_name": "AppModule"}),
        ),
        (
            "livewire",
            "get_livewire_context",
            json!({"component_name": "AuthService"}),
        ),
        (
            "nova",
            "get_nova_resource",
            json!({"resource_name": "Badge"}),
        ),
        (
            "di_tree",
            "get_di_tree",
            json!({"service_name": "AuthService"}),
        ),
        ("state_stores", "get_state_stores", json!({})),
        (
            "model_context",
            "get_model_context",
            json!({"model_name": "User"}),
        ),
        ("schema_all", "get_schema", json!({})),
        (
            "screen_context",
            "get_screen_context",
            json!({"screen_name": "Profile"}),
        ),
        (
            "request_flow_param",
            "get_request_flow",
            json!({"url": "/api/users/42", "method": "POST"}),
        ),
        (
            "request_flow_numeric",
            "get_request_flow",
            json!({"url": "/api/numeric", "method": "GET"}),
        ),
        ("event_graph_all", "get_event_graph", json!({})),
    ];
    let mut total = 0usize;
    for (label, name, args) in cases {
        total += measure(label, &server, name, args);
    }
    println!(
        "MEASURE TOTAL main bytes={total} approx_tokens={}",
        total / 4
    );

    let (_tmp2, express) = setup_express();
    let express_bytes = measure(
        "express_chain",
        &express,
        "get_middleware_chain",
        json!({"url": "/api/users"}),
    );
    let (_tmp3, nest) = setup_nest_middleware();
    let nest_bytes = measure(
        "nest_chain",
        &nest,
        "get_middleware_chain",
        json!({"url": "/users"}),
    );
    let (_tmp4, fastapi) = setup_fastapi();
    let fastapi_bytes = measure(
        "fastapi_chain",
        &fastapi,
        "get_middleware_chain",
        json!({"url": "/items"}),
    );
    let (_tmp5, django) = setup_django();
    let django_bytes = measure(
        "django_chain",
        &django,
        "get_middleware_chain",
        json!({"url": "/admin/"}),
    );
    println!(
        "MEASURE TOTAL middleware bytes={} approx_tokens={}",
        express_bytes + nest_bytes + fastapi_bytes + django_bytes,
        (express_bytes + nest_bytes + fastapi_bytes + django_bytes) / 4
    );
}

fn setup_single_file(
    tag: &str,
    rel_path: &str,
    contents: &str,
    role: &str,
    route: Option<(&str, &str, &str)>,
) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture(tag, "f4-repo");
    write_file(tmp.path(), rel_path, contents);
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    {
        let conn = server.context().store.connection();
        conn.execute(
            "UPDATE files SET framework_role = ?1 WHERE path = ?2",
            rusqlite::params![role, rel_path],
        )
        .unwrap();
        if let Some((method, uri, file_path)) = route {
            let fid = file_id(conn, file_path);
            conn.execute(
                "INSERT INTO routes (method, uri, name, file_id, line) VALUES (?1, ?2, 'route.name', ?3, 7)",
                rusqlite::params![method, uri, fid],
            )
            .unwrap();
        }
    }
    (tmp, server)
}

fn setup_express() -> (TempDir, Server) {
    setup_single_file(
        "express-quality",
        "src/express-app.ts",
        r#"const app = express();
app.use(express.json());
app.use('/api', auth);
app.use('/api', auth);
app.use('/api', requireAdmin);
app.get('/api/users', listUsers);
"#,
        "express_router",
        Some(("GET", "/api/users", "src/express-app.ts")),
    )
}

fn setup_nest_middleware() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("nest-middleware-quality", "f4-repo");
    write_file(
        tmp.path(),
        "src/users.controller.ts",
        r#"import { Controller, UseGuards, UseInterceptors } from '@nestjs/common';
@Controller('users')
@UseGuards(AuthGuard, RolesGuard('admin'))
@UseInterceptors(LogInterceptor)
export class UsersController {}
"#,
    );
    write_file(
        tmp.path(),
        "src/other.controller.ts",
        r#"import { Controller, UseGuards } from '@nestjs/common';
@Controller('other')
@UseGuards(OtherGuard)
export class OtherController {}
"#,
    );
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    {
        let conn = server.context().store.connection();
        for path in ["src/users.controller.ts", "src/other.controller.ts"] {
            conn.execute(
                "UPDATE files SET framework_role = 'nest_controller' WHERE path = ?1",
                [path],
            )
            .unwrap();
        }
        let fid = file_id(conn, "src/users.controller.ts");
        conn.execute(
            "INSERT INTO routes (method, uri, name, file_id, line) VALUES ('GET', '/users', 'users.list', ?1, 5)",
            [fid],
        )
        .unwrap();
    }
    (tmp, server)
}

fn setup_fastapi() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("fastapi-quality", "f4-repo");
    write_file(
        tmp.path(),
        "src/main.py",
        r#"app = FastAPI()
app.add_middleware(CORSMiddleware)
app.add_middleware(CORSMiddleware)
"#,
    );
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    seed_fastapi(&server);
    (tmp, server)
}

fn seed_fastapi(server: &Server) {
    let conn = server.context().store.connection();
    conn.execute(
        "UPDATE files SET framework_role = 'fastapi_app' WHERE path = 'src/main.py'",
        [],
    )
    .unwrap();
    // Two depends edges from unrelated files: only the matched route's file
    // dependency should be reported.
    let start = symbol_id(conn, "src/session.ts::startSession#function");
    let format = symbol_id(conn, "src/utils/format.ts::formatEmail#function");
    add_edge(
        conn,
        (format, "symbol"),
        (start, "symbol"),
        "fastapi_depends",
        None,
    );
    let main_fid = file_id(conn, "src/main.py");
    conn.execute(
        "INSERT INTO routes (method, uri, name, file_id, line) VALUES ('GET', '/items', 'items.list', ?1, 9)",
        [main_fid],
    )
    .unwrap();
}

fn setup_django() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("django-quality", "f4-repo");
    write_file(
        tmp.path(),
        "project/settings.py",
        r#"MIDDLEWARE = [
    'django.middleware.security.SecurityMiddleware',
    'app.AuthMiddleware',
    'app.AuthMiddleware',
]
"#,
    );
    write_file(
        tmp.path(),
        "project/settings_prod.py",
        r#"MIDDLEWARE = [
    'app.AuthMiddleware',
    'app.MetricsMiddleware',
]
"#,
    );
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let mut server_options = ServerOptions::from_env();
    server_options.preset = Some("full".to_string());
    let server = Server::with_options(tmp.path(), tmp.db_path(), server_options).unwrap();
    {
        let conn = server.context().store.connection();
        let fid = file_id(conn, "project/settings.py");
        conn.execute(
            "UPDATE files SET framework_role = 'django_settings' WHERE path = 'project/settings.py'",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO routes (method, uri, name, file_id, line) VALUES ('GET', '/admin/', 'admin.index', ?1, 3)",
            [fid],
        )
        .unwrap();
    }
    (tmp, server)
}

// ── Assertions on the improved content quality ─────────────────────────────

#[test]
fn module_graph_unwraps_forward_ref_dedups_and_cites_lines() {
    let (_tmp, server) = setup_main();
    let payload = ok(
        &server,
        "get_module_graph",
        json!({"module_name": "AppModule"}),
    );
    assert_eq!(payload["rootModule"], "AppModule");
    let modules = payload["modules"].as_array().unwrap();
    assert_eq!(modules.len(), 3, "AppModule + 2 unique imported modules");
    let app = &modules[0];
    assert_eq!(app["name"], "AppModule");
    // forwardRef(() => AuthModule) unwrapped, UsersModule duplicate removed.
    assert_eq!(app["imports"], json!(["UsersModule", "AuthModule"]));
    assert_eq!(app["controllers"], json!(["UsersController"]));
    assert_eq!(app["providers"], json!(["UsersService"]));
    assert!(
        app["line"].as_i64().is_some(),
        "module entry should carry a file:line citation"
    );
    // Deterministic BFS order: root, then direct imports.
    assert_eq!(modules[1]["name"], "UsersModule");
    assert_eq!(modules[2]["name"], "AuthModule");
}

#[test]
fn livewire_context_dedups_properties_actions_and_events() {
    let (_tmp, server) = setup_main();
    let payload = ok(
        &server,
        "get_livewire_context",
        json!({"component_name": "AuthService"}),
    );
    assert_eq!(
        payload["properties"],
        json!([
            {"name": "count", "type": "integer"},
            {"name": "label"}
        ])
    );
    assert_eq!(payload["actions"], json!([{"name": "increment"}]));
    assert_eq!(payload["events"]["dispatches"], json!(["saved"]));
    assert_eq!(payload["events"]["listens"], json!(["refresh"]));
    assert_eq!(payload["child_components"], json!(["Badge"]));
    assert_eq!(payload["uses_model"], "Badge");
}

#[test]
fn nova_resource_dedups_fields_and_named_sets() {
    let (_tmp, server) = setup_main();
    let payload = ok(
        &server,
        "get_nova_resource",
        json!({"resource_name": "Badge"}),
    );
    assert_eq!(payload["actions"], json!(["archive", "publish"]));
    assert_eq!(payload["filters"], json!(["active"]));
    assert_eq!(payload["lenses"], json!(["recent"]));
    assert_eq!(payload["metrics"], json!(["total"]));
    assert_eq!(payload["fields"].as_array().unwrap().len(), 1);
    assert_eq!(payload["model"]["name"], "Post");
}

#[test]
fn state_stores_dedup_and_report_honest_counts() {
    let (_tmp, server) = setup_main();
    let payload = ok(&server, "get_state_stores", json!({}));
    assert_eq!(payload["stores"].as_array().unwrap().len(), 1);
    assert_eq!(payload["dispatches"].as_array().unwrap().len(), 1);
    assert_eq!(payload["totalStores"], 1);
    assert_eq!(payload["totalDispatches"], 1);
}

#[test]
fn model_context_dedups_relationships() {
    let (_tmp, server) = setup_main();
    let payload = ok(&server, "get_model_context", json!({"model_name": "User"}));
    let rels = payload["relationships"].as_array().unwrap();
    assert_eq!(rels.len(), 1, "duplicate has_many association collapses");
    assert_eq!(rels[0]["type"], "has_many");
    assert_eq!(rels[0]["relatedModel"], "Post");
    assert_eq!(rels[0]["method"], "posts");
}

#[test]
fn schema_dedups_orm_models() {
    let (_tmp, server) = setup_main();
    let payload = ok(&server, "get_schema", json!({}));
    let orm = payload["ormSchemas"].as_array().unwrap();
    assert_eq!(orm.len(), 1, "duplicate orm_models row collapses");
    assert_eq!(orm[0]["name"], "User");
    assert_eq!(orm[0]["collection"], "users");
}

#[test]
fn screen_context_folds_edges_and_dedups_navigation() {
    let (_tmp, server) = setup_main();
    let payload = ok(
        &server,
        "get_screen_context",
        json!({"screen_name": "Profile"}),
    );
    assert_eq!(payload["screen"], "ProfileScreen");
    assert_eq!(payload["navigatesTo"], json!(["SettingsScreen"]));
    assert_eq!(payload["navigatedFrom"], json!([]));
}

#[test]
fn request_flow_matches_parameterized_routes_and_resolves_controllers() {
    let (_tmp, server) = setup_main();
    let param = ok(
        &server,
        "get_request_flow",
        json!({"url": "/api/users/42", "method": "POST"}),
    );
    assert_eq!(param["steps"][0]["details"]["uri"], "/api/users/:id");
    let mw: Vec<&str> = param["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["type"] == "middleware")
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert_eq!(mw, vec!["auth"], "duplicate middleware collapses");

    // `controller_symbol_id` is a numeric row id, not a stringified name.
    let numeric = ok(
        &server,
        "get_request_flow",
        json!({"url": "/api/numeric", "method": "GET"}),
    );
    let controller = numeric["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["type"] == "controller")
        .expect("controller step present");
    assert_eq!(controller["name"], "AuthService@login");
    assert_eq!(
        controller["symbolId"],
        "src/auth.ts::AuthService::login#method"
    );
}

#[test]
fn express_chain_is_scoped_and_deduped() {
    let (_tmp, server) = setup_express();
    let payload = ok(
        &server,
        "get_middleware_chain",
        json!({"url": "/api/users"}),
    );
    let names: Vec<&str> = payload["chain"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(names, vec!["express.json()", "auth", "requireAdmin"]);
}

#[test]
fn nest_chain_is_scoped_to_matched_controller_and_unwraps_args() {
    let (_tmp, server) = setup_nest_middleware();
    let payload = ok(&server, "get_middleware_chain", json!({"url": "/users"}));
    let names: Vec<&str> = payload["chain"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(names, vec!["AuthGuard", "RolesGuard", "LogInterceptor"]);
    assert!(
        !names.contains(&"OtherGuard"),
        "guards from an unrelated controller must not leak"
    );
    assert!(
        !names.iter().any(|n| n.contains('(')),
        "decorator call arguments should be stripped"
    );
}

#[test]
fn fastapi_chain_is_scoped_to_matched_route_file() {
    let (_tmp, server) = setup_fastapi();
    let payload = ok(&server, "get_middleware_chain", json!({"url": "/items"}));
    let names: Vec<&str> = payload["chain"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(names, vec!["CORSMiddleware"]);
    assert!(
        !names.contains(&"formatEmail"),
        "depends edge from an unrelated file must not leak"
    );
}

#[test]
fn django_chain_dedups_middleware() {
    let (_tmp, server) = setup_django();
    let payload = ok(&server, "get_middleware_chain", json!({"url": "/admin/"}));
    let names: Vec<&str> = payload["chain"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "django.middleware.security.SecurityMiddleware",
            "app.AuthMiddleware"
        ]
    );
}

#[test]
fn not_found_errors_include_actionable_candidates() {
    let (_tmp, server) = setup_main();
    let (is_error, payload) = call(
        &server,
        "get_request_flow",
        json!({"url": "/api/missing", "method": "GET"}),
    );
    assert!(is_error);
    let msg = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("available routes"),
        "route error should list candidates: {msg}"
    );
    assert!(msg.contains("/api/login"), "candidate path missing: {msg}");

    let (is_error, payload) = call(
        &server,
        "get_module_graph",
        json!({"module_name": "NopeModule"}),
    );
    assert!(is_error);
    let msg = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("AppModule"),
        "module error should list known modules: {msg}"
    );

    let (is_error, payload) = call(
        &server,
        "get_screen_context",
        json!({"screen_name": "MissingScreen"}),
    );
    assert!(is_error);
    let msg = payload["error"]["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("ProfileScreen"),
        "screen error should list known screens: {msg}"
    );
}

#[test]
fn framework_outputs_are_deterministic() {
    let (_tmp, server) = setup_main();
    let calls: Vec<(&str, Value)> = vec![
        ("get_module_graph", json!({"module_name": "AppModule"})),
        (
            "get_livewire_context",
            json!({"component_name": "AuthService"}),
        ),
        ("get_nova_resource", json!({"resource_name": "Badge"})),
        ("get_di_tree", json!({"service_name": "AuthService"})),
        ("get_state_stores", json!({})),
        ("get_model_context", json!({"model_name": "User"})),
        ("get_schema", json!({})),
        ("get_screen_context", json!({"screen_name": "Profile"})),
        (
            "get_request_flow",
            json!({"url": "/api/users/42", "method": "POST"}),
        ),
    ];
    for (name, args) in calls {
        let first = ok(&server, name, args.clone());
        let second = ok(&server, name, args);
        assert_eq!(first, second, "{name} output must be stable across calls");
    }
}

#[test]
fn module_graph_only_unwraps_forward_ref_arrows() {
    let (_tmp, server) = setup_single_file(
        "nest-arrow-entry",
        "src/factory.module.ts",
        r#"import { Module } from '@nestjs/common';

@Module({
  imports: [
    TypeOrmModule.forRootAsync({ useFactory: () => createConfig() }),
    forwardRef(() => AuthModule),
  ],
  controllers: [],
  providers: [],
})
export class FactoryModule {}
"#,
        "nest_module",
        None,
    );
    let payload = ok(
        &server,
        "get_module_graph",
        json!({"module_name": "FactoryModule"}),
    );
    assert_eq!(
        payload["modules"][0]["imports"],
        json!(["TypeOrmModule.forRootAsync", "AuthModule"]),
        "arrow functions inside call args must not hijack the simplified entry"
    );
}

#[test]
fn route_specificity_ignores_parameter_name_length() {
    let (_tmp, server) = setup_single_file(
        "route-specificity",
        "src/routes.ts",
        "export const routes = [];\n",
        "express_router",
        Some((
            "GET",
            "/api/:organization/users/:identifier",
            "src/routes.ts",
        )),
    );
    {
        let conn = server.context().store.connection();
        let fid = file_id(conn, "src/routes.ts");
        conn.execute(
            "INSERT INTO routes (method, uri, name, file_id, line) \
             VALUES ('GET', '/api/acme/users/:id', 'users.acme', ?1, 11)",
            [fid],
        )
        .unwrap();
    }
    let payload = ok(
        &server,
        "get_request_flow",
        json!({"url": "/api/acme/users/42", "method": "GET"}),
    );
    assert_eq!(
        payload["steps"][0]["details"]["uri"], "/api/acme/users/:id",
        "more literal path text must beat long parameter names"
    );
}

#[test]
fn route_pattern_question_mark_is_not_treated_as_query() {
    let (_tmp, server) = setup_single_file(
        "route-question-mark",
        "src/routes.ts",
        "export const routes = [];\n",
        "express_router",
        Some(("GET", "/ab?cd", "src/routes.ts")),
    );
    let (is_error, payload) = call(
        &server,
        "get_request_flow",
        json!({"url": "/ab", "method": "GET"}),
    );
    assert!(
        is_error,
        "request /ab must not falsely match indexed pattern /ab?cd: {payload}"
    );
}

#[test]
fn module_graph_picks_class_after_module_decorator() {
    let (_tmp, server) = setup_single_file(
        "nest-helper-class",
        "src/helper.module.ts",
        r#"import { Module } from '@nestjs/common';

class Helper {}

@Module({
  imports: [],
  controllers: [],
  providers: [],
})
export class HelperModule {}
"#,
        "nest_module",
        None,
    );
    let payload = ok(
        &server,
        "get_module_graph",
        json!({"module_name": "HelperModule"}),
    );
    assert_eq!(payload["modules"][0]["name"], "HelperModule");
    assert_eq!(payload["modules"][0]["file"], "src/helper.module.ts");
}
