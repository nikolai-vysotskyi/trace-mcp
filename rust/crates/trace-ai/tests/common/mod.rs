// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared helpers for the `trace-ai` integration tests.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use rusqlite::Connection;
use trace_ai::{AiError, AiResult, Clock, EmbeddingService, EmbeddingTask};

/// Seed one file and three symbols (ids 1..=3) into a v37 store connection.
pub fn seed_symbols(conn: &Connection) {
    conn.execute_batch(
        "INSERT INTO files (id, path, language, indexed_at) \
           VALUES (1, 'f.ts', 'typescript', datetime('now')); \
         INSERT INTO symbols (id, file_id, symbol_id, name, kind, fqn, signature, byte_start, byte_end) \
           VALUES (1, 1, 's1', 'Foo', 'class', 'Foo', 'class Foo', 0, 10); \
         INSERT INTO symbols (id, file_id, symbol_id, name, kind, fqn, signature, byte_start, byte_end) \
           VALUES (2, 1, 's2', 'Bar', 'class', 'Bar', 'class Bar', 10, 20); \
         INSERT INTO symbols (id, file_id, symbol_id, name, kind, fqn, signature, byte_start, byte_end) \
           VALUES (3, 1, 's3', 'Baz', 'function', 'Baz', 'fn baz', 20, 30);",
    )
    .expect("seed symbols");
}

/// Controllable clock for breaker/cooldown tests.
#[derive(Debug, Clone)]
pub struct TestClock {
    now: Arc<AtomicI64>,
}

impl TestClock {
    /// Create a clock pinned at `now` epoch ms.
    pub fn new(now: i64) -> Self {
        Self {
            now: Arc::new(AtomicI64::new(now)),
        }
    }

    /// Set the clock to `now`.
    pub fn set(&self, now: i64) {
        self.now.store(now, Ordering::SeqCst);
    }

    /// Advance the clock by `delta` ms.
    pub fn advance(&self, delta: i64) {
        self.now.fetch_add(delta, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
}

/// Successful deterministic embedding service.
pub struct FixedEmbeddingService {
    pub dims: usize,
    pub model: String,
    pub provider: Option<String>,
    pub calls: Cell<usize>,
    pub seen: RefCell<Vec<Vec<String>>>,
}

impl FixedEmbeddingService {
    /// Create a service returning `[0.25; dims]` for every text.
    pub fn new(dims: usize, model: &str, provider: Option<&str>) -> Self {
        Self {
            dims,
            model: model.to_string(),
            provider: provider.map(str::to_string),
            calls: Cell::new(0),
            seen: RefCell::new(Vec::new()),
        }
    }
}

impl EmbeddingService for FixedEmbeddingService {
    fn embed(&self, text: &str, task: EmbeddingTask) -> AiResult<Vec<f32>> {
        let batch = [text.to_string()];
        let mut out = self.embed_batch(&batch, task)?;
        Ok(out.pop().unwrap_or_default())
    }

    fn embed_batch(&self, texts: &[String], _task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        self.calls.set(self.calls.get() + 1);
        self.seen.borrow_mut().push(texts.to_vec());
        Ok(texts.iter().map(|_| vec![0.25; self.dims]).collect())
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    fn model_name(&self) -> String {
        self.model.clone()
    }

    fn provider_name(&self) -> Option<String> {
        self.provider.clone()
    }
}

/// Failure mode for [`FailingEmbeddingService`].
#[derive(Debug, Clone, Copy)]
pub enum FailKind {
    /// Generic backend failure.
    Backend,
    /// Host-unreachable network failure.
    HostUnreachable,
    /// Dimension mismatch returned by the provider.
    DimensionMismatch,
}

/// Embedding service that always fails with a chosen [`AiError`].
pub struct FailingEmbeddingService {
    pub dims: usize,
    pub model: String,
    pub provider: Option<String>,
    pub kind: FailKind,
    pub calls: Cell<usize>,
}

impl FailingEmbeddingService {
    /// Create a failing service.
    pub fn new(dims: usize, model: &str, provider: Option<&str>, kind: FailKind) -> Self {
        Self {
            dims,
            model: model.to_string(),
            provider: provider.map(str::to_string),
            kind,
            calls: Cell::new(0),
        }
    }

    fn error(&self) -> AiError {
        match self.kind {
            FailKind::Backend => AiError::Backend("network error".to_string()),
            FailKind::HostUnreachable => AiError::host_unreachable("connect ECONNREFUSED"),
            FailKind::DimensionMismatch => AiError::DimensionMismatch {
                expected: self.dims,
                got: self.dims + 1,
            },
        }
    }
}

impl EmbeddingService for FailingEmbeddingService {
    fn embed(&self, _text: &str, _task: EmbeddingTask) -> AiResult<Vec<f32>> {
        Err(self.error())
    }

    fn embed_batch(&self, _texts: &[String], _task: EmbeddingTask) -> AiResult<Vec<Vec<f32>>> {
        self.calls.set(self.calls.get() + 1);
        Err(self.error())
    }

    fn dimensions(&self) -> usize {
        self.dims
    }

    fn model_name(&self) -> String {
        self.model.clone()
    }

    fn provider_name(&self) -> Option<String> {
        self.provider.clone()
    }
}
