// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Graph-parity tests for WP-E2 (web/framework integrations batch 2).
//!
//! Each fixture repository under `rust/fixtures/integrations/web/<name>/`
//! is indexed end-to-end and the integration-owned graph (file roles, routes,
//! components, ORM models/associations, integration edges and GraphQL/Vue
//! symbols) is compared against the recorded graph snapshot in
//! `rust/fixtures/integrations/web/expected/<name>.json`.
//!
//! Refresh snapshots after an intentional contract change with:
//! `UPDATE_WEB_GRAPH=1 cargo test -p trace-index --test web_integrations`

use std::collections::HashMap;
use std::fs;

use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use trace_index::integrations_web::model::WEB_EDGE_TYPES;
use trace_index::{index_repository, IndexOptions};
use trace_store::Store;
use trace_testkit::TempDir;

fn fixture(name: &str) -> TempDir {
    TempDir::from_fixture(&format!("web-{name}"), &format!("integrations/web/{name}"))
}

fn json_opt(raw: Option<String>) -> Value {
    raw.and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null)
}

fn node_desc(conn: &rusqlite::Connection, node_id: i64) -> String {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap();
    let Some((node_type, ref_id)) = row else {
        return format!("missing:{node_id}");
    };
    match node_type.as_str() {
        "symbol" => conn
            .query_row(
                "SELECT symbol_id FROM symbols WHERE id = ?1",
                [ref_id],
                |r| r.get::<_, String>(0),
            )
            .map(|id| format!("symbol:{id}"))
            .unwrap_or_else(|_| format!("symbol:#{ref_id}")),
        "file" => conn
            .query_row("SELECT path FROM files WHERE id = ?1", [ref_id], |r| {
                r.get::<_, String>(0)
            })
            .map(|path| format!("file:{path}"))
            .unwrap_or_else(|_| format!("file:#{ref_id}")),
        "orm_model" => conn
            .query_row("SELECT name FROM orm_models WHERE id = ?1", [ref_id], |r| {
                r.get::<_, String>(0)
            })
            .map(|name| format!("orm_model:{name}"))
            .unwrap_or_else(|_| format!("orm_model:#{ref_id}")),
        other => format!("{other}:#{ref_id}"),
    }
}

fn graph_snapshot(store: &Store) -> Value {
    let conn = store.connection();

    // Files + framework roles.
    let mut files: Vec<Value> = Vec::new();
    {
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
        for row in rows {
            let (path, language, framework_role) = row.unwrap();
            files.push(json!({
                "path": path,
                "language": language,
                "framework_role": framework_role,
            }));
        }
    }

    // Routes.
    let mut routes: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, r.method, r.uri, r.name, r.handler, r.middleware, r.metadata, r.line \
                 FROM routes r JOIN files f ON f.id = r.file_id \
                 ORDER BY f.path, r.method, r.uri, r.metadata, r.line",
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
                    r.get::<_, Option<i64>>(7)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (file, method, uri, name, handler, middleware, metadata, line) = row.unwrap();
            routes.push(json!({
                "file": file,
                "method": method,
                "uri": uri,
                "name": name,
                "handler": handler,
                "middleware": json_opt(middleware),
                "metadata": json_opt(metadata),
                "line": line,
            }));
        }
    }

    // Components.
    let mut components: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, c.name, c.kind, c.props, c.emits, c.slots, c.composables, c.framework \
                 FROM components c JOIN files f ON f.id = c.file_id \
                 ORDER BY f.path, c.name, c.kind, c.framework",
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
                    r.get::<_, String>(7)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (file, name, kind, props, emits, slots, composables, framework) = row.unwrap();
            components.push(json!({
                "file": file,
                "name": name,
                "kind": kind,
                "props": json_opt(props),
                "emits": json_opt(emits),
                "slots": json_opt(slots),
                "composables": json_opt(composables),
                "framework": framework,
            }));
        }
    }

    // ORM models.
    let mut orm_models: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, m.name, m.orm, m.collection_or_table, m.fields, m.options, m.metadata \
                 FROM orm_models m JOIN files f ON f.id = m.file_id \
                 ORDER BY f.path, m.name, m.orm",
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
        for row in rows {
            let (file, name, orm, collection, fields, options, metadata) = row.unwrap();
            orm_models.push(json!({
                "file": file,
                "name": name,
                "orm": orm,
                "collection_or_table": collection,
                "fields": json_opt(fields),
                "options": json_opt(options),
                "metadata": json_opt(metadata),
            }));
        }
    }

    // ORM associations.
    let mut orm_associations: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT sf.path, sm.name, a.target_model_name, a.kind, a.options, tm.name \
                 FROM orm_associations a \
                 JOIN orm_models sm ON sm.id = a.source_model_id \
                 JOIN files sf ON sf.id = sm.file_id \
                 LEFT JOIN orm_models tm ON tm.id = a.target_model_id \
                 ORDER BY sf.path, sm.name, a.target_model_name, a.kind",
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
                ))
            })
            .unwrap();
        for row in rows {
            let (file, source, target, kind, options, resolved) = row.unwrap();
            orm_associations.push(json!({
                "file": file,
                "source": source,
                "target": target,
                "target_resolved": resolved,
                "kind": kind,
                "options": json_opt(options),
            }));
        }
    }

    // Integration edges only (owned edge types).
    let placeholders: Vec<String> = WEB_EDGE_TYPES.iter().map(|_| "?".to_string()).collect();
    let sql = format!(
        "SELECT et.name, e.source_node_id, e.target_node_id, e.resolved, e.resolution_tier, \
                e.confidence, e.metadata \
         FROM edges e JOIN edge_types et ON et.id = e.edge_type_id \
         WHERE et.name IN ({}) ORDER BY et.name, e.source_node_id, e.target_node_id",
        placeholders.join(",")
    );
    let mut edges: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(&sql).unwrap();
        let rows = stmt
            .query_map(rusqlite::params_from_iter(WEB_EDGE_TYPES.iter()), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (edge_type, source_id, target_id, resolved, tier, confidence, metadata) =
                row.unwrap();
            edges.push(json!({
                "type": edge_type,
                "source": node_desc(conn, source_id),
                "target": node_desc(conn, target_id),
                "resolved": resolved,
                "resolution_tier": tier,
                "confidence": (confidence * 1000.0).round() / 1000.0,
                "metadata": json_opt(metadata),
            }));
        }
    }
    edges.sort_by(|a, b| {
        let key = |v: &Value| {
            format!(
                "{}|{}|{}|{}",
                v["type"], v["source"], v["target"], v["metadata"]
            )
        };
        key(a).cmp(&key(b))
    });

    // GraphQL SDL / resolver symbols (standalone .graphql, @embedded SDL,
    // and resolver functions).
    let mut graphql_symbols: Vec<Value> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, s.symbol_id, s.name, s.kind, s.fqn, s.signature, s.parent_id, \
                        s.line_start, s.line_end, s.metadata \
                 FROM symbols s JOIN files f ON f.id = s.file_id \
                 WHERE f.path LIKE '%.graphql' OR s.symbol_id LIKE '%@embedded%' \
                    OR s.metadata LIKE '%resolverType%' \
                 ORDER BY f.path, s.line_start, s.line_end, s.symbol_id",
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
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            })
            .unwrap();
        for row in rows {
            let (
                file,
                symbol_id,
                name,
                kind,
                fqn,
                signature,
                parent_id,
                line_start,
                line_end,
                metadata,
            ) = row.unwrap();
            let parent_symbol: Option<String> = match parent_id {
                Some(pid) => conn
                    .query_row("SELECT symbol_id FROM symbols WHERE id = ?1", [pid], |r| {
                        r.get(0)
                    })
                    .optional()
                    .unwrap(),
                None => None,
            };
            graphql_symbols.push(json!({
                "file": file,
                "symbol_id": symbol_id,
                "name": name,
                "kind": kind,
                "fqn": fqn,
                "signature": signature,
                "parent_symbol_id": parent_symbol,
                "line_start": line_start,
                "line_end": line_end,
                "metadata": json_opt(metadata),
            }));
        }
    }

    json!({
        "files": files,
        "routes": routes,
        "components": components,
        "orm_models": orm_models,
        "orm_associations": orm_associations,
        "edges": edges,
        "graphql_symbols": graphql_symbols,
    })
}

