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

criterion_group!(benches, bench_server);
criterion_main!(benches);
