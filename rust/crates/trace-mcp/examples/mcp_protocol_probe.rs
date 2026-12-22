// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Protocol/dispatch profiling probe and byte-exact golden dumper for the MCP
//! server request path.
//!
//! Usage (from `rust/`):
//! - `cargo run --release -p trace-mcp --example mcp_protocol_probe -- golden /tmp/golden.jsonl`
//! - `cargo run --release -p trace-mcp --example mcp_protocol_probe -- bench`

use std::collections::BTreeMap;
use std::hint::black_box;
use std::io::Cursor;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use trace_index::{index_repository, IndexOptions};
use trace_mcp::{prompts, resources, toon, Server, ServerOptions};
use trace_testkit::TempDir;

fn indexed_server_with(options: ServerOptions) -> (TempDir, Server) {
    let tmp = TempDir::from_fixture("mcp-probe", "wp-c");
    let report = index_repository(&IndexOptions::new(tmp.path(), tmp.db_path())).unwrap();
    assert_eq!(report.files_failed, 0, "index errors: {:?}", report.errors);
    let server = Server::with_options(tmp.path(), tmp.db_path(), options).unwrap();
    (tmp, server)
}

fn base_options(preset: &str) -> ServerOptions {
    ServerOptions {
        preset: Some(preset.to_string()),
        instructions_verbosity: trace_mcp::Verbosity::Full,
        agent_behavior: trace_mcp::AgentBehavior::Off,
        client_profile: None,
        include: Vec::new(),
        exclude: Vec::new(),
        detected_frameworks: "none".to_string(),
    }
}

fn req(id: Value, method: &str, params: Value) -> String {
    if params.is_null() {
        json!({ "jsonrpc": "2.0", "id": id, "method": method }).to_string()
    } else {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string()
    }
}

fn tool_req(id: i64, name: &str, args: Value) -> String {
    req(
        json!(id),
        "tools/call",
        json!({ "name": name, "arguments": args }),
    )
}

/// Mask the wall-clock timestamp inside `project://insights` so golden output
/// is deterministic across runs while checking every other byte.
fn normalize_wire(line: &str, root: &str, db: &str) -> String {
    let line = line.replace(db, "<TMPDB>").replace(root, "<TMPROOT>");
    if !line.contains("project://insights") {
        return line;
    }
    let mut v: Value = match serde_json::from_str(&line) {
        Ok(v) => v,
        Err(_) => return line,
    };
    let Some(text_val) = v.pointer_mut("/result/contents/0/text") else {
        return line;
    };
    let text = text_val.as_str().unwrap_or("").to_string();
    let mut payload: Value = match serde_json::from_str(&text) {
        Ok(p) => p,
        Err(_) => return line,
    };
    payload["generated_at"] = json!("MASKED");
    if let Some(md) = payload["markdown"].as_str() {
        if let Some((_, rest)) = md.split_once('\n') {
            payload["markdown"] = json!(format!("# Project insights — MASKED\n{rest}"));
        }
    }
    *text_val = json!(payload.to_string());
    v.to_string()
}