fn run_fixture(name: &str) -> Value {
    let tmp = fixture(name);
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).expect("index fixture");
    assert_eq!(
        report.files_failed, 0,
        "{name}: indexing errors: {:?}",
        report.errors
    );
    let store = Store::open(&options.db_path).unwrap();
    graph_snapshot(&store)
}

fn assert_graph_snapshot(name: &str) -> Value {
    let actual = run_fixture(name);
    let expected_path =
        trace_testkit::fixture_path(&format!("integrations/web/expected/{name}.json"));
    if std::env::var("UPDATE_WEB_GRAPH").is_ok() {
        fs::create_dir_all(expected_path.parent().unwrap()).unwrap();
        let rendered = serde_json::to_string_pretty(&actual).unwrap();
        fs::write(&expected_path, format!("{rendered}\n")).unwrap();
        return actual;
    }
    let raw = fs::read_to_string(&expected_path).unwrap_or_else(|e| {
        panic!(
            "missing graph snapshot {} ({e}); run UPDATE_WEB_GRAPH=1 cargo test -p trace-index --test web_integrations",
            expected_path.display()
        )
    });
    let expected: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        actual, expected,
        "graph parity mismatch for fixture {name} (run UPDATE_WEB_GRAPH=1 only after confirming intentional contract changes)"
    );
    actual
}

fn edges_of_type<'a>(graph: &'a Value, edge_type: &str) -> Vec<&'a Value> {
    graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["type"] == edge_type)
        .collect()
}

fn routes_for<'a>(graph: &'a Value, file: &str) -> Vec<&'a Value> {
    graph["routes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["file"] == file)
        .collect()
}

fn role_for<'a>(graph: &'a Value, file: &str) -> Option<&'a str> {
    graph["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == file)
        .and_then(|f| f["framework_role"].as_str())
}

#[test]
fn express_app_graph_parity() {
    let graph = assert_graph_snapshot("express-app");
    let routes = routes_for(&graph, "src/express/app.ts");
    let pairs: Vec<(String, String)> = routes
        .iter()
        .map(|r| {
            (
                r["method"].as_str().unwrap().to_string(),
                r["uri"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("GET".to_string(), "/health".to_string()),
            ("POST".to_string(), "/users".to_string()),
        ]
    );
    assert_eq!(
        role_for(&graph, "src/express/app.ts"),
        Some("express_router")
    );
    assert_eq!(
        role_for(&graph, "src/express/middleware.ts"),
        Some("express_middleware")
    );
    assert_eq!(
        role_for(&graph, "src/express/error.ts"),
        Some("express_error_handler")
    );
    assert_eq!(
        role_for(&graph, "src/express/param.ts"),
        Some("express_param_handler")
    );
    // Express declared edge types are never emitted.
    for t in [
        "express_route",
        "express_middleware",
        "express_mounts",
        "express_error_handler",
        "express_param_handler",
    ] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }
}

#[test]
fn hono_app_graph_parity() {
    let graph = assert_graph_snapshot("hono-app");
    let routes = routes_for(&graph, "src/hono/app.ts");
    let pairs: Vec<(&str, &str)> = routes
        .iter()
        .map(|r| (r["method"].as_str().unwrap(), r["uri"].as_str().unwrap()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("GET", "/hello"),
            ("POST", "/submit"),
            ("USE", "/"),
            ("USE", "/admin/*"),
            ("USE", "/api"),
        ]
    );
    assert_eq!(role_for(&graph, "src/hono/app.ts"), Some("hono_route"));
    let mw = routes_for(&graph, "src/hono/middleware.ts");
    assert_eq!(mw.len(), 1);
    assert_eq!(mw[0]["method"], "USE");
    assert_eq!(mw[0]["uri"], "/api/*");
    assert_eq!(
        role_for(&graph, "src/hono/middleware.ts"),
        Some("hono_middleware")
    );
    for t in ["hono_route", "hono_middleware"] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }
}

