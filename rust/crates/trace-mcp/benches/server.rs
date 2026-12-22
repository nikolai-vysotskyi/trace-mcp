// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Criterion benchmarks for the MCP server message and tool hot paths.
//!
//! The fixture repo is copied and indexed once before timing; requests use
//! deterministic fixture paths/symbol ids.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};
use serde_json::json;
use trace_index::{index_repository, IndexOptions};
use trace_mcp::Server;
use trace_testkit::TempDir;

fn setup_server() -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("bench-mcp", "wp-c");
    let options = IndexOptions::new(tmp.path(), tmp.db_path());
    let report = index_repository(&options).unwrap();
    assert_eq!(report.files_failed, 0, "errors: {:?}", report.errors);
    let server = Server::new(tmp.path(), tmp.db_path()).unwrap();
    (tmp, server)
}

fn bench_server(c: &mut Criterion) {
    let (_tmp, server) = setup_server();

    let initialize_line = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"criterion","version":"1.0"}}}"#;
    assert!(server.handle_line(initialize_line).is_some());

    let mut group = c.benchmark_group("server");
    group.bench_function("handle_line_initialize", |b| {
        b.iter(|| black_box(server.handle_line(black_box(initialize_line))));
    });

    assert!(server.registry().tools_list().get("tools").is_some());
    group.bench_function("tools_list", |b| {
        b.iter(|| black_box(server.registry().tools_list()));
    });

    let outline_args = json!({ "path": "src/auth.ts" });
    server
        .call_tool("get_outline", outline_args.clone())
        .unwrap();
    group.bench_function("get_outline", |b| {
        b.iter(|| {
            black_box(
                server
                    .call_tool("get_outline", outline_args.clone())
                    .unwrap(),
            )
        });
    });

    let symbol_args = json!({ "symbol_id": "src/auth.ts::AuthService::login#method" });
    server.call_tool("get_symbol", symbol_args.clone()).unwrap();
    group.bench_function("get_symbol", |b| {
        b.iter(|| black_box(server.call_tool("get_symbol", symbol_args.clone()).unwrap()));
    });
    group.finish();
}

fn bench_protocol_round2(c: &mut Criterion) {
    use serde_json::Value;
    use std::io::Cursor;
    use trace_mcp::ServerOptions;

    let (_tmp, server) = setup_server();
    let init_line = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"criterion","version":"1.0"}}}"#;
    server.handle_line(init_line);
    server.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);

    let mut group = c.benchmark_group("protocol_r2");
    group.bench_function("handle_line_ping", |b| {
        b.iter(|| black_box(server.handle_line(r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#)));
    });
    group.bench_function("handle_line_tools_list_cached", |b| {
        b.iter(|| {
            black_box(server.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#))
        });
    });
    group.bench_function("handle_line_notification", |b| {
        b.iter(|| {
            black_box(
                server.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
            )
        });
    });
    group.bench_function("handle_line_parse_error", |b| {
        b.iter(|| black_box(server.handle_line("not json at all")));
    });
    group.bench_function("handle_line_unknown_method", |b| {
        b.iter(|| black_box(server.handle_line(r#"{"jsonrpc":"2.0","id":7,"method":"nope"}"#)));
    });
    group.bench_function("handle_line_unknown_tool", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"nope","arguments":{}}}"#,
            ))
        });
    });
    group.bench_function("handle_line_outline_toon", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_outline","arguments":{"path":"src/auth.ts","output_format":"toon"}}}"#,
            ))
        });
    });
    group.bench_function("handle_line_symbol_toon", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_symbol","arguments":{"symbol_id":"src/auth.ts::AuthService::login#method","output_format":"toon"}}}"#,
            ))
        });
    });
    group.bench_function("handle_line_load_tools_discovery", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"load_tools","arguments":{}}}"#,
            ))
        });
    });
    group.bench_function("handle_line_batch_4", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"batch","arguments":{"calls":[{"tool":"search","args":{"query":"login"}},{"tool":"get_outline","args":{"path":"src/auth.ts"}},{"tool":"get_symbol","args":{"symbol_id":"src/auth.ts::AuthService::login#method"}},{"tool":"nope"}]}}}"#,
            ))
        });
    });
    group.bench_function("handle_line_resources_read_map", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":20,"method":"resources/read","params":{"uri":"project://map"}}"#,
            ))
        });
    });
    group.bench_function("handle_line_prompts_get_state", |b| {
        b.iter(|| {
            black_box(server.handle_line(
                r#"{"jsonrpc":"2.0","id":30,"method":"prompts/get","params":{"name":"state","arguments":{"goal":"Fix flaky test","steps":"a,b"}}}"#,
            ))
        });
    });

    let rows: Vec<Value> = (0..200)
        .map(|i| json!({ "id": i, "name": format!("symbol_{i}"), "line": i * 3 }))
        .collect();
    let table = json!({ "symbols": rows, "total": 200 });
    group.bench_function("toon_encode_tabular_200", |b| {
        b.iter(|| black_box(trace_mcp::toon::encode(black_box(&table))));
    });

    let mut stdio_input = String::new();
    for _ in 0..40 {
        stdio_input.push_str(
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n\
             {\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n\
             {\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"get_symbol\",\"arguments\":{\"symbol_id\":\"src/auth.ts::AuthService::login#method\"}}}\n\
             {\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        );
    }
    group.bench_function("serve_io_160_lines", |b| {
        b.iter(|| {
            let mut reader = Cursor::new(stdio_input.as_bytes());
            let mut writer = Vec::with_capacity(1 << 20);
            server.serve_io(&mut reader, &mut writer).unwrap();
            black_box(writer.len())
        });
    });
    group.finish();

    // Cold load_tools with fresh sessions on an already-indexed DB.
    let tmp_router = TempDir::from_fixture("bench-mcp-load", "wp-c");
    let report =
        index_repository(&IndexOptions::new(tmp_router.path(), tmp_router.db_path())).unwrap();
    assert_eq!(report.files_failed, 0);
    let mut router_group = c.benchmark_group("protocol_r2_cold");
    router_group.bench_function("load_tools_preset_standard_cold_session", |b| {
        b.iter_batched(
            || {
                let options = ServerOptions {
                    preset: Some("router".to_string()),
                    client_profile: Some("off".to_string()),
                    ..ServerOptions::from_env()
                };
                Server::with_options(tmp_router.path(), tmp_router.db_path(), options).unwrap()
            },
            |s| {
                black_box(s.handle_line(
                    r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"load_tools","arguments":{"preset":"standard"}}}"#,
                ))
            },
            criterion::BatchSize::PerIteration,
        );
    });
    router_group.finish();
}

criterion_group!(benches, bench_server, bench_protocol_round2);
criterion_main!(benches);
