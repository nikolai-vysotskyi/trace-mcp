// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! EmbeddingPipeline contract tests: batching, stale-symbol protection,
//! provider/model/dim consistency, circuit-breaker persistence and fixtures.

mod common;

use std::cell::{Cell, RefCell};

use rusqlite::Connection;
use trace_ai::{
    build_embedding_text, decode_embedding, read_embedding_breaker_state, AiError, AiResult,
    BlobVectorStore, Clock, EmbeddingBreakerState, EmbeddingPipeline, EmbeddingPipelineOptions,
    EmbeddingRunDiagnostics, EmbeddingService, EmbeddingTask, FallbackEmbeddingService,
    SymbolEmbeddingInput, COOLDOWN_MS,
};
use trace_store::Store;

use common::{seed_symbols, FailKind, FailingEmbeddingService, FixedEmbeddingService, TestClock};

#[test]
fn build_embedding_text_matches_ts_truthiness() {
    let full = SymbolEmbeddingInput {
        name: "Foo".to_string(),
        fqn: Some("App.Foo".to_string()),
        kind: "class".to_string(),
        signature: Some("class Foo {}".to_string()),
        summary: Some("Foo class".to_string()),
    };
    assert_eq!(
        build_embedding_text(&full),
        "class App.Foo class Foo {} Foo class"
    );

    let no_fqn = SymbolEmbeddingInput {
        name: "Bar".to_string(),
        fqn: None,
        kind: "function".to_string(),
        signature: None,
        summary: Some("Bar summary".to_string()),
    };
    assert_eq!(build_embedding_text(&no_fqn), "function Bar Bar summary");

    let no_summary = SymbolEmbeddingInput {
        name: "Baz".to_string(),
        fqn: Some("App.Baz".to_string()),
        kind: "method".to_string(),
        signature: Some("baz(): void".to_string()),
        summary: None,
    };
    assert_eq!(
        build_embedding_text(&no_summary),
        "method App.Baz baz(): void"
    );

    let empty_parts = SymbolEmbeddingInput {
        name: "Qux".to_string(),
        fqn: Some("App.Qux".to_string()),
        kind: "function".to_string(),
        signature: Some(String::new()),
        summary: Some(String::new()),
    };
    assert_eq!(build_embedding_text(&empty_parts), "function App.Qux");
}

#[test]
fn first_run_stamps_meta_indexes_in_batches_and_second_run_is_noop() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    let service = FixedEmbeddingService::new(3, "mock-model", None);
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);

    assert_eq!(pipeline.index_unembedded().unwrap(), 3);
    assert_eq!(vectors.count().unwrap(), 3);
    assert_eq!(service.calls.get(), 1);
    let meta = vectors.get_meta().unwrap().unwrap();
    assert_eq!(meta.model, "mock-model");
    assert_eq!(meta.dim, 3);
    assert_eq!(meta.provider.as_deref(), Some("unknown"));
    assert_eq!(
        pipeline.last_run_diagnostics(),
        EmbeddingRunDiagnostics::default()
    );

    // Second run finds nothing unembedded.
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    assert_eq!(service.calls.get(), 1);
}

#[test]
fn skips_already_embedded_symbols_and_index_symbol_works() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    vectors.insert(1, &[1.0, 0.0, 0.0]).unwrap();

    let service = FixedEmbeddingService::new(3, "mock-model", Some("mock"));
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);
    assert_eq!(pipeline.index_unembedded().unwrap(), 2);
    assert_eq!(vectors.count().unwrap(), 3);

    // index_symbol embeds and stores one explicit symbol/text.
    conn.execute(
        "INSERT INTO symbols (id, file_id, symbol_id, name, kind, fqn, signature, byte_start, byte_end) \
         VALUES (4, 1, 's4', 'New', 'function', 'New', 'fn new', 30, 40)",
        [],
    )
    .unwrap();
    pipeline.index_symbol(4, "function New fn new").unwrap();
    assert_eq!(vectors.count().unwrap(), 4);
}

