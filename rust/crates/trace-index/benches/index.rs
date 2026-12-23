// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Criterion benchmarks for resolver loading and cross-file edge resolution.
//!
//! The fixture project and SQLite store are built once before timing; the
//! benchmark only measures the in-memory resolution pass.

use std::hint::black_box;
use std::path::PathBuf;

use criterion::{criterion_group, criterion_main, Criterion};
use trace_index::resolvers::load_project_resolvers;
use trace_index::{resolve_edges, PendingFile};
use trace_parse::ParserRegistry;
use trace_store::Store;
use trace_testkit::{write_file, TempDir};

const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "baseUrl": ".",
    "paths": { "@/*": ["src/*"] }
  }
}"#;

const COMPOSER: &str = r#"{
  "autoload": { "psr-4": { "App\\": "app/" } }
}"#;

const GO_MOD: &str = "module example.com/bench\n\ngo 1.22\n";

const TOKEN_TS: &str = r#"export function signToken(userId: string): string {
  return `tok_${userId}`;
}
"#;

const AUTH_TS: &str = r#"import { signToken } from '@/token';

export class AuthService {
  login(email: string): string {
    return signToken(email);
  }
}

export function normalize(value: string): string {
  return value.trim();
}
"#;

const API_TS: &str = r#"import { AuthService, normalize } from './auth';

export function run(email: string): string {
  const service = new AuthService();
  return normalize(service.login(email));
}
"#;

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    store: Store,
    pending: Vec<PendingFile>,
}

fn setup_fixture() -> Fixture {
    let tmp = TempDir::new("bench-index");
    let root = tmp.path().to_path_buf();
    write_file(&root, "tsconfig.json", TSCONFIG);
    write_file(&root, "composer.json", COMPOSER);
    write_file(&root, "go.mod", GO_MOD);
    write_file(&root, "src/token.ts", TOKEN_TS);
    write_file(&root, "src/auth.ts", AUTH_TS);
    write_file(&root, "src/api.ts", API_TS);

    let registry = ParserRegistry::new();
    let store = Store::open_in_memory().unwrap();
    let mut pending = Vec::new();
    for (path, source) in [
        ("src/token.ts", TOKEN_TS),
        ("src/auth.ts", AUTH_TS),
        ("src/api.ts", API_TS),
    ] {
        let extracted = registry.parse_file(path, source).unwrap().unwrap();
        pending.push(PendingFile {
            path: extracted.path.clone(),
            language: Some(extracted.language),
            symbols: extracted.symbols.clone(),
            calls: extracted.calls.clone(),
            imports: extracted.imports.clone(),
            integrations: Vec::new(),
        });
        store
            .persist_extracted_file_with_source(&extracted, source, Some(1))
            .unwrap();
    }
    Fixture {
        _tmp: tmp,
        root,
        store,
        pending,
    }
}

fn setup_many_files_fixture(file_count: usize) -> Fixture {
    let tmp = TempDir::new("bench-index-many");
    let root = tmp.path().to_path_buf();
    write_file(&root, "tsconfig.json", TSCONFIG);
    let registry = ParserRegistry::new();
    let store = Store::open_in_memory().unwrap();
    let mut sources: Vec<(String, String)> = Vec::with_capacity(file_count + 1);
    sources.push((
        "src/shared.ts".to_string(),
        "export function shared(value: number): number {\n  return value + 1;\n}\n".to_string(),
    ));
    for i in 0..file_count {
        sources.push((
            format!("src/f_{i}.ts"),
            format!(
                "import {{ shared }} from './shared';\nexport function f_{i}(value: number): number {{\n  return shared(value);\n}}\n"
            ),
        ));
    }
    let mut pending = Vec::with_capacity(sources.len());
    for (path, source) in &sources {
        let extracted = registry.parse_file(path, source).unwrap().unwrap();
        pending.push(PendingFile {
            path: extracted.path.clone(),
            language: Some(extracted.language),
            symbols: extracted.symbols.clone(),
            calls: extracted.calls.clone(),
            imports: extracted.imports.clone(),
            integrations: Vec::new(),
        });
        store
            .persist_extracted_file_with_source(&extracted, source, Some(1))
            .unwrap();
    }
    Fixture {
        _tmp: tmp,
        root,
        store,
        pending,
    }
}

fn bench_resolve_edges(c: &mut Criterion) {
    let fixture = setup_fixture();
    let initial = resolve_edges(&fixture.store, &fixture.pending, &fixture.root).unwrap();
    assert!(
        initial.inserted > 0,
        "benchmark fixture should produce edges, got {initial:?}"
    );

    let mut group = c.benchmark_group("resolve_edges");
    group.bench_function("three_ts_files", |b| {
        b.iter(|| {
            black_box(resolve_edges(&fixture.store, &fixture.pending, &fixture.root).unwrap())
        });
    });
    group.finish();

    let many = setup_many_files_fixture(120);
    let initial_many = resolve_edges(&many.store, &many.pending, &many.root).unwrap();
    assert!(
        initial_many.inserted > 200,
        "many-file fixture should produce a multi-chunk edge batch, got {initial_many:?}"
    );
    let mut group = c.benchmark_group("resolve_edges");
    group.bench_function("many_files_120", |b| {
        b.iter(|| black_box(resolve_edges(&many.store, &many.pending, &many.root).unwrap()));
    });
    group.finish();
}

fn bench_load_project_resolvers(c: &mut Criterion) {
    let fixture = setup_fixture();
    let mut group = c.benchmark_group("load_project_resolvers");
    group.bench_function("tsconfig_composer_gomod", |b| {
        b.iter(|| black_box(load_project_resolvers(&fixture.root)));
    });
    group.finish();
}

criterion_group!(benches, bench_resolve_edges, bench_load_project_resolvers);
criterion_main!(benches);