#[test]
fn fastify_app_graph_parity() {
    let graph = assert_graph_snapshot("fastify-app");
    let routes = routes_for(&graph, "src/fastify/app.ts");
    let pairs: Vec<(&str, &str)> = routes
        .iter()
        .map(|r| (r["method"].as_str().unwrap(), r["uri"].as_str().unwrap()))
        .collect();
    assert_eq!(pairs, vec![("GET", "/ping"), ("PUT", "/items/:id")]);
    assert_eq!(
        role_for(&graph, "src/fastify/app.ts"),
        Some("fastify_route")
    );
    assert_eq!(
        role_for(&graph, "src/fastify/hooks.ts"),
        Some("fastify_hook")
    );
    assert_eq!(
        role_for(&graph, "src/fastify/plugins.ts"),
        Some("fastify_plugin")
    );
    for t in ["fastify_route", "fastify_hook", "fastify_plugin"] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }
}

#[test]
fn nestjs_app_graph_parity() {
    let graph = assert_graph_snapshot("nestjs-app");
    let nest_routes = routes_for(&graph, "src/nest/users.controller.ts");
    let nest_pairs: Vec<(&str, &str)> = nest_routes
        .iter()
        .map(|r| (r["method"].as_str().unwrap(), r["uri"].as_str().unwrap()))
        .collect();
    assert_eq!(
        nest_pairs,
        vec![("GET", "/users"), ("GET", "/users/:id"), ("POST", "/users")]
    );
    assert_eq!(
        role_for(&graph, "src/nest/users.controller.ts"),
        Some("nest_controller")
    );
    assert_eq!(
        role_for(&graph, "src/nest/users.module.ts"),
        Some("nest_module")
    );
    assert_eq!(
        role_for(&graph, "src/nest/users.service.ts"),
        Some("nest_injectable")
    );

    let injects = edges_of_type(&graph, "nest_injects");
    assert_eq!(injects.len(), 1);
    assert_eq!(
        injects[0]["source"],
        "symbol:src/nest/users.controller.ts::UsersController#class"
    );
    assert_eq!(
        injects[0]["target"],
        "symbol:src/nest/users.service.ts::UsersService#class"
    );
    assert_eq!(
        injects[0]["metadata"],
        json!({ "dependency": "UsersService" })
    );
    assert_eq!(injects[0]["resolution_tier"], "ast_resolved");
    assert_eq!(injects[0]["confidence"], 0.95);

    let imports = edges_of_type(&graph, "nest_module_imports");
    assert_eq!(imports.len(), 1);
    assert_eq!(
        imports[0]["source"],
        "symbol:src/nest/users.module.ts::UsersModule#class"
    );
    assert_eq!(
        imports[0]["target"],
        "symbol:src/nest/users.module.ts::UsersModule#class"
    );
    let provides = edges_of_type(&graph, "nest_provides");
    assert_eq!(provides.len(), 1);
    assert_eq!(
        provides[0]["target"],
        "symbol:src/nest/users.service.ts::UsersService#class"
    );

    let gw = edges_of_type(&graph, "nest_gateway_event");
    assert_eq!(gw.len(), 1);
    assert_eq!(gw[0]["resolution_tier"], "ast_inferred");
    assert_eq!(gw[0]["confidence"], 0.7);
    assert_eq!(
        gw[0]["metadata"],
        json!({ "count": 2, "events": ["ping", "join"], "namespace": "events" })
    );
    assert_eq!(
        gw[0]["source"],
        "symbol:src/nest/events.gateway.ts::EventsGateway#class"
    );
    let msg = edges_of_type(&graph, "nest_message_pattern");
    assert_eq!(msg.len(), 1);
    assert_eq!(
        msg[0]["metadata"],
        json!({ "count": 2, "patterns": ["order.create", "order.cancel"] })
    );
    let evt = edges_of_type(&graph, "nest_event_pattern");
    assert_eq!(evt.len(), 1);
    assert_eq!(
        evt[0]["metadata"],
        json!({ "count": 1, "patterns": ["order.paid"] })
    );
    // Guards/pipes/interceptors are declared but never emitted.
    for t in ["nest_guards", "nest_pipes", "nest_interceptors"] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }

    // Gateway namespace + events are routes.
    let gw_routes = routes_for(&graph, "src/nest/events.gateway.ts");
    let gw_pairs: Vec<(&str, &str)> = gw_routes
        .iter()
        .map(|r| (r["method"].as_str().unwrap(), r["uri"].as_str().unwrap()))
        .collect();
    assert_eq!(
        gw_pairs,
        vec![("NAMESPACE", "events"), ("WS", "join"), ("WS", "ping")]
    );
    let order_routes = routes_for(&graph, "src/nest/orders.controller.ts");
    let order_pairs: Vec<(&str, &str)> = order_routes
        .iter()
        .map(|r| (r["method"].as_str().unwrap(), r["uri"].as_str().unwrap()))
        .collect();
    assert_eq!(
        order_pairs,
        vec![
            ("EVT", "order.paid"),
            ("MSG", "order.cancel"),
            ("MSG", "order.create")
        ]
    );
}