#[test]
fn reindex_all_clears_reembeds_and_writes_meta_even_when_empty() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    vectors.insert(1, &[1.0, 0.0, 0.0]).unwrap();

    let service = FixedEmbeddingService::new(3, "mock-model", None);
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);
    assert_eq!(pipeline.reindex_all().unwrap(), 3);
    assert_eq!(vectors.count().unwrap(), 3);
    assert_eq!(
        vectors.get_meta().unwrap().unwrap().provider.as_deref(),
        Some("unknown")
    );

    // Empty store: still stamps meta for the configured model/dim.
    let empty = Store::open_in_memory().unwrap();
    let empty_conn = empty.connection();
    let empty_vectors = BlobVectorStore::new(empty_conn).unwrap();
    let empty_service = FixedEmbeddingService::new(4, "fresh-model", Some("mock"));
    let mut empty_pipeline = EmbeddingPipeline::new(empty_conn, &empty_service, &empty_vectors);
    assert_eq!(empty_pipeline.reindex_all().unwrap(), 0);
    let meta = empty_vectors.get_meta().unwrap().unwrap();
    assert_eq!(meta.model, "fresh-model");
    assert_eq!(meta.dim, 4);
    assert_eq!(meta.provider.as_deref(), Some("mock"));
}

#[test]
fn model_dim_and_provider_drift_rebuild_by_default() {
    // Model change (same provider/dim).
    {
        let store = Store::open_in_memory().unwrap();
        let conn = store.connection();
        seed_symbols(conn);
        let vectors = BlobVectorStore::new(conn).unwrap();

        let svc1 = FixedEmbeddingService::new(3, "model-a", Some("openai"));
        let mut p1 = EmbeddingPipeline::new(conn, &svc1, &vectors);
        assert_eq!(p1.index_unembedded().unwrap(), 3);
        assert_eq!(vectors.get_meta().unwrap().unwrap().model, "model-a");

        let svc2 = FixedEmbeddingService::new(3, "model-b", Some("openai"));
        let mut p2 = EmbeddingPipeline::new(conn, &svc2, &vectors);
        assert_eq!(p2.index_unembedded().unwrap(), 3);
        assert_eq!(vectors.count().unwrap(), 3);
        let meta = vectors.get_meta().unwrap().unwrap();
        assert_eq!(meta.model, "model-b");
        assert_eq!(meta.provider.as_deref(), Some("openai"));
    }

    // Dimension change drops old incompatible vectors and re-embeds.
    {
        let store = Store::open_in_memory().unwrap();
        let conn = store.connection();
        seed_symbols(conn);
        let vectors = BlobVectorStore::new(conn).unwrap();

        let svc1 = FixedEmbeddingService::new(3, "model-a", Some("openai"));
        let mut p1 = EmbeddingPipeline::new(conn, &svc1, &vectors);
        p1.index_unembedded().unwrap();

        let svc2 = FixedEmbeddingService::new(8, "model-a", Some("openai"));
        let mut p2 = EmbeddingPipeline::new(conn, &svc2, &vectors);
        assert_eq!(p2.index_unembedded().unwrap(), 3);
        assert_eq!(vectors.get_meta().unwrap().unwrap().dim, 8);
        assert_eq!(vectors.count().unwrap(), 3);
    }

    // Provider change (same model/dim) rebuilds by default.
    {
        let store = Store::open_in_memory().unwrap();
        let conn = store.connection();
        seed_symbols(conn);
        let vectors = BlobVectorStore::new(conn).unwrap();

        let svc1 = FixedEmbeddingService::new(3, "shared-model", Some("openai"));
        let mut p1 = EmbeddingPipeline::new(conn, &svc1, &vectors);
        p1.index_unembedded().unwrap();

        let svc2 = FixedEmbeddingService::new(3, "shared-model", Some("ollama"));
        let mut p2 = EmbeddingPipeline::new(conn, &svc2, &vectors);
        assert_eq!(p2.index_unembedded().unwrap(), 3);
        assert_eq!(vectors.count().unwrap(), 3);
        assert_eq!(
            vectors.get_meta().unwrap().unwrap().provider.as_deref(),
            Some("ollama")
        );
    }
}