fn scenario_transcripts() -> Vec<(&'static str, ServerOptions, Vec<String>)> {
    let mut common = vec![
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"id":1}}"#.to_string(),
        "   ".to_string(),
        "".to_string(),
        "not json at all".to_string(),
        r#"{"jsonrpc":"2.0","id":"x","method":"ping""#.to_string(),
        "[]".to_string(),
        "[1,2,3]".to_string(),
        "null".to_string(),
        "true".to_string(),
        "123".to_string(),
        r#""hello""#.to_string(),
        r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":"str-id-ü\n\"","method":"ping"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":[1,"a"],"method":"ping"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":{"k":1},"method":"ping"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":1}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":1,"method":null}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":1,"method":42}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":1,"jsonrpc":"2.0","method":true}"#.to_string(),
        r#"{"jsonrpc":5,"method":false,"id":2}"#.to_string(),
        r#"{"method":false,"jsonrpc":5,"id":2}"#.to_string(),
        r#"{"jsonrpc":null,"method":"ping","id":3}"#.to_string(),
        r#"{"jsonrpc":"1.0","method":"ping","id":4}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":[1,2],"id":5}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":{"a":1},"id":6}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":1.5,"id":7}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":10000000000000000000,"id":8}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":9,"method":"does/not/exist"}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":"m1","method":"does/not/exist","params":{"a":1}}"#.to_string(),
        r#"{"id":10,"method":"ping"}"#.to_string(),
        r#"{"method":"ping","id":11}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"initialize"}"#.to_string(),
    ];

    for (client, ver) in [
        ("generic-client", "2025-06-18"),
        ("claude-code", "2024-11-05"),
        ("Cursor-0.50", "2025-03-26"),
        ("opencode", "1999-01-01"),
        ("vscode", "2025-06-18"),
    ] {
        common.push(req(
            json!(100),
            "initialize",
            json!({
                "protocolVersion": ver,
                "capabilities": {},
                "clientInfo": { "name": client, "version": "1.0" }
            }),
        ));
        common.push(req(json!(101), "tools/list", Value::Null));
    }
    common.push(req(json!(102), "tools/list", Value::Null));
    common.push(req(json!(103), "initialize", json!({})));

    common.extend([
        req(json!(200), "tools/list", Value::Null),
        req(json!(201), "resources/list", Value::Null),
        req(json!(202), "resources/templates/list", Value::Null),
        req(json!(203), "prompts/list", Value::Null),
    ]);

    for uri in [
        "project://map",
        "project://health",
        "project://hotspots",
        "project://god-nodes",
        "project://communities",
        "project://dead-code",
        "project://untested",
        "project://surprises",
        "project://insights",
        "trace://state/task-42",
        "trace://state/hello%20world%2Ftest",
        "trace://state/caf%C3%A9-%E2%9C%93",
        "trace://state/a%2Fb",
        "trace://state/%FF",
        "trace://state/%zz",
        "trace://state/",
        "trace://state/a/b",
        "project://missing",
        "",
    ] {
        common.push(req(json!(300), "resources/read", json!({ "uri": uri })));
    }
    common.push(req(json!(301), "resources/read", json!({})));
    common.push(req(json!(302), "resources/read", json!({ "uri": 42 })));
    common.push(req(json!(303), "resources/read", Value::Null));

    for (name, args) in [
        (
            "state",
            json!({ "goal": "Fix the flaky indexer test", "steps": "a, b , ,c" }),
        ),
        ("state", json!({ "goal": "Исправить тест" })),
        ("state", json!({ "goal": "x", "task_id": "  custom-id  " })),
        ("state", json!({ "goal": "   " })),
        ("state", json!({})),
        ("state", json!({ "goal": 123 })),
        ("architecture", json!({})),
        ("architecture", Value::Null),
        (
            "debug",
            json!({ "description": "login fails", "endpoint": "/api/login" }),
        ),
        ("debug", json!({ "description": "login fails" })),
        ("debug", json!({})),
        ("onboard", json!({})),
        ("review", json!({ "branch": "--unsafe" })),
        ("review", json!({ "branch": "feature/x", "base": "HEAD~2" })),
        ("pre-merge", json!({ "branch": "--unsafe" })),
        ("nope", json!({})),
    ] {
        common.push(req(
            json!(400),
            "prompts/get",
            json!({ "name": name, "arguments": args }),
        ));
    }
    common.push(req(
        json!(401),
        "prompts/get",
        json!({ "name": "review", "arguments": "bad" }),
    ));
    common.push(req(
        json!(402),
        "prompts/get",
        json!({ "name": "review", "arguments": [1] }),
    ));
    common.push(req(json!(403), "prompts/get", json!({})));
    common.push(req(json!(404), "prompts/get", Value::Null));

    for (name, args) in [
        ("get_outline", json!({ "path": "src/auth.ts" })),
        (
            "get_outline",
            json!({ "path": "src/auth.ts", "output_format": "toon" }),
        ),
        (
            "get_outline",
            json!({ "path": "src/auth.ts", "detail_level": "minimal" }),
        ),
        (
            "get_symbol",
            json!({ "symbol_id": "src/auth.ts::AuthService::login#method" }),
        ),
        (
            "get_symbol",
            json!({ "symbol_id": "src/auth.ts::AuthService::login#method", "output_format": "toon" }),
        ),
        ("search", json!({ "query": "login" })),
        (
            "search",
            json!({ "query": "login", "output_format": "toon" }),
        ),
        ("get_index_health", json!({ "output_format": "toon" })),
        ("get_outline", json!({ "path": "src/missing.ts" })),
        ("get_outline", json!({})),
        ("get_outline", json!([1, 2])),
        ("get_outline", json!("string-args")),
        ("get_outline", json!(null)),
        ("load_tools", json!({})),
        (
            "batch",
            json!({ "calls": [{ "tool": "search", "args": { "query": "login" } }] }),
        ),
    ] {
        common.push(tool_req(500, name, args));
    }
    common.push(req(
        json!(501),
        "tools/call",
        json!({ "name": "get_outline" }),
    ));
    common.push(req(json!(502), "tools/call", json!({})));
    common.push(req(json!(503), "tools/call", json!({ "name": 123 })));
    common.push(req(
        json!(504),
        "tools/call",
        json!({ "name": "no_such_tool_xyz", "arguments": {} }),
    ));
    common.push(req(json!(505), "tools/call", Value::Null));

    // Batch cases.
    for calls in [
        json!([
            { "tool": "search", "args": { "query": "login" } },
            { "tool": "get_outline", "args": { "path": "src/auth.ts" } },
            { "tool": "nope_tool" },
            { "tool": "batch", "args": { "calls": [] } },
            { "tool": "load_tools", "args": {} },
            { "tool": "get_symbol", "args": { "symbol_id": "src/auth.ts::AuthService::login#method" } }
        ]),
        json!([]),
        json!([{ "tool": "" }]),
        json!([{ "tool": 1 }]),
        json!([1, 2]),
        json!([{ "tool": "search", "args": [1] }]),
        json!([{ "tool": "search", "args": null }]),
    ] {
        common.push(tool_req(600, "batch", json!({ "calls": calls })));
    }
    common.push(tool_req(601, "batch", json!({})));
    common.push(tool_req(602, "batch", json!({ "calls": "x" })));
    common.push(tool_req(603, "batch", Value::Null));
    let eleven: Vec<Value> = (0..11)
        .map(|_| json!({ "tool": "search", "args": { "query": "x" } }))
        .collect();
    common.push(tool_req(604, "batch", json!({ "calls": eleven })));

    // load_tools on minimal preset (some tools deferred, e.g. trace_state_*, get_pagerank).
    for args in [
        json!({}),
        json!({ "tools": ["trace_state_init", "trace_state_init", "get_pagerank"] }),
        json!({ "tools": ["trace_state_init"] }),
        json!({}),
        json!({ "preset": "state" }),
        json!({ "preset": "bogus-preset" }),
        json!({ "preset": 42 }),
        json!({ "tools": "not-array" }),
        json!({ "tools": [""] }),
        json!({ "tools": [123] }),
        json!({ "tools": ["x".repeat(129)] }),
        json!({ "tools": (0..201).map(|i| format!("t{i}")).collect::<Vec<_>>() }),
        json!({ "tools": (0..10).map(|i| format!("unknown_tool_{i}")).collect::<Vec<_>>() }),
    ] {
        common.push(tool_req(700, "load_tools", args));
        common.push(req(json!(701), "tools/list", Value::Null));
    }

    vec![
        ("default-minimal", base_options("minimal"), common.clone()),
        (
            "router-exclude",
            base_options("router")
                .with_excluded_tools(vec!["search".to_string(), "get_symbol".to_string()]),
            {
                let mut v = common.clone();
                for p in ["minimal", "standard", "state", "full", "router", "nope"] {
                    v.push(tool_req(800, "load_tools", json!({ "preset": p })));
                    v.push(req(json!(801), "tools/list", Value::Null));
                }
                v.push(tool_req(
                    802,
                    "batch",
                    json!({ "calls": [
                        { "tool": "search", "args": { "query": "login" } },
                        { "tool": "get_pagerank" },
                        { "tool": "trace_state_init", "args": { "task_id": "t1", "goal": "g" } }
                    ] }),
                ));
                v
            },
        ),
        (
            "standard-include",
            {
                let mut o = base_options("router");
                o.include = vec!["search".to_string(), "get_outline".to_string()];
                o
            },
            common,
        ),
    ]
}