#[test]
fn validation_app_graph_parity() {
    let graph = assert_graph_snapshot("validation-app");
    let zod_routes = routes_for(&graph, "src/validation/user.schema.ts");
    assert_eq!(zod_routes.len(), 1);
    assert_eq!(zod_routes[0]["method"], "SCHEMA");
    assert_eq!(zod_routes[0]["uri"], "zod:userSchema");
    assert_eq!(
        zod_routes[0]["metadata"]["fields"],
        json!([
            { "name": "name", "type": "string" },
            { "name": "age", "type": "number?" },
            { "name": "nickname", "type": "string | null" },
        ])
    );
    assert_eq!(
        role_for(&graph, "src/validation/user.schema.ts"),
        Some("zod_schema")
    );
    // zod_schema edge type declared but never emitted.
    assert!(edges_of_type(&graph, "zod_schema").is_empty());

    let dto_routes = routes_for(&graph, "src/validation/create-user.dto.ts");
    assert_eq!(dto_routes.len(), 2);
    assert_eq!(dto_routes[0]["uri"], "class-validator:AddressDto");
    assert_eq!(dto_routes[1]["uri"], "class-validator:CreateUserDto");
    assert_eq!(
        dto_routes[1]["metadata"]["fields"],
        json!([
            { "name": "email", "optional": false, "type": "string", "validators": ["IsEmail"] },
            { "name": "name", "optional": true, "type": "string", "validators": ["IsOptional", "IsString"] },
            { "name": "address", "optional": false, "type": "AddressDto", "validators": ["ValidateNested"] },
        ])
    );
    let nested = edges_of_type(&graph, "class_validator_nested");
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0]["resolution_tier"], "ast_inferred");
    assert_eq!(nested[0]["confidence"], 0.7);
    assert_eq!(
        nested[0]["metadata"],
        json!({ "via": "ValidateNested+Type" })
    );
    assert_eq!(
        nested[0]["source"],
        "symbol:src/validation/create-user.dto.ts::CreateUserDto#class"
    );
    assert_eq!(
        nested[0]["target"],
        "symbol:src/validation/create-user.dto.ts::AddressDto#class"
    );
    let dto_fields = edges_of_type(&graph, "class_validator_field");
    assert_eq!(dto_fields.len(), 2);
    assert!(dto_fields
        .iter()
        .all(|e| e["resolution_tier"] == "ast_inferred"));
    assert!(dto_fields.iter().all(|e| e["source"] == e["target"]));
}

#[test]
fn state_app_graph_parity() {
    let graph = assert_graph_snapshot("state-app");
    let state_routes = routes_for(&graph, "src/state/counter.store.ts");
    assert_eq!(state_routes.len(), 1);
    assert_eq!(state_routes[0]["method"], "STORE");
    assert_eq!(state_routes[0]["uri"], "zustand:useCounterStore");
    assert_eq!(state_routes[0]["handler"], "useCounterStore");
    assert_eq!(
        state_routes[0]["metadata"],
        json!({ "stateFields": ["count"], "actions": ["increment"] })
    );
    assert_eq!(
        role_for(&graph, "src/state/counter.store.ts"),
        Some("zustand_store")
    );
    let slice_routes = routes_for(&graph, "src/state/todos.slice.ts");
    let slice_uris: Vec<&str> = slice_routes
        .iter()
        .map(|r| r["uri"].as_str().unwrap())
        .collect();
    assert_eq!(slice_uris, vec!["action:addTodo", "redux:todos"]);
    let slice_route = slice_routes
        .iter()
        .find(|r| r["method"] == "SLICE")
        .unwrap();
    assert_eq!(slice_route["handler"], "todosSlice");
    assert_eq!(
        slice_route["metadata"],
        json!({ "reducers": ["addTodo", "clearTodos"], "initialStateFields": ["items", "filter"] })
    );
    assert!(slice_routes.iter().any(|r| r["method"] == "DISPATCH"));
    assert_eq!(
        role_for(&graph, "src/state/todos.slice.ts"),
        Some("redux_slice")
    );
    // State edge types declared but never emitted.
    for t in [
        "zustand_store",
        "redux_slice",
        "dispatches_action",
        "selects_state",
    ] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }
}

#[test]
fn graphql_app_graph_parity() {
    let graph = assert_graph_snapshot("graphql-app");
    assert_eq!(
        role_for(&graph, "src/graphql/schema.ts"),
        Some("graphql_resolver")
    );
    let gql_edges = edges_of_type(&graph, "graphql_resolves");
    assert_eq!(gql_edges.len(), 2);
    for edge in &gql_edges {
        assert_eq!(edge["source"], edge["target"]);
        assert_eq!(edge["resolved"], 0);
        assert_eq!(edge["resolution_tier"], "ast_resolved");
        assert_eq!(edge["confidence"], 0.95);
    }
    let symbols = graph["graphql_symbols"].as_array().unwrap();
    assert!(symbols.iter().any(|s| {
        s["symbol_id"] == "src/graphql/schema.ts@embedded::Query#type"
            && s["signature"] == "type Query"
    }));
    assert!(symbols.iter().any(|s| {
        s["symbol_id"] == "src/graphql/schema.ts@embedded::Query::user#method"
            && s["parent_symbol_id"] == "src/graphql/schema.ts@embedded::Query#type"
            && s["signature"] == "user: User"
    }));
    assert!(symbols.iter().any(|s| {
        s["symbol_id"] == "src/graphql/schema.ts::Query::user#function"
            && s["metadata"] == json!({ "resolverType": "Query", "resolverField": "user" })
    }));
    assert!(symbols.iter().any(|s| {
        s["symbol_id"] == "schema.graphql::User::email#method"
            && s["signature"] == "email: String!"
            && s["fqn"] == "User.email"
    }));
    assert!(symbols.iter().any(|s| {
        s["symbol_id"] == "schema.graphql::Role#type" && s["signature"] == "enum Role"
    }));
    // graphql_references_type declared but never emitted.
    assert!(edges_of_type(&graph, "graphql_references_type").is_empty());
}