#[test]
fn strict_mode_throws_provider_mismatch_and_leaves_index_intact() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    let svc1 = FixedEmbeddingService::new(3, "m", Some("openai"));
    let mut p1 = EmbeddingPipeline::new(conn, &svc1, &vectors);
    p1.index_unembedded().unwrap();

    let strict = EmbeddingPipelineOptions {
        auto_rebuild_on_provider_mismatch: false,
    };
    let svc2 = FixedEmbeddingService::new(3, "m", Some("ollama"));
    let mut p2 = EmbeddingPipeline::with_options(conn, &svc2, &vectors, strict);
    let err = p2.index_unembedded().unwrap_err();
    match &err {
        AiError::ProviderMismatch {
            stored_provider,
            stored_model,
            active_provider,
            active_model,
        } => {
            assert_eq!(stored_provider, "openai");
            assert_eq!(stored_model, "m");
            assert_eq!(active_provider, "ollama");
            assert_eq!(active_model, "m");
        }
        other => panic!("expected ProviderMismatch, got {other:?}"),
    }
    assert!(err.to_string().contains("openai/m"));
    assert!(err.to_string().contains("ollama/m"));
    assert_eq!(
        vectors.get_meta().unwrap().unwrap().provider.as_deref(),
        Some("openai")
    );
    assert_eq!(vectors.count().unwrap(), 3);

    // Model drift with strict mode also errors with the TS message shape.
    let svc3 = FixedEmbeddingService::new(3, "large", Some("openai"));
    let mut p3 = EmbeddingPipeline::with_options(conn, &svc3, &vectors, strict);
    let err = p3.index_unembedded().unwrap_err();
    assert!(err.to_string().contains("openai/m"));
    assert!(err.to_string().contains("openai/large"));
}

#[test]
fn legacy_index_without_provider_is_accepted_and_backfilled() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    vectors.set_meta("legacy-model", 3, None).unwrap();
    vectors.insert(1, &[1.0, 0.0, 0.0]).unwrap();
    vectors.insert(2, &[0.0, 1.0, 0.0]).unwrap();

    let strict = EmbeddingPipelineOptions {
        auto_rebuild_on_provider_mismatch: false,
    };
    let service = FixedEmbeddingService::new(3, "legacy-model", Some("ollama"));
    let mut pipeline = EmbeddingPipeline::with_options(conn, &service, &vectors, strict);
    assert_eq!(pipeline.index_unembedded().unwrap(), 1);
    let meta = vectors.get_meta().unwrap().unwrap();
    assert_eq!(meta.model, "legacy-model");
    assert_eq!(meta.provider.as_deref(), Some("ollama"));
    // Existing vectors were preserved (no clear) and the missing one added.
    assert_eq!(vectors.count().unwrap(), 3);
    let nearest = vectors.search(&[1.0, 0.0, 0.0], 1).unwrap();
    assert_eq!(nearest[0].id, 1);
}

#[test]
fn strict_mode_first_run_stamps_without_throwing() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    let strict = EmbeddingPipelineOptions {
        auto_rebuild_on_provider_mismatch: false,
    };
    let service = FixedEmbeddingService::new(3, "m", Some("openai"));
    let mut pipeline = EmbeddingPipeline::with_options(conn, &service, &vectors, strict);
    assert_eq!(pipeline.index_unembedded().unwrap(), 3);
    assert_eq!(
        vectors.get_meta().unwrap().unwrap().provider.as_deref(),
        Some("openai")
    );
}

struct ProbeDimensionService {
    reported_dims: usize,
    probed: Option<usize>,
    out_dims: usize,
}

impl EmbeddingService for ProbeDimensionService {
    fn embed(&self, text: &str, task: EmbeddingTask) -> AiResult<Vec<f32>> {
        let mut out = self.embed_batch(&[text.to_string()], task)?;
        Ok(out.pop().unwrap_or_default())
    }

    fn embed_batch(&self, texts: &[String], _task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|_| vec![0.5; self.out_dims]).collect())
    }

    fn dimensions(&self) -> usize {
        self.reported_dims
    }

    fn model_name(&self) -> String {
        "probed-model".to_string()
    }

    fn probe_dimensions(&self) -> AiResult<Option<usize>> {
        Ok(self.probed)
    }
}

#[test]
fn positive_probe_dimensions_result_is_used_even_when_dimensions_reports_zero() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    // dimensions() deliberately stays 0; only probe_dimensions() knows 4.
    let service = ProbeDimensionService {
        reported_dims: 0,
        probed: Some(4),
        out_dims: 4,
    };
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);
    assert_eq!(pipeline.index_unembedded().unwrap(), 3);
    assert_eq!(vectors.count().unwrap(), 3);
    let meta = vectors.get_meta().unwrap().unwrap();
    assert_eq!(meta.model, "probed-model");
    assert_eq!(meta.dim, 4);
    assert_eq!(meta.provider.as_deref(), Some("unknown"));
}

