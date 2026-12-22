// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Criterion benchmarks for language parsing hot paths.
//!
//! Fixtures are static source files loaded at compile time, so the timed
//! region covers only parsing (not fixture IO or hashing).

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};
use trace_parse::php::PhpPlugin;
use trace_parse::typescript::TypeScriptPlugin;
use trace_parse::{LanguagePlugin, ParserRegistry};

const TS_SOURCE: &str = include_str!("../../../fixtures/sample-repo/src/auth.ts");
const TSX_SOURCE: &str = include_str!("../../../fixtures/sample-repo/src/ui/Button.tsx");
const PHP_SOURCE: &str = include_str!("../../../fixtures/sample-repo/app/Models/User.php");

fn bench_parse_file_with_meta(c: &mut Criterion) {
    let registry = ParserRegistry::new();
    let cases = [
        ("typescript", "src/auth.ts", TS_SOURCE),
        ("tsx", "src/ui/Button.tsx", TSX_SOURCE),
        ("php", "app/Models/User.php", PHP_SOURCE),
    ];
    let content_hash = "0".repeat(64);
    let mut group = c.benchmark_group("parse_file_with_meta");
    for (label, path, source) in cases {
        let byte_length = source.len();
        assert!(
            registry
                .parse_file_with_meta(path, source, content_hash.clone(), byte_length)
                .unwrap()
                .is_some(),
            "fixture should be supported: {path}"
        );
        group.bench_function(label, |b| {
            b.iter(|| {
                black_box(
                    registry
                        .parse_file_with_meta(path, source, content_hash.clone(), byte_length)
                        .unwrap(),
                )
            });
        });
    }
    group.finish();
}

fn bench_plugin_parse(c: &mut Criterion) {
    let ts = TypeScriptPlugin;
    let php = PhpPlugin;
    let mut group = c.benchmark_group("plugin_parse");
    group.bench_function("typescript", |b| {
        b.iter(|| black_box(ts.parse("src/auth.ts", TS_SOURCE).unwrap()));
    });
    group.bench_function("php", |b| {
        b.iter(|| black_box(php.parse("app/Models/User.php", PHP_SOURCE).unwrap()));
    });
    group.finish();
}

criterion_group!(benches, bench_parse_file_with_meta, bench_plugin_parse);
criterion_main!(benches);