#[test]
fn next_app_graph_parity() {
    let graph = assert_graph_snapshot("next-app");

    assert_eq!(role_for(&graph, "app/layout.tsx"), Some("next_layout"));
    assert_eq!(role_for(&graph, "app/page.tsx"), Some("next_page"));
    assert_eq!(
        role_for(&graph, "app/users/loading.tsx"),
        Some("next_loading")
    );
    assert_eq!(role_for(&graph, "app/users/error.tsx"), Some("next_error"));
    assert_eq!(role_for(&graph, "app/users/not-found.tsx"), None);
    assert_eq!(
        role_for(&graph, "app/api/health/route.ts"),
        Some("next_api_route")
    );
    assert_eq!(role_for(&graph, "middleware.ts"), Some("next_middleware"));
    assert_eq!(role_for(&graph, "next.config.ts"), Some("next_config"));
    assert_eq!(role_for(&graph, "src/router.tsx"), Some("router_config"));

    let health_routes = routes_for(&graph, "app/api/health/route.ts");
    let methods: Vec<&str> = health_routes
        .iter()
        .map(|r| r["method"].as_str().unwrap())
        .collect();
    assert_eq!(methods, vec!["GET", "POST"]);
    assert!(health_routes.iter().all(|r| r["uri"] == "/api/health"));

    let user_routes = routes_for(&graph, "app/users/[id]/page.tsx");
    assert_eq!(user_routes.len(), 1);
    assert_eq!(user_routes[0]["uri"], "/users/:id");
    let feed_routes = routes_for(&graph, "app/feed/(..)photos/[id]/page.tsx");
    assert_eq!(feed_routes[0]["uri"], "/feed/:id");
    let photo_routes = routes_for(&graph, "app/photos/[id]/page.tsx");
    assert_eq!(photo_routes[0]["uri"], "/photos/:id");

    let pages_user_routes = routes_for(&graph, "pages/users/[id].tsx");
    assert_eq!(pages_user_routes[0]["uri"], "/users/:id");
    assert_eq!(pages_user_routes[0]["method"], "GET");

    // Entry point edges for pages/layouts/route/middleware.
    assert!(edges_of_type(&graph, "next_entry_point").len() >= 10);
    assert_eq!(edges_of_type(&graph, "next_renders_page").len(), 6);
    assert_eq!(edges_of_type(&graph, "next_renders_loading").len(), 1);
    assert_eq!(edges_of_type(&graph, "next_renders_error").len(), 1);
    assert_eq!(edges_of_type(&graph, "next_renders_not_found").len(), 1);
    assert_eq!(edges_of_type(&graph, "next_template").len(), 5);
    let slots = edges_of_type(&graph, "next_parallel_slot");
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0]["metadata"], json!({ "slot": "analytics" }));
    let intercepting = edges_of_type(&graph, "next_intercepting");
    assert_eq!(intercepting.len(), 1);
    assert_eq!(
        intercepting[0]["metadata"],
        json!({ "pattern": "..", "interceptedRoute": "/photos/:id" })
    );
    let data_fetching = edges_of_type(&graph, "next_data_fetching");
    assert_eq!(data_fetching.len(), 1);
    assert_eq!(
        data_fetching[0]["metadata"],
        json!({ "function": "getServerSideProps" })
    );
    // Declared but never emitted Next.js edge types.
    for t in [
        "next_server_action",
        "next_middleware",
        "next_metadata",
        "next_instrumentation",
        "next_config",
        "next_custom_app",
        "next_404_page",
    ] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }

    // React Router object route + role.
    let router_routes = routes_for(&graph, "src/router.tsx");
    assert_eq!(router_routes.len(), 1);
    assert_eq!(router_routes[0]["uri"], "/dashboard");
    assert_eq!(router_routes[0]["handler"], "Dashboard");
    assert_eq!(
        router_routes[0]["metadata"],
        json!({ "framework": "react-router", "source": "object" })
    );
    for t in [
        "router_navigation",
        "uses_router_hook",
        "router_data_export",
        "router_outlet",
    ] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }
}