fn toon_corpus() -> Vec<Value> {
    let mut values = vec![
        Value::Null,
        json!(true),
        json!(false),
        json!(0),
        json!(-0.0),
        json!(""),
        json!("\u{FEFF}bom-start"),
        json!("plain"),
        json!("true"),
        json!("null"),
        json!("007"),
        json!("-12"),
        json!("1.5e-3"),
        json!("1e"),
        json!("-"),
        json!("#hash"),
        json!(" leading"),
        json!("trailing "),
        json!("a,b"),
        json!("a:b"),
        json!("a\"b\\c\nd\te\u{0001}\u{001F}"),
        json!("ünïcödé ✓ 😀"),
        json!({ "good_key": 1, "a.b": 2, "1bad": 3, "bad key": 4, "ключ": 5, "": 6 }),
        json!([]),
        json!({}),
        json!([1, "two", true, null, "3"]),
        json!([[1, 2, 3], ["a", "b"], []]),
        json!([[1, [2]], [3]]),
        json!([{ "a": 1, "b": "x" }, { "a": 2, "b": "y" }]),
        json!([{ "a": 1 }, { "b": 2 }]),
        json!([{}, {}]),
        json!([{ "x": { "y": 1, "z": "s" } }, { "x": { "y": 2, "z": "t" } }]),
        json!([{ "x": { "y": [1, 2] } }, { "x": { "y": [3, 4] } }]),
        json!({
            "env": {
                "prod": { "region": "us", "n": 1 },
                "dev": { "region": "eu", "n": 2 }
            },
            "other": [true, false]
        }),
        json!({ "only_one": { "a": 1, "b": 2 } }),
        json!({
            "list": [{ "k": 1 }, { "k": 2 }],
            "z": 5,
            "nested": { "deep": "value" },
            "arr": [1, 2]
        }),
        json!({
            "list": [{ "k": 1 }, { "k": 2 }],
            "z": 5
        }),
        json!({
            "env": { "a": { "x": 1, "y": 2 }, "b": { "x": 3, "y": 4 } },
            "tail": "hello"
        }),
        json!([
            { "first": [{ "a": 1, "b": 2 }], "second": "tail", "third": [1, 2] },
            { "first": { "x": { "m": 1 }, "y": { "m": 2 } }, "second": [1, 2] },
            { "first": "scalar", "second": { "k": 1 } },
            { "first": [1, 2], "second": [[1], [2]] },
            {}
        ]),
    ];
    // Large tabular table.
    let rows: Vec<Value> = (0..200)
        .map(|i| {
            json!({
                "id": i,
                "name": format!("symbol_{i}"),
                "kind": if i % 2 == 0 { "method" } else { "function" },
                "line": i * 3 + 1,
                "score": (i as f64) * 0.25
            })
        })
        .collect();
    values.push(json!({ "symbols": rows, "total": 200 }));
    values
}