#[test]
fn fallback_service_with_zero_dims_never_stamps_meta() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();

    let service = FallbackEmbeddingService;
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    assert_eq!(vectors.get_meta().unwrap(), None);
    assert_eq!(vectors.count().unwrap(), 0);
}

struct DeletingMidFlightService<'a> {
    conn: &'a Connection,
    done: Cell<bool>,
    seen: RefCell<Vec<String>>,
}

impl EmbeddingService for DeletingMidFlightService<'_> {
    fn embed(&self, text: &str, task: EmbeddingTask) -> AiResult<Vec<f32>> {
        let mut out = self.embed_batch(&[text.to_string()], task)?;
        Ok(out.pop().unwrap_or_default())
    }

    fn embed_batch(&self, texts: &[String], _task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        self.seen.borrow_mut().extend(texts.iter().cloned());
        if !self.done.get() {
            self.done.set(true);
            self.conn
                .execute("DELETE FROM symbols WHERE id = 2", [])
                .unwrap();
        }
        Ok(texts.iter().map(|_| vec![0.1, 0.2, 0.3]).collect())
    }

    fn dimensions(&self) -> usize {
        3
    }

    fn model_name(&self) -> String {
        "mock-model".to_string()
    }
}

#[test]
fn batch_keeps_remaining_symbols_when_one_is_deleted_mid_flight() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    let service = DeletingMidFlightService {
        conn,
        done: Cell::new(false),
        seen: RefCell::new(Vec::new()),
    };
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);

    assert_eq!(pipeline.index_unembedded().unwrap(), 2);
    assert_eq!(vectors.count().unwrap(), 2);
    assert_eq!(pipeline.last_run_diagnostics().failed_batches, 0);
}

struct StaleReuseService<'a> {
    conn: &'a Connection,
    mutated: Cell<bool>,
    calls: RefCell<Vec<Vec<String>>>,
}

impl EmbeddingService for StaleReuseService<'_> {
    fn embed(&self, text: &str, task: EmbeddingTask) -> AiResult<Vec<f32>> {
        let mut out = self.embed_batch(&[text.to_string()], task)?;
        Ok(out.pop().unwrap_or_default())
    }

    fn embed_batch(&self, texts: &[String], _task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        self.calls.borrow_mut().push(texts.to_vec());
        if !self.mutated.get() {
            self.mutated.set(true);
            self.conn
                .execute_batch(
                    "DELETE FROM symbols WHERE id = 3; \
                     INSERT INTO symbols (id, file_id, symbol_id, name, kind, fqn, signature, byte_start, byte_end) \
                     VALUES (3, 1, 'sym-3b', 'Qux', 'method', 'App.Qux', 'qux(): void', 200, 300);",
                )
                .unwrap();
        }
        Ok(texts
            .iter()
            .map(|text| vec![text.len() as f32, 0.0, 0.0])
            .collect())
    }

    fn dimensions(&self) -> usize {
        3
    }

    fn model_name(&self) -> String {
        "mock-model".to_string()
    }
}

#[test]
fn stale_vector_is_not_attached_to_a_reused_symbol_id() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    let service = StaleReuseService {
        conn,
        mutated: Cell::new(false),
        calls: RefCell::new(Vec::new()),
    };
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);

    assert_eq!(pipeline.index_unembedded().unwrap(), 3);
    let calls = service.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1], vec!["method App.Qux qux(): void".to_string()]);

    let blob: Vec<u8> = conn
        .query_row(
            "SELECT embedding FROM symbol_embeddings WHERE symbol_id = 3",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let decoded = decode_embedding(&blob);
    assert_eq!(decoded[0], "method App.Qux qux(): void".len() as f32);
}