#[test]
fn nuxt_app_graph_parity() {
    let graph = assert_graph_snapshot("nuxt-app");

    assert_eq!(role_for(&graph, "app/pages/index.vue"), Some("nuxt_page"));
    assert_eq!(
        role_for(&graph, "app/layouts/default.vue"),
        Some("nuxt_layout")
    );
    assert_eq!(
        role_for(&graph, "app/composables/useAuth.ts"),
        Some("nuxt_composable")
    );
    assert_eq!(
        role_for(&graph, "app/middleware/auth.ts"),
        Some("nuxt_middleware")
    );
    assert_eq!(
        role_for(&graph, "app/plugins/analytics.ts"),
        Some("nuxt_plugin")
    );
    assert_eq!(
        role_for(&graph, "server/api/users.get.ts"),
        Some("nuxt_api")
    );
    assert_eq!(
        role_for(&graph, "server/routes/health.ts"),
        Some("nuxt_server_route")
    );
    assert_eq!(
        role_for(&graph, "shared/utils/formatDate.ts"),
        Some("nuxt_shared")
    );

    // Nuxt file-based routes (srcDir=app for Nuxt 4).
    let index_routes = routes_for(&graph, "app/pages/index.vue");
    assert_eq!(index_routes[0]["uri"], "/");
    assert_eq!(index_routes[0]["name"], "index");
    let user_page_routes = routes_for(&graph, "app/pages/users/[id].vue");
    assert_eq!(user_page_routes[0]["uri"], "/users/:id");
    let api_routes = routes_for(&graph, "server/api/users.get.ts");
    assert_eq!(api_routes[0]["method"], "GET");
    assert_eq!(api_routes[0]["uri"], "/api/users");
    let patch_routes = routes_for(&graph, "server/api/users/[id].patch.ts");
    assert_eq!(patch_routes[0]["method"], "PATCH");
    assert_eq!(patch_routes[0]["uri"], "/api/users/[id]");
    let health_routes = routes_for(&graph, "server/routes/health.ts");
    assert_eq!(health_routes[0]["method"], "GET");
    assert_eq!(health_routes[0]["uri"], "/health");

    // Server-route fetch call + implicit anchor edge.
    let api_calls = edges_of_type(&graph, "api_calls");
    assert_eq!(api_calls.len(), 1);
    assert_eq!(api_calls[0]["source"], "file:app/pages/index.vue");
    assert_eq!(api_calls[0]["target"], "file:server/api/users.get.ts");
    assert_eq!(api_calls[0]["metadata"], json!({ "uri": "/api/users" }));
    let implicit = edges_of_type(&graph, "nuxt_server_route");
    assert_eq!(implicit.len(), 2);

    // Page metadata-driven middleware/layout edges + implicit default layout.
    let uses_mw = edges_of_type(&graph, "nuxt_uses_middleware");
    assert_eq!(uses_mw.len(), 2);
    let uses_layout = edges_of_type(&graph, "nuxt_uses_layout");
    assert_eq!(uses_layout.len(), 4); // about(admin) + 3 implicit default
    assert!(uses_layout.iter().any(|e| {
        e["source"] == "file:app/pages/about.vue"
            && e["target"] == "file:app/layouts/admin.vue"
            && e["metadata"] == json!({ "layout": "admin" })
    }));
    assert!(uses_layout.iter().any(|e| {
        e["source"] == "file:app/pages/contact.vue"
            && e["metadata"] == json!({ "layout": "default", "implicit": true })
    }));

    // Global middleware and plugin boot fan-out.
    assert_eq!(edges_of_type(&graph, "nuxt_global_middleware").len(), 4);
    assert_eq!(edges_of_type(&graph, "nuxt_plugin_registered").len(), 4);

    // Auto-imports + shared imports.
    let auto = edges_of_type(&graph, "nuxt_auto_imports");
    assert_eq!(auto.len(), 1);
    assert_eq!(auto[0]["source"], "symbol:app/pages/about.vue::about#class");
    assert_eq!(
        auto[0]["target"],
        "symbol:app/composables/useAuth.ts::useAuth#function"
    );
    let shared = edges_of_type(&graph, "nuxt_shared_import");
    assert_eq!(shared.len(), 1);
    assert_eq!(
        shared[0]["target"],
        "symbol:shared/utils/formatDate.ts::formatDate#function"
    );

    // Renders component (Vue plugin wins metadata {tag}) + uses_composable.
    let renders = edges_of_type(&graph, "renders_component");
    assert_eq!(renders.len(), 2);
    assert!(renders.iter().all(|e| e["metadata"].get("tag").is_some()));
    let uses_comp = edges_of_type(&graph, "uses_composable");
    assert_eq!(uses_comp.len(), 1);
    assert_eq!(uses_comp[0]["metadata"], json!({ "composable": "useAuth" }));

    // Vue framework dynamic component references + Nuxt entry points.
    assert!(edges_of_type(&graph, "references_component").len() >= 2);
    let nuxt_entries = edges_of_type(&graph, "nuxt_entry_point");
    assert_eq!(nuxt_entries.len(), 6); // 4 pages + 2 layouts

    // Vue SFC component rows (props/emits extraction).
    let comps = graph["components"].as_array().unwrap();
    let checkbox = comps
        .iter()
        .find(|c| c["file"] == "app/components/forms/CheckboxInput.vue")
        .expect("CheckboxInput component row");
    assert_eq!(checkbox["name"], "CheckboxInput");
    assert_eq!(checkbox["kind"], "component");
    assert_eq!(checkbox["framework"], "vue");
    assert_eq!(checkbox["props"], json!({ "label": { "type": "unknown" } }));
    assert_eq!(checkbox["emits"], json!(["change"]));
}

#[test]
fn react_app_graph_parity() {
    let graph = assert_graph_snapshot("react-app");

    // Directives set role; createContext emits a component.
    assert_eq!(
        role_for(&graph, "src/ClientWidget.tsx"),
        Some("client-component")
    );
    let comps = graph["components"].as_array().unwrap();
    assert_eq!(comps.len(), 1);
    assert_eq!(comps[0]["file"], "src/ThemeContext.tsx");
    assert_eq!(comps[0]["name"], "ThemeContext");
    assert_eq!(comps[0]["kind"], "context");
    assert_eq!(comps[0]["framework"], "react");

    // React edges are metadata-only in TS and dropped at persistence.
    for t in [
        "react_renders",
        "react_context_provides",
        "react_context_consumes",
        "react_lazy_loads",
        "react_custom_hook_uses",
        "react_use_client",
        "react_use_server",
    ] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }
}

#[test]
fn inertia_app_graph_parity() {
    let graph = assert_graph_snapshot("inertia-app");

    assert_eq!(
        role_for(&graph, "app/Http/Controllers/UserController.php"),
        Some("inertia_controller")
    );
    let renders = edges_of_type(&graph, "inertia_renders");
    assert_eq!(renders.len(), 1);
    assert_eq!(
        renders[0]["source"],
        "symbol:app/Http/Controllers/UserController.php::UserController::index#method"
    );
    assert_eq!(
        renders[0]["target"],
        "symbol:resources/js/Pages/Users/Index.vue::Index#class"
    );
    assert_eq!(
        renders[0]["metadata"],
        json!({ "pageName": "Users/Index", "propNames": ["users", "count"] })
    );
    let props = edges_of_type(&graph, "passes_props");
    assert_eq!(props.len(), 1);
    assert_eq!(
        props[0]["metadata"],
        json!({ "propNames": ["users", "count"], "pageName": "Users/Index" })
    );
}