fn float_corpus() -> Vec<f64> {
    let mut vals = vec![
        0.0,
        -0.0,
        1.0,
        -1.0,
        1.5,
        -2.5,
        1e-7,
        1e-6,
        1e-5,
        0.000001,
        0.0000001,
        1e20,
        1e21,
        1e22,
        1e-10,
        5e-324,
        f64::MAX,
        f64::MIN_POSITIVE,
        123456789.12345679,
        0.1 + 0.2,
        1e15,
        1e16,
        9007199254740992.0,
        -9007199254740992.0,
        100000000000000000000.0,
        1.2345678901234568e30,
        -1.2345678901234568e-30,
    ];
    let mut state: u64 = 0x9E3779B97F4A7C15;
    for _ in 0..20_000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let f = f64::from_bits(state);
        if f.is_finite() {
            vals.push(f);
        }
        // Also small decimal-like numbers.
        vals.push(((state % 1_000_000) as f64) / ((state >> 32) % 1000 + 1) as f64);
    }
    vals
}

fn write_golden(path: &Path) {
    let mut out = String::new();
    for (scenario, options, lines) in scenario_transcripts() {
        let (tmp, server) = indexed_server_with(options);
        let root_str = tmp.path().to_string_lossy().into_owned();
        let db_str = tmp.db_path().to_string_lossy().into_owned();
        for line in lines {
            let raw_out = server.handle_line(&line);
            let normalized = raw_out
                .as_deref()
                .map(|s| normalize_wire(s, &root_str, &db_str));
            let notifs: Vec<String> = server
                .take_notifications()
                .iter()
                .map(Value::to_string)
                .collect();
            out.push_str(
                &json!({
                    "kind": "wire",
                    "scenario": scenario,
                    "input": line,
                    "output": normalized,
                    "notifications": notifs,
                })
                .to_string(),
            );
            out.push('\n');
        }
        // Also verify handle_message path on fresh message instances.
    }

    // Fresh server per single message -> handle_message & handle_line parity inputs.
    let (_tmp, server) = indexed_server_with(base_options("minimal"));
    server
        .handle_line(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"golden"}}}"#,
        )
        .unwrap();
    server.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    for line in [
        req(json!(1), "tools/list", Value::Null),
        req(json!(2), "resources/list", Value::Null),
        req(json!(3), "resources/templates/list", Value::Null),
        req(json!(4), "prompts/list", Value::Null),
        req(json!(5), "ping", Value::Null),
        req(json!(6), "unknown/method", Value::Null),
        tool_req(7, "get_outline", json!({ "path": "src/auth.ts" })),
        tool_req(
            8,
            "get_symbol",
            json!({ "symbol_id": "src/auth.ts::AuthService::login#method", "output_format": "toon" }),
        ),
        tool_req(9, "missing_tool", json!({})),
    ] {
        let parsed: Value = serde_json::from_str(&line).unwrap();
        let msg_out = server.handle_message(&parsed).map(|v| v.to_string());
        out.push_str(&json!({ "kind": "message", "input": line, "output": msg_out }).to_string());
        out.push('\n');
    }

    // Direct resource/prompt helpers with fixed timestamps.
    for (label, v) in [
        ("list_resources", resources::list_resources()),
        (
            "list_resource_templates",
            resources::list_resource_templates(),
        ),
        ("list_prompts", prompts::list_prompts()),
        (
            "project_map",
            resources::project_map(
                &server.context().store,
                server.context().project_root.as_path(),
            )
            .unwrap(),
        ),
        (
            "index_stats",
            resources::index_stats(&server.context().store).unwrap(),
        ),
    ] {
        out.push_str(
            &json!({ "kind": "direct", "label": label, "output": v.to_string() }).to_string(),
        );
        out.push('\n');
    }
    for (uri, now) in [
        ("project://map", "2026-01-01T00:00:00.000Z"),
        ("project://health", "2026-01-01T00:00:00.000Z"),
        ("project://insights", "2026-01-01T00:00:00.000Z"),
        ("project://dead-code", "2026-01-01T00:00:00.000Z"),
        ("project://untested", "2026-01-01T00:00:00.000Z"),
        ("project://surprises", "2026-01-01T00:00:00.000Z"),
        (
            "trace://state/%D0%BF%D1%80%D0%B8%D0%B2%D0%B5%D1%82",
            "2026-01-01T00:00:00.000Z",
        ),
    ] {
        let v = resources::read_resource(
            &server.context().store,
            &server.context().project_root,
            ":memory:",
            uri,
            now,
        )
        .unwrap();
        let fixed = v.to_string().replace(
            server.context().project_root.to_string_lossy().as_ref(),
            "<TMPROOT>",
        );
        out.push_str(
            &json!({ "kind": "read_resource_fixed", "uri": uri, "output": fixed }).to_string(),
        );
        out.push('\n');
    }

    for v in toon_corpus() {
        out.push_str(&json!({ "kind": "toon", "output": toon::encode(&v) }).to_string());
        out.push('\n');
    }
    for f in float_corpus() {
        out.push_str(
            &json!({ "kind": "float", "bits": f.to_bits(), "output": toon::format_js_number(f) })
                .to_string(),
        );
        out.push('\n');
    }
    // format_json_number on integers too.
    for n in [0i64, -1, i64::MIN, i64::MAX] {
        let num = serde_json::Number::from(n);
        out.push_str(
            &json!({ "kind": "int", "n": n, "output": toon::format_json_number(&num) }).to_string(),
        );
        out.push('\n');
    }
    for n in [0u64, u64::MAX] {
        let num = serde_json::Number::from(n);
        out.push_str(
            &json!({ "kind": "uint", "n": n, "output": toon::format_json_number(&num) })
                .to_string(),
        );
        out.push('\n');
    }

    std::fs::write(path, out).unwrap();
    eprintln!("wrote golden records to {}", path.display());
}