#[test]
fn breaker_persists_trips_and_recovers_through_reset() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    let clock = TestClock::new(1_700_000_000_000);
    let failing = FailingEmbeddingService::new(3, "mock-model", None, FailKind::Backend);
    let mut pipeline = EmbeddingPipeline::with_clock(
        conn,
        &failing,
        &vectors,
        EmbeddingPipelineOptions::default(),
        Box::new(clock.clone()),
    );

    // First failed batch persists the counter but does not trip yet.
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    assert_eq!(failing.calls.get(), 1);
    let diag = pipeline.last_run_diagnostics();
    assert_eq!(diag.failed_batches, 1);
    assert!(!diag.breaker_tripped);
    assert_eq!(
        diag.last_error.as_deref(),
        Some("embedding backend error: network error")
    );
    let state = read_embedding_breaker_state(conn).unwrap();
    assert_eq!(state.disabled_until_ms, 0);
    assert_eq!(state.consecutive_failures, 1);
    assert_eq!(state.last_failure_at, clock.now_ms());

    // Second consecutive failure trips the breaker and stamps the cooldown.
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    assert_eq!(failing.calls.get(), 2);
    let diag = pipeline.last_run_diagnostics();
    assert!(diag.breaker_tripped);
    let state = read_embedding_breaker_state(conn).unwrap();
    assert_eq!(state.disabled_until_ms, clock.now_ms() + COOLDOWN_MS);
    assert_eq!(state.consecutive_failures, 2);
    assert!(state.last_error.is_some());

    // Open cooldown short-circuits runs without calling the provider.
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    assert_eq!(failing.calls.get(), 2);

    // A fresh pipeline resumes the persisted cooldown.
    let mut resumed = EmbeddingPipeline::with_clock(
        conn,
        &failing,
        &vectors,
        EmbeddingPipelineOptions::default(),
        Box::new(clock.clone()),
    );
    assert_eq!(resumed.index_unembedded().unwrap(), 0);
    assert_eq!(failing.calls.get(), 2);

    // After the window ends the provider is probed again.
    clock.set(clock.now_ms() + COOLDOWN_MS + 1);
    assert_eq!(resumed.index_unembedded().unwrap(), 0);
    assert_eq!(failing.calls.get(), 3);

    // Explicit reset clears persisted state and lets a healthy service run.
    resumed.reset_circuit_breaker();
    assert_eq!(read_embedding_breaker_state(conn), None);
    let healthy = FixedEmbeddingService::new(3, "mock-model", None);
    let mut recovered = EmbeddingPipeline::new(conn, &healthy, &vectors);
    assert_eq!(recovered.index_unembedded().unwrap(), 3);
    assert_eq!(vectors.count().unwrap(), 3);
}

#[test]
fn host_unreachable_trips_breaker_immediately() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    let clock = TestClock::new(1_700_000_000_000);
    let failing = FailingEmbeddingService::new(3, "mock-model", None, FailKind::HostUnreachable);
    let mut pipeline = EmbeddingPipeline::with_clock(
        conn,
        &failing,
        &vectors,
        EmbeddingPipelineOptions::default(),
        Box::new(clock.clone()),
    );

    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    assert_eq!(failing.calls.get(), 1);
    let diag = pipeline.last_run_diagnostics();
    assert_eq!(diag.failed_batches, 1);
    assert!(diag.breaker_tripped);
    assert!(diag
        .last_error
        .as_deref()
        .unwrap()
        .contains("host unreachable"));

    let state = read_embedding_breaker_state(conn).unwrap();
    assert_eq!(state.disabled_until_ms, clock.now_ms() + COOLDOWN_MS);
    assert_eq!(state.consecutive_failures, 2);

    pipeline.reset_circuit_breaker();
    assert_eq!(read_embedding_breaker_state(conn), None);
    let healthy = FixedEmbeddingService::new(3, "mock-model", None);
    let mut recovered = EmbeddingPipeline::new(conn, &healthy, &vectors);
    assert_eq!(recovered.index_unembedded().unwrap(), 3);
}

#[test]
fn diagnostics_dimension_mismatch_semantics() {
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    seed_symbols(conn);
    let vectors = BlobVectorStore::new(conn).unwrap();
    let clock = TestClock::new(1_700_000_000_000);

    let mismatch = FailingEmbeddingService::new(3, "mock-model", None, FailKind::DimensionMismatch);
    let mut pipeline = EmbeddingPipeline::with_clock(
        conn,
        &mismatch,
        &vectors,
        EmbeddingPipelineOptions::default(),
        Box::new(clock.clone()),
    );
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    let diag = pipeline.last_run_diagnostics();
    assert_eq!(diag.failed_batches, 1);
    assert!(!diag.breaker_tripped);
    assert!(diag.dimension_mismatch);
    assert_eq!(mismatch.calls.get(), 1);

    // Second consecutive failure trips the breaker; still a pure mismatch.
    assert_eq!(pipeline.index_unembedded().unwrap(), 0);
    let diag = pipeline.last_run_diagnostics();
    assert!(diag.breaker_tripped);
    assert!(diag.dimension_mismatch);
    assert_eq!(mismatch.calls.get(), 2);

    // A different failure type clears the per-run dimensionMismatch flag.
    pipeline.reset_circuit_breaker();
    let backend = FailingEmbeddingService::new(3, "mock-model", None, FailKind::Backend);
    let mut other = EmbeddingPipeline::new(conn, &backend, &vectors);
    assert_eq!(other.index_unembedded().unwrap(), 0);
    let diag = other.last_run_diagnostics();
    assert_eq!(diag.failed_batches, 1);
    assert!(!diag.breaker_tripped);
    assert!(!diag.dimension_mismatch);
}