#[test]
fn orm_app_graph_parity() {
    let graph = assert_graph_snapshot("orm-app");

    // Prisma: models/enum + owning-side relation edge.
    let prisma_edges = edges_of_type(&graph, "prisma_relation");
    assert_eq!(prisma_edges.len(), 1);
    assert_eq!(prisma_edges[0]["source"], "orm_model:Post");
    assert_eq!(prisma_edges[0]["target"], "orm_model:User");
    let models = graph["orm_models"].as_array().unwrap();
    let role_model = models
        .iter()
        .find(|m| m["name"] == "Role" && m["orm"] == "prisma")
        .expect("prisma enum stored as model");
    assert_eq!(
        role_model["metadata"],
        json!({ "kind": "enum", "values": ["USER", "ADMIN"] })
    );

    // Drizzle: tables + resolvable relation edges (User→Post, Post→User).
    assert_eq!(edges_of_type(&graph, "drizzle_relation").len(), 2);
    // TypeORM: OneToMany / ManyToOne mapped edge types.
    assert_eq!(edges_of_type(&graph, "typeorm_one_to_many").len(), 1);
    assert_eq!(edges_of_type(&graph, "typeorm_many_to_one").len(), 1);
    // Sequelize: associations.
    assert_eq!(edges_of_type(&graph, "sequelize_has_many").len(), 1);
    assert_eq!(edges_of_type(&graph, "sequelize_belongs_to").len(), 1);
    // Mongoose: ref edges.
    let mongo = edges_of_type(&graph, "mongoose_references");
    assert_eq!(mongo.len(), 2);
    // Unused declared ORM edge types never emitted.
    for t in [
        "prisma_implicit_m2m",
        "sequelize_has_hook",
        "sequelize_has_scope",
        "mongoose_has_virtual",
        "mongoose_has_middleware",
        "mongoose_has_method",
        "mongoose_has_static",
        "mongoose_has_index",
        "mongoose_uses_plugin",
    ] {
        assert!(edges_of_type(&graph, t).is_empty(), "unexpected {t} edge");
    }

    // Sequelize migration model + role.
    assert_eq!(
        role_for(
            &graph,
            "sequelize/migrations/20260101000000-create-comments.ts"
        ),
        Some("sequelize_migration")
    );
    let comments = models
        .iter()
        .find(|m| m["name"] == "comments" && m["orm"] == "sequelize")
        .expect("migration model");
    assert_eq!(
        comments["metadata"],
        json!({ "source": "migration", "operation": "createTable" })
    );
    assert_eq!(comments["collection_or_table"], "comments");

    // Association rows include the unresolved Drizzle profile target.
    let associations = graph["orm_associations"].as_array().unwrap();
    assert!(associations.iter().any(|a| {
        a["source"] == "User"
            && a["target"] == "Profile"
            && a["target_resolved"].is_null()
            && a["kind"] == "belongsTo"
    }));

    // Sanity: every fixture ORM file got its role.
    let roles: HashMap<&str, &str> = graph["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| {
            Some((
                f["path"].as_str()?,
                f["framework_role"].as_str().unwrap_or(""),
            ))
        })
        .filter(|(_, r)| !r.is_empty())
        .collect();
    assert_eq!(roles.get("prisma/schema.prisma"), Some(&"prisma_schema"));
    assert_eq!(roles.get("drizzle/schema.ts"), Some(&"drizzle_schema"));
    assert_eq!(roles.get("typeorm/user.entity.ts"), Some(&"typeorm_entity"));
    assert_eq!(
        roles.get("sequelize/user.model.ts"),
        Some(&"sequelize_model")
    );
    assert_eq!(roles.get("mongoose/user.model.ts"), Some(&"mongoose_model"));
}

#[test]
fn zero_change_second_run_is_noop_for_web_fixture() {
    let tmp = fixture("express-app");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let first = index_repository(&options).unwrap();
    assert!(first.files_indexed > 0);
    let store = Store::open(&options.db_path).unwrap();
    let first_counts = store.edge_counts_by_type().unwrap();
    let first_stats = store.stats().unwrap();

    let second = index_repository(&options).unwrap();
    assert_eq!(second.files_indexed, 0);
    assert_eq!(second.files_skipped, second.files_scanned);
    assert_eq!(second.edges_inserted, 0);
    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(store.edge_counts_by_type().unwrap(), first_counts);
    assert_eq!(store.stats().unwrap().files, first_stats.files);
    assert_eq!(store.stats().unwrap().symbols, first_stats.symbols);
    assert_eq!(store.stats().unwrap().edges, first_stats.edges);

    // Incremental edit of one file re-runs the integration pass without
    // duplicating routes/edges.
    let target = tmp.join("src/express/app.ts");
    let original = fs::read_to_string(&target).unwrap();
    fs::write(
        &target,
        format!("{original}\napp.get('/extra', (req, res) => res.send('extra'));\n"),
    )
    .unwrap();
    let third = index_repository(&options).unwrap();
    assert_eq!(third.files_indexed, 1);
    let store = Store::open(&options.db_path).unwrap();
    let routes: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM routes r JOIN files f ON f.id = r.file_id \
             WHERE f.path = 'src/express/app.ts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(routes, 3);
    let counts = store.edge_counts_by_type().unwrap();
    assert_eq!(
        counts, first_counts,
        "integration edges must not duplicate after incremental edit"
    );
}

#[test]
fn incremental_reindex_recomputes_web_graph_without_duplicates() {
    let tmp = fixture("next-app");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();
    let store = Store::open(&options.db_path).unwrap();
    let before = store.edge_counts_by_type().unwrap();
    let before_routes: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
        .unwrap();

    // Add a new App Router page; only that file is re-indexed, but the
    // integration pass must refresh project-wide edges without duplicating.
    trace_testkit::write_file(
        tmp.path(),
        "app/extra/page.tsx",
        "export default function ExtraPage() {\n  return <div>Extra</div>;\n}\n",
    );
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 1);
    let store = Store::open(&options.db_path).unwrap();
    let routes: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(routes, before_routes + 1);
    let extra_route: i64 = store
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM routes WHERE uri = '/extra' AND method = 'GET'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(extra_route, 1);

    let after: HashMap<String, i64> = store.edge_counts_by_type().unwrap().into_iter().collect();
    let before_map: HashMap<String, i64> = before.into_iter().collect();
    // New page adds one next_entry_point, one next_renders_page (root layout)
    // and one next_template (root template).
    for (edge_type, delta) in [
        ("next_entry_point", 1i64),
        ("next_renders_page", 1),
        ("next_template", 1),
    ] {
        assert_eq!(
            after.get(edge_type).copied().unwrap_or(0),
            before_map.get(edge_type).copied().unwrap_or(0) + delta,
            "edge type {edge_type}"
        );
    }
    for (edge_type, count) in &before_map {
        if !matches!(
            edge_type.as_str(),
            "next_entry_point" | "next_renders_page" | "next_template"
        ) {
            assert_eq!(
                after.get(edge_type).copied().unwrap_or(0),
                *count,
                "edge type {edge_type} must not duplicate on incremental pass"
            );
        }
    }
    // No unexpected edge types appeared.
    for edge_type in after.keys() {
        assert!(
            before_map.contains_key(edge_type) || edge_type.starts_with("next_"),
            "unexpected edge type {edge_type}"
        );
    }
}