fn median(mut xs: Vec<Duration>) -> Duration {
    xs.sort();
    xs[xs.len() / 2]
}

fn bench_fn<F: FnMut() -> R, R>(name: &str, mut f: F) -> (String, f64) {
    // Warmup (bounded in both iterations and wall time).
    let warm_start = Instant::now();
    for _ in 0..20 {
        black_box(f());
        if warm_start.elapsed() >= Duration::from_millis(50) {
            break;
        }
    }
    // Calibrate iterations targeting ~20ms per sample (dt is in seconds!).
    let t0 = Instant::now();
    let mut iters = 1usize;
    loop {
        let batch_start = Instant::now();
        for _ in 0..iters {
            black_box(f());
        }
        let dt = batch_start.elapsed().as_secs_f64();
        let _ = t0;
        if dt >= 0.002 || iters >= 200_000 {
            iters = ((iters as f64) * (0.02 / dt.max(1e-6))).ceil().max(1.0) as usize;
            break;
        }
        iters *= 4;
    }
    iters = iters.clamp(1, 200_000);
    let mut samples = Vec::with_capacity(7);
    for _ in 0..7 {
        let start = Instant::now();
        for _ in 0..iters {
            black_box(f());
        }
        let per_iter_ns = start.elapsed().as_secs_f64() * 1e9 / iters as f64;
        samples.push(Duration::from_secs_f64(per_iter_ns / 1e9));
    }
    let med = median(samples);
    (name.to_string(), med.as_secs_f64() * 1e9)
}