#[test]
fn fixture_symbols_produce_expected_embedding_texts() {
    let fixture_path = trace_testkit::fixture_path("wp-j/embedding-fixture.json");
    let raw = std::fs::read_to_string(&fixture_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", fixture_path.display()));
    let fixture: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let model = fixture["model"].as_str().unwrap();
    let dims = fixture["dimensions"].as_u64().unwrap() as usize;
    let provider = fixture["provider"].as_str().unwrap();
    let symbols = fixture["symbols"].as_array().unwrap();
    let expected: Vec<String> = fixture["expected_texts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();

    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    conn.execute(
        "INSERT INTO files (id, path, language, indexed_at) \
         VALUES (1, 'fixture.ts', 'typescript', datetime('now'))",
        [],
    )
    .unwrap();
    for (idx, symbol) in symbols.iter().enumerate() {
        conn.execute(
            "INSERT INTO symbols (id, file_id, symbol_id, name, kind, fqn, signature, summary, \
             byte_start, byte_end) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 10)",
            rusqlite::params![
                symbol["id"].as_i64().unwrap(),
                symbol["symbol_id"].as_str().unwrap(),
                symbol["name"].as_str().unwrap(),
                symbol["kind"].as_str().unwrap(),
                symbol["fqn"].as_str(),
                symbol["signature"].as_str(),
                symbol["summary"].as_str(),
            ],
        )
        .unwrap();

        let input = SymbolEmbeddingInput {
            name: symbol["name"].as_str().unwrap().to_string(),
            fqn: symbol["fqn"].as_str().map(str::to_string),
            kind: symbol["kind"].as_str().unwrap().to_string(),
            signature: symbol["signature"].as_str().map(str::to_string),
            summary: symbol["summary"].as_str().map(str::to_string),
        };
        assert_eq!(build_embedding_text(&input), expected[idx]);
    }

    let vectors = BlobVectorStore::new(conn).unwrap();
    let service = FixedEmbeddingService::new(dims, model, Some(provider));
    let mut pipeline = EmbeddingPipeline::new(conn, &service, &vectors);
    assert_eq!(pipeline.index_unembedded().unwrap(), 3);
    assert_eq!(service.seen.borrow().first().unwrap(), &expected);
    let meta = vectors.get_meta().unwrap().unwrap();
    assert_eq!(meta.model, model);
    assert_eq!(meta.dim, dims);
    assert_eq!(meta.provider.as_deref(), Some(provider));
}

#[test]
fn breaker_state_json_round_trips() {
    let state = EmbeddingBreakerState {
        disabled_until_ms: 1_700_000_600_000,
        consecutive_failures: 2,
        last_failure_at: 1_700_000_000_000,
        last_error: Some("backend down".to_string()),
    };
    let json = serde_json::to_string(&state).unwrap();
    assert_eq!(
        json,
        "{\"disabledUntilMs\":1700000600000,\"consecutiveFailures\":2,\
         \"lastFailureAt\":1700000000000,\"lastError\":\"backend down\"}"
    );
    let parsed: EmbeddingBreakerState = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, state);

    // Invalid rows are ignored like the TS typeof check.
    let store = Store::open_in_memory().unwrap();
    let conn = store.connection();
    conn.execute(
        "INSERT OR REPLACE INTO server_state (key, value) VALUES ('embedding_breaker', ?1)",
        [r#"{"disabledUntilMs":"not-a-number"}"#],
    )
    .unwrap();
    assert_eq!(read_embedding_breaker_state(conn), None);
}