#[test]
fn manifest_only_dependency_change_triggers_web_recompute() {
    let tmp = fixture("express-app");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();

    let route_count = |store: &Store| -> i64 {
        store
            .connection()
            .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
            .unwrap()
    };
    let role = |store: &Store| -> Option<String> {
        store
            .get_file_by_path("src/express/app.ts")
            .unwrap()
            .unwrap()
            .framework_role
    };

    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(role(&store).as_deref(), Some("express_router"));
    assert_eq!(route_count(&store), 2);

    // Remove the framework dependency only: no supported source file changes.
    let pkg_path = tmp.join("package.json");
    let mut pkg: Value = serde_json::from_str(&fs::read_to_string(&pkg_path).unwrap()).unwrap();
    pkg["dependencies"]
        .as_object_mut()
        .unwrap()
        .remove("express");
    fs::write(
        &pkg_path,
        format!("{}\n", serde_json::to_string_pretty(&pkg).unwrap()),
    )
    .unwrap();

    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_removed, 0);
    assert_eq!(report.files_skipped, report.files_scanned);
    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(role(&store), None, "detection-driven role must be cleared");
    assert_eq!(route_count(&store), 0, "stale routes must be removed");

    // Fingerprint recorded: another unchanged run is a true no-op.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, report.files_scanned);
    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(role(&store), None);
    assert_eq!(route_count(&store), 0);

    // Restoring the dependency brings the routes/role back without source edits.
    pkg["dependencies"]
        .as_object_mut()
        .unwrap()
        .insert("express".into(), json!("^4.19.0"));
    fs::write(
        &pkg_path,
        format!("{}\n", serde_json::to_string_pretty(&pkg).unwrap()),
    )
    .unwrap();
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 0);
    let store = Store::open(&options.db_path).unwrap();
    assert_eq!(role(&store).as_deref(), Some("express_router"));
    assert_eq!(route_count(&store), 2);
}

#[test]
fn failed_or_interrupted_web_pass_is_retried_via_completion_marker() {
    let tmp = fixture("express-app");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    index_repository(&options).unwrap();

    // Simulate a pass that wiped entities and then failed before completing:
    // routes are gone and the completion fingerprint marker was never written.
    {
        let store = Store::open(&options.db_path).unwrap();
        let conn = store.connection();
        conn.execute("DELETE FROM nodes WHERE node_type = 'route'", [])
            .unwrap();
        conn.execute("DELETE FROM routes", []).unwrap();
        conn.execute(
            "DELETE FROM repo_metadata WHERE key = 'web_integrations_fingerprint'",
            [],
        )
        .unwrap();
        let routes: i64 = conn
            .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(routes, 0);
    }

    // No indexed source changed, but the missing completion marker forces the
    // pass to rebuild the wiped routes/roles.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, report.files_scanned);
    let store = Store::open(&options.db_path).unwrap();
    let routes: i64 = store
        .connection()
        .query_row("SELECT COUNT(*) FROM routes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(routes, 2);
    let role = store
        .get_file_by_path("src/express/app.ts")
        .unwrap()
        .unwrap()
        .framework_role;
    assert_eq!(role.as_deref(), Some("express_router"));

    // Marker restored: the following no-change run skips again.
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.files_skipped, report.files_scanned);
}

#[test]
fn graphql_extra_symbols_store_utf16_offsets() {
    use trace_core::Language;
    use trace_testkit::write_file;

    let tmp = TempDir::new("web-graphql-utf16");
    write_file(
        tmp.path(),
        "package.json",
        "{\n  \"dependencies\": { \"graphql\": \"^16.0.0\" }\n}\n",
    );
    let source = "// 😀 привет é résumé\nconst resolvers = {\n  Query: {\n    user: (parent, args, ctx) => ctx.user(args.id),\n  },\n};\n";
    write_file(tmp.path(), "src/resolvers.ts", source);

    // Compute expected offsets from the integration extractor's raw UTF-8
    // offsets, via the schema-v37 UTF-16 conversion helper.
    let extraction = trace_index::integrations_web::graphql::extract_graphql(
        "src/resolvers.ts",
        source,
        Language::TypeScript,
    );
    let raw = extraction
        .symbols
        .iter()
        .find(|s| s.symbol_id == "src/resolvers.ts::Query::user#function")
        .expect("raw resolver symbol");
    let expected_start = trace_store::utf8_byte_to_utf16_offset(source, raw.byte_start) as i64;
    let expected_end = trace_store::utf8_byte_to_utf16_offset(source, raw.byte_end) as i64;
    assert_ne!(
        raw.byte_start, expected_start as usize,
        "fixture must contain multibyte text before the resolver symbol"
    );

    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "{:?}", report.errors);
    let store = Store::open(&options.db_path).unwrap();
    let stored = store
        .get_symbol_by_symbol_id("src/resolvers.ts::Query::user#function")
        .unwrap()
        .expect("persisted resolver symbol");
    assert_eq!(stored.byte_start, expected_start);
    assert_eq!(stored.byte_end, expected_end);
    assert!(stored.byte_start < raw.byte_start as i64);
    let sliced = trace_store::slice_utf16_source(source, stored.byte_start, stored.byte_end);
    assert!(sliced.contains("user"), "sliced={sliced:?}");
}