fn run_bench() {
    let mut pending: Vec<(String, f64)> = Vec::new();
    let mut record = |kv: (String, f64)| {
        pending.push(kv);
    };

    let (_tmp, server) = indexed_server_with(base_options("minimal"));
    let init_generic = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"criterion","version":"1.0"}}}"#;
    let init_claude = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"claude-code","version":"1.0"}}}"#;
    server.handle_line(init_generic);
    server.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);

    record(bench_fn("wire.handle_line_initialize_warm", || {
        server.handle_line(black_box(init_generic))
    }));
    record(bench_fn("wire.handle_line_initialize_claude_warm", || {
        server.handle_line(black_box(init_claude))
    }));
    record(bench_fn("wire.tools_list_warm", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
    }));
    record(bench_fn("value.handle_message_tools_list_warm", || {
        let msg = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" });
        server.handle_message(&msg)
    }));
    record(bench_fn("registry.tools_list", || {
        server.registry().tools_list()
    }));
    record(bench_fn("wire.ping", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#)
    }));
    record(bench_fn("wire.notification_initialized", || {
        server.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
    }));
    record(bench_fn("err.parse_error", || {
        server.handle_line("not json at all")
    }));
    record(bench_fn("err.invalid_root_array", || {
        server.handle_line("[1,2,3]")
    }));
    record(bench_fn("err.missing_method", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":15}"#)
    }));
    record(bench_fn("err.invalid_method_type", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":42}"#)
    }));
    record(bench_fn("err.unknown_method", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":7,"method":"does/not/exist"}"#)
    }));
    record(bench_fn("err.unknown_tool", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"nope_tool","arguments":{}}}"#)
    }));
    record(bench_fn("err.tool_not_found_payload", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"get_outline","arguments":{"path":"src/missing.ts"}}}"#)
    }));

    for (label, line) in [
        (
            "get_outline",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_outline","arguments":{"path":"src/auth.ts"}}}"#,
        ),
        (
            "get_outline_toon",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_outline","arguments":{"path":"src/auth.ts","output_format":"toon"}}}"#,
        ),
        (
            "get_symbol",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_symbol","arguments":{"symbol_id":"src/auth.ts::AuthService::login#method"}}}"#,
        ),
        (
            "get_symbol_toon",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_symbol","arguments":{"symbol_id":"src/auth.ts::AuthService::login#method","output_format":"toon"}}}"#,
        ),
        (
            "search",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"search","arguments":{"query":"login"}}}"#,
        ),
        (
            "search_toon",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"search","arguments":{"query":"login","output_format":"toon"}}}"#,
        ),
        (
            "batch_4",
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"batch","arguments":{"calls":[{"tool":"search","args":{"query":"login"}},{"tool":"get_outline","args":{"path":"src/auth.ts"}},{"tool":"get_symbol","args":{"symbol_id":"src/auth.ts::AuthService::login#method"}},{"tool":"nope"}]}}}"#,
        ),
    ] {
        record(bench_fn(&format!("wire.tools_call.{label}"), || {
            server.handle_line(black_box(line))
        }));
    }

    record(bench_fn("wire.load_tools.discovery_minimal", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"load_tools","arguments":{}}}"#)
    }));
    record(bench_fn("wire.load_tools.already_loaded", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"load_tools","arguments":{"tools":["search"]}}}"#)
    }));

    record(bench_fn("wire.resources_list", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":12,"method":"resources/list"}"#)
    }));
    record(bench_fn("wire.resource_templates_list", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":13,"method":"resources/templates/list"}"#)
    }));
    record(bench_fn("wire.prompts_list", || {
        server.handle_line(r#"{"jsonrpc":"2.0","id":14,"method":"prompts/list"}"#)
    }));
    for uri in [
        "project://map",
        "project://health",
        "project://dead-code",
        "project://untested",
        "project://surprises",
        "project://god-nodes",
        "trace://state/task-42",
    ] {
        let line = req(json!(20), "resources/read", json!({ "uri": uri }));
        record(bench_fn(&format!("wire.resources_read.{uri}"), || {
            server.handle_line(black_box(&line))
        }));
    }
    for (label, name, args) in [
        (
            "state",
            "state",
            json!({ "goal": "Fix flaky test", "steps": "a,b,c" }),
        ),
        ("architecture", "architecture", json!({})),
        ("debug", "debug", json!({ "description": "login fails" })),
        ("onboard", "onboard", json!({})),
    ] {
        let line = req(
            json!(30),
            "prompts/get",
            json!({ "name": name, "arguments": args }),
        );
        record(bench_fn(&format!("wire.prompts_get.{label}"), || {
            server.handle_line(black_box(&line))
        }));
    }

    // Router server for disabled-tool path and router discovery.
    let (_tmp_r, router) = indexed_server_with(base_options("router"));
    router.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"claude-code"}}}"#);
    router.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    record(bench_fn("wire.router.tools_list_warm", || {
        router.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
    }));
    record(bench_fn("wire.router.disabled_tool", || {
        router.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search","arguments":{"query":"x"}}}"#)
    }));
    record(bench_fn("wire.router.load_tools.discovery", || {
        router.handle_line(r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"load_tools","arguments":{}}}"#)
    }));
    // Cold load_tools measurement: fresh Server sessions on the same DB (one open at a time),
    // timing only the handle_line call.
    {
        let db = _tmp_r.db_path();
        let root = _tmp_r.path().to_path_buf();
        let line = r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"load_tools","arguments":{"preset":"standard"}}}"#;
        let mut total = Duration::ZERO;
        let n = 200;
        for _ in 0..n {
            let s = Server::with_options(&root, &db, base_options("router")).unwrap();
            let t0 = Instant::now();
            black_box(s.handle_line(black_box(line)));
            total += t0.elapsed();
        }
        record((
            "cold.load_tools_preset_standard_exact".to_string(),
            total.as_secs_f64() * 1e9 / n as f64,
        ));
    }

    // TOON encoder standalone.
    let table = &toon_corpus().last().unwrap().clone();
    record(bench_fn("toon.encode_tabular_200", || {
        toon::encode(black_box(table))
    }));
    let mixed = json!({
        "items": (0..200).map(|i| json!({ "id": i, "nested": { "a": i, "b": format!("val_{}", i % 7) }, "tags": ["x", "y"], "flag": i % 2 == 0 })).collect::<Vec<_>>()
    });
    // Non-uniform nested tags -> tabular fails? tags arrays aren't objects so nested tabular fails -> mixed list items.
    record(bench_fn("toon.encode_mixed_200", || {
        toon::encode(black_box(&mixed))
    }));

    // serve_io in-memory loop: 2000 requests mixing tools/list, ping, tools/call, notifications, load_tools.
    {
        let mut input = String::new();
        for i in 0..2000 {
            match i % 10 {
                0 | 1 => input.push_str(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#),
                2 | 3 => input.push_str(r#"{"jsonrpc":"2.0","id":3,"method":"ping"}"#),
                4 => input.push_str(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
                5 | 6 | 7 => input.push_str(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"get_symbol","arguments":{"symbol_id":"src/auth.ts::AuthService::login#method"}}}"#),
                8 => input.push_str(r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"get_outline","arguments":{"path":"src/auth.ts","output_format":"toon"}}}"#),
                _ => input.push_str(r#"{"jsonrpc":"2.0","id":7,"method":"unknown"}"#),
            }
            input.push('\n');
        }
        record(bench_fn("stdio.serve_io_2000_mixed_lines", || {
            let mut reader = Cursor::new(input.as_bytes());
            let mut writer = Vec::with_capacity(4 << 20);
            server.serve_io(&mut reader, &mut writer).unwrap();
            black_box(writer.len());
        }));
    }

    let mut results: BTreeMap<String, f64> = pending.into_iter().collect();
    // Convert total loop time to per-line average for the stdio benchmarks.
    for key in ["stdio.serve_io_2000_mixed_lines"] {
        if let Some(v) = results.get_mut(key) {
            *v /= 2000.0;
        }
    }
    results.remove("stdio.serve_io_avg_per_line");

    println!("{:<48} {:>14}", "benchmark", "ns/op");
    for (k, v) in &results {
        println!("{:<48} {:>14.1}", k, v);
    }
    let json_out = serde_json::to_string_pretty(&results).unwrap();
    println!("---JSON---\n{json_out}");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("golden") => {
            let path = args
                .get(2)
                .map(String::as_str)
                .unwrap_or("/tmp/mcp-golden.jsonl");
            write_golden(Path::new(path));
        }
        Some("bench") => run_bench(),
        _ => eprintln!("usage: mcp_protocol_probe <golden <path>|bench>"),
    }
}
