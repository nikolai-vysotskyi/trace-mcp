// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Criterion benchmarks for SQLite persistence, FTS search and graph writes.
//!
//! All fixture data and store seeding happen before the timed routine; the
//! fixture is deterministic (fixed file/symbol layout, no timestamps).

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use trace_core::{EdgeSpec, ExtractedFile, ExtractedSymbol, Language, NodeRef};
use trace_store::{SearchFilter, Store};

const FILES: usize = 64;
const SYMBOLS_PER_FILE: usize = 8;
const BATCH_FILES: usize = 32;

fn make_file(file_idx: usize) -> (ExtractedFile, String) {
    let path = format!("src/file_{file_idx:03}.ts");
    let mut source = String::new();
    let mut symbols = Vec::with_capacity(SYMBOLS_PER_FILE);
    for i in 0..SYMBOLS_PER_FILE {
        let name = if i == 0 {
            "login".to_string()
        } else {
            format!("handler_{i}_{file_idx}")
        };
        let start = source.len();
        source.push_str(&format!(
            "export function {name}(value: string): string {{ return value.trim(); }}\n"
        ));
        let end = source.len().saturating_sub(1);
        let line = (i + 1) as i64;
        symbols.push(ExtractedSymbol::new(
            &path,
            &name,
            "function",
            Some(format!("module_{file_idx}.{name}")),
            None,
            Some(format!("function {name}(value: string): string")),
            start,
            end,
            line,
            line,
        ));
    }
    let extracted = ExtractedFile {
        path,
        language: Language::TypeScript,
        content_hash: format!("hash-{file_idx:03}"),
        byte_length: source.len(),
        symbols,
        calls: Vec::new(),
        imports: Vec::new(),
    };
    (extracted, source)
}

fn make_edges() -> Vec<EdgeSpec> {
    let mut edges = Vec::with_capacity(FILES);
    for file_idx in 0..FILES {
        let source = format!("src/file_{file_idx:03}.ts::handler_1_{file_idx}#function");
        let target = format!("src/file_{file_idx:03}.ts::handler_2_{file_idx}#function");
        edges.push(EdgeSpec::new(
            NodeRef::Symbol(source),
            NodeRef::Symbol(target),
            "calls",
        ));
    }
    edges
}

fn seed_store(store: &Store) {
    let files: Vec<(ExtractedFile, String)> = (0..FILES).map(make_file).collect();
    store
        .with_bulk_fts(|s| {
            for (extracted, source) in &files {
                s.persist_extracted_file_with_source(extracted, source, Some(1))?;
            }
            Ok(())
        })
        .unwrap();
}

fn bench_persist(c: &mut Criterion) {
    let tmp = trace_testkit::TempDir::new("bench-store-persist");
    let store = Store::open(tmp.db_path()).unwrap();
    let (extracted, source) = make_file(0);
    store
        .persist_extracted_file_with_source(&extracted, &source, Some(1))
        .unwrap();

    let mut group = c.benchmark_group("persist_extracted_file_with_source");
    group.bench_function("update_single_file", |b| {
        b.iter(|| {
            black_box(
                store
                    .persist_extracted_file_with_source(&extracted, &source, Some(2))
                    .unwrap(),
            )
        });
    });

    let batch: Vec<(ExtractedFile, String)> = (0..BATCH_FILES).map(make_file).collect();
    group.bench_function("batch_32_files_bulk_fts", |b| {
        b.iter_batched(
            || Store::open_in_memory().unwrap(),
            |store| {
                let result = store.with_bulk_fts(|s| {
                    for (extracted, source) in &batch {
                        s.persist_extracted_file_with_source(extracted, source, Some(1))?;
                    }
                    Ok(())
                });
                result.unwrap();
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn bench_search(c: &mut Criterion) {
    let store = Store::open_in_memory().unwrap();
    seed_store(&store);
    let tokens = vec!["login".to_string()];
    let filter = SearchFilter::default();

    assert!(store.search_fts(&tokens, &filter, 20, 0).unwrap().total > 0);
    assert!(
        store
            .search_like(&tokens, "login", &filter, 20, 0)
            .unwrap()
            .total
            > 0
    );

    let mut group = c.benchmark_group("fts");
    group.bench_function("search_fts", |b| {
        b.iter(|| black_box(store.search_fts(&tokens, &filter, 20, 0).unwrap()));
    });
    group.bench_function("search_like", |b| {
        b.iter(|| black_box(store.search_like(&tokens, "login", &filter, 20, 0).unwrap()));
    });
    group.bench_function("rebuild", |b| {
        b.iter(|| {
            store.rebuild_fts().unwrap();
        });
    });
    group.finish();
}

fn bench_insert_edges(c: &mut Criterion) {
    let store = Store::open_in_memory().unwrap();
    seed_store(&store);
    let edges = make_edges();
    let mut group = c.benchmark_group("insert_edges");
    group.bench_function("batch_64", |b| {
        b.iter_batched(
            || {
                store.connection().execute("DELETE FROM edges", []).unwrap();
            },
            |_| {
                black_box(store.insert_edges(&edges).unwrap());
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

fn bench_open(c: &mut Criterion) {
    let tmp = trace_testkit::TempDir::new("bench-store-open");
    let db = tmp.db_path();
    let mut group = c.benchmark_group("store_open");
    group.bench_function("fresh_database", |b| {
        b.iter_batched(
            || {
                for suffix in ["", "-wal", "-shm"] {
                    let _ = std::fs::remove_file(format!("{}{suffix}", db.display()));
                }
            },
            |_| {
                let store = Store::open(&db).unwrap();
                black_box(store.schema_version().unwrap());
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_persist,
    bench_search,
    bench_insert_edges,
    bench_open
);
criterion_main!(benches);
